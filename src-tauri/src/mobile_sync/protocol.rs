//! Wire format shared with Android RecentSync. Frames are big-endian u32
//! lengths, followed by UTF-8 or negotiated PNG bytes. Only missing winning bodies cross the wire.
use super::{invalid, unavailable, Lease, Profile};
use crate::clipboard::is_sync_credential;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uclip_core::{
    mobile::{Incoming, Merge, Offer, Text, MOBILE_PIXELS, TEXT_LIMIT, WINDOW},
    AppError, ClipPayload, ErrorCode,
};
use uuid::Uuid;

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Info {
    id: String,
    at: i64,
    hash: String,
    sensitive: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    image: bool,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Info {
    fn of(item: &Offer) -> Self {
        let (id, at, hash, image) = match item {
            Offer::Text(text) => (text.id, text.at, digest(text.text.as_bytes()), false),
            Offer::Image {
                id,
                at,
                fingerprint,
                ..
            } => (*id, *at, hex(fingerprint), true),
        };
        Self {
            id: id.to_string(),
            at,
            hash,
            sensitive: false,
            image,
        }
    }

    fn uuid(&self) -> Result<Uuid, AppError> {
        Uuid::parse_str(&self.id).map_err(|_| invalid())
    }
}

const PNG_LIMIT: usize = 18 * 1024 * 1024;

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

fn encode_image(payload: ClipPayload, expected: [u8; 32]) -> Result<Vec<u8>, AppError> {
    use image::ImageEncoder;
    if payload.fingerprint() != expected {
        return Err(invalid());
    }
    let ClipPayload::Image {
        width,
        height,
        rgba,
    } = payload
    else {
        return Err(invalid());
    };
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(&rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|_| invalid())?;
    if png.len() > PNG_LIMIT {
        return Err(invalid());
    }
    Ok(png)
}

// Stage one verified payload at a time. An interrupted exchange must not import a
// partial window, and a 100-image window must not require 100 bitmaps in memory.
fn stage_image(png: Vec<u8>, item: &Info) -> Result<Incoming, AppError> {
    use image::ImageDecoder;
    use std::io::{Cursor, Write};
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(48 * 1024 * 1024);
    let decoder = image::codecs::png::PngDecoder::with_limits(Cursor::new(png), limits)
        .map_err(|_| invalid())?;
    let (width, height) = decoder.dimensions();
    if !(1..=MOBILE_PIXELS).contains(&(u64::from(width) * u64::from(height))) {
        return Err(invalid());
    }
    let rgba = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| invalid())?
        .into_rgba8()
        .into_raw();
    let payload = ClipPayload::Image {
        width,
        height,
        rgba,
    };
    if hex(&payload.fingerprint()) != item.hash {
        return Err(invalid());
    }
    let ClipPayload::Image { rgba, .. } = payload else {
        unreachable!()
    };
    let mut pixels = tempfile::tempfile().map_err(unavailable)?;
    pixels.write_all(&rgba).map_err(unavailable)?;
    Ok(Incoming::Image {
        id: item.uuid()?,
        at: item.at,
        width,
        height,
        pixels,
    })
}

fn parse(bytes: &[u8]) -> Result<Vec<Info>, AppError> {
    let items: Vec<Info> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let mut ids = HashSet::new();
    let latest = chrono::Utc::now().timestamp_millis() + 300_000;
    if items.len() > WINDOW {
        return Err(invalid());
    }
    for item in &items {
        if !ids.insert(&item.id)
            || item.uuid()?.to_string() != item.id
            || !(1..=latest).contains(&item.at)
            || !super::is_hash(&item.hash)
        {
            return Err(invalid());
        }
    }
    Ok(items)
}

