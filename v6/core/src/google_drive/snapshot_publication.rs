//! Durable immutable snapshot uploads. The caller must commit the prepared
//! intent before execute, and each session checkpoint before its first PUT.
use super::*;
use zeroize::Zeroize;
const FORMAT: &str = "snapshot-v1";
const HASH_KEY: &str = "saveborneSnapshot";

/// No Debug: session URLs are sensitive and belong only in protected storage.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveSnapshotPublication {
    schema: u32,
    receipt: DriveSnapshotReceipt,
    session: Option<String>,
}
impl Drop for DriveSnapshotPublication {
    fn drop(&mut self) {
        if let Some(session) = &mut self.session {
            session.zeroize();
        }
    }
}
impl DriveSnapshotPublication {
    pub fn route_id(&self) -> &str {
        &self.receipt.route
    }
    pub fn file_id(&self) -> &str {
        &self.receipt.file_id
    }
    pub(crate) fn storage_id(&self) -> String {
        format!("{}:{}", self.receipt.route, self.receipt.sha256)
    }
    pub(crate) fn validate_for(
        &self,
        route: &CloudSyncRoute,
        key: &[u8],
    ) -> Result<(), DriveError> {
        let normalized = crate::normalize_key(key).map_err(|_| DriveError::VerificationFailed)?;
        let mut digest = Sha256::new();
        digest.update(b"saveborne-key-context-v1\0");
        digest.update(normalized.as_ref());
        if self.schema != 1
            || !route.valid()
            || route.provider() != "google-drive"
            || !self.receipt.matches(route)
            || format!("{:x}", digest.finalize()) != route.key_context()
        {
            return Err(DriveError::IdentityChanged);
        }
        if let Some(session) = &self.session {
            session_url(session)?;
        }
        Ok(())
    }
    pub(crate) fn same_upload(&self, other: &Self) -> bool {
        self.schema == other.schema && self.receipt == other.receipt
    }
    pub(crate) fn matches(&self, receipt: &DriveSnapshotReceipt) -> bool {
        self.receipt == *receipt
    }
    pub(crate) fn valid_successor(&self, next: &Self) -> bool {
        self.same_upload(next)
            && (self.session == next.session || self.session.is_none() || next.session.is_none())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SnapshotPublicationRecord {
    pub(crate) intent: DriveSnapshotPublication,
    pub(crate) complete: Option<DriveSnapshotReceipt>,
}
impl GoogleDrive {
    /// Validates the encrypted snapshot and reserves an ID. Creates no cloud file.
    pub fn prepare_snapshot_publication(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
    ) -> Result<DriveSnapshotPublication, DriveError> {
        self.0.prepare_snapshot(encrypted, checksum, key, cancel)
    }
    /// `checkpoint` commits the full intent to protected storage before any PUT
    /// on a new session. Failure must return Err; the worker sends no chunk.
    /// Initial intent must already be durably committed by the caller.
    pub fn publish_prepared_snapshot(
        &mut self,
        intent: &mut DriveSnapshotPublication,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
        checkpoint: &mut dyn FnMut(&DriveSnapshotPublication) -> Result<(), DriveError>,
    ) -> Result<DriveSnapshotReceipt, DriveError> {
        self.0.publish_snapshot(
            intent, encrypted, checksum, key, cancel, progress, checkpoint,
        )
    }
}
impl<H: Http> Drive<H> {
    pub(super) fn prepare_snapshot(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
    ) -> Result<DriveSnapshotPublication, DriveError> {
        check(cancel)?;
        self.verify_key(key)?;
        let (file, bytes, hash) = self.snapshot_input(encrypted, checksum, key)?;
        self.verify_route(cancel)?;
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
        drop(file);
        Ok(DriveSnapshotPublication {
            schema: 1,
            session: None,
            receipt: DriveSnapshotReceipt {
                route: self.route.id().into(),
                account: self.route.account_identity().into(),
                folder: self.route.vault_identity().into(),
                key_context: self.route.key_context().into(),
                file_id: generated.ids[0].clone(),
                bytes,
                sha256: hash,
            },
        })
    }
    fn snapshot_input(
        &self,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
    ) -> Result<(File, u64, String), DriveError> {
        // Full manifest/payload-layout verification, then a second independently
        // pinned ciphertext reader whose digest must match the verified session.
        // The first reader remains pinned until the second has authenticated.
        let session = crate::preview::SnapshotSession::for_cloud(encrypted, checksum, key)
            .map_err(|_| DriveError::VerificationFailed)?;
        let normalized = self.verify_key(key)?;
        let mut file =
            crate::snapshot_source::open_source(encrypted).map_err(|_| DriveError::FileAccess)?;
        let bytes = file.metadata().map_err(|_| DriveError::FileAccess)?.len();
        if !(1..=MAX_BYTES).contains(&bytes) {
            return Err(DriveError::InvalidInput);
        }
        crate::inspect_reader(
            &mut file,
            bytes,
            session.encrypted_sha256,
            Some(&normalized),
        )
        .map_err(|_| DriveError::VerificationFailed)?;
        let hash = session
            .encrypted_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Ok((file, bytes, hash))
    }
    fn verify_snapshot_publication(
        &mut self,
        intent: &DriveSnapshotPublication,
        file: &DriveFile,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveSnapshotReceipt, DriveError> {
        let receipt = &intent.receipt;
        let verify = |candidate: &DriveFile| -> Result<(), DriveError> {
            self.verify_metadata(candidate, &receipt.file_id, receipt.bytes, &receipt.sha256)?;
            if candidate
                .properties
                .get("saveborneFormat")
                .map(String::as_str)
                != Some(FORMAT)
                || candidate.properties.get(HASH_KEY) != Some(&receipt.sha256)
                || candidate
                    .version
                    .as_deref()
                    .and_then(|v| v.parse::<u64>().ok())
                    .is_none_or(|v| v == 0)
            {
                return Err(DriveError::VerificationFailed);
            }
            Ok(())
        };
        verify(file)?;
        // Release the immutable borrow captured by verify before network work.
        self.read_blob(receipt, None, TransferPhase::Verifying, cancel, progress)?;
        let current = self.metadata(&receipt.file_id, cancel)?;
        self.verify_metadata(&current, &receipt.file_id, receipt.bytes, &receipt.sha256)?;
        // Drive's checksum is optional. Its later availability is safe only
        // after streamed read-back verified these exact ciphertext bytes. Keep
        // version, identity, parent, markers and every other field unchanged.
        let mut expected=file.clone();
        if expected.sha256_checksum.is_none() && current.sha256_checksum.as_deref().is_some_and(|hash|hash.eq_ignore_ascii_case(&receipt.sha256)){
            expected.sha256_checksum=current.sha256_checksum.clone();
        }
        if current != expected {
            return Err(DriveError::HistoryChanged);
        }
        self.verify_route(cancel)?;
        Ok(receipt.clone())
    }
    pub(super) fn publish_snapshot(
        &mut self,
        intent: &mut DriveSnapshotPublication,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
        checkpoint: &mut dyn FnMut(&DriveSnapshotPublication) -> Result<(), DriveError>,
    ) -> Result<DriveSnapshotReceipt, DriveError> {
        check(cancel)?;
        intent.validate_for(&self.route, key)?;
        let (mut file, bytes, hash) = self.snapshot_input(encrypted, checksum, key)?;
        if bytes != intent.receipt.bytes || hash != intent.receipt.sha256 {
            return Err(DriveError::VerificationFailed);
        }
        self.verify_route(cancel)?;
        if let Some(existing) = self.optional_metadata(&intent.receipt.file_id, cancel)? {
            return self.verify_snapshot_publication(intent, &existing, cancel, progress);
        }
        let resume = intent.session.is_some();
        if !resume {
            let body=serde_json::to_vec(&serde_json::json!({"id":intent.receipt.file_id,"name":format!("{}.enc",intent.receipt.sha256),
                "mimeType":"application/octet-stream","parents":[self.route.vault_identity()],"properties":{"saveborneFormat":FORMAT,"saveborneSnapshot":intent.receipt.sha256}}))
                .map_err(|_|DriveError::InvalidInput)?;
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
            );
            let initial = match initial {
                Ok(response) if response.status == 200 => response,
                Ok(response)
                    if response.status == 409
                        || response.status == 429
                        || response.status >= 500 =>
                {
                    let existing = self
                        .optional_metadata(&intent.receipt.file_id, cancel)?
                        .ok_or(DriveError::PublicationUncertain)?;
                    return self.verify_snapshot_publication(intent, &existing, cancel, progress);
                }
                Err(DriveError::Unavailable) => {
                    let existing = self
                        .optional_metadata(&intent.receipt.file_id, cancel)?
                        .ok_or(DriveError::PublicationUncertain)?;
                    return self.verify_snapshot_publication(intent, &existing, cancel, progress);
                }
                Ok(response) => return Err(status(response)),
                Err(error) => return Err(error),
            };
            let session = session_url(
                single_header(&initial.headers, "location")?.ok_or(DriveError::InvalidResponse)?,
            )?;
            let mut next = intent.clone();
            next.session = Some(session);
            checkpoint(&next)?;
            *intent = next;
        }
        let session = intent.session.as_deref().ok_or(DriveError::InvalidInput)?;
        let completed = self.transfer_upload(&mut file, bytes, session, resume, cancel, progress);
        let completed = match completed {
            Ok(file) => file,
            Err(DriveError::SessionExpired) => {
                // Clear only the obsolete session. Never change the reserved ID.
                let mut next = intent.clone();
                next.session = None;
                checkpoint(&next)?;
                *intent = next;
                return Err(DriveError::SessionExpired);
            }
            Err(DriveError::Unavailable) => self
                .optional_metadata(&intent.receipt.file_id, cancel)?
                .ok_or(DriveError::PublicationUncertain)?,
            Err(error) => return Err(error),
        };
        self.verify_snapshot_publication(intent, &completed, cancel, progress)
    }
}
