use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Output, Stdio},
};

const UCLIP: &str = env!("CARGO_BIN_EXE_uclip");

fn cli(directory: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(UCLIP);
    command
        .args(["--data-dir"])
        .arg(directory)
        .args(args)
        .env("UCLIP_LANG", "en")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_SESSION_TYPE");
    command
}

fn run(directory: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = cli(directory, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if !input.is_empty() {
        child.stdin.take().unwrap().write_all(input).unwrap();
    }
    child.wait_with_output().unwrap()
}

fn successful(output: Output) -> Vec<u8> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn history_archive_round_trips_and_backs_up_only_committed_changes() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["save"], b"existing text"));
    let original = successful(run(&library, &["export"], b""));
    let records = concat!(
        "{\"type\":\"header\",\"version\":1}\n",
        "{\"type\":\"collection\",\"id\":\"10000000-0000-4000-8000-000000000000\",\"name\":\"Example\"}\n",
        "{\"type\":\"clip\",\"id\":\"20000000-0000-4000-8000-000000000000\",",
        "\"collection\":\"10000000-0000-4000-8000-000000000000\",\"captured_at\":123,",
        "\"last_used_at\":345,\"pinned\":true,\"kind\":\"text\",\"content\":\"Imported\"}\n",
        "{\"type\":\"clip\",\"id\":\"30000000-0000-4000-8000-000000000000\",",
        "\"collection\":\"10000000-0000-4000-8000-000000000000\",\"captured_at\":456,",
        "\"deleted\":true,\"kind\":\"text\",\"content\":\"In Trash\"}\n",
    );
    let archive = format!("{records}{{\"type\":\"end\"}}\n");
    let preview = successful(run(&library, &["import"], archive.as_bytes()));
    let preview: serde_json::Value = serde_json::from_slice(&preview).unwrap();
    assert_eq!(preview["history"]["clips"]["text"], 2);
    assert!(preview["history"]["backup"].is_null());
    assert_eq!(successful(run(&library, &["export"], b"")), original);

    let incomplete = run(&library, &["import", "--apply"], records.as_bytes());
    assert_eq!(incomplete.status.code(), Some(2));
    assert_eq!(successful(run(&library, &["export"], b"")), original);

    let apply = successful(run(&library, &["import", "--apply"], archive.as_bytes()));
    let apply: serde_json::Value = serde_json::from_slice(&apply).unwrap();
    assert_eq!(apply["history"]["trash"], 1);
    assert_eq!(apply["history"]["pinned"], 1);
    let backup = Path::new(apply["history"]["backup"].as_str().unwrap());
    assert_eq!(
        successful(run(backup.parent().unwrap(), &["export"], b"")),
        original
    );

    let retry = successful(run(&library, &["import", "--apply"], archive.as_bytes()));
    let retry: serde_json::Value = serde_json::from_slice(&retry).unwrap();
    assert_eq!(retry["history"]["existing_clips"], 2);
    assert!(retry["history"]["backup"].is_null());

    let imported = successful(run(&library, &["export"], b""));
    let archive_file = temp.path().join("history.jsonl");
    let archive_path = archive_file.to_str().unwrap();
    successful(run(&library, &["export", "--output", archive_path], b""));
    assert_eq!(std::fs::read(&archive_file).unwrap(), imported);
    let conflict = run(&library, &["export", "--output", archive_path], b"");
    assert_eq!(conflict.status.code(), Some(4));
    assert_eq!(std::fs::read(&archive_file).unwrap(), imported);

    let second = temp.path().join("second");
    std::fs::create_dir(&second).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&second, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    uclip_core::Storage::open(&second.join("foundation.sqlite3")).unwrap();
    successful(run(
        &second,
        &["import", "--input", archive_path, "--apply"],
        b"",
    ));
    assert_eq!(successful(run(&second, &["export"], b"")), imported);
}

