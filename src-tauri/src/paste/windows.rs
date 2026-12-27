use ::windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::SystemInformation::GetTickCount,
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
            KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL,
            VK_INSERT, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
        },
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, PostMessageW, SetForegroundWindow,
            ShowWindow, GA_ROOT, GUITHREADINFO, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
            GUI_SYSTEMMENUMODE, SW_HIDE, WM_PASTE,
        },
    },
};
use std::{
    mem::size_of,
    thread,
    time::{Duration, Instant},
};
use uclip_core::{AppError, ErrorCode};
use uclip_runtime::clipboard::{process_executable_name, ClipboardWrite};

const CONTROL_V: (VIRTUAL_KEY, VIRTUAL_KEY) = (VK_CONTROL, VK_V);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Window {
    handle: isize,
    thread: u32,
    pid: u32,
}

impl Window {
    fn from_handle(handle: HWND) -> Option<Self> {
        let mut pid = 0;
        let thread = unsafe { GetWindowThreadProcessId(handle, Some(&mut pid)) };
        (thread != 0 && pid != 0).then_some(Self {
            handle: handle.0 as isize,
            thread,
            pid,
        })
    }

    fn hwnd(self) -> HWND {
        HWND(self.handle as _)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Focus {
    window: Window,
    control: Window,
}

impl Focus {
    fn read(window: Window) -> Option<Self> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        unsafe { GetGUIThreadInfo(window.thread, &mut info) }.ok()?;
        let menu_modes = GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
        if info.hwndActive != window.hwnd()
            || (info.flags & menu_modes).0 != 0
            || unsafe { GetAncestor(info.hwndFocus, GA_ROOT) } != window.hwnd()
        {
            return None;
        }
        let control = Window::from_handle(info.hwndFocus)?;
        Some(Self { window, control })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Target {
    focus: Focus,
    since: Instant,
}

#[derive(PartialEq, Eq)]
pub(super) struct Prepared {
    target: Target,
    original: Window,
}

impl Prepared {
    pub(super) fn activate(&self) -> bool {
        foreground() == Some(self.original)
            && unsafe { SetForegroundWindow(self.target.focus.window.hwnd()).as_bool() }
    }
}

#[derive(Default)]
pub(super) struct Desktop {
    last_external: Option<Focus>,
    target: Option<Target>,
}

impl Desktop {
    pub(super) fn invocation_focus(&mut self) -> Option<Focus> {
        let window = foreground().filter(|window| window.pid != std::process::id())?;
        self.observe();
        Focus::read(window)
    }

    pub fn observe(&mut self) {
        let Some(window) = foreground() else {
            return;
        };
        if window.pid == std::process::id() {
            if let Some(focus) = self.last_external.take() {
                self.target = Some(Target {
                    focus,
                    since: Instant::now(),
                });
            }
        } else {
            self.target = None;
            self.last_external = Focus::read(window);
        }
    }

    pub fn prepare(&mut self) -> Result<Prepared, AppError> {
        self.observe();
        let original = foreground()
            .filter(|window| window.pid == std::process::id())
            .ok_or_else(target_lost)?;
        let target = self.target.ok_or_else(target_lost)?;
        if target.since.elapsed() > Duration::from_secs(300)
            || Window::from_handle(target.focus.window.hwnd()) != Some(target.focus.window)
            || Window::from_handle(target.focus.control.hwnd()) != Some(target.focus.control)
            || !unsafe { IsWindowVisible(target.focus.window.hwnd()).as_bool() }
            || unsafe { IsIconic(target.focus.window.hwnd()).as_bool() }
        {
            return Err(target_lost());
        }
        Ok(Prepared { target, original })
    }

    pub fn paste(
        &mut self,
        prepared: Prepared,
        publication: ClipboardWrite,
        app: Option<&tauri::AppHandle>,
        is_text: bool,
    ) -> Result<(), AppError> {
        let Prepared { target, original } = prepared;
        if self.target != Some(target)
            || foreground() != Some(original)
            || !publication.is_current()
        {
            return Err(target_lost());
        }
        let window = target.focus.window;
        let deadline = Instant::now() + Duration::from_millis(400);
        let app = app.ok_or_else(target_lost)?;
        use tauri::Manager;
        let can_hide = app.state::<crate::desktop::DesktopState>().recoverable();
        let (activated, completion) = std::sync::mpsc::sync_channel(1);
        app.run_on_main_thread(move || {
            let valid = Instant::now() < deadline
                && foreground() == Some(original)
                && publication.is_current();
            if valid {
                // If Windows declines explicit activation, hiding the foreground window
                // lets it restore the previous one. Dispatch still checks exact focus.
                if !unsafe { SetForegroundWindow(window.hwnd()).as_bool() }
                    && can_hide
                    && foreground() == Some(original)
                {
                    let _ = unsafe { ShowWindow(original.hwnd(), SW_HIDE) };
                }
            }
            let _ = activated.send(valid);
        })
        .map_err(|_| target_lost())?;
        if !completion
            .recv_timeout(Duration::from_millis(400))
            .unwrap_or(false)
        {
            return Err(target_lost());
        }
        let deadline = Instant::now() + Duration::from_millis(400);
        loop {
            let current = foreground();
            if current == Some(window) && Focus::read(window) == Some(target.focus) {
                break;
            }
            if Instant::now() >= deadline {
                return Err(target_lost());
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !publication.is_current()
            || foreground() != Some(window)
            || Focus::read(window) != Some(target.focus)
        {
            return Err(target_lost());
        }
        dispatch(target.focus, publication, is_text)?;
        self.target = None;
        self.last_external = None;
        Ok(())
    }
}

impl Prepared {
    pub(super) fn matches(&self, focus: Focus) -> bool {
        self.target.focus == focus
    }
}

pub(super) fn modifiers_released() -> bool {
    [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        .all(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } >= 0)
}

fn window_class(window: Window) -> String {
    let mut class = [0u16; 256];
    let length = unsafe { GetClassNameW(window.hwnd(), &mut class) };
    String::from_utf16_lossy(&class[..length as usize]).to_ascii_lowercase()
}

fn terminal_shortcut(
    class: &str,
    is_text: bool,
    executable_name: impl FnOnce() -> Option<String>,
) -> Option<(VIRTUAL_KEY, VIRTUAL_KEY)> {
    match class {
        "cascadia_hosting_window_class" | "consolewindowclass" => Some(CONTROL_V),
        "putty" | "putty.ansi" if is_text => Some((VK_SHIFT, VK_INSERT)),
        class
            if is_text
                && class.starts_with("chrome_widgetwin_")
                && executable_name().is_some_and(|name| name.eq_ignore_ascii_case("tabby")) =>
        {
            Some((VK_SHIFT, VK_INSERT))
        }
        _ => None,
    }
}

fn dispatch(focus: Focus, publication: ClipboardWrite, is_text: bool) -> Result<(), AppError> {
    let control = focus.control;
    let class = window_class(control);
    // Standard Edit and RichEdit controls accept a paste message addressed to the exact control.
    if class == "edit" || class.starts_with("richedit") || class.starts_with("windowsforms10.edit.")
    {
        if !publication.is_current()
            || foreground() != Some(focus.window)
            || Focus::read(focus.window) != Some(focus)
        {
            return Err(target_lost());
        }
        return unsafe { PostMessageW(Some(control.hwnd()), WM_PASTE, WPARAM(0), LPARAM(0)) }
            .map_err(|_| target_lost());
    }
    let class = if focus.window == control {
        class
    } else {
        window_class(focus.window)
    };
    let (modifier, paste_key) = terminal_shortcut(&class, is_text, || {
        process_executable_name(focus.window.pid)
    })
    .unwrap_or(CONTROL_V);
    // Tabby drops consecutive events with identical timestamps. Keep the keyboard input in one batch.
    let start_time =
        (paste_key == VK_INSERT).then(|| unsafe { GetTickCount() }.saturating_sub(6).max(1));
    let time = |offset| start_time.map_or(0, |start| start + offset);
    let keys = [
        key(modifier, false, time(0)),
        key(paste_key, false, time(2)),
        key(paste_key, true, time(4)),
        key(modifier, true, time(6)),
    ];
    if [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, paste_key]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0)
        || !publication.is_current()
        || foreground() != Some(focus.window)
        || Focus::read(focus.window) != Some(focus)
    {
        return Err(target_lost());
    }
    // Send one ordered batch. Never retry a possibly delivered paste.
    let sent = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    if sent != keys.len() as u32 {
        if sent != 0 {
            let release = if sent == 2 { &keys[2..] } else { &keys[3..] };
            let _ = unsafe { SendInput(release, size_of::<INPUT>() as i32) };
        }
        return Err(target_lost());
    }
    Ok(())
}

fn foreground() -> Option<Window> {
    Window::from_handle(unsafe { GetForegroundWindow() })
}

fn key(code: VIRTUAL_KEY, up: bool, time: u32) -> INPUT {
    let mut flags = if up {
        KEYEVENTF_KEYUP
    } else {
        KEYBD_EVENT_FLAGS(0)
    };
    if code == VK_INSERT {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: code,
                dwFlags: flags,
                time,
                ..Default::default()
            },
        },
    }
}

fn target_lost() -> AppError {
    AppError::new(ErrorCode::TargetLost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_shortcuts_use_window_identity_and_only_shift_insert_text() {
        let shift_insert = Some((VK_SHIFT, VK_INSERT));
        assert!(terminal_shortcut("consolewindowclass", true, || None) == Some(CONTROL_V));
        assert!(
            terminal_shortcut("cascadia_hosting_window_class", true, || None) == Some(CONTROL_V)
        );
        assert!(terminal_shortcut("putty", true, || None) == shift_insert);
        assert!(terminal_shortcut("putty", false, || None).unwrap_or(CONTROL_V) == CONTROL_V);
        let electron = "chrome_widgetwin_1";
        assert!(terminal_shortcut(electron, true, || Some("Tabby".into())) == shift_insert);
        assert!(terminal_shortcut(electron, true, || Some("chrome".into())).is_none());
        assert!(terminal_shortcut(electron, true, || None).is_none());
        assert!(
            terminal_shortcut(electron, false, || unreachable!()).unwrap_or(CONTROL_V) == CONTROL_V
        );
    }
}
