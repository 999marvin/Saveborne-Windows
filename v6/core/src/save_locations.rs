//! V5 configured Dolphin/Wheel Wizard/recomp locations, without reading saves.
use crate::discovery_fs::{ScanBudget, checked_local_path, checked_metadata, children, path_key};
use crate::emulator_settings::{configured_path, ini_value, read_text};
use crate::{AdapterConfig, InspectError};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

fn is_directory(path: &Path) -> Result<bool, InspectError> {
    Ok(checked_metadata(path)?.is_some_and(|metadata| metadata.is_dir()))
}
fn is_file(path: &Path) -> Result<bool, InspectError> {
    Ok(checked_metadata(path)?.is_some_and(|metadata| metadata.is_file()))
}
fn unique(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>, InspectError> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for path in paths {
        checked_local_path(&path)?;
        if seen.insert(path_key(&path)) {
            result.push(path);
        }
    }
    Ok(result)
}

pub(crate) fn dolphin_setting(root: &Path, key: &str) -> Result<Option<PathBuf>, InspectError> {
    let Some(text) = read_text(&root.join("Config/Dolphin.ini"))? else {
        return Ok(None);
    };
    ini_value(&text, "General", key)
        .filter(|value| !value.trim_matches('"').trim().is_empty())
        .map(|value| configured_path(&value, root))
        .transpose()
}

#[derive(Default, serde::Deserialize)]
struct RecompPaths {
    #[serde(default)]
    nand_root: Option<String>,
}
#[derive(Default, serde::Deserialize)]
struct RecompConfig {
    #[serde(default)]
    paths: RecompPaths,
}

struct Wizard {
    root: PathBuf,
    user: Option<PathBuf>,
    binary: Option<PathBuf>,
    recomp_enabled: bool,
    copy_nand: bool,
    use_dolphin: bool,
    custom_nand: Option<PathBuf>,
}

fn read_wizard(root: &Path) -> Result<Wizard, InspectError> {
    checked_local_path(root)?;
    let data: serde_json::Value = match read_text(&root.join("config.json"))? {
        Some(text) => {
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(|_| InspectError::InvalidConfig)?;
            if !value.is_object() {
                return Err(InspectError::InvalidConfig);
            }
            value
        }
        None => serde_json::json!({}),
    };
    let setting = |key| -> Result<Option<PathBuf>, InspectError> {
        data.get(key)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(|value| configured_path(value, root))
            .transpose()
    };
    let file = root.join("Recomp/UserData/Config.toml");
    let custom_nand = if let Some(text) = read_text(&file)? {
        // Parsing errors never enter diagnostics: TOML errors may include source text.
        let config: RecompConfig =
            toml::from_str(&text).map_err(|_| InspectError::InvalidConfig)?;
        config
            .paths
            .nand_root
            .filter(|value| !value.trim().is_empty())
            .map(|value| configured_path(&value, file.parent().unwrap()))
            .transpose()?
    } else {
        None
    };
    Ok(Wizard {
        root: root.into(),
        user: setting("UserFolderPath")?,
        binary: setting("DolphinLocation")?,
        recomp_enabled: data
            .get("EnableRecomp")
            .and_then(serde_json::Value::as_bool)
            == Some(true),
        copy_nand: data
            .get("RecompCopyDolphinNand")
            .and_then(serde_json::Value::as_bool)
            == Some(true),
        use_dolphin: data
            .get("RecompUseDolphinData")
            .and_then(serde_json::Value::as_bool)
            == Some(true),
        custom_nand,
    })
}

/// Suggest a local portable installation for first recovery. Never derive a
/// destination from a downloaded path, a removable-drive scan or a rating file.
pub(crate) fn private_recomp_stores(roaming: &Path) -> Result<Option<(PathBuf, PathBuf)>, InspectError> {
    let root = roaming.join("CT-MKWII");
    let wizard = read_wizard(&root)?;
    if !wizard.recomp_enabled || wizard.use_dolphin || wizard.copy_nand
        || wizard.custom_nand.is_some() || !is_file(&root.join("Recomp/portable.txt"))?
    {
        return Ok(None);
    }
    let mut save = None;
    for pack in children(&root, &mut ScanBudget::limited(512))? {
        let Some(name) = pack.file_name().and_then(|s| s.to_str()) else { continue };
        let Some(suffix) = name.strip_prefix("RetroRewind") else { continue };
        if !is_directory(&pack.join("riivolution"))? { continue; }
        if save.is_some() || !suffix.bytes().all(|c| c.is_ascii_digit()) {
            return Ok(None);
        }
        save = Some(pack.join("riivolution/save"));
    }
    let Some(save) = save else { return Ok(None) };
    let nand = root.join("Recomp/UserData/NAND");
    for path in [&save, &nand] {
        checked_local_path(path)?;
        if checked_metadata(path)?.is_some_and(|meta| !meta.is_dir()) { return Ok(None); }
    }
    Ok(Some((save, nand)))
}

