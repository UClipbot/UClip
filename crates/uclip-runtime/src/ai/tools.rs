//! Provider tool definitions and validation. No clipboard data is sent back to the model.
use super::{AiError, Script, ScriptLanguage};
use chrono::{Local, NaiveDate};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use uclip_core::{
    history_pattern, ClipKind, HistoryContentFormat, HistoryFilter, HistoryMatchField,
};
type Versions = std::sync::Arc<std::collections::HashMap<String, String>>;

const MAX_QUESTIONS: usize = 3;
const MAX_QUESTION_OPTIONS: usize = 6;
const MAX_QUESTION_TITLE_BYTES: usize = 512;
const MAX_QUESTION_OPTION_BYTES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub title: String,
    pub options: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Text(String),
    Search(Filters),
    Trash(Filters),
    Questions(Vec<Question>),
    Script(Script),
}

// A missing filter is optional. An explicit null is an invalid argument and
// must not silently turn a constrained request into a wider one.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filters {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    visual: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    image_text: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    has_text: Option<bool>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    semantic: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    scope: Option<String>,
    #[serde(skip)]
    snapshot: Option<Versions>,
    // Only the host can bind approved results to real IDs and versions.
    #[serde(skip)]
    marked_versions: Option<Versions>,
    #[serde(skip)]
    matches: Option<std::sync::Arc<HashSet<String>>>,
    #[serde(default, deserialize_with = "present")]
    query: Option<String>,
    #[serde(default, deserialize_with = "present")]
    regex: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    field: Option<HistoryMatchField>,
    #[serde(default, deserialize_with = "present")]
    format: Option<HistoryContentFormat>,
    #[serde(default, deserialize_with = "present")]
    kind: Option<ClipKind>,
    #[serde(default, deserialize_with = "present")]
    source: Option<String>,
    #[serde(default, deserialize_with = "present")]
    collection: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pinned: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    from: Option<String>,
    #[serde(default, deserialize_with = "present")]
    before: Option<String>,
}

pub(super) fn instructions(previous_matches: Option<usize>) -> String {
    let mut instructions = format!(
        "{}\nToday is {} in the user's local time. Host OS: {}. Shell: {}.",
        include_str!("uclip.md"),
        Local::now().date_naive(),
        std::env::consts::OS,
        ScriptLanguage::Shell.interpreter()
    );
    if let Some(count) = previous_matches {
        instructions.push_str(&format!(
            r#"
UClip has the previous result set locally ({count} matches after exclusions at search time). You can filter it directly. For added conditions, even short phrases like “只要昨天的” or “再找出包含报错的”, call search_history with scope="previous" and only the new filters. No record content or IDs are needed. Do not ask the user to repeat the search or attach the records to narrow it."#
        ));
    }
    instructions
}

