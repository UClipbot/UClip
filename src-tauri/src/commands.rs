use std::sync::atomic::Ordering;
use tauri::{Emitter, Manager, State};
use uclip_core::{
    AppError, BootstrapSnapshot, SettingsSnapshot, UpdateSettings, CONTRACT_VERSION, SCHEMA_VERSION,
};

use crate::{paths::DATA_PROFILE, platform, AppState};

#[tauri::command]
pub async fn sync_status(
    state: State<'_, AppState>,
    include_usage: Option<bool>,
) -> Result<uclip_core::SyncStatus, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if include_usage.unwrap_or(true) {
            sync.status()
        } else {
            sync.live_status()
        }
    })
    .await
    .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn sync_history_usage(
    state: State<'_, AppState>,
) -> Result<(uclip_core::SyncCapacity, u32), AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .replica_usage()
        .await
}

#[tauri::command]
pub async fn update_sync(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: uclip_core::UpdateSync,
) -> Result<uclip_core::SyncStatus, AppError> {
    if matches!(
        &request,
        uclip_core::UpdateSync::Remote {
            remote: Some(uclip_core::SyncRemoteInput::GoogleDriveGwscli {
                tested_target: None,
                ..
            }),
        }
    ) {
        return Err(AppError::new(
            uclip_core::ErrorCode::SyncRemoteTargetChanged,
        ));
    }
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    let status = tauri::async_runtime::spawn_blocking(move || sync.update(request))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))??;
    let _ = app.emit("sync-changed", ());
    Ok(status)
}

#[tauri::command]
pub async fn test_sync_remote(
    state: State<'_, AppState>,
    remote: uclip_core::SyncRemoteInput,
) -> Result<uclip_core::SyncRemoteTestResult, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.test_remote(remote))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn sync_pairing_code(state: State<'_, AppState>) -> Result<String, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.start_pairing())
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn prepare_sync_join(
    state: State<'_, AppState>,
    code: String,
) -> Result<uclip_core::SyncJoinPreview, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.prepare_join(&code))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn remote_file_status(
    state: State<'_, AppState>,
    clip: uclip_core::ClipVersion,
) -> Result<uclip_core::RemoteFileStatus, AppError> {
    static STATUS_BUDGET: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = STATUS_BUDGET
        .acquire()
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.remote_file_status(clip))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn upload_remote_file(
    state: State<'_, AppState>,
    clip: uclip_core::ClipVersion,
) -> Result<uclip_core::RemoteFileUploadResult, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.upload_remote_file(clip))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn download_remote_file(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    clip: uclip_core::ClipVersion,
) -> Result<uclip_core::RemoteFileDownloadResult, AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let downloaded = sync.download_remote_file(clip)?;
        let dialog = rfd::FileDialog::new().set_parent(&window);
        let single = downloaded.single_file_name();
        let path = match single {
            Some(name) => dialog.set_file_name(name).save_file(),
            None => dialog.pick_folder(),
        };
        match path {
            Some(path) if single.is_some() => downloaded.save_single(&path),
            Some(path) => downloaded.save_to_directory(&path),
            None => Ok(uclip_core::RemoteFileDownloadResult {
                cancelled: true,
                file_count: 0,
                total_bytes: 0,
            }),
        }
    })
    .await
    .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn delete_remote_file(
    state: State<'_, AppState>,
    clip: uclip_core::ClipVersion,
) -> Result<(), AppError> {
    let sync = state.sync.as_ref().map_err(Clone::clone)?.clone();
    tauri::async_runtime::spawn_blocking(move || sync.delete_remote_file(clip))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}

#[tauri::command]
pub async fn open_data_directory(app: tauri::AppHandle) -> Result<(), AppError> {
    let directory = crate::paths::data_dir(&app)?;
    with_system_opener(app, move || platform::open_directory(&directory)).await
}

#[tauri::command]
pub async fn open_project_page(app: tauri::AppHandle, page: String) -> Result<(), AppError> {
    let url = match page.as_str() {
        "releases" => "https://github.com/UClipbot/UClip/releases",
        "source" => "https://github.com/UClipbot/UClip",
        "issues" => "https://github.com/UClipbot/UClip/issues",
        _ => return Err(AppError::new(uclip_core::ErrorCode::InvalidInput)),
    };
    with_system_opener(app, move || platform::open_system_target(url.as_ref())).await
}

