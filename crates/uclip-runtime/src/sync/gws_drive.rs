use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use serde::Deserialize;
use uclip_core::{AppError, ErrorCode};

use super::{
    archive::{
        is_remote_file_object, ArchiveFile, ArchiveStore, Area, CandidateRead, FileRevision,
        ObjectRead, ObjectUpload, PARALLEL_READS,
    },
    cloud_http::{
        archive_missing, auth_error, conflict_error, invalid_input, proxy_error, quota_exceeded,
        rate_limited, validate_optional_proxy, MAX_ERROR_BODY_BYTES, MAX_JSON_RESPONSE_BYTES,
    },
    transport::{invalid, limit, unavailable},
};

pub(super) const GWSCLI_BIN_ENV: &str = "UCLIP_GWSCLI_BIN";
pub(super) const GWS_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(15);

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const BINARY_MIME: &str = "application/octet-stream";
const MIN_GWSCLI_VERSION: (u64, u64, u64) = (1, 0, 6);

const MAX_PATH_BYTES: usize = 512;
const MAX_PATH_SEGMENTS: usize = 16;
const MAX_SEGMENT_BYTES: usize = 128;
const MAX_DUPLICATE_FOLDERS: usize = 8;
const MAX_MANIFEST_PAGES: usize = 32;
const MAX_OBJECT_PAGES: usize = 200;
const MAX_MANIFEST_ITEMS: usize = 8_192;
// Leave room in the listing for manifests from other devices and duplicate files.
const MAX_MANIFESTS_PER_WRITER: usize = 16;
const MAX_OBJECT_ITEMS: usize = 150_000;
const MAX_NAME_CANDIDATES: usize = 16;
const PARALLEL_WRITES: usize = 4;
const OBJECT_BATCH_SIZE: usize = 16;

const META_TIMEOUT: Duration = Duration::from_secs(15);
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(120);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);
const METADATA_CACHE_TTL: Duration = Duration::from_secs(300);

const PROXY_ENV_VARS: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn cli_unavailable() -> AppError {
    AppError::new(ErrorCode::SyncCliUnavailable)
}

fn restricted_error() -> AppError {
    AppError::new(ErrorCode::Restricted)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GwsAccount {
    pub account_id: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GwsTarget {
    pub account_id: String,
    pub account_label: Option<String>,
    pub folder_path: String,
    pub folder_id: Option<String>,
}

#[derive(Clone, Debug)]
struct GwsFile {
    id: String,
    parent_id: String,
    size: Option<u64>,
    etag: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct ArchiveFolders {
    ids: Vec<String>,
    write_id: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct ResolvedFolders {
    leaf_id: Option<String>,
    write_group: Option<String>,
    manifests: ArchiveFolders,
    objects: ArchiveFolders,
}

impl ResolvedFolders {
    fn is_complete(&self) -> bool {
        self.leaf_id.is_some()
            && self.manifests.write_id.is_some()
            && self.objects.write_id.is_some()
    }

    fn area_folders(&self, area: Area) -> &ArchiveFolders {
        match area {
            Area::Manifests => &self.manifests,
            Area::Objects => &self.objects,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BinaryStamp {
    path: PathBuf,
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Default)]
pub(super) struct GwsSessionCache {
    verified_binary: Option<(Option<BinaryStamp>, Instant)>,
    folders: Option<CachedFolders>,
}

struct CachedFolders {
    account_id: String,
    path: String,
    namespace: String,
    resolved: ResolvedFolders,
    checked_at: Instant,
}

impl GwsSessionCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_all(&mut self) {
        self.verified_binary = None;
        self.folders = None;
    }

    pub fn clear_folders(&mut self) {
        self.folders = None;
    }

    fn is_binary_verified(&self, current_stamp: &Option<BinaryStamp>, now: Instant) -> bool {
        self.verified_binary
            .as_ref()
            .is_some_and(|(stamp, checked_at)| {
                stamp == current_stamp
                    && now.saturating_duration_since(*checked_at) < METADATA_CACHE_TTL
            })
    }

    fn cached_folders(
        &self,
        account_id: &str,
        folder_path: &str,
        namespace: &str,
        expected_folder_id: Option<&str>,
        now: Instant,
    ) -> Option<&ResolvedFolders> {
        self.folders
            .as_ref()
            .filter(|cached| {
                cached.account_id == account_id
                    && cached.path == folder_path
                    && cached.namespace == namespace
                    && expected_folder_id
                        .is_none_or(|id| cached.resolved.leaf_id.as_deref() == Some(id))
                    && now.saturating_duration_since(cached.checked_at) < METADATA_CACHE_TTL
            })
            .map(|cached| &cached.resolved)
    }
}

#[derive(Debug)]
pub(super) struct GwsOutput {
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

pub(super) trait GwsRunner: Send + Sync {
    fn binary_stamp(&self) -> Option<BinaryStamp> {
        None
    }

    fn run(
        &self,
        args: &[String],
        proxy_url: Option<&str>,
        timeout: Duration,
        stop: Option<&AtomicBool>,
    ) -> Result<GwsOutput, AppError>;

    fn temp_dir(&self) -> &Path;
}

pub(super) struct StdGwsRunner {
    binary: PathBuf,
    temp_dir: PathBuf,
}

impl StdGwsRunner {
    pub fn discover(data_dir: &Path) -> Result<Self, AppError> {
        let binary = resolve_gwscli_binary()?;
        let temp_dir = gws_temp_dir(data_dir);
        prepare_private_dir(&temp_dir)?;
        Ok(Self { binary, temp_dir })
    }

    #[cfg(all(test, unix))]
    pub(crate) fn with_binary(binary: PathBuf, temp_dir: PathBuf) -> Result<Self, AppError> {
        prepare_private_dir(&temp_dir)?;
        Ok(Self { binary, temp_dir })
    }
}

impl GwsRunner for StdGwsRunner {
    fn binary_stamp(&self) -> Option<BinaryStamp> {
        let meta = fs::metadata(&self.binary).ok()?;
        Some(BinaryStamp {
            path: self.binary.clone(),
            len: meta.len(),
            modified: meta.modified().ok(),
        })
    }

    fn run(
        &self,
        args: &[String],
        proxy_url: Option<&str>,
        timeout: Duration,
        stop: Option<&AtomicBool>,
    ) -> Result<GwsOutput, AppError> {
        if is_stopped(stop) {
            return Err(unavailable());
        }
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for var in PROXY_ENV_VARS {
            command.env_remove(var);
        }
        if let Some(proxy) = proxy_url {
            command.env("HTTP_PROXY", proxy);
            command.env("HTTPS_PROXY", proxy);
            command.env("http_proxy", proxy);
            command.env("https_proxy", proxy);
        }
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = command.spawn().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                cli_unavailable()
            }
            _ => unavailable(),
        })?;

        let stdout_pipe = child.stdout.take().ok_or_else(unavailable)?;
        let stderr_pipe = child.stderr.take().ok_or_else(unavailable)?;

        let (stdout_tx, stdout_rx) = std::sync::mpsc::channel();
        let (stderr_tx, stderr_rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = stdout_tx.send(read_bounded_pipe(stdout_pipe, MAX_STDOUT_BYTES));
        });
        thread::spawn(move || {
            let _ = stderr_tx.send(read_bounded_pipe(stderr_pipe, MAX_STDERR_BYTES));
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {
                    if is_stopped(stop) || Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break Err(());
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break Err(());
                }
            }
        };

        let status = match status {
            Ok(status) => status,
            Err(()) => {
                if let Ok(Ok((stderr_bytes, _))) = stderr_rx.recv_timeout(Duration::from_millis(50))
                {
                    if looks_like_proxy_error(&stderr_bytes, proxy_url) {
                        return Err(proxy_error());
                    }
                }
                return Err(unavailable());
            }
        };

        let (stdout, stdout_overflow) = stdout_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| unavailable())??;
        let (stderr, _) = stderr_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| unavailable())??;
        if stdout_overflow {
            return Err(limit());
        }
        Ok(GwsOutput {
            status: status.code(),
            stdout,
            stderr,
        })
    }

    fn temp_dir(&self) -> &Path {
        &self.temp_dir
    }
}

const MAX_STDOUT_BYTES: usize = MAX_JSON_RESPONSE_BYTES;
const MAX_STDERR_BYTES: usize = MAX_ERROR_BODY_BYTES;

