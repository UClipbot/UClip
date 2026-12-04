use std::{
    error::Error as StdError,
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use reqwest::{
    blocking::{Client, RequestBuilder, Response},
    header::{HeaderMap, LOCATION, RETRY_AFTER},
    StatusCode,
};
use serde::de::DeserializeOwned;
use uclip_core::{AppError, ErrorCode};
use url::Url;

use super::transport::{invalid, limit, unavailable};

pub(super) const MAX_PROXY_URL_BYTES: usize = 256;
pub(super) const MAX_TOKEN_BYTES: usize = 8192;
pub(super) const MAX_JSON_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_ERROR_BODY_BYTES: usize = 64 * 1024;
pub(super) const MAX_REDIRECTS: usize = 3;
pub(super) const MAX_RETRY_AFTER_SECS: u64 = 300;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
pub(super) const CLEANUP_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn invalid_input() -> AppError {
    AppError::new(ErrorCode::InvalidInput)
}

pub(super) fn auth_error() -> AppError {
    AppError::new(ErrorCode::SyncAuthentication)
}

pub(super) fn proxy_error() -> AppError {
    AppError::new(ErrorCode::SyncProxy)
}

pub(super) fn rate_limited() -> AppError {
    AppError::new(ErrorCode::SyncRateLimited)
}

pub(super) fn quota_exceeded() -> AppError {
    AppError::new(ErrorCode::SyncQuotaExceeded)
}

pub(super) fn archive_missing() -> AppError {
    AppError::new(ErrorCode::SyncArchiveMissing)
}

pub(super) fn conflict_error() -> AppError {
    AppError::new(ErrorCode::SyncConflict)
}

/// Validates an explicit HTTP CONNECT proxy URL.
/// First-batch spec only accepts `http://host:port` with no userinfo, path, query, or fragment.
pub(super) fn validate_proxy_url(raw: &str) -> Result<String, AppError> {
    if raw.is_empty()
        || raw.len() > MAX_PROXY_URL_BYTES
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid_input());
    }
    let Some(authority) = raw.strip_prefix("http://") else {
        return Err(invalid_input());
    };
    if authority.is_empty() || authority.contains(['/', '?', '#', '@', '\\']) {
        return Err(invalid_input());
    }
    let url = Url::parse(raw).map_err(|_| invalid_input())?;
    if url.scheme() != "http"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.cannot_be_a_base()
    {
        return Err(invalid_input());
    }
    let host = url
        .host_str()
        .filter(|host| !host.is_empty())
        .ok_or_else(invalid_input)?;
    let port = authority
        .rsplit_once(':')
        .and_then(|(_, port)| port.parse::<u16>().ok())
        .filter(|&port| port != 0)
        .ok_or_else(invalid_input)?;
    Ok(format!("http://{host}:{port}"))
}

pub(super) fn validate_optional_proxy(raw: Option<&str>) -> Result<Option<String>, AppError> {
    match raw {
        None | Some("") => Ok(None),
        Some(value) => validate_proxy_url(value).map(Some),
    }
}

pub(super) fn validate_access_token(raw: &str) -> Result<String, AppError> {
    if raw.is_empty()
        || raw.len() > MAX_TOKEN_BYTES
        || !raw.bytes().all(|b| (0x21..=0x7E).contains(&b))
    {
        return Err(invalid_input());
    }
    Ok(raw.to_owned())
}

pub(super) fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    let seconds = raw.parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds.clamp(1, MAX_RETRY_AFTER_SECS)))
}

pub(super) fn record_retry_after(slot: &AtomicU64, headers: &HeaderMap) {
    if let Some(delay) = parse_retry_after(headers) {
        slot.store(delay.as_secs(), Ordering::Release);
    }
}

pub(super) fn same_https_origin(candidate: &Url, expected: &Url) -> bool {
    candidate.scheme() == "https"
        && expected.scheme() == "https"
        && candidate.username().is_empty()
        && candidate.password().is_none()
        && candidate.fragment().is_none()
        && !candidate.cannot_be_a_base()
        && candidate
            .host_str()
            .zip(expected.host_str())
            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        && candidate.port_or_known_default() == expected.port_or_known_default()
}

