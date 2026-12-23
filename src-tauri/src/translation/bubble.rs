//! Opt-in floating translate button triggered after text selection.
//!
//! This module only detects selection gestures and manages the small
//! non-focusing floating button window. It never reads or stores selected text
//! or clipboard contents in the background; actual selection reading happens
//! only when the user clicks the button and `super::trigger(&app)` runs.

use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::Duration,
};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const LABEL: &str = "translate-button";
const WINDOW_URL: &str = "index.html?window=translate-button";
const BUBBLE_WIDTH: f64 = 76.0;
const BUBBLE_HEIGHT: f64 = 32.0;
const CURSOR_OFFSET_X: f64 = 12.0;
const CURSOR_OFFSET_Y: f64 = 14.0;
const EDGE_MARGIN: f64 = 8.0;
const AUTO_HIDE_DELAY: Duration = Duration::from_secs(5);
const DEBOUNCE_DELAY: Duration = Duration::from_millis(140);
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const MIN_DRAG_DISTANCE: f64 = 10.0;

#[cfg(not(target_os = "macos"))]
type Anchor = tauri::PhysicalPosition<f64>;
#[cfg(target_os = "macos")]
type Anchor = objc2_foundation::NSPoint;

static STATE: OnceLock<Mutex<BubbleState>> = OnceLock::new();
static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
struct BubbleState {
    enabled: bool,
    generation: u64,
    visible_generation: Option<u64>,
    last_rect: Option<[f64; 4]>,
    worker_stop: Option<Arc<AtomicBool>>,
}

impl BubbleState {
    fn begin_show(&mut self, stop: &Arc<AtomicBool>) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let active = self.worker_stop.as_ref()?;
        if !Arc::ptr_eq(active, stop) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        Some(self.generation)
    }

    fn is_current(&self, generation: u64) -> bool {
        self.enabled && self.generation == generation
    }

    fn mark_visible(&mut self, generation: u64, rect: Option<[f64; 4]>) -> bool {
        if !self.is_current(generation) {
            return false;
        }
        self.visible_generation = Some(generation);
        self.last_rect = rect;
        true
    }

    fn dismiss(&mut self, expected_generation: Option<u64>) -> bool {
        if let Some(expected) = expected_generation {
            if self.generation != expected || self.visible_generation != Some(expected) {
                return false;
            }
        } else {
            self.generation = self.generation.wrapping_add(1);
        }
        self.visible_generation = None;
        self.last_rect = None;
        true
    }

    fn consume_trigger(&mut self) -> bool {
        if !self.enabled || self.visible_generation.is_none() {
            return false;
        }
        self.generation = self.generation.wrapping_add(1);
        self.visible_generation = None;
        self.last_rect = None;
        true
    }

    fn disable(&mut self) -> Option<Arc<AtomicBool>> {
        self.enabled = false;
        self.generation = self.generation.wrapping_add(1);
        self.visible_generation = None;
        self.last_rect = None;
        self.worker_stop.take()
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        if self.visible_generation.is_none() {
            return false;
        }
        self.last_rect
            .is_some_and(|[rx, ry, rw, rh]| x >= rx && x <= rx + rw && y >= ry && y <= ry + rh)
    }
}

fn state() -> &'static Mutex<BubbleState> {
    STATE.get_or_init(|| Mutex::new(BubbleState::default()))
}

fn supported() -> bool {
    #[cfg(target_os = "linux")]
    {
        !crate::desktop::wayland()
    }
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    {
        true
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

/// Enables or disables background selection detection and the floating button.
///
/// Safe to toggle repeatedly from any thread without blocking the main thread.
/// Defaults to disabled. On Wayland (where top-level windows cannot be placed
/// near the pointer), enabling is a no-op.
pub(super) fn set_enabled(app: &AppHandle, enabled: bool) {
    if !enabled || !supported() {
        let old_stop = state().lock().ok().and_then(|mut s| s.disable());
        if let Some(stop) = old_stop {
            stop.store(true, Ordering::SeqCst);
        }
        hide_window(app);
        return;
    }

    let stop = {
        let Ok(mut guard) = state().lock() else {
            return;
        };
        if guard.enabled && guard.worker_stop.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        guard.enabled = true;
        guard.worker_stop = Some(stop.clone());
        stop
    };

    let worker_app = app.clone();
    let worker_stop = stop.clone();
    let spawned = std::thread::Builder::new()
        .name("uclip-translate-bubble".into())
        .spawn(move || detector::run(worker_app, worker_stop));

    if spawned.is_err() {
        clear_worker_stop(&stop, true);
    }
}

/// Triggered when the user clicks the floating translate button.
///
/// Hides the bubble and invokes `super::trigger(&app)` only when an active
/// floating button window is currently valid.
#[tauri::command]
pub(crate) fn translate_button(app: AppHandle) {
    if app.get_webview_window(LABEL).is_none() {
        return;
    }
    let valid = state()
        .lock()
        .ok()
        .is_some_and(|mut guard| guard.consume_trigger());
    if !valid {
        return;
    }
    hide_window(&app);
    super::trigger(&app);
}

fn clear_worker_stop(stop: &Arc<AtomicBool>, reset_enabled: bool) {
    if let Ok(mut guard) = state().lock() {
        if guard
            .worker_stop
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, stop))
        {
            guard.worker_stop = None;
            if reset_enabled {
                guard.enabled = false;
            }
        }
    }
}