/// A read-only launch proposal for an installed portable WiiCompiled runtime.
/// Match its own save tree and installation record; never reuse another game's
/// executable or a moved installation's old path. The upstream Windows launcher
/// starts RetroRewind/RetroRewind.exe in that directory without arguments.
pub(crate) fn recomp_programs(
    roots: &BTreeMap<String, Vec<PathBuf>>,
    save: &Path,
) -> Result<Vec<PathBuf>, InspectError> {
    checked_local_path(save)?;
    let save_key = path_key(save);
    let wizards = roots.get("wheelwizard").map(Vec::as_slice).unwrap_or_default();
    if wizards.len() > 128 { return Err(InspectError::InvalidConfig); }
    let mut programs = Vec::new();
    for root in wizards {
        if !save_key.starts_with(&path_key(root)) { continue; }
        if !read_wizard(root)?.recomp_enabled { continue; }
        let recomp = root.join("Recomp");
        if !is_file(&recomp.join("portable.txt"))? { continue; }
        let install = recomp.join("Install");
        let Some(text) = read_text(&install.join("install-state.json"))? else { continue; };
        let state: serde_json::Value = serde_json::from_str(&text).map_err(|_| InspectError::InvalidConfig)?;
        if state.get("SchemaVersion").and_then(serde_json::Value::as_u64) != Some(1)
            || state.get("RetroRewindInstalled").and_then(serde_json::Value::as_bool) != Some(true) {
            continue;
        }
        let Some(recorded) = state.get("InstallDir").and_then(serde_json::Value::as_str) else { continue; };
        if path_key(&configured_path(recorded, &install)?) != path_key(&install) { continue; }
        let executable = install.join("RetroRewind/RetroRewind.exe");
        if is_file(&executable)? { programs.push(executable); }
    }
    unique(programs)
}

