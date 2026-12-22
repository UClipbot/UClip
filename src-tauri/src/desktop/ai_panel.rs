//! The shared detail and AI panel adds temporary width to the main window. Placement on disk
//! describes the regular list, including any size changes made by the user.
use super::{unavailable, wayland, DesktopState};
use std::sync::atomic::Ordering;
use tauri::{Manager, PhysicalPosition, PhysicalSize, WebviewWindow};
use uclip_core::{AppError, ErrorCode, WindowPlacement};

#[derive(Default)]
pub(super) struct State {
    expansion: Option<Expansion>,
    #[cfg(target_os = "linux")]
    move_after_resize: Option<(i32, WindowPlacement)>,
    // A maximized window must keep its native restore bounds until unmaximized.
    deferred: Option<(bool, u32)>,
}

#[derive(Clone, Copy)]
struct Expansion {
    extra: u32,
    scale: f64,
    original_x: i32,
    expanded_x: i32,
    y: i32,
}

#[derive(Clone, Copy)]
struct Screen {
    left: i32,
    width: u32,
    frame: u32,
    scale: f64,
}

impl Screen {
    fn read(window: &WebviewWindow, inner_width: u32) -> Option<Self> {
        let monitor = window.current_monitor().ok().flatten()?;
        let work = monitor.work_area();
        Some(Self {
            left: work.position.x,
            width: work.size.width,
            frame: window.outer_size().ok()?.width.saturating_sub(inner_width),
            scale: window.scale_factor().unwrap_or(monitor.scale_factor()),
        })
    }

    fn fit_x(self, x: i32, width: u32) -> i32 {
        let space = self.width.saturating_sub(self.frame).saturating_sub(width);
        x.clamp(self.left, self.left.saturating_add_unsigned(space))
    }

    fn expand(self, p: WindowPlacement, can_move: bool, panel_width: u32) -> Expansion {
        let room = self
            .width
            .saturating_sub(self.frame)
            .saturating_sub(p.width);
        let extra = room.min((f64::from(panel_width) * self.scale).round() as u32);
        Expansion {
            extra,
            scale: self.scale,
            original_x: p.x,
            expanded_x: if can_move && extra > 0 {
                self.fit_x(p.x, p.width + extra)
            } else {
                p.x
            },
            y: p.y,
        }
    }

    fn collapse(self, mut p: WindowPlacement, expansion: Expansion) -> WindowPlacement {
        let added = (f64::from(expansion.extra) * self.scale / expansion.scale).round() as u32;
        p.width = p
            .width
            .saturating_sub(added)
            .max((480. * self.scale).round() as u32);
        // Moving the window while chatting overrides automatic edge placement.
        if expansion.original_x != expansion.expanded_x
            && p.x.abs_diff(expansion.expanded_x) <= 2
            && p.y.abs_diff(expansion.y) <= 2
        {
            p.x = self.fit_x(expansion.original_x, p.width);
        }
        p
    }
}

