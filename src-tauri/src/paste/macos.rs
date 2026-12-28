use crate::ax::{
    cf_string, cf_string_bytes, copy_attribute, element_pid, focused_element, is_ax_element,
    is_secure_field, set_timeout, trusted, CFRange, CfRef,
};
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
use std::ffi::c_void;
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

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementIsAttributeSettable(
        element: *const c_void,
        attribute: *const c_void,
        settable: *mut u8,
    ) -> i32;
    fn AXUIElementSetAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *const c_void,
    ) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: *const c_void, kind: i32, out: *mut c_void) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFGetTypeID(object: *const c_void) -> usize;
    fn CFEqual(a: *const c_void, b: *const c_void) -> u8;
    static kCFBooleanTrue: *const c_void;
}

pub(crate) fn marker_current(marker: &[u8]) -> bool {
    autoreleasepool(|_| {
        NSPasteboard::generalPasteboard()
            .dataForType(&NSString::from_str(MARKER))
            .is_some_and(|data| data.len() == marker.len() && data.to_vec() == marker)
    })
}

// Retain the exact AX objects, not just the application. Do not read AXValue
// or AXSelectedText from an editor, even to verify the inserted text.
pub(super) struct Editor {
    element: CfRef,
    window: CfRef,
    pid: i32,
    caret: isize,
}

// SAFETY: Both owned references are AXUIElement objects (not AppKit views).
// Access is serialized by the editor mutex after capture.
unsafe impl Send for Editor {}

impl Editor {
    pub(super) fn capture(focus: Focus) -> Option<Self> {
        if !trusted() {
            return None;
        }
        let element = focused_element(focus.0)?;
        set_timeout(&element);
        let window = copy_attribute(&element, "AXWindow").ok()?;
        if !is_ax_element(&window) || element_pid(&window)? != focus.0 {
            return None;
        }
        let mut editor = Self {
            element,
            window,
            pid: focus.0,
            caret: 0,
        };
        editor.caret = editor.position()?;
        (foreground()?.processIdentifier() == focus.0).then_some(editor)
    }

    fn position(&self) -> Option<isize> {
        let element = &self.element;
        if element_pid(element)? != self.pid || is_secure_field(element) {
            return None;
        }
        let role = copy_attribute(element, "AXRole").ok()?;
        if !matches!(
            cf_string_bytes(&role, 128)?.as_slice(),
            b"AXTextField" | b"AXTextArea" | b"AXComboBox"
        ) {
            return None;
        }
        let window = copy_attribute(element, "AXWindow").ok()?;
        let enabled = copy_attribute(element, "AXEnabled").ok()?;
        let attr = cf_string("AXSelectedText")?;
        let selection = copy_attribute(element, "AXSelectedTextRange").ok()?;
        let mut settable = 0;
        let mut range = CFRange {
            location: -1,
            length: -1,
        };
        const AX_CF_RANGE: i32 = 4;
        // SAFETY: All references are owned and live. Check the AXValue type
        // before decoding the documented kAXValueCFRangeType into a CFRange.
        unsafe {
            if CFEqual(self.window.as_ptr(), window.as_ptr()) == 0
                || CFEqual(enabled.as_ptr(), kCFBooleanTrue) == 0
                || AXUIElementIsAttributeSettable(element.as_ptr(), attr.as_ptr(), &mut settable)
                    != 0
                || settable == 0
                || CFGetTypeID(selection.as_ptr()) != AXValueGetTypeID()
                || AXValueGetValue(
                    selection.as_ptr(),
                    AX_CF_RANGE,
                    (&mut range as *mut CFRange).cast(),
                ) == 0
            {
                return None;
            }
        }
        (range.location >= 0 && range.length == 0).then_some(range.location)
    }

    pub(super) fn insert(&mut self, text: &str, valid: impl Fn() -> bool) -> Result<(), AppError> {
        let next = isize::try_from(text.encode_utf16().count())
            .ok()
            .and_then(|n| self.caret.checked_add(n))
            .ok_or_else(lost)?;
        let value = cf_string(text).ok_or_else(lost)?;
        let key = cf_string("AXSelectedText").ok_or_else(lost)?;
        if self.position() != Some(self.caret) || !valid() {
            return Err(lost());
        }
        // SAFETY: The element, key and value are retained across the single
        // bounded AX request. A timeout may still mean the edit was applied.
        let result = unsafe {
            AXUIElementSetAttributeValue(self.element.as_ptr(), key.as_ptr(), value.as_ptr())
        };
        if result != 0 || self.position() != Some(next) {
            return Err(AppError::new(ErrorCode::PasteUnconfirmed));
        }
        self.caret = next;
        Ok(())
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
