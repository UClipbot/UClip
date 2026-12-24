//! Desktop lifetime stays native. UI only supplies settings and transient interaction guards.
mod ai_panel;
#[cfg(target_os = "macos")]
pub mod macos_settings;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering},
    Mutex,
};
use tauri::{Emitter, Manager, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};
use uclip_core::{AppError, DesktopPreferences, ErrorCode, WindowPlacement};

#[derive(Default)]
pub struct DesktopState {
    /// 0 = not resolved yet, 1 = English, 2 = Simplified Chinese.
    pub ui_language: AtomicU8,
    pub preferences: Mutex<Option<DesktopPreferences>>,
    pub autostart_error: Mutex<Option<AppError>>,
    pub updating: AtomicBool,
    pub tray_available: AtomicBool,
    pub shortcut_available: AtomicBool,
    #[cfg(target_os = "macos")]
    settings_closed: AtomicBool,
    #[cfg(target_os = "linux")]
    portals: Mutex<std::collections::HashMap<Shortcut, crate::wayland_portal::Session>>,
    shortcut_recording: Mutex<Option<ShortcutRecording>>,
    ai_panel: Mutex<ai_panel::State>,
    pub protected: AtomicBool,
    pub geometry_epoch: AtomicU64,
    pub restoring: AtomicBool,
}

#[derive(Clone, Copy)]
struct ShortcutRecording {
    token: u32,
    #[cfg(target_os = "linux")]
    x11_window: Option<u32>,
}

impl ShortcutRecording {
    fn notify(self, app: &tauri::AppHandle, binding: Option<String>) {
        let _ = app.emit_to("settings", "global-shortcut-capture", (self.token, binding));
    }

    fn end(self, app: &tauri::AppHandle) {
        let state = app.state::<DesktopState>();
        let ended = state
            .shortcut_recording
            .lock()
            .ok()
            .and_then(|mut capture| capture.take_if(|active| active.token == self.token));
        if ended.is_some() {
            self.notify(app, None);
        }
    }
}

impl DesktopState {
    pub fn preferences(&self) -> Option<DesktopPreferences> {
        self.preferences.lock().ok().and_then(|p| p.clone())
    }
    pub fn cache(&self, value: DesktopPreferences) {
        if let Ok(mut p) = self.preferences.lock() {
            *p = Some(value);
        }
    }
    pub fn recoverable(&self) -> bool {
        // Linux tray construction does not prove there is a visible tray host.
        self.shortcut_available.load(Ordering::SeqCst)
            || (!cfg!(target_os = "linux") && self.tray_available.load(Ordering::SeqCst))
    }
    fn recording(&self) -> Option<ShortcutRecording> {
        self.shortcut_recording
            .lock()
            .ok()
            .and_then(|active| *active)
    }
}
fn unavailable() -> AppError {
    AppError::new(ErrorCode::Unavailable)
}

pub fn native_titlebar_enabled(preferred: bool) -> bool {
    preferred && !cfg!(target_os = "windows")
}

#[cfg(target_os = "macos")]
pub fn title_bar_style(native: bool) -> tauri::TitleBarStyle {
    if native {
        tauri::TitleBarStyle::Visible
    } else {
        tauri::TitleBarStyle::Overlay
    }
}

pub async fn set_titlebar(window: &tauri::WebviewWindow, native: bool) -> Result<(), AppError> {
    #[cfg(not(target_os = "macos"))]
    {
        window
            .set_decorations(native_titlebar_enabled(native))
            .map_err(|_| unavailable())
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSWindow, NSWindowButton, NSWindowTitleVisibility};
        // Keep the titled NSWindow frame: borderless windows lose the system's
        // rounded corners. Overlay lets the custom chrome fill the titlebar area.
        window
            .set_title_bar_style(title_bar_style(native))
            .map_err(|_| unavailable())?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        window
            .with_webview(move |webview| {
                // SAFETY: with_webview runs on the macOS main thread and supplies
                // the live NSWindow associated with this WebView. Do not retain it.
                let result = unsafe { webview.ns_window().cast::<NSWindow>().as_ref() }
                    .ok_or_else(unavailable)
                    .map(|window| {
                        window.setTitleVisibility(if native {
                            NSWindowTitleVisibility::Visible
                        } else {
                            NSWindowTitleVisibility::Hidden
                        });
                        for kind in [
                            NSWindowButton::CloseButton,
                            NSWindowButton::MiniaturizeButton,
                            NSWindowButton::ZoomButton,
                        ] {
                            if let Some(button) = window.standardWindowButton(kind) {
                                button.setHidden(!native);
                            }
                        }
                    });
                let _ = tx.send(result);
            })
            .map_err(|_| unavailable())?;
        rx.await.map_err(|_| unavailable())?
    }
}

