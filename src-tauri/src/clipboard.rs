//! All clipboard reads/writes live on a bounded actor, independently of the WebView.
use base64::{engine::general_purpose::STANDARD, Engine};
use clipboard_rs::{common::RustImage, RustImageData};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, SyncSender},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use uclip_core::{
    AppError, CapturePolicy, ClipDetail, ClipPayload, ClipboardStatus, CopyResult, CoreService,
    ErrorCode, UpdateCapturePolicy,
};

use tokio::sync::oneshot;
pub use uclip_runtime::clipboard::normalize_files;
#[cfg(target_os = "linux")]
use uclip_runtime::clipboard::sensitive;
use uclip_runtime::clipboard::{write, Captured, Context as ClipboardContext, MARKER};
type Reply<T> = oneshot::Sender<Result<T, AppError>>;
enum Request {
    Policy(UpdateCapturePolicy, Reply<CapturePolicy>),
    Copy(
        CopyRequest,
        Option<crate::sync::StagedFiles>,
        Reply<CopyResult>,
    ),
    Stop(Reply<()>),
}
enum CopyRequest {
    History {
        ids: Vec<String>,
        history_revision: Option<String>,
        paste: bool,
        fallback: bool,
        wait_for_modifiers: bool,
    },
    Quick {
        id: String,
        revision: String,
        target: Option<crate::paste::InvocationTarget>,
        active: Arc<AtomicBool>,
    },
}

#[derive(Default)]
struct State {
    available: bool,
    error: Option<AppError>,
}

impl State {
    fn set_availability(&mut self, available: bool, error: Option<AppError>) {
        self.available = available;
        self.error = error;
    }

    fn clear_capture_error(&mut self) {
        if self.available {
            self.error = None;
        }
    }

    fn capture_finished(&mut self, saved: bool) {
        if saved
            || self
                .error
                .as_ref()
                .is_some_and(|error| matches!(error.code, ErrorCode::Clipboard | ErrorCode::Busy))
        {
            self.error = None;
        }
    }

    fn report_capture(&mut self, result: Result<bool, AppError>) {
        match result {
            Ok(saved) => self.capture_finished(saved),
            Err(error) => self.error = Some(error),
        }
    }
}

#[derive(Default)]
struct ObservedGeneration {
    seen: Option<u64>,
}

impl ObservedGeneration {
    fn sync(&mut self, generation: Result<u64, AppError>) -> Result<u64, AppError> {
        self.seen = generation.as_ref().copied().ok();
        generation
    }

    fn record(&mut self, observed: u64) {
        self.seen = Some(observed);
    }

    fn should_capture(&mut self, observed: u64) -> bool {
        let Some(seen) = self.seen else {
            self.seen = Some(observed);
            return false;
        };
        observed != seen
    }
}

const CAPTURE_RETRY: Duration = Duration::from_millis(500);
const MAX_PENDING_CAPTURES: usize = 32;
const MAX_PENDING_CAPTURE_BYTES: usize = 64 * 1024 * 1024;
type CaptureResult = Result<Option<String>, AppError>;

#[derive(Default)]
struct CaptureQueue {
    pending: VecDeque<(Captured, usize)>,
    bytes: usize,
    in_flight: Option<oneshot::Receiver<CaptureResult>>,
    retry_at: Option<Instant>,
}

fn capture_rejected(error: &AppError) -> bool {
    matches!(
        error.code,
        ErrorCode::LimitExceeded | ErrorCode::InvalidInput | ErrorCode::InvalidPattern
    )
}

impl CaptureQueue {
    fn push(&mut self, snapshot: Captured) -> Result<(), AppError> {
        let bytes = match &snapshot.payload {
            ClipPayload::Text(text) => text.len(),
            ClipPayload::Image { rgba, .. } => rgba.len(),
            ClipPayload::Files(paths) => paths.iter().map(String::len).sum(),
        };
        if self.pending.len() >= MAX_PENDING_CAPTURES
            || self.bytes + bytes > MAX_PENDING_CAPTURE_BYTES
        {
            return Err(AppError::new(ErrorCode::Busy));
        }
        self.bytes += bytes;
        self.pending.push_back((snapshot, bytes));
        Ok(())
    }

