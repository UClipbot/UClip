//! Portable, password-encrypted sync profiles. Only the encrypted envelope crosses the WebView.
use std::num::NonZeroU32;

use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    XChaCha20Poly1305, XNonce,
};
use ring::pbkdf2;
use zeroize::Zeroizing;

use super::{
    invalid, limit, storage, unavailable, AppError, Engine, ErrorCode, PairingProfile,
    SyncJoinPreview, SyncService, URL_SAFE_NO_PAD,
};

// v1 = prefix + base64url(salt || nonce || authenticated JSON). Never take KDF costs from input.
const PREFIX: &str = "uclip-sync-v1:";
const SALT: usize = 16;
const NONCE: usize = 24;
const TAG: usize = 16;
const MAX_TEXT: usize = 2331; // Version 40, byte mode, medium error correction.

fn cipher(passphrase: &str, salt: &[u8]) -> Result<XChaCha20Poly1305, AppError> {
    if passphrase.len() > 1024 || passphrase.trim().chars().count() < 10 {
        return Err(invalid());
    }
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        passphrase.as_bytes(),
        key.as_mut(),
    );
    Ok(XChaCha20Poly1305::new((&*key).into()))
}

fn payload(msg: &[u8]) -> Payload<'_, '_> {
    Payload {
        msg,
        aad: PREFIX.as_bytes(),
    }
}

fn seal(profile: &PairingProfile, passphrase: &str) -> Result<String, AppError> {
    let plain = Zeroizing::new(serde_json::to_vec(profile).map_err(|_| storage())?);
    let mut bytes = vec![0; SALT + NONCE];
    getrandom::fill(&mut bytes).map_err(|_| unavailable())?;
    let (salt, nonce) = bytes.split_at(SALT);
    let encrypted = cipher(passphrase, salt)?
        .encrypt(XNonce::from_slice(nonce), payload(&plain))
        .map_err(|_| unavailable())?;
    bytes.extend(encrypted);
    let text = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
    if text.len() > MAX_TEXT {
        return Err(limit());
    }
    Ok(text)
}

