//! Read-only Quiver 3/4 metadata interpretation. Independent implementation;
//! upstream file/field evidence is recorded in MIGRATION.md, not copied code.
use crate::discovery_fs::{ScanBudget, checked_local_path, checked_metadata, children, path_key};
use crate::emulator_settings::configured_path;
use crate::{AdapterConfig, InspectError, LibraryTarget};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
};
use unicode_casefold::UnicodeCaseFold;
use zeroize::Zeroizing;

fn file(path: &Path) -> bool {
    checked_metadata(path)
        .ok()
        .flatten()
        .is_some_and(|m| m.is_file())
}
pub(super) fn directory(path: &Path) -> bool {
    checked_metadata(path)
        .ok()
        .flatten()
        .is_some_and(|m| m.is_dir())
}
pub(crate) fn is_library_root(root: &Path) -> bool {
    if checked_local_path(root).is_err() || !directory(root) {
        return false;
    }
    if file(&root.join("installs.json")) && file(&root.join("library.json")) {
        return true;
    }
    ["apps.json", "games.json"]
        .iter()
        .any(|name| file(&root.join(name)))
        && (directory(&root.join("Apps"))
            || file(&root.join("settings.json"))
            || file(&root.join("QuiverLauncher.exe"))
            || file(&root.join("current/QuiverLauncher.exe")))
}
pub(crate) fn automatic_roots_near(executable: &Path) -> Vec<PathBuf> {
    if checked_local_path(executable).is_err() || !file(executable) {
        return Vec::new();
    }
    let Some(parent) = executable.parent() else {
        return Vec::new();
    };
    let mut candidates = vec![parent.to_path_buf(), parent.join("data")];
    if parent
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("current"))
    {
        if let Some(outer) = parent.parent() {
            candidates.push(outer.to_path_buf());
            candidates.push(outer.join("data"));
        }
    }
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|root| is_library_root(root) && seen.insert(path_key(root)))
        .collect()
}
pub(super) fn json(path: &Path) -> Result<Option<Value>, InspectError> {
    let Some(metadata) = checked_metadata(path)? else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return Err(InspectError::InvalidConfig);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    crate::snapshot_source::open_source(path)
        .map_err(|_| InspectError::FileAccess)?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::FileAccess)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(InspectError::InvalidConfig);
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    serde_json::from_slice(bytes)
        .map(Some)
        .map_err(|_| InspectError::InvalidConfig)
}
pub(super) fn get<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}
pub(super) fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    get(value, key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}
fn selected_root(selected: &Path) -> Result<PathBuf, InspectError> {
    checked_local_path(selected)?;
    let name = selected.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut root = if [
        "Apps",
        "apps.json",
        "games.json",
        "installs.json",
        "library.json",
        "settings.json",
        "apps-folder.json",
    ]
    .iter()
    .any(|n| name.eq_ignore_ascii_case(n))
    {
        selected
            .parent()
            .ok_or(InspectError::InvalidConfig)?
            .to_path_buf()
    } else {
        selected.to_path_buf()
    };
    if !is_library_root(&root) && is_library_root(&root.join("data")) {
        root = root.join("data");
    } else if name.eq_ignore_ascii_case("current") && !is_library_root(&root) {
        if let Some(parent) = root.parent().filter(|p| is_library_root(p)) {
            root = parent.to_path_buf();
        }
    }
    Ok(root)
}
fn v3_path(value: &str, root: &Path) -> Result<PathBuf, InspectError> {
    let direct = configured_path(value, root)?;
    if directory(&direct) || Path::new(value.trim()).is_absolute() {
        return Ok(direct);
    }
    let current = configured_path(value, &root.join("current"))?;
    Ok(if directory(&current) { current } else { direct })
}
pub(super) fn target_id(folder: &str) -> String {
    format!("quiver:{}",folder.chars().flat_map(char::to_lowercase).case_fold().collect::<String>())
}
pub(super) fn recomp_label(entry: Option<&Value>) -> Option<String> {
    let name = text(entry?, "projectName")?;
    if name.chars().count() > 80 || name.chars().any(char::is_control) { return None; }
    Some(format!("{name} (Quiver)"))
}
fn target(
    folder: &str,
    name: &str,
    install: &Path,
    config: &AdapterConfig,
    entry: Option<&Value>,
) -> Option<LibraryTarget> {
    if !crate::payload::windows_component(folder) || !directory(install) {
        return None;
    }
    let save = ["saves", "save"]
        .iter()
        .map(|name| install.join(name))
        .find(|path| directory(path))?;
    let id = target_id(folder);
    let override_path = config.overrides.get(&id);
    Some(LibraryTarget {
        display_emulator: recomp_label(entry),
        game: None,
        name: if name.trim().is_empty() {
            folder
        } else {
            name.trim()
        }
        .into(),
        emulator: "Quiver".into(),
        kind: "DIR".into(),
        title_id: folder.into(),
        path: override_path.cloned().unwrap_or(save),
        enabled: config.enabled.get(&id).copied().unwrap_or(false),
        id,
        review: if override_path.is_some() {
            "Override needs review"
        } else {
            "Quiver save folder; review before enabling"
        }
        .into(),
    })
}
fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
        || std::fs::canonicalize(a)
            .ok()
            .zip(std::fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| path_key(&a) == path_key(&b))
}
/// A legacy ID cannot silently select between distinct installations. An explicit
/// override resolves this by mapping both discoveries to the reviewed same path.
pub(crate) fn merge_targets(targets: &mut Vec<LibraryTarget>, incoming: Vec<LibraryTarget>) {
    let mut positions = targets
        .iter()
        .enumerate()
        .map(|(index, row)| (row.id.clone(), index))
        .collect::<HashMap<_, _>>();
    for row in incoming {
        if let Some(&index) = positions.get(&row.id) {
            let existing = &mut targets[index];
            if !same_path(&existing.path, &row.path) {
                existing.enabled = false;
                existing.review="Multiple Quiver save locations share this ID. Choose an explicit path override before enabling.".into();
            }
        } else {
            positions.insert(row.id.clone(), targets.len());
            targets.push(row);
        }
    }
}
fn deduplicated(rows: Vec<LibraryTarget>) -> Vec<LibraryTarget> {
    let mut result = Vec::new();
    merge_targets(&mut result, rows);
    result
}
/// Inspect selected V3/V4 metadata or an explicitly selected V3 Apps directory.
/// Only known save subdirectories are targets; installation bytes are never read.
pub fn discover_quiver(
    selected: &Path,
    config: &AdapterConfig,
) -> Result<Vec<LibraryTarget>, InspectError> {
    inspect(selected, config, true, |_,_,_,_| {})
}

