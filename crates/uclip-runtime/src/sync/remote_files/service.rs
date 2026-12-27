use super::super::{
    block, dav, derive_archive_params, resolve_runtime_token, sftp, storage, ActiveStore,
    ArchiveStore, CloudProvider, StoredRemote, SyncService,
};
use super::{
    check_uploaded, delete_bundle, download_bundle, read_local_files, upload_bundle,
    DownloadedRemoteFiles, RemoteFileTransferGuard,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use uclip_core::{
    AppError, ClipVersion, ErrorCode, RemoteFileRecord, RemoteFileRole, RemoteFileStatus,
    RemoteFileUploadResult,
};

struct RemoteFileTarget<'a> {
    service: &'a SyncService,
    key: [u8; 32],
    remote: StoredRemote,
    epoch: u64,
    stop: Arc<AtomicBool>,
}

impl RemoteFileTarget<'_> {
    fn active_store<S: ArchiveStore + 'static>(&self, store: S) -> Box<dyn ArchiveStore + '_> {
        Box::new(ActiveStore {
            inner: store,
            stop: &self.stop,
            active_epoch: &self.service.remote_epoch,
            my_epoch: self.epoch,
        })
    }

    fn connect(
        &self,
        namespace: &str,
        read_only: bool,
    ) -> Result<Box<dyn ArchiveStore + '_>, AppError> {
        let service = self.service;
        let token = |provider, reference| {
            resolve_runtime_token(provider, reference, service.credentials.as_ref())
        };
        Ok(match &self.remote {
            StoredRemote::Webdav {
                url,
                username,
                password,
                trusted_certificate_pem,
            } => self.active_store(dav::Dav::connect(
                url,
                username,
                password,
                namespace,
                trusted_certificate_pem.as_deref(),
            )?),
            StoredRemote::Sftp {
                host,
                port,
                directory,
                username,
                password,
                host_key,
            } => self.active_store(sftp::Ssh::connect(
                host, *port, directory, username, password, host_key, namespace,
            )?),
            StoredRemote::GoogleDrive {
                account_id,
                proxy_url,
                credential_ref,
                ..
            } => self.active_store(service.connector.connect_google_drive(
                &token(CloudProvider::GoogleDrive, credential_ref.as_deref())?,
                proxy_url.as_deref(),
                namespace,
                Some(account_id),
            )?),
            StoredRemote::GoogleDriveGwscli {
                account_id,
                folder_path,
                folder_id,
                proxy_url,
                archive_established,
                ..
            } => {
                let store = service.connector.connect_gws_drive(
                    &service.data_dir,
                    folder_path,
                    proxy_url.as_deref(),
                    namespace,
                    Some(account_id),
                    folder_id.as_deref(),
                    read_only,
                    *archive_established,
                    None,
                    Some(self.stop.clone()),
                )?;
                if folder_id.is_some() && store.target().folder_id != *folder_id {
                    return Err(AppError::new(ErrorCode::SyncArchiveMissing));
                }
                self.active_store(store)
            }
            StoredRemote::OneDrive {
                drive_id,
                app_root_id,
                proxy_url,
                credential_ref,
                archive_established,
                ..
            } => self.active_store(service.connector.connect_one_drive(
                &token(CloudProvider::OneDrive, credential_ref.as_deref())?,
                proxy_url.as_deref(),
                namespace,
                Some((drive_id, app_root_id)),
                read_only,
                *archive_established,
            )?),
        })
    }

    fn with_store<T>(
        &self,
        read_only: bool,
        operation: impl FnOnce(&mut dyn ArchiveStore, &[u8; 32]) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let check = || {
            if self.stop.load(Ordering::Acquire)
                || self.service.remote_epoch.load(Ordering::Acquire) != self.epoch
            {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            Ok(())
        };
        check()?;
        let (namespace, encryption_key) = derive_archive_params(&self.key)?;
        let mut store = self.connect(&namespace, read_only)?;
        let result = operation(store.as_mut(), &encryption_key);
        check()?;
        result
    }
}

