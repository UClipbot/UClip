//! Screen and translation gestures own native shortcuts. Item actions require the main list.
use super::{
    registry::{Installation, Registry},
    Error, Host,
};
use crate::{desktop, quick_paste::QuickPasteState, AppState};
use std::collections::BTreeMap;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState};
use uclip_core::{KeyBindings, KeyChord};

pub(super) type Bindings = BTreeMap<String, Shortcut>;

const PRIMARY: Modifiers = if cfg!(target_os = "macos") {
    Modifiers::SUPER
} else {
    Modifiers::CONTROL
};

fn native(key: &KeyChord) -> Option<Shortcut> {
    let mut mods = Modifiers::empty();
    mods.set(PRIMARY, key.primary);
    mods.set(Modifiers::ALT, key.alt);
    mods.set(Modifiers::SHIFT, key.shift);
    Some(Shortcut::new(Some(mods), key.code.parse().ok()?))
}

fn item(key: &KeyChord) -> Result<Shortcut, Error> {
    if !(key.primary || key.alt)
        || !matches!(
            key.code.as_bytes(),
            [b'K', b'e', b'y', b'A'..=b'Z'] | [b'D', b'i', b'g', b'i', b't', b'0'..=b'9']
        )
    {
        return Err(Error::Invalid);
    }
    native(key).ok_or(Error::Invalid)
}

fn screen(value: &str) -> Result<Shortcut, Error> {
    if value.len() > 96 {
        return Err(Error::Invalid);
    }
    desktop::parse_shortcut(value).map_err(|_| Error::Invalid)
}

fn protected(key: Shortcut) -> bool {
    (key.mods.contains(PRIMARY)
        && matches!(
            key.key,
            Code::KeyA
                | Code::KeyC
                | Code::KeyV
                | Code::KeyX
                | Code::KeyZ
                | Code::KeyY
                | Code::KeyQ
                | Code::KeyW
                | Code::KeyH
                | Code::Backspace
                | Code::Delete
        ))
        || (key.mods.contains(Modifiers::ALT) && key.key == Code::F4)
}

fn window_keys(keys: &KeyBindings) -> impl Iterator<Item = Shortcut> + '_ {
    [
        &keys.search,
        &keys.settings,
        &keys.copy,
        &keys.preview,
        &keys.remove,
        &keys.up,
        &keys.down,
        &keys.dismiss,
    ]
    .into_iter()
    .filter_map(native)
}

fn assigned<'a>(registry: &'a Registry, except: &'a str) -> impl Iterator<Item = Shortcut> + 'a {
    registry
        .installed
        .iter()
        .filter(move |(id, entry)| entry.enabled && id.as_str() != except)
        .flat_map(|(_, entry)| {
            [
                entry.item_shortcut.as_ref().and_then(native),
                entry
                    .screen_shortcut
                    .as_deref()
                    .and_then(|s| screen(s).ok()),
            ]
        })
        .flatten()
}

pub(crate) fn reserved(app: &AppHandle, next: Shortcut) -> bool {
    app.state::<Host>()
        .snapshot()
        .is_ok_and(|r| assigned(&r, "").any(|key| key == next))
}

pub(crate) fn conflicts_window_key(keys: &KeyBindings, key: Shortcut) -> bool {
    protected(key) || window_keys(keys).any(|k| k == key)
}

pub(crate) fn window_conflict(app: &AppHandle, keys: &KeyBindings) -> bool {
    crate::translation::binding(app).is_some_and(|key| window_keys(keys).any(|k| k == key))
        || app
            .state::<Host>()
            .snapshot()
            .is_ok_and(|r| assigned(&r, "").any(|key| window_keys(keys).any(|k| key == k)))
}

pub(super) fn validate(
    app: &AppHandle,
    registry: &Registry,
    id: &str,
    entry: &Installation,
    keys: &KeyBindings,
) -> Result<(), Error> {
    let local = entry.item_shortcut.as_ref().map(item).transpose()?;
    let global = entry.screen_shortcut.as_deref().map(screen).transpose()?;
    if !entry.enabled {
        return Ok(());
    }
    let main = app
        .state::<desktop::DesktopState>()
        .preferences()
        .and_then(|p| desktop::parse_shortcut(&p.shortcut).ok());
    let quick = app.state::<QuickPasteState>().binding();
    if (local.is_some() && local == global)
        || [local, global].into_iter().flatten().any(|k| {
            protected(k)
                || main == Some(k)
                || quick == Some(k)
                || crate::translation::binding(app) == Some(k)
                || crate::tools::reserved(app, k)
                || window_keys(keys)
                    .chain(assigned(registry, id))
                    .any(|other| k == other)
        })
    {
        return Err(Error::Conflict);
    }
    Ok(())
}

