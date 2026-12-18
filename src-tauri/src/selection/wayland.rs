//! Query primary selection on demand. If the compositor cannot provide it,
//! try a focused accessible control. Never bypass a rejected primary offer.
use super::{join_ranges, validate_utf8, MAX_SELECTION_BYTES};
use gtk::{gio, glib, prelude::*};
use std::time::{Duration, Instant};
use uclip_runtime::clipboard_wayland::Wayland;
const TIMEOUT: Duration = Duration::from_millis(500);

pub(super) fn read() -> Option<String> {
    match Wayland::primary_text(MAX_SELECTION_BYTES) {
        Ok(Some(bytes)) => validate_utf8(bytes),
        Ok(None) => atspi::read(),
        Err(_) => None,
    }
}

mod atspi {
    use super::*;

    const A11Y_BUS: &str = "org.a11y.Bus";
    const A11Y_BUS_PATH: &str = "/org/a11y/bus";
    const REGISTRY: &str = "org.a11y.atspi.Registry";
    const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
    const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
    const TEXT: &str = "org.a11y.atspi.Text";

    // AtspiStateType and AtspiRole from atspi-constants.h.
    const STATE_ACTIVE: u32 = 1 << 1;
    const STATE_FOCUSED: u32 = 1 << 12;
    const STATE_SHOWING: u32 = 1 << 25;
    const STATE_VISIBLE: u32 = 1 << 30;
    const ROLE_PASSWORD_TEXT: u32 = 40;

    const MAX_APPS: usize = 64;
    const MAX_WINDOWS_PER_APP: usize = 32;
    const MAX_VISITED_NODES: usize = 256;
    const MAX_DEPTH: usize = 32;
    const MAX_SELECTIONS: i32 = 64;

    struct BusGuard(gio::DBusConnection);

    impl Drop for BusGuard {
        fn drop(&mut self) {
            let _ = self.0.close_sync(gio::Cancellable::NONE);
        }
    }

    struct Node {
        bus: String,
        path: String,
    }

