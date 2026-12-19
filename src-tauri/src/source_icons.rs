//! History sources are untrusted names. Only resolve them against local
//! application identities, never as file names, commands or URLs.
use base64::{engine::general_purpose::STANDARD, Engine};
use std::collections::HashMap;

type Icons = HashMap<String, String>;

fn valid(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 256
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

fn data_url(bytes: Vec<u8>) -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(bytes))
}

#[tauri::command]
pub(crate) async fn source_icons(app: tauri::AppHandle, sources: Vec<String>) -> Icons {
    let names: HashMap<_, _> = sources
        .into_iter()
        .take(32)
        .filter(|s| valid(s))
        .map(|s| (s.to_lowercase(), s))
        .collect();
    if names.is_empty() {
        return Icons::new();
    }

    #[cfg(target_os = "windows")]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(move || resolve(names))
            .await
            .unwrap_or_default()
    }
    #[cfg(not(target_os = "windows"))]
    {
        #[cfg(target_os = "linux")]
        let _ = tauri::async_runtime::spawn_blocking(desktop_icons).await;
        let (send, receive) = tokio::sync::oneshot::channel();
        if app
            .run_on_main_thread(move || {
                let _ = send.send(resolve(names));
            })
            .is_err()
        {
            return Icons::new();
        }
        receive.await.unwrap_or_default()
    }
}

// WM_CLASS can differ from both the localized display name and the theme icon.
#[cfg(target_os = "linux")]
fn desktop_icons() -> &'static HashMap<String, String> {
    use gtk::{gio, gio::prelude::*};
    static INDEX: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = HashMap::new();
        for app in gio::AppInfo::all() {
            let Some(icon) = app
                .icon()
                .and_then(|i| i.downcast::<gio::ThemedIcon>().ok())
            else {
                continue;
            };
            let Some(name) = icon.names().into_iter().find(|s| valid(s)) else {
                continue;
            };
            let class = app
                .downcast_ref::<gio::DesktopAppInfo>()
                .and_then(|info| info.startup_wm_class());
            for key in [class, app.id(), Some(app.name())].into_iter().flatten() {
                index.insert(
                    key.trim_end_matches(".desktop").to_lowercase(),
                    name.to_string(),
                );
            }
        }
        index
    })
}

#[cfg(target_os = "linux")]
fn resolve(names: Icons) -> Icons {
    use gtk::prelude::*;
    let Some(theme) = gtk::IconTheme::default() else {
        return Icons::new();
    };
    let index = desktop_icons();
    names
        .into_iter()
        .filter_map(|(key, source)| {
            let pixbuf = [index.get(&key), Some(&source), Some(&key)]
                .into_iter()
                .flatten()
                .find_map(|name| {
                    theme
                        .load_icon(name, 32, gtk::IconLookupFlags::FORCE_SIZE)
                        .ok()
                        .flatten()
                })?;
            let bytes = pixbuf.save_to_bufferv("png", &[]).ok()?;
            Some((source, data_url(bytes)))
        })
        .collect()
}

#[cfg(target_os = "macos")]
fn resolve(mut names: Icons) -> Icons {
    use objc2_app_kit::NSWorkspace;
    let mut icons = Icons::new();
    for app in NSWorkspace::sharedWorkspace().runningApplications().iter() {
        if names.is_empty() {
            break;
        }
        let Some(source) = [app.localizedName(), app.bundleIdentifier()]
            .into_iter()
            .flatten()
            .find_map(|s| names.remove(&s.to_string().to_lowercase()))
        else {
            continue;
        };
        let Some(data) = app.icon().and_then(|icon| icon.TIFFRepresentation()) else {
            continue;
        };
        if data.len() > 8 * 1024 * 1024 {
            continue;
        }
        let Ok(image) =
            image::load_from_memory_with_format(&data.to_vec(), image::ImageFormat::Tiff)
        else {
            continue;
        };
        let icon = image.thumbnail(32, 32).into_rgba8();
        if let Ok(bytes) =
            uclip_runtime::clipboard_native::png(icon.width(), icon.height(), icon.into_raw())
        {
            icons.insert(source, data_url(bytes));
        }
    }
    icons
}

#[cfg(target_os = "windows")]
fn resolve(mut names: Icons) -> Icons {
    use uclip_runtime::clipboard::process_executable_name;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let mut icons = Icons::new();
    // Bound the walk in case the Z order changes. Class icons are borrowed.
    let mut next = unsafe { GetTopWindow(None) };
    let mut processes = HashMap::new();
    for _ in 0..512 {
        if names.is_empty() {
            break;
        }
        let Ok(hwnd) = next else { break };
        next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            continue;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        let Some(key) = processes
            .entry(pid)
            .or_insert_with(|| process_executable_name(pid).map(|s| s.to_lowercase()))
            .as_ref()
        else {
            continue;
        };
        if !names.contains_key(key) {
            continue;
        }
        for class in [GCLP_HICON, GCLP_HICONSM] {
            let handle = unsafe { GetClassLongPtrW(hwnd, class) };
            if handle == 0 {
                continue;
            }
            if let Some(bytes) = draw_icon(HICON(handle as *mut _)) {
                if let Some(source) = names.remove(key) {
                    icons.insert(source, data_url(bytes));
                }
                break;
            }
        }
    }
    icons
}

#[cfg(target_os = "windows")]
fn draw_icon(icon: windows::Win32::UI::WindowsAndMessaging::HICON) -> Option<Vec<u8>> {
    use windows::Win32::{
        Graphics::Gdi::*,
        UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL},
    };
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 32,
            biHeight: -32,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: the 32-bit top-down DIB owns 32*32*4 bytes until DeleteObject.
    // Flush drawing before reading it, then restore and release the GDI objects.
    let mut pixels = unsafe {
        let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() || bits.is_null() {
            if !dc.is_invalid() {
                let _ = DeleteDC(dc);
            }
            let _ = DeleteObject(bitmap.into());
            return None;
        }
        bits.write_bytes(0, 4096);
        let old = SelectObject(dc, bitmap.into());
        let drawn = !old.is_invalid()
            && DrawIconEx(dc, 0, 0, icon, 32, 32, 0, None, DI_NORMAL).is_ok()
            && GdiFlush().as_bool();
        let bytes = drawn.then(|| std::slice::from_raw_parts(bits.cast::<u8>(), 4096).to_vec());
        SelectObject(dc, old);
        let _ = DeleteDC(dc);
        let _ = DeleteObject(bitmap.into());
        bytes?
    };
    if pixels.chunks_exact(4).all(|p| p[3] == 0) {
        return None;
    }
    for p in pixels.chunks_exact_mut(4) {
        p.swap(0, 2);
        let alpha = p[3] as u16;
        if alpha > 0 && alpha < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u16 * 255) / alpha).min(255) as u8;
            }
        }
    }
    uclip_runtime::clipboard_native::png(32, 32, pixels).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_simple_app_names_are_accepted() {
        for s in [
            "",
            "../browser",
            "file:///tmp/x",
            "C:\\x",
            "a\0b",
            "..",
            &"a".repeat(257),
        ] {
            assert!(!valid(s));
        }
        assert!(valid("Google Chrome"));
        assert!(valid("org.gnome.Terminal"));
    }
}
