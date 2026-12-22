use std::{
    collections::HashMap,
    fs,
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use tempfile::TempDir;
use uclip_core::{
    AppError, ClipPayload, CoreService, ErrorCode, SyncArchiveState, SyncGwsTarget,
    SyncRemoteInput, SyncRemoteSettings, UpdateSync,
};

use super::{
    archive::{Archive, ArchiveCache, ArchiveStore, Area},
    credentials::testing::MemoryCredentialStore,
    gws_drive::{GwsDrive, GwsOutput, GwsRunner, GwsSessionCache},
    transport::{block, reconcile},
    CloudConnector, SyncService,
};

const FOLDER_MIME: &str = "application/vnd.google-apps.folder";

#[derive(Clone)]
struct MockNode {
    id: String,
    parent_id: String,
    title: String,
    mime_type: String,
    data: Vec<u8>,
    etag: String,
    created_time: String,
    trashed: bool,
    can_add_children: Option<bool>,
    shared_drive_id: Option<String>,
}

#[derive(Clone, Default)]
struct MockGwsFaults {
    version_stdout: Option<String>,
    auth_status_stdout: Option<String>,
    auth_status_exit: Option<i32>,
    profile_email: Option<String>,
    profile_error: Option<String>,
    next_create_unknown_after_write: bool,
    omit_file_size_on_create: bool,
    omit_file_size_on_metadata: bool,
    omit_file_size_on_search: bool,
    next_search_error: Option<String>,
    duplicate_page_item: bool,
    loop_page_token: bool,
    page_size_override: Option<usize>,
    fail_all_drive_with: Option<String>,
    deny_manifest_probe: bool,
    trash_error: Option<String>,
}

struct MockGwsState {
    next_id: usize,
    next_etag: usize,
    nodes: HashMap<String, MockNode>,
    calls: Vec<(Vec<String>, Option<String>)>,
    faults: MockGwsFaults,
}

impl MockGwsState {
    fn new(email: &str) -> Self {
        Self {
            next_id: 1,
            next_etag: 1,
            nodes: HashMap::new(),
            calls: Vec::new(),
            faults: MockGwsFaults {
                version_stdout: Some("gwscli version 1.0.6.1026726559\n".into()),
                auth_status_stdout: Some(format!("Logged in as: {email}\nScopes: drive.file\n")),
                profile_email: Some(email.into()),
                ..MockGwsFaults::default()
            },
        }
    }

    fn alloc_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}-{}", self.next_id);
        self.next_id += 1;
        id
    }

    fn alloc_etag(&mut self) -> String {
        let etag = format!("etag-{}", self.next_etag);
        self.next_etag += 1;
        etag
    }

    fn add_folder(&mut self, parent_id: &str, title: &str, created_time: &str) -> String {
        let id = self.alloc_id("dir");
        let etag = self.alloc_etag();
        self.nodes.insert(
            id.clone(),
            MockNode {
                id: id.clone(),
                parent_id: parent_id.to_owned(),
                title: title.to_owned(),
                mime_type: FOLDER_MIME.into(),
                data: Vec::new(),
                etag,
                created_time: created_time.to_owned(),
                trashed: false,
                can_add_children: Some(true),
                shared_drive_id: None,
            },
        );
        id
    }

    fn add_file(&mut self, parent_id: &str, title: &str, data: Vec<u8>) -> String {
        let id = self.alloc_id("file");
        let etag = self.alloc_etag();
        self.nodes.insert(
            id.clone(),
            MockNode {
                id: id.clone(),
                parent_id: parent_id.to_owned(),
                title: title.to_owned(),
                mime_type: "application/octet-stream".into(),
                data,
                etag,
                created_time: "2026-12-08T00:00:00Z".into(),
                trashed: false,
                can_add_children: None,
                shared_drive_id: None,
            },
        );
        id
    }

    fn node_json(&self, node: &MockNode, omit_size: bool) -> serde_json::Value {
        let mut obj = serde_json::Map::new();
        obj.insert("id".into(), serde_json::Value::String(node.id.clone()));
        obj.insert(
            "title".into(),
            serde_json::Value::String(node.title.clone()),
        );
        obj.insert(
            "mimeType".into(),
            serde_json::Value::String(node.mime_type.clone()),
        );
        if node.parent_id != "root" {
            obj.insert(
                "parentId".into(),
                serde_json::Value::String(node.parent_id.clone()),
            );
        } else {
            // Simulate Drive returning real root ID instead of literal "root".
            obj.insert(
                "parentId".into(),
                serde_json::Value::String("0AMyDriveRootRealId".into()),
            );
        }
        obj.insert("etag".into(), serde_json::Value::String(node.etag.clone()));
        obj.insert(
            "createdTime".into(),
            serde_json::Value::String(node.created_time.clone()),
        );
        obj.insert("trashed".into(), serde_json::Value::Bool(node.trashed));
        if node.mime_type != FOLDER_MIME && !omit_size {
            obj.insert(
                "fileSize".into(),
                serde_json::Value::String(node.data.len().to_string()),
            );
        }
        if let Some(can_add) = node.can_add_children {
            obj.insert(
                "capabilities".into(),
                serde_json::json!({ "canAddChildren": can_add }),
            );
        }
        if let Some(sd) = &node.shared_drive_id {
            obj.insert(
                "sharedDriveId".into(),
                serde_json::Value::String(sd.clone()),
            );
        }
        serde_json::Value::Object(obj)
    }
}

struct MockGwsRunner {
    state: Arc<Mutex<MockGwsState>>,
    temp_dir: TempDir,
    call_count: AtomicUsize,
}

impl MockGwsRunner {
    fn new(email: &str) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new(MockGwsState::new(email))),
            temp_dir: TempDir::new().unwrap(),
            call_count: AtomicUsize::new(0),
        })
    }

    fn calls(&self) -> Vec<(Vec<String>, Option<String>)> {
        self.state.lock().unwrap().calls.clone()
    }

    fn clear_calls(&self) {
        self.state.lock().unwrap().calls.clear();
        self.call_count.store(0, Ordering::Release);
    }

    fn count(&self) -> usize {
        self.call_count.load(Ordering::Acquire)
    }
}

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find_map(|pair| (pair[0] == flag).then_some(pair[1].as_str()))
}

fn parse_query_eq(query: &str, key: &str) -> Option<String> {
    let needle = format!("{key} = '");
    let start = query.find(&needle)? + needle.len();
    let rest = &query[start..];
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                out.push(escaped);
            }
        } else if ch == '\'' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

impl GwsRunner for MockGwsRunner {
    fn run(
        &self,
        args: &[String],
        proxy_url: Option<&str>,
        _timeout: Duration,
        stop: Option<&AtomicBool>,
    ) -> Result<GwsOutput, AppError> {
        if stop.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return Err(AppError::new(ErrorCode::SyncConnection));
        }
        self.call_count.fetch_add(1, Ordering::AcqRel);
        let mut state = self.state.lock().unwrap();
        state
            .calls
            .push((args.to_vec(), proxy_url.map(str::to_owned)));

