//! Provider checks use real guarded captures; a launch ID cannot assert success.
use crate::profile_cloud::CloudBackend;
use crate::profile_cloud_sync::GameSyncResult;
use crate::{
    CloudProfileError, ConfigurationError, ConfigurationStore, GamePhase, GameSessionRecord,
    LaunchExecutionError, OperationProcessGuard, SessionCaptureSources, SessionCheck,
    SnapshotMetadata, SyncDestination,
};
use std::{path::Path, sync::atomic::AtomicBool};
fn route(record: &GameSessionRecord) -> Result<&str, CloudProfileError> {
    match record.destination() {
        Some(SyncDestination::Cloud { route_id }) => Ok(route_id),
        _ => Err(CloudProfileError::InvalidAction),
    }
}
pub(crate) fn needs_google_login(error: &CloudProfileError) -> bool {
    matches!(error, CloudProfileError::MissingAccount
        | CloudProfileError::OAuth(crate::GoogleOAuthError::ReauthenticationRequired)
        | CloudProfileError::Drive(crate::DriveError::AuthenticationRequired))
}
fn transient(error: &CloudProfileError) -> bool {
    matches!(
        error,
        CloudProfileError::Drive(crate::DriveError::Unavailable)
            | CloudProfileError::OAuth(crate::GoogleOAuthError::Unavailable)
    )
}
// A completed capture can protect an incoming restore when every local
// store still matches the authenticated baseline. Always refresh Drive.
fn unchanged_preplay(
    parent: &Path,
    key: &[u8],
    config: &crate::SaveborneConfiguration,
    record: &GameSessionRecord,
    route: &str,
    source: &crate::BackupSource,
    offline_snapshot: &mut Option<String>,
    guard: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
    backend: &mut dyn CloudBackend,
    platform: &mut dyn crate::RegisteredGamePlatform,
) -> Result<Option<GameSyncResult>, CloudProfileError> {
    let sessions = config.game_sessions_live()?;
    let Some(previous) = sessions.iter().filter(|r| {
        matches!(r.phase(), GamePhase::PendingSync | GamePhase::Syncing | GamePhase::Completed)
            && r.binding_id() == record.binding_id()
            && r.destination() == record.destination() && r.target_ids() == record.target_ids()
            && r.launch_binding_fingerprint() == record.launch_binding_fingerprint()
    }).max_by_key(|r| (r.phase() != GamePhase::Completed, r.revision())) else { return Ok(None) };
    let Some(id) = previous.revision().filter(|id| crate::profile_snapshot::valid_ids(route, id))
        else { return Ok(None) };
    if !config.frozen_session_sources(previous.id())?.is_some_and(|plan|
        plan.verify(config, previous, std::slice::from_ref(source)).is_ok())
    {
        return Ok(None);
    }
    let folder = parent.join("Backups/snapshots").join(id);
    let Ok(capture) = crate::preview::SnapshotSession::for_cloud(
        &folder.join("snapshot.enc"), &folder.join("snapshot.enc.sha256"), &config.backup_key()?,
    ) else { return Ok(None) };
    // Independently encrypted archives can represent the same progress. Compare
    // every authenticated member with the verified baseline and its sole head.
    let targets = &capture.preview.targets;
    let groups = &capture.preview.required_groups;
    let Ok(stores) = crate::profile_cloud_sync::sources(config, source.clone(), targets, groups)
        else { return Ok(None) };
    crate::snapshot_source::store_outside_sources(parent, &stores)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    let expected = targets.iter().map(|t| (t.id.clone(), t.content_signature.clone())).collect();
    // A reconnect may have requeued the last exit capture just before launch.
    // Reuse it only while every store still matches. Drive still decides the direction.
    if previous.phase() != GamePhase::Completed {
        match crate::profile_cloud_sync::verify_live(&stores, &expected, guard, cancel) {
            Err(CloudProfileError::LocalChanged) => return Ok(None),
            result => result?,
        }
        *offline_snapshot = Some(id.to_owned());
        return crate::profile_cloud_sync::synchronize_choice(
            parent, key, route, id, source.clone(), cancel,
            &mut |event| platform.cloud_progress(event), guard, backend, None, Some(previous), false,
        ).map(Some);
    }
    let history = config.cloud_history(route)?;
    let Ok(Some(head)) = history.download_candidate(&source.id) else { return Ok(None) };
    let matches = |history: &crate::CloudHistory| {
        targets.iter().all(|t| history.verified_at(t, head.id()))
            && matches!(crate::profile_cloud_sync::plan(history, targets, groups, &expected), Ok(crate::SyncAction::Identical))
    };
    if !matches(&history) { return Ok(None); }
    match crate::profile_cloud_sync::verify_live(&stores, &expected, guard, cancel) {
        Err(CloudProfileError::LocalChanged) => return Ok(None),
        result => result?,
    }
    *offline_snapshot = Some(id.to_owned());
    crate::profile_cloud::run_with_backend(
        parent, key, crate::CloudProfileAction::RefreshHistory { route_id: route.into() },
        cancel, &mut |event| platform.cloud_progress(event), backend,
    )?;
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (current, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if current.source_policy_fingerprint()? != config.source_policy_fingerprint()?
        || current.backup_key_context()? != config.backup_key_context()?
        || current.game_sessions_live()?.get(record.id()) != Some(record)
    {
        return Err(CloudProfileError::LocalChanged);
    }
    let updated = current.cloud_history(route)?;
    let unchanged = matches(&updated);
    if !unchanged && crate::profile_cloud_sync::plan(&updated, targets, groups, &expected)?
        != crate::SyncAction::Receive
    {
        return Ok(None);
    }
    crate::profile_cloud_sync::verify_live(&stores, &expected, guard, cancel)?;
    crate::profile_cloud::ensure_current(&store, key, &revision)?;
    if unchanged {
        return Ok(Some(GameSyncResult {
            state: "synchronized",
            matches_earlier_backup: false,
            local_snapshot: id.into(),
            downloaded_snapshot: None,
            downloaded_digest: None,
            pending_status: None,
        }));
    }
    crate::profile_cloud_sync::download_for_review(
        parent, key, route, id, source.id.clone(), cancel,
        &mut |event| platform.cloud_progress(event), backend,
    ).map(Some)
}

pub(crate) fn before_play(
    parent: &Path,
    key: &[u8],
    record: &GameSessionRecord,
    metadata: &SnapshotMetadata,
    resolver: &mut dyn SessionCaptureSources,
    guard: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
    backend: &mut dyn CloudBackend,
    platform: &mut dyn crate::RegisteredGamePlatform,
) -> Result<SessionCheck, LaunchExecutionError> {
    let route = route(record).map_err(LaunchExecutionError::Cloud)?;
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (config, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let sources = resolver
        .resolve(&config, record.target_ids(), cancel)
        .map_err(|_| LaunchExecutionError::SourcePlanning)?;
    if sources.len() != 1 {
        return Err(LaunchExecutionError::SourcePlanning);
    }
    config
        .frozen_session_sources(record.id())?
        .ok_or(LaunchExecutionError::SourcePlanning)?
        .verify(&config, record, &sources)
        .map_err(|_| LaunchExecutionError::SourcePlanning)?;
    let mut offline_snapshot = None;
    let attempt = match unchanged_preplay(
        parent, key, &config, record, route, &sources[0], &mut offline_snapshot,
        guard, cancel, backend, platform,
    ) {
        Ok(Some(result)) => Ok(result),
        Err(error) => Err(error),
        Ok(None) => {
            let snapshot = crate::create_guarded_local_snapshot(
                &parent.join("Backups"),
                &sources,
                SnapshotMetadata {
                    created_at: metadata.created_at.clone(),
                    device: metadata.device.clone(),
                    app_version: metadata.app_version.clone(),
                },
                &config.backup_key()?,
                guard,
                cancel,
            )
            .map_err(|_| LaunchExecutionError::SourcePlanning)?;
            offline_snapshot = Some(snapshot.id.clone());
            crate::profile_cloud_sync::synchronize(
                parent,
                key,
                route,
                &snapshot.id,
                sources[0].clone(),
                cancel,
                &mut |event| platform.cloud_progress(event),
                guard,
                backend,
            )
        }
    };
    let result = match attempt {
        Ok(result) => result,
        Err(error) if transient(&error) => {
            // The refresh may have succeeded before the download failed. Do
            // not silently start from an older save, even on an offline retry.
            let id = offline_snapshot.ok_or(LaunchExecutionError::SourcePlanning)?;
            let (current, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
            if current.source_policy_fingerprint()? != config.source_policy_fingerprint()?
                || current.backup_key_context()? != config.backup_key_context()?
                || current.game_sessions_live()?.get(record.id()) != Some(record)
            {
                return Err(LaunchExecutionError::SourcePlanning);
            }
            let folder = parent.join("Backups/snapshots").join(id);
            let capture = crate::preview::SnapshotSession::for_cloud(
                &folder.join("snapshot.enc"), &folder.join("snapshot.enc.sha256"),
                &current.backup_key()?,
            ).map_err(|_| LaunchExecutionError::SourcePlanning)?;
            let targets = &capture.preview.targets;
            let groups = &capture.preview.required_groups;
            let stores = crate::profile_cloud_sync::sources(&current, sources[0].clone(), targets, groups)
                .map_err(LaunchExecutionError::Cloud)?;
            let expected = targets.iter().map(|t| (t.id.clone(), t.content_signature.clone())).collect();
            let action = crate::profile_cloud_sync::plan(
                &current.cloud_history(route)?, targets, groups, &expected,
            ).map_err(LaunchExecutionError::Cloud)?;
            if action == crate::SyncAction::Receive {
                return Err(LaunchExecutionError::IncomingSaveUnavailable);
            }
            if !matches!(action, crate::SyncAction::Send | crate::SyncAction::Identical) {
                return Ok(SessionCheck::Conflict);
            }
            if record.offline_policy() == crate::OfflinePlayPolicy::Hold {
                return Err(LaunchExecutionError::CloudCheckUnavailable);
            }
            crate::profile_cloud_sync::verify_live(&stores, &expected, guard, cancel)
                .map_err(LaunchExecutionError::Cloud)?;
            crate::profile_cloud::ensure_current(&store, key, &revision)
                .map_err(LaunchExecutionError::Cloud)?;
            return Ok(SessionCheck::DestinationUnavailable);
        }
        Err(error) => return Err(LaunchExecutionError::Cloud(error)),
    };
    if result.state=="synchronized"{return Ok(SessionCheck::Verified);}
    #[cfg(feature="experimental-restore")]
    if result.state=="review_download" && config.launch_binding(record.binding_id())?.is_some_and(|b|b.receive_before_play()){
        let downloaded=result.downloaded_snapshot.ok_or(LaunchExecutionError::CloudReviewRequired)?;
        crate::preplay_receive::apply(parent,key,route,record,&result.local_snapshot,Path::new(&downloaded),sources[0].clone(),cancel,guard,backend,platform).map_err(LaunchExecutionError::Cloud)?;
        let current=store.load(key)?.ok_or(ConfigurationError::InvalidStore)?.0;
        let received=crate::create_guarded_local_snapshot(&parent.join("Backups"),&sources,SnapshotMetadata{created_at:metadata.created_at.clone(),device:metadata.device.clone(),app_version:metadata.app_version.clone()},&current.backup_key()?,guard,cancel).map_err(|_|LaunchExecutionError::SourcePlanning)?;
        let checked=crate::profile_cloud_sync::synchronize(parent,key,route,&received.id,sources[0].clone(),cancel,&mut |event|platform.cloud_progress(event),guard,backend).map_err(LaunchExecutionError::Cloud)?;
        return Ok(if checked.state=="synchronized"{SessionCheck::Verified}else{SessionCheck::Conflict});
    }
    #[cfg(not(feature="experimental-restore"))]
    let _=platform;
    Ok(SessionCheck::Conflict)
}
#[derive(serde::Serialize)]
pub(crate) struct FinishedSession {
    pub session_id: String,
    pub state: &'static str,
}
pub(crate) fn finish_session(
    parent: &Path,
    key: &[u8],
    session: &str,
    resolver: &mut dyn SessionCaptureSources,
    guard: &mut dyn OperationProcessGuard,
    cancel: &AtomicBool,
    backend: &mut dyn CloudBackend,
    progress: &mut dyn FnMut(crate::CloudProfileEvent),
) -> Result<FinishedSession, CloudProfileError> {
    crate::profile_snapshot::cancelled(cancel)?;
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut record = config
        .game_sessions_live()?
        .get(session)
        .cloned()
        .ok_or(CloudProfileError::InvalidAction)?;
    let route = route(&record)?.to_owned();
    if record.phase() == GamePhase::Completed {
        return Ok(FinishedSession {
            session_id: session.into(),
            state: "completed",
        });
    }
    if !matches!(record.phase(), GamePhase::PendingSync | GamePhase::Syncing) {
        return Err(CloudProfileError::InvalidAction);
    }
    let binding = config
        .launch_binding(record.binding_id())?
        .ok_or(CloudProfileError::InvalidAction)?;
    binding
        .verify_session_identity(&record)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    let sources = resolver
        .resolve(&config, record.target_ids(), cancel)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    if sources.len() != 1 {
        return Err(CloudProfileError::InvalidAction);
    }
    config
        .frozen_session_sources(session)?
        .ok_or(CloudProfileError::LocalChanged)?
        .verify(&config, &record, &sources)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    let snapshot = record
        .revision()
        .ok_or(CloudProfileError::InvalidAction)?
        .to_owned();
    if record.phase() == GamePhase::PendingSync {
        record
            .begin_sync_for(&SyncDestination::Cloud {
                route_id: route.clone(),
            })
            .map_err(|_| CloudProfileError::InvalidAction)?;
        crate::profile_launch::store_record(&mut config, &record)?;
        store.save_operation(&mut config, key, Some(&revision))?;
    }
    let result = crate::profile_cloud_sync::synchronize(
        parent,
        key,
        &route,
        &snapshot,
        sources[0].clone(),
        cancel,
        progress,
        guard,
        backend,
    );
    let check = match &result {
        Ok(result) if result.state == "synchronized" => SessionCheck::Verified,
        Ok(_) => SessionCheck::Conflict,
        Err(error)
            if transient(error)
                // Retry a retained, verified post-game capture against a fresh
                // authenticated history later. Pre-play still refuses this case.
                || matches!(error,CloudProfileError::Drive(crate::DriveError::HistoryChanged))
                || matches!(
                    error,
                    CloudProfileError::Cancelled | CloudProfileError::StorageBudgetExceeded
                    | CloudProfileError::Drive(crate::DriveError::StorageFull)
                    | CloudProfileError::OAuth(crate::GoogleOAuthError::StorageFull)
                ) =>
        {
            SessionCheck::DestinationUnavailable
        }
        Err(_) => SessionCheck::ValidationFailed,
    };
    let (mut current, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let current_record = current
        .game_sessions_live()?
        .get(session)
        .cloned()
        .ok_or(CloudProfileError::LocalChanged)?;
    if current_record.phase() != GamePhase::Syncing
        || current_record.revision() != record.revision()
        || current_record.runtime_source_fingerprint() != record.runtime_source_fingerprint()
    {
        return Err(CloudProfileError::LocalChanged);
    }
    let unchanged = current
        .launch_binding(record.binding_id())?
        .is_some_and(|binding| binding.verify_session_identity(&record).is_ok())
        && current
            .frozen_session_sources(session)?
            .is_some_and(|plan| plan.verify(&current, &record, &sources).is_ok());
    record
        .finish_sync(if unchanged {
            check
        } else {
            SessionCheck::ValidationFailed
        })
        .map_err(|_| CloudProfileError::InvalidAction)?;
    crate::profile_launch::store_record(&mut current, &record)?;
    if unchanged && result.as_ref().is_err_and(needs_google_login) {
        current.hold_for_google_login(&record);
    }
    store.save_operation(&mut current, key, Some(&revision))?;
    result?;
    Ok(FinishedSession {
        session_id: session.into(),
        state: if record.phase() == GamePhase::Completed {
            "completed"
        } else {
            "held"
        },
    })
}
