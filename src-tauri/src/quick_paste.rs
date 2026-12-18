//! Native session ownership for the focused, reusable Quick Paste window.
use crate::{desktop, paste::InvocationTarget, AppState};
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
use tauri_plugin_global_shortcut::{Modifiers, Shortcut, ShortcutState};
use tauri_runtime::window::WindowSizeConstraints;
use uclip_core::{
    AppError, AuxiliaryWindow, ClipKind, ClipVersion, CopyResult, ErrorCode, KeyboardSnapshot,
    QuickPasteItem, QuickPastePreferences, QuickPasteSettings, QuickPasteSlot, QuickPasteSnapshot,
};

const LABEL: &str = "quick-paste";
const CHANGED: &str = "quick-paste-changed";
const EDIT_REQUESTED: &str = "quick-paste-edit-requested";
static TRANSITION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
pub struct QuickPasteState {
    settings: Mutex<Option<QuickPasteSettings>>,
    session: Mutex<Option<Session>>,
    pending_edit: Mutex<Option<ClipVersion>>,
    keyboard_mode: Mutex<(u64, bool)>,
    pressed: AtomicBool,
}

struct Session {
    view: QuickPasteSnapshot,
    slots: Vec<QuickPasteSlot>,
    search_slots: Vec<QuickPasteSlot>,
    search_request: Arc<AtomicU32>,
    include_pinned: bool,
    item_count: u32,
    target: Option<InvocationTarget>,
    active: Arc<AtomicBool>,
    focused: bool,
    executing: bool,
    published: bool,
}

impl Session {
    fn slot(&self, index: usize, search: Option<u32>) -> Result<&QuickPasteSlot, AppError> {
        if self.executing || self.published || (search.is_none() && self.view.loading) {
            return Err(AppError::new(ErrorCode::Busy));
        }
        let slots = if let Some(request) = search {
            if request != self.search_request.load(Ordering::Acquire) {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            &self.search_slots
        } else {
            &self.slots
        };
        slots
            .get(index)
            .ok_or_else(|| AppError::new(ErrorCode::InvalidInput))
    }
}

fn unavailable() -> AppError {
    AppError::new(ErrorCode::Unavailable)
}
fn target_lost() -> AppError {
    AppError::new(ErrorCode::TargetLost)
}

impl QuickPasteState {
    pub(crate) fn has_session(&self) -> Result<bool, AppError> {
        Ok(self.session.lock().map_err(|_| unavailable())?.is_some())
    }

    pub fn binding(&self) -> Option<Shortcut> {
        let settings = self.settings.lock().ok()?;
        desktop::parse_shortcut(settings.as_ref()?.preferences.shortcut.as_deref()?).ok()
    }

    fn settings(&self) -> Option<QuickPasteSettings> {
        self.settings.lock().ok()?.clone()
    }

    pub fn cache(
        &self,
        preferences: QuickPastePreferences,
        available: bool,
        error: Option<AppError>,
    ) {
        if let Ok(mut settings) = self.settings.lock() {
            *settings = Some(QuickPasteSettings {
                preferences,
                available,
                error,
            });
        }
    }

    pub fn cache_keyboard_mode(&self, keyboard: &KeyboardSnapshot) {
        if let (Ok(revision), Ok(mut mode)) = (keyboard.revision.parse(), self.keyboard_mode.lock())
        {
            // Settings notifications can complete out of revision order.
            if revision >= mode.0 {
                *mode = (revision, keyboard.vi_mode);
            }
        }
    }

    fn vi_mode(&self) -> bool {
        self.keyboard_mode.lock().is_ok_and(|mode| mode.1)
    }

