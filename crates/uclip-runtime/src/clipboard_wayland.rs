//! Wayland clipboard backend over ext-data-control, falling back to wlr-data-control.
//!
//! The object lives on the clipboard actor thread. Events are only processed
//! by explicit roundtrips (`generation`, `read`, `write`, `owns_selection`).
//! Consumer pipes are written by short-lived bounded worker threads and every
//! pipe operation has a deadline. Selection contents are fetched on demand.
use crate::clipboard::{linux_payload, sensitive, Captured, CLI_MARKER, MARKER};
use rustix::{
    event::{poll, PollFd, PollFlags},
    fs::{fcntl_getfl, fcntl_setfl, OFlags, Timespec},
    io::Errno,
    net::{
        recvmsg, sockopt::set_socket_passcred, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags,
    },
    pipe::{pipe_with, PipeFlags},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    io::IoSliceMut,
    mem::MaybeUninit,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    os::unix::net::UnixStream,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uclip_core::{AppError, ClipPayload, ErrorCode};
use wayland_client::{
    backend::ObjectId,
    globals::{registry_queue_init, GlobalList, GlobalListContents},
    protocol::{wl_registry::WlRegistry, wl_seat::WlSeat},
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
};
use wayland_protocols::ext::data_control::v1::client::{
    ext_data_control_device_v1 as ext_device, ext_data_control_manager_v1 as ext_manager,
    ext_data_control_offer_v1 as ext_offer, ext_data_control_source_v1 as ext_source,
};
use wayland_protocols_wlr::data_control::v1::client::{
    zwlr_data_control_device_v1 as wlr_device, zwlr_data_control_manager_v1 as wlr_manager,
    zwlr_data_control_offer_v1 as wlr_offer, zwlr_data_control_source_v1 as wlr_source,
};

const READ_TIMEOUT: Duration = Duration::from_millis(1200);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const SENSITIVE_PROBE_BYTES: usize = 4096;
const MAX_WRITERS: usize = 8;
const MAX_MIMES: usize = 128;
const MAX_MIME_BYTES: usize = 256;
static WRITERS: AtomicUsize = AtomicUsize::new(0);

fn error() -> AppError {
    AppError::new(ErrorCode::Clipboard)
}

fn restricted() -> AppError {
    AppError::new(ErrorCode::Restricted)
}

#[derive(Clone)]
enum Offer {
    Ext(ext_offer::ExtDataControlOfferV1),
    Wlr(wlr_offer::ZwlrDataControlOfferV1),
}

impl Offer {
    fn id(&self) -> ObjectId {
        match self {
            Self::Ext(offer) => offer.id(),
            Self::Wlr(offer) => offer.id(),
        }
    }
    fn receive(&self, mime: &str, fd: BorrowedFd) {
        match self {
            Self::Ext(offer) => offer.receive(mime.to_owned(), fd),
            Self::Wlr(offer) => offer.receive(mime.to_owned(), fd),
        }
    }
    fn destroy(&self) {
        match self {
            Self::Ext(offer) => offer.destroy(),
            Self::Wlr(offer) => offer.destroy(),
        }
    }
}

enum Source {
    Ext(ext_source::ExtDataControlSourceV1),
    Wlr(wlr_source::ZwlrDataControlSourceV1),
}

impl Source {
    fn offer(&self, mime: &str) {
        match self {
            Self::Ext(source) => source.offer(mime.to_owned()),
            Self::Wlr(source) => source.offer(mime.to_owned()),
        }
    }
    fn destroy(&self) {
        match self {
            Self::Ext(source) => source.destroy(),
            Self::Wlr(source) => source.destroy(),
        }
    }
}

enum Backend {
    Ext(
        ext_manager::ExtDataControlManagerV1,
        ext_device::ExtDataControlDeviceV1,
    ),
    Wlr(
        wlr_manager::ZwlrDataControlManagerV1,
        wlr_device::ZwlrDataControlDeviceV1,
    ),
}

impl Backend {
    fn source(&self, qh: &QueueHandle<State>, token: u64) -> Source {
        match self {
            Self::Ext(manager, _) => Source::Ext(manager.create_data_source(qh, token)),
            Self::Wlr(manager, _) => Source::Wlr(manager.create_data_source(qh, token)),
        }
    }
    fn set_selection(&self, source: &Source) {
        match (self, source) {
            (Self::Ext(_, device), Source::Ext(source)) => device.set_selection(Some(source)),
            (Self::Wlr(_, device), Source::Wlr(source)) => device.set_selection(Some(source)),
            _ => {}
        }
    }
}

struct Active {
    token: u64,
    source: Source,
    data: HashMap<String, Arc<Vec<u8>>>,
}

#[derive(Default)]
struct State {
    /// MIME types of offers that have not been selected yet.
    pending: HashMap<ObjectId, Option<Vec<String>>>,
    primary_only: bool,
    selection: Option<(Offer, Vec<String>)>,
    generation: u64,
    finished: bool,
    next_token: u64,
    active: Option<Active>,
}

impl State {
    fn select(&mut self, offer: Option<Offer>) {
        if let Some((old, _)) = self.selection.take() {
            old.destroy();
        }
        self.selection = offer.map(|offer| {
            let formats = self
                .pending
                .remove(&offer.id())
                .flatten()
                .unwrap_or_default();
            (offer, formats)
        });
        self.generation += 1;
    }

    fn discard(&mut self, offer: &Offer) {
        self.pending.remove(&offer.id());
        offer.destroy();
    }

    fn announce(&mut self, offer: &Offer, mime: String) {
        // Never truncate a list that could end with a password-manager hint.
        if let Some(slot @ Some(_)) = self.pending.get_mut(&offer.id()) {
            if let Some(formats) = slot
                .as_mut()
                .filter(|v| v.len() < MAX_MIMES && mime.len() <= MAX_MIME_BYTES)
            {
                formats.push(mime);
            } else {
                *slot = None;
            }
        }
    }

    fn send(&self, token: u64, mime: &str, fd: OwnedFd) {
        let data = self
            .active
            .as_ref()
            .filter(|active| active.token == token)
            .and_then(|active| active.data.get(mime));
        if let Some(data) = data {
            spawn_writer(fd, Arc::clone(data));
        }
    }

    fn cancel(&mut self, token: u64) {
        if self.active.as_ref().is_some_and(|a| a.token == token) {
            if let Some(active) = self.active.take() {
                active.source.destroy();
            }
        }
    }
}

macro_rules! data_control {
    ($bind:ident, $variant:ident, $device:ident :: $Device:ident, $offer:ident :: $Offer:ident,
     $source:ident :: $Source:ident, $manager:ident :: $Manager:ident) => {
        fn $bind(
            globals: &GlobalList,
            qh: &QueueHandle<State>,
            seat: &WlSeat,
            version: u32,
        ) -> Option<Backend> {
            let manager: $manager::$Manager = globals.bind(qh, version..=version, ()).ok()?;
            let device = manager.get_data_device(seat, qh, ());
            Some(Backend::$variant(manager, device))
        }

        impl Dispatch<$manager::$Manager, ()> for State {
            fn event(
                _: &mut Self,
                _: &$manager::$Manager,
                _: $manager::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }

        impl Dispatch<$device::$Device, ()> for State {
            fn event(
                state: &mut Self,
                _: &$device::$Device,
                event: $device::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $device::Event::DataOffer { id } => {
                        state.pending.insert(id.id(), Some(Vec::new()));
                    }
                    $device::Event::Selection { id } if !state.primary_only => state.select(id.map(Offer::$variant)),
                    $device::Event::PrimarySelection { id } if state.primary_only => state.select(id.map(Offer::$variant)),
                    $device::Event::Selection { id: Some(id) } => state.discard(&Offer::$variant(id)),
                    $device::Event::PrimarySelection { id: Some(id) } => state.discard(&Offer::$variant(id)),
                    $device::Event::Finished => state.finished = true,
                    _ => {}
                }
            }
            wayland_client::event_created_child!(State, $device::$Device, [
                $device::EVT_DATA_OFFER_OPCODE => ($offer::$Offer, ()),
            ]);
        }

        impl Dispatch<$offer::$Offer, ()> for State {
            fn event(
                state: &mut Self,
                offer: &$offer::$Offer,
                event: $offer::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $offer::Event::Offer { mime_type } = event {
                    state.announce(&Offer::$variant(offer.clone()), mime_type);
                }
            }
        }

        impl Dispatch<$source::$Source, u64> for State {
            fn event(
                state: &mut Self,
                _: &$source::$Source,
                event: $source::Event,
                token: &u64,
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match event {
                    $source::Event::Send { mime_type, fd } => state.send(*token, &mime_type, fd),
                    $source::Event::Cancelled => state.cancel(*token),
                    _ => {}
                }
            }
        }
    };
}

data_control!(
    bind_ext,
    Ext,
    ext_device::ExtDataControlDeviceV1,
    ext_offer::ExtDataControlOfferV1,
    ext_source::ExtDataControlSourceV1,
    ext_manager::ExtDataControlManagerV1
);
data_control!(
    bind_wlr,
    Wlr,
    wlr_device::ZwlrDataControlDeviceV1,
    wlr_offer::ZwlrDataControlOfferV1,
    wlr_source::ZwlrDataControlSourceV1,
    wlr_manager::ZwlrDataControlManagerV1
);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: <WlRegistry as Proxy>::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

struct Inner {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    backend: Backend,
}

impl Inner {
    fn pump(&mut self) -> Result<(), AppError> {
        self.queue.roundtrip(&mut self.state).map_err(|_| error())?;
        if self.state.finished {
            return Err(error());
        }
        Ok(())
    }
}

pub struct Wayland {
    inner: RefCell<Inner>,
}

impl Wayland {
    pub fn new() -> Result<Self, AppError> {
        Self::connect(false)
    }

    fn connect(primary_only: bool) -> Result<Self, AppError> {
        let conn = Connection::connect_to_env().map_err(|_| error())?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn).map_err(|_| error())?;
        let qh = queue.handle();
        let seat: WlSeat = globals.bind(&qh, 1..=1, ()).map_err(|_| restricted())?;
        let backend = bind_ext(&globals, &qh, &seat, 1)
            .or_else(|| bind_wlr(&globals, &qh, &seat, if primary_only { 2 } else { 1 }))
            .ok_or_else(restricted)?;
        let mut state = State {
            primary_only,
            ..State::default()
        };
        queue.roundtrip(&mut state).map_err(|_| error())?;
        if state.finished {
            return Err(error());
        }
        // The selection that existed before startup is not a new capture.
        state.generation = 0;
        Ok(Self {
            inner: RefCell::new(Inner {
                conn,
                queue,
                state,
                backend,
            }),
        })
    }

    /// Use a fresh connection for an explicit selection gesture. Only this
    /// connection accepts primary offers, and it never processes CLIPBOARD.
    pub fn primary_text(limit: usize) -> Result<Option<Vec<u8>>, AppError> {
        let Ok(reader) = Self::connect(true) else {
            return Ok(None);
        };
        let Some((offer, formats)) = reader.inner.borrow().state.selection.clone() else {
            return Ok(None);
        };
        let conn = reader.inner.borrow().conn.clone();
        if formats.iter().any(|f| f == MARKER || f == CLI_MARKER)
            || sensitive(&formats, |mime| {
                receive(&conn, &offer, mime, SENSITIVE_PROBE_BYTES)
            })
        {
            return Err(restricted());
        }
        let mime = [
            "text/plain;charset=utf-8",
            "text/plain;charset=UTF-8",
            "UTF8_STRING",
            "text/plain",
        ]
        .into_iter()
        .find(|mime| formats.iter().any(|f| f == mime))
        .ok_or_else(restricted)?;
        let bytes = receive(&conn, &offer, mime, limit)?;
        if reader.generation()? != 0 {
            return Err(restricted());
        }
        Ok(Some(bytes))
    }

    pub fn generation(&self) -> Result<u64, AppError> {
        let mut inner = self.inner.borrow_mut();
        inner.pump()?;
        Ok(inner.state.generation)
    }

    pub fn read(&self, expected: u64) -> Result<Option<Captured>, AppError> {
        let (conn, offer, formats) = {
            let mut inner = self.inner.borrow_mut();
            inner.pump()?;
            let Some((offer, formats)) = inner.state.selection.clone() else {
                return Ok(None);
            };
            if inner.state.generation != expected {
                return Ok(None);
            }
            (inner.conn.clone(), offer, formats)
        };
        if formats.iter().any(|f| f == MARKER || f == CLI_MARKER) {
            return Ok(None);
        }
        let buffer = |mime: &str, limit: usize| receive(&conn, &offer, mime, limit);
        if sensitive(&formats, |mime| buffer(mime, SENSITIVE_PROBE_BYTES)) {
            return Ok(None);
        }
        // Only inspect the sender of an accepted payload, never a sensitivity
        // probe or a primary selection. The active window can be unrelated.
        let source = Cell::new(None);
        let Some(payload) = linux_payload(&formats, |mime, limit| {
            let (bytes, application) = receive_payload(&conn, &offer, mime, limit)?;
            source.set(application);
            Ok(bytes)
        })?
        else {
            return Ok(None);
        };
        let rich = if matches!(payload, ClipPayload::Text(_)) {
            crate::clipboard::rich_formats(&formats, buffer)
        } else {
            Default::default()
        };
        if self.generation()? != expected {
            return Ok(None);
        }
        payload.validate()?;
        Ok(Some(Captured {
            formats: rich,
            payload,
            source_app: source.into_inner(),
        }))
    }

    /// Publishes `payload` plus a `format` entry carrying `marker`.
    pub fn write(&self, payload: ClipPayload, format: &str, marker: &[u8]) -> Result<(), AppError> {
        self.write_rich(payload, format, marker, Default::default())
    }
    pub fn write_rich(
        &self,
        payload: ClipPayload,
        format: &str,
        marker: &[u8],
        rich: uclip_core::workflow::Formats,
    ) -> Result<(), AppError> {
        let mut data = source_data(payload, format, marker)?;
        add_formats(&mut data, rich);
        let mut guard = self.inner.borrow_mut();
        let inner = &mut *guard;
        inner.state.next_token += 1;
        let token = inner.state.next_token;
        let source = inner.backend.source(&inner.queue.handle(), token);
        for mime in data.keys() {
            source.offer(mime);
        }
        inner.backend.set_selection(&source);
        if let Some(old) = inner.state.active.replace(Active {
            token,
            source,
            data,
        }) {
            old.source.destroy();
        }
        inner.pump()?;
        if inner
            .state
            .active
            .as_ref()
            .is_some_and(|a| a.token == token)
        {
            Ok(())
        } else {
            Err(error())
        }
    }

    /// A short-lived CLI delegates ownership to a helper with no other work.
    /// Sleep in dispatch until a consumer requests data or a new owner takes over.
    pub fn serve(&self) {
        let mut guard = self.inner.borrow_mut();
        let inner = &mut *guard;
        while inner.state.active.is_some() && !inner.state.finished {
            if inner.queue.blocking_dispatch(&mut inner.state).is_err() {
                break;
            }
        }
    }

    pub fn owns_selection(&self) -> Result<bool, AppError> {
        let mut inner = self.inner.borrow_mut();
        inner.pump()?;
        Ok(inner.state.active.is_some())
    }

    /// The exact bytes published by this actor. Never fetch another owner's offer.
    pub fn owned_text(&self) -> Result<Option<Arc<Vec<u8>>>, AppError> {
        let mut inner = self.inner.borrow_mut();
        inner.pump()?;
        Ok(inner
            .state
            .active
            .as_ref()
            .and_then(|active| active.data.get("text/plain;charset=utf-8"))
            .cloned())
    }
}

