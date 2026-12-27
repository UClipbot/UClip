use super::*;

impl Assistant {
    pub(super) async fn offer_script(
        &self,
        id: String,
        revision: String,
        script: Script,
    ) -> Result<Output, AiError> {
        let token = uuid::Uuid::new_v4().to_string();
        let auto =
            script.language == ScriptLanguage::JavaScript && self.service.settings().allow_scripts;
        let output = Output::Script {
            token: token.clone(),
            language: script.language,
            interpreter: script.language.interpreter(),
            purpose: script.purpose.clone(),
            code: script.code.clone(),
        };
        let offer = LastResult::Script {
            token: token.clone(),
            revision: revision.clone(),
            expires: Instant::now() + Duration::from_secs(300),
            script,
        };
        let output = self.publish(id.clone(), &revision, output, Some(offer))?;
        if auto {
            self.run_script(&id, &token).await
        } else {
            Ok(output)
        }
    }

    pub(super) async fn run_script(
        &self,
        request_id: &str,
        token: &str,
    ) -> Result<Output, AiError> {
        let (cancel, cancelled) = tokio::sync::oneshot::channel();
        let (script, revision) = {
            let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
            let Some((
                id,
                LastResult::Script {
                    token: expected,
                    expires,
                    revision,
                    ..
                },
            )) = slot.as_ref()
            else {
                return Err(AiError::ScriptExpired);
            };
            if id != request_id || token != expected {
                return Err(AiError::ScriptExpired);
            }
            let settings = self.service.settings();
            if Instant::now() >= *expires || !settings.enabled || settings.revision != *revision {
                *slot = None;
                return Err(AiError::ScriptExpired);
            }
            let Some((
                _,
                LastResult::Script {
                    script, revision, ..
                },
            )) = slot.replace((
                request_id.to_owned(),
                LastResult::RunningScript {
                    token: token.to_owned(),
                    _cancel: cancel,
                },
            ))
            else {
                return Err(AiError::ScriptExpired);
            };
            (script, revision)
        };
        let interpreter = script.language.interpreter();
        let result = tokio::select! {
            biased;
            _ = cancelled => return Err(AiError::Cancelled),
            result = script.run() => result,
        };
        let mut slot = self.last.lock().map_err(|_| AiError::Storage)?;
        if !matches!(slot.as_ref(), Some((id, LastResult::RunningScript { token: running, .. })) if id == request_id && running == token)
        {
            return Err(AiError::Cancelled);
        }
        *slot = None;
        if self.service.settings().revision != revision {
            return Err(AiError::Changed);
        }
        let text = result?;
        *slot = Some((request_id.to_owned(), LastResult::Text(text.clone())));
        Ok(Output::ScriptResult { interpreter, text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(auto: bool) -> (tempfile::TempDir, Assistant) {
        let dir = tempfile::tempdir().unwrap();
        let ai = Assistant::open(dir.path());
        ai.service
            .save(
                serde_json::from_value(serde_json::json!({
                    "enabled":true,"provider":"codex","allowScripts":auto
                }))
                .unwrap(),
            )
            .unwrap();
        (dir, ai)
    }

    async fn offer(ai: &Assistant, language: &str, code: &str) -> Output {
        let script = serde_json::from_value(serde_json::json!({
            "language":language, "purpose":"Calculate", "code":code
        }))
        .unwrap();
        *ai.last.lock().unwrap() = Some(("req".to_owned(), LastResult::Pending));
        ai.offer_script("req".into(), ai.service.settings().revision, script)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn only_matching_script_can_run_once_and_publish_copyable_text() {
        let (_dir, ai) = setup(false);
        let Output::Script { token, .. } = offer(&ai, "javascript", "return 'result';").await
        else {
            panic!()
        };
        assert!(matches!(
            ai.run_script("wrong", &token).await,
            Err(AiError::ScriptExpired)
        ));
        assert!(matches!(
            ai.run_script("req", "wrong").await,
            Err(AiError::ScriptExpired)
        ));
        assert!(
            matches!(ai.run_script("req",&token).await,Ok(Output::ScriptResult {text,..}) if text=="result")
        );
        assert!(matches!(
            ai.run_script("req", &token).await,
            Err(AiError::ScriptExpired)
        ));
        assert!(
            matches!(&*ai.last.lock().unwrap(),Some((_,LastResult::Text(text))) if text=="result")
        );
        assert!(!ai.service.settings().allow_scripts);
    }

    #[tokio::test]
    async fn only_sandbox_automates_and_every_host_request_needs_fresh_approval() {
        let (_dir, ai) = setup(true);
        assert!(matches!(
            offer(&ai, "javascript", "return 'result';").await,
            Output::ScriptResult { .. }
        ));
        let Output::Script { token, .. } = offer(&ai, "python", "print(2)").await else {
            panic!()
        };
        ai.cancel("req").unwrap();
        assert!(matches!(
            ai.run_script("req", &token).await,
            Err(AiError::ScriptExpired)
        ));
        let Output::Script { token, .. } = offer(&ai, "shell", "echo ok").await else {
            panic!()
        };
        if let Some((_, LastResult::Script { expires, .. })) = ai.last.lock().unwrap().as_mut() {
            *expires = Instant::now();
        }
        assert!(matches!(
            ai.run_script("req", &token).await,
            Err(AiError::ScriptExpired)
        ));
        let Output::Script { token, .. } = offer(&ai, "python", "print(3)").await else {
            panic!()
        };
        ai.service
            .save(
                serde_json::from_value(serde_json::json!({"enabled":true,"provider":"codex"}))
                    .unwrap(),
            )
            .unwrap();
        assert!(matches!(
            ai.run_script("req", &token).await,
            Err(AiError::ScriptExpired)
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_drops_a_running_process_and_revokes_approval() {
        let (_dir, ai) = setup(true);
        let Output::Script { token, .. } = offer(&ai, "shell", "sleep 10; echo done").await else {
            panic!()
        };
        let result = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(ai.run_script("req", &token), async {
                tokio::time::sleep(Duration::from_millis(100)).await;
                ai.cancel("req").unwrap()
            })
        })
        .await
        .unwrap();
        assert!(matches!(result.0, Err(AiError::Cancelled)));
        assert!(ai.last.lock().unwrap().is_none());
    }
}
