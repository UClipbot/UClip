//! One release only. Remove this module, its call sites and the packaging
//! reminder after the first package containing this fix. Keep named writes,
//! strict validation and partial sync reporting.
use super::{storage_error, ReplicaBody, ReplicaEntry, ReplicaStamp, MAX_DEVICES};
use crate::AppError;
use rusqlite::{params, Transaction};

// Keep only the two original fields and identity, never duplicate the payload.
// The repair metadata follows the lifetime of the clip, including trash.
pub(super) struct Repair {
    key: String,
    labels: String,
}

impl Repair {
    pub(super) fn backup(self, tx: &Transaction<'_>, id: &str) -> Result<(), AppError> {
        tx.execute(
            "INSERT OR IGNORE INTO replica_host_repairs(id,original_key,labels,source_host)
             VALUES(?1,?2,?3,NULL)",
            params![id, self.key, self.labels],
        )?;
        Ok(())
    }
}

pub(crate) fn migrate(tx: &Transaction<'_>) -> Result<(), AppError> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS replica_host_repairs(
        id TEXT NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
        original_key TEXT PRIMARY KEY, labels TEXT NOT NULL, source_host TEXT
    ) STRICT;",
    )?;
    // Old 15-element tuples end in source_host. The independent projection
    // lets us confirm even a lowercase or non-ASCII hostname without guessing.
    let candidates = {
        let mut statement = tx.prepare(
            "SELECT h.key,c.id,c.source_host FROM clips c JOIN replica_heads h ON h.id=c.id
             WHERE h.kind=1 AND h.removed=0 AND c.labels IS NULL AND c.source_host IS NOT NULL",
        )?;
        let rows = statement.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    for (key, id, host) in candidates {
        let raw: Vec<u8> = tx
            .prepare_cached("SELECT body FROM replica_heads WHERE key=?1")?
            .query_row([&key], |r| r.get(0))?;
        let Ok(mut body) = rmp_serde::from_slice::<ReplicaBody>(&raw) else {
            continue;
        };
        let ReplicaBody::Clip {
            ref mut labels,
            ref mut source_host,
            ..
        } = body
        else {
            continue;
        };
        if source_host.is_some()
            || labels.as_deref() != Some(host.as_str())
            || !crate::history::valid_host(&host)
            || crate::workflow::Labels::parse(Some(&host)).is_ok()
        {
            continue;
        }
        drop(raw);
        *source_host = labels.take().map(String::from);
        let encoded = rmp_serde::to_vec_named(&body).map_err(|_| storage_error())?;
        tx.execute(
            "UPDATE replica_heads SET body=?1 WHERE key=?2",
            params![encoded, key],
        )?;
        Repair { key, labels: host }.backup(tx, &id)?;
    }
    Ok(())
}

