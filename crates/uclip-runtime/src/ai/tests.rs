use super::*;
use std::{
    io::{BufRead, BufReader},
    net::{TcpListener, TcpStream},
    sync::{mpsc, Arc},
    thread,
};
use tempfile::TempDir;

#[derive(Debug)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

enum MockBehavior {
    Respond {
        status: u16,
        extra_headers: Vec<(String, String)>,
        body: String,
    },
    DelayRespond {
        delay: Duration,
        status: u16,
        body: String,
    },
    HoldUntilRelease {
        started: oneshot::Sender<()>,
        release: mpsc::Receiver<()>,
        body: String,
    },
    OversizedStream {
        chunk: String,
        repeats: usize,
    },
}

struct MockServer {
    base_url: String,
    requests: mpsc::Receiver<RecordedRequest>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn spawn(behavior: MockBehavior) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let (req_tx, req_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        thread::sleep(Duration::from_millis(5))
                    }
                    _ => return,
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            if let Some(recorded) = read_http_request(&mut stream) {
                let _ = req_tx.send(recorded);
            }
            match behavior {
                MockBehavior::Respond {
                    status,
                    extra_headers,
                    body,
                } => {
                    write_http_response(&mut stream, status, &extra_headers, &body);
                }
                MockBehavior::DelayRespond {
                    delay,
                    status,
                    body,
                } => {
                    thread::sleep(delay);
                    write_http_response(&mut stream, status, &[], &body);
                }
                MockBehavior::HoldUntilRelease {
                    started,
                    release,
                    body,
                } => {
                    let _ = started.send(());
                    let _ = release.recv_timeout(Duration::from_secs(5));
                    write_http_response(&mut stream, 200, &[], &body);
                }
                MockBehavior::OversizedStream { chunk, repeats } => {
                    let header = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(header.as_bytes());
                    for _ in 0..repeats {
                        if stream.write_all(chunk.as_bytes()).is_err() {
                            break;
                        }
                    }
                    let _ = stream.flush();
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            requests: req_rx,
            handle: Some(handle),
        }
    }

