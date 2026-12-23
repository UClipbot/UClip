//! One private Codex app-server per service, with a fresh ephemeral thread per request.
//! A checked-out server belongs to the request future. Dropping that future terminates
//! its process tree, including on cancellation, timeout and settings changes.
#[cfg(test)]
mod tests;
mod text;
use super::{process, AiError, ChatMode, ModelOptions};
use crate::ai::{lock_unpoisoned, StreamEvent, StreamSink};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
    time::timeout,
};

const IDLE: Duration = Duration::from_secs(300);
const MAX_FRAME: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(in crate::ai) struct ServerPool(Arc<Mutex<Idle>>);

#[derive(Default)]
struct Idle {
    generation: u64,
    server: Option<Server>,
}

impl ServerPool {
    pub(in crate::ai) fn clear(&self) {
        let mut idle = lock_unpoisoned(&self.0);
        idle.generation += 1;
        idle.server = None;
    }

    pub(super) async fn prepare<'a>(
        &'a self,
        launch: &process::Launch,
        options: &ModelOptions,
        cwd: &Path,
    ) -> Option<Session<'a>> {
        let (generation, cached) = {
            let mut idle = lock_unpoisoned(&self.0);
            idle.generation += 1;
            (idle.generation, idle.server.take())
        };
        let mut server = match cached
            .filter(|s| s.launch == *launch)
            .and_then(|mut s| matches!(s.process.child.try_wait(), Ok(None)).then_some(s))
        {
            Some(server) => server,
            _ => Server::start(launch).await.ok()?,
        };
        let thread = server.new_thread(options, cwd).await.ok()?;
        Some(Session {
            pool: self,
            generation,
            server,
            thread,
            cwd: cwd.to_owned(),
        })
    }

    fn put(&self, server: Server, generation: u64) {
        let mut idle = lock_unpoisoned(&self.0);
        if idle.generation != generation {
            return;
        }
        idle.server = Some(server);
        let weak = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            if let Some(pool) = weak.upgrade() {
                let mut idle = lock_unpoisoned(&pool);
                if idle.generation == generation {
                    idle.server = None;
                }
            }
        });
    }
}

struct Server {
    process: process::Process,
    _root: tempfile::TempDir,
    launch: process::Launch,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    next_id: u64,
    models: Vec<Value>,
}

