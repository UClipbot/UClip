//! A scan pins the exact short-lived server certificate. Rustls still verifies
//! the peer's handshake signature before any invitation or inventory is sent.
use super::{invalid, is_hash, protocol, unavailable, Lease, Profile, Report, Sessions, TRANSFER};
use crate::AppState;
use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{ring::default_provider, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime},
    DigitallySignedStruct, Error, SignatureScheme,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    net::SocketAddrV4,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::State;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::TlsConnector;
use uclip_core::{AppError, ErrorCode};
use uuid::Uuid;

#[derive(Debug, Clone)]
struct Fingerprint(String);
impl ServerCertVerifier for Fingerprint {
    fn verify_server_cert(
        &self,
        leaf: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if format!("{:x}", Sha256::digest(leaf.as_ref())) != self.0 {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(
            message,
            cert,
            sig,
            &default_provider().signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        sig: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(
            message,
            cert,
            sig,
            &default_provider().signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Clone)]
pub(super) struct Peer {
    pub(super) address: SocketAddrV4,
    pin: Fingerprint,
    token: String,
}

impl Peer {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() > 512 {
            return None;
        }
        let (address, auth) = text.strip_prefix("uclip://")?.split_once('#')?;
        let (pin, token) = auth.split_once('.')?;
        if !is_hash(pin)
            || token.len() != 32
            || !token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            return None;
        }
        let address = match address.split_once('?') {
            Some((host, query))
                if query.starts_with("name=")
                    && query.len() > 5
                    && !query.contains('&')
                    && !query.chars().any(char::is_control) =>
            {
                host
            }
            Some(_) => return None,
            None => address,
        };
        let address: SocketAddrV4 = address.strip_suffix('/').unwrap_or(address).parse().ok()?;
        if address.port() == 0 {
            return None;
        }
        Some(Self {
            address,
            pin: Fingerprint(pin.into()),
            token: token.into(),
        })
    }

    pub(super) async fn connect(
        &self,
        profile: &Profile,
        mut lease: Lease,
    ) -> Result<Report, AppError> {
        if !(self.address.ip().is_private() || (cfg!(test) && self.address.ip().is_loopback())) {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        lease.check()?;
        lease.until = lease.until.min(Instant::now() + TRANSFER);
        let mut config = rustls::ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS12])
            .map_err(unavailable)?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(self.pin.clone()))
            .with_no_client_auth();
        config.alpn_protocols = vec![super::MEDIA.to_vec()];
        let tls = TlsConnector::from(Arc::new(config));
        let stream = timeout(Duration::from_secs(5), TcpStream::connect(self.address))
            .await
            .map_err(unavailable)?
            .map_err(unavailable)?;
        let mut socket = tls
            .connect(ServerName::IpAddress((*self.address.ip()).into()), stream)
            .await
            .map_err(|err| {
                match err
                    .get_ref()
                    .and_then(|cause| cause.downcast_ref::<rustls::Error>())
                {
                    Some(rustls::Error::InvalidCertificate(_)) => {
                        AppError::new(ErrorCode::SyncCertificate)
                    }
                    _ => AppError::new(ErrorCode::SyncConnection),
                }
            })?;
        lease.media = socket.get_ref().1.alpn_protocol() == Some(super::MEDIA);
        let (sent, merged) = protocol::exchange(
            &mut socket,
            &self.token,
            profile,
            lease,
            protocol::Side::Client,
        )
        .await?;
        Ok(Report {
            sent,
            added: merged.added,
            deferred: merged.deferred,
            successes: 1,
            ..Report::default()
        })
    }
}

#[derive(Serialize)]
pub struct Preview {
    id: String,
    address: SocketAddrV4,
    pin: String,
}

pub(super) struct Target {
    pub(super) id: String,
    peer: Peer,
    pub(super) lease: Lease,
    task: Option<tokio::task::AbortHandle>,
}
impl Drop for Target {
    fn drop(&mut self) {
        self.lease
            .cancelled
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

impl Sessions {
    pub(crate) fn preview(&self, text: &str) -> Result<Preview, AppError> {
        let peer = Peer::parse(text).ok_or_else(invalid)?;
        if !peer.address.ip().is_private() {
            return Err(AppError::new(ErrorCode::Restricted));
        }
        let host = self.0.lock().map_err(unavailable)?;
        if host.as_ref().is_some_and(|s| s.address == peer.address) {
            return Err(AppError::new(ErrorCode::Conflict));
        }
        let id = Uuid::new_v4().to_string();
        let preview = Preview {
            id: id.clone(),
            address: peer.address,
            pin: peer.pin.0[..12].into(),
        };
        *self.1.lock().map_err(unavailable)? = Some(Target {
            id,
            peer,
            lease: Lease::new(),
            task: None,
        });
        Ok(preview)
    }
}

#[tauri::command]
pub async fn connect_device_sync(
    state: State<'_, AppState>,
    sessions: State<'_, Sessions>,
    id: String,
) -> Result<Report, AppError> {
    let profile = Profile::load(&state)?;
    let task = {
        let mut slot = sessions.1.lock().map_err(unavailable)?;
        let target = slot
            .as_mut()
            .filter(|t| t.id == id && t.lease.active())
            .ok_or_else(|| AppError::new(ErrorCode::NotFound))?;
        if target.task.as_ref().is_some_and(|t| !t.is_finished()) {
            return Err(AppError::new(ErrorCode::Busy));
        }
        let peer = target.peer.clone();
        let lease = target.lease.clone();
        let task = tauri::async_runtime::spawn(async move {
            timeout(
                TRANSFER.min(lease.remaining()),
                peer.connect(&profile, lease),
            )
            .await
            .map_err(unavailable)?
        });
        target.task = Some(task.inner().abort_handle());
        task
    };
    task.await.map_err(unavailable)?
}