pub fn add_formats(data: &mut HashMap<String, Arc<Vec<u8>>>, rich: uclip_core::workflow::Formats) {
    if let Some(html) = rich.html {
        data.insert("text/html".into(), Arc::new(html.into_bytes()));
    }
    if let Some(rtf) = rich.rtf {
        data.insert("text/rtf".into(), Arc::new(rtf));
    }
}
pub fn source_data(
    payload: ClipPayload,
    format: &str,
    marker: &[u8],
) -> Result<HashMap<String, Arc<Vec<u8>>>, AppError> {
    payload.validate()?;
    let mut data = HashMap::new();
    let mut add = |mimes: &[&str], bytes: Vec<u8>| {
        let bytes = Arc::new(bytes);
        for mime in mimes {
            data.insert((*mime).to_owned(), Arc::clone(&bytes));
        }
    };
    match payload {
        ClipPayload::Text(text) => add(
            &["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"],
            text.into_bytes(),
        ),
        ClipPayload::Files(paths) => {
            let mut list = String::new();
            for path in paths {
                let url = url::Url::from_file_path(&path)
                    .map_err(|_| AppError::new(ErrorCode::InvalidInput))?;
                list.push_str(url.as_str());
                list.push_str("\r\n");
            }
            add(&["text/uri-list"], list.into_bytes());
        }
        ClipPayload::Image {
            width,
            height,
            rgba,
        } => add(
            &["image/png"],
            crate::clipboard_native::png(width, height, rgba)?,
        ),
    }
    add(&[format], marker.to_vec());
    Ok(data)
}

