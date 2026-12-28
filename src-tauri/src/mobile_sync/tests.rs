use super::*;

#[test]
fn only_filter_complete_mobile_credentials() {
    use crate::clipboard::is_sync_credential;
    let pin = "a3".repeat(32);
    let token = "D8_-".repeat(8);
    let address = "uclip://192.168.0.4:4890/";
    let auth = format!("#{pin}.{token}");
    for query in ["", "?name=Android"] {
        assert!(is_sync_credential(
            &format!(" \n{address}{query}{auth}\t"),
            None
        ));
    }
    for value in [
        address.to_string(),
        format!("{address}{auth}x"),
        format!("{address}?other=X{auth}"),
        format!("uclip://192.168.0.4:0/{auth}"),
        format!("uclip://999.0.0.1:42/{auth}"),
        format!("https://192.168.0.4:42/{auth}"),
        format!("{address}#{pin}.short"),
        format!("{address}#{}.{token}", pin.to_uppercase()),
        format!("prefix{address}{auth}"),
    ] {
        assert!(!is_sync_credential(&value, None));
    }
}

// Manual emulator bridge. Use an empty private directory and adb reverse for
// the generated port. Production sessions never write invitations to disk.
#[test]
#[ignore = "requires a running Android client and UCLIP_MOBILE_TEST_DIR"]
fn android_interop() {
    tauri::async_runtime::block_on(async {
        let out = std::path::PathBuf::from(std::env::var_os("UCLIP_MOBILE_TEST_DIR").unwrap());
        assert_eq!(out.read_dir().unwrap().count(), 0);
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreService::open(tmp.path().join("test.sqlite3"))
            .await
            .unwrap();
        core.create_text("desktop-互通🙂".into()).await.unwrap();
        let host = Host::bind(Ipv4Addr::LOCALHOST).unwrap();
        std::fs::write(out.join("port"), host.address.port().to_string()).unwrap();
        std::fs::write(out.join("invite.txt"), &host.invitation).unwrap();
        std::fs::write(
            out.join("invite.png"),
            crate::sync_qr::render_png(&host.invitation).unwrap(),
        )
        .unwrap();
        let report = Arc::new(Mutex::new(Report::default()));
        let run = host.serve(
            Profile {
                core: core.clone(),
                sync: None,
            },
            Lease::new(),
            report.clone(),
        );
        let ready = async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if report.lock().unwrap().successes > 0 {
                    break;
                }
            }
        };
        tokio::select! {
            _=run=>panic!("listener exited"),
            _=timeout(Duration::from_secs(180),ready)=>assert_eq!(report.lock().unwrap().successes,1),
        }
        let snapshot = core.mobile_snapshot(|_| false).await.unwrap();
        assert!(snapshot.iter().any(|t| t.text == "android-互通🙂"));
        assert!(snapshot.iter().any(|t| t.text == "desktop-互通🙂"));
    })
}

#[test]
fn suspended_expired_or_stopped_sessions_are_not_active() {
    let mut lease = Lease::new();
    let client = lease.clone();
    assert!(client.active());
    lease.expires = SystemTime::now();
    assert!(!lease.active());
    lease.cancelled.store(true, Ordering::Release);
    assert!(!client.active());
}

#[tokio::test]
#[ignore = "requires a forwarded Android invitation in UCLIP_MOBILE_TEST_DIR"]
async fn android_client_interop() {
    let dir = std::path::PathBuf::from(std::env::var_os("UCLIP_MOBILE_TEST_DIR").unwrap());
    let text = crate::sync_qr::decode(&std::fs::read(dir.join("invite.png")).unwrap()).unwrap();
    let peer = client::Peer::parse(&text).unwrap();
    assert!(peer.address.ip().is_loopback());
    let tmp = tempfile::tempdir().unwrap();
    let core = CoreService::open(tmp.path().join("db")).await.unwrap();
    core.create_text("desktop-互通🙂".into()).await.unwrap();
    let profile = Profile { core, sync: None };
    let result = timeout(TRANSFER, peer.connect(&profile, Lease::new()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((result.sent, result.added), (1, 1));
    let records = profile.core.mobile_snapshot(|_| false).await.unwrap();
    assert_eq!(records.len(), 2);
    assert!(records.iter().any(|t| t.text == "android-互通🙂"));
}

#[tokio::test]
async fn two_desktops_scan_and_sync_again_with_pinned_tls() {
    let tmp = tempfile::tempdir().unwrap();
    let a = CoreService::open(tmp.path().join("a")).await.unwrap();
    let b = CoreService::open(tmp.path().join("b")).await.unwrap();
    a.create_text("first".into()).await.unwrap();
    b.create_text("second".into()).await.unwrap();
    let host = Host::bind(Ipv4Addr::LOCALHOST).unwrap();
    let bytes = crate::sync_qr::render_png(&host.invitation).unwrap();
    let text = crate::sync_qr::decode(&bytes).unwrap();
    let peer = client::Peer::parse(&text).unwrap();
    let bad = client::Peer::parse(&text.replace(&host.pin, &"a".repeat(64))).unwrap();
    let client = Profile {
        core: b.clone(),
        sync: None,
    };
    let server = tokio::spawn(host.serve(
        Profile {
            core: a.clone(),
            sync: None,
        },
        Lease::new(),
        Arc::default(),
    ));
    let result = bad.connect(&client, Lease::new()).await;
    assert!(matches!(
        result,
        Err(AppError {
            code: ErrorCode::SyncCertificate,
            ..
        })
    ));
    assert_eq!(a.mobile_snapshot(|_| false).await.unwrap().len(), 1);
    let result = peer.connect(&client, Lease::new()).await.unwrap();
    assert_eq!((result.added, result.sent), (1, 1));
    let again = peer.connect(&client, Lease::new()).await.unwrap();
    assert_eq!((again.added, again.sent), (0, 0));
    assert_eq!(a.mobile_snapshot(|_| false).await.unwrap().len(), 2);
    assert_eq!(b.mobile_snapshot(|_| false).await.unwrap().len(), 2);
    server.abort();
}
