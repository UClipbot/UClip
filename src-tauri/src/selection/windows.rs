//! Bounded Windows UI Automation text selection reader.
//!
//! Reads selected text on demand via UIA `TextPattern` / `TextChildPattern`.
//! Never reads or writes the clipboard, never simulates Ctrl+C, avoids password
//! fields, never monitors in the background, and never logs selection text.

use super::{join_ranges, validate_utf16, MAX_SELECTION_BYTES};
use ::windows::{
    core::{Interface, BSTR},
    Win32::{
        Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        },
        UI::{
            Accessibility::{
                CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
                IUIAutomationTextChildPattern, IUIAutomationTextPattern, IUIAutomationTextPattern2,
                SupportedTextSelection_None, UIA_TextChildPatternId, UIA_TextPattern2Id,
                UIA_TextPatternId,
            },
            WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
        },
    },
};

const CONNECTION_TIMEOUT_MS: u32 = 300;
const TRANSACTION_TIMEOUT_MS: u32 = 500;
const MAX_ANCESTOR_DEPTH: usize = 8;
const MAX_RANGES: i32 = 64;

struct ComGuard {
    uninitialize: bool,
}

impl ComGuard {
    fn init() -> Option<Self> {
        // SAFETY: Initializes COM on the current worker thread; paired with CoUninitialize on Drop.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Some(Self { uninitialize: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Some(Self {
                uninitialize: false,
            })
        } else {
            None
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.uninitialize {
            // SAFETY: Paired with a successful CoInitializeEx on this thread after all COM objects drop.
            unsafe { CoUninitialize() };
        }
    }
}

enum PatternOutcome {
    Selected(String),
    Empty,
    Rejected,
}

pub(super) fn read() -> Option<String> {
    let _com = ComGuard::init()?;
    read_with_com()
}

fn foreground_is_self() -> bool {
    // SAFETY: Standard Win32 query for the current foreground HWND and owning PID.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        let thread = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        thread != 0 && pid == std::process::id()
    }
}