    fn recv_request(&self) -> RecordedRequest {
        self.requests
            .recv_timeout(Duration::from_secs(2))
            .expect("expected request")
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();

    let mut headers = Vec::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            let name = name.trim().to_owned();
            let value = value.trim().to_owned();
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.parse().unwrap_or(0);
            }
            headers.push((name, value));
        }
    }

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).ok()?;
    }

    Some(RecordedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn write_http_response(
    stream: &mut TcpStream,
    status: u16,
    extra_headers: &[(String, String)],
    body: &str,
) {
    let reason = match status {
        200 => "OK",
        302 => "Found",
        401 => "Unauthorized",
        403 => "Forbidden",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Error",
    };
    let mut response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
    for (name, value) in extra_headers {
        response.push_str(&format!("{name}: {value}\r\n"));
    }
    response.push_str("\r\n");
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn service_is_send_sync_and_open_handles_missing_or_corrupt_file() {
    assert_send_sync::<AiService>();

    let dir = TempDir::new().expect("temp dir");
    let missing_dir = dir.path().join("does-not-exist");
    let svc = AiService::open(&missing_dir);
    let settings = svc.settings();
    assert!(!settings.enabled);
    assert_eq!(settings.provider, AiProvider::Openai);
    assert_eq!(settings.base_url, DEFAULT_OPENAI_BASE_URL);
    assert!(settings.model.is_empty());
    assert!(!settings.has_key);
    assert!(Uuid::parse_str(&settings.revision).is_ok());

    fs::write(dir.path().join(CONFIG_FILE_NAME), b"{broken json").expect("write corrupt");
    let svc_corrupt = AiService::open(dir.path());
    assert!(!svc_corrupt.settings().enabled);
    assert_eq!(svc_corrupt.settings().base_url, DEFAULT_OPENAI_BASE_URL);

    // Unsafe URL written manually to disk must be rejected on load.
    fs::write(
            dir.path().join(CONFIG_FILE_NAME),
            br#"{"enabled":true,"provider":"ollama","baseUrl":"https://example.com","model":"qwen3:4b"}"#,
        )
        .expect("write tampered");
    let svc_tampered = AiService::open(dir.path());
    assert!(!svc_tampered.settings().enabled);
    assert_eq!(svc_tampered.settings().provider, AiProvider::Openai);
}

#[test]
fn serde_contracts_match_camel_case_schema() {
    assert_eq!(
        serde_json::to_string(&AiError::Disabled).unwrap(),
        "\"disabled\""
    );
    assert_eq!(
        serde_json::to_string(&AiError::Truncated).unwrap(),
        "\"truncated\""
    );
    assert_eq!(
        serde_json::to_string(&AiError::Clipboard).unwrap(),
        "\"clipboard\""
    );

    let settings = AiSettings {
        enabled: true,
        provider: AiProvider::Ollama,
        base_url: DEFAULT_OLLAMA_BASE_URL.to_owned(),
        model: "qwen3:4b".to_owned(),
        has_key: false,
        revision: "rev-1".to_owned(),
    };
    let json = serde_json::to_value(&settings).unwrap();
    assert_eq!(
        json,
        serde_json::json!({
            "enabled": true,
            "provider": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "qwen3:4b",
            "hasKey": false,
            "revision": "rev-1",
        })
    );

    let parsed: AiConfig = serde_json::from_str(
            r#"{"enabled":true,"provider":"openai","baseUrl":"https://api.openai.com/v1","model":"gpt-4o-mini","apiKey":null}"#,
        )
        .unwrap();
    assert!(parsed.enabled);
    assert_eq!(parsed.provider, AiProvider::Openai);
    assert_eq!(parsed.api_key, None);
    assert!(!format!("{parsed:?}").contains("sk-"));
}

#[test]
fn url_validation_enforces_https_loopback_and_rejects_unsafe_components() {
    assert_eq!(
        normalize_base_url(AiProvider::Openai, "").unwrap(),
        DEFAULT_OPENAI_BASE_URL
    );
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "").unwrap(),
        DEFAULT_OLLAMA_BASE_URL
    );
    assert_eq!(
        normalize_base_url(AiProvider::Openai, "https://API.OPENAI.COM/v1/").unwrap(),
        "https://api.openai.com/v1"
    );
    assert_eq!(
        normalize_base_url(AiProvider::Openai, "http://127.0.0.1:8080/v1/").unwrap(),
        "http://127.0.0.1:8080/v1"
    );
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "http://localhost:11434/").unwrap(),
        "http://localhost:11434"
    );
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "http://[::1]:11434").unwrap(),
        "http://[::1]:11434"
    );
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "https://127.0.0.1:11434").unwrap(),
        "https://127.0.0.1:11434"
    );

    // Non-loopback HTTP rejected for OpenAI.
    assert_eq!(
        normalize_base_url(AiProvider::Openai, "http://api.openai.com/v1"),
        Err(AiError::Config)
    );
    assert_eq!(
        normalize_base_url(AiProvider::Openai, "http://0.0.0.0:8080/v1"),
        Err(AiError::Config)
    );
    // Non-loopback HTTPS rejected for Ollama.
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "https://ollama.example.com"),
        Err(AiError::Config)
    );
    assert_eq!(
        normalize_base_url(AiProvider::Ollama, "http://192.168.1.5:11434"),
        Err(AiError::Config)
    );
    // Userinfo, query, fragment, bad scheme rejected.
    for bad in [
        "https://user:pass@api.openai.com/v1",
        "https://user@api.openai.com/v1",
        "https://@api.openai.com/v1",
        "https://api.openai.com/v1?x=1",
        "https://api.openai.com/v1?",
        "https://api.openai.com/v1#frag",
        "https://api.openai.com/v1#",
        "ftp://127.0.0.1:11434",
        "https://api.openai.com:0/v1",
    ] {
        assert_eq!(
            normalize_base_url(AiProvider::Openai, bad),
            Err(AiError::Config),
            "expected Config error for {bad}"
        );
    }
}