#[test]
fn help_follows_locale_and_supports_explicit_overrides_without_opening_the_library() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("unused");
    for (override_locale, all, messages, lang, expected) in [
        (None, "", "zh_TW.UTF-8", "en_US", "\u{7528}\u{6cd5}"),
        (Some("system"), "en_US", "zh_CN", "zh_CN", "Usage:"),
        (Some("en"), "zh_CN", "", "", "Usage:"),
        (Some("zh-CN"), "C", "", "", "\u{7528}\u{6cd5}"),
        (None, "", "", "fr_FR", "Usage:"),
    ] {
        let mut command = cli(&library, &["--help"]);
        command
            .env_remove("UCLIP_LANG")
            .env("LC_ALL", all)
            .env("LC_MESSAGES", messages)
            .env("LANG", lang);
        if let Some(locale) = override_locale {
            command.env("UCLIP_LANG", locale);
        }
        let output = successful(command.output().unwrap());
        assert!(String::from_utf8(output).unwrap().contains(expected));
    }

    let output = successful(
        cli(&library, &["help", "sync", "remote"])
            .env("UCLIP_LANG", "zh-CN")
            .output()
            .unwrap(),
    );
    let help = String::from_utf8(output).unwrap();
    assert!(help.contains("WebDAV \u{5b57}\u{6bb5}"));
    assert!(help.contains("hostKey"));
    assert!(help.contains("google_drive") && help.contains("one_drive"));
    assert!(help.contains("google_drive_gwscli") && help.contains("folderPath"));
    assert!(help.contains("proxyUrl"));
    assert!(!help.contains("Print help") && !help.contains("Options:"));
    assert!(!library.exists());

    let en_output = successful(
        cli(&library, &["help", "sync", "remote"])
            .env("UCLIP_LANG", "en")
            .output()
            .unwrap(),
    );
    let en_help = String::from_utf8(en_output).unwrap();
    assert!(en_help.contains("google_drive") && en_help.contains("one_drive"));
    assert!(en_help.contains("google_drive_gwscli") && en_help.contains("folderPath"));
    assert!(en_help.contains("proxyUrl"));
    assert!(en_help.contains("UCLIP_GOOGLE_DRIVE_TOKEN"));
    assert!(en_help.contains("UCLIP_GWSCLI_BIN"));
}

#[test]
fn localized_diagnostics_keep_exit_codes_and_history_output() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let chinese = |args: &[&str]| {
        cli(&library, args)
            .env("UCLIP_LANG", "zh-CN")
            .output()
            .unwrap()
    };
    let missing = chinese(&["list"]);
    assert_eq!(missing.status.code(), Some(3));
    assert!(missing.stdout.is_empty());
    let diagnostic = String::from_utf8(missing.stderr).unwrap();
    assert!(diagnostic.starts_with("uclip: not_found: "));
    assert!(diagnostic.contains("\u{8bb0}\u{5f55}"));

    let invalid = chinese(&["list", "--json", "--full"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(invalid.stdout.is_empty());
    let diagnostic = String::from_utf8(invalid.stderr).unwrap();
    assert!(diagnostic.starts_with("\u{9519}\u{8bef}"));
    assert!(diagnostic.contains("--json") && diagnostic.contains("--full"));

    let text = "original \u{7b14}\u{8bb0}";
    successful(run(&library, &["save"], text.as_bytes()));
    assert_eq!(
        successful(chinese(&["get", "latest", "--raw"])),
        text.as_bytes()
    );
    let arguments = ["list", "--json"];
    assert_eq!(
        successful(chinese(&arguments)),
        successful(run(&library, &arguments, b""))
    );
}

#[test]
fn commands_round_trip_text_images_and_references_in_a_private_library() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let empty = run(&library, &["list"], b"");
    assert_eq!(empty.status.code(), Some(3));
    assert!(!library.exists());

    let payload = "  \u{7b14}\u{8bb0}\nsecond line  \x1b";
    let id = String::from_utf8(successful(run(&library, &["save"], payload.as_bytes()))).unwrap();
    let id = id.trim();
    for selector in [
        vec!["get", id, "--raw"],
        vec!["get", "latest", "-r"],
        vec!["get", "--index", "0", "-r"],
    ] {
        assert_eq!(
            successful(run(&library, &selector, b"")),
            payload.as_bytes()
        );
    }
    assert_eq!(
        successful(run(&library, &["get", id], b"")),
        [payload.as_bytes(), b"\n"].concat()
    );
    let files = temp.path().join("\u{6587}\u{4ef6}.txt");
    std::fs::write(&files, b"file content").unwrap();
    let path = files.to_str().unwrap();
    let file_id = String::from_utf8(successful(run(
        &library,
        &["save", "--reference", path],
        b"",
    )))
    .unwrap();
    let reference = successful(run(&library, &["get", file_id.trim(), "--raw"], b""));
    assert_eq!(
        serde_json::from_slice::<Vec<String>>(&reference).unwrap(),
        vec![path]
    );

    let png = uclip_runtime::clipboard_native::png(1, 1, vec![22, 44, 66, 128]).unwrap();
    let image_id =
        String::from_utf8(successful(run(&library, &["save", "--image", "-"], &png))).unwrap();
    // Even when a graphics terminal is detected, a pipe must receive PNG.
    let piped = cli(&library, &["get", "--index", "0"])
        .env("UCLIP_IMAGE_PROTOCOL", "kitty")
        .output()
        .unwrap();
    assert_eq!(successful(piped), png);
    assert_eq!(
        successful(run(&library, &["get", image_id.trim(), "--raw"], b"")),
        png
    );

    let search = successful(run(&library, &["search", "SECOND", "--full"], b""));
    let record: serde_json::Value = serde_json::from_slice(&search).unwrap();
    assert_eq!(record["item"]["id"], id);
    assert_eq!(record["content"]["text"], payload);
    let syntax = run(&library, &["search", "[", "--regex"], b"");
    assert_eq!(syntax.status.code(), Some(2));
    assert!(syntax.stdout.is_empty());

    let missing = temp.path().join("missing");
    let failed = run(
        &library,
        &["save", "--file", missing.to_str().unwrap()],
        b"",
    );
    assert_eq!(failed.status.code(), Some(3));
    let all: serde_json::Value =
        serde_json::from_slice(&successful(run(&library, &["list", "--json"], b""))).unwrap();
    assert_eq!(all["total"], 3);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let collection = runtime.block_on(async {
        let core = uclip_core::CoreService::open(library.join("foundation.sqlite3"))
            .await
            .unwrap();
        let collection = core
            .create_collection(uclip_core::CreateCollection {
                name: "Notes".into(),
            })
            .await
            .unwrap();
        let policy = core.capture_policy().await.unwrap();
        core.update_capture_policy(uclip_core::UpdateCapturePolicy {
            short_text_filter: None,
            enabled: false,
            exclude_pattern: "^excluded fixture$".into(),
            max_items: policy.max_items,
            expected_revision: policy.revision,
        })
        .await
        .unwrap();
        core.shutdown().await.unwrap();
        collection
    });
    let excluded = run(&library, &["save", "excluded fixture"], b"");
    assert_eq!(excluded.status.code(), Some(1));
    assert_eq!(excluded.stderr, b"uclip: excluded\n");
    successful(run(
        &library,
        &["save", "a classified note", "--collection", "Notes"],
        b"",
    ));
    for selector in [collection.name.as_str(), collection.id.as_str()] {
        assert_eq!(
            successful(run(
                &library,
                &["get", "latest", "--collection", selector, "--raw"],
                b""
            )),
            b"a classified note"
        );
    }

    for shell in ["bash", "zsh"] {
        let result = successful(run(&missing, &["completion", shell], b""));
        assert!(!result.is_empty());
        assert!(!missing.exists());
    }
}

