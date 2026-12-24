mod common;

use rusqlite::Connection;
use uclip_core::*;
fn query(text: &str) -> HistoryQuery {
    HistoryQuery {
        query: text.into(),
        regex: false,
        kind: None,
        pinned_only: false,
        collection_id: None,
        offset: 0,
        expected_revision: None,
    }
}

#[test]
fn history_preview_preserves_nuls_and_limits_unicode_characters() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("history.sqlite3")).unwrap();
    let preview = format!("before\0after!{}", "🦀".repeat(287));
    let body = format!("{preview}{}tail", "🦀".repeat(20));
    storage.create_text(body).unwrap();

    let list = storage.history(query("")).unwrap();
    let search = storage.history(query("tail")).unwrap();
    assert_eq!(list.items[0].preview, preview);
    assert_eq!(search.items[0].preview, preview);
    assert_eq!(
        search.items[0].match_preview.as_deref(),
        Some(format!("…{}tail", "🦀".repeat(12)).as_str())
    );
    assert_eq!(search.items[0].match_ranges, vec![(25, 29)]);
}

#[test]
fn search_keeps_original_positions_when_pinned_rows_sort_first_and_results_are_paged() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("rank.sqlite3")).unwrap();
    let older = storage.create_text("needle one".into()).unwrap();
    let gap = storage.create_text("other".into()).unwrap();
    let newer = storage.create_text("needle two".into()).unwrap();
    storage
        .change_clip_pin(ChangeClipPin {
            id: gap,
            expected_revision: "0".into(),
            pinned: true,
        })
        .unwrap();
    let page = storage.history(query("needle")).unwrap();
    assert_eq!(page.items[0].id, newer);
    assert_eq!(page.items[0].original_position, Some(2));
    assert_eq!(page.items[1].id, older);
    assert_eq!(page.items[1].original_position, Some(3));
    let next = storage
        .history_window(
            HistoryQuery {
                offset: 1,
                expected_revision: Some(page.revision),
                ..query("needle")
            },
            false,
            Some(1),
        )
        .unwrap();
    assert_eq!(next.items[0].original_position, Some(3));
    assert!(storage.history(query("")).unwrap().items[0]
        .original_position
        .is_none());
}

#[test]
fn search_publishes_ordered_rows_before_the_exact_total_and_can_be_superseded() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("search.sqlite3")).unwrap();
    for index in 0..40 {
        storage.create_text(format!("Match 🦀 {index}")).unwrap();
    }
    let mut first_page = None;
    let full = storage
        .search_history(
            query("MATCH"),
            false,
            None,
            Some(|page| first_page = Some(page)),
            || true,
        )
        .unwrap();
    let first_page = first_page.unwrap();
    assert_eq!(first_page.revision, full.revision);
    assert_eq!(full.total, 40);
    assert!((1..full.total).contains(&first_page.total));
    assert_eq!(first_page.total as usize, first_page.items.len());
    for (first, complete) in first_page.items.iter().zip(&full.items) {
        assert_eq!(first.id, complete.id);
        assert_eq!(first.match_ranges, vec![(0, 5)]);
    }

    let current = std::cell::Cell::new(true);
    let cancelled = storage.search_history(
        query("match"),
        false,
        None,
        Some(|_| current.set(false)),
        || current.get(),
    );
    assert_eq!(cancelled.unwrap_err().code, ErrorCode::Conflict);

    let checks = std::cell::Cell::new(0);
    let range = HistoryQuery {
        offset: 10,
        expected_revision: Some(full.revision),
        ..query("match")
    };
    let cancelled = storage.search_history(range, false, Some(5), None::<fn(HistoryPage)>, || {
        checks.set(checks.get() + 1);
        checks.get() < 3
    });
    assert_eq!(cancelled.unwrap_err().code, ErrorCode::Conflict);
}
fn enabled(storage: &mut Storage, max: u32) {
    let p = storage.capture_policy().unwrap();
    storage
        .update_capture_policy(UpdateCapturePolicy {
            short_text_filter: None,
            enabled: true,
            exclude_pattern: String::new(),
            max_items: max,
            expected_revision: p.revision,
        })
        .unwrap();
}
#[test]
fn migrates_settings_v1_atomically_and_rejects_partial_v2() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("PRAGMA application_id=1129074264; PRAGMA user_version=1; CREATE TABLE settings(singleton INTEGER PRIMARY KEY, theme TEXT, revision INTEGER); INSERT INTO settings VALUES(1,'dark',7);").unwrap();
    drop(conn);
    let s = Storage::open(&path).unwrap();
    assert_eq!(s.settings().unwrap().theme, Theme::Dark);
    assert_eq!(s.settings().unwrap().revision, "7");
    assert!(s.capture_policy().unwrap().enabled);
    drop(s);
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        uclip_core::SCHEMA_VERSION
    );
    drop(conn);
    let bad = dir.path().join("bad.sqlite3");
    let c = Connection::open(&bad).unwrap();
    c.execute_batch("PRAGMA application_id=1129074264; PRAGMA user_version=1; CREATE TABLE settings(singleton INTEGER PRIMARY KEY, theme TEXT, revision INTEGER); INSERT INTO settings VALUES(1,'dark',7); CREATE TABLE capture_policy(x);").unwrap();
    drop(c);
    assert!(Storage::open(&bad).is_err());
    let c = Connection::open(&bad).unwrap();
    assert_eq!(
        c.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        c.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='clips'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn three_types_survive_restart_and_images_are_exact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 500);
    let values = vec![
        ClipPayload::Text("  中文\n\nemoji 🦀  ".into()),
        ClipPayload::Image {
            width: 2,
            height: 1,
            rgba: vec![12, 34, 56, 0, 255, 0, 99, 128],
        },
        ClipPayload::Files(vec![
            dir.path().join("目录 你好#%.txt").to_str().unwrap().into(),
            dir.path().to_str().unwrap().into(),
        ]),
    ];
    let ids = values
        .iter()
        .map(|v| s.capture(v.clone()).unwrap().unwrap())
        .collect::<Vec<_>>();
    drop(s);
    let s = Storage::open(&path).unwrap();
    for (id, value) in ids.iter().zip(values) {
        assert_eq!(s.read_clip(id).unwrap(), value);
    }
    assert_eq!(s.history(query("")).unwrap().total, 3);
}
#[test]
fn dedupe_is_scoped_and_does_not_merge_protected_records() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 500);
    let a = s.capture(ClipPayload::Text("A".into())).unwrap().unwrap();
    let b = s.capture(ClipPayload::Text("B".into())).unwrap().unwrap();
    assert_eq!(
        s.capture(ClipPayload::Text("A".into())).unwrap(),
        Some(a.clone())
    );
    assert_eq!(s.history(query("")).unwrap().items[0].id, a);
    let c = Connection::open(&path).unwrap();
    c.execute("UPDATE clips SET pinned=1 WHERE id=?1", [&a])
        .unwrap();
    let a2 = s.capture(ClipPayload::Text("A".into())).unwrap().unwrap();
    assert_ne!(a, a2);
    c.execute("UPDATE clips SET collection='custom' WHERE id=?1", [&b])
        .unwrap();
    let b2 = s.capture(ClipPayload::Text("B".into())).unwrap().unwrap();
    assert_ne!(b, b2);
    assert_eq!(s.history(query("")).unwrap().total, 4);
}
#[test]
fn capacity_never_deletes_the_just_saved_record_and_rolls_back_when_protected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 1);
    let a = s.capture(ClipPayload::Text("A".into())).unwrap().unwrap();
    let c = Connection::open(&path).unwrap();
    c.execute("UPDATE clips SET pinned=1 WHERE id=?1", [&a])
        .unwrap();
    let revision = s.history_revision().unwrap();
    assert_eq!(
        s.capture(ClipPayload::Text("B".into())).unwrap_err().code,
        ErrorCode::LimitExceeded
    );
    assert_eq!(s.history_revision().unwrap(), revision);
    assert_eq!(s.read_clip(&a).unwrap(), ClipPayload::Text("A".into()));
    assert_eq!(s.history(query("")).unwrap().total, 1);
    c.execute("UPDATE clips SET pinned=0", []).unwrap();
    let b = s.capture(ClipPayload::Text("B".into())).unwrap().unwrap();
    assert_eq!(s.read_clip(&a).unwrap_err().code, ErrorCode::NotFound);
    assert!(s.read_clip(&b).is_ok());
}

