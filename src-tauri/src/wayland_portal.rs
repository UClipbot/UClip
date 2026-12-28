//! Wayland shortcut registration via the desktop portal.
//!
//! The public functions block and must run on a worker thread. D-Bus signal
//! subscriptions are made from that thread, which has no thread-default
//! `MainContext`, so GIO dispatches them on the default (GTK) main loop and
//! hands the results back through `mpsc`. No user content is logged.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

use gtk::{gio, glib, prelude::*};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut};
use uclip_core::{AppError, ErrorCode};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const SHORTCUTS: &str = "org.freedesktop.portal.GlobalShortcuts";

const CALL_TIMEOUT_MS: i32 = 5_000;
const CREATE_TIMEOUT: Duration = Duration::from_secs(10);
/// Binding or starting may show a compositor dialog, so allow the user time.
const PROMPT_TIMEOUT: Duration = Duration::from_secs(45);

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn restricted<E>(_: E) -> AppError {
    AppError::new(ErrorCode::Restricted)
}

fn token(kind: &str) -> String {
    format!(
        "uclip_{kind}_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// `:1.42` -> `1_42`, as used in portal request and session paths.
fn sender_part(unique_name: &str) -> String {
    unique_name.trim_start_matches(':').replace('.', "_")
}

fn handle_path(kind: &str, sender: &str, token: &str) -> String {
    format!("{PORTAL_PATH}/{kind}/{sender}/{token}")
}

/// Portal session. Dropping it unsubscribes and closes the portal session.
struct Session {
    conn: gio::DBusConnection,
    handle: String,
    alive: Arc<AtomicBool>,
    subs: Mutex<Vec<gio::SignalSubscriptionId>>,
}

impl Session {
    /// Prepares a session and subscribes to `Closed` before it is created.
    fn open(conn: gio::DBusConnection, token: &str) -> Result<Self, AppError> {
        let sender = sender_part(&conn.unique_name().ok_or_else(|| restricted(()))?);
        let session = Self {
            handle: handle_path("session", &sender, token),
            conn,
            alive: Arc::new(AtomicBool::new(true)),
            subs: Mutex::new(Vec::new()),
        };

        Ok(session)
    }

    fn subscribe(
        &self,
        interface: &str,
        member: &str,
        path: &str,
        callback: impl Fn(&glib::Variant) + 'static,
    ) {
        let id = self.conn.signal_subscribe(
            Some(PORTAL),
            Some(interface),
            Some(member),
            Some(path),
            None,
            gio::DBusSignalFlags::NONE,
            move |_, _, _, _, _, params| callback(params),
        );
        if let Ok(mut subs) = self.subs.lock() {
            subs.push(id);
        }
    }

    fn object(&self) -> glib::Variant {
        object_path(&self.handle)
    }

    /// Whether the portal session is still open.
    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(mut subs) = self.subs.lock() {
            for id in subs.drain(..) {
                self.conn.signal_unsubscribe(id);
            }
        }
        // A session already closed by the portal needs no Close call.
        if self.alive.swap(false, Ordering::SeqCst) {
            let _ = self.conn.call_sync(
                Some(PORTAL),
                &self.handle,
                SESSION,
                "Close",
                None,
                None,
                gio::DBusCallFlags::NONE,
                1_000,
                gio::Cancellable::NONE,
            );
        }
    }
}

#[derive(Clone)]
struct Action {
    name: String,
    id: String,
    key: Shortcut,
    description: &'static str,
    trigger: String,
    changed: Arc<dyn Fn(bool) + Send + Sync>,
    callback: Arc<dyn Fn(bool) + Send + Sync>,
}

impl Action {
    fn variant(&self) -> glib::Variant {
        tuple([
            self.id.to_variant(),
            dict(&[
                ("description", self.description.to_variant()),
                ("preferred_trigger", self.trigger.to_variant()),
            ]),
        ])
    }
}

// A portal binding describes the whole application. KDE removes actions
// omitted from a request and restores a previous key when an ID is reused.
// Keep IDs stable across launches, but request a new action on a rebind.
fn action_id(name: &str, trigger: &str) -> String {
    format!("{name}__{}", trigger.replace('+', "_"))
}

// Retain an already authorized legacy ID if it still represents the requested
// combination. Requesting the same key under a second ID conflicts with itself
// on KDE. trigger_description is localized: never infer a mismatch from a
// description that is not a parseable accelerator.
fn restore_ids(actions: &mut [Action], listed: &[(String, String)]) {
    for action in actions {
        if listed.iter().any(|(id, _)| id == &action.id) {
            continue;
        }
        if let Some((id, description)) = listed.iter().find(|(id, _)| id == &action.name) {
            let current = description.parse::<Shortcut>().ok();
            if current.is_none_or(|key| key == action.key) {
                action.id.clone_from(id);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Change {
    Startup,
    Add(Shortcut),
    Remove,
    Recover,
}

#[derive(Default)]
struct Bindings {
    collecting: bool,
    actions: Vec<Action>,
    session: Option<Session>,
}

#[derive(Default)]
struct Assigned {
    handle: String,
    keys: HashMap<Shortcut, String>,
}

fn assignments(actions: &[Action], reply: &[(String, String)]) -> HashMap<Shortcut, String> {
    actions
        .iter()
        .filter_map(|action| {
            let (_, description) = reply
                .iter()
                .find(|(id, desc)| id == &action.id && !desc.trim().is_empty())?;
            Some((action.key, description.clone()))
        })
        .collect()
}

/// Only workers hold `bindings` across IPC. The GTK signal handlers and
/// synchronous settings reads must never wait for the authorization dialog.
#[derive(Default)]
pub struct Registry {
    bindings: Mutex<Bindings>,
    assigned: Arc<Mutex<Assigned>>,
}

impl Registry {
    pub fn description(&self, shortcut: Shortcut) -> Option<String> {
        self.assigned.lock().ok()?.keys.get(&shortcut).cloned()
    }

    pub fn begin_restore(&self) {
        if let Ok(mut state) = self.bindings.lock() {
            state.collecting = true;
        }
    }

    pub fn finish_restore(&self, app_id: &str) {
        let Ok(mut state) = self.bindings.lock() else {
            return;
        };
        state.collecting = false;
        let actions = std::mem::take(&mut state.actions);
        let _ = self.apply(app_id, &mut state, actions, Change::Startup);
    }

    pub fn bind(
        &self,
        app_id: &str,
        key: Shortcut,
        name: &str,
        description: &'static str,
        changed: impl Fn(bool) + Send + Sync + 'static,
        callback: impl Fn(bool) + Send + Sync + 'static,
    ) -> Result<(), AppError> {
        let trigger = trigger(key.mods, key.key)?;
        let action = Action {
            name: name.to_owned(),
            id: action_id(name, &trigger),
            key,
            trigger,
            description,
            changed: Arc::new(changed),
            callback: Arc::new(callback),
        };
        let mut state = self.bindings.lock().map_err(restricted)?;
        if state.collecting {
            state.actions.push(action);
            return Ok(());
        }
        // Callers commit preferences only after a successful registration.
        // Keep the old key until unbind so denial or a failed write can roll back.
        let mut actions = state.actions.clone();
        {
            let assigned = self.assigned.lock().map_err(restricted)?;
            actions.retain(|a| a.key != key && assigned.keys.contains_key(&a.key));
        }
        actions.push(action);
        self.apply(app_id, &mut state, actions, Change::Add(key))
    }

    pub fn unbind(&self, app_id: &str, key: Shortcut) -> Result<(), AppError> {
        let mut state = self.bindings.lock().map_err(restricted)?;
        let Some(index) = state.actions.iter().position(|a| a.key == key) else {
            return Ok(());
        };
        state.actions.remove(index);
        let actions = state.actions.clone();
        self.apply(app_id, &mut state, actions, Change::Remove)
    }

    fn apply(
        &self,
        app_id: &str,
        state: &mut Bindings,
        mut actions: Vec<Action>,
        change: Change,
    ) -> Result<(), AppError> {
        // KDE uses shared application actions across sessions. Closing an
        // overlapping old session unregisters the replacement session's keys.
        *self.assigned.lock().map_err(restricted)? = Assigned::default();
        state.session = None;
        if actions.is_empty() {
            state.actions.clear();
            return Ok(());
        }
        let result = self.register(app_id, state, &mut actions, change);
        if let Err(error) = result {
            // On failure restore the previous set (or the remaining actions
            // after removal). Only retry actions the portal already knows.
            let mut previous = std::mem::take(&mut state.actions);
            if !previous.is_empty()
                && self
                    .register(app_id, state, &mut previous, Change::Recover)
                    .is_ok()
            {
                return if matches!(change, Change::Remove) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            for action in actions.iter().chain(
                previous
                    .iter()
                    .filter(|old| !actions.iter().any(|a| a.id == old.id)),
            ) {
                (action.changed)(false);
            }
            return Err(error);
        }
        Ok(())
    }

    fn register(
        &self,
        app_id: &str,
        state: &mut Bindings,
        actions: &mut [Action],
        change: Change,
    ) -> Result<(), AppError> {
        let (session, reply) = bind_group(app_id, actions, change, self.assigned.clone())?;
        let keys = assignments(actions, &reply.shortcuts);
        {
            let mut assigned = self.assigned.lock().map_err(restricted)?;
            if !session.alive() || matches!(change, Change::Add(key) if !keys.contains_key(&key)) {
                return Err(restricted(()));
            }
            *assigned = Assigned {
                handle: session.handle.clone(),
                keys,
            };
        }
        state.actions = actions.to_vec();
        state.session = Some(session);
        for action in actions {
            (action.changed)(self.description(action.key).is_some());
        }
        Ok(())
    }
}

fn bind_group(
    app_id: &str,
    actions: &mut [Action],
    change: Change,
    assigned: Arc<Mutex<Assigned>>,
) -> Result<(Session, Reply), AppError> {
    let conn = connect(app_id)?;
    let session = Session::open(conn.clone(), &token("shortcuts"))?;
    let active = assigned.clone();
    let listeners = actions.to_vec();
    let handle = session.handle.clone();
    let alive = session.alive.clone();
    let lost = Arc::new(move || {
        if !alive.swap(false, Ordering::SeqCst) {
            return;
        }
        let Ok(mut state) = active.lock() else { return };
        if state.handle != handle {
            return;
        }
        *state = Assigned::default();
        drop(state);
        for action in listeners.iter() {
            (action.changed)(false);
        }
    });
    let notify = lost.clone();
    session.subscribe(SESSION, "Closed", &session.handle, move |_| notify());
    let watcher = conn.signal_subscribe(
        Some("org.freedesktop.DBus"),
        Some("org.freedesktop.DBus"),
        Some("NameOwnerChanged"),
        Some("/org/freedesktop/DBus"),
        Some(PORTAL),
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, params| {
            if params.child_value(1).str().is_some_and(|v| !v.is_empty()) {
                lost();
            }
        },
    );
    session.subs.lock().map_err(restricted)?.push(watcher);
    create_session(&conn, &session, SHORTCUTS, &session_options(&session))?;
    if matches!(change, Change::Startup | Change::Recover) {
        let listed = request(
            &conn,
            SHORTCUTS,
            "ListShortcuts",
            tuple([session.object(), dict(&[])]),
            CREATE_TIMEOUT,
        );
        if matches!(change, Change::Recover) {
            let known = listed?.shortcuts;
            if actions
                .iter()
                .any(|a| !known.iter().any(|(id, _)| *id == a.id))
            {
                return Err(restricted(()));
            }
        } else if let Ok(reply) = listed {
            restore_ids(actions, &reply.shortcuts);
        }
    }
    let actions: Arc<[Action]> = Arc::from(&*actions);
    let handle = session.handle.clone();
    let active = assigned.clone();
    let listeners = actions.clone();
    session.subscribe(SHORTCUTS, "ShortcutsChanged", PORTAL_PATH, move |params| {
        if params.n_children() != 2 || params.child_value(0).str() != Some(&handle) {
            return;
        }
        let Ok(mut state) = active.lock() else { return };
        if state.handle != handle {
            return;
        }
        let keys = assignments(&listeners, &parse_shortcuts(&params.child_value(1)));
        let previous = std::mem::replace(&mut state.keys, keys.clone());
        drop(state);
        for action in listeners.iter() {
            if previous.get(&action.key) != keys.get(&action.key) {
                (action.changed)(keys.contains_key(&action.key));
            }
        }
    });
    for (member, pressed) in [("Activated", true), ("Deactivated", false)] {
        let handle = session.handle.clone();
        let actions = actions.clone();
        let active = assigned.clone();
        session.subscribe(SHORTCUTS, member, PORTAL_PATH, move |params| {
            if params.n_children() < 2 || params.child_value(0).str() != Some(handle.as_str()) {
                return;
            }
            let id = params.child_value(1);
            if let Some(action) = actions.iter().find(|a| id.str() == Some(&a.id)) {
                if active.lock().is_ok_and(|state| {
                    state.handle == handle && state.keys.contains_key(&action.key)
                }) {
                    (action.callback)(pressed);
                }
            }
        });
    }

    let list = glib::Variant::array_from_iter_with_type(
        glib::VariantTy::new("(sa{sv})").map_err(restricted)?,
        actions.iter().map(Action::variant),
    );
    let params = tuple([session.object(), list, "".to_variant(), dict(&[])]);
    let reply = request(&conn, SHORTCUTS, "BindShortcuts", params, PROMPT_TIMEOUT)?;
    Ok((session, reply))
}

pub fn screenshot(app_id: &str) -> Result<std::path::PathBuf, AppError> {
    let conn = connect(app_id)?;
    let reply = request(
        &conn,
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        tuple(["".to_variant(), dict(&[("interactive", true.to_variant())])]),
        PROMPT_TIMEOUT,
    )?;
    let uri = url::Url::parse(&reply.uri.ok_or_else(|| restricted(()))?).map_err(restricted)?;
    uri.to_file_path().map_err(restricted)
}

fn connect(app_id: &str) -> Result<gio::DBusConnection, AppError> {
    // GTK may already have made portal calls on its shared connection. Host
    // application registration must precede the first call on this connection.
    let addr = gio::dbus_address_get_for_bus_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(restricted)?;
    let conn = gio::DBusConnection::for_address_sync(
        &addr,
        gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION,
        None,
        gio::Cancellable::NONE,
    )
    .map_err(restricted)?;
    // Host registration uses the desktop filename without its suffix. The
    // Tauri deb installs UClip.desktop, while the bundle ID is app.uclip.
    let app_id = if app_id == "app.uclip"
        && gio::DesktopAppInfo::new("app.uclip.desktop").is_none()
        && gio::DesktopAppInfo::new("UClip.desktop").is_some()
    {
        "UClip"
    } else {
        app_id
    };
    // A sandbox may already supply the app id. Older portals lack Registry.
    let _ = conn.call_sync(
        Some(PORTAL),
        PORTAL_PATH,
        "org.freedesktop.host.portal.Registry",
        "Register",
        Some(&tuple([app_id.to_variant(), dict(&[])])),
        None,
        gio::DBusCallFlags::NONE,
        CALL_TIMEOUT_MS,
        gio::Cancellable::NONE,
    );
    Ok(conn)
}

fn session_options(session: &Session) -> Vec<(&'static str, glib::Variant)> {
    let token = session.handle.rsplit('/').next().unwrap_or_default();
    vec![("session_handle_token", token.to_variant())]
}

fn create_session(
    conn: &gio::DBusConnection,
    session: &Session,
    interface: &str,
    options: &[(&'static str, glib::Variant)],
) -> Result<(), AppError> {
    let reply = request(
        conn,
        interface,
        "CreateSession",
        tuple([dict(options)]),
        CREATE_TIMEOUT,
    )?;
    if reply.session.as_deref() == Some(session.handle.as_str()) {
        Ok(())
    } else {
        Err(AppError::new(ErrorCode::Restricted))
    }
}

/// Calls a portal method that answers through `Request::Response`.
/// The subscription is made before the call, so the response cannot be missed.
/// `params`' last element is an `a{sv}` to which a unique `handle_token` is added.
fn request(
    conn: &gio::DBusConnection,
    interface: &str,
    method: &str,
    params: glib::Variant,
    timeout: Duration,
) -> Result<Reply, AppError> {
    let sender = sender_part(&conn.unique_name().ok_or_else(|| restricted(()))?);
    let token = token("req");
    let path = handle_path("request", &sender, &token);
    let params = with_handle_token(&params, &token);

    let (tx, rx) = mpsc::channel();
    let id = conn.signal_subscribe(
        Some(PORTAL),
        Some(REQUEST),
        Some("Response"),
        Some(&path),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, params| {
            let _ = tx.send(parse_reply(params));
        },
    );
    let _guard = Unsubscribe(conn, Some(id));

    let returned = conn
        .call_sync(
            Some(PORTAL),
            PORTAL_PATH,
            interface,
            method,
            Some(&params),
            Some(glib::VariantTy::new("(o)").map_err(restricted)?),
            gio::DBusCallFlags::NONE,
            CALL_TIMEOUT_MS,
            gio::Cancellable::NONE,
        )
        .map_err(restricted)?;
    if returned.child_value(0).str() != Some(path.as_str()) {
        close_request(conn, returned.child_value(0).str().unwrap_or_default());
        return Err(AppError::new(ErrorCode::Restricted));
    }
    match rx.recv_timeout(timeout) {
        Ok(Some(reply)) => Ok(reply),
        Ok(None) => Err(AppError::new(ErrorCode::Restricted)),
        Err(_) => {
            close_request(conn, &path);
            Err(AppError::new(ErrorCode::Restricted))
        }
    }
}

struct Unsubscribe<'a>(&'a gio::DBusConnection, Option<gio::SignalSubscriptionId>);

impl Drop for Unsubscribe<'_> {
    fn drop(&mut self) {
        if let Some(id) = self.1.take() {
            self.0.signal_unsubscribe(id);
        }
    }
}

fn close_request(conn: &gio::DBusConnection, path: &str) {
    if path.starts_with(PORTAL_PATH) {
        let _ = conn.call_sync(
            Some(PORTAL),
            path,
            REQUEST,
            "Close",
            None,
            None,
            gio::DBusCallFlags::NONE,
            1_000,
            gio::Cancellable::NONE,
        );
    }
}

/// Adds `handle_token` to the trailing `a{sv}` of a method's argument tuple.
fn with_handle_token(params: &glib::Variant, token: &str) -> glib::Variant {
    let count = params.n_children();
    let mut items: Vec<glib::Variant> = (0..count).map(|i| params.child_value(i)).collect();
    if let Some(options) = items.pop() {
        let merged = glib::VariantDict::new(Some(&options));
        merged.insert_value("handle_token", &token.to_variant());
        items.push(merged.end());
    }
    tuple(items)
}

/// Plain data from a `Request::Response` signal.
#[derive(Debug, Default, PartialEq)]
struct Reply {
    session: Option<String>,
    /// `(shortcut id, trigger_description)`
    shortcuts: Vec<(String, String)>,
    uri: Option<String>,
}

/// Parses `(u a{sv})`; returns `None` unless the response code is success.
fn parse_reply(params: &glib::Variant) -> Option<Reply> {
    if params.n_children() < 2 || params.child_value(0).get::<u32>()? != 0 {
        return None;
    }
    let results = glib::VariantDict::new(Some(&params.child_value(1)));
    let session = results
        .lookup_value("session_handle", None)
        .and_then(|v| v.str().map(str::to_owned));
    let shortcuts = results
        .lookup_value("shortcuts", None)
        .map(|list| parse_shortcuts(&list))
        .unwrap_or_default();
    let uri = results
        .lookup_value("uri", None)
        .and_then(|v| v.str().map(str::to_owned));
    Some(Reply {
        session,
        shortcuts,
        uri,
    })
}

fn parse_shortcuts(list: &glib::Variant) -> Vec<(String, String)> {
    list.iter()
        .filter_map(|item| {
            let id = item.child_value(0).str()?.to_owned();
            let desc = glib::VariantDict::new(Some(&item.child_value(1)))
                .lookup_value("trigger_description", None)
                .and_then(|v| v.str().map(str::to_owned))
                .unwrap_or_default();
            Some((id, desc))
        })
        .collect()
}

fn tuple(items: impl IntoIterator<Item = glib::Variant>) -> glib::Variant {
    glib::Variant::tuple_from_iter(items)
}

fn dict(items: &[(&str, glib::Variant)]) -> glib::Variant {
    let dict = glib::VariantDict::new(None);
    for (key, value) in items {
        dict.insert_value(key, value);
    }
    dict.end()
}

fn object_path(path: &str) -> glib::Variant {
    glib::variant::ObjectPath::try_from(path.to_owned())
        .map(|path| path.to_variant())
        .unwrap_or_else(|_| {
            glib::variant::ObjectPath::try_from("/".to_owned())
                .unwrap()
                .to_variant()
        })
}

/// Converts a shortcut to an XDG `preferred_trigger`, e.g. `CTRL+SHIFT+v`.
fn trigger(mods: Modifiers, code: Code) -> Result<String, AppError> {
    let supported = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::SUPER;
    if !supported.contains(mods) {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    let mut parts = Vec::new();
    for (flag, name) in [
        (Modifiers::CONTROL, "CTRL"),
        (Modifiers::ALT, "ALT"),
        (Modifiers::SHIFT, "SHIFT"),
        (Modifiers::SUPER, "LOGO"),
    ] {
        if mods.contains(flag) {
            parts.push(name.to_owned());
        }
    }
    parts.push(keysym_name(code).ok_or_else(|| AppError::new(ErrorCode::InvalidInput))?);
    Ok(parts.join("+"))
}

fn keysym_name(code: Code) -> Option<String> {
    let debug = format!("{code:?}");
    if let Some(letter) = debug.strip_prefix("Key").filter(|s| s.len() == 1) {
        return Some(letter.to_ascii_lowercase());
    }
    if let Some(digit) = debug.strip_prefix("Digit").filter(|s| s.len() == 1) {
        return Some(digit.to_owned());
    }
    if debug.len() > 1 && debug.starts_with('F') && debug[1..].bytes().all(|b| b.is_ascii_digit()) {
        return Some(debug);
    }
    let name = match code {
        Code::Space => "space",
        Code::Enter => "Return",
        Code::Escape => "Escape",
        Code::Tab => "Tab",
        Code::Backspace => "BackSpace",
        Code::Delete => "Delete",
        Code::Insert => "Insert",
        Code::Home => "Home",
        Code::End => "End",
        Code::PageUp => "Prior",
        Code::PageDown => "Next",
        Code::ArrowLeft => "Left",
        Code::ArrowRight => "Right",
        Code::ArrowUp => "Up",
        Code::ArrowDown => "Down",
        Code::Minus => "minus",
        Code::Equal => "equal",
        Code::BracketLeft => "bracketleft",
        Code::BracketRight => "bracketright",
        Code::Backslash => "backslash",
        Code::Semicolon => "semicolon",
        Code::Quote => "apostrophe",
        Code::Backquote => "grave",
        Code::Comma => "comma",
        Code::Period => "period",
        Code::Slash => "slash",
        _ => return None,
    };
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(name: &str, value: &str) -> Action {
        let key = value.parse::<Shortcut>().unwrap();
        let trigger = trigger(key.mods, key.key).unwrap();
        Action {
            name: name.into(),
            id: action_id(name, &trigger),
            key,
            trigger,
            description: "Test",
            changed: Arc::new(|_| {}),
            callback: Arc::new(|_| {}),
        }
    }

    #[test]
    fn upgrade_preserves_matching_keys_but_replaces_a_stale_quick_binding() {
        let mut actions = [
            action("main", "Control+Alt+Shift+E"),
            action("quick_paste", "Alt+E"),
        ];
        let old = [
            ("main".into(), "Ctrl+Alt+Shift+E".into()),
            ("quick_paste".into(), "Ctrl+Shift+E".into()),
        ];
        restore_ids(&mut actions, &old);
        assert_eq!(actions[0].id, "main");
        assert_eq!(actions[1].id, "quick_paste__ALT_e");
        assert_eq!(assignments(&actions, &old).len(), 1);
        let mut both = old.to_vec();
        both.push((actions[1].id.clone(), "Alt+E".into()));
        assert_eq!(assignments(&actions, &both)[&actions[1].key], "Alt+E");
        assert_eq!(
            actions[1].variant().child_value(0).str(),
            Some("quick_paste__ALT_e")
        );
        assert_eq!(actions[1].id, action("quick_paste", "Alt+KeyE").id);
    }

    #[test]
    fn partial_denial_and_system_reassignment_are_per_action() {
        let actions = [
            action("main", "Ctrl+Shift+V"),
            action("quick_paste", "Alt+E"),
            action("translate_selection", "Alt+T"),
            action("plugin_test", "Ctrl+Alt+X"),
        ];
        let result = assignments(
            &actions,
            &[
                (actions[0].id.clone(), "Ctrl+Shift+V".into()),
                (actions[1].id.clone(), " ".into()),
                (actions[3].id.clone(), "Meta+X".into()),
            ],
        );
        assert_eq!(result.len(), 2);
        assert_eq!(result[&actions[3].key], "Meta+X");
        assert!(!result.contains_key(&actions[1].key));
        assert!(!result.contains_key(&actions[2].key));
    }

    #[test]
    fn converts_triggers() {
        let mods = Modifiers::CONTROL | Modifiers::SHIFT;
        assert_eq!(trigger(mods, Code::KeyV).unwrap(), "CTRL+SHIFT+v");
        assert_eq!(trigger(Modifiers::ALT, Code::Digit7).unwrap(), "ALT+7");
        assert_eq!(trigger(Modifiers::SUPER, Code::F12).unwrap(), "LOGO+F12");
        assert_eq!(trigger(Modifiers::empty(), Code::Space).unwrap(), "space");
        assert_eq!(
            trigger(Modifiers::CONTROL, Code::BracketLeft).unwrap(),
            "CTRL+bracketleft"
        );
        assert!(trigger(Modifiers::CONTROL, Code::NumLock).is_err());
        assert!(trigger(Modifiers::CAPS_LOCK, Code::KeyA).is_err());
    }

    #[test]
    fn builds_paths_and_unique_tokens() {
        assert_eq!(sender_part(":1.42"), "1_42");
        assert_eq!(
            handle_path("request", "1_42", "t"),
            "/org/freedesktop/portal/desktop/request/1_42/t"
        );
        assert_ne!(token("req"), token("req"));
    }

    #[test]
    fn adds_handle_token_to_last_dict() {
        let params = tuple(["x".to_variant(), dict(&[("types", 1u32.to_variant())])]);
        let out = with_handle_token(&params, "tok");
        assert_eq!(out.child_value(0).str(), Some("x"));
        let options = glib::VariantDict::new(Some(&out.child_value(1)));
        assert_eq!(
            options.lookup_value("handle_token", None).unwrap().str(),
            Some("tok")
        );
        assert_eq!(
            options.lookup_value("types", None).unwrap().get::<u32>(),
            Some(1)
        );
    }

    #[test]
    fn parses_responses() {
        let shortcut = tuple([
            "main".to_variant(),
            dict(&[("trigger_description", "Ctrl+V".to_variant())]),
        ]);
        let list = glib::Variant::array_from_iter_with_type(
            glib::VariantTy::new("(sa{sv})").unwrap(),
            [shortcut],
        );
        let ok = tuple([
            0u32.to_variant(),
            dict(&[("session_handle", "/a/b".to_variant()), ("shortcuts", list)]),
        ]);
        assert_eq!(
            parse_reply(&ok),
            Some(Reply {
                session: Some("/a/b".into()),
                uri: None,
                shortcuts: vec![("main".into(), "Ctrl+V".into())],
            })
        );
        let denied = tuple([1u32.to_variant(), dict(&[])]);
        assert_eq!(parse_reply(&denied), None);
    }
}
