//! Passive shortcut state scoped to the visible queue. No grabs or injected
//! shortcuts: the foreground control receives the original paste key.
#[derive(Clone, Copy, Default)]
pub(super) struct Keys {
    v: bool,
    insert: bool,
    escape: bool,
    command: bool,
    shift: bool,
    other: bool,
}

#[derive(Debug, PartialEq)]
pub(super) enum Press {
    Paste,
    Exit,
}

impl Keys {
    pub(super) fn paste_key_down(self) -> bool {
        self.v || self.insert
    }

    pub(super) fn pressed(self, previous: Self) -> Option<Press> {
        if self.other {
            return None;
        }
        match (self.command, self.shift) {
            (true, false) if self.v && !previous.v => Some(Press::Paste),
            (false, true) if self.insert && !previous.insert => Some(Press::Paste),
            (false, false) if self.escape && !previous.escape => Some(Press::Exit),
            _ => None,
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) struct Monitor {
    conn: x11rb::rust_connection::RustConnection,
    codes: Vec<(u32, u8)>,
}

#[cfg(target_os = "linux")]
impl Monitor {
    pub(super) fn new() -> Option<Self> {
        use x11rb::{connection::Connection, protocol::xproto::ConnectionExt};
        if crate::desktop::wayland() {
            return None;
        }
        let (conn, _) = x11rb::connect(None).ok()?;
        let first = conn.setup().min_keycode;
        let count = conn
            .setup()
            .max_keycode
            .checked_sub(first)?
            .checked_add(1)?;
        let map = conn.get_keyboard_mapping(first, count).ok()?.reply().ok()?;
        let codes: Vec<_> = map
            .keysyms
            .chunks(usize::from(map.keysyms_per_keycode.max(1)))
            .zip(first..=conn.setup().max_keycode)
            .filter_map(|(symbols, code)| {
                let s = symbols[0];
                matches!(s, 0x76 | 0xff63 | 0xff1b | 0xffe1..=0xffe4 | 0xffe7..=0xffec | 0xfe03)
                    .then_some((s, code))
            })
            .collect();
        codes
            .iter()
            .any(|(s, _)| *s == 0x76)
            .then_some(Self { conn, codes })
    }

    pub(super) fn receiver_focused(&self, app: &tauri::AppHandle) -> bool {
        use tauri::Manager;
        use x11rb::protocol::xproto::{ConnectionExt, InputFocus};

        // This key goes directly to the focused window. X11 clients may omit
        // _NET_WM_PID, which is required only when UClip dispatches a paste.
        self.conn
            .get_input_focus()
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| {
                reply.focus != x11rb::NONE && reply.focus != u32::from(InputFocus::POINTER_ROOT)
            })
            && app
                .webview_windows()
                .values()
                .all(|window| !window.is_focused().unwrap_or(true))
    }

    pub(super) fn read(&self) -> Option<Keys> {
        use x11rb::protocol::xproto::ConnectionExt;
        let keys = self.conn.query_keymap().ok()?.reply().ok()?.keys;
        let mut state = Keys::default();
        for &(symbol, code) in &self.codes {
            if keys[usize::from(code / 8)] & (1 << (code % 8)) == 0 {
                continue;
            }
            match symbol {
                0x76 => state.v = true,
                0xff63 => state.insert = true,
                0xff1b => state.escape = true,
                0xffe1 | 0xffe2 => state.shift = true,
                0xffe3 | 0xffe4 => state.command = true,
                _ => state.other = true,
            }
        }
        Some(state)
    }
}

#[cfg(not(target_os = "linux"))]
pub(super) struct Monitor;
#[cfg(not(target_os = "linux"))]
impl Monitor {
    pub(super) fn receiver_focused(&self, app: &tauri::AppHandle) -> bool {
        use tauri::Manager;
        app.get_webview_window("main")
            .is_some_and(|window| !window.is_focused().unwrap_or(true))
            && app
                .state::<crate::AppState>()
                .clipboard
                .as_ref()
                .is_ok_and(|clipboard| clipboard.invocation_target().is_some())
    }

    pub(super) fn new() -> Option<Self> {
        #[cfg(target_os = "macos")]
        if !objc2_core_graphics::CGPreflightListenEventAccess() {
            return None;
        }
        Some(Self)
    }

    #[cfg(target_os = "windows")]
    pub(super) fn read(&self) -> Option<Keys> {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 };
        Some(Keys {
            command: down(VK_CONTROL),
            shift: down(VK_SHIFT),
            other: down(VK_MENU) || down(VK_LWIN) || down(VK_RWIN),
            v: down(VK_V),
            insert: down(VK_INSERT),
            escape: down(VK_ESCAPE),
        })
    }

    #[cfg(target_os = "macos")]
    pub(super) fn read(&self) -> Option<Keys> {
        use objc2_core_graphics::{
            CGEventFlags as Flags, CGEventSource as Source, CGEventSourceStateID,
        };
        let id = CGEventSourceStateID::CombinedSessionState;
        let flags = Source::flags_state(id);
        Some(Keys {
            command: flags.contains(Flags::MaskCommand),
            shift: flags.contains(Flags::MaskShift),
            other: flags.intersects(Flags::MaskControl | Flags::MaskAlternate),
            v: Source::key_state(id, 0x09),
            insert: Source::key_state(id, 0x72),
            escape: Source::key_state(id, 0x35),
        })
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    pub(super) fn read(&self) -> Option<Keys> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_new_paste_presses_advance_even_with_control_held() {
        let ctrl = Keys {
            command: true,
            ..Default::default()
        };
        let v = Keys { v: true, ..ctrl };
        assert_eq!(v.pressed(ctrl), Some(Press::Paste));
        assert_eq!(v.pressed(v), None);
        assert_eq!(ctrl.pressed(v), None);
        assert_eq!(v.pressed(ctrl), Some(Press::Paste));
        assert_eq!(Keys { shift: true, ..v }.pressed(ctrl), None);
        assert_eq!(Keys { other: true, ..v }.pressed(ctrl), None);
        assert_eq!(
            v.pressed(Keys {
                v: true,
                ..Default::default()
            }),
            None
        );
        let insert = Keys {
            insert: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(insert.pressed(Keys::default()), Some(Press::Paste));
        assert_eq!(insert.pressed(insert), None);
        let esc = Keys {
            escape: true,
            ..Default::default()
        };
        assert_eq!(esc.pressed(Keys::default()), Some(Press::Exit));
    }
}