        match args.first().map(String::as_str) {
            Some("version") => {
                let stdout = state
                    .faults
                    .version_stdout
                    .clone()
                    .unwrap_or_else(|| "gwscli version 1.0.6.1026726559\n".into());
                return Ok(GwsOutput {
                    status: Some(0),
                    stdout: stdout.into_bytes(),
                    stderr: Vec::new(),
                });
            }
            Some("auth") if args.get(1).map(String::as_str) == Some("status") => {
                let exit = state.faults.auth_status_exit.unwrap_or(0);
                let stdout = state.faults.auth_status_stdout.clone().unwrap_or_default();
                return Ok(GwsOutput {
                    status: Some(exit),
                    stdout: stdout.into_bytes(),
                    stderr: Vec::new(),
                });
            }
            Some("people") if args.get(1).map(String::as_str) == Some("get_user_profile") => {
                if let Some(err) = state.faults.profile_error.clone() {
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: err.into_bytes(),
                    });
                }
                let email = state.faults.profile_email.clone().unwrap_or_default();
                let body = serde_json::json!({
                    "emailAddress": email,
                    "name": "Test User",
                });
                return Ok(GwsOutput {
                    status: Some(0),
                    stdout: serde_json::to_vec(&body).unwrap(),
                    stderr: Vec::new(),
                });
            }
            Some("drive") => {
                if let Some(err) = state.faults.fail_all_drive_with.clone() {
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: err.into_bytes(),
                    });
                }
            }
            _ => {
                return Ok(GwsOutput {
                    status: Some(1),
                    stdout: Vec::new(),
                    stderr: b"unknown command".to_vec(),
                });
            }
        }

        match args.get(1).map(String::as_str) {
            Some("search_files") => {
                if let Some(err) = state.faults.next_search_error.take() {
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: err.into_bytes(),
                    });
                }
                let query = flag_value(args, "--query").unwrap_or("");
                let parent_filter = parse_query_eq(query, "parentId");
                let title_filter = parse_query_eq(query, "title");
                let mime_filter = parse_query_eq(query, "mimeType");
                let exclude_trashed = query.contains("trashed = false");
                let mut matches: Vec<MockNode> = state
                    .nodes
                    .values()
                    .filter(|node| {
                        if exclude_trashed && node.trashed {
                            return false;
                        }
                        if let Some(parent) = &parent_filter {
                            if &node.parent_id != parent {
                                return false;
                            }
                        }
                        if let Some(title) = &title_filter {
                            if &node.title != title {
                                return false;
                            }
                        }
                        if let Some(mime) = &mime_filter {
                            if &node.mime_type != mime {
                                return false;
                            }
                        }
                        true
                    })
                    .cloned()
                    .collect();
                matches.sort_by(|a, b| a.id.cmp(&b.id));

                let page_size = state
                    .faults
                    .page_size_override
                    .unwrap_or_else(|| {
                        flag_value(args, "--pageSize")
                            .and_then(|s| s.parse::<usize>().ok())
                            .unwrap_or(1000)
                    })
                    .max(1);
                let offset = flag_value(args, "--pageToken")
                    .and_then(|s| s.strip_prefix("tok-"))
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                let end = (offset + page_size).min(matches.len());
                let omit_size = state.faults.omit_file_size_on_search;
                let mut slice: Vec<_> = matches[offset.min(matches.len())..end]
                    .iter()
                    .map(|n| state.node_json(n, omit_size))
                    .collect();
                if state.faults.duplicate_page_item && offset > 0 && !matches.is_empty() {
                    slice.push(state.node_json(&matches[0], omit_size));
                }
                let next_token = if state.faults.loop_page_token && !matches.is_empty() {
                    Some("tok-0".to_owned())
                } else if end < matches.len() {
                    Some(format!("tok-{end}"))
                } else {
                    None
                };
                let mut resp = serde_json::json!({ "files": slice });
                if let Some(tok) = next_token {
                    resp["nextPageToken"] = serde_json::Value::String(tok);
                }
                Ok(GwsOutput {
                    status: Some(0),
                    stdout: serde_json::to_vec(&resp).unwrap(),
                    stderr: Vec::new(),
                })
            }
            Some("get_file_metadata") => {
                let id = flag_value(args, "--fileId").unwrap_or("");
                let omit_size = state.faults.omit_file_size_on_metadata;
                if let Some(node) = state.nodes.get(id) {
                    let json = state.node_json(node, omit_size);
                    Ok(GwsOutput {
                        status: Some(0),
                        stdout: serde_json::to_vec(&json).unwrap(),
                        stderr: Vec::new(),
                    })
                } else {
                    Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: b"404 NOT_FOUND: file not found".to_vec(),
                    })
                }
            }
            Some("create_file") => {
                let title = flag_value(args, "--title").unwrap_or("").to_owned();
                let parent_id = flag_value(args, "--parentId").unwrap_or("root").to_owned();
                let mime = flag_value(args, "--contentMimeType")
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let data = if let Some(path) = flag_value(args, "--filePath") {
                    fs::read(path).map_err(|_| AppError::new(ErrorCode::Storage))?
                } else {
                    Vec::new()
                };
                if state.faults.deny_manifest_probe && title == "uclip-write-check.idx" {
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: b"403 PERMISSION_DENIED".to_vec(),
                    });
                }
                let id = if mime == FOLDER_MIME {
                    state.add_folder(&parent_id, &title, "2026-12-08T00:00:00Z")
                } else {
                    state.add_file(&parent_id, &title, data)
                };
                if mime != FOLDER_MIME && state.faults.next_create_unknown_after_write {
                    state.faults.next_create_unknown_after_write = false;
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: b"connection reset by peer".to_vec(),
                    });
                }
                let omit_size = state.faults.omit_file_size_on_create;
                let node = state.nodes.get(&id).unwrap();
                let json = state.node_json(node, omit_size);
                Ok(GwsOutput {
                    status: Some(0),
                    stdout: serde_json::to_vec(&json).unwrap(),
                    stderr: Vec::new(),
                })
            }
            Some("download_file_content") => {
                let id = flag_value(args, "--fileId").unwrap_or("");
                let dest = flag_value(args, "--destinationPath").unwrap_or("");
                if let Some(node) = state.nodes.get(id) {
                    if node.trashed {
                        return Ok(GwsOutput {
                            status: Some(1),
                            stdout: Vec::new(),
                            stderr: b"404 NOT_FOUND".to_vec(),
                        });
                    }
                    fs::write(dest, &node.data).map_err(|_| AppError::new(ErrorCode::Storage))?;
                    Ok(GwsOutput {
                        status: Some(0),
                        stdout: b"{}".to_vec(),
                        stderr: Vec::new(),
                    })
                } else {
                    Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: b"404 NOT_FOUND".to_vec(),
                    })
                }
            }
            Some("trash_file") => {
                if let Some(err) = state.faults.trash_error.clone() {
                    return Ok(GwsOutput {
                        status: Some(1),
                        stdout: Vec::new(),
                        stderr: err.into_bytes(),
                    });
                }
                let id = flag_value(args, "--fileId").unwrap_or("");
                if let Some(node) = state.nodes.get_mut(id) {
                    node.trashed = true;
                }
                Ok(GwsOutput {
                    status: Some(0),
                    stdout: b"{}".to_vec(),
                    stderr: Vec::new(),
                })
            }
            _ => Ok(GwsOutput {
                status: Some(1),
                stdout: Vec::new(),
                stderr: b"unknown drive command".to_vec(),
            }),
        }
    }

    fn temp_dir(&self) -> &Path {
        self.temp_dir.path()
    }
}