fn create_automation() -> Option<IUIAutomation> {
    // SAFETY: COM is initialized on this thread by `ComGuard`.
    unsafe {
        if let Ok(uia2) =
            CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
        {
            let _ = uia2.SetConnectionTimeout(CONNECTION_TIMEOUT_MS);
            let _ = uia2.SetTransactionTimeout(TRANSACTION_TIMEOUT_MS);
            if let Ok(uia) = uia2.cast::<IUIAutomation>() {
                return Some(uia);
            }
        }
        CoCreateInstance::<_, IUIAutomation>(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
    }
}

fn is_password(element: &IUIAutomationElement) -> bool {
    // Fail closed if the password state cannot be determined.
    // SAFETY: `element` is a live COM interface pointer owned by the caller.
    unsafe { element.CurrentIsPassword() }.map_or(true, |flag| flag.as_bool())
}

fn text_pattern(
    element: &IUIAutomationElement,
    expected_pid: i32,
) -> Result<Option<IUIAutomationTextPattern>, ()> {
    // SAFETY: `element` is a live COM interface pointer.
    unsafe {
        if let Ok(pattern) =
            element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
        {
            return Ok(Some(pattern));
        }
        if let Ok(pattern2) =
            element.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
        {
            if let Ok(pattern) = pattern2.cast::<IUIAutomationTextPattern>() {
                return Ok(Some(pattern));
            }
        }
        if let Ok(child) =
            element.GetCurrentPatternAs::<IUIAutomationTextChildPattern>(UIA_TextChildPatternId)
        {
            let container = child.TextContainer().map_err(|_| ())?;
            if container.CurrentProcessId().ok() != Some(expected_pid) || is_password(&container) {
                return Err(());
            }
            if let Ok(pattern) =
                container.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            {
                return Ok(Some(pattern));
            }
            if let Ok(pattern2) =
                container.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
            {
                if let Ok(pattern) = pattern2.cast::<IUIAutomationTextPattern>() {
                    return Ok(Some(pattern));
                }
            }
        }
    }
    Ok(None)
}

fn read_pattern_selection(pattern: &IUIAutomationTextPattern) -> PatternOutcome {
    // SAFETY: `pattern` is a live UIA COM interface pointer on a COM-initialized thread.
    unsafe {
        let Ok(supported) = pattern.SupportedTextSelection() else {
            return PatternOutcome::Empty;
        };
        if supported == SupportedTextSelection_None {
            return PatternOutcome::Empty;
        }
        let Ok(ranges) = pattern.GetSelection() else {
            return PatternOutcome::Empty;
        };
        let Ok(count) = ranges.Length() else {
            return PatternOutcome::Empty;
        };
        if count <= 0 {
            return PatternOutcome::Empty;
        }
        if count > MAX_RANGES {
            return PatternOutcome::Rejected;
        }

        let mut segments = Vec::with_capacity(count as usize);
        let mut used_bytes = 0usize;
        for index in 0..count {
            let Ok(range) = ranges.GetElement(index) else {
                return PatternOutcome::Rejected;
            };
            if let Ok(enclosing) = range.GetEnclosingElement() {
                if is_password(&enclosing) {
                    return PatternOutcome::Rejected;
                }
            }
            let remaining = MAX_SELECTION_BYTES.saturating_sub(used_bytes);
            // Every UTF-16 code unit encodes to >= 1 UTF-8 byte; requesting `remaining + 1`
            // detects oversized selections without allocating unbounded BSTR buffers.
            let max_chars = i32::try_from(remaining + 1).unwrap_or(MAX_SELECTION_BYTES as i32 + 1);
            let Ok(bstr): ::windows::core::Result<BSTR> = range.GetText(max_chars) else {
                return PatternOutcome::Rejected;
            };
            let wide: &[u16] = &bstr;
            if wide.is_empty() {
                continue;
            }
            if wide.len() > remaining {
                return PatternOutcome::Rejected;
            }
            let Some(text) = validate_utf16(wide) else {
                return PatternOutcome::Rejected;
            };
            let extra = text.len() + usize::from(!segments.is_empty());
            match used_bytes.checked_add(extra) {
                Some(total) if total <= MAX_SELECTION_BYTES => used_bytes = total,
                _ => return PatternOutcome::Rejected,
            }
            segments.push(text);
        }

        if segments.is_empty() {
            return PatternOutcome::Empty;
        }
        match join_ranges(segments) {
            Some(text) => PatternOutcome::Selected(text),
            None => PatternOutcome::Rejected,
        }
    }
}

fn read_with_com() -> Option<String> {
    if foreground_is_self() {
        return None;
    }
    let automation = create_automation()?;
    // SAFETY: `automation` is a live COM object on this COM-initialized thread.
    let focused = unsafe { automation.GetFocusedElement() }.ok()?;
    let pid = unsafe { focused.CurrentProcessId() }.ok()?;
    if pid <= 0 || pid as u32 == std::process::id() {
        return None;
    }
    if is_password(&focused) {
        return None;
    }

    let walker = unsafe { automation.ControlViewWalker() }.ok();
    let mut current = focused;
    for depth in 0..MAX_ANCESTOR_DEPTH {
        if depth > 0
            && (unsafe { current.CurrentProcessId() }.ok() != Some(pid) || is_password(&current))
        {
            return None;
        }
        match text_pattern(&current, pid) {
            Ok(Some(pattern)) => match read_pattern_selection(&pattern) {
                PatternOutcome::Selected(text) => return Some(text),
                PatternOutcome::Empty | PatternOutcome::Rejected => return None,
            },
            Ok(None) => {}
            Err(()) => return None,
        }
        let Some(ref walker) = walker else {
            break;
        };
        let Ok(parent) = (unsafe { walker.GetParentElement(&current) }) else {
            break;
        };
        current = parent;
    }
    None
}
