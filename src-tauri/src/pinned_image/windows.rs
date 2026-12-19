use super::{
    aspect_locked_rect, close_button_circle, hit_test, resample_premultiplied_bgra,
    rgba_to_premultiplied_bgra, zoom_rect, HitZone, PinLabels, PinPlacement, PinnedImageData,
    PinnedImageState, Rect, ResizeEdge, SizeConstraints, ZOOM_STEP,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::OsStr,
    mem::size_of,
    os::windows::ffi::OsStrExt,
    ptr::{null, null_mut},
    rc::Rc,
    sync::OnceLock,
};
use tauri::{AppHandle, Manager};
use uclip_core::{AppError, ErrorCode};
use windows::{
    core::PCWSTR,
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
            SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
            BLENDFUNCTION, DIB_RGB_COLORS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{
                TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TRACKMOUSEEVENT_FLAGS,
                VK_ESCAPE, VK_NUMPAD0,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu,
                DestroyWindow, GetCursorPos, GetWindowRect, LoadCursorW, RegisterClassExW,
                SetForegroundWindow, SetWindowPos, ShowWindow, TrackPopupMenu, UpdateLayeredWindow,
                CS_HREDRAW, CS_VREDRAW, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT,
                HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOPMOST, IDC_ARROW, MF_STRING,
                SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SW_SHOW, SW_SHOWNOACTIVATE, TPM_NONOTIFY,
                TPM_RETURNCMD, TPM_RIGHTBUTTON, ULW_ALPHA, WINDOWPOS, WMSZ_BOTTOM, WMSZ_BOTTOMLEFT,
                WMSZ_BOTTOMRIGHT, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT,
                WM_KEYDOWN, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
                WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCMBUTTONDOWN, WM_NCMOUSELEAVE,
                WM_NCMOUSEMOVE, WM_NCRBUTTONUP, WM_RBUTTONUP, WM_SIZING, WM_WINDOWPOSCHANGED,
                WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
                WS_THICKFRAME,
            },
        },
    },
};

const CLASS_NAME: &str = "UClipPinnedImageWindow";
const MENU_RESET: usize = 1001;
const MENU_CLOSE: usize = 1002;
const MENU_CLOSE_ALL: usize = 1003;

static CLASS_REGISTERED: OnceLock<bool> = OnceLock::new();

thread_local! {
    static WINDOWS: RefCell<HashMap<isize, Rc<PinWindowData>>> = RefCell::new(HashMap::new());
}

struct PinWindowData {
    id: u64,
    app: AppHandle,
    img_w: u32,
    img_h: u32,
    bgra: Vec<u8>,
    scale: f64,
    natural_w_px: u32,
    natural_h_px: u32,
    min_w_px: u32,
    min_h_px: u32,
    max_w_px: u32,
    max_h_px: u32,
    size_px: Cell<(u32, u32)>,
    hover: Cell<(bool, bool)>,
    labels: PinLabels,
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value).encode_wide().chain([0]).collect()
}

fn scale_px(logical: u32, scale: f64) -> u32 {
    (f64::from(logical) * scale).round().max(1.0) as u32
}

fn ensure_class_registered() -> Result<HINSTANCE, AppError> {
    let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }
        .map_err(|_| AppError::new(ErrorCode::Unavailable))?
        .into();
    let registered = CLASS_REGISTERED.get_or_init(|| {
        let class_name = wide(CLASS_NAME);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance,
            hCursor: cursor,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) != 0 }
    });
    if !registered {
        return Err(AppError::new(ErrorCode::Unavailable));
    }
    Ok(instance)
}