struct MockGwsConnector {
    runner: Arc<MockGwsRunner>,
}

impl CloudConnector for MockGwsConnector {
    fn connect_google_drive(
        &self,
        _token: &str,
        _proxy_url: Option<&str>,
        _namespace: &str,
        _expected_account_id: Option<&str>,
    ) -> Result<super::google_drive::GoogleDrive, AppError> {
        Err(AppError::new(ErrorCode::SyncConnection))
    }

    fn connect_gws_drive(
        &self,
        _data_dir: &Path,
        folder_path: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
        expected_folder_id: Option<&str>,
        read_only: bool,
        require_established: bool,
        session_cache: Option<&mut GwsSessionCache>,
        stop: Option<Arc<AtomicBool>>,
    ) -> Result<GwsDrive, AppError> {
        GwsDrive::connect_with_runner(
            self.runner.clone(),
            folder_path,
            proxy_url,
            namespace,
            expected_account_id,
            expected_folder_id,
            read_only,
            require_established,
            session_cache,
            stop,
        )
    }

    fn connect_one_drive(
        &self,
        _token: &str,
        _proxy_url: Option<&str>,
        _namespace: &str,
        _expected_target: Option<(&str, &str)>,
        _read_only: bool,
        _require_established: bool,
    ) -> Result<super::one_drive::OneDrive, AppError> {
        Err(AppError::new(ErrorCode::SyncConnection))
    }
}

fn open_test_core(dir: &Path) -> CoreService {
    block(CoreService::open(dir.join("foundation.sqlite3"))).unwrap()
}

fn wait_until(timeout: Duration, mut predicate: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if predicate() {
            return true;
        }
        thread::sleep(Duration::from_millis(40));
    }
    predicate()
}

#[test]
fn gwscli_two_device_sync_roundtrip_and_session_cache() {
    let runner = MockGwsRunner::new("alice@example.com");
    let connector: Arc<dyn CloudConnector> = Arc::new(MockGwsConnector {
        runner: runner.clone(),
    });
    let creds = Arc::new(MemoryCredentialStore::new());

    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let core_a = open_test_core(dir_a.path());
    let core_b = open_test_core(dir_b.path());

    // Populate Device A with text, image, and a trashed clip.
    block(core_a.create_text("hello gwscli".into())).unwrap();
    let image = ClipPayload::Image {
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    };
    block(core_a.capture(image)).unwrap();
    let trashed_id = block(core_a.create_text("to be trashed".into())).unwrap();
    block(core_a.delete_clip(trashed_id)).unwrap();

    let svc_a = SyncService::open_for_test(
        core_a.clone(),
        dir_a.path(),
        true,
        connector.clone(),
        creds.clone(),
    )
    .unwrap();
    svc_a.update(UpdateSync::Create).unwrap();
    svc_a.update(UpdateSync::Lan { enabled: false }).unwrap();
    let code = svc_a.pairing_code().unwrap();

    // Preflight on fresh relative path: read-only must report Empty and create ZERO folders.
    let preflight = svc_a
        .test_remote(SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "  /Apps/UClip Sync/ ".into(),
            proxy_url: None,
            tested_target: None,
        })
        .unwrap();
    assert_eq!(preflight.archive_state, SyncArchiveState::Empty);
    assert_eq!(preflight.manifest_count, 0);
    assert_eq!(preflight.record_count, 0);
    assert!(!preflight.replacing_target);
    assert!(runner.state.lock().unwrap().nodes.is_empty());
    match &preflight.remote {
        SyncRemoteSettings::GoogleDriveGwscli {
            account_id,
            folder_path,
            folder_id,
            ..
        } => {
            assert_eq!(account_id, "alice@example.com");
            assert_eq!(folder_path, "Apps/UClip Sync");
            assert!(folder_id.is_none());
        }
        other => panic!("unexpected remote view: {other:?}"),
    }

    // Enable on Device A -> creates folders and uploads.
    svc_a
        .update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::GoogleDriveGwscli {
                folder_path: "Apps/UClip Sync".into(),
                proxy_url: None,
                tested_target: None,
            }),
        })
        .unwrap();
    assert!(
        creds.keys().is_empty(),
        "gwscli must never write CredentialStore"
    );
    assert!(wait_until(Duration::from_secs(10), || {
        svc_a
            .live_status()
            .ok()
            .and_then(|s| s.remote_synced_records)
            .is_some_and(|n| n >= 2)
    }));

    // Resolved folder_id should now be persisted in status view.
    let status_a = svc_a.live_status().unwrap();
    match &status_a.remote {
        Some(SyncRemoteSettings::GoogleDriveGwscli { folder_id, .. }) => {
            assert!(
                folder_id.is_some(),
                "folder_id should persist once established"
            );
        }
        other => panic!("unexpected status remote: {other:?}"),
    }

    // Device B joins same group and connects to the same relative path.
    let svc_b = SyncService::open_for_test(
        core_b.clone(),
        dir_b.path(),
        true,
        connector.clone(),
        creds.clone(),
    )
    .unwrap();
    svc_b.update(UpdateSync::Join { code }).unwrap();
    svc_b.update(UpdateSync::Lan { enabled: false }).unwrap();

    let preflight_b = svc_b
        .test_remote(SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "Apps/UClip Sync".into(),
            proxy_url: None,
            tested_target: None,
        })
        .unwrap();
    assert_eq!(preflight_b.archive_state, SyncArchiveState::Existing);
    assert_eq!(preflight_b.manifest_count, 1);
    assert_eq!(preflight_b.record_count, 3);

    svc_b
        .update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::GoogleDriveGwscli {
                folder_path: "Apps/UClip Sync".into(),
                proxy_url: None,
                tested_target: None,
            }),
        })
        .unwrap();

    assert!(wait_until(Duration::from_secs(10), || {
        let page = block(core_b.history(uclip_core::HistoryQuery {
            query: String::new(),
            regex: false,
            kind: None,
            pinned_only: false,
            collection_id: None,
            offset: 0,
            expected_revision: None,
        }))
        .unwrap();
        page.total == 2
    }));

    // Incremental write from Device B arrives on Device A and cleans up old manifest.
    block(core_b.create_text("from device B".into())).unwrap();
    svc_b.update(UpdateSync::SyncRemoteNow).unwrap();
    assert!(wait_until(Duration::from_secs(10), || {
        svc_a.update(UpdateSync::SyncRemoteNow).ok();
        let page = block(core_a.history(uclip_core::HistoryQuery {
            query: "from device B".into(),
            regex: false,
            kind: None,
            pinned_only: false,
            collection_id: None,
            offset: 0,
            expected_revision: None,
        }))
        .unwrap();
        page.total == 1
    }));

    // A warm poll can reuse folder metadata and verified archive contents.
    let ns = "uclip-v1-cachetest";
    let key = [7u8; 32];
    let stable_device = uuid::Uuid::new_v4().to_string();
    let mut session = GwsSessionCache::new();
    let mut archive_cache = ArchiveCache::new();
    // Round 1: initial upload & folder creation.
    let store1 = GwsDrive::connect_with_runner(
        runner.clone(),
        "CacheDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        Some(&mut session),
        None,
    )
    .unwrap();
    let mut arch1 = Archive::with_cache(store1, key, stable_device.clone(), &mut archive_cache);
    reconcile(&core_a, &mut arch1).unwrap();

    // Round 2: observes server etag for our newly committed manifest and caches it.
    let store2 = GwsDrive::connect_with_runner(
        runner.clone(),
        "CacheDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        true,
        Some(&mut session),
        None,
    )
    .unwrap();
    let mut arch2 = Archive::with_cache(store2, key, stable_device.clone(), &mut archive_cache);
    reconcile(&core_a, &mut arch2).unwrap();

    // Round 3 verifies the current login and lists manifests and objects once each.
    runner.clear_calls();
    let store3 = GwsDrive::connect_with_runner(
        runner.clone(),
        "CacheDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        true,
        Some(&mut session),
        None,
    )
    .unwrap();
    let mut arch3 = Archive::with_cache(store3, key, stable_device, &mut archive_cache);
    reconcile(&core_a, &mut arch3).unwrap();
    assert_eq!(
        runner.count(),
        3,
        "warm steady-state poll should check auth and list manifests and objects; got: {:?}",
        runner.calls()
    );
    assert!(runner.calls().iter().all(|(args, _)| matches!(
        args.get(1).map(String::as_str),
        Some("status" | "search_files")
    )));

    runner.state.lock().unwrap().faults.auth_status_stdout =
        Some("Logged in as: bob@example.com\n".into());
    runner.clear_calls();
    let result = GwsDrive::connect_with_runner(
        runner.clone(),
        "CacheDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        true,
        Some(&mut session),
        None,
    );
    assert_eq!(result.err().unwrap().code, ErrorCode::SyncArchiveMissing);
    assert!(runner.calls().iter().all(|(args, _)| args[0] == "auth"));

    svc_a.stop();
    svc_b.stop();
    block(core_a.shutdown()).unwrap();
    block(core_b.shutdown()).unwrap();
}