    fn take_pending_edit(&self) -> Result<Option<ClipVersion>, AppError> {
        Ok(self.pending_edit.lock().map_err(|_| unavailable())?.take())
    }
}

pub fn register(app: &tauri::AppHandle, shortcut: Shortcut) -> Result<(), AppError> {
    desktop::bind_shortcut(
        app,
        shortcut,
        desktop::Binding::Quick,
        |app, shortcut, event| {
            let state = app.state::<QuickPasteState>();
            if state.binding() != Some(*shortcut) {
                return;
            }
            if event == ShortcutState::Released {
                state.pressed.store(false, Ordering::Release);
                return;
            }
            if state.pressed.swap(true, Ordering::AcqRel) {
                return;
            }
            if desktop::forward_shortcut_to_recorder(app, shortcut) {
                return;
            }
            let app = app.clone();
            let shortcut = *shortcut;
            tauri::async_runtime::spawn(async move {
                if let Err(error) = activate(&app, Some(shortcut)).await {
                    eprintln!("quick_paste_activation_failed: {:?}", error.code);
                    report(&app, &error);
                }
            });
        },
    )
}

#[cfg(target_os = "linux")]
pub fn binding_lost(app: &tauri::AppHandle, shortcut: Shortcut) {
    let state = app.state::<QuickPasteState>();
    if state.binding() == Some(shortcut) {
        state.pressed.store(false, Ordering::Release);
        if let Some(settings) = state.settings() {
            state.cache(
                settings.preferences,
                false,
                Some(AppError::new(ErrorCode::Restricted)),
            );
        }
    }
}

pub fn unregister(app: &tauri::AppHandle, shortcut: Shortcut) {
    if let Err(_error) = desktop::unbind_shortcut(app, shortcut) {
        eprintln!("quick_paste_shortcut_cleanup_failed");
    }
    app.state::<QuickPasteState>()
        .pressed
        .store(false, Ordering::Release);
}

pub fn prepare_window(app: &tauri::AppHandle) -> Result<WebviewWindow, AppError> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Ok(window);
    }
    let kind = AuxiliaryWindow::QuickPaste;
    let monitor = app.primary_monitor().ok().flatten();
    let size = app
        .state::<crate::auxiliary_window::SizeState>()
        .fit(kind, monitor.as_ref());
    let minimum = kind.minimum_size();
    let maximum = f64::from(AuxiliaryWindow::MAXIMUM_DIMENSION);
    let builder = crate::local_window(app, LABEL, "index.html?window=quick-paste")
        .title("UClip")
        .inner_size(f64::from(size.width), f64::from(size.height))
        .min_inner_size(
            f64::from(minimum.width.min(size.width)),
            f64::from(size.height),
        )
        .max_inner_size(maximum, f64::from(size.height))
        .always_on_top(true)
        .skip_taskbar(true)
        .minimizable(false)
        .maximizable(false)
        .resizable(true)
        .decorations(cfg!(target_os = "macos"));
    #[cfg(target_os = "macos")]
    let builder = builder
        .hidden_title(true)
        .title_bar_style(tauri::TitleBarStyle::Overlay);
    #[cfg(target_os = "linux")]
    let builder = builder.transparent(true);
    #[cfg(target_os = "windows")]
    let builder = builder.transparent(true).shadow(false);
    let window = builder.build().map_err(|_| unavailable())?;
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    crate::auxiliary_window::attach_resize_tracking(&window, kind)?;
    Ok(window)
}

pub(crate) fn notify(app: &tauri::AppHandle) {
    let _ = app.emit_to(LABEL, CHANGED, ());
}

fn report(app: &tauri::AppHandle, error: &AppError) {
    for window in ["main", "settings"] {
        let _ = app.emit_to(window, "quick-paste-unavailable", error.code);
    }
}

fn code(shortcut: Shortcut) -> String {
    format!("{:?}", shortcut.key)
}

fn modifiers(shortcut: Shortcut) -> u8 {
    // Shared with the panel's KeyboardEvent matcher.
    u8::from(shortcut.mods.contains(Modifiers::CONTROL))
        | (u8::from(shortcut.mods.contains(Modifiers::SHIFT)) << 1)
        | (u8::from(shortcut.mods.contains(Modifiers::ALT)) << 2)
        | (u8::from(shortcut.mods.contains(Modifiers::SUPER)) << 3)
}

fn digit_key(code: &str) -> bool {
    code.strip_prefix("Digit")
        .or_else(|| code.strip_prefix("Numpad"))
        .is_some_and(|key| key.len() == 1 && key.as_bytes()[0].is_ascii_digit())
}

