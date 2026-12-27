//! Trusted main-window history commands. Clip contents are resolved on the backend.
mod archive;
mod output;
mod sequence;
mod shortcuts;
use crate::AppState;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
#[cfg(target_os = "linux")]
pub(crate) use shortcuts::lost;
pub(crate) use shortcuts::{reserved, start_shortcuts};
use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};
use uclip_core::{
    workflow::Labels, AppError, ClipPayload, ClipVersion, CopyResult, CoreService, ErrorCode,
};
use uclip_runtime::sync::Direct;

// Never replace a live database or configuration through a save dialog,
// including when the directory is reached through a symbolic link.
fn check_export_path(root: &std::path::Path, file: &std::path::Path) -> Result<(), AppError> {
    let parent = file
        .parent()
        .ok_or_else(invalid)?
        .canonicalize()
        .map_err(|_| storage())?;
    if parent.starts_with(root.canonicalize().map_err(|_| storage())?) {
        return Err(invalid());
    }
    Ok(())
}

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}
fn unavailable() -> AppError {
    AppError::new(ErrorCode::Unavailable)
}
fn storage() -> AppError {
    AppError::new(ErrorCode::Storage)
}
fn conflict() -> AppError {
    AppError::new(ErrorCode::Conflict)
}

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Preferences {
    ignored: String,
    allowed: String,
    block_secrets: bool,
    secret_ttl: u32,
    keep_days: u32,
    keep_count: u32,
    lightweight: bool,
    no_focus: bool,
    win_v: bool,
    send_live: bool,
    receive_live: bool,
}

