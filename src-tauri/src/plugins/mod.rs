//! Desktop plugin boundary. Only UClip owns input selection and output side effects.
mod engine;
mod registry;
mod screen;
pub(crate) mod shortcuts;

use crate::{desktop, AppState};
use base64::{engine::general_purpose::STANDARD, Engine};
use registry::{Change, PluginInfo, Registry};
use serde::{Deserialize, Serialize};
use std::{
    io::Cursor,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, State};
use uclip_core::{
    extensions::{ExtensionGrants, ExtensionSession, VERSION},
    ClipPayload, ClipVersion, ErrorCode, KeyChord,
};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Text,
    Image,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PluginError {
    Storage,
    Busy,
    Invalid,
    Disabled,
    Changed,
    Limit,
    Failed,
    NoCode,
    Multiple,
    Screen,
    Clipboard,
    Conflict,
    Restricted,
}
use PluginError as Error;

impl From<uclip_core::AppError> for PluginError {
    fn from(error: uclip_core::AppError) -> Self {
        match error.code {
            ErrorCode::Restricted | ErrorCode::Excluded => Self::Restricted,
            ErrorCode::Busy => Self::Busy,
            ErrorCode::Conflict | ErrorCode::NotFound => Self::Changed,
            ErrorCode::LimitExceeded => Self::Limit,
            ErrorCode::ShortcutConflict => Self::Conflict,
            ErrorCode::InvalidInput => Self::Invalid,
            _ => Self::Storage,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Output {
    token: String,
    kind: Kind,
    value: String,
}

struct Cached {
    token: String,
    plugin: String,
    digest: String,
    payload: ClipPayload,
    created: Instant,
}

pub(crate) struct Host {
    registry: Mutex<Result<Registry, Error>>,
    bindings: Mutex<shortcuts::Bindings>,
    last: Mutex<Option<Cached>>,
    running: tokio::sync::Semaphore,
}

impl Host {
    pub fn open(dir: Option<&Path>) -> Self {
        Self {
            registry: Mutex::new(dir.ok_or(Error::Storage).and_then(Registry::open)),
            bindings: Mutex::default(),
            last: Mutex::default(),
            running: tokio::sync::Semaphore::new(1),
        }
    }

    fn snapshot(&self) -> Result<Registry, Error> {
        self.registry.lock().map_err(|_| Error::Storage)?.clone()
    }

    fn list(&self) -> Result<Vec<PluginInfo>, Error> {
        let mut list = self.snapshot()?.list();
        let live = self.bindings.lock().map_err(|_| Error::Storage)?;
        for info in &mut list {
            info.screen_available = live.contains_key(info.id());
        }
        Ok(list)
    }
}

async fn worker<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|_| Error::Failed)?
}

#[tauri::command]
pub(crate) async fn plugins_list(host: State<'_, Host>) -> Result<Vec<PluginInfo>, Error> {
    host.list()
}

#[tauri::command]
pub(crate) async fn inspect_plugin(app: AppHandle) -> Result<Option<PluginInfo>, Error> {
    worker(move || {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("UClip", &["uclip-plugin"])
            .pick_file()
        else {
            return Ok(None);
        };
        let desktop = app.state::<desktop::DesktopState>();
        let _guard = crate::commands::DesktopMutation::reserve(&desktop.updating)?;
        let host = app.state::<Host>();
        let mut next = host.snapshot()?;
        let info = next.inspect(&path)?;
        *host.registry.lock().map_err(|_| Error::Storage)? = Ok(next);
        Ok(Some(info))
    })
    .await
}

#[tauri::command]
pub(crate) async fn change_plugin(
    app: AppHandle,
    id: String,
    digest: String,
    operation: Change,
) -> Result<Vec<PluginInfo>, Error> {
    mutate(app, id, move |next, id| next.change(id, &digest, operation)).await
}

#[tauri::command]
pub(crate) async fn plugin_shortcuts(
    app: AppHandle,
    id: String,
    digest: String,
    item_shortcut: Option<KeyChord>,
    screen_shortcut: Option<String>,
) -> Result<Vec<PluginInfo>, Error> {
    mutate(app, id, move |next, id| {
        let entry = next.entry(id, &digest)?;
        if screen_shortcut.is_some() && entry.package.manifest.input != Kind::Image {
            return Err(Error::Restricted);
        }
        let entry = next.installed.get_mut(id).ok_or(Error::Changed)?;
        entry.item_shortcut = item_shortcut;
        entry.screen_shortcut = screen_shortcut;
        Ok(())
    })
    .await
}

async fn mutate(
    app: AppHandle,
    id: String,
    change: impl FnOnce(&mut Registry, &str) -> Result<(), Error> + Send + 'static,
) -> Result<Vec<PluginInfo>, Error> {
    let desktop = app.state::<desktop::DesktopState>();
    let _guard = crate::commands::DesktopMutation::reserve(&desktop.updating)?;
    let keys = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(|_| Error::Storage)?
        .keyboard_bindings()
        .await?
        .bindings;
    let handle = app.clone();
    worker(move || {
        let host = handle.state::<Host>();
        let mut next = host.snapshot()?;
        change(&mut next, &id)?;
        if let Some(entry) = next.installed.get(&id) {
            shortcuts::validate(&handle, &next, &id, entry, &keys)?;
        }
        shortcuts::commit(&handle, &host, &id, next)?;
        let current = host.snapshot()?;
        host.last
            .lock()
            .map_err(|_| Error::Storage)?
            .take_if(|entry| {
                entry.plugin == id && !current.entry(&id, &entry.digest).is_ok_and(|e| e.enabled)
            });
        let _ = handle.emit("plugins-changed", ());
        host.list()
    })
    .await
}

#[tauri::command]
pub(crate) async fn run_plugin(
    app: AppHandle,
    state: State<'_, AppState>,
    host: State<'_, Host>,
    id: String,
    digest: String,
    action: String,
    clip: Option<ClipVersion>,
) -> Result<Output, Error> {
    let _permit = host.running.try_acquire().map_err(|_| Error::Busy)?;
    let registry = host.snapshot()?;
    let entry = registry.entry(&id, &digest)?;
    if !entry.enabled {
        return Err(Error::Disabled);
    }
    let package = entry.package.clone();
    let meta = &package.manifest;
    let (index, action) = meta
        .actions
        .iter()
        .enumerate()
        .find(|(_, a)| a.id == action)
        .ok_or(Error::Invalid)?;
    let kind = action.output;
    let input = if let Some(clip) = clip {
        let core = state.core.as_ref().map_err(|_| Error::Storage)?.clone();
        let mut grants = ExtensionGrants::default();
        match meta.input {
            Kind::Text => grants.selected_text = Some(clip),
            Kind::Image => grants.selected_image = Some(clip),
        }
        let session = ExtensionSession::open(core, VERSION, grants).map_err(|_| Error::Invalid)?;
        match meta.input {
            Kind::Text => ClipPayload::Text(session.read_selected_text().await?),
            Kind::Image => session.read_selected_image().await?,
        }
    } else {
        if meta.input != Kind::Image {
            return Err(Error::Restricted);
        }
        screen::capture(&app).await?
    };
    // Screen permissions can stay open while the user disables or updates a plugin.
    if !host.snapshot()?.entry(&id, &digest)?.enabled {
        return Err(Error::Disabled);
    }
    let (payload, value) = worker(move || {
        let payload = engine::run(&package.bytes()?, index, input, kind)?;
        let value = match &payload {
            ClipPayload::Text(text) => text.clone(),
            ClipPayload::Image {
                width,
                height,
                rgba,
            } => {
                let mut png = Cursor::new(Vec::new());
                image::write_buffer_with_format(
                    &mut png,
                    rgba,
                    *width,
                    *height,
                    image::ColorType::Rgba8,
                    image::ImageFormat::Png,
                )
                .map_err(|_| Error::Failed)?;
                format!(
                    "data:image/png;base64,{}",
                    STANDARD.encode(png.into_inner())
                )
            }
            ClipPayload::Files(_) => return Err(Error::Invalid),
        };
        Ok((payload, value))
    })
    .await?;
    let mut last = host.last.lock().map_err(|_| Error::Storage)?;
    if !host.snapshot()?.entry(&id, &digest)?.enabled {
        return Err(Error::Disabled);
    }
    let token = Uuid::new_v4().to_string();
    *last = Some(Cached {
        token: token.clone(),
        plugin: id,
        digest,
        payload,
        created: Instant::now(),
    });
    Ok(Output { token, kind, value })
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ResultOperation {
    Copy,
    Save,
    Dismiss,
}

#[tauri::command]
pub(crate) async fn plugin_result(
    state: State<'_, AppState>,
    host: State<'_, Host>,
    token: String,
    operation: ResultOperation,
) -> Result<(), Error> {
    let payload = {
        let mut last = host.last.lock().map_err(|_| Error::Storage)?;
        last.take_if(|entry| entry.created.elapsed() > Duration::from_secs(300));
        let cached = last
            .as_ref()
            .filter(|r| r.token == token)
            .ok_or(Error::Changed)?;
        if matches!(operation, ResultOperation::Dismiss) {
            *last = None;
            return Ok(());
        }
        if !host
            .snapshot()?
            .entry(&cached.plugin, &cached.digest)?
            .enabled
        {
            return Err(Error::Disabled);
        }
        cached.payload.clone()
    };
    match operation {
        ResultOperation::Copy => state
            .clipboard
            .as_ref()
            .map_err(|_| Error::Clipboard)?
            .copy_output(payload)
            .await
            .map_err(|_| Error::Clipboard),
        ResultOperation::Save => {
            state
                .core
                .as_ref()
                .map_err(|_| Error::Storage)?
                .create_clip_version(payload, None)
                .await?;
            Ok(())
        }
        ResultOperation::Dismiss => unreachable!(),
    }
}
