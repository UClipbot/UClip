//! AT-SPI editor binding for continuous text paste on X11 and Wayland.
//! Only a single Wayland paste returns focus before inserting.
mod chromium;

use super::*;
use gtk::{gio, glib, prelude::*};
use std::time::{Duration, Instant};
use tauri::Manager;
use uclip_runtime::{clipboard::Context, clipboard_wayland::Wayland};

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const FOCUS: &str = "Object:StateChanged:focused";
// AtspiStateType and AtspiRole from atspi-constants.h.
const ACTIVE: u32 = 1 << 1;
const FOCUSED: u32 = 1 << 12;
const MULTI_LINE: u32 = 1 << 17;
const EDITOR: u32 = (1 << 7) | (1 << 8) | (1 << 24) | (1 << 25) | (1 << 30);
const PASSWORD_TEXT: u32 = 40;

fn lost() -> AppError {
    AppError::new(ErrorCode::TargetLost)
}

fn unconfirmed() -> AppError {
    AppError::new(ErrorCode::PasteUnconfirmed)
}

// The GTK bridge passes the length to a UTF-8 insert operation, whereas
// Qt slices a QString. A byte count for Qt can read beyond the string.
#[derive(Debug, PartialEq, Eq)]
struct Insertion {
    length: i32,
    advance: i32,
}

impl Insertion {
    fn new(toolkit: &str, text: &str, multiline: bool) -> Option<Self> {
        if text.is_empty() || text.contains('\0') {
            return None;
        }
        let (length, advance) = if toolkit.eq_ignore_ascii_case("qt") {
            let units = text.encode_utf16().count();
            // QTextEdit converts each CRLF pair into one paragraph break.
            // QLineEdit preserves both units. Pass the full input to both.
            let normalized = if multiline {
                text.matches("\r\n").count()
            } else {
                0
            };
            (units, units - normalized)
        } else if toolkit.eq_ignore_ascii_case("gtk") {
            (text.len(), text.chars().count())
        } else if text.is_ascii() {
            (text.len(), text.len())
        } else {
            // No portable length for an unknown bridge. Keep the clipboard intact.
            return None;
        };
        Some(Self {
            length: length.try_into().ok()?,
            advance: advance.try_into().ok()?,
        })
    }

