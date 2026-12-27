use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

use rustls::{
    pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer},
    ServerConfig, ServerConnection, StreamOwned,
};
use serde_json::{json, Value};
use uclip_core::{
    AppError, ClipPayload, CoreService, ErrorCode, SyncArchiveState, SyncRemoteInput,
    SyncRemoteSettings, UpdateSync,
};
use url::Url;

use super::{
    archive::{Archive, ArchiveCache, ArchiveStore, Area},
    cloud_http::CloudHttp,
    credentials::testing::MemoryCredentialStore,
    google_drive::GoogleDrive,
    one_drive::OneDrive,
    transport::{block, reconcile},
    CloudConnector, Profile, SyncService,
};

// Test-only self-signed CA and localhost/127.0.0.1 leaf certificate (valid 2020-2095).
const TEST_CA_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIBZTCCAQqgAwIBAgICEAAwCgYIKoZIzj0EAwIwGDEWMBQGA1UEAwwNVUNsaXAg
VGVzdCBDQTAgFw0yMDAxMDEwMDAwMDBaGA8yMDk1MDEwMTAwMDAwMFowGDEWMBQG
A1UEAwwNVUNsaXAgVGVzdCBDQTBZMBMGByqGSM49AgEGCCqGSM49AwEHA0IABMwb
uWEAWsD700rN8TsChZv2RAMITKpCxBD9pOJxFA7qIwzyypQfRgPER4izMJ9BICDM
tuLhYuHXt77GrS4ojxSjQjBAMA8GA1UdEwEB/wQFMAMBAf8wDgYDVR0PAQH/BAQD
AgEGMB0GA1UdDgQWBBR2+QyXYZeplZ/Fi6cS34usK8bPSTAKBggqhkjOPQQDAgNJ
ADBGAiEA+cmHzv1CpHfqT9v2iazbdv46minobuZRux4umj+bo8YCIQD63rp6aYWE
1DajI+VzpAVooNdB2vvjidfQP4Ua4eWKxQ==
-----END CERTIFICATE-----";

const TEST_SRV_CERT_PEM: &[u8] = b"-----BEGIN CERTIFICATE-----
MIIBqjCCAVGgAwIBAgICEAEwCgYIKoZIzj0EAwIwGDEWMBQGA1UEAwwNVUNsaXAg
VGVzdCBDQTAgFw0yMDAxMDEwMDAwMDBaGA8yMDk1MDEwMTAwMDAwMFowFDESMBAG
A1UEAwwJbG9jYWxob3N0MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEQLJU+1G2
n9CG1ZOKQsWU9wOrP3Du46UHmAwS87CgXfLwmElQvqfDFaqEgy9+visbCShccyib
zoMymVXkziN5cKOBjDCBiTAJBgNVHRMEAjAAMAsGA1UdDwQEAwIHgDATBgNVHSUE
DDAKBggrBgEFBQcDATAaBgNVHREEEzARhwR/AAABgglsb2NhbGhvc3QwHQYDVR0O
BBYEFEGnBcu6cMZg05o5R/N7qSJ9HxHgMB8GA1UdIwQYMBaAFHb5DJdhl6mVn8WL
pxLfi6wrxs9JMAoGCCqGSM49BAMCA0cAMEQCIBtlvbRuLlXhF8Yy02HqgzZl43yM
iFMAaxbY9fj2fmlBAiB6P253ZOTFM18VQaYvSjPTx+PARpB7GLlxBaI5GXfhFw==
-----END CERTIFICATE-----";

const TEST_SRV_KEY_PEM: &[u8] = b"-----BEGIN EC PRIVATE KEY-----
MHcCAQEEIOBpPw2MKuXadWfst+6FsoIuT/id2oxE7zrqgm6xbOyKoAoGCCqGSM49
AwEHoUQDQgAEQLJU+1G2n9CG1ZOKQsWU9wOrP3Du46UHmAwS87CgXfLwmElQvqfD
FaqEgy9+visbCShccyibzoMymVXkziN5cA==
-----END EC PRIVATE KEY-----";

struct HttpReq {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpResp {
    status: u16,
    reason: &'static str,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResp {
    fn json(status: u16, value: &Value) -> Self {
        Self {
            status,
            reason: status_reason(status),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: serde_json::to_vec(value).unwrap(),
        }
    }

    fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self {
            status,
            reason: status_reason(status),
            headers: vec![("Content-Type".into(), "application/octet-stream".into())],
            body,
        }
    }

    fn empty(status: u16) -> Self {
        Self {
            status,
            reason: status_reason(status),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn with_header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        302 => "Found",
        308 => "Resume Incomplete",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        407 => "Proxy Authentication Required",
        409 => "Conflict",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        507 => "Insufficient Storage",
        _ => "Status",
    }
}

fn read_http_request<R: Read>(stream: &mut R) -> Option<HttpReq> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let mut parts = request_line
        .trim_end_matches(['\r', '\n'])
        .split_whitespace();
    let method = parts.next()?.to_owned();
    let target = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            let key = name.trim().to_ascii_lowercase();
            let val = value.trim().to_owned();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(HttpReq {
        method,
        target,
        headers,
        body,
    })
}

fn write_http_response<W: Write>(stream: &mut W, resp: &HttpResp) -> std::io::Result<()> {
    write!(stream, "HTTP/1.1 {} {}\r\n", resp.status, resp.reason)?;
    write!(stream, "Content-Length: {}\r\n", resp.body.len())?;
    write!(stream, "Connection: close\r\n")?;
    for (name, value) in &resp.headers {
        write!(stream, "{name}: {value}\r\n")?;
    }
    write!(stream, "\r\n")?;
    stream.write_all(&resp.body)?;
    stream.flush()
}