fn bubble_contains(x: f64, y: f64) -> bool {
    state()
        .lock()
        .ok()
        .is_some_and(|guard| guard.contains(x, y))
}

fn is_current_generation(generation: u64) -> bool {
    state()
        .lock()
        .ok()
        .is_some_and(|guard| guard.is_current(generation))
}

fn on_selection_detected(app: &AppHandle, stop: &Arc<AtomicBool>, anchor: Anchor) {
    if stop.load(Ordering::Acquire) || super::active_digest(app).is_none() {
        return;
    }
    let Some(generation) = state()
        .lock()
        .ok()
        .and_then(|mut guard| guard.begin_show(stop))
    else {
        return;
    };
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        show_for_generation(handle, generation, anchor).await;
    });
}

async fn show_for_generation(app: AppHandle, generation: u64, anchor: Anchor) {
    let _opening = OPENING.lock().await;
    if !is_current_generation(generation) {
        return;
    }
    let window = match app.get_webview_window(LABEL) {
        Some(window) => window,
        None => match build_window(&app) {
            Ok(window) => window,
            Err(_) => return,
        },
    };
    if !is_current_generation(generation) {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !is_current_generation(generation) {
            return;
        }
        let placed_rect = position_window(&window, anchor);
        apply_non_focusing_attrs(&window);
        if crate::desktop::show_without_focus(&window).is_err() {
            return;
        }
        #[cfg(target_os = "windows")]
        raise_topmost_no_activate(&window);

        let committed = state()
            .lock()
            .ok()
            .is_some_and(|mut guard| guard.mark_visible(generation, placed_rect));
        if !committed {
            hide_window_on_main_thread(&window);
            return;
        }
        let timer_app = handle.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(AUTO_HIDE_DELAY).await;
            hide(&timer_app, Some(generation));
        });
    });
}

fn build_window(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let language = if app
        .state::<crate::desktop::DesktopState>()
        .ui_language
        .load(Ordering::SeqCst)
        == 2
    {
        "zh-CN"
    } else {
        "en"
    };
    let builder = WebviewWindowBuilder::new(
        app,
        LABEL,
        WebviewUrl::App(format!("{WINDOW_URL}&lang={language}").into()),
    )
    .title("")
    .inner_size(BUBBLE_WIDTH, BUBBLE_HEIGHT)
    .min_inner_size(BUBBLE_WIDTH, BUBBLE_HEIGHT)
    .max_inner_size(BUBBLE_WIDTH, BUBBLE_HEIGHT)
    .resizable(false)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .minimizable(false)
    .maximizable(false)
    .focused(false)
    .focusable(false)
    .visible(false)
    .accept_first_mouse(true)
    .on_navigation(local_navigation);

    #[cfg(target_os = "linux")]
    let builder = builder.transparent(true);
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let builder = builder.transparent(true).shadow(false);

    let window = builder.build()?;
    let handle = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide(&handle, None);
        }
        WindowEvent::Destroyed => {
            if let Ok(mut guard) = state().lock() {
                guard.dismiss(None);
            }
        }
        _ => {}
    });
    Ok(window)
}

