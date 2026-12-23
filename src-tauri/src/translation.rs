//! Opt-in selection gestures. Only an explicit click or hotkey reads text.
//! The main window sends the selected text only in response to that gesture.
//! Everything here is gated by an active, digest-verified `app.uclip.translate` plugin.
pub(crate) mod bubble;

use crate::{desktop, plugins, quick_paste::QuickPasteState, AppState};
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutState};
use uclip_core::{AppError, ErrorCode, KeyBindings};

const CONFIG_FILE: &str = "translation.json";
const MAX_CONFIG_BYTES: u64 = 16 * 1024;

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Preferences {
    shortcut: Option<String>,
    floating: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[serde(flatten)]
    prefs: Preferences,
    available: bool,
    can_float: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct SelectionEvent {
    digest: String,
    text: Option<String>,
}

#[derive(Default)]
pub(crate) struct State {
    current: Mutex<(Preferences, Option<Shortcut>)>,
    reading: AtomicBool,
    epoch: AtomicU64,
}

struct ResetReading<'a>(&'a AtomicBool);

impl Drop for ResetReading<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn storage() -> AppError {
    AppError::new(ErrorCode::Storage)
}

fn restricted() -> AppError {
    AppError::new(ErrorCode::Restricted)
}

pub(crate) fn active_digest(app: &AppHandle) -> Option<String> {
    app.try_state::<plugins::Host>()
        .and_then(|host| host.active_translation_digest())
}

fn require_active(app: &AppHandle) -> Result<String, AppError> {
    active_digest(app).ok_or_else(restricted)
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
    let state = app.state::<State>();
    let epoch = state.epoch.load(Ordering::SeqCst);
    let Some(digest) = active_digest(app) else {
        return;
    };
    if state.reading.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<State>();
        let _reset = ResetReading(&state.reading);
        let still_active = || {
            state.epoch.load(Ordering::SeqCst) == epoch
                && active_digest(&handle).as_ref() == Some(&digest)
        };
        if !still_active() {
            return;
        }
        // Never substitute CLIPBOARD if PRIMARY/accessible selection was unavailable.
        let text = tauri::async_runtime::spawn_blocking(crate::selection::read)
            .await
            .ok()
            .flatten();
        if still_active() && desktop::show(&handle, false).is_ok() {
            let _ = handle.emit_to(
                "main",
                "translate-selection",
                SelectionEvent { digest, text },
            );
        }
    });
}

#[tauri::command]
pub(crate) fn translation_settings(app: AppHandle) -> Result<Settings, AppError> {
    require_active(&app)?;
    let state = app.state::<State>();
    let current = state.current.lock().map_err(|_| storage())?;
    Ok(Settings {
        prefs: current.0.clone(),
        available: current.1.is_some(),
        can_float: !desktop::wayland(),
    })
}

fn load_preferences(dir: &Path) -> Option<Preferences> {
    let path = dir.join(CONFIG_FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_CONFIG_BYTES {
        return None;
    }
    let mut raw = Vec::new();
    std::fs::File::open(&path)
        .ok()?
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    serde_json::from_slice(&raw).ok()
}

fn persist_in_dir(dir: &Path, prefs: &Preferences) -> Result<(), AppError> {
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|_| storage())?;
    file.write_all(&serde_json::to_vec(prefs).map_err(|_| storage())?)
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| storage())?;
    file.persist(dir.join(CONFIG_FILE)).map_err(|_| storage())?;
    Ok(())
}

fn clear_persisted(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(CONFIG_FILE));
}

fn check_shortcut_conflict(
    app: &AppHandle,
    keys: &KeyBindings,
    key: Shortcut,
) -> Result<(), AppError> {
    let desktop = app.state::<desktop::DesktopState>();
    if desktop
        .preferences()
        .and_then(|p| desktop::parse_shortcut(&p.shortcut).ok())
        == Some(key)
        || app.state::<QuickPasteState>().binding() == Some(key)
        || plugins::shortcuts::reserved(app, key)
        || plugins::shortcuts::conflicts_window_key(keys, key)
    {
        return Err(AppError::new(ErrorCode::ShortcutConflict));
    }
    Ok(())
}

