//! A single Agent Client Protocol turn over stdio. We offer no filesystem,
//! terminal or MCP capabilities, and decline permission requests.
use super::{AiError, AiProvider, ModelOptions};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::path::Path;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Take},
    process::{Child, ChildStdin, ChildStdout},
};

struct Session {
    stdin: ChildStdin,
    stdout: BufReader<Take<ChildStdout>>,
    request_id: u32,
    text: String,
}

impl Session {
    async fn send(&mut self, message: Value) -> Result<(), AiError> {
        let mut bytes = message.to_string().into_bytes();
        bytes.push(b'\n');
        self.stdin
            .write_all(&bytes)
            .await
            .map_err(|_| AiError::CliFailed)
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, AiError> {
        self.request_id += 1;
        let id = self.request_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        let mut line = Vec::new();
        loop {
            line.clear();
            self.stdout
                .read_until(b'\n', &mut line)
                .await
                .map_err(|_| AiError::CliFailed)?;
            if self.stdout.get_ref().limit() == 0 {
                return Err(AiError::Limit);
            }
            if line.is_empty() {
                return Err(AiError::CliFailed);
            }
            let frame: Value = serde_json::from_slice(&line).map_err(|_| AiError::Response)?;
            if frame["jsonrpc"] != "2.0" {
                return Err(AiError::Response);
            }
            if let Some(request) = frame["method"].as_str() {
                if let Some(request_id) = frame.get("id") {
                    let reply = if request == "session/request_permission" {
                        json!({"jsonrpc":"2.0","id":request_id,"result":{"outcome":{"outcome":"cancelled"}}})
                    } else {
                        json!({"jsonrpc":"2.0","id":request_id,"error":{"code":-32601,"message":"Method not supported"}})
                    };
                    self.send(reply).await?;
                } else if method == "session/prompt"
                    && request == "session/update"
                    && frame["params"]["sessionId"] == params["sessionId"]
                {
                    let update = &frame["params"]["update"];
                    match update["sessionUpdate"].as_str() {
                        Some("agent_message_chunk") if update["content"]["type"] == "text" => {
                            self.text.push_str(
                                update["content"]["text"]
                                    .as_str()
                                    .ok_or(AiError::Response)?,
                            );
                        }
                        Some("tool_call") => return Err(AiError::CliFailed),
                        _ => {}
                    }
                }
                continue;
            }
            if frame["id"] != id {
                return Err(AiError::Response);
            }
            if let Some(error) = frame.get("error") {
                return Err(
                    if error["code"] == -32000 || error["data"]["category"] == "auth" {
                        AiError::Auth
                    } else {
                        AiError::CliFailed
                    },
                );
            }
            return frame.get("result").cloned().ok_or(AiError::Response);
        }
    }
}

fn selector<'a>(session: &'a Value, category: &str) -> Option<&'a Value> {
    session["configOptions"].as_array()?.iter().find(|option| {
        option["type"] == "select" && (option["category"] == category || option["id"] == category)
    })
}

pub(super) async fn prompt(
    child: &mut Child,
    provider: AiProvider,
    cwd: &Path,
    options: &ModelOptions,
    input: &str,
    images: &[Vec<u8>],
    limit: usize,
) -> Result<String, AiError> {
    let mut client = Session {
        stdin: child.stdin.take().ok_or(AiError::CliFailed)?,
        stdout: BufReader::new(
            child
                .stdout
                .take()
                .ok_or(AiError::CliFailed)?
                .take(limit as u64 + 1),
        ),
        request_id: 0,
        text: String::new(),
    };
    let info = client
        .call(
            "initialize",
            json!({
                // Keep adapter diagnostics separate from the model's text and tool JSON.
                "protocolVersion":1, "clientCapabilities":{"session":{"notices":{}}},
                "clientInfo":{"name":"uclip", "version":env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
    if info["protocolVersion"] != 1 {
        return Err(AiError::Response);
    }
    if !images.is_empty() && info["agentCapabilities"]["promptCapabilities"]["image"] != true {
        return Err(AiError::Vision);
    }
    let mut params = json!({"cwd": cwd.to_str().ok_or(AiError::Config)?, "mcpServers":[]});
    if provider == AiProvider::ClaudeCode {
        // The adapter passes these session options to the Claude Agent SDK.
        params["_meta"] = json!({
            "disableBuiltInTools": true,
            "claudeCode": { "options": {
                "tools": [], "strictMcpConfig": true, "settingSources": [],
                "settings": {"disableAllHooks": true}, "allowDangerouslySkipPermissions": false,
                "persistSession": false, "maxTurns": 1, "extraArgs": {"disable-slash-commands": null}
            }}
        });
    }
    let session = client.call("session/new", params).await?;
    let id = session["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(AiError::Response)?;
    // Set the title up front so the adapters do not send an extra prompt to generate it.
    if matches!(provider, AiProvider::Codex | AiProvider::ClaudeCode)
        && info["agentCapabilities"]["sessionCapabilities"]["title"].is_object()
    {
        client
            .call("session/set_title", json!({"sessionId":id,"title":"UClip"}))
            .await?;
    }
    // Changing the model may change the available thought levels.
    let mut config = &session;
    let mut updated;
    for (category, value) in [
        (
            "model",
            Some(options.model.as_str()).filter(|s| !s.is_empty()),
        ),
        ("thought_level", options.reasoning_effort.as_deref()),
    ] {
        let Some(value) = value else { continue };
        let Some(option) = selector(config, category) else {
            if category != "model" {
                return Err(AiError::Config);
            }
            if session["models"]["currentModelId"] != value {
                client
                    .call("session/set_model", json!({"sessionId":id,"modelId":value}))
                    .await?;
            }
            continue;
        };
        if option["currentValue"] == value {
            continue;
        }
        updated = client
            .call(
                "session/set_config_option",
                json!({
                    "sessionId":id,"configId":option["id"],"value":value
                }),
            )
            .await?;
        config = &updated;
        if selector(config, category).is_none_or(|o| o["currentValue"] != value) {
            return Err(AiError::Config);
        }
    }
    let mut prompt = vec![json!({"type":"text","text":input})];
    prompt.extend(images.iter().map(|image| {
        json!({
            "type":"image","mimeType":"image/png","data":STANDARD.encode(image)
        })
    }));
    let result = client
        .call(
            "session/prompt",
            json!({
                "sessionId":id,"prompt":prompt
            }),
        )
        .await?;
    match result["stopReason"].as_str() {
        Some("end_turn") => Ok(client.text),
        Some("cancelled") => Err(AiError::Cancelled),
        Some("max_tokens" | "max_turn_requests") => Err(AiError::Truncated),
        _ => Err(AiError::Response),
    }
}
