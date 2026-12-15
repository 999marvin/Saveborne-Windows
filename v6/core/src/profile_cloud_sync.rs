//! One verified game bundle and guarded cloud decision, with retained recovery data.
use crate::profile_cloud::{CloudBackend, ensure_current, run_with_backend};
use crate::profile_snapshot::{cancelled, valid_ids};
use crate::{
    BackupSource, CloudProfileAction, CloudProfileError, CloudProfileEvent, ConfigurationError,
    ConfigurationStore, DriveError, OperationProcessGuard, SaveborneConfiguration, SyncAction,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::AtomicBool,
};
#[cfg(feature="experimental-restore")]
mod choice;
#[cfg(feature="experimental-restore")]
pub(crate) use choice::resolve_cloud;
#[cfg(not(feature="experimental-restore"))]
pub(crate) fn resolve_cloud(_parent:&Path,_key:&[u8],_route:&str,_snapshot:&str,_source:BackupSource,_revision:String,_heads:BTreeMap<String,BTreeSet<String>>,_cancel:&AtomicBool,_progress:&mut dyn FnMut(CloudProfileEvent),_guard:&mut dyn OperationProcessGuard,_backend:&mut dyn CloudBackend,_platform:&mut dyn crate::RegisteredGamePlatform)->Result<GameSyncResult,CloudProfileError>{Err(CloudProfileError::RestoreRequired)}

