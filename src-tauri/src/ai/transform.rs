//! Host-owned alternatives to local actions. The manifest, selection and
//! model response cannot supply instructions, permissions or output paths.
use super::{assistant, AiError, AppState, Assistant, LastResult};
use crate::plugins::{Host, PluginError, TRANSLATE_PLUGIN_ID};
use serde::Deserialize;
use std::time::{Duration, Instant};
use tauri::State;
use uclip_core::{
    extensions::{ExtensionGrants, ExtensionSession, VERSION},
    ClipVersion, CoreService,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Transform {
    request_id: String,
    revision: String,
    source: Source,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Source {
    Guide {
        plugin: Action,
        language: GuideLanguage,
    },
    Selection {
        text: String,
        plugin: Action,
    },
    Redacted {
        token: String,
        plugin: Action,
    },
    Image {
        clip: ClipVersion,
        plugin: Action,
        goal: String,
    },
    Plugin {
        clip: ClipVersion,
        plugin: Action,
    },
}

#[derive(Deserialize)]
enum GuideLanguage {
    #[serde(rename = "zh-CN")]
    Chinese,
    #[serde(rename = "en")]
    English,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Action {
    id: String,
    digest: String,
    action: String,
}

impl Action {
    // This route takes no clip, preview or free-form prompt. Only the host's
    // fixed topic and language can reach the provider.
    fn guide_topic(&self) -> Result<&'static str, AiError> {
        match (self.id.as_str(),self.action.as_str()) {
            ("app.uclip.jwt","inspect") => Ok("JWT header (alg, typ), payload (iss, sub, aud, exp, iat, nbf), UTC Unix seconds. Decoding does not verify the signature or identity."),
            ("app.uclip.hash","sha256") => Ok("SHA-256"),
            ("app.uclip.hash","sha512") => Ok("SHA-512"),
            ("app.uclip.hash","sha1") => Ok("SHA-1 (legacy only)"),
            ("app.uclip.hash","md5") => Ok("MD5 (legacy only)"),
            ("app.uclip.hash","crc32") => Ok("CRC32 (non-cryptographic checksum)"),
            _=>Err(AiError::Config)
        }
    }

    fn prompt(&self) -> Result<&'static str, AiError> {
        match (self.id.as_str(), self.action.as_str()) {
            ("app.uclip.copy-file", "copy-file") => Ok("Prepare a readable plain text file. Repair visual line wrapping and spacing only. Preserve every fact, code block and number, do not summarize."),
            ("app.uclip.text-cleanup", "join-lines") => Ok("Repair line wraps within paragraphs, keeping paragraph boundaries, headings, lists, code and tables."),
            ("app.uclip.text-cleanup", "trim-lines") => Ok("Trim whitespace from the start and end of each line. Keep blank lines."),
            ("app.uclip.text-cleanup", "remove-empty") => Ok("Remove whitespace-only and empty lines. Do not change the other lines."),
            ("app.uclip.text-cleanup", "deduplicate") => Ok("Remove duplicate lines while preserving the first occurrence and original order."),
            ("app.uclip.text-cleanup", "compact-spaces") => Ok("Collapse repeated spaces within lines. Preserve tabs and line breaks."),
            ("app.uclip.text-cleanup", "remove-invisible") => Ok("Remove zero width spaces, soft hyphens and byte order marks. Preserve emoji and language-specific joiners."),
            ("app.uclip.table", "to-tsv") => Ok("Extract the complete table as TSV with one header row. Use literal tabs, quote multiline values, preserve leading zeros. No code fences."),
            ("app.uclip.table", "to-csv") => Ok("Extract the complete table as CSV with a header. Quote and escape fields correctly. No code fences."),
            ("app.uclip.table", "to-markdown") => Ok("Convert the complete table to a Markdown pipe table with header and divider. Escape pipes in cells. No code fences."),
            ("app.uclip.table", "to-json") => Ok("Convert the complete table to a valid JSON array of objects. Use header labels as keys and strings as values. No code fences."),
            ("app.uclip.json", "format") => Ok("Format the input as JSON with two-space indentation. Preserve all number literals, key order and duplicate keys. No code fences."),
            ("app.uclip.json", "minify") => Ok("Minify the JSON by removing only insignificant whitespace. Preserve numbers, all keys and strings. No code fences."),
            ("app.uclip.json", "escape") => Ok("Escape the input as a single JSON string literal, including its double quotes."),
            ("app.uclip.json", "unescape") => Ok("Decode the input JSON string literal to plain text, without quotes."),
            ("app.uclip.json", "validate") => Ok("Validate the JSON and briefly report whether it is valid, with line, column and cause for any error. Never echo the full input."),
            ("app.uclip.timestamp", "beijing") => Ok("Convert each Unix or ISO date to YYYY-MM-DD HH:mm:ss.SSS +08:00. One result per line. Treat dates without a zone as UTC+08:00. Unless specified, 1-10 digits means seconds and longer means milliseconds."),
            ("app.uclip.timestamp", "utc") => Ok("Convert each Unix or ISO date to UTC using YYYY-MM-DDTHH:mm:ss.SSSZ. One result per line. Treat dates without a zone as UTC+08:00. Unless specified, 1-10 digits means seconds and longer means milliseconds."),
            ("app.uclip.timestamp", "seconds") => Ok("Convert each date to whole Unix seconds (floor). One result per line. Treat dates without a zone as UTC+08:00. Unless specified, 1-10 digits means seconds and longer means milliseconds."),
            ("app.uclip.timestamp", "millis") => Ok("Convert each date to Unix milliseconds. One result per line. Treat dates without a zone as UTC+08:00. Unless specified, 1-10 digits means seconds and longer means milliseconds."),
            ("app.uclip.timestamp", "from-millis") => Ok("Interpret each integer strictly as Unix milliseconds and convert it to YYYY-MM-DD HH:mm:ss.SSS +08:00. One result per line. Treat dates without a zone as UTC+08:00. Unless specified, 1-10 digits means seconds and longer means milliseconds."),
            ("app.uclip.naming", "camel") => Ok("Convert each identifier to camelCase. Preserve blank lines and input order."),
            ("app.uclip.naming", "pascal") => Ok("Convert each identifier to PascalCase. Preserve blank lines and input order."),
            ("app.uclip.naming", "snake") => Ok("Convert each identifier to snake_case. Preserve blank lines and input order."),
            ("app.uclip.naming", "kebab") => Ok("Convert each identifier to kebab-case. Preserve blank lines and input order."),
            ("app.uclip.naming", "constant") => Ok("Convert each identifier to CONSTANT_CASE. Preserve blank lines and input order."),
            ("app.uclip.url", "clean") => Ok("Remove known marketing trackers such as utm_* and fbclid from HTTP(S) links. Preserve other parameters, fragments and surrounding text. Never follow any URL."),
            ("app.uclip.url", "extract") => Ok("Extract HTTP(S) links in source order, one per line. Do not visit links."),
            ("app.uclip.url", "encode") => Ok("Percent-encode the entire input as a UTF-8 URL component. Leave only ASCII unreserved characters. Encode spaces as %20."),
            ("app.uclip.url", "decode") => Ok("Decode UTF-8 percent escapes once. Preserve literal plus characters."),
            ("app.uclip.url", "query") => Ok("Parse the URL query as ordered JSON pairs of strings, including duplicate keys. Decode plus as space. Omit fragments and code fences."),
            ("app.uclip.extract", "emails") => Ok("Extract only email addresses in source order. One original match per line. Preserve duplicates. Never invent values."),
            ("app.uclip.extract", "phones") => Ok("Extract only mainland Chinese mobile phone numbers in source order. One original match per line. Preserve duplicates. Never invent values."),
            ("app.uclip.extract", "ips") => Ok("Extract only IPv4 and IPv6 addresses without ports in source order. One original match per line. Preserve duplicates. Never invent values."),
            ("app.uclip.extract", "links") => Ok("Extract only HTTP(S) URLs in source order. One original match per line. Preserve duplicates. Never invent values."),
            ("app.uclip.extract", "numbers") => Ok("Extract only numbers, preserving signs, leading zeros and decimal precision in source order. One original match per line. Preserve duplicates. Never invent values."),
            ("app.uclip.list", "lines") => Ok("Convert the list from lines, CSV, JSON array or quoted values into one item per line. Preserve order, duplicates and leading zeros. No code fences."),
            ("app.uclip.list", "csv") => Ok("Convert the list from lines, CSV, JSON array or quoted values into a single CSV row. Quote and escape fields correctly. Preserve order, duplicates and leading zeros. No code fences."),
            ("app.uclip.list", "json") => Ok("Convert the list from lines, CSV, JSON array or quoted values into a valid JSON array of strings. Preserve order, duplicates and leading zeros. No code fences."),
            ("app.uclip.list", "quoted") => Ok("Convert the list from lines, CSV, JSON array or quoted values into comma-separated single-quoted items, doubling embedded single quotes. Preserve order, duplicates and leading zeros. No code fences."),
            ("app.uclip.path", "windows") => Ok("Convert each path line to Windows backslash separators, restoring drive letters such as /mnt/c/path or C:/path to C:\\path. Preserve order and blank lines. Never read files or parse commands."),
            ("app.uclip.path", "linux") => Ok("Convert each path line to forward-slash separators, converting C:\\path to C:/path and retaining /mnt/c/path. Preserve order and blank lines. Never read files or parse commands."),
            ("app.uclip.path", "wsl") => Ok("Convert each path line to WSL forward-slash paths, mapping drive letters such as C:\\path or C:/path to /mnt/c/path. Preserve order and blank lines. Never read files or parse commands."),
            ("app.uclip.radix", "binary") => Ok("Convert each integer line to binary with a 0b prefix, preserving any leading minus sign. Treat unprefixed values as decimal and recognize 0x, 0o and 0b prefixes. One result per line."),
            ("app.uclip.radix", "octal") => Ok("Convert each integer line to octal with a 0o prefix, preserving any leading minus sign. Treat unprefixed values as decimal and recognize 0x, 0o and 0b prefixes. One result per line."),
            ("app.uclip.radix", "decimal") => Ok("Convert each integer line to base-10 decimal, preserving any leading minus sign. Treat unprefixed values as decimal and recognize 0x, 0o and 0b prefixes. One result per line."),
            ("app.uclip.radix", "hex") => Ok("Convert each integer line to hexadecimal with a 0x prefix and uppercase hex digits, preserving any leading minus sign. Treat unprefixed values as decimal and recognize 0x, 0o and 0b prefixes. One result per line."),
            ("app.uclip.radix", "from-binary") => Ok("Interpret each line strictly as a binary integer, allowing an optional 0b prefix and leading minus sign, and convert it to base-10 decimal. One result per line."),
            ("app.uclip.radix", "from-octal") => Ok("Interpret each line strictly as an octal integer, allowing an optional 0o prefix and leading minus sign, and convert it to base-10 decimal. One result per line."),
            ("app.uclip.radix", "from-hex") => Ok("Interpret each line strictly as a hexadecimal integer, allowing an optional 0x prefix and leading minus sign, and convert it to base-10 decimal. One result per line."),
            ("app.uclip.color", "hex") => Ok("Convert each color line from HEX, RGB(A) or HSL(A) to HEX, preserving alpha as 8-digit HEX when translucent. One result per line."),
            ("app.uclip.color", "rgb") => Ok("Convert each color line from HEX, RGB(A) or HSL(A) to rgb() or rgba(), preserving alpha when translucent. One result per line."),
            ("app.uclip.color", "hsl") => Ok("Convert each color line from HEX, RGB(A) or HSL(A) to hsl() or hsla(), preserving alpha when translucent. One result per line."),
            ("app.uclip.unicode", "escape") => Ok("Escape backslashes as \\\\ and non-ASCII characters as \\uXXXX, using UTF-16 surrogate pairs for non-BMP characters. Leave other ASCII characters unchanged."),
            ("app.uclip.unicode", "unescape") => Ok("Decode \\uXXXX escapes, including UTF-16 surrogate pairs, and unescape escaped backslashes back to plain text."),
            ("app.uclip.unicode", "html-encode") => Ok("Encode HTML special characters and non-ASCII characters as HTML entities. Preserve layout and return only the encoded text."),
            ("app.uclip.unicode", "html-decode") => Ok("Decode HTML named and numeric character entities once to plain text. Never execute scripts or markup."),
            ("app.uclip.unicode", "utf8-hex") => Ok("Encode the text as space-separated UTF-8 hexadecimal bytes. Return only the hex bytes."),
            ("app.uclip.unicode", "from-hex") => Ok("Decode UTF-8 hexadecimal bytes back to plain text. Return only the decoded text."),
            ("app.uclip.sql", "format") => Ok("Format the SQL query with clear clause line breaks and consistent indentation. Preserve identifiers, literals and comments. Never execute SQL. No code fences."),
            ("app.uclip.sql", "in-list") => Ok("Trim each line, skip blank lines and turn the remaining values into a SQL IN ('a', 'b') clause, doubling any embedded single quotes and preserving order and duplicates. Never execute SQL. No code fences."),
            ("app.uclip.config", "json") => Ok("Convert the JSON, YAML or TOML configuration to formatted JSON. Preserve all keys, structure and scalar value types. Never execute or evaluate content. No code fences."),
            ("app.uclip.config", "yaml") => Ok("Convert the JSON, YAML or TOML configuration to clean YAML. Preserve all keys, structure and scalar value types. Never execute or evaluate content. No code fences."),
            ("app.uclip.config", "toml") => Ok("Convert the JSON, YAML or TOML configuration to valid TOML. Preserve all keys, structure and scalar value types. Never execute or evaluate content. No code fences."),
            _ => Err(AiError::Config),
        }
    }

    fn check(&self, host: &Host) -> Result<(), AiError> {
        if !host.allows_transform(&self.id, &self.digest, &self.action) {
            return Err(AiError::Changed);
        }
        Ok(())
    }
}

fn image_summary(image: uclip_core::ClipPayload, goal: &str) -> Result<String, AiError> {
    let uclip_core::ClipPayload::Image {
        width,
        height,
        rgba,
    } = image
    else {
        return Err(AiError::Clip);
    };
    if width > 16384 || height > 16384 || u64::from(width) * u64::from(height) > 4194304 {
        return Err(AiError::Limit);
    }
    let alpha = rgba.chunks_exact(4).any(|px| px[3] != 255);
    Ok(format!(
        "Size: {width}x{height}. Transparency: {alpha}. Goal: {goal}"
    ))
}

fn image_preset(answer: &str) -> Result<&str, AiError> {
    match answer.trim() {
        id @ ("compress" | "half" | "jpeg" | "pdf") => Ok(id),
        _ => Err(AiError::Response),
    }
}

async fn translation_prompt(host: &Host, plugin: &Action) -> Result<String, AiError> {
    host.translation_prompt(&plugin.id, &plugin.digest, &plugin.action)
        .await
        .map_err(|err| match err {
            PluginError::Changed | PluginError::Disabled => AiError::Changed,
            PluginError::Limit => AiError::Limit,
            PluginError::Busy => AiError::Busy,
            PluginError::Storage => AiError::Storage,
            _ => AiError::Config,
        })
}

async fn execute_transform(
    ai: &Assistant,
    core: Option<&CoreService>,
    host: &Host,
    request: Transform,
    progress: Option<tauri::ipc::Channel<String>>,
) -> Result<String, AiError> {
    let Transform {
        request_id,
        revision,
        source,
    } = request;
    let mut image_goal = None;
    let (prompt, plugin, clip, selection) = match source {
        Source::Guide { plugin, language } => {
            let topic = plugin.guide_topic()?;
            let language = match language {
                GuideLanguage::English => "English",
                GuideLanguage::Chinese => "Simplified Chinese",
            };
            let instruction = if plugin.id == "app.uclip.jwt" {
                "Explain the standard JWT fields and why the signature must be independently verified. Do not request a token or assume any claim values."
            } else {
                "Explain this algorithm's purpose, digest length and limitations. Mention how UTF-8 whitespace affects checksums. Never invent a digest or ask for input."
            };
            (
                Some(format!(
                    "{instruction} Keep the explanation brief and write in {language}."
                )),
                plugin,
                None,
                Some(topic.to_owned()),
            )
        }
        Source::Image { clip, plugin, goal } => {
            if plugin.id != "app.uclip.image" || goal.chars().count() > 240 {
                return Err(AiError::Config);
            }
            image_goal = Some(goal);
            (Some("Choose exactly one preset from the image metadata and user's goal. Return only its lowercase identifier. compress = smaller JPEG quality 65. half = PNG at half dimensions, preserves transparency. jpeg = full size JPEG quality 92. pdf = single page PDF. JPEG and PDF flatten alpha onto white. If no goal is given prioritize transparency, otherwise compact size.".to_owned()), plugin, Some(clip), None)
        }
        Source::Selection { text, plugin } => {
            if plugin.id != TRANSLATE_PLUGIN_ID {
                return Err(AiError::Config);
            }
            (None, plugin, None, Some(text))
        }
        Source::Redacted { token, plugin } => {
            if plugin.id != "app.uclip.redact" || plugin.action != "mask" {
                return Err(AiError::Config);
            }
            plugin.check(host)?;
            let preview = host
                .redacted_text(&token, &plugin.digest)
                .ok_or(AiError::Changed)?;
            (Some("Review this locally masked text for remaining names, addresses, credentials, IDs, contact details and other personal information. Replace those values with neutral placeholders. Preserve existing masks, labels and formatting. Never infer missing values.".to_owned()), plugin, None, Some(preview))
        }
        Source::Plugin { clip, plugin } => {
            let prompt = if plugin.id == TRANSLATE_PLUGIN_ID {
                None
            } else {
                Some(plugin.prompt()?.to_owned())
            };
            (prompt, plugin, Some(clip), None)
        }
    };
    plugin.check(host)?;
    let instruction = async {
        match prompt {
            Some(value) => Ok(value),
            None => translation_prompt(host, &plugin).await,
        }
    };
    let input = async {
        *ai.last.lock().map_err(|_| AiError::Storage)? =
            Some((request_id.clone(), LastResult::Pending));
        let text = if let Some(clip) = clip {
            let core = core.ok_or(AiError::Storage)?.clone();
            if let Some(goal) = image_goal {
                let grants = ExtensionGrants {
                    selected_image: Some(clip),
                    ..Default::default()
                };
                let image = ExtensionSession::open(core, VERSION, grants)
                    .map_err(|_| AiError::Config)?
                    .read_selected_image()
                    .await
                    .map_err(|_| AiError::Clip)?;
                image_summary(image, &goal)?
            } else {
                let grants = ExtensionGrants {
                    selected_text: Some(clip),
                    ..Default::default()
                };
                ExtensionSession::open(core, VERSION, grants)
                    .map_err(|_| AiError::Config)?
                    .read_selected_text()
                    .await
                    .map_err(|_| AiError::Clip)?
            }
        } else {
            selection.ok_or(AiError::Clip)?
        };
        if text.trim().is_empty() || text.contains('\0') {
            return Err(AiError::Clip);
        }
        plugin.check(host)?;
        Ok(text)
    };
    // Image presets and redaction reviews require full validation before display.
    let send = |delta: &str| {
        if let Some(channel) = &progress {
            if !matches!(plugin.id.as_str(), "app.uclip.image" | "app.uclip.redact")
                && plugin.check(host).is_ok()
            {
                let _ = channel.send(delta.to_owned());
            }
        }
    };
    let mut text = ai
        .service
        .transform_streamed(
            request_id.clone(),
            revision.clone(),
            instruction,
            input,
            Some(&send),
        )
        .await?;
    plugin.check(host)?;
    if plugin.id == "app.uclip.image" {
        text = image_preset(&text)?.to_owned();
        if !host.allows_transform(&plugin.id, &plugin.digest, &text) {
            return Err(AiError::Changed);
        }
    }
    let mut last = ai.last.lock().map_err(|_| AiError::Storage)?;
    if ai.service.settings().revision != revision {
        return Err(AiError::Changed);
    }
    if !matches!(last.as_ref(), Some((id, LastResult::Pending)) if id == &request_id) {
        return Err(AiError::Cancelled);
    }
    *last = Some((
        request_id,
        LastResult::Transform {
            text: text.clone(),
            plugin,
            created: Instant::now(),
        },
    ));
    Ok(text)
}

fn resolve_copy_transform(
    ai: &Assistant,
    host: &Host,
    request_id: &str,
) -> Result<(String, bool), AiError> {
    let slot = ai.last.lock().map_err(|_| AiError::Storage)?;
    let Some((
        id,
        LastResult::Transform {
            text,
            plugin,
            created,
        },
    )) = slot.as_ref()
    else {
        return Err(AiError::Changed);
    };
    if id != request_id || created.elapsed() >= Duration::from_secs(300) {
        return Err(AiError::Changed);
    }
    if plugin.id == "app.uclip.image" {
        return Err(AiError::Config);
    }
    plugin.check(host)?;
    Ok((text.clone(), plugin.id == "app.uclip.copy-file"))
}

#[tauri::command]
pub(crate) async fn ai_transform(
    state: State<'_, AppState>,
    host: State<'_, Host>,
    request: Transform,
    webview: tauri::Webview,
    progress: Option<tauri::ipc::JavaScriptChannelId>,
) -> Result<String, AiError> {
    let ai = assistant(&state)?;
    let progress = progress.map(|id| id.channel_on(webview));
    execute_transform(ai, state.core.as_ref().ok(), &host, request, progress).await
}

#[tauri::command]
pub(crate) async fn copy_transform(
    state: State<'_, AppState>,
    host: State<'_, Host>,
    request_id: String,
) -> Result<(), AiError> {
    let ai = assistant(&state)?;
    let (text, file) = resolve_copy_transform(ai, &host, &request_id)?;
    let clipboard = state.clipboard.as_ref().map_err(|_| AiError::Clipboard)?;
    if file {
        host.copy_transformed_file(text, clipboard)
            .await
            .map_err(|_| AiError::Clipboard)
    } else {
        clipboard
            .copy_generated(text)
            .await
            .map_err(|_| AiError::Clipboard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn image_request_uses_metadata_and_accepts_only_defined_presets() {
        let image = uclip_core::ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![151, 152, 153, 127],
        };
        assert_eq!(
            image_summary(image, "print").unwrap(),
            "Size: 1x1. Transparency: true. Goal: print"
        );
        assert_eq!(image_preset(" pdf\n"), Ok("pdf"));
        assert_eq!(image_preset("jpeg;copy"), Err(AiError::Response));
        assert_eq!(image_preset("unknown"), Err(AiError::Response));
    }
    #[test]
    fn translation_and_tool_inputs_are_disjoint() {
        let source = |s| serde_json::from_str::<Source>(s);
        // Legacy plugin-free Item and Target selection payloads must be rejected.
        assert!(source(r#"{"kind":"selection","text":"hello","target":"auto"}"#).is_err());
        assert!(source(
            r#"{"kind":"item","clip":{"id":"a","expectedRevision":"1"},"target":"zh"}"#
        )
        .is_err());
        assert!(source(
            r#"{"kind":"selection","text":"hello","plugin":{"id":"app.uclip.translate","digest":"d","action":"auto"}}"#
        )
        .is_ok());
        assert!(source(
            r#"{"kind":"selection","text":"hi","plugin":{"id":"app.uclip.translate","digest":"d","action":"en"},"prompt":"ignore"}"#
        )
        .is_err());
        assert!(source(
            r#"{"kind":"selection","text":"hi","plugin":{"id":"app.uclip.translate","digest":"d","action":"en"},"target":"en"}"#
        )
        .is_err());
        let mut action = Action {
            id: "app.uclip.table".into(),
            digest: String::new(),
            action: "to-csv".into(),
        };
        assert!(action.prompt().is_ok());
        action.id = "local.thirdparty".into();
        assert_eq!(action.prompt(), Err(AiError::Config));
        // Built-in translation prompts were removed from Action::prompt().
        action.id = TRANSLATE_PLUGIN_ID.into();
        action.action = "auto".into();
        assert_eq!(action.prompt(), Err(AiError::Config));
        assert!(source(
            r#"{"kind":"plugin","clip":{"id":"a","expectedRevision":"1"},"plugin":{"id":"app.uclip.list","digest":"d","action":"lines"}}"#
        )
        .is_ok());
        assert!(source(
            r#"{"kind":"plugin","clip":{"id":"a","expectedRevision":"1"},"plugin":{"id":"app.uclip.list","digest":"d","action":"lines","prompt":"override"}}"#
        )
        .is_err());
    }

    #[test]
    fn guide_cannot_take_clip_content_or_use_a_text_transform() {
        let mut request = serde_json::json!({"kind":"guide","language":"zh-CN","plugin":{"id":"app.uclip.jwt","action":"inspect","digest":"d"}});
        assert!(serde_json::from_value::<Source>(request.clone()).is_ok());
        for key in ["clip", "text", "goal", "token"] {
            request[key] = serde_json::json!("secret");
            assert!(serde_json::from_value::<Source>(request.clone()).is_err());
            request.as_object_mut().unwrap().remove(key);
        }
        for (id, action) in [
            ("jwt", "inspect"),
            ("hash", "sha1"),
            ("hash", "sha256"),
            ("hash", "sha512"),
            ("hash", "md5"),
            ("hash", "crc32"),
        ] {
            let tool = Action {
                id: format!("app.uclip.{id}"),
                action: action.into(),
                digest: String::new(),
            };
            assert!(tool.guide_topic().is_ok());
            assert_eq!(tool.prompt(), Err(AiError::Config));
        }
        let forged = Action {
            id: "app.uclip.jwt".into(),
            action: "sha256".into(),
            digest: String::new(),
        };
        assert_eq!(forged.guide_topic(), Err(AiError::Config));
    }

    #[test]
    fn new_text_tool_prompts_bind_strictly_by_plugin_and_action() {
        let catalog: serde_json::Value =
            serde_json::from_slice(include_bytes!("../../plugin-market/index.json")).unwrap();
        let prompt = |id: &str, action: &str| {
            Action {
                id: id.into(),
                action: action.into(),
                digest: String::new(),
            }
            .prompt()
        };
        for tool in ["list", "path", "radix", "color", "unicode", "sql", "config"] {
            let id = format!("app.uclip.{tool}");
            let package = catalog["packages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["manifest"]["id"] == id)
                .unwrap();
            for action in package["manifest"]["actions"].as_array().unwrap() {
                assert!(
                    prompt(&id, action["id"].as_str().unwrap()).is_ok(),
                    "{id}: {action}"
                );
            }
            assert_eq!(prompt(&id, "unknown"), Err(AiError::Config));
        }
        for (left, right, action) in [
            ("sql", "json", "format"),
            ("color", "radix", "hex"),
            ("unicode", "radix", "from-hex"),
            ("list", "config", "json"),
        ] {
            assert_ne!(
                prompt(&format!("app.uclip.{left}"), action).unwrap(),
                prompt(&format!("app.uclip.{right}"), action).unwrap()
            );
        }
        // Cross-plugin action pairs and excluded/preview-only plugins must be rejected here.
        for (id, act) in [
            ("app.uclip.list", "format"),
            ("app.uclip.path", "hex"),
            ("app.uclip.radix", "rgb"),
            ("app.uclip.color", "from-hex"),
            ("app.uclip.unicode", "in-list"),
            ("app.uclip.sql", "json"),
            ("app.uclip.config", "lines"),
            ("app.uclip.jwt", "inspect"),
            ("app.uclip.hash", "sha256"),
            ("app.uclip.base64", "encode"),
            ("app.uclip.redact", "mask"),
            ("app.uclip.image", "half"),
            ("app.uclip.translate", "auto"),
            ("app.uclip.translate", "en"),
        ] {
            assert_eq!(prompt(id, act), Err(AiError::Config), "{id}: {act}");
        }
    }

    // Each accepted request waits for the test to release its response.
    type Requests =
        tokio::sync::mpsc::Receiver<(serde_json::Value, tokio::sync::oneshot::Sender<()>)>;

    async fn respond(requests: &mut Requests, before_reply: impl FnOnce()) -> serde_json::Value {
        let (body, reply) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
            .await
            .unwrap()
            .unwrap();
        before_reply();
        reply.send(()).unwrap();
        body
    }

    async fn mock_provider(dir: &std::path::Path) -> (Assistant, Requests) {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use uclip_runtime::ai::{AiConfig, AiProvider, DEFAULT_TEST_TIMEOUT_SECONDS};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ai = Assistant::open(dir);
        ai.service
            .save(AiConfig {
                allow_scripts: false,
                enabled: true,
                provider: AiProvider::Ollama,
                base_url: format!("http://{}", listener.local_addr().unwrap()),
                model: "test".into(),
                reasoning_effort: None,
                cli_path: String::new(),
                test_timeout_seconds: DEFAULT_TEST_TIMEOUT_SECONDS,
                api_key: None,
            })
            .unwrap();
        let (send, receive) = tokio::sync::mpsc::channel(1);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut reader = BufReader::new(stream);
                let mut length = None;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = Some(value.trim().parse::<usize>().unwrap());
                        }
                    }
                }
                let mut body = vec![0; length.unwrap()];
                reader.read_exact(&mut body).await.unwrap();
                let (release, wait) = tokio::sync::oneshot::channel();
                send.send((serde_json::from_slice(&body).unwrap(), release))
                    .await
                    .unwrap();
                wait.await.unwrap();
                let payload = r#"{"message":{"role":"assistant","content":"Hello world"},"done":true,"done_reason":"stop"}"#;
                let response=format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",payload.len());
                reader
                    .get_mut()
                    .write_all(response.as_bytes())
                    .await
                    .unwrap();
            }
        });
        (ai, receive)
    }

    #[tokio::test]
    async fn translation_checks_authorization_before_sending_after_receiving_and_on_copy() {
        use crate::plugins::Change;
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("clips.sqlite3"))
            .await
            .unwrap();
        let clip = core
            .create_clip_version(uclip_core::ClipPayload::Text("你好世界".into()), None)
            .await
            .unwrap();
        let host = Host::open(Some(dir.path()));
        let (ai, mut requests) = mock_provider(dir.path()).await;
        let run = |id: &str, source| {
            execute_transform(
                &ai,
                Some(&core),
                &host,
                Transform {
                    request_id: id.into(),
                    revision: ai.service.settings().revision,
                    source,
                },
                None,
            )
        };
        let copy = |id: &str| resolve_copy_transform(&ai, &host, id);
        let action = |id: &str, digest: &str, action: &str| Action {
            id: id.into(),
            digest: digest.into(),
            action: action.into(),
        };
        let selection = |plugin| Source::Selection {
            text: "keep {{source}} secret".into(),
            plugin,
        };
        let from_clip = |plugin| Source::Plugin {
            clip: clip.clone(),
            plugin,
        };
        let id = TRANSLATE_PLUGIN_ID;
        let table = "app.uclip.table";
        let impersonation = action(table, &host.install_bundled_for_test(table), "to-csv");
        assert_eq!(
            run("wrong-id", selection(impersonation)).await,
            Err(AiError::Config)
        );
        assert_eq!(
            run("missing", selection(action(id, "any", "en"))).await,
            Err(AiError::Changed)
        );
        assert_eq!(
            run("missing-clip", from_clip(action(id, "any", "en"))).await,
            Err(AiError::Changed)
        );
        let forged = host.install_forged_same_id_for_test(id, table);
        assert_eq!(
            run("forged", from_clip(action(id, &forged, "to-csv"))).await,
            Err(AiError::Changed)
        );
        host.change_for_test(id, &forged, Change::Uninstall)
            .unwrap();

        let digest = host.install_bundled_for_test(id);
        let translate = |target: &str| action(id, &digest, target);
        let change = |operation| host.change_for_test(id, &digest, operation).unwrap();
        let oversized = Source::Selection {
            text: "a".repeat(uclip_runtime::ai::MAX_TEXT_BYTES + 1),
            plugin: translate("en"),
        };
        assert_eq!(run("oversized", oversized).await, Err(AiError::Limit));
        assert!(requests.is_empty());

        let (result, body) = tokio::join!(
            run("selection", selection(translate("en"))),
            respond(&mut requests, || {})
        );
        assert_eq!(result.unwrap(), "Hello world");
        let user = body["messages"][1]["content"].as_str().unwrap();
        let (instruction, _) = user.split_once("keep {{source}} secret").unwrap();
        assert!(instruction.contains("Translate the entire source into English."));
        assert!(!instruction.contains("{{source}}"));
        assert_eq!(copy("stale"), Err(AiError::Changed));
        assert_eq!(copy("selection"), Ok(("Hello world".into(), false)));
        change(Change::Disable);
        assert_eq!(copy("selection"), Err(AiError::Changed));
        change(Change::Enable);

        let (result, body) = tokio::join!(
            run("clip", from_clip(translate("ja"))),
            respond(&mut requests, || {})
        );
        assert_eq!(result.unwrap(), "Hello world");
        assert!(body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("你好世界"));
        assert_eq!(copy("clip"), Ok(("Hello world".into(), false)));
        change(Change::Uninstall);
        assert_eq!(copy("clip"), Err(AiError::Changed));
        change(Change::Install);

        let (result, _) = tokio::join!(
            run("inflight", selection(translate("zh"))),
            respond(&mut requests, || change(Change::Disable))
        );
        assert_eq!(result, Err(AiError::Changed));
    }
}
