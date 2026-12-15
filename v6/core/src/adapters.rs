use crate::discovery_fs::{ScanBudget, checked_metadata, children, has_children, relative_name, walk};
use crate::{InspectError, LibraryTarget};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Default, Clone)]
pub struct AdapterConfig {
    /// Ordered roots supplied by a platform resolver or selected by the user.
    pub roots: BTreeMap<String, Vec<PathBuf>>,
    pub enabled: BTreeMap<String, bool>,
    pub overrides: BTreeMap<String, PathBuf>,
    pub titles: BTreeMap<String, String>,
}

struct FileAdapter {
    key: &'static str,
    emulator: &'static str,
    extensions: &'static [&'static str],
    recursive: bool,
}

const FILE_ADAPTERS: &[FileAdapter] = &[
    FileAdapter {
        key: "melonds",
        emulator: "melonDS",
        extensions: &["sav"],
        recursive: true,
    },
    FileAdapter {
        key: "mgba",
        emulator: "mGBA",
        extensions: &["sav", "srm"],
        recursive: true,
    },
    FileAdapter {
        key: "duckstation",
        emulator: "DuckStation",
        extensions: &["mcd", "mcr", "mc", "card"],
        recursive: true,
    },
    FileAdapter {
        key: "pcsx2",
        emulator: "PCSX2",
        extensions: &["ps2", "mcd", "bin"],
        recursive: false,
    },
    FileAdapter {
        key: "retroarch",
        emulator: "RetroArch",
        extensions: &["srm", "sav", "eep", "fla", "rtc", "nv", "mcd", "mpk", "sra"],
        recursive: true,
    },
    FileAdapter {
        key: "rmg",
        emulator: "RMG",
        extensions: &["eep", "fla", "mpk", "sra", "sav"],
        recursive: true,
    },
];

fn slug(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(260)
        .collect()
}

