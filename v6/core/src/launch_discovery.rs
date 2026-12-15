//! Read-only proposals from configured libraries and bounded public title metadata.
//! Never reads save contents, firmware keys or encrypted game partitions.
pub(crate) mod identity;
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use crate::{SaveborneConfiguration, WindowsScanRequest};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
#[derive(Serialize)]
pub(crate) struct LaunchProposal {
    pub state: &'static str,
    pub executable: Option<PathBuf>,
    pub arguments: Vec<String>,
    pub working_directory: Option<PathBuf>,
    pub candidates: Vec<PathBuf>,
}
fn file(path: &Path) -> bool {
    checked_local_path(path).is_ok()
        && checked_metadata(path)
            .ok()
            .flatten()
            .is_some_and(|m| m.is_file())
}
fn unique(paths: impl IntoIterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut rows = BTreeMap::new();
    for path in paths {
        if file(&path) {
            rows.entry(path_key(&path)).or_insert(path);
        }
    }
    rows.into_values().collect()
}
pub(crate) fn decode_path(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    let path = PathBuf::from(value.replace("\\\\", "\\").replace("\\\"", "\""));
    checked_local_path(&path).ok()?;
    Some(path)
}
pub(crate) fn qt_roots(text: &str) -> Vec<(PathBuf, bool)> {
    let rows = text
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .map(|(key, value)| (key.trim().to_ascii_lowercase(), value.trim()))
        .collect::<BTreeMap<_, _>>();
    let mut result = Vec::new();
    for (key, value) in &rows {
        if key.contains("gamedirs\\") && key.ends_with("\\path") {
            if let Some(path) = decode_path(value) {
                let prefix = key.strip_suffix("path").unwrap();
                let deep = rows
                    .get(&format!("{prefix}deep_scan"))
                    .is_some_and(|value| *value == "true");
                result.push((path, deep));
            }
        }
    }
    result
}

/// Ryujinx stores literal game_dirs in Config.json, including portable profiles.
/// Only library locations are observed; no save or key location is inferred.
pub(crate) fn ryujinx_roots(profile: &Path) -> Result<Vec<PathBuf>, crate::InspectError> {
    checked_local_path(profile)?;
    #[derive(serde::Deserialize)]
    struct Library {
        #[serde(default)]
        game_dirs: Vec<String>,
    }
    let Some(text) = crate::emulator_settings::read_text(&profile.join("Config.json"))? else {
        return Ok(Vec::new());
    };
    let library: Library = serde_json::from_str(&text).map_err(|_| crate::InspectError::InvalidConfig)?;
    if library.game_dirs.len() > 128 {
        return Err(crate::InspectError::InvalidConfig);
    }
    let mut roots = BTreeMap::new();
    for value in library.game_dirs {
        if value.len() > 32767 {
            return Err(crate::InspectError::InvalidConfig);
        }
        let path = PathBuf::from(value);
        checked_local_path(&path)?;
        roots.entry(path_key(&path)).or_insert(path);
    }
    Ok(roots.into_values().collect())
}
fn same_id(name: &str, id: &str) -> bool {
    name.split(|c: char| {
        if id.len() == 6 {
            !c.is_ascii_alphanumeric()
        } else {
            !c.is_ascii_hexdigit()
        }
    })
    .any(|part| part.len() == id.len() && part.eq_ignore_ascii_case(id))
}
// Reuse installation identities. Check only Documents and its immediate portable
// installation folders, never a recursive volume scan. Truncation cannot choose.
fn portable_programs(documents: &Path, runtime: &str) -> Vec<PathBuf> {
    let mut pending = vec![(documents.to_owned(), 1)];
    let mut budget = 2048;
    let mut result = Vec::new();
    let mut complete = true;
    while let Some((directory, depth)) = pending.pop() {
        if checked_local_path(&directory).is_err() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries {
            if budget == 0 {
                complete = false;
                break;
            }
            budget -= 1;
            let Ok(entry) = entry else {
                continue;
            };
            let path = entry.path();
            let Ok(Some(meta)) = checked_metadata(&path) else {
                continue;
            };
            if meta.is_dir() && depth > 0 {
                pending.push((path, depth - 1));
            } else if meta.is_file()
                && entry
                    .file_name()
                    .to_str()
                    .and_then(crate::location_search::adapter_for_executable)
                    == Some(runtime)
            {
                result.push(path);
            }
        }
        if budget == 0 {
            break;
        }
    }
    if complete { unique(result) } else { Vec::new() }
}
pub(crate) fn retro_programs(scan: &WindowsScanRequest, save: &Path) -> Vec<PathBuf> {
    crate::windows_save_roots(&scan.locations)
        .and_then(|roots| crate::save_locations::recomp_programs(&roots, save))
        .unwrap_or_default()
}

