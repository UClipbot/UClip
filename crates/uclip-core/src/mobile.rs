//! Additive import for the bounded device text protocol. Its inventory
//! never describes deletes, mutations or membership in a desktop replica.
use crate::{history, replica, AppError, CoreService, ErrorCode};
use rusqlite::{params, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const WINDOW: usize = 100;
pub const TEXT_LIMIT: usize = 64 * 1024;

pub struct Text {
    pub id: Uuid,
    pub at: i64,
    pub text: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Merge {
    pub added: usize,
    pub deferred: usize,
}

fn exclusion(pattern: &str) -> Result<Option<regex::Regex>, AppError> {
    (!pattern.is_empty())
        .then(|| history::pattern(pattern, false))
        .transpose()
}

fn check_capacity(tx: &rusqlite::Transaction<'_>, max_items: u32) -> Result<(), AppError> {
    history::ensure_tab_capacity(tx, max_items, None)?;
    if replica::enrolled(tx)? {
        replica::check_capacity(tx)?;
    } else if history::history_payload_bytes(tx)? > history::MAX_LOCAL_HISTORY_BYTES {
        return Err(AppError::new(ErrorCode::LimitExceeded));
    }
    history::check_change_budget(tx)
}

fn remember(tx: &rusqlite::Transaction<'_>, id: Uuid) -> Result<bool, AppError> {
    Ok(tx
        .prepare_cached("INSERT OR IGNORE INTO mobile_receipts VALUES(?)")?
        .execute([id.as_bytes()])?
        == 1)
}

fn import(tx: &rusqlite::Transaction<'_>, incoming: Vec<Text>) -> Result<Merge, AppError> {
    let policy = history::read_capture_policy(tx)?;
    let pattern = exclusion(&policy.exclude_pattern)?;
    let mut result = Merge::default();
    tx.execute_batch("SAVEPOINT mobile_import")?;
    // Only missing phone bodies are candidates. Check against the current library
    // so unrelated captures during transfer do not invalidate the exchange.
    for Text { id, at, text } in incoming.into_iter().rev() {
        if !(1..=history::now() + 300_000).contains(&at) || !(1..=TEXT_LIMIT).contains(&text.len())
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        if pattern.as_ref().is_some_and(|p| p.is_match(&text)) || !remember(tx, id)? {
            continue;
        }
        let exact = history::capture::text_fingerprint(&text);
        let existing: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clips WHERE fingerprint=? AND kind='text' AND text=?)",
            params![exact, text],
            |r| r.get(0),
        )?;
        if existing {
            continue;
        }
        let local_id = Uuid::new_v4().to_string();
        tx.execute(
            "INSERT INTO clips(id,kind,text,data,fingerprint,captured_at,sequence,origin,revision,source_app)
             VALUES(?1,'text',?2,X'',?3,?4,(SELECT revision+1 FROM history_meta WHERE singleton=1),'capture',0,'UClip')",
            params![local_id, text, exact, at],
        )?;
        history::capture::set_text_key(tx, &local_id, &history::capture::text_key(&text, &exact))?;
        tx.execute(
            "UPDATE history_meta SET revision=revision+1 WHERE singleton=1",
            [],
        )?;
        result.added += 1;
    }
    if result.added > 0 {
        if let Err(error) = check_capacity(tx, policy.max_items) {
            if error.code != ErrorCode::LimitExceeded {
                return Err(error);
            }
            // Let the phone keep its new texts and receive our exports. Roll back
            // both the local additions and their receipts to allow a later retry.
            tx.execute_batch("ROLLBACK TO mobile_import")?;
            result.deferred = std::mem::take(&mut result.added);
        }
    }
    tx.execute_batch("RELEASE mobile_import")?;
    Ok(result)
}

