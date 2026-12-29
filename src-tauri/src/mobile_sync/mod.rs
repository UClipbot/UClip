//! Temporary, user-initiated device sessions. The optional setup transfer requires
//! a separate approval. Credentials never enter the QR code or the settings WebView.
pub(crate) mod client;
mod protocol;

use crate::{sync::SyncService, AppState};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddrV4, TcpListener},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant, SystemTime},
};
use tauri::{Manager, State, WindowEvent};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use uclip_core::{AppError, CoreService, ErrorCode};
use uuid::Uuid;

const MEDIA: &[u8] = b"uclip-media-1";
const LIFETIME: Duration = Duration::from_secs(600);
const TRANSFER: Duration = Duration::from_secs(30);

fn unavailable<T>(_: T) -> AppError {
    AppError::new(ErrorCode::Unavailable)
}
fn invalid() -> AppError {
    AppError::new(ErrorCode::SyncData)
}

fn is_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_invitation(text: &str) -> bool {
    client::Peer::parse(text).is_some()
}

impl Profile {
    fn load(state: &AppState) -> Result<Self, AppError> {
        Ok(Self {
            core: state.core.as_ref().map_err(Clone::clone)?.clone(),
            sync: state.sync.as_ref().ok().cloned(),
        })
    }
}

fn addresses() -> Result<Vec<Ipv4Addr>, AppError> {
    let mut candidates = Vec::new();
    for interface in if_addrs::get_if_addrs().map_err(unavailable)? {
        if let IpAddr::V4(ip) = interface.ip() {
            if ip.is_private() {
                let name = interface.name.to_lowercase();
                let preferred = ["wl", "en", "eth", "wi-fi"]
                    .iter()
                    .any(|prefix| name.starts_with(prefix));
                candidates.push((!preferred, ip));
            }
        }
    }
    candidates.sort_unstable();
    let mut addresses = Vec::new();
    for (_, ip) in candidates {
        if !addresses.contains(&ip) {
            addresses.push(ip);
        }
    }
    Ok(addresses)
}

struct Profile {
    core: CoreService,
    sync: Option<SyncService>,
}

#[derive(Default)]
struct SetupOffer {
    profile_hash: [u8; 32],
    pending: Mutex<Option<(String, tokio::sync::oneshot::Sender<bool>)>>,
    consumed: AtomicBool,
}

impl SetupOffer {
    fn decide(&self, code: &str, allow: bool) -> Result<(), AppError> {
        let mut pending = self.pending.lock().map_err(unavailable)?;
        if pending.as_ref().is_none_or(|(value, _)| value != code) {
            return Err(invalid());
        }
        let (_, reply) = pending.take().ok_or_else(invalid)?;
        reply.send(allow).map_err(unavailable)
    }
}

#[derive(Clone)]
struct Lease {
    until: Instant,
    expires: SystemTime,
    cancelled: Arc<AtomicBool>,
    setup: Option<Arc<SetupOffer>>,
    media: bool,
}

impl Lease {
    fn new() -> Self {
        Self {
            until: Instant::now() + LIFETIME,
            expires: SystemTime::now() + LIFETIME,
            cancelled: Arc::default(),
            setup: None,
            media: false,
        }
    }
    fn active(&self) -> bool {
        !self.remaining().is_zero() && !self.cancelled.load(Ordering::Acquire)
    }
    // Instant can pause during suspend. A wall clock change must never extend an invitation.
    fn remaining(&self) -> Duration {
        self.until.saturating_duration_since(Instant::now()).min(
            self.expires
                .duration_since(SystemTime::now())
                .unwrap_or_default(),
        )
    }
    fn check(&self) -> Result<(), AppError> {
        if self.active() {
            Ok(())
        } else {
            Err(unavailable(()))
        }
    }
}

struct Host {
    socket: TcpListener,
    tls: TlsAcceptor,
    token: String,
    invitation: String,
    address: SocketAddrV4,
    pin: String,
}

