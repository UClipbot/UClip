//! The host captures one display per explicit request. Plugins never receive a screen handle.
use super::{worker, Error};
use crate::desktop;
use image::RgbaImage;
use tauri::{AppHandle, Manager};
use uclip_core::ClipPayload;

fn pointer_monitor(app: &AppHandle) -> Option<tauri::Monitor> {
    if desktop::wayland() {
        return None; // The portal lets the user select the capture area.
    }
    let point = app.cursor_position().ok()?;
    // Tao returns physical cursor coordinates, but queries GDK and Core Graphics
    // in logical units. Windows uses physical coordinates for both calls.
    #[cfg(target_os = "linux")]
    let point = point.to_logical::<f64>(app.get_webview_window("main")?.scale_factor().ok()?);
    #[cfg(target_os = "macos")]
    let point = point.to_logical::<f64>(app.primary_monitor().ok()??.scale_factor());
    app.monitor_from_point(point.x, point.y).ok().flatten()
}

pub(super) async fn capture(app: &AppHandle) -> Result<ClipPayload, Error> {
    let window = app.get_webview_window("main").ok_or(Error::Screen)?;
    let monitor = pointer_monitor(app);
    let _ = crate::hover_preview::hide(app, None, false);
    if window.is_visible().unwrap_or(false) {
        window.hide().map_err(|_| Error::Screen)?;
        tokio::time::sleep(std::time::Duration::from_millis(180)).await;
    }
    let handle = app.clone();
    let result = worker(move || {
        let image = take(&handle, monitor)?;
        check_size(image.width(), image.height())?;
        let image = if u64::from(image.width()) * u64::from(image.height())
            > uclip_core::MAX_IMAGE_PIXELS
        {
            image::DynamicImage::ImageRgba8(image)
                .thumbnail(1280, 1280)
                .into_rgba8()
        } else {
            image
        };
        Ok(ClipPayload::Image {
            width: image.width(),
            height: image.height(),
            rgba: image.into_raw(),
        })
    })
    .await;
    if desktop::show(app, false).is_err() {
        let _ = window.show();
        let _ = window.unminimize();
    }
    result
}

fn check_size(w: u32, h: u32) -> Result<(), Error> {
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 33_554_432 {
        return Err(Error::Limit);
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn take(_: &AppHandle, monitor: Option<tauri::Monitor>) -> Result<RgbaImage, Error> {
    let display = monitor.ok_or(Error::Screen)?;
    let pos = display.position();
    // Core Graphics takes desktop points whereas Windows uses physical pixels.
    #[cfg(target_os = "macos")]
    let pos = pos.to_logical::<i32>(display.scale_factor());
    let screen = xcap::Monitor::from_point(pos.x + 1, pos.y + 1).map_err(|_| Error::Screen)?;
    check_size(
        screen.width().map_err(|_| Error::Screen)?,
        screen.height().map_err(|_| Error::Screen)?,
    )?;
    screen.capture_image().map_err(|_| Error::Screen)
}

#[cfg(target_os = "linux")]
fn take(app: &AppHandle, monitor: Option<tauri::Monitor>) -> Result<RgbaImage, Error> {
    use x11rb::{
        connection::Connection,
        image::{BitsPerPixel, Image, ImageOrder, PixelLayout},
    };
    if desktop::wayland() {
        let path = crate::wayland_portal::screenshot(&app.config().identifier)
            .map_err(|_| Error::Screen)?;
        let file = std::fs::File::open(path).map_err(|_| Error::Screen)?;
        let metadata = file.metadata().map_err(|_| Error::Screen)?;
        if !metadata.is_file() || metadata.len() > 32 * 1024 * 1024 {
            return Err(Error::Limit);
        }
        let decoder = image::codecs::png::PngDecoder::new(std::io::BufReader::new(file))
            .map_err(|_| Error::Screen)?;
        let (w, h) = image::ImageDecoder::dimensions(&decoder);
        check_size(w, h)?;
        return image::DynamicImage::from_decoder(decoder)
            .map(|i| i.into_rgba8())
            .map_err(|_| Error::Screen);
    }
    let display = monitor.ok_or(Error::Screen)?;
    let size = display.size();
    let pos = display.position();
    check_size(size.width, size.height)?;
    let (conn, s) = x11rb::connect(None).map_err(|_| Error::Screen)?;
    let root = &conn.setup().roots[s];
    let (img, visual) = Image::get(
        &conn,
        root.root,
        pos.x.try_into().map_err(|_| Error::Screen)?,
        pos.y.try_into().map_err(|_| Error::Screen)?,
        size.width.try_into().map_err(|_| Error::Limit)?,
        size.height.try_into().map_err(|_| Error::Limit)?,
    )
    .map_err(|_| Error::Screen)?;
    let visual = *root
        .allowed_depths
        .iter()
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.visual_id == visual)
        .ok_or(Error::Screen)?;
    let layout = PixelLayout::from_visual_type(visual).map_err(|_| Error::Screen)?;
    if img.bits_per_pixel() == BitsPerPixel::B32
        && img.byte_order() == ImageOrder::LsbFirst
        && (visual.red_mask, visual.green_mask, visual.blue_mask) == (0xff0000, 0xff00, 0xff)
    {
        let mut data = img.data().to_vec();
        for px in data.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
        return RgbaImage::from_raw(size.width, size.height, data).ok_or(Error::Screen);
    }
    Ok(RgbaImage::from_fn(size.width, size.height, |x, y| {
        let (r, g, b) = layout.decode(img.get_pixel(x as u16, y as u16));
        image::Rgba([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8, 255])
    }))
}