#[derive(serde::Serialize)]
pub(crate) struct GameSyncResult {
    pub state: &'static str,
    pub matches_earlier_backup: bool,
    pub local_snapshot: String,
    pub downloaded_snapshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloaded_digest: Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub pending_status: Option<u32>,
}
pub(crate) fn mark_verified_status(config:&mut SaveborneConfiguration,game_id:&str,route:&str,sequence:u64)->Result<bool,CloudProfileError>{
    let mut changed = false;
    let mut statuses=crate::launch_settings::status_rows(config)?;
    for binding in config.launch_bindings()?.into_values().map(crate::LaunchBinding) {
        if binding.target_ids().iter().any(|id| id == game_id)
            && matches!(binding.destination(), Some(crate::SyncDestination::Cloud { route_id }) if route_id == route)
            && let Some(row) = statuses.get_mut(binding.id())
        {
            changed |= row.stage != 5 || row.code != 0 || row.acknowledged;
            row.stage = 5;
            row.code = 0;
            row.sequence = sequence;
            row.acknowledged = false;
        }
    }
    config.set_launch_status_rows(&statuses)?;Ok(changed)
}
pub(crate) fn sources(
    config: &SaveborneConfiguration,
    mut source: BackupSource,
    targets: &[crate::TargetPreview],
    groups: &[crate::SnapshotGroup],
) -> Result<Vec<BackupSource>, CloudProfileError> {
    config.authorize_backup_source(&source)?;
    if source.paired_store.is_some() && source.rating_companion.is_some() {
        return Err(CloudProfileError::InvalidAction);
    }
    let mut resolved = vec![];
    if let Some((path, suffix, kind, group_kind, emulator)) = source
        .paired_store
        .take()
        .map(|p| {
            (
                p,
                "nand",
                "DIR",
                "wiicompiled-stores-v1",
                source.emulator.clone(),
            )
        })
        .or_else(|| {
            source.rating_companion.take().map(|p| {
                (
                    p,
                    "rrrating",
                    "FILE",
                    "retro-rewind-pair-v1",
                    "Retro Rewind companion".into(),
                )
            })
        })
    {
        if source.id != "dolphin:retrorewind"
            || suffix == "nand" && (source.emulator != "WiiCompiled" || source.kind != "DIR")
        {
            return Err(CloudProfileError::InvalidAction);
        }
        let id = format!("saveborne-companion:{}:{suffix}", source.id);
        let bound = config
            .path_override(&id)
            .ok_or(CloudProfileError::InvalidAction)?;
        if crate::discovery_fs::path_key(Path::new(bound)) != crate::discovery_fs::path_key(&path) {
            return Err(CloudProfileError::LocalChanged);
        }
        if groups.len() != 1
            || groups[0].kind != group_kind
            || groups[0].targets.iter().cloned().collect::<BTreeSet<_>>()
                != BTreeSet::from([source.id.clone(), id.clone()])
        {
            return Err(CloudProfileError::InvalidAction);
        }
        resolved.push(BackupSource {
            id,
            name: "Companion save store".into(),
            emulator,
            kind: kind.into(),
            path,
            enabled: true,
            rating_companion: None,
            paired_store: None,
        });
    } else if !groups.is_empty() || source.id == "dolphin:retrorewind" {
        return Err(CloudProfileError::InvalidAction);
    }
    resolved.push(source);
    if resolved.len() != targets.len() {
        return Err(CloudProfileError::InvalidAction);
    }
    for source in &resolved {
        config.authorize_backup_source(source)?;
        crate::discovery_fs::checked_local_path(&source.path)
            .map_err(|_| CloudProfileError::LocalChanged)?;
        if !targets
            .iter()
            .any(|t| t.id == source.id && t.kind == source.kind && t.emulator == source.emulator)
        {
            return Err(CloudProfileError::InvalidAction);
        }
    }
    Ok(resolved)
}
pub(crate) fn verify_live(
    sources: &[BackupSource],
    expected: &BTreeMap<String, String>,
    guard: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
) -> Result<(), CloudProfileError> {
    cancelled(cancel)?;
    guard
        .ensure_closed_batch(sources)
        .map_err(CloudProfileError::Process)?;
    for source in sources {
        let signature = crate::legacy_content_signature(source, cancel).map_err(|e| {
            if e == crate::BackupError::Cancelled {
                CloudProfileError::Cancelled
            } else {
                CloudProfileError::LocalChanged
            }
        })?;
        if expected.get(&source.id) != Some(&signature) {
            return Err(CloudProfileError::LocalChanged);
        }
    }
    guard
        .ensure_closed_batch(sources)
        .map_err(CloudProfileError::Process)?;
    cancelled(cancel)
}
pub(crate) fn plan(
    history: &crate::CloudHistory,
    targets: &[crate::TargetPreview],
    groups: &[crate::SnapshotGroup],
    expected: &BTreeMap<String, String>,
) -> Result<SyncAction, CloudProfileError> {
    let planned = if let Some(group) = groups.first() {
        history.plan_group(group, Some(expected)).map(|p|history.resolve_save_dates(p,&targets.iter().collect::<Vec<_>>()))
    } else {
        history.plan(
            &targets[0].id,
            expected.get(&targets[0].id).map(String::as_str),
        ).map(|p|history.resolve_save_dates(p,&[&targets[0]]))
    }
    .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
    // A brand-new installation can have a valid per-title directory but no
    // files yet. Its authenticated payload, not a date or directory name, proves
    // that no local save exists. Never reinterpret deletion after a common point
    // or choose between branches. The usual live checks and all-store transaction
    // still retain that empty directory and revalidate the destination/history.
    if planned.action == SyncAction::Conflict && !targets.is_empty()
        && targets.iter().all(|target| target.kind == "DIR"
            && target.payload.as_ref().is_some_and(|payload| payload.files == 0)
            && !history.has_verified_target(&target.id)) {
        let initial = if let Some(group) = groups.first() {
            history.plan_group(group, None)
        } else {
            history.plan(&targets[0].id, None)
        }.map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
        if initial.action == SyncAction::Receive && initial.heads.len() == 1 {
            return Ok(SyncAction::Receive);
        }
    }
    Ok(planned.action)
}
// Retain the capture and its frozen plan for either outcome.
fn finish_uploads(
    records: &mut crate::GameSessions,
    outcome: crate::SessionCheck,
    selected: impl Fn(&crate::GameSessionRecord) -> bool,
) -> Result<bool, CloudProfileError> {
    let mut changed = false;
    let pending = records
        .iter()
        .filter(|record| {
            selected(record)
                && matches!(
                    record.phase(),
                    crate::GamePhase::PendingSync | crate::GamePhase::Syncing
                )
        })
        .cloned()
        .collect::<Vec<_>>();
    for mut record in pending {
        if record.phase() == crate::GamePhase::PendingSync {
            let destination = record
                .destination()
                .cloned()
                .ok_or(CloudProfileError::Conflict)?;
            record
                .begin_sync_for(&destination)
                .map_err(|_| CloudProfileError::Conflict)?;
            records
                .save(record.clone())
                .map_err(|_| CloudProfileError::Conflict)?;
        }
        record
            .finish_sync(outcome)
            .map_err(|_| CloudProfileError::Conflict)?;
        records
            .save(record)
            .map_err(|_| CloudProfileError::Conflict)?;
        changed = true;
    }
    Ok(changed)
}