pub(crate) async fn with_system_opener(
    app: tauri::AppHandle,
    open: impl FnOnce() -> Result<(), AppError> + Send + 'static,
) -> Result<(), AppError> {
    let unavailable = |_| AppError::new(uclip_core::ErrorCode::Unavailable);

    #[cfg(target_os = "windows")]
    {
        // Windows shell extensions can require the UI thread's COM apartment.
        let (send, receive) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = send.send(open());
        })
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
        receive.await.map_err(unavailable)?
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = app;
        tauri::async_runtime::spawn_blocking(open)
            .await
            .map_err(unavailable)?
    }
}

#[tauri::command]
pub async fn bootstrap(state: State<'_, AppState>) -> Result<BootstrapSnapshot, AppError> {
    let core = state.core.as_ref().map_err(Clone::clone)?;
    Ok(BootstrapSnapshot {
        contract_version: CONTRACT_VERSION,
        app_version: env!("CARGO_PKG_VERSION").into(),
        data_profile: DATA_PROFILE.into(),
        schema_version: SCHEMA_VERSION,
        settings: core.settings().await?,
        platform: platform::report(
            state
                .clipboard
                .as_ref()
                .is_ok_and(|service| service.available()),
        ),
    })
}

#[tauri::command]
pub async fn get_settings(state: State<'_, AppState>) -> Result<SettingsSnapshot, AppError> {
    let core = state.core.as_ref().map_err(Clone::clone)?;
    core.settings().await
}

#[tauri::command]
pub async fn update_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: UpdateSettings,
) -> Result<SettingsSnapshot, AppError> {
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let saved = core.update_settings(request).await?;
    let _ = app.emit("settings-changed", ());
    #[cfg(target_os = "linux")]
    crate::native_tray_menu::refresh(&app).await;
    Ok(saved)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn history_query(
    webview: tauri::Webview,
    state: State<'_, AppState>,
    request: uclip_core::HistoryQuery,
    options: Option<uclip_core::workflow::SearchOptions>,
    trash: Option<bool>,
    count: Option<u32>,
    search_sequence: Option<u64>,
    on_first_page: Option<tauri::ipc::JavaScriptChannelId>,
    ai_search_id: Option<String>,
    exclusions: Option<crate::result_exclusions::Exclusions>,
) -> Result<uclip_core::HistoryPage, AppError> {
    let trash = trash.unwrap_or(false);
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let latest = state.history_sequence.clone();
    if exclusions.is_some() && webview.label() != "main" {
        return Err(AppError::new(uclip_core::ErrorCode::Restricted));
    }
    let excluded = exclusions
        .map(|mask| state.result_exclusions.bind(mask, ai_search_id.is_some()))
        .transpose()?;
    if let Some(id) = ai_search_id {
        if webview.label() != "main" || trash {
            return Err(AppError::new(uclip_core::ErrorCode::Restricted));
        }
        let mut filter = state
            .ai
            .as_ref()
            .ok_or_else(|| AppError::new(uclip_core::ErrorCode::Conflict))?
            .search_filter(&id)?;
        filter.excluded = excluded;
        if let Some(sequence) = search_sequence {
            latest.fetch_max(sequence, Ordering::Relaxed);
        }
        return core
            .filter_history_window(
                filter,
                request.offset,
                request.expected_revision,
                count,
                move || {
                    search_sequence
                        .is_none_or(|sequence| latest.load(Ordering::Relaxed) == sequence)
                },
            )
            .await;
    }
    if let Some(sequence) = search_sequence {
        let channel = on_first_page.map(|callback| callback.channel_on(webview));
        latest.fetch_max(sequence, Ordering::Relaxed);
        let publish = channel.map(|channel| {
            move |page| {
                let _ = channel.send(page);
            }
        });
        core.search_with_options(
            request,
            trash,
            count,
            excluded,
            options.unwrap_or_default(),
            publish,
            move || latest.load(Ordering::Relaxed) == sequence,
        )
        .await
    } else if excluded.is_some() || options.is_some() {
        core.search_with_options(
            request,
            trash,
            count,
            excluded,
            options.unwrap_or_default(),
            None::<fn(uclip_core::HistoryPage)>,
            || true,
        )
        .await
    } else {
        core.history_window(request, trash, count).await
    }
}

#[tauri::command]
pub async fn text_line_counts(
    state: State<'_, AppState>,
    clips: Vec<uclip_core::ClipVersion>,
) -> Result<std::collections::HashMap<String, usize>, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .text_line_counts(clips)
        .await
}

