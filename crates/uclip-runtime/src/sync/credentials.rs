use std::{env, fs, io::Read, path::Path};

use uclip_core::{AppError, ErrorCode};

use super::cloud_http::{validate_access_token, MAX_TOKEN_BYTES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CloudProvider {
    GoogleDrive,
    OneDrive,
}

impl CloudProvider {
    fn token_env(self) -> &'static str {
        match self {
            Self::GoogleDrive => "UCLIP_GOOGLE_DRIVE_TOKEN",
            Self::OneDrive => "UCLIP_ONEDRIVE_TOKEN",
        }
    }

    fn token_file_env(self) -> &'static str {
        match self {
            Self::GoogleDrive => "UCLIP_GOOGLE_DRIVE_TOKEN_FILE",
            Self::OneDrive => "UCLIP_ONEDRIVE_TOKEN_FILE",
        }
    }
}

pub(super) const GENERIC_TOKEN_ENV: &str = "UCLIP_SYNC_CLOUD_TOKEN";
pub(super) const GENERIC_TOKEN_FILE_ENV: &str = "UCLIP_SYNC_CLOUD_TOKEN_FILE";

fn credential_store_error() -> AppError {
    AppError::new(ErrorCode::SyncCredentialStore)
}

fn validate_reference(reference: &str) -> Result<(), AppError> {
    if reference.is_empty()
        || reference.len() > 128
        || !reference
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    Ok(())
}

pub(super) fn has_injected_token_source(provider: CloudProvider) -> bool {
    [
        provider.token_file_env(),
        GENERIC_TOKEN_FILE_ENV,
        provider.token_env(),
        GENERIC_TOKEN_ENV,
    ]
    .into_iter()
    .any(|var| env::var_os(var).is_some_and(|value| !value.is_empty()))
}

/// Reads an explicitly deployment-injected access token from environment variables or a token file.
/// Precedence: provider-specific file -> generic file -> provider-specific env -> generic env.
pub(super) fn read_injected_token(provider: CloudProvider) -> Result<Option<String>, AppError> {
    for file_var in [provider.token_file_env(), GENERIC_TOKEN_FILE_ENV] {
        if let Some(path) = env::var_os(file_var) {
            if !path.is_empty() {
                return read_token_file(Path::new(&path)).map(Some);
            }
        }
    }
    for env_var in [provider.token_env(), GENERIC_TOKEN_ENV] {
        if let Ok(value) = env::var(env_var) {
            if !value.is_empty() {
                return validate_access_token(&value).map(Some);
            }
        }
    }
    Ok(None)
}