fn pressed(app: &AppHandle, key: &Shortcut, state: ShortcutState) {
    if state != ShortcutState::Pressed || desktop::forward_shortcut_to_recorder(app, key) {
        return;
    }
    let host = app.state::<Host>();
    let Some(id) = host
        .bindings
        .lock()
        .ok()
        .and_then(|b| b.iter().find(|(_, v)| *v == key).map(|(k, _)| k.clone()))
    else {
        return;
    };
    let Ok(snapshot) = host.snapshot() else {
        return;
    };
    if let Some(entry) = snapshot.installed.get(&id).filter(|e| {
        e.enabled
            && e.package.manifest.allows_screen_shortcut()
            && e.screen_shortcut
                .as_deref()
                .and_then(|s| screen(s).ok())
                .as_ref()
                == Some(key)
    }) {
        let _ = app.emit_to(
            "main",
            "plugin-screen",
            serde_json::json!({"id":id,"digest":entry.package.digest()}),
        );
    }
}

#[cfg(target_os = "linux")]
pub(crate) fn lost(app: &AppHandle, id: &str, shortcut: Shortcut) {
    let host = app.state::<Host>();
    if let Ok(mut bindings) = host.bindings.lock() {
        if bindings.get(id) == Some(&shortcut) {
            bindings.remove(id);
            drop(bindings);
            let _ = app.emit("plugins-changed", ());
        }
    };
}

// Register before committing. Neither OS registration nor portal dialogs may hold a host lock.
pub(super) fn commit(app: &AppHandle, host: &Host, id: &str, next: Registry) -> Result<(), Error> {
    let old = host
        .bindings
        .lock()
        .map_err(|_| Error::Storage)?
        .get(id)
        .copied();
    let new = next
        .installed
        .get(id)
        .filter(|e| e.enabled && e.package.manifest.allows_screen_shortcut())
        .and_then(|e| e.screen_shortcut.as_deref())
        .map(screen)
        .transpose()?;
    if let Some(key) = new.filter(|_| new != old) {
        desktop::bind_shortcut(app, key, desktop::Binding::Plugin(id.into()), pressed)?;
    }
    if let Err(error) = next.persist() {
        if let Some(key) = new.filter(|_| new != old) {
            let _ = desktop::unbind_shortcut(app, key);
        }
        return Err(error);
    }
    *host.registry.lock().map_err(|_| Error::Storage)? = Ok(next);
    if new != old {
        let mut bindings = host.bindings.lock().map_err(|_| Error::Storage)?;
        bindings.remove(id);
        if let Some(key) = new {
            bindings.insert(id.into(), key);
        }
        drop(bindings);
        if let Some(key) = old {
            let _ = desktop::unbind_shortcut(app, key);
        }
    }
    Ok(())
}

pub(crate) async fn restore(app: &AppHandle) {
    let desktop = app.state::<desktop::DesktopState>();
    let Ok(_guard) = crate::commands::DesktopMutation::reserve(&desktop.updating) else {
        return;
    };
    let state = app.state::<AppState>();
    let Ok(core) = &state.core else {
        return;
    };
    let Ok(keys) = core.keyboard_bindings().await else {
        return;
    };
    let handle = app.clone();
    let _ = super::worker(move || {
        let host = handle.state::<Host>();
        let registry = host.snapshot()?;
        for (id, entry) in &registry.installed {
            if !entry.enabled || !entry.package.manifest.allows_screen_shortcut() {
                continue;
            }
            let Some(key) = entry
                .screen_shortcut
                .as_deref()
                .and_then(|s| screen(s).ok())
            else {
                continue;
            };
            if validate(&handle, &registry, id, entry, &keys.bindings).is_ok()
                && desktop::bind_shortcut(
                    &handle,
                    key,
                    desktop::Binding::Plugin(id.clone()),
                    pressed,
                )
                .is_ok()
            {
                host.bindings
                    .lock()
                    .map_err(|_| Error::Storage)?
                    .insert(id.clone(), key);
            }
        }
        if registry.active_translation_digest().is_some() {
            crate::translation::restore(&handle, &keys.bindings);
        }
        Ok(())
    })
    .await;
    let _ = app.emit("plugins-changed", ());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_window_and_global_spellings() {
        let mut key = KeyBindings::default().search;
        assert_eq!(item(&key).unwrap(), screen("CommandOrControl+F").unwrap());
        key.code = "Digit5".into();
        key.shift = true;
        assert_eq!(
            item(&key).unwrap(),
            screen("CommandOrControl+Shift+5").unwrap()
        );
        key.primary = false;
        assert_eq!(item(&key), Err(Error::Invalid));
        assert!(protected(screen("CommandOrControl+C").unwrap()));
        assert!(protected(screen("Alt+F4").unwrap()));
        assert_eq!(screen("Shift+K"), Err(Error::Invalid));
    }
}
