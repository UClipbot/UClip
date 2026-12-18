//! Opt-in selection gestures. Only an explicit click or hotkey reads text.
//! The main window sends the selected text only in response to that gesture.
pub(crate) mod bubble;

use crate::{desktop, plugins, quick_paste::QuickPasteState, AppState};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutState};
use uclip_core::{AppError, ErrorCode};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    shortcut: Option<String>,
    floating: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(flatten)]
    prefs: Preferences,
    available: bool,
    can_float: bool,
}

#[derive(Default)]
pub(crate) struct State {
    current: Mutex<(Preferences, Option<Shortcut>)>,
    reading: AtomicBool,
}

fn storage() -> AppError {
    AppError::new(ErrorCode::Storage)
}

pub(crate) fn binding(app: &AppHandle) -> Option<Shortcut> {
    app.state::<State>().current.lock().ok()?.1
}

#[cfg(target_os = "linux")]
pub(crate) fn lost(app: &AppHandle, key: Shortcut) {
    if let Ok(mut state) = app.state::<State>().current.lock() {
        if state.1 == Some(key) {
            state.1 = None;
        }
    }
}

fn pressed(app: &AppHandle, key: &Shortcut, state: ShortcutState) {
    if state == ShortcutState::Pressed
        && !desktop::forward_shortcut_to_recorder(app, key)
        && binding(app) == Some(*key)
    {
        bubble::hide(app, None);
        trigger(app);
    }
}

fn trigger(app: &AppHandle) {
    if app.state::<State>().reading.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let text = tauri::async_runtime::spawn_blocking(crate::selection::read)
            .await
            .ok()
            .flatten();
        handle
            .state::<State>()
            .reading
            .store(false, Ordering::SeqCst);
        // Never substitute CLIPBOARD if PRIMARY/accessible selection was unavailable.
        if desktop::show(&handle, false).is_ok() {
            let _ = handle.emit_to("main", "translate-selection", text);
        }
    });
}

#[tauri::command]
pub(crate) fn translation_settings(app: AppHandle) -> Result<Settings, AppError> {
    let state = app.state::<State>();
    let current = state.current.lock().map_err(|_| storage())?;
    Ok(Settings {
        prefs: current.0.clone(),
        available: current.1.is_some(),
        can_float: !desktop::wayland(),
    })
}

fn persist(app: &AppHandle, prefs: &Preferences) -> Result<(), AppError> {
    let dir = crate::paths::data_dir(app)?;
    let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|_| storage())?;
    file.write_all(&serde_json::to_vec(prefs).map_err(|_| storage())?)
        .map_err(|_| storage())?;
    file.persist(dir.join("translation.json"))
        .map_err(|_| storage())?;
    Ok(())
}

async fn apply(app: &AppHandle, next: Preferences, save: bool) -> Result<(), AppError> {
    let desktop = app.state::<desktop::DesktopState>();
    let _guard = crate::commands::DesktopMutation::reserve(&desktop.updating)?;
    let key = next
        .shortcut
        .as_deref()
        .map(desktop::parse_shortcut)
        .transpose()?;
    let old = binding(app);
    let changed = key.filter(|_| key != old);
    if let Some(key) = changed {
        let state = app.state::<AppState>();
        let keys = state
            .core
            .as_ref()
            .map_err(|_| storage())?
            .keyboard_bindings()
            .await?
            .bindings;
        if desktop
            .preferences()
            .and_then(|p| desktop::parse_shortcut(&p.shortcut).ok())
            == Some(key)
            || app.state::<QuickPasteState>().binding() == Some(key)
            || plugins::shortcuts::reserved(app, key)
            || plugins::shortcuts::conflicts_window_key(&keys, key)
        {
            return Err(AppError::new(ErrorCode::ShortcutConflict));
        }
    }
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(key) = changed {
            desktop::bind_shortcut(&handle, key, desktop::Binding::Translation, pressed)?;
        }
        if save {
            if let Err(error) = persist(&handle, &next) {
                if let Some(key) = changed {
                    let _ = desktop::unbind_shortcut(&handle, key);
                }
                return Err(error);
            }
        }
        let floating = next.floating;
        *handle
            .state::<State>()
            .current
            .lock()
            .map_err(|_| storage())? = (next, key);
        if let Some(key) = old.filter(|_| old != key) {
            let _ = desktop::unbind_shortcut(&handle, key);
        }
        bubble::set_enabled(&handle, floating && !desktop::wayland());
        Ok(())
    })
    .await
    .map_err(|_| storage())?
}

#[tauri::command]
pub(crate) async fn update_translation_settings(
    app: AppHandle,
    request: Preferences,
) -> Result<Settings, AppError> {
    apply(&app, request, true).await?;
    translation_settings(app)
}

pub(crate) async fn restore(app: &AppHandle) {
    let Ok(dir) = crate::paths::data_dir(app) else {
        return;
    };
    let Ok(bytes) = std::fs::read(dir.join("translation.json")) else {
        return;
    };
    let Ok(prefs) = serde_json::from_slice::<Preferences>(&bytes) else {
        return;
    };
    if apply(app, prefs.clone(), false).await.is_err() {
        bubble::set_enabled(app, prefs.floating && !desktop::wayland());
        if let Ok(mut current) = app.state::<State>().current.lock() {
            current.0 = prefs;
        }
    }
}
