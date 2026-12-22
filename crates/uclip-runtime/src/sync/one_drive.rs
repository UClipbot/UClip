use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Mutex,
    },
    thread,
    time::Duration,
};

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use reqwest::StatusCode;
use serde::Deserialize;
use uclip_core::{AppError, ErrorCode};
use url::Url;

use super::{
    archive::{
        is_remote_file_object, ArchiveFile, ArchiveStore, Area, FileRevision, ObjectRead,
        ObjectUpload, PARALLEL_READS,
    },
    cloud_http::{
        archive_missing, auth_error, conflict_error, is_allowed_https_host, quota_exceeded,
        rate_limited, read_error_body, read_json, record_retry_after, same_https_origin,
        validate_access_token, CloudHttp, CLEANUP_TIMEOUT, MAX_JSON_RESPONSE_BYTES,
    },
    transport::{invalid, limit, unavailable},
};

const PROD_API_BASE: &str = "https://graph.microsoft.com/v1.0/";
const PROD_ALLOWED_CDN_HOSTS: &[&str] = &[
    "graph.microsoft.com",
    "1drv.com",
    "sharepoint.com",
    "sharepoint.cn",
    "sharepoint.de",
    "sharepoint.us",
    "livefilestore.com",
    "svc.ms",
    "onedrive.com",
    "storage.live.com",
    "mesh.com",
];

const MAX_MANIFEST_PAGES: usize = 32;
const MAX_OBJECT_PAGES: usize = 200;
const MAX_MANIFEST_ITEMS: usize = 8_192;
const MAX_OBJECT_ITEMS: usize = 150_000;
const PARALLEL_WRITES: usize = 4;
const OBJECT_BATCH_SIZE: usize = 16;
const CHUNK_GRANULARITY: usize = 320 * 1024;
const DEFAULT_CHUNK_SIZE: usize = 10 * CHUNK_GRANULARITY; // 3.2 MiB, exact multiple of 320 KiB.
const MAX_SESSION_RESUMES: usize = 2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct OneDriveTarget {
    pub drive_id: String,
    pub app_root_id: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug)]
