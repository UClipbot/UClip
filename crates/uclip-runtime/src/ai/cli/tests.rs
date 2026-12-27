use super::*;

#[test]
fn only_an_explicit_validated_history_request_is_a_tool() {
    let raw = r#"{"kind":"tool","name":"trash_history","arguments":{"query":"draft"}}"#;
    assert_eq!(
        decode_reply(raw.into(), ChatMode::PlainText),
        Ok(Reply::Text(raw.into()))
    );
    let Ok(Reply::Trash(filters)) = decode_reply(raw.into(), ChatMode::WithTools) else {
        panic!()
    };
    assert_eq!(filters.history_filter().unwrap().pinned, Some(false));
    let quoted = json!({"kind":"text","text":raw}).to_string();
    assert_eq!(
        decode_reply(quoted, ChatMode::WithTools),
        Ok(Reply::Text(raw.into()))
    );
    for bad in [
        r#"{"kind":"tool","name":"trash_history","arguments":{}}"#,
        r#"{"kind":"tool","name":"run","arguments":{"query":"a"}}"#,
        r#"{"kind":"tool","name":"trash_history","arguments":{"source":null,"query":"a"}}"#,
        r#"{"kind":"text","text":"  "}"#,
        r#"{"kind":"text","text":"OK","arguments":{}}"#,
        "trash_history({})",
    ] {
        assert_eq!(
            decode_reply(bad.into(), ChatMode::WithTools),
            Err(AiError::Response)
        );
    }
}

#[test]
fn script_proposals_require_an_explicit_tool_reply_and_text_planning() {
    let raw = r#"{"kind":"tool","name":"run_script","arguments":{"language":"python","purpose":"Sum","code":"print(1 + 2)"}}"#;
    assert!(matches!(
        decode_reply(raw.into(), ChatMode::WithTools),
        Ok(Reply::Script(script)) if script.language == crate::ai::ScriptLanguage::Python
    ));
    let quoted = json!({"kind":"text","text":raw}).to_string();
    for (text, mode) in [
        (raw.into(), ChatMode::PlainText),
        (quoted, ChatMode::WithTools),
    ] {
        assert_eq!(decode_reply(text, mode), Ok(Reply::Text(raw.into())));
    }
    assert_eq!(
        decode_reply(raw.replace("python", "unknown"), ChatMode::WithTools),
        Err(AiError::Response)
    );
}

#[test]
fn ask_user_cli_decoding_shares_validation_and_ignores_plain_text() {
    let raw = r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"  Output\tformat? ","options":[" JSON ","YAML"]},{"title":"Extra notes?"}]}}"#;
    assert_eq!(
        decode_reply(raw.into(), ChatMode::PlainText),
        Ok(Reply::Text(raw.into()))
    );
    assert_eq!(
        decode_reply(raw.into(), ChatMode::WithTools),
        Ok(Reply::Questions(vec![
            crate::ai::Question {
                title: "Output format?".into(),
                options: vec!["JSON".into(), "YAML".into()],
            },
            crate::ai::Question {
                title: "Extra notes?".into(),
                options: vec![],
            },
        ]))
    );
    let quoted = json!({"kind":"text","text":raw}).to_string();
    assert_eq!(
        decode_reply(quoted, ChatMode::WithTools),
        Ok(Reply::Text(raw.into()))
    );
    for bad in [
        r#"{"kind":"tool","name":"ask_user","arguments":{}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"Q1"},{"title":"Q2"},{"title":"Q3"},{"title":"Q4"}]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"Q1","options":["a","A"]}]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"Q1","options":["1","2","3","4","5","6","7"]}]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"Q1","extra":1}]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[["Q1"]]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"  "}]}}"#,
        r#"{"kind":"tool","name":"ask_user","arguments":{"questions":[{"title":"Q\u0000"}]}}"#,
        "ask_user({})",
    ] {
        assert_eq!(
            decode_reply(bad.into(), ChatMode::WithTools),
            Err(AiError::Response),
            "expected CLI decode_reply to reject {bad}"
        );
    }
}

