use super::*;
use crate::{AdapterConfig, LocationSearch, SaveLocationKind, WindowsScanRequest};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-quiver-fixture-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn put(&self, path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
    fn scan(&self) -> WindowsScanRequest {
        serde_json::from_value(json!({"locations":{"documents":self.0.join("Documents"),"local":self.0.join("Local"),"roaming":self.0.join("Roaming")}})).unwrap()
    }
    fn v3(&self, relative: &str, folder: &str) -> PathBuf {
        let root = self.0.join(relative);
        self.put(
            root.join("apps.json"),
            serde_json::to_vec(&json!({"apps":[{"folderName":folder,"name":"Known Port"}]}))
                .unwrap(),
        );
        self.put(
            root.join("Apps").join(folder).join("saves/slot.sav"),
            b"synthetic save bytes",
        );
        root
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::canonicalize(&self.0).unwrap(),
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.0.file_name().unwrap())
        );
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saveborne-quiver-fixture-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn v3_bom_pascal_case_relocated_apps_and_per_install_paths_preserve_legacy_ids() {
    let f = Fixture::new();
    let root = f.0.join("Launcher");
    f.put(
        root.join("settings.json"),
        b"\xef\xbb\xbf{\"AppsPath\":\"../OtherDrive/Ports\"}",
    );
    let slot = f.put(
        "OtherDrive/Ports/Straße/saves/slot.sav",
        b"progress to preserve",
    );
    let other = f.put("OwnInstall/save/slot.sav", b"independent progress");
    f.put(root.join("apps.json"),format!("\u{feff}{}",json!({"Apps":[{"FolderName":"Straße","CustomDisplayName":"Recompilation"},{"FolderName":"Own","InstallPath":f.0.join("OwnInstall"),"Name":"Own Port"}]})));
    let config = AdapterConfig::default();
    let rows = discover_quiver(&root, &config).unwrap();
    assert_eq!(rows.len(), 2);
    let row = rows.iter().find(|r| r.id == "quiver:strasse").unwrap();
    assert_eq!(row.name, "Recompilation");
    assert_eq!(row.path, slot.parent().unwrap());
    assert!(!row.enabled);
    assert!(
        rows.iter()
            .any(|r| r.id == "quiver:own" && r.path == other.parent().unwrap())
    );
    let exe = f.put(
        root.join("current/QuiverLauncher.exe"),
        b"not an executable",
    );
    assert_eq!(automatic_roots_near(&exe), vec![root.clone()]);
    assert_eq!(
        discover_quiver(exe.parent().unwrap(), &config)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(fs::read(slot).unwrap(), b"progress to preserve");
    assert_eq!(fs::read(other).unwrap(), b"independent progress");
}
#[test]
fn v4_portable_metadata_supports_external_apps_grouped_and_adopted_installations() {
    let f = Fixture::new();
    let root = f.0.join("Portable/data");
    let apps = f.0.join("AnotherDrive/Applications");
    f.put(root.join("library.json"), b"[]");
    f.put(
        root.join("apps-folder.json"),
        serde_json::to_vec(&json!({"path":apps})).unwrap(),
    );
    f.put(root.join("installs.json"),serde_json::to_vec(&json!({"catalog:game":{"folder":"Straße","group":"Ports/N64"},"custom:other":{"folder":"Own","dir":f.0.join("OlderLibrary/RenamedInstall")}})).unwrap());
    f.put(
        root.join("catalog.json"),
        br#"{"catalog:game":{"name":"Known V4 Port"}}"#,
    );
    let one = f.put(
        apps.join("Ports/N64/Straße/saves/slot.sav"),
        b"new progress",
    );
    let two = f.put(
        "OlderLibrary/RenamedInstall/save/slot.sav",
        b"adopted progress",
    );
    let exe = f.put("Portable/QuiverLauncher.exe", b"fixture executable");
    f.put("Portable/portable.txt", b"");
    assert_eq!(automatic_roots_near(&exe), vec![root.clone()]);
    let rows = discover_quiver(exe.parent().unwrap(), &AdapterConfig::default()).unwrap();
    assert_eq!(rows.len(), 2);
    let row = rows.iter().find(|r| r.id == "quiver:strasse").unwrap();
    assert_eq!(row.name, "Known V4 Port");
    assert_eq!(row.path, one.parent().unwrap());
    assert!(
        rows.iter()
            .any(|r| r.id == "quiver:own" && r.path == two.parent().unwrap())
    );
    assert!(rows.iter().all(|r| !r.enabled));
    assert_eq!(fs::read(one).unwrap(), b"new progress");
    assert_eq!(fs::read(two).unwrap(), b"adopted progress");
}
#[test]
fn windows_known_locations_and_portable_executable_candidates_need_no_manual_root() {
    let f = Fixture::new();
    let old = f.v3("Local/QuiverLauncher", "Legacy");
    let current = f.0.join("Roaming/com.quiverlauncher.app");
    f.put(current.join("library.json"), b"[]");
    f.put(
        current.join("installs.json"),
        br#"{"id":{"folder":"Current"}}"#,
    );
    f.put(current.join("apps/Current/saves/slot.sav"), b"v4");
    let portable = f.v3("UnusualDrive/Portable", "Portable");
    let exe = f.put(
        portable.join("current/QuiverLauncher.exe"),
        b"fixture executable",
    );
    let mut scan = f.scan();
    scan.locations
        .executables
        .insert("quiver".into(), vec![exe]);
    let rows = crate::discover_windows(scan).unwrap();
    let ids = rows
        .iter()
        .filter(|r| r.emulator == "Quiver")
        .map(|r| r.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids.len(), 3);
    assert!(
        ids.contains(&"quiver:legacy")
            && ids.contains(&"quiver:current")
            && ids.contains(&"quiver:portable")
    );
    assert!(
        rows.iter()
            .filter(|r| r.emulator == "Quiver")
            .all(|r| !r.enabled)
    );
    assert!(is_library_root(&old));
}
#[test]
fn damaged_automatic_library_is_isolated_but_an_explicit_bad_library_reports_failure() {
    let f = Fixture::new();
    let bad = f.v3("Local/QuiverLauncher", "Port");
    f.put(bad.join("apps.json"), b"{broken");
    let save = f.put("mGBA/save.sav", b"good unrelated save");
    let mut scan = f.scan();
    scan.locations
        .selected
        .insert("mgba".into(), vec![save.parent().unwrap().into()]);
    assert!(
        crate::discover_windows(scan.clone())
            .unwrap()
            .iter()
            .any(|r| r.emulator == "mGBA")
    );
    scan.locations.selected.insert("quiver".into(), vec![bad]);
    assert!(crate::discover_windows(scan).is_err());
}
#[test]
fn incremental_metadata_hints_are_immediate_bounded_and_executables_survive_cache_reopen() {
    let f = Fixture::new();
    let root = f.v3("AnyDrive/Launcher", "Port");
    let exe = f.put(
        root.join("current/QuiverLauncher.exe"),
        b"fixture executable",
    );
    let save = root.join("Apps/Port/saves/slot.sav");
    #[cfg(windows)]
    let _locked = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&save)
            .unwrap()
    };
    let mut search = LocationSearch::new(vec![root.clone()]);
    let first = search.step(1);
    assert!(first.entries_examined <= 1);
    assert!(
        first
            .save_hints
            .iter()
            .any(|h| h.kind == SaveLocationKind::QuiverLibrary && h.path == root)
    );
    assert_eq!(
        discover_quiver(&root, &AdapterConfig::default())
            .unwrap()
            .len(),
        1
    );
    let mut found = first.found;
    let mut previous = first.entries_examined;
    let mut done = first.complete;
    while !done {
        let progress = search.step(3);
        assert!(progress.entries_examined - previous <= 3);
        previous = progress.entries_examined;
        found.extend(progress.found);
        done = progress.complete;
    }
    assert!(
        found
            .iter()
            .any(|r| r.adapter == "quiver" && r.executable == exe)
    );
    let cache = f.0.join("Saveborne/cache/installations-v1.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    crate::save_location_catalog(&cache, found).unwrap();
    let cached = crate::load_location_catalog(&cache).unwrap();
    assert!(cached.iter().any(
        |r| r.adapter == "quiver" && automatic_roots_near(&r.executable) == vec![root.clone()]
    ));
    #[cfg(windows)]
    drop(_locked);
    assert_eq!(fs::read(save).unwrap(), b"synthetic save bytes");
}
#[test]
fn duplicate_legacy_ids_hold_conflicting_paths_and_keep_enabled_policy_until_override() {
    let f = Fixture::new();
    let first = f.v3("First", "Port");
    let second = f.v3("Second", "Port");
    let mut config = AdapterConfig {
        enabled: BTreeMap::from([("quiver:port".into(), true)]),
        ..Default::default()
    };
    let mut rows = discover_quiver(&first, &config).unwrap();
    merge_targets(&mut rows, discover_quiver(&second, &config).unwrap());
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].enabled && rows[0].review.contains("Multiple Quiver"));
    assert_eq!(config.enabled["quiver:port"], true);
    let chosen = second.join("Apps/Port/saves");
    config
        .overrides
        .insert("quiver:port".into(), chosen.clone());
    let mut rows = discover_quiver(&first, &config).unwrap();
    merge_targets(&mut rows, discover_quiver(&second, &config).unwrap());
    assert_eq!(rows.len(), 1);
    assert!(rows[0].enabled && rows[0].path == chosen);
}
#[test]
fn unsafe_v4_group_relative_install_redirect_and_oversized_metadata_are_not_targets() {
    let f = Fixture::new();
    let root = f.0.join("V4");
    f.put(root.join("library.json"), b"[]");
    let outside = f.0.join("Outside");
    f.put(outside.join("saves/slot.sav"), b"not to capture");
    // Both would exist if an entry's single folder name were incorrectly used
    // as a path. Presence makes this an actual containment regression fixture.
    f.put(
        root.join("Outside/saves/slot.sav"),
        b"escaped-folder fixture",
    );
    f.put(
        root.join("apps/Nested/Inner/saves/slot.sav"),
        b"nested-folder fixture",
    );
    let redirect = root.join("apps").join("Link");
    fs::create_dir_all(redirect.parent().unwrap()).unwrap();
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&redirect)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success()
    );
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &redirect).unwrap();
    f.put(root.join("installs.json"),serde_json::to_vec(&json!({"badGroup":{"folder":"Port","group":"../Outside"},"badFolder":{"folder":"../Outside"},"nestedFolder":{"folder":"Nested/Inner"},"badDir":{"folder":"Port","dir":"relative"},"redirect":{"folder":"Link"}})).unwrap());
    assert!(
        discover_quiver(&root, &AdapterConfig::default())
            .unwrap()
            .is_empty()
    );
    f.put(root.join("installs.json"), vec![b'x'; 2 * 1024 * 1024 + 1]);
    assert!(discover_quiver(&root, &AdapterConfig::default()).is_err());
    fs::remove_dir(&redirect).unwrap_or_else(|_| fs::remove_file(&redirect).unwrap());
    assert_eq!(
        fs::read(outside.join("saves/slot.sav")).unwrap(),
        b"not to capture"
    );
}

