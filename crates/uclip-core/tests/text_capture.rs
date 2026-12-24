use rusqlite::Connection;
use uclip_core::{
    archive::{import_history, ArchiveClip, ArchiveItem},
    ClipPayload, ClipVersion, EditClip, EditableContent, ErrorCode, ShortTextFilter, Storage,
    UpdateCapturePolicy,
};

fn capture(s: &mut Storage, text: &str) -> Option<String> {
    s.capture(ClipPayload::Text(text.into())).unwrap()
}

fn set_filter(s: &mut Storage, filter: ShortTextFilter) {
    let policy = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        enabled: true,
        short_text_filter: Some(filter),
        exclude_pattern: "^blocked".into(),
        max_items: policy.max_items,
        expected_revision: policy.revision,
    })
    .unwrap();
}

#[test]
fn recapture_refreshes_the_verbatim_payload_and_keeps_significant_whitespace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captures");
    let mut s = Storage::open(&path).unwrap();
    let id = capture(&mut s, " \tHello world\n").unwrap();
    capture(&mut s, "between");
    let latest = ClipPayload::Text("\u{3000}Hello world\r\n".into());
    assert_eq!(
        s.capture_with_source(latest.clone(), Some("Editor".into()))
            .unwrap(),
        Some(id.clone())
    );
    assert_eq!(s.read_clip(&id).unwrap(), latest);
    let db = Connection::open(&path).unwrap();
    let row = db
        .query_row(
            "SELECT id,source_app,fingerprint,revision FROM clips ORDER BY sequence DESC LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row, (id.clone(), "Editor".into(), latest.fingerprint(), 1));
    assert_ne!(capture(&mut s, "Hello  world").unwrap(), id);
    assert_ne!(capture(&mut s, "hello world").unwrap(), id);
    let code = capture(&mut s, "\r\n  if ok:\r\n    run()\r\n").unwrap();
    for text in [
        "  if ok:\n    run()",
        "  if ok:\r    run()\t",
        "\n \n  if ok:\n    run()\n",
    ] {
        assert_eq!(capture(&mut s, text).unwrap(), code);
    }
    for text in [
        "if ok:\n    run()",
        "  if ok:\n  run()",
        "  if ok:\n\n    run()",
        "  if ok:  \n    run()",
    ] {
        assert_ne!(capture(&mut s, text).unwrap(), code);
    }
    let usage_matches: bool = db.query_row(
        "SELECT payload_bytes=(SELECT sum(length(CAST(text AS BLOB))) FROM clips) FROM history_usage",
        [],
        |row| row.get(0),
    ).unwrap();
    assert!(usage_matches);
}

#[test]
fn short_filter_counts_graphemes_and_only_excludes_future_captures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("filter");
    let mut s = Storage::open(&path).unwrap();
    let defaults = s.capture_policy().unwrap().short_text_filter;
    assert_eq!(
        defaults,
        ShortTextFilter {
            enabled: false,
            min_chars: 3,
            min_word_chars: 5
        }
    );
    let existing = capture(&mut s, " 好的 ").unwrap();
    let filter = ShortTextFilter {
        enabled: true,
        ..defaults
    };
    set_filter(&mut s, filter);
    let before = s.history_revision().unwrap();
    for text in [
        " ",
        "\t\r\n",
        " 好的 ",
        "a",
        "12",
        "  12\t\n",
        "abc",
        " Test ",
        "\u{3000}好🧑‍💻 ",
        "e\u{301}好",
        "blocked text",
    ] {
        assert_eq!(capture(&mut s, text), None, "{text:?}");
    }
    assert_eq!(s.history_revision().unwrap(), before);
    assert_eq!(
        s.read_clip(&existing).unwrap(),
        ClipPayload::Text(" 好的 ".into())
    );
    for text in [
        "三个字",
        "  world ",
        "a b",
        "123",
        "a_1",
        " 好🧑‍💻呀 ",
        "a.1",
        "A123",
    ] {
        let id = capture(&mut s, text).unwrap();
        assert_eq!(s.read_clip(&id).unwrap(), ClipPayload::Text(text.into()));
    }
    assert!(s
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![0; 4]
        })
        .unwrap()
        .is_some());
    assert!(s
        .capture(ClipPayload::Files(vec![path.to_str().unwrap().into()]))
        .unwrap()
        .is_some());
    let manual = s.create_text("ok".into()).unwrap();
    assert_eq!(
        s.create_text("blocked example".into()).unwrap_err().code,
        ErrorCode::Excluded
    );
    s.edit_clip(EditClip {
        clip: ClipVersion {
            id: manual,
            expected_revision: "0".into(),
        },
        content: EditableContent::Text("1".into()),
    })
    .unwrap();
    set_filter(
        &mut s,
        ShortTextFilter {
            min_chars: 0,
            ..filter
        },
    );
    assert!(capture(&mut s, "好").is_some());
    assert!(capture(&mut s, "good").is_none());
    set_filter(
        &mut s,
        ShortTextFilter {
            min_word_chars: 0,
            ..filter
        },
    );
    assert!(capture(&mut s, "abc").is_some());
    assert!(capture(&mut s, "ab").is_none());
}

