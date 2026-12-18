//! Host-private temporary files for v2 binary plugin outputs.
//! Never accept paths or extensions from a plugin; only fixed host whitelisted extensions are used.
use super::PluginError as Error;
use std::{
    fs::{self, Metadata, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::{NamedTempFile, TempDir};
use uclip_core::{AppError, ErrorCode};

pub(super) const ALLOWED_EXTENSIONS: &[&str] = &[
    "bin", "txt", "png", "jpg", "gif", "webp", "bmp", "tif", "pdf", "zip", "gz", "7z", "rar",
    "zst", "xz", "bz2", "tar", "sqlite", "wav", "ogg", "flac", "mp3", "mp4",
];

const DIR_PREFIX: &str = "out-";
const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
// One output per directory, each capped at 22 MiB by the API.
const MAX_RETAINED_DIRS: usize = 16;

/// A host-created temporary file inside UClip's private plugin output directory.
/// Automatically deleted on drop unless preserved after a successful clipboard write.
pub(crate) struct PluginTempFile {
    directory: Option<TempDir>,
    path: PathBuf,
}

impl PluginTempFile {
    pub(crate) fn path_string(&self) -> Result<String, AppError> {
        self.path
            .to_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| AppError::new(ErrorCode::Storage))
    }

    pub(crate) fn preserve(&mut self) {
        if let Some(dir) = self.directory.take() {
            let _ = dir.keep();
        }
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

fn is_symlink_or_reparse(meta: &Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.is_symlink()
}

fn prune(root: &Path, max_dirs: usize, retention: Duration) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut retained = Vec::new();
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(DIR_PREFIX) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !meta.is_dir() || is_symlink_or_reparse(&meta) {
            continue;
        }
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        if modified.elapsed().is_ok_and(|age| age > retention) {
            let _ = fs::remove_dir_all(entry.path());
        } else {
            retained.push((modified, entry.path()));
        }
    }
    retained.sort_unstable_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, path) in retained.into_iter().skip(max_dirs) {
        let _ = fs::remove_dir_all(path);
    }
}

pub(super) fn clean(root: &Path) {
    let Ok(meta) = fs::symlink_metadata(root) else {
        return;
    };
    if !meta.is_dir() || is_symlink_or_reparse(&meta) {
        return;
    }
    prune(root, MAX_RETAINED_DIRS, RETENTION);
}

// The clock and the sequence belong to the host. No part of a plugin's
// data URL or output is used as a path component.
pub(super) fn file_name(extension: &'static str) -> Result<String, Error> {
    if !ALLOWED_EXTENSIONS.contains(&extension) {
        return Err(Error::Invalid);
    }
    static LAST: std::sync::Mutex<(i64, u64)> = std::sync::Mutex::new((0, 0));
    let mut last = LAST.lock().map_err(|_| Error::Storage)?;
    let now = chrono::Local::now();
    let date = now.format("%Y%m%d_%H%M%S");
    if last.0 == now.timestamp() {
        last.1 += 1;
        Ok(format!("decoded_{date}_{}.{extension}", last.1))
    } else {
        *last = (now.timestamp(), 0);
        Ok(format!("decoded_{date}.{extension}"))
    }
}

// Only the host's native Save As dialog supplies the destination. Write the
// sibling file first so a failed save never truncates an existing document.
pub(super) fn save_as(root: &Path, target: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = target.parent().ok_or(Error::Invalid)?;
    let directory = parent.canonicalize().map_err(|_| Error::Storage)?;
    if root.try_exists().map_err(|_| Error::Storage)?
        && directory.starts_with(root.canonicalize().map_err(|_| Error::Storage)?)
    {
        return Err(Error::Restricted);
    }
    match fs::symlink_metadata(target) {
        Ok(meta) if !meta.is_file() || is_symlink_or_reparse(&meta) => {
            return Err(Error::Restricted)
        }
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Error::Storage),
        _ => {}
    }
    let mut file = NamedTempFile::new_in(parent).map_err(|_| Error::Storage)?;
    file.write_all(bytes).map_err(|_| Error::Storage)?;
    file.as_file().sync_all().map_err(|_| Error::Storage)?;
    file.persist(target).map_err(|_| Error::Storage)?;
    Ok(())
}

