//! All clipboard reads/writes live on a bounded actor, independently of the WebView.
use crate::paste::{Editor, InvocationTarget, PreparedPaste, QuickTarget};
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

#[cfg(target_os = "linux")]
use crate::clipboard_foreground::write_rich as write;
use tokio::sync::oneshot;
pub use uclip_runtime::clipboard::normalize_files;
#[cfg(target_os = "linux")]
use uclip_runtime::clipboard::sensitive;
#[cfg(not(target_os = "linux"))]
use uclip_runtime::clipboard::write_rich as write;
use uclip_runtime::clipboard::{Captured, Context as ClipboardContext, MARKER};
type Reply<T> = oneshot::Sender<Result<T, AppError>>;
enum Request {
    Queue {
        clip: uclip_core::ClipVersion,
        staged: Option<crate::sync::StagedFiles>,
        previous: Option<u64>,
        active: Arc<AtomicBool>,
        reply: Reply<Option<u64>>,
    },
    Generation(Reply<u64>),
    Policy(UpdateCapturePolicy, Reply<CapturePolicy>),
    Copy(
        CopyRequest,
        Option<crate::sync::StagedFiles>,
        Reply<CopyResult>,
    ),
    #[cfg(target_os = "linux")]
    Import(Reply<bool>),
    Stop(Reply<()>),
}
enum CopyRequest {
    Generated(ClipPayload),
    PasteOutput(ClipPayload),
    PluginFile(crate::plugins::PluginTempFile),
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
        target: Option<QuickTarget>,
        active: Arc<AtomicBool>,
    },
}

// Single paste can transfer focus. Continuous paste never dispatches keys,
// even when the selected format cannot be inserted into an editor.
enum Delivery {
    Once(PreparedPaste),
    Continuous(Editor, Option<String>),
}

