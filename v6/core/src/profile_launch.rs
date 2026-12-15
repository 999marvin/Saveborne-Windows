//! Profile-bound owned-tree execution. Local entry points stay offline-only;
//! the trusted cloud entry requires a guarded provider preflight before spawn.
use crate::{
    ConfigurationError, ConfigurationStore, GamePhase, OfflinePlayPolicy, SaveborneConfiguration,
    SessionCheck,
};
use serde::Serialize;
use std::path::Path;
#[derive(Debug, PartialEq, Eq)]
pub enum LaunchExecutionError {
    Cloud(crate::CloudProfileError),
    CloudReviewRequired,
    InterruptedRestore,
    CloudCheckUnavailable,
    IncomingSaveUnavailable,
    CloudSaveWithoutLocalStore,
    Configuration(ConfigurationError),
    UnknownBinding,
    GameFileUnavailable,
    GameFileRepairPendingSync,
    OfflineApprovalRequired,
    PlatformStart,
    StateAfterStart,
    ObservationFailed,
    SourcePlanning,
    Cancelled,
}
// Do not let a local-only retry write into the middle of a restore.
// Older incomplete journals without usable mappings need review first.
fn check_launch_recovery(config: &SaveborneConfiguration, targets: &[String]) -> Result<(), LaunchExecutionError> {
    for job in config.recovery_jobs()?.values() {
        if !matches!(job["status"].as_str(), Some("prepared" | "needs_recovery")) {continue;}
        let mappings = job["mappings"].as_array().filter(|rows| !rows.is_empty())
            .ok_or(LaunchExecutionError::InterruptedRestore)?;
        for mapping in mappings {
            let id = mapping["id"].as_str().filter(|s| !s.is_empty())
                .ok_or(LaunchExecutionError::InterruptedRestore)?;
            if targets.iter().any(|target| target == id) {
                return Err(LaunchExecutionError::InterruptedRestore);
            }
        }
    }
    Ok(())
}
impl From<ConfigurationError> for LaunchExecutionError {
    fn from(e: ConfigurationError) -> Self {
        Self::Configuration(e)
    }
}
#[derive(Serialize)]
pub struct LaunchExecutionResult {
    pub local_only:bool,
    pub cloud_session:bool,
    pub session_id: String,
    pub phase: GamePhase,
    pub exit_code: i32,
}
/// start must own a suspended-spawned process tree before allowing execution.
/// wait blocks on that owned tree, and returns only once ALL processes exit.
/// Errors/Drop must never kill a running game or authorize save capture.
/// A production host must serialize execution for the existing profile through
/// preflight, owned play and postgame capture; BeforePlay is resumable state,
/// not an inter-process lock or permission for simultaneous launches.
pub trait RegisteredGamePlatform {
    fn cloud_progress(&mut self,_event:crate::CloudProfileEvent) {}
    fn start(&mut self, executable: &str, arguments: &[String], directory: &str) -> Result<(), ()>;
    fn wait_tree_exit(&mut self) -> Result<i32, ()>;
    /// Trusted host leases ordinary inputs and destination/journal parents for
    /// the pre-play transaction. Default denies writes for older host ABIs.
    fn pin_preplay_restore(&mut self, _paths: &[(std::path::PathBuf,bool)]) -> Result<(), ()> { Err(()) }
}
pub(crate) fn store_record(
    config: &mut SaveborneConfiguration,
    record: &crate::GameSessionRecord,
) -> Result<(), ConfigurationError> {
    let mut records = config.game_sessions_live()?;
    records
        .save(record.clone())
        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
    config.set_game_sessions(&records)
}
// Merge only this owned session, preserving settings/history edits made while
// its game runs. Brief UI/agent profile access can hold the nonblocking file
// lock at game exit. Retry only bounded persistence, never spawn/wait/network.
fn store_runtime_record(store:&ConfigurationStore,key:&[u8],record:&crate::GameSessionRecord,previous:GamePhase)->Result<(),ConfigurationError>{
    let mut last=ConfigurationError::Changed;
    for attempt in 0..8{
        if attempt>0{std::thread::sleep(std::time::Duration::from_millis(20));}
        let(mut current,revision)=match store.load(key){Ok(Some(value))=>value,Ok(None)=>return Err(ConfigurationError::InvalidStore),Err(ConfigurationError::Busy)=>{last=ConfigurationError::Busy;continue},Err(error)=>return Err(error)};
        let records=current.game_sessions_live()?;let old=records.get(record.id()).ok_or(ConfigurationError::Changed)?;
        if old.phase()!=previous || old.binding_id()!=record.binding_id() || old.launch_binding_fingerprint()!=record.launch_binding_fingerprint() || old.runtime_source_fingerprint()!=record.runtime_source_fingerprint() || old.source_policy_fingerprint()!=record.source_policy_fingerprint() || old.revision()!=record.revision(){return Err(ConfigurationError::Changed)}
        store_record(&mut current,record)?;
        match store.save(&current,key,Some(&revision)){Ok(_)=>return Ok(()),Err(error@ConfigurationError::Changed)|Err(error@ConfigurationError::Busy)=>last=error,Err(error)=>return Err(error)}
    }
    Err(last)
}
/// Called only under the trusted host's exclusive execution lease. A stopped
/// helper's durable record is not proof that its game is still running. Check
/// writers before retaining that interrupted record for review and starting anew.
pub(crate) fn reconcile_interrupted_launch(config:&mut SaveborneConfiguration,binding:&crate::LaunchBinding,resolver:&mut dyn crate::SessionCaptureSources,processes:&mut dyn crate::OperationProcessGuard,cancel:&std::sync::atomic::AtomicBool)->Result<bool,LaunchExecutionError>{
    let mut records=config.game_sessions_live()?;
    let interrupted=records.iter().filter(|r|r.binding_id()==binding.id() && matches!(r.phase(),GamePhase::LaunchReady|GamePhase::Launching|GamePhase::Playing|GamePhase::WaitingForStableSaves)).cloned().collect::<Vec<_>>();
    if interrupted.is_empty(){return Ok(false)}
    if cancel.load(std::sync::atomic::Ordering::Relaxed){return Err(LaunchExecutionError::Cancelled)}
    let pending=crate::rom_library::pending(config,binding.id())?;
    let first= pending.as_ref().filter(|_|interrupted.iter().all(|r|r.runtime_source_fingerprint().is_none()));
    let sources=if let Some(rom)=first{processes.ensure_launch_closed(&rom.game().id,&rom.game().emulator).map_err(|_|LaunchExecutionError::ObservationFailed)?;Vec::new()}else{resolver.resolve(config,binding.target_ids(),cancel).map_err(|_|LaunchExecutionError::SourcePlanning)?};
    if first.is_none() && (sources.len()!=binding.target_ids().len() || sources.iter().any(|s|!binding.target_ids().contains(&s.id))){return Err(LaunchExecutionError::SourcePlanning)}
    for source in &sources{config.authorize_backup_source(source)?;}
    processes.ensure_closed_batch(&sources).map_err(|_|LaunchExecutionError::ObservationFailed)?;
    for mut record in interrupted{
        if matches!(record.phase(),GamePhase::Launching|GamePhase::Playing){
            binding.verify_session_identity(&record).map_err(|_|LaunchExecutionError::ObservationFailed)?;
            if first.is_none(){config.frozen_session_sources(record.id())?.ok_or(LaunchExecutionError::ObservationFailed)?.verify(config,&record,&sources).map_err(|_|LaunchExecutionError::ObservationFailed)?;}
            record.observation_failed().map_err(|_|ConfigurationError::InvalidConfiguration)?;
        }else if record.phase()==GamePhase::WaitingForStableSaves{record.hold_interrupted_capture().map_err(|_|ConfigurationError::InvalidConfiguration)?;}else{record.hold_unstarted().map_err(|_|ConfigurationError::InvalidConfiguration)?;}
        records.save(record).map_err(|_|ConfigurationError::InvalidConfiguration)?;
    }
    if cancel.load(std::sync::atomic::Ordering::Relaxed){return Err(LaunchExecutionError::Cancelled)}
    config.set_game_sessions(&records)?;Ok(true)
}
/// Host pins the existing profile and ancestors. Run off the UI thread. Only an
/// opaque binding ID is accepted; no command or fabricated sync result from IPC.
/// Cloud/peer execution will require a receipt from the actual pre-play worker.
pub fn run_local_profile_game(
    parent: &Path,
    key: &[u8],
    binding_id: &str,
    platform: &mut dyn RegisteredGamePlatform,
) -> Result<LaunchExecutionResult, LaunchExecutionError> {
    run_local(parent, key, binding_id, platform, None,None)
}
/// Local execution with a trusted, frozen source plan committed before spawn.
/// This does not authorize cloud play or expose capture to the normal UI.
pub fn run_local_profile_game_with_sources(
    parent: &Path,
    key: &[u8],
    binding_id: &str,
    platform: &mut dyn RegisteredGamePlatform,
    resolver: &mut dyn crate::SessionCaptureSources,
    processes: &mut dyn crate::OperationProcessGuard,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<LaunchExecutionResult, LaunchExecutionError> {
    run_local(
        parent,
        key,
        binding_id,
        platform,
        Some((resolver, processes, cancel)),
        None,
    )
}
pub(crate) fn run_local(
    parent:&Path,key:&[u8],binding_id:&str,platform:&mut dyn RegisteredGamePlatform,
    planning:Option<(&mut dyn crate::SessionCaptureSources,&mut dyn crate::OperationProcessGuard,&std::sync::atomic::AtomicBool)>,
    cloud:Option<(&mut dyn crate::profile_cloud::CloudBackend,&crate::SnapshotMetadata)>,
)->Result<LaunchExecutionResult,LaunchExecutionError>{run_local_with_mode(parent,key,binding_id,platform,planning,cloud,false)}

pub(crate) fn run_local_with_mode(
    parent: &Path,
    key: &[u8],
    binding_id: &str,
    platform: &mut dyn RegisteredGamePlatform,
    mut planning: Option<(
        &mut dyn crate::SessionCaptureSources,
        &mut dyn crate::OperationProcessGuard,
        &std::sync::atomic::AtomicBool,
    )>,
    mut cloud:Option<(&mut dyn crate::profile_cloud::CloudBackend,&crate::SnapshotMetadata)>,
    local_only:bool,
) -> Result<LaunchExecutionResult, LaunchExecutionError> {
    let cancel = planning.as_ref().map(|(_, _, cancel)| *cancel);
    let cancelled = || cancel.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Relaxed));
    if cancelled() {
        return Err(LaunchExecutionError::Cancelled);
    }
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, mut revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if planning.is_some() && config.promote_pending_rom_binding(binding_id)? {
        revision = store.save_operation(&mut config, key, Some(&revision))?;
    }
    let mut binding = config
        .launch_binding(binding_id)?
        .ok_or(LaunchExecutionError::UnknownBinding)?;
    if crate::rom_library::pending(&config,binding_id)?.is_some_and(|row|row.opt_in_pending()) {
        if planning.is_none(){return Err(LaunchExecutionError::SourcePlanning);}
        if crate::rom_library::activate_pending_opt_in(&mut config,binding_id)?{revision=store.save_operation(&mut config,key,Some(&revision))?;}
    }
    let pending=crate::rom_library::pending(&config,binding_id)?;
    let first=if let Some(rom)=&pending{
        let Some((resolver,processes,cancel))=planning.as_mut()else{return Err(LaunchExecutionError::SourcePlanning)};
        processes.ensure_launch_closed(&rom.game().id,&rom.game().emulator).map_err(|_|LaunchExecutionError::ObservationFailed)?;
        let game=rom.first_save_game(&config,&binding,*resolver,cancel).map_err(|_|LaunchExecutionError::SourcePlanning)?;
        if let Some(game)=&game {
            if config.promote_first_save_binding(binding_id,&game.id,None)? {
                revision=store.save_operation(&mut config,key,Some(&revision))?;
                binding=config.launch_binding(binding_id)?.ok_or(LaunchExecutionError::UnknownBinding)?;
            }
        }
        game.is_none()
    }else{false};
    check_launch_recovery(&config,binding.target_ids())?;
    if let Some((resolver,processes,cancel))=planning.as_mut(){
        if reconcile_interrupted_launch(&mut config,&binding,*resolver,*processes,cancel)?{revision=store.save_operation(&mut config,key,Some(&revision))?;}
    }
    // A ROM is not a restore destination. Check for existing cloud progress
    // before allowing a new save to be created and uploaded after first play.
    let mut verified_empty_history = false;
    if first && !local_only {
        if let (Some(crate::SyncDestination::Cloud { route_id }), Some((backend, _))) =
            (binding.destination(), cloud.as_mut())
        {
            let Some((resolver, processes, cancel)) = planning.as_mut() else {
                return Err(LaunchExecutionError::SourcePlanning);
            };
            crate::profile_cloud::run_with_backend(
                parent, key, crate::CloudProfileAction::RefreshHistory { route_id: route_id.clone() },
                cancel, &mut |event| platform.cloud_progress(event), *backend,
            ).map_err(|error| match error {
                crate::CloudProfileError::Drive(crate::DriveError::Unavailable)
                | crate::CloudProfileError::OAuth(crate::GoogleOAuthError::Unavailable) =>
                    LaunchExecutionError::CloudCheckUnavailable,
                other => LaunchExecutionError::Cloud(other),
            })?;
            let (current, latest) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
            let refreshed = current.launch_binding(binding_id)?.ok_or(LaunchExecutionError::UnknownBinding)?;
            if refreshed.fingerprint() != binding.fingerprint()
                || current.source_policy_fingerprint()? != config.source_policy_fingerprint()?
                || current.backup_key_context()? != config.backup_key_context()?
            {
                return Err(ConfigurationError::Changed.into());
            }
            let rom = crate::rom_library::pending(&current, binding_id)?
                .ok_or(LaunchExecutionError::SourcePlanning)?;
            let game = rom.game();
            processes.ensure_launch_closed(&game.id, &game.emulator)
                .map_err(|_| LaunchExecutionError::ObservationFailed)?;
            if rom.first_save_game(&current, &binding, *resolver, cancel)
                .map_err(|_| LaunchExecutionError::SourcePlanning)?.is_some()
            {
                return Err(LaunchExecutionError::SourcePlanning);
            }
            let history = current.cloud_history(route_id)?;
            let channel = game.id.strip_prefix("dolphin-wii:00010000")
                .map(|suffix| format!("dolphin-wii:00010004{suffix}"));
            if !history.target_heads(&game.id).is_empty()
                || channel.is_some_and(|id| !history.target_heads(&id).is_empty())
            {
                return Err(LaunchExecutionError::CloudSaveWithoutLocalStore);
            }
            // A successful Drive check with no matching revisions is an online
            // first launch. Do not require permission to play offline for it.
            verified_empty_history = true;
            config = current;
            revision = latest;
        }
    }
    // Preparing a launch retires the retry marker before preflight. Keep its
    // exact record in memory only until this attempt can actually start play.
    let prior_login = config.prior_login_hold(&binding);
    let mut record = config.prepare_launch_session(binding_id)?;
    if local_only{let mut records=config.game_sessions_live()?;record=records.approve_local_only(record.id()).map_err(|_|LaunchExecutionError::OfflineApprovalRequired)?;config.set_game_sessions(&records)?;}
    if !first && !local_only && cloud.is_none() && (binding.destination().is_some()
        || record.offline_policy() != OfflinePlayPolicy::AllowPlayAndQueue
    ){
        return Err(LaunchExecutionError::OfflineApprovalRequired);
    }
    if first && !local_only && !verified_empty_history && record.offline_policy()!=OfflinePlayPolicy::AllowPlayAndQueue{return Err(LaunchExecutionError::OfflineApprovalRequired)}
    binding
        .verify_session(&record)
        .map_err(|_| ConfigurationError::Changed)?;
    if !first {if let Some((resolver, processes, cancel)) = planning.as_mut() {
        crate::session_sources::freeze(&mut config, &mut record, *resolver, *processes, cancel)
            .map_err(|error| match error {
                crate::SessionCaptureError::Cancelled => LaunchExecutionError::Cancelled,
                _ => LaunchExecutionError::SourcePlanning,
            })?;
    } if pending.is_some(){crate::rom_library::forget(&mut config,binding_id)?;}}
    let check=if verified_empty_history {
        SessionCheck::Verified
    }else if first || local_only{SessionCheck::DestinationUnavailable}else if let Some((backend,metadata))=cloud.as_mut(){
        let Some((resolver,processes,cancel))=planning.as_mut()else{return Err(LaunchExecutionError::SourcePlanning)};
        store_record(&mut config,&record)?;store.save_operation(&mut config,key,Some(&revision))?;
        let outcome=crate::profile_cloud_launch::before_play(parent,key,&record,metadata,*resolver,*processes,cancel,*backend,platform);
        (config,revision)=store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
        let decision = outcome.and_then(|check| {
            if check == SessionCheck::Conflict || (check == SessionCheck::DestinationUnavailable
                && record.offline_policy() == OfflinePlayPolicy::Hold)
            {
                return Err(LaunchExecutionError::CloudReviewRequired);
            }
            binding.verify_session(&record).map_err(|_| LaunchExecutionError::SourcePlanning)?;
            crate::session_sources::freeze(&mut config, &mut record, *resolver, *processes, cancel)
                .map_err(|_| LaunchExecutionError::SourcePlanning)?;
            Ok(check)
        });
        match decision {
            Ok(check) => check,
            Err(error) => {
                config.finish_refused_preplay(&record)?;
                if let (Some(prior), LaunchExecutionError::Cloud(reason)) = (&prior_login, &error) {
                    // A restore-linked attempt stays in the journal and must
                    // never re-arm a prior upload, even on a sign-in failure.
                    if crate::profile_cloud_launch::needs_google_login(reason)
                        && config.game_sessions_live()?.get(record.id()).is_none()
                    {
                        config.hold_for_google_login(prior);
                    }
                }
                store.save_operation(&mut config, key, Some(&revision))?;
                return Err(error);
            }
        }
    }else{SessionCheck::DestinationUnavailable};
    record
        .after_preplay(check)
        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
    store_record(&mut config, &record)?;
    if record.phase()!=GamePhase::LaunchReady{store.save_operation(&mut config,key,Some(&revision))?;return Err(LaunchExecutionError::CloudReviewRequired)}
    check_launch_recovery(&config,binding.target_ids())?;
    // Record a launch lease BEFORE crossing the irreversible spawn boundary.
    record
        .launch_requested()
        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
    store_record(&mut config, &record)?;
    if cancelled() {
        return Err(LaunchExecutionError::Cancelled);
    }
    let revision = store.save_operation(&mut config, key, Some(&revision))?;
    if cancelled() {
        record
            .launch_failed()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        store_record(&mut config, &record)?;
        store.save_operation(&mut config, key, Some(&revision))?;
        return Err(LaunchExecutionError::Cancelled);
    }
    let command = binding.command();
    if platform.start(command.0, command.1, command.2).is_err() {
        record
            .launch_failed()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        store_record(&mut config, &record)?;
        store.save_operation(&mut config, key, Some(&revision))?;
        return Err(LaunchExecutionError::PlatformStart);
    }
    record
        .game_started()
        .map_err(|_| LaunchExecutionError::StateAfterStart)?;
    if store_runtime_record(&store,key,&record,GamePhase::Launching).is_err(){let _=platform.wait_tree_exit();return Err(LaunchExecutionError::StateAfterStart)}
    let exit = match platform.wait_tree_exit() {
        Ok(code) => code,
        Err(()) => {
            record
                .observation_failed()
                .map_err(|_| LaunchExecutionError::StateAfterStart)?;
            store_runtime_record(&store,key,&record,GamePhase::Playing).map_err(|_| LaunchExecutionError::StateAfterStart)?;
            return Err(LaunchExecutionError::ObservationFailed);
        }
    };
    record
        .game_tree_exited(exit)
        .map_err(|_| LaunchExecutionError::StateAfterStart)?;
    store_runtime_record(&store,key,&record,GamePhase::Playing).map_err(|_| LaunchExecutionError::StateAfterStart)?;
    // The following state requires stability/capture. It is not "synchronized".
    Ok(LaunchExecutionResult {
        local_only,
        cloud_session:!local_only && matches!(binding.destination(),Some(crate::SyncDestination::Cloud{..})),
        session_id: record.id().into(),
        phase: record.phase(),
        exit_code: exit,
    })
}