#[test]
fn list_shows_get_positions_and_content_modification_times() {
    use uclip_core::{ClipVersion, EditClip, EditableContent, Storage};

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["save", "unclassified"], b""));
    let archive = concat!(
        "{\"type\":\"header\",\"version\":1}\n",
        "{\"type\":\"collection\",\"id\":\"10000000-0000-4000-8000-000000000000\",\"name\":\"Notes\"}\n",
        "{\"type\":\"clip\",\"id\":\"20000000-0000-4000-8000-000000000000\",",
        "\"collection\":\"10000000-0000-4000-8000-000000000000\",\"captured_at\":1767225600123,",
        "\"last_used_at\":1767225609999,\"pinned\":true,\"kind\":\"text\",\"content\":\"Pinned\"}\n",
        "{\"type\":\"clip\",\"id\":\"30000000-0000-4000-8000-000000000000\",",
        "\"collection\":\"10000000-0000-4000-8000-000000000000\",\"captured_at\":1767225600456,",
        "\"kind\":\"text\",\"content\":\"Regular\"}\n",
        "{\"type\":\"end\"}\n",
    );
    successful(run(&library, &["import", "--apply"], archive.as_bytes()));

    let listing = ["list", "--collection", "Notes"];
    assert_eq!(
        successful(run(&library, &listing, b"")),
        concat!(
            "1\t2026-01-01T00:00:00.123Z\t20000000-0000-4000-8000-000000000000\ttext\t\"Pinned\"\n",
            "2\t2026-01-01T00:00:00.456Z\t30000000-0000-4000-8000-000000000000\ttext\t\"Regular\"\n",
        )
        .as_bytes()
    );
    assert_eq!(
        successful(run(
            &library,
            &["get", "--collection", "Notes", "--position", "2", "--raw"],
            b""
        )),
        b"Regular"
    );

    let id = "20000000-0000-4000-8000-000000000000";
    Storage::open(&library.join("foundation.sqlite3"))
        .unwrap()
        .edit_clip(EditClip {
            clip: ClipVersion {
                id: id.into(),
                expected_revision: "0".into(),
            },
            content: EditableContent::Text("Edited".into()),
        })
        .unwrap();
    let updated = String::from_utf8(successful(run(&library, &listing, b""))).unwrap();
    let first: Vec<_> = updated.lines().next().unwrap().split('\t').collect();
    assert_eq!(first[0], "1");
    assert_eq!(first[2..], [id, "text", "\"Edited\""]);
    let modified = chrono::DateTime::parse_from_rfc3339(first[1]).unwrap();
    assert_ne!(modified.timestamp_millis(), 1767225600123);
}