/// Configure shared logical roots once per batch. Callers supply platform roots;
/// no Linux or Windows home-directory guesses live in this shared implementation.
pub(crate) fn apply_location_rules(
    roots: &mut BTreeMap<String, Vec<PathBuf>>,
    explicit_dolphins: usize,
) -> Result<(), InspectError> {
    let wizard_roots = roots.get("wheelwizard").cloned().unwrap_or_default();
    if wizard_roots.len() > 128 {
        return Err(InspectError::InvalidConfig);
    }
    let wizards: Vec<_> = wizard_roots
        .iter()
        .map(|root| read_wizard(root))
        .collect::<Result<_, _>>()?;
    let mut configured = Vec::new();
    for wizard in &wizards {
        if let Some(user) = &wizard.user {
            configured.push(user.clone());
        }
        if let Some(binary) = &wizard.binary {
            if let Some(parent) = binary.parent() {
                let user = parent.join("User");
                if is_directory(&user)? {
                    configured.push(user);
                }
            }
        }
    }
    let dolphins = roots.entry("dolphin".into()).or_default();
    if explicit_dolphins > dolphins.len() {
        return Err(InspectError::InvalidConfig);
    }
    dolphins.splice(explicit_dolphins..explicit_dolphins, configured);
    *dolphins = unique(std::mem::take(dolphins))?;
    let dolphins = dolphins.clone();
    if dolphins.len() > 256 {
        return Err(InspectError::InvalidConfig);
    }

    // Generic Wii adapters use configured Dolphin NANDs; recomp NANDs remain
    // separately qualified Retro Rewind candidates, never whole-store targets.
    for (users, nand_key) in [("dolphin", "dolphin-nand"), ("primehack", "primehack-nand")] {
        let mut nands = roots.get(nand_key).cloned().unwrap_or_default();
        for root in roots.get(users).into_iter().flatten() {
            if let Some(custom) = dolphin_setting(root, "NANDRootPath")? {
                nands.push(custom);
            }
            nands.push(root.join("Wii"));
        }
        if users == "dolphin" {
            nands.extend(
                roots
                    .get("discovered-wii-nand")
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        roots.insert(nand_key.into(), unique(nands)?);
    }

    let mut nands = roots.get("dolphin-nand").cloned().unwrap_or_default();
    let mut active = Vec::new();
    let mut recomp_runtime = Vec::new();
    let mut dolphin_runtime = Vec::new();
    for wizard in &wizards {
        let imported = wizard.root.join("Recomp/Nand");
        let private = wizard.root.join("Recomp/UserData/NAND");
        let candidates = if wizard.copy_nand {
            vec![imported, private]
        } else {
            vec![private, imported]
        };
        // Presentation provenance only: the V5 target identity and save paths
        // remain unchanged. Sharing Dolphin data does not turn a recomp into
        // Dolphin; runtime comes from the launcher's setting.
        if wizard.recomp_enabled {
            recomp_runtime.extend(candidates.iter().cloned());
            recomp_runtime.extend(wizard.custom_nand.iter().cloned());
            if wizard.use_dolphin {
                recomp_runtime.extend(wizard.user.iter().cloned());
                if let Some(parent) = wizard.binary.as_ref().and_then(|path| path.parent()) {
                    recomp_runtime.push(parent.join("User"));
                }
            }
        }
        if wizard.recomp_enabled && !wizard.use_dolphin {
            active.push(candidates[0].clone());
            nands.splice(0..0, candidates);
            if let Some(custom) = &wizard.custom_nand {
                active.insert(0, custom.clone());
            }
        } else {
            nands.extend(candidates);
        }
        if let Some(custom) = &wizard.custom_nand {
            nands.insert(0, custom.clone());
        }
    }
    let mut saves = roots.get("retrorewind").cloned().unwrap_or_default();
    let mut budget = ScanBudget::limited(5000);
    for wizard in &wizards {
        let root = &wizard.root;
        let mut packs = vec![root.join("RetroRewind"), root.join("RetroRewind6")];
        for path in children(root, &mut budget)? {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("RetroRewind"))
                && is_directory(&path)?
            {
                packs.push(path);
            }
        }
        for pack in unique(packs)? {
            if wizard.recomp_enabled {
                recomp_runtime.push(pack.clone());
            } else {
                dolphin_runtime.push(pack.clone());
            }
            saves.push(pack.join("riivolution/save/RetroWFC"));
        }
    }
    for root in &dolphins {
        let load = dolphin_setting(root, "LoadPath")?.unwrap_or_else(|| root.join("Load"));
        let wheel = load.join("Riivolution/WheelWizard");
        let mut packs = vec![wheel.join("RetroRewind6"), wheel.clone()];
        for path in children(&wheel, &mut budget)? {
            if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("RetroRewind"))
                && is_directory(&path)?
            {
                packs.push(path);
            }
        }
        for pack in unique(packs)? {
            saves.push(pack.join("riivolution/save/RetroWFC"));
        }
    }
    saves.extend(
        roots
            .get("discovered-retrorewind")
            .into_iter()
            .flatten()
            .cloned(),
    );
    let nands = unique(nands)?;
    let mut ratings = Vec::new();
    for nand in nands {
        ratings.push(nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul"));
        if !is_file(&nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul"))? {
            continue;
        }
        for high in ["00010000", "00010004"] {
            for low in ["524d4350", "524d4345", "524d434a", "524d434b"] {
                let save = nand.join("title").join(high).join(low).join("data");
                if is_file(&save.join("rksys.dat"))? {
                    saves.push(save);
                }
            }
        }
    }
    let mut saves = unique(saves)?;
    let active: Vec<_> = active.iter().map(|path| path_key(path)).collect();
    saves.sort_by_key(|path| {
        !active.iter().any(|root| {
            let key = path_key(path);
            key.len() > root.len() && key.starts_with(root)
        })
    });
    roots.insert("retrorewind".into(), saves);
    roots.insert("retrorewind-rating".into(), unique(ratings)?);
    roots.insert("retrorewind-runtime-recomp".into(), unique(recomp_runtime)?);
    roots.insert(
        "retrorewind-runtime-dolphin".into(),
        unique(dolphin_runtime)?,
    );
    Ok(())
}

/// A storage-format family is not evidence of the executing application.
/// Use the provenance resolved from launcher settings, with component-aware
/// containment; an unrelated override must never inherit a guessed runtime.
pub(crate) fn retro_rewind_runtime(config: &AdapterConfig, path: &Path) -> &'static str {
    let path = path_key(path);
    let contains = |key| {
        config
            .roots
            .get(key)
            .into_iter()
            .flatten()
            .any(|root| path.starts_with(&path_key(root)))
    };
    let recomp = contains("retrorewind-runtime-recomp");
    let dolphin = contains("retrorewind-runtime-dolphin") || contains("dolphin");
    match (recomp, dolphin) {
        (true, false) => "WiiCompiled",
        (false, true) => "Dolphin",
        // Shared or unclassified storage cannot identify the runtime safely.
        _ => "Wii save",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RetroRewindFileRole {
    LicenseSave,
    Rating,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct RetroRewindFile {
    pub role: RetroRewindFileRole,
    pub path: PathBuf,
    pub bytes: u64,
}

/// Direct known-location metadata lookup, separate from a broad system search.
/// Returns rating companions even when no NAND-local RKSys exists (recomp
/// Riivolution redirects may keep that file in the mod's pack).
pub fn discover_retro_rewind_files(
    config: &AdapterConfig,
) -> Result<Vec<RetroRewindFile>, InspectError> {
    let mut candidates = Vec::new();
    for root in config.roots.get("retrorewind").into_iter().flatten() {
        candidates.push((RetroRewindFileRole::LicenseSave, root.join("rksys.dat")));
        for region in ["RMCP", "RMCE", "RMCJ", "RMCK"] {
            candidates.push((
                RetroRewindFileRole::LicenseSave,
                root.join(region).join("rksys.dat"),
            ));
        }
    }
    candidates.extend(
        config
            .roots
            .get("retrorewind-rating")
            .into_iter()
            .flatten()
            .map(|path| (RetroRewindFileRole::Rating, path.clone())),
    );
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for (role, path) in candidates {
        checked_local_path(&path)?;
        if !seen.insert(path_key(&path)) {
            continue;
        }
        if let Some(metadata) = checked_metadata(&path)? {
            if metadata.is_file() {
                files.push(RetroRewindFile {
                    role,
                    path,
                    bytes: metadata.len(),
                });
            }
        }
    }
    Ok(files)
}

pub fn choose_retro_rewind_save(
    config: &AdapterConfig,
    allow_missing: bool,
) -> Result<Option<PathBuf>, InspectError> {
    if let Some(path) = config.overrides.get("dolphin:retrorewind") {
        checked_local_path(path)?;
        match checked_metadata(path)? {
            Some(metadata) if metadata.is_dir() => return Ok(Some(path.clone())),
            Some(_) => return Err(InspectError::InvalidConfig),
            None if allow_missing => return Ok(Some(path.clone())),
            None => {}
        }
    }
    for path in config.roots.get("retrorewind").into_iter().flatten() {
        if is_file(&path.join("rksys.dat"))? {
            return Ok(Some(path.clone()));
        }
        for region in ["RMCP", "RMCE", "RMCJ", "RMCK"] {
            if is_file(&path.join(region).join("rksys.dat"))? {
                return Ok(Some(path.clone()));
            }
        }
    }
    if allow_missing {
        for root in config.roots.get("dolphin").into_iter().flatten() {
            if is_directory(root)? {
                let load = dolphin_setting(root, "LoadPath")?.unwrap_or_else(|| root.join("Load"));
                return Ok(Some(load.join(
                    "Riivolution/WheelWizard/RetroRewind6/riivolution/save/RetroWFC",
                )));
            }
        }
    }
    Ok(None)
}

/// All ordered NAND roots for a Wii adapter, preserving compatibility with
/// callers that supply only the original Dolphin User-root map.
/// A custom Dolphin NAND replaces the default for that installation. An
/// unavailable custom drive must not silently redirect recovery to Wii/.
#[cfg(feature = "experimental-restore")]
pub(crate) fn recovery_nand(config: &AdapterConfig, user_key: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    for user in config.roots.get(user_key)? {
        let custom = dolphin_setting(user, "NANDRootPath").ok()?;
        let root = custom.clone().unwrap_or_else(|| user.join("Wii"));
        if is_directory(&root).ok()? {
            candidates.push(root);
        } else if custom.is_some() {
            return None;
        }
    }
    let mut roots = unique(candidates).ok()?;
    if roots.len() == 1 { roots.pop() } else { None }
}

pub(crate) fn wii_nands(config: &AdapterConfig, user_key: &str) -> Vec<PathBuf> {
    let key = format!("{user_key}-nand");
    config.roots.get(&key).cloned().unwrap_or_else(|| {
        config
            .roots
            .get(user_key)
            .into_iter()
            .flatten()
            .map(|root| root.join("Wii"))
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "saveborne-location-rules-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn write(&self, relative: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }
        fn nand(&self, relative: &str, rating: bool) -> PathBuf {
            let path = self.write(
                &format!("{relative}/title/00010004/524d4350/data/rksys.dat"),
                b"unchanged-rksys-fixture",
            );
            if rating {
                self.write(
                    &format!("{relative}/shared2/Pulsar/RetroRewind6/RRRating.pul"),
                    b"unchanged-rating-fixture",
                );
            }
            path.parent().unwrap().into()
        }
        fn config(&self) -> Result<AdapterConfig, InspectError> {
            let mut config = AdapterConfig::default();
            config
                .roots
                .insert("dolphin".into(), vec![self.0.join("Dolphin")]);
            config
                .roots
                .insert("wheelwizard".into(), vec![self.0.join("Wizard")]);
            apply_location_rules(&mut config.roots, 0)?;
            Ok(config)
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let expected = fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.0.file_name().unwrap());
            assert_eq!(fs::canonicalize(&self.0).unwrap(), expected);
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn downloaded_pack_needs_a_save_but_not_a_rating_file() {
        let fixture = Fixture::new();
        let save = fixture.write(
            "Wizard/RetroRewind/riivolution/save/RetroWFC/RMCP/rksys.dat",
            b"pack-fixture",
        );
        let config = fixture.config().unwrap();
        assert_eq!(
            choose_retro_rewind_save(&config, false).unwrap().unwrap(),
            save.parent().unwrap().parent().unwrap()
        );
        assert_eq!(fs::read(save).unwrap(), b"pack-fixture");
    }

    #[test]
    fn finds_recomp_save_without_dolphin_and_does_not_select_whole_nand() {
        for layout in ["Recomp/Nand", "Recomp/UserData/NAND"] {
            let fixture = Fixture::new();
            let save = fixture.nand(&format!("Wizard/{layout}"), true);
            let config = fixture.config().unwrap();
            assert_eq!(
                choose_retro_rewind_save(&config, false).unwrap(),
                Some(save.clone())
            );
            assert_ne!(save, fixture.0.join("Wizard").join(layout));
            assert_eq!(
                fs::read(save.join("rksys.dat")).unwrap(),
                b"unchanged-rksys-fixture"
            );
            assert!(!fixture.0.join("Dolphin").exists());
        }
    }

    #[test]
    fn active_recomp_precedes_inactive_imported_and_riivolution_copies() {
        let fixture = Fixture::new();
        let old = fixture.write("Dolphin/Load/Riivolution/WheelWizard/RetroRewind6/riivolution/save/RetroWFC/RMCP/rksys.dat", b"inactive-dolphin-fixture");
        let imported = fixture.nand("Wizard/Recomp/Nand", true);
        let private = fixture.nand("Wizard/Recomp/UserData/NAND", true);
        for (copy, expected) in [(false, &private), (true, &imported)] {
            fixture.write(
                "Wizard/config.json",
                serde_json::to_string(
                    &serde_json::json!({"EnableRecomp":true,"RecompCopyDolphinNand":copy}),
                )
                .unwrap()
                .as_bytes(),
            );
            assert_eq!(
                choose_retro_rewind_save(&fixture.config().unwrap(), false)
                    .unwrap()
                    .as_ref(),
                Some(expected)
            );
        }
        // Choosing Dolphin data explicitly restores the pack's precedence.
        fixture.write(
            "Wizard/config.json",
            br#"{"EnableRecomp":true,"RecompUseDolphinData":true}"#,
        );
        assert_eq!(
            choose_retro_rewind_save(&fixture.config().unwrap(), false)
                .unwrap()
                .unwrap(),
            old.parent().unwrap().parent().unwrap()
        );
        assert_eq!(fs::read(old).unwrap(), b"inactive-dolphin-fixture");
    }

    #[test]
    fn honors_configured_dolphin_load_nand_and_recomp_toml_paths() {
        let fixture = Fixture::new();
        fixture.write("Wizard/config.json", br#"{"UserFolderPath":"../Portable/User","DolphinLocation":"../Binary/Dolphin.exe","EnableRecomp":true}"#);
        fixture.write(
            "Portable/User/Config/Dolphin.ini",
            b"[General]\nNANDRootPath=../../RemoteNAND\nLoadPath=../../Mods\n",
        );
        fs::create_dir_all(fixture.0.join("Binary/User")).unwrap();
        fixture.write(
            "Wizard/Recomp/UserData/Config.toml",
            b"[paths]\nnand_root = '../../../AlternateNAND'\n",
        );
        let remote = fixture.nand("RemoteNAND", true);
        let active = fixture.nand("AlternateNAND", true);
        let config = fixture.config().unwrap();
        assert_eq!(config.roots["dolphin"][0], fixture.0.join("Portable/User"));
        assert_eq!(config.roots["dolphin"][1], fixture.0.join("Binary/User"));
        assert!(
            config.roots["retrorewind"].contains(
                &fixture
                    .0
                    .join("Mods/Riivolution/WheelWizard/RetroRewind6/riivolution/save/RetroWFC")
            )
        );
        assert_eq!(
            choose_retro_rewind_save(&config, false).unwrap(),
            Some(active)
        );
        let discovered = crate::discover_adapters(&config).unwrap();
        let row = discovered
            .iter()
            .find(|row| row.id == "dolphin-wii:00010004524D4350")
            .unwrap();
        assert_eq!(row.path, remote);
        let peer = crate::target_from_adapter_id(&config, &row.id)
            .unwrap()
            .unwrap();
        assert_eq!(peer.path, remote);
        crate::validate_adapter_destination(&config, &peer, &peer.path).unwrap();
        assert_eq!(
            fs::read(remote.join("rksys.dat")).unwrap(),
            b"unchanged-rksys-fixture"
        );
        let mut selected = AdapterConfig::default();
        selected
            .roots
            .insert("dolphin".into(), vec![fixture.0.join("explicit-user")]);
        selected
            .roots
            .insert("wheelwizard".into(), vec![fixture.0.join("Wizard")]);
        apply_location_rules(&mut selected.roots, 1).unwrap();
        assert_eq!(
            selected.roots["dolphin"][0],
            fixture.0.join("explicit-user")
        );
    }

    #[test]
    fn vanilla_nand_and_empty_pack_do_not_hide_an_existing_recomp_save() {
        let fixture = Fixture::new();
        fixture.nand("Dolphin/Wii", false);
        assert!(
            choose_retro_rewind_save(&fixture.config().unwrap(), false)
                .unwrap()
                .is_none()
        );
        fs::create_dir_all(
            fixture
                .0
                .join("Wizard/RetroRewind/riivolution/save/RetroWFC"),
        )
        .unwrap();
        let live = fixture.nand("Wizard/Recomp/UserData/NAND", true);
        assert_eq!(
            choose_retro_rewind_save(&fixture.config().unwrap(), false).unwrap(),
            Some(live)
        );
    }

    #[test]
    fn malformed_active_settings_fail_closed_instead_of_selecting_an_inactive_save() {
        let fixture = Fixture::new();
        fixture.nand("Wizard/Recomp/Nand", true);
        fixture.write("Wizard/config.json", b"{invalid");
        assert!(fixture.config().is_err());
        fixture.write("Wizard/config.json", br#"{"EnableRecomp":true}"#);
        fixture.write(
            "Wizard/Recomp/UserData/Config.toml",
            b"[paths]\nnand_root = [invalid\n",
        );
        assert!(fixture.config().is_err());
    }

    #[test]
    fn peer_placeholder_requires_existing_user_root_and_honors_load_path_without_writes() {
        let fixture = Fixture::new();
        assert!(
            choose_retro_rewind_save(&fixture.config().unwrap(), true)
                .unwrap()
                .is_none()
        );
        fixture.write(
            "Dolphin/Config/Dolphin.ini",
            b"[General]\nLoadPath = ../custom-load\n",
        );
        let config = fixture.config().unwrap();
        assert!(choose_retro_rewind_save(&config, false).unwrap().is_none());
        assert_eq!(
            choose_retro_rewind_save(&config, true).unwrap().unwrap(),
            fixture
                .0
                .join("custom-load/Riivolution/WheelWizard/RetroRewind6/riivolution/save/RetroWFC")
        );
        assert!(!fixture.0.join("custom-load").exists());
    }
}
