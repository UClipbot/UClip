//! One request per CLI process. Only the CLI handles its local credentials.
mod acp;
mod process;

use super::{tools, AiError, AiProvider, ChatMessage, ChatMode, Reply};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Child,
};

fn format_input(messages: &[ChatMessage], mode: ChatMode) -> Result<String, AiError> {
    let [system, user, followup @ ..] = messages else {
        return Err(AiError::Config);
    };
    if system.role != "system" || user.role != "user" {
        return Err(AiError::Config);
    }
    if !followup.is_empty() && (mode == ChatMode::PlainText || followup.len() % 2 != 0) {
        return Err(AiError::Config);
    }
    let mut input = format!(
        "{}\nDo not run commands, read files or use native tools.\n",
        system.content
    );
    if mode == ChatMode::WithTools {
        // Only UClip can evaluate a tool request. Never grant a CLI access to the store.
        input.push_str(&format!(
            r#"UClip will process your final reply. Return exactly one JSON object without Markdown.
For a direct answer return {{"kind":"text","text":"your answer"}}.
For a history request return {{"kind":"tool","name":"search_history","arguments":{{"kind":"image"}}}} with the appropriate name and filters.
For a clarification return {{"kind":"tool","name":"ask_user","arguments":{{"questions":[{{"title":"Which format?","options":["JSON","YAML"]}}]}}}}.
Available definitions: {}
"#,
            tools::definitions()
        ));
    }
    input.push_str("\nUser request:\n");
    input.push_str(&user.content);
    if !followup.is_empty() {
        input.push_str("\n\nClarifications:");
        for (index, pair) in followup.chunks_exact(2).enumerate() {
            let [assistant, answer] = pair else {
                return Err(AiError::Config);
            };
            if assistant.role != "assistant" || answer.role != "user" {
                return Err(AiError::Config);
            }
            let step = index + 1;
            input.push_str(&format!(
                "\n\nAssistant question {step}:\n{}\n\nUser answer {step}:\n{}",
                assistant.content, answer.content
            ));
        }
    }
    Ok(input)
}

pub(super) async fn execute(
    provider: AiProvider,
    cli_path: &str,
    model: &str,
    messages: &[ChatMessage],
    mode: ChatMode,
    timeout: Duration,
    max_response_bytes: usize,
) -> Result<Reply, AiError> {
    let input = format_input(messages, mode)?;

    let cwd = tempfile::Builder::new()
        .prefix("uclip-ai-")
        .tempdir()
        .map_err(|_| AiError::Storage)?;
    let mut process = process::spawn(provider, cli_path, model, cwd.path())?;
    let result = tokio::time::timeout(timeout, async {
        match provider {
            AiProvider::Antigravity | AiProvider::Workbuddy => {
                acp::prompt(
                    &mut process.child,
                    cwd.path(),
                    model,
                    &input,
                    max_response_bytes,
                )
                .await
            }
            _ => print(&mut process.child, provider, &input, max_response_bytes).await,
        }
    })
    .await
    .map_err(|_| AiError::Timeout)??;
    decode_reply(result, mode)
}

fn checked_text(text: String) -> Result<Reply, AiError> {
    if text.trim().is_empty() || text.contains('\0') {
        return Err(AiError::Response);
    }
    Ok(Reply::Text(text))
}

fn decode_reply(output: String, mode: ChatMode) -> Result<Reply, AiError> {
    if mode == ChatMode::PlainText {
        return checked_text(output);
    }
    #[derive(Deserialize)]
    #[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
    enum Response {
        Text {
            text: String,
        },
        Tool {
            name: String,
            arguments: serde_json::Map<String, Value>,
        },
    }
    match serde_json::from_str(&output).map_err(|_| AiError::Response)? {
        Response::Text { text } => checked_text(text),
        Response::Tool { name, arguments } => tools::parse_call(&json!([{
            "function": { "name": name, "arguments": arguments }
        }])),
    }
}

async fn print(
    child: &mut Child,
    provider: AiProvider,
    input: &str,
    limit: usize,
) -> Result<String, AiError> {
    let mut stdin = child.stdin.take().ok_or(AiError::CliFailed)?;
    let stdout = child.stdout.take().ok_or(AiError::CliFailed)?;
    let mut bytes = Vec::new();
    let write = async move {
        stdin
            .write_all(input.as_bytes())
            .await
            .map_err(|_| AiError::CliFailed)
    };
    // Drain while writing. A full pipe in either direction must not stall a long attachment.
    let read = async {
        stdout
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| AiError::CliFailed)?;
        if bytes.len() > limit {
            return Err(AiError::Limit);
        }
        Ok(())
    };
    tokio::try_join!(write, read)?;
    if !child
        .wait()
        .await
        .map_err(|_| AiError::CliFailed)?
        .success()
    {
        return Err(AiError::CliFailed);
    }
    match provider {
        AiProvider::Codex => codex_result(&bytes),
        AiProvider::ClaudeCode => {
            let result: Value = serde_json::from_slice(&bytes).map_err(|_| AiError::Response)?;
            if result["type"] != "result"
                || result["subtype"] != "success"
                || result["is_error"] == true
            {
                return Err(AiError::CliFailed);
            }
            result["result"]
                .as_str()
                .map(str::to_owned)
                .ok_or(AiError::Response)
        }
        _ => Err(AiError::Config),
    }
}

fn codex_result(bytes: &[u8]) -> Result<String, AiError> {
    let mut answer = None;
    let mut complete = false;
    for line in bytes.split(|&b| b == b'\n').filter(|line| !line.is_empty()) {
        let event: Value = serde_json::from_slice(line).map_err(|_| AiError::Response)?;
        match event["type"].as_str() {
            Some("turn.failed" | "error") => return Err(AiError::CliFailed),
            Some("turn.completed") => complete = true,
            Some("item.completed")
                if event["item"]["type"] == "agent_message"
                    && event["item"]["phase"] != "commentary" =>
            {
                answer = event["item"]["text"].as_str().map(str::to_owned);
            }
            _ => {}
        }
    }
    if !complete {
        return Err(AiError::Truncated);
    }
    answer.ok_or(AiError::Response)
}

#[cfg(test)]
mod tests;