impl Preferences {
    fn validate(&self) -> Result<(), AppError> {
        if self.secret_ttl > 1440
            || self.ignored.len() > 16384
            || self.allowed.len() > 16384
            || self.keep_days > 36500
            || self.keep_count > 1_000_000
            || (!cfg!(windows) && self.win_v)
        {
            return Err(invalid());
        }
        Ok(())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    action: String,
    clip: Option<ClipVersion>,
    ids: Option<Vec<String>>,
    value: Option<String>,
    prefs: Option<Preferences>,
    labels: Option<Labels>,
}

struct Delivery {
    payload: ClipPayload,
    created: Instant,
    sent: HashSet<String>,
}
#[derive(Default)]
struct Live {
    channel: Option<Arc<Direct>>,
    pending: Option<Delivery>,
    discover_until: Option<Instant>,
}
pub(crate) struct Tools {
    root: PathBuf,
    prefs: Mutex<Preferences>,
    fresh: AtomicBool,
    woke: AtomicBool,
    skip: AtomicBool,
    secret: Mutex<Option<(Instant, String)>>,
    source: Mutex<Option<String>>,
    live: Mutex<Live>,
    notify: tokio::sync::Notify,
    bindings: shortcuts::Bindings,
    inspection: Mutex<Option<archive::Preview>>,
    mutation: tokio::sync::Mutex<()>,
    sequence: tokio::sync::Mutex<Option<sequence::Session>>,
}
fn listed(list: &str, app: Option<&str>) -> bool {
    app.is_some_and(|name| {
        !name.trim().is_empty()
            && list
                .lines()
                .any(|s| s.trim().eq_ignore_ascii_case(name.trim()))
    })
}
pub(crate) fn sensitive(text: &str) -> bool {
    static PATTERN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
        r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----|",
        r"\beyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{8,}|",
        r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b|\bAIza[0-9A-Za-z_-]{35}\b|",
        r"\b(?:sk-(?:proj-|ant-)?|gh[pousr]_|github_pat_|xox[baprs]-|glpat-|sk_live_)[A-Za-z0-9_-]{20,}"
    )).expect("static secret patterns")
    });
    PATTERN.is_match(text)
}
impl Tools {
    pub fn load(root: PathBuf) -> Result<Self, AppError> {
        let prefs: Preferences = match fs::read(root.join("workflow.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| storage())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Preferences {
                block_secrets: true,
                ..Default::default()
            },
            Err(_) => return Err(storage()),
        };
        prefs.validate()?;
        let fresh = !root.join(uclip_runtime::paths::DATABASE).exists()
            && std::env::var_os("UCLIP_SKIP_WELCOME").is_none();
        Ok(Self {
            root,
            prefs: Mutex::new(prefs),
            fresh: AtomicBool::new(fresh),
            woke: AtomicBool::default(),
            skip: AtomicBool::default(),
            secret: Mutex::default(),
            source: Mutex::default(),
            live: Mutex::default(),
            notify: Default::default(),
            bindings: Default::default(),
            inspection: Mutex::default(),
            mutation: Default::default(),
            sequence: Default::default(),
        })
    }
    fn prefs(&self) -> Preferences {
        self.prefs.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    fn save(&self, prefs: &Preferences) -> Result<(), AppError> {
        prefs.validate()?;
        let file = tempfile::NamedTempFile::new_in(&self.root).map_err(|_| storage())?;
        serde_json::to_writer(file.as_file(), prefs).map_err(|_| storage())?;
        file.as_file().sync_all().map_err(|_| storage())?;
        file.persist(self.root.join("workflow.json"))
            .map_err(|_| storage())?;
        let mut old = self.prefs.lock().map_err(|_| unavailable())?;
        if old.secret_ttl != prefs.secret_ttl || prefs.block_secrets {
            self.secret.lock().map_err(|_| unavailable())?.take();
        }
        if old.send_live != prefs.send_live || old.receive_live != prefs.receive_live {
            let mut live = self.live.lock().map_err(|_| unavailable())?;
            if let Some(channel) = live.channel.take() {
                channel.stop()
            }
            live.pending = None;
        }
        *old = prefs.clone();
        Ok(())
    }
    fn accept(&self, payload: &ClipPayload, source: Option<&str>) -> bool {
        if self.skip.swap(false, Ordering::AcqRel) {
            return false;
        }
        let Ok(p) = self.prefs.lock() else {
            return false;
        };
        if listed(&p.ignored, source) {
            return false;
        }
        if let ClipPayload::Text(text) = payload {
            if !listed(&p.allowed, source) && sensitive(text) {
                if let Ok(mut slot) = self.secret.lock() {
                    *slot = (!p.block_secrets && p.secret_ttl > 0).then(|| {
                        (
                            Instant::now() + Duration::from_secs(u64::from(p.secret_ttl) * 60),
                            text.clone(),
                        )
                    })
                }
                return false;
            }
        }
        true
    }
    fn expire(&self) -> bool {
        self.secret.lock().is_ok_and(|mut s| {
            if s.as_ref()
                .is_some_and(|(until, _)| *until <= Instant::now())
            {
                s.take();
                true
            } else {
                false
            }
        })
    }
    fn configure(&self, state: &AppState, discover: bool) -> Result<(), AppError> {
        let p = self.prefs();
        let mut live = self.live.lock().map_err(|_| unavailable())?;
        if discover {
            live.discover_until = Some(Instant::now() + Duration::from_secs(15))
        }
        let needed = p.send_live
            || p.receive_live
            || live.discover_until.is_some_and(|t| t > Instant::now());
        if live
            .channel
            .as_ref()
            .is_some_and(|c| !needed || !c.current())
        {
            if let Some(c) = live.channel.take() {
                c.stop()
            }
            live.pending = None;
        }
        if needed && live.channel.is_none() {
            let clipboard = state.clipboard.as_ref().map_err(Clone::clone)?.clone();
            live.channel = Some(Arc::new(
                state
                    .sync
                    .as_ref()
                    .map_err(Clone::clone)?
                    .direct(p.receive_live, move |payload| {
                        tauri::async_runtime::block_on(clipboard.copy_output(payload))
                    })?,
            ));
        }
        Ok(())
    }
    fn dispatch(&self) {
        let Ok(mut live) = self.live.lock() else {
            return;
        };
        let Some(channel) = live.channel.clone() else {
            return;
        };
        let Some(pending) = live.pending.as_ref() else {
            return;
        };
        if pending.created.elapsed() > Duration::from_secs(300) {
            live.pending = None;
            return;
        }
        let created = pending.created;
        drop(live);
        for id in channel.peers() {
            let data = self.live.lock().ok().and_then(|live| {
                live.pending
                    .as_ref()
                    .filter(|d| d.created == created && !d.sent.contains(&id))
                    .map(|d| d.payload.clone())
            });
            if let Some(data) = data {
                if channel.send(&id, data).is_ok() {
                    if let Ok(mut live) = self.live.lock() {
                        if let Some(d) = live.pending.as_mut().filter(|d| d.created == created) {
                            d.sent.insert(id);
                        }
                    }
                }
            }
        }
    }
}
pub fn accepted(app: &Option<AppHandle>, payload: &ClipPayload, source: Option<&str>) -> bool {
    app.as_ref().is_none_or(|app| {
        app.try_state::<Tools>()
            .is_some_and(|tools| tools.accept(payload, source))
    })
}
pub fn captured(app: &Option<AppHandle>, payload: ClipPayload) {
    if let Some(t) = app.as_ref().and_then(|app| app.try_state::<Tools>()) {
        if t.prefs().send_live && !matches!(payload, ClipPayload::Files(_)) {
            if let Ok(mut live) = t.live.lock() {
                live.pending = Some(Delivery {
                    payload,
                    created: Instant::now(),
                    sent: HashSet::new(),
                });
                t.notify.notify_one();
            }
        }
    }
}
pub(crate) fn wake(app: &AppHandle) {
    // A quick show and hide can happen between two visibility polls.
    if let Some(t) = app.try_state::<Tools>() {
        t.woke.store(true, Ordering::Release);
    }
    let _ = app.emit_to("main", "workflow-sleep", false);
}

pub fn on_show(app: &AppHandle) -> bool {
    let Some(t) = app.try_state::<Tools>() else {
        return false;
    };
    if let Ok(mut s) = t.source.lock() {
        *s = shortcuts::foreground()
    }
    let _ = app.emit_to("main", "workflow-changed", ());
    t.prefs().no_focus
}

async fn cleanup(app: &AppHandle, core: &CoreService, p: &Preferences) -> Result<(), AppError> {
    if (p.keep_days != 0 || p.keep_count != 0) && core.cleanup(p.keep_days, p.keep_count).await? > 0
    {
        let _ = app.emit_to("main", "history-changed", ());
    }
    Ok(())
}

pub fn start(app: &AppHandle) {
    if app.try_state::<Tools>().is_none() {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = handle.state::<AppState>();
        let Ok(core) = &state.core else { return };
        let t = handle.state::<Tools>();
        let mut hidden = None::<Instant>;
        let mut suspended = false;
        let mut cleaned = None::<Instant>;
        loop {
            if t.woke.swap(false, Ordering::AcqRel) {
                hidden = None;
                suspended = false;
            }
            if t.prefs().lightweight
                && handle
                    .get_webview_window("main")
                    .is_some_and(|w| !w.is_visible().unwrap_or(true))
                && !handle
                    .state::<crate::desktop::DesktopState>()
                    .protected
                    .load(Ordering::Acquire)
            {
                if !suspended
                    && hidden.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(4)
                {
                    suspended = handle.emit_to("main", "workflow-sleep", true).is_ok();
                }
            } else if hidden.take().is_some() && suspended {
                suspended = false;
                let _ = handle.emit_to("main", "workflow-sleep", false);
            }
            if t.expire() {
                let _ = handle.emit_to("main", "workflow-changed", ());
            }
            if cleaned.is_none_or(|s| s.elapsed() > Duration::from_secs(300)) {
                let _ = cleanup(&handle, core, &t.prefs()).await;
                output::prune(&t.root);
                cleaned = Some(Instant::now());
            }
            let _ = t.configure(&state, false);
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let t = app.state::<Tools>();
            let pending = t.live.lock().is_ok_and(|s| s.pending.is_some());
            if !pending {
                t.notify.notified().await
            }
            let worker = app.clone();
            let _ =
                tauri::async_runtime::spawn_blocking(move || worker.state::<Tools>().dispatch())
                    .await;
            let _ = tokio::time::timeout(Duration::from_secs(1), t.notify.notified()).await;
        }
    });
}