#[test]
fn gwscli_auth_status_primary_and_people_fallback() {
    // 1. Primary `auth status` exposes email -> `people get_user_profile` is NOT called.
    let runner = MockGwsRunner::new("primary@example.com");
    let store = GwsDrive::connect_with_runner(
        runner.clone(),
        "UClip",
        None,
        "uclip-v1-ns",
        None,
        None,
        true,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(store.target().account_id, "primary@example.com");
    assert!(
        !runner
            .calls()
            .iter()
            .any(|(args, _)| args.first().map(String::as_str) == Some("people")),
        "people get_user_profile should not be called when auth status contains email"
    );

    // 2. `auth status` succeeds without email -> falls back to `people get_user_profile`.
    let runner_fb = MockGwsRunner::new("fallback@example.com");
    runner_fb.state.lock().unwrap().faults.auth_status_stdout =
        Some("Authentication active.\nScopes: drive.file\n".into());
    let store_fb = GwsDrive::connect_with_runner(
        runner_fb.clone(),
        "UClip",
        None,
        "uclip-v1-ns",
        None,
        None,
        true,
        false,
        None,
        None,
    )
    .unwrap();
    assert_eq!(store_fb.target().account_id, "fallback@example.com");
    assert!(runner_fb
        .calls()
        .iter()
        .any(|(args, _)| args.first().map(String::as_str) == Some("people")));

    runner_fb.state.lock().unwrap().faults.profile_error =
        Some("403 insufficient authentication scopes".into());
    let result = GwsDrive::connect_with_runner(
        runner_fb,
        "UClip",
        None,
        "uclip-v1-ns",
        None,
        None,
        true,
        false,
        None,
        None,
    );
    assert_eq!(
        result.err().unwrap().code,
        ErrorCode::SyncCliProfileRequired
    );

    // 3. `auth status` outputs "No logged in user found." with exit 0 -> SyncAuthentication.
    let runner_out = MockGwsRunner::new("nobody@example.com");
    runner_out.state.lock().unwrap().faults.auth_status_stdout =
        Some("No logged in user found.\n".into());
    let err = GwsDrive::connect_with_runner(
        runner_out,
        "UClip",
        None,
        "uclip-v1-ns",
        None,
        None,
        true,
        false,
        None,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::SyncAuthentication);
}

#[test]
fn gwscli_concurrent_duplicate_folders_converge_without_data_loss() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-dupns";
    let (bound_leaf, objects_a, objects_b) = {
        let mut st = runner.state.lock().unwrap();
        let apps = st.add_folder("root", "Apps", "2026-12-01T00:00:00Z");
        // Simulate two devices racing to create `UClip`, `<ns>`, `manifests`, and `objects`!
        let leaf_a = st.add_folder(&apps, "UClip", "2026-12-02T00:00:01Z");
        let leaf_b = st.add_folder(&apps, "UClip", "2026-12-02T00:00:02Z");
        let ns_a = st.add_folder(&leaf_a, ns, "2026-12-02T00:00:01Z");
        let ns_b = st.add_folder(&leaf_b, ns, "2026-12-02T00:00:02Z");
        let m_a = st.add_folder(&ns_a, "manifests", "2026-12-02T00:00:01Z");
        let m_b = st.add_folder(&ns_b, "manifests", "2026-12-02T00:00:02Z");
        let objects_a = st.add_folder(&ns_a, "objects", "2026-12-02T00:00:01Z");
        let objects_b = st.add_folder(&ns_b, "objects", "2026-12-02T00:00:02Z");
        st.add_file(
            &m_a,
            "11111111-1111-1111-1111-111111111111-0000000000000001.idx",
            b"a".to_vec(),
        );
        st.add_file(
            &m_b,
            "22222222-2222-2222-2222-222222222222-0000000000000001.idx",
            b"b".to_vec(),
        );
        (leaf_b, objects_a, objects_b)
    };

    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip",
        None,
        ns,
        Some("alice@example.com"),
        Some(&bound_leaf),
        false,
        true,
        None,
        None,
    )
    .unwrap();
    let manifests = store.list(Area::Manifests).unwrap();
    assert_eq!(
        manifests.len(),
        2,
        "must merge manifests from both sibling folders"
    );
    assert_eq!(
        store.target().folder_id.as_deref(),
        Some(bound_leaf.as_str())
    );
    // The legacy sibling is readable, but only the selected archive is writable.
    let name = format!("{}.ufile", "a".repeat(64));
    {
        let mut state = runner.state.lock().unwrap();
        state.add_file(&objects_a, &name, vec![1]);
        state.add_file(&objects_b, &name, vec![2]);
    }
    runner.clear_calls();
    assert_eq!(
        store.remove_remote_file(&name).unwrap_err().code,
        ErrorCode::SyncConflict
    );
    assert!(runner
        .calls()
        .iter()
        .all(|(args, _)| args[1] != "trash_file"));
    assert!(store
        .create(Area::Objects, "pinned-target.clip", b"ciphertext".to_vec())
        .unwrap());
    {
        let mut state = runner.state.lock().unwrap();
        let object = state
            .nodes
            .values()
            .find(|node| node.title == "pinned-target.clip")
            .unwrap();
        assert_eq!(object.parent_id, objects_b);
        let moved = state.nodes.get_mut(&objects_b).unwrap();
        moved.parent_id = "unrelated-folder".into();
    }
    runner.clear_calls();
    assert_eq!(
        store
            .create(Area::Objects, "after-directory-move.clip", b"data".to_vec())
            .unwrap_err()
            .code,
        ErrorCode::SyncArchiveMissing
    );
    assert!(runner
        .calls()
        .iter()
        .all(|(args, _)| args[1] != "create_file"));
    runner.state.lock().unwrap().faults.auth_status_stdout =
        Some("Logged in as: bob@example.com\n".into());
    runner.clear_calls();
    let error = store
        .create(
            Area::Objects,
            "after-account-change.clip",
            b"ciphertext".to_vec(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::SyncArchiveMissing);
    assert!(runner.calls().iter().all(|(args, _)| args[0] == "auth"));
}