#[test]
fn save_persists_without_key_rotates_revision_and_scopes_key_reuse() {
    let dir = TempDir::new().expect("temp dir");
    let svc = AiService::open(dir.path());
    let initial_rev = svc.settings().revision;

    // OpenAI enabled without key -> Key error.
    let err = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            api_key: None,
        })
        .unwrap_err();
    assert_eq!(err, AiError::Key);
    assert_eq!(svc.settings().revision, initial_rev);

    // Save OpenAI with key.
    let saved1 = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: "https://api.openai.com/v1/".to_owned(),
            model: "gpt-4o-mini".to_owned(),
            api_key: Some("sk-secret-value".to_owned()),
        })
        .unwrap();
    assert!(saved1.enabled);
    assert!(saved1.has_key);
    assert_eq!(saved1.base_url, "https://api.openai.com/v1");
    assert_ne!(saved1.revision, initial_rev);

    // Disk file must never contain API key.
    let on_disk = fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
    assert!(!on_disk.contains("sk-secret-value"));
    assert!(!on_disk.contains("apiKey"));

    // Reopen from disk: config is loaded, key is not persisted.
    let reopened = AiService::open(dir.path());
    assert!(reopened.settings().enabled);
    assert!(!reopened.settings().has_key);
    assert_eq!(reopened.settings().model, "gpt-4o-mini");

    // apiKey: None on SAME endpoint reuses existing key.
    let saved2 = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4.1-mini".to_owned(),
            api_key: None,
        })
        .unwrap();
    assert!(saved2.has_key);
    assert_eq!(saved2.model, "gpt-4.1-mini");
    assert_ne!(saved2.revision, saved1.revision);

    // apiKey: None on DIFFERENT endpoint is rejected and preserves previous state.
    let err = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: "https://other.example.com/v1".to_owned(),
            model: "gpt-4.1-mini".to_owned(),
            api_key: None,
        })
        .unwrap_err();
    assert_eq!(err, AiError::Key);
    assert_eq!(svc.settings().revision, saved2.revision);
    assert!(svc.settings().has_key);

    // Disabling clears key in memory.
    let disabled = svc
        .save(AiConfig {
            enabled: false,
            provider: AiProvider::Openai,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4.1-mini".to_owned(),
            api_key: Some("sk-should-not-keep".to_owned()),
        })
        .unwrap();
    assert!(!disabled.enabled);
    assert!(!disabled.has_key);
    assert_ne!(disabled.revision, saved2.revision);

    // Re-enabling with apiKey: None must now fail because disabling cleared the key.
    let err = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: "https://api.openai.com/v1".to_owned(),
            model: "gpt-4.1-mini".to_owned(),
            api_key: None,
        })
        .unwrap_err();
    assert_eq!(err, AiError::Key);
}