impl CoreService {
    pub async fn mobile_snapshot(
        &self,
        exclude: impl Fn(&str) -> bool + Send + 'static,
    ) -> Result<Vec<Text>, AppError> {
        self.history_read_only(move |conn| {
            let tx = conn.unchecked_transaction()?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let policy = history::read_capture_policy(&tx)?;
            let pattern = exclusion(&policy.exclude_pattern)?;
            // Sort only keys. A large desktop history may contain many MiB of text.
            let mut query = tx.prepare(
                "SELECT id,captured_at FROM clips c WHERE deleted=0 AND pinned=0
                 AND collection IS NULL AND kind='text' AND octet_length(text) BETWEEN 1 AND ?1
                 AND captured_at>0 AND captured_at<=?2
                 AND NOT EXISTS (SELECT 1 FROM replica_local_clips l WHERE l.id=c.id)
                 ORDER BY captured_at DESC, id",
            )?;
            let mut rows = query.query(params![TEXT_LIMIT as i64, history::now() + 300_000])?;
            let mut read = tx.prepare("SELECT text FROM clips WHERE id=?")?;
            let mut seen = HashSet::new();
            let mut texts = Vec::new();
            while let Some(row) = rows.next()? {
                if Instant::now() >= deadline {
                    break;
                }
                let key: String = row.get(0)?;
                let at: i64 = row.get(1)?;
                let text: String = read.query_row([&key], |r| r.get(0))?;
                if exclude(&text)
                    || pattern.as_ref().is_some_and(|p| p.is_match(&text))
                    || !seen.insert(Sha256::digest(text.as_bytes()))
                {
                    continue;
                }
                // Phone UUIDs identify immutable versions. Editing or recapturing
                // text on a desktop can change the body or time under the same ID.
                let digest = Sha256::new()
                    .chain_update(key)
                    .chain_update(at.to_be_bytes())
                    .chain_update(text.as_bytes())
                    .finalize();
                let mut bytes = [0; 16];
                bytes.copy_from_slice(&digest[..16]);
                let id = uuid::Builder::from_custom_bytes(bytes).into_uuid();
                texts.push(Text { id, at, text });
                if texts.len() == WINDOW {
                    break;
                }
            }
            Ok(texts)
        })
        .await
    }

