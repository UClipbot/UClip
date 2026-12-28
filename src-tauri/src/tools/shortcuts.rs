use super::*;
use crate::desktop;
use std::collections::{BTreeMap, HashMap};
use tauri_plugin_global_shortcut::{Shortcut, ShortcutState};

#[derive(Default)]
pub(super) struct Bindings {
    registered: Mutex<HashMap<Shortcut, (String, String)>>,
    pub(super) conflict: AtomicBool,
}

pub(crate) fn reserved(app: &AppHandle, key: Shortcut) -> bool {
    app.try_state::<Tools>().is_some_and(|t| {
        t.bindings
            .registered
            .lock()
            .is_ok_and(|keys| keys.contains_key(&key))
    })
}

// Start after the desktop, Quick Paste, translation and plugin shortcuts have
// been restored. A portal prompt must not stall clipboard privacy timers.
pub(crate) fn start_shortcuts(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        let (Ok(core), Some(t)) = (&state.core, handle.try_state::<Tools>()) else {
            return;
        };
        let desktop = handle.state::<desktop::DesktopState>();
        let mut previous = None;
        loop {
            if let Ok(rev) = core.history_revision().await {
                if previous.as_ref() != Some(&rev) {
                    let _guard = t.mutation.lock().await;
                    if let Ok(_reservation) =
                        crate::commands::DesktopMutation::reserve(&desktop.updating)
                    {
                        if let Ok(desk) = core.desk().await {
                            restore(&handle, desk.bindings, t.prefs().win_v).await;
                            previous = Some(rev);
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
}

// Caller serializes changes, including rollback, with DesktopMutation.
pub(super) async fn sync(
    app: &AppHandle,
    desired: BTreeMap<String, String>,
    win: bool,
    atomic: bool,
) -> Result<(), AppError> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        handle
            .state::<Tools>()
            .bindings
            .apply(&handle, desired, win, atomic)
    })
    .await
    .map_err(|_| unavailable())?
}

pub(super) async fn restore(app: &AppHandle, desired: BTreeMap<String, String>, win: bool) {
    if sync(app, desired, win, false).await.is_err() {
        app.state::<Tools>()
            .bindings
            .conflict
            .store(true, Ordering::Release);
    }
}

fn bind(app: &AppHandle, key: Shortcut, id: &str) -> Result<(), AppError> {
    if app
        .state::<desktop::DesktopState>()
        .preferences()
        .and_then(|p| desktop::parse_shortcut(&p.shortcut).ok())
        == Some(key)
        || app.state::<crate::quick_paste::QuickPasteState>().binding() == Some(key)
        || crate::translation::binding(app) == Some(key)
        || crate::plugins::shortcuts::reserved(app, key)
    {
        return Err(AppError::new(ErrorCode::ShortcutConflict));
    }
    desktop::bind_shortcut(app, key, desktop::Binding::Item(id.to_owned()), pressed)
}

impl Bindings {
    fn apply(
        &self,
        app: &AppHandle,
        mut desired: BTreeMap<String, String>,
        win: bool,
        atomic: bool,
    ) -> Result<(), AppError> {
        if win {
            desired.insert(String::new(), "Super+V".into());
        }
        let mut new = HashMap::new();
        let mut failure = None;
        for (id, binding) in desired {
            let key = desktop::parse_shortcut(&binding)?;
            if new.insert(key, (id, binding)).is_some() {
                return Err(AppError::new(ErrorCode::ShortcutConflict));
            }
        }
        let current = self.registered.lock().map_err(|_| unavailable())?.clone();
        let mut added = Vec::new();
        let mut blocked = Vec::new();
        for (key, (id, _)) in &new {
            if current.contains_key(key) {
                continue;
            }
            match bind(app, *key, id) {
                Ok(()) => added.push(*key),
                Err(_) if !atomic => blocked.push(*key),
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }
        if let Some(err) = failure {
            for key in added {
                let _ = desktop::unbind_shortcut(app, key);
            }
            return Err(err);
        }
        for key in current.keys().filter(|k| !new.contains_key(k)) {
            let _ = desktop::unbind_shortcut(app, *key);
        }
        for key in &blocked {
            new.remove(key);
        }
        *self.registered.lock().map_err(|_| unavailable())? = new;
        self.conflict.store(!blocked.is_empty(), Ordering::Release);
        Ok(())
    }
}
#[cfg(target_os = "linux")]
pub(crate) fn lost(app: &AppHandle, key: Shortcut) {
    let t = app.state::<Tools>();
    if let Ok(mut keys) = t.bindings.registered.lock() {
        keys.remove(&key);
    }
    t.bindings.conflict.store(true, Ordering::Release);
}

fn pressed(app: &AppHandle, key: &Shortcut, event: ShortcutState) {
    if event != ShortcutState::Pressed || desktop::forward_shortcut_to_recorder(app, key) {
        return;
    }
    let Some((id, value)) = app
        .state::<Tools>()
        .bindings
        .registered
        .lock()
        .ok()
        .and_then(|keys| keys.get(key).cloned())
    else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if id.is_empty() {
            let _ = crate::quick_paste::show_main(app).await;
            return;
        }
        let state = app.state::<AppState>();
        let (Ok(clipboard), Ok(core)) = (&state.clipboard, &state.core) else {
            return;
        };
        let target = clipboard.invocation_target();
        let Ok(rev) = core.bound_revision(id.clone(), value).await else {
            return;
        };
        let hidden = app
            .get_webview_window("main")
            .filter(|w| !w.is_visible().unwrap_or(true));
        if target.is_some() {
            if desktop::show(&app, false).is_err() {
                return;
            }
            // The compositor acknowledges show() asynchronously. Keep the
            // invocation target fixed until the usual paste checks run.
            let deadline = Instant::now() + Duration::from_millis(500);
            while !clipboard.paste_window_ready() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let outcome = clipboard
            .quick_paste(
                id,
                rev,
                target.map(crate::paste::QuickTarget::Once),
                Arc::new(AtomicBool::new(true)),
            )
            .await;
        if outcome.as_ref().is_ok_and(|r| r.paste_requested) {
            if let Some(window) = hidden {
                let _ = window.hide();
            }
        } else {
            let _ = desktop::show(&app, false);
            let _ = app.emit_to(
                "main",
                "workflow-feedback",
                match outcome {
                    Ok(r)
                        if r.warning
                            .as_ref()
                            .is_some_and(|e| e.code == ErrorCode::PasteUnconfirmed) =>
                    {
                        "paste_unconfirmed"
                    }
                    Ok(r) if r.copied => "copied",
                    _ => "failed",
                },
            );
        }
    });
}

#[cfg(target_os = "linux")]
pub(super) fn foreground() -> Option<String> {
    use x11rb::{
        connection::Connection,
        protocol::xproto::{AtomEnum, ConnectionExt},
    };
    if desktop::wayland() {
        return None;
    }
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    let prop = conn
        .intern_atom(true, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let active = conn
        .get_property(false, root, prop, AtomEnum::WINDOW, 0, 1)
        .ok()?
        .reply()
        .ok()?
        .value32()?
        .next()?;
    uclip_runtime::clipboard_source::application(&conn, root, active)
}
#[cfg(windows)]
pub(super) fn foreground() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    let mut pid = 0;
    // SAFETY: reads the current system HWND and writes only the local PID.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
    }
    uclip_runtime::clipboard_native::process_executable_name(pid)
}
#[cfg(target_os = "macos")]
pub(super) fn foreground() -> Option<String> {
    objc2::rc::autoreleasepool(|_| {
        objc2_app_kit::NSWorkspace::sharedWorkspace()
            .frontmostApplication()?
            .localizedName()
            .map(|v| v.to_string())
    })
}