fn close_all_on_main_thread() {
    let hwnds: Vec<isize> = WINDOWS.with(|map| map.borrow().keys().copied().collect());
    for raw in hwnds {
        let hwnd = HWND(raw as *mut _);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

pub fn close_all(app: &AppHandle) {
    let _ = app.run_on_main_thread(close_all_on_main_thread);
}

pub fn open(
    app: &AppHandle,
    id: u64,
    image: PinnedImageData,
    placement: PinPlacement,
    labels: PinLabels,
    activate: bool,
) -> Result<(), AppError> {
    let instance = ensure_class_registered()?;
    let scale = placement.scale_factor;
    let width_px = scale_px(placement.width, scale);
    let height_px = scale_px(placement.height, scale);
    let x_px = (f64::from(placement.x) * scale).round() as i32;
    let y_px = (f64::from(placement.y) * scale).round() as i32;

    let state = Rc::new(PinWindowData {
        id,
        app: app.clone(),
        img_w: image.width,
        img_h: image.height,
        bgra: rgba_to_premultiplied_bgra(&image.rgba),
        scale,
        natural_w_px: scale_px(placement.natural_width, scale),
        natural_h_px: scale_px(placement.natural_height, scale),
        min_w_px: scale_px(placement.min_width, scale),
        min_h_px: scale_px(placement.min_height, scale),
        max_w_px: scale_px(placement.max_width, scale),
        max_h_px: scale_px(placement.max_height, scale),
        size_px: Cell::new((width_px, height_px)),
        hover: Cell::new((false, false)),
        labels,
    });

    let class_name = wide(CLASS_NAME);
    let title = wide("UClip Pin");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_THICKFRAME,
            x_px,
            y_px,
            width_px as i32,
            height_px as i32,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|_| AppError::new(ErrorCode::Unavailable))?;

    WINDOWS.with(|map| {
        map.borrow_mut().insert(hwnd.0 as isize, state.clone());
    });
    if !render_layered(hwnd, &state) {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return Err(AppError::new(ErrorCode::Unavailable));
    }

    unsafe {
        if activate {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
    Ok(())
}

fn blend_premultiplied(dst: &mut [u8], r: u8, g: u8, b: u8, a: u8) {
    let alpha = u16::from(a);
    let inv = 255 - alpha;
    let sb = (u16::from(b) * alpha + 127) / 255;
    let sg = (u16::from(g) * alpha + 127) / 255;
    let sr = (u16::from(r) * alpha + 127) / 255;
    dst[0] = (sb + (u16::from(dst[0]) * inv + 127) / 255).min(255) as u8;
    dst[1] = (sg + (u16::from(dst[1]) * inv + 127) / 255).min(255) as u8;
    dst[2] = (sr + (u16::from(dst[2]) * inv + 127) / 255).min(255) as u8;
    dst[3] = (alpha + (u16::from(dst[3]) * inv + 127) / 255).min(255) as u8;
}

fn paint_frame_and_controls(pixels: &mut [u8], w: u32, h: u32, state: &PinWindowData) {
    let width = w as usize;
    let height = h as usize;
    // Keep fully transparent pixels minimally hit-testable (alpha=1, visually invisible).
    for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
            px[3] = 1;
        }
    }

    // Dual 1px hairline border.
    for x in 0..width {
        blend_premultiplied(&mut pixels[x * 4..x * 4 + 4], 0, 0, 0, 132);
        let bottom = ((height - 1) * width + x) * 4;
        blend_premultiplied(&mut pixels[bottom..bottom + 4], 0, 0, 0, 132);
    }
    for y in 1..height.saturating_sub(1) {
        let left = (y * width) * 4;
        let right = (y * width + width - 1) * 4;
        blend_premultiplied(&mut pixels[left..left + 4], 0, 0, 0, 132);
        blend_premultiplied(&mut pixels[right..right + 4], 0, 0, 0, 132);
    }
    if width >= 4 && height >= 4 {
        for x in 1..width - 1 {
            let top = (width + x) * 4;
            let bottom = ((height - 2) * width + x) * 4;
            blend_premultiplied(&mut pixels[top..top + 4], 255, 255, 255, 86);
            blend_premultiplied(&mut pixels[bottom..bottom + 4], 255, 255, 255, 86);
        }
        for y in 2..height - 2 {
            let left = (y * width + 1) * 4;
            let right = (y * width + width - 2) * 4;
            blend_premultiplied(&mut pixels[left..left + 4], 255, 255, 255, 86);
            blend_premultiplied(&mut pixels[right..right + 4], 255, 255, 255, 86);
        }
    }

    let (hovered, close_hovered) = state.hover.get();
    if !hovered {
        return;
    }
    let logical_w = f64::from(w) / state.scale;
    let logical_h = f64::from(h) / state.scale;
    let Some((cx_l, cy_l, r_l)) = close_button_circle(logical_w, logical_h) else {
        return;
    };
    let cx = cx_l * state.scale;
    let cy = cy_l * state.scale;
    let radius = r_l * state.scale;
    let cross = radius * 0.38;
    let stroke = (1.1 * state.scale).max(1.0);
    let (bg_r, bg_g, bg_b, bg_a) = if close_hovered {
        (214, 56, 56, 236)
    } else {
        (26, 26, 30, 188)
    };

    let min_x = (cx - radius - 2.0).floor().max(0.0) as usize;
    let max_x = ((cx + radius + 2.0).ceil() as usize).min(width);
    let min_y = (cy - radius - 2.0).floor().max(0.0) as usize;
    let max_y = ((cy + radius + 2.0).ceil() as usize).min(height);

    for y in min_y..max_y {
        for x in min_x..max_x {
            let dx = x as f64 + 0.5 - cx;
            let dy = y as f64 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist <= radius + 0.5 {
                let coverage = (radius + 0.5 - dist).clamp(0.0, 1.0);
                let idx = (y * width + x) * 4;
                let a = (f64::from(bg_a) * coverage).round() as u8;
                blend_premultiplied(&mut pixels[idx..idx + 4], bg_r, bg_g, bg_b, a);

                // Anti-aliased X mark inside the close circle.
                if dx.abs() <= cross + stroke && dy.abs() <= cross + stroke {
                    let d1 = (dx - dy).abs() * std::f64::consts::FRAC_1_SQRT_2;
                    let d2 = (dx + dy).abs() * std::f64::consts::FRAC_1_SQRT_2;
                    let d_line = d1.min(d2);
                    if d_line <= stroke + 0.5 {
                        let line_cov = (stroke + 0.5 - d_line).clamp(0.0, 1.0);
                        let la = (242.0 * line_cov).round() as u8;
                        blend_premultiplied(&mut pixels[idx..idx + 4], 255, 255, 255, la);
                    }
                }
            }
        }
    }
}

fn render_layered(hwnd: HWND, state: &PinWindowData) -> bool {
    let (w, h) = state.size_px.get();
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return false;
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return false;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut core::ffi::c_void = null_mut();
        let mut rendered = false;
        if let Ok(bitmap) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            if !bits.is_null() {
                let len = (w as usize) * (h as usize) * 4;
                let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), len);
                resample_premultiplied_bgra(&state.bgra, state.img_w, state.img_h, pixels, w, h);
                paint_frame_and_controls(pixels, w, h, state);

                let old = SelectObject(mem_dc, bitmap.into());
                let size = SIZE {
                    cx: w as i32,
                    cy: h as i32,
                };
                let src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                rendered = UpdateLayeredWindow(
                    hwnd,
                    Some(screen_dc),
                    None,
                    Some(&size),
                    Some(mem_dc),
                    Some(&src),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                )
                .is_ok();
                let _ = SelectObject(mem_dc, old);
            }
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        rendered
    }
}