fn place(
    window: &WebviewWindow,
    pointer: PhysicalPosition<f64>,
    monitor: Option<tauri::Monitor>,
    opening_rows: u32,
) -> Result<(), AppError> {
    let scale = window.scale_factor().map_err(|_| unavailable())?;
    let inner = window
        .inner_size()
        .map_err(|_| unavailable())?
        .to_logical::<f64>(scale);
    let outer = window
        .outer_size()
        .map_err(|_| unavailable())?
        .to_logical::<f64>(scale);
    let frame_width = (outer.width - inner.width).max(0.0);
    let frame_height = (outer.height - inner.height).max(0.0);
    let kind = AuxiliaryWindow::QuickPaste;
    let sizes = window.state::<crate::auxiliary_window::SizeState>();
    let mut desired = sizes.fit(kind, monitor.as_ref());
    // Only the width is a user preference. This is a first-frame height estimate while
    // the WebView measures the actual content.
    desired.height = estimate_height(opening_rows);
    let minimum = kind.minimum_size();
    let (width_limit, height_limit) = monitor.as_ref().map_or((u32::MAX, u32::MAX), |monitor| {
        let work = monitor.work_area().size;
        let scale = monitor.scale_factor();
        (
            available_dimension(work.width, scale, frame_width),
            available_dimension(work.height, scale, frame_height),
        )
    });
    desired.width = desired.width.min(width_limit);
    desired.height = panel_height(desired.height, height_limit);
    constrain_panel(window, minimum.width.min(width_limit), desired.height)?;
    if inner.width.round() as u32 != desired.width || inner.height.round() as u32 != desired.height
    {
        window
            .set_size(LogicalSize::new(desired.width, desired.height))
            .map_err(|_| unavailable())?;
    }
    let Some(monitor) = monitor.filter(|_| !desktop::wayland()) else {
        return Ok(());
    };
    let work = monitor.work_area();
    let target_scale = monitor.scale_factor();
    let width = f64::from(desired.width) + frame_width;
    let height = f64::from(desired.height) + frame_height;
    let offset = (12.0 * target_scale).round() as i64;
    let x = panel_axis(
        pointer.x as i64,
        i64::from(work.position.x),
        i64::from(work.size.width),
        (width * target_scale).ceil() as i64,
        offset,
    );
    let y = panel_axis(
        pointer.y as i64,
        i64::from(work.position.y),
        i64::from(work.size.height),
        (height * target_scale).ceil() as i64,
        offset,
    );
    window
        .set_position(PhysicalPosition::new(x as i32, y as i32))
        .map_err(|_| unavailable())
}

