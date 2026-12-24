//! Streaming encrypted history. A sealed final record is mandatory. Apply
//! checks the preview digest inside the import transaction before it commits.
use super::*;
use ring::{
    aead::{self, Aad, LessSafeKey, Nonce, UnboundKey},
    digest, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    io::{Read, Write},
    num::NonZeroU32,
    path::Path,
};
use uclip_core::archive::{export_history, import_history, ArchiveItem};

const HEADER: &[u8] = b"UClip encrypted history\x01";
// Text, HTML and RTF may each reach the text limit in the same record.
const MAX_FRAME: usize = 3 * uclip_core::MAX_TEXT_BYTES + 2 * 1024 * 1024;
pub(super) struct Preview {
    file: PathBuf,
    hash: Vec<u8>,
}
fn damaged() -> AppError {
    AppError::new(ErrorCode::SyncData)
}
fn key(secret: &str, salt: &[u8]) -> Result<LessSafeKey, AppError> {
    if secret.trim().is_empty() || secret.len() > 1024 {
        return Err(invalid());
    }
    let mut bytes = [0_u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        secret.as_bytes(),
        &mut bytes,
    );
    let key = UnboundKey::new(&aead::AES_256_GCM, &bytes).map_err(|_| unavailable())?;
    bytes.fill(0);
    Ok(LessSafeKey::new(key))
}
fn nonce(index: u64) -> Nonce {
    let mut n = [0; 12];
    n[4..].copy_from_slice(&index.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}
fn save(db: &Path, path: &Path, secret: &str) -> Result<u64, AppError> {
    let mut salt = [0; 32];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| unavailable())?;
    let key = key(secret, &salt)?;
    let mut out = tempfile::NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)
        .map_err(|_| storage())?;
    out.write_all(HEADER)
        .and_then(|()| out.write_all(&salt))
        .map_err(|_| storage())?;
    let mut index = 0u64;
    let mut frame = |mut bytes: Vec<u8>| {
        key.seal_in_place_append_tag(nonce(index), Aad::from(HEADER), &mut bytes)
            .map_err(|_| unavailable())?;
        if bytes.len() > MAX_FRAME {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        out.write_all(&(bytes.len() as u32).to_be_bytes())
            .and_then(|()| out.write_all(&bytes))
            .map_err(|_| storage())?;
        index += 1;
        Ok(())
    };
    export_history(db, |item| {
        frame(rmp_serde::to_vec_named(&item).map_err(|_| invalid())?)
    })?;
    frame(Vec::new())?;
    out.as_file().sync_all().map_err(|_| storage())?;
    out.persist(path).map_err(|_| storage())?;
    Ok(index - 1)
}
fn load(
    db: &Path,
    path: &Path,
    secret: &str,
    expected: Option<&[u8]>,
) -> Result<(u64, Vec<u8>), AppError> {
    let mut input = File::open(path).map_err(|_| storage())?;
    let mut header = [0; HEADER.len()];
    let mut salt = [0; 32];
    input
        .read_exact(&mut header)
        .and_then(|()| input.read_exact(&mut salt))
        .map_err(|_| damaged())?;
    if header != HEADER {
        return Err(damaged());
    }
    let key = key(secret, &salt)?;
    let mut index = 0u64;
    let mut hash = digest::Context::new(&digest::SHA256);
    hash.update(&header);
    hash.update(&salt);
    let mut verified = None;
    let mut next = || -> Result<Option<ArchiveItem>, AppError> {
        let mut len = [0; 4];
        input.read_exact(&mut len).map_err(|_| damaged())?;
        let n = u32::from_be_bytes(len) as usize;
        if !(16..=MAX_FRAME).contains(&n) {
            return Err(damaged());
        }
        let mut data = vec![0; n];
        input.read_exact(&mut data).map_err(|_| damaged())?;
        hash.update(&len);
        hash.update(&data);
        let clear = key
            .open_in_place(nonce(index), Aad::from(HEADER), &mut data)
            .map_err(|_| damaged())?;
        index += 1;
        if clear.is_empty() {
            if input.read(&mut [0]).map_err(|_| damaged())? != 0 {
                return Err(damaged());
            }
            let digest = hash.clone().finish();
            if expected.is_some_and(|known| known != digest.as_ref()) {
                return Err(conflict());
            }
            verified = Some(digest.as_ref().to_vec());
            return Ok(None);
        }
        rmp_serde::from_slice(clear)
            .map(Some)
            .map_err(|_| damaged())
    };
    let report = import_history(
        db,
        expected.is_some(),
        std::iter::from_fn(|| next().transpose()),
    )?;
    let count = serde_json::to_value(report).map_err(|_| invalid())?["clips"]
        .as_object()
        .ok_or_else(invalid)?
        .values()
        .filter_map(Value::as_u64)
        .sum();
    Ok((count, verified.ok_or_else(damaged)?))
}

