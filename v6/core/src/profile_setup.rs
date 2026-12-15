//! Explicit account/vault setup over an existing protected profile. No sign-in
//! fallback, key generation, save access, scheduling or implicit route switch.
use crate::profile_cloud::ensure_current;
use crate::profile_snapshot::cancelled;
use crate::{
    CloudHistory, CloudProfileError, CloudProfileEvent, CloudProfilePhase, CloudSyncRoute,
    ConfigurationError, ConfigurationStore, DriveError, DriveVault, DriveVaultCreation,
    GoogleDrive, GoogleDriveVaults, GoogleOAuthClient, SaveborneConfiguration, TransferProgress,
    VerifiedDriveHistory, VerifiedGoogleDriveAccount,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, sync::atomic::AtomicBool};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum GoogleSetupOperation {
    ReadStorage {},
    ListVaults {
        #[serde(default)]
        offset: usize,
    },
    PrepareVault {
        name: String,
    },
    CreateVault {
        folder_id: String,
    },
    SelectVault {
        folder_id: String,
    },
}
#[derive(Serialize)]
pub struct SetupVaultEntry {
    pub folder_id: String,
    pub name: String,
    pub status: &'static str,
}
#[derive(Serialize)]
pub struct GoogleSetupResult {
    pub storage:Option<crate::google_drive::DriveStorageQuota>,
    pub remaining_publications: usize,
    pub account_identity: String,
    pub items: Vec<SetupVaultEntry>,
    pub next_offset: Option<usize>,
    pub selected_route_id: Option<String>,
    pub history_revisions: Option<usize>,
    pub profile_sequence: u64,
}
pub(crate) trait SetupBackend {
    fn storage(&mut self,_cancel:&AtomicBool)->Result<crate::google_drive::DriveStorageQuota,CloudProfileError>{Err(CloudProfileError::InvalidAction)}
    fn refresh(
        &mut self,
        config: &mut SaveborneConfiguration,
        account: &str,
        cancel: &AtomicBool,
    ) -> Result<bool, CloudProfileError>;
    fn connect(&mut self, account: &str, cancel: &AtomicBool) -> Result<(), CloudProfileError>;
    fn list(&mut self, cancel: &AtomicBool) -> Result<Vec<DriveVault>, CloudProfileError>;
    fn prepare(
        &mut self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVaultCreation, CloudProfileError>;
    fn create(
        &mut self,
        intent: &DriveVaultCreation,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, CloudProfileError>;
    fn verify(&mut self, id: &str, cancel: &AtomicBool) -> Result<DriveVault, CloudProfileError>;
    fn history(
        &mut self,
        route: &CloudSyncRoute,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, CloudProfileError>;
}
struct NativeBackend<'a> {
    client: &'a GoogleOAuthClient,
    grant: Option<VerifiedGoogleDriveAccount>,
    vaults: Option<GoogleDriveVaults>,
}
impl NativeBackend<'_> {
    fn vaults(&mut self) -> Result<&mut GoogleDriveVaults, CloudProfileError> {
        self.vaults
            .as_mut()
            .ok_or(CloudProfileError::MissingAccount)
    }
}
impl SetupBackend for NativeBackend<'_> {
    fn storage(&mut self,cancel:&AtomicBool)->Result<crate::google_drive::DriveStorageQuota,CloudProfileError>{self.vaults()?.storage_quota(cancel).map_err(Into::into)}
    fn refresh(
        &mut self,
        config: &mut SaveborneConfiguration,
        account: &str,
        cancel: &AtomicBool,
    ) -> Result<bool, CloudProfileError> {
        let previous = config
            .google_drive_account(account, self.client.client_id())?
            .ok_or(CloudProfileError::MissingAccount)?;
        let grant = self.client.refresh(&previous, cancel)?;
        if grant.account_identity() != account || grant.client_id() != self.client.client_id() {
            return Err(DriveError::IdentityChanged.into());
        }
        let changed = !previous.same_credentials(&grant.stored(Some(&previous))?);
        if changed {
            config.remember_google_drive_account(&grant)?;
        }
        self.grant = Some(grant);
        Ok(changed)
    }
    fn connect(&mut self, account: &str, cancel: &AtomicBool) -> Result<(), CloudProfileError> {
        let grant = self
            .grant
            .as_ref()
            .ok_or(CloudProfileError::MissingAccount)?;
        self.vaults = Some(GoogleDriveVaults::connect(
            account,
            grant.access_token()?,
            cancel,
        )?);
        Ok(())
    }
    fn list(&mut self, cancel: &AtomicBool) -> Result<Vec<DriveVault>, CloudProfileError> {
        self.vaults()?.list_vaults(cancel).map_err(Into::into)
    }
    fn prepare(
        &mut self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVaultCreation, CloudProfileError> {
        self.vaults()?
            .prepare_vault(name, cancel)
            .map_err(Into::into)
    }
    fn create(
        &mut self,
        intent: &DriveVaultCreation,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, CloudProfileError> {
        self.vaults()?
            .create_prepared_vault(intent, cancel)
            .map_err(Into::into)
    }
    fn verify(&mut self, id: &str, cancel: &AtomicBool) -> Result<DriveVault, CloudProfileError> {
        self.vaults()?.verify_vault(id, cancel).map_err(Into::into)
    }
    fn history(
        &mut self,
        route: &CloudSyncRoute,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, CloudProfileError> {
        let grant = self
            .grant
            .as_ref()
            .ok_or(CloudProfileError::MissingAccount)?;
        let mut drive = GoogleDrive::connect(route, grant.access_token()?, cancel)?;
        drive
            .discover_revision_history(previous, key, cancel, progress)
            .map_err(Into::into)
    }
}
pub fn run_profile_google_setup(
    parent: &Path,
    key: &[u8],
    client: &GoogleOAuthClient,
    account: &str,
    operation: GoogleSetupOperation,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
) -> Result<GoogleSetupResult, CloudProfileError> {
    setup_with_backend(
        parent,
        key,
        account,
        operation,
        cancel,
        progress,
        &mut NativeBackend {
            client,
            grant: None,
            vaults: None,
        },
    )
}
fn opaque(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
fn entry(vault: &DriveVault, status: &'static str) -> SetupVaultEntry {
    SetupVaultEntry {
        folder_id: vault.folder_id().into(),
        name: vault.name().into(),
        status,
    }
}
pub(crate) fn setup_with_backend(
    parent: &Path,
    key: &[u8],
    account: &str,
    operation: GoogleSetupOperation,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn SetupBackend,
) -> Result<GoogleSetupResult, CloudProfileError> {
    cancelled(cancel)?;
    let valid = match &operation {
        GoogleSetupOperation::ReadStorage{}=>true,
        GoogleSetupOperation::ListVaults { offset } => *offset <= 288,
        GoogleSetupOperation::PrepareVault { name } => {
            !name.trim().is_empty() && name.len() <= 1024 && !name.chars().any(char::is_control)
        }
        GoogleSetupOperation::CreateVault { folder_id }
        | GoogleSetupOperation::SelectVault { folder_id } => {
            opaque(folder_id) && folder_id != "root"
        }
    };
    if !opaque(account) || !valid {
        return Err(CloudProfileError::InvalidAction);
    }
    progress(CloudProfileEvent::Phase(CloudProfilePhase::OpeningProfile));
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, mut revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    // Validate the existing selection/state before refreshing credentials.
    let selected = config.selected_cloud_route()?.map(|r| r.id().to_owned());
    let preparations = config.drive_vault_creations()?;
    let pending = if let GoogleSetupOperation::CreateVault { folder_id } = &operation {
        Some(
            preparations
                .get(&format!("{account}:{folder_id}"))
                .ok_or(CloudProfileError::InvalidAction)?
                .clone(),
        )
    } else {
        None
    };
    progress(CloudProfileEvent::Phase(
        CloudProfilePhase::RefreshingAccount,
    ));
    if backend.refresh(&mut config, account, cancel)? {
        revision = store.save_operation(&mut config, key, Some(&revision))?;
    }
    cancelled(cancel)?;
    ensure_current(&store, key, &revision)?;
    progress(CloudProfileEvent::Phase(CloudProfilePhase::Connecting));
    backend.connect(account, cancel)?;
    ensure_current(&store, key, &revision)?;
    cancelled(cancel)?;
    let mut result = GoogleSetupResult {
        storage:None,
        remaining_publications: 0,
        account_identity: account.into(),
        items: vec![],
        next_offset: None,
        selected_route_id: selected,
        history_revisions: None,
        profile_sequence: revision.sequence,
    };
    match operation {
        GoogleSetupOperation::ReadStorage{}=>{result.storage=Some(backend.storage(cancel)?);}
        GoogleSetupOperation::ListVaults { offset } => {
            let mut items = BTreeMap::new();
            for vault in backend.list(cancel)? {
                if vault.account_identity() != account {
                    return Err(DriveError::IdentityChanged.into());
                }
                if items
                    .insert(vault.folder_id().to_owned(), entry(&vault, "available"))
                    .is_some()
                {
                    return Err(DriveError::HistoryChanged.into());
                }
            }
            for record in preparations
                .values()
                .filter(|r| r.intent.account_identity() == account && r.completed_version.is_none())
            {
                items.insert(
                    record.intent.folder_id().into(),
                    SetupVaultEntry {
                        folder_id: record.intent.folder_id().into(),
                        name: record.intent.name().into(),
                        status: "prepared",
                    },
                );
            }
            let total = items.len();
            result.items = items.into_values().skip(offset).take(16).collect();
            if offset + result.items.len() < total {
                result.next_offset = Some(offset + result.items.len());
            }
            ensure_current(&store, key, &revision)?;
        }
        GoogleSetupOperation::PrepareVault { name } => {
            let intent = backend.prepare(&name, cancel)?;
            if intent.account_identity() != account || intent.name() != name {
                return Err(DriveError::IdentityChanged.into());
            }
            config.remember_drive_vault_creation(&intent)?;
            cancelled(cancel)?;
            revision = store.save_operation(&mut config, key, Some(&revision))?;
            result.items.push(SetupVaultEntry {
                folder_id: intent.folder_id().into(),
                name: intent.name().into(),
                status: "prepared",
            });
        }
        GoogleSetupOperation::CreateVault { .. } => {
            let record = pending.ok_or(CloudProfileError::InvalidAction)?;
            let vault = backend.create(&record.intent, cancel)?;
            if vault.account_identity() != account
                || vault.folder_id() != record.intent.folder_id()
                || vault.name() != record.intent.name()
            {
                return Err(DriveError::IdentityChanged.into());
            }
            config.acknowledge_drive_vault_creation(&vault)?;
            if record.completed_version.is_none() {
                revision = store.save_operation(&mut config, key, Some(&revision))?;
            } else {
                ensure_current(&store, key, &revision)?;
            }
            result.items.push(entry(&vault, "created"));
        }
        GoogleSetupOperation::SelectVault { folder_id } => {
            let vault = backend.verify(&folder_id, cancel)?;
            if vault.account_identity() != account || vault.folder_id() != folder_id {
                return Err(DriveError::IdentityChanged.into());
            }
            let backup = config.backup_key()?;
            let route =
                config.create_cloud_route("google-drive".into(), account.into(), folder_id)?;
            let previous = config.cloud_history(route.id())?;
            progress(CloudProfileEvent::Phase(CloudProfilePhase::ReadingHistory));
            let observed = backend.history(&route, &previous, &backup, cancel, &mut |event| {
                progress(CloudProfileEvent::Transfer(event))
            })?;
            // Recheck ownership/capability/identity after reading history. No
            // remotely serialized folder proof can substitute for this request.
            let current = backend.verify(vault.folder_id(), cancel)?;
            if current.account_identity() != account
                || current.folder_id() != vault.folder_id()
                || current.version() != vault.version()
                || current.name() != vault.name()
            {
                return Err(DriveError::HistoryChanged.into());
            }
            config.set_cloud_history(route.id(), observed.history())?;
            config.select_cloud_route(route.id())?;
            cancelled(cancel)?;
            ensure_current(&store, key, &revision)?;
            // Avoid churn for identical selection/history. Route creation above
            // reuses the already bound account/vault/key route when present.
            let unchanged = result.selected_route_id.as_deref() == Some(route.id())
                && crate::native_json::json_bytes(&previous, 1024 * 1024)
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?
                    == crate::native_json::json_bytes(observed.history(), 1024 * 1024)
                        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
            if !unchanged {
                revision = store.save_operation(&mut config, key, Some(&revision))?;
            }
            result.selected_route_id = Some(route.id().into());
            result.history_revisions = Some(observed.history().revision_count());
            result.items.push(entry(&current, "selected"));
        }
    }
    result.remaining_publications = config
        .drive_publications()?
        .into_values()
        .filter(|r| r.complete.is_none())
        .count();
    result.profile_sequence = revision.sequence;
    Ok(result)
}
