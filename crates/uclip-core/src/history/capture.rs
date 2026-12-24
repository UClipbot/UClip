//! Local capture matching. The exact payload fingerprint is still used for edits,
//! pinned cleanup and replication, independently of the derived text index.
use crate::{AppError, ShortTextFilter};
use rusqlite::{params, Connection, Transaction};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

impl ShortTextFilter {
    pub(super) fn excludes(&self, text: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let text = text.trim();
        let short_word = !text.is_empty()
            && text.len() < self.min_word_chars as usize
            && text.bytes().all(|b| b.is_ascii_alphabetic());
        short_word
            || text.graphemes(true).take(self.min_chars as usize).count() < self.min_chars as usize
    }
}

pub(crate) fn text_fingerprint(text: &str) -> Vec<u8> {
    Sha256::new()
        .chain_update(b"text\0")
        .chain_update(text.as_bytes())
        .finalize()
        .to_vec()
}

fn normalized(text: &str) -> Cow<'_, str> {
    let trimmed = text.trim();
    // Keep indentation on the first nonblank line of a multiline block. Whitespace
    // between lines (including tabs and Markdown hard breaks) is significant.
    let body = if trimmed.contains(['\r', '\n']) {
        let prefix = &text[..text.len() - text.trim_start().len()];
        let indent = prefix.rsplit(['\r', '\n']).next().unwrap_or_default();
        &text[prefix.len() - indent.len()..text.trim_end().len()]
    } else {
        trimmed
    };
    if body.contains('\r') {
        Cow::Owned(body.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(body)
    }
}

pub(crate) fn text_key<'a>(text: &str, exact: &'a [u8]) -> Cow<'a, [u8]> {
    let body = normalized(text);
    if matches!(&body, Cow::Borrowed(s) if s.len() == text.len()) {
        Cow::Borrowed(exact)
    } else {
        Cow::Owned(text_fingerprint(&body))
    }
}

pub(crate) fn set_text_key(db: &Connection, id: &str, key: &[u8]) -> Result<(), AppError> {
    db.prepare_cached(
        "INSERT INTO capture_text_keys(id,key) VALUES(?1,?2)
         ON CONFLICT(id) DO UPDATE SET key=excluded.key WHERE key<>excluded.key",
    )?
    .execute(params![id, key])?;
    Ok(())
}

pub(crate) fn migrate_text_keys(tx: &Transaction<'_>) -> Result<(), AppError> {
    // Backfill without UPDATEs to clips, which would emit changes for old items.
    // Include pinned, filed and deleted captures so restores and moves work too.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS capture_text_keys(
            id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
            key BLOB NOT NULL
         ) STRICT;
         CREATE INDEX IF NOT EXISTS capture_text_lookup ON capture_text_keys(key);",
    )?;
    let mut stmt =
        tx.prepare("SELECT id,text,fingerprint FROM clips WHERE kind='text' AND origin='capture'")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let text: String = row.get(1)?;
        let exact: Vec<u8> = row.get(2)?;
        set_text_key(tx, &id, &text_key(&text, &exact))?;
    }
    Ok(())
}
