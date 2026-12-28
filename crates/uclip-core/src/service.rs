use std::{path::PathBuf, sync::Arc};

use tokio::sync::{mpsc, oneshot, watch, Mutex, Semaphore};

use crate::{AppError, ErrorCode, SettingsSnapshot, Storage, SyncCapacity, UpdateSettings};

const QUEUE_CAPACITY: usize = 64;
type Operation = Box<dyn FnOnce(Result<&mut Storage, AppError>) + Send>;
type Reply<T> = oneshot::Sender<Result<T, AppError>>;

enum Request {
    Update(UpdateSettings, Reply<SettingsSnapshot>),
    Operation(Operation),
    Shutdown(Reply<()>),
}

/// Bounded admission, one SQLite writer, and WAL read-only connections for latency-sensitive reads.
#[derive(Clone)]
pub struct CoreService {
    sender: mpsc::Sender<Request>,
    replica_worker: Option<Arc<str>>,
    reader: Arc<Mutex<Option<rusqlite::Connection>>>,
    read_admission: Arc<Semaphore>,
    history_reader: Arc<Mutex<Option<rusqlite::Connection>>>,
    history_read_admission: Arc<Semaphore>,
    history_changes: watch::Sender<i64>,
}

impl CoreService {
    pub async fn open(path: PathBuf) -> Result<Self, AppError> {
        Self::open_with_host(path, None).await
    }

