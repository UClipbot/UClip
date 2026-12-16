use uclip_core::{AppError, ErrorCode};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn error() -> AppError {
    AppError::new(ErrorCode::Clipboard)
}

#[cfg(target_os = "linux")]
use uclip_runtime::clipboard::Context;

#[cfg(target_os = "linux")]
pub enum Watch<'a> {
    X11 {
        conn: Box<x11rb::rust_connection::RustConnection>,
        epoch: u64,
    },
    Wayland(&'a uclip_runtime::clipboard_wayland::Wayland),
    Foreground,
}
#[cfg(target_os = "linux")]
impl<'a> Watch<'a> {
    pub fn start(context: &'a Context) -> Result<Self, AppError> {
        match context {
            Context::Wayland(w) => return Ok(Self::Wayland(w)),
            Context::Foreground(_) => return Ok(Self::Foreground),
            Context::X11 { .. } => {}
        }
        use x11rb::{
            connection::Connection,
            protocol::{xfixes, xproto::ConnectionExt},
        };
        let (conn, screen) =
            x11rb::rust_connection::RustConnection::connect(None).map_err(|_| error())?;
        xfixes::query_version(&conn, 5, 0)
            .map_err(|_| error())?
            .reply()
            .map_err(|_| error())?;
        let clipboard = conn
            .intern_atom(false, b"CLIPBOARD")
            .map_err(|_| error())?
            .reply()
            .map_err(|_| error())?
            .atom;
        xfixes::select_selection_input(
            &conn,
            conn.setup().roots[screen].root,
            clipboard,
            xfixes::SelectionEventMask::SET_SELECTION_OWNER
                | xfixes::SelectionEventMask::SELECTION_CLIENT_CLOSE
                | xfixes::SelectionEventMask::SELECTION_WINDOW_DESTROY,
        )
        .map_err(|_| error())?
        .check()
        .map_err(|_| error())?;
        Ok(Self::X11 {
            conn: Box::new(conn),
            epoch: 0,
        })
    }
    pub fn generation(&mut self) -> Result<u64, AppError> {
        use x11rb::{
            connection::Connection,
            protocol::{xproto::ConnectionExt, Event},
        };
        let (conn, epoch) = match self {
            Self::Wayland(w) => return w.generation(),
            Self::Foreground => return Err(AppError::new(ErrorCode::Restricted)),
            Self::X11 { conn, epoch } => (conn, epoch),
        };
        // Round-trip before draining: resume excludes every notification preceding acknowledgement.
        conn.get_input_focus()
            .map_err(|_| error())?
            .reply()
            .map_err(|_| error())?;
        while let Some(event) = conn.poll_for_event().map_err(|_| error())? {
            if matches!(event, Event::XfixesSelectionNotify(_)) {
                *epoch = epoch.wrapping_add(1);
            }
        }
        Ok(*epoch)
    }
    pub fn stop(&mut self) -> Result<(), AppError> {
        Ok(())
    }
}

// Poll native sequence metadata on the clipboard actor, so pause/resume observes
// a synchronous boundary instead of a delayed watcher callback from before resume.
#[cfg(target_os = "windows")]
const ZERO_SEQUENCE_PROBE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(target_os = "windows")]
#[derive(Default)]
struct ZeroSequenceProbe {
    last: Option<(std::time::Instant, bool)>,
}