#[test]
fn gwscli_unknown_upload_outcome_and_missing_filesize_recover_safely() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-recover";

    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "RecoverDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        None,
    )
    .unwrap();

    // 1. Unknown outcome after write -> recovers cleanly by verifying stored bytes.
    runner
        .state
        .lock()
        .unwrap()
        .faults
        .next_create_unknown_after_write = true;
    let created = store
        .create(Area::Objects, "abc.clip", b"encrypted-payload-1".to_vec())
        .unwrap();
    assert!(created);

    // 2. Missing fileSize in create_file + metadata -> falls back to read-back check.
    {
        let mut st = runner.state.lock().unwrap();
        st.faults.omit_file_size_on_create = true;
        st.faults.omit_file_size_on_metadata = true;
    }
    let created2 = store
        .create(Area::Objects, "def.clip", b"encrypted-payload-2".to_vec())
        .unwrap();
    assert!(created2);
}

#[test]
fn gwscli_account_switch_folder_missing_pagination_and_error_mapping() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-errors";

    // Establish folders first.
    let store = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        None,
    )
    .unwrap();
    let bound_leaf = store.target().folder_id.clone().unwrap();

    // 1. Account changed -> SyncArchiveMissing.
    runner.state.lock().unwrap().faults.auth_status_stdout =
        Some("Logged in as: bob@example.com\n".into());
    let err = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip",
        None,
        ns,
        Some("alice@example.com"),
        Some(&bound_leaf),
        false,
        true,
        None,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::SyncArchiveMissing);

    // Restore Alice, then trash the target folder -> SyncArchiveMissing.
    {
        let mut st = runner.state.lock().unwrap();
        st.faults.auth_status_stdout = Some("Logged in as: alice@example.com\n".into());
        st.nodes.get_mut(&bound_leaf).unwrap().trashed = true;
    }
    let err = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip",
        None,
        ns,
        Some("alice@example.com"),
        Some(&bound_leaf),
        false,
        true,
        None,
        None,
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::SyncArchiveMissing);

    // Restore folder, test pagination with duplicate cross-page items & loop detection.
    {
        let mut st = runner.state.lock().unwrap();
        st.nodes.get_mut(&bound_leaf).unwrap().trashed = false;
    }
    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip",
        None,
        ns,
        Some("alice@example.com"),
        Some(&bound_leaf),
        false,
        true,
        None,
        None,
    )
    .unwrap();
    for i in 0..5 {
        store
            .create(Area::Objects, &format!("item-{i}.clip"), vec![i as u8; 16])
            .unwrap();
    }
    {
        let mut st = runner.state.lock().unwrap();
        st.faults.page_size_override = Some(2);
        st.faults.duplicate_page_item = true;
    }
    let listed = store.list(Area::Objects).unwrap();
    assert_eq!(
        listed.len(),
        5,
        "cross-page duplicate IDs must be deduplicated"
    );

    runner.state.lock().unwrap().faults.loop_page_token = true;
    let loop_err = store.list(Area::Objects).unwrap_err();
    assert_eq!(loop_err.code, ErrorCode::SyncData);

    // Error classifications: confirmation required, rate limit, quota, proxy, unsupported version.
    {
        let mut st = runner.state.lock().unwrap();
        st.faults.loop_page_token = false;
        st.faults.fail_all_drive_with = Some("Action requires user confirmation (y/n)".into());
    }
    assert_eq!(
        store.list(Area::Objects).unwrap_err().code,
        ErrorCode::Restricted
    );

    runner.state.lock().unwrap().faults.fail_all_drive_with =
        Some("429 RESOURCE_EXHAUSTED: rateLimitExceeded".into());
    assert_eq!(
        store.list(Area::Objects).unwrap_err().code,
        ErrorCode::SyncRateLimited
    );

    runner.state.lock().unwrap().faults.fail_all_drive_with =
        Some("403 storageQuotaExceeded".into());
    assert_eq!(
        store.list(Area::Objects).unwrap_err().code,
        ErrorCode::SyncQuotaExceeded
    );

    runner.state.lock().unwrap().faults.fail_all_drive_with = None;
    runner.state.lock().unwrap().faults.version_stdout = Some("gwscli version 0.9.0\n".into());
    assert_eq!(
        GwsDrive::connect_with_runner(
            runner,
            "Apps/UClip",
            None,
            ns,
            None,
            None,
            true,
            false,
            None,
            None,
        )
        .err()
        .unwrap()
        .code,
        ErrorCode::SyncCliUnavailable
    );
}