#[cfg(target_os = "linux")]
pub use uclip_runtime::clipboard::wayland_session as wayland;
#[cfg(not(target_os = "linux"))]
pub fn wayland() -> bool {
    false
}

// An X11 grab can temporarily take keyboard focus from GTK without
// changing the active window. Don't treat that as a reason to auto-hide.
pub(crate) fn is_active(window: &tauri::WebviewWindow) -> tauri::Result<bool> {
    let focused = window.is_focused()?;
    #[cfg(target_os = "linux")]
    if !focused && !wayland() {
        return Ok(crate::window_activation::window_id(window)
            .is_ok_and(crate::window_activation::is_active_window));
    }
    Ok(focused)
}

pub fn parse_shortcut(value: &str) -> Result<Shortcut, AppError> {
    let shortcut: Shortcut = value
        .parse()
        .map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
    // Do not register unmodified typing keys or a modifier alone.
    if !shortcut.mods.intersects(
        tauri_plugin_global_shortcut::Modifiers::CONTROL
            | tauri_plugin_global_shortcut::Modifiers::ALT
            | tauri_plugin_global_shortcut::Modifiers::SUPER,
    ) {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    Ok(shortcut)
}

#[tauri::command]
pub fn set_global_shortcut_recording(
    window: tauri::WebviewWindow,
    token: u32,
    recording: bool,
) -> Result<(), AppError> {
    if window.label() != "settings" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let state = window.state::<DesktopState>();
    if recording {
        if !window.is_focused().unwrap_or(false) {
            return Err(unavailable());
        }
        let active = ShortcutRecording {
            token,
            #[cfg(target_os = "linux")]
            x11_window: (!wayland())
                .then(|| crate::window_activation::window_id(&window))
                .transpose()?,
        };
        *state.shortcut_recording.lock().map_err(|_| unavailable())? = Some(active);
    } else {
        state
            .shortcut_recording
            .lock()
            .map_err(|_| unavailable())?
            .take_if(|active| active.token == token);
    }
    Ok(())
}

/// The OS may consume a registered combination before the settings WebView receives it.
pub fn forward_shortcut_to_recorder(app: &tauri::AppHandle, shortcut: &Shortcut) -> bool {
    let state = app.state::<DesktopState>();
    let Some(active) = state.recording() else {
        return false;
    };
    // On X11, the hotkey callback runs on the shortcut worker. A passive grab can
    // temporarily change keyboard focus without changing the foreground window.
    #[cfg(target_os = "linux")]
    if active
        .x11_window
        .is_some_and(|window| !crate::window_activation::is_active_window(window))
    {
        active.end(app);
        return false;
    }
    if state.recording().map(|recording| recording.token) != Some(active.token) {
        return false;
    }
    active.notify(app, Some(shortcut.to_string()));
    true
}

pub(crate) enum Binding {
    Main,
    Quick,
    Translation,
    Item(String),
    Plugin(String),
}

pub(crate) fn bind_shortcut(
    app: &tauri::AppHandle,
    shortcut: Shortcut,
    binding: Binding,
    handler: fn(&tauri::AppHandle, &Shortcut, ShortcutState),
) -> Result<(), AppError> {
    if crate::tools::reserved(app, shortcut) {
        return Err(AppError::new(ErrorCode::ShortcutConflict));
    }
    #[cfg(target_os = "linux")]
    if wayland() {
        let state = app.state::<DesktopState>();
        if state
            .portals
            .lock()
            .map_err(|_| unavailable())?
            .get(&shortcut)
            .is_some_and(crate::wayland_portal::Session::alive)
        {
            return Err(AppError::new(ErrorCode::ShortcutConflict));
        }
        let handle = app.clone();
        let owner = app.clone();
        let (id, label) = match &binding {
            Binding::Main => ("main".to_owned(), "UClip"),
            Binding::Quick => ("quick_paste".to_owned(), "UClip Quick Paste"),
            Binding::Translation => (
                "translate_selection".to_owned(),
                "UClip · Translate selection",
            ),
            Binding::Item(id) => (format!("item_{id}"), "UClip · Paste item"),
            Binding::Plugin(id) => (format!("plugin_{id}"), "UClip · Screen"),
        };
        let closed = move || {
            let state = owner.state::<DesktopState>();
            if matches!(binding, Binding::Item(_)) {
                crate::tools::lost(&owner, shortcut)
            } else if let Binding::Plugin(ref id) = binding {
                crate::plugins::shortcuts::lost(&owner, id, shortcut);
            } else if matches!(binding, Binding::Translation) {
                crate::translation::lost(&owner, shortcut);
            } else if matches!(binding, Binding::Quick) {
                crate::quick_paste::binding_lost(&owner, shortcut);
            } else if state
                .preferences()
                .and_then(|prefs| parse_shortcut(&prefs.shortcut).ok())
                == Some(shortcut)
                && state.shortcut_available.swap(false, Ordering::SeqCst)
                && owner
                    .get_webview_window("main")
                    .is_some_and(|w| !w.is_visible().unwrap_or(true))
            {
                show_from_tray(&owner);
            }
            let _ = owner.emit("settings-changed", ());
        };
        let session = crate::wayland_portal::bind(
            &app.config().identifier,
            closed,
            shortcut,
            id,
            label,
            move |pressed| {
                handler(
                    &handle,
                    &shortcut,
                    if pressed {
                        ShortcutState::Pressed
                    } else {
                        ShortcutState::Released
                    },
                );
            },
        )?;
        // The portal may wait for user consent. Recheck after that wait
        // without holding the registry lock across the D-Bus request.
        let mut portals = state.portals.lock().map_err(|_| unavailable())?;
        if portals
            .get(&shortcut)
            .is_some_and(crate::wayland_portal::Session::alive)
        {
            return Err(AppError::new(ErrorCode::ShortcutConflict));
        }
        portals.insert(shortcut, session);
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    if let Binding::Plugin(id) | Binding::Item(id) = binding {
        let _ = id;
    }
    if app.global_shortcut().is_registered(shortcut) {
        return Err(AppError::new(ErrorCode::ShortcutConflict));
    }
    app.global_shortcut()
        .on_shortcut(shortcut, move |app, shortcut, event| {
            handler(app, shortcut, event.state)
        })
        .map_err(|_| AppError::new(ErrorCode::ShortcutConflict))
}

pub fn unbind_shortcut(app: &tauri::AppHandle, shortcut: Shortcut) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    if wayland() {
        let state = app.state::<DesktopState>();
        let old = state
            .portals
            .lock()
            .map_err(|_| unavailable())?
            .remove(&shortcut);
        drop(old);
        return Ok(());
    }
    app.global_shortcut()
        .unregister(shortcut)
        .map_err(|_| unavailable())
}

pub fn register_shortcut(app: &tauri::AppHandle, value: &str) -> Result<(), AppError> {
    bind_shortcut(
        app,
        parse_shortcut(value)?,
        Binding::Main,
        |app, pressed, event| {
            let current = app
                .state::<DesktopState>()
                .preferences()
                .and_then(|p| parse_shortcut(&p.shortcut).ok());
            if current != Some(*pressed) {
                return;
            }
            if event == ShortcutState::Pressed && !forward_shortcut_to_recorder(app, pressed) {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if crate::quick_paste::show_main(app).await.is_err() {
                        eprintln!("desktop_focus_failed");
                    }
                });
            }
        },
    )
}