#[test]
fn format_input_labels_clarifications_explicitly_and_protects_plain_text_mode() {
    let base = vec![
        ChatMessage {
            role: "system",
            content: "System prompt".into(),
        },
        ChatMessage {
            role: "user",
            content: "Instruction:\nSummarize\n\n<clip_data_abc>\nHello\n</clip_data_abc>".into(),
        },
    ];
    let plain = format_input(&base, 1, ChatMode::PlainText, false).unwrap();
    assert!(!plain.contains("ask_user"));
    assert!(!plain.contains("search_history"));
    assert!(!plain.contains("Clarifications:"));

    let with_tools = format_input(&base, 1, ChatMode::WithTools, false).unwrap();
    assert!(with_tools.contains("ask_user"));
    assert!(!with_tools.contains("Clarifications:"));

    let mut clarified = base;
    clarified.extend([
        ChatMessage {
            role: "assistant",
            content: "Target language?".into(),
        },
        ChatMessage {
            role: "user",
            content: "Chinese".into(),
        },
        ChatMessage {
            role: "assistant",
            content: "Length?".into(),
        },
        ChatMessage {
            role: "user",
            content: "One sentence".into(),
        },
    ]);
    let rendered = format_input(&clarified, 1, ChatMode::WithTools, false).unwrap();
    let req_pos = rendered
        .find("User request:\nInstruction:\nSummarize")
        .unwrap();
    let clip_pos = rendered
        .find("<clip_data_abc>\nHello\n</clip_data_abc>")
        .unwrap();
    let q1_pos = rendered
        .find("Assistant question 1:\nTarget language?")
        .unwrap();
    let a1_pos = rendered.find("User answer 1:\nChinese").unwrap();
    let q2_pos = rendered.find("Assistant question 2:\nLength?").unwrap();
    let a2_pos = rendered.find("User answer 2:\nOne sentence").unwrap();
    assert!(
        req_pos < clip_pos
            && clip_pos < q1_pos
            && q1_pos < a1_pos
            && a1_pos < q2_pos
            && q2_pos < a2_pos
    );

    assert_eq!(
        format_input(&clarified, 1, ChatMode::PlainText, false),
        Err(AiError::Config)
    );
    clarified.pop();
    assert_eq!(
        format_input(&clarified, 1, ChatMode::WithTools, false),
        Err(AiError::Config)
    );
}

#[test]
fn format_input_places_history_between_system_and_current_request_and_keeps_plain_text_isolated() {
    let messages = vec![
        ChatMessage {
            role: "system",
            content: "System prompt".into(),
        },
        ChatMessage {
            role: "user",
            content: "Earlier question 1".into(),
        },
        ChatMessage {
            role: "assistant",
            content: "Earlier answer 1".into(),
        },
        ChatMessage {
            role: "user",
            content: "Earlier question 2".into(),
        },
        ChatMessage {
            role: "assistant",
            content: "Earlier answer 2".into(),
        },
        ChatMessage {
            role: "user",
            content: "Current question".into(),
        },
        ChatMessage {
            role: "assistant",
            content: "Clarify?".into(),
        },
        ChatMessage {
            role: "user",
            content: "Yes".into(),
        },
    ];
    let rendered = format_input(&messages, 5, ChatMode::WithTools, false).unwrap();
    let sys_pos = rendered.find("System prompt").unwrap();
    let hist_pos = rendered.find("Conversation history").unwrap();
    let u1_pos = rendered.find("Prior user 1:\nEarlier question 1").unwrap();
    let a1_pos = rendered
        .find("Prior assistant 1:\nEarlier answer 1")
        .unwrap();
    let u2_pos = rendered.find("Prior user 2:\nEarlier question 2").unwrap();
    let a2_pos = rendered
        .find("Prior assistant 2:\nEarlier answer 2")
        .unwrap();
    let req_pos = rendered.find("User request:\nCurrent question").unwrap();
    let q_pos = rendered.find("Assistant question 1:\nClarify?").unwrap();
    let ans_pos = rendered.find("User answer 1:\nYes").unwrap();
    assert!(
        sys_pos < hist_pos
            && hist_pos < u1_pos
            && u1_pos < a1_pos
            && a1_pos < u2_pos
            && u2_pos < a2_pos
            && a2_pos < req_pos
            && req_pos < q_pos
            && q_pos < ans_pos
    );

    // Vision requests (PlainText + with_images) allow bounded history while keeping toolless mode.
    let vision = format_input(&messages, 5, ChatMode::PlainText, true).unwrap();
    assert!(!vision.contains("search_history"));
    assert!(
        vision.find("Earlier answer 2").unwrap()
            < vision.find("User request:\nCurrent question").unwrap()
    );

    // Stateless PlainText transforms/tests reject history.
    assert_eq!(
        format_input(&messages, 5, ChatMode::PlainText, false),
        Err(AiError::Config)
    );
    // Reject bad index or system role smuggled inside history.
    assert_eq!(
        format_input(&messages, 0, ChatMode::WithTools, false),
        Err(AiError::Config)
    );
    assert_eq!(
        format_input(&messages, 4, ChatMode::WithTools, false),
        Err(AiError::Config)
    );
    let mut bad_role = messages;
    bad_role[1].role = "system";
    assert_eq!(
        format_input(&bad_role, 5, ChatMode::WithTools, false),
        Err(AiError::Config)
    );
}

