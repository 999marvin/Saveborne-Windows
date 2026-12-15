//! Immutable Drive blob transfers. No update/delete endpoints or save writes.
//! OAuth and scheduling are separate: tokens never enter receipts, UI or logs.
use crate::CloudSyncRoute;
use reqwest::blocking::Client;
use reqwest::header::{HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use zeroize::Zeroizing;
mod revisions;
mod vaults;
pub(crate) use vaults::VaultCreationRecord;
pub use vaults::{DriveVault, DriveVaultCreation, GoogleDriveVaults, DriveStorageQuota};
mod snapshot_publication;
pub(crate) use revisions::{PublicationRecord,RevisionReadCache};
pub use revisions::{DriveRevisionPublication, PublishedDriveRevision, VerifiedDriveHistory};
pub use snapshot_publication::DriveSnapshotPublication;
pub(crate) use snapshot_publication::SnapshotPublicationRecord;

const API: &str = "https://www.googleapis.com/drive/v3";
const UPLOAD: &str = "https://www.googleapis.com/upload/drive/v3/files";
const FIELDS: &str = "id,mimeType,parents,size,sha256Checksum,trashed,properties,version";
const CHUNK: usize = 256 * 1024;
const JSON_LIMIT: u64 = 64 * 1024;
const MAX_BYTES: u64 = crate::MAX_PACKAGE_SIZE + 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveError {
    InvalidInput,
    AuthenticationRequired,
    PermissionDenied,
    StorageFull,
    IdentityChanged,
    Unavailable,
    InvalidResponse,
    VerificationFailed,
    FileAccess,
    Cancelled,
    SessionExpired,
    HistoryChanged,
    IncompleteHistory,
    PublicationUncertain,
    CheckpointFailed,
    History(crate::CloudHistoryError),
}
/// Deliberately has no Debug/Serialize. The caller obtains this through OAuth.
pub struct DriveAccessToken(Zeroizing<String>);
impl DriveAccessToken {
    pub fn new(value: String) -> Result<Self, DriveError> {
        let value = Zeroizing::new(value);
        if value.is_empty()
            || value.len() > 8192
            || !value.bytes().all(|c| (b'!'..=b'~').contains(&c))
        {
            return Err(DriveError::InvalidInput);
        }
        Ok(Self(value))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferPhase {
    ReadingHistory,
    Uploading,
    Verifying,
    Downloading,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferProgress {
    pub phase: TransferPhase,
    pub bytes: u64,
    pub total: u64,
}

/// Non-secret reference for the protected profile. Not a restore authorization.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveSnapshotReceipt {
    route: String,
    account: String,
    folder: String,
    key_context: String,
    file_id: String,
    bytes: u64,
    sha256: String,
}
impl DriveSnapshotReceipt {
    pub(crate) fn for_reference(route: &CloudSyncRoute, reference: &crate::CloudSnapshotReference) -> Result<Self, DriveError> {
        let value=Self{route:route.id().into(),account:route.account_identity().into(),folder:route.vault_identity().into(),key_context:route.key_context().into(),file_id:reference.file_identity().into(),bytes:reference.bytes(),sha256:reference.sha256().into()};
        if !route.valid() || !value.matches(route){return Err(DriveError::IdentityChanged)}
        Ok(value)
    }
    pub(crate) fn storage_id(&self) -> String {
        format!("{}:{}", self.route, self.sha256)
    }
    pub fn file_id(&self) -> &str {
        &self.file_id
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    pub(crate) fn matches(&self, route: &CloudSyncRoute) -> bool {
        self.route == route.id()
            && self.account == route.account_identity()
            && self.folder == route.vault_identity()
            && self.key_context == route.key_context()
            && opaque(&self.file_id)
            && (1..=MAX_BYTES).contains(&self.bytes)
            && self.sha256.len() == 64
            && self.sha256.bytes().all(|c| c.is_ascii_hexdigit())
    }
}

/// Owns only a newly created spool directory and its two files. No save location
/// is opened. Kept until the caller finishes preview/staging; never auto-restored.
pub struct DownloadedDriveSnapshot {
    directory: PathBuf,
    file: Option<File>,
    checksum: Option<File>,
    owns_file: bool,
    owns_checksum: bool,
    receipt: DriveSnapshotReceipt,
}
impl DownloadedDriveSnapshot {
    /// Keep a private encrypted download only after binding the complete payload
    /// to its authenticated cloud revision. This grants no save-write authority.
    pub(crate) fn retain_for_review(mut self, revision: &crate::CloudRevision, key: &[u8], cancel:&AtomicBool) -> Result<String,DriveError> {
        check(cancel)?;
        if self.receipt.file_id()!=revision.snapshot().file_identity() || self.receipt.bytes()!=revision.snapshot().bytes() || self.receipt.sha256()!=revision.snapshot().sha256(){return Err(DriveError::VerificationFailed)}
        let session=crate::preview::SnapshotSession::for_cloud(&self.encrypted_path(),&self.checksum_path(),key).map_err(|_|DriveError::VerificationFailed)?;
        revision.verify_snapshot_session(&session).map_err(DriveError::History)?;
        check(cancel)?;
        let path=self.encrypted_path().to_str().ok_or(DriveError::InvalidInput)?.to_owned();
        self.owns_file=false;self.owns_checksum=false;
        Ok(path)
    }
    pub fn encrypted_path(&self) -> PathBuf {
        self.directory.join("snapshot.enc")
    }
    pub fn checksum_path(&self) -> PathBuf {
        self.directory.join("snapshot.enc.sha256")
    }
    pub fn receipt(&self) -> &DriveSnapshotReceipt {
        &self.receipt
    }
}
impl Drop for DownloadedDriveSnapshot {
    fn drop(&mut self) {
        self.file.take();
        self.checksum.take();
        // Never recursive deletion. Refuse to traverse an unexpected redirect.
        if crate::discovery_fs::checked_local_path(&self.directory).is_ok() {
            if self.owns_file {
                let _ = std::fs::remove_file(self.encrypted_path());
            }
            if self.owns_checksum {
                let _ = std::fs::remove_file(self.checksum_path());
            }
            let _ = std::fs::remove_dir(&self.directory);
        }
    }
}

struct Response {
    status: u16,
    headers: HeaderMap,
    body: Box<dyn Read>,
}
trait Http {
    fn send(
        &mut self,
        method: &str,
        url: &str,
        token: &DriveAccessToken,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Response, DriveError>;
}
struct Https(Client);
pub(crate) fn http_client_builder() -> reqwest::blocking::ClientBuilder {
    Client::builder()
        .tls_backend_native()
        .tls_version_min(reqwest::tls::Version::TLS_1_2)
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .user_agent("Saveborne/0.1")
}
impl Https {
    fn new() -> Result<Self, DriveError> {
        shared_http_client().map(Self)
    }
}
// Reqwest's cheap clones share only connection pools. Authentication stays on
// each request; no account/token/default authorization headers enter this cache.
pub(crate) fn shared_http_client()->Result<Client,DriveError>{
    static CLIENT:std::sync::OnceLock<Client>=std::sync::OnceLock::new();
    if let Some(client)=CLIENT.get(){return Ok(client.clone());}
    let client=http_client_builder().build().map_err(|_|DriveError::Unavailable)?;
    let _=CLIENT.set(client.clone());Ok(CLIENT.get().cloned().unwrap_or(client))
}
impl Http for Https {
    fn send(
        &mut self,
        method: &str,
        url: &str,
        token: &DriveAccessToken,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Response, DriveError> {
        let url = approved_url(url)?;
        let method = match method {
            "GET" => reqwest::Method::GET,
            "POST" => reqwest::Method::POST,
            "PUT" => reqwest::Method::PUT,
            _ => return Err(DriveError::InvalidInput),
        };
        let mut authorization = HeaderValue::from_str(&format!("Bearer {}", token.0.as_str()))
            .map_err(|_| DriveError::InvalidInput)?;
        authorization.set_sensitive(true);
        let mut request = self
            .0
            .request(method, url)
            .header("Authorization", authorization)
            .header("Accept-Encoding", "identity")
            .body(body);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        // Never expose reqwest errors: they can contain sensitive session URLs.
        let response = request.send().map_err(|_| DriveError::Unavailable)?;
        Ok(Response {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: Box::new(response),
        })
    }
}
fn approved_url(text: &str) -> Result<reqwest::Url, DriveError> {
    if text.len() > 8192 || text.chars().any(char::is_control) {
        return Err(DriveError::InvalidResponse);
    }
    let url = reqwest::Url::parse(text).map_err(|_| DriveError::InvalidResponse)?;
    if url.scheme() != "https"
        || url.host_str() != Some("www.googleapis.com")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !(url.path().starts_with("/drive/v3/") || url.path() == "/upload/drive/v3/files")
    {
        return Err(DriveError::InvalidResponse);
    }
    Ok(url)
}
fn session_url(text: &str) -> Result<String, DriveError> {
    let url = approved_url(text)?;
    if url.path() != "/upload/drive/v3/files"
        || !url
            .query_pairs()
            .any(|(k, v)| k == "upload_id" && !v.is_empty())
    {
        return Err(DriveError::InvalidResponse);
    }
    Ok(url.to_string())
}
fn opaque(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
/// Verify an OAuth grant without requiring a selected folder yet. The permission
/// ID, not an email/display name, binds subsequently stored credentials/routes.
pub(crate) fn token_account_identity(
    token: &DriveAccessToken,
    cancel: &AtomicBool,
) -> Result<String, DriveError> {
    check(cancel)?;
    let response = Https::new()?.send(
        "GET",
        &format!("{API}/about?fields=user(permissionId)"),
        token,
        &[],
        vec![],
    )?;
    check(cancel)?;
    account_identity_response(response)
}
fn account_identity_response(response: Response) -> Result<String, DriveError> {
    #[derive(Deserialize)]
    struct About {
        user: User,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct User {
        permission_id: String,
    }
    let about: About = json(response)?;
    if !opaque(&about.user.permission_id) {
        return Err(DriveError::InvalidResponse);
    }
    Ok(about.user.permission_id)
}
fn check(cancel: &AtomicBool) -> Result<(), DriveError> {
    if cancel.load(Ordering::Relaxed) {
        Err(DriveError::Cancelled)
    } else {
        Ok(())
    }
}
fn status(response: Response) -> DriveError {
    match response.status {
        401 => DriveError::AuthenticationRequired,
        403 => {
            // Drive also uses 403 for throttling and storage limits. Never log
            // server text or classify errors by a localized message.
            const LIMIT: u64 = 16 * 1024;
            let mut bytes = Vec::new();
            if response.body.take(LIMIT + 1).read_to_end(&mut bytes).is_err()
                || bytes.len() as u64 > LIMIT
            {
                return DriveError::PermissionDenied;
            }
            let Ok(body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return DriveError::PermissionDenied;
            };
            let Some(reasons) = body["error"]["errors"].as_array() else {
                return DriveError::PermissionDenied;
            };
            if !reasons.is_empty() && reasons.iter().all(|v| matches!(
                v["reason"].as_str(), Some("rateLimitExceeded" | "userRateLimitExceeded")
            )) {
                DriveError::Unavailable
            } else if !reasons.is_empty() && reasons.iter().all(|v| v["reason"] == "storageQuotaExceeded") {
                DriveError::StorageFull
            } else {
                DriveError::PermissionDenied
            }
        }
        404 => DriveError::SessionExpired,
        429 | 500..=599 => DriveError::Unavailable,
        _ => DriveError::InvalidResponse,
    }
}
fn json<T: serde::de::DeserializeOwned>(mut response: Response) -> Result<T, DriveError> {
    if !(200..=201).contains(&response.status) {
        return Err(status(response));
    }
    let mut buffer = Vec::new();
    response
        .body
        .by_ref()
        .take(JSON_LIMIT + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| DriveError::Unavailable)?;
    if buffer.len() as u64 > JSON_LIMIT {
        return Err(DriveError::InvalidResponse);
    }
    serde_json::from_slice(&buffer).map_err(|_| DriveError::InvalidResponse)
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DriveFile {
    id: String,
    mime_type: String,
    trashed: bool,
    #[serde(default)]
    parents: Vec<String>,
    size: Option<String>,
    sha256_checksum: Option<String>,
    version: Option<String>,
    capabilities: Option<Capabilities>,
    #[serde(default)]
    properties: std::collections::BTreeMap<String, String>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Capabilities {
    can_add_children: bool,
}

/// Synchronous worker API. Construction creates no polling/background job.
/// Each token is bound to the exact route's Drive account and folder.
pub struct GoogleDrive(Drive<Https>);
impl GoogleDrive {
    pub(crate) fn audit_history(&mut self,key:&[u8],cancel:&AtomicBool)->Result<serde_json::Value,DriveError>{self.0.audit_history(key,cancel)}
    pub(crate) fn revalidate_route(&mut self,cancel:&AtomicBool)->Result<(),DriveError>{self.0.verify_route(cancel)}
    /// Fresh metadata only. Saveborne writes flat vault objects; folders are not
    /// upload data and are excluded. Never deletes or changes remote objects.
    pub(crate) fn vault_usage(&mut self,existing:Option<&str>,cancel:&AtomicBool)->Result<(u64,u64),DriveError>{self.0.vault_usage(existing,cancel)}
    pub fn connect(
        route: &CloudSyncRoute,
        token: DriveAccessToken,
        cancel: &AtomicBool,
    ) -> Result<Self, DriveError> {
        Drive::connect(Https::new()?, route, token, cancel).map(Self)
    }
    pub fn upload_snapshot(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        recovery_key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveSnapshotReceipt, DriveError> {
        self.0
            .upload(encrypted, checksum, recovery_key, cancel, progress)
    }
    pub fn download_snapshot(
        &mut self,
        receipt: &DriveSnapshotReceipt,
        spool: &Path,
        recovery_key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DownloadedDriveSnapshot, DriveError> {
        self.0
            .download(receipt, spool, recovery_key, cancel, progress)
    }
}
impl<H:Http> Drive<H> {
    fn vault_usage(&mut self,existing:Option<&str>,cancel:&AtomicBool)->Result<(u64,u64),DriveError>{
        use std::collections::{BTreeMap,BTreeSet};
        #[derive(Deserialize)]#[serde(rename_all="camelCase")]
        struct Page{files:Vec<DriveFile>,next_page_token:Option<String>,#[serde(default)]incomplete_search:bool}
        self.verify_route(cancel)?;let mut files=BTreeMap::new();let mut token:Option<String>=None;let mut seen=BTreeSet::new();
        for _ in 0..128 {
            let mut url=reqwest::Url::parse(&format!("{API}/files")).map_err(|_|DriveError::InvalidInput)?;
            url.query_pairs_mut().append_pair("q",&format!("'{}' in parents and trashed = false",self.route.vault_identity())).append_pair("spaces","drive").append_pair("corpora","user").append_pair("pageSize","100").append_pair("fields",&format!("files({FIELDS}),nextPageToken,incompleteSearch"));
            if let Some(value)=&token{url.query_pairs_mut().append_pair("pageToken",value);}
            let page:Page=json(self.request("GET",url.as_str(),&[],vec![],cancel)?)?;
            if page.incomplete_search || page.files.len()>100{return Err(DriveError::IncompleteHistory)}
            for file in page.files {
                if file.trashed || file.parents!=[self.route.vault_identity()] || !opaque(&file.id){return Err(DriveError::InvalidResponse)}
                if file.mime_type=="application/vnd.google-apps.folder"{continue;}
                let bytes=file.size.as_deref().and_then(|v|v.parse::<u64>().ok()).filter(|v|*v<=i64::MAX as u64).ok_or(DriveError::InvalidResponse)?;
                if files.insert(file.id,bytes).is_some_and(|old|old!=bytes){return Err(DriveError::HistoryChanged)}
            }
            match page.next_page_token {
                Some(next)=>{if next.is_empty() || next.len()>2048 || next.chars().any(char::is_control) || !seen.insert(next.clone()){return Err(DriveError::IncompleteHistory)}token=Some(next);}
                None=>{self.verify_route(cancel)?;let total=files.values().try_fold(0u64,|sum,n|sum.checked_add(*n)).ok_or(DriveError::InvalidResponse)?;return Ok((total,existing.and_then(|id|files.get(id)).copied().unwrap_or(0)));}
            }
        }
        Err(DriveError::IncompleteHistory)
    }
}
struct Drive<H> {
    http: H,
    route: CloudSyncRoute,
    token: DriveAccessToken,
}
impl<H: Http> Drive<H> {
    fn connect(
        http: H,
        route: &CloudSyncRoute,
        token: DriveAccessToken,
        cancel: &AtomicBool,
    ) -> Result<Self, DriveError> {
        if !route.valid()
            || route.provider() != "google-drive"
            || !opaque(route.account_identity())
            || !opaque(route.vault_identity())
        {
            return Err(DriveError::InvalidInput);
        }
        let mut drive = Self {
            http,
            route: route.clone(),
            token,
        };
        drive.verify_route(cancel)?;
        Ok(drive)
    }
    fn request(
        &mut self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
        cancel: &AtomicBool,
    ) -> Result<Response, DriveError> {
        check(cancel)?;
        let result = self.http.send(method, url, &self.token, headers, body);
        check(cancel)?;
        result
    }
    fn verify_route(&mut self, cancel: &AtomicBool) -> Result<(), DriveError> {
        let account = account_identity_response(self.request(
            "GET",
            &format!("{API}/about?fields=user(permissionId)"),
            &[],
            vec![],
            cancel,
        )?)?;
        if account != self.route.account_identity() {
            return Err(DriveError::IdentityChanged);
        }
        let url = format!(
            "{API}/files/{}?fields=id,mimeType,trashed,capabilities(canAddChildren)",
            self.route.vault_identity()
        );
        let folder: DriveFile = json(self.request("GET", &url, &[], vec![], cancel)?)?;
        if folder.id != self.route.vault_identity()
            || folder.mime_type != "application/vnd.google-apps.folder"
            || folder.trashed
            || !folder.capabilities.is_some_and(|c| c.can_add_children)
        {
            return Err(DriveError::IdentityChanged);
        }
        Ok(())
    }
    fn verify_key(&self, key: &[u8]) -> Result<Zeroizing<[u8; 32]>, DriveError> {
        let key = crate::normalize_key(key).map_err(|_| DriveError::VerificationFailed)?;
        let mut digest = Sha256::new();
        digest.update(b"saveborne-key-context-v1\0");
        digest.update(key.as_ref());
        if format!("{:x}", digest.finalize()) != self.route.key_context() {
            return Err(DriveError::IdentityChanged);
        }
        Ok(key)
    }
    fn metadata(&mut self, id: &str, cancel: &AtomicBool) -> Result<DriveFile, DriveError> {
        if !opaque(id) {
            return Err(DriveError::InvalidInput);
        }
        json(self.request(
            "GET",
            &format!("{API}/files/{id}?fields={FIELDS}"),
            &[],
            vec![],
            cancel,
        )?)
    }
    fn verify_metadata(
        &self,
        file: &DriveFile,
        id: &str,
        bytes: u64,
        hash: &str,
    ) -> Result<(), DriveError> {
        if !opaque(id)
            || file.id != id
            || file.trashed
            || file.mime_type != "application/octet-stream"
            || file.parents != [self.route.vault_identity()]
            || file.size.as_deref().and_then(|v| v.parse::<u64>().ok()) != Some(bytes)
            || file
                .sha256_checksum
                .as_deref()
                .is_some_and(|v| !v.eq_ignore_ascii_case(hash))
        {
            return Err(DriveError::VerificationFailed);
        }
        Ok(())
    }
    fn upload(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        recovery_key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveSnapshotReceipt, DriveError> {
        check(cancel)?;
        let key = self.verify_key(recovery_key)?;
        let mut file =
            crate::snapshot_source::open_source(encrypted).map_err(|_| DriveError::FileAccess)?;
        let bytes = file.metadata().map_err(|_| DriveError::FileAccess)?.len();
        if !(1..=MAX_BYTES).contains(&bytes) {
            return Err(DriveError::InvalidInput);
        }
        let expected =
            crate::read_checksum(checksum).map_err(|_| DriveError::VerificationFailed)?;
        crate::inspect_reader(&mut file, bytes, expected, Some(&key))
            .map_err(|_| DriveError::VerificationFailed)?;
        let hash: String = expected.iter().map(|b| format!("{b:02x}")).collect();
        self.verify_route(cancel)?;
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| DriveError::Unavailable)?;
        let name: String = random.iter().map(|v| format!("{v:02x}")).collect();
        let body = serde_json::to_vec(&serde_json::json!({"name":format!("{name}.enc"), "parents":[self.route.vault_identity()], "mimeType":"application/octet-stream"}))
            .map_err(|_| DriveError::InvalidInput)?;
        let initial = self.request(
            "POST",
            &format!("{UPLOAD}?uploadType=resumable&fields={FIELDS}"),
            &[
                ("Content-Type", "application/json; charset=UTF-8".into()),
                ("X-Upload-Content-Type", "application/octet-stream".into()),
                ("X-Upload-Content-Length", bytes.to_string()),
            ],
            body,
            cancel,
        )?;
        if initial.status != 200 {
            return Err(status(initial));
        }
        let session = session_url(
            single_header(&initial.headers, "location")?.ok_or(DriveError::InvalidResponse)?,
        )?;
        let completed =
            self.transfer_upload(&mut file, bytes, &session, false, cancel, progress)?;
        self.verify_metadata(&completed, &completed.id, bytes, &hash)?;
        let receipt = DriveSnapshotReceipt {
            route: self.route.id().into(),
            account: self.route.account_identity().into(),
            folder: self.route.vault_identity().into(),
            key_context: self.route.key_context().into(),
            file_id: completed.id.clone(),
            bytes,
            sha256: hash,
        };
        // Provider checksums are optional. Always hash a fresh streamed read-back.
        self.read_blob(&receipt, None, TransferPhase::Verifying, cancel, progress)?;
        let current = self.metadata(&receipt.file_id, cancel)?;
        self.verify_metadata(&current, &receipt.file_id, bytes, &receipt.sha256)?;
        check(cancel)?;
        Ok(receipt)
    }
    fn transfer_upload(
        &mut self,
        file: &mut File,
        bytes: u64,
        session: &str,
        mut resume_probe: bool,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveFile, DriveError> {
        let mut offset = 0;
        let mut requests = 0u64;
        let mut stalls = 0;
        let mut probing = resume_probe;
        loop {
            check(cancel)?;
            requests += 1;
            // Bound retry storms even when the server acknowledges one byte at a time.
            if requests > bytes.div_ceil(CHUNK as u64) * 4 + 16 || stalls >= 4 {
                return Err(DriveError::Unavailable);
            }
            let mut chunk = vec![];
            let range = if probing {
                format!("bytes */{bytes}")
            } else {
                let count = (bytes - offset).min(CHUNK as u64) as usize;
                if count == 0 {
                    return Err(DriveError::InvalidResponse);
                }
                file.seek(SeekFrom::Start(offset))
                    .map_err(|_| DriveError::FileAccess)?;
                chunk.resize(count, 0);
                file.read_exact(&mut chunk)
                    .map_err(|_| DriveError::FileAccess)?;
                format!("bytes {offset}-{}/{bytes}", offset + count as u64 - 1)
            };
            let sent_end = offset + chunk.len() as u64;
            let result = self.request(
                "PUT",
                &session,
                &[
                    ("Content-Range", range),
                    ("Content-Type", "application/octet-stream".into()),
                ],
                chunk,
                cancel,
            );
            let response = match result {
                Err(DriveError::Unavailable) => {
                    probing = true;
                    stalls += 1;
                    continue;
                }
                other => other?,
            };
            match response.status {
                200 | 201 => {
                    if !probing && sent_end != bytes {
                        return Err(DriveError::InvalidResponse);
                    }
                    return json::<DriveFile>(response);
                }
                308 => {
                    let next = acknowledged(&response.headers, bytes)?;
                    if next < offset
                        || next
                            > if resume_probe {
                                bytes
                            } else if probing {
                                (offset + CHUNK as u64).min(bytes)
                            } else {
                                sent_end
                            }
                        || next == bytes
                    {
                        return Err(DriveError::InvalidResponse);
                    }
                    if next == offset {
                        stalls += 1;
                    } else {
                        stalls = 0;
                    }
                    offset = next;
                    probing = false;
                    resume_probe = false;
                    progress(TransferProgress {
                        phase: TransferPhase::Uploading,
                        bytes: offset,
                        total: bytes,
                    });
                }
                429 | 500..=599 => {
                    probing = true;
                    stalls += 1;
                }
                404 | 410 => return Err(DriveError::SessionExpired),
                _ => return Err(status(response)),
            }
        }
    }
    fn read_blob(
        &mut self,
        receipt: &DriveSnapshotReceipt,
        mut output: Option<&mut dyn Write>,
        phase: TransferPhase,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<(), DriveError> {
        let mut response = self.request(
            "GET",
            &format!("{API}/files/{}?alt=media", receipt.file_id),
            &[],
            vec![],
            cancel,
        )?;
        if response.status != 200 {
            return Err(status(response));
        }
        if single_header(&response.headers, "content-encoding")?.is_some_and(|v| v != "identity") {
            return Err(DriveError::InvalidResponse);
        }
        if let Some(length) = single_header(&response.headers, "content-length")? {
            if length.parse::<u64>().ok() != Some(receipt.bytes) {
                return Err(DriveError::VerificationFailed);
            }
        }
        let mut digest = Sha256::new();
        let mut received = 0u64;
        let mut buffer = vec![0; CHUNK];
        loop {
            check(cancel)?;
            // Read at most one byte past the declared blob length.
            let available = (receipt.bytes - received + 1).min(buffer.len() as u64) as usize;
            let count = response
                .body
                .read(&mut buffer[..available])
                .map_err(|_| DriveError::Unavailable)?;
            if count == 0 {
                break;
            }
            received += count as u64;
            if received > receipt.bytes {
                return Err(DriveError::VerificationFailed);
            }
            digest.update(&buffer[..count]);
            if let Some(file) = output.as_mut() {
                file.write_all(&buffer[..count])
                    .map_err(|_| DriveError::FileAccess)?;
            }
            progress(TransferProgress {
                phase,
                bytes: received,
                total: receipt.bytes,
            });
        }
        if received != receipt.bytes
            || format!("{:x}", digest.finalize()) != receipt.sha256.to_ascii_lowercase()
        {
            return Err(DriveError::VerificationFailed);
        }
        check(cancel)
    }
    fn download(
        &mut self,
        receipt: &DriveSnapshotReceipt,
        spool: &Path,
        recovery_key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DownloadedDriveSnapshot, DriveError> {
        check(cancel)?;
        if !receipt.matches(&self.route) {
            return Err(DriveError::IdentityChanged);
        }
        let key = self.verify_key(recovery_key)?;
        self.verify_route(cancel)?;
        let metadata = self.metadata(&receipt.file_id, cancel)?;
        self.verify_metadata(&metadata, &receipt.file_id, receipt.bytes, &receipt.sha256)?;
        crate::discovery_fs::checked_local_path(spool).map_err(|_| DriveError::FileAccess)?;
        if !spool.is_dir() {
            return Err(DriveError::FileAccess);
        }
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| DriveError::Unavailable)?;
        let name: String = random.iter().map(|v| format!("{v:02x}")).collect();
        let directory = spool.join(format!("drive-{name}"));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        builder
            .create(&directory)
            .map_err(|_| DriveError::FileAccess)?;
        let mut result = DownloadedDriveSnapshot {
            directory,
            file: None,
            checksum: None,
            owns_file: false,
            owns_checksum: false,
            receipt: receipt.clone(),
        };
        result.file = Some(exclusive_file(&result.encrypted_path())?);
        result.owns_file = true;
        self.read_blob(
            receipt,
            result.file.as_mut().map(|file| file as &mut dyn Write),
            TransferPhase::Downloading,
            cancel,
            progress,
        )?;
        let file = result.file.as_mut().unwrap();
        file.sync_all().map_err(|_| DriveError::FileAccess)?;
        file.rewind().map_err(|_| DriveError::FileAccess)?;
        let expected: [u8; 32] = hex_digest(&receipt.sha256)?;
        crate::inspect_reader(file, receipt.bytes, expected, Some(&key))
            .map_err(|_| DriveError::VerificationFailed)?;
        let current = self.metadata(&receipt.file_id, cancel)?;
        self.verify_metadata(&current, &receipt.file_id, receipt.bytes, &receipt.sha256)?;
        result.checksum = Some(exclusive_file(&result.checksum_path())?);
        result.owns_checksum = true;
        let checksum = result.checksum.as_mut().unwrap();
        checksum
            .write_all(receipt.sha256.as_bytes())
            .map_err(|_| DriveError::FileAccess)?;
        checksum.sync_all().map_err(|_| DriveError::FileAccess)?;
        // Windows readers must not coexist with an outstanding write handle.
        // Retain read-only pins so recovery review can open these same files.
        result.file.take();
        result.checksum.take();
        result.file = Some(
            crate::snapshot_source::open_source(&result.encrypted_path())
                .map_err(|_| DriveError::FileAccess)?,
        );
        result.checksum = Some(
            crate::snapshot_source::open_source(&result.checksum_path())
                .map_err(|_| DriveError::FileAccess)?,
        );
        let file = result.file.as_mut().unwrap();
        crate::inspect_reader(file, receipt.bytes, expected, Some(&key))
            .map_err(|_| DriveError::VerificationFailed)?;
        check(cancel)?;
        Ok(result)
    }
}
fn hex_digest(text: &str) -> Result<[u8; 32], DriveError> {
    if text.len() != 64 {
        return Err(DriveError::InvalidInput);
    }
    let mut out = [0; 32];
    for (i, chunk) in text.as_bytes().chunks_exact(2).enumerate() {
        let digit = |b: u8| (b as char).to_digit(16).ok_or(DriveError::InvalidInput);
        out[i] = (digit(chunk[0])? * 16 + digit(chunk[1])?) as u8;
    }
    Ok(out)
}
fn exclusive_file(path: &Path) -> Result<File, DriveError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map_err(|_| DriveError::FileAccess)
}
fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, DriveError> {
    let mut values = headers.get_all(name).iter();
    let value = values
        .next()
        .map(|v| v.to_str().map_err(|_| DriveError::InvalidResponse))
        .transpose()?;
    if values.next().is_some() {
        return Err(DriveError::InvalidResponse);
    }
    Ok(value)
}
fn acknowledged(headers: &HeaderMap, total: u64) -> Result<u64, DriveError> {
    let Some(value) = single_header(headers, "range")? else {
        return Ok(0);
    };
    let last = value
        .strip_prefix("bytes=0-")
        .ok_or(DriveError::InvalidResponse)?;
    if last.is_empty() || !last.bytes().all(|c| c.is_ascii_digit()) {
        return Err(DriveError::InvalidResponse);
    }
    last.parse::<u64>()
        .ok()
        .and_then(|v| v.checked_add(1))
        .filter(|&v| v <= total)
        .ok_or(DriveError::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::Cursor;

    const KEY: &[u8] = &[b'a'; 64];
    struct Fixture {
        root: PathBuf,
        encrypted: PathBuf,
        checksum: PathBuf,
        source: PathBuf,
        data: Vec<u8>,
    }
    impl Fixture {
        fn new() -> Self {
            let mut random = [0; 16];
            getrandom::getrandom(&mut random).unwrap();
            let name: String = random.iter().map(|v| format!("{v:02x}")).collect();
            let root = std::env::temp_dir().join(format!("saveborne-drive-test-{name}"));
            std::fs::create_dir(&root).unwrap();
            std::fs::create_dir(root.join("saves")).unwrap();
            let source = root.join("saves/game.sav");
            let mut state = 0x12345678u32;
            let data: Vec<_> = (0..700_000)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    state as u8
                })
                .collect();
            std::fs::write(&source, &data).unwrap();
            let snapshot = crate::create_local_snapshot(
                &root.join("store"),
                &[crate::BackupSource {
                    id: "custom:drive-fixture".into(),
                    name: "Fixture".into(),
                    emulator: "custom".into(),
                    kind: "FILE".into(),
                    path: source.clone(),
                    enabled: true,
                    rating_companion: None,
                    paired_store: None,
                }],
                crate::SnapshotMetadata {
                    created_at: "2026-12-03T00:00:00Z".into(),
                    device: "fixture".into(),
                    app_version: "test".into(),
                },
                KEY,
                &AtomicBool::new(false),
            )
            .unwrap();
            let directory = root.join("store/snapshots").join(snapshot.id);
            Self {
                root,
                encrypted: directory.join("snapshot.enc"),
                checksum: directory.join("snapshot.enc.sha256"),
                source,
                data,
            }
        }
        fn route(&self) -> CloudSyncRoute {
            let key = crate::normalize_key(KEY).unwrap();
            let mut digest = Sha256::new();
            digest.update(b"saveborne-key-context-v1\0");
            digest.update(key.as_ref());
            CloudSyncRoute::create(
                "google-drive".into(),
                "account_1".into(),
                "folder_1".into(),
                format!("{:x}", digest.finalize()),
            )
            .unwrap()
        }
        fn drive(&self, http: Fake) -> Drive<Fake> {
            Drive::connect(
                http,
                &self.route(),
                DriveAccessToken::new("synthetic-test-token".into()).unwrap(),
                &AtomicBool::new(false),
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            assert_eq!(std::fs::read(&self.source).unwrap(), self.data);
            std::fs::remove_dir_all(&self.root).unwrap();
        }
    }
    #[derive(Default)]
    struct Fake {
        blob: Vec<u8>,
        total: u64,
        creates: usize,
        calls: usize,
        lost_first_ack: bool,
        lost_final_ack: bool,
        probes: usize,
        corrupt_media: bool,
        media_extra: bool,
        media_short: bool,
        changed_metadata: bool,
        wrong_account: bool,
        wrong_location: bool,
        invalid_range: bool,
        chunks: Vec<usize>,
        // Simulates unrelated existing cloud files, which the driver must never mutate.
        existing: BTreeMap<String, Vec<u8>>,
    }
    fn response(code: u16, body: Vec<u8>) -> Response {
        Response {
            status: code,
            headers: HeaderMap::new(),
            body: Box::new(Cursor::new(body)),
        }
    }
    #[test]
    fn drive_limits_are_not_login_failures() {
        for (reason, error, code) in [
            ("storageQuotaExceeded", DriveError::StorageFull, 140),
            ("userRateLimitExceeded", DriveError::Unavailable, 44),
            ("rateLimitExceeded", DriveError::Unavailable, 44),
            ("insufficientFilePermissions", DriveError::PermissionDenied, 43),
        ] {
            let body = serde_json::json!({"error":{"errors":[{"reason":reason}]}}).to_string();
            let actual = account_identity_response(response(403, body.into_bytes())).unwrap_err();
            assert_eq!(actual, error);
            assert_eq!(crate::profile_cloud::status(actual.into()), code);
        }
        for body in [
            r#"{"error":{"message":"rateLimitExceeded","errors":[]}}"#,
            r#"{"error":{"errors":[{"reason":"rateLimitExceeded"},{"reason":"forbidden"}]}}"#,
            "invalid",
        ] {
            assert_eq!(status(response(403, body.as_bytes().to_vec())), DriveError::PermissionDenied);
        }
        let oversized = format!(r#"{{"error":{{"errors":[{{"reason":"rateLimitExceeded"}}]}}}}{}"#, " ".repeat(16384));
        assert_eq!(status(response(403, oversized.into_bytes())), DriveError::PermissionDenied);
        assert_eq!(status(response(401, Vec::new())), DriveError::AuthenticationRequired);
    }
    fn json_response(value: serde_json::Value) -> Response {
        response(200, serde_json::to_vec(&value).unwrap())
    }
    impl Fake {
        fn metadata(&self) -> Response {
            // Deliberately omit optional sha256Checksum; read-back is mandatory.
            json_response(
                serde_json::json!({"id":"new_blob_1", "mimeType":"application/octet-stream", "parents":[if self.changed_metadata { "other_folder" } else { "folder_1" }], "size":self.total.to_string(), "trashed":false}),
            )
        }
        fn resume(&self) -> Response {
            let mut out = response(308, vec![]);
            if !self.blob.is_empty() {
                let last = if self.invalid_range {
                    self.total + 1
                } else {
                    self.blob.len() as u64 - 1
                };
                out.headers.insert(
                    "Range",
                    HeaderValue::from_str(&format!("bytes=0-{last}")).unwrap(),
                );
            }
            out
        }
    }
    impl Http for Fake {
        fn send(
            &mut self,
            method: &str,
            text: &str,
            token: &DriveAccessToken,
            headers: &[(&str, String)],
            body: Vec<u8>,
        ) -> Result<Response, DriveError> {
            self.calls += 1;
            assert_eq!(token.0.as_str(), "synthetic-test-token");
            let url = approved_url(text).unwrap();
            match (method, url.path()) {
                ("GET", "/drive/v3/about") => Ok(json_response(
                    serde_json::json!({"user":{"permissionId":if self.wrong_account { "account_2" } else { "account_1" }}}),
                )),
                ("GET", "/drive/v3/files/folder_1") => Ok(json_response(
                    serde_json::json!({"id":"folder_1", "mimeType":"application/vnd.google-apps.folder", "trashed":false, "capabilities":{"canAddChildren":true}}),
                )),
                ("POST", "/upload/drive/v3/files") => {
                    assert_eq!(
                        url.query_pairs()
                            .find(|(k, _)| k == "uploadType")
                            .unwrap()
                            .1,
                        "resumable"
                    );
                    self.creates += 1;
                    assert_eq!(
                        self.creates, 1,
                        "must not blindly repeat files.create after ambiguity"
                    );
                    self.total = headers
                        .iter()
                        .find(|(k, _)| *k == "X-Upload-Content-Length")
                        .unwrap()
                        .1
                        .parse()
                        .unwrap();
                    let metadata: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(metadata["parents"], serde_json::json!(["folder_1"]));
                    assert_eq!(metadata["mimeType"], "application/octet-stream");
                    let name = metadata["name"].as_str().unwrap();
                    assert_eq!(name.len(), 36);
                    assert!(name.ends_with(".enc"));
                    let mut out = response(200, vec![]);
                    out.headers.insert("Location", HeaderValue::from_static(if self.wrong_location { "https://attacker.invalid/upload?upload_id=secret" } else { "https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=synthetic" }));
                    Ok(out)
                }
                ("PUT", "/upload/drive/v3/files") => {
                    let range = &headers
                        .iter()
                        .find(|(k, _)| *k == "Content-Range")
                        .unwrap()
                        .1;
                    if range == &format!("bytes */{}", self.total) {
                        assert!(body.is_empty());
                        self.probes += 1;
                        return Ok(if self.blob.len() as u64 == self.total {
                            self.metadata()
                        } else {
                            self.resume()
                        });
                    }
                    let (span, total) = range
                        .strip_prefix("bytes ")
                        .unwrap()
                        .split_once('/')
                        .unwrap();
                    let (first, last) = span.split_once('-').unwrap();
                    let first: usize = first.parse().unwrap();
                    let last: usize = last.parse().unwrap();
                    assert_eq!(total.parse::<u64>().unwrap(), self.total);
                    assert_eq!(first, self.blob.len());
                    assert_eq!(last - first + 1, body.len());
                    assert!(last < self.total as usize);
                    if (last + 1) as u64 != self.total {
                        assert_eq!(body.len() % CHUNK, 0);
                    }
                    self.chunks.push(body.len());
                    self.blob.extend_from_slice(&body);
                    if self.lost_first_ack && self.chunks.len() == 1 {
                        return Err(DriveError::Unavailable);
                    }
                    if self.lost_final_ack && self.blob.len() as u64 == self.total {
                        self.lost_final_ack = false;
                        return Err(DriveError::Unavailable);
                    }
                    Ok(if self.blob.len() as u64 == self.total {
                        self.metadata()
                    } else {
                        self.resume()
                    })
                }
                ("GET", "/drive/v3/files/new_blob_1")
                    if url.query_pairs().any(|(k, v)| k == "alt" && v == "media") =>
                {
                    let mut bytes = self.blob.clone();
                    if self.corrupt_media {
                        bytes[0] ^= 1;
                    }
                    if self.media_extra {
                        bytes.push(0);
                    }
                    if self.media_short {
                        bytes.pop();
                    }
                    Ok(response(200, bytes))
                }
                ("GET", "/drive/v3/files/new_blob_1") => Ok(self.metadata()),
                _ => panic!("unexpected method/path"),
            }
        }
    }

    #[test]
    fn roundtrip_encrypted_snapshot_recovers_lost_acks_without_touching_existing_data() {
        let fixture = Fixture::new();
        let before = std::fs::read(&fixture.encrypted).unwrap();
        let mut http = Fake {
            lost_first_ack: true,
            lost_final_ack: true,
            ..Fake::default()
        };
        http.existing.insert(
            "august_backup".into(),
            b"existing encrypted backup".to_vec(),
        );
        let mut drive = fixture.drive(http);
        let cancel = AtomicBool::new(false);
        let mut progress = Vec::new();
        let receipt = drive
            .upload(
                &fixture.encrypted,
                &fixture.checksum,
                KEY,
                &cancel,
                &mut |p| progress.push(p),
            )
            .unwrap();
        assert_eq!(drive.http.probes, 2);
        assert_eq!(drive.http.creates, 1);
        assert_eq!(drive.http.blob, before);
        assert_eq!(
            drive.http.existing["august_backup"],
            b"existing encrypted backup"
        );
        assert!(drive.http.chunks.len() >= 3);
        assert!(drive.http.chunks.iter().all(|&n| n <= CHUNK));
        assert_eq!(receipt.bytes(), before.len() as u64);
        assert_eq!(receipt.sha256(), format!("{:x}", Sha256::digest(&before)));
        assert!(
            progress
                .iter()
                .any(|p| p.phase == TransferPhase::Verifying && p.bytes == p.total)
        );
        let receipt_json = serde_json::to_string(&receipt).unwrap();
        assert!(!receipt_json.contains("synthetic-test-token"));
        assert!(!receipt_json.contains("upload_id"));
        let spool = fixture.root.join("spool");
        std::fs::create_dir(&spool).unwrap();
        let download = drive
            .download(&receipt, &spool, KEY, &cancel, &mut |_| {})
            .unwrap();
        assert_eq!(std::fs::read(download.encrypted_path()).unwrap(), before);
        let preview = crate::inspect_target_payloads(
            &download.encrypted_path(),
            &download.checksum_path(),
            KEY,
        )
        .unwrap();
        assert_eq!(preview.targets[0].id, "custom:drive-fixture");
        drop(download);
        assert_eq!(std::fs::read_dir(spool).unwrap().count(), 0);
        assert_eq!(std::fs::read(&fixture.encrypted).unwrap(), before);
    }

    #[test]
    fn verification_failures_never_produce_a_receipt_or_delete_remote_blobs() {
        let fixture = Fixture::new();
        let cancel = AtomicBool::new(false);
        for fault in 0..5 {
            let mut http = Fake::default();
            match fault {
                0 => http.corrupt_media = true,
                1 => http.media_extra = true,
                2 => http.media_short = true,
                3 => http.changed_metadata = true,
                _ => http.invalid_range = true,
            }
            let mut drive = fixture.drive(http);
            assert!(matches!(
                drive.upload(
                    &fixture.encrypted,
                    &fixture.checksum,
                    KEY,
                    &cancel,
                    &mut |_| {}
                ),
                Err(DriveError::VerificationFailed | DriveError::InvalidResponse)
            ));
            assert_eq!(drive.http.creates, 1);
            assert!(!drive.http.blob.is_empty());
        }
        let mut drive = fixture.drive(Fake::default());
        let calls = drive.http.calls;
        assert!(matches!(
            drive.upload(
                &fixture.encrypted,
                &fixture.checksum,
                &[b'b'; 64],
                &cancel,
                &mut |_| {}
            ),
            Err(DriveError::IdentityChanged)
        ));
        assert_eq!(drive.http.calls, calls);
        std::fs::write(&fixture.checksum, "0".repeat(64)).unwrap();
        assert!(matches!(
            drive.upload(
                &fixture.encrypted,
                &fixture.checksum,
                KEY,
                &cancel,
                &mut |_| {}
            ),
            Err(DriveError::VerificationFailed)
        ));
        assert_eq!(drive.http.creates, 0);
    }

    #[test]
    fn wrong_account_route_changed_and_cancelled_or_corrupt_downloads_fail_closed() {
        let fixture = Fixture::new();
        let cancel = AtomicBool::new(false);
        let wrong = Drive::connect(
            Fake {
                wrong_account: true,
                ..Fake::default()
            },
            &fixture.route(),
            DriveAccessToken::new("synthetic-test-token".into()).unwrap(),
            &cancel,
        );
        assert!(matches!(wrong, Err(DriveError::IdentityChanged)));
        let mut drive = fixture.drive(Fake::default());
        let receipt = drive
            .upload(
                &fixture.encrypted,
                &fixture.checksum,
                KEY,
                &cancel,
                &mut |_| {},
            )
            .unwrap();
        let spool = fixture.root.join("spool");
        std::fs::create_dir(&spool).unwrap();
        let mut changed = receipt.clone();
        changed.route = "0".repeat(32);
        assert!(matches!(
            drive.download(&changed, &spool, KEY, &cancel, &mut |_| {}),
            Err(DriveError::IdentityChanged)
        ));
        drive.http.corrupt_media = true;
        assert!(matches!(
            drive.download(&receipt, &spool, KEY, &cancel, &mut |_| {}),
            Err(DriveError::VerificationFailed)
        ));
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
        drive.http.corrupt_media = false;
        // Even a transport hash supplied for corrupt ciphertext cannot bypass AEAD.
        drive.http.blob[100] ^= 1;
        let mut forged = receipt.clone();
        forged.sha256 = format!("{:x}", Sha256::digest(&drive.http.blob));
        assert!(matches!(
            drive.download(&forged, &spool, KEY, &cancel, &mut |_| {}),
            Err(DriveError::VerificationFailed)
        ));
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
        drive.http.blob[100] ^= 1;
        assert!(matches!(
            drive.download(&receipt, &spool, KEY, &cancel, &mut |_| {
                cancel.store(true, Ordering::Relaxed);
            }),
            Err(DriveError::Cancelled)
        ));
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
        assert_eq!(drive.http.creates, 1);
    }

    #[test]
    fn upload_cancellation_and_untrusted_session_do_not_follow_redirects_or_recreate() {
        let fixture = Fixture::new();
        let cancel = AtomicBool::new(false);
        let mut drive = fixture.drive(Fake::default());
        assert!(matches!(
            drive.upload(
                &fixture.encrypted,
                &fixture.checksum,
                KEY,
                &cancel,
                &mut |_| {
                    cancel.store(true, Ordering::Relaxed);
                }
            ),
            Err(DriveError::Cancelled)
        ));
        assert_eq!(drive.http.creates, 1);
        assert_eq!(drive.http.chunks.len(), 1);
        cancel.store(false, Ordering::Relaxed);
        let mut drive = fixture.drive(Fake {
            wrong_location: true,
            ..Fake::default()
        });
        assert!(matches!(
            drive.upload(
                &fixture.encrypted,
                &fixture.checksum,
                KEY,
                &cancel,
                &mut |_| {}
            ),
            Err(DriveError::InvalidResponse)
        ));
        assert_eq!(drive.http.creates, 1);
        assert!(drive.http.chunks.is_empty());
    }

    #[test]
    fn https_transport_does_not_send_credentials_before_a_valid_tls_connection() {
        use std::net::{TcpListener, TcpStream};
        use std::time::Instant;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let worker = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream: TcpStream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    _ => panic!("synthetic HTTPS proxy was not reached"),
                }
            };
            // Winsock can inherit the listener's nonblocking mode on accept.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut connect = Vec::new();
            while !connect.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                connect.push(byte[0]);
                assert!(connect.len() < 8192);
            }
            assert!(connect.starts_with(b"CONNECT www.googleapis.com:443 HTTP/1.1\r\n"));
            assert!(!String::from_utf8_lossy(&connect).contains("synthetic-test-token"));
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .unwrap();
            let mut hello = [0; 8192];
            let count = stream.read(&mut hello).unwrap();
            assert!(
                count > 5 && hello[0] == 0x16,
                "client must start TLS, not send a plaintext request"
            );
            assert!(!String::from_utf8_lossy(&hello[..count]).contains("synthetic-test-token"));
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
        });
        let client = http_client_builder()
            .proxy(reqwest::Proxy::https(format!("http://{address}")).unwrap())
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let mut http = Https(client);
        let result = http.send(
            "GET",
            &format!("{API}/about?fields=user(permissionId)"),
            &DriveAccessToken::new("synthetic-test-token".into()).unwrap(),
            &[],
            vec![],
        );
        assert!(matches!(result, Err(DriveError::Unavailable)));
        worker.join().unwrap();
        assert_eq!(log::STATIC_MAX_LEVEL, log::LevelFilter::Off);
        assert_eq!(
            tracing::level_filters::STATIC_MAX_LEVEL,
            tracing::level_filters::LevelFilter::OFF
        );
    }

    #[test]
    fn strict_ranges_origins_tokens_and_bounded_json() {
        for value in [
            "bytes=1-2",
            "bytes=0-18446744073709551615",
            "bytes=0-9,11-12",
            "bytes=0-+1",
            "bytes=0-",
            "bytes=0-99",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert("Range", HeaderValue::from_str(value).unwrap());
            assert!(acknowledged(&headers, 10).is_err());
        }
        let mut headers = HeaderMap::new();
        headers.insert("Range", HeaderValue::from_static("bytes=0-9"));
        assert_eq!(acknowledged(&headers, 10).unwrap(), 10);
        headers.append("Range", HeaderValue::from_static("bytes=0-8"));
        assert!(acknowledged(&headers, 10).is_err());
        assert_eq!(acknowledged(&HeaderMap::new(), 10).unwrap(), 0);
        for url in [
            "http://www.googleapis.com/upload/drive/v3/files?upload_id=x",
            "https://www.googleapis.com.attacker.invalid/upload/drive/v3/files?upload_id=x",
            "https://www.googleapis.com:444/upload/drive/v3/files?upload_id=x",
            "https://user@www.googleapis.com/upload/drive/v3/files?upload_id=x",
            "https://www.googleapis.com/drive/v3/files?upload_id=x",
            "https://www.googleapis.com/upload/drive/v3/files",
            "https://www.googleapis.com/upload/drive/v3/files?upload_id=x#fragment",
        ] {
            assert!(session_url(url).is_err());
        }
        assert!(DriveAccessToken::new("secret\r\nInjected: value".into()).is_err());
        assert!(DriveAccessToken::new("".into()).is_err());
        let oversized = response(200, vec![b' '; JSON_LIMIT as usize + 1]);
        assert!(matches!(
            json::<serde_json::Value>(oversized),
            Err(DriveError::InvalidResponse)
        ));
        assert!(matches!(
            json::<serde_json::Value>(response(401, vec![])),
            Err(DriveError::AuthenticationRequired)
        ));
    }
}
