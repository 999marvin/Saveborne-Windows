//! Explicit V5 import and immutable encrypted Saveborne profile generations.
//! No Debug/Serialize implementation on the secret-bearing configuration model.
use crate::discovery_fs::{checked_local_path, checked_metadata};
use crate::snapshot::{create_file, private_directory};
use crate::snapshot_source::open_source;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

const LIMIT: u64 = 2 * 1024 * 1024;
mod cloud_overview;
mod record_scan;
mod target_settings;
#[cfg(feature = "experimental-restore")]
mod recovery_locations;
#[cfg(all(windows, feature = "experimental-restore"))]
pub(crate) use recovery_locations::existing_parent as recovery_existing_parent;
pub use cloud_overview::{
    CloudAccountOverview, CloudRouteOverview, ProfileCloudOverview, read_profile_cloud_overview,
};
pub use target_settings::{
    CustomTargetSettings, TargetEdit, TargetKind, TargetSettingsError, TargetSettingsView,
    edit_profile_target_settings, read_profile_target_settings,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigurationError {
    Io,
    InvalidConfiguration,
    UnsupportedVersion,
    UnsafePath,
    InvalidKey,
    Authentication,
    Busy,
    Changed,
    InvalidStore,
}

/// Stable host status codes also used by shared settings operations. Keep this
/// mapping outside the Windows ABI so Linux can build and use the same core.
pub(crate) fn profile_status(error: ConfigurationError) -> u32 {
    match error {
        ConfigurationError::Changed => 5,
        ConfigurationError::Authentication | ConfigurationError::InvalidKey => 4,
        ConfigurationError::InvalidConfiguration | ConfigurationError::UnsupportedVersion => 2,
        ConfigurationError::Busy => 6,
        _ => 3,
    }
}

pub struct SaveborneConfiguration {
    value: Value,
}

impl SaveborneConfiguration {
    fn same_artwork_service_except_key(&self,other:&Self)->bool {
        let (Some(left),Some(right))=(self.value.get("steamgriddb").and_then(Value::as_object),other.value.get("steamgriddb").and_then(Value::as_object))else{return false;};
        left.keys().chain(right.keys()).all(|field|field=="api_key" || left.get(field)==right.get(field))
    }
    fn same_background_delivery_policy(&self,other:&Self)->bool {
        match (self.background_policy(),other.background_policy()) {
            (Ok(mut left),Ok(mut right))=>{left.notifications=false;right.notifications=false;left==right},
            _=>false,
        }
    }
    fn same_operation_state(&self, other: &Self) -> bool {
        let Some(left)=self.value.as_object() else{return false;};
        let Some(right)=other.value.as_object() else{return false;};
        left.keys().chain(right.keys()).all(|field|
            matches!(field.as_str(),"saveborne_target_names"|"saveborne_target_artwork"|"saveborne_artwork_crop")
                || (field=="steamgriddb" && self.same_artwork_service_except_key(other))
                || (field=="saveborne_background_sync" && self.same_background_delivery_policy(other))
                || left.get(field)==right.get(field))
    }
    fn with_current_presentation(&self, baseline:&Self, current:&Self)->Result<Self,ConfigurationError>{
        let mut next=Self{value:self.value.clone()};
        // The operation-state check permits only notification changes in the
        // background root. Carry that validated preference intact; competing
        // worker policy changes still fail the same three-way comparison.
        for field in ["saveborne_target_names","saveborne_target_artwork","saveborne_artwork_crop","saveborne_background_sync"]{
            let wanted=self.value.get(field);let before=baseline.value.get(field);let latest=current.value.get(field);
            if wanted==before{
                if let Some(value)=latest{next.value[field]=value.clone();}else{next.value.as_object_mut().ok_or(ConfigurationError::InvalidConfiguration)?.remove(field);}
            }else if latest!=before && latest!=wanted{return Err(ConfigurationError::Changed);}
        }
        // A SteamGridDB credential cannot affect a save operation. Rebase only
        // that leaf, never unknown artwork settings or any cloud/vault key.
        let wanted=self.value.pointer("/steamgriddb/api_key");let before=baseline.value.pointer("/steamgriddb/api_key");let latest=current.value.pointer("/steamgriddb/api_key");
        if wanted==before {
            let artwork=next.value["steamgriddb"].as_object_mut().ok_or(ConfigurationError::InvalidConfiguration)?;
            if let Some(value)=latest {artwork.insert("api_key".into(),value.clone());}else{artwork.remove("api_key");}
        }else if latest!=before && latest!=wanted {return Err(ConfigurationError::Changed);}
        Ok(next)
    }
    pub(crate) fn background_policy(&self)->Result<crate::background_sync::BackgroundPolicy,ConfigurationError>{match self.value.get("saveborne_background_sync"){Some(value)=>serde_json::from_value(value.clone()).map_err(|_|ConfigurationError::InvalidConfiguration),None=>Ok(Default::default())}}
    pub(crate) fn set_background_policy(&mut self,policy:&crate::background_sync::BackgroundPolicy)->Result<(),ConfigurationError>{self.value["saveborne_background_sync"]=serde_json::to_value(policy).map_err(|_|ConfigurationError::InvalidConfiguration)?;Ok(())}
    pub fn cloud_storage_budget(&self,route:&str)->Result<Option<u64>,ConfigurationError>{
        self.cloud_route(route)?.ok_or(ConfigurationError::InvalidConfiguration)?;
        let budgets=match self.value.get("saveborne_storage_budgets"){
            None=>return Ok(None),
            Some(value)=>value.as_object().ok_or(ConfigurationError::InvalidConfiguration)?,
        };
        match budgets.get(route){
            None|Some(Value::Null)=>Ok(None),
            Some(value)=>value.as_u64().filter(|v|(1048576..=1099511627776).contains(v)).map(Some).ok_or(ConfigurationError::InvalidConfiguration),
        }
    }
    pub(crate) fn set_cloud_storage_budget(&mut self,route:&str,limit:Option<u64>)->Result<(),ConfigurationError>{
        self.cloud_route(route)?.ok_or(ConfigurationError::InvalidConfiguration)?;
        if limit.is_some_and(|v|!(1048576..=1099511627776).contains(&v)){return Err(ConfigurationError::InvalidConfiguration)}
        self.cloud_storage_budget(route)?;
        if self.value.get("saveborne_storage_budgets").is_none(){self.value["saveborne_storage_budgets"]=json!({});}
        self.value["saveborne_storage_budgets"][route]=json!(limit);Ok(())
    }
    /// Independent first-run settings. This never reads or modifies a legacy
    /// installation and must only be saved into a new profile generation store.
    pub fn fresh() -> Result<Self, ConfigurationError> {
        Self::fresh_with_recovery_key(None)
    }
    /// First-run initialization only. Never use to change an existing profile.
    /// The caller must commit with expected=None in an empty generation store.
    pub(crate) fn fresh_with_recovery_key(recovery: Option<&[u8]>) -> Result<Self, ConfigurationError> {
        fn new_secret() -> Result<Zeroizing<String>, ConfigurationError> {
            let mut bytes = Zeroizing::new([0u8; 32]);
            getrandom::getrandom(bytes.as_mut()).map_err(|_| ConfigurationError::InvalidKey)?;
            Ok(Zeroizing::new(
                bytes.iter().map(|b| format!("{b:02x}")).collect(),
            ))
        }
        let identity = new_secret()?;
        let backup = match recovery {
            None => new_secret()?,
            Some(text) => {
                let bytes = crate::normalize_key(text).map_err(|_| ConfigurationError::InvalidKey)?;
                Zeroizing::new(bytes.iter().map(|b| format!("{b:02x}")).collect::<String>())
            }
        };
        let mut config = Self {
            value: json!({"config_version":4,"saveborne_schema":1,
                "server":{"port":40000,"token":identity.as_str(),"autostart":false},
                "peer":{"host":"","port":40000,"timeout":12},
                "cemu":{"mlc_path":"","show_system_titles":false},
                "ui":{"auto_refresh_peer":false,"confirm_force_sync":true},
                "updates":{"source":"none","github_repo":"","channel":"preview","check_on_launch":false},
                "cloud":{"provider":"none","remote":"","folder":"Saveborne","recovery_key":backup.as_str()},
                "paths":{},"steamgriddb":{},"enabled_targets":{},"path_overrides":{},"custom_targets":[]
            }),
        };
        config.ensure_cloud_device_identity()?;
        Ok(config)
    }
    /// Opaque installation identity for revision attribution, separate from LAN
    /// tokens, recovery keys, machine names and save target identifiers.
    pub fn cloud_device_identity(&self) -> Result<Option<&str>, ConfigurationError> {
        let Some(value) = self.value.get("saveborne_cloud_device_identity") else {
            return Ok(None);
        };
        value
            .as_str()
            .filter(|id| {
                id.len() == 64
                    && id
                        .bytes()
                        .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
            })
            .map(Some)
            .ok_or(ConfigurationError::InvalidConfiguration)
    }
    fn clear_presentation(rows: &mut serde_json::Map<String, Value>, id: &str) {
        rows.remove(id);
        // Keep an explicit reset on the new identity. Otherwise discovery and
        // later Steam binding conversion can resurrect the predecessor's edit.
        if id.starts_with("dolphin-wii:") || target_settings::cemu_canonical_id(id)
            .is_some_and(|key| rows.keys().any(|other| other.eq_ignore_ascii_case(&key)))
        {
            rows.insert(id.into(), Value::Null);
        }
    }
    fn target_presentation(&self,section:&str,id:&str)->Option<&Value>{
        let rows=self.value.get(section)?.as_object()?;
        if let Some(value)=rows.get(id){return Some(value);}
        if let Some(canonical)=target_settings::cemu_canonical_id(id){
            let mut candidates=rows.iter().filter(|(key,_)|target_settings::cemu_canonical_id(key).as_deref()==Some(canonical.as_str()));
            let value=candidates.next()?.1;
            return if candidates.next().is_some(){None}else{Some(value)};
        }
        // Presentation only. This proof neither changes a registration nor
        // supplies a save path, source policy or restore destination.
        let legacy=crate::rom_library::legacy_wii_binding(self,id).ok().flatten()?;
        rows.get(legacy.target_ids().first()?)
    }
    pub(crate) fn target_display_name(&self, id: &str) -> Option<&str> {
        self.target_presentation("saveborne_target_names",id)?
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
    }
    pub(crate) fn target_artwork(&self, id: &str) -> Option<&str> {
        self.target_presentation("saveborne_target_artwork",id)?
            .as_str()
            .filter(|s| s.len() <= 32767 && !s.chars().any(char::is_control))
    }
    pub(crate) fn artwork_crop(&self,id:&str)->(f64,f64) {
        let crop = if self.value.get("saveborne_target_artwork").and_then(|rows| rows.get(id)).is_some() {
            self.value.get("saveborne_artwork_crop").and_then(|rows| rows.get(id))
        } else {
            self.target_presentation("saveborne_artwork_crop",id)
        };
        let Some(value)=crop else{return (0.5,0.5);};
        let axis=|name:&str|value[name].as_f64().filter(|v|v.is_finite() && (0.0..=1.0).contains(v)).unwrap_or(0.5);
        (axis("x"),axis("y"))
    }
    pub(crate) fn set_artwork_crop(&mut self,id:&str,x:f64,y:f64)->Result<(),ConfigurationError>{
        if id.is_empty() || id.len()>1024 || id.chars().any(char::is_control) || !x.is_finite() || !y.is_finite() || !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y){return Err(ConfigurationError::InvalidConfiguration);}
        if self.value.get("saveborne_artwork_crop").is_none(){self.value["saveborne_artwork_crop"]=json!({});}
        self.value["saveborne_artwork_crop"].as_object_mut().ok_or(ConfigurationError::InvalidConfiguration)?.insert(id.into(),json!({"x":x,"y":y}));Ok(())
    }
    pub(crate) fn artwork_api_key(&self) -> Option<&str> {
        self.value
            .get("steamgriddb")?
            .get("api_key")?
            .as_str()
            .filter(|s| !s.is_empty())
    }
    pub(crate) fn set_artwork_api_key(&mut self, key: &str) -> Result<(), ConfigurationError> {
        if key.len() > 256
            || (!key.is_empty()
                && (!key.is_ascii() || key.bytes().any(|c| !c.is_ascii_alphanumeric())))
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        self.value["steamgriddb"]["api_key"] = json!(key);
        Ok(())
    }
    pub(crate) fn set_cached_artwork(
        &mut self,
        id: &str,
        path: Option<&Path>,
    ) -> Result<(), ConfigurationError> {
        if id.is_empty() || id.len() > 1024 || id.chars().any(char::is_control) {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        if self.value.get("saveborne_target_artwork").is_none() {
            self.value["saveborne_target_artwork"] = json!({});
        }
        let map = self.value["saveborne_target_artwork"]
            .as_object_mut()
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if let Some(path) = path {
            map.insert(
                id.into(),
                json!(path.to_str().ok_or(ConfigurationError::UnsafePath)?),
            );
        } else {
            Self::clear_presentation(map, id);
        }
        Ok(())
    }
    /// Caller must commit the protected generation before publishing. Malformed
    /// existing identities are held, never regenerated or silently reassigned.
    pub(crate) fn ensure_cloud_device_identity(&mut self) -> Result<String, ConfigurationError> {
        if let Some(id) = self.cloud_device_identity()? {
            return Ok(id.to_owned());
        }
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        self.value["saveborne_cloud_device_identity"] = json!(id);
        Ok(id)
    }
    pub(crate) fn discovery_settings(
        &self,
    ) -> Result<crate::restore_plan::DiscoverySettings, ConfigurationError> {
        let bytes = Zeroizing::new(
            serde_json::to_vec(&self.value)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
        );
        crate::restore_plan::discovery_settings_from_bytes(&bytes)
            .map_err(|_| ConfigurationError::InvalidConfiguration)
    }
    pub(crate) fn backup_key(&self) -> Result<Zeroizing<Vec<u8>>, ConfigurationError> {
        let value = self.value["cloud"]["recovery_key"]
            .as_str()
            .filter(|v| v.len() <= 512)
            .ok_or(ConfigurationError::InvalidKey)?;
        let key = Zeroizing::new(value.as_bytes().to_vec());
        crate::normalize_key(&key).map_err(|_| ConfigurationError::InvalidKey)?;
        Ok(key)
    }
    pub(crate) fn authorize_backup_source(
        &self,
        source: &crate::BackupSource,
    ) -> Result<(), ConfigurationError> {
        if !source.enabled || self.enabled(&source.id) == Some(false) || self.target_hidden(&source.id) {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        if let Some(path) = self.path_override(&source.id) {
            if crate::discovery_fs::path_key(Path::new(path))
                != crate::discovery_fs::path_key(&source.path)
            {
                return Err(ConfigurationError::Changed);
            }
        }
        let custom = self.value["custom_targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"].as_str() == Some(source.id.as_str()));
        if let Some(target) = custom {
            let path = self
                .path_override(&source.id)
                .or_else(|| target["path"].as_str())
                .ok_or(ConfigurationError::InvalidConfiguration)?;
            if target["kind"].as_str() != Some(source.kind.as_str())
                || crate::discovery_fs::path_key(Path::new(path))
                    != crate::discovery_fs::path_key(&source.path)
                || (target["enabled"].as_bool() == Some(false)
                    && self.enabled(&source.id) != Some(true))
            {
                return Err(ConfigurationError::Changed);
            }
        } else if source.id.starts_with("custom:") {
            return Err(ConfigurationError::Changed);
        } else if matches!(
            source.id.split(':').next(),
            Some("xemu" | "xenia" | "quiver")
        ) && self.enabled(&source.id) != Some(true)
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(())
    }
    pub fn process_bindings(
        &self,
    ) -> Result<std::collections::BTreeMap<String, Vec<String>>, ConfigurationError> {
        let Some(value) = self.value.get("saveborne_process_bindings") else {
            return Ok(Default::default());
        };
        serde_json::from_value(value.clone()).map_err(|_| ConfigurationError::InvalidConfiguration)
    }
    pub fn set_process_binding(
        &mut self,
        id: &str,
        executables: Vec<String>,
    ) -> Result<(), ConfigurationError> {
        if id.is_empty()
            || id.len() > 1024
            || executables.len() > 32
            || executables
                .iter()
                .any(|v| v.is_empty() || v.len() > 32767 || v.chars().any(char::is_control))
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        if self.value.get("saveborne_process_bindings").is_none() {
            self.value["saveborne_process_bindings"] = json!({});
        }
        let map = self.value["saveborne_process_bindings"]
            .as_object_mut()
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if executables.is_empty() {
            map.remove(id);
        } else {
            map.insert(id.into(), json!(executables));
        }
        Ok(())
    }
    /// Registered launch commands also identify writers. Keep these separate
    /// from explicit save-location policy: adding an unrelated Steam shortcut
    /// must not invalidate an already frozen session's source-policy digest.
    pub(crate) fn operation_process_bindings(&self)->Result<BTreeMap<String,Vec<String>>,ConfigurationError>{
        let mut result=self.process_bindings()?;
        for binding in self.launch_bindings()?.into_values().map(crate::LaunchBinding){
            for target in binding.target_ids(){let rows=result.entry(target.clone()).or_default();let executable=binding.command().0;if !rows.iter().any(|row|crate::discovery_fs::path_key(Path::new(row))==crate::discovery_fs::path_key(Path::new(executable))){rows.push(executable.into());}}
        }
        Ok(result)
    }

    pub fn sync_baselines(&self) -> Result<crate::SyncBaselines, ConfigurationError> {
        match self.value.get("saveborne_sync") {
            None => Ok(crate::SyncBaselines::default()),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| ConfigurationError::InvalidConfiguration),
        }
    }
    // Informational only. This never grants access or establishes Drive connectivity.
    pub(crate) fn last_paired_device(&self) -> Option<&str> {
        let receipt = self.value.get("saveborne_last_pairing")?;
        if receipt.get("context")?.as_str()? != self.backup_key_context().ok()? { return None; }
        receipt.get("device")?.as_str().filter(|s| !s.trim().is_empty() && s.len() <= 480 && !s.chars().any(char::is_control))
    }
    pub(crate) fn remember_pairing(&mut self, device: &str) -> Result<(), ConfigurationError> {
        self.value["saveborne_last_pairing"] = json!({"context":self.backup_key_context()?,"device":device});
        Ok(())
    }

    pub(crate) fn backup_key_context(&self) -> Result<String, ConfigurationError> {
        let backup = self.backup_key()?;
        let normalized =
            crate::normalize_key(&backup).map_err(|_| ConfigurationError::InvalidKey)?;
        let mut digest = Sha256::new();
        digest.update(b"saveborne-key-context-v1\0");
        digest.update(normalized.as_ref());
        Ok(format!("{:x}", digest.finalize()))
    }
    /// Verified export OR an existing key-file match for this current identity.
    /// Neither proves off-device custody or compatibility with every old backup.
    pub fn recovery_key_export_recorded(&self) -> Result<bool, ConfigurationError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Receipt {
            schema: u32,
            key_context: String,
        }
        let mut recorded = false;
        for field in [
            "saveborne_recovery_key_export",
            "saveborne_recovery_key_confirmation",
        ] {
            if let Some(value) = self.value.get(field) {
                let receipt: Receipt = serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?;
                recorded |=
                    receipt.schema == 1 && receipt.key_context == self.backup_key_context()?;
            }
        }
        Ok(recorded)
    }
    pub(crate) fn record_recovery_key_export(&mut self) -> Result<(), ConfigurationError> {
        self.value["saveborne_recovery_key_export"] = json!({
            "schema":1,"key_context":self.backup_key_context()?
        });
        Ok(())
    }
    pub(crate) fn record_recovery_key_confirmation(&mut self) -> Result<(), ConfigurationError> {
        self.value["saveborne_recovery_key_confirmation"] =
            json!({"schema":1,"key_context":self.backup_key_context()?});
        Ok(())
    }
    fn cloud_routes(&self) -> Result<BTreeMap<String, crate::CloudSyncRoute>, ConfigurationError> {
        let routes: BTreeMap<String, crate::CloudSyncRoute> =
            match self.value.get("saveborne_cloud_routes") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if routes.len() > 128
            || routes
                .iter()
                .any(|(id, route)| !route.valid() || id != route.id())
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(routes)
    }
    /// Add a route descriptor without changing credentials, recovery keys or old
    /// routes. Provider/account/vault/key changes always receive a different ID.
    pub fn create_cloud_route(
        &mut self,
        provider: String,
        account_identity: String,
        vault_identity: String,
    ) -> Result<crate::CloudSyncRoute, ConfigurationError> {
        let context = self.backup_key_context()?;
        let mut routes = self.cloud_routes()?;
        if let Some(route) = routes.values().find(|r| {
            r.provider() == provider
                && r.account_identity() == account_identity
                && r.vault_identity() == vault_identity
                && r.key_context() == context
        }) {
            return Ok(route.clone());
        }
        if routes.len() >= 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let route =
            crate::CloudSyncRoute::create(provider, account_identity, vault_identity, context)?;
        if routes.contains_key(route.id()) {
            return Err(ConfigurationError::Changed);
        }
        routes.insert(route.id().into(), route.clone());
        self.value["saveborne_cloud_routes"] =
            serde_json::to_value(routes).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(route)
    }
    pub fn cloud_route(
        &self,
        id: &str,
    ) -> Result<Option<crate::CloudSyncRoute>, ConfigurationError> {
        Ok(self.cloud_routes()?.remove(id))
    }
    pub fn selected_cloud_route(
        &self,
    ) -> Result<Option<crate::CloudSyncRoute>, ConfigurationError> {
        match self.selected_sync_destination()? {
            Some(crate::SyncDestination::Cloud { route_id }) => self.cloud_route(&route_id),
            _ => Ok(None),
        }
    }
    fn legacy_selected_cloud_route(
        &self,
    ) -> Result<Option<crate::CloudSyncRoute>, ConfigurationError> {
        let Some(value) = self.value.get("saveborne_selected_cloud_route") else {
            return Ok(None);
        };
        if value.is_null() {
            return Ok(None);
        }
        let id = value
            .as_str()
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        let route = self
            .cloud_route(id)?
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if route.key_context() != self.backup_key_context()? {
            return Err(ConfigurationError::Changed);
        }
        Ok(Some(route))
    }
    pub(crate) fn select_cloud_route(&mut self, route_id: &str) -> Result<(), ConfigurationError> {
        self.select_sync_destination(Some(crate::SyncDestination::Cloud {
            route_id: route_id.into(),
        }))
    }
    pub(crate) fn drive_vault_creations(
        &self,
    ) -> Result<BTreeMap<String, crate::google_drive::VaultCreationRecord>, ConfigurationError>
    {
        let records: BTreeMap<String, crate::google_drive::VaultCreationRecord> =
            match self.value.get("saveborne_drive_vault_creations") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if records.len() > 32 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let context = self.backup_key_context()?;
        if records.iter().any(|(id, r)| {
            !r.intent.valid()
                || r.intent.storage_id() != *id
                || r.key_context != context
                || r.completed_version
                    .as_deref()
                    .is_some_and(|v| v.parse::<u64>().ok().is_none_or(|v| v == 0))
        }) {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(records)
    }
    /// Commit the returned profile generation before creating the remote folder.
    /// Preparations never change defaults, existing routes, credentials or keys.
    pub fn remember_drive_vault_creation(
        &mut self,
        intent: &crate::DriveVaultCreation,
    ) -> Result<(), ConfigurationError> {
        if !intent.valid() {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let mut records = self.drive_vault_creations()?;
        let id = intent.storage_id();
        if let Some(record) = records.get(&id) {
            return if record.intent == *intent {
                Ok(())
            } else {
                Err(ConfigurationError::Changed)
            };
        }
        if records.len() >= 32 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        records.insert(
            id,
            crate::google_drive::VaultCreationRecord {
                intent: intent.clone(),
                key_context: self.backup_key_context()?,
                completed_version: None,
            },
        );
        self.value["saveborne_drive_vault_creations"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn pending_drive_vault_creations(
        &self,
        account: &str,
    ) -> Result<Vec<crate::DriveVaultCreation>, ConfigurationError> {
        Ok(self
            .drive_vault_creations()?
            .into_values()
            .filter(|r| r.intent.account_identity() == account && r.completed_version.is_none())
            .map(|r| r.intent)
            .collect())
    }
    /// Records creation only, not selection or sync authorization. A setup host
    /// must re-verify the folder and decrypt history before binding a cloud route.
    pub fn acknowledge_drive_vault_creation(
        &mut self,
        vault: &crate::DriveVault,
    ) -> Result<(), ConfigurationError> {
        let mut records = self.drive_vault_creations()?;
        let id = format!("{}:{}", vault.account_identity(), vault.folder_id());
        let record = records.get_mut(&id).ok_or(ConfigurationError::Changed)?;
        if record.intent.name() != vault.name()
            || record
                .completed_version
                .as_deref()
                .is_some_and(|v| v != vault.version())
        {
            return Err(ConfigurationError::Changed);
        }
        record.completed_version = Some(vault.version().into());
        self.value["saveborne_drive_vault_creations"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub(crate) fn drive_snapshot_publications(
        &self,
    ) -> Result<BTreeMap<String, crate::google_drive::SnapshotPublicationRecord>, ConfigurationError>
    {
        let records: BTreeMap<String, crate::google_drive::SnapshotPublicationRecord> =
            match self.value.get("saveborne_drive_snapshot_publications") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if records.len() > 256 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let key = self.backup_key()?;
        for (id, record) in &records {
            let route = self
                .cloud_route(record.intent.route_id())?
                .ok_or(ConfigurationError::InvalidConfiguration)?;
            record
                .intent
                .validate_for(&route, &key)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
            if record.intent.storage_id() != *id
                || record
                    .complete
                    .as_ref()
                    .is_some_and(|receipt| !record.intent.matches(receipt))
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(records)
    }
    /// Commit initial preparation before cloud creates, and session changes before
    /// the first PUT. A completed upload's identity/session is immutable.
    pub fn remember_drive_snapshot_publication(
        &mut self,
        intent: &crate::DriveSnapshotPublication,
    ) -> Result<(), ConfigurationError> {
        let mut records = self.drive_snapshot_publications()?;
        let route = self
            .cloud_route(intent.route_id())?
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        intent
            .validate_for(&route, &self.backup_key()?)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let id = intent.storage_id();
        if let Some(record) = records.get_mut(&id) {
            if !record.intent.valid_successor(intent)
                || record.complete.is_some() && record.intent != *intent
            {
                return Err(ConfigurationError::Changed);
            }
            record.intent = intent.clone();
        } else {
            if records.len() >= 256 {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            records.insert(
                id,
                crate::google_drive::SnapshotPublicationRecord {
                    intent: intent.clone(),
                    complete: None,
                },
            );
        }
        self.value["saveborne_drive_snapshot_publications"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn pending_drive_snapshot_publications(
        &self,
        route_id: &str,
    ) -> Result<Vec<crate::DriveSnapshotPublication>, ConfigurationError> {
        if self.cloud_route(route_id)?.is_none() {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(self
            .drive_snapshot_publications()?
            .into_values()
            .filter(|r| r.intent.route_id() == route_id && r.complete.is_none())
            .map(|r| r.intent)
            .collect())
    }
    pub fn acknowledge_drive_snapshot(
        &mut self,
        receipt: &crate::DriveSnapshotReceipt,
    ) -> Result<(), ConfigurationError> {
        let mut records = self.drive_snapshot_publications()?;
        let record = records
            .get_mut(&receipt.storage_id())
            .ok_or(ConfigurationError::Changed)?;
        if !record.intent.matches(receipt)
            || record.complete.as_ref().is_some_and(|old| old != receipt)
        {
            return Err(ConfigurationError::Changed);
        }
        record.complete = Some(receipt.clone());
        self.value["saveborne_drive_snapshot_publications"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub(crate) fn drive_publications(
        &self,
    ) -> Result<BTreeMap<String, crate::google_drive::PublicationRecord>, ConfigurationError> {
        let records: BTreeMap<String, crate::google_drive::PublicationRecord> =
            match self.value.get("saveborne_drive_publications") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if records.len() > 256 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let key = self.backup_key()?;
        for (id, record) in &records {
            let route = self
                .cloud_route(record.intent.route_id())?
                .ok_or(ConfigurationError::InvalidConfiguration)?;
            record
                .intent
                .validate_for(&route, &key)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
            if record.intent.storage_id() != *id
                || record
                    .complete
                    .as_ref()
                    .is_some_and(|receipt| !receipt.matches(&record.intent))
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(records)
    }
    /// Commit the returned configuration generation before sending a create.
    /// A retry cannot substitute another reserved ID/ciphertext for this revision.
    pub fn remember_drive_publication(
        &mut self,
        intent: &crate::DriveRevisionPublication,
    ) -> Result<(), ConfigurationError> {
        let mut records = self.drive_publications()?;
        let route = self
            .cloud_route(intent.route_id())?
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        intent
            .validate_for(&route, &self.backup_key()?)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let id = intent.storage_id();
        if let Some(record) = records.get(&id) {
            return if record.intent == *intent {
                Ok(())
            } else {
                Err(ConfigurationError::Changed)
            };
        }
        if records.len() >= 256 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        records.insert(
            id,
            crate::google_drive::PublicationRecord {
                intent: intent.clone(),
                complete: None,
            },
        );
        self.value["saveborne_drive_publications"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn pending_drive_publications(
        &self,
        route_id: &str,
    ) -> Result<Vec<crate::DriveRevisionPublication>, ConfigurationError> {
        if self.cloud_route(route_id)?.is_none() {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(self
            .drive_publications()?
            .into_values()
            .filter(|r| r.intent.route_id() == route_id && r.complete.is_none())
            .map(|r| r.intent)
            .collect())
    }
    pub fn acknowledge_drive_publication(
        &mut self,
        receipt: &crate::PublishedDriveRevision,
    ) -> Result<(), ConfigurationError> {
        let mut records = self.drive_publications()?;
        let record = records
            .get_mut(&receipt.storage_id())
            .ok_or(ConfigurationError::Changed)?;
        if !receipt.matches(&record.intent)
            || record.complete.as_ref().is_some_and(|old| old != receipt)
        {
            return Err(ConfigurationError::Changed);
        }
        record.complete = Some(receipt.clone());
        self.value["saveborne_drive_publications"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn cloud_history(&self, route_id: &str) -> Result<crate::CloudHistory, ConfigurationError> {
        let route = self
            .cloud_route(route_id)?
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if route.key_context() != self.backup_key_context()? {
            return Err(ConfigurationError::InvalidKey);
        }
        let histories = self
            .value
            .get("saveborne_cloud_histories")
            .map(|v| {
                v.as_object()
                    .filter(|v| v.len() <= 128)
                    .ok_or(ConfigurationError::InvalidConfiguration)
            })
            .transpose()?;
        let history: crate::CloudHistory = match histories.and_then(|m| m.get(route_id)) {
            None => crate::CloudHistory::new(&route)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
        };
        history
            .validate()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        if !history.belongs_to(&route) {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(history)
    }
    /// Append-only observed history and forward-only verified baselines. This
    /// changes neither default selection nor pending jobs, keys or other routes.
    pub fn set_cloud_history(
        &mut self,
        route_id: &str,
        history: &crate::CloudHistory,
    ) -> Result<(), ConfigurationError> {
        history
            .validate()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let previous = self.cloud_history(route_id)?;
        if !history.succeeds(&previous) {
            return Err(ConfigurationError::Changed);
        }
        let value =
            serde_json::to_value(history).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        if self.value.get("saveborne_cloud_histories").is_none() {
            self.value["saveborne_cloud_histories"] = serde_json::json!({});
        }
        let histories = self.value["saveborne_cloud_histories"]
            .as_object_mut()
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if !histories.contains_key(route_id) && histories.len() >= 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        histories.insert(route_id.into(), value);
        Ok(())
    }
    fn google_drive_accounts(
        &self,
    ) -> Result<BTreeMap<String, crate::GoogleDriveAccount>, ConfigurationError> {
        let Some(value) = self.value.get("saveborne_google_accounts") else {
            return Ok(BTreeMap::new());
        };
        let values = value
            .as_object()
            .filter(|v| v.len() <= 128)
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        let mut accounts = BTreeMap::new();
        for (id, value) in values {
            let account = crate::GoogleDriveAccount::from_value(value)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
            if account.storage_id() != *id {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            accounts.insert(id.clone(), account);
        }
        Ok(accounts)
    }
    pub fn google_drive_account(
        &self,
        account_identity: &str,
        client_id: &str,
    ) -> Result<Option<crate::GoogleDriveAccount>, ConfigurationError> {
        let key = crate::google_oauth::account_storage_id(account_identity, client_id);
        Ok(self.google_drive_accounts()?.remove(&key))
    }
    /// Store only after Drive's account proof. The next encrypted generation must
    /// be committed by the host before enabling any background cloud operation.
    /// This does not select a route, enable cloud, change keys or remove accounts.
    pub fn remember_google_drive_account(
        &mut self,
        verified: &crate::VerifiedGoogleDriveAccount,
    ) -> Result<(), ConfigurationError> {
        let mut accounts = self.google_drive_accounts()?;
        let id = crate::google_oauth::account_storage_id(
            verified.account_identity(),
            verified.client_id(),
        );
        let stored = verified
            .stored(accounts.get(&id))
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        if !accounts.contains_key(&id) && accounts.len() >= 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        accounts.insert(id, stored);
        self.value["saveborne_google_accounts"] = Value::Object(
            accounts
                .into_iter()
                .map(|(id, account)| (id, account.to_protected_value()))
                .collect(),
        );
        Ok(())
    }
    fn check_destination(
        &self,
        destination: &crate::SyncDestination,
    ) -> Result<(), ConfigurationError> {
        if !destination.valid() {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        match destination {
            crate::SyncDestination::Cloud { route_id } => {
                let route = self
                    .cloud_route(route_id)?
                    .ok_or(ConfigurationError::InvalidConfiguration)?;
                if route.key_context() != self.backup_key_context()? {
                    return Err(ConfigurationError::InvalidKey);
                }
            }
            crate::SyncDestination::Peer { trusted_key } => {
                if self.paired_peer()?.trusted_key() != *trusted_key {
                    return Err(ConfigurationError::Changed);
                }
            }
        }
        Ok(())
    }
    pub fn select_sync_destination(
        &mut self,
        destination: Option<crate::SyncDestination>,
    ) -> Result<(), ConfigurationError> {
        if let Some(destination) = &destination {
            self.check_destination(destination)?;
        }
        self.value["saveborne_sync_destination"] = serde_json::to_value(destination)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn selected_sync_destination(
        &self,
    ) -> Result<Option<crate::SyncDestination>, ConfigurationError> {
        let destination: Option<crate::SyncDestination> =
            match self.value.get("saveborne_sync_destination") {
                None => {
                    self.legacy_selected_cloud_route()?
                        .map(|route| crate::SyncDestination::Cloud {
                            route_id: route.id().into(),
                        })
                }
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if let Some(destination) = &destination {
            self.check_destination(destination)?;
        }
        Ok(destination)
    }
    pub(crate) fn launch_bindings(
        &self,
    ) -> Result<BTreeMap<String, crate::launch_bindings::StoredLaunchBinding>, ConfigurationError>
    {
        let bindings: BTreeMap<String, crate::launch_bindings::StoredLaunchBinding> =
            match self.value.get("saveborne_launch_bindings") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if bindings.len() > 5000 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for (id, binding) in &bindings {
            binding
                .validate()
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
            if binding.id() != id {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(bindings)
    }
    pub fn launch_binding(
        &self,
        id: &str,
    ) -> Result<Option<crate::LaunchBinding>, ConfigurationError> {
        Ok(self.launch_bindings()?.remove(id).map(crate::LaunchBinding))
    }
    pub fn register_launch_binding(
        &mut self,
        spec: crate::LaunchBindingSpec,
    ) -> Result<crate::LaunchBinding, ConfigurationError> {
        let binding = crate::LaunchBinding::register(spec)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        self.authorize_launch_binding(&binding)?;
        let mut bindings = self.launch_bindings()?;
        if bindings.len() >= 5000 || bindings.contains_key(binding.id()) {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        bindings.insert(binding.id().into(), binding.0.clone());
        self.value["saveborne_launch_bindings"] =
            serde_json::to_value(bindings).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(binding)
    }
    pub fn replace_launch_binding(
        &mut self,
        id: &str,
        expected_fingerprint: &str,
        spec: crate::LaunchBindingSpec,
    ) -> Result<crate::LaunchBinding, ConfigurationError> {
        let mut bindings = self.launch_bindings()?;
        let previous =
            crate::LaunchBinding(bindings.get(id).ok_or(ConfigurationError::Changed)?.clone());
        if previous
            .fingerprint()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?
            != expected_fingerprint
        {
            return Err(ConfigurationError::Changed);
        }
        let next = crate::LaunchBinding::with_id(id.into(), spec)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        next.verify_program()
            .map_err(|_| ConfigurationError::UnsafePath)?;
        self.authorize_launch_binding(&next)?;
        bindings.insert(id.into(), next.0.clone());
        self.value["saveborne_launch_bindings"] =
            serde_json::to_value(bindings).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(next)
    }
    /// Registration metadata only, for a recomputed ROM-only Quiver proposal.
    /// Does NOT grant launch/source authority: ordinary authorization remains
    /// strict until exclusive launch admission applies the retained opt-in.
    pub(crate) fn register_deferred_quiver_launch(
        &mut self,spec:crate::LaunchBindingSpec,game:crate::rom_library::RomGame,
        previous:Option<(&str,&str)>,receive_before_play:bool,
    )->Result<crate::LaunchBinding,ConfigurationError>{
        if game.adapter!="quiver" || game.emulator!="Quiver" || !game.id.starts_with("quiver:") || spec.targets!=[game.id.clone()] || self.enabled(&game.id).is_some(){return Err(ConfigurationError::InvalidConfiguration);}
        let mut bindings=self.launch_bindings()?;
        let mut binding=if let Some((id,fingerprint))=previous{
            let old=self.launch_binding(id)?.ok_or(ConfigurationError::Changed)?;
            if old.fingerprint().map_err(|_|ConfigurationError::Changed)?!=fingerprint || old.target_ids()!=[game.id.clone()]{return Err(ConfigurationError::Changed);}
            crate::LaunchBinding::with_id(id.into(),spec)
        }else{
            if bindings.len()>=5000{return Err(ConfigurationError::InvalidConfiguration);}
            crate::LaunchBinding::register(spec)
        }.map_err(|_|ConfigurationError::InvalidConfiguration)?;
        binding.verify_program().map_err(|_|ConfigurationError::UnsafePath)?;
        let destination=binding.destination().filter(|d|matches!(d,crate::SyncDestination::Cloud{..})).ok_or(ConfigurationError::InvalidConfiguration)?;self.check_destination(destination)?;
        binding.set_receive_before_play(receive_before_play);
        let mut pending=crate::rom_library::PendingRom::new(game,&binding)?;pending.defer_opt_in(true);
        let mut rows=self.pending_roms()?;rows.insert(binding.id().into(),pending);if rows.len()>128{return Err(ConfigurationError::InvalidConfiguration);}
        if previous.is_none() && bindings.contains_key(binding.id()){return Err(ConfigurationError::Changed);}
        bindings.insert(binding.id().into(),binding.0.clone());
        self.value["saveborne_launch_bindings"]=serde_json::to_value(bindings).map_err(|_|ConfigurationError::InvalidConfiguration)?;
        self.set_pending_roms(&rows)?;Ok(binding)
    }
    pub fn set_launch_binding_enabled(
        &mut self,
        id: &str,
        expected_fingerprint: &str,
        enabled: bool,
    ) -> Result<crate::LaunchBinding, ConfigurationError> {
        let mut bindings = self.launch_bindings()?;
        let mut binding =
            crate::LaunchBinding(bindings.get(id).ok_or(ConfigurationError::Changed)?.clone());
        if binding
            .fingerprint()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?
            != expected_fingerprint
        {
            return Err(ConfigurationError::Changed);
        }
        if enabled {
            binding
                .verify_program()
                .map_err(|_| ConfigurationError::UnsafePath)?;
            self.authorize_launch_binding(&binding)?;
        }
        binding.set_enabled(enabled);
        bindings.insert(id.into(), binding.0.clone());
        self.value["saveborne_launch_bindings"] =
            serde_json::to_value(bindings).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(binding)
    }
    pub(crate) fn set_launch_receive_before_play(&mut self,id:&str,enabled:bool)->Result<(),ConfigurationError>{
        let mut bindings=self.launch_bindings()?;
        let mut binding=crate::LaunchBinding(bindings.get(id).ok_or(ConfigurationError::Changed)?.clone());
        if enabled{if !matches!(binding.destination(),Some(crate::SyncDestination::Cloud{..})){return Err(ConfigurationError::InvalidConfiguration);}self.authorize_launch_binding(&binding)?;}
        binding.set_receive_before_play(enabled);
        bindings.insert(id.into(),binding.0);
        self.value["saveborne_launch_bindings"]=serde_json::to_value(bindings).map_err(|_|ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    fn authorize_launch_binding(
        &self,
        binding: &crate::LaunchBinding,
    ) -> Result<(), ConfigurationError> {
        if let Some(destination) = binding.destination() {
            self.check_destination(destination)?;
        }
        for id in binding.target_ids() {
            let enabled = self.enabled(id);
            if enabled == Some(false)
                || matches!(id.split(':').next(), Some("xemu" | "xenia" | "quiver"))
                    && enabled != Some(true)
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            if id.starts_with("custom:") {
                let custom = self.value["custom_targets"]
                    .as_array()
                    .and_then(|a| a.iter().find(|t| t["id"].as_str() == Some(id.as_str())))
                    .ok_or(ConfigurationError::InvalidConfiguration)?;
                if custom["enabled"].as_bool() == Some(false) && enabled != Some(true) {
                    return Err(ConfigurationError::InvalidConfiguration);
                }
            }
        }
        Ok(())
    }
    // Keep an explicit reason outside the legacy session format. Older holds,
    // conflicts and interrupted game exits cannot be inferred to be login failures.
    pub(crate) fn login_hold_id(&self, target: &str) -> Option<&str> {
        self.value.get("saveborne_drive_login_holds")?.get(target)?.as_str()
    }

    // Only for a verified matching capture. The caller completes or retires
    // this retry in the same commit, never publishing an intermediate queue.
    pub(crate) fn resume_matching_login_hold(
        &mut self, expected: &crate::GameSessionRecord,
    ) -> Result<crate::GameSessionRecord, ConfigurationError> {
        let [target] = expected.target_ids() else { return Err(ConfigurationError::Changed) };
        let mut sessions = self.game_sessions_live()?;
        if self.login_hold_id(target) != Some(expected.id())
            || sessions.get(expected.id()) != Some(expected)
            || !sessions.resume_after_google_login(expected.id())
        {
            return Err(ConfigurationError::Changed);
        }
        let resumed = sessions.get(expected.id()).ok_or(ConfigurationError::Changed)?.clone();
        self.set_game_sessions(&sessions)?;
        self.value["saveborne_drive_login_holds"].as_object_mut()
            .ok_or(ConfigurationError::Changed)?.remove(target);
        Ok(resumed)
    }

    pub(crate) fn prior_login_hold(&self, binding: &crate::LaunchBinding) -> Option<crate::GameSessionRecord> {
        let [target] = binding.target_ids() else { return None };
        let id = self.login_hold_id(target)?;
        let sessions = self.game_sessions_live().ok()?;
        let record = sessions.get(id)?;
        binding.verify_session_identity(record).ok()?;
        (record.phase() == crate::GamePhase::ReviewRequired).then(|| record.clone())
    }

    pub(crate) fn hold_for_google_login(&mut self, record: &crate::GameSessionRecord) {
        let [target] = record.target_ids() else { return };
        let Ok(sessions) = self.game_sessions_live() else { return };
        if sessions.get(record.id()) != Some(record) || record.phase() != crate::GamePhase::ReviewRequired {
            return;
        }
        let mut held = self.value["saveborne_drive_login_holds"].as_object().cloned().unwrap_or_default();
        held.retain(|_, id| id.as_str().is_some_and(|id| sessions.get(id).is_some()));
        held.insert(target.clone(), Value::String(record.id().to_owned()));
        self.value["saveborne_drive_login_holds"] = Value::Object(held);
    }

    pub(crate) fn resume_google_uploads(&mut self, account: &str, requested: Option<&str>, sequence: u64) -> Result<usize, ConfigurationError> {
        let Some(mut held) = self.value["saveborne_drive_login_holds"].as_object().cloned() else { return Ok(0) };
        let route = match requested {
            Some(id) => self.cloud_route(id)?,
            None => self.selected_cloud_route()?,
        };
        let Some(route) = route else { return Ok(0) };
        let route_id = route.id();
        if route.account_identity() != account || route.provider() != "google-drive"
            || route.key_context() != self.backup_key_context()? { return Ok(0) }
        let mut sessions = self.game_sessions_live()?;
        let mut statuses = crate::launch_settings::status_rows(self)?;
        let mut resumed = 0;
        held.retain(|target, value| {
            let Some(id) = value.as_str() else { return false };
            let Some(record) = sessions.get(id) else { return false };
            if record.target_ids() != std::slice::from_ref(target)
                || record.phase() != crate::GamePhase::ReviewRequired { return false }
            if !matches!(record.destination(),Some(crate::SyncDestination::Cloud{route_id: owner}) if owner==route_id) { return true }
            let binding_id = record.binding_id().to_owned();
            if self.target_publication_enabled(target)
                && self.launch_binding(&binding_id).ok().flatten().is_some_and(|binding|
                    binding.enabled() && binding.verify_session_identity(record).is_ok())
                && self.frozen_session_sources(id).ok().flatten().is_some()
                && sessions.resume_after_google_login(id)
            {
                resumed += 1;
                // Replace only the resolved login warning for this captured game.
                // A requeued upload has no verified cloud receipt yet.
                if let Some(row) = statuses.get_mut(&binding_id)
                    && row.stage == 6 && matches!(row.code, 40 | 42)
                {
                    row.stage = 7;
                    row.code = 0;
                    row.sequence = sequence.saturating_add(1);
                    row.acknowledged = false;
                }
            }
            false
        });
        if resumed != 0 {
            self.set_game_sessions(&sessions)?;
            self.set_launch_status_rows(&statuses)?;
        }
        self.value["saveborne_drive_login_holds"] = Value::Object(held);
        Ok(resumed)
    }

    /// Commits only a BeforePlay session; it does not authorize game launch or
    /// accept a comparison as a verified synchronization result.
    pub fn prepare_launch_session(
        &mut self,
        binding_id: &str,
    ) -> Result<crate::GameSessionRecord, ConfigurationError> {
        let binding = self
            .launch_binding(binding_id)?
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        self.authorize_launch_binding(&binding)?;
        let source_policy = self.source_policy_fingerprint()?;
        let mut sessions = self.game_sessions()?;
        let active: Vec<_> = sessions
            .iter()
            .filter(|r| {
                r.binding_id() == binding_id
                    && matches!(
                        r.phase(),
                        crate::GamePhase::BeforePlay
                            | crate::GamePhase::LaunchReady
                            | crate::GamePhase::Launching
                            | crate::GamePhase::Playing
                            | crate::GamePhase::WaitingForStableSaves
                    )
            })
            .cloned()
            .collect();
        if !active.is_empty() {
            if active.len() != 1 || active[0].phase() != crate::GamePhase::BeforePlay {
                return Err(ConfigurationError::Busy);
            }
            binding
                .verify_session(&active[0])
                .map_err(|_| ConfigurationError::Changed)?;
            if active[0].source_policy_fingerprint() != Some(source_policy.as_str()) {
                return Err(ConfigurationError::Changed);
            }
            self.set_game_sessions(&sessions)?;
            return Ok(active[0].clone());
        }
        let mut record = binding
            .new_session()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        record
            .bind_source_policy(source_policy)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let retired = sessions.reserve_launch_slot()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        sessions
            .save(record.clone())
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        // A later game session supersedes any automatic reconnect attempt.
        if let Some(held) = self.value.get_mut("saveborne_drive_login_holds").and_then(Value::as_object_mut) {
            for target in record.target_ids() { held.remove(target); }
        }
        // Rotate the frozen source plan in the same encrypted generation as
        // its session. Never remove backups, receipts or earlier generations.
        let plans = if let Some(id) = retired {
            let mut plans = self.frozen_session_source_map()?;
            plans.remove(&id);
            Some(serde_json::to_value(plans).map_err(|_| ConfigurationError::InvalidConfiguration)?)
        } else {
            None
        };
        self.set_game_sessions(&sessions)?;
        if let Some(plans) = plans {
            self.value["saveborne_session_sources"] = plans;
        }
        Ok(record)
    }
    // A refused cloud check has no game process or post-game capture. Keep
    // restore-linked records for review, even if the transfer failed later.
    pub(crate) fn finish_refused_preplay(
        &mut self, expected: &crate::GameSessionRecord,
    ) -> Result<(), ConfigurationError> {
        let mut sessions = self.game_sessions_live()?;
        let mut plans = self.frozen_session_source_map()?;
        let plan = plans.get(expected.id()).ok_or(ConfigurationError::Changed)?;
        if Some(plan.fingerprint()?.as_str()) != expected.runtime_source_fingerprint() {
            return Err(ConfigurationError::Changed);
        }
        sessions.release_preplay(expected).map_err(|_| ConfigurationError::Changed)?;
        if self.recovery_jobs()?.values().any(|job| {
            job["preplay_session"].as_str() == Some(expected.id())
        }) {
            let mut held = expected.clone();
            held.hold_unstarted().map_err(|_| ConfigurationError::Changed)?;
            sessions.save(held).map_err(|_| ConfigurationError::Changed)?;
        } else {
            plans.remove(expected.id());
            self.value["saveborne_session_sources"] = serde_json::to_value(plans)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        }
        self.set_game_sessions(&sessions)
    }

    // Retire only the retry and its source plan. The recovery journal,
    // immutable snapshot and previous configuration generations stay intact.
    pub(crate) fn retire_replaced_upload(
        &mut self, expected: &crate::GameSessionRecord,
    ) -> Result<(), ConfigurationError> {
        let mut sessions = self.game_sessions_live()?;
        let mut plans = self.frozen_session_source_map()?;
        let plan = plans.remove(expected.id()).ok_or(ConfigurationError::Changed)?;
        if Some(plan.fingerprint()?.as_str()) != expected.runtime_source_fingerprint() {
            return Err(ConfigurationError::Changed);
        }
        sessions.release_replaced_upload(expected).map_err(|_| ConfigurationError::Changed)?;
        self.value["saveborne_session_sources"] = serde_json::to_value(plans)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        self.set_game_sessions(&sessions)
    }

    fn frozen_session_source_map(
        &self,
    ) -> Result<BTreeMap<String, crate::session_sources::FrozenSessionSources>, ConfigurationError>
    {
        let plans: BTreeMap<String, crate::session_sources::FrozenSessionSources> =
            match self.value.get("saveborne_session_sources") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if plans.len() > crate::GameSessions::LIMIT {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for (id, plan) in &plans {
            plan.validate()?;
            if plan.session_id() != id {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(plans)
    }
    pub(crate) fn frozen_session_sources(
        &self,
        session: &str,
    ) -> Result<Option<crate::session_sources::FrozenSessionSources>, ConfigurationError> {
        Ok(self.frozen_session_source_map()?.remove(session))
    }
    pub(crate) fn remember_frozen_session_sources(
        &mut self,
        plan: &crate::session_sources::FrozenSessionSources,
    ) -> Result<(), ConfigurationError> {
        plan.validate()?;
        let mut plans = self.frozen_session_source_map()?;
        let records = self.game_sessions_live()?;
        let record = records
            .get(plan.session_id())
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        if record.runtime_source_fingerprint() != Some(plan.fingerprint()?.as_str()) {
            return Err(ConfigurationError::Changed);
        }
        if let Some(previous) = plans.get(plan.session_id()) {
            if previous.fingerprint()? != plan.fingerprint()? {
                return Err(ConfigurationError::Changed);
            }
        } else if plans.len() >= crate::GameSessions::LIMIT {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        plans.insert(plan.session_id().into(), plan.clone());
        self.value["saveborne_session_sources"] =
            serde_json::to_value(plans).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn game_sessions(&self) -> Result<crate::GameSessions, ConfigurationError> {
        let mut records = self.game_sessions_live()?;
        records.prepare_resume();
        Ok(records)
    }
    pub(crate) fn launch_status_rows(&self)->Result<BTreeMap<String,crate::launch_settings::RecordedStatus>,ConfigurationError>{match self.value.get("saveborne_launch_status"){None=>Ok(BTreeMap::new()),Some(value)=>serde_json::from_value(value.clone()).map_err(|_|ConfigurationError::InvalidConfiguration)}}
    pub(crate) fn pending_roms(&self)->Result<BTreeMap<String,crate::rom_library::PendingRom>,ConfigurationError>{
        let rows:BTreeMap<String,crate::rom_library::PendingRom>=match self.value.get("saveborne_pending_roms"){None=>BTreeMap::new(),Some(value)=>serde_json::from_value(value.clone()).map_err(|_|ConfigurationError::InvalidConfiguration)?};
        if rows.len()>128 || rows.iter().any(|(id,row)|!crate::launch_bindings::binding_id(id) || !row.valid()){return Err(ConfigurationError::InvalidConfiguration)}Ok(rows)
    }
    pub(crate) fn set_pending_roms(&mut self,rows:&BTreeMap<String,crate::rom_library::PendingRom>)->Result<(),ConfigurationError>{self.value["saveborne_pending_roms"]=serde_json::to_value(rows).map_err(|_|ConfigurationError::InvalidConfiguration)?;Ok(())}
    pub(crate) fn set_launch_status_rows(&mut self,rows:&BTreeMap<String,crate::launch_settings::RecordedStatus>)->Result<(),ConfigurationError>{self.value["saveborne_launch_status"]=serde_json::to_value(rows).map_err(|_|ConfigurationError::InvalidConfiguration)?;Ok(())}
    pub(crate) fn reviewed_launch_status(&self)->Result<BTreeMap<String,u64>,ConfigurationError>{let rows:BTreeMap<String,u64>=match self.value.get("saveborne_reviewed_launch_status"){None=>BTreeMap::new(),Some(value)=>serde_json::from_value(value.clone()).map_err(|_|ConfigurationError::InvalidConfiguration)?};if rows.len()>128 || rows.iter().any(|(id,sequence)|!crate::launch_bindings::binding_id(id) || *sequence==0){return Err(ConfigurationError::InvalidConfiguration)}Ok(rows)}
    pub(crate) fn set_reviewed_launch_status(&mut self,rows:&BTreeMap<String,u64>)->Result<(),ConfigurationError>{self.value["saveborne_reviewed_launch_status"]=serde_json::to_value(rows).map_err(|_|ConfigurationError::InvalidConfiguration)?;Ok(())}
    /// Explicit trusted-host update. Does not read the legacy config filename in
    /// the request or persist user-specific shell known folders. Returns changed.
    pub fn remember_windows_discovery_context(
        &mut self,
        request: &crate::WindowsScanRequest,
    ) -> Result<bool, ConfigurationError> {
        // A restarted host may submit only its new choice. Preserve previously
        // stored hints, with explicitly supplied paths taking priority.
        let mut merged = request.clone();
        self.apply_windows_discovery_context(&mut merged)?;
        let context = crate::discovery_context::WindowsDiscoveryContext::from_request(&merged)?;
        let value =
            serde_json::to_value(context).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        if self.value.get("saveborne_windows_discovery") == Some(&value) {
            return Ok(false);
        }
        self.value["saveborne_windows_discovery"] = value;
        Ok(true)
    }
    pub(crate) fn apply_windows_discovery_context(
        &self,
        request: &mut crate::WindowsScanRequest,
    ) -> Result<(), ConfigurationError> {
        let Some(value) = self.value.get("saveborne_windows_discovery") else {
            return Ok(());
        };
        let context: crate::discovery_context::WindowsDiscoveryContext =
            serde_json::from_value(value.clone())
                .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        context.apply(request)
    }
    pub(crate) fn source_policy_fingerprint(&self) -> Result<String, ConfigurationError> {
        let mut policy = json!({"paths":self.value["paths"],"custom_targets":self.value["custom_targets"],"path_overrides":self.value["path_overrides"],
            "enabled_targets":self.value["enabled_targets"],"cemu":self.value["cemu"],"process_bindings":self.value["saveborne_process_bindings"]});
        // Preserve existing session fingerprints when no context was stored.
        if let Some(context) = self.value.get("saveborne_windows_discovery") {
            policy["windows_discovery"] = context.clone();
        }
        let bytes = Zeroizing::new(
            serde_json::to_vec(&policy).map_err(|_| ConfigurationError::InvalidConfiguration)?,
        );
        let mut hash = Sha256::new();
        hash.update(b"saveborne-source-policy-v1\0");
        hash.update(bytes.as_slice());
        Ok(format!("{:x}", hash.finalize()))
    }
    pub(crate) fn game_sessions_live(&self) -> Result<crate::GameSessions, ConfigurationError> {
        let records: crate::GameSessions = match self.value.get("saveborne_game_sessions") {
            None => crate::GameSessions::default(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
        };
        records
            .validate()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(records)
    }
    #[cfg(any(test, feature = "experimental-steam-publication"))]
    pub(crate) fn steam_publications(
        &self,
    ) -> Result<BTreeMap<String, crate::steam_publication::PublicationRecord>, ConfigurationError>
    {
        let jobs: BTreeMap<String, crate::steam_publication::PublicationRecord> =
            match self.value.get("saveborne_steam_publications") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if jobs.len() > 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for (id, job) in &jobs {
            job.validate()?;
            if job.id() != id {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(jobs)
    }
    #[cfg(any(test, feature = "experimental-steam-publication"))]
    pub(crate) fn store_steam_publication(
        &mut self,
        job: &crate::steam_publication::PublicationRecord,
    ) -> Result<(), ConfigurationError> {
        job.validate()?;
        let mut jobs = self.steam_publications()?;
        if let Some(old) = jobs.get(job.id()) {
            job.check_transition(old)?;
        } else {
            if jobs.len() >= 128 {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            if jobs.values().any(|old| old.conflicts(job)) {
                return Err(ConfigurationError::Busy);
            }
        }
        jobs.insert(job.id().into(), job.clone());
        self.value["saveborne_steam_publications"] =
            serde_json::to_value(jobs).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    fn steam_account_map(
        &self,
    ) -> Result<BTreeMap<String, crate::steam_accounts::StoredSteamAccount>, ConfigurationError>
    {
        let map: BTreeMap<String, crate::steam_accounts::StoredSteamAccount> =
            match self.value.get("saveborne_steam_accounts") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if map.len() > 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for (id, account) in &map {
            account.validate()?;
            if account.id() != id {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(map)
    }
    pub fn register_steam_account_instance(
        &mut self,
        account: &crate::SteamAccountInstance,
    ) -> Result<bool, ConfigurationError> {
        account.revalidate()?;
        let mut map = self.steam_account_map()?;
        if map.contains_key(account.id()) {
            return Ok(false);
        }
        if map.len() >= 128 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        map.insert(account.id().into(), account.stored().clone());
        self.value["saveborne_steam_accounts"] =
            serde_json::to_value(map).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(true)
    }
    pub fn steam_account_instance(
        &self,
        id: &str,
    ) -> Result<Option<crate::SteamAccountInstance>, ConfigurationError> {
        self.steam_account_map()?
            .get(id)
            .map(|stored| stored.resolve())
            .transpose()
    }
    /// Reuse explicitly enrolled portable installations, revalidating their
    /// filesystem identity. Missing/moved records are retained, never relocated.
    pub(crate) fn steam_discovery_roots(&self,roots:&[PathBuf])->Result<Vec<PathBuf>,ConfigurationError>{
        if roots.len()>128{return Err(ConfigurationError::InvalidConfiguration);}
        let mut result=roots.to_vec();
        for stored in self.steam_account_map()?.into_values(){
            if let Ok(account)=stored.resolve(){let root=account.installation();if !result.iter().any(|old|crate::discovery_fs::path_key(old)==crate::discovery_fs::path_key(root)){if result.len()>=128{return Err(ConfigurationError::InvalidConfiguration);}result.push(root.to_path_buf());}}
        }Ok(result)
    }
    fn steam_receipts(
        &self,
    ) -> Result<BTreeMap<String, BTreeMap<String, crate::SteamShortcutOwnership>>, ConfigurationError>
    {
        let receipts: BTreeMap<String, BTreeMap<String, crate::SteamShortcutOwnership>> =
            match self.value.get("saveborne_steam_receipts") {
                None => BTreeMap::new(),
                Some(value) => serde_json::from_value(value.clone())
                    .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            };
        if receipts.len() > 128 || receipts.values().map(BTreeMap::len).sum::<usize>() > 5000 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        for (account, bindings) in &receipts {
            if !crate::steam_shortcuts::account_valid(account) {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            for (id, receipt) in bindings {
                if !receipt.valid() || receipt.account() != account || receipt.binding() != id {
                    return Err(ConfigurationError::InvalidConfiguration);
                }
            }
        }
        Ok(receipts)
    }
    pub fn steam_shortcut_ownership(
        &self,
        account: &str,
        binding: &str,
    ) -> Result<Option<crate::SteamShortcutOwnership>, ConfigurationError> {
        Ok(self
            .steam_receipts()?
            .get(account)
            .and_then(|entries| entries.get(binding))
            .cloned())
    }
    /// Call only after a checked native publication succeeds. This method saves
    /// metadata, not a shortcut file; caller still commits the profile revision.
    pub fn record_published_steam_shortcut(
        &mut self,
        receipt: &crate::SteamShortcutOwnership,
    ) -> Result<(), ConfigurationError> {
        if !receipt.valid() {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let mut receipts = self.steam_receipts()?;
        receipts
            .entry(receipt.account().into())
            .or_default()
            .insert(receipt.binding().into(), receipt.clone());
        if receipts.len() > 128 || receipts.values().map(BTreeMap::len).sum::<usize>() > 5000 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        self.value["saveborne_steam_receipts"] =
            serde_json::to_value(receipts).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn forget_removed_steam_shortcut(
        &mut self,
        account: &str,
        binding: &str,
    ) -> Result<(), ConfigurationError> {
        let mut receipts = self.steam_receipts()?;
        if let Some(entries) = receipts.get_mut(account) {
            entries.remove(binding);
            if entries.is_empty() {
                receipts.remove(account);
            }
        }
        self.value["saveborne_steam_receipts"] =
            serde_json::to_value(receipts).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn set_game_sessions(
        &mut self,
        records: &crate::GameSessions,
    ) -> Result<(), ConfigurationError> {
        records
            .validate()
            .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        self.value["saveborne_game_sessions"] =
            serde_json::to_value(records).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn set_sync_baselines(
        &mut self,
        state: &crate::SyncBaselines,
    ) -> Result<(), ConfigurationError> {
        self.value["saveborne_sync"] =
            serde_json::to_value(state).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub fn pairing_identity(
        &self,
        device: String,
    ) -> Result<crate::PairingIdentity, ConfigurationError> {
        crate::PairingIdentity::new(
            device,
            self.value["server"]["port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or(ConfigurationError::InvalidConfiguration)?,
            self.value["server"]["token"]
                .as_str()
                .ok_or(ConfigurationError::InvalidConfiguration)?
                .into(),
        )
        .map_err(|_| ConfigurationError::InvalidConfiguration)
    }

    pub fn accept_paired_peer(&mut self, peer: &crate::PairedPeer) {
        self.value["peer"]["device"] = json!(peer.device);
        self.value["peer"]["host"] = json!(peer.host);
        self.value["peer"]["port"] = json!(peer.port);
        self.value["peer"]["token"] = json!(peer.token.as_str());
    }

    pub fn paired_peer(&self) -> Result<crate::PairedPeer, ConfigurationError> {
        let host = self.value["peer"]["host"]
            .as_str()
            .filter(|h| crate::pairing::valid_host(h))
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        let identity = crate::PairingIdentity::new(
            self.value["peer"]["device"].as_str().unwrap_or("").into(),
            self.value["peer"]["port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .ok_or(ConfigurationError::InvalidConfiguration)?,
            self.value["peer"]["token"]
                .as_str()
                .ok_or(ConfigurationError::InvalidConfiguration)?
                .into(),
        )
        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(crate::PairedPeer::from_identity(host.into(), identity))
    }

    pub(crate) fn peer_overview(&self) -> crate::profile_peer::PeerOverview {
        crate::profile_peer::PeerOverview {
            host: self.value["peer"]["host"].as_str().unwrap_or("").into(),
            port: self.value["peer"]["port"]
                .as_u64()
                .and_then(|v| u16::try_from(v).ok())
                .unwrap_or(0),
            device: self.value["peer"]["device"].as_str().unwrap_or("").into(),
            paired: self.paired_peer().is_ok(),
        }
    }

    pub(crate) fn peer_timeout(&self) -> Result<std::time::Duration, ConfigurationError> {
        let seconds = self.value["peer"]["timeout"]
            .as_f64()
            .filter(|value| value.is_finite() && *value > 0.0 && *value <= 60.0)
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        std::time::Duration::try_from_secs_f64(seconds)
            .map_err(|_| ConfigurationError::InvalidConfiguration)
    }

    /// Only read the selected V5 file. Never rewrite, normalize or generate a
    /// token/recovery key in the legacy installation.
    pub fn import_v5(path: &Path) -> Result<Self, ConfigurationError> {
        let mut bytes = Zeroizing::new(Vec::new());
        open_source(path)
            .map_err(|_| ConfigurationError::Io)?
            .take(LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ConfigurationError::Io)?;
        Self::from_v5_bytes(&bytes)
    }

    /// Recovery reads only this credential; unrelated legacy settings are never
    /// imported, normalized, validated as Windows paths or persisted.
    pub(crate) fn recovery_key_from_settings(path:&Path)->Result<Zeroizing<Vec<u8>>,ConfigurationError> {
        let mut bytes=Zeroizing::new(Vec::new());
        open_source(path).map_err(|_|ConfigurationError::Io)?.take(LIMIT+1).read_to_end(&mut bytes).map_err(|_|ConfigurationError::Io)?;
        if bytes.len() as u64>LIMIT{return Err(ConfigurationError::InvalidConfiguration);}
        let raw=bytes.strip_prefix(&[0xef,0xbb,0xbf]).unwrap_or(&bytes);
        let value=strict_json::parse(raw).map_err(|_|ConfigurationError::InvalidConfiguration)?;
        let text=value.get("cloud").and_then(|v|v.get("recovery_key")).and_then(Value::as_str).filter(|s|s.len()<=512).ok_or(ConfigurationError::InvalidKey)?;
        let key=Zeroizing::new(text.as_bytes().to_vec());
        crate::normalize_key(&key).map_err(|_|ConfigurationError::InvalidKey)?;
        Ok(key)
    }

    fn from_v5_bytes(bytes: &[u8]) -> Result<Self, ConfigurationError> {
        if bytes.len() as u64 > LIMIT {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        let mut value =
            strict_json::parse(bytes).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let map = value
            .as_object_mut()
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        let old_version = match map.get("config_version") {
            None => 3,
            Some(value) => value
                .as_u64()
                .ok_or(ConfigurationError::UnsupportedVersion)?,
        };
        if !(1..=4).contains(&old_version) {
            return Err(ConfigurationError::UnsupportedVersion);
        }
        // Match V5's section/default merging while preserving all unknown keys.
        // Leave absent secrets absent: pairing/key creation belongs to enrollment.
        let defaults = json!({
            "server":{"port":40000,"autostart":false,"daemon_preferred":true},
            "peer":{"host":"","port":40000,"timeout":12},
            "cemu":{"mlc_path":"","show_system_titles":false},
            "ui":{"auto_refresh_peer":true,"confirm_force_sync":true},
            "updates":{"source":"github","manifest_url":"","github_repo":"999marvin/Steam-Deck-Save-Manager","channel":"stable","check_on_launch":true},
            "steamgriddb":{},
            "cloud":{"provider":"google-drive","remote":"marvin-google-drive","folder":"Marvin Save Sync"},
            "enabled_targets":{},"path_overrides":{},"custom_targets":[]
        });
        for (section, default) in defaults.as_object().unwrap() {
            match map.get_mut(section) {
                None => {
                    map.insert(section.clone(), default.clone());
                }
                Some(current) if default.is_object() => {
                    let current = current
                        .as_object_mut()
                        .ok_or(ConfigurationError::InvalidConfiguration)?;
                    for (field, value) in default.as_object().unwrap() {
                        current.entry(field).or_insert_with(|| value.clone());
                    }
                }
                Some(current) if current.is_array() && default.is_array() => {}
                _ => return Err(ConfigurationError::InvalidConfiguration),
            }
        }
        if old_version < 4 {
            map.get_mut("updates").unwrap()["check_on_launch"] = json!(true);
        }
        map.insert("config_version".into(), json!(4));
        for section in ["enabled_targets", "path_overrides"] {
            for value in map[section].as_object().unwrap().values() {
                if !(section == "enabled_targets" && value.is_boolean()
                    || section == "path_overrides" && value.is_string())
                {
                    return Err(ConfigurationError::InvalidConfiguration);
                }
            }
        }
        // Keep extension-owned target fields and legacy identity verbatim.
        for target in map
            .get_mut("custom_targets")
            .unwrap()
            .as_array_mut()
            .unwrap()
        {
            if let Some(target) = target.as_object_mut() {
                target.entry("kind").or_insert(json!("DIR"));
            }
            if !target.is_object()
                || target["id"].as_str().is_none_or(str::is_empty)
                || !matches!(target["kind"].as_str(), Some("FILE" | "DIR"))
                || target["path"].as_str().is_none_or(str::is_empty)
            {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
        Ok(Self { value })
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), ConfigurationError> {
        if id.is_empty() || id.len() > 1024 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        self.value["enabled_targets"][id] = json!(enabled);
        Ok(())
    }

    pub fn set_path_override(
        &mut self,
        id: &str,
        path: Option<&Path>,
    ) -> Result<(), ConfigurationError> {
        if id.is_empty() || id.len() > 1024 {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        if let Some(path) = path {
            checked_local_path(path).map_err(|_| ConfigurationError::UnsafePath)?;
            self.value["path_overrides"][id] =
                json!(path.to_str().ok_or(ConfigurationError::UnsafePath)?);
        } else {
            self.value["path_overrides"]
                .as_object_mut()
                .unwrap()
                .remove(id);
        }
        Ok(())
    }

    pub fn enabled(&self, id: &str) -> Option<bool> {
        self.value["enabled_targets"][id].as_bool()
    }
    // Stored enabled/custom/opt-in policy for immutable publication. This does
    // not authorize capture or require old snapshots to contain live source paths.
    pub(crate) fn target_publication_enabled(&self, id: &str) -> bool {
        if self.target_hidden(id){return false;}
        if self.enabled(id) == Some(false) {
            return false;
        }
        let explicit = self.enabled(id) == Some(true);
        if matches!(id.split(':').next(), Some("xemu" | "xenia" | "quiver")) {
            return explicit;
        }
        self.value["custom_targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"].as_str() == Some(id))
            .is_none_or(|row| explicit || row["enabled"].as_bool().unwrap_or(true))
    }
    pub fn path_override(&self, id: &str) -> Option<&str> {
        self.value["path_overrides"][id].as_str()
    }
    #[cfg(feature = "experimental-restore")]
    pub(crate) fn interrupted_restores(&self) -> Result<Vec<Value>, ConfigurationError> {
        let mut rows = Vec::new();
        for (id, job) in self.recovery_jobs()? {
            if !matches!(job["status"].as_str(), Some("prepared" | "needs_recovery")) {continue;}
            if id.len()!=32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            let mut names = Vec::new();
            for source in job["sources"].as_array().into_iter().flatten() {
                let name = source["id"].as_str().and_then(|target| self.target_display_name(target))
                    .or_else(|| source["name"].as_str()).unwrap_or_default();
                let name: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
                if !name.trim().is_empty() && !names.contains(&name) {names.push(name);}
                if names.len()==3 {break;}
            }
            let count=job["mappings"].as_array().map_or(0,Vec::len);
            rows.push(json!({"job":id,"names":names,"count":count}));
        }
        Ok(rows)
    }

    pub(crate) fn recovery_jobs(&self) -> Result<BTreeMap<String, Value>, ConfigurationError> {
        match self.value.get("saveborne_recovery_jobs") {
            None => Ok(BTreeMap::new()),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|_| ConfigurationError::InvalidConfiguration),
        }
    }
    #[cfg(feature = "experimental-restore")]
    pub(crate) fn save_recovery_job(
        &mut self,
        id: &str,
        job: &Value,
    ) -> Result<(), ConfigurationError> {
        let mut jobs = self.recovery_jobs()?;
        const LIMIT: usize = 64;
        if jobs.len() >= LIMIT && !jobs.contains_key(id) {
            if jobs.len() != LIMIT || job["status"] != "prepared" {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            // Only rotate finished bookkeeping. Originals, journals and older
            // encrypted profile generations are independent of this index.
            let retired = jobs.iter()
                .filter(|(_, row)| matches!(row["status"].as_str(), Some("completed" | "rolled_back")))
                .min_by_key(|(_, row)| row["finished_order"].as_u64().unwrap_or(0))
                .map(|(key, _)| key.clone())
                .ok_or(ConfigurationError::InvalidConfiguration)?;
            jobs.remove(&retired);
        }
        let mut row = job.clone();
        if matches!(row["status"].as_str(), Some("completed" | "rolled_back")) {
            let last = jobs.values().filter_map(|j| j["finished_order"].as_u64()).max().unwrap_or(0);
            row["finished_order"] = json!(last.saturating_add(1));
        }
        jobs.insert(id.into(), row);
        self.value["saveborne_recovery_jobs"] =
            serde_json::to_value(jobs).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        Ok(())
    }
    pub(crate) fn cloud_recovery_location(&self) -> Value {
        json!({"remote":self.value["cloud"]["remote"].as_str().filter(|s|!s.is_empty()).unwrap_or("marvin-google-drive"),"folder":self.value["cloud"]["folder"].as_str().filter(|s|!s.is_empty() && *s!="Saveborne").unwrap_or("Marvin Save Sync")})
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigurationRevision {
    pub sequence: u64,
    pub id: String,
    pub sha256: String,
}

#[derive(Serialize, Deserialize)]
struct Record {
    schema: u32,
    revision: ConfigurationRevision,
    encrypted_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct Document {
    format: String,
    sequence: u64,
    parent: Option<ConfigurationRevision>,
    legacy: Value,
}

pub struct ConfigurationStore {
    directory: PathBuf,
    wait_for_profile: bool,
}

/// Domain-separated profile encryption. The host supplies a protected profile
/// key; this API never reads, generates or rotates the backup recovery key.
fn profile_key(key: &[u8]) -> Result<Zeroizing<Vec<u8>>, ConfigurationError> {
    let master = crate::normalize_key(key).map_err(|_| ConfigurationError::InvalidKey)?;
    let mut derived = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<Sha256>::new(None, master.as_ref())
        .expand(b"saveborne-private-configuration-v1", derived.as_mut())
        .map_err(|_| ConfigurationError::InvalidKey)?;
    let mut hex = Zeroizing::new(Vec::with_capacity(64));
    for byte in derived.iter() {
        hex.push(b"0123456789abcdef"[(byte >> 4) as usize]);
        hex.push(b"0123456789abcdef"[(byte & 15) as usize]);
    }
    Ok(hex)
}

impl ConfigurationStore {
    /// Read-only open: verification must not create a missing profile store.
    pub fn open_existing(parent: &Path) -> Result<Self, ConfigurationError> {
        checked_local_path(parent).map_err(|_| ConfigurationError::UnsafePath)?;
        let directory = parent.join("saveborne-config-v1");
        if !checked_metadata(&directory)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_some_and(|m| m.is_dir())
        {
            return Err(ConfigurationError::InvalidStore);
        }
        Ok(Self { directory, wait_for_profile: false })
    }

    pub fn open(parent: &Path) -> Result<Self, ConfigurationError> {
        checked_local_path(parent).map_err(|_| ConfigurationError::UnsafePath)?;
        if !fs::metadata(parent).is_ok_and(|m| m.is_dir()) {
            return Err(ConfigurationError::UnsafePath);
        }
        let directory = parent.join("saveborne-config-v1");
        match checked_metadata(&directory).map_err(|_| ConfigurationError::UnsafePath)? {
            None => private_directory(&directory, false).map_err(|_| ConfigurationError::Io)?,
            Some(m) if m.is_dir() => {}
            _ => return Err(ConfigurationError::UnsafePath),
        }
        Ok(Self { directory, wait_for_profile: false })
    }

    // Background Drive work can overlap short dashboard reads and commits.
    // Wait only before acquiring the profile file, never replay a cloud call.
    pub(crate) fn open_for_sync(parent: &Path) -> Result<Self, ConfigurationError> {
        let mut store = Self::open_existing(parent)?;
        store.wait_for_profile = true;
        Ok(store)
    }

    fn lock(&self) -> Result<File, ConfigurationError> {
        self.lock_with_mode(true)
    }
    fn read_lock(&self)->Result<File,ConfigurationError>{self.lock_with_mode(false)}
    fn lock_with_mode(&self,exclusive:bool)->Result<File,ConfigurationError>{
        let path = self.directory.join("profile.lock");
        checked_local_path(&path).map_err(|_| ConfigurationError::UnsafePath)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(3).custom_flags(0x00200000);
        }
        let file = options.open(path).map_err(|_| ConfigurationError::Io)?;
        if crate::discovery_fs::is_redirect(&file.metadata().map_err(|_| ConfigurationError::Io)?) {
            return Err(ConfigurationError::UnsafePath);
        }
        let mut delays = [5, 10, 20, 40, 80, 100].into_iter();
        loop {
            let result = if exclusive { file.try_lock() } else { file.try_lock_shared() };
            match result {
                Ok(()) => return Ok(file),
                Err(std::fs::TryLockError::WouldBlock) if self.wait_for_profile => {
                    let delay = delays.next().ok_or(ConfigurationError::Busy)?;
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                }
                Err(std::fs::TryLockError::WouldBlock) => return Err(ConfigurationError::Busy),
                Err(std::fs::TryLockError::Error(_)) => return Err(ConfigurationError::Io),
            }
        }
    }

    fn head(&self) -> Result<Option<Record>, ConfigurationError> {
        let scan = record_scan::RecordScan::new(&self.directory);
        let mut head: Option<Record> = None;
        let mut sequences = std::collections::HashSet::new();
        for (index, entry) in fs::read_dir(&self.directory)
            .map_err(|_| ConfigurationError::Io)?
            .enumerate()
        {
            if index > 10_000 {
                return Err(ConfigurationError::InvalidStore);
            }
            let entry = entry.map_err(|_| ConfigurationError::Io)?;
            if entry.file_name() == "profile.lock" {
                continue;
            }
            let directory = entry.path();
            let Some(file) = scan.open_record(&directory, &entry)? else {
                continue; // An interrupted uncommitted generation is never the head.
            };
            let mut bytes = Vec::new();
            file.take(4097)
                .read_to_end(&mut bytes)
                .map_err(|_| ConfigurationError::InvalidStore)?;
            if bytes.len() > 4096 {
                return Err(ConfigurationError::InvalidStore);
            }
            let record: Record =
                serde_json::from_slice(&bytes).map_err(|_| ConfigurationError::InvalidStore)?;
            let r = &record.revision;
            if record.schema != 1
                || r.sequence == 0
                || r.id.len() != 49
                || !r.id.is_ascii()
                || !r.id[..16].bytes().all(|b| b.is_ascii_hexdigit())
                || r.id.as_bytes()[16] != b'-'
                || !r.id[17..].bytes().all(|b| b.is_ascii_hexdigit())
                || r.id[..16] != format!("{:016x}", r.sequence)
                || directory.file_name().and_then(|v| v.to_str()) != Some(r.id.as_str())
                || crate::parse_checksum(r.sha256.as_bytes()).is_err()
                || record.encrypted_bytes > LIMIT + 4096
                || !sequences.insert(r.sequence)
            {
                return Err(ConfigurationError::InvalidStore);
            }
            if head
                .as_ref()
                .is_none_or(|h| h.revision.sequence < r.sequence)
            {
                head = Some(record);
            }
        }
        Ok(head)
    }

    fn read_record(
        &self,
        record: &Record,
        key: &[u8],
    ) -> Result<SaveborneConfiguration, ConfigurationError> {
        let directory = self.directory.join(&record.revision.id);
        let encrypted = directory.join("config.enc");
        let checksum = directory.join("config.enc.sha256");
        checked_local_path(&encrypted).map_err(|_| ConfigurationError::UnsafePath)?;
        checked_local_path(&checksum).map_err(|_| ConfigurationError::UnsafePath)?;
        if fs::metadata(&encrypted)
            .map_err(|_| ConfigurationError::InvalidStore)?
            .len()
            != record.encrypted_bytes
            || crate::read_checksum(&checksum).map_err(|_| ConfigurationError::InvalidStore)?
                != crate::parse_checksum(record.revision.sha256.as_bytes())
                    .map_err(|_| ConfigurationError::InvalidStore)?
        {
            return Err(ConfigurationError::InvalidStore);
        }
        let bytes = crate::preview::read_authenticated_document(&encrypted, &checksum, key, LIMIT)
            .map_err(|_| ConfigurationError::Authentication)?;
        let document: Document =
            serde_json::from_slice(&bytes).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        if document.format != "saveborne-config-v1" || document.sequence != record.revision.sequence
        {
            return Err(ConfigurationError::InvalidStore);
        }
        let legacy = Zeroizing::new(
            serde_json::to_vec(&document.legacy)
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
        );
        SaveborneConfiguration::from_v5_bytes(&legacy)
    }

    pub fn load(
        &self,
        host_profile_key: &[u8],
    ) -> Result<Option<(SaveborneConfiguration, ConfigurationRevision)>, ConfigurationError> {
        let key = profile_key(host_profile_key)?;
        // Committed generations are immutable. Select one under the lock,
        // then authenticate/decrypt it without holding writers off the profile.
        let head={let _lock=self.read_lock()?;self.head()?};
        head
            .map(|record| {
                self.read_record(&record, &key)
                    .map(|config| (config, record.revision))
            })
            .transpose()
    }
    /// Bounded authenticated diagnostic history. Numeric display-status tuples
    /// only; never exports commands, target paths, credentials or save contents.
    pub(crate) fn retained_launch_status(&self,host_profile_key:&[u8])->Result<Vec<(u64,u32,u32)>,ConfigurationError>{
        let key=profile_key(host_profile_key)?;
        // Diagnostic read only. Generations are immutable; do not hold the
        // shared profile lock while decrypting retained generations.
        let mut paths=Vec::new();
        for entry in fs::read_dir(&self.directory).map_err(|_|ConfigurationError::Io)?{
            let entry=entry.map_err(|_|ConfigurationError::Io)?;
            if entry.file_name()=="profile.lock"{continue}
            if paths.len()>=10_000{return Err(ConfigurationError::InvalidStore)}
            let path=entry.path();checked_local_path(&path).map_err(|_|ConfigurationError::UnsafePath)?;paths.push(path);
        }
        paths.sort();paths.reverse();let mut result=std::collections::BTreeSet::new();
        for directory in paths.into_iter().take(32){
            let path=directory.join("record.json");if checked_metadata(&path).map_err(|_|ConfigurationError::UnsafePath)?.is_none(){continue}
            let mut bytes=Vec::new();open_source(&path).map_err(|_|ConfigurationError::UnsafePath)?.take(4097).read_to_end(&mut bytes).map_err(|_|ConfigurationError::Io)?;
            if bytes.len()>4096{return Err(ConfigurationError::InvalidStore)}
            let record:Record=serde_json::from_slice(&bytes).map_err(|_|ConfigurationError::InvalidStore)?;
            if directory.file_name().and_then(|v|v.to_str())!=Some(record.revision.id.as_str()){return Err(ConfigurationError::InvalidStore)}
            let config=self.read_record(&record,&key)?;
            for row in crate::launch_settings::status_rows(&config)?.into_values(){result.insert((row.sequence,row.stage,row.code));}
        }
        Ok(result.into_iter().rev().collect())
    }
    /// Known owner-authenticated historical keys only; never generates or
    /// replaces a key. Callers must not log or serialize the returned values.
    #[cfg(feature="experimental-restore")]
    pub(crate) fn retained_backup_keys(&self,host_profile_key:&[u8])->Result<Vec<Zeroizing<Vec<u8>>>,ConfigurationError> {
        let key=profile_key(host_profile_key)?;let _lock=self.lock()?;self.head()?;
        let mut paths=fs::read_dir(&self.directory).map_err(|_|ConfigurationError::Io)?.filter_map(|entry|entry.ok()).map(|e|e.path()).filter(|p|p.is_dir()).collect::<Vec<_>>();
        if paths.len()>1000 {return Err(ConfigurationError::InvalidStore);}paths.sort();paths.reverse();
        let mut keys:Vec<Zeroizing<Vec<u8>>>=Vec::new();
        for directory in paths {
            let record=directory.join("record.json");if !record.is_file(){continue;}
            let mut bytes=Vec::new();open_source(&record).map_err(|_|ConfigurationError::UnsafePath)?.take(4097).read_to_end(&mut bytes).map_err(|_|ConfigurationError::Io)?;
            if bytes.len()>4096 {return Err(ConfigurationError::InvalidStore);}let record:Record=serde_json::from_slice(&bytes).map_err(|_|ConfigurationError::InvalidStore)?;
            let Ok(config)=self.read_record(&record,&key) else {continue;};let Ok(candidate)=config.backup_key() else {continue;};
            if !keys.iter().any(|old|crate::normalize_key(old).ok()==crate::normalize_key(&candidate).ok()) {keys.push(candidate);}
            if keys.len()>=64 {break;}
        }
        Ok(keys)
    }

    fn committed_revision(&self,key:&[u8],expected:&ConfigurationRevision)->Result<SaveborneConfiguration,ConfigurationError>{
        if expected.sequence==0 || expected.id.len()!=49 || !expected.id.is_ascii()
            || expected.id[..16]!=format!("{:016x}",expected.sequence) || expected.id.as_bytes()[16]!=b'-'
            || !expected.id[17..].bytes().all(|c|c.is_ascii_hexdigit()) || crate::parse_checksum(expected.sha256.as_bytes()).is_err(){return Err(ConfigurationError::InvalidStore);}
        let path=self.directory.join(&expected.id).join("record.json");checked_local_path(&path).map_err(|_|ConfigurationError::UnsafePath)?;
        let mut bytes=Vec::new();open_source(&path).map_err(|_|ConfigurationError::InvalidStore)?.take(4097).read_to_end(&mut bytes).map_err(|_|ConfigurationError::InvalidStore)?;
        if bytes.len()>4096{return Err(ConfigurationError::InvalidStore);}
        let record:Record=serde_json::from_slice(&bytes).map_err(|_|ConfigurationError::InvalidStore)?;
        if record.schema!=1 || record.revision!=*expected || record.encrypted_bytes>LIMIT+4096{return Err(ConfigurationError::InvalidStore);}
        self.read_record(&record,key)
    }
    /// Cloud/save work may coexist with names, images/crops and the SteamGridDB
    /// API-key leaf and notification preference. Every other field, including
    /// vault/account keys, routes, history, bindings and source
    /// policy, must still equal the authenticated starting generation.
    pub(crate) fn operation_revision_matches(&self,host_key:&[u8],expected:&ConfigurationRevision)->Result<bool,ConfigurationError>{
        let key=profile_key(host_key)?;let _lock=self.read_lock()?;
        let head=self.head()?.ok_or(ConfigurationError::InvalidStore)?;
        if head.revision==*expected{return Ok(true);}
        let baseline=self.committed_revision(&key,expected)?;
        Ok(self.read_record(&head,&key)?.same_operation_state(&baseline))
    }
    /// Opt-in operation commit. Ordinary save() keeps strict CAS semantics.
    /// Merge only authenticated, otherwise unchanged presentation generations;
    /// update the caller too so a later stage cannot restore stale preferences.
    pub(crate) fn save_operation(&self,config:&mut SaveborneConfiguration,host_key:&[u8],expected:Option<&ConfigurationRevision>)->Result<ConfigurationRevision,ConfigurationError>{
        match self.save(config,host_key,expected){Err(ConfigurationError::Changed)=>{},other=>return other}
        let expected=expected.ok_or(ConfigurationError::Changed)?;let key=profile_key(host_key)?;
        let baseline=self.committed_revision(&key,expected)?;
        for _ in 0..4{
            let(current,revision)=self.load(host_key)?.ok_or(ConfigurationError::InvalidStore)?;
            if !current.same_operation_state(&baseline){return Err(ConfigurationError::Changed);}
            let merged=config.with_current_presentation(&baseline,&current)?;
            match self.save(&merged,host_key,Some(&revision)){
                Ok(revision)=>{*config=merged;return Ok(revision);}
                Err(ConfigurationError::Changed)=>continue,
                Err(error)=>return Err(error),
            }
        }
        Err(ConfigurationError::Changed)
    }
    /// Optimistic revision check plus an OS-released lock prevents lost edits.
    /// An existing profile must authenticate with the supplied key before writes.
    pub fn save(
        &self,
        config: &SaveborneConfiguration,
        host_profile_key: &[u8],
        expected: Option<&ConfigurationRevision>,
    ) -> Result<ConfigurationRevision, ConfigurationError> {
        let key = profile_key(host_profile_key)?;
        let _lock = self.lock()?;
        let head = self.head()?;
        if head.as_ref().map(|h| &h.revision) != expected {
            return Err(ConfigurationError::Changed);
        }
        if let Some(head) = &head {
            self.read_record(head, &key)?;
        }
        let sequence = head
            .as_ref()
            .map_or(Some(1), |h| h.revision.sequence.checked_add(1))
            .ok_or(ConfigurationError::InvalidStore)?;
        let bytes = Zeroizing::new(
            serde_json::to_vec(&Document {
                format: "saveborne-config-v1".into(),
                sequence,
                parent: head.map(|h| h.revision),
                legacy: config.value.clone(),
            })
            .map_err(|_| ConfigurationError::InvalidConfiguration)?,
        );
        if bytes.len() as u64 > LIMIT {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        let mut nonce = [0; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| ConfigurationError::Io)?;
        let id = format!(
            "{sequence:016x}-{}",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let directory = self.directory.join(&id);
        private_directory(&directory, false).map_err(|_| ConfigurationError::Io)?;
        let encrypted = directory.join("config.enc");
        let mut output = create_file(&encrypted).map_err(|_| ConfigurationError::Io)?;
        let digest = crate::snapshot_crypto::encrypt_package(
            bytes.as_slice(),
            bytes.len() as u64,
            &mut output,
            &key,
            &AtomicBool::new(false),
        )
        .map_err(|_| ConfigurationError::Io)?;
        output.sync_all().map_err(|_| ConfigurationError::Io)?;
        let encrypted_bytes = output.metadata().map_err(|_| ConfigurationError::Io)?.len();
        drop(output);
        let sha256 = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let checksum = directory.join("config.enc.sha256");
        write_new(&checksum, sha256.as_bytes())?;
        let record = Record {
            schema: 1,
            revision: ConfigurationRevision {
                sequence,
                id,
                sha256,
            },
            encrypted_bytes,
        };
        self.read_record(&record, &key)?; // Verify before committing visibility.
        write_new(
            &directory.join("record.json"),
            &serde_json::to_vec(&record).map_err(|_| ConfigurationError::Io)?,
        )?;
        #[cfg(unix)]
        {
            File::open(&directory)
                .and_then(|f| f.sync_all())
                .map_err(|_| ConfigurationError::Io)?;
            File::open(&self.directory)
                .and_then(|f| f.sync_all())
                .map_err(|_| ConfigurationError::Io)?;
        }
        Ok(record.revision)
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), ConfigurationError> {
    let mut file = create_file(path).map_err(|_| ConfigurationError::Io)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| ConfigurationError::Io)
}

pub(crate) mod strict_json;
#[cfg(test)]
mod tests;