#[test]
fn history_can_page_past_thirty_thousand_across_tabs() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("large-history.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let collection = storage
        .create_collection(CreateCollection {
            name: "Separate tab".into(),
        })
        .unwrap();
    storage
        .create_text_in_collection("category entry".into(), Some(collection.id))
        .unwrap();

    let connection = Connection::open(&path).unwrap();
    connection
        .execute(
            "WITH RECURSIVE numbers(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM numbers WHERE n<?1)
         INSERT INTO clips(id,kind,text,data,fingerprint,captured_at,sequence,revision)
         SELECT printf('00000000-0000-4000-8000-%012x', n),'text',
             CASE WHEN n=1 THEN 'oldest match' ELSE 'fixture' END,x'',x'',n,n+2,0 FROM numbers",
            [MAX_HISTORY_ITEMS_PER_TAB],
        )
        .unwrap();
    connection
        .execute(
            "UPDATE history_meta SET revision=?1",
            [MAX_HISTORY_ITEMS_PER_TAB + 2],
        )
        .unwrap();
    let last = storage
        .history(HistoryQuery {
            offset: MAX_HISTORY_ITEMS_PER_TAB,
            ..query("")
        })
        .unwrap();
    assert_eq!(last.total, MAX_HISTORY_ITEMS_PER_TAB + 1);
    assert_eq!(last.items[0].preview, "category entry");
    assert_eq!(storage.history(query("oldest match")).unwrap().total, 1);

    storage
        .capture(ClipPayload::Text("extra record".into()))
        .unwrap()
        .unwrap();
    assert_eq!(storage.history(query("oldest match")).unwrap().total, 0);
    assert_eq!(
        storage.history(query("")).unwrap().total,
        MAX_HISTORY_ITEMS_PER_TAB + 1
    );
}

#[test]
fn capacity_upgrade_replaces_the_old_default_and_preserves_other_preferences() {
    for (old, saved, expected) in [
        (500, false, MAX_HISTORY_ITEMS_PER_TAB),
        (500, true, 500),
        (725, true, 725),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("v18.sqlite3");
        let mut storage = Storage::open(&path).unwrap();
        let clip = storage.create_text("existing item".into()).unwrap();
        drop(storage);
        let connection = Connection::open(&path).unwrap();
        let excluded = if saved { "excluded" } else { "" };
        connection
            .execute(
                "UPDATE capture_policy SET max_items=?1,revision=?2,enabled=?3,exclude_pattern=?4",
                rusqlite::params![old, if saved { 9 } else { 0 }, !saved, excluded],
            )
            .unwrap();
        connection
            .execute_batch(
                "DROP TRIGGER replica_clips_UPDATE; ALTER TABLE clips DROP COLUMN note; ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; ALTER TABLE quick_paste_preferences DROP COLUMN item_count; PRAGMA user_version=18;",
            )
            .unwrap();
        drop(connection);

        let storage = Storage::open(&path).unwrap();
        let policy = storage.capture_policy().unwrap();
        assert_eq!(policy.max_items, expected);
        assert_eq!(policy.exclude_pattern, excluded);
        assert_eq!(policy.enabled, !saved);
        assert_eq!(
            storage.read_clip(&clip).unwrap(),
            ClipPayload::Text("existing item".into())
        );
    }
}

#[test]
fn local_payload_budget_evicts_old_captures_and_preserves_oversized_libraries_on_upgrade() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("payload-budget.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let mut captured = Vec::new();
    for color in 1..=5 {
        captured.push(
            storage
                .capture(ClipPayload::Image {
                    width: 4096,
                    height: 2048,
                    rgba: vec![color; 32 * 1024 * 1024],
                })
                .unwrap()
                .unwrap(),
        );
    }
    assert_eq!(storage.history(query("")).unwrap().total, 4);
    assert_eq!(
        storage.read_clip(&captured[0]).unwrap_err().code,
        ErrorCode::NotFound
    );
    drop(storage);

    let legacy = Connection::open(&path).unwrap();
    legacy.execute_batch(
        "DROP TRIGGER history_usage_insert;
         DROP TRIGGER history_usage_update;
         DROP TRIGGER history_usage_delete;
         DROP TRIGGER clip_blobs_usage_insert;
         DROP TRIGGER clip_blobs_usage_update;
         DROP TRIGGER clip_blobs_usage_delete;
         DROP TRIGGER formats_insert; DROP TRIGGER formats_delete; DROP TRIGGER formats_update;
         DROP TABLE history_usage;
         INSERT INTO clips(id,kind,text,data,fingerprint,captured_at,sequence,revision)
         VALUES('00000000-0000-4000-8000-000000000001','text','legacy overflow',X'',zeroblob(32),0,0,0);
         DROP TRIGGER replica_clips_UPDATE;
         ALTER TABLE clips DROP COLUMN note;
         ALTER TABLE keyboard_bindings DROP COLUMN vi_mode;
         ALTER TABLE quick_paste_preferences DROP COLUMN item_count;
         PRAGMA user_version=20;",
    ).unwrap();
    drop(legacy);
    let mut storage = Storage::open(&path).unwrap();
    assert_eq!(storage.history(query("")).unwrap().total, 5);
    assert_eq!(
        storage.create_text("extra".into()).unwrap_err().code,
        ErrorCode::LimitExceeded
    );
    assert_eq!(storage.history(query("")).unwrap().total, 5);
}
#[test]
fn paused_filtered_invalid_and_oversize_data_never_land() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: false,
        exclude_pattern: String::new(),
        max_items: p.max_items,
        expected_revision: p.revision,
    })
    .unwrap();
    assert!(s
        .capture(ClipPayload::Text("paused".into()))
        .unwrap()
        .is_none());
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: true,
        exclude_pattern: "secret".into(),
        max_items: 500,
        expected_revision: p.revision,
    })
    .unwrap();
    assert!(s
        .capture(ClipPayload::Text("SECRET value".into()))
        .unwrap()
        .is_none());
    assert!(s
        .capture(ClipPayload::Text("a".repeat(MAX_TEXT_BYTES + 1)))
        .is_err());
    assert!(s
        .capture(ClipPayload::Image {
            width: 2,
            height: 2,
            rgba: vec![0; 3]
        })
        .is_err());
    assert!(s
        .capture(ClipPayload::Files(vec!["relative".into()]))
        .is_err());
    let p = s.capture_policy().unwrap();
    assert_eq!(
        s.update_capture_policy(UpdateCapturePolicy {
            short_text_filter: None,
            enabled: true,
            exclude_pattern: "[".into(),
            max_items: 500,
            expected_revision: p.revision.clone()
        })
        .unwrap_err()
        .code,
        ErrorCode::InvalidPattern
    );
    assert_eq!(s.capture_policy().unwrap().revision, p.revision);
    assert_eq!(s.history(query("")).unwrap().total, 0);
}