/// Height always follows content. It is never a saved preference.
#[tauri::command]
pub fn fit_quick_paste(window: WebviewWindow, token: String, height: u32) -> Result<(), AppError> {
    if window.label() != LABEL {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    if !window.is_visible().unwrap_or(false) {
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    if window
        .state::<crate::auxiliary_window::SizeState>()
        .is_sizing(AuxiliaryWindow::QuickPaste)
    {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if crate::auxiliary_window::macos_window_in_live_resize(&window) {
        return Ok(());
    }
    let state = window.state::<QuickPasteState>();
    if state
        .session
        .lock()
        .map_err(|_| unavailable())?
        .as_ref()
        .is_none_or(|session| session.view.token != token)
    {
        return Ok(());
    }

    let scale = window.scale_factor().map_err(|_| unavailable())?;
    let inner = window
        .inner_size()
        .map_err(|_| unavailable())?
        .to_logical::<f64>(scale);
    let outer = window
        .outer_size()
        .map_err(|_| unavailable())?
        .to_logical::<f64>(scale);
    let monitor = window.current_monitor().ok().flatten();
    let frame_height = (outer.height - inner.height).max(0.0);
    let target = panel_height(
        height,
        monitor.as_ref().map_or(u32::MAX, |monitor| {
            available_dimension(
                monitor.work_area().size.height,
                monitor.scale_factor(),
                frame_height,
            )
        }),
    );
    if inner.height.round() as u32 == target {
        return Ok(());
    }

    if let Some(monitor) = monitor.filter(|_| !desktop::wayland()) {
        let work = monitor.work_area();
        let position = window.outer_position().map_err(|_| unavailable())?;
        let scaled = ((f64::from(target) + frame_height) * monitor.scale_factor()).ceil() as i64;
        let first = i64::from(work.position.y);
        let last = first + (i64::from(work.size.height) - scaled).max(0);
        let y = i64::from(position.y).clamp(first, last) as i32;
        if y != position.y {
            window
                .set_position(PhysicalPosition::new(position.x, y))
                .map_err(|_| unavailable())?;
        }
    }
    // Update the native bounds before requesting the new content height.
    let minimum_width = AuxiliaryWindow::QuickPaste.minimum_size().width;
    constrain_panel(
        &window,
        minimum_width.min(inner.width.round() as u32),
        target,
    )?;
    window
        .set_size(LogicalSize::new(inner.width, f64::from(target)))
        .map_err(|_| unavailable())
}

fn constrain_panel(window: &WebviewWindow, min_width: u32, height: u32) -> Result<(), AppError> {
    let logical = |value| Some(tauri::LogicalUnit(f64::from(value)).into());
    window
        .set_size_constraints(WindowSizeConstraints {
            min_width: logical(min_width),
            max_width: logical(AuxiliaryWindow::MAXIMUM_DIMENSION),
            min_height: logical(height),
            max_height: logical(height),
        })
        .map_err(|_| unavailable())
}

/// Temporary estimate for collapsed search, before the first WebView measurement.
fn estimate_height(rows: u32) -> u32 {
    96 + rows * 43
}

fn available_dimension(physical: u32, scale: f64, frame: f64) -> u32 {
    ((f64::from(physical) / scale - frame).floor() as u32).max(1)
}

fn panel_height(measured: u32, available: u32) -> u32 {
    measured
        .clamp(
            AuxiliaryWindow::QuickPaste.minimum_size().height,
            AuxiliaryWindow::MAXIMUM_DIMENSION,
        )
        .min(available)
}

fn panel_axis(pointer: i64, origin: i64, extent: i64, size: i64, offset: i64) -> i64 {
    let last = origin + (extent - size).max(0);
    let desired = if pointer + offset <= last {
        pointer + offset
    } else {
        pointer - size - offset
    };
    desired.clamp(origin, last)
}

type ThumbnailTarget = (usize, String, String);

fn image_thumbnails(slots: &[QuickPasteSlot]) -> Vec<ThumbnailTarget> {
    slots
        .iter()
        .enumerate()
        .filter(|(_, slot)| slot.item.kind == ClipKind::Image)
        .map(|(index, slot)| (index, slot.id.clone(), slot.revision.clone()))
        .collect()
}

fn apply_slots(
    app: &tauri::AppHandle,
    token: &str,
    slots: Result<Vec<QuickPasteSlot>, AppError>,
) -> Result<Option<Vec<ThumbnailTarget>>, AppError> {
    let state = app.state::<QuickPasteState>();
    let thumbs = {
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) else {
            return Ok(None);
        };
        session.view.loading = false;
        match slots {
            Ok(slots) => {
                session.view.items = slots.iter().map(|slot| slot.item.clone()).collect();
                session.slots = slots;
            }
            Err(error) => session.view.error = Some(error),
        }
        image_thumbnails(&session.slots)
    };
    notify(app);
    Ok(Some(thumbs))
}

pub(crate) async fn activate(
    app: &tauri::AppHandle,
    shortcut: Option<Shortcut>,
) -> Result<(), AppError> {
    let transition = TRANSITION.lock().await;
    let state = app.state::<QuickPasteState>();
    if shortcut.is_some() && state.binding() != shortcut {
        return Ok(());
    }
    let current = snapshot(app)?;
    if let Some(current) = current {
        if current.feedback_only {
            close_locked(app, &current.token)?;
        } else {
            // The complete chord never expands an open panel. Only the bare final key
            // (handled by the WebView) or the main-window shortcut does.
            return Ok(());
        }
    }
    let desktop = app.state::<desktop::DesktopState>();
    if desktop.protected.load(Ordering::Acquire)
        || app
            .get_webview_window("settings")
            .is_some_and(|w| w.is_visible().unwrap_or(true))
    {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let main = desktop.preferences().ok_or_else(unavailable)?.shortcut;
    let main_binding = desktop::parse_shortcut(&main)?;
    let preferences = state.settings().ok_or_else(unavailable)?.preferences;
    let core = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let clipboard = app
        .state::<AppState>()
        .clipboard
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    // Start reading slot metadata alongside window and target setup for the first frame.
    let slots_task = tauri::async_runtime::spawn({
        let core = core.clone();
        let include_pinned = preferences.include_pinned;
        let item_count = preferences.item_count;
        async move { core.quick_paste_slots(include_pinned, item_count).await }
    });
    let (pointer, monitor) = if desktop::wayland() {
        (
            PhysicalPosition::new(0., 0.),
            app.primary_monitor().ok().flatten(),
        )
    } else {
        let pointer = app.cursor_position().map_err(|_| unavailable())?;
        let monitor = app
            .monitor_from_point(pointer.x, pointer.y)
            .map_err(|_| unavailable())?
            .or_else(|| app.primary_monitor().ok().flatten());
        (pointer, monitor)
    };
    let target = tauri::async_runtime::spawn_blocking(move || clipboard.invocation_target())
        .await
        .map_err(|_| unavailable())?;
    let window = prepare_window(app)?;
    if let Err(error) = crate::window_frame::wait_for_theme(&window).await {
        let _ = window.destroy();
        return Err(error);
    }
    if shortcut.is_some() && state.binding() != shortcut {
        return Ok(());
    }
    // Pending slots must not delay native focus or block loading-state keyboard input.
    let (preloaded, pending_slots) = if slots_task.inner().is_finished() {
        (
            Some(slots_task.await.unwrap_or_else(|_| Err(unavailable()))),
            None,
        )
    } else {
        (None, Some(slots_task))
    };
    let (loading, initial_items, initial_slots, initial_error, initial_thumbs) = match preloaded {
        Some(Ok(slots)) => {
            let items = slots.iter().map(|slot| slot.item.clone()).collect();
            let thumbs = image_thumbnails(&slots);
            (false, items, slots, None, thumbs)
        }
        Some(Err(error)) => (false, vec![], vec![], Some(error), vec![]),
        None => (true, vec![], vec![], None, vec![]),
    };
    let opening_rows = if loading {
        preferences.item_count
    } else {
        initial_items.len() as u32
    };
    let token = uuid::Uuid::new_v4().to_string();
    let shortcut = shortcut.or_else(|| state.binding());
    let final_key = shortcut.map(code).unwrap_or_default();
    *state.session.lock().map_err(|_| unavailable())? = Some(Session {
        view: QuickPasteSnapshot {
            token: token.clone(),
            items: initial_items,
            loading,
            copy_only: target.is_none(),
            feedback_only: false,
            final_key: (!final_key.is_empty() && !digit_key(&final_key) && final_key != "Escape")
                .then(|| final_key.clone()),
            main_shortcut: main,
            main_code: code(main_binding),
            quick_code: final_key,
            main_modifiers: modifiers(main_binding),
            quick_modifiers: shortcut.map(modifiers).unwrap_or_default(),
            vi_mode: state.vi_mode(),
            error: initial_error,
            result: None,
        },
        slots: initial_slots,
        search_slots: Vec::new(),
        search_request: Arc::new(AtomicU32::new(0)),
        include_pinned: preferences.include_pinned,
        item_count: preferences.item_count,
        target,
        active: Arc::new(AtomicBool::new(true)),
        focused: false,
        executing: false,
        published: false,
    });
    // Notify the pre-warmed WebView before showing so ready items can paint on first frame.
    notify(app);
    let pending_slots = pending_slots.map(|slots_task| {
        let app = app.clone();
        let token = token.clone();
        tauri::async_runtime::spawn(async move {
            let slots = slots_task.await.unwrap_or_else(|_| Err(unavailable()));
            apply_slots(&app, &token, slots)
        })
    });
    let shown = async {
        crate::hover_preview::hide(app, None, false)?;
        place(&window, pointer, monitor, opening_rows)?;
        let focused_window = window.clone();
        tauri::async_runtime::spawn_blocking(move || {
            #[cfg(target_os = "linux")]
            let activation = (!desktop::wayland())
                .then(crate::window_activation::Activation::prepare)
                .and_then(Result::ok);
            focused_window
                .set_focusable(true)
                .and_then(|_| focused_window.show())
                .and_then(|_| focused_window.set_focus())
                .map_err(|_| unavailable())?;
            #[cfg(target_os = "linux")]
            if let Some(activation) = activation {
                activation.request(&focused_window)?;
            }
            Ok::<_, AppError>(())
        })
        .await
        .map_err(|_| unavailable())??;
        let mut unfocused_after_release = 0;
        for _ in 0..150 {
            if window.is_focused().unwrap_or(false) {
                if let Some(main) = app.get_webview_window("main") {
                    if (!desktop::wayland() || desktop.recoverable())
                        && main.is_visible().unwrap_or(false)
                    {
                        main.hide().map_err(|_| unavailable())?;
                    }
                }
                return Ok(());
            }
            // X11 may defer focus events while the opening key owns a passive grab.
            if !state.pressed.load(Ordering::Acquire) {
                unfocused_after_release += 1;
                if unfocused_after_release >= 30 {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(12)).await;
        }
        Err(unavailable())
    }
    .await;
    if let Err(error) = shown {
        close_locked(app, &token)?;
        return Err(error);
    }
    notify(app);
    drop(transition);

    // Metadata becomes interactive without waiting for image decoding.
    let thumbs = if let Some(task) = pending_slots {
        let Some(thumbs) = task.await.map_err(|_| unavailable())?? else {
            return Ok(());
        };
        thumbs
    } else {
        initial_thumbs
    };
    for (index, id, revision) in thumbs {
        if snapshot(app)?.is_none_or(|view| view.token != token) {
            break;
        }
        let Ok(payload) = core.read_quick_paste_slot(id.clone(), revision).await else {
            continue;
        };
        let Ok(Ok(detail)) = tauri::async_runtime::spawn_blocking(move || {
            crate::clipboard::detail(id, payload, true)
        })
        .await
        else {
            continue;
        };
        {
            let mut sessions = state.session.lock().map_err(|_| unavailable())?;
            let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) else {
                break;
            };
            if let Some(item) = session.view.items.get_mut(index) {
                item.thumbnail = detail.image_data_url;
            }
        }
        notify(app);
    }
    Ok(())
}

fn snapshot(app: &tauri::AppHandle) -> Result<Option<QuickPasteSnapshot>, AppError> {
    Ok(app
        .state::<QuickPasteState>()
        .session
        .lock()
        .map_err(|_| unavailable())?
        .as_ref()
        .map(|session| session.view.clone()))
}

fn close_locked(app: &tauri::AppHandle, token: &str) -> Result<(), AppError> {
    let state = app.state::<QuickPasteState>();
    let mut sessions = state.session.lock().map_err(|_| unavailable())?;
    let Some(session) = sessions.take_if(|session| session.view.token == token) else {
        return Ok(());
    };
    session.active.store(false, Ordering::Release);
    drop(sessions);
    if let Some(window) = app.get_webview_window(LABEL) {
        #[cfg(target_os = "macos")]
        let cancelled = !session.executing && window.is_focused().unwrap_or(false);
        window.hide().map_err(|_| unavailable())?;
        #[cfg(target_os = "macos")]
        if cancelled {
            // An existing floating image can become key when the panel is hidden.
            // On cancellation, return to this invocation's app without hiding any pins.
            let restored = session.target.is_some_and(|target| {
                app.state::<AppState>()
                    .clipboard
                    .as_ref()
                    .is_ok_and(|clipboard| clipboard.restore_focus(target))
            });
            if !restored {
                app.run_on_main_thread(desktop::yield_if_windowless)
                    .map_err(|_| unavailable())?;
            }
        }
    }
    notify(app);
    Ok(())
}

async fn expand_locked(app: &tauri::AppHandle, token: Option<&str>) -> Result<bool, AppError> {
    let state = app.state::<QuickPasteState>();
    let (id, active) = {
        let sessions = state.session.lock().map_err(|_| unavailable())?;
        let Some(session) = sessions
            .as_ref()
            .filter(|s| token.is_none_or(|token| s.view.token == token))
        else {
            return Ok(false);
        };
        if session.executing {
            return Ok(true);
        }
        (
            session.view.token.clone(),
            session.active.load(Ordering::Acquire),
        )
    };
    if !active {
        close_locked(app, &id)?;
        return Ok(false);
    }
    // Focus main first: an intermediate external focus transition can retarget paste.
    let window_app = app.clone();
    tauri::async_runtime::spawn_blocking(move || desktop::show(&window_app, false))
        .await
        .map_err(|_| unavailable())??;
    close_locked(app, &id)?;
    Ok(true)
}

pub async fn show_main(app: tauri::AppHandle) -> Result<(), AppError> {
    let _transition = TRANSITION.lock().await;
    if expand_locked(&app, None).await? {
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(state) = app.try_state::<AppState>() {
            if let Ok(clipboard) = &state.clipboard {
                clipboard.capture_target();
            }
        }
        desktop::show(&app, true)
    })
    .await
    .map_err(|_| unavailable())?
}

pub fn window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() != LABEL {
        return;
    }
    let app = window.app_handle();
    // X11 passive shortcut grabs can blur GTK without changing the foreground window.
    #[cfg(target_os = "linux")]
    if matches!(event, WindowEvent::Focused(false))
        && !desktop::wayland()
        && app
            .get_webview_window(LABEL)
            .and_then(|window| crate::window_activation::window_id(&window).ok())
            .is_some_and(crate::window_activation::is_active_window)
    {
        return;
    }
    let state = app.state::<QuickPasteState>();
    let token = {
        let Ok(mut sessions) = state.session.lock() else {
            return;
        };
        let Some(session) = sessions.as_mut() else {
            return;
        };
        match event {
            WindowEvent::Focused(true) => {
                session.focused = true;
                return;
            }
            WindowEvent::CloseRequested { api, .. } => api.prevent_close(),
            WindowEvent::Focused(false) if session.focused && !session.view.feedback_only => {}
            WindowEvent::Destroyed => {}
            _ => return,
        }
        session.active.store(false, Ordering::Release);
        if session.executing {
            return;
        }
        session.view.token.clone()
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _transition = TRANSITION.lock().await;
        let _ = close_locked(&app, &token);
    });
}

