//! Local workflow data belongs to the same transactional writer as history.
//! Only user labels travel with a clip. Device shortcuts, queue order and OCR stay local.
use crate::{history, AppError, ClipVersion, CoreService, ErrorCode, Storage};
use rusqlite::{params, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

fn invalid() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}
fn conflict() -> AppError {
    AppError::new(ErrorCode::Conflict)
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<(), AppError> {
    if !tx
        .prepare("SELECT 1 FROM pragma_table_info('clips') WHERE name='labels'")?
        .exists([])?
    {
        tx.execute_batch("ALTER TABLE clips ADD COLUMN labels TEXT;")?;
    }
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS paste_queue(
            id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE, position INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE IF NOT EXISTS clip_shortcuts(
            id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE,
            binding TEXT NOT NULL UNIQUE COLLATE NOCASE
         ) STRICT;
         CREATE TABLE IF NOT EXISTS clip_formats(
            id TEXT PRIMARY KEY REFERENCES clips(id) ON DELETE CASCADE, html TEXT,rtf BLOB,ocr TEXT,
            bytes INTEGER AS (coalesce(length(CAST(html AS BLOB)),0) + coalesce(length(rtf),0)
                + coalesce(length(CAST(ocr AS BLOB)),0)) STORED
         ) STRICT;
         CREATE TRIGGER IF NOT EXISTS formats_insert AFTER INSERT ON clip_formats BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+NEW.bytes WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS formats_update AFTER UPDATE ON clip_formats BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes+NEW.bytes-OLD.bytes WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS formats_delete AFTER DELETE ON clip_formats BEGIN
            UPDATE history_usage SET payload_bytes=payload_bytes-OLD.bytes WHERE singleton=1;
         END;
         CREATE TRIGGER IF NOT EXISTS clips_clear_workflow AFTER UPDATE OF deleted,pinned,collection ON clips BEGIN
            DELETE FROM paste_queue WHERE id=NEW.id AND NEW.deleted=1;
            DELETE FROM clip_shortcuts WHERE id=NEW.id AND (NEW.deleted=1 OR (NEW.pinned=0 AND NEW.collection IS NULL));
         END;
         CREATE TRIGGER IF NOT EXISTS clips_clear_formats AFTER UPDATE OF fingerprint ON clips
         WHEN NEW.fingerprint IS NOT OLD.fingerprint BEGIN
            DELETE FROM clip_formats WHERE id=NEW.id;
         END;",
    )?;
    crate::replica::migrate_clip_note(tx)
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Labels {
    pub title: String,
    pub tags: Vec<String>,
}
impl Labels {
    pub(crate) fn parse(raw: Option<&str>) -> Result<Self, AppError> {
        let Some(raw) = raw else {
            return Ok(Self::default());
        };
        if raw.len() > 8192 {
            return Err(invalid());
        }
        let value: Self = serde_json::from_str(raw).map_err(|_| invalid())?;
        let valid = |s: &str, n| s.len() <= n && !s.chars().any(char::is_control) && s.trim() == s;
        if !valid(&value.title, 512)
            || value.tags.len() > 32
            || value
                .tags
                .iter()
                .any(|tag| tag.is_empty() || !valid(tag, 128))
        {
            return Err(invalid());
        }
        Ok(value)
    }
}

#[derive(Default, Clone, Debug)]
pub struct Formats {
    pub html: Option<String>,
    pub rtf: Option<Vec<u8>>,
}
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct QueueRow {
    pub id: String,
    pub label: String,
    pub revision: String,
    pub kind: String,
}
#[derive(Serialize, Debug, Default)]
pub struct DeskState {
    pub queue: Vec<QueueRow>,
    pub bindings: std::collections::BTreeMap<String, String>,
}

#[derive(Default, Deserialize, Debug)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct SearchOptions {
    pub fuzzy: bool,
    pub used: String,
    pub source: String,
    pub tag: String,
    pub since: Option<i64>,
    pub kind: String,
}

impl Storage {
    fn desk(&self) -> Result<DeskState, AppError> {
        let mut q = self.connection.prepare_cached(
            "SELECT c.id, coalesce(nullif(json_extract(c.labels,'$.title'),''),
                 nullif(substr(c.text,1,96),''),printf('%d × %d',width,height)),c.revision,c.kind
             FROM paste_queue q JOIN clips c ON c.id=q.id
             WHERE c.deleted=0 ORDER BY q.position,c.id",
        )?;
        let queue = q
            .query_map([], |r| {
                Ok(QueueRow {
                    id: r.get(0)?,
                    label: r.get(1)?,
                    revision: r.get::<_, i64>(2)?.to_string(),
                    kind: r.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut b = self
            .connection
            .prepare_cached("SELECT id,binding FROM clip_shortcuts")?;
        let bindings = b
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(DeskState { queue, bindings })
    }
    fn queue(&mut self, action: &str, ids: &[String]) -> Result<DeskState, AppError> {
        if ids.is_empty() || ids.len() > 500 {
            return Err(invalid());
        }
        let tx = self.connection.transaction()?;
        let mut queue = tx
            .prepare("SELECT id FROM paste_queue ORDER BY position,id")?
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        match action {
            "add" => {
                for id in ids {
                    if !tx
                        .prepare_cached("SELECT 1 FROM clips WHERE deleted=0 AND id=?")?
                        .exists([id])?
                    {
                        return Err(conflict());
                    }
                    if !queue.contains(id) {
                        queue.push(id.clone());
                    }
                }
            }
            "remove" | "up" | "down" if ids.len() == 1 => {
                let i = queue
                    .iter()
                    .position(|v| *v == ids[0])
                    .ok_or_else(conflict)?;
                match action {
                    "remove" => {
                        queue.remove(i);
                    }
                    "up" if i > 0 => queue.swap(i, i - 1),
                    "down" if i + 1 < queue.len() => queue.swap(i, i + 1),
                    _ => {}
                }
            }
            "consume" | "consumeMerged" if queue.starts_with(ids) => {
                // A merged paste writes generated text, bypassing the normal
                // per-clip copy path. Record usage and dequeue atomically.
                if action == "consumeMerged" {
                    let used_at = history::now();
                    let mut mark = tx.prepare_cached(
                        "UPDATE clips SET last_used_at=?,revision=revision+1 WHERE id=? AND deleted=0 AND kind='text'",
                    )?;
                    for id in ids {
                        if mark.execute(params![used_at, id])? != 1 {
                            return Err(conflict());
                        }
                    }
                    Self::promote_pasted_in(&tx, ids)?;
                }
                queue.drain(..ids.len());
            }
            "consume" | "consumeMerged" => return Err(conflict()),
            _ => return Err(invalid()),
        }
        if queue.len() > 500 {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        tx.execute("DELETE FROM paste_queue", [])?;
        for (index, id) in queue.into_iter().enumerate() {
            tx.execute(
                "INSERT INTO paste_queue(id,position) VALUES(?,?)",
                params![id, index as i64],
            )?;
        }
        tx.commit()?;
        self.desk()
    }
    // Only a confirmed step records usage. Preparing a clipboard or rewinding
    // must never promote a clip, nor undo a paste in the receiving application.
    fn step_queue(&mut self, mut clip: ClipVersion, undo: bool) -> Result<ClipVersion, AppError> {
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let revision: i64 = clip.expected_revision.parse().map_err(|_| invalid())?;
        if undo {
            let restored = tx.execute(
                "INSERT INTO paste_queue(id,position)
                 SELECT id,coalesce((SELECT min(position)-1 FROM paste_queue),0) FROM clips
                 WHERE id=?1 AND revision=?2 AND deleted=0
                 AND NOT EXISTS(SELECT 1 FROM paste_queue WHERE id=?1)
                 AND (SELECT count(*) FROM paste_queue)<500",
                params![clip.id, revision],
            )?;
            if restored != 1 {
                return Err(conflict());
            }
        } else {
            let used = tx.execute(
                "UPDATE clips SET last_used_at=?1,revision=revision+1 WHERE id=?2 AND revision=?3
                 AND deleted=0 AND id=(SELECT id FROM paste_queue ORDER BY position,id LIMIT 1)",
                params![history::now(), clip.id, revision],
            )?;
            if used != 1 {
                return Err(conflict());
            }
            Self::promote_pasted_in(&tx, std::slice::from_ref(&clip.id))?;
            tx.execute("DELETE FROM paste_queue WHERE id=?", [&clip.id])?;
            clip.expected_revision = (revision + 1).to_string();
        }
        tx.commit()?;
        Ok(clip)
    }
    fn labels(&mut self, clip: ClipVersion, mut labels: Labels) -> Result<(), AppError> {
        labels.title = labels.title.trim().to_owned();
        let mut seen = std::collections::HashSet::new();
        labels.tags = labels
            .tags
            .into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
            .collect();
        let json = serde_json::to_string(&labels).map_err(|_| invalid())?;
        Labels::parse(Some(&json))?;
        let tx = self.connection.transaction()?;
        let rev = history::mutation_revision(&clip.expected_revision)?;
        let json = (!labels.title.is_empty() || !labels.tags.is_empty()).then_some(json);
        if tx.execute(
            "UPDATE clips SET labels=?,revision=revision+1 WHERE id=? AND deleted=0 AND revision=?",
            params![json, clip.id, rev],
        )? != 1
        {
            return Err(conflict());
        }
        tx.execute("UPDATE history_meta SET revision=revision+1", [])?;
        history::check_change_budget(&tx)?;
        tx.commit()?;
        Ok(())
    }
    fn cleanup(&mut self, days: u32, count: u32) -> Result<u32, AppError> {
        if days == 0 && count == 0 {
            return Ok(0);
        }
        let tx = self.connection.transaction()?;
        let limit = history::MAX_TRASH_ITEMS.saturating_sub(history::trash_count(&tx)?);
        let cutoff = history::now().saturating_sub(i64::from(days) * 86_400_000);
        // Clean only automatic captures. Never discard pinned, organized, annotated,
        // used or queued records, or evict previously trashed records.
        let changed = tx.execute(
            "UPDATE clips SET deleted=1,revision=revision+1 WHERE id IN (
                SELECT id FROM (
                    SELECT id,captured_at,row_number() OVER(ORDER BY captured_at DESC,sequence DESC,id) AS n
                    FROM clips WHERE deleted=0 AND origin='capture' AND pinned=0 AND collection IS NULL
                        AND last_used_at IS NULL AND pasted_at=0 AND note IS NULL AND labels IS NULL
                        AND id NOT IN(SELECT id FROM paste_queue)
                ) WHERE (?1>0 AND captured_at<?2) OR (?3>0 AND n>?3) ORDER BY n DESC LIMIT ?4
            )",
            params![days,cutoff,count,limit],
        )?;
        if changed > 0 {
            tx.execute("UPDATE history_meta SET revision=revision+1", [])?;
            history::check_change_budget(&tx)?;
        }
        tx.commit()?;
        Ok(changed as u32)
    }
}

impl CoreService {
    pub async fn bound_revision(&self, id: String, binding: String) -> Result<String, AppError> {
        self.operation(move |s| {
            s.connection.query_row(
                "SELECT CAST(c.revision AS TEXT) FROM clips c JOIN clip_shortcuts b ON b.id=c.id
                 WHERE c.deleted=0 AND c.id=? AND b.binding=?",
                params![id,binding],
                |r| r.get(0),
            ).optional()?.ok_or_else(conflict)
        })
        .await
    }
    pub async fn desk(&self) -> Result<DeskState, AppError> {
        self.operation(|s| s.desk()).await
    }
    pub async fn queue(&self, action: String, ids: Vec<String>) -> Result<DeskState, AppError> {
        self.operation(move |s| s.queue(&action, &ids)).await
    }
    pub async fn step_queue(&self, clip: ClipVersion, undo: bool) -> Result<ClipVersion, AppError> {
        self.operation(move |s| s.step_queue(clip, undo)).await
    }
    pub async fn cleanup(&self, days: u32, count: u32) -> Result<u32, AppError> {
        self.operation(move |s| s.cleanup(days, count)).await
    }
    pub async fn label_clip(&self, clip: ClipVersion, labels: Labels) -> Result<(), AppError> {
        self.operation(move |s| s.labels(clip, labels)).await
    }
    pub async fn bind_clip(&self, id: String, binding: String) -> Result<(), AppError> {
        if binding.len() > 96 {
            return Err(invalid());
        }
        self.operation(move |s| {
            if binding.is_empty() {
                s.connection
                    .execute("DELETE FROM clip_shortcuts WHERE id=?", [id])?;
                return Ok(());
            }
            let result = s.connection.execute(
                "INSERT INTO clip_shortcuts SELECT id,? FROM clips
                 WHERE id=? AND deleted=0 AND (pinned=1 OR collection IS NOT NULL)
                 ON CONFLICT(id) DO UPDATE SET binding=excluded.binding",
                params![binding, id],
            );
            match result {
                Ok(1) => Ok(()),
                Ok(_) => Err(conflict()),
                Err(e)
                    if e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) =>
                {
                    Err(AppError::new(ErrorCode::ShortcutConflict))
                }
                Err(e) => Err(e.into()),
            }
        })
        .await
    }
    pub async fn store_ocr(&self, clip: ClipVersion, text: String) -> Result<(), AppError> {
        if text.is_empty() || text.len() > 1024 * 1024 {
            return Err(invalid());
        }
        self.operation(move |s| {
            let tx = s.connection.transaction()?;
            let previous = history::history_payload_bytes(&tx)?;
            let updated = tx.execute(
                "INSERT INTO clip_formats(id,ocr) SELECT id,? FROM clips
                 WHERE id=? AND revision=? AND kind='image' AND deleted=0
                 ON CONFLICT(id) DO UPDATE SET ocr=excluded.ocr",
                params![
                    text,
                    clip.id,
                    history::mutation_revision(&clip.expected_revision)?
                ],
            )?;
            if updated != 1 {
                return Err(conflict());
            }
            if history::history_payload_bytes(&tx)? > previous.max(history::MAX_LOCAL_HISTORY_BYTES)
            {
                return Err(AppError::new(ErrorCode::LimitExceeded));
            }
            tx.execute("UPDATE history_meta SET revision=revision+1", [])?;
            tx.commit()?;
            Ok(())
        })
        .await
    }
    pub async fn formats(&self, id: String, text: String) -> Result<Formats, AppError> {
        self.history_read_only(move |db| {
            let row = db
                .query_row(
                    "SELECT html,rtf FROM clip_formats f JOIN clips c ON c.id=f.id
                 WHERE c.id=? AND c.text=? AND c.deleted=0",
                    params![id, text],
                    |r| {
                        Ok(Formats {
                            html: r.get(0)?,
                            rtf: r.get(1)?,
                        })
                    },
                )
                .optional()?;
            Ok(row.unwrap_or_default())
        })
        .await
    }
    pub async fn capture_formats(
        &self,
        payload: crate::ClipPayload,
        source: Option<String>,
        formats: Formats,
    ) -> Result<Option<String>, AppError> {
        self.operation(move |s| s.capture_formatted(payload, source, formats))
            .await
    }
}