#[test]
fn capture_starts_enabled_and_preserves_an_explicit_pause_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("capture.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    let p = s.capture_policy().unwrap();
    assert!(p.enabled);
    assert!(s
        .capture(ClipPayload::Text("first copy".into()))
        .unwrap()
        .is_some());
    let paused = s
        .update_capture_policy(UpdateCapturePolicy {
            short_text_filter: None,
            enabled: false,
            exclude_pattern: "private".into(),
            max_items: 25,
            expected_revision: p.revision,
        })
        .unwrap();
    drop(s);
    let mut s = Storage::open(&path).unwrap();
    assert_eq!(
        serde_json::to_value(s.capture_policy().unwrap()).unwrap(),
        serde_json::to_value(paused).unwrap()
    );
    assert!(s
        .capture(ClipPayload::Text("paused copy".into()))
        .unwrap()
        .is_none());
}

#[test]
fn capture_default_upgrade_only_enables_untouched_policies_once() {
    let dir = tempfile::tempdir().unwrap();
    for (enabled, revision) in [(false, 0), (false, 1), (true, 2)] {
        let path = dir
            .path()
            .join(format!("capture-{enabled}-{revision}.sqlite3"));
        drop(Storage::open(&path).unwrap());
        let connection = Connection::open(&path).unwrap();
        common::remove_replica_schema(&connection);
        connection
            .execute_batch(
                "ALTER TABLE clips DROP COLUMN note; ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; ALTER TABLE settings DROP COLUMN show_search_by_default; DROP TABLE quick_paste_preferences; DROP TABLE auxiliary_window_sizes; PRAGMA user_version=10;",
            )
            .unwrap();
        connection
            .execute(
                "UPDATE capture_policy SET enabled=?1,revision=?2",
                rusqlite::params![enabled, revision],
            )
            .unwrap();
        drop(connection);
        let storage = Storage::open(&path).unwrap();
        let policy = storage.capture_policy().unwrap();
        assert_eq!(policy.enabled, enabled || revision == 0);
        assert_eq!(
            policy.revision,
            (if revision == 0 { 1 } else { revision }).to_string()
        );
        drop(storage);
        assert_eq!(
            serde_json::to_value(Storage::open(&path).unwrap().capture_policy().unwrap()).unwrap(),
            serde_json::to_value(policy).unwrap()
        );
    }
}
#[test]
fn searches_all_candidates_before_paging_and_stale_pages_fail() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    enabled(&mut s, 500);
    for i in 0..40 {
        s.capture(ClipPayload::Text(format!("中文内容 {i}\nline")))
            .unwrap();
    }
    let page = s.history(query("")).unwrap();
    assert_eq!(page.total, 40);
    assert_eq!(page.items.len(), 25);
    let mut q = query("^中文内容 0$");
    q.regex = true; // anchors without multiline only match the full content
    assert_eq!(s.history(q.clone()).unwrap().total, 0);
    q.query = "(?m)^中文内容 0$".into();
    assert_eq!(s.history(q).unwrap().total, 1);
    let mut q = query("");
    q.offset = 25;
    q.expected_revision = Some(page.revision);
    assert_eq!(s.history(q.clone()).unwrap().items.len(), 15);
    s.capture(ClipPayload::Text("new".into())).unwrap();
    assert_eq!(s.history(q).unwrap_err().code, ErrorCode::Conflict);
    let mut q = query("(?=foo)");
    q.regex = true;
    assert_eq!(s.history(q).unwrap_err().code, ErrorCode::InvalidPattern);
}
#[test]
fn write_failure_never_advances_revision_or_acknowledges_capture() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("s.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 500);
    let revision = s.history_revision().unwrap();
    let c = Connection::open(&path).unwrap();
    c.execute_batch("CREATE TRIGGER fail_insert BEFORE INSERT ON clips BEGIN SELECT RAISE(ABORT,'failure'); END;").unwrap();
    assert!(s.capture(ClipPayload::Text("not saved".into())).is_err());
    assert_eq!(s.history_revision().unwrap(), revision);
    c.execute_batch("DROP TRIGGER fail_insert").unwrap();
    assert!(s
        .capture(ClipPayload::Text("not saved".into()))
        .unwrap()
        .is_some());
    assert_eq!(s.history(query("")).unwrap().total, 1);
}
#[test]
fn copy_usage_is_separate_and_does_not_change_capture_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    enabled(&mut s, 500);
    let a = s.capture(ClipPayload::Text("A".into())).unwrap().unwrap();
    let b = s.capture(ClipPayload::Text("B".into())).unwrap().unwrap();
    s.mark_used(&a).unwrap();
    let page = s.history(query("")).unwrap();
    assert_eq!(page.items[0].id, b);
    assert!(page.items[1].last_used_at.is_some());
}

#[test]
fn paste_promotes_locally_in_history_and_quick_paste_without_changing_sync_versions() {
    for synchronized in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paste-order.sqlite3");
        let mut storage = Storage::open(&path).unwrap();
        if synchronized {
            storage.enroll_replica().unwrap();
        }
        let a = storage.create_text("matching older".into()).unwrap();
        let b = storage.create_text("matching newer".into()).unwrap();
        let pinned = storage.create_text("matching pinned".into()).unwrap();
        storage
            .change_clip_pin(ChangeClipPin {
                id: pinned.clone(),
                expected_revision: "0".into(),
                pinned: true,
            })
            .unwrap();
        let inventory = storage.replica_inventory().unwrap();
        let captured_at = storage
            .history(query("older"))
            .unwrap()
            .items
            .remove(0)
            .captured_at;

        storage.mark_used(&a).unwrap();
        storage.promote_pasted(std::slice::from_ref(&a)).unwrap();
        assert_eq!(storage.history(query("")).unwrap().items[1].id, a);
        assert_eq!(storage.quick_paste_slots(true, 5).unwrap()[0].id, a);

        storage.promote_pasted(&[b.clone(), a.clone()]).unwrap();
        let revision = storage.history_revision().unwrap();
        let missing = uuid::Uuid::new_v4().to_string();
        assert_eq!(
            storage
                .promote_pasted(&[missing, a.clone()])
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        assert_eq!(storage.history_revision().unwrap(), revision);
        assert!(storage.replica_inventory().unwrap() == inventory);
        drop(storage);

        let storage = Storage::open(&path).unwrap();
        let page = storage.history(query("matching")).unwrap();
        assert_eq!(page.items[0].id, pinned);
        assert_eq!(page.items[1].id, b);
        assert_eq!(page.items[2].id, a);
        assert_eq!(page.items[2].captured_at, captured_at);
        assert_eq!(storage.quick_paste_slots(false, 5).unwrap()[0].id, b);
        assert_eq!(storage.quick_paste_slots(true, 5).unwrap()[1].id, a);
    }
}