pub fn settings(app: &tauri::AppHandle) -> Result<QuickPasteSettings, AppError> {
    app.state::<QuickPasteState>()
        .settings()
        .ok_or_else(unavailable)
}

#[tauri::command]
pub fn quick_paste_snapshot(app: tauri::AppHandle) -> Result<Option<QuickPasteSnapshot>, AppError> {
    snapshot(&app)
}

#[tauri::command]
pub async fn search_quick_paste(
    window: WebviewWindow,
    token: String,
    request: u32,
    query: String,
) -> Result<Vec<QuickPasteItem>, AppError> {
    let app = window.app_handle();
    let state = app.state::<QuickPasteState>();
    let core = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    if !window.is_focused().unwrap_or(false) {
        return Err(target_lost());
    }
    let (include_pinned, item_count, latest, active) = {
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        if session.executing || session.published {
            return Err(AppError::new(ErrorCode::Busy));
        }
        if request <= session.search_request.load(Ordering::Acquire) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        session.search_request.store(request, Ordering::Release);
        session.search_slots.clear();
        (
            session.include_pinned,
            session.item_count,
            session.search_request.clone(),
            session.active.clone(),
        )
    };
    let slots = core
        .search_quick_paste_slots(query, include_pinned, item_count, move || {
            active.load(Ordering::Acquire) && latest.load(Ordering::Acquire) == request
        })
        .await?;
    let mut sessions = state.session.lock().map_err(|_| unavailable())?;
    let session = sessions
        .as_mut()
        .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
        .ok_or_else(target_lost)?;
    if session.search_request.load(Ordering::Acquire) != request {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let items = slots.iter().map(|slot| slot.item.clone()).collect();
    session.search_slots = slots;
    Ok(items)
}

#[tauri::command]
pub async fn expand_quick_paste(window: WebviewWindow, token: String) -> Result<(), AppError> {
    let _transition = TRANSITION.lock().await;
    if !window.is_focused().unwrap_or(false)
        || snapshot(window.app_handle())?.is_none_or(|s| s.token != token || s.final_key.is_none())
    {
        return Err(target_lost());
    }
    expand_locked(window.app_handle(), Some(&token)).await?;
    Ok(())
}

#[tauri::command]
pub async fn cancel_quick_paste(app: tauri::AppHandle, token: String) -> Result<(), AppError> {
    let _transition = TRANSITION.lock().await;
    close_locked(&app, &token)
}

async fn show_feedback(window: &WebviewWindow, token: &str) -> Result<(), AppError> {
    let app = window.app_handle();
    let (send, completion) = tokio::sync::oneshot::channel();
    let window = window.clone();
    app.run_on_main_thread(move || {
        let result = window
            .set_focusable(false)
            .map_err(|_| unavailable())
            .and_then(|_| crate::desktop::show_without_focus(&window));
        let _ = send.send(result);
    })
    .map_err(|_| unavailable())?;
    completion.await.map_err(|_| unavailable())??;
    let app = app.clone();
    let token = token.to_owned();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(6)).await;
        let _transition = TRANSITION.lock().await;
        let _ = close_locked(&app, &token);
    });
    Ok(())
}

