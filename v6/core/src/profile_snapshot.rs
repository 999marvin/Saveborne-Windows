//! Protected-profile upload of an existing local backup. No live save capture,
//! revision/conflict publication, baseline advancement, restore or implicit retry.
use crate::profile_cloud::{CloudBackend, ensure_current};
use crate::{
    CloudProfileError, CloudProfileEvent, CloudProfilePhase, CloudProfileResult,
    ConfigurationError, ConfigurationStore, DriveError,
};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) fn cancelled(cancel: &AtomicBool) -> Result<(), CloudProfileError> {
    if cancel.load(Ordering::Relaxed) {
        Err(CloudProfileError::Cancelled)
    } else {
        Ok(())
    }
}
pub(crate) fn upload_with_backend(
    parent: &Path,
    profile_key: &[u8],
    route_id: &str,
    snapshot_id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    cancelled(cancel)?;
    if !valid_ids(route_id, snapshot_id) {
        return Err(CloudProfileError::InvalidAction);
    }
    upload_validated(
        parent,
        profile_key,
        route_id,
        snapshot_id,
        cancel,
        progress,
        backend,
    )
}
pub(crate) fn valid_ids(route_id: &str, snapshot_id: &str) -> bool {
    let hex = |text: &str, length: usize| {
        text.len() == length
            && text
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    };
    let valid_snapshot = snapshot_id.split_once('-').is_some_and(|(stamp, nonce)| {
        !stamp.is_empty()
            && stamp.len() <= 20
            && stamp.bytes().all(|c| c.is_ascii_digit())
            && hex(nonce, 32)
    });
    hex(route_id, 32) && valid_snapshot
}
fn upload_validated(
    parent: &Path,
    profile_key: &[u8],
    route_id: &str,
    snapshot_id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    progress(CloudProfileEvent::Phase(CloudProfilePhase::OpeningProfile));
    let store = ConfigurationStore::open_for_sync(parent)?;
    let (mut config, mut revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let route = config
        .cloud_route(route_id)?
        .filter(|r| r.provider() == "google-drive")
        .ok_or(CloudProfileError::InvalidAction)?;
    let key = config.backup_key()?;
    let directory = parent.join("Backups/snapshots").join(snapshot_id);
    let encrypted = directory.join("snapshot.enc");
    let checksum = directory.join("snapshot.enc.sha256");
    let session = crate::preview::SnapshotSession::for_cloud(&encrypted, &checksum, &key)
        .map_err(|_| DriveError::VerificationFailed)?;
    let digest: String = session
        .encrypted_sha256
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let bytes = session.preview.info.encrypted_bytes;
    let storage_id = format!("{route_id}:{digest}");
    let mut existing = config
        .drive_snapshot_publications()?
        .remove(&storage_id)
        .map(|r| r.intent);
    cancelled(cancel)?;
    progress(CloudProfileEvent::Phase(
        CloudProfilePhase::RefreshingAccount,
    ));
    if backend.refresh_credentials(&mut config, &route, cancel)? {
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
    }
    ensure_current(&store, profile_key, &revision)?;
    cancelled(cancel)?;
    progress(CloudProfileEvent::Phase(CloudProfilePhase::Connecting));
    backend.connect(&route, cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    cancelled(cancel)?;
    if existing.is_none() {
        crate::cloud_budget::admit(&config,route_id,bytes,None,backend,cancel)?;
        let intent = backend.prepare_snapshot(&encrypted, &checksum, &key, cancel)?;
        // A provider cannot redirect this durable job to another blob/route.
        if intent.storage_id() != storage_id {
            return Err(DriveError::VerificationFailed.into());
        }
        config.remember_drive_snapshot_publication(&intent)?;
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
        existing = Some(intent);
    }
    let mut intent = existing.ok_or(CloudProfileError::InvalidAction)?;
    crate::cloud_budget::admit(&config,route_id,bytes,Some(intent.file_id()),backend,cancel)?;
    ensure_current(&store, profile_key, &revision)?;
    cancelled(cancel)?;
    progress(CloudProfileEvent::Phase(
        CloudProfilePhase::UploadingSnapshot,
    ));
    let receipt = backend.publish_snapshot(
        &mut intent,
        &encrypted,
        &checksum,
        &key,
        cancel,
        &mut |event| progress(CloudProfileEvent::Transfer(event)),
        &mut |next| {
            // This commit precedes the first byte on a newly issued session.
            config
                .remember_drive_snapshot_publication(next)
                .map_err(|_| DriveError::CheckpointFailed)?;
            revision = store
                .save(&config, profile_key, Some(&revision))
                .map_err(|_| DriveError::CheckpointFailed)?;
            Ok(())
        },
    )?;
    if !intent.matches(&receipt) || receipt.bytes() != bytes || receipt.sha256() != digest {
        return Err(DriveError::VerificationFailed.into());
    }
    // Keep an independently verified completion even if cancellation arrives now.
    // A competing edit leaves the same durable intent for read-only reconciliation.
    config.acknowledge_drive_snapshot(&receipt)?;
    let completed_before = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    if completed_before.1 != revision {
        return Err(ConfigurationError::Changed.into());
    }
    // Re-verifying an already recorded completion does not churn generations.
    let recorded = completed_before
        .0
        .drive_snapshot_publications()?
        .get(&storage_id)
        .is_some_and(|r| r.complete.as_ref() == Some(&receipt));
    if !recorded {
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        revision = store.save_operation(&mut config, profile_key, Some(&revision))?;
    }
    Ok(CloudProfileResult {
        review_versions:None,
        downloaded_snapshot: None,
        downloaded_digest: None,
        setup: None,
        route_id: route_id.into(),
        verified_snapshot_file: Some(receipt.file_id().into()),
        published_this_run: 0,
        remaining_publications: config.pending_drive_publications(route_id)?.len(),
        history_revisions: config.cloud_history(route_id)?.revision_count(),
        observed_history_files: 0,
        profile_sequence: revision.sequence,
    })
}