struct TlsTestServer {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl TlsTestServer {
    fn start(handler: impl Fn(HttpReq) -> HttpResp + Send + Sync + 'static) -> Self {
        let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(TEST_SRV_CERT_PEM)
            .map(Result::unwrap)
            .collect();
        let key = PrivateKeyDer::from_pem_slice(TEST_SRV_KEY_PEM).unwrap();
        let config = Arc::new(
            ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();
        let handler = Arc::new(handler);
        thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let config = config.clone();
                        let handler = handler.clone();
                        thread::spawn(move || {
                            let Ok(conn) = ServerConnection::new(config) else {
                                return;
                            };
                            let mut tls = StreamOwned::new(conn, stream);
                            if let Some(req) = read_http_request(&mut tls) {
                                let resp = handler(req);
                                let _ = write_http_response(&mut tls, &resp);
                            }
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self { addr, stop }
    }

    fn base_url(&self, path: &str) -> Url {
        Url::parse(&format!("https://127.0.0.1:{}{path}", self.addr.port())).unwrap()
    }
}

impl Drop for TlsTestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct ConnectProxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    tunnels: Arc<AtomicUsize>,
    reject_status: Arc<Mutex<Option<u16>>>,
}

impl ConnectProxy {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let tunnels = Arc::new(AtomicUsize::new(0));
        let reject_status = Arc::new(Mutex::new(None));
        let stop_flag = stop.clone();
        let tunnels_ref = tunnels.clone();
        let reject_ref = reject_status.clone();
        thread::spawn(move || {
            while !stop_flag.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut client, _)) => {
                        let _ = client.set_nonblocking(false);
                        let _ = client.set_read_timeout(Some(Duration::from_secs(5)));
                        let tunnels_ref = tunnels_ref.clone();
                        let reject_ref = reject_ref.clone();
                        thread::spawn(move || {
                            let Some(req) = read_http_request(&mut client) else {
                                return;
                            };
                            if req.method != "CONNECT" {
                                let _ = write_http_response(&mut client, &HttpResp::empty(405));
                                return;
                            }
                            tunnels_ref.fetch_add(1, Ordering::AcqRel);
                            if let Some(code) = *reject_ref.lock().unwrap() {
                                let _ = write_http_response(&mut client, &HttpResp::empty(code));
                                return;
                            }
                            let Ok(mut upstream) = TcpStream::connect(&req.target) else {
                                let _ = write_http_response(&mut client, &HttpResp::empty(502));
                                return;
                            };
                            let _ =
                                client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n");
                            let _ = client.flush();
                            let _ = client.set_read_timeout(Some(Duration::from_secs(5)));
                            let _ = upstream.set_read_timeout(Some(Duration::from_secs(5)));
                            let Ok(mut c_read) = client.try_clone() else {
                                return;
                            };
                            let Ok(mut u_write) = upstream.try_clone() else {
                                return;
                            };
                            let t1 = thread::spawn(move || {
                                let _ = std::io::copy(&mut c_read, &mut u_write);
                                let _ = u_write.shutdown(std::net::Shutdown::Write);
                            });
                            let _ = std::io::copy(&mut upstream, &mut client);
                            let _ = client.shutdown(std::net::Shutdown::Write);
                            let _ = t1.join();
                        });
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr,
            stop,
            tunnels,
            reject_status,
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    fn tunnel_count(&self) -> usize {
        self.tunnels.load(Ordering::Acquire)
    }

    fn set_reject(&self, status: Option<u16>) {
        *self.reject_status.lock().unwrap() = status;
    }
}

impl Drop for ConnectProxy {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

// =============================================================================
// Mock Google Drive v3 Server
// =============================================================================

#[derive(Clone)]
struct MockDriveFile {
    id: String,
    name: String,
    version: u64,
    app_properties: HashMap<String, String>,
    data: Vec<u8>,
}

type ResumableUploadState = (String, String, HashMap<String, String>, usize, Vec<u8>);

struct MockDriveState {
    expected_token: String,
    permission_id: String,
    email: String,
    next_id: u64,
    page_size: usize,
    incomplete_search: bool,
    force_409_once: bool,
    force_status: Option<(u16, Value, Option<String>)>,
    files: Vec<MockDriveFile>,
    resumable_sessions: HashMap<String, ResumableUploadState>,
    bearer_seen_on_resumable_put: bool,
}

impl MockDriveState {
    fn new(token: &str, permission_id: &str) -> Self {
        Self {
            expected_token: token.to_owned(),
            permission_id: permission_id.to_owned(),
            email: format!("{permission_id}@example.test"),
            next_id: 1,
            page_size: 2,
            incomplete_search: false,
            force_409_once: false,
            force_status: None,
            files: Vec::new(),
            resumable_sessions: HashMap::new(),
            bearer_seen_on_resumable_put: false,
        }
    }
}

fn spawn_mock_google_drive(state: Arc<Mutex<MockDriveState>>) -> TlsTestServer {
    let port_slot: Arc<Mutex<u16>> = Arc::new(Mutex::new(0));
    let port_ref = port_slot.clone();
    let server = TlsTestServer::start(move |req| {
        let port = *port_ref.lock().unwrap();
        let full = Url::parse(&format!("https://127.0.0.1:{port}{}", req.target)).unwrap();
        let path = full.path().to_owned();
        let query: HashMap<String, String> = full.query_pairs().into_owned().collect();

        // Resumable session PUT (preauthenticated; must not carry Bearer).
        if req.method == "PUT" && path.starts_with("/upload/session/") {
            let mut st = state.lock().unwrap();
            if req.headers.contains_key("authorization") {
                st.bearer_seen_on_resumable_put = true;
                return HttpResp::empty(500);
            }
            let sid = path.trim_start_matches("/upload/session/").to_owned();
            let Some((id, name, props, total, buf)) = st.resumable_sessions.get_mut(&sid) else {
                return HttpResp::empty(404);
            };
            let range = req
                .headers
                .get("content-range")
                .cloned()
                .unwrap_or_default();
            if range.starts_with("bytes */") {
                if buf.is_empty() {
                    return HttpResp::empty(308);
                }
                return HttpResp::empty(308)
                    .with_header("Range", format!("bytes=0-{}", buf.len() - 1));
            }
            let (start, end) = parse_content_range(&range).unwrap();
            if start != buf.len() {
                return HttpResp::empty(400);
            }
            buf.extend_from_slice(&req.body);
            assert_eq!(buf.len(), end + 1);
            if buf.len() < *total {
                return HttpResp::empty(308)
                    .with_header("Range", format!("bytes=0-{}", buf.len() - 1));
            }
            let file = MockDriveFile {
                id: id.clone(),
                name: name.clone(),
                version: 1,
                app_properties: props.clone(),
                data: buf.clone(),
            };
            let resp = drive_file_json(&file);
            st.files.push(file);
            st.resumable_sessions.remove(&sid);
            return HttpResp::json(200, &resp);
        }

        let mut st = state.lock().unwrap();
        let expected_auth = format!("Bearer {}", st.expected_token);
        if req.headers.get("authorization").map(String::as_str) != Some(expected_auth.as_str()) {
            return HttpResp::json(401, &json!({"error": {"code": 401}}));
        }
        if let Some((code, body, retry)) = st.force_status.clone() {
            let mut resp = HttpResp::json(code, &body);
            if let Some(ra) = retry {
                resp = resp.with_header("Retry-After", ra);
            }
            return resp;
        }

        // GET /drive/v3/about
        if req.method == "GET" && path == "/drive/v3/about" {
            return HttpResp::json(
                200,
                &json!({
                    "user": {
                        "permissionId": st.permission_id,
                        "emailAddress": st.email,
                        "displayName": "Test User"
                    }
                }),
            );
        }

        // GET /drive/v3/files/generateIds
        if req.method == "GET" && path == "/drive/v3/files/generateIds" {
            let count: usize = query
                .get("count")
                .and_then(|s| s.parse().ok())
                .unwrap_or(1)
                .min(32);
            let mut ids = Vec::with_capacity(count);
            for _ in 0..count {
                let id = format!("gd-id-{}", st.next_id);
                st.next_id += 1;
                ids.push(id);
            }
            return HttpResp::json(200, &json!({ "ids": ids }));
        }

        // GET /drive/v3/files (list)
        if req.method == "GET" && path == "/drive/v3/files" {
            let q = query.get("q").cloned().unwrap_or_default();
            let filtered: Vec<&MockDriveFile> = st
                .files
                .iter()
                .filter(|f| {
                    let ns_ok = extract_prop_filter(&q, "uclip_ns").is_none_or(|v| {
                        f.app_properties.get("uclip_ns").map(String::as_str) == Some(v)
                    });
                    let area_ok = extract_prop_filter(&q, "uclip_area").is_none_or(|v| {
                        f.app_properties.get("uclip_area").map(String::as_str) == Some(v)
                    });
                    let name_ok = extract_prop_filter(&q, "uclip_name").is_none_or(|v| {
                        f.app_properties.get("uclip_name").map(String::as_str) == Some(v)
                    });
                    ns_ok && area_ok && name_ok
                })
                .collect();
            let offset: usize = query
                .get("pageToken")
                .and_then(|s| s.strip_prefix("p-"))
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let end = (offset + st.page_size).min(filtered.len());
            let page_items: Vec<Value> = filtered[offset..end]
                .iter()
                .map(|f| drive_file_json(f))
                .collect();
            let next_token = (end < filtered.len()).then(|| format!("p-{end}"));
            return HttpResp::json(
                200,
                &json!({
                    "incompleteSearch": st.incomplete_search,
                    "nextPageToken": next_token,
                    "files": page_items
                }),
            );
        }

        // GET /drive/v3/files/<id>
        if req.method == "GET" && path.starts_with("/drive/v3/files/") {
            let id = path.trim_start_matches("/drive/v3/files/");
            let Some(file) = st.files.iter().find(|f| f.id == id) else {
                return HttpResp::empty(404);
            };
            if query.get("alt").map(String::as_str) == Some("media") {
                return HttpResp::bytes(200, file.data.clone());
            }
            return HttpResp::json(200, &drive_file_json(file));
        }

        // DELETE /drive/v3/files/<id>
        if req.method == "DELETE" && path.starts_with("/drive/v3/files/") {
            let id = path.trim_start_matches("/drive/v3/files/");
            st.files.retain(|f| f.id != id);
            return HttpResp::empty(204);
        }

        // POST /upload/drive/v3/files
        if req.method == "POST" && path == "/upload/drive/v3/files" {
            match query.get("uploadType").map(String::as_str) {
                Some("multipart") => {
                    let ct = req.headers.get("content-type").cloned().unwrap_or_default();
                    let boundary = ct.split("boundary=").nth(1).unwrap();
                    let (meta_bytes, payload) = parse_multipart_related(&req.body, boundary);
                    let meta: Value = serde_json::from_slice(&meta_bytes).unwrap();
                    let id = meta["id"].as_str().unwrap().to_owned();
                    let name = meta["name"].as_str().unwrap().to_owned();
                    let props = json_str_map(&meta["appProperties"]);
                    let file = MockDriveFile {
                        id: id.clone(),
                        name,
                        version: 1,
                        app_properties: props,
                        data: payload,
                    };
                    let resp = drive_file_json(&file);
                    st.files.push(file);
                    if st.force_409_once {
                        st.force_409_once = false;
                        return HttpResp::json(409, &json!({"error": {"code": 409}}));
                    }
                    return HttpResp::json(200, &resp);
                }
                Some("resumable") => {
                    let meta: Value = serde_json::from_slice(&req.body).unwrap();
                    let id = meta["id"].as_str().unwrap().to_owned();
                    let name = meta["name"].as_str().unwrap().to_owned();
                    let props = json_str_map(&meta["appProperties"]);
                    let total: usize = req
                        .headers
                        .get("x-upload-content-length")
                        .unwrap()
                        .parse()
                        .unwrap();
                    let sid = format!("s-{}", st.next_id);
                    st.next_id += 1;
                    st.resumable_sessions
                        .insert(sid.clone(), (id, name, props, total, Vec::new()));
                    let location = format!("https://127.0.0.1:{port}/upload/session/{sid}");
                    return HttpResp::empty(200).with_header("Location", location);
                }
                _ => return HttpResp::empty(400),
            }
        }

        HttpResp::empty(404)
    });
    *port_slot.lock().unwrap() = server.addr.port();
    server
}

fn drive_file_json(file: &MockDriveFile) -> Value {
    json!({
        "id": file.id,
        "name": file.name,
        "mimeType": "application/octet-stream",
        "size": file.data.len().to_string(),
        "version": file.version.to_string(),
        "trashed": false,
        "appProperties": file.app_properties
    })
}

fn extract_prop_filter<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("key='{key}' and value='");
    let start = query.find(&needle)? + needle.len();
    let rest = &query[start..];
    let end = rest.find('\'')?;
    Some(&rest[..end])
}

fn parse_multipart_related(body: &[u8], boundary: &str) -> (Vec<u8>, Vec<u8>) {
    let delim = format!("--{boundary}").into_bytes();
    let mut positions = Vec::new();
    let mut i = 0;
    while i + delim.len() <= body.len() {
        if &body[i..i + delim.len()] == delim.as_slice() {
            positions.push(i);
            i += delim.len();
        } else {
            i += 1;
        }
    }
    let part1 = &body[positions[0] + delim.len()..positions[1]];
    let part2 = &body[positions[1] + delim.len()..positions[2]];
    let split = |part: &[u8]| -> Vec<u8> {
        let idx = part.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let content = &part[idx + 4..];
        content.strip_suffix(b"\r\n").unwrap_or(content).to_vec()
    };
    (split(part1), split(part2))
}

fn json_str_map(value: &Value) -> HashMap<String, String> {
    value
        .as_object()
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_owned())))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_content_range(header: &str) -> Option<(usize, usize)> {
    let rest = header.strip_prefix("bytes ")?;
    let (span, _) = rest.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    Some((start.parse().ok()?, end.parse().ok()?))
}

// =============================================================================
// Mock Microsoft Graph OneDrive AppFolder Server
// =============================================================================

#[derive(Clone)]
struct MockGraphNode {
    id: String,
    parent_id: String,
    name: String,
    is_folder: bool,
    etag: String,
    data: Vec<u8>,
}

struct MockGraphState {
    expected_token: String,
    drive_id: String,
    app_root_id: String,
    next_id: u64,
    page_size: usize,
    nodes: HashMap<String, MockGraphNode>,
    sessions: HashMap<String, (String, String, Vec<u8>)>,
    force_folder_conflict_once: bool,
    malicious_next_link: Option<String>,
    malicious_redirect: Option<String>,
    force_status: Option<(u16, Value, Option<String>)>,
    bearer_leaked_to_preauth: bool,
    cdn_downloads: usize,
    upload_session_puts: usize,
}

impl MockGraphState {
    fn new(token: &str, drive_id: &str, app_root_id: &str) -> Self {
        let mut nodes = HashMap::new();
        nodes.insert(
            app_root_id.to_owned(),
            MockGraphNode {
                id: app_root_id.to_owned(),
                parent_id: "root".into(),
                name: "UClip".into(),
                is_folder: true,
                etag: "etag-root".into(),
                data: Vec::new(),
            },
        );
        Self {
            expected_token: token.to_owned(),
            drive_id: drive_id.to_owned(),
            app_root_id: app_root_id.to_owned(),
            next_id: 1,
            page_size: 2,
            nodes,
            sessions: HashMap::new(),
            force_folder_conflict_once: false,
            malicious_next_link: None,
            malicious_redirect: None,
            force_status: None,
            bearer_leaked_to_preauth: false,
            cdn_downloads: 0,
            upload_session_puts: 0,
        }
    }