fn apply_non_focusing_attrs(window: &WebviewWindow) {
    #[cfg(target_os = "linux")]
    if let Ok(gtk_window) = window.gtk_window() {
        use gtk::prelude::*;
        gtk_window.set_size_request(BUBBLE_WIDTH as i32, BUBBLE_HEIGHT as i32);
        gtk_window.set_default_size(BUBBLE_WIDTH as i32, BUBBLE_HEIGHT as i32);
        gtk_window.set_accept_focus(false);
        gtk_window.set_focus_on_map(false);
        gtk_window.set_skip_taskbar_hint(true);
        gtk_window.set_skip_pager_hint(true);
        gtk_window.set_keep_above(true);
    }
    #[cfg(target_os = "macos")]
    if let Ok(pointer) = window.ns_window() {
        use objc2_app_kit::{NSFloatingWindowLevel, NSWindow, NSWindowCollectionBehavior};
        // SAFETY: invoked on the macOS main thread for a live Tauri WebviewWindow.
        if let Some(native) = unsafe { pointer.cast::<NSWindow>().as_ref() } {
            native.setLevel(NSFloatingWindowLevel);
            native.setCollectionBehavior(
                NSWindowCollectionBehavior::CanJoinAllSpaces
                    | NSWindowCollectionBehavior::FullScreenAuxiliary
                    | NSWindowCollectionBehavior::IgnoresCycle,
            );
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = window;
}

#[cfg(target_os = "windows")]
fn raise_topmost_no_activate(window: &WebviewWindow) {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        },
    };
    if let Ok(handle) = window.hwnd() {
        // SAFETY: runs on the UI thread with a live HWND; raises z-order without activating.
        let _ = unsafe {
            SetWindowPos(
                HWND(handle.0),
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }
}

pub(super) fn hide(app: &AppHandle, expected_generation: Option<u64>) {
    let should_hide = state()
        .lock()
        .ok()
        .is_some_and(|mut guard| guard.dismiss(expected_generation));
    if should_hide {
        hide_window(app);
    }
}

fn hide_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let _ = app.run_on_main_thread(move || {
        if state()
            .lock()
            .ok()
            .is_some_and(|guard| guard.visible_generation.is_some())
        {
            return;
        }
        hide_window_on_main_thread(&window);
    });
}

fn hide_window_on_main_thread(window: &WebviewWindow) {
    #[cfg(target_os = "windows")]
    if let Ok(handle) = window.hwnd() {
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{ShowWindow, SW_HIDE},
        };
        // Showing with SW_SHOWNOACTIVATE bypasses Tao's cached visibility flag.
        // SAFETY: the live HWND is accessed on its owning UI thread.
        let _ = unsafe { ShowWindow(HWND(handle.0), SW_HIDE) };
    }
    #[cfg(target_os = "macos")]
    if let Ok(pointer) = window.ns_window() {
        use objc2_app_kit::NSWindow;
        // SAFETY: invoked on the macOS main thread for a live Tauri WebviewWindow.
        if let Some(native) = unsafe { pointer.cast::<NSWindow>().as_ref() } {
            native.orderOut(None);
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let _ = window.hide();
}

#[cfg(not(target_os = "macos"))]
fn position_window(window: &WebviewWindow, cursor: Anchor) -> Option<[f64; 4]> {
    let monitor = window
        .monitor_from_point(cursor.x, cursor.y)
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| {
            window
                .available_monitors()
                .ok()
                .and_then(|list| list.into_iter().next())
        })?;
    let work = monitor.work_area();
    let scale = monitor.scale_factor();
    let size = [BUBBLE_WIDTH * scale, BUBBLE_HEIGHT * scale];
    let pos = place_top_down(
        [cursor.x, cursor.y],
        [f64::from(work.position.x), f64::from(work.position.y)],
        [f64::from(work.size.width), f64::from(work.size.height)],
        size,
        [CURSOR_OFFSET_X * scale, CURSOR_OFFSET_Y * scale],
        EDGE_MARGIN * scale,
    );
    let _ = window.set_size(tauri::LogicalSize::new(BUBBLE_WIDTH, BUBBLE_HEIGHT));
    let _ = window.set_position(tauri::PhysicalPosition::new(
        pos[0].round() as i32,
        pos[1].round() as i32,
    ));
    Some([pos[0], pos[1], size[0], size[1]])
}

#[cfg(target_os = "macos")]
fn position_window(window: &WebviewWindow, cursor: Anchor) -> Option<[f64; 4]> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSScreen, NSWindow};
    use objc2_foundation::NSPoint;

    let main = MainThreadMarker::new()?;
    let pointer = window.ns_window().ok()?;
    // SAFETY: runs on the macOS main thread with a live Tauri WebviewWindow.
    let native = unsafe { pointer.cast::<NSWindow>().as_ref() }?;
    let screens = NSScreen::screens(main);
    let screen = screens
        .iter()
        .find(|screen| {
            let frame = screen.frame();
            cursor.x >= frame.origin.x
                && cursor.x < frame.origin.x + frame.size.width
                && cursor.y >= frame.origin.y
                && cursor.y < frame.origin.y + frame.size.height
        })
        .or_else(|| NSScreen::mainScreen(main))
        .or_else(|| screens.iter().next())?;
    let work = screen.visibleFrame();
    let work_top = work.origin.y + work.size.height;
    let pos = place_top_down(
        [cursor.x, -cursor.y],
        [work.origin.x, -work_top],
        [work.size.width, work.size.height],
        [BUBBLE_WIDTH, BUBBLE_HEIGHT],
        [CURSOR_OFFSET_X, CURSOR_OFFSET_Y],
        EDGE_MARGIN,
    );
    let top_y = -pos[1];
    native.setFrameTopLeftPoint(NSPoint::new(pos[0], top_y));
    Some([pos[0], top_y - BUBBLE_HEIGHT, BUBBLE_WIDTH, BUBBLE_HEIGHT])
}

