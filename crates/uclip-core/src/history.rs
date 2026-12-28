pub(crate) mod capture;
mod format;

pub use format::HistoryContentFormat;

use crate::{
    AppError, CapturePolicy, ChangeClipDeletion, ClipDeletionBatch, ClipDeletionSnapshot, ClipKind,
    ClipVersion, ErrorCode, HistoryItem, HistoryPage, HistoryQuery, QuickPasteMatch,
    QuickPasteMatchField, Storage, UpdateCapturePolicy,
};
use regex::{Regex, RegexBuilder};
use rusqlite::{
    params, params_from_iter, types::Value, Connection, OptionalExtension, Transaction,
    TransactionBehavior,
};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    cell::LazyCell,
    collections::HashSet,
    path::Path,
    str,
    sync::{Arc, LazyLock},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug)]
pub struct QuickPasteSlot {
    pub id: String,
    pub revision: String,
    pub item: crate::QuickPasteItem,
}

/// The cursor refers to a position in the unfiltered, ordered history snapshot.
#[derive(Debug, Clone)]
pub struct QuickPasteCursor {
    position: u32,
    revision: String,
}

#[derive(Debug)]
pub struct QuickPastePage {
    pub slots: Vec<QuickPasteSlot>,
    pub next: Option<QuickPasteCursor>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryMatchField {
    #[default]
    Any,
    Content,
    Note,
}

#[derive(Default, Debug, Clone)]
pub struct HistoryFilter {
    /// Read-only scan matches. An empty set matches nothing.
    pub ids: Option<Arc<HashSet<String>>>,
    pub marked_versions: Option<Arc<std::collections::HashMap<String, String>>>,
    pub excluded: Option<Arc<HashSet<String>>>,
    pub query: String,
    pub regex: bool,
    pub field: HistoryMatchField,
    pub format: Option<HistoryContentFormat>,
    pub kind: Option<ClipKind>,
    pub source: Option<String>,
    pub from_ms: Option<i64>,
    pub before_ms: Option<i64>,
    pub pinned: Option<bool>,
    pub collection: Option<String>,
}

struct HistoryWindowSpec<'a> {
    options: crate::workflow::SearchOptions,
    versions: Option<&'a mut Vec<ClipVersion>>,
    ids: Option<Arc<HashSet<String>>>,
    marked_versions: Option<Arc<std::collections::HashMap<String, String>>>,
    excluded: Option<Arc<HashSet<String>>>,
    item_id: Option<String>,
    query: String,
    // Ordinary search also matches host names and image labels. Structured filters
    // only operate on stored text, file paths and notes.
    field: Option<HistoryMatchField>,
    regex: bool,
    format: Option<HistoryContentFormat>,
    kind: Option<ClipKind>,
    pinned: Option<bool>,
    collection_id: Option<String>,
    collection_name: Option<String>,
    source: Option<String>,
    from_ms: Option<i64>,
    before_ms: Option<i64>,
    offset: u32,
    expected_revision: Option<String>,
}

impl HistoryWindowSpec<'_> {
    fn from_query(query: HistoryQuery) -> Self {
        Self {
            versions: None,
            options: Default::default(),
            ids: None,
            marked_versions: None,
            excluded: None,
            item_id: None,
            query: query.query,
            field: None,
            regex: query.regex,
            format: None,
            kind: query.kind,
            pinned: query.pinned_only.then_some(true),
            collection_id: query.collection_id,
            collection_name: None,
            source: None,
            from_ms: None,
            before_ms: None,
            offset: query.offset,
            expected_revision: query.expected_revision,
        }
    }

    fn from_filter(filter: HistoryFilter, offset: u32, expected_revision: Option<String>) -> Self {
        Self {
            versions: None,
            options: Default::default(),
            ids: filter.ids,
            marked_versions: filter.marked_versions,
            excluded: filter.excluded,
            item_id: None,
            query: filter.query,
            field: Some(filter.field),
            regex: filter.regex,
            format: filter.format,
            kind: filter.kind,
            pinned: filter.pinned,
            collection_id: None,
            collection_name: filter.collection,
            source: filter.source,
            from_ms: filter.from_ms,
            before_ms: filter.before_ms,
            offset,
            expected_revision,
        }
    }
}

#[derive(Clone, Copy)]
struct ClipDeletionPolicy {
    max_items: u32,
    enrolled: bool,
    allow_pinned: bool,
    allow_eviction: bool,
}

pub const MAX_TEXT_BYTES: usize = 22 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 8_388_608;
pub const MAX_HISTORY_ITEMS_PER_TAB: u32 = 30_000;
pub const MAX_HISTORY_ITEMS: u32 =
    MAX_HISTORY_ITEMS_PER_TAB * (crate::collections::MAX_COLLECTIONS + 1);
pub const PAGE_SIZE: usize = 25;
const HISTORY_PREVIEW_CHARS: usize = 300;
const HISTORY_PREVIEW_BYTES: usize = HISTORY_PREVIEW_CHARS * 4;
const SEARCH_CONTEXT_BEFORE: usize = 12;
const SEARCH_CONTEXT_AFTER: usize = 64;
const SEARCH_PREVIEW_BUDGET: std::time::Duration = std::time::Duration::from_millis(50);
const LOCAL_HISTORY_ORDER: &str = "max(sequence,paste_sequence)";
const REPLICA_HISTORY_ORDER: &str = "max(captured_at,pasted_at)";
pub(crate) const MAX_TRASH_ITEMS: u32 = MAX_HISTORY_ITEMS_PER_TAB;
const MAX_FULL_HISTORY_RESPONSE_BYTES: i64 = 128 * 1024 * 1024;
pub(crate) const MAX_LOCAL_HISTORY_BYTES: i64 = 128 * 1024 * 1024;

/// Only Rust platform adapters construct capture payloads. There is no arbitrary-payload IPC.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ClipPayload {
    Text(String),
    Image {
        width: u32,
        height: u32,
        #[serde(with = "serde_bytes")]
        rgba: Vec<u8>,
    },
    Files(Vec<String>),
}
impl ClipPayload {
    pub fn validate(&self) -> Result<(), AppError> {
        let valid = match self {
            Self::Text(text) => !text.is_empty() && text.len() <= MAX_TEXT_BYTES,
            Self::Image {
                width,
                height,
                rgba,
            } => {
                let pixels = u64::from(*width) * u64::from(*height);
                pixels > 0 && pixels <= MAX_IMAGE_PIXELS && pixels * 4 == rgba.len() as u64
            }
            Self::Files(paths) => {
                !paths.is_empty()
                    && paths.len() <= 256
                    && paths.iter().all(|path| {
                        !path.contains('\0') && path.len() <= 32768 && Path::new(path).is_absolute()
                    })
            }
        };
        if valid {
            Ok(())
        } else {
            Err(AppError::new(ErrorCode::LimitExceeded))
        }
    }
    pub fn fingerprint(&self) -> Vec<u8> {
        let mut hash = Sha256::new();
        match self {
            Self::Text(text) => return capture::text_fingerprint(text),
            Self::Image {
                width,
                height,
                rgba,
            } => {
                hash.update(b"image\0");
                hash.update(width.to_le_bytes());
                hash.update(height.to_le_bytes());
                hash.update(rgba);
            }
            Self::Files(files) => {
                hash.update(b"files\0");
                for path in files {
                    hash.update((path.len() as u64).to_le_bytes());
                    hash.update(path.as_bytes());
                }
            }
        }
        hash.finalize().to_vec()
    }
}

pub fn pattern(value: &str, literal: bool) -> Result<Regex, AppError> {
    if value.len() > 4096 {
        return Err(AppError::new(ErrorCode::InvalidPattern));
    }
    if literal {
        compile_pattern(&regex::escape(value))
    } else {
        compile_pattern(value)
    }
}

fn compile_pattern(expression: &str) -> Result<Regex, AppError> {
    RegexBuilder::new(expression)
        .case_insensitive(true)
        .size_limit(1024 * 1024)
        .dfa_size_limit(1024 * 1024)
        .build()
        .map_err(|_| AppError::new(ErrorCode::InvalidPattern))
}

fn spaced_ocr_pattern(literal: &Regex) -> Option<Regex> {
    // Windows OCR may insert spaces between Han characters. Expand the escaped
    // query once so existing OCR stays searchable without rewriting each image.
    static HAN_RUN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Han}{2,}").unwrap());
    let expression = HAN_RUN.replace_all(literal.as_str(), |run: &regex::Captures<'_>| {
        run[0]
            .chars()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join(r"[\p{Zs}\t]*")
    });
    match expression {
        Cow::Borrowed(_) => None,
        Cow::Owned(expanded) => compile_pattern(&expanded).ok(),
    }
}

