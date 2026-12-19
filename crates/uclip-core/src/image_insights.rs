//! Local, derived image descriptions. The user-owned note and replicated clip
//! body remain untouched. A negative result is never a permanent exclusion.
use crate::{AppError, ClipVersion, CoreService, ErrorCode};
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::collections::HashSet;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInsight {
    pub description: String,
    pub visible_text: String,
    pub tags: Vec<String>,
}

/// Shared matching rules for local lookups and freshly merged AI responses.
pub struct ImageCriteria {
    object: Option<String>,
    writing: Option<String>,
    require_text: bool,
}

impl ImageCriteria {
    pub fn new(object: Option<&str>, writing: Option<&str>, require_text: bool) -> Self {
        Self {
            object: object.map(normalize),
            writing: writing.map(normalize),
            require_text,
        }
    }

    fn matches_fields(&self, tags: &[String], text: &str) -> bool {
        // A tag is a whole object name ("cat" should not find "calculator").
        (!self.require_text || !text.trim().is_empty())
            && self
                .object
                .as_ref()
                .is_none_or(|term| tags.iter().any(|tag| normalize(tag) == *term))
            && self
                .writing
                .as_ref()
                .is_none_or(|term| normalize(text).contains(term))
    }

    pub fn matches(&self, note: &ImageInsight) -> bool {
        self.matches_fields(&note.tags, &note.visible_text)
    }
}

impl ImageInsight {
    /// Prefer an explicit verdict over incidental tags from this response.
    pub fn record_object(&mut self, term: &str, depicted: bool) {
        let key = normalize(term);
        self.tags.retain(|tag| normalize(tag) != key);
        if depicted {
            self.tags.insert(0, term.trim().to_owned());
        }
    }
}

