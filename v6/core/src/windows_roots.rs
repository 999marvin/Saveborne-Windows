use crate::InspectError;
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use crate::emulator_settings::{configured_path, ini_value, read_text};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

fn lichii_save_store(data: &Path) -> Result<PathBuf, InspectError> {
    let text = read_text(&data.join("config/qt-config.ini"))?.unwrap_or_default();
    // Lichii treats save_directory as a NAND-like root; user/save is beneath it.
    // An empty save_directory follows nand_directory. Never include keys/firmware.
    let value = ["save_directory", "nand_directory"].into_iter()
        .filter_map(|key| ini_value(&text, "Data Storage", key))
        .find(|value| !value.trim_matches('"').trim().is_empty());
    let root = match value {
        Some(value) => {
            // The emulator persists absolute paths. Relative custom paths depend
            // on its launch working directory, which discovery cannot assume.
            if !Path::new(value.trim().trim_matches('"')).is_absolute() {
                return Err(InspectError::InvalidConfig);
            }
            configured_path(&value, data)?
        },
        None => data.join("nand"),
    };
    Ok(root.join("user/save"))
}

fn configured_cards(
    data: &Path,
    file: &str,
    section: &str,
    key: &str,
) -> Result<PathBuf, InspectError> {
    let value = read_text(&data.join(file))?
        .and_then(|text| ini_value(&text, section, key))
        .filter(|value| !value.trim_matches('"').trim().is_empty())
        .unwrap_or_else(|| "memcards".into());
    configured_path(&value, data)
}

/// Windows shell locations are supplied by the native host, not guessed on Linux.
#[derive(Clone, serde::Deserialize)]
pub struct WindowsLocations {
    pub documents: PathBuf,
    pub roaming: PathBuf,
    pub local: PathBuf,
    #[serde(default)]
    pub home: Option<PathBuf>,
    /// Save roots chosen by the user, in priority order, including portable setups.
    #[serde(default)]
    pub selected: BTreeMap<String, Vec<PathBuf>>,
    /// Verified portable Dolphin executable paths supplied by the native host.
    #[serde(default)]
    pub dolphin_executables: Vec<PathBuf>,
    #[serde(default)]
    pub executables: BTreeMap<String, Vec<PathBuf>>,
}

