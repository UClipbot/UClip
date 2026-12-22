use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    thread,
    time::Duration,
};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::{header::LOCATION, StatusCode};
use serde::Deserialize;
use uclip_core::{AppError, ErrorCode};
use url::Url;
use uuid::Uuid;

use super::{
    archive::{
        is_remote_file_object, ArchiveFile, ArchiveStore, Area, CandidateRead, FileRevision,
        ObjectRead, ObjectUpload, PARALLEL_READS,
    },
    cloud_http::{
        archive_missing, auth_error, conflict_error, is_allowed_https_host, quota_exceeded,
        rate_limited, read_error_body, read_json, record_retry_after, validate_access_token,
        CloudHttp, CLEANUP_TIMEOUT, MAX_JSON_RESPONSE_BYTES,
    },
    transport::{invalid, limit, unavailable},
};

const PROD_API_BASE: &str = "https://www.googleapis.com/drive/v3/";
const PROD_UPLOAD_BASE: &str = "https://www.googleapis.com/upload/drive/v3/";
const PROD_ALLOWED_HOSTS: &[&str] = &["googleapis.com", "googleusercontent.com"];

const MAX_MANIFEST_PAGES: usize = 32;
const MAX_OBJECT_PAGES: usize = 200;
const MAX_MANIFEST_ITEMS: usize = 8_192;
const MAX_OBJECT_ITEMS: usize = 150_000;
const ID_PREALLOC_BATCH: usize = 32;
const PARALLEL_WRITES: usize = 4;
const OBJECT_BATCH_SIZE: usize = 16;
const RESUMABLE_CHUNK_SIZE: usize = 2 * 1024 * 1024; // Multiple of 256 KiB.
const RESUMABLE_THRESHOLD: usize = 2 * 1024 * 1024;
const MAX_RESUMABLE_RETRIES: usize = 2;
const MAX_NAME_CANDIDATES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct GoogleAccount {
    pub permission_id: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
struct DriveFile {
    id: String,
    size: Option<u64>,
    version: Option<String>,
}

#[derive(Deserialize)]
struct AboutResponse {
    user: Option<AboutUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AboutUser {
    permission_id: Option<String>,
    email_address: Option<String>,
    display_name: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileListResponse {
    next_page_token: Option<String>,
    incomplete_search: Option<bool>,
    #[serde(default)]
    files: Vec<FileMetadata>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileMetadata {
    id: Option<String>,
    name: Option<String>,
    mime_type: Option<String>,
    size: Option<String>,
    version: Option<String>,
    trashed: Option<bool>,
    #[serde(default)]
    app_properties: HashMap<String, String>,
}

#[derive(Deserialize)]
struct GeneratedIdsResponse {
    #[serde(default)]
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct DriveErrorEnvelope {
    error: Option<DriveErrorBody>,
}

#[derive(Deserialize)]
struct DriveErrorBody {
    #[serde(default)]
    errors: Vec<DriveErrorItem>,
}

#[derive(Deserialize)]
struct DriveErrorItem {
    reason: Option<String>,
}

pub(super) struct GoogleDrive {
    http: CloudHttp,
    token: String,
    namespace: String,
    api_base: Url,
    upload_base: Url,
    allowed_hosts: Vec<String>,
    account: GoogleAccount,
    manifests: Mutex<HashMap<String, Vec<DriveFile>>>,
    objects: Mutex<HashMap<String, Vec<DriveFile>>>,
    id_pool: Mutex<VecDeque<String>>,
    retry_after_secs: AtomicU64,
    resumable_threshold: usize,
    resumable_chunk_size: usize,
}

impl GoogleDrive {
    /// Production entry point using fixed Google Drive v3 API endpoints.
    pub fn connect(
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_account_id: Option<&str>,
    ) -> Result<Self, AppError> {
        let http = CloudHttp::new(proxy_url)?;
        let api_base = Url::parse(PROD_API_BASE).map_err(|_| unavailable())?;
        let upload_base = Url::parse(PROD_UPLOAD_BASE).map_err(|_| unavailable())?;
        let allowed_hosts = PROD_ALLOWED_HOSTS.iter().map(|s| (*s).to_owned()).collect();
        Self::connect_internal(
            http,
            token,
            namespace,
            expected_account_id,
            api_base,
            upload_base,
            allowed_hosts,
            RESUMABLE_THRESHOLD,
            RESUMABLE_CHUNK_SIZE,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn connect_for_test(
        http: CloudHttp,
        token: &str,
        namespace: &str,
        expected_account_id: Option<&str>,
        api_base: Url,
        upload_base: Url,
        allowed_hosts: Vec<String>,
        resumable_threshold: usize,
        resumable_chunk_size: usize,
    ) -> Result<Self, AppError> {
        Self::connect_internal(
            http,
            token,
            namespace,
            expected_account_id,
            api_base,
            upload_base,
            allowed_hosts,
            resumable_threshold,
            resumable_chunk_size,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_internal(
        http: CloudHttp,
        token: &str,
        namespace: &str,
        expected_account_id: Option<&str>,
        api_base: Url,
        upload_base: Url,
        allowed_hosts: Vec<String>,
        resumable_threshold: usize,
        resumable_chunk_size: usize,
    ) -> Result<Self, AppError> {
        let token = validate_access_token(token)?;
        let retry_after_secs = AtomicU64::new(0);
        let account = fetch_account(&http, &api_base, &token, &retry_after_secs)?;
        if let Some(expected) = expected_account_id {
            if expected != account.permission_id {
                return Err(archive_missing());
            }
        }
        Ok(Self {
            http,
            token,
            namespace: namespace.to_owned(),
            api_base,
            upload_base,
            allowed_hosts,
            account,
            manifests: Mutex::new(HashMap::new()),
            objects: Mutex::new(HashMap::new()),
            id_pool: Mutex::new(VecDeque::new()),
            retry_after_secs,
            resumable_threshold,
            resumable_chunk_size,
        })
    }

    pub fn account(&self) -> &GoogleAccount {
        &self.account
    }

    pub fn retry_after(&self) -> Option<Duration> {
        let secs = self.retry_after_secs.load(Ordering::Acquire);
        (secs > 0).then(|| Duration::from_secs(secs))
    }

    fn map_index(&self, area: Area) -> &Mutex<HashMap<String, Vec<DriveFile>>> {
        match area {
            Area::Manifests => &self.manifests,
            Area::Objects => &self.objects,
        }
    }

    fn query_files(
        &self,
        area: Area,
        logical_name: Option<&str>,
    ) -> Result<HashMap<String, Vec<DriveFile>>, AppError> {
        let max_pages = match area {
            Area::Manifests => MAX_MANIFEST_PAGES,
            Area::Objects => MAX_OBJECT_PAGES,
        };
        let max_items = match area {
            Area::Manifests => MAX_MANIFEST_ITEMS,
            Area::Objects => MAX_OBJECT_ITEMS,
        };
        let mut q = format!(
            "'appDataFolder' in parents and trashed = false and appProperties has {{ key='uclip_ns' and value='{}' }} and appProperties has {{ key='uclip_area' and value='{}' }}",
            escape_query_value(&self.namespace),
            escape_query_value(area.name()),
        );
        if let Some(name) = logical_name {
            q.push_str(&format!(
                " and appProperties has {{ key='uclip_name' and value='{}' }}",
                escape_query_value(name)
            ));
        }

        let snapshot = logical_name.is_some_and(is_remote_file_object);
        let fields = if snapshot {
            "nextPageToken,incompleteSearch,files(id,name,mimeType,size,version,trashed,appProperties)"
        } else {
            "nextPageToken,incompleteSearch,files(id,name,size,version,trashed,appProperties)"
        };
        let mut grouped: HashMap<String, Vec<DriveFile>> = HashMap::new();
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut seen_tokens: HashSet<String> = HashSet::new();
        let mut next_token: Option<String> = None;

        for _ in 0..max_pages {
            let mut url = self.api_base.join("files").map_err(|_| invalid())?;
            {
                let mut pairs = url.query_pairs_mut();
                pairs.append_pair("spaces", "appDataFolder");
                pairs.append_pair("q", &q);
                pairs.append_pair("fields", fields);
                pairs.append_pair("pageSize", "1000");
                if let Some(token) = &next_token {
                    pairs.append_pair("pageToken", token);
                }
            }
            let response = self
                .http
                .send(self.http.client().get(url).bearer_auth(&self.token))?;
            if !response.status().is_success() {
                record_retry_after(&self.retry_after_secs, response.headers());
                let status = response.status();
                let body = read_error_body(response);
                return Err(map_drive_error(status, &body));
            }
            let page: FileListResponse = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
            if page.incomplete_search == Some(true) {
                // Never treat an incomplete search as a full listing or empty archive.
                return Err(invalid());
            }
            for item in page.files {
                if item.trashed == Some(true) {
                    continue;
                }
                let Some(id) = item.id.filter(|id| is_valid_id(id)) else {
                    continue;
                };
                let Some(name) = item.name else {
                    continue;
                };
                let matches = match logical_name {
                    Some(_) => area.matches_lookup(&name),
                    None => area.matches(&name),
                };
                if !matches {
                    continue;
                }
                if item.app_properties.get("uclip_ns").map(String::as_str)
                    != Some(self.namespace.as_str())
                    || item.app_properties.get("uclip_area").map(String::as_str)
                        != Some(area.name())
                    || item.app_properties.get("uclip_name").map(String::as_str)
                        != Some(name.as_str())
                {
                    continue;
                }
                if let Some(expected) = logical_name {
                    if name != expected {
                        continue;
                    }
                }
                if snapshot
                    && matches!(
                        item.mime_type.as_deref(),
                        None | Some("application/vnd.google-apps.folder")
                    )
                {
                    return Err(invalid());
                }
                if !seen_ids.insert(id.clone()) {
                    continue;
                }
                if seen_ids.len() > max_items {
                    return Err(limit());
                }
                let size = item.size.as_deref().and_then(|s| s.parse::<u64>().ok());
                grouped.entry(name).or_default().push(DriveFile {
                    id,
                    size,
                    version: item.version,
                });
            }
            match page.next_page_token.filter(|t| !t.is_empty()) {
                Some(token) => {
                    if !seen_tokens.insert(token.clone()) {
                        return Err(invalid());
                    }
                    next_token = Some(token);
                }
                None => return Ok(grouped),
            }
        }
        Err(limit())
    }

    fn take_preallocated_id(&self) -> Result<String, AppError> {
        {
            let mut pool = self.id_pool.lock().map_err(|_| unavailable())?;
            if let Some(id) = pool.pop_front() {
                return Ok(id);
            }
        }
        let mut url = self
            .api_base
            .join("files/generateIds")
            .map_err(|_| invalid())?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("count", &ID_PREALLOC_BATCH.to_string());
            pairs.append_pair("space", "appDataFolder");
            pairs.append_pair("fields", "ids");
        }
        let response = self
            .http
            .send(self.http.client().get(url).bearer_auth(&self.token))?;
        if !response.status().is_success() {
            record_retry_after(&self.retry_after_secs, response.headers());
            let status = response.status();
            let body = read_error_body(response);
            return Err(map_drive_error(status, &body));
        }
        let generated: GeneratedIdsResponse = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
        let valid_ids: Vec<String> = generated
            .ids
            .into_iter()
            .filter(|id| is_valid_id(id))
            .collect();
        let mut iter = valid_ids.into_iter();
        let first = iter.next().ok_or_else(invalid)?;
        let mut pool = self.id_pool.lock().map_err(|_| unavailable())?;
        pool.extend(iter);
        Ok(first)
    }

    fn download_id(&self, id: &str, bound: usize) -> Result<Option<Vec<u8>>, AppError> {
        let mut url = self
            .api_base
            .join(&format!("files/{}", encode_path_segment(id)))
            .map_err(|_| invalid())?;
        url.query_pairs_mut().append_pair("alt", "media");
        self.http.get_media_with_redirects(
            url,
            &self.token,
            &self.allowed_hosts,
            bound,
            &self.retry_after_secs,
            map_drive_error,
        )
    }

    fn candidates_for(&self, area: Area, name: &str) -> Result<Vec<DriveFile>, AppError> {
        if let Some(files) = self
            .map_index(area)
            .lock()
            .map_err(|_| unavailable())?
            .get(name)
            .cloned()
        {
            return Ok(files);
        }
        let mut queried = self.query_files(area, Some(name))?;
        let files = queried.remove(name).unwrap_or_default();
        if !files.is_empty() {
            self.map_index(area)
                .lock()
                .map_err(|_| unavailable())?
                .insert(name.to_owned(), files.clone());
        }
        Ok(files)
    }

    fn read_all_candidates(&self, area: Area, name: &str, bound: usize) -> CandidateRead {
        let files = self.candidates_for(area, name)?;
        if files.len() > MAX_NAME_CANDIDATES {
            return Err(limit());
        }
        let mut remaining = bound.saturating_mul(2);
        let mut payloads = Vec::with_capacity(files.len());
        for file in files {
            let read_bound = bound.min(remaining);
            if file.size.is_some_and(|size| size > read_bound as u64) {
                return Err(limit());
            }
            if let Some(bytes) = self.download_id(&file.id, read_bound)? {
                remaining -= bytes.len();
                payloads.push(bytes);
            }
        }
        Ok(payloads)
    }

    fn metadata_json(&self, id: &str, area: Area, name: &str) -> Result<Vec<u8>, AppError> {
        let metadata = serde_json::json!({
            "id": id,
            "name": name,
            "parents": ["appDataFolder"],
            "appProperties": {
                "uclip_ns": self.namespace,
                "uclip_area": area.name(),
                "uclip_name": name,
            }
        });
        serde_json::to_vec(&metadata).map_err(|_| invalid())
    }

    fn record_uploaded(&self, area: Area, name: &str, file: DriveFile) {
        if let Ok(mut index) = self.map_index(area).lock() {
            let entry = index.entry(name.to_owned()).or_default();
            if !entry.iter().any(|existing| existing.id == file.id) {
                entry.push(file);
            }
        }
    }

    fn verify_and_parse_metadata(
        &self,
        meta: FileMetadata,
        expected_id: &str,
        area: Area,
        name: &str,
        expected_len: usize,
    ) -> Result<DriveFile, AppError> {
        if meta.trashed == Some(true) {
            return Err(invalid());
        }
        let id = meta.id.filter(|id| id == expected_id).ok_or_else(invalid)?;
        if meta.name.as_deref() != Some(name) {
            return Err(invalid());
        }
        if meta.app_properties.get("uclip_ns").map(String::as_str) != Some(self.namespace.as_str())
            || meta.app_properties.get("uclip_area").map(String::as_str) != Some(area.name())
            || meta.app_properties.get("uclip_name").map(String::as_str) != Some(name)
        {
            return Err(invalid());
        }
        let size = meta.size.as_deref().and_then(|s| s.parse::<u64>().ok());
        if size.is_some_and(|s| s != expected_len as u64) {
            return Err(invalid());
        }
        Ok(DriveFile {
            id,
            size: size.or(Some(expected_len as u64)),
            version: meta.version,
        })
    }

    /// Relocates a pre-allocated file ID after 409 or an unknown transport outcome,
    /// verifying metadata AND exact stored bytes before confirming the upload.
    fn verify_preallocated_after_unknown(
        &self,
        id: &str,
        area: Area,
        name: &str,
        expected_data: &[u8],
    ) -> Result<Option<DriveFile>, AppError> {
        let mut url = self
            .api_base
            .join(&format!("files/{}", encode_path_segment(id)))
            .map_err(|_| invalid())?;
        url.query_pairs_mut()
            .append_pair("fields", "id,name,size,version,trashed,appProperties");
        let response = self
            .http
            .send(self.http.client().get(url).bearer_auth(&self.token))?;
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            record_retry_after(&self.retry_after_secs, response.headers());
            let status = response.status();
            let body = read_error_body(response);
            return Err(map_drive_error(status, &body));
        }
        let meta: FileMetadata = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
        let file = self.verify_and_parse_metadata(meta, id, area, name, expected_data.len())?;
        let Some(remote_bytes) = self.download_id(id, expected_data.len())? else {
            return Ok(None);
        };
        if remote_bytes != expected_data {
            return Err(conflict_error());
        }
        Ok(Some(file))
    }

    fn upload_multipart(
        &self,
        id: &str,
        area: Area,
        name: &str,
        data: &[u8],
    ) -> Result<DriveFile, AppError> {
        let meta_bytes = self.metadata_json(id, area, name)?;
        let boundary = format!("uclip-{}", Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(meta_bytes.len() + data.len() + 256);
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
        body.extend_from_slice(&meta_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
        body.extend_from_slice(data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let mut url = self.upload_base.join("files").map_err(|_| invalid())?;
        url.query_pairs_mut()
            .append_pair("uploadType", "multipart")
            .append_pair("fields", "id,name,size,version,trashed,appProperties");

        let response = self.http.send(
            self.http
                .client()
                .post(url)
                .bearer_auth(&self.token)
                .header(
                    "Content-Type",
                    format!("multipart/related; boundary={boundary}"),
                )
                .body(body),
        );

        match response {
            Ok(resp) if resp.status().is_success() => {
                let meta: FileMetadata = read_json(resp, MAX_JSON_RESPONSE_BYTES)?;
                self.verify_and_parse_metadata(meta, id, area, name, data.len())
            }
            Ok(resp) if resp.status() == StatusCode::CONFLICT => {
                if let Some(file) = self.verify_preallocated_after_unknown(id, area, name, data)? {
                    Ok(file)
                } else {
                    Err(AppError::new(ErrorCode::Conflict))
                }
            }
            Ok(resp) => {
                record_retry_after(&self.retry_after_secs, resp.headers());
                let status = resp.status();
                let body = read_error_body(resp);
                Err(map_drive_error(status, &body))
            }
            Err(error) if error.code == ErrorCode::SyncConnection => {
                if let Ok(Some(file)) = self.verify_preallocated_after_unknown(id, area, name, data)
                {
                    Ok(file)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        }
    }

    fn upload_resumable(
        &self,
        id: &str,
        area: Area,
        name: &str,
        data: &[u8],
    ) -> Result<DriveFile, AppError> {
        let meta_bytes = self.metadata_json(id, area, name)?;
        let mut init_url = self.upload_base.join("files").map_err(|_| invalid())?;
        init_url
            .query_pairs_mut()
            .append_pair("uploadType", "resumable")
            .append_pair("fields", "id,name,size,version,trashed,appProperties");

        let init_resp = self.http.send(
            self.http
                .client()
                .post(init_url)
                .bearer_auth(&self.token)
                .header("Content-Type", "application/json; charset=UTF-8")
                .header("X-Upload-Content-Type", "application/octet-stream")
                .header("X-Upload-Content-Length", data.len().to_string())
                .body(meta_bytes),
        )?;
        if init_resp.status() == StatusCode::CONFLICT {
            if let Some(file) = self.verify_preallocated_after_unknown(id, area, name, data)? {
                return Ok(file);
            }
            return Err(AppError::new(ErrorCode::Conflict));
        }
        if !init_resp.status().is_success() {
            record_retry_after(&self.retry_after_secs, init_resp.headers());
            let status = init_resp.status();
            let body = read_error_body(init_resp);
            return Err(map_drive_error(status, &body));
        }
        let location = init_resp
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(invalid)?;
        let session_url = Url::parse(location).map_err(|_| invalid())?;
        if !is_allowed_https_host(&session_url, &self.allowed_hosts) {
            return Err(invalid());
        }

        let total = data.len();
        let chunk_size = self.resumable_chunk_size.max(256 * 1024);
        let mut offset = 0usize;
        let mut retries = 0usize;

        while offset < total {
            let end = (offset + chunk_size).min(total);
            let range = format!("bytes {offset}-{}/{total}", end - 1);
            // Do not forward OAuth Bearer token to the resumable session URL if its origin differs.
            let resp = self.http.send(
                self.http
                    .client()
                    .put(session_url.clone())
                    .header("Content-Type", "application/octet-stream")
                    .header("Content-Range", range)
                    .body(data[offset..end].to_vec()),
            );
            match resp {
                Ok(r) if r.status().as_u16() == 308 => {
                    let confirmed = committed_offset(r.headers(), end)?;
                    if confirmed < offset || confirmed == total {
                        return Err(invalid());
                    }
                    if confirmed == offset {
                        if retries >= MAX_RESUMABLE_RETRIES {
                            return Err(unavailable());
                        }
                        retries += 1;
                    } else {
                        retries = 0;
                    }
                    offset = confirmed;
                }
                Ok(r) if r.status().is_success() => {
                    if end < total {
                        return Err(invalid());
                    }
                    let meta: FileMetadata = read_json(r, MAX_JSON_RESPONSE_BYTES)?;
                    return self.verify_and_parse_metadata(meta, id, area, name, total);
                }
                Ok(r) if r.status() == StatusCode::CONFLICT => {
                    if let Some(file) =
                        self.verify_preallocated_after_unknown(id, area, name, data)?
                    {
                        return Ok(file);
                    }
                    return Err(AppError::new(ErrorCode::Conflict));
                }
                Ok(r) => {
                    record_retry_after(&self.retry_after_secs, r.headers());
                    let status = r.status();
                    let body = read_error_body(r);
                    return Err(map_drive_error(status, &body));
                }
                Err(error) if error.code == ErrorCode::SyncConnection => {
                    if retries < MAX_RESUMABLE_RETRIES {
                        retries += 1;
                        if let Ok(Some(next_offset)) =
                            self.query_resumable_offset(&session_url, total)
                        {
                            if (offset..total).contains(&next_offset) && next_offset <= end {
                                offset = next_offset;
                                continue;
                            }
                        }
                    }
                    if let Ok(Some(file)) =
                        self.verify_preallocated_after_unknown(id, area, name, data)
                    {
                        return Ok(file);
                    }
                    return Err(error);
                }
                Err(error) => return Err(error),
            }
        }
        Err(invalid())
    }

    fn query_resumable_offset(
        &self,
        session_url: &Url,
        total: usize,
    ) -> Result<Option<usize>, AppError> {
        let resp = self.http.send(
            self.http
                .client()
                .put(session_url.clone())
                .header("Content-Range", format!("bytes */{total}"))
                .header("Content-Length", "0"),
        )?;
        if resp.status().as_u16() == 308 {
            committed_offset(resp.headers(), total).map(Some)
        } else {
            Ok(None)
        }
    }

    fn create_one(&self, area: Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        if data.is_empty() {
            return Err(invalid());
        }
        if !self.candidates_for(area, name)?.is_empty() {
            return Ok(false);
        }
        let id = self.take_preallocated_id()?;
        let file = if data.len() <= self.resumable_threshold {
            self.upload_multipart(&id, area, name, &data)?
        } else {
            self.upload_resumable(&id, area, name, &data)?
        };
        self.record_uploaded(area, name, file);
        Ok(true)
    }
}

impl ArchiveStore for GoogleDrive {
    fn list(&mut self, area: Area) -> Result<Vec<ArchiveFile>, AppError> {
        let grouped = self.query_files(area, None)?;
        let mut files = Vec::with_capacity(grouped.len());
        for (name, candidates) in &grouped {
            files.push(ArchiveFile {
                name: name.clone(),
                revision: combined_revision(candidates),
            });
        }
        *self.map_index(area).lock().map_err(|_| unavailable())? = grouped;
        Ok(files)
    }

    fn object_revision(&mut self, name: &str) -> Result<Option<FileRevision>, AppError> {
        let files = self.candidates_for(Area::Objects, name)?;
        if files.is_empty() {
            return Ok(None);
        }
        Ok(Some(combined_revision(&files)))
    }

    fn read(&mut self, area: Area, name: &str, bound: usize) -> Result<Option<Vec<u8>>, AppError> {
        let mut candidates = self.read_all_candidates(area, name, bound)?;
        match candidates.len() {
            0 => Ok(None),
            1 => Ok(candidates.pop()),
            // Never pick an arbitrary candidate when duplicate logical names exist.
            _ => Err(conflict_error()),
        }
    }

    fn read_candidates(
        &mut self,
        area: Area,
        name: &str,
        bound: usize,
    ) -> Result<Vec<Vec<u8>>, AppError> {
        self.read_all_candidates(area, name, bound)
    }

    fn read_batch_size(&self) -> usize {
        PARALLEL_READS
    }

    fn read_objects(
        &mut self,
        names: &[String],
        bound: usize,
        stopped: Option<&AtomicBool>,
    ) -> Vec<ObjectRead> {
        self.read_object_candidates(names, bound, stopped)
            .into_iter()
            .map(|res| {
                let mut items = res?;
                match items.len() {
                    0 => Ok(None),
                    1 => Ok(items.pop()),
                    _ => Err(conflict_error()),
                }
            })
            .collect()
    }

    fn read_object_candidates(
        &mut self,
        names: &[String],
        bound: usize,
        stopped: Option<&AtomicBool>,
    ) -> Vec<CandidateRead> {
        let this = &*self;
        let mut results = Vec::with_capacity(names.len());
        let mut offset = 0;
        while offset < names.len() {
            if is_stopped(stopped) {
                results.extend((offset..names.len()).map(|_| Err(unavailable())));
                break;
            }
            let end = (offset + PARALLEL_READS).min(names.len());
            let chunk = &names[offset..end];
            let batch = thread::scope(|scope| {
                let jobs: Vec<_> = chunk
                    .iter()
                    .map(|name| {
                        thread::Builder::new().spawn_scoped(scope, move || {
                            if is_stopped(stopped) {
                                return Err(unavailable());
                            }
                            this.read_all_candidates(Area::Objects, name, bound)
                        })
                    })
                    .collect();
                jobs.into_iter()
                    .map(|job| {
                        job.map_err(|_| unavailable())?
                            .join()
                            .map_err(|_| unavailable())?
                    })
                    .collect::<Vec<_>>()
            });
            let fatal = batch.iter().find_map(|res| match res {
                Err(error) if is_fatal_batch_error(error) => Some(error.clone()),
                _ => None,
            });
            results.extend(batch);
            offset = end;
            if let Some(error) = fatal {
                results.extend((offset..names.len()).map(|_| Err(error.clone())));
                break;
            }
        }
        results
    }

    fn create(&mut self, area: Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        self.create_one(area, name, data)
    }

    fn object_batch_size(&self) -> usize {
        OBJECT_BATCH_SIZE
    }

    fn create_objects(
        &mut self,
        objects: Vec<ObjectUpload>,
        stopped: Option<&AtomicBool>,
    ) -> Vec<Result<bool, AppError>> {
        let this = &*self;
        let mut remaining = objects.into_iter();
        let mut results = Vec::new();
        let mut failure: Option<AppError> = None;
        while remaining.len() > 0 && failure.is_none() && !is_stopped(stopped) {
            let chunk: Vec<_> = remaining.by_ref().take(PARALLEL_WRITES).collect();
            let completed = thread::scope(|scope| {
                let jobs: Vec<_> = chunk
                    .into_iter()
                    .map(|object| {
                        thread::Builder::new().spawn_scoped(scope, move || {
                            if is_stopped(stopped) {
                                return Err(unavailable());
                            }
                            this.create_one(Area::Objects, &object.name, object.data)
                        })
                    })
                    .collect();
                jobs.into_iter()
                    .map(|job| {
                        job.map_err(|_| unavailable())?
                            .join()
                            .map_err(|_| unavailable())?
                    })
                    .collect::<Vec<_>>()
            });
            failure = completed.iter().find_map(|res| match res {
                Err(error) if is_fatal_batch_error(error) => Some(error.clone()),
                _ => None,
            });
            results.extend(completed);
        }
        results.extend(remaining.map(|_| Err(failure.clone().unwrap_or_else(unavailable))));
        results
    }

    fn remove_manifest(&mut self, name: &str) -> Result<(), AppError> {
        let files = self
            .manifests
            .lock()
            .ok()
            .and_then(|mut map| map.remove(name))
            .unwrap_or_default();
        for file in files {
            if let Ok(url) = self
                .api_base
                .join(&format!("files/{}", encode_path_segment(&file.id)))
            {
                let _ = self.http.send(
                    self.http
                        .client()
                        .delete(url)
                        .bearer_auth(&self.token)
                        .timeout(CLEANUP_TIMEOUT),
                );
            }
        }
        Ok(())
    }

    fn remove_remote_file(&mut self, name: &str) -> Result<(), AppError> {
        if !is_remote_file_object(name) {
            return Err(invalid());
        }
        // Only fresh, namespace-scoped results may authorize deletion by ID.
        self.objects.lock().map_err(|_| unavailable())?.remove(name);
        let files = self
            .query_files(Area::Objects, Some(name))?
            .remove(name)
            .unwrap_or_default();
        if files.len() > MAX_NAME_CANDIDATES {
            return Err(limit());
        }
        for file in files {
            let url = self
                .api_base
                .join(&format!("files/{}", encode_path_segment(&file.id)))
                .map_err(|_| invalid())?;
            let response = self
                .http
                .send(self.http.client().delete(url).bearer_auth(&self.token))?;
            if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
                continue;
            }
            record_retry_after(&self.retry_after_secs, response.headers());
            let status = response.status();
            let body = read_error_body(response);
            return Err(map_drive_error(status, &body));
        }
        Ok(())
    }
}

fn fetch_account(
    http: &CloudHttp,
    api_base: &Url,
    token: &str,
    retry_after: &AtomicU64,
) -> Result<GoogleAccount, AppError> {
    let mut url = api_base.join("about").map_err(|_| invalid())?;
    url.query_pairs_mut()
        .append_pair("fields", "user(permissionId,emailAddress,displayName)");
    let response = http.send(http.client().get(url).bearer_auth(token))?;
    if !response.status().is_success() {
        record_retry_after(retry_after, response.headers());
        let status = response.status();
        let body = read_error_body(response);
        return Err(map_drive_error(status, &body));
    }
    let about: AboutResponse = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
    let user = about.user.ok_or_else(invalid)?;
    let permission_id = user
        .permission_id
        .filter(|id| is_valid_id(id))
        .ok_or_else(invalid)?;
    let label = user
        .email_address
        .filter(|v| is_safe_label(v))
        .or_else(|| user.display_name.filter(|v| is_safe_label(v)));
    Ok(GoogleAccount {
        permission_id,
        label,
    })
}

fn combined_revision(files: &[DriveFile]) -> FileRevision {
    let mut sorted: Vec<&DriveFile> = files.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut validator = String::new();
    let mut total_size: Option<u64> = Some(0);
    for file in sorted {
        if !validator.is_empty() {
            validator.push(';');
        }
        validator.push_str(&file.id);
        validator.push(':');
        if let Some(version) = &file.version {
            validator.push_str(version);
        }
        validator.push(':');
        if let Some(size) = file.size {
            validator.push_str(&size.to_string());
            total_size = total_size.and_then(|acc| acc.checked_add(size));
        } else {
            total_size = None;
        }
    }
    FileRevision {
        size: total_size,
        validator: (!files.is_empty()
            && files.iter().all(|file| {
                file.version
                    .as_ref()
                    .is_some_and(|version| !version.is_empty())
            }))
        .then_some(validator),
    }
}

fn map_drive_error(status: StatusCode, body: &[u8]) -> AppError {
    if status == StatusCode::UNAUTHORIZED {
        return auth_error();
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return rate_limited();
    }
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        return limit();
    }
    if status == StatusCode::CONFLICT {
        return AppError::new(ErrorCode::Conflict);
    }
    if status == StatusCode::FORBIDDEN {
        if let Ok(envelope) = serde_json::from_slice::<DriveErrorEnvelope>(body) {
            if let Some(err) = envelope.error {
                for item in err.errors {
                    match item.reason.as_deref() {
                        Some("storageQuotaExceeded") => return quota_exceeded(),
                        Some(
                            "rateLimitExceeded"
                            | "userRateLimitExceeded"
                            | "sharingRateLimitExceeded",
                        ) => return rate_limited(),
                        _ => {}
                    }
                }
            }
        }
        return auth_error();
    }
    if status == StatusCode::NOT_FOUND {
        return invalid();
    }
    unavailable()
}

fn committed_offset(headers: &reqwest::header::HeaderMap, upper: usize) -> Result<usize, AppError> {
    let Some(range) = headers.get("Range") else {
        return Ok(0);
    };
    range
        .to_str()
        .ok()
        .and_then(|value| value.trim().strip_prefix("bytes=0-"))
        .and_then(|end| end.parse::<usize>().ok())
        .and_then(|end| end.checked_add(1))
        .filter(|&offset| offset <= upper)
        .ok_or_else(invalid)
}

#[test]
fn resumable_upload_only_advances_past_acknowledged_bytes() {
    let mut headers = reqwest::header::HeaderMap::new();
    assert_eq!(committed_offset(&headers, 8).unwrap(), 0);
    headers.insert("Range", "bytes=0-3".parse().unwrap());
    assert_eq!(committed_offset(&headers, 8).unwrap(), 4);
    for range in ["bytes=1-3", "bytes=0-8", "bytes=0-unavailable"] {
        headers.insert("Range", range.parse().unwrap());
        assert!(committed_offset(&headers, 8).is_err());
    }
    headers.insert("Range", format!("bytes=0-{}", usize::MAX).parse().unwrap());
    assert!(committed_offset(&headers, usize::MAX).is_err());
}

fn escape_query_value(value: &str) -> String {
    value.replace('\\', "\\\\").replace('\'', "\\'")
}

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn encode_path_segment(value: &str) -> String {
    utf8_percent_encode(value, PATH_SEGMENT).to_string()
}

fn is_valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(char::is_control)
        && !value.contains(['/', '\\', '?', '#'])
}

fn is_safe_label(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && trimmed.len() <= 256 && !trimmed.chars().any(char::is_control)
}

fn is_stopped(stopped: Option<&AtomicBool>) -> bool {
    stopped.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn is_fatal_batch_error(error: &AppError) -> bool {
    !matches!(error.code, ErrorCode::SyncData | ErrorCode::LimitExceeded)
}