#[test]
fn synced_paste_order_leaves_local_only_and_permanently_deleted_clips_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("order.sqlite3")).unwrap();
    let local = storage.create_text("local only".into()).unwrap();
    storage.save_replica_profile("{}".into(), true).unwrap();
    let shared = storage.create_text("shared".into()).unwrap();
    let local_uuid = local.parse().unwrap();
    let shared_uuid = shared.parse().unwrap();
    storage
        .promote_pasted(&[shared.clone(), local.clone()])
        .unwrap();
    let mut order = storage.replica_paste_order().unwrap();
    assert_eq!(order.len(), 1);
    assert_eq!(order.insert(local_uuid, order[&shared_uuid] + 102), None);
    *order.get_mut(&shared_uuid).unwrap() += 100;
    let versions = storage.replica_inventory().unwrap();
    assert!(storage.apply_replica_paste_order(order.clone()).unwrap());
    assert_eq!(storage.history(query("")).unwrap().items[0].id, shared);
    assert_eq!(
        storage.replica_paste_order().unwrap(),
        [(shared_uuid, order[&shared_uuid])].into()
    );
    assert!(storage.replica_inventory().unwrap() == versions);
    let revision = storage.history_revision().unwrap();
    assert!(!storage.apply_replica_paste_order(order.clone()).unwrap());
    assert_eq!(storage.history_revision().unwrap(), revision);

    storage
        .change_clip_deletion(ChangeClipDeletion {
            id: shared.clone(),
            expected_revision: "0".into(),
            deleted: true,
        })
        .unwrap();
    *order.get_mut(&shared_uuid).unwrap() += 1;
    assert!(storage.apply_replica_paste_order(order.clone()).unwrap());
    assert_eq!(storage.history(query("")).unwrap().items[0].id, local);
    storage
        .purge_trash(PurgeTrash::All(EmptyTrash {
            expected_revision: storage.history_revision().unwrap(),
        }))
        .unwrap();
    assert!(!storage.apply_replica_paste_order(order).unwrap());
    assert!(storage.replica_paste_order().unwrap().is_empty());
    assert_eq!(
        storage.read_clip(&shared).unwrap_err().code,
        ErrorCode::NotFound
    );
}

#[test]
fn future_capture_and_paste_times_do_not_advance_the_paste_clock() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("local.sqlite3");
    let mut a = Storage::open(&dir.path().join("remote.sqlite3")).unwrap();
    let mut b = Storage::open(&db).unwrap();
    a.enroll_replica().unwrap();
    b.enroll_replica().unwrap();
    let future = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 86_400_000;
    let skewed = a
        .create_text("record from a device one day ahead".into())
        .unwrap();
    let stamp = a.replica_inventory().unwrap().remove(0);
    let mut entry = a.replica_entry(&stamp).unwrap().unwrap();
    let Some(ReplicaBody::Clip { captured_at, .. }) = &mut entry.body else {
        panic!("expected a clip")
    };
    *captured_at = future;
    b.apply_replica_entry(entry).unwrap();
    let normal = b.create_text("ordinary clip".into()).unwrap();
    let normal_uuid = normal.parse().unwrap();
    b.promote_pasted(std::slice::from_ref(&normal)).unwrap();
    let order = b.replica_paste_order().unwrap();
    assert!(order[&normal_uuid] < future);
    assert!(!b
        .apply_replica_paste_order([(normal_uuid, future)].into())
        .unwrap());
    assert_eq!(b.replica_paste_order().unwrap(), order);

    let skewed_clip = b
        .history(query(""))
        .unwrap()
        .items
        .into_iter()
        .find(|item| item.id == skewed)
        .unwrap();
    b.change_clip_deletion(ChangeClipDeletion {
        id: skewed,
        expected_revision: skewed_clip.revision,
        deleted: true,
    })
    .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(2));
    let new = b.create_text("saved after paste".into()).unwrap();
    assert_eq!(b.history(query("")).unwrap().items[0].id, new);

    // The v26 paste-order schema can contain a rank copied from a future capture time.
    drop(b);
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE clips SET pasted_at=?1 WHERE id=?2",
        rusqlite::params![future, normal],
    )
    .unwrap();
    conn.execute_batch(
        "ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; PRAGMA user_version=26;",
    )
    .unwrap();
    drop(conn);
    let b = Storage::open(&db).unwrap();
    assert!(!b.keyboard_bindings().unwrap().vi_mode);
    assert!(b.replica_paste_order().unwrap().is_empty());
    assert_eq!(b.history(query("")).unwrap().items[0].id, new);
}

#[test]
fn paused_policy_update_is_revision_guarded_and_transactional() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    enabled(&mut s, 500);
    assert_eq!(
        s.update_capture_policy(UpdateCapturePolicy {
            short_text_filter: None,
            enabled: false,
            exclude_pattern: String::new(),
            max_items: 500,
            expected_revision: "0".into()
        })
        .unwrap_err()
        .code,
        ErrorCode::Conflict
    );
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: false,
        exclude_pattern: String::new(),
        max_items: 500,
        expected_revision: p.revision,
    })
    .unwrap();
    assert!(s
        .capture(ClipPayload::Text("after pause".into()))
        .unwrap()
        .is_none());
}

#[test]
fn exact_text_limit_preserves_every_byte_and_whitespace() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    enabled(&mut s, 500);
    let mut text = "中文\n\n  ".to_string();
    text.push_str(&"x".repeat(MAX_TEXT_BYTES - text.len() - 2));
    text.push_str("  ");
    assert_eq!(text.len(), MAX_TEXT_BYTES);
    let payload = ClipPayload::Text(text);
    let id = s.capture(payload.clone()).unwrap().unwrap();
    assert_eq!(s.read_clip(&id).unwrap(), payload);
    let spaces = ClipPayload::Text(" \n\t ".into());
    let id = s.capture(spaces.clone()).unwrap().unwrap();
    assert_eq!(s.read_clip(&id).unwrap(), spaces);
}

#[test]
fn file_filters_and_search_use_real_paths_not_json_escapes_and_images_are_not_empty_text() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("s.sqlite3")).unwrap();
    let private = dir
        .path()
        .join("private\\note 你好#.txt")
        .to_str()
        .unwrap()
        .to_string();
    let public = dir.path().join("public.txt").to_str().unwrap().to_string();
    let anchored = format!("^{}$", regex::escape(&private));
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: true,
        exclude_pattern: anchored.clone(),
        max_items: 500,
        expected_revision: p.revision,
    })
    .unwrap();
    assert!(s
        .capture(ClipPayload::Files(vec![public, private.clone()]))
        .unwrap()
        .is_none());
    assert_eq!(s.history(query("")).unwrap().total, 0);
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: true,
        exclude_pattern: "^$".into(),
        max_items: 500,
        expected_revision: p.revision,
    })
    .unwrap();
    assert!(s
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 128]
        })
        .unwrap()
        .is_some());
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: true,
        exclude_pattern: String::new(),
        max_items: 500,
        expected_revision: p.revision,
    })
    .unwrap();
    s.capture(ClipPayload::Files(vec![private.clone()]))
        .unwrap();
    assert_eq!(s.history(query(&private)).unwrap().total, 1);
    let mut q = query(&anchored);
    q.regex = true;
    let page = s.history(q).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(
        page.items[0].match_preview.as_deref(),
        Some(private.as_str())
    );
    assert_eq!(
        page.items[0].match_ranges,
        vec![(0, private.encode_utf16().count() as u32)]
    );
}