pub fn windows_save_roots(
    locations: &WindowsLocations,
) -> Result<BTreeMap<String, Vec<PathBuf>>, InspectError> {
    let mut roots = locations.selected.clone();
    // Save templates use host-supplied known folders, never user names or paths
    // copied from another platform. These are context, not capture targets.
    for (name,path) in [("quiver-data",&locations.roaming),("quiver-config",&locations.roaming),("quiver-local-data",&locations.local),("quiver-documents",&locations.documents)] {
        roots.insert(name.into(),vec![path.clone()]);
    }
    roots.remove("quiver-home");
    if let Some(home)=&locations.home {roots.insert("quiver-home".into(),vec![home.clone()]);}
    // Keep automatically inferred libraries separate from explicit selections:
    // damaged/stale automatic metadata must not break unrelated save discovery.
    let auto = roots
        .remove("discovered-quiver")
        .into_iter()
        .flatten()
        .chain(roots.remove("quiver-auto").into_iter().flatten())
        .chain([
            locations.local.join("QuiverLauncher"),
            locations.roaming.join("com.quiverlauncher.app"),
        ]);
    for path in auto {
        if crate::quiver::is_library_root(&path) {
            roots.entry("quiver-auto".into()).or_default().push(path);
        }
    }
    for (key, root) in [
        ("dolphin", locations.roaming.join("Dolphin Emulator")),
        ("dolphin", locations.documents.join("Dolphin Emulator")),
        (
            "duckstation",
            configured_cards(
                &locations.documents.join("DuckStation"),
                "settings.ini",
                "MemoryCards",
                "Directory",
            )?,
        ),
        (
            "duckstation",
            configured_cards(
                &locations.local.join("DuckStation"),
                "settings.ini",
                "MemoryCards",
                "Directory",
            )?,
        ),
        (
            "pcsx2",
            configured_cards(
                &locations.documents.join("PCSX2"),
                "inis/PCSX2.ini",
                "Folders",
                "MemoryCards",
            )?,
        ),
        ("ppsspp", locations.documents.join("PPSSPP/PSP/SAVEDATA")),
        ("retroarch", locations.roaming.join("RetroArch/saves")),
        (
            "rpcs3",
            locations
                .local
                .join("MarvinSaveSync/data/emulators/rpcs3/dev_hdd0/home/00000001/savedata"),
        ),
        ("ryujinx", locations.roaming.join("Ryujinx/bis/user/save")),
        ("yuzu", locations.roaming.join("yuzu/nand/user/save")),
        ("suyu", locations.roaming.join("suyu/nand/user/save")),
        ("lichii", lichii_save_store(&locations.roaming.join("lichii"))?),
        ("azahar", locations.roaming.join("Azahar/sdmc/Nintendo 3DS")),
        ("citra", locations.roaming.join("Citra/sdmc/Nintendo 3DS")),
        (
            "vita3k",
            locations.roaming.join("Vita3K/Vita3K/ux0/user/00/savedata"),
        ),
        ("cemu", locations.roaming.join("Cemu/mlc01")),
        ("cemu", locations.local.join("Cemu/mlc01")),
        ("wheelwizard", locations.roaming.join("CT-MKWII")),
    ] {
        roots.entry(key.into()).or_default().push(root);
    }
    let mut portable = Vec::new();
    let dolphin = locations.executables.get("dolphin").into_iter().flatten();
    for executable in locations.dolphin_executables.iter().chain(dolphin) {
        if !checked_metadata(executable)?.is_some_and(|metadata| metadata.is_file()) {
            continue;
        }
        if let Some(parent) = executable.parent() {
            let user = parent.join("User");
            if checked_metadata(&user)?.is_some_and(|metadata| metadata.is_dir()) {
                portable.push(user);
            }
        }
    }
    // V5 portable Dolphin candidates precede its default roaming/Documents roots.
    let defaults = roots.entry("dolphin".into()).or_default();
    let selected_count = locations.selected.get("dolphin").map_or(0, Vec::len);
    defaults.splice(selected_count..selected_count, portable);
    for (adapter, executables) in &locations.executables {
        let mut candidates = Vec::new();
        for executable in executables {
            if !checked_metadata(executable)?.is_some_and(|metadata| metadata.is_file()) {
                continue;
            }
            let Some(parent) = executable.parent() else {
                continue;
            };
            if adapter == "quiver" {
                roots
                    .entry("quiver-auto".into())
                    .or_default()
                    .extend(crate::quiver::automatic_roots_near(executable));
            } else if adapter == "lichii" {
                let user = parent.join("user");
                if checked_metadata(&user)?.is_some_and(|m| m.is_dir()) {
                    candidates.push(lichii_save_store(&user)?);
                }
            } else if adapter == "duckstation" {
                if checked_metadata(&parent.join("portable.txt"))?.is_some_and(|m| m.is_file())
                    || checked_metadata(&parent.join("settings.ini"))?.is_some_and(|m| m.is_file())
                {
                    candidates.push(configured_cards(
                        parent,
                        "settings.ini",
                        "MemoryCards",
                        "Directory",
                    )?);
                }
            } else if adapter == "pcsx2" {
                let portable_txt = read_text(&parent.join("portable.txt"))?;
                if portable_txt.is_some()
                    || checked_metadata(&parent.join("portable.ini"))?.is_some_and(|m| m.is_file())
                {
                    let data = configured_path(portable_txt.as_deref().unwrap_or(""), parent)?;
                    candidates.push(configured_cards(
                        &data,
                        "inis/PCSX2.ini",
                        "Folders",
                        "MemoryCards",
                    )?);
                }
            } else if adapter == "retroarch" {
                if let Some(text) = read_text(&parent.join("retroarch.cfg"))? {
                    if let Some(value) = ini_value(&text, "", "savefile_directory") {
                        if !value.trim_matches('"').is_empty()
                            && value.trim_matches('"') != "default"
                        {
                            candidates.push(configured_path(&value, parent)?);
                        }
                    }
                }
            } else if adapter == "wheelwizard" {
                if checked_metadata(&parent.join("portable-ww.txt"))?
                    .is_some_and(|metadata| metadata.is_file())
                {
                    candidates.push(parent.join("CT-MKWII"));
                }
            } else if adapter == "ppsspp" {
                let installed = parent.join("installed.txt");
                let memory_stick = if checked_metadata(&installed)?.is_some() {
                    let mut text = String::new();
                    std::fs::File::open(installed)
                        .map_err(|_| InspectError::FileAccess)?
                        .take(32_769)
                        .read_to_string(&mut text)
                        .map_err(|_| InspectError::InvalidConfig)?;
                    if text.len() > 32_768 {
                        return Err(InspectError::InvalidConfig);
                    }
                    let text = text.trim_start_matches('\u{feff}').trim();
                    if text.is_empty() {
                        locations.documents.join("PPSSPP")
                    } else {
                        PathBuf::from(text)
                    }
                } else {
                    parent.join("memstick")
                };
                candidates.push(memory_stick.join("PSP/SAVEDATA"));
            }
        }
        let selected_count = locations.selected.get(adapter).map_or(0, Vec::len);
        roots
            .entry(adapter.clone())
            .or_default()
            .splice(selected_count..selected_count, candidates);
    }
    if let Some(text) = read_text(&locations.roaming.join("RetroArch/retroarch.cfg"))? {
        if let Some(value) = ini_value(&text, "", "savefile_directory") {
            if !value.trim_matches('"').is_empty() && value.trim_matches('"') != "default" {
                let path = configured_path(&value, &locations.roaming.join("RetroArch"))?;
                let candidates = roots.entry("retroarch".into()).or_default();
                // Replace the compatibility default, after selected and portable roots.
                if let Some(default) = candidates
                    .iter_mut()
                    .find(|candidate| **candidate == locations.roaming.join("RetroArch/saves"))
                {
                    *default = path;
                }
            }
        }
    }
    crate::save_locations::apply_location_rules(
        &mut roots,
        locations.selected.get("dolphin").map_or(0, Vec::len),
    )?;
    for candidates in roots.values_mut() {
        let mut seen = HashSet::new();
        let mut unique = Vec::new();
        for path in candidates.drain(..) {
            checked_local_path(&path)?;
            let normalized: PathBuf = path.components().collect();
            let key = path_key(&normalized);
            if seen.insert(key) {
                unique.push(normalized);
            }
        }
        *candidates = unique;
    }
    Ok(roots)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lichii_follows_portable_and_redirected_storage_without_scanning_nand() {
        let unique=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let base=std::env::temp_dir().join(format!("saveborne-lichii-roots-{}-{unique}",std::process::id()));
        std::fs::create_dir_all(base.join("portable/user/config")).unwrap();
        let exe=base.join("portable/lichii.exe");std::fs::write(&exe,b"fixture").unwrap();
        std::fs::create_dir_all(base.join("roaming/lichii/config")).unwrap();
        std::fs::write(base.join("roaming/lichii/config/qt-config.ini"),format!("[Data Storage]\nnand_directory=\"{}\"\nsave_directory=\"\"\n",base.join("alternate-nand").display())).unwrap();
        std::fs::write(base.join("portable/user/config/qt-config.ini"),format!("[Data Storage]\nnand_directory=\"{}\"\nsave_directory=\"{}\"\n",base.join("unused-nand").display(),base.join("separate-saves").display())).unwrap();
        let locations=WindowsLocations{documents:base.join("documents"),roaming:base.join("roaming"),local:base.join("local"),home: None,selected:BTreeMap::new(),dolphin_executables:vec![],executables:BTreeMap::from([("lichii".into(),vec![exe])])};
        let roots=windows_save_roots(&locations).unwrap();
        assert_eq!(roots["lichii"][0],base.join("separate-saves/user/save"));
        assert_eq!(roots["lichii"][1],base.join("alternate-nand/user/save"));
        assert!(!roots["lichii"].iter().any(|p|p.ends_with("unused-nand")));
        assert!(!base.join("separate-saves").exists());
        assert_eq!(crate::location_search::adapter_for_executable("LICHII.EXE"),Some("lichii"));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn resolves_documented_portable_and_redirected_ppsspp_storage() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-portable-{}-{unique}",
            std::process::id()
        ));
        for directory in ["duck", "psp"] {
            std::fs::create_dir_all(base.join(directory)).unwrap();
        }
        let duck = base.join("duck/duckstation-qt.exe");
        let psp = base.join("psp/PPSSPPWindows64.exe");
        std::fs::write(&duck, b"fixture-executable").unwrap();
        std::fs::write(&psp, b"fixture-executable").unwrap();
        std::fs::write(base.join("duck/portable.txt"), b"").unwrap();
        let locations = WindowsLocations {
            documents: base.join("documents"),
            roaming: base.join("roaming"),
            local: base.join("local"),
            home: None,
            selected: BTreeMap::new(),
            dolphin_executables: Vec::new(),
            executables: BTreeMap::from([
                ("duckstation".into(), vec![duck]),
                ("ppsspp".into(), vec![psp]),
            ]),
        };
        let roots = windows_save_roots(&locations).unwrap();
        assert_eq!(roots["duckstation"][0], base.join("duck/memcards"));
        assert_eq!(roots["ppsspp"][0], base.join("psp/memstick/PSP/SAVEDATA"));
        std::fs::write(base.join("psp/installed.txt"), b"").unwrap();
        assert_eq!(
            windows_save_roots(&locations).unwrap()["ppsspp"][0],
            locations.documents.join("PPSSPP/PSP/SAVEDATA")
        );
        let custom = base.join("another-drive/custom-memory-stick");
        std::fs::write(
            base.join("psp/installed.txt"),
            custom.to_string_lossy().as_bytes(),
        )
        .unwrap();
        assert_eq!(
            windows_save_roots(&locations).unwrap()["ppsspp"][0],
            custom.join("PSP/SAVEDATA")
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn uses_supplied_windows_folders_and_prioritizes_selected_portable_roots() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-root-resolution-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(base.join("Dolphin/User")).unwrap();
        let executable = base.join("Dolphin/Dolphin.exe");
        std::fs::write(&executable, b"fixture-executable").unwrap();
        let selected = base.join("portable/selected-saves");
        let locations = WindowsLocations {
            documents: base.join("redirected-documents"),
            roaming: base.join("roaming"),
            local: base.join("local"),
            home: None,
            selected: BTreeMap::from([("pcsx2".into(), vec![selected.clone(), selected.clone()])]),
            dolphin_executables: vec![executable],
            executables: BTreeMap::new(),
        };
        let roots = windows_save_roots(&locations).unwrap();
        assert_eq!(roots["pcsx2"][0], selected);
        assert_eq!(roots["pcsx2"].len(), 2);
        assert_eq!(roots["dolphin"][0], base.join("Dolphin/User"));
        assert_eq!(
            roots["duckstation"][0],
            locations.documents.join("DuckStation/memcards")
        );
        assert!(
            roots
                .values()
                .flatten()
                .all(|path| !path.to_string_lossy().contains(".local/share"))
        );
        std::fs::remove_dir_all(base).unwrap();
    }
}