    fn find_child(&self, parent_id: &str, name: &str) -> Option<MockGraphNode> {
        self.nodes
            .values()
            .find(|n| n.parent_id == parent_id && n.name == name)
            .cloned()
    }

    fn node_json(&self, node: &MockGraphNode) -> Value {
        let mut obj = json!({
            "id": node.id,
            "name": node.name,
            "size": node.data.len(),
            "eTag": node.etag,
            "parentReference": {
                "driveId": self.drive_id,
                "id": node.parent_id
            }
        });
        if node.is_folder {
            obj["folder"] = json!({});
        } else {
            obj["file"] = json!({});
        }
        obj
    }
}

fn spawn_mock_onedrive(state: Arc<Mutex<MockGraphState>>) -> TlsTestServer {
    let port_slot: Arc<Mutex<u16>> = Arc::new(Mutex::new(0));
    let port_ref = port_slot.clone();
    let server = TlsTestServer::start(move |req| {
        let port = *port_ref.lock().unwrap();
        let full = Url::parse(&format!("https://127.0.0.1:{port}{}", req.target)).unwrap();
        let path = full.path().to_owned();
        let query: HashMap<String, String> = full.query_pairs().into_owned().collect();

        // Preauthenticated CDN download endpoint (MUST NOT receive Bearer token!).
        if req.method == "GET" && path.starts_with("/cdn/download/") {
            let mut st = state.lock().unwrap();
            if req.headers.contains_key("authorization") {
                st.bearer_leaked_to_preauth = true;
                return HttpResp::empty(500);
            }
            st.cdn_downloads += 1;
            let item_id = path.trim_start_matches("/cdn/download/");
            let Some(node) = st.nodes.get(item_id) else {
                return HttpResp::empty(404);
            };
            return HttpResp::bytes(200, node.data.clone());
        }

        // Preauthenticated Upload Session endpoint (MUST NOT receive Bearer token!).
        if path.starts_with("/upload-session/") {
            let mut st = state.lock().unwrap();
            if req.headers.contains_key("authorization") {
                st.bearer_leaked_to_preauth = true;
                return HttpResp::empty(500);
            }
            let sid = path.trim_start_matches("/upload-session/").to_owned();
            if req.method == "DELETE" {
                st.sessions.remove(&sid);
                return HttpResp::empty(204);
            }
            if req.method == "GET" {
                let Some((_, _, buf)) = st.sessions.get(&sid) else {
                    return HttpResp::empty(404);
                };
                return HttpResp::json(
                    200,
                    &json!({ "nextExpectedRanges": [format!("{}-", buf.len())] }),
                );
            }
            if req.method == "PUT" {
                st.upload_session_puts += 1;
                let range = req
                    .headers
                    .get("content-range")
                    .cloned()
                    .unwrap_or_default();
                let (start, end) = parse_content_range(&range).unwrap();
                let total: usize = range.split('/').nth(1).unwrap().parse().unwrap();
                let Some((parent_id, name, buf)) = st.sessions.get_mut(&sid) else {
                    return HttpResp::empty(404);
                };
                if start != buf.len() {
                    return HttpResp::empty(400);
                }
                buf.extend_from_slice(&req.body);
                assert_eq!(buf.len(), end + 1);
                if buf.len() < total {
                    return HttpResp::json(
                        202,
                        &json!({ "nextExpectedRanges": [format!("{}-", buf.len())] }),
                    );
                }
                let parent_id = parent_id.clone();
                let name = name.clone();
                let data = buf.clone();
                st.sessions.remove(&sid);
                if st.find_child(&parent_id, &name).is_some() {
                    return HttpResp::json(409, &json!({"error": {"code": "nameAlreadyExists"}}));
                }
                let id = format!("od-item-{}", st.next_id);
                st.next_id += 1;
                let node = MockGraphNode {
                    id: id.clone(),
                    parent_id,
                    name,
                    is_folder: false,
                    etag: format!("etag-{id}"),
                    data,
                };
                let resp = st.node_json(&node);
                st.nodes.insert(id, node);
                return HttpResp::json(201, &resp);
            }
        }

        // All /v1.0/... Graph endpoints require Bearer auth.
        let mut st = state.lock().unwrap();
        let expected_auth = format!("Bearer {}", st.expected_token);
        if req.headers.get("authorization").map(String::as_str) != Some(expected_auth.as_str()) {
            return HttpResp::json(
                401,
                &json!({"error": {"code": "InvalidAuthenticationToken"}}),
            );
        }
        if let Some((code, body, retry)) = st.force_status.clone() {
            let mut resp = HttpResp::json(code, &body);
            if let Some(ra) = retry {
                resp = resp.with_header("Retry-After", ra);
            }
            return resp;
        }

        // GET /v1.0/me/drive/special/approot
        if req.method == "GET" && path == "/v1.0/me/drive/special/approot" {
            return HttpResp::json(
                200,
                &json!({
                    "id": st.app_root_id,
                    "name": "UClip",
                    "parentReference": { "driveId": st.drive_id },
                    "createdBy": { "user": { "displayName": "OneDrive Test" } }
                }),
            );
        }

        let drive_prefix = format!("/v1.0/drives/{}/items/", st.drive_id);
        let Some(rest) = path.strip_prefix(&drive_prefix) else {
            return HttpResp::empty(404);
        };

        // POST /items/{parent}:/{name}:/createUploadSession
        if req.method == "POST" && rest.ends_with(":/createUploadSession") {
            let trimmed = rest.trim_end_matches(":/createUploadSession");
            let (parent_id, encoded_name) = trimmed.split_once(":/").unwrap();
            let name = percent_encoding::percent_decode_str(encoded_name)
                .decode_utf8()
                .unwrap()
                .into_owned();
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            assert_eq!(
                body["item"]["@microsoft.graph.conflictBehavior"].as_str(),
                Some("fail")
            );
            if st.find_child(parent_id, &name).is_some() {
                return HttpResp::json(409, &json!({"error": {"code": "nameAlreadyExists"}}));
            }
            let sid = format!("od-sess-{}", st.next_id);
            st.next_id += 1;
            st.sessions
                .insert(sid.clone(), (parent_id.to_owned(), name, Vec::new()));
            let upload_url = format!("https://127.0.0.1:{port}/upload-session/{sid}");
            return HttpResp::json(200, &json!({ "uploadUrl": upload_url }));
        }

        // GET /items/{parent}:/{name}:
        if req.method == "GET" && rest.contains(":/") && rest.ends_with(':') {
            let trimmed = rest.trim_end_matches(':');
            let (parent_id, encoded_name) = trimmed.split_once(":/").unwrap();
            let name = percent_encoding::percent_decode_str(encoded_name)
                .decode_utf8()
                .unwrap()
                .into_owned();
            let Some(node) = st.find_child(parent_id, &name) else {
                return HttpResp::empty(404);
            };
            return HttpResp::json(200, &st.node_json(&node));
        }

        // GET /items/{id}/children
        if req.method == "GET" && rest.ends_with("/children") {
            let parent_id = rest.trim_end_matches("/children");
            let mut children: Vec<MockGraphNode> = st
                .nodes
                .values()
                .filter(|n| n.parent_id == parent_id)
                .cloned()
                .collect();
            children.sort_by(|a, b| a.name.cmp(&b.name));
            let offset: usize = query.get("skip").and_then(|s| s.parse().ok()).unwrap_or(0);
            let end = (offset + st.page_size).min(children.len());
            let items: Vec<Value> = children[offset..end]
                .iter()
                .map(|n| st.node_json(n))
                .collect();
            let next_link = if let Some(malicious) = st.malicious_next_link.clone() {
                Some(malicious)
            } else if end < children.len() {
                Some(format!(
                    "https://127.0.0.1:{port}{drive_prefix}{parent_id}/children?skip={end}"
                ))
            } else {
                None
            };
            let mut body = json!({ "value": items });
            if let Some(link) = next_link {
                body["@odata.nextLink"] = json!(link);
            }
            return HttpResp::json(200, &body);
        }

        // POST /items/{parent}/children (create folder)
        if req.method == "POST" && rest.ends_with("/children") {
            let parent_id = rest.trim_end_matches("/children").to_owned();
            let body: Value = serde_json::from_slice(&req.body).unwrap();
            let name = body["name"].as_str().unwrap().to_owned();
            if st.force_folder_conflict_once {
                st.force_folder_conflict_once = false;
                // Simulate concurrent folder creation by another device before returning 409.
                let id = format!("od-folder-{}", st.next_id);
                st.next_id += 1;
                st.nodes.insert(
                    id.clone(),
                    MockGraphNode {
                        id,
                        parent_id,
                        name,
                        is_folder: true,
                        etag: "etag-concurrent".into(),
                        data: Vec::new(),
                    },
                );
                return HttpResp::json(409, &json!({"error": {"code": "nameAlreadyExists"}}));
            }
            if st.find_child(&parent_id, &name).is_some() {
                return HttpResp::json(409, &json!({"error": {"code": "nameAlreadyExists"}}));
            }
            let id = format!("od-folder-{}", st.next_id);
            st.next_id += 1;
            let node = MockGraphNode {
                id: id.clone(),
                parent_id,
                name,
                is_folder: true,
                etag: format!("etag-{id}"),
                data: Vec::new(),
            };
            let resp = st.node_json(&node);
            st.nodes.insert(id, node);
            return HttpResp::json(201, &resp);
        }

        // GET /items/{id}/content -> 302 redirect to preauthenticated CDN URL
        if req.method == "GET" && rest.ends_with("/content") {
            let id = rest.trim_end_matches("/content");
            if !st.nodes.contains_key(id) {
                return HttpResp::empty(404);
            }
            let location = st
                .malicious_redirect
                .clone()
                .unwrap_or_else(|| format!("https://127.0.0.1:{port}/cdn/download/{id}"));
            return HttpResp::empty(302).with_header("Location", location);
        }

        // DELETE /items/{id}
        if req.method == "DELETE" {
            st.nodes.remove(rest);
            return HttpResp::empty(204);
        }

        HttpResp::empty(404)
    });
    *port_slot.lock().unwrap() = server.addr.port();
    server
}

// =============================================================================
// Test Cloud Connector (test-only DI into SyncService)
// =============================================================================

struct TestCloudConnector {
    google_api: Option<(Url, Url)>,
    onedrive_api: Option<Url>,
}

impl CloudConnector for TestCloudConnector {
    fn connect_google_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
    ) -> Result<GoogleDrive, AppError> {
        let (api_base, upload_base) = self.google_api.clone().expect("google api configured");
        let http = CloudHttp::with_test_ca(proxy_url, TEST_CA_PEM)?;
        GoogleDrive::connect_for_test(
            http,
            token,
            namespace,
            expected_account_id,
            api_base,
            upload_base,
            vec!["127.0.0.1".into()],
            2 * 1024 * 1024,
            256 * 1024,
        )
    }

