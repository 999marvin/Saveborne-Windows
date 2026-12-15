//! Bounded cloud work over a protected profile. Provider-only calls do not touch
//! saves; live-save actions require trusted process and filesystem capabilities.
use crate::{
    CloudHistory, CloudHistoryError, CloudRevision, CloudSyncRoute, ConfigurationError,
    ConfigurationRevision, ConfigurationStore, DriveError, DriveRevisionPublication, GoogleDrive,
    GoogleOAuthClient, GoogleOAuthError, PublishedDriveRevision, SaveborneConfiguration,
    TransferProgress, VerifiedDriveHistory, VerifiedGoogleDriveAccount,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum CloudProfileAction {
    AuditHistory {route_id:String},
    SynchronizeSession {session_id:String},
    ReadVaultStorage {route_id:String},
    /// Guarded live-save synchronization from a retained, authenticated capture.
    SynchronizeGame { route_id:String,snapshot_id:String,source:crate::BackupSource },
    ResolveLocalGame {route_id:String,snapshot_id:String,source:crate::BackupSource,expected_heads:BTreeMap<String,BTreeSet<String>>},
    ResolveCloudGame {route_id:String,snapshot_id:String,source:crate::BackupSource,revision_id:String,expected_heads:BTreeMap<String,BTreeSet<String>>},
    SetStorageBudget {route_id:String,limit_bytes:Option<u64>},
    /// Publish this game's existing capture after a fresh conflict check.
    PublishGameSnapshot { route_id: String, snapshot_id: String, target_id: String },
    /// Fetch to a private review cache only. Never apply or advance a baseline.
    DownloadGameSnapshot { route_id: String, target_id: String },
    /// Explicit read-only version selection. No conflict acknowledgement.
    DownloadGameRevision { route_id:String,target_id:String,revision_id:String },
    ListGameVersions { route_id:String,target_id:String,#[serde(default)]offset:usize,#[serde(default)]disc_id:Option<String> },
    GoogleSetup {
        account_identity: String,
        operation: crate::GoogleSetupOperation,
    },
    PublishSnapshotRevision {
        route_id: String,
        snapshot_id: String,
        #[serde(default)]
        device_identity: Option<String>,
        expected_heads: BTreeMap<String, BTreeSet<String>>,
    },
    /// Upload only an existing verified local snapshot. This does not publish a
    /// sync revision, resolve a conflict or advance a game baseline.
    UploadSnapshot {
        route_id: String,
        snapshot_id: String,
    },
    RefreshHistory {
        route_id: String,
    },
    ResumePublications {
        route_id: String,
        max_jobs: u16,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudProfileError {
    Process(crate::ProcessBlock),
    LocalChanged,
    StorageBudgetExceeded,
    RestoreRequired,
    Configuration(ConfigurationError),
    OAuth(GoogleOAuthError),
    Drive(DriveError),
    MissingAccount,
    InvalidAction,
    Cancelled,
    BrowserUnavailable,
    RecoveryKeyNotExported,
    Conflict,
    NoRemoteSnapshot,
    SelectedRevisionUnavailable,
}
impl From<ConfigurationError> for CloudProfileError {
    fn from(e: ConfigurationError) -> Self {
        Self::Configuration(e)
    }
}
impl From<GoogleOAuthError> for CloudProfileError {
    fn from(e: GoogleOAuthError) -> Self {
        if e == GoogleOAuthError::Cancelled {
            Self::Cancelled
        } else {
            Self::OAuth(e)
        }
    }
}
impl From<DriveError> for CloudProfileError {
    fn from(e: DriveError) -> Self {
        if e == DriveError::Cancelled {
            Self::Cancelled
        } else {
            Self::Drive(e)
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudProfilePhase {
    WaitingForSignIn,
    OpeningProfile,
    RefreshingAccount,
    SavingProfile,
    Connecting,
    Publishing,
    ReadingHistory,
    UploadingSnapshot,
    DownloadingSnapshot,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudProfileEvent {
    Phase(CloudProfilePhase),
    Transfer(TransferProgress),
}
#[derive(Serialize)]
pub struct CloudProfileResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_versions:Option<crate::cloud_history::CloudReviewVersions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloaded_snapshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloaded_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub setup: Option<crate::GoogleSetupResult>,
    pub route_id: String,
    pub verified_snapshot_file: Option<String>,
    pub published_this_run: u16,
    pub remaining_publications: usize,
    pub history_revisions: usize,
    pub observed_history_files: usize,
    pub profile_sequence: u64,
}
fn cancelled(cancel: &AtomicBool) -> Result<(), CloudProfileError> {
    if cancel.load(Ordering::Relaxed) {
        Err(CloudProfileError::Cancelled)
    } else {
        Ok(())
    }
}
/// Native hosts must pin the profile directory/ancestors and supply its protected
/// key. This only reopens an existing store; no key/profile creation or fallback.
/// The caller runs it off the UI thread and schedules another batch explicitly.
pub fn run_profile_cloud_job(
    parent: &Path,
    profile_key: &[u8],
    client: &GoogleOAuthClient,
    action: CloudProfileAction,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
) -> Result<CloudProfileResult, CloudProfileError> {
    if let CloudProfileAction::GoogleSetup {
        account_identity,
        operation,
    } = action
    {
        let result = crate::run_profile_google_setup(
            parent,
            profile_key,
            client,
            &account_identity,
            operation,
            cancel,
            progress,
        )?;
        return Ok(CloudProfileResult {
            review_versions:None,
            downloaded_snapshot: None,
            downloaded_digest: None,
            route_id: result.selected_route_id.clone().unwrap_or_default(),
            profile_sequence: result.profile_sequence,
            history_revisions: result.history_revisions.unwrap_or(0),
            remaining_publications: result.remaining_publications,
            setup: Some(result),
            verified_snapshot_file: None,
            published_this_run: 0,
            observed_history_files: 0,
        });
    }
    let mut backend = GoogleBackend::for_profile(client,parent);
    run_with_backend(parent, profile_key, action, cancel, progress, &mut backend)
}
pub(crate) fn run_guarded_profile_cloud_job(parent:&Path,key:&[u8],client:&GoogleOAuthClient,action:CloudProfileAction,cancel:&AtomicBool,progress:&mut dyn FnMut(CloudProfileEvent),guard:Option<&mut dyn crate::OperationProcessGuard>,resolver:Option<&mut dyn crate::SessionCaptureSources>,platform:Option<&mut dyn crate::RegisteredGamePlatform>)->Result<serde_json::Value,CloudProfileError>{
    if let CloudProfileAction::AuditHistory{route_id}=action{
        let(mut config,_)=ConfigurationStore::open_for_sync(parent)?.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
        let route=config.cloud_route(&route_id)?.filter(|r|r.provider()=="google-drive").ok_or(CloudProfileError::InvalidAction)?;
        if route.key_context()!=config.backup_key_context()?{return Err(CloudProfileError::InvalidAction);}
        let mut backend=GoogleBackend::new(client);backend.refresh_credentials(&mut config,&route,cancel)?;backend.connect(&route,cancel)?;
        // Deliberately no ConfigurationStore::save, acknowledgement, publication,
        // download cache or journal. Refreshed credentials stay in this clone.
        return backend.drive.as_mut().ok_or(CloudProfileError::MissingAccount)?.audit_history(&config.backup_key()?,cancel).map_err(Into::into);
    }
    if let CloudProfileAction::ResolveCloudGame{route_id,snapshot_id,source,revision_id,expected_heads}=action{
        let guard=guard.ok_or(CloudProfileError::InvalidAction)?;let platform=platform.ok_or(CloudProfileError::RestoreRequired)?;let mut backend=GoogleBackend::for_profile(client,parent);
        return crate::profile_cloud_sync::resolve_cloud(parent,key,&route_id,&snapshot_id,source,revision_id,expected_heads,cancel,progress,guard,&mut backend,platform).and_then(|result|serde_json::to_value(result).map_err(|_|CloudProfileError::InvalidAction));
    }
    if let CloudProfileAction::ResolveLocalGame{route_id,snapshot_id,source,expected_heads}=action{
        let guard=guard.ok_or(CloudProfileError::InvalidAction)?;let mut backend=GoogleBackend::for_profile(client,parent);
        return crate::profile_cloud_sync::resolve_local(parent,key,&route_id,&snapshot_id,source,expected_heads,cancel,progress,guard,&mut backend).and_then(|result|serde_json::to_value(result).map_err(|_|CloudProfileError::InvalidAction));
    }
    if let CloudProfileAction::SynchronizeSession{session_id}=action{
        let guard=guard.ok_or(CloudProfileError::InvalidAction)?;
        let resolver=resolver.ok_or(CloudProfileError::InvalidAction)?;
        let mut backend=GoogleBackend::for_profile(client,parent);
        return crate::profile_cloud_launch::finish_session(parent,key,&session_id,resolver,guard,cancel,&mut backend,progress).and_then(|result|serde_json::to_value(result).map_err(|_|CloudProfileError::InvalidAction));
    }
    if let CloudProfileAction::ReadVaultStorage{route_id}=action{
        let mut backend=GoogleBackend::for_profile(client,parent);
        return crate::cloud_budget::read_usage(parent,key,&route_id,cancel,progress,&mut backend);
    }
    if let CloudProfileAction::SynchronizeGame{route_id,snapshot_id,source}=action{
        let guard=guard.ok_or(CloudProfileError::InvalidAction)?;
        let mut backend=GoogleBackend::for_profile(client,parent);
        return crate::profile_cloud_sync::synchronize_automatic(parent,key,&route_id,&snapshot_id,source,cancel,progress,guard,&mut backend,platform).and_then(|result|serde_json::to_value(result).map_err(|_|CloudProfileError::InvalidAction));
    }
    run_profile_cloud_job(parent,key,client,action,cancel,progress).and_then(|result|serde_json::to_value(result).map_err(|_|CloudProfileError::InvalidAction))
}
pub(crate) trait CloudBackend {
    fn vault_usage(&mut self,_existing:Option<&str>,_cancel:&AtomicBool)->Result<(u64,u64),CloudProfileError>{Err(CloudProfileError::InvalidAction)}
    fn download_snapshot(&mut self,_receipt:&crate::DriveSnapshotReceipt,_spool:&Path,_key:&[u8],_cancel:&AtomicBool,_progress:&mut dyn FnMut(TransferProgress))->Result<crate::DownloadedDriveSnapshot,CloudProfileError>{Err(CloudProfileError::InvalidAction)}
    fn prepare_revision(
        &mut self,
        _node: &CloudRevision,
        _key: &[u8],
        _cancel: &AtomicBool,
        _progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveRevisionPublication, CloudProfileError> {
        Err(CloudProfileError::InvalidAction)
    }
    fn prepare_snapshot(
        &mut self,
        _encrypted: &Path,
        _checksum: &Path,
        _key: &[u8],
        _cancel: &AtomicBool,
    ) -> Result<crate::DriveSnapshotPublication, CloudProfileError> {
        Err(CloudProfileError::InvalidAction)
    }
    fn publish_snapshot(
        &mut self,
        _intent: &mut crate::DriveSnapshotPublication,
        _encrypted: &Path,
        _checksum: &Path,
        _key: &[u8],
        _cancel: &AtomicBool,
        _progress: &mut dyn FnMut(TransferProgress),
        _checkpoint: &mut dyn FnMut(&crate::DriveSnapshotPublication) -> Result<(), DriveError>,
    ) -> Result<crate::DriveSnapshotReceipt, CloudProfileError> {
        Err(CloudProfileError::InvalidAction)
    }
    fn refresh_credentials(
        &mut self,
        config: &mut SaveborneConfiguration,
        route: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<bool, CloudProfileError>;
    fn connect(
        &mut self,
        route: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<(), CloudProfileError>;
    fn publish(
        &mut self,
        intent: &DriveRevisionPublication,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, CloudProfileError>;
    fn discover(
        &mut self,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, CloudProfileError>;
    fn discover_with_retry(&mut self,previous:&CloudHistory,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress))->Result<VerifiedDriveHistory,CloudProfileError>{
        for attempt in 0..3 {
            cancelled(cancel)?;
            match self.discover(previous,key,cancel,progress){
                Err(CloudProfileError::Drive(DriveError::HistoryChanged|DriveError::IncompleteHistory|DriveError::History(CloudHistoryError::RollbackDetected))) if attempt<2=>{
                    // Settle transient provider listings, not conflicts. Reuse
                    // the identical authenticated base; never replay a write.
                    for _ in 0..if attempt==0{4}else{10}{cancelled(cancel)?;std::thread::sleep(std::time::Duration::from_millis(25));}
                }
                result=>return result,
            }
        }
        unreachable!("bounded history read always returns on its final attempt")
    }
}
pub(crate) struct GoogleBackend<'a> {
    client: &'a GoogleOAuthClient,
    verified: Option<VerifiedGoogleDriveAccount>,
    drive: Option<GoogleDrive>,
    connected_route:Option<CloudSyncRoute>,
    history_cache:crate::google_drive::RevisionReadCache,
    cache_parent:Option<std::path::PathBuf>,
}
impl<'a> GoogleBackend<'a>{
    pub(crate) fn new(client:&'a GoogleOAuthClient)->Self{Self{client,verified:None,drive:None,connected_route:None,history_cache:Default::default(),cache_parent:None}}
    pub(crate) fn for_profile(client:&'a GoogleOAuthClient,parent:&Path)->Self{Self{cache_parent:Some(parent.to_path_buf()),..Self::new(client)}}
    pub(crate) fn refresh_credentials_with(&mut self,config:&mut SaveborneConfiguration,route:&CloudSyncRoute,cancel:&AtomicBool,refresh:impl FnOnce(&crate::GoogleDriveAccount,&AtomicBool)->Result<VerifiedGoogleDriveAccount,GoogleOAuthError>)->Result<bool,CloudProfileError>{
        cancelled(cancel)?;
        let account=config.google_drive_account(route.account_identity(),self.client.client_id())?.ok_or(CloudProfileError::MissingAccount)?;
        // Validate local seeds before OAuth can rotate a refresh token. No new
        // fallible cache work may prevent the rotated credentials being saved.
        let mut seed=crate::google_drive::RevisionReadCache::from_completed(route,
            config.drive_publications()?.into_values(),&config.backup_key()?,cancel)?;
        if let Some(parent)=self.cache_parent.as_deref(){seed.cache_encrypted_reads(parent);}
        if self.verified.as_ref().is_some_and(|grant|grant.reusable_for(self.client.client_id(),&account)){
            self.history_cache.merge_completed(seed);return Ok(false)
        }
        self.verified=None;self.drive=None;self.connected_route=None;self.history_cache=seed;
        let verified=refresh(&account,cancel)?;
        if verified.client_id()!=self.client.client_id() || verified.account_identity()!=account.account_identity(){return Err(GoogleOAuthError::IdentityChanged.into())}
        let next=verified.stored(Some(&account))?;
        let changed=!account.same_credentials(&next);
        if changed{config.remember_google_drive_account(&verified)?;}
        self.verified=Some(verified);Ok(changed)
    }
}
impl CloudBackend for GoogleBackend<'_> {
    fn vault_usage(&mut self,existing:Option<&str>,cancel:&AtomicBool)->Result<(u64,u64),CloudProfileError>{self.drive.as_mut().ok_or(CloudProfileError::MissingAccount)?.vault_usage(existing,cancel).map_err(Into::into)}
    fn download_snapshot(&mut self,receipt:&crate::DriveSnapshotReceipt,spool:&Path,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress))->Result<crate::DownloadedDriveSnapshot,CloudProfileError>{
        self.drive.as_mut().ok_or(CloudProfileError::MissingAccount)?.download_snapshot(receipt,spool,key,cancel,progress).map_err(Into::into)
    }
    fn prepare_revision(
        &mut self,
        node: &CloudRevision,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveRevisionPublication, CloudProfileError> {
        self.drive
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)?
            .prepare_revision_publication(node, key, cancel, progress)
            .map_err(Into::into)
    }
    fn prepare_snapshot(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
    ) -> Result<crate::DriveSnapshotPublication, CloudProfileError> {
        self.drive
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)?
            .prepare_snapshot_publication(encrypted, checksum, key, cancel)
            .map_err(Into::into)
    }
    fn publish_snapshot(
        &mut self,
        intent: &mut crate::DriveSnapshotPublication,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
        checkpoint: &mut dyn FnMut(&crate::DriveSnapshotPublication) -> Result<(), DriveError>,
    ) -> Result<crate::DriveSnapshotReceipt, CloudProfileError> {
        self.drive
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)?
            .publish_prepared_snapshot(
                intent, encrypted, checksum, key, cancel, progress, checkpoint,
            )
            .map_err(Into::into)
    }
    fn refresh_credentials(
        &mut self,
        config: &mut SaveborneConfiguration,
        route: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<bool, CloudProfileError> {
        let client=self.client;
        self.refresh_credentials_with(config,route,cancel,|account,cancel|client.refresh(account,cancel))
    }
    fn connect(
        &mut self,
        route: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<(), CloudProfileError> {
        let grant = self
            .verified
            .as_ref()
            .ok_or(CloudProfileError::MissingAccount)?;
        // Token expiry is checked even when an existing connection is reused.
        let token=grant.access_token()?;
        if self.connected_route.as_ref()==Some(route){
            if let Some(drive)=self.drive.as_mut(){drive.revalidate_route(cancel)?;return Ok(())}
        }
        if !self.history_cache.belongs_to(route){self.history_cache=Default::default();}
        self.drive = Some(GoogleDrive::connect(route, token, cancel)?);
        self.connected_route=Some(route.clone());
        Ok(())
    }
    fn publish(
        &mut self,
        intent: &DriveRevisionPublication,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, CloudProfileError> {
        self.drive
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)?
            .publish_prepared_revision(intent, key, cancel, progress)
            .map_err(Into::into)
    }
    fn discover(
        &mut self,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, CloudProfileError> {
        self.drive
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)?
            .discover_revision_history_cached(previous, key, cancel, progress,&mut self.history_cache)
            .map_err(Into::into)
    }
}
pub(crate) fn ensure_current(
    store: &ConfigurationStore,
    key: &[u8],
    expected: &ConfigurationRevision,
) -> Result<(), CloudProfileError> {
    if !store.operation_revision_matches(key,expected)? {
        return Err(ConfigurationError::Changed.into());
    }
    Ok(())
}
fn pending_order(
    config: &SaveborneConfiguration,
    route: &CloudSyncRoute,
    key: &[u8],
    history: &CloudHistory,
) -> Result<Vec<DriveRevisionPublication>, CloudProfileError> {
    let records = config.drive_publications()?;
    let mut pending: BTreeMap<String, (DriveRevisionPublication, CloudRevision)> = BTreeMap::new();
    let mut complete = BTreeSet::new();
    for record in records
        .into_values()
        .filter(|r| r.intent.route_id() == route.id())
    {
        if record.complete.is_some() {
            complete.insert(record.intent.revision_id().to_owned());
            continue;
        }
        let bytes = record.intent.validate_for(route, key)?;
        let node = CloudRevision::decrypt(&bytes, route, key)
            .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
        pending.insert(node.id().to_owned(), (record.intent, node));
    }
    for (_, node) in pending.values() {
        if node.parents().iter().any(|id| {
            !pending.contains_key(id) && !complete.contains(id) && history.revision(id).is_none()
        }) {
            return Err(DriveError::History(CloudHistoryError::MissingParents).into());
        }
    }
    let mut ordered = Vec::new();
    while !pending.is_empty() {
        let next = pending
            .iter()
            .find(|(_, (_, node))| node.parents().iter().all(|id| !pending.contains_key(id)))
            .map(|(id, _)| id.clone())
            .ok_or(CloudProfileError::Drive(DriveError::History(
                CloudHistoryError::InvalidHistory,
            )))?;
        let (intent, _) = pending
            .remove(&next)
            .ok_or(CloudProfileError::InvalidAction)?;
        ordered.push(intent);
    }
    Ok(ordered)
}
pub(crate) fn run_with_backend(
    parent: &Path,
    profile_key: &[u8],
    action: CloudProfileAction,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    cancelled(cancel)?;
    let mut download_target=None;
    let mut download_revision=None;
    let mut version_list=None;
    let (route_id, max_jobs) = match action {
        CloudProfileAction::AuditHistory{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::SynchronizeSession{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::ReadVaultStorage{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::SynchronizeGame{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::ResolveLocalGame{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::ResolveCloudGame{..}=>return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::SetStorageBudget{route_id,limit_bytes}=>return crate::cloud_budget::set_budget(parent,profile_key,&route_id,limit_bytes),
        CloudProfileAction::PublishGameSnapshot { route_id, snapshot_id, target_id } => {
            return crate::profile_publication::publish_game_with_backend(
                parent, profile_key, &route_id, &snapshot_id, &target_id, cancel, progress, backend,
            );
        }
        CloudProfileAction::DownloadGameSnapshot{route_id,target_id}=>{
            if target_id.is_empty() || target_id.len()>1024 || target_id.chars().any(char::is_control){return Err(CloudProfileError::InvalidAction)}
            download_target=Some(target_id);(route_id,0)
        },
        CloudProfileAction::DownloadGameRevision{route_id,target_id,revision_id}=>{
            if target_id.is_empty() || target_id.len()>1024 || target_id.chars().any(char::is_control) || revision_id.len()!=64 || !revision_id.bytes().all(|b|b.is_ascii_hexdigit()){return Err(CloudProfileError::InvalidAction)}
            download_target=Some(target_id);download_revision=Some(revision_id);(route_id,0)
        },
        CloudProfileAction::ListGameVersions{route_id,target_id,offset,disc_id}=>{
            if target_id.is_empty() || target_id.len()>1024 || target_id.chars().any(char::is_control) || offset>100000{return Err(CloudProfileError::InvalidAction)}
            version_list=Some((target_id,offset,disc_id));(route_id,0)
        },
        CloudProfileAction::GoogleSetup { .. } => return Err(CloudProfileError::InvalidAction),
        CloudProfileAction::PublishSnapshotRevision {
            route_id,
            snapshot_id,
            device_identity,
            expected_heads,
        } => {
            return crate::profile_publication::publish_with_backend(
                parent,
                profile_key,
                crate::profile_publication::PublishRequest {
                    route_id,
                    snapshot_id,
                    device_identity,
                    expected_heads,
                },
                cancel,
                progress,
                backend,
            );
        }
        CloudProfileAction::UploadSnapshot {
            route_id,
            snapshot_id,
        } => {
            return crate::profile_snapshot::upload_with_backend(
                parent,
                profile_key,
                &route_id,
                &snapshot_id,
                cancel,
                progress,
                backend,
            );
        }
        CloudProfileAction::RefreshHistory { route_id } => (route_id, 0),
        CloudProfileAction::ResumePublications { route_id, max_jobs } => {
            if !(1..=16).contains(&max_jobs) {
                return Err(CloudProfileError::InvalidAction);
            }
            (route_id, max_jobs)
        }
    };
    if route_id.len() != 32
        || !route_id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return Err(CloudProfileError::InvalidAction);
    }
    progress(CloudProfileEvent::Phase(CloudProfilePhase::OpeningProfile));
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut config, mut revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let route = config
        .cloud_route(&route_id)?
        .filter(|r| r.provider() == "google-drive")
        .ok_or(CloudProfileError::InvalidAction)?;
    let previous = config.cloud_history(&route_id)?;
    let key = config.backup_key()?;
    let pending = if max_jobs > 0 {
        pending_order(&config, &route, &key, &previous)?
    } else {
        Vec::new()
    };
    cancelled(cancel)?;
    progress(CloudProfileEvent::Phase(
        CloudProfilePhase::RefreshingAccount,
    ));
    if backend.refresh_credentials(&mut config, &route, cancel)? {
        // An already verified replacement refresh token must survive cancellation.
        // Finish only this protected commit before stopping any cloud operation.
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
    }
    ensure_current(&store, profile_key, &revision)?;
    cancelled(cancel)?;
    progress(CloudProfileEvent::Phase(CloudProfilePhase::Connecting));
    backend.connect(&route, cancel)?;
    let mut published = 0;
    for intent in pending.into_iter().take(max_jobs as usize) {
        crate::cloud_budget::admit(&config,&route_id,intent.validate_for(&route,&key)?.len() as u64,Some(intent.file_id()),backend,cancel)?;
        cancelled(cancel)?;
        ensure_current(&store, profile_key, &revision)?;
        progress(CloudProfileEvent::Phase(CloudProfilePhase::Publishing));
        let receipt = backend.publish(&intent, &key, cancel, &mut |event| {
            progress(CloudProfileEvent::Transfer(event))
        })?;
        // Persist an independently verified completion even if cancellation arrives
        // immediately afterwards; otherwise the same ID is reconciled on resume.
        config.acknowledge_drive_publication(&receipt)?;
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
        published += 1;
    }
    cancelled(cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    progress(CloudProfileEvent::Phase(CloudProfilePhase::ReadingHistory));
    let observed = backend.discover_with_retry(&previous, &key, cancel, &mut |event| {
        progress(CloudProfileEvent::Transfer(event))
    })?;
    cancelled(cancel)?;
    config.set_cloud_history(&route_id, observed.history())?;
    // Avoid a new full encrypted generation for an unchanged observation.
    let changed = crate::native_json::json_bytes(&previous, 1024 * 1024)
        .map_err(|_| ConfigurationError::InvalidConfiguration)?
        != crate::native_json::json_bytes(observed.history(), 1024 * 1024)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
    if changed {
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
    } else {
        ensure_current(&store, profile_key, &revision)?;
    }
    let (downloaded_snapshot, downloaded_digest)=if let Some(target)=download_target{
        let node=if let Some(id)=download_revision{observed.history().revision_for_review(&target,&id).map_err(|error|if error==CloudHistoryError::InvalidRevision{CloudProfileError::SelectedRevisionUnavailable}else{CloudProfileError::Drive(DriveError::History(error))})?}else{observed.history().download_candidate(&target).map_err(|e|if e==CloudHistoryError::ConflictingHeads{CloudProfileError::Conflict}else{CloudProfileError::Drive(DriveError::History(e))})?.ok_or(CloudProfileError::NoRemoteSnapshot)?};
        let receipt=node.download_receipt(&route).map_err(|e|CloudProfileError::Drive(DriveError::History(e)))?;
        ensure_current(&store,profile_key,&revision)?;cancelled(cancel)?;
        progress(CloudProfileEvent::Phase(CloudProfilePhase::DownloadingSnapshot));
        let downloaded=backend.download_snapshot(&receipt,&parent.join("Downloads-v1"),&key,cancel,&mut |event|progress(CloudProfileEvent::Transfer(event)))?;
        ensure_current(&store,profile_key,&revision)?;cancelled(cancel)?;
        // Carry the authenticated revision's hash to recovery. Re-reading the
        // sidecar later would only identify whatever occupies the path then.
        let path = downloaded.retain_for_review(&node, &key, cancel)?;
        (Some(path), Some(receipt.sha256().to_owned()))
    }else{(None,None)};
    Ok(CloudProfileResult {
        review_versions:version_list.map(|(target,offset,disc)|observed.history().versions_for_library(&target,disc.as_deref(),offset,config.cloud_device_identity()?).map_err(|e|CloudProfileError::Drive(DriveError::History(e)))).transpose()?,
        downloaded_snapshot,
        downloaded_digest,
        setup: None,
        route_id,
        verified_snapshot_file: None,
        published_this_run: published,
        remaining_publications: config.pending_drive_publications(route.id())?.len(),
        history_revisions: observed.history().revision_count(),
        observed_history_files: observed.observed_file_count(),
        profile_sequence: revision.sequence,
    })
}

// Shared status 111 also covers incoming restore failures. Session uploads
// happen after play, so preserve the distinction for the Windows launcher.
pub(crate) fn session_upload_status(error: CloudProfileError) -> u32 {
    match error {
        CloudProfileError::LocalChanged => 130,
        other => status(other),
    }
}

pub(crate) fn status(error: CloudProfileError) -> u32 {
    match error {
        CloudProfileError::Configuration(e) => match e {ConfigurationError::Changed=>5,ConfigurationError::Authentication|ConfigurationError::InvalidKey=>4,ConfigurationError::InvalidConfiguration|ConfigurationError::UnsupportedVersion=>2,ConfigurationError::Busy=>6,_=>3},
        CloudProfileError::MissingAccount => 40,
        CloudProfileError::InvalidAction => 49,
        CloudProfileError::Cancelled => 48,
        CloudProfileError::BrowserUnavailable => 50,
        CloudProfileError::RecoveryKeyNotExported => 52,
        CloudProfileError::Conflict => 55,
        CloudProfileError::Process(crate::ProcessBlock::Running{..})=>11,
        CloudProfileError::Process(crate::ProcessBlock::BindingRequired)=>12,
        CloudProfileError::Process(_)=>13,
        CloudProfileError::LocalChanged=>111,
        CloudProfileError::StorageBudgetExceeded=>110,
        CloudProfileError::Drive(DriveError::StorageFull)
        | CloudProfileError::OAuth(GoogleOAuthError::StorageFull) => 140,
        CloudProfileError::RestoreRequired=>111,
        CloudProfileError::NoRemoteSnapshot => 56,
        CloudProfileError::SelectedRevisionUnavailable => 112,
        CloudProfileError::OAuth(GoogleOAuthError::ClientConfiguration) => 41,
        CloudProfileError::OAuth(
            GoogleOAuthError::ReauthenticationRequired | GoogleOAuthError::OfflineAccessUnavailable,
        ) => 42,
        CloudProfileError::OAuth(
            GoogleOAuthError::Denied
            | GoogleOAuthError::PermissionDenied
            | GoogleOAuthError::InsufficientScope,
        ) => 43,
        CloudProfileError::OAuth(GoogleOAuthError::Unavailable) => 44,
        CloudProfileError::OAuth(GoogleOAuthError::Cancelled) => 48,
        CloudProfileError::OAuth(GoogleOAuthError::TimedOut) => 51,
        CloudProfileError::OAuth(_) => 45,
        CloudProfileError::Drive(DriveError::AuthenticationRequired) => 42,
        CloudProfileError::Drive(DriveError::PermissionDenied) => 43,
        CloudProfileError::Drive(DriveError::Unavailable) => 44,
        CloudProfileError::Drive(DriveError::History(error)) => match error {
            crate::CloudHistoryError::Authentication=>100,
            crate::CloudHistoryError::MissingParents=>101,
            crate::CloudHistoryError::RollbackDetected=>102,
            crate::CloudHistoryError::IdentityChanged=>103,
            crate::CloudHistoryError::RequiredGroup=>104,
            crate::CloudHistoryError::SnapshotMismatch=>105,
            crate::CloudHistoryError::InvalidRevision=>106,
            crate::CloudHistoryError::InvalidHistory=>107,
            crate::CloudHistoryError::HistoryLimit=>108,
            _=>46,
        },
        CloudProfileError::Drive(DriveError::HistoryChanged)=>109,
        CloudProfileError::Drive(
            DriveError::IncompleteHistory,
        ) => 46,
        CloudProfileError::Drive(DriveError::PublicationUncertain) => 47,
        CloudProfileError::Drive(DriveError::CheckpointFailed) => 53,
        CloudProfileError::Drive(DriveError::SessionExpired) => 54,
        CloudProfileError::Drive(DriveError::Cancelled) => 48,
        CloudProfileError::Drive(_) => 45,
    }
}
