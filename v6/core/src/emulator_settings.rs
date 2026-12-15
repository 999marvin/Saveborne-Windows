//! Bounded, read-only settings primitives. No interpolation or shell evaluation.
use crate::{InspectError, discovery_fs::checked_metadata};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

pub(crate) fn read_text(path: &Path) -> Result<Option<String>, InspectError> {
    let Some(metadata) = checked_metadata(path)? else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(InspectError::InvalidConfig);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| InspectError::FileAccess)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::FileAccess)?;
    if bytes.len() > 1024 * 1024 {
        return Err(InspectError::InvalidConfig);
    }
    let text = String::from_utf8(bytes).map_err(|_| InspectError::InvalidConfig)?;
    Ok(Some(text.trim_start_matches('\u{feff}').to_owned()))
}

/// INI keys/sections are case insensitive, duplicate keys use the last value.
/// Values are literal: percent signs, backslashes and '#' inside values survive.
pub(crate) fn ini_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut current = "";
    let mut result = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            current = header.trim();
        } else if current.eq_ignore_ascii_case(section) {
            if let Some((name, value)) = line.split_once('=') {
                if name.trim().eq_ignore_ascii_case(key) {
                    result = Some(value.trim().to_owned());
                }
            }
        }
    }
    result
}

/// Resolve a documented relative setting against its application's data root.
/// Normalize relative parent components without escaping a volume root. Reject
/// ambiguous drive-relative paths, device namespaces and redirected ancestors.
pub(crate) fn configured_path(value: &str, base: &Path) -> Result<PathBuf, InspectError> {
    let value = value.trim();
    let value = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    if value.contains('\0') || value.contains('%') || value.starts_with('~') {
        return Err(InspectError::InvalidConfig);
    }
    let value = value.replace('\\', "/");
    if value.starts_with("//") || value.starts_with("/??/") {
        return Err(InspectError::InvalidConfig);
    }
    let path = PathBuf::from(value);
    if path.has_root() && !path.is_absolute() {
        return Err(InspectError::InvalidConfig);
    }
    if path.components().any(|part| match part {
        Component::Normal(name) => !name.to_str().is_some_and(crate::payload::windows_component),
        #[cfg(windows)]
        Component::Prefix(prefix) => !matches!(prefix.kind(), std::path::Prefix::Disk(_)),
        _ => false,
    }) {
        return Err(InspectError::InvalidConfig);
    }
    let path = if path.is_absolute() {
        path
    } else {
        base.join(path)
    };
    if !path.is_absolute() {
        return Err(InspectError::InvalidConfig);
    }
    checked_metadata(&path)?;
    let mut normalized = PathBuf::new();
    for part in path.components() {
        if matches!(part, Component::ParentDir) {
            if !normalized.pop() {
                return Err(InspectError::InvalidConfig);
            }
        } else if !matches!(part, Component::CurDir) {
            normalized.push(part.as_os_str());
        }
    }
    crate::discovery_fs::checked_local_path(&normalized)?;
    Ok(normalized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_settings_reads_and_rejects_non_utf8_without_rewriting() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-settings-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("settings.ini");
        assert!(read_text(&path).unwrap().is_none());
        let original = [0xff, 0xfe, 0x00, 0x00];
        std::fs::write(&path, original).unwrap();
        assert!(read_text(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(1024 * 1024 + 1).unwrap();
        drop(file);
        assert!(read_text(&path).is_err());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 1024 * 1024 + 1);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_literal_ini_values_and_rejects_ambiguous_destinations() {
        let text = "; comment\n[Folders]\nMemoryCards = old\nMEMORYCARDS = \"cards/#named\"\n[Other]\nMemoryCards = ignored\n";
        assert_eq!(
            ini_value(text, "folders", "memorycards").unwrap(),
            "\"cards/#named\""
        );
        let base = std::env::temp_dir();
        assert_eq!(
            configured_path("\"cards/#named\"", &base).unwrap(),
            base.join("cards/#named")
        );
        for value in [
            "../../../../../../../../../../../../../../../../outside",
            "D:relative",
            "//server/share",
            "\\\\?\\C:\\bad",
            "cards/file:stream",
            "%UNKNOWN%/cards",
            "~/cards",
            "NUL",
            "cards/ending.",
        ] {
            assert!(configured_path(value, &base).is_err(), "{value}");
        }
    }
}