    fn connect_gws_drive(
        &self,
        _data_dir: &std::path::Path,
        _folder_path: &str,
        _proxy_url: Option<&str>,
        _namespace: &str,
        _expected_account_id: Option<&str>,
        _expected_folder_id: Option<&str>,
        _read_only: bool,
        _require_established: bool,
        _session_cache: Option<&mut super::gws_drive::GwsSessionCache>,
        _stop: Option<Arc<AtomicBool>>,
    ) -> Result<super::gws_drive::GwsDrive, AppError> {
        Err(AppError::new(ErrorCode::SyncCliUnavailable))
    }

    fn connect_one_drive(
        &self,
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
    ) -> Result<OneDrive, AppError> {
        let api_base = self.onedrive_api.clone().expect("onedrive api configured");
        let http = CloudHttp::with_test_ca(proxy_url, TEST_CA_PEM)?;
        OneDrive::connect_for_test(
            http,
            token,
            namespace,
            expected_target,
            read_only,
            require_established,
            api_base,
            vec!["127.0.0.1".into()],
            320 * 1024,
        )
    }
}

// =============================================================================
// Focused Offline Protocol & Proxy Tests
// =============================================================================

#[test]
fn google_drive_round_trip_pagination_duplicates_conflict_resumable_and_409() {
    let state = Arc::new(Mutex::new(MockDriveState::new("gd-token-1", "perm-acc-1")));
    let server = spawn_mock_google_drive(state.clone());
    let api_base = server.base_url("/drive/v3/");
    let upload_base = server.base_url("/upload/drive/v3/");
    let namespace = "uclip-v1-gd-test";
    let key = [41; 32];

    let connect = |threshold: usize| {
        let http = CloudHttp::with_test_ca(None, TEST_CA_PEM).unwrap();
        GoogleDrive::connect_for_test(
            http,
            "gd-token-1",
            namespace,
            Some("perm-acc-1"),
            api_base.clone(),
            upload_base.clone(),
            vec!["127.0.0.1".into()],
            threshold,
            256 * 1024,
        )
        .unwrap()
    };

    let dir = tempfile::tempdir().unwrap();
    let a = block(CoreService::open(dir.path().join("a.sqlite3"))).unwrap();
    let b = block(CoreService::open(dir.path().join("b.sqlite3"))).unwrap();
    block(a.enroll_replica()).unwrap();
    block(b.enroll_replica()).unwrap();
    let a_dev = block(a.replica_device()).unwrap();
    let b_dev = block(b.replica_device()).unwrap();

    let clip_a = block(a.create_text("from device A".into())).unwrap();
    let clip_b = block(b.create_text("from device B".into())).unwrap();
    // Large record to exercise resumable upload (> 256 KiB test threshold).
    let big_text = format!("large-{}", "Z".repeat(300 * 1024));
    let clip_big = block(a.create_text(big_text.clone())).unwrap();

    // Force a 409 conflict on first multipart upload to verify ID relocation & byte verification.
    state.lock().unwrap().force_409_once = true;
    assert!(reconcile(
        &a,
        &mut Archive::new(connect(256 * 1024), key, a_dev.clone())
    )
    .unwrap());
    assert!(!state.lock().unwrap().bearer_seen_on_resumable_put);

    // Sync B -> pulls A's items (paginated with page_size=2) and pushes B's item.
    assert!(reconcile(
        &b,
        &mut Archive::new(connect(2 * 1024 * 1024), key, b_dev.clone())
    )
    .unwrap());
    assert!(reconcile(
        &a,
        &mut Archive::new(connect(2 * 1024 * 1024), key, a_dev.clone())
    )
    .unwrap());
    assert_eq!(
        block(b.read_clip(clip_a.clone())).unwrap(),
        ClipPayload::Text("from device A".into())
    );
    assert_eq!(
        block(b.read_clip(clip_big)).unwrap(),
        ClipPayload::Text(big_text)
    );
    assert_eq!(
        block(a.read_clip(clip_b.clone())).unwrap(),
        ClipPayload::Text("from device B".into())
    );

    // Duplicate logical name with EQUIVALENT decrypted content (different physical ID & nonce)
    // appearing on a later page must be deduplicated cleanly.
    let existing_manifest = state
        .lock()
        .unwrap()
        .files
        .iter()
        .find(|f| f.name.ends_with(".idx"))
        .unwrap()
        .clone();
    {
        // Re-encrypt the same manifest plaintext with a fresh random nonce under a new Drive ID.
        let mut st = state.lock().unwrap();
        let mut duplicate = existing_manifest.clone();
        duplicate.id = "gd-dup-equiv".into();
        st.files.push(duplicate);
    }
    let mut cache = ArchiveCache::new();
    assert!(reconcile(
        &b,
        &mut Archive::with_cache(connect(2 * 1024 * 1024), key, b_dev.clone(), &mut cache)
    )
    .unwrap());
    assert_eq!(block(b.replica_inventory()).unwrap().len(), 3);

    // Divergent duplicate same-generation manifest MUST abort with SyncConflict (even with cache!)
    // and preserve both candidates for diagnostics.
    {
        let conflicting_data = seal_empty_manifest(key, &existing_manifest.name);
        let mut st = state.lock().unwrap();
        let dup = st
            .files
            .iter_mut()
            .find(|f| f.id == "gd-dup-equiv")
            .unwrap();
        dup.data = conflicting_data;
        dup.version = 2;
    }
    let conflict_err = reconcile(
        &b,
        &mut Archive::with_cache(connect(2 * 1024 * 1024), key, b_dev.clone(), &mut cache),
    )
    .unwrap_err();
    assert_eq!(conflict_err.code, ErrorCode::SyncConflict);
    // Both candidates must remain intact on Drive.
    assert_eq!(
        state
            .lock()
            .unwrap()
            .files
            .iter()
            .filter(|f| f.name == existing_manifest.name)
            .count(),
        2
    );
    // Clean up conflicting duplicate for subsequent error checks.
    state
        .lock()
        .unwrap()
        .files
        .retain(|f| f.id != "gd-dup-equiv");

    // incompleteSearch=true must fail with SyncData, never treat archive as empty.
    state.lock().unwrap().incomplete_search = true;
    let inc_err = reconcile(
        &b,
        &mut Archive::new(connect(2 * 1024 * 1024), key, b_dev.clone()),
    )
    .unwrap_err();
    assert_eq!(inc_err.code, ErrorCode::SyncData);
    state.lock().unwrap().incomplete_search = false;

    // Divergent duplicate `.clip` object (same logical name, different decrypted body)
    // must abort with SyncConflict and preserve both candidates.
    let target_clip = state
        .lock()
        .unwrap()
        .files
        .iter()
        .find(|f| f.name.ends_with(".clip"))
        .unwrap()
        .clone();
    {
        let mut st = state.lock().unwrap();
        let mut bad_clip = target_clip.clone();
        bad_clip.id = "gd-dup-clip-conflict".into();
        bad_clip.data = seal_divergent_clip(key, &target_clip.name, &target_clip.data);
        st.files.push(bad_clip);
    }
    let dir3 = tempfile::tempdir().unwrap();
    let c = block(CoreService::open(dir3.path().join("c.sqlite3"))).unwrap();
    block(c.enroll_replica()).unwrap();
    let c_dev = block(c.replica_device()).unwrap();
    let clip_conflict =
        reconcile(&c, &mut Archive::new(connect(2 * 1024 * 1024), key, c_dev)).unwrap_err();
    assert_eq!(clip_conflict.code, ErrorCode::SyncConflict);
    assert_eq!(
        state
            .lock()
            .unwrap()
            .files
            .iter()
            .filter(|f| f.name == target_clip.name)
            .count(),
        2
    );
    state
        .lock()
        .unwrap()
        .files
        .retain(|f| f.id != "gd-dup-clip-conflict");
    block(c.shutdown()).unwrap();

    // Rate limit (429 + Retry-After) and Quota (403 storageQuotaExceeded).
    let mut store_rl = connect(2 * 1024 * 1024);
    state.lock().unwrap().force_status =
        Some((429, json!({"error": {"code": 429}}), Some("42".into())));
    assert_eq!(
        store_rl.list(Area::Manifests).unwrap_err().code,
        ErrorCode::SyncRateLimited
    );
    assert_eq!(store_rl.retry_after(), Some(Duration::from_secs(42)));

    state.lock().unwrap().force_status = Some((
        403,
        json!({"error": {"errors": [{"reason": "storageQuotaExceeded"}]}}),
        None,
    ));
    assert_eq!(
        store_rl.list(Area::Manifests).unwrap_err().code,
        ErrorCode::SyncQuotaExceeded
    );

    block(a.shutdown()).unwrap();
    block(b.shutdown()).unwrap();
}

#[test]
fn onedrive_round_trip_chunked_upload_no_bearer_leak_and_origin_guards() {
    let state = Arc::new(Mutex::new(MockGraphState::new(
        "od-token-1",
        "drive-001",
        "approot-001",
    )));
    let server = spawn_mock_onedrive(state.clone());
    let api_base = server.base_url("/v1.0/");
    let namespace = "uclip-v1-od-test";
    let key = [53; 32];

    let connect = |read_only: bool, require_established: bool| {
        let http = CloudHttp::with_test_ca(None, TEST_CA_PEM).unwrap();
        OneDrive::connect_for_test(
            http,
            "od-token-1",
            namespace,
            Some(("drive-001", "approot-001")),
            read_only,
            require_established,
            api_base.clone(),
            vec!["127.0.0.1".into()],
            320 * 1024,
        )
    };

    // Simulate concurrent folder creation (409 -> re-read & verify folder + parent).
    state.lock().unwrap().force_folder_conflict_once = true;
    let dir = tempfile::tempdir().unwrap();
    let a = block(CoreService::open(dir.path().join("a.sqlite3"))).unwrap();
    let b = block(CoreService::open(dir.path().join("b.sqlite3"))).unwrap();
    block(a.enroll_replica()).unwrap();
    block(b.enroll_replica()).unwrap();
    let a_dev = block(a.replica_device()).unwrap();
    let b_dev = block(b.replica_device()).unwrap();

    let clip_small = block(a.create_text("hello onedrive".into())).unwrap();
    // Large record (> 320 KiB) forces multi-chunk upload session (320 KiB + remainder).
    let large_text = format!("od-big-{}", "Q".repeat(400 * 1024));
    let clip_large = block(a.create_text(large_text.clone())).unwrap();
    let clip_b = block(b.create_text("from B onedrive".into())).unwrap();

    assert!(reconcile(
        &a,
        &mut Archive::new(connect(false, false).unwrap(), key, a_dev.clone())
    )
    .unwrap());
    assert!(reconcile(
        &b,
        &mut Archive::new(connect(false, true).unwrap(), key, b_dev.clone())
    )
    .unwrap());
    assert!(reconcile(
        &a,
        &mut Archive::new(connect(false, true).unwrap(), key, a_dev.clone())
    )
    .unwrap());

    assert_eq!(
        block(b.read_clip(clip_small)).unwrap(),
        ClipPayload::Text("hello onedrive".into())
    );
    assert_eq!(
        block(b.read_clip(clip_large)).unwrap(),
        ClipPayload::Text(large_text)
    );
    assert_eq!(
        block(a.read_clip(clip_b)).unwrap(),
        ClipPayload::Text("from B onedrive".into())
    );
    {
        let st = state.lock().unwrap();
        assert!(!st.bearer_leaked_to_preauth);
        assert!(st.cdn_downloads >= 2);
        assert!(st.upload_session_puts >= 4);
    }

    // Untrusted cross-origin @odata.nextLink must be rejected with SyncData.
    state.lock().unwrap().malicious_next_link = Some("https://evil.example.test/v1.0/leak".into());
    assert_eq!(
        connect(false, true)
            .unwrap()
            .list(Area::Manifests)
            .unwrap_err()
            .code,
        ErrorCode::SyncData
    );
    state.lock().unwrap().malicious_next_link = None;

    // Untrusted redirect host on /content download must be rejected with SyncData.
    state.lock().unwrap().malicious_redirect = Some("https://evil.example.test/steal".into());
    let mut store = connect(false, true).unwrap();
    let manifests = store.list(Area::Manifests).unwrap();
    assert_eq!(
        store
            .read(Area::Manifests, &manifests[0].name, 1024 * 1024)
            .unwrap_err()
            .code,
        ErrorCode::SyncData
    );
    state.lock().unwrap().malicious_redirect = None;

    // Quota (507) and rate limit (429 + Retry-After).
    state.lock().unwrap().force_status = Some((507, json!({}), None));
    assert_eq!(
        store.list(Area::Manifests).unwrap_err().code,
        ErrorCode::SyncQuotaExceeded
    );
    state.lock().unwrap().force_status = Some((429, json!({}), Some("19".into())));
    assert_eq!(
        store.list(Area::Manifests).unwrap_err().code,
        ErrorCode::SyncRateLimited
    );
    assert_eq!(store.retry_after(), Some(Duration::from_secs(19)));

    block(a.shutdown()).unwrap();
    block(b.shutdown()).unwrap();
}

#[test]
fn http_connect_proxy_routes_all_cloud_traffic_and_surfaces_proxy_errors() {
    let gd_state = Arc::new(Mutex::new(MockDriveState::new(
        "gd-proxy-tok",
        "perm-proxy",
    )));
    let gd_server = spawn_mock_google_drive(gd_state.clone());
    let od_state = Arc::new(Mutex::new(MockGraphState::new(
        "od-proxy-tok",
        "drive-proxy",
        "root-proxy",
    )));
    let od_server = spawn_mock_onedrive(od_state.clone());
    let proxy = ConnectProxy::start();

    let dir = tempfile::tempdir().unwrap();
    let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
    block(core.enroll_replica()).unwrap();
    block(core.create_text("proxy payload".into())).unwrap();
    let dev = block(core.replica_device()).unwrap();
    let key = [77; 32];

    // Google Drive via CONNECT proxy.
    let gd_http = CloudHttp::with_test_ca(Some(&proxy.url()), TEST_CA_PEM).unwrap();
    let gd_store = GoogleDrive::connect_for_test(
        gd_http,
        "gd-proxy-tok",
        "uclip-v1-proxy",
        None,
        gd_server.base_url("/drive/v3/"),
        gd_server.base_url("/upload/drive/v3/"),
        vec!["127.0.0.1".into()],
        2 * 1024 * 1024,
        256 * 1024,
    )
    .unwrap();
    assert!(reconcile(&core, &mut Archive::new(gd_store, key, dev.clone())).unwrap());
    let after_gd = proxy.tunnel_count();
    assert!(after_gd >= 3, "expected CONNECT tunnels for Google Drive");

    // OneDrive via CONNECT proxy (includes API + upload session + CDN redirect).
    let od_http = CloudHttp::with_test_ca(Some(&proxy.url()), TEST_CA_PEM).unwrap();
    let od_store = OneDrive::connect_for_test(
        od_http,
        "od-proxy-tok",
        "uclip-v1-proxy",
        None,
        false,
        false,
        od_server.base_url("/v1.0/"),
        vec!["127.0.0.1".into()],
        320 * 1024,
    )
    .unwrap();
    assert!(reconcile(&core, &mut Archive::new(od_store, key, dev)).unwrap());
    assert!(
        proxy.tunnel_count() > after_gd,
        "expected CONNECT tunnels for OneDrive"
    );
    assert!(!od_state.lock().unwrap().bearer_leaked_to_preauth);

    // Proxy failure (502 / 407) surfaces SyncProxy and recovers once proxy is healthy again.
    proxy.set_reject(Some(502));
    let failed = CloudHttp::with_test_ca(Some(&proxy.url()), TEST_CA_PEM)
        .and_then(|http| {
            GoogleDrive::connect_for_test(
                http,
                "gd-proxy-tok",
                "uclip-v1-proxy",
                None,
                gd_server.base_url("/drive/v3/"),
                gd_server.base_url("/upload/drive/v3/"),
                vec!["127.0.0.1".into()],
                2 * 1024 * 1024,
                256 * 1024,
            )
        })
        .err()
        .unwrap();
    assert_eq!(failed.code, ErrorCode::SyncProxy);

    // Unreachable proxy port also surfaces SyncProxy.
    let dead_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead_listener.local_addr().unwrap().port();
    drop(dead_listener);
    let dead_proxy = format!("http://127.0.0.1:{dead_port}");
    let unreachable_err = CloudHttp::with_test_ca(Some(&dead_proxy), TEST_CA_PEM)
        .and_then(|http| {
            OneDrive::connect_for_test(
                http,
                "od-proxy-tok",
                "uclip-v1-proxy",
                None,
                true,
                false,
                od_server.base_url("/v1.0/"),
                vec!["127.0.0.1".into()],
                320 * 1024,
            )
        })
        .err()
        .unwrap();
    assert_eq!(unreachable_err.code, ErrorCode::SyncProxy);

    // Recovery after proxy becomes healthy.
    proxy.set_reject(None);
    let recovered = CloudHttp::with_test_ca(Some(&proxy.url()), TEST_CA_PEM).and_then(|http| {
        GoogleDrive::connect_for_test(
            http,
            "gd-proxy-tok",
            "uclip-v1-proxy",
            None,
            gd_server.base_url("/drive/v3/"),
            gd_server.base_url("/upload/drive/v3/"),
            vec!["127.0.0.1".into()],
            2 * 1024 * 1024,
            256 * 1024,
        )
    });
    assert!(recovered.is_ok());

    block(core.shutdown()).unwrap();
}

#[test]
fn sync_service_preflight_credential_rotation_missing_archive_and_pairing_isolation() {
    let gd_state = Arc::new(Mutex::new(MockDriveState::new("tok-old", "perm-1")));
    let gd_server = spawn_mock_google_drive(gd_state.clone());
    let od_state = Arc::new(Mutex::new(MockGraphState::new(
        "od-tok", "drive-A", "root-A",
    )));
    let od_server = spawn_mock_onedrive(od_state.clone());

    let connector = Arc::new(TestCloudConnector {
        google_api: Some((
            gd_server.base_url("/drive/v3/"),
            gd_server.base_url("/upload/drive/v3/"),
        )),
        onedrive_api: Some(od_server.base_url("/v1.0/")),
    });
    let creds = Arc::new(MemoryCredentialStore::new());

    let dir = tempfile::tempdir().unwrap();
    let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
    block(core.create_text("keep locally".into())).unwrap();

    let service = SyncService::open_for_test(
        core.clone(),
        dir.path(),
        true,
        connector.clone(),
        creds.clone(),
    )
    .unwrap();
    service.update(UpdateSync::Create).unwrap();

    // Preflight on empty Google Drive reports Empty and does not upload anything.
    let preflight = service
        .test_remote(SyncRemoteInput::GoogleDrive {
            access_token: Some("tok-old".into()),
            proxy_url: None,
        })
        .unwrap();
    assert_eq!(preflight.archive_state, SyncArchiveState::Empty);
    assert!(!preflight.replacing_target);
    assert!(gd_state.lock().unwrap().files.is_empty());

    // Save Google Drive config -> stores credential in CredentialStore, NEVER in SQLite.
    let status = service
        .update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::GoogleDrive {
                access_token: Some("tok-old".into()),
                proxy_url: None,
            }),
        })
        .unwrap();
    assert!(matches!(
        status.remote,
        Some(SyncRemoteSettings::GoogleDrive { ref account_id, .. }) if account_id == "perm-1"
    ));
    let raw_sqlite_profile = block(core.replica_profile()).unwrap().unwrap();
    assert!(!raw_sqlite_profile.contains("tok-old"));
    let initial_keys = creds.keys();
    assert_eq!(initial_keys.len(), 1);

    // Pairing profile MUST NOT carry cloud credentials or remote target.
    let pairing = Profile::load(&core).unwrap().to_pairing();
    assert!(pairing.remote.is_none());
    assert!(pairing.code.is_some());

    // Wait for worker to finish first sync and mark archive_established = true in SQLite.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let live = service.live_status().unwrap();
        if live.remote_synced_records == Some(1) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for cloud sync"
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert!(Profile::load(&core)
        .unwrap()
        .remote
        .unwrap()
        .archive_established());

    // Failed credential save during renewal must preserve old config and old credential.
    gd_state.lock().unwrap().expected_token = "tok-new".into();
    creds.set_fail_saves(true);
    assert_eq!(
        service
            .update(UpdateSync::Remote {
                remote: Some(SyncRemoteInput::GoogleDrive {
                    access_token: Some("tok-new".into()),
                    proxy_url: None,
                }),
            })
            .err()
            .unwrap()
            .code,
        ErrorCode::SyncCredentialStore
    );
    assert_eq!(creds.keys(), initial_keys);
    creds.set_fail_saves(false);

    // Successful token renewal writes NEW credential_ref and deletes OLD credential_ref.
    service
        .update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::GoogleDrive {
                access_token: Some("tok-new".into()),
                proxy_url: None,
            }),
        })
        .unwrap();
    let rotated_keys = creds.keys();
    assert_eq!(rotated_keys.len(), 1);
    assert_ne!(rotated_keys, initial_keys);

    // Simulate established archive vanishing on Google Drive -> preflight AND worker report SyncArchiveMissing!
    gd_state.lock().unwrap().files.clear();
    assert_eq!(
        service
            .test_remote(SyncRemoteInput::GoogleDrive {
                access_token: Some("tok-new".into()),
                proxy_url: None,
            })
            .unwrap_err()
            .code,
        ErrorCode::SyncArchiveMissing
    );
    service.update(UpdateSync::SyncRemoteNow).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let live = service.live_status().unwrap();
        if live
            .remote_error
            .as_ref()
            .is_some_and(|e| e.code == ErrorCode::SyncArchiveMissing)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected SyncArchiveMissing when established archive vanished"
        );
        thread::sleep(Duration::from_millis(50));
    }
    // Remote must NOT have been silently overwritten as empty, and local history must remain intact.
    assert!(gd_state.lock().unwrap().files.is_empty());
    assert_eq!(block(core.replica_inventory()).unwrap().len(), 1);

    // Switching to OneDrive succeeds, deletes old Google Drive credential, and syncs to OneDrive.
    let od_test = service
        .test_remote(SyncRemoteInput::OneDrive {
            access_token: Some("od-tok".into()),
            proxy_url: None,
        })
        .unwrap();
    assert!(od_test.replacing_target);
    assert!(!od_test.same_target);
    assert_eq!(od_test.archive_state, SyncArchiveState::Empty);

    service
        .update(UpdateSync::Remote {
            remote: Some(SyncRemoteInput::OneDrive {
                access_token: Some("od-tok".into()),
                proxy_url: None,
            }),
        })
        .unwrap();
    let od_keys = creds.keys();
    assert_eq!(od_keys.len(), 1);
    assert_ne!(od_keys, rotated_keys);

    // Disconnect removes local credential without deleting remote cloud objects.
    service.update(UpdateSync::Remote { remote: None }).unwrap();
    assert!(creds.keys().is_empty());

    service.stop();
    block(core.shutdown()).unwrap();
}

