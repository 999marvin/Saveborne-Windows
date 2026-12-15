//! Bounded, read-only evidence for installed ports without declared save places.
//! No game names, application-specific paths, payload reads or persisted guesses.
use super::{library, locations};
use crate::discovery_fs::{checked_local_path, checked_metadata, checked_path_syntax, children, path_key, ScanBudget};
use crate::{AdapterConfig, InspectError, LibraryTarget};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const MAX_ENTRIES: usize = 8192;
const MAX_DEPTH: usize = 8;

fn excluded(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    locations::private_part(&name) || name.starts_with('.') || name.contains("cache")
        || matches!(name.as_str(), "bin" | "lib" | "libs" | "code" | "content" | "assets"
            | "resources" | "shaders" | "tools" | "src" | "source" | "include" | "obj"
            | "build" | "target" | "research" | "tests" | "test" | "fixtures" | "docs"
            | "mods" | "plugins" | "logs" | "screenshots" | "captures")
}

fn save_file(path: &Path, size: u64) -> bool {
    if size == 0 || size > 256 * 1024 * 1024 || !locations::safe_file(path) { return false; }
    // Ambiguous .bin/.dat/config files require declared/selected metadata.
    matches!(path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase().as_str(),
        "sav" | "srm" | "gci" | "eep" | "fla" | "sra" | "mcd" | "mcr" | "mpk" | "rtc" | "nv" | "ps2")
}

fn evidence(install: &Path, max_entries: usize) -> Result<Vec<PathBuf>, InspectError> {
    checked_local_path(install)?;
    if !checked_metadata(install)?.is_some_and(|m| m.is_dir()) { return Ok(Vec::new()); }
    let mut budget = ScanBudget::limited(max_entries);
    let mut pending = vec![(install.to_path_buf(), 0)];
    let mut files = Vec::new();
    while let Some((directory, depth)) = pending.pop() {
        for path in children(&directory, &mut budget)? {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else { return Err(InspectError::InvalidConfig); };
            if excluded(name) { continue; }
            checked_path_syntax(&path)?;
            // Refuse redirects rather than following them, even inside a project.
            let Some(meta) = checked_metadata(&path)? else { return Err(InspectError::FileAccess); };
            if meta.is_dir() {
                if depth >= MAX_DEPTH { return Err(InspectError::InvalidConfig); }
                pending.push((path, depth + 1));
            } else if meta.is_file() && save_file(&path, meta.len()) { files.push(path); }
        }
    }
    Ok(files)
}

// Every ancestor is checked once, even when a save has hundreds of gallery files.
// The install itself is never a target. Unsafe enclosing stores stop expansion.
fn stores(install: &Path, files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut checked = BTreeMap::new();
    let mut candidates = BTreeMap::new();
    for file in files {
        let mut selected = file.clone();
        let mut parent = file.parent();
        while let Some(path) = parent {
            if path == install || !path.starts_with(install) { break; }
            let key = path_key(path);
            let safe = *checked.entry(key).or_insert_with(|| locations::safe_store(path));
            if !safe { break; }
            selected = path.to_path_buf();
            parent = path.parent();
        }
        candidates.entry(path_key(&selected)).or_insert(selected);
    }
    let roots = candidates.into_values().collect::<Vec<_>>();
    roots.iter().filter(|path| !roots.iter().any(|other| other.as_path() != path.as_path() && path.starts_with(other)))
        .cloned().collect()
}

pub(super) fn targets(folder: &str, name: &str, install: &Path, entry: Option<&Value>, config: &AdapterConfig) -> Vec<LibraryTarget> {
    let Ok(files) = evidence(install, MAX_ENTRIES) else { return Vec::new(); };
    let id = library::target_id(folder);
    let mut seen = BTreeSet::new();
    stores(install, files).into_iter().filter_map(|path| {
        if !seen.insert(path_key(&path)) { return None; }
        let metadata = checked_metadata(&path).ok().flatten()?;
        Some(LibraryTarget {
            id: id.clone(), title_id: folder.into(), name: name.into(), emulator: "Quiver".into(),
            display_emulator: library::recomp_label(entry),
            game: locations::identity(entry, folder, name),
            kind: if metadata.is_file() { "FILE" } else { "DIR" }.into(), path,
            enabled: config.enabled.get(&id).copied().unwrap_or(false),
            review: "Detected save files inside this Quiver installation; review before enabling".into(),
        })
    }).collect()
}

#[cfg(test)]
pub(super) fn bounded_evidence(install: &Path, max_entries: usize) -> Result<Vec<PathBuf>, InspectError> {
    evidence(install, max_entries)
}