fn pasted(result: CopyResult) -> Result<(), AppError> {
    if !result.paste_requested {
        return Err(result
            .warning
            .unwrap_or_else(|| AppError::new(ErrorCode::TargetLost)));
    }
    Ok(())
}
#[tauri::command]
pub(crate) async fn history_tools(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    request: Request,
) -> Result<Value, AppError> {
    if window.label() != "main" {
        return Err(AppError::new(ErrorCode::Restricted));
    }
    let t = app.try_state::<Tools>().ok_or_else(unavailable)?;
    let core = state.core.as_ref().map_err(Clone::clone)?;
    let clipboard = || state.clipboard.as_ref().map_err(Clone::clone);
    let Request {
        action,
        clip,
        ids,
        value,
        prefs,
        labels,
    } = request;
    let action = action.as_str();
    let value = value.unwrap_or_default();
    let _guard = if matches!(action, "status" | "discover" | "dragText" | "dragFile") {
        None
    } else {
        Some(
            t.mutation
                .try_lock()
                .map_err(|_| AppError::new(ErrorCode::Busy))?,
        )
    };
    let mut count = None;
    if matches!(action, "add" | "up" | "down" | "remove" | "next" | "merge")
        && t.sequence.lock().await.is_some()
    {
        return Err(conflict());
    }
    match action {
        "queueStart" | "queueUndo" | "queueStop" | "queueResume" | "queueAdvance" => {
            sequence::change(&app, &t, core, clipboard()?, action).await?;
        }
        "status" => {}
        "welcomed" => t.fresh.store(false, Ordering::Release),
        "discover" => {
            let _ = t.configure(&state, true);
        }
        "add" | "up" | "down" | "remove" => {
            core.queue(action.into(), ids.ok_or_else(invalid)?).await?;
        }
        "next" | "merge" => {
            let rev = core.history_revision().await?;
            let mut queue = core.desk().await?.queue;
            if action == "next" {
                queue.truncate(1)
            } else if queue.iter().any(|c| c.kind != "text") {
                return Err(invalid());
            }
            let ids: Vec<_> = queue.iter().map(|c| c.id.clone()).collect();
            if ids.is_empty() {
                return Err(invalid());
            }
            let result = if action == "merge" {
                let texts = core
                    .read_content_batch(
                        queue
                            .into_iter()
                            .map(|q| ClipVersion {
                                id: q.id,
                                expected_revision: q.revision,
                            })
                            .collect(),
                        uclip_core::ClipKind::Text,
                        22 * 1024 * 1024,
                    )
                    .await?;
                let mut merged = String::new();
                for p in texts {
                    let ClipPayload::Text(text) = p else {
                        return Err(invalid());
                    };
                    if !merged.is_empty() {
                        merged.push('\n')
                    }
                    merged.push_str(&text)
                }
                let payload = ClipPayload::Text(merged);
                payload.validate()?;
                clipboard()?.paste_output(payload).await?
            } else {
                clipboard()?
                    .copy(ids.clone(), true, false, Some(rev), true)
                    .await?
            };
            pasted(result)?;
            let op = if action == "merge" {
                "consumeMerged"
            } else {
                "consume"
            };
            core.queue(op.into(), ids).await?;
        }
        "metadata" => {
            core.label_clip(clip.ok_or_else(invalid)?, labels.ok_or_else(invalid)?)
                .await?
        }
        "bind" => {
            let clip = clip.ok_or_else(invalid)?;
            core.read_clip_version(clip.id.clone(), clip.expected_revision)
                .await?;
            let old = core.desk().await?.bindings;
            let mut new = old.clone();
            if value.is_empty() {
                new.remove(&clip.id);
            } else {
                new.insert(clip.id.clone(), value.clone());
            }
            let win = t.prefs().win_v;
            let desktop = app.state::<crate::desktop::DesktopState>();
            let _reservation = crate::commands::DesktopMutation::reserve(&desktop.updating)?;
            shortcuts::sync(&app, new, win, true).await?;
            if let Err(e) = core.bind_clip(clip.id, value).await {
                shortcuts::restore(&app, old, win).await;
                return Err(e);
            }
        }
        "settings" => {
            let p = prefs.ok_or_else(invalid)?;
            p.validate()?;
            if (p.send_live || p.receive_live)
                && !state.sync.as_ref().map_err(Clone::clone)?.status()?.paired
            {
                return Err(invalid());
            }
            let bindings = core.desk().await?.bindings;
            let old = t.prefs();
            let desktop = app.state::<crate::desktop::DesktopState>();
            let _reservation = (old.win_v != p.win_v)
                .then(|| crate::commands::DesktopMutation::reserve(&desktop.updating))
                .transpose()?;
            if old.win_v != p.win_v {
                shortcuts::sync(&app, bindings.clone(), p.win_v, true).await?;
            }
            if let Err(e) = t.save(&p).and_then(|_| t.configure(&state, false)) {
                let _ = t.save(&old);
                if old.win_v != p.win_v {
                    shortcuts::restore(&app, bindings, old.win_v).await;
                }
                return Err(e);
            }
            cleanup(&app, core, &p).await?;
        }
        "skip" => t.skip.store(true, Ordering::Release),
        "forgetSecret" => {
            t.secret.lock().map_err(|_| unavailable())?.take();
        }
        "copySecret" => {
            t.expire();
            let text = t
                .secret
                .lock()
                .map_err(|_| unavailable())?
                .as_ref()
                .ok_or_else(conflict)?
                .1
                .clone();
            clipboard()?.copy_generated(text).await?;
        }
        "backup" | "inspect" | "restore" => {
            let handle = app.clone();
            let action = action.to_string();
            count = tauri::async_runtime::spawn_blocking(move || {
                archive::dialog(&handle.state::<Tools>(), &window, &action, &value)
            })
            .await
            .map_err(|_| unavailable())??;
        }
        "dragText" | "dragFile" | "plain" | "markdown" | "saveFile" | "pasteFile" | "send" => {
            let clip = clip.ok_or_else(invalid)?;
            let mut staged = if matches!(action, "dragFile" | "send") {
                clipboard()?.stage_files(vec![clip.id.clone()]).await?
            } else {
                None
            };
            let payload = if let Some(files) = staged.as_ref() {
                core.clipboard_payload(
                    vec![clip.id.clone()],
                    None,
                    Some(clip.expected_revision.clone()),
                    files.replacements(),
                )
                .await?
            } else {
                core.read_clip_version(clip.id.clone(), clip.expected_revision.clone())
                    .await?
            };
            if action == "dragFile" {
                let _ = crate::hover_preview::hide(&app, None, false);
                if let Some(files) = staged.as_mut() {
                    files.preserve()
                }
            }
            if action == "send" {
                let channel = t
                    .live
                    .lock()
                    .map_err(|_| unavailable())?
                    .channel
                    .clone()
                    .ok_or_else(unavailable)?;
                tauri::async_runtime::spawn_blocking(move || channel.send(&value, payload))
                    .await
                    .map_err(|_| unavailable())??;
            } else if let Some(data) =
                output::perform(&window, &t.root, core, clipboard()?, clip, action, payload).await?
            {
                if action == "dragText" {
                    return Ok(data);
                }
                count = data.as_u64();
            }
        }
        _ => return Err(invalid()),
    }
    if !matches!(action, "status" | "discover" | "dragFile") {
        let _ = app.emit_to("main", "history-changed", ());
    }
    t.expire();
    let (desk, sequence) = {
        let session = t.sequence.lock().await;
        let desk = core.desk().await?;
        let progress = session.as_ref().map(|s| s.progress(&desk));
        (desk, progress)
    };
    let peers = t
        .live
        .lock()
        .map_err(|_| unavailable())?
        .channel
        .as_ref()
        .map(|c| c.peers())
        .unwrap_or_default();
    let secret = t.secret.lock().map_err(|_| unavailable())?.is_some();
    let source = t.source.lock().map_err(|_| unavailable())?.clone();
    Ok(json!({
        "desk":desk, "sequence":sequence, "prefs":t.prefs(), "secret":secret, "source":source,
        "peers":peers,"count":count, "fresh":t.fresh.load(Ordering::Acquire),
        "conflict":t.bindings.conflict.load(Ordering::Acquire)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn privacy_precedes_capture_allowlists_and_ephemeral_secrets() {
        let temp = tempfile::tempdir().unwrap();
        let t = Tools::load(temp.path().into()).unwrap();
        let body = ClipPayload::Text("sample".into());
        t.skip.store(true, Ordering::Release);
        assert!(!t.accept(&body, None));
        assert!(t.accept(&body, None));
        for s in [
            "-----BEGIN OPENSSH PRIVATE KEY-----",
            "eyJabcde123.xyzXYZ000.qwezxsdc1234",
            "AKIA1234567890ABCDEF",
            "ghp_000000000000000000000000000000000000",
            "sk-proj-1234567890123456789012345",
        ] {
            assert!(!t.accept(&ClipPayload::Text(s.into()), Some("Editor")));
            assert!(t.secret.lock().unwrap().is_none());
        }
        let token = ClipPayload::Text("-----BEGIN PRIVATE KEY-----".into());
        t.save(&Preferences {
            ignored: "  KeePassXC \nIgnored".into(),
            allowed: "Trusted\nIgnored".into(),
            secret_ttl: 1,
            ..Default::default()
        })
        .unwrap();
        assert!(!t.accept(&body, Some("keepassxc")));
        assert!(t.accept(&body, Some("KeePassXC-other")));
        assert!(!t.accept(&token, Some("Ignored")));
        assert!(t.accept(&token, Some("trusted")));
        assert!(!t.accept(&token, None));
        t.secret.lock().unwrap().as_mut().unwrap().0 = Instant::now();
        assert!(t.expire());
        assert!(t.secret.lock().unwrap().is_none());
        assert!(!fs::read_to_string(temp.path().join("workflow.json"))
            .unwrap()
            .contains("PRIVATE KEY"));
        let restarted = Tools::load(temp.path().into()).unwrap();
        assert!(!restarted.accept(&body, Some("Ignored")));
        assert!(restarted.secret.lock().unwrap().is_none());
    }
}
