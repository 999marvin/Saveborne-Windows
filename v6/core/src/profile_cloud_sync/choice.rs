//! Explicit cloud choice reuses guarded restore, capture and reviewed publication.
use super::*;
use crate::preplay_receive::{CloudReceiveChoice, verify_choice_heads};
struct CurrentSource(BackupSource);
impl crate::SessionCaptureSources for CurrentSource {
    fn resolve(
        &mut self,
        _: &crate::SaveborneConfiguration,
        ids: &[String],
        _: &AtomicBool,
    ) -> Result<Vec<BackupSource>, crate::SessionCaptureError> {
        if ids != [self.0.id.clone()] {
            return Err(crate::SessionCaptureError::SourcePlan);
        }
        Ok(vec![self.0.clone()])
    }
}
// The native caller owns the same execution lease as game/background work.
// Explicit replacement holds superseded transfers without losing their captures.
fn retain_interrupted(
    parent: &Path,
    key: &[u8],
    source: &BackupSource,
    policy: &str,
    context: &str,
    cancel: &AtomicBool,
    guard: &mut dyn OperationProcessGuard,
) -> Result<(), CloudProfileError> {
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if config.source_policy_fingerprint()? != policy || config.backup_key_context()? != context {
        return Err(CloudProfileError::LocalChanged);
    }
    let bindings = config
        .launch_bindings()?
        .into_values()
        .map(crate::LaunchBinding)
        .filter(|binding| binding.target_ids() == [source.id.clone()])
        .collect::<Vec<_>>();
    let mut changed = false;
    for binding in bindings {
        changed |= crate::profile_launch::reconcile_interrupted_launch(
            &mut config,
            &binding,
            &mut CurrentSource(source.clone()),
            guard,
            cancel,
        )
        .map_err(|_| CloudProfileError::Conflict)?;
    }
    let mut records = config.game_sessions_live()?;
    changed |= finish_uploads(&mut records, crate::SessionCheck::ValidationFailed, |record| record.target_ids().contains(&source.id))?;
    if changed {
        config.set_game_sessions(&records)?;
        cancelled(cancel)?;
        store.save(&config, key, Some(&revision))?;
    }
    Ok(())
}

