//! Explicit profile metadata edits. No save/backup/key writes or filesystem scans.
use super::*;
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use unicode_casefold::UnicodeCaseFold;
use std::collections::BTreeSet;

pub(super) fn cemu_canonical_id(id:&str)->Option<String>{let title=id.strip_prefix("cemu:")?;if title.len()!=16 || !title.bytes().all(|c|c.is_ascii_hexdigit()){return None;}Some(format!("cemu:{}",title.to_ascii_uppercase()))}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TargetKind {
    File,
    Dir,
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum TargetEdit {
    Hide {id:String,name:String},
    RestoreHidden {id:String},
    Rename {
        id: String,
        name: Option<String>,
    },
    Artwork {
        id: String,
        path: Option<PathBuf>,
    },
    Batch {
        changes: Vec<TargetEdit>,
    },
    Enabled {
        id: String,
        enabled: bool,
    },
    PathOverride {
        id: String,
        kind: TargetKind,
        path: Option<PathBuf>,
    },
    CemuSystemTitles {
        visible: bool,
    },
    SaveCustom {
        id: Option<String>,
        name: String,
        emulator: String,
        kind: TargetKind,
        path: PathBuf,
        title_id: String,
    },
    RemoveCustom {
        id: String,
    },
}
#[derive(Serialize)]
pub struct CustomTargetSettings {
    pub id: String,
    pub name: String,
    pub emulator: String,
    pub kind: TargetKind,
    pub path: String,
    pub title_id: String,
    pub enabled: bool,
}
/// Allowlisted user-facing metadata only, never raw extension fields/credentials.
#[derive(Serialize)]
pub struct TargetSettingsView {
    pub hidden_targets:BTreeMap<String,String>,
    pub revision: ConfigurationRevision,
    pub show_cemu_system_titles: bool,
    pub enabled_targets: BTreeMap<String, bool>,
    pub path_overrides: BTreeMap<String, String>,
    pub custom_targets: Vec<CustomTargetSettings>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum TargetSettingsError {
    Configuration(ConfigurationError),
    InvalidEdit,
    UnsafePath,
    Duplicate,
    MissingTarget,
}
impl From<ConfigurationError> for TargetSettingsError {
    fn from(value: ConfigurationError) -> Self {
        Self::Configuration(value)
    }
}
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 1024 && !id.chars().any(char::is_control)
}
// V5's casefold + ASCII slug convention, including expansions such as ß -> ss.
fn slug(text: &str) -> String {
    let mut result = String::new();
    for c in text.case_fold() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            result.push(c);
        } else if !result.is_empty() && !result.ends_with('-') {
            result.push('-');
        }
    }
    let trimmed = result.trim_end_matches('-');
    if trimmed.is_empty() {
        "target".into()
    } else {
        trimmed.into()
    }
}
// Canonicalize the existing prefix, retaining missing future-save components.
// This also catches Windows short-name/case aliases of a protected directory.
pub(super) fn comparison_path(path: &Path) -> Result<PathBuf, TargetSettingsError> {
    let mut ancestor = path;
    let mut missing = Vec::new();
    loop {
        match fs::canonicalize(ancestor) {
            Ok(mut full) => {
                for part in missing.iter().rev() {
                    full.push(part);
                }
                return Ok(full);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                missing.push(
                    ancestor
                        .file_name()
                        .ok_or(TargetSettingsError::UnsafePath)?
                        .to_os_string(),
                );
                ancestor = ancestor.parent().ok_or(TargetSettingsError::UnsafePath)?;
            }
            Err(_) => return Err(TargetSettingsError::UnsafePath),
        }
    }
}
pub(super) fn validate_source(
    path: &Path,
    kind: TargetKind,
    profile: &Path,
    home: &Path,
) -> Result<(), TargetSettingsError> {
    checked_local_path(path).map_err(|_| TargetSettingsError::UnsafePath)?;
    checked_local_path(home).map_err(|_| TargetSettingsError::UnsafePath)?;
    checked_local_path(profile).map_err(|_| TargetSettingsError::UnsafePath)?;
    if !path
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(_)))
    {
        return Err(TargetSettingsError::UnsafePath);
    }
    if let Some(metadata) = checked_metadata(path).map_err(|_| TargetSettingsError::UnsafePath)? {
        if !(kind == TargetKind::File && metadata.is_file()
            || kind == TargetKind::Dir && metadata.is_dir())
        {
            return Err(TargetSettingsError::UnsafePath);
        }
    }
    let candidate = path_key(&comparison_path(path)?);
    let protected = path_key(&comparison_path(profile)?);
    let home = path_key(&comparison_path(home)?);
    if candidate == home || candidate.starts_with(&protected) || protected.starts_with(&candidate) {
        return Err(TargetSettingsError::UnsafePath);
    }
    Ok(())
}
impl SaveborneConfiguration {
    // Recovery pins a path even for a newly provisioned save. Only reuse that
    // exact folder after rechecking the installed title against the full disc ID.
    pub(crate) fn reviewed_wii_channel_matches(&self, target: &str, disc: &str) -> bool {
        let Some(path) = self.path_override(target).map(Path::new) else { return false; };
        target.starts_with("dolphin-wii:00010004") && self.target_publication_enabled(target)
            && self.value["custom_targets"].as_array().is_some_and(|rows| rows.iter().any(|row|
                row["id"] == target && row["source"] == "Reviewed cloud backup location"
                && row["kind"] == "DIR" && row["emulator"] == "Dolphin Wii"
                && row["path"].as_str().is_some_and(|p| path_key(Path::new(p)) == path_key(path))))
            && checked_local_path(path).is_ok()
            && checked_metadata(path).ok().flatten().is_some_and(|m| m.is_dir())
            && crate::wii_metadata::installed_disc(path, target).as_deref() == Some(disc)
    }