pub(super) fn is_allowed_https_host(url: &Url, allowed_suffixes: &[String]) -> bool {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.cannot_be_a_base()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    allowed_suffixes.iter().any(|allowed| {
        let allowed = allowed.to_ascii_lowercase();
        host == allowed
            || (host.len() > allowed.len()
                && host.ends_with(&allowed)
                && host.as_bytes()[host.len() - allowed.len() - 1] == b'.')
    })
}

pub(super) fn validate_redirect_target(
    location: &str,
    allowed_hosts: &[String],
) -> Result<Url, AppError> {
    if location.is_empty() || location.len() > 8192 || location.chars().any(char::is_control) {
        return Err(invalid());
    }
    let url = Url::parse(location).map_err(|_| invalid())?;
    if !is_allowed_https_host(&url, allowed_hosts) {
        return Err(invalid());
    }
    Ok(url)
}

#[derive(Clone)]
pub(super) struct CloudHttp {
    client: Client,
    using_proxy: bool,
}

impl CloudHttp {
    /// Production HTTP client builder: disables environment proxies, enforces TLS,
    /// disables automatic redirects, and uses either explicit direct or HTTP CONNECT routing.
    pub fn new(proxy_url: Option<&str>) -> Result<Self, AppError> {
        Self::build(proxy_url, None)
    }

    #[cfg(test)]
    pub fn with_test_ca(proxy_url: Option<&str>, ca_pem: &[u8]) -> Result<Self, AppError> {
        Self::build(proxy_url, Some(ca_pem))
    }

    fn build(proxy_url: Option<&str>, extra_root_ca: Option<&[u8]>) -> Result<Self, AppError> {
        let normalized_proxy = validate_optional_proxy(proxy_url)?;
        let mut builder = Client::builder()
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none());
        let using_proxy = if let Some(proxy) = normalized_proxy {
            let proxy = reqwest::Proxy::all(&proxy).map_err(|_| invalid_input())?;
            builder = builder.proxy(proxy);
            true
        } else {
            false
        };
        if let Some(ca_pem) = extra_root_ca {
            let cert = reqwest::Certificate::from_pem(ca_pem).map_err(|_| invalid_input())?;
            builder = builder.add_root_certificate(cert);
        }
        let client = builder.build().map_err(|_| unavailable())?;
        Ok(Self {
            client,
            using_proxy,
        })
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn send(&self, request: RequestBuilder) -> Result<Response, AppError> {
        request
            .send()
            .map_err(|error| classify_transport_error(&error, self.using_proxy))
    }

