mod archive;
mod cloud_http;
#[cfg(test)]
mod cloud_tests;
mod credentials;
mod dav;
mod files;
mod google_drive;
mod gws_drive;
#[cfg(test)]
mod gws_tests;
mod lan;
pub use lan::direct::Direct;
mod one_drive;
mod pairing;
mod remote_files;
mod sftp;
mod transport;
mod wire;

pub use remote_files::DownloadedRemoteFiles;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, SyncSender, TrySendError},
        Arc, Mutex, Weak,
    },
    thread,
    time::{Duration, Instant},
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use uclip_core::{
    AppError, CoreService, ErrorCode, FileTicket, SyncArchiveState, SyncJoinMode, SyncJoinPreview,
    SyncPartial, SyncRemoteInput, SyncRemoteProgress, SyncRemoteSettings, SyncRemoteTestResult,
    SyncRole, SyncStatus, UpdateSync,
};
use uuid::Uuid;

use self::{
    archive::{Archive, ArchiveCache, ArchiveStore},
    cloud_http::{validate_access_token, validate_optional_proxy},
    credentials::{
        has_injected_token_source, read_injected_token, CloudProvider, CredentialStore,
        SystemCredentialStore,
    },
    google_drive::GoogleDrive,
    gws_drive::{
        clean_gws_temp_dir, normalize_drive_relative_path, GwsDrive, GwsSessionCache,
        GWS_IDLE_POLL_INTERVAL,
    },
    lan::{derive, Lan},
    one_drive::OneDrive,
    transport::{block, limit, reconcile_with_progress, unavailable, SyncRound},
};

fn storage() -> AppError {
    AppError::new(ErrorCode::Storage)
}

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}

fn derive_archive_params(key: &[u8; 32]) -> Result<(String, [u8; 32]), AppError> {
    let namespace = format!(
        "uclip-v1-{}",
        URL_SAFE_NO_PAD.encode(&derive(key, b"uclip/archive/namespace/v1")?[..18])
    );
    let encryption_key = derive(key, b"uclip/archive/encryption/v1")?;
    Ok((namespace, encryption_key))
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum StoredRemote {
    Webdav {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trusted_certificate_pem: Option<String>,
        url: String,
        username: String,
        password: String,
    },
    Sftp {
        host: String,
        port: u16,
        directory: String,
        username: String,
        password: String,
        host_key: String,
    },
    GoogleDrive {
        account_id: String,
        #[serde(default)]
        account_label: Option<String>,
        #[serde(default)]
        proxy_url: Option<String>,
        #[serde(default)]
        credential_ref: Option<String>,
        #[serde(default)]
        archive_established: bool,
    },
    GoogleDriveGwscli {
        account_id: String,
        #[serde(default)]
        account_label: Option<String>,
        folder_path: String,
        #[serde(default)]
        folder_id: Option<String>,
        #[serde(default)]
        proxy_url: Option<String>,
        #[serde(default)]
        archive_established: bool,
    },
    OneDrive {
        drive_id: String,
        app_root_id: String,
        #[serde(default)]
        account_label: Option<String>,
        #[serde(default)]
        proxy_url: Option<String>,
        #[serde(default)]
        credential_ref: Option<String>,
        #[serde(default)]
        archive_established: bool,
    },
}

impl StoredRemote {
    fn credential_ref(&self) -> Option<&str> {
        match self {
            Self::GoogleDrive { credential_ref, .. } | Self::OneDrive { credential_ref, .. } => {
                credential_ref.as_deref()
            }
            Self::Webdav { .. } | Self::Sftp { .. } | Self::GoogleDriveGwscli { .. } => None,
        }
    }

    fn archive_established(&self) -> bool {
        match self {
            Self::GoogleDrive {
                archive_established,
                ..
            }
            | Self::GoogleDriveGwscli {
                archive_established,
                ..
            }
            | Self::OneDrive {
                archive_established,
                ..
            } => *archive_established,
            Self::Webdav { .. } | Self::Sftp { .. } => false,
        }
    }

    fn set_archive_established(&mut self, value: bool) {
        match self {
            Self::GoogleDrive {
                archive_established,
                ..
            }
            | Self::GoogleDriveGwscli {
                archive_established,
                ..
            }
            | Self::OneDrive {
                archive_established,
                ..
            } => *archive_established = value,
            Self::Webdav { .. } | Self::Sftp { .. } => {}
        }
    }

    fn set_gws_folder_id(&mut self, id: Option<String>) {
        if let Self::GoogleDriveGwscli { folder_id, .. } = self {
            if folder_id.is_none() {
                *folder_id = id;
            }
        }
    }

    fn needs_gws_folder_id(&self) -> bool {
        matches!(
            self,
            Self::GoogleDriveGwscli {
                folder_id: None,
                ..
            }
        )
    }

    fn view(&self) -> SyncRemoteSettings {
        match self {
            Self::Webdav {
                url,
                username,
                trusted_certificate_pem,
                ..
            } => SyncRemoteSettings::Webdav {
                trusted_certificate_pem: trusted_certificate_pem.clone(),
                url: url.clone(),
                username: username.clone(),
            },
            Self::Sftp {
                host,
                port,
                directory,
                username,
                host_key,
                ..
            } => SyncRemoteSettings::Sftp {
                host: host.clone(),
                port: *port,
                directory: directory.clone(),
                username: username.clone(),
                host_key: host_key.clone(),
            },
            Self::GoogleDrive {
                account_id,
                account_label,
                proxy_url,
                credential_ref,
                ..
            } => SyncRemoteSettings::GoogleDrive {
                account_id: account_id.clone(),
                account_label: account_label.clone(),
                proxy_url: proxy_url.clone(),
                token_injected: credential_ref.is_none()
                    || has_injected_token_source(CloudProvider::GoogleDrive),
            },
            Self::GoogleDriveGwscli {
                account_id,
                account_label,
                folder_path,
                folder_id,
                proxy_url,
                ..
            } => SyncRemoteSettings::GoogleDriveGwscli {
                account_id: account_id.clone(),
                account_label: account_label.clone(),
                folder_path: folder_path.clone(),
                folder_id: folder_id.clone(),
                proxy_url: proxy_url.clone(),
            },
            Self::OneDrive {
                drive_id,
                app_root_id,
                account_label,
                proxy_url,
                credential_ref,
                ..
            } => SyncRemoteSettings::OneDrive {
                drive_id: drive_id.clone(),
                app_root_id: app_root_id.clone(),
                account_label: account_label.clone(),
                proxy_url: proxy_url.clone(),
                token_injected: credential_ref.is_none()
                    || has_injected_token_source(CloudProvider::OneDrive),
            },
        }
    }

    fn to_legacy_pairing(&self) -> Option<LegacyRemote> {
        match self {
            // A private trust root is a local decision. Never pair its credentials
            // to a different device without that device configuring trust first.
            Self::Webdav {
                trusted_certificate_pem: Some(_),
                ..
            } => None,
            Self::Webdav {
                url,
                username,
                password,
                trusted_certificate_pem: None,
            } => Some(LegacyRemote::Webdav {
                url: url.clone(),
                username: username.clone(),
                password: password.clone(),
            }),
            Self::Sftp {
                host,
                port,
                directory,
                username,
                password,
                host_key,
            } => Some(LegacyRemote::Sftp {
                host: host.clone(),
                port: *port,
                directory: directory.clone(),
                username: username.clone(),
                password: password.clone(),
                host_key: host_key.clone(),
            }),
            // Cloud credentials and proxy config stay on this device; legacy pairing sends group info only.
            Self::GoogleDrive { .. } | Self::GoogleDriveGwscli { .. } | Self::OneDrive { .. } => {
                None
            }
        }
    }
}

/// Wire-compatible legacy remote configuration for 8-digit LAN pairing.
#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub(super) enum LegacyRemote {
    Webdav {
        url: String,
        username: String,
        password: String,
    },
    Sftp {
        host: String,
        port: u16,
        directory: String,
        username: String,
        password: String,
        host_key: String,
    },
}

