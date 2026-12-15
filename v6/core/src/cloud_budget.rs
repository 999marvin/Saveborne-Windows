//! Non-destructive upload admission. Limits never authorize retention/deletion.
use crate::profile_cloud::CloudBackend;
use crate::{CloudProfileError, ConfigurationError, ConfigurationStore, SaveborneConfiguration};
use std::{path::Path, sync::atomic::AtomicBool};
pub(crate) fn read_usage(
    parent: &Path,
    key: &[u8],
    id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(crate::CloudProfileEvent),
    backend: &mut dyn CloudBackend,
) -> Result<serde_json::Value, CloudProfileError> {
    crate::profile_snapshot::cancelled(cancel)?;
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, mut revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let route = config
        .cloud_route(id)?
        .filter(|r| r.provider() == "google-drive")
        .ok_or(CloudProfileError::InvalidAction)?;
    if config.backup_key_context()? != route.key_context() {
        return Err(CloudProfileError::InvalidAction);
    }
    if backend.refresh_credentials(&mut config, &route, cancel)? {
        revision = store.save(&config, key, Some(&revision))?;
    }
    crate::profile_cloud::ensure_current(&store, key, &revision)?;
    progress(crate::CloudProfileEvent::Phase(
        crate::CloudProfilePhase::Connecting,
    ));
    backend.connect(&route, cancel)?;
    let (used, _) = backend.vault_usage(None, cancel)?;
    crate::profile_cloud::ensure_current(&store, key, &revision)?;
    crate::profile_snapshot::cancelled(cancel)?;
    Ok(
        serde_json::json!({"route_id":id,"used_bytes":used,"limit_bytes":config.cloud_storage_budget(id)?}),
    )
}
pub(crate) fn set_budget(
    parent: &Path,
    key: &[u8],
    route: &str,
    limit: Option<u64>,
) -> Result<crate::CloudProfileResult, CloudProfileError> {
    if limit.is_some_and(|v| !(1048576..=1099511627776).contains(&v)) {
        return Err(CloudProfileError::InvalidAction);
    }
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    config
        .cloud_route(route)?
        .ok_or(CloudProfileError::InvalidAction)?;
    // Use the profile's existing protected extension mechanism.
    config.set_cloud_storage_budget(route, limit)?;
    let revision = store.save(&config, key, Some(&revision))?;
    Ok(crate::CloudProfileResult {
        review_versions:None,
        downloaded_snapshot: None,
        downloaded_digest: None,
        setup: None,
        route_id: route.into(),
        verified_snapshot_file: None,
        published_this_run: 0,
        remaining_publications: 0,
        history_revisions: config.cloud_history(route)?.revision_count(),
        observed_history_files: 0,
        profile_sequence: revision.sequence,
    })
}
pub(crate) fn admit(
    config: &SaveborneConfiguration,
    route: &str,
    incoming: u64,
    existing: Option<&str>,
    backend: &mut dyn CloudBackend,
    cancel: &AtomicBool,
) -> Result<(), CloudProfileError> {
    if let Some(limit) = config.cloud_storage_budget(route)? {
        let (used, own) = backend.vault_usage(existing, cancel)?;
        if own > used
            || used
                .checked_sub(own)
                .and_then(|n| n.checked_add(incoming))
                .is_none_or(|n| n > limit)
        {
            return Err(CloudProfileError::StorageBudgetExceeded);
        }
    }
    Ok(())
}