/// Caller must hold `DesktopMutation` and run off the main thread.
fn apply(
    app: &AppHandle,
    next: Preferences,
    keys: &KeyBindings,
    save: bool,
) -> Result<(), AppError> {
    let key = next
        .shortcut
        .as_deref()
        .map(desktop::parse_shortcut)
        .transpose()?;
    let old = binding(app);
    let changed = key.filter(|_| key != old);
    if let Some(key) = changed {
        check_shortcut_conflict(app, keys, key)?;
        desktop::bind_shortcut(app, key, desktop::Binding::Translation, pressed)?;
    }
    if save {
        if let Err(error) = crate::paths::data_dir(app).and_then(|dir| persist_in_dir(&dir, &next))
        {
            if let Some(key) = changed {
                let _ = desktop::unbind_shortcut(app, key);
            }
            return Err(error);
        }
    }
    let floating = next.floating;
    *app.state::<State>().current.lock().map_err(|_| storage())? = (next, key);
    if let Some(key) = old.filter(|_| old != key) {
        let _ = desktop::unbind_shortcut(app, key);
    }
    bubble::set_enabled(app, floating && !desktop::wayland());
    Ok(())
}

// Startup and plugin changes already hold DesktopMutation and run on a worker.
pub(crate) fn restore(app: &AppHandle, keys: &KeyBindings) {
    let Some(prefs) = crate::paths::data_dir(app)
        .ok()
        .and_then(|dir| load_preferences(&dir))
    else {
        return;
    };
    if apply(app, prefs.clone(), keys, false).is_err() {
        // Keep a conflicting shortcut visible for correction without disabling the bubble.
        bubble::set_enabled(app, prefs.floating && !desktop::wayland());
        if let Ok(mut current) = app.state::<State>().current.lock() {
            current.0 = prefs;
        }
    }
}

pub(crate) fn deactivate(app: &AppHandle, uninstalled: bool) {
    let state = app.state::<State>();
    state.epoch.fetch_add(1, Ordering::SeqCst);
    bubble::set_enabled(app, false);
    let old = state.current.lock().ok().and_then(|mut current| {
        current.0 = Preferences::default();
        current.1.take()
    });
    if let Some(key) = old {
        let _ = desktop::unbind_shortcut(app, key);
    }
    if uninstalled {
        if let Ok(dir) = crate::paths::data_dir(app) {
            clear_persisted(&dir);
        }
    }
}

#[tauri::command]
pub(crate) async fn update_translation_settings(
    app: AppHandle,
    request: Preferences,
) -> Result<Settings, AppError> {
    let desktop = app.state::<desktop::DesktopState>();
    let _guard = crate::commands::DesktopMutation::reserve(&desktop.updating)?;
    require_active(&app)?;
    let keys = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(|_| storage())?
        .keyboard_bindings()
        .await?
        .bindings;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || apply(&handle, request, &keys, true))
        .await
        .map_err(|_| storage())??;
    translation_settings(app.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_event_serializes_digest_and_nullable_text() {
        assert_eq!(
            serde_json::to_value(SelectionEvent {
                digest: "abc123".into(),
                text: Some("hello".into()),
            })
            .unwrap(),
            serde_json::json!({"digest": "abc123", "text": "hello"})
        );
        assert_eq!(
            serde_json::to_value(SelectionEvent {
                digest: "abc123".into(),
                text: None,
            })
            .unwrap(),
            serde_json::json!({"digest": "abc123", "text": null})
        );
    }

    #[test]
    fn saved_preferences_round_trip_and_clear_on_uninstall() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = Preferences {
            shortcut: Some("Ctrl+Alt+T".into()),
            floating: true,
        };
        persist_in_dir(dir.path(), &prefs).unwrap();
        assert_eq!(load_preferences(dir.path()), Some(prefs));
        clear_persisted(dir.path());
        assert_eq!(load_preferences(dir.path()), None);
    }
}