pub fn show(app: &tauri::AppHandle, toggle: bool) -> Result<(), AppError> {
    let window = app.get_webview_window("main").ok_or_else(unavailable)?;
    if !crate::window_frame::theme_is_ready(&window) {
        return Ok(());
    }
    crate::tools::wake(app);
    let passive = toggle && crate::tools::on_show(app);
    if toggle
        && window.is_visible().unwrap_or(false)
        && (passive || window.is_focused().unwrap_or(false))
        && !app.state::<DesktopState>().protected.load(Ordering::SeqCst)
    {
        crate::hover_preview::hide(app, None, false)?;
        return window.hide().map_err(|_| unavailable());
    }
    #[cfg(target_os = "linux")]
    let activation = if wayland() {
        None
    } else {
        crate::window_activation::Activation::prepare().ok()
    };
    if passive {
        ensure_visible(&window)?;
        let shown = window.clone();
        return app
            .run_on_main_thread(move || {
                #[cfg(target_os = "linux")]
                if let Ok(native) = shown.gtk_window() {
                    use gtk::prelude::*;
                    native.set_focus_on_map(false);
                    let _ = show_without_focus(&shown);
                    native.set_focus_on_map(true);
                    return;
                }
                let _ = show_without_focus(&shown);
            })
            .map_err(|_| unavailable());
    }
    // Monitor changes can make a previously valid position unreachable.
    ensure_visible(&window)?;
    window
        .show()
        .and_then(|_| window.unminimize())
        .and_then(|_| window.set_focus())
        .map_err(|_| unavailable())?;
    #[cfg(target_os = "linux")]
    if let Some(activation) = activation {
        activation.request(&window)?;
    }
    let _ = app.emit_to("main", "history-changed", ());
    Ok(())
}
// Ordering out the last window on macOS leaves UClip frontmost with no key
// window. Let AppKit return focus before the next global shortcut captures it.
#[cfg(target_os = "macos")]
pub fn yield_if_windowless() {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    if app.isActive()
        && !app
            .windows()
            .iter()
            .any(|w| w.isVisible() && w.canBecomeKeyWindow())
    {
        app.hide(None);
    }
}