impl From<LegacyRemote> for StoredRemote {
    fn from(remote: LegacyRemote) -> Self {
        match remote {
            LegacyRemote::Webdav {
                url,
                username,
                password,
            } => Self::Webdav {
                trusted_certificate_pem: None,
                url,
                username,
                password,
            },
            LegacyRemote::Sftp {
                host,
                port,
                directory,
                username,
                password,
                host_key,
            } => Self::Sftp {
                host,
                port,
                directory,
                username,
                password,
                host_key,
            },
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PairingProfile {
    pub code: Option<String>,
    pub lan: bool,
    pub remote: Option<LegacyRemote>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    code: Option<String>,
    lan: bool,
    remote: Option<StoredRemote>,
}

const CODE_PREFIX: &str = "uclip1-";

fn format_code(key: &[u8; 32]) -> String {
    format!("{CODE_PREFIX}{}", URL_SAFE_NO_PAD.encode(key))
}

fn decode_code(code: &str) -> Result<[u8; 32], AppError> {
    let payload = code
        .trim()
        .strip_prefix(CODE_PREFIX)
        .filter(|code| code.len() == 43)
        .ok_or_else(invalid)?;
    URL_SAFE_NO_PAD
        .decode(payload)
        .map_err(|_| invalid())?
        .try_into()
        .map_err(|_| invalid())
}

pub fn is_pairing_code(text: &str) -> bool {
    // Retired encrypted profiles may still be present on users' clipboards.
    decode_code(text).is_ok()
        || text
            .trim()
            .strip_prefix("uclip-sync-v1:")
            .is_some_and(|value| {
                (76..=2317).contains(&value.len())
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
}

fn valid_text(text: &str, limit: usize) -> bool {
    text.len() <= limit && !text.chars().any(char::is_control)
}

fn validate_stored_remote(remote: &StoredRemote) -> Result<(), AppError> {
    match remote {
        StoredRemote::Webdav {
            trusted_certificate_pem,
            url,
            username,
            password,
        } => {
            if !valid_text(url, 2048)
                || !valid_text(username, 256)
                || !valid_text(password, 2048)
                || (username.is_empty() && !password.is_empty())
            {
                return Err(invalid());
            }
            dav::endpoint(url)?;
            if let Some(pem) = trusted_certificate_pem {
                dav::trusted_certificate(pem)?;
            }
        }
        StoredRemote::Sftp {
            host,
            port,
            directory,
            username,
            password,
            host_key,
        } => {
            if host.is_empty()
                || !valid_text(host, 253)
                || host.chars().any(char::is_whitespace)
                || host.contains(['/', '@', '\\'])
                || *port == 0
                || directory.is_empty()
                || !valid_text(directory, 2048)
                || !directory.starts_with('/')
                || directory.split('/').any(|part| matches!(part, "." | ".."))
                || username.is_empty()
                || !valid_text(username, 256)
                || password.is_empty()
                || !valid_text(password, 2048)
            {
                return Err(invalid());
            }
            sftp::fingerprint(host_key)?;
        }
        StoredRemote::GoogleDrive {
            account_id,
            account_label,
            proxy_url,
            credential_ref,
            ..
        } => {
            if account_id.is_empty() || !valid_text(account_id, 256) {
                return Err(invalid());
            }
            if let Some(label) = account_label {
                if !valid_text(label, 256) {
                    return Err(invalid());
                }
            }
            validate_optional_proxy(proxy_url.as_deref())?;
            if let Some(reference) = credential_ref {
                if reference.is_empty() || !valid_text(reference, 128) {
                    return Err(invalid());
                }
            }
        }
        StoredRemote::GoogleDriveGwscli {
            account_id,
            account_label,
            folder_path,
            folder_id,
            proxy_url,
            ..
        } => {
            if account_id.is_empty() || !valid_text(account_id, 256) {
                return Err(invalid());
            }
            if let Some(label) = account_label {
                if !valid_text(label, 256) {
                    return Err(invalid());
                }
            }
            normalize_drive_relative_path(folder_path)?;
            if let Some(id) = folder_id {
                if id.is_empty() || !valid_text(id, 256) || id.contains(['/', '\\', '?', '#']) {
                    return Err(invalid());
                }
            }
            validate_optional_proxy(proxy_url.as_deref())?;
        }
        StoredRemote::OneDrive {
            drive_id,
            app_root_id,
            account_label,
            proxy_url,
            credential_ref,
            ..
        } => {
            if drive_id.is_empty()
                || !valid_text(drive_id, 256)
                || app_root_id.is_empty()
                || !valid_text(app_root_id, 256)
            {
                return Err(invalid());
            }
            if let Some(label) = account_label {
                if !valid_text(label, 256) {
                    return Err(invalid());
                }
            }
            validate_optional_proxy(proxy_url.as_deref())?;
            if let Some(reference) = credential_ref {
                if reference.is_empty() || !valid_text(reference, 128) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

impl Profile {
    fn load(core: &CoreService) -> Result<Self, AppError> {
        let Some(data) = block(core.replica_profile())? else {
            return Ok(Self::default());
        };
        let profile: Self = serde_json::from_str(&data).map_err(|_| storage())?;
        if profile.key()?.is_none() {
            return Err(storage());
        }
        if let Some(remote) = &profile.remote {
            validate_stored_remote(remote)?;
        }
        Ok(profile)
    }

    fn key(&self) -> Result<Option<[u8; 32]>, AppError> {
        self.code.as_deref().map(decode_code).transpose()
    }

    fn view(&self) -> Option<SyncRemoteSettings> {
        self.remote.as_ref().map(StoredRemote::view)
    }

    // A display-only fingerprint. Never send the group secret or a substring of it to the UI.
    fn group_id(&self) -> Result<Option<String>, AppError> {
        self.key()?
            .map(|key| {
                let [a, b, c, d, e, f, ..] = derive(&key, b"uclip/group-display/v1")?;
                Ok(format!("{a:02X}{b:02X}-{c:02X}{d:02X}-{e:02X}{f:02X}"))
            })
            .transpose()
    }

    fn to_pairing(&self) -> PairingProfile {
        PairingProfile {
            code: self.code.clone(),
            lan: self.lan,
            remote: self
                .remote
                .as_ref()
                .and_then(StoredRemote::to_legacy_pairing),
        }
    }
}

trait CloudConnector: Send + Sync {
    fn connect_google_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
    ) -> Result<GoogleDrive, AppError>;

    #[allow(clippy::too_many_arguments)]
    fn connect_gws_drive(
        &self,
        data_dir: &Path,
        folder_path: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
        expected_folder_id: Option<&str>,
        read_only: bool,
        require_established: bool,
        session_cache: Option<&mut GwsSessionCache>,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<GwsDrive, AppError>;

    fn connect_one_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
    ) -> Result<OneDrive, AppError>;
}

struct ProductionCloudConnector;

impl CloudConnector for ProductionCloudConnector {
    fn connect_google_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
    ) -> Result<GoogleDrive, AppError> {
        GoogleDrive::connect(token, proxy_url, namespace, expected_account_id)
    }

    fn connect_gws_drive(
        &self,
        data_dir: &Path,
        folder_path: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
        expected_folder_id: Option<&str>,
        read_only: bool,
        require_established: bool,
        session_cache: Option<&mut GwsSessionCache>,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<GwsDrive, AppError> {
        GwsDrive::connect(
            data_dir,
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

    fn connect_one_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
    ) -> Result<OneDrive, AppError> {
        OneDrive::connect(
            token,
            proxy_url,
            namespace,
            expected_target,
            read_only,
            require_established,
        )
    }
}

struct PreflightOutcome {
    stored_remote: StoredRemote,
    token_to_store: Option<String>,
    test_result: SyncRemoteTestResult,
}

fn resolve_input_token(
    provider: CloudProvider,
    access_token: Option<&str>,
) -> Result<(String, bool), AppError> {
    if let Some(raw) = access_token.filter(|token| !token.is_empty()) {
        return Ok((validate_access_token(raw)?, true));
    }
    if let Some(injected) = read_injected_token(provider)? {
        return Ok((injected, false));
    }
    Err(AppError::new(ErrorCode::SyncAuthentication))
}

fn resolve_runtime_token(
    provider: CloudProvider,
    credential_ref: Option<&str>,
    credentials: &dyn CredentialStore,
) -> Result<String, AppError> {
    // Explicit deployment-injected token acts as an override source read on start / round.
    if let Some(injected) = read_injected_token(provider)? {
        return Ok(injected);
    }
    if let Some(reference) = credential_ref {
        return credentials
            .load(reference)?
            .ok_or_else(|| AppError::new(ErrorCode::SyncAuthentication));
    }
    Err(AppError::new(ErrorCode::SyncAuthentication))
}

fn preflight_cloud_remote(
    data_dir: &Path,
    group_key: &[u8; 32],
    current_remote: Option<&StoredRemote>,
    input: &SyncRemoteInput,
    connector: &dyn CloudConnector,
) -> Result<PreflightOutcome, AppError> {
    let (namespace, encryption_key) = derive_archive_params(group_key)?;
    match input {
        SyncRemoteInput::GoogleDrive {
            access_token,
            proxy_url,
        } => {
            let proxy_url = validate_optional_proxy(proxy_url.as_deref())?;
            let (token, from_input) =
                resolve_input_token(CloudProvider::GoogleDrive, access_token.as_deref())?;
            let store =
                connector.connect_google_drive(&token, proxy_url.as_deref(), &namespace, None)?;
            let account = store.account().clone();
            let inspection = Archive::inspect_only(store, encryption_key)?;
            let same_target = matches!(
                current_remote,
                Some(StoredRemote::GoogleDrive { account_id, .. })
                    if account_id == &account.permission_id
            );
            let replacing_target = current_remote.is_some() && !same_target;
            let prior_established =
                same_target && current_remote.is_some_and(StoredRemote::archive_established);
            if prior_established && inspection.manifest_count == 0 {
                return Err(AppError::new(ErrorCode::SyncArchiveMissing));
            }
            let archive_established = prior_established || inspection.manifest_count > 0;
            let stored_remote = StoredRemote::GoogleDrive {
                account_id: account.permission_id,
                account_label: account.label,
                proxy_url,
                credential_ref: None,
                archive_established,
            };
            let mut view = stored_remote.view();
            if let SyncRemoteSettings::GoogleDrive { token_injected, .. } = &mut view {
                *token_injected = !from_input;
            }
            Ok(PreflightOutcome {
                stored_remote,
                token_to_store: from_input.then_some(token),
                test_result: SyncRemoteTestResult {
                    remote: view,
                    archive_state: if inspection.manifest_count > 0 {
                        SyncArchiveState::Existing
                    } else {
                        SyncArchiveState::Empty
                    },
                    manifest_count: inspection.manifest_count,
                    record_count: inspection.record_count,
                    replacing_target,
                    same_target,
                },
            })
        }
        SyncRemoteInput::GoogleDriveGwscli {
            folder_path,
            proxy_url,
            tested_target,
        } => {
            let folder_path = normalize_drive_relative_path(folder_path)?;
            let proxy_url = validate_optional_proxy(proxy_url.as_deref())?;
            let current_folder_id = match current_remote {
                Some(StoredRemote::GoogleDriveGwscli {
                    folder_path: current_path,
                    folder_id,
                    ..
                }) if current_path == &folder_path => folder_id.as_deref(),
                _ => None,
            };
            let preferred_folder_id = tested_target
                .as_ref()
                .map_or(current_folder_id, |target| target.folder_id.as_deref());
            let store = connector.connect_gws_drive(
                data_dir,
                &folder_path,
                proxy_url.as_deref(),
                &namespace,
                None,
                preferred_folder_id,
                true,
                false,
                None,
                None,
            )?;
            let target = store.target().clone();
            if tested_target.as_ref().is_some_and(|tested| {
                !tested.account_id.eq_ignore_ascii_case(&target.account_id)
                    || tested.folder_id != target.folder_id
            }) {
                return Err(AppError::new(ErrorCode::SyncRemoteTargetChanged));
            }
            let has_write_layout = store.has_write_layout();
            let inspection = Archive::inspect_only(store, encryption_key)?;
            if inspection.manifest_count > 0 && !has_write_layout {
                return Err(AppError::new(ErrorCode::SyncArchiveMissing));
            }
            let same_target = matches!(
                current_remote,
                Some(StoredRemote::GoogleDriveGwscli {
                    account_id,
                    folder_path: current_path,
                    folder_id: current_folder_id,
                    ..
                }) if account_id.eq_ignore_ascii_case(&target.account_id)
                    && current_path == &target.folder_path
                    && (current_folder_id.is_none()
                        || target.folder_id.is_none()
                        || current_folder_id == &target.folder_id)
            );
            let replacing_target = current_remote.is_some() && !same_target;
            let prior_established =
                same_target && current_remote.is_some_and(StoredRemote::archive_established);
            if prior_established && inspection.manifest_count == 0 {
                return Err(AppError::new(ErrorCode::SyncArchiveMissing));
            }
            let archive_established = prior_established || inspection.manifest_count > 0;
            let stored_remote = StoredRemote::GoogleDriveGwscli {
                account_id: target.account_id,
                account_label: target.account_label,
                folder_path: target.folder_path,
                folder_id: target.folder_id,
                proxy_url,
                archive_established,
            };
            let view = stored_remote.view();
            Ok(PreflightOutcome {
                stored_remote,
                token_to_store: None,
                test_result: SyncRemoteTestResult {
                    remote: view,
                    archive_state: if inspection.manifest_count > 0 {
                        SyncArchiveState::Existing
                    } else {
                        SyncArchiveState::Empty
                    },
                    manifest_count: inspection.manifest_count,
                    record_count: inspection.record_count,
                    replacing_target,
                    same_target,
                },
            })
        }
        SyncRemoteInput::OneDrive {
            access_token,
            proxy_url,
        } => {
            let proxy_url = validate_optional_proxy(proxy_url.as_deref())?;
            let (token, from_input) =
                resolve_input_token(CloudProvider::OneDrive, access_token.as_deref())?;
            let store = connector.connect_one_drive(
                &token,
                proxy_url.as_deref(),
                &namespace,
                None,
                true,
                false,
            )?;
            let target = store.target().clone();
            let inspection = Archive::inspect_only(store, encryption_key)?;
            let same_target = matches!(
                current_remote,
                Some(StoredRemote::OneDrive {
                    drive_id,
                    app_root_id,
                    ..
                }) if drive_id == &target.drive_id && app_root_id == &target.app_root_id
            );
            let replacing_target = current_remote.is_some() && !same_target;
            let prior_established =
                same_target && current_remote.is_some_and(StoredRemote::archive_established);
            if prior_established && inspection.manifest_count == 0 {
                return Err(AppError::new(ErrorCode::SyncArchiveMissing));
            }
            let archive_established = prior_established || inspection.manifest_count > 0;
            let stored_remote = StoredRemote::OneDrive {
                drive_id: target.drive_id,
                app_root_id: target.app_root_id,
                account_label: target.label,
                proxy_url,
                credential_ref: None,
                archive_established,
            };
            let mut view = stored_remote.view();
            if let SyncRemoteSettings::OneDrive { token_injected, .. } = &mut view {
                *token_injected = !from_input;
            }
            Ok(PreflightOutcome {
                stored_remote,
                token_to_store: from_input.then_some(token),
                test_result: SyncRemoteTestResult {
                    remote: view,
                    archive_state: if inspection.manifest_count > 0 {
                        SyncArchiveState::Existing
                    } else {
                        SyncArchiveState::Empty
                    },
                    manifest_count: inspection.manifest_count,
                    record_count: inspection.record_count,
                    replacing_target,
                    same_target,
                },
            })
        }
        SyncRemoteInput::Webdav { .. } | SyncRemoteInput::Sftp { .. } => Err(invalid()),
    }
}

#[derive(Default)]
struct RemoteReport {
    progress: Option<SyncRemoteProgress>,
    success: Option<(u64, u32)>,
    partial: Option<SyncPartial>,
    error: Option<AppError>,
    cleanup_warning: Option<AppError>,
}

struct RemoteWorker {
    stop: Arc<AtomicBool>,
    request: SyncSender<()>,
    report: Arc<Mutex<RemoteReport>>,
}

struct RemoteWorkerContext {
    core: CoreService,
    data_dir: PathBuf,
    runtime: Weak<Mutex<Runtime>>,
    active_epoch: Arc<AtomicU64>,
    my_epoch: u64,
    connector: Arc<dyn CloudConnector>,
    credentials: Arc<dyn CredentialStore>,
}

impl RemoteWorker {
    fn start(
        context: RemoteWorkerContext,
        key: [u8; 32],
        device: String,
        mut settings: StoredRemote,
    ) -> Result<Self, AppError> {
        let (name, encryption_key) = derive_archive_params(&key)?;
        let stop = Arc::new(AtomicBool::new(false));
        let report = Arc::new(Mutex::new(RemoteReport {
            progress: Some(SyncRemoteProgress::Queued),
            ..RemoteReport::default()
        }));
        let (request, wake) = mpsc::sync_channel(1);
        let signal = stop.clone();
        let status = report.clone();
        let my_epoch = context.my_epoch;
        let active_epoch = context.active_epoch.clone();
        thread::Builder::new()
            .name("uclip-sync-storage".into())
            .spawn(move || {
                let mut cache = ArchiveCache::new();
                let mut gws_session = GwsSessionCache::new();
                let mut consecutive_rate_limits = 0u32;
                let mut manual_wake = false;
                let is_active = || {
                    !signal.load(Ordering::Acquire)
                        && active_epoch.load(Ordering::Acquire) == my_epoch
                };
                while is_active() {
                    let progress = |stage| {
                        if is_active() {
                            if let Ok(mut report) = status.lock() {
                                report.progress = Some(stage);
                            }
                        }
                    };
                    progress(SyncRemoteProgress::Connecting);
                    // An explicit request may arrive just as the automatic timer wakes.
                    if wake.try_recv().is_ok() {
                        manual_wake = true;
                    }
                    if manual_wake {
                        cache.retry_rejected();
                        gws_session.clear_folders();
                        manual_wake = false;
                    }
                    let mut retry_hint: Option<Duration> = None;
                    let mut cleanup_warning = None;
                    let mut became_established = false;
                    let mut resolved_gws_folder_id: Option<String> = None;
                    let is_gwscli = matches!(&settings, StoredRemote::GoogleDriveGwscli { .. });
                    let result = match &settings {
                        StoredRemote::Webdav {
                            url,
                            username,
                            password,
                            trusted_certificate_pem,
                        } => dav::Dav::connect(
                            url,
                            username,
                            password,
                            &name,
                            trusted_certificate_pem.as_deref(),
                        )
                        .and_then(|store| {
                            archive_round(
                                &context.core,
                                store,
                                encryption_key,
                                &device,
                                &signal,
                                &active_epoch,
                                my_epoch,
                                &mut cache,
                                false,
                                progress,
                            )
                            .map(|(records, _)| records)
                        }),
                        StoredRemote::Sftp {
                            host,
                            port,
                            directory,
                            username,
                            password,
                            host_key,
                        } => sftp::Ssh::connect(
                            host, *port, directory, username, password, host_key, &name,
                        )
                        .and_then(|store| {
                            archive_round(
                                &context.core,
                                store,
                                encryption_key,
                                &device,
                                &signal,
                                &active_epoch,
                                my_epoch,
                                &mut cache,
                                false,
                                progress,
                            )
                            .map(|(records, _)| records)
                        }),
                        StoredRemote::GoogleDrive {
                            account_id,
                            proxy_url,
                            credential_ref,
                            archive_established,
                            ..
                        } => {
                            let require_established = *archive_established;
                            resolve_runtime_token(
                                CloudProvider::GoogleDrive,
                                credential_ref.as_deref(),
                                context.credentials.as_ref(),
                            )
                            .and_then(|token| {
                                context.connector.connect_google_drive(
                                    &token,
                                    proxy_url.as_deref(),
                                    &name,
                                    Some(account_id.as_str()),
                                )
                            })
                            .and_then(|store| {
                                let round = archive_round_cloud(
                                    &context.core,
                                    store,
                                    |s| s.retry_after(),
                                    encryption_key,
                                    &device,
                                    &signal,
                                    &active_epoch,
                                    my_epoch,
                                    &mut cache,
                                    require_established,
                                    progress,
                                );
                                retry_hint = round.retry_hint;
                                became_established = round.established && !require_established;
                                round.result
                            })
                        }
                        StoredRemote::GoogleDriveGwscli {
                            account_id,
                            folder_path,
                            folder_id,
                            proxy_url,
                            archive_established,
                            ..
                        } => {
                            let require_established = *archive_established;
                            context
                                .connector
                                .connect_gws_drive(
                                    &context.data_dir,
                                    folder_path,
                                    proxy_url.as_deref(),
                                    &name,
                                    Some(account_id.as_str()),
                                    folder_id.as_deref(),
                                    false,
                                    require_established,
                                    Some(&mut gws_session),
                                    Some(signal.clone()),
                                )
                                .and_then(|store| {
                                    resolved_gws_folder_id = store.target().folder_id.clone();
                                    let round = archive_round_cloud(
                                        &context.core,
                                        store,
                                        |s| s.retry_after(),
                                        encryption_key,
                                        &device,
                                        &signal,
                                        &active_epoch,
                                        my_epoch,
                                        &mut cache,
                                        require_established,
                                        progress,
                                    );
                                    retry_hint = round.retry_hint;
                                    became_established = round.established && !require_established;
                                    cleanup_warning = round.cleanup_warning;
                                    round.result
                                })
                        }
                        StoredRemote::OneDrive {
                            drive_id,
                            app_root_id,
                            proxy_url,
                            credential_ref,
                            archive_established,
                            ..
                        } => {
                            let require_established = *archive_established;
                            resolve_runtime_token(
                                CloudProvider::OneDrive,
                                credential_ref.as_deref(),
                                context.credentials.as_ref(),
                            )
                            .and_then(|token| {
                                context.connector.connect_one_drive(
                                    &token,
                                    proxy_url.as_deref(),
                                    &name,
                                    Some((drive_id.as_str(), app_root_id.as_str())),
                                    false,
                                    require_established,
                                )
                            })
                            .and_then(|store| {
                                let round = archive_round_cloud(
                                    &context.core,
                                    store,
                                    |s| s.retry_after(),
                                    encryption_key,
                                    &device,
                                    &signal,
                                    &active_epoch,
                                    my_epoch,
                                    &mut cache,
                                    require_established,
                                    progress,
                                );
                                retry_hint = round.retry_hint;
                                became_established = round.established && !require_established;
                                round.result
                            })
                        }
                    };
                    let needs_folder_id_update =
                        resolved_gws_folder_id.is_some() && settings.needs_gws_folder_id();
                    if (became_established || needs_folder_id_update)
                        && is_active()
                        && mark_archive_established(
                            &context.core,
                            &context.runtime,
                            &active_epoch,
                            my_epoch,
                            became_established,
                            resolved_gws_folder_id.clone(),
                        )
                    {
                        if became_established {
                            settings.set_archive_established(true);
                        }
                        if resolved_gws_folder_id.is_some() {
                            settings.set_gws_folder_id(resolved_gws_folder_id);
                        }
                    }
                    if !is_active() {
                        break;
                    }
                    if let Err(error) = &result {
                        if is_gwscli
                            && matches!(
                                error.code,
                                ErrorCode::SyncAuthentication
                                    | ErrorCode::SyncArchiveMissing
                                    | ErrorCode::SyncCliUnavailable
                                    | ErrorCode::SyncCliProfileRequired
                                    | ErrorCode::SyncConnection
                                    | ErrorCode::SyncProxy
                                    | ErrorCode::Restricted
                            )
                        {
                            gws_session.clear_all();
                        }
                    }
                    let wait = match &result {
                        Ok(_) => {
                            consecutive_rate_limits = 0;
                            if is_gwscli {
                                GWS_IDLE_POLL_INTERVAL
                            } else {
                                Duration::from_secs(6)
                            }
                        }
                        Err(error) if error.code == ErrorCode::SyncRateLimited => {
                            consecutive_rate_limits = consecutive_rate_limits.saturating_add(1);
                            retry_hint.unwrap_or_else(|| {
                                let backoff = 15u64
                                    .saturating_mul(1u64 << consecutive_rate_limits.min(4))
                                    .min(300);
                                Duration::from_secs(backoff)
                            })
                        }
                        Err(error)
                            if matches!(
                                error.code,
                                ErrorCode::SyncAuthentication
                                    | ErrorCode::SyncArchiveMissing
                                    | ErrorCode::SyncConflict
                                    | ErrorCode::SyncQuotaExceeded
                                    | ErrorCode::SyncCredentialStore
                                    | ErrorCode::SyncCliUnavailable
                                    | ErrorCode::SyncCliProfileRequired
                                    | ErrorCode::SyncManifestCleanup
                                    | ErrorCode::Restricted
                            ) =>
                        {
                            consecutive_rate_limits = 0;
                            Duration::from_secs(30)
                        }
                        Err(_) => {
                            consecutive_rate_limits = 0;
                            Duration::from_secs(6)
                        }
                    };
                    if let Ok(mut status) = status.lock() {
                        status.progress = None;
                        if result.is_ok() {
                            status.cleanup_warning = cleanup_warning;
                        }
                        status.partial = None;
                        match result {
                            Ok(Some(round)) => {
                                status.success = Some((lan::now(), round.records));
                                status.partial = round.partial;
                                status.error = None;
                            }
                            Ok(None) => {
                                status.error = Some(AppError::new(ErrorCode::SyncData));
                            }
                            Err(error) => status.error = Some(error),
                        }
                    }
                    match wake.recv_timeout(wait) {
                        Ok(()) => manual_wake = true,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                }
            })
            .map_err(|_| unavailable())?;
        Ok(Self {
            stop,
            request,
            report,
        })
    }

    fn sync_now(&self) -> Result<(), AppError> {
        let mut report = self.report.lock().map_err(|_| storage())?;
        match self.request.try_send(()) {
            Ok(()) | Err(TrySendError::Full(())) => {
                if report.progress.is_none() {
                    report.progress = Some(SyncRemoteProgress::Queued);
                }
                Ok(())
            }
            Err(TrySendError::Disconnected(())) => Err(AppError::new(ErrorCode::Unavailable)),
        }
    }
}

fn mark_archive_established(
    core: &CoreService,
    runtime: &Weak<Mutex<Runtime>>,
    active_epoch: &AtomicU64,
    my_epoch: u64,
    mark_established: bool,
    gws_folder_id: Option<String>,
) -> bool {
    let Some(runtime) = runtime.upgrade() else {
        return false;
    };
    let Ok(mut state) = runtime.lock() else {
        return false;
    };
    if active_epoch.load(Ordering::Acquire) != my_epoch {
        return false;
    }
    let Some(current) = state.profile.remote.as_ref() else {
        return false;
    };
    let need_established = mark_established && !current.archive_established();
    let need_folder = gws_folder_id.is_some() && current.needs_gws_folder_id();
    if !need_established && !need_folder {
        return true;
    }
    let mut updated = state.profile.clone();
    if let Some(remote) = updated.remote.as_mut() {
        if need_established {
            remote.set_archive_established(true);
        }
        if need_folder {
            remote.set_gws_folder_id(gws_folder_id);
        }
    }
    let Ok(encoded) = serde_json::to_string(&updated) else {
        return false;
    };
    if block(core.save_replica_profile(encoded, false)).is_err() {
        return false;
    }
    state.profile = updated;
    state.config_version = state.config_version.wrapping_add(1);
    true
}

#[allow(clippy::too_many_arguments)]
fn archive_round<S: ArchiveStore>(
    core: &CoreService,
    store: S,
    key: [u8; 32],
    device: &str,
    stop: &AtomicBool,
    active_epoch: &AtomicU64,
    my_epoch: u64,
    cache: &mut ArchiveCache,
    require_established: bool,
    progress: impl FnMut(SyncRemoteProgress),
) -> Result<(Option<SyncRound>, bool), AppError> {
    let mut remote = Archive::with_cache(
        ActiveStore {
            inner: store,
            stop,
            active_epoch,
            my_epoch,
        },
        key,
        device.into(),
        cache,
    );
    remote.set_require_established(require_established);
    let result = reconcile_with_progress(core, &mut remote, progress)?;
    Ok((result, remote.established()))
}

struct CloudRound {
    result: Result<Option<SyncRound>, AppError>,
    retry_hint: Option<Duration>,
    established: bool,
    cleanup_warning: Option<AppError>,
}

#[allow(clippy::too_many_arguments)]
fn archive_round_cloud<S: ArchiveStore>(
    core: &CoreService,
    store: S,
    retry_after: impl Fn(&S) -> Option<Duration>,
    key: [u8; 32],
    device: &str,
    stop: &AtomicBool,
    active_epoch: &AtomicU64,
    my_epoch: u64,
    cache: &mut ArchiveCache,
    require_established: bool,
    progress: impl FnMut(SyncRemoteProgress),
) -> CloudRound {
    let mut remote = Archive::with_cache(
        ActiveStore {
            inner: store,
            stop,
            active_epoch,
            my_epoch,
        },
        key,
        device.into(),
        cache,
    );
    remote.set_require_established(require_established);
    let result = reconcile_with_progress(core, &mut remote, progress);
    CloudRound {
        result,
        retry_hint: retry_after(&remote.store().inner),
        established: remote.established(),
        cleanup_warning: remote.cleanup_warning(),
    }
}

struct ActiveStore<'a, S> {
    inner: S,
    stop: &'a AtomicBool,
    active_epoch: &'a AtomicU64,
    my_epoch: u64,
}

impl<S> ActiveStore<'_, S> {
    fn active(&self) -> Result<(), AppError> {
        if self.stop.load(Ordering::Acquire)
            || self.active_epoch.load(Ordering::Acquire) != self.my_epoch
        {
            return Err(unavailable());
        }
        Ok(())
    }
}

impl<S: ArchiveStore> ArchiveStore for ActiveStore<'_, S> {
    fn list(&mut self, area: archive::Area) -> Result<Vec<archive::ArchiveFile>, AppError> {
        self.active()?;
        let result = self.inner.list(area)?;
        self.active()?;
        Ok(result)
    }

    fn object_revision(&mut self, name: &str) -> Result<Option<archive::FileRevision>, AppError> {
        self.active()?;
        let revision = self.inner.object_revision(name)?;
        self.active()?;
        Ok(revision)
    }

    fn read(
        &mut self,
        area: archive::Area,
        name: &str,
        bound: usize,
    ) -> Result<Option<Vec<u8>>, AppError> {
        self.active()?;
        let data = self.inner.read(area, name, bound)?;
        self.active()?;
        Ok(data)
    }

    fn read_candidates(
        &mut self,
        area: archive::Area,
        name: &str,
        bound: usize,
    ) -> Result<Vec<Vec<u8>>, AppError> {
        self.active()?;
        let data = self.inner.read_candidates(area, name, bound)?;
        self.active()?;
        Ok(data)
    }

    fn read_batch_size(&self) -> usize {
        self.inner.read_batch_size()
    }

    fn read_objects(
        &mut self,
        names: &[String],
        bound: usize,
        _: Option<&AtomicBool>,
    ) -> Vec<archive::ObjectRead> {
        if self.active().is_err() {
            return names.iter().map(|_| Err(unavailable())).collect();
        }
        let objects = self.inner.read_objects(names, bound, Some(self.stop));
        if self.active().is_err() {
            return names.iter().map(|_| Err(unavailable())).collect();
        }
        objects
    }

    fn read_object_candidates(
        &mut self,
        names: &[String],
        bound: usize,
        _: Option<&AtomicBool>,
    ) -> Vec<archive::CandidateRead> {
        if self.active().is_err() {
            return names.iter().map(|_| Err(unavailable())).collect();
        }
        let objects = self
            .inner
            .read_object_candidates(names, bound, Some(self.stop));
        if self.active().is_err() {
            return names.iter().map(|_| Err(unavailable())).collect();
        }
        objects
    }

    fn create(&mut self, area: archive::Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        self.active()?;
        self.inner.create(area, name, data)
    }

    fn object_batch_size(&self) -> usize {
        self.inner.object_batch_size()
    }

    fn create_objects(
        &mut self,
        objects: Vec<archive::ObjectUpload>,
        _: Option<&AtomicBool>,
    ) -> Vec<Result<bool, AppError>> {
        if self.active().is_err() {
            return objects.into_iter().map(|_| Err(unavailable())).collect();
        }
        self.inner.create_objects(objects, Some(self.stop))
    }

    fn remove_manifest(&mut self, name: &str) -> Result<(), AppError> {
        self.active()?;
        self.inner.remove_manifest(name)
    }

    fn remove_remote_file(&mut self, name: &str) -> Result<(), AppError> {
        self.active()?;
        self.inner.remove_remote_file(name)?;
        self.active()?;
        Ok(())
    }

    fn manifest_backlog_limit(&self) -> Option<usize> {
        self.inner.manifest_backlog_limit()
    }
}

impl Drop for RemoteWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Runtime {
    device: Uuid,
    profile: Profile,
    running: bool,
    config_version: u64,
    lan: Option<Result<Arc<Lan>, AppError>>,
    remote: Option<Result<RemoteWorker, AppError>>,
    pending_join: Option<PendingJoin>,
    history_backup_folder: Option<String>,
}

struct PendingJoin {
    id: String,
    profile: Profile,
    expires: Instant,
    verified_on_lan: bool,
}

impl Runtime {
    fn new(profile: Profile, running: bool, device: Uuid) -> Self {
        Self {
            device,
            profile,
            running,
            config_version: 0,
            lan: None,
            remote: None,
            pending_join: None,
            history_backup_folder: None,
        }
    }

    fn start_lan(&mut self, core: &CoreService) {
        self.lan = if self.profile.lan {
            Some(self.profile.key().and_then(|key| {
                Lan::start(
                    core.for_replica_worker(self.device),
                    self.device,
                    key.ok_or_else(invalid)?,
                )
                .map(Arc::new)
            }))
        } else {
            None
        };
    }

    #[allow(clippy::too_many_arguments)]
    fn start_remote(
        &mut self,
        core: &CoreService,
        data_dir: &Path,
        runtime: &Arc<Mutex<Runtime>>,
        active_epoch: &Arc<AtomicU64>,
        connector: &Arc<dyn CloudConnector>,
        credentials: &Arc<dyn CredentialStore>,
    ) {
        let my_epoch = active_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        self.remote = self.profile.remote.as_ref().map(|remote| {
            RemoteWorker::start(
                RemoteWorkerContext {
                    core: core.for_replica_worker(self.device),
                    data_dir: data_dir.to_path_buf(),
                    runtime: Arc::downgrade(runtime),
                    active_epoch: active_epoch.clone(),
                    my_epoch,
                    connector: connector.clone(),
                    credentials: credentials.clone(),
                },
                self.profile.key()?.ok_or_else(invalid)?,
                self.device.to_string(),
                remote.clone(),
            )
        });
    }
}

#[derive(Clone)]
pub struct SyncService {
    core: CoreService,
    data_dir: PathBuf,
    incoming: PathBuf,
    runtime: Arc<Mutex<Runtime>>,
    remote_epoch: Arc<AtomicU64>,
    remote_config_lock: Arc<Mutex<()>>,
    connector: Arc<dyn CloudConnector>,
    credentials: Arc<dyn CredentialStore>,
    pairing_offer: Arc<Mutex<Option<pairing::Offer>>>,
    preparing_join: Arc<Mutex<()>>,
    transfer: Arc<AtomicBool>,
    remote_file_transfer: Arc<AtomicBool>,
    _lock: Arc<fs::File>,
}

pub struct StagedFiles {
    files: Vec<(String, FileTicket, files::Received)>,
    transfer: Arc<AtomicBool>,
}

impl Drop for StagedFiles {
    fn drop(&mut self) {
        self.transfer.store(false, Ordering::Release);
    }
}

impl StagedFiles {
    pub fn replacements(&self) -> Vec<uclip_core::FileReplacement> {
        self.files
            .iter()
            .map(|(id, ticket, file)| uclip_core::FileReplacement {
                id: id.clone(),
                ticket: ticket.clone(),
                paths: file.paths.clone(),
            })
            .collect()
    }

    pub fn preserve(&mut self) {
        for (_, _, file) in self.files.drain(..) {
            let _ = file.directory.keep();
        }
    }
}

impl SyncService {
    pub fn start(core: CoreService, data_dir: &Path) -> Result<Self, AppError> {
        Self::open(
            core,
            data_dir,
            true,
            Arc::new(ProductionCloudConnector),
            Arc::new(SystemCredentialStore),
        )
    }

    /// Edit a stopped profile without briefly announcing a LAN peer or contacting remote storage.
    pub fn configure(core: CoreService, data_dir: &Path) -> Result<Self, AppError> {
        Self::open(
            core,
            data_dir,
            false,
            Arc::new(ProductionCloudConnector),
            Arc::new(SystemCredentialStore),
        )
    }

    #[cfg(test)]
    fn open_for_test(
        core: CoreService,
        data_dir: &Path,
        running: bool,
        connector: Arc<dyn CloudConnector>,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, AppError> {
        Self::open(core, data_dir, running, connector, credentials)
    }

    pub fn configured_status(core: &CoreService) -> Result<SyncStatus, AppError> {
        let profile = Profile::load(core)?;
        let paired = profile.code.is_some();
        let (capacity, local_only_records) = Self::usage(core, paired)?;
        Ok(SyncStatus {
            paired,
            group_id: profile.group_id()?,
            pairing_active: false,
            history_backup_folder: None,
            lan_enabled: profile.lan,
            role: SyncRole::Off,
            peers: 0,
            lan_last_sync: None,
            lan_error: None,
            remote: profile.view(),
            remote_syncing: false,
            remote_progress: None,
            remote_last_sync: None,
            remote_synced_records: None,
            remote_partial: None,
            local_only_records,
            capacity,
            remote_error: None,
            remote_cleanup_warning: None,
        })
    }

    pub fn configured_code(core: &CoreService) -> Result<String, AppError> {
        Profile::load(core)?.code.ok_or_else(invalid)
    }

    fn open(
        core: CoreService,
        data_dir: &Path,
        running: bool,
        connector: Arc<dyn CloudConnector>,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, AppError> {
        let lock = lock_profile(data_dir)?;
        let incoming = data_dir.join("received-files");
        if running && fs::symlink_metadata(&incoming).is_ok() && prepare_received(&incoming).is_ok()
        {
            let _ = clean_received(&incoming);
        }
        // Exclusive profile lock is held here; clean stale gwscli ciphertext temp dirs in both serve and CLI configure modes.
        clean_gws_temp_dir(data_dir);
        let profile = Profile::load(&core)?;
        let device = block(core.replica_device())?
            .parse()
            .map_err(|_| storage())?;
        let runtime = Arc::new(Mutex::new(Runtime::new(profile, running, device)));
        let remote_epoch = Arc::new(AtomicU64::new(0));
        {
            let mut state = runtime.lock().map_err(|_| storage())?;
            if running && state.profile.code.is_some() {
                block(core.enroll_replica())?;
                state.start_lan(&core);
                state.start_remote(
                    &core,
                    data_dir,
                    &runtime,
                    &remote_epoch,
                    &connector,
                    &credentials,
                );
            }
        }
        Ok(Self {
            core,
            data_dir: data_dir.to_path_buf(),
            incoming,
            runtime,
            remote_epoch,
            remote_config_lock: Arc::new(Mutex::new(())),
            connector,
            credentials,
            pairing_offer: Arc::new(Mutex::new(None)),
            preparing_join: Arc::new(Mutex::new(())),
            transfer: Arc::new(AtomicBool::new(false)),
            remote_file_transfer: Arc::new(AtomicBool::new(false)),
            _lock: lock.into(),
        })
    }

    pub fn status(&self) -> Result<SyncStatus, AppError> {
        let mut status = self.live_status()?;
        (status.capacity, status.local_only_records) = Self::usage(&self.core, status.paired)?;
        Ok(status)
    }

    /// Read the sync workers' state without waiting for the history database.
    pub fn live_status(&self) -> Result<SyncStatus, AppError> {
        let state = self.runtime.lock().map_err(|_| storage())?;
        let (role, peers, last_sync, lan_error) = match &state.lan {
            Some(Ok(lan)) => {
                let status = lan.status()?;
                (
                    status.role,
                    status.peers,
                    status.last_sync.map(|time| time.to_string()),
                    status.error,
                )
            }
            Some(Err(error)) => (SyncRole::Discovering, 0, None, Some(error.clone())),
            None => (SyncRole::Off, 0, None, None),
        };
        let (remote_progress, remote_success, remote_error, remote_cleanup_warning, remote_partial) =
            match &state.remote {
                Some(Ok(remote)) => {
                    let report = remote.report.lock().map_err(|_| storage())?;
                    (
                        report.progress,
                        report.success,
                        report.error.clone(),
                        report.cleanup_warning.clone(),
                        report.partial.clone(),
                    )
                }
                Some(Err(error)) => (None, None, Some(error.clone()), None, None),
                None => (None, None, None, None, None),
            };
        let paired = state.profile.code.is_some();
        let lan_enabled = state.profile.lan;
        let remote = state.profile.view();
        let history_backup_folder = state.history_backup_folder.clone();
        let pairing_active = self
            .pairing_offer
            .lock()
            .is_ok_and(|offer| offer.as_ref().is_some_and(pairing::Offer::active));
        Ok(SyncStatus {
            paired,
            group_id: state.profile.group_id()?,
            pairing_active,
            history_backup_folder,
            lan_enabled,
            role,
            peers,
            lan_last_sync: last_sync,
            lan_error,
            remote,
            remote_syncing: remote_progress.is_some(),
            remote_progress,
            remote_last_sync: remote_success.map(|(time, _)| time.to_string()),
            remote_synced_records: remote_success.map(|(_, records)| records),
            remote_partial,
            local_only_records: None,
            capacity: None,
            remote_error,
            remote_cleanup_warning,
        })
    }

    fn usage(
        core: &CoreService,
        paired: bool,
    ) -> Result<(Option<uclip_core::SyncCapacity>, Option<u32>), AppError> {
        if paired {
            let (capacity, local_only_records) = block(core.replica_usage())?;
            Ok((Some(capacity), Some(local_only_records)))
        } else {
            Ok((None, None))
        }
    }

    /// Preflight-tests a cloud storage configuration without changing active settings,
    /// uploading history, or deleting remote files.
    pub fn test_remote(&self, remote: SyncRemoteInput) -> Result<SyncRemoteTestResult, AppError> {
        let (group_key, current_remote) = {
            let state = self.runtime.lock().map_err(|_| storage())?;
            let key = state.profile.key()?.ok_or_else(invalid)?;
            (key, state.profile.remote.clone())
        };
        let outcome = preflight_cloud_remote(
            &self.data_dir,
            &group_key,
            current_remote.as_ref(),
            &remote,
            self.connector.as_ref(),
        )?;
        Ok(outcome.test_result)
    }

    fn update_remote(&self, remote: Option<SyncRemoteInput>) -> Result<SyncStatus, AppError> {
        let _config_guard = self
            .remote_config_lock
            .try_lock()
            .map_err(|error| match error {
                std::sync::TryLockError::WouldBlock => AppError::new(ErrorCode::Busy),
                std::sync::TryLockError::Poisoned(_) => storage(),
            })?;

        let (group_key, current_remote, snapshot_version) = {
            let state = self.runtime.lock().map_err(|_| storage())?;
            let key = state.profile.key()?.ok_or_else(invalid)?;
            (key, state.profile.remote.clone(), state.config_version)
        };

        let mut new_credential_ref: Option<String> = None;
        let next_remote: Option<StoredRemote> = match remote {
            None => None,
            Some(SyncRemoteInput::Webdav {
                trusted_certificate_pem,
                url,
                username,
                password,
            }) => {
                let stored = StoredRemote::Webdav {
                    trusted_certificate_pem,
                    url,
                    username,
                    password,
                };
                validate_stored_remote(&stored)?;
                Some(stored)
            }
            Some(SyncRemoteInput::Sftp {
                host,
                port,
                directory,
                username,
                password,
                host_key,
            }) => {
                let stored = StoredRemote::Sftp {
                    host,
                    port,
                    directory,
                    username,
                    password,
                    host_key,
                };
                validate_stored_remote(&stored)?;
                Some(stored)
            }
            Some(
                cloud @ (SyncRemoteInput::GoogleDrive { .. }
                | SyncRemoteInput::GoogleDriveGwscli { .. }
                | SyncRemoteInput::OneDrive { .. }),
            ) => {
                let mut outcome = preflight_cloud_remote(
                    &self.data_dir,
                    &group_key,
                    current_remote.as_ref(),
                    &cloud,
                    self.connector.as_ref(),
                )?;
                validate_stored_remote(&outcome.stored_remote)?;
                if let StoredRemote::GoogleDriveGwscli {
                    account_id,
                    folder_path,
                    folder_id,
                    proxy_url,
                    archive_established,
                    ..
                } = &mut outcome.stored_remote
                {
                    let (namespace, _) = derive_archive_params(&group_key)?;
                    let store = self.connector.connect_gws_drive(
                        &self.data_dir,
                        folder_path,
                        proxy_url.as_deref(),
                        &namespace,
                        Some(account_id),
                        folder_id.as_deref(),
                        false,
                        *archive_established,
                        None,
                        None,
                    )?;
                    store.probe_write()?;
                    folder_id.clone_from(&store.target().folder_id);
                }
                if let Some(secret) = outcome.token_to_store.take() {
                    let reference = format!("cloud-{}", Uuid::new_v4().simple());
                    self.credentials.save(&reference, &secret)?;
                    match &mut outcome.stored_remote {
                        StoredRemote::GoogleDrive { credential_ref, .. }
                        | StoredRemote::OneDrive { credential_ref, .. } => {
                            *credential_ref = Some(reference.clone());
                        }
                        _ => {}
                    }
                    new_credential_ref = Some(reference);
                }
                Some(outcome.stored_remote)
            }
        };

        let old_credential_ref = {
            let mut state = self.runtime.lock().map_err(|_| storage())?;
            if state.config_version != snapshot_version {
                if let Some(ref reference) = new_credential_ref {
                    let _ = self.credentials.delete(reference);
                }
                return Err(AppError::new(ErrorCode::Conflict));
            }
            let old_ref = state
                .profile
                .remote
                .as_ref()
                .and_then(StoredRemote::credential_ref)
                .map(str::to_owned);
            let mut next = state.profile.clone();
            next.remote = next_remote;
            let encoded = match serde_json::to_string(&next) {
                Ok(encoded) => encoded,
                Err(_) => {
                    if let Some(ref reference) = new_credential_ref {
                        let _ = self.credentials.delete(reference);
                    }
                    return Err(storage());
                }
            };
            if let Err(error) = block(self.core.save_replica_profile(encoded, false)) {
                if let Some(ref reference) = new_credential_ref {
                    let _ = self.credentials.delete(reference);
                }
                return Err(error);
            }
            state.config_version = state.config_version.wrapping_add(1);
            state.profile = next;
            state.pending_join = None;
            self.end_pairing();
            if state.running {
                // Invalidate old worker's epoch before dropping it so it loses commit authority immediately.
                self.remote_epoch.fetch_add(1, Ordering::AcqRel);
                state.remote.take();
                state.start_remote(
                    &self.core,
                    &self.data_dir,
                    &self.runtime,
                    &self.remote_epoch,
                    &self.connector,
                    &self.credentials,
                );
            }
            old_ref
        };

        // Remove the previous credential only after the new configuration is committed.
        if let Some(old_ref) = old_credential_ref {
            if new_credential_ref.as_deref() != Some(old_ref.as_str()) {
                let _ = self.credentials.delete(&old_ref);
            }
        }
        self.status()
    }

    pub fn update(&self, action: UpdateSync) -> Result<SyncStatus, AppError> {
        if let UpdateSync::Remote { remote } = action {
            return self.update_remote(remote);
        }
        let mut state = self.runtime.lock().map_err(|_| storage())?;
        let mut next = state.profile.clone();
        let from_now = matches!(
            action,
            UpdateSync::CreateFromNow | UpdateSync::JoinFromNow { .. }
        );
        let switching = matches!(action, UpdateSync::SwitchGroup { .. });
        let mut join_mode = None;
        let (lan, remote) = match action {
            UpdateSync::Create | UpdateSync::CreateFromNow => {
                if next.code.is_some() {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                let mut key = [0; 32];
                getrandom::fill(&mut key).map_err(|_| unavailable())?;
                next.code = Some(format_code(&key));
                next.lan = true;
                (true, false)
            }
            UpdateSync::Join { code } | UpdateSync::JoinFromNow { code } => {
                let code = format_code(&decode_code(&code)?);
                // A profile remains attached to its replica history and encryption key.
                if next.code.as_ref().is_some_and(|current| current != &code) {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                next.code = Some(code);
                next.lan = true;
                (true, false)
            }
            UpdateSync::FinishJoin { id, mode } | UpdateSync::SwitchGroup { id, mode } => {
                // Old clients and the CLI's ordinary join must never switch a paired device.
                if next.code.is_some() != switching {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                let pending = state
                    .pending_join
                    .as_ref()
                    .filter(|pending| pending.id == id && pending.expires > Instant::now())
                    .ok_or_else(|| AppError::new(ErrorCode::SyncAuthentication))?;
                if matches!(mode, SyncJoinMode::Replace) && (switching || !pending.verified_on_lan)
                {
                    return Err(AppError::new(ErrorCode::Restricted));
                }
                next = pending.profile.clone();
                join_mode = Some(mode);
                (true, true)
            }
            UpdateSync::CancelJoin { id } => {
                if state
                    .pending_join
                    .as_ref()
                    .is_some_and(|pending| pending.id == id)
                {
                    state.pending_join = None;
                }
                drop(state);
                return self.status();
            }
            UpdateSync::StopPairing => {
                self.end_pairing();
                drop(state);
                return self.status();
            }
            UpdateSync::Lan { enabled } => {
                if next.code.is_none() {
                    return Err(invalid());
                }
                next.lan = enabled;
                (true, false)
            }
            UpdateSync::Remote { .. } => unreachable!(),
            UpdateSync::SyncRemoteNow => {
                state
                    .remote
                    .as_ref()
                    .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?
                    .as_ref()
                    .map_err(Clone::clone)?
                    .sync_now()?;
                drop(state);
                return self.status();
            }
        };
        let encoded = serde_json::to_string(&next).map_err(|_| storage())?;
        if let Some(mode) = join_mode {
            let backup = if switching {
                if self.transfer.load(Ordering::Acquire)
                    || self.remote_file_transfer.load(Ordering::Acquire)
                {
                    return Err(AppError::new(ErrorCode::Busy));
                }
                let device = Uuid::new_v4();
                let backup = block(self.core.switch_replica_profile(encoded, mode, device))?;
                state.device = device;
                Some(backup)
            } else {
                block(self.core.join_replica_profile(encoded, mode))?
            };
            state.history_backup_folder = backup
                .as_deref()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .map(|folder| folder.to_string_lossy().into_owned());
        } else {
            block(self.core.save_replica_profile(encoded, from_now))?;
        }
        state.config_version = state.config_version.wrapping_add(1);
        state.profile = next;
        state.pending_join = None;
        self.end_pairing();
        if state.running && lan {
            if let Some(Ok(old)) = &state.lan {
                old.stop();
            }
            state.start_lan(&self.core);
        }
        if state.running && remote {
            self.remote_epoch.fetch_add(1, Ordering::AcqRel);
            state.remote.take();
            state.start_remote(
                &self.core,
                &self.data_dir,
                &self.runtime,
                &self.remote_epoch,
                &self.connector,
                &self.credentials,
            );
        }
        drop(state);
        self.status()
    }

    /// For a one-time transfer over the pinned device session. Never return this through IPC.
    pub fn mobile_setup(&self) -> Result<zeroize::Zeroizing<Vec<u8>>, AppError> {
        let state = self.runtime.lock().map_err(|_| storage())?;
        let pairing = state.profile.to_pairing();
        if !state.running || pairing.code.is_none() || pairing.remote.is_none() {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        serde_json::to_vec(&pairing)
            .map(zeroize::Zeroizing::new)
            .map_err(|_| invalid())
    }

    pub fn start_pairing(&self) -> Result<String, AppError> {
        let state = self.runtime.lock().map_err(|_| storage())?;
        if !state.running || !state.profile.lan || state.profile.key()?.is_none() {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        let (offer, code) = pairing::start(state.profile.to_pairing())?;
        *self.pairing_offer.lock().map_err(|_| storage())? = Some(offer);
        Ok(code)
    }

    fn end_pairing(&self) {
        if let Ok(mut offer) = self.pairing_offer.lock() {
            offer.take();
        }
    }

    pub fn is_local_pairing_pin(&self, text: &str) -> bool {
        let text = text.trim();
        text.len() == 8
            && text.bytes().all(|byte| byte.is_ascii_digit())
            && self
                .pairing_offer
                .lock()
                .is_ok_and(|offer| offer.as_ref().is_some_and(|offer| offer.matches(text)))
    }

    pub fn prepare_join(&self, code: &str) -> Result<SyncJoinPreview, AppError> {
        self.prepare_profile(|local_lan| {
            if let Ok(key) = decode_code(code) {
                // Existing groups remain joinable with their long key, including offline setups.
                Ok((
                    PairingProfile {
                        code: Some(format_code(&key)),
                        lan: local_lan.unwrap_or(true),
                        remote: None,
                    },
                    false,
                ))
            } else {
                let mut received = pairing::receive(code.trim())?;
                received.lan = true;
                Ok((received, true))
            }
        })
        .map(|(preview, _)| preview)
    }

    fn prepare_profile(
        &self,
        read: impl FnOnce(Option<bool>) -> Result<(PairingProfile, bool), AppError>,
    ) -> Result<(SyncJoinPreview, bool), AppError> {
        let _preparing = self
            .preparing_join
            .try_lock()
            .map_err(|error| match error {
                std::sync::TryLockError::WouldBlock => AppError::new(ErrorCode::Busy),
                std::sync::TryLockError::Poisoned(_) => storage(),
            })?;
        let (version, local_lan) = {
            let mut state = self.runtime.lock().map_err(|_| storage())?;
            state.pending_join = None;
            (
                state.config_version,
                state.profile.code.as_ref().map(|_| state.profile.lan),
            )
        };
        let (received, verified_on_lan) = read(local_lan)?;
        let mut profile = Profile {
            code: received.code,
            lan: received.lan,
            remote: received.remote.map(StoredRemote::from),
        };
        profile.code = Some(format_code(&profile.key()?.ok_or_else(invalid)?));
        if let Some(remote) = &profile.remote {
            validate_stored_remote(remote)?;
        }
        let lan = profile.lan;
        let id = Uuid::new_v4().to_string();
        let mut state = self.runtime.lock().map_err(|_| storage())?;
        if state.config_version != version || state.profile.code == profile.code {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        // WebDAV credentials, local certificate trust and cloud accounts stay on this device.
        // A different group has a different archive, even under the same storage root.
        if let Some(mut saved) = state.profile.remote.clone() {
            saved.set_archive_established(false);
            profile.remote = Some(saved);
        }
        let group_id = profile.group_id()?.ok_or_else(invalid)?;
        let remote = profile.view();
        state.pending_join = Some(PendingJoin {
            id: id.clone(),
            profile,
            expires: Instant::now() + Duration::from_secs(300),
            verified_on_lan,
        });
        Ok((
            SyncJoinPreview {
                id,
                group_id,
                remote,
                verified_on_lan,
            },
            lan,
        ))
    }

    pub fn pairing_code(&self) -> Result<String, AppError> {
        self.runtime
            .lock()
            .map_err(|_| storage())?
            .profile
            .code
            .clone()
            .ok_or_else(invalid)
    }

    pub fn stop(&self) {
        if let Ok(mut state) = self.runtime.lock() {
            state.running = false;
            if let Some(Ok(lan)) = state.lan.take() {
                lan.stop();
            }
            self.remote_epoch.fetch_add(1, Ordering::AcqRel);
            state.remote.take();
            self.end_pairing();
            state.pending_join.take();
        }
    }

    pub fn take_files(&self, tickets: Vec<(String, FileTicket)>) -> Result<StagedFiles, AppError> {
        let lan = {
            let state = self.runtime.lock().map_err(|_| storage())?;
            state
                .lan
                .as_ref()
                .and_then(|lan| lan.as_ref().ok())
                .cloned()
                .ok_or_else(|| AppError::new(ErrorCode::FilePeerOffline))?
        };
        if self.transfer.swap(true, Ordering::AcqRel) {
            return Err(AppError::new(ErrorCode::Busy));
        }
        let mut staged = StagedFiles {
            files: Vec::new(),
            transfer: self.transfer.clone(),
        };
        prepare_received(&self.incoming)?;
        let mut budget = clean_received(&self.incoming)?.min(files::MAX_BYTES);
        for (id, ticket) in tickets {
            let file = lan.file(&ticket, &self.incoming, budget)?;
            budget = budget.checked_sub(file.bytes).ok_or_else(limit)?;
            staged.files.push((id, ticket, file));
        }
        Ok(staged)
    }
}

fn lock_profile(data_dir: &Path) -> Result<fs::File, AppError> {
    let path = data_dir.join("sync.lock");
    if fs::symlink_metadata(&path).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(storage());
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|_| storage())?;
    file.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => AppError::new(ErrorCode::Busy),
        std::fs::TryLockError::Error(_) => storage(),
    })?;
    Ok(file)
}

fn prepare_received(path: &Path) -> Result<(), AppError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_dir() || files::safe_metadata(path).is_err() {
                return Err(storage());
            }
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            crate::paths::prepare_directory(path)
        }
        Err(_) => Err(storage()),
    }
}

fn clean_received(path: &Path) -> Result<u64, AppError> {
    const CACHE_CAPACITY: u64 = 1024 * 1024 * 1024;
    const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);
    let mut remaining = CACHE_CAPACITY;
    for entry in fs::read_dir(path).map_err(|_| storage())? {
        let entry = entry.map_err(|_| storage())?;
        if !entry.file_name().to_string_lossy().starts_with("received-")
            || !entry.file_type().map_err(|_| storage())?.is_dir()
        {
            continue;
        }
        if entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age > RETENTION)
        {
            fs::remove_dir_all(entry.path()).map_err(|_| storage())?;
            continue;
        }
        remaining = remaining.saturating_sub(cache_size(&entry.path(), 0)?);
    }
    Ok(remaining)
}

fn cache_size(path: &Path, depth: usize) -> Result<u64, AppError> {
    if depth > 36 {
        return Err(limit());
    }
    let mut size = 0u64;
    for entry in fs::read_dir(path).map_err(|_| storage())? {
        let entry = entry.map_err(|_| storage())?;
        let kind = entry.file_type().map_err(|_| storage())?;
        let member = if kind.is_dir() {
            cache_size(&entry.path(), depth + 1)?
        } else if kind.is_file() {
            entry.metadata().map_err(|_| storage())?.len()
        } else {
            0
        };
        size = size.saturating_add(member);
    }
    Ok(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive_round<S: ArchiveStore>(
        core: &CoreService,
        store: S,
        key: [u8; 32],
        device: &str,
        stop: &AtomicBool,
    ) -> Result<bool, AppError> {
        let mut cache = ArchiveCache::new();
        let epoch = AtomicU64::new(1);
        super::archive_round(
            core,
            store,
            key,
            device,
            stop,
            &epoch,
            1,
            &mut cache,
            false,
            |_| {},
        )
        .map(|(round, _)| round.is_some_and(|round| round.partial.is_none()))
    }

    #[test]
    fn switching_needs_a_fresh_confirmation_and_retires_old_workers_and_grants() {
        let dir = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
        let local = block(core.create_text("local only".into())).unwrap();
        let service = SyncService::configure(core.clone(), dir.path()).unwrap();
        service.update(UpdateSync::CreateFromNow).unwrap();
        let shared = block(core.create_text("shared".into())).unwrap();
        let file = block(core.create_clip_version(
            uclip_core::ClipPayload::Files(vec![
                dir.path().join("notes.txt").to_string_lossy().into_owned(),
            ]),
            None,
        ))
        .unwrap();
        let (ticket, _) = block(core.ensure_local_file_ticket(file.clone())).unwrap();
        let old_device = block(core.replica_device()).unwrap();
        let worker = core.for_replica_worker(old_device.parse().unwrap());
        assert!(block(worker.replica_grant(ticket.token.clone())).is_ok());
        let key = format_code(&[41; 32]);
        let old_key = service.pairing_code().unwrap();
        let preview = service.prepare_join(&key).unwrap();
        assert!(!serde_json::to_string(&preview).unwrap().contains(&key));
        let switch = |id: &str, mode| {
            service.update(UpdateSync::SwitchGroup {
                id: id.to_owned(),
                mode,
            })
        };
        let id = &preview.id;
        let result = service.update(UpdateSync::FinishJoin {
            id: id.clone(),
            mode: SyncJoinMode::Merge,
        });
        assert_eq!(result.err().unwrap().code, ErrorCode::Conflict);
        assert_eq!(
            switch(id, SyncJoinMode::Replace).err().unwrap().code,
            ErrorCode::Restricted
        );
        service
            .update(UpdateSync::CancelJoin { id: id.clone() })
            .unwrap();
        assert_eq!(
            switch(id, SyncJoinMode::Merge).err().unwrap().code,
            ErrorCode::SyncAuthentication
        );
        let stale = service.prepare_join(&key).unwrap();
        service.update(UpdateSync::Lan { enabled: false }).unwrap();
        assert!(switch(&stale.id, SyncJoinMode::Merge).is_err());
        assert_eq!(service.pairing_code().unwrap(), old_key);
        assert_eq!(block(core.replica_device()).unwrap(), old_device);
        let preview = service.prepare_join(&key).unwrap();
        let status = switch(&preview.id, SyncJoinMode::Merge).unwrap();
        assert_eq!(status.local_only_records, Some(1));
        assert!(status.history_backup_folder.is_some());
        assert_eq!(service.pairing_code().unwrap(), key);
        assert_ne!(block(core.replica_device()).unwrap(), old_device);
        assert_eq!(
            block(worker.replica_inventory()).err().unwrap().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            block(worker.replica_paste_order()).err().unwrap().code,
            ErrorCode::Conflict
        );
        assert_eq!(
            block(worker.apply_replica_paste_order(Default::default()))
                .err()
                .unwrap()
                .code,
            ErrorCode::Conflict
        );
        assert!(block(core.replica_grant(ticket.token.clone())).is_err());
        let (new_ticket, _) = block(core.ensure_local_file_ticket(file)).unwrap();
        assert_ne!(ticket.token, new_ticket.token);
        let inventory = block(core.replica_inventory()).unwrap();
        assert_eq!(inventory.len(), 2);
        assert!(inventory.iter().any(|stamp| stamp.id.id == shared));
        assert!(!inventory.iter().any(|stamp| stamp.id.id == local));
        assert!(inventory.iter().all(|stamp| stamp.writer != old_device));
        assert!(switch(&preview.id, SyncJoinMode::Merge).is_err());
        assert!(service.prepare_join(&key).is_err());
    }

    #[test]
    fn offline_group_keys_cannot_replace_local_history() {
        let directory = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(directory.path().join("db.sqlite3"))).unwrap();
        let record = block(core.create_text("Keep this clip".into())).unwrap();
        let sync = SyncService::configure(core.clone(), directory.path()).unwrap();
        let code = format_code(&[7; 32]);
        let verified = sync.prepare_join(&code).unwrap();
        assert!(!verified.verified_on_lan);
        assert!(matches!(
            sync.update(UpdateSync::FinishJoin { id: verified.id.clone(), mode: SyncJoinMode::Replace }),
            Err(error) if error.code == ErrorCode::Restricted
        ));
        assert!(!sync.status().unwrap().paired);
        assert!(block(core.read_clip(record.clone())).is_ok());
        assert!(
            sync.update(UpdateSync::FinishJoin {
                id: verified.id,
                mode: SyncJoinMode::Merge
            })
            .unwrap()
            .paired
        );
        assert!(block(core.read_clip(record)).is_ok());
    }

    #[test]
    fn a_verified_replacement_keeps_a_recoverable_library_when_the_source_is_offline() {
        let directory = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(directory.path().join("db.sqlite3"))).unwrap();
        let record = block(core.create_text("Keep a recovery copy".into())).unwrap();
        let sync = SyncService::configure(core.clone(), directory.path()).unwrap();
        sync.runtime.lock().unwrap().pending_join = Some(PendingJoin {
            id: "verified-join".into(),
            profile: Profile {
                code: Some(format_code(&[7; 32])),
                lan: true,
                remote: None,
            },
            expires: Instant::now() + Duration::from_secs(60),
            verified_on_lan: true,
        });
        let status = sync
            .update(UpdateSync::FinishJoin {
                id: "verified-join".into(),
                mode: SyncJoinMode::Replace,
            })
            .unwrap();
        assert!(status.paired && status.peers == 0);
        assert_eq!(
            block(core.read_clip(record.clone())).unwrap_err().code,
            ErrorCode::NotFound
        );
        let backup = directory
            .path()
            .join(status.history_backup_folder.unwrap())
            .join("foundation.sqlite3");
        let backup = uclip_core::Storage::open(&backup).unwrap();
        assert_eq!(
            backup.read_clip(&record).unwrap(),
            uclip_core::ClipPayload::Text("Keep a recovery copy".into())
        );
        assert!(backup.replica_profile().unwrap().is_none());
    }

    #[test]
    #[ignore = "requires local IPv4 multicast"]
    fn short_lan_pairing_copies_credentials_and_applies_the_selected_history_mode() {
        use uclip_core::ClipPayload;

        let directory = tempfile::tempdir().unwrap();
        let pair = |name: &str| {
            let path = directory.path().join(name);
            fs::create_dir(&path).unwrap();
            let core = block(CoreService::open(path.join("db.sqlite3"))).unwrap();
            let sync = SyncService::start(core.clone(), &path).unwrap();
            (path, core, sync)
        };
        for (backend, remote, mode) in [
            (
                "webdav",
                SyncRemoteInput::Webdav {
                    url: "https://127.0.0.1:1/uclip/".into(),
                    username: "pairing-fixture".into(),
                    password: "fixture-webdav-password".into(),
                    trusted_certificate_pem: None,
                },
                SyncJoinMode::Merge,
            ),
            (
                "sftp",
                SyncRemoteInput::Sftp {
                    host: "127.0.0.1".into(),
                    port: 1,
                    directory: "/pairing-fixture".into(),
                    username: "pairing-fixture".into(),
                    password: "fixture-sftp-password".into(),
                    host_key: format!("SHA256:{}", "A".repeat(43)),
                },
                SyncJoinMode::Replace,
            ),
        ] {
            let (_, host_core, host) = pair(&format!("{backend}-host"));
            let (path, client_core, client) = pair(&format!("{backend}-client"));
            let shared = block(host_core.create_text("from the host".into())).unwrap();
            let local = block(client_core.create_text("from the client".into())).unwrap();
            let remote_data = serde_json::to_value(&remote).unwrap();
            host.update(UpdateSync::Create).unwrap();
            host.update(UpdateSync::Remote {
                remote: Some(remote),
            })
            .unwrap();
            let code = host.start_pairing().unwrap();
            assert_eq!(code.len(), 8);
            assert!(host.is_local_pairing_pin(&code));
            let wrong_code = format!(
                "{}{}",
                if &code[..1] == "0" { "1" } else { "0" },
                &code[1..]
            );
            assert!(
                matches!(client.prepare_join(&wrong_code), Err(error) if error.code == ErrorCode::SyncAuthentication)
            );
            let verified = client.prepare_join(&code).unwrap();
            assert!(pairing::receive(&code).is_err());
            assert!(!client.status().unwrap().paired);
            assert_eq!(
                block(client_core.read_clip(local.clone())).unwrap(),
                ClipPayload::Text("from the client".into())
            );
            let preview = serde_json::to_value(&verified).unwrap();
            assert!(preview["remote"].get("password").is_none());
            assert_eq!(preview["remote"]["kind"], backend);
            let client_status = client
                .update(UpdateSync::FinishJoin {
                    id: verified.id,
                    mode,
                })
                .unwrap();
            assert!(client_status.paired && client_status.lan_enabled);
            assert_eq!(client.pairing_code().unwrap(), host.pairing_code().unwrap());
            let saved = Profile::load(&client_core).unwrap();
            assert_eq!(
                serde_json::to_value(saved.remote.unwrap()).unwrap(),
                remote_data
            );
            let keep_local = matches!(mode, SyncJoinMode::Merge);
            let deadline = Instant::now() + Duration::from_secs(10);
            while block(client_core.read_clip(shared.clone())).is_err()
                || (keep_local && block(host_core.read_clip(local.clone())).is_err())
            {
                assert!(
                    Instant::now() < deadline,
                    "initial LAN reconciliation timed out"
                );
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(
                block(client_core.read_clip(local.clone())).is_ok(),
                keep_local
            );
            let updated = block(host_core.create_text("a live LAN update".into())).unwrap();
            let deadline = Instant::now() + Duration::from_secs(5);
            while block(client_core.read_clip(updated.clone())).is_err() {
                assert!(
                    Instant::now() < deadline,
                    "LAN update did not arrive independently of remote storage"
                );
                thread::sleep(Duration::from_millis(50));
            }
            assert_eq!(block(host_core.read_clip(local)).is_ok(), keep_local);
            let direct = client.direct(false, |_| unreachable!()).unwrap();
            assert!(direct.current());
            host.stop();
            client.stop();
            assert!(!direct.current());
            assert!(client.direct(false, |_| unreachable!()).is_err());
            drop(client);
            let reopened = SyncService::configure(client_core, &path).unwrap();
            assert!(reopened.status().unwrap().lan_enabled);
            assert_eq!(
                reopened.pairing_code().unwrap(),
                host.pairing_code().unwrap()
            );
        }
    }

    #[test]
    fn dropping_the_service_releases_the_runtime_with_a_remote_worker() {
        let directory = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(directory.path().join("db.sqlite3"))).unwrap();
        let profile = Profile {
            code: Some(format_code(&[41; 32])),
            lan: false,
            remote: Some(StoredRemote::Webdav {
                trusted_certificate_pem: None,
                url: "https://127.0.0.1:1/".into(),
                username: String::new(),
                password: String::new(),
            }),
        };
        block(core.save_replica_profile(serde_json::to_string(&profile).unwrap(), false)).unwrap();
        let service = SyncService::start(core.clone(), directory.path()).unwrap();
        let runtime = Arc::downgrade(&service.runtime);
        drop(service);
        assert!(runtime.upgrade().is_none());
        block(core.shutdown()).unwrap();
    }

    #[test]
    fn remote_sync_requests_are_coalesced_and_never_block_the_caller() {
        let (request, wake) = mpsc::sync_channel(1);
        let worker = RemoteWorker {
            stop: Arc::new(AtomicBool::new(false)),
            request,
            report: Arc::new(Mutex::new(RemoteReport::default())),
        };
        worker.sync_now().unwrap();
        worker.sync_now().unwrap();
        assert_eq!(
            worker.report.lock().unwrap().progress,
            Some(SyncRemoteProgress::Queued)
        );
        assert_eq!(wake.try_recv(), Ok(()));
        assert_eq!(wake.try_recv(), Err(mpsc::TryRecvError::Empty));
        drop(wake);
        assert_eq!(worker.sync_now().unwrap_err().code, ErrorCode::Unavailable);
    }

    fn fixture_objects(variable: &str, namespace: &str) -> Option<PathBuf> {
        std::env::var_os(variable).map(|root| PathBuf::from(root).join(namespace).join("objects"))
    }

    fn remote_smoke<S: ArchiveStore>(
        make_store: impl Fn() -> S + Sync,
        fixture_objects: Option<PathBuf>,
    ) {
        let directory = tempfile::tempdir().unwrap();
        let a = block(CoreService::open(directory.path().join("a.sqlite3"))).unwrap();
        let b = block(CoreService::open(directory.path().join("b.sqlite3"))).unwrap();
        block(a.enroll_replica()).unwrap();
        block(b.enroll_replica()).unwrap();
        let first = block(a.create_text("first device".into())).unwrap();
        let second = block(b.create_text("while the first device was away".into())).unwrap();
        let key = [23; 32];
        let a_device = block(a.replica_device()).unwrap();
        let b_device = block(b.replica_device()).unwrap();
        let stop = AtomicBool::new(false);
        archive_round(&a, make_store(), key, &a_device, &stop).unwrap();
        let mut store = make_store();
        let snapshot = format!("{}.ufile", "a".repeat(64));
        assert!(store
            .create(archive::Area::Objects, &snapshot, vec![1])
            .unwrap());
        assert!(store.object_revision(&snapshot).unwrap().is_some());
        store.remove_remote_file(&snapshot).unwrap();
        store.remove_remote_file(&snapshot).unwrap();
        assert!(store.object_revision(&snapshot).unwrap().is_none());
        if let Some(objects) = fixture_objects {
            let folder = objects.join(&snapshot);
            fs::create_dir(&folder).unwrap();
            let marker = folder.join("keep");
            fs::write(&marker, b"keep").unwrap();
            assert!(store.remove_remote_file(&snapshot).is_err());
            assert!(marker.is_file());
            fs::remove_file(marker).unwrap();
            fs::remove_dir(folder).unwrap();

            let stamp = block(a.replica_inventory()).unwrap().remove(0);
            let object = objects.join(format!("{}.clip", stamp.key()));
            // Remove a synthetic object created by this test while leaving its manifest.
            fs::remove_file(&object).unwrap();
            assert!(matches!(
                archive_round(&b, make_store(), key, &b_device, &stop),
                Err(error) if error.code == ErrorCode::SyncData
            ));
            assert!(block(b.read_clip(first.clone())).is_err());
            let observer =
                block(CoreService::open(directory.path().join("observer.sqlite3"))).unwrap();
            block(observer.enroll_replica()).unwrap();
            let observer_device = block(observer.replica_device()).unwrap();
            assert!(matches!(
                archive_round(&observer, make_store(), key, &observer_device, &stop),
                Err(error) if error.code == ErrorCode::SyncData
            ));
            assert_eq!(
                block(observer.read_clip(second.clone())).unwrap(),
                uclip_core::ClipPayload::Text("while the first device was away".into())
            );
            block(observer.shutdown()).unwrap();
            assert!(archive_round(&a, make_store(), key, &a_device, &stop).unwrap());
            assert!(
                object.is_file(),
                "the matching replica did not restore the object"
            );
        }
        archive_round(&b, make_store(), key, &b_device, &stop).unwrap();
        archive_round(&a, make_store(), key, &a_device, &stop).unwrap();
        assert_eq!(block(a.replica_inventory()).unwrap().len(), 2);
        assert_eq!(block(b.replica_inventory()).unwrap().len(), 2);
        assert_eq!(
            block(a.read_clip(second)).unwrap(),
            uclip_core::ClipPayload::Text("while the first device was away".into())
        );
        assert_eq!(
            block(b.read_clip(first.clone())).unwrap(),
            uclip_core::ClipPayload::Text("first device".into())
        );
        let edit = |core: &CoreService, text: &str| {
            let item = block(core.history(uclip_core::HistoryQuery {
                query: String::new(),
                regex: false,
                kind: None,
                pinned_only: false,
                collection_id: None,
                offset: 0,
                expected_revision: None,
            }))
            .unwrap()
            .items
            .into_iter()
            .find(|item| item.id == first)
            .unwrap();
            block(core.edit_clip(uclip_core::EditClip {
                clip: uclip_core::ClipVersion {
                    id: item.id,
                    expected_revision: item.revision,
                },
                content: uclip_core::EditableContent::Text(text.into()),
            }))
            .unwrap();
        };
        edit(&a, "older concurrent edit");
        thread::sleep(Duration::from_millis(15));
        edit(&b, "newer concurrent edit");
        thread::scope(|scope| {
            let a = scope.spawn(|| archive_round(&a, make_store(), key, &a_device, &stop));
            let b = scope.spawn(|| archive_round(&b, make_store(), key, &b_device, &stop));
            for result in [a.join().unwrap(), b.join().unwrap()] {
                if let Err(error) = result {
                    // A peer can retire its prior manifest after the other has listed it.
                    assert_eq!(error.code, ErrorCode::SyncConnection);
                }
            }
        });
        let participants = [(&a, &a_device), (&b, &b_device)];
        // Retry both publications first. If the newer writer lost its initial
        // round, the older device may need one more pull to see it.
        for (core, device) in participants {
            assert!(archive_round(core, make_store(), key, device, &stop).unwrap());
        }
        for (core, device) in participants {
            assert!(archive_round(core, make_store(), key, device, &stop).unwrap());
            assert_eq!(
                block(core.read_clip(first.clone())).unwrap(),
                uclip_core::ClipPayload::Text("newer concurrent edit".into())
            );
            assert_eq!(block(core.replica_inventory()).unwrap().len(), 2);
        }
        let query = uclip_core::HistoryQuery {
            query: String::new(),
            regex: false,
            kind: None,
            pinned_only: false,
            collection_id: None,
            offset: 0,
            expected_revision: None,
        };
        let revision_of_first = |core: &CoreService, trash| {
            block(core.history_window(query.clone(), trash, None))
                .unwrap()
                .items
                .into_iter()
                .find(|item| item.id == first)
                .unwrap()
                .revision
        };
        block(a.change_clip_deletion(uclip_core::ChangeClipDeletion {
            id: first.clone(),
            expected_revision: revision_of_first(&a, false),
            deleted: true,
        }))
        .unwrap();
        assert!(archive_round(&a, make_store(), key, &a_device, &stop).unwrap());
        assert!(archive_round(&b, make_store(), key, &b_device, &stop).unwrap());
        block(
            a.purge_trash(uclip_core::PurgeTrash::All(uclip_core::EmptyTrash {
                expected_revision: block(a.history_revision()).unwrap(),
            })),
        )
        .unwrap();
        let purged = block(a.replica_inventory())
            .unwrap()
            .into_iter()
            .find(|stamp| stamp.id.id == first)
            .unwrap();
        thread::sleep(Duration::from_millis(15));
        block(b.change_clip_deletion(uclip_core::ChangeClipDeletion {
            id: first.clone(),
            expected_revision: revision_of_first(&b, true),
            deleted: false,
        }))
        .unwrap();
        let restored = block(b.replica_inventory())
            .unwrap()
            .into_iter()
            .find(|stamp| stamp.id.id == first)
            .unwrap();
        assert!(restored.changed_at > purged.changed_at);
        // B publishes its restore while A's purge is still local.
        assert!(archive_round(&b, make_store(), key, &b_device, &stop).unwrap());
        for (core, device) in participants {
            assert!(archive_round(core, make_store(), key, device, &stop).unwrap());
            assert_eq!(
                block(core.read_clip(first.clone())).unwrap_err().code,
                ErrorCode::NotFound
            );
            let inventory = block(core.replica_inventory()).unwrap();
            assert!(inventory.contains(&purged));
            assert!(!inventory.contains(&restored));
            assert_eq!(inventory.len(), 2);
        }
        block(a.shutdown()).unwrap();
        block(b.shutdown()).unwrap();
    }

    #[test]
    #[ignore = "requires a disposable HTTPS WebDAV server"]
    fn webdav_server_round_trip() {
        let url = std::env::var("UCLIP_TEST_DAV").unwrap();
        let namespace = format!("uclip-test-{}", Uuid::new_v4());
        let objects = fixture_objects("UCLIP_TEST_DAV_FIXTURE", &namespace);
        let certificate =
            std::env::var_os("UCLIP_TEST_DAV_CERT").map(|path| fs::read_to_string(path).unwrap());
        remote_smoke(
            || {
                dav::Dav::connect(
                    &url,
                    "uclip-test",
                    "disposable-test-password",
                    &namespace,
                    certificate.as_deref(),
                )
                .unwrap()
            },
            objects,
        );
    }

    #[test]
    #[ignore = "requires local IPv4 multicast and a disposable HTTPS WebDAV server"]
    fn lan_and_webdav_share_one_replica_without_rebroadcast_duplicates() {
        let url = std::env::var("UCLIP_TEST_DAV").unwrap();
        let root = tempfile::tempdir().unwrap();
        let mut secret = [0; 32];
        getrandom::fill(&mut secret).unwrap();
        let code = format_code(&secret);
        let remote = StoredRemote::Webdav {
            trusted_certificate_pem: None,
            url,
            username: "uclip-test".into(),
            password: "disposable-test-password".into(),
        };
        let start = |name: &str, lan, remote| {
            let directory = root.path().join(name);
            fs::create_dir(&directory).unwrap();
            let core = block(CoreService::open(directory.join("history.sqlite3"))).unwrap();
            let item = block(core.create_text(name.into())).unwrap();
            let profile = Profile {
                code: Some(code.clone()),
                lan,
                remote,
            };
            block(core.save_replica_profile(serde_json::to_string(&profile).unwrap(), false))
                .unwrap();
            let service = SyncService::start(core.clone(), &directory).unwrap();
            (core, service, item)
        };
        let (a, host, first) = start("LAN and WebDAV", true, Some(remote.clone()));
        let (b, client, second) = start("LAN only", true, None);
        let (c, storage_only, third) = start("WebDAV only", false, Some(remote));
        let start = std::time::Instant::now();
        let all = [&first, &second, &third];
        loop {
            if [&a, &b, &c].iter().all(|core| {
                block(core.replica_inventory()).is_ok_and(|entries| {
                    entries.len() == all.len()
                        && all
                            .iter()
                            .all(|id| entries.iter().any(|stamp| &stamp.id.id == *id))
                })
            }) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(45),
                "The mixed transports did not converge"
            );
            thread::sleep(Duration::from_millis(200));
        }
        for service in [host, client, storage_only] {
            service.stop();
        }
        for core in [a, b, c] {
            block(core.shutdown()).unwrap();
        }
    }

    #[test]
    #[ignore = "requires a disposable SFTP server"]
    fn sftp_server_round_trip() {
        let port = std::env::var("UCLIP_TEST_SFTP_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let fingerprint = std::env::var("UCLIP_TEST_SFTP_FINGERPRINT").unwrap();
        let namespace = format!("uclip-test-{}", Uuid::new_v4());
        assert!(matches!(sftp::Ssh::connect(
            "127.0.0.1",port,"/","uclip-test","disposable-test-password",
            "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &namespace,
        ), Err(error) if error.code == ErrorCode::SyncAuthentication));
        let objects = fixture_objects("UCLIP_TEST_SFTP_FIXTURE", &namespace);
        remote_smoke(
            || {
                sftp::Ssh::connect(
                    "127.0.0.1",
                    port,
                    "/",
                    "uclip-test",
                    "disposable-test-password",
                    &fingerprint,
                    &namespace,
                )
                .unwrap()
            },
            objects,
        );
    }
}