// An idle sync takes a fresh snapshot. Only an authenticated exit capture
// for the same vault, sources and complete content can share its result.
pub(crate) fn matching_pending_uploads(
    parent: &Path,
    config: &SaveborneConfiguration,
    route: &str,
    primary: &BackupSource,
    expected: &BTreeMap<String, String>,
    backup_key: &[u8],
) -> Result<Vec<crate::GameSessionRecord>, CloudProfileError> {
    let sessions = config.game_sessions_live()?;
    let mut matched = Vec::new();
    for row in sessions.iter().filter(|row| {
        (row.phase() == crate::GamePhase::PendingSync
            || (row.phase() == crate::GamePhase::ReviewRequired
                && config.login_hold_id(&primary.id) == Some(row.id())))
            && row.target_ids() == std::slice::from_ref(&primary.id)
            && matches!(row.destination(), Some(crate::SyncDestination::Cloud { route_id }) if route_id == route)
    }) {
        let Some(id) = row.revision().filter(|id| valid_ids(route, id)) else { continue };
        if !config.launch_binding(row.binding_id())?.is_some_and(|b| b.verify_session_identity(row).is_ok())
            || !config.frozen_session_sources(row.id())?.is_some_and(|plan|
                plan.verify(config, row, std::slice::from_ref(primary)).is_ok())
        {
            continue;
        }
        let folder = parent.join("Backups/snapshots").join(id);
        let Ok(queued) = crate::preview::SnapshotSession::for_cloud(
            &folder.join("snapshot.enc"), &folder.join("snapshot.enc.sha256"), backup_key,
        ) else { continue };
        let preview = &queued.preview;
        if preview.targets.len() == expected.len()
            && preview.targets.iter().all(|t| expected.get(&t.id) == Some(&t.content_signature))
            && sources(config, primary.clone(), &preview.targets, &preview.required_groups).is_ok()
        {
            matched.push(row.clone());
        }
    }
    Ok(matched)
}

pub(crate) fn synchronize(
    parent: &Path,
    key: &[u8],
    route: &str,
    snapshot: &str,
    source: BackupSource,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    guard: &mut dyn OperationProcessGuard,
    backend: &mut dyn CloudBackend,
) -> Result<GameSyncResult, CloudProfileError> {
    synchronize_choice(parent, key, route, snapshot, source, cancel, progress, guard, backend, None, None, false)
}

