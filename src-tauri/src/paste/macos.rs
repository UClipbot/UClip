use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSPasteboard,
    NSRunningApplication, NSWorkspace,
};
use objc2_core_graphics::{
    CGEvent, CGEventFlags, CGEventSource, CGEventSourceStateID, CGPreflightPostEventAccess,
    CGRequestPostEventAccess,
};
use objc2_foundation::NSString;
use std::time::{Duration, Instant};
use uclip_core::{AppError, ErrorCode};
use uclip_runtime::clipboard::MARKER;

type App = Retained<NSRunningApplication>;

fn lost() -> AppError {
    AppError::new(ErrorCode::TargetLost)
}

fn foreground() -> Option<App> {
    autoreleasepool(|_| NSWorkspace::sharedWorkspace().frontmostApplication())
}

pub(super) fn available() -> bool {
    CGPreflightPostEventAccess()
}

pub(super) fn modifiers_released() -> bool {
    !CGEventSource::flags_state(CGEventSourceStateID::CombinedSessionState).intersects(
        CGEventFlags::MaskCommand
            | CGEventFlags::MaskControl
            | CGEventFlags::MaskAlternate
            | CGEventFlags::MaskShift,
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Focus(i32);

#[derive(Default)]
pub(super) struct Desktop {
    external: Option<App>,
    entered: Option<Instant>,
}

#[derive(PartialEq, Eq)]
pub(super) struct Prepared {
    app: App,
    entered: Instant,
}

impl Desktop {
    pub(super) fn observe(&mut self) {
        let Some(app) = foreground() else { return };
        if app.processIdentifier() == std::process::id() as i32 {
            self.entered.get_or_insert_with(Instant::now);
        } else {
            self.entered = None;
            self.external = (app.activationPolicy() == NSApplicationActivationPolicy::Regular
                && app.processIdentifier() > 0)
                .then_some(app);
        }
    }

    pub(super) fn invocation_focus(&mut self) -> Option<Focus> {
        self.observe();
        // Capture the app before the panel takes focus. Only an explicit paste may
        // request Accessibility access, and denial still leaves a manual copy.
        if self.entered.is_some() {
            return None;
        }
        Some(Focus(self.external.as_ref()?.processIdentifier()))
    }

    pub(super) fn prepare(&mut self) -> Result<Prepared, AppError> {
        self.observe();
        let entered = self.entered.ok_or_else(lost)?;
        let app = self.external.as_ref().ok_or_else(lost)?;
        if entered.elapsed() > Duration::from_secs(300) || app.isTerminated() {
            return Err(lost());
        }
        Ok(Prepared {
            app: app.clone(),
            entered,
        })
    }
}

// A switch to an unrelated application cancels the request immediately.
fn activation_ready<T: Eq>(
    front: &T,
    original: &T,
    target: &T,
    expired: bool,
) -> Result<bool, AppError> {
    if front == target {
        Ok(true)
    } else if front == original && !expired {
        Ok(false)
    } else {
        Err(lost())
    }
}

impl Prepared {
    pub(super) fn matches(&self, focus: Focus) -> bool {
        self.app.processIdentifier() == focus.0
    }

    pub(super) fn activate(&self) -> Result<(), AppError> {
        if self.app.isTerminated()
            || foreground().as_ref() != Some(&NSRunningApplication::currentApplication())
            || !self
                .app
                .activateWithOptions(NSApplicationActivationOptions::empty())
        {
            return Err(lost());
        }
        Ok(())
    }

    pub(super) fn paste(self, marker: &[u8]) -> Result<(), AppError> {
        autoreleasepool(|_| {
            // Only ask for Accessibility on an explicit paste, never during status polling.
            if !available() && !CGRequestPostEventAccess() {
                return Err(AppError::new(ErrorCode::Restricted));
            }
            let board = NSPasteboard::generalPasteboard();
            let change = board.changeCount();
            let unchanged = || {
                board.changeCount() == change
                    && board
                        .dataForType(&NSString::from_str(MARKER))
                        .is_some_and(|data| data.len() == marker.len() && data.to_vec() == marker)
            };
            let original = NSRunningApplication::currentApplication();
            if !unchanged() || !modifiers_released() {
                return Err(lost());
            }
            // kVK_ANSI_V. Prepare both events before changing focus.
            let down = CGEvent::new_keyboard_event(None, 0x09, true).ok_or_else(lost)?;
            let up = CGEvent::new_keyboard_event(None, 0x09, false).ok_or_else(lost)?;
            CGEvent::set_flags(Some(&down), CGEventFlags::MaskCommand);
            CGEvent::set_flags(Some(&up), CGEventFlags::MaskCommand);
            self.activate()?;
            let deadline = Instant::now() + Duration::from_millis(750);
            loop {
                let front = foreground().ok_or_else(lost)?;
                if activation_ready(&front, &original, &self.app, Instant::now() >= deadline)? {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            if !unchanged()
                || !modifiers_released()
                || self.app.isTerminated()
                || foreground().as_ref() != Some(&self.app)
            {
                return Err(lost());
            }
            // Address the selected process even if the user switches apps during dispatch.
            let pid = self.app.processIdentifier();
            CGEvent::post_to_pid(pid, Some(&down));
            CGEvent::post_to_pid(pid, Some(&up));
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activation_waits_only_while_uclip_is_frontmost() {
        let (uclip, target, other) = (1, 2, 3);
        assert!(!activation_ready(&uclip, &uclip, &target, false).unwrap());
        assert!(activation_ready(&target, &uclip, &target, false).unwrap());
        for (front, expired) in [(other, false), (uclip, true)] {
            assert_eq!(
                activation_ready(&front, &uclip, &target, expired)
                    .unwrap_err()
                    .code,
                ErrorCode::TargetLost
            );
        }
    }
}