fn declared_fixture(f:&Fixture, locations:serde_json::Value)->(PathBuf,AdapterConfig){
    let root=f.0.join("Launcher");
    f.put(root.join("library.json"),b"[]");
    f.put(root.join("installs.json"),br#"{"game":{"folder":"GenericPort"}}"#);
    fs::create_dir_all(root.join("apps/GenericPort")).unwrap();
    f.put(root.join("catalog.json"),serde_json::to_vec(&json!({"game":{"name":"Metadata supplied title","gameId":"opaque-game","consoles":["gcn"],"launcher":{"saves":{"locations":locations}}}})).unwrap());
    let mut config=AdapterConfig::default();
    for (key,relative) in [("quiver-data","Data"),("quiver-config","Config"),("quiver-local-data","Local"),("quiver-documents","Documents"),("quiver-home","Home")] {config.roots.insert(key.into(),vec![f.0.join(relative)]);}
    (root,config)
}
#[test]
fn declared_quiver_external_metadata_resolves_native_roots_without_known_game_rules(){
    let f=Fixture::new();let os=std::env::consts::OS;
    let (root,config)=declared_fixture(&f,json!([
        {"root":"data","path":"UnrelatedProject/USA/Card A","os":[os]},
        {"root":"data","path":"UnrelatedProject/EUR/Card A","os":[os]},
        {"root":"picked","path":"EUR/Card A","os":["android"]}
    ]));
    let file=f.put("Data/UnrelatedProject/EUR/Card A/independent.gci",b"keep original progress");
    let catalog_path=root.join("catalog.json");let mut catalog:serde_json::Value=serde_json::from_slice(&fs::read(&catalog_path).unwrap()).unwrap();catalog["game"]["projectName"]=json!("GenericRecomp");f.put(&catalog_path,serde_json::to_vec(&catalog).unwrap());
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);
    assert_eq!(rows[0].id,"quiver:genericport");assert_eq!(rows[0].name,"Metadata supplied title");assert_eq!(rows[0].emulator,"Quiver");assert_eq!(rows[0].kind,"DIR");assert_eq!(rows[0].path,file.parent().unwrap());assert!(!rows[0].enabled);
    assert_eq!(rows[0].game.as_ref().unwrap().identity.platform,"gamecube");
    assert_eq!(rows[0].display_emulator.as_deref(),Some("GenericRecomp (Quiver)"));assert_eq!(serde_json::to_value(&rows[0]).unwrap()["emulator"],"Quiver");
    catalog["game"]["projectName"]=json!("unsafe\nlabel");f.put(&catalog_path,serde_json::to_vec(&catalog).unwrap());let safe=discover_quiver(&root,&config).unwrap();assert!(safe[0].display_emulator.is_none());assert_eq!(safe[0].id,rows[0].id);assert_eq!(safe[0].path,rows[0].path);assert_eq!(safe[0].emulator,"Quiver");
    assert_eq!(fs::read(file).unwrap(),b"keep original progress");assert!(!f.0.join("Data/UnrelatedProject/USA").exists());
}
#[test]
fn declared_quiver_state_selection_precedes_catalog_and_found_with_safe_absolute_choice(){
    let f=Fixture::new();let (root,config)=declared_fixture(&f,json!([{"root":"data","path":"CatalogGame/saves"}]));
    let chosen=f.put("Home/ChosenGame/progress.sav",b"chosen");f.put("Data/CatalogGame/saves/progress.sav",b"catalog");f.put("Data/FoundGame/saves/progress.sav",b"found");
    f.put(root.join("saves/game/state.json"),serde_json::to_vec(&json!({"chosen":[format!("abs:{}",chosen.parent().unwrap().display())],"found":["data/FoundGame/saves"]})).unwrap());
    let before=fs::read(root.join("saves/game/state.json")).unwrap();let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].path,chosen.parent().unwrap());assert_eq!(fs::read(root.join("saves/game/state.json")).unwrap(),before);
    f.put(root.join("catalog.json"),b"{}");f.put(root.join("saves/game/state.json"),br#"{"chosen":null,"found":["data/FoundGame/saves"]}"#);let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert!(rows[0].path.ends_with("FoundGame/saves"));
}
#[test]
fn declared_quiver_file_patterns_have_stable_separate_ids_and_ignore_programs(){
    let f=Fixture::new();let (root,config)=declared_fixture(&f,json!([{"root":"app","path":"profiles/*.sav"}]));
    f.put(root.join("apps/GenericPort/profiles/slot1.sav"),b"one");f.put(root.join("apps/GenericPort/profiles/slot2.sav"),b"two");f.put(root.join("apps/GenericPort/profiles/game.exe"),b"not an executable");fs::create_dir_all(root.join("apps/GenericPort/profiles/not-a-file.sav")).unwrap();
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),2);assert_ne!(rows[0].id,rows[1].id);assert!(rows.iter().all(|r|r.kind=="FILE" && r.id.starts_with("quiver:genericport:file:") && !r.enabled));
    assert_eq!(rows.iter().map(|r|&r.id).collect::<Vec<_>>(),discover_quiver(&root,&config).unwrap().iter().map(|r|r.id.clone()).collect::<Vec<_>>().iter().collect::<Vec<_>>());
}
#[test]
fn declared_quiver_rejects_escape_private_shared_and_program_bearing_stores(){
    let f=Fixture::new();let (root,config)=declared_fixture(&f,json!([
        {"root":"data","path":"../Outside"},{"root":"data","path":""},
        {"root":"home","path":".ssh"},{"root":"data","path":"Microsoft/Secrets"},
        {"root":"data","path":"Saveborne/Profile"},{"root":"data","path":"Game/Startup"},
        {"root":"app","path":""},{"root":"app","path":"GameData"}
    ]));
    f.put(root.join("apps/GenericPort/GameData/game.exe"),b"never capture");f.put("Home/.ssh/key",b"private fixture");f.put("Data/Microsoft/Secrets/token.json",b"private fixture");f.put("Data/Saveborne/Profile/key",b"private fixture");f.put("Data/Game/Startup/start.cmd",b"not executed");f.put("Outside/slot.sav",b"not selected");
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
}
#[test]
fn declared_quiver_foreign_platform_never_falls_back_to_unrelated_local_folder(){
    let f=Fixture::new();let (root,config)=declared_fixture(&f,json!([{"root":"picked","path":"Game","os":["android"]}]));f.put(root.join("apps/GenericPort/save/old.sav"),b"not selected");f.put(root.join("apps/GenericPort/arbitrary/location/progress.sav"),b"also not selected");assert!(discover_quiver(&root,&config).unwrap().is_empty());
}
#[test]
fn declared_quiver_competing_regions_hold_until_an_explicit_existing_override(){
    let f=Fixture::new();let (root,mut config)=declared_fixture(&f,json!([{"root":"data","path":"Game/USA/Card A"},{"root":"data","path":"Game/EUR/Card A"}]));
    f.put("Data/Game/USA/Card A/one.gci",b"one");let two=f.put("Data/Game/EUR/Card A/two.gci",b"two");config.enabled.insert("quiver:genericport".into(),true);
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert!(!rows[0].enabled && rows[0].review.contains("Multiple Quiver"));
    config.overrides.insert("quiver:genericport".into(),two.parent().unwrap().into());let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert!(rows[0].enabled);assert_eq!(rows[0].path,two.parent().unwrap());
    f.put(root.join("catalog.json"),br#"{"game":{"name":"Metadata supplied title","launcher":{"saves":{"locations":[{"root":"data","path":"NotCreated/saves"}]}}}}"#);
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert!(rows[0].enabled);assert_eq!(rows[0].id,"quiver:genericport");assert_eq!(rows[0].path,two.parent().unwrap());assert!(!f.0.join("Data/NotCreated").exists());
}

#[test]
fn declared_quiver_recorded_build_files_are_not_game_saves(){
    let f=Fixture::new();let (root,config)=declared_fixture(&f,json!([]));f.put(root.join("catalog.json"),b"{}");
    for (path,bytes) in [("data/bin/portable.txt",b"".as_slice()),("data/bin/libSDL3.so.0",b"library"),("data/code-builds/version/ready.json",b"{}"),("data/code-mods-active.json",b"{}")]{f.put(root.join("apps/GenericPort").join(path),bytes);}
    f.put(root.join("saves/game/state.json"),br#"{"found":["app/data/bin/portable.txt","app/data/bin/libSDL3.so.0","app/data/code-builds/version/ready.json","app/data/code-mods-active.json"]}"#);
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
    f.put(root.join("apps/GenericPort/actual/slot.sav"),b"real fixture progress");f.put(root.join("saves/game/state.json"),br#"{"found":["app/actual/slot.sav"]}"#);let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].kind,"FILE");assert!(rows[0].path.ends_with("actual/slot.sav"));
}

fn inferred_fixture(f: &Fixture) -> (PathBuf, PathBuf, AdapterConfig) {
    let (root, config) = declared_fixture(f, json!([]));
    f.put(root.join("catalog.json"), br#"{"game":{"name":"Independent metadata title","projectName":"GenericRecomp","gameId":"opaque-game","consoles":["wiiu"]}}"#);
    let install = root.join("apps/GenericPort");
    (root, install, config)
}

#[test]
fn inferred_quiver_uses_actual_files_in_arbitrary_layout_and_keeps_complete_store() {
    let f = Fixture::new();
    let (root, install, config) = inferred_fixture(&f);
    f.put(install.join("start.exe"), b"not executed");
    f.put(install.join("UnrelatedLayout/runtime/engine.dll"), b"not captured");
    let store = install.join("UnrelatedLayout/PlayerRecords");
    let save = f.put(store.join("account/Primary/slot.sav"), b"untouched progress");
    f.put(store.join("gallery/photo.sav"), b"gallery progress");
    f.put(store.join("sidecar.dat"), b"needed companion");
    fs::create_dir_all(store.join("EmptyDirectory")).unwrap();
    #[cfg(windows)]
    let locked = {use std::os::windows::fs::OpenOptionsExt;fs::OpenOptions::new().read(true).share_mode(0).open(&save).unwrap()};
    let rows = discover_quiver(&root, &config).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, store);
    assert_eq!(rows[0].kind, "DIR");
    assert_eq!(rows[0].id, "quiver:genericport");
    assert_eq!(rows[0].emulator, "Quiver");
    assert_eq!(rows[0].display_emulator.as_deref(), Some("GenericRecomp (Quiver)"));
    assert_eq!(rows[0].game.as_ref().unwrap().identity.platform,"wii-u");
    assert!(!rows[0].enabled);
    assert!(rows[0].review.contains("Detected save files"));
    #[cfg(windows)] drop(locked);
    assert_eq!(fs::read(save).unwrap(), b"untouched progress");
}

#[test]
fn inferred_quiver_follows_relocated_install_metadata_without_fixed_save_paths() {
    let f = Fixture::new();let (root, _, config) = inferred_fixture(&f);
    f.put(root.join("catalog.json"),br#"{"game":{"name":"Independent metadata title","launcher":{"saves":{"locations":[]}}}}"#);
    let install = f.0.join("OtherVolume/PortablePort");
    let store = install.join("SomeDifferentLayout/StateRecords");
    f.put(install.join("SomeDifferentLayout/runtime.dll"), b"program");
    f.put(store.join("profile/one.gci"), b"card contents");
    f.put(root.join("installs.json"), serde_json::to_vec(&json!({"game":{"folder":"GenericPort","dir":install}})).unwrap());
    let rows = discover_quiver(&root, &config).unwrap();
    assert_eq!(rows.len(),1);assert_eq!(rows[0].path,store);assert_eq!(rows[0].id,"quiver:genericport");
}

#[test]
fn inferred_quiver_separate_stores_hold_until_explicit_override() {
    let f = Fixture::new();let (root, install, mut config) = inferred_fixture(&f);
    for branch in ["One","Two"] {f.put(install.join(branch).join("program.exe"),b"not run");f.put(install.join(branch).join("Records/slot.sav"),b"different player records");}
    config.enabled.insert("quiver:genericport".into(), true);
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert!(!rows[0].enabled);assert!(rows[0].review.contains("Multiple Quiver"));
    let chosen=install.join("Two/Records");config.overrides.insert("quiver:genericport".into(),chosen.clone());
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].path,chosen);assert!(rows[0].enabled);
}

#[test]
fn inferred_quiver_budget_and_depth_refuse_partial_candidates() {
    let f=Fixture::new();let (root,install,config)=inferred_fixture(&f);
    f.put(install.join("progress.sav"),b"candidate before limit");
    for n in 0..5 {f.put(install.join(format!("other{n}.txt")),b"fixture");}
    assert!(super::inferred::bounded_evidence(&install,3).is_err());
    let mut deep=install.clone();for _ in 0..10 {deep.push("Nested");}fs::create_dir_all(deep).unwrap();
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
}

#[test]
fn inferred_quiver_ignores_resources_programs_private_data_and_empty_templates() {
    let f=Fixture::new();let (root,install,config)=inferred_fixture(&f);
    for branch in ["sdk","tools","code-builds","assets","content","research","tests",".ssh","Saveborne","cache"] {f.put(install.join(branch).join("sample.sav"),b"not a live game save");}
    f.put(install.join("empty.sav"),b"");f.put(install.join("library.so.0"),b"library");f.put(install.join("settings.json"),b"{}");
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
}

#[test]
fn inferred_quiver_never_follows_junction_or_symlink_into_another_store() {
    let f=Fixture::new();let (root,install,config)=inferred_fixture(&f);
    let outside=f.0.join("UnrelatedPrivateStore");let outside_save=f.put(outside.join("outside.sav"),b"outside progress");
    let link=install.join("Redirect");
    #[cfg(windows)] {let result=std::process::Command::new("cmd").args(["/d","/c","mklink","/J"]).arg(link.to_string_lossy().replace('/',"\\")).arg(outside.to_string_lossy().replace('/',"\\")).output().unwrap();assert!(result.status.success(),"synthetic junction setup failed: {}",String::from_utf8_lossy(&result.stderr));}
    #[cfg(unix)] std::os::unix::fs::symlink(&outside,&link).unwrap();
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
    #[cfg(windows)] fs::remove_dir(&link).unwrap();
    #[cfg(unix)] fs::remove_file(&link).unwrap();
    assert_eq!(fs::read(outside_save).unwrap(),b"outside progress");
}

#[test]
fn inferred_quiver_ambiguous_binary_files_require_explicit_metadata() {
    let f=Fixture::new();let (root,install,config)=inferred_fixture(&f);
    let store=install.join("UnknownState");f.put(store.join("progress.bin"),b"could also be an asset");f.put(store.join("profile.dat"),b"could also be an asset");
    assert!(discover_quiver(&root,&config).unwrap().is_empty());
    f.put(root.join("catalog.json"),br#"{"game":{"name":"Independent metadata title","launcher":{"saves":{"locations":[{"root":"app","path":"UnknownState"}]}}}}"#);
    let rows=discover_quiver(&root,&config).unwrap();assert_eq!(rows.len(),1);assert_eq!(rows[0].path,store);assert_eq!(rows[0].kind,"DIR");
}