impl Server {
    async fn start(launch: &process::Launch) -> Result<Self, AiError> {
        let root = tempfile::Builder::new()
            .prefix("uclip-codex-")
            .tempdir()
            .map_err(|_| AiError::Storage)?;
        let mut process = process::start_server(launch, root.path())?;
        let mut server = Self {
            input: process.child.stdin.take().ok_or(AiError::CliFailed)?,
            output: BufReader::new(process.child.stdout.take().ok_or(AiError::CliFailed)?),
            process,
            _root: root,
            launch: launch.clone(),
            next_id: 0,
            models: Vec::new(),
        };
        let client = json!({
            "clientInfo": {"name":"uclip", "title":"UClip", "version":env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi":false}
        });
        timeout(Duration::from_secs(6), server.call("initialize", client))
            .await
            .map_err(|_| AiError::Timeout)??;
        server
            .send(json!({"method":"initialized","params":{}}))
            .await?;
        let mut models = server.call("model/list", json!({})).await?;
        server.models = models["data"]
            .as_array_mut()
            .map(std::mem::take)
            .ok_or(AiError::Response)?;
        Ok(server)
    }

    async fn new_thread(&mut self, options: &ModelOptions, cwd: &Path) -> Result<String, AiError> {
        // app-server merges tables. An empty mcp_servers table would keep user servers.
        // Read names only and explicitly deactivate every configured server on this thread.
        let config = self
            .call("config/read", json!({"cwd":cwd,"includeLayers":false}))
            .await?;
        let config = config["config"].as_object().ok_or(AiError::Response)?;
        // Preserve exec's isolated instructions if the interactive profile
        // injects extra context or routes requests through a custom endpoint.
        if [
            "developer_instructions",
            "instructions",
            "model_instructions_file",
            "openai_base_url",
        ]
        .iter()
        .any(|key| config.get(*key).is_some_and(|v| !v.is_null()))
            || config
                .get("chatgpt_base_url")
                .and_then(Value::as_str)
                .is_some_and(|url| url.trim_end_matches('/') != "https://chatgpt.com/backend-api")
        {
            return Err(AiError::Config);
        }
        let mut disabled = serde_json::Map::new();
        if let Some(servers) = config.get("mcp_servers").filter(|v| !v.is_null()) {
            for name in servers.as_object().ok_or(AiError::Response)?.keys() {
                disabled.insert(name.clone(), json!({"enabled":false}));
            }
        }
        // Use catalog defaults instead of silently inheriting the user's interactive model/effort.
        let model = self
            .models
            .iter()
            .find(|m| {
                if options.model.is_empty() {
                    m["isDefault"] == true
                } else {
                    m["id"] == options.model || m["model"] == options.model
                }
            })
            .ok_or(AiError::Config)?;
        let name = model["id"].as_str().ok_or(AiError::Response)?;
        let effort = options
            .reasoning_effort
            .as_deref()
            .or_else(|| model["defaultReasoningEffort"].as_str())
            .ok_or(AiError::Response)?;
        let result = self
            .call(
                "thread/start",
                json!({
                    "cwd":cwd, "approvalPolicy":"never", "sandbox":"read-only", "ephemeral":true,
                    "modelProvider":"openai", "model":name,
                    "config":{"model_reasoning_effort":effort, "mcp_servers":disabled,
                        "notify":[], "web_search":"disabled", "project_doc_max_bytes":0}
                }),
            )
            .await?;
        if result["thread"]["ephemeral"] != true
            || result["sandbox"]["type"] != "readOnly"
            || result["approvalPolicy"] != "never"
            || result["modelProvider"] != "openai"
            || result["instructionSources"]
                .as_array()
                .is_some_and(|s| !s.is_empty())
        {
            return Err(AiError::Config);
        }
        string(&result["thread"]["id"])
    }

    async fn send(&mut self, message: Value) -> Result<(), AiError> {
        let mut buf = serde_json::to_vec(&message).map_err(|_| AiError::Config)?;
        buf.push(b'\n');
        self.input
            .write_all(&buf)
            .await
            .map_err(|_| AiError::CliFailed)
    }

    async fn read(&mut self) -> Result<Value, AiError> {
        let mut line = Vec::new();
        (&mut self.output)
            .take(MAX_FRAME as u64 + 1)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|_| AiError::CliFailed)?;
        if line.len() > MAX_FRAME {
            return Err(AiError::Limit);
        }
        if line.last() != Some(&b'\n') {
            return Err(AiError::Truncated);
        }
        let frame: Value = serde_json::from_slice(&line).map_err(|_| AiError::Response)?;
        // UClip never grants capabilities or answers server-initiated RPC requests.
        if frame.get("id").is_some() && frame.get("method").is_some() {
            return Err(AiError::CliFailed);
        }
        Ok(frame)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, AiError> {
        self.next_id += 1;
        self.send(json!({"method":method,"id":self.next_id,"params":params}))
            .await?;
        loop {
            let mut frame = self.read().await?;
            if frame.get("method").is_some() {
                continue;
            }
            if frame["id"] != self.next_id || frame.get("error").is_some() {
                return Err(AiError::CliFailed);
            }
            return frame
                .get_mut("result")
                .map(Value::take)
                .ok_or(AiError::Response);
        }
    }
}

fn string(value: &Value) -> Result<String, AiError> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(AiError::Response)
}

pub(super) struct Session<'a> {
    pool: &'a ServerPool,
    generation: u64,
    server: Server,
    thread: String,
    cwd: PathBuf,
}

impl Session<'_> {
    pub(super) async fn run(
        mut self,
        input: &str,
        images: usize,
        mode: ChatMode,
        limit: usize,
        preview: Option<StreamSink<'_>>,
    ) -> Result<String, AiError> {
        let mut items = vec![json!({"type":"text","text":input,"text_elements":[]})];
        items.extend(
            (0..images).map(
                |i| json!({"type":"localImage","path":self.cwd.join(format!("image-{i}.png"))}),
            ),
        );
        let started = self
            .server
            .call("turn/start", json!({"threadId":self.thread,"input":items}))
            .await?;
        let turn = string(&started["turn"]["id"])?;
        if let Some(send) = preview {
            send(StreamEvent::Stage("started"));
        }
        let mut output = Answer::default();
        loop {
            let event = self.server.read().await?;
            if let Some(text) = output.consume(&event, &self.thread, &turn, mode, limit, preview)? {
                // Only cache a server that acknowledged the end of the subscription.
                let unsubscribe = self
                    .server
                    .call("thread/unsubscribe", json!({"threadId":self.thread}));
                if let Ok(Ok(result)) = timeout(Duration::from_millis(300), unsubscribe).await {
                    if matches!(
                        result["status"].as_str(),
                        Some("unsubscribed" | "notLoaded" | "notSubscribed")
                    ) {
                        self.pool.put(self.server, self.generation);
                    }
                }
                return Ok(text);
            }
        }
    }
}