fn read_bounded_pipe(mut pipe: impl Read, max_bytes: usize) -> Result<(Vec<u8>, bool), AppError> {
    let mut kept = Vec::new();
    let mut overflow = false;
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok((kept, overflow)),
            Ok(n) => {
                if !overflow {
                    let remaining = max_bytes.saturating_sub(kept.len());
                    if n <= remaining {
                        kept.extend_from_slice(&buf[..n]);
                    } else {
                        kept.extend_from_slice(&buf[..remaining]);
                        overflow = true;
                    }
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(unavailable()),
        }
    }
}

pub(super) fn gws_temp_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("gwscli-tmp")
}

pub(super) fn clean_gws_temp_dir(data_dir: &Path) {
    let dir = gws_temp_dir(data_dir);
    let Ok(meta) = fs::symlink_metadata(&dir) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(entry_meta) = fs::symlink_metadata(&path) {
            if entry_meta.file_type().is_dir() {
                let _ = fs::remove_dir_all(&path);
            } else {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

fn prepare_private_dir(dir: &Path) -> Result<(), AppError> {
    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(AppError::new(ErrorCode::Storage));
        }
    } else {
        fs::create_dir_all(dir).map_err(|_| AppError::new(ErrorCode::Storage))?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| AppError::new(ErrorCode::Storage))?;
    }
    Ok(())
}

fn resolve_gwscli_binary() -> Result<PathBuf, AppError> {
    if let Some(explicit) = env::var_os(GWSCLI_BIN_ENV) {
        if !explicit.is_empty() {
            let path = PathBuf::from(explicit);
            if is_executable_file(&path) {
                return Ok(path);
            }
            return Err(cli_unavailable());
        }
    }

    let binary_name = if cfg!(target_os = "windows") {
        "gwscli.exe"
    } else {
        "gwscli"
    };

    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(binary_name);
            if is_executable_file(&candidate) {
                return Ok(candidate);
            }
        }
    }

    for candidate in fallback_binary_candidates(binary_name) {
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }

    Err(cli_unavailable())
}

