//! Bounded macOS Accessibility (`AXSelectedText`) selection reader.
//!
//! Reads `AXSelectedText` on demand when Accessibility access is already granted.
//! Never reads or writes `NSPasteboard`, never simulates Cmd+C, avoids
//! `AXSecureTextField`, never monitors in the background, and never logs text.

use super::{validate_utf8, MAX_SELECTION_BYTES};
use crate::ax::{
    cf_string_bytes, copy_attribute, element_pid, focused_element, frontmost_external_pid,
    is_ax_element, is_secure_field, set_timeout, trusted,
};

const MAX_ANCESTOR_DEPTH: usize = 6;

pub(super) fn read() -> Option<String> {
    if !trusted() {
        return None;
    }
    let front_pid = frontmost_external_pid()?;
    let focused = focused_element(front_pid)?;
    let self_pid = std::process::id() as i32;
    let target_pid = element_pid(&focused)?;
    if target_pid == self_pid {
        return None;
    }
    set_timeout(&focused);

    let mut current = focused;
    for depth in 0..MAX_ANCESTOR_DEPTH {
        if depth > 0 {
            if element_pid(&current) != Some(target_pid) {
                return None;
            }
            set_timeout(&current);
        }
        if is_secure_field(&current) {
            return None;
        }
        if let Ok(selected) = copy_attribute(&current, "AXSelectedText") {
            let bytes = cf_string_bytes(&selected, MAX_SELECTION_BYTES)?;
            return validate_utf8(bytes);
        }
        let Ok(parent) = copy_attribute(&current, "AXParent") else {
            break;
        };
        if !is_ax_element(&parent) {
            break;
        }
        current = parent;
    }
    None
}
