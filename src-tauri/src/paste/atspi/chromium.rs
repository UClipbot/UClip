//! Chromium exposes the omnibox as Text without EditableText. Its own Paste
//! menu command handles selected addresses and Unicode without sending keys.
use super::*;

const ACTION: &str = "org.a11y.atspi.Action";
const ENTRY: usize = 79;
const MENU_ITEM: usize = 35;
const ENABLED: u32 = 1 << 8;
const SHOWING: u32 = 1 << 25;

fn paste_command(name: &str) -> bool {
    // Never accept "Paste and go/search", which may include clipboard text.
    matches!(name, "Paste Ctrl+V" | "粘贴(P) Ctrl+V" | "貼上(P) Ctrl+V")
}

fn supported_locale(locale: &str) -> bool {
    matches!(
        locale.split(['.', '_', '-']).next(),
        Some("C" | "POSIX" | "en" | "zh")
    )
}

impl Node {
    // Chromium normalizes pasted URLs and may replace the current selection.
    // Check for an edit without reading the address or guessing the new length.
    fn edit_state(&self, conn: &gio::DBusConnection) -> Option<(i32, i32, i32)> {
        let caret = self
            .property(conn, TEXT, "CaretOffset")
            .ok()?
            .get::<i32>()?;
        let count = self
            .property(conn, TEXT, "CharacterCount")
            .ok()?
            .get::<i32>()?;
        let (selections,) = self
            .call(conn, TEXT, "GetNSelections", None)
            .ok()?
            .get::<(i32,)>()?;
        (caret >= 0 && count >= 0 && selections >= 0).then_some((caret, count, selections))
    }

    fn class_is(&self, conn: &gio::DBusConnection, class: &str) -> bool {
        self.call(conn, ACCESSIBLE, "GetAttributes", None)
            .ok()
            .and_then(|reply| reply.get::<(std::collections::HashMap<String, String>,)>())
            .is_some_and(|(attrs,)| {
                !attrs.contains_key("tag") && attrs.get("class").is_some_and(|c| c == class)
            })
    }

    fn has_action(&self, conn: &gio::DBusConnection, index: i32, name: &str) -> bool {
        self.call(conn, ACTION, "GetName", Some(&(index,).to_variant()))
            .ok()
            .and_then(|reply| reply.get::<(String,)>())
            .is_some_and(|(actual,)| actual == name)
    }

    fn has_child(&self, conn: &gio::DBusConnection, child: &Node) -> bool {
        self.call(conn, ACCESSIBLE, "GetChildren", None)
            .ok()
            .and_then(|reply| reply.get::<(Vec<(String, glib::variant::ObjectPath)>,)>())
            .is_some_and(|(children,)| {
                children
                    .iter()
                    .any(|(bus, path)| bus == &child.bus && path.as_str() == child.path)
            })
    }

    fn paste_item(&self, conn: &gio::DBusConnection) -> Option<Node> {
        let items = self.matches(conn, ENABLED | SHOWING, Some(MENU_ITEM), 32)?;
        if items.len() >= 32 {
            return None;
        }
        let mut paste = None;
        for item in items {
            let name = item
                .property(conn, ACCESSIBLE, "Name")
                .ok()?
                .get::<String>()?;
            if paste_command(&name) {
                if paste.is_some()
                    || !item.class_is(conn, "MenuItemView")
                    || !item.has_action(conn, 0, "select")
                {
                    return None;
                }
                paste = Some(item);
            }
        }
        paste
    }
}

impl Desktop {
    fn current_frame(&self) -> Option<Node> {
        self.active_window.lock().ok()?.clone()
    }

