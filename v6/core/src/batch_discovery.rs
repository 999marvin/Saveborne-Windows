use crate::discovery_fs::checked_metadata;
use crate::{AdapterConfig, InspectError, LibraryTarget, WindowsLocations};
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

#[cfg(test)]
mod manual_quiver_probe {
    use super::*;

    // Explicit, console-only diagnosis. It reads local discovery metadata and directory
    // existence, never the protected Saveborne profile or save-file contents.
    #[test]
    #[ignore = "requires explicit permission to inspect live Quiver metadata"]
    fn read_only_quiver_without_profile_backfill() {
        let locations: WindowsLocations = serde_json::from_str(
            &std::env::var("SAVEBORNE_QUIVER_READONLY_LOCATIONS")
                .expect("explicit native location input is required"),
        ).unwrap();
        let roots = crate::windows_save_roots(&locations).unwrap();
        let mut config = AdapterConfig::default();
        config.roots = roots.into_iter()
            .filter(|(key, _)| key == "quiver" || key.starts_with("quiver-"))
            .collect();
        println!("Recognized Quiver roots: {}", config.roots.iter().filter(|(key,_)|key.as_str()=="quiver" || key.as_str()=="quiver-auto").map(|(_,paths)|paths.len()).sum::<usize>());
        let rows = discover_resolved(
            WindowsScanRequest { locations, config: None, title_library: None, cemu_database: None },
            ResolvedWindowsRequest { config, custom: Vec::new(), show_system_titles: false },
        ).unwrap();
        let builtin = rows.iter().any(|row| row.id == "twilitrealm:zelda-tp");
        let expected = match std::env::var("SAVEBORNE_QUIVER_EXPECT_BUILTIN").as_deref() {
            Ok("present") => true,
            Ok("absent") => false,
            _ => panic!("explicit control expectation is required"),
        };
        assert_eq!(builtin, expected, "the compiled built-in control must match the experiment");
        let quiver = rows.iter().filter(|row| row.id.starts_with("quiver:")).collect::<Vec<_>>();
        println!("Built-in Twilight Princess entry: {builtin}; independent Quiver save targets: {}", quiver.len());
        for row in quiver {
            println!("Quiver result: {}", serde_json::json!({"id":row.id,"name":row.name,"emulator":row.emulator,"display_emulator":row.display_emulator,"kind":row.kind,"path":row.path}));
        }
    }
}

#[derive(Clone, serde::Deserialize)]
pub struct WindowsScanRequest {
    pub locations: WindowsLocations,
    #[serde(default)]
    pub config: Option<PathBuf>,
    #[serde(default)]
    pub title_library: Option<PathBuf>,
    #[serde(default)]
    pub cemu_database: Option<PathBuf>,
}

fn read_titles(path: Option<&Path>) -> Result<BTreeMap<String, String>, InspectError> {
    let Some(path) = path else {
        return Ok(BTreeMap::new());
    };
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|_| InspectError::FileAccess)?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::FileAccess)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(InspectError::InvalidConfig);
    }
    serde_json::from_slice(&bytes).map_err(|_| InspectError::InvalidConfig)
}

pub fn cemu_destination_safe(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return false;
    }
    let parts: Vec<_> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    let Some(index) = parts.iter().position(|part| part == "mlc01") else {
        return false;
    };
    let tail = &parts[index + 1..];
    tail.len() >= 5
        && tail[0] == "usr"
        && tail[1] == "save"
        && tail[2].len() == 8
        && tail[2].bytes().all(|byte| byte.is_ascii_hexdigit())
        && tail[3].len() == 8
        && tail[3].bytes().all(|byte| byte.is_ascii_hexdigit())
        && tail[4] == "user"
        && tail
            .iter()
            .all(|part| crate::payload::windows_component(part))
}