impl SyncService {
    fn remote_file_target(&self) -> Result<Option<RemoteFileTarget<'_>>, AppError> {
        let state = self.runtime.lock().map_err(|_| storage())?;
        let (Some(key), Some(remote)) = (state.profile.key()?, &state.profile.remote) else {
            return Ok(None);
        };
        // The worker's stop flag also covers status probes and transfers. Never
        // hold the runtime lock across credential lookup, disk I/O or network I/O.
        let Some(worker) = &state.remote else {
            return Ok(None);
        };
        let stop = worker.as_ref().map_err(Clone::clone)?.stop.clone();
        Ok(Some(RemoteFileTarget {
            service: self,
            key,
            remote: remote.clone(),
            epoch: self.remote_epoch.load(Ordering::Acquire),
            stop,
        }))
    }

    pub fn remote_file_status(&self, clip: ClipVersion) -> Result<RemoteFileStatus, AppError> {
        let unavailable = RemoteFileStatus {
            role: RemoteFileRole::Unavailable,
            uploaded: false,
        };
        let Some(target) = self.remote_file_target()? else {
            return Ok(unavailable);
        };
        let (role, ticket) = match block(self.core.inspect_remote_file(clip))? {
            RemoteFileRecord::Unavailable => return Ok(unavailable),
            RemoteFileRecord::Source { ticket, .. } => (RemoteFileRole::Source, ticket),
            RemoteFileRecord::Receiver { ticket } => (RemoteFileRole::Receiver, Some(ticket)),
        };
        let uploaded = match ticket {
            Some(ticket) => {
                target.with_store(true, |store, _| check_uploaded(store, &target.key, &ticket))?
            }
            None => false,
        };
        Ok(RemoteFileStatus { role, uploaded })
    }

    pub fn upload_remote_file(
        &self,
        clip: ClipVersion,
    ) -> Result<RemoteFileUploadResult, AppError> {
        let _guard = RemoteFileTransferGuard::acquire(&self.remote_file_transfer)?;
        let target = self
            .remote_file_target()?
            .ok_or_else(|| AppError::new(ErrorCode::Restricted))?;
        let RemoteFileRecord::Source {
            ticket: original,
            paths,
        } = block(self.core.inspect_remote_file(clip.clone()))?
        else {
            return Err(AppError::new(ErrorCode::Restricted));
        };
        let items = read_local_files(&paths)?;
        // Recheck the version and local grant after reading the files, just before publication.
        target.with_store(false, |store, encryption_key| {
            let (ticket, verified_paths) = block(self.core.ensure_local_file_ticket(clip))?;
            if paths != verified_paths || original.is_some_and(|old| old != ticket) {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            upload_bundle(store, &target.key, encryption_key, &ticket, items)
        })
    }

    pub fn download_remote_file(
        &self,
        clip: ClipVersion,
    ) -> Result<DownloadedRemoteFiles, AppError> {
        let guard = RemoteFileTransferGuard::acquire(&self.remote_file_transfer)?;
        let target = self
            .remote_file_target()?
            .ok_or_else(|| AppError::new(ErrorCode::Restricted))?;
        let RemoteFileRecord::Receiver { ticket } = block(self.core.inspect_remote_file(clip))?
        else {
            return Err(AppError::new(ErrorCode::Restricted));
        };
        target.with_store(true, |store, encryption_key| {
            download_bundle(store, &target.key, encryption_key, &ticket, Some(guard))
        })
    }

    pub fn delete_remote_file(&self, clip: ClipVersion) -> Result<(), AppError> {
        let _guard = RemoteFileTransferGuard::acquire(&self.remote_file_transfer)?;
        let target = self
            .remote_file_target()?
            .ok_or_else(|| AppError::new(ErrorCode::Restricted))?;
        let source_ticket = || match block(self.core.inspect_remote_file(clip.clone()))? {
            RemoteFileRecord::Source {
                ticket: Some(ticket),
                ..
            } => Ok(ticket),
            _ => Err(AppError::new(ErrorCode::Restricted)),
        };
        let original = source_ticket()?;
        target.with_store(false, |store, _| {
            // Connecting can take time. Revalidate the grant without creating a
            // ticket or opening the originals, which may no longer exist.
            let ticket = source_ticket()?;
            if ticket != original {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            delete_bundle(store, &target.key, &ticket)
        })
    }
}