fn fallback_binary_candidates(binary_name: &str) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local").join("bin").join(binary_name));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local_app_data) = dirs::data_local_dir() {
            candidates.push(
                local_app_data
                    .join("Programs")
                    .join("gwscli")
                    .join(binary_name),
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        candidates.push(PathBuf::from("/usr/local/bin").join(binary_name));
        #[cfg(target_os = "macos")]
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(binary_name));
    }
    candidates
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Validates and normalizes a Google Drive relative folder path (relative to My Drive `'root'`).
/// Trims outer whitespace and leading/trailing slashes; rejects empty, root-only, traversal, or control characters.
pub(super) fn normalize_drive_relative_path(raw: &str) -> Result<String, AppError> {
    if raw.chars().any(char::is_control) {
        return Err(invalid_input());
    }
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty() || trimmed.len() > MAX_PATH_BYTES || trimmed.contains('\\') {
        return Err(invalid_input());
    }
    let mut segments = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty()
            || segment.len() > MAX_SEGMENT_BYTES
            || segment == "."
            || segment == ".."
            || segment.trim().is_empty()
            || segment != segment.trim()
        {
            return Err(invalid_input());
        }
        segments.push(segment);
    }
    if segments.is_empty() || segments.len() > MAX_PATH_SEGMENTS {
        return Err(invalid_input());
    }
    Ok(segments.join("/"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SearchFilesResponse {
    #[serde(default)]
    files: Vec<GwsFileMetadata>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GwsFileMetadata {
    id: Option<String>,
    title: Option<String>,
    mime_type: Option<String>,
    file_size: Option<String>,
    etag: Option<String>,
    parent_id: Option<String>,
    can_add_children: Option<bool>,
    read_only: Option<bool>,
    created_time: Option<String>,
    trashed: Option<bool>,
    shared_drive_id: Option<String>,
    capabilities: Option<GwsCapabilities>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GwsCapabilities {
    can_add_children: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserProfileResponse {
    email_address: Option<String>,
    name: Option<String>,
}

pub(super) struct GwsDrive {
    runner: std::sync::Arc<dyn GwsRunner>,
    proxy_url: Option<String>,
    target: GwsTarget,
    folders: ResolvedFolders,
    manifests: Mutex<HashMap<String, Vec<GwsFile>>>,
    objects: Mutex<HashMap<String, Vec<GwsFile>>>,
    manifests_listed: AtomicBool,
    objects_listed: AtomicBool,
    retry_after_secs: std::sync::atomic::AtomicU64,
    stop: Option<std::sync::Arc<AtomicBool>>,
}

impl GwsDrive {
    #[allow(clippy::too_many_arguments)]
    pub fn connect(
        data_dir: &Path,
        folder_path: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
        expected_folder_id: Option<&str>,
        read_only: bool,
        require_established: bool,
        session_cache: Option<&mut GwsSessionCache>,
        stop: Option<std::sync::Arc<AtomicBool>>,
    ) -> Result<Self, AppError> {
        let runner: std::sync::Arc<dyn GwsRunner> =
            std::sync::Arc::new(StdGwsRunner::discover(data_dir)?);
        Self::connect_with_runner(
            runner,
            folder_path,
            proxy_url,
            namespace,
            expected_account_id,
            expected_folder_id,
            read_only,
            require_established,
            session_cache,
            stop,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn connect_with_runner(
        runner: std::sync::Arc<dyn GwsRunner>,
        folder_path: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
        expected_folder_id: Option<&str>,
        read_only: bool,
        require_established: bool,
        mut session_cache: Option<&mut GwsSessionCache>,
        stop: Option<std::sync::Arc<AtomicBool>>,
    ) -> Result<Self, AppError> {
        let stop_ref = stop.as_deref();
        let folder_path = normalize_drive_relative_path(folder_path)?;
        let proxy_url = validate_optional_proxy(proxy_url)?;
        let now = Instant::now();

        // 1. Verify gwscli binary version (cached per unchanged binary in session_cache).
        let current_stamp = runner.binary_stamp();
        let version_verified = session_cache
            .as_deref()
            .is_some_and(|cache| cache.is_binary_verified(&current_stamp, now));
        if !version_verified {
            verify_gwscli_version(runner.as_ref(), proxy_url.as_deref(), stop_ref)?;
            if let Some(cache) = session_cache.as_deref_mut() {
                cache.verified_binary = Some((current_stamp, now));
            }
        }

        // Each process uses the current gwscli login, even when folder metadata is cached.
        let account = fetch_account(runner.as_ref(), proxy_url.as_deref(), stop_ref)?;
        if expected_account_id.is_some_and(|id| !id.eq_ignore_ascii_case(&account.account_id)) {
            if let Some(cache) = session_cache.as_deref_mut() {
                cache.clear_folders();
            }
            return Err(archive_missing());
        }

        let cached = session_cache
            .as_deref()
            .filter(|_| !read_only)
            .and_then(|cache| {
                cache.cached_folders(
                    &account.account_id,
                    &folder_path,
                    namespace,
                    expected_folder_id,
                    now,
                )
            });
        let folders = if let Some(cached) = cached {
            cached.clone()
        } else {
            let resolved = resolve_archive_folders(
                runner.as_ref(),
                proxy_url.as_deref(),
                &account.account_id,
                &folder_path,
                namespace,
                expected_folder_id,
                read_only,
                require_established,
                stop_ref,
            )?;
            verify_account(
                runner.as_ref(),
                proxy_url.as_deref(),
                &account.account_id,
                stop_ref,
            )?;
            if !read_only && resolved.is_complete() {
                if let Some(cache) = session_cache {
                    cache.folders = Some(CachedFolders {
                        account_id: account.account_id.clone(),
                        path: folder_path.clone(),
                        namespace: namespace.to_owned(),
                        resolved: resolved.clone(),
                        checked_at: now,
                    });
                }
            }
            resolved
        };

        let target = GwsTarget {
            account_id: account.account_id,
            account_label: account.label,
            folder_path,
            folder_id: folders.leaf_id.clone(),
        };

        Ok(Self {
            runner,
            proxy_url,
            target,
            folders,
            manifests: Mutex::new(HashMap::new()),
            objects: Mutex::new(HashMap::new()),
            manifests_listed: AtomicBool::new(false),
            objects_listed: AtomicBool::new(false),
            retry_after_secs: std::sync::atomic::AtomicU64::new(0),
            stop,
        })
    }

    pub fn target(&self) -> &GwsTarget {
        &self.target
    }

    pub fn has_write_layout(&self) -> bool {
        self.folders.is_complete()
    }

    pub fn probe_write(&self) -> Result<(), AppError> {
        for (area, name) in [
            (Area::Objects, "uclip-write-check.clip"),
            (Area::Manifests, "uclip-write-check.idx"),
        ] {
            let parent = self
                .folders
                .area_folders(area)
                .write_id
                .as_deref()
                .ok_or_else(archive_missing)?;
            let mut listed = self.query_files(area, Some(name), None)?;
            let prior = listed.remove(name).unwrap_or_default();
            // Bound leftovers when a workspace requires interactive approval to trash files.
            if prior.iter().filter(|file| file.parent_id == parent).count() >= MAX_NAME_CANDIDATES {
                return Err(AppError::new(ErrorCode::SyncManifestCleanup));
            }
            self.verify_write_target(area, None)?;
            let probe = self.upload(name, b"UClip connection check\n", parent, None)?;
            let _ = self
                .verify_write_target(area, None)
                .and_then(|()| self.trash_file(&probe.id, parent));
        }
        Ok(())
    }

    pub fn retry_after(&self) -> Option<Duration> {
        let secs = self.retry_after_secs.load(Ordering::Acquire);
        (secs > 0).then(|| Duration::from_secs(secs))
    }

    fn map_index(&self, area: Area) -> &Mutex<HashMap<String, Vec<GwsFile>>> {
        match area {
            Area::Manifests => &self.manifests,
            Area::Objects => &self.objects,
        }
    }

    fn area_listed(&self, area: Area) -> &AtomicBool {
        match area {
            Area::Manifests => &self.manifests_listed,
            Area::Objects => &self.objects_listed,
        }
    }

    fn stop_ref<'a>(&'a self, override_stop: Option<&'a AtomicBool>) -> Option<&'a AtomicBool> {
        override_stop.or(self.stop.as_deref())
    }

    fn verify_account(&self, stop: Option<&AtomicBool>) -> Result<(), AppError> {
        verify_account(
            self.runner.as_ref(),
            self.proxy_url.as_deref(),
            &self.target.account_id,
            self.stop_ref(stop),
        )
    }

    fn verify_write_target(&self, area: Area, stop: Option<&AtomicBool>) -> Result<(), AppError> {
        self.verify_account(stop)?;
        let leaf = self
            .folders
            .leaf_id
            .as_deref()
            .ok_or_else(archive_missing)?;
        let group = self
            .folders
            .write_group
            .as_deref()
            .ok_or_else(archive_missing)?;
        let parent = self
            .folders
            .area_folders(area)
            .write_id
            .as_deref()
            .ok_or_else(archive_missing)?;
        let stop = self.stop_ref(stop);
        for (id, expected_parent) in [(leaf, None), (group, Some(leaf)), (parent, Some(group))] {
            verify_folder_metadata(
                self.runner.as_ref(),
                self.proxy_url.as_deref(),
                id,
                expected_parent,
                stop,
            )?;
        }
        Ok(())
    }

    fn trash_file(&self, id: &str, parent: &str) -> Result<(), AppError> {
        let Some(meta) = self.fetch_file_metadata(id, None)? else {
            return Ok(());
        };
        if meta.trashed == Some(true) {
            return Ok(());
        }
        if meta.id.as_deref() != Some(id) || meta.parent_id.is_none() {
            return Err(AppError::new(ErrorCode::SyncManifestCleanup));
        }
        if meta.parent_id.as_deref() != Some(parent) {
            return Ok(());
        }
        self.trash_by_id(id, CLEANUP_TIMEOUT).map_err(|_| {
            if is_stopped(self.stop_ref(None)) {
                unavailable()
            } else {
                AppError::new(ErrorCode::SyncManifestCleanup)
            }
        })
    }

    fn trash_by_id(&self, id: &str, timeout: Duration) -> Result<(), AppError> {
        let args = vec![
            "drive".into(),
            "trash_file".into(),
            "--fileId".into(),
            id.to_owned(),
        ];
        match self.run_checked(&args, timeout, None) {
            Err(error) if error.code == ErrorCode::NotFound => Ok(()),
            result => result.map(|_| ()),
        }
    }

    fn run_checked(
        &self,
        args: &[String],
        timeout: Duration,
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<u8>, AppError> {
        run_gws_checked(
            self.runner.as_ref(),
            args,
            self.proxy_url.as_deref(),
            timeout,
            self.stop_ref(stop),
        )
    }

    fn query_files(
        &self,
        area: Area,
        logical_name: Option<&str>,
        stop: Option<&AtomicBool>,
    ) -> Result<HashMap<String, Vec<GwsFile>>, AppError> {
        let folder_ids = &self.folders.area_folders(area).ids;
        if folder_ids.is_empty() {
            return Ok(HashMap::new());
        }
        if let Some(name) = logical_name {
            if !is_safe_archive_name(name) {
                return Err(invalid());
            }
        }
        let max_pages = match area {
            Area::Manifests => MAX_MANIFEST_PAGES,
            Area::Objects => MAX_OBJECT_PAGES,
        };
        let max_items = match area {
            Area::Manifests => MAX_MANIFEST_ITEMS,
            Area::Objects => MAX_OBJECT_ITEMS,
        };

        let mut grouped: HashMap<String, Vec<GwsFile>> = HashMap::new();
        let mut seen_ids: HashSet<String> = HashSet::new();

        for folder_id in folder_ids {
            let query = match logical_name {
                Some(name) => format!(
                    "parentId = '{}' and title = '{}' and trashed = false",
                    escape_query_value(folder_id),
                    escape_query_value(name)
                ),
                None => format!(
                    "parentId = '{}' and trashed = false",
                    escape_query_value(folder_id)
                ),
            };
            let mut seen_tokens: HashSet<String> = HashSet::new();
            let mut next_token: Option<String> = None;
            let mut finished = false;

            for _ in 0..max_pages {
                let mut args = vec![
                    "drive".into(),
                    "search_files".into(),
                    "--query".into(),
                    query.clone(),
                    "--excludeContentSnippets".into(),
                    "--pageSize".into(),
                    "1000".into(),
                ];
                if let Some(token) = &next_token {
                    args.push("--pageToken".into());
                    args.push(token.clone());
                }
                let stdout = self.run_checked(&args, SEARCH_TIMEOUT, stop)?;
                let page: SearchFilesResponse =
                    serde_json::from_slice(&stdout).map_err(|_| invalid())?;
                for item in page.files {
                    if item.trashed == Some(true) {
                        continue;
                    }
                    if item.mime_type.as_deref() == Some(FOLDER_MIME) {
                        continue;
                    }
                    if let Some(parent) = item.parent_id.as_deref() {
                        if parent != folder_id {
                            continue;
                        }
                    }
                    let Some(id) = item.id.filter(|id| is_valid_id(id)) else {
                        continue;
                    };
                    let Some(name) = item.title else {
                        continue;
                    };
                    let matches = match logical_name {
                        Some(_) => area.matches_lookup(&name),
                        None => area.matches(&name),
                    };
                    if !matches {
                        continue;
                    }
                    if let Some(expected) = logical_name {
                        if name != expected {
                            continue;
                        }
                    }
                    if !seen_ids.insert(id.clone()) {
                        continue;
                    }
                    if seen_ids.len() > max_items {
                        return Err(limit());
                    }
                    let size = item
                        .file_size
                        .as_deref()
                        .and_then(|s| s.parse::<u64>().ok());
                    grouped.entry(name).or_default().push(GwsFile {
                        id,
                        parent_id: folder_id.clone(),
                        size,
                        etag: item.etag.filter(|v| !v.is_empty()),
                    });
                }
                match page.next_page_token.filter(|t| !t.is_empty()) {
                    Some(token) => {
                        if !seen_tokens.insert(token.clone()) {
                            return Err(invalid());
                        }
                        next_token = Some(token);
                    }
                    None => {
                        finished = true;
                        break;
                    }
                }
            }
            if !finished {
                return Err(limit());
            }
        }
        Ok(grouped)
    }

    fn candidates_for(
        &self,
        area: Area,
        name: &str,
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<GwsFile>, AppError> {
        if let Some(files) = self
            .map_index(area)
            .lock()
            .map_err(|_| unavailable())?
            .get(name)
            .cloned()
        {
            return Ok(files);
        }
        if self.area_listed(area).load(Ordering::Acquire) && area.matches(name) {
            return Ok(Vec::new());
        }
        let mut queried = self.query_files(area, Some(name), stop)?;
        let files = queried.remove(name).unwrap_or_default();
        if !files.is_empty() {
            self.map_index(area)
                .lock()
                .map_err(|_| unavailable())?
                .insert(name.to_owned(), files.clone());
        }
        Ok(files)
    }

    fn download_id(
        &self,
        id: &str,
        bound: usize,
        stop: Option<&AtomicBool>,
    ) -> Result<Option<Vec<u8>>, AppError> {
        let scratch = tempfile::Builder::new()
            .prefix("dl-")
            .tempdir_in(self.runner.temp_dir())
            .map_err(|_| AppError::new(ErrorCode::Storage))?;
        let dest_path = scratch.path().join("blob.bin");
        let args = vec![
            "drive".into(),
            "download_file_content".into(),
            "--fileId".into(),
            id.to_owned(),
            "--destinationPath".into(),
            dest_path.to_string_lossy().into_owned(),
        ];
        match self.run_checked(&args, TRANSFER_TIMEOUT, stop) {
            Ok(_) => {}
            Err(error) if error.code == ErrorCode::NotFound => return Ok(None),
            Err(error) => return Err(error),
        }
        let file_meta = fs::symlink_metadata(&dest_path).map_err(|_| invalid())?;
        if !file_meta.file_type().is_file() {
            return Err(invalid());
        }
        if file_meta.len() > bound as u64 {
            return Err(limit());
        }
        let mut bytes = Vec::with_capacity(file_meta.len() as usize);
        fs::File::open(&dest_path)
            .map_err(|_| invalid())?
            .take((bound as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|_| invalid())?;
        if bytes.len() > bound {
            return Err(limit());
        }
        Ok(Some(bytes))
    }

    fn read_all_candidates(
        &self,
        area: Area,
        name: &str,
        bound: usize,
        stop: Option<&AtomicBool>,
    ) -> CandidateRead {
        let files = self.candidates_for(area, name, stop)?;
        if files.len() > MAX_NAME_CANDIDATES {
            return Err(limit());
        }
        let mut remaining = bound.saturating_mul(2);
        let mut payloads = Vec::with_capacity(files.len());
        for file in files {
            let read_bound = bound.min(remaining);
            if file.size.is_some_and(|size| size > read_bound as u64) {
                return Err(limit());
            }
            if let Some(bytes) = self.download_id(&file.id, read_bound, stop)? {
                remaining = remaining.saturating_sub(bytes.len());
                payloads.push(bytes);
            }
        }
        Ok(payloads)
    }

    fn record_uploaded(&self, area: Area, name: &str, file: GwsFile) {
        if let Ok(mut index) = self.map_index(area).lock() {
            let entry = index.entry(name.to_owned()).or_default();
            if !entry.iter().any(|existing| existing.id == file.id) {
                entry.push(file);
            }
        }
    }

    fn fetch_file_metadata(
        &self,
        id: &str,
        stop: Option<&AtomicBool>,
    ) -> Result<Option<GwsFileMetadata>, AppError> {
        let args = vec![
            "drive".into(),
            "get_file_metadata".into(),
            "--fileId".into(),
            id.to_owned(),
            "--excludeContentSnippets".into(),
        ];
        match self.run_checked(&args, META_TIMEOUT, stop) {
            Ok(stdout) => serde_json::from_slice(&stdout)
                .map(Some)
                .map_err(|_| invalid()),
            Err(error) if error.code == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn verify_created_metadata(
        &self,
        meta: GwsFileMetadata,
        canonical_parent: &str,
        name: &str,
        data: &[u8],
        stop: Option<&AtomicBool>,
    ) -> Result<GwsFile, AppError> {
        if meta.trashed == Some(true) || meta.mime_type.as_deref() == Some(FOLDER_MIME) {
            return Err(invalid());
        }
        let id = meta.id.filter(|id| is_valid_id(id)).ok_or_else(invalid)?;
        if meta.title.as_deref() != Some(name) {
            return Err(invalid());
        }
        if let Some(parent) = meta.parent_id.as_deref() {
            if parent != canonical_parent {
                return Err(invalid());
            }
        }
        let mut size = meta
            .file_size
            .as_deref()
            .and_then(|s| s.parse::<u64>().ok());
        let mut etag = meta.etag.filter(|v| !v.is_empty());

        if size.is_none() {
            // Confirm completeness when `create_file` omits `fileSize`: check metadata first, then read back if still absent.
            if let Some(fresh) = self.fetch_file_metadata(&id, stop)? {
                if fresh.trashed == Some(true) || fresh.title.as_deref() != Some(name) {
                    return Err(invalid());
                }
                size = fresh
                    .file_size
                    .as_deref()
                    .and_then(|s| s.parse::<u64>().ok());
                if etag.is_none() {
                    etag = fresh.etag.filter(|v| !v.is_empty());
                }
            }
        }

        match size {
            Some(sz) if sz == data.len() as u64 => Ok(GwsFile {
                id,
                parent_id: canonical_parent.to_owned(),
                size: Some(sz),
                etag,
            }),
            Some(_) => Err(invalid()),
            None => {
                let Some(remote_bytes) = self.download_id(&id, data.len(), stop)? else {
                    return Err(invalid());
                };
                if remote_bytes != data {
                    return Err(conflict_error());
                }
                Ok(GwsFile {
                    id,
                    parent_id: canonical_parent.to_owned(),
                    size: Some(data.len() as u64),
                    etag,
                })
            }
        }
    }

    /// Recovers after an unknown transport/timeout outcome during `create_file`.
    /// Re-queries by exact title and verifies stored bytes before confirming or delegating to Archive verification.
    fn recover_after_unknown_upload(
        &self,
        area: Area,
        name: &str,
        data: &[u8],
        original_error: AppError,
        stop: Option<&AtomicBool>,
    ) -> Result<bool, AppError> {
        let mut queried = match self.query_files(area, Some(name), stop) {
            Ok(queried) => queried,
            Err(error) if error.code == ErrorCode::SyncConnection => return Err(original_error),
            Err(error) => return Err(error),
        };
        let files = queried.remove(name).unwrap_or_default();
        if files.is_empty() {
            return Err(original_error);
        }
        if files.len() > MAX_NAME_CANDIDATES {
            return Err(limit());
        }
        let mut exact_match: Option<GwsFile> = None;
        let mut other_present = false;
        let mut surviving = Vec::with_capacity(files.len());
        for file in files {
            if file.size.is_some_and(|sz| sz != data.len() as u64) {
                other_present = true;
                surviving.push(file);
                continue;
            }
            match self.download_id(&file.id, data.len(), stop) {
                Ok(Some(remote_bytes)) if remote_bytes == data => {
                    if exact_match.is_none() {
                        exact_match = Some(file.clone());
                    }
                    surviving.push(file);
                }
                Ok(Some(_)) => {
                    other_present = true;
                    surviving.push(file);
                }
                Ok(None) => {}
                Err(error) if error.code == ErrorCode::LimitExceeded => {
                    // Remote file exists and is strictly larger than our payload -> distinct candidate.
                    other_present = true;
                    surviving.push(file);
                }
                Err(error) if error.code == ErrorCode::SyncConnection => {
                    return Err(original_error);
                }
                Err(error) => return Err(error),
            }
        }
        if surviving.is_empty() {
            return Err(original_error);
        }
        if let Ok(mut index) = self.map_index(area).lock() {
            index.insert(name.to_owned(), surviving);
        }
        if exact_match.is_some() && !other_present {
            return Ok(true);
        }
        match area {
            Area::Objects => {
                // Let Archive decrypt and semantically compare all candidates (handles concurrent uploads with distinct nonces).
                Ok(false)
            }
            Area::Manifests => Err(conflict_error()),
        }
    }

    fn create_one(
        &self,
        area: Area,
        name: &str,
        data: Vec<u8>,
        stop: Option<&AtomicBool>,
    ) -> Result<bool, AppError> {
        if data.is_empty() || !is_safe_archive_name(name) {
            return Err(invalid());
        }
        if !self.candidates_for(area, name, stop)?.is_empty() {
            return Ok(false);
        }
        let canonical_parent = self
            .folders
            .area_folders(area)
            .write_id
            .as_deref()
            .ok_or_else(archive_missing)?;

        match self.upload(name, &data, canonical_parent, stop) {
            Ok(file) => {
                self.record_uploaded(area, name, file);
                Ok(true)
            }
            Err(error) if error.code == ErrorCode::SyncConnection => {
                self.recover_after_unknown_upload(area, name, &data, error, stop)
            }
            Err(error) => Err(error),
        }
    }

    fn upload(
        &self,
        name: &str,
        data: &[u8],
        parent: &str,
        stop: Option<&AtomicBool>,
    ) -> Result<GwsFile, AppError> {
        let scratch = tempfile::Builder::new()
            .prefix("up-")
            .tempdir_in(self.runner.temp_dir())
            .map_err(|_| AppError::new(ErrorCode::Storage))?;
        let upload_path = scratch.path().join("upload.bin");
        write_private_file(&upload_path, data)?;

        let args = vec![
            "drive".into(),
            "create_file".into(),
            "--title".into(),
            name.to_owned(),
            "--parentId".into(),
            parent.to_owned(),
            "--contentMimeType".into(),
            BINARY_MIME.into(),
            "--disableConversionToGoogleType".into(),
            "--filePath".into(),
            upload_path.to_string_lossy().into_owned(),
        ];
        let stdout = self.run_checked(&args, TRANSFER_TIMEOUT, stop)?;
        let meta = serde_json::from_slice(&stdout).map_err(|_| invalid())?;
        self.verify_created_metadata(meta, parent, name, data, stop)
    }
}

impl ArchiveStore for GwsDrive {
    fn list(&mut self, area: Area) -> Result<Vec<ArchiveFile>, AppError> {
        let grouped = self.query_files(area, None, None)?;
        let mut files = Vec::with_capacity(grouped.len());
        for (name, candidates) in &grouped {
            files.push(ArchiveFile {
                name: name.clone(),
                revision: combined_revision(candidates),
            });
        }
        *self.map_index(area).lock().map_err(|_| unavailable())? = grouped;
        self.area_listed(area).store(true, Ordering::Release);
        Ok(files)
    }

    fn object_revision(&mut self, name: &str) -> Result<Option<FileRevision>, AppError> {
        let files = self.candidates_for(Area::Objects, name, None)?;
        if files.is_empty() {
            return Ok(None);
        }
        Ok(Some(combined_revision(&files)))
    }

    fn read(&mut self, area: Area, name: &str, bound: usize) -> Result<Option<Vec<u8>>, AppError> {
        self.verify_account(None)?;
        let mut candidates = self.read_all_candidates(area, name, bound, None)?;
        match candidates.len() {
            0 => Ok(None),
            1 => Ok(candidates.pop()),
            _ => Err(conflict_error()),
        }
    }

    fn read_candidates(
        &mut self,
        area: Area,
        name: &str,
        bound: usize,
    ) -> Result<Vec<Vec<u8>>, AppError> {
        self.verify_account(None)?;
        self.read_all_candidates(area, name, bound, None)
    }

    fn read_batch_size(&self) -> usize {
        PARALLEL_READS
    }

    fn read_objects(
        &mut self,
        names: &[String],
        bound: usize,
        stopped: Option<&AtomicBool>,
    ) -> Vec<ObjectRead> {
        self.read_object_candidates(names, bound, stopped)
            .into_iter()
            .map(|res| {
                let mut items = res?;
                match items.len() {
                    0 => Ok(None),
                    1 => Ok(items.pop()),
                    _ => Err(conflict_error()),
                }
            })
            .collect()
    }

    fn read_object_candidates(
        &mut self,
        names: &[String],
        bound: usize,
        stopped: Option<&AtomicBool>,
    ) -> Vec<CandidateRead> {
        let this = &*self;
        let stop = this.stop_ref(stopped);
        let mut results = Vec::with_capacity(names.len());
        let mut offset = 0;
        while offset < names.len() {
            if is_stopped(stop) {
                results.extend((offset..names.len()).map(|_| Err(unavailable())));
                break;
            }
            if let Err(error) = this.verify_account(stop) {
                results.extend((offset..names.len()).map(|_| Err(error.clone())));
                break;
            }
            let end = (offset + PARALLEL_READS).min(names.len());
            let chunk = &names[offset..end];
            let batch = thread::scope(|scope| {
                let jobs: Vec<_> = chunk
                    .iter()
                    .map(|name| {
                        thread::Builder::new().spawn_scoped(scope, move || {
                            if is_stopped(stop) {
                                return Err(unavailable());
                            }
                            this.read_all_candidates(Area::Objects, name, bound, stop)
                        })
                    })
                    .collect();
                jobs.into_iter()
                    .map(|job| {
                        job.map_err(|_| unavailable())?
                            .join()
                            .map_err(|_| unavailable())?
                    })
                    .collect::<Vec<_>>()
            });
            let fatal = batch.iter().find_map(|res| match res {
                Err(error) if is_fatal_batch_error(error) => Some(error.clone()),
                _ => None,
            });
            results.extend(batch);
            offset = end;
            if let Some(error) = fatal {
                results.extend((offset..names.len()).map(|_| Err(error.clone())));
                break;
            }
        }
        results
    }

    fn create(&mut self, area: Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        self.verify_write_target(area, None)?;
        self.create_one(area, name, data, None)
    }

    fn object_batch_size(&self) -> usize {
        OBJECT_BATCH_SIZE
    }

    fn create_objects(
        &mut self,
        objects: Vec<ObjectUpload>,
        stopped: Option<&AtomicBool>,
    ) -> Vec<Result<bool, AppError>> {
        let this = &*self;
        let stop = this.stop_ref(stopped);
        let mut remaining = objects.into_iter();
        let mut results = Vec::new();
        let mut failure: Option<AppError> = None;
        while remaining.len() > 0 && failure.is_none() && !is_stopped(stop) {
            if let Err(error) = this.verify_write_target(Area::Objects, stop) {
                failure = Some(error);
                break;
            }
            let chunk: Vec<_> = remaining.by_ref().take(PARALLEL_WRITES).collect();
            let completed = thread::scope(|scope| {
                let jobs: Vec<_> = chunk
                    .into_iter()
                    .map(|object| {
                        thread::Builder::new().spawn_scoped(scope, move || {
                            if is_stopped(stop) {
                                return Err(unavailable());
                            }
                            this.create_one(Area::Objects, &object.name, object.data, stop)
                        })
                    })
                    .collect();
                jobs.into_iter()
                    .map(|job| {
                        job.map_err(|_| unavailable())?
                            .join()
                            .map_err(|_| unavailable())?
                    })
                    .collect::<Vec<_>>()
            });
            failure = completed.iter().find_map(|res| match res {
                Err(error) if is_fatal_batch_error(error) => Some(error.clone()),
                _ => None,
            });
            results.extend(completed);
        }
        results.extend(remaining.map(|_| Err(failure.clone().unwrap_or_else(unavailable))));
        results
    }

    fn remove_manifest(&mut self, name: &str) -> Result<(), AppError> {
        if is_stopped(self.stop_ref(None)) {
            return Err(unavailable());
        }
        let parent = self
            .folders
            .manifests
            .write_id
            .as_deref()
            .ok_or_else(archive_missing)?;
        let files = self
            .manifests
            .lock()
            .map_err(|_| unavailable())?
            .get(name)
            .cloned()
            .unwrap_or_default();
        for file in files.into_iter().filter(|file| file.parent_id == parent) {
            self.verify_write_target(Area::Manifests, None)?;
            self.trash_file(&file.id, parent)?;
        }
        Ok(())
    }

    fn remove_remote_file(&mut self, name: &str) -> Result<(), AppError> {
        if is_stopped(self.stop_ref(None)) {
            return Err(unavailable());
        }
        if !is_remote_file_object(name) {
            return Err(invalid());
        }
        self.objects.lock().map_err(|_| unavailable())?.remove(name);
        self.verify_account(None)?;
        let parent = self
            .folders
            .objects
            .write_id
            .as_deref()
            .ok_or_else(archive_missing)?;
        let files = self
            .query_files(Area::Objects, Some(name), None)?
            .remove(name)
            .unwrap_or_default();
        if files.len() > MAX_NAME_CANDIDATES {
            return Err(limit());
        }
        // Legacy sibling folders are read-only. Do not partially remove a shared snapshot.
        if files.iter().any(|file| file.parent_id != parent) {
            return Err(conflict_error());
        }
        for file in files {
            self.verify_write_target(Area::Objects, None)?;
            let Some(meta) = self.fetch_file_metadata(&file.id, None)? else {
                continue;
            };
            if meta.trashed == Some(true) {
                continue;
            }
            if meta.id.as_deref() != Some(file.id.as_str())
                || matches!(meta.mime_type.as_deref(), None | Some(FOLDER_MIME))
                || meta.parent_id.as_deref() != Some(parent)
                || meta.title.as_deref() != Some(name)
            {
                return Err(conflict_error());
            }
            self.trash_by_id(&file.id, TRANSFER_TIMEOUT)?;
        }
        Ok(())
    }

    fn manifest_backlog_limit(&self) -> Option<usize> {
        Some(MAX_MANIFESTS_PER_WRITER)
    }
}

fn write_private_file(path: &Path, data: &[u8]) -> Result<(), AppError> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(|_| AppError::new(ErrorCode::Storage))?
    };
    #[cfg(not(unix))]
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| AppError::new(ErrorCode::Storage))?;
    file.write_all(data)
        .map_err(|_| AppError::new(ErrorCode::Storage))?;
    file.flush()
        .map_err(|_| AppError::new(ErrorCode::Storage))?;
    Ok(())
}

fn verify_gwscli_version(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<(), AppError> {
    let args = vec!["version".into()];
    let output = runner.run(&args, proxy_url, META_TIMEOUT, stop)?;
    if output.status != Some(0) {
        return Err(cli_unavailable());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let version = parse_gwscli_version(&text).ok_or_else(cli_unavailable)?;
    if version < MIN_GWSCLI_VERSION {
        return Err(cli_unavailable());
    }
    Ok(())
}

fn parse_gwscli_version(text: &str) -> Option<(u64, u64, u64)> {
    for token in text.split_whitespace() {
        let token = token.trim_start_matches('v');
        let mut parts = token.split('.');
        let (Some(major), Some(minor), Some(patch)) = (
            parts.next().and_then(|s| s.parse::<u64>().ok()),
            parts.next().and_then(|s| s.parse::<u64>().ok()),
            parts.next().and_then(|s| s.parse::<u64>().ok()),
        ) else {
            continue;
        };
        return Some((major, minor, patch));
    }
    None
}

fn fetch_account(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<GwsAccount, AppError> {
    let status_args = vec!["auth".into(), "status".into()];
    let output = runner.run(&status_args, proxy_url, META_TIMEOUT, stop)?;
    if output.status != Some(0) {
        return Err(classify_gws_error(
            &output.stdout,
            &output.stderr,
            proxy_url,
        ));
    }
    let combined_lower = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
    .to_ascii_lowercase();
    if looks_logged_out(&combined_lower) {
        return Err(auth_error());
    }
    if let Some(account) = parse_account_from_auth_status(&output.stdout) {
        return Ok(account);
    }

    // Fallback: structured JSON user profile when `auth status` succeeded without exposing an email.
    let profile_args = vec!["people".into(), "get_user_profile".into()];
    let stdout =
        run_gws_checked(runner, &profile_args, proxy_url, META_TIMEOUT, stop).map_err(|error| {
            if error.code == ErrorCode::SyncAuthentication {
                AppError::new(ErrorCode::SyncCliProfileRequired)
            } else {
                error
            }
        })?;
    let profile: UserProfileResponse = serde_json::from_slice(&stdout).map_err(|_| auth_error())?;
    let email = profile
        .email_address
        .filter(|value| is_valid_email(value))
        .ok_or_else(auth_error)?;
    let label = profile
        .name
        .filter(|value| is_safe_label(value))
        .map(|name| format!("{name} ({email})"))
        .filter(|value| value.len() <= 256)
        .or_else(|| Some(email.clone()));
    Ok(GwsAccount {
        account_id: email.to_ascii_lowercase(),
        label,
    })
}

fn verify_account(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    expected: &str,
    stop: Option<&AtomicBool>,
) -> Result<(), AppError> {
    let account = fetch_account(runner, proxy_url, stop)?;
    if !expected.eq_ignore_ascii_case(&account.account_id) {
        return Err(archive_missing());
    }
    Ok(())
}

fn looks_logged_out(lower: &str) -> bool {
    lower.contains("no logged in user")
        || lower.contains("not logged in")
        || lower.contains("not authenticated")
        || lower.contains("no active account")
        || lower.contains("logged out")
        || lower.contains("invalid_grant")
        || lower.contains("token has been revoked")
        || lower.contains("please run `gwscli auth login")
        || lower.contains("please run 'gwscli auth login")
}

fn parse_account_from_auth_status(stdout: &[u8]) -> Option<GwsAccount> {
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(stdout) {
        if let Some(email) = extract_email_from_json(&value) {
            return Some(GwsAccount {
                account_id: email.to_ascii_lowercase(),
                label: Some(email),
            });
        }
    }
    let text = std::str::from_utf8(stdout).ok()?;
    // First pass: labeled lines (e.g. "User: alice@example.com", "Logged in as alice@example.com").
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("user")
            || lower.contains("account")
            || lower.contains("email")
            || lower.contains("logged in")
            || lower.contains("signed in")
        {
            if let Some(email) = find_email_in_line(line) {
                return Some(GwsAccount {
                    account_id: email.to_ascii_lowercase(),
                    label: Some(email),
                });
            }
        }
    }
    // Second pass: any unambiguous valid email token on stdout.
    for line in text.lines() {
        if let Some(email) = find_email_in_line(line) {
            return Some(GwsAccount {
                account_id: email.to_ascii_lowercase(),
                label: Some(email),
            });
        }
    }
    None
}

fn extract_email_from_json(value: &serde_json::Value) -> Option<String> {
    let obj = value.as_object()?;
    for key in ["email", "emailAddress", "account", "user", "activeAccount"] {
        if let Some(text) = obj.get(key).and_then(serde_json::Value::as_str) {
            let trimmed = text.trim();
            if is_valid_email(trimmed) {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn find_email_in_line(line: &str) -> Option<String> {
    for raw in line.split_whitespace() {
        let candidate = raw.trim_matches(|c: char| {
            matches!(
                c,
                '<' | '>' | '(' | ')' | '[' | ']' | '"' | '\'' | ',' | ';' | ':' | '.'
            )
        });
        if is_valid_email(candidate) {
            return Some(candidate.to_owned());
        }
    }
    None
}

fn is_valid_email(value: &str) -> bool {
    if value.is_empty()
        || value.len() > 254
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let Some((local, domain)) = value.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && domain
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

struct DriveFolder {
    id: String,
    parent_id: String,
    created_time: String,
}

struct FolderResolver<'a> {
    runner: &'a dyn GwsRunner,
    proxy_url: Option<&'a str>,
    account_id: &'a str,
    read_only: bool,
    stop: Option<&'a AtomicBool>,
}

impl FolderResolver<'_> {
    fn resolve_layer(
        &self,
        parents: &[String],
        title: &str,
        write_parent: Option<&str>,
        require_existing: bool,
    ) -> Result<Vec<DriveFolder>, AppError> {
        let mut folders =
            search_folder_layer(self.runner, self.proxy_url, parents, title, self.stop)?;
        if self.read_only
            || folders
                .iter()
                .any(|folder| write_parent.is_none_or(|parent| folder.parent_id == parent))
        {
            return Ok(folders);
        }
        if require_existing {
            return Err(archive_missing());
        }

        let parent = write_parent
            .or_else(|| parents.first().map(String::as_str))
            .ok_or_else(archive_missing)?;
        verify_account(self.runner, self.proxy_url, self.account_id, self.stop)?;
        let id = create_folder(self.runner, self.proxy_url, parent, title, self.stop)?;
        // Include concurrently created folders, even if the new folder isn't indexed yet.
        folders = search_folder_layer(self.runner, self.proxy_url, parents, title, self.stop)?;
        if !folders.iter().any(|folder| folder.id == id) {
            folders.push(DriveFolder {
                id,
                parent_id: parent.to_owned(),
                created_time: String::new(),
            });
        }
        if folders.len() > MAX_DUPLICATE_FOLDERS {
            return Err(conflict_error());
        }
        Ok(folders)
    }

    fn resolve_area(
        &self,
        parents: &[String],
        area: Area,
        write_parent: Option<&str>,
        require_existing: bool,
    ) -> Result<ArchiveFolders, AppError> {
        let folders = self.resolve_layer(parents, area.name(), write_parent, require_existing)?;
        Ok(ArchiveFolders {
            write_id: child_folder_id(&folders, write_parent),
            ids: folders.into_iter().map(|folder| folder.id).collect(),
        })
    }
}

fn child_folder_id(folders: &[DriveFolder], parent: Option<&str>) -> Option<String> {
    let parent = parent?;
    folders
        .iter()
        .find(|folder| folder.parent_id == parent)
        .map(|folder| folder.id.clone())
}

#[allow(clippy::too_many_arguments)]
fn resolve_archive_folders(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    account_id: &str,
    folder_path: &str,
    namespace: &str,
    expected_folder_id: Option<&str>,
    read_only: bool,
    require_established: bool,
    stop: Option<&AtomicBool>,
) -> Result<ResolvedFolders, AppError> {
    let resolver = FolderResolver {
        runner,
        proxy_url,
        account_id,
        read_only,
        stop,
    };
    let mut leaf_ids = vec!["root".to_owned()];
    for segment in folder_path.split('/') {
        leaf_ids = resolver
            .resolve_layer(
                &leaf_ids,
                segment,
                None,
                require_established || expected_folder_id.is_some(),
            )?
            .into_iter()
            .map(|folder| folder.id)
            .collect();
        if leaf_ids.is_empty() {
            return Ok(ResolvedFolders::default());
        }
    }

    let leaf_id = match expected_folder_id {
        Some(id) if leaf_ids.iter().any(|candidate| candidate == id) => id.to_owned(),
        Some(_) if !read_only => return Err(archive_missing()),
        _ => leaf_ids[0].clone(),
    };
    verify_folder_metadata(runner, proxy_url, &leaf_id, None, stop)?;

    // Read legacy sibling archives, while keeping every mutation under the selected leaf.
    let groups =
        resolver.resolve_layer(&leaf_ids, namespace, Some(&leaf_id), require_established)?;
    let write_group = child_folder_id(&groups, Some(&leaf_id));
    let group_ids: Vec<_> = groups.into_iter().map(|folder| folder.id).collect();
    let manifests = resolver.resolve_area(
        &group_ids,
        Area::Manifests,
        write_group.as_deref(),
        require_established,
    )?;
    let objects = resolver.resolve_area(
        &group_ids,
        Area::Objects,
        write_group.as_deref(),
        require_established,
    )?;

    Ok(ResolvedFolders {
        leaf_id: Some(leaf_id),
        write_group,
        manifests,
        objects,
    })
}

fn search_folder_layer(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    parent_ids: &[String],
    title: &str,
    stop: Option<&AtomicBool>,
) -> Result<Vec<DriveFolder>, AppError> {
    let mut found = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for parent_id in parent_ids {
        let query = format!(
            "parentId = '{}' and title = '{}' and mimeType = '{}' and trashed = false",
            escape_query_value(parent_id),
            escape_query_value(title),
            FOLDER_MIME,
        );
        let mut seen_tokens: HashSet<String> = HashSet::new();
        let mut next_token: Option<String> = None;
        let mut finished = false;

        for _ in 0..MAX_MANIFEST_PAGES {
            let mut args = vec![
                "drive".into(),
                "search_files".into(),
                "--query".into(),
                query.clone(),
                "--excludeContentSnippets".into(),
                "--pageSize".into(),
                "100".into(),
            ];
            if let Some(token) = &next_token {
                args.push("--pageToken".into());
                args.push(token.clone());
            }
            let stdout = run_gws_checked(runner, &args, proxy_url, SEARCH_TIMEOUT, stop)?;
            let page: SearchFilesResponse =
                serde_json::from_slice(&stdout).map_err(|_| invalid())?;
            for item in page.files {
                if item.trashed == Some(true) {
                    continue;
                }
                if item.mime_type.as_deref() != Some(FOLDER_MIME) {
                    continue;
                }
                if item.title.as_deref() != Some(title) {
                    continue;
                }
                if item
                    .shared_drive_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty())
                {
                    continue;
                }
                // For `'root'`, Drive returns the real root ID rather than literal `"root"`.
                if parent_id != "root" {
                    if let Some(parent) = item.parent_id.as_deref() {
                        if parent != parent_id {
                            continue;
                        }
                    }
                }
                let Some(id) = item.id.filter(|id| is_valid_id(id)) else {
                    continue;
                };
                if seen.insert(id.clone()) {
                    if seen.len() > MAX_DUPLICATE_FOLDERS {
                        return Err(conflict_error());
                    }
                    found.push(DriveFolder {
                        id,
                        parent_id: parent_id.clone(),
                        created_time: item.created_time.unwrap_or_default(),
                    });
                }
            }
            match page.next_page_token.filter(|t| !t.is_empty()) {
                Some(token) => {
                    if !seen_tokens.insert(token.clone()) {
                        return Err(invalid());
                    }
                    next_token = Some(token);
                }
                None => {
                    finished = true;
                    break;
                }
            }
        }
        if !finished {
            return Err(limit());
        }
    }

    // Deterministic canonical order: earliest createdTime, then lexicographically smallest ID.
    found.sort_by(|a, b| {
        a.created_time
            .cmp(&b.created_time)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(found)
}

fn verify_folder_metadata(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    folder_id: &str,
    expected_parent: Option<&str>,
    stop: Option<&AtomicBool>,
) -> Result<(), AppError> {
    let args = vec![
        "drive".into(),
        "get_file_metadata".into(),
        "--fileId".into(),
        folder_id.to_owned(),
        "--excludeContentSnippets".into(),
    ];
    let stdout = match run_gws_checked(runner, &args, proxy_url, META_TIMEOUT, stop) {
        Ok(stdout) => stdout,
        Err(error) if error.code == ErrorCode::NotFound => return Err(archive_missing()),
        Err(error) => return Err(error),
    };
    let meta: GwsFileMetadata = serde_json::from_slice(&stdout).map_err(|_| invalid())?;
    if meta.trashed == Some(true) || meta.id.as_deref() != Some(folder_id) {
        return Err(archive_missing());
    }
    if expected_parent.is_some_and(|parent| meta.parent_id.as_deref() != Some(parent)) {
        return Err(archive_missing());
    }
    if meta.mime_type.as_deref() != Some(FOLDER_MIME) {
        return Err(invalid());
    }
    if meta
        .shared_drive_id
        .as_deref()
        .is_some_and(|id| !id.is_empty())
    {
        return Err(restricted_error());
    }
    if meta.read_only == Some(true)
        || meta.can_add_children == Some(false)
        || meta.capabilities.and_then(|cap| cap.can_add_children) == Some(false)
    {
        return Err(auth_error());
    }
    Ok(())
}

fn create_folder(
    runner: &dyn GwsRunner,
    proxy_url: Option<&str>,
    parent_id: &str,
    title: &str,
    stop: Option<&AtomicBool>,
) -> Result<String, AppError> {
    let args = vec![
        "drive".into(),
        "create_file".into(),
        "--title".into(),
        title.to_owned(),
        "--parentId".into(),
        parent_id.to_owned(),
        "--contentMimeType".into(),
        FOLDER_MIME.into(),
    ];
    let stdout = run_gws_checked(runner, &args, proxy_url, META_TIMEOUT, stop)?;
    let meta: GwsFileMetadata = serde_json::from_slice(&stdout).map_err(|_| invalid())?;
    if meta.trashed == Some(true) || meta.title.as_deref() != Some(title) {
        return Err(invalid());
    }
    if let Some(mime) = meta.mime_type.as_deref() {
        if mime != FOLDER_MIME {
            return Err(invalid());
        }
    }
    meta.id.filter(|id| is_valid_id(id)).ok_or_else(invalid)
}

fn run_gws_checked(
    runner: &dyn GwsRunner,
    args: &[String],
    proxy_url: Option<&str>,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<Vec<u8>, AppError> {
    let output = runner.run(args, proxy_url, timeout, stop)?;
    if output.status == Some(0) {
        return Ok(output.stdout);
    }
    Err(classify_gws_error(
        &output.stdout,
        &output.stderr,
        proxy_url,
    ))
}

fn classify_gws_error(stdout: &[u8], stderr: &[u8], proxy_url: Option<&str>) -> AppError {
    if looks_like_proxy_error(stderr, proxy_url) || looks_like_proxy_error(stdout, proxy_url) {
        return proxy_error();
    }
    let lower = format!(
        "{}\n{}",
        String::from_utf8_lossy(stderr),
        String::from_utf8_lossy(stdout)
    )
    .to_ascii_lowercase();

    if lower.contains("storagequotaexceeded")
        || lower.contains("storage quota")
        || lower.contains("quota exceeded for drive storage")
    {
        return quota_exceeded();
    }
    if contains_http_status(&lower, "429")
        || lower.contains("resource_exhausted")
        || lower.contains("ratelimitexceeded")
        || lower.contains("userratelimitexceeded")
        || lower.contains("too many requests")
    {
        return rate_limited();
    }
    if lower.contains("confirmation required")
        || (lower.contains("allow this app to use") && lower.contains("approval_choice"))
        || lower.contains("requires user confirmation")
        || lower.contains("confirm [y/n]")
        || lower.contains("(y/n)")
        || lower.contains("interactive confirmation")
    {
        return restricted_error();
    }
    if looks_logged_out(&lower)
        || contains_http_status(&lower, "401")
        || lower.contains("unauthenticated")
        || lower.contains("unauthorized")
        || lower.contains("insufficient authentication scopes")
        || lower.contains("insufficient permissions")
        || lower.contains("permission_denied")
        || contains_http_status(&lower, "403")
        || lower.contains("forbidden")
        || lower.contains("access_denied")
    {
        return auth_error();
    }
    if contains_http_status(&lower, "404")
        || lower.contains("not_found")
        || lower.contains("file not found")
        || lower.contains("not found:")
    {
        return AppError::new(ErrorCode::NotFound);
    }
    if lower.contains("unknown command") || lower.contains("unknown flag") {
        return cli_unavailable();
    }
    unavailable()
}

/// Matches HTTP status codes in status/error contexts without false positives on ports, IDs, or byte counts.
fn contains_http_status(lower: &str, code: &str) -> bool {
    let bytes = lower.as_bytes();
    let code_bytes = code.as_bytes();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(code) {
        let pos = start + rel;
        let end = pos + code_bytes.len();
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        let not_port = pos == 0 || bytes[pos - 1] != b':';
        if before_ok && after_ok && not_port {
            let prefix = lower[..pos].trim_end_matches(|c: char| {
                c.is_ascii_whitespace() || matches!(c, ':' | '=' | '"' | '(' | '[')
            });
            let suffix = lower[end..].trim_start_matches(|c: char| {
                c.is_ascii_whitespace() || matches!(c, ':' | '-' | '"' | ')' | ']')
            });
            let prefix_matches = [
                "http",
                "http/1.0",
                "http/1.1",
                "http/2",
                "status",
                "statuscode",
                "code",
                "error",
                "googleapi",
            ]
            .iter()
            .any(|kw| prefix.ends_with(kw));
            let suffix_matches = [
                "not found",
                "not_found",
                "unauthorized",
                "unauthenticated",
                "forbidden",
                "too many requests",
                "resource_exhausted",
                "storagequotaexceeded",
                "proxy",
            ]
            .iter()
            .any(|kw| suffix.starts_with(kw));
            if prefix_matches || suffix_matches {
                return true;
            }
        }
        start = end;
    }
    false
}

fn looks_like_proxy_error(bytes: &[u8], proxy_url: Option<&str>) -> bool {
    let Some(proxy) = proxy_url else {
        return false;
    };
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    if lower.contains("proxyconnect")
        || lower.contains("connecting to proxy")
        || lower.contains("proxy error")
        || lower.contains("proxy authentication")
        || lower.contains("bad proxy")
        || lower.contains("err_proxy")
        || contains_http_status(&lower, "407")
    {
        return true;
    }
    if let Some(authority) = proxy.strip_prefix("http://").map(str::to_ascii_lowercase) {
        if !authority.is_empty()
            && lower.contains(&authority)
            && (lower.contains("connection refused")
                || lower.contains("i/o timeout")
                || lower.contains("reset by peer")
                || lower.contains("eof")
                || lower.contains("no route to host")
                || lower.contains("tls: first record"))
        {
            return true;
        }
    }
    false
}

fn combined_revision(files: &[GwsFile]) -> FileRevision {
    let mut sorted: Vec<&GwsFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut validator = String::new();
    let mut total_size: Option<u64> = Some(0);
    for file in sorted {
        if !validator.is_empty() {
            validator.push(';');
        }
        validator.push_str(&file.id);
        validator.push(':');
        if let Some(etag) = &file.etag {
            validator.push_str(etag);
        }
        validator.push(':');
        if let Some(size) = file.size {
            validator.push_str(&size.to_string());
            total_size = total_size.and_then(|acc| acc.checked_add(size));
        } else {
            total_size = None;
        }
    }
    FileRevision {
        size: total_size,
        validator: (!files.is_empty()
            && files
                .iter()
                .all(|file| file.etag.as_ref().is_some_and(|etag| !etag.is_empty())))
        .then_some(validator),
    }
}

fn escape_query_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

fn is_valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(char::is_control)
        && !value.contains(['/', '\\', '?', '#'])
}

fn is_safe_archive_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_safe_label(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

fn is_stopped(stopped: Option<&AtomicBool>) -> bool {
    stopped.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn is_fatal_batch_error(error: &AppError) -> bool {
    !matches!(error.code, ErrorCode::SyncData | ErrorCode::LimitExceeded)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn normalizes_valid_relative_paths_and_rejects_unsafe_ones() {
        assert_eq!(normalize_drive_relative_path("UClip").unwrap(), "UClip");
        assert_eq!(
            normalize_drive_relative_path("  /Apps/UClip Sync/  ").unwrap(),
            "Apps/UClip Sync"
        );
        for bad in [
            "",
            "/",
            "///",
            "   ",
            "Apps//UClip",
            "Apps/./UClip",
            "Apps/../UClip",
            "..",
            "Apps\\UClip",
            "Apps/ UClip",
            "Apps/UClip\n",
        ] {
            assert!(
                normalize_drive_relative_path(bad).is_err(),
                "expected invalid path for {bad:?}"
            );
        }
        let too_deep = vec!["a"; MAX_PATH_SEGMENTS + 1].join("/");
        assert!(normalize_drive_relative_path(&too_deep).is_err());
    }

    #[test]
    fn parses_version_and_auth_status_formats() {
        assert_eq!(
            parse_gwscli_version("gwscli version 1.0.6.1026726559\n"),
            Some((1, 0, 6))
        );
        assert_eq!(parse_gwscli_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_gwscli_version("unknown"), None);

        let acc = parse_account_from_auth_status(
            b"Logged in as: Alice@Example.COM\nScopes: drive.file\n",
        )
        .unwrap();
        assert_eq!(acc.account_id, "alice@example.com");
        assert_eq!(acc.label.as_deref(), Some("Alice@Example.COM"));

        let json_acc =
            parse_account_from_auth_status(br#"{"email":"bob@example.org","status":"ok"}"#)
                .unwrap();
        assert_eq!(json_acc.account_id, "bob@example.org");
        assert!(looks_logged_out("no logged in user found."));
    }

    #[test]
    fn classifies_http_status_and_proxy_errors_without_digit_false_positives() {
        // Arbitrary ports, trace IDs, file IDs, and byte sizes must not trigger HTTP status codes.
        for benign in [
            "dial tcp 127.0.0.1:14040: i/o timeout",
            "transport failed request_id=9840412",
            "read failed for fileId=abc401def",
            "short read: 4290 bytes remaining",
            "network timeout ref=40301",
        ] {
            assert_eq!(
                classify_gws_error(b"", benign.as_bytes(), None).code,
                ErrorCode::SyncConnection,
                "unexpected classification for {benign:?}"
            );
        }

        // Genuine HTTP / gRPC statuses still classify accurately.
        assert_eq!(
            classify_gws_error(b"", b"googleapi: Error 404: File not found", None).code,
            ErrorCode::NotFound
        );
        assert_eq!(
            classify_gws_error(b"", b"HTTP/2 401 Unauthorized", None).code,
            ErrorCode::SyncAuthentication
        );
        assert_eq!(
            classify_gws_error(b"", b"status=403 forbidden", None).code,
            ErrorCode::SyncAuthentication
        );
        assert_eq!(
            classify_gws_error(b"", b"429 RESOURCE_EXHAUSTED", None).code,
            ErrorCode::SyncRateLimited
        );

        // Proxy detection covers Go proxy messages and exact proxy host:port without matching unrelated ports.
        assert_eq!(
            classify_gws_error(
                b"",
                b"http: error connecting to proxy http://127.0.0.1:8080: i/o timeout",
                Some("http://127.0.0.1:8080")
            )
            .code,
            ErrorCode::SyncProxy
        );
        assert_eq!(
            classify_gws_error(
                b"",
                b"dial tcp 127.0.0.1:8080: connection refused",
                Some("http://127.0.0.1:8080")
            )
            .code,
            ErrorCode::SyncProxy
        );
        assert_eq!(
            classify_gws_error(
                b"",
                b"dial tcp 127.0.0.1:9999: connect: connection refused",
                Some("http://127.0.0.1:8080")
            )
            .code,
            ErrorCode::SyncConnection
        );
    }
}
