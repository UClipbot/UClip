//! Native floating windows for pinned clipboard images (no WebView runtime).
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use crate::desktop::DesktopState;
use std::{
    collections::HashSet,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use tauri::Monitor;
use tauri::{AppHandle, Manager, PhysicalPosition, WebviewWindow};
use uclip_core::{AppError, ClipPayload, ErrorCode};

pub const MAX_PINNED_IMAGES: usize = 16;
pub const MIN_WINDOW_SIDE: u32 = 32;
pub const MAX_WINDOW_SIDE: u32 = 4096;
const INITIAL_MAX_WORK_AREA_RATIO: f64 = 0.75;
const CASCADE_STEP_LOGICAL: i32 = 24;
const CASCADE_SLOTS: usize = 6;
pub const ZOOM_STEP: f64 = 1.1;

#[derive(Default)]
pub struct PinnedImageState {
    next_id: AtomicU64,
    active: Mutex<HashSet<u64>>,
}

impl PinnedImageState {
    fn reserve(&self) -> Result<(u64, usize), AppError> {
        let mut active = self
            .active
            .lock()
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        if active.len() >= MAX_PINNED_IMAGES {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        let cascade = active.len();
        active.insert(id);
        Ok((id, cascade))
    }

    pub(crate) fn release(&self, id: u64) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&id);
        }
    }

    #[cfg(test)]
    pub fn active_count(&self) -> usize {
        self.active.lock().map(|set| set.len()).unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
pub struct PinnedImageData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl PinnedImageData {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, AppError> {
        let expected = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| AppError::new(ErrorCode::LimitExceeded))?;
        if width == 0 || height == 0 || rgba.len() as u64 != expected {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

impl TryFrom<ClipPayload> for PinnedImageData {
    type Error = AppError;

    fn try_from(payload: ClipPayload) -> Result<Self, Self::Error> {
        match payload {
            ClipPayload::Image {
                width,
                height,
                rgba,
            } => Self::new(width, height, rgba),
            _ => Err(AppError::new(ErrorCode::InvalidInput)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinPlacement {
    /// Logical window origin in virtual desktop coordinates.
    pub x: i32,
    pub y: i32,
    /// Logical window size.
    pub width: u32,
    pub height: u32,
    /// Reset size, clamped to the supported window sizes.
    pub natural_width: u32,
    pub natural_height: u32,
    /// Minimum and maximum logical dimensions preserving aspect ratio.
    pub min_width: u32,
    pub min_height: u32,
    pub max_width: u32,
    pub max_height: u32,
    /// Target monitor scale factor (for Win32 physical pixel conversion).
    pub scale_factor: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct PinLabels {
    pub reset_size: &'static str,
    pub close: &'static str,
    pub close_all: &'static str,
}

impl PinLabels {
    pub fn for_app(app: &AppHandle) -> Self {
        let chinese = app
            .try_state::<DesktopState>()
            .is_some_and(|desktop| desktop.ui_language.load(Ordering::SeqCst) == 2);
        if chinese {
            Self {
                reset_size: "重置尺寸",
                close: "关闭贴图",
                close_all: "关闭全部贴图",
            }
        } else {
            Self {
                reset_size: "Reset size",
                close: "Close",
                close_all: "Close all",
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    North,
    South,
    East,
    West,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitZone {
    Move,
    CloseButton,
    Resize(ResizeEdge),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SizeConstraints {
    pub aspect_w: u32,
    pub aspect_h: u32,
    pub min_w: u32,
    pub min_h: u32,
    pub max_w: u32,
    pub max_h: u32,
}

pub fn close_button_circle(width: f64, height: f64) -> Option<(f64, f64, f64)> {
    if width < 40.0 || height < 40.0 {
        return None;
    }
    let radius = if width >= 96.0 && height >= 96.0 {
        11.0
    } else {
        8.5
    };
    let margin = radius + 6.0;
    let cx = (width - margin).max(radius + 2.0);
    let cy = margin.min((height - radius - 2.0).max(radius + 2.0));
    Some((cx, cy, radius))
}

#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub fn hit_test(x: f64, y: f64, width: f64, height: f64, close_visible: bool) -> HitZone {
    if close_visible {
        if let Some((cx, cy, radius)) = close_button_circle(width, height) {
            let dx = x - cx;
            let dy = y - cy;
            if dx * dx + dy * dy <= (radius + 2.0) * (radius + 2.0) {
                return HitZone::CloseButton;
            }
        }
    }
    let min_dim = width.min(height);
    let edge = (min_dim * 0.18)
        .clamp(4.0, 8.0)
        .min(((min_dim - 1.0) / 2.0).max(0.0));
    let corner = (min_dim * 0.25).clamp(edge, 14.0);
    let left = x < edge;
    let right = x >= width - edge;
    let top = y < edge;
    let bottom = y >= height - edge;
    let near_left = x < corner;
    let near_right = x >= width - corner;
    let near_top = y < corner;
    let near_bottom = y >= height - corner;

    if (left && near_top) || (top && near_left) {
        HitZone::Resize(ResizeEdge::NorthWest)
    } else if (right && near_top) || (top && near_right) {
        HitZone::Resize(ResizeEdge::NorthEast)
    } else if (left && near_bottom) || (bottom && near_left) {
        HitZone::Resize(ResizeEdge::SouthWest)
    } else if (right && near_bottom) || (bottom && near_right) {
        HitZone::Resize(ResizeEdge::SouthEast)
    } else if top {
        HitZone::Resize(ResizeEdge::North)
    } else if bottom {
        HitZone::Resize(ResizeEdge::South)
    } else if left {
        HitZone::Resize(ResizeEdge::West)
    } else if right {
        HitZone::Resize(ResizeEdge::East)
    } else {
        HitZone::Move
    }
}

pub fn aspect_bounds(img_w: u32, img_h: u32, max_w: u32, max_h: u32) -> (u32, u32, u32, u32) {
    let w = f64::from(img_w.max(1));
    let h = f64::from(img_h.max(1));
    let max_scale = (f64::from(max_w) / w).min(f64::from(max_h) / h);
    // Keep room to zoom when a panoramic image cannot reach the preferred short side.
    let min_scale = (f64::from(MIN_WINDOW_SIDE) / w.min(h)).min(max_scale / 2.0);
    (
        (w * min_scale).round().max(1.0) as u32,
        (h * min_scale).round().max(1.0) as u32,
        (w * max_scale).round().max(1.0) as u32,
        (h * max_scale).round().max(1.0) as u32,
    )
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn compute_placement(
    img_w: u32,
    img_h: u32,
    pointer: PhysicalPosition<f64>,
    monitor: Option<&Monitor>,
    cascade_index: usize,
) -> PinPlacement {
    let scale = monitor
        .map(Monitor::scale_factor)
        .filter(|s| s.is_finite() && *s > 0.0)
        .unwrap_or(1.0);
    let (work_x, work_y, work_w, work_h) = if let Some(monitor) = monitor {
        let work = monitor.work_area();
        (
            (f64::from(work.position.x) / scale).round() as i32,
            (f64::from(work.position.y) / scale).round() as i32,
            (f64::from(work.size.width) / scale).floor().max(320.0) as u32,
            (f64::from(work.size.height) / scale).floor().max(240.0) as u32,
        )
    } else {
        (0, 0, 1280, 720)
    };
    compute_placement_logical(
        img_w,
        img_h,
        (pointer.x / scale, pointer.y / scale),
        Rect {
            x: work_x,
            y: work_y,
            width: work_w,
            height: work_h,
        },
        scale,
        cascade_index,
    )
}

pub fn compute_placement_logical(
    img_w: u32,
    img_h: u32,
    pointer_logical: (f64, f64),
    work_area: Rect,
    scale_factor: f64,
    cascade_index: usize,
) -> PinPlacement {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let max_limit_w = work_area.width.clamp(MIN_WINDOW_SIDE, MAX_WINDOW_SIDE);
    let max_limit_h = work_area.height.clamp(MIN_WINDOW_SIDE, MAX_WINDOW_SIDE);
    let (min_width, min_height, max_width, max_height) =
        aspect_bounds(img_w, img_h, max_limit_w, max_limit_h);

    let raw_w = f64::from(img_w.max(1)) / scale;
    let raw_h = f64::from(img_h.max(1)) / scale;
    let natural_scale = (f64::from(max_width) / raw_w)
        .min(f64::from(max_height) / raw_h)
        .min(1.0);
    let natural_width = (raw_w * natural_scale)
        .round()
        .clamp(f64::from(min_width), f64::from(max_width)) as u32;
    let natural_height = (raw_h * natural_scale)
        .round()
        .clamp(f64::from(min_height), f64::from(max_height)) as u32;

    let init_bound_w = ((f64::from(work_area.width) * INITIAL_MAX_WORK_AREA_RATIO).floor() as u32)
        .clamp(min_width, max_width);
    let init_bound_h = ((f64::from(work_area.height) * INITIAL_MAX_WORK_AREA_RATIO).floor() as u32)
        .clamp(min_height, max_height);
    let init_scale = (f64::from(init_bound_w) / raw_w)
        .min(f64::from(init_bound_h) / raw_h)
        .min(1.0);
    let width = (raw_w * init_scale)
        .round()
        .clamp(f64::from(min_width), f64::from(max_width)) as u32;
    let height = (raw_h * init_scale)
        .round()
        .clamp(f64::from(min_height), f64::from(max_height)) as u32;

    let cascade = ((cascade_index % CASCADE_SLOTS) as i32) * CASCADE_STEP_LOGICAL;
    let desired_x = pointer_logical.0.round() as i32 - (width as i32 / 2) + cascade;
    let desired_y = pointer_logical.1.round() as i32 - (height as i32 / 2) + cascade;
    let max_x = work_area.x + (work_area.width as i32 - width as i32).max(0);
    let max_y = work_area.y + (work_area.height as i32 - height as i32).max(0);

    PinPlacement {
        x: desired_x.clamp(work_area.x, max_x),
        y: desired_y.clamp(work_area.y, max_y),
        width,
        height,
        natural_width,
        natural_height,
        min_width,
        min_height,
        max_width,
        max_height,
        scale_factor: scale,
    }
}

pub fn zoom_rect(current: Rect, bounds: SizeConstraints, factor: f64) -> Rect {
    let aspect = f64::from(bounds.aspect_w.max(1)) / f64::from(bounds.aspect_h.max(1));
    let (width, height) = if aspect >= 1.0 {
        let width = (f64::from(current.width) * factor).round() as u32;
        size_for_width(width, bounds, aspect)
    } else {
        let height = (f64::from(current.height) * factor).round() as u32;
        size_for_height(height, bounds, aspect)
    };
    let dx = (current.width as i32 - width as i32) / 2;
    let dy = (current.height as i32 - height as i32) / 2;
    Rect {
        x: current.x + dx,
        y: current.y + dy,
        width,
        height,
    }
}

fn size_for_width(width: u32, bounds: SizeConstraints, aspect: f64) -> (u32, u32) {
    let width = width.clamp(bounds.min_w, bounds.max_w);
    let height = (f64::from(width) / aspect).round() as u32;
    (width, height.clamp(bounds.min_h, bounds.max_h))
}

fn size_for_height(height: u32, bounds: SizeConstraints, aspect: f64) -> (u32, u32) {
    let height = height.clamp(bounds.min_h, bounds.max_h);
    let width = (f64::from(height) * aspect).round() as u32;
    (width.clamp(bounds.min_w, bounds.max_w), height)
}

#[cfg(any(target_os = "windows", test))]
pub fn aspect_locked_rect(edge: ResizeEdge, proposed: Rect, bounds: SizeConstraints) -> Rect {
    let aspect = f64::from(bounds.aspect_w.max(1)) / f64::from(bounds.aspect_h.max(1));
    let right = proposed.x + proposed.width as i32;
    let bottom = proposed.y + proposed.height as i32;

    let use_height = matches!(edge, ResizeEdge::North | ResizeEdge::South)
        || (matches!(
            edge,
            ResizeEdge::NorthWest
                | ResizeEdge::NorthEast
                | ResizeEdge::SouthWest
                | ResizeEdge::SouthEast
        ) && (f64::from(proposed.height) * aspect) > f64::from(proposed.width));

    let (width, height) = if aspect >= 1.0 {
        let width = if use_height {
            (f64::from(proposed.height) * aspect).round() as u32
        } else {
            proposed.width
        };
        size_for_width(width, bounds, aspect)
    } else {
        let height = if use_height {
            proposed.height
        } else {
            (f64::from(proposed.width) / aspect).round() as u32
        };
        size_for_height(height, bounds, aspect)
    };

    let x = match edge {
        ResizeEdge::West | ResizeEdge::NorthWest | ResizeEdge::SouthWest => right - width as i32,
        ResizeEdge::North | ResizeEdge::South => {
            proposed.x + (proposed.width as i32 - width as i32) / 2
        }
        ResizeEdge::East | ResizeEdge::NorthEast | ResizeEdge::SouthEast => proposed.x,
    };
    let y = match edge {
        ResizeEdge::North | ResizeEdge::NorthWest | ResizeEdge::NorthEast => bottom - height as i32,
        ResizeEdge::East | ResizeEdge::West => {
            proposed.y + (proposed.height as i32 - height as i32) / 2
        }
        ResizeEdge::South | ResizeEdge::SouthWest | ResizeEdge::SouthEast => proposed.y,
    };
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Converts RGBA8 straight-alpha bytes into premultiplied BGRA8 bytes
/// (matching little-endian Cairo ARgb32 and Win32 32bpp DIBs for UpdateLayeredWindow).
#[cfg(any(target_os = "linux", target_os = "windows", test))]
pub fn rgba_to_premultiplied_bgra(rgba: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; rgba.len()];
    for (src, dst) in rgba.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let a = u16::from(src[3]);
        dst[0] = ((u16::from(src[2]) * a + 127) / 255) as u8;
        dst[1] = ((u16::from(src[1]) * a + 127) / 255) as u8;
        dst[2] = ((u16::from(src[0]) * a + 127) / 255) as u8;
        dst[3] = src[3];
    }
    out
}

/// Bilinearly resamples premultiplied BGRA8 into a destination buffer, preserving alpha cleanly.
#[cfg(any(target_os = "windows", test))]
pub fn resample_premultiplied_bgra(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return;
    }
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w as usize;
    let dh = dst_h as usize;
    if src.len() < sw * sh * 4 || dst.len() < dw * dh * 4 {
        return;
    }

    let scale_x = sw as f64 / dw as f64;
    let scale_y = sh as f64 / dh as f64;

    for dy in 0..dh {
        let sy = ((dy as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f64);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = sy - y0 as f64;
        let row0 = y0 * sw * 4;
        let row1 = y1 * sw * 4;
        let dst_row = dy * dw * 4;

        for dx in 0..dw {
            let sx = ((dx as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f64);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = sx - x0 as f64;

            let p00 = row0 + x0 * 4;
            let p10 = row0 + x1 * 4;
            let p01 = row1 + x0 * 4;
            let p11 = row1 + x1 * 4;

            let w00 = (1.0 - wx) * (1.0 - wy);
            let w10 = wx * (1.0 - wy);
            let w01 = (1.0 - wx) * wy;
            let w11 = wx * wy;

            let out = dst_row + dx * 4;
            for c in 0..4 {
                let value = f64::from(src[p00 + c]) * w00
                    + f64::from(src[p10 + c]) * w10
                    + f64::from(src[p01 + c]) * w01
                    + f64::from(src[p11 + c]) * w11;
                dst[out + c] = value.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

// Menu actions leave the source window active. A Quick Paste shortcut hands
// keyboard focus to the pin as its panel closes.
pub async fn open(
    window: &WebviewWindow,
    image: PinnedImageData,
    activate: bool,
) -> Result<(), AppError> {
    let app = window.app_handle();
    let pointer = app
        .cursor_position()
        .ok()
        .or_else(|| {
            window
                .outer_position()
                .ok()
                .map(|pos| PhysicalPosition::new(f64::from(pos.x), f64::from(pos.y)))
        })
        .unwrap_or(PhysicalPosition::new(0.0, 0.0));
    let monitor = app
        .monitor_from_point(pointer.x, pointer.y)
        .ok()
        .flatten()
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let (id, cascade) = app.state::<PinnedImageState>().reserve()?;
    let labels = PinLabels::for_app(app);
    let (send, recv) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    let scheduled = app.run_on_main_thread(move || {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        let placement = compute_placement(
            image.width,
            image.height,
            pointer,
            monitor.as_ref(),
            cascade,
        );
        #[cfg(target_os = "linux")]
        let result = linux::open(&handle, id, image, placement, labels, activate);
        #[cfg(target_os = "windows")]
        let result = windows::open(&handle, id, image, placement, labels, activate);
        #[cfg(target_os = "macos")]
        let result = {
            let _ = (pointer, monitor);
            macos::open(&handle, id, image, cascade, labels, activate)
        };
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        let result = {
            let _ = (&handle, id, image, pointer, monitor, cascade, labels);
            Err(AppError::new(ErrorCode::Restricted))
        };
        let _ = send.send(result);
    });
    let result = if scheduled.is_ok() {
        recv.await
            .unwrap_or_else(|_| Err(AppError::new(ErrorCode::Unavailable)))
    } else {
        Err(AppError::new(ErrorCode::Unavailable))
    };
    if result.is_err() {
        app.state::<PinnedImageState>().release(id);
    }
    result
}

pub fn close_all(app: &AppHandle) {
    #[cfg(target_os = "linux")]
    linux::close_all(app);
    #[cfg(target_os = "windows")]
    windows::close_all(app);
    #[cfg(target_os = "macos")]
    macos::close_all(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_rgba_buffer_size_and_dimensions() {
        assert!(PinnedImageData::new(0, 10, vec![]).is_err());
        assert!(PinnedImageData::new(2, 2, vec![0; 15]).is_err());
        assert!(PinnedImageData::new(2, 2, vec![255; 16]).is_ok());
    }

    #[test]
    fn fits_large_images_inside_work_area_and_preserves_aspect_ratio() {
        let placement = compute_placement_logical(
            3840,
            2160,
            (500.0, 400.0),
            Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            1.0,
            0,
        );
        assert_eq!(placement.width, 1440);
        assert_eq!(placement.height, 810);
        assert_eq!(placement.natural_width, 1920);
        assert_eq!(placement.natural_height, 1080);
        assert!(placement.x >= 0 && placement.x + placement.width as i32 <= 1920);
        assert!(placement.y >= 0 && placement.y + placement.height as i32 <= 1080);
    }

    #[test]
    fn clamps_initial_position_on_negative_multi_monitor_coordinates() {
        let placement = compute_placement_logical(
            400,
            300,
            (-1910.0, -10.0),
            Rect {
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080,
            },
            1.0,
            0,
        );
        assert_eq!(placement.x, -1920);
        assert_eq!(placement.y, 0);
        assert_eq!(placement.width, 400);
        assert_eq!(placement.height, 300);
    }

    #[test]
    fn panoramic_image_can_zoom_out_from_its_initial_size() {
        let placement = compute_placement_logical(
            4000,
            40,
            (600.0, 400.0),
            Rect {
                x: 0,
                y: 0,
                width: 1280,
                height: 900,
            },
            1.0,
            0,
        );
        assert_eq!((placement.width, placement.height), (960, 10));
        let next = zoom_rect(
            Rect {
                x: placement.x,
                y: placement.y,
                width: placement.width,
                height: placement.height,
            },
            SizeConstraints {
                aspect_w: 4000,
                aspect_h: 40,
                min_w: placement.min_width,
                min_h: placement.min_height,
                max_w: placement.max_width,
                max_h: placement.max_height,
            },
            1.0 / ZOOM_STEP,
        );
        assert_eq!((next.width, next.height), (873, 9));
    }

    #[test]
    fn hit_test_distinguishes_close_edges_corners_and_body() {
        let (cx, cy, _) = close_button_circle(300.0, 200.0).unwrap();
        assert_eq!(hit_test(cx, cy, 300.0, 200.0, true), HitZone::CloseButton);
        assert_eq!(hit_test(cx, cy, 300.0, 200.0, false), HitZone::Move);
        assert_eq!(
            hit_test(2.0, 2.0, 300.0, 200.0, true),
            HitZone::Resize(ResizeEdge::NorthWest)
        );
        assert_eq!(
            hit_test(298.0, 198.0, 300.0, 200.0, true),
            HitZone::Resize(ResizeEdge::SouthEast)
        );
        assert_eq!(
            hit_test(150.0, 2.0, 300.0, 200.0, true),
            HitZone::Resize(ResizeEdge::North)
        );
        assert_eq!(
            hit_test(2.0, 100.0, 300.0, 200.0, true),
            HitZone::Resize(ResizeEdge::West)
        );
        assert_eq!(hit_test(150.0, 100.0, 300.0, 200.0, true), HitZone::Move);
    }

    #[test]
    fn zoom_and_aspect_locked_rect_preserve_ratio_and_bounds() {
        let bounds = SizeConstraints {
            aspect_w: 400,
            aspect_h: 200,
            min_w: 64,
            min_h: 32,
            max_w: 800,
            max_h: 400,
        };
        let zoomed = zoom_rect(
            Rect {
                x: 100,
                y: 100,
                width: 200,
                height: 100,
            },
            bounds,
            ZOOM_STEP,
        );
        assert_eq!(zoomed.width, 220);
        assert_eq!(zoomed.height, 110);
        assert_eq!(zoomed.x, 90);
        assert_eq!(zoomed.y, 95);

        let dragged = aspect_locked_rect(
            ResizeEdge::NorthWest,
            Rect {
                x: 50,
                y: 50,
                width: 300,
                height: 120,
            },
            bounds,
        );
        assert_eq!(dragged.width, 300);
        assert_eq!(dragged.height, 150);
        // Bottom-right anchor (350, 170) stays fixed.
        assert_eq!(dragged.x + dragged.width as i32, 350);
        assert_eq!(dragged.y + dragged.height as i32, 170);
    }

    #[test]
    fn converts_premultiplied_bgra_and_resamples_preserving_alpha() {
        let rgba = vec![200, 100, 50, 128, 0, 0, 0, 0];
        let bgra = rgba_to_premultiplied_bgra(&rgba);
        assert_eq!(bgra[0], 25); // 50 * 128 / 255
        assert_eq!(bgra[1], 50); // 100 * 128 / 255
        assert_eq!(bgra[2], 100); // 200 * 128 / 255
        assert_eq!(bgra[3], 128);
        assert_eq!(&bgra[4..8], &[0, 0, 0, 0]);

        let solid = rgba_to_premultiplied_bgra(&[
            10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255,
        ]);
        let mut out = vec![0u8; 4 * 4 * 4];
        resample_premultiplied_bgra(&solid, 2, 2, &mut out, 4, 4);
        for px in out.chunks_exact(4) {
            assert_eq!(px, &[30, 20, 10, 255]);
        }
    }

    #[test]
    fn enforces_max_pinned_image_limit() {
        let state = PinnedImageState::default();
        let mut ids = Vec::new();
        for _ in 0..MAX_PINNED_IMAGES {
            ids.push(state.reserve().unwrap().0);
        }
        assert_eq!(state.active_count(), MAX_PINNED_IMAGES);
        assert_eq!(state.reserve().unwrap_err().code, ErrorCode::LimitExceeded);
        state.release(ids[0]);
        assert_eq!(state.active_count(), MAX_PINNED_IMAGES - 1);
        assert!(state.reserve().is_ok());
    }
}