fn update_hover(hwnd: HWND, state: &PinWindowData, tracking: Option<TRACKMOUSEEVENT_FLAGS>) {
    let mut pt = POINT::default();
    let mut rect = RECT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() || GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
    }
    let inside = pt.x >= rect.left && pt.x < rect.right && pt.y >= rect.top && pt.y < rect.bottom;
    let logical_x = f64::from(pt.x - rect.left) / state.scale;
    let logical_y = f64::from(pt.y - rect.top) / state.scale;
    let logical_w = f64::from((rect.right - rect.left).max(1)) / state.scale;
    let logical_h = f64::from((rect.bottom - rect.top).max(1)) / state.scale;
    let close_now = inside
        && hit_test(logical_x, logical_y, logical_w, logical_h, true) == HitZone::CloseButton;

    if let Some(flags) = tracking.filter(|_| inside) {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: flags,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
    }

    if state.hover.replace((inside, close_now)) != (inside, close_now) {
        render_layered(hwnd, state);
    }
}

fn show_context_menu(hwnd: HWND, state: &Rc<PinWindowData>) {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() {
            return;
        }
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let reset = wide(state.labels.reset_size);
        let close = wide(state.labels.close);
        let close_all = wide(state.labels.close_all);
        let _ = AppendMenuW(menu, MF_STRING, MENU_RESET, PCWSTR(reset.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, MENU_CLOSE, PCWSTR(close.as_ptr()));
        let _ = AppendMenuW(menu, MF_STRING, MENU_CLOSE_ALL, PCWSTR(close_all.as_ptr()));
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            Some(null()),
        );
        let _ = DestroyMenu(menu);
        // TrackPopupMenu runs a nested message loop. The owner may have closed meanwhile.
        if !window_state(hwnd).is_some_and(|current| Rc::ptr_eq(&current, state)) {
            return;
        }
        match cmd.0 as usize {
            MENU_RESET => reset_window_size(hwnd, state),
            MENU_CLOSE => {
                let _ = DestroyWindow(hwnd);
            }
            MENU_CLOSE_ALL => close_all_on_main_thread(),
            _ => {}
        }
    }
}