#[test]
fn delete_moves_the_selected_record_to_trash_without_removing_its_file() {
    use uclip_core::{ChangeClipDeletion, ChangeClipPin, HistoryQuery, Storage};

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let missing_id = "00000000-0000-4000-8000-000000000000";
    assert_eq!(
        run(&library, &["delete", "latest"], b"").status.code(),
        Some(2)
    );
    assert_eq!(
        run(&library, &["delete", missing_id], b"").status.code(),
        Some(3)
    );
    assert!(!library.exists());

    let keeper = successful(run(&library, &["save", "keep me"], b""));
    let keeper = std::str::from_utf8(&keeper).unwrap().trim();
    let source = temp.path().join("reference.txt");
    std::fs::write(&source, b"file contents").unwrap();
    let stored = successful(run(
        &library,
        &["save", "--reference", source.to_str().unwrap()],
        b"",
    ));
    let id = std::str::from_utf8(&stored).unwrap().trim();
    let db = library.join("foundation.sqlite3");
    Storage::open(&db)
        .unwrap()
        .change_clip_pin(ChangeClipPin {
            id: id.into(),
            expected_revision: "0".into(),
            pinned: true,
        })
        .unwrap();

    assert!(successful(run(&library, &["delete", &id.to_uppercase()], b"")).is_empty());
    assert_eq!(run(&library, &["get", id], b"").status.code(), Some(3));
    assert_eq!(run(&library, &["delete", id], b"").status.code(), Some(4));
    assert_eq!(
        successful(run(&library, &["get", keeper, "--raw"], b"")),
        b"keep me"
    );
    assert_eq!(std::fs::read(&source).unwrap(), b"file contents");

    let mut storage = Storage::open(&db).unwrap();
    let trash = storage
        .history_window(
            HistoryQuery {
                query: String::new(),
                regex: false,
                kind: None,
                pinned_only: false,
                collection_id: None,
                offset: 0,
                expected_revision: None,
            },
            true,
            None,
        )
        .unwrap();
    assert_eq!(trash.total, 1);
    assert_eq!(trash.items[0].id, id);
    assert!(trash.items[0].pinned);
    assert_eq!(trash.items[0].revision, "2");
    storage
        .change_clip_deletion(ChangeClipDeletion {
            id: id.into(),
            expected_revision: trash.items[0].revision.clone(),
            deleted: false,
        })
        .unwrap();
    let restored = successful(run(&library, &["get", id, "--raw"], b""));
    let paths: Vec<String> = serde_json::from_slice(&restored).unwrap();
    assert_eq!(paths, [source.to_str().unwrap()]);
}

#[test]
fn an_exact_collection_id_takes_precedence_over_an_older_collection_name() {
    use uclip_core::{CoreService, CreateCollection, RenameCollection};

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["save", "initial record"], b""));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let target = runtime.block_on(async {
        let core = CoreService::open(library.join("foundation.sqlite3"))
            .await
            .unwrap();
        let first = core
            .create_collection(CreateCollection {
                name: "First".into(),
            })
            .await
            .unwrap();
        let target = core
            .create_collection(CreateCollection {
                name: "Target".into(),
            })
            .await
            .unwrap();
        core.rename_collection(RenameCollection {
            id: first.id,
            name: target.id.clone(),
            expected_revision: first.revision,
        })
        .await
        .unwrap();
        core.shutdown().await.unwrap();
        target
    });
    successful(run(
        &library,
        &["save", "target record", "--collection", &target.id],
        b"",
    ));
    assert_eq!(
        successful(run(
            &library,
            &["get", "--collection", &target.name, "--raw"],
            b""
        )),
        b"target record"
    );
}

#[test]
fn full_history_uses_one_snapshot_while_the_output_pipe_is_blocked() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["save", "first fixture"], b""));
    let large = "x".repeat(256 * 1024);
    successful(run(&library, &["save"], large.as_bytes()));

    let mut exporter = cli(&library, &["list", "--full"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The first record is larger than the pipe buffer and keeps the writer
    // blocked while another process changes the history revision.
    let mut first_byte = [0];
    exporter
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut first_byte)
        .unwrap();
    let concurrent_save = run(&library, &["save", "concurrent fixture"], b"");
    let output = successful(exporter.wait_with_output().unwrap());
    successful(concurrent_save);

    let output = [first_byte.as_slice(), &output].concat();
    let items = serde_json::Deserializer::from_slice(&output)
        .into_iter::<serde_json::Value>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["content"]["text"], large);
    assert_eq!(items[1]["content"]["text"], "first fixture");
}

#[test]
fn ordinary_join_keeps_the_current_group_and_rejects_lan_before_discovery() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["sync", "create"], b""));
    let before = successful(run(&library, &["sync", "status"], b""));
    let status: serde_json::Value = serde_json::from_slice(&before).unwrap();
    assert!(status["groupId"].as_str().is_some_and(|id| id.len() == 14));
    assert!(!String::from_utf8_lossy(&before).contains("uclip1-"));
    let rejected = run(&library, &["sync", "join"], b"12345678");
    assert_eq!(rejected.status.code(), Some(4));
    assert_eq!(successful(run(&library, &["sync", "status"], b"")), before);
}

