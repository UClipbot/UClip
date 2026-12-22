mod service;

use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tempfile::NamedTempFile;
use uclip_core::{
    AppError, ErrorCode, FileTicket, RemoteFileDownloadResult, RemoteFileUploadResult,
    RemoteFileUploadState, MAX_REMOTE_FILE_BYTES,
};

use super::{
    archive::{open_object, seal_object, ArchiveStore, Area, OVERHEAD},
    files::{file_name as is_safe_remote_file_name, is_symlink_or_reparse},
    lan::derive,
    transport::{decode, encode, invalid as sync_data_invalid, limit},
};

const REMOTE_FILE_BUNDLE_VERSION: u8 = 1;
const MAX_REMOTE_FILE_COUNT: usize = 256;
// Budget for MessagePack framing, version, ticket strings, and up to 256 filenames (<= 240 bytes each).
const REMOTE_FILE_METADATA_OVERHEAD: usize = 128 * 1024;
const MAX_REMOTE_FILE_PLAINTEXT: usize =
    (MAX_REMOTE_FILE_BYTES as usize) + REMOTE_FILE_METADATA_OVERHEAD;
const MAX_REMOTE_FILE_CIPHERTEXT: usize = MAX_REMOTE_FILE_PLAINTEXT + OVERHEAD;

fn invalid_input() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}

fn missing() -> AppError {
    AppError::new(ErrorCode::MissingFile)
}

fn storage() -> AppError {
    AppError::new(ErrorCode::Storage)
}

struct RemoteFileTransferGuard(Arc<AtomicBool>);

impl RemoteFileTransferGuard {
    pub fn acquire(flag: &Arc<AtomicBool>) -> Result<Self, AppError> {
        if flag
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(AppError::new(ErrorCode::Busy));
        }
        Ok(Self(flag.clone()))
    }
}

impl Drop for RemoteFileTransferGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RemoteFileItem {
    pub name: String,
    #[serde(with = "serde_bytes")]
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RemoteFileBundle {
    version: u8,
    device: String,
    token: String,
    files: Vec<RemoteFileItem>,
}

/// Verified, decrypted remote files ready to be saved to a user-selected local destination.
/// Holds the transfer concurrency guard until dropped.
pub struct DownloadedRemoteFiles {
    files: Vec<RemoteFileItem>,
    total_bytes: u64,
    _guard: Option<RemoteFileTransferGuard>,
}

impl DownloadedRemoteFiles {
    pub fn file_count(&self) -> u32 {
        self.files.len() as u32
    }

    /// Returns the single filename when this bundle contains exactly one file.
    pub fn single_file_name(&self) -> Option<&str> {
        match self.files.as_slice() {
            [single] => Some(single.name.as_str()),
            _ => None,
        }
    }

    /// Saves a single-file download to the path chosen via the native save dialog.
    /// Rejects symlinks, reparse points, and directories, and writes via a sibling temp file.
    pub fn save_single(&self, target: &Path) -> Result<RemoteFileDownloadResult, AppError> {
        let [file] = self.files.as_slice() else {
            return Err(invalid_input());
        };
        let parent = target
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(invalid_input)?;
        if !fs::metadata(parent).is_ok_and(|meta| meta.is_dir()) {
            return Err(storage());
        }
        let target_name = target
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(invalid_input)?;
        if !is_safe_remote_file_name(target_name) {
            return Err(invalid_input());
        }
        check_regular_or_absent(target)?;

        let mut temp = NamedTempFile::new_in(parent).map_err(|_| storage())?;
        temp.write_all(&file.data).map_err(|_| storage())?;
        temp.as_file().sync_all().map_err(|_| storage())?;

        // Re-check destination right before persisting so we never replace a symlink or directory.
        check_regular_or_absent(target)?;
        temp.persist(target).map_err(|_| storage())?;

        Ok(RemoteFileDownloadResult {
            cancelled: false,
            file_count: 1,
            total_bytes: file.data.len() as u64,
        })
    }

    /// Saves one or more downloaded files into a user-selected directory without ever
    /// overwriting existing files, following symlinks, or allowing path traversal.
    /// On any failure, removes every file created during this operation.
    pub fn save_to_directory(&self, dir: &Path) -> Result<RemoteFileDownloadResult, AppError> {
        if self.files.is_empty() {
            return Err(invalid_input());
        }
        if !fs::metadata(dir).is_ok_and(|meta| meta.is_dir()) {
            return Err(storage());
        }
        // Re-validate all filenames and pre-check for collisions before writing anything.
        let mut seen = HashSet::with_capacity(self.files.len());
        let mut targets = Vec::with_capacity(self.files.len());
        for file in &self.files {
            if !is_safe_remote_file_name(&file.name) || !seen.insert(file.name.to_lowercase()) {
                return Err(sync_data_invalid());
            }
            let target = dir.join(&file.name);
            if target.parent() != Some(dir) {
                return Err(sync_data_invalid());
            }
            match fs::symlink_metadata(&target) {
                Ok(_) => return Err(AppError::new(ErrorCode::DuplicateName)),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(_) => return Err(storage()),
            }
            targets.push(target);
        }

        let mut created: Vec<PathBuf> = Vec::with_capacity(targets.len());
        let write_result = (|| -> Result<(), AppError> {
            for (file, target) in self.files.iter().zip(targets) {
                let mut handle = match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                {
                    Ok(handle) => handle,
                    Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                        return Err(AppError::new(ErrorCode::DuplicateName));
                    }
                    Err(_) => return Err(storage()),
                };
                created.push(target);
                handle.write_all(&file.data).map_err(|_| storage())?;
                handle.sync_all().map_err(|_| storage())?;
            }
            Ok(())
        })();

