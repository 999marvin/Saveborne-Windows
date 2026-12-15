//! Frozen runtime path/role plans. Metadata is private to the protected profile;
//! no command or save path can be supplied by an untrusted launcher request.
use crate::{
    BackupSource, ConfigurationError, ConfigurationStore, GamePhase, GameSessionRecord,
    OperationProcessGuard, SaveborneConfiguration, SessionCaptureError, SessionCaptureSources,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    id: String,
    emulator: String,
    kind: String,
    path: PathBuf,
    rating_companion: Option<PathBuf>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    paired_store: Option<PathBuf>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FrozenSessionSources {
    schema: u32,
    session: String,
    binding: String,
    policy: String,
    key_context: String,
    sources: Vec<Source>,
}
fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|c| c.is_ascii_hexdigit())
}
impl FrozenSessionSources {
    pub(crate) fn session_id(&self) -> &str {
        &self.session
    }
    pub(crate) fn fingerprint(&self) -> Result<String, ConfigurationError> {
        self.validate()?;
        let bytes =
            serde_json::to_vec(self).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let mut hash = Sha256::new();
        hash.update(b"saveborne-runtime-sources-v1\0");
        hash.update(bytes);
        Ok(format!("{:x}", hash.finalize()))
    }
    pub(crate) fn validate(&self) -> Result<(), ConfigurationError> {
        if self.schema != 1
            || !hex(&self.session, 32)
            || !hex(&self.binding, 64)
            || !hex(&self.policy, 64)
            || !hex(&self.key_context, 64)
            || self.sources.is_empty()
            || self.sources.len() > 5000
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let mut ids = BTreeSet::new();
        for source in &self.sources {
            if source.id.is_empty()
                || source.id.len() > 1024
                || source.id.chars().any(char::is_control)
                || !ids.insert(&source.id)
                || !matches!(source.kind.as_str(), "FILE" | "DIR")
                || source.emulator.len() > 256
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            crate::discovery_fs::checked_path_syntax(&source.path)
                .map_err(|_| ConfigurationError::UnsafePath)?;
            if let Some(companion)=&source.paired_store {crate::discovery_fs::checked_path_syntax(companion).map_err(|_|ConfigurationError::UnsafePath)?;}
            if let Some(companion) = &source.rating_companion {
                crate::discovery_fs::checked_path_syntax(companion)
                    .map_err(|_| ConfigurationError::UnsafePath)?;
            }
        }
        Ok(())
    }
    pub(crate) fn verify(
        &self,
        config: &SaveborneConfiguration,
        record: &GameSessionRecord,
        sources: &[BackupSource],
    ) -> Result<(), SessionCaptureError> {
        if self.session != record.id()
            || Some(self.binding.as_str()) != record.launch_binding_fingerprint()
            || Some(self.policy.as_str()) != record.source_policy_fingerprint()
            || self.policy != config.source_policy_fingerprint()?
            || self.key_context != config.backup_key_context()?
            || Some(self.fingerprint()?.as_str()) != record.runtime_source_fingerprint()
            || self.sources.len() != sources.len()
        {
            return Err(SessionCaptureError::BindingChanged);
        }
        for source in &self.sources {
            let current = sources
                .iter()
                .find(|s| s.id == source.id)
                .ok_or(SessionCaptureError::SourcePlan)?;
            let path = crate::discovery_fs::path_key;
            if source.kind != current.kind
                || source.emulator != current.emulator
                || path(&source.path) != path(&current.path)
                || source.rating_companion.as_deref().map(path)
                    != current.rating_companion.as_deref().map(path)
                || source.paired_store.as_deref().map(path)!=current.paired_store.as_deref().map(path)
            {
                return Err(SessionCaptureError::SourcePlan);
            }
        }
        Ok(())
    }
}
pub(crate) fn freeze(
    config: &mut SaveborneConfiguration,
    record: &mut GameSessionRecord,
    resolver: &mut dyn SessionCaptureSources,
    processes: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
) -> Result<(), SessionCaptureError> {
    freeze_at(config,record,resolver,processes,cancel,false)
}
pub(crate) fn freeze_first_save(config:&mut SaveborneConfiguration,record:&mut GameSessionRecord,resolver:&mut dyn SessionCaptureSources,processes:&mut dyn OperationProcessGuard,cancel:&AtomicBool)->Result<(),SessionCaptureError>{
    crate::rom_library::pending(config,record.binding_id()).map_err(|_|SessionCaptureError::InvalidSession)?.ok_or(SessionCaptureError::InvalidSession)?;
    freeze_at(config,record,resolver,processes,cancel,true)
}
fn freeze_at(config:&mut SaveborneConfiguration,record:&mut GameSessionRecord,resolver:&mut dyn SessionCaptureSources,processes:&mut dyn OperationProcessGuard,cancel:&AtomicBool,first:bool)->Result<(),SessionCaptureError>{
    if cancel.load(Ordering::Relaxed) {
        return Err(SessionCaptureError::Cancelled);
    }
    if record.phase() != (if first{GamePhase::WaitingForStableSaves}else{GamePhase::BeforePlay})
        || record.source_policy_fingerprint() != Some(config.source_policy_fingerprint()?.as_str())
    {
        return Err(SessionCaptureError::InvalidSession);
    }
    let binding = config
        .launch_binding(record.binding_id())?
        .ok_or(SessionCaptureError::BindingChanged)?;
    binding
        .verify_session_identity(record)
        .map_err(|_| SessionCaptureError::BindingChanged)?;
    let sources = resolver.resolve(config, record.target_ids(), cancel)?;
    if let Some(plan) = config.frozen_session_sources(record.id())? {
        plan.verify(config, record, &sources)?;
        for source in &sources {
            config.authorize_backup_source(source)?;
            crate::discovery_fs::checked_local_path(&source.path)
                .map_err(|_| SessionCaptureError::SourcePlan)?;
            if let Some(companion)=&source.paired_store {crate::discovery_fs::checked_local_path(companion).map_err(|_|SessionCaptureError::SourcePlan)?;}
            if let Some(path) = &source.rating_companion {
                crate::discovery_fs::checked_local_path(path)
                    .map_err(|_| SessionCaptureError::SourcePlan)?;
            }
        }
        processes
            .ensure_closed_batch(&sources)
            .map_err(SessionCaptureError::Process)?;
        if cancel.load(Ordering::Relaxed) {
            return Err(SessionCaptureError::Cancelled);
        }
        return Ok(());
    }
    if record.runtime_source_fingerprint().is_some() {
        return Err(SessionCaptureError::InvalidSession);
    }
    let expected: BTreeSet<_> = record.target_ids().iter().collect();
    let actual: BTreeSet<_> = sources.iter().map(|s| &s.id).collect();
    if expected != actual || sources.len() != actual.len() {
        return Err(SessionCaptureError::SourcePlan);
    }
    let mut plans = Vec::new();
    let mut paths = Vec::new();
    for source in &sources {
        config.authorize_backup_source(source)?;
        crate::discovery_fs::checked_local_path(&source.path)
            .map_err(|_| SessionCaptureError::SourcePlan)?;
        let path = crate::discovery_fs::path_key(&source.path);
        if paths
            .iter()
            .any(|other: &Vec<String>| path.starts_with(other) || other.starts_with(&path))
        {
            return Err(SessionCaptureError::SourcePlan);
        }
        paths.push(path);
        if let Some(companion)=&source.paired_store {crate::discovery_fs::checked_local_path(companion).map_err(|_|SessionCaptureError::SourcePlan)?;}
        if let Some(companion) = &source.rating_companion {
            crate::discovery_fs::checked_local_path(companion)
                .map_err(|_| SessionCaptureError::SourcePlan)?;
        }
        plans.push(Source {
            id: source.id.clone(),
            emulator: source.emulator.clone(),
            kind: source.kind.clone(),
            path: source.path.clone(),
            rating_companion: source.rating_companion.clone(),
            paired_store: source.paired_store.clone(),
        });
    }
    processes
        .ensure_closed_batch(&sources)
        .map_err(SessionCaptureError::Process)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(SessionCaptureError::Cancelled);
    }
    plans.sort_by(|a, b| a.id.cmp(&b.id));
    let plan = FrozenSessionSources {
        schema: 1,
        session: record.id().into(),
        binding: record
            .launch_binding_fingerprint()
            .ok_or(SessionCaptureError::BindingChanged)?
            .into(),
        policy: config.source_policy_fingerprint()?,
        key_context: config.backup_key_context()?,
        sources: plans,
    };
    let mut records = config.game_sessions_live()?;
    *record = (if first {records.bind_first_save_sources(record.id(),plan.fingerprint()?)}else{records.bind_runtime_sources(record.id(),plan.fingerprint()?)})
        .map_err(|_| SessionCaptureError::InvalidSession)?;
    config.set_game_sessions(&records)?;
    config.remember_frozen_session_sources(&plan)?;
    Ok(())
}
/// Explicit planning step before launch. The host supplies its trusted resolver
/// and process guard; only session ID and status/fingerprint leave this boundary.
pub fn prepare_profile_session_sources(
    parent: &Path,
    key: &[u8],
    session_id: &str,
    resolver: &mut dyn SessionCaptureSources,
    processes: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
) -> Result<String, SessionCaptureError> {
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut record = config
        .game_sessions_live()?
        .get(session_id)
        .cloned()
        .ok_or(SessionCaptureError::InvalidSession)?;
    let already = record.runtime_source_fingerprint().is_some();
    freeze(&mut config, &mut record, resolver, processes, cancel)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(SessionCaptureError::Cancelled);
    }
    if !already {
        store.save_operation(&mut config, key, Some(&revision))?;
    } else if !store.operation_revision_matches(key, &revision)? {
        return Err(ConfigurationError::Changed.into());
    }
    Ok(record
        .runtime_source_fingerprint()
        .ok_or(SessionCaptureError::InvalidSession)?
        .into())
}
