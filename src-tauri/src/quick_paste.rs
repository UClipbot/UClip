//! Native session ownership for the focused, reusable Quick Paste window.
use crate::{
    desktop,
    paste::{Editor, InvocationTarget, QuickTarget},
    AppState,
};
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
    AppError, AuxiliaryWindow, ChangeClipDeletion, ChangeClipPin, ClipKind, ClipVersion,
    CopyResult, ErrorCode, HistoryItem, HistoryQuery, KeyboardSnapshot, QuickPasteCursor,
    QuickPasteIntent, QuickPasteItem, QuickPasteOpen, QuickPastePreferences, QuickPasteSettings,
    QuickPasteSlot, QuickPasteSnapshot,
};

const LABEL: &str = "quick-paste";
const CHANGED: &str = "quick-paste-changed";
const EDIT_REQUESTED: &str = "quick-paste-edit-requested";
const ACTION_REQUESTED: &str = "quick-paste-action-requested";
static TRANSITION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
pub struct QuickPasteState {
    settings: Mutex<Option<QuickPasteSettings>>,
    session: Mutex<Option<Session>>,
    pending_edit: Mutex<Option<QuickPasteOpen>>,
    pending_action: Mutex<Option<PendingQuickPasteAction>>,
    keyboard_mode: Mutex<(u64, bool)>,
    pressed: AtomicBool,
}

struct Session {
    view: QuickPasteSnapshot,
    slots: Vec<SlotTarget>,
    search_slots: Vec<SlotTarget>,
    search_slots_ready: bool,
    include_pinned: bool,
    item_count: u32,
    search_request: Arc<AtomicU32>,
    next_page: Option<QuickPasteCursor>,
    search_query: String,
    target: Option<InvocationTarget>,
    active: Arc<AtomicBool>,
    focused: bool,
    executing: bool,
    editor: Option<Editor>,
    continuous: bool,
    published: bool,
}

struct SlotMutationTarget {
    id: String,
    revision: String,
    include_pinned: bool,
    item_count: u32,
    active: Arc<AtomicBool>,
}

// Retain only what is needed to act on a row. Search previews can span the entire history.
struct SlotTarget {
    id: String,
    revision: String,
    kind: ClipKind,
}

fn split_slots(slots: Vec<QuickPasteSlot>) -> (Vec<QuickPasteItem>, Vec<SlotTarget>) {
    slots
        .into_iter()
        .map(|slot| {
            let target = SlotTarget {
                id: slot.id,
                revision: slot.revision,
                kind: slot.item.kind,
            };
            (slot.item, target)
        })
        .unzip()
}

impl Session {
    fn advance_slot(&mut self, slot: usize) -> Result<(), AppError> {
        // mark_used increments exactly once. Never silently adopt an edit.
        let row = self.slots.get_mut(slot).ok_or_else(target_lost)?;
        row.revision = row
            .revision
            .parse::<i64>()
            .ok()
            .and_then(|r| r.checked_add(1))
            .ok_or_else(target_lost)?
            .to_string();
        Ok(())
    }

    fn detach_target(&mut self) {
        self.target = None;
        self.editor = None;
        self.view.copy_only = true;
    }

    fn pause_continuous(&mut self) {
        // Outstanding requests retain the old guard. Only a new shortcut
        // invocation can attach an editor to the next one.
        self.active.store(false, Ordering::Release);
        self.active = Arc::new(AtomicBool::new(true));
        self.detach_target();
    }

    fn finish_continuous(
        &mut self,
        slot: usize,
        result: &Result<CopyResult, AppError>,
    ) -> Result<(), AppError> {
        self.executing = false;
        self.view.error = match result {
            Ok(outcome) => {
                if outcome.usage_saved {
                    self.advance_slot(slot)?;
                }
                // A warning after publication can mean that insertion already happened.
                if !outcome.paste_requested && outcome.warning.is_some() {
                    self.detach_target();
                }
                outcome.warning.clone()
            }
            Err(error) => {
                if error.code == ErrorCode::TargetLost {
                    self.detach_target();
                }
                Some(error.clone())
            }
        };
        Ok(())
    }

