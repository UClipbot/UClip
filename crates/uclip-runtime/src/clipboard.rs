//! Shared native clipboard formats and publication.
use std::path::Path;
use uclip_core::{AppError, ClipPayload, ErrorCode};

#[cfg(any(target_os = "windows", target_os = "macos"))]
pub use crate::clipboard_native::Context;
#[cfg(target_os = "windows")]
pub use crate::clipboard_native::{process_executable_name, ClipboardWrite};
#[cfg(target_os = "linux")]
use clipboard_rs::{Clipboard, ClipboardContent};
#[cfg(target_os = "linux")]
use x11rb::connection::RequestConnection;

#[cfg(target_os = "linux")]
pub enum Context {
    X11 {
        clipboard: clipboard_rs::ClipboardContext,
        max_property_bytes: usize,
    },
    Wayland(Box<crate::clipboard_wayland::Wayland>),
    /// A GUI may supply a focused-window writer if data control is unavailable.
    Foreground(fn(ClipPayload, &str, &[u8]) -> Result<(), AppError>),
}

#[cfg(target_os = "linux")]
pub fn wayland_session() -> bool {
    std::env::var("XDG_SESSION_TYPE").is_ok_and(|session| session == "wayland")
        || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

#[cfg(target_os = "linux")]
impl Context {
    pub fn new() -> Result<Self, AppError> {
        if wayland_session() {
            return crate::clipboard_wayland::Wayland::new()
                .map(Box::new)
                .map(Self::Wayland);
        }
        let (connection, _) = x11rb::connect(None).map_err(|_| error())?;
        // ChangeProperty has a 24-byte header and BIG-REQUESTS can add four bytes.
        // The server limit and the remaining capacity are both four-byte aligned.
        let max_property_bytes = connection.maximum_request_bytes().saturating_sub(28);
        let clipboard = clipboard_rs::ClipboardContext::new().map_err(|_| error())?;
        Ok(Self::X11 {
            clipboard,
            max_property_bytes,
        })
    }
}

#[cfg(target_os = "macos")]
pub const MARKER: &str = "com.uclip.internal";
#[cfg(not(target_os = "macos"))]
pub const MARKER: &str = "application/x-uclip-internal";
#[cfg(target_os = "macos")]
pub const CLI_MARKER: &str = "com.uclip.cli-transient";
#[cfg(not(target_os = "macos"))]
pub const CLI_MARKER: &str = "application/x-uclip-cli-transient";

#[derive(Clone)]
pub struct Captured {
    pub formats: uclip_core::workflow::Formats,
    pub payload: ClipPayload,
    pub source_app: Option<String>,
}

fn error() -> AppError {
    AppError::new(ErrorCode::Clipboard)
}

pub fn sensitive(
    formats: &[String],
    get_buffer: impl Fn(&str) -> Result<Vec<u8>, AppError>,
) -> bool {
    formats.iter().any(|format| {
        let lower = format.to_ascii_lowercase();
        if lower.contains("concealed")
            || lower.contains("transient")
            || lower.contains("passwordmanager")
            || lower.contains("keepass")
            || lower == "excludeclipboardcontentfrommonitorprocessing"
        {
            return true;
        }
        if lower == "canincludeinclipboardhistory" || lower == "canuploadtocloudclipboard" {
            return get_buffer(format).map_or(true, |v| v.iter().all(|b| *b == 0));
        }
        false
    })
}
pub fn normalize_files(files: Vec<String>) -> Result<Vec<String>, AppError> {
    files
        .into_iter()
        .map(|path| {
            if path.starts_with("file:") {
                let uri = url::Url::parse(&path).map_err(|_| error())?;
                if uri
                    .host_str()
                    .is_some_and(|h| !h.is_empty() && h != "localhost")
                    || uri.query().is_some()
                    || uri.fragment().is_some()
                {
                    return Err(AppError::new(ErrorCode::InvalidInput));
                }
                uri.to_file_path()
                    .map_err(|_| error())?
                    .into_os_string()
                    .into_string()
                    .map_err(|_| error())
            } else if Path::new(&path).is_absolute() {
                Ok(path)
            } else {
                Err(AppError::new(ErrorCode::InvalidInput))
            }
        })
        .collect()
}
#[cfg(target_os = "linux")]
pub fn write(
    context: &Context,
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
) -> Result<(), AppError> {
    validate_write(&payload)?;
    let (clipboard, max_property_bytes) = match context {
        Context::Foreground(publish) => return publish(payload, format, marker),
        Context::Wayland(w) => return w.write(payload, format, marker),
        Context::X11 {
            clipboard,
            max_property_bytes,
        } => (clipboard, *max_property_bytes),
    };
    let check_property_size = |length: usize| {
        if length > max_property_bytes {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        Ok(())
    };
    check_property_size(marker.len())?;
    let content = match payload {
        ClipPayload::Text(text) => {
            check_property_size(text.len())?;
            ClipboardContent::Text(text)
        }
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => {
            let bytes = crate::clipboard_native::png(width, height, rgba)?;
            check_property_size(bytes.len())?;
            ClipboardContent::Other("image/png".into(), bytes)
        }
        ClipPayload::Files(paths) => {
            let paths = paths
                .iter()
                .map(|p| {
                    url::Url::from_file_path(p)
                        .map(|u| u.to_string())
                        .map_err(|_| error())
                })
                .collect::<Result<Vec<_>, _>>()?;
            // The largest clipboard-rs file targets are the CRLF URI list and
            // the GNOME/Nautilus URI lists with a "copy\n" prefix.
            let uri_bytes: usize = paths.iter().map(String::len).sum();
            let separators = paths.len() - 1;
            check_property_size(uri_bytes + (2 * separators).max(5 + separators))?;
            ClipboardContent::Files(paths)
        }
    };
    clipboard
        .set(vec![
            content,
            ClipboardContent::Other(format.into(), marker.to_vec()),
        ])
        .map_err(|_| error())
}
#[cfg(target_os = "windows")]
pub fn write(
    context: &Context,
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
) -> Result<ClipboardWrite, AppError> {
    validate_write(&payload)?;
    context.write(payload, format, marker)
}
#[cfg(target_os = "macos")]
pub fn write(
    context: &Context,
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
) -> Result<(), AppError> {
    validate_write(&payload)?;
    context.write(payload, format, marker)
}
/// Optional representations are read from the same clipboard generation.
pub fn rich_formats(
    names: &[String],
    read: impl Fn(&str, usize) -> Result<Vec<u8>, AppError>,
) -> uclip_core::workflow::Formats {
    let get = |types: &[&str]| {
        names
            .iter()
            .find(|name| {
                types.iter().any(|ty| {
                    name.split(';')
                        .next()
                        .is_some_and(|s| s.eq_ignore_ascii_case(ty))
                })
            })
            .and_then(|name| read(name, uclip_core::MAX_TEXT_BYTES).ok())
            .filter(|bytes| !bytes.is_empty() && bytes.len() <= uclip_core::MAX_TEXT_BYTES)
    };
    let html = get(&["text/html", "public.html", "HTML Format"])
        .and_then(|v| String::from_utf8(v).ok())
        .map(|s| {
            let mut html = s.trim_end_matches('\0');
            if html.starts_with("Version:") {
                let field = |k: &str| {
                    html.lines()
                        .take(12)
                        .find_map(|line| line.strip_prefix(k)?.trim().parse::<usize>().ok())
                };
                if let (Some(a), Some(b)) = (field("StartFragment:"), field("EndFragment:")) {
                    html = html.get(a..b).unwrap_or("");
                }
            }
            html.to_owned()
        })
        .filter(|s| !s.is_empty());
    let rtf = get(&[
        "text/rtf",
        "application/rtf",
        "public.rtf",
        "Rich Text Format",
    ])
    .filter(|v| v.starts_with(b"{\\rtf"));
    uclip_core::workflow::Formats { html, rtf }
}

#[cfg(not(target_os = "linux"))]
pub fn write_rich(
    context: &Context,
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
    rich: uclip_core::workflow::Formats,
) -> Result<RichWrite, AppError> {
    validate_write(&payload)?;
    context.write_rich(payload, format, marker, rich)
}
#[cfg(target_os = "windows")]
type RichWrite = ClipboardWrite;
#[cfg(target_os = "macos")]
type RichWrite = ();

fn validate_write(payload: &ClipPayload) -> Result<(), AppError> {
    payload.validate()?;
    if let ClipPayload::Files(paths) = payload {
        if paths
            .iter()
            .any(|p| !Path::new(p).try_exists().unwrap_or(false))
        {
            return Err(AppError::new(ErrorCode::MissingFile));
        }
    }
    Ok(())
}

/// Keep format priority, parser limits and local-file validation identical on Linux.
#[cfg(target_os = "linux")]
pub fn linux_payload(
    formats: &[String],
    buffer: impl Fn(&str, usize) -> Result<Vec<u8>, AppError>,
) -> Result<Option<ClipPayload>, AppError> {
    use clipboard_rs::{common::RustImage, RustImageData};
    use std::io::Cursor;
    use uclip_core::MAX_IMAGE_PIXELS;
    if let Some(format) = [
        "text/uri-list",
        "x-special/gnome-copied-files",
        "x-special/nautilus-clipboard",
    ]
    .iter()
    .find(|format| formats.iter().any(|f| f == **format))
    {
        let data = buffer(format, 8 * 1024 * 1024)?;
        let text = String::from_utf8(data).map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
        let files = text
            .lines()
            .skip(if *format == "text/uri-list" { 0 } else { 1 })
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
            .map(String::from)
            .collect();
        return Ok(Some(ClipPayload::Files(normalize_files(files)?)));
    }
    if let Some(format) = ["image/png", "image/jpeg"]
        .iter()
        .find(|format| formats.iter().any(|f| f == **format))
    {
        let data = buffer(format, 40 * 1024 * 1024)?;
        let mut reader = image::ImageReader::new(Cursor::new(data))
            .with_guessed_format()
            .map_err(|_| error())?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(8192);
        limits.max_image_height = Some(8192);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let image = RustImageData::from_dynamic_image(reader.decode().map_err(|e| {
            AppError::new(if matches!(e, image::ImageError::Limits(_)) {
                ErrorCode::LimitExceeded
            } else {
                ErrorCode::InvalidInput
            })
        })?);
        let (width, height) = image.get_size();
        if u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        return Ok(Some(ClipPayload::Image {
            width,
            height,
            rgba: image.to_rgba8().map_err(|_| error())?.into_raw(),
        }));
    }
    if let Some(format) = [
        "UTF8_STRING",
        "text/plain;charset=utf-8",
        "text/plain;charset=UTF-8",
        "text/plain",
        "STRING",
    ]
    .iter()
    .find(|format| formats.iter().any(|f| f == **format))
    {
        let bytes = buffer(format, uclip_core::MAX_TEXT_BYTES)?;
        let text = if *format == "STRING" {
            bytes.into_iter().map(char::from).collect()
        } else {
            String::from_utf8(bytes).map_err(|_| AppError::new(ErrorCode::InvalidInput))?
        };
        return Ok(if text.is_empty() {
            None
        } else {
            Some(ClipPayload::Text(text))
        });
    }
    Ok(None)
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn sensitive_markers_override_other_formats_and_unreadable_flags_fail_closed() {
        for name in [
            "org.nspasteboard.ConcealedType",
            "org.nspasteboard.TransientType",
            "application/x-kde-passwordManagerHint",
            "KeePassXC",
            "ExcludeClipboardContentFromMonitorProcessing",
        ] {
            assert!(sensitive(
                &["text/plain".into(), name.into()],
                |_| unreachable!()
            ));
        }
        for name in ["CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
            let formats = [name.into()];
            assert!(sensitive(&formats, |_| Err(error())));
            assert!(sensitive(&formats, |_| Ok(vec![0; 4])));
            assert!(!sensitive(&formats, |_| Ok(vec![1, 0, 0, 0])));
        }
    }

    #[test]
    fn html_uses_byte_offsets_and_invalid_fragments_do_not_discard_rtf() {
        let fragment = "<b>中文</b>";
        let header = |start: usize, end: usize| {
            format!("Version:1.0\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n")
        };
        let start = header(0, 0).len();
        let rtf = br"{\rtf1 document}";
        for offset in [0, 4] {
            let rich = rich_formats(
                &["HTML Format".into(), "Rich Text Format".into()],
                |key, _| {
                    if key == "HTML Format" {
                        Ok(format!(
                            "{}{fragment}\0",
                            header(start + offset, start + fragment.len())
                        )
                        .into_bytes())
                    } else {
                        Ok(rtf.to_vec())
                    }
                },
            );
            assert_eq!(rich.rtf.as_deref(), Some(rtf.as_slice()));
            assert_eq!(rich.html.as_deref(), (offset == 0).then_some(fragment));
        }
    }
}