pub(super) fn set_open(
    window: WebviewWindow,
    open: bool,
    panel_width: u32,
) -> Result<(), AppError> {
    if window.label() != "main" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let state = window.state::<DesktopState>();
    let expansion = {
        let mut panel = state.ai_panel.lock().map_err(|_| unavailable())?;
        panel.deferred = None;
        #[cfg(target_os = "linux")]
        panel.move_after_resize.take();
        panel.expansion
    };
    if expansion.is_some() == open {
        return Ok(());
    }
    if window.is_maximized().map_err(|_| unavailable())?
        || window.is_fullscreen().map_err(|_| unavailable())?
        || window.is_minimized().unwrap_or(false)
    {
        state.ai_panel.lock().map_err(|_| unavailable())?.deferred = Some((open, panel_width));
        return Ok(());
    }
    let size = window.inner_size().map_err(|_| unavailable())?;
    let screen = Screen::read(&window, size.width).ok_or_else(unavailable)?;
    let position = if wayland() {
        PhysicalPosition::new(0, 0)
    } else {
        window.outer_position().map_err(|_| unavailable())?
    };
    let current = WindowPlacement {
        x: position.x,
        y: position.y,
        width: size.width,
        height: size.height,
        maximized: false,
    };
    state.geometry_epoch.fetch_add(1, Ordering::SeqCst);
    let resize = |width| {
        window
            .set_size(PhysicalSize::new(width, size.height))
            .map_err(|_| unavailable())
    };
    let move_to = |x| {
        if x != current.x {
            window
                .set_position(PhysicalPosition::new(x, current.y))
                .map_err(|_| unavailable())?;
        }
        Ok::<_, AppError>(())
    };
    if let Some(expansion) = expansion {
        let restored = screen.collapse(current, expansion);
        resize(restored.width)?;
        state.ai_panel.lock().map_err(|_| unavailable())?.expansion = None;
        // GTK queues the resize. Moving before it lands lets the X11 window
        // manager clamp the restored position to the old, wider bounds.
        #[cfg(target_os = "linux")]
        if restored.x != current.x && restored.width != current.width {
            state
                .ai_panel
                .lock()
                .map_err(|_| unavailable())?
                .move_after_resize = Some((current.x, restored));
            return Ok(());
        }
        move_to(restored.x)?;
    } else {
        let plan = screen.expand(current, !wayland(), panel_width);
        if plan.extra == 0 {
            return Ok(());
        }
        move_to(plan.expanded_x)?;
        if let Err(error) = resize(current.width + plan.extra) {
            if plan.expanded_x != current.x {
                let _ = window.set_position(position);
            }
            return Err(error);
        }
        state.ai_panel.lock().map_err(|_| unavailable())?.expansion = Some(plan);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn finish_collapse(window: &tauri::Window, size: PhysicalSize<u32>) {
    let Some((from_x, target)) = window
        .state::<DesktopState>()
        .ai_panel
        .lock()
        .ok()
        .and_then(|mut panel| panel.move_after_resize.take())
    else {
        return;
    };
    if size.width == target.width
        && size.height == target.height
        && window
            .outer_position()
            .is_ok_and(|pos| pos.x == from_x && pos.y == target.y)
    {
        let _ = window.set_position(PhysicalPosition::new(target.x, target.y));
    }
}

pub(super) fn normalize_placement(
    window: &WebviewWindow,
    placement: WindowPlacement,
) -> WindowPlacement {
    let expansion = window
        .state::<DesktopState>()
        .ai_panel
        .lock()
        .ok()
        .and_then(|s| s.expansion);
    let Some(expansion) = expansion else {
        return placement;
    };
    Screen::read(window, placement.width)
        .map_or(placement, |screen| screen.collapse(placement, expansion))
}

pub(super) fn resume_after_restore(window: &tauri::Window, epoch: u64) {
    let state = window.state::<DesktopState>();
    if !state
        .ai_panel
        .lock()
        .is_ok_and(|panel| panel.deferred.is_some())
    {
        return;
    }
    // GTK may clear the maximized flag before the final configure event.
    // Wait for the restored client bounds, and discard superseded callbacks.
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        let Some(main) = app.get_webview_window("main") else {
            return;
        };
        let _ = app.run_on_main_thread(move || {
            let state = main.state::<DesktopState>();
            if state.geometry_epoch.load(Ordering::SeqCst) != epoch {
                return;
            }
            let pending = state
                .ai_panel
                .lock()
                .ok()
                .and_then(|mut panel| panel.deferred.take());
            if let Some((open, width)) = pending {
                let _ = set_open(main, open, width);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAIN: WindowPlacement = WindowPlacement {
        x: 40,
        y: 20,
        width: 640,
        height: 650,
        maximized: false,
    };
    const SCREEN: Screen = Screen {
        left: 0,
        width: 1280,
        frame: 0,
        scale: 1.,
    };

    #[test]
    fn expand_right_and_keep_manual_resize_and_movement() {
        let plan = SCREEN.expand(MAIN, true, 360);
        assert_eq!((plan.extra, plan.expanded_x), (360, 40));
        let current = WindowPlacement {
            x: 120,
            width: 1100,
            height: 700,
            ..MAIN
        };
        let closed = SCREEN.collapse(current, plan);
        assert_eq!((closed.x, closed.width, closed.height), (120, 740, 700));
        assert_eq!(SCREEN.collapse(MAIN, plan).width, 480);
    }

    #[test]
    fn negative_monitor_with_frame_and_scale() {
        let screen = Screen {
            left: -1920,
            width: 1920,
            frame: 16,
            scale: 1.5,
        };
        let start = WindowPlacement {
            x: -1000,
            width: 960,
            ..MAIN
        };
        let plan = screen.expand(start, true, 360);
        assert_eq!((plan.extra, plan.expanded_x), (540, -1516));
        let restored = screen.collapse(
            WindowPlacement {
                x: plan.expanded_x,
                width: 1500,
                ..start
            },
            plan,
        );
        assert_eq!((restored.x, restored.width), (-1000, 960));
        assert_eq!(screen.expand(start, false, 360).expanded_x, -1000);
    }

    #[test]
    fn remembered_inspector_width_preserves_the_list_at_high_dpi() {
        let screen = Screen {
            scale: 1.25,
            ..SCREEN
        };
        let plan = screen.expand(MAIN, true, 440);
        assert_eq!((plan.extra, plan.expanded_x), (550, MAIN.x));
        let expanded = WindowPlacement {
            width: MAIN.width + plan.extra,
            ..MAIN
        };
        assert_eq!(screen.collapse(expanded, plan).width, MAIN.width);
    }

    #[test]
    fn only_add_the_available_width() {
        assert_eq!(
            Screen {
                width: 800,
                ..SCREEN
            }
            .expand(MAIN, true, 360)
            .extra,
            160
        );
        assert_eq!(
            Screen {
                width: 600,
                ..SCREEN
            }
            .expand(MAIN, true, 360)
            .extra,
            0
        );
    }
}