/// Waits until `fd` is ready for `flags`; false on timeout or poll failure.
fn wait(fd: impl AsFd, flags: PollFlags, deadline: Instant) -> bool {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        let timeout = Timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        match poll(&mut [PollFd::new(&fd, flags)], Some(&timeout)) {
            Ok(0) | Err(Errno::INTR) => {}
            Ok(_) => return true,
            Err(_) => return false,
        }
    }
}

/// Reads until EOF, failing on timeout or when more than `limit` bytes arrive.
fn read_limited(fd: OwnedFd, limit: usize, deadline: Instant) -> Result<Vec<u8>, AppError> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        if !wait(&fd, PollFlags::IN, deadline) {
            return Err(error());
        }
        match rustix::io::read(&fd, &mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) if out.len() + n > limit => {
                return Err(AppError::new(ErrorCode::LimitExceeded));
            }
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(Errno::INTR | Errno::AGAIN) => {}
            Err(_) => return Err(error()),
        }
    }
}

fn receive(
    conn: &Connection,
    offer: &Offer,
    mime: &str,
    limit: usize,
) -> Result<Vec<u8>, AppError> {
    let (reader, writer) = pipe_with(PipeFlags::CLOEXEC).map_err(|_| error())?;
    offer.receive(mime, writer.as_fd());
    conn.flush().map_err(|_| error())?;
    drop(writer);
    read_limited(reader, limit, Instant::now() + READ_TIMEOUT)
}