    /// Convert one proven, still-pending Wii ROM registration. Preserve its
    /// opaque ID/command and all historical records; never re-key a capture.
    pub(crate) fn promote_pending_rom_binding(&mut self, id: &str) -> Result<bool, ConfigurationError> {
        let Some(rom) = crate::rom_library::pending(self, id)? else { return Ok(false); };
        let binding = self.launch_binding(id)?.ok_or(ConfigurationError::Changed)?;
        let Some(game) = rom.promoted_game(&binding)? else { return Ok(false); };
        if crate::rom_library::legacy_wii_binding(self, &game.id)?.as_ref().map(|b| b.id()) != Some(id) {
            return Err(ConfigurationError::Changed);
        }
        self.retarget_pending_rom(id,rom,binding,game,None)
    }
    pub(crate) fn promote_first_save_binding(&mut self,id:&str,target:&str,record:Option<&crate::GameSessionRecord>)->Result<bool,ConfigurationError>{
        let rom=crate::rom_library::pending(self,id)?.ok_or(ConfigurationError::Changed)?;
        if rom.game().id==target{return Ok(false);}
        let binding=self.launch_binding(id)?.ok_or(ConfigurationError::Changed)?;
        let game=rom.first_channel_game(&binding,target)?;
        if self.path_override(&rom.game().id).is_some() ||
            (self.path_override(target).is_some() && !self.reviewed_wii_channel_matches(target, &game.title_id)) ||
            self.enabled(&rom.game().id)==Some(false) || self.enabled(target)==Some(false) {
            return Err(ConfigurationError::Changed);
        }
        self.retarget_pending_rom(id,rom,binding,game,record)
    }
    fn retarget_pending_rom(&mut self,id:&str,rom:crate::rom_library::PendingRom,binding:crate::LaunchBinding,
        game:crate::rom_library::RomGame,record:Option<&crate::GameSessionRecord>)->Result<bool,ConfigurationError>{
        use crate::GamePhase;
        if let Some(record)=record{
            if self.game_sessions_live()?.get(record.id())!=Some(record) ||
                record.binding_id()!=id || record.phase()!=GamePhase::WaitingForStableSaves ||
                record.runtime_source_fingerprint().is_some() || record.revision().is_some() ||
                record.source_policy_fingerprint()!=Some(self.source_policy_fingerprint()?.as_str()) ||
                self.frozen_session_sources(record.id())?.is_some() {
                return Err(ConfigurationError::Changed);
            }
            binding.verify_session_identity(record).map_err(|_|ConfigurationError::Changed)?;
        }
        if self.game_sessions_live()?.iter().any(|r|Some(r.id())!=record.map(|r|r.id()) &&
            matches!(r.phase(),GamePhase::BeforePlay|GamePhase::LaunchReady|GamePhase::Launching|GamePhase::Playing|GamePhase::WaitingForStableSaves|GamePhase::PendingSync|GamePhase::Syncing)){
            return Err(ConfigurationError::Busy);
        }
        let old = &rom.game().id;
        if self.game_sessions_live()?.iter().any(|r| r.target_ids().contains(old) && r.runtime_source_fingerprint().is_some()) {
            return Err(ConfigurationError::Changed);
        }
        if self.launch_bindings()?.into_values().map(crate::LaunchBinding).any(|b|
            b.id() != id && b.target_ids().iter().any(|target| target == old || target == &game.id)) {
            return Err(ConfigurationError::Changed);
        }
        let mut next = Self { value: self.value.clone() };
        let has_current_art = next.value.get("saveborne_target_artwork")
            .and_then(|rows| rows.get(&game.id)).is_some();
        for section in ["enabled_targets", "path_overrides", "saveborne_target_names", "saveborne_target_artwork", "saveborne_artwork_crop", "saveborne_hidden_targets", "saveborne_process_bindings"] {
            if section == "saveborne_artwork_crop" && has_current_art { continue; }
            let Some(rows) = next.value.get_mut(section) else { continue; };
            let rows = rows.as_object_mut().ok_or(ConfigurationError::InvalidConfiguration)?;
            if let Some(value) = rows.get(old).cloned() {
                if let Some(saved) = rows.get(&game.id) {
                    // A newer customization of the current entry remains its
                    // visible choice. Keep the historical value under old ID.
                    let presentation = matches!(section, "saveborne_target_names" | "saveborne_target_artwork" | "saveborne_artwork_crop");
                    if saved != &value && !presentation { return Err(ConfigurationError::Changed); }
                } else { rows.insert(game.id.clone(), value); }
            }
        }
        let previous_binding=binding;
        let binding = previous_binding.retarget_single(game.id.clone()).map_err(|_| ConfigurationError::Changed)?;
        // A retained explicit disable is still a disable. Metadata conversion
        // may preserve it; normal launch admission continues to refuse it.
        if next.enabled(&game.id) != Some(false) { next.authorize_launch_binding(&binding)?; }
        let mut bindings = next.launch_bindings()?;
        bindings.insert(id.into(), binding.0.clone());
        next.value["saveborne_launch_bindings"] = serde_json::to_value(bindings).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let mut pending = next.pending_roms()?;
        pending.insert(id.into(), crate::rom_library::PendingRom::new(game, &binding)?);
        next.set_pending_roms(&pending)?;
        if let Some(record)=record{
            let mut records=next.game_sessions_live()?;
            records.retarget_first_save(record,&previous_binding,&binding,next.source_policy_fingerprint()?)
                .map_err(|_|ConfigurationError::Changed)?;
            next.set_game_sessions(&records)?;
        }
        *self = next;
        Ok(true)
    }
    /// Hex title IDs are case-insensitive protocol identifiers. Retain the
    /// spelling of an existing registration/presentation ID without renaming
    /// protected bindings, histories or filesystem paths.
    pub(crate) fn cemu_id_spellings(&self)->Result<BTreeMap<String,String>,ConfigurationError>{
        use cemu_canonical_id as canonical;
        let mut observed=BTreeMap::<String,BTreeSet<String>>::new();let mut registered=BTreeMap::<String,BTreeSet<String>>::new();
        for section in ["enabled_targets","path_overrides","saveborne_target_names","saveborne_target_artwork","saveborne_artwork_crop","saveborne_hidden_targets","saveborne_process_bindings"]{if let Some(rows)=self.value.get(section).and_then(Value::as_object){for id in rows.keys(){if let Some(key)=canonical(id){observed.entry(key).or_default().insert(id.clone());}}}}
        for binding in self.launch_bindings()?.into_values().map(crate::LaunchBinding){for id in binding.target_ids(){if let Some(key)=canonical(id){registered.entry(key.clone()).or_default().insert(id.clone());observed.entry(key).or_default().insert(id.clone());}}}
        let mut result=BTreeMap::new();for(key,ids)in observed{let selected=if let Some(known)=registered.get(&key){if known.len()!=1{return Err(ConfigurationError::Changed);}known.iter().next().unwrap().clone()}else if ids.contains(&key){key.clone()}else if ids.len()==1{ids.into_iter().next().unwrap()}else{return Err(ConfigurationError::Changed);};result.insert(key,selected);}Ok(result)
    }
    fn hidden_targets(&self)->Result<BTreeMap<String,HiddenTarget>,TargetSettingsError>{
        let rows:BTreeMap<String,HiddenTarget>=match self.value.get("saveborne_hidden_targets"){None=>BTreeMap::new(),Some(value)=>serde_json::from_value(value.clone()).map_err(|_|TargetSettingsError::InvalidEdit)?};
        if rows.len()>5000 || rows.iter().any(|(id,row)|!valid_id(id) || row.name.is_empty() || row.name.len()>512 || row.name.chars().any(char::is_control)){return Err(TargetSettingsError::InvalidEdit);}Ok(rows)
    }
    pub(crate) fn target_hidden(&self,id:&str)->bool{self.value.get("saveborne_hidden_targets").and_then(Value::as_object).is_some_and(|rows|rows.contains_key(id) || cemu_canonical_id(id).is_some_and(|canonical|rows.keys().any(|key|cemu_canonical_id(key).as_deref()==Some(canonical.as_str()))))}
    pub(super) fn ensure_target_idle(&self,id:&str)->Result<(),TargetSettingsError>{
        if self.game_sessions_live()?.iter().any(|record|record.target_ids().iter().any(|target|target==id) && matches!(record.phase(),crate::GamePhase::BeforePlay|crate::GamePhase::LaunchReady|crate::GamePhase::Launching|crate::GamePhase::Playing|crate::GamePhase::WaitingForStableSaves|crate::GamePhase::PendingSync|crate::GamePhase::Syncing)){return Err(ConfigurationError::Busy.into());}Ok(())
    }
    fn target_view(
        &self,
        revision: ConfigurationRevision,
    ) -> Result<TargetSettingsView, TargetSettingsError> {
        let mut custom_targets = Vec::new();
        for value in self.value["custom_targets"]
            .as_array()
            .ok_or(TargetSettingsError::InvalidEdit)?
        {
            let id = value["id"]
                .as_str()
                .ok_or(TargetSettingsError::InvalidEdit)?;
            custom_targets.push(CustomTargetSettings {
                id: id.into(),
                name: value["name"].as_str().unwrap_or(id).into(),
                emulator: value["emulator"].as_str().unwrap_or("Custom").into(),
                kind: if value["kind"] == "FILE" {
                    TargetKind::File
                } else {
                    TargetKind::Dir
                },
                path: value["path"]
                    .as_str()
                    .ok_or(TargetSettingsError::InvalidEdit)?
                    .into(),
                title_id: value["title_id"].as_str().unwrap_or("").into(),
                enabled: self
                    .enabled(id)
                    .unwrap_or_else(|| value["enabled"].as_bool().unwrap_or(true)),
            });
        }
        Ok(TargetSettingsView {
            hidden_targets:self.hidden_targets()?.into_iter().map(|(id,row)|(id,row.name)).collect(),
            revision,
            show_cemu_system_titles: self.value["cemu"]["show_system_titles"]
                .as_bool()
                .unwrap_or(false),
            enabled_targets: serde_json::from_value(self.value["enabled_targets"].clone())
                .map_err(|_| TargetSettingsError::InvalidEdit)?,
            path_overrides: serde_json::from_value(self.value["path_overrides"].clone())
                .map_err(|_| TargetSettingsError::InvalidEdit)?,
            custom_targets,
        })
    }
    fn apply_target_edit(
        &mut self,
        edit: TargetEdit,
        profile: &Path,
        home: &Path,
    ) -> Result<(), TargetSettingsError> {
        match edit {
            TargetEdit::Hide{id,name}=>{
                if !valid_id(&id) || name.trim().is_empty() || name.len()>512 || name.chars().any(char::is_control){return Err(TargetSettingsError::InvalidEdit);}
                self.ensure_target_idle(&id)?;let mut rows=self.hidden_targets()?;
                if !rows.contains_key(&id){if rows.len()>=5000{return Err(TargetSettingsError::InvalidEdit);}rows.insert(id.clone(),HiddenTarget{name:name.trim().into(),enabled:self.enabled(&id)});}
                self.set_enabled(&id,false)?;self.value["saveborne_hidden_targets"]=serde_json::to_value(rows).map_err(|_|TargetSettingsError::InvalidEdit)?;
            }
            TargetEdit::RestoreHidden{id}=>{
                self.ensure_target_idle(&id)?;let mut rows=self.hidden_targets()?;let row=rows.remove(&id).ok_or(TargetSettingsError::MissingTarget)?;
                if let Some(enabled)=row.enabled{self.set_enabled(&id,enabled)?;}else{self.value["enabled_targets"].as_object_mut().unwrap().remove(&id);}
                if rows.is_empty(){self.value.as_object_mut().unwrap().remove("saveborne_hidden_targets");}else{self.value["saveborne_hidden_targets"]=serde_json::to_value(rows).map_err(|_|TargetSettingsError::InvalidEdit)?;}
            }
            TargetEdit::Rename { id, name } => {
                if !valid_id(&id)
                    || name.as_ref().is_some_and(|s| {
                        s.trim().is_empty() || s.len() > 512 || s.chars().any(char::is_control)
                    })
                {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                if self.value.get("saveborne_target_names").is_none() {
                    self.value["saveborne_target_names"] = json!({});
                }
                let map = self.value["saveborne_target_names"]
                    .as_object_mut()
                    .ok_or(TargetSettingsError::InvalidEdit)?;
                if let Some(name) = name {
                    map.insert(id, json!(name.trim()));
                } else {
                    Self::clear_presentation(map, &id);
                }
            }
            TargetEdit::Artwork { id, path } => {
                if !valid_id(&id) {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                if let Some(path) = &path {
                    validate_source(path, TargetKind::File, profile, home)?;
                    if !path.extension().and_then(|s| s.to_str()).is_some_and(|s| {
                        matches!(s.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg")
                    }) || !std::fs::metadata(path)
                        .is_ok_and(|m| m.is_file() && m.len() <= 16 * 1024 * 1024)
                    {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                }
                self.set_cached_artwork(&id, path.as_deref())?;
                self.set_artwork_crop(&id, 0.5, 0.5)?;
            }
            TargetEdit::Batch { changes } => {
                if changes.is_empty()
                    || changes.len() > 32
                    || changes
                        .iter()
                        .any(|change| matches!(change, TargetEdit::Batch { .. }))
                {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                for change in changes {
                    self.apply_target_edit(change, profile, home)?;
                }
            }
            TargetEdit::Enabled { id, enabled } => {
                if enabled && self.target_hidden(&id){return Err(TargetSettingsError::InvalidEdit);}
                if !valid_id(&id) {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                if let Some(canonical)=cemu_canonical_id(&id){let aliases=self.value["enabled_targets"].as_object().ok_or(TargetSettingsError::InvalidEdit)?.keys().filter(|key|cemu_canonical_id(key).as_deref()==Some(canonical.as_str())).cloned().collect::<Vec<_>>();for alias in aliases{self.set_enabled(&alias,enabled)?;}}
                self.set_enabled(&id, enabled)?;
            }
            TargetEdit::PathOverride { id, kind, path } => {
                if !valid_id(&id) {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                if let Some(custom) = self.value["custom_targets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["id"] == id)
                {
                    if (custom["kind"] == "FILE") != (kind == TargetKind::File) {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                }
                if let Some(path) = &path {
                    validate_source(path, kind, profile, home)?;
                }
                if let Some(canonical)=cemu_canonical_id(&id){let aliases=self.value["path_overrides"].as_object().ok_or(TargetSettingsError::InvalidEdit)?.keys().filter(|key|cemu_canonical_id(key).as_deref()==Some(canonical.as_str())).cloned().collect::<Vec<_>>();for alias in aliases{self.set_path_override(&alias,path.as_deref())?;}}
                self.set_path_override(&id, path.as_deref())?;
            }
            TargetEdit::CemuSystemTitles { visible } => {
                self.value["cemu"]["show_system_titles"] = json!(visible);
            }
            TargetEdit::SaveCustom {
                id,
                name,
                emulator,
                kind,
                path,
                title_id,
            } => {
                let name = name.trim();
                let emulator = emulator.trim();
                let title_id = title_id.trim();
                if name.is_empty()
                    || emulator.is_empty()
                    || name.len() > 512
                    || emulator.len() > 512
                    || title_id.len() > 128
                    || [name, emulator, title_id]
                        .iter()
                        .any(|s| s.chars().any(char::is_control))
                {
                    return Err(TargetSettingsError::InvalidEdit);
                }
                validate_source(&path, kind, profile, home)?;
                if id.is_none() {
                    // Resolve the current override, not a row's old base path.
                    // Canonical spelling preserves distinct case-sensitive names.
                    let destination = comparison_path(&path)?;
                    if self.value["custom_targets"].as_array().unwrap().iter().any(|row| {
                        let effective = row["id"].as_str().and_then(|id| self.value["path_overrides"].get(id))
                            .and_then(Value::as_str).or_else(|| row["path"].as_str());
                        effective.is_some_and(|existing| comparison_path(Path::new(existing))
                            .is_ok_and(|full| full == destination))
                    }) { return Err(TargetSettingsError::Duplicate); }
                }
                let rows = self.value["custom_targets"].as_array_mut().unwrap();
                let row = if let Some(id) = id {
                    if !valid_id(&id) {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                    rows.iter_mut()
                        .find(|row| row["id"] == id)
                        .ok_or(TargetSettingsError::MissingTarget)?
                } else {
                    let id = format!("custom:{}:{}", slug(emulator), slug(name));
                    if !valid_id(&id) {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                    if rows.iter().any(|row| row["id"] == id) {
                        return Err(TargetSettingsError::Duplicate);
                    }
                    if rows.len() >= 1024 {
                        return Err(TargetSettingsError::InvalidEdit);
                    }
                    rows.push(json!({"id":id,"enabled":true,"source":"User-defined emulator/source-port target"}));
                    rows.last_mut().unwrap()
                };
                // Existing identity, enabled state and unknown fields survive edits.
                row["name"] = json!(name);
                row["emulator"] = json!(emulator);
                row["kind"] = json!(kind);
                row["path"] = json!(path.to_str().ok_or(TargetSettingsError::UnsafePath)?);
                row["title_id"] = json!(title_id);
            }
            TargetEdit::RemoveCustom { id } => {
                let rows = self.value["custom_targets"].as_array_mut().unwrap();
                let count = rows.len();
                rows.retain(|row| row["id"] != id);
                if rows.len() == count {
                    return Err(TargetSettingsError::MissingTarget);
                }
                self.value["enabled_targets"]
                    .as_object_mut()
                    .unwrap()
                    .remove(&id);
                self.value["path_overrides"]
                    .as_object_mut()
                    .unwrap()
                    .remove(&id);
                // History, process bindings and launch registrations are retained.
                // Later source-policy checks hold pending work after this edit.
            }
        }
        Ok(())
    }
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct HiddenTarget{name:String,enabled:Option<bool>}
pub fn read_profile_target_settings(
    parent: &Path,
    key: &[u8],
) -> Result<TargetSettingsView, TargetSettingsError> {
    let (config, revision) = ConfigurationStore::open_existing(parent)?
        .load(key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    config.target_view(revision)
}
/// Home is trusted host context, not a path exemption supplied in edit JSON.
/// Expected revision comes from the displayed settings, preventing stale forms
/// from overwriting changes. Only encrypted configuration generations are written.
pub fn edit_profile_target_settings(
    parent: &Path,
    key: &[u8],
    home: &Path,
    expected: &ConfigurationRevision,
    edit: TargetEdit,
) -> Result<bool, TargetSettingsError> {
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    if &revision != expected {
        return Err(ConfigurationError::Changed.into());
    }
    let before = Zeroizing::new(
        serde_json::to_vec(&config.value).map_err(|_| TargetSettingsError::InvalidEdit)?,
    );
    config.apply_target_edit(edit, parent, home)?;
    let after = Zeroizing::new(
        serde_json::to_vec(&config.value).map_err(|_| TargetSettingsError::InvalidEdit)?,
    );
    if before.as_slice() != after.as_slice() {
        store.save(&config, key, Some(&revision))?;
        Ok(true)
    } else {
        if store.load(key)?.ok_or(ConfigurationError::InvalidStore)?.1 != revision {
            return Err(ConfigurationError::Changed.into());
        }
        Ok(false)
    }
}