#[tauri::command]
pub async fn clip_detail(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    thumbnail: bool,
    expected_revision: Option<String>,
) -> Result<uclip_core::ClipDetail, AppError> {
    if window.label() == crate::hover_preview::LABEL
        && crate::hover_preview::current(window.app_handle())?.is_none_or(|value| value.id != id)
    {
        return Err(AppError::new(uclip_core::ErrorCode::NotFound));
    }
    static DETAIL_BUDGET: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _permit = DETAIL_BUDGET
        .try_acquire()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Busy))?;
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let payload = match expected_revision {
        Some(revision) => core.read_clip_version(id.clone(), revision).await?,
        None => core.read_clip(id.clone()).await?,
    };
    tauri::async_runtime::spawn_blocking(move || crate::clipboard::detail(id, payload, thumbnail))
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
}
#[tauri::command]
pub async fn pin_preview_image(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
    token: Option<String>,
) -> Result<(), AppError> {
    use crate::{hover_preview, pinned_image};
    use uclip_core::{ClipKind, ErrorCode};

    let app = window.app_handle();
    let validate_preview = || match (window.label(), token.as_deref()) {
        ("main", None) => Ok(()),
        (hover_preview::LABEL, Some(token)) => {
            let matches = hover_preview::current(app)?.is_some_and(|request| {
                request.token == token && request.id == id && request.kind == ClipKind::Image
            });
            matches
                .then_some(())
                .ok_or_else(|| AppError::new(ErrorCode::NotFound))
        }
        _ => Err(AppError::new(ErrorCode::InvalidInput)),
    };
    validate_preview()?;
    static PIN_BUDGET: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let _permit = PIN_BUDGET
        .try_acquire()
        .map_err(|_| AppError::new(ErrorCode::Busy))?;
    let payload = state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .read_clip(id.clone())
        .await?;
    let image = pinned_image::PinnedImageData::try_from(payload)?;
    validate_preview()?;
    pinned_image::open(&window, image, false).await?;
    if let Some(token) = token.as_deref() {
        let _ = hover_preview::hide(app, Some(token), true);
    }
    Ok(())
}
#[tauri::command]
pub async fn clipboard_status(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<uclip_core::ClipboardStatus, AppError> {
    match &state.clipboard {
        Ok(service) => {
            let mut status = service.status().await?;
            status.shortcut_available = state_desktop_shortcut(&app);
            Ok(status)
        }
        Err(error) => {
            let core = state.core.as_ref().map_err(Clone::clone)?;
            let (policy, history_revision) = core.clipboard_status_snapshot().await?;
            Ok(uclip_core::ClipboardStatus {
                policy,
                history_revision,
                available: false,
                error: Some(error.clone()),
                paste_available: false,
                paste_target: false,
                shortcut_available: state_desktop_shortcut(&app),
            })
        }
    }
}
#[tauri::command]
pub async fn import_current_clipboard(state: State<'_, AppState>) -> Result<bool, AppError> {
    #[cfg(target_os = "linux")]
    return state
        .clipboard
        .as_ref()
        .map_err(Clone::clone)?
        .import_current()
        .await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = state;
        Err(AppError::new(uclip_core::ErrorCode::Restricted))
    }
}

#[tauri::command]
pub async fn update_capture_policy(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: uclip_core::UpdateCapturePolicy,
) -> Result<uclip_core::CapturePolicy, AppError> {
    let saved = match &state.clipboard {
        Ok(service) => service.update_policy(request).await,
        Err(error) => {
            let core = state.core.as_ref().map_err(Clone::clone)?;
            if request.enabled {
                let current = core.capture_policy().await?;
                if request.expected_revision != current.revision {
                    return Err(AppError::new(uclip_core::ErrorCode::Conflict));
                }
                if !current.enabled {
                    return Err(error.clone());
                }
            }
            core.update_capture_policy(request).await
        }
    }?;
    let _ = app.emit("settings-changed", ());
    #[cfg(target_os = "linux")]
    crate::native_tray_menu::refresh(&app).await;
    Ok(saved)
}
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn copy_clip(
    state: State<'_, AppState>,
    id: String,
    ids: Option<Vec<String>>,
    history_revision: Option<String>,
    paste: bool,
    fallback_to_copy: Option<bool>,
    wait_for_modifiers: Option<bool>,
    exclusion_generation: Option<u64>,
) -> Result<uclip_core::CopyResult, AppError> {
    let ids = ids.unwrap_or_else(|| vec![id]);
    state
        .result_exclusions
        .check(exclusion_generation, ids.iter().map(String::as_str))?;
    state
        .clipboard
        .as_ref()
        .map_err(Clone::clone)?
        .copy(
            ids,
            paste,
            fallback_to_copy.unwrap_or(false),
            history_revision,
            wait_for_modifiers.unwrap_or(false),
        )
        .await
}