    pub(super) fn capture_omnibox(&self) -> Option<(Node, Method)> {
        let frame = self.current_frame()?;
        if !frame.class_is(&self.bus, "BrowserRootView")
            || frame.toolkit(&self.bus).ok()? != "Chromium"
        {
            return None;
        }
        // On a new tab both the document and the address bar report focus.
        let node = frame.focused_child(&self.bus, Some(ENTRY))?;
        // The native menu has no dismiss action. Avoid opening it for a
        // known unsupported locale. Still verify the exact command below.
        let locale = node
            .property(&self.bus, ACCESSIBLE, "Locale")
            .ok()?
            .get::<String>()?;
        if !node.editor(&self.bus, true).ok()?
            || !supported_locale(&locale)
            || !node.class_is(&self.bus, "OmniboxViewViews")
            || !node.has_action(&self.bus, 1, "showContextMenu")
        {
            return None;
        }
        Some((node, Method::Omnibox { frame }))
    }

    pub(super) fn paste_omnibox(
        &self,
        frame: &Node,
        node: &Node,
        clipboard: &Wayland,
        deadline: Instant,
    ) -> Result<(), AppError> {
        while self.current_frame().as_ref() != Some(frame)
            || frame.focused_child(&self.bus, Some(ENTRY)).as_ref() != Some(node)
        {
            if Instant::now() >= deadline || !clipboard.owns_selection()? {
                return Err(lost());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let before = node.edit_state(&self.bus).ok_or_else(lost)?;
        if !node.editor(&self.bus, true)?
            || !node.class_is(&self.bus, "OmniboxViewViews")
            || !node.has_action(&self.bus, 1, "showContextMenu")
            || self.current_frame().as_ref() != Some(frame)
            || !clipboard.owns_selection()?
        {
            return Err(lost());
        }
        node.dispatch(
            &self.bus,
            Some(clipboard),
            ACTION,
            "DoAction",
            (1i32,).to_variant(),
        )?;

        // The menu is a separate active window. Require a direct child of
        // the captured browser frame on the same unique AT-SPI connection.
        let deadline = Instant::now() + Duration::from_millis(500);
        let menu = loop {
            if Instant::now() >= deadline || !clipboard.owns_selection()? {
                return Err(lost());
            }
            if let Some(menu) = self.current_frame().filter(|window| window != frame) {
                break menu;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        if menu.bus != frame.bus
            || !menu.class_is(&self.bus, "MenuHostRootView")
            || !frame.has_child(&self.bus, &menu)
        {
            return Err(lost());
        }
        let item = menu.paste_item(&self.bus).ok_or_else(lost)?;
        if self.current_frame().as_ref() != Some(&menu)
            || menu.states(&self.bus)? & ACTIVE == 0
            || !clipboard.owns_selection()?
        {
            return Err(lost());
        }
        item.dispatch(
            &self.bus,
            Some(clipboard),
            ACTION,
            "DoAction",
            (0i32,).to_variant(),
        )?;
        // DoAction acknowledges dispatch. Never repeat it if confirmation
        // is late or the user has switched away from the browser.
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline && clipboard.owns_selection().unwrap_or(false) {
            if self.current_frame().as_ref() == Some(frame)
                && node.editor(&self.bus, true).unwrap_or(false)
                && node
                    .edit_state(&self.bus)
                    .is_some_and(|state| state != before)
            {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Err(unconfirmed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avoid_opening_menus_outside_supported_locales() {
        for locale in ["C.UTF-8", "en_US", "en-GB", "zh_CN.UTF-8", "zh_TW"] {
            assert!(supported_locale(locale));
        }
        for locale in ["", "de_DE.UTF-8", "unknown"] {
            assert!(!supported_locale(locale));
        }
    }

    #[test]
    fn only_the_native_paste_command_can_be_dispatched() {
        for name in ["Paste Ctrl+V", "粘贴(P) Ctrl+V", "貼上(P) Ctrl+V"] {
            assert!(paste_command(name));
        }
        for name in [
            "Paste and go",
            "Paste and search for “Paste Ctrl+V”",
            "粘贴并访问",
            "粘贴并搜索“粘贴(P) Ctrl+V”",
            "Ctrl+V",
            "",
        ] {
            assert!(!paste_command(name));
        }
    }
}
