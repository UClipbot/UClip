//! Shared, bounded macOS Accessibility queries. No permission prompts.
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use std::{
    ffi::c_void,
    ptr::{self, NonNull},
};

const AX_ERROR_SUCCESS: i32 = 0;
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const MESSAGING_TIMEOUT_SECS: f32 = 0.5;
const MAX_ROLE_BYTES: usize = 128;

#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct CFRange {
    pub(crate) location: isize,
    pub(crate) length: isize,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> u8;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementCreateSystemWide() -> *mut c_void;
    fn AXUIElementCreateApplication(pid: i32) -> *mut c_void;
    fn AXUIElementCopyAttributeValue(
        element: *const c_void,
        attribute: *const c_void,
        value: *mut *mut c_void,
    ) -> i32;
    fn AXUIElementSetMessagingTimeout(element: *const c_void, timeout_in_seconds: f32) -> i32;
    fn AXUIElementGetPid(element: *const c_void, pid: *mut i32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: *mut c_void);
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external_representation: u8,
    ) -> *mut c_void;
    fn CFStringGetLength(the_string: *const c_void) -> isize;
    fn CFStringGetBytes(
        the_string: *const c_void,
        range: CFRange,
        encoding: u32,
        loss_byte: u8,
        is_external_representation: u8,
        buffer: *mut u8,
        max_buf_len: isize,
        used_buf_len: *mut isize,
    ) -> isize;
}

pub(crate) struct CfRef(NonNull<c_void>);

impl CfRef {
    /// SAFETY: `ptr` must be null or a valid +1 owned CoreFoundation object reference.
    unsafe fn from_raw(ptr: *mut c_void) -> Option<Self> {
        NonNull::new(ptr).map(Self)
    }

    pub(crate) fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr()
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        // SAFETY: `self.0` holds a +1 CoreFoundation ownership reference.
        unsafe { CFRelease(self.0.as_ptr()) };
    }
}

pub(crate) fn cf_string(value: &str) -> Option<CfRef> {
    // SAFETY: `value` bytes are valid UTF-8 for the duration of the call; returns owned CFStringRef.
    unsafe {
        let ptr = CFStringCreateWithBytes(
            ptr::null(),
            value.as_ptr(),
            value.len() as isize,
            CF_STRING_ENCODING_UTF8,
            0,
        );
        CfRef::from_raw(ptr)
    }
}

pub(crate) fn cf_string_bytes(value: &CfRef, max_bytes: usize) -> Option<Vec<u8>> {
    // SAFETY: `value` is a live CFTypeRef; verify CFString type ID before CFString calls.
    unsafe {
        if CFGetTypeID(value.as_ptr()) != CFStringGetTypeID() {
            return None;
        }
        let len = CFStringGetLength(value.as_ptr());
        if len <= 0 || (len as usize) > max_bytes {
            return None;
        }
        let range = CFRange {
            location: 0,
            length: len,
        };
        let mut used: isize = 0;
        let converted = CFStringGetBytes(
            value.as_ptr(),
            range,
            CF_STRING_ENCODING_UTF8,
            0,
            0,
            ptr::null_mut(),
            0,
            &mut used,
        );
        // `loss_byte == 0` causes `converted < len` on unpaired UTF-16 surrogates.
        if converted != len || used <= 0 || (used as usize) > max_bytes {
            return None;
        }
        let mut bytes = vec![0u8; used as usize];
        let mut written: isize = 0;
        let converted2 = CFStringGetBytes(
            value.as_ptr(),
            range,
            CF_STRING_ENCODING_UTF8,
            0,
            0,
            bytes.as_mut_ptr(),
            used,
            &mut written,
        );
        if converted2 != len || written != used {
            return None;
        }
        Some(bytes)
    }
}

pub(crate) fn is_ax_element(value: &CfRef) -> bool {
    // SAFETY: `value` is a live CFTypeRef.
    unsafe { CFGetTypeID(value.as_ptr()) == AXUIElementGetTypeID() }
}

pub(crate) fn set_timeout(element: &CfRef) {
    // SAFETY: Caller verified `element` is an AXUIElementRef.
    unsafe {
        let _ = AXUIElementSetMessagingTimeout(element.as_ptr(), MESSAGING_TIMEOUT_SECS);
    }
}

pub(crate) fn element_pid(element: &CfRef) -> Option<i32> {
    let mut pid: i32 = 0;
    // SAFETY: Caller verified `element` is an AXUIElementRef.
    let err = unsafe { AXUIElementGetPid(element.as_ptr(), &mut pid) };
    (err == AX_ERROR_SUCCESS && pid > 0).then_some(pid)
}

pub(crate) fn copy_attribute(element: &CfRef, attribute: &str) -> Result<CfRef, i32> {
    let attr = cf_string(attribute).ok_or(-1)?;
    let mut out: *mut c_void = ptr::null_mut();
    // SAFETY: Both `element` and `attr` are valid CF objects; on success `out` is +1 owned.
    let err = unsafe { AXUIElementCopyAttributeValue(element.as_ptr(), attr.as_ptr(), &mut out) };
    if err != AX_ERROR_SUCCESS {
        return Err(err);
    }
    unsafe { CfRef::from_raw(out) }.ok_or(-1)
}

fn is_secure_name(value: &str) -> bool {
    value == "AXSecureTextField"
}

pub(crate) fn is_secure_field(element: &CfRef) -> bool {
    for attr in ["AXSubrole", "AXRole"] {
        if let Ok(value) = copy_attribute(element, attr) {
            if let Some(bytes) = cf_string_bytes(&value, MAX_ROLE_BYTES) {
                if let Ok(name) = std::str::from_utf8(&bytes) {
                    if is_secure_name(name) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub(crate) fn frontmost_external_pid() -> Option<i32> {
    let pid = autoreleasepool(|_| {
        NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .map(|app| app.processIdentifier())
    })?;
    (pid > 0 && pid != std::process::id() as i32).then_some(pid)
}

pub(crate) fn focused_element(front_pid: i32) -> Option<CfRef> {
    // SAFETY: Creates a +1 owned system-wide AXUIElementRef.
    if let Some(system) = unsafe { CfRef::from_raw(AXUIElementCreateSystemWide()) } {
        set_timeout(&system);
        if let Ok(focused) = copy_attribute(&system, "AXFocusedUIElement") {
            if is_ax_element(&focused) {
                return Some(focused);
            }
        }
    }
    // SAFETY: Creates a +1 owned application AXUIElementRef for the frontmost external PID.
    let app = unsafe { CfRef::from_raw(AXUIElementCreateApplication(front_pid)) }?;
    set_timeout(&app);
    let focused = copy_attribute(&app, "AXFocusedUIElement").ok()?;
    is_ax_element(&focused).then_some(focused)
}

pub(crate) fn trusted() -> bool {
    // SAFETY: Non-prompting Accessibility trust check.
    unsafe { AXIsProcessTrusted() != 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_secure_text_field_subrole() {
        assert!(is_secure_name("AXSecureTextField"));
        assert!(!is_secure_name("AXTextField"));
        assert!(!is_secure_name("AXTextArea"));
    }
}
