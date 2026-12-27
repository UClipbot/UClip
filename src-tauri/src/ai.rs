//! The model can request a local preview. Only the main window can redeem it.
mod script;
pub(crate) mod transform;
use crate::AppState;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{Emitter, State};
use uclip_core::{
    AppError, ClipKind, ClipPayload, ClipVersion, CoreService, EditableContent, ErrorCode,
    HistoryFilter, HistoryItem, HistoryPage,
};
use uclip_runtime::ai::{
    AiConfig, AiError, AiService, AiSettings, AssistantInput, Clarification, Filters, HistoryTurn,
    ImageQuery, ImageScan, ModelChoice, ModelOptions, Question, Reply, Script, ScriptLanguage,
    StreamEvent, StreamSink, TextScan, MAX_MULTI_CLIPS, MAX_MULTI_IMAGE_PIXELS, MAX_TEXT_BYTES,
};

const PREVIEW_LIMIT: u32 = 100;

pub(crate) struct Assistant {
    service: AiService,
    last: Mutex<Option<(String, LastResult)>>,
    // The visible search can still page while the next reply is in flight.
    searches: Mutex<Vec<(String, Filters)>>,
}

enum Scan {
    Images(ImageScan),
    Text(TextScan),
}

impl Scan {
    fn remaining(&self) -> usize {
        match self {
            Self::Images(scan) => scan.remaining(),
            Self::Text(scan) => scan.remaining(),
        }
    }
}

