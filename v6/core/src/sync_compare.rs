//! Read-only sync observations. These results never authorize a later transfer.
use crate::{BackupSource, LibraryTarget, RemoteTarget, SaveborneConfiguration, SyncAction};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonStatus {
    Identical,
    Send,
    Receive,
    Conflict,
    NoSave,
    LocalOnly,
    RemoteOnly,
    Disabled,
    KindMismatch,
    UnsafeSource,
    SourceChanged,
    PairedSaveRequired,
}
#[derive(Serialize)]
pub struct SaveComparison {
    pub id: String,
    pub name: String,
    pub emulator: String,
    pub status: ComparisonStatus,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ComparisonError {
    InvalidInventory,
    InvalidState,
    Cancelled,
}

/// Local paths come from host discovery using the current profile, never from
/// peer metadata. No timestamps, display-name matching or filesystem writes.
/// Re-observe both sides and check running processes before any future transfer.
pub fn compare_saves(
    config: &SaveborneConfiguration,
    local: &[LibraryTarget],
    remote: &[RemoteTarget],
    peer: &str,
    cancel: &AtomicBool,
) -> Result<Vec<SaveComparison>, ComparisonError> {
    let mut ids = HashSet::new();
    if local.len() > 5000 || remote.len() > 5000 || local.iter().any(|t| !ids.insert(&t.id)) {
        return Err(ComparisonError::InvalidInventory);
    }
    let mut peers = BTreeMap::new();
    for target in remote {
        if !crate::peer_download::valid_target(target)
            || peers.insert(target.id.as_str(), target).is_some()
        {
            return Err(ComparisonError::InvalidInventory);
        }
    }
    let state = config
        .sync_baselines()
        .map_err(|_| ComparisonError::InvalidState)?;
    let paths = local
        .iter()
        .map(|t| crate::discovery_fs::path_key(&t.path))
        .collect::<Vec<_>>();
    let mut overlaps = HashSet::new();
    let mut ordered = paths
        .iter()
        .enumerate()
        .filter(|(_, path)| !path.is_empty())
        .collect::<Vec<_>>();
    ordered.sort_by(|a, b| a.1.cmp(b.1));
    // Sorted descendants are contiguous; a blocked ancestor marks its complete
    // range, not just its first child. Sibling-prefix strings are not ancestors.
    let mut ancestors: Vec<(usize, &Vec<String>)> = Vec::new();
    for (index, path) in ordered {
        while ancestors
            .last()
            .is_some_and(|(_, parent)| !path.starts_with(parent))
        {
            ancestors.pop();
        }
        if let Some((parent, _)) = ancestors.last() {
            overlaps.insert(*parent);
            overlaps.insert(index);
        }
        ancestors.push((index, path));
    }
    let mut rows = Vec::new();
    for (index, target) in local.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(ComparisonError::Cancelled);
        }
        let other = peers.remove(target.id.as_str());
        let source = BackupSource {
            id: target.id.clone(),
            name: target.name.clone(),
            emulator: target.emulator.clone(),
            kind: target.kind.clone(),
            path: target.path.clone(),
            enabled: target.enabled,
            rating_companion: None,
            paired_store: None,
        };
        let status = if !target.enabled || config.enabled(&target.id) == Some(false) {
            ComparisonStatus::Disabled
        } else if overlaps.contains(&index)
            || config.authorize_backup_source(&source).is_err()
            || crate::discovery_fs::checked_local_path(&target.path).is_err()
        {
            ComparisonStatus::UnsafeSource
        } else if other.is_some_and(|t| t.kind != target.kind) {
            ComparisonStatus::KindMismatch
        } else if target.id == "dolphin:retrorewind" {
            ComparisonStatus::PairedSaveRequired
        } else {
            match crate::discovery_fs::checked_metadata(&target.path) {
                Err(_) => ComparisonStatus::UnsafeSource,
                Ok(metadata) => {
                    let signature = if metadata.is_some() {
                        crate::legacy_content_signature(&source, cancel).map(Some)
                    } else {
                        Ok(None)
                    };
                    match signature {
                        Err(_) => ComparisonStatus::SourceChanged,
                        Ok(signature) => match other {
                            None => {
                                if signature.is_some() {
                                    ComparisonStatus::LocalOnly
                                } else {
                                    ComparisonStatus::NoSave
                                }
                            }
                            Some(remote) => match state
                                .plan(
                                    &target.id,
                                    peer,
                                    signature.as_deref(),
                                    remote.signature.as_deref(),
                                )
                                .map_err(|_| ComparisonError::InvalidState)?
                            {
                                SyncAction::Identical => ComparisonStatus::Identical,
                                SyncAction::Send => ComparisonStatus::Send,
                                SyncAction::Receive => ComparisonStatus::Receive,
                                SyncAction::Conflict => ComparisonStatus::Conflict,
                                SyncAction::NoSave => ComparisonStatus::NoSave,
                            },
                        },
                    }
                }
            }
        };
        rows.push(SaveComparison {
            id: target.id.clone(),
            name: target.name.clone(),
            emulator: target.emulator.clone(),
            status,
        });
    }
    for target in peers.into_values() {
        rows.push(SaveComparison {
            id: target.id.clone(),
            name: target.name.clone(),
            emulator: target.emulator.clone(),
            status: ComparisonStatus::RemoteOnly,
        });
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(ComparisonError::Cancelled);
    }
    rows.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf};
    struct Fixture(PathBuf);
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
    fn compares_three_way_state_and_holds_unknown_disabled_paired_or_overlapping_sources() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let fixture = Fixture(std::env::temp_dir().join(format!(
            "saveborne-comparison-{}-{unique}",
            std::process::id()
        )));
        fs::create_dir(&fixture.0).unwrap();
        let cases = [
            ("identical", b"A", ComparisonStatus::Identical),
            ("send", b"B", ComparisonStatus::Send),
            ("receive", b"A", ComparisonStatus::Receive),
            ("conflict", b"C", ComparisonStatus::Conflict),
            ("unknown", b"A", ComparisonStatus::Conflict),
            ("local", b"A", ComparisonStatus::LocalOnly),
            ("disabled", b"A", ComparisonStatus::Disabled),
            ("kind", b"A", ComparisonStatus::KindMismatch),
            ("override", b"A", ComparisonStatus::Identical),
        ];
        let mut records = Vec::new();
        for (name, bytes, _) in &cases {
            let path = fixture.0.join(format!("{name}.sav"));
            fs::write(&path, bytes).unwrap();
            records.push(serde_json::json!({"id":format!("custom:{name}"),"name":name,"emulator":"Fixture","kind":"FILE","path":path,"enabled":*name!="disabled"}));
        }
        let override_path = fixture.0.join("chosen.sav");
        fs::write(&override_path, b"A").unwrap();
        for name in ["overlap-a", "overlap-b"] {
            records.push(serde_json::json!({"id":format!("custom:{name}"),"name":name,"kind":"FILE","path":fixture.0.join("identical.sav")}));
        }
        let file = fixture.0.join("legacy.json");
        let original=serde_json::to_vec(&serde_json::json!({"config_version":4,"custom_targets":records,"path_overrides":{"custom:override":override_path}})).unwrap();
        fs::write(&file, &original).unwrap();
        let mut config = SaveborneConfiguration::import_v5(&file).unwrap();
        let mut locals = crate::configured_targets(&file).unwrap();
        assert_eq!(
            locals
                .iter()
                .find(|t| t.id == "custom:override")
                .unwrap()
                .path,
            override_path
        );
        // Remove intentional overlaps for the matrix, then exercise them below.
        let overlaps = locals.split_off(cases.len());
        let sig = |bytes: &[u8]| {
            let path = fixture.0.join("hash-input.sav");
            fs::write(&path, bytes).unwrap();
            crate::legacy_content_signature(
                &BackupSource {
                    id: "custom:hash".into(),
                    name: "hash".into(),
                    emulator: "Fixture".into(),
                    kind: "FILE".into(),
                    path,
                    enabled: true,
                    rating_companion: None,
                    paired_store: None,
                },
                &AtomicBool::new(false),
            )
            .unwrap()
        };
        let a = sig(b"A");
        let b = sig(b"B");
        let peer = format!("trusted:{}", "1".repeat(64));
        let mut state = config.sync_baselines().unwrap();
        for id in ["send", "receive", "conflict"] {
            state
                .record_verified(&format!("custom:{id}"), &peer, &a, &a, &a, "fixture")
                .unwrap();
        }
        config.set_sync_baselines(&state).unwrap();
        let mut remote = Vec::new();
        for (name, _, _) in &cases {
            if *name == "local" {
                continue;
            }
            let signature = if matches!(*name, "receive" | "conflict" | "unknown") {
                &b
            } else {
                &a
            };
            remote.push(serde_json::from_value::<RemoteTarget>(serde_json::json!({"id":format!("custom:{name}"),"kind":if *name=="kind" {"DIR"}else{"FILE"},"exists":true,"size":1,"signature":signature})).unwrap());
        }
        let rows =
            compare_saves(&config, &locals, &remote, &peer, &AtomicBool::new(false)).unwrap();
        for (name, bytes, status) in &cases {
            assert_eq!(
                rows.iter()
                    .find(|t| t.id == format!("custom:{name}"))
                    .unwrap()
                    .status,
                *status
            );
            assert_eq!(
                fs::read(fixture.0.join(format!("{name}.sav"))).unwrap(),
                bytes.as_slice()
            );
        }
        let held = compare_saves(&config, &overlaps, &[], &peer, &AtomicBool::new(false)).unwrap();
        assert!(
            held.iter()
                .all(|t| t.status == ComparisonStatus::UnsafeSource)
        );
        let mut one = locals.remove(0);
        one.id = "dolphin:retrorewind".into();
        assert_eq!(
            compare_saves(&config, &[one], &[], &peer, &AtomicBool::new(false)).unwrap()[0].status,
            ComparisonStatus::PairedSaveRequired
        );
        let remote_only =
            compare_saves(&config, &[], &remote, &peer, &AtomicBool::new(false)).unwrap();
        assert!(
            remote_only
                .iter()
                .all(|t| t.status == ComparisonStatus::RemoteOnly)
        );
        assert_eq!(fs::read(&file).unwrap(), original);
        remote.push(remote[0].clone());
        assert!(matches!(
            compare_saves(&config, &[], &remote, &peer, &AtomicBool::new(false)),
            Err(ComparisonError::InvalidInventory)
        ));
        assert!(matches!(
            compare_saves(&config, &[], &[], &peer, &AtomicBool::new(true)),
            Err(ComparisonError::Cancelled)
        ));
    }
}