#[test]
fn gwscli_duplicate_conflicting_candidates_report_conflict() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-conflict";
    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "ConflictDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        None,
    )
    .unwrap();
    store
        .create(Area::Objects, "dup.clip", b"first-version".to_vec())
        .unwrap();
    // Inject a second physical file with the same title in the same objects directory.
    {
        let mut st = runner.state.lock().unwrap();
        let obj_dir = st
            .nodes
            .values()
            .find(|n| n.title == "objects" && n.mime_type == FOLDER_MIME)
            .unwrap()
            .id
            .clone();
        st.add_file(&obj_dir, "dup.clip", b"second-version".to_vec());
    }
    let _ = store.list(Area::Objects).unwrap();
    let candidates = store
        .read_candidates(Area::Objects, "dup.clip", 1024)
        .unwrap();
    assert_eq!(candidates.len(), 2);
    // `read` (single-candidate API) must reject ambiguous duplicates with SyncConflict.
    assert_eq!(
        store
            .read(Area::Objects, "dup.clip", 1024)
            .unwrap_err()
            .code,
        ErrorCode::SyncConflict
    );
}

#[cfg(unix)]
#[test]
fn std_gws_runner_closes_stdin_enforces_proxy_env_and_kills_on_timeout() {
    use std::os::unix::fs::PermissionsExt;

    use super::gws_drive::StdGwsRunner;

    let scratch = TempDir::new().unwrap();
    let script_path = scratch.path().join("fake-gwscli");
    let script = r#"#!/bin/sh
case "$1" in
  stdin-test)
    if IFS= read -r line; then
      echo "GOT_STDIN:$line"
      exit 0
    else
      echo "EOF_ON_STDIN" >&2
      exit 1
    fi
    ;;
  proxy-test)
    echo "HTTP=$HTTP_PROXY|HTTPS=$HTTPS_PROXY|http=$http_proxy|https=$https_proxy"
    exit 0
    ;;
  hang-test)
    exec sleep 30
    ;;
esac
"#;
    fs::write(&script_path, script).unwrap();
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

    let runner = StdGwsRunner::with_binary(script_path, scratch.path().join("tmp")).unwrap();

    // 1. Stdin is closed so interactive prompts fail immediately instead of hanging.
    let out = runner
        .run(&["stdin-test".into()], None, Duration::from_secs(5), None)
        .unwrap();
    assert_eq!(out.status, Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("EOF_ON_STDIN"));

    // 2. Direct mode strips proxy env vars; explicit proxy injects HTTP_PROXY/HTTPS_PROXY.
    let direct = runner
        .run(&["proxy-test".into()], None, Duration::from_secs(5), None)
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&direct.stdout).trim(),
        "HTTP=|HTTPS=|http=|https="
    );
    let proxied = runner
        .run(
            &["proxy-test".into()],
            Some("http://127.0.0.1:8080"),
            Duration::from_secs(5),
            None,
        )
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&proxied.stdout).trim(),
        "HTTP=http://127.0.0.1:8080|HTTPS=http://127.0.0.1:8080|http=http://127.0.0.1:8080|https=http://127.0.0.1:8080"
    );

    // 3. Hard timeout kills hung child cleanly.
    let start = Instant::now();
    let err = runner
        .run(
            &["hang-test".into()],
            None,
            Duration::from_millis(200),
            None,
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SyncConnection);
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn gwscli_save_rechecks_the_tested_account_and_folder() {
    let runner = MockGwsRunner::new("alice@example.com");
    let dir = TempDir::new().unwrap();
    let core = open_test_core(dir.path());
    let service = SyncService::open_for_test(
        core,
        dir.path(),
        false,
        Arc::new(MockGwsConnector {
            runner: runner.clone(),
        }),
        Arc::new(MemoryCredentialStore::new()),
    )
    .unwrap();
    service.update(UpdateSync::Create).unwrap();
    let folder_id =
        runner
            .state
            .lock()
            .unwrap()
            .add_folder("root", "UClip", "2026-12-02T00:00:00Z");
    let remote_input = |tested_target| SyncRemoteInput::GoogleDriveGwscli {
        folder_path: "UClip".into(),
        proxy_url: None,
        tested_target,
    };
    let preview = service.test_remote(remote_input(None)).unwrap();
    let SyncRemoteSettings::GoogleDriveGwscli {
        account_id,
        folder_id: tested_id,
        ..
    } = preview.remote
    else {
        panic!("expected gwscli settings");
    };
    assert_eq!(tested_id.as_deref(), Some(folder_id.as_str()));

    let save_tested = || {
        service.update(UpdateSync::Remote {
            remote: Some(remote_input(Some(SyncGwsTarget {
                account_id: account_id.clone(),
                folder_id: tested_id.clone(),
            }))),
        })
    };
    runner.state.lock().unwrap().faults.auth_status_stdout =
        Some("Logged in as: bob@example.com\n".into());
    assert_eq!(
        save_tested().err().unwrap().code,
        ErrorCode::SyncRemoteTargetChanged
    );
    assert!(service.live_status().unwrap().remote.is_none());

    {
        let mut state = runner.state.lock().unwrap();
        state.faults.auth_status_stdout = Some("Logged in as: alice@example.com\n".into());
        state.nodes.get_mut(&folder_id).unwrap().trashed = true;
        state.add_folder("root", "UClip", "2026-12-02T00:00:01Z");
    }
    assert_eq!(
        save_tested().err().unwrap().code,
        ErrorCode::SyncRemoteTargetChanged
    );
    assert!(service.live_status().unwrap().remote.is_none());

    runner
        .state
        .lock()
        .unwrap()
        .nodes
        .get_mut(&folder_id)
        .unwrap()
        .trashed = false;
    let saved = save_tested().unwrap().remote.unwrap();
    let SyncRemoteSettings::GoogleDriveGwscli {
        folder_id: saved_id,
        ..
    } = saved
    else {
        panic!("expected gwscli settings");
    };
    assert_eq!(saved_id.as_deref(), Some(folder_id.as_str()));
}