#[tokio::test]
async fn openai_test_and_generate_work_without_mutating_saved_config() {
    let dir = TempDir::new().expect("temp dir");
    let svc = AiService::open(dir.path());
    let initial = svc.settings();

    let server = MockServer::spawn(MockBehavior::Respond {
            status: 200,
            extra_headers: vec![],
            body: r#"{"choices":[{"message":{"role":"assistant","content":"OK"},"finish_reason":"stop"}]}"#
                .to_owned(),
        });

    // test() works even when enabled=false and does not alter saved settings.
    svc.test(AiConfig {
        enabled: false,
        provider: AiProvider::Openai,
        base_url: format!("{}/v1/", server.base_url),
        model: "gpt-4o-mini".to_owned(),
        api_key: Some("sk-test-key".to_owned()),
    })
    .await
    .unwrap();

    let recorded = server.recv_request();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/chat/completions");
    assert_eq!(recorded.header("authorization"), Some("Bearer sk-test-key"));
    let req_json: Value = serde_json::from_str(&recorded.body).unwrap();
    assert_eq!(req_json["stream"], Value::Bool(false));
    assert_eq!(req_json["model"], Value::String("gpt-4o-mini".to_owned()));
    assert_eq!(req_json["tools"], tools::definitions());
    assert_eq!(svc.settings(), initial);

    // Now save and run generate() with isolated clip text.
    let gen_server = MockServer::spawn(MockBehavior::Respond {
            status: 200,
            extra_headers: vec![],
            body: r#"{"choices":[{"message":{"role":"assistant","content":"你好，世界"},"finish_reason":"stop"}]}"#
                .to_owned(),
        });
    let saved = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Openai,
            base_url: format!("{}/v1", gen_server.base_url),
            model: "gpt-4o-mini".to_owned(),
            api_key: Some("sk-live-key".to_owned()),
        })
        .unwrap();

    // Wrong revision must fail with Changed.
    let err = svc
        .generate(
            "req-stale".to_owned(),
            "wrong-rev".to_owned(),
            "Translate to Chinese".to_owned(),
            Some("Hello, world".to_owned()),
        )
        .await
        .unwrap_err();
    assert_eq!(err, AiError::Changed);

    let output = svc
        .generate(
            "req-1".to_owned(),
            saved.revision.clone(),
            "Translate to Chinese".to_owned(),
            Some("Hello, world".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(output, Reply::Text("你好，世界".into()));

    let gen_req = gen_server.recv_request();
    assert_eq!(gen_req.path, "/v1/chat/completions");
    assert_eq!(gen_req.header("authorization"), Some("Bearer sk-live-key"));
    let gen_json: Value = serde_json::from_str(&gen_req.body).unwrap();
    let messages = gen_json["messages"].as_array().unwrap();
    assert_eq!(gen_json["tools"], tools::definitions());
    assert_eq!(messages.len(), 2);
    let user_msg = messages[1]["content"].as_str().unwrap();
    assert!(user_msg.contains("Translate to Chinese"));
    assert!(user_msg.contains("Hello, world"));
    assert!(user_msg.contains("<clip_data_"));
}

#[tokio::test]
async fn ollama_generate_uses_api_chat_without_auth_header() {
    let dir = TempDir::new().expect("temp dir");
    let svc = AiService::open(dir.path());

    let server = MockServer::spawn(MockBehavior::Respond {
            status: 200,
            extra_headers: vec![],
            body: r#"{"message":{"role":"assistant","content":"Local answer"},"done":true,"done_reason":"stop"}"#
                .to_owned(),
        });

    let saved = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Ollama,
            base_url: server.base_url.clone(),
            model: "qwen3:4b".to_owned(),
            api_key: None,
        })
        .unwrap();
    assert!(!saved.has_key);

    let output = svc
        .generate(
            "req-ollama".to_owned(),
            saved.revision,
            "Summarize".to_owned(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(output, Reply::Text("Local answer".into()));

    let recorded = server.recv_request();
    assert_eq!(recorded.path, "/api/chat");
    assert_eq!(recorded.header("authorization"), None);
    let req_json: Value = serde_json::from_str(&recorded.body).unwrap();
    assert_eq!(req_json["stream"], Value::Bool(false));
    assert_eq!(req_json["model"], Value::String("qwen3:4b".to_owned()));
}

#[tokio::test]
async fn error_classification_covers_auth_rate_redirect_empty_refusal_truncated_limit_timeout() {
    let dir = TempDir::new().expect("temp dir");
    let limits = TransportLimits {
        connect_timeout: Duration::from_millis(300),
        request_timeout: Duration::from_millis(150),
        test_timeout: Duration::from_millis(150),
        max_response_bytes: 256,
    };
    let svc = AiService::open_with_limits(dir.path(), limits);

    // Input size limit.
    let dummy = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Ollama,
            base_url: DEFAULT_OLLAMA_BASE_URL.to_owned(),
            model: "qwen3:4b".to_owned(),
            api_key: None,
        })
        .unwrap();
    let err = svc
        .generate(
            "req-big".to_owned(),
            dummy.revision,
            "ok".to_owned(),
            Some("a".repeat(MAX_TEXT_BYTES + 1)),
        )
        .await
        .unwrap_err();
    assert_eq!(err, AiError::Limit);

    let openai = AiProvider::Openai;
    let ollama = AiProvider::Ollama;
    let response = |status, body: &str| MockBehavior::Respond {
        status,
        body: body.to_owned(),
        extra_headers: vec![],
    };
    for (provider, behavior, expected) in [
        (openai, response(401, "unauthorized"), AiError::Auth),
        (openai, response(429, "rate limited"), AiError::Rate),
        (
            openai,
            MockBehavior::Respond {
                status: 302,
                extra_headers: vec![("Location".into(), "http://127.0.0.1/".into())],
                body: String::new(),
            },
            AiError::Network,
        ),
        (
            openai,
            response(
                200,
                r#"{"choices":[{"message":{"content":"   "},"finish_reason":"stop"}]}"#,
            ),
            AiError::Response,
        ),
        (
            openai,
            response(
                200,
                r#"{"choices":[{"message":{"content":null,"refusal":"I cannot assist"},"finish_reason":"stop"}]}"#,
            ),
            AiError::Response,
        ),
        (
            openai,
            response(
                200,
                r#"{"choices":[{"message":{"content":"partial"},"finish_reason":"length"}]}"#,
            ),
            AiError::Truncated,
        ),
        (
            ollama,
            response(
                200,
                r#"{"message":{"content":"partial"},"done":true,"done_reason":"length"}"#,
            ),
            AiError::Truncated,
        ),
        (
            ollama,
            MockBehavior::OversizedStream {
                chunk: "x".repeat(128),
                repeats: 8,
            },
            AiError::Limit,
        ),
        (
            ollama,
            MockBehavior::DelayRespond {
                delay: Duration::from_millis(500),
                status: 200,
                body: String::new(),
            },
            AiError::Timeout,
        ),
    ] {
        let server = MockServer::spawn(behavior);
        let rev = svc
            .save(AiConfig {
                enabled: true,
                provider,
                base_url: server.base_url.clone(),
                model: "test".into(),
                api_key: Some("test-key".into()),
            })
            .unwrap()
            .revision;
        assert_eq!(
            svc.generate("r".into(), rev, "hi".into(), None).await,
            Err(expected)
        );
    }
}