    /// Supply the capturing machine's label once, outside the clipboard hot path.
    pub async fn open_with_host(
        path: PathBuf,
        source_host: Option<String>,
    ) -> Result<Self, AppError> {
        let (sender, mut receiver) = mpsc::channel(QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = oneshot::channel();
        let reader = Arc::new(Mutex::new(None));
        let worker_reader = reader.clone();
        let history_reader = Arc::new(Mutex::new(None));
        let worker_history_reader = history_reader.clone();
        let (history_changes, _) = watch::channel(0);
        let worker_history_changes = history_changes.clone();
        std::thread::Builder::new()
            .name("uclip-storage".into())
            .spawn(move || {
                let mut storage = match Storage::open(&path).and_then(|mut storage| {
                    storage.source_host =
                        source_host.filter(|name| crate::history::valid_host(name));
                    let initial_revision =
                        crate::history::history_revision_number(&storage.connection)?;
                    Ok((
                        storage,
                        Storage::open_readonly(&path)?,
                        Storage::open_readonly(&path)?,
                        initial_revision,
                    ))
                }) {
                    Ok((storage, read_connection, history_connection, initial_revision)) => {
                        *worker_reader.blocking_lock() = Some(read_connection);
                        *worker_history_reader.blocking_lock() = Some(history_connection);
                        worker_history_changes.send_replace(initial_revision);
                        let _ = ready_tx.send(Ok(()));
                        storage
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                        return;
                    }
                };
                while let Some(request) = receiver.blocking_recv() {
                    match request {
                        Request::Operation(run) => {
                            let before_changes = storage.connection.total_changes();
                            run(Ok(&mut storage));
                            if storage.connection.total_changes() != before_changes {
                                if let Ok(revision) =
                                    crate::history::history_revision_number(&storage.connection)
                                {
                                    worker_history_changes.send_if_modified(|current| {
                                        if *current != revision {
                                            *current = revision;
                                            true
                                        } else {
                                            false
                                        }
                                    });
                                }
                            }
                        }
                        Request::Update(input, reply) => {
                            let _ = reply.send(storage.update_settings(input));
                        }
                        Request::Shutdown(reply) => {
                            receiver.close();
                            *worker_reader.blocking_lock() = None;
                            *worker_history_reader.blocking_lock() = None;
                            // Requests admitted behind shutdown are rejected explicitly.
                            while let Some(pending) = receiver.blocking_recv() {
                                match pending {
                                    Request::Operation(run) => {
                                        run(Err(AppError::new(ErrorCode::Unavailable)))
                                    }
                                    Request::Update(_, r) => {
                                        let _ = r.send(Err(AppError::new(ErrorCode::Unavailable)));
                                    }
                                    Request::Shutdown(r) => {
                                        let _ = r.send(Err(AppError::new(ErrorCode::Unavailable)));
                                    }
                                }
                            }
                            let result = storage.checkpoint();
                            drop(storage);
                            let _ = reply.send(result);
                            break;
                        }
                    }
                }
            })
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        ready_rx
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))??;
        Ok(Self {
            sender,
            replica_worker: None,
            reader,
            read_admission: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            history_reader,
            history_read_admission: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            history_changes,
        })
    }

    pub fn subscribe_history_changes(&self) -> watch::Receiver<i64> {
        self.history_changes.subscribe()
    }

    async fn read_on<T: Send + 'static>(
        reader: &Arc<Mutex<Option<rusqlite::Connection>>>,
        admission: &Arc<Semaphore>,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        let permit = admission
            .clone()
            .try_acquire_owned()
            .map_err(|_| AppError::new(ErrorCode::Busy))?;
        // Queue behind the connection asynchronously so only one read occupies the blocking pool.
        let guard = reader.clone().lock_owned().await;
        let run = move || {
            // Keep admission and connection ownership even if the caller stops waiting.
            let _permit = permit;
            let connection = guard
                .as_ref()
                .ok_or_else(|| AppError::new(ErrorCode::Unavailable))?;
            operation(connection)
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle
                .spawn_blocking(run)
                .await
                .map_err(|_| AppError::new(ErrorCode::Unavailable))?,
            Err(_) => run(),
        }
    }

    async fn read_only<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        Self::read_on(&self.reader, &self.read_admission, operation).await
    }

    pub(crate) async fn history_read_only<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        Self::read_on(
            &self.history_reader,
            &self.history_read_admission,
            operation,
        )
        .await
    }

    fn submit(&self, request: Request) -> Result<(), AppError> {
        self.sender.try_send(request).map_err(|error| {
            AppError::new(match error {
                mpsc::error::TrySendError::Full(_) => ErrorCode::Busy,
                mpsc::error::TrySendError::Closed(_) => ErrorCode::Unavailable,
            })
        })
    }

    pub async fn settings(&self) -> Result<SettingsSnapshot, AppError> {
        self.read_only(Storage::settings_on).await
    }

    pub async fn update_settings(
        &self,
        input: UpdateSettings,
    ) -> Result<SettingsSnapshot, AppError> {
        let (reply, response) = oneshot::channel();
        self.submit(Request::Update(input, reply))?;
        // No mutation timeout: cancellation of a wait must not imply rollback of an accepted write.
        response
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?
    }

    fn submit_operation<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Storage) -> Result<T, AppError> + Send + 'static,
    ) -> Result<oneshot::Receiver<Result<T, AppError>>, AppError> {
        let (reply, response) = oneshot::channel();
        let worker = self.replica_worker.clone();
        self.submit(Request::Operation(Box::new(move |storage| {
            let _ = reply.send(storage.and_then(|s| {
                // Check on the SQLite writer, including jobs already queued when a
                // switch committed. Detached LAN sessions can outlive their listener.
                if let Some(device) = worker {
                    let active: bool = s
                        .connection
                        .prepare_cached("SELECT device=?1 FROM replica_state WHERE singleton=1")?
                        .query_row([&*device], |row| row.get(0))?;
                    if !active {
                        return Err(AppError::new(ErrorCode::Conflict));
                    }
                }
                operation(s)
            }));
        })))?;
        Ok(response)
    }

    pub(crate) async fn operation<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut Storage) -> Result<T, AppError> + Send + 'static,
    ) -> Result<T, AppError> {
        self.submit_operation(operation)?
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?
    }
    pub async fn replica_device(&self) -> Result<String, AppError> {
        self.operation(|s| s.replica_device()).await
    }

    pub fn for_replica_worker(&self, device: uuid::Uuid) -> Self {
        let mut worker = self.clone();
        worker.replica_worker = Some(device.to_string().into());
        worker
    }

    pub async fn enroll_replica(&self) -> Result<(), AppError> {
        self.operation(|s| s.enroll_replica()).await
    }

    pub async fn replica_profile(&self) -> Result<Option<String>, AppError> {
        self.operation(|s| s.replica_profile()).await
    }

    pub async fn save_replica_profile(
        &self,
        profile: String,
        from_now: bool,
    ) -> Result<(), AppError> {
        self.operation(move |s| s.save_replica_profile(profile, from_now))
            .await
    }

    pub async fn join_replica_profile(
        &self,
        profile: String,
        mode: crate::SyncJoinMode,
    ) -> Result<Option<PathBuf>, AppError> {
        self.operation(move |s| s.join_replica_profile(profile, mode))
            .await
    }

    pub async fn switch_replica_profile(
        &self,
        profile: String,
        mode: crate::SyncJoinMode,
        device: uuid::Uuid,
    ) -> Result<PathBuf, AppError> {
        self.operation(move |s| s.switch_replica_profile(profile, mode, device))
            .await
    }

    pub async fn replica_inventory(&self) -> Result<Vec<crate::ReplicaStamp>, AppError> {
        self.operation(|s| s.replica_inventory()).await
    }

    pub async fn replica_paste_order(&self) -> Result<crate::ReplicaPasteOrder, AppError> {
        if self.replica_worker.is_some() {
            return self.operation(|s| s.replica_paste_order()).await;
        }
        self.history_read_only(Storage::replica_paste_order_on)
            .await
    }

    pub async fn apply_replica_paste_order(
        &self,
        order: crate::ReplicaPasteOrder,
    ) -> Result<bool, AppError> {
        self.operation(move |s| s.apply_replica_paste_order(order))
            .await
    }

    pub async fn replica_usage(&self) -> Result<(SyncCapacity, u32), AppError> {
        self.history_read_only(Storage::replica_usage_on).await
    }

    pub async fn replica_entry(
        &self,
        stamp: crate::ReplicaStamp,
    ) -> Result<Option<crate::ReplicaEntry>, AppError> {
        self.operation(move |s| s.replica_entry(&stamp)).await
    }

    pub async fn needed_replica_entries(
        &self,
        stamps: Vec<crate::ReplicaStamp>,
    ) -> Result<Vec<crate::ReplicaStamp>, AppError> {
        self.operation(move |s| s.needed_replica_entries(stamps))
            .await
    }

    /// Distinguish an invalid record body from a failed storage operation.
    pub async fn receive_replica_entry(
        &self,
        entry: crate::ReplicaEntry,
    ) -> Result<crate::ReplicaApply, AppError> {
        self.operation(move |s| s.receive_replica_entry(entry))
            .await
    }

    pub async fn apply_replica_entry(&self, entry: crate::ReplicaEntry) -> Result<bool, AppError> {
        self.operation(move |s| s.apply_replica_entry(entry)).await
    }

    pub async fn remote_file_tickets(
        &self,
        ids: Vec<String>,
    ) -> Result<Vec<(String, crate::FileTicket)>, AppError> {
        self.operation(move |s| s.remote_file_tickets(ids)).await
    }

    pub async fn clipboard_payload(
        &self,
        ids: Vec<String>,
        history_revision: Option<String>,
        slot_revision: Option<String>,
        staged: Vec<crate::FileReplacement>,
    ) -> Result<crate::ClipPayload, AppError> {
        self.history_read_only(move |conn| {
            Storage::clipboard_payload_on(
                conn,
                &ids,
                history_revision.as_deref(),
                slot_revision.as_deref(),
                staged,
            )
        })
        .await
    }

    pub async fn replica_grant(&self, token: String) -> Result<Vec<String>, AppError> {
        self.operation(move |s| s.replica_grant(&token)).await
    }

    pub async fn inspect_remote_file(
        &self,
        clip: crate::ClipVersion,
    ) -> Result<crate::RemoteFileRecord, AppError> {
        self.history_read_only(move |conn| Storage::inspect_remote_file_on(conn, &clip))
            .await
    }

    pub async fn ensure_local_file_ticket(
        &self,
        clip: crate::ClipVersion,
    ) -> Result<(crate::FileTicket, Vec<String>), AppError> {
        self.operation(move |s| s.ensure_local_file_ticket(&clip))
            .await
    }

    pub async fn capture_policy(&self) -> Result<crate::CapturePolicy, AppError> {
        self.read_only(crate::history::read_capture_policy).await
    }
    pub async fn history_revision(&self) -> Result<String, AppError> {
        self.read_only(crate::history::read_history_revision).await
    }
    pub async fn clipboard_status_snapshot(
        &self,
    ) -> Result<(crate::CapturePolicy, String), AppError> {
        self.read_only(crate::history::read_clipboard_status_snapshot)
            .await
    }
    pub async fn update_capture_policy(
        &self,
        request: crate::UpdateCapturePolicy,
    ) -> Result<crate::CapturePolicy, AppError> {
        self.operation(move |s| s.update_capture_policy(request))
            .await
    }
    pub async fn create_text(&self, text: String) -> Result<String, AppError> {
        self.operation(move |s| s.create_text(text)).await
    }
    pub async fn create_text_in_collection(
        &self,
        text: String,
        collection_id: Option<String>,
    ) -> Result<String, AppError> {
        self.operation(move |s| s.create_text_in_collection(text, collection_id))
            .await
    }

    pub async fn create_clip_version(
        &self,
        payload: crate::ClipPayload,
        collection_id: Option<String>,
    ) -> Result<crate::ClipVersion, AppError> {
        self.operation(move |s| s.create_clip_version(payload, collection_id))
            .await
    }
    pub async fn collections(&self) -> Result<crate::CollectionsSnapshot, AppError> {
        self.read_only(Storage::collections_on).await
    }
    pub async fn collection_counts(&self) -> Result<crate::CollectionCounts, AppError> {
        self.history_read_only(Storage::collection_counts_on).await
    }
    pub async fn create_collection(
        &self,
        request: crate::CreateCollection,
    ) -> Result<crate::CollectionItem, AppError> {
        self.operation(move |s| s.create_collection(request)).await
    }
    pub async fn rename_collection(
        &self,
        request: crate::RenameCollection,
    ) -> Result<crate::CollectionItem, AppError> {
        self.operation(move |s| s.rename_collection(request)).await
    }
    pub async fn transfer_clip(
        &self,
        request: crate::TransferClip,
    ) -> Result<crate::ClipTransferSnapshot, AppError> {
        self.operation(move |s| s.transfer_clip(request)).await
    }

    pub async fn delete_collection(
        &self,
        request: crate::DeleteCollection,
    ) -> Result<u32, AppError> {
        self.operation(move |s| s.delete_collection(request)).await
    }

    pub async fn transfer_clips(
        &self,
        request: crate::TransferClips,
    ) -> Result<crate::ClipTransferBatch, AppError> {
        self.operation(move |s| s.transfer_clips(request)).await
    }

    /// An approved batch is all-or-nothing. Never substitute a newer revision or
    /// a different row for an item that disappeared after the approval prompt.
    pub async fn read_text_excerpts(
        &self,
        clips: Vec<crate::ClipVersion>,
    ) -> Result<Vec<String>, AppError> {
        if clips.is_empty() || clips.len() > 12 {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        self.history_read_only(move |connection| {
            let snapshot = connection.unchecked_transaction()?;
            let mut statement = snapshot.prepare(
                "SELECT text FROM clips WHERE id=?1 AND revision=?2 AND kind='text' AND deleted=0",
            )?;
            let mut excerpts = Vec::with_capacity(clips.len());
            for clip in clips {
                let mut rows =
                    statement.query(rusqlite::params![clip.id, clip.expected_revision])?;
                let row = rows
                    .next()?
                    .ok_or_else(|| AppError::new(ErrorCode::Conflict))?;
                let text = row
                    .get_ref(0)?
                    .as_str()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?;
                excerpts.push(text[..text.floor_char_boundary(4096)].to_owned());
            }
            Ok(excerpts)
        })
        .await
    }

    /// Count full records on demand without sending clipboard content to the WebView.
    pub async fn text_line_counts(
        &self,
        clips: Vec<crate::ClipVersion>,
    ) -> Result<std::collections::HashMap<String, usize>, AppError> {
        if clips.len() > 32 {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        self.read_only(move |connection| {
            let mut statement = connection.prepare_cached(
                "SELECT text FROM clips WHERE id=?1 AND revision=?2 AND kind='text'",
            )?;
            let mut counts = std::collections::HashMap::with_capacity(clips.len());
            for clip in clips {
                let mut rows =
                    statement.query(rusqlite::params![clip.id, clip.expected_revision])?;
                if let Some(row) = rows.next()? {
                    let text = row
                        .get_ref(0)?
                        .as_str()
                        .map_err(|_| AppError::new(ErrorCode::Storage))?;
                    counts.insert(clip.id, text.split('\n').count());
                }
            }
            Ok(counts)
        })
        .await
    }
    pub async fn editable_content(
        &self,
        clip: crate::ClipVersion,
    ) -> Result<crate::EditableContent, AppError> {
        self.history_read_only(move |conn| Storage::editable_content_on(conn, &clip))
            .await
    }

    pub async fn edit_clip(&self, request: crate::EditClip) -> Result<(), AppError> {
        self.operation(move |s| s.edit_clip(request)).await
    }
    pub async fn capture(&self, payload: crate::ClipPayload) -> Result<Option<String>, AppError> {
        self.operation(move |s| s.capture(payload)).await
    }
    pub async fn capture_with_source(
        &self,
        payload: crate::ClipPayload,
        source_app: Option<String>,
    ) -> Result<Option<String>, AppError> {
        self.submit_capture(payload, source_app)?
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?
    }
    pub fn submit_capture(
        &self,
        payload: crate::ClipPayload,
        source_app: Option<String>,
    ) -> Result<oneshot::Receiver<Result<Option<String>, AppError>>, AppError> {
        self.submit_operation(move |s| s.capture_with_source(payload, source_app))
    }
    pub fn submit_formatted(
        &self,
        payload: crate::ClipPayload,
        source: Option<String>,
        formats: crate::workflow::Formats,
    ) -> Result<oneshot::Receiver<Result<Option<String>, AppError>>, AppError> {
        self.submit_operation(move |s| s.capture_formatted(payload, source, formats))
    }

    pub async fn history(
        &self,
        request: crate::HistoryQuery,
    ) -> Result<crate::HistoryPage, AppError> {
        self.history_window(request, false, None).await
    }
    pub async fn history_window(
        &self,
        request: crate::HistoryQuery,
        trash: bool,
        count: Option<u32>,
    ) -> Result<crate::HistoryPage, AppError> {
        self.history_read_only(move |conn| Storage::history_window_on(conn, request, trash, count))
            .await
    }
    pub async fn history_position(
        &self,
        request: crate::HistoryQuery,
        trash: bool,
        id: String,
    ) -> Result<Option<u32>, AppError> {
        self.history_read_only(move |conn| Storage::history_position_on(conn, request, trash, &id))
            .await
    }
    pub async fn filter_history(
        &self,
        filter: crate::HistoryFilter,
        limit: u32,
    ) -> Result<crate::HistoryPage, AppError> {
        self.history_read_only(move |conn| Storage::filter_history_on(conn, filter, limit))
            .await
    }
    pub async fn filter_history_snapshot(
        &self,
        filter: crate::HistoryFilter,
        limit: u32,
    ) -> Result<(crate::HistoryPage, Vec<crate::ClipVersion>), AppError> {
        self.history_read_only(move |conn| Storage::filter_history_snapshot_on(conn, filter, limit))
            .await
    }
    pub async fn filter_history_window(
        &self,
        filter: crate::HistoryFilter,
        offset: u32,
        expected_revision: Option<String>,
        count: Option<u32>,
        is_current: impl Fn() -> bool + Send + 'static,
    ) -> Result<crate::HistoryPage, AppError> {
        if count.is_some() && expected_revision.is_none() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        self.history_read_only(move |conn| {
            Storage::filter_history_window_on(
                conn,
                filter,
                offset,
                expected_revision,
                count,
                is_current,
            )
        })
        .await
    }
    pub async fn history_content(
        &self,
        request: crate::HistoryQuery,
        count: u32,
    ) -> Result<Vec<(crate::HistoryItem, crate::ClipPayload)>, AppError> {
        self.operation(move |s| s.history_content(request, count))
            .await
    }
    pub async fn search_history(
        &self,
        request: crate::HistoryQuery,
        trash: bool,
        count: Option<u32>,
        on_first_page: Option<impl FnOnce(crate::HistoryPage) + Send + 'static>,
        is_current: impl Fn() -> bool + Send + 'static,
    ) -> Result<crate::HistoryPage, AppError> {
        self.search_history_excluding(request, trash, count, None, on_first_page, is_current)
            .await
    }
    pub async fn search_history_excluding(
        &self,
        request: crate::HistoryQuery,
        trash: bool,
        count: Option<u32>,
        excluded: Option<Arc<std::collections::HashSet<String>>>,
        on_first_page: Option<impl FnOnce(crate::HistoryPage) + Send + 'static>,
        is_current: impl Fn() -> bool + Send + 'static,
    ) -> Result<crate::HistoryPage, AppError> {
        self.search_with_options(
            request,
            trash,
            count,
            excluded,
            Default::default(),
            on_first_page,
            is_current,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn search_with_options(
        &self,
        request: crate::HistoryQuery,
        trash: bool,
        count: Option<u32>,
        excluded: Option<Arc<std::collections::HashSet<String>>>,
        options: crate::workflow::SearchOptions,
        on_first_page: Option<impl FnOnce(crate::HistoryPage) + Send + 'static>,
        is_current: impl Fn() -> bool + Send + 'static,
    ) -> Result<crate::HistoryPage, AppError> {
        self.history_read_only(move |conn| {
            Storage::search_history_excluding_on(
                conn,
                request,
                trash,
                count,
                excluded,
                options,
                on_first_page,
                is_current,
            )
        })
        .await
    }
    pub async fn quick_paste_slots(
        &self,
        include_pinned: bool,
        limit: u32,
    ) -> Result<Vec<crate::QuickPasteSlot>, AppError> {
        self.read_only(move |conn| Storage::quick_paste_slots_on(conn, include_pinned, limit))
            .await
    }
    pub async fn search_quick_paste_page(
        &self,
        query: String,
        cursor: Option<crate::QuickPasteCursor>,
        is_current: impl Fn() -> bool + Send + 'static,
    ) -> Result<crate::QuickPastePage, AppError> {
        self.read_only(move |conn| {
            let matcher = crate::history::pattern(&query, true)?;
            Storage::query_quick_paste_slots(conn, true, 50, Some(&matcher), cursor, is_current)
        })
        .await
    }
    pub async fn quick_paste_item(
        &self,
        clip: crate::ClipVersion,
    ) -> Result<crate::HistoryItem, AppError> {
        self.read_only(move |conn| Storage::quick_paste_item_on(conn, clip))
            .await
    }
    pub async fn read_quick_paste_slot(
        &self,
        id: String,
        revision: String,
    ) -> Result<crate::ClipPayload, AppError> {
        self.read_only(move |conn| Storage::read_clip_version_on(conn, &id, &revision))
            .await
    }
    pub async fn auxiliary_window_size(
        &self,
        window: crate::AuxiliaryWindow,
    ) -> Result<crate::AuxiliaryWindowSize, AppError> {
        self.operation(move |s| s.auxiliary_window_size(window))
            .await
    }

    pub async fn saved_auxiliary_window_size(
        &self,
        window: crate::AuxiliaryWindow,
    ) -> Result<Option<crate::AuxiliaryWindowSize>, AppError> {
        self.operation(move |s| s.saved_auxiliary_window_size(window))
            .await
    }
    pub async fn save_auxiliary_window_size(
        &self,
        window: crate::AuxiliaryWindow,
        size: crate::AuxiliaryWindowSize,
    ) -> Result<(), AppError> {
        self.operation(move |s| s.save_auxiliary_window_size(window, size))
            .await
    }
    pub async fn quick_paste_preferences(&self) -> Result<crate::QuickPastePreferences, AppError> {
        self.operation(|s| s.quick_paste_preferences()).await
    }
    pub async fn update_quick_paste_preferences(
        &self,
        request: crate::UpdateQuickPastePreferences,
    ) -> Result<crate::QuickPastePreferences, AppError> {
        self.operation(move |s| s.update_quick_paste_preferences(request))
            .await
    }
    pub async fn read_clip(&self, id: String) -> Result<crate::ClipPayload, AppError> {
        self.read_clip_in_history(id, None).await
    }
    pub async fn read_clip_version(
        &self,
        id: String,
        revision: String,
    ) -> Result<crate::ClipPayload, AppError> {
        self.history_read_only(move |conn| Storage::read_clip_version_on(conn, &id, &revision))
            .await
    }
    /// Read ordered text or image records in one snapshot. A stale item or
    /// exhausted byte budget invalidates the entire selection.
    pub async fn read_content_batch(
        &self,
        clips: Vec<crate::ClipVersion>,
        kind: crate::ClipKind,
        max_bytes: usize,
    ) -> Result<Vec<crate::ClipPayload>, AppError> {
        use crate::{ClipKind, ClipPayload};
        self.history_read_only(move |conn| {
            let snapshot = conn.unchecked_transaction()?;
            let mut remaining = max_bytes.min(crate::history::MAX_LOCAL_HISTORY_BYTES as usize);
            let mut seen = std::collections::HashSet::new();
            let mut items = Vec::new();
            for clip in &clips {
                if !seen.insert(&clip.id) {
                    return Err(AppError::new(ErrorCode::InvalidInput));
                }
                let revision = crate::history::mutation_revision(&clip.expected_revision)?;
                let item = Storage::read_active_clip(&snapshot, &clip.id, Some(revision))?;
                let bytes = match (&item, kind) {
                    (ClipPayload::Text(text), ClipKind::Text) => text.len(),
                    (ClipPayload::Image { rgba, .. }, ClipKind::Image) => rgba.len(),
                    _ => return Err(AppError::new(ErrorCode::Restricted)),
                };
                remaining = remaining
                    .checked_sub(bytes)
                    .ok_or_else(|| AppError::new(ErrorCode::LimitExceeded))?;
                items.push(item);
            }
            Ok(items)
        })
        .await
    }
    pub async fn read_clip_in_history(
        &self,
        id: String,
        expected_revision: Option<String>,
    ) -> Result<crate::ClipPayload, AppError> {
        self.history_read_only(move |conn| {
            Storage::read_clip_in_history_on(conn, &id, expected_revision.as_deref())
        })
        .await
    }
    pub async fn read_clips(&self, ids: Vec<String>) -> Result<crate::ClipPayload, AppError> {
        self.clipboard_payload(ids, None, None, Vec::new()).await
    }
    pub async fn read_clips_at_revision(
        &self,
        ids: Vec<String>,
        revision: String,
    ) -> Result<crate::ClipPayload, AppError> {
        self.clipboard_payload(ids, Some(revision), None, Vec::new())
            .await
    }
    pub async fn change_clip_deletion(
        &self,
        request: crate::ChangeClipDeletion,
    ) -> Result<crate::ClipDeletionSnapshot, AppError> {
        self.operation(move |s| s.change_clip_deletion(request))
            .await
    }
    pub async fn delete_clip(&self, id: String) -> Result<crate::ClipDeletionSnapshot, AppError> {
        self.operation(move |s| s.delete_clip(id)).await
    }
    pub async fn change_clip_deletions(
        &self,
        requests: Vec<crate::ChangeClipDeletion>,
    ) -> Result<crate::ClipDeletionBatch, AppError> {
        self.operation(move |s| s.change_clip_deletions(requests))
            .await
    }
    pub async fn trash_previewed(
        &self,
        expected_revision: String,
        clips: Vec<crate::ClipVersion>,
    ) -> Result<u32, AppError> {
        self.operation(move |s| s.trash_previewed(expected_revision, clips))
            .await
    }
    pub async fn purge_trash(&self, request: crate::PurgeTrash) -> Result<u32, AppError> {
        self.operation(move |s| s.purge_trash(request)).await
    }
    pub async fn mark_used(&self, id: String) -> Result<(), AppError> {
        self.operation(move |s| s.mark_used(&id)).await
    }
    pub async fn promote_pasted(&self, ids: Vec<String>) -> Result<(), AppError> {
        self.operation(move |s| s.promote_pasted(&ids)).await
    }
    pub async fn change_clip_pin(
        &self,
        request: crate::ChangeClipPin,
    ) -> Result<crate::ClipPinSnapshot, AppError> {
        self.operation(move |s| s.change_clip_pin(request)).await
    }
    pub async fn update_clip_note(
        &self,
        request: crate::UpdateClipNote,
    ) -> Result<crate::ClipNoteSnapshot, AppError> {
        self.operation(move |s| s.update_clip_note(request)).await
    }
    pub async fn deduplicate_pinned(
        &self,
        request: crate::DeduplicatePinned,
    ) -> Result<crate::DeduplicationSnapshot, AppError> {
        self.operation(move |s| s.deduplicate_pinned(request)).await
    }
    pub async fn keyboard_bindings(&self) -> Result<crate::KeyboardSnapshot, AppError> {
        self.operation(|s| s.keyboard_bindings()).await
    }
    pub async fn update_key_bindings(
        &self,
        request: crate::UpdateKeyBindings,
    ) -> Result<crate::KeyboardSnapshot, AppError> {
        self.operation(move |s| s.update_key_bindings(request))
            .await
    }
    pub async fn desktop_preferences(&self) -> Result<crate::DesktopPreferences, AppError> {
        self.operation(|s| s.desktop_preferences()).await
    }
    pub async fn take_autostart_default(&self) -> Result<bool, AppError> {
        self.operation(|s| s.take_autostart_default()).await
    }
    pub async fn update_desktop_preferences(
        &self,
        request: crate::UpdateDesktopPreferences,
    ) -> Result<crate::DesktopPreferences, AppError> {
        self.operation(move |s| s.update_desktop_preferences(request))
            .await
    }
    pub async fn window_placement(&self) -> Result<Option<crate::WindowPlacement>, AppError> {
        self.operation(|s| s.window_placement()).await
    }
    pub async fn save_window_placement(
        &self,
        placement: crate::WindowPlacement,
    ) -> Result<(), AppError> {
        self.operation(move |s| s.save_window_placement(placement))
            .await
    }

    pub async fn shutdown(&self) -> Result<(), AppError> {
        let (reply, response) = oneshot::channel();
        // Shutdown waits for admission; ordinary calls never accumulate an unbounded wait queue.
        self.sender
            .send(Request::Shutdown(reply))
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        response
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_queue_returns_busy_before_accepting_work() {
        // Keep receiver alive without a consumer to test admission deterministically.
        let (sender, _receiver) = mpsc::channel(1);
        let (history_changes, _) = watch::channel(0);
        let service = CoreService {
            replica_worker: None,
            sender,
            reader: Arc::new(Mutex::new(None)),
            read_admission: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            history_reader: Arc::new(Mutex::new(None)),
            history_read_admission: Arc::new(Semaphore::new(QUEUE_CAPACITY)),
            history_changes,
        };
        let _first = service.submit_operation(|_| Ok(())).unwrap();
        assert_eq!(
            service.submit_operation(|_| Ok(())).unwrap_err().code,
            ErrorCode::Busy
        );
    }

    #[test]
    fn queued_reads_are_bounded_and_leave_the_blocking_pool_free() {
        use std::{
            future::Future,
            task::{Context, Waker},
            time::Duration,
        };

        tokio::runtime::Builder::new_current_thread()
            .max_blocking_threads(1)
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let directory = tempfile::tempdir().unwrap();
                let service = CoreService::open(directory.path().join("read.sqlite3"))
                    .await
                    .unwrap();
                let reader = service.reader.lock().await;
                let mut reads: Vec<_> = (0..QUEUE_CAPACITY)
                    .map(|_| Box::pin(service.settings()))
                    .collect();
                let mut context = Context::from_waker(Waker::noop());
                for read in &mut reads {
                    assert!(read.as_mut().poll(&mut context).is_pending());
                }

                assert_eq!(service.settings().await.unwrap_err().code, ErrorCode::Busy);
                tokio::time::timeout(Duration::from_secs(2), tokio::task::spawn_blocking(|| {}))
                    .await
                    .expect("waiting reads should leave the blocking pool free")
                    .unwrap();

                drop(reads.pop());
                assert_eq!(service.read_admission.available_permits(), 1);
                drop(reads);
                drop(reader);
                assert_eq!(service.settings().await.unwrap().revision, "0");
                service.shutdown().await.unwrap();
            });
    }

    #[tokio::test]
    async fn history_changes_notify_on_capture_and_reads_bypass_blocked_writer() {
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let service = CoreService::open(directory.path().join("notify.sqlite3"))
            .await
            .unwrap();
        let mut changes = service.subscribe_history_changes();
        assert_eq!(*changes.borrow(), 0);

        let id = service
            .capture_with_source(
                crate::ClipPayload::Text("captured item".into()),
                Some("Terminal".into()),
            )
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), changes.changed())
            .await
            .expect("capture commit should notify subscribers")
            .unwrap();
        let revision = *changes.borrow_and_update();
        assert_eq!(revision, 1);

        // Hold the writer thread open and verify status, collections, and history reads still finish.
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocked = service
            .submit_operation(move |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                Ok(())
            })
            .unwrap();
        entered_rx.await.unwrap();

        let (policy, status_rev) =
            tokio::time::timeout(Duration::from_secs(1), service.clipboard_status_snapshot())
                .await
                .expect("clipboard status read should not wait behind writer")
                .unwrap();
        assert!(policy.enabled);
        assert_eq!(status_rev, "1");

        let collections = tokio::time::timeout(Duration::from_secs(1), service.collections())
            .await
            .expect("collections read should not wait behind writer")
            .unwrap();
        assert_eq!(collections.revision, "1");

        let page = tokio::time::timeout(
            Duration::from_secs(1),
            service.history(crate::HistoryQuery {
                query: String::new(),
                regex: false,
                kind: None,
                pinned_only: false,
                collection_id: None,
                offset: 0,
                expected_revision: None,
            }),
        )
        .await
        .expect("history read should not wait behind writer")
        .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, id);

        // Holding history_reader must not stall clipboard_status_snapshot on the fast reader.
        let _history_guard = service.history_reader.lock().await;
        let (_, fast_rev) =
            tokio::time::timeout(Duration::from_secs(1), service.clipboard_status_snapshot())
                .await
                .expect("status read should not wait behind history search reader")
                .unwrap();
        assert_eq!(fast_rev, "1");
        drop(_history_guard);

        let _ = release_tx.send(());
        blocked.await.unwrap().unwrap();
        service.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn filter_history_reads_concurrently_and_trash_previewed_notifies_on_commit() {
        use std::time::Duration;

        let directory = tempfile::tempdir().unwrap();
        let service = CoreService::open(directory.path().join("filter_trash.sqlite3"))
            .await
            .unwrap();
        let mut changes = service.subscribe_history_changes();

        let first = service
            .capture_with_source(
                crate::ClipPayload::Text("deploy log #1".into()),
                Some("Terminal".into()),
            )
            .await
            .unwrap()
            .unwrap();
        let second = service
            .capture_with_source(
                crate::ClipPayload::Text("deploy log #2".into()),
                Some("Terminal".into()),
            )
            .await
            .unwrap()
            .unwrap();
        let _other = service
            .capture_with_source(
                crate::ClipPayload::Text("keep me".into()),
                Some("Browser".into()),
            )
            .await
            .unwrap()
            .unwrap();

        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let blocked = service
            .submit_operation(move |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.recv();
                Ok(())
            })
            .unwrap();
        entered_rx.await.unwrap();

        let filtered = tokio::time::timeout(
            Duration::from_secs(1),
            service.filter_history(
                crate::HistoryFilter {
                    query: "deploy".into(),
                    source: Some("term".into()),
                    pinned: Some(false),
                    ..crate::HistoryFilter::default()
                },
                1,
            ),
        )
        .await
        .expect("filter_history should run on history_read_only without waiting behind writer")
        .unwrap();
        assert_eq!(filtered.total, 2);
        assert_eq!(filtered.items.len(), 1);
        assert_eq!(filtered.items[0].id, second);

        let _ = release_tx.send(());
        blocked.await.unwrap().unwrap();

        let _ = changes.borrow_and_update();
        let preview = service
            .filter_history(
                crate::HistoryFilter {
                    source: Some("terminal".into()),
                    ..crate::HistoryFilter::default()
                },
                10,
            )
            .await
            .unwrap();
        assert_eq!(preview.total, 2);

        let clips: Vec<_> = preview
            .items
            .iter()
            .map(|item| crate::ClipVersion {
                id: item.id.clone(),
                expected_revision: item.revision.clone(),
            })
            .collect();
        let trashed = service
            .trash_previewed(preview.revision, clips)
            .await
            .unwrap();
        assert_eq!(trashed, 2);
        tokio::time::timeout(Duration::from_secs(1), changes.changed())
            .await
            .expect("trash_previewed commit should notify subscribers")
            .unwrap();

        let remaining = service
            .filter_history(crate::HistoryFilter::default(), 10)
            .await
            .unwrap();
        assert_eq!(remaining.total, 1);
        assert!(!remaining
            .items
            .iter()
            .any(|item| item.id == first || item.id == second));

        service.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn exclusions_apply_before_totals_and_paging_without_mutating_history() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("exclude.db"))
            .await
            .unwrap();
        let mut ids = Vec::new();
        for i in 0..5 {
            ids.push(core.create_text(format!("match {i}")).await.unwrap());
        }
        let excluded = Arc::new(std::collections::HashSet::from([
            ids[1].clone(),
            ids[3].clone(),
        ]));
        let query = |offset, expected_revision| crate::HistoryQuery {
            query: "match".into(),
            regex: false,
            kind: None,
            pinned_only: false,
            collection_id: None,
            offset,
            expected_revision,
        };
        let all = core.history(query(0, None)).await.unwrap();
        let page = core
            .search_history_excluding(
                query(1, Some(all.revision.clone())),
                false,
                Some(2),
                Some(excluded.clone()),
                None::<fn(crate::HistoryPage)>,
                || true,
            )
            .await
            .unwrap();
        assert_eq!(page.total, 3);
        assert_eq!(page.items.len(), 2);
        assert!(page.items.iter().all(|i| !excluded.contains(&i.id)));
        let ai = core
            .filter_history(
                crate::HistoryFilter {
                    excluded: Some(excluded),
                    ..Default::default()
                },
                10,
            )
            .await
            .unwrap();
        assert_eq!(ai.total, 3);
        assert_eq!(page.items[0].id, ai.items[1].id);
        assert_eq!(page.items[1].id, ai.items[2].id);
        let again = core.history(query(0, None)).await.unwrap();
        assert_eq!(again.total, 5);
        assert_eq!(again.revision, all.revision);
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn filtered_windows_check_revision_and_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("filtered.sqlite3"))
            .await
            .unwrap();
        for text in ["match 1", "other", "match 2", "match 3"] {
            core.create_text(text.into()).await.unwrap();
        }
        let filter = crate::HistoryFilter {
            query: "match".into(),
            ..Default::default()
        };
        let first = core.filter_history(filter.clone(), 1).await.unwrap();
        assert_eq!(first.total, 3);
        let page = |revision, current| {
            core.filter_history_window(filter.clone(), 1, revision, Some(2), move || current)
        };
        let rest = page(Some(first.revision.clone()), true).await.unwrap();
        assert_eq!(rest.items.len(), 2);
        assert_eq!(rest.items[0].preview, "match 2");
        assert_eq!(rest.items[1].preview, "match 1");
        assert_eq!(
            page(None, true).await.unwrap_err().code,
            ErrorCode::InvalidInput
        );
        assert_eq!(
            page(Some(first.revision.clone()), false)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        core.create_text("match 4".into()).await.unwrap();
        assert_eq!(
            page(Some(first.revision), true).await.unwrap_err().code,
            ErrorCode::Conflict
        );
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn line_counts_use_complete_versioned_text() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("lines.sqlite3"))
            .await
            .unwrap();
        let contents = "x".repeat(1000) + "\r\n\nlast";
        let id = core.create_text(contents).await.unwrap();
        let item = core
            .filter_history(Default::default(), 1)
            .await
            .unwrap()
            .items
            .remove(0);
        let clip = crate::ClipVersion {
            id: id.clone(),
            expected_revision: item.revision,
        };
        assert_eq!(
            core.text_line_counts(vec![clip.clone()]).await.unwrap()[&id],
            3
        );
        core.edit_clip(crate::EditClip {
            clip: clip.clone(),
            content: crate::EditableContent::Text("changed".into()),
        })
        .await
        .unwrap();
        assert!(core
            .text_line_counts(vec![clip.clone()])
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            core.text_line_counts(vec![clip; 33])
                .await
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
        core.shutdown().await.unwrap();
    }
}
