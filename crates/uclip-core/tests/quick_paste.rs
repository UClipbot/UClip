mod common;

use rusqlite::Connection;
use uclip_core::*;

#[test]
fn slots_filter_before_limiting_and_read_the_exact_snapshot_revision() {
    let directory = tempfile::tempdir().unwrap();
    let mut storage = Storage::open(&directory.path().join("quick.sqlite3")).unwrap();

    let mut regular = vec![];
    for index in 0..10 {
        regular.push(storage.create_text(format!("Regular {index}")).unwrap());
    }
    let pin = storage.create_text("Pinned".into()).unwrap();
    storage
        .change_clip_pin(ChangeClipPin {
            id: pin.clone(),
            expected_revision: "0".into(),
            pinned: true,
        })
        .unwrap();

    let slots = storage
        .quick_paste_slots(false, QUICK_PASTE_DEFAULT_ITEMS)
        .unwrap();
    assert_eq!(
        slots.iter().map(|slot| &slot.id).collect::<Vec<_>>(),
        regular.iter().rev().take(5).collect::<Vec<_>>()
    );
    assert_eq!(
        storage
            .quick_paste_slots(false, QUICK_PASTE_MIN_ITEMS)
            .unwrap()
            .iter()
            .map(|slot| &slot.id)
            .collect::<Vec<_>>(),
        regular.iter().rev().take(3).collect::<Vec<_>>()
    );
    assert_eq!(
        storage
            .quick_paste_slots(false, QUICK_PASTE_MAX_ITEMS)
            .unwrap()
            .iter()
            .map(|slot| &slot.id)
            .collect::<Vec<_>>(),
        regular.iter().rev().take(9).collect::<Vec<_>>()
    );
    for invalid in [0, 2, 10] {
        assert_eq!(
            storage.quick_paste_slots(false, invalid).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }
    assert_eq!(
        storage
            .quick_paste_slots(true, QUICK_PASTE_DEFAULT_ITEMS)
            .unwrap()[0]
            .id,
        pin
    );

    let chosen = &slots[1];
    assert_eq!(
        storage
            .read_quick_paste_slot(&chosen.id, &chosen.revision)
            .unwrap(),
        ClipPayload::Text("Regular 8".into())
    );
    storage.mark_used(&chosen.id).unwrap();
    assert_eq!(
        storage
            .read_quick_paste_slot(&chosen.id, &chosen.revision)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}

#[test]
fn upgrade_keeps_main_binding_and_persists_quick_settings() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quick.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let desktop = storage.desktop_preferences().unwrap();
    storage
        .update_desktop_preferences(UpdateDesktopPreferences {
            close_to_tray: desktop.close_to_tray,
            auto_hide: desktop.auto_hide,
            native_titlebar: desktop.native_titlebar,
            shortcut: "Control+Alt+K".into(),
            expected_revision: desktop.revision,
        })
        .unwrap();
    drop(storage);
    let connection = Connection::open(&path).unwrap();
    common::remove_replica_schema(&connection);
    connection
        .execute_batch("ALTER TABLE clips DROP COLUMN note; ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; DROP TABLE quick_paste_preferences; DROP TABLE auxiliary_window_sizes; PRAGMA user_version=13;")
        .unwrap();
    drop(connection);

    let mut storage = Storage::open(&path).unwrap();
    let quick = storage.quick_paste_preferences().unwrap();
    assert!(quick.shortcut.is_none());
    assert!(!quick.include_pinned);
    assert_eq!(quick.item_count, QUICK_PASTE_DEFAULT_ITEMS);
    for invalid in [0, 2, 10] {
        assert_eq!(
            storage
                .update_quick_paste_preferences(UpdateQuickPastePreferences {
                    shortcut: Some("Control+1".into()),
                    include_pinned: true,
                    item_count: invalid,
                    expected_revision: quick.revision.clone(),
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidInput
        );
    }
    let request = UpdateQuickPastePreferences {
        shortcut: Some("Control+1".into()),
        include_pinned: true,
        item_count: QUICK_PASTE_MAX_ITEMS,
        expected_revision: quick.revision,
    };
    storage
        .update_quick_paste_preferences(request.clone())
        .unwrap();
    assert_eq!(
        storage
            .update_quick_paste_preferences(request)
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    drop(storage);
    let storage = Storage::open(&path).unwrap();
    let saved = storage.quick_paste_preferences().unwrap();
    assert_eq!(saved.shortcut.as_deref(), Some("Control+1"));
    assert!(saved.include_pinned);
    assert_eq!(saved.item_count, QUICK_PASTE_MAX_ITEMS);
    assert_eq!(
        storage.desktop_preferences().unwrap().shortcut,
        "Control+Alt+K"
    );
}

#[test]
fn v21_upgrade_adds_default_quick_paste_item_count_and_preserves_existing_preferences() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quick-v21.sqlite3");
    let mut storage = Storage::open(&path).unwrap();
    let quick = storage.quick_paste_preferences().unwrap();
    storage
        .update_quick_paste_preferences(UpdateQuickPastePreferences {
            shortcut: Some("Control+Alt+V".into()),
            include_pinned: true,
            item_count: 7,
            expected_revision: quick.revision,
        })
        .unwrap();
    drop(storage);

    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(
            "DROP TRIGGER replica_clips_UPDATE; ALTER TABLE clips DROP COLUMN note; ALTER TABLE keyboard_bindings DROP COLUMN vi_mode; ALTER TABLE quick_paste_preferences DROP COLUMN item_count; PRAGMA user_version=21;",
        )
        .unwrap();
    drop(connection);

    let mut storage = Storage::open(&path).unwrap();
    let upgraded = storage.quick_paste_preferences().unwrap();
    assert_eq!(upgraded.shortcut.as_deref(), Some("Control+Alt+V"));
    assert!(upgraded.include_pinned);
    assert_eq!(upgraded.item_count, QUICK_PASTE_DEFAULT_ITEMS);

    let updated = storage
        .update_quick_paste_preferences(UpdateQuickPastePreferences {
            shortcut: upgraded.shortcut,
            include_pinned: upgraded.include_pinned,
            item_count: QUICK_PASTE_MIN_ITEMS,
            expected_revision: upgraded.revision,
        })
        .unwrap();
    assert_eq!(updated.item_count, QUICK_PASTE_MIN_ITEMS);
}

#[tokio::test]
async fn quick_paste_reads_preserve_nuls_and_do_not_wait_behind_storage_worker() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("quick-wal.sqlite3");
    let service = CoreService::open(path).await.unwrap();

    let preview = format!("before\0after!{}", "🦀".repeat(287));
    let body = format!("{preview}{}tail", "🦀".repeat(20));
    let id = service.create_text(body.clone()).await.unwrap();

    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let entered = std::sync::Mutex::new(Some(entered_tx));
    let release = std::sync::Mutex::new(release_rx);
    let busy = tokio::spawn({
        let service = service.clone();
        async move {
            service
                .search_history(
                    HistoryQuery {
                        query: "tail".into(),
                        regex: false,
                        kind: None,
                        pinned_only: false,
                        collection_id: None,
                        offset: 0,
                        expected_revision: None,
                    },
                    false,
                    None,
                    Option::<fn(HistoryPage)>::None,
                    move || {
                        if let Some(tx) = entered.lock().unwrap().take() {
                            let _ = tx.send(());
                            let _ = release.lock().unwrap().recv();
                        }
                        false
                    },
                )
                .await
        }
    });

    entered_rx.await.unwrap();

    // While the storage writer thread is blocked inside search_history, WAL read-only
    // Quick Paste queries and settings reads must still complete immediately.
    let slots = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        service.quick_paste_slots(false, QUICK_PASTE_DEFAULT_ITEMS),
    )
    .await
    .expect("quick_paste_slots stalled behind storage worker")
    .unwrap();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].id, id);
    assert_eq!(slots[0].item.text, preview);
    assert!(slots[0].item.search_match.is_none());

    let matching_slots = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        service.search_quick_paste_page("TAIL".into(), None, || true),
    )
    .await
    .expect("search_quick_paste_page stalled behind storage worker")
    .unwrap()
    .slots;
    assert_eq!(matching_slots.len(), 1);
    assert_eq!(matching_slots[0].id, id);
    assert_eq!(matching_slots[0].revision, slots[0].revision);
    assert_eq!(matching_slots[0].item.original_position, Some(1));
    assert_eq!(matching_slots[0].item.text, preview);
    let hit = matching_slots[0].item.search_match.as_ref().unwrap();
    assert_eq!(hit.field, QuickPasteMatchField::Content);
    assert!(hit.preview.len() < preview.len());
    assert_eq!(hit.ranges.len(), 1);
    let (start, end) = hit.ranges[0];
    let utf16: Vec<u16> = hit.preview.encode_utf16().collect();
    assert_eq!(
        String::from_utf16(&utf16[start as usize..end as usize]).unwrap(),
        "tail"
    );
    assert_eq!(
        service
            .search_quick_paste_page("tail".into(), None, || false)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );

    let payload = tokio::time::timeout(
        std::time::Duration::from_millis(500),
        service.read_quick_paste_slot(slots[0].id.clone(), slots[0].revision.clone()),
    )
    .await
    .expect("read_quick_paste_slot stalled behind storage worker")
    .unwrap();
    assert_eq!(payload, ClipPayload::Text(body));

    let settings = tokio::time::timeout(std::time::Duration::from_millis(500), service.settings())
        .await
        .expect("settings stalled behind storage worker")
        .unwrap();
    assert_eq!(settings.revision, "0");

    let _ = release_tx.send(());
    let _ = busy.await.unwrap();

    service.shutdown().await.unwrap();
    assert_eq!(
        service
            .quick_paste_slots(false, QUICK_PASTE_DEFAULT_ITEMS)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unavailable
    );
    assert_eq!(
        service
            .read_quick_paste_slot(id, "0".into())
            .await
            .unwrap_err()
            .code,
        ErrorCode::Unavailable
    );
}

