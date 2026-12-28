//! Local plugin packages and explicit device grants. Never turn a manifest ID into a path.
use super::{engine, market, ActionInput, InputKind, OutputKind, PluginError as Error};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};
use uclip_core::KeyChord;

const OCR_MANIFEST: &[u8] = include_bytes!("../../plugin-market/ocr.json");
pub(super) const OCR_PLUGIN_ID: &str = "app.uclip.ocr";
const CATALOG: &[u8] = include_bytes!("../../plugin-market/index.json");
pub(crate) const TRANSLATE_PLUGIN_ID: &str = "app.uclip.translate";
const MAX_STATE: usize = 16 * 1024 * 1024;
pub(super) const MAX_MODULE: usize = 1024 * 1024;
pub(super) const MAX_PACKAGES: usize = 32;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Label {
    zh: String,
    en: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Action {
    pub id: String,
    name: Label,
    #[serde(
        default,
        deserialize_with = "action_input",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<ActionInput>,
    pub output: OutputKind,
}

// Missing in v1, required in v2. Explicit null is invalid in either version.
fn action_input<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ActionInput>, D::Error> {
    ActionInput::deserialize(deserializer).map(Some)
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    pub api_version: u32,
    pub id: String,
    version: String,
    author: String,
    name: Label,
    description: Label,
    pub input: InputKind,
    pub actions: Vec<Action>,
}

impl Manifest {
    pub(super) fn allows_screen_shortcut(&self) -> bool {
        self.api_version == 1 && self.input == InputKind::Image
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Package {
    pub manifest: Manifest,
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    wasm: Option<String>,
}

fn valid_id(id: &str) -> bool {
    (1..=96).contains(&id.len())
        && id.split('.').all(|part| {
            part.starts_with(|c: char| c.is_ascii_lowercase())
                && part
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}

fn valid_text(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && !text.chars().any(|c| {
            c.is_control() || matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

impl Label {
    fn valid(&self, max: usize) -> bool {
        valid_text(&self.zh, max) && valid_text(&self.en, max)
    }
}

impl Package {
    // This built-in capability is shipped by the host. No imported or
    // downloaded package can supply native code or choose a local command.
    fn native_ocr() -> Result<Self, Error> {
        Ok(Self {
            manifest: serde_json::from_slice(OCR_MANIFEST).map_err(|_| Error::Invalid)?,
            sha256: format!("{:x}", Sha256::digest(OCR_MANIFEST)),
            wasm: None,
        })
    }

    pub(super) fn is_native_ocr(&self) -> bool {
        self.wasm.is_none() && self.manifest.id == OCR_PLUGIN_ID
    }

    pub fn bytes(&self) -> Result<Vec<u8>, Error> {
        let bytes = STANDARD
            .decode(self.wasm.as_ref().ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        if bytes.len() > MAX_MODULE {
            return Err(Error::Limit);
        }
        if self.sha256 != format!("{:x}", Sha256::digest(&bytes)) {
            return Err(Error::Invalid);
        }
        Ok(bytes)
    }

    pub(super) fn validate(&self) -> Result<(), Error> {
        self.manifest.validate()?;
        if self.is_native_ocr() {
            if self.digest() != Self::native_ocr()?.digest() {
                return Err(Error::Invalid);
            }
        } else {
            self.bytes()?;
        }
        Ok(())
    }

    pub fn digest(&self) -> String {
        self.manifest.digest(&self.sha256)
    }
}

impl Manifest {
    pub(super) fn validate(&self) -> Result<(), Error> {
        let m = self;
        let mut ids = BTreeSet::new();
        let version_valid = match m.api_version {
            1 => {
                matches!(m.input, InputKind::Text | InputKind::Image)
                    && m.actions.iter().all(|a| {
                        a.input.is_none()
                            && matches!(a.output, OutputKind::Text | OutputKind::Image)
                    })
            }
            2 => {
                m.input == InputKind::Item
                    && m.actions.iter().all(|a| {
                        matches!(
                            (a.input, a.output),
                            (
                                Some(ActionInput::Item | ActionInput::Text),
                                OutputKind::Text | OutputKind::Bytes
                            ) | (Some(ActionInput::Image), OutputKind::Bytes)
                        )
                    })
            }
            _ => false,
        };
        if !version_valid
            || !valid_id(&m.id)
            || !m.id.contains('.')
            || m.version.len() > 40
            || semver::Version::parse(&m.version).is_err()
            || !valid_text(&m.author, 120)
            || !m.name.valid(160)
            || !m.description.valid(800)
            || !(1..=12).contains(&m.actions.len())
            || !m
                .actions
                .iter()
                .all(|a| valid_id(&a.id) && a.name.valid(120) && ids.insert(&a.id))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    // The user reviews the manifest as well as the executable. Bind both to the request.
    pub(super) fn digest(&self, sha256: &str) -> String {
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(self).expect("manifest contains only JSON data"));
        hash.update(sha256.as_bytes());
        format!("{:x}", hash.finalize())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema: u32,
    packages: Vec<Package>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Installation {
    pub package: Arc<Package>,
    #[serde(default)]
    bundled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    release: Option<String>,
    pub enabled: bool,
    pub item_shortcut: Option<KeyChord>,
    pub screen_shortcut: Option<String>,
}

impl Installation {
    fn preserve_settings(&mut self, current: &Self) {
        self.enabled = current.enabled;
        if current.package.manifest.api_version == self.package.manifest.api_version
            && current.package.manifest.input == self.package.manifest.input
            && current.package.manifest.actions[0].id == self.package.manifest.actions[0].id
            && current.package.manifest.actions[0].input == self.package.manifest.actions[0].input
        {
            self.item_shortcut.clone_from(&current.item_shortcut);
            self.screen_shortcut.clone_from(&current.screen_shortcut);
        }
    }

    fn install(package: Arc<Package>, bundled: bool) -> Result<Self, Error> {
        if package.is_native_ocr() {
            if !bundled {
                return Err(Error::Restricted);
            }
            package.validate()?;
        } else {
            engine::validate(&package.bytes()?)?;
        }
        Ok(Self {
            package,
            bundled,
            release: None,
            enabled: true,
            item_shortcut: None,
            screen_shortcut: None,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginInfo {
    manifest: Manifest,
    digest: String,
    installed: bool,
    enabled: bool,
    bundled: bool,
    update: Option<Manifest>,
    release: Option<String>,
    offer: Option<market::Offer>,
    item_shortcut: Option<KeyChord>,
    screen_shortcut: Option<String>,
    pub(super) screen_available: bool,
    translation_available: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MenuPlugin {
    manifest: Manifest,
    digest: String,
    bundled: bool,
    item_shortcut: Option<KeyChord>,
    installed: bool,
    enabled: bool,
    translation_available: bool,
}

impl PluginInfo {
    fn from_package(package: &Package, bundled: bool) -> Self {
        Self::available(package.manifest.clone(), package.digest(), bundled)
    }

    fn available(manifest: Manifest, digest: String, bundled: bool) -> Self {
        Self {
            manifest,
            digest,
            release: None,
            offer: None,
            installed: false,
            enabled: false,
            bundled,
            update: None,
            item_shortcut: None,
            screen_shortcut: None,
            screen_available: false,
            translation_available: false,
        }
    }

    pub(super) fn id(&self) -> &str {
        &self.manifest.id
    }

    #[cfg(test)]
    pub(super) fn digest_for_test(&self) -> &str {
        &self.digest
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Change {
    Install,
    Update,
    Import,
    Enable,
    Disable,
    Uninstall,
}

type Entries = BTreeMap<String, Installation>;

#[derive(Clone)]
pub(super) struct Registry {
    path: PathBuf,
    bundled: BTreeMap<String, Arc<Package>>,
    pub installed: Entries,
    pending: Option<Arc<Package>>,
    pub market: Option<Arc<market::Catalog>>,
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>, Error> {
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Storage)?;
    if !meta.is_file() {
        return Err(Error::Invalid);
    }
    let mut data = Vec::new();
    File::open(path)
        .and_then(|f| f.take(max as u64 + 1).read_to_end(&mut data))
        .map_err(|_| Error::Storage)?;
    if data.len() > max {
        return Err(Error::Limit);
    }
    Ok(data)
}

impl Registry {
    pub(super) fn v1_profile(&self, package: &Package, action: &Action) -> engine::V1Profile {
        use engine::V1Profile;
        let id = package.manifest.id.as_str();
        let profile = match (id, action.id.as_str()) {
            ("app.uclip.clip-item-encode", "qr") => V1Profile::QrEncoder,
            ("app.uclip.qr-scanner", "scan") => V1Profile::QrScanner,
            _ => return V1Profile::Standard,
        };
        // Only the exact bundled manifest and module qualify, including after restart.
        if self.allows_transform(id, &package.digest(), &action.id) {
            profile
        } else {
            V1Profile::Standard
        }
    }

    pub(super) fn allows_transform(&self, id: &str, digest: &str, action: &str) -> bool {
        self.entry(id, digest).is_ok_and(|entry| {
            entry.enabled
                && entry.bundled
                && self
                    .bundled
                    .get(id)
                    .is_some_and(|package| package.digest() == digest)
                && entry
                    .package
                    .manifest
                    .actions
                    .iter()
                    .any(|a| a.id == action)
        })
    }

    pub(super) fn active_translation_digest(&self) -> Option<String> {
        let package = &self.installed.get(TRANSLATE_PLUGIN_ID)?.package;
        let meta = &package.manifest;
        let digest = package.digest();
        (meta.api_version == 1
            && meta.input == InputKind::Text
            && meta.actions.first()?.id == "auto"
            && meta.actions.iter().all(|a| a.output == OutputKind::Text)
            && self.allows_transform(TRANSLATE_PLUGIN_ID, &digest, "auto"))
        .then_some(digest)
    }

    pub fn open(dir: &Path) -> Result<Self, Error> {
        let path = dir.join("plugins.json");
        let mut catalog: Catalog = serde_json::from_slice(CATALOG).map_err(|_| Error::Invalid)?;
        catalog.packages.push(Package::native_ocr()?);
        if catalog.schema != 1 || catalog.packages.len() > MAX_PACKAGES {
            return Err(Error::Invalid);
        }
        let mut bundled = BTreeMap::new();
        for package in catalog.packages {
            package.validate()?;
            let id = package.manifest.id.clone();
            if bundled.insert(id, Arc::new(package)).is_some() {
                return Err(Error::Invalid);
            }
        }
        let mut installed: Entries = if path.try_exists().map_err(|_| Error::Storage)? {
            serde_json::from_slice(&read(&path, MAX_STATE)?).map_err(|_| Error::Storage)?
        } else {
            Entries::new()
        };
        if installed.len() > MAX_PACKAGES {
            return Err(Error::Limit);
        }
        // Native handlers only exist in the current build. An older grant must
        // neither enable a changed handler nor prevent other plugins loading.
        if installed.get(OCR_PLUGIN_ID).is_some_and(|entry| {
            entry.package.is_native_ocr()
                && entry.package.digest() != bundled[OCR_PLUGIN_ID].digest()
        }) {
            installed.remove(OCR_PLUGIN_ID);
        }
        for (id, entry) in &mut installed {
            entry.package.validate()?;
            // A future catalog can introduce an ID already used by a local package.
            // Only recover missing provenance when the entire reviewed package matches.
            if let Some(official) = bundled.get(id) {
                entry.bundled |= entry.package.digest() == official.digest();
            }
            if *id != entry.package.manifest.id
                || entry.screen_shortcut.is_some()
                    && !entry.package.manifest.allows_screen_shortcut()
            {
                return Err(Error::Invalid);
            }
        }
        Ok(Self {
            path,
            bundled,
            installed,
            pending: None,
            market: None,
        })
    }

    pub(super) fn menu_plugins(&self) -> Vec<MenuPlugin> {
        let active_translation = self.active_translation_digest();
        self.installed
            .values()
            .filter(|entry| entry.enabled)
            .map(|entry| {
                let digest = entry.package.digest();
                MenuPlugin {
                    manifest: entry.package.manifest.clone(),
                    translation_available: entry.package.manifest.id == TRANSLATE_PLUGIN_ID
                        && active_translation.as_deref() == Some(digest.as_str()),
                    digest,
                    bundled: entry.bundled,
                    item_shortcut: entry.item_shortcut.clone(),
                    installed: true,
                    enabled: entry.enabled,
                }
            })
            .collect()
    }

    pub fn list(&self) -> Vec<PluginInfo> {
        let active_translation = self.active_translation_digest();
        let mut ids: BTreeSet<_> = self.bundled.keys().chain(self.installed.keys()).collect();
        if let Some(market) = &self.market {
            ids.extend(market.offers.keys());
        }
        ids.into_iter()
            .map(|id| {
                let installed = self.installed.get(id);
                let offer = self.offer(id).cloned();
                let mut info = if let Some(entry) = installed {
                    let mut info = PluginInfo::from_package(&entry.package, entry.bundled);
                    info.installed = true;
                    info.enabled = entry.enabled;
                    info.release.clone_from(&entry.release);
                    info.item_shortcut.clone_from(&entry.item_shortcut);
                    info.screen_shortcut.clone_from(&entry.screen_shortcut);
                    info.update = self.update(id).map(|next| next.manifest.clone());
                    info
                } else if let Some(package) = self.bundled.get(id) {
                    PluginInfo::from_package(package, true)
                } else {
                    let item = offer.as_ref().expect("ID came from verified catalog");
                    PluginInfo::available(item.manifest.clone(), item.digest.clone(), false)
                };
                info.offer = offer;
                info.translation_available = id == TRANSLATE_PLUGIN_ID
                    && active_translation.as_deref() == Some(info.digest.as_str());
                info
            })
            .collect()
    }

    // Local imports never opt into a publisher's update stream, even on ID collisions.
    fn offer(&self, id: &str) -> Option<&market::Offer> {
        if id == OCR_PLUGIN_ID {
            return None;
        }
        let offer = self.market.as_ref()?.offers.get(id)?;
        let installed = self.installed.get(id);
        if installed.is_some_and(|entry| !entry.bundled && entry.release.is_none()) {
            return None;
        }
        let candidate = semver::Version::parse(&offer.manifest.version).ok()?;
        for package in [self.bundled.get(id), installed.map(|entry| &entry.package)]
            .into_iter()
            .flatten()
        {
            let current = semver::Version::parse(&package.manifest.version).ok()?;
            if !candidate.cmp_precedence(&current).is_gt() {
                return None;
            }
        }
        Some(offer)
    }

    pub(super) fn reviewed_offer(
        &self,
        id: &str,
        digest: &str,
        current: Option<&str>,
    ) -> Result<&market::Offer, Error> {
        if self
            .installed
            .get(id)
            .map(|entry| entry.package.digest())
            .as_deref()
            != current
        {
            return Err(Error::Changed);
        }
        self.offer(id)
            .filter(|offer| offer.digest == digest)
            .ok_or(Error::Changed)
    }

    pub(super) fn install_release(
        &mut self,
        id: &str,
        package: Package,
        current: Option<&str>,
    ) -> Result<(), Error> {
        let offer = self.reviewed_offer(id, &package.digest(), current)?;
        if current.is_none() && self.installed.len() >= MAX_PACKAGES {
            return Err(Error::Limit);
        }
        let mut next = Installation::install(Arc::new(package), false)?;
        next.release = Some(offer.tag.clone());
        if let Some(entry) = self.installed.get(id) {
            next.preserve_settings(entry);
        }
        self.installed.insert(id.to_owned(), next);
        Ok(())
    }

    fn update(&self, id: &str) -> Option<&Arc<Package>> {
        let installed = self.installed.get(id)?;
        if !installed.bundled && installed.release.is_none() {
            return None;
        }
        let current = &installed.package;
        let next = self.bundled.get(id)?;
        (semver::Version::parse(&next.manifest.version).ok()?
            > semver::Version::parse(&current.manifest.version).ok()?)
        .then_some(next)
    }

    pub fn inspect(&mut self, path: &Path) -> Result<PluginInfo, Error> {
        self.pending = None;
        let package: Package =
            serde_json::from_slice(&read(path, 2 * MAX_MODULE)?).map_err(|_| Error::Invalid)?;
        package.validate()?;
        let id = &package.manifest.id;
        if self.bundled.contains_key(id)
            || self.installed.contains_key(id)
            || self.offer(id).is_some()
        {
            return Err(Error::Conflict);
        }
        engine::validate(&package.bytes()?)?;
        let info = PluginInfo::from_package(&package, false);
        self.pending = Some(Arc::new(package));
        Ok(info)
    }

    pub fn entry(&self, id: &str, digest: &str) -> Result<&Installation, Error> {
        self.installed
            .get(id)
            .filter(|e| e.package.digest() == digest)
            .ok_or(Error::Changed)
    }

    pub fn change(&mut self, id: &str, digest: &str, op: Change) -> Result<(), Error> {
        let installed = match op {
            Change::Install | Change::Import => {
                if self.installed.len() >= MAX_PACKAGES {
                    return Err(Error::Limit);
                }
                if self.installed.contains_key(id) {
                    return Err(Error::Changed);
                }
                let package = match op {
                    Change::Import if self.offer(id).is_some() => return Err(Error::Conflict),
                    Change::Import => self.pending.take(),
                    _ => self.bundled.get(id).cloned(),
                }
                .filter(|p| p.manifest.id == id && p.digest() == digest)
                .ok_or(Error::Changed)?;
                Installation::install(package, matches!(op, Change::Install))?
            }
            Change::Update => {
                let current = self.entry(id, digest)?;
                let next = self.update(id).ok_or(Error::Changed)?;
                let mut updated = Installation::install(next.clone(), true)?;
                updated.preserve_settings(current);
                updated
            }
            Change::Uninstall => {
                self.entry(id, digest)?;
                self.installed.remove(id);
                return Ok(());
            }
            Change::Enable | Change::Disable => {
                let mut entry = self.entry(id, digest)?.clone();
                entry.enabled = matches!(op, Change::Enable);
                entry
            }
        };
        self.installed.insert(id.to_owned(), installed);
        Ok(())
    }

    pub fn persist(&self) -> Result<(), Error> {
        let data = serde_json::to_vec(&self.installed).map_err(|_| Error::Storage)?;
        if data.len() > MAX_STATE {
            return Err(Error::Limit);
        }
        let dir = self.path.parent().ok_or(Error::Storage)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| Error::Storage)?;
        temp.write_all(&data)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| Error::Storage)?;
        temp.persist(&self.path).map_err(|_| Error::Storage)?;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn bundled_package_for_test(&self, id: &str) -> &Package {
        &self.bundled[id]
    }

    #[cfg(test)]
    pub(super) fn install_forged_for_test(&mut self, id: &str, package: Package) {
        self.installed.insert(
            id.to_owned(),
            Installation {
                package: Arc::new(package),
                bundled: false,
                release: None,
                enabled: true,
                item_shortcut: None,
                screen_shortcut: None,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::{execute_package, Content};
    use uclip_core::ClipPayload;

    const ENCODER: &str = "app.uclip.clip-item-encode";
    const SCANNER: &str = "app.uclip.qr-scanner";

    #[test]
    fn qr_profile_requires_the_bundled_module_even_with_the_same_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        for id in [ENCODER, SCANNER] {
            let digest = registry.bundled[id].digest();
            registry.change(id, &digest, Change::Install).unwrap();
            let other = &registry.bundled["app.uclip.redact"];
            let package = Arc::new(Package {
                manifest: registry.bundled[id].manifest.clone(),
                wasm: other.wasm.clone(),
                sha256: other.sha256.clone(),
            });
            package.validate().unwrap();
            registry.installed.get_mut(id).unwrap().package = package.clone();
            assert_eq!(
                registry.v1_profile(&package, &package.manifest.actions[0]),
                engine::V1Profile::Standard
            );
        }
    }

    #[test]
    fn bundled_qr_round_trips_a_full_byte_mode_symbol_without_truncation() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        for id in [ENCODER, SCANNER] {
            let digest = registry.bundled[id].digest();
            registry.change(id, &digest, Change::Install).unwrap();
        }
        registry.persist().unwrap();
        let registry = Registry::open(dir.path()).unwrap();
        let encoder = &registry.installed[ENCODER].package;
        let scanner = &registry.installed[SCANNER].package;
        // Version 40-L holds 2953 bytes in byte mode. Keep the Unicode and
        // trailing whitespace at the end so a shortened result cannot pass.
        let suffix = "中文🌍\r\n  ";
        let text = "x".repeat(2953 - suffix.len()) + suffix;
        let encode = |input| execute_package(&registry, encoder, 0, ClipPayload::Text(input));
        let (Content::Legacy(image), _, _) = encode(text.clone()).unwrap() else {
            panic!("expected an image");
        };
        let (_, _, decoded) = execute_package(&registry, scanner, 0, image).unwrap();
        assert_eq!(decoded, text);
        assert_eq!(encode(text + "x"), Err(Error::Limit));
    }

    #[test]
    fn changed_native_ocr_requires_a_new_grant_without_breaking_other_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let ocr = registry.bundled[OCR_PLUGIN_ID].digest();
        let scanner = registry.bundled[SCANNER].digest();
        registry.change(SCANNER, &scanner, Change::Install).unwrap();
        registry
            .change(OCR_PLUGIN_ID, &ocr, Change::Install)
            .unwrap();
        let mut old = Package::native_ocr().unwrap();
        old.manifest.version = "0.9.0".into();
        registry.installed.get_mut(OCR_PLUGIN_ID).unwrap().package = Arc::new(old);
        registry.persist().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        assert!(registry.entry(SCANNER, &scanner).unwrap().enabled);
        assert!(!registry.allows_transform(OCR_PLUGIN_ID, &ocr, "recognize"));
        registry
            .change(OCR_PLUGIN_ID, &ocr, Change::Install)
            .unwrap();
        assert!(registry.allows_transform(OCR_PLUGIN_ID, &ocr, "recognize"));
    }

    #[test]
    fn bundled_plugins_round_trip_in_host_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        for info in registry.list() {
            assert!(!info.installed);
            assert_eq!(
                registry.change(info.id(), "other", Change::Install),
                Err(Error::Changed)
            );
            registry
                .change(info.id(), &info.digest, Change::Install)
                .unwrap();
        }
        let scan = registry.installed.get_mut(SCANNER).unwrap();
        scan.screen_shortcut = Some("Alt+Shift+S".into());
        let digest = scan.package.digest();
        registry.persist().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        assert_eq!(
            registry
                .entry(SCANNER, &digest)
                .unwrap()
                .screen_shortcut
                .as_deref(),
            Some("Alt+Shift+S")
        );
        let text = "选中的文本\n世界 🌍  ";
        let encoder = registry.installed[ENCODER].package.bytes().unwrap();
        let scanner = registry.installed[SCANNER].package.bytes().unwrap();
        let qr = engine::run(
            &encoder,
            0,
            ClipPayload::Text(text.into()),
            OutputKind::Image,
        )
        .unwrap();
        let result = engine::run(&scanner, 0, qr, OutputKind::Text).unwrap();
        assert!(matches!(result,ClipPayload::Text(s) if s==text));
        registry.change(SCANNER, &digest, Change::Disable).unwrap();
        assert!(!registry.entry(SCANNER, &digest).unwrap().enabled);
        registry.change(SCANNER, &digest, Change::Enable).unwrap();
        assert!(registry.entry(SCANNER, &digest).unwrap().enabled);
        registry
            .change(SCANNER, &digest, Change::Uninstall)
            .unwrap();
        registry.persist().unwrap();
        assert!(!Registry::open(dir.path())
            .unwrap()
            .installed
            .contains_key(SCANNER));
    }

    #[test]
    fn update_requires_the_current_digest_and_preserves_compatible_settings() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let digest = registry.bundled[SCANNER].digest();
        registry.change(SCANNER, &digest, Change::Install).unwrap();
        let entry = registry.installed.get_mut(SCANNER).unwrap();
        entry.enabled = false;
        entry.screen_shortcut = Some("Alt+Shift+R".into());
        let newer = |version: &str, action: &str, registry: &mut Registry| {
            let mut data = serde_json::to_value(&registry.bundled[SCANNER]).unwrap();
            data["manifest"]["version"] = version.into();
            data["manifest"]["actions"][0]["id"] = action.into();
            registry
                .bundled
                .insert(SCANNER.into(), serde_json::from_value(data).unwrap());
        };
        newer("1.2.0", "scan", &mut registry);
        assert!(registry
            .list()
            .iter()
            .any(|i| i.id() == SCANNER && i.update.is_some()));
        registry.change(SCANNER, &digest, Change::Update).unwrap();
        assert!(matches!(
            registry.entry(SCANNER, &digest),
            Err(Error::Changed)
        ));
        let entry = &registry.installed[SCANNER];
        assert!(!entry.enabled);
        assert_eq!(entry.screen_shortcut.as_deref(), Some("Alt+Shift+R"));
        let digest = entry.package.digest();
        newer("2.0.0", "different", &mut registry);
        registry.change(SCANNER, &digest, Change::Update).unwrap();
        assert!(registry.installed[SCANNER].screen_shortcut.is_none());
    }

    #[test]
    fn a_new_catalog_id_does_not_relabel_or_upgrade_a_local_install() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let mut doc = serde_json::to_value(registry.bundled.remove(ENCODER).unwrap()).unwrap();
        doc["manifest"]["version"] = "0.1.0".into();
        let path = dir.path().join("local.uclip-plugin");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let local = registry.inspect(&path).unwrap();
        registry
            .change(ENCODER, &local.digest, Change::Import)
            .unwrap();
        registry.persist().unwrap();

        let mut registry = Registry::open(dir.path()).unwrap();
        let info = registry
            .list()
            .into_iter()
            .find(|i| i.id() == ENCODER)
            .unwrap();
        assert!(info.installed && !info.bundled && info.update.is_none());
        assert_eq!(
            registry.change(ENCODER, &local.digest, Change::Update),
            Err(Error::Changed)
        );
        registry
            .change(ENCODER, &local.digest, Change::Uninstall)
            .unwrap();
        assert!(registry
            .list()
            .iter()
            .any(|i| i.id() == ENCODER && i.bundled && !i.installed));
    }

    #[test]
    fn import_pins_reviewed_bytes_and_rejects_collisions_and_tampering() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let path = dir.path().join("plugin.uclip-plugin");
        let mut doc = serde_json::to_value(&registry.bundled[ENCODER]).unwrap();
        let write =
            |p: &serde_json::Value| fs::write(&path, serde_json::to_vec(p).unwrap()).unwrap();
        write(&doc);
        assert!(matches!(registry.inspect(&path), Err(Error::Conflict)));
        doc["manifest"]["id"] = "org.example.plugin".into();
        write(&doc);
        let preview = registry.inspect(&path).unwrap();
        doc["sha256"] = "fake".into();
        write(&doc);
        registry
            .change(preview.id(), &preview.digest, Change::Import)
            .unwrap();
        assert!(
            registry
                .entry(preview.id(), &preview.digest)
                .unwrap()
                .enabled
        );
        assert!(matches!(registry.inspect(&path), Err(Error::Invalid)));
    }

    #[test]
    fn dense_text_fits_the_existing_execution_budget() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(dir.path()).unwrap();
        let numbers = registry.bundled["app.uclip.extract"].bytes().unwrap();
        let time = registry.bundled["app.uclip.timestamp"].bytes().unwrap();
        let redact = registry.bundled["app.uclip.redact"].bytes().unwrap();
        for (wasm, action, input, expected) in [
            (&numbers, 4, "1 ".repeat(65536), "1\n".repeat(65536)),
            (
                &time,
                0,
                "0\n".repeat(32768),
                "1970-01-01 08:00:00.000 +08:00\n".repeat(32768),
            ),
        ] {
            let result =
                engine::run_v2(wasm, action, ClipPayload::Text(input), OutputKind::Text).unwrap();
            let engine::ExecutionOutput::Text(result) = result else {
                panic!("expected text")
            };
            assert!(result == expected.trim_end());
        }
        let sample = "user@example.org 13812345678 ".repeat(2259);
        let redacted =
            engine::run(&redact, 0, ClipPayload::Text(sample), OutputKind::Text).unwrap();
        assert!(matches!(redacted,ClipPayload::Text(s) if s=="[EMAIL] [PHONE] ".repeat(2259)));
    }

    #[test]
    fn compressed_hd_input_has_enough_fuel_to_encode_jpeg() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(dir.path()).unwrap();
        let wasm = registry.bundled["app.uclip.image"].bytes().unwrap();
        let input = ClipPayload::Image {
            width: 1920,
            height: 1080,
            rgba: [190, 75, 153, 128].repeat(1920 * 1080),
        };
        let result = engine::run_v2(&wasm, 0, input, OutputKind::Bytes).unwrap();
        assert!(matches!(
            result,
            engine::ExecutionOutput::File {
                extension: "jpg",
                ..
            }
        ));
    }

    #[test]
    fn local_copy_respects_text_even_if_it_looks_like_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let id = "app.uclip.copy-file";
        let digest = registry.bundled[id].digest();
        let wasm = registry.bundled[id].bytes().unwrap();
        let text = "%PDF-1.7 is the file signature";
        assert_eq!(
            engine::run_v2(&wasm, 0, ClipPayload::Text(text.into()), OutputKind::Bytes),
            Ok(engine::ExecutionOutput::File {
                bytes: text.as_bytes().to_vec(),
                extension: "txt"
            })
        );
        assert!(!registry.allows_transform(id, &digest, "copy-file"));
        registry.change(id, &digest, Change::Install).unwrap();
        assert!(registry.allows_transform(id, &digest, "copy-file"));
        assert!(!registry.allows_transform(id, "old", "copy-file"));
        assert!(!registry.allows_transform(id, &digest, "other-action"));
        registry.change(id, &digest, Change::Disable).unwrap();
        assert!(!registry.allows_transform(id, &digest, "copy-file"));
    }

    #[test]
    fn validate_action_inputs_and_outputs_by_api_version() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(dir.path()).unwrap();
        let v1 = serde_json::to_value(&registry.bundled[ENCODER]).unwrap();
        assert!(v1["manifest"]["actions"][0].get("input").is_none());
        let v2 = serde_json::to_value(&registry.bundled["app.uclip.base64"]).unwrap();
        let invalid = |mut package: serde_json::Value, field: &str, value: serde_json::Value| {
            let manifest = &mut package["manifest"];
            match field {
                "apiVersion" | "input" => manifest[field] = value,
                "missing" => {
                    manifest["actions"][0]
                        .as_object_mut()
                        .unwrap()
                        .remove("input");
                }
                _ => manifest["actions"][0][field.strip_prefix("action.").unwrap()] = value,
            }
            assert!(
                serde_json::from_value::<Package>(package).map_or(true, |p| p.validate().is_err())
            );
        };
        invalid(v1.clone(), "input", "item".into());
        invalid(v1.clone(), "action.input", "text".into());
        invalid(v1.clone(), "action.input", "image".into());
        invalid(v1.clone(), "action.input", serde_json::Value::Null);
        invalid(v1, "action.output", "bytes".into());
        invalid(v2.clone(), "apiVersion", 3.into());
        invalid(v2.clone(), "input", "text".into());
        invalid(v2.clone(), "input", "image".into());
        invalid(v2.clone(), "missing", serde_json::Value::Null);
        invalid(v2.clone(), "action.input", serde_json::Value::Null);
        // `actions[0]` outputs `text`; v2 `image` input is only valid with `output = "bytes"`.
        invalid(v2.clone(), "action.input", "image".into());
        invalid(v2.clone(), "action.output", "image".into());

        let mut v2_image_to_image = v2.clone();
        v2_image_to_image["manifest"]["actions"][0]["input"] = "image".into();
        v2_image_to_image["manifest"]["actions"][0]["output"] = "image".into();
        assert!(serde_json::from_value::<Package>(v2_image_to_image)
            .map_or(true, |p| p.validate().is_err()));

        let mut v2_image_to_bytes = v2;
        v2_image_to_bytes["manifest"]["actions"][0]["input"] = "image".into();
        v2_image_to_bytes["manifest"]["actions"][0]["output"] = "bytes".into();
        let parsed: Package = serde_json::from_value(v2_image_to_bytes).unwrap();
        parsed.validate().unwrap();
        assert!(!parsed.manifest.allows_screen_shortcut());
    }

    #[test]
    fn v2_image_input_plugin_persists_without_allowing_screen_shortcuts() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let mut doc = serde_json::to_value(&registry.bundled["app.uclip.base64"]).unwrap();
        doc["manifest"]["id"] = "org.example.image-toolbox".into();
        doc["manifest"]["actions"] = serde_json::json!([
            {
                "id": "resize",
                "name": { "zh": "调整尺寸", "en": "Resize" },
                "input": "image",
                "output": "bytes"
            }
        ]);
        let path = dir.path().join("image-toolbox.uclip-plugin");
        fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
        let preview = registry.inspect(&path).unwrap();
        assert!(!preview.manifest.allows_screen_shortcut());
        registry
            .change(preview.id(), &preview.digest, Change::Import)
            .unwrap();
        registry.persist().unwrap();

        let mut reopened = Registry::open(dir.path()).unwrap();
        let entry = reopened.entry(preview.id(), &preview.digest).unwrap();
        assert_eq!(
            entry.package.manifest.actions[0].input,
            Some(ActionInput::Image)
        );
        assert!(!entry.package.manifest.allows_screen_shortcut());

        reopened
            .installed
            .get_mut(preview.id())
            .unwrap()
            .screen_shortcut = Some("Alt+Shift+I".into());
        reopened.persist().unwrap();
        assert_eq!(Registry::open(dir.path()).err(), Some(Error::Invalid));
    }

    #[test]
    fn base64_round_trips_color_and_text_and_cannot_register_screen_shortcuts() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let id = "app.uclip.base64";
        let digest = registry.bundled[id].digest();
        registry.change(id, &digest, Change::Install).unwrap();
        registry.persist().unwrap();
        let mut reopened = Registry::open(dir.path()).unwrap();
        let plugin = &reopened.entry(id, &digest).unwrap().package;
        assert!(!plugin.manifest.allows_screen_shortcut());
        let wasm = plugin.bytes().unwrap();
        let run = |index: usize, input| {
            engine::run_v2(&wasm, index, input, plugin.manifest.actions[index].output).unwrap()
        };
        use engine::ExecutionOutput::{File, Image, Text};
        for input in [
            ClipPayload::Text(" 你好 🌍\n".into()),
            ClipPayload::Image {
                width: 2,
                height: 1,
                rgba: vec![220, 40, 20, 255, 10, 90, 240, 128],
            },
        ] {
            for index in [0, 3, 4] {
                let Text(encoded) = run(index, input.clone()) else {
                    panic!("expected encoded text")
                };
                match run(1, ClipPayload::Text(encoded.clone())) {
                    Text(text) => {
                        assert_eq!(ClipPayload::Text(text.clone()), input);
                        assert_eq!(run(5, ClipPayload::Text(encoded)), Text(text));
                    }
                    Image { payload, bytes } => {
                        assert_eq!(payload, input);
                        assert_eq!(
                            run(2, ClipPayload::Text(encoded)),
                            File {
                                bytes,
                                extension: "png"
                            }
                        );
                    }
                    File { .. } => panic!("unexpected file"),
                }
            }
        }
        assert_eq!(
            run(2, ClipPayload::Text("YWJj".into())),
            File {
                bytes: b"abc".to_vec(),
                extension: "txt"
            }
        );
        reopened.installed.get_mut(id).unwrap().screen_shortcut = Some("Alt+Shift+B".into());
        reopened.persist().unwrap();
        assert_eq!(Registry::open(dir.path()).err(), Some(Error::Invalid));
    }

    #[test]
    fn base64_maximum_round_trip_uses_the_real_wasmi_limits() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(dir.path()).unwrap();
        let wasm = registry.bundled["app.uclip.base64"].bytes().unwrap();
        let source = "中文".repeat(16 * 1024 * 1024 / 6) + "abcd";
        assert_eq!(source.len(), 16 * 1024 * 1024);
        let engine::ExecutionOutput::Text(encoded) = engine::run_v2(
            &wasm,
            4,
            ClipPayload::Text(source.clone()),
            OutputKind::Text,
        )
        .unwrap() else {
            panic!("expected data URL")
        };
        let folded = encoded.replacen(
            ',',
            &format!(
                ",{}",
                " ".repeat(uclip_core::MAX_TEXT_BYTES - encoded.len())
            ),
            1,
        );
        let engine::ExecutionOutput::Text(decoded) =
            engine::run_v2(&wasm, 5, ClipPayload::Text(folded), OutputKind::Text).unwrap()
        else {
            panic!("expected decoded text")
        };
        assert!(decoded == source);
    }

    #[test]
    fn translation_available_and_active_digest_require_verified_enabled_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::open(dir.path()).unwrap();
        let id = TRANSLATE_PLUGIN_ID;
        let digest = registry.bundled[id].digest();

        let serialized_flag = |reg: &Registry, target: &str| {
            let info = reg.list().into_iter().find(|p| p.id() == target).unwrap();
            let json = serde_json::to_value(&info).unwrap();
            json["translationAvailable"].as_bool().unwrap()
        };

        // Uninstalled by default: unavailable.
        assert_eq!(registry.active_translation_digest(), None);
        assert!(!serialized_flag(&registry, id));
        assert!(!registry.allows_transform(id, &digest, "auto"));

        // Installing another bundled plugin never sets translationAvailable.
        let other = "app.uclip.table";
        let other_digest = registry.bundled[other].digest();
        registry
            .change(other, &other_digest, Change::Install)
            .unwrap();
        assert!(!serialized_flag(&registry, other));
        assert_eq!(registry.active_translation_digest(), None);

        // Install official translate plugin -> available and serialized true.
        registry.change(id, &digest, Change::Install).unwrap();
        assert_eq!(
            registry.active_translation_digest().as_deref(),
            Some(digest.as_str())
        );
        assert!(serialized_flag(&registry, id));
        assert!(!serialized_flag(&registry, other));
        for action in ["auto", "zh", "en", "ja", "ko", "fr", "de", "es", "ru"] {
            assert!(registry.allows_transform(id, &digest, action), "{action}");
        }
        assert!(!registry.allows_transform(id, &digest, "unknown"));
        assert!(!registry.allows_transform(id, "wrong-digest", "auto"));

        // Disable -> unavailable.
        registry.change(id, &digest, Change::Disable).unwrap();
        assert_eq!(registry.active_translation_digest(), None);
        assert!(!serialized_flag(&registry, id));
        assert!(!registry.allows_transform(id, &digest, "auto"));

        // Re-enable -> available again.
        registry.change(id, &digest, Change::Enable).unwrap();
        assert_eq!(
            registry.active_translation_digest().as_deref(),
            Some(digest.as_str())
        );
        assert!(serialized_flag(&registry, id));

        // Update mismatch (different version/digest from bundled) -> unavailable.
        let mut altered = serde_json::to_value(&registry.bundled[id]).unwrap();
        altered["manifest"]["version"] = "1.0.1".into();
        let mismatched: Package = serde_json::from_value(altered).unwrap();
        let mismatched_digest = mismatched.digest();
        registry.installed.insert(
            id.into(),
            Installation {
                package: Arc::new(mismatched),
                bundled: true,
                release: Some("v1.0.1".into()),
                enabled: true,
                item_shortcut: None,
                screen_shortcut: None,
            },
        );
        assert_eq!(registry.active_translation_digest(), None);
        assert!(!serialized_flag(&registry, id));
        assert!(!registry.allows_transform(id, &mismatched_digest, "auto"));

        // Same-ID forged local import (bundled = false) -> unavailable.
        let mut forged = serde_json::to_value(&registry.bundled[other]).unwrap();
        forged["manifest"]["id"] = id.into();
        forged["manifest"]["version"] = "0.1.0".into();
        let forged_pkg: Package = serde_json::from_value(forged).unwrap();
        let forged_digest = forged_pkg.digest();
        registry.install_forged_for_test(id, forged_pkg);
        assert_eq!(registry.active_translation_digest(), None);
        assert!(!serialized_flag(&registry, id));
        assert!(!registry.allows_transform(id, &forged_digest, "to-csv"));

        // Uninstall -> unavailable.
        registry
            .change(id, &forged_digest, Change::Uninstall)
            .unwrap();
        assert_eq!(registry.active_translation_digest(), None);
        assert!(!serialized_flag(&registry, id));
    }
}
