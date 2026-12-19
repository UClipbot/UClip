//! The model can request a local preview. Only the main window can redeem it.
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
    HistoryFilter, HistoryItem,
};
use uclip_runtime::ai::{
    AiConfig, AiError, AiService, AiSettings, AssistantInput, Clarification, Filters, ImageQuery,
    ImageScan, ModelChoice, ModelOptions, Question, Reply,
};

const PREVIEW_LIMIT: u32 = 100;

pub(crate) struct Assistant {
    service: AiService,
    last: Mutex<Option<(String, LastResult)>>,
    // The visible search can still page while the next reply is in flight.
    searches: Mutex<Vec<(String, Filters)>>,
}

enum LastResult {
    Pending,
    ImageScan {
        token: String,
        expires: Instant,
        scan: Box<ImageScan>,
    },
    Transform {
        text: String,
        plugin: Option<transform::Action>,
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
    revision: String,
    prompt: String,
    clip: Option<Attachment>,
    image_search: Option<ImageQuery>,
    options: Option<ModelOptions>,
    #[serde(default)]
    clarifications: Option<Vec<Clarification>>,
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
    token: String,
    remaining: usize,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Output {
    Text {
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
    pub(crate) fn open(dir: &Path) -> Self {
        Self {
            service: AiService::open(dir),
            last: Mutex::default(),
            searches: Mutex::default(),
        }
    }

    async fn generate(&self, core: &CoreService, request: Generate) -> Result<Output, AiError> {
        let reply = if let Some(query) = request.image_search {
            if request.clip.is_some()
                || request
                    .clarifications
                    .as_ref()
                    .is_some_and(|c| !c.is_empty())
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
            let attachment = async {
                // Discard the previous answer or approval as soon as the request is admitted.
                *self.last.lock().map_err(|_| AiError::Storage)? =
                    Some((request.request_id.clone(), LastResult::Pending));
                Ok(if let Some(clip) = request.clip {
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
                        EditableContent::Text(text) => Some(AssistantInput::Text(text)),
                        EditableContent::Files(_) => return Err(AiError::Clip),
                    }
                } else {
                    None
                })
            };
            self.service
                .generate_with_options(
                    request.request_id.clone(),
                    request.revision.clone(),
                    request.prompt,
                    request.clarifications.unwrap_or_default(),
                    request.options.clone(),
                    attachment,
                )
                .await?
        };
        let (output, last) = match reply {
            Reply::Text(text) => (
                Output::Text { text: text.clone() },
                Some(LastResult::Text(text)),
            ),
            Reply::Search(filters) if filters.is_visual() => {
                let scan =
                    ImageScan::prepare(core, request.revision.clone(), request.options, filters)
                        .await?;
                Self::image_results(core, scan).await?
            }
            Reply::Search(filters) => Self::history(core, filters, false).await?,
            Reply::Trash(filters) => Self::history(core, filters, true).await?,
            Reply::Questions(questions) => (Output::Questions { questions }, None),
        };
        self.publish(request.request_id, &request.revision, output, last)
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
            if scan.is_none() || *total > 0 {
                // Allow the previous and incoming views to overlap until the WebView
                // releases one of them (including a cancellation racing this reply).
                let mut searches = self.searches.lock().map_err(|_| AiError::Storage)?;
                searches.truncate(1);
                // Cached results remain browsable even if the user declines further scanning.
                let view = scan.as_ref().map_or(&request_id, |offer| &offer.token);
                searches.insert(0, (view.clone(), filters.as_ref().clone()));
            }
        }
        *slot = last.map(|result| (request_id, result));
        Ok(output)
    }

    async fn image_results(
        core: &CoreService,
        scan: ImageScan,
    ) -> Result<(Output, Option<LastResult>), AiError> {
        let (mut result, _) = Self::history(core, scan.filters.clone(), false).await?;
        let remaining = scan.candidates.len();
        if remaining == 0 {
            return Ok((result, None));
        }
        let token = uuid::Uuid::new_v4().to_string();
        if let Output::History { scan, .. } = &mut result {
            *scan = Some(ScanOffer {
                token: token.clone(),
                remaining,
            });
        }
        Ok((
            result,
            Some(LastResult::ImageScan {
                token,
                expires: Instant::now() + Duration::from_secs(300),
                scan: Box::new(scan),
            }),
        ))
    }

    async fn scan_images(
        &self,
        core: &CoreService,
        request_id: String,
        token: String,
        count: usize,
        progress: impl Fn(u32),
    ) -> Result<Output, AiError> {
        let scan = {
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            if !matches!(slot.as_ref(), Some((_, LastResult::ImageScan {token: expected, expires, scan}))
                if expected == &token && Instant::now() < *expires && count > 0 && count <= scan.candidates.len())
            {
                return Err(AiError::ScanChanged);
            }
            let Some((_, LastResult::ImageScan { scan, .. })) =
                slot.replace((request_id.clone(), LastResult::Pending))
            else {
                return Err(AiError::ScanChanged);
            };
            *scan
        };
        let revision = scan.revision.clone();
        let scan = self
            .service
            .scan_images(core, request_id.clone(), scan, count, progress)
            .await?;
        let (output, last) = Self::image_results(core, scan).await?;
        self.publish(request_id, &revision, output, last)
    }

    async fn history(
        core: &CoreService,
        filters: Filters,
        trash: bool,
    ) -> Result<(Output, Option<LastResult>), AiError> {
        let page = core
            .filter_history(filters.history_filter()?, PREVIEW_LIMIT)
            .await
            .map_err(history_error)?;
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
) -> Result<Output, AiError> {
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    assistant(&state)?.generate(core, request).await
}

#[tauri::command]
pub(crate) async fn ai_scan_images(
    state: State<'_, AppState>,
    request_id: String,
    token: String,
    count: usize,
    progress: tauri::ipc::Channel<u32>,
) -> Result<Output, AiError> {
    let core = state.core.as_ref().map_err(|_| AiError::Storage)?;
    assistant(&state)?
        .scan_images(core, request_id, token, count, |n| {
            let _ = progress.send(n);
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
pub(crate) fn cancel_ai(state: State<'_, AppState>, request_id: String) -> Result<(), AiError> {
    assistant(&state)?.cancel(&request_id)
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
                enabled: true,
                provider: uclip_runtime::ai::AiProvider::Ollama,
                base_url: "http://127.0.0.1:1".into(),
                model: "vision".into(),
                reasoning_effort: None,
                cli_path: String::new(),
                api_key: None,
            })
            .unwrap();
        let search = |request_id: &str| {
            ai.generate(
                &core,
                Generate {
                    request_id: request_id.into(),
                    revision: saved.revision.clone(),
                    prompt: "Ruler".into(),
                    image_search: Some(ImageQuery::Object),
                    clip: None,
                    options: None,
                    clarifications: None,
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
            ai.scan_images(&core, "scan".into(), token.into(), count, |_| {
                panic!("no request expected")
            })
        };
        let expired = offer(search("old").await.unwrap());
        if let Some((_, LastResult::ImageScan { expires, .. })) = ai.last.lock().unwrap().as_mut() {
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
            io::{Read, Write},
            net::TcpListener,
            thread,
        };
        use uclip_runtime::ai::AiProvider;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let body = r#"{"done":true,"done_reason":"stop","message":{"role":"assistant","content":"","tool_calls":[{"function":{"name":"ask_user","arguments":{"questions":[{"title":"Target?","options":["JSON","YAML"]},{"title":"Notes?"}]}}}]}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        });

        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("questions.sqlite3"))
            .await
            .unwrap();
        let ai = Assistant::open(dir.path());
        let saved = ai
            .service
            .save(AiConfig {
                enabled: true,
                provider: AiProvider::Ollama,
                base_url: format!("http://127.0.0.1:{port}"),
                model: "test".into(),
                cli_path: String::new(),
                reasoning_effort: None,
                api_key: None,
            })
            .unwrap();

        *ai.last.lock().unwrap() = Some(("old".into(), LastResult::Text("previous".into())));
        let output = ai
            .generate(
                &core,
                Generate {
                    request_id: "req-ask".into(),
                    revision: saved.revision,
                    prompt: "Convert this".into(),
                    clip: None,
                    image_search: None,
                    options: None,
                    clarifications: None,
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
}