fn reset_window_size(hwnd: HWND, state: &PinWindowData) {
    let mut rect = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
        let cur_w = (rect.right - rect.left).max(1);
        let cur_h = (rect.bottom - rect.top).max(1);
        let next_w = state.natural_w_px as i32;
        let next_h = state.natural_h_px as i32;
        let next_x = rect.left + (cur_w - next_w) / 2;
        let next_y = rect.top + (cur_h - next_h) / 2;
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            next_x,
            next_y,
            next_w,
            next_h,
            SWP_NOACTIVATE,
        );
    }
}

fn window_state(hwnd: HWND) -> Option<Rc<PinWindowData>> {
    WINDOWS.with(|map| map.borrow().get(&(hwnd.0 as isize)).cloned())
}

fn hit_zone_to_ht(zone: HitZone) -> isize {
    match zone {
        HitZone::CloseButton => HTCLIENT as isize,
        HitZone::Move => HTCAPTION as isize,
        HitZone::Resize(ResizeEdge::North) => HTTOP as isize,
        HitZone::Resize(ResizeEdge::South) => HTBOTTOM as isize,
        HitZone::Resize(ResizeEdge::East) => HTRIGHT as isize,
        HitZone::Resize(ResizeEdge::West) => HTLEFT as isize,
        HitZone::Resize(ResizeEdge::NorthWest) => HTTOPLEFT as isize,
        HitZone::Resize(ResizeEdge::NorthEast) => HTTOPRIGHT as isize,
        HitZone::Resize(ResizeEdge::SouthWest) => HTBOTTOMLEFT as isize,
        HitZone::Resize(ResizeEdge::SouthEast) => HTBOTTOMRIGHT as isize,
    }
}