#[tauri::command]
pub async fn change_clip_deletion(
    state: State<'_, AppState>,
    request: uclip_core::ChangeClipDeletion,
    exclusion_generation: Option<u64>,
) -> Result<uclip_core::ClipDeletionSnapshot, AppError> {
    state
        .result_exclusions
        .check(exclusion_generation, std::iter::once(request.id.as_str()))?;
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .change_clip_deletion(request)
        .await
}

#[tauri::command]
pub async fn change_clip_deletions(
    state: State<'_, AppState>,
    request: Vec<uclip_core::ChangeClipDeletion>,
    exclusion_generation: Option<u64>,
) -> Result<uclip_core::ClipDeletionBatch, AppError> {
    state
        .result_exclusions
        .check(exclusion_generation, request.iter().map(|r| r.id.as_str()))?;
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .change_clip_deletions(request)
        .await
}

#[tauri::command]
pub async fn purge_trash(
    state: State<'_, AppState>,
    request: uclip_core::PurgeTrash,
    exclusion_generation: Option<u64>,
) -> Result<u32, AppError> {
    if let uclip_core::PurgeTrash::Selected(targets) = &request {
        state
            .result_exclusions
            .check(exclusion_generation, targets.ids.iter().map(String::as_str))?;
    } else if exclusion_generation.is_some() {
        return Err(AppError::new(uclip_core::ErrorCode::Restricted));
    }
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .purge_trash(request)
        .await
}

fn state_desktop_shortcut(app: &tauri::AppHandle) -> bool {
    use tauri::Manager;
    app.state::<crate::desktop::DesktopState>()
        .shortcut_available
        .load(std::sync::atomic::Ordering::SeqCst)
}

#[tauri::command]
pub async fn change_clip_pin(
    state: State<'_, AppState>,
    request: uclip_core::ChangeClipPin,
) -> Result<uclip_core::ClipPinSnapshot, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .change_clip_pin(request)
        .await
}

#[tauri::command]
pub async fn update_clip_note(
    state: State<'_, AppState>,
    request: uclip_core::UpdateClipNote,
) -> Result<uclip_core::ClipNoteSnapshot, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .update_clip_note(request)
        .await
}

#[tauri::command]
pub async fn deduplicate_pinned(
    state: State<'_, AppState>,
    request: uclip_core::DeduplicatePinned,
) -> Result<uclip_core::DeduplicationSnapshot, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .deduplicate_pinned(request)
        .await
}

#[tauri::command]
pub async fn desktop_status(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<uclip_core::DesktopStatus, AppError> {
    use tauri::Manager;
    let preferences = state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .desktop_preferences()
        .await?;
    let autostart = app.clone();
    let enabled =
        tauri::async_runtime::spawn_blocking(move || crate::autostart::enabled(&autostart))
            .await
            .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
    let desktop = app.state::<crate::desktop::DesktopState>();
    Ok(uclip_core::DesktopStatus {
        keyboard: state
            .core
            .as_ref()
            .map_err(Clone::clone)?
            .keyboard_bindings()
            .await?,
        assigned_shortcut: desktop.assigned_shortcut(&preferences.shortcut),
        preferences,
        tray_available: desktop
            .tray_available
            .load(std::sync::atomic::Ordering::SeqCst),
        shortcut_available: state_desktop_shortcut(&app),
        autostart_enabled: enabled.as_ref().ok().copied(),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        hardware_acceleration: Some(app.state::<crate::graphics::Preferences>().status()),
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        hardware_acceleration: None,
        error: enabled
            .err()
            .or_else(|| desktop.autostart_error.lock().ok()?.clone()),
    })
}

#[tauri::command]
pub async fn set_hardware_acceleration(
    app: tauri::AppHandle,
    enabled: bool,
) -> Result<(), AppError> {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        use tauri::{Emitter, Manager};
        let writer = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            writer.state::<crate::graphics::Preferences>().save(enabled)
        })
        .await
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))??;
        let _ = app.emit("settings-changed", ());
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (app, enabled);
        Err(AppError::new(uclip_core::ErrorCode::Restricted))
    }
}

