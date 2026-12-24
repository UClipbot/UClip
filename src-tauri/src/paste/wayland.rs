//! A Wayland client cannot identify a global window or safely send a blind
//! Ctrl+V. Remember just the focused accessible object at shortcut invocation.
//! Only ask that same editor to paste after the compositor returns focus to it.
use super::*;
use gtk::{gio, glib, prelude::*};
use std::time::{Duration, Instant};
use tauri::Manager;
use uclip_runtime::clipboard::Context;

const REGISTRY: &str = "org.a11y.atspi.Registry";
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const TEXT: &str = "org.a11y.atspi.Text";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const FOCUS: &str = "Object:StateChanged:focused";
// AtspiStateType and AtspiRole from atspi-constants.h.
const FOCUSED: u32 = 1 << 12;
const EDITOR: u32 = (1 << 7) | (1 << 8) | (1 << 24) | (1 << 25) | (1 << 30);
const PASSWORD_TEXT: u32 = 40;

fn lost() -> AppError {
    AppError::new(ErrorCode::TargetLost)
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

    fn focused_editor(&self, conn: &gio::DBusConnection) -> Result<bool, AppError> {
        let states = self
            .call(conn, ACCESSIBLE, "GetState", None)?
            .get::<(Vec<u32>,)>()
            .ok_or_else(lost)?
            .0;
        let flags = *states.first().ok_or_else(lost)?;
        if flags & FOCUSED == 0 {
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

struct Target {
    id: u64,
    node: Node,
    at: Instant,
}

pub struct Desktop {
    app: tauri::AppHandle,
    bus: gio::DBusConnection,
    events: Option<gio::SignalSubscriptionId>,
    focus: Arc<Mutex<Option<Node>>>,
    target: Mutex<Option<Target>>,
    delivered: Mutex<Option<Target>>,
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
        let params = (FOCUS, Vec::<String>::new(), "").to_variant();
        bus.call_sync(
            Some(REGISTRY),
            "/org/a11y/atspi/registry",
            REGISTRY,
            "RegisterEvent",
            Some(&params),
            None,
            gio::DBusCallFlags::NONE,
            750,
            gio::Cancellable::NONE,
        )
        .ok()?;
        Some(Self {
            app,
            bus,
            events: Some(events),
            focus,
            target: Mutex::default(),
            delivered: Mutex::default(),
        })
    }

    pub fn capture(&self) -> Option<u64> {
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
        let node = self.focus.lock().ok()?.clone()?;
        if !node.focused_editor(&self.bus).ok()? {
            return None;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        *self.target.lock().ok()? = Some(Target {
            id,
            node,
            at: Instant::now(),
        });
        Some(id)
    }

    pub fn rearm(&self, id: u64) -> Option<()> {
        let prior = self.delivered.lock().ok()?.take()?;
        if id != prior.id
            || !prior.node.focused_editor(&self.bus).ok()?
            || self.focus.lock().ok()?.as_ref() != Some(&prior.node)
        {
            return None;
        }
        let mut next = self.target.lock().ok()?;
        if next.is_some() {
            return None;
        }
        *next = Some(prior);
        Some(())
    }
    pub fn current(&self) -> Option<u64> {
        self.target
            .lock()
            .ok()?
            .as_ref()
            .filter(|t| t.at.elapsed() < Duration::from_secs(60))
            .map(|t| t.id)
    }

    pub fn paste(&self, id: u64, context: &Context) -> Result<(), AppError> {
        let Context::Wayland(clipboard) = context else {
            return Err(AppError::new(ErrorCode::Restricted));
        };
        let target = self
            .target
            .lock()
            .map_err(|_| lost())?
            .take()
            .filter(|t| t.id == id && t.at.elapsed() < Duration::from_secs(60))
            .ok_or_else(lost)?;
        let window = ["quick-paste", "main"]
            .iter()
            .filter_map(|label| self.app.get_webview_window(label))
            .find(|w| w.is_focused().unwrap_or(false))
            .ok_or_else(lost)?;
        if !clipboard.owns_selection()? {
            return Err(lost());
        }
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

        let deadline = Instant::now() + Duration::from_millis(750);
        let node = &target.node;
        loop {
            if Instant::now() >= deadline || !clipboard.owns_selection()? {
                return Err(lost());
            }
            if self.focus.lock().map_err(|_| lost())?.as_ref() == Some(node)
                && node.focused_editor(&self.bus)?
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        // PasteText inserts at an offset. Never delete a selection to emulate
        // replacement, or request any text from the destination.
        if node
            .call(&self.bus, TEXT, "GetNSelections", None)?
            .get::<(i32,)>()
            != Some((0,))
        {
            return Err(lost());
        }
        let caret = node
            .call(
                &self.bus,
                "org.freedesktop.DBus.Properties",
                "Get",
                Some(&(TEXT, "CaretOffset").to_variant()),
            )?
            .get::<(glib::Variant,)>()
            .and_then(|v| v.0.get::<i32>())
            .filter(|offset| *offset >= 0)
            .ok_or_else(lost)?;
        if !node.focused_editor(&self.bus)? || !clipboard.owns_selection()? {
            return Err(lost());
        }
        let result = node.call(
            &self.bus,
            EDITABLE,
            "PasteText",
            Some(&(caret,).to_variant()),
        )?;
        if result.get::<(bool,)>() != Some((true,)) {
            return Err(lost());
        }
        if window.label() == "quick-paste" {
            *self.delivered.lock().map_err(|_| lost())? = Some(target);
        }
        Ok(())
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(events) = self.events.take() {
            self.bus.signal_unsubscribe(events);
        }
        let _ = self.bus.close_sync(gio::Cancellable::NONE);
    }
}
