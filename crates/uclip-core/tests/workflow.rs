use uclip_core::{
    workflow::{Formats, Labels, SearchOptions},
    ChangeClipPin, ClipPayload, ClipVersion, CoreService, ErrorCode, HistoryPage, HistoryQuery,
};

fn query(needle: &str) -> HistoryQuery {
    HistoryQuery {
        query: needle.into(),
        regex: false,
        kind: None,
        pinned_only: false,
        collection_id: None,
        offset: 0,
        expected_revision: None,
    }
}

async fn search(core: &CoreService, needle: &str, filters: SearchOptions) -> HistoryPage {
    core.search_with_options(
        query(needle),
        false,
        None,
        None,
        filters,
        None::<fn(HistoryPage)>,
        || true,
    )
    .await
    .unwrap()
}

async fn version(core: &CoreService, id: &str) -> ClipVersion {
    let item = core
        .history(query(""))
        .await
        .unwrap()
        .items
        .into_iter()
        .find(|c| c.id == id)
        .unwrap();
    ClipVersion {
        id: item.id,
        expected_revision: item.revision,
    }
}

#[tokio::test]
async fn local_queue_stable_bindings_and_protected_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("history");
    let core = CoreService::open(path.clone()).await.unwrap();
    let mut ids = Vec::new();
    for n in 0..7 {
        ids.push(
            core.capture(ClipPayload::Text(format!("row {n}")))
                .await
                .unwrap()
                .unwrap(),
        );
    }
    let pinned = version(&core, &ids[0]).await;
    core.change_clip_pin(ChangeClipPin {
        id: pinned.id.clone(),
        expected_revision: pinned.expected_revision,
        pinned: true,
    })
    .await
    .unwrap();
    core.bind_clip(ids[0].clone(), "Ctrl+Alt+U".into())
        .await
        .unwrap();
    assert!(core
        .bind_clip(ids[1].clone(), "Ctrl+Alt+E".into())
        .await
        .is_err());
    core.mark_used(ids[1].clone()).await.unwrap();
    core.label_clip(
        version(&core, &ids[2]).await,
        Labels {
            title: "keep".into(),
            tags: vec![],
        },
    )
    .await
    .unwrap();
    core.queue(
        "add".into(),
        vec![ids[3].clone(), ids[4].clone(), ids[3].clone()],
    )
    .await
    .unwrap();
    core.queue("up".into(), vec![ids[4].clone()]).await.unwrap();
    assert_eq!(core.cleanup(0, 1).await.unwrap(), 1);
    core.shutdown().await.unwrap();
    let core = CoreService::open(path).await.unwrap();
    let desk = core.desk().await.unwrap();
    assert_eq!(
        desk.queue.iter().map(|q| q.id.clone()).collect::<Vec<_>>(),
        [ids[4].clone(), ids[3].clone()]
    );
    assert_eq!(desk.bindings[&ids[0]], "Ctrl+Alt+U");
    assert_eq!(
        core.queue("consume".into(), vec![ids[3].clone()])
            .await
            .unwrap_err()
            .code,
        ErrorCode::Conflict
    );
    assert_eq!(
        core.queue("consume".into(), vec![ids[4].clone()])
            .await
            .unwrap()
            .queue
            .len(),
        1
    );
    core.delete_clip(ids[3].clone()).await.unwrap();
    core.delete_clip(ids[0].clone()).await.unwrap();
    assert!(core.desk().await.unwrap().queue.is_empty());
    assert!(core.desk().await.unwrap().bindings.is_empty());
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn formats_search_and_labels_survive_replication() {
    let temp = tempfile::tempdir().unwrap();
    let core = CoreService::open(temp.path().join("a")).await.unwrap();
    let peer = CoreService::open(temp.path().join("b")).await.unwrap();
    core.enroll_replica().await.unwrap();
    peer.enroll_replica().await.unwrap();
    let text = "报告 FileNotFound 在第 42 行".to_string();
    let data = ClipPayload::Text(text.clone());
    let rich = Formats {
        html: Some("<b>报告</b>".into()),
        rtf: Some(br"{\rtf1 report}".to_vec()),
    };
    let id = core
        .capture_formats(data.clone(), Some("Terminal".into()), rich.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        core.formats(id.clone(), text.clone()).await.unwrap().rtf,
        rich.rtf
    );
    assert!(core
        .formats(id.clone(), "wrong".into())
        .await
        .unwrap()
        .html
        .is_none());
    assert_eq!(search(&core, "报NF行", Default::default()).await.total, 0);
    let filters = || SearchOptions {
        fuzzy: true,
        source: "terminal".into(),
        tag: "日志".into(),
        ..Default::default()
    };
    let before = core.replica_inventory().await.unwrap();
    let old = version(&core, &id).await;
    core.label_clip(
        old.clone(),
        Labels {
            title: "错误排查".into(),
            tags: vec![" 日志 ".into(), "日志".into()],
        },
    )
    .await
    .unwrap();
    assert!(core.label_clip(old, Labels::default()).await.is_err());
    assert_eq!(search(&core, "报NF行", filters()).await.total, 1);
    assert_eq!(
        search(&core, "错误", Default::default()).await.items[0]
            .tags
            .as_deref(),
        Some(&["日志".to_string()][..])
    );
    assert_eq!(search(&core, "日志", Default::default()).await.total, 1);
    let after = core.replica_inventory().await.unwrap();
    assert!(before != after);
    for stamp in after {
        if let Some(entry) = core.replica_entry(stamp).await.unwrap() {
            peer.apply_replica_entry(entry).await.unwrap();
        }
    }
    assert_eq!(
        search(&peer, "报NF行", filters()).await.items[0]
            .custom_title
            .as_deref(),
        Some("错误排查")
    );
    core.mark_used(id.clone()).await.unwrap();
    core.promote_pasted(vec![id.clone()]).await.unwrap();
    for status in ["used", "pasted"] {
        assert_eq!(
            search(
                &core,
                "",
                SearchOptions {
                    used: status.into(),
                    ..Default::default()
                }
            )
            .await
            .total,
            1
        )
    }
    let image = core
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![0, 4, 8, 255],
        })
        .await
        .unwrap()
        .unwrap();
    core.store_ocr(version(&core, &image).await, "编译故障 E440".into())
        .await
        .unwrap();
    assert_eq!(
        search(&core, "E440", Default::default()).await.items[0].id,
        image
    );
    assert!(search(&peer, "E440", Default::default())
        .await
        .items
        .is_empty());
    core.shutdown().await.unwrap();
    peer.shutdown().await.unwrap();
}