    /// Executes a GET with Bearer auth on the API origin and follows bounded HTTPS redirects
    /// to allowed download hosts WITHOUT forwarding the `Authorization` header.
    pub fn get_media_with_redirects(
        &self,
        url: Url,
        token: &str,
        allowed_hosts: &[String],
        bound: usize,
        retry_after: &AtomicU64,
        map_error: impl Fn(StatusCode, &[u8]) -> AppError,
    ) -> Result<Option<Vec<u8>>, AppError> {
        let mut current = url;
        let mut include_bearer = true;
        for hop in 0..=MAX_REDIRECTS {
            let mut req = self.client.get(current.clone());
            if include_bearer {
                req = req.bearer_auth(token);
            }
            let response = self.send(req)?;
            let status = response.status();
            if status == StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if matches!(
                status,
                StatusCode::MOVED_PERMANENTLY
                    | StatusCode::FOUND
                    | StatusCode::SEE_OTHER
                    | StatusCode::TEMPORARY_REDIRECT
                    | StatusCode::PERMANENT_REDIRECT
            ) {
                if hop == MAX_REDIRECTS {
                    return Err(invalid());
                }
                let location = response
                    .headers()
                    .get(LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .ok_or_else(invalid)?;
                current = validate_redirect_target(location, allowed_hosts)?;
                // Never forward OAuth Bearer token across redirect hops.
                include_bearer = false;
                continue;
            }
            if status.is_success() {
                return read_bounded(response, bound).map(Some);
            }
            record_retry_after(retry_after, response.headers());
            let body = read_error_body(response);
            return Err(map_error(status, &body));
        }
        Err(invalid())
    }
}

pub(super) fn read_bounded(response: Response, bound: usize) -> Result<Vec<u8>, AppError> {
    if response
        .content_length()
        .is_some_and(|size| size > bound as u64)
    {
        return Err(limit());
    }
    let mut data = Vec::new();
    response
        .take(bound as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| unavailable())?;
    if data.len() > bound {
        return Err(limit());
    }
    Ok(data)
}

pub(super) fn read_error_body(response: Response) -> Vec<u8> {
    let mut data = Vec::new();
    let _ = response
        .take(MAX_ERROR_BODY_BYTES as u64)
        .read_to_end(&mut data);
    data
}

pub(super) fn read_json<T: DeserializeOwned>(
    response: Response,
    bound: usize,
) -> Result<T, AppError> {
    let bytes = read_bounded(response, bound)?;
    serde_json::from_slice(&bytes).map_err(|_| invalid())
}

fn classify_transport_error(error: &reqwest::Error, using_proxy: bool) -> AppError {
    if error.is_builder() {
        return invalid_input();
    }
    if using_proxy {
        let mut looks_like_proxy = error.is_connect();
        if !looks_like_proxy {
            let mut current: Option<&(dyn StdError + 'static)> = Some(error);
            while let Some(source) = current {
                let text = source.to_string().to_ascii_lowercase();
                if text.contains("proxy")
                    || text.contains("tunnel")
                    || text.contains("407")
                    || text.contains("connect")
                {
                    looks_like_proxy = true;
                    break;
                }
                current = source.source();
            }
        }
        if looks_like_proxy {
            return proxy_error();
        }
    }
    unavailable()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_validation_accepts_only_http_host_port() {
        assert_eq!(
            validate_proxy_url("http://127.0.0.1:8080").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_proxy_url("http://proxy.internal:3128").unwrap(),
            "http://proxy.internal:3128"
        );
        assert_eq!(
            validate_proxy_url("http://[::1]:8888").unwrap(),
            "http://[::1]:8888"
        );
        assert_eq!(
            validate_proxy_url("http://proxy.internal:80").unwrap(),
            "http://proxy.internal:80"
        );

        for rejected in [
            "",
            "https://127.0.0.1:8080",
            "socks5://127.0.0.1:1080",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://user:pass@127.0.0.1:8080",
            "http://user@127.0.0.1:8080",
            "http://127.0.0.1:8080/",
            "http://127.0.0.1:8080/path",
            "http://127.0.0.1:8080?a=b",
            "http://127.0.0.1:8080#frag",
            "http://127.0.0.1:8080\n",
            " http://127.0.0.1:8080",
        ] {
            assert_eq!(
                validate_proxy_url(rejected).unwrap_err().code,
                ErrorCode::InvalidInput,
                "should reject: {rejected:?}"
            );
        }
    }

    #[test]
    fn allowed_host_check_rejects_lookalikes_and_http() {
        let allowed = vec!["googleapis.com".into(), "1drv.com".into()];
        assert!(is_allowed_https_host(
            &Url::parse("https://www.googleapis.com/drive/v3/files").unwrap(),
            &allowed
        ));
        assert!(is_allowed_https_host(
            &Url::parse("https://abc.files.1drv.com/y4m").unwrap(),
            &allowed
        ));
        for bad in [
            "http://www.googleapis.com/drive/v3/files",
            "https://evilgoogleapis.com/drive/v3/files",
            "https://googleapis.com.evil.test/x",
            "https://user:pass@www.googleapis.com/x",
            "https://www.googleapis.com/x#frag",
        ] {
            assert!(
                !is_allowed_https_host(&Url::parse(bad).unwrap(), &allowed),
                "should reject: {bad}"
            );
        }
    }
}