#[test]
fn gwscli_reports_manifest_cleanup_failure_and_retries_on_idle() {
    let runner = MockGwsRunner::new("alice@example.com");
    let dir = TempDir::new().unwrap();
    let core = open_test_core(dir.path());
    block(core.enroll_replica()).unwrap();
    let device = block(core.replica_device()).unwrap();
    block(core.create_text("first record".into())).unwrap();

    let sync = || -> Result<(bool, Option<ErrorCode>), AppError> {
        let store = GwsDrive::connect_with_runner(
            runner.clone(),
            "UClip",
            None,
            "cleanup",
            Some("alice@example.com"),
            None,
            false,
            false,
            None,
            None,
        )
        .unwrap();
        let mut archive = Archive::new(store, [42; 32], device.clone());
        let synced = reconcile(&core, &mut archive)?;
        Ok((synced, archive.cleanup_warning().map(|error| error.code)))
    };
    let live_manifest_names = || {
        let mut names: Vec<_> = runner
            .state
            .lock()
            .unwrap()
            .nodes
            .values()
            .filter(|node| node.title.ends_with(".idx") && !node.trashed)
            .map(|node| node.title.clone())
            .collect();
        names.sort();
        names
    };
    assert_eq!(sync().unwrap(), (true, None));
    let first = live_manifest_names();
    assert_eq!(first.len(), 1);
    block(core.create_text("second record".into())).unwrap();
    runner.state.lock().unwrap().faults.trash_error =
        Some("Allow this app to use trash_file?\napproval_choice".into());
    assert_eq!(
        sync().unwrap(),
        (true, Some(ErrorCode::SyncManifestCleanup))
    );
    let both = live_manifest_names();
    assert_eq!(both.len(), 2);
    assert_eq!(both[0], first[0]);

    assert_eq!(
        sync().unwrap(),
        (true, Some(ErrorCode::SyncManifestCleanup))
    );
    assert_eq!(live_manifest_names(), both);
    block(core.create_text("third record".into())).unwrap();
    assert_eq!(
        sync().unwrap(),
        (true, Some(ErrorCode::SyncManifestCleanup))
    );
    let three = live_manifest_names();
    assert_eq!(three.len(), 3);
    let mut published = three;
    for index in 3..32 {
        block(core.create_text(format!("record {index}"))).unwrap();
        match sync() {
            Ok((true, Some(ErrorCode::SyncManifestCleanup))) => published = live_manifest_names(),
            Err(error) if error.code == ErrorCode::SyncManifestCleanup => break,
            other => panic!("unexpected sync result: {other:?}"),
        }
    }
    assert!(published.len() < 32, "cleanup backlog must be bounded");
    assert_eq!(live_manifest_names(), published);
    runner.state.lock().unwrap().faults.trash_error = None;
    assert_eq!(sync().unwrap(), (true, None));
    let latest = live_manifest_names();
    assert_eq!(latest.len(), 1);
    assert!(latest[0] > *published.last().unwrap());
}

#[test]
fn gwscli_switching_targets_and_cleaning_prior_cloud_credentials() {
    use super::credentials::CredentialStore;

    let runner = MockGwsRunner::new("alice@example.com");
    let connector: Arc<dyn CloudConnector> = Arc::new(MockGwsConnector {
        runner: runner.clone(),
    });
    let creds = Arc::new(MemoryCredentialStore::new());
    let dir = TempDir::new().unwrap();
    let core = open_test_core(dir.path());

    // Pre-seed a GoogleDrive API profile with a stored credential_ref, then switch to GoogleDriveGwscli.
    let svc = SyncService::open_for_test(
        core.clone(),
        dir.path(),
        false,
        connector.clone(),
        creds.clone(),
    )
    .unwrap();
    svc.update(UpdateSync::Create).unwrap();
    let code = svc.pairing_code().unwrap();
    creds.save("old-api-cred", "ya29.old-token").unwrap();
    let seeded_profile = serde_json::json!({
        "code": code,
        "lan": false,
        "remote": {
            "kind": "google_drive",
            "accountId": "perm-123",
            "accountLabel": "alice@example.com",
            "credentialRef": "old-api-cred",
            "archiveEstablished": true
        }
    });
    block(core.save_replica_profile(seeded_profile.to_string(), false)).unwrap();
    svc.stop();
    drop(svc);

    let svc2 =
        SyncService::open_for_test(core.clone(), dir.path(), false, connector, creds.clone())
            .unwrap();
    let preview = svc2
        .test_remote(SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "UClip/Gws".into(),
            proxy_url: None,
            tested_target: None,
        })
        .unwrap();
    assert!(preview.replacing_target);
    assert!(!preview.same_target);

    let switch = || {
        svc2.update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::GoogleDriveGwscli {
                folder_path: "UClip/Gws".into(),
                proxy_url: None,
                tested_target: None,
            }),
        })
    };
    runner.state.lock().unwrap().faults.deny_manifest_probe = true;
    assert_eq!(switch().err().unwrap().code, ErrorCode::SyncAuthentication);
    assert!(matches!(
        svc2.live_status().unwrap().remote,
        Some(SyncRemoteSettings::GoogleDrive { .. })
    ));
    assert_eq!(creds.keys(), vec!["old-api-cred"]);
    runner.state.lock().unwrap().faults.deny_manifest_probe = false;
    switch().unwrap();
    assert!(
        creds.keys().is_empty(),
        "switching to gwscli must remove prior API credential_ref and store no new secrets"
    );

    // Same target check on same account + same path vs different path.
    let same = svc2
        .test_remote(SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "/UClip/Gws/".into(),
            proxy_url: None,
            tested_target: None,
        })
        .unwrap();
    assert!(same.same_target);
    assert!(!same.replacing_target);

    let diff_path = svc2
        .test_remote(SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "UClip/Other".into(),
            proxy_url: None,
            tested_target: None,
        })
        .unwrap();
    assert!(!diff_path.same_target);
    assert!(diff_path.replacing_target);

    svc2.stop();
    block(core.shutdown()).unwrap();
}

#[test]
fn gwscli_stop_signal_cancels_connect_single_ops_and_cleanup() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-stop";
    let stop = Arc::new(AtomicBool::new(true));

    // Pre-stopped signal aborts connect before invoking any command.
    runner.clear_calls();
    let err = GwsDrive::connect_with_runner(
        runner.clone(),
        "StopDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        Some(stop.clone()),
    )
    .err()
    .unwrap();
    assert_eq!(err.code, ErrorCode::SyncConnection);
    assert_eq!(runner.count(), 0);

    // Connect cleanly, then set stop=true -> list, create, and remove_manifest all abort cleanly.
    stop.store(false, Ordering::Release);
    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "StopDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        Some(stop.clone()),
    )
    .unwrap();
    store
        .create(
            Area::Manifests,
            "11111111-1111-1111-1111-111111111111-0000000000000001.idx",
            b"manifest-1".to_vec(),
        )
        .unwrap();

    stop.store(true, Ordering::Release);
    runner.clear_calls();
    assert_eq!(
        store.list(Area::Manifests).unwrap_err().code,
        ErrorCode::SyncConnection
    );
    assert_eq!(
        store
            .create(Area::Objects, "a.clip", b"data".to_vec())
            .unwrap_err()
            .code,
        ErrorCode::SyncConnection
    );
    assert_eq!(
        store
            .remove_manifest("11111111-1111-1111-1111-111111111111-0000000000000001.idx")
            .unwrap_err()
            .code,
        ErrorCode::SyncConnection,
        "cancellation during remove_manifest must return SyncConnection, not SyncManifestCleanup"
    );
    assert_eq!(runner.count(), 0);
}