fn seal_empty_manifest(key: [u8; 32], manifest_name: &str) -> Vec<u8> {
    use chacha20poly1305::{
        aead::{Aead, KeyInit, Payload},
        XChaCha20Poly1305, XNonce,
    };

    #[derive(serde::Serialize)]
    struct EmptyManifest {
        version: u8,
        packs: Vec<()>,
        records: Vec<()>,
    }

    let plaintext = rmp_serde::to_vec(&EmptyManifest {
        version: 5,
        packs: Vec::new(),
        records: Vec::new(),
    })
    .unwrap();
    let mut nonce = [9u8; 24];
    getrandom::fill(&mut nonce).unwrap();
    let cipher = XChaCha20Poly1305::new((&key).into());
    let ct = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plaintext,
                aad: manifest_name.as_bytes(),
            },
        )
        .unwrap();
    let mut out = Vec::from(b"UClip encrypted sync v1\0".as_slice());
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ct);
    out
}

fn seal_divergent_clip(key: [u8; 32], clip_name: &str, original_ciphertext: &[u8]) -> Vec<u8> {
    use chacha20poly1305::{
        aead::{Aead, KeyInit, Payload},
        XChaCha20Poly1305, XNonce,
    };
    use uclip_core::{ReplicaBody, ReplicaEntry};

    let cipher = XChaCha20Poly1305::new((&key).into());
    let rest = original_ciphertext
        .strip_prefix(b"UClip encrypted sync v1\0")
        .unwrap();
    let (nonce, ct) = rest.split_at(24);
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ct,
                aad: clip_name.as_bytes(),
            },
        )
        .unwrap();
    let mut entry: ReplicaEntry = rmp_serde::from_slice(&plaintext).unwrap();
    if let Some(ReplicaBody::Clip { ref mut text, .. }) = entry.body {
        *text = "divergent conflicting body".into();
    }
    let modified = rmp_serde::to_vec(&entry).unwrap();
    let mut next_nonce = [11u8; 24];
    getrandom::fill(&mut next_nonce).unwrap();
    let next_ct = cipher
        .encrypt(
            XNonce::from_slice(&next_nonce),
            Payload {
                msg: &modified,
                aad: clip_name.as_bytes(),
            },
        )
        .unwrap();
    let mut out = Vec::from(b"UClip encrypted sync v1\0".as_slice());
    out.extend_from_slice(&next_nonce);
    out.extend_from_slice(&next_ct);
    out
}