fn read_token_file(path: &Path) -> Result<String, AppError> {
    let metadata = fs::metadata(path).map_err(|_| AppError::new(ErrorCode::SyncAuthentication))?;
    if !metadata.is_file() {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    if metadata.len() > (MAX_TOKEN_BYTES + 16) as u64 {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    let mut raw = Vec::new();
    fs::File::open(path)
        .map_err(|_| AppError::new(ErrorCode::SyncAuthentication))?
        .take((MAX_TOKEN_BYTES + 16) as u64)
        .read_to_end(&mut raw)
        .map_err(|_| AppError::new(ErrorCode::SyncAuthentication))?;
    let text = String::from_utf8(raw).map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
    let trimmed = text.trim_end_matches(['\r', '\n']);
    validate_access_token(trimmed)
}

pub(super) trait CredentialStore: Send + Sync {
    fn save(&self, reference: &str, secret: &str) -> Result<(), AppError>;
    fn load(&self, reference: &str) -> Result<Option<String>, AppError>;
    fn delete(&self, reference: &str) -> Result<(), AppError>;
}

pub(super) struct SystemCredentialStore;

impl CredentialStore for SystemCredentialStore {
    fn save(&self, reference: &str, secret: &str) -> Result<(), AppError> {
        validate_reference(reference)?;
        validate_access_token(secret)?;
        platform::save(reference, secret)
    }

    fn load(&self, reference: &str) -> Result<Option<String>, AppError> {
        validate_reference(reference)?;
        match platform::load(reference)? {
            Some(secret) => validate_access_token(&secret).map(Some),
            None => Ok(None),
        }
    }

    fn delete(&self, reference: &str) -> Result<(), AppError> {
        validate_reference(reference)?;
        platform::delete(reference)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };

    use uclip_core::AppError;

    use super::credential_store_error;

    const SERVICE: &str = "app.uclip.sync";

    pub(super) fn save(reference: &str, secret: &str) -> Result<(), AppError> {
        let mut child = Command::new("secret-tool")
            .args([
                "store",
                "--label=UClip Sync Token",
                "service",
                SERVICE,
                "account",
                reference,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| credential_store_error())?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(secret.as_bytes())
                .map_err(|_| credential_store_error())?;
        }
        let status = child.wait().map_err(|_| credential_store_error())?;
        if status.success() {
            Ok(())
        } else {
            Err(credential_store_error())
        }
    }

    pub(super) fn load(reference: &str) -> Result<Option<String>, AppError> {
        let output = Command::new("secret-tool")
            .args(["lookup", "service", SERVICE, "account", reference])
            .stdin(Stdio::null())
            .output()
            .map_err(|_| credential_store_error())?;
        if output.status.success() {
            let text = String::from_utf8(output.stdout).map_err(|_| credential_store_error())?;
            let trimmed = text.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                Ok(None)
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        } else if output.status.code() == Some(1) && output.stderr.is_empty() {
            Ok(None)
        } else {
            Err(credential_store_error())
        }
    }

    pub(super) fn delete(reference: &str) -> Result<(), AppError> {
        let status = Command::new("secret-tool")
            .args(["clear", "service", SERVICE, "account", reference])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|_| credential_store_error())?;
        if status.success() {
            Ok(())
        } else {
            Err(credential_store_error())
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use security_framework::passwords::{
        delete_generic_password, generic_password, set_generic_password, PasswordOptions,
    };
    use uclip_core::AppError;

    use super::credential_store_error;

    const SERVICE: &str = "app.uclip.sync";
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

    pub(super) fn save(reference: &str, secret: &str) -> Result<(), AppError> {
        set_generic_password(SERVICE, reference, secret.as_bytes())
            .map_err(|_| credential_store_error())
    }

    pub(super) fn load(reference: &str) -> Result<Option<String>, AppError> {
        match generic_password(PasswordOptions::new_generic_password(SERVICE, reference)) {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| credential_store_error()),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(credential_store_error()),
        }
    }

    pub(super) fn delete(reference: &str) -> Result<(), AppError> {
        match delete_generic_password(SERVICE, reference) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(credential_store_error()),
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ptr;

    use uclip_core::AppError;
    use windows::{
        core::{HRESULT, PCWSTR, PWSTR},
        Win32::{
            Foundation::ERROR_NOT_FOUND,
            Security::Credentials::{
                CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW,
                CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
            },
        },
    };

    use super::{credential_store_error, MAX_TOKEN_BYTES};

    const CHUNK_BYTES: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize - 1;
    const MAX_CHUNKS: usize = MAX_TOKEN_BYTES.div_ceil(CHUNK_BYTES);

    fn target_wide(reference: &str, index: usize) -> Vec<u16> {
        format!("uclip:sync:{reference}:{index}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    fn write_chunk(reference: &str, index: usize, blob: &mut [u8]) -> Result<(), AppError> {
        let mut target = target_wide(reference, index);
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: target and blob live for the duration of the call.
        unsafe { CredWriteW(&cred, 0) }.map_err(|_| credential_store_error())
    }

    pub(super) fn save(reference: &str, secret: &str) -> Result<(), AppError> {
        // The configuration publishes a new credential reference only after all chunks exist.
        let chunks = secret.as_bytes().chunks(CHUNK_BYTES);
        let count = chunks.len() as u8;
        for (index, chunk) in chunks.enumerate().rev() {
            let mut blob = Vec::with_capacity(chunk.len() + 1);
            blob.push(count);
            blob.extend_from_slice(chunk);
            if let Err(error) = write_chunk(reference, index, &mut blob) {
                let _ = delete(reference);
                return Err(error);
            }
        }
        Ok(())
    }

    fn read_chunk(reference: &str, index: usize) -> Result<Option<Vec<u8>>, AppError> {
        let target = target_wide(reference, index);
        let mut credential: *mut CREDENTIALW = ptr::null_mut();
        // SAFETY: target is NUL-terminated and successful output is owned by CredFree.
        match unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &mut credential,
            )
        } {
            Err(error) if error.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0) => {
                return Ok(None)
            }
            Err(_) => return Err(credential_store_error()),
            Ok(()) if credential.is_null() => return Err(credential_store_error()),
            Ok(()) => {}
        }
        // SAFETY: on success, the CredentialBlob is allocated by CredReadW and valid until CredFree.
        unsafe {
            let blob = &*credential;
            let length = blob.CredentialBlobSize as usize;
            let result =
                if blob.CredentialBlob.is_null() || !(2..=CHUNK_BYTES + 1).contains(&length) {
                    Err(credential_store_error())
                } else {
                    Ok(Some(
                        std::slice::from_raw_parts(blob.CredentialBlob, length).to_vec(),
                    ))
                };
            CredFree(credential.cast());
            result
        }
    }

    pub(super) fn load(reference: &str) -> Result<Option<String>, AppError> {
        let Some(mut bytes) = read_chunk(reference, 0)? else {
            return Ok(None);
        };
        let count = bytes.remove(0);
        if !(1..=MAX_CHUNKS).contains(&(count as usize)) {
            return Err(credential_store_error());
        }
        for index in 1..count as usize {
            let chunk = read_chunk(reference, index)?.ok_or_else(credential_store_error)?;
            if chunk[0] != count {
                return Err(credential_store_error());
            }
            bytes.extend_from_slice(&chunk[1..]);
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| credential_store_error())
    }

    pub(super) fn delete(reference: &str) -> Result<(), AppError> {
        let mut result = Ok(());
        for index in 0..MAX_CHUNKS {
            let target = target_wide(reference, index);
            // SAFETY: target is NUL-terminated and valid for the duration of the call.
            if let Err(error) =
                unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) }
            {
                if error.code() != HRESULT::from_win32(ERROR_NOT_FOUND.0) {
                    result = Err(credential_store_error());
                }
            }
        }
        result
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod platform {
    use uclip_core::AppError;

    use super::credential_store_error;

    pub(super) fn save(_: &str, _: &str) -> Result<(), AppError> {
        Err(credential_store_error())
    }

    pub(super) fn load(_: &str) -> Result<Option<String>, AppError> {
        Err(credential_store_error())
    }

    pub(super) fn delete(_: &str) -> Result<(), AppError> {
        Err(credential_store_error())
    }
}

#[cfg(test)]
pub(super) mod testing {
    use std::{collections::HashMap, sync::Mutex};

    use super::*;

    #[derive(Default)]
    pub(crate) struct MemoryCredentialStore {
        entries: Mutex<HashMap<String, String>>,
        fail_saves: Mutex<bool>,
    }

    impl MemoryCredentialStore {
        pub fn new() -> Self {
            Self::default()
        }

        pub fn set_fail_saves(&self, fail: bool) {
            *self.fail_saves.lock().unwrap() = fail;
        }

        pub fn keys(&self) -> Vec<String> {
            let mut keys: Vec<_> = self.entries.lock().unwrap().keys().cloned().collect();
            keys.sort();
            keys
        }
    }

    impl CredentialStore for MemoryCredentialStore {
        fn save(&self, reference: &str, secret: &str) -> Result<(), AppError> {
            validate_reference(reference)?;
            validate_access_token(secret)?;
            if *self.fail_saves.lock().unwrap() {
                return Err(credential_store_error());
            }
            self.entries
                .lock()
                .unwrap()
                .insert(reference.to_owned(), secret.to_owned());
            Ok(())
        }

        fn load(&self, reference: &str) -> Result<Option<String>, AppError> {
            validate_reference(reference)?;
            Ok(self.entries.lock().unwrap().get(reference).cloned())
        }

        fn delete(&self, reference: &str) -> Result<(), AppError> {
            validate_reference(reference)?;
            self.entries.lock().unwrap().remove(reference);
            Ok(())
        }
    }
}