fn wmsz_to_edge(wparam: WPARAM) -> ResizeEdge {
    match wparam.0 as u32 {
        WMSZ_TOP => ResizeEdge::North,
        WMSZ_BOTTOM => ResizeEdge::South,
        WMSZ_RIGHT => ResizeEdge::East,
        WMSZ_LEFT => ResizeEdge::West,
        WMSZ_TOPLEFT => ResizeEdge::NorthWest,
        WMSZ_TOPRIGHT => ResizeEdge::NorthEast,
        WMSZ_BOTTOMLEFT => ResizeEdge::SouthWest,
        WMSZ_BOTTOMRIGHT => ResizeEdge::SouthEast,
        _ => ResizeEdge::SouthEast,
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Keep the native sizing loop while drawing the entire layered window ourselves.
    if msg == WM_NCCALCSIZE {
        return LRESULT(0);
    }
    // Win32 can dispatch messages synchronously from rendering and window APIs.
    let Some(state) = window_state(hwnd) else {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    };

    match msg {
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                let lx = f64::from(x - rect.left) / state.scale;
                let ly = f64::from(y - rect.top) / state.scale;
                let lw = f64::from((rect.right - rect.left).max(1)) / state.scale;
                let lh = f64::from((rect.bottom - rect.top).max(1)) / state.scale;
                let zone = hit_test(lx, ly, lw, lh, true);
                return LRESULT(hit_zone_to_ht(zone));
            }
            LRESULT(HTCAPTION as isize)
        }
        WM_SIZING => {
            if let Some(rect) = (lparam.0 as *mut RECT).as_mut() {
                let proposed = Rect {
                    x: rect.left,
                    y: rect.top,
                    width: (rect.right - rect.left).max(1) as u32,
                    height: (rect.bottom - rect.top).max(1) as u32,
                };
                let locked = aspect_locked_rect(
                    wmsz_to_edge(wparam),
                    proposed,
                    SizeConstraints {
                        aspect_w: state.img_w,
                        aspect_h: state.img_h,
                        min_w: state.min_w_px,
                        min_h: state.min_h_px,
                        max_w: state.max_w_px,
                        max_h: state.max_h_px,
                    },
                );
                rect.left = locked.x;
                rect.top = locked.y;
                rect.right = locked.x + locked.width as i32;
                rect.bottom = locked.y + locked.height as i32;
                return LRESULT(1);
            }
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGED => {
            if let Some(pos) = (lparam.0 as *const WINDOWPOS).as_ref() {
                if !pos.flags.contains(SWP_NOSIZE) && pos.cx > 0 && pos.cy > 0 {
                    let next = (pos.cx as u32, pos.cy as u32);
                    if state.size_px.replace(next) != next {
                        render_layered(hwnd, &state);
                    }
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSEMOVE => {
            update_hover(hwnd, &state, Some(TME_LEAVE));
            LRESULT(0)
        }
        WM_NCMOUSEMOVE => {
            update_hover(hwnd, &state, Some(TME_LEAVE | TME_NONCLIENT));
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
            // The cursor can still be over the caption after a native move. Tracking
            // the client area here posts another leave and can starve the next input.
            update_hover(hwnd, &state, None);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let lx = f64::from(x) / state.scale;
            let ly = f64::from(y) / state.scale;
            let (width, height) = state.size_px.get();
            let lw = f64::from(width) / state.scale;
            let lh = f64::from(height) / state.scale;
            if hit_test(lx, ly, lw, lh, true) == HitZone::CloseButton {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_MBUTTONDOWN | WM_NCMBUTTONDOWN => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_NCRBUTTONUP => {
            show_context_menu(hwnd, &state);
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            if delta != 0 {
                let factor = if delta > 0 {
                    ZOOM_STEP
                } else {
                    1.0 / ZOOM_STEP
                };
                let mut rect = RECT::default();
                if GetWindowRect(hwnd, &mut rect).is_ok() {
                    let next = zoom_rect(
                        Rect {
                            x: rect.left,
                            y: rect.top,
                            width: (rect.right - rect.left).max(1) as u32,
                            height: (rect.bottom - rect.top).max(1) as u32,
                        },
                        SizeConstraints {
                            aspect_w: state.img_w,
                            aspect_h: state.img_h,
                            min_w: state.min_w_px,
                            min_h: state.min_h_px,
                            max_w: state.max_w_px,
                            max_h: state.max_h_px,
                        },
                        factor,
                    );
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        next.x,
                        next.y,
                        next.width as i32,
                        next.height as i32,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            if vk == b'0' as u16 || vk == VK_NUMPAD0.0 {
                reset_window_size(hwnd, &state);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_NCDESTROY => {
            WINDOWS.with(|map| {
                map.borrow_mut().remove(&(hwnd.0 as isize));
            });
            state.app.state::<PinnedImageState>().release(state.id);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