#[tokio::test]
async fn generate_prevents_concurrency_and_supports_true_cancellation() {
    let dir = TempDir::new().expect("temp dir");
    let svc = Arc::new(AiService::open(dir.path()));

    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let server = MockServer::spawn(MockBehavior::HoldUntilRelease {
        started: started_tx,
        release: release_rx,
        body:
            r#"{"message":{"role":"assistant","content":"done"},"done":true,"done_reason":"stop"}"#
                .to_owned(),
    });

    let saved = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Ollama,
            base_url: server.base_url.clone(),
            model: "qwen3:4b".to_owned(),
            api_key: None,
        })
        .unwrap();

    let svc_clone = Arc::clone(&svc);
    let rev_clone = saved.revision.clone();
    let handle = tokio::spawn(async move {
        svc_clone
            .generate("req-active".to_owned(), rev_clone, "hello".to_owned(), None)
            .await
    });

    tokio::time::timeout(Duration::from_secs(5), started_rx)
        .await
        .unwrap()
        .expect("server received request");

    // Concurrent generation must fail with Busy.
    let busy = svc
        .generate(
            "req-second".to_owned(),
            saved.revision.clone(),
            "another".to_owned(),
            None,
        )
        .await
        .unwrap_err();
    assert_eq!(busy, AiError::Busy);

    // Cancelling a different request_id must not cancel the active one.
    svc.cancel("req-other").unwrap();
    assert!(!handle.is_finished());

    // Cancelling the active request_id cancels immediately before server releases.
    svc.cancel("req-active").unwrap();
    let cancelled = handle.await.unwrap().unwrap_err();
    assert_eq!(cancelled, AiError::Cancelled);

    // Release server thread cleanly.
    let _ = release_tx.send(());

    // After cancellation, slot is freed for subsequent requests.
    let next_server = MockServer::spawn(MockBehavior::Respond {
            status: 200,
            extra_headers: vec![],
            body: r#"{"message":{"role":"assistant","content":"recovered"},"done":true,"done_reason":"stop"}"#
                .to_owned(),
        });
    let saved2 = svc
        .save(AiConfig {
            enabled: true,
            provider: AiProvider::Ollama,
            base_url: next_server.base_url.clone(),
            model: "qwen3:4b".to_owned(),
            api_key: None,
        })
        .unwrap();
    let res = svc
        .generate(
            "req-next".to_owned(),
            saved2.revision,
            "hi".to_owned(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(res, Reply::Text("recovered".into()));
}

#[tokio::test]
async fn cancellation_and_config_change_prevent_sending_an_attachment_being_loaded() {
    let dir = TempDir::new().unwrap();
    let service = AiService::open(dir.path());
    let config = AiConfig {
        enabled: true,
        provider: AiProvider::Ollama,
        base_url: DEFAULT_OLLAMA_BASE_URL.into(),
        model: "fixture".into(),
        api_key: None,
    };
    for reason in [AiError::Cancelled, AiError::Changed] {
        let revision = service.save(config.clone()).unwrap().revision;
        let (started, loading) = oneshot::channel();
        let run = service.generate_with("test".into(), revision, "test".into(), async {
            started.send(()).unwrap();
            std::future::pending().await
        });
        let interrupt = async {
            loading.await.unwrap();
            if reason == AiError::Changed {
                service.save(config.clone()).unwrap();
            } else {
                service.cancel("test").unwrap();
            }
        };
        let (result, ()) = tokio::join!(run, interrupt);
        assert_eq!(result, Err(reason));
        assert!(service.client.get().is_none());
    }
}

#[test]
fn only_native_tool_calls_can_request_history_access() {
    let openai = br#"{"choices":[{"finish_reason":"tool_calls","message":{"tool_calls":[{"type":"function","function":{"name":"trash_history","arguments":"{\"kind\":\"text\"}"}}]}}]}"#;
    assert!(matches!(parse_openai_response(openai), Ok(Reply::Trash(_))));
    let ollama = br#"{"done":true,"message":{"tool_calls":[{"function":{"name":"search_history","arguments":{"query":"find me"}}}]}}"#;
    assert!(matches!(
        parse_ollama_response(ollama),
        Ok(Reply::Search(_))
    ));
    let text = br#"{"choices":[{"finish_reason":"stop","message":{"content":"{\"name\":\"trash_history\"}"}}]}"#;
    assert!(matches!(parse_openai_response(text), Ok(Reply::Text(_))));
    let partial = br#"{"done":false,"message":{"tool_calls":[{"function":{"name":"trash_history","arguments":{"kind":"text"}}}]}}"#;
    assert_eq!(parse_ollama_response(partial), Err(AiError::Truncated));
}