#[test]
fn configures_remote_transport_offline_and_keeps_the_secret_out_of_status() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    successful(run(&library, &["sync", "create"], b""));
    let config = br#"{"kind":"webdav","url":"https://uclip-fixture.invalid/","username":"fixture","password":"fixture-secret"}"#;
    let result = successful(run(&library, &["sync", "remote"], config));
    let result = std::str::from_utf8(&result).unwrap();
    assert!(result.contains("uclip-fixture.invalid"));
    assert!(!result.contains("fixture-secret"));
    // Invalid cloud proxy URLs and gwscli paths are rejected without altering the active WebDAV profile.
    let bad_proxy = br#"{"kind":"google_drive","accessToken":"fake-tok","proxyUrl":"http://user:pass@127.0.0.1:8080/path"}"#;
    let rejected = run(&library, &["sync", "remote"], bad_proxy);
    assert_eq!(rejected.status.code(), Some(2));
    let bad_gws_path = br#"{"kind":"google_drive_gwscli","folderPath":"../escape"}"#;
    let rejected_gws = run(&library, &["sync", "remote"], bad_gws_path);
    assert_eq!(rejected_gws.status.code(), Some(2));
    let still_webdav = successful(run(&library, &["sync", "status"], b""));
    assert!(std::str::from_utf8(&still_webdav)
        .unwrap()
        .contains("uclip-fixture.invalid"));
    let disabled = successful(run(&library, &["sync", "lan", "false"], b""));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&disabled).unwrap()["lanEnabled"],
        false
    );
    successful(run(&library, &["sync", "clear-remote"], b""));
    let refused = run(&library, &["serve"], b"");
    assert_eq!(refused.status.code(), Some(2));
    assert!(refused.stdout.is_empty());
}

#[cfg(unix)]
#[test]
fn gwscli_sync_remote_configures_and_persists_relative_path() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let fake_gws = temp.path().join("fake-gwscli");
    let script = r#"#!/bin/sh
if [ "$1" = "version" ]; then
  echo "gwscli version 1.0.6.1026726559"
  exit 0
fi
if [ "$1" = "auth" ] && [ "$2" = "status" ]; then
  echo "Logged in as: cli-user@example.com"
  exit 0
fi
folder() {
  printf '{"id":"%s","parentId":"%s","title":"%s","mimeType":"application/vnd.google-apps.folder"}' "$1" "$2" "$3"
}
if [ "$1" = "drive" ]; then
  case "$2" in
    search_files)
      case "$4" in
        "parentId = 'root' and title = 'Apps'"*) result=$(folder apps root Apps) ;;
        "parentId = 'apps' and title = 'UClip CLI'"*) result=$(folder leaf apps 'UClip CLI') ;;
        "parentId = 'leaf' and title = '"*) title=${4#*title = \'}; title=${title%%\'*}; result=$(folder group leaf "$title") ;;
        "parentId = 'group' and title = 'objects'"*) result=$(folder objects group objects) ;;
        "parentId = 'group' and title = 'manifests'"*) result=$(folder manifests group manifests) ;;
        *) result= ;;
      esac
      printf '{"files":[%s]}\n' "$result"
      exit 0 ;;
    get_file_metadata)
      case "$4" in
        leaf) folder leaf apps 'UClip CLI' ;;
        group) folder group leaf group ;;
        objects|manifests) folder "$4" group "$4" ;;
        probe-objects|probe-manifests) printf '{"id":"%s","parentId":"%s"}' "$4" "${4#probe-}" ;;
        *) exit 1 ;;
      esac
      exit 0 ;;
    create_file)
      for path do :; done
      size=$(wc -c < "$path" | tr -d '[:space:]')
      printf '{"id":"probe-%s","parentId":"%s","title":"%s","fileSize":"%s"}\n' "$6" "$6" "$4" "$size"
      exit 0 ;;
    trash_file) echo '{}'; exit 0 ;;
  esac
fi
echo "unexpected command: $*" >&2
exit 1
"#;
    std::fs::write(&fake_gws, script).unwrap();
    std::fs::set_permissions(&fake_gws, std::fs::Permissions::from_mode(0o755)).unwrap();

    successful(run(&library, &["sync", "create"], b""));
    let config = br#"{"kind":"google_drive_gwscli","folderPath":"/Apps/UClip CLI/"}"#;
    let mut cmd = cli(&library, &["sync", "remote"]);
    cmd.env("UCLIP_GWSCLI_BIN", &fake_gws)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(config).unwrap();
    let out = successful(child.wait_with_output().unwrap());
    let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(json["remote"]["kind"], "google_drive_gwscli");
    assert_eq!(json["remote"]["accountId"], "cli-user@example.com");
    assert_eq!(json["remote"]["folderPath"], "Apps/UClip CLI");

    let status_out = successful(run(&library, &["sync", "status"], b""));
    let status_json: serde_json::Value = serde_json::from_slice(&status_out).unwrap();
    assert_eq!(status_json["remote"]["kind"], "google_drive_gwscli");
    assert_eq!(status_json["remote"]["folderPath"], "Apps/UClip CLI");
}