#[tokio::test]
async fn literal_ocr_search_tolerates_spacing_between_han_characters_only() {
    let temp = tempfile::tempdir().unwrap();
    let core = CoreService::open(temp.path().join("history"))
        .await
        .unwrap();
    let image = core
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![0, 4, 8, 255],
        })
        .await
        .unwrap()
        .unwrap();
    let raw =
        "Offline OCR 4826\r\n测 试 记 录 7391\n第\u{3000} 二\t行 [文 档]\n跨\r\n行\n已有内 容";
    core.store_ocr(version(&core, &image).await, raw.into())
        .await
        .unwrap();
    core.capture(ClipPayload::Text(raw.into())).await.unwrap();

    for needle in ["测试记录", "记录 7391", "第二行", "[文档]", "已有内容"] {
        let page = core.history(query(needle)).await.unwrap();
        assert_eq!(page.total, 1, "{needle}");
        assert_eq!(page.items[0].id, image);
    }
    assert_eq!(core.history(query("测 试 记 录")).await.unwrap().total, 2);
    for needle in ["OfflineOCR", "OCR4826", "记录7391", "行.[文档]", "跨行"] {
        assert_eq!(
            core.history(query(needle)).await.unwrap().total,
            0,
            "{needle}"
        );
    }
    let regex = HistoryQuery {
        regex: true,
        ..query("测试记录")
    };
    assert_eq!(core.history(regex).await.unwrap().total, 0);
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn collection_copies_keep_labels_rich_text_and_searchable_ocr() {
    use uclip_core::{CreateCollection, TransferClip, TransferMode};

    let temp = tempfile::tempdir().unwrap();
    let core = CoreService::open(temp.path().join("library"))
        .await
        .unwrap();
    let collection = core
        .create_collection(CreateCollection {
            name: "Archive".into(),
        })
        .await
        .unwrap();
    let rich = Formats {
        html: Some("<b>hello</b>".into()),
        rtf: Some(br"{\rtf1 hello}".to_vec()),
    };
    let text = core
        .capture_formats(ClipPayload::Text("hello".into()), None, rich.clone())
        .await
        .unwrap()
        .unwrap();
    core.label_clip(
        version(&core, &text).await,
        Labels {
            title: "Greeting".into(),
            tags: vec!["example".into()],
        },
    )
    .await
    .unwrap();
    let image = core
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        })
        .await
        .unwrap()
        .unwrap();
    core.store_ocr(version(&core, &image).await, "E472".into())
        .await
        .unwrap();
    for id in [&text, &image] {
        let v = version(&core, id).await;
        core.transfer_clip(TransferClip {
            id: v.id,
            expected_revision: v.expected_revision,
            collection_id: Some(collection.id.clone()),
            mode: TransferMode::Copy,
        })
        .await
        .unwrap();
        core.delete_clip(id.clone()).await.unwrap();
    }
    let find = |needle: &str| {
        core.history(HistoryQuery {
            collection_id: Some(collection.id.clone()),
            ..query(needle)
        })
    };
    let copy = find("Greeting").await.unwrap().items.pop().unwrap();
    assert_eq!(copy.tags.unwrap(), ["example"]);
    let formats = core.formats(copy.id, "hello".into()).await.unwrap();
    assert_eq!(formats.html, rich.html);
    assert_eq!(formats.rtf, rich.rtf);
    assert_eq!(find("E472").await.unwrap().total, 1);
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn merged_queue_tracks_use_and_order_even_above_multiselect_limit() {
    let temp = tempfile::tempdir().unwrap();
    let core = CoreService::open(temp.path().join("library"))
        .await
        .unwrap();
    let mut ids = Vec::new();
    for n in 0..101 {
        ids.push(core.create_text(format!("line {n}")).await.unwrap());
    }
    core.queue("add".into(), ids.clone()).await.unwrap();
    let filtered = |used: &str| {
        search(
            &core,
            "",
            SearchOptions {
                used: used.into(),
                ..Default::default()
            },
        )
    };
    assert!(core
        .queue("consumeMerged".into(), vec![ids[1].clone()])
        .await
        .is_err());
    assert_eq!(filtered("used").await.total, 0);
    assert!(core
        .queue("consumeMerged".into(), ids.clone())
        .await
        .unwrap()
        .queue
        .is_empty());
    for used in ["used", "pasted"] {
        let page = filtered(used).await;
        assert_eq!(page.total, 101);
        assert_eq!(page.items[0].id, ids[0]);
    }
    core.shutdown().await.unwrap();
}