pub(crate) fn download_for_review(
    parent: &Path,
    key: &[u8],
    route: &str,
    snapshot: &str,
    game_id: String,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<GameSyncResult, CloudProfileError> {
    let downloaded = run_with_backend(
        parent, key,
        CloudProfileAction::DownloadGameSnapshot {
            route_id: route.into(),
            target_id: game_id,
        },
        cancel, progress, backend,
    )?;
    Ok(GameSyncResult {
        state: "review_download",
        matches_earlier_backup: false,
        local_snapshot: snapshot.into(),
        downloaded_snapshot: downloaded.downloaded_snapshot,
        downloaded_digest: downloaded.downloaded_digest,
        pending_status: None,
    })
}

pub(crate) fn synchronize_choice(
    parent: &Path,
    key: &[u8],
    route: &str,
    snapshot: &str,
    source: BackupSource,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    guard: &mut dyn OperationProcessGuard,
    backend: &mut dyn CloudBackend,
    local_choice: Option<&SaveborneConfiguration>,
    resuming: Option<&crate::GameSessionRecord>,
    idle_sync: bool,
) -> Result<GameSyncResult, CloudProfileError> {
    cancelled(cancel)?;
    if !valid_ids(route, snapshot) {
        return Err(CloudProfileError::InvalidAction);
    }
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (config, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if let Some(record) = resuming {
        if local_choice.is_some() || record.revision() != Some(snapshot)
            || record.target_ids() != std::slice::from_ref(&source.id)
            || !matches!(record.destination(), Some(crate::SyncDestination::Cloud { route_id }) if route_id == route)
            || config.game_sessions_live()?.get(record.id()) != Some(record)
            || !config.frozen_session_sources(record.id())?.is_some_and(|plan|
                plan.verify(&config, record, std::slice::from_ref(&source)).is_ok())
        {
            return Err(CloudProfileError::LocalChanged);
        }
    }
    let policy = config.source_policy_fingerprint()?;
    let backup_key = config.backup_key()?;
    let directory = parent.join("Backups").join("snapshots").join(snapshot);
    let capture = crate::preview::SnapshotSession::for_cloud(
        &directory.join("snapshot.enc"),
        &directory.join("snapshot.enc.sha256"),
        &backup_key,
    )
    .map_err(|_| DriveError::VerificationFailed)?;
    let targets = &capture.preview.targets;
    let groups = &capture.preview.required_groups;
    if targets.is_empty() {
        return Err(CloudProfileError::InvalidAction);
    }
    let game_id = source.id.clone();
    let sources = sources(&config, source.clone(), targets, groups)?;
    crate::snapshot_source::store_outside_sources(parent, &sources)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    let expected = targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect::<BTreeMap<_, _>>();
    verify_live(&sources, &expected, guard, cancel)?;
    run_with_backend(
        parent,
        key,
        CloudProfileAction::RefreshHistory {
            route_id: route.into(),
        },
        cancel,
        progress,
        backend,
    )?;
    let (current, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if current.source_policy_fingerprint() != Ok(policy.clone())
        || current.backup_key_context() != config.backup_key_context()
    {
        return Err(CloudProfileError::LocalChanged);
    }
    let history = current.cloud_history(route)?;
    let mut action = plan(&history, targets, groups, &expected)?;
    // A local-only setup session can create a newer, blank first save. A
    // timestamp alone must never publish it over unrelated cloud progress.
    if action == SyncAction::Send && local_choice.is_none()
        && targets.iter().any(|t| !history.has_verified_target(&t.id)
            && !history.target_heads(&t.id).is_empty())
        && current.game_sessions_live()?.iter().any(|session| session.local_only()
            && session.target_ids().contains(&game_id)
            && matches!(session.destination(), Some(crate::SyncDestination::Cloud { route_id }) if route_id == route))
    {
        action = SyncAction::Conflict;
    }
    let mut result = GameSyncResult {
        state: "conflict",
        matches_earlier_backup: action == SyncAction::Conflict && history.matches_earlier_backup(
            &history.target_heads(&game_id), &targets.iter().collect::<Vec<_>>(),
        ),
        local_snapshot: snapshot.into(),
        downloaded_snapshot: None,
        downloaded_digest: None,
        pending_status: None,
    };
    match action {
        SyncAction::Conflict => return Ok(result),
        SyncAction::Receive => {
            return download_for_review(parent, key, route, snapshot, game_id, cancel, progress, backend);
        }
        SyncAction::Send => {
            crate::profile_publication::publish_game_with_backend(
                parent, key, route, snapshot, &game_id, cancel, progress, backend,
            )?;
        }
        SyncAction::Identical => {}
        _ => return Err(CloudProfileError::InvalidAction),
    }
    // Neither an immutable upload nor its receipt proves that the live save is
    // still that version. Verify again under current process policy before CAS.
    let (mut current, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if current.source_policy_fingerprint() != Ok(policy)
        || current.backup_key_context() != config.backup_key_context()
    {
        return Err(CloudProfileError::LocalChanged);
    }
    for source in &sources {
        current.authorize_backup_source(source)?;
    }
    verify_live(&sources, &expected, guard, cancel)?;
    let mut history = current.cloud_history(route)?;
    if plan(&history, targets, groups, &expected)? != SyncAction::Identical {
        return Err(CloudProfileError::Conflict);
    }
    let mut queue_changed = false;
    if idle_sync {
        let mut pending = matching_pending_uploads(parent, &config, route, &source, &expected, &backup_key)?;
        for row in &mut pending {
            if row.phase() == crate::GamePhase::ReviewRequired {
                *row = current.resume_matching_login_hold(row)?;
            }
        }
        if !pending.is_empty() {
            let mut records = current.game_sessions_live()?;
            queue_changed = finish_uploads(&mut records, crate::SessionCheck::Verified, |row| {
                pending.contains(row)
            })?;
            if queue_changed {
                current.set_game_sessions(&records)?;
            }
        }
    }
    let status_changed = mark_verified_status(&mut current, &game_id, route, revision.sequence.saturating_add(1))?;
    // SmartSync still authenticated the snapshot, refreshed Drive and verified
    // every live source twice. Avoid a new encrypted generation just to bump
    // the display sequence. Never skip a session transition or user choice.
    if action == SyncAction::Identical && resuming.is_none() && local_choice.is_none()
        && !queue_changed && !status_changed && expected.iter().all(|(id, sig)| history.baseline_is_current(id, sig))
    {
        ensure_current(&store, key, &revision)?;
        cancelled(cancel)?;
        result.state = "synchronized";
        return Ok(result);
    }
    if let Some(group) = groups.first() {
        history.record_group_verified(
            group,
            &history.target_heads(&game_id),
            &expected,
            &expected,
            &expected,
        )
    } else {
        history.record_verified(
            &game_id,
            &history.target_heads(&game_id),
            &expected[&game_id],
            &expected[&game_id],
            &expected[&game_id],
        )
    }
    .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
    current.set_cloud_history(route, &history)?;
    if let Some(previous) = resuming {
        let mut records = current.game_sessions_live()?;
        if !finish_uploads(&mut records, crate::SessionCheck::Verified, |row| row == previous)? {
            return Err(CloudProfileError::LocalChanged);
        }
        current.set_game_sessions(&records)?;
    }
    // Only an explicit local choice supersedes old queued uploads. Commit
    // this with the verified history, never before publication or on failure.
    if let Some(reviewed) = local_choice {
        if reviewed.source_policy_fingerprint()? != current.source_policy_fingerprint()?
            || reviewed.backup_key_context()? != current.backup_key_context()?
        {
            return Err(CloudProfileError::LocalChanged);
        }
        let before = reviewed.game_sessions_live()?;
        let mut records = current.game_sessions_live()?;
        if finish_uploads(&mut records, crate::SessionCheck::ValidationFailed, |record| {
            record.target_ids() == std::slice::from_ref(&game_id)
                && matches!(record.destination(), Some(crate::SyncDestination::Cloud { route_id }) if route_id == route)
                && before.get(record.id()) == Some(record)
        })? {
            current.set_game_sessions(&records)?;
        }
    }
    ensure_current(&store, key, &revision)?;
    cancelled(cancel)?;
    store.save_operation(&mut current, key, Some(&revision))?;
    result.state = "synchronized";
    Ok(result)
}

/// Same guarded decision as pre-play, with automatic idle receive only when the
/// native host supplies its destination-pin capability. Legacy callers review.
pub(crate) fn synchronize_automatic(parent:&Path,key:&[u8],route:&str,snapshot:&str,source:BackupSource,cancel:&AtomicBool,progress:&mut dyn FnMut(CloudProfileEvent),guard:&mut dyn OperationProcessGuard,backend:&mut dyn CloudBackend,platform:Option<&mut dyn crate::RegisteredGamePlatform>)->Result<GameSyncResult,CloudProfileError>{
    let mut result=synchronize_choice(parent,key,route,snapshot,source.clone(),cancel,progress,guard,backend,None,None,true)?;
    #[cfg(feature="experimental-restore")]
    if result.state=="review_download" {if let Some(platform)=platform{let downloaded=result.downloaded_snapshot.as_ref().ok_or(CloudProfileError::RestoreRequired)?;let mut committed=false;let mut started=false;
        match crate::preplay_receive::apply_idle(parent,key,route,snapshot,Path::new(downloaded),source,cancel,guard,backend,platform,&mut committed,&mut started){
            Ok(())=>{result.state="synchronized";result.downloaded_snapshot=None;result.downloaded_digest=None;}
            Err(error) if committed || started=>{result.state=if committed{"restored_pending_cloud"}else{"restore_needs_recovery"};result.pending_status=Some(crate::profile_cloud::status(error));}
            Err(error)=>return Err(error),
        }
    }}
    #[cfg(not(feature="experimental-restore"))]
    let _=platform;
    Ok(result)
}

/// Explicit user choice, bound to the exact cloud heads shown for this complete
/// game bundle. Publish a child retaining all reviewed parents, never delete.
pub(crate) fn resolve_local(parent:&Path,key:&[u8],route:&str,snapshot:&str,source:BackupSource,expected_heads:BTreeMap<String,BTreeSet<String>>,cancel:&AtomicBool,progress:&mut dyn FnMut(CloudProfileEvent),guard:&mut dyn OperationProcessGuard,backend:&mut dyn CloudBackend)->Result<GameSyncResult,CloudProfileError>{
    cancelled(cancel)?;if !valid_ids(route,snapshot) || expected_heads.is_empty(){return Err(CloudProfileError::InvalidAction)}
    let store=ConfigurationStore::open_for_sync(parent)?;let(config,_)=store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let policy=config.source_policy_fingerprint()?;let context=config.backup_key_context()?;
    let directory=parent.join("Backups/snapshots").join(snapshot);let capture=crate::preview::SnapshotSession::for_cloud(&directory.join("snapshot.enc"),&directory.join("snapshot.enc.sha256"),&config.backup_key()?).map_err(|_|DriveError::VerificationFailed)?;
    let resolved=sources(&config,source.clone(),&capture.preview.targets,&capture.preview.required_groups)?;
    if expected_heads.len()!=resolved.len() || resolved.iter().any(|s|!expected_heads.contains_key(&s.id)){return Err(CloudProfileError::InvalidAction)}
    let expected=capture.preview.targets.iter().map(|t|(t.id.clone(),t.content_signature.clone())).collect::<BTreeMap<_,_>>();
    let mut verify=||{let(current,_)=store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;if current.source_policy_fingerprint()?!=policy || current.backup_key_context()?!=context{return Err(CloudProfileError::LocalChanged)}for source in &resolved{current.authorize_backup_source(source)?;}verify_live(&resolved,&expected,guard,cancel)};
    verify()?;
    crate::profile_publication::publish_explicit_local(parent,key,crate::profile_publication::PublishRequest{route_id:route.into(),snapshot_id:snapshot.into(),device_identity:None,expected_heads},cancel,progress,backend,&mut verify)?;
    let result=synchronize_choice(parent,key,route,snapshot,source,cancel,progress,guard,backend,Some(&config),None,false)?;
    if result.state!="synchronized"{return Err(CloudProfileError::Conflict)}Ok(result)
}