pub(crate) struct DesktopMutation<'a>(&'a std::sync::atomic::AtomicBool);
impl<'a> DesktopMutation<'a> {
    pub(crate) fn reserve(flag: &'a std::sync::atomic::AtomicBool) -> Result<Self, AppError> {
        flag.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| AppError::new(uclip_core::ErrorCode::Busy))?;
        Ok(Self(flag))
    }
}

impl Drop for DesktopMutation<'_> {
    fn drop(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[tauri::command]
pub fn quick_paste_settings(
    app: tauri::AppHandle,
) -> Result<uclip_core::QuickPasteSettings, AppError> {
    crate::quick_paste::settings(&app)
}

#[tauri::command]
pub async fn update_quick_paste_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: uclip_core::UpdateQuickPastePreferences,
) -> Result<uclip_core::QuickPasteSettings, AppError> {
    use crate::{desktop, quick_paste};
    use uclip_core::ErrorCode;

    let desktop = app.state::<desktop::DesktopState>();
    let _reservation = DesktopMutation::reserve(&desktop.updating)?;
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let existing = quick_paste::settings(&app)?;
    if existing.preferences.revision != request.expected_revision {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    if !(uclip_core::QUICK_PASTE_MIN_ITEMS..=uclip_core::QUICK_PASTE_MAX_ITEMS)
        .contains(&request.item_count)
    {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    let quick = app.state::<quick_paste::QuickPasteState>();
    let non_shortcut_only = request.shortcut == existing.preferences.shortcut
        && (request.include_pinned != existing.preferences.include_pinned
            || request.item_count != existing.preferences.item_count);
    if non_shortcut_only {
        let saved = core.update_quick_paste_preferences(request).await?;
        quick.cache(saved, existing.available, existing.error);
        let _ = app.emit("settings-changed", ());
        return quick_paste::settings(&app);
    }
    let next = request
        .shortcut
        .as_deref()
        .map(desktop::parse_shortcut)
        .transpose()?;
    if let Some(next) = next {
        let main = desktop
            .preferences()
            .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?
            .shortcut;
        if next == desktop::parse_shortcut(&main)?
            || crate::translation::binding(&app) == Some(next)
            || crate::plugins::shortcuts::reserved(&app, next)
        {
            return Err(AppError::new(ErrorCode::ShortcutConflict));
        }
    }
    let old = quick.binding();
    let registered =
        if let Some(next) = next.filter(|next| Some(*next) != old || !existing.available) {
            quick_paste::prepare_window(&app)?;
            let app = app.clone();
            tauri::async_runtime::spawn_blocking(move || quick_paste::register(&app, next))
                .await
                .map_err(|_| AppError::new(ErrorCode::Unavailable))??;
            Some(next)
        } else {
            None
        };
    let result = core.update_quick_paste_preferences(request).await;
    let unregister = match &result {
        Ok(saved) => {
            quick.cache(saved.clone(), next.is_some(), None);
            old.filter(|_| existing.available && old != next)
        }
        Err(_) => registered,
    };
    if let Some(shortcut) = unregister {
        let app = app.clone();
        let _ =
            tauri::async_runtime::spawn_blocking(move || quick_paste::unregister(&app, shortcut))
                .await;
    }
    result?;
    let _ = app.emit("settings-changed", ());
    quick_paste::settings(&app)
}

#[tauri::command]
pub async fn update_desktop_preferences(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: uclip_core::UpdateDesktopPreferences,
) -> Result<uclip_core::DesktopPreferences, AppError> {
    use uclip_core::ErrorCode;
    use {std::sync::atomic::Ordering, tauri::Manager};
    let desktop = app.state::<crate::desktop::DesktopState>();
    let _reservation = DesktopMutation::reserve(&desktop.updating)?;
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let previous = core.desktop_preferences().await?;
    if previous.revision != request.expected_revision {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    let next_shortcut = crate::desktop::parse_shortcut(&request.shortcut)?;
    if app.state::<crate::quick_paste::QuickPasteState>().binding() == Some(next_shortcut)
        || crate::translation::binding(&app) == Some(next_shortcut)
        || crate::plugins::shortcuts::reserved(&app, next_shortcut)
    {
        return Err(AppError::new(ErrorCode::ShortcutConflict));
    }
    let old_shortcut = crate::desktop::parse_shortcut(&previous.shortcut)?;
    let was_registered = desktop.shortcut_available.load(Ordering::SeqCst);
    let wayland = crate::desktop::wayland();
    let changes_window = request.native_titlebar != previous.native_titlebar
        || request.close_to_tray != previous.close_to_tray
        || request.auto_hide != previous.auto_hide;
    // Re-recording an unavailable shortcut is an explicit retry. Unrelated
    // window preferences must not cause an authorization dialog.
    let change_shortcut =
        next_shortcut != old_shortcut || (!was_registered && (!wayland || !changes_window));
    let mut newly_registered = false;
    if change_shortcut {
        let handle = app.clone();
        let value = request.shortcut.clone();
        let registered = tauri::async_runtime::spawn_blocking(move || {
            crate::desktop::register_shortcut(&handle, &value)
        })
        .await
        .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        match registered {
            Ok(()) => newly_registered = true,
            Err(error) if wayland || next_shortcut != old_shortcut => return Err(error),
            Err(_) => {}
        }
    }
    if (request.close_to_tray || request.auto_hide) && !desktop.recoverable() && !newly_registered {
        // Wayland keeps the user's X11 preferences on disk. The window event handlers
        // still require a working recovery path before they actually hide the window.
        let enables_hiding = (request.close_to_tray && !previous.close_to_tray)
            || (request.auto_hide && !previous.auto_hide);
        if !wayland || request.shortcut != previous.shortcut || enables_hiding || !changes_window {
            return Err(AppError::new(ErrorCode::Restricted));
        }
    }
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?;
    let operation = async {
        if request.native_titlebar != previous.native_titlebar {
            crate::desktop::set_titlebar(&window, request.native_titlebar).await?;
        }
        window
            .set_always_on_top(true)
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        core.update_desktop_preferences(request).await
    }
    .await;
    match operation {
        Ok(saved) => {
            desktop.cache(saved.clone());
            desktop
                .shortcut_available
                .store(was_registered || newly_registered, Ordering::SeqCst);
            if change_shortcut && was_registered && next_shortcut != old_shortcut {
                let handle = app.clone();
                let removed = tauri::async_runtime::spawn_blocking(move || {
                    crate::desktop::unbind_shortcut(&handle, old_shortcut)
                })
                .await;
                // A failed unregister must be visible; disable its callback by checking the current preference below.
                if !removed.is_ok_and(|r| r.is_ok()) {
                    eprintln!("desktop_shortcut_cleanup_failed");
                }
            }
            let _ = app.emit("settings-changed", ());
            Ok(saved)
        }
        Err(error) => {
            let _ = crate::desktop::set_titlebar(&window, previous.native_titlebar).await;
            let _ = window.set_always_on_top(true);
            if newly_registered {
                let handle = app.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    crate::desktop::unbind_shortcut(&handle, next_shortcut)
                })
                .await;
            }
            Err(error)
        }
    }
}

#[tauri::command]
pub async fn set_autostart(app: tauri::AppHandle, enabled: bool) -> Result<bool, AppError> {
    use tauri::Manager;
    let registration = app.clone();
    let actual =
        tauri::async_runtime::spawn_blocking(move || crate::autostart::set(&registration, enabled))
            .await
            .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))??;
    if let Ok(mut error) = app
        .state::<crate::desktop::DesktopState>()
        .autostart_error
        .lock()
    {
        *error = None;
    }
    Ok(actual)
}