fn deletion(
    s: &mut Storage,
    id: &str,
    revision: &str,
    deleted: bool,
) -> Result<ClipDeletionSnapshot, AppError> {
    s.change_clip_deletion(ChangeClipDeletion {
        id: id.into(),
        expected_revision: revision.into(),
        deleted,
    })
}

#[test]
fn deletion_and_undo_are_durable_for_all_three_payload_types() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delete.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 500);
    let values = vec![
        ClipPayload::Text("删除后不复活\n🦀".into()),
        ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![7, 8, 9, 128],
        },
        ClipPayload::Files(vec![dir.path().join("file.txt").to_str().unwrap().into()]),
    ];
    let mut deleted = vec![];
    for value in &values {
        let id = s.capture(value.clone()).unwrap().unwrap();
        let item = s
            .history(query(""))
            .unwrap()
            .items
            .into_iter()
            .find(|v| v.id == id)
            .unwrap();
        let result = deletion(&mut s, &id, &item.revision, true).unwrap();
        assert!(result.deleted);
        assert_eq!(s.read_clip(&id).unwrap_err().code, ErrorCode::NotFound);
        deleted.push(result);
    }
    drop(s);
    let mut s = Storage::open(&path).unwrap();
    assert_eq!(s.history(query("")).unwrap().total, 0);
    for (row, value) in deleted.iter().zip(values) {
        let restored = deletion(&mut s, &row.id, &row.revision, false).unwrap();
        assert!(!restored.deleted);
        assert_eq!(s.read_clip(&row.id).unwrap(), value);
    }
    drop(s);
    let s = Storage::open(&path).unwrap();
    assert_eq!(s.history(query("")).unwrap().total, 3);
}

#[test]
fn batch_deletion_commits_only_the_prefix_before_a_conflict_and_can_undo_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("batch-delete.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let images: Vec<_> = (0..4)
        .map(|value| ClipPayload::Image {
            width: 512,
            height: 256,
            rgba: vec![value; 512 * 256 * 4],
        })
        .collect();
    let ids: Vec<_> = images
        .iter()
        .map(|image| storage.capture(image.clone()).unwrap().unwrap())
        .collect();
    for id in &ids {
        storage.mark_used(id).unwrap();
    }
    let requests = ids
        .iter()
        .enumerate()
        .map(|(index, id)| ChangeClipDeletion {
            id: id.clone(),
            expected_revision: if index == 2 { "0" } else { "1" }.into(),
            deleted: true,
        })
        .collect();
    let revision: u64 = storage.history_revision().unwrap().parse().unwrap();
    let deleted = storage.change_clip_deletions(requests).unwrap();
    assert_eq!(deleted.failure.unwrap().code, ErrorCode::Conflict);
    assert_eq!(deleted.completed.len(), 2);
    assert_eq!(
        storage.history_revision().unwrap(),
        (revision + 2).to_string()
    );
    for (item, id) in deleted.completed.iter().zip(&ids) {
        assert_eq!(&item.id, id);
        assert_eq!(item.revision, "2");
        assert!(item.deleted);
    }

    drop(storage);
    let mut storage = Storage::open(&path).unwrap();
    assert_eq!(storage.history(query("")).unwrap().total, 2);
    for id in &ids[2..] {
        assert!(storage.read_clip(id).is_ok());
    }
    let restored = storage
        .change_clip_deletions(
            deleted
                .completed
                .into_iter()
                .map(|clip| ChangeClipDeletion {
                    id: clip.id,
                    expected_revision: clip.revision,
                    deleted: false,
                })
                .collect(),
        )
        .unwrap();
    assert!(restored.failure.is_none());
    assert_eq!(restored.completed.len(), 2);
    for (id, image) in ids.iter().zip(images) {
        assert_eq!(storage.read_clip(id).unwrap(), image);
    }
}

#[test]
fn batch_restore_keeps_a_record_in_trash_if_its_update_exceeds_capacity() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("batch-restore.sqlite3")).unwrap();
    enabled(&mut storage, 1);
    let mut requests = Vec::new();
    for text in ["first", "second"] {
        let id = storage.create_text(text.into()).unwrap();
        let deleted = deletion(&mut storage, &id, "0", true).unwrap();
        requests.push(ChangeClipDeletion {
            id,
            expected_revision: deleted.revision,
            deleted: false,
        });
    }
    let revision: u64 = storage.history_revision().unwrap().parse().unwrap();
    let last = requests[1].id.clone();
    let restored = storage.change_clip_deletions(requests).unwrap();
    assert_eq!(restored.completed.len(), 1);
    assert_eq!(restored.failure.unwrap().code, ErrorCode::LimitExceeded);
    assert_eq!(
        storage.history_revision().unwrap(),
        (revision + 1).to_string()
    );
    let trash = storage.history_window(query(""), true, None).unwrap();
    assert_eq!(trash.total, 1);
    assert_eq!(trash.items[0].id, last);
    assert_eq!(trash.items[0].revision, "1");
}