fn place_top_down(
    cursor: [f64; 2],
    work_origin: [f64; 2],
    work_size: [f64; 2],
    size: [f64; 2],
    offset: [f64; 2],
    margin: f64,
) -> [f64; 2] {
    let min_x = work_origin[0] + margin;
    let max_x = (work_origin[0] + work_size[0] - size[0] - margin).max(min_x);
    let preferred_x = if cursor[0] + offset[0] <= max_x {
        cursor[0] + offset[0]
    } else {
        cursor[0] - size[0] - offset[0]
    };

    let min_y = work_origin[1] + margin;
    let max_y = (work_origin[1] + work_size[1] - size[1] - margin).max(min_y);
    let preferred_y = if cursor[1] + offset[1] <= max_y {
        cursor[1] + offset[1]
    } else {
        cursor[1] - size[1] - offset[1]
    };

    [
        preferred_x.clamp(min_x, max_x),
        preferred_y.clamp(min_y, max_y),
    ]
}

use crate::local_navigation;

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos", test))]
#[derive(Clone, Copy, Debug)]
struct DragSample {
    pos: [f64; 2],
    primary_down: bool,
    other_button_down: bool,
    disallowed_modifiers: bool,
    blocked: bool,
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos", test))]
#[derive(Clone, Copy, Debug)]
enum DragPhase {
    WaitRelease,
    Idle,
    Pressed {
        start: [f64; 2],
        invalid: bool,
    },
    Debounce {
        pos: [f64; 2],
        deadline: std::time::Instant,
    },
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos", test))]
struct DragTracker {
    phase: DragPhase,
}

#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos", test))]
impl DragTracker {
    fn new() -> Self {
        Self {
            phase: DragPhase::WaitRelease,
        }
    }

    fn update(&mut self, sample: DragSample, now: std::time::Instant) -> Option<[f64; 2]> {
        match self.phase {
            DragPhase::WaitRelease => {
                if !sample.primary_down {
                    self.phase = DragPhase::Idle;
                }
                None
            }
            DragPhase::Idle => {
                if sample.primary_down {
                    let invalid =
                        sample.blocked || sample.other_button_down || sample.disallowed_modifiers;
                    self.phase = DragPhase::Pressed {
                        start: sample.pos,
                        invalid,
                    };
                }
                None
            }
            DragPhase::Pressed { start, invalid } => {
                let invalid = invalid
                    || sample.blocked
                    || sample.other_button_down
                    || sample.disallowed_modifiers;
                if sample.primary_down {
                    self.phase = DragPhase::Pressed { start, invalid };
                } else {
                    let dx = sample.pos[0] - start[0];
                    let dy = sample.pos[1] - start[1];
                    let dragged = dx * dx + dy * dy >= MIN_DRAG_DISTANCE * MIN_DRAG_DISTANCE;
                    if !invalid && dragged {
                        self.phase = DragPhase::Debounce {
                            pos: sample.pos,
                            deadline: now + DEBOUNCE_DELAY,
                        };
                    } else {
                        self.phase = DragPhase::Idle;
                    }
                }
                None
            }
            DragPhase::Debounce { pos, deadline } => {
                if sample.primary_down {
                    let invalid =
                        sample.blocked || sample.other_button_down || sample.disallowed_modifiers;
                    self.phase = DragPhase::Pressed {
                        start: sample.pos,
                        invalid,
                    };
                    return None;
                }
                if sample.blocked || sample.other_button_down || sample.disallowed_modifiers {
                    self.phase = DragPhase::Idle;
                    return None;
                }
                if now >= deadline {
                    self.phase = DragPhase::Idle;
                    return Some(pos);
                }
                None
            }
        }
    }
}

#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct PrimarySelectionTracker {
    awaiting_release: bool,
    pending_deadline: Option<std::time::Instant>,
}

#[cfg(any(target_os = "linux", test))]
impl PrimarySelectionTracker {
    fn on_owner_changed(
        &mut self,
        valid_external: bool,
        button_down: bool,
        now: std::time::Instant,
    ) {
        if !valid_external {
            self.awaiting_release = false;
            self.pending_deadline = None;
        } else if button_down {
            self.awaiting_release = true;
            self.pending_deadline = None;
        } else {
            self.awaiting_release = false;
            self.pending_deadline = Some(now + DEBOUNCE_DELAY);
        }
    }

    fn poll(&mut self, button_down: bool, now: std::time::Instant) -> bool {
        if self.awaiting_release {
            if !button_down {
                self.awaiting_release = false;
                self.pending_deadline = Some(now + DEBOUNCE_DELAY);
            }
            return false;
        }
        if let Some(deadline) = self.pending_deadline {
            if button_down {
                self.pending_deadline = None;
                return false;
            }
            if now >= deadline {
                self.pending_deadline = None;
                return true;
            }
        }
        false
    }

    fn is_pending(&self) -> bool {
        self.awaiting_release || self.pending_deadline.is_some()
    }
}

#[cfg(target_os = "linux")]
mod detector {
    use super::*;
    use std::time::Instant;
    use x11rb::{
        connection::Connection,
        protocol::{
            res, xfixes,
            xproto::{Atom, AtomEnum, ConnectionExt, KeyButMask, Window},
            Event,
        },
        rust_connection::RustConnection,
        NONE,
    };