#[tauri::command]
pub fn set_desktop_interaction(app: tauri::AppHandle, active: bool) {
    use tauri::Manager;
    app.state::<crate::desktop::DesktopState>()
        .protected
        .store(active, std::sync::atomic::Ordering::SeqCst);
}
#[tauri::command]
pub async fn hide_main_window(app: tauri::AppHandle) -> Result<(), AppError> {
    crate::hover_preview::hide(&app, None, false)?;
    use tauri::Manager;
    if !app.state::<crate::desktop::DesktopState>().recoverable() {
        return Err(AppError::new(uclip_core::ErrorCode::Restricted));
    }
    app.get_webview_window("main")
        .ok_or_else(|| AppError::new(uclip_core::ErrorCode::Unavailable))?
        .hide()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn minimize_window(window: tauri::WebviewWindow) -> Result<(), AppError> {
    if window.label() == "main" {
        crate::hover_preview::hide(window.app_handle(), None, false)?;
    }
    window
        .minimize()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn is_window_maximized(window: tauri::WebviewWindow) -> Result<bool, AppError> {
    window
        .is_maximized()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn toggle_window_maximized(window: tauri::WebviewWindow) -> Result<(), AppError> {
    if is_window_maximized(window.clone()).await? {
        window.unmaximize()
    } else {
        window.maximize()
    }
    .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn start_window_drag(window: tauri::WebviewWindow) -> Result<(), AppError> {
    // The window capability limits this command to the caller's own window.
    if window.label() == "quick-paste" && !crate::quick_paste::can_drag(&window) {
        return Err(AppError::new(uclip_core::ErrorCode::Restricted));
    }
    window
        .start_dragging()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn close_window(window: tauri::WebviewWindow) -> Result<(), AppError> {
    // CloseRequested applies the main-window and hover-preview lifetime rules.
    window
        .close()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn open_settings_window(app: tauri::AppHandle) -> Result<(), AppError> {
    show_settings(app, false).await
}

pub(crate) async fn show_settings(app: tauri::AppHandle, ai: bool) -> Result<(), AppError> {
    // Serialize this window's construction, including simultaneous menu/shortcut requests.
    static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _opening = OPENING.lock().await;
    if let Some(window) = app.get_webview_window("settings") {
        #[cfg(target_os = "macos")]
        return crate::desktop::macos_settings::reopen(&window, ai).await;
        #[cfg(not(target_os = "macos"))]
        return crate::desktop::focus_settings(&window, ai);
    }
    let parent = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::new(uclip_core::ErrorCode::Unavailable))?;
    let kind = uclip_core::AuxiliaryWindow::Settings;
    let monitor = parent.current_monitor().ok().flatten();
    let size = app
        .state::<crate::auxiliary_window::SizeState>()
        .fit(kind, monitor.as_ref());
    let minimum = kind.minimum_size();
    let maximum = f64::from(uclip_core::AuxiliaryWindow::MAXIMUM_DIMENSION);
    let page = if ai {
        "index.html?window=settings&page=ai"
    } else {
        "index.html?window=settings"
    };
    let builder = crate::window_frame::builder(&app, "settings", page, false)
        .on_permission_request(|webview, kind| {
            use tauri::webview::{PermissionKind, PermissionResponse};
            match kind {
                PermissionKind::Camera if webview.state::<crate::sync_qr::Camera>().take() => {
                    PermissionResponse::Allow
                }
                PermissionKind::Camera => PermissionResponse::Deny,
                _ => PermissionResponse::Default,
            }
        })
        .title(crate::desktop::settings_title(&app))
        .inner_size(f64::from(size.width), f64::from(size.height))
        .min_inner_size(f64::from(minimum.width), f64::from(minimum.height))
        .max_inner_size(maximum, maximum)
        .resizable(true);
    #[cfg(not(target_os = "macos"))]
    let builder = if parent.is_visible().unwrap_or(false) && !parent.is_minimized().unwrap_or(true)
    {
        builder
            .parent(&parent)
            .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?
    } else {
        builder
    };
    let window = builder
        .build()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))?;
    let result = async {
        crate::window_frame::prepare(&window, false).await?;
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        crate::auxiliary_window::attach_resize_tracking(&window, kind)?;
        #[cfg(target_os = "macos")]
        return crate::desktop::macos_settings::present(&window).await;
        #[cfg(not(target_os = "macos"))]
        {
            crate::window_frame::wait_for_theme(&window).await?;
            window
                .show()
                .and_then(|_| window.set_focus())
                .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
        }
    }
    .await;
    if result.is_err() {
        let _ = window.destroy();
    }
    result
}

#[tauri::command]
pub fn dismiss_tray_menu(window: tauri::WebviewWindow) -> Result<(), AppError> {
    if window.label() != "tray-menu" {
        return Err(AppError::new(uclip_core::ErrorCode::Restricted));
    }
    window
        .hide()
        .map_err(|_| AppError::new(uclip_core::ErrorCode::Unavailable))
}

#[tauri::command]
pub async fn quit_app(app: tauri::AppHandle) {
    crate::shutdown(app);
}

#[tauri::command]
pub async fn create_text(
    state: State<'_, AppState>,
    text: String,
    collection_id: Option<String>,
) -> Result<String, AppError> {
    uclip_core::ClipPayload::Text(text.clone()).validate()?;
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .create_text_in_collection(text, collection_id)
        .await
}

#[tauri::command]
pub async fn collections_list(
    state: State<'_, AppState>,
) -> Result<uclip_core::CollectionsSnapshot, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .collections()
        .await
}

#[tauri::command]
pub async fn collection_counts(
    state: State<'_, AppState>,
) -> Result<uclip_core::CollectionCounts, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .collection_counts()
        .await
}

#[tauri::command]
pub async fn create_collection(
    state: State<'_, AppState>,
    request: uclip_core::CreateCollection,
) -> Result<uclip_core::CollectionItem, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .create_collection(request)
        .await
}

