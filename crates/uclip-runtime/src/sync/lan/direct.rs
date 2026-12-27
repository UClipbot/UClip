//! A distinct discovery/Noise key separates clipboard delivery from replication.
//! No history inventory or file grants are accepted on these connections.
use super::*;
use std::path::PathBuf;
use uclip_core::ClipPayload;

#[derive(Serialize, Deserialize)]
enum Transfer {
    Text(String),
    Image {
        width: u32,
        height: u32,
        #[serde(with = "serde_bytes")]
        rgba: Vec<u8>,
    },
    Files(Vec<FileEntry>),
}

pub(super) struct Inbox {
    pub(super) receiving: bool,
    directory: PathBuf,
    deliver: Box<dyn Fn(ClipPayload) -> Result<(), AppError> + Send + Sync>,
    pub(super) current: Box<dyn Fn() -> bool + Send + Sync>,
}

impl Inbox {
    pub(super) fn accept(
        &self,
        stream: TcpStream,
        key: &[u8; 32],
        device: &str,
        stop: &AtomicBool,
    ) -> Result<(), AppError> {
        let enabled = || self.receiving && !stop.load(Ordering::Acquire) && (self.current)();
        if !enabled() {
            return Err(unavailable());
        }
        let mut wire = Wire::accept(stream, key)?;
        wire.send(&Response::Identity(device.into()), MAX_INVENTORY)?;
        let mut staging = None;
        let payload = match wire.receive::<Transfer>(MAX_RECORD)? {
            Transfer::Text(text) => ClipPayload::Text(text),
            Transfer::Image {
                width,
                height,
                rgba,
            } => ClipPayload::Image {
                width,
                height,
                rgba,
            },
            Transfer::Files(entries) => {
                let saved = files::receive(&self.directory, entries, &mut wire, files::MAX_BYTES)?;
                staging = Some(saved.directory);
                ClipPayload::Files(saved.paths)
            }
        };
        payload.validate()?;
        if !enabled() {
            return Err(unavailable());
        }
        (self.deliver)(payload)?;
        if let Some(dir) = staging {
            let _ = dir.keep();
        }
        wire.send(&Response::Done, MAX_INVENTORY)
    }
}