    pub(super) fn run(app: AppHandle, stop: Arc<AtomicBool>) {
        if crate::desktop::wayland() {
            clear_worker_stop(&stop, false);
            return;
        }
        let Ok((conn, screen)) = RustConnection::connect(None) else {
            clear_worker_stop(&stop, false);
            return;
        };
        let root = conn.setup().roots[screen].root;
        let primary_atom = Atom::from(AtomEnum::PRIMARY);
        let active_atom = intern_atom(&conn, b"_NET_ACTIVE_WINDOW");
        let pid_atom = intern_atom(&conn, b"_NET_WM_PID");
        let has_res = res::query_version(&conn, 1, 2)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some_and(|r| r.server_major > 1 || (r.server_major == 1 && r.server_minor >= 2));

        let xfixes_enabled = xfixes::query_version(&conn, 5, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .is_some()
            && xfixes::select_selection_input(
                &conn,
                root,
                primary_atom,
                xfixes::SelectionEventMask::SET_SELECTION_OWNER
                    | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY
                    | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE,
            )
            .ok()
            .and_then(|c| c.check().ok())
            .is_some();
        let _ = conn.flush();

        if xfixes_enabled {
            run_xfixes_loop(
                &app,
                &stop,
                &conn,
                root,
                primary_atom,
                active_atom,
                pid_atom,
                has_res,
            );
        } else {
            run_drag_loop(&app, &stop, &conn, root, active_atom, pid_atom, has_res);
        }
        clear_worker_stop(&stop, false);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_xfixes_loop(
        app: &AppHandle,
        stop: &Arc<AtomicBool>,
        conn: &RustConnection,
        root: Window,
        primary_atom: Atom,
        active_atom: Option<Atom>,
        pid_atom: Option<Atom>,
        has_res: bool,
    ) {
        let mut tracker = PrimarySelectionTracker::default();
        while !stop.load(Ordering::Acquire) {
            loop {
                match conn.poll_for_event() {
                    Ok(Some(Event::XfixesSelectionNotify(ev))) if ev.selection == primary_atom => {
                        let now = Instant::now();
                        let valid_external = ev.subtype
                            == xfixes::SelectionEvent::SET_SELECTION_OWNER
                            && ev.owner != NONE
                            && !window_is_self(conn, ev.owner, pid_atom, has_res);
                        let button_down = conn
                            .query_pointer(root)
                            .ok()
                            .and_then(|c| c.reply().ok())
                            .is_some_and(|p| mask_has(p.mask, KeyButMask::BUTTON1));
                        tracker.on_owner_changed(valid_external, button_down, now);
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => return,
                }
            }

            if tracker.is_pending() {
                let Ok(cookie) = conn.query_pointer(root) else {
                    return;
                };
                let Ok(pointer) = cookie.reply() else {
                    std::thread::sleep(POLL_INTERVAL);
                    continue;
                };
                let button_down = mask_has(pointer.mask, KeyButMask::BUTTON1);
                if tracker.poll(button_down, Instant::now()) {
                    let x = f64::from(pointer.root_x);
                    let y = f64::from(pointer.root_y);
                    let current_owner = conn
                        .get_selection_owner(primary_atom)
                        .ok()
                        .and_then(|c| c.reply().ok())
                        .map(|r| r.owner)
                        .unwrap_or(NONE);
                    let blocked = current_owner == NONE
                        || window_is_self(conn, current_owner, pid_atom, has_res)
                        || active_window_is_self(conn, root, active_atom, pid_atom, has_res)
                        || window_is_self(conn, pointer.child, pid_atom, has_res)
                        || bubble_contains(x, y);
                    if !blocked {
                        on_selection_detected(app, stop, tauri::PhysicalPosition::new(x, y));
                    }
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn run_drag_loop(
        app: &AppHandle,
        stop: &Arc<AtomicBool>,
        conn: &RustConnection,
        root: Window,
        active_atom: Option<Atom>,
        pid_atom: Option<Atom>,
        has_res: bool,
    ) {
        let mut tracker = DragTracker::new();
        while !stop.load(Ordering::Acquire) {
            let Ok(cookie) = conn.query_pointer(root) else {
                return;
            };
            let Ok(pointer) = cookie.reply() else {
                return;
            };
            let x = f64::from(pointer.root_x);
            let y = f64::from(pointer.root_y);
            let sample = DragSample {
                pos: [x, y],
                primary_down: mask_has(pointer.mask, KeyButMask::BUTTON1),
                other_button_down: mask_has(pointer.mask, KeyButMask::BUTTON2)
                    || mask_has(pointer.mask, KeyButMask::BUTTON3),
                disallowed_modifiers: mask_has(pointer.mask, KeyButMask::CONTROL)
                    || mask_has(pointer.mask, KeyButMask::MOD1)
                    || mask_has(pointer.mask, KeyButMask::MOD4),
                blocked: active_window_is_self(conn, root, active_atom, pid_atom, has_res)
                    || window_is_self(conn, pointer.child, pid_atom, has_res)
                    || bubble_contains(x, y),
            };
            if let Some([rx, ry]) = tracker.update(sample, Instant::now()) {
                on_selection_detected(app, stop, tauri::PhysicalPosition::new(rx, ry));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }

    fn intern_atom(conn: &RustConnection, name: &[u8]) -> Option<Atom> {
        conn.intern_atom(false, name)
            .ok()?
            .reply()
            .ok()
            .map(|r| r.atom)
    }

    fn mask_has(mask: KeyButMask, flag: KeyButMask) -> bool {
        (u16::from(mask) & u16::from(flag)) != 0
    }

    fn window_pid(
        conn: &RustConnection,
        window: Window,
        pid_atom: Option<Atom>,
        has_res: bool,
    ) -> Option<u32> {
        if window == NONE {
            return None;
        }
        if has_res {
            let spec = res::ClientIdSpec {
                client: window,
                mask: res::ClientIdMask::LOCAL_CLIENT_PID,
            };
            if let Some(pid) = res::query_client_ids(conn, &[spec])
                .ok()
                .and_then(|c| c.reply().ok())
                .and_then(|r| r.ids.into_iter().find_map(|id| id.value.into_iter().next()))
                .filter(|&pid| pid != 0)
            {
                return Some(pid);
            }
        }
        let atom = pid_atom?;
        conn.get_property(false, window, atom, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?
            .value32()?
            .next()
            .filter(|&pid| pid != 0)
    }

    fn window_is_self(
        conn: &RustConnection,
        window: Window,
        pid_atom: Option<Atom>,
        has_res: bool,
    ) -> bool {
        window != NONE && window_pid(conn, window, pid_atom, has_res) == Some(std::process::id())
    }

    fn active_window_is_self(
        conn: &RustConnection,
        root: Window,
        active_atom: Option<Atom>,
        pid_atom: Option<Atom>,
        has_res: bool,
    ) -> bool {
        let Some(atom) = active_atom else {
            return false;
        };
        let active = conn
            .get_property(false, root, atom, AtomEnum::WINDOW, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().and_then(|mut it| it.next()))
            .unwrap_or(NONE);
        window_is_self(conn, active, pid_atom, has_res)
    }
}

#[cfg(target_os = "windows")]
mod detector {
    use super::*;
    use std::{mem::size_of, time::Instant};
    use windows::Win32::{
        Foundation::POINT,
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LBUTTON, VK_LWIN, VK_MBUTTON,
                VK_MENU, VK_RBUTTON, VK_RWIN,
            },
            WindowsAndMessaging::{
                GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics,
                GetWindowThreadProcessId, WindowFromPoint, GUITHREADINFO, GUI_INMENUMODE,
                GUI_INMOVESIZE, GUI_POPUPMENUMODE, GUI_SYSTEMMENUMODE, SM_SWAPBUTTON,
            },
        },
    };

    pub(super) fn run(app: AppHandle, stop: Arc<AtomicBool>) {
        let self_pid = std::process::id();
        let mut tracker = DragTracker::new();
        while !stop.load(Ordering::Acquire) {
            // SAFETY: GetSystemMetrics and GetAsyncKeyState take only integer codes.
            let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0;
            let (primary_vk, secondary_vk) = if swapped {
                (VK_RBUTTON, VK_LBUTTON)
            } else {
                (VK_LBUTTON, VK_RBUTTON)
            };

            let mut point = POINT::default();
            // SAFETY: writes to a valid stack-allocated POINT.
            if unsafe { GetCursorPos(&mut point) }.is_err() {
                std::thread::sleep(POLL_INTERVAL);
                continue;
            }
            let pos = [f64::from(point.x), f64::from(point.y)];

            // SAFETY: Win32 handle queries only read current desktop state.
            let fg = unsafe { GetForegroundWindow() };
            let mut fg_pid = 0u32;
            let fg_thread = if fg.0.is_null() {
                0
            } else {
                unsafe { GetWindowThreadProcessId(fg, Some(&mut fg_pid)) }
            };

            let under = unsafe { WindowFromPoint(point) };
            let mut under_pid = 0u32;
            if !under.0.is_null() {
                unsafe { GetWindowThreadProcessId(under, Some(&mut under_pid)) };
            }

            let gui_busy = if fg_thread != 0 {
                let mut info = GUITHREADINFO {
                    cbSize: size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                // SAFETY: cbSize is initialized to the exact GUITHREADINFO size.
                unsafe { GetGUIThreadInfo(fg_thread, &mut info) }.is_ok()
                    && (info.flags
                        & (GUI_INMOVESIZE
                            | GUI_INMENUMODE
                            | GUI_POPUPMENUMODE
                            | GUI_SYSTEMMENUMODE))
                        .0
                        != 0
            } else {
                false
            };

            let sample = DragSample {
                pos,
                primary_down: key_down(primary_vk),
                other_button_down: key_down(secondary_vk) || key_down(VK_MBUTTON),
                disallowed_modifiers: key_down(VK_CONTROL)
                    || key_down(VK_MENU)
                    || key_down(VK_LWIN)
                    || key_down(VK_RWIN),
                blocked: fg_pid == 0
                    || fg_pid == self_pid
                    || under_pid == self_pid
                    || gui_busy
                    || bubble_contains(pos[0], pos[1]),
            };

            if let Some([rx, ry]) = tracker.update(sample, Instant::now()) {
                on_selection_detected(&app, &stop, tauri::PhysicalPosition::new(rx, ry));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        clear_worker_stop(&stop, false);
    }

    fn key_down(key: VIRTUAL_KEY) -> bool {
        // SAFETY: GetAsyncKeyState takes a virtual key code with no pointer arguments.
        (unsafe { GetAsyncKeyState(i32::from(key.0)) }) < 0
    }
}

#[cfg(target_os = "macos")]
mod detector {
    use super::*;
    use objc2::rc::autoreleasepool;
    use objc2_app_kit::{NSEvent, NSWorkspace};
    use objc2_core_graphics::{CGEventFlags, CGEventSource, CGEventSourceStateID, CGMouseButton};
    use objc2_foundation::NSPoint;
    use std::time::Instant;

    pub(super) fn run(app: AppHandle, stop: Arc<AtomicBool>) {
        let self_pid = std::process::id() as i32;
        let mut tracker = DragTracker::new();
        while !stop.load(Ordering::Acquire) {
            let primary_down = CGEventSource::button_state(
                CGEventSourceStateID::CombinedSessionState,
                CGMouseButton::Left,
            );
            let other_button_down = CGEventSource::button_state(
                CGEventSourceStateID::CombinedSessionState,
                CGMouseButton::Right,
            ) || CGEventSource::button_state(
                CGEventSourceStateID::CombinedSessionState,
                CGMouseButton::Center,
            );
            let flags = CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState);
            let disallowed_modifiers = flags.intersects(
                CGEventFlags::MaskCommand | CGEventFlags::MaskControl | CGEventFlags::MaskAlternate,
            );
            let (pos, front_is_self) = autoreleasepool(|_| {
                let cursor = NSEvent::mouseLocation();
                let front_is_self = NSWorkspace::sharedWorkspace()
                    .frontmostApplication()
                    .is_none_or(|app| app.processIdentifier() == self_pid);
                ([cursor.x, cursor.y], front_is_self)
            });

            let sample = DragSample {
                pos,
                primary_down,
                other_button_down,
                disallowed_modifiers,
                blocked: front_is_self || bubble_contains(pos[0], pos[1]),
            };

            if let Some([rx, ry]) = tracker.update(sample, Instant::now()) {
                on_selection_detected(&app, &stop, NSPoint::new(rx, ry));
            }
            std::thread::sleep(POLL_INTERVAL);
        }
        clear_worker_stop(&stop, false);
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod detector {
    use super::*;

    pub(super) fn run(_app: AppHandle, stop: Arc<AtomicBool>) {
        clear_worker_stop(&stop, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn placement_stays_inside_work_area_and_flips_near_edges() {
        assert_eq!(
            place_top_down(
                [500.0, 300.0],
                [0.0, 0.0],
                [1920.0, 1080.0],
                [76.0, 32.0],
                [12.0, 14.0],
                8.0,
            ),
            [512.0, 314.0]
        );
        // Near bottom-right corner flips to upper-left of cursor.
        assert_eq!(
            place_top_down(
                [1900.0, 1060.0],
                [0.0, 0.0],
                [1920.0, 1080.0],
                [76.0, 32.0],
                [12.0, 14.0],
                8.0,
            ),
            [1812.0, 1014.0]
        );
        // Negative monitor coordinates with HiDPI scaling stay clamped inside work area.
        assert_eq!(
            place_top_down(
                [-1915.0, -5.0],
                [-1920.0, 0.0],
                [1920.0, 1080.0],
                [152.0, 64.0],
                [24.0, 28.0],
                16.0,
            ),
            [-1891.0, 23.0]
        );
    }

    #[test]
    fn drag_tracker_ignores_clicks_self_and_modifiers_and_debounces_valid_drags() {
        let start = Instant::now();
        let sample = |pos, primary_down, blocked, disallowed_modifiers| DragSample {
            pos,
            primary_down,
            other_button_down: false,
            disallowed_modifiers,
            blocked,
        };

        let mut tracker = DragTracker::new();
        // Starts unarmed until button is released.
        assert!(tracker
            .update(sample([10.0, 10.0], true, false, false), start)
            .is_none());
        assert!(tracker
            .update(
                sample([100.0, 10.0], false, false, false),
                start + Duration::from_millis(50)
            )
            .is_none());

        // Ordinary click (< MIN_DRAG_DISTANCE) does not trigger.
        let t1 = start + Duration::from_millis(100);
        assert!(tracker
            .update(sample([200.0, 200.0], true, false, false), t1)
            .is_none());
        assert!(tracker
            .update(
                sample([202.0, 201.0], false, false, false),
                t1 + Duration::from_millis(40)
            )
            .is_none());
        assert!(tracker
            .update(
                sample([202.0, 201.0], false, false, false),
                t1 + Duration::from_millis(300)
            )
            .is_none());

        // Self/blocked drag does not trigger.
        let t2 = start + Duration::from_millis(500);
        assert!(tracker
            .update(sample([100.0, 100.0], true, true, false), t2)
            .is_none());
        assert!(tracker
            .update(
                sample([250.0, 100.0], false, false, false),
                t2 + Duration::from_millis(40)
            )
            .is_none());
        assert!(tracker
            .update(
                sample([250.0, 100.0], false, false, false),
                t2 + Duration::from_millis(300)
            )
            .is_none());

        // Modifier-held drag does not trigger.
        let t3 = start + Duration::from_millis(900);
        assert!(tracker
            .update(sample([100.0, 100.0], true, false, true), t3)
            .is_none());
        assert!(tracker
            .update(
                sample([250.0, 100.0], false, false, false),
                t3 + Duration::from_millis(40)
            )
            .is_none());
        assert!(tracker
            .update(
                sample([250.0, 100.0], false, false, false),
                t3 + Duration::from_millis(300)
            )
            .is_none());

        // Valid drag triggers only after debounce elapses.
        let t4 = start + Duration::from_millis(1300);
        assert!(tracker
            .update(sample([100.0, 120.0], true, false, false), t4)
            .is_none());
        assert!(tracker
            .update(
                sample([220.0, 125.0], false, false, false),
                t4 + Duration::from_millis(50)
            )
            .is_none());
        assert!(tracker
            .update(
                sample([220.0, 125.0], false, false, false),
                t4 + Duration::from_millis(100)
            )
            .is_none());
        assert_eq!(
            tracker.update(
                sample([220.0, 125.0], false, false, false),
                t4 + Duration::from_millis(50) + DEBOUNCE_DELAY,
            ),
            Some([220.0, 125.0])
        );
    }

    #[test]
    fn primary_selection_tracker_waits_for_drag_release_and_debounces() {
        let t0 = Instant::now();
        let mut tracker = PrimarySelectionTracker::default();
        tracker.on_owner_changed(true, true, t0);
        assert!(!tracker.poll(true, t0 + Duration::from_millis(200)));
        assert!(!tracker.poll(false, t0 + Duration::from_millis(220)));
        assert!(!tracker.poll(false, t0 + Duration::from_millis(300)));
        assert!(tracker.poll(false, t0 + Duration::from_millis(220) + DEBOUNCE_DELAY));
        assert!(!tracker.is_pending());

        // Clearing owner cancels pending trigger.
        let t1 = t0 + Duration::from_secs(1);
        tracker.on_owner_changed(true, false, t1);
        tracker.on_owner_changed(false, false, t1 + Duration::from_millis(20));
        assert!(!tracker.poll(false, t1 + Duration::from_secs(1)));
    }

    #[test]
    fn newer_generation_is_not_closed_by_stale_timer_and_trigger_consumes_once() {
        let stop = Arc::new(AtomicBool::new(false));
        let mut state = BubbleState {
            enabled: true,
            worker_stop: Some(stop.clone()),
            ..Default::default()
        };

        let gen1 = state.begin_show(&stop).unwrap();
        assert!(state.mark_visible(gen1, Some([10.0, 20.0, 76.0, 32.0])));
        assert!(state.contains(20.0, 30.0));

        // Second selection starts a new generation; old timer cannot close it
        // even before the new generation finishes showing.
        let gen2 = state.begin_show(&stop).unwrap();
        assert!(!state.dismiss(Some(gen1)));
        assert!(state.mark_visible(gen2, Some([50.0, 60.0, 76.0, 32.0])));
        assert!(!state.dismiss(Some(gen1)));
        assert_eq!(state.visible_generation, Some(gen2));

        // Clicking trigger consumes the visible bubble exactly once.
        assert!(state.consume_trigger());
        assert!(!state.consume_trigger());
        assert!(!state.dismiss(Some(gen2)));

        // Disabling invalidates any pending generation.
        let gen3 = state.begin_show(&stop).unwrap();
        assert!(state.disable().is_some());
        assert!(!state.is_current(gen3));
        assert!(!state.mark_visible(gen3, None));
    }

    #[test]
    fn local_navigation_allows_only_app_origins() {
        assert!(local_navigation(
            &"tauri://localhost/index.html?window=translate-button"
                .parse()
                .unwrap()
        ));
        assert!(local_navigation(
            &"http://tauri.localhost/index.html?window=translate-button"
                .parse()
                .unwrap()
        ));
        assert!(!local_navigation(&"https://example.com".parse().unwrap()));
        assert!(!local_navigation(&"file:///etc/passwd".parse().unwrap()));
    }
}