#[test]
fn deletion_conflicts_and_failed_transactions_keep_the_record_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delete.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    enabled(&mut s, 500);
    let id = s
        .capture(ClipPayload::Text("record".into()))
        .unwrap()
        .unwrap();
    s.mark_used(&id).unwrap();
    let revision = s.history_revision().unwrap();
    assert_eq!(
        deletion(&mut s, &id, "0", true).unwrap_err().code,
        ErrorCode::Conflict
    );
    assert_eq!(s.history_revision().unwrap(), revision);
    assert_eq!(
        deletion(&mut s, &id, "01", true).unwrap_err().code,
        ErrorCode::InvalidInput
    );
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("CREATE TRIGGER fail_delete BEFORE UPDATE OF deleted ON clips BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        deletion(&mut s, &id, "1", true).unwrap_err().code,
        ErrorCode::Storage
    );
    assert_eq!(s.history_revision().unwrap(), revision);
    assert!(s.read_clip(&id).is_ok());
    conn.execute_batch("DROP TRIGGER fail_delete").unwrap();
    assert!(deletion(&mut s, &id, "1", true).is_ok());
}
#[test]
fn recapture_does_not_resurrect_deleted_identity_and_full_undo_does_not_evict() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("delete.sqlite3")).unwrap();
    enabled(&mut s, 1);
    let a = s
        .capture(ClipPayload::Text("same content".into()))
        .unwrap()
        .unwrap();
    let removed = deletion(&mut s, &a, "0", true).unwrap();
    let b = s
        .capture(ClipPayload::Text("same content".into()))
        .unwrap()
        .unwrap();
    assert_ne!(a, b);
    let revision = s.history_revision().unwrap();
    assert_eq!(
        deletion(&mut s, &a, &removed.revision, false)
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );
    assert_eq!(s.history_revision().unwrap(), revision);
    assert!(s.read_clip(&b).is_ok());
    assert_eq!(s.read_clip(&a).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn changes_include_capture_usage_delete_restore_and_capacity_purge_atomically() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("changes.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    enabled(&mut storage, 1);
    let conn = Connection::open(&path).unwrap();
    let change = |id: &str| -> (i64, String, i64) {
        conn.query_row(
            "SELECT revision,operation,ordinal FROM clip_changes WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap()
    };
    let a = storage
        .capture(ClipPayload::Text("A".into()))
        .unwrap()
        .unwrap();
    assert_eq!(
        change(&a),
        (
            0,
            "upsert".into(),
            storage.history_revision().unwrap().parse().unwrap()
        )
    );
    storage.mark_used(&a).unwrap();
    assert_eq!(change(&a).0, 1);
    let removed = deletion(&mut storage, &a, "1", true).unwrap();
    assert_eq!(change(&a).1, "delete");
    deletion(&mut storage, &a, &removed.revision, false).unwrap();
    assert_eq!(change(&a).1, "upsert");
    let b = storage
        .capture(ClipPayload::Text("B".into()))
        .unwrap()
        .unwrap();
    assert_eq!(change(&a).1, "purge");
    assert_eq!(change(&a).2, change(&b).2);
    assert_eq!(
        change(&a).2,
        storage.history_revision().unwrap().parse::<i64>().unwrap()
    );
    assert_eq!(storage.read_clip(&a).unwrap_err().code, ErrorCode::NotFound);
    let before = storage.history_revision().unwrap();
    conn.execute_batch("CREATE TRIGGER outbox_failure BEFORE UPDATE ON clip_changes BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert!(storage.mark_used(&b).is_err());
    assert_eq!(storage.history_revision().unwrap(), before);
    assert_eq!(change(&b).0, 0);
    assert_eq!(
        storage.history(query("")).unwrap().items[0].last_used_at,
        None
    );
}

#[test]
fn v2_migration_seeds_current_identities_and_rolls_back_on_failure() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v2.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    enabled(&mut storage, 500);
    let id = storage
        .capture(ClipPayload::Text("迁移保留".into()))
        .unwrap()
        .unwrap();
    drop(storage);
    let conn = Connection::open(&path).unwrap();
    common::remove_replica_schema(&conn);
    conn.execute_batch("DROP TRIGGER clips_change_insert; DROP TRIGGER clips_change_update; DROP TRIGGER clips_change_delete; DROP TABLE clip_changes; DROP TABLE desktop_preferences; DROP TABLE window_placement; DROP TABLE keyboard_bindings; DROP TABLE collections; DROP TABLE collection_changes; DROP INDEX clips_collection_order; ALTER TABLE clips DROP COLUMN source_app; ALTER TABLE clips DROP COLUMN note; ALTER TABLE settings DROP COLUMN show_search_by_default; DROP TABLE quick_paste_preferences; DROP TABLE auxiliary_window_sizes; ALTER TABLE settings DROP COLUMN language; PRAGMA user_version=2; CREATE TABLE desktop_preferences(fixture TEXT);").unwrap();
    drop(conn);
    assert!(Storage::open(&path).is_err());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    assert_eq!(
        conn.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='clip_changes'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    conn.execute_batch("DROP TABLE desktop_preferences;")
        .unwrap();
    drop(conn);
    let storage = Storage::open(&path).unwrap();
    assert_eq!(
        storage.read_clip(&id).unwrap(),
        ClipPayload::Text("迁移保留".into())
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT operation FROM clip_changes WHERE id=?1",
            [id],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "upsert"
    );
}

#[test]
fn search_highlights_utf16_ranges_in_context_even_beyond_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Storage::open(&dir.path().join("highlight.sqlite3")).unwrap();
    enabled(&mut s, 500);
    s.capture(ClipPayload::Text("🦀 中文\nSECOND line".into()))
        .unwrap();
    let page = s.history(query("中文")).unwrap();
    assert_eq!(
        page.items[0].match_preview.as_deref(),
        Some("🦀 中文\nSECOND line")
    );
    assert_eq!(page.items[0].match_ranges, vec![(3, 5)]);
    s.capture(ClipPayload::Text(format!(
        "{}🦀 before\nMATCH-42 after {}",
        "prefix ".repeat(80),
        "suffix ".repeat(80)
    )))
    .unwrap();
    let page = s
        .history(HistoryQuery {
            regex: true,
            ..query(r"(?m)^match-\d+")
        })
        .unwrap();
    assert_eq!(page.total, 1);
    let item = &page.items[0];
    let excerpt = item.match_preview.as_deref().unwrap();
    assert!(excerpt.starts_with("…"));
    assert!(excerpt.ends_with("…"));
    assert!(excerpt.contains("🦀 before\nMATCH-42 after suffix"));
    assert_eq!(item.match_ranges, vec![(14, 22)]);

    let page = s
        .history(HistoryQuery {
            regex: true,
            ..query("^$")
        })
        .unwrap();
    assert!(page.items.is_empty());
    let page = s
        .history(HistoryQuery {
            regex: true,
            ..query("^|$")
        })
        .unwrap();
    assert_eq!(page.total, 2);
    assert!(page.items.iter().all(|item| item.match_preview.is_none()));

    let id = s
        .create_text(format!("{}nearby Needle42 context", "filler\n".repeat(40)))
        .unwrap();
    let page = s
        .history(HistoryQuery {
            regex: true,
            ..query("(?m)^|Needle42")
        })
        .unwrap();
    let item = page.items.iter().find(|item| item.id == id).unwrap();
    let text: Vec<_> = item
        .match_preview
        .as_ref()
        .unwrap()
        .encode_utf16()
        .collect();
    let [(start, end)] = item.match_ranges.as_slice() else {
        panic!("expected the visible match")
    };
    assert_eq!(
        String::from_utf16(&text[*start as usize..*end as usize]).unwrap(),
        "Needle42"
    );
}

#[test]
fn missing_change_tracking_fails_startup_instead_of_silently_accepting_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing-trigger.sqlite3");
    drop(Storage::open(&path).unwrap());
    let c = Connection::open(&path).unwrap();
    c.execute_batch("DROP TRIGGER clips_change_delete").unwrap();
    assert!(matches!(
        Storage::open(&path),
        Err(AppError {
            code: ErrorCode::Storage,
            ..
        })
    ));
    assert_eq!(
        c.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        uclip_core::SCHEMA_VERSION
    );
}

#[test]
fn manual_creation_uses_shared_rules_but_preserves_distinct_user_identities_while_paused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("manual.sqlite3");
    let mut s = Storage::open(&path).unwrap();
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: false,
        exclude_pattern: String::new(),
        max_items: p.max_items,
        expected_revision: p.revision,
    })
    .unwrap();
    let text = "  中文\n\n手工副本 🦀  ".to_string();
    let a = s.create_text(text.clone()).unwrap();
    let b = s.create_text(text.clone()).unwrap();
    assert_ne!(a, b);
    assert!(s.history(query("")).unwrap().items.iter().all(|i| i.manual));
    enabled(&mut s, 3);
    let c = s.capture(ClipPayload::Text(text.clone())).unwrap().unwrap();
    assert_ne!(c, a);
    assert_ne!(c, b);
    assert_eq!(
        s.capture(ClipPayload::Text(text.clone())).unwrap().unwrap(),
        c
    );
    s.capture(ClipPayload::Text("新的采集".into())).unwrap();
    assert_eq!(s.read_clip(&c).unwrap_err().code, ErrorCode::NotFound);
    assert_eq!(s.read_clip(&a).unwrap(), ClipPayload::Text(text.clone()));
    let p = s.capture_policy().unwrap();
    s.update_capture_policy(UpdateCapturePolicy {
        short_text_filter: None,
        enabled: false,
        exclude_pattern: "private".into(),
        max_items: 3,
        expected_revision: p.revision,
    })
    .unwrap();
    let revision = s.history_revision().unwrap();
    assert_eq!(
        s.create_text("PRIVATE value".into()).unwrap_err().code,
        ErrorCode::Excluded
    );
    assert_eq!(
        s.create_text("x".repeat(MAX_TEXT_BYTES + 1))
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );
    assert_eq!(s.history_revision().unwrap(), revision);
    drop(s);
    assert_eq!(
        Storage::open(&path).unwrap().read_clip(&b).unwrap(),
        ClipPayload::Text(text)
    );
}