// The compositor passes our writable FD to the provider. A private Unix stream
// supports the same write/close contract as a pipe, with Linux SCM_CREDENTIALS
// identifying the process that actually wrote the data (not the socket creator).
fn receive_payload(
    conn: &Connection,
    offer: &Offer,
    mime: &str,
    limit: usize,
) -> Result<(Vec<u8>, Option<String>), AppError> {
    let Some((reader, writer)) = UnixStream::pair()
        .ok()
        .filter(|(reader, _)| set_socket_passcred(reader, true).is_ok())
    else {
        return receive(conn, offer, mime, limit).map(|bytes| (bytes, None));
    };
    offer.receive(mime, writer.as_fd());
    conn.flush().map_err(|_| error())?;
    drop(writer);
    let deadline = Instant::now() + READ_TIMEOUT;
    let application = sender_application(&reader, deadline);
    Ok((read_limited(reader.into(), limit, deadline)?, application))
}

fn sender_application(reader: &UnixStream, deadline: Instant) -> Option<String> {
    if !wait(reader, PollFlags::IN, deadline) || rustix::io::ioctl_fionread(reader).ok()? == 0 {
        return None;
    }
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmCredentials(1))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    // Peek one byte. Missing metadata must not consume or invalidate the payload.
    let received = recvmsg(
        reader,
        &mut [IoSliceMut::new(&mut [0])],
        &mut control,
        RecvFlags::PEEK | RecvFlags::DONTWAIT | RecvFlags::CMSG_CLOEXEC,
    )
    .ok()?;
    if received.bytes != 1 {
        return None;
    }
    let sender = control.drain().find_map(|entry| match entry {
        RecvAncillaryMessage::ScmCredentials(cred) => Some(cred),
        _ => None,
    })?;
    if sender.uid != rustix::process::getuid() || sender.pid == rustix::process::getpid() {
        return None;
    }
    let executable = std::fs::read_link(format!("/proc/{}/exe", sender.pid.as_raw_pid())).ok()?;
    // Only the executable's base name may be stored. A relay cannot tell us
    // which application originally supplied its data.
    let name = executable.file_name()?.to_str()?.trim();
    if name.is_empty()
        || name.len() > 256
        || name.chars().any(char::is_control)
        || matches!(
            name,
            "kwin_wayland" | "Xwayland" | "plasmashell" | "klipper" | "wl-clipboard-history"
        )
    {
        return None;
    }
    Some(name.to_owned())
}