// Public platform APIs avoid Tauri show(), which activates windows on macOS/Windows.
pub fn show_without_focus(window: &tauri::WebviewWindow) -> Result<(), AppError> {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::NSWindow;
        let pointer = window.ns_window().map_err(|_| unavailable())?;
        // SAFETY: called only in the main-thread callback, for the live titled window.
        let native = unsafe { pointer.cast::<NSWindow>().as_ref() }.ok_or_else(unavailable)?;
        native.orderFront(None);
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE},
        };
        let handle = window.hwnd().map_err(|_| unavailable())?;
        // SAFETY: the live HWND is accessed on the UI thread, without activation.
        let _ = unsafe { ShowWindow(HWND(handle.0), SW_SHOWNOACTIVATE) };
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        window.show().map_err(|_| unavailable())
    }
}

pub fn ensure_visible(window: &tauri::WebviewWindow) -> Result<(), AppError> {
    if wayland() {
        return Ok(()); // The compositor owns top-level placement.
    }
    let position = window.outer_position().map_err(|_| unavailable())?;
    let monitors = window.available_monitors().map_err(|_| unavailable())?;
    let visible = monitors.iter().any(|m| {
        let a = m.work_area();
        i64::from(position.x) >= i64::from(a.position.x)
            && i64::from(position.y) >= i64::from(a.position.y)
            && i64::from(position.x) + 100 < i64::from(a.position.x) + i64::from(a.size.width)
            && i64::from(position.y) + 40 < i64::from(a.position.y) + i64::from(a.size.height)
    });
    if !visible {
        window.center().map_err(|_| unavailable())?;
    }
    Ok(())
}
pub fn settings_title(app: &tauri::AppHandle) -> &'static str {
    if app
        .state::<DesktopState>()
        .ui_language
        .load(Ordering::SeqCst)
        == 2
    {
        "UClip · 设置"
    } else {
        "UClip · Settings"
    }
}

pub fn focus_settings(window: &tauri::WebviewWindow, ai: bool) -> Result<(), AppError> {
    if ai {
        window
            .emit("open-ai-settings", ())
            .map_err(|_| unavailable())?;
    }
    ensure_visible(window)?;
    window
        .show()
        .and_then(|_| window.unminimize())
        .and_then(|_| window.set_focus())
        .map_err(|_| unavailable())
}