#[cfg(target_os = "windows")]
impl ZeroSequenceProbe {
    fn resolve(
        &mut self,
        sequence: u32,
        now: std::time::Instant,
        probe: impl FnOnce() -> Result<u32, AppError>,
    ) -> Result<u64, AppError> {
        if sequence != 0 {
            self.last = None;
            return Ok(u64::from(sequence));
        }
        if let Some((at, available)) = self.last {
            if now.saturating_duration_since(at) < ZERO_SEQUENCE_PROBE_INTERVAL {
                return if available { Ok(0) } else { Err(error()) };
            }
        }
        match probe() {
            Ok(0) => {
                self.last = Some((now, true));
                Ok(0)
            }
            Ok(sequence) => {
                self.last = None;
                Ok(u64::from(sequence))
            }
            Err(err) => {
                self.last = Some((now, false));
                Err(err)
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub struct Watch {
    zero_probe: ZeroSequenceProbe,
}
#[cfg(target_os = "windows")]
impl Watch {
    pub fn start() -> Result<Self, AppError> {
        // Clipboard access can recover after startup. Keep the worker running so it can retry.
        Ok(Self {
            zero_probe: ZeroSequenceProbe::default(),
        })
    }
    pub fn generation(&mut self) -> Result<u64, AppError> {
        use windows::Win32::System::DataExchange::{
            CloseClipboard, GetClipboardSequenceNumber, OpenClipboard,
        };

        // SAFETY: GetClipboardSequenceNumber has no pointer arguments and runs on this worker.
        let sequence = unsafe { GetClipboardSequenceNumber() };
        self.zero_probe
            .resolve(sequence, std::time::Instant::now(), || unsafe {
                // Zero can be the initial sequence or indicate unavailable clipboard access.
                // SAFETY: Runs on the clipboard worker; a successful open is paired with close
                // on this thread, and a null owner associates it with the current task.
                OpenClipboard(None).map_err(|_| error())?;
                let sequence = GetClipboardSequenceNumber();
                CloseClipboard().map_err(|_| error())?;
                Ok(sequence)
            })
    }
    pub fn stop(&mut self) -> Result<(), AppError> {
        Ok(())
    }
}
#[cfg(target_os = "macos")]
pub struct Watch;
#[cfg(target_os = "macos")]
impl Watch {
    pub fn start() -> Result<Self, AppError> {
        let mut watch = Self;
        watch.generation()?;
        Ok(watch)
    }
    pub fn generation(&mut self) -> Result<u64, AppError> {
        objc2::rc::autoreleasepool(|_| {
            u64::try_from(objc2_app_kit::NSPasteboard::generalPasteboard().changeCount())
                .map_err(|_| error())
        })
    }
    pub fn stop(&mut self) -> Result<(), AppError> {
        Ok(())
    }
}
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub struct Watch;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
impl Watch {
    pub fn start() -> Result<Self, AppError> {
        Err(AppError::new(ErrorCode::Restricted))
    }
    pub fn generation(&mut self) -> Result<u64, AppError> {
        Err(AppError::new(ErrorCode::Restricted))
    }
    pub fn stop(&mut self) -> Result<(), AppError> {
        Ok(())
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn non_zero_sequence_bypasses_probe_and_clears_cached_zero_state() {
        let mut probe = ZeroSequenceProbe::default();
        let start = Instant::now();
        let mut calls = 0;

        assert_eq!(
            probe
                .resolve(0, start, || {
                    calls += 1;
                    Ok(0)
                })
                .unwrap(),
            0
        );
        assert_eq!(calls, 1);

        assert_eq!(
            probe
                .resolve(7, start + Duration::from_millis(10), || {
                    calls += 1;
                    Ok(0)
                })
                .unwrap(),
            7
        );
        assert_eq!(calls, 1);

        // Returning to zero probes again immediately because non-zero cleared the cache.
        assert_eq!(
            probe
                .resolve(0, start + Duration::from_millis(20), || {
                    calls += 1;
                    Ok(0)
                })
                .unwrap(),
            0
        );
        assert_eq!(calls, 2);
    }

    #[test]
    fn zero_sequence_caches_ok_and_error_within_interval() {
        let mut probe = ZeroSequenceProbe::default();
        let start = Instant::now();
        let mut calls = 0;

        assert_eq!(
            probe
                .resolve(0, start, || {
                    calls += 1;
                    Ok(0)
                })
                .unwrap(),
            0
        );
        assert_eq!(
            probe
                .resolve(
                    0,
                    start + ZERO_SEQUENCE_PROBE_INTERVAL - Duration::from_millis(1),
                    || {
                        calls += 1;
                        Err(error())
                    }
                )
                .unwrap(),
            0
        );
        assert_eq!(calls, 1);

        // After the interval elapses, probe runs again and transitions to Err.
        let after_ok = start + ZERO_SEQUENCE_PROBE_INTERVAL;
        let err = probe
            .resolve(0, after_ok, || {
                calls += 1;
                Err(error())
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Clipboard);
        assert_eq!(calls, 2);

        let err = probe
            .resolve(0, after_ok + Duration::from_millis(100), || {
                calls += 1;
                Ok(0)
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Clipboard);
        assert_eq!(calls, 2);

        // After the interval elapses again, probe runs and recovers to Ok(0).
        let after_err = after_ok + ZERO_SEQUENCE_PROBE_INTERVAL;
        assert_eq!(
            probe
                .resolve(0, after_err, || {
                    calls += 1;
                    Ok(0)
                })
                .unwrap(),
            0
        );
        assert_eq!(calls, 3);
    }

    #[test]
    fn probe_observing_non_zero_or_later_non_zero_recovers_immediately() {
        let mut probe = ZeroSequenceProbe::default();
        let start = Instant::now();
        let mut calls = 0;

        assert_eq!(
            probe
                .resolve(0, start, || {
                    calls += 1;
                    Ok(42)
                })
                .unwrap(),
            42
        );
        assert_eq!(calls, 1);

        // Because probe saw 42, zero cache was cleared.
        let err = probe
            .resolve(0, start + Duration::from_millis(10), || {
                calls += 1;
                Err(error())
            })
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Clipboard);
        assert_eq!(calls, 2);

        // Non-zero sequence recovers immediately even inside a cached failure interval.
        assert_eq!(
            probe
                .resolve(99, start + Duration::from_millis(20), || {
                    calls += 1;
                    Err(error())
                })
                .unwrap(),
            99
        );
        assert_eq!(calls, 2);
    }
}