#[test]
fn codex_does_not_return_progress_or_partial_output() {
    let events = r#"{"type":"item.completed","item":{"type":"agent_message","phase":"commentary","text":"Working"}}
{"type":"item.completed","item":{"type":"agent_message","phase":"final_answer","text":"OK"}}
"#;
    assert_eq!(codex_result(events.as_bytes()), Err(AiError::Truncated));
    let full = format!("{events}{{\"type\":\"turn.completed\"}}");
    assert_eq!(codex_result(full.as_bytes()).unwrap(), "OK");
}

#[cfg(unix)]
mod subprocess {
    use super::*;
    use crate::ai::{
        AiConfig, AiService, ModelOptions, TransportLimits, DEFAULT_TEST_TIMEOUT_SECONDS,
    };
    use std::{fs, os::unix::fs::PermissionsExt, path::Path};

    fn fixture(dir: &Path, provider: AiProvider, script: &str) -> AiConfig {
        fixture_named(dir, "test CLI", provider, script)
    }

    fn fixture_named(dir: &Path, name: &str, provider: AiProvider, script: &str) -> AiConfig {
        let file = dir.join(name);
        fs::write(&file, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        AiConfig {
            allow_scripts: false,
            enabled: true,
            provider,
            model: String::new(),
            cli_path: file.to_str().unwrap().into(),
            base_url: String::new(),
            reasoning_effort: None,
            test_timeout_seconds: DEFAULT_TEST_TIMEOUT_SECONDS,
            api_key: None,
        }
    }

    #[tokio::test]
    async fn vision_fixtures_use_private_codex_files_or_structured_stdin_and_no_tools() {
        for (provider, name) in [
            (AiProvider::Codex, "test CLI"),
            (AiProvider::Codex, "codex-acp"),
            (AiProvider::ClaudeCode, "test CLI"),
            (AiProvider::ClaudeCode, "claude-agent-acp"),
            (AiProvider::Antigravity, "test CLI"),
            (AiProvider::Workbuddy, "test CLI"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let svc = AiService::open(dir.path());
            let cfg = fixture_named(
                dir.path(),
                name,
                provider,
                r#"
case "$*" in *iVBOR*|*transcribe*) exit 1;; esac
case "${1:-}" in
  exec)
    case "$*" in *"--image image-0.png"*) ;; *) exit 1;; esac
    test -s image-0.png
    pwd > "$(dirname "$0")/cwd"
    input=$(cat)
    case "$input" in *search_history*|*iVBOR*) exit 1;; *transcribe*) ;; *) exit 1;; esac
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"OK"}}'
    echo '{"type":"turn.completed"}';;
  -p)
    case "$*" in *"--input-format stream-json --output-format stream-json --verbose"*) ;; *) exit 1;; esac
    input=$(cat)
    case "$input" in *'"data":"iVBOR'*'"media_type":"image/png"'*) ;; *) exit 1;; esac
    echo '{"type":"system"}'
    echo '{"type":"result","subtype":"success","result":"OK"}';;
  ""|acp|--acp)
    case "$(basename "$0")" in
      codex-acp|claude-agent-acp) test $# -eq 0;;
      *) case "${1:-}" in acp|--acp) ;; *) exit 1;; esac;;
    esac
    test ! -e image-0.png
    IFS= read -r line
    echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"promptCapabilities":{"image":true},"sessionCapabilities":{"title":{}}}}}'
    IFS= read -r line
    case "$(basename "$0")" in
      codex-acp)
        test "$INITIAL_AGENT_MODE" = read-only
        case "$CODEX_CONFIG" in *'"shell_tool":false'*) ;; *) exit 1;; esac;;
      claude-agent-acp)
        case "$line" in *'"persistSession":false'*) ;; *) exit 1;; esac
        case "$line" in *'"tools":[]'*) ;; *) exit 1;; esac;;
    esac
    echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"vision"}}'
    prompt_id=3
    if test $# -eq 0; then
      IFS= read -r line
      case "$line" in *session/set_title*'"title":"UClip"'*) ;; *) exit 1;; esac
      echo '{"jsonrpc":"2.0","id":3,"result":{"title":"UClip"}}'
      prompt_id=4
    fi
    IFS= read -r line
    case "$line" in *'"type":"user"'*) exit 1;; *'"data":"iVBOR'*'"mimeType":"image/png"'*) ;; *) exit 1;; esac
    echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"vision","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OK"}}}}'
    printf '{"jsonrpc":"2.0","id":%s,"result":{"stopReason":"end_turn"}}\n' "$prompt_id";;
  *) exit 1;;
