mod library;
mod locations;
mod inferred;
pub use library::discover_quiver;
pub(crate) use library::{automatic_roots_near, is_library_root, merge_targets};
pub(crate) use library::{installed_games, launch_program};
#[cfg(test)]
mod regression;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AdapterConfig;
    use std::fs;

    #[test]
    fn preserves_v5_selection_modes_ids_and_save_only_targets() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-quiver-{}-{unique}", std::process::id()));
        fs::create_dir_all(root.join("Apps/Straße/saves")).unwrap();
        fs::create_dir_all(root.join("Apps/Unknown")).unwrap();
        fs::write(root.join("Apps/Straße/game.z64"), b"fixture-rom").unwrap();
        fs::write(root.join("apps.json"), r#"{"apps":[{"folderName":"Straße","customDisplayName":"Known Port"},{"folderName":"Unknown"},{"folderName":"../outside"}]}"#).unwrap();
        let config = AdapterConfig::default();
        for selected in [&root, &root.join("Apps"), &root.join("apps.json")] {
            let rows = discover_quiver(selected, &config).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, "quiver:strasse");
            assert_eq!(rows[0].name, "Known Port");
            assert_eq!(rows[0].path, root.join("Apps/Straße/saves"));
            assert!(!rows[0].enabled);
        }
        fs::remove_file(root.join("apps.json")).unwrap();
        assert_eq!(discover_quiver(&root, &config).unwrap().len(), 1);
        fs::write(root.join("apps.json"), b"{broken").unwrap();
        assert!(discover_quiver(&root, &config).is_err());
        assert_eq!(
            fs::read(root.join("Apps/Straße/game.z64")).unwrap(),
            b"fixture-rom"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