#[tauri::command]
pub async fn rename_collection(
    state: State<'_, AppState>,
    request: uclip_core::RenameCollection,
) -> Result<uclip_core::CollectionItem, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .rename_collection(request)
        .await
}

#[tauri::command]
pub async fn transfer_clip(
    state: State<'_, AppState>,
    request: uclip_core::TransferClip,
) -> Result<uclip_core::ClipTransferSnapshot, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .transfer_clip(request)
        .await
}

#[tauri::command]
pub async fn delete_collection(
    state: State<'_, AppState>,
    request: uclip_core::DeleteCollection,
) -> Result<u32, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .delete_collection(request)
        .await
}

#[tauri::command]
pub async fn transfer_clips(
    state: State<'_, AppState>,
    request: uclip_core::TransferClips,
    exclusion_generation: Option<u64>,
) -> Result<uclip_core::ClipTransferBatch, AppError> {
    state.result_exclusions.check(
        exclusion_generation,
        request.clips.iter().map(|clip| clip.id.as_str()),
    )?;
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .transfer_clips(request)
        .await
}

#[tauri::command]
pub async fn editable_content(
    state: State<'_, AppState>,
    request: uclip_core::ClipVersion,
) -> Result<uclip_core::EditableContent, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .editable_content(request)
        .await
}