#[test]
fn local_batch_deletion_and_restore_tracks_collections_and_deleted_collection_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&dir.path().join("local-batch-collections.sqlite3")).unwrap();
    enabled(&mut storage, 2);

    let kept_collection = storage
        .create_collection(CreateCollection {
            name: "Kept".into(),
        })
        .unwrap();
    let removed_collection = storage
        .create_collection(CreateCollection {
            name: "Removed".into(),
        })
        .unwrap();

    let unclassified_a = storage.create_text("needle unclassified a".into()).unwrap();
    let unclassified_b = storage.create_text("needle unclassified b".into()).unwrap();
    let kept_a = storage
        .create_text_in_collection("needle kept a".into(), Some(kept_collection.id.clone()))
        .unwrap();
    let removed_a = storage
        .create_text_in_collection(
            "needle removed a".into(),
            Some(removed_collection.id.clone()),
        )
        .unwrap();

    // Delete collection `removed_collection` so `removed_a` moves to trash with a deleted collection.
    assert_eq!(
        storage
            .delete_collection(DeleteCollection {
                id: removed_collection.id,
                expected_revision: removed_collection.revision,
            })
            .unwrap(),
        1
    );

    // Batch-delete the remaining active search results.
    let deleted = storage
        .change_clip_deletions(vec![
            ChangeClipDeletion {
                id: unclassified_a.clone(),
                expected_revision: "0".into(),
                deleted: true,
            },
            ChangeClipDeletion {
                id: kept_a.clone(),
                expected_revision: "0".into(),
                deleted: true,
            },
            ChangeClipDeletion {
                id: unclassified_b.clone(),
                expected_revision: "0".into(),
                deleted: true,
            },
        ])
        .unwrap();
    assert!(deleted.failure.is_none());
    assert_eq!(deleted.completed.len(), 3);
    assert_eq!(storage.history(query("needle")).unwrap().total, 0);

    // Batch-restore:
    // 1. `unclassified_a` -> unclassified (1/2)
    // 2. `kept_a` -> Kept collection (1/2)
    // 3. `removed_a` -> falls back to unclassified because its collection was deleted (2/2)
    // 4. `unclassified_b` -> exceeds unclassified max_items=2 -> LimitExceeded (rolled back cleanly!)
    let restored = storage
        .change_clip_deletions(vec![
            ChangeClipDeletion {
                id: unclassified_a.clone(),
                expected_revision: deleted.completed[0].revision.clone(),
                deleted: false,
            },
            ChangeClipDeletion {
                id: kept_a.clone(),
                expected_revision: deleted.completed[1].revision.clone(),
                deleted: false,
            },
            ChangeClipDeletion {
                id: removed_a.clone(),
                expected_revision: "1".into(),
                deleted: false,
            },
            ChangeClipDeletion {
                id: unclassified_b.clone(),
                expected_revision: deleted.completed[2].revision.clone(),
                deleted: false,
            },
        ])
        .unwrap();
    assert_eq!(restored.completed.len(), 3);
    assert_eq!(restored.failure.unwrap().code, ErrorCode::LimitExceeded);
    assert!(storage.read_clip(&unclassified_a).is_ok());
    assert!(storage.read_clip(&kept_a).is_ok());
    assert!(storage.read_clip(&removed_a).is_ok());
    assert_eq!(
        storage.read_clip(&unclassified_b).unwrap_err().code,
        ErrorCode::NotFound
    );
    assert_eq!(
        storage.history_window(query(""), true, None).unwrap().total,
        1
    );
}

