use std::{io, path::Path, time::Duration};

use clap::Subcommand;
use uclip_core::{
    AppError, CoreService, ErrorCode, SyncJoinMode, SyncRemoteInput, SyncRemoteProgress,
    SyncStatus, UpdateSync,
};
use uclip_runtime::sync::{is_pairing_code, SyncService};

use crate::i18n::{messages, text};

#[derive(Subcommand)]
pub enum SyncCommand {
    #[command(about = text(messages::SYNC_CREATE))]
    Create {
        #[arg(long, help = text(messages::SYNC_FROM_NOW))]
        from_now: bool,
    },
    #[command(about = text(messages::SYNC_JOIN))]
    Join {
        #[arg(long, help = text(messages::SYNC_FROM_NOW))]
        from_now: bool,
    },
    #[command(about = text(messages::SYNC_CODE))]
    Code,
    #[command(about = text(messages::SYNC_STATUS))]
    Status,
    #[command(about = text(messages::SYNC_LAN))]
    Lan {
        #[arg(action = clap::ArgAction::Set, help = text(messages::LAN_ENABLED))]
        enabled: bool,
    },
    #[command(
        about = text(messages::SYNC_REMOTE),
        long_about = text(messages::SYNC_REMOTE_LONG)
    )]
    Remote,
    #[command(about = text(messages::SYNC_CLEAR_REMOTE))]
    ClearRemote,
}

pub async fn configure(
    core: &CoreService,
    directory: &Path,
    command: SyncCommand,
) -> Result<(), AppError> {
    let action = match command {
        SyncCommand::Status => return crate::print_json(&SyncService::configured_status(core)?),
        SyncCommand::Code => {
            return crate::history::output(SyncService::configured_code(core)?.as_bytes(), true)
        }
        SyncCommand::Create { from_now: false } => UpdateSync::Create,
        SyncCommand::Create { from_now: true } => UpdateSync::CreateFromNow,
        SyncCommand::Join { from_now } => {
            let bytes = crate::history::read_bounded(io::stdin().lock(), 128)?;
            let code = String::from_utf8(bytes).map_err(|_| crate::invalid())?;
            if !is_pairing_code(&code) {
                let service = SyncService::configure(core.clone(), directory)?;
                // A CLI join cannot confirm a switch. Never consume a one-use
                // LAN code for an already paired library.
                if service.live_status()?.paired {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                let pairing = service.prepare_join(&code)?;
                let mode = if from_now {
                    SyncJoinMode::NewRecords
                } else {
                    SyncJoinMode::Merge
                };
                return crate::print_json(&service.update(UpdateSync::FinishJoin {
                    id: pairing.id,
                    mode,
                })?);
            }
            if from_now {
                UpdateSync::JoinFromNow { code }
            } else {
                UpdateSync::Join { code }
            }
        }
        SyncCommand::Lan { enabled } => UpdateSync::Lan { enabled },
        SyncCommand::Remote => {
            let bytes = crate::history::read_bounded(io::stdin().lock(), 16_384)?;
            let remote =
                serde_json::from_slice::<SyncRemoteInput>(&bytes).map_err(|_| crate::invalid())?;
            UpdateSync::Remote {
                remote: Some(remote),
            }
        }
        SyncCommand::ClearRemote => UpdateSync::Remote { remote: None },
    };
    let service = SyncService::configure(core.clone(), directory)?;
    crate::print_json(&service.update(action)?)
}

fn report(
    status: &SyncStatus,
) -> (
    uclip_core::SyncRole,
    u32,
    Option<ErrorCode>,
    Option<ErrorCode>,
) {
    (
        status.role,
        status.peers,
        status.lan_error.as_ref().map(|e| e.code),
        status.remote_error.as_ref().map(|e| e.code),
    )
}

fn report_remote_progress(
    previous: Option<&SyncStatus>,
    status: &SyncStatus,
    saw_transfer: &mut bool,
) {
    if let Some(progress) = status.remote_progress {
        *saw_transfer |= matches!(
            progress,
            SyncRemoteProgress::Downloading { .. } | SyncRemoteProgress::Uploading { .. }
        );
        let first_sync = status.remote_last_sync.is_none() && status.remote_error.is_none();
        if (*saw_transfer || first_sync)
            && previous.and_then(|last| last.remote_progress) != Some(progress)
        {
            crate::i18n::sync_remote_progress(progress);
        }
        return;
    }

    if let Some(records) = status.remote_synced_records {
        let completed = previous.and_then(|last| last.remote_last_sync.as_deref())
            != status.remote_last_sync.as_deref();
        let changed = previous.is_none_or(|last| {
            last.remote_synced_records != Some(records)
                || last.remote_error.is_some()
                || last.remote_partial != status.remote_partial
        });
        if completed && (*saw_transfer || changed) {
            if let Some(partial) = &status.remote_partial {
                crate::i18n::sync_remote_partial(records, partial);
            } else {
                crate::i18n::sync_remote_complete(records);
            }
        }
    }
    *saw_transfer = false;
}

pub async fn serve(core: &CoreService, directory: &Path) -> Result<(), AppError> {
    let service = match SyncService::start(core.clone(), directory) {
        Ok(service) => service,
        Err(error) => {
            let _ = core.shutdown().await;
            return Err(error);
        }
    };
    let result = serve_until_signal(&service).await;
    service.stop();
    let closed = core.shutdown().await;
    result.and(closed)
}

async fn serve_until_signal(service: &SyncService) -> Result<(), AppError> {
    #[cfg(unix)]
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| crate::unavailable())?;
    let mut interrupt = std::pin::pin!(tokio::signal::ctrl_c());
    #[cfg(unix)]
    let mut stop = std::pin::pin!(async {
        tokio::select! {
            signal = interrupt.as_mut() => signal,
            _ = terminate.recv() => Ok(()),
        }
    });
    #[cfg(not(unix))]
    let mut stop = interrupt.as_mut();
    let initial = service.live_status()?;
    if !initial.paired || (!initial.lan_enabled && initial.remote.is_none()) {
        crate::i18n::notice(messages::SYNC_SETUP_REQUIRED);
        return Err(crate::invalid());
    }
    if initial.remote.is_none() {
        if let Some(error) = initial.lan_error {
            return Err(error);
        }
    }
    crate::i18n::notice(messages::SYNC_STARTED);
    let mut previous: Option<SyncStatus> = None;
    let mut saw_transfer = false;
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            signal = stop.as_mut() => return signal.map_err(|_| crate::unavailable()),
            _ = interval.tick() => {
                let status = service.live_status()?;
                let current = report(&status);
                if previous.as_ref().map(report) != Some(current) {
                    let (role, peers, lan, remote) = current;
                    crate::i18n::sync_status(role, peers, lan, remote);
                }
                if let Some(warning) = status.remote_cleanup_warning.as_ref() {
                    if previous.as_ref().and_then(|last| last.remote_cleanup_warning.as_ref()) != Some(warning) {
                        crate::i18n::app_error(warning);
                    }
                }
                report_remote_progress(previous.as_ref(), &status, &mut saw_transfer);
                previous = Some(status);
            }
        }
    }
}