fn envelope(text: &str) -> Result<Vec<u8>, AppError> {
    let body = text
        .strip_prefix(PREFIX)
        .filter(|_| text.len() <= MAX_TEXT)
        .ok_or_else(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(body).map_err(|_| invalid())?;
    if bytes.len() <= SALT + NONCE + TAG {
        return Err(invalid());
    }
    Ok(bytes)
}

pub fn is_sync_qr(text: &str) -> bool {
    envelope(text).is_ok()
}

fn open(text: &str, passphrase: &str) -> Result<PairingProfile, AppError> {
    let bytes = envelope(text)?;
    let (salt, rest) = bytes.split_at(SALT);
    let (nonce, ciphertext) = rest.split_at(NONCE);
    let plain = Zeroizing::new(
        cipher(passphrase, salt)?
            .decrypt(XNonce::from_slice(nonce), payload(ciphertext))
            .map_err(|_| AppError::new(ErrorCode::SyncAuthentication))?,
    );
    serde_json::from_slice(&plain).map_err(|_| invalid())
}

impl SyncService {
    pub fn export_sync_qr(&self, passphrase: &str) -> Result<String, AppError> {
        // Snapshot only the allow-listed pairing fields. Release the lock before deriving the key.
        let profile = self
            .runtime
            .lock()
            .map_err(|_| storage())?
            .profile
            .to_pairing();
        if profile.code.is_none() {
            return Err(invalid());
        }
        seal(&profile, passphrase)
    }

    pub fn prepare_sync_qr_join(
        &self,
        text: &str,
        passphrase: &str,
    ) -> Result<(SyncJoinPreview, bool), AppError> {
        // An offline backup does not prove a live peer is available to restore history.
        self.prepare_profile(|_| Ok((open(text, passphrase)?, false)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::{block, format_code, LegacyRemote, Profile, StoredRemote};
    use uclip_core::{ClipPayload, CoreService, SyncJoinMode, SyncRemoteInput, UpdateSync};

    const PASSWORD: &str = "我的同步配置口令-2026";

    fn device() -> (tempfile::TempDir, SyncService) {
        let dir = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
        let sync = SyncService::configure(core, dir.path()).unwrap();
        (dir, sync)
    }

    #[test]
    fn reusable_offline_profile_previews_and_merges_without_replacing_history() {
        let (_host, host) = device();
        assert!(host.export_sync_qr(PASSWORD).is_err());
        host.update(UpdateSync::Create).unwrap();
        host.update(UpdateSync::Lan { enabled: false }).unwrap();
        host.update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::Webdav {
                trusted_certificate_pem: None,
                url: "https://example.test/private/".into(),
                username: "测试".into(),
                password: "server-password".into(),
            }),
        })
        .unwrap();
        let text = host.export_sync_qr(PASSWORD).unwrap();
        assert!(is_sync_qr(&text));
        assert_ne!(text, host.export_sync_qr(PASSWORD).unwrap());
        assert!(!text.contains(&host.pairing_code().unwrap()));
        let (_client, client) = device();
        let local = block(client.core.create_text("local".into())).unwrap();
        let (first, lan) = client.prepare_sync_qr_join(&text, PASSWORD).unwrap();
        assert!(!lan && !first.verified_on_lan);
        assert!(!serde_json::to_string(&first)
            .unwrap()
            .contains("server-password"));
        assert!(block(client.core.replica_profile()).unwrap().is_none());
        let replace = client.update(UpdateSync::FinishJoin {
            id: first.id.clone(),
            mode: SyncJoinMode::Replace,
        });
        assert!(matches!(replace, Err(e) if e.code == ErrorCode::Restricted));
        client
            .update(UpdateSync::CancelJoin { id: first.id })
            .unwrap();
        assert!(!client.status().unwrap().paired);
        let (_other, other) = device();
        for receiver in [&client, &other] {
            let (preview, _) = receiver.prepare_sync_qr_join(&text, PASSWORD).unwrap();
            let status = receiver
                .update(UpdateSync::FinishJoin {
                    id: preview.id,
                    mode: SyncJoinMode::Merge,
                })
                .unwrap();
            assert!(status.paired && !status.lan_enabled);
            assert_eq!(
                receiver.pairing_code().unwrap(),
                host.pairing_code().unwrap()
            );
            assert_eq!(
                block(receiver.core.replica_profile()).unwrap(),
                block(host.core.replica_profile()).unwrap()
            );
            assert!(
                matches!(receiver.prepare_sync_qr_join(&text, PASSWORD), Err(e) if e.code == ErrorCode::Conflict)
            );
        }
        assert_eq!(
            block(client.core.read_clip(local)).unwrap(),
            ClipPayload::Text("local".into())
        );
    }

    #[test]
    fn qr_switch_previews_local_storage_and_does_not_import_other_credentials() {
        let (_a, original) = device();
        let (_b, local) = device();
        for (service, name) in [(&original, "original"), (&local, "local")] {
            service.update(UpdateSync::Create).unwrap();
            service
                .update(UpdateSync::Remote {
                    remote: Some(SyncRemoteInput::Webdav {
                        url: format!("https://{name}.example.test/dav/"),
                        trusted_certificate_pem: None,
                        username: name.into(),
                        password: format!("{name}-secret"),
                    }),
                })
                .unwrap();
        }
        let text = original.export_sync_qr(PASSWORD).unwrap();
        let (preview, _) = local.prepare_sync_qr_join(&text, PASSWORD).unwrap();
        let view = serde_json::to_string(&preview).unwrap();
        assert!(view.contains("local.example.test"));
        assert!(!view.contains("original.example.test") && !view.contains("-secret"));
        let result = local
            .update(UpdateSync::SwitchGroup {
                id: preview.id,
                mode: SyncJoinMode::NewRecords,
            })
            .unwrap();
        assert_eq!(result.group_id, original.status().unwrap().group_id);
        assert!(
            matches!(Profile::load(&local.core).unwrap().remote, Some(StoredRemote::Webdav { password, .. }) if password=="local-secret")
        );
    }

    #[test]
    fn rejects_bad_password_tampering_invalid_targets_and_excess_data() {
        let (_dir, sync) = device();
        let mut profile = PairingProfile {
            code: Some(format_code(&[1; 32])),
            lan: true,
            remote: Some(LegacyRemote::Sftp {
                host: "example.test".into(),
                port: 22,
                directory: "/folder".into(),
                username: "user".into(),
                password: "secret".into(),
                host_key: format!("SHA256:{}", "A".repeat(43)),
            }),
        };
        assert!(seal(&profile, "short").is_err());
        let text = seal(&profile, PASSWORD).unwrap();
        let (preview, lan) = sync.prepare_sync_qr_join(&text, PASSWORD).unwrap();
        assert!(lan && preview.remote.is_some() && !preview.verified_on_lan);
        let mut tampered = envelope(&text).unwrap();
        tampered[SALT + NONCE] ^= 1;
        let tampered = format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(tampered));
        for (input, password) in [(&text, "wrong-password"), (&tampered, PASSWORD)] {
            assert!(
                matches!(sync.prepare_sync_qr_join(input, password), Err(e) if e.code == ErrorCode::SyncAuthentication)
            );
        }
        for input in [
            "uclip-sync-v2:abc",
            "uclip-sync-v1:AA",
            "https://example.test/",
            "12345678",
        ] {
            assert!(!is_sync_qr(input));
            assert!(sync.prepare_sync_qr_join(input, PASSWORD).is_err());
        }
        if let Some(LegacyRemote::Sftp { directory, .. }) = &mut profile.remote {
            *directory = "../bad".into();
        }
        assert!(sync
            .prepare_sync_qr_join(&seal(&profile, PASSWORD).unwrap(), PASSWORD)
            .is_err());
        assert!(sync.runtime.lock().unwrap().pending_join.is_none());
        assert!(block(sync.core.replica_profile()).unwrap().is_none());
        if let Some(LegacyRemote::Sftp { password, .. }) = &mut profile.remote {
            *password = "x".repeat(2048);
        }
        assert!(matches!(seal(&profile, PASSWORD), Err(e) if e.code == ErrorCode::LimitExceeded));
    }

    #[test]
    fn cloud_profile_only_exports_group_and_lan() {
        let profile = Profile {
            code: Some(format_code(&[2; 32])),
            lan: true,
            remote: Some(StoredRemote::GoogleDrive {
                account_id: "private".into(),
                account_label: None,
                proxy_url: Some("http://localhost:9000".into()),
                credential_ref: Some("local-token".into()),
                archive_established: true,
            }),
        };
        let restored = open(&seal(&profile.to_pairing(), PASSWORD).unwrap(), PASSWORD).unwrap();
        assert_eq!(restored.code, profile.code);
        assert!(restored.remote.is_none() && restored.lan);
    }
}