esac
"#,
            );
            let saved = svc.save(cfg).unwrap();
            let image = uclip_core::ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![90; 4],
            };
            let reply = svc
                .generate_with_options(
                    "v".into(),
                    saved.revision,
                    "transcribe".into(),
                    vec![],
                    None,
                    async { Ok(Some(crate::ai::AssistantInput::Image(image))) },
                )
                .await;
            assert_eq!(reply, Ok(Reply::Text("OK".into())), "{provider:?} ({name})");
            if provider == AiProvider::Codex && name == "test CLI" {
                let dir = fs::read_to_string(dir.path().join("cwd")).unwrap();
                assert!(!Path::new(dir.trim()).exists());
            }
        }
    }

    #[tokio::test]
    async fn service_runs_codex_from_stdin_and_keeps_http_key_out_of_the_process() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AiService::open(dir.path());
        let mut config = fixture(
            dir.path(),
            AiProvider::Codex,
            r#"
test "$1" = exec
case "$*" in *private*|*secret*|*dangerously*) exit 1;; esac
case "$*" in *"--model test-model"*) ;; *) exit 1;; esac
input=$(cat)
case "$input" in
  *secret*) exit 1;;
  *"Reply with OK."*) result='OK';;
  *search_history*private*) result='{\"kind\":\"tool\",\"name\":\"search_history\",\"arguments\":{\"query\":\"a\"}}';;
  *) exit 1;;
esac
printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n' "$result"
echo '{"type":"turn.completed"}'
"#,
        );
        config.api_key = Some("secret".into());
        config.model = "test-model".into();
        svc.test(config.clone()).await.unwrap();
        assert!(!svc.settings().enabled);
        let saved = svc.save(config).unwrap();
        let reply = svc
            .generate(
                "test".into(),
                saved.revision,
                "search".into(),
                Some("private".into()),
            )
            .await;
        assert!(matches!(reply, Ok(Reply::Search(_))));
        assert!(svc.client.get().is_none());
    }

    #[tokio::test]
    async fn generation_overrides_are_validated_before_attachments_and_do_not_change_defaults() {
        for provider in [AiProvider::Codex, AiProvider::ClaudeCode] {
            let dir = tempfile::tempdir().unwrap();
            let svc = AiService::open(dir.path());
            let mut cfg = fixture(
                dir.path(),
                provider,
                r#"
case "$*" in *"--model chosen"*) ;; *) exit 1;; esac
cat >/dev/null
case "$1" in
  exec)
    case "$*" in *'-c model_reasoning_effort="high"'*) ;; *) exit 1;; esac
    echo '{"type":"item.completed","item":{"type":"agent_message","text":"{\"kind\":\"text\",\"text\":\"OK\"}"}}'
    echo '{"type":"turn.completed"}';;
  -p)
    case "$*" in *"--effort high"*) ;; *) exit 1;; esac
    echo '{"type":"result","subtype":"success","is_error":false,"result":"{\"kind\":\"text\",\"text\":\"OK\"}"}';;
  *) exit 1;;