pub(crate) fn valid_host(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.trim() == name
        && !name.chars().any(|ch| {
            ch.is_control() || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
fn kind_name(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Text => "text",
        ClipKind::Image => "image",
        ClipKind::Files => "files",
    }
}
fn parse_kind(kind: &str) -> rusqlite::Result<ClipKind> {
    match kind {
        "text" => Ok(ClipKind::Text),
        "image" => Ok(ClipKind::Image),
        "files" => Ok(ClipKind::Files),
        _ => Err(rusqlite::Error::InvalidQuery),
    }
}

pub(crate) fn read_capture_policy(
    connection: &rusqlite::Connection,
) -> Result<CapturePolicy, AppError> {
    Ok(connection.query_row(
        "SELECT enabled,exclude_pattern,max_items,revision,filter_short_text,min_chars,min_word_chars
         FROM capture_policy WHERE singleton=1",
        [],
        |row| {
            Ok(CapturePolicy {
                enabled: row.get(0)?,
                exclude_pattern: row.get(1)?,
                max_items: row.get(2)?,
                revision: row.get::<_, i64>(3)?.to_string(),
                short_text_filter: crate::ShortTextFilter {
                    enabled: row.get(4)?,
                    min_chars: row.get(5)?,
                    min_word_chars: row.get(6)?,
                },
            })
        },
    )?)
}

pub(crate) fn history_revision_number(connection: &rusqlite::Connection) -> Result<i64, AppError> {
    Ok(connection.query_row(
        "SELECT revision FROM history_meta WHERE singleton=1",
        [],
        |r| r.get::<_, i64>(0),
    )?)
}

pub(crate) fn read_history_revision(connection: &rusqlite::Connection) -> Result<String, AppError> {
    Ok(history_revision_number(connection)?.to_string())
}

pub(crate) fn read_clipboard_status_snapshot(
    connection: &rusqlite::Connection,
) -> Result<(CapturePolicy, String), AppError> {
    let snapshot = connection.unchecked_transaction()?;
    Ok((
        read_capture_policy(&snapshot)?,
        read_history_revision(&snapshot)?,
    ))
}

impl Storage {
    pub fn capture_policy(&self) -> Result<CapturePolicy, AppError> {
        read_capture_policy(&self.connection)
    }
    pub fn history_revision(&self) -> Result<String, AppError> {
        read_history_revision(&self.connection)
    }
    pub fn update_capture_policy(
        &mut self,
        request: UpdateCapturePolicy,
    ) -> Result<CapturePolicy, AppError> {
        pattern(&request.exclude_pattern, false)?;
        let filter = request.short_text_filter;
        if filter.is_some_and(|f| f.min_chars > 1000 || f.min_word_chars > 1000) {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let max_items = request.max_items.clamp(1, MAX_HISTORY_ITEMS_PER_TAB);
        let revision: i64 = request
            .expected_revision
            .parse()
            .map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
        if revision < 0 || revision == i64::MAX || revision.to_string() != request.expected_revision
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE capture_policy SET enabled=?1,exclude_pattern=?2,max_items=?3,revision=revision+1,
                filter_short_text=coalesce(?5,filter_short_text),
                min_chars=coalesce(?6,min_chars),min_word_chars=coalesce(?7,min_word_chars)
             WHERE singleton=1 AND revision=?4",
            params![request.enabled, request.exclude_pattern, max_items, revision,
                filter.map(|f| f.enabled), filter.map(|f| f.min_chars), filter.map(|f| f.min_word_chars)],
        )?;
        if changed != 1 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if !crate::replica::enrolled(&tx)?
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM clips WHERE deleted=0 AND collection IS NOT NULL
             GROUP BY collection HAVING count(*)>?1)",
                [max_items],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        prune(&tx, max_items, None)?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        self.capture_policy()
    }
    pub fn capture(&mut self, payload: ClipPayload) -> Result<Option<String>, AppError> {
        self.capture_with_source(payload, None)
    }
    pub fn capture_with_source(
        &mut self,
        payload: ClipPayload,
        source_app: Option<String>,
    ) -> Result<Option<String>, AppError> {
        self.capture_formatted(payload, source_app, Default::default())
    }
    pub(crate) fn capture_formatted(
        &mut self,
        payload: ClipPayload,
        source_app: Option<String>,
        formats: crate::workflow::Formats,
    ) -> Result<Option<String>, AppError> {
        self.save_payload(payload, true, None, source_app, formats)
            .map(|clip| clip.map(|clip| clip.id))
    }
    pub fn create_text(&mut self, text: String) -> Result<String, AppError> {
        self.create_text_in_collection(text, None)
    }
    pub fn create_text_in_collection(
        &mut self,
        text: String,
        collection_id: Option<String>,
    ) -> Result<String, AppError> {
        self.create_clip(ClipPayload::Text(text), collection_id)
    }

    pub fn create_clip(
        &mut self,
        payload: ClipPayload,
        collection_id: Option<String>,
    ) -> Result<String, AppError> {
        self.create_clip_version(payload, collection_id)
            .map(|clip| clip.id)
    }

    pub fn create_clip_version(
        &mut self,
        payload: ClipPayload,
        collection_id: Option<String>,
    ) -> Result<ClipVersion, AppError> {
        self.save_payload(payload, false, collection_id, None, Default::default())?
            .ok_or_else(|| AppError::new(ErrorCode::Excluded))
    }
    fn save_payload(
        &mut self,
        payload: ClipPayload,
        captured: bool,
        collection_id: Option<String>,
        source_app: Option<String>,
        formats: crate::workflow::Formats,
    ) -> Result<Option<ClipVersion>, AppError> {
        if source_app.as_ref().is_some_and(|name| {
            name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control)
        }) {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        payload.validate()?;
        let (kind, text, data, width, height, count) = match &payload {
            ClipPayload::Text(text) => (ClipKind::Text, text.clone(), vec![], None, None, 0),
            ClipPayload::Image {
                width,
                height,
                rgba,
            } => (
                ClipKind::Image,
                String::new(),
                rgba.clone(),
                Some(*width),
                Some(*height),
                0,
            ),
            ClipPayload::Files(files) => (
                ClipKind::Files,
                serde_json::to_string(files).map_err(|_| AppError::new(ErrorCode::InvalidInput))?,
                vec![],
                None,
                None,
                files.len() as u32,
            ),
        };
        let fingerprint = payload.fingerprint();
        let text_key = match &payload {
            ClipPayload::Text(text) if captured => Some(capture::text_key(text, &fingerprint)),
            _ => None,
        };
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let policy = read_capture_policy(&tx)?;
        if (captured
            && (!policy.enabled
                || matches!(&payload, ClipPayload::Text(text) if policy.short_text_filter.excludes(text))))
            || !allowed_by_capture_policy(&payload, &policy)?
        {
            return Ok(None);
        }
        // Fingerprints are not identities. Only the unclassified, unpinned capture scope deduplicates.
        if let Some(id) = &collection_id {
            crate::collections::ensure_collection(&tx, id)?;
        }
        let existing: Option<String> = if let Some(key) = &text_key {
            // A library can already contain multiple variants. Prefer an exact
            // match, then the most recent capture, without deleting other IDs.
            tx.query_row(
                "SELECT c.id FROM capture_text_keys k JOIN clips c ON c.id=k.id
                 WHERE k.key=?1 AND c.kind='text' AND c.origin='capture'
                   AND c.pinned=0 AND c.deleted=0 AND c.collection IS NULL
                   AND NOT EXISTS (SELECT 1 FROM replica_local_clips l WHERE l.id=c.id)
                 ORDER BY c.fingerprint=?2 DESC,c.captured_at DESC,c.sequence DESC,c.id LIMIT 1",
                params![key.as_ref(), fingerprint],
                |row| row.get(0),
            )
            .optional()?
        } else if captured {
            tx.query_row("SELECT id FROM clips WHERE fingerprint=?1 AND origin='capture' AND pinned=0 AND deleted=0 AND collection IS NULL
                AND NOT EXISTS (SELECT 1 FROM replica_local_clips l WHERE l.id=clips.id)
                AND NOT EXISTS (SELECT 1 FROM replica_files f,replica_state s WHERE f.id=clips.id AND f.device<>s.device) LIMIT 1", [&fingerprint], |r| r.get(0)).optional()?
        } else {
            None
        };
        let sequence: i64 = tx.query_row(
            "SELECT revision+1 FROM history_meta WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        let is_new = existing.is_none();
        let id = existing.unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let previous_bytes = history_payload_bytes(&tx)?;
        let revision: i64 = tx.query_row(
            "INSERT INTO clips(id,kind,text,data,width,height,file_count,fingerprint,captured_at,sequence,origin,collection,revision,source_app,source_host)
             VALUES(?1,?2,?3,X'',?4,?5,?6,?7,?8,?9,?10,?11,0,?12,?13)
             ON CONFLICT(id) DO UPDATE SET text=excluded.text,fingerprint=excluded.fingerprint,
                captured_at=excluded.captured_at,sequence=excluded.sequence,revision=clips.revision+1,source_app=excluded.source_app,source_host=excluded.source_host
             RETURNING revision",
            params![id, kind_name(kind), text, width, height, count, fingerprint, now(), sequence, if captured {"capture"} else {"manual"}, collection_id, source_app, self.source_host],
            |row| row.get(0),
        )?;
        if kind == ClipKind::Text {
            if formats
                .html
                .as_ref()
                .is_some_and(|s| s.len() > MAX_TEXT_BYTES)
                || formats
                    .rtf
                    .as_ref()
                    .is_some_and(|s| s.len() > MAX_TEXT_BYTES)
            {
                return Err(AppError::new(ErrorCode::LimitExceeded));
            }
            if formats.html.is_some() || formats.rtf.is_some() {
                tx.execute("INSERT INTO clip_formats(id,html,rtf) VALUES(?,?,?) ON CONFLICT(id) DO UPDATE SET html=excluded.html,rtf=excluded.rtf",params![id,formats.html,formats.rtf])?;
            } else if !is_new {
                tx.execute("DELETE FROM clip_formats WHERE id=?", [&id])?;
            }
        }
        if is_new {
            if let Some(key) = text_key {
                capture::set_text_key(&tx, &id, &key)?;
            }
            set_clip_blob(&tx, &id, &data)?;
        }
        if let Some(collection) = collection_id.as_deref() {
            ensure_tab_capacity(&tx, policy.max_items, Some(collection))?;
        }
        prune(&tx, policy.max_items, Some(&id))?;
        enforce_local_payload_budget(&tx, previous_bytes, &id, "[]")?;
        check_change_budget(&tx)?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(Some(ClipVersion {
            id,
            expected_revision: revision.to_string(),
        }))
    }
    pub fn history(&self, query: HistoryQuery) -> Result<HistoryPage, AppError> {
        self.history_window(query, false, None)
    }

    pub fn history_window(
        &self,
        query: HistoryQuery,
        trash: bool,
        count: Option<u32>,
    ) -> Result<HistoryPage, AppError> {
        Self::history_window_on(&self.connection, query, trash, count)
    }

    pub(crate) fn history_window_on(
        connection: &rusqlite::Connection,
        query: HistoryQuery,
        trash: bool,
        count: Option<u32>,
    ) -> Result<HistoryPage, AppError> {
        if count.is_some() && query.expected_revision.is_none() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let snapshot = connection.unchecked_transaction()?;
        Self::history_in_snapshot_on(
            &snapshot,
            HistoryWindowSpec::from_query(query),
            trash,
            count,
            None,
            None,
            || true,
        )
        .map(|(page, _)| page)
    }

    pub(crate) fn history_position_on(
        connection: &rusqlite::Connection,
        query: HistoryQuery,
        trash: bool,
        id: &str,
    ) -> Result<Option<u32>, AppError> {
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let snapshot = connection.unchecked_transaction()?;
        Self::history_in_snapshot_on(
            &snapshot,
            HistoryWindowSpec::from_query(query),
            trash,
            None,
            None,
            Some(id),
            || true,
        )
        .map(|(_, position)| position)
    }

    pub fn filter_history(
        &self,
        filter: HistoryFilter,
        limit: u32,
    ) -> Result<HistoryPage, AppError> {
        Self::filter_history_on(&self.connection, filter, limit)
    }

    pub(crate) fn filter_history_on(
        connection: &rusqlite::Connection,
        filter: HistoryFilter,
        limit: u32,
    ) -> Result<HistoryPage, AppError> {
        Self::filter_history_window_on(connection, filter, 0, None, Some(limit), || true)
    }

    /// Capture membership for an explicit follow-up in the same read transaction
    /// as the displayed page. Only the page contains previews or other content.
    pub(crate) fn filter_history_snapshot_on(
        connection: &Connection,
        filter: HistoryFilter,
        limit: u32,
    ) -> Result<(HistoryPage, Vec<ClipVersion>), AppError> {
        if filter.regex && filter.query.is_empty() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let snapshot = connection.unchecked_transaction()?;
        let mut versions = Vec::new();
        let mut spec = HistoryWindowSpec::from_filter(filter, 0, None);
        spec.versions = Some(&mut versions);
        let (page, _) =
            Self::history_in_snapshot_on(&snapshot, spec, false, Some(limit), None, None, || true)?;
        Ok((page, versions))
    }

    pub(crate) fn filter_history_window_on(
        connection: &rusqlite::Connection,
        filter: HistoryFilter,
        offset: u32,
        expected_revision: Option<String>,
        count: Option<u32>,
        is_current: impl Fn() -> bool,
    ) -> Result<HistoryPage, AppError> {
        if filter.regex && filter.query.is_empty() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let snapshot = connection.unchecked_transaction()?;
        Self::history_in_snapshot_on(
            &snapshot,
            HistoryWindowSpec::from_filter(filter, offset, expected_revision),
            false,
            count,
            None,
            None,
            is_current,
        )
        .map(|(page, _)| page)
    }

    /// Read a cancellable window and optionally publish an ordered prefix for the first page.
    pub fn search_history(
        &self,
        query: HistoryQuery,
        trash: bool,
        count: Option<u32>,
        on_first_page: Option<impl FnOnce(HistoryPage)>,
        is_current: impl Fn() -> bool,
    ) -> Result<HistoryPage, AppError> {
        Self::search_history_on(
            &self.connection,
            query,
            trash,
            count,
            on_first_page,
            is_current,
        )
    }

    pub(crate) fn search_history_on(
        connection: &rusqlite::Connection,
        query: HistoryQuery,
        trash: bool,
        count: Option<u32>,
        on_first_page: Option<impl FnOnce(HistoryPage)>,
        is_current: impl Fn() -> bool,
    ) -> Result<HistoryPage, AppError> {
        Self::search_history_excluding_on(
            connection,
            query,
            trash,
            count,
            None,
            Default::default(),
            on_first_page,
            is_current,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn search_history_excluding_on(
        connection: &rusqlite::Connection,
        query: HistoryQuery,
        trash: bool,
        count: Option<u32>,
        excluded: Option<Arc<HashSet<String>>>,
        options: crate::workflow::SearchOptions,
        on_first_page: Option<impl FnOnce(HistoryPage)>,
        is_current: impl Fn() -> bool,
    ) -> Result<HistoryPage, AppError> {
        if (count.is_some() && query.expected_revision.is_none())
            || (on_first_page.is_some() && (query.offset != 0 || count.is_some()))
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let snapshot = connection.unchecked_transaction()?;
        let mut spec = HistoryWindowSpec::from_query(query);
        spec.excluded = excluded;
        if !options.source.is_empty() {
            spec.source = Some(options.source.clone())
        }
        spec.from_ms = options.since;
        spec.options = options;
        Self::history_in_snapshot_on(
            &snapshot,
            spec,
            trash,
            count,
            on_first_page.map(|publish| Box::new(publish) as Box<dyn FnOnce(HistoryPage)>),
            None,
            is_current,
        )
        .map(|(page, _)| page)
    }

    pub(crate) fn history_content(
        &self,
        query: HistoryQuery,
        count: u32,
    ) -> Result<Vec<(HistoryItem, ClipPayload)>, AppError> {
        let snapshot = self.connection.unchecked_transaction()?;
        let (page, _) = Self::history_in_snapshot_on(
            &snapshot,
            HistoryWindowSpec::from_query(query),
            false,
            Some(count),
            None,
            None,
            || true,
        )?;
        let mut remaining = MAX_FULL_HISTORY_RESPONSE_BYTES;
        page.items
            .into_iter()
            .map(|item| {
                let size: i64 = snapshot.query_row(
                    "SELECT length(CAST(c.text AS BLOB))+length(c.data)+coalesce((SELECT length(b.data) FROM clip_blobs b WHERE b.id=c.id),0)
                     FROM clips c WHERE c.id=?1",
                    [&item.id],
                    |row| row.get(0),
                )?;
                if size > remaining {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
                remaining -= size;
                let payload = Self::read_active_clip(&snapshot, &item.id, None)?;
                Ok((item, payload))
            })
            .collect()
    }

    fn history_in_snapshot_on(
        connection: &rusqlite::Connection,
        mut spec: HistoryWindowSpec<'_>,
        trash: bool,
        count: Option<u32>,
        mut on_first_page: Option<Box<dyn FnOnce(HistoryPage) + '_>>,
        locate_id: Option<&str>,
        is_current: impl Fn() -> bool,
    ) -> Result<(HistoryPage, Option<u32>), AppError> {
        if count.is_some_and(|count| !(1..=1000).contains(&count))
            || (trash
                && (spec.pinned.is_some()
                    || spec.collection_id.is_some()
                    || spec.collection_name.is_some()))
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        if !is_current() {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let limit = count.map_or(PAGE_SIZE, |count| count as usize);
        let started = std::time::Instant::now();
        let revision = read_history_revision(connection)?;
        if spec
            .expected_revision
            .as_ref()
            .is_some_and(|v| *v != revision)
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let synchronized = crate::replica::enrolled(connection)?;
        let max_offset = if synchronized {
            MAX_HISTORY_ITEMS + MAX_TRASH_ITEMS + crate::replica::MAX_ENTITIES
        } else {
            MAX_HISTORY_ITEMS
        };
        if spec.offset > max_offset {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let order = if synchronized {
            REPLICA_HISTORY_ORDER
        } else {
            LOCAL_HISTORY_ORDER
        };
        let opts = &spec.options;
        let matcher = (!spec.query.is_empty())
            .then(|| {
                if opts.fuzzy && !spec.regex {
                    if spec.query.chars().count() > 128 {
                        return Err(AppError::new(ErrorCode::InvalidPattern));
                    }
                    let expression = spec
                        .query
                        .chars()
                        .map(|c| regex::escape(&c.to_string()))
                        .collect::<Vec<_>>()
                        .join("(?s:.*?)");
                    pattern(&expression, false)
                } else {
                    pattern(&spec.query, !spec.regex)
                }
            })
            .transpose()?;
        let ocr_matcher = LazyCell::new(|| {
            matcher
                .as_ref()
                .filter(|_| !spec.regex && !opts.fuzzy && !spec.query.is_ascii())
                .and_then(spaced_ocr_pattern)
        });
        let source_matcher = spec
            .source
            .as_deref()
            .filter(|source| !source.is_empty())
            .map(|source| pattern(source, true))
            .transpose()?;
        let preview_matcher = matcher.as_ref().and_then(|regex| {
            if !spec.regex {
                return Some((regex, false));
            }
            let hir = regex_syntax::Parser::new().parse(regex.as_str()).ok()?;
            let props = hir.properties();
            (props.maximum_len() != Some(0)).then_some((regex, props.minimum_len() == Some(0)))
        });
        let mut preview_budget = SEARCH_PREVIEW_BUDGET;
        if matcher.is_none() {
            on_first_page = None;
        }
        let mut filter = String::from("deleted=?");
        let mut values = vec![Value::Integer(i64::from(trash))];
        match opts.used.as_str() {
            "used" => filter.push_str(" AND last_used_at IS NOT NULL"),
            "pasted" => filter.push_str(" AND pasted_at>0"),
            "" | "all" => (),
            _ => return Err(AppError::new(ErrorCode::InvalidInput)),
        }
        if !opts.tag.is_empty() {
            filter.push_str(" AND EXISTS(SELECT 1 FROM json_each(clips.labels,'$.tags') WHERE value=? COLLATE NOCASE)");
            values.push(Value::Text(opts.tag.clone()));
        }
        match opts.kind.as_str() {
            "links"=>filter.push_str(" AND kind='text' AND (ltrim(text) LIKE 'http://%' OR ltrim(text) LIKE 'https://%')"),
            "text"|"image"|"files"=>{filter.push_str(" AND kind=?");values.push(Value::Text(opts.kind.clone()));}
            ""|"all"=>(),_=>return Err(AppError::new(ErrorCode::InvalidInput))
        }
        if let Some(id) = spec.item_id {
            filter.push_str(" AND id=?");
            values.push(Value::Text(id));
        }
        if let Some(pinned) = spec.pinned {
            filter.push_str(" AND pinned=?");
            values.push(Value::Integer(i64::from(pinned)));
        }
        if let Some(id) = &spec.collection_id {
            crate::collections::ensure_collection(connection, id)?;
            filter.push_str(" AND collection=?");
            values.push(Value::Text(id.clone()));
        } else if let Some(name) = &spec.collection_name {
            let collection_id: Option<String> = connection
                .query_row(
                    "SELECT id FROM collections WHERE deleted=0 AND name=?1",
                    [name],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(id) = collection_id else {
                return Ok((
                    HistoryPage {
                        items: Vec::new(),
                        total: 0,
                        revision,
                    },
                    None,
                ));
            };
            filter.push_str(" AND collection=?");
            values.push(Value::Text(id));
        }
        if spec.format.is_some() {
            filter.push_str(" AND kind='text'");
        }
        if let Some(kind) = spec.kind {
            filter.push_str(" AND kind=?");
            values.push(Value::Text(kind_name(kind).into()));
        }
        if let Some(from_ms) = spec.from_ms {
            filter.push_str(" AND captured_at>=?");
            values.push(Value::Integer(from_ms));
        }
        if let Some(before_ms) = spec.before_ms {
            filter.push_str(" AND captured_at<?");
            values.push(Value::Integer(before_ms));
        }
        if source_matcher.is_some() {
            filter.push_str(" AND source_app IS NOT NULL");
        }
        let needs_full_text = matcher.is_some() || spec.format.is_some();
        let row_filtered = needs_full_text
            || source_matcher.is_some()
            || spec.ids.is_some()
            || spec.marked_versions.is_some()
            || spec.excluded.is_some()
            || spec.versions.is_some();
        // Without a text filter SQLite can locate the record using just the
        // ordered IDs. A filtered lookup uses the same matching loop as a page.
        if let Some(id) = locate_id.filter(|_| !row_filtered) {
            values.push(Value::Text(id.to_owned()));
            let position = connection.query_row(
                &format!(
                    "SELECT pos FROM (
                        SELECT id, row_number() OVER (ORDER BY pinned DESC,{order} DESC,id) - 1 AS pos
                        FROM clips WHERE {filter}
                     ) WHERE id=? LIMIT 1"
                ),
                params_from_iter(&values),
                |row| row.get(0),
            ).optional()?;
            return Ok((
                HistoryPage {
                    items: Vec::new(),
                    total: 0,
                    revision,
                },
                position,
            ));
        }
        let mut position = None;
        let mut total = 0;
        let paging = if !row_filtered {
            total = connection.query_row(
                &format!("SELECT count(*) FROM clips WHERE {filter}"),
                params_from_iter(&values),
                |row| row.get(0),
            )?;
            values.push(Value::Integer(limit as i64));
            values.push(Value::Integer(i64::from(spec.offset)));
            "LIMIT ? OFFSET ?"
        } else {
            ""
        };
        let text_column = if !needs_full_text {
            // SQLite text substr stops at NUL. A byte prefix holds the first
            // HISTORY_PREVIEW_CHARS UTF-8 characters, including embedded NULs.
            Cow::Owned(format!(
                "CASE WHEN kind='text' THEN substr(CAST(text AS BLOB),1,{HISTORY_PREVIEW_BYTES})
                      WHEN kind='files' THEN text ELSE '' END"
            ))
        } else {
            Cow::Borrowed("text")
        };
        let recognized = if matcher.is_some() && spec.field.is_none() {
            // Only images have OCR. Avoid a lookup in clip_formats for every text or file row.
            "CASE WHEN kind='image' THEN (SELECT ocr FROM clip_formats WHERE id=clips.id) END"
        } else {
            "NULL"
        };
        let mut statement = connection.prepare(&format!(
            "SELECT id,kind,{text_column},captured_at,last_used_at,width,height,file_count,revision,origin,pinned,collection,source_app,note,source_host,labels,{recognized}
             FROM clips WHERE {filter} ORDER BY pinned DESC,{order} DESC,id {paging}"
        ))?;
        let mut rows = statement.query(params_from_iter(&values))?;
        let mut items = vec![];
        let mut original_position = 0;
        while let Some(row) = rows.next()? {
            if !is_current() {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            let elapsed = started.elapsed();
            if elapsed > std::time::Duration::from_secs(2) {
                return Err(AppError::new(ErrorCode::QueryTimeout));
            }
            if spec.ids.is_some() || spec.marked_versions.is_some() {
                let id = row
                    .get_ref(0)?
                    .as_str()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?;
                if spec.ids.as_ref().is_some_and(|ids| !ids.contains(id)) {
                    continue;
                }
                if let Some(versions) = &spec.marked_versions {
                    let Some(expected) = versions.get(id) else {
                        continue;
                    };
                    if row.get::<_, i64>(8)?.to_string() != *expected {
                        continue;
                    }
                }
            }
            if let Some(regex) = source_matcher.as_ref() {
                let matches_source = row
                    .get_ref(12)?
                    .as_str()
                    .is_ok_and(|app| regex.is_match(app));
                if !matches_source {
                    continue;
                }
            }
            original_position += 1;
            if let Some(excluded) = &spec.excluded {
                let id = row
                    .get_ref(0)?
                    .as_str()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?;
                if excluded.contains(id) {
                    continue;
                }
            }
            if on_first_page.is_some()
                && !items.is_empty()
                && (items.len() == limit || elapsed >= std::time::Duration::from_millis(30))
            {
                if let Some(publish) = on_first_page.take() {
                    publish(HistoryPage {
                        items: items.clone(),
                        total,
                        revision: revision.clone(),
                    });
                }
            }
            if let Some(versions) = spec.versions.as_mut().filter(|_| !needs_full_text) {
                versions.push(ClipVersion {
                    id: row.get(0)?,
                    expected_revision: row.get::<_, i64>(8)?.to_string(),
                });
            }
            if row_filtered && !needs_full_text && (total < spec.offset || items.len() >= limit) {
                total += 1;
                continue;
            }
            let kind = parse_kind(
                row.get_ref(1)?
                    .as_str()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?,
            )?;
            let bytes = row
                .get_ref(2)?
                .as_bytes()
                .map_err(|_| AppError::new(ErrorCode::Storage))?;
            let text = decode_preview_text(bytes, !needs_full_text && kind == ClipKind::Text)?;
            let paths = (kind == ClipKind::Files)
                .then(|| serde_json::from_str::<Vec<String>>(text))
                .transpose()
                .map_err(|_| AppError::new(ErrorCode::Storage))?;
            let searchable = match (kind, paths.as_ref(), matcher.is_some()) {
                (ClipKind::Image, _, _) => Cow::Owned(format!(
                    "图片 {} × {}",
                    row.get::<_, Option<u32>>(5)?.unwrap_or(0),
                    row.get::<_, Option<u32>>(6)?.unwrap_or(0)
                )),
                (_, Some(paths), true) => Cow::Owned(paths.join("\n")),
                _ => Cow::Borrowed(text),
            };
            let note: Option<String> = row.get(13)?;
            let matches_content = spec.field != Some(HistoryMatchField::Note)
                && (kind != ClipKind::Image || spec.field.is_none())
                && matcher
                    .as_ref()
                    .is_some_and(|regex| regex.is_match(&searchable));
            let searchable_note = note
                .as_deref()
                .filter(|_| spec.field != Some(HistoryMatchField::Content));
            let source_host = row.get_ref(14)?.as_str().ok();
            if matcher.as_ref().is_some_and(|regex| {
                !(matches_content
                    || searchable_note.is_some_and(|note| regex.is_match(note))
                    || (spec.field.is_none()
                        && (source_host.is_some_and(|host| regex.is_match(host))
                            || (kind == ClipKind::Image
                                && row
                                    .get_ref(16)
                                    .ok()
                                    .and_then(|r| r.as_str().ok())
                                    .is_some_and(|ocr| {
                                        ocr_matcher.as_ref().unwrap_or(regex).is_match(ocr)
                                    }))
                            || row
                                .get_ref(15)
                                .ok()
                                .and_then(|r| r.as_str().ok())
                                .and_then(|raw| crate::workflow::Labels::parse(Some(raw)).ok())
                                .is_some_and(|labels| {
                                    regex.is_match(&labels.title)
                                        || labels.tags.iter().any(|tag| regex.is_match(tag))
                                }))))
            }) {
                continue;
            }
            if spec
                .format
                .is_some_and(|format| !format::matches_content_format(text, format))
            {
                continue;
            }
            if let Some(versions) = spec.versions.as_mut().filter(|_| needs_full_text) {
                versions.push(ClipVersion {
                    id: row.get(0)?,
                    expected_revision: row.get::<_, i64>(8)?.to_string(),
                });
            }
            if let Some(id) = locate_id {
                if row
                    .get_ref(0)?
                    .as_bytes()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?
                    == id.as_bytes()
                {
                    position = Some(total);
                    break;
                }
                total += 1;
                continue;
            }
            if !row_filtered || (total >= spec.offset && items.len() < limit) {
                let preview: String = if let Some(paths) = paths {
                    paths
                        .iter()
                        .map(|path| {
                            if path.starts_with('/') {
                                path.rsplit('/').find(|part| !part.is_empty())
                            } else {
                                path.rsplit(['/', '\\']).find(|part| !part.is_empty())
                            }
                            .unwrap_or_default()
                        })
                        .collect::<Vec<_>>()
                        .join("、")
                        .chars()
                        .take(HISTORY_PREVIEW_CHARS)
                        .collect()
                } else {
                    searchable.chars().take(HISTORY_PREVIEW_CHARS).collect()
                };
                let (match_preview, match_ranges) = preview_matcher
                    .filter(|(_, can_match_empty)| !can_match_empty || !preview_budget.is_zero())
                    .and_then(|(regex, can_match_empty)| {
                        let started = std::time::Instant::now();
                        let keep_scanning = || {
                            is_current() && (!can_match_empty || started.elapsed() < preview_budget)
                        };
                        let preview = matches_content
                            .then(|| search_preview(regex, &searchable, keep_scanning))
                            .flatten()
                            .or_else(|| {
                                searchable_note
                                    .and_then(|note| search_preview(regex, note, keep_scanning))
                            });
                        if can_match_empty {
                            preview_budget = preview_budget.saturating_sub(started.elapsed());
                        }
                        preview
                    })
                    .map_or_else(|| (None, Vec::new()), |(text, ranges)| (Some(text), ranges));
                let labels = crate::workflow::Labels::parse(row.get_ref(15)?.as_str().ok())?;
                items.push(HistoryItem {
                    custom_title: (!labels.title.is_empty()).then_some(labels.title),
                    tags: (!labels.tags.is_empty()).then_some(labels.tags),
                    id: row.get(0)?,
                    kind,
                    manual: row.get::<_, String>(9)? == "manual",
                    source_app: row.get(12)?,
                    source_host: source_host.map(str::to_owned),
                    note,
                    original_position: matcher.as_ref().map(|_| original_position),
                    pinned: row.get(10)?,
                    collection_id: row.get(11)?,
                    match_preview,
                    match_ranges,
                    preview,
                    captured_at: row.get::<_, i64>(3)?.to_string(),
                    last_used_at: row.get::<_, Option<i64>>(4)?.map(|v| v.to_string()),
                    width: row.get(5)?,
                    height: row.get(6)?,
                    file_count: row.get(7)?,
                    revision: row.get::<_, i64>(8)?.to_string(),
                });
            }
            if row_filtered {
                total += 1;
            }
        }
        Ok((
            HistoryPage {
                items,
                total,
                revision,
            },
            position,
        ))
    }
    pub fn quick_paste_slots(
        &self,
        include_pinned: bool,
        limit: u32,
    ) -> Result<Vec<QuickPasteSlot>, AppError> {
        Self::quick_paste_slots_on(&self.connection, include_pinned, limit)
    }

    pub(crate) fn quick_paste_slots_on(
        connection: &rusqlite::Connection,
        include_pinned: bool,
        limit: u32,
    ) -> Result<Vec<QuickPasteSlot>, AppError> {
        if !(crate::QUICK_PASTE_MIN_ITEMS..=crate::QUICK_PASTE_MAX_ITEMS).contains(&limit) {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        Self::query_quick_paste_slots(connection, include_pinned, limit, None, None, || true)
            .map(|page| page.slots)
    }

    /// Resolve a single active version for actions, independent of the main window's filters.
    pub(crate) fn quick_paste_item_on(
        connection: &Connection,
        clip: ClipVersion,
    ) -> Result<HistoryItem, AppError> {
        let snapshot = connection.unchecked_transaction()?;
        let mut spec = HistoryWindowSpec::from_filter(HistoryFilter::default(), 0, None);
        spec.item_id = Some(clip.id);
        let (mut page, _) =
            Self::history_in_snapshot_on(&snapshot, spec, false, Some(1), None, None, || true)?;
        page.items
            .pop()
            .filter(|item| item.revision == clip.expected_revision)
            .ok_or_else(|| AppError::new(ErrorCode::Conflict))
    }

    pub(crate) fn query_quick_paste_slots(
        connection: &rusqlite::Connection,
        include_pinned: bool,
        limit: u32,
        matcher: Option<&Regex>,
        cursor: Option<QuickPasteCursor>,
        is_current: impl Fn() -> bool,
    ) -> Result<QuickPastePage, AppError> {
        if !is_current() {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let started = std::time::Instant::now();
        let snapshot = connection.unchecked_transaction()?;
        let revision = read_history_revision(&snapshot)?;
        if cursor.as_ref().is_some_and(|c| c.revision != revision) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let offset = cursor.map_or(0, |c| c.position);
        let searching = matcher.is_some();
        // An empty search browses all active records using just the preview projection.
        let matcher = matcher.filter(|m| !m.as_str().is_empty());
        let order = if crate::replica::enrolled(&snapshot)? {
            REPLICA_HISTORY_ORDER
        } else {
            LOCAL_HISTORY_ORDER
        };
        let filter = if include_pinned {
            "deleted=0"
        } else {
            "deleted=0 AND pinned=0"
        };
        let (projection, paging) = if matcher.is_some() {
            (
                Cow::Borrowed("text, file_count, note, width, height"),
                "LIMIT -1 OFFSET ?1",
            )
        } else {
            // Opening the panel only needs one path, even for a large file group.
            (
                Cow::Owned(format!(
                    "CASE WHEN kind='text' THEN substr(CAST(text AS BLOB),1,{HISTORY_PREVIEW_BYTES})
                          WHEN kind='files' THEN json_extract(text,'$[0]') ELSE X'' END, file_count"
                )),
                "LIMIT ?1 OFFSET ?2",
            )
        };
        let mut statement = snapshot.prepare(&format!(
            "SELECT id, revision, kind, {projection}, pinned, source_app, captured_at, source_host, origin FROM clips
             WHERE {filter} ORDER BY {order} DESC,id {paging}",
        ))?;
        let mut rows = if matcher.is_some() {
            statement.query([offset])?
        } else {
            statement.query([limit + u32::from(searching), offset])?
        };
        let mut slots = Vec::with_capacity(limit as usize);
        let mut original_position = offset;
        let mut next = None;
        while let Some(row) = rows.next()? {
            original_position += 1;
            let kind = parse_kind(&row.get::<_, String>(2)?)?;
            let text = if matches!(kind, ClipKind::Text | ClipKind::Files) {
                let bytes = row
                    .get_ref(3)?
                    .as_bytes()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?;
                decode_preview_text(bytes, matcher.is_none() && kind == ClipKind::Text)?
            } else {
                ""
            };
            let paths = if kind == ClipKind::Files && matcher.is_some() {
                serde_json::from_str::<Vec<String>>(text)
                    .map_err(|_| AppError::new(ErrorCode::Storage))?
            } else {
                Vec::new()
            };
            let mut file_path = paths.first().map_or(text, String::as_str);
            let search_match = if let Some(matcher) = matcher.filter(|r| !r.as_str().is_empty()) {
                if !is_current() {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                if started.elapsed() > std::time::Duration::from_secs(2) {
                    return Err(AppError::new(ErrorCode::QueryTimeout));
                }
                // Quick Paste uses a non-empty literal, so a matching field always
                // has a highlight. Collect its excerpt instead of scanning twice.
                let preview = |field, value: &str| {
                    search_preview(matcher, value, &is_current).map(|(preview, ranges)| {
                        QuickPasteMatch {
                            field,
                            preview,
                            ranges,
                        }
                    })
                };
                let content = match kind {
                    ClipKind::Text => preview(QuickPasteMatchField::Content, text),
                    ClipKind::Files => paths.iter().find_map(|path| {
                        let hit = preview(QuickPasteMatchField::Content, path)?;
                        file_path = path;
                        Some(hit)
                    }),
                    ClipKind::Image => preview(
                        QuickPasteMatchField::Content,
                        &format!(
                            "图片 {} × {}",
                            row.get::<_, Option<u32>>(6)?.unwrap_or(0),
                            row.get::<_, Option<u32>>(7)?.unwrap_or(0)
                        ),
                    ),
                };
                let note = row.get_ref("note")?.as_str().ok();
                let host = row.get_ref("source_host")?.as_str().ok();
                let hit = content
                    .or_else(|| note.and_then(|n| preview(QuickPasteMatchField::Note, n)))
                    .or_else(|| host.and_then(|h| preview(QuickPasteMatchField::Host, h)));
                if !is_current() {
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                if hit.is_none() {
                    continue;
                }
                hit
            } else {
                None
            };
            // Look ahead to a real match, not just the next row. Resume immediately
            // before that match so sparse searches never scan the gap twice.
            if slots.len() == limit as usize {
                next = Some(QuickPasteCursor {
                    position: original_position - 1,
                    revision,
                });
                break;
            }
            slots.push(QuickPasteSlot {
                id: row.get(0)?,
                revision: row.get::<_, i64>(1)?.to_string(),
                item: crate::QuickPasteItem {
                    manual: row
                        .get_ref("origin")?
                        .as_str()
                        .is_ok_and(|origin| origin == "manual"),
                    pinned: row.get("pinned")?,
                    source_app: row.get("source_app")?,
                    source_host: row.get("source_host")?,
                    captured_at: row.get::<_, i64>("captured_at")?.to_string(),
                    kind,
                    search_match,
                    text: match kind {
                        ClipKind::Text => text.chars().take(HISTORY_PREVIEW_CHARS).collect(),
                        ClipKind::Files => file_path.to_owned(),
                        ClipKind::Image => String::new(),
                    },
                    file_count: row.get(4)?,
                    thumbnail: None,
                    original_position: matcher.map(|_| original_position),
                },
            });
        }
        Ok(QuickPastePage { slots, next })
    }

    pub fn read_quick_paste_slot(&self, id: &str, revision: &str) -> Result<ClipPayload, AppError> {
        Self::read_clip_version_on(&self.connection, id, revision)
    }

    pub(crate) fn read_clip_version_on(
        connection: &rusqlite::Connection,
        id: &str,
        revision: &str,
    ) -> Result<ClipPayload, AppError> {
        let snapshot = connection.unchecked_transaction()?;
        Self::read_active_clip(&snapshot, id, Some(mutation_revision(revision)?))
    }

    pub fn read_clip(&self, id: &str) -> Result<ClipPayload, AppError> {
        self.read_clip_in_history(id, None)
    }

    pub fn read_clip_in_history(
        &self,
        id: &str,
        expected_revision: Option<&str>,
    ) -> Result<ClipPayload, AppError> {
        Self::read_clip_in_history_on(&self.connection, id, expected_revision)
    }

    pub(crate) fn read_clip_in_history_on(
        connection: &rusqlite::Connection,
        id: &str,
        expected_revision: Option<&str>,
    ) -> Result<ClipPayload, AppError> {
        let snapshot = connection.unchecked_transaction()?;
        if let Some(revision) = expected_revision {
            if read_history_revision(&snapshot)? != revision {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }
        Self::read_active_clip(&snapshot, id, None)
    }

    pub fn editable_content(
        &self,
        clip: crate::ClipVersion,
    ) -> Result<crate::EditableContent, AppError> {
        Self::editable_content_on(&self.connection, &clip)
    }

    pub(crate) fn editable_content_on(
        connection: &rusqlite::Connection,
        clip: &crate::ClipVersion,
    ) -> Result<crate::EditableContent, AppError> {
        let snapshot = connection.unchecked_transaction()?;
        Self::read_editable_content(&snapshot, clip)
    }

    fn read_editable_content(
        connection: &rusqlite::Connection,
        clip: &crate::ClipVersion,
    ) -> Result<crate::EditableContent, AppError> {
        if crate::replica::remote_file(connection, &clip.id)?.is_some() {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        match Self::read_active_clip(
            connection,
            &clip.id,
            Some(mutation_revision(&clip.expected_revision)?),
        )? {
            ClipPayload::Text(text) => Ok(crate::EditableContent::Text(text)),
            ClipPayload::Files(files) => Ok(crate::EditableContent::Files(files)),
            ClipPayload::Image { .. } => Err(AppError::new(ErrorCode::Restricted)),
        }
    }

    pub fn edit_clip(&mut self, request: crate::EditClip) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current = Self::read_editable_content(&tx, &request.clip)?;
        let (payload, text, count) = match (current, request.content) {
            (crate::EditableContent::Text(before), crate::EditableContent::Text(text))
                if before != text =>
            {
                (ClipPayload::Text(text.clone()), text, 0)
            }
            (crate::EditableContent::Files(before), crate::EditableContent::Files(paths))
                if before != paths =>
            {
                let text = serde_json::to_string(&paths)
                    .map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
                let count = paths.len();
                (ClipPayload::Files(paths), text, count)
            }
            _ => return Err(AppError::new(ErrorCode::InvalidInput)),
        };
        let policy = read_capture_policy(&tx)?;
        if !validate_save_payload(&payload, &policy)? {
            return Err(AppError::new(ErrorCode::Excluded));
        }
        let id = request.clip.id;
        let fingerprint = payload.fingerprint();
        let previous_bytes = history_payload_bytes(&tx)?;
        if tx.execute(
            "UPDATE clips SET text=?1,file_count=?2,fingerprint=?3,captured_at=?4,revision=revision+1 WHERE id=?5 AND deleted=0 AND revision=?6",
            params![text, count as u32, fingerprint, now(), id, mutation_revision(&request.clip.expected_revision)?],
        )? != 1 {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if let ClipPayload::Text(text) = &payload {
            tx.execute(
                "UPDATE capture_text_keys SET key=?1 WHERE id=?2",
                params![capture::text_key(text, &fingerprint).as_ref(), id],
            )?;
        }
        prune(&tx, policy.max_items, Some(&id))?;
        enforce_local_payload_budget(&tx, previous_bytes, &id, "[]")?;
        check_change_budget(&tx)?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn update_clip_note(
        &mut self,
        request: crate::UpdateClipNote,
    ) -> Result<crate::ClipNoteSnapshot, AppError> {
        if uuid::Uuid::parse_str(&request.id).is_err() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let revision = mutation_revision(&request.expected_revision)?;
        let note = normalize_note(request.note.as_deref())?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(i64, Option<String>)> = tx
            .query_row(
                "SELECT revision,note FROM clips WHERE id=?1 AND deleted=0",
                [&request.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (current_revision, existing_note) =
            current.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if current_revision != revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if existing_note == note {
            return Ok(crate::ClipNoteSnapshot {
                id: request.id,
                revision: current_revision.to_string(),
                note,
            });
        }
        tx.execute(
            "UPDATE clips SET note=?1,revision=revision+1 WHERE id=?2 AND revision=?3",
            params![note, request.id, revision],
        )?;
        check_change_budget(&tx)?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(crate::ClipNoteSnapshot {
            id: request.id,
            revision: (revision + 1).to_string(),
            note,
        })
    }

    pub(crate) fn read_active_clip(
        connection: &rusqlite::Connection,
        id: &str,
        revision: Option<i64>,
    ) -> Result<ClipPayload, AppError> {
        if uuid::Uuid::parse_str(id).is_err() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let row = connection
            .query_row(
                "SELECT c.kind,c.text,coalesce(b.data,c.data),c.width,c.height,c.revision
                 FROM clips c LEFT JOIN clip_blobs b ON b.id=c.id
                 WHERE c.id=?1 AND c.deleted=0",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, Option<u32>>(3)?,
                        r.get::<_, Option<u32>>(4)?,
                        r.get::<_, i64>(5)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if revision.is_some_and(|revision| revision != row.5) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let payload = match row.0.as_str() {
            "text" => ClipPayload::Text(row.1),
            "files" => ClipPayload::Files(
                serde_json::from_str(&row.1).map_err(|_| AppError::new(ErrorCode::Storage))?,
            ),
            "image" => ClipPayload::Image {
                width: row.3.ok_or_else(|| AppError::new(ErrorCode::Storage))?,
                height: row.4.ok_or_else(|| AppError::new(ErrorCode::Storage))?,
                rgba: row.2,
            },
            _ => return Err(AppError::new(ErrorCode::Storage)),
        };
        match &payload {
            ClipPayload::Files(paths)
                if crate::replica::remote_file(connection, id)?.is_some()
                    && crate::replica::portable_paths(paths) => {}
            _ => payload.validate()?,
        }
        Ok(payload)
    }
    /// Build one bounded clipboard publication in caller-specified display order.
    pub fn read_clips(&self, ids: &[String]) -> Result<ClipPayload, AppError> {
        self.clipboard_payload(ids, None, None, Vec::new())
    }

    pub fn clipboard_payload(
        &self,
        ids: &[String],
        history_revision: Option<&str>,
        slot_revision: Option<&str>,
        staged: Vec<crate::FileReplacement>,
    ) -> Result<ClipPayload, AppError> {
        Self::clipboard_payload_on(
            &self.connection,
            ids,
            history_revision,
            slot_revision,
            staged,
        )
    }

    pub(crate) fn clipboard_payload_on(
        connection: &rusqlite::Connection,
        ids: &[String],
        history_revision: Option<&str>,
        slot_revision: Option<&str>,
        staged: Vec<crate::FileReplacement>,
    ) -> Result<ClipPayload, AppError> {
        validate_clip_ids(ids)?;
        let snapshot = connection.unchecked_transaction()?;
        if let Some(revision) = history_revision {
            if read_history_revision(&snapshot)? != revision {
                return Err(AppError::new(ErrorCode::Conflict));
            }
        }
        let slot_revision = slot_revision.map(mutation_revision).transpose()?;
        if slot_revision.is_some() && ids.len() != 1 {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let mut staged = staged
            .into_iter()
            .map(|file| (file.id.clone(), file))
            .collect::<std::collections::HashMap<_, _>>();
        let mut read = |id: &str| -> Result<ClipPayload, AppError> {
            let original = Self::read_active_clip(&snapshot, id, slot_revision)?;
            if matches!(original, ClipPayload::Files(_)) {
                if let Some(ticket) = crate::replica::remote_file(&snapshot, id)? {
                    let file = staged
                        .remove(id)
                        .ok_or_else(|| AppError::new(ErrorCode::FilePeerOffline))?;
                    if file.ticket != ticket {
                        return Err(AppError::new(ErrorCode::Conflict));
                    }
                    let payload = ClipPayload::Files(file.paths);
                    payload.validate()?;
                    return Ok(payload);
                }
                crate::replica::verify_local_file(&snapshot, id)?;
            }
            if staged.contains_key(id) {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            Ok(original)
        };
        let mut payload = read(&ids[0])?;
        for id in &ids[1..] {
            match (&mut payload, read(id)?) {
                (ClipPayload::Text(text), ClipPayload::Text(next)) => {
                    if text.len() + 1 + next.len() > MAX_TEXT_BYTES {
                        return Err(AppError::new(ErrorCode::LimitExceeded));
                    }
                    text.push('\n');
                    text.push_str(&next);
                }
                (ClipPayload::Files(files), ClipPayload::Files(next)) => files.extend(next),
                _ => return Err(AppError::new(ErrorCode::Restricted)),
            }
            payload.validate()?;
        }
        Ok(payload)
    }

    pub fn remote_file_tickets(
        &self,
        ids: Vec<String>,
    ) -> Result<Vec<(String, crate::FileTicket)>, AppError> {
        validate_clip_ids(&ids)?;
        let mut files = Vec::new();
        for id in ids {
            if let Some(ticket) = crate::replica::remote_file(&self.connection, &id)? {
                files.push((id, ticket));
            }
        }
        Ok(files)
    }

    pub fn change_clip_deletion(
        &mut self,
        request: ChangeClipDeletion,
    ) -> Result<ClipDeletionSnapshot, AppError> {
        self.change_one_clip_deletion(
            request.id,
            Some(&request.expected_revision),
            request.deleted,
        )
    }

    pub(crate) fn delete_clip(&mut self, id: String) -> Result<ClipDeletionSnapshot, AppError> {
        self.change_one_clip_deletion(id, None, true)
    }

    fn change_one_clip_deletion(
        &mut self,
        id: String,
        expected_revision: Option<&str>,
        deleted: bool,
    ) -> Result<ClipDeletionSnapshot, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let policy = read_capture_policy(&tx)?;
        let enrolled = crate::replica::enrolled(&tx)?;
        let deletion_policy = ClipDeletionPolicy {
            max_items: policy.max_items,
            enrolled,
            allow_pinned: true,
            allow_eviction: true,
        };
        let mut tracker = LocalDeletionTracker::default();
        let (changed, _) = Self::set_clip_deletion(
            &tx,
            id,
            expected_revision,
            deleted,
            deletion_policy,
            &mut tracker,
        )?;
        tx.commit()?;
        Ok(changed)
    }

    pub fn change_clip_deletions(
        &mut self,
        requests: Vec<ChangeClipDeletion>,
    ) -> Result<ClipDeletionBatch, AppError> {
        if requests.is_empty() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let mut tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let policy = read_capture_policy(&tx)?;
        let enrolled = crate::replica::enrolled(&tx)?;
        let deletion_policy = ClipDeletionPolicy {
            max_items: policy.max_items,
            enrolled,
            allow_pinned: true,
            allow_eviction: true,
        };
        let mut tracker = LocalDeletionTracker::default();
        let mut completed = Vec::with_capacity(requests.len());
        let mut failure = None;
        for request in requests {
            // Roll back a failed item while keeping the successful prefix undoable.
            let item = tx.savepoint()?;
            match Self::set_clip_deletion(
                &item,
                request.id,
                Some(&request.expected_revision),
                request.deleted,
                deletion_policy,
                &mut tracker,
            ) {
                Ok((changed, update)) => {
                    item.commit()?;
                    if let Some(update) = update {
                        tracker.apply(update);
                    }
                    completed.push(changed);
                }
                Err(error) => {
                    item.finish()?;
                    failure = Some(error);
                    break;
                }
            }
        }
        tx.commit()?;
        Ok(ClipDeletionBatch { completed, failure })
    }

    /// Apply exactly one reviewed snapshot, without partial commits or eviction of unrelated records.
    pub fn trash_previewed(
        &mut self,
        expected_revision: String,
        clips: Vec<ClipVersion>,
    ) -> Result<u32, AppError> {
        let expected_revision = mutation_revision(&expected_revision)?;
        if clips.is_empty() || clips.len() > 100 {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        {
            let mut seen = std::collections::HashSet::with_capacity(clips.len());
            for clip in &clips {
                if uuid::Uuid::parse_str(&clip.id).is_err() || !seen.insert(clip.id.as_str()) {
                    return Err(AppError::new(ErrorCode::InvalidInput));
                }
                mutation_revision(&clip.expected_revision)?;
            }
        }
        if expected_revision.checked_add(clips.len() as i64).is_none() {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if history_revision_number(&tx)? != expected_revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let policy = read_capture_policy(&tx)?;
        let enrolled = crate::replica::enrolled(&tx)?;
        let deletion_policy = ClipDeletionPolicy {
            max_items: policy.max_items,
            enrolled,
            allow_pinned: false,
            allow_eviction: false,
        };
        let mut tracker = LocalDeletionTracker::default();
        let count = clips.len() as u32;
        for clip in clips {
            let (_, update) = Self::set_clip_deletion(
                &tx,
                clip.id,
                Some(&clip.expected_revision),
                true,
                deletion_policy,
                &mut tracker,
            )?;
            if let Some(update) = update {
                tracker.apply(update);
            }
        }
        if enrolled && trash_count(&tx)? > MAX_TRASH_ITEMS {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        tx.commit()?;
        Ok(count)
    }

    fn set_clip_deletion(
        tx: &Connection,
        id: String,
        expected_revision: Option<&str>,
        target_deleted: bool,
        policy: ClipDeletionPolicy,
        tracker: &mut LocalDeletionTracker,
    ) -> Result<(ClipDeletionSnapshot, Option<LocalDeletionUpdate>), AppError> {
        if uuid::Uuid::parse_str(&id).is_err() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let expected_revision = expected_revision.map(mutation_revision).transpose()?;
        let current: Option<(i64, bool, bool, Option<String>)> = tx
            .prepare_cached("SELECT revision,deleted,pinned,collection FROM clips WHERE id=?1")?
            .query_row([&id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?;
        let (revision, deleted, pinned, old_collection) =
            current.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if expected_revision.is_some_and(|expected| expected != revision)
            || deleted == target_deleted
        {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if !policy.allow_pinned && pinned {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        let next_collection = if !target_deleted {
            match &old_collection {
                Some(id) => {
                    let exists: bool = tx
                        .prepare_cached(
                            "SELECT EXISTS(SELECT 1 FROM collections WHERE id=?1 AND deleted=0)",
                        )?
                        .query_row([id], |row| row.get(0))?;
                    exists.then(|| id.clone())
                }
                None => None,
            }
        } else {
            old_collection.clone()
        };
        let replica_delta = policy
            .enrolled
            .then(|| crate::replica::clip_deletion_capacity_delta(tx, &id))
            .transpose()?;
        // Pre-populate cached local counts before UPDATE so a rolled-back savepoint never leaves stale counts.
        let local_before = if !policy.enrolled {
            let trash = tracker.trash_count(tx)?;
            let unclassified = tracker.active_count(tx, None)?;
            let target_active = if !target_deleted {
                Some(tracker.active_count(tx, next_collection.as_deref())?)
            } else {
                None
            };
            Some((trash, unclassified, target_active))
        } else {
            None
        };
        if target_deleted {
            tx.prepare_cached(
                "UPDATE clips SET deleted=1,revision=revision+1 WHERE id=?1 AND revision=?2",
            )?
            .execute(params![id, revision])?;
        } else {
            tx.prepare_cached(
                "UPDATE clips SET deleted=0,revision=revision+1,collection=?3 WHERE id=?1 AND revision=?2",
            )?
            .execute(params![id, revision, next_collection])?;
        }
        let local_update = if let Some(delta) = replica_delta {
            if delta.increases_entities || delta.increases_bytes {
                crate::replica::check_capacity(tx)?;
            }
            None
        } else {
            let (base_trash, base_unclassified, target_active) =
                local_before.expect("local counts loaded when not enrolled");
            if let Some(active) = target_active {
                // Undo must never evict another active record to make room.
                if active >= policy.max_items {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
            }
            let mut next_trash = if target_deleted {
                base_trash + 1
            } else {
                base_trash.saturating_sub(1)
            };
            let mut next_unclassified = if target_deleted {
                base_unclassified.saturating_sub(u32::from(old_collection.is_none()))
            } else {
                base_unclassified + u32::from(next_collection.is_none())
            };
            // Retained deleted payloads have a bounded count.
            // Keep the record just changed so a successful delete always starts undoable.
            let trash_excess = next_trash.saturating_sub(MAX_TRASH_ITEMS);
            if trash_excess > 0 {
                if !policy.allow_eviction {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
                let removed = tx
                    .prepare_cached(
                        "DELETE FROM clips WHERE id IN (
                            SELECT id FROM clips WHERE deleted=1 AND id<>?1
                            ORDER BY sequence,id LIMIT ?2
                        )",
                    )?
                    .execute(params![id, trash_excess])?;
                if removed != trash_excess as usize {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
                next_trash -= removed as u32;
            }
            let excess = next_unclassified.saturating_sub(policy.max_items);
            if excess > 0 {
                if !policy.allow_eviction {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
                let removed = tx
                    .prepare_cached(
                        "DELETE FROM clips WHERE id IN (
                            SELECT id FROM clips WHERE origin='capture' AND deleted=0 AND pinned=0
                            AND collection IS NULL AND id<>?1
                            ORDER BY sequence,id LIMIT ?2
                        )",
                    )?
                    .execute(params![id, excess])?;
                if removed != excess as usize {
                    return Err(AppError::new(ErrorCode::LimitExceeded));
                }
                next_unclassified -= removed as u32;
            }
            let collection_change = if target_deleted {
                old_collection.map(|id| (id, false))
            } else {
                next_collection.map(|id| (id, true))
            };
            Some(LocalDeletionUpdate {
                trash_count: next_trash,
                unclassified_count: next_unclassified,
                collection_change,
            })
        };
        tx.prepare_cached("UPDATE history_meta SET revision=revision+1 WHERE singleton=1")?
            .execute([])?;
        Ok((
            ClipDeletionSnapshot {
                id,
                revision: (revision + 1).to_string(),
                deleted: target_deleted,
            },
            local_update,
        ))
    }

    pub fn purge_trash(&mut self, request: crate::PurgeTrash) -> Result<u32, AppError> {
        use crate::PurgeTrash::{All, Selected};
        let (revision, ids) = match request {
            Selected(request) => (request.expected_revision, Some(request.ids)),
            All(request) => (request.expected_revision, None),
        };
        let revision = mutation_revision(&revision)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx.query_row(
            "SELECT revision FROM history_meta WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        if current != revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let removed = if let Some(ids) = ids {
            if ids.is_empty()
                || ids.len() > 1000
                || ids.iter().any(|id| uuid::Uuid::parse_str(id).is_err())
            {
                return Err(AppError::new(ErrorCode::InvalidInput));
            }
            let ids_json =
                serde_json::to_string(&ids).map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
            let removed = tx.execute(
                "DELETE FROM clips WHERE deleted=1 AND id IN (SELECT value FROM json_each(?1))",
                [ids_json],
            )?;
            if removed != ids.len() {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            removed
        } else {
            tx.execute("DELETE FROM clips WHERE deleted=1", [])?
        };
        if removed > 0 {
            check_change_budget(&tx)?;
            tx.execute(
                "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
                [],
            )?;
        }
        tx.commit()?;
        Ok(removed as u32)
    }

    pub fn change_clip_pin(
        &mut self,
        request: crate::ChangeClipPin,
    ) -> Result<crate::ClipPinSnapshot, AppError> {
        if uuid::Uuid::parse_str(&request.id).is_err() {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        let revision = mutation_revision(&request.expected_revision)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(i64, bool)> = tx
            .query_row(
                "SELECT revision,pinned FROM clips WHERE id=?1 AND deleted=0",
                [&request.id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (current_revision, pinned) =
            current.ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if current_revision != revision || pinned == request.pinned {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        tx.execute(
            "UPDATE clips SET pinned=?1,revision=revision+1 WHERE id=?2 AND revision=?3",
            params![request.pinned, request.id, revision],
        )?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(crate::ClipPinSnapshot {
            id: request.id,
            revision: (revision + 1).to_string(),
            pinned: request.pinned,
        })
    }

    pub fn deduplicate_pinned(
        &mut self,
        request: crate::DeduplicatePinned,
    ) -> Result<crate::DeduplicationSnapshot, AppError> {
        let revision = mutation_revision(&request.expected_revision)?;
        let policy = self.capture_policy()?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx.query_row(
            "SELECT revision FROM history_meta WHERE singleton=1",
            [],
            |r| r.get(0),
        )?;
        if current != revision {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        // Fingerprints narrow the candidates; exact typed payload equality decides deletion.
        // Keep every pinned identity, including multiple pinned copies of the same payload.
        let removed = tx.execute(
            "UPDATE clips AS candidate SET deleted=1,revision=revision+1
            WHERE candidate.deleted=0 AND candidate.pinned=0 AND EXISTS (
                SELECT 1 FROM clips AS keeper
                WHERE keeper.deleted=0 AND keeper.pinned=1
                  AND keeper.fingerprint=candidate.fingerprint
                  AND keeper.kind=candidate.kind AND keeper.text=candidate.text
                  AND coalesce((SELECT data FROM clip_blobs WHERE id=keeper.id),keeper.data)
                    = coalesce((SELECT data FROM clip_blobs WHERE id=candidate.id),candidate.data)
                  AND keeper.width IS candidate.width
                  AND keeper.height IS candidate.height AND keeper.file_count=candidate.file_count
                  AND (keeper.kind<>'files' OR
                    coalesce((SELECT device FROM replica_files WHERE id=keeper.id),
                                     (SELECT device FROM replica_state WHERE singleton=1)) =
                    coalesce((SELECT device FROM replica_files WHERE id=candidate.id),
                                     (SELECT device FROM replica_state WHERE singleton=1)))
            )",
            [],
        )? as u32;
        if removed > 0 {
            // Same bounded deletion-payload retention as ordinary deletion.
            prune(&tx, policy.max_items, None)?;
            tx.execute(
                "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
                [],
            )?;
        }
        tx.commit()?;
        Ok(crate::DeduplicationSnapshot {
            removed,
            revision: (revision + i64::from(removed > 0)).to_string(),
        })
    }

    pub fn mark_used(&mut self, id: &str) -> Result<(), AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE clips SET last_used_at=?1,revision=revision+1 WHERE id=?2 AND deleted=0",
            params![now(), id],
        )? != 1
        {
            return Err(AppError::new(ErrorCode::NotFound));
        }
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn promote_pasted(&mut self, ids: &[String]) -> Result<(), AppError> {
        validate_clip_ids(ids)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::promote_pasted_in(&tx, ids)?;
        tx.commit()?;
        Ok(())
    }

    // The caller has already checked either selection limits or queue membership.
    pub(crate) fn promote_pasted_in(tx: &Transaction<'_>, ids: &[String]) -> Result<(), AppError> {
        let revision = history_revision_number(tx)?;
        let last_revision = revision
            .checked_add(ids.len() as i64)
            .ok_or_else(|| AppError::new(ErrorCode::LimitExceeded))?;
        let wall_time = now();
        // A capture or edit with a skewed clock must not advance the paste clock of other items.
        let latest: Option<i64> = tx.query_row(
            "SELECT max(pasted_at) FROM clips WHERE pasted_at>0 AND pasted_at<=?1",
            [crate::replica::paste_time_ceiling(wall_time)],
            |row| row.get(0),
        )?;
        let pasted_at = latest
            .unwrap_or(0)
            .max(wall_time)
            .checked_add(1)
            .ok_or_else(|| AppError::new(ErrorCode::LimitExceeded))?;
        if pasted_at
            .checked_add(ids.len() as i64 - 1)
            .is_none_or(|last| last > crate::replica::MAX_REPLICA_PASTE_TIME)
        {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        {
            let mut promote = tx.prepare_cached(
                "UPDATE clips SET paste_sequence=?1,pasted_at=?2 WHERE id=?3 AND deleted=0",
            )?;
            // Promote the first pasted row last so a batch keeps its order in the list.
            for (index, id) in ids.iter().rev().enumerate() {
                let index = index as i64;
                if promote.execute(params![revision + 1 + index, pasted_at + index, id])? != 1 {
                    return Err(AppError::new(ErrorCode::NotFound));
                }
            }
        }
        tx.execute(
            "UPDATE history_meta SET revision=?1 WHERE singleton=1",
            [last_revision],
        )?;
        Ok(())
    }
}

pub(crate) fn migrate_paste_order(tx: &Transaction<'_>) -> Result<(), AppError> {
    let has_paste_order: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('clips') WHERE name='pasted_at')",
        [],
        |row| row.get(0),
    )?;
    if !has_paste_order {
        tx.execute_batch(
            "ALTER TABLE clips ADD COLUMN paste_sequence INTEGER NOT NULL DEFAULT 0;
             ALTER TABLE clips ADD COLUMN pasted_at INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    for (name, columns, order) in [
        (
            "clips_local_history_order",
            "deleted,pinned DESC",
            LOCAL_HISTORY_ORDER,
        ),
        (
            "clips_local_kind_order",
            "deleted,kind,pinned DESC",
            LOCAL_HISTORY_ORDER,
        ),
        (
            "clips_collection_order",
            "collection,deleted,pinned DESC",
            LOCAL_HISTORY_ORDER,
        ),
        ("clips_local_quick_order", "deleted", LOCAL_HISTORY_ORDER),
        (
            "clips_replica_order",
            "deleted,pinned DESC",
            REPLICA_HISTORY_ORDER,
        ),
        (
            "clips_replica_kind_order",
            "deleted,kind,pinned DESC",
            REPLICA_HISTORY_ORDER,
        ),
        (
            "clips_replica_collection_order",
            "collection,deleted,pinned DESC",
            REPLICA_HISTORY_ORDER,
        ),
        (
            "clips_replica_quick_order",
            "deleted",
            REPLICA_HISTORY_ORDER,
        ),
    ] {
        tx.execute_batch(&format!(
            "DROP INDEX IF EXISTS {name}; CREATE INDEX {name} ON clips({columns},{order} DESC,id);"
        ))?;
    }
    Ok(())
}
#[derive(Default)]
struct LocalDeletionTracker {
    trash_count: Option<u32>,
    active_counts: std::collections::HashMap<Option<String>, u32>,
}

struct LocalDeletionUpdate {
    trash_count: u32,
    unclassified_count: u32,
    collection_change: Option<(String, bool)>,
}

impl LocalDeletionTracker {
    fn trash_count(&mut self, tx: &Connection) -> Result<u32, AppError> {
        if let Some(count) = self.trash_count {
            return Ok(count);
        }
        let count = trash_count(tx)?;
        self.trash_count = Some(count);
        Ok(count)
    }

    fn active_count(&mut self, tx: &Connection, collection: Option<&str>) -> Result<u32, AppError> {
        let key = collection.map(str::to_owned);
        if let Some(&count) = self.active_counts.get(&key) {
            return Ok(count);
        }
        let count: u32 = tx
            .prepare_cached("SELECT count(*) FROM clips WHERE collection IS ?1 AND deleted=0")?
            .query_row([collection], |row| row.get(0))?;
        self.active_counts.insert(key, count);
        Ok(count)
    }

    fn apply(&mut self, update: LocalDeletionUpdate) {
        self.trash_count = Some(update.trash_count);
        self.active_counts.insert(None, update.unclassified_count);
        if let Some((collection, added)) = update.collection_change {
            if let Some(count) = self.active_counts.get_mut(&Some(collection)) {
                if added {
                    *count = count.saturating_add(1);
                } else {
                    *count = count.saturating_sub(1);
                }
            }
        }
    }
}

fn search_preview(
    regex: &Regex,
    text: &str,
    keep_scanning: impl Fn() -> bool,
) -> Option<(String, Vec<(u32, u32)>)> {
    let mut scanner = regex.find_iter(text);
    let mut matches = std::iter::from_fn(|| keep_scanning().then(|| scanner.next()).flatten());
    let first = matches.by_ref().find(|m| !m.is_empty())?;
    let start = text[..first.start()]
        .char_indices()
        .rev()
        .nth(SEARCH_CONTEXT_BEFORE - 1)
        .map_or(0, |(offset, _)| offset);
    let limit = text[start..]
        .char_indices()
        .nth(HISTORY_PREVIEW_CHARS - 2)
        .map_or(text.len(), |(offset, _)| start + offset);
    let match_end = first.end().min(limit);
    let end = text[match_end..limit]
        .char_indices()
        .nth(SEARCH_CONTEXT_AFTER)
        .map_or(limit, |(offset, _)| match_end + offset);
    let mut excerpt = String::with_capacity(end - start + 6);
    if start != 0 {
        excerpt.push('…');
    }
    excerpt.push_str(&text[start..end]);
    if end != text.len() {
        excerpt.push('…');
    }
    let prefix = u32::from(start != 0);
    let offset = |byte| prefix + text[start..byte].encode_utf16().count() as u32;
    let ranges = std::iter::once(first)
        .chain(matches)
        .take_while(|m| m.start() < end)
        .filter(|m| !m.is_empty())
        .take(30)
        .map(|m| (offset(m.start()), offset(m.end().min(end))))
        .collect();
    Some((excerpt, ranges))
}

fn decode_preview_text(bytes: &[u8], byte_prefixed: bool) -> Result<&str, AppError> {
    match str::from_utf8(bytes) {
        Err(error)
            if byte_prefixed
                && bytes.len() == HISTORY_PREVIEW_BYTES
                && error.error_len().is_none() =>
        {
            // The byte prefix can end partway through a later character.
            str::from_utf8(&bytes[..error.valid_up_to()])
        }
        result => result,
    }
    .map_err(|_| AppError::new(ErrorCode::Storage))
}

fn validate_clip_ids(ids: &[String]) -> Result<(), AppError> {
    if ids.is_empty()
        || ids.len() > 100
        || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        || ids.iter().any(|id| uuid::Uuid::parse_str(id).is_err())
    {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    Ok(())
}

pub(crate) fn normalize_note(value: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.len() > crate::MAX_CLIP_NOTE_BYTES
        || trimmed.chars().count() > crate::MAX_CLIP_NOTE_CHARS
        || trimmed
            .chars()
            .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    Ok(Some(trimmed.to_owned()))
}

pub(crate) fn mutation_revision(value: &str) -> Result<i64, AppError> {
    let revision: i64 = value
        .parse()
        .map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
    if revision < 0 || revision == i64::MAX || revision.to_string() != value {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    Ok(revision)
}
fn prune(tx: &Connection, max: u32, keep: Option<&str>) -> Result<(), AppError> {
    prune_protecting(tx, max, keep, "[]")
}

pub(crate) fn migrate_payload_usage(tx: &Transaction<'_>) -> Result<(), AppError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS history_usage (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            payload_bytes INTEGER NOT NULL CHECK(payload_bytes>=0)
         ) STRICT;
         INSERT OR REPLACE INTO history_usage SELECT 1,coalesce(sum(length(CAST(text AS BLOB))+length(data)),0) FROM clips;
         CREATE TRIGGER IF NOT EXISTS history_usage_insert AFTER INSERT ON clips BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+length(CAST(NEW.text AS BLOB))+length(NEW.data) WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS history_usage_update AFTER UPDATE OF text,data ON clips BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+length(CAST(NEW.text AS BLOB))+length(NEW.data)
              -length(CAST(OLD.text AS BLOB))-length(OLD.data) WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS history_usage_delete AFTER DELETE ON clips BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes-length(CAST(OLD.text AS BLOB))-length(OLD.data) WHERE singleton=1;
         END;",
    )?;
    Ok(())
}

pub(crate) fn set_clip_blob(tx: &Connection, id: &str, data: &[u8]) -> Result<(), AppError> {
    if data.is_empty() {
        tx.prepare_cached("DELETE FROM clip_blobs WHERE id=?1")?
            .execute([id])?;
    } else {
        tx.prepare_cached(
            "INSERT INTO clip_blobs(id,data) VALUES(?1,?2)
             ON CONFLICT(id) DO UPDATE SET data=excluded.data",
        )?
        .execute(params![id, data])?;
    }
    Ok(())
}

pub(crate) fn migrate_clip_blobs(tx: &Transaction<'_>) -> Result<(), AppError> {
    let had_change_trigger: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='clips_change_update')",
        [],
        |row| row.get(0),
    )?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS clip_blobs (
            id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
            data BLOB NOT NULL
         ) STRICT;
         CREATE TRIGGER IF NOT EXISTS clip_blobs_usage_insert AFTER INSERT ON clip_blobs BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+length(NEW.data) WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS clip_blobs_usage_update AFTER UPDATE OF data ON clip_blobs BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+length(NEW.data)-length(OLD.data) WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS clip_blobs_usage_delete AFTER DELETE ON clip_blobs BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes-length(OLD.data) WHERE singleton=1;
         END;
         CREATE INDEX IF NOT EXISTS clips_local_kind_order
            ON clips(deleted,kind,pinned DESC,sequence DESC,id);
         CREATE INDEX IF NOT EXISTS clips_replica_kind_order
            ON clips(deleted,kind,pinned DESC,captured_at DESC,id);
         CREATE INDEX IF NOT EXISTS clips_replica_collection_order
            ON clips(collection,deleted,pinned DESC,captured_at DESC,id);",
    )?;
    if had_change_trigger {
        tx.execute_batch("DROP TRIGGER clips_change_update;")?;
    }
    tx.execute_batch(
        "INSERT OR REPLACE INTO clip_blobs(id,data)
            SELECT id,data FROM clips WHERE length(data)>0;
         UPDATE clips SET data=X'' WHERE length(data)>0;
         INSERT OR REPLACE INTO history_usage
            SELECT 1,
                coalesce((SELECT sum(length(CAST(text AS BLOB))+length(data)) FROM clips),0)
                + coalesce((SELECT sum(length(data)) FROM clip_blobs),0);",
    )?;
    if had_change_trigger {
        tx.execute_batch(
            "CREATE TRIGGER clips_change_update AFTER UPDATE ON clips BEGIN
                INSERT INTO clip_changes VALUES(NEW.id,NEW.revision,CASE WHEN NEW.deleted=0 THEN 'upsert' ELSE 'delete' END,(SELECT revision+1 FROM history_meta WHERE singleton=1))
                ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,operation=excluded.operation,ordinal=excluded.ordinal;
            END;",
        )?;
    }
    Ok(())
}

pub(crate) fn validate_payload_usage(connection: &rusqlite::Connection) -> Result<(), AppError> {
    history_payload_bytes(connection)?;
    connection.prepare("SELECT id,data FROM clip_blobs LIMIT 0")?;
    let triggers: u32 = connection.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='trigger'
         AND name IN (
             'history_usage_insert','history_usage_update','history_usage_delete',
             'clip_blobs_usage_insert','clip_blobs_usage_update','clip_blobs_usage_delete'
         )",
        [],
        |row| row.get(0),
    )?;
    if triggers != 6 {
        return Err(AppError::new(ErrorCode::Storage));
    }
    Ok(())
}

pub(crate) fn history_payload_bytes(connection: &rusqlite::Connection) -> Result<i64, AppError> {
    Ok(connection.query_row(
        "SELECT payload_bytes FROM history_usage WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)
}

pub(crate) fn enforce_local_payload_budget(
    tx: &Transaction<'_>,
    previous_bytes: i64,
    keep: &str,
    protected: &str,
) -> Result<(), AppError> {
    let bytes = history_payload_bytes(tx)?;
    if bytes <= MAX_LOCAL_HISTORY_BYTES || bytes <= previous_bytes || crate::replica::enrolled(tx)?
    {
        return Ok(());
    }
    // An already oversized library can shrink without evicting its existing records on upgrade.
    if previous_bytes > MAX_LOCAL_HISTORY_BYTES {
        return Err(AppError::new(ErrorCode::LimitExceeded));
    }
    tx.execute(
        "DELETE FROM clips WHERE id IN (
            SELECT id FROM (
                SELECT id, coalesce(sum(
                    length(CAST(text AS BLOB))+length(data)+coalesce((SELECT length(b.data) FROM clip_blobs b WHERE b.id=clips.id),0)
                    +coalesce((SELECT f.bytes FROM clip_formats f WHERE f.id=clips.id),0)
                ) OVER (
                    ORDER BY deleted DESC,sequence,id ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                ),0) AS prior_bytes
                FROM clips WHERE id<>?1 AND id NOT IN (SELECT value FROM json_each(?2))
                  AND (deleted=1 OR (origin='capture' AND pinned=0 AND collection IS NULL))
            ) WHERE prior_bytes<?3
         )",
        params![keep, protected, bytes - MAX_LOCAL_HISTORY_BYTES],
    )?;
    if history_payload_bytes(tx)? > MAX_LOCAL_HISTORY_BYTES {
        return Err(AppError::new(ErrorCode::LimitExceeded));
    }
    Ok(())
}

fn tab_over_capacity(
    tx: &Connection,
    max: u32,
    collection: Option<&str>,
) -> Result<bool, AppError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM clips WHERE collection IS ?1 AND deleted=0 LIMIT 1 OFFSET ?2)",
        params![collection, max],
        |row| row.get(0),
    )?)
}

pub(crate) fn ensure_tab_capacity(
    tx: &Connection,
    max: u32,
    collection: Option<&str>,
) -> Result<(), AppError> {
    if !crate::replica::enrolled(tx)? && tab_over_capacity(tx, max, collection)? {
        return Err(AppError::new(ErrorCode::LimitExceeded));
    }
    Ok(())
}

pub(crate) fn trash_count(tx: &rusqlite::Connection) -> Result<u32, AppError> {
    Ok(
        tx.query_row("SELECT count(*) FROM clips WHERE deleted=1", [], |row| {
            row.get(0)
        })?,
    )
}
pub(crate) fn prune_protecting(
    tx: &Connection,
    max: u32,
    keep: Option<&str>,
    protected: &str,
) -> Result<(), AppError> {
    if crate::replica::enrolled(tx)? {
        return crate::replica::check_capacity(tx);
    }
    let unclassified: u32 = tx.query_row(
        "SELECT count(*) FROM clips WHERE collection IS NULL AND deleted=0",
        [],
        |row| row.get(0),
    )?;
    let trash_excess = trash_count(tx)?.saturating_sub(MAX_TRASH_ITEMS);
    if trash_excess > 0 {
        let removed = tx.execute(
            "DELETE FROM clips WHERE id IN (
                SELECT id FROM clips WHERE deleted=1 AND (?1 IS NULL OR id<>?1)
                ORDER BY sequence,id LIMIT ?2
            )",
            params![keep, trash_excess],
        )?;
        if removed != trash_excess as usize {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
    }
    let excess = unclassified.saturating_sub(max);
    if excess > 0 {
        let removed = tx.execute(
            "DELETE FROM clips WHERE id IN (
                SELECT id FROM clips WHERE origin='capture' AND deleted=0 AND pinned=0
                AND collection IS NULL AND (?1 IS NULL OR id<>?1)
                AND id NOT IN (SELECT value FROM json_each(?2))
                ORDER BY sequence,id LIMIT ?3
            )",
            params![keep, protected, excess],
        )?;
        if removed != excess as usize {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
    }
    Ok(())
}

pub(crate) fn check_change_budget(tx: &rusqlite::Transaction<'_>) -> Result<(), AppError> {
    let pending: u32 = tx.query_row(
        "SELECT (SELECT count(*) FROM clip_changes)+(SELECT count(*) FROM collection_changes)",
        [],
        |r| r.get(0),
    )?;
    if pending > MAX_HISTORY_ITEMS + MAX_TRASH_ITEMS + 100_000 {
        return Err(AppError::new(ErrorCode::LimitExceeded));
    }
    Ok(())
}

pub(crate) fn validate_save_payload(
    payload: &ClipPayload,
    policy: &CapturePolicy,
) -> Result<bool, AppError> {
    payload.validate()?;
    allowed_by_capture_policy(payload, policy)
}

pub(crate) fn allowed_by_capture_policy(
    payload: &ClipPayload,
    policy: &CapturePolicy,
) -> Result<bool, AppError> {
    if policy.exclude_pattern.is_empty() {
        return Ok(true);
    }
    let excluded = pattern(&policy.exclude_pattern, false)?;
    Ok(!matches_capture_exclusion(payload, &excluded))
}

pub(crate) fn matches_capture_exclusion(payload: &ClipPayload, excluded: &Regex) -> bool {
    match payload {
        ClipPayload::Text(text) => excluded.is_match(text),
        ClipPayload::Files(paths) => paths.iter().any(|path| excluded.is_match(path)),
        ClipPayload::Image { .. } => false,
    }
}

#[cfg(test)]
mod disk_tests {
    use super::*;

    #[test]
    fn saved_version_rejects_a_concurrent_edit_before_copy() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("version.sqlite3");
        let mut storage = Storage::open(&path).unwrap();
        let original = ClipPayload::Text("original".into());
        let saved = storage.create_clip_version(original.clone(), None).unwrap();
        assert_eq!(
            storage
                .clipboard_payload(
                    std::slice::from_ref(&saved.id),
                    None,
                    Some(&saved.expected_revision),
                    vec![]
                )
                .unwrap(),
            original
        );
        let mut editor = Storage::open(&path).unwrap();
        editor
            .edit_clip(crate::EditClip {
                clip: saved.clone(),
                content: crate::EditableContent::Text("concurrent edit".into()),
            })
            .unwrap();
        assert_eq!(
            storage
                .clipboard_payload(&[saved.id], None, Some(&saved.expected_revision), vec![])
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
    }

    #[test]
    fn batch_read_preserves_order_and_rejects_invalid_or_incompatible_selection() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::open(&directory.path().join("batch.sqlite3")).unwrap();
        let a = storage
            .capture(ClipPayload::Text("first".into()))
            .unwrap()
            .unwrap();
        let b = storage
            .capture(ClipPayload::Text("second".into()))
            .unwrap()
            .unwrap();
        assert_eq!(
            storage.read_clips(&[b.clone(), a.clone()]).unwrap(),
            ClipPayload::Text("second\nfirst".into())
        );
        assert_eq!(
            storage.read_clips(&[]).unwrap_err().code,
            ErrorCode::InvalidInput
        );
        assert_eq!(
            storage
                .read_clips(&[a.clone(), a.clone()])
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
        let f = storage
            .capture(ClipPayload::Files(vec![std::env::temp_dir()
                .join("one.txt")
                .to_str()
                .unwrap()
                .into()]))
            .unwrap()
            .unwrap();
        let g = storage
            .capture(ClipPayload::Files(vec![std::env::temp_dir()
                .join("two.txt")
                .to_str()
                .unwrap()
                .into()]))
            .unwrap()
            .unwrap();
        assert!(
            matches!(storage.read_clips(&[f.clone(), g]).unwrap(), ClipPayload::Files(paths) if paths.len() == 2)
        );
        assert_eq!(
            storage.read_clips(&[a.clone(), f]).unwrap_err().code,
            ErrorCode::Restricted
        );
        let image = storage
            .capture(ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            })
            .unwrap()
            .unwrap();
        assert_eq!(
            storage.read_clips(&[a.clone(), image]).unwrap_err().code,
            ErrorCode::Restricted
        );
        let large = storage
            .capture(ClipPayload::Text("x".repeat(MAX_TEXT_BYTES)))
            .unwrap()
            .unwrap();
        assert_eq!(
            storage.read_clips(&[large, b]).unwrap_err().code,
            ErrorCode::LimitExceeded
        );
        storage
            .change_clip_deletion(crate::ChangeClipDeletion {
                id: a.clone(),
                expected_revision: "0".into(),
                deleted: true,
            })
            .unwrap();
        assert_eq!(
            storage.read_clips(&[a]).unwrap_err().code,
            ErrorCode::NotFound
        );
    }

    #[test]
    fn trash_purge_is_atomic_revision_checked_and_replicated() {
        use crate::{ChangeClipDeletion, EmptyTrash, PurgeSelectedTrash, PurgeTrash};

        assert!(serde_json::from_str::<PurgeTrash>(r#"{"expectedRevision":"0"}"#).is_err());
        assert!(serde_json::from_str::<PurgeTrash>(
            r#"{"scope":"all","expectedRevision":"0","ids":[]}"#
        )
        .is_err());
        let dir = tempfile::tempdir().unwrap();
        let mut source = Storage::open(&dir.path().join("source.sqlite3")).unwrap();
        let mut peer = Storage::open(&dir.path().join("peer.sqlite3")).unwrap();
        source.enroll_replica().unwrap();
        peer.enroll_replica().unwrap();
        let active = source.create_text("active".into()).unwrap();
        let first = source.create_text("first".into()).unwrap();
        let second = source.create_text("second".into()).unwrap();
        for id in [&first, &second] {
            source
                .change_clip_deletion(ChangeClipDeletion {
                    id: id.clone(),
                    expected_revision: "0".into(),
                    deleted: true,
                })
                .unwrap();
        }
        let first_stamp = source
            .replica_inventory()
            .unwrap()
            .into_iter()
            .find(|stamp| stamp.id.id == first)
            .unwrap();
        let previous = source.replica_entry(&first_stamp).unwrap().unwrap();
        assert!(peer
            .apply_replica_entry(source.replica_entry(&first_stamp).unwrap().unwrap())
            .unwrap());
        let revision = source.history_revision().unwrap();
        assert_eq!(
            source
                .purge_trash(PurgeTrash::Selected(PurgeSelectedTrash {
                    expected_revision: revision.clone(),
                    ids: vec![first.clone(), active.clone()],
                }))
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        assert_eq!(source.history_revision().unwrap(), revision);
        assert!(source.replica_entry(&first_stamp).unwrap().is_some());
        assert_eq!(
            source
                .purge_trash(PurgeTrash::Selected(PurgeSelectedTrash {
                    expected_revision: revision.clone(),
                    ids: vec![first.clone()],
                }))
                .unwrap(),
            1
        );
        assert_eq!(
            source
                .purge_trash(PurgeTrash::All(EmptyTrash {
                    expected_revision: revision
                }))
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let tombstone = source
            .replica_inventory()
            .unwrap()
            .into_iter()
            .find(|stamp| stamp.id.id == first)
            .unwrap();
        assert!(tombstone.removed);
        assert!(source.replica_entry(&first_stamp).unwrap().is_none());
        let tombstone = source.replica_entry(&tombstone).unwrap().unwrap();
        assert!(tombstone.body.is_none());
        assert!(peer.apply_replica_entry(tombstone).unwrap());
        assert!(!peer.apply_replica_entry(previous).unwrap());
        assert_eq!(
            peer.change_clip_deletion(ChangeClipDeletion {
                id: first,
                expected_revision: "0".into(),
                deleted: false,
            })
            .unwrap_err()
            .code,
            ErrorCode::NotFound
        );
        assert_eq!(
            source
                .purge_trash(PurgeTrash::All(EmptyTrash {
                    expected_revision: source.history_revision().unwrap(),
                }))
                .unwrap(),
            1
        );
        let revision = source.history_revision().unwrap();
        assert_eq!(
            source
                .purge_trash(PurgeTrash::All(EmptyTrash {
                    expected_revision: revision.clone()
                }))
                .unwrap(),
            0
        );
        assert_eq!(source.history_revision().unwrap(), revision);
        assert_eq!(
            source.read_clip(&active).unwrap(),
            ClipPayload::Text("active".into())
        );
    }

    #[test]
    fn sqlite_full_rolls_back_content_revision_and_change_record_then_recovers() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::open(&directory.path().join("full.sqlite3")).unwrap();
        storage
            .update_capture_policy(UpdateCapturePolicy {
                short_text_filter: None,
                enabled: true,
                exclude_pattern: String::new(),
                max_items: 500,
                expected_revision: "0".into(),
            })
            .unwrap();
        let before = storage.history_revision().unwrap();
        let pages: i64 = storage
            .connection
            .pragma_query_value(None, "page_count", |r| r.get(0))
            .unwrap();
        storage
            .connection
            .query_row(&format!("PRAGMA max_page_count={pages}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        let payload = ClipPayload::Text("x".repeat(1024 * 1024));
        assert_eq!(
            storage.capture(payload.clone()).unwrap_err().code,
            ErrorCode::Storage
        );
        assert_eq!(storage.history_revision().unwrap(), before);
        assert_eq!(
            storage
                .connection
                .query_row("SELECT count(*) FROM clips", [], |r| r.get::<_, u32>(0))
                .unwrap(),
            0
        );
        assert_eq!(
            storage
                .connection
                .query_row("SELECT count(*) FROM clip_changes", [], |r| r
                    .get::<_, u32>(0))
                .unwrap(),
            0
        );
        storage
            .connection
            .query_row("PRAGMA max_page_count=1073741823", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap();
        let id = storage.capture(payload.clone()).unwrap().unwrap();
        assert_eq!(storage.read_clip(&id).unwrap(), payload);
    }

    #[test]
    fn filter_history_applies_all_predicates_limits_and_excludes_trash() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::open(&directory.path().join("filter.sqlite3")).unwrap();
        let work = storage
            .create_collection(crate::CreateCollection {
                name: "Work".into(),
            })
            .unwrap();
        let notes = storage
            .create_collection(crate::CreateCollection {
                name: "Notes".into(),
            })
            .unwrap();

        let text_match = storage
            .capture_with_source(
                ClipPayload::Text("alpha a.b[0]+ payload".into()),
                Some("VS Code".into()),
            )
            .unwrap()
            .unwrap();
        let note_match = storage
            .capture_with_source(
                ClipPayload::Text("unrelated body".into()),
                Some("100%_App".into()),
            )
            .unwrap()
            .unwrap();
        storage
            .update_clip_note(crate::UpdateClipNote {
                id: note_match.clone(),
                expected_revision: "0".into(),
                note: Some("remember A.B[0]+ token".into()),
            })
            .unwrap();
        let pinned_work = storage
            .create_text_in_collection("work regex-like aXb00".into(), Some(work.id.clone()))
            .unwrap();
        storage
            .change_clip_pin(crate::ChangeClipPin {
                id: pinned_work.clone(),
                expected_revision: "0".into(),
                pinned: true,
            })
            .unwrap();
        let unpinned_work = storage
            .create_text_in_collection("second work item".into(), Some(work.id.clone()))
            .unwrap();
        let image_id = storage
            .capture_with_source(
                ClipPayload::Image {
                    width: 2,
                    height: 3,
                    rgba: vec![0; 24],
                },
                Some("Code Preview".into()),
            )
            .unwrap()
            .unwrap();
        let trashed_id = storage
            .capture_with_source(
                ClipPayload::Text("alpha a.b[0]+ trashed".into()),
                Some("VS Code".into()),
            )
            .unwrap()
            .unwrap();
        storage
            .change_clip_deletion(ChangeClipDeletion {
                id: trashed_id.clone(),
                expected_revision: "0".into(),
                deleted: true,
            })
            .unwrap();
        let deleted_collection_item = storage
            .create_text_in_collection("old note".into(), Some(notes.id.clone()))
            .unwrap();
        let _ = deleted_collection_item;
        storage
            .delete_collection(crate::DeleteCollection {
                id: notes.id,
                expected_revision: notes.revision,
            })
            .unwrap();

        // Assign deterministic captured_at timestamps for range boundary tests.
        for (id, ts) in [
            (&text_match, 1_000_i64),
            (&note_match, 2_000),
            (&pinned_work, 3_000),
            (&unpinned_work, 4_000),
            (&image_id, 5_000),
        ] {
            storage
                .connection
                .execute(
                    "UPDATE clips SET captured_at=?1 WHERE id=?2",
                    params![ts, id],
                )
                .unwrap();
        }
        let expected_rev = storage.history_revision().unwrap();

        // Limit bounds.
        assert_eq!(
            storage
                .filter_history(HistoryFilter::default(), 0)
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
        assert_eq!(
            storage
                .filter_history(HistoryFilter::default(), 1001)
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );

        // Literal (non-regex) matching on content or note, excluding trash.
        let literal = storage
            .filter_history(
                HistoryFilter {
                    query: "a.b[0]+".into(),
                    ..HistoryFilter::default()
                },
                1,
            )
            .unwrap();
        assert_eq!(literal.revision, expected_rev);
        assert_eq!(literal.total, 2);
        assert_eq!(literal.items.len(), 1);
        let literal_all = storage
            .filter_history(
                HistoryFilter {
                    query: "a.b[0]+".into(),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        let literal_ids: Vec<_> = literal_all.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(literal_ids, vec![note_match.as_str(), text_match.as_str()]);

        for (field, expected) in [
            (HistoryMatchField::Content, &text_match),
            (HistoryMatchField::Note, &note_match),
        ] {
            let page = storage
                .filter_history(
                    HistoryFilter {
                        query: "a.b[0]+".into(),
                        field,
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap();
            assert_eq!(page.total, 1);
            assert_eq!(&page.items[0].id, expected);
        }
        let synthetic = storage
            .filter_history(
                HistoryFilter {
                    query: "图片 2".into(),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(synthetic.total, 0);

        // Case-insensitive literal substring on source_app, including SQL LIKE metacharacters.
        let source_code = storage
            .filter_history(
                HistoryFilter {
                    source: Some("code".into()),
                    ..HistoryFilter::default()
                },
                1,
            )
            .unwrap();
        assert_eq!(source_code.revision, expected_rev);
        assert_eq!(source_code.total, 2);
        assert_eq!(source_code.items.len(), 1);
        assert_eq!(source_code.items[0].id, image_id);

        let source_wildcards = storage
            .filter_history(
                HistoryFilter {
                    source: Some("100%_a".into()),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(source_wildcards.total, 1);
        assert_eq!(source_wildcards.items[0].id, note_match);
        assert_eq!(
            storage
                .filter_history(
                    HistoryFilter {
                        source: Some("100x_".into()),
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap()
                .total,
            0
        );

        // Collection exact match (case-sensitive) and deleted/missing collection handling.
        let work_page = storage
            .filter_history(
                HistoryFilter {
                    collection: Some("Work".into()),
                    ..HistoryFilter::default()
                },
                1,
            )
            .unwrap();
        assert_eq!(work_page.revision, expected_rev);
        assert_eq!(work_page.total, 2);
        assert_eq!(work_page.items.len(), 1);
        assert_eq!(work_page.items[0].id, pinned_work);

        for miss in ["work", "Notes", "' OR 1=1 --"] {
            let empty = storage
                .filter_history(
                    HistoryFilter {
                        collection: Some(miss.into()),
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap();
            assert_eq!(empty.revision, expected_rev);
            assert_eq!(empty.total, 0);
            assert!(empty.items.is_empty());
        }

        // Time bounds: from_ms inclusive, before_ms exclusive.
        let ranged = storage
            .filter_history(
                HistoryFilter {
                    from_ms: Some(2_000),
                    before_ms: Some(4_000),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        let ranged_ids: Vec<_> = ranged.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ranged.total, 2);
        assert_eq!(ranged_ids, vec![pinned_work.as_str(), note_match.as_str()]);

        let empty_range = storage
            .filter_history(
                HistoryFilter {
                    from_ms: Some(2_000),
                    before_ms: Some(2_000),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(empty_range.total, 0);

        // Pinned true / false and kind filter.
        let only_pinned = storage
            .filter_history(
                HistoryFilter {
                    pinned: Some(true),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(only_pinned.total, 1);
        assert_eq!(only_pinned.items[0].id, pinned_work);

        let only_unpinned = storage
            .filter_history(
                HistoryFilter {
                    pinned: Some(false),
                    kind: Some(ClipKind::Text),
                    ..HistoryFilter::default()
                },
                2,
            )
            .unwrap();
        assert_eq!(only_unpinned.total, 3);
        assert_eq!(only_unpinned.items.len(), 2);
        assert!(only_unpinned.items.iter().all(|item| !item.pinned));

        let images = storage
            .filter_history(
                HistoryFilter {
                    kind: Some(ClipKind::Image),
                    source: Some("code".into()),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(images.total, 1);
        assert_eq!(images.items[0].id, image_id);
    }

    #[test]
    fn trash_previewed_validates_rolls_back_syncs_and_protects_trash_capacity() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::open(&directory.path().join("trash_previewed.sqlite3")).unwrap();
        let a = storage.create_text("first".into()).unwrap();
        let b = storage.create_text("second".into()).unwrap();
        let pinned = storage.create_text("pinned".into()).unwrap();
        storage
            .change_clip_pin(crate::ChangeClipPin {
                id: pinned.clone(),
                expected_revision: "0".into(),
                pinned: true,
            })
            .unwrap();
        let already_deleted = storage.create_text("already".into()).unwrap();
        storage
            .change_clip_deletion(ChangeClipDeletion {
                id: already_deleted.clone(),
                expected_revision: "0".into(),
                deleted: true,
            })
            .unwrap();
        let rev = storage.history_revision().unwrap();

        // Count bounds and duplicate/invalid inputs.
        assert_eq!(
            storage
                .trash_previewed(rev.clone(), vec![])
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
        let too_many: Vec<_> = (0..101)
            .map(|_| ClipVersion {
                id: uuid::Uuid::new_v4().to_string(),
                expected_revision: "0".into(),
            })
            .collect();
        assert_eq!(
            storage
                .trash_previewed(rev.clone(), too_many)
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
        assert_eq!(
            storage
                .trash_previewed(
                    rev.clone(),
                    vec![
                        ClipVersion {
                            id: a.clone(),
                            expected_revision: "0".into(),
                        },
                        ClipVersion {
                            id: a.clone(),
                            expected_revision: "0".into(),
                        },
                    ],
                )
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );

        // Stale overall revision.
        assert_eq!(
            storage
                .trash_previewed(
                    "0".into(),
                    vec![ClipVersion {
                        id: a.clone(),
                        expected_revision: "0".into(),
                    }],
                )
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );

        // Partial failures (pinned, stale item revision, already deleted, missing) roll back entire batch.
        for (second, expected_code) in [
            (
                ClipVersion {
                    id: pinned.clone(),
                    expected_revision: "1".into(),
                },
                ErrorCode::Restricted,
            ),
            (
                ClipVersion {
                    id: b.clone(),
                    expected_revision: "9".into(),
                },
                ErrorCode::Conflict,
            ),
            (
                ClipVersion {
                    id: already_deleted.clone(),
                    expected_revision: "1".into(),
                },
                ErrorCode::Conflict,
            ),
            (
                ClipVersion {
                    id: uuid::Uuid::new_v4().to_string(),
                    expected_revision: "0".into(),
                },
                ErrorCode::NotFound,
            ),
        ] {
            assert_eq!(
                storage
                    .trash_previewed(
                        rev.clone(),
                        vec![
                            ClipVersion {
                                id: a.clone(),
                                expected_revision: "0".into(),
                            },
                            second,
                        ],
                    )
                    .unwrap_err()
                    .code,
                expected_code
            );
            assert_eq!(storage.history_revision().unwrap(), rev);
            assert_eq!(
                storage.read_clip(&a).unwrap(),
                ClipPayload::Text("first".into())
            );
        }

        // Existing change_clip_deletions keeps partial-success semantics.
        let partial = storage
            .change_clip_deletions(vec![
                ChangeClipDeletion {
                    id: a.clone(),
                    expected_revision: "0".into(),
                    deleted: true,
                },
                ChangeClipDeletion {
                    id: b.clone(),
                    expected_revision: "9".into(),
                    deleted: true,
                },
            ])
            .unwrap();
        assert_eq!(partial.completed.len(), 1);
        assert_eq!(partial.failure.unwrap().code, ErrorCode::Conflict);
        // Restore `a` before testing normal trash_previewed.
        storage
            .change_clip_deletion(ChangeClipDeletion {
                id: a.clone(),
                expected_revision: partial.completed[0].revision.clone(),
                deleted: false,
            })
            .unwrap();

        // Normal batch deletion succeeds and replicates when enrolled.
        let mut peer = Storage::open(&directory.path().join("peer.sqlite3")).unwrap();
        storage.enroll_replica().unwrap();
        peer.enroll_replica().unwrap();
        let rev = storage.history_revision().unwrap();
        let trashed = storage
            .trash_previewed(
                rev.clone(),
                vec![
                    ClipVersion {
                        id: a.clone(),
                        expected_revision: "2".into(),
                    },
                    ClipVersion {
                        id: b.clone(),
                        expected_revision: "0".into(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(trashed, 2);
        assert_ne!(storage.history_revision().unwrap(), rev);
        assert_eq!(storage.read_clip(&a).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(storage.read_clip(&b).unwrap_err().code, ErrorCode::NotFound);
        for stamp in storage.replica_inventory().unwrap() {
            if stamp.id.id == a || stamp.id.id == b {
                let entry = storage.replica_entry(&stamp).unwrap().unwrap();
                assert!(peer.apply_replica_entry(entry).unwrap());
            }
        }
        let peer_trash = peer
            .history_window(
                HistoryQuery {
                    query: String::new(),
                    regex: false,
                    kind: None,
                    pinned_only: false,
                    collection_id: None,
                    offset: 0,
                    expected_revision: None,
                },
                true,
                None,
            )
            .unwrap();
        assert_eq!(peer_trash.total, 2);

        // Local MAX_TRASH_ITEMS protection: never evict existing trash; roll back full batch.
        let mut full = Storage::open(&directory.path().join("trash_cap.sqlite3")).unwrap();
        let keep_1 = full.create_text("keep-1".into()).unwrap();
        let keep_2 = full.create_text("keep-2".into()).unwrap();
        {
            let tx = full.connection.transaction().unwrap();
            let mut stmt = tx
                .prepare(
                    "INSERT INTO clips(id,kind,text,data,width,height,file_count,fingerprint,captured_at,sequence,origin,deleted,revision)
                     VALUES(?1,'text','t',X'',NULL,NULL,0,X'01',1,?2,'capture',1,0)",
                )
                .unwrap();
            for seq in 0..(MAX_TRASH_ITEMS - 1) {
                stmt.execute(params![
                    uuid::Uuid::new_v4().to_string(),
                    i64::from(seq) + 10
                ])
                .unwrap();
            }
            drop(stmt);
            tx.commit().unwrap();
        }
        let rev_before = full.history_revision().unwrap();
        assert_eq!(
            full.trash_previewed(
                rev_before.clone(),
                vec![
                    ClipVersion {
                        id: keep_1.clone(),
                        expected_revision: "0".into(),
                    },
                    ClipVersion {
                        id: keep_2.clone(),
                        expected_revision: "0".into(),
                    },
                ],
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
        assert_eq!(full.history_revision().unwrap(), rev_before);
        assert_eq!(trash_count(&full.connection).unwrap(), MAX_TRASH_ITEMS - 1);
        assert_eq!(
            full.read_clip(&keep_1).unwrap(),
            ClipPayload::Text("keep-1".into())
        );

        // Exactly hitting MAX_TRASH_ITEMS succeeds without eviction; one more fails.
        assert_eq!(
            full.trash_previewed(
                rev_before,
                vec![ClipVersion {
                    id: keep_1.clone(),
                    expected_revision: "0".into(),
                }],
            )
            .unwrap(),
            1
        );
        assert_eq!(trash_count(&full.connection).unwrap(), MAX_TRASH_ITEMS);
        let rev_at_cap = full.history_revision().unwrap();
        assert_eq!(
            full.trash_previewed(
                rev_at_cap,
                vec![ClipVersion {
                    id: keep_2.clone(),
                    expected_revision: "0".into(),
                }],
            )
            .unwrap_err()
            .code,
            ErrorCode::LimitExceeded
        );
        assert_eq!(trash_count(&full.connection).unwrap(), MAX_TRASH_ITEMS);
        assert_eq!(
            full.read_clip(&keep_2).unwrap(),
            ClipPayload::Text("keep-2".into())
        );
    }

    #[test]
    fn filter_history_supports_regex_format_and_combined_predicates() {
        let directory = tempfile::tempdir().unwrap();
        let mut storage = Storage::open(&directory.path().join("uclip.sqlite3")).unwrap();
        let work = storage
            .create_collection(crate::CreateCollection {
                name: "Work".into(),
            })
            .unwrap();

        let b64_plain = storage
            .capture_with_source(
                ClipPayload::Text("SGVsbG8gd29ybGQ=".into()),
                Some("Firefox".into()),
            )
            .unwrap()
            .unwrap();
        let b64_urlsafe = storage
            .capture_with_source(
                ClipPayload::Text("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9".into()),
                Some("Firefox".into()),
            )
            .unwrap()
            .unwrap();
        storage
            .update_clip_note(crate::UpdateClipNote {
                id: b64_urlsafe.clone(),
                expected_revision: "0".into(),
                note: Some("jwt header token".into()),
            })
            .unwrap();
        let b64_data_url = storage
            .create_text_in_collection(
                "data:text/plain;base64,5L2g5aW9".into(),
                Some(work.id.clone()),
            )
            .unwrap();
        // Long valid Base64 (> HISTORY_PREVIEW_BYTES) and long Base64 corrupted only at the very end.
        let long_b64_valid = storage.create_text("SGVsbG8gd29ybGQh".repeat(120)).unwrap();
        let _long_b64_invalid = storage
            .create_text(format!("{}!", "SGVsbG8gd29ybGQh".repeat(120)))
            .unwrap();
        // Plain prose mentioning Base64 must NOT match format=base64.
        let b64_prose = storage
            .create_text("This note explains Base64 encoding".into())
            .unwrap();

        let json_obj = storage
            .capture_with_source(
                ClipPayload::Text("{\"email\":\"alice@example.com\",\"ok\":true}".into()),
                Some("Code".into()),
            )
            .unwrap()
            .unwrap();
        let json_arr = storage
            .create_text("[{\"ip\":\"192.168.1.10\"},{\"ip\":\"10.0.0.1\"}]".into())
            .unwrap();
        let _json_primitive = storage.create_text("\"just a string\"".into()).unwrap();

        // Non-text clips with base64/json-looking notes or file names must be excluded by format.
        let image_id = storage
            .capture(ClipPayload::Image {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            })
            .unwrap()
            .unwrap();
        storage
            .update_clip_note(crate::UpdateClipNote {
                id: image_id.clone(),
                expected_revision: "0".into(),
                note: Some("SGVsbG8gd29ybGQ=".into()),
            })
            .unwrap();
        let file_id = storage
            .capture(ClipPayload::Files(vec![directory
                .path()
                .join("report.pdf")
                .to_string_lossy()
                .into_owned()]))
            .unwrap()
            .unwrap();
        // Trashed valid Base64 must be excluded.
        let trashed_b64 = storage.create_text("dGVzdA==".into()).unwrap();
        storage
            .change_clip_deletion(ChangeClipDeletion {
                id: trashed_b64,
                expected_revision: "0".into(),
                deleted: true,
            })
            .unwrap();

        // Format = base64: full-text check, accurate total even when limit < total, excludes images/files/trash/prose.
        let b64_page = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Base64),
                    ..HistoryFilter::default()
                },
                2,
            )
            .unwrap();
        assert_eq!(b64_page.total, 4);
        assert_eq!(b64_page.items.len(), 2);

        let b64_all = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Base64),
                    ..HistoryFilter::default()
                },
                20,
            )
            .unwrap();
        let b64_ids: std::collections::HashSet<_> =
            b64_all.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(b64_all.total, 4);
        assert_eq!(
            b64_ids,
            std::collections::HashSet::from([
                b64_plain.as_str(),
                b64_urlsafe.as_str(),
                b64_data_url.as_str(),
                long_b64_valid.as_str(),
            ])
        );
        assert!(!b64_ids.contains(b64_prose.as_str()));
        assert!(!b64_ids.contains(image_id.as_str()));
        assert!(!b64_ids.contains(file_id.as_str()));

        // Format + non-text kind yields 0 matches cleanly.
        for kind in [ClipKind::Image, ClipKind::Files] {
            let empty = storage
                .filter_history(
                    HistoryFilter {
                        format: Some(HistoryContentFormat::Base64),
                        kind: Some(kind),
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap();
            assert_eq!(empty.total, 0);
            assert!(empty.items.is_empty());
        }

        // Format = json: objects & arrays only, excludes primitives and non-text.
        let json_all = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Json),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(json_all.total, 2);
        let json_ids: std::collections::HashSet<_> =
            json_all.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            json_ids,
            std::collections::HashSet::from([json_obj.as_str(), json_arr.as_str()])
        );

        // Format AND query (note field) AND source.
        let b64_jwt = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Base64),
                    query: "jwt|oauth".into(),
                    regex: true,
                    field: HistoryMatchField::Note,
                    source: Some("firefox".into()),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(b64_jwt.total, 1);
        assert_eq!(b64_jwt.items[0].id, b64_urlsafe);
        assert!(b64_jwt.items[0].match_preview.is_some());

        // Format AND collection.
        let b64_work = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Base64),
                    collection: Some("Work".into()),
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(b64_work.total, 1);
        assert_eq!(b64_work.items[0].id, b64_data_url);

        // Regex search (emails, IP, file extension, alternatives) populates match_preview, while default stays literal.
        let email_regex = storage
            .filter_history(
                HistoryFilter {
                    query: r"[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}".into(),
                    regex: true,
                    field: HistoryMatchField::Content,
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(email_regex.total, 1);
        assert_eq!(email_regex.items[0].id, json_obj);
        assert!(email_regex.items[0]
            .match_preview
            .as_deref()
            .is_some_and(|preview| preview.contains("alice@example.com")));
        assert!(!email_regex.items[0].match_ranges.is_empty());

        let email_literal = storage
            .filter_history(
                HistoryFilter {
                    query: r"[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}".into(),
                    regex: false,
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(email_literal.total, 0);

        let pdf_regex = storage
            .filter_history(
                HistoryFilter {
                    query: r"\.pdf$".into(),
                    regex: true,
                    field: HistoryMatchField::Content,
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(pdf_regex.total, 1);
        assert_eq!(pdf_regex.items[0].id, file_id);

        // Format AND regex on content.
        let json_ip = storage
            .filter_history(
                HistoryFilter {
                    format: Some(HistoryContentFormat::Json),
                    query: r"\b\d{1,3}(?:\.\d{1,3}){3}\b".into(),
                    regex: true,
                    field: HistoryMatchField::Content,
                    ..HistoryFilter::default()
                },
                10,
            )
            .unwrap();
        assert_eq!(json_ip.total, 1);
        assert_eq!(json_ip.items[0].id, json_arr);

        // Invalid regex and regex with empty query are rejected.
        assert_eq!(
            storage
                .filter_history(
                    HistoryFilter {
                        query: "(unclosed".into(),
                        regex: true,
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap_err()
                .code,
            ErrorCode::InvalidPattern
        );
        assert_eq!(
            storage
                .filter_history(
                    HistoryFilter {
                        query: String::new(),
                        regex: true,
                        ..HistoryFilter::default()
                    },
                    10,
                )
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
    }
}
