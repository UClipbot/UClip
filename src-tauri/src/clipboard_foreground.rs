//! GTK clipboard access for focused Wayland windows and large X11 selections.
use gtk::{gdk, glib, prelude::*};
use std::{sync::mpsc, time::Duration};
use uclip_core::{AppError, ClipPayload, ErrorCode};
use uclip_runtime::clipboard::{linux_payload, sensitive, CLI_MARKER, MARKER};

fn restricted() -> AppError {
    AppError::new(ErrorCode::Restricted)
}
fn focused() -> bool {
    gtk::Window::list_toplevels().iter().any(|window| {
        window
            .downcast_ref::<gtk::Window>()
            .is_some_and(|w| w.is_active())
    })
}

fn request<T: Send + 'static>(
    format: &str,
    convert: impl FnOnce(&gtk::SelectionData) -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    let (tx, rx) = mpsc::sync_channel(1);
    let format = format.to_owned();
    glib::MainContext::default().invoke(move || {
        if !focused() {
            return;
        }
        let clipboard = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
        clipboard.request_contents(&gdk::Atom::intern(&format), move |_, data| {
            if focused() && data.length() >= 0 {
                let _ = tx.send(convert(data));
            }
        });
    });
    rx.recv_timeout(Duration::from_secs(2))
        .map_err(|_| restricted())?
}

fn targets() -> Result<Vec<String>, AppError> {
    request("TARGETS", |data| {
        let atoms = data.targets().ok_or_else(restricted)?;
        if atoms.len() > 128 {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        Ok(atoms.iter().map(|a| a.name().to_string()).collect())
    })
}

pub fn read() -> Result<Option<uclip_runtime::clipboard::Captured>, AppError> {
    let formats = targets()?;
    let buffer = |format: &str, limit: usize| {
        request(format, move |data| {
            if data.length() as usize > limit {
                return Err(AppError::new(ErrorCode::LimitExceeded));
            }
            Ok(data.data())
        })
    };
    if formats.iter().any(|f| f == MARKER || f == CLI_MARKER)
        || sensitive(&formats, |mime| buffer(mime, 16))
    {
        return Ok(None);
    }
    let payload = linux_payload(&formats, buffer)?;
    let rich = if matches!(payload, Some(ClipPayload::Text(_))) {
        uclip_runtime::clipboard::rich_formats(&formats, buffer)
    } else {
        Default::default()
    };
    if targets()? != formats {
        return Err(AppError::new(ErrorCode::Busy));
    }
    Ok(payload.map(|payload| uclip_runtime::clipboard::Captured {
        payload,
        source_app: None,
        formats: rich,
    }))
}

// Without data control, GTK can still publish the user's explicit copy while
// UClip owns keyboard focus. It cannot monitor selections from other windows.
pub fn write(payload: ClipPayload, format: &str, marker: &[u8]) -> Result<(), AppError> {
    publish(payload, format, marker, true, Default::default())
}

// GTK implements the X11 INCR handshake. A single ChangeProperty request
// cannot hold a 16 MiB item's Base64 text on typical X servers.
pub fn write_rich(
    context: &uclip_runtime::clipboard::Context,
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
    rich: uclip_core::workflow::Formats,
) -> Result<(), AppError> {
    if rich.html.is_some() || rich.rtf.is_some() {
        if let uclip_runtime::clipboard::Context::Wayland(w) = context {
            return w.write_rich(payload, format, marker, rich);
        }
        return publish(
            payload,
            format,
            marker,
            matches!(context, uclip_runtime::clipboard::Context::Foreground(_)),
            rich,
        );
    }
    if let uclip_runtime::clipboard::Context::X11 {
        max_property_bytes, ..
    } = context
    {
        let large = match &payload {
            ClipPayload::Text(text) => text.len() > *max_property_bytes,
            // PNG scanlines and compression headers can exceed the raw pixel size.
            ClipPayload::Image { rgba, .. } => rgba.len() >= max_property_bytes / 2,
            ClipPayload::Files(_) => false,
        };
        if large {
            return publish(payload, format, marker, false, Default::default());
        }
    }
    uclip_runtime::clipboard::write(context, payload, format, marker)
}

fn publish(
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
    require_focus: bool,
    rich: uclip_core::workflow::Formats,
) -> Result<(), AppError> {
    let mut data = uclip_runtime::clipboard_wayland::source_data(payload, format, marker)?;
    uclip_runtime::clipboard_wayland::add_formats(&mut data, rich);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let (tx, rx) = mpsc::sync_channel(1);
    glib::MainContext::default().invoke(move || {
        let entries: Vec<_> = data
            .keys()
            .map(|mime| gtk::TargetEntry::new(mime, gtk::TargetFlags::empty(), 0))
            .collect();
        let ok = std::time::Instant::now() < deadline
            && (!require_focus || focused())
            && gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_with_data(
                &entries,
                move |_, selection, _| {
                    let target = selection.target();
                    if let Some(bytes) = data.get(target.name().as_str()) {
                        selection.set(&target, 8, bytes);
                    }
                },
            );
        let _ = tx.send(ok);
    });
    if rx.recv_timeout(Duration::from_secs(2)).unwrap_or(false) {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::Restricted))
    }
}
