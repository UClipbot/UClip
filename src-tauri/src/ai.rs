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
    AppError, ClipVersion, CoreService, EditableContent, ErrorCode, HistoryFilter, HistoryItem,
};
use uclip_runtime::ai::{
    AiConfig, AiError, AiService, AiSettings, Clarification, Filters, Question, Reply,
};

const PREVIEW_LIMIT: u32 = 100;

pub(crate) struct Assistant {
    service: AiService,
    last: Mutex<Option<(String, LastResult)>>,
    // A plugin transformation can replace the last AI answer without closing the list.
    search: Mutex<Option<(String, Filters)>>,
}

enum LastResult {
    Pending,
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
    #[serde(default)]
    clarifications: Option<Vec<Clarification>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attachment {
    id: String,
    revision: String,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Output {
    Text {
        text: String,
    },
    History {
        trash: bool,
        filters: Filters,
        items: Vec<HistoryItem>,
        total: u32,
        revision: String,
        token: Option<String>,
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
            search: Mutex::default(),
        }
    }

    async fn generate(&self, core: &CoreService, request: Generate) -> Result<Output, AiError> {
        let attachment = async {
            // Discard the previous answer or approval as soon as the request is admitted.
            *self.last.lock().map_err(|_| AiError::Storage)? =
                Some((request.request_id.clone(), LastResult::Pending));
            *self.search.lock().map_err(|_| AiError::Storage)? = None;
            Ok(if let Some(clip) = request.clip {
                match core
                    .editable_content(ClipVersion {
                        id: clip.id,
                        expected_revision: clip.revision,
                    })
                    .await
                    .map_err(|_| AiError::Clip)?
                {
                    EditableContent::Text(text) => Some(text),
                    EditableContent::Files(_) => return Err(AiError::Clip),
                }
            } else {
                None
            })
        };
        let reply = self
            .service
            .generate_with_clarifications(
                request.request_id.clone(),
                request.revision.clone(),
                request.prompt,
                request.clarifications.unwrap_or_default(),
                attachment,
            )
            .await?;
        let (output, last) = match reply {
            Reply::Text(text) => (
                Output::Text { text: text.clone() },
                Some(LastResult::Text(text)),
            ),
            Reply::Search(filters) => Self::history(core, filters, false).await?,
            Reply::Trash(filters) => Self::history(core, filters, true).await?,
            Reply::Questions(questions) => (Output::Questions { questions }, None),
        };
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if self.service.settings().revision != request.revision {
            return Err(AiError::Changed);
        }
        if !matches!(slot.as_ref(), Some((id, LastResult::Pending)) if id == &request.request_id) {
            return Err(AiError::Cancelled);
        }
        if let Output::History {
            trash: false,
            filters,
            ..
        } = &output
        {
            *self.search.lock().map_err(|_| AiError::Storage)? =
                Some((request.request_id.clone(), filters.clone()));
        }
        *slot = last.map(|result| (request.request_id, result));
        Ok(output)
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
                filters,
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
        let search = self.search.lock().map_err(|_| conflict())?;
        let (_, filters) = search
            .as_ref()
            .filter(|(id, _)| id == request_id)
            .ok_or_else(conflict)?;
        filters.history_filter().map_err(|_| conflict())
    }

    fn cancel(&self, request_id: &str) -> Result<(), AiError> {
        self.service.cancel(request_id)?;
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if slot.as_ref().is_some_and(|(id, _)| id == request_id) {
            *slot = None;
        }
        let mut search = self.search.lock().map_err(|_| AiError::Storage)?;
        if search.as_ref().is_some_and(|(id, _)| id == request_id) {
            *search = None;
        }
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
pub(crate) async fn save_ai_settings(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    request: AiConfig,
) -> Result<AiSettings, AiError> {
    let ai = assistant(&state)?.clone();
    let saved = tauri::async_runtime::spawn_blocking(move || {
        let saved = ai.service.save(request)?;
        *ai.last.lock().map_err(|_| AiError::Storage)? = None;
        *ai.search.lock().map_err(|_| AiError::Storage)? = None;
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
        *ai.search.lock().unwrap() = Some(("req-1".into(), filters));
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