#[cfg(unix)]
mod lan {
    use super::*;
    use std::{
        fs::File,
        process::Child,
        thread,
        time::{Duration, Instant},
    };

    struct Server(Child);

    impl Server {
        fn start(directory: &Path, log: &Path) -> Self {
            Self(
                cli(directory, &["serve"])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(File::create(log).unwrap())
                    .spawn()
                    .unwrap(),
            )
        }

        fn stop(&mut self) {
            let signaled = Command::new("kill")
                .args(["-TERM", &self.0.id().to_string()])
                .status()
                .unwrap();
            assert!(signaled.success());
            wait_for(|| self.0.try_wait().unwrap().is_some());
            assert!(self.0.wait().unwrap().success());
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(25);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "the headless services did not converge"
            );
            thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    #[ignore = "requires local IPv4 multicast"]
    fn headless_profiles_sync_lock_and_restart_without_a_display() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("one");
        let b = temp.path().join("two");
        successful(run(&a, &["sync", "create"], b""));
        let code = successful(run(&a, &["sync", "code"], b""));
        successful(run(&b, &["sync", "join"], &code));
        let first = successful(run(&a, &["save", "from A"], b""));
        let second = successful(run(&b, &["save", "from B"], b""));
        let a_id = std::str::from_utf8(&first).unwrap().trim();
        let b_id = std::str::from_utf8(&second).unwrap().trim();

        let a_log = temp.path().join("one.log");
        let b_log = temp.path().join("two.log");
        let mut server = Server::start(&a, &a_log);
        wait_for(|| std::fs::read_to_string(&a_log).is_ok_and(|log| log.contains("LAN Host")));
        let duplicate = run(&a, &["serve"], b"");
        assert_eq!(duplicate.status.code(), Some(4));
        let blocked = run(&a, &["sync", "lan", "false"], b"");
        assert_eq!(blocked.status.code(), Some(4));

        let mut peer = Server::start(&b, &b_log);
        wait_for(|| {
            run(&b, &["get", a_id, "--raw"], b"").stdout == b"from A"
                && run(&a, &["get", b_id, "--raw"], b"").stdout == b"from B"
        });
        assert!(!std::fs::read(&a_log)
            .unwrap()
            .windows(code.len() - 1)
            .any(|bytes| bytes == &code[..code.len() - 1]));
        server.stop();
        let mut server = Server::start(&a, &a_log);
        wait_for(|| {
            std::fs::read_to_string(&a_log)
                .is_ok_and(|log| log.contains("synchronization service started"))
        });
        assert_eq!(successful(run(&a, &["get", b_id, "--raw"], b"")), b"from B");
        server.stop();
        peer.stop();
    }
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires an isolated X11 display"]
fn x11_copy_outlives_the_cli_without_saving_history() {
    use uclip_core::ClipPayload;
    use uclip_runtime::clipboard::{self, Context, CLI_MARKER};
    use uclip_runtime::clipboard_x11::Reader;

    assert_eq!(std::env::var("UCLIP_FIXTURE_DISPLAY").as_deref(), Ok("1"));
    assert!(!matches!(
        std::env::var("DISPLAY").as_deref(),
        Err(_) | Ok(":0" | ":0.0")
    ));
    let directory = tempfile::tempdir().unwrap();
    let reader = Reader::new().unwrap();
    let result = Command::new(UCLIP)
        .args(["--data-dir"])
        .arg(directory.path())
        .args(["copy", "clipboard from a short-lived process"])
        .output()
        .unwrap();
    assert!(successful(result).is_empty());
    let formats = reader.formats().unwrap();
    assert!(formats.iter().any(|name| name == CLI_MARKER));
    assert_eq!(
        reader.payload(&formats).unwrap(),
        Some(ClipPayload::Text(
            "clipboard from a short-lived process".into()
        ))
    );
    assert!(!directory.path().join("foundation.sqlite3").exists());
    // Take ownership and release the short-lived CLI publisher.
    let context = Context::new().unwrap();
    clipboard::write(
        &context,
        ClipPayload::Text("replacement".into()),
        CLI_MARKER,
        b"test",
    )
    .unwrap();
}

#[test]
fn interactive_help_alias_and_non_tty_errors_preserve_cli_contract() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("unused");

    let no_args = Command::new(UCLIP)
        .env("UCLIP_LANG", "en")
        .output()
        .unwrap();
    assert_eq!(no_args.status.code(), Some(2));
    assert!(no_args.stdout.is_empty());

