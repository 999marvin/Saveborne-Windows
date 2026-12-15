//! ROM observations are library metadata, never save paths or restore authority.
use crate::discovery_fs::{ScanBudget, checked_local_path, checked_metadata, children, path_key};
use crate::launch_discovery::{decode_path, identity::Reader, qt_roots, ryujinx_roots};
use crate::{
    ConfigurationError, LaunchBinding, LibraryTarget, SaveborneConfiguration, WindowsScanRequest,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

const ADAPTERS: &[(&str, &str)] = &[
    ("cemu", "Cemu"),
    ("dolphin", "Dolphin"),
    ("lichii", "Lichii"),
    ("yuzu", "Yuzu"),
    ("suyu", "Suyu"),
    ("eden", "Eden"),
    ("citron", "Citron"),
    ("sudachi", "Sudachi"),
    ("torzu", "Torzu"),
    ("ryujinx", "Ryujinx"),
    ("quiver", "Quiver"),
];
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RomGame {
    pub id: String,
    pub name: String,
    pub emulator: String,
    #[serde(default)]
    pub display_emulator: Option<String>,
    pub adapter: String,
    pub title_id: String,
    pub platform: String,
    pub rom_path: PathBuf,
}
impl RomGame {
    pub(crate) fn select_path(&mut self, chosen: &Path) -> Result<(), ConfigurationError> {
        if self.adapter=="quiver" {
            let root=checked_metadata(&self.rom_path).map_err(|_|ConfigurationError::Changed)?.ok_or(ConfigurationError::Changed)?;
            let expected=path_key(&self.rom_path);let actual=path_key(chosen);
            if !crate::quiver::launch_program(chosen) || if root.is_dir(){actual.len()<=expected.len() || !actual.starts_with(&expected)}else{actual!=expected}{return Err(ConfigurationError::Changed);}
            if root.is_dir(){self.rom_path=chosen.to_path_buf();}
        }else if path_key(chosen)!=path_key(&self.rom_path){return Err(ConfigurationError::Changed);}
        // Keep the discovered spelling for known files: it is part of the
        // recomputed command, even when the user's path is filesystem-equivalent.
        Ok(())
    }
    pub(crate) fn as_row(&self) -> serde_json::Value {
        serde_json::json!({"id":self.id,"name":self.name,"emulator":self.emulator,"display_emulator":self.display_emulator.as_deref().unwrap_or(""),"title_id":self.title_id,"platform":self.platform,"rom_path":self.rom_path,"path":"","kind":"ROM","enabled":false,"save_available":false,"review":"No save detected yet"})
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PendingRom {
    game: RomGame,
    binding: String,
    length: u64,
    modified: u128,
    #[serde(default)]
    enable_when_idle: bool,
}
impl PendingRom {
    fn stamp(path: &Path) -> Result<(u64, u128), ConfigurationError> {
        checked_local_path(path).map_err(|_| ConfigurationError::InvalidConfiguration)?;
        let meta = checked_metadata(path)
            .map_err(|_| ConfigurationError::InvalidConfiguration)?
            .filter(|m| m.is_file())
            .ok_or(ConfigurationError::InvalidConfiguration)?;
        Ok((
            meta.len(),
            meta.modified()
                .map_err(|_| ConfigurationError::Changed)?
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| ConfigurationError::Changed)?
                .as_nanos(),
        ))
    }
    pub(crate) fn new(game: RomGame, binding: &LaunchBinding) -> Result<Self, ConfigurationError> {
        let (length, modified) = Self::stamp(&game.rom_path)?;
        Ok(Self {
            game,
            binding: binding
                .fingerprint()
                .map_err(|_| ConfigurationError::InvalidConfiguration)?,
            length,
            modified,
            enable_when_idle: false,
        })
    }
    pub(crate) fn valid(&self) -> bool {
        self.binding.len() == 64
            && self.binding.bytes().all(|c| c.is_ascii_hexdigit())
            && self.game.id.len() <= 1024
            && (!self.enable_when_idle || self.game.adapter=="quiver")
            && !self.game.id.is_empty()
            && ADAPTERS.iter().any(|(adapter, emulator)| {
                *adapter == self.game.adapter && *emulator == self.game.emulator
            })
            && eligible(&self.game.rom_path, &self.game.adapter)
            && crate::discovery_fs::checked_path_syntax(&self.game.rom_path).is_ok()
    }
    pub(crate) fn game(&self) -> &RomGame {
        &self.game
    }
    /// Proof for the old Dolphin path-hash registration format only. Never
    /// derive a save identity from a filename or a GameCube memory-card label.
    pub(crate) fn promoted_game(&self, binding: &LaunchBinding) -> Result<Option<RomGame>, ConfigurationError> {
        if self.game.adapter != "dolphin" || !self.game.id.starts_with("rom:dolphin:") { return Ok(None); }
        self.verify(binding)?;
        let hash = format!("{:x}", Sha256::digest(path_key(&self.game.rom_path).join("\0").as_bytes()));
        if self.game.id != format!("rom:dolphin:{}", &hash[..24]) { return Err(ConfigurationError::Changed); }
        let mut reader = Reader::new();
        let known = reader.identity(&self.game.rom_path, false).map_err(|_| ConfigurationError::Changed)?;
        let Some(id) = known else { return Ok(None); };
        if id != self.game.title_id { return Err(ConfigurationError::Changed); }
        let Some(target) = crate::launch_discovery::identity::wii_save_target(&id, reader.platform(&self.game.rom_path)) else { return Ok(None); };
        self.verify(binding)?;
        let mut game = self.game.clone();
        game.id = target;
        Ok(Some(game))
    }
    pub(crate) fn defer_opt_in(&mut self,deferred:bool){self.enable_when_idle=deferred;}
    fn verified_wii_disc(&self,binding:&LaunchBinding)->Result<Option<String>,ConfigurationError>{
        self.verify(binding)?;
        if self.game.adapter!="dolphin" ||
            !(self.game.id.starts_with("dolphin-wii:00010000") || self.game.id.starts_with("dolphin-wii:00010004")) {
            return Ok(None);
        }
        let mut reader=Reader::new();
        let disc=reader.identity(&self.game.rom_path,false).map_err(|_|ConfigurationError::Changed)?
            .ok_or(ConfigurationError::Changed)?;
        let expected=crate::launch_discovery::identity::wii_save_target(&disc,reader.platform(&self.game.rom_path))
            .map(|id|if self.game.id.starts_with("dolphin-wii:00010004"){
                id.replacen("dolphin-wii:00010000","dolphin-wii:00010004",1)
            }else{id});
        if disc!=self.game.title_id || expected.as_deref()!=Some(self.game.id.as_str()){
            return Err(ConfigurationError::Changed);
        }
        self.verify(binding)?;
        Ok(Some(disc))
    }
    pub(crate) fn first_channel_game(&self,binding:&LaunchBinding,target:&str)->Result<RomGame,ConfigurationError>{
        if self.verified_wii_disc(binding)?.is_none() || !self.game.id.starts_with("dolphin-wii:00010000") ||
            target!=self.game.id.replacen("dolphin-wii:00010000","dolphin-wii:00010004",1) {
            return Err(ConfigurationError::Changed);
        }
        let mut game=self.game.clone();
        game.id=target.to_owned();
        Ok(game)
    }
    pub(crate) fn first_save_game(
        &self,config:&SaveborneConfiguration,binding:&LaunchBinding,
        resolver:&mut dyn crate::SessionCaptureSources,cancel:&std::sync::atomic::AtomicBool,
    )->Result<Option<RomGame>,crate::SessionCaptureError>{
        let disc=self.verified_wii_disc(binding)?;
        let Some(target)=resolver.first_save_target(config,&self.game.id,disc.as_deref(),cancel)? else{return Ok(None);};
        if target!=self.game.id && (disc.is_none() || target!=self.game.id.replacen("dolphin-wii:00010000","dolphin-wii:00010004",1)){
            return Err(crate::SessionCaptureError::SourcePlan);
        }
        self.verify(binding)?;
        let mut game=self.game.clone();
        game.id=target;
        Ok(Some(game))
    }
    pub(crate) fn opt_in_pending(&self)->bool{self.enable_when_idle}
    /// Reuse the approved command only for the same discovered file or Quiver install.
    pub(crate) fn matches_shortcut(&self, binding: &LaunchBinding, emulator: &str, observed: &Path) -> bool {
        if self.game.emulator != emulator || self.verify(binding).is_err() {
            return false;
        }
        if path_key(observed) == path_key(&self.game.rom_path) {
            return true;
        }
        if self.game.adapter != "quiver" || !checked_metadata(observed).ok().flatten().is_some_and(|m| m.is_dir()) {
            return false;
        }
        let root = path_key(observed);
        let program = path_key(&self.game.rom_path);
        let folder = path_key(Path::new(&self.game.title_id));
        root.last() == folder.first() && folder.len() == 1
            && program.len() > root.len() && program.starts_with(&root)
    }

    fn verify(&self, binding: &LaunchBinding) -> Result<(), ConfigurationError> {
        if !self.valid()
            || binding.target_ids() != [self.game.id.clone()]
            || binding
                .fingerprint()
                .map_err(|_| ConfigurationError::Changed)?
                != self.binding
            || Self::stamp(&self.game.rom_path)? != (self.length, self.modified)
        {
            return Err(ConfigurationError::Changed);
        }
        Ok(())
    }
}
pub(crate) fn pending(
    config: &SaveborneConfiguration,
    id: &str,
) -> Result<Option<PendingRom>, ConfigurationError> {
    let row = config.pending_roms()?.remove(id);
    if let Some(row) = &row {
        row.verify(
            &config
                .launch_binding(id)?
                .ok_or(ConfigurationError::Changed)?,
        )?;
    }
    Ok(row)
}
pub(crate) fn forget(
    config: &mut SaveborneConfiguration,
    id: &str,
) -> Result<(), ConfigurationError> {
    let mut rows = config.pending_roms()?;
    rows.remove(id);
    config.set_pending_roms(&rows)
}

/// Read-only bridge for existing opaque Steam registrations. Conversion itself
/// happens only on an explicit launch/setup action and a checked profile commit.
pub(crate) fn legacy_wii_binding(config: &SaveborneConfiguration, target: &str) -> Result<Option<LaunchBinding>, ConfigurationError> {
    if !target.starts_with("dolphin-wii:") { return Ok(None); }
    let mut found = None;
    for (id, rom) in config.pending_roms()? {
        if rom.game.adapter != "dolphin" || !rom.game.id.starts_with("rom:dolphin:")
            || crate::launch_discovery::identity::wii_save_target(&rom.game.title_id, Some("wii")).as_deref() != Some(target) { continue; }
        let binding = config.launch_binding(&id)?.ok_or(ConfigurationError::Changed)?;
        if rom.promoted_game(&binding)?.is_some_and(|game| game.id == target) {
            if found.is_some() { return Err(ConfigurationError::Changed); }
            found = Some(binding);
        }
    }
    if found.is_some() && config.launch_bindings()?.into_values().map(LaunchBinding).any(|binding| binding.target_ids().iter().any(|id| id == target)) {
        return Err(ConfigurationError::Changed);
    }
    Ok(found)
}

/// Read-only lookup of a pre-save launcher through verified installed disc
/// metadata. This does not authorize a new source or change the registration.
pub(crate) fn channel_wii_binding(config:&SaveborneConfiguration,target:&str,scan:&WindowsScanRequest)->Result<Option<LaunchBinding>,ConfigurationError>{
    if !target.starts_with("dolphin-wii:00010004"){return Ok(None);}
    let mut found=None;
    for (id,rom) in config.pending_roms()? {
        let expected=crate::launch_discovery::identity::wii_save_target(&rom.game.title_id,Some("wii"))
            .map(|id|id.replacen("dolphin-wii:00010000","dolphin-wii:00010004",1));
        if rom.game.adapter!="dolphin" || rom.game.id==target || expected.as_deref()!=Some(target){continue;}
        let binding=config.launch_binding(&id)?.ok_or(ConfigurationError::Changed)?;
        let observation=if let Some(game)=rom.promoted_game(&binding)?{
            let projected=binding.retarget_single(game.id.clone()).map_err(|_|ConfigurationError::Changed)?;
            let pending=PendingRom::new(game,&projected)?;
            pending.first_save_game(config,&projected,&mut crate::WindowsSessionCaptureSources::new(scan.clone()),&std::sync::atomic::AtomicBool::new(false))
        }else{
            rom.first_save_game(config,&binding,&mut crate::WindowsSessionCaptureSources::new(scan.clone()),&std::sync::atomic::AtomicBool::new(false))
        }.map_err(|_|ConfigurationError::Changed)?;
        if observation.is_some_and(|game|game.id==target){
            if found.is_some(){return Err(ConfigurationError::Changed);}
            found=Some(binding);
        }
    }
    Ok(found)
}

/// A pending capture/transfer still owns its frozen source policy.
pub(crate) fn source_policy_in_use(config:&SaveborneConfiguration)->Result<bool,ConfigurationError>{
    use crate::GamePhase;
    Ok(config.game_sessions_live()?.iter().any(|r|matches!(r.phase(),GamePhase::BeforePlay|GamePhase::LaunchReady|GamePhase::Launching|GamePhase::Playing|GamePhase::WaitingForStableSaves|GamePhase::PendingSync|GamePhase::Syncing)))
}
/// Registering Steam metadata retains consent without changing a different
/// game's frozen source policy. Apply only at launch admission under the host's
/// exclusive execution lease, after those sessions have settled.
pub(crate) fn activate_pending_opt_in(config:&mut SaveborneConfiguration,id:&str)->Result<bool,ConfigurationError>{
    let Some(mut pending)=pending(config,id)?.filter(|row|row.enable_when_idle)else{return Ok(false);};
    if config.enabled(&pending.game.id)==Some(false){return Err(ConfigurationError::Changed);}
    if source_policy_in_use(config)?{return Err(ConfigurationError::Busy);}
    config.set_enabled(&pending.game.id,true)?;pending.enable_when_idle=false;
    let mut rows=config.pending_roms()?;rows.insert(id.into(),pending);config.set_pending_roms(&rows)?;Ok(true)
}

/// Called only after owned-tree exit, under the same exclusive launch lease.
/// No-save completion retains its record for audit and performs no capture.
pub(crate) fn prepare_capture(
    parent: &Path,
    key: &[u8],
    session: &str,
    resolver: &mut dyn crate::SessionCaptureSources,
    processes: &mut dyn crate::OperationProcessGuard,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<bool, crate::SessionCaptureError> {
    let store = crate::ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut record = config
        .game_sessions_live()?
        .get(session)
        .cloned()
        .ok_or(crate::SessionCaptureError::InvalidSession)?;
    if record.runtime_source_fingerprint().is_some() {
        return Ok(true);
    }
    let Some(rom) = pending(&config, record.binding_id())? else {
        return Err(crate::SessionCaptureError::InvalidSession);
    };
    if record.phase() != crate::GamePhase::WaitingForStableSaves {
        return Err(crate::SessionCaptureError::InvalidSession);
    }
    processes
        .ensure_launch_closed(&rom.game.id, &rom.game.emulator)
        .map_err(crate::SessionCaptureError::Process)?;
    let binding=config.launch_binding(record.binding_id())?.ok_or(ConfigurationError::Changed)?;
    if let Some(game)=rom.first_save_game(&config,&binding,resolver,cancel)? {
        if game.id!=rom.game.id{
            config.promote_first_save_binding(record.binding_id(),&game.id,Some(&record))?;
            record=config.game_sessions_live()?.get(session).cloned().ok_or(crate::SessionCaptureError::InvalidSession)?;
        }
        crate::session_sources::freeze_first_save(
            &mut config,
            &mut record,
            resolver,
            processes,
            cancel,
        )?;
        forget(&mut config, record.binding_id())?;
        store.save_operation(&mut config, key, Some(&revision))?;
        Ok(true)
    } else {
        binding.verify_session_identity(&record)
            .map_err(|_| crate::SessionCaptureError::BindingChanged)?;
        if record.source_policy_fingerprint() != Some(config.source_policy_fingerprint()?.as_str())
            || config.frozen_session_sources(session)?.is_some()
        {
            return Err(crate::SessionCaptureError::InvalidSession);
        }
        let mut sessions = config.game_sessions_live()?;
        let clean = sessions.finish_empty_first_play(&record)
            .map_err(|_| crate::SessionCaptureError::InvalidSession)?;
        config.set_game_sessions(&sessions)?;
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(crate::SessionCaptureError::Cancelled);
        }
        store.save_operation(&mut config, key, Some(&revision))?;
        if !clean {
            return Err(crate::SessionCaptureError::AbnormalExitWithoutSave);
        }
        Ok(false)
    }
}
fn eligible(path: &Path, adapter: &str) -> bool {
    let ext = path
        .extension()
        .and_then(|v| v.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match adapter {
        "quiver" => if cfg!(windows){ext=="exe"}else{ext.is_empty() || ext=="appimage" || ext=="exe"},
        "cemu" => matches!(ext.as_str(), "wua" | "wud" | "wux" | "rpx"),
        "dolphin" => matches!(
            ext.as_str(),
            "iso" | "gcm" | "rvz" | "wia" | "wbfs" | "dol" | "elf"
        ),
        "ryujinx" => matches!(ext.as_str(), "nsp" | "pfs0" | "xci" | "nca" | "nro" | "nso"),
        _ => matches!(ext.as_str(), "nsp" | "xci" | "nup" | "nro" | "nca"),
    }
}
fn title_id(path: &Path) -> Option<String> {
    let name = path.file_stem()?.to_str()?;
    let ids = name
        .split(|c: char| !c.is_ascii_hexdigit())
        .filter(|p| p.len() == 16 && p.bytes().all(|c| c.is_ascii_hexdigit()))
        .map(str::to_ascii_uppercase)
        .collect::<BTreeSet<_>>();
    (ids.len() == 1).then(|| ids.into_iter().next().unwrap())
}
fn programs(scan: &WindowsScanRequest, adapter: &str) -> Vec<PathBuf> {
    let mut paths = scan
        .locations
        .executables
        .get(adapter)
        .cloned()
        .unwrap_or_default();
    if adapter == "dolphin" {
        paths.extend(scan.locations.dolphin_executables.iter().cloned());
    }
    if let Ok(cache) = crate::load_location_catalog(
        &scan
            .locations
            .local
            .join("Saveborne/cache/installations-v1.json"),
    ) {
        paths.extend(
            cache
                .into_iter()
                .filter(|r| r.adapter == adapter)
                .map(|r| r.executable),
        );
    }
    paths.sort();
    paths.dedup();
    paths
}
pub(crate) fn discover(
    mut scan: WindowsScanRequest,
    config: &SaveborneConfiguration,
    saves: &[LibraryTarget],
) -> Vec<RomGame> {
    if config.apply_windows_discovery_context(&mut scan).is_err() {
        return Vec::new();
    }
    let mut result = BTreeMap::new();
    let Ok(cemu_spellings)=config.cemu_id_spellings()else{return Vec::new();};
    let installed_channel_discs: BTreeSet<_> = saves.iter()
        .filter(|save| save.id.starts_with("dolphin-wii:00010004"))
        .filter_map(|save| crate::wii_metadata::installed_disc(&save.path, &save.id))
        .collect();
    let mut reader = Reader::new();
    let mut budget = ScanBudget::limited(16000);
    for &(adapter, emulator) in ADAPTERS {
        if adapter=="quiver"{continue;}
        let executables = programs(&scan, adapter);
        let mut profiles = vec![
            scan.locations.roaming.join(adapter),
            scan.locations.local.join(adapter),
        ];
        if adapter=="cemu"{profiles.extend([scan.locations.roaming.join("Cemu"),scan.locations.local.join("Cemu")]);}
        if adapter == "ryujinx" { profiles.extend([
            scan.locations.roaming.join("Ryujinx"), scan.locations.local.join("Ryujinx")]); }
        if adapter == "dolphin" {
            profiles.extend([scan.locations.roaming.join("Dolphin Emulator"), scan.locations.documents.join("Dolphin Emulator")]);
        }
        for program in &executables {
            if let Some(parent) = program.parent() {
                profiles.extend([parent.to_path_buf(), parent.join("user")]);
                if adapter == "ryujinx" { profiles.push(parent.join("portable")); }
            }
        }
        profiles.extend(
            scan.locations
                .selected
                .get(adapter)
                .cloned()
                .unwrap_or_default(),
        );
        let mut roots = BTreeMap::new();
        let mut cached = Vec::new();
        for profile in profiles
            .into_iter()
            .map(|p| (path_key(&p), p))
            .collect::<BTreeMap<_, _>>()
            .into_values()
        {
            if adapter == "cemu" {
                let base = executables
                    .first()
                    .and_then(|p| p.parent())
                    .unwrap_or(&profile);
                if let Ok((paths, folders)) = reader.cemu_library(&profile, base, "") {
                    cached.extend(paths);
                    for path in folders {
                        roots.entry(path_key(&path)).or_insert((path, true));
                    }
                }
            } else if adapter == "dolphin" {
                for ini in [
                    profile.join("Config/Dolphin.ini"),
                    profile.join("Dolphin.ini"),
                ] {
                    if let Ok(Some(text)) = crate::emulator_settings::read_text(&ini) {
                        for i in 0..64 {
                            if let Some(path) = crate::emulator_settings::ini_value(
                                &text,
                                "General",
                                &format!("ISOPath{i}"),
                            )
                            .and_then(|v| decode_path(&v))
                            {
                                roots.entry(path_key(&path)).or_insert((path, true));
                            }
                        }
                    }
                }
            } else if adapter == "ryujinx" {
                if let Ok(paths) = ryujinx_roots(&profile) {
                    for path in paths { roots.entry(path_key(&path)).or_insert((path, true)); }
                }
            } else if let Ok(Some(text)) =
                crate::emulator_settings::read_text(&profile.join("config/qt-config.ini"))
            {
                for (path, deep) in qt_roots(&text) {
                    roots.entry(path_key(&path)).or_insert((path, deep));
                }
            }
        }
        for path in scan
            .locations
            .selected
            .get(&format!("roms-{adapter}"))
            .into_iter()
            .flatten()
        {
            roots.entry(path_key(path)).or_insert((path.clone(), true));
        }
        let mut pending = roots
            .into_values()
            .map(|(p, deep)| (p, if deep { 4 } else { 0 }, deep))
            .collect::<Vec<_>>();
        let mut seen = BTreeSet::new();
        let mut complete = true;
        while let Some((directory, depth, deep)) = pending.pop() {
            if !seen.insert(path_key(&directory)) {
                continue;
            }
            if checked_local_path(&directory).is_err() {
                complete = false;
                continue;
            }
            let Ok(entries) = children(&directory, &mut budget) else {
                complete = false;
                break;
            };
            for path in entries {
                let Ok(Some(meta)) = checked_metadata(&path) else {
                    complete = false;
                    continue;
                };
                if meta.is_dir() && depth > 0 {
                    pending.push((path, depth - 1, deep));
                } else if meta.is_dir() && deep {
                    complete = false;
                } else if meta.is_file() && eligible(&path, adapter) {
                    cached.push(path);
                }
            }
        }
        // Never infer that a partial scan proved a game/save absent. Complete
        // cached entries remain observations; first-play admission revalidates.
        if !complete && cached.len() > 2048 {
            continue;
        }
        cached.sort();
        cached.dedup();
        for path in cached.into_iter().take(2048) {
            if !eligible(&path, adapter)
                || checked_local_path(&path).is_err()
                || !checked_metadata(&path)
                    .ok()
                    .flatten()
                    .is_some_and(|m| m.is_file())
            {
                continue;
            }
            let public = if adapter == "cemu" || adapter == "dolphin" {
                match reader.identity(&path, adapter == "cemu") {
                    Ok(id) => id,
                    Err(()) => continue,
                }
            } else {
                None
            };
            let mut id = public
                .or_else(|| reader.cached_identity(&path))
                .or_else(|| title_id(&path))
                .unwrap_or_default();
            if adapter!="cemu" && adapter!="dolphin" && !id.starts_with("010") && !id.starts_with("040"){id.clear();}
            if adapter == "cemu" && !id.is_empty() && !id.starts_with("00050000") {
                continue;
            }
            if adapter != "cemu" && adapter != "dolphin" && !id.is_empty() && !id.ends_with("000") {
                continue;
            }
            let platform = if adapter == "cemu" {
                "wii-u"
            } else if adapter == "dolphin" {
                reader.platform(&path).unwrap_or("wii")
            } else if id.starts_with("040") {
                "switch-2"
            } else {
                "switch"
            };
            let wii_target = if adapter == "dolphin" {
                if reader.platform(&path) == Some("wii") && installed_channel_discs.contains(&id) {
                    continue;
                }
                crate::launch_discovery::identity::wii_save_target(&id, reader.platform(&path))
            } else { None };
            let target = if let Some(target) = wii_target {
                target
            } else if !id.is_empty() && adapter != "dolphin" {
                format!(
                    "{adapter}:{}",
                    if adapter == "cemu" {
                        id.to_ascii_uppercase()
                    } else {
                        id.to_ascii_uppercase()
                    }
                )
            } else {
                let hash = format!("{:x}", Sha256::digest(path_key(&path).join("\0").as_bytes()));
                format!("rom:{adapter}:{}", &hash[..24])
            };
            let target=cemu_spellings.get(&target).cloned().unwrap_or(target);
            if saves.iter().any(|s| s.id.eq_ignore_ascii_case(&target)) {
                continue;
            }
            let name = crate::adapters::pretty_name(&path);
            result.entry(target.clone()).or_insert(RomGame {
                id: target,
                name,
                emulator: emulator.into(),
                display_emulator: None,
                adapter: adapter.into(),
                title_id: id,
                platform: platform.into(),
                rom_path: path,
            });
        }
    }
    let mut context=scan.locations.clone();
    context.executables.entry("quiver".into()).or_default().extend(programs(&scan,"quiver"));
    let mut ambiguous=BTreeSet::new();
    if let Ok(roots)=crate::windows_save_roots(&context){
        for root in ["quiver","quiver-auto"].iter().flat_map(|key|roots.get(*key).into_iter().flatten()){
            if let Ok(games)=crate::quiver::installed_games(root){for game in games{
                if saves.iter().any(|s|s.id.eq_ignore_ascii_case(&game.id)) || ambiguous.contains(&game.id){continue;}
                if result.get(&game.id).is_some_and(|old|path_key(&old.rom_path)!=path_key(&game.rom_path)){result.remove(&game.id);ambiguous.insert(game.id);continue;}
                result.insert(game.id.clone(),game);
            }}
        }
    }
    result.into_values().take(2048).collect()
}
#[cfg(test)]
mod tests;
