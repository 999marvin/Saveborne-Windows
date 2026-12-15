//! Immutable, encrypted cloud revision metadata and conservative three-way plans.
//! This policy layer cannot write saves or delete blobs. Date fallback is bounded
//! to one authenticated head and actual save-modification evidence.
#[cfg(test)]
use crate::LocalSnapshot;
use crate::{CloudSyncRoute, DriveSnapshotReceipt, SnapshotGroup, SyncAction};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag, aead::AeadInPlace};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use zeroize::Zeroizing;

const LIMIT: usize = 1024 * 1024;
const NODES: usize = 2048;
const MAGIC: &[u8; 8] = b"SBCRV1!\0";
const HEADER: usize = 36;
// Legacy native manifests use this exact UTC format. Other formats remain
// readable but cannot provide automatic date evidence.
fn utc_seconds(text:&str)->Option<u64>{
    let b=text.as_bytes();if b.len()!=20 || b[4]!=b'-' || b[7]!=b'-' || b[10]!=b'T' || b[13]!=b':' || b[16]!=b':' || b[19]!=b'Z'{return None}
    let number=|a:usize,z:usize|text.get(a..z)?.parse::<u64>().ok();
    let(y,m,d,h,n,s)=(number(0,4)?,number(5,7)?,number(8,10)?,number(11,13)?,number(14,16)?,number(17,19)?);
    if !(1970..=2100).contains(&y) || !(1..=12).contains(&m) || h>23 || n>59 || s>59{return None}
    let leap=|v:u64|v%4==0 && (v%100!=0 || v%400==0);let months=[31,if leap(y){29}else{28},31,30,31,30,31,31,30,31,30,31];
    if d==0 || d>months[m as usize-1]{return None}let days=(1970..y).map(|v|if leap(v){366}else{365}).sum::<u64>()+months[..m as usize-1].iter().sum::<u64>()+d-1;Some(days*86400+h*3600+n*60+s)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudHistoryError {
    InvalidRevision,
    InvalidHistory,
    MissingParents,
    HistoryLimit,
    RollbackDetected,
    IdentityChanged,
    Authentication,
    LegacySnapshot,
    SnapshotMismatch,
    RequiredGroup,
    UnverifiedCompletion,
    ConflictingHeads,
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
fn text(s: &str, n: usize) -> bool {
    !s.is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
fn vault(route: &CloudSyncRoute) -> Result<String, CloudHistoryError> {
    if !route.valid() {
        return Err(CloudHistoryError::IdentityChanged);
    }
    let bytes = serde_json::to_vec(&(
        route.provider(),
        route.account_identity(),
        route.vault_identity(),
        route.key_context(),
    ))
    .map_err(|_| CloudHistoryError::InvalidHistory)?;
    let mut hash = Sha256::new();
    hash.update(b"saveborne-cloud-vault-v1\0");
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSnapshotReference {
    file: String,
    bytes: u64,
    sha256: String,
}
impl CloudSnapshotReference {
    pub fn file_identity(&self) -> &str {
        &self.file
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
    fn valid(&self) -> bool {
        text(&self.file, 1024)
            && (1..=crate::MAX_PACKAGE_SIZE + 16 * 1024 * 1024).contains(&self.bytes)
            && hex(&self.sha256, 64)
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    kind: String,
    signature: String,
    #[serde(default,skip_serializing_if="Option::is_none")]
    source_modified_unix:Option<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Body {
    schema: u32,
    vault: String,
    parents: BTreeSet<String>,
    device: String,
    created_at: String,
    snapshot: CloudSnapshotReference,
    targets: BTreeMap<String, Target>,
    required_groups: Vec<SnapshotGroup>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudRevision {
    id: String,
    body: Body,
}
impl CloudRevision {
    /// The targets/signatures come from the authenticated file held by one
    /// pinned reader, never plaintext record.json or mutable caller metadata.
    pub fn from_verified_snapshot(
        route: &CloudSyncRoute,
        receipt: &DriveSnapshotReceipt,
        encrypted: &std::path::Path,
        checksum: &std::path::Path,
        key: &[u8],
        parents: BTreeSet<String>,
        device: String,
    ) -> Result<Self, CloudHistoryError> {
        if !receipt.matches(route) {
            return Err(CloudHistoryError::SnapshotMismatch);
        }
        let _root = revision_root(route, key)?;
        let session = crate::preview::SnapshotSession::for_cloud(encrypted, checksum, key)
            .map_err(|_| CloudHistoryError::SnapshotMismatch)?;
        let digest: String = session
            .encrypted_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if receipt.sha256() != digest || receipt.bytes() != session.preview.info.encrypted_bytes {
            return Err(CloudHistoryError::SnapshotMismatch);
        }
        let mut targets = BTreeMap::new();
        for target in &session.preview.targets {
            if target.content_signature.is_empty() {
                return Err(CloudHistoryError::LegacySnapshot);
            }
            targets.insert(
                target.id.clone(),
                Target {
                    kind: target.kind.clone(),
                    signature: target.content_signature.clone(),
                    source_modified_unix:target.source_modified_unix,
                },
            );
        }
        let body = Body {
            schema: 1,
            vault: vault(route)?,
            parents,
            device,
            created_at: session.preview.created_at.clone(),
            snapshot: CloudSnapshotReference {
                file: receipt.file_id().into(),
                bytes: receipt.bytes(),
                sha256: receipt.sha256().into(),
            },
            targets,
            required_groups: session.preview.required_groups.clone(),
        };
        let revision = Self {
            id: body_id(&body)?,
            body,
        };
        revision.validate()?;
        Ok(revision)
    }
    // Synthetic policy fixture builder; production cannot construct a revision
    // from an unauthenticated LocalSnapshot/record.json.
    #[cfg(test)]
    pub(crate) fn from_snapshot(
        route: &CloudSyncRoute,
        receipt: &DriveSnapshotReceipt,
        snapshot: &LocalSnapshot,
        parents: BTreeSet<String>,
        device: String,
    ) -> Result<Self, CloudHistoryError> {
        if !receipt.matches(route)
            || receipt.bytes() != snapshot.encrypted_bytes
            || receipt.sha256() != snapshot.sha256
        {
            return Err(CloudHistoryError::SnapshotMismatch);
        }
        if snapshot.schema != 1
            || !matches!(snapshot.format_schema, 1 | 2)
            || snapshot.skipped_targets != 0
        {
            return Err(CloudHistoryError::SnapshotMismatch);
        }
        let mut targets = BTreeMap::new();
        for target in &snapshot.targets {
            if target.content_signature.is_empty() {
                return Err(CloudHistoryError::LegacySnapshot);
            }
            if targets
                .insert(
                    target.id.clone(),
                    Target {
                        kind: target.kind.clone(),
                        signature: target.content_signature.clone(),
                    source_modified_unix:None,
                    },
                )
                .is_some()
            {
                return Err(CloudHistoryError::InvalidRevision);
            }
        }
        let body = Body {
            schema: 1,
            vault: vault(route)?,
            parents,
            device,
            created_at: snapshot.created_at.clone(),
            snapshot: CloudSnapshotReference {
                file: receipt.file_id().into(),
                bytes: receipt.bytes(),
                sha256: receipt.sha256().into(),
            },
            targets,
            required_groups: snapshot.required_groups.clone(),
        };
        let revision = Self {
            id: body_id(&body)?,
            body,
        };
        revision.validate()?;
        Ok(revision)
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn parents(&self) -> &BTreeSet<String> {
        &self.body.parents
    }
    pub fn snapshot(&self) -> &CloudSnapshotReference {
        &self.body.snapshot
    }
    pub(crate) fn download_receipt(&self,route:&CloudSyncRoute)->Result<DriveSnapshotReceipt,CloudHistoryError>{
        self.validate()?;
        if self.body.vault!=vault(route)?{return Err(CloudHistoryError::IdentityChanged)}
        DriveSnapshotReceipt::for_reference(route,&self.body.snapshot).map_err(|_|CloudHistoryError::InvalidRevision)
    }
    pub(crate) fn verify_snapshot_session(
        &self,
        session: &crate::preview::SnapshotSession,
    ) -> Result<(), CloudHistoryError> {
        self.validate()?;
        let preview = &session.preview;
        let hash = session
            .encrypted_sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let groups = |groups: &[SnapshotGroup]| {
            groups
                .iter()
                .map(|g| {
                    (
                        g.kind.clone(),
                        g.targets.iter().cloned().collect::<BTreeSet<_>>(),
                    )
                })
                .collect::<BTreeSet<_>>()
        };
        if self.body.snapshot.sha256 != hash
            || self.body.snapshot.bytes != preview.info.encrypted_bytes
            || self.body.created_at != preview.created_at
            || self.body.targets.len() != preview.targets.len()
            || preview.targets.iter().any(|target| {
                self.body.targets.get(&target.id).is_none_or(|stored| {
                    stored.kind != target.kind || stored.signature != target.content_signature || stored.source_modified_unix!=target.source_modified_unix
                })
            })
            || self.body.required_groups.len() != preview.required_groups.len()
            || groups(&self.body.required_groups) != groups(&preview.required_groups)
        {
            return Err(CloudHistoryError::SnapshotMismatch);
        }
        Ok(())
    }
    fn validate(&self) -> Result<(), CloudHistoryError> {
        let body = &self.body;
        if body.schema != 1
            || !hex(&self.id, 64)
            || self.id != body_id(body)?
            || !hex(&body.vault, 64)
            || !hex(&body.device, 64)
            || !text(&body.created_at, 80)
            || !body.snapshot.valid()
            || body.parents.len() > 64
            || body.parents.iter().any(|id| !hex(id, 64) || id == &self.id)
            || body.targets.is_empty()
            || body.targets.len() > 5000
            || body.required_groups.len() > 2500
            || body.targets.iter().any(|(id, t)| {
                !text(id, 1024)
                    || !matches!(t.kind.as_str(), "FILE" | "DIR")
                    || !hex(&t.signature, 64)
            })
        {
            return Err(CloudHistoryError::InvalidRevision);
        }
        let mut members = BTreeSet::new();
        for group in &body.required_groups {
            if !text(&group.kind, 128)
                || group.targets.len() < 2
                || group.targets.len() > 5000
                || group
                    .targets
                    .iter()
                    .any(|id| !body.targets.contains_key(id) || !members.insert(id))
            {
                return Err(CloudHistoryError::InvalidRevision);
            }
        }
        Ok(())
    }
    pub fn encrypt(
        &self,
        route: &CloudSyncRoute,
        key: &[u8],
    ) -> Result<Vec<u8>, CloudHistoryError> {
        self.validate()?;
        if self.body.vault != vault(route)? {
            return Err(CloudHistoryError::IdentityChanged);
        }
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(MAGIC);
        getrandom::getrandom(&mut header[8..]).map_err(|_| CloudHistoryError::Authentication)?;
        let cipher = revision_cipher(route, key, &header[8..24])?;
        let mut bytes = Zeroizing::new(
            crate::native_json::json_bytes(self, LIMIT)
                .map_err(|_| CloudHistoryError::HistoryLimit)?,
        );
        if bytes.len() > LIMIT {
            return Err(CloudHistoryError::HistoryLimit);
        }
        let mut aad = header.to_vec();
        aad.extend_from_slice(self.body.vault.as_bytes());
        let tag = cipher
            .encrypt_in_place_detached(Nonce::from_slice(&header[24..]), &aad, &mut bytes)
            .map_err(|_| CloudHistoryError::Authentication)?;
        let mut output = header.to_vec();
        output.extend_from_slice(&bytes);
        output.extend_from_slice(&tag);
        Ok(output)
    }
    pub fn decrypt(
        bytes: &[u8],
        route: &CloudSyncRoute,
        key: &[u8],
    ) -> Result<Self, CloudHistoryError> {
        if bytes.len() < HEADER + 16 || bytes.len() > LIMIT + HEADER + 16 || &bytes[..8] != MAGIC {
            return Err(CloudHistoryError::Authentication);
        }
        let cipher = revision_cipher(route, key, &bytes[8..24])?;
        let identity = vault(route)?;
        let mut aad = bytes[..HEADER].to_vec();
        aad.extend_from_slice(identity.as_bytes());
        let mut plain = Zeroizing::new(bytes[HEADER..bytes.len() - 16].to_vec());
        cipher
            .decrypt_in_place_detached(
                Nonce::from_slice(&bytes[24..HEADER]),
                &aad,
                &mut plain,
                Tag::from_slice(&bytes[bytes.len() - 16..]),
            )
            .map_err(|_| CloudHistoryError::Authentication)?;
        let value = crate::configuration::strict_json::parse(&plain)
            .map_err(|_| CloudHistoryError::InvalidRevision)?;
        let revision: Self =
            serde_json::from_value(value).map_err(|_| CloudHistoryError::InvalidRevision)?;
        revision.validate()?;
        if revision.body.vault != identity {
            return Err(CloudHistoryError::IdentityChanged);
        }
        Ok(revision)
    }
}
fn body_id(body: &Body) -> Result<String, CloudHistoryError> {
    let bytes =
        crate::native_json::json_bytes(body, LIMIT).map_err(|_| CloudHistoryError::HistoryLimit)?;
    let mut hash = Sha256::new();
    hash.update(b"saveborne-cloud-revision-id-v1\0");
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}
fn revision_cipher(
    route: &CloudSyncRoute,
    key: &[u8],
    salt: &[u8],
) -> Result<ChaCha20Poly1305, CloudHistoryError> {
    let root = revision_root(route, key)?;
    let mut derived = Zeroizing::new([0u8; 32]);
    let mut info = b"saveborne-cloud-revision-encryption-v1\0".to_vec();
    info.extend_from_slice(vault(route)?.as_bytes());
    Hkdf::<Sha256>::new(Some(salt), root.as_ref())
        .expand(&info, derived.as_mut())
        .map_err(|_| CloudHistoryError::Authentication)?;
    Ok(ChaCha20Poly1305::new_from_slice(derived.as_ref())
        .map_err(|_| CloudHistoryError::Authentication)?)
}
fn revision_root(
    route: &CloudSyncRoute,
    key: &[u8],
) -> Result<Zeroizing<[u8; 32]>, CloudHistoryError> {
    let root = crate::normalize_key(key).map_err(|_| CloudHistoryError::Authentication)?;
    let mut fingerprint = Sha256::new();
    fingerprint.update(b"saveborne-key-context-v1\0");
    fingerprint.update(root.as_ref());
    if format!("{:x}", fingerprint.finalize()) != route.key_context() {
        return Err(CloudHistoryError::IdentityChanged);
    }
    Ok(root)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    heads: BTreeSet<String>,
    signature: String,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudHistory {
    schema: u32,
    vault: String,
    revisions: BTreeMap<String, CloudRevision>,
    baselines: BTreeMap<String, Baseline>,
}
pub struct CloudPlan {
    pub action: SyncAction,
    pub heads: BTreeSet<String>,
    pub source: Option<CloudSnapshotReference>,
}
#[derive(Serialize)]
pub struct CloudVaultGame {
    pub target_id:String,
    pub created_at:String,
    pub conflicting_versions:bool,
    pub version_count:usize,
    #[serde(skip_serializing_if="Option::is_none")]
    pub this_device:Option<bool>,
}
#[derive(Serialize)]
pub struct CloudReviewVersion {
    pub revision_id:String,
    pub created_at:String,
    pub encrypted_bytes:u64,
    pub current_branch:bool,
    pub this_device:bool,
}
#[derive(Serialize)]
pub struct CloudReviewVersions {
    pub target_id:String,
    pub offset:usize,
    pub total:usize,
    pub versions:Vec<CloudReviewVersion>,
    pub expected_heads:BTreeMap<String,BTreeSet<String>>,
}
#[derive(Serialize)]
pub struct CloudVaultOverview {
    pub backup_bytes:u64,
    pub snapshots:usize,
    pub games:Vec<CloudVaultGame>,
    pub devices:Vec<CloudVaultDevice>,
    pub device_count:usize,
}
#[derive(Serialize)]
pub struct CloudVaultDevice {
    pub identity:String,
    pub this_device:bool,
    pub snapshots:usize,
    pub last_recorded:Option<String>,
    pub game_count:usize,
}
impl CloudHistory {
    pub(crate) fn verified_at(&self, target: &crate::TargetPreview, head: &str) -> bool {
        self.baselines.get(&target.id).is_some_and(|base| {
            base.signature == target.content_signature && base.heads.len() == 1 && base.heads.contains(head)
                && self.target_heads(&target.id) == base.heads
        }) && self.revisions.get(head).and_then(|r| r.body.targets.get(&target.id)).is_some_and(|stored| {
            stored.kind == target.kind && stored.signature == target.content_signature
        })
    }

    /// An existing common point distinguishes a deliberate local deletion from
    /// a new installation's empty save directory. This is not restore authority.
    pub(crate) fn has_verified_target(&self, target: &str) -> bool {
        self.baselines.contains_key(target)
    }
    /// Called only after comparing the live save with refreshed Drive history.
    /// Equal bytes alone are insufficient when another device advanced a head.
    pub(crate) fn baseline_is_current(&self, target: &str, signature: &str) -> bool {
        self.baselines.get(target).is_some_and(|base| {
            base.signature == signature && !base.heads.is_empty() && base.heads == self.target_heads(target)
        })
    }

    /// Metadata from authenticated observed history, never a provider quota or
    /// proof that live saves are synchronized. Deduplicate shared snapshot blobs.
    pub fn vault_overview(&self)->Result<CloudVaultOverview,CloudHistoryError>{
        self.vault_overview_for_device(None)
    }
    pub(crate) fn vault_overview_for_device(&self,local:Option<&str>)->Result<CloudVaultOverview,CloudHistoryError>{
        self.validate()?;let mut files=BTreeMap::new();let mut targets=BTreeMap::<String,usize>::new();let mut devices = BTreeMap::new();
        #[derive(Default)]
        struct Publisher<'a> {
            files: BTreeSet<&'a str>,
            games: BTreeSet<&'a str>,
            latest: Option<&'a str>,
        }
        for node in self.revisions.values(){
            let reference=&node.body.snapshot;
            let value=(reference.bytes,reference.sha256.clone());
            if files.insert(reference.file.clone(),value.clone()).is_some_and(|old|old!=value){return Err(CloudHistoryError::InvalidHistory)}
            for id in node.body.targets.keys().filter(|id|!id.starts_with("saveborne-companion:")){
                *targets.entry(id.clone()).or_default()+=1;
            }
            let publisher = devices.entry(node.body.device.as_str()).or_insert_with(Publisher::default);
            publisher.files.insert(&reference.file);
            publisher.games.extend(node.body.targets.keys().filter(|id| !id.starts_with("saveborne-companion:")).map(String::as_str));
            // Recorded times are for display only. Never use them to select a head.
            let recorded = node.body.created_at.as_str();
            if utc_seconds(recorded).is_some() {
                publisher.latest = publisher.latest.max(Some(recorded));
            }
        }
        let backup_bytes=files.values().try_fold(0u64,|sum,(bytes,_)|sum.checked_add(*bytes)).ok_or(CloudHistoryError::HistoryLimit)?;
        let games=targets.into_iter().map(|(target_id,version_count)|{
            let heads=self.target_heads(&target_id);
            // Show provenance only for an unambiguous tip. A later device clock
            // cannot promote an ancestor or choose between competing branches.
            let tip=(heads.len()==1).then(||&self.revisions[heads.first().unwrap()].body);
            let created_at=tip.map(|body|body.created_at.clone()).unwrap_or_default();
            let this_device=tip.zip(local).map(|(body,id)|body.device==id);
            CloudVaultGame{target_id,created_at,conflicting_versions:heads.len()>1,version_count,this_device}
        }).collect();
        let device_count = devices.len();
        let devices = devices.into_iter().map(|(identity, publisher)| CloudVaultDevice {
            identity: identity.to_owned(), this_device: local==Some(identity), snapshots: publisher.files.len(),
            game_count: publisher.games.len(), last_recorded: publisher.latest.map(str::to_owned),
        }).collect();
        Ok(CloudVaultOverview{backup_bytes,snapshots:files.len(),games,devices,device_count})
    }
    pub fn new(route: &CloudSyncRoute) -> Result<Self, CloudHistoryError> {
        Ok(Self {
            schema: 1,
            vault: vault(route)?,
            revisions: BTreeMap::new(),
            baselines: BTreeMap::new(),
        })
    }
    pub(crate) fn belongs_to(&self, route: &CloudSyncRoute) -> bool {
        vault(route).is_ok_and(|v| v == self.vault)
    }
    pub fn revision_count(&self) -> usize {
        self.revisions.len()
    }
    pub fn revision(&self, id: &str) -> Option<&CloudRevision> {
        self.revisions.get(id)
    }
    pub fn frontier(&self) -> BTreeSet<String> {
        let mut heads: BTreeSet<_> = self.revisions.keys().cloned().collect();
        for revision in self.revisions.values() {
            for parent in &revision.body.parents {
                heads.remove(parent);
            }
        }
        heads
    }
    /// Supply the complete authenticated remote set, not one page or unverified
    /// Drive metadata. Missing a previously observed revision holds the operation.
    pub fn observe_remote(&mut self, remote: Vec<CloudRevision>) -> Result<(), CloudHistoryError> {
        if remote.len() > NODES {
            return Err(CloudHistoryError::HistoryLimit);
        }
        let mut next: BTreeMap<String, CloudRevision> = BTreeMap::new();
        let mut total = 0usize;
        for revision in remote {
            revision.validate()?;
            if revision.body.vault != self.vault {
                return Err(CloudHistoryError::IdentityChanged);
            }
            let id = revision.id.clone();
            let encoded = crate::native_json::json_bytes(&revision, LIMIT)
                .map_err(|_| CloudHistoryError::HistoryLimit)?;
            if let Some(old) = next.get(&id) {
                if crate::native_json::json_bytes(old, LIMIT)
                    .map_err(|_| CloudHistoryError::HistoryLimit)?
                    != encoded
                {
                    return Err(CloudHistoryError::InvalidHistory);
                }
            } else {
                total = total
                    .checked_add(encoded.len())
                    .filter(|&size| size <= LIMIT)
                    .ok_or(CloudHistoryError::HistoryLimit)?;
                next.insert(id, revision);
            }
        }
        if self.revisions.keys().any(|id| !next.contains_key(id)) {
            return Err(CloudHistoryError::RollbackDetected);
        }
        let candidate = Self {
            schema: self.schema,
            vault: self.vault.clone(),
            revisions: next,
            baselines: self.baselines.clone(),
        };
        candidate.validate()?;
        *self = candidate;
        Ok(())
    }
    pub fn validate(&self) -> Result<(), CloudHistoryError> {
        if self.schema != 1 || !hex(&self.vault, 64) {
            return Err(CloudHistoryError::InvalidHistory);
        }
        if self.revisions.len() > NODES
            || self.baselines.len() > 5000
            || crate::native_json::json_bytes(self, LIMIT).is_err()
        {
            return Err(CloudHistoryError::HistoryLimit);
        }
        let mut remaining: BTreeMap<String, usize> = BTreeMap::new();
        let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (id, revision) in &self.revisions {
            revision.validate()?;
            if revision.id != *id || revision.body.vault != self.vault {
                return Err(CloudHistoryError::InvalidHistory);
            }
            remaining.insert(id.clone(), revision.body.parents.len());
            for parent in &revision.body.parents {
                if !self.revisions.contains_key(parent) {
                    return Err(CloudHistoryError::MissingParents);
                }
                children.entry(parent).or_default().push(id);
            }
        }
        let mut ready: Vec<String> = remaining
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(id, _)| id.clone())
            .collect();
        let mut visited = 0;
        while let Some(id) = ready.pop() {
            visited += 1;
            for child in children.get(id.as_str()).into_iter().flatten() {
                let count = remaining
                    .get_mut(*child)
                    .ok_or(CloudHistoryError::InvalidHistory)?;
                *count -= 1;
                if *count == 0 {
                    ready.push((*child).to_owned());
                }
            }
        }
        if visited != self.revisions.len() {
            return Err(CloudHistoryError::InvalidHistory);
        }
        for (id, base) in &self.baselines {
            if !text(id, 1024)
                || !hex(&base.signature, 64)
                || base.heads.is_empty()
                || base.heads.len() > NODES
                || base.heads.iter().any(|head| {
                    self.revisions
                        .get(head)
                        .and_then(|r| r.body.targets.get(id))
                        .is_none_or(|t| t.signature != base.signature)
                })
            {
                return Err(CloudHistoryError::InvalidHistory);
            }
        }
        Ok(())
    }
    fn ancestors(&self, starts: impl IntoIterator<Item = String>) -> BTreeSet<String> {
        let mut pending: Vec<_> = starts.into_iter().collect();
        let mut visited = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            if let Some(revision) = self.revisions.get(&id) {
                pending.extend(revision.body.parents.iter().cloned());
            }
        }
        visited
    }
    pub(crate) fn target_heads(&self, target: &str) -> BTreeSet<String> {
        let mut heads: BTreeSet<_> = self
            .revisions
            .iter()
            .filter(|(_, r)| r.body.targets.contains_key(target))
            .map(|(id, _)| id.clone())
            .collect();
        let parents = self
            .revisions
            .values()
            .filter(|r| r.body.targets.contains_key(target))
            .flat_map(|r| r.body.parents.iter().cloned());
        for parent in self.ancestors(parents) {
            heads.remove(&parent);
        }
        heads
    }
    /// Downloading retains the entire snapshot, including required groups. The
    /// restore planner still validates destinations and complete group selection.
    /// Explicit review only: selecting a revision never changes its heads or
    /// a sync baseline. The caller must freshly authenticate remote history and
    /// verify the downloaded snapshot against this complete revision afterward.
    pub(crate) fn revision_for_review(&self,target:&str,id:&str)->Result<CloudRevision,CloudHistoryError>{
        self.validate()?;
        if !text(target,1024) || !hex(id,64){return Err(CloudHistoryError::InvalidHistory)}
        self.revisions.get(id).filter(|node|node.body.targets.contains_key(target)).cloned().ok_or(CloudHistoryError::InvalidRevision)
    }
    /// Display only. Count known revisions once per scan without fetching Drive,
    /// picking a winner, or treating a channel as an exact disc match.
    pub(crate) fn annotate_library_versions(&self, rows: &mut [serde_json::Value]) {
        let mut counts = BTreeMap::<&str, usize>::new();
        for revision in self.revisions.values() {
            for id in revision.body.targets.keys() {
                *counts.entry(id.as_str()).or_default() += 1;
            }
        }
        for row in rows {
            let Some(id) = row["id"].as_str() else { continue; };
            if let Some(count) = counts.get(id) {
                row["cached_cloud_versions"] = serde_json::json!(count);
            } else if row["save_available"] == false && row["emulator"] == "Dolphin"
                && id.starts_with("dolphin-wii:00010000")
                && row["title_id"].as_str().and_then(|disc|
                    crate::launch_discovery::identity::wii_save_target(disc, Some("wii"))).as_deref() == Some(id)
                && counts.contains_key(id.replacen("00010000", "00010004", 1).as_str())
            {
                row["possible_cloud_channel"] = serde_json::json!(true);
            }
        }
    }

    /// A disc and its installed channel can share the region-specific title
    /// word. This is a review candidate only, never restore or sync authority.
    pub(crate) fn versions_for_library(
        &self, target: &str, disc: Option<&str>, offset: usize, local: Option<&str>,
    ) -> Result<CloudReviewVersions, CloudHistoryError> {
        let direct = self.versions_for_review(target, offset, local)?;
        if direct.total == 0 && offset == 0 {
            if let Some(id) = disc.and_then(|id| crate::launch_discovery::identity::wii_save_target(id, Some("wii")))
                .filter(|id| id == target)
            {
                let channel = id.replacen("dolphin-wii:00010000", "dolphin-wii:00010004", 1);
                if !self.target_heads(&channel).is_empty() {
                    return self.versions_for_review(&channel, 0, local);
                }
            }
        }
        Ok(direct)
    }
    pub(crate) fn versions_for_review(&self,target:&str,offset:usize,local:Option<&str>)->Result<CloudReviewVersions,CloudHistoryError>{
        self.validate()?;
        if !text(target,1024){return Err(CloudHistoryError::InvalidHistory)}
        let heads=self.target_heads(target);
        let mut nodes=self.revisions.values().filter(|node|node.body.targets.contains_key(target)).collect::<Vec<_>>();
        // Presentation order only. A recorded timestamp never selects a winner.
        nodes.sort_by(|a,b|heads.contains(&b.id).cmp(&heads.contains(&a.id)).then_with(||b.body.created_at.cmp(&a.body.created_at)).then_with(||a.id.cmp(&b.id)));
        let total=nodes.len();if offset>total{return Err(CloudHistoryError::InvalidHistory)}
        let versions=nodes.into_iter().skip(offset).take(32).map(|node|CloudReviewVersion{revision_id:node.id.clone(),created_at:node.body.created_at.clone(),encrypted_bytes:node.body.snapshot.bytes,current_branch:heads.contains(&node.id),this_device:local==Some(node.body.device.as_str())}).collect();
        let mut members=BTreeSet::from([target.to_owned()]);
        for id in &heads{for group in &self.revisions[id].body.required_groups{if group.targets.iter().any(|id|id==target){members.extend(group.targets.iter().cloned());}}}
        let expected_heads=if members.len()<=128{members.into_iter().map(|id|{let heads=self.target_heads(&id);(id,heads)}).collect::<BTreeMap<_,_>>()}else{BTreeMap::new()};
        let expected_heads=if expected_heads.values().any(|set|set.len()>64){BTreeMap::new()}else{expected_heads};
        Ok(CloudReviewVersions{target_id:target.into(),offset,total,versions,expected_heads})
    }
    /// Automatic download still requires an unambiguous head. Explicit review
    /// must never silently turn this path into automatic conflict resolution.
    pub(crate) fn download_candidate(&self,target:&str)->Result<Option<CloudRevision>,CloudHistoryError>{
        self.validate()?;
        if !text(target,1024){return Err(CloudHistoryError::InvalidHistory)}
        let heads=self.target_heads(target);
        if heads.len()>1{return Err(CloudHistoryError::ConflictingHeads)}
        Ok(heads.first().and_then(|id|self.revisions.get(id)).cloned())
    }
    pub fn plan(&self, target: &str, local: Option<&str>) -> Result<CloudPlan, CloudHistoryError> {
        self.validate()?;
        if !text(target, 1024) || local.is_some_and(|s| !hex(s, 64)) {
            return Err(CloudHistoryError::InvalidHistory);
        }
        // Paired/Mii/profile compatibility still requires the dedicated preflight.
        if self.revisions.values().any(|r| {
            r.body
                .required_groups
                .iter()
                .any(|g| g.targets.iter().any(|id| id == target))
        }) {
            return Err(CloudHistoryError::RequiredGroup);
        }
        Ok(self.plan_target(target, local))
    }
    pub(crate) fn matches_earlier_backup(&self, heads: &BTreeSet<String>, targets: &[&crate::TargetPreview]) -> bool {
        !heads.is_empty() && !targets.is_empty() && self.revisions.iter().any(|(id, revision)| {
            !heads.contains(id) && targets.iter().all(|target| {
                revision.body.targets.get(&target.id).is_some_and(|past| {
                    past.kind == target.kind && past.signature == target.content_signature
                })
            })
        })
    }

    /// Explicit newest-save policy for an otherwise unbased conflict. Snapshot
    /// creation is only an upper bound for legacy remote data, never its age.
    pub(crate) fn resolve_save_dates(&self,mut plan:CloudPlan,targets:&[&crate::TargetPreview])->CloudPlan{
        // Resolve direction first. An older copy on a second device must
        // still be able to receive newer progress from the vault.
        plan = self.resolve_unbased_dates(plan, targets);
        // Restoring an old backup can give its files fresh timestamps. Even
        // when Drive still matches the baseline, do not silently publish an
        // exact rollback. Compare the entire save against ONE earlier revision
        // so unchanged companion files do not block genuine new progress.
        if plan.action == SyncAction::Send
            && self.matches_earlier_backup(&plan.heads, targets)
        {
            plan.action = SyncAction::Conflict;
            plan.source = None;
        }
        plan
    }

    fn resolve_unbased_dates(&self, mut plan: CloudPlan, targets: &[&crate::TargetPreview]) -> CloudPlan {
        if plan.action!=SyncAction::Conflict || plan.heads.len()!=1 || targets.is_empty(){return plan}
        let Some(node)=plan.heads.first().and_then(|id|self.revisions.get(id))else{return plan};
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d|d.as_secs()).unwrap_or(0);
        let valid=|stamp:u64|stamp>0 && stamp<=now.saturating_add(120);
        let mut direction=None;
        for target in targets{
            let Some(remote)=node.body.targets.get(&target.id)else{return plan};
            if remote.kind!=target.kind{return plan}
            if remote.signature==target.content_signature{continue}
            let Some(local)=target.source_modified_unix.filter(|v|valid(*v))else{return plan};
            let next=if let Some(other)=remote.source_modified_unix{
                if !valid(other){return plan}
                if local>other.saturating_add(120){SyncAction::Send}else if other>local.saturating_add(120){SyncAction::Receive}else{return plan}
            }else{
                let Some(upper)=utc_seconds(&node.body.created_at).filter(|v|valid(*v))else{return plan};
                if local>upper.saturating_add(120){SyncAction::Send}else{return plan}
            };
            // A copied directory can give every member the same timestamp.
            // Never use that timestamp to discard a one-sided change proven
            // by the last verified sync of this member of a paired save.
            if let Some(base) = self.baselines.get(&target.id) {
                if (next == SyncAction::Send && base.signature == target.content_signature)
                    || (next == SyncAction::Receive && base.signature == remote.signature)
                {
                    return plan;
                }
            }
            if direction.is_some_and(|previous|previous!=next){return plan}direction=Some(next);
        }
        if let Some(action)=direction{plan.action=action;plan.source=if action==SyncAction::Receive{Some(node.body.snapshot.clone())}else{None};}plan
    }
    // Caller has validated history, target and signatures and enforced either
    // the single-target exclusion or the complete required-group contract.
    fn plan_target(&self, target: &str, local: Option<&str>) -> CloudPlan {
        let heads = self.target_heads(target);
        let signatures: BTreeSet<_> = heads
            .iter()
            .map(|id| self.revisions[id].body.targets[target].signature.as_str())
            .collect();
        let remote = signatures.first().copied();
        let base = self.baselines.get(target).map(|b| b.signature.as_str());
        let action = if signatures.len() > 1 {
            SyncAction::Conflict
        } else {
            match (local, remote) {
                (None, None) => SyncAction::NoSave,
                (Some(_), None) => SyncAction::Send,
                (None, Some(_)) => SyncAction::Receive,
                (Some(l), Some(r)) if l == r => SyncAction::Identical,
                (Some(l), Some(r)) if Some(r) == base && Some(l) != base => SyncAction::Send,
                (Some(l), Some(r)) if Some(l) == base && Some(r) != base => SyncAction::Receive,
                _ => SyncAction::Conflict,
            }
        };
        let source = if matches!(action, SyncAction::Receive | SyncAction::Identical) {
            heads
                .first()
                .map(|id| self.revisions[id].body.snapshot.clone())
        } else {
            None
        };
        CloudPlan {
            action,
            heads,
            source,
        }
    }
    /// Plan a complete authenticated group as one state vector. This is ancestry
    /// policy only: receiving still needs the game's compatibility/process and
    /// transactional-restore preflight. It never writes saves or advances baselines.
    pub fn plan_group(
        &self,
        group: &SnapshotGroup,
        local: Option<&BTreeMap<String, String>>,
    ) -> Result<CloudPlan, CloudHistoryError> {
        self.validate()?;
        let members = Self::group_members(group)?;
        if local.is_some_and(|values| {
            values.len() != members.len()
                || values
                    .iter()
                    .any(|(id, signature)| !members.contains(id) || !hex(signature, 64))
        }) {
            return Err(CloudHistoryError::RequiredGroup);
        }
        // A changed/overlapping grouping needs an explicit compatibility migration;
        // it must not be reinterpreted as independent saves by this planner.
        if self
            .revisions
            .values()
            .flat_map(|node| &node.body.required_groups)
            .any(|known| {
                known.targets.iter().any(|id| members.contains(id))
                    && (known.kind != group.kind
                        || known.targets.iter().cloned().collect::<BTreeSet<_>>() != members)
            })
        {
            return Err(CloudHistoryError::RequiredGroup);
        }
        let mut common: Option<BTreeSet<String>> = None;
        let mut union = BTreeSet::new();
        let mut plans = Vec::new();
        let mut coherent = true;
        for id in &members {
            let plan = self.plan_target(id, local.and_then(|m| m.get(id)).map(String::as_str));
            union.extend(plan.heads.iter().cloned());
            if common.as_ref().is_some_and(|heads| heads != &plan.heads) {
                coherent = false;
            } else if common.is_none() {
                common = Some(plan.heads.clone());
            }
            plans.push(plan);
        }
        if !coherent {
            return Ok(CloudPlan {
                action: SyncAction::Conflict,
                heads: union,
                source: None,
            });
        }
        let heads = common.unwrap_or_default();
        // Every current head must contain this same complete group. Old ungrouped
        // metadata is readable but cannot authorize a paired receive/publication.
        if heads.iter().any(|id| {
            !self.revisions[id].body.required_groups.iter().any(|known| {
                known.kind == group.kind
                    && known.targets.iter().cloned().collect::<BTreeSet<_>>() == members
            })
        }) {
            return Err(CloudHistoryError::RequiredGroup);
        }
        let sends = plans.iter().any(|p| p.action == SyncAction::Send);
        let receives = plans.iter().any(|p| p.action == SyncAction::Receive);
        let action = if plans.iter().any(|p| p.action == SyncAction::Conflict) || sends && receives
        {
            SyncAction::Conflict
        } else if sends {
            SyncAction::Send
        } else if receives {
            SyncAction::Receive
        } else if plans.iter().all(|p| p.action == SyncAction::Identical) {
            SyncAction::Identical
        } else {
            SyncAction::NoSave
        };
        let source = if matches!(action, SyncAction::Receive | SyncAction::Identical) {
            heads
                .first()
                .map(|id| self.revisions[id].body.snapshot.clone())
        } else {
            None
        };
        Ok(CloudPlan {
            action,
            heads,
            source,
        })
    }
    fn group_members(group: &SnapshotGroup) -> Result<BTreeSet<String>, CloudHistoryError> {
        if !text(&group.kind, 128)
            || !(2..=5000).contains(&group.targets.len())
            || group.targets.iter().any(|id| !text(id, 1024))
        {
            return Err(CloudHistoryError::RequiredGroup);
        }
        let members = group.targets.iter().cloned().collect::<BTreeSet<_>>();
        if members.len() != group.targets.len() {
            return Err(CloudHistoryError::RequiredGroup);
        }
        Ok(members)
    }
    /// All member signatures on both verified sides and the complete current
    /// head set must match before any group baseline changes. Partial receipts
    /// cannot acknowledge one half. Persistence remains the protected host's CAS.
    pub fn record_group_verified(
        &mut self,
        group: &SnapshotGroup,
        expected_heads: &BTreeSet<String>,
        expected: &BTreeMap<String, String>,
        source: &BTreeMap<String, String>,
        destination: &BTreeMap<String, String>,
    ) -> Result<(), CloudHistoryError> {
        if expected != source || expected != destination {
            return Err(CloudHistoryError::UnverifiedCompletion);
        }
        let plan = self.plan_group(group, Some(expected))?;
        if plan.action != SyncAction::Identical
            || plan.heads.is_empty()
            || &plan.heads != expected_heads
        {
            return Err(CloudHistoryError::UnverifiedCompletion);
        }
        let mut next = self.clone();
        for (id, signature) in expected {
            next.baselines.insert(
                id.clone(),
                Baseline {
                    heads: plan.heads.clone(),
                    signature: signature.clone(),
                },
            );
        }
        next.validate()?;
        *self = next;
        Ok(())
    }
    /// Both sides' verified content and the observed remote heads must still equal
    /// the expected observation. A partial upload or stale comparison cannot ack.
    pub fn record_verified(
        &mut self,
        target: &str,
        expected_heads: &BTreeSet<String>,
        expected: &str,
        source: &str,
        destination: &str,
    ) -> Result<(), CloudHistoryError> {
        if !hex(expected, 64) || expected != source || expected != destination {
            return Err(CloudHistoryError::UnverifiedCompletion);
        }
        let plan = self.plan(target, Some(expected))?;
        if plan.action != SyncAction::Identical
            || plan.heads.is_empty()
            || plan.heads != *expected_heads
        {
            return Err(CloudHistoryError::UnverifiedCompletion);
        }
        if !self.baselines.contains_key(target) && self.baselines.len() >= 5000 {
            return Err(CloudHistoryError::HistoryLimit);
        }
        let mut next = self.clone();
        next.baselines.insert(
            target.into(),
            Baseline {
                heads: plan.heads,
                signature: expected.into(),
            },
        );
        next.validate()?;
        *self = next;
        Ok(())
    }
    pub(crate) fn succeeds(&self, previous: &Self) -> bool {
        if self.vault != previous.vault
            || previous
                .revisions
                .keys()
                .any(|id| !self.revisions.contains_key(id))
        {
            return false;
        }
        previous.baselines.iter().all(|(id, old)| {
            self.baselines.get(id).is_some_and(|new| {
                let ancestors = self.ancestors(new.heads.iter().cloned());
                old.heads.iter().all(|head| ancestors.contains(head))
            })
        })
    }
}

#[cfg(test)]
mod group_tests;
#[cfg(test)]
mod tests;