#[derive(Default)]
struct Answer {
    summary_bytes: usize,
    streaming: Option<String>,
    decoder: text::TextStream,
    bytes: usize,
    final_text: Option<String>,
}

impl Answer {
    fn consume(
        &mut self,
        event: &Value,
        thread: &str,
        turn: &str,
        mode: ChatMode,
        limit: usize,
        preview: Option<StreamSink<'_>>,
    ) -> Result<Option<String>, AiError> {
        let p = &event["params"];
        if p["threadId"] != thread {
            return Ok(None);
        }
        let method = event["method"].as_str().unwrap_or_default();
        if method == "turn/completed" && p["turn"]["id"] == turn {
            return match p["turn"]["status"].as_str() {
                Some("completed") if p["turn"]["error"].is_null() && self.streaming.is_none() => {
                    self.final_text.take().map(Some).ok_or(AiError::Truncated)
                }
                Some("interrupted") => Err(AiError::Cancelled),
                _ => Err(AiError::CliFailed),
            };
        }
        if p["turnId"] != turn {
            return Ok(None);
        }
        let item = &p["item"];
        match method {
            "item/started" if item["type"] == "reasoning" => {
                if let Some(send) = preview {
                    send(StreamEvent::Stage("thinking"));
                }
            }
            // Only the provider's public summary is displayable. Never surface raw
            // reasoning, encrypted items, tool arguments or arbitrary RPC payloads.
            "item/reasoning/summaryTextDelta" | "item/reasoning/summaryPartAdded" => {
                let part = if method.ends_with("PartAdded") {
                    if self.summary_bytes == 0 {
                        ""
                    } else {
                        "\n\n"
                    }
                } else {
                    p["delta"].as_str().unwrap_or_default()
                };
                let remaining = 32_000usize.saturating_sub(self.summary_bytes);
                let part = &part[..part.floor_char_boundary(remaining)];
                if let Some(send) = preview.filter(|_| !part.is_empty()) {
                    self.summary_bytes += part.len();
                    send(StreamEvent::Summary(part));
                }
            }
            "item/started" | "item/completed" => match item["type"].as_str() {
                Some("agentMessage")
                    if matches!(item["phase"].as_str(), None | Some("final_answer")) =>
                {
                    let id = string(&item["id"])?;
                    if method == "item/started" {
                        if self.streaming.is_some() || self.final_text.is_some() {
                            return Err(AiError::Response);
                        }
                        self.streaming = Some(id);
                        self.decoder = text::TextStream::default();
                    } else {
                        if self
                            .streaming
                            .as_ref()
                            .is_some_and(|current| current != &id)
                        {
                            return Ok(None);
                        }
                        let text = string(&item["text"])?;
                        if text.len() > limit {
                            return Err(AiError::Limit);
                        }
                        self.final_text = Some(text);
                        self.streaming = None;
                    }
                }
                Some("agentMessage" | "userMessage" | "reasoning" | "plan") => {}
                _ => return Err(AiError::CliFailed),
            },
            "item/agentMessage/delta"
                if self.streaming.is_some()
                    && self.streaming.as_deref() == p["itemId"].as_str() =>
            {
                let delta = p["delta"].as_str().ok_or(AiError::Response)?;
                self.bytes += delta.len();
                if self.bytes > limit {
                    return Err(AiError::Limit);
                }
                if let Some(send) = preview {
                    match mode {
                        ChatMode::PlainText => send(StreamEvent::Delta(delta)),
                        ChatMode::WithTools => {
                            let part = self.decoder.feed(delta);
                            if !part.is_empty() {
                                send(StreamEvent::Delta(&part));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        Ok(None)
    }
}