#[tauri::command]
pub async fn select_quick_paste(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
    paste: Option<bool>,
) -> Result<CopyResult, AppError> {
    let app = window.app_handle();
    let clipboard = app
        .state::<AppState>()
        .clipboard
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let (id, revision, target, active) = {
        let _transition = TRANSITION.lock().await;
        if !window.is_focused().unwrap_or(false) {
            return Err(target_lost());
        }
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        let item = session.slot(slot, search)?;
        let (id, revision) = (item.id.clone(), item.revision.clone());
        let target = if paste.unwrap_or(true) {
            session.target
        } else {
            None
        };
        session.executing = true;
        (id, revision, target, session.active.clone())
    };
    let result = clipboard
        .quick_paste(id, revision, target, active.clone())
        .await;
    let _transition = TRANSITION.lock().await;
    let unfocused = !active.load(Ordering::Acquire) || !window.is_focused().unwrap_or(false);
    let copied_with_warning = result
        .as_ref()
        .ok()
        .filter(|result| result.copied)
        .and_then(|result| result.warning.as_ref());
    let feedback_only = unfocused && copied_with_warning.is_some();
    if !feedback_only
        && (unfocused
            || result
                .as_ref()
                .is_ok_and(|result| result.paste_requested && result.warning.is_none()))
    {
        close_locked(app, &token)?;
        return result;
    }
    {
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) else {
            return result;
        };
        session.executing = false;
        session.published = result.is_ok();
        session.view.result = result.as_ref().ok().cloned();
        session.view.error = result.as_ref().err().cloned();
        if feedback_only {
            session.active.store(false, Ordering::Release);
            session.target = None;
            session.slots.clear();
            session.search_slots.clear();
            session.view.items.clear();
            session.view.feedback_only = true;
        }
    }
    if let Some(warning) = copied_with_warning.filter(|_| feedback_only) {
        if show_feedback(&window, &token).await.is_err() {
            let _ = close_locked(app, &token);
            report(app, warning);
        }
    }
    notify(app);
    result
}