pub(crate) fn resolve(
    config: &SaveborneConfiguration,
    target: &str,
    title_id: &str,
    emulator: &str,
    save_path: &Path,
    mut scan: WindowsScanRequest,
    program: Option<PathBuf>,
    game_file: Option<PathBuf>,
) -> LaunchProposal {
    let runtime = match target.split(':').next().unwrap_or("") {
        "custom" | "rom" => emulator.to_ascii_lowercase(),
        name => name.to_ascii_lowercase(),
    };
    let runtime = if runtime == "dolphin-wii" || runtime == "dolphin-gc" {
        "dolphin".to_owned()
    } else if emulator.eq_ignore_ascii_case("WiiCompiled") {
        "wiicompiled".to_owned()
    } else {
        runtime
    };
    let mut result = LaunchProposal {
        state: "choose_program",
        executable: None,
        arguments: Vec::new(),
        working_directory: None,
        candidates: Vec::new(),
    };
    if config.apply_windows_discovery_context(&mut scan).is_err() {
        return result;
    }
    if runtime=="quiver" {
        let observed=game_file.clone().or_else(||crate::rom_library::discover(scan.clone(),config,&[]).into_iter().find(|g|g.id==target).map(|g|g.rom_path));
        if let Some(observed)=observed {
            let chosen=program.clone().or_else(||file(&observed).then(||observed.clone()));
            if let Some(chosen)=chosen {
                let expected=path_key(&observed);let actual=path_key(&chosen);
                let within=checked_metadata(&observed).ok().flatten().is_some_and(|m|if m.is_dir(){actual.len()>expected.len() && actual.starts_with(&expected)}else{actual==expected});
                if within && crate::quiver::launch_program(&chosen){result.state="ready";result.working_directory=chosen.parent().map(Path::to_owned);result.executable=Some(chosen);}
            }
            return result;
        }
    }
    let explicit_program = program.is_some();
    let mut programs = if let Some(path) = program {
        unique([path])
    } else if runtime == "wiicompiled" && target == "dolphin:retrorewind" {
        // Process watches can include launchers or another installation.
        // Only the mod installation owning this save can supply an automatic command.
        let games = retro_programs(&scan, save_path);
        if games.is_empty() {
            return result;
        }
        games
    } else {
        unique(
            config
                .process_bindings()
                .ok()
                .and_then(|mut map| map.remove(target))
                .unwrap_or_default()
                .into_iter()
                .map(PathBuf::from),
        )
    };
    if programs.is_empty() && !explicit_program {
        programs = unique(
            scan.locations
                .executables
                .get(&runtime)
                .cloned()
                .unwrap_or_default(),
        );
    }
    if programs.is_empty() && !explicit_program {
        let bindings = if runtime == "dolphin" {
            config.operation_process_bindings()
        } else {
            config.process_bindings()
        };
        programs = unique(
            bindings
                .unwrap_or_default()
                .into_iter()
                .filter(|(id, _)| {
                    let adapter = id.split(':').next().unwrap_or("");
                    adapter == runtime
                        || runtime == "dolphin" && matches!(adapter, "dolphin-wii" | "dolphin-gc")
                })
                .flat_map(|(_, paths)| paths.into_iter().map(PathBuf::from))
                // Reuse the emulator, never a different game's launcher wrapper.
                .filter(|path| {
                    runtime != "dolphin"
                        || path.file_name()
                            .and_then(|name| name.to_str())
                            .and_then(crate::location_search::adapter_for_executable) == Some("dolphin")
                }),
        );
    }
    if programs.is_empty() && !explicit_program {
        programs = unique(
            crate::load_location_catalog(
                &scan
                    .locations
                    .local
                    .join("Saveborne/cache/installations-v1.json"),
            )
            .unwrap_or_default()
            .into_iter()
            .filter(|entry| entry.adapter == runtime)
            .map(|entry| entry.executable),
        );
    }
    if programs.is_empty() && !explicit_program {
        programs = portable_programs(&scan.locations.documents, &runtime);
    }
    if programs.len() > 1 {
        let expected = format!("{runtime}.exe");
        let exact = programs
            .iter()
            .filter(|path| {
                path.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(&expected))
            })
            .cloned()
            .collect::<Vec<_>>();
        if exact.len() == 1 {
            programs = exact;
        }
    }
    if programs.len() != 1 {
        result.candidates = programs;
        return result;
    }
    let executable = programs.remove(0);
    result.executable = Some(executable.clone());
    result.working_directory = executable.parent().map(Path::to_owned);
    if runtime == "wiicompiled" && target == "dolphin:retrorewind"
        && executable.file_name().is_some_and(|s| s.eq_ignore_ascii_case("WiiCompiled-Setup.exe"))
    {
        // Only the setup tool belonging to this mod install gets its launch switch.
        // An arbitrary installer is never proposed as a standalone game.
        let games = retro_programs(&scan, save_path);
        if let [game] = games.as_slice() {
            if game.parent().and_then(Path::parent).map(path_key) == executable.parent().map(path_key) {
                result.arguments.push("--launch-retro".into());
                result.state = "ready";
                return result;
            }
        }
        result.state = "choose_launch";
        return result;
    }
    if (runtime.starts_with("quiver") || runtime == "wiicompiled" || runtime == "twilitrealm")
        && !executable
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .contains("wheelwizard")
    {
        result.state = "ready";
        return result;
    }
    let switch = matches!(
        runtime.as_str(),
        "lichii" | "eden" | "yuzu" | "suyu" | "sudachi" | "citron" | "torzu" | "ryujinx"
    );
    let cemu = runtime == "cemu";
    let dolphin = runtime == "dolphin";
    if !switch && !cemu && !dolphin {
        result.state = "choose_launch";
        return result;
    }
    let arguments = |path: &Path| {
        let path = path.to_string_lossy().into_owned();
        if runtime == "ryujinx" {
            vec!["-f".into(), path]
        } else if dolphin {
            vec!["-b".into(), "-e".into(), path]
        } else {
            vec!["-f".into(), "-g".into(), path]
        }
    };
    let extensions: &[&str] = if runtime == "ryujinx" {
        &["nsp", "pfs0", "xci", "nca", "nro", "nso"]
    } else if switch {
        &["nsp", "xci", "nup", "nro", "nca"]
    } else if cemu {
        &["wua", "wud", "wux", "rpx"]
    } else {
        &["iso", "gcm", "rvz", "wbfs", "wia", "dol", "elf"]
    };
    let eligible = |path: &Path| {
        file(path)
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| extensions.iter().any(|e| s.eq_ignore_ascii_case(e)))
    };
    let id = if !title_id.is_empty() {
        title_id
    } else {
        target.split(':').next_back().unwrap_or("")
    };
    let mut metadata=identity::Reader::new();
    let installed_disc = if dolphin && target.strip_prefix("dolphin-wii:").is_some_and(|t| t.eq_ignore_ascii_case(id)) {
        crate::wii_metadata::installed_disc(save_path, target)
    } else { None };
    if let Some(path) = game_file {
        let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let foreign_id = id.len() == 16
            && name
                .split(|c: char| !c.is_ascii_hexdigit())
                .any(|part| part.len() == 16 && !part.eq_ignore_ascii_case(id));
        let compatible=if cemu || dolphin {metadata.identity(&path,cemu).is_ok_and(|known|match known {
            Some(known) => metadata.matches_disc(&path, &known, id, installed_disc.as_deref()),
            // A user-selected format without a public header can still be
            // registered explicitly, as in the existing manual setup flow.
            None => true,
        })}else{true};
        if eligible(&path) && !foreign_id && compatible {
            result.arguments = arguments(&path);
            result.state = "ready";
        } else {
            result.state = "choose_game";
        }
        return result;
    }
    if !(id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
        || dolphin && id.len() == 6 && id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        result.state = "choose_game";
        return result;
    }
    let mut profiles = vec![
        scan.locations.roaming.join(&runtime),
        scan.locations.local.join(&runtime),
    ];
    if cemu{profiles.extend([scan.locations.roaming.join("Cemu"),scan.locations.local.join("Cemu")]);}
    if dolphin{profiles.extend([scan.locations.roaming.join("Dolphin Emulator"),scan.locations.documents.join("Dolphin Emulator")]);}
    if runtime == "ryujinx" { profiles.extend([
        scan.locations.roaming.join("Ryujinx"), scan.locations.local.join("Ryujinx")]); }
    if let Some(parent) = executable.parent() {
        profiles.extend([parent.to_owned(), parent.join("user")]);
        if runtime == "ryujinx" { profiles.push(parent.join("portable")); }
    }
    profiles.extend(
        scan.locations
            .selected
            .get(&runtime)
            .cloned()
            .unwrap_or_default(),
    );
    if let Some(nand) = save_path.ancestors().find(|p| {
        p.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("nand"))
    }) {
        if let Some(parent) = nand.parent() {
            profiles.push(parent.into());
        }
    }
    let mut roots = BTreeMap::new();
    let mut matches = BTreeMap::new();
    let mut complete = true;
    let profiles=profiles.into_iter().map(|path|(path_key(&path),path)).collect::<BTreeMap<_,_>>();
    for profile in profiles.into_values() {
        if runtime == "ryujinx" {
            match ryujinx_roots(&profile) {
                Ok(paths) => for path in paths { roots.entry(path_key(&path)).or_insert((path, true)); },
                Err(_) => complete = false,
            }
        } else if switch {
            if let Ok(Some(text)) =
                crate::emulator_settings::read_text(&profile.join("config/qt-config.ini"))
            {
                for (path, deep) in qt_roots(&text) {
                    roots.entry(path_key(&path)).or_insert((path, deep));
                }
            }
        } else if cemu {
            match metadata.cemu_library(&profile,executable.parent().unwrap_or(&profile),id){
                Ok((games,libraries))=>{for path in games{if eligible(&path){matches.entry(path_key(&path)).or_insert(path);}}for path in libraries{roots.entry(path_key(&path)).or_insert((path,true));}},
                Err(())=>complete=false,
            }
        } else {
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
                        .and_then(|s| decode_path(&s))
                        {
                            roots.entry(path_key(&path)).or_insert((path, true));
                        }
                    }
                }
            }
        }
    }
    let mut pending = roots
        .into_values()
        .map(|(p, deep)| (p, if deep { 4 } else { 0 }, deep))
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let mut remaining = 10000usize;
    while let Some((directory, depth, deep)) = pending.pop() {
        if !seen.insert(path_key(&directory)) {
            continue;
        }
        if checked_local_path(&directory).is_err() {
            complete = false;
            continue;
        }
        let entries = match std::fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        for entry in entries {
            if remaining == 0 {
                complete = false;
                break;
            }
            remaining -= 1;
            let Ok(entry) = entry else {
                complete = false;
                continue;
            };
            let path = entry.path();
            let Ok(Some(meta)) = checked_metadata(&path) else {
                complete = false;
                continue;
            };
            if meta.is_dir() && depth > 0 {
                pending.push((path, depth - 1, deep));
            } else if meta.is_dir() && deep {
                complete = false;
            } else if meta.is_file() && eligible(&path) {
                let matched=if cemu || dolphin{match metadata.identity(&path,cemu){Ok(Some(known))=>metadata.matches_disc(&path,&known,id,installed_disc.as_deref()),Ok(None)=>installed_disc.is_none() && same_id(&entry.file_name().to_string_lossy(),id),Err(())=>{complete=false;false}}}else{same_id(&entry.file_name().to_string_lossy(),id)};
                if matched{matches.entry(path_key(&path)).or_insert(path);}
            }
        }
        if remaining == 0 {
            break;
        }
    }
    result.candidates = matches.into_values().take(32).collect();
    result.state = if complete && result.candidates.len() == 1 {
        result.arguments = arguments(&result.candidates[0]);
        "ready"
    } else if result.candidates.len() > 1 {
        "choose_version"
    } else {
        "choose_game"
    };
    result
}
fn check_cemu_repair_sessions(phases: impl Iterator<Item = crate::GamePhase>) -> Result<(), crate::LaunchExecutionError> {
    use crate::{ConfigurationError, GamePhase, LaunchExecutionError as E};
    // A retained upload pins the old command even after its worker exits.
    // Prefer a live launch guard if both kinds of record are present.
    let mut pending = false;
    for phase in phases {
        match phase {
            GamePhase::BeforePlay | GamePhase::LaunchReady | GamePhase::Launching |
            GamePhase::Playing | GamePhase::WaitingForStableSaves => return Err(ConfigurationError::Busy.into()),
            GamePhase::PendingSync | GamePhase::Syncing => pending = true,
            _ => {}
        }
    }
    if pending { return Err(E::GameFileRepairPendingSync); }
    Ok(())
}