#[test]
fn image_blobs_migrate_out_of_clips_and_metadata_updates_never_rewrite_blobs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("image-blobs.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let pixels = vec![0x5Au8; 512 * 512 * 4];
    let image = storage
        .capture(ClipPayload::Image {
            width: 512,
            height: 512,
            rgba: pixels.clone(),
        })
        .unwrap()
        .unwrap();
    drop(storage);

    // Simulate a v22 database where image bytes still live inline in clips.data.
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute(
            "UPDATE clips SET data=?1 WHERE id=?2",
            rusqlite::params![&pixels, &image],
        )
        .unwrap();
    legacy
        .execute_batch(
            "DROP TRIGGER clip_blobs_usage_insert;
             DROP TRIGGER clip_blobs_usage_update;
             DROP TRIGGER clip_blobs_usage_delete;
             DROP TABLE clip_blobs;
             UPDATE history_usage SET payload_bytes=(SELECT coalesce(sum(length(CAST(text AS BLOB))+length(data)),0) FROM clips) WHERE singleton=1;
             UPDATE clip_changes SET ordinal=7 WHERE id=(SELECT id FROM clips LIMIT 1);
             DROP TRIGGER replica_clips_UPDATE;
             ALTER TABLE clips DROP COLUMN note;
             ALTER TABLE keyboard_bindings DROP COLUMN vi_mode;
             PRAGMA user_version=22;",
        )
        .unwrap();
    drop(legacy);

    let mut storage = Storage::open(&path).unwrap();
    assert_eq!(
        storage.read_clip(&image).unwrap(),
        ClipPayload::Image {
            width: 512,
            height: 512,
            rgba: pixels.clone(),
        }
    );

    let inspect = Connection::open(&path).unwrap();
    let inline_len: i64 = inspect
        .query_row(
            "SELECT length(data) FROM clips WHERE id=?1",
            [&image],
            |r| r.get(0),
        )
        .unwrap();
    let blob_len: i64 = inspect
        .query_row(
            "SELECT length(data) FROM clip_blobs WHERE id=?1",
            [&image],
            |r| r.get(0),
        )
        .unwrap();
    let usage: i64 = inspect
        .query_row(
            "SELECT payload_bytes FROM history_usage WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let ordinal: i64 = inspect
        .query_row(
            "SELECT ordinal FROM clip_changes WHERE id=?1",
            [&image],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(inline_len, 0);
    assert_eq!(blob_len, pixels.len() as i64);
    assert_eq!(usage, pixels.len() as i64);
    assert_eq!(ordinal, 7);

    // Guard that metadata updates on clips never touch clip_blobs.
    inspect
        .execute_batch(
            "CREATE TRIGGER forbid_blob_rewrite BEFORE UPDATE ON clip_blobs BEGIN
                SELECT RAISE(ABORT, 'clip_blobs must not be rewritten during metadata updates');
             END;",
        )
        .unwrap();

    let deleted = storage
        .change_clip_deletion(ChangeClipDeletion {
            id: image.clone(),
            expected_revision: "0".into(),
            deleted: true,
        })
        .unwrap();
    let restored = storage
        .change_clip_deletion(ChangeClipDeletion {
            id: image.clone(),
            expected_revision: deleted.revision,
            deleted: false,
        })
        .unwrap();
    let pinned = storage
        .change_clip_pin(ChangeClipPin {
            id: image.clone(),
            expected_revision: restored.revision,
            pinned: true,
        })
        .unwrap();
    let collection = storage
        .create_collection(CreateCollection {
            name: "Design".into(),
        })
        .unwrap();
    let moved = storage
        .transfer_clip(TransferClip {
            id: image.clone(),
            expected_revision: pinned.revision,
            collection_id: Some(collection.id.clone()),
            mode: TransferMode::Move,
        })
        .unwrap();
    let archive = storage
        .create_collection(CreateCollection {
            name: "Archive".into(),
        })
        .unwrap();
    let copied = storage
        .transfer_clip(TransferClip {
            id: image.clone(),
            expected_revision: moved.revision.clone(),
            collection_id: Some(archive.id),
            mode: TransferMode::Copy,
        })
        .unwrap();
    assert_eq!(
        storage.read_clip(&copied.id).unwrap(),
        ClipPayload::Image {
            width: 512,
            height: 512,
            rgba: pixels.clone(),
        }
    );
    let usage_after_copy: i64 = inspect
        .query_row(
            "SELECT payload_bytes FROM history_usage WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(usage_after_copy, (pixels.len() * 2) as i64);

    // Soft-delete both and permanently purge trash; clip_blobs and history_usage must clean up cleanly.
    storage
        .change_clip_deletion(ChangeClipDeletion {
            id: image.clone(),
            expected_revision: moved.revision,
            deleted: true,
        })
        .unwrap();
    storage
        .change_clip_deletion(ChangeClipDeletion {
            id: copied.id,
            expected_revision: copied.revision,
            deleted: true,
        })
        .unwrap();
    let rev = storage.history_revision().unwrap();
    assert_eq!(
        storage
            .purge_trash(PurgeTrash::All(EmptyTrash {
                expected_revision: rev,
            }))
            .unwrap(),
        2
    );
    let remaining_blobs: i64 = inspect
        .query_row("SELECT count(*) FROM clip_blobs", [], |r| r.get(0))
        .unwrap();
    let final_usage: i64 = inspect
        .query_row(
            "SELECT payload_bytes FROM history_usage WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_blobs, 0);
    assert_eq!(final_usage, 0);
}

#[test]
fn clip_notes_work_for_all_types_are_searchable_copied_and_survive_v23_migration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.sqlite3");
    let mut storage = Storage::open(&path).unwrap();

    let text_id = storage.create_text("plain body".into()).unwrap();
    let image_id = storage
        .capture(ClipPayload::Image {
            width: 4,
            height: 4,
            rgba: vec![255; 4 * 4 * 4],
        })
        .unwrap()
        .unwrap();

    // Add note to image and text; verify trimming, newline normalization, revision bump, and no-op idempotency.
    let saved_image = storage
        .update_clip_note(UpdateClipNote {
            id: image_id.clone(),
            expected_revision: "0".into(),
            note: Some("  Hero banner\r\nfinal export  ".into()),
        })
        .unwrap();
    assert_eq!(
        saved_image.note.as_deref(),
        Some("Hero banner\nfinal export")
    );
    assert_eq!(saved_image.revision, "1");

    let noop = storage
        .update_clip_note(UpdateClipNote {
            id: image_id.clone(),
            expected_revision: saved_image.revision.clone(),
            note: Some("Hero banner\nfinal export".into()),
        })
        .unwrap();
    assert_eq!(noop.revision, saved_image.revision);

    // Reject stale revisions, oversized notes, and control characters.
    assert_eq!(
        storage
            .update_clip_note(UpdateClipNote {
                id: image_id.clone(),
                expected_revision: "0".into(),
                note: Some("stale".into()),
            })
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        storage
            .update_clip_note(UpdateClipNote {
                id: text_id.clone(),
                expected_revision: "0".into(),
                note: Some("a".repeat(MAX_CLIP_NOTE_CHARS + 1)),
            })
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );
    assert_eq!(
        storage
            .update_clip_note(UpdateClipNote {
                id: text_id.clone(),
                expected_revision: "0".into(),
                note: Some("bad\0note".into()),
            })
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );

    // Search finds the image by its note text (plain and regex).
    let found = storage.history(query("Hero banner")).unwrap();
    assert_eq!(found.total, 1);
    assert_eq!(found.items[0].id, image_id);
    assert_eq!(
        found.items[0].note.as_deref(),
        Some("Hero banner\nfinal export")
    );
    assert_eq!(found.items[0].preview, "图片 4 × 4");
    assert_eq!(
        found.items[0].match_preview.as_deref(),
        Some("Hero banner\nfinal export")
    );
    assert_eq!(found.items[0].match_ranges, vec![(0, 11)]);

    // Copying to a collection preserves the note.
    let collection = storage
        .create_collection(CreateCollection {
            name: "Assets".into(),
        })
        .unwrap();
    let copied = storage
        .transfer_clip(TransferClip {
            id: image_id.clone(),
            expected_revision: saved_image.revision.clone(),
            collection_id: Some(collection.id),
            mode: TransferMode::Copy,
        })
        .unwrap();
    let copied_page = storage
        .history(HistoryQuery {
            query: "final export".into(),
            regex: false,
            kind: Some(ClipKind::Image),
            pinned_only: false,
            collection_id: copied.collection_id,
            offset: 0,
            expected_revision: None,
        })
        .unwrap();
    assert_eq!(copied_page.total, 1);
    assert_eq!(copied_page.items[0].id, copied.id);
    assert_eq!(
        copied_page.items[0].note.as_deref(),
        Some("Hero banner\nfinal export")
    );

    // Clearing the note with whitespace stores NULL.
    let cleared = storage
        .update_clip_note(UpdateClipNote {
            id: image_id.clone(),
            expected_revision: saved_image.revision,
            note: Some("   \n ".into()),
        })
        .unwrap();
    assert!(cleared.note.is_none());
    assert_eq!(cleared.revision, "2");

    // Verify v23 -> v24 migration adds note column cleanly.
    drop(storage);
    let legacy = Connection::open(&path).unwrap();
    legacy
        .execute_batch(
            "DROP TRIGGER replica_clips_UPDATE; ALTER TABLE clips DROP COLUMN note; ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; PRAGMA user_version=23;",
        )
        .unwrap();
    drop(legacy);

    let storage = Storage::open(&path).unwrap();
    let migrated = storage.history(query("")).unwrap();
    assert_eq!(migrated.total, 3);
    assert!(migrated.items.iter().all(|item| item.note.is_none()));
}
