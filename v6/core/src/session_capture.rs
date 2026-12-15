//! Stable, append-only post-game capture. No source writes, restore, cloud
//! publication or baseline acknowledgement. All inputs come from a trusted host.
use crate::{
    BackupError, BackupSource, ConfigurationError, ConfigurationStore, GamePhase, LocalSnapshot,
    OperationProcessGuard, ProcessBlock, SaveborneConfiguration, SnapshotMetadata,
    WindowsScanRequest,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
#[derive(Debug)]
pub enum SessionCaptureError {
    Configuration(ConfigurationError),
    Backup(BackupError),
    Process(ProcessBlock),
    Cancelled,
    InvalidSession,
    AbnormalExitWithoutSave,
    BindingChanged,
    SourcePlan,
    Unstable,
    RetainedSnapshot {
        snapshot_id: String,
        cause: CaptureRetentionCause,
    },
}
#[derive(Debug)]
pub enum CaptureRetentionCause {
    Cancelled,
    WritersNotVerified,
    ProfileChanged,
    SourceChanged,
    Verification,
    SessionMismatch,
}
impl From<ConfigurationError> for SessionCaptureError {
    fn from(e: ConfigurationError) -> Self {
        Self::Configuration(e)
    }
}
impl From<BackupError> for SessionCaptureError {
    fn from(e: BackupError) -> Self {
        Self::Backup(e)
    }
}
fn cancelled(cancel: &AtomicBool) -> Result<(), SessionCaptureError> {
    if cancel.load(Ordering::Relaxed) {
        Err(SessionCaptureError::Cancelled)
    } else {
        Ok(())
    }
}
/// A trusted platform/configuration resolver, never raw save paths from IPC.
pub trait SessionCaptureSources {
    /// Only a successful trusted discovery can establish that no first save
    /// exists. Resolver/IO failures must never be treated as absence.
    fn first_save_exists(&mut self,_profile:&SaveborneConfiguration,_id:&str,_cancel:&AtomicBool)->Result<bool,SessionCaptureError>{Err(SessionCaptureError::SourcePlan)}
    fn first_save_target(&mut self,profile:&SaveborneConfiguration,id:&str,_disc:Option<&str>,cancel:&AtomicBool)->Result<Option<String>,SessionCaptureError>{
        self.first_save_exists(profile,id,cancel).map(|exists|exists.then(||id.to_owned()))
    }
    fn resolve(
        &mut self,
        profile: &SaveborneConfiguration,
        ids: &[String],
        cancel: &AtomicBool,
    ) -> Result<Vec<BackupSource>, SessionCaptureError>;
}
pub trait CaptureQuietWait {
    fn wait(&mut self, cancel: &AtomicBool) -> Result<(), SessionCaptureError>;
}
pub struct TimedCaptureQuiet(Duration);
impl TimedCaptureQuiet {
    pub fn new(duration: Duration) -> Result<Self, SessionCaptureError> {
        if !(Duration::from_millis(10)..=Duration::from_secs(5)).contains(&duration) {
            return Err(SessionCaptureError::SourcePlan);
        }
        Ok(Self(duration))
    }
}
impl Default for TimedCaptureQuiet {
    fn default() -> Self {
        Self(Duration::from_millis(200))
    }
}
impl CaptureQuietWait for TimedCaptureQuiet {
    fn wait(&mut self, cancel: &AtomicBool) -> Result<(), SessionCaptureError> {
        cancelled(cancel)?;
        std::thread::sleep(self.0);
        cancelled(cancel)
    }
}
pub struct WindowsSessionCaptureSources {
    request: WindowsScanRequest,
}
impl WindowsSessionCaptureSources {
    pub fn new(request: WindowsScanRequest) -> Self {
        Self { request }
    }
}
impl SessionCaptureSources for WindowsSessionCaptureSources {
    fn first_save_exists(&mut self,profile:&SaveborneConfiguration,id:&str,cancel:&AtomicBool)->Result<bool,SessionCaptureError>{
        self.first_save_target(profile,id,None,cancel).map(|target|target.is_some())
    }
    fn first_save_target(&mut self,profile:&SaveborneConfiguration,id:&str,disc:Option<&str>,cancel:&AtomicBool)->Result<Option<String>,SessionCaptureError>{
        cancelled(cancel)?;
        let rows=crate::batch_discovery::discover_windows_profile(self.request.clone(),profile).map_err(|_|SessionCaptureError::SourcePlan)?;
        cancelled(cancel)?;
        let mut matching = rows.iter().filter(|row| row.id == id);
        let ordinary = matching.next();
        if matching.next().is_some() { return Err(SessionCaptureError::SourcePlan); }
        let channel_id=disc.filter(|disc|crate::launch_discovery::identity::wii_save_target(disc,Some("wii")).as_deref()==Some(id))
            .map(|_|id.replacen("dolphin-wii:00010000","dolphin-wii:00010004",1));
        let mut channels=rows.iter().filter(|row|Some(&row.id)==channel_id.as_ref()
            && crate::wii_metadata::installed_disc(&row.path,&row.id).as_deref()==disc);
        let channel=channels.next();
        if channels.next().is_some(){return Err(SessionCaptureError::SourcePlan);}
        let row=if let Some(row)=ordinary {
            if crate::discovery_fs::checked_metadata(&row.path).map_err(|_|SessionCaptureError::SourcePlan)?.is_some(){
                if channel.is_some(){return Err(SessionCaptureError::SourcePlan);}
                row
            }else if let Some(channel)=channel {channel}else{return Ok(None);}
        }else if let Some(channel)=channel {channel}else{return Ok(None);};
        if row.id!=id && (profile.path_override(id).is_some() ||
            profile.path_override(&row.id).is_some_and(|p|
                crate::discovery_fs::path_key(std::path::Path::new(p)) != crate::discovery_fs::path_key(&row.path)
                || !disc.is_some_and(|disc| profile.reviewed_wii_channel_matches(&row.id, disc)))){
            return Err(SessionCaptureError::SourcePlan);
        }
        if disc.is_some() && row.id.starts_with("dolphin-wii:00010004") &&
            crate::wii_metadata::installed_disc(&row.path,&row.id).as_deref()!=disc {
            return Err(SessionCaptureError::SourcePlan);
        }
        // A reviewed future location is metadata, not evidence that the game
        // has produced its first save. Preserve errors/redirects as a hold.
        crate::discovery_fs::checked_path_syntax(&row.path).map_err(|_|SessionCaptureError::SourcePlan)?;
        let metadata = crate::discovery_fs::checked_metadata(&row.path).map_err(|_|SessionCaptureError::SourcePlan)?;
        match metadata {
            None => Ok(None),
            Some(metadata) if (row.kind == "FILE" && metadata.is_file()) || (row.kind == "DIR" && metadata.is_dir()) => Ok(Some(row.id.clone())),
            Some(_) => Err(SessionCaptureError::SourcePlan),
        }
    }
    fn resolve(
        &mut self,
        profile: &SaveborneConfiguration,
        ids: &[String],
        cancel: &AtomicBool,
    ) -> Result<Vec<BackupSource>, SessionCaptureError> {
        cancelled(cancel)?;
        let rows = crate::batch_discovery::discover_windows_profile(self.request.clone(), profile)
            .map_err(|_| SessionCaptureError::SourcePlan)?;
        let mut sources = Vec::new();
        for id in ids {
            let row = rows
                .iter()
                .find(|row| row.id == *id)
                .ok_or(SessionCaptureError::SourcePlan)?;
            let paired_store=if id=="dolphin:retrorewind" && row.emulator=="WiiCompiled" {
                Some(profile.path_override("saveborne-companion:dolphin:retrorewind:nand").ok_or(BackupError::PairedSaveRequired)?.into())
            }else{None};
            let rating_companion = if id == "dolphin:retrorewind" && paired_store.is_none() {
                let companion = format!("saveborne-companion:{id}:rrrating");
                if let Some(path) = profile.path_override(&companion) {
                    Some(path.into())
                } else {
                    // A unique filename is not proof of the matching NAND/profile.
                    // The reviewed pair must be explicitly bound in configuration.
                    return Err(BackupError::PairedSaveRequired.into());
                }
            } else {
                None
            };
            sources.push(BackupSource {
                id: row.id.clone(),
                name: row.name.clone(),
                emulator: row.emulator.clone(),
                kind: row.kind.clone(),
                path: row.path.clone(),
                enabled: row.enabled,
                rating_companion,
                paired_store,
            });
        }
        Ok(sources)
    }
}
fn observations(
    sources: &[BackupSource],
    cancel: &AtomicBool,
) -> Result<BTreeMap<String, String>, SessionCaptureError> {
    let mut result = BTreeMap::new();
    for source in sources {
        cancelled(cancel)?;
        if result
            .insert(
                source.id.clone(),
                crate::legacy_content_signature(source, cancel)?,
            )
            .is_some()
        {
            return Err(SessionCaptureError::SourcePlan);
        }
        if let Some(path) = &source.rating_companion {
            let companion = BackupSource {
                id: format!("saveborne-companion:{}:rrrating", source.id),
                name: "Rating companion".into(),
                emulator: source.emulator.clone(),
                kind: "FILE".into(),
                path: path.clone(),
                enabled: true,
                rating_companion: None,
                paired_store: None,
            };
            if result
                .insert(
                    companion.id.clone(),
                    crate::legacy_content_signature(&companion, cancel)?,
                )
                .is_some()
            {
                return Err(SessionCaptureError::SourcePlan);
            }
        }
        if let Some(path)=&source.paired_store {
            let companion=BackupSource{id:format!("saveborne-companion:{}:nand",source.id),name:"Complete NAND".into(),emulator:source.emulator.clone(),kind:"DIR".into(),path:path.clone(),enabled:true,rating_companion:None,paired_store:None};
            if result.insert(companion.id.clone(),crate::legacy_content_signature(&companion,cancel)?).is_some(){return Err(SessionCaptureError::SourcePlan)}
        }
    }
    Ok(result)
}
/// Captures only WaitingForStableSaves sessions. Every operation is bounded to
/// this selected source set; the host must pin profile/storage ancestors.
pub fn capture_profile_session(
    parent: &Path,
    key: &[u8],
    session_id: &str,
    resolver: &mut dyn SessionCaptureSources,
    processes: &mut dyn OperationProcessGuard,
    quiet: &mut dyn CaptureQuietWait,
    metadata: SnapshotMetadata,
    cancel: &AtomicBool,
) -> Result<LocalSnapshot, SessionCaptureError> {
    cancelled(cancel)?;
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut records = config.game_sessions_live()?;
    let mut record = records
        .get(session_id)
        .cloned()
        .ok_or(SessionCaptureError::InvalidSession)?;
    if record.phase() != GamePhase::WaitingForStableSaves {
        return Err(SessionCaptureError::InvalidSession);
    }
    if record.source_policy_fingerprint() != Some(config.source_policy_fingerprint()?.as_str()) {
        return Err(SessionCaptureError::BindingChanged);
    }
    let binding = config
        .launch_binding(record.binding_id())?
        .ok_or(SessionCaptureError::BindingChanged)?;
    binding
        .verify_session_identity(&record)
        .map_err(|_| SessionCaptureError::BindingChanged)?;
    let sources = resolver.resolve(&config, record.target_ids(), cancel)?;
    let frozen = config
        .frozen_session_sources(record.id())?
        .ok_or(SessionCaptureError::SourcePlan)?;
    frozen.verify(&config, &record, &sources)?;
    let expected: BTreeSet<_> = record.target_ids().iter().cloned().collect();
    let actual: BTreeSet<_> = sources.iter().map(|s| s.id.clone()).collect();
    if expected != actual || sources.len() != actual.len() {
        return Err(SessionCaptureError::SourcePlan);
    }
    let mut paths = Vec::new();
    for source in &sources {
        config.authorize_backup_source(source)?;
        let path = crate::discovery_fs::path_key(&source.path);
        if paths
            .iter()
            .any(|other: &Vec<String>| path.starts_with(other) || other.starts_with(&path))
        {
            return Err(SessionCaptureError::SourcePlan);
        }
        paths.push(path);
    }
    processes
        .ensure_closed_batch(&sources)
        .map_err(SessionCaptureError::Process)?;
    let before = observations(&sources, cancel)?;
    quiet.wait(cancel)?;
    processes
        .ensure_closed_batch(&sources)
        .map_err(SessionCaptureError::Process)?;
    let stable = observations(&sources, cancel)?;
    if before != stable {
        return Err(SessionCaptureError::Unstable);
    }
    // Presentation edits can overlap the quiet interval and payload checks.
    // Source policy, sessions, bindings and cloud state must still match.
    if !store.operation_revision_matches(key, &revision)? {
        return Err(ConfigurationError::Changed.into());
    }
    let recovery = config.backup_key()?;
    let snapshot = crate::create_guarded_local_snapshot(
        &parent.join("Backups"),
        &sources,
        metadata,
        &recovery,
        processes,
        cancel,
    )?;
    let retained = |cause| SessionCaptureError::RetainedSnapshot {
        snapshot_id: snapshot.id.clone(),
        cause,
    };
    let signatures: BTreeMap<_, _> = snapshot
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect();
    if signatures != stable {
        return Err(retained(CaptureRetentionCause::SourceChanged));
    }
    let directory = parent.join("Backups/snapshots").join(&snapshot.id);
    let verified = crate::preview::SnapshotSession::for_cloud(
        &directory.join("snapshot.enc"),
        &directory.join("snapshot.enc.sha256"),
        &recovery,
    )
    .map_err(|_| retained(CaptureRetentionCause::Verification))?;
    let verified_signatures: BTreeMap<_, _> = verified
        .preview
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect();
    let verified_hash: String = verified
        .encrypted_sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if verified_signatures != stable
        || verified.preview.info.encrypted_bytes != snapshot.encrypted_bytes
        || verified_hash != snapshot.sha256
    {
        return Err(retained(CaptureRetentionCause::Verification));
    }
    // Payload authentication can take time. Close that observation gap before
    // acknowledging a capture against the still-current source set.
    if cancel.load(Ordering::Relaxed) {
        return Err(retained(CaptureRetentionCause::Cancelled));
    }
    processes
        .ensure_closed_batch(&sources)
        .map_err(|_| retained(CaptureRetentionCause::WritersNotVerified))?;
    let final_sources = observations(&sources, cancel).map_err(|_| {
        retained(if cancel.load(Ordering::Relaxed) {
            CaptureRetentionCause::Cancelled
        } else {
            CaptureRetentionCause::SourceChanged
        })
    })?;
    if final_sources != stable {
        return Err(retained(CaptureRetentionCause::SourceChanged));
    }
    record
        .snapshot_ready(&snapshot)
        .map_err(|_| retained(CaptureRetentionCause::SessionMismatch))?;
    records
        .save(record)
        .map_err(|_| retained(CaptureRetentionCause::SessionMismatch))?;
    config
        .set_game_sessions(&records)
        .map_err(|_| retained(CaptureRetentionCause::ProfileChanged))?;
    store
        .save_operation(&mut config, key, Some(&revision))
        .map_err(|_| retained(CaptureRetentionCause::ProfileChanged))?;
    Ok(snapshot)
}
#[cfg(test)]
mod tests;
