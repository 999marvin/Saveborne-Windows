//! Publish an existing authenticated local capture into immutable cloud ancestry.
//! This is not a game-completion acknowledgement or permission to apply a save.
use crate::profile_cloud::{CloudBackend, ensure_current, run_with_backend};
use crate::profile_snapshot::{cancelled, upload_with_backend, valid_ids};
use crate::{
    CloudHistory, CloudProfileAction, CloudProfileError, CloudProfileEvent, CloudProfilePhase,
    CloudProfileResult, CloudRevision, ConfigurationError, ConfigurationRevision,
    ConfigurationStore, DriveError, SaveborneConfiguration, SyncAction,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::atomic::AtomicBool,
};

pub(crate) struct PublishRequest {
    pub route_id: String,
    pub snapshot_id: String,
    pub device_identity: Option<String>,
    pub expected_heads: BTreeMap<String, BTreeSet<String>>,
}
/// Native per-game entry point. Derive ancestry from authenticated history, but
/// let the existing three-way decision reject divergent/receive-only captures.
/// Never manufacture a baseline or authorize unrelated targets in the archive.
pub(crate) fn publish_game_with_backend(
    parent: &Path,
    profile_key: &[u8],
    route_id: &str,
    snapshot_id: &str,
    target_id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    cancelled(cancel)?;
    if !valid_ids(route_id, snapshot_id) || target_id.is_empty() || target_id.len() > 1024
        || target_id.chars().any(char::is_control) {
        return Err(CloudProfileError::InvalidAction);
    }
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (config, _) = store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;
    let key = config.backup_key()?;
    let directory = parent.join("Backups").join("snapshots").join(snapshot_id);
    let session = crate::preview::SnapshotSession::for_cloud(
        &directory.join("snapshot.enc"), &directory.join("snapshot.enc.sha256"), &key,
    ).map_err(|_| DriveError::VerificationFailed)?;
    let targets = &session.preview.targets;
    if !targets.iter().any(|t| t.id == target_id) {
        return Err(CloudProfileError::InvalidAction);
    }
    let mut allowed = BTreeSet::from([target_id.to_owned()]);
    loop {
        let before = allowed.len();
        for group in &session.preview.required_groups {
            if group.targets.iter().any(|id| allowed.contains(id)) {
                allowed.extend(group.targets.iter().cloned());
            }
        }
        if allowed.len() == before { break; }
    }
    if targets.iter().any(|t| !allowed.contains(&t.id)) {
        return Err(CloudProfileError::InvalidAction);
    }
    authorize_targets(&config, targets)?;
    run_with_backend(parent, profile_key, CloudProfileAction::RefreshHistory {
        route_id: route_id.into(),
    }, cancel, progress, backend)?;
    let (current, _) = store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;
    let history = current.cloud_history(route_id)?;
    let expected_heads = targets.iter().map(|t| (t.id.clone(), history.target_heads(&t.id))).collect();
    publish_with_backend(parent, profile_key, PublishRequest {
        route_id: route_id.into(), snapshot_id: snapshot_id.into(),
        device_identity: None, expected_heads,
    }, cancel, progress, backend)
}
fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
enum Decision {
    Send,
    Identical,
    AlreadyPublished,
}
fn authorize_targets(
    config: &SaveborneConfiguration,
    targets: &[crate::TargetPreview],
) -> Result<(), CloudProfileError> {
    if targets
        .iter()
        .any(|t| !config.target_publication_enabled(&t.id))
    {
        return Err(CloudProfileError::InvalidAction);
    }
    Ok(())
}
fn decision(
    history: &CloudHistory,
    targets: &[crate::TargetPreview],
    groups: &[crate::SnapshotGroup],
    expected: &BTreeMap<String, BTreeSet<String>>,
    own: Option<&CloudRevision>,
    explicit_local:bool,
) -> Result<Decision, CloudProfileError> {
    let mut sends = false;
    let mut own_heads = 0;
    let mut check = |ids: &[&str], plan: crate::CloudPlan| -> Result<(), CloudProfileError> {
        if own.is_some_and(|node| {
            history.revision(node.id()).is_some()
                && plan.heads == BTreeSet::from([node.id().to_owned()])
                && plan.action == SyncAction::Identical
        }) {
            own_heads += ids.len();
            return Ok(());
        }
        if !explicit_local && (plan.action == SyncAction::Conflict || plan.action == SyncAction::Receive) {
            return Err(CloudProfileError::Conflict);
        }
        if ids.iter().any(|id| expected.get(*id) != Some(&plan.heads)) {
            return Err(DriveError::HistoryChanged.into());
        }
        match plan.action {
            SyncAction::Conflict|SyncAction::Receive if explicit_local=>sends=true,
            SyncAction::Send => sends = true,
            SyncAction::Identical => {if explicit_local && plan.heads.len()>1{sends=true;}}
            _ => return Err(CloudProfileError::Conflict),
        }
        Ok(())
    };
    let mut grouped = BTreeSet::new();
    for group in groups {
        let mut local = BTreeMap::new();
        for id in &group.targets {
            if !grouped.insert(id.as_str()) {
                return Err(CloudProfileError::InvalidAction);
            }
            let target = targets
                .iter()
                .find(|t| t.id == *id)
                .ok_or(CloudProfileError::InvalidAction)?;
            local.insert(id.clone(), target.content_signature.clone());
        }
        let plan = history
            .plan_group(group, Some(&local))
            .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
        let members=targets.iter().filter(|t|group.targets.contains(&t.id)).collect::<Vec<_>>();
        let plan=history.resolve_save_dates(plan,&members);
        check(
            &group.targets.iter().map(String::as_str).collect::<Vec<_>>(),
            plan,
        )?;
    }
    for target in targets {
        if !grouped.contains(target.id.as_str()) {
            let plan = history
                .plan(&target.id, Some(&target.content_signature))
                .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))?;
            let plan=history.resolve_save_dates(plan,&[target]);
            check(&[target.id.as_str()], plan)?;
        }
    }
    if own_heads == targets.len() {
        return Ok(Decision::AlreadyPublished);
    }
    if own_heads != 0 {
        return Err(CloudProfileError::Conflict);
    }
    Ok(if sends {
        Decision::Send
    } else {
        Decision::Identical
    })
}
fn save_history(
    store: &ConfigurationStore,
    key: &[u8],
    config: &mut SaveborneConfiguration,
    revision: &mut ConfigurationRevision,
    route: &str,
    history: &CloudHistory,
) -> Result<(), CloudProfileError> {
    let previous = config.cloud_history(route)?;
    let encoded = |h: &CloudHistory| {
        crate::native_json::json_bytes(h, 1024 * 1024)
            .map_err(|_| ConfigurationError::InvalidConfiguration)
    };
    if encoded(&previous)? != encoded(history)? {
        config.set_cloud_history(route, history)?;
        *revision = store.save_operation(config, key, Some(revision))?;
    } else {
        ensure_current(store, key, revision)?;
    }
    Ok(())
}
pub(crate) fn publish_with_backend(
    parent: &Path,
    profile_key: &[u8],
    request: PublishRequest,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    publish_with_policy(parent,profile_key,request,cancel,progress,backend,false,&mut ||Ok(()))
}
pub(crate) fn publish_explicit_local(parent:&Path,profile_key:&[u8],request:PublishRequest,cancel:&AtomicBool,progress:&mut dyn FnMut(CloudProfileEvent),backend:&mut dyn CloudBackend,verify_local:&mut dyn FnMut()->Result<(),CloudProfileError>)->Result<CloudProfileResult,CloudProfileError>{
    publish_with_policy(parent,profile_key,request,cancel,progress,backend,true,verify_local)
}
fn publish_with_policy(parent:&Path,profile_key:&[u8],request:PublishRequest,cancel:&AtomicBool,progress:&mut dyn FnMut(CloudProfileEvent),backend:&mut dyn CloudBackend,explicit_local:bool,verify_local:&mut dyn FnMut()->Result<(),CloudProfileError>)->Result<CloudProfileResult,CloudProfileError>{
    cancelled(cancel)?;
    if !valid_ids(&request.route_id, &request.snapshot_id)
        || request
            .device_identity
            .as_ref()
            .is_some_and(|id| !digest(id))
        || request.expected_heads.is_empty()
        || request.expected_heads.len() > 128
        || request.expected_heads.iter().any(|(id, heads)| {
            id.is_empty() || id.len() > 1024 || heads.len() > 64 || heads.iter().any(|h| !digest(h))
        })
    {
        return Err(CloudProfileError::InvalidAction);
    }
    let parents: BTreeSet<_> = request.expected_heads.values().flatten().cloned().collect();
    if parents.len() > 64 {
        return Err(CloudProfileError::InvalidAction);
    }
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut initial, initial_revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let key = initial.backup_key()?;
    let directory = parent.join("Backups/snapshots").join(&request.snapshot_id);
    let encrypted = directory.join("snapshot.enc");
    let checksum = directory.join("snapshot.enc.sha256");
    let session = crate::preview::SnapshotSession::for_cloud(&encrypted, &checksum, &key)
        .map_err(|_| DriveError::VerificationFailed)?;
    let targets = &session.preview.targets;
    if targets.is_empty()
        || targets.len() != request.expected_heads.len()
        || targets
            .iter()
            .any(|t| !request.expected_heads.contains_key(&t.id) || !digest(&t.content_signature))
    {
        return Err(CloudProfileError::InvalidAction);
    }
    authorize_targets(&initial, targets)?;
    for group in &session.preview.required_groups {
        let mut heads = None;
        for id in &group.targets {
            let current = request
                .expected_heads
                .get(id)
                .ok_or(CloudProfileError::InvalidAction)?;
            if heads.is_some_and(|previous| previous != current) {
                return Err(CloudProfileError::InvalidAction);
            }
            heads = Some(current);
        }
    }
    initial
        .cloud_route(&request.route_id)?
        .filter(|r| r.provider() == "google-drive")
        .ok_or(CloudProfileError::InvalidAction)?;
    let had_identity = initial.cloud_device_identity()?.is_some();
    let device_identity = initial.ensure_cloud_device_identity()?;
    if request
        .device_identity
        .as_ref()
        .is_some_and(|id| id != &device_identity)
    {
        return Err(CloudProfileError::InvalidAction);
    }
    if !had_identity {
        store.save_operation(&mut initial, profile_key, Some(&initial_revision))?;
    }
    // Refresh the complete verified catalog before deciding whether local data
    // can become a child. Time stamps never choose a conflict winner.
    let refreshed = run_with_backend(
        parent,
        profile_key,
        CloudProfileAction::RefreshHistory {
            route_id: request.route_id.clone(),
        },
        cancel,
        progress,
        backend,
    )?;
    let (mut config, mut revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    authorize_targets(&config, targets)?;
    let route = config
        .cloud_route(&request.route_id)?
        .ok_or(CloudProfileError::InvalidAction)?;
    if config.backup_key_context()? != route.key_context() {
        return Err(ConfigurationError::Changed.into());
    }
    let hash: String = session
        .encrypted_sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let storage_id = format!("{}:{hash}", request.route_id);
    let make_node =
        |config: &SaveborneConfiguration| -> Result<Option<CloudRevision>, CloudProfileError> {
            if config.cloud_device_identity()? != Some(device_identity.as_str()) {
                return Err(ConfigurationError::Changed.into());
            }
            let receipt = config
                .drive_snapshot_publications()?
                .remove(&storage_id)
                .and_then(|r| r.complete);
            receipt
                .map(|receipt| {
                    CloudRevision::from_verified_snapshot(
                        &route,
                        &receipt,
                        &encrypted,
                        &checksum,
                        &key,
                        parents.clone(),
                        device_identity.clone(),
                    )
                    .map_err(|e| CloudProfileError::Drive(DriveError::History(e)))
                })
                .transpose()
        };
    let mut node = make_node(&config)?;
    if matches!(
        decision(
            &config.cloud_history(route.id())?,
            targets,
            &session.preview.required_groups,
            &request.expected_heads,
            node.as_ref(),explicit_local
        )?,
        Decision::Identical
    ) {
        return Ok(CloudProfileResult {
        review_versions:None,
        downloaded_snapshot: None,
        downloaded_digest: None,
            setup: None,
            route_id: request.route_id,
            verified_snapshot_file: None,
            published_this_run: 0,
            remaining_publications: config.pending_drive_publications(route.id())?.len(),
            history_revisions: config.cloud_history(route.id())?.revision_count(),
            observed_history_files: refreshed.observed_history_files,
            profile_sequence: revision.sequence,
        });
    }
    if node.is_none() {
        upload_with_backend(
            parent,
            profile_key,
            route.id(),
            &request.snapshot_id,
            cancel,
            progress,
            backend,
        )?;
        (config, revision) = store
            .load(profile_key)?
            .ok_or(ConfigurationError::InvalidStore)?;
        authorize_targets(&config, targets)?;
        node = make_node(&config)?;
    }
    let node = node.ok_or(CloudProfileError::InvalidAction)?;
    cancelled(cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    // Cloud may have changed during upload. Re-observe before publishing metadata.
    progress(CloudProfileEvent::Phase(CloudProfilePhase::ReadingHistory));
    let observed = backend.discover_with_retry(
        &config.cloud_history(route.id())?,
        &key,
        cancel,
        &mut |event| progress(CloudProfileEvent::Transfer(event)),
    )?;
    decision(
        observed.history(),
        targets,
        &session.preview.required_groups,
        &request.expected_heads,
        Some(&node),
        explicit_local,
    )?;
    save_history(
        &store,
        profile_key,
        &mut config,
        &mut revision,
        route.id(),
        observed.history(),
    )?;
    let publication_id = format!("{}:{}", route.id(), node.id());
    verify_local()?;
    let record = config.drive_publications()?.remove(&publication_id);
    let complete = record.as_ref().and_then(|r| r.complete.as_ref()).is_some();
    let intent = if let Some(record) = record {
        record.intent
    } else {
        let intent = backend.prepare_revision(&node, &key, cancel, &mut |event| {
            progress(CloudProfileEvent::Transfer(event))
        })?;
        if intent.route_id() != route.id() || intent.revision_id() != node.id() {
            return Err(DriveError::VerificationFailed.into());
        }
        config.remember_drive_publication(&intent)?;
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
        intent
    };
    cancelled(cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    progress(CloudProfileEvent::Phase(CloudProfilePhase::Publishing));
    crate::cloud_budget::admit(&config,route.id(),intent.validate_for(&route,&key)?.len() as u64,Some(intent.file_id()),backend,cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    cancelled(cancel)?;
    verify_local()?;
    let receipt = backend.publish(&intent, &key, cancel, &mut |event| {
        progress(CloudProfileEvent::Transfer(event))
    })?;
    config.acknowledge_drive_publication(&receipt)?;
    if !complete {
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
    } else {
        ensure_current(&store, profile_key, &revision)?;
    }
    // Persist any concurrent branches; leave them as conflicts. No baseline is
    // acknowledged because live-save equality/process completion was not checked.
    cancelled(cancel)?;
    let final_history = backend.discover_with_retry(
        &config.cloud_history(route.id())?,
        &key,
        cancel,
        &mut |event| progress(CloudProfileEvent::Transfer(event)),
    )?;
    if final_history.history().revision(node.id()).is_none() {
        return Err(DriveError::VerificationFailed.into());
    }
    save_history(
        &store,
        profile_key,
        &mut config,
        &mut revision,
        route.id(),
        final_history.history(),
    )?;
    Ok(CloudProfileResult {
        review_versions:None,
        downloaded_snapshot: None,
        downloaded_digest: None,
        setup: None,
        route_id: request.route_id,
        verified_snapshot_file: Some(node.snapshot().file_identity().into()),
        published_this_run: if complete { 0 } else { 1 },
        remaining_publications: config.pending_drive_publications(route.id())?.len(),
        history_revisions: final_history.history().revision_count(),
        observed_history_files: final_history.observed_file_count(),
        profile_sequence: revision.sequence,
    })
}
