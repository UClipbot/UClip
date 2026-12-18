//! GitHub release metadata is signed independently of GitHub's transport.
//! Neither the WebView nor a plugin can supply a URL, key, or package bytes.
use super::{
    registry::{Manifest, Package, MAX_MODULE, MAX_PACKAGES},
    Error,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

const RELEASES: &str = "https://github.com/UClipbot/uclip-plugin-market/releases";
const MAX_INDEX: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    schema: u32,
    tag: String,
    packages: Vec<Metadata>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    manifest: Manifest,
    sha256: String,
}

#[derive(Clone, Serialize)]
pub(super) struct Offer {
    pub tag: String,
    pub manifest: Manifest,
    pub digest: String,
}

pub(super) struct Catalog {
    pub tag: String,
    pub offers: BTreeMap<String, Offer>,
}

impl Catalog {
    fn verify(raw: &[u8], key: &[u8]) -> Result<Self, Error> {
        if raw.len() > MAX_INDEX {
            return Err(Error::Limit);
        }
        let envelope: Envelope = serde_json::from_slice(raw).map_err(|_| Error::Untrusted)?;
        let signature = STANDARD
            .decode(envelope.signature)
            .map_err(|_| Error::Untrusted)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(envelope.payload.as_bytes(), &signature)
            .map_err(|_| Error::Untrusted)?;
        let Index {
            schema,
            tag,
            packages,
        } = serde_json::from_str(&envelope.payload).map_err(|_| Error::Invalid)?;
        let version = semver::Version::parse(tag.strip_prefix('v').ok_or(Error::Invalid)?)
            .map_err(|_| Error::Invalid)?;
        if schema != 1
            || !version.pre.is_empty()
            || !version.build.is_empty()
            || !(1..=MAX_PACKAGES).contains(&packages.len())
        {
            return Err(Error::Invalid);
        }
        let mut offers = BTreeMap::new();
        for Metadata { manifest, sha256 } in packages {
            manifest.validate()?;
            if sha256.len() != 64
                || !sha256
                    .bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            {
                return Err(Error::Invalid);
            }
            let offer = Offer {
                digest: manifest.digest(&sha256),
                tag: tag.clone(),
                manifest,
            };
            if offers.insert(offer.manifest.id.clone(), offer).is_some() {
                return Err(Error::Invalid);
            }
        }
        Ok(Self { tag, offers })
    }
}

