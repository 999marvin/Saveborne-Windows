//! Drive history protocol. Creates only fresh reserved IDs; never PATCH/DELETE.
use super::*;
use crate::{CloudHistory, CloudHistoryError, CloudRevision};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::collections::{BTreeMap, BTreeSet};

const FORMAT_KEY: &str = "saveborneFormat";
const FORMAT_VALUE: &str = "revision-v1";
const REVISION_KEY: &str = "saveborneRevision";
const DOC_LIMIT: usize = 1024 * 1024 + 52;
const HISTORY_TRANSFER_LIMIT: u64 = 4 * 1024 * 1024;
const FILE_LIMIT: usize = 4096;
mod disk_cache;
use disk_cache::DiskReadCache;
fn revision_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Persist in the protected profile before execute. Retrying preserves the same
/// server-reserved file ID and exact ciphertext, including across app restarts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveRevisionPublication {
    version: u32,
    route: String,
    account: String,
    folder: String,
    key_context: String,
    file: String,
    revision: String,
    ciphertext: String,
    sha256: String,
}
impl DriveRevisionPublication {
    pub fn route_id(&self) -> &str {
        &self.route
    }
    pub fn file_id(&self) -> &str {
        &self.file
    }
    pub fn revision_id(&self) -> &str {
        &self.revision
    }
    pub(crate) fn storage_id(&self) -> String {
        format!("{}:{}", self.route, self.revision)
    }
    pub(crate) fn validate_for(
        &self,
        route: &CloudSyncRoute,
        key: &[u8],
    ) -> Result<Vec<u8>, DriveError> {
        if self.version != 1
            || !route.valid()
            || self.route != route.id()
            || self.account != route.account_identity()
            || self.folder != route.vault_identity()
            || self.key_context != route.key_context()
            || !opaque(&self.file)
            || !revision_id(&self.revision)
            || !revision_id(&self.sha256)
            || self.ciphertext.len() > DOC_LIMIT.div_ceil(3) * 4
        {
            return Err(DriveError::IdentityChanged);
        }
        let bytes = STANDARD
            .decode(&self.ciphertext)
            .map_err(|_| DriveError::InvalidInput)?;
        if bytes.len() > DOC_LIMIT || format!("{:x}", Sha256::digest(&bytes)) != self.sha256 {
            return Err(DriveError::VerificationFailed);
        }
        let revision = CloudRevision::decrypt(&bytes, route, key).map_err(DriveError::History)?;
        if revision.id() != self.revision {
            return Err(DriveError::VerificationFailed);
        }
        Ok(bytes)
    }
    fn receipt(&self, bytes: u64) -> DriveSnapshotReceipt {
        DriveSnapshotReceipt {
            route: self.route.clone(),
            account: self.account.clone(),
            folder: self.folder.clone(),
            key_context: self.key_context.clone(),
            file_id: self.file.clone(),
            bytes,
            sha256: self.sha256.clone(),
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishedDriveRevision {
    route: String,
    file: String,
    revision: String,
    sha256: String,
}
impl PublishedDriveRevision {
    pub fn file_id(&self) -> &str {
        &self.file
    }
    pub fn revision_id(&self) -> &str {
        &self.revision
    }
    pub(crate) fn storage_id(&self) -> String {
        format!("{}:{}", self.route, self.revision)
    }
    pub(crate) fn matches(&self, intent: &DriveRevisionPublication) -> bool {
        self.route == intent.route
            && self.file == intent.file
            && self.revision == intent.revision
            && self.sha256 == intent.sha256
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicationRecord {
    pub(crate) intent: DriveRevisionPublication,
    pub(crate) complete: Option<PublishedDriveRevision>,
}

/// A checked full observation, not a transfer/restore authorization. No Serialize
/// implementation: a cached token cannot replace a fresh remote observation.
pub struct VerifiedDriveHistory {
    route: String,
    history: CloudHistory,
    catalog: BTreeMap<String, DriveFile>,
}
// Authenticated nodes are in-memory only, scoped to one bounded worker. Every observation
// still lists the complete catalog twice and checks the live account/folder.
// Completed protected-profile publications can seed a fresh worker when the
// provider's fresh catalog has the same file, ciphertext SHA-256, size and marker.
// Subsequent observations require exact server metadata, including version.
// Optional disk entries contain ciphertext only and are authenticated anew.
#[derive(Default)]
pub(crate) struct RevisionReadCache {
    route: Option<CloudSyncRoute>,
    entries:BTreeMap<String,(DriveFile,CloudRevision)>,
    published: BTreeMap<String, (String, u64, CloudRevision)>,
    disk: Option<DiskReadCache>,
}
impl RevisionReadCache {
    /// Only completed authenticated publication records can seed a fresh worker.
    /// The provider's live catalog and calculated ciphertext hash are still required.
    pub(crate) fn from_completed(
        route: &CloudSyncRoute, records: impl IntoIterator<Item=PublicationRecord>,
        key: &[u8], cancel: &AtomicBool,
    ) -> Result<Self, DriveError> {
        check(cancel)?;
        let mut cache = Self { route: Some(route.clone()), ..Self::default() };
        for (index, record) in records.into_iter().enumerate() {
            check(cancel)?;
            if index >= 256 { return Err(DriveError::History(CloudHistoryError::HistoryLimit)); }
            if record.intent.route_id() != route.id() || record.complete.is_none() { continue; }
            if !record.complete.as_ref().is_some_and(|receipt| receipt.matches(&record.intent)) {
                return Err(DriveError::VerificationFailed);
            }
            let bytes = record.intent.validate_for(route, key)?;
            let node = CloudRevision::decrypt(&bytes, route, key).map_err(DriveError::History)?;
            if cache.published.insert(record.intent.file.clone(),
                (record.intent.sha256.clone(), bytes.len() as u64, node)).is_some() {
                return Err(DriveError::VerificationFailed);
            }
        }
        Ok(cache)
    }
    pub(crate) fn belongs_to(&self, route: &CloudSyncRoute) -> bool {
        self.route.as_ref() == Some(route)
    }
    pub(crate) fn merge_completed(&mut self, seed: Self) {
        if self.route == seed.route { self.published = seed.published; }
        else { *self = seed; }
    }
    pub(crate) fn cache_encrypted_reads(&mut self, parent: &Path) {
        self.disk = Some(DiskReadCache::for_profile(parent));
    }
}
impl VerifiedDriveHistory {
    pub fn history(&self) -> &CloudHistory {
        &self.history
    }
    pub fn observed_file_count(&self) -> usize {
        self.catalog.len()
    }
}
impl GoogleDrive {
    pub(crate) fn discover_revision_history_cached(&mut self,previous:&CloudHistory,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress),cache:&mut RevisionReadCache)->Result<VerifiedDriveHistory,DriveError>{
        self.0.discover_revisions_cached(previous,key,cancel,progress,Some(cache))
    }
    pub fn prepare_revision_publication(
        &mut self,
        revision: &CloudRevision,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveRevisionPublication, DriveError> {
        self.0.prepare_revision(revision, key, cancel, progress)
    }
    pub fn publish_prepared_revision(
        &mut self,
        intent: &DriveRevisionPublication,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, DriveError> {
        self.0.publish_revision(intent, key, cancel, progress)
    }
    pub fn discover_revision_history(
        &mut self,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, DriveError> {
        self.0.discover_revisions(previous, key, cancel, progress)
    }
    pub fn download_history_snapshot(
        &mut self,
        observed: &VerifiedDriveHistory,
        revision: &str,
        spool: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DownloadedDriveSnapshot, DriveError> {
        self.0
            .download_revision_snapshot(observed, revision, spool, key, cancel, progress)
    }
}
impl<H: Http> Drive<H> {
    fn download_revision_snapshot(
        &mut self,
        observed: &VerifiedDriveHistory,
        revision: &str,
        spool: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DownloadedDriveSnapshot, DriveError> {
        if observed.route != self.route.id() {
            return Err(DriveError::IdentityChanged);
        }
        let node = observed
            .history
            .revision(revision)
            .ok_or(DriveError::InvalidInput)?;
        let receipt = self.reference_receipt(node)?;
        let download = self.download(&receipt, spool, key, cancel, progress)?;
        progress(TransferProgress {
            phase: TransferPhase::Verifying,
            bytes: 0,
            total: receipt.bytes(),
        });
        let session = crate::preview::SnapshotSession::for_cloud(
            &download.encrypted_path(),
            &download.checksum_path(),
            key,
        )
        .map_err(|_| DriveError::VerificationFailed)?;
        node.verify_snapshot_session(&session)
            .map_err(DriveError::History)?;
        check(cancel)?;
        progress(TransferProgress {
            phase: TransferPhase::Verifying,
            bytes: receipt.bytes(),
            total: receipt.bytes(),
        });
        Ok(download)
    }
}
impl<H: Http> Drive<H> {
    fn reference_receipt(&self, node: &CloudRevision) -> Result<DriveSnapshotReceipt, DriveError> {
        let reference = node.snapshot();
        if !opaque(reference.file_identity()) {
            return Err(DriveError::InvalidInput);
        }
        Ok(DriveSnapshotReceipt {
            route: self.route.id().into(),
            account: self.route.account_identity().into(),
            folder: self.route.vault_identity().into(),
            key_context: self.route.key_context().into(),
            file_id: reference.file_identity().into(),
            bytes: reference.bytes(),
            sha256: reference.sha256().into(),
        })
    }
    fn verify_snapshot_reference(
        &mut self,
        node: &CloudRevision,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<(), DriveError> {
        let reference = self.reference_receipt(node)?;
        let metadata = self.metadata(reference.file_id.as_str(), cancel)?;
        self.verify_metadata(
            &metadata,
            &reference.file_id,
            reference.bytes,
            &reference.sha256,
        )?;
        // The snapshot upload already required streamed read-back. If Drive has
        // not computed its optional digest, re-read before publishing the ref.
        if metadata.sha256_checksum.is_none() {
            self.read_blob(&reference, None, TransferPhase::Verifying, cancel, progress)?;
        }
        Ok(())
    }
    fn prepare_revision(
        &mut self,
        node: &CloudRevision,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveRevisionPublication, DriveError> {
        check(cancel)?;
        self.verify_key(key)?;
        let bytes = node
            .encrypt(&self.route, key)
            .map_err(DriveError::History)?;
        self.verify_route(cancel)?;
        self.verify_snapshot_reference(node, cancel, progress)?;
        #[derive(Deserialize)]
        struct Generated {
            ids: Vec<String>,
        }
        let generated: Generated = json(self.request(
            "GET",
            &format!("{API}/files/generateIds?count=1&space=drive&type=files&fields=ids"),
            &[],
            vec![],
            cancel,
        )?)?;
        if generated.ids.len() != 1 || !opaque(&generated.ids[0]) {
            return Err(DriveError::InvalidResponse);
        }
        Ok(DriveRevisionPublication {
            version: 1,
            route: self.route.id().into(),
            account: self.route.account_identity().into(),
            folder: self.route.vault_identity().into(),
            key_context: self.route.key_context().into(),
            file: generated.ids[0].clone(),
            revision: node.id().into(),
            ciphertext: STANDARD.encode(&bytes),
            sha256: format!("{:x}", Sha256::digest(&bytes)),
        })
    }
    pub(super) fn optional_metadata(
        &mut self,
        id: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<DriveFile>, DriveError> {
        if !opaque(id) {
            return Err(DriveError::InvalidInput);
        }
        let response = self.request(
            "GET",
            &format!("{API}/files/{id}?fields={FIELDS}"),
            &[],
            vec![],
            cancel,
        )?;
        if response.status == 404 {
            return Ok(None);
        }
        json(response).map(Some)
    }
    fn verify_publication(
        &mut self,
        intent: &DriveRevisionPublication,
        bytes: &[u8],
        file: &DriveFile,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, DriveError> {
        self.verify_metadata(file, &intent.file, bytes.len() as u64, &intent.sha256)?;
        verify_marker(file, Some(&intent.revision))?;
        self.read_blob(
            &intent.receipt(bytes.len() as u64),
            None,
            TransferPhase::Verifying,
            cancel,
            progress,
        )?;
        let current = self.metadata(&intent.file, cancel)?;
        self.verify_metadata(&current, &intent.file, bytes.len() as u64, &intent.sha256)?;
        verify_marker(&current, Some(&intent.revision))?;
        if current.version != file.version {
            return Err(DriveError::HistoryChanged);
        }
        check(cancel)?;
        Ok(PublishedDriveRevision {
            route: intent.route.clone(),
            file: intent.file.clone(),
            revision: intent.revision.clone(),
            sha256: intent.sha256.clone(),
        })
    }
    fn publish_revision(
        &mut self,
        intent: &DriveRevisionPublication,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, DriveError> {
        check(cancel)?;
        let bytes = intent.validate_for(&self.route, key)?;
        let node = CloudRevision::decrypt(&bytes, &self.route, key).map_err(DriveError::History)?;
        self.verify_route(cancel)?;
        self.verify_snapshot_reference(&node, cancel, progress)?;
        if let Some(existing) = self.optional_metadata(&intent.file, cancel)? {
            return self.verify_publication(intent, &bytes, &existing, cancel, progress);
        }
        let (body, content_type) = multipart_body(intent, &bytes)?;
        progress(TransferProgress {
            phase: TransferPhase::Uploading,
            bytes: 0,
            total: bytes.len() as u64,
        });
        let response = self.request(
            "POST",
            &format!("{UPLOAD}?uploadType=multipart&fields={FIELDS}"),
            &[("Content-Type", content_type)],
            body,
            cancel,
        );
        let file = match response {
            Ok(response) if matches!(response.status, 200 | 201) => json::<DriveFile>(response)?,
            Ok(response)
                if response.status == 409 || response.status == 429 || response.status >= 500 =>
            {
                self.optional_metadata(&intent.file, cancel)?
                    .ok_or(DriveError::PublicationUncertain)?
            }
            Err(DriveError::Unavailable) => self
                .optional_metadata(&intent.file, cancel)?
                .ok_or(DriveError::PublicationUncertain)?,
            Ok(response) => return Err(status(response)),
            Err(error) => return Err(error),
        };
        progress(TransferProgress {
            phase: TransferPhase::Uploading,
            bytes: bytes.len() as u64,
            total: bytes.len() as u64,
        });
        self.verify_publication(intent, &bytes, &file, cancel, progress)
    }
    fn revision_catalog(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<BTreeMap<String, DriveFile>, DriveError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Page {
            files: Vec<DriveFile>,
            next_page_token: Option<String>,
            incomplete_search: bool,
        }
        let mut files = BTreeMap::new();
        let mut token: Option<String> = None;
        let mut tokens = BTreeSet::new();
        let mut total = 0u64;
        for _ in 0..128 {
            let mut url = reqwest::Url::parse(&format!("{API}/files"))
                .map_err(|_| DriveError::InvalidInput)?;
            let query = format!(
                "'{}' in parents and trashed = false and properties has {{ key='{FORMAT_KEY}' and value='{FORMAT_VALUE}' }}",
                self.route.vault_identity()
            );
            url.query_pairs_mut()
                .append_pair("q", &query)
                .append_pair("spaces", "drive")
                .append_pair("corpora", "user")
                .append_pair("pageSize", "50")
                .append_pair(
                    "fields",
                    &format!("nextPageToken,incompleteSearch,files({FIELDS})"),
                );
            if let Some(token) = &token {
                url.query_pairs_mut().append_pair("pageToken", token);
            }
            let page: Page = json(self.request("GET", url.as_str(), &[], vec![], cancel)?)?;
            if page.incomplete_search {
                return Err(DriveError::IncompleteHistory);
            }
            if page.files.len() > 50 {
                return Err(DriveError::InvalidResponse);
            }
            for file in page.files {
                verify_marker(&file, None)?;
                let size = doc_size(&file)?;
                if file.parents != [self.route.vault_identity()]
                    || file.trashed
                    || !opaque(&file.id)
                {
                    return Err(DriveError::InvalidResponse);
                }
                match files.get(&file.id) {
                    Some(previous) if previous != &file => return Err(DriveError::HistoryChanged),
                    Some(_) => {}
                    None => {
                        total = total
                            .checked_add(size)
                            .filter(|&n| n <= HISTORY_TRANSFER_LIMIT)
                            .ok_or(DriveError::History(CloudHistoryError::HistoryLimit))?;
                        if files.len() >= FILE_LIMIT {
                            return Err(DriveError::History(CloudHistoryError::HistoryLimit));
                        }
                        files.insert(file.id.clone(), file);
                    }
                }
            }
            match page.next_page_token {
                None => return Ok(files),
                Some(next)
                    if next.is_empty()
                        || next.len() > 2048
                        || next.chars().any(|c| !c.is_ascii() || c.is_control())
                        || !tokens.insert(next.clone()) =>
                {
                    return Err(DriveError::IncompleteHistory);
                }
                Some(next) => token = Some(next),
            }
        }
        Err(DriveError::IncompleteHistory)
    }
    fn read_revision(
        &mut self,
        file: &DriveFile,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<CloudRevision, DriveError> {
        self.read_revision_cached(file, key, cancel, progress, None)
    }
    fn read_revision_cached(&mut self,file:&DriveFile,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress),mut disk:Option<&mut DiskReadCache>)->Result<CloudRevision,DriveError>{
        check(cancel)?;
        if let Some(node) = disk.as_deref().and_then(|cache| cache.read(&self.route, file, key)) {
            check(cancel)?;
            return Ok(node);
        }
        let size = doc_size(file)?;
        let response = self.request(
            "GET",
            &format!("{API}/files/{}?alt=media", file.id),
            &[],
            vec![],
            cancel,
        )?;
        if response.status != 200 {
            return Err(if response.status == 404 {
                DriveError::HistoryChanged
            } else {
                status(response)
            });
        }
        if single_header(&response.headers, "content-encoding")?.is_some_and(|s| s != "identity")
            || single_header(&response.headers, "content-length")?
                .is_some_and(|s| s.parse::<u64>().ok() != Some(size))
        {
            return Err(DriveError::InvalidResponse);
        }
        let mut reader = response.body;
        let mut bytes = Vec::new();
        let mut buffer = vec![0; CHUNK];
        loop {
            check(cancel)?;
            let available = (size - bytes.len() as u64 + 1).min(buffer.len() as u64) as usize;
            let count = reader
                .read(&mut buffer[..available])
                .map_err(|_| DriveError::Unavailable)?;
            if count == 0 {
                break;
            }
            if bytes.len() as u64 + count as u64 > size {
                return Err(DriveError::VerificationFailed);
            }
            bytes.extend_from_slice(&buffer[..count]);
            progress(TransferProgress {
                phase: TransferPhase::ReadingHistory,
                bytes: bytes.len() as u64,
                total: size,
            });
        }
        if bytes.len() as u64 != size {
            return Err(DriveError::VerificationFailed);
        }
        let node = authenticate_revision(&bytes, &self.route, file, key)?;
        check(cancel)?;
        if let Some(disk)=disk.as_mut(){disk.remember(&self.route,file,&bytes);}
        Ok(node)
    }
    pub(super) fn discover_revisions(
        &mut self,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, DriveError> {
        self.discover_revisions_cached(previous,key,cancel,progress,None)
    }
    fn discover_revisions_cached(&mut self,previous:&CloudHistory,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress),mut cache:Option<&mut RevisionReadCache>)->Result<VerifiedDriveHistory,DriveError>{
        check(cancel)?;
        self.verify_key(key)?;
        if !previous.belongs_to(&self.route) {
            return Err(DriveError::IdentityChanged);
        }
        previous.validate().map_err(DriveError::History)?;
        self.verify_route(cancel)?;
        let first = self.revision_catalog(cancel)?;
        check(cancel)?;
        let _disk_writer=cache.as_deref_mut().and_then(|c|c.disk.as_mut()).and_then(|disk|disk.begin_observation(cancel));
        let total = first
            .values()
            .map(doc_size)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .sum::<u64>();
        let mut nodes = Vec::new();
        let mut next_cache=BTreeMap::new();
        let mut done = 0;
        for file in first.values() {
            check(cancel)?;
            let reusable = cache.as_deref().filter(|c| c.belongs_to(&self.route)).and_then(|c| {
                if let Some((metadata, node)) = c.entries.get(&file.id) {
                    // A change during this worker must force a fresh body read;
                    // never fall back to a publication seed for that file.
                    return (metadata == file && file.sha256_checksum.as_deref().is_some_and(revision_id))
                        .then(|| node.clone());
                }
                c.published.get(&file.id).filter(|(sha256, size, node)| {
                    file.sha256_checksum.as_deref() == Some(sha256.as_str())
                        && doc_size(file).ok() == Some(*size)
                        && verify_marker(file, Some(node.id())).is_ok()
                }).map(|(_, _, node)| node.clone())
            });
            let disk=cache.as_deref_mut().and_then(|c|c.disk.as_mut());
            let node = if let Some(node)=reusable{node}else{self.read_revision_cached(file, key, cancel, &mut |p| {
                progress(TransferProgress {
                    phase: TransferPhase::ReadingHistory,
                    bytes: done + p.bytes,
                    total,
                })
            },disk)?};
            done += doc_size(file)?;
            progress(TransferProgress{phase:TransferPhase::ReadingHistory,bytes:done,total});
            if cache.is_some(){next_cache.insert(file.id.clone(),(file.clone(),node.clone()));}
            nodes.push(node);
        }
        let mut history = previous.clone();
        history.observe_remote(nodes).map_err(DriveError::History)?;
        let second = self.revision_catalog(cancel)?;
        if first != second {
            return Err(DriveError::HistoryChanged);
        }
        self.verify_route(cancel)?;
        check(cancel)?;
        if let Some(cache)=cache.as_mut(){cache.route=Some(self.route.clone());cache.entries=next_cache;}
        Ok(VerifiedDriveHistory {
            route: self.route.id().into(),
            history,
            catalog: second,
        })
    }
    pub(super) fn audit_history(&mut self,key:&[u8],cancel:&AtomicBool)->Result<serde_json::Value,DriveError>{
        self.verify_key(key)?;self.verify_route(cancel)?;
        let first=self.revision_catalog(cancel)?;
        // One authenticated encrypted history document is sufficient to check
        // whether reading affects provider metadata. No save payload is read.
        let mut sample_read=false;let mut sample_status=0;
        if let Some(file)=first.values().next(){match self.read_revision(file,key,cancel,&mut |_|{}){Ok(_)=>sample_read=true,Err(error)=>sample_status=crate::profile_cloud::status(error.into())}}
        let second=self.revision_catalog(cancel)?;self.verify_route(cancel)?;
        let mut version_only=0;let mut digest_changes=0;let mut other_changes=0;
        for(id,before)in &first{if let Some(after)=second.get(id){if before!=after{let mut same=before.clone();same.version=after.version.clone();if &same==after{version_only+=1;}else if before.sha256_checksum!=after.sha256_checksum{digest_changes+=1;}else{other_changes+=1;}}}}
        Ok(serde_json::json!({"audit_only":true,"documents_before":first.len(),"documents_after":second.len(),"added":second.keys().filter(|id|!first.contains_key(*id)).count(),"removed":first.keys().filter(|id|!second.contains_key(*id)).count(),"version_only_changes":version_only,"digest_changes":digest_changes,"other_changes":other_changes,"missing_digests":first.values().filter(|f|f.sha256_checksum.is_none()).count(),"sample_authenticated":sample_read,"sample_status":sample_status,"catalogs_identical":first==second}))
    }
}
fn authenticate_revision(bytes:&[u8],route:&CloudSyncRoute,file:&DriveFile,key:&[u8])->Result<CloudRevision,DriveError>{
    if bytes.len() as u64 != doc_size(file)? || file.sha256_checksum.as_deref().is_some_and(|expected|!expected.eq_ignore_ascii_case(&format!("{:x}",Sha256::digest(bytes)))) {return Err(DriveError::VerificationFailed)}
    let node=CloudRevision::decrypt(bytes,route,key).map_err(DriveError::History)?;
    verify_marker(file,Some(node.id()))?;
    Ok(node)
}
fn verify_marker(file: &DriveFile, expected: Option<&str>) -> Result<(), DriveError> {
    let revision = file
        .properties
        .get(REVISION_KEY)
        .ok_or(DriveError::InvalidResponse)?;
    if file.properties.get(FORMAT_KEY).map(String::as_str) != Some(FORMAT_VALUE)
        || !revision_id(revision)
        || expected.is_some_and(|id| id != revision)
        || file.mime_type != "application/octet-stream"
        || !file
            .version
            .as_deref()
            .and_then(|v| v.parse::<u64>().ok())
            .is_some_and(|v| v > 0)
    {
        return Err(DriveError::InvalidResponse);
    }
    Ok(())
}
fn doc_size(file: &DriveFile) -> Result<u64, DriveError> {
    file.size
        .as_deref()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|&n| (52..=DOC_LIMIT as u64).contains(&n))
        .ok_or(DriveError::InvalidResponse)
}
fn multipart_body(
    intent: &DriveRevisionPublication,
    bytes: &[u8],
) -> Result<(Vec<u8>, String), DriveError> {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).map_err(|_| DriveError::Unavailable)?;
    let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let boundary = format!("saveborne_{suffix}");
    if bytes
        .windows(boundary.len())
        .any(|part| part == boundary.as_bytes())
    {
        return Err(DriveError::Unavailable);
    }
    let metadata=serde_json::to_vec(&serde_json::json!({"id":intent.file,"name":format!("{}.sbrev",intent.revision),"parents":[intent.folder],"mimeType":"application/octet-stream", "properties":{FORMAT_KEY:FORMAT_VALUE,REVISION_KEY:intent.revision}})).map_err(|_|DriveError::InvalidInput)?;
    let mut body = format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n")
        .into_bytes();
    body.extend(metadata);
    body.extend(
        format!("\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n").as_bytes(),
    );
    body.extend(bytes);
    body.extend(format!("\r\n--{boundary}--\r\n").as_bytes());
    Ok((body, format!("multipart/related; boundary={boundary}")))
}

#[cfg(test)]
mod tests;