    fn next_caret(&self, caret: i32, expected: Option<i32>) -> Result<i32, AppError> {
        if caret < 0 || expected.is_some_and(|offset| offset != caret) {
            return Err(lost());
        }
        caret.checked_add(self.advance).ok_or_else(lost)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Node {
    bus: String,
    path: String,
}

impl Node {
    fn call(
        &self,
        conn: &gio::DBusConnection,
        interface: &str,
        method: &str,
        args: Option<&glib::Variant>,
    ) -> Result<glib::Variant, AppError> {
        conn.call_sync(
            Some(&self.bus),
            &self.path,
            interface,
            method,
            args,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            250,
            gio::Cancellable::NONE,
        )
        .map_err(|_| lost())
    }

    fn supports_insertion(&self, conn: &gio::DBusConnection) -> bool {
        self.call(conn, ACCESSIBLE, "GetInterfaces", None)
            .ok()
            .and_then(|reply| reply.get::<(Vec<String>,)>())
            .is_some_and(|(names,)| {
                [TEXT, EDITABLE]
                    .iter()
                    .all(|name| names.iter().any(|s| s == name))
            })
    }

    fn property(
        &self,
        conn: &gio::DBusConnection,
        interface: &str,
        name: &str,
    ) -> Result<glib::Variant, AppError> {
        self.call(
            conn,
            PROPERTIES,
            "Get",
            Some(&(interface, name).to_variant()),
        )?
        .get::<(glib::Variant,)>()
        .map(|v| v.0)
        .ok_or_else(lost)
    }

    fn toolkit(&self, conn: &gio::DBusConnection) -> Result<String, AppError> {
        let root = Node {
            bus: self.bus.clone(),
            path: "/org/a11y/atspi/accessible/root".into(),
        };
        root.property(conn, "org.a11y.atspi.Application", "ToolkitName")?
            .get::<String>()
            .ok_or_else(lost)
    }

    fn insertion(&self, conn: &gio::DBusConnection, text: &str) -> Result<Insertion, AppError> {
        let multiline = text.contains("\r\n") && self.states(conn)? & MULTI_LINE != 0;
        let toolkit = if text.is_ascii() && !multiline {
            String::new()
        } else {
            self.toolkit(conn)?
        };
        Insertion::new(&toolkit, text, multiline)
            .ok_or_else(|| AppError::new(ErrorCode::Restricted))
    }

    fn caret(&self, conn: &gio::DBusConnection) -> Result<i32, AppError> {
        // Never delete a selection to emulate replacement or read the editor's text.
        if self
            .call(conn, TEXT, "GetNSelections", None)?
            .get::<(i32,)>()
            != Some((0,))
        {
            return Err(lost());
        }
        self.property(conn, TEXT, "CaretOffset")?
            .get::<i32>()
            .filter(|offset| *offset >= 0)
            .ok_or_else(lost)
    }

    fn dispatch(
        &self,
        conn: &gio::DBusConnection,
        clipboard: Option<&Wayland>,
        interface: &str,
        method: &str,
        args: glib::Variant,
    ) -> Result<(), AppError> {
        // Serve Wayland requests while the editor handles InsertText or a
        // native menu action. Avoid EditableText.PasteText (crashes GTK3 TextView).
        let reply = std::thread::scope(|scope| {
            let call = scope.spawn(|| {
                conn.call_sync(
                    Some(&self.bus),
                    &self.path,
                    interface,
                    method,
                    Some(&args),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    2000,
                    gio::Cancellable::NONE,
                )
            });
            if let Some(clipboard) = clipboard {
                while !call.is_finished() {
                    std::thread::sleep(Duration::from_millis(4));
                    let _ = clipboard.owns_selection();
                }
            }
            call.join().map_err(|_| unconfirmed())
        })?;
        // A missing reply cannot prove that nothing was inserted. Never
        // retry or rearm a continuous session on an ambiguous delivery.
        match reply.ok().and_then(|v| v.get::<(bool,)>()) {
            Some((true,)) => Ok(()),
            Some((false,)) => Err(lost()),
            None => Err(unconfirmed()),
        }
    }

    fn states(&self, conn: &gio::DBusConnection) -> Result<u32, AppError> {
        let states = self
            .call(conn, ACCESSIBLE, "GetState", None)?
            .get::<(Vec<u32>,)>()
            .ok_or_else(lost)?
            .0;
        states.first().copied().ok_or_else(lost)
    }

    fn matches(
        &self,
        conn: &gio::DBusConnection,
        states: u32,
        role: Option<usize>,
        limit: i32,
    ) -> Option<Vec<Node>> {
        let mut roles = vec![0i32; 4];
        if let Some(role) = role {
            *roles.get_mut(role / 32)? = 1 << (role % 32);
        }
        let rule = (
            vec![states as i32, 0],
            1i32,
            std::collections::HashMap::<String, String>::new(),
            1i32,
            roles,
            1i32,
            Vec::<String>::new(),
            1i32,
            false,
        );
        let args = (rule, 1u32, limit, true).to_variant();
        let (matches,) = self
            .call(conn, "org.a11y.atspi.Collection", "GetMatches", Some(&args))
            .ok()?
            .get::<(Vec<(String, glib::variant::ObjectPath)>,)>()?;
        matches
            .into_iter()
            .map(|(bus, path)| {
                (bus == self.bus).then(|| Node {
                    bus,
                    path: path.into(),
                })
            })
            .collect()
    }

    fn focused_child(&self, conn: &gio::DBusConnection, role: Option<usize>) -> Option<Node> {
        // GTK can activate a document window before the focused event arrives.
        // Ask only that active window for a unique focused object, never its text.
        if self.states(conn).ok()? & ACTIVE == 0 {
            return None;
        }
        let [node] = self.matches(conn, FOCUSED, role, 2)?.try_into().ok()?;
        Some(node)
    }

    fn editor(&self, conn: &gio::DBusConnection, require_focus: bool) -> Result<bool, AppError> {
        let flags = self.states(conn)?;
        if require_focus && flags & FOCUSED == 0 {
            return Ok(false);
        }
        let role = self
            .call(conn, ACCESSIBLE, "GetRole", None)?
            .get::<(u32,)>()
            .ok_or_else(lost)?
            .0;
        if flags & EDITOR != EDITOR || role == PASSWORD_TEXT {
            return Err(lost());
        }
        Ok(true)
    }
}

enum Method {
    Insert { caret: i32 },
    Omnibox { frame: Node },
}

struct Target {
    id: u64,
    node: Node,
    at: Instant,
    method: Method,
}

pub struct Desktop {
    app: tauri::AppHandle,
    bus: gio::DBusConnection,
    events: Vec<gio::SignalSubscriptionId>,
    active_window: Arc<Mutex<Option<Node>>>,
    focus: Arc<Mutex<Option<Node>>>,
    target: Mutex<Option<Target>>,
}

impl Desktop {
    pub fn start(app: tauri::AppHandle) -> Option<Self> {
        let session = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let address = session
            .call_sync(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                "org.a11y.Bus",
                "GetAddress",
                None,
                None,
                gio::DBusCallFlags::NONE,
                500,
                gio::Cancellable::NONE,
            )
            .ok()?
            .get::<(String,)>()?
            .0;
        let bus = gio::DBusConnection::for_address_sync(
            &address,
            gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
            None,
            gio::Cancellable::NONE,
        )
        .ok()?;
        let focus = Arc::new(Mutex::new(None));
        let last = focus.clone();
        let events = bus.signal_subscribe(
            None,
            Some("org.a11y.atspi.Event.Object"),
            Some("StateChanged"),
            None,
            Some("focused"),
            gio::DBusSignalFlags::NONE,
            move |_, sender, path, _, _, args| {
                let Ok(mut last) = last.lock() else { return };
                if args.n_children() < 2 {
                    return;
                }
                let node = Node {
                    bus: sender.into(),
                    path: path.into(),
                };
                if args.child_value(1).get::<i32>() == Some(1) {
                    *last = Some(node);
                } else if last.as_ref() == Some(&node) {
                    *last = None;
                }
            },
        );
        let active_window = Arc::new(Mutex::new(None));
        let window = active_window.clone();
        let activated = bus.signal_subscribe(
            None,
            Some("org.a11y.atspi.Event.Window"),
            None,
            None,
            None,
            gio::DBusSignalFlags::NONE,
            move |_, sender, path, _, signal, _| {
                let Ok(mut current) = window.lock() else {
                    return;
                };
                let node = Node {
                    bus: sender.into(),
                    path: path.into(),
                };
                match signal {
                    "Activate" => *current = Some(node),
                    "Deactivate" if current.as_ref() == Some(&node) => *current = None,
                    _ => {}
                }
            },
        );
        for event in [FOCUS, "Window:Activate", "Window:Deactivate"] {
            let params = (event, Vec::<String>::new(), "").to_variant();
            let registered = bus.call_sync(
                Some(REGISTRY),
                "/org/a11y/atspi/registry",
                REGISTRY,
                "RegisterEvent",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                750,
                gio::Cancellable::NONE,
            );
            // The window query is a fallback for missed focus events.
            if event == FOCUS {
                registered.ok()?;
            }
        }
        Some(Self {
            app,
            bus,
            active_window,
            events: vec![events, activated],
            focus,
            target: Mutex::default(),
        })
    }

    pub fn capture(&self, x11_pid: Option<u32>) -> Option<u64> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.target.lock().ok()?.take();
        if self
            .app
            .webview_windows()
            .values()
            .any(|w| w.is_focused().unwrap_or(true))
        {
            return None;
        }
        let (node, method) = self.capture_editor(x11_pid).or_else(|| {
            if x11_pid.is_some() {
                return None;
            }
            self.capture_omnibox()
        })?;
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        *self.target.lock().ok()? = Some(Target {
            id,
            node,
            at: Instant::now(),
            method,
        });
        Some(id)
    }

    fn capture_editor(&self, x11_pid: Option<u32>) -> Option<(Node, Method)> {
        let last = self.focus.lock().ok()?.clone();
        let node = match last {
            Some(node) if node.editor(&self.bus, true).ok()? => node,
            _ => {
                let frame = self.active_window.lock().ok()?.clone()?;
                let node = frame.focused_child(&self.bus, None)?;
                if !node.editor(&self.bus, true).ok()? {
                    return None;
                }
                node
            }
        };
        // The accessibility bus and X11 focus events travel independently.
        // Never bind a stale editor belonging to another process.
        if let Some(pid) = x11_pid {
            let (owner,) = self
                .bus
                .call_sync(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    "org.freedesktop.DBus",
                    "GetConnectionUnixProcessID",
                    Some(&(node.bus.as_str(),).to_variant()),
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    250,
                    gio::Cancellable::NONE,
                )
                .ok()?
                .get::<(u32,)>()?;
            if owner != pid {
                return None;
            }
        }
        if !node.supports_insertion(&self.bus) {
            return None;
        }
        let caret = node.caret(&self.bus).ok()?;
        Some((node, Method::Insert { caret }))
    }

    pub fn continuous_editor(&self, id: u64) -> Option<Editor> {
        let guard = self.target.lock().ok()?;
        let target = guard.as_ref()?;
        (target.id == id && matches!(target.method, Method::Insert { .. })).then_some(Editor { id })
    }

    pub fn current(&self) -> Option<u64> {
        let guard = self.target.lock().ok()?;
        let target = guard.as_ref()?;
        (target.at.elapsed() < Duration::from_secs(60)).then_some(target.id)
    }

    pub fn insert_continuous(
        &self,
        id: u64,
        text: &str,
        context: &Context,
        valid: impl Fn() -> bool,
    ) -> Result<(), AppError> {
        let clipboard = match context {
            Context::Wayland(clipboard) => Some(clipboard.as_ref()),
            Context::X11 { .. } => None,
            Context::Foreground(_) => return Err(AppError::new(ErrorCode::Restricted)),
        };
        let mut target = self
            .target
            .lock()
            .map_err(|_| lost())?
            .take_if(|t| t.id == id)
            .ok_or_else(lost)?;
        let Method::Insert { caret: expected } = &mut target.method else {
            return Err(lost());
        };
        let insertion = target.node.insertion(&self.bus, text)?;
        let caret = target.node.caret(&self.bus)?;
        let next = insertion.next_caret(caret, Some(*expected))?;
        let args = (caret, text, insertion.length).to_variant();
        if !target.node.editor(&self.bus, false)? || !valid() {
            return Err(lost());
        }
        target
            .node
            .dispatch(&self.bus, clipboard, EDITABLE, "InsertText", args)?;
        if target.node.caret(&self.bus).ok() != Some(next) {
            return Err(unconfirmed());
        }
        // Esc or a blur can revoke the binding while the editor is busy.
        // Do not expose a revoked editor to a later single-paste request.
        if !valid() {
            return Ok(());
        }
        let mut pending = self.target.lock().map_err(|_| unconfirmed())?;
        if pending.is_none() {
            *expected = next;
            target.at = Instant::now();
            *pending = Some(target);
        }
        Ok(())
    }

    pub fn paste(&self, id: u64, context: &Context) -> Result<(), AppError> {
        let Context::Wayland(clipboard) = context else {
            return Err(AppError::new(ErrorCode::Restricted));
        };
        let window = ["quick-paste", "main"]
            .iter()
            .filter_map(|label| self.app.get_webview_window(label))
            .find(|w| w.is_focused().unwrap_or(false))
            .ok_or_else(lost)?;
        let target = self
            .target
            .lock()
            .map_err(|_| lost())?
            .take_if(|t| t.id == id && t.at.elapsed() < Duration::from_secs(60))
            .ok_or_else(lost)?;
        let bytes = clipboard.owned_text()?.ok_or_else(lost)?;
        let text = std::str::from_utf8(&bytes).map_err(|_| lost())?;
        let node = &target.node;
        let return_focus = || -> Result<Instant, AppError> {
            let can_hide = window.label() == "quick-paste"
                || self
                    .app
                    .state::<crate::desktop::DesktopState>()
                    .recoverable();
            if can_hide {
                window.hide()
            } else {
                window.minimize()
            }
            .map_err(|_| lost())?;

            Ok(Instant::now() + Duration::from_millis(750))
        };
        if let Method::Omnibox { frame } = &target.method {
            return self.paste_omnibox(frame, node, clipboard, return_focus()?);
        }
        let insertion = node.insertion(&self.bus, text)?;
        let deadline = return_focus()?;
        loop {
            if Instant::now() >= deadline || !clipboard.owns_selection()? {
                return Err(lost());
            }
            if self.focus.lock().map_err(|_| lost())?.as_ref() == Some(node)
                && node.editor(&self.bus, true)?
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let caret = node.caret(&self.bus)?;
        let next = insertion.next_caret(caret, None)?;
        let args = (caret, text, insertion.length).to_variant();
        if !node.editor(&self.bus, true)?
            || !clipboard.owns_selection()?
            || self.focus.lock().map_err(|_| lost())?.as_ref() != Some(node)
        {
            return Err(lost());
        }
        node.dispatch(&self.bus, Some(clipboard), EDITABLE, "InsertText", args)?;
        if node.caret(&self.bus).ok() != Some(next) {
            return Err(unconfirmed());
        }
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        for events in self.events.drain(..) {
            self.bus.signal_unsubscribe(events);
        }
        let _ = self.bus.close_sync(gio::Cancellable::NONE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gtk_length_is_in_bytes_and_caret_is_in_characters() {
        let insertion = Insertion::new("gtk", "甲🙂A", false).unwrap();
        assert_eq!(insertion.length, 8);
        assert_eq!(insertion.next_caret(2, None), Ok(5));
    }

    #[test]
    fn qt_length_and_caret_are_utf16_units() {
        let insertion = Insertion::new("Qt", "甲🙂A", false).unwrap();
        assert_eq!(insertion.length, 4);
        assert_eq!(insertion.next_caret(2, Some(2)), Ok(6));
    }

    #[test]
    fn reject_ambiguous_lengths_and_unrepresentable_dbus_strings() {
        assert_eq!(Insertion::new("unknown", "abc", false).unwrap().length, 3);
        assert!(Insertion::new("unknown", "中文", false).is_none());
        assert!(Insertion::new("gtk", "a\0b", false).is_none());
        assert!(Insertion::new("Qt", "", false).is_none());
    }

    #[test]
    fn qt_normalizes_crlf_only_in_multiline_controls() {
        let text = "甲\r\nA\n🙂";
        let single = Insertion::new("Qt", text, false).unwrap();
        let multi = Insertion::new("Qt", text, true).unwrap();
        assert_eq!((single.length, single.advance), (7, 7));
        assert_eq!((multi.length, multi.advance), (7, 6));
        assert_eq!(Insertion::new("GTK", text, true).unwrap().advance, 6);
    }

    #[test]
    fn continuous_paste_stops_on_caret_drift() {
        let insertion = Insertion::new("gtk", "A", false).unwrap();
        for (caret, expected) in [(0, Some(1)), (-1, None), (i32::MAX, None)] {
            assert_eq!(insertion.next_caret(caret, expected), Err(lost()));
        }
    }
}