fn allowed_redirect(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

async fn fetch(url: String, max: usize) -> Result<Vec<u8>, Error> {
    let mut response = reqwest::Client::builder()
        .user_agent(concat!("UClip/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .referer(false)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.previous().len() <= 4 && allowed_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| Error::Offline)?
        .get(url)
        .send()
        .await
        .map_err(|_| Error::Offline)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::Offline);
    }
    if response.content_length().is_some_and(|n| n > max as u64) {
        return Err(Error::Limit);
    }
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| Error::Offline)? {
        if chunk.len() > max - data.len() {
            return Err(Error::Limit);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(data)
}

pub(super) async fn latest() -> Result<Catalog, Error> {
    let key = option_env!("UCLIP_MARKET_PUBLIC_KEY").unwrap_or("").trim();
    if key.is_empty() {
        return Err(Error::MarketDisabled);
    }
    let key: [u8; 32] = STANDARD
        .decode(key)
        .map_err(|_| Error::Untrusted)?
        .try_into()
        .map_err(|_| Error::Untrusted)?;
    let data = fetch(
        format!("{RELEASES}/latest/download/market-v1.json"),
        MAX_INDEX,
    )
    .await?;
    Catalog::verify(&data, &key)
}

impl Offer {
    fn url(&self) -> String {
        format!(
            "{RELEASES}/download/{}/{}.uclip-plugin",
            self.tag, self.manifest.id
        )
    }

    pub(super) async fn download(&self) -> Result<Package, Error> {
        self.verify_package(&fetch(self.url(), 2 * MAX_MODULE).await?)
    }

    fn verify_package(&self, raw: &[u8]) -> Result<Package, Error> {
        let package: Package = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
        if package.digest() != self.digest {
            return Err(Error::Untrusted);
        }
        package.validate().map_err(|_| Error::Untrusted)?;
        Ok(package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::registry::{Change, Registry};
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{json, Value};
    use std::sync::Arc;

    fn fixture(id: &str, version: &str) -> Value {
        let index: Value =
            serde_json::from_slice(include_bytes!("../../plugin-market/index.json")).unwrap();
        let mut package = index["packages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["manifest"]["id"] == "app.uclip.qr-scanner")
            .unwrap()
            .clone();
        package["manifest"]["id"] = id.into();
        package["manifest"]["version"] = version.into();
        package
    }

    fn index(package: &Value) -> Value {
        json!({"schema":1, "tag":"v1.2.3", "packages":[
            {"manifest":package["manifest"], "sha256":package["sha256"]}
        ]})
    }

    fn signed(data: &Value) -> (Vec<u8>, Vec<u8>) {
        let key = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        let payload = data.to_string();
        let signature = STANDARD.encode(key.sign(payload.as_bytes()));
        (
            serde_json::to_vec(&json!({"payload":payload,"signature":signature})).unwrap(),
            key.public_key().as_ref().to_vec(),
        )
    }

    fn verify(data: &Value) -> Result<Catalog, Error> {
        let (raw, key) = signed(data);
        Catalog::verify(&raw, &key)
    }

    #[test]
    fn checks_signature_and_schema_before_accepting_any_entry() {
        let doc = index(&fixture("org.test.tool", "1.0.0"));
        let (raw, key) = signed(&doc);
        assert!(matches!(
            Catalog::verify(&raw, &[0; 32]),
            Err(Error::Untrusted)
        ));
        let changed = String::from_utf8(raw)
            .unwrap()
            .replace("org.test.tool", "org.test.forged");
        assert!(matches!(
            Catalog::verify(changed.as_bytes(), &key),
            Err(Error::Untrusted)
        ));
        assert!(matches!(
            Catalog::verify(&vec![0; MAX_INDEX + 1], &key),
            Err(Error::Limit)
        ));
        for tag in ["../latest", "v1.0.0-rc", "v1.0.0+test", "v1.0", "v01.0.0"] {
            let mut bad = doc.clone();
            bad["tag"] = tag.into();
            assert!(verify(&bad).is_err());
        }
        for (pointer, value) in [
            ("/schema", json!(2)),
            ("/packages/0/manifest/id", json!("foo/../../evil")),
            ("/packages/0/manifest/apiVersion", json!(99)),
            ("/packages/0/sha256", json!("broken")),
            ("/packages", json!([])),
            ("/packages", json!([doc["packages"][0], doc["packages"][0]])),
        ] {
            let mut bad = doc.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(verify(&bad).is_err());
        }
    }

    #[test]
    fn download_is_bound_to_signed_manifest_and_wasm() {
        let raw = fixture("org.test.tool", "1.0.0");
        let catalog = verify(&index(&raw)).unwrap();
        let offer = &catalog.offers["org.test.tool"];
        assert_eq!(
            offer.url(),
            format!("{RELEASES}/download/v1.2.3/org.test.tool.uclip-plugin")
        );
        assert!(offer
            .verify_package(&serde_json::to_vec(&raw).unwrap())
            .is_ok());
        for pointer in ["/manifest/author", "/manifest/version", "/wasm", "/sha256"] {
            let mut altered = raw.clone();
            *altered.pointer_mut(pointer).unwrap() = json!("altered");
            assert!(matches!(
                offer.verify_package(&serde_json::to_vec(&altered).unwrap()),
                Err(Error::Untrusted)
            ));
        }
        assert!(allowed_redirect(
            &"https://release-assets.githubusercontent.com/demo"
                .parse()
                .unwrap()
        ));
        for url in [
            "http://github.com/x",
            "https://github.com.evil.invalid/",
            "https://localhost/",
            "https://github.com:444/",
            "https://user@github.com",
        ] {
            assert!(!allowed_redirect(&url.parse().unwrap()));
        }
    }

    #[test]
    fn discover_install_restart_and_update_preserve_grants_without_downgrading() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(dir.path()).unwrap();
        let id = "org.test.new-tool";
        let raw = fixture(id, "1.0.0");
        reg.market = Some(Arc::new(verify(&index(&raw)).unwrap()));
        let info = reg.list().into_iter().find(|p| p.id() == id).unwrap();
        let digest = info.digest_for_test().to_owned();
        assert_eq!(
            reg.change(id, &digest, Change::Install),
            Err(Error::Changed)
        );
        let offer = reg.reviewed_offer(id, &digest, None).unwrap();
        let pkg = offer
            .verify_package(&serde_json::to_vec(&raw).unwrap())
            .unwrap();
        reg.install_release(id, pkg, None).unwrap();
        reg.change(id, &digest, Change::Disable).unwrap();
        reg.installed.get_mut(id).unwrap().screen_shortcut = Some("Alt+Shift+S".into());
        reg.persist().unwrap();
        let mut reg = Registry::open(dir.path()).unwrap();
        assert!(!reg.entry(id, &digest).unwrap().enabled);
        for version in ["0.8.1", "1.0.0", "1.0.0+rebuild"] {
            let same = fixture(id, version);
            reg.market = Some(Arc::new(verify(&index(&same)).unwrap()));
            let next = &reg.market.as_ref().unwrap().offers[id].digest;
            assert!(reg.reviewed_offer(id, next, Some(&digest)).is_err());
        }
        let next = fixture(id, "1.0.1");
        reg.market = Some(Arc::new(verify(&index(&next)).unwrap()));
        let new_digest = reg.market.as_ref().unwrap().offers[id].digest.clone();
        assert!(reg.reviewed_offer(id, &new_digest, None).is_err());
        assert!(reg.reviewed_offer(id, &digest, Some(&digest)).is_err());
        assert!(reg.reviewed_offer(id, &new_digest, Some("stale")).is_err());
        assert!(reg.reviewed_offer(id, &new_digest, Some(&digest)).is_ok());
        let pkg = serde_json::from_value(next.clone()).unwrap();
        assert_eq!(reg.install_release(id, pkg, None), Err(Error::Changed));
        reg.install_release(id, serde_json::from_value(next).unwrap(), Some(&digest))
            .unwrap();
        let installed = reg.entry(id, &new_digest).unwrap();
        assert!(!installed.enabled);
        assert_eq!(installed.screen_shortcut.as_deref(), Some("Alt+Shift+S"));
        assert!(reg.entry(id, &digest).is_err());
    }

    #[test]
    fn imported_packages_cannot_be_replaced_by_matching_release_ids() {
        let dir = tempfile::tempdir().unwrap();
        let mut reg = Registry::open(dir.path()).unwrap();
        let id = "org.test.custom";
        let file = dir.path().join("custom.uclip-plugin");
        std::fs::write(&file, serde_json::to_vec(&fixture(id, "1.0.0")).unwrap()).unwrap();
        let info = reg.inspect(&file).unwrap();
        reg.change(id, info.digest_for_test(), Change::Import)
            .unwrap();
        let updated = fixture(id, "2.0.0");
        reg.market = Some(Arc::new(verify(&index(&updated)).unwrap()));
        assert_eq!(
            reg.install_release(
                id,
                serde_json::from_value(updated).unwrap(),
                Some(info.digest_for_test())
            ),
            Err(Error::Changed)
        );
        assert!(reg.entry(id, info.digest_for_test()).is_ok());
    }
}