/// Native hosts call this under exclusive launch admission, before creating a
/// session or contacting cloud storage. Only an absent, explicit Cemu -g file
/// can be replaced, using one complete exact-title proposal. Other flags stay.
pub(crate) fn repair_missing_cemu_game(
    config:&mut SaveborneConfiguration,binding_id:&str,scan:&WindowsScanRequest,
    cancel:&std::sync::atomic::AtomicBool,
)->Result<bool,crate::LaunchExecutionError>{
    use crate::{ConfigurationError,LaunchBindingSpec,LaunchExecutionError as E};
    let cancelled=||cancel.load(std::sync::atomic::Ordering::Relaxed);
    if cancelled(){return Err(E::Cancelled);}
    let Some(binding)=config.launch_binding(binding_id)? else{return Ok(false);};
    let [target]=binding.target_ids() else{return Ok(false);};
    let Some(title)=target.strip_prefix("cemu:").filter(|id|id.len()==16 && id.bytes().all(|c|c.is_ascii_hexdigit())) else{return Ok(false);};
    if !binding.enabled(){return Ok(false);}
    let(program,arguments,directory)=binding.command();
    let slots=arguments.iter().enumerate().filter(|(_,arg)|arg.as_str()=="-g").map(|(index,_)|index+1).collect::<Vec<_>>();
    if slots.is_empty(){return Ok(false);}
    if slots.len()!=1 || slots[0]>=arguments.len() || arguments[slots[0]].is_empty(){return Err(E::GameFileUnavailable);}
    let previous=Path::new(&arguments[slots[0]]);
    if !previous.is_absolute() && !previous.extension().and_then(|value|value.to_str()).is_some_and(|ext|["wua","wud","wux","rpx"].iter().any(|known|ext.eq_ignore_ascii_case(known))){return Ok(false);}
    let previous=if previous.is_absolute(){previous.to_owned()}else{Path::new(directory).join(previous)};
    checked_local_path(&previous).map_err(|_|ConfigurationError::UnsafePath)?;
    match checked_metadata(&previous).map_err(|_|ConfigurationError::UnsafePath)?{
        Some(metadata) if metadata.is_file()=>return Ok(false),
        Some(_)=>return Err(E::GameFileUnavailable),
        None=>{},
    }
    check_cemu_repair_sessions(config.game_sessions_live()?.iter()
        .filter(|r| r.binding_id() == binding.id()).map(|r| r.phase()))?;
    // Cemu resolution uses configured game libraries and public title metadata;
    // it does not need, infer or change a save destination.
    let proposal=resolve(config,target,title,"Cemu",Path::new(""),scan.clone(),Some(PathBuf::from(program)),None);
    if cancelled(){return Err(E::Cancelled);}
    if proposal.state!="ready" || proposal.candidates.len()!=1 || proposal.executable.as_deref().map(path_key)!=Some(path_key(Path::new(program))){return Err(E::GameFileUnavailable);}
    let mut next_arguments=arguments.to_vec();next_arguments[slots[0]]=proposal.candidates[0].to_str().ok_or(ConfigurationError::UnsafePath)?.into();
    let next=LaunchBindingSpec{name:binding.name().into(),executable:program.into(),arguments:next_arguments,working_directory:directory.into(),targets:binding.target_ids().to_vec(),destination:binding.destination().cloned(),offline_policy:binding.offline_policy(),tracking:binding.tracking(),enabled:binding.enabled()};
    let fingerprint=binding.fingerprint().map_err(|_|ConfigurationError::InvalidConfiguration)?;
    config.replace_launch_binding(binding.id(),&fingerprint,next)?;
    config.set_launch_receive_before_play(binding.id(),binding.receive_before_play())?;
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    mod metadata;
    const OOT: &str = "0400486024DEC000";
    struct Fixture {
        root: PathBuf,
        config: SaveborneConfiguration,
        scan: WindowsScanRequest,
        exe: PathBuf,
        roms: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let mut random = [0u8; 16];
            getrandom::getrandom(&mut random).unwrap();
            let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
            let root = std::env::temp_dir().join(format!("saveborne-launch-resolve-{id}"));
            let exe = root.join("portable/lichii.exe");
            let roms = root.join("games");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::create_dir_all(&roms).unwrap();
            fs::write(&exe, b"synthetic program, never executed").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let mut config = SaveborneConfiguration::fresh().unwrap();
            config
                .set_process_binding(
                    &format!("lichii:{OOT}"),
                    vec![exe.to_string_lossy().into_owned()],
                )
                .unwrap();
            let scan=serde_json::from_value(serde_json::json!({"locations":{"documents":root.join("documents"),"roaming":root.join("roaming"),"local":root.join("local")}})).unwrap();
            let f = Self {
                root,
                config,
                scan,
                exe,
                roms,
            };
            f.roots(&[(&f.roms, false)]);
            f
        }
        fn roots(&self, roots: &[(&Path, bool)]) {
            let folder = self.root.join("roaming/lichii/config");
            fs::create_dir_all(&folder).unwrap();
            let mut ini = String::from("[Paths]\n");
            for (i, (path, deep)) in roots.iter().enumerate() {
                ini += &format!(
                    "gamedirs\\{}\\path={}\ngamedirs\\{}\\deep_scan={}\n",
                    i + 1,
                    path.to_string_lossy().replace('\\', "/"),
                    i + 1,
                    deep
                );
            }
            fs::write(folder.join("qt-config.ini"), ini).unwrap();
        }
        fn game(&self, name: &str) -> PathBuf {
            let path = self.roms.join(name);
            fs::write(&path, b"synthetic placeholder; contents not read").unwrap();
            path
        }
        fn resolve(&self, id: &str) -> LaunchProposal {
            resolve(
                &self.config,
                &format!("lichii:{OOT}"),
                id,
                "Lichii",
                &self.root.join("save"),
                self.scan.clone(),
                None,
                None,
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let canonical = fs::canonicalize(&self.root).unwrap();
            assert_eq!(
                canonical.parent().unwrap(),
                fs::canonicalize(std::env::temp_dir()).unwrap()
            );
            assert!(
                self.root
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("saveborne-launch-resolve-")
            );
            fs::remove_dir_all(&self.root).unwrap();
        }
    }
    #[test]
    fn exact_game_id_ignores_update_dlc_and_private_key_files() {
        let f = Fixture::new();
        let game = f.game("Mario Kart [0100152000022000][v0].nsp");
        f.game("Mario Kart [0100152000022800].nsp");
        f.game("DLC [0100152000023001].nsp");
        f.game("[0100152000022000].keys");
        let before = f.config.source_policy_fingerprint().unwrap();
        let proposal = f.resolve("0100152000022000");
        assert_eq!(proposal.state, "ready");
        assert_eq!(&proposal.arguments[..2], &["-f", "-g"]);
        assert_eq!(path_key(Path::new(&proposal.arguments[2])), path_key(&game));
        assert_eq!(f.config.source_policy_fingerprint().unwrap(), before);
    }
    #[test]
    fn portable_config_and_repeated_roots_deduplicate() {
        let f = Fixture::new();
        let source = f.root.join("roaming/lichii/config/qt-config.ini");
        let portable = f.exe.parent().unwrap().join("user/config");
        fs::create_dir_all(&portable).unwrap();
        fs::rename(source, portable.join("qt-config.ini")).unwrap();
        let game = f.game(&format!("Zelda [{OOT}].nup"));
        let mut scan = f.scan.clone();
        scan.locations
            .selected
            .insert("lichii".into(), vec![f.exe.parent().unwrap().join("user")]);
        let proposal = resolve(
            &f.config,
            &format!("lichii:{OOT}"),
            OOT,
            "Lichii",
            &f.root,
            scan,
            None,
            None,
        );
        assert_eq!(proposal.state, "ready");
        assert_eq!(proposal.candidates, vec![game]);
    }
    #[test]
    fn multiple_versions_require_choice_and_foreign_update_is_rejected() {
        let f = Fixture::new();
        f.game(&format!("Zelda [{OOT}][v0].nup"));
        let chosen = f.game(&format!("Zelda [{OOT}][v1].nup"));
        assert_eq!(f.resolve(OOT).state, "choose_version");
        let proposal = resolve(
            &f.config,
            &format!("lichii:{OOT}"),
            OOT,
            "Lichii",
            &f.root,
            f.scan.clone(),
            None,
            Some(chosen.clone()),
        );
        assert_eq!(proposal.state, "ready");
        assert_eq!(proposal.arguments.last().unwrap(), chosen.to_str().unwrap());
        let wrong = f.game("Wrong [0100152000022000].nsp");
        assert_eq!(
            resolve(
                &f.config,
                &format!("lichii:{OOT}"),
                OOT,
                "Lichii",
                &f.root,
                f.scan.clone(),
                None,
                Some(wrong)
            )
            .state,
            "choose_game"
        );
    }
    #[test]
    fn incomplete_scan_and_missing_identity_cannot_auto_accept() {
        let f = Fixture::new();
        f.game(&format!("Zelda [{OOT}].nup"));
        f.roots(&[(&f.roms, false), (&f.root.join("missing"), false)]);
        assert_eq!(f.resolve(OOT).state, "choose_game");
        assert_eq!(f.resolve("not-a-title-id").state, "choose_game");
    }
    #[test]
    fn redirected_game_roots_are_not_followed() {
        let f = Fixture::new();
        f.game(&format!("Zelda [{OOT}].nup"));
        let link = f.root.join("redirect");
        #[cfg(windows)]
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&f.roms)
                .output()
                .unwrap()
                .status
                .success()
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(&f.roms, &link).unwrap();
        f.roots(&[(&link, false)]);
        assert_eq!(f.resolve(OOT).state, "choose_game");
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
    }
    #[test]
    fn protected_resolution_is_read_only() {
        let f = Fixture::new();
        f.game(&format!("Zelda [{OOT}].nup"));
        let parent = f.root.join("profile");
        fs::create_dir(&parent).unwrap();
        let store = crate::ConfigurationStore::open(&parent).unwrap();
        let key = &[b'7'; 64];
        store.save(&f.config, key, None).unwrap();
        let (_, before) = store.load(key).unwrap().unwrap();
        let result = crate::launch_settings::edit(
            &parent,
            key,
            crate::launch_settings::Request::Resolve {
                target_id: format!("lichii:{OOT}"),
                title_id: OOT.into(),
                emulator: "Lichii".into(),
                save_path: f.root.join("save"),
                scan: f.scan.clone(),
                program: None,
                game_file: None,
            },
            65536,
        )
        .unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&String::from_utf16(&result[..result.len() - 1]).unwrap())
                .unwrap();
        assert_eq!(json["proposal"]["state"], "ready");
        let (_, after) = store.load(key).unwrap().unwrap();
        assert_eq!(before.sequence, after.sequence);
    }
    #[test]
    fn unrelated_setup_cannot_invalidate_an_active_sessions_source_policy() {
        use crate::{
            ConfigurationStore, LaunchBindingSpec, LaunchTracking, OfflinePlayPolicy,
            SyncDestination,
        };
        let mut f = Fixture::new();
        f.config.record_recovery_key_export().unwrap();
        let route = f
            .config
            .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
            .unwrap();
        let binding = f
            .config
            .register_launch_binding(LaunchBindingSpec {
                name: "Active fixture".into(),
                executable: f.exe.to_string_lossy().into(),
                arguments: vec![],
                working_directory: f.exe.parent().unwrap().to_string_lossy().into(),
                targets: vec!["dolphin:fixture".into()],
                destination: Some(SyncDestination::Cloud {
                    route_id: route.id().into(),
                }),
                offline_policy: OfflinePlayPolicy::Hold,
                tracking: LaunchTracking::OwnedProcessTree,
                enabled: true,
            })
            .unwrap();
        let active = f.config.prepare_launch_session(binding.id()).unwrap();
        let parent = f.root.join("profile");
        fs::create_dir(&parent).unwrap();
        let store = ConfigurationStore::open(&parent).unwrap();
        let key = &[b'8'; 64];
        store.save(&f.config, key, None).unwrap();
        let policy = f.config.source_policy_fingerprint().unwrap();
        let request = |target: String| crate::launch_settings::Request::Save {
            target_id: target,
            expected_binding: None,
            expected_fingerprint: None,
            expected_policy: policy.clone(),
            name: "New fixture".into(),
            executable: f.exe.to_string_lossy().into(),
            arguments: vec![
                "-f".into(),
                "-g".into(),
                "explicit synthetic argument".into(),
            ],
            working_directory: f.exe.parent().unwrap().to_string_lossy().into(),
            route_id: route.id().into(),
            allow_offline: false,
            receive_before_play: true,
            hold_sessions: Vec::new(),
            rom:None,
        };
        let (_, before) = store.load(key).unwrap().unwrap();
        crate::launch_settings::edit(&parent, key, request("lichii:new-writer".into()), 65536).unwrap();
        let (config, after) = store.load(key).unwrap().unwrap();
        assert_eq!(before.sequence+1, after.sequence);
        assert_eq!(config.source_policy_fingerprint().unwrap(), policy);
        assert_eq!(config.operation_process_bindings().unwrap()["lichii:new-writer"],vec![f.exe.to_string_lossy().into_owned()]);
        crate::launch_settings::edit(&parent, key, request(format!("lichii:{OOT}")), 65536)
            .unwrap();
        let (config, _) = store.load(key).unwrap().unwrap();
        assert_eq!(config.source_policy_fingerprint().unwrap(), policy);
        let sessions = config.game_sessions_live().unwrap();
        let retained = sessions.get(active.id()).unwrap();
        assert_eq!(retained.phase(), crate::GamePhase::BeforePlay);
        assert_eq!(retained.source_policy_fingerprint(), Some(policy.as_str()));
    }
    #[test]
    fn portable_executable_is_found_without_a_saved_binding_but_copies_require_choice() {
        let mut f = Fixture::new();
        f.config = SaveborneConfiguration::fresh().unwrap();
        let package = f.scan.locations.documents.join("arbitrary-portable-folder");
        fs::create_dir_all(&package).unwrap();
        fs::copy(&f.exe, package.join("lichii.exe")).unwrap();
        f.game(&format!("Zelda [{OOT}].nup"));
        assert_eq!(f.resolve(OOT).state, "ready");
        let other = f.scan.locations.documents.join("another-copy");
        fs::create_dir(&other).unwrap();
        fs::copy(&f.exe, other.join("lichii.exe")).unwrap();
        let proposal = f.resolve(OOT);
        assert_eq!(proposal.state, "choose_program");
        assert_eq!(proposal.candidates.len(), 2);
    }
    #[test]
    fn interrupted_capture_can_be_held_for_review_without_discarding_records_or_backups(){
        use crate::{LaunchBindingSpec,LaunchTracking,OfflinePlayPolicy,ConfigurationStore,SessionCheck,GamePhase};
        let mut f=Fixture::new();let binding=f.config.register_launch_binding(LaunchBindingSpec{name:"Interrupted fixture".into(),executable:f.exe.to_string_lossy().into(),arguments:vec![],working_directory:f.exe.parent().unwrap().to_string_lossy().into(),targets:vec![format!("lichii:{OOT}")],destination:None,offline_policy:OfflinePlayPolicy::AllowPlayAndQueue,tracking:LaunchTracking::OwnedProcessTree,enabled:true}).unwrap();
        let mut record=f.config.prepare_launch_session(binding.id()).unwrap();let mut records=f.config.game_sessions_live().unwrap();record.after_preplay(SessionCheck::DestinationUnavailable).unwrap();records.save(record.clone()).unwrap();record.launch_requested().unwrap();records.save(record.clone()).unwrap();record.game_started().unwrap();records.save(record.clone()).unwrap();record.game_tree_exited(0).unwrap();records.save(record.clone()).unwrap();f.config.set_game_sessions(&records).unwrap();
        let profile=f.root.join("profile");fs::create_dir(&profile).unwrap();let backup=profile.join("retained-fixture.enc");fs::write(&backup,b"synthetic existing backup, never decrypt or change").unwrap();let store=ConfigurationStore::open(&profile).unwrap();let key=&[b'9';64];store.save(&f.config,key,None).unwrap();let policy=f.config.source_policy_fingerprint().unwrap();
        let request=crate::launch_settings::Request::HoldPending{target_id:format!("lichii:{OOT}"),expected_binding:binding.id().into(),expected_fingerprint:binding.fingerprint().unwrap(),session_ids:vec![record.id().into()]};crate::launch_settings::edit(&profile,key,request,65536).unwrap();let(config,_)=store.load(key).unwrap().unwrap();let after=config.game_sessions_live().unwrap();let held=after.get(record.id()).unwrap();assert_eq!(held.phase(),GamePhase::ReviewRequired);assert_eq!(held.source_policy_fingerprint(),record.source_policy_fingerprint());assert_eq!(config.source_policy_fingerprint().unwrap(),policy);assert_eq!(fs::read(backup).unwrap(),b"synthetic existing backup, never decrypt or change");
    }
}