#[tokio::test]
async fn rich_formats_and_ocr_do_not_consume_sync_capacity() {
    use uclip_core::Storage;

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("library");
    let core = CoreService::open(path.clone()).await.unwrap();
    let formats = Formats {
        html: Some("<b>formatted</b>".into()),
        rtf: Some(br"{\rtf1 formatted}".to_vec()),
    };
    core.capture_formats(ClipPayload::Text("local".into()), None, formats.clone())
        .await
        .unwrap()
        .unwrap();
    core.shutdown().await.unwrap();
    {
        let mut store = Storage::open(&path).unwrap();
        store.save_replica_profile("new-only".into(), true).unwrap();
        assert_eq!(store.replica_capacity().unwrap().used_bytes, 0);
    }
    let core = CoreService::open(path.clone()).await.unwrap();
    core.capture_formats(ClipPayload::Text("shared".into()), None, formats)
        .await
        .unwrap()
        .unwrap();
    let image = core
        .capture(ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
        })
        .await
        .unwrap()
        .unwrap();
    let before = Storage::open(&path)
        .unwrap()
        .replica_capacity()
        .unwrap()
        .used_bytes;
    core.store_ocr(version(&core, &image).await, "searchable OCR".into())
        .await
        .unwrap();
    core.shutdown().await.unwrap();
    let store = Storage::open(&path).unwrap();
    assert_eq!(store.replica_capacity().unwrap().used_bytes, before);
    // Only the UTF-8 body and four RGBA bytes are replicated.
    assert_eq!(before, "shared".len() as i64 + 4);
}

#[tokio::test]
async fn sequential_paste_checks_the_exact_head_and_restores_in_reverse_order() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("queue");
    let core = CoreService::open(path.clone()).await.unwrap();
    let a = core.create_text("first".into()).await.unwrap();
    let b = core.create_text("second".into()).await.unwrap();
    let ids = vec![a.clone(), b.clone()];
    let rows = core.queue("add".into(), ids.clone()).await.unwrap().queue;
    let version = |i: usize| ClipVersion {
        id: rows[i].id.clone(),
        expected_revision: rows[i].revision.clone(),
    };
    assert!(core.step_queue(version(1), false).await.is_err());
    assert!(core.step_queue(version(0), true).await.is_err());
    let first = core.step_queue(version(0), false).await.unwrap();
    assert!(core.step_queue(version(0), true).await.is_err());
    let second = core.step_queue(version(1), false).await.unwrap();
    assert!(core.desk().await.unwrap().queue.is_empty());
    core.step_queue(second.clone(), true).await.unwrap();
    assert!(core.step_queue(second, true).await.is_err());
    core.step_queue(first.clone(), true).await.unwrap();
    let restored = core.desk().await.unwrap().queue;
    assert_eq!(
        restored.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        ids
    );
    assert_eq!(restored[0].revision, first.expected_revision);
    assert!(core.step_queue(version(0), false).await.is_err());
    core.mark_used(a).await.unwrap();
    assert!(core.step_queue(first, false).await.is_err());
    core.shutdown().await.unwrap();
    let core = CoreService::open(path).await.unwrap();
    let remaining = core.desk().await.unwrap().queue;
    assert_eq!(
        remaining.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
        ids
    );
    let used = core
        .step_queue(
            ClipVersion {
                id: remaining[0].id.clone(),
                expected_revision: remaining[0].revision.clone(),
            },
            false,
        )
        .await
        .unwrap();
    core.delete_clip(used.id.clone()).await.unwrap();
    assert!(core.step_queue(used, true).await.is_err());
    assert_eq!(core.desk().await.unwrap().queue[0].id, b);
    core.shutdown().await.unwrap();
}