    fn slot(&self, index: usize, search: Option<u32>) -> Result<&SlotTarget, AppError> {
        if self.executing || self.published || (search.is_none() && self.view.loading) {
            return Err(AppError::new(ErrorCode::Busy));
        }
        let slots = if let Some(request) = search {
            if !self.search_slots_ready || request != self.search_request.load(Ordering::Acquire) {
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

    fn begin_slot_mutation(
        &mut self,
        index: usize,
        search: Option<u32>,
    ) -> Result<SlotMutationTarget, AppError> {
        let item = self.slot(index, search)?;
        let target = SlotMutationTarget {
            id: item.id.clone(),
            revision: item.revision.clone(),
            include_pinned: self.include_pinned,
            item_count: self.item_count,
            active: self.active.clone(),
        };
        self.executing = true;
        self.view.error = None;
        Ok(target)
    }

    fn finish_slot_mutation_error(&mut self, error: AppError) {
        self.executing = false;
        self.view.error = Some(error);
    }

    fn apply_refreshed_slots(&mut self, mut slots: Vec<QuickPasteSlot>) -> Vec<ThumbnailTarget> {
        // Carry over already-decoded thumbnails for unchanged image slots to avoid visual flicker.
        for next in &mut slots {
            if next.item.kind == ClipKind::Image && next.item.thumbnail.is_none() {
                if let Some(thumbnail) = self
                    .slots
                    .iter()
                    .position(|prev| prev.id == next.id && prev.revision == next.revision)
                    .and_then(|index| self.view.items.get(index)?.thumbnail.clone())
                {
                    next.item.thumbnail = Some(thumbnail);
                }
            }
        }
        self.view.loading = false;
        self.view.error = None;
        (self.view.items, self.slots) = split_slots(slots);
        self.next_page = None;
        // Any search snapshot captured before the mutation is now stale and must not be acted on.
        self.search_slots.clear();
        self.search_slots_ready = false;
        self.executing = false;
        image_thumbnails(&self.slots, &self.view.items)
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
                assigned_shortcut: None,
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

    fn take_pending_edit(&self) -> Result<Option<QuickPasteOpen>, AppError> {
        Ok(self.pending_edit.lock().map_err(|_| unavailable())?.take())
    }

    fn take_pending_action(&self) -> Result<Option<PendingQuickPasteAction>, AppError> {
        Ok(self
            .pending_action
            .lock()
            .map_err(|_| unavailable())?
            .take())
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
            // Portal Activated is a discrete event. A missing Deactivated must not
            // suppress the next activation.
            if !desktop::wayland() && state.pressed.swap(true, Ordering::AcqRel) {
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
pub fn binding_changed(app: &tauri::AppHandle, shortcut: Shortcut, available: bool) {
    let state = app.state::<QuickPasteState>();
    if let Ok(mut settings) = state.settings.lock() {
        if let Some(current) = settings.as_mut().filter(|s| {
            s.preferences
                .shortcut
                .as_deref()
                .and_then(|v| desktop::parse_shortcut(v).ok())
                == Some(shortcut)
        }) {
            state.pressed.store(false, Ordering::Release);
            current.available = available;
            current.error = (!available).then(|| AppError::new(ErrorCode::Restricted));
        }
    };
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

pub(crate) fn can_drag(window: &WebviewWindow) -> bool {
    if !window.is_visible().unwrap_or(false) {
        return false;
    }
    let state = window.state::<QuickPasteState>();
    let Ok(sessions) = state.session.lock() else {
        return false;
    };
    sessions.as_ref().is_some_and(|session| {
        session.active.load(Ordering::Acquire) && !session.executing && !session.view.feedback_only
    })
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
    #[cfg(target_os = "linux")]
    if desktop::wayland() {
        // A temporary work-area limit must not become the saved width.
        sizes.place_panel(desired.width);
    }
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
pub fn fit_quick_paste(
    window: WebviewWindow,
    token: String,
    css_height: u32,
    device_pixel_ratio: f64,
) -> Result<(), AppError> {
    if window.label() != LABEL {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    if !device_pixel_ratio.is_finite() || device_pixel_ratio <= 0.0 {
        return Err(AppError::new(ErrorCode::InvalidInput));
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
        logical_height(css_height, device_pixel_ratio, scale),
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
    108 + rows * 62
}

/// WebKitGTK can scale CSS pixels independently of GTK's logical window units.
/// Convert through device pixels and round only the final logical height.
fn logical_height(css_height: u32, device_pixel_ratio: f64, window_scale: f64) -> u32 {
    (f64::from(css_height) * (device_pixel_ratio / window_scale)).ceil() as u32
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

fn image_thumbnails(slots: &[SlotTarget], items: &[QuickPasteItem]) -> Vec<ThumbnailTarget> {
    slots
        .iter()
        .enumerate()
        .filter(|(i, slot)| slot.kind == ClipKind::Image && items[*i].thumbnail.is_none())
        .map(|(index, slot)| (index, slot.id.clone(), slot.revision.clone()))
        .collect()
}

async fn load_thumbnails(
    app: &tauri::AppHandle,
    core: &uclip_core::CoreService,
    token: &str,
    thumbs: Vec<ThumbnailTarget>,
) -> Result<(), AppError> {
    let state = app.state::<QuickPasteState>();
    for (index, id, revision) in thumbs {
        if snapshot(app)?.is_none_or(|view| view.token != token) {
            break;
        }
        let Ok(payload) = core
            .read_quick_paste_slot(id.clone(), revision.clone())
            .await
        else {
            continue;
        };
        let detail_id = id.clone();
        let Ok(Ok(detail)) = tauri::async_runtime::spawn_blocking(move || {
            crate::clipboard::detail(detail_id, payload, true)
        })
        .await
        else {
            continue;
        };
        let updated = {
            let mut sessions = state.session.lock().map_err(|_| unavailable())?;
            let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) else {
                break;
            };
            let target_index = session
                .slots
                .get(index)
                .filter(|slot| slot.id == id && slot.revision == revision)
                .map(|_| index)
                .or_else(|| {
                    session
                        .slots
                        .iter()
                        .position(|slot| slot.id == id && slot.revision == revision)
                });
            if let Some(target_index) = target_index {
                if let Some(item) = session.view.items.get_mut(target_index) {
                    item.thumbnail = detail.image_data_url;
                }
                true
            } else {
                false
            }
        };
        if updated {
            notify(app);
        }
    }
    Ok(())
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
                (session.view.items, session.slots) = split_slots(slots);
            }
            Err(error) => session.view.error = Some(error),
        }
        image_thumbnails(&session.slots, &session.view.items)
    };
    notify(app);
    Ok(Some(thumbs))
}

async fn focus_panel(window: WebviewWindow) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(target_os = "linux")]
        let activation = (!desktop::wayland())
            .then(crate::window_activation::Activation::prepare)
            .and_then(Result::ok);
        window
            .set_focusable(true)
            .and_then(|_| window.show())
            .and_then(|_| window.set_focus())
            .map_err(|_| unavailable())?;
        #[cfg(target_os = "linux")]
        if let Some(activation) = activation {
            activation.request(&window)?;
            // A WM may ignore activation while the panel is still being mapped.
            // Reuse the original foreground identity. Never retarget the request.
            for _ in 0..6 {
                if window.is_focused().unwrap_or(false) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if !window.is_focused().unwrap_or(false) {
                activation.request(&window)?;
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| unavailable())?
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
        } else if state
            .session
            .lock()
            .map_err(|_| unavailable())?
            .as_ref()
            .is_some_and(|s| s.continuous && !s.executing)
        {
            // Only an explicit shortcut in an editor may attach a new target
            // after focus left the panel. The numbered rows stay unchanged.
            let panel = app.get_webview_window(LABEL).ok_or_else(unavailable)?;
            // A compositor shortcut can overtake the native blur event.
            // A repeated chord inside the panel must not change its target.
            for _ in 0..4 {
                if !desktop::is_active(&panel).map_err(|_| unavailable())? {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
            if desktop::is_active(&panel).map_err(|_| unavailable())? {
                return Ok(());
            }
            let receiver = app
                .state::<AppState>()
                .clipboard
                .as_ref()
                .map_err(Clone::clone)?
                .clone();
            let (target, editor) =
                tauri::async_runtime::spawn_blocking(move || receiver.panel_target())
                    .await
                    .map_err(|_| unavailable())?;
            {
                let mut guard = state.session.lock().map_err(|_| unavailable())?;
                let session = guard
                    .as_mut()
                    .filter(|s| s.view.token == current.token && s.continuous)
                    .ok_or_else(target_lost)?;
                // A delayed focus notification from the previous editor must
                // not revoke this new binding, even with the same slot token.
                session.pause_continuous();
                session.target = target;
                session.view.copy_only = editor.is_none();
                session.editor = editor;
                session.view.error = None;
            }
            notify(app);
            return focus_panel(panel).await;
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
    let (target, editor) = tauri::async_runtime::spawn_blocking(move || clipboard.panel_target())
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
            let (items, slots) = split_slots(slots);
            let thumbs = image_thumbnails(&slots, &items);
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
            ai_enabled: app
                .state::<AppState>()
                .ai
                .as_ref()
                .is_some_and(|ai| ai.enabled()),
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
        include_pinned: preferences.include_pinned,
        item_count: preferences.item_count,
        search_slots: Vec::new(),
        search_slots_ready: false,
        search_request: Arc::new(AtomicU32::new(0)),
        next_page: None,
        search_query: String::new(),
        target,
        active: Arc::new(AtomicBool::new(true)),
        focused: false,
        executing: false,
        editor,
        continuous: false,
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
        focus_panel(window.clone()).await?;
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
    load_thumbnails(app, &core, &token, thumbs).await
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
    let state = app.state::<QuickPasteState>();
    // X11 passive shortcut grabs can blur GTK without changing the foreground window.
    #[cfg(target_os = "linux")]
    if matches!(event, WindowEvent::Focused(false))
        && !desktop::wayland()
        && app
            .get_webview_window(LABEL)
            .and_then(|window| crate::window_activation::window_id(&window).ok())
            .is_some_and(crate::window_activation::is_active_window)
    {
        // A real FocusOut can also arrive just before the WM updates
        // _NET_ACTIVE_WINDOW. Recheck only the binding that saw this event.
        let binding = state.session.lock().ok().and_then(|sessions| {
            sessions
                .as_ref()
                .filter(|s| s.continuous && s.target.is_some())
                .map(|s| s.active.clone())
        });
        if let Some(binding) = binding {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(30)).await;
                if app
                    .get_webview_window(LABEL)
                    .is_some_and(|panel| desktop::is_active(&panel).unwrap_or(false))
                {
                    return;
                }
                let state = app.state::<QuickPasteState>();
                let Ok(mut sessions) = state.session.lock() else {
                    return;
                };
                if let Some(session) = sessions
                    .as_mut()
                    .filter(|s| s.continuous && Arc::ptr_eq(&s.active, &binding))
                {
                    session.pause_continuous();
                    drop(sessions);
                    notify(&app);
                }
            });
        }
        return;
    }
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
            WindowEvent::Focused(false) if session.continuous => {
                session.pause_continuous();
                drop(sessions);
                notify(app);
                return;
            }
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
    let mut settings = app
        .state::<QuickPasteState>()
        .settings()
        .ok_or_else(unavailable)?;
    settings.assigned_shortcut = settings.preferences.shortcut.as_deref().and_then(|value| {
        app.state::<desktop::DesktopState>()
            .assigned_shortcut(value)
    });
    Ok(settings)
}

#[tauri::command]
pub fn quick_paste_snapshot(app: tauri::AppHandle) -> Result<Option<QuickPasteSnapshot>, AppError> {
    snapshot(&app)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchPage {
    items: Vec<QuickPasteItem>,
    has_more: bool,
}

#[tauri::command]
pub async fn search_quick_paste(
    window: WebviewWindow,
    token: String,
    request: u32,
    query: String,
    offset: usize,
) -> Result<SearchPage, AppError> {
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
    let (cursor, latest, active) = {
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        if session.executing || session.published {
            return Err(AppError::new(ErrorCode::Busy));
        }
        let current = session.search_request.load(Ordering::Acquire);
        let cursor = if offset == 0 && request > current {
            session.search_request.store(request, Ordering::Release);
            session.search_slots.clear();
            session.next_page = None;
            session.search_query.clone_from(&query);
            session.search_slots_ready = false;
            None
        } else if offset > 0
            && request == current
            && offset == session.search_slots.len()
            && query == session.search_query
        {
            Some(
                session
                    .next_page
                    .clone()
                    .ok_or_else(|| AppError::new(ErrorCode::Conflict))?,
            )
        } else {
            return Err(AppError::new(ErrorCode::Conflict));
        };
        (
            cursor,
            session.search_request.clone(),
            session.active.clone(),
        )
    };
    let page = core
        .search_quick_paste_page(query, cursor, move || {
            active.load(Ordering::Acquire) && latest.load(Ordering::Acquire) == request
        })
        .await?;
    let mut sessions = state.session.lock().map_err(|_| unavailable())?;
    let session = sessions
        .as_mut()
        .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
        .ok_or_else(target_lost)?;
    if session.search_request.load(Ordering::Acquire) != request
        || session.search_slots.len() != offset
    {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let (items, slots) = split_slots(page.slots);
    session.search_slots.extend(slots);
    session.search_slots_ready = true;
    session.next_page = page.next;
    Ok(SearchPage {
        items,
        has_more: session.next_page.is_some(),
    })
}

#[tauri::command]
pub async fn expand_quick_paste(window: WebviewWindow, token: String) -> Result<(), AppError> {
    if window.label() != LABEL {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let _transition = TRANSITION.lock().await;
    if !desktop::is_active(&window).unwrap_or(false)
        || snapshot(window.app_handle())?.is_none_or(|s| s.token != token || s.feedback_only)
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
pub async fn set_quick_paste_continuous(
    window: WebviewWindow,
    token: String,
    enabled: bool,
) -> Result<(), AppError> {
    let _transition = TRANSITION.lock().await;
    if window.label() != LABEL || !window.is_focused().unwrap_or(false) {
        return Err(target_lost());
    }
    let state = window.state::<QuickPasteState>();
    let mut sessions = state.session.lock().map_err(|_| unavailable())?;
    let session = sessions
        .as_mut()
        .filter(|s| {
            s.view.token == token
                && s.active.load(Ordering::Acquire)
                && !s.executing
                && !s.published
                && !s.view.feedback_only
        })
        .ok_or_else(target_lost)?;
    session.continuous = enabled;
    session.view.copy_only = if enabled {
        session.editor.is_none()
    } else {
        session.target.is_none()
    };
    drop(sessions);
    notify(window.app_handle());
    Ok(())
}

#[tauri::command]
pub async fn select_quick_paste(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
    paste: Option<bool>,
    continuous: Option<bool>,
) -> Result<CopyResult, AppError> {
    let continuous = continuous.unwrap_or(false);
    let app = window.app_handle();
    let clipboard = app
        .state::<AppState>()
        .clipboard
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let (id, revision, target, active, persistent) = {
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
        if continuous && search.is_some() {
            return Err(target_lost());
        }
        let persistent = search.is_none() && (continuous || session.continuous);
        // Continuous editors accept text only. Copying an image or file must
        // neither consume the binding nor report a failed delivery.
        let target = if !paste.unwrap_or(true) || (persistent && item.kind != ClipKind::Text) {
            None
        } else if persistent {
            session.editor.clone().map(QuickTarget::Continuous)
        } else {
            session.target.map(QuickTarget::Once)
        };
        session.executing = true;
        session.continuous = persistent;
        if persistent {
            session.view.copy_only = session.editor.is_none();
        }
        (id, revision, target, session.active.clone(), persistent)
    };
    let result = clipboard
        .quick_paste(id, revision, target, active.clone())
        .await;
    let _transition = TRANSITION.lock().await;
    if persistent {
        let state = app.state::<QuickPasteState>();
        {
            let mut guard = state.session.lock().map_err(|_| unavailable())?;
            let session = guard
                .as_mut()
                .filter(|s| s.view.token == token)
                .ok_or_else(target_lost)?;
            session.finish_continuous(slot, &result)?;
        }
        notify(app);
        return result;
    }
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
            session.search_slots_ready = false;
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
    keep_open: Option<bool>,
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
        if !desktop::is_active(&window).unwrap_or(false) {
            return Err(target_lost());
        }
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        let item = session.slot(slot, search)?;
        if item.kind != ClipKind::Image {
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
    if !active.load(Ordering::Acquire) || !desktop::is_active(&window).unwrap_or(false) {
        let _ = close_locked(app, &token);
        return Err(target_lost());
    }
    let keep_open = keep_open.unwrap_or(false);
    let result = match image {
        Ok(image) => crate::pinned_image::open(&window, image, !keep_open).await,
        Err(error) => Err(error),
    };
    if result.is_ok() && !keep_open {
        return close_locked(app, &token);
    }
    {
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        if let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) {
            session.executing = false;
            session.view.error = result.as_ref().err().cloned();
        }
    }
    // A real blur during open was deferred while the session was executing.
    if !active.load(Ordering::Acquire) {
        close_locked(app, &token)?;
    } else {
        notify(app);
    }
    result
}

async fn mutate_quick_paste_slot<F, Fut>(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
    mutate: F,
) -> Result<Option<QuickPasteSnapshot>, AppError>
where
    F: FnOnce(uclip_core::CoreService, String, String) -> Fut,
    Fut: std::future::Future<Output = Result<(), AppError>>,
{
    if window.label() != LABEL {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let app = window.app_handle();
    let core = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clone();
    let target = {
        let _transition = TRANSITION.lock().await;
        if !desktop::is_active(&window).unwrap_or(false) {
            return Err(target_lost());
        }
        let state = app.state::<QuickPasteState>();
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        session.begin_slot_mutation(slot, search)?
    };

    let outcome = mutate(core.clone(), target.id, target.revision).await;
    if let Err(error) = outcome {
        let _transition = TRANSITION.lock().await;
        if !target.active.load(Ordering::Acquire) || !desktop::is_active(&window).unwrap_or(false) {
            let _ = close_locked(app, &token);
            return Err(error);
        }
        {
            let state = app.state::<QuickPasteState>();
            let mut sessions = state.session.lock().map_err(|_| unavailable())?;
            if let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) {
                session.finish_slot_mutation_error(error.clone());
            }
        }
        notify(app);
        return Err(error);
    }

    if !target.active.load(Ordering::Acquire) || !desktop::is_active(&window).unwrap_or(false) {
        let _transition = TRANSITION.lock().await;
        close_locked(app, &token)?;
        return Ok(None);
    }

    let reloaded = core
        .quick_paste_slots(target.include_pinned, target.item_count)
        .await;

    let (next_view, thumbs) = {
        let _transition = TRANSITION.lock().await;
        if !target.active.load(Ordering::Acquire) || !desktop::is_active(&window).unwrap_or(false) {
            close_locked(app, &token)?;
            return Ok(None);
        }
        match reloaded {
            Ok(slots) => {
                let state = app.state::<QuickPasteState>();
                let mut sessions = state.session.lock().map_err(|_| unavailable())?;
                let Some(session) = sessions.as_mut().filter(|s| s.view.token == token) else {
                    return Ok(None);
                };
                let thumbs = session.apply_refreshed_slots(slots);
                (session.view.clone(), thumbs)
            }
            Err(error) => {
                // Mutation already succeeded; close rather than keeping stale slots interactive.
                let _ = close_locked(app, &token);
                return Err(error);
            }
        }
    };
    notify(app);
    if !thumbs.is_empty() {
        let thumb_app = app.clone();
        let thumb_core = core.clone();
        let thumb_token = token.clone();
        tauri::async_runtime::spawn(async move {
            let _ = load_thumbnails(&thumb_app, &thumb_core, &thumb_token, thumbs).await;
        });
    }
    Ok(Some(next_view))
}

#[tauri::command]
pub async fn change_quick_paste_pin(
    window: WebviewWindow,
    token: String,
    slot: usize,
    pinned: bool,
    search: Option<u32>,
) -> Result<Option<QuickPasteSnapshot>, AppError> {
    mutate_quick_paste_slot(
        window,
        token,
        slot,
        search,
        move |core, id, revision| async move {
            core.change_clip_pin(ChangeClipPin {
                id,
                expected_revision: revision,
                pinned,
            })
            .await
            .map(|_| ())
        },
    )
    .await
}

#[tauri::command]
pub async fn trash_quick_paste_item(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
) -> Result<Option<QuickPasteSnapshot>, AppError> {
    mutate_quick_paste_slot(
        window,
        token,
        slot,
        search,
        |core, id, revision| async move {
            core.change_clip_deletion(ChangeClipDeletion {
                id,
                expected_revision: revision,
                deleted: true,
            })
            .await
            .map(|_| ())
        },
    )
    .await
}

async fn focus_main(
    app: &tauri::AppHandle,
    token: &str,
    active: Arc<AtomicBool>,
) -> Result<(), AppError> {
    let state = app.state::<QuickPasteState>();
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
            let _ = close_locked(app, token);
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
    Ok(())
}

#[tauri::command]
pub async fn edit_quick_paste(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
    intent: Option<QuickPasteIntent>,
) -> Result<(), AppError> {
    let intent = intent.unwrap_or(QuickPasteIntent::Edit);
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
        if (intent == QuickPasteIntent::Edit && item.kind == ClipKind::Image)
            || (intent == QuickPasteIntent::Ai
                && (!session.view.ai_enabled || item.kind == ClipKind::Files))
        {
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
    focus_main(app, &token, active).await?;
    *state.pending_edit.lock().map_err(|_| unavailable())? = Some(QuickPasteOpen {
        clip: version,
        intent,
        position: None,
    });
    let closed = close_locked(app, &token);
    let _ = app.emit_to("main", EDIT_REQUESTED, ());
    closed
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RecordAction {
    Preview,
    Edit,
    Translate,
    Note,
    Pin,
    Delete,
    Move,
    CopyToCollection,
    Upload,
    Download,
    Plugin {
        plugin: String,
        digest: String,
        action: String,
    },
}

#[derive(serde::Serialize)]
pub struct PendingQuickPasteAction {
    item: HistoryItem,
    action: RecordAction,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickPasteMenu {
    pinned: bool,
    has_note: bool,
    has_collections: bool,
    plugins: Option<Vec<crate::plugins::MenuPlugin>>,
}

// The panel can only target a slot in its own current result set. IDs and revisions
// are resolved here, never supplied by the WebView.
fn slot_version(
    window: &WebviewWindow,
    token: &str,
    slot: usize,
    search: Option<u32>,
) -> Result<ClipVersion, AppError> {
    if window.label() != LABEL || !window.is_focused().unwrap_or(false) {
        return Err(target_lost());
    }
    let state = window.state::<QuickPasteState>();
    let sessions = state.session.lock().map_err(|_| unavailable())?;
    let session = sessions
        .as_ref()
        .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
        .ok_or_else(target_lost)?;
    let item = session.slot(slot, search)?;
    Ok(ClipVersion {
        id: item.id.clone(),
        expected_revision: item.revision.clone(),
    })
}

#[tauri::command]
pub async fn quick_paste_menu(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
) -> Result<QuickPasteMenu, AppError> {
    let clip = slot_version(&window, &token, slot, search)?;
    let state = window.state::<AppState>();
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let item = core.quick_paste_item(clip).await?;
    let has_collections = !core.collections().await?.items.is_empty();
    let plugins = if item.kind == ClipKind::Files {
        Some(Vec::new())
    } else {
        window.state::<crate::plugins::Host>().menu_plugins()
    };
    slot_version(&window, &token, slot, search)?;
    Ok(QuickPasteMenu {
        pinned: item.pinned,
        has_note: item.note.is_some(),
        has_collections,
        plugins,
    })
}

#[tauri::command]
pub async fn quick_paste_file_status(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
) -> Result<uclip_core::RemoteFileStatus, AppError> {
    let clip = slot_version(&window, &token, slot, search)?;
    let status = crate::commands::remote_file_status(window.state::<AppState>(), clip).await?;
    slot_version(&window, &token, slot, search)?;
    Ok(status)
}

#[tauri::command]
pub async fn open_quick_paste_item(
    window: WebviewWindow,
    token: String,
    slot: usize,
    search: Option<u32>,
    action: RecordAction,
) -> Result<(), AppError> {
    let version = slot_version(&window, &token, slot, search)?;
    let app = window.app_handle();
    let item = app
        .state::<AppState>()
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .quick_paste_item(version)
        .await?;
    let _transition = TRANSITION.lock().await;
    if !window.is_focused().unwrap_or(false) {
        return Err(target_lost());
    }
    let state = app.state::<QuickPasteState>();
    let active = {
        let mut sessions = state.session.lock().map_err(|_| unavailable())?;
        let session = sessions
            .as_mut()
            .filter(|s| s.view.token == token && s.active.load(Ordering::Acquire))
            .ok_or_else(target_lost)?;
        let current = session.slot(slot, search)?;
        if current.id != item.id || current.revision != item.revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let allowed = match action {
            RecordAction::Edit => item.kind != ClipKind::Image,
            RecordAction::Translate => item.kind == ClipKind::Text,
            RecordAction::Upload | RecordAction::Download => item.kind == ClipKind::Files,
            RecordAction::Plugin { .. } => item.kind != ClipKind::Files,
            _ => true,
        };
        if !allowed {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        session.executing = true;
        session.view.error = None;
        session.active.clone()
    };
    focus_main(app, &token, active).await?;
    *state.pending_action.lock().map_err(|_| unavailable())? =
        Some(PendingQuickPasteAction { item, action });
    let closed = close_locked(app, &token);
    let _ = app.emit_to("main", ACTION_REQUESTED, ());
    closed
}

#[tauri::command]
pub async fn take_pending_quick_paste_edit(
    window: WebviewWindow,
) -> Result<Option<QuickPasteOpen>, AppError> {
    if window.label() != "main" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let Some(mut pending) = window.state::<QuickPasteState>().take_pending_edit()? else {
        return Ok(None);
    };
    if pending.intent != QuickPasteIntent::Edit {
        // Quick results can come from a different filter, order and virtual page.
        // Locate in All History. The main window checks the ID and revision again.
        let core = window
            .state::<AppState>()
            .core
            .as_ref()
            .map_err(Clone::clone)?
            .clone();
        pending.position = core
            .history_position(
                HistoryQuery {
                    query: String::new(),
                    regex: false,
                    kind: None,
                    pinned_only: false,
                    collection_id: None,
                    offset: 0,
                    expected_revision: None,
                },
                false,
                pending.clip.id.clone(),
            )
            .await?;
    }
    Ok(Some(pending))
}

#[tauri::command]
pub fn take_pending_quick_paste_action(
    window: WebviewWindow,
) -> Result<Option<PendingQuickPasteAction>, AppError> {
    if window.label() != "main" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    window
        .app_handle()
        .state::<QuickPasteState>()
        .take_pending_action()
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
    fn five_row_panel_accounts_for_webview_and_native_scale() {
        // At 168 DPI on X11, 310 native pixels only expose 177 CSS pixels.
        assert_eq!(logical_height(310, 1.75, 1.0), 543);
        assert_eq!(logical_height(310, 1.75, 2.0), 272);
        for scale in [1.0, 1.1, 1.25, 1.75, 2.0] {
            assert_eq!(logical_height(310, scale, scale), 310);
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

    fn make_slot(
        id: &str,
        revision: &str,
        kind: ClipKind,
        text: &str,
        pinned: bool,
        thumbnail: Option<&str>,
    ) -> QuickPasteSlot {
        QuickPasteSlot {
            id: id.into(),
            revision: revision.into(),
            item: QuickPasteItem {
                manual: false,
                pinned,
                source_host: Some("workstation".into()),
                source_app: Some("Terminal".into()),
                captured_at: "1734864000000".into(),
                kind,
                text: text.into(),
                search_match: None,
                file_count: None,
                thumbnail: thumbnail.map(Into::into),
                original_position: None,
            },
        }
    }

    fn make_session(slots: Vec<QuickPasteSlot>) -> Session {
        let (items, slots) = split_slots(slots);
        Session {
            view: QuickPasteSnapshot {
                ai_enabled: false,
                token: "tok-1".into(),
                items,
                loading: false,
                copy_only: false,
                feedback_only: false,
                final_key: Some("KeyV".into()),
                main_shortcut: "Ctrl+Shift+V".into(),
                main_code: "KeyV".into(),
                quick_code: "KeyV".into(),
                main_modifiers: 3,
                quick_modifiers: 3,
                vi_mode: false,
                error: None,
                result: None,
            },
            slots,
            search_slots: Vec::new(),
            search_slots_ready: false,
            search_request: Arc::new(AtomicU32::new(0)),
            next_page: None,
            search_query: String::new(),
            include_pinned: true,
            item_count: 5,
            target: None,
            active: Arc::new(AtomicBool::new(true)),
            focused: true,
            executing: false,
            editor: None,
            continuous: false,
            published: false,
        }
    }

    #[test]
    fn continuous_blur_revokes_in_flight_work_but_preserves_the_panel() {
        let mut session = make_session(vec![make_slot(
            "a",
            "1",
            ClipKind::Text,
            "first",
            false,
            None,
        )]);
        session.continuous = true;
        session.executing = true;
        let pending = session.active.clone();
        session.pause_continuous();
        assert!(!pending.load(Ordering::Acquire));
        assert!(session.active.load(Ordering::Acquire));
        assert!(session.continuous && session.view.copy_only && session.executing);
        session.finish_continuous(0, &Err(target_lost())).unwrap();
        assert!(session.slot(0, None).is_ok());
        assert_eq!(session.view.token, "tok-1");
    }

    #[test]
    fn continuous_selection_reuses_slots_until_cancelled_even_after_a_warning() {
        let mut session = make_session(vec![make_slot(
            "a",
            "1",
            ClipKind::Text,
            "first",
            false,
            None,
        )]);
        session.continuous = true;
        for (expected, warning) in [
            ("2", None),
            ("3", Some(AppError::new(ErrorCode::PasteUnconfirmed))),
            ("4", None),
        ] {
            session.executing = true;
            session
                .finish_continuous(
                    0,
                    &Ok(CopyResult {
                        copied: true,
                        usage_saved: true,
                        paste_requested: expected == "2",
                        warning: warning.clone(),
                    }),
                )
                .unwrap();
            assert_eq!(session.view.error, warning);
            assert_eq!(session.slot(0, None).unwrap().revision, expected);
            assert_eq!(session.view.copy_only, expected != "2");
            assert!(
                session.continuous && !session.view.feedback_only && session.view.result.is_none()
            );
        }
        session.finish_continuous(0, &Err(target_lost())).unwrap();
        assert_eq!(session.slot(0, None).unwrap().revision, "4");
        assert!(session.continuous && session.view.copy_only);
    }

    #[test]
    fn session_slot_mutation_guards_busy_stale_search_and_bounds() {
        let mut session = make_session(vec![make_slot(
            "11111111-1111-1111-1111-111111111111",
            "1",
            ClipKind::Text,
            "first",
            false,
            None,
        )]);

        session.view.loading = true;
        assert_eq!(
            session.begin_slot_mutation(0, None).err().map(|e| e.code),
            Some(ErrorCode::Busy)
        );
        session.view.loading = false;

        session.published = true;
        assert_eq!(
            session.begin_slot_mutation(0, None).err().map(|e| e.code),
            Some(ErrorCode::Busy)
        );
        session.published = false;

        // Unready or mismatched search request returns Conflict.
        session.search_request.store(2, Ordering::Release);
        assert_eq!(
            session
                .begin_slot_mutation(0, Some(2))
                .err()
                .map(|e| e.code),
            Some(ErrorCode::Conflict)
        );
        session.search_slots_ready = true;
        assert_eq!(
            session
                .begin_slot_mutation(0, Some(1))
                .err()
                .map(|e| e.code),
            Some(ErrorCode::Conflict)
        );

        // Out-of-bounds slot returns InvalidInput.
        assert_eq!(
            session.begin_slot_mutation(3, None).err().map(|e| e.code),
            Some(ErrorCode::InvalidInput)
        );

        // Valid slot sets executing and rejects concurrent mutations.
        let target = session.begin_slot_mutation(0, None).unwrap();
        assert_eq!(target.id, "11111111-1111-1111-1111-111111111111");
        assert_eq!(target.revision, "1");
        assert!(session.executing);
        assert_eq!(
            session.begin_slot_mutation(0, None).err().map(|e| e.code),
            Some(ErrorCode::Busy)
        );

        // Failed mutation clears executing and preserves error on snapshot.
        session.finish_slot_mutation_error(AppError::new(ErrorCode::Conflict));
        assert!(!session.executing);
        assert_eq!(
            session.view.error.as_ref().map(|e| e.code),
            Some(ErrorCode::Conflict)
        );
    }

    #[test]
    fn session_refresh_preserves_unchanged_thumbnails_and_invalidates_search_slots() {
        let img_a = "11111111-1111-1111-1111-111111111111";
        let img_b = "22222222-2222-2222-2222-222222222222";
        let mut session = make_session(vec![make_slot(
            img_a,
            "1",
            ClipKind::Image,
            "Image",
            false,
            Some("data:image/png;base64,AAA"),
        )]);
        session.search_request.store(4, Ordering::Release);
        session.search_slots = split_slots(vec![make_slot(
            img_a,
            "1",
            ClipKind::Image,
            "Image",
            false,
            None,
        )])
        .1;
        session.search_slots_ready = true;
        session.executing = true;

        let thumbs = session.apply_refreshed_slots(vec![
            make_slot(img_a, "1", ClipKind::Image, "Image", false, None),
            make_slot(img_b, "2", ClipKind::Image, "Image 2", true, None),
        ]);

        assert!(!session.executing);
        assert_eq!(
            session.view.items[0].thumbnail.as_deref(),
            Some("data:image/png;base64,AAA")
        );
        assert_eq!(session.view.items[1].thumbnail, None);
        assert_eq!(thumbs, vec![(1, img_b.into(), "2".into())]);
        assert!(session.search_slots.is_empty());
        assert!(!session.search_slots_ready);
        assert_eq!(
            session.slot(0, Some(4)).err().map(|e| e.code),
            Some(ErrorCode::Conflict)
        );
    }

    #[tokio::test]
    async fn core_pin_and_trash_enforce_quick_paste_snapshot_revisions() {
        let dir = tempfile::TempDir::new().unwrap();
        let core = uclip_core::CoreService::open(dir.path().join("quick-paste.sqlite3"))
            .await
            .unwrap();
        core.create_text("first item".into()).await.unwrap();
        core.create_text("second item".into()).await.unwrap();

        let initial = core.quick_paste_slots(true, 5).await.unwrap();
        assert_eq!(initial.len(), 2);
        let mut session = make_session(initial);

        let pin_target = session.begin_slot_mutation(0, None).unwrap();
        let pin_snapshot = core
            .change_clip_pin(ChangeClipPin {
                id: pin_target.id.clone(),
                expected_revision: pin_target.revision.clone(),
                pinned: true,
            })
            .await
            .unwrap();
        assert!(pin_snapshot.pinned);
        assert_ne!(pin_snapshot.revision, pin_target.revision);

        // Stale snapshot revision must fail with Conflict rather than mutating the wrong version.
        let stale = core
            .change_clip_pin(ChangeClipPin {
                id: pin_target.id.clone(),
                expected_revision: pin_target.revision.clone(),
                pinned: false,
            })
            .await;
        assert_eq!(stale.err().map(|e| e.code), Some(ErrorCode::Conflict));

        let refreshed = core.quick_paste_slots(true, 5).await.unwrap();
        assert!(refreshed[0].item.pinned);
        session.apply_refreshed_slots(refreshed);

        let trash_target = session.begin_slot_mutation(0, None).unwrap();
        let trashed = core
            .change_clip_deletion(ChangeClipDeletion {
                id: trash_target.id.clone(),
                expected_revision: trash_target.revision.clone(),
                deleted: true,
            })
            .await
            .unwrap();
        assert!(trashed.deleted);

        let after_trash = core.quick_paste_slots(true, 5).await.unwrap();
        assert_eq!(after_trash.len(), 1);
        assert_ne!(after_trash[0].id, trash_target.id);
    }
}