#[test]
fn saved_thresholds_survive_toggles_restart_and_rejected_updates() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings");
    let mut s = Storage::open(&path).unwrap();
    let filter = ShortTextFilter {
        enabled: true,
        min_chars: 4,
        min_word_chars: 6,
    };
    set_filter(&mut s, filter);
    for enabled in [false, true] {
        let p = s.capture_policy().unwrap();
        let legacy = serde_json::from_value(serde_json::json!({
            "enabled": enabled, "maxItems":p.max_items,"excludePattern":p.exclude_pattern,"expectedRevision":p.revision,
        })).unwrap();
        assert_eq!(
            s.update_capture_policy(legacy).unwrap().short_text_filter,
            filter
        );
    }
    drop(s);
    let mut s = Storage::open(&path).unwrap();
    let p = s.capture_policy().unwrap();
    assert_eq!(p.short_text_filter, filter);
    assert!(capture(&mut s, "abcde").is_none());
    assert!(capture(&mut s, "1234").is_some());
    for invalid in [
        ShortTextFilter {
            min_chars: 1001,
            ..filter
        },
        ShortTextFilter {
            min_word_chars: 1001,
            ..filter
        },
    ] {
        let result = s.update_capture_policy(UpdateCapturePolicy {
            enabled: false,
            short_text_filter: Some(invalid),
            exclude_pattern: String::new(),
            max_items: 1,
            expected_revision: p.revision.clone(),
        });
        assert_eq!(result.unwrap_err().code, ErrorCode::InvalidInput);
    }
    assert_eq!(s.capture_policy().unwrap().revision, p.revision);
    set_filter(
        &mut s,
        ShortTextFilter {
            enabled: false,
            ..filter
        },
    );
    assert!(capture(&mut s, "abcde").is_some());
}

#[test]
fn v31_backfill_does_not_rewrite_history_or_publish_changes_and_edits_replace_the_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upgrade");
    let mut s = Storage::open(&path).unwrap();
    s.enroll_replica().unwrap();
    let id = capture(&mut s, " before ").unwrap();
    let revision = s.history_revision().unwrap();
    for stamp in s.replica_inventory().unwrap() {
        s.replica_entry(&stamp).unwrap().unwrap();
    }
    drop(s);
    let db = Connection::open(&path).unwrap();
    db.execute_batch(
        "DROP TABLE capture_text_keys;
        ALTER TABLE capture_policy DROP COLUMN filter_short_text;
        ALTER TABLE capture_policy DROP COLUMN min_chars;
        ALTER TABLE capture_policy DROP COLUMN min_word_chars;
        DELETE FROM clip_changes;
        PRAGMA user_version=31;",
    )
    .unwrap();
    let mut s = Storage::open(&path).unwrap();
    assert_eq!(s.history_revision().unwrap(), revision);
    assert_eq!(
        db.query_row(
            "SELECT (SELECT count(*) FROM replica_entities)+(SELECT count(*) FROM clip_changes)",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert!(!s.capture_policy().unwrap().short_text_filter.enabled);
    assert_eq!(capture(&mut s, "before\r\n").unwrap(), id);
    s.edit_clip(EditClip {
        clip: ClipVersion {
            id: id.clone(),
            expected_revision: "1".into(),
        },
        content: EditableContent::Text("  after  ".into()),
    })
    .unwrap();
    assert_ne!(capture(&mut s, "before").unwrap(), id);
    assert_eq!(capture(&mut s, "after").unwrap(), id);
}

#[test]
fn existing_imported_variants_prefer_the_exact_id_and_protect_manual_items() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("import");
    let mut s = Storage::open(&path).unwrap();
    let first = uuid::Uuid::new_v4();
    let second = uuid::Uuid::new_v4();
    let manual = uuid::Uuid::new_v4();
    let entries = [
        (first, "one", 1),
        (second, " one ", 2),
        (manual, "one\n", 3),
    ]
    .map(|(id, text, captured_at)| {
        Ok(ArchiveItem::Clip(
            Box::new(ArchiveClip {
                id,
                captured_at,
                collection: None,
                last_used_at: None,
                source_app: None,
                source_host: None,
                manual: id == manual,
                pinned: false,
                deleted: false,
                note: None,
                labels: None,
                html: None,
                rtf: None,
                ocr: None,
            }),
            ClipPayload::Text(text.into()),
        ))
    });
    import_history(&path, true, entries).unwrap();
    assert_eq!(capture(&mut s, "one").unwrap(), first.to_string());
    assert_eq!(capture(&mut s, "one\n").unwrap(), first.to_string());
    assert_eq!(
        s.read_clip(&second.to_string()).unwrap(),
        ClipPayload::Text(" one ".into())
    );
    assert_eq!(
        s.read_clip(&manual.to_string()).unwrap(),
        ClipPayload::Text("one\n".into())
    );
}