        if let Err(error) = write_result {
            for path in created {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }

        Ok(RemoteFileDownloadResult {
            cancelled: false,
            file_count: self.file_count(),
            total_bytes: self.total_bytes,
        })
    }
}

fn check_regular_or_absent(path: &Path) -> Result<(), AppError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if is_symlink_or_reparse(&meta) || !meta.file_type().is_file() {
                return Err(invalid_input());
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(storage()),
    }
}

/// Derives an opaque `.ufile` object name from the sync group key and stable `FileTicket`.
pub(super) fn remote_file_object_name(
    group_key: &[u8; 32],
    ticket: &FileTicket,
) -> Result<String, AppError> {
    let name_key = derive(group_key, b"uclip/archive/file-name/v1")?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&name_key).map_err(|_| sync_data_invalid())?;
    mac.update(b"uclip/remote-file/v1\0");
    mac.update(ticket.device.as_bytes());
    mac.update(b"\0");
    mac.update(ticket.token.as_bytes());
    let digest = mac.finalize().into_bytes();
    Ok(format!("{digest:x}.ufile"))
}

/// Validates and reads locally authorized regular files into memory with strict 10 MiB bounds.
fn read_local_files(paths: &[String]) -> Result<Vec<RemoteFileItem>, AppError> {
    if paths.is_empty() {
        return Err(invalid_input());
    }
    if paths.len() > MAX_REMOTE_FILE_COUNT {
        return Err(limit());
    }
    let mut used_names = HashSet::with_capacity(paths.len());
    let mut items = Vec::with_capacity(paths.len());
    let mut total_bytes = 0u64;

    for raw_path in paths {
        let path = Path::new(raw_path);
        let name = path
            .file_name()
            .and_then(|part| part.to_str())
            .ok_or_else(invalid_input)?;
        if !is_safe_remote_file_name(name) || !used_names.insert(name.to_lowercase()) {
            return Err(invalid_input());
        }
        let meta = fs::symlink_metadata(path).map_err(|_| missing())?;
        if is_symlink_or_reparse(&meta) || !meta.file_type().is_file() {
            return Err(invalid_input());
        }
        let expected_len = meta.len();
        let next_total = total_bytes
            .checked_add(expected_len)
            .filter(|&sum| sum <= MAX_REMOTE_FILE_BYTES)
            .ok_or_else(limit)?;

        let mut file = File::open(path).map_err(|_| missing())?;
        let opened_meta = file.metadata().map_err(|_| missing())?;
        if !opened_meta.file_type().is_file() || opened_meta.len() != expected_len {
            return Err(missing());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if opened_meta.dev() != meta.dev() || opened_meta.ino() != meta.ino() {
                return Err(missing());
            }
        }
        let remaining = MAX_REMOTE_FILE_BYTES - total_bytes;
        let mut data = Vec::with_capacity(expected_len as usize);
        Read::by_ref(&mut file)
            .take(remaining.saturating_add(1))
            .read_to_end(&mut data)
            .map_err(|_| missing())?;
        if data.len() as u64 > remaining {
            return Err(limit());
        }
        if data.len() as u64 != expected_len {
            return Err(missing());
        }
        let after_meta = file.metadata().map_err(|_| missing())?;
        if !after_meta.file_type().is_file() || after_meta.len() != expected_len {
            return Err(missing());
        }
        total_bytes = next_total;
        items.push(RemoteFileItem {
            name: name.to_owned(),
            data,
        });
    }

    Ok(items)
}

fn validate_bundle(
    bundle: &RemoteFileBundle,
    expected_ticket: &FileTicket,
) -> Result<u64, AppError> {
    if bundle.version != REMOTE_FILE_BUNDLE_VERSION
        || bundle.device != expected_ticket.device
        || bundle.token != expected_ticket.token
        || bundle.files.is_empty()
    {
        return Err(sync_data_invalid());
    }
    if bundle.files.len() > MAX_REMOTE_FILE_COUNT {
        return Err(limit());
    }
    let mut seen = HashSet::with_capacity(bundle.files.len());
    let mut total = 0u64;
    for file in &bundle.files {
        if !is_safe_remote_file_name(&file.name) || !seen.insert(file.name.to_lowercase()) {
            return Err(sync_data_invalid());
        }
        total = total
            .checked_add(file.data.len() as u64)
            .filter(|&sum| sum <= MAX_REMOTE_FILE_BYTES)
            .ok_or_else(limit)?;
    }
    Ok(total)
}