esac
"#,
            );
            cfg.model = "saved".into();
            cfg.reasoning_effort = Some("low".into());
            let saved = svc.save(cfg).unwrap();
            for (model, level) in [
                ("--flag", "high"),
                ("other", "high --flag"),
                ("other", "on"),
            ] {
                let result = svc
                    .generate_with_options(
                        "bad".into(),
                        saved.revision.clone(),
                        "question".into(),
                        vec![],
                        Some(ModelOptions {
                            model: model.into(),
                            reasoning_effort: Some(level.into()),
                        }),
                        async { panic!("invalid selection read a clip") },
                    )
                    .await;
                assert_eq!(result, Err(AiError::Config));
            }
            let result = svc
                .generate_with_options(
                    "good".into(),
                    saved.revision.clone(),
                    "question".into(),
                    vec![],
                    Some(ModelOptions {
                        model: "chosen".into(),
                        reasoning_effort: Some("high".into()),
                    }),
                    async { Ok(None) },
                )
                .await;
            assert_eq!(result, Ok(Reply::Text("OK".into())));
            assert_eq!(svc.settings(), saved);
            assert_eq!(
                AiService::open(dir.path())
                    .settings()
                    .reasoning_effort
                    .as_deref(),
                Some("low")
            );
        }
    }

    #[tokio::test]
    async fn claude_transform_is_plain_text_with_no_history_access() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AiService::open(dir.path());
        let cfg = fixture(
            dir.path(),
            AiProvider::ClaudeCode,
            r#"
test "$1" = -p
case "$*" in *--model*|*private*) exit 1;; esac
input=$(cat)
case "$input" in *search_history*|*trash_history*|*ask_user*) exit 1;; *clip_data_*private*) ;; *) exit 1;; esac
echo '{"type":"result","subtype":"success","is_error":false,"result":"translated"}'
"#,
        );
        let saved = svc.save(cfg).unwrap();
        let result = svc
            .transform_with(
                "translate".into(),
                saved.revision,
                "translate".into(),
                async { Ok("private".into()) },
            )
            .await;
        assert_eq!(result.unwrap(), "translated");
    }

    #[tokio::test]
    async fn codex_supports_ask_user_and_forwards_clarifications_with_explicit_roles() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AiService::open(dir.path());
        let cfg = fixture(
            dir.path(),
            AiProvider::Codex,
            r#"
input=$(cat)
case "$input" in
  *"User request:"*"Rewrite this"*"clip_data_"*"attached text"*"Clarifications:"*"Assistant question 1:"*"Tone?"*"User answer 1:"*"Concise"*"Assistant question 2:"*"Audience?"*"User answer 2:"*"Developers"*)
    result='{\"kind\":\"tool\",\"name\":\"ask_user\",\"arguments\":{\"questions\":[{\"title\":\"Include  examples?\",\"options\":[\"Yes\",\"No\"]},{\"title\":\"Any constraints?\"}]}}'
    ;;
  *) exit 1;;
esac
printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n' "$result"
echo '{"type":"turn.completed"}'
"#,
        );
        let saved = svc.save(cfg).unwrap();
        let reply = svc
            .generate_with_clarifications(
                "req-cli-clarify".into(),
                saved.revision,
                "Rewrite this".into(),
                vec![
                    crate::ai::Clarification {
                        question: "Tone?".into(),
                        answer: "Concise".into(),
                    },
                    crate::ai::Clarification {
                        question: "Audience?".into(),
                        answer: "Developers".into(),
                    },
                ],
                async { Ok(Some("attached text".into())) },
            )
            .await
            .unwrap();
        assert_eq!(
            reply,
            Reply::Questions(vec![
                crate::ai::Question {
                    title: "Include examples?".into(),
                    options: vec!["Yes".into(), "No".into()],
                },
                crate::ai::Question {
                    title: "Any constraints?".into(),
                    options: vec![],
                },
            ])
        );
    }

    #[tokio::test]
    async fn acp_uses_the_requested_model_and_only_the_current_sessions_text() {
        for (provider, name) in [
            (AiProvider::Antigravity, "test CLI"),
            (AiProvider::Workbuddy, "test CLI"),
            (AiProvider::Codex, "codex-acp"),
            (AiProvider::ClaudeCode, "claude-agent-acp"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut config = fixture_named(
                dir.path(),
                name,
                provider,
                r#"
case "$(basename "$0")" in
  codex-acp|claude-agent-acp) test $# -eq 0;;
  *) case "${1:-}" in acp|--acp) ;; *) exit 1;; esac;;