pub fn update_ui_language(app: &tauri::AppHandle) -> Result<(), AppError> {
    if let Some(window) = app.get_webview_window(crate::hover_preview::LABEL) {
        window
            .set_title(crate::hover_preview::title(app))
            .map_err(|_| unavailable())?;
    }
    if let Some(window) = app.get_webview_window("settings") {
        window
            .set_title(settings_title(app))
            .map_err(|_| unavailable())?;
    }
    #[cfg(target_os = "linux")]
    crate::native_tray_menu::update_language(app).map_err(|_| unavailable())?;
    Ok(())
}
pub async fn install_tray(app: &tauri::AppHandle) -> Result<(), AppError> {
    use tauri::tray::TrayIconBuilder;
    let state = app.state::<DesktopState>();
    if let Ok(core) = &app.state::<crate::AppState>().core {
        if let Ok(settings) = core.settings().await {
            let language = match settings.language {
                uclip_core::Language::ZhCn => 2,
                uclip_core::Language::En => 1,
                uclip_core::Language::System => 0,
            };
            // A WebView can resolve the locale while this settings read is pending.
            // A stale startup snapshot must not overwrite that newer presentation state.
            let _ =
                state
                    .ui_language
                    .compare_exchange(0, language, Ordering::SeqCst, Ordering::SeqCst);
        }
    }
    let (pixels, icon_width, icon_height) = tray_icon_rgba();
    #[cfg(target_os = "linux")]
    let custom_status_notifier = crate::status_notifier::install(app, pixels.clone()).await;
    {
        let tray = TrayIconBuilder::with_id("main-tray")
            .icon(tauri::image::Image::new_owned(
                pixels,
                icon_width,
                icon_height,
            ))
            .tooltip("UClip")
            .show_menu_on_left_click(false);
        #[cfg(target_os = "linux")]
        if !custom_status_notifier {
            crate::native_tray_menu::install(app, tray).map_err(|_| unavailable())?;
        }
        #[cfg(not(target_os = "linux"))]
        tray.on_tray_icon_event(|tray, event| {
            use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};
            if let TrayIconEvent::Click {
                button,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                match button {
                    MouseButton::Left => show_from_tray(tray.app_handle()),
                    MouseButton::Right => crate::tray_menu::open_from_tray(tray),
                    MouseButton::Middle => {}
                }
            }
        })
        .build(app)
        .map_err(|_| unavailable())?;
    }
    update_ui_language(app)?;
    state.tray_available.store(true, Ordering::SeqCst);
    #[cfg(target_os = "linux")]
    crate::native_tray_menu::refresh(app).await;
    Ok(())
}

pub(crate) fn show_from_tray(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if wayland() {
            if let Some(state) = app.try_state::<crate::AppState>() {
                if let Ok(clipboard) = &state.clipboard {
                    clipboard.capture_target();
                }
            }
        }
        let _ = crate::tools::on_show(&app);
        let _ = show(&app, false);
    });
}
pub async fn restore(app: &tauri::AppHandle) -> Result<(), AppError> {
    let core = app
        .state::<crate::AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let placement = core.window_placement().await?;
    let window = app.get_webview_window("main").ok_or_else(unavailable)?;
    let desktop = app.state::<DesktopState>();
    desktop.restoring.store(true, Ordering::SeqCst);
    let result = (|| {
        if let Some(p) = placement {
            let monitor = window.current_monitor().map_err(|_| unavailable())?;
            if let Some(m) = monitor {
                let size = m.work_area().size;
                window
                    .set_size(tauri::PhysicalSize::new(
                        p.width.min(size.width),
                        p.height.min(size.height),
                    ))
                    .map_err(|_| unavailable())?;
            }
            window
                .set_position(tauri::PhysicalPosition::new(p.x, p.y))
                .map_err(|_| unavailable())?;
            ensure_visible(&window)?;
            if p.maximized {
                window.maximize().map_err(|_| unavailable())?;
            }
        }
        window.set_always_on_top(true).map_err(|_| unavailable())?;
        Ok(())
    })();
    desktop.restoring.store(false, Ordering::SeqCst);
    result
}
#[tauri::command]
pub(crate) fn set_ai_panel_open(
    window: tauri::WebviewWindow,
    open: bool,
    width: Option<u32>,
) -> Result<(), AppError> {
    ai_panel::set_open(window, open, width.unwrap_or(360).clamp(196, 8192))
}