    for (lang, alias, diagnostic) in [
        (
            "en",
            "[alias: i]",
            "requires stdin and stderr to be terminals",
        ),
        ("zh-CN", "[别名：i]", "交互模式要求"),
    ] {
        let localized = |args: &[&str]| {
            cli(&library, args)
                .env("UCLIP_LANG", lang)
                .output()
                .unwrap()
        };
        let help = |args: &[&str]| String::from_utf8(successful(localized(args))).unwrap();
        let root_help = help(&["--help"]);
        assert!(root_help.contains("interactive") && root_help.contains(alias));
        assert!(root_help.contains("shell"));

        let sub_help = help(&["interactive", "--help"]);
        assert_eq!(sub_help, help(&["i", "--help"]));
        for keyword in [
            "--collection",
            "--regex",
            "--print-id",
            "--print-text",
            "--vi",
            "--no-vi",
            "gg/G",
            "Ngg",
            "Nj/Nk",
            "yy",
            "PgUp/PgDn",
            "Tab",
            "Enter",
            "Esc",
            "F1",
            "?",
            "source <(command uclip shell zsh)",
        ] {
            assert!(sub_help.contains(keyword), "missing {keyword} in {lang}");
        }
        let shell_help = help(&["shell", "--help"]);
        assert!(shell_help.contains("source <(command uclip shell zsh)"));
        assert!(shell_help.contains("command uclip i"));

        for flag in ["--print-id", "--print-text"] {
            let output = localized(&["i", flag]);
            assert_eq!(output.status.code(), Some(2));
            assert!(output.stdout.is_empty());
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert!(stderr.contains(diagnostic) && stderr.contains("uclip: invalid_input"));
        }
        for flags in [["--vi", "--no-vi"], ["--print-id", "--print-text"]] {
            let conflict = localized(&["i", flags[0], flags[1]]);
            assert_eq!(conflict.status.code(), Some(2));
            assert!(!String::from_utf8_lossy(&conflict.stderr).contains(diagnostic));
        }
    }