esac
read_request() { IFS= read -r line; case "$line" in *"$1"*) ;; *) exit 1;; esac; }
read_request initialize
case "$line" in *'"notices":{}'*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}'
read_request session/new
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"here","configOptions":[{"type":"select","id":"model","currentValue":"old"}]}}'
read_request session/set_config_option
case "$line" in *custom-model*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"type":"select","id":"model","currentValue":"custom-model"},{"type":"select","id":"effort","category":"thought_level","currentValue":"low"}]}}'
read_request session/set_config_option
case "$line" in *'"configId":"effort"'*'"value":"high"'*) ;; *) exit 1;; esac
echo '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"type":"select","id":"model","currentValue":"custom-model"},{"type":"select","id":"effort","category":"thought_level","currentValue":"high"}]}}'
read_request session/prompt
echo '{"jsonrpc":"2.0","id":10,"method":"session/request_permission","params":{}}'
read_request cancelled
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"here","update":{"sessionUpdate":"notice","severity":"warning","title":"Model metadata not found"}}}'
for session in other here; do
  printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"%s","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"OK"}}}}\n' "$session"
done
echo '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}'
"#,
            );
            config.model = "custom-model".into();
            config.reasoning_effort = Some("high".into());
            let svc = AiService::open(dir.path());
            let saved = svc.save(config).unwrap();
            let response = svc
                .transform_with(
                    "transform".into(),
                    saved.revision,
                    "translate".into(),
                    async { Ok("x".into()) },
                )
                .await;
            assert_eq!(response.unwrap(), "OK", "{provider:?} ({name})");
        }
    }

    #[tokio::test]
    async fn acp_adapter_errors_do_not_retry_or_fall_back() {
        for (provider, name) in [
            (AiProvider::Codex, "codex-acp"),
            (AiProvider::ClaudeCode, "claude-agent-acp"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let calls = dir.path().join("calls");
            let config = fixture_named(
                dir.path(),
                name,
                provider,
                r#"
test $# -eq 0
echo x >> "$(dirname "$0")/calls"
IFS= read -r _
echo '{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"auth required"}}'
"#,
            );
            let svc = AiService::open(dir.path());
            assert_eq!(svc.test(config).await, Err(AiError::Auth));
            assert_eq!(fs::read_to_string(&calls).unwrap().lines().count(), 1);
        }
    }

    #[tokio::test]
    async fn cli_failures_are_bounded_and_redacted() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AiService::open_with_limits(
            dir.path(),
            TransportLimits {
                max_response_bytes: 100,
                ..TransportLimits::default()
            },
        );
        let initial = svc.settings();
        // Cancellation after the output limit may still be reaping the previous
        // child. Keep the executable immutable across launches.
        let mut config = fixture(
            dir.path(),
            AiProvider::Codex,
            r#"
cat >/dev/null
case "$*" in
  *"--model fail "*) echo secret >&2; exit 1;;
  *"--model limit "*) head -c 1000 /dev/zero;;
  *"--model timeout "*) exec sleep 10;;
esac
"#,
        );
        config.test_timeout_seconds = 1;
        for (model, expected) in [
            ("fail", AiError::CliFailed),
            ("limit", AiError::Limit),
            ("timeout", AiError::Timeout),
        ] {
            config.model = model.into();
            assert_eq!(svc.test(config.clone()).await, Err(expected));
        }
        assert_eq!(svc.settings(), initial);
        config.cli_path.push_str("-missing");
        assert_eq!(svc.test(config).await, Err(AiError::CliNotFound));
    }

    #[tokio::test]
    async fn cancel_and_settings_changes_stop_the_cli_and_release_the_request_slot() {
        let dir = tempfile::tempdir().unwrap();
        let svc = AiService::open(dir.path());
        let marker = dir.path().join("started");
        let cfg = fixture(
            dir.path(),
            AiProvider::Codex,
            r#"
cat >/dev/null
echo $$ > "$(dirname "$0")/started"
exec sleep 10
"#,
        );
        let saved = svc.save(cfg.clone()).unwrap();
        for change in [false, true] {
            let pending = svc.generate("id".into(), saved.revision.clone(), "ask".into(), None);
            let interrupt = async {
                for _ in 0..200 {
                    if marker.exists() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(marker.exists());
                if change {
                    svc.save(cfg.clone()).unwrap();
                } else {
                    svc.cancel("id").unwrap();
                }
            };
            let (result, _) = tokio::join!(pending, interrupt);
            assert_eq!(
                result,
                Err(if change {
                    AiError::Changed
                } else {
                    AiError::Cancelled
                })
            );
            let pid = fs::read_to_string(&marker).unwrap().trim().parse().unwrap();
            let pid = rustix::process::Pid::from_raw(pid).unwrap();
            for _ in 0..100 {
                if rustix::process::test_kill_process(pid).is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(rustix::process::test_kill_process(pid).is_err());
            fs::remove_file(&marker).unwrap();
        }
    }
}