    /// Record only opaque exchanged IDs so that retries cannot recreate a version
    /// that the user has since edited, trashed or permanently removed.
    pub async fn merge_mobile(
        &self,
        incoming: Vec<Text>,
        shared: Vec<Uuid>,
        active: impl Fn() -> bool + Send + 'static,
    ) -> Result<Merge, AppError> {
        if incoming.len() > WINDOW || shared.len() > 2 * WINDOW {
            return Err(AppError::new(ErrorCode::LimitExceeded));
        }
        self.operation(move |storage| {
            let tx = storage
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if !active() {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS mobile_receipts(
                    id BLOB PRIMARY KEY
                ) STRICT, WITHOUT ROWID",
            )?;
            for id in shared {
                remember(&tx, id)?;
            }
            let result = import(&tx, incoming)?;
            if !active() {
                return Err(AppError::new(ErrorCode::Conflict));
            }
            tx.commit()?;
            Ok(result)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChangeClipPin, ClipPayload, EmptyTrash, PurgeTrash, UpdateCapturePolicy};

    async fn database() -> (tempfile::TempDir, CoreService) {
        let dir = tempfile::tempdir().unwrap();
        let core = CoreService::open(dir.path().join("db.sqlite3"))
            .await
            .unwrap();
        (dir, core)
    }

    fn phone(id: Uuid, text: &str) -> Text {
        Text {
            id,
            at: history::now(),
            text: text.into(),
        }
    }

    #[tokio::test]
    async fn desktop_keeps_more_than_the_phone_window_and_maintains_capture_index() {
        let (_dir, core) = database().await;
        for n in 0..105 {
            core.create_text(format!("history-{n}")).await.unwrap();
        }
        core.create_text("A".repeat(TEXT_LIMIT + 1)).await.unwrap();
        let pin = core.create_text("pinned".into()).await.unwrap();
        core.change_clip_pin(ChangeClipPin {
            id: pin,
            expected_revision: "0".into(),
            pinned: true,
        })
        .await
        .unwrap();
        core.create_text("invitation".into()).await.unwrap();
        let snapshot = core.mobile_snapshot(|t| t == "invitation").await.unwrap();
        assert_eq!(snapshot.len(), WINDOW);
        assert!(snapshot.iter().all(|t| t.text.starts_with("history-")));
        let incoming = vec![
            phone(Uuid::new_v4(), "from Android"),
            phone(Uuid::new_v4(), "history-0"),
        ];
        assert_eq!(
            core.merge_mobile(incoming, vec![], || true)
                .await
                .unwrap()
                .added,
            1
        );
        core.capture(ClipPayload::Text("from Android".into()))
            .await
            .unwrap();
        let count: i64 = core
            .history_read_only(|conn| {
                Ok(
                    conn.query_row("SELECT count(*) FROM clips WHERE deleted=0", [], |r| {
                        r.get(0)
                    })?,
                )
            })
            .await
            .unwrap();
        assert_eq!(count, 109);
    }

    #[tokio::test]
    async fn retries_after_delete_and_purge_do_not_restore_either_direction() {
        let (_dir, core) = database().await;
        core.enroll_replica().await.unwrap();
        let id = core.create_text("desktop".into()).await.unwrap();
        let mut snapshot = core.mobile_snapshot(|_| false).await.unwrap();
        let exported = snapshot.pop().unwrap();
        let remote = Uuid::new_v4();
        let import = || phone(remote, "phone");
        core.merge_mobile(vec![import()], vec![exported.id], || true)
            .await
            .unwrap();
        let phone_id: String = core
            .history_read_only(|c| {
                Ok(c.query_row("SELECT id FROM clips WHERE text='phone'", [], |r| r.get(0))?)
            })
            .await
            .unwrap();
        core.delete_clip(id).await.unwrap();
        core.delete_clip(phone_id).await.unwrap();
        core.purge_trash(PurgeTrash::All(EmptyTrash {
            expected_revision: core.history_revision().await.unwrap(),
        }))
        .await
        .unwrap();
        assert_eq!(
            core.merge_mobile(vec![exported, import()], vec![], || true)
                .await
                .unwrap()
                .added,
            0
        );
        assert!(core.mobile_snapshot(|_| false).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn capacity_and_cancellation_allow_retry_without_evicting_desktop_text() {
        let (_dir, core) = database().await;
        let id = Uuid::new_v4();
        let import = || vec![phone(id, "from phone")];
        let keep = core.create_text("keep".into()).await.unwrap();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        assert_eq!(
            core.merge_mobile(import(), vec![], move || calls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                == 0)
                .await
                .unwrap_err()
                .code,
            ErrorCode::Conflict
        );
        let policy = |max_items, expected_revision| UpdateCapturePolicy {
            enabled: true,
            short_text_filter: None,
            max_items,
            exclude_pattern: "^private".into(),
            expected_revision,
        };
        let result = core
            .update_capture_policy(policy(1, core.capture_policy().await.unwrap().revision))
            .await
            .unwrap();
        assert_eq!(
            core.merge_mobile(import(), vec![], || true).await.unwrap(),
            Merge {
                added: 0,
                deferred: 1
            }
        );
        assert!(core.read_clip(keep).await.is_ok());
        core.update_capture_policy(policy(2, result.revision))
            .await
            .unwrap();
        let mut items = import();
        let filtered = Uuid::new_v4();
        items.push(phone(filtered, "private text"));
        assert_eq!(
            core.merge_mobile(items, vec![], || true)
                .await
                .unwrap()
                .added,
            1
        );
        assert_eq!(core.mobile_snapshot(|_| false).await.unwrap().len(), 2);
        let mut relaxed = policy(3, core.capture_policy().await.unwrap().revision);
        relaxed.exclude_pattern.clear();
        core.update_capture_policy(relaxed).await.unwrap();
        let retried = core
            .merge_mobile(vec![phone(filtered, "private text")], vec![], || true)
            .await
            .unwrap();
        assert_eq!(retried.added, 1);
    }
}