pub async fn save_placement(app: &tauri::AppHandle) -> Result<(), AppError> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    if window.is_minimized().unwrap_or(true) || window.is_fullscreen().unwrap_or(false) {
        return Ok(());
    }
    let maximized = window.is_maximized().map_err(|_| unavailable())?;
    let core = app
        .state::<crate::AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let placement = if maximized {
        let Some(mut p) = core.window_placement().await? else {
            return Ok(());
        };
        p.maximized = true;
        p
    } else {
        let p = window.outer_position().map_err(|_| unavailable())?;
        let size = window.inner_size().map_err(|_| unavailable())?;
        ai_panel::normalize_placement(
            &window,
            WindowPlacement {
                x: p.x,
                y: p.y,
                width: size.width,
                height: size.height,
                maximized: false,
            },
        )
    };
    core.save_window_placement(placement).await
}
pub fn window_event(window: &tauri::Window, event: &WindowEvent) {
    crate::hover_preview::window_event(window, event);
    let app = window.app_handle();
    let state = app.state::<DesktopState>();
    if window.label() == "settings" {
        #[cfg(target_os = "macos")]
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            macos_settings::close(window);
            return;
        }
        if let (WindowEvent::Focused(false) | WindowEvent::Destroyed, Some(active)) =
            (event, state.recording())
        {
            #[cfg(target_os = "linux")]
            if let (WindowEvent::Focused(false), Some(window)) = (event, active.x11_window) {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if !crate::window_activation::is_active_window(window) {
                        active.end(&app);
                    }
                });
                return;
            }
            active.end(app);
        }
        return;
    }
    if window.label() != "main" {
        return;
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            let _ = crate::hover_preview::hide(app, None, false);
            if !crate::EXIT_STARTED.load(Ordering::SeqCst) {
                // Save before hiding, as hiding may no longer generate geometry events.
                api.prevent_close();
                let hide =
                    state.preferences().is_some_and(|p| p.close_to_tray) && state.recoverable();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = save_placement(&app).await;
                    if hide {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.hide();
                        }
                    } else {
                        crate::shutdown(app);
                    }
                });
            }
        }
        WindowEvent::Moved(_) | WindowEvent::Resized(_)
            if !state.restoring.load(Ordering::SeqCst) =>
        {
            crate::hover_preview::main_geometry_changed(window);
            #[cfg(target_os = "linux")]
            if let WindowEvent::Resized(size) = event {
                ai_panel::finish_collapse(window, *size);
            }
            let epoch = state.geometry_epoch.fetch_add(1, Ordering::SeqCst) + 1;
            ai_panel::resume_after_restore(window, epoch);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                if app
                    .state::<DesktopState>()
                    .geometry_epoch
                    .load(Ordering::SeqCst)
                    == epoch
                {
                    let _ = save_placement(&app).await;
                }
            });
        }
        WindowEvent::Focused(true) => {
            crate::tools::wake(app);
            let _ = app.emit_to("main", "history-changed", ());
        }
        WindowEvent::Focused(false) => {
            let epoch = state.geometry_epoch.load(Ordering::SeqCst);
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                let state = app.state::<DesktopState>();
                let hide = state.preferences().is_some_and(|p| p.auto_hide)
                    && state.recoverable()
                    && !state.protected.load(Ordering::SeqCst)
                    && !crate::hover_preview::protects_main(&app)
                    && !app
                        .get_webview_window("settings")
                        .is_some_and(|w| w.is_visible().unwrap_or(true))
                    && state.geometry_epoch.load(Ordering::SeqCst) == epoch;
                if hide {
                    if let Some(w) = app.get_webview_window("main") {
                        if !is_active(&w).unwrap_or(true) {
                            let _ = crate::hover_preview::hide(&app, None, false);
                            let _ = w.hide();
                        }
                    }
                }
            });
        }
        _ => {}
    }
}

fn tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    let rgba = image::load_from_memory_with_format(
        include_bytes!("../icons/32x32.png"),
        image::ImageFormat::Png,
    )
    .expect("bundled 32x32 tray icon must be a valid PNG")
    .to_rgba8();
    let (width, height) = rgba.dimensions();
    (rgba.into_raw(), width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_require_a_real_modifier_and_parse_the_platform_default() {
        assert!(parse_shortcut("CommandOrControl+Shift+V").is_ok());
        assert!(parse_shortcut("Control+Alt+K").is_ok());
        for value in ["V", "Shift+V", "Control+", "bogus", "Control+Alt+K+V"] {
            assert!(parse_shortcut(value).is_err(), "{value}");
        }
    }

    #[test]
    fn bundled_tray_icon_decodes_to_expected_32x32_rgba() {
        let (rgba, width, height) = tray_icon_rgba();
        assert_eq!((width, height), (32, 32));
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert!(rgba.chunks_exact(4).any(|px| px[3] > 0));
    }
}