struct OneDriveFile {
    id: String,
    size: Option<u64>,
    etag: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveItem {
    id: Option<String>,
    name: Option<String>,
    size: Option<u64>,
    e_tag: Option<String>,
    folder: Option<serde_json::Value>,
    file: Option<serde_json::Value>,
    parent_reference: Option<ParentReference>,
    created_by: Option<IdentitySet>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ParentReference {
    drive_id: Option<String>,
    id: Option<String>,
}

#[derive(Deserialize)]
struct IdentitySet {
    user: Option<IdentityUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityUser {
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct ChildrenResponse {
    #[serde(default)]
    value: Vec<DriveItem>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSessionResponse {
    upload_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UploadSessionStatus {
    #[serde(default)]
    next_expected_ranges: Vec<String>,
}

#[derive(Deserialize)]
struct GraphErrorEnvelope {
    error: Option<GraphErrorBody>,
}

#[derive(Deserialize)]
struct GraphErrorBody {
    code: Option<String>,
}

pub(super) struct OneDrive {
    http: CloudHttp,
    token: String,
    api_base: Url,
    allowed_cdn_hosts: Vec<String>,
    target: OneDriveTarget,
    manifests_folder: Option<String>,
    objects_folder: Option<String>,
    manifests: Mutex<HashMap<String, OneDriveFile>>,
    objects: Mutex<HashMap<String, OneDriveFile>>,
    retry_after_secs: AtomicU64,
    chunk_size: usize,
}

impl OneDrive {
    /// Production entry point using fixed Microsoft Graph v1.0 endpoints.
    pub fn connect(
        token: &str,
        proxy_url: Option<&str>,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
    ) -> Result<Self, AppError> {
        let http = CloudHttp::new(proxy_url)?;
        let api_base = Url::parse(PROD_API_BASE).map_err(|_| unavailable())?;
        let allowed_cdn_hosts = PROD_ALLOWED_CDN_HOSTS
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        Self::connect_internal(
            http,
            token,
            namespace,
            expected_target,
            read_only,
            require_established,
            api_base,
            allowed_cdn_hosts,
            DEFAULT_CHUNK_SIZE,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn connect_for_test(
        http: CloudHttp,
        token: &str,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
        api_base: Url,
        allowed_cdn_hosts: Vec<String>,
        chunk_size: usize,
    ) -> Result<Self, AppError> {
        Self::connect_internal(
            http,
            token,
            namespace,
            expected_target,
            read_only,
            require_established,
            api_base,
            allowed_cdn_hosts,
            chunk_size,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_internal(
        http: CloudHttp,
        token: &str,
        namespace: &str,
        expected_target: Option<(&str, &str)>,
        read_only: bool,
        require_established: bool,
        api_base: Url,
        allowed_cdn_hosts: Vec<String>,
        chunk_size: usize,
    ) -> Result<Self, AppError> {
        let token = validate_access_token(token)?;
        let retry_after_secs = AtomicU64::new(0);
        let target = fetch_app_root(&http, &api_base, &token, &retry_after_secs)?;
        if let Some((expected_drive, expected_root)) = expected_target {
            if expected_drive != target.drive_id || expected_root != target.app_root_id {
                return Err(archive_missing());
            }
        }
        let mut this = Self {
            http,
            token,
            api_base,
            allowed_cdn_hosts,
            target,
            manifests_folder: None,
            objects_folder: None,
            manifests: Mutex::new(HashMap::new()),
            objects: Mutex::new(HashMap::new()),
            retry_after_secs,
            chunk_size: aligned_chunk_size(chunk_size),
        };
        if read_only {
            if let Some(ns_id) = this.lookup_folder(&this.target.app_root_id, namespace)? {
                this.manifests_folder = this.lookup_folder(&ns_id, Area::Manifests.name())?;
                this.objects_folder = this.lookup_folder(&ns_id, Area::Objects.name())?;
            }
        } else if require_established {
            let ns_id = this
                .lookup_folder(&this.target.app_root_id, namespace)?
                .ok_or_else(archive_missing)?;
            let manifests_id = this
                .lookup_folder(&ns_id, Area::Manifests.name())?
                .ok_or_else(archive_missing)?;
            this.manifests_folder = Some(manifests_id);
            this.objects_folder = Some(
                this.lookup_folder(&ns_id, Area::Objects.name())?
                    .ok_or_else(archive_missing)?,
            );
        } else {
            let root = this.target.app_root_id.clone();
            let ns_id = this.ensure_folder(&root, namespace)?;
            this.manifests_folder = Some(this.ensure_folder(&ns_id, Area::Manifests.name())?);
            this.objects_folder = Some(this.ensure_folder(&ns_id, Area::Objects.name())?);
        }
        Ok(this)
    }

    pub fn target(&self) -> &OneDriveTarget {
        &self.target
    }

    pub fn retry_after(&self) -> Option<Duration> {
        let secs = self.retry_after_secs.load(Ordering::Acquire);
        (secs > 0).then(|| Duration::from_secs(secs))
    }

    fn area_folder(&self, area: Area) -> Option<&str> {
        match area {
            Area::Manifests => self.manifests_folder.as_deref(),
            Area::Objects => self.objects_folder.as_deref(),
        }
    }

    fn map_index(&self, area: Area) -> &Mutex<HashMap<String, OneDriveFile>> {
        match area {
            Area::Manifests => &self.manifests,
            Area::Objects => &self.objects,
        }
    }

    fn item_by_path_url(&self, parent_id: &str, name: &str) -> Result<Url, AppError> {
        let path = format!(
            "drives/{}/items/{}:/{}:",
            encode_path_segment(&self.target.drive_id),
            encode_path_segment(parent_id),
            encode_path_segment(name),
        );
        self.api_base.join(&path).map_err(|_| invalid())
    }

    fn item_by_id_url(&self, item_id: &str, suffix: &str) -> Result<Url, AppError> {
        let path = format!(
            "drives/{}/items/{}{suffix}",
            encode_path_segment(&self.target.drive_id),
            encode_path_segment(item_id),
        );
        self.api_base.join(&path).map_err(|_| invalid())
    }

    fn lookup_folder(&self, parent_id: &str, name: &str) -> Result<Option<String>, AppError> {
        let mut url = self.item_by_path_url(parent_id, name)?;
        url.query_pairs_mut()
            .append_pair("$select", "id,name,folder,file,parentReference");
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
            return Err(map_graph_error(status, &body));
        }
        let item: DriveItem = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
        verify_folder_item(&item, &self.target.drive_id, parent_id, name).map(Some)
    }

    fn ensure_folder(&self, parent_id: &str, name: &str) -> Result<String, AppError> {
        if let Some(id) = self.lookup_folder(parent_id, name)? {
            return Ok(id);
        }
        let url = self.item_by_id_url(parent_id, "/children")?;
        let payload = serde_json::json!({
            "name": name,
            "folder": {},
            "@microsoft.graph.conflictBehavior": "fail",
        });
        let body = serde_json::to_vec(&payload).map_err(|_| invalid())?;
        let response = self.http.send(
            self.http
                .client()
                .post(url)
                .bearer_auth(&self.token)
                .header("Content-Type", "application/json")
                .body(body),
        )?;
        if response.status().is_success() {
            let item: DriveItem = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
            return verify_folder_item(&item, &self.target.drive_id, parent_id, name);
        }
        if response.status() == StatusCode::CONFLICT {
            // Another device created the folder concurrently; re-read and verify type & parent.
            return self.lookup_folder(parent_id, name)?.ok_or_else(unavailable);
        }
        record_retry_after(&self.retry_after_secs, response.headers());
        let status = response.status();
        let body = read_error_body(response);
        Err(map_graph_error(status, &body))
    }

    fn file_metadata(&self, folder_id: &str, name: &str) -> Result<Option<DriveItem>, AppError> {
        let mut url = self.item_by_path_url(folder_id, name)?;
        url.query_pairs_mut()
            .append_pair("$select", "id,name,size,eTag,file,folder,parentReference");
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
            return Err(map_graph_error(status, &body));
        }
        read_json(response, MAX_JSON_RESPONSE_BYTES).map(Some)
    }

    fn lookup_file(&self, area: Area, name: &str) -> Result<Option<OneDriveFile>, AppError> {
        let Some(folder_id) = self.area_folder(area) else {
            return Ok(None);
        };
        let Some(item) = self.file_metadata(folder_id, name)? else {
            return Ok(None);
        };
        let file = verify_file_item(&item, Some(name))?;
        self.map_index(area)
            .lock()
            .map_err(|_| unavailable())?
            .insert(name.to_owned(), file.clone());
        Ok(Some(file))
    }

    fn get_object(&self, area: Area, name: &str, bound: usize) -> ObjectRead {
        let file = {
            let guard = self.map_index(area).lock().map_err(|_| unavailable())?;
            guard.get(name).cloned()
        };
        let file = match file {
            Some(file) => file,
            None => match self.lookup_file(area, name)? {
                Some(file) => file,
                None => return Ok(None),
            },
        };
        if file.size.is_some_and(|size| size > bound as u64) {
            return Err(limit());
        }
        let url = self.item_by_id_url(&file.id, "/content")?;
        self.http.get_media_with_redirects(
            url,
            &self.token,
            &self.allowed_cdn_hosts,
            bound,
            &self.retry_after_secs,
            map_graph_error,
        )
    }

    fn cancel_upload_session(&self, upload_url: &Url) {
        // Never send Graph Bearer token to preauthenticated upload session URLs.
        let _ = self.http.send(
            self.http
                .client()
                .delete(upload_url.clone())
                .timeout(CLEANUP_TIMEOUT),
        );
    }

    fn query_session_next_offset(
        &self,
        upload_url: &Url,
        total: usize,
    ) -> Result<SessionProbe, AppError> {
        let resp = self.http.send(self.http.client().get(upload_url.clone()))?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(SessionProbe::NotFound);
        }
        if !resp.status().is_success() {
            return Ok(SessionProbe::Unknown);
        }
        let status: UploadSessionStatus = read_json(resp, MAX_JSON_RESPONSE_BYTES)?;
        Ok(status
            .next_offset()
            .filter(|&offset| offset <= total)
            .map_or(SessionProbe::Unknown, SessionProbe::NextOffset))
    }

    fn create_one(&self, area: Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        if data.is_empty() {
            return Err(invalid());
        }
        let Some(folder_id) = self.area_folder(area) else {
            return Err(unavailable());
        };
        let session_endpoint = format!(
            "drives/{}/items/{}:/{}:/createUploadSession",
            encode_path_segment(&self.target.drive_id),
            encode_path_segment(folder_id),
            encode_path_segment(name),
        );
        let url = self
            .api_base
            .join(&session_endpoint)
            .map_err(|_| invalid())?;
        let payload = serde_json::json!({
            "item": {
                "@microsoft.graph.conflictBehavior": "fail",
                "name": name,
            }
        });
        let body = serde_json::to_vec(&payload).map_err(|_| invalid())?;
        let resp = self.http.send(
            self.http
                .client()
                .post(url)
                .bearer_auth(&self.token)
                .header("Content-Type", "application/json")
                .body(body),
        )?;
        if resp.status() == StatusCode::CONFLICT {
            return Ok(false);
        }
        if !resp.status().is_success() {
            record_retry_after(&self.retry_after_secs, resp.headers());
            let status = resp.status();
            let err_body = read_error_body(resp);
            return Err(map_graph_error(status, &err_body));
        }
        let session: UploadSessionResponse = read_json(resp, MAX_JSON_RESPONSE_BYTES)?;
        let raw_upload_url = session.upload_url.ok_or_else(invalid)?;
        let upload_url = Url::parse(&raw_upload_url).map_err(|_| invalid())?;
        if !is_allowed_https_host(&upload_url, &self.allowed_cdn_hosts) {
            return Err(invalid());
        }

        let total = data.len();
        let mut offset = 0usize;
        let mut resumes = 0usize;
        while offset < total {
            let end = (offset + self.chunk_size).min(total);
            let range = format!("bytes {offset}-{}/{total}", end - 1);
            // Preauthenticated upload URL MUST NOT carry Graph Bearer token.
            let resp = self.http.send(
                self.http
                    .client()
                    .put(upload_url.clone())
                    .header("Content-Range", range)
                    .body(data[offset..end].to_vec()),
            );
            match resp {
                Ok(r) if r.status() == StatusCode::ACCEPTED => {
                    let status: UploadSessionStatus = read_json(r, MAX_JSON_RESPONSE_BYTES)?;
                    let Some(next) = status
                        .next_offset()
                        .filter(|&next| next > offset && next <= end && next < total)
                    else {
                        self.cancel_upload_session(&upload_url);
                        return Err(invalid());
                    };
                    offset = next;
                }
                Ok(r) if matches!(r.status(), StatusCode::OK | StatusCode::CREATED) => {
                    if end < total {
                        self.cancel_upload_session(&upload_url);
                        return Err(invalid());
                    }
                    let item: DriveItem = read_json(r, MAX_JSON_RESPONSE_BYTES)?;
                    let file = verify_file_item(&item, Some(name))?;
                    if file.size.is_some_and(|s| s != total as u64) {
                        return Err(invalid());
                    }
                    self.map_index(area)
                        .lock()
                        .map_err(|_| unavailable())?
                        .insert(name.to_owned(), file);
                    return Ok(true);
                }
                Ok(r) if r.status() == StatusCode::CONFLICT => {
                    self.cancel_upload_session(&upload_url);
                    return Ok(false);
                }
                Ok(r) => {
                    record_retry_after(&self.retry_after_secs, r.headers());
                    let status = r.status();
                    let err_body = read_error_body(r);
                    self.cancel_upload_session(&upload_url);
                    return Err(map_graph_error(status, &err_body));
                }
                Err(error) if error.code == ErrorCode::SyncConnection => {
                    if resumes < MAX_SESSION_RESUMES {
                        resumes += 1;
                        match self.query_session_next_offset(&upload_url, total) {
                            Ok(SessionProbe::NextOffset(next))
                                if next >= offset && next < total =>
                            {
                                offset = next;
                                continue;
                            }
                            Ok(SessionProbe::NotFound) => {
                                // Session disappeared; check if the final item committed.
                                if let Ok(Some(file)) = self.lookup_file(area, name) {
                                    if file.size == Some(total as u64) {
                                        // Return Ok(false) so Archive verifies full decrypted bytes.
                                        return Ok(false);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    self.cancel_upload_session(&upload_url);
                    return Err(error);
                }
                Err(error) => {
                    self.cancel_upload_session(&upload_url);
                    return Err(error);
                }
            }
        }
        Err(invalid())
    }
}

enum SessionProbe {
    NextOffset(usize),
    NotFound,
    Unknown,
}

impl UploadSessionStatus {
    fn next_offset(&self) -> Option<usize> {
        let mut earliest: Option<usize> = None;
        for range in &self.next_expected_ranges {
            let next = range.split_once('-')?.0.parse::<usize>().ok()?;
            earliest = Some(earliest.map_or(next, |current| current.min(next)));
        }
        earliest
    }
}

impl ArchiveStore for OneDrive {
    fn list(&mut self, area: Area) -> Result<Vec<ArchiveFile>, AppError> {
        let Some(folder_id) = self.area_folder(area).map(str::to_owned) else {
            return Ok(Vec::new());
        };
        let max_pages = match area {
            Area::Manifests => MAX_MANIFEST_PAGES,
            Area::Objects => MAX_OBJECT_PAGES,
        };
        let max_items = match area {
            Area::Manifests => MAX_MANIFEST_ITEMS,
            Area::Objects => MAX_OBJECT_ITEMS,
        };
        let mut url = self.item_by_id_url(&folder_id, "/children")?;
        url.query_pairs_mut()
            .append_pair("$select", "id,name,size,eTag,file,folder")
            .append_pair("$top", "1000");

        let mut indexed: HashMap<String, OneDriveFile> = HashMap::new();
        let mut files = Vec::new();
        let mut seen_links: HashSet<String> = HashSet::new();
        let mut next_url = Some(url);

        for _ in 0..max_pages {
            let Some(current) = next_url.take() else {
                break;
            };
            let response = self
                .http
                .send(self.http.client().get(current).bearer_auth(&self.token))?;
            if !response.status().is_success() {
                record_retry_after(&self.retry_after_secs, response.headers());
                let status = response.status();
                let body = read_error_body(response);
                return Err(map_graph_error(status, &body));
            }
            let page: ChildrenResponse = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
            for item in page.value {
                if item.folder.is_some() || item.file.is_none() {
                    continue;
                }
                let Some(name) = item.name.as_deref() else {
                    continue;
                };
                if !area.matches(name) {
                    continue;
                }
                let file = verify_file_item(&item, None)?;
                if let Some(previous) = indexed.get(name) {
                    if previous.id != file.id {
                        return Err(conflict_error());
                    }
                    continue;
                }
                if indexed.len() >= max_items {
                    return Err(limit());
                }
                files.push(ArchiveFile {
                    name: name.to_owned(),
                    revision: FileRevision {
                        size: file.size,
                        validator: file.etag.clone(),
                    },
                });
                indexed.insert(name.to_owned(), file);
            }
            match page.next_link.filter(|link| !link.is_empty()) {
                Some(raw_next) => {
                    if !seen_links.insert(raw_next.clone()) {
                        return Err(invalid());
                    }
                    let parsed = Url::parse(&raw_next).map_err(|_| invalid())?;
                    // Never send Graph Bearer token to a different origin via @odata.nextLink.
                    if !same_https_origin(&parsed, &self.api_base) {
                        return Err(invalid());
                    }
                    next_url = Some(parsed);
                }
                None => {
                    *self.map_index(area).lock().map_err(|_| unavailable())? = indexed;
                    return Ok(files);
                }
            }
        }
        Err(limit())
    }

    fn object_revision(&mut self, name: &str) -> Result<Option<FileRevision>, AppError> {
        if let Some(file) = self
            .objects
            .lock()
            .map_err(|_| unavailable())?
            .get(name)
            .cloned()
        {
            return Ok(Some(FileRevision {
                size: file.size,
                validator: file.etag,
            }));
        }
        Ok(self
            .lookup_file(Area::Objects, name)?
            .map(|file| FileRevision {
                size: file.size,
                validator: file.etag,
            }))
    }

    fn read(&mut self, area: Area, name: &str, bound: usize) -> Result<Option<Vec<u8>>, AppError> {
        self.get_object(area, name, bound)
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
                            this.get_object(Area::Objects, name, bound)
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
        let file = self
            .manifests
            .lock()
            .ok()
            .and_then(|mut map| map.remove(name));
        if let Some(file) = file {
            if let Ok(url) = self.item_by_id_url(&file.id, "") {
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
        self.objects.lock().map_err(|_| unavailable())?.remove(name);
        let Some(folder_id) = self.objects_folder.as_deref() else {
            return Ok(());
        };
        let Some(item) = self.file_metadata(folder_id, name)? else {
            return Ok(());
        };
        let parent = item.parent_reference.as_ref().ok_or_else(invalid)?;
        if item.file.is_none()
            || parent.id.as_deref() != Some(folder_id)
            || parent
                .drive_id
                .as_deref()
                .is_some_and(|drive| drive != self.target.drive_id)
        {
            return Err(invalid());
        }
        let file = verify_file_item(&item, Some(name))?;
        let url = self.item_by_id_url(&file.id, "")?;
        let mut request = self.http.client().delete(url).bearer_auth(&self.token);
        if let Some(etag) = file.etag {
            request = request.header("If-Match", etag);
        }
        let response = self.http.send(request)?;
        match response.status() {
            StatusCode::NO_CONTENT | StatusCode::NOT_FOUND => Ok(()),
            StatusCode::PRECONDITION_FAILED => Err(AppError::new(ErrorCode::Conflict)),
            status => {
                record_retry_after(&self.retry_after_secs, response.headers());
                Err(map_graph_error(status, &read_error_body(response)))
            }
        }
    }
}

fn fetch_app_root(
    http: &CloudHttp,
    api_base: &Url,
    token: &str,
    retry_after: &AtomicU64,
) -> Result<OneDriveTarget, AppError> {
    let mut url = api_base
        .join("me/drive/special/approot")
        .map_err(|_| invalid())?;
    url.query_pairs_mut()
        .append_pair("$select", "id,name,parentReference,createdBy");
    let response = http.send(http.client().get(url).bearer_auth(token))?;
    if !response.status().is_success() {
        record_retry_after(retry_after, response.headers());
        let status = response.status();
        let body = read_error_body(response);
        return Err(map_graph_error(status, &body));
    }
    let item: DriveItem = read_json(response, MAX_JSON_RESPONSE_BYTES)?;
    let app_root_id = item.id.filter(|id| is_valid_id(id)).ok_or_else(invalid)?;
    let drive_id = item
        .parent_reference
        .and_then(|parent| parent.drive_id)
        .filter(|id| is_valid_id(id))
        .ok_or_else(invalid)?;
    let label = item
        .created_by
        .and_then(|cb| cb.user)
        .and_then(|u| u.display_name)
        .filter(|s| is_safe_label(s));
    Ok(OneDriveTarget {
        drive_id,
        app_root_id,
        label,
    })
}

fn verify_folder_item(
    item: &DriveItem,
    expected_drive: &str,
    expected_parent: &str,
    expected_name: &str,
) -> Result<String, AppError> {
    if item.folder.is_none() || item.file.is_some() {
        return Err(invalid());
    }
    if item.name.as_deref() != Some(expected_name) {
        return Err(invalid());
    }
    let parent = item.parent_reference.as_ref().ok_or_else(invalid)?;
    if parent.id.as_deref() != Some(expected_parent) {
        return Err(invalid());
    }
    if parent
        .drive_id
        .as_deref()
        .is_some_and(|drive| drive != expected_drive)
    {
        return Err(invalid());
    }
    item.id
        .as_deref()
        .filter(|id| is_valid_id(id))
        .map(str::to_owned)
        .ok_or_else(invalid)
}

fn verify_file_item(
    item: &DriveItem,
    expected_name: Option<&str>,
) -> Result<OneDriveFile, AppError> {
    if item.folder.is_some() {
        return Err(invalid());
    }
    if let Some(name) = expected_name {
        if item.name.as_deref() != Some(name) {
            return Err(invalid());
        }
    }
    let id = item
        .id
        .as_deref()
        .filter(|id| is_valid_id(id))
        .map(str::to_owned)
        .ok_or_else(invalid)?;
    Ok(OneDriveFile {
        id,
        size: item.size,
        etag: item.e_tag.clone().filter(|tag| !tag.is_empty()),
    })
}

fn aligned_chunk_size(size: usize) -> usize {
    let clamped = size.max(CHUNK_GRANULARITY);
    (clamped / CHUNK_GRANULARITY) * CHUNK_GRANULARITY
}

fn map_graph_error(status: StatusCode, body: &[u8]) -> AppError {
    if status == StatusCode::UNAUTHORIZED {
        return auth_error();
    }
    if status == StatusCode::TOO_MANY_REQUESTS {
        return rate_limited();
    }
    if status == StatusCode::INSUFFICIENT_STORAGE {
        return quota_exceeded();
    }
    if status == StatusCode::PAYLOAD_TOO_LARGE {
        return limit();
    }
    if status == StatusCode::CONFLICT {
        return AppError::new(ErrorCode::Conflict);
    }
    if status == StatusCode::FORBIDDEN {
        if let Ok(envelope) = serde_json::from_slice::<GraphErrorEnvelope>(body) {
            if let Some(code) = envelope.error.and_then(|e| e.code) {
                if code.eq_ignore_ascii_case("quotaLimitReached") {
                    return quota_exceeded();
                }
            }
        }
        return auth_error();
    }
    if status == StatusCode::SERVICE_UNAVAILABLE {
        if let Ok(envelope) = serde_json::from_slice::<GraphErrorEnvelope>(body) {
            if let Some(code) = envelope.error.and_then(|e| e.code) {
                if code.eq_ignore_ascii_case("activityLimitReached")
                    || code.eq_ignore_ascii_case("serviceNotAvailable")
                {
                    return rate_limited();
                }
            }
        }
    }
    if status == StatusCode::NOT_FOUND {
        return invalid();
    }
    unavailable()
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