#[tauri::command]
pub async fn pin_quick_paste_image(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
) -> Result<(), AppError> {
    let app = window.app_handle();
    let core = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let (id, revision, active) = {
        let _transition = TRANSITION.lock().await;
        if !window.is_focused().unwrap_or(false) {
            return Err(target_lost());
        }
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        let item = session.slot(slot, search)?;
        if item.item.kind != ClipKind::Image {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let (id, revision) = (item.id.clone(), item.revision.clone());
        session.executing = true;
        session.view.error = None;
        (id, revision, session.active.clone())
    };

    let image = core
        .read_quick_paste_slot(id, revision)
        .await
        .and_then(crate::pinned_image::PinnedImageData::try_from);

    let _transition = TRANSITION.lock().await;
    if !active.load(Ordering::Acquire) || !window.is_focused().unwrap_or(false) {
        let _ = close_locked(app, &token);
        return Err(target_lost());
    }
    let image = match image {
        Ok(image) => image,
        Err(error) => {
            if let Ok(mut sessions) = app.state::<QuickPasteState>().session.lock() {
                if let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) {
                    session.executing = false;
                    session.view.error = Some(error.clone());
                }
            }
            notify(app);
            return Err(error);
        }
    };

    match crate::pinned_image::open(&window, image).await {
        Ok(()) => {
            close_locked(app, &token)?;
            Ok(())
        }
        Err(error) => {
            if let Ok(mut sessions) = app.state::<QuickPasteState>().session.lock() {
                if let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) {
                    session.executing = false;
                    session.view.error = Some(error.clone());
                }
            }
            notify(app);
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn edit_quick_paste(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
) -> Result<(), AppError> {
    let _transition = TRANSITION.lock().await;
    if !window.is_focused().unwrap_or(false) {
        return Err(target_lost());
    }
    let app = window.app_handle();
    let state = app.state::<QuickPasteState>();
    let (version, active) = {
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        let item = session.slot(slot, search)?;
        if item.item.kind == ClipKind::Image {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let version = ClipVersion {
            id: item.id.clone(),
            expected_revision: item.revision.clone(),
        };
        session.executing = true;
        session.view.error = None;
        (version, session.active.clone())
    };
    // Focus main first: an intermediate external focus transition can retarget paste.
    let window_app = app.clone();
    let shown = tauri::async_runtime::spawn_blocking({
        let active = active.clone();
        move || {
            if !active.load(Ordering::Acquire) {
                return Err(target_lost());
            }
            desktop::show(&window_app, false)
        }
    })
    .await
    .unwrap_or_else(|_| Err(unavailable()));
    if let Err(error) = shown {
        if !active.load(Ordering::Acquire) || error.code == ErrorCode::TargetLost {
            let _ = close_locked(app, &token);
            return Err(error);
        }
        if let Ok(mut sessions) = state.session.lock() {
            if let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) {
                session.executing = false;
                session.view.error = Some(error.clone());
            }
        }
        notify(app);
        return Err(error);
    }
    *state.pending_edit.lock().map_err(|_| unavailable())? = Some(version);
    let closed = close_locked(app, &token);
    let _ = app.emit_to("main", EDIT_REQUESTED, ());
    closed
}

#[tauri::command]
pub fn take_pending_quick_paste_edit(
    window: WebviewWindow,
) -> Result<Option<ClipVersion>, AppError> {
    if window.label() != "main" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    window
        .app_handle()
        .state::<QuickPasteState>()
        .take_pending_edit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyboard_mode_cache_keeps_the_latest_saved_revision() {
        let state = QuickPasteState::default();
        let mut keyboard = KeyboardSnapshot {
            bindings: uclip_core::KeyBindings::default(),
            vi_mode: true,
            revision: "2".into(),
        };
        state.cache_keyboard_mode(&keyboard);
        assert!(state.vi_mode());

        keyboard.vi_mode = false;
        keyboard.revision = "1".into();
        state.cache_keyboard_mode(&keyboard);
        assert!(state.vi_mode());

        keyboard.revision = "3".into();
        state.cache_keyboard_mode(&keyboard);
        assert!(!state.vi_mode());
    }

    #[test]
    fn clamps_at_monitor_edges_including_negative_desktop_coordinates() {
        assert_eq!(panel_axis(-25, -1920, 1920, 360, 12), -397);
        assert_eq!(panel_axis(-1900, -1920, 1920, 360, 12), -1888);
        assert_eq!(panel_axis(99, 0, 100, 360, 12), 0);
    }

    #[test]
    fn digits_never_get_local_expansion() {
        for key in ["Digit0", "Digit9", "Numpad1"] {
            assert!(digit_key(key));
        }
        for key in ["KeyV", "F1", "NumpadEnter"] {
            assert!(!digit_key(key));
        }
    }

    #[test]
    fn height_follows_measured_content_until_the_monitor_limit() {
        assert_eq!(panel_height(150, 900), 150);
        assert_eq!(panel_height(80, 900), 112);
        assert_eq!(panel_height(700, 400), 400);
        assert_eq!(panel_height(700, 80), 80);
        assert_eq!(available_dimension(601, 1.5, 0.0), 400);
    }
}
