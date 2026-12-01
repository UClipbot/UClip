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
        .execute_batch("ALTER TABLE clips DROP COLUMN note; DROP TABLE quick_paste_preferences; DROP TABLE auxiliary_window_sizes; PRAGMA user_version=13;")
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
            "DROP TRIGGER replica_clips_UPDATE; ALTER TABLE clips DROP COLUMN note; ALTER TABLE quick_paste_preferences DROP COLUMN item_count; PRAGMA user_version=21;",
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