pub(crate) fn pretty_name(path: &Path) -> String {
    let name = path
        .file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .replace(['_', '.'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if name.is_empty() {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    } else {
        name
    }
}

pub(crate) fn make_target(
    config: &AdapterConfig,
    key: &str,
    emulator: &str,
    ident: &str,
    fallback: String,
    path: PathBuf,
    kind: &str,
    default_enabled: bool,
) -> LibraryTarget {
    let id = format!("{key}:{ident}");
    let name_key = format!("{}:{}", emulator.to_lowercase(), ident.to_lowercase());
    let overridden = config.overrides.get(&id);
    LibraryTarget {
        display_emulator: None,
        game: None,
        enabled: config.enabled.get(&id).copied().unwrap_or(default_enabled),
        path: overridden.cloned().unwrap_or(path),
        name: config.titles.get(&name_key).cloned().unwrap_or(fallback),
        id,
        title_id: ident.to_owned(),
        emulator: emulator.into(),
        kind: kind.into(),
        review: if overridden.is_some() {
            "Override needs review"
        } else {
            "Discovered save target"
        }
        .into(),
    }
}

/// Shared file-extension and memory-card discovery with V5-compatible IDs.
pub fn discover_file_adapters(config: &AdapterConfig) -> Result<Vec<LibraryTarget>, InspectError> {
    scan_file_adapters(config, &mut ScanBudget::new())
}

fn scan_file_adapters(
    config: &AdapterConfig,
    budget: &mut ScanBudget,
) -> Result<Vec<LibraryTarget>, InspectError> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for adapter in FILE_ADAPTERS {
        for root in config.roots.get(adapter.key).into_iter().flatten() {
            for path in walk(root, adapter.recursive, budget)? {
                if !checked_metadata(&path)?.is_some_and(|metadata| metadata.is_file()) {
                    continue;
                }
                let extension = path
                    .extension()
                    .and_then(|value| value.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if !adapter.extensions.contains(&extension.as_str()) {
                    continue;
                }
                let Some(relative) = relative_name(&path, root) else {
                    continue;
                };
                let ident = slug(&relative);
                let mut target = make_target(
                    config,
                    adapter.key,
                    adapter.emulator,
                    &ident,
                    pretty_name(&path),
                    path,
                    "FILE",
                    true,
                );
                target.title_id = relative;
                if seen.insert(target.id.clone()) {
                    targets.push(target);
                }
            }
        }
    }
    targets.sort_by_key(|target| {
        (
            target.emulator.to_lowercase(),
            target.name.to_lowercase(),
            target.id.clone(),
        )
    });
    Ok(targets)
}

fn is_directory(path: &Path) -> Result<bool, InspectError> {
    Ok(checked_metadata(path)?.is_some_and(|metadata| metadata.is_dir()))
}

fn hex_component(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    (name.len() == 8 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| name.to_ascii_uppercase())
}

fn explicitly_configured(config: &AdapterConfig, key: &str, emulator: &str, ident: &str) -> bool {
    let id=format!("{key}:{ident}");
    config.enabled.contains_key(&id) || config.overrides.contains_key(&id)
        || config.titles.contains_key(&format!("{}:{}",emulator.to_lowercase(),ident.to_lowercase()))
}

fn scan_title_pairs(
    config: &AdapterConfig,
    key: &str,
    emulator: &str,
    root: &Path,
    label: &str,
    budget: &mut ScanBudget,
    targets: &mut Vec<LibraryTarget>,
) -> Result<(), InspectError> {
    for high in children(root, budget)? {
        let Some(high_id) = hex_component(&high) else {
            continue;
        };
        if !is_directory(&high)? {
            continue;
        }
        for low in children(&high, budget)? {
            if !is_directory(&low)? {
                continue;
            }
            let Some(low_id) = hex_component(&low) else {
                continue;
            };
            let data = low.join("data");
            if !is_directory(&data)? {
                continue;
            }
            let ident = high_id.clone() + &low_id;
            // Wii system/hidden channels and essential titles are not games.
            // Preserve explicit old registrations; backup lookup is independent.
            if matches!(key, "dolphin-wii" | "primehack")
                && matches!(high_id.as_str(), "00000001" | "00010002" | "00010008")
                && !explicitly_configured(config, key, emulator, &ident) {
                continue;
            }
            // Installing a title can create an empty data directory before any
            // save exists (including disc-update titles). Keep ROM-only games
            // in the launch library until they have data. Explicit registrations
            // and backup lookup remain available even for an empty directory.
            if matches!(key, "dolphin-wii" | "primehack")
                && !explicitly_configured(config, key, emulator, &ident)
                && !has_children(&data, budget)? {
                continue;
            }
            let mut target = make_target(
                config,
                key,
                emulator,
                &ident,
                format!("{label}{ident}"),
                data,
                "DIR",
                true,
            );
            if !config.overrides.contains_key(&target.id) {
                let platform = match key {
                    "dolphin-wii" | "primehack" => "wii",
                    "azahar" | "citra" => "3ds",
                    _ => return Err(InspectError::InvalidConfig),
                };
                let name_key = format!("{}:{}", emulator.to_lowercase(), ident.to_lowercase());
                let (source, provenance) = if config.titles.contains_key(&name_key) {
                    (crate::CatalogSource::Catalog, "Configured title catalog")
                } else if let Some(name) = (platform == "wii")
                    .then(|| crate::wii_metadata::banner_name(&target.path)).flatten() {
                    target.name = name;
                    (crate::CatalogSource::Adapter, "Wii save banner")
                } else {
                    (crate::CatalogSource::Legacy, "Adapter title directory layout")
                };
                target.game = crate::title_identity::nintendo(
                    platform,
                    &ident,
                    &target.name,
                    source,
                    provenance,
                );
            }
            targets.push(target);
        }
    }
    Ok(())
}

/// All V5 extra emulator adapters, using platform-supplied ordered save roots.
pub fn discover_adapters(config: &AdapterConfig) -> Result<Vec<LibraryTarget>, InspectError> {
    let mut budget = ScanBudget::new();
    let mut targets = scan_file_adapters(config, &mut budget)?;
    for (key, emulator) in [
        ("ppsspp", "PPSSPP"),
        ("rpcs3", "RPCS3"),
        ("vita3k", "Vita3K"),
    ] {
        for root in config.roots.get(key).into_iter().flatten() {
            for path in children(root, &mut budget)? {
                let Some(ident) = path.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if ident.starts_with('.') || !is_directory(&path)? {
                    continue;
                }
                let primary = crate::sfo::read_metadata(&path.join("PARAM.SFO"));
                let metadata = if primary.as_ref().is_some_and(|m| m.title.is_some()) {
                    primary
                } else {
                    crate::sfo::read_metadata(&path.join("param.sfo")).or(primary)
                };
                let mut target = make_target(
                    config,
                    key,
                    emulator,
                    ident,
                    format!("{emulator} • {ident}"),
                    path.clone(),
                    "DIR",
                    true,
                );
                if let Some(metadata) = metadata {
                    if let Some(title) = &metadata.title {
                        target.name = title.clone();
                    }
                    if !config.overrides.contains_key(&target.id) {
                        target.game = metadata.game(key, &target.name);
                    }
                }
                targets.push(target);
            }
        }
    }
    for (key, emulator) in [("scummvm", "ScummVM"), ("mame", "MAME")] {
        for root in config.roots.get(key).into_iter().flatten() {
            for path in children(root, &mut budget)? {
                let Some(relative) = relative_name(&path, root) else {
                    continue;
                };
                let kind = if is_directory(&path)? { "DIR" } else { "FILE" };
                let mut target = make_target(
                    config,
                    key,
                    emulator,
                    &slug(&relative),
                    pretty_name(&path),
                    path,
                    kind,
                    true,
                );
                target.title_id = relative;
                targets.push(target);
            }
        }
    }
    for (root_key, key, emulator) in [
        ("dolphin", "dolphin-wii", "Dolphin Wii"),
        ("primehack", "primehack", "PrimeHack"),
    ] {
        for root in crate::save_locations::wii_nands(config, root_key) {
            scan_title_pairs(
                config,
                key,
                emulator,
                &root.join("title"),
                "Wii title ",
                &mut budget,
                &mut targets,
            )?;
        }
    }
    for (key, emulator) in [("azahar", "Azahar"), ("citra", "Citra")] {
        for root in config.roots.get(key).into_iter().flatten() {
            for profile in children(root, &mut budget)? {
                if !is_directory(&profile)? {
                    continue;
                }
                for identity in children(&profile, &mut budget)? {
                    if !is_directory(&identity)? {
                        continue;
                    }
                    scan_title_pairs(
                        config,
                        key,
                        emulator,
                        &identity.join("title"),
                        "Nintendo 3DS • ",
                        &mut budget,
                        &mut targets,
                    )?;
                }
            }
        }
    }
    for root in config.roots.get("dolphin").into_iter().flatten() {
        let gc = root.join("GC");
        for path in walk(&gc, true, &mut budget)? {
            let Some(relative) = relative_name(&path, &gc) else {
                continue;
            };
            // Dolphin reserves GC/SRAM.raw for console settings, not a memory
            // card. A user-named card in another directory is still eligible.
            if relative.eq_ignore_ascii_case("SRAM.raw")
                && !explicitly_configured(config, "dolphin-gc", "Dolphin GameCube", &slug(&relative)) {
                continue;
            }
            let directory = is_directory(&path)?;
            let extension = path
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_lowercase();
            let card_folder = if directory && matches!(name.as_str(), "card a" | "card b") {
                children(&path, &mut budget)?.iter().any(|entry| {
                    entry
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("gci"))
                        && entry.is_file()
                })
            } else {
                false
            };
            if (!directory && matches!(extension.as_str(), "raw" | "gcp")) || card_folder {
                let fallback = if directory {
                    relative.clone()
                } else {
                    pretty_name(&path)
                };
                let mut target = make_target(
                    config,
                    "dolphin-gc",
                    "Dolphin GameCube",
                    &slug(&relative),
                    fallback,
                    path,
                    if directory { "DIR" } else { "FILE" },
                    true,
                );
                target.title_id = relative;
                targets.push(target);
            }
        }
    }
    for (key, emulator, ident, name, enabled) in [
        (
            "lichii",
            "Lichii",
            "user-save-store",
            "Lichii user save store",
            true,
        ),
        (
            "ryujinx",
            "Ryujinx",
            "user-save-store",
            "Ryujinx user save store",
            true,
        ),
        (
            "yuzu",
            "Yuzu",
            "user-save-store",
            "Yuzu user save store",
            true,
        ),
        (
            "suyu",
            "Suyu",
            "user-save-store",
            "Suyu user save store",
            true,
        ),
        (
            "xenia",
            "Xenia",
            "content-store",
            "Xenia content/save store (experimental)",
            false,
        ),
    ] {
        if key=="lichii" {
            let (per_title,has_titles)=lichii_titles(config,&mut budget)?;targets.extend(per_title);
            // Preserve explicit old whole-store registrations/overrides. Fresh
            // installations use identifiable title directories when unambiguous.
            if has_titles && !config.enabled.contains_key("lichii:user-save-store") && !config.overrides.contains_key("lichii:user-save-store"){continue;}
        }
        for root in config.roots.get(key).into_iter().flatten() {
            if is_directory(root)? {
                targets.push(make_target(
                    config,
                    key,
                    emulator,
                    ident,
                    name.into(),
                    root.clone(),
                    "DIR",
                    enabled,
                ));
                break;
            }
        }
    }
    for (key, ident, name) in [
        ("xemu-hdd", "hdd", "xemu Xbox HDD"),
        ("xemu-eeprom", "eeprom", "xemu EEPROM"),
    ] {
        for path in config.roots.get(key).into_iter().flatten() {
            if checked_metadata(path)?.is_some_and(|metadata| metadata.is_file()) {
                let mut target = make_target(
                    config,
                    "xemu",
                    "xemu",
                    ident,
                    name.into(),
                    path.clone(),
                    "FILE",
                    false,
                );
                target.title_id = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                targets.push(target);
                break;
            }
        }
    }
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
fn lichii_titles(config:&AdapterConfig,budget:&mut ScanBudget)->Result<(Vec<LibraryTarget>,bool),InspectError>{
    let mut candidates:BTreeMap<String,Vec<PathBuf>>=BTreeMap::new();
    for root in config.roots.get("lichii").into_iter().flatten(){
        for entry in crate::lichii_save::directories(root,budget)?{
            let rows=candidates.entry(entry.title).or_default();if !rows.iter().any(|path|crate::discovery_fs::path_key(path)==crate::discovery_fs::path_key(&entry.path)){rows.push(entry.path);}
        }
    }
    let recognized=!candidates.is_empty();let mut result=Vec::new();for(title,paths)in candidates{
        let id=format!("lichii:{title}");let path=if let Some(selected)=config.overrides.get(&id){if paths.iter().any(|p|crate::discovery_fs::path_key(p)==crate::discovery_fs::path_key(selected)){selected.clone()}else{continue;}}else if paths.len()==1{paths[0].clone()}else{continue;};
        let aggregate=config.enabled.get("lichii:user-save-store")==Some(&true) || (config.overrides.contains_key("lichii:user-save-store") && config.enabled.get("lichii:user-save-store")!=Some(&false));
        let mut target=make_target(config,"lichii","Lichii",&title,format!("Lichii game {title}"),path,"DIR",!aggregate);target.title_id=title;
        target.review="Per-title save directory; shared/ambiguous stores remain held".into();result.push(target);
    }Ok((result,recognized))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn dolphin_fixture() -> (PathBuf, AdapterConfig) {
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root=std::env::temp_dir().join(format!("saveborne-dolphin-filter-{}-{nonce}",std::process::id()));
        let mut config=AdapterConfig::default();
        for runtime in ["dolphin", "primehack"] {
            let profile=root.join(runtime);
            for high in ["00000001", "00010002", "00010008", "00010000", "00010001", "00010004", "00010005", "00010009"] {
                let path=profile.join("Wii/title").join(high).join("524d4350/data");
                fs::create_dir_all(&path).unwrap();fs::write(path.join("progress.dat"),b"synthetic data stays untouched").unwrap();
            }
            config.roots.insert(runtime.into(),vec![profile]);
        }
        for relative in ["SRAM.raw", "MemoryCardA.raw", "USA/MemoryCardB.gcp", "Custom/SRAM.raw", "USA/Card A/00-GZLE-gczelda.gci"] {
            let path=root.join("dolphin/GC").join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,b"synthetic card or settings").unwrap();
        }
        (root,config)
    }

    #[test]
    fn dolphin_discovery_omits_system_titles_and_root_sram_but_keeps_game_stores() {
        let (root,config)=dolphin_fixture();
        let rows=discover_adapters(&config).unwrap();
        let ids=rows.iter().map(|row|row.id.clone()).collect::<std::collections::BTreeSet<_>>();
        assert_eq!(fs::read(root.join("dolphin/GC/SRAM.raw")).unwrap(),b"synthetic card or settings");
        assert_eq!(fs::read(root.join("dolphin/Wii/title/00000001/524d4350/data/progress.dat")).unwrap(),b"synthetic data stays untouched");
        fs::remove_dir_all(root).unwrap();
        for adapter in ["dolphin-wii", "primehack"] {
            for high in ["00000001", "00010002", "00010008"] {
                assert!(!ids.contains(&format!("{adapter}:{high}524D4350")),"system data appeared in Games: {high}");
            }
            for high in ["00010000", "00010001", "00010004", "00010005", "00010009"] {
                assert!(ids.contains(&format!("{adapter}:{high}524D4350")),"lost a game, DLC or unknown title category: {high}");
            }
        }
        assert!(!ids.contains("dolphin-gc:SRAM.raw"));
        for card in ["MemoryCardA.raw", "USA/MemoryCardB.gcp", "Custom/SRAM.raw", "USA/Card A"] {
            assert!(ids.contains(&format!("dolphin-gc:{card}")),"lost a real/custom memory card: {card}");
        }
    }

    #[test]
    fn dolphin_discovery_ignores_empty_installed_titles_until_data_exists() {
        let (root, mut config) = dolphin_fixture();
        for runtime in ["dolphin", "primehack"] {
            for low in ["00555050", "52414250"] {
                let base = root.join(runtime).join("Wii/title/00010000").join(low);
                fs::create_dir_all(base.join("data")).unwrap();
                fs::create_dir_all(base.join("content")).unwrap();
                fs::write(base.join("content/title.tmd"), b"installed metadata is not save data").unwrap();
            }
        }
        let rows = discover_adapters(&config).unwrap();
        for adapter in ["dolphin-wii", "primehack"] {
            for low in ["00555050", "52414250"] {
                let id = format!("{adapter}:00010000{low}");
                assert!(!rows.iter().any(|row| row.id == id), "empty title appeared as a save: {id}");
                assert!(crate::target_from_adapter_id(&config, &id).unwrap().is_some(), "existing backup lookup lost: {id}");
            }
        }
        fs::write(root.join("dolphin/Wii/title/00010000/52414250/data/progress.dat"), b"first save").unwrap();
        config.enabled.insert("primehack:0001000000555050".into(), false);
        let rows = discover_adapters(&config).unwrap();
        assert!(rows.iter().any(|row| row.id == "dolphin-wii:0001000052414250"));
        assert!(!rows.iter().find(|row| row.id == "primehack:0001000000555050").unwrap().enabled);
        assert!(root.join("dolphin/Wii/title/00010000/00555050/data").is_dir());
        assert_eq!(fs::read(root.join("dolphin/Wii/title/00010000/00555050/content/title.tmd")).unwrap(), b"installed metadata is not save data");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dolphin_discovery_preserves_explicit_system_registrations_and_legacy_lookup() {
        let (root,mut config)=dolphin_fixture();
        config.enabled.insert("dolphin-wii:00000001524D4350".into(),false);
        config.overrides.insert("dolphin-wii:00010002524D4350".into(),root.join("dolphin/Wii/title/00010002/524d4350/data"));
        config.titles.insert("dolphin wii:00010008524d4350".into(),"Chosen system archive".into());
        config.enabled.insert("dolphin-gc:SRAM.raw".into(),false);
        let rows=discover_adapters(&config).unwrap();
        for id in ["dolphin-wii:00000001524D4350", "dolphin-wii:00010002524D4350", "dolphin-wii:00010008524D4350", "dolphin-gc:SRAM.raw"] {
            assert!(rows.iter().any(|row|row.id==id),"explicit registration lost: {id}");
            let restored=crate::target_from_adapter_id(&config,id).unwrap().unwrap();
            crate::validate_adapter_destination(&config,&restored,&restored.path).unwrap();
        }
        assert!(!rows.iter().find(|row|row.id=="dolphin-gc:SRAM.raw").unwrap().enabled);
        assert_eq!(rows.iter().find(|row|row.id=="dolphin-wii:00010008524D4350").unwrap().name,"Chosen system archive");
        // Existing backup lookup still reconstructs system targets which no
        // longer appear by default; no file/restore identity is rewritten.
        assert!(crate::target_from_adapter_id(&config,"primehack:00000001524D4350").unwrap().is_some());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn lichii_identifies_title_directories_without_guessing_shared_or_ambiguous_stores(){
        let nonce=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();let base=std::env::temp_dir().join(format!("saveborne-lichii-titles-{}-{nonce}",std::process::id()));let root=base.join("user/save");let user=root.join("0000000000000000").join("1".repeat(32));let mk8=user.join("0100152000022000");let oot=user.join("0400486024DEC000");fs::create_dir_all(&mk8).unwrap();fs::create_dir_all(&oot).unwrap();fs::write(mk8.join("progress.dat"),b"synthetic MK8 progress").unwrap();
        let mut config=AdapterConfig::default();config.roots.insert("lichii".into(),vec![root.clone(),root.clone()]);let rows=discover_adapters(&config).unwrap();assert_eq!(rows.len(),2);let row=rows.iter().find(|r|r.id=="lichii:0100152000022000").unwrap();assert!(row.enabled);assert_eq!(row.path,mk8);assert_eq!(row.title_id,"0100152000022000");crate::validate_adapter_destination(&config,row,&mk8).unwrap();assert!(crate::validate_adapter_destination(&config,row,&oot).is_err());
        config.enabled.insert("lichii:user-save-store".into(),true);let rows=discover_adapters(&config).unwrap();assert_eq!(rows.len(),3);assert!(rows.iter().filter(|r|r.id!="lichii:user-save-store").all(|r|!r.enabled));config.enabled.remove("lichii:user-save-store");
        fs::create_dir_all(root.join("0000000000000000").join("2".repeat(32)).join("0100152000022000")).unwrap();let rows=discover_adapters(&config).unwrap();assert!(!rows.iter().any(|r|r.id=="lichii:0100152000022000"));assert!(crate::target_from_adapter_id(&config,"lichii:0100152000022000").unwrap().is_none());config.overrides.insert("lichii:0100152000022000".into(),mk8.clone());assert_eq!(crate::target_from_adapter_id(&config,"lichii:0100152000022000").unwrap().unwrap().path,mk8);
        assert_eq!(fs::read(mk8.join("progress.dat")).unwrap(),b"synthetic MK8 progress");fs::remove_dir_all(base).unwrap();
    }
    #[test]
    fn lichii_preserves_whole_store_identity_and_destination_policy() {
        let unique=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("saveborne-lichii-adapter-{}-{unique}",std::process::id()));
        let store=base.join("user/save");fs::create_dir_all(store.join("account/fixture/title/0")).unwrap();
        let mut config=AdapterConfig::default();config.roots.insert("lichii".into(),vec![store.clone()]);
        config.enabled.insert("lichii:user-save-store".into(),false);
        let rows=discover_adapters(&config).unwrap();assert_eq!(rows.len(),1);
        let row=&rows[0];assert_eq!(row.id,"lichii:user-save-store");assert_eq!(row.emulator,"Lichii");assert!(!row.enabled);assert_eq!(row.path,store);
        crate::validate_adapter_destination(&config,row,&store).unwrap();
        assert!(crate::validate_adapter_destination(&config,row,&store.join("account")).is_err());
        assert!(crate::validate_adapter_destination(&config,row,&base).is_err());
        assert!(crate::target_from_adapter_id(&config,"lichii:arbitrary-title").unwrap().is_none());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn matches_v5_extra_adapters_and_opt_in_defaults() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/v5-extra-adapters.json")).unwrap();
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-all-adapters-{}-{unique}",
            std::process::id()
        ));
        for (name, data) in fixture["files"].as_object().unwrap() {
            let path = base.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let hex = data.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|offset| u8::from_str_radix(&hex[offset..offset + 2], 16).unwrap())
                .collect();
            fs::write(path, bytes).unwrap();
        }
        let mut config = AdapterConfig::default();
        for (key, roots) in fixture["roots"].as_object().unwrap() {
            config.roots.insert(
                key.clone(),
                roots
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|root| base.join(root.as_str().unwrap()))
                    .collect(),
            );
        }
        let rows = discover_adapters(&config).unwrap();
        let actual: Vec<_> = rows.iter().map(|row| serde_json::json!({
            "id":row.id,"name":row.name,"emulator":row.emulator,
            "path":row.path.strip_prefix(&base).unwrap().components().map(|component| component.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/"),
            "kind":row.kind,"title_id":row.title_id,"enabled":row.enabled
        })).collect();
        assert_eq!(serde_json::Value::Array(actual), fixture["expected"]);
        // Every discovered extra-adapter identity can be reconstructed locally
        // without using the sender's absolute destination.
        for row in &rows {
            let peer = crate::target_from_adapter_id(&config, &row.id)
                .unwrap()
                .unwrap();
            assert_eq!(peer.path, row.path, "{}", row.id);
            assert_eq!(peer.kind, row.kind, "{}", row.id);
            assert_eq!(peer.enabled, row.enabled, "{}", row.id);
            crate::validate_adapter_destination(&config, &peer, &peer.path).unwrap();
        }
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
                .find(|row| row.id == "xenia:content-store")
                .unwrap()
                .enabled
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row.id.starts_with("yuzu:"))
                .count(),
            1
        );
        config.enabled.insert("xemu:hdd".into(), true);
        assert!(
            discover_adapters(&config)
                .unwrap()
                .iter()
                .find(|row| row.id == "xemu:hdd")
                .unwrap()
                .enabled
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn matches_authoritative_v5_file_adapter_fixtures() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../fixtures/v5-file-adapters.json")).unwrap();
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-adapters-{}-{unique}",
            std::process::id()
        ));
        for case in cases.as_array().unwrap() {
            let key = case["key"].as_str().unwrap();
            let root = base.join(key);
            for name in case["files"].as_array().unwrap() {
                let path = root.join(name.as_str().unwrap());
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"fixture").unwrap();
            }
            let mut config = AdapterConfig::default();
            config
                .roots
                .insert(key.into(), vec![root.clone(), root.clone()]);
            let mut rows = discover_file_adapters(&config).unwrap();
            rows.sort_by(|left, right| left.id.cmp(&right.id));
            let actual: Vec<_> = rows.iter().map(|row| serde_json::json!({
                "id":row.id,"name":row.name,"emulator":row.emulator,"kind":row.kind,"enabled":row.enabled
            })).collect();
            assert_eq!(serde_json::Value::Array(actual), case["expected"], "{key}");
            let first = &rows[0];
            config.enabled.insert(first.id.clone(), false);
            let overridden = base.join("selected-save.sav");
            config
                .overrides
                .insert(first.id.clone(), overridden.clone());
            let changed = discover_file_adapters(&config).unwrap();
            let changed = changed.iter().find(|row| row.id == first.id).unwrap();
            assert!(!changed.enabled);
            assert_eq!(changed.path, overridden);
            assert_eq!(changed.review, "Override needs review");
        }
        fs::remove_dir_all(base).unwrap();
    }
}