#[tokio::test]
async fn quick_search_distinguishes_notes_and_individual_file_paths_from_the_payload() {
    let dir = tempfile::tempdir().unwrap();
    let service = CoreService::open(dir.path().join("search.sqlite3"))
        .await
        .unwrap();
    let id = service.create_text("original".into()).await.unwrap();
    service
        .update_clip_note(UpdateClipNote {
            id,
            expected_revision: "0".into(),
            note: Some("📎 v1.2 V1.2".into()),
        })
        .await
        .unwrap();
    let prefix = if cfg!(windows) { "C:\\tmp\\" } else { "/tmp/" };
    let files = vec![format!("{prefix}v1x2"), format!("{prefix}V1.2.txt")];
    let file_id = service
        .capture(ClipPayload::Files(files.clone()))
        .await
        .unwrap()
        .unwrap();
    let normal = service.quick_paste_slots(false, 5).await.unwrap();
    assert_eq!(normal[0].item.text, files[0]);
    assert_eq!(normal[0].item.file_count, Some(2));
    assert_eq!(
        service
            .read_quick_paste_slot(normal[0].id.clone(), normal[0].revision.clone())
            .await
            .unwrap(),
        ClipPayload::Files(files.clone())
    );
    service
        .update_clip_note(UpdateClipNote {
            id: file_id,
            expected_revision: normal[0].revision.clone(),
            note: Some("attachment".into()),
        })
        .await
        .unwrap();
    let by_note = service
        .search_quick_paste_page("attachment".into(), None, || true)
        .await
        .unwrap()
        .slots;
    assert_eq!(by_note[0].item.text, files[0]);
    let slots = service
        .search_quick_paste_page("v1.2".into(), None, || true)
        .await
        .unwrap()
        .slots;
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].item.text, files[1]);
    let file = slots[0].item.search_match.as_ref().unwrap();
    assert_eq!(file.field, QuickPasteMatchField::Content);
    assert_eq!(file.preview, files[1]);
    let start = prefix.len() as u32;
    assert_eq!(file.ranges, [(start, start + 4)]);
    let note = slots[1].item.search_match.as_ref().unwrap();
    assert_eq!(note.field, QuickPasteMatchField::Note);
    assert_eq!(note.preview, "📎 v1.2 V1.2");
    assert_eq!(note.ranges, [(3, 7), (8, 12)]);
    assert_eq!(slots[1].item.text, "original");
}