pub(crate) fn resolve_cloud(
    parent: &Path,
    key: &[u8],
    route: &str,
    snapshot: &str,
    source: BackupSource,
    revision_id: String,
    expected_heads: BTreeMap<String, BTreeSet<String>>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    guard: &mut dyn OperationProcessGuard,
    backend: &mut dyn CloudBackend,
    platform: &mut dyn crate::RegisteredGamePlatform,
) -> Result<GameSyncResult, CloudProfileError> {
    cancelled(cancel)?;
    if !valid_ids(route, snapshot)
        || revision_id.len() != 64
        || !revision_id.bytes().all(|b| b.is_ascii_hexdigit())
        || expected_heads.is_empty()
    {
        return Err(CloudProfileError::InvalidAction);
    }
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (config, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let policy = config.source_policy_fingerprint()?;
    let context = config.backup_key_context()?;
    let backup_key = config.backup_key()?;
    let directory = parent.join("Backups/snapshots").join(snapshot);
    let local = crate::preview::SnapshotSession::for_cloud(
        &directory.join("snapshot.enc"),
        &directory.join("snapshot.enc.sha256"),
        &backup_key,
    )
    .map_err(|_| CloudProfileError::LocalChanged)?;
    let resolved = sources(
        &config,
        source.clone(),
        &local.preview.targets,
        &local.preview.required_groups,
    )?;
    let expected = local
        .preview
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect::<BTreeMap<_, _>>();
    verify_live(&resolved, &expected, guard, cancel)?;
    let choice = CloudReceiveChoice {
        revision_id,
        expected_heads,
    };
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
    if current.source_policy_fingerprint()? != policy || current.backup_key_context()? != context {
        return Err(CloudProfileError::LocalChanged);
    }
    let history = current.cloud_history(route)?;
    verify_choice_heads(&history, &choice, &local.preview.targets)?;
    history
        .revision_for_review(&source.id, &choice.revision_id)
        .map_err(|_| CloudProfileError::SelectedRevisionUnavailable)?;
    let download = run_with_backend(
        parent,
        key,
        CloudProfileAction::DownloadGameRevision {
            route_id: route.into(),
            target_id: source.id.clone(),
            revision_id: choice.revision_id.clone(),
        },
        cancel,
        progress,
        backend,
    )?;
    let downloaded = download.downloaded_snapshot
    .ok_or(CloudProfileError::RestoreRequired)?;
    let remote = crate::preview::SnapshotSession::for_cloud(
        Path::new(&downloaded),
        &Path::new(&downloaded).with_file_name("snapshot.enc.sha256"),
        &backup_key,
    )
    .map_err(|_| CloudProfileError::RestoreRequired)?;
    if download.downloaded_digest.as_deref().and_then(|d| crate::parse_checksum(d.as_bytes()).ok())
        != Some(remote.encrypted_sha256)
    {
        return Err(CloudProfileError::RestoreRequired);
    }
    let received = remote
        .preview
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect::<BTreeMap<_, _>>();
    verify_live(&resolved, &expected, guard, cancel)?;
    retain_interrupted(parent, key, &source, &policy, &context, cancel, guard)?;
    let mut committed = false;
    let mut started = false;
    let applied = crate::preplay_receive::apply_choice(
        parent,
        key,
        route,
        snapshot,
        Path::new(&downloaded),
        source.clone(),
        cancel,
        guard,
        backend,
        platform,
        &choice,
        &mut committed,
        &mut started,
    );
    let pending = |error, state| GameSyncResult {
        state,
        matches_earlier_backup: false,
        local_snapshot: snapshot.into(),
        downloaded_snapshot: Some(downloaded.clone()),
        downloaded_digest: download.downloaded_digest.clone(),
        pending_status: Some(crate::profile_cloud::status(error)),
    };
    if let Err(error) = applied {
        if committed {
            return Ok(pending(error, "restored_pending_cloud"));
        }
        if started {
            return Ok(pending(error, "restore_needs_recovery"));
        }
        return Err(error);
    }
    // A restore is not a common point. Capture the installed, closed-writer
    // content and publish a child of every reviewed branch, retaining originals.
    let convergence = (|| {
        let (current, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
        if current.source_policy_fingerprint()? != policy
            || current.backup_key_context()? != context
        {
            return Err(CloudProfileError::LocalChanged);
        }
        for source in &resolved {
            current.authorize_backup_source(source)?;
        }
        verify_live(&resolved, &received, guard, cancel)?;
        let captured = crate::create_guarded_local_snapshot(
            &parent.join("Backups"),
            std::slice::from_ref(&source),
            crate::SnapshotMetadata {
                created_at: local.preview.created_at.clone(),
                device: local.preview.device.clone(),
                app_version: local.preview.app_version.clone(),
            },
            &backup_key,
            guard,
            cancel,
        )
        .map_err(|error| {
            if error == crate::BackupError::Cancelled {
                CloudProfileError::Cancelled
            } else {
                CloudProfileError::LocalChanged
            }
        })?;
        let captured_expected = captured
            .targets
            .iter()
            .map(|t| (t.id.clone(), t.content_signature.clone()))
            .collect::<BTreeMap<_, _>>();
        if captured_expected != received {
            return Err(CloudProfileError::LocalChanged);
        }
        resolve_local(
            parent,
            key,
            route,
            &captured.id,
            source,
            choice.expected_heads,
            cancel,
            progress,
            guard,
            backend,
        )
    })();
    match convergence {
        Ok(result) => Ok(result),
        Err(error) => Ok(pending(error, "restored_pending_cloud")),
    }
}
