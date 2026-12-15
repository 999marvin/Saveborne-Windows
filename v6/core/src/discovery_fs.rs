use crate::InspectError;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};

pub(crate) struct ScanBudget {
    remaining: usize,
}

impl ScanBudget {
    pub fn new() -> Self {
        Self { remaining: 50_000 }
    }

    pub fn limited(remaining: usize) -> Self {
        Self { remaining }
    }

    fn consume(&mut self) -> Result<(), InspectError> {
        self.remaining = self
            .remaining
            .checked_sub(1)
            .ok_or(InspectError::InvalidConfig)?;
        Ok(())
    }
}

pub(crate) fn is_redirect(metadata: &Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

/// Reject redirects in every existing component, including Windows junctions.
pub(crate) fn checked_metadata(path: &Path) -> Result<Option<Metadata>, InspectError> {
    let mut result = None;
    for ancestor in path.ancestors() {
        if ancestor.as_os_str().is_empty() {
            continue;
        }
        match fs::symlink_metadata(ancestor) {
            Ok(metadata) if is_redirect(&metadata) => return Err(InspectError::InvalidConfig),
            Ok(metadata) => {
                if ancestor == path {
                    result = Some(metadata);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(InspectError::FileAccess),
        }
    }
    Ok(result)
}

/// Local destination policy shared by discovery and receive-plan preflight.
/// This rejects aliases before metadata access. It is not a write-time lock.
pub(crate) fn checked_local_path(path: &Path) -> Result<(), InspectError> {
    checked_path_syntax(path)?;
    checked_metadata(path)?;
    Ok(())
}
// Metadata-free validation for protected configuration loading. Runtime callers
// still use checked_local_path and native handle pinning before filesystem work.
pub(crate) fn checked_path_syntax(path: &Path) -> Result<(), InspectError> {
    use std::path::Component;
    if !path.is_absolute()
        || path.components().any(|part| match part {
            Component::ParentDir => true,
            Component::Normal(value) => !value
                .to_str()
                .is_some_and(crate::payload::windows_component),
            #[cfg(windows)]
            Component::Prefix(prefix) => !matches!(prefix.kind(), std::path::Prefix::Disk(_)),
            _ => false,
        })
    {
        return Err(InspectError::InvalidConfig);
    }
    Ok(())
}

/// Component boundaries prevent sibling-prefix collisions. Platform case rules
/// are shared by root deduplication and destination containment.
pub(crate) fn path_key(path: &Path) -> Vec<String> {
    path.components()
        .map(|part| {
            let text = part.as_os_str().to_string_lossy();
            if cfg!(windows) {
                text.to_lowercase()
            } else {
                text.into_owned()
            }
        })
        .collect()
}

pub(crate) fn children(path: &Path, budget: &mut ScanBudget) -> Result<Vec<PathBuf>, InspectError> {
    if !checked_metadata(path)?.is_some_and(|metadata| metadata.is_dir()) {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(path).map_err(|_| InspectError::FileAccess)? {
        budget.consume()?;
        let entry = entry.map_err(|_| InspectError::FileAccess)?;
        let metadata = entry.metadata().map_err(|_| InspectError::FileAccess)?;
        if !is_redirect(&metadata) {
            result.push(entry.path());
        }
    }
    result.sort();
    Ok(result)
}

/// A presence check must not enumerate/sort a whole save directory. Stop at
/// the first ordinary entry while retaining the shared redirect and scan limits.
pub(crate) fn has_children(path: &Path, budget: &mut ScanBudget) -> Result<bool, InspectError> {
    if !checked_metadata(path)?.is_some_and(|metadata| metadata.is_dir()) {
        return Ok(false);
    }
    for entry in fs::read_dir(path).map_err(|_| InspectError::FileAccess)? {
        budget.consume()?;
        let entry = entry.map_err(|_| InspectError::FileAccess)?;
        let metadata = entry.metadata().map_err(|_| InspectError::FileAccess)?;
        if !is_redirect(&metadata) {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn walk(
    path: &Path,
    recursive: bool,
    budget: &mut ScanBudget,
) -> Result<Vec<PathBuf>, InspectError> {
    let mut pending = vec![(path.to_path_buf(), 0)];
    let mut result = Vec::new();
    while let Some((directory, depth)) = pending.pop() {
        if depth > 64 {
            return Err(InspectError::InvalidConfig);
        }
        for child in children(&directory, budget)? {
            if recursive && checked_metadata(&child)?.is_some_and(|metadata| metadata.is_dir()) {
                pending.push((child.clone(), depth + 1));
            }
            result.push(child);
        }
    }
    result.sort();
    Ok(result)
}

pub(crate) fn relative_name(path: &Path, root: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for component in relative.components() {
        let std::path::Component::Normal(part) = component else {
            return None;
        };
        let part = part.to_str()?;
        if !crate::payload::windows_component(part) {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_presence_stops_at_the_first_entry_and_keeps_scan_limits() {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("saveborne-presence-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        assert!(!has_children(&root, &mut ScanBudget::limited(0)).unwrap());
        assert!(!has_children(&root.join("missing"), &mut ScanBudget::limited(0)).unwrap());
        for i in 0..64 { fs::write(root.join(format!("save-{i}.dat")), b"progress").unwrap(); }
        assert!(has_children(&root, &mut ScanBudget::limited(1)).unwrap());
        assert!(matches!(has_children(&root, &mut ScanBudget::limited(0)), Err(InspectError::InvalidConfig)));
        assert!(!has_children(&root.join("save-0.dat"), &mut ScanBudget::limited(1)).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn refuses_redirected_roots_and_skips_redirected_children() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-redirect-{}-{unique}",
            std::process::id()
        ));
        let root = base.join("scan");
        let outside = base.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("private.sav"), b"fixture").unwrap();
        fs::write(outside.join("Dolphin.exe"), b"not-an-executable").unwrap();
        let link = root.join("redirect");
        #[cfg(windows)]
        {
            let result = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .output()
                .unwrap();
            assert!(result.status.success(), "Fixture junction creation failed");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(checked_metadata(&link).is_err());
        assert!(has_children(&link, &mut ScanBudget::new()).is_err());
        assert!(!has_children(&root, &mut ScanBudget::new()).unwrap());
        assert!(checked_metadata(&link.join("private.sav")).is_err());
        assert!(checked_metadata(&link.join("missing.sav")).is_err());
        let mut config = crate::AdapterConfig::default();
        config.roots.insert("mgba".into(), vec![root.clone()]);
        assert!(crate::target_from_adapter_id(&config, "mgba:redirect/missing.sav").is_err());
        assert!(crate::emulator_settings::configured_path("redirect/../new.sav", &root).is_err());
        assert!(
            walk(&root, true, &mut ScanBudget::new())
                .unwrap()
                .is_empty()
        );
        let mut inventory = crate::LocationSearch::new(vec![root.clone()]);
        let progress = inventory.step(100);
        assert!(progress.complete);
        assert!(progress.found.is_empty());
        assert_eq!(progress.skipped, 1);
        assert_eq!(fs::read(outside.join("private.sav")).unwrap(), b"fixture");
        #[cfg(windows)]
        fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        fs::remove_file(&link).unwrap();
        fs::remove_dir_all(base).unwrap();
    }
}
