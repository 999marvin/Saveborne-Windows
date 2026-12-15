//! Guarded incoming saves: authenticated payload, retained local capture and the
//! existing all-target transaction for pre-play, idle sync and explicit choices.
use crate::profile_cloud::{CloudBackend, ensure_current, run_with_backend};
use crate::profile_cloud_sync::{plan, sources, verify_live};
use crate::restore::{PreparedRestore, RestoreError, RestoreMapping};
use crate::{
    BackupSource, CloudProfileError, ConfigurationError, ConfigurationStore, GamePhase,
    GameSessionRecord, OperationProcessGuard, RegisteredGamePlatform, SaveborneConfiguration,
    SyncAction,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap,BTreeSet},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

fn session_current(
    config: &SaveborneConfiguration,
    record: &GameSessionRecord,
    primary: &BackupSource,
) -> Result<(), CloudProfileError> {
    let binding = config
        .launch_binding(record.binding_id())?
        .ok_or(CloudProfileError::LocalChanged)?;
    if !binding.receive_before_play()
        || binding.verify_session_identity(record).is_err()
        || config
            .game_sessions_live()?
            .get(record.id())
            .is_none_or(|r| {
                r.phase() != GamePhase::BeforePlay
                    || r.runtime_source_fingerprint() != record.runtime_source_fingerprint()
            })
    {
        return Err(CloudProfileError::LocalChanged);
    }
    config
        .frozen_session_sources(record.id())?
        .ok_or(CloudProfileError::LocalChanged)?
        .verify(config, record, std::slice::from_ref(primary))
        .map_err(|_| CloudProfileError::LocalChanged)
}
pub(crate) fn apply(
    parent: &Path,
    key: &[u8],
    route: &str,
    record: &GameSessionRecord,
    local_snapshot: &str,
    downloaded: &Path,
    primary: BackupSource,
    cancel: &AtomicBool,
    guard: &mut dyn OperationProcessGuard,
    backend: &mut dyn CloudBackend,
    platform: &mut dyn RegisteredGamePlatform,
) -> Result<(), CloudProfileError> {
    apply_context(parent,key,route,Some(record),local_snapshot,downloaded,primary,cancel,guard,backend,platform,None,&mut false,&mut false,None)
}
pub(crate) fn apply_idle(parent:&Path,key:&[u8],route:&str,local_snapshot:&str,downloaded:&Path,primary:BackupSource,cancel:&AtomicBool,guard:&mut dyn OperationProcessGuard,backend:&mut dyn CloudBackend,platform:&mut dyn RegisteredGamePlatform,committed:&mut bool,started:&mut bool)->Result<(),CloudProfileError>{
    apply_context(parent,key,route,None,local_snapshot,downloaded,primary,cancel,guard,backend,platform,None,committed,started,None)
}
pub(crate) struct CloudReceiveChoice {pub revision_id:String,pub expected_heads:BTreeMap<String,BTreeSet<String>>}
pub(crate) fn apply_choice(parent:&Path,key:&[u8],route:&str,local_snapshot:&str,downloaded:&Path,primary:BackupSource,cancel:&AtomicBool,guard:&mut dyn OperationProcessGuard,backend:&mut dyn CloudBackend,platform:&mut dyn RegisteredGamePlatform,choice:&CloudReceiveChoice,committed:&mut bool,started:&mut bool)->Result<(),CloudProfileError>{
    apply_context(parent,key,route,None,local_snapshot,downloaded,primary,cancel,guard,backend,platform,Some(choice),committed,started,None)
}
pub(crate) fn verify_choice_heads(history:&crate::CloudHistory,choice:&CloudReceiveChoice,targets:&[crate::TargetPreview])->Result<(),CloudProfileError>{
    if targets.is_empty() || choice.expected_heads.len()!=targets.len() || targets.iter().any(|t|choice.expected_heads.get(&t.id)!=Some(&history.target_heads(&t.id))){return Err(CloudProfileError::Conflict)}Ok(())
}
fn receive_current(config:&SaveborneConfiguration,record:Option<&GameSessionRecord>,primary:&BackupSource,explicit:bool,matching:&[GameSessionRecord])->Result<(),CloudProfileError>{
    if let Some(record)=record{return session_current(config,record,primary)}
    config.authorize_backup_source(primary)?;
    // Successful local-only exits retain a ReviewRequired record because they
    // have no upload receipt. The verified capture is not an active writer.
    if config.game_sessions_live()?.iter().any(|r| {
        r.target_ids().contains(&primary.id)
            && !matches!(r.phase(), GamePhase::Completed | GamePhase::PendingSync)
            && !r.finished_local_capture()
            && !(explicit && r.phase() == GamePhase::ReviewRequired)
            && !(r.phase()==GamePhase::ReviewRequired && matching.contains(r)
                && config.login_hold_id(&primary.id)==Some(r.id()))
    }) {
        return Err(CloudProfileError::Conflict);
    }
    Ok(())
}
fn apply_context(parent:&Path,key:&[u8],route:&str,record:Option<&GameSessionRecord>,local_snapshot:&str,downloaded:&Path,primary:BackupSource,cancel:&AtomicBool,guard:&mut dyn OperationProcessGuard,backend:&mut dyn CloudBackend,platform:&mut dyn RegisteredGamePlatform,choice:Option<&CloudReceiveChoice>,committed:&mut bool,started:&mut bool,retry:Option<(&str,&str,&str)>)->Result<(),CloudProfileError>{
    crate::profile_snapshot::cancelled(cancel)?;
    // Conservative aggregate stores still require explicit compatibility review.
    if matches!(
        primary.id.split(':').next(),
        Some("ryujinx" | "yuzu" | "suyu" | "xemu" | "xenia")
    ) || primary.rating_companion.is_some()
    {
        return Err(CloudProfileError::RestoreRequired);
    }
    if downloaded.file_name().and_then(|s| s.to_str()) != Some("snapshot.enc")
        || downloaded.parent().and_then(Path::parent) != Some(parent.join("Downloads-v1").as_path())
    {
        return Err(CloudProfileError::InvalidAction);
    }
    // Explicit choices must still match the reviewed history before staging.
    // Automatic downloads already have an authenticated plan. Spend their
    // refresh immediately before the swap, after the potentially long extract.
    if choice.is_some() {
        run_with_backend(parent, key, crate::CloudProfileAction::RefreshHistory {
            route_id: route.into(),
        }, cancel, &mut |_| {}, backend)?;
    }
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut config, mut revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let backup_key = config.backup_key()?;
    let local = parent.join("Backups/snapshots").join(local_snapshot);
    let local = crate::preview::SnapshotSession::for_cloud(
        &local.join("snapshot.enc"),
        &local.join("snapshot.enc.sha256"),
        &backup_key,
    )
    .map_err(|_| CloudProfileError::LocalChanged)?;
    let expected = local
        .preview
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect::<BTreeMap<_, _>>();
    // A login hold can stand in for a pending exit only if its authenticated
    // contents match the entire rollback capture. Recheck its identity at
    // each guard, leaving other review records in place.
    let matching = if record.is_none() && choice.is_none() {
        crate::profile_cloud_sync::matching_pending_uploads(
            parent, &config, route, &primary, &expected, &backup_key,
        )?
    } else { Vec::new() };
    receive_current(&config, record, &primary, choice.is_some(), &matching)?;
    if (primary.id.starts_with("lichii:") || primary.emulator.eq_ignore_ascii_case("Lichii"))
        && !crate::lichii_save::automatic_source(&config,&primary) {return Err(CloudProfileError::RestoreRequired);}
    if config
        .recovery_jobs()?
        .values()
        .any(|j| j["status"] == "prepared" || j["status"] == "needs_recovery")
    {
        return Err(CloudProfileError::RestoreRequired);
    }
    let remote = crate::preview::SnapshotSession::for_cloud(
        downloaded,
        &downloaded.with_file_name("snapshot.enc.sha256"),
        &backup_key,
    )
    .map_err(|_| CloudProfileError::RestoreRequired)?;
    let history = config.cloud_history(route)?;
    if let Some((policy, context, head)) = retry {
        if config.source_policy_fingerprint()? != policy || config.backup_key_context()? != context {
            return Err(CloudProfileError::LocalChanged);
        }
        let heads = BTreeSet::from([head.to_owned()]);
        if local.preview.targets.iter().any(|t| history.target_heads(&t.id) != heads) {
            return Err(CloudProfileError::Drive(crate::DriveError::HistoryChanged));
        }
    }
    let node = if let Some(choice)=choice{
        verify_choice_heads(&history,choice,&local.preview.targets)?;
        history.revision_for_review(&primary.id,&choice.revision_id).map_err(|_|CloudProfileError::SelectedRevisionUnavailable)?
    }else{history
        .download_candidate(&primary.id)
        .map_err(|_| CloudProfileError::Conflict)?
        .ok_or(CloudProfileError::NoRemoteSnapshot)?};
    node.verify_snapshot_session(&remote)
        .map_err(|_| CloudProfileError::Conflict)?;
    let resolved = sources(
        &config,
        primary.clone(),
        &local.preview.targets,
        &local.preview.required_groups,
    )?;
    let incoming = sources(
        &config,
        primary.clone(),
        &remote.preview.targets,
        &remote.preview.required_groups,
    )?;
    if incoming.len() != resolved.len() {
        return Err(CloudProfileError::RestoreRequired);
    }
    if resolved
        .iter()
        .any(|source| crate::restore_fs::overlaps(parent, &source.path))
    {
        return Err(CloudProfileError::LocalChanged);
    }
    crate::snapshot_source::store_outside_sources(parent, &resolved)
        .map_err(|_| CloudProfileError::LocalChanged)?;
    let received = remote
        .preview
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect::<BTreeMap<_, _>>();
    if choice.is_none() && plan(
        &history,
        &local.preview.targets,
        &local.preview.required_groups,
        &expected,
    )? != SyncAction::Receive
    {
        return Err(CloudProfileError::Conflict);
    }
    verify_live(&resolved, &expected, guard, cancel)?;
    let journals = parent.join("RecoveryJobs");
    let mut pins = vec![
        (downloaded.to_path_buf(), true),
        (downloaded.with_file_name("snapshot.enc.sha256"), true),
        (journals.clone(), false),
    ];
    for source in &resolved {
        pins.push((
            source
                .path
                .parent()
                .ok_or(CloudProfileError::LocalChanged)?
                .to_path_buf(),
            false,
        ));
    }
    platform
        .pin_preplay_restore(&pins)
        .map_err(|_| CloudProfileError::RestoreRequired)?;
    let mappings = resolved
        .iter()
        .map(|s| RestoreMapping {
            id: s.id.clone(),
            destination: s.path.clone(),
        })
        .collect::<Vec<_>>();
    let prepared = PreparedRestore::prepare(
        downloaded,
        &downloaded.with_file_name("snapshot.enc.sha256"),
        &backup_key,
        &mappings,
        &journals,
        cancel,
    )
    .map_err(|_| CloudProfileError::RestoreRequired)?;
    // Staging is not consent to overwrite an edit made during the download.
    verify_live(&resolved, &expected, guard, cancel)?;
    // A newly preferred emulator save layout must not receive into an old path
    // merely because that old directory's bytes stayed unchanged during download.
    if (primary.id.starts_with("lichii:") || primary.emulator.eq_ignore_ascii_case("Lichii"))
        && !crate::lichii_save::automatic_source(&config,&primary) {return Err(CloudProfileError::RestoreRequired);}
    ensure_current(&store, key, &revision)?;
    run_with_backend(parent, key, crate::CloudProfileAction::RefreshHistory {
        route_id: route.into(),
    }, cancel, &mut |_| {}, backend)?;
    let (fresh, fresh_revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if fresh.source_policy_fingerprint()? != config.source_policy_fingerprint()?
        || fresh.backup_key_context()? != config.backup_key_context()?
    {
        return Err(CloudProfileError::LocalChanged);
    }
    receive_current(&fresh, record, &primary, choice.is_some(), &matching)?;
    if fresh.recovery_jobs()?.values().any(|j| j["status"] == "prepared" || j["status"] == "needs_recovery") {
        return Err(CloudProfileError::RestoreRequired);
    }
    let latest = fresh.cloud_history(route)?;
    let mut replacement = None;
    if let Some(choice) = choice {
        verify_choice_heads(&latest, choice, &local.preview.targets)?;
    } else {
        // A later head can still say Receive. Only the exact revision whose
        // authenticated bytes are staged may replace these live stores.
        if plan(&latest, &local.preview.targets, &local.preview.required_groups, &expected)? != SyncAction::Receive {
            return Err(CloudProfileError::Conflict);
        }
        if local.preview.targets.iter().any(|t| latest.target_heads(&t.id) != history.target_heads(&t.id)) {
            let heads = latest.target_heads(&primary.id);
            if heads.len() != 1 || local.preview.targets.iter().any(|t| latest.target_heads(&t.id) != heads
                || history.target_heads(&t.id).iter().any(|id| latest.revision(id).is_none())) {
                return Err(CloudProfileError::Conflict);
            }
            if retry.is_some() {
                return Err(CloudProfileError::Drive(crate::DriveError::HistoryChanged));
            }
            replacement = heads.into_iter().next();
        }
    }
    for source in &resolved { fresh.authorize_backup_source(source)?; }
    if (primary.id.starts_with("lichii:") || primary.emulator.eq_ignore_ascii_case("Lichii"))
        && !crate::lichii_save::automatic_source(&fresh, &primary)
    {
        return Err(CloudProfileError::RestoreRequired);
    }
    verify_live(&resolved, &expected, guard, cancel)?;
    if let Some(head) = replacement {
        // No job has started. Re-use the original local capture and run every
        // guard again, pinned to this one successor even across the download.
        ensure_current(&store, key, &fresh_revision)?;
        let next = crate::profile_cloud_sync::download_for_review(
            parent, key, route, local_snapshot, primary.id.clone(), cancel,
            &mut |event| platform.cloud_progress(event), backend,
        )?.downloaded_snapshot.ok_or(CloudProfileError::NoRemoteSnapshot)?;
        return apply_context(
            parent, key, route, record, local_snapshot, Path::new(&next), primary,
            cancel, guard, backend, platform, None, committed, started,
            Some((&fresh.source_policy_fingerprint()?, &fresh.backup_key_context()?, &head)),
        );
    }
    config = fresh;
    revision = fresh_revision;
    let journal = prepared.journal_path().to_path_buf();
    let id = journal
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(CloudProfileError::RestoreRequired)?
        .to_owned();
    let mut job = json!({"status":"prepared","journal":journal,"journal_hash":format!("{:x}",Sha256::digest(std::fs::read(&journal).map_err(|_|CloudProfileError::RestoreRequired)?)),"mappings":mappings,"sources":resolved,"preplay_session":record.map(|r|r.id())});
    config.save_recovery_job(&id, &job)?;
    let revision = store.save_operation(&mut config, key, Some(&revision))?;
    // Cancellation/configuration changes mid-swap hold the retained journal;
    // they never authorize rollback beneath a newly running writer.
    let check = || {
        guard
            .ensure_closed_batch(&resolved)
            .map_err(|_| RestoreError::WritersNotClosed)
            .and_then(|_| {
                if cancel.load(Ordering::Relaxed) || ensure_current(&store, key, &revision).is_err()
                {
                    Err(RestoreError::WritersNotClosed)
                } else {
                    Ok(())
                }
            })
    };
    let mut check = check;
    let outcome = match check() {
        Ok(()) => {*started=true;prepared.commit_with_hook(&AtomicBool::new(false), check)},
        Err(error) => Err(error),
    };
    *committed=outcome.is_ok();
    job["status"] = json!(if outcome.is_ok() {
        "completed"
    } else {
        "needs_recovery"
    });
    let (mut current, current_revision) =
        store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut original_job = job.clone();
    original_job["status"] = json!("prepared");
    if current.recovery_jobs()?.get(&id) != Some(&original_job) {
        return Err(CloudProfileError::RestoreRequired);
    }
    current.save_recovery_job(&id, &job)?;
    let revision = store.save_operation(&mut current, key, Some(&current_revision))?;
    if outcome.is_err() {
        return Err(CloudProfileError::RestoreRequired);
    }
    receive_current(&current, record, &primary, choice.is_some(), &matching)?;
    verify_live(&resolved, &received, guard, cancel)?;
    // Explicit branch selection is reconciled by its caller only after the
    // installed content is captured/verified; downloading/restoring cannot
    // manufacture a common point while other reviewed branches still exist.
    if choice.is_some(){return Ok(())}
    // Acknowledge the exact authenticated version installed, before asking the
    // network for another head. A later remote revision can then be received
    // from this common point instead of manufacturing a false local conflict.
    let mut history = current.cloud_history(route)?;
    let heads = history.target_heads(&primary.id);
    if let Some(group) = remote.preview.required_groups.first() {
        history.record_group_verified(group, &heads, &received, &received, &received)
    } else {
        history.record_verified(
            &primary.id,
            &heads,
            &received[&primary.id],
            &received[&primary.id],
            &received[&primary.id],
        )
    }
    .map_err(|_| CloudProfileError::Conflict)?;
    current.set_cloud_history(route, &history)?;
    // A pre-play restore can reuse a queued exit capture as its rollback
    // copy. Once replaced it must never be retried or marked as uploaded.
    if let Some(launch) = record {
        let before = config.game_sessions_live()?;
        for row in before.iter().filter(|row| {
            matches!(row.phase(), GamePhase::PendingSync | GamePhase::Syncing)
                && row.revision() == Some(local_snapshot)
                && row.binding_id() == launch.binding_id()
                && row.launch_binding_fingerprint() == launch.launch_binding_fingerprint()
                && row.target_ids() == launch.target_ids()
                && row.destination() == launch.destination()
        }) {
            current.retire_replaced_upload(row)?;
        }
    } else {
        for mut row in matching {
            if row.phase() == GamePhase::ReviewRequired {
                row = current.resume_matching_login_hold(&row)?;
            }
            current.retire_replaced_upload(&row)?;
        }
    }
    crate::profile_cloud_sync::mark_verified_status(&mut current,&primary.id,route,revision.sequence.saturating_add(1))?;
    ensure_current(&store, key, &revision)?;
    store.save_operation(&mut current, key, Some(&revision))?;
    Ok(())
}