    assert!(!successful(run(&library, &["shell", "zsh"], b"")).is_empty());
    for shell in ["bash", "zsh"] {
        let completion =
            String::from_utf8(successful(run(&library, &["completion", shell], b""))).unwrap();
        assert!(completion.contains("interactive"));
        assert!(completion.contains("shell"));
        assert!(completion.contains("print-text"));
    }
    assert!(!library.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn image_get_on_a_terminal_previews_unless_raw() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let png =
        uclip_runtime::clipboard_native::png(1, 2, vec![10, 20, 30, 255, 40, 50, 60, 255]).unwrap();
    successful(run(&library, &["save", "--image", "-"], &png));

    // Suppress script's echoed EOF and the PTY's newline translation.
    let on_tty = |flags: &str| {
        Command::new("script")
            .args([
                "-E",
                "never",
                "-qec",
                &format!("stty raw rows 8 cols 24 && exec \"$UCLIP_BIN\" get {flags}"),
                "/dev/null",
            ])
            .env("UCLIP_BIN", UCLIP)
            .env("UCLIP_DATA_DIR", &library)
            .env("UCLIP_IMAGE_PROTOCOL", "ansi")
            .env("SHELL", "/bin/sh")
            .output()
    };
    let result = match on_tty("latest") {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        other => successful(other.unwrap()),
    };
    let preview = String::from_utf8(result).unwrap();
    assert!(preview.contains("\x1b[38;2;") && preview.contains('▀'));
    assert_eq!(successful(on_tty("--position 1 --raw").unwrap()), png);
}

#[cfg(target_os = "linux")]
#[test]
fn active_image_probe_uses_the_rendering_tty_and_preserves_picker_keys() {
    use std::io::{BufReader, ErrorKind};

    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let png = uclip_runtime::clipboard_native::png(1, 1, vec![50, 100, 200, 255]).unwrap();
    let id = successful(run(&library, &["save", "--image", "-"], &png));
    let output = temp.path().join("selection");

    // script supplies a controlling terminal. Keep the picker's stdout
    // separate so any probe or frame accidentally written there fails.
    for (command, respond, expected) in [
        ("get latest", false, 0),
        ("get latest", true, 1),
        ("i --print-id > \"$SELECTION\"", true, 2),
    ] {
        let script = format!(
            "stty rows 20 cols 100; saved=$(stty -g); \
             timeout --foreground 6 \"$UCLIP_BIN\" {command} && test \"$(stty -g)\" = \"$saved\""
        );
        let child = Command::new("script")
            .args(["-E", "never", "-qefc", &script, "/dev/null"])
            .env("SHELL", "/bin/sh")
            .env("UCLIP_BIN", UCLIP)
            .env("SELECTION", &output)
            .env("UCLIP_DATA_DIR", &library)
            .env("TERM", "xterm-256color")
            .env("TERM_PROGRAM", "vscode")
            .env_remove("UCLIP_IMAGE_PROTOCOL")
            .env_remove("TMUX")
            .env_remove("STY")
            .env_remove("ZELLIJ")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn();
        let mut child = match child {
            Err(e) if e.kind() == ErrorKind::NotFound => return,
            other => other.unwrap(),
        };
        let mut input = child.stdin.take().unwrap();
        let mut screen = Vec::new();
        let mut frames = 0;
        for byte in BufReader::new(child.stdout.take().unwrap()).bytes() {
            screen.push(byte.unwrap());
            if respond && screen.ends_with(b"\x1b[c") {
                input.write_all(b"\x1b_Gi=31;").unwrap();
                input
                    .write_all(b"OK\x1b\\\x1b[6;24;12t\x1b[?62;4c")
                    .unwrap();
            }
            if screen.ends_with(b"\x1b_Ga=T,") {
                frames += 1;
                if command.starts_with('i') {
                    input
                        .write_all(if frames == 1 { b"v" } else { b"\r" })
                        .unwrap();
                }
            }
        }
        assert!(child.wait().unwrap().success());
        let screen = String::from_utf8(screen).unwrap();
        assert_eq!(screen.matches("a=q,").count(), 1);
        assert_eq!(frames, expected);
        assert!(!screen.contains("Gi=31;OK"));
        assert_eq!(screen.contains('▀'), !respond);
    }
    assert_eq!(std::fs::read(output).unwrap(), id);
}

#[cfg(unix)]
#[test]
fn zsh_picker_returns_an_editable_line_without_executing_it() {
    let temp = tempfile::tempdir().unwrap();
    let library = temp.path().join("profile");
    let body = "  echo '中文' $(touch executed) \\n\n\n";
    successful(run(&library, &["save"], body.as_bytes()));
    let file = temp.path().join("doc.txt");
    std::fs::write(&file, b"content").unwrap();
    successful(run(
        &library,
        &["save", "--reference", file.to_str().unwrap()],
        b"",
    ));
    let png = uclip_runtime::clipboard_native::png(1, 1, vec![1, 2, 3, 255]).unwrap();
    successful(run(&library, &["save", "--image", "-"], &png));

    // Run the generated integration and the real picker under Zsh's own PTY.
    // Capture the next editable line before accepting any more input.
    let probe = r#"
        set -eu
        zmodload zsh/zpty || exit 77
        path=("$1" $path)
        export TERM=xterm-256color
        zpty -b picker zsh -f -i
        trap 'zpty -d picker' EXIT
        zpty -w picker 'stty rows 30 cols 100; setopt nounset; source <(command uclip shell zsh)'
        # Capture the line after each real Tab without executing the command.
        zpty -w picker 'capture() { print -r -- "$BUFFER" >>completed; BUFFER=""; }; zle -N capture; bindkey "^G" capture'
        zpty -w -n picker $'uclip inter\t\x07uclip i --no-v\t\x07uclip sync sta\t\x07uclip completion z\t\x07'
        zpty -w picker 'uclip i --print-text; print -r -- $? >raw-status'
        zpty -w picker 'zle-line-init() { print -rn -- "$BUFFER" >buffer; BUFFER=""; : >done; }; zle -N zle-line-init; uclip i'
        screen=''
        until [[ -f done ]]; do
            (( SECONDS < 10 )) || { print -ru2 -- "${(V)screen}"; exit 1; }
            if zpty -r picker chunk; then
                screen+=$chunk
                if [[ $screen == *'Vi [NORMAL]'*'[image]'*'[files]'*'[text]'* ]]; then
                    zpty -w -n picker $'/echo\r'
                    screen=''
                fi
            else
                sleep 0.02
            fi
        done
    "#;
    let result = Command::new("zsh")
        .args(["-f", "-c", probe, "zsh"])
        .arg(Path::new(UCLIP).parent().unwrap())
        .current_dir(temp.path())
        .env("HOME", temp.path())
        .env("UCLIP_DATA_DIR", &library)
        .env("UCLIP_LANG", "en")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output();
    match result {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Ok(out) if out.status.code() == Some(77) => return,
        output => successful(output.unwrap()),
    };
    assert_eq!(
        std::fs::read_to_string(temp.path().join("completed"))
            .unwrap()
            .lines()
            .map(str::trim_end)
            .collect::<Vec<_>>(),
        [
            "uclip interactive",
            "uclip i --no-vi",
            "uclip sync status",
            "uclip completion zsh"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(temp.path().join("raw-status")).unwrap(),
        "2\n"
    );
    assert!(!temp.path().join("executed").exists());
    assert_eq!(
        std::fs::read_to_string(temp.path().join("buffer")).unwrap(),
        body
    );
}