#[test]
fn file_snapshots_on_cloud_drives() {
    let gd_server = spawn_mock_google_drive(Arc::new(Mutex::new(MockDriveState::new(
        "test-google",
        "perm-1",
    ))));
    let od_server = spawn_mock_onedrive(Arc::new(Mutex::new(MockGraphState::new(
        "test-one", "drive-A", "root-A",
    ))));
    let connector = Arc::new(TestCloudConnector {
        google_api: Some((
            gd_server.base_url("/drive/v3/"),
            gd_server.base_url("/upload/drive/v3/"),
        )),
        onedrive_api: Some(od_server.base_url("/v1.0/")),
    });
    for remote in [
        SyncRemoteInput::GoogleDrive {
            access_token: Some("test-google".into()),
            proxy_url: None,
        },
        SyncRemoteInput::OneDrive {
            access_token: Some("test-one".into()),
            proxy_url: None,
        },
    ] {
        check_file_snapshot(connector.clone(), remote);
    }
}

pub(super) fn check_file_snapshot(connector: Arc<dyn CloudConnector>, remote: SyncRemoteInput) {
    let device = |join| {
        let dir = tempfile::tempdir().unwrap();
        let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
        let sync = SyncService::open_for_test(
            core.clone(),
            dir.path(),
            true,
            connector.clone(),
            Arc::new(MemoryCredentialStore::new()),
        )
        .unwrap();
        sync.update(join).unwrap();
        sync.update(UpdateSync::Lan { enabled: false }).unwrap();
        (dir, core, sync)
    };
    let (dir, a, sender) = device(UpdateSync::Create);
    let (target, b, receiver) = device(UpdateSync::Join {
        code: sender.pairing_code().unwrap(),
    });
    let path = dir.path().join("sample.bin");
    let data = vec![0x73; 360 * 1024];
    std::fs::write(&path, &data).unwrap();
    let clip = block(a.create_clip_version(
        ClipPayload::Files(vec![path.to_str().unwrap().into()]),
        None,
    ))
    .unwrap();
    // Only the reference is synchronized during a normal round.
    for sync in [&sender, &receiver] {
        sync.update(UpdateSync::Remote {
            remote: Some(remote.clone()),
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let status = sync.live_status().unwrap();
            if status.remote_synced_records == Some(1) {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "sync failed: {:?}",
                status.remote_error
            );
            thread::sleep(Duration::from_millis(30));
        }
    }
    let status = receiver.remote_file_status(clip.clone()).unwrap();
    assert_eq!(status.role, uclip_core::RemoteFileRole::Receiver);
    assert!(!status.uploaded);
    assert!(matches!(
        receiver.download_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::MissingFile
    ));
    assert!(matches!(
        receiver.upload_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::Restricted
    ));
    let sent = sender.upload_remote_file(clip.clone()).unwrap();
    assert_eq!(sent.total_bytes, data.len() as u64);
    assert_eq!(sent.state, uclip_core::RemoteFileUploadState::Uploaded);
    let retry = sender.upload_remote_file(clip.clone()).unwrap();
    assert_eq!(
        retry.state,
        uclip_core::RemoteFileUploadState::AlreadyUploaded
    );
    std::fs::write(&path, b"changed after upload").unwrap();
    assert!(matches!(
        sender.upload_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::SyncConflict
    ));

    // Only the current, authorized source can remove the shared snapshot.
    assert!(matches!(
        receiver.delete_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::Restricted
    ));
    let mut stale = clip.clone();
    stale.expected_revision = "999999".into();
    assert!(matches!(
        sender.delete_remote_file(stale),
        Err(e) if e.code == ErrorCode::Conflict
    ));
    let saved = target.path().join("already-downloaded.bin");
    receiver
        .download_remote_file(clip.clone())
        .unwrap()
        .save_single(&saved)
        .unwrap();
    sender.delete_remote_file(clip.clone()).unwrap();
    sender.delete_remote_file(clip.clone()).unwrap();
    assert_eq!(std::fs::read(&saved).unwrap(), data);
    assert_eq!(std::fs::read(&path).unwrap(), b"changed after upload");
    assert!(!sender.remote_file_status(clip.clone()).unwrap().uploaded);
    assert!(!receiver.remote_file_status(clip.clone()).unwrap().uploaded);
    assert!(matches!(
        receiver.download_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::MissingFile
    ));

    // The record and grant survive. Deletion does not require the originals.
    let uploaded = sender.upload_remote_file(clip.clone()).unwrap();
    assert_eq!(uploaded.state, uclip_core::RemoteFileUploadState::Uploaded);
    assert_eq!(uploaded.total_bytes, b"changed after upload".len() as u64);
    std::fs::remove_file(&path).unwrap();
    sender.delete_remote_file(clip.clone()).unwrap();
    assert!(!receiver.remote_file_status(clip.clone()).unwrap().uploaded);
    std::fs::write(&path, &data).unwrap();
    sender.upload_remote_file(clip.clone()).unwrap();
    sender.stop();
    block(a.shutdown()).unwrap();
    std::fs::remove_file(path).unwrap();
    // Source offline and original removed. No LAN or shared filesystem is needed.
    assert!(receiver.remote_file_status(clip.clone()).unwrap().uploaded);
    let files = receiver.download_remote_file(clip.clone()).unwrap();
    assert!(matches!(
        receiver.download_remote_file(clip.clone()),
        Err(e) if e.code == ErrorCode::Busy
    ));
    assert_eq!(files.single_file_name(), Some("sample.bin"));
    let dest = target.path().join("received.bin");
    files.save_single(&dest).unwrap();
    assert_eq!(std::fs::read(dest).unwrap(), data);
    drop(files);
    receiver
        .update(UpdateSync::Remote { remote: None })
        .unwrap();
    assert_eq!(
        receiver.remote_file_status(clip.clone()).unwrap().role,
        uclip_core::RemoteFileRole::Unavailable
    );
    assert!(matches!(
        receiver.download_remote_file(clip),
        Err(e) if e.code == ErrorCode::Restricted
    ));
    receiver.stop();
    block(b.shutdown()).unwrap();
}

#[test]
fn google_drive_remove_remote_file_clears_duplicates_and_cache() {
    let state = Arc::new(Mutex::new(MockDriveState::new("test-token", "perm-del")));
    let server = spawn_mock_google_drive(state.clone());
    let http = CloudHttp::with_test_ca(None, TEST_CA_PEM).unwrap();
    let mut store = GoogleDrive::connect_for_test(
        http,
        "test-token",
        "ns-delete",
        None,
        server.base_url("/drive/v3/"),
        server.base_url("/upload/drive/v3/"),
        vec!["127.0.0.1".into()],
        64 * 1024,
        256 * 1024,
    )
    .unwrap();

    let name = format!("{}.ufile", "a".repeat(64));
    let name = name.as_str();
    assert!(store
        .create(Area::Objects, name, b"copy-one".to_vec())
        .unwrap());
    assert!(store
        .create(Area::Objects, "keep-history.clip", b"history".to_vec())
        .unwrap());
    let moved_id = {
        let mut st = state.lock().unwrap();
        let file = st.files.iter_mut().find(|f| f.name == name).unwrap();
        file.name = "moved".into();
        file.id.clone()
    };
    // Only a fresh lookup can authorize deletion. The old ID is still cached.
    store.remove_remote_file(name).unwrap();
    assert!(state.lock().unwrap().files.iter().any(|f| f.id == moved_id));
    assert!(store.create(Area::Objects, name, b"new".to_vec()).unwrap());
    // Inject a second duplicate physical file with the same logical name on the server.
    {
        let mut st = state.lock().unwrap();
        let mut dup = st.files.iter().find(|f| f.name == name).unwrap().clone();
        dup.id = "dup-ufile-2".into();
        st.files.push(dup);
    }

    // Reject non-.ufile names without touching history objects.
    assert!(store.remove_remote_file("keep-history.clip").is_err());
    assert!(store.remove_remote_file("../escape.ufile").is_err());

    // Remove deletes both copies and evicts the cache so subsequent checks see it gone.
    store.remove_remote_file(name).unwrap();
    assert!(store.object_revision(name).unwrap().is_none());
    assert!(store
        .read_candidates(Area::Objects, name, 1024)
        .unwrap()
        .is_empty());
    assert!(store
        .object_revision("keep-history.clip")
        .unwrap()
        .is_some());
    // Idempotent repeat and clean re-upload on the same store instance.
    store.remove_remote_file(name).unwrap();
    assert!(store
        .create(Area::Objects, name, b"copy-three".to_vec())
        .unwrap());
}

#[test]
fn onedrive_remove_remote_file_evicts_cache_and_rejects_folders_or_other_objects() {
    let state = Arc::new(Mutex::new(MockGraphState::new(
        "test-token",
        "drive-del",
        "root-del",
    )));
    let server = spawn_mock_onedrive(state.clone());
    let http = CloudHttp::with_test_ca(None, TEST_CA_PEM).unwrap();
    let mut store = OneDrive::connect_for_test(
        http,
        "test-token",
        "ns-od-delete",
        None,
        false,
        false,
        server.base_url("/v1.0/"),
        vec!["127.0.0.1".into()],
        256 * 1024,
    )
    .unwrap();

    let name = format!("{}.ufile", "a".repeat(64));
    let name = name.as_str();
    assert!(store
        .create(Area::Objects, name, b"payload".to_vec())
        .unwrap());
    assert!(store
        .create(Area::Objects, "keep.clip", b"clip-data".to_vec())
        .unwrap());
    assert!(store.object_revision(name).unwrap().is_some());

    assert!(store.remove_remote_file("keep.clip").is_err());
    assert!(store.remove_remote_file("").is_err());

    store.remove_remote_file(name).unwrap();
    assert!(store.object_revision(name).unwrap().is_none());
    assert!(store.read(Area::Objects, name, 1024).unwrap().is_none());
    assert!(store.object_revision("keep.clip").unwrap().is_some());

    // Idempotent when already missing.
    store.remove_remote_file(name).unwrap();

    // A folder replacing the file under its original name must survive.
    assert!(store.create(Area::Objects, name, b"new".to_vec()).unwrap());
    let id = {
        let mut st = state.lock().unwrap();
        let node = st.nodes.values_mut().find(|n| n.name == name).unwrap();
        node.is_folder = true;
        node.id.clone()
    };
    assert!(store.remove_remote_file(name).is_err());
    assert!(state.lock().unwrap().nodes.contains_key(&id));
}

#[test]
fn webdav_private_ca_is_scoped_to_this_connection() {
    use super::dav::Dav;
    let requests = Arc::new(AtomicUsize::new(0));
    let hits = Arc::clone(&requests);
    let server = TlsTestServer::start(move |req| {
        hits.fetch_add(1, Ordering::Relaxed);
        if !req.headers.contains_key("authorization") {
            return HttpResp::empty(401);
        }
        match req.method.as_str() {
            "MKCOL" => HttpResp::empty(201),
            "GET" => HttpResp::bytes(200, b"archive".to_vec()),
            "PUT" if req.body == b"snapshot" => HttpResp::empty(201),
            "MOVE" => HttpResp::empty(201),
            _ => HttpResp::empty(404),
        }
    });
    let url = server.base_url("/dav/");
    let connect = |pem| Dav::connect(url.as_str(), "test", "local", "fixture", pem);
    let reject = || {
        let error = connect(None)
            .err()
            .expect("system trust must reject the test server");
        assert_eq!(error.code, ErrorCode::SyncCertificate);
    };
    reject();
    assert_eq!(requests.load(Ordering::Relaxed), 0);
    let mut dav = connect(Some(std::str::from_utf8(TEST_CA_PEM).unwrap())).unwrap();
    assert_eq!(
        dav.read(Area::Objects, "a", 128).unwrap(),
        Some(b"archive".to_vec())
    );
    assert!(dav
        .create(Area::Objects, "b", b"snapshot".to_vec())
        .unwrap());
    reject();
    assert_eq!(requests.load(Ordering::Relaxed), 6);
}

#[test]
fn webdav_local_trust_survives_restart_but_not_pairing_and_rejects_invalid_pem() {
    let dir = tempfile::tempdir().unwrap();
    let core = block(CoreService::open(dir.path().join("db.sqlite3"))).unwrap();
    let service = SyncService::configure(core.clone(), dir.path()).unwrap();
    service.update(UpdateSync::Create).unwrap();
    let remote = |pem| UpdateSync::Remote {
        remote: Some(SyncRemoteInput::Webdav {
            url: "https://example.test/dav".to_owned(),
            username: "test".to_owned(),
            password: "test-only-secret".to_owned(),
            trusted_certificate_pem: pem,
        }),
    };
    let cert = std::str::from_utf8(TEST_CA_PEM).unwrap();
    service.update(remote(Some(cert.to_owned()))).unwrap();
    for bad in [
        String::new(),
        "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----".to_owned(),
        format!("{cert}\n{cert}"),
        format!("{cert}\n-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----"),
        format!("{}{cert}", " ".repeat(8192)),
    ] {
        assert_eq!(
            service.update(remote(Some(bad))).err().unwrap().code,
            ErrorCode::SyncCertificate
        );
    }
    drop(service);
    let reopened = SyncService::configure(core.clone(), dir.path()).unwrap();
    let status = reopened.status().unwrap();
    assert!(matches!(&status.remote, Some(SyncRemoteSettings::Webdav {
        trusted_certificate_pem: Some(pem), ..
    }) if pem == cert));
    assert!(!serde_json::to_string(&status)
        .unwrap()
        .contains("test-only-secret"));
    assert!(Profile::load(&core).unwrap().to_pairing().remote.is_none());
    reopened.update(remote(None)).unwrap();
    let profile = Profile::load(&core).unwrap();
    assert!(profile.to_pairing().remote.is_some());
    assert!(!serde_json::to_string(&profile)
        .unwrap()
        .contains("trustedCertificatePem"));
}

#[test]
fn switching_groups_reuses_local_webdav_and_downloads_the_original_history() {
    use uclip_core::SyncJoinMode;

    let files = Mutex::new(HashMap::<String, Vec<u8>>::new());
    let server = TlsTestServer::start(move |req| {
        if req.headers.get("authorization").map(String::as_str) != Some("Basic dGVzdDpsb2NhbA==") {
            return HttpResp::empty(401);
        }
        let mut files = files.lock().unwrap();
        match req.method.as_str() {
            "MKCOL" => HttpResp::empty(201),
            "PROPFIND" => {
                let mut body = String::from("<multistatus>");
                for (path, data) in files
                    .iter()
                    .filter(|(path, _)| path.starts_with(&req.target))
                {
                    body.push_str(&format!(
                        "<response><href>{path}</href><getcontentlength>{}</getcontentlength></response>",
                        data.len()
                    ));
                }
                body.push_str("</multistatus>");
                HttpResp::bytes(207, body.into_bytes())
            }
            "GET" | "HEAD" => files.get(&req.target).map_or_else(
                || HttpResp::empty(404),
                |bytes| HttpResp::bytes(200, bytes.clone()),
            ),
            "PUT" => {
                files.insert(req.target, req.body);
                HttpResp::empty(201)
            }
            "MOVE" => {
                let destination = Url::parse(&req.headers["destination"]).unwrap();
                let Some(data) = files.remove(&req.target) else {
                    return HttpResp::empty(404);
                };
                if files.contains_key(destination.path()) {
                    return HttpResp::empty(412);
                }
                files.insert(destination.path().into(), data);
                HttpResp::empty(201)
            }
            "DELETE" => {
                files.remove(&req.target);
                HttpResp::empty(204)
            }
            _ => HttpResp::empty(404),
        }
    });
    let root = tempfile::tempdir().unwrap();
    let setup = |label: &str| {
        let dir = root.path().join(label);
        std::fs::create_dir(&dir).unwrap();
        let core = block(CoreService::open(dir.join("db.sqlite3"))).unwrap();
        let local = block(core.create_text(label.into())).unwrap();
        let service = SyncService::configure(core.clone(), &dir).unwrap();
        service.update(UpdateSync::Create).unwrap();
        service.update(UpdateSync::Lan { enabled: false }).unwrap();
        service
            .update(UpdateSync::Remote {
                remote: Some(SyncRemoteInput::Webdav {
                    url: server.base_url("/dav/").to_string(),
                    username: "test".into(),
                    password: "local".into(),
                    trusted_certificate_pem: Some(std::str::from_utf8(TEST_CA_PEM).unwrap().into()),
                }),
            })
            .unwrap();
        drop(service);
        let live = SyncService::start(core.clone(), &dir).unwrap();
        (live, core, local)
    };
    let wait_for = |s: &SyncService, count| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let status = s.live_status().unwrap();
            if !status.remote_syncing && status.remote_synced_records == Some(count) {
                return;
            }
            assert!(
                status.remote_error.is_none() && Instant::now() < deadline,
                "expected {count}, got {:?}, error {:?}",
                status.remote_synced_records,
                status.remote_error.map(|e| e.code)
            );
            thread::sleep(Duration::from_millis(30));
        }
    };
    let (original, _, shared) = setup("original");
    wait_for(&original, 1);
    let key = original.pairing_code().unwrap();
    let target = original.status().unwrap().group_id.unwrap();
    original.stop();
    let (client, core, private) = setup("private");
    wait_for(&client, 1);
    let old = client.pairing_code().unwrap();
    assert_ne!(
        client.status().unwrap().group_id.as_deref(),
        Some(target.as_str())
    );
    assert!(block(core.read_clip(shared.clone())).is_err());
    let preview = client.prepare_join(&key).unwrap();
    assert_eq!(preview.group_id, target);
    assert!(matches!(
        preview.remote,
        Some(SyncRemoteSettings::Webdav {
            trusted_certificate_pem: Some(_),
            ..
        })
    ));
    assert_eq!(client.pairing_code().unwrap(), old);
    let status = client
        .update(UpdateSync::SwitchGroup {
            id: preview.id,
            mode: SyncJoinMode::NewRecords,
        })
        .unwrap();
    assert!(!status.lan_enabled);
    assert_eq!(status.group_id, Some(target));
    assert_eq!(status.local_only_records, Some(1));
    wait_for(&client, 1);
    assert_eq!(
        block(core.read_clip(shared)).unwrap(),
        ClipPayload::Text("original".into())
    );
    assert_eq!(
        block(core.read_clip(private)).unwrap(),
        ClipPayload::Text("private".into())
    );
    assert_eq!(block(core.replica_inventory()).unwrap().len(), 1);
    let backup = root
        .path()
        .join("private")
        .join(status.history_backup_folder.unwrap())
        .join("foundation.sqlite3");
    let before = block(CoreService::open(backup)).unwrap();
    assert_eq!(SyncService::configured_code(&before).unwrap(), old);
    assert_eq!(SyncService::configured_code(&core).unwrap(), key);
    client.stop();
}
