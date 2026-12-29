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

async fn seed_image(core: &CoreService) {
    core.capture(uclip_core::ClipPayload::Image {
        width: 2,
        height: 1,
        rgba: vec![11, 22, 33, 255, 31, 67, 99, 89],
    })
    .await
    .unwrap()
    .unwrap();
}

async fn verify_phone_image(core: &CoreService) {
    let mut images = 0;
    for item in core.mobile_offers(true, |_| false).await.unwrap() {
        if let uclip_core::mobile::Offer::Image { key, .. } = item {
            let payload = core.read_clip(key).await.unwrap();
            if let uclip_core::ClipPayload::Image {
                width: 16,
                height: 16,
                rgba,
            } = payload
            {
                assert_eq!(rgba, [0x99, 0xcc, 0x66, 255].repeat(16 * 16));
                images += 1;
            }
        }
    }
    assert_eq!(images, 1);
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
        seed_image(&core).await;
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
        verify_phone_image(&core).await;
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
    seed_image(&core).await;
    let profile = Profile { core, sync: None };
    let result = timeout(TRANSFER, peer.connect(&profile, Lease::new()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!((result.sent, result.added), (2, 2));
    verify_phone_image(&profile.core).await;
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
    seed_image(&a).await;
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
    assert_eq!((result.added, result.sent), (2, 1));
    let again = peer.connect(&client, Lease::new()).await.unwrap();
    assert_eq!((again.added, again.sent), (0, 0));
    assert_eq!(a.mobile_snapshot(|_| false).await.unwrap().len(), 2);
    assert_eq!(b.mobile_snapshot(|_| false).await.unwrap().len(), 2);
    server.abort();
}

#[tokio::test]
async fn setup_requires_matching_approval_and_cannot_be_replayed() {
    use uclip_core::{SyncRemoteInput, UpdateSync};
    let tmp = tempfile::tempdir().unwrap();
    let core = CoreService::open(tmp.path().join("test.sqlite3"))
        .await
        .unwrap();
    let sync = SyncService::start(core.clone(), tmp.path()).unwrap();
    sync.update(UpdateSync::Create).unwrap();
    sync.update(UpdateSync::Remote {
        remote: Some(SyncRemoteInput::Webdav {
            url: "https://127.0.0.1:1/dav/".into(),
            username: "test".into(),
            password: "fixture-password".into(),
            trusted_certificate_pem: None,
        }),
    })
    .unwrap();
    let mut host = Host::bind(Ipv4Addr::LOCALHOST).unwrap();
    let mut lease = Lease::new();
    host.offer_setup(&mut lease, &sync).unwrap();
    assert!(!host.invitation.contains("fixture-password"));
    assert!(!host.invitation.contains("uclip1-"));
    assert!(is_invitation(&host.invitation));
    let profile = Profile {
        core,
        sync: Some(sync),
    };
    for mode in ["disabled", "denied", "expired", "approved", "replay"] {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut client, mut server) = tokio::io::duplex(8192);
        let offer = lease.setup.clone().unwrap();
        let attempt = if mode == "disabled" {
            Lease::new()
        } else {
            lease.clone()
        };
        let request = async {
            let hello = b"uclip-setup-1/test";
            client.write_u32(hello.len() as u32).await.unwrap();
            client.write_all(hello).await.unwrap();
            if !matches!(mode, "disabled" | "replay") {
                assert_eq!(client.read_u32().await.unwrap(), 6);
                let mut digits = [0; 6];
                client.read_exact(&mut digits).await.unwrap();
                let code = std::str::from_utf8(&digits).unwrap();
                assert!(offer.decide("not the code", true).is_err());
                if mode == "expired" {
                    lease.cancelled.store(true, Ordering::Release);
                }
                offer.decide(code, mode != "denied").unwrap();
            }
            let mut data = vec![];
            client.read_to_end(&mut data).await.unwrap();
            if mode == "approved" {
                let json: serde_json::Value = serde_json::from_slice(&data[4..]).unwrap();
                assert_eq!(json["remote"]["password"], "fixture-password");
            } else {
                assert!(data.is_empty());
            }
        };
        let task = async {
            let result =
                protocol::exchange(&mut server, "test", &profile, attempt, protocol::Side::Host)
                    .await;
            drop(server);
            assert_eq!(result.is_ok(), mode == "approved");
        };
        tokio::join!(request, task);
        lease.cancelled.store(false, Ordering::Release);
    }
    profile.sync.unwrap().stop();
}

#[test]
#[ignore = "requires an isolated SFTP fixture and Android emulator"]
fn android_setup_interop() {
    use uclip_core::{ClipPayload, CreateCollection, ReplicaBody, SyncRemoteInput, UpdateSync};
    tauri::async_runtime::block_on(async {
        let out = std::path::PathBuf::from(std::env::var_os("UCLIP_MOBILE_TEST_DIR").unwrap());
        assert_eq!(out.read_dir().unwrap().count(), 0);
        let tmp = tempfile::tempdir().unwrap();
        let core = CoreService::open(tmp.path().join("test.sqlite3"))
            .await
            .unwrap();
        let sync = SyncService::start(core.clone(), tmp.path()).unwrap();
        sync.update(UpdateSync::Create).unwrap();
        core.create_text("Desktop SFTP fixture".into())
            .await
            .unwrap();
        let tab = core
            .create_collection(CreateCollection {
                name: "Desktop".into(),
            })
            .await
            .unwrap();
        core.create_text_in_collection("Tab entry".into(), Some(tab.id))
            .await
            .unwrap();
        core.capture(ClipPayload::Image {
            width: 160,
            height: 160,
            rgba: [11, 22, 33, 255].repeat(160 * 160),
        })
        .await
        .unwrap()
        .unwrap();
        sync.update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::Sftp {
                host: "127.0.0.1".into(),
                port: std::env::var("UCLIP_TEST_PORT").unwrap().parse().unwrap(),
                directory: "/storage".into(),
                username: "android-test".into(),
                password: "fixture-pass".into(),
                host_key: std::env::var("UCLIP_TEST_HOST_KEY").unwrap(),
            }),
        })
        .unwrap();
        let mut host = Host::bind(Ipv4Addr::LOCALHOST).unwrap();
        let mut lease = Lease::new();
        host.offer_setup(&mut lease, &sync).unwrap();
        let offer = lease.setup.clone().unwrap();
        std::fs::write(out.join("port"), host.address.port().to_string()).unwrap();
        std::fs::write(
            out.join("invite.png"),
            crate::sync_qr::render_png(&host.invitation).unwrap(),
        )
        .unwrap();
        let run = host.serve(
            Profile {
                core: core.clone(),
                sync: Some(sync.clone()),
            },
            lease,
            Arc::default(),
        );
        let ready = async {
            loop {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let challenge = offer
                    .pending
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|(code, _)| code.clone());
                if let Some(code) = challenge {
                    offer.decide(&code, true).unwrap();
                    break;
                }
            }
            loop {
                tokio::time::sleep(Duration::from_secs(2)).await;
                sync.update(UpdateSync::SyncRemoteNow).unwrap();
                let mut image_tab = None;
                let mut android_tab = None;
                let mut received_text = false;
                for stamp in core.replica_inventory().await.unwrap() {
                    let entry = core.replica_entry(stamp).await.unwrap().unwrap();
                    match entry.body {
                        Some(ReplicaBody::Collection { name, .. }) if name == "Android" => {
                            android_tab = Some(entry.stamp.id.id);
                        }
                        Some(ReplicaBody::Clip {
                            text,
                            data,
                            width,
                            collection,
                            ..
                        }) => {
                            if text == "Android SFTP fixture" {
                                received_text = true;
                            }
                            if width == Some(16) {
                                assert_eq!(data, [0x99, 0xcc, 0x66, 255].repeat(16 * 16));
                                image_tab = collection;
                            }
                        }
                        _ => {}
                    }
                }
                if received_text && image_tab.is_some() && android_tab == image_tab {
                    break;
                }
            }
        };
        tokio::select! {
            _=run=>panic!("listener exited"),
            result=timeout(Duration::from_secs(90),ready)=>result.unwrap(),
        }
        sync.stop();
    })
}
