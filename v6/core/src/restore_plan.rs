use crate::{InspectError, SnapshotPreview};
use serde::Deserialize;
use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use zeroize::Zeroizing;

const MAX_CONFIG_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum DestinationStatus {
    Configured,
    OverrideNeedsReview,
    Disabled,
    KindMismatch,
    Ambiguous,
    SharedDestination,
    OverlappingDestination,
    PathNeedsReview,
    Unmapped,
}

impl DestinationStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Configured => "Configured path",
            Self::OverrideNeedsReview => "Override needs review",
            Self::Disabled => "Disabled in V5",
            Self::KindMismatch => "File or folder type differs",
            Self::Ambiguous => "Duplicate V5 target",
            Self::SharedDestination => "Multiple targets use this path",
            Self::OverlappingDestination => "Save destinations overlap",
            Self::PathNeedsReview => "Path needs review",
            Self::Unmapped => "No explicit V5 destination",
        }
    }
}

#[derive(Debug)]
pub struct RestoreDestination {
    pub status: DestinationStatus,
    pub path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct LegacyConfig {
    config_version: u32,
    #[serde(default)]
    custom_targets: Vec<CustomTarget>,
    #[serde(default)]
    path_overrides: BTreeMap<String, PathBuf>,
    #[serde(default)]
    enabled_targets: BTreeMap<String, bool>,
    #[serde(default)]
    paths: BTreeMap<String, String>,
    #[serde(default)]
    cemu: LegacyCemu,
}

#[derive(Default, Deserialize)]
struct LegacyCemu {
    #[serde(default)]
    mlc_path: String,
    #[serde(default)]
    show_system_titles: bool,
}

#[derive(Default)]
pub(crate) struct DiscoverySettings {
    pub enabled: BTreeMap<String, bool>,
    pub overrides: BTreeMap<String, PathBuf>,
    pub roots: BTreeMap<String, Vec<PathBuf>>,
    pub custom: Vec<LibraryTarget>,
    pub show_cemu_system_titles: bool,
}

pub(crate) fn discovery_settings(path: Option<&Path>) -> Result<DiscoverySettings, InspectError> {
    let Some(path) = path else {
        return Ok(DiscoverySettings::default());
    };
    let config = read_config(path)?;
    settings_from_config(config)
}
pub(crate) fn discovery_settings_from_bytes(
    bytes: &[u8],
) -> Result<DiscoverySettings, InspectError> {
    settings_from_config(parse_config(bytes)?)
}
fn settings_from_config(config: LegacyConfig) -> Result<DiscoverySettings, InspectError> {
    let custom = configured_target_rows(&config)
        .into_iter()
        .take(config.custom_targets.len())
        .collect();
    let mut roots = BTreeMap::new();
    for (field, adapter) in [("dolphin_root", "dolphin"), ("quiver_root", "quiver")] {
        if let Some(value) = config
            .paths
            .get(field)
            .filter(|value| !value.trim().is_empty())
        {
            roots.insert(adapter.into(), vec![PathBuf::from(value)]);
        }
    }
    if !config.cemu.mlc_path.trim().is_empty() {
        roots.insert("cemu".into(), vec![PathBuf::from(&config.cemu.mlc_path)]);
    }
    Ok(DiscoverySettings {
        enabled: config.enabled_targets,
        overrides: config.path_overrides,
        roots,
        custom,
        show_cemu_system_titles: config.cemu.show_system_titles,
    })
}

#[derive(Deserialize)]
struct CustomTarget {
    id: String,
    #[serde(default)]
    title_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    emulator: String,
    path: PathBuf,
    kind: String,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
}

fn enabled_by_default() -> bool {
    true
}

/// Read only the selected V5 configuration and match explicit target IDs.
/// A configured path is a display candidate, not authorization to restore.
pub fn compare_destinations(
    preview: &SnapshotPreview,
    config_path: &Path,
) -> Result<Vec<RestoreDestination>, InspectError> {
    let config = read_config(config_path)?;
    Ok(compare(&preview.targets, &config))
}

fn read_config(config_path: &Path) -> Result<LegacyConfig, InspectError> {
    let config_file = File::open(config_path).map_err(|_| InspectError::InvalidConfig)?;
    let mut buffer = Zeroizing::new(Vec::new());
    config_file
        .take((MAX_CONFIG_BYTES + 1) as u64)
        .read_to_end(&mut buffer)
        .map_err(|_| InspectError::InvalidConfig)?;
    if buffer.len() > MAX_CONFIG_BYTES {
        return Err(InspectError::InvalidConfig);
    }
    parse_config(&buffer)
}
fn parse_config(buffer: &[u8]) -> Result<LegacyConfig, InspectError> {
    if buffer.len() > MAX_CONFIG_BYTES {
        return Err(InspectError::InvalidConfig);
    }
    let config_bytes = buffer.strip_prefix(b"\xef\xbb\xbf").unwrap_or(buffer);
    let config: LegacyConfig =
        serde_json::from_slice(config_bytes).map_err(|_| InspectError::InvalidConfig)?;
    if config.config_version == 0 {
        return Err(InspectError::InvalidConfig);
    }
    Ok(config)
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct LibraryTarget {
    pub id: String,
    pub title_id: String,
    pub name: String,
    pub emulator: String,
    /// Presentation only; never a runtime/process/restore identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_emulator: Option<String>,
    pub kind: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub review: String,
    /// Local adapter evidence only. Neither display names nor legacy target IDs
    /// alone imply a canonical game or save compatibility.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<crate::CatalogGame>,
}

/// Preview explicit custom targets and known built-in overrides without accessing saves or credentials.
pub fn configured_targets(config_path: &Path) -> Result<Vec<LibraryTarget>, InspectError> {
    let config = read_config(config_path)?;
    Ok(configured_target_rows(&config))
}

fn configured_target_rows(config: &LegacyConfig) -> Vec<LibraryTarget> {
    let mut targets: Vec<_> = config
        .custom_targets
        .iter()
        .map(|record| crate::TargetPreview {
            id: record.id.clone(),
            name: record.name.clone(),
            emulator: record.emulator.clone(),
            kind: record.kind.clone(),
            archive: String::new(),
            archive_sha256: String::new(),
            content_signature: String::new(),
            source_modified_unix: None,
            payload: None,
        })
        .collect();
    let custom_ids: HashSet<_> = config
        .custom_targets
        .iter()
        .map(|target| target.id.as_str())
        .collect();
    for id in config.path_overrides.keys() {
        if custom_ids.contains(id.as_str()) {
            continue;
        }
        let metadata = if id == "twilitrealm:zelda-tp" {
            Some((
                "The Legend of Zelda: Twilight Princess".to_owned(),
                "TwilitRealm",
                "FILE",
            ))
        } else if id == "dolphin:retrorewind" {
            // A legacy ID names a storage format, not a confirmed runtime.
            Some(("Mario Kart Wii — RetroRewind".to_owned(), "Wii save", "DIR"))
        } else if let Some(title) = id.strip_prefix("cemu:") {
            if title.len() == 16 && title.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                Some((
                    format!("Wii U {}", title.to_ascii_uppercase()),
                    "Cemu",
                    "DIR",
                ))
            } else {
                None
            }
        } else {
            None
        };
        if let Some((name, emulator, kind)) = metadata {
            targets.push(crate::TargetPreview {
                id: id.clone(),
                name,
                emulator: emulator.into(),
                kind: kind.into(),
                archive: String::new(),
                archive_sha256: String::new(),
                content_signature: String::new(),
                source_modified_unix: None,
                payload: None,
            });
        }
    }
    let destinations = compare(&targets, config);
    targets
        .iter()
        .zip(destinations)
        .enumerate()
        .map(|(index, (target, destination))| LibraryTarget {
            display_emulator: None,
            game: None,
            id: target.id.clone(),
            title_id: config
                .custom_targets
                .get(index)
                .map(|record| record.title_id.clone())
                .unwrap_or_else(|| target.id.strip_prefix("cemu:").unwrap_or("").to_owned()),
            name: if target.name.trim().is_empty() {
                target.id.clone()
            } else {
                target.name.clone()
            },
            emulator: target.emulator.clone(),
            kind: target.kind.clone(),
            path: config
                .path_overrides
                .get(&target.id)
                .cloned()
                .or_else(|| {
                    config
                        .custom_targets
                        .get(index)
                        .map(|record| record.path.clone())
                })
                .or(destination.path)
                .unwrap_or_default(),
            enabled: config
                .enabled_targets
                .get(&target.id)
                .copied()
                .unwrap_or_else(|| {
                    config
                        .custom_targets
                        .get(index)
                        .is_none_or(|record| record.enabled)
                }),
            review: destination.status.label().to_owned(),
        })
        .collect()
}

fn compare(targets: &[crate::TargetPreview], config: &LegacyConfig) -> Vec<RestoreDestination> {
    let mut custom = BTreeMap::new();
    let mut duplicate_ids = HashSet::new();
    for record in &config.custom_targets {
        if custom.insert(record.id.as_str(), record).is_some() {
            duplicate_ids.insert(record.id.as_str());
        }
    }
    let mut destinations: Vec<_> = targets
        .iter()
        .map(|target| {
            if duplicate_ids.contains(target.id.as_str()) {
                return RestoreDestination {
                    status: DestinationStatus::Ambiguous,
                    path: None,
                };
            }
            let record = custom.get(target.id.as_str());
            // V5 adds custom targets directly. Only discovered built-ins use path overrides.
            let candidate = record.map(|entry| &entry.path).or_else(|| {
                if target.id.starts_with("custom:") {
                    None
                } else {
                    config.path_overrides.get(&target.id)
                }
            });
            let Some(path) = candidate else {
                return RestoreDestination {
                    status: DestinationStatus::Unmapped,
                    path: None,
                };
            };
            let status = if !local_absolute_candidate(path) {
                DestinationStatus::PathNeedsReview
            } else if !matches!(target.kind.as_str(), "FILE" | "DIR")
                || record.is_some_and(|entry| entry.kind != target.kind)
            {
                DestinationStatus::KindMismatch
            } else if !config
                .enabled_targets
                .get(&target.id)
                .copied()
                .unwrap_or_else(|| record.is_none_or(|entry| entry.enabled))
            {
                DestinationStatus::Disabled
            } else if record.is_some() {
                DestinationStatus::Configured
            } else {
                DestinationStatus::OverrideNeedsReview
            };
            RestoreDestination {
                status,
                path: Some(path.clone()),
            }
        })
        .collect();
    let mut shared = BTreeMap::new();
    for (index, destination) in destinations.iter().enumerate() {
        if matches!(
            destination.status,
            DestinationStatus::Configured | DestinationStatus::OverrideNeedsReview
        ) {
            if let Some(path) = &destination.path {
                let normalized: PathBuf = path.components().collect();
                let text = normalized.to_string_lossy();
                let key = if cfg!(windows) {
                    text.to_lowercase()
                } else {
                    text.into_owned()
                };
                shared.entry(key).or_insert_with(Vec::new).push(index);
            }
        }
    }
    for indices in shared.values().filter(|indices| indices.len() > 1) {
        for &index in indices {
            destinations[index].status = DestinationStatus::SharedDestination;
        }
    }
    // Compare lexical components only. Resolving paths could access live saves.
    let mut overlapping = HashSet::new();
    for (path, indices) in &shared {
        if !indices.iter().any(|&index| targets[index].kind == "DIR") {
            continue;
        }
        let prefix = format!("{path}{}", std::path::MAIN_SEPARATOR);
        for (child, children) in shared.range(prefix.clone()..) {
            if !child.starts_with(&prefix) {
                break;
            }
            overlapping.extend(indices.iter().copied());
            overlapping.extend(children.iter().copied());
        }
    }
    for index in overlapping {
        destinations[index].status = DestinationStatus::OverlappingDestination;
    }
    destinations
}

fn local_absolute_candidate(path: &Path) -> bool {
    let mut components = path.components();
    #[cfg(windows)]
    if !matches!(
        components.next(),
        Some(Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_))
    ) {
        return false;
    }
    matches!(components.next(), Some(Component::RootDir))
        && components.clone().count() > 0
        && components.all(|component| match component {
            Component::Normal(value) => {
                let value = value.to_string_lossy();
                !value.contains([':', '\0'])
                    && (!cfg!(windows) || crate::payload::windows_component(&value))
            }
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TargetPreview;
    use serde_json::json;

    #[test]
    fn previews_custom_library_without_serializing_credentials() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "saveborne-library-{}-{unique}.json",
            std::process::id()
        ));
        let base = if cfg!(windows) {
            "C:/Fixture/"
        } else {
            "/Fixture/"
        };
        let config = json!({
            "config_version": 5,
            "cloud": {"recovery_key":"secret-fixture-only", "token":"private-fixture-only"},
            "custom_targets": [
                {"id":"custom:kart","name":"Kart 日本語","emulator":"Dolphin","kind":"FILE","path":format!("{base}kart.sav")},
                {"id":"custom:old","kind":"FILE","path":format!("{base}old.sav"),"enabled":true},
                {"id":"custom:other","name":"Other source-port save","emulator":"Custom engine","kind":"DIR","path":format!("{base}Other")}
            ],
            "enabled_targets": {"custom:old":false},
            "path_overrides": {
                "twilitrealm:zelda-tp":format!("{base}Zelda.gci"),
                "dolphin:retrorewind":format!("{base}RetroWFC"),
                "cemu:000500001014B800":format!("{base}cemu/user"),
                "cemu:malformed":format!("{base}ignored"),
                "unknown:stale":format!("{base}ignored")
            }
        });
        let mut bytes = vec![0xef, 0xbb, 0xbf];
        bytes.extend(serde_json::to_vec(&config).unwrap());
        std::fs::write(&path, &bytes).unwrap();
        let rows = configured_targets(&path).unwrap();
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[0].name, "Kart 日本語");
        assert_eq!(rows[0].emulator, "Dolphin");
        assert!(rows[0].enabled);
        assert_eq!(rows[1].name, "custom:old");
        assert!(!rows[1].enabled);
        assert_eq!(rows[1].review, "Disabled in V5");
        assert_eq!(rows[2].emulator, "Custom engine");
        assert_eq!(rows[2].kind, "DIR");
        let twilight = rows
            .iter()
            .find(|row| row.id == "twilitrealm:zelda-tp")
            .unwrap();
        assert_eq!(twilight.kind, "FILE");
        assert_eq!(twilight.review, "Override needs review");
        assert_eq!(rows.iter().filter(|row| row.emulator == "Cemu").count(), 1);
        assert!(rows.iter().any(|row| row.id == "dolphin:retrorewind"));
        let output = serde_json::to_string(&rows).unwrap();
        assert!(!output.contains("secret-fixture-only"));
        assert!(!output.contains("private-fixture-only"));
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let native_path: Vec<u16> = path.as_os_str().encode_wide().collect();
            let mut display = vec![0; 4096];
            let result = unsafe {
                crate::saveborne_configured_targets(
                    native_path.as_ptr(),
                    native_path.len(),
                    display.as_mut_ptr(),
                    display.len(),
                )
            };
            assert_eq!(result, 0);
            let end = display.iter().position(|&unit| unit == 0).unwrap();
            let display = String::from_utf16(&display[..end]).unwrap();
            assert_eq!(display, output);
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        std::fs::remove_file(path).unwrap();
    }

    fn target(id: &str) -> TargetPreview {
        TargetPreview {
            id: id.into(),
            name: id.into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            archive: "targets/test.tar.gz".into(),
            archive_sha256: String::new(),
            content_signature: String::new(),
            source_modified_unix: None,
            payload: None,
        }
    }

    #[test]
    fn flags_folder_overlap_without_confusing_sibling_names() {
        let base = if cfg!(windows) {
            "C:/Fixture/"
        } else {
            "/Fixture/"
        };
        let config: LegacyConfig = serde_json::from_value(json!({
            "config_version": 5,
            "custom_targets": [
                {"id":"custom:folder", "kind":"DIR", "path":format!("{base}Saves")},
                {"id":"custom:child", "kind":"FILE", "path":format!("{base}Saves/game.sav")},
                {"id":"custom:sibling", "kind":"FILE", "path":format!("{base}Saves-old/game.sav")}
            ]
        }))
        .unwrap();
        let mut folder = target("custom:folder");
        folder.kind = "DIR".into();
        let results = compare(
            &[folder, target("custom:child"), target("custom:sibling")],
            &config,
        );
        assert_eq!(results[0].status, DestinationStatus::OverlappingDestination);
        assert_eq!(results[1].status, DestinationStatus::OverlappingDestination);
        assert_eq!(results[2].status, DestinationStatus::Configured);
    }

    #[test]
    fn reviews_v5_destinations_without_touching_them() {
        let base = if cfg!(windows) {
            "C:/MSS Test Saves/"
        } else {
            "/MSS Test Saves/"
        };
        let config: LegacyConfig = serde_json::from_value(json!({
            "config_version": 5,
            "cloud": { "recovery_key": "ignored fixture" },
            "custom_targets": [
                {"id":"custom:valid", "kind":"FILE", "path": format!("{base}valid.sav")},
                {"id":"custom:disabled", "kind":"FILE", "path": format!("{base}disabled.sav")},
                {"id":"custom:mismatch", "kind":"DIR", "path": format!("{base}folder")},
                {"id":"custom:duplicate", "kind":"FILE", "path": format!("{base}first")},
                {"id":"custom:duplicate", "kind":"FILE", "path": format!("{base}second")},
                {"id":"custom:relative", "kind":"FILE", "path": "relative.sav"},
                {"id":"custom:shared", "kind":"FILE", "path": format!("{base}shared.sav")}
            ],
            "path_overrides": {
                "custom:valid": "ignored stale override.sav",
                "dolphin:retrorewind": format!("{base}built-in.sav"),
                "other:shared": format!("{base}shared.sav"),
                "custom:unmapped": format!("{base}no-target.sav")
            },
            "enabled_targets": {"custom:disabled":false}
        }))
        .unwrap();
        let targets = [
            "custom:valid",
            "custom:disabled",
            "custom:mismatch",
            "custom:duplicate",
            "custom:relative",
            "dolphin:retrorewind",
            "custom:unmapped",
            "custom:shared",
            "other:shared",
        ]
        .map(target);
        let reviewed = compare(&targets, &config);
        assert_eq!(
            reviewed[0].path.as_deref(),
            Some(Path::new(&format!("{base}valid.sav")))
        );
        assert!(reviewed[3].path.is_none());
        assert!(reviewed[6].path.is_none());
        assert_eq!(
            reviewed
                .into_iter()
                .map(|row| row.status)
                .collect::<Vec<_>>(),
            vec![
                DestinationStatus::Configured,
                DestinationStatus::Disabled,
                DestinationStatus::KindMismatch,
                DestinationStatus::Ambiguous,
                DestinationStatus::PathNeedsReview,
                DestinationStatus::OverrideNeedsReview,
                DestinationStatus::Unmapped,
                DestinationStatus::SharedDestination,
                DestinationStatus::SharedDestination
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn flags_windows_namespace_and_unsafe_components_for_review() {
        for value in [
            r"C:\",
            r"C:save",
            r"\save",
            r"C:\saves\..\save",
            r"\\server\share\save",
            r"\\?\C:\save",
            r"C:\saves\NUL.sav",
            r"C:\saves\COM¹.sav",
            "C:/saves/bad\u{0001}name.sav",
            r"C:\save:stream",
            r"C:\save.",
        ] {
            assert!(!local_absolute_candidate(Path::new(value)), "{value}");
        }
        assert!(local_absolute_candidate(Path::new(
            r"D:\MSS 日本語\save.sav"
        )));
    }
}