    fn advance(&mut self, core: &CoreService) -> Option<CaptureResult> {
        let snapshot = &self.pending.front()?.0;
        let outcome = if let Some(reply) = &mut self.in_flight {
            match reply.try_recv() {
                Ok(outcome) => outcome,
                Err(oneshot::error::TryRecvError::Empty) => return None,
                Err(oneshot::error::TryRecvError::Closed) => {
                    Err(AppError::new(ErrorCode::Unavailable))
                }
            }
        } else {
            if self.retry_at.is_some_and(|retry| Instant::now() < retry) {
                return None;
            }
            match core.submit_capture(snapshot.payload.clone(), snapshot.source_app.clone()) {
                Ok(reply) => {
                    self.in_flight = Some(reply);
                    return None;
                }
                Err(error) => Err(error),
            }
        };
        self.in_flight = None;
        if outcome
            .as_ref()
            .err()
            .is_some_and(|error| !capture_rejected(error))
        {
            self.retry_at = Some(Instant::now() + CAPTURE_RETRY);
        } else if let Some((_, bytes)) = self.pending.pop_front() {
            self.bytes -= bytes;
            self.retry_at = None;
        }
        Some(outcome)
    }

    fn flush(self, core: &CoreService) -> Result<(), AppError> {
        let mut pending = self.pending.into_iter();
        if let Some(reply) = self.in_flight {
            let outcome = block(reply).map_err(|_| AppError::new(ErrorCode::Unavailable))?;
            if outcome.is_ok() || outcome.as_ref().err().is_some_and(capture_rejected) {
                pending.next();
            }
        }
        for (snapshot, _) in pending {
            if let Err(error) =
                block(core.capture_with_source(snapshot.payload, snapshot.source_app))
            {
                if !capture_rejected(&error) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub struct ClipboardService {
    sender: SyncSender<Request>,
    state: Arc<Mutex<State>>,
    core: CoreService,
    paste: Arc<crate::paste::PasteService>,
    sync: Option<crate::sync::SyncService>,
}
fn error() -> AppError {
    AppError::new(ErrorCode::Clipboard)
}
fn block<T>(future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(future)
}

impl ClipboardService {
    pub(crate) fn start(
        core: CoreService,
        app: Option<tauri::AppHandle>,
        sync: Option<crate::sync::SyncService>,
    ) -> Result<Self, AppError> {
        #[cfg(target_os = "linux")]
        if std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s == "wayland")
            || std::env::var_os("WAYLAND_DISPLAY").is_some()
        {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        let (sender, receiver) = mpsc::sync_channel(32);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let state = Arc::new(Mutex::new(State::default()));
        let paste = Arc::new(crate::paste::PasteService::start(app));
        let service = Self {
            sender,
            state: state.clone(),
            core: core.clone(),
            paste: paste.clone(),
            sync: sync.clone(),
        };
        std::thread::Builder::new()
            .name("uclip-clipboard".into())
            .spawn(move || {
                let context = match ClipboardContext::new() {
                    Ok(c) => c,
                    Err(_) => {
                        let _ = ready_tx.send(Err(error()));
                        return;
                    }
                };
                let mut watch = match crate::clipboard_watch::Watch::start() {
                    Ok(w) => w,
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let marker = uuid::Uuid::new_v4().to_string().into_bytes();
                let mut enabled = block(core.capture_policy()).is_ok_and(|p| p.enabled);
                let mut tracker = ObservedGeneration::default();
                let generation = tracker.sync(watch.generation());
                let mut read_retry = None;
                let mut captures = CaptureQueue::default();
                if let Ok(mut s) = state.lock() {
                    s.set_availability(generation.is_ok(), generation.err());
                }
                let _ = ready_tx.send(Ok(()));
                loop {
                    #[cfg(target_os = "windows")]
                    context.pump();
                    match receiver.recv_timeout(Duration::from_millis(20)) {
                        Ok(Request::Policy(input, reply)) => {
                            let response = block(core.update_capture_policy(input));
                            if let Ok(policy) = &response {
                                let was_enabled = enabled;
                                enabled = policy.enabled;
                                read_retry = None;
                                if !was_enabled || !enabled {
                                    let generation = tracker.sync(watch.generation());
                                    captures = CaptureQueue::default();
                                    if let Ok(mut s) = state.lock() {
                                        s.set_availability(generation.is_ok(), generation.err());
                                    }
                                } else if let Ok(mut s) = state.lock() {
                                    s.clear_capture_error();
                                }
                            }
                            let _ = reply.send(response);
                        }
                        Ok(Request::Copy(request, mut staged, reply)) => {
                            let replacements = staged
                                .as_ref()
                                .map(crate::sync::StagedFiles::replacements)
                                .unwrap_or_default();
                            let response = (|| {
                                let (ids, payload, prepared, active) = match request {
                                    CopyRequest::History {
                                        ids,
                                        history_revision,
                                        paste: auto_paste,
                                        fallback,
                                        wait_for_modifiers,
                                    } => {
                                        let payload = block(core.clipboard_payload(
                                            ids.clone(),
                                            history_revision,
                                            None,
                                            replacements,
                                        ))?;
                                        let prepare = || {
                                            if wait_for_modifiers {
                                                paste.prepare_history_shortcut()
                                            } else {
                                                paste.prepare()
                                            }
                                        };
                                        let prepared =
                                            match auto_paste.then(prepare).transpose() {
                                                Err(error)
                                                    if fallback
                                                        && matches!(
                                                            error.code,
                                                            ErrorCode::TargetLost
                                                                | ErrorCode::Restricted
                                                        ) =>
                                                {
                                                    None
                                                }
                                                result => result?,
                                            };
                                        (ids, payload, prepared, None)
                                    }
                                    CopyRequest::Quick {
                                        id,
                                        revision,
                                        target,
                                        active,
                                    } => {
                                        let payload = block(core.clipboard_payload(
                                            vec![id.clone()],
                                            None,
                                            Some(revision),
                                            replacements,
                                        ))?;
                                        let prepared = target
                                            .map(|target| paste.prepare_invocation(target, &active))
                                            .transpose()?;
                                        (vec![id], payload, prepared, Some(active))
                                    }
                                };
                                let valid = || {
                                    active
                                        .as_ref()
                                        .is_none_or(|active| active.load(Ordering::Acquire))
                                };
                                if !valid() {
                                    return Err(AppError::new(ErrorCode::TargetLost));
                                }
                                #[cfg(any(target_os = "windows", target_os = "linux"))]
                                let is_text = matches!(&payload, ClipPayload::Text(_));
                                #[cfg(target_os = "windows")]
                                let publication = write(&context, payload, MARKER, &marker)?;
                                #[cfg(not(target_os = "windows"))]
                                write(&context, payload, MARKER, &marker)?;
                                if let Some(staged) = &mut staged {
                                    staged.preserve();
                                }
                                #[cfg(target_os = "linux")]
                                let selection_owner = if active.is_some() && prepared.is_some() {
                                    quick_selection_owner(&marker).map(Some)
                                } else {
                                    Ok(None)
                                };
                                let usage =
                                    ids.into_iter().try_for_each(|id| block(core.mark_used(id)));
                                let mut result = CopyResult {
                                    copied: true,
                                    usage_saved: usage.is_ok(),
                                    paste_requested: false,
                                    warning: usage.err(),
                                };
                                if let Some(prepared) = prepared {
                                    let dispatched = (|| {
                                        if !valid() {
                                            return Err(AppError::new(ErrorCode::TargetLost));
                                        }
                                        paste.paste(
                                            prepared,
                                            #[cfg(target_os = "windows")]
                                            publication,
                                            #[cfg(target_os = "linux")]
                                            selection_owner?,
                                            #[cfg(any(target_os = "windows", target_os = "linux"))]
                                            is_text,
                                        )
                                    })();
                                    match dispatched {
                                        Ok(()) => result.paste_requested = true,
                                        Err(e) => result.warning = Some(e),
                                    }
                                }
                                Ok(result)
                            })();
                            let _ = reply.send(response);
                        }
                        Ok(Request::Stop(reply)) => {
                            let stopped = watch.stop();
                            paste.stop();
                            let flushed = captures.flush(&core);
                            let _ = reply.send(stopped.and(flushed));
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            let _ = watch.stop();
                            paste.stop();
                            let _ = captures.flush(&core);
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if let Some(outcome) = captures.advance(&core) {
                        if let Ok(mut s) = state.lock() {
                            s.report_capture(outcome.map(|id| id.is_some()));
                        }
                    }
                    let observed = match watch.generation() {
                        Ok(g) => {
                            if let Ok(mut s) = state.lock() {
                                if !s.available {
                                    s.error = None;
                                }
                                s.available = true;
                            }
                            g
                        }
                        Err(e) => {
                            if let Ok(mut s) = state.lock() {
                                s.available = false;
                                s.error = Some(e);
                            }
                            continue;
                        }
                    };
                    if !enabled {
                        tracker.record(observed);
                        continue;
                    }
                    if !tracker.should_capture(observed)
                        || read_retry
                            .is_some_and(|(generation, at)| generation == observed && Instant::now() < at)
                    {
                        continue;
                    }
                    let captured = stable_read(&context, &marker, &mut watch, observed)
                        .and_then(|snapshot| {
                            let Some(snapshot) = snapshot else { return Ok(false) };
                            if matches!(&snapshot.payload, ClipPayload::Text(text)
                                if crate::sync::is_pairing_code(text)
                                    || sync.as_ref().is_some_and(|service| service.is_local_pairing_pin(text))) {
                                return Ok(false);
                            }
                            captures.push(snapshot)?;
                            Ok(true)
                        });
                    match captured {
                        Ok(queued) => {
                            tracker.record(observed);
                            read_retry = None;
                            // An empty clipboard confirms access has recovered. Keep content
                            // rejections visible if the clipboard changes without a new save.
                            if !queued {
                                if let Ok(mut s) = state.lock() {
                                    s.capture_finished(false);
                                }
                            }
                        }
                        Err(e) => {
                            if capture_rejected(&e) {
                                tracker.record(observed);
                            } else {
                                read_retry = Some((observed, Instant::now() + CAPTURE_RETRY));
                            }
                            if let Ok(mut s) = state.lock() {
                                s.report_capture(Err(e));
                            }
                        }
                    }
                }
            })
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?;
        ready_rx.recv().map_err(|_| error())??;
        Ok(service)
    }
    fn submit(&self, request: Request) -> Result<(), AppError> {
        self.sender.try_send(request).map_err(|e| {
            AppError::new(match e {
                mpsc::TrySendError::Full(_) => ErrorCode::Busy,
                mpsc::TrySendError::Disconnected(_) => ErrorCode::Unavailable,
            })
        })
    }
    pub async fn status(&self) -> Result<ClipboardStatus, AppError> {
        let policy = self.core.capture_policy().await?;
        let history_revision = self.core.history_revision().await?;
        let s = self.state.lock().map_err(|_| error())?;
        Ok(ClipboardStatus {
            policy,
            history_revision,
            available: s.available,
            error: s.error.clone(),
            paste_available: self.paste.available(),
            paste_target: self.paste.has_target(),
            shortcut_available: self.paste.shortcut_available(),
        })
    }
    pub async fn update_policy(
        &self,
        request: UpdateCapturePolicy,
    ) -> Result<CapturePolicy, AppError> {
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Policy(request, tx))?;
        rx.await.map_err(|_| error())?
    }
    pub fn capture_target(&self) {
        self.paste.capture_target();
    }
    async fn stage_files(
        &self,
        ids: Vec<String>,
    ) -> Result<Option<crate::sync::StagedFiles>, AppError> {
        let tickets = self.core.remote_file_tickets(ids).await?;
        if tickets.is_empty() {
            return Ok(None);
        }
        let sync = self
            .sync
            .clone()
            .ok_or_else(|| AppError::new(ErrorCode::FilePeerOffline))?;
        tauri::async_runtime::spawn_blocking(move || sync.take_files(tickets))
            .await
            .map_err(|_| AppError::new(ErrorCode::Unavailable))?
            .map(Some)
    }

    pub async fn copy(
        &self,
        ids: Vec<String>,
        paste: bool,
        fallback_to_copy: bool,
        history_revision: Option<String>,
        wait_for_modifiers: bool,
    ) -> Result<CopyResult, AppError> {
        let staged = self.stage_files(ids.clone()).await?;
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Copy(
            CopyRequest::History {
                ids,
                history_revision,
                paste,
                fallback: fallback_to_copy,
                wait_for_modifiers,
            },
            staged,
            tx,
        ))?;
        rx.await.map_err(|_| error())?
    }
    pub fn invocation_target(&self) -> Option<crate::paste::InvocationTarget> {
        self.paste.invocation_target()
    }

    pub async fn quick_paste(
        &self,
        id: String,
        revision: String,
        target: Option<crate::paste::InvocationTarget>,
        active: Arc<AtomicBool>,
    ) -> Result<CopyResult, AppError> {
        let staged = self.stage_files(vec![id.clone()]).await?;
        if !active.load(Ordering::Acquire) {
            return Err(AppError::new(ErrorCode::TargetLost));
        }
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Copy(
            CopyRequest::Quick {
                id,
                revision,
                target,
                active,
            },
            staged,
            tx,
        ))?;
        rx.await.map_err(|_| error())?
    }

    pub async fn stop(&self) -> Result<(), AppError> {
        let (tx, rx) = oneshot::channel();
        let sender = self.sender.clone();
        tauri::async_runtime::spawn_blocking(move || sender.send(Request::Stop(tx)))
            .await
            .map_err(|_| error())?
            .map_err(|_| error())?;
        rx.await.map_err(|_| error())?
    }
}

#[cfg(not(target_os = "linux"))]
fn stable_read(
    context: &ClipboardContext,
    marker: &[u8],
    watch: &mut crate::clipboard_watch::Watch,
    expected_generation: u64,
) -> Result<Option<Captured>, AppError> {
    let before = watch.generation()?;
    if before != expected_generation {
        return Err(AppError::new(ErrorCode::Busy));
    }
    #[cfg(target_os = "windows")]
    let captured = context.read(marker)?;
    #[cfg(target_os = "macos")]
    let captured = {
        let source = context.source_application();
        let payload = context.read(marker)?;
        let source_app = payload.as_ref().and_then(|_| source.finish());
        payload.map(|payload| Captured {
            payload,
            source_app,
        })
    };
    if before != watch.generation()? {
        return Err(AppError::new(ErrorCode::Busy));
    }
    if let Some(snapshot) = &captured {
        snapshot.payload.validate()?;
    }
    Ok(captured)
}

#[cfg(target_os = "linux")]
fn quick_selection_owner(marker: &[u8]) -> Result<u32, AppError> {
    let reader = uclip_runtime::clipboard_x11::Reader::new()?;
    let owner = reader.owner()?;
    if owner == 0 || reader.buffer(MARKER, 64)? != marker || reader.owner()? != owner {
        return Err(AppError::new(ErrorCode::TargetLost));
    }
    Ok(owner)
}

pub fn detail(id: String, payload: ClipPayload, thumbnail: bool) -> Result<ClipDetail, AppError> {
    let (text, image_data_url) = match payload {
        ClipPayload::Text(text) => (text, None),
        ClipPayload::Files(files) => (files.join("\n"), None),
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => {
            let image = RustImageData::from_dynamic_image(image::DynamicImage::ImageRgba8(
                image::RgbaImage::from_raw(width, height, rgba).ok_or_else(error)?,
            ));
            let scaled = image
                .thumbnail(
                    width.min(if thumbnail { 160 } else { 1280 }),
                    height.min(if thumbnail { 160 } else { 1280 }),
                )
                .map_err(|_| error())?;
            (
                format!("{width} × {height}"),
                Some(format!(
                    "data:image/png;base64,{}",
                    STANDARD.encode(scaled.to_png().map_err(|_| error())?.get_bytes())
                )),
            )
        }
    };
    Ok(ClipDetail {
        id,
        text,
        image_data_url,
    })
}

#[cfg(target_os = "linux")]
fn stable_read(
    _context: &ClipboardContext,
    marker: &[u8],
    watch: &mut crate::clipboard_watch::Watch,
    expected_generation: u64,
) -> Result<Option<Captured>, AppError> {
    let before = watch.generation()?;
    if before != expected_generation {
        return Err(AppError::new(ErrorCode::Busy));
    }
    let reader = uclip_runtime::clipboard_x11::Reader::new()?;
    let owner = reader.owner()?;
    let formats = reader.formats()?;
    if sensitive(&formats, |f| reader.buffer(f, 16)) {
        return Ok(None);
    }
    if formats.iter().any(|f| f == MARKER) && reader.buffer(MARKER, 64).is_ok_and(|v| v == marker) {
        return Ok(None);
    }
    let payload = reader.payload(&formats)?;
    let source_app = payload.as_ref().and_then(|_| reader.source_app(owner));
    if before != watch.generation()? || owner != reader.owner()? {
        return Err(AppError::new(ErrorCode::Busy));
    }
    if let Some(payload) = &payload {
        payload.validate()?;
    }
    Ok(payload.map(|payload| Captured {
        payload,
        source_app,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_clipboard_clears_transient_errors_and_keeps_content_rejections() {
        let mut state = State {
            available: true,
            error: Some(error()),
        };
        state.capture_finished(false);
        assert!(state.error.is_none());

        state.error = Some(AppError::new(ErrorCode::Busy));
        state.capture_finished(false);
        assert!(state.error.is_none());

        state.error = Some(AppError::new(ErrorCode::LimitExceeded));
        state.capture_finished(false);
        assert_eq!(state.error.as_ref().unwrap().code, ErrorCode::LimitExceeded);

        state.capture_finished(true);
        assert!(state.error.is_none());
    }

    #[test]
    fn availability_updates_and_clear_capture_error_preserve_unavailability() {
        let mut state = State::default();
        state.set_availability(false, Some(error()));
        assert!(!state.available);
        assert_eq!(state.error.as_ref().unwrap().code, ErrorCode::Clipboard);

        state.clear_capture_error();
        assert!(!state.available);
        assert_eq!(state.error.as_ref().unwrap().code, ErrorCode::Clipboard);

        state.set_availability(true, None);
        assert!(state.available);
        assert!(state.error.is_none());

        state.error = Some(AppError::new(ErrorCode::LimitExceeded));
        state.clear_capture_error();
        assert!(state.available);
        assert!(state.error.is_none());
    }

    #[test]
    fn observed_generation_baselines_after_startup_or_resume_failure() {
        let mut tracker = ObservedGeneration::default();
        assert!(tracker.sync(Err(error())).is_err());

        // First observed generation after failure sets baseline instead of capturing pre-existing data.
        assert!(!tracker.should_capture(42));
        assert!(!tracker.should_capture(42));
        assert!(tracker.should_capture(43));
        // Unrecorded capture attempt does not advance seen.
        assert!(tracker.should_capture(43));
        tracker.record(43);
        assert!(!tracker.should_capture(43));

        // Failed resume clears stale pre-pause seen and re-baselines on recovery.
        assert!(tracker.sync(Err(error())).is_err());
        assert!(!tracker.should_capture(99));
        assert!(tracker.should_capture(100));
        tracker.record(100);

        // Successful sync establishes baseline directly without skipping the next change.
        assert_eq!(tracker.sync(Ok(10)).unwrap(), 10);
        assert!(!tracker.should_capture(10));
        assert!(tracker.should_capture(11));
    }

    #[test]
    fn local_uris_decode_once_and_remote_or_ambiguous_uris_are_refused() {
        let dir = std::env::temp_dir();
        let path = dir.join("clipboard 你好#%.txt");
        let uri = url::Url::from_file_path(&path).unwrap().to_string();
        assert_eq!(
            normalize_files(vec![uri]).unwrap(),
            vec![path.to_str().unwrap().to_string()]
        );
        for uri in [
            "file://remote.invalid/share/file",
            "https://example.invalid/file",
            "file:///tmp/file?query",
            "file:///tmp/file#fragment",
        ] {
            assert!(normalize_files(vec![uri.into()]).is_err());
        }
    }
    #[test]
    fn preview_is_a_real_png_and_preserves_transparency() {
        let rgba = vec![12, 34, 56, 0, 100, 120, 140, 255];
        let result = detail(
            "id".into(),
            ClipPayload::Image {
                width: 2,
                height: 1,
                rgba: rgba.clone(),
            },
            true,
        )
        .unwrap();
        let bytes = STANDARD
            .decode(
                result
                    .image_data_url
                    .unwrap()
                    .strip_prefix("data:image/png;base64,")
                    .unwrap(),
            )
            .unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (2, 1));
        assert_eq!(image.into_raw(), rgba);
    }
}