#[tauri::command]
pub async fn edit_clip(
    state: State<'_, AppState>,
    request: uclip_core::EditClip,
) -> Result<(), AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .edit_clip(request)
        .await
}

#[tauri::command]
pub async fn update_key_bindings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: uclip_core::UpdateKeyBindings,
) -> Result<uclip_core::KeyboardSnapshot, AppError> {
    let desktop = app.state::<crate::desktop::DesktopState>();
    let _reservation = DesktopMutation::reserve(&desktop.updating)?;
    if crate::plugins::shortcuts::window_conflict(&app, &request.bindings) {
        return Err(AppError::new(uclip_core::ErrorCode::ShortcutConflict));
    }
    let saved = state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .update_key_bindings(request)
        .await?;
    app.state::<crate::quick_paste::QuickPasteState>()
        .cache_keyboard_mode(&saved);
    let _ = app.emit("settings-changed", ());
    Ok(saved)
}

/// A resolved presentation locale. This does not mutate persisted settings.
#[tauri::command]
pub fn set_ui_language(
    app: tauri::AppHandle,
    language: uclip_core::Language,
) -> Result<(), AppError> {
    let resolved = match language {
        uclip_core::Language::ZhCn => 2,
        uclip_core::Language::En => 1,
        uclip_core::Language::System => {
            return Err(AppError::new(uclip_core::ErrorCode::InvalidInput));
        }
    };
    app.state::<crate::desktop::DesktopState>()
        .ui_language
        .store(resolved, std::sync::atomic::Ordering::SeqCst);
    crate::desktop::update_ui_language(&app)
}

#[tauri::command]
pub async fn show_hover_preview(
    app: tauri::AppHandle,
    request: uclip_core::HoverPreviewRequest,
    previous_token: Option<String>,
) -> Result<bool, AppError> {
    let token = request.token.clone();
    let result = crate::hover_preview::show(app.clone(), request, previous_token).await;
    if result.is_err() {
        let _ = crate::hover_preview::hide(&app, Some(&token), false);
    }
    result
}
#[tauri::command]
pub fn hide_hover_preview(
    app: tauri::AppHandle,
    token: String,
    unless_hovered: bool,
) -> Result<(), AppError> {
    crate::hover_preview::hide(&app, Some(&token), unless_hovered)
}
#[tauri::command]
pub fn get_hover_preview(
    app: tauri::AppHandle,
) -> Result<Option<uclip_core::HoverPreviewRequest>, AppError> {
    crate::hover_preview::current(&app)
}
#[tauri::command]
pub fn hover_preview_presence(
    app: tauri::AppHandle,
    token: String,
    hovered: bool,
) -> Result<(), AppError> {
    crate::hover_preview::presence(app, token, hovered)
}
