//! A single Agent Client Protocol turn over stdio. We offer no filesystem,
//! terminal or MCP capabilities, and decline permission requests.
use super::AiError;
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

fn model_selector(session: &Value) -> Option<&Value> {
    session["configOptions"].as_array()?.iter().find(|option| {
        option["type"] == "select" && (option["category"] == "model" || option["id"] == "model")
    })
}

pub(super) async fn prompt(
    child: &mut Child,
    cwd: &Path,
    model: &str,
    input: &str,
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
                "protocolVersion":1, "clientCapabilities":{},
                "clientInfo":{"name":"uclip", "version":env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
    if info["protocolVersion"] != 1 {
        return Err(AiError::Response);
    }
    let session = client
        .call(
            "session/new",
            json!({"cwd": cwd.to_str().ok_or(AiError::Config)?, "mcpServers":[]}),
        )
        .await?;
    let id = session["sessionId"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or(AiError::Response)?;
    if !model.is_empty() {
        if let Some(option) = model_selector(&session) {
            if option["currentValue"] != model {
                let updated = client
                    .call(
                        "session/set_config_option",
                        json!({
                            "sessionId":id,"configId":option["id"],"value":model
                        }),
                    )
                    .await?;
                if model_selector(&updated).is_none_or(|o| o["currentValue"] != model) {
                    return Err(AiError::Config);
                }
            }
        } else if session["models"]["currentModelId"] != model {
            client
                .call("session/set_model", json!({"sessionId":id,"modelId":model}))
                .await?;
        }
    }
    let result = client
        .call(
            "session/prompt",
            json!({
                "sessionId":id,"prompt":[{"type":"text","text":input}]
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