fn normalize(term: &str) -> String {
    term.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn parse_tags(value: &str) -> Result<Vec<String>, AppError> {
    serde_json::from_str(value).map_err(|_| AppError::new(ErrorCode::Storage))
}

const ACTIVE: &str =
    "FROM image_insights i JOIN clips c ON c.id=i.id AND c.fingerprint=i.fingerprint
    WHERE c.deleted=0 AND c.kind='image'";
const MAX_RECENT_AI_SEARCHES: i64 = 12;
const MAX_AI_SEARCH_BYTES: usize = 64 * 1024;

impl CoreService {
    pub async fn image_insight(&self, id: String) -> Result<Option<ImageInsight>, AppError> {
        self.history_read_only(move |conn| {
            let row: Option<(String, String, String)> = conn
                .query_row(
                    &format!("SELECT description,visible_text,tags {ACTIVE} AND c.id=?1"),
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            row.map(|(description, visible_text, tags)| {
                Ok(ImageInsight {
                    description,
                    visible_text,
                    tags: parse_tags(&tags)?,
                })
            })
            .transpose()
        })
        .await
    }

    pub async fn clear_image_insight(&self, id: String) -> Result<(), AppError> {
        self.operation(move |storage| {
            storage
                .connection
                .execute("DELETE FROM image_insights WHERE id=?1", [id])?;
            Ok(())
        })
        .await
    }

    /// Read only the fields needed for the query, never the image pixels.
    pub async fn image_matches(
        &self,
        criteria: ImageCriteria,
    ) -> Result<HashSet<String>, AppError> {
        self.history_read_only(move |conn| {
            let tags = if criteria.object.is_some() {
                "i.tags"
            } else {
                "'[]'"
            };
            let text = if criteria.writing.is_some() || criteria.require_text {
                "i.visible_text"
            } else {
                "''"
            };
            let mut statement = conn.prepare(&format!("SELECT i.id, {tags}, {text} {ACTIVE}"))?;
            let mut rows = statement.query([])?;
            let mut ids = HashSet::new();
            while let Some(row) = rows.next()? {
                let tags = if criteria.object.is_some() {
                    parse_tags(&row.get::<_, String>(1)?)?
                } else {
                    Vec::new()
                };
                let text = row
                    .get_ref(2)?
                    .as_str()
                    .map_err(|_| AppError::new(ErrorCode::Storage))?;
                if criteria.matches_fields(&tags, text) {
                    ids.insert(row.get(0)?);
                }
            }
            Ok(ids)
        })
        .await
    }

    pub async fn remember_ai_search(&self, filters: String) -> Result<i64, AppError> {
        if filters.trim().is_empty()
            || filters.len() > MAX_AI_SEARCH_BYTES
            || filters.contains('\0')
        {
            return Err(AppError::new(ErrorCode::InvalidInput));
        }
        self.operation(move |storage| {
            let tx = storage.connection.transaction()?;
            let id: i64 = tx.query_row(
                "INSERT INTO ai_searches(filters,touched)
                 VALUES(?1,COALESCE((SELECT MAX(touched) FROM ai_searches),0)+1)
                 ON CONFLICT(filters) DO UPDATE SET touched=excluded.touched
                 RETURNING id",
                [&filters],
                |row| row.get(0),
            )?;
            tx.execute(
                "DELETE FROM ai_searches WHERE id NOT IN
                 (SELECT id FROM ai_searches ORDER BY touched DESC,id DESC LIMIT ?1)",
                [MAX_RECENT_AI_SEARCHES],
            )?;
            tx.commit()?;
            Ok(id)
        })
        .await
    }

    pub async fn recent_ai_searches(&self) -> Result<Vec<(i64, String)>, AppError> {
        self.history_read_only(|conn| {
            let mut statement = conn.prepare(
                "SELECT id,filters FROM ai_searches ORDER BY touched DESC,id DESC LIMIT ?1",
            )?;
            let mut rows = statement.query([MAX_RECENT_AI_SEARCHES])?;
            let mut searches = Vec::new();
            while let Some(row) = rows.next()? {
                searches.push((row.get(0)?, row.get(1)?));
            }
            Ok(searches)
        })
        .await
    }

    pub async fn clear_ai_searches(&self) -> Result<(), AppError> {
        self.operation(|storage| {
            storage.connection.execute("DELETE FROM ai_searches", [])?;
            Ok(())
        })
        .await
    }

    pub async fn checked_images(&self, search_id: i64) -> Result<HashSet<String>, AppError> {
        self.history_read_only(move |conn| {
            let mut statement = conn.prepare(
                "SELECT ch.clip_id
                 FROM ai_image_checks ch
                 JOIN image_insights i ON i.id=ch.clip_id
                 JOIN clips c ON c.id=i.id AND c.fingerprint=i.fingerprint
                 WHERE ch.search_id=?1 AND c.deleted=0 AND c.kind='image'",
            )?;
            let mut rows = statement.query([search_id])?;
            let mut ids = HashSet::new();
            while let Some(row) = rows.next()? {
                ids.insert(row.get(0)?);
            }
            Ok(ids)
        })
        .await
    }

    /// Return the merged records so a combined search sees the same evidence
    /// now and on a later lookup, even when OCR improves across scans.
    pub async fn save_image_insights(
        &self,
        items: Vec<(ClipVersion, ImageInsight)>,
    ) -> Result<Vec<(String, ImageInsight)>, AppError> {
        self.save_scanned_images(items, None).await
    }

    pub async fn save_scanned_images(
        &self,
        items: Vec<(ClipVersion, ImageInsight)>,
        search_id: Option<i64>,
    ) -> Result<Vec<(String, ImageInsight)>, AppError> {
        self.operation(move |storage| {
            let tx = storage.connection.transaction()?;
            let active_search = match search_id {
                Some(id) => tx
                    .query_row("SELECT 1 FROM ai_searches WHERE id=?1", [id], |_| Ok(()))
                    .optional()?
                    .map(|()| id),
                None => None,
            };
            let mut saved = Vec::with_capacity(items.len());
            for (clip, insight) in items {
                let (id, insight) = save_one(&tx, clip, insight)?;
                if let Some(search_id) = active_search {
                    tx.execute(
                        "INSERT OR IGNORE INTO ai_image_checks(search_id,clip_id) VALUES(?1,?2)",
                        params![search_id, id],
                    )?;
                }
                saved.push((id, insight));
            }
            tx.commit()?;
            Ok(saved)
        })
        .await
    }
}

fn save_one(
    tx: &rusqlite::Transaction<'_>,
    clip: ClipVersion,
    mut insight: ImageInsight,
) -> Result<(String, ImageInsight), AppError> {
    if insight
        .tags
        .iter()
        .chain([&insight.description, &insight.visible_text])
        .any(|s| s.contains('\0'))
    {
        return Err(AppError::new(ErrorCode::InvalidInput));
    }
    insight
        .description
        .truncate(insight.description.floor_char_boundary(2048));
    insight
        .visible_text
        .truncate(insight.visible_text.floor_char_boundary(16384));
    insight
        .tags
        .retain(|s| !s.trim().is_empty() && s.len() <= 1024);
    let mut seen = HashSet::new();
    insight
        .tags
        .retain(|s| seen.len() < 32 && seen.insert(normalize(s)));
    let previous: Option<(String, String, String)> = tx
        .query_row(
            &format!("SELECT description,visible_text,tags {ACTIVE} AND c.id=?1"),
            [&clip.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((description, visible_text, tags)) = previous {
        insight.tags.extend(
            parse_tags(&tags)?
                .into_iter()
                .filter(|tag| seen.insert(normalize(tag))),
        );
        insight.tags.truncate(64);
        if insight.description.is_empty() {
            insight.description = description;
        }
        // Later scans may transcribe different parts of a dense screenshot.
        if visible_text.contains(&insight.visible_text) {
            insight.visible_text = visible_text;
        } else if !visible_text.is_empty() && !insight.visible_text.contains(&visible_text) {
            insight.visible_text.push('\n');
            insight.visible_text.push_str(&visible_text);
            insight
                .visible_text
                .truncate(insight.visible_text.floor_char_boundary(16384));
        }
    }
    let tags =
        serde_json::to_string(&insight.tags).map_err(|_| AppError::new(ErrorCode::Storage))?;
    let changed = tx.execute(
        "INSERT INTO image_insights(id,fingerprint,description,visible_text,tags)
         SELECT id,fingerprint,?3,?4,?5 FROM clips
         WHERE id=?1 AND revision=?2 AND kind='image' AND deleted=0
         ON CONFLICT(id) DO UPDATE SET
             fingerprint=excluded.fingerprint,
             description=excluded.description,
             visible_text=excluded.visible_text,
             tags=excluded.tags",
        params![
            clip.id,
            clip.expected_revision,
            insight.description,
            insight.visible_text,
            tags
        ],
    )?;
    if changed != 1 {
        return Err(AppError::new(ErrorCode::Conflict));
    }
    Ok((clip.id, insight))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ClipPayload, EmptyTrash, PurgeTrash, UpdateClipNote};

    fn object(term: &str) -> ImageCriteria {
        ImageCriteria::new(Some(term), None, false)
    }
    fn writing(term: &str) -> ImageCriteria {
        ImageCriteria::new(None, Some(term), false)
    }

    #[test]
    fn object_verdicts_normalize_case_and_spacing_consistently() {
        let mut note = ImageInsight {
            description: String::new(),
            visible_text: String::new(),
            tags: vec!["  RÈGLE  jaune ".into(), "yellow".into()],
        };
        note.record_object("règle jaune", false);
        assert!(!object("RÈGLE JAUNE").matches(&note));
        assert!(object("Yellow").matches(&note));
        note.record_object(" règle jaune ", true);
        assert!(object("RÈGLE  JAUNE").matches(&note));
    }

    fn entry(
        id: &str,
        revision: &str,
        tag: &str,
        visible_text: &str,
    ) -> (ClipVersion, ImageInsight) {
        (
            ClipVersion {
                id: id.into(),
                expected_revision: revision.into(),
            },
            ImageInsight {
                description: "A ruler on a desk".into(),
                tags: vec![tag.into()],
                visible_text: visible_text.into(),
            },
        )
    }

    #[tokio::test]
    async fn insights_survive_restart_without_mutating_notes_or_history_and_expire_on_purge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = CoreService::open(path.clone()).await.unwrap();
        let id = db
            .capture(ClipPayload::Image {
                width: 1,
                height: 1,
                rgba: vec![1, 2, 3, 255],
            })
            .await
            .unwrap()
            .unwrap();
        db.update_clip_note(UpdateClipNote {
            id: id.clone(),
            expected_revision: "0".into(),
            note: Some("user".into()),
        })
        .await
        .unwrap();
        let revision = db.history_revision().await.unwrap();
        db.save_image_insights(vec![entry(&id, "1", "Ruler", "15 cm\n标尺")])
            .await
            .unwrap();
        assert_eq!(db.history_revision().await.unwrap(), revision);
        db.shutdown().await.unwrap();
        let db = CoreService::open(path.clone()).await.unwrap();
        let page = db.filter_history(Default::default(), 1).await.unwrap();
        assert_eq!(page.items[0].revision, "1");
        assert_eq!(page.items[0].note.as_deref(), Some("user"));
        let hit = HashSet::from([id.clone()]);
        assert_eq!(
            db.image_matches(ImageCriteria::new(None, None, true))
                .await
                .unwrap(),
            hit
        );
        assert_eq!(db.image_matches(object("ruler")).await.unwrap(), hit);
        assert_eq!(db.image_matches(writing("CM 标尺")).await.unwrap(), hit);
        assert!(db.image_matches(writing("ruler")).await.unwrap().is_empty());
        assert!(db.image_matches(object("rule")).await.unwrap().is_empty());
        db.save_image_insights(vec![entry(&id, "1", "desk", "abc")])
            .await
            .unwrap();
        assert_eq!(db.image_matches(object("ruler")).await.unwrap(), hit);
        assert_eq!(db.image_matches(writing("abc")).await.unwrap(), hit);
        assert_eq!(db.image_matches(writing("15 cm")).await.unwrap(), hit);
        let err = db
            .save_image_insights(vec![
                entry(&id, "1", "new", ""),
                entry(&id, "0", "stale", ""),
            ])
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict);
        assert!(!db
            .image_insight(id.clone())
            .await
            .unwrap()
            .unwrap()
            .tags
            .contains(&"new".to_string()));
        db.delete_clip(id.clone()).await.unwrap();
        assert!(db.image_insight(id).await.unwrap().is_none());
        assert!(db.image_matches(object("ruler")).await.unwrap().is_empty());
        db.purge_trash(PurgeTrash::All(EmptyTrash {
            expected_revision: db.history_revision().await.unwrap(),
        }))
        .await
        .unwrap();
        db.shutdown().await.unwrap();
        let db = rusqlite::Connection::open(path).unwrap();
        assert_eq!(
            db.query_row("SELECT count(*) FROM image_insights", [], |r| r
                .get::<_, u32>(0))
                .unwrap(),
            0
        );
    }

    async fn capture_image(db: &CoreService, pixel: u8) -> String {
        db.capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![pixel, 2, 3, 255],
        })
        .await
        .unwrap()
        .unwrap()
    }

    #[tokio::test]
    async fn recent_ai_searches_dedup_evict_survive_restart_and_clear_safely() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("searches.db");
        let db = CoreService::open(path.clone()).await.unwrap();
        for bad in ["", "   ", "\0", &"x".repeat(MAX_AI_SEARCH_BYTES + 1)] {
            assert_eq!(
                db.remember_ai_search(bad.into()).await.unwrap_err().code,
                ErrorCode::InvalidInput
            );
        }
        let img_hit = capture_image(&db, 1).await;
        let img_miss = capture_image(&db, 2).await;
        let revision = db.history_revision().await.unwrap();

        let mut ids = Vec::new();
        for i in 0..12 {
            ids.push(
                db.remember_ai_search(format!(r#"{{"i":{i}}}"#))
                    .await
                    .unwrap(),
            );
        }
        db.save_scanned_images(
            vec![
                entry(&img_hit, "0", "cat", "meow"),
                (
                    ClipVersion {
                        id: img_miss.clone(),
                        expected_revision: "0".into(),
                    },
                    ImageInsight {
                        description: String::new(),
                        visible_text: String::new(),
                        tags: Vec::new(),
                    },
                ),
            ],
            Some(ids[0]),
        )
        .await
        .unwrap();
        // Touching the oldest keeps its id and check marks, then adding #12 evicts ids[1].
        assert_eq!(
            db.remember_ai_search(r#"{"i":0}"#.into()).await.unwrap(),
            ids[0]
        );
        db.save_scanned_images(vec![entry(&img_hit, "0", "desk", "")], Some(ids[1]))
            .await
            .unwrap();
        let newest = db.remember_ai_search(r#"{"i":12}"#.into()).await.unwrap();
        let recent = db.recent_ai_searches().await.unwrap();
        assert_eq!(recent.len(), 12);
        assert_eq!(recent[0], (newest, r#"{"i":12}"#.into()));
        assert_eq!(recent[1], (ids[0], r#"{"i":0}"#.into()));
        assert!(!recent.iter().any(|(id, _)| *id == ids[1]));
        // Updating image_insights via ids[1] must not have wiped ids[0]'s check marks.
        assert_eq!(
            db.checked_images(ids[0]).await.unwrap(),
            HashSet::from([img_hit.clone(), img_miss.clone()])
        );
        assert!(db.checked_images(ids[1]).await.unwrap().is_empty());
        // Scanning against an evicted search saves insights without resurrecting the search.
        db.save_scanned_images(vec![entry(&img_miss, "0", "plain", "")], Some(ids[1]))
            .await
            .unwrap();
        assert_eq!(
            db.image_matches(object("plain")).await.unwrap(),
            HashSet::from([img_miss.clone()])
        );
        assert!(db.checked_images(ids[1]).await.unwrap().is_empty());
        assert_eq!(db.recent_ai_searches().await.unwrap(), recent);
        assert_eq!(db.history_revision().await.unwrap(), revision);

        // Survives restart.
        db.shutdown().await.unwrap();
        let db = CoreService::open(path.clone()).await.unwrap();
        assert_eq!(db.recent_ai_searches().await.unwrap(), recent);
        assert_eq!(
            db.checked_images(ids[0]).await.unwrap(),
            HashSet::from([img_hit.clone(), img_miss.clone()])
        );

        // Clearing searches drops checks, keeps standalone insights, and does not reuse ids.
        db.clear_ai_searches().await.unwrap();
        assert!(db.recent_ai_searches().await.unwrap().is_empty());
        assert!(db.checked_images(ids[0]).await.unwrap().is_empty());
        assert!(db.image_insight(img_hit.clone()).await.unwrap().is_some());
        let recreated = db.remember_ai_search(r#"{"i":0}"#.into()).await.unwrap();
        assert!(recreated > newest);
        db.save_scanned_images(vec![entry(&img_hit, "0", "after", "")], Some(ids[0]))
            .await
            .unwrap();
        assert_eq!(db.recent_ai_searches().await.unwrap().len(), 1);
        assert_eq!(
            db.image_matches(object("after")).await.unwrap(),
            HashSet::from([img_hit])
        );
    }

    #[tokio::test]
    async fn ai_image_checks_invalidate_with_insights_and_migrate_from_v29() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("invalidate.db");
        let db = CoreService::open(path.clone()).await.unwrap();
        let cleared_img = capture_image(&db, 10).await;
        let deleted_img = capture_image(&db, 20).await;
        let mutated_img = capture_image(&db, 30).await;
        db.save_image_insights(vec![entry(&cleared_img, "0", "keep", "")])
            .await
            .unwrap();
        db.shutdown().await.unwrap();

        // Simulate opening a v29 database and verify transactional migration to v30.
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "DROP TABLE ai_image_checks; DROP TABLE ai_searches; PRAGMA user_version = 29;",
            )
            .unwrap();
        }
        let db = CoreService::open(path.clone()).await.unwrap();
        assert!(db
            .image_insight(cleared_img.clone())
            .await
            .unwrap()
            .is_some());

        let search_id = db
            .remember_ai_search(r#"{"object":"cat"}"#.into())
            .await
            .unwrap();
        db.save_scanned_images(
            vec![
                entry(&cleared_img, "0", "cat", ""),
                entry(&deleted_img, "0", "cat", ""),
                entry(&mutated_img, "0", "cat", ""),
            ],
            Some(search_id),
        )
        .await
        .unwrap();
        assert_eq!(db.checked_images(search_id).await.unwrap().len(), 3);

        // Clearing an image insight cascades to its check mark.
        db.clear_image_insight(cleared_img.clone()).await.unwrap();
        assert!(!db
            .checked_images(search_id)
            .await
            .unwrap()
            .contains(&cleared_img));

        // Soft-deleting hides immediately; purging removes cascaded rows.
        db.delete_clip(deleted_img.clone()).await.unwrap();
        assert!(!db
            .checked_images(search_id)
            .await
            .unwrap()
            .contains(&deleted_img));
        db.purge_trash(PurgeTrash::All(EmptyTrash {
            expected_revision: db.history_revision().await.unwrap(),
        }))
        .await
        .unwrap();

        // Changing clip fingerprint invalidates insight and cascades to check mark.
        db.shutdown().await.unwrap();
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.pragma_update(None, "foreign_keys", true).unwrap();
            conn.execute(
                "UPDATE clips SET fingerprint=?1 WHERE id=?2",
                params![vec![9u8; 32], mutated_img],
            )
            .unwrap();
            let checks: u32 = conn
                .query_row("SELECT count(*) FROM ai_image_checks", [], |r| r.get(0))
                .unwrap();
            assert_eq!(checks, 0);
            let version: u32 = conn
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(version, crate::SCHEMA_VERSION);
        }
        let db = CoreService::open(path).await.unwrap();
        assert!(db.checked_images(search_id).await.unwrap().is_empty());
        assert_eq!(
            db.recent_ai_searches().await.unwrap(),
            vec![(search_id, r#"{"object":"cat"}"#.into())]
        );
    }
}
