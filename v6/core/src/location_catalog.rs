use crate::{ExecutableLocation, InspectError};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_CACHE_BYTES: usize = 2 * 1024 * 1024;
static TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn valid_cache_path(path: &Path) -> bool {
    path.is_absolute()
        && path
            .file_name()
            .is_some_and(|name| name == "installations-v1.json")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "cache")
        && path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .is_some_and(|name| name == "Saveborne")
        && !path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
}

fn validate_entries(
    entries: Vec<ExecutableLocation>,
) -> Result<Vec<ExecutableLocation>, InspectError> {
    if entries.len() > 10_000 {
        return Err(InspectError::InvalidConfig);
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for entry in entries {
        if !entry.executable.is_absolute()
            || entry
                .executable
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
            || entry
                .executable
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(crate::location_search::adapter_for_executable)
                != Some(entry.adapter.as_str())
        {
            return Err(InspectError::InvalidConfig);
        }
        let key = if cfg!(windows) {
            entry.executable.to_string_lossy().to_lowercase()
        } else {
            entry.executable.to_string_lossy().into_owned()
        };
        if seen.insert(key) {
            result.push(entry);
        }
    }
    Ok(result)
}

pub fn load_location_catalog(path: &Path) -> Result<Vec<ExecutableLocation>, InspectError> {
    if !valid_cache_path(path) {
        return Err(InspectError::InvalidArguments);
    }
    if crate::discovery_fs::checked_metadata(path)?.is_none() {
        return Ok(Vec::new());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| InspectError::FileAccess)?
        .take((MAX_CACHE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::FileAccess)?;
    if bytes.len() > MAX_CACHE_BYTES {
        return Err(InspectError::InvalidConfig);
    }
    let entries = serde_json::from_slice(&bytes).map_err(|_| InspectError::InvalidConfig)?;
    validate_entries(entries)
}

/// Persist only Saveborne's installation-location cache, using same-directory replacement.
pub fn save_location_catalog(
    path: &Path,
    entries: Vec<ExecutableLocation>,
) -> Result<(), InspectError> {
    if !valid_cache_path(path) {
        return Err(InspectError::InvalidArguments);
    }
    crate::discovery_fs::checked_metadata(path)?;
    let entries = validate_entries(entries)?;
    let bytes = crate::native_json::json_bytes(&entries, MAX_CACHE_BYTES)?;
    let parent = path.parent().ok_or(InspectError::InvalidArguments)?;
    fs::create_dir_all(parent).map_err(|_| InspectError::FileAccess)?;
    let temporary = parent.join(format!(
        ".installations-{}-{}.tmp",
        std::process::id(),
        TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .map_err(|_| InspectError::FileAccess)?;
    let result = (|| {
        file.write_all(&bytes)
            .map_err(|_| InspectError::FileAccess)?;
        file.sync_all().map_err(|_| InspectError::FileAccess)?;
        drop(file);
        fs::rename(&temporary, path).map_err(|_| InspectError::FileAccess)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_only_valid_installation_metadata_in_its_owned_location() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-cache-{}-{unique}", std::process::id()));
        let path = root.join("Saveborne/cache/installations-v1.json");
        assert!(load_location_catalog(&path).unwrap().is_empty());
        let entries = vec![ExecutableLocation {
            adapter: "dolphin".into(),
            executable: root.join("Portable/Dolphin.exe"),
        }];
        save_location_catalog(&path, entries.clone()).unwrap();
        assert_eq!(
            load_location_catalog(&path).unwrap()[0].executable,
            entries[0].executable
        );
        save_location_catalog(&path, entries.clone()).unwrap();
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        let original = fs::read(&path).unwrap();
        let invalid = vec![ExecutableLocation {
            adapter: "dolphin".into(),
            executable: root.join("private.sav"),
        }];
        assert!(save_location_catalog(&path, invalid).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        assert!(save_location_catalog(&root.join("private.sav"), entries).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