impl Host {
    fn bind(ip: Ipv4Addr) -> Result<Self, AppError> {
        let socket = TcpListener::bind((ip, 0)).map_err(unavailable)?;
        socket.set_nonblocking(true).map_err(unavailable)?;
        let address = SocketAddrV4::new(ip, socket.local_addr().map_err(unavailable)?.port());
        let identity =
            rcgen::generate_simple_self_signed(vec![ip.to_string()]).map_err(unavailable)?;
        let cert = identity.cert.der().clone();
        let pin = format!("{:x}", Sha256::digest(&cert));
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(identity.key_pair.serialize_der());
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS12])
        .map_err(unavailable)?
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .map_err(unavailable)?;
        config.alpn_protocols = vec![MEDIA.to_vec()];
        let tls = TlsAcceptor::from(Arc::new(config));
        let mut random = [0; 24];
        SystemRandom::new().fill(&mut random).map_err(unavailable)?;
        let token = URL_SAFE_NO_PAD.encode(random);
        let invitation = format!("uclip://{address}/#{pin}.{token}");
        Ok(Self {
            socket,
            tls,
            token,
            invitation,
            address,
            pin,
        })
    }

    fn offer_setup(&mut self, lease: &mut Lease, sync: &SyncService) -> Result<(), AppError> {
        let config = sync.mobile_setup()?;
        lease.setup = Some(Arc::new(SetupOffer {
            profile_hash: Sha256::digest(config.as_slice()).into(),
            ..SetupOffer::default()
        }));
        self.invitation = self.invitation.replace("/#", "/?name=UClip-Setup-1#");
        Ok(())
    }

    async fn serve(self, profile: Profile, lease: Lease, report: Arc<Mutex<Report>>) {
        let Ok(listener) = tokio::net::TcpListener::from_std(self.socket) else {
            return;
        };
        while lease.active() {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let started = Instant::now();
            let transfer = async {
                let mut stream = timeout(Duration::from_secs(5), self.tls.accept(stream))
                    .await
                    .map_err(unavailable)?
                    .map_err(unavailable)?;
                let mut transfer = lease.clone();
                transfer.media = stream.get_ref().1.alpn_protocol() == Some(MEDIA);
                transfer.until = transfer.until.min(started + TRANSFER);
                protocol::exchange(
                    &mut stream,
                    &self.token,
                    &profile,
                    transfer,
                    protocol::Side::Host,
                )
                .await
            };
            let result = timeout(TRANSFER, transfer)
                .await
                .map_err(unavailable)
                .and_then(|result| result);
            let Ok(mut report) = report.lock() else { break };
            match result {
                Ok(_)
                    if !report.setup_sent
                        && lease
                            .setup
                            .as_ref()
                            .is_some_and(|offer| offer.consumed.load(Ordering::Acquire)) =>
                {
                    report.setup_sent = true;
                    report.error = None;
                }
                Ok((sent, merged)) => {
                    report.successes += 1;
                    report.sent = sent;
                    report.added = merged.added;
                    report.deferred = merged.deferred;
                    report.error = None;
                }
                Err(error) => report.error = Some(error.code),
            }
        }
    }
}

#[derive(Serialize)]
pub struct Invitation {
    id: String,
    png: String,
    address: SocketAddrV4,
    addresses: Vec<Ipv4Addr>,
    pin: String,
}

#[derive(Serialize, Default, Clone)]
pub struct Report {
    remaining: u64,
    successes: usize,
    sent: usize,
    added: usize,
    deferred: usize,
    error: Option<ErrorCode>,
    setup_code: Option<String>,
    setup_sent: bool,
}

struct Session {
    address: SocketAddrV4,
    png: Vec<u8>,
    id: String,
    lease: Lease,
    report: Arc<Mutex<Report>>,
    task: tauri::async_runtime::JoinHandle<()>,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.lease.cancelled.store(true, Ordering::Release);
        self.task.abort();
    }
}

#[derive(Default)]
pub struct Sessions(Mutex<Option<Session>>, Mutex<Option<client::Target>>);

impl Sessions {
    pub(crate) fn png(&self, id: &str) -> Result<Vec<u8>, AppError> {
        self.0
            .lock()
            .map_err(unavailable)?
            .as_ref()
            .filter(|s| s.id == id && s.lease.active())
            .map(|s| s.png.clone())
            .ok_or_else(invalid)
    }
}