fn winners<'a>(local: &'a [Info], remote: &'a [Info]) -> Result<Vec<&'a Info>, AppError> {
    let mut ids = HashMap::new();
    for item in local.iter().chain(remote) {
        if ids.insert(&item.id, item).is_some_and(|old| old != item) {
            return Err(invalid());
        }
    }
    let mut all: Vec<_> = ids.into_values().collect();
    all.sort_unstable_by(|a, b| b.at.cmp(&a.at).then(a.id.cmp(&b.id)));
    let mut hashes = HashSet::new();
    all.retain(|item| hashes.insert(&item.hash));
    all.truncate(WINDOW);
    Ok(all)
}

async fn read(stream: &mut (impl AsyncRead + Unpin), max: usize) -> Result<Vec<u8>, AppError> {
    let size = stream.read_u32().await.map_err(unavailable)? as usize;
    if !(1..=max).contains(&size) {
        return Err(invalid());
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await.map_err(unavailable)?;
    Ok(bytes)
}

async fn write(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> Result<(), AppError> {
    stream
        .write_u32(bytes.len() as u32)
        .await
        .map_err(unavailable)?;
    stream.write_all(bytes).await.map_err(unavailable)?;
    stream.flush().await.map_err(unavailable)
}

async fn send_setup(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    profile: &Profile,
    lease: &Lease,
) -> Result<(), AppError> {
    use ring::rand::{SecureRandom, SystemRandom};
    use std::sync::atomic::Ordering;
    let restricted = || AppError::new(ErrorCode::Restricted);
    let offer = lease.setup.as_ref().ok_or_else(restricted)?;
    if offer.consumed.load(Ordering::Acquire) {
        return Err(restricted());
    }
    let mut random = [0u8; 4];
    SystemRandom::new().fill(&mut random).map_err(unavailable)?;
    let code = format!("{:06}", u32::from_be_bytes(random) % 1_000_000);
    let (sender, decision) = tokio::sync::oneshot::channel();
    *offer.pending.lock().map_err(unavailable)? = Some((code.clone(), sender));
    write(stream, code.as_bytes()).await?;
    if !decision.await.map_err(unavailable)? {
        return Err(restricted());
    }
    lease.check()?;
    let config = profile
        .sync
        .as_ref()
        .ok_or_else(restricted)?
        .mobile_setup()?;
    if Sha256::digest(config.as_slice()).as_slice() != offer.profile_hash
        || offer.consumed.swap(true, Ordering::AcqRel)
    {
        return Err(restricted());
    }
    write(stream, config.as_slice()).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Host,
    Client,
}

pub(super) async fn exchange(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
    token: &str,
    profile: &Profile,
    lease: Lease,
    side: Side,
) -> Result<(usize, Merge), AppError> {
    let expected = format!("uclip-recent-1/{token}");
    let client = side == Side::Client;
    lease.check()?;
    if client {
        write(stream, expected.as_bytes()).await?;
    } else {
        let hello = read(stream, 128).await?;
        if bool::from(format!("uclip-setup-1/{token}").as_bytes().ct_eq(&hello)) {
            send_setup(stream, profile, &lease).await?;
            return Ok((0, Merge::default()));
        }
        if !bool::from(expected.as_bytes().ct_eq(&hello)) {
            return Err(AppError::new(ErrorCode::SyncAuthentication));
        }
    }
    let sync = profile.sync.clone();
    let snapshot = profile
        .core
        .mobile_offers(lease.media, move |text| {
            is_sync_credential(text, sync.as_ref())
        })
        .await?;
    let local: Vec<_> = snapshot.iter().map(Info::of).collect();
    let inventory = serde_json::to_vec(&local).map_err(|_| invalid())?;
    if client {
        lease.check()?;
        write(stream, &inventory).await?;
    }
    let remote = parse(&read(stream, 48 * 1024).await?)?;
    if !lease.media && remote.iter().any(|i| i.image) {
        return Err(invalid());
    }
    let winners = winners(&local, &remote)?;
    let bodies: HashMap<_, _> = local
        .iter()
        .zip(&snapshot)
        .map(|(info, item)| (&info.hash, item))
        .collect();
    let known: HashSet<_> = remote.iter().map(|info| &info.hash).collect();
    if !client {
        lease.check()?;
        write(stream, &inventory).await?;
    }
    let mut incoming = Vec::new();
    let mut sent = 0;
    // The scanning device sends first. Never interleave bodies or both sockets
    // can block when each peer offers more than one TCP buffer of text.
    for sending in [client, !client] {
        for item in &winners {
            lease.check()?;
            if sending {
                if !known.contains(&item.hash) {
                    match bodies.get(&item.hash).ok_or_else(invalid)? {
                        Offer::Text(text) => write(stream, text.text.as_bytes()).await?,
                        Offer::Image {
                            key, fingerprint, ..
                        } => {
                            let payload = profile.core.read_clip(key.clone()).await?;
                            let expected = *fingerprint;
                            let png = tokio::task::spawn_blocking(move || {
                                encode_image(payload, expected)
                            })
                            .await
                            .map_err(unavailable)??;
                            lease.check()?;
                            write(stream, &png).await?;
                        }
                    }
                    sent += 1;
                }
            } else if !bodies.contains_key(&item.hash) {
                if item.image {
                    let png = read(stream, PNG_LIMIT).await?;
                    if !item.sensitive {
                        let meta = (*item).clone();
                        incoming.push(
                            tokio::task::spawn_blocking(move || stage_image(png, &meta))
                                .await
                                .map_err(unavailable)??,
                        );
                    }
                    continue;
                }
                let data = read(stream, TEXT_LIMIT).await?;
                if digest(&data) != item.hash {
                    return Err(invalid());
                }
                let text = String::from_utf8(data).map_err(|_| invalid())?;
                if !item.sensitive && !is_sync_credential(&text, profile.sync.as_ref()) {
                    incoming.push(Incoming::Text(Text {
                        id: item.uuid()?,
                        at: item.at,
                        text,
                    }));
                }
            }
        }
    }
    if client && read(stream, 2).await? != b"ok" {
        return Err(invalid());
    }
    // Include both identities of a duplicate even if neither end needed its body.
    let selected: HashSet<_> = winners.iter().map(|i| &i.hash).collect();
    let shared = local
        .iter()
        .chain(&remote)
        .filter(|i| !i.sensitive && selected.contains(&i.hash) && bodies.contains_key(&i.hash))
        .map(Info::uuid)
        .collect::<Result<Vec<_>, _>>()?;
    let merged = profile
        .core
        .merge_mobile(incoming, shared, move || lease.active())
        .await?;
    if !client {
        write(stream, b"ok").await?;
    }
    Ok((sent, merged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uclip_core::CoreService;

    fn info(n: u128, at: i64, body: &str) -> Info {
        Info {
            id: Uuid::from_u128(n).to_string(),
            at,
            hash: digest(body.as_bytes()),
            sensitive: false,
            image: false,
        }
    }

    #[test]
    fn png_requires_matching_dimensions_and_pixels() {
        let payload = ClipPayload::Image {
            width: 2,
            height: 1,
            rgba: vec![11, 22, 33, 255, 31, 67, 99, 89],
        };
        let fingerprint: [u8; 32] = payload.fingerprint().try_into().unwrap();
        let mut item = Info {
            image: true,
            hash: hex(&fingerprint),
            ..info(1, 42, "photo")
        };
        let png = encode_image(payload, fingerprint).unwrap();
        assert!(stage_image(png.clone(), &item).is_ok());
        assert!(stage_image(png[..8].to_vec(), &item).is_err());
        item.hash = digest(&png);
        assert!(stage_image(png, &item).is_err());
    }

    #[tokio::test]
    async fn legacy_session_neither_offers_nor_accepts_images() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            core: CoreService::open(dir.path().join("db")).await.unwrap(),
            sync: None,
        };
        profile
            .core
            .capture(ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 255],
            })
            .await
            .unwrap()
            .unwrap();
        assert!(profile
            .core
            .mobile_offers(false, |_| false)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            profile
                .core
                .mobile_offers(true, |_| false)
                .await
                .unwrap()
                .len(),
            1
        );
        let (mut client, mut server) = tokio::io::duplex(8192);
        write(&mut client, b"uclip-recent-1/auth").await.unwrap();
        let item = Info {
            image: true,
            ..info(1, 42, "photo")
        };
        write(&mut client, &serde_json::to_vec(&[item]).unwrap())
            .await
            .unwrap();
        assert!(
            exchange(&mut server, "auth", &profile, Lease::new(), Side::Host)
                .await
                .is_err()
        );
    }

    #[test]
    fn android_order_duplicate_content_and_conflicting_versions() {
        let local: Vec<_> = (1..=100)
            .map(|n| info(n, n as i64, &n.to_string()))
            .collect();
        let mut remote = vec![info(101, 103, "hello"), info(102, 103, "100")];
        let selected = winners(&local, &remote).unwrap();
        assert_eq!(selected.len(), WINDOW);
        assert_eq!(selected[0].id, remote[0].id);
        assert_eq!(selected[1].id, remote[1].id);
        assert_eq!(selected[2].at, 99);
        assert_eq!(selected.last().unwrap().at, 2);
        remote.push(info(1, 42, "another version"));
        assert!(winners(&local, &remote).is_err());
    }

    #[test]
    fn reject_overlong_duplicate_and_malformed_inventories() {
        let items: Vec<_> = (1..=101).map(|n| info(n, 1, "text")).collect();
        assert!(parse(&serde_json::to_vec(&items).unwrap()).is_err());
        let valid = info(1, 15, "text");
        assert!(parse(&serde_json::to_vec(&[&valid, &valid]).unwrap()).is_err());
        for bad in [
            info(1, 0, "x"),
            info(1, i64::MAX, "x"),
            Info {
                id: "abc".into(),
                ..valid.clone()
            },
            Info {
                hash: "Z".repeat(64),
                ..valid
            },
        ] {
            assert!(parse(&serde_json::to_vec(&[bad]).unwrap()).is_err());
        }
    }

    #[tokio::test]
    async fn no_metadata_before_auth_and_no_writes_after_bad_body_or_expiry() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            core: CoreService::open(dir.path().join("db")).await.unwrap(),
            sync: None,
        };
        profile
            .core
            .create_text("private desktop".into())
            .await
            .unwrap();
        let rev = profile.core.history_revision().await.unwrap();
        for mode in ["auth", "digest", "oversize", "utf8", "expired"] {
            let (mut client, mut host) = tokio::io::duplex(8192);
            let mut lease = Lease::new();
            if mode == "expired" {
                lease.until = std::time::Instant::now();
            }
            let mut item = info(42, 1, "test");
            if mode == "utf8" {
                item.hash = digest(&[0x80]);
            }
            let token = if mode == "auth" { "invalid" } else { "correct" };
            write(&mut client, format!("uclip-recent-1/{token}").as_bytes())
                .await
                .unwrap();
            write(&mut client, &serde_json::to_vec(&[item]).unwrap())
                .await
                .unwrap();
            if mode == "oversize" {
                client.write_u32(u32::MAX).await.unwrap();
            } else {
                write(&mut client, &[0x80]).await.unwrap();
            }
            assert!(exchange(&mut host, "correct", &profile, lease, Side::Host)
                .await
                .is_err());
            drop(host);
            if matches!(mode, "auth" | "expired") {
                assert!(read(&mut client, 48 * 1024).await.is_err());
            }
            assert_eq!(profile.core.history_revision().await.unwrap(), rev);
        }
    }

    #[tokio::test]
    async fn phone_replay_sends_no_bodies_and_ignores_marked_sensitive_and_credentials() {
        let dir = tempfile::tempdir().unwrap();
        let profile = Profile {
            core: CoreService::open(dir.path().join("db")).await.unwrap(),
            sync: None,
        };
        let key = format!("uclip1-{}", "A".repeat(43));
        profile.core.create_text(key.clone()).await.unwrap();
        profile.core.create_text("desktop".into()).await.unwrap();
        let rows = ["secret", "android", "new secret"];
        let mut remote = vec![
            info(1, 4, rows[0]),
            info(2, 3, rows[1]),
            info(3, 2, rows[2]),
        ];
        remote[0].sensitive = true;
        let invite = format!(
            "uclip://10.1.2.3:4567/#{}.{}",
            "a".repeat(64),
            "0".repeat(32)
        );
        remote[2].hash = digest(invite.as_bytes());
        let (mut client, mut host) = tokio::io::duplex(8192);
        write(&mut client, b"uclip-recent-1/auth").await.unwrap();
        write(&mut client, &serde_json::to_vec(&remote).unwrap())
            .await
            .unwrap();
        for row in [rows[0], rows[1], &invite] {
            write(&mut client, row.as_bytes()).await.unwrap();
        }
        assert_eq!(
            exchange(&mut host, "auth", &profile, Lease::new(), Side::Host)
                .await
                .unwrap(),
            (
                1,
                Merge {
                    added: 1,
                    deferred: 0
                }
            )
        );
        let local = parse(&read(&mut client, 48 * 1024).await.unwrap()).unwrap();
        assert_eq!(local.len(), 1);
        assert_eq!(read(&mut client, TEXT_LIMIT).await.unwrap(), b"desktop");
        assert_eq!(read(&mut client, 2).await.unwrap(), b"ok");
        let mut same = local;
        same.push(remote[1].clone());
        write(&mut client, b"uclip-recent-1/auth").await.unwrap();
        write(&mut client, &serde_json::to_vec(&same).unwrap())
            .await
            .unwrap();
        assert_eq!(
            exchange(&mut host, "auth", &profile, Lease::new(), Side::Host)
                .await
                .unwrap(),
            (0, Merge::default())
        );
        assert_eq!(
            parse(&read(&mut client, 48 * 1024).await.unwrap())
                .unwrap()
                .len(),
            2
        );
        assert_eq!(read(&mut client, 2).await.unwrap(), b"ok");
    }

    #[tokio::test]
    async fn full_desktop_still_acknowledges_outbound_text_and_accepts_retry() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("db")).await.unwrap();
        core.create_text("keep".into()).await.unwrap();
        let profile = Profile { core, sync: None };
        for max_items in [1, 2] {
            let policy = profile.core.capture_policy().await.unwrap();
            profile
                .core
                .update_capture_policy(uclip_core::UpdateCapturePolicy {
                    enabled: true,
                    max_items,
                    exclude_pattern: String::new(),
                    short_text_filter: None,
                    expected_revision: policy.revision,
                })
                .await
                .unwrap();
            let (mut client, mut host) = tokio::io::duplex(8192);
            write(&mut client, b"uclip-recent-1/auth").await.unwrap();
            let items = [info(5, 8, "android")];
            write(&mut client, &serde_json::to_vec(&items).unwrap())
                .await
                .unwrap();
            write(&mut client, b"android").await.unwrap();
            let (sent, merged) = exchange(&mut host, "auth", &profile, Lease::new(), Side::Host)
                .await
                .unwrap();
            assert_eq!(sent, 1);
            assert_eq!(merged.deferred, usize::from(max_items == 1));
            assert_eq!(merged.added, usize::from(max_items == 2));
            assert_eq!(
                parse(&read(&mut client, 48 * 1024).await.unwrap())
                    .unwrap()
                    .len(),
                1
            );
            assert_eq!(read(&mut client, TEXT_LIMIT).await.unwrap(), b"keep");
            assert_eq!(read(&mut client, 2).await.unwrap(), b"ok");
        }
    }
}