    fn timeout_ms(deadline: Instant, cap_ms: i32) -> Option<i32> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        Some(
            i32::try_from(left.as_millis())
                .unwrap_or(cap_ms)
                .min(cap_ms)
                .max(1),
        )
    }

    fn call(
        conn: &gio::DBusConnection,
        bus: &str,
        path: &str,
        interface: &str,
        method: &str,
        args: Option<&glib::Variant>,
        deadline: Instant,
    ) -> Option<glib::Variant> {
        let ms = timeout_ms(deadline, 150)?;
        conn.call_sync(
            Some(bus),
            path,
            interface,
            method,
            args,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            ms,
            gio::Cancellable::NONE,
        )
        .ok()
    }

    fn children(conn: &gio::DBusConnection, node: &Node, deadline: Instant) -> Vec<Node> {
        let Some(reply) = call(
            conn,
            &node.bus,
            &node.path,
            ACCESSIBLE,
            "GetChildren",
            None,
            deadline,
        ) else {
            return Vec::new();
        };
        let Some((list,)) = reply.get::<(Vec<(String, glib::variant::ObjectPath)>,)>() else {
            return Vec::new();
        };
        list.into_iter()
            .filter(|(bus, path)| !bus.is_empty() && !path.as_str().is_empty())
            .map(|(bus, path)| Node {
                bus,
                path: path.into(),
            })
            .collect()
    }

    fn state_flags(conn: &gio::DBusConnection, node: &Node, deadline: Instant) -> Option<u32> {
        let (states,) = call(
            conn, &node.bus, &node.path, ACCESSIBLE, "GetState", None, deadline,
        )?
        .get::<(Vec<u32>,)>()?;
        states.first().copied()
    }

    fn role(conn: &gio::DBusConnection, node: &Node, deadline: Instant) -> Option<u32> {
        Some(
            call(
                conn, &node.bus, &node.path, ACCESSIBLE, "GetRole", None, deadline,
            )?
            .get::<(u32,)>()?
            .0,
        )
    }

    fn peer_pid(conn: &gio::DBusConnection, bus_name: &str, deadline: Instant) -> Option<u32> {
        let params = (bus_name,).to_variant();
        let (pid,) = call(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "GetConnectionUnixProcessID",
            Some(&params),
            deadline,
        )?
        .get::<(u32,)>()?;
        Some(pid)
    }

    fn read_focused_text(
        conn: &gio::DBusConnection,
        node: &Node,
        deadline: Instant,
    ) -> Option<String> {
        // Fail closed if role cannot be verified or indicates a password field.
        if role(conn, node, deadline)? == ROLE_PASSWORD_TEXT {
            return None;
        }
        let (count,) = call(
            conn,
            &node.bus,
            &node.path,
            TEXT,
            "GetNSelections",
            None,
            deadline,
        )?
        .get::<(i32,)>()?;
        if count <= 0 || count > MAX_SELECTIONS {
            return None;
        }
        let mut segments = Vec::with_capacity(count as usize);
        let mut char_budget = MAX_SELECTION_BYTES;
        for index in 0..count {
            let params = (index,).to_variant();
            let (start, end) = call(
                conn,
                &node.bus,
                &node.path,
                TEXT,
                "GetSelection",
                Some(&params),
                deadline,
            )?
            .get::<(i32, i32)>()?;
            if start < 0 || end < start {
                return None;
            }
            if start == end {
                continue;
            }
            // Every Unicode scalar encodes to at least 1 UTF-8 byte; reject oversized ranges upfront.
            let span = (end - start) as usize;
            if span > char_budget {
                return None;
            }
            char_budget -= span;
            let text_params = (start, end).to_variant();
            let (segment,) = call(
                conn,
                &node.bus,
                &node.path,
                TEXT,
                "GetText",
                Some(&text_params),
                deadline,
            )?
            .get::<(String,)>()?;
            segments.push(segment);
        }
        join_ranges(segments)
    }

    fn find_focused(conn: &gio::DBusConnection, window: Node, deadline: Instant) -> Option<Node> {
        let mut stack = vec![(window, 0usize)];
        let mut visited = 0usize;
        while let Some((node, depth)) = stack.pop() {
            if visited >= MAX_VISITED_NODES || Instant::now() >= deadline {
                return None;
            }
            visited += 1;
            let Some(flags) = state_flags(conn, &node, deadline) else {
                continue;
            };
            if flags & STATE_FOCUSED != 0 {
                return Some(node);
            }
            if depth >= MAX_DEPTH || (flags & (STATE_VISIBLE | STATE_SHOWING)) == 0 {
                continue;
            }
            if role(conn, &node, deadline) == Some(ROLE_PASSWORD_TEXT) {
                continue;
            }
            let kids = children(conn, &node, deadline);
            for child in kids.into_iter().rev() {
                if stack.len() + visited >= MAX_VISITED_NODES {
                    break;
                }
                stack.push((child, depth + 1));
            }
        }
        None
    }

    pub(super) fn read() -> Option<String> {
        let deadline = Instant::now() + TIMEOUT;
        let session = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let (address,) = call(
            &session,
            A11Y_BUS,
            A11Y_BUS_PATH,
            A11Y_BUS,
            "GetAddress",
            None,
            deadline,
        )?
        .get::<(String,)>()?;
        if address.is_empty() {
            return None;
        }
        let a11y = BusGuard(
            gio::DBusConnection::for_address_sync(
                &address,
                gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
                    | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
                None,
                gio::Cancellable::NONE,
            )
            .ok()?,
        );

        let root = Node {
            bus: REGISTRY.into(),
            path: ROOT_PATH.into(),
        };
        let self_pid = std::process::id();
        let apps = children(&a11y.0, &root, deadline);
        for app in apps.into_iter().take(MAX_APPS) {
            if Instant::now() >= deadline {
                return None;
            }
            let windows = children(&a11y.0, &app, deadline);
            for window in windows.into_iter().take(MAX_WINDOWS_PER_APP) {
                if Instant::now() >= deadline {
                    return None;
                }
                let Some(flags) = state_flags(&a11y.0, &window, deadline) else {
                    continue;
                };
                if flags & STATE_ACTIVE == 0 {
                    continue;
                }
                if peer_pid(&a11y.0, &window.bus, deadline) == Some(self_pid) {
                    return None;
                }
                let focused = find_focused(&a11y.0, window, deadline)?;
                return read_focused_text(&a11y.0, &focused, deadline);
            }
        }
        None
    }
}