fn read_verified_bundle(
    store: &mut dyn ArchiveStore,
    encryption_key: &[u8; 32],
    object_name: &str,
    ticket: &FileTicket,
) -> Result<Option<(RemoteFileBundle, u64)>, AppError> {
    let candidates =
        store.read_candidates(Area::Objects, object_name, MAX_REMOTE_FILE_CIPHERTEXT)?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut verified: Option<(RemoteFileBundle, u64)> = None;
    let mut first_error: Option<AppError> = None;
    for raw in candidates {
        let decoded = (|| -> Result<(RemoteFileBundle, u64), AppError> {
            if raw.len() > MAX_REMOTE_FILE_CIPHERTEXT {
                return Err(limit());
            }
            let plaintext = open_object(encryption_key, object_name, &raw)?;
            let bundle: RemoteFileBundle = decode(&plaintext)?;
            let total_bytes = validate_bundle(&bundle, ticket)?;
            Ok((bundle, total_bytes))
        })();
        match decoded {
            Ok((bundle, total_bytes)) => {
                if let Some((existing, _)) = &verified {
                    if existing != &bundle {
                        return Err(AppError::new(ErrorCode::SyncConflict));
                    }
                } else {
                    verified = Some((bundle, total_bytes));
                }
            }
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if let Some(error) = first_error {
        return Err(if verified.is_some() {
            sync_data_invalid()
        } else {
            error
        });
    }
    Ok(verified)
}

fn check_uploaded(
    store: &mut dyn ArchiveStore,
    group_key: &[u8; 32],
    ticket: &FileTicket,
) -> Result<bool, AppError> {
    let object_name = remote_file_object_name(group_key, ticket)?;
    Ok(store.object_revision(&object_name)?.is_some())
}

fn upload_bundle(
    store: &mut dyn ArchiveStore,
    group_key: &[u8; 32],
    encryption_key: &[u8; 32],
    ticket: &FileTicket,
    files: Vec<RemoteFileItem>,
) -> Result<RemoteFileUploadResult, AppError> {
    let bundle = RemoteFileBundle {
        version: REMOTE_FILE_BUNDLE_VERSION,
        device: ticket.device.clone(),
        token: ticket.token.clone(),
        files,
    };
    let total_bytes = validate_bundle(&bundle, ticket)?;
    let file_count = bundle.files.len() as u32;
    let object_name = remote_file_object_name(group_key, ticket)?;
    // A retry must not send a second copy to the server or overwrite an earlier snapshot.
    if store.object_revision(&object_name)?.is_none() {
        let plaintext = encode(&bundle, MAX_REMOTE_FILE_PLAINTEXT)?;
        let ciphertext = seal_object(encryption_key, &object_name, &plaintext)?;
        if store.create(Area::Objects, &object_name, ciphertext)? {
            return Ok(RemoteFileUploadResult {
                state: RemoteFileUploadState::Uploaded,
                file_count,
                total_bytes,
            });
        }
    }

    // Object already exists on remote: verify every candidate matches our exact bundle.
    match read_verified_bundle(store, encryption_key, &object_name, ticket)? {
        Some((existing, _)) if existing == bundle => Ok(RemoteFileUploadResult {
            state: RemoteFileUploadState::AlreadyUploaded,
            file_count,
            total_bytes,
        }),
        Some(_) => Err(AppError::new(ErrorCode::SyncConflict)),
        None => Err(sync_data_invalid()),
    }
}

fn download_bundle(
    store: &mut dyn ArchiveStore,
    group_key: &[u8; 32],
    encryption_key: &[u8; 32],
    ticket: &FileTicket,
    guard: Option<RemoteFileTransferGuard>,
) -> Result<DownloadedRemoteFiles, AppError> {
    let object_name = remote_file_object_name(group_key, ticket)?;
    let Some((bundle, total_bytes)) =
        read_verified_bundle(store, encryption_key, &object_name, ticket)?
    else {
        return Err(missing());
    };
    Ok(DownloadedRemoteFiles {
        files: bundle.files,
        total_bytes,
        _guard: guard,
    })
}

fn delete_bundle(
    store: &mut dyn ArchiveStore,
    group_key: &[u8; 32],
    ticket: &FileTicket,
) -> Result<(), AppError> {
    let object_name = remote_file_object_name(group_key, ticket)?;
    store.remove_remote_file(&object_name)
}

#[cfg(test)]
mod tests;