struct ResolvedWindowsRequest {
    config: AdapterConfig,
    custom: Vec<LibraryTarget>,
    show_system_titles: bool,
}
#[cfg(feature = "experimental-restore")]
pub(crate) fn recovery_sources(
    mut request: WindowsScanRequest,
    profile: &crate::SaveborneConfiguration,
    targets: &[crate::TargetPreview],
) -> Result<Vec<Option<crate::BackupSource>>, InspectError> {
    request.config = None;
    profile
        .apply_windows_discovery_context(&mut request)
        .map_err(|_| InspectError::InvalidConfig)?;
    let mut settings = profile
        .discovery_settings()
        .map_err(|_| InspectError::InvalidConfig)?;
    let spellings=project_cemu_ids(&mut settings,profile)?;
    let resolved = resolve_settings(&mut request, settings)?;
    let mut adapters = resolved.config.clone();
    let mut existing = discover_resolved(request, resolved)?;
    // Discovery intentionally includes old and imported NANDs. Never infer a
    // restore destination from scan order, particularly on a fresh handheld.
    for (prefix, user) in [("dolphin-wii:", "dolphin"), ("primehack:", "primehack")] {
        if targets.iter().any(|t| t.id.starts_with(prefix) && !adapters.overrides.contains_key(&t.id)) {
            let root = crate::save_locations::recovery_nand(&adapters, user);
            adapters.roots.insert(format!("{user}-nand"), root.into_iter().collect());
        }
    }
    for row in &mut existing{if let Some(preferred)=spellings.get(&row.id){row.id=preferred.clone();}}
    Ok(targets
        .iter()
        .map(|target| {
            if !profile.target_publication_enabled(&target.id) {
                return None;
            }
            if target.id=="saveborne-companion:dolphin:retrorewind:nand" && target.kind=="DIR" && target.emulator=="WiiCompiled" {
                let path=PathBuf::from(profile.path_override(&target.id)?);
                crate::discovery_fs::checked_local_path(&path).ok()?;
                return Some(crate::BackupSource{id:target.id.clone(),name:target.name.clone(),emulator:"WiiCompiled".into(),kind:"DIR".into(),path,enabled:true,rating_companion:None,paired_store:None});
            }
            let matches=existing.iter().filter(|row|row.id==target.id).collect::<Vec<_>>();
            if matches.len()>1{return None;}
            if (target.id.starts_with("dolphin-wii:") || target.id.starts_with("primehack:"))
                && !adapters.overrides.contains_key(&target.id)
            {
                let active = crate::target_from_adapter_id(&adapters, &target.id).ok()??;
                if matches.first().is_some_and(|row| {
                    crate::discovery_fs::path_key(&row.path) != crate::discovery_fs::path_key(&active.path)
                }) { return None; }
            }
            let local = matches.first().map(|row|(*row).clone())
                .or_else(|| {
                    if let Some(title) = target
                        .id
                        .strip_prefix("cemu:")
                        .filter(|s| s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        let roots = adapters.roots.get("cemu")?.iter().filter(|root| {
                            checked_metadata(&root.join("usr/save"))
                                .ok()
                                .flatten()
                                .is_some_and(|m| m.is_dir())
                        }).collect::<Vec<_>>();
                        if roots.len()!=1{return None;}
                        let root=roots[0];
                        let path = root
                            .join("usr/save")
                            .join(title[..8].to_ascii_lowercase())
                            .join(title[8..].to_ascii_lowercase())
                            .join("user");
                        return Some(LibraryTarget {
                            display_emulator: None,
                            id: target.id.clone(),
                            title_id: title.into(),
                            name: target.name.clone(),
                            emulator: "Cemu".into(),
                            kind: "DIR".into(),
                            path: adapters.overrides.get(&target.id).cloned().unwrap_or(path),
                            enabled: adapters.enabled.get(&target.id).copied().unwrap_or(true),
                            review: String::new(),
                            game: None,
                        });
                    }
                    crate::target_from_adapter_id(&adapters, &target.id)
                        .ok()
                        .flatten()
                })?;
            if !local.enabled
                || local.kind != target.kind
                || crate::discovery_fs::checked_local_path(&local.path).is_err()
            {
                return None;
            }
            Some(crate::BackupSource {
                id: local.id,
                name: local.name,
                emulator: local.emulator,
                kind: local.kind,
                path: local.path,
                enabled: true,
                rating_companion: None,
                paired_store: None,
            })
        })
        .collect())
}

