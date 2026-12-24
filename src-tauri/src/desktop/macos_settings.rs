//! Keep one WKWebView for Settings. WebKit can run a queued display refresh
//! against a torn-down scrolling tree when closing a visible webview.
use super::{focus_settings, unavailable, DesktopState};
use crate::window_frame::{wait_for_theme, ThemeReadiness};
use objc2_app_kit::{NSWindow, NSWindowOrderingMode};
use std::sync::atomic::Ordering;
use tauri::{Emitter, Manager, WebviewWindow, Window};
use uclip_core::AppError;

const SESSION: &str = "settings-session";

pub(super) fn close(window: &Window) {
    let state = window.state::<DesktopState>();
    if state.settings_closed.load(Ordering::SeqCst) {
        return;
    }
    if window.hide().is_err() {
        eprintln!("settings_hide_failed");
        return;
    }
    if let Some(active) = state.recording() {
        active.end(window.app_handle());
    }
    state.settings_closed.store(true, Ordering::SeqCst);
    if window.emit_to("settings", SESSION, "closed").is_err() {
        eprintln!("settings_session_close_failed");
    }
}

async fn on_main<T: Send + 'static>(
    window: &WebviewWindow,
    action: impl FnOnce(&WebviewWindow) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let settings = window.clone();
    window
        .run_on_main_thread(move || {
            let _ = tx.send(action(&settings));
        })
        .map_err(|_| unavailable())?;
    rx.await.map_err(|_| unavailable())?
}

pub(crate) async fn reopen(window: &WebviewWindow, ai: bool) -> Result<(), AppError> {
    // Decide on the event loop, after any queued close. Minimizing Settings
    // or hiding the application should preserve the current form.
    let remount = on_main(window, move |window| {
        let state = window.state::<DesktopState>();
        if !state.settings_closed.load(Ordering::SeqCst) {
            focus_settings(window, ai)?;
            return Ok(false);
        }
        window.state::<ThemeReadiness>().track("settings");
        let page = if ai { "ai" } else { "capture" };
        window
            .emit_to("settings", SESSION, page)
            .map_err(|_| unavailable())?;
        Ok(true)
    })
    .await?;
    if remount {
        if let Err(error) = present(window).await {
            let _ = window.hide();
            let _ = window.emit_to("settings", SESSION, "closed");
            return Err(error);
        }
    }
    Ok(())
}

pub(crate) async fn present(window: &WebviewWindow) -> Result<(), AppError> {
    wait_for_theme(window).await?;
    on_main(window, |window| {
        // AppKit's orderOut detaches a child. Attach it only after the new
        // form is ready, since addChildWindow can immediately show it.
        let main = window
            .app_handle()
            .get_webview_window("main")
            .ok_or_else(unavailable)?;
        if main.is_visible().unwrap_or(false) && !main.is_minimized().unwrap_or(true) {
            let parent = main.ns_window().map_err(|_| unavailable())?;
            let child = window.ns_window().map_err(|_| unavailable())?;
            // SAFETY: both distinct windows are live on the main thread.
            unsafe {
                let parent = parent.cast::<NSWindow>().as_ref().ok_or_else(unavailable)?;
                let child = child.cast::<NSWindow>().as_ref().ok_or_else(unavailable)?;
                parent.addChildWindow_ordered(child, NSWindowOrderingMode::Above);
            }
        }
        focus_settings(window, false)?;
        let state = window.state::<DesktopState>();
        state.settings_closed.store(false, Ordering::SeqCst);
        Ok(())
    })
    .await
}
