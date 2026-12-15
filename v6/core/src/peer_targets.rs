//! Reconstruct local destinations from logical V5 identities, never peer paths.
//! These are read-only plans. A restore still needs handle-based write guards.
use crate::adapters::{make_target, pretty_name};
use crate::discovery_fs::{
    ScanBudget, checked_local_path as safe_absolute, checked_metadata, children, path_key,
};
use crate::{AdapterConfig, InspectError, LibraryTarget};
use std::path::{Path, PathBuf};

fn identity_path(ident: &str) -> Option<PathBuf> {
    if ident.len() > 4096 {
        return None;
    }
    let mut path = PathBuf::new();
    for (index, part) in ident.split(['/', '\\']).enumerate() {
        if index >= 64 || !crate::payload::windows_component(part) {
            return None;
        }
        path.push(part);
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

fn anchor(config: &AdapterConfig, key: &str) -> Result<Option<PathBuf>, InspectError> {
    let Some(roots) = config.roots.get(key) else {
        return Ok(None);
    };
    anchor_paths(roots)
}

fn anchor_paths(roots: &[PathBuf]) -> Result<Option<PathBuf>, InspectError> {
    for root in roots {
        safe_absolute(root)?;
        if checked_metadata(root)?.is_some() {
            return Ok(Some(root.clone()));
        }
    }
    Ok(roots.first().cloned())
}

fn hex_title(ident: &str) -> bool {
    ident.len() == 16 && ident.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Return a reviewable local target for every V5 extra adapter family.
/// Unknown/unsafe identities and 3DS profiles with ambiguous identity are unmapped.
pub fn target_from_adapter_id(
    config: &AdapterConfig,
    id: &str,
) -> Result<Option<LibraryTarget>, InspectError> {
    let Some((key, ident)) = id.split_once(':') else {
        return Ok(None);
    };
    if key=="lichii" && hex_title(ident){return Ok(crate::discover_adapters(config)?.into_iter().find(|row|row.id==id));}
    let Some(relative) = identity_path(ident) else {
        return Ok(None);
    };
    let (root_key, emulator, kind, enabled) = match key {
        "melonds" => (key, "melonDS", "FILE", true),
        "mgba" => (key, "mGBA", "FILE", true),
        "duckstation" => (key, "DuckStation", "FILE", true),
        "pcsx2" => (key, "PCSX2", "FILE", true),
        "retroarch" => (key, "RetroArch", "FILE", true),
        "rmg" => (key, "RMG", "FILE", true),
        "ppsspp" => (key, "PPSSPP", "DIR", true),
        "rpcs3" => (key, "RPCS3", "DIR", true),
        "vita3k" => (key, "Vita3K", "DIR", true),
        "azahar" if hex_title(ident) => (key, "Azahar", "DIR", true),
        "citra" if hex_title(ident) => (key, "Citra", "DIR", true),
        "dolphin-wii" if hex_title(ident) => ("dolphin", "Dolphin Wii", "DIR", true),
        "primehack" if hex_title(ident) => (key, "PrimeHack", "DIR", true),
        "dolphin-gc" => (
            "dolphin",
            "Dolphin GameCube",
            if relative.extension().is_none() {
                "DIR"
            } else {
                "FILE"
            },
            true,
        ),
        "ryujinx" if ident == "user-save-store" => (key, "Ryujinx", "DIR", true),
        "yuzu" if ident == "user-save-store" => (key, "Yuzu", "DIR", true),
        "suyu" if ident == "user-save-store" => (key, "Suyu", "DIR", true),
        "lichii" if ident == "user-save-store" => (key, "Lichii", "DIR", true),
        "xenia" if ident == "content-store" => (key, "Xenia", "DIR", false),
        "xemu" if ident == "hdd" => ("xemu-hdd", "xemu", "FILE", false),
        "xemu" if ident == "eeprom" => ("xemu-eeprom", "xemu", "FILE", false),
        "mame" => (
            key,
            "MAME",
            if relative.extension().is_none() {
                "DIR"
            } else {
                "FILE"
            },
            true,
        ),
        "scummvm" => (
            key,
            "ScummVM",
            if relative.extension().is_none() {
                "DIR"
            } else {
                "FILE"
            },
            true,
        ),
        _ => return Ok(None),
    };
    let root = if matches!(key, "dolphin-wii" | "primehack") {
        anchor_paths(&crate::save_locations::wii_nands(config, root_key))?
    } else {
        anchor(config, root_key)?
    };
    let Some(root) = root else {
        return Ok(None);
    };
    let path = match key {
        "azahar" | "citra" => {
            let mut profiles = Vec::new();
            let mut budget = ScanBudget::limited(5000);
            for profile in children(&root, &mut budget)? {
                if !checked_metadata(&profile)?.is_some_and(|m| m.is_dir()) {
                    continue;
                }
                for identity in children(&profile, &mut budget)? {
                    let title = identity.join("title");
                    if checked_metadata(&title)?.is_some_and(|m| m.is_dir()) {
                        profiles.push(title);
                    }
                }
            }
            // V5 took an arbitrary first profile; require an unambiguous local one.
            if profiles.len() != 1 {
                return Ok(None);
            }
            profiles[0]
                .join(ident[..8].to_ascii_lowercase())
                .join(ident[8..].to_ascii_lowercase())
                .join("data")
        }
        "dolphin-wii" | "primehack" => root
            .join("title")
            .join(ident[..8].to_ascii_lowercase())
            .join(ident[8..].to_ascii_lowercase())
            .join("data"),
        "dolphin-gc" => root.join("GC").join(&relative),
        "ryujinx" | "yuzu" | "suyu" | "lichii" | "xemu" | "xenia" => root,
        _ => root.join(&relative),
    };
    safe_absolute(&path)?;
    let fallback = match key {
        "azahar" | "citra" => format!("Nintendo 3DS • {ident}"),
        "dolphin-wii" | "primehack" => format!("Wii title {ident}"),
        "ppsspp" | "rpcs3" | "vita3k" => format!("{emulator} • {ident}"),
        "ryujinx" | "yuzu" | "suyu" | "lichii" => format!("{emulator} user save store"),
        "xenia" => "Xenia content/save store (experimental)".into(),
        "xemu" if ident == "hdd" => "xemu Xbox HDD".into(),
        "xemu" => "xemu EEPROM".into(),
        _ => pretty_name(&relative),
    };
    let mut target = make_target(
        config,
        key,
        emulator,
        ident,
        fallback,
        path.clone(),
        kind,
        enabled,
    );
    if matches!(key, "ppsspp" | "rpcs3" | "vita3k") {
        if let Some(title) = crate::sfo::read_title(&path.join("PARAM.SFO")) {
            target.name = title;
        }
    }
    if key == "xemu" {
        target.title_id = if ident == "hdd" {
            "xbox_hdd.qcow2"
        } else {
            "eeprom.bin"
        }
        .into();
    }
    if !config.overrides.contains_key(id) {
        target.review = "Peer-created target; destination needs review".into();
    }
    Ok(Some(target))
}

/// V5 save-root containment checks plus exact whole-store identities. This is
/// preflight validation only; it cannot protect a subsequent open against races.
pub fn validate_adapter_destination(
    config: &AdapterConfig,
    target: &LibraryTarget,
    path: &Path,
) -> Result<(), InspectError> {
    safe_absolute(path)?;
    let Some(expected) = target_from_adapter_id(config, &target.id)? else {
        return Err(InspectError::InvalidConfig);
    };
    if target.emulator != expected.emulator || target.kind != expected.kind {
        return Err(InspectError::InvalidConfig);
    }
    let (key, ident) = target
        .id
        .split_once(':')
        .ok_or(InspectError::InvalidConfig)?;
    if key=="lichii" && hex_title(ident){
        // Map only an existing, unambiguous title/profile. No guessed user UUID
        // or destination created from a remote title identifier.
        let candidate=path_key(path);let valid=crate::lichii_save::parse(path).is_some_and(|entry|entry.title.eq_ignore_ascii_case(ident) && config.roots.get(key).into_iter().flatten().any(|root|path_key(root)==path_key(&entry.root)));
        return if valid && candidate==path_key(&expected.path){Ok(())}else{Err(InspectError::InvalidConfig)};
    }
    let root_key = match key {
        "dolphin-wii" | "dolphin-gc" => "dolphin",
        "xemu" if ident == "hdd" => "xemu-hdd",
        "xemu" => "xemu-eeprom",
        _ => key,
    };
    let exact = matches!(key, "xemu" | "xenia" | "ryujinx" | "yuzu" | "suyu" | "lichii");
    let candidate = path_key(path);
    let mut permitted = false;
    let roots = if matches!(key, "dolphin-wii" | "primehack") {
        crate::save_locations::wii_nands(config, root_key)
    } else {
        config.roots.get(root_key).cloned().unwrap_or_default()
    };
    for root in &roots {
        let root = match key {
            "dolphin-wii" | "primehack" => root.join("title"),
            "dolphin-gc" => root.join("GC"),
            _ => root.clone(),
        };
        safe_absolute(&root)?;
        let root = path_key(&root);
        if (exact && candidate == root)
            || (!exact && candidate.len() > root.len() && candidate.starts_with(&root))
        {
            permitted = true;
            break;
        }
    }
    if !permitted {
        return Err(InspectError::InvalidConfig);
    }
    if let Some(metadata) = checked_metadata(path)? {
        if (target.kind == "FILE" && !metadata.is_file())
            || (target.kind == "DIR" && !metadata.is_dir())
        {
            return Err(InspectError::InvalidConfig);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reconstructs_missing_local_saves_and_rejects_escape_or_container_substitution() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base =
            std::env::temp_dir().join(format!("saveborne-peer-{}-{unique}", std::process::id()));
        fs::create_dir_all(base.join("cards")).unwrap();
        let mut config = AdapterConfig::default();
        for key in [
            "mgba",
            "xemu-hdd",
            "xemu-eeprom",
            "ryujinx",
            "xenia",
            "azahar",
        ] {
            config.roots.insert(
                key.into(),
                vec![base.join(match key {
                    "mgba" => "cards",
                    "xemu-hdd" => "xbox_hdd.qcow2",
                    "xemu-eeprom" => "eeprom.bin",
                    _ => key,
                })],
            );
        }
        let target = target_from_adapter_id(&config, "mgba:Nested/New Game.sav")
            .unwrap()
            .unwrap();
        assert_eq!(target.path, base.join("cards/Nested/New Game.sav"));
        validate_adapter_destination(&config, &target, &target.path).unwrap();
        for path in [
            base.join("cards-other/save.sav"),
            base.join("cards"),
            base.join("cards/../outside.sav"),
            base.join("cards/save.sav:stream"),
        ] {
            assert!(validate_adapter_destination(&config, &target, &path).is_err());
        }
        for id in [
            "mgba:../outside.sav",
            "mgba:C:/outside.sav",
            "mgba:/absolute.sav",
            "mgba:a//b.sav",
            "mgba:a\\..\\b.sav",
            "mgba:NUL.sav",
            "azahar:invalid",
            "unknown:save",
        ] {
            assert!(
                target_from_adapter_id(&config, id).unwrap().is_none(),
                "{id}"
            );
        }
        let hdd = target_from_adapter_id(&config, "xemu:hdd")
            .unwrap()
            .unwrap();
        assert!(!hdd.enabled);
        validate_adapter_destination(&config, &hdd, &hdd.path).unwrap();
        assert!(validate_adapter_destination(&config, &hdd, &base.join("eeprom.bin")).is_err());
        for id in ["ryujinx:user-save-store", "xenia:content-store"] {
            let store = target_from_adapter_id(&config, id).unwrap().unwrap();
            validate_adapter_destination(&config, &store, &store.path).unwrap();
            assert!(
                validate_adapter_destination(&config, &store, &store.path.join("partial-store"))
                    .is_err()
            );
            assert_eq!(store.enabled, id.starts_with("ryujinx:"));
        }
        config
            .overrides
            .insert(target.id.clone(), base.join("outside.sav"));
        let overridden = target_from_adapter_id(&config, &target.id)
            .unwrap()
            .unwrap();
        assert_eq!(overridden.review, "Override needs review");
        assert!(validate_adapter_destination(&config, &overridden, &overridden.path).is_err());
        assert!(!base.join("cards/Nested").exists());
        assert!(!base.join("xbox_hdd.qcow2").exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn requires_an_existing_unambiguous_3ds_profile() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let base = std::env::temp_dir().join(format!(
            "saveborne-3ds-peer-{}-{unique}",
            std::process::id()
        ));
        let mut config = AdapterConfig::default();
        config.roots.insert("azahar".into(), vec![base.clone()]);
        let id = "azahar:0004000000123400";
        assert!(target_from_adapter_id(&config, id).unwrap().is_none());
        fs::create_dir_all(base.join("id0/id1/title")).unwrap();
        let target = target_from_adapter_id(&config, id).unwrap().unwrap();
        assert_eq!(
            target.path,
            base.join("id0/id1/title/00040000/00123400/data")
        );
        validate_adapter_destination(&config, &target, &target.path).unwrap();
        fs::create_dir_all(base.join("id0/other-profile/title")).unwrap();
        assert!(target_from_adapter_id(&config, id).unwrap().is_none());
        assert!(validate_adapter_destination(&config, &target, &target.path).is_err());
        assert!(!base.join("id0/id1/title/00040000").exists());
        fs::remove_dir_all(base).unwrap();
    }
}