#[tokio::test]
async fn quick_search_pages_all_active_records_and_rejects_snapshot_drift() {
    let directory = tempfile::tempdir().unwrap();
    let service = CoreService::open(directory.path().join("pages.sqlite3"))
        .await
        .unwrap();
    let mut ids = vec![];
    for n in 0..63 {
        let suffix = if n >= 13 { " exact-page" } else { "" };
        ids.push(
            service
                .create_text(format!("match {n}{suffix}"))
                .await
                .unwrap(),
        );
        service.create_text(format!("other {n}")).await.unwrap();
    }
    let version = ClipVersion {
        id: ids[0].clone(),
        expected_revision: "0".into(),
    };
    assert!(
        !service
            .quick_paste_item(version.clone())
            .await
            .unwrap()
            .pinned
    );
    service
        .change_clip_pin(ChangeClipPin {
            id: ids[0].clone(),
            expected_revision: "0".into(),
            pinned: true,
        })
        .await
        .unwrap();
    assert_eq!(
        service.quick_paste_item(version).await.unwrap_err().code,
        ErrorCode::Conflict
    );
    let deleted = ids.remove(1);
    service.delete_clip(deleted.clone()).await.unwrap();
    assert_eq!(
        service
            .quick_paste_item(ClipVersion {
                id: deleted,
                expected_revision: "1".into(),
            })
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    let exact = service
        .search_quick_paste_page("exact-page".into(), None, || true)
        .await
        .unwrap();
    assert_eq!(exact.slots.len(), 50);
    assert!(
        exact.next.is_none(),
        "nonmatching tail must not create an empty page"
    );
    let first = service
        .search_quick_paste_page("MATCH".into(), None, || true)
        .await
        .unwrap();
    assert!(first.slots.len() > 9 && first.slots.len() < ids.len());
    let second = service
        .search_quick_paste_page("MATCH".into(), first.next.clone(), || true)
        .await
        .unwrap();
    assert!(second.next.is_none());
    assert_eq!(
        first
            .slots
            .iter()
            .chain(&second.slots)
            .map(|slot| &slot.id)
            .collect::<Vec<_>>(),
        ids.iter().rev().collect::<Vec<_>>()
    );
    assert_eq!(
        second.slots.last().unwrap().item.original_position,
        Some(125)
    );
    let all = service
        .search_quick_paste_page(String::new(), None, || true)
        .await
        .unwrap();
    assert!(all.next.is_some());
    assert_eq!(all.slots[0].item.text, "other 62");
    service.create_text("another".into()).await.unwrap();
    assert_eq!(
        service
            .search_quick_paste_page("MATCH".into(), first.next, || true)
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
}
