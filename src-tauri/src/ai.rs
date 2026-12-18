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
use uclip_core::{ClipVersion, CoreService, EditableContent, ErrorCode, HistoryItem};
use uclip_runtime::ai::{AiConfig, AiError, AiService, AiSettings, Filters, Reply};

const PREVIEW_LIMIT: u32 = 100;

pub(crate) struct Assistant {
    service: AiService,
    last: Mutex<Option<(String, LastResult)>>,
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
        token: Option<String>,
    },
}

impl Assistant {
    pub(crate) fn open(dir: &Path) -> Self {
        Self {
            service: AiService::open(dir),
            last: Mutex::default(),
        }
    }

    async fn generate(&self, core: &CoreService, request: Generate) -> Result<Output, AiError> {
        let attachment = async {
            // Discard the previous answer or approval as soon as the request is admitted.
            *self.last.lock().map_err(|_| AiError::Storage)? =
                Some((request.request_id.clone(), LastResult::Pending));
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
            .generate_with(
                request.request_id.clone(),
                request.revision.clone(),
                request.prompt,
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
        };
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if self.service.settings().revision != request.revision {
            return Err(AiError::Changed);
        }
        if !matches!(slot.as_ref(), Some((id, LastResult::Pending)) if id == &request.request_id) {
            return Err(AiError::Cancelled);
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
            revision: page.revision,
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
                token,
            },
            last,
        ))
    }

    fn cancel(&self, request_id: &str) -> Result<(), AiError> {
        self.service.cancel(request_id)?;
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if slot.as_ref().is_some_and(|(id, _)| id == request_id) {
            *slot = None;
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
}