pub(crate) fn installed_games(selected: &Path) -> Result<Vec<crate::rom_library::RomGame>, InspectError> {
    if !is_library_root(&selected_root(selected)?){return Ok(Vec::new());}
    let mut games=Vec::new();
    inspect(selected,&AdapterConfig::default(),false,|folder,name,install,catalog|{
        if !directory(install) || checked_local_path(install).is_err(){return;}
        let preferred=catalog.and_then(|v|get(v,"launcher")).and_then(|v|get(v,"preferredExecutables"));
        let os=if cfg!(windows){"windows"}else{"linux"};
        let preferred=preferred.and_then(|v|get(v,os)).and_then(Value::as_array);
        let mut candidates=std::collections::BTreeMap::new();
        // Downloaded asset executables can be extractors/installers. Only the
        // project's launch preferences can select a program automatically.
        if let Some(paths)=preferred.filter(|paths|paths.len()<=64){
            for value in paths.iter().filter_map(Value::as_str){
                let parts=value.split(['/', '\\']).collect::<Vec<_>>();
                if parts.is_empty() || parts.iter().any(|part|!crate::payload::windows_component(part)){continue;}
                let path=parts.iter().fold(install.to_path_buf(),|p,part|p.join(part));
                if launch_program(&path){candidates.entry(path_key(&path)).or_insert(path);}
            }
        }
        // With no unique declared executable, show the installed game and ask
        // for its program once. Never guess an extractor/helper from filenames.
        let path=if candidates.len()==1{candidates.into_values().next().unwrap()}else{install.to_path_buf()};
        let platform=super::locations::identity(catalog,folder,name).map(|g|g.identity.platform).unwrap_or_default();
        games.push(crate::rom_library::RomGame{id:target_id(folder),name:name.into(),emulator:"Quiver".into(),display_emulator:recomp_label(catalog),adapter:"quiver".into(),title_id:folder.into(),platform,rom_path:path});
    })?;
    Ok(games)
}

pub(crate) fn launch_program(path: &Path) -> bool {
    if checked_local_path(path).is_err(){return false;}
    let Some(metadata)=checked_metadata(path).ok().flatten().filter(|m|m.is_file()) else{return false;};
    #[cfg(windows)] {let _=metadata;path.extension().is_some_and(|ext|ext.eq_ignore_ascii_case("exe"))}
    #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;metadata.permissions().mode() & 0o111 != 0}
    #[cfg(not(any(windows,unix)))] {let _=metadata;false}
}

