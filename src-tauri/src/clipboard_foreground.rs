//! Explicit, focused-window clipboard operations without data control.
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

pub fn read() -> Result<Option<ClipPayload>, AppError> {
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
    if targets()? != formats {
        return Err(AppError::new(ErrorCode::Busy));
    }
    Ok(payload)
}

// Without data control, GTK can still publish the user's explicit copy while
// UClip owns keyboard focus. It cannot monitor selections from other windows.
pub fn write(payload: ClipPayload, format: &str, marker: &[u8]) -> Result<(), AppError> {
    let data = uclip_runtime::clipboard_wayland::source_data(payload, format, marker)?;
    let (tx, rx) = mpsc::sync_channel(1);
    glib::MainContext::default().invoke(move || {
        let entries: Vec<_> = data
            .keys()
            .map(|mime| gtk::TargetEntry::new(mime, gtk::TargetFlags::empty(), 0))
            .collect();
        let ok = focused()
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