#[tauri::command]
pub fn start_device_sync(
    state: State<'_, AppState>,
    sessions: State<'_, Sessions>,
    ip: Option<Ipv4Addr>,
    include_config: Option<bool>,
) -> Result<Invitation, AppError> {
    let mut slot = sessions.0.lock().map_err(unavailable)?;
    let profile = Profile::load(&state)?;
    let addresses = addresses()?;
    let ip = ip
        .or_else(|| addresses.first().copied())
        .filter(|ip| addresses.contains(ip))
        .ok_or_else(|| AppError::new(ErrorCode::SyncConnection))?;
    let mut host = Host::bind(ip)?;
    let mut lease = Lease::new();
    if include_config == Some(true) {
        host.offer_setup(&mut lease, profile.sync.as_ref().ok_or_else(invalid)?)?;
    }
    let png = crate::sync_qr::render_png(&host.invitation)?;
    let invitation = Invitation {
        id: Uuid::new_v4().to_string(),
        png: STANDARD.encode(&png),
        address: host.address,
        addresses,
        pin: host.pin[..12].to_owned(),
    };
    let report = Arc::default();
    let run = host.serve(profile, lease.clone(), Arc::clone(&report));
    let task = tauri::async_runtime::spawn(async move {
        let _ = timeout(LIFETIME, run).await;
    });
    *slot = Some(Session {
        address: invitation.address,
        png,
        id: invitation.id.clone(),
        lease,
        report,
        task,
    });
    Ok(invitation)
}

#[tauri::command]
pub fn device_sync_status(
    sessions: State<'_, Sessions>,
    id: String,
) -> Result<Option<Report>, AppError> {
    let mut slot = sessions.0.lock().map_err(unavailable)?;
    let Some(session) = slot.as_ref().filter(|s| s.id == id) else {
        let mut target = sessions.1.lock().map_err(unavailable)?;
        if let Some(peer) = target.as_ref().filter(|p| p.id == id) {
            if peer.lease.active() {
                return Ok(Some(Report {
                    remaining: peer.lease.remaining().as_secs() + 1,
                    ..Report::default()
                }));
            }
            *target = None;
        }
        return Ok(None);
    };
    if !session.lease.active() || session.task.inner().is_finished() {
        *slot = None;
        return Ok(None);
    }
    let mut report = session.report.lock().map_err(unavailable)?.clone();
    report.remaining = session.lease.remaining().as_secs() + 1;
    if let Some(offer) = &session.lease.setup {
        let pending = offer.pending.lock().map_err(unavailable)?;
        report.setup_code = pending
            .as_ref()
            .filter(|(_, reply)| !reply.is_closed())
            .map(|(code, _)| code.clone());
    }
    Ok(Some(report))
}

#[tauri::command]
pub fn review_device_setup(
    sessions: State<'_, Sessions>,
    id: String,
    code: String,
    allow: bool,
) -> Result<(), AppError> {
    let slot = sessions.0.lock().map_err(unavailable)?;
    let offer = slot
        .as_ref()
        .filter(|session| session.id == id && session.lease.active())
        .and_then(|session| session.lease.setup.as_ref())
        .ok_or_else(invalid)?;
    offer.decide(&code, allow)
}

#[tauri::command]
pub fn stop_device_sync(sessions: State<'_, Sessions>, id: String) -> Result<(), AppError> {
    let mut slot = sessions.0.lock().map_err(unavailable)?;
    if slot.as_ref().is_some_and(|s| s.id == id) {
        *slot = None;
    }
    let mut target = sessions.1.lock().map_err(unavailable)?;
    if target.as_ref().is_some_and(|t| t.id == id) {
        *target = None;
    }
    Ok(())
}

pub fn window_event(window: &tauri::Window, event: &WindowEvent) {
    if window.label() == "settings"
        && matches!(
            event,
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
        )
    {
        if let Ok(mut target) = window.state::<Sessions>().1.lock() {
            *target = None;
        }
        if let Ok(mut slot) = window.state::<Sessions>().0.lock() {
            *slot = None;
        }
    }
}

#[cfg(test)]
mod tests;