enum LastResult {
    Pending,
    Script {
        token: String,
        expires: Instant,
        revision: String,
        script: Script,
    },
    RunningScript {
        token: String,
        // Replacing or clearing the request drops this sender and cancels the script.
        _cancel: tokio::sync::oneshot::Sender<()>,
    },
    Scan {
        token: String,
        expires: Instant,
        scan: Box<Scan>,
    },
    Transform {
        text: String,
        plugin: transform::Action,
        created: Instant,
    },
    Text(String),
    Trash {
        token: String,
        expires: Instant,
        revision: String,
        clips: Vec<ClipVersion>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Generate {
    request_id: String,
    exclusion_generation: Option<u64>,
    previous_result: Option<PreviousResult>,
    revision: String,
    prompt: String,
    clip: Option<Attachment>,
    clips: Option<Vec<Attachment>>,
    image_search: Option<ImageQuery>,
    options: Option<ModelOptions>,
    #[serde(default)]
    clarifications: Option<Vec<Clarification>>,
    #[serde(default)]
    history: Option<Vec<HistoryTurn>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviousResult {
    id: String,
    generation: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    id: String,
    revision: String,
    kind: Option<ClipKind>,
}

#[derive(Serialize)]
pub(crate) struct ScanOffer {
    kind: &'static str,
    token: String,
    total: usize,
    remaining: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    interrupted: Option<AiError>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Output {
    Text {
        text: String,
    },
    Script {
        language: ScriptLanguage,
        interpreter: &'static str,
        purpose: String,
        code: String,
        token: String,
    },
    ScriptResult {
        interpreter: &'static str,
        text: String,
    },
    History {
        trash: bool,
        filters: Box<Filters>,
        items: Vec<HistoryItem>,
        total: u32,
        revision: String,
        token: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        scan: Option<ScanOffer>,
    },
    Questions {
        questions: Vec<Question>,
    },
}

impl Assistant {
    pub(crate) fn enabled(&self) -> bool {
        self.service.settings().enabled
    }

    pub(crate) fn open(dir: &Path) -> Self {
        Self {
            service: AiService::open(dir),
            last: Mutex::default(),
            searches: Mutex::default(),
        }
    }

    #[cfg(test)]
    async fn generate(&self, core: &CoreService, request: Generate) -> Result<Output, AiError> {
        self.generate_streamed(core, request, None, None).await
    }

    async fn generate_streamed(
        &self,
        core: &CoreService,
        request: Generate,
        preview: Option<StreamSink<'_>>,
        excluded: Option<Arc<std::collections::HashSet<String>>>,
    ) -> Result<Output, AiError> {
        // Bind the snapshot once, before planning, so the model's context and the
        // eventual refinement refer to exactly the same result, including exclusions.
        let previous = match &request.previous_result {
            Some(result) if result.generation.is_none() || excluded.is_some() => self
                .searches
                .lock()
                .map_err(|_| AiError::Storage)?
                .iter()
                .find(|(key, _)| key == &result.id)
                .map(|(_, filters)| filters.clone()),
            _ => None,
        };
        let excluded = excluded.unwrap_or_default();
        let reply = if let Some(query) = request.image_search {
            if request.clip.is_some()
                || request.clips.is_some()
                || request
                    .clarifications
                    .as_ref()
                    .is_some_and(|c| !c.is_empty())
                || request.history.as_ref().is_some_and(|h| !h.is_empty())
            {
                return Err(AiError::Config);
            }
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            let filters = self.service.local_image_query(
                &request.request_id,
                &request.revision,
                query,
                &request.prompt,
            )?;
            *slot = Some((request.request_id.clone(), LastResult::Pending));
            Reply::Search(filters)
        } else {
            if request.clip.is_some() && request.clips.is_some() {
                return Err(AiError::Config);
            }
            let attachment = async {
                // Discard the previous answer or approval as soon as the request is admitted.
                *self.last.lock().map_err(|_| AiError::Storage)? =
                    Some((request.request_id.clone(), LastResult::Pending));
                load_attachments(core, request.clip, request.clips).await
            };
            self.service
                .generate_streamed(
                    request.request_id.clone(),
                    request.revision.clone(),
                    request.prompt,
                    request.history.unwrap_or_default(),
                    previous.as_ref().and_then(|p| p.match_count(&excluded)),
                    request.clarifications.unwrap_or_default(),
                    request.options.clone(),
                    attachment,
                    preview,
                )
                .await?
        };
        if let Some(send) = preview {
            match &reply {
                Reply::Search(_) => send(StreamEvent::Stage("searching")),
                Reply::Trash(_) => send(StreamEvent::Stage("previewing")),
                _ => {}
            }
        }
        let (output, last) = match reply {
            Reply::Text(text) => (
                Output::Text { text: text.clone() },
                Some(LastResult::Text(text)),
            ),
            Reply::Search(mut filters) => {
                if filters.is_refinement() {
                    filters.refine(previous.as_ref().ok_or(AiError::ScanChanged)?, &excluded)?;
                }
                Self::search(core, request.revision.clone(), request.options, filters).await?
            }
            Reply::Trash(filters) => Self::history(core, filters, true).await?,
            Reply::Questions(questions) => (Output::Questions { questions }, None),
            Reply::Script(script) => {
                return self
                    .offer_script(request.request_id, request.revision, script)
                    .await;
            }
        };
        self.publish(request.request_id, &request.revision, output, last)
    }

    async fn search(
        core: &CoreService,
        revision: String,
        options: Option<ModelOptions>,
        filters: Filters,
    ) -> Result<(Output, Option<LastResult>), AiError> {
        if filters.is_visual() {
            let scan = ImageScan::prepare(core, revision, options, filters).await?;
            return Self::scan_results(core, Scan::Images(scan)).await;
        }
        if filters.semantic().is_some() {
            let scan = TextScan::prepare(core, revision, options, filters).await?;
            return Self::scan_results(core, Scan::Text(scan)).await;
        }
        let key = (!filters.is_refinement())
            .then(|| filters.search_key())
            .transpose()?;
        let result = Self::history(core, filters, false).await?;
        if let Some(key) = key {
            core.remember_ai_search(key).await.map_err(history_error)?;
        }
        Ok(result)
    }

    async fn local_search(
        &self,
        core: &CoreService,
        request_id: String,
        revision: String,
        options: Option<ModelOptions>,
        search: LocalSearch,
    ) -> Result<Output, AiError> {
        {
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            self.service.check_local_search(&request_id, &revision)?;
            *slot = Some((request_id.clone(), LastResult::Pending));
        }
        // Only validated search filters can be restored. No provider call or saved approval.
        let filters = match search {
            LocalSearch::List => Filters::from_search_key("{}")?,
            LocalSearch::Search { query } => {
                Filters::from_search_key(&serde_json::json!({"query":query}).to_string())?
            }
            LocalSearch::Recent { id } => {
                recent_searches(core)
                    .await?
                    .into_iter()
                    .find(|entry| entry.id == id)
                    .ok_or(AiError::Changed)?
                    .filters
            }
        };
        let (output, last) = Self::search(core, revision.clone(), options, filters).await?;
        self.publish(request_id, &revision, output, last)
    }

    fn cache_view(&self, id: &str, filters: &Filters) -> Result<(), AiError> {
        let mut searches = self.searches.lock().map_err(|_| AiError::Storage)?;
        searches.truncate(1);
        searches.insert(0, (id.to_owned(), filters.clone()));
        Ok(())
    }

    fn publish(
        &self,
        request_id: String,
        revision: &str,
        output: Output,
        last: Option<LastResult>,
    ) -> Result<Output, AiError> {
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if self.service.settings().revision != revision {
            return Err(AiError::Changed);
        }
        if !matches!(slot.as_ref(), Some((id, LastResult::Pending)) if id == &request_id) {
            return Err(AiError::Cancelled);
        }
        if let Output::History {
            trash: false,
            filters,
            scan,
            total,
            ..
        } = &output
        {
            if *total > 0
                || scan.as_ref().is_none_or(|offer| {
                    offer.interrupted.is_some() || offer.remaining < offer.total
                })
            {
                // Allow the previous and incoming views to overlap until the WebView
                // releases one of them (including a cancellation racing this reply).
                // Cached results remain browsable even if the user declines further scanning.
                let view = scan.as_ref().map_or(&request_id, |offer| &offer.token);
                self.cache_view(view, filters)?;
            }
        }
        *slot = last.map(|result| (request_id, result));
        Ok(output)
    }

    async fn scan_results(
        core: &CoreService,
        scan: Scan,
    ) -> Result<(Output, Option<LastResult>), AiError> {
        let (kind, filters, total) = match &scan {
            Scan::Images(s) => ("image", s.filters.clone(), s.total),
            Scan::Text(s) => ("text", s.filters.clone(), s.total),
        };
        let (mut result, _) = Self::history(core, filters, false).await?;
        let remaining = scan.remaining();
        if remaining == 0 {
            return Ok((result, None));
        }
        let token = uuid::Uuid::new_v4().to_string();
        if let Output::History { scan, .. } = &mut result {
            *scan = Some(ScanOffer {
                kind,
                token: token.clone(),
                total,
                remaining,
                interrupted: None,
            });
        }
        Ok((
            result,
            Some(LastResult::Scan {
                token,
                expires: Instant::now() + Duration::from_secs(300),
                scan: Box::new(scan),
            }),
        ))
    }

    async fn scan_items(
        &self,
        core: &CoreService,
        request_id: String,
        token: String,
        count: usize,
        progress: impl Fn(ScanProgress),
    ) -> Result<Output, AiError> {
        let mut scan = {
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            if !matches!(slot.as_ref(), Some((_, LastResult::Scan {token: expected, expires, scan}))
                if expected == &token && Instant::now() < *expires && count > 0 && count <= scan.remaining())
            {
                return Err(AiError::ScanChanged);
            }
            let Some((_, LastResult::Scan { scan, .. })) =
                slot.replace((request_id.clone(), LastResult::Pending))
            else {
                return Err(AiError::ScanChanged);
            };
            *scan
        };
        let revision = match &scan {
            Scan::Images(s) => s.revision.clone(),
            Scan::Text(s) => s.revision.clone(),
        };
        let report = |checked, batch, partial: Option<(&Filters, HistoryPage)>| {
            let preview = partial.and_then(|(filters, page)| {
                // A distinct view ID lets the user cancel and keep browsing this page.
                let slot = self.last.lock().ok()?;
                if !matches!(slot.as_ref(), Some((id, LastResult::Pending)) if id == &request_id)
                    || self.service.settings().revision != revision
                {
                    return None;
                }
                let id = uuid::Uuid::new_v4().to_string();
                self.cache_view(&id, filters).ok()?;
                Some(ScanPreview { id, page })
            });
            progress(ScanProgress {
                checked,
                batch,
                preview,
            });
        };
        let outcome = match &mut scan {
            Scan::Images(s) => {
                self.service
                    .advance_images(core, request_id.clone(), s, count, report)
                    .await
            }
            Scan::Text(s) => {
                self.service
                    .advance_text(core, request_id.clone(), s, count, report)
                    .await
            }
        };
        // Only a retryable interruption may offer the remaining frozen versions.
        // scan_results rebuilds the view and issues a fresh, single-use approval.
        let interrupted = match outcome {
            Ok(()) => None,
            Err(
                error @ (AiError::Cancelled
                | AiError::Network
                | AiError::Timeout
                | AiError::Rate
                | AiError::Response
                | AiError::Truncated
                | AiError::CliFailed
                | AiError::Vision
                | AiError::Limit),
            ) => Some(error),
            Err(error) => return Err(error),
        };
        let (mut output, last) = Self::scan_results(core, scan).await?;
        if let Output::History {
            scan: Some(offer), ..
        } = &mut output
        {
            offer.interrupted = interrupted;
        }
        self.publish(request_id, &revision, output, last)
    }

    async fn history(
        core: &CoreService,
        mut filters: Filters,
        trash: bool,
    ) -> Result<(Output, Option<LastResult>), AiError> {
        let page = if trash {
            core.filter_history(filters.history_filter()?, PREVIEW_LIMIT)
                .await
                .map_err(history_error)?
        } else {
            let (page, versions) = core
                .filter_history_snapshot(filters.history_filter()?, PREVIEW_LIMIT)
                .await
                .map_err(history_error)?;
            filters.remember_versions(versions);
            page
        };
        // No approval token for zero, partial or oversized results. Never rerun a filter on approval.
        let token = approval_token(trash, page.total, page.items.len());
        let last = token.as_ref().map(|token| LastResult::Trash {
            token: token.clone(),
            expires: Instant::now() + Duration::from_secs(300),
            revision: page.revision.clone(),
            clips: page
                .items
                .iter()
                .map(|item| ClipVersion {
                    id: item.id.clone(),
                    expected_revision: item.revision.clone(),
                })
                .collect(),
        });
        Ok((
            Output::History {
                trash,
                scan: None,
                filters: Box::new(filters),
                items: page.items,
                total: page.total,
                revision: page.revision,
                token,
            },
            last,
        ))
    }

    pub(crate) fn search_filter(&self, request_id: &str) -> Result<HistoryFilter, AppError> {
        let conflict = || AppError::new(ErrorCode::Conflict);
        let searches = self.searches.lock().map_err(|_| conflict())?;
        let (_, filters) = searches
            .iter()
            .find(|(id, _)| id == request_id)
            .ok_or_else(conflict)?;
        filters.history_filter().map_err(|_| conflict())
    }

    fn cancel(&self, request_id: &str) -> Result<(), AiError> {
        self.service.cancel(request_id)?;
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if slot.as_ref().is_some_and(|(id, _)| id == request_id) {
            *slot = None;
        }
        self.searches
            .lock()
            .map_err(|_| AiError::Storage)?
            .retain(|(id, _)| id != request_id);
        Ok(())
    }

    async fn confirm(&self, core: &CoreService, token: &str) -> Result<u32, AiError> {
        let preview = {
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            if !matches!(slot.as_ref(), Some((_, LastResult::Trash {token: expected, ..})) if expected == token)
            {
                return Err(AiError::Changed);
            }
            slot.take()
        };
        let Some((
            _,
            LastResult::Trash {
                expires,
                revision,
                clips,
                ..
            },
        )) = preview
        else {
            return Err(AiError::Changed);
        };
        if Instant::now() >= expires {
            return Err(AiError::Changed);
        }
        core.trash_previewed(revision, clips)
            .await
            .map_err(history_error)
    }
}

async fn load_attachments(
    core: &CoreService,
    clip: Option<Attachment>,
    clips: Option<Vec<Attachment>>,
) -> Result<Option<AssistantInput>, AiError> {
    if let Some(clips) = clips {
        if clips.len() > MAX_MULTI_CLIPS {
            return Err(AiError::Limit);
        }
        if clips.len() < 2 {
            return Err(AiError::Clip);
        }
        // Only legacy single-text references may omit kind.
        let kind = clips[0].kind.ok_or(AiError::Clip)?;
        if kind == ClipKind::Files || clips.iter().any(|item| item.kind != Some(kind)) {
            return Err(AiError::Clip);
        }
        let versions = clips
            .into_iter()
            .map(|item| ClipVersion {
                id: item.id,
                expected_revision: item.revision,
            })
            .collect();
        let budget = if kind == ClipKind::Image {
            MAX_MULTI_IMAGE_PIXELS * 4
        } else {
            MAX_TEXT_BYTES
        };
        let items = core
            .read_content_batch(versions, kind, budget)
            .await
            .map_err(|err| {
                if err.code == ErrorCode::LimitExceeded {
                    AiError::Limit
                } else {
                    AiError::Clip
                }
            })?;
        if kind == ClipKind::Image {
            return Ok(Some(AssistantInput::Images(items)));
        }
        let texts = items
            .into_iter()
            .map(|item| match item {
                ClipPayload::Text(text) => Ok(text),
                _ => Err(AiError::Clip),
            })
            .collect::<Result<_, _>>()?;
        return Ok(Some(AssistantInput::Texts(texts)));
    }
    let Some(clip) = clip else { return Ok(None) };
    if clip.kind == Some(ClipKind::Image) {
        let payload = core
            .read_clip_version(clip.id, clip.revision)
            .await
            .map_err(|_| AiError::Clip)?;
        if !matches!(payload, ClipPayload::Image { .. }) {
            return Err(AiError::Clip);
        }
        return Ok(Some(AssistantInput::Image(payload)));
    }
    if clip.kind == Some(ClipKind::Files) {
        return Err(AiError::Clip);
    }
    match core
        .editable_content(ClipVersion {
            id: clip.id,
            expected_revision: clip.revision,
        })
        .await
        .map_err(|_| AiError::Clip)?
    {
        EditableContent::Text(text) => Ok(Some(AssistantInput::Text(text))),
        EditableContent::Files(_) => Err(AiError::Clip),
    }
}

fn approval_token(trash: bool, total: u32, displayed: usize) -> Option<String> {
    (trash && (1..=PREVIEW_LIMIT).contains(&total) && total as usize == displayed)
        .then(|| uuid::Uuid::new_v4().to_string())
}

fn history_error(error: uclip_core::AppError) -> AiError {
    match error.code {
        ErrorCode::Busy => AiError::Busy,
        ErrorCode::QueryTimeout => AiError::Timeout,
        ErrorCode::LimitExceeded => AiError::Limit,
        ErrorCode::Conflict | ErrorCode::NotFound => AiError::Changed,
        _ => AiError::Storage,
    }
}

fn assistant(state: &AppState) -> Result<&Arc<Assistant>, AiError> {
    state.ai.as_ref().ok_or(AiError::Storage)
}

#[tauri::command]
pub(crate) fn ai_settings(state: State<'_, AppState>) -> Result<AiSettings, AiError> {
    Ok(assistant(&state)?.service.settings())
}

#[tauri::command]
pub(crate) async fn ai_codex_models() -> Vec<ModelChoice> {
    tauri::async_runtime::spawn_blocking(uclip_runtime::ai::codex_models)
        .await
        .unwrap_or_default()
}

#[tauri::command]
pub(crate) async fn save_ai_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: AiConfig,
) -> Result<AiSettings, AiError> {
    let ai = assistant(&state)?.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let saved = ai.service.save(request)?;
        *ai.last.lock().map_err(|_| AiError::Storage)? = None;
        ai.searches.lock().map_err(|_| AiError::Storage)?.clear();
        Ok::<_, AiError>(saved)
    })
    .await
    .map_err(|_| AiError::Storage)??;
    let _ = app.emit_to("main", "ai-settings-changed", ());
    Ok(saved)
}

#[tauri::command]
pub(crate) async fn open_ai_settings(app: tauri::AppHandle) -> Result<(), AiError> {
    crate::commands::show_settings(app, true)
        .await
        .map_err(|_| AiError::Storage)
}

#[tauri::command]
pub(crate) async fn test_ai_connection(
    state: State<'_, AppState>,
    request: AiConfig,
) -> Result<(), AiError> {
    assistant(&state)?.service.test(request).await
}

#[tauri::command]
pub(crate) async fn ai_generate(
    state: State<'_, AppState>,
    request: Generate,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<Output, AiError> {
    state
        .result_exclusions
        .check(
            request.exclusion_generation,
            request
                .clip
                .iter()
                .chain(request.clips.iter().flatten())
                .map(|clip| clip.id.as_str()),
        )
        .map_err(|_| AiError::Clip)?;
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    let progress = progress.map(|id| id.channel_on(webview));
    let send = |event: StreamEvent<'_>| {
        if let Some(channel) = &progress {
            let message = match event {
                StreamEvent::Delta(delta) => serde_json::json!(delta),
                StreamEvent::Stage(stage) => serde_json::json!({"stage":stage}),
                StreamEvent::Summary(delta) => {
                    serde_json::json!({"stage":"thinking","delta":delta})
                }
            };
            let _ = channel.send(message);
        }
    };
    // Freeze the prior mask before planning. Only a refinement depends on it.
    // A stale view must never block unrelated questions or a fresh search.
    let excluded = request.previous_result.as_ref().and_then(|previous| {
        state
            .result_exclusions
            .snapshot(previous.generation)
            .ok()
            .flatten()
    });
    assistant(&state)?
        .generate_streamed(core, request, Some(&send), excluded)
        .await
}

#[derive(Serialize)]
pub(crate) struct ScanProgress {
    checked: u32,
    batch: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<ScanPreview>,
}

#[derive(Serialize)]
struct ScanPreview {
    id: String,
    page: HistoryPage,
}

#[derive(Serialize)]
pub(crate) struct RecentSearch {
    id: String,
    filters: Filters,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum LocalSearch {
    List,
    Search { query: String },
    Recent { id: String },
}

async fn recent_searches(core: &CoreService) -> Result<Vec<RecentSearch>, AiError> {
    Ok(core
        .recent_ai_searches()
        .await
        .map_err(history_error)?
        .into_iter()
        .filter_map(|(id, key)| {
            Some(RecentSearch {
                id: id.to_string(),
                filters: Filters::from_search_key(&key).ok()?,
            })
        })
        .collect())
}

#[tauri::command]
pub(crate) async fn ai_recent_searches(
    state: State<'_, AppState>,
) -> Result<Vec<RecentSearch>, AiError> {
    if !assistant(&state)?.service.settings().enabled {
        return Err(AiError::Disabled);
    }
    recent_searches(state.core.as_ref().map_err(|_| AiError::Storage)?).await
}

#[tauri::command]
pub(crate) async fn clear_ai_searches(state: State<'_, AppState>) -> Result<(), AiError> {
    state
        .core
        .as_ref()
        .map_err(|_| AiError::Storage)?
        .clear_ai_searches()
        .await
        .map_err(history_error)
}

#[tauri::command]
pub(crate) async fn ai_local_search(
    state: State<'_, AppState>,
    request_id: String,
    revision: String,
    options: Option<ModelOptions>,
    search: LocalSearch,
) -> Result<Output, AiError> {
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    assistant(&state)?
        .local_search(core, request_id, revision, options, search)
        .await
}

#[tauri::command]
pub(crate) async fn ai_scan_images(
    state: State<'_, AppState>,
    request_id: String,
    token: String,
    count: usize,
    progress: tauri::ipc::Channel<ScanProgress>,
) -> Result<Output, AiError> {
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    assistant(&state)?
        .scan_items(core, request_id, token, count, |update| {
            let _ = progress.send(update);
        })
        .await
}

#[tauri::command]
pub(crate) async fn image_insight(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<uclip_core::ImageInsight>, AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .image_insight(id)
        .await
}

#[tauri::command]
pub(crate) async fn clear_image_insight(
    state: State<'_, AppState>,
    id: String,
) -> Result<(), AppError> {
    state
        .core
        .as_ref()
        .map_err(Clone::clone)?
        .clear_image_insight(id)
        .await
}

#[tauri::command]
pub(crate) fn cancel_ai(
    state: State<'_, AppState>,
    request_id: String,
    pause_scan: Option<bool>,
) -> Result<(), AiError> {
    let ai = assistant(&state)?;
    if pause_scan == Some(true) {
        // Leave the request slot in place so the scan can publish its progress.
        ai.service.cancel(&request_id)
    } else {
        ai.cancel(&request_id)
    }
}

#[tauri::command]
pub(crate) async fn confirm_ai_script(
    state: State<'_, AppState>,
    request_id: String,
    token: String,
) -> Result<Output, AiError> {
    assistant(&state)?.run_script(&request_id, &token).await
}

#[tauri::command]
pub(crate) async fn confirm_ai_trash(
    state: State<'_, AppState>,
    token: String,
) -> Result<u32, AiError> {
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    assistant(&state)?.confirm(core, &token).await
}

#[tauri::command]
pub(crate) async fn copy_ai_result(
    state: State<'_, AppState>,
    text: String,
) -> Result<(), AiError> {
    let ai = assistant(&state)?;
    let matches_answer = {
        let slot = ai.last.lock().map_err(|_| AiError::Storage)?;
        matches!(slot.as_ref(), Some((_, LastResult::Text(value))) if value == &text)
    };
    if !matches_answer {
        return Err(AiError::Changed);
    }
    state
        .clipboard
        .as_ref()
        .map_err(|_| AiError::Clipboard)?
        .copy_generated(text)
        .await
        .map_err(|_| AiError::Clipboard)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn scoped_text_offer_covers_only_previous_versions_and_requires_current_consent() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("text.sqlite3"))
            .await
            .unwrap();
        let excluded = core
            .capture(ClipPayload::Text("old A".into()))
            .await
            .unwrap()
            .unwrap();
        core.capture(ClipPayload::Text("old B".into()))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        let prior = Filters::from_search_key(r#"{"query":"old"}"#).unwrap();
        let (Output::History { filters: prior, .. }, _) =
            Assistant::history(&core, prior, false).await.unwrap()
        else {
            panic!("expected local search")
        };
        core.capture(ClipPayload::Text("old C".into()))
            .await
            .unwrap();
        for (scope, expected) in [("previous", 1), ("previous_all", 2)] {
            let mut filters: Filters = serde_json::from_value(serde_json::json!({
                "scope": scope, "kind":"text", "semantic":"deployment errors"
            }))
            .unwrap();
            filters.refine(&prior, &[excluded.clone()].into()).unwrap();
            let (output, last) =
                Assistant::search(&core, ai.service.settings().revision, None, filters)
                    .await
                    .unwrap();
            let Output::History {
                total: 0,
                items,
                scan: Some(offer),
                ..
            } = output
            else {
                panic!("text candidates must not be published as matches")
            };
            assert!(items.is_empty());
            assert_eq!(offer.kind, "text");
            assert_eq!(offer.remaining, expected);
            *ai.last.lock().unwrap() = Some((scope.to_owned(), last.unwrap()));
            let redeem = |count| {
                ai.scan_items(&core, "scan".into(), offer.token.clone(), count, |_| {
                    panic!("unapproved scan started")
                })
            };
            assert!(matches!(
                redeem(expected + 1).await,
                Err(AiError::ScanChanged)
            ));
            ai.cancel(scope).unwrap();
            assert!(matches!(redeem(expected).await, Err(AiError::ScanChanged)));
        }
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn image_search_is_local_and_approval_covers_only_the_offered_versions_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("search.sqlite3"))
            .await
            .unwrap();
        let image = |v| ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![v, 0, 0, 255],
        };
        let found = core.capture(image(1)).await.unwrap().unwrap();
        let remaining = core.capture(image(2)).await.unwrap().unwrap();
        core.save_image_insights(vec![(
            ClipVersion {
                id: found.clone(),
                expected_revision: "0".into(),
            },
            uclip_core::ImageInsight {
                description: "一把尺子".into(),
                visible_text: "cm".into(),
                tags: vec!["ruler".into()],
            },
        )])
        .await
        .unwrap();
        let ai = Assistant::open(dir.path());
        let saved = ai
            .service
            .save(AiConfig {
                allow_scripts: false,
                enabled: true,
                provider: uclip_runtime::ai::AiProvider::Ollama,
                base_url: "http://127.0.0.1:1".into(),
                model: "vision".into(),
                reasoning_effort: None,
                cli_path: String::new(),
                test_timeout_seconds: uclip_runtime::ai::DEFAULT_TEST_TIMEOUT_SECONDS,
                api_key: None,
            })
            .unwrap();
        let search = |request_id: &str| {
            ai.generate(
                &core,
                Generate {
                    request_id: request_id.into(),
                    exclusion_generation: None,
                    previous_result: None,
                    revision: saved.revision.clone(),
                    prompt: "Ruler".into(),
                    image_search: Some(ImageQuery::Object),
                    clip: None,
                    clips: None,
                    options: None,
                    clarifications: None,
                    history: None,
                },
            )
        };
        let offer = |output| {
            let Output::History {
                total: 1,
                trash: false,
                token: None,
                items,
                scan: Some(scan),
                ..
            } = output
            else {
                panic!("expected one hit plus a scan offer")
            };
            assert_eq!(items[0].id, found);
            assert_eq!(scan.remaining, 1);
            scan.token
        };
        let redeem = |token: &str, count| {
            ai.scan_items(&core, "scan".into(), token.into(), count, |_| {
                panic!("no request expected")
            })
        };
        let expired = offer(search("old").await.unwrap());
        if let Some((_, LastResult::Scan { expires, .. })) = ai.last.lock().unwrap().as_mut() {
            *expires = Instant::now();
        }
        assert!(matches!(
            redeem(&expired, 1).await,
            Err(AiError::ScanChanged)
        ));
        let skipped = offer(search("skip").await.unwrap());
        ai.cancel("skip").unwrap();
        assert!(matches!(
            redeem(&skipped, 1).await,
            Err(AiError::ScanChanged)
        ));
        assert!(ai.search_filter(&skipped).is_ok());
        let token = offer(search("find").await.unwrap());
        assert!(matches!(
            redeem("forged", 1).await,
            Err(AiError::ScanChanged)
        ));
        assert!(matches!(redeem(&token, 2).await, Err(AiError::ScanChanged)));
        core.delete_clip(remaining).await.unwrap();
        core.capture(image(3)).await.unwrap();
        assert!(matches!(redeem(&token, 1).await, Err(AiError::ScanChanged)));
        assert!(ai
            .last
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(_, r)| matches!(r, LastResult::Pending)));
        assert!(matches!(redeem(&token, 1).await, Err(AiError::ScanChanged)));
        let page = core
            .filter_history(ai.search_filter(&token).unwrap(), 10)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.items[0].id, found);
        core.shutdown().await.unwrap();
    }

    #[test]
    fn only_complete_nonempty_trash_previews_can_be_approved() {
        assert!(approval_token(false, 1, 1).is_none());
        assert!(approval_token(true, 0, 0).is_none());
        assert!(approval_token(true, 2, 1).is_none());
        assert!(approval_token(true, 101, 101).is_none());
        assert!(approval_token(true, 100, 100).is_some());
    }

    #[tokio::test]
    async fn confirmations_are_bound_to_one_preview_and_consumed_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("preview.sqlite3"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        core.create_text("temporary".into()).await.unwrap();
        let page = core.filter_history(Default::default(), 1).await.unwrap();
        let preview = |expires| {
            *ai.last.lock().unwrap() = Some((
                "request".into(),
                LastResult::Trash {
                    token: "approve".into(),
                    expires,
                    revision: page.revision.clone(),
                    clips: vec![ClipVersion {
                        id: page.items[0].id.clone(),
                        expected_revision: page.items[0].revision.clone(),
                    }],
                },
            ));
        };
        preview(Instant::now());
        assert_eq!(ai.confirm(&core, "approve").await, Err(AiError::Changed));
        preview(Instant::now() + Duration::from_secs(5));
        ai.cancel("request").unwrap();
        assert_eq!(ai.confirm(&core, "approve").await, Err(AiError::Changed));
        preview(Instant::now() + Duration::from_secs(5));
        ai.cancel("another-request").unwrap();
        assert_eq!(ai.confirm(&core, "another").await, Err(AiError::Changed));
        assert_eq!(ai.confirm(&core, "approve").await, Ok(1));
        assert_eq!(ai.confirm(&core, "approve").await, Err(AiError::Changed));
        core.shutdown().await.unwrap();
    }

    #[test]
    fn generate_and_output_contracts_support_optional_clarifications_and_questions() {
        let omitted: Generate = serde_json::from_str(
            r#"{"requestId":"r1","revision":"rev","prompt":"Help","clip":null}"#,
        )
        .unwrap();
        assert!(omitted.clarifications.is_none());

        let with_clarifications: Generate = serde_json::from_str(
            r#"{"requestId":"r2","revision":"rev","prompt":"Help","clarifications":[{"question":"Style?","answer":"Brief"}]}"#,
        )
        .unwrap();
        assert_eq!(
            with_clarifications.clarifications,
            Some(vec![Clarification {
                question: "Style?".into(),
                answer: "Brief".into(),
            }])
        );

        assert!(serde_json::from_str::<Generate>(
            r#"{"requestId":"r3","revision":"rev","prompt":"Help","clarifications":[{"question":"Q","answer":"A","extra":1}]}"#,
        )
        .is_err());

        let output = Output::Questions {
            questions: vec![
                Question {
                    title: "Format?".into(),
                    options: vec!["JSON".into(), "YAML".into()],
                },
                Question {
                    title: "Notes?".into(),
                    options: vec![],
                },
            ],
        };
        assert_eq!(
            serde_json::to_value(&output).unwrap(),
            serde_json::json!({
                "kind": "questions",
                "questions": [
                    {"title": "Format?", "options": ["JSON", "YAML"]},
                    {"title": "Notes?", "options": []}
                ]
            })
        );
    }

    #[tokio::test]
    async fn questions_reply_creates_no_copy_authorization_or_trash_token() {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            thread,
        };
        use uclip_runtime::ai::AiProvider;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            // Closing with unread request bytes can reset the connection on Windows.
            let mut reader = BufReader::new(stream);
            let mut content_length = None;
            for line in reader.by_ref().lines() {
                let line = line.unwrap();
                if line.is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.trim().eq_ignore_ascii_case("content-length") {
                        content_length = Some(value.trim().parse::<u64>().unwrap());
                    }
                }
            }
            let length = content_length.expect("expected a JSON request with Content-Length");
            let mut body = reader.by_ref().take(length);
            assert_eq!(
                std::io::copy(&mut body, &mut std::io::sink()).unwrap(),
                length
            );
            let mut stream = reader.into_inner();
            let body = r#"{"done":true,"done_reason":"stop","message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"ask_user","arguments":{"questions":[{"title":"Target?","options":["JSON","YAML"]},{"title":"Notes?"}]}}}]}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("questions.sqlite3"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        let saved = ai
            .service
            .save(AiConfig {
                allow_scripts: false,
                enabled: true,
                provider: AiProvider::Ollama,
                base_url: format!("http://127.0.0.1:{port}"),
                model: "test".into(),
                cli_path: String::new(),
                reasoning_effort: None,
                test_timeout_seconds: uclip_runtime::ai::DEFAULT_TEST_TIMEOUT_SECONDS,
                api_key: None,
            })
            .unwrap();

        *ai.last.lock().unwrap() = Some(("old".into(), LastResult::Text("previous".into())));
        let output = ai
            .generate(
                &core,
                Generate {
                    request_id: "req-ask".into(),
                    exclusion_generation: None,
                    previous_result: None,
                    revision: saved.revision,
                    prompt: "Convert this".into(),
                    clip: None,
                    clips: None,
                    image_search: None,
                    options: None,
                    clarifications: None,
                    history: None,
                },
            )
            .await
            .unwrap();
        server.join().unwrap();

        assert_eq!(
            serde_json::to_value(&output).unwrap(),
            serde_json::json!({
                "kind": "questions",
                "questions": [
                    {"title": "Target?", "options": ["JSON", "YAML"]},
                    {"title": "Notes?", "options": []}
                ]
            })
        );
        assert!(ai.last.lock().unwrap().is_none());
        assert_eq!(ai.confirm(&core, "any").await, Err(AiError::Changed));
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn recent_search_requeries_current_history_after_restart_without_a_session_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recent.db");
        let core = CoreService::open(path.clone()).await.unwrap();
        let ai = Assistant::open(dir.path());
        let saved = ai
            .service
            .save(
                serde_json::from_value(serde_json::json!({
                    "enabled":true,"provider":"openai","model":"test",
                    "baseUrl":"http://127.0.0.1:1","apiKey":"fixture"
                }))
                .unwrap(),
            )
            .unwrap();
        core.capture(uclip_core::ClipPayload::Text("ticket #1".into()))
            .await
            .unwrap();
        let result = ai
            .local_search(
                &core,
                "first".into(),
                saved.revision,
                None,
                LocalSearch::Search {
                    query: "ticket".into(),
                },
            )
            .await
            .unwrap();
        assert!(matches!(
            result,
            Output::History {
                total: 1,
                trash: false,
                token: None,
                ..
            }
        ));
        let id = recent_searches(&core).await.unwrap().remove(0).id;
        drop(ai);
        core.shutdown().await.unwrap();

        let core = CoreService::open(path).await.unwrap();
        core.capture(uclip_core::ClipPayload::Text("ticket #2".into()))
            .await
            .unwrap();
        core.capture(uclip_core::ClipPayload::Text("unrelated".into()))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        assert!(!ai.service.settings().has_key);
        let resume = || {
            ai.local_search(
                &core,
                "restore".into(),
                ai.service.settings().revision,
                None,
                LocalSearch::Recent { id: id.clone() },
            )
        };
        let result = resume().await.unwrap();
        assert!(matches!(
            result,
            Output::History {
                total: 2,
                trash: false,
                token: None,
                ..
            }
        ));
        assert_eq!(ai.search_filter("restore").unwrap().query, "ticket");
        assert_eq!(recent_searches(&core).await.unwrap().len(), 1);
        core.clear_ai_searches().await.unwrap();
        assert!(matches!(resume().await, Err(AiError::Changed)));
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn history_search_returns_revision_and_binds_validated_filter_only_for_search() {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("search.sqlite3"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        core.capture_with_source(
            uclip_core::ClipPayload::Text("deploy log #1".into()),
            Some("Terminal".into()),
        )
        .await
        .unwrap();
        let expected_rev = core.history_revision().await.unwrap();

        let filters: Filters = serde_json::from_value(serde_json::json!({
            "query": "deploy",
            "source": "Terminal",
            "pinned": false
        }))
        .unwrap();
        let (search_output, search_last) = Assistant::history(&core, filters.clone(), false)
            .await
            .unwrap();
        let Output::History {
            trash,
            total,
            revision,
            token,
            ..
        } = &search_output
        else {
            panic!("expected history output");
        };
        assert!(!trash);
        assert_eq!(*total, 1);
        assert_eq!(revision, &expected_rev);
        assert!(token.is_none());
        assert_eq!(
            serde_json::to_value(&search_output).unwrap()["revision"],
            serde_json::json!(expected_rev)
        );
        assert!(search_last.is_none());
        ai.searches.lock().unwrap().push(("req-1".into(), filters));
        assert_eq!(ai.search_filter("req-1").unwrap().query, "deploy");
        assert_eq!(
            ai.search_filter("another").unwrap_err().code,
            ErrorCode::Conflict
        );
        ai.cancel("another").unwrap();
        assert!(ai.search_filter("req-1").is_ok());
        ai.cancel("req-1").unwrap();
        assert_eq!(
            ai.search_filter("req-1").unwrap_err().code,
            ErrorCode::Conflict
        );
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn attachments_are_ordered_versioned_and_all_or_nothing() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("multi.db"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        let a = core
            .capture(ClipPayload::Text("first".into()))
            .await
            .unwrap()
            .unwrap();
        let b = core
            .capture(ClipPayload::Text("second".into()))
            .await
            .unwrap()
            .unwrap();
        let image = |n| ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![n; 4],
        };
        let x = core.capture(image(1)).await.unwrap().unwrap();
        let y = core.capture(image(2)).await.unwrap().unwrap();
        let reference = |id: &str, kind: &str| json!({"id":id,"revision":"0","kind":kind});
        let text = |id: &str| reference(id, "text");
        let picture = |id: &str| reference(id, "image");
        let load =
            |items| load_attachments(&core, None, Some(serde_json::from_value(items).unwrap()));

        assert!(matches!(load(json!([text(&b), text(&a)])).await.unwrap(),
            Some(AssistantInput::Texts(texts)) if texts == ["second", "first"]));
        assert!(
            matches!(load(json!([picture(&y), picture(&x)])).await.unwrap(),
            Some(AssistantInput::Images(images)) if images == [image(2), image(1)])
        );
        let mut stale = text(&b);
        stale["revision"] = json!("1");
        for invalid in [
            json!([]),
            json!([text(&a)]),
            json!([text(&a), text(&a)]),
            json!([text(&a), picture(&x)]),
            json!([text(&a), text(&x)]),
            json!([picture(&x), picture(&b)]),
            json!([text(&a), stale]),
            json!([text(&a), {"id":b,"revision":"0"}]),
            json!([reference(&a, "files"), reference(&b, "files")]),
        ] {
            assert_eq!(load(invalid).await.err(), Some(AiError::Clip));
        }
        assert_eq!(
            load(json!(vec![text(&a); MAX_MULTI_CLIPS + 1])).await.err(),
            Some(AiError::Limit)
        );
        let big = core
            .capture(ClipPayload::Text("z".repeat(MAX_TEXT_BYTES - 5)))
            .await
            .unwrap()
            .unwrap();
        assert!(load(json!([text(&big), text(&a)])).await.is_ok());
        assert_eq!(
            load(json!([text(&big), text(&b)])).await.err(),
            Some(AiError::Limit)
        );
        core.delete_clip(b.clone()).await.unwrap();
        assert_eq!(
            load(json!([text(&a), text(&b)])).await.err(),
            Some(AiError::Clip)
        );

        let mut request = json!({"requestId":"r","revision":"rev","prompt":"compare",
            "clips":[picture(&x), picture(&y)], "clip":text(&a)});
        for key in ["clip", "imageSearch"] {
            if key == "imageSearch" {
                request["clip"] = json!(null);
                request["imageSearch"] = json!("object");
            }
            let parsed = serde_json::from_value(request.clone()).unwrap();
            assert_eq!(
                ai.generate(&core, parsed).await.err(),
                Some(AiError::Config)
            );
        }
        request["clips"][0]["content"] = json!("untrusted body");
        assert!(serde_json::from_value::<Generate>(request).is_err());
        core.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn generate_contract_supports_optional_history_and_rejects_image_search_history() {
        let omitted: Generate = serde_json::from_str(
            r#"{"requestId":"r1","revision":"rev","prompt":"Help","clip":null}"#,
        )
        .unwrap();
        assert!(omitted.history.is_none());

        let with_history: Generate = serde_json::from_str(
            r#"{"requestId":"r2","revision":"rev","prompt":"Next","history":[{"user":"First","assistant":"Reply"}]}"#,
        )
        .unwrap();
        assert_eq!(
            with_history.history,
            Some(vec![HistoryTurn {
                user: "First".into(),
                assistant: "Reply".into(),
            }])
        );

        for invalid in [
            r#"{"requestId":"r3","revision":"rev","prompt":"Next","history":[{"user":"First","assistant":"Reply","role":"system"}]}"#,
            r#"{"requestId":"r4","revision":"rev","prompt":"Next","history":[{"user":"First","assistant":"Reply","id":"clip-1"}]}"#,
        ] {
            assert!(serde_json::from_str::<Generate>(invalid).is_err());
        }

        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("history-ipc.sqlite3"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        let saved = ai
            .service
            .save(AiConfig {
                allow_scripts: false,
                enabled: true,
                provider: uclip_runtime::ai::AiProvider::Ollama,
                base_url: "http://127.0.0.1:1".into(),
                model: "test".into(),
                cli_path: String::new(),
                reasoning_effort: None,
                test_timeout_seconds: uclip_runtime::ai::DEFAULT_TEST_TIMEOUT_SECONDS,
                api_key: None,
            })
            .unwrap();

        let err = ai
            .generate(
                &core,
                Generate {
                    request_id: "img-with-history".into(),
                    exclusion_generation: None,
                    previous_result: None,
                    revision: saved.revision,
                    prompt: "cat".into(),
                    clip: None,
                    clips: None,
                    image_search: Some(ImageQuery::Object),
                    options: None,
                    clarifications: None,
                    history: Some(vec![HistoryTurn {
                        user: "Hi".into(),
                        assistant: "Hello".into(),
                    }]),
                },
            )
            .await
            .err();
        assert_eq!(err, Some(AiError::Config));
        core.shutdown().await.unwrap();
    }
}
