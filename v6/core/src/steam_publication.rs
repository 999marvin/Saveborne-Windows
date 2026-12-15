//! Recoverable publication coordinator. The Windows application supplies checked
//! native filesystem transactions; other hosts must implement the same contract.
use crate::{
    ConfigurationError, ConfigurationStore, SaveborneConfiguration, SteamAccountInstance,
    SteamShortcutError, SteamShortcutOwnership, SteamShortcutSpec, plan_remove_steam_shortcut,
    plan_steam_shortcut,
};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit, Payload},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::{Zeroize, Zeroizing};
const MAX_FILE: usize = 8 * 1024 * 1024;
const MAX_INTENT: usize = 24 * 1024 * 1024;
const MAGIC: &[u8; 8] = b"SBSPJ1\0\0";
pub enum SteamPublicationAction {
    Upsert { title: String, wrapper: PathBuf },
    Remove,
}
pub struct SteamPublicationRequest {
    pub icon:Option<PathBuf>,
    pub account_id: String,
    pub binding_id: String,
    pub action: SteamPublicationAction,
}
#[derive(Debug)]
pub enum SteamPublicationError {
    Configuration(ConfigurationError),
    Plan(SteamShortcutError),
    Cancelled,
    Busy,
    Host,
    Changed,
    Journal,
    Authentication,
    InvalidJob,
    Uncertain { job_id: String },
    Finalization { job_id: String },
}
impl From<ConfigurationError> for SteamPublicationError {
    fn from(e: ConfigurationError) -> Self {
        Self::Configuration(e)
    }
}
impl From<SteamShortcutError> for SteamPublicationError {
    fn from(e: SteamShortcutError) -> Self {
        Self::Plan(e)
    }
}
// Bytes can contain private arguments from unrelated Steam entries. Never log.
pub struct SteamFileImage {
    identity: String,
    bytes: Option<Zeroizing<Vec<u8>>>,
}
impl SteamFileImage {
    pub fn new(identity: String, bytes: Option<Vec<u8>>) -> Result<Self, SteamPublicationError> {
        if !hex(&identity, 64) || bytes.as_ref().is_some_and(|b| b.len() > MAX_FILE) {
            return Err(SteamPublicationError::Host);
        }
        Ok(Self {
            identity,
            bytes: bytes.map(Zeroizing::new),
        })
    }
    fn bytes(&self) -> Option<&[u8]> {
        self.bytes.as_deref().map(Vec::as_slice)
    }
}
pub trait SteamPublicationHost {
    /// Complete process proof for this installation, not only one process name.
    fn ensure_closed(&mut self, account: &SteamAccountInstance) -> Result<(), ()>;
    /// Coherent read under checked native identity/parent handles. Missing files
    /// have a parent-bound identity. Account metadata alone is not write authority.
    fn inspect(&mut self, account: &SteamAccountInstance) -> Result<SteamFileImage, ()>;
    /// Recover only a missing target from this job's retained original, with
    /// authenticated expected bytes. Existing/foreign destinations stay untouched.
    fn recover_missing(&mut self, _account:&SteamAccountInstance, _job:&str, _before:Option<&[u8]>)->Result<(),()>{Ok(())}
    /// Conditional retained-file transaction. Pin parents/file, recheck closed
    /// Steam and publish only if BOTH identity and full bytes still match.
    /// The authenticated intent must already be durable. A host may expose a
    /// missing-name interval only with no-replace publication and recover_missing.
    /// Never truncate in place, overwrite unknown files, delete originals, or
    /// return while an asynchronous write may still be active. Err is uncertain.
    fn publish_if_unchanged(
        &mut self,
        account: &SteamAccountInstance,
        expected_identity: &str,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), ()>;
}
pub struct PublishedSteamShortcut {
    pub job_id: String,
    pub app_id: u32,
    pub removed: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Prepared,
    Publishing,
    Completed,
    Abandoned,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PublicationRecord {
    id: String,
    account: String,
    binding: String,
    intent_sha256: String,
    phase: Phase,
}
impl PublicationRecord {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn validate(&self) -> Result<(), ConfigurationError> {
        if !hex(&self.id, 32)
            || !crate::steam_accounts::instance_id_valid(&self.account)
            || !crate::launch_bindings::binding_id(&self.binding)
            || !hex(&self.intent_sha256, 64)
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(())
    }
    pub(crate) fn conflicts(&self, next: &Self) -> bool {
        self.account == next.account && self.binding == next.binding && self.active()
    }
    fn active(&self) -> bool {
        matches!(self.phase, Phase::Prepared | Phase::Publishing)
    }
    pub(crate) fn check_transition(&self, old: &Self) -> Result<(), ConfigurationError> {
        if self.id != old.id
            || self.account != old.account
            || self.binding != old.binding
            || self.intent_sha256 != old.intent_sha256
            || matches!(old.phase, Phase::Completed | Phase::Abandoned) && self.phase != old.phase
            || old.phase == Phase::Publishing
                && matches!(self.phase, Phase::Prepared | Phase::Abandoned)
        {
            return Err(ConfigurationError::Changed);
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    schema: u32,
    id: String,
    account: String,
    binding: String,
    binding_fingerprint: String,
    source_identity: String,
    before: Option<String>,
    after: String,
    previous: Option<SteamShortcutOwnership>,
    receipt: Option<SteamShortcutOwnership>,
    app_id: u32,
    removed: bool,
}
impl Drop for Intent {
    fn drop(&mut self) {
        self.before.zeroize();
        self.after.zeroize();
        self.source_identity.zeroize();
    }
}
fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|c| c.is_ascii_hexdigit())
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn cancelled(cancel: &AtomicBool) -> Result<(), SteamPublicationError> {
    if cancel.load(Ordering::Relaxed) {
        Err(SteamPublicationError::Cancelled)
    } else {
        Ok(())
    }
}
fn cipher(key: &[u8]) -> Result<XChaCha20Poly1305, SteamPublicationError> {
    let master = crate::normalize_key(key).map_err(|_| SteamPublicationError::Authentication)?;
    let mut derived = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, master.as_ref())
        .expand(b"saveborne-steam-publication-journal-v1", derived.as_mut())
        .map_err(|_| SteamPublicationError::Authentication)?;
    Ok(XChaCha20Poly1305::new_from_slice(derived.as_ref())
        .map_err(|_| SteamPublicationError::Authentication)?)
}
fn aad(id: &str) -> Vec<u8> {
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(id.as_bytes());
    bytes
}
fn journal_path(parent: &Path, id: &str) -> Result<PathBuf, SteamPublicationError> {
    if !hex(id, 32) {
        return Err(SteamPublicationError::InvalidJob);
    }
    Ok(parent
        .join("Steam-publication-jobs")
        .join(format!("{id}.enc")))
}
fn write_intent(
    parent: &Path,
    key: &[u8],
    intent: &Intent,
) -> Result<String, SteamPublicationError> {
    let directory = parent.join("Steam-publication-jobs");
    match crate::discovery_fs::checked_metadata(&directory)
        .map_err(|_| SteamPublicationError::Journal)?
    {
        None => crate::snapshot::private_directory(&directory, false)
            .map_err(|_| SteamPublicationError::Journal)?,
        Some(m) if m.is_dir() => {}
        _ => return Err(SteamPublicationError::Journal),
    }
    let plain =
        Zeroizing::new(serde_json::to_vec(intent).map_err(|_| SteamPublicationError::Journal)?);
    if plain.len() > MAX_INTENT {
        return Err(SteamPublicationError::Journal);
    }
    let mut nonce = [0u8; 24];
    getrandom::getrandom(&mut nonce).map_err(|_| SteamPublicationError::Journal)?;
    let encrypted = cipher(key)?
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &plain,
                aad: &aad(&intent.id),
            },
        )
        .map_err(|_| SteamPublicationError::Journal)?;
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&nonce);
    bytes.extend_from_slice(&encrypted);
    let path = journal_path(parent, &intent.id)?;
    let mut file =
        crate::snapshot::create_file(&path).map_err(|_| SteamPublicationError::Journal)?;
    file.write_all(&bytes)
        .map_err(|_| SteamPublicationError::Journal)?;
    file.sync_all()
        .map_err(|_| SteamPublicationError::Journal)?;
    drop(file);
    #[cfg(unix)]
    std::fs::File::open(&directory)
        .and_then(|f| f.sync_all())
        .map_err(|_| SteamPublicationError::Journal)?;
    let mut read = Vec::new();
    crate::snapshot_source::open_source(&path)
        .map_err(|_| SteamPublicationError::Journal)?
        .take((MAX_INTENT + 49) as u64)
        .read_to_end(&mut read)
        .map_err(|_| SteamPublicationError::Journal)?;
    if read != bytes {
        return Err(SteamPublicationError::Journal);
    }
    Ok(digest(&bytes))
}
fn read_intent(
    parent: &Path,
    key: &[u8],
    record: &PublicationRecord,
) -> Result<Intent, SteamPublicationError> {
    record.validate()?;
    let mut bytes = Vec::new();
    crate::snapshot_source::open_source(&journal_path(parent, &record.id)?)
        .map_err(|_| SteamPublicationError::Journal)?
        .take((MAX_INTENT + 49) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| SteamPublicationError::Journal)?;
    if bytes.len() < 48
        || bytes.len() > MAX_INTENT + 48
        || &bytes[..8] != MAGIC
        || digest(&bytes) != record.intent_sha256
    {
        return Err(SteamPublicationError::Authentication);
    }
    let plain = Zeroizing::new(
        cipher(key)?
            .decrypt(
                XNonce::from_slice(&bytes[8..32]),
                Payload {
                    msg: &bytes[32..],
                    aad: &aad(&record.id),
                },
            )
            .map_err(|_| SteamPublicationError::Authentication)?,
    );
    let intent: Intent =
        serde_json::from_slice(&plain).map_err(|_| SteamPublicationError::InvalidJob)?;
    if intent.schema != 1
        || intent.id != record.id
        || intent.account != record.account
        || intent.binding != record.binding
        || !hex(&intent.binding_fingerprint, 64)
        || !hex(&intent.source_identity, 64)
        || intent.removed != intent.receipt.is_none()
        || intent.removed && intent.previous.is_none()
        || intent
            .previous
            .as_ref()
            .into_iter()
            .chain(intent.receipt.iter())
            .any(|r| !r.valid() || r.account() != intent.account || r.binding() != intent.binding)
    {
        return Err(SteamPublicationError::InvalidJob);
    }
    Ok(intent)
}
fn binding_fingerprint(
    config: &SaveborneConfiguration,
    id: &str,
) -> Result<String, SteamPublicationError> {
    let binding = config
        .launch_binding(id)?
        .ok_or(SteamPublicationError::InvalidJob)?;
    if !binding.enabled() {
        return Err(SteamPublicationError::Changed);
    }
    binding
        .fingerprint()
        .map_err(|_| SteamPublicationError::Changed)
}
/// Stage an authenticated encrypted original+replacement before any Steam write.
/// Native host must pin the existing profile/journal ancestors for this operation.
pub fn prepare_steam_publication(
    parent: &Path,
    key: &[u8],
    request: SteamPublicationRequest,
    host: &mut dyn SteamPublicationHost,
    cancel: &AtomicBool,
) -> Result<String, SteamPublicationError> {
    cancelled(cancel)?;
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let account = config
        .steam_account_instance(&request.account_id)?
        .ok_or(SteamPublicationError::InvalidJob)?;
    let fingerprint = binding_fingerprint(&config, &request.binding_id)?;
    if config.steam_publications()?.values().any(|job| {
        job.account == request.account_id && job.binding == request.binding_id && job.active()
    }) {
        return Err(SteamPublicationError::Busy);
    }
    host.ensure_closed(&account)
        .map_err(|_| SteamPublicationError::Host)?;
    let image = host
        .inspect(&account)
        .map_err(|_| SteamPublicationError::Host)?;
    let previous = config.steam_shortcut_ownership(&request.account_id, &request.binding_id)?;
    let removed = matches!(&request.action, SteamPublicationAction::Remove);
    let mut plan = match request.action {
        SteamPublicationAction::Upsert { title, wrapper } => plan_steam_shortcut(
            image.bytes(),
            &SteamShortcutSpec {
                account: request.account_id.clone(),
                binding: request.binding_id.clone(),
                title,
                wrapper,
            },
            previous.as_ref(),
        )?,
        SteamPublicationAction::Remove => plan_remove_steam_shortcut(
            image.bytes().ok_or(SteamPublicationError::Changed)?,
            &request.account_id,
            previous
                .as_ref()
                .ok_or(SteamShortcutError::OwnershipRequired)?,
        )?,
    };
    if let Some(icon)=&request.icon{if !removed{plan=plan.with_icon(icon)?;}}
    let mut random = [0u8; 16];
    getrandom::getrandom(&mut random).map_err(|_| SteamPublicationError::Journal)?;
    let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let intent = Intent {
        schema: 1,
        id: id.clone(),
        account: request.account_id.clone(),
        binding: request.binding_id.clone(),
        binding_fingerprint: fingerprint,
        source_identity: image.identity.clone(),
        before: image.bytes().map(|b| B64.encode(b)),
        after: B64.encode(plan.bytes()),
        previous,
        receipt: plan.receipt().cloned(),
        app_id: plan.app_id(),
        removed,
    };
    cancelled(cancel)?;
    let hash = write_intent(parent, key, &intent)?;
    let record = PublicationRecord {
        id: id.clone(),
        account: request.account_id,
        binding: request.binding_id,
        intent_sha256: hash,
        phase: Phase::Prepared,
    };
    read_intent(parent, key, &record)?;
    cancelled(cancel)?;
    config.store_steam_publication(&record)?;
    store.save(&config, key, Some(&revision))?;
    Ok(id)
}
/// Execute/reconcile one protected job. Unknown outcomes retain the intent and
/// never retry a write without observing the current file first.
pub fn execute_steam_publication(
    parent: &Path,
    key: &[u8],
    id: &str,
    host: &mut dyn SteamPublicationHost,
    cancel: &AtomicBool,
) -> Result<PublishedSteamShortcut, SteamPublicationError> {
    cancelled(cancel)?;
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, mut revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut record = config
        .steam_publications()?
        .get(id)
        .cloned()
        .ok_or(SteamPublicationError::InvalidJob)?;
    if record.phase == Phase::Abandoned {
        return Err(SteamPublicationError::InvalidJob);
    }
    let intent = read_intent(parent, key, &record)?;
    if binding_fingerprint(&config, &record.binding)? != intent.binding_fingerprint {
        return Err(SteamPublicationError::Changed);
    }
    let account = config
        .steam_account_instance(&record.account)?
        .ok_or(SteamPublicationError::Changed)?;
    let current_receipt = config.steam_shortcut_ownership(&record.account, &record.binding)?;
    if current_receipt
        != if record.phase == Phase::Completed {
            intent.receipt.clone()
        } else {
            intent.previous.clone()
        }
    {
        return Err(SteamPublicationError::Changed);
    }
    let before = intent
        .before
        .as_ref()
        .map(|s| B64.decode(s).map(Zeroizing::new))
        .transpose()
        .map_err(|_| SteamPublicationError::InvalidJob)?;
    let after = Zeroizing::new(
        B64.decode(&intent.after)
            .map_err(|_| SteamPublicationError::InvalidJob)?,
    );
    if before.as_ref().is_some_and(|b| b.len() > MAX_FILE) || after.len() > MAX_FILE {
        return Err(SteamPublicationError::InvalidJob);
    }
    host.ensure_closed(&account)
        .map_err(|_| SteamPublicationError::Host)?;
    host.recover_missing(&account,id,before.as_ref().map(|b|b.as_slice())).map_err(|_|SteamPublicationError::Host)?;
    let image = host
        .inspect(&account)
        .map_err(|_| SteamPublicationError::Host)?;
    cancelled(cancel)?;
    if image.bytes() != Some(after.as_slice()) {
        if record.phase == Phase::Completed
            || image.identity != intent.source_identity
            || image.bytes() != before.as_ref().map(|b| b.as_slice())
        {
            return Err(SteamPublicationError::Changed);
        }
        record.phase = Phase::Publishing;
        config.store_steam_publication(&record)?;
        revision = store.save(&config, key, Some(&revision))?;
        cancelled(cancel)?;
        host.ensure_closed(&account)
            .map_err(|_| SteamPublicationError::Host)?;
        host.publish_if_unchanged(
            &account,
            &intent.source_identity,
            before.as_ref().map(|b| b.as_slice()),
            &after,
        )
        .map_err(|_| SteamPublicationError::Uncertain { job_id: id.into() })?;
    }
    let retained = || SteamPublicationError::Finalization { job_id: id.into() };
    cancelled(cancel).map_err(|_| retained())?;
    host.ensure_closed(&account).map_err(|_| retained())?;
    let verified = host.inspect(&account).map_err(|_| retained())?;
    if verified.bytes() != Some(after.as_slice()) {
        return Err(retained());
    }
    if record.phase == Phase::Completed {
        let (_, current) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
        if current != revision {
            return Err(retained());
        }
    } else {
        if let Some(receipt) = &intent.receipt {
            config
                .record_published_steam_shortcut(receipt)
                .map_err(|_| retained())?;
        } else {
            config
                .forget_removed_steam_shortcut(&record.account, &record.binding)
                .map_err(|_| retained())?;
        }
        record.phase = Phase::Completed;
        config
            .store_steam_publication(&record)
            .map_err(|_| retained())?;
        store
            .save(&config, key, Some(&revision))
            .map_err(|_| retained())?;
    }
    Ok(PublishedSteamShortcut {
        job_id: id.into(),
        app_id: intent.app_id,
        removed: intent.removed,
    })
}
pub struct SteamPublicationJob {
    pub job_id: String,
    pub account_id: String,
    pub binding_id: String,
    pub state: &'static str,
}
/// Protected metadata for restart recovery. Contains no file bytes or arguments.
pub fn steam_publication_jobs(
    parent: &Path,
    key: &[u8],
) -> Result<Vec<SteamPublicationJob>, SteamPublicationError> {
    let store = ConfigurationStore::open_existing(parent)?;
    let (config, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    Ok(config
        .steam_publications()?
        .into_values()
        .map(|record| SteamPublicationJob {
            job_id: record.id,
            account_id: record.account,
            binding_id: record.binding,
            state: match record.phase {
                Phase::Prepared => "prepared",
                Phase::Publishing => "publishing",
                Phase::Completed => "completed",
                Phase::Abandoned => "abandoned",
            },
        })
        .collect())
}
/// Cancel a job that never obtained its publication lease. Preserve the encrypted
/// original/intent; uncertain or completed writes cannot be abandoned as queued.
pub fn abandon_prepared_steam_publication(
    parent: &Path,
    key: &[u8],
    id: &str,
) -> Result<(), SteamPublicationError> {
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut record = config
        .steam_publications()?
        .get(id)
        .cloned()
        .ok_or(SteamPublicationError::InvalidJob)?;
    if record.phase != Phase::Prepared {
        return Err(SteamPublicationError::InvalidJob);
    }
    record.phase = Phase::Abandoned;
    config.store_steam_publication(&record)?;
    store.save(&config, key, Some(&revision))?;
    Ok(())
}
#[cfg(test)]
mod tests;
