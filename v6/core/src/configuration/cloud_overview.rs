//! Offline allowlisted cloud state. No refresh, account proof or transfer implied.
use super::*;
#[derive(Serialize)]
pub struct CloudAccountOverview {
    pub account_identity: String,
    pub client_id: String,
}
#[derive(Serialize)]
pub struct CloudRouteOverview {
    pub id: String,
    pub provider: String,
    pub account_identity: String,
    pub vault_identity: String,
    pub selected: bool,
    pub matches_current_key: bool,
    pub storage_budget_bytes:Option<u64>,
    pub cached_revisions: Option<usize>,
    pub pending_uploads: Option<usize>,
    pub pending_publications: Option<usize>,
    pub vault:Option<crate::cloud_history::CloudVaultOverview>,
}
#[derive(Serialize)]
pub struct ProfileCloudOverview {
    pub last_paired_device: String,
    pub launch_status:Vec<LaunchStatusOverview>,
    pub game_sessions: Vec<CloudSessionOverview>,
    pub profile_sequence: u64,
    pub recovery_key_valid: bool,
    pub recovery_copy_confirmed: bool,
    pub legacy_cloud_configured: bool,
    pub accounts: Vec<CloudAccountOverview>,
    pub routes: Vec<CloudRouteOverview>,
}
#[derive(Serialize)]
pub struct LaunchStatusOverview {
    pub binding_id: String,
    pub target_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub route_id: Option<String>,
    pub stage: u32,
    pub code: u32,
    pub sequence: u64,
    pub acknowledged: bool,
}
#[derive(Serialize)]
pub struct CloudSessionOverview {pub target_ids:Vec<String>,pub phase:crate::GamePhase}
pub fn read_profile_cloud_overview(
    parent: &Path,
    key: &[u8],
) -> Result<ProfileCloudOverview, ConfigurationError> {
    let (config, revision) = ConfigurationStore::open_existing(parent)?
        .load(key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let context = config.backup_key_context().ok();
    let selected = config.selected_cloud_route()?;
    let accounts = config
        .google_drive_accounts()?
        .into_values()
        .map(|account| CloudAccountOverview {
            account_identity: account.account_identity().into(),
            client_id: account.client_id().into(),
        })
        .collect();
    let mut routes = Vec::new();
    for route in config.cloud_routes()?.into_values() {
        let matches = context.as_deref() == Some(route.key_context());
        routes.push(CloudRouteOverview {
            id: route.id().into(),
            provider: route.provider().into(),
            account_identity: route.account_identity().into(),
            vault_identity: route.vault_identity().into(),
            selected: selected.as_ref().is_some_and(|s| s.id() == route.id()),
            matches_current_key: matches,
            storage_budget_bytes:config.cloud_storage_budget(route.id())?,
            vault:if matches{let mut view=config.cloud_history(route.id())?.vault_overview_for_device(config.cloud_device_identity()?).map_err(|_|ConfigurationError::InvalidConfiguration)?;view.devices.sort_by_key(|device|!device.this_device);view.devices.truncate(32);Some(view)}else{None},
            cached_revisions: if matches {
                Some(config.cloud_history(route.id())?.revision_count())
            } else {
                None
            },
            pending_uploads: if matches {
                Some(
                    config
                        .pending_drive_snapshot_publications(route.id())?
                        .len(),
                )
            } else {
                None
            },
            pending_publications: if matches {
                Some(config.pending_drive_publications(route.id())?.len())
            } else {
                None
            },
        });
    }
    Ok(ProfileCloudOverview {
        last_paired_device: config.last_paired_device().unwrap_or_default().into(),
        launch_status:crate::launch_settings::status_rows(&config)?.into_iter().filter_map(|(id,row)|config.launch_binding(&id).ok().flatten().map(|binding|LaunchStatusOverview {
            binding_id: id,
            target_ids: binding.target_ids().to_vec(),
            // Never project a peer key or a launcher command into the UI.
            route_id: match binding.destination() {
                Some(crate::SyncDestination::Cloud { route_id }) => Some(route_id.clone()),
                _ => None,
            },
            stage: row.stage, code: row.code, sequence: row.sequence, acknowledged: row.acknowledged,
        })).collect(),
        game_sessions:config.game_sessions_live()?.iter().filter(|record|record.phase()!=crate::GamePhase::Completed && !record.finished_local_capture()).take(128).map(|record|CloudSessionOverview{target_ids:record.target_ids().iter().take(1).cloned().collect(),phase:record.phase()}).collect(),
        profile_sequence: revision.sequence,
        recovery_key_valid: context.is_some(),
        recovery_copy_confirmed: config.recovery_key_export_recorded()?,
        legacy_cloud_configured: config.value["cloud"]["provider"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s != "none")
            || config.value["cloud"]["remote"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
        accounts,
        routes,
    })
}