// A named record may already have been exported from a misread compact head.
// Require a hostname shape and some device-name evidence for ambiguous values.
// Plain lowercase words, JSON fragments and arbitrary free text stay invalid.
fn looks_like_legacy_host(value: &str) -> bool {
    value.len() <= 253
        && value.bytes().any(|b| b.is_ascii_alphabetic())
        && value
            .bytes()
            .any(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'.')
        && value.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

pub(super) fn recover(entry: &mut ReplicaEntry) -> Option<Repair> {
    let ReplicaBody::Clip {
        labels,
        source_host,
        ..
    } = entry.body.as_mut()?
    else {
        return None;
    };
    let value = labels.as_deref()?;
    if source_host.is_some()
        || !looks_like_legacy_host(value)
        || !crate::history::valid_host(value)
        || crate::workflow::Labels::parse(Some(value)).is_ok()
    {
        return None;
    }
    let repair = Repair {
        key: entry.stamp.key(),
        labels: value.to_owned(),
    };
    *source_host = labels.take().map(String::from);
    Some(repair)
}

// A stamp also names the immutable remote object. Publish a causal successor
// so a fresh peer can read the correction without understanding the old bug.
// Retain the event time so a later real edit wins over the metadata repair.
pub(super) fn advance(tx: &Transaction<'_>, stamp: &mut ReplicaStamp) -> Result<(), AppError> {
    let (device, counter): (String, i64) = tx.query_row(
        "SELECT device,counter FROM replica_state WHERE singleton=1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let observed = stamp.clock.get(&device);
    if observed.is_none() && stamp.clock.len() == MAX_DEVICES {
        return Ok(());
    }
    let current = counter.max(observed.copied().unwrap_or_default());
    if current >= i64::MAX - 1 {
        return Ok(());
    }
    let next = current + 1;
    stamp.clock.insert(device.clone(), next);
    stamp.writer = device;
    stamp.counter = next;
    stamp.validate()
}

#[cfg(test)]
mod tests {
    use super::ReplicaBody;
    use crate::Storage;

    #[test]
    fn compact_heads_are_repaired_once_and_keep_original_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.sqlite3");
        let mut store = Storage::open(&path).unwrap();
        store.source_host = Some("studio".into());
        store.save_replica_profile("group".into(), false).unwrap();
        store.create_text("example".into()).unwrap();
        let stamp = store.replica_inventory().unwrap().pop().unwrap();
        store.replica_entry(&stamp).unwrap().unwrap();
        // The v0.8.3 tuple and the later tuple with omitted labels have the same shape.
        let old = std::collections::BTreeMap::from([(
            "Clip",
            (
                "text",
                "example",
                Vec::<u8>::new(),
                None::<u32>,
                None::<u32>,
                true,
                false,
                false,
                None::<String>,
                10i64,
                1i64,
                None::<String>,
                None::<String>,
                "my note",
                "studio",
            ),
        )]);
        let raw = rmp_serde::to_vec(&old).unwrap();
        store
            .connection
            .execute("UPDATE replica_heads SET body=?1", [&raw])
            .unwrap();
        store
            .connection
            .pragma_update(None, "user_version", 33)
            .unwrap();
        drop(store);

        let mut reopened = Storage::open(&path).unwrap();
        let entry = reopened.replica_entry(&stamp).unwrap().unwrap();
        assert!(matches!(entry.body, Some(ReplicaBody::Clip {
            labels: None, note: Some(note), source_host: Some(host), ..
        }) if host == "studio" && note == "my note"));
        let repaired: Vec<u8> = reopened
            .connection
            .query_row("SELECT body FROM replica_heads", [], |r| r.get(0))
            .unwrap();
        assert_ne!(repaired, raw);
        let backup: (String, Option<String>) = reopened
            .connection
            .query_row(
                "SELECT labels,source_host FROM replica_host_repairs WHERE original_key=?1",
                [stamp.key()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(backup, ("studio".into(), None));
        drop(reopened);
        let reopened = Storage::open(&path).unwrap();
        assert_eq!(
            reopened
                .connection
                .query_row("SELECT body FROM replica_heads", [], |r| r
                    .get::<_, Vec<u8>>(0))
                .unwrap(),
            repaired
        );
    }

    #[test]
    fn named_legacy_host_recovery_does_not_weaken_label_validation() {
        let directory = tempfile::tempdir().unwrap();
        let mut source = Storage::open(&directory.path().join("source")).unwrap();
        let mut receiver = Storage::open(&directory.path().join("receiver")).unwrap();
        source.enroll_replica().unwrap();
        receiver.enroll_replica().unwrap();
        let id = source.create_text("example".into()).unwrap();
        let stamp = source.replica_inventory().unwrap().pop().unwrap();
        for (raw, host) in [
            ("MacBook1", Some("Existing")),
            ("not-json", None),
            (r#"{"title":"MacBook1"}"#, None),
            ("MacBook1\n", None),
            ("-MacBook1", None),
            ("null", None),
        ] {
            let mut entry = source.replica_entry(&stamp).unwrap().unwrap();
            let Some(ReplicaBody::Clip {
                labels,
                source_host,
                ..
            }) = &mut entry.body
            else {
                panic!()
            };
            *labels = Some(raw.into());
            *source_host = host.map(str::to_owned);
            let error = receiver.apply_replica_entry(entry).unwrap_err();
            assert_eq!(error.code, crate::ErrorCode::InvalidInput);
            assert!(receiver.replica_inventory().unwrap().is_empty());
        }

        let mut entry = source.replica_entry(&stamp).unwrap().unwrap();
        let Some(ReplicaBody::Clip { labels, .. }) = &mut entry.body else {
            panic!()
        };
        *labels = Some("MacBook1".into());
        assert!(receiver.apply_replica_entry(entry).unwrap());
        let projected: (Option<String>, String) = receiver
            .connection
            .query_row(
                "SELECT labels,source_host FROM clips WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(projected, (None, "MacBook1".into()));
        let successor = receiver.replica_inventory().unwrap().pop().unwrap();
        assert!(successor.compare_version(&stamp).is_gt());
        assert_eq!(successor.changed_at, stamp.changed_at);
        assert_eq!(successor.writer, receiver.replica_device().unwrap());
        let backup: String = receiver
            .connection
            .query_row(
                "SELECT labels FROM replica_host_repairs WHERE original_key=?1",
                [stamp.key()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(backup, "MacBook1");
    }
}