#[test]
fn gwscli_unknown_upload_recovery_propagates_fatal_errors_and_handles_larger_missing_size() {
    let runner = MockGwsRunner::new("alice@example.com");
    let ns = "uclip-v1-rec-edge";
    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "RecEdgeDir",
        None,
        ns,
        Some("alice@example.com"),
        None,
        false,
        false,
        None,
        None,
    )
    .unwrap();
    // List objects so `objects_listed` is true (create_one skips pre-check search).
    let _ = store.list(Area::Objects).unwrap();

    // 1. Fatal error (429 rate limit) during recovery query must propagate instead of returning SyncConnection.
    {
        let mut st = runner.state.lock().unwrap();
        st.faults.next_create_unknown_after_write = true;
        st.faults.next_search_error = Some("429 RESOURCE_EXHAUSTED".into());
    }
    let err = store
        .create(Area::Objects, "rate.clip", b"small".to_vec())
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::SyncRateLimited);

    // 2. Concurrent larger candidate with omitted `fileSize` during unknown-outcome recovery
    //    must be treated as a distinct candidate (Ok(false) for Objects -> Archive verifies),
    //    NOT retried as SyncConnection.
    {
        let mut st = runner.state.lock().unwrap();
        let obj_dir = st
            .nodes
            .values()
            .find(|n| n.title == "objects" && n.mime_type == FOLDER_MIME)
            .unwrap()
            .id
            .clone();
        // Pre-seed a larger file after `list(Area::Objects)` was already taken.
        st.add_file(&obj_dir, "big.clip", vec![b'X'; 64]);
        st.faults.omit_file_size_on_search = true;
        st.faults.next_create_unknown_after_write = true;
    }
    let created = store
        .create(Area::Objects, "big.clip", b"tiny".to_vec())
        .unwrap();
    assert!(
        !created,
        "larger distinct candidate without fileSize must return Ok(false) so Archive verifies"
    );
}

#[test]
fn gwscli_rejects_archive_located_only_in_a_sibling_folder() {
    let runner = MockGwsRunner::new("alice@example.com");
    let dir = TempDir::new().unwrap();
    let core = open_test_core(dir.path());
    let service = SyncService::open_for_test(
        core.clone(),
        dir.path(),
        true,
        Arc::new(MockGwsConnector {
            runner: runner.clone(),
        }),
        Arc::new(MemoryCredentialStore::new()),
    )
    .unwrap();
    service.update(UpdateSync::Create).unwrap();
    service.update(UpdateSync::Lan { enabled: false }).unwrap();
    block(core.create_text("known history".into())).unwrap();
    let state = service.runtime.lock().unwrap();
    let key = state.profile.key().unwrap().unwrap();
    drop(state);
    let (namespace, encryption_key) = super::derive_archive_params(&key).unwrap();
    let (selected_id, existing_id) = {
        let mut state = runner.state.lock().unwrap();
        let selected = state.add_folder("root", "UClip", "2026-12-02T00:00:00Z");
        let existing = state.add_folder("root", "UClip", "2026-12-02T00:00:01Z");
        (selected, existing)
    };
    let store = GwsDrive::connect_with_runner(
        runner.clone(),
        "UClip",
        None,
        &namespace,
        Some("alice@example.com"),
        Some(&existing_id),
        false,
        false,
        None,
        None,
    )
    .unwrap();
    let device = block(core.replica_device()).unwrap();
    assert!(reconcile(&core, &mut Archive::new(store, encryption_key, device)).unwrap());

    let input = |tested_target| SyncRemoteInput::GoogleDriveGwscli {
        folder_path: "UClip".into(),
        proxy_url: None,
        tested_target,
    };
    assert_eq!(
        service.test_remote(input(None)).err().unwrap().code,
        ErrorCode::SyncArchiveMissing
    );
    assert_eq!(
        service
            .update(UpdateSync::Remote {
                remote: Some(input(None))
            })
            .err()
            .unwrap()
            .code,
        ErrorCode::SyncArchiveMissing
    );
    assert!(service.live_status().unwrap().remote.is_none());
    assert_ne!(selected_id, existing_id);
    service.stop();
}

#[test]
fn gwscli_file_snapshot_survives_sender_shutdown() {
    super::cloud_tests::check_file_snapshot(
        Arc::new(MockGwsConnector {
            runner: MockGwsRunner::new("alice@example.com"),
        }),
        SyncRemoteInput::GoogleDriveGwscli {
            folder_path: "Apps/UClip Sync".into(),
            proxy_url: None,
            tested_target: None,
        },
    );
}

#[test]
fn gwscli_remove_remote_file_clears_duplicates_cache_and_propagates_errors() {
    let runner = MockGwsRunner::new("alice@example.com");
    let mut store = GwsDrive::connect_with_runner(
        runner.clone(),
        "Apps/UClip Delete",
        None,
        "ns-gws-del",
        None,
        None,
        false,
        false,
        None,
        None,
    )
    .unwrap();

    let name = format!("{}.ufile", "a".repeat(64));
    let name = name.as_str();
    assert!(store
        .create(Area::Objects, name, b"first-copy".to_vec())
        .unwrap());
    assert!(store
        .create(Area::Objects, "keep.clip", b"clip-body".to_vec())
        .unwrap());
    assert!(store
        .create(Area::Manifests, "m1.idx", b"manifest-body".to_vec())
        .unwrap());

    {
        let mut state = runner.state.lock().unwrap();
        let parent = state
            .nodes
            .values()
            .find(|n| n.title == name)
            .unwrap()
            .parent_id
            .clone();
        state.add_file(&parent, name, b"second-copy".to_vec());
    }

    // Reject non-.ufile targets.
    assert!(store.remove_remote_file("keep.clip").is_err());
    assert!(store.remove_remote_file("m1.idx").is_err());

    // Error propagation: auth error on trash must NOT be turned into SyncManifestCleanup,
    // while remove_manifest keeps its SyncManifestCleanup semantics.
    runner.state.lock().unwrap().faults.trash_error = Some("401 unauthorized token expired".into());
    assert_eq!(
        store.remove_remote_file(name).unwrap_err().code,
        ErrorCode::SyncAuthentication
    );
    assert_eq!(
        store.remove_manifest("m1.idx").unwrap_err().code,
        ErrorCode::SyncManifestCleanup
    );
    runner.state.lock().unwrap().faults.trash_error = None;

    // Now delete succeeds, removes BOTH duplicates, evicts cache, and keeps unrelated objects.
    store.remove_remote_file(name).unwrap();
    assert!(store.object_revision(name).unwrap().is_none());
    assert!(store
        .read_candidates(Area::Objects, name, 1024)
        .unwrap()
        .is_empty());
    assert!(store.object_revision("keep.clip").unwrap().is_some());
    // Idempotent repeat and clean re-upload on the same store instance.
    store.remove_remote_file(name).unwrap();
    assert!(store
        .create(Area::Objects, name, b"reuploaded".to_vec())
        .unwrap());
}