pub(super) fn create(
    root: &Path,
    bytes: &[u8],
    extension: &'static str,
) -> Result<PluginTempFile, Error> {
    let name = file_name(extension)?;
    if bytes.is_empty() {
        return Err(Error::Failed);
    }
    if bytes.len() > super::engine::V2_MAX_IO_BYTES {
        return Err(Error::Limit);
    }
    crate::paths::prepare_directory(root)?;
    if is_symlink_or_reparse(&fs::symlink_metadata(root).map_err(|_| Error::Storage)?) {
        return Err(Error::Storage);
    }
    prune(root, MAX_RETAINED_DIRS - 1, RETENTION);

    let directory = tempfile::Builder::new()
        .prefix(DIR_PREFIX)
        .tempdir_in(root)
        .map_err(|_| Error::Storage)?;
    let path = directory.path().join(name);

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path).map_err(|_| Error::Storage)?;
    file.write_all(bytes).map_err(|_| Error::Storage)?;

    Ok(PluginTempFile {
        directory: Some(directory),
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_whitelisted_file_cleans_on_drop_and_preserves_when_requested() {
        let root = tempfile::tempdir().unwrap();
        let temp_root = root.path().join("plugin-files");

        assert_eq!(
            create(&temp_root, b"abc", "exe").err(),
            Some(Error::Invalid)
        );
        assert_eq!(
            create(&temp_root, b"abc", "../bin").err(),
            Some(Error::Invalid)
        );
        assert_eq!(create(&temp_root, b"", "bin").err(), Some(Error::Failed));

        let unpreserved_path = {
            let file = create(&temp_root, b"%PDF-1.7", "pdf").unwrap();
            let path = file.path().to_path_buf();
            assert!(path.starts_with(&temp_root));
            assert!(path
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("decoded_"));
            assert_eq!(path.extension().unwrap(), "pdf");
            assert_eq!(fs::read(&path).unwrap(), b"%PDF-1.7");
            path
        };
        assert!(!unpreserved_path.exists());

        let preserved_path = {
            let mut file = create(&temp_root, b"hello", "txt").unwrap();
            let path = file.path().to_path_buf();
            file.preserve();
            path
        };
        assert!(preserved_path.exists());
        assert_eq!(fs::read(&preserved_path).unwrap(), b"hello");
    }

    #[test]
    fn saved_copies_outlive_temporary_files_and_have_distinct_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("plugin-files");
        let contents = b"%PDF-1.7\x00";
        let first = create(&root, contents, "pdf").unwrap();
        let second = create(&root, contents, "pdf").unwrap();
        assert_ne!(first.path().file_name(), second.path().file_name());
        let target = dir.path().join(first.path().file_name().unwrap());
        assert_eq!(
            save_as(&root, first.path(), contents),
            Err(Error::Restricted)
        );
        save_as(&root, &target, contents).unwrap();
        drop(first);
        drop(second);
        assert_eq!(fs::read(&target).unwrap(), contents);
        #[cfg(unix)]
        {
            let link = dir.path().join("link.pdf");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            assert_eq!(save_as(&root, &link, b"other"), Err(Error::Restricted));
            assert_eq!(fs::read(target).unwrap(), contents);
        }
    }

    #[test]
    fn prunes_excess_and_expired_directories() {
        let root = tempfile::tempdir().unwrap();
        let temp_root = root.path().join("plugin-files");
        let mut paths = Vec::new();
        for i in 0..4 {
            let mut file = create(&temp_root, &[i as u8; 16], "bin").unwrap();
            paths.push(file.path().to_path_buf());
            file.preserve();
        }
        assert_eq!(paths.iter().filter(|p| p.exists()).count(), 4);

        prune(&temp_root, 2, RETENTION);
        let remaining: usize = paths.iter().filter(|p| p.exists()).count();
        assert_eq!(remaining, 2);

        prune(&temp_root, 2, Duration::ZERO);
        let remaining_after_expiry: usize = paths.iter().filter(|p| p.exists()).count();
        assert_eq!(remaining_after_expiry, 0);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_temp_root() {
        let root = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let link = root.path().join("plugin-files");
        std::os::unix::fs::symlink(target.path(), &link).unwrap();
        assert_eq!(create(&link, b"abc", "bin").err(), Some(Error::Storage));
    }
}