pub(super) fn dialog(
    t: &Tools,
    window: &tauri::WebviewWindow,
    action: &str,
    secret: &str,
) -> Result<Option<u64>, AppError> {
    if secret.trim().is_empty() {
        return Err(invalid());
    }
    let db = t.root.join(uclip_runtime::paths::DATABASE);
    let dialog = rfd::FileDialog::new()
        .set_parent(window)
        .add_filter("UClip", &["uclip"]);
    let mut slot = t.inspection.lock().map_err(|_| unavailable())?;
    if action == "restore" {
        let preview = slot.as_ref().ok_or_else(conflict)?;
        let (count, _) = load(&db, &preview.file, secret, Some(&preview.hash))?;
        slot.take();
        return Ok(Some(count));
    }
    slot.take();
    if action == "backup" {
        let Some(path) = dialog.set_file_name("history.uclip").save_file() else {
            return Ok(None);
        };
        super::check_export_path(&t.root, &path)?;
        return save(&db, &path, secret).map(Some);
    }
    let Some(file) = dialog.pick_file() else {
        return Ok(None);
    };
    let (count, hash) = load(&db, &file, secret, None)?;
    *slot = Some(Preview { file, hash });
    Ok(Some(count))
}
#[cfg(test)]
mod tests {
    use super::*;
    use uclip_core::Storage;

    #[test]
    fn backup_authenticates_before_commit_and_preview_never_writes_live_db() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("source");
        let archive = dir.path().join("history.uclip");
        let dest = dir.path().join("destination");
        let mut source = Storage::open(&db).unwrap();
        let secret = "Only synthetic text in this test";
        let id = source.create_text(secret.to_string()).unwrap();
        source
            .capture(ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 4],
            })
            .unwrap();
        let target = Storage::open(&dest).unwrap();
        assert_eq!(save(&db, &archive, "test-passphrase").unwrap(), 2);
        let mut bytes = fs::read(&archive).unwrap();
        assert!(!bytes
            .windows(secret.len())
            .any(|part| part == secret.as_bytes()));
        let (count, digest) = load(&dest, &archive, "test-passphrase", None).unwrap();
        assert_eq!(count, 2);
        assert!(target.read_clip(&id).is_err());
        assert!(load(&dest, &archive, "wrong", Some(&digest)).is_err());
        assert!(load(&dest, &archive, "test-passphrase", Some(&[0; 32])).is_err());
        fs::write(&archive, &bytes[..bytes.len() - 20]).unwrap();
        assert!(load(&dest, &archive, "test-passphrase", Some(&digest)).is_err());
        bytes.push(0);
        fs::write(&archive, &bytes).unwrap();
        assert!(load(&dest, &archive, "test-passphrase", Some(&digest)).is_err());
        assert!(target.read_clip(&id).is_err());
        bytes.pop();
        fs::write(&archive, &bytes).unwrap();
        assert_eq!(
            load(&dest, &archive, "test-passphrase", Some(&digest))
                .unwrap()
                .0,
            2
        );
        assert_eq!(
            target.read_clip(&id).unwrap(),
            ClipPayload::Text(secret.into())
        );
        assert_eq!(load(&dest, &archive, "test-passphrase", None).unwrap().0, 0);
    }
}