fn resolve_request(
    request: &mut WindowsScanRequest,
) -> Result<ResolvedWindowsRequest, InspectError> {
    let settings = crate::restore_plan::discovery_settings(request.config.as_deref())?;
    resolve_settings(request, settings)
}
fn resolve_settings(
    request: &mut WindowsScanRequest,
    settings: crate::restore_plan::DiscoverySettings,
) -> Result<ResolvedWindowsRequest, InspectError> {
    for (key, paths) in settings.roots {
        request
            .locations
            .selected
            .entry(key)
            .or_default()
            .extend(paths);
    }
    let roots = crate::windows_save_roots(&request.locations)?;
    let config = AdapterConfig {
        roots,
        enabled: settings.enabled,
        overrides: settings.overrides,
        titles: read_titles(request.title_library.as_deref())?,
    };
    Ok(ResolvedWindowsRequest {
        config,
        custom: settings.custom,
        show_system_titles: settings.show_cemu_system_titles,
    })
}

pub fn discover_windows_retro_rewind_files(
    mut request: WindowsScanRequest,
) -> Result<Vec<crate::RetroRewindFile>, InspectError> {
    crate::discover_retro_rewind_files(&resolve_request(&mut request)?.config)
}

/// Windows shell acquisition is a host responsibility. All scanning stays shared.
pub fn discover_windows(
    mut request: WindowsScanRequest,
) -> Result<Vec<LibraryTarget>, InspectError> {
    let resolved = resolve_request(&mut request)?;
    discover_resolved(request, resolved)
}
fn project_cemu_ids(settings:&mut crate::restore_plan::DiscoverySettings,profile:&crate::SaveborneConfiguration)->Result<BTreeMap<String,String>,InspectError>{
    let spellings=profile.cemu_id_spellings().map_err(|_|InspectError::InvalidConfig)?;
    for canonical in spellings.keys(){
        let flags=settings.enabled.iter().filter(|(id,_)|id.starts_with("cemu:") && id.eq_ignore_ascii_case(canonical)).map(|(_,value)|*value).collect::<Vec<_>>();
        if !flags.is_empty(){settings.enabled.insert(canonical.clone(),flags.into_iter().all(|value|value));}
        let paths=settings.overrides.iter().filter(|(id,_)|id.starts_with("cemu:") && id.eq_ignore_ascii_case(canonical)).map(|(_,path)|path.clone()).collect::<Vec<_>>();
        if let Some(first)=paths.first(){if paths.iter().any(|other|first!=other){return Err(InspectError::InvalidConfig);}settings.overrides.insert(canonical.clone(),first.clone());}
    }Ok(spellings)
}
pub(crate) fn discover_windows_profile(
    mut request: WindowsScanRequest,
    profile: &crate::SaveborneConfiguration,
) -> Result<Vec<LibraryTarget>, InspectError> {
    request.config = None;
    profile
        .apply_windows_discovery_context(&mut request)
        .map_err(|_| InspectError::InvalidConfig)?;
    let mut settings = profile
        .discovery_settings()
        .map_err(|_| InspectError::InvalidConfig)?;
    let spellings=project_cemu_ids(&mut settings,profile)?;
    let resolved = resolve_settings(&mut request, settings)?;
    let mut targets = discover_resolved(request, resolved)?;
    for target in &mut targets {
        if let Some(preferred)=spellings.get(&target.id){target.id=preferred.clone();}
        if let Some(name) = profile.target_display_name(&target.id) {
            target.name = name.into();
        }
    }
    Ok(targets)
}
fn discover_resolved(
    request: WindowsScanRequest,
    resolved: ResolvedWindowsRequest,
) -> Result<Vec<LibraryTarget>, InspectError> {
    let ResolvedWindowsRequest {
        config,
        custom,
        show_system_titles,
    } = resolved;
    let mut targets = Vec::new();
    for root in config.roots.get("cemu").into_iter().flatten() {
        if !checked_metadata(&root.join("usr/save"))?.is_some_and(|metadata| metadata.is_dir()) {
            continue;
        }
        let mut cemu = crate::discover_cemu_with_options(
            root,
            request.cemu_database.as_deref(),
            show_system_titles,
        )?;
        for target in &mut cemu {
            target.enabled = config.enabled.get(&target.id).copied().unwrap_or(true);
            if let Some(path) = config.overrides.get(&target.id) {
                target.game = None;
                if cemu_destination_safe(path) {
                    target.path = path.clone();
                }
                target.review = "Override needs review".into();
            }
        }
        targets.extend(cemu);
        break;
    }
    for (id, emulator, name, kind, default_path) in [
        (
            "twilitrealm:zelda-tp",
            "TwilitRealm",
            "The Legend of Zelda: Twilight Princess",
            "FILE",
            request
                .locations
                .roaming
                .join("TwilitRealm/Dusklight/EUR/Card A/01-GZ2P-gczelda2.gci"),
        ),
        (
            "dolphin:retrorewind",
            "Dolphin",
            "Mario Kart Wii — RetroRewind",
            "DIR",
            crate::choose_retro_rewind_save(&config, false)?.unwrap_or_default(),
        ),
    ] {
        let path = config.overrides.get(id).cloned().unwrap_or(default_path);
        if path.as_os_str().is_empty() || checked_metadata(&path)?.is_none() {
            continue;
        }
        targets.push(LibraryTarget {
            display_emulator: None,
            game: None,
            id: id.into(),
            title_id: String::new(),
            emulator: if id == "dolphin:retrorewind" {
                crate::save_locations::retro_rewind_runtime(&config, &path).into()
            } else {
                emulator.into()
            },
            name: name.into(),
            path,
            kind: kind.into(),
            enabled: config.enabled.get(id).copied().unwrap_or(true),
            review: "Known save target".into(),
        });
    }
    let custom_paths=custom.iter().map(|row|crate::discovery_fs::path_key(&row.path)).collect::<HashSet<_>>();
    // Explicit protected declarations retain their selected runtime and paths.
    // A generic built-in storage-format row must not shadow that same identity.
    targets.retain(|row| !custom.iter().any(|entry| entry.id == row.id));
    targets.extend(custom);
    targets.extend(crate::discover_adapters(&config)?.into_iter().filter(|row|!row.id.starts_with("lichii:") || row.id=="lichii:user-save-store" || !custom_paths.contains(&crate::discovery_fs::path_key(&row.path))));
    let mut quiver = Vec::new();
    for root in config.roots.get("quiver").into_iter().flatten() {
        crate::quiver::merge_targets(&mut quiver, crate::discover_quiver(root, &config)?);
    }
    for root in config.roots.get("quiver-auto").into_iter().flatten() {
        if let Ok(rows) = crate::discover_quiver(root, &config) {
            crate::quiver::merge_targets(&mut quiver, rows);
        }
    }
    targets.extend(quiver);
    let mut seen = HashSet::new();
    targets.retain(|target| seen.insert(target.id.clone()));
    targets.sort_by_key(|target| {
        (
            target.emulator.to_lowercase(),
            target.name.to_lowercase(),
            target.id.clone(),
        )
    });
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn lichii_title_discovery_retains_custom_identity_at_the_same_exact_location(){
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root=std::env::temp_dir().join(format!("saveborne-lichii-batch-{}-{nonce}",std::process::id()));
        let save=root.join("roaming/lichii/nand/user/save/0000000000000000").join("1".repeat(32));let oot=save.join("0400486024DEC000");
        fs::create_dir_all(&oot).unwrap();fs::create_dir_all(save.join("0100152000022000")).unwrap();let config=root.join("fixture.json");
        fs::write(&config,serde_json::to_vec(&serde_json::json!({"config_version":4,"custom_targets":[{"id":"custom:existing-oot","name":"My Ocarina","emulator":"Lichii","kind":"DIR","path":oot,"title_id":"0400486024DEC000"}]})).unwrap()).unwrap();
        let request=serde_json::from_value(serde_json::json!({"config":config,"locations":{"documents":root.join("documents"),"roaming":root.join("roaming"),"local":root.join("local")}})).unwrap();let rows=discover_windows(request).unwrap();
        assert_eq!(rows.iter().filter(|r|r.id=="lichii:0100152000022000").count(),1);assert!(!rows.iter().any(|r|r.id=="lichii:0400486024DEC000"));
        assert_eq!(rows.iter().filter(|r|r.id=="custom:existing-oot" && r.name=="My Ocarina").count(),1);fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn batches_legacy_settings_custom_targets_and_conservative_adapters() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-batch-{}-{unique}", std::process::id()));
        for directory in [
            "mlc01/usr/save/00050000/11111111/user",
            "mlc01/usr/save/00050010/22222222/user",
            "mgba",
            "Quiver/Apps/Port/saves",
            "roaming/TwilitRealm/Dusklight/EUR/Card A",
        ] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        fs::write(root.join("mgba/Game.sav"), b"fixture-save").unwrap();
        fs::write(root.join("xbox_hdd.qcow2"), b"fixture-container").unwrap();
        fs::write(
            root.join("roaming/TwilitRealm/Dusklight/EUR/Card A/01-GZ2P-gczelda2.gci"),
            b"fixture-save",
        )
        .unwrap();
        let config_path = root.join("config.json");
        let selected_save = root.join("selected.sav");
        fs::write(&config_path, serde_json::to_vec(&serde_json::json!({
            "config_version":5,
            "cloud":{"recovery_key":"never-in-batch-results"},
            "cemu":{"mlc_path":root.join("mlc01"),"show_system_titles":true},
            "paths":{"quiver_root":root.join("Quiver")},
            "enabled_targets":{"mgba:Game.sav":false},
            "path_overrides":{"mgba:Game.sav":selected_save},
            "custom_targets":[{"id":"custom:fixture","name":"Custom fixture","emulator":"Other engine","kind":"FILE","path":root.join("custom.sav"),"title_id":"custom-title"}]
        })).unwrap()).unwrap();
        let request = serde_json::json!({
            "locations":{
                "documents":root.join("documents"),"roaming":root.join("roaming"),"local":root.join("local"),
                "selected":{"mgba":[root.join("mgba")],"xemu-hdd":[root.join("xbox_hdd.qcow2")]},
                "dolphin_executables":[]
            },
            "config":config_path
        });
        let rows = discover_windows(serde_json::from_value(request.clone()).unwrap()).unwrap();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows.iter().filter(|row| row.emulator == "Cemu").count(), 2);
        let mgba = rows.iter().find(|row| row.id == "mgba:Game.sav").unwrap();
        assert!(!mgba.enabled);
        assert_eq!(mgba.path, selected_save);
        assert!(
            !rows
                .iter()
                .find(|row| row.id == "xemu:hdd")
                .unwrap()
                .enabled
        );
        assert!(
            !rows
                .iter()
                .find(|row| row.id == "quiver:port")
                .unwrap()
                .enabled
        );
        assert_eq!(
            rows.iter()
                .find(|row| row.id == "custom:fixture")
                .unwrap()
                .title_id,
            "custom-title"
        );
        assert!(rows.iter().any(|row| row.id == "twilitrealm:zelda-tp"));
        assert!(
            !serde_json::to_string(&rows)
                .unwrap()
                .contains("never-in-batch-results")
        );
        #[cfg(windows)]
        {
            let request = serde_json::to_vec(&request).unwrap();
            let mut output = vec![0; 16_384];
            assert_eq!(
                unsafe {
                    crate::saveborne_discover_windows(
                        request.as_ptr(),
                        request.len(),
                        output.as_mut_ptr(),
                        output.len(),
                    )
                },
                0
            );
            let end = output.iter().position(|&unit| unit == 0).unwrap();
            let json = String::from_utf16(&output[..end]).unwrap();
            let native_rows: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(native_rows.as_array().unwrap().len(), rows.len());
        }
        assert_eq!(
            fs::read(root.join("mgba/Game.sav")).unwrap(),
            b"fixture-save"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolves_portable_settings_to_saves_and_preserves_selected_priority() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-portable-batch-{}-{unique}",
            std::process::id()
        ));
        for directory in [
            "ps2",
            "ps2-data/inis",
            "cards-ps2",
            "duck",
            "cards-Ö/#saves",
            "retro",
            "savefiles",
            "selected",
        ] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        for file in [
            "ps2/pcsx2-qt.exe",
            "duck/duckstation-qt.exe",
            "retro/retroarch.exe",
        ] {
            fs::write(root.join(file), b"not-an-executable").unwrap();
        }
        fs::write(root.join("ps2/portable.txt"), b"../ps2-data").unwrap();
        fs::write(
            root.join("ps2-data/inis/PCSX2.ini"),
            b"[Folders]\nMemoryCards = ../cards-ps2\n",
        )
        .unwrap();
        fs::write(root.join("duck/portable.txt"), b"").unwrap();
        fs::write(
            root.join("duck/settings.ini"),
            "\u{feff}[MemoryCards]\nDirectory = \"../cards-Ö/#saves\"\n",
        )
        .unwrap();
        fs::write(
            root.join("retro/retroarch.cfg"),
            b"# savefile_directory = ignored\nsavefile_directory = \"../savefiles\"\n",
        )
        .unwrap();
        let saves = [
            "cards-ps2/Card.ps2",
            "cards-Ö/#saves/Card.mcd",
            "savefiles/Game.srm",
            "selected/Card.ps2",
        ];
        for file in saves {
            fs::write(root.join(file), b"unchanged-save-fixture").unwrap();
        }
        let request = serde_json::json!({"locations": {
            "documents":root.join("documents"), "roaming":root.join("roaming"), "local":root.join("local"),
            "executables": {
                "pcsx2":[root.join("ps2/pcsx2-qt.exe")],
                "duckstation":[root.join("duck/duckstation-qt.exe")],
                "retroarch":[root.join("retro/retroarch.exe")]
            }
        }});
        let rows = discover_windows(serde_json::from_value(request.clone()).unwrap()).unwrap();
        assert_eq!(rows.len(), 3);
        for (id, path) in [
            ("pcsx2:Card.ps2", saves[0]),
            ("duckstation:Card.mcd", saves[1]),
            ("retroarch:Game.srm", saves[2]),
        ] {
            assert_eq!(
                rows.iter().find(|row| row.id == id).unwrap().path,
                root.join(path)
            );
        }
        let mut selected = request;
        selected["locations"]["selected"] = serde_json::json!({"pcsx2":[root.join("selected")]});
        let rows = discover_windows(serde_json::from_value(selected).unwrap()).unwrap();
        assert_eq!(
            rows.iter()
                .find(|row| row.id == "pcsx2:Card.ps2")
                .unwrap()
                .path,
            root.join(saves[3])
        );
        for file in saves {
            assert_eq!(
                fs::read(root.join(file)).unwrap(),
                b"unchanged-save-fixture"
            );
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn discovers_split_recomp_rating_and_redirected_profile_files_through_native_boundary() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-recomp-pair-locations-{}-{unique}",
            std::process::id()
        ));
        let wizard = root.join("roaming/CT-MKWII");
        let rating = wizard.join("Recomp/UserData/NAND/shared2/Pulsar/RetroRewind6/RRRating.pul");
        let profile = wizard.join("RetroRewind/riivolution/save/RetroWFC/RMCP/rksys.dat");
        for path in [&rating, &profile] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"unchanged-fixture").unwrap();
        }
        fs::write(
            wizard.join("config.json"),
            br#"{"EnableRecomp":true,"RecompUseDolphinData":false,"RecompCopyDolphinNand":false}"#,
        )
        .unwrap();
        let request = serde_json::json!({"locations":{"documents":root.join("docs"),"roaming":root.join("roaming"),"local":root.join("local")}});
        let files =
            discover_windows_retro_rewind_files(serde_json::from_value(request.clone()).unwrap())
                .unwrap();
        assert_eq!(files.len(), 2);
        assert!(
            files
                .iter()
                .any(|file| file.path == rating && file.role == crate::RetroRewindFileRole::Rating)
        );
        assert!(files.iter().any(
            |file| file.path == profile && file.role == crate::RetroRewindFileRole::LicenseSave
        ));
        let rows = discover_windows(serde_json::from_value(request.clone()).unwrap()).unwrap();
        let rewind = rows
            .iter()
            .find(|row| row.id == "dolphin:retrorewind")
            .unwrap();
        assert_eq!(rewind.path, profile.parent().unwrap().parent().unwrap());
        assert_eq!(rewind.emulator, "WiiCompiled");
        // The same storage and compatibility ID can be used by another runtime.
        fs::write(wizard.join("config.json"), br#"{"EnableRecomp":false}"#).unwrap();
        let rows = discover_windows(serde_json::from_value(request.clone()).unwrap()).unwrap();
        assert_eq!(
            rows.iter()
                .find(|row| row.id == rewind.id)
                .unwrap()
                .emulator,
            "Dolphin"
        );
        fs::write(
            wizard.join("config.json"),
            br#"{"EnableRecomp":true,"RecompUseDolphinData":true}"#,
        )
        .unwrap();
        let rows = discover_windows(serde_json::from_value(request.clone()).unwrap()).unwrap();
        assert_eq!(
            rows.iter()
                .find(|row| row.id == rewind.id)
                .unwrap()
                .emulator,
            "WiiCompiled"
        );
        // A sibling-prefix override is not part of this launcher's pack.
        let unrelated = root.join("roaming/CT-MKWII-other/RetroRewind/riivolution/save/RetroWFC");
        fs::create_dir_all(&unrelated).unwrap();
        let config_path = root.join("legacy.json");
        fs::write(
            &config_path,
            serde_json::to_vec(&serde_json::json!({
                "config_version":5,
                "path_overrides":{"dolphin:retrorewind":unrelated},
                "enabled_targets":{"dolphin:retrorewind":false}
            }))
            .unwrap(),
        )
        .unwrap();
        let mut overridden = request.clone();
        overridden["config"] = serde_json::json!(config_path);
        let rows = discover_windows(serde_json::from_value(overridden).unwrap()).unwrap();
        let overridden = rows.iter().find(|row| row.id == rewind.id).unwrap();
        assert_eq!(overridden.path, unrelated);
        assert!(!overridden.enabled);
        assert_eq!(overridden.emulator, "Wii save");
        #[cfg(windows)]
        {
            let request = serde_json::to_vec(&request).unwrap();
            let mut output = vec![0; 16_384];
            assert_eq!(
                unsafe {
                    crate::saveborne_retro_rewind_files(
                        request.as_ptr(),
                        request.len(),
                        output.as_mut_ptr(),
                        output.len(),
                    )
                },
                0
            );
            let end = output.iter().position(|&unit| unit == 0).unwrap();
            let json = String::from_utf16(&output[..end]).unwrap();
            let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(rows.as_array().unwrap().len(), 2);
            assert!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .any(|row| row["role"] == "rating")
            );
        }
        for path in [&rating, &profile] {
            assert_eq!(fs::read(path).unwrap(), b"unchanged-fixture");
        }
        let expected = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(root.file_name().unwrap());
        assert_eq!(fs::canonicalize(&root).unwrap(), expected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preserves_cemu_override_containment_rule() {
        assert!(!cemu_destination_safe(Path::new("C:/mlc01")));
        assert!(!cemu_destination_safe(Path::new(
            "C:/mlc01/usr/title/00050000/11111111/user"
        )));
        assert!(cemu_destination_safe(Path::new(
            "C:/mlc01/usr/save/00050000/11111111/user"
        )));
        assert!(!cemu_destination_safe(Path::new(
            "C:/mlc01/usr/save/00050000/11111111/user/../../title"
        )));
        assert!(!cemu_destination_safe(Path::new(
            "C:/mlc01/usr/save/00050000/11111111/user/save.dat:stream"
        )));
    }
}