/// Writes all of `data` without ever blocking past `deadline`; closes `fd`.
fn write_all(fd: OwnedFd, data: &[u8], deadline: Instant) {
    let Ok(flags) = fcntl_getfl(&fd) else { return };
    if fcntl_setfl(&fd, flags | OFlags::NONBLOCK).is_err() {
        return;
    }
    let mut rest = data;
    while !rest.is_empty() {
        match rustix::io::write(&fd, rest) {
            Ok(0) => return,
            Ok(n) => rest = &rest[n..],
            Err(Errno::INTR) => {}
            Err(Errno::AGAIN) => {
                if !wait(&fd, PollFlags::OUT, deadline) {
                    return;
                }
            }
            Err(_) => return,
        }
    }
}

struct WriterSlot;

impl Drop for WriterSlot {
    fn drop(&mut self) {
        WRITERS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Serves one paste request on a bounded worker; excess requests are dropped (fd closed).
fn spawn_writer(fd: OwnedFd, data: Arc<Vec<u8>>) {
    if WRITERS.fetch_add(1, Ordering::AcqRel) >= MAX_WRITERS {
        WRITERS.fetch_sub(1, Ordering::AcqRel);
        return;
    }
    let slot = WriterSlot;
    let _ = thread::Builder::new()
        .name("uclip-wayland-write".into())
        .spawn(move || {
            let _slot = slot;
            write_all(fd, &data, Instant::now() + WRITE_TIMEOUT);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe() -> (OwnedFd, OwnedFd) {
        pipe_with(PipeFlags::CLOEXEC).unwrap()
    }

    fn soon(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn payload_credentials_identify_writer_without_consuming_data() {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let (reader, writer) = UnixStream::pair().unwrap();
        set_socket_passcred(&reader, true).unwrap();
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(OwnedFd::from(writer))
            .spawn()
            .unwrap();
        child.stdin.as_mut().unwrap().write_all(b"payload").unwrap();
        let source = sender_application(&reader, soon(3000));
        assert!(child.wait().unwrap().success());
        assert_eq!(source.as_deref(), Some("cat"));
        assert_eq!(
            read_limited(reader.into(), 7, soon(1000)).unwrap(),
            b"payload"
        );
    }

    #[test]
    fn missing_or_self_credentials_do_not_affect_stream_limits() {
        for passcred in [true, false] {
            let (reader, writer) = UnixStream::pair().unwrap();
            set_socket_passcred(&reader, passcred).unwrap();
            rustix::io::write(&writer, b"abcd").unwrap();
            drop(writer);
            assert_eq!(sender_application(&reader, soon(1000)), None);
            assert_eq!(
                read_limited(reader.into(), 3, soon(1000)).unwrap_err().code,
                ErrorCode::LimitExceeded
            );
        }
        let (reader, writer) = UnixStream::pair().unwrap();
        set_socket_passcred(&reader, true).unwrap();
        drop(writer);
        assert_eq!(sender_application(&reader, soon(1000)), None);
    }

    #[test]
    fn text_is_offered_with_aliases_and_marker() {
        let data = source_data(ClipPayload::Text("hi".into()), MARKER, b"1").unwrap();
        for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
            assert_eq!(data[mime].as_slice(), b"hi");
        }
        assert_eq!(data[MARKER].as_slice(), b"1");
    }

    #[test]
    fn files_are_offered_as_uri_list() {
        let data =
            source_data(ClipPayload::Files(vec!["/tmp/a b".into()]), CLI_MARKER, b"").unwrap();
        assert_eq!(data["text/uri-list"].as_slice(), b"file:///tmp/a%20b\r\n");
        assert!(data.contains_key(CLI_MARKER));
        assert!(source_data(ClipPayload::Files(vec!["rel".into()]), MARKER, b"").is_err());
    }

    #[test]
    fn image_is_offered_as_png() {
        let image = ClipPayload::Image {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 4],
        };
        let data = source_data(image, MARKER, b"").unwrap();
        assert!(data["image/png"].starts_with(b"\x89PNG"));
    }

    #[test]
    fn large_payload_reaches_slow_reader() {
        let (reader, writer) = pipe();
        let data = vec![7u8; 1 << 20];
        let sent = data.clone();
        let handle = thread::spawn(move || write_all(writer, &sent, soon(5000)));
        let got = read_limited(reader, data.len(), soon(5000)).unwrap();
        handle.join().unwrap();
        assert_eq!(got, data);
    }

    #[test]
    fn writer_gives_up_when_nobody_reads() {
        let (_reader, writer) = pipe();
        let start = Instant::now();
        write_all(writer, &vec![0u8; 1 << 22], soon(100));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn reader_enforces_limit_and_timeout() {
        let (reader, writer) = pipe();
        rustix::io::write(&writer, &[0u8; 10]).unwrap();
        drop(writer);
        assert!(read_limited(reader, 9, soon(1000)).is_err());

        let (reader, _writer) = pipe();
        let start = Instant::now();
        assert!(read_limited(reader, 9, soon(100)).is_err());
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn writer_slots_are_bounded_and_released() {
        let before = WRITERS.load(Ordering::Acquire);
        let (_reader, writer) = pipe();
        spawn_writer(writer, Arc::new(vec![1]));
        let start = Instant::now();
        while WRITERS.load(Ordering::Acquire) > before && start.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(WRITERS.load(Ordering::Acquire) <= before);
    }
}