fn inspect(
    selected: &Path,
    config: &AdapterConfig,
    saves: bool,
    mut installed: impl FnMut(&str,&str,&Path,Option<&Value>),
) -> Result<Vec<LibraryTarget>, InspectError> {
    let root = selected_root(selected)?;
    let mut targets = Vec::new();
    if let Some(installs) = json(&root.join("installs.json"))? {
        let installs = installs
            .as_object()
            .filter(|v| v.len() <= 10_000)
            .ok_or(InspectError::InvalidConfig)?;
        let apps = json(&root.join("apps-folder.json"))?;
        let apps = match apps.as_ref().and_then(|v| text(v, "path")) {
            Some(path) if Path::new(path).is_absolute() => {
                let path = PathBuf::from(path);
                checked_local_path(&path)?;
                path
            }
            Some(_) => return Err(InspectError::InvalidConfig),
            None => root.join("apps"),
        };
        // Optional human-readable names. Oversized/invalid caches do not authorize
        // another path and are ignored; the installation folder is the fallback.
        let catalog = json(&root.join("catalog.json")).ok().flatten();
        for (key, entry) in installs {
            let Some(folder) =
                text(entry, "folder").filter(|s| crate::payload::windows_component(s))
            else {
                continue;
            };
            let install = if let Some(dir) = text(entry, "dir") {
                if !Path::new(dir).is_absolute() {
                    continue;
                }
                let path = PathBuf::from(dir);
                if checked_local_path(&path).is_err() {
                    continue;
                }
                path
            } else {
                let mut path = apps.clone();
                if let Some(group) = text(entry, "group") {
                    let parts = group.split('/').collect::<Vec<_>>();
                    if parts.len() > 16
                        || parts.iter().any(|s| !crate::payload::windows_component(s))
                    {
                        continue;
                    }
                    for part in parts {
                        path.push(part);
                    }
                }
                path.join(folder)
            };
            let name = catalog
                .as_ref()
                .and_then(|c| c.get(key))
                .and_then(|v| text(v, "name"))
                .unwrap_or(folder);
            installed(folder,name,&install,catalog.as_ref().and_then(|c|c.get(key)));
            if !saves {continue;}
            if let Some(rows)=super::locations::targets(&root,key,folder,name,&install,catalog.as_ref().and_then(|c|c.get(key)),config) {
                targets.extend(rows);
            } else if let Some(row) = target(folder, name, &install, config, catalog.as_ref().and_then(|c|c.get(key))) {
                targets.push(row);
            } else {
                targets.extend(super::inferred::targets(folder,name,&install,catalog.as_ref().and_then(|c|c.get(key)),config));
            }
        }
        return Ok(deduplicated(targets));
    }
    let library = match json(&root.join("apps.json"))? {
        Some(v) => Some(v),
        None => json(&root.join("games.json"))?,
    };
    let settings = json(&root.join("settings.json"))?;
    let mut app_roots = Vec::new();
    if let Some(value) = settings.as_ref().and_then(|v| text(v, "appsPath")) {
        app_roots.push(v3_path(value, &root)?);
    }
    app_roots.push(root.join("Apps"));
    let entries = if let Some(library) = library {
        match library {
            Value::Array(entries) => entries,
            Value::Object(_) => match get(&library, "apps") {
                Some(Value::Array(entries)) => entries.clone(),
                None => Vec::new(),
                _ => return Err(InspectError::InvalidConfig),
            },
            _ => Vec::new(),
        }
    } else {
        let mut budget = ScanBudget::new();
        let mut result = Vec::new();
        for apps in &app_roots {
            for path in children(apps, &mut budget)? {
                if let Some(folder) = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.starts_with('.'))
                {
                    result.push(serde_json::json!({"folderName":folder,"name":folder}));
                }
            }
        }
        result
    };
    if entries.len() > 10_000 {
        return Err(InspectError::InvalidConfig);
    }
    for entry in entries {
        let Some(folder) =
            text(&entry, "folderName").filter(|s| crate::payload::windows_component(s))
        else {
            continue;
        };
        let mut candidates = Vec::new();
        if let Some(path) = text(&entry, "installPath") {
            candidates.push(v3_path(path, &root)?);
        }
        candidates.extend(app_roots.iter().map(|p| p.join(folder)));
        let Some(install) = candidates.into_iter().find(|p| directory(p)) else {
            continue;
        };
        let name = text(&entry, "customDisplayName")
            .or_else(|| text(&entry, "name"))
            .unwrap_or(folder);
        installed(folder,name,&install,Some(&entry));
        if !saves {continue;}
        if let Some(rows)=super::locations::targets(&root,folder,folder,name,&install,Some(&entry),config) {
            targets.extend(rows);
        } else if let Some(row) = target(folder, name, &install, config, Some(&entry)) {
            targets.push(row);
        } else {
            targets.extend(super::inferred::targets(folder,name,&install,Some(&entry),config));
        }
    }
    Ok(deduplicated(targets))
}