// Run before publishing anything. A failed file paste must not replace the
// clipboard with a path that the receiving desktop cannot use.
fn check_paste_support(
    _context: &ClipboardContext,
    _payload: &ClipPayload,
) -> Result<(), AppError> {
    #[cfg(target_os = "linux")]
    if matches!(_context, ClipboardContext::Foreground(_))
        || (matches!(_context, ClipboardContext::Wayland(_))
            && !matches!(_payload, ClipPayload::Text(_)))
    {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    Ok(())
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
const CAPTURE_POLL_IDLE: Duration = Duration::from_millis(20);
const CAPTURE_POLL_ACTIVE: Duration = Duration::from_millis(2);
const READ_RETRY_BACKOFF: [Duration; 5] = [
    Duration::from_millis(25),
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(250),
    CAPTURE_RETRY,
];
const MAX_PENDING_CAPTURES: usize = 32;
const MAX_PENDING_CAPTURE_BYTES: usize = 64 * 1024 * 1024;
type CaptureResult = Result<Option<String>, AppError>;

#[derive(Default)]
struct ReadRetry {
    state: Option<(u64, Instant, usize)>,
}

impl ReadRetry {
    fn clear(&mut self) {
        self.state = None;
    }

    fn is_waiting(&self, generation: u64, now: Instant) -> bool {
        self.state
            .is_some_and(|(expected, at, _)| expected == generation && now < at)
    }

    fn schedule(&mut self, generation: u64, now: Instant) -> (Duration, usize) {
        let attempt = match self.state {
            Some((expected, _, previous)) if expected == generation => {
                (previous + 1).min(READ_RETRY_BACKOFF.len() - 1)
            }
            _ => 0,
        };
        let delay = READ_RETRY_BACKOFF[attempt];
        self.state = Some((generation, now + delay, attempt));
        (delay, attempt)
    }

    fn remaining(&self, now: Instant) -> Option<Duration> {
        let (_, at, _) = self.state?;
        Some(at.saturating_duration_since(now))
    }
}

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
    fn has_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    fn push(&mut self, snapshot: Captured) -> Result<(), AppError> {
        let bytes = match &snapshot.payload {
            ClipPayload::Text(text) => text.len(),
            ClipPayload::Image { rgba, .. } => rgba.len(),
            ClipPayload::Files(paths) => paths.iter().map(String::len).sum(),
        };
        let bytes = bytes
            + snapshot.formats.html.as_ref().map_or(0, String::len)
            + snapshot.formats.rtf.as_ref().map_or(0, Vec::len);
        if self.pending.len() >= MAX_PENDING_CAPTURES
            || self.bytes + bytes > MAX_PENDING_CAPTURE_BYTES
        {
            return Err(AppError::new(ErrorCode::Busy));
        }
        self.bytes += bytes;
        self.pending.push_back((snapshot, bytes));
        Ok(())
    }

    fn advance(
        &mut self,
        core: &CoreService,
        app: &Option<tauri::AppHandle>,
    ) -> Option<CaptureResult> {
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
            match core.submit_formatted(
                snapshot.payload.clone(),
                snapshot.source_app.clone(),
                snapshot.formats.clone(),
            ) {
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
        } else if let Some((captured, bytes)) = self.pending.pop_front() {
            if matches!(&outcome, Ok(Some(_))) {
                crate::tools::captured(app, captured.payload)
            }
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
                block(core.capture_formats(snapshot.payload, snapshot.source_app, snapshot.formats))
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

fn pairing_code(payload: &ClipPayload, sync: Option<&crate::sync::SyncService>) -> bool {
    matches!(payload, ClipPayload::Text(text) if is_sync_credential(text, sync))
}

pub(crate) fn is_sync_credential(text: &str, sync: Option<&crate::sync::SyncService>) -> bool {
    let text = text.trim();
    crate::sync::is_pairing_code(text)
        || crate::mobile_sync::is_invitation(text)
        || sync.is_some_and(|service| service.is_local_pairing_pin(text))
}

impl ClipboardService {
    #[cfg(target_os = "linux")]
    pub async fn import_current(&self) -> Result<bool, AppError> {
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Import(tx))?;
        rx.await.map_err(|_| error())?
    }
    pub fn available(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.available)
    }

    pub(crate) fn start(
        core: CoreService,
        app: Option<tauri::AppHandle>,
        sync: Option<crate::sync::SyncService>,
    ) -> Result<Self, AppError> {
        let (sender, receiver) = mpsc::sync_channel(32);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let state = Arc::new(Mutex::new(State::default()));
        let paste = Arc::new(crate::paste::PasteService::start(app.clone()));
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
                    #[cfg(target_os = "linux")]
                    Err(e) if crate::desktop::wayland() && e.code == ErrorCode::Restricted => {
                        ClipboardContext::Foreground(crate::clipboard_foreground::write)
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                let mut watch = match crate::clipboard_watch::Watch::start(
                    #[cfg(target_os = "linux")]
                    &context,
                ) {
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
                let mut read_retry = ReadRetry::default();
                let mut captures = CaptureQueue::default();
                if let Ok(mut s) = state.lock() {
                    s.set_availability(generation.is_ok(), generation.err());
                }
                let _ = ready_tx.send(Ok(()));
                let notify_main = |app: &Option<tauri::AppHandle>| {
                    if let Some(app) = app {
                        let _ = tauri::Emitter::emit_to(app, "main", "history-changed", ());
                    }
                };
                loop {
                    #[cfg(target_os = "windows")]
                    context.pump();
                    let wait = if captures.has_in_flight() {
                        CAPTURE_POLL_ACTIVE
                    } else if let Some(remaining) = read_retry.remaining(Instant::now()) {
                        remaining.clamp(CAPTURE_POLL_ACTIVE, CAPTURE_POLL_IDLE)
                    } else {
                        CAPTURE_POLL_IDLE
                    };
                    match receiver.recv_timeout(wait) {
                        Ok(Request::Policy(input, reply)) => {
                            let response = block(core.update_capture_policy(input));
                            if let Ok(policy) = &response {
                                let was_enabled = enabled;
                                enabled = policy.enabled;
                                read_retry.clear();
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
                        Ok(Request::Generation(reply)) => {
                            let _ = reply.send(watch.generation());
                        }
                        Ok(Request::Queue {
                            clip,
                            mut staged,
                            previous,
                            active,
                            reply,
                        }) => {
                            // Preload without marking the row used or synthesizing a key.
                            // Check ownership again after potentially slow file staging.
                            let result = (|| {
                                let payload = block(
                                    core.clipboard_payload(
                                        vec![clip.id.clone()],
                                        None,
                                        Some(clip.expected_revision),
                                        staged
                                            .as_ref()
                                            .map(crate::sync::StagedFiles::replacements)
                                            .unwrap_or_default(),
                                    ),
                                )?;
                                let rich = match &payload {
                                    ClipPayload::Text(text) => {
                                        block(core.formats(clip.id, text.clone()))?
                                    }
                                    _ => Default::default(),
                                };
                                if !active.load(Ordering::Acquire)
                                    || previous.is_some_and(|expected| {
                                        watch.generation().ok() != Some(expected)
                                    })
                                {
                                    return Err(AppError::new(ErrorCode::Conflict));
                                }
                                write(&context, payload, MARKER, &marker, rich)?;
                                if let Some(files) = &mut staged {
                                    files.preserve();
                                }
                                #[cfg(target_os = "linux")]
                                match &context {
                                    ClipboardContext::Foreground(_)
                                    | ClipboardContext::Wayland(_) => return Ok(None),
                                    ClipboardContext::X11 { .. } => {
                                        quick_selection_owner(&marker)?;
                                    }
                                }
                                watch.generation().map(Some)
                            })();
                            let _ = reply.send(result);
                        }
                        Ok(Request::Copy(request, mut staged, reply)) => {
                            let replacements = staged
                                .as_ref()
                                .map(crate::sync::StagedFiles::replacements)
                                .unwrap_or_default();
                            let response = (|| {
                                let mut plugin_file = None;
                                let (ids, payload, delivery, active) = match request {
                                    CopyRequest::PasteOutput(payload) => {
                                        check_paste_support(&context, &payload)?;
                                        (
                                            Vec::new(),
                                            payload,
                                            Some(Delivery::Once(paste.prepare_history_shortcut()?)),
                                            None,
                                        )
                                    }
                                    CopyRequest::Generated(payload) => {
                                        (Vec::new(), payload, None, None)
                                    }
                                    CopyRequest::PluginFile(file) => {
                                        let path = file.path_string()?;
                                        plugin_file = Some(file);
                                        (Vec::new(), ClipPayload::Files(vec![path]), None, None)
                                    }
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
                                            check_paste_support(&context, &payload)?;
                                            if wait_for_modifiers {
                                                paste.prepare_history_shortcut()
                                            } else {
                                                paste.prepare()
                                            }
                                        };
                                        let prepared = match auto_paste.then(prepare).transpose() {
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
                                        (ids, payload, prepared.map(Delivery::Once), None)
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
                                        let prepared = match target {
                                            Some(QuickTarget::Once(target)) => {
                                                Some(Delivery::Once(
                                                    paste.prepare_invocation(target, &active)?,
                                                ))
                                            }
                                            Some(QuickTarget::Continuous(editor)) => {
                                                // Keep the original bytes. A slow editor must never
                                                // read a later item from the system clipboard.
                                                let text = match &payload {
                                                    ClipPayload::Text(text) => Some(text.clone()),
                                                    _ => None,
                                                };
                                                Some(Delivery::Continuous(editor, text))
                                            }
                                            None => None,
                                        };
                                        (vec![id], payload, prepared, Some(active))
                                    }
                                };
                                let rich = match (&payload, ids.as_slice()) {
                                    (ClipPayload::Text(text), [id]) => {
                                        block(core.formats(id.clone(), text.clone()))?
                                    }
                                    _ => Default::default(),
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
                                let publication = write(&context, payload, MARKER, &marker, rich)?;
                                #[cfg(not(target_os = "windows"))]
                                write(&context, payload, MARKER, &marker, rich)?;
                                if let Some(staged) = &mut staged {
                                    staged.preserve();
                                }
                                if let Some(file) = &mut plugin_file {
                                    file.preserve();
                                }
                                #[cfg(target_os = "linux")]
                                let selection_owner = if active.is_some()
                                    && matches!(delivery, Some(Delivery::Once(_)))
                                    && matches!(context, ClipboardContext::X11 { .. })
                                {
                                    quick_selection_owner(&marker).map(Some)
                                } else {
                                    Ok(None)
                                };
                                let usage = ids
                                    .iter()
                                    .try_for_each(|id| block(core.mark_used(id.clone())));
                                let mut result = CopyResult {
                                    copied: true,
                                    usage_saved: usage.is_ok(),
                                    paste_requested: false,
                                    warning: usage.err(),
                                };
                                if let Some(delivery) = delivery {
                                    let dispatched = (|| {
                                        if !valid() {
                                            return Err(AppError::new(ErrorCode::TargetLost));
                                        }
                                        let prepared = match delivery {
                                            Delivery::Once(prepared) => prepared,
                                            Delivery::Continuous(editor, text) => {
                                                use tauri::Manager;
                                                let text = text.ok_or_else(|| {
                                                    AppError::new(ErrorCode::Restricted)
                                                })?;
                                                let window = app
                                                    .as_ref()
                                                    .and_then(|a| {
                                                        a.get_webview_window("quick-paste")
                                                    })
                                                    .ok_or_else(|| {
                                                        AppError::new(ErrorCode::TargetLost)
                                                    })?;
                                                return paste.insert(
                                                    editor,
                                                    &text,
                                                    #[cfg(target_os = "linux")]
                                                    &context,
                                                    || {
                                                        #[cfg(target_os = "linux")]
                                                        let current = match &context {
                                                            ClipboardContext::Wayland(w) => {
                                                                w.owns_selection().unwrap_or(false)
                                                            }
                                                            ClipboardContext::X11 { .. } => {
                                                                quick_selection_owner(&marker)
                                                                    .is_ok()
                                                            }
                                                            ClipboardContext::Foreground(_) => {
                                                                false
                                                            }
                                                        };
                                                        #[cfg(target_os = "windows")]
                                                        let current = publication.is_current();
                                                        #[cfg(target_os = "macos")]
                                                        let current =
                                                            crate::paste::marker_current(&marker);
                                                        current
                                                            && window.is_focused().unwrap_or(false)
                                                            && valid()
                                                    },
                                                );
                                            }
                                        };
                                        paste.paste(
                                            prepared,
                                            #[cfg(target_os = "macos")]
                                            &marker,
                                            #[cfg(target_os = "windows")]
                                            publication,
                                            #[cfg(target_os = "linux")]
                                            selection_owner?,
                                            #[cfg(target_os = "linux")]
                                            &context,
                                            #[cfg(any(
                                                target_os = "windows",
                                                target_os = "linux"
                                            ))]
                                            is_text,
                                        )
                                    })();
                                    match dispatched {
                                        Ok(()) => {
                                            result.paste_requested = true;
                                            match if ids.is_empty() {
                                                Ok(())
                                            } else {
                                                block(core.promote_pasted(ids))
                                            } {
                                                Ok(()) => notify_main(&app),
                                                Err(error) => {
                                                    result.usage_saved = false;
                                                    result.warning = Some(error);
                                                }
                                            }
                                        }
                                        Err(e) => result.warning = Some(e),
                                    }
                                }
                                Ok(result)
                            })();
                            let _ = reply.send(response);
                        }
                        #[cfg(target_os = "linux")]
                        Ok(Request::Import(reply)) => {
                            let result = (|| {
                                if !enabled || !matches!(context, ClipboardContext::Foreground(_)) {
                                    return Err(AppError::new(ErrorCode::Restricted));
                                }
                                let Some(Captured {
                                    payload, formats, ..
                                }) = crate::clipboard_foreground::read()?
                                else {
                                    return Ok(false);
                                };
                                if pairing_code(&payload, sync.as_ref())
                                    || !crate::tools::accepted(&app, &payload, None)
                                {
                                    return Ok(false);
                                }
                                let saved =
                                    block(core.capture_formats(payload.clone(), None, formats))?
                                        .is_some();
                                if saved {
                                    crate::tools::captured(&app, payload)
                                }
                                Ok(saved)
                            })();
                            let _ = reply.send(result);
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
                    if let Some(outcome) = captures.advance(&core, &app) {
                        let mut notify = outcome.is_err();
                        if let Ok(mut s) = state.lock() {
                            let had_error = s.error.is_some();
                            s.report_capture(outcome.map(|id| id.is_some()));
                            notify |= had_error && s.error.is_none();
                        }
                        if notify {
                            notify_main(&app);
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
                    let now = Instant::now();
                    if !tracker.should_capture(observed) || read_retry.is_waiting(observed, now) {
                        continue;
                    }
                    let captured =
                        stable_read(&context, &marker, &mut watch, observed).and_then(|snapshot| {
                            let Some(snapshot) = snapshot else {
                                return Ok(false);
                            };
                            if pairing_code(&snapshot.payload, sync.as_ref())
                                || !crate::tools::accepted(
                                    &app,
                                    &snapshot.payload,
                                    snapshot.source_app.as_deref(),
                                )
                            {
                                return Ok(false);
                            }
                            captures.push(snapshot)?;
                            Ok(true)
                        });
                    match captured {
                        Ok(queued) => {
                            tracker.record(observed);
                            read_retry.clear();
                            // An empty clipboard confirms access has recovered. Keep content
                            // rejections visible if the clipboard changes without a new save.
                            if queued {
                                // Submit to storage immediately instead of waiting for the next poll tick.
                                if let Some(outcome) = captures.advance(&core, &app) {
                                    let mut notify = outcome.is_err();
                                    if let Ok(mut s) = state.lock() {
                                        let had_error = s.error.is_some();
                                        s.report_capture(outcome.map(|id| id.is_some()));
                                        notify |= had_error && s.error.is_none();
                                    }
                                    if notify {
                                        notify_main(&app);
                                    }
                                }
                            } else {
                                let cleared = state.lock().is_ok_and(|mut s| {
                                    let had_error = s.error.is_some();
                                    s.capture_finished(false);
                                    had_error && s.error.is_none()
                                });
                                if cleared {
                                    notify_main(&app);
                                }
                            }
                        }
                        Err(e) => {
                            let surface_error = if capture_rejected(&e) {
                                tracker.record(observed);
                                read_retry.clear();
                                true
                            } else {
                                // Windows apps briefly hold OpenClipboard while publishing formats;
                                // retry quietly at 25ms/50ms before surfacing a transient error.
                                let (_, attempt) = read_retry.schedule(observed, Instant::now());
                                attempt >= 2
                            };
                            if surface_error {
                                if let Ok(mut s) = state.lock() {
                                    s.report_capture(Err(e));
                                }
                                notify_main(&app);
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
        let (policy, history_revision) = self.core.clipboard_status_snapshot().await?;
        let s = self.state.lock().map_err(|_| error())?;
        Ok(ClipboardStatus {
            policy,
            history_revision,
            available: s.available,
            error: s.error.clone(),
            paste_available: s.available && self.paste.available(),
            paste_target: s.available && self.paste.has_target(),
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
    pub(crate) fn return_to_receiver(&self) {
        self.paste.return_to_receiver();
    }
    pub(crate) async fn generation(&self) -> Result<u64, AppError> {
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Generation(tx))?;
        rx.await.map_err(|_| error())?
    }
    pub(crate) async fn prepare_queue(
        &self,
        clip: uclip_core::ClipVersion,
        previous: Option<u64>,
        active: Arc<AtomicBool>,
    ) -> Result<Option<u64>, AppError> {
        let staged = self.stage_files(vec![clip.id.clone()]).await?;
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Queue {
            clip,
            staged,
            previous,
            active,
            reply: tx,
        })?;
        rx.await.map_err(|_| error())?
    }
    pub(crate) async fn stage_files(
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

    // Use UClip's clipboard marker to keep a copied answer out of capture history.
    pub async fn paste_output(&self, payload: ClipPayload) -> Result<CopyResult, AppError> {
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Copy(CopyRequest::PasteOutput(payload), None, tx))?;
        rx.await.map_err(|_| error())?
    }
    pub async fn copy_generated(&self, text: String) -> Result<(), AppError> {
        self.copy_output(ClipPayload::Text(text)).await
    }

    pub(crate) async fn copy_output(&self, output: ClipPayload) -> Result<(), AppError> {
        output.validate()?;
        if matches!(output, ClipPayload::Files(_)) {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Copy(CopyRequest::Generated(output), None, tx))?;
        rx.await.map_err(|_| error())??;
        Ok(())
    }

    pub(crate) async fn copy_plugin_file(
        &self,
        file: crate::plugins::PluginTempFile,
    ) -> Result<(), AppError> {
        let path = file.path_string()?;
        ClipPayload::Files(vec![path]).validate()?;
        let (tx, rx) = oneshot::channel();
        self.submit(Request::Copy(CopyRequest::PluginFile(file), None, tx))?;
        rx.await.map_err(|_| error())??;
        Ok(())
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
    pub(crate) fn paste_window_ready(&self) -> bool {
        self.paste.prepare().is_ok()
    }

    pub fn invocation_target(&self) -> Option<crate::paste::InvocationTarget> {
        if self.available() {
            self.paste.invocation_target()
        } else {
            None
        }
    }

    #[cfg(target_os = "macos")]
    pub fn restore_focus(&self, target: crate::paste::InvocationTarget) -> bool {
        self.paste
            .prepare()
            .is_ok_and(|prepared| prepared.restore_focus(target))
    }

    pub(crate) fn panel_target(&self) -> (Option<InvocationTarget>, Option<Editor>) {
        let target = self.invocation_target();
        let editor = target.and_then(|t| self.paste.capture_editor(t));
        (target, editor)
    }

    pub(crate) async fn quick_paste(
        &self,
        id: String,
        revision: String,
        target: Option<QuickTarget>,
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
            formats: if matches!(payload, ClipPayload::Text(_)) {
                context.rich()
            } else {
                Default::default()
            },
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
    context: &ClipboardContext,
    marker: &[u8],
    watch: &mut crate::clipboard_watch::Watch,
    expected_generation: u64,
) -> Result<Option<Captured>, AppError> {
    if let ClipboardContext::Wayland(wayland) = context {
        return wayland.read(expected_generation);
    }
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
    let rich = if matches!(payload, Some(ClipPayload::Text(_))) {
        uclip_runtime::clipboard::rich_formats(&formats, |name, size| reader.buffer(name, size))
    } else {
        Default::default()
    };
    if before != watch.generation()? || owner != reader.owner()? {
        return Err(AppError::new(ErrorCode::Busy));
    }
    if let Some(payload) = &payload {
        payload.validate()?;
    }
    Ok(payload.map(|payload| Captured {
        formats: rich,
        payload,
        source_app,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn foreground_clipboard_rejects_paste_before_publication() {
        let context = ClipboardContext::Foreground(|_, _, _| panic!("unexpected publication"));
        for payload in [
            ClipPayload::Text("transformed".into()),
            ClipPayload::Files(vec!["/tmp/clip.txt".into()]),
        ] {
            assert_eq!(
                check_paste_support(&context, &payload).unwrap_err().code,
                ErrorCode::Restricted
            );
        }
    }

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
    fn read_retry_uses_fast_progressive_backoff_and_resets_per_generation() {
        let mut retry = ReadRetry::default();
        let start = Instant::now();
        assert!(!retry.is_waiting(1, start));
        assert!(retry.remaining(start).is_none());

        let expected_delays = [
            Duration::from_millis(25),
            Duration::from_millis(50),
            Duration::from_millis(100),
            Duration::from_millis(250),
            Duration::from_millis(500),
            Duration::from_millis(500),
        ];
        let mut now = start;
        for (index, delay) in expected_delays.into_iter().enumerate() {
            let expected_attempt = index.min(READ_RETRY_BACKOFF.len() - 1);
            assert_eq!(retry.schedule(1, now), (delay, expected_attempt));
            assert!(retry.is_waiting(1, now + Duration::from_millis(1)));
            assert!(!retry.is_waiting(2, now + Duration::from_millis(1)));
            now += delay;
            assert!(!retry.is_waiting(1, now));
        }

        // A new clipboard generation starts back at the shortest retry interval.
        assert_eq!(retry.schedule(2, now), (Duration::from_millis(25), 0));
        retry.clear();
        assert!(!retry.is_waiting(2, now));
        assert!(retry.remaining(now).is_none());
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