pub struct Direct {
    lan: Lan,
    inbox: Arc<Inbox>,
}
impl Direct {
    pub fn current(&self) -> bool {
        !self.lan.stop.load(Ordering::Acquire) && (self.inbox.current)()
    }
    pub fn peers(&self) -> Vec<String> {
        if !self.current() {
            return Vec::new();
        }
        let mut ids = self
            .lan
            .state
            .lock()
            .map(|s| {
                s.peers
                    .values()
                    .filter(|p| p.seen.elapsed() < LEASE)
                    .map(|p| p.device.to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        ids.sort();
        ids
    }
    pub fn send(&self, id: &str, payload: ClipPayload) -> Result<(), AppError> {
        if !self.current() {
            return Err(unavailable());
        }
        payload.validate()?;
        let id: Uuid = id.parse().map_err(|_| invalid())?;
        let peer = self
            .lan
            .state
            .lock()
            .map_err(|_| unavailable())?
            .peers
            .get(&id)
            .filter(|p| p.seen.elapsed() < LEASE)
            .cloned()
            .ok_or_else(offline)?;
        let mut source = None;
        let data = match payload {
            ClipPayload::Text(text) => Transfer::Text(text),
            ClipPayload::Image {
                width,
                height,
                rgba,
            } => Transfer::Image {
                width,
                height,
                rgba,
            },
            ClipPayload::Files(paths) => {
                let files = Source::open(paths)?;
                let entries = files.entries().to_vec();
                source = Some(files);
                Transfer::Files(entries)
            }
        };
        let mut wire = connect(&peer, &self.lan.key)?;
        if !self.current() {
            return Err(unavailable());
        }
        wire.send_record(&data, MAX_RECORD)?;
        if let Some(source) = source {
            source.send(&mut wire, &self.lan.stop)?
        }
        if matches!(response(&mut wire, MAX_INVENTORY)?, Response::Done) {
            Ok(())
        } else {
            Err(unavailable())
        }
    }
    pub fn stop(&self) {
        self.lan.stop()
    }
}

impl super::super::SyncService {
    pub fn direct(
        &self,
        receiving: bool,
        deliver: impl Fn(ClipPayload) -> Result<(), AppError> + Send + Sync + 'static,
    ) -> Result<Direct, AppError> {
        let (key, device) = {
            let state = self.runtime.lock().map_err(|_| unavailable())?;
            if !state.running {
                return Err(unavailable());
            }
            (state.profile.key()?.ok_or_else(invalid)?, state.device)
        };
        let runtime = Arc::downgrade(&self.runtime);
        let current = move || {
            runtime.upgrade().is_some_and(|r| {
                r.lock().is_ok_and(|s| {
                    s.running && s.device == device && s.profile.key().ok().flatten() == Some(key)
                })
            })
        };
        let directory = self.data_dir.join("clipboard-inbox");
        crate::paths::prepare_directory(&directory)?;
        let inbox = Arc::new(Inbox {
            receiving,
            directory,
            deliver: Box::new(deliver),
            current: Box::new(current),
        });
        let lan = Lan::listen(
            self.core.for_replica_worker(device),
            device,
            derive(&key, b"uclip/direct/v1")?,
            DISCOVERY_PORTS,
            Some(inbox.clone()),
        )?;
        Ok(Direct { lan, inbox })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::UdpSocket;
    #[test]
    fn direct_delivery_never_reconciles_history_and_files_survive_disconnect() {
        let dir = tempfile::tempdir().unwrap();
        let socket = || UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let a = socket();
        let b = socket();
        // Exercise the normal signed UDP announcements over loopback on CI
        // hosts without a multicast route.
        let target =
            |s: &UdpSocket| SocketAddrV4::new(Ipv4Addr::LOCALHOST, s.local_addr().unwrap().port());
        let a_dest = target(&b);
        let b_dest = target(&a);
        a.set_nonblocking(true).unwrap();
        b.set_nonblocking(true).unwrap();
        let root = dir.path().join("inbox");
        std::fs::create_dir(&root).unwrap();
        let received = Arc::new(Mutex::new(Vec::new()));
        let create = |name: &str, receiving: bool, socket| {
            let core = block(CoreService::open(dir.path().join(name))).unwrap();
            let saved = received.clone();
            let inbox = Arc::new(Inbox {
                receiving,
                directory: root.clone(),
                current: Box::new(|| true),
                deliver: Box::new(move |data| {
                    saved.lock().unwrap().push(data);
                    Ok(())
                }),
            });
            let id = Uuid::new_v4();
            let lan = Lan::serve_on(
                core.clone(),
                id,
                [91; 32],
                vec![socket],
                Some(inbox.clone()),
            )
            .unwrap();
            (Direct { lan, inbox }, core, id.to_string())
        };
        let (sender, source, _) = create("a", false, (a, a_dest));
        let (recipient, dest, id) = create("b", true, (b, b_dest));
        block(source.create_text("do not replicate".into())).unwrap();
        let now = Instant::now();
        while !sender.peers().contains(&id) {
            assert!(now.elapsed() < Duration::from_secs(7));
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(recipient.peers().is_empty());
        let text = ClipPayload::Text("双向 clipboard".into());
        let image = ClipPayload::Image {
            width: 2,
            height: 1,
            rgba: vec![7; 8],
        };
        sender.send(&id, text.clone()).unwrap();
        sender.send(&id, image.clone()).unwrap();
        let file = dir.path().join("sample.txt");
        std::fs::write(&file, "offline content").unwrap();
        sender
            .send(
                &id,
                ClipPayload::Files(vec![file.to_string_lossy().to_string()]),
            )
            .unwrap();
        sender.stop();
        std::fs::remove_file(file).unwrap();
        let data = received.lock().unwrap();
        assert_eq!(data.len(), 3);
        assert_eq!(data[0], text);
        assert_eq!(data[1], image);
        let ClipPayload::Files(files) = &data[2] else {
            panic!("missing file")
        };
        assert_eq!(
            std::fs::read_to_string(&files[0]).unwrap(),
            "offline content"
        );
        assert!(block(dest.replica_inventory()).unwrap().is_empty());
        recipient.stop();
        block(source.shutdown()).unwrap();
        block(dest.shutdown()).unwrap();
    }
}