pub(super) fn definitions() -> Value {
    let function = |name: &str, description: &str, properties: Value| {
        json!({
            "type": "function",
            "function": {
                "name": name,
                "description": description,
                "parameters": {
                    "type": "object",
                    "additionalProperties": false,
                    "properties": properties
                }
            }
        })
    };
    let literal = json!({
        "query": {"type":"string","description":"Case-insensitive literal substring. Omit unused filters, never send null."},
        "field": {"type":"string","enum":["content","note","any"],"description":"Only with query. Choose content for text or file paths, note for annotations, any for either. Defaults to content for trash and any for search."},
        "kind": {"type":"string","enum":["text","image","files"]},
        "source": {"type":"string","description":"Part of source app name."},
        "collection": {"type":"string","description":"Exact collection name."},
        "pinned": {"type":"boolean","description":"Whether pinned. Trash always excludes pinned items."},
        "from": {"type":"string","description":"Inclusive capture date YYYY-MM-DD (local)."},
        "before": {"type":"string","description":"Exclusive capture date YYYY-MM-DD (local)."}
    });
    let mut search = literal.clone();
    search["scope"] = json!({"type":"string","enum":["previous","previous_all"],"description":"Use previous for follow-up filters on the last search, including short additional conditions. previous respects exclusions. previous_all also includes items the user excluded, only if explicitly requested. Omit for a new search, even if the query is repeated."});
    search["semantic"] = json!({"type":"string","description":"Meaning-based criterion for text items requiring judgment. Use the user's language. UClip asks for permission before a separate read-only classifier marks matching text. Do not guess keywords or create a regex for semantic requests."});
    search["visual"] = json!({"type":"string","description":"Object or scene depicted in images. Use a short noun like ruler, preserving the user's language. Omit for metadata-only searches. UClip asks before sending images."});
    search["has_text"] = json!({"type":"boolean","enum":[true],"description":"Use true to find images with any readable writing, even without a specific phrase."});
    search["image_text"] = json!({"type":"string","description":"Exact text to find inside images, without surrounding quotes. Do not use query for text inside images."});
    search["query"]["description"] = json!("Case-insensitive literal substring by default. For a pattern set regex to true. Omit unused filters, never send null.");
    search["regex"] = json!({"type":"boolean","description":"Only with query. Use true for a Rust regular expression, e.g. to match email addresses or alternatives. No lookaround or backreferences."});
    search["format"] = json!({"type":"string","enum":["base64","json"],"description":"Check the entire text clip locally for likely Base64 (including URL-safe, wrapped or data URLs) or a JSON object or array. Omit query unless an additional match is required."});
    let ask_user = json!({
        "type": "function",
        "function": {
            "name": "ask_user",
            "description": "Ask the user 1 to 3 concise clarifying questions when a request is ambiguous or the user asks for choices. The UI automatically provides an Other input option. Never ask for passwords, API keys or credentials, and never use this instead of trash_history for deletion confirmation.",
            "parameters": {
                "type": "object",
                "additionalProperties": false,
                "required": ["questions"],
                "properties": {
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_QUESTIONS,
                        "description": "1 to 3 concise clarifying questions.",
                        "items": {
                            "type": "object",
                            "additionalProperties": false,
                            "required": ["title"],
                            "properties": {
                                "title": {
                                    "type": "string",
                                    "description": "Concise question text."
                                },
                                "options": {
                                    "type": "array",
                                    "maxItems": MAX_QUESTION_OPTIONS,
                                    "description": "Optional up to 6 concise selectable choices. Omit for a free-text question. The UI adds Other automatically.",
                                    "items": {
                                        "type": "string"
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
    json!([
        function("search_history", "Show matching active clips in UClip, combining filters with AND.", search),
        function("trash_history", "Preview moving matching unpinned clips to Trash for user confirmation. Requires a content, kind, source, date or collection filter. All filters use AND.", literal),
        ask_user,
        {
            "type": "function",
            "function": {
                "name": "run_script",
                "description": "Propose a script when computation or local automation helps. Choose the language yourself. UClip controls authorization and shows the output directly to the user.",
                "parameters": {
                    "type":"object", "additionalProperties":false,
                    "required":["language","purpose","code"],
                    "properties":{
                        "language":{"type":"string","enum":["javascript","python","shell"]},
                        "purpose":{"type":"string","description":"One brief line in the user's language, including any file changes or network access."},
                        "code":{"type":"string","description":"Complete source, no Markdown. JavaScript: synchronous function body returning a string, with input.prompt and input.texts. Python 3 or host shell: read optional JSON input from stdin and print the final answer as UTF-8."}
                    }
                }
            }
        }
    ])
}

fn parse_object_args<T: for<'de> Deserialize<'de>>(arguments: &Value) -> Result<T, AiError> {
    match arguments {
        // Serde also accepts a positional array for a struct. Require a JSON object.
        Value::String(raw) if raw.trim_start().starts_with('{') => serde_json::from_str(raw),
        value @ Value::Object(_) => serde_json::from_value(value.clone()),
        _ => return Err(AiError::Response),
    }
    .map_err(|_| AiError::Response)
}

fn parse_filters(arguments: &Value) -> Result<Filters, AiError> {
    let filters: Filters = parse_object_args(arguments)?;
    if filters.has_text == Some(false) {
        return Err(AiError::Response);
    }
    if (filters.field.is_some() || filters.regex.is_some()) && filters.query.is_none() {
        return Err(AiError::Response);
    }
    for term in [
        &filters.query,
        &filters.source,
        &filters.collection,
        &filters.visual,
        &filters.image_text,
        &filters.semantic,
    ]
    .into_iter()
    .flatten()
    {
        if term.trim().is_empty() || term.len() > 1024 || term.contains('\0') {
            return Err(AiError::Response);
        }
    }
    Ok(filters)
}

fn normalize_question_text(raw: &str, max_bytes: usize) -> Result<String, AiError> {
    if raw.contains('\0') {
        return Err(AiError::Response);
    }
    let normalized = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() || normalized.len() > max_bytes {
        return Err(AiError::Response);
    }
    Ok(normalized)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AskUserArgs {
    questions: Vec<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQuestion {
    title: String,
    #[serde(default)]
    options: Vec<String>,
}

fn parse_ask_user(arguments: &Value) -> Result<Reply, AiError> {
    let args: AskUserArgs = parse_object_args(arguments)?;
    if args.questions.is_empty() || args.questions.len() > MAX_QUESTIONS {
        return Err(AiError::Response);
    }
    let mut seen_titles = HashSet::with_capacity(args.questions.len());
    let mut questions = Vec::with_capacity(args.questions.len());
    for raw_item in args.questions {
        // Serde also accepts a positional array for a struct. Require a JSON object per question.
        if !raw_item.is_object() {
            return Err(AiError::Response);
        }
        let raw: RawQuestion = serde_json::from_value(raw_item).map_err(|_| AiError::Response)?;
        let title = normalize_question_text(&raw.title, MAX_QUESTION_TITLE_BYTES)?;
        if !seen_titles.insert(title.to_lowercase()) {
            return Err(AiError::Response);
        }
        if raw.options.len() > MAX_QUESTION_OPTIONS {
            return Err(AiError::Response);
        }
        let mut options = Vec::with_capacity(raw.options.len());
        let mut seen_options = HashSet::with_capacity(raw.options.len());
        for raw_option in raw.options {
            let option = normalize_question_text(&raw_option, MAX_QUESTION_OPTION_BYTES)?;
            let key = option.to_lowercase();
            // Other always opens the client's free-text input.
            if matches!(key.as_str(), "other" | "其他" | "其它") {
                continue;
            }
            if !seen_options.insert(key) {
                return Err(AiError::Response);
            }
            options.push(option);
        }
        questions.push(Question { title, options });
    }
    Ok(Reply::Questions(questions))
}

pub(super) fn parse_call(calls: &Value) -> Result<Reply, AiError> {
    let [call] = calls.as_array().ok_or(AiError::Response)?.as_slice() else {
        return Err(AiError::Response);
    };
    if call.get("type").is_some_and(|ty| ty != "function") {
        return Err(AiError::Response);
    }
    let function = &call["function"];
    match function["name"].as_str() {
        Some("search_history") => {
            let mut filters = parse_filters(&function["arguments"])?;
            if !matches!(
                filters.scope.as_deref(),
                None | Some("previous" | "previous_all")
            ) {
                return Err(AiError::Response);
            }
            if filters.semantic.is_some() {
                if filters.is_visual() || filters.kind.is_some_and(|kind| kind != ClipKind::Text) {
                    return Err(AiError::Response);
                }
                filters.kind = Some(ClipKind::Text);
            }
            if filters.is_visual() {
                if filters.kind.is_some_and(|kind| kind != ClipKind::Image)
                    || filters.format.is_some()
                    || (filters.query.is_some() && filters.field != Some(HistoryMatchField::Note))
                {
                    return Err(AiError::Response);
                }
                filters.kind = Some(ClipKind::Image);
            }
            if filters.regex == Some(true) {
                let query = filters.query.as_deref().ok_or(AiError::Response)?;
                history_pattern(query, false).map_err(|_| AiError::Response)?;
            }
            Ok(Reply::Search(filters))
        }
        Some("trash_history") => {
            let mut filters = parse_filters(&function["arguments"])?;
            if filters.scope.is_some()
                || filters.semantic.is_some()
                || filters.is_visual()
                || filters.regex.is_some()
                || filters.format.is_some()
                || filters.pinned == Some(true)
                || (filters.query.is_none()
                    && filters.kind.is_none()
                    && filters.source.is_none()
                    && filters.collection.is_none()
                    && filters.from.is_none()
                    && filters.before.is_none())
            {
                return Err(AiError::Response);
            }
            filters.pinned = Some(false);
            if filters.query.is_some() {
                filters.field.get_or_insert(HistoryMatchField::Content);
            }
            Ok(Reply::Trash(filters))
        }
        Some("ask_user") => parse_ask_user(&function["arguments"]),
        Some("run_script") => Ok(Reply::Script(
            parse_object_args::<Script>(&function["arguments"])?.validate()?,
        )),
        _ => Err(AiError::Response),
    }
}

impl Filters {
    /// Retain only search arguments. Local match IDs, chat content and approvals never enter this key.
    pub fn search_key(&self) -> Result<String, AiError> {
        if self.is_refinement() {
            return Err(AiError::Response);
        }
        let mut value = serde_json::to_value(self).map_err(|_| AiError::Storage)?;
        value
            .as_object_mut()
            .ok_or(AiError::Storage)?
            .retain(|_, v| !v.is_null());
        Ok(value.to_string())
    }

    pub fn from_search_key(key: &str) -> Result<Self, AiError> {
        let call = json!([{"function":{"name":"search_history","arguments":key}}]);
        let Reply::Search(filters) = parse_call(&call)? else {
            return Err(AiError::Response);
        };
        filters.history_filter()?;
        Ok(filters)
    }

    pub(super) fn image_query(query: super::ImageQuery, term: &str) -> Result<Self, AiError> {
        if term.len() > 1024 {
            return Err(AiError::Limit);
        }
        let field = match query {
            super::ImageQuery::Object => "visual",
            super::ImageQuery::Text if term.is_empty() => {
                return parse_filters(&json!({"kind":"image", "has_text":true}));
            }
            super::ImageQuery::Text => "image_text",
        };
        parse_filters(&json!({"kind":"image", (field):term}))
    }

    pub fn is_visual(&self) -> bool {
        self.visual.is_some() || self.image_text.is_some() || self.has_text.is_some()
    }

    pub fn semantic(&self) -> Option<&str> {
        self.semantic.as_deref()
    }
    pub fn is_refinement(&self) -> bool {
        self.scope.is_some()
    }

    pub fn match_count(&self, excluded: &HashSet<String>) -> Option<usize> {
        let versions = self.snapshot.as_ref()?;
        Some(
            versions.len()
                - excluded
                    .iter()
                    .filter(|id| versions.contains_key(*id))
                    .count(),
        )
    }

    // Some providers return the new filter but omit its scope. Limit the
    // fallback to unambiguous additions to an existing result set.
    pub(super) fn infer_followup_scope(&mut self, prompt: &str) {
        if self.is_refinement() {
            return;
        }
        let text = prompt
            .trim_start()
            .trim_start_matches('请')
            .trim_start()
            .to_ascii_lowercase();
        if [
            "只要",
            "只看",
            "只保留",
            "再筛选",
            "再找出包含",
            "在刚才的结果",
            "在这些结果",
            "从这些里面",
            "among those ",
            "within these results",
            "only show ",
            "keep only ",
            "filter these ",
        ]
        .iter()
        .any(|prefix| text.starts_with(prefix))
        {
            self.scope = Some("previous".into());
        }
    }

    pub fn remember_versions(&mut self, clips: Vec<uclip_core::ClipVersion>) {
        self.snapshot = Some(std::sync::Arc::new(
            clips
                .into_iter()
                .map(|clip| (clip.id, clip.expected_revision))
                .collect(),
        ));
    }

    pub fn refine(&mut self, previous: &Self, excluded: &HashSet<String>) -> Result<(), AiError> {
        if !self.is_refinement() {
            return Err(AiError::Config);
        }
        let mut versions = previous.snapshot.clone().ok_or(AiError::ScanChanged)?;
        if self.scope.as_deref() == Some("previous") && !excluded.is_empty() {
            std::sync::Arc::make_mut(&mut versions).retain(|id, _| !excluded.contains(id));
        }
        self.marked_versions = Some(versions);
        Ok(())
    }

    pub(super) fn reset_marks(&mut self) {
        self.marked_versions = Some(Default::default());
    }

    pub(super) fn mark_items(&mut self, clips: impl IntoIterator<Item = uclip_core::ClipVersion>) {
        let marks =
            std::sync::Arc::make_mut(self.marked_versions.get_or_insert_with(Default::default));
        marks.extend(
            clips
                .into_iter()
                .map(|clip| (clip.id, clip.expected_revision)),
        );
    }

    pub(super) fn image_terms(&self) -> (Option<&str>, Option<&str>) {
        (self.visual.as_deref(), self.image_text.as_deref())
    }

    pub(super) fn image_criteria(&self) -> uclip_core::ImageCriteria {
        let (object, writing) = self.image_terms();
        uclip_core::ImageCriteria::new(object, writing, self.has_text == Some(true))
    }

    pub(super) fn add_matches(&mut self, ids: HashSet<String>) {
        std::sync::Arc::make_mut(self.matches.get_or_insert_with(Default::default)).extend(ids);
    }

    pub fn history_filter(&self) -> Result<HistoryFilter, AiError> {
        if self.is_refinement() && self.marked_versions.is_none() {
            return Err(AiError::ScanChanged);
        }
        let regex = self.regex.unwrap_or(false);
        let midnight = |value: &str| {
            let date =
                NaiveDate::parse_from_str(value, "%Y-%m-%d").map_err(|_| AiError::Response)?;
            if value != date.to_string() || value.len() != 10 {
                return Err(AiError::Response);
            }
            date.and_hms_opt(0, 0, 0)
                .and_then(|t| t.and_local_timezone(Local).earliest())
                .map(|t| t.timestamp_millis())
                .ok_or(AiError::Response)
        };
        let from_ms = self.from.as_deref().map(midnight).transpose()?;
        let before_ms = self.before.as_deref().map(midnight).transpose()?;
        if from_ms
            .zip(before_ms)
            .is_some_and(|(from, end)| from >= end)
        {
            return Err(AiError::Response);
        }
        Ok(HistoryFilter {
            ids: self.matches.clone(),
            marked_versions: self.marked_versions.clone(),
            excluded: None,
            query: self.query.clone().unwrap_or_default(),
            regex,
            field: self.field.unwrap_or_default(),
            format: self.format,
            kind: self.kind,
            source: self.source.clone(),
            collection: self.collection.clone(),
            pinned: self.pinned,
            from_ms,
            before_ms,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> Result<Reply, AiError> {
        parse_call(&json!([{"function":{"name":name,"arguments":args}}]))
    }

    #[test]
    fn script_requires_a_single_reviewable_proposal_without_extra_fields() {
        let valid =
            json!({"language":"javascript","purpose":"Add numbers","code":"return String(1+2);"});
        for args in [valid.clone(), Value::String(valid.to_string())] {
            assert!(matches!(call("run_script", args), Ok(Reply::Script(_))));
        }
        for (field, value) in [
            ("language", json!("sh -c")),
            ("purpose", json!(" ")),
            ("code", json!("")),
            ("code", json!("a\u{202e}b")),
            ("code", json!("x".repeat(16385))),
            ("input", json!({})),
            ("approved", json!(true)),
        ] {
            let mut args = valid.clone();
            args[field] = value;
            assert_eq!(call("run_script", args), Err(AiError::Response));
        }
    }

    #[test]
    fn followup_scope_is_inferred_only_for_added_search_conditions() {
        for (prompt, scoped) in [
            ("只要昨天的", true),
            ("请再找出包含报错的", true),
            ("Only show pinned items", true),
            ("在刚才的结果里找图片", true),
            ("查找所有报错", false),
            ("重新找一次昨天的", false),
            ("find yesterday's images", false),
        ] {
            let Reply::Search(mut filters) =
                call("search_history", json!({"kind":"text"})).unwrap()
            else {
                panic!()
            };
            filters.infer_followup_scope(prompt);
            assert_eq!(filters.is_refinement(), scoped, "{prompt}");
        }
        let Reply::Search(mut filters) =
            call("search_history", json!({"scope":"previous_all"})).unwrap()
        else {
            panic!()
        };
        filters.infer_followup_scope("只要昨天的，包含已排除的");
        assert_eq!(filters.scope.as_deref(), Some("previous_all"));
    }

    #[tokio::test]
    async fn refinement_uses_all_previous_pages_but_a_new_search_starts_clean() {
        let dir = tempfile::tempdir().unwrap();
        let core = uclip_core::CoreService::open(dir.path().join("scope.db"))
            .await
            .unwrap();
        let a = core.create_text("invoice one".into()).await.unwrap();
        let b = core.create_text("invoice two".into()).await.unwrap();
        core.create_text("unrelated".into()).await.unwrap();
        let mut prior = Filters::from_search_key(r#"{"query":"invoice"}"#).unwrap();
        let (head, versions) = core
            .filter_history_snapshot(prior.history_filter().unwrap(), 1)
            .await
            .unwrap();
        assert_eq!(head.items.len(), 1);
        assert_eq!(versions.len(), 2);
        prior.remember_versions(versions);
        let fresh = core.create_text("invoice new".into()).await.unwrap();
        let excluded = HashSet::from([a.clone()]);
        assert_eq!(prior.match_count(&excluded), Some(1));
        for (scope, total) in [("previous", 1), ("previous_all", 2)] {
            let Reply::Search(mut filter) = call("search_history", json!({"scope":scope})).unwrap()
            else {
                panic!()
            };
            assert!(filter.history_filter().is_err());
            filter.refine(&prior, &excluded).unwrap();
            let page = core
                .filter_history(filter.history_filter().unwrap(), 10)
                .await
                .unwrap();
            assert_eq!(page.total, total);
            assert!(page.items.iter().any(|i| i.id == b));
            assert!(page.items.iter().all(|i| i.id != fresh));
            assert!(filter.search_key().is_err());
        }
        let page = core
            .filter_history(prior.history_filter().unwrap(), 10)
            .await
            .unwrap();
        assert_eq!(page.total, 3);
        assert!(page.items.iter().any(|i| i.id == a));
        for bad in [
            json!({"kind":"image","semantic":"meaning"}),
            json!({"scope":"other"}),
            json!({"semantic":" "}),
            json!({"semantic":"x","visual":"cat"}),
        ] {
            assert!(call("search_history", bad).is_err());
        }
        assert!(call("trash_history", json!({"kind":"text","scope":"previous"})).is_err());
        assert!(call("trash_history", json!({"query":"hello","semantic":"x"})).is_err());
        core.shutdown().await.unwrap();
    }

    #[test]
    fn visual_search_is_image_only_and_never_authorizes_deletion() {
        let Reply::Search(filters) = call(
            "search_history",
            json!({"visual":"尺子","image_text":"cm","source":"Firefox"}),
        )
        .unwrap() else {
            panic!()
        };
        let local = filters.history_filter().unwrap();
        assert_eq!(local.kind, Some(ClipKind::Image));
        assert_eq!(local.source.as_deref(), Some("Firefox"));
        assert!(local.query.is_empty());
        for bad in [
            json!({"has_text":false}),
            json!({"visual":null}),
            json!({"visual":"  "}),
            json!({"image_text":""}),
            json!({"visual":"ruler","kind":"text"}),
            json!({"visual":"ruler","query":"x"}),
            json!({"image_text":"15","format":"json"}),
            json!({"matches":["forged"]}),
        ] {
            assert_eq!(call("search_history", bad), Err(AiError::Response));
        }
        assert!(
            matches!(call("search_history", json!({"has_text":true})),Ok(Reply::Search(f)) if f.is_visual())
        );
        assert_eq!(
            call("trash_history", json!({"has_text":true})),
            Err(AiError::Response)
        );
        for key in ["visual", "image_text"] {
            assert_eq!(
                call("trash_history", json!({"kind":"image",(key):"ruler"})),
                Err(AiError::Response)
            );
        }
    }

    #[test]
    fn provider_arguments_are_data_and_trash_never_includes_pinned() {
        let args = json!({"kind":"text","query":"a.*b","from":"2026-12-01","before":"2026-12-02"});
        for value in [json!(args.to_string()), args] {
            let Reply::Trash(filters) = call("trash_history", value).unwrap() else {
                panic!()
            };
            let filter = filters.history_filter().unwrap();
            assert_eq!(filter.pinned, Some(false));
            assert_eq!(filter.query, "a.*b");
            assert_eq!(filter.field, HistoryMatchField::Content);
            assert!(filter.before_ms > filter.from_ms);
        }
        assert!(matches!(
            call("search_history", json!({"pinned":true})),
            Ok(Reply::Search(_))
        ));
    }

    #[test]
    fn malformed_filters_cannot_be_dropped_or_interpreted_by_position() {
        for args in [
            json!({"query":null,"kind":"text"}),
            json!({"query":"draft","source":null}),
            json!({"kind":"text","before":null}),
            json!({"kind":"text","field":"note"}),
            json!({"query":"x","field":"unknown"}),
            json!([null, null, "text", null, null, null, null, null]),
        ] {
            for value in [json!(args.to_string()), args] {
                assert_eq!(call("trash_history", value), Err(AiError::Response));
            }
        }
        for (name, expected) in [
            ("note", HistoryMatchField::Note),
            ("any", HistoryMatchField::Any),
        ] {
            let Reply::Trash(filters) =
                call("trash_history", json!({"query":"draft","field":name})).unwrap()
            else {
                panic!()
            };
            assert_eq!(filters.history_filter().unwrap().field, expected);
        }
    }

    #[test]
    fn refuse_invalid_or_unbounded_actions() {
        for args in [
            json!({}),
            json!({"pinned":false}),
            json!({"kind":"text","pinned":true}),
            json!({"query":"   "}),
            json!({"query":"x","sql":"DELETE"}),
            json!({"kind":"other"}),
            json!({"query":"x","ids":["1"]}),
            json!("not json"),
        ] {
            assert_eq!(call("trash_history", args), Err(AiError::Response));
        }
        assert!(call("purge_trash", json!({"kind":"image"})).is_err());
        assert!(parse_call(&json!([{}, {}])).is_err());
        for args in [
            json!({"from":"2026-01-02","before":"2026-01-01"}),
            json!({"from":"yesterday"}),
        ] {
            let Reply::Trash(filters) = call("trash_history", args).unwrap() else {
                panic!()
            };
            assert!(filters.history_filter().is_err());
        }
    }

    #[test]
    fn schema_exposes_regex_and_format_only_on_search_history_and_adds_ask_user() {
        let defs = definitions();
        let list = defs.as_array().unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(list[3]["function"]["name"], "run_script");

        let search_props = list[0]["function"]["parameters"]["properties"]
            .as_object()
            .unwrap();
        assert_eq!(list[0]["function"]["name"], "search_history");
        assert!(search_props.contains_key("regex"));
        assert!(search_props.contains_key("format"));
        assert_eq!(search_props["format"]["enum"], json!(["base64", "json"]));

        let trash_props = list[1]["function"]["parameters"]["properties"]
            .as_object()
            .unwrap();
        assert_eq!(list[1]["function"]["name"], "trash_history");
        assert!(!trash_props.contains_key("regex"));
        assert!(!trash_props.contains_key("format"));

        let ask = &list[2]["function"];
        assert_eq!(ask["name"], "ask_user");
        assert_eq!(ask["parameters"]["additionalProperties"], json!(false));
        assert_eq!(ask["parameters"]["required"], json!(["questions"]));
        let questions_schema = &ask["parameters"]["properties"]["questions"];
        assert_eq!(questions_schema["type"], "array");
        assert_eq!(questions_schema["minItems"], 1);
        assert_eq!(questions_schema["maxItems"], MAX_QUESTIONS);
        assert_eq!(
            questions_schema["items"]["additionalProperties"],
            json!(false)
        );
        assert_eq!(questions_schema["items"]["required"], json!(["title"]));
        assert_eq!(
            questions_schema["items"]["properties"]["options"]["maxItems"],
            MAX_QUESTION_OPTIONS
        );
    }

    #[test]
    fn search_history_accepts_regex_and_format_and_rejects_invalid_combinations() {
        // Format-only search.
        let Reply::Search(b64_filters) =
            call("search_history", json!({"format":"base64"})).unwrap()
        else {
            panic!()
        };
        let b64 = b64_filters.history_filter().unwrap();
        assert_eq!(b64.format, Some(HistoryContentFormat::Base64));
        assert!(!b64.regex);
        assert!(b64.query.is_empty());

        // Format + regex + field + source combined with AND.
        let Reply::Search(combined_filters) = call(
            "search_history",
            json!({
                "format": "json",
                "query": "error|warn",
                "regex": true,
                "field": "content",
                "source": "Code"
            }),
        )
        .unwrap() else {
            panic!()
        };
        let combined = combined_filters.history_filter().unwrap();
        assert_eq!(combined.format, Some(HistoryContentFormat::Json));
        assert!(combined.regex);
        assert_eq!(combined.query, "error|warn");
        assert_eq!(combined.field, HistoryMatchField::Content);
        assert_eq!(combined.source.as_deref(), Some("Code"));

        // Explicit regex: false with query is accepted and keeps literal matching.
        let Reply::Search(literal_filters) =
            call("search_history", json!({"query":"base64","regex":false})).unwrap()
        else {
            panic!()
        };
        assert!(!literal_filters.history_filter().unwrap().regex);

        // Serialized Filters includes regex and format keys for the frontend.
        let serialized = serde_json::to_value(&combined_filters).unwrap();
        assert_eq!(serialized["regex"], json!(true));
        assert_eq!(serialized["format"], json!("json"));

        // Invalid regex, regex without query, invalid format, and explicit nulls must be rejected.
        for args in [
            json!({"regex": true}),
            json!({"regex": false}),
            json!({"format": "base64", "regex": true}),
            json!({"query": "(unclosed", "regex": true}),
            json!({"query": "(?=lookahead)", "regex": true}),
            json!({"query": "(a)\\1", "regex": true}),
            json!({"query": "x", "regex": null}),
            json!({"query": "x", "regex": "true"}),
            json!({"format": null}),
            json!({"format": "xml"}),
            json!({"format": ""}),
            json!({"format": 123}),
        ] {
            for value in [json!(args.to_string()), args] {
                assert_eq!(
                    call("search_history", value.clone()),
                    Err(AiError::Response),
                    "expected search_history to reject {value}"
                );
            }
        }
    }

    #[test]
    fn trash_history_forbids_regex_and_format() {
        for args in [
            json!({"format": "base64"}),
            json!({"format": "json", "kind": "text"}),
            json!({"query": "foo|bar", "regex": true}),
            json!({"query": "foo", "regex": false}),
            json!({"query": "foo", "regex": null}),
            json!({"query": "foo", "format": null}),
        ] {
            for value in [json!(args.to_string()), args] {
                assert_eq!(
                    call("trash_history", value.clone()),
                    Err(AiError::Response),
                    "expected trash_history to reject {value}"
                );
            }
        }
    }

    #[test]
    fn ask_user_normalizes_questions_and_supports_free_text_and_choices() {
        let args = json!({
            "questions": [
                {
                    "title": "  Target\tformat?\n ",
                    "options": ["  JSON  ", "YAML\nfile", "TOML", "CSV", "TSV", "Markdown"]
                },
                {
                    "title": "  Extra   notes? "
                },
                {
                    "title": "Preferred   style?",
                    "options": ["Other", "其他"]
                }
            ]
        });
        for value in [json!(args.to_string()), args] {
            let Reply::Questions(questions) = call("ask_user", value).unwrap() else {
                panic!()
            };
            assert_eq!(
                questions,
                vec![
                    Question {
                        title: "Target format?".into(),
                        options: vec![
                            "JSON".into(),
                            "YAML file".into(),
                            "TOML".into(),
                            "CSV".into(),
                            "TSV".into(),
                            "Markdown".into(),
                        ],
                    },
                    Question {
                        title: "Extra notes?".into(),
                        options: vec![],
                    },
                    Question {
                        title: "Preferred style?".into(),
                        options: vec![],
                    },
                ]
            );
        }
        // Same option labels are allowed across different questions.
        let shared_options = json!({
            "questions": [
                {"title": "Include header?", "options": ["Yes", "No"]},
                {"title": "Include footer?", "options": ["Yes", "No"]}
            ]
        });
        assert!(matches!(
            call("ask_user", shared_options),
            Ok(Reply::Questions(q)) if q.len() == 2
        ));
    }

    #[test]
    fn ask_user_rejects_malformed_duplicate_oversized_or_non_object_arguments() {
        let long_title = "t".repeat(MAX_QUESTION_TITLE_BYTES + 1);
        let long_option = "o".repeat(MAX_QUESTION_OPTION_BYTES + 1);
        for args in [
            json!({}),
            json!({"questions": null}),
            json!({"questions": []}),
            json!({"questions": [
                {"title": "Q1"},
                {"title": "Q2"},
                {"title": "Q3"},
                {"title": "Q4"}
            ]}),
            json!({"questions": [{"title": "Q1"}], "extra": true}),
            json!({"questions": [{"title": "Q1", "allowOther": true}]}),
            json!([[{"title": "Q1"}]]),
            json!({"questions": [["Q1", ["A"]]]}),
            json!({"questions": ["Q1"]}),
            json!({"questions": [{"title": "   \t\n  "}]}),
            json!({"questions": [{"title": "Q1", "options": null}]}),
            json!({"questions": [{"title": "Q1", "options": "A"}]}),
            json!({"questions": [{"title": "Q1", "options": ["   "]}]}),
            json!({"questions": [{"title": "Q1", "options": [1, 2]}]}),
            json!({"questions": [{"title": "Q1", "options": ["1","2","3","4","5","6","7"]}]}),
            json!({"questions": [{"title": "Q1", "options": ["JSON", " json "]}]}),
            json!({"questions": [{"title": "Q1", "options": ["A  B", "A B"]}]}),
            json!({"questions": [{"title": "Pick one?"}, {"title": "pick   one?"}]}),
            json!({"questions": [{"title": "Q\0?"}]}),
            json!({"questions": [{"title": "Q1", "options": ["a\0b"]}]}),
            json!({"questions": [{"title": long_title}]}),
            json!({"questions": [{"title": "Q1", "options": [long_option]}]}),
            json!("not json"),
        ] {
            for value in [json!(args.to_string()), args] {
                assert_eq!(
                    call("ask_user", value.clone()),
                    Err(AiError::Response),
                    "expected ask_user to reject {value}"
                );
            }
        }
    }
}
