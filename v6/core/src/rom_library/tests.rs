use super::*;
use crate::*;
use serde_json::{Value, json};
use std::{fs, sync::atomic::AtomicBool};
const KEY: &[u8] = &[b'9'; 64];
const TITLE: &str = "0400112233445000";
struct Fixture {
    root: PathBuf,
    scan: WindowsScanRequest,
    config: SaveborneConfiguration,
    rom: PathBuf,
    exe: PathBuf,
    save: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let root = std::env::temp_dir().join(format!(
            "saveborne-rom-fixture-{:x}",
            u128::from_le_bytes(bytes)
        ));
        fs::create_dir_all(root.join("games")).unwrap();
        fs::create_dir_all(root.join("portable")).unwrap();
        let exe = root.join("portable/lichii.exe");
        fs::write(&exe, b"synthetic executable NEVER executed").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let rom = root.join(format!("games/Example [{TITLE}].nup"));
        fs::write(&rom, b"synthetic game image NEVER executed").unwrap();
        let scan=serde_json::from_value(json!({"locations":{"documents":root.join("documents"),"roaming":root.join("roaming"),"local":root.join("local"),"executables":{"lichii":[exe]},"selected":{"roms-lichii":[root.join("games")]}}})).unwrap();
        let config = SaveborneConfiguration::fresh().unwrap();
        let save = root
            .join("roaming/lichii/nand/user/save/0000000000000000")
            .join("1".repeat(32))
            .join(TITLE)
            .join("progress.dat");
        Self {
            root,
            scan,
            config,
            rom,
            exe,
            save,
        }
    }
    fn games(&self) -> Vec<RomGame> {
        discover(self.scan.clone(), &self.config, &[])
    }
    fn bind(&mut self, cloud: bool) -> LaunchBinding {
        let game = self.games().remove(0);
        let proposal = crate::launch_discovery::resolve(
            &self.config,
            &game.id,
            &game.title_id,
            &game.emulator,
            Path::new(""),
            self.scan.clone(),
            None,
            Some(self.rom.clone()),
        );
        assert_eq!(proposal.state, "ready");
        let destination = cloud.then(|| {
            let route = self
                .config
                .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
                .unwrap();
            SyncDestination::Cloud {
                route_id: route.id().into(),
            }
        });
        let binding = self
            .config
            .register_launch_binding(LaunchBindingSpec {
                name: game.name.clone(),
                executable: proposal.executable.unwrap().to_string_lossy().into(),
                arguments: proposal.arguments,
                working_directory: proposal.working_directory.unwrap().to_string_lossy().into(),
                targets: vec![game.id.clone()],
                destination,
                offline_policy: OfflinePlayPolicy::AllowPlayAndQueue,
                tracking: LaunchTracking::OwnedProcessTree,
                enabled: true,
            })
            .unwrap();
        self.config
            .set_launch_receive_before_play(binding.id(), cloud)
            .unwrap();
        let binding = self.config.launch_binding(binding.id()).unwrap().unwrap();
        self.config
            .set_pending_roms(&BTreeMap::from([(
                binding.id().into(),
                PendingRom::new(game, &binding).unwrap(),
            )]))
            .unwrap();
        ConfigurationStore::open(&self.root)
            .unwrap()
            .save(&self.config, KEY, None)
            .unwrap();
        binding
    }
    fn launch(
        &self,
        binding: &LaunchBinding,
        write: bool,
    ) -> Result<LaunchExecutionResult, LaunchExecutionError> {
        let mut platform = Platform {
            root: self.root.clone(),
            save: write.then(|| self.save.clone()),
            starts: 0,
            exit: 0,
        };
        let result = run_local_profile_game_with_sources(
            &self.root,
            KEY,
            binding.id(),
            &mut platform,
            &mut WindowsSessionCaptureSources::new(self.scan.clone()),
            &mut Guard(false),
            &AtomicBool::new(false),
        );
        if result.is_ok() {
            assert_eq!(platform.starts, 1);
        }
        result
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let canonical = fs::canonicalize(&self.root).unwrap();
        assert_eq!(
            canonical.parent().unwrap(),
            fs::canonicalize(std::env::temp_dir()).unwrap()
        );
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saveborne-rom-fixture-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}
struct Guard(bool);
impl OperationProcessGuard for Guard {
    fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), ProcessBlock> {
        self.ensure_launch_closed("", "")
    }
    fn ensure_launch_closed(&mut self, _: &str, _: &str) -> Result<(), ProcessBlock> {
        if self.0 {
            Err(ProcessBlock::InspectionIncomplete)
        } else {
            Ok(())
        }
    }
}
struct Platform {
    root: PathBuf,
    save: Option<PathBuf>,
    starts: usize,
    exit: i32,
}
impl RegisteredGamePlatform for Platform {
    fn start(&mut self, _: &str, _: &[String], _: &str) -> Result<(), ()> {
        let (config, _) = ConfigurationStore::open_existing(&self.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap();
        assert!(
            config
                .game_sessions_live()
                .unwrap()
                .iter()
                .any(|r| r.phase() == GamePhase::Launching)
        );
        self.starts += 1;
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        if let Some(save) = &self.save {
            fs::create_dir_all(save.parent().unwrap()).unwrap();
            fs::write(save, b"synthetic FIRST save, not a ROM").unwrap();
        }
        Ok(self.exit)
    }
}
struct Quiet;
impl CaptureQuietWait for Quiet {
    fn wait(&mut self, _: &AtomicBool) -> Result<(), SessionCaptureError> {
        Ok(())
    }
}
#[test]
fn configured_rom_is_metadata_not_a_backup_source() {
    let f = Fixture::new();
    let rows = f.games();
    assert_eq!(rows.len(), 1);
    let game = &rows[0];
    assert_eq!(game.id, format!("lichii:{TITLE}"));
    assert_eq!(game.platform, "switch-2");
    assert_eq!(game.as_row()["kind"], "ROM");
    assert_eq!(game.as_row()["path"], "");
    assert_eq!(game.as_row()["enabled"], false);
    assert!(
        crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read(&f.rom).unwrap(),
        b"synthetic game image NEVER executed"
    );
}

fn ryujinx_fixture(portable: bool) -> (Fixture, PathBuf) {
    let mut f = Fixture::new();
    fs::remove_file(&f.rom).unwrap();
    let exe = f.exe.with_file_name("Ryujinx.exe");
    fs::rename(&f.exe, &exe).unwrap();
    f.exe = exe.clone();
    f.scan.locations.executables.clear();
    f.scan.locations.executables.insert("ryujinx".into(), vec![exe]);
    f.scan.locations.selected.clear();
    let root = if portable { f.exe.parent().unwrap().join("portable") }
        else { f.scan.locations.roaming.join("Ryujinx") };
    fs::create_dir_all(&root).unwrap();
    let json = root.join("Config.json");
    fs::write(&json, serde_json::to_vec(&json!({"version":73,
        "game_dirs":[f.root.join("games"),f.root.join("games")],
        "unrelated_setting":"keep this value"})).unwrap()).unwrap();
    fs::create_dir_all(f.root.join("games/Nested folder")).unwrap();
    f.rom = f.root.join("games/Nested folder/Example [0100112233440000].pfs0");
    fs::write(&f.rom, b"synthetic game image NEVER executed").unwrap();
    (f, json)
}

#[test]
fn ryujinx_json_library_normal_and_portable_find_roms_and_propose_steam_launches() {
    for portable in [false, true] {
        let (mut f, json) = ryujinx_fixture(portable);
        let original = fs::read(&json).unwrap();
        let policy = f.config.source_policy_fingerprint().unwrap();
        let games = f.games();
        assert_eq!(games.len(), 1, "portable={portable}");
        let game = &games[0];
        assert_eq!(game.id, "ryujinx:0100112233440000");
        assert_eq!(game.platform, "switch");
        assert_eq!(game.rom_path, f.rom);
        assert_eq!(game.as_row()["kind"], "ROM");
        let proposal = crate::launch_discovery::resolve(&f.config, &game.id,
            &game.title_id, &game.emulator, Path::new(""), f.scan.clone(), None, None);
        assert_eq!(proposal.state, "ready");
        assert_eq!(proposal.executable, Some(f.exe.clone()));
        assert_eq!(proposal.arguments.len(), 2);
        assert_eq!(proposal.arguments[0], "-f");
        assert_eq!(PathBuf::from(&proposal.arguments[1]), f.rom);
        assert_eq!(fs::read(&json).unwrap(), original);
        assert_eq!(f.config.source_policy_fingerprint().unwrap(), policy);
        assert!(!f.root.join("Backups").exists());
        // Exercise the same protected editor request used by Add to Steam,
        // followed by its read-only opaque-ID reuse lookup.
        f.config.record_recovery_key_export().unwrap();
        let route = f.config.create_cloud_route("google-drive".into(),
            "account_1".into(), "folder_1".into()).unwrap();
        ConfigurationStore::open(&f.root).unwrap().save(&f.config, KEY, None).unwrap();
        let request = json!({"action":"save","target_id":game.id,
            "expected_binding":null,"expected_fingerprint":null,
            "expected_policy":f.config.source_policy_fingerprint().unwrap(),
            "name":game.name,"executable":proposal.executable,
            "arguments":proposal.arguments,"working_directory":proposal.working_directory,
            "route_id":route.id(),"allow_offline":true,"receive_before_play":true,
            "rom":{"scan":{"locations":{"documents":f.scan.locations.documents,
                "roaming":f.scan.locations.roaming,"local":f.scan.locations.local,
                "executables":f.scan.locations.executables}},"path":game.rom_path}});
        let output = crate::launch_settings::edit(&f.root, KEY,
            serde_json::from_value(request).unwrap(), 65536).unwrap();
        let output: Value = serde_json::from_str(
            &String::from_utf16(&output[..output.len()-1]).unwrap()).unwrap();
        assert_eq!(output["awaiting_first_save"], true);
        let id = output["binding"]["id"].as_str().unwrap();
        assert!(crate::launch_bindings::binding_id(id));
        assert_eq!(shortcut_binding(&f, &game.id, "Ryujinx", Some(&game.rom_path)),
            json!({"binding_id":id}));
        assert!(!f.root.join("Backups").exists());
    }
}

#[test]
fn ryujinx_json_library_invalid_settings_cannot_auto_choose_from_partial_metadata() {
    assert!(crate::launch_discovery::ryujinx_roots(Path::new("relative-profile")).is_err());
    for case in ["malformed", "duplicate", "typed", "relative", "too-many", "too-large"] {
        let (f, json) = ryujinx_fixture(false);
        let dirs = json!([f.root.join("games")]);
        let text = match case {
            "malformed" => "{\"game_dirs\":[".into(),
            "duplicate" => format!("{{\"game_dirs\":{dirs},\"game_dirs\":{dirs}}}"),
            "typed" => json!({"game_dirs":[f.root.join("games"),7]}).to_string(),
            "relative" => json!({"game_dirs":["relative/games"]}).to_string(),
            "too-many" => json!({"game_dirs":vec![f.root.join("games");129]}).to_string(),
            _ => " ".repeat(1024 * 1024 + 1),
        };
        fs::write(&json, &text).unwrap();
        assert!(f.games().is_empty(), "{case}");
        // A separate valid config is an observation, but cannot prove the
        // malformed profile contains no competing copy of the game.
        fs::write(f.exe.parent().unwrap().join("Config.json"),
            json!({"game_dirs":dirs}).to_string()).unwrap();
        assert_eq!(f.games().len(), 1, "{case}");
        let proposal = crate::launch_discovery::resolve(&f.config,
            "ryujinx:0100112233440000", "0100112233440000", "Ryujinx", Path::new(""),
            f.scan.clone(), Some(f.exe.clone()), None);
        assert_eq!(proposal.state, "choose_game", "{case}");
        assert_eq!(fs::read_to_string(&json).unwrap(), text);
    }
}

#[test]
fn ryujinx_json_library_formats_remain_launch_only_without_a_matching_save() {
    for extension in ["nsp", "pfs0", "xci", "nca", "nro", "nso"] {
        let (mut f, _) = ryujinx_fixture(true);
        let rom = f.rom.with_extension(extension);
        if rom != f.rom { fs::rename(&f.rom, &rom).unwrap(); }
        f.rom = rom;
        let aggregate = f.scan.locations.roaming.join("Ryujinx/bis/user/save");
        fs::create_dir_all(&aggregate).unwrap();
        fs::write(aggregate.join("unidentified-save.bin"), b"keep this save").unwrap();
        let policy = f.config.source_policy_fingerprint().unwrap();
        let games = f.games();
        assert_eq!(games.len(), 1, "{extension}");
        let game = &games[0];
        assert_eq!(game.as_row()["enabled"], false);
        assert_eq!(game.as_row()["path"], "");
        let mut sources = WindowsSessionCaptureSources::new(f.scan.clone());
        assert!(sources.first_save_target(&f.config, &game.id, None,
            &AtomicBool::new(false)).unwrap().is_none());
        assert_eq!(f.config.source_policy_fingerprint().unwrap(), policy);
        assert_eq!(fs::read(aggregate.join("unidentified-save.bin")).unwrap(), b"keep this save");
        assert!(!f.root.join("Backups").exists());
    }
}

#[test]
fn ryujinx_json_library_rejects_redirected_config_and_game_roots() {
    for config_redirect in [false, true] {
        let (f, json) = ryujinx_fixture(false);
        let (alias, target) = if config_redirect {
            let original = json.parent().unwrap();
            let moved = f.root.join("original-profile");
            fs::rename(original, &moved).unwrap();
            (original.to_path_buf(), moved)
        } else {
            let alias = f.root.join("redirected-games");
            fs::write(&json, json!({"game_dirs":[alias]}).to_string()).unwrap();
            (alias, f.root.join("games"))
        };
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            assert!(std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&alias).arg(&target).creation_flags(0x08000000)
                .output().unwrap().status.success());
        }
        assert!(f.games().is_empty());
        let proposal = crate::launch_discovery::resolve(&f.config,
            "ryujinx:0100112233440000", "0100112233440000", "Ryujinx", Path::new(""),
            f.scan.clone(), Some(f.exe.clone()), None);
        assert_eq!(proposal.state, "choose_game");
        assert!(!f.root.join("Backups").exists());
    }
}
#[test]
fn versions_deduplicate_and_update_dlc_are_not_games() {
    let f = Fixture::new();
    fs::write(
        f.root.join(format!("games/Other [{TITLE}] [v1].nup")),
        b"version",
    )
    .unwrap();
    fs::write(
        f.root.join("games/Update [0400112233445800].nup"),
        b"update",
    )
    .unwrap();
    fs::write(f.root.join("games/DLC [0400112233445001].nup"), b"dlc").unwrap();
    assert_eq!(f.games().len(), 1);
    fs::create_dir_all(f.save.parent().unwrap()).unwrap();
    fs::write(&f.save, b"progress").unwrap();
    let saves =
        crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    assert!(saves.iter().any(|r| r.id == format!("lichii:{TITLE}")));
    assert!(discover(f.scan.clone(), &f.config, &saves).is_empty());
}
#[test]
fn unknown_rom_has_stable_launch_only_id_and_scan_stays_in_roots() {
    let f = Fixture::new();
    fs::remove_file(&f.rom).unwrap();
    fs::write(f.root.join("games/Unknown.nsp"), b"unknown").unwrap();
    fs::write(f.root.join("outside.nsp"), b"not configured").unwrap();
    fs::write(f.root.join("games/secret.keys"), b"never read").unwrap();
    let a = f.games();
    let b = f.games();
    assert_eq!(a.len(), 1);
    assert!(a[0].id.starts_with("rom:lichii:"));
    assert_eq!(a[0].id, b[0].id);
    assert!(a[0].title_id.is_empty());
}
#[test]
fn redirected_rom_folders_are_not_followed() {
    let mut f = Fixture::new();
    let alias = f.root.join("alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(f.root.join("games"), &alias).unwrap();
    #[cfg(windows)]
    {
        let target = f.root.join("games").to_string_lossy().replace('/', "\\");
        let alias = alias.to_string_lossy().replace('/', "\\");
        assert!(
            std::process::Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/J", &alias, &target])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    f.scan
        .locations
        .selected
        .insert("roms-lichii".into(), vec![alias.clone()]);
    assert!(f.games().is_empty());
    #[cfg(windows)]
    fs::remove_dir(alias).unwrap();
}
#[test]
fn rom_editor_registration_is_opaque_cas_checked_and_command_verified() {
    let mut f = Fixture::new();
    f.config.record_recovery_key_export().unwrap();
    let route = f
        .config
        .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
        .unwrap();
    let policy = f.config.source_policy_fingerprint().unwrap();
    let game = f.games().remove(0);
    ConfigurationStore::open(&f.root)
        .unwrap()
        .save(&f.config, KEY, None)
        .unwrap();
    let request = json!({"action":"save","target_id":game.id,"expected_binding":null,"expected_fingerprint":null,"expected_policy":policy,"name":game.name,"executable":f.exe,"arguments":["-f","-g",game.rom_path],"working_directory":f.exe.parent().unwrap(),"route_id":route.id(),"allow_offline":false,"receive_before_play":true,"rom":{"scan":{"locations":{"documents":f.root.join("documents"),"roaming":f.root.join("roaming"),"local":f.root.join("local"),"executables":{"lichii":[f.exe]},"selected":{"roms-lichii":[f.root.join("games")]}}},"path":f.rom}});
    let edit = |value: Value| {
        crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(value).unwrap(), 65536)
    };
    let mut wrong = request.clone();
    wrong["arguments"] = json!(["--other-file"]);
    assert!(edit(wrong).is_err());
    let output = edit(request.clone()).unwrap();
    let output: Value =
        serde_json::from_str(&String::from_utf16(&output[..output.len() - 1]).unwrap()).unwrap();
    assert_eq!(output["awaiting_first_save"], true);
    assert_eq!(output["binding"]["allow_offline"], false);
    let id = output["binding"]["id"].as_str().unwrap();
    assert!(crate::launch_bindings::binding_id(id));
    assert!(!id.contains(TITLE));
    assert_eq!(edit(request).unwrap_err(), 5);
    assert!(!f.root.join("Backups").exists());
}
fn shortcut_binding(fixture: &Fixture, target: &str, emulator: &str, path: Option<&Path>) -> Value {
    let request = json!({"action":"steam_shortcut","target_id":target,"emulator":emulator,"rom_path":path});
    let units = crate::launch_settings::edit(&fixture.root, KEY, serde_json::from_value(request).unwrap(), 4096).unwrap();
    serde_json::from_str(&String::from_utf16(&units[..units.len() - 1]).unwrap()).unwrap()
}

#[test]
fn steam_shortcut_reuses_first_save_registration_without_key_file_during_session() {
    let mut f = Fixture::new();
    let binding = f.bind(true);
    let target = &binding.target_ids()[0];
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut current, revision) = store.load(KEY).unwrap().unwrap();
    assert!(!current.recovery_key_export_recorded().unwrap());
    assert_eq!(shortcut_binding(&f, target, "Lichii", Some(&f.rom)), json!({"binding_id":binding.id()}));
    current.prepare_launch_session(binding.id()).unwrap();
    let revision = store.save(&current, KEY, Some(&revision)).unwrap();
    let lookup = |path: &Path| shortcut_binding(&f, target, "Lichii", Some(path));
    assert_eq!(lookup(&f.rom), json!({"binding_id":binding.id()}));
    assert_eq!(lookup(&f.root.join("different.nup")), json!({"binding_id":null}));
    fs::write(&f.rom, b"changed ROM").unwrap();
    assert_eq!(lookup(&f.rom), json!({"binding_id":null}));
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
}

#[test]
fn steam_shortcut_holds_moved_program_without_changing_the_registered_command() {
    let mut f = Fixture::new();
    let binding = f.bind(true);
    let target = &binding.target_ids()[0];
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, before) = store.load(KEY).unwrap().unwrap();
    let moved = f.exe.with_file_name("relocated.exe");
    fs::rename(&f.exe, &moved).unwrap();
    for rom in [Some(f.rom.as_path()), None] {
        assert_eq!(shortcut_binding(&f, target, "Lichii", rom),
            json!({"binding_id":null,"repair_program":true}));
    }
    let read = || {
        let request = json!({"action":"read","target_id":target});
        let units = crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(request).unwrap(), 65536).unwrap();
        serde_json::from_str::<Value>(&String::from_utf16(&units[..units.len()-1]).unwrap()).unwrap()
    };
    assert_eq!(read()["binding"]["program_ready"], false);
    assert_eq!(crate::launch_settings::check_launcher_command(&binding), Err(122));
    fs::rename(moved, &f.exe).unwrap();
    assert_eq!(read()["binding"]["program_ready"], true);
    assert_eq!(crate::launch_settings::check_launcher_command(&binding), Ok(()));
    assert_eq!(shortcut_binding(&f,target,"Lichii",Some(&f.rom)),json!({"binding_id":binding.id()}));
    let (after, revision) = store.load(KEY).unwrap().unwrap();
    assert_eq!(before,revision);
    assert_eq!(after.launch_binding(binding.id()).unwrap().unwrap().command(),binding.command());
}

#[test]
fn retro_shortcut_distinguishes_empty_launcher_from_standalone_game() {
    for name in ["WheelWizardWindows.exe", "WheelWizard.exe", "WiiCompiled-Setup.exe", "RetroRewind.exe"] {
        let mut f = Fixture::new();
        let exe = f.root.join(name);
        program(&exe);
        let target = "dolphin:retrorewind";
        let binding = f.config.register_launch_binding(LaunchBindingSpec {
            name: "Synthetic command".into(), executable: exe.to_string_lossy().into(),
            arguments: vec![], working_directory: f.root.to_string_lossy().into(),
            targets: vec![target.into()], destination: None, offline_policy: OfflinePlayPolicy::Hold,
            tracking: LaunchTracking::OwnedProcessTree, enabled: true,
        }).unwrap();
        let store = ConfigurationStore::open(&f.root).unwrap();
        let revision = store.save(&f.config, KEY, None).unwrap();
        let lookup = shortcut_binding(&f, target, "WiiCompiled", None);
        assert_eq!(crate::launch_settings::check_launcher_command(&binding),
            if name == "RetroRewind.exe" { Ok(()) } else { Err(137) });
        if name == "RetroRewind.exe" {
            assert_eq!(lookup["binding_id"], binding.id());
        } else {
            assert_eq!(lookup, json!({"binding_id":null,"repair_arguments":true}));
        }
        assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    }
}

#[test]
fn steam_shortcut_checks_the_working_directory_separately() {
    let mut f = Fixture::new();
    let directory = f.root.join("start-in");
    fs::create_dir(&directory).unwrap();
    let binding = f.config.register_launch_binding(LaunchBindingSpec {
        name: "Synthetic command".into(),
        executable: f.exe.to_string_lossy().into(),
        arguments: vec!["--launch".into(),"rr".into()],
        working_directory: directory.to_string_lossy().into(),
        targets: vec!["dolphin:retrorewind".into()],
        destination: None, offline_policy: OfflinePlayPolicy::Hold,
        tracking: LaunchTracking::OwnedProcessTree, enabled: true,
    }).unwrap();
    ConfigurationStore::open(&f.root).unwrap().save(&f.config,KEY,None).unwrap();
    let lookup = || shortcut_binding(&f,"dolphin:retrorewind","WiiCompiled",None);
    assert_eq!(lookup(),json!({"binding_id":binding.id()}));
    fs::remove_dir(&directory).unwrap();
    assert!(f.exe.is_file());
    assert_eq!(lookup(),json!({"binding_id":null,"repair_program":true}));
    fs::write(&directory,b"file is not a directory").unwrap();
    assert_eq!(lookup(),json!({"binding_id":null,"repair_program":true}));
}

#[test]
fn local_only_rom_still_requires_first_cloud_setup() {
    let mut f = Fixture::new();
    let binding = f.bind(false);
    assert_eq!(shortcut_binding(&f, &binding.target_ids()[0], "Lichii", Some(&f.rom)), json!({"binding_id":null}));
}

#[test]
fn first_save_is_frozen_only_after_owned_exit_and_encrypted_capture() {
    let mut f = Fixture::new();
    let binding = f.bind(false);
    let result = f.launch(&binding, true).unwrap();
    let cancel = AtomicBool::new(false);
    let mut resolver = WindowsSessionCaptureSources::new(f.scan.clone());
    assert!(
        prepare_capture(
            &f.root,
            KEY,
            &result.session_id,
            &mut resolver,
            &mut Guard(false),
            &cancel
        )
        .unwrap()
    );
    let snapshot = capture_profile_session(
        &f.root,
        KEY,
        &result.session_id,
        &mut resolver,
        &mut Guard(false),
        &mut Quiet,
        SnapshotMetadata {
            created_at: "2026-12-08T01:00:00Z".into(),
            device: "Synthetic".into(),
            app_version: "Test".into(),
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(snapshot.targets.len(), 1);
    assert_eq!(snapshot.targets[0].id, format!("lichii:{TITLE}"));
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(KEY)
        .unwrap()
        .unwrap();
    assert!(config.pending_roms().unwrap().is_empty());
    assert_eq!(
        config
            .game_sessions_live()
            .unwrap()
            .get(&result.session_id)
            .unwrap()
            .phase(),
        GamePhase::PendingSync
    );
    assert_eq!(
        config.launch_binding(binding.id()).unwrap().unwrap().id(),
        binding.id()
    );
    assert_eq!(
        fs::read(&f.rom).unwrap(),
        b"synthetic game image NEVER executed"
    );
}
#[test]
fn no_save_exit_is_not_a_backup_or_sync_and_does_not_block_relaunch() {
    let mut f = Fixture::new();
    let binding = f.bind(true);
    for _ in 0..2 {
        let result = f.launch(&binding, false).unwrap();
        assert!(
            !prepare_capture(
                &f.root,
                KEY,
                &result.session_id,
                &mut WindowsSessionCaptureSources::new(f.scan.clone()),
                &mut Guard(false),
                &AtomicBool::new(false)
            )
            .unwrap()
        );
    }
    assert!(!f.root.join("Backups").exists());
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(KEY)
        .unwrap()
        .unwrap();
    assert!(pending(&config, binding.id()).unwrap().is_some());
    assert_eq!(config.game_sessions_live().unwrap().iter().count(), 0);
    let next = f.launch(&binding, true).unwrap();
    assert!(prepare_capture(&f.root, KEY, &next.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()),
        &mut Guard(false), &AtomicBool::new(false)).unwrap());
}
#[test]
fn empty_first_play_preserves_unconfirmed_and_abnormal_exits() {
    let mut f = Fixture::new();
    let binding = f.bind(false);
    let mut platform = Platform { root: f.root.clone(), save: None, starts: 0, exit: 1 };
    let mut resolver = WindowsSessionCaptureSources::new(f.scan.clone());
    let result = run_local_profile_game_with_sources(&f.root, KEY, binding.id(),
        &mut platform, &mut resolver, &mut Guard(false), &AtomicBool::new(false)).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    for (blocked, cancelled) in [(true, false), (false, true), (false, false)] {
        let error = prepare_capture(&f.root, KEY, &result.session_id, &mut resolver,
            &mut Guard(blocked), &AtomicBool::new(cancelled)).unwrap_err();
        assert_eq!(matches!(error, SessionCaptureError::AbnormalExitWithoutSave), !blocked && !cancelled);
        let sessions = store.load(KEY).unwrap().unwrap().0.game_sessions_live().unwrap();
        let held = sessions.get(&result.session_id).unwrap();
        assert_eq!(held.phase(), if blocked || cancelled { GamePhase::WaitingForStableSaves }
            else { GamePhase::ReviewRequired });
        assert!(held.revision().is_none());
    }
    assert!(!f.root.join("Backups").exists());
}
#[test]
fn changed_rom_and_unverified_writer_hold_before_spawn() {
    let mut f = Fixture::new();
    let binding = f.bind(false);
    let mut platform = Platform {
        root: f.root.clone(),
        save: None,
        starts: 0,
        exit: 0,
    };
    assert!(
        run_local_profile_game_with_sources(
            &f.root,
            KEY,
            binding.id(),
            &mut platform,
            &mut WindowsSessionCaptureSources::new(f.scan.clone()),
            &mut Guard(true),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert_eq!(platform.starts, 0);
    fs::write(&f.rom, b"changed image").unwrap();
    assert!(f.launch(&binding, false).is_err());
    assert!(!f.root.join("Backups").exists());
}
#[test]
fn first_save_plan_cannot_be_bound_before_exit_or_to_other_target() {
    let mut f = Fixture::new();
    let binding = f.bind(false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(KEY).unwrap().unwrap();
    let record = config.prepare_launch_session(binding.id()).unwrap();
    let mut sessions = config.game_sessions_live().unwrap();
    assert!(
        sessions
            .bind_first_save_sources(record.id(), "a".repeat(64))
            .is_err()
    );
    store.save(&config, KEY, Some(&revision)).unwrap();
    let result = f.launch(&binding, false).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let mut waiting = config
        .game_sessions_live()
        .unwrap()
        .get(&result.session_id)
        .unwrap()
        .clone();
    struct Wrong;
    impl SessionCaptureSources for Wrong {
        fn resolve(
            &mut self,
            _: &SaveborneConfiguration,
            _: &[String],
            _: &AtomicBool,
        ) -> Result<Vec<BackupSource>, SessionCaptureError> {
            Ok(vec![])
        }
    }
    let mut config = config;
    assert!(
        crate::session_sources::freeze_first_save(
            &mut config,
            &mut waiting,
            &mut Wrong,
            &mut Guard(false),
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(waiting.runtime_source_fingerprint().is_none());
}
#[test]
fn cemu_metadata_has_existing_target_id_and_preserves_artwork_key() {
    let mut f = Fixture::new();
    fs::remove_file(&f.rom).unwrap();
    let code = f.root.join("games/Folder/code");
    fs::create_dir_all(&code).unwrap();
    let rom = code.join("example.rpx");
    fs::write(&rom, b"rpx").unwrap();
    fs::write(
        code.join("app.xml"),
        b"<app><title_id>000500001234AB00</title_id></app>",
    )
    .unwrap();
    f.scan.locations.selected.remove("roms-lichii");
    f.scan
        .locations
        .selected
        .insert("roms-cemu".into(), vec![f.root.join("games")]);
    let game = f.games().remove(0);
    assert_eq!(game.id, "cemu:000500001234AB00");
    f.config
        .set_cached_artwork(&game.id, Some(&f.root.join("art.png")))
        .unwrap();
    let again = f.games().remove(0);
    assert_eq!(again.id, game.id);
    assert_eq!(
        f.config.target_artwork(&again.id),
        Some(f.root.join("art.png").to_str().unwrap())
    );
}

#[test]
fn rom_promotion_switch_first_save_replaces_placeholder_and_retains_presentation_and_binding(){
    let mut f=Fixture::new();let game=f.games().remove(0);let art=f.root.join("chosen-art.png");f.config.set_cached_artwork(&game.id,Some(&art)).unwrap();let binding=f.bind(false);let fingerprint=binding.fingerprint().unwrap();
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(_,revision)=store.load(KEY).unwrap().unwrap();crate::edit_profile_target_settings(&f.root,KEY,&f.root,&revision,crate::TargetEdit::Rename{id:game.id.clone(),name:Some("My handheld game".into())}).unwrap();let(config,revision)=store.load(KEY).unwrap().unwrap();
    fs::create_dir_all(f.save.parent().unwrap()).unwrap();fs::write(&f.save,b"first synthetic progress").unwrap();let saves=crate::batch_discovery::discover_windows_profile(f.scan.clone(),&config).unwrap();assert_eq!(saves.iter().filter(|row|row.id==game.id).count(),1);assert!(!discover(f.scan.clone(),&config,&saves).iter().any(|row|row.id==game.id));
    assert_eq!(config.target_display_name(&game.id),Some("My handheld game"));assert_eq!(config.target_artwork(&game.id),art.to_str());assert_eq!(config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),fingerprint);assert_eq!(store.load(KEY).unwrap().unwrap().1,revision);assert!(!f.root.join("Backups").exists());
    // Discovery alone cannot consume pending first-save capture authority.
    assert!(pending(&config,binding.id()).unwrap().is_some());assert_eq!(fs::read(&f.save).unwrap(),b"first synthetic progress");
}

fn dolphin_fixture() -> Fixture {
    let mut f = Fixture::new();
    fs::remove_file(&f.rom).unwrap();
    f.rom = f.root.join("games/Arbitrary name.rvz");
    synthetic_disc(&f.rom, b"RABP01", true);
    f.exe = f.root.join("portable/Dolphin.exe");
    program(&f.exe);
    f.scan.locations.executables.clear();
    f.scan.locations.executables.insert("dolphin".into(), vec![f.exe.clone()]);
    f.scan.locations.selected.clear();
    let profile = f.scan.locations.roaming.join("Dolphin Emulator");
    fs::create_dir_all(profile.join("Config")).unwrap();
    fs::write(profile.join("Config/Dolphin.ini"), format!("[General]\nISOPath0={}\n", f.root.join("games").display())).unwrap();
    f.save = profile.join("Wii/title/00010000/52414250/data/progress.bin");
    f
}

fn synthetic_disc(path: &Path, id: &[u8; 6], wii: bool) {
    let mut bytes = vec![0u8; 0xd8];
    bytes[..4].copy_from_slice(b"RVZ\x01");
    bytes[12..16].copy_from_slice(&0x90u32.to_be_bytes());
    bytes[0x58..0x5e].copy_from_slice(id);
    let (offset, magic) = if wii { (24, [0x5d,0x1c,0x9e,0xa3]) } else { (28, [0xc2,0x33,0x9f,0x3d]) };
    bytes[0x58+offset..0x58+offset+4].copy_from_slice(&magic);
    fs::write(path, bytes).unwrap();
}

#[test]
fn empty_wii_data_directory_keeps_rom_launchable_until_the_first_save() {
    let f = dolphin_fixture();
    let target = "dolphin-wii:0001000052414250";
    let data = f.save.parent().unwrap();
    fs::create_dir_all(data).unwrap();
    let rows = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    assert!(!rows.iter().any(|row| row.id == target));
    let games = discover(f.scan.clone(), &f.config, &rows);
    let game = games.iter().find(|game| game.id == target).unwrap();
    let proposal = crate::launch_discovery::resolve(&f.config, &game.id, &game.title_id,
        &game.emulator, Path::new(""), f.scan.clone(), None, Some(f.rom.clone()));
    assert_eq!(proposal.state, "ready");
    fs::write(&f.save, b"new game progress").unwrap();
    let rows = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    assert_eq!(rows.iter().filter(|row| row.id == target).count(), 1);
    assert!(!discover(f.scan.clone(), &f.config, &rows).iter().any(|game| game.id == target));
    assert_eq!(fs::read(&f.save).unwrap(), b"new game progress");
}

fn channel_save(f: &mut Fixture, id: [u8; 4], maker: [u8; 2]) -> (PathBuf, String) {
    let low = u32::from_be_bytes(id);
    let title = format!("00010004{low:08X}");
    let base = f.scan.locations.roaming.join("Dolphin Emulator/Wii/title/00010004")
        .join(format!("{low:08x}"));
    let data = base.join("data");
    fs::create_dir_all(&data).unwrap();
    f.save = data.join("progress.bin");
    fs::write(&f.save, b"saved progress").unwrap();
    let mut banner = [0; 0xa0];
    banner[..4].copy_from_slice(b"WIBN");
    for (unit, pair) in "A racing game".encode_utf16().zip(banner[0x20..].chunks_exact_mut(2)) {
        pair.copy_from_slice(&unit.to_be_bytes());
    }
    fs::write(data.join("banner.bin"), banner).unwrap();
    let mut tmd = vec![0; 0x1e4 + 36];
    tmd[0..4].copy_from_slice(&[0, 1, 0, 1]);
    tmd[0x18c..0x190].copy_from_slice(&0x10004u32.to_be_bytes());
    tmd[0x190..0x194].copy_from_slice(&id);
    tmd[0x198..0x19a].copy_from_slice(&maker);
    tmd[0x1de..0x1e0].copy_from_slice(&1u16.to_be_bytes());
    fs::create_dir(base.join("content")).unwrap();
    fs::write(base.join("content/title.tmd"), tmd).unwrap();
    (data, format!("dolphin-wii:{title}"))
}

#[test]
fn first_channel_save_keeps_existing_steam_id_and_captures_the_installed_title() {
    let mut f=dolphin_fixture();
    let binding=f.bind(false);
    let original_target=binding.target_ids()[0].clone();
    let art=f.root.join("selected-art.png");
    let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut original,revision)=store.load(KEY).unwrap().unwrap();
    let key=original.backup_key().unwrap();
    original.set_cached_artwork(&original_target,Some(&art)).unwrap();
    original.set_artwork_crop(&original_target,0.2,0.8).unwrap();
    store.save(&original,KEY,Some(&revision)).unwrap();
    let result=f.launch(&binding,false).unwrap();
    let (data,target)=channel_save(&mut f,*b"RABP",*b"01");
    assert!(prepare_capture(&f.root,KEY,&result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&AtomicBool::new(false)).unwrap());
    let snapshot=capture_profile_session(&f.root,KEY,&result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&mut Quiet,
        SnapshotMetadata{created_at:"2026-12-09T14:00:00Z".into(),device:"Synthetic".into(),app_version:"Test".into()},
        &AtomicBool::new(false)).unwrap();
    assert_eq!(snapshot.targets.len(),1);
    assert_eq!(snapshot.targets[0].id,target);
    let config=ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
    let current=config.launch_binding(binding.id()).unwrap().unwrap();
    assert_eq!(current.id(),binding.id());
    assert_eq!(current.command(),binding.command());
    assert_eq!(current.target_ids(),[target.clone()]);
    assert_eq!(config.target_artwork(&target),art.to_str());
    assert_eq!(config.target_artwork(&original_target),art.to_str());
    assert_eq!(config.artwork_crop(&target),(0.2,0.8));
    assert_eq!(config.backup_key().unwrap(),key);
    assert!(pending(&config,binding.id()).unwrap().is_none());
    let sources=WindowsSessionCaptureSources::new(f.scan.clone())
        .resolve(&config,current.target_ids(),&AtomicBool::new(false)).unwrap();
    assert_eq!(sources[0].path,data);
    assert_ne!(target,original_target);
}
#[test]
fn first_channel_save_created_outside_steam_is_used_by_the_registered_launcher() {
    let mut f=dolphin_fixture();
    let binding=f.bind(false);
    let (data,target)=channel_save(&mut f,*b"RABP",*b"01");
    let result=f.launch(&binding,false).unwrap();
    let config=ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
    let current=config.launch_binding(binding.id()).unwrap().unwrap();
    assert_eq!(current.command(),binding.command());
    assert_eq!(current.target_ids(),[target.clone()]);
    let record=config.game_sessions_live().unwrap().get(&result.session_id).unwrap().clone();
    assert!(record.runtime_source_fingerprint().is_some());
    assert!(pending(&config,binding.id()).unwrap().is_none());
    let sources=WindowsSessionCaptureSources::new(f.scan.clone()).resolve(&config,current.target_ids(),&AtomicBool::new(false)).unwrap();
    assert_eq!(sources[0].path,data);
}
#[cfg(feature = "experimental-restore")]
#[test]
fn recovered_channel_reuses_original_steam_launch_and_rechecks_maker() {
    let mut f = dolphin_fixture();
    let binding = f.bind(false);
    let (data, target) = channel_save(&mut f, *b"RABP", *b"01");
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(KEY).unwrap().unwrap();
    let profile = f.root.join("SyntheticProfile");
    fs::create_dir(&profile).unwrap();
    let preview = crate::SnapshotPreview {
        format_schema: 1, required_groups: vec![], info: crate::SnapshotInfo::default(),
        device: "Other device".into(), created_at: "2026-12-07T00:00:00Z".into(), app_version: "fixture".into(),
        targets: vec![crate::TargetPreview {
            id: target.clone(), name: "A racing game".into(), emulator: "Dolphin Wii".into(), kind: "DIR".into(),
            archive: "fixture.tar".into(), archive_sha256: String::new(), content_signature: String::new(),
            source_modified_unix: None, payload: None,
        }],
    };
    config.register_recovery_locations(&preview, &[(target.clone(), data.clone())].into(),
        &Default::default(), &profile, &f.root).unwrap();
    store.save(&config, KEY, Some(&revision)).unwrap();
    assert_eq!(channel_wii_binding(&config, &target, &f.scan).unwrap().unwrap().id(), binding.id());
    let tmd = data.parent().unwrap().join("content/title.tmd");
    let original = fs::read(&tmd).unwrap();
    let mut changed = original.clone();
    changed[0x199] = b'2';
    fs::write(&tmd, changed).unwrap();
    assert!(config.promote_first_save_binding(binding.id(), &target, None).is_err());
    fs::write(tmd, original).unwrap();
    f.launch(&binding, false).unwrap();
    let config = store.load(KEY).unwrap().unwrap().0;
    let current = config.launch_binding(binding.id()).unwrap().unwrap();
    assert_eq!(current.command(), binding.command());
    assert_eq!(current.target_ids(), [target.clone()]);
    assert_eq!(config.path_override(&target), data.to_str());
    assert!(pending(&config, binding.id()).unwrap().is_none());
    let sources = WindowsSessionCaptureSources::new(f.scan.clone()).resolve(&config, current.target_ids(), &AtomicBool::new(false)).unwrap();
    assert_eq!(sources[0].path, data);
    assert_eq!(fs::read(&f.save).unwrap(), b"saved progress");
}
#[test]
fn first_channel_save_does_not_bind_a_different_maker_or_region() {
    for (id,maker) in [(*b"RABP",*b"02"),(*b"RABE",*b"01")] {
        let mut f=dolphin_fixture();
        let binding=f.bind(false);
        let result=f.launch(&binding,false).unwrap();
        let (data,_)=channel_save(&mut f,id,maker);
        assert!(!prepare_capture(&f.root,KEY,&result.session_id,
            &mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&AtomicBool::new(false)).unwrap());
        let config=ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
        assert_eq!(config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),binding.fingerprint().unwrap());
        assert!(config.game_sessions_live().unwrap().get(&result.session_id).is_none());
        assert_eq!(fs::read(data.join("progress.bin")).unwrap(),b"saved progress");
        assert!(!f.root.join("Backups").exists());
    }
}
#[test]
fn first_channel_save_refuses_ambiguous_stores_changed_rom_or_explicit_overrides() {
    for case in ["two_stores","changed_rom","override","unreviewed_channel","disabled"] {
        let mut f=dolphin_fixture();
        let ordinary=f.save.clone();
        let binding=f.bind(false);
        let result=f.launch(&binding,false).unwrap();
        let (_,target)=channel_save(&mut f,*b"RABP",*b"01");
        let store=ConfigurationStore::open_existing(&f.root).unwrap();
        let (mut config,revision)=store.load(KEY).unwrap().unwrap();
        match case {
            "two_stores"=>{fs::create_dir_all(ordinary.parent().unwrap()).unwrap();fs::write(&ordinary,b"other store").unwrap();}
            "changed_rom"=>fs::write(&f.rom,b"replaced image").unwrap(),
            "override"=>config.set_path_override(binding.target_ids().first().unwrap(),Some(&f.root.join("reviewed/future-save"))).unwrap(),
            "unreviewed_channel"=>config.set_path_override(&target, f.save.parent()).unwrap(),
            "disabled"=>config.set_enabled(&target,false).unwrap(),
            _=>unreachable!(),
        }
        let revision=store.save(&config,KEY,Some(&revision)).unwrap();
        assert!(prepare_capture(&f.root,KEY,&result.session_id,
            &mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&AtomicBool::new(false)).is_err(),"{case}");
        let (current,after)=store.load(KEY).unwrap().unwrap();
        assert_eq!(after,revision,"{case}");
        assert_eq!(current.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),binding.fingerprint().unwrap(),"{case}");
        assert!(!f.root.join("Backups").exists());
    }
}
#[test]
fn first_channel_save_keeps_frozen_history_and_other_sessions_protected() {
    for case in ["frozen_current","captured_history","other_session"] {
        let mut f=dolphin_fixture();
        let binding=f.bind(false);
        let result=f.launch(&binding,false).unwrap();
        let (_,target)=channel_save(&mut f,*b"RABP",*b"01");
        let store=ConfigurationStore::open_existing(&f.root).unwrap();
        let (mut config,_)=store.load(KEY).unwrap().unwrap();
        let mut sessions=config.game_sessions_live().unwrap();
        if case=="frozen_current" {
            sessions.bind_first_save_sources(&result.session_id,"f".repeat(64)).unwrap();
        }else if case=="captured_history" {
            let mut historical=binding.new_session().unwrap();
            historical.bind_source_policy(config.source_policy_fingerprint().unwrap()).unwrap();
            historical.after_preplay(SessionCheck::DestinationUnavailable).unwrap();
            historical.launch_requested().unwrap();
            historical.game_started().unwrap();
            historical.game_tree_exited(0).unwrap();
            sessions.save(historical.clone()).unwrap();
            let mut frozen=sessions.bind_first_save_sources(historical.id(),"a".repeat(64)).unwrap();
            frozen.hold_interrupted_capture().unwrap();
            sessions.save(frozen).unwrap();
        }
        config.set_game_sessions(&sessions).unwrap();
        if case=="other_session" {
            let command=binding.command();
            let other=config.register_launch_binding(LaunchBindingSpec {
                name:"Other game".into(),executable:command.0.into(),arguments:command.1.to_vec(),
                working_directory:command.2.into(),targets:vec!["mgba:other".into()],destination:None,
                offline_policy:OfflinePlayPolicy::AllowPlayAndQueue,tracking:LaunchTracking::OwnedProcessTree,enabled:true,
            }).unwrap();
            config.prepare_launch_session(other.id()).unwrap();
        }
        let sessions=config.game_sessions_live().unwrap();
        let record=sessions.get(&result.session_id).unwrap().clone();
        let expected=serde_json::to_value(&sessions).unwrap();
        let policy=config.source_policy_fingerprint().unwrap();
        assert!(config.promote_first_save_binding(binding.id(),&target,Some(&record)).is_err(),"{case}");
        assert_eq!(serde_json::to_value(config.game_sessions_live().unwrap()).unwrap(),expected,"{case}");
        assert_eq!(config.source_policy_fingerprint().unwrap(),policy,"{case}");
        assert_eq!(config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),binding.fingerprint().unwrap(),"{case}");
    }
}
#[test]
fn channel_play_and_setup_keep_the_original_disc_registration() {
    let mut f = dolphin_fixture();
    let binding = f.bind(true);
    let (data, target) = channel_save(&mut f, *b"RABP", *b"01");
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let edit = |request: Value| {
        let units = crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(request).unwrap(), 65536).unwrap();
        serde_json::from_str::<Value>(&String::from_utf16(&units[..units.len()-1]).unwrap()).unwrap()
    };
    let scan = json!({"locations":{"documents":f.scan.locations.documents,"roaming":f.scan.locations.roaming,
        "local":f.scan.locations.local,"selected":f.scan.locations.selected,"executables":f.scan.locations.executables}});
    let read = json!({"action":"read","target_id":target,"scan":scan});
    let state = edit(read.clone());
    assert_eq!(state["binding"]["id"], binding.id());
    assert_eq!(state["command_target"], binding.target_ids()[0]);
    let resolved = edit(json!({"action":"resolve","target_id":target,"scan":scan,"emulator":"Dolphin Wii",
        "title_id":"0001000452414250","save_path":data}));
    assert_eq!(resolved["binding"], state["binding"]);
    assert_eq!(resolved["command_target"], state["command_target"]);
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    let b = &state["binding"];
    let result = edit(json!({"action":"save","target_id":state["command_target"],"expected_policy":state["expected_policy"],
        "expected_binding":b["id"],"expected_fingerprint":b["fingerprint"],"name":b["name"],"executable":b["executable"],
        "arguments":b["arguments"],"working_directory":b["working_directory"],"route_id":b["route_id"],
        "allow_offline":false,"receive_before_play":true}));
    assert_eq!(result["binding"]["id"], binding.id());
    assert_eq!(edit(read)["binding"]["allow_offline"], false);
    assert_eq!(store.load(KEY).unwrap().unwrap().0.launch_bindings().unwrap().len(), 1);
    assert_eq!(fs::read(&f.save).unwrap(), b"saved progress");
}

#[test]
fn existing_steam_dolphin_command_requires_a_game_before_sync() {
    for (target, args, expected) in [
        ("dolphin-wii:0001000052414250", vec![], Err(137)),
        ("dolphin-gc:fixture", vec!["  ".to_string()], Err(137)),
        ("rom:dolphin:fixture", vec![], Err(137)),
        ("dolphin-wii:0001000052414250", vec!["-e".into(), "fixture.rvz".into()], Ok(())),
        ("custom:fixture", vec![], Ok(())),
    ] {
        let mut f = dolphin_fixture();
        if target == "custom:fixture" {
            let path = f.root.join("fixture.json");
            fs::write(&path, json!({"config_version":4,"cloud":{"recovery_key":"6".repeat(64)},
                "custom_targets":[{"id":target,"name":"Fixture","emulator":"Fixture","kind":"FILE","path":f.save}]}).to_string()).unwrap();
            f.config = SaveborneConfiguration::import_v5(&path).unwrap();
        }
        let binding = f.config.register_launch_binding(LaunchBindingSpec {
            name: "Synthetic command".into(), executable: f.exe.to_string_lossy().into(),
            arguments: args, working_directory: f.exe.parent().unwrap().to_string_lossy().into(),
            targets: vec![target.into()], destination: None, offline_policy: OfflinePlayPolicy::Hold,
            tracking: LaunchTracking::OwnedProcessTree, enabled: true,
        }).unwrap();
        let before = binding.fingerprint().unwrap();
        assert_eq!(crate::launch_settings::check_launcher_command(&binding), expected);
        assert_eq!(binding.fingerprint().unwrap(), before);
        assert_eq!(f.config.game_sessions_live().unwrap().iter().count(), 0);
    }
}

#[test]
fn steam_shortcut_requires_a_game_for_both_dolphin_save_labels() {
    let mut f = dolphin_fixture();
    let target = "dolphin-wii:0001000052414250";
    f.config.register_launch_binding(LaunchBindingSpec {
        name: "Synthetic command".into(), executable: f.exe.to_string_lossy().into(),
        arguments: vec![], working_directory: f.exe.parent().unwrap().to_string_lossy().into(),
        targets: vec![target.into()], destination: None, offline_policy: OfflinePlayPolicy::Hold,
        tracking: LaunchTracking::OwnedProcessTree, enabled: true,
    }).unwrap();
    ConfigurationStore::open(&f.root).unwrap().save(&f.config, KEY, None).unwrap();
    for label in ["Dolphin", "Dolphin Wii", "Dolphin GameCube"] {
        assert_eq!(shortcut_binding(&f, target, label, None), json!({"binding_id":null}));
    }
}

#[test]
fn first_channel_save_steam_lookup_reuses_the_registration_without_mutating_profile() {
    let mut f=dolphin_fixture();
    let binding=f.bind(false);
    let (_,target)=channel_save(&mut f,*b"RABP",*b"01");
    let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let (_,revision)=store.load(KEY).unwrap().unwrap();
    let request=json!({"action":"steam_shortcut","target_id":target,"emulator":"Dolphin Wii",
        "scan":{"locations":{"documents":f.scan.locations.documents,"roaming":f.scan.locations.roaming,
            "local":f.scan.locations.local,"selected":f.scan.locations.selected,"executables":f.scan.locations.executables}}});
    let result=crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(request.clone()).unwrap(),4096).unwrap();
    let result:Value=serde_json::from_str(&String::from_utf16(&result[..result.len()-1]).unwrap()).unwrap();
    assert_eq!(result["binding_id"],binding.id());
    let (mut current,after)=store.load(KEY).unwrap().unwrap();
    assert_eq!(after,revision);
    assert_eq!(current.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),binding.fingerprint().unwrap());
    assert_eq!(current.launch_bindings().unwrap().len(),1);
    current.promote_first_save_binding(binding.id(),&target,None).unwrap();
    store.save(&current,KEY,Some(&after)).unwrap();
    let direct=crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(request).unwrap(),4096).unwrap();
    let direct:Value=serde_json::from_str(&String::from_utf16(&direct[..direct.len()-1]).unwrap()).unwrap();
    assert_eq!(direct["binding_id"],binding.id());
}
#[test]
fn first_channel_save_rechecks_installed_metadata_after_a_pending_retry() {
    let mut f=dolphin_fixture();
    let binding=f.bind(false);
    let (data,target)=channel_save(&mut f,*b"RABP",*b"01");
    let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config,revision)=store.load(KEY).unwrap().unwrap();
    config.promote_first_save_binding(binding.id(),&target,None).unwrap();
    let revision=store.save(&config,KEY,Some(&revision)).unwrap();
    let path=data.parent().unwrap().join("content/title.tmd");
    let mut tmd=fs::read(&path).unwrap();
    tmd[0x198..0x19a].copy_from_slice(b"02");
    fs::write(&path,tmd).unwrap();
    assert!(f.launch(&binding,false).is_err());
    assert_eq!(store.load(KEY).unwrap().unwrap().1,revision);
    assert!(!f.root.join("Backups").exists());
}
#[test]
fn installed_wii_disc_save_is_one_named_game_and_resolves_the_rom_for_steam() {
    let mut f = dolphin_fixture();
    let (data, target) = channel_save(&mut f, *b"RABP", *b"01");
    let rows = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    let row = rows.iter().find(|row| row.id == target).unwrap();
    assert_eq!(row.name, "A racing game");
    assert_eq!(row.path, data);
    assert!(matches!(row.game.as_ref().unwrap().source, crate::CatalogSource::Adapter));
    assert!(discover(f.scan.clone(), &f.config, &rows).is_empty());
    let proposal = crate::launch_discovery::resolve(&f.config, &row.id, &row.title_id,
        &row.emulator, &row.path, f.scan.clone(), None, None);
    assert_eq!(proposal.state, "ready");
    assert_eq!(proposal.arguments.last().map(PathBuf::from), Some(f.rom.clone()));

    // Same four-byte region code, but a different disc maker, is a distinct release.
    synthetic_disc(&f.rom, b"RABP02", true);
    assert_eq!(discover(f.scan.clone(), &f.config, &rows).len(), 1);
    let proposal = crate::launch_discovery::resolve(&f.config, &row.id, &row.title_id,
        &row.emulator, &row.path, f.scan.clone(), None, Some(f.rom.clone()));
    assert_eq!(proposal.state, "choose_game");
    synthetic_disc(&f.rom, b"RABP01", false);
    assert_eq!(discover(f.scan.clone(), &f.config, &rows).len(), 1);
}

#[test]
fn installed_wii_disc_invalid_or_unrelated_metadata_keeps_the_rom_visible() {
    let mut f = dolphin_fixture();
    let (data, target) = channel_save(&mut f, *b"RABP", *b"01");
    let path = data.parent().unwrap().join("content/title.tmd");
    let original = fs::read(&path).unwrap();
    for offset in [0, 0x18f, 0x193, 0x1df] {
        let mut bytes = original.clone();
        bytes[offset] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        assert!(crate::wii_metadata::installed_disc(&data, &target).is_none());
    }
    fs::write(&path, &original[..0x1e4]).unwrap();
    assert!(crate::wii_metadata::installed_disc(&data, &target).is_none());
    let banner = data.join("banner.bin");
    let mut invalid = [0; 0xa0];
    invalid[..4].copy_from_slice(b"WIBN");
    invalid[0x20..0x22].copy_from_slice(&0xd800u16.to_be_bytes());
    fs::write(&banner, invalid).unwrap();
    assert!(crate::wii_metadata::banner_name(&data).is_none());
    fs::write(&banner, b"short").unwrap();
    let rows = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    assert_eq!(rows.iter().find(|r| r.id == target).unwrap().name, "Wii title 0001000452414250");
    assert_eq!(discover(f.scan.clone(), &f.config, &rows).len(), 1);
}

fn legacy_dolphin_fixture(cloud: bool) -> (Fixture, LaunchBinding) {
    let mut f = dolphin_fixture();
    f.config.record_recovery_key_export().unwrap();
    let binding = f.bind(cloud);
    let mut game = f.games().remove(0);
    let hash = format!("{:x}", Sha256::digest(path_key(&game.rom_path).join("\0").as_bytes()));
    game.id = format!("rom:dolphin:{}", &hash[..24]);
    let command = binding.command();
    let legacy = f.config.replace_launch_binding(binding.id(), &binding.fingerprint().unwrap(), LaunchBindingSpec {
        name: binding.name().into(), executable: command.0.into(), arguments: command.1.to_vec(),
        working_directory: command.2.into(), targets: vec![game.id.clone()], destination: binding.destination().cloned(),
        offline_policy: binding.offline_policy(), tracking: binding.tracking(), enabled: binding.enabled(),
    }).unwrap();
    f.config.set_launch_receive_before_play(legacy.id(), binding.receive_before_play()).unwrap();
    let legacy = f.config.launch_binding(legacy.id()).unwrap().unwrap();
    f.config.set_pending_roms(&BTreeMap::from([(legacy.id().into(), PendingRom::new(game, &legacy).unwrap())])).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    store.save(&f.config, KEY, Some(&revision)).unwrap();
    (f, legacy)
}

#[test]
fn legacy_dolphin_promotion_existing_steam_id_launches_and_captures_first_save() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let old = legacy.target_ids()[0].clone();
    let target = "dolphin-wii:0001000052414250";
    let art = f.root.join("original-art.png");
    f.config.set_cached_artwork(&old, Some(&art)).unwrap();
    f.config.set_artwork_crop(&old, 0.3, 0.7).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let revision = store.save(&f.config, KEY, Some(&revision)).unwrap();
    crate::edit_profile_target_settings(&f.root, KEY, &f.root, &revision,
        crate::TargetEdit::Rename {id:old.clone(), name:Some("My original game name".into())}).unwrap();
    (f.config, _) = store.load(KEY).unwrap().unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let read = crate::launch_settings::edit(&f.root, KEY,
        serde_json::from_value(json!({"action":"read","target_id":target})).unwrap(), 65536).unwrap();
    let read: Value = serde_json::from_str(&String::from_utf16(&read[..read.len()-1]).unwrap()).unwrap();
    assert_eq!(read["binding"]["id"], legacy.id());
    let policy = f.config.source_policy_fingerprint().unwrap();
    assert_eq!(f.config.target_display_name(target), Some("My original game name"));
    assert_eq!(f.config.target_artwork(target), art.to_str());
    assert_eq!(f.config.artwork_crop(target), (0.3, 0.7));
    assert_eq!(f.config.source_policy_fingerprint().unwrap(), policy);
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision, "lookup must remain read-only");
    let result = f.launch(&legacy, true).unwrap();
    let current = store.load(KEY).unwrap().unwrap().0;
    let promoted = current.launch_binding(legacy.id()).unwrap().unwrap();
    assert_eq!(promoted.id(), legacy.id());
    assert_eq!(promoted.target_ids(), [target]);
    assert_eq!(promoted.command(), legacy.command());
    assert!(promoted.destination() == legacy.destination());
    assert_eq!(promoted.receive_before_play(), legacy.receive_before_play());
    assert_eq!(current.target_artwork(target), art.to_str());
    assert_eq!(current.target_artwork(&old), art.to_str(), "historical metadata retained");
    assert_eq!(current.artwork_crop(target), (0.3, 0.7));
    assert_eq!(current.target_display_name(target), Some("My original game name"));
    assert!(prepare_capture(&f.root, KEY, &result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()), &mut Guard(false), &AtomicBool::new(false)).unwrap());
    let snapshot = capture_profile_session(&f.root, KEY, &result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()), &mut Guard(false), &mut Quiet,
        SnapshotMetadata {created_at:"2026-12-08T19:00:00Z".into(),device:"Synthetic".into(),app_version:"Test".into()}, &AtomicBool::new(false)).unwrap();
    assert_eq!(snapshot.targets[0].id, target);
}

#[test]
fn legacy_dolphin_promotion_setup_reuses_old_fingerprint_and_commits_atomically() {
    let (mut f, legacy) = legacy_dolphin_fixture(true);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let held = f.config.prepare_launch_session(legacy.id()).unwrap();
    let revision = store.save(&f.config, KEY, Some(&revision)).unwrap();
    let key = f.config.backup_key().unwrap();
    let command = legacy.command();
    let SyncDestination::Cloud {route_id} = legacy.destination().unwrap() else { panic!("fixture cloud route") };
    let request = json!({"action":"save","target_id":"dolphin-wii:0001000052414250",
        "expected_binding":legacy.id(),"expected_fingerprint":legacy.fingerprint().unwrap(),
        "expected_policy":f.config.source_policy_fingerprint().unwrap(),"name":legacy.name(),
        "executable":command.0,"arguments":command.1,"working_directory":command.2,
        "route_id":route_id,"allow_offline":true,"receive_before_play":true,"hold_sessions":[held.id()]});
    let mut stale = request.clone();stale["expected_fingerprint"] = json!("0".repeat(64));
    assert!(crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(stale).unwrap(), 65536).is_err());
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    // Capacity refusal must not commit an identity migration either.
    assert!(crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(request.clone()).unwrap(), 1).is_err());
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    crate::launch_settings::edit(&f.root, KEY, serde_json::from_value(request).unwrap(), 65536).unwrap();
    f.config = store.load(KEY).unwrap().unwrap().0;
    let promoted = f.config.launch_binding(legacy.id()).unwrap().unwrap();
    assert_eq!(promoted.target_ids(), ["dolphin-wii:0001000052414250"]);
    assert_eq!(promoted.command(), legacy.command());
    assert!(promoted.receive_before_play());
    assert!(f.config.backup_key().unwrap() == key);
    assert_eq!(pending(&f.config, legacy.id()).unwrap().unwrap().game().id, promoted.target_ids()[0]);
    let records = f.config.game_sessions_live().unwrap();
    let old_record = records.get(held.id()).unwrap();
    assert_eq!(old_record.phase(), GamePhase::ReviewRequired);
    assert_eq!(old_record.target_ids(), legacy.target_ids(), "held history is not rewritten");
}

#[test]
fn legacy_dolphin_promotion_conflicts_active_sessions_and_changed_rom_are_held() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let target = "dolphin-wii:0001000052414250";
    f.config.set_enabled(&legacy.target_ids()[0], false).unwrap();
    f.config.set_enabled(target, true).unwrap();
    assert_eq!(f.config.promote_pending_rom_binding(legacy.id()).unwrap_err(), ConfigurationError::Changed);
    assert_eq!(f.config.launch_binding(legacy.id()).unwrap().unwrap().fingerprint().unwrap(), legacy.fingerprint().unwrap());
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    f.config = store.load(KEY).unwrap().unwrap().0;
    let session = f.config.prepare_launch_session(legacy.id()).unwrap();
    assert_eq!(f.config.promote_pending_rom_binding(legacy.id()).unwrap_err(), ConfigurationError::Busy);
    assert_eq!(f.config.game_sessions_live().unwrap().get(session.id()).unwrap().phase(), session.phase());
    f.config = store.load(KEY).unwrap().unwrap().0;
    let art = f.root.join("old.png");
    f.config.set_cached_artwork(&legacy.target_ids()[0], Some(&art)).unwrap();
    assert_eq!(f.config.target_artwork(target), art.to_str());
    fs::write(&f.rom, b"changed image").unwrap();
    assert_eq!(f.config.target_artwork(target), None);
    assert_eq!(f.config.target_artwork(&legacy.target_ids()[0]), art.to_str());
    assert!(f.config.promote_pending_rom_binding(legacy.id()).is_err());
    assert_eq!(f.config.launch_binding(legacy.id()).unwrap().unwrap().target_ids(), legacy.target_ids());
    assert!(!f.root.join("Backups").exists());
}

#[test]
fn legacy_dolphin_promotion_retains_disable_and_refuses_duplicate_registrations() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let old = legacy.target_ids()[0].clone();
    f.config.set_enabled(&old, false).unwrap();
    assert!(f.config.promote_pending_rom_binding(legacy.id()).unwrap());
    let target = "dolphin-wii:0001000052414250";
    assert_eq!(f.config.enabled(target), Some(false));
    assert!(f.config.prepare_launch_session(legacy.id()).is_err());
    f.config.set_enabled(target, true).unwrap();
    assert!(f.config.prepare_launch_session(legacy.id()).is_ok());
    let (mut other, legacy) = legacy_dolphin_fixture(false);
    other.config.set_cached_artwork(&legacy.target_ids()[0], Some(&other.root.join("old.png"))).unwrap();
    let command = legacy.command();
    other.config.register_launch_binding(LaunchBindingSpec {name:"Separate registration".into(),
        executable:command.0.into(), arguments:command.1.to_vec(), working_directory:command.2.into(),
        targets:vec![target.into()], destination:None, offline_policy:OfflinePlayPolicy::AllowPlayAndQueue,
        tracking:LaunchTracking::OwnedProcessTree, enabled:true}).unwrap();
    assert_eq!(other.config.promote_pending_rom_binding(legacy.id()).unwrap_err(), ConfigurationError::Changed);
    assert_eq!(other.config.target_artwork(target), None, "ambiguous registrations cannot choose an old customization");
    let store = ConfigurationStore::open_existing(&other.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    store.save(&other.config, KEY, Some(&revision)).unwrap();
    assert!(crate::launch_settings::edit(&other.root, KEY,
        serde_json::from_value(json!({"action":"read","target_id":target})).unwrap(), 65536).is_err());
}

#[test]
fn legacy_dolphin_presentation_current_customizations_survive_identity_conversion() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let old = legacy.target_ids()[0].clone();
    let target = "dolphin-wii:0001000052414250";
    let old_art = f.root.join("old.png");
    let chosen_art = f.root.join("chosen.png");
    f.config.set_cached_artwork(&old, Some(&old_art)).unwrap();
    f.config.set_cached_artwork(target, Some(&chosen_art)).unwrap();
    f.config.set_artwork_crop(&old, 0.2, 0.8).unwrap();
    f.config.set_artwork_crop(target, 0.7, 0.4).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let revision = store.save(&f.config, KEY, Some(&revision)).unwrap();
    crate::edit_profile_target_settings(&f.root, KEY, &f.root, &revision, crate::TargetEdit::Batch {changes: vec![
        crate::TargetEdit::Rename {id:old.clone(), name:Some("Original name".into())},
        crate::TargetEdit::Rename {id:target.into(), name:Some("Current custom name".into())},
    ]}).unwrap();
    (f.config, _) = store.load(KEY).unwrap().unwrap();
    assert_eq!(f.config.target_display_name(target), Some("Current custom name"));
    assert_eq!(f.config.target_artwork(target), chosen_art.to_str());
    assert_eq!(f.config.artwork_crop(target), (0.7, 0.4));
    let policy = f.config.source_policy_fingerprint().unwrap();
    assert!(f.config.promote_pending_rom_binding(legacy.id()).unwrap());
    assert_eq!(f.config.target_display_name(target), Some("Current custom name"));
    assert_eq!(f.config.target_artwork(target), chosen_art.to_str());
    assert_eq!(f.config.artwork_crop(target), (0.7, 0.4));
    assert_eq!(f.config.target_display_name(&old), Some("Original name"));
    assert_eq!(f.config.target_artwork(&old), old_art.to_str());
    assert_eq!(f.config.source_policy_fingerprint().unwrap(), policy);
}

#[test]
fn clearing_inherited_presentation_survives_restart_and_first_save_conversion() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let old = legacy.target_ids()[0].clone();
    let target = "dolphin-wii:0001000052414250";
    let art = f.root.join("disc.png");
    f.config.set_cached_artwork(&old, Some(&art)).unwrap();
    f.config.set_artwork_crop(&old, 0.1, 0.9).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let revision = store.save(&f.config, KEY, Some(&revision)).unwrap();
    crate::edit_profile_target_settings(&f.root, KEY, &f.root, &revision,
        crate::TargetEdit::Rename { id: old.clone(), name: Some("Disc name".into()) }).unwrap();
    let (config, revision) = store.load(KEY).unwrap().unwrap();
    assert_eq!(config.target_display_name(target), Some("Disc name"));
    assert_eq!(config.target_artwork(target), art.to_str());
    assert_eq!(config.artwork_crop(target), (0.1,0.9));
    let policy = config.source_policy_fingerprint().unwrap();
    crate::edit_profile_target_settings(&f.root, KEY, &f.root, &revision,
        crate::TargetEdit::Batch { changes: vec![
            crate::TargetEdit::Rename { id: target.into(), name: None },
            crate::TargetEdit::Artwork { id: target.into(), path: None },
        ]}).unwrap();
    let (mut config, revision) = store.load(KEY).unwrap().unwrap();
    assert_eq!(config.source_policy_fingerprint().unwrap(), policy);
    assert_eq!(config.target_display_name(target), None);
    assert_eq!(config.target_artwork(target), None);
    assert!(config.promote_pending_rom_binding(legacy.id()).unwrap());
    store.save(&config, KEY, Some(&revision)).unwrap();
    let (saved, _) = store.load(KEY).unwrap().unwrap();
    assert_eq!(saved.target_display_name(target), None);
    assert_eq!(saved.target_artwork(target), None);
    assert_eq!(saved.artwork_crop(target), (0.5,0.5));
    assert_eq!(saved.target_artwork(&old), art.to_str());
    assert_eq!(saved.target_display_name(&old), Some("Disc name"));
    assert_eq!(saved.launch_binding(legacy.id()).unwrap().unwrap().command(), legacy.command());
}

#[test]
fn replacing_disc_art_does_not_inherit_its_crop_on_promotion() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let old = &legacy.target_ids()[0];
    let target = "dolphin-wii:0001000052414250";
    let new = f.root.join("new.png");
    f.config.set_cached_artwork(old, Some(&f.root.join("disc.png"))).unwrap();
    f.config.set_artwork_crop(old, 0.1, 0.9).unwrap();
    f.config.set_cached_artwork(target, Some(&new)).unwrap();
    assert_eq!(f.config.artwork_crop(target), (0.5,0.5));
    assert!(f.config.promote_pending_rom_binding(legacy.id()).unwrap());
    assert_eq!(f.config.target_artwork(target), new.to_str());
    assert_eq!(f.config.artwork_crop(target), (0.5,0.5));
    assert_eq!(f.config.artwork_crop(old), (0.1,0.9));
}

#[test]
fn legacy_dolphin_presentation_discovery_and_restart_keep_details_without_conversion() {
    let (mut f, legacy) = legacy_dolphin_fixture(false);
    let target = "dolphin-wii:0001000052414250";
    let old = legacy.target_ids()[0].clone();
    let art = f.root.join("my-art.png");
    f.config.set_cached_artwork(&old, Some(&art)).unwrap();
    f.config.set_artwork_crop(&old, 0.1, 0.9).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let revision = store.save(&f.config, KEY, Some(&revision)).unwrap();
    crate::edit_profile_target_settings(&f.root, KEY, &f.root, &revision,
        crate::TargetEdit::Rename {id:old, name:Some("My library title".into())}).unwrap();
    let (config, revision) = store.load(KEY).unwrap().unwrap();
    let policy = config.source_policy_fingerprint().unwrap();
    fs::create_dir_all(f.save.parent().unwrap()).unwrap();
    fs::write(&f.save, b"synthetic existing save").unwrap();
    let rows = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &config).unwrap();
    let row = rows.iter().find(|row| row.id == target).unwrap();
    assert_eq!(row.name, "My library title");
    assert!(discover(f.scan.clone(), &config, &rows).is_empty());
    assert_eq!(config.target_artwork(target), art.to_str());
    assert_eq!(config.artwork_crop(target), (0.1, 0.9));
    let (reopened, current) = store.load(KEY).unwrap().unwrap();
    assert_eq!(current, revision);
    assert_eq!(reopened.source_policy_fingerprint().unwrap(), policy);
    assert_eq!(reopened.target_display_name(target), Some("My library title"));
    assert_eq!(reopened.launch_binding(legacy.id()).unwrap().unwrap().fingerprint().unwrap(), legacy.fingerprint().unwrap());
    assert_eq!(fs::read(&f.save).unwrap(), b"synthetic existing save");
    assert!(!f.root.join("Backups").exists());
}

#[test]
fn notification_resolved_wii_label_matches_catalog_and_manual_title_without_mutation() {
    let (f, legacy) = legacy_dolphin_fixture(false);
    let folder=f.root.join("Catalog-v1");fs::create_dir(&folder).unwrap();
    let mut db=GameCatalog::open(&folder,true).unwrap();
    db.import_wiitdb_titles(b"TITLES = https://www.gametdb.com (type: Wii language: EN version: fixture)\nRABP01 = Resolved Wii title\n").unwrap();
    let generation=db.generation().unwrap();drop(db);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let (_,revision)=store.load(KEY).unwrap().unwrap();
    let label=||{
        let output=crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(json!({"action":"label","binding_id":legacy.id()})).unwrap(),65536).unwrap();
        serde_json::from_str::<Value>(&String::from_utf16(&output[..output.len()-1]).unwrap()).unwrap()["name"].as_str().unwrap().to_owned()
    };
    assert_eq!(label(),"Resolved Wii title");
    assert_eq!(store.load(KEY).unwrap().unwrap().1,revision);
    assert_eq!(GameCatalog::open(&folder,false).unwrap().generation().unwrap(),generation);
    crate::edit_profile_target_settings(&f.root,KEY,&f.root,&revision,crate::TargetEdit::Rename{id:"dolphin-wii:0001000052414250".into(),name:Some("My Kirby title".into())}).unwrap();
    assert_eq!(label(),"My Kirby title");
    let config=store.load(KEY).unwrap().unwrap().0;
    assert_eq!(config.launch_binding(legacy.id()).unwrap().unwrap().fingerprint().unwrap(),legacy.fingerprint().unwrap());
}

#[test]
fn rom_promotion_dolphin_wii_first_save_uses_disc_identity_and_preserves_launch_and_artwork() {
    let mut f = dolphin_fixture();
    let game = f.games().remove(0);
    assert_eq!(game.id, "dolphin-wii:0001000052414250");
    assert_eq!(game.title_id, "RABP01");
    let art = f.root.join("chosen-art.png");
    f.config.set_cached_artwork(&game.id, Some(&art)).unwrap();
    let binding = f.bind(false);
    let fingerprint = binding.fingerprint().unwrap();
    let result = f.launch(&binding, true).unwrap();
    assert!(prepare_capture(&f.root, KEY, &result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()), &mut Guard(false), &AtomicBool::new(false)).unwrap());
    let snapshot = capture_profile_session(&f.root, KEY, &result.session_id,
        &mut WindowsSessionCaptureSources::new(f.scan.clone()), &mut Guard(false), &mut Quiet,
        SnapshotMetadata { created_at:"2026-12-08T19:00:00Z".into(), device:"Synthetic".into(), app_version:"Test".into() }, &AtomicBool::new(false)).unwrap();
    assert_eq!(snapshot.targets[0].id, game.id);
    let config = ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
    let saves = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &config).unwrap();
    let row = saves.iter().find(|row| row.id == game.id).unwrap();
    assert!(discover(f.scan.clone(), &config, &saves).is_empty());
    assert_eq!(config.target_artwork(&row.id), art.to_str());
    assert_eq!(config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(), fingerprint);
    // The promoted save's 16-digit NAND ID must also resolve the same six-byte
    // disc ID through Dolphin's configured library, without a filename hint.
    let proposal = crate::launch_discovery::resolve(&config, &row.id, &row.title_id,
        &row.emulator, &row.path, f.scan.clone(), None, None);
    assert_eq!(proposal.state, "ready");
    assert_eq!(proposal.arguments.last().map(PathBuf::from), Some(f.rom.clone()));
}

#[test]
fn rom_promotion_dolphin_does_not_merge_other_regions_or_shared_gamecube_cards() {
    let mut f = dolphin_fixture();
    fs::create_dir_all(f.save.parent().unwrap()).unwrap();
    fs::write(&f.save, b"synthetic existing save").unwrap();
    let saves = crate::batch_discovery::discover_windows_profile(f.scan.clone(), &f.config).unwrap();
    synthetic_disc(&f.rom, b"RABE01", true);
    assert_eq!(discover(f.scan.clone(), &f.config, &saves)[0].id, "dolphin-wii:0001000052414245");
    let saved = saves.iter().find(|row|row.id == "dolphin-wii:0001000052414250").unwrap();
    let wrong = crate::launch_discovery::resolve(&f.config, &saved.id, &saved.title_id,
        &saved.emulator, &saved.path, f.scan.clone(), None, Some(f.rom.clone()));
    assert_ne!(wrong.state, "ready");
    synthetic_disc(&f.rom, b"RABP01", false);
    let games = discover(f.scan.clone(), &f.config, &saves);
    assert_eq!(games.len(),1);
    assert!(games[0].id.starts_with("rom:dolphin:"));
    assert_eq!(games[0].platform,"gamecube");
    // A plausible filename with no validated Wii header cannot claim a save.
    fs::remove_file(&f.rom).unwrap();
    f.rom = f.root.join("games/RABP01.rvz");
    fs::write(&f.rom, b"not a disc header").unwrap();
    let games = discover(f.scan.clone(), &f.config, &saves);
    assert_eq!(games.len(),1);
    assert!(games[0].id.starts_with("rom:dolphin:"));
    assert_eq!(fs::read(&f.save).unwrap(),b"synthetic existing save");
}
#[test]
fn rom_promotion_cemu_first_save_keeps_one_entry_with_existing_artwork_identity(){
    let mut f=Fixture::new();fs::remove_file(&f.rom).unwrap();let code=f.root.join("games/Folder/code");fs::create_dir_all(&code).unwrap();let rom=code.join("example.rpx");fs::write(&rom,b"synthetic rpx, never executed").unwrap();fs::write(code.join("app.xml"),b"<app><title_id>000500001234AB00</title_id></app>").unwrap();f.scan.locations.selected.clear();f.scan.locations.selected.insert("roms-cemu".into(),vec![f.root.join("games")]);let game=f.games().remove(0);let art=f.root.join("chosen-cemu-art.png");f.config.set_cached_artwork(&game.id,Some(&art)).unwrap();
    let mlc=f.root.join("mlc01");let save=mlc.join("usr/save/00050000/1234ab00/user/80000001/progress.dat");fs::create_dir_all(save.parent().unwrap()).unwrap();fs::write(&save,b"new synthetic save").unwrap();let saves=crate::discover_cemu_targets(&mlc).unwrap();assert_eq!(saves.len(),1);assert_eq!(saves[0].id,game.id);assert!(discover(f.scan.clone(),&f.config,&saves).is_empty());assert_eq!(f.config.target_artwork(&saves[0].id),art.to_str());assert_eq!(fs::read(save).unwrap(),b"new synthetic save");
}
#[test]
fn rom_promotion_legacy_cemu_ids_keep_binding_disable_override_and_source_mapping(){
    let mut f=Fixture::new();fs::remove_file(&f.rom).unwrap();let code=f.root.join("games/Folder/code");fs::create_dir_all(&code).unwrap();f.rom=code.join("example.rpx");fs::write(&f.rom,b"synthetic rpx").unwrap();fs::write(code.join("app.xml"),b"<app><title_id>000500001234AB00</title_id></app>").unwrap();f.exe=f.root.join("portable/Cemu.exe");program(&f.exe);f.scan.locations.executables.clear();f.scan.locations.executables.insert("cemu".into(),vec![f.exe.clone()]);f.scan.locations.selected.clear();f.scan.locations.selected.insert("roms-cemu".into(),vec![f.root.join("games")]);
    let old="cemu:000500001234ab00";let canonical="cemu:000500001234AB00";let art=f.root.join("legacy-art.png");f.config.set_cached_artwork(old,Some(&art)).unwrap();f.config.set_artwork_crop(old,0.2,0.8).unwrap();assert_eq!(f.games()[0].id,old);let binding=f.bind(false);let fingerprint=binding.fingerprint().unwrap();
    let mlc=f.root.join("mlc01");let default=mlc.join("usr/save/00050000/1234ab00/user");let chosen=f.root.join("other/mlc01/usr/save/00050000/1234ab00/user");fs::create_dir_all(&default).unwrap();fs::create_dir_all(&chosen).unwrap();fs::write(chosen.join("progress.dat"),b"synthetic progress").unwrap();f.scan.locations.selected.insert("cemu".into(),vec![mlc]);f.config.set_path_override(old,Some(&chosen)).unwrap();f.config.set_enabled(old,false).unwrap();f.config.set_enabled(canonical,true).unwrap();
    let saves=crate::batch_discovery::discover_windows_profile(f.scan.clone(),&f.config).unwrap();let row=saves.iter().find(|row|row.id==old).unwrap();assert!(!row.enabled);assert_eq!(row.path,chosen);assert!(discover(f.scan.clone(),&f.config,&saves).is_empty());assert_eq!(f.config.target_artwork(canonical),art.to_str());assert_eq!(f.config.artwork_crop(canonical),(0.2,0.8));assert_eq!(f.config.launch_binding(binding.id()).unwrap().unwrap().fingerprint().unwrap(),fingerprint);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(_,revision)=store.load(KEY).unwrap().unwrap();let revision=store.save(&f.config,KEY,Some(&revision)).unwrap();crate::edit_profile_target_settings(&f.root,KEY,&f.root,&revision,crate::TargetEdit::Enabled{id:old.into(),enabled:true}).unwrap();f.config=store.load(KEY).unwrap().unwrap().0;assert_eq!(f.config.enabled(canonical),Some(true));let mut resolver=WindowsSessionCaptureSources::new(f.scan.clone());let sources=resolver.resolve(&f.config,&[old.into()],&AtomicBool::new(false)).unwrap();assert_eq!(sources.len(),1);assert_eq!(sources[0].id,old);assert_eq!(sources[0].path,chosen);assert!(resolver.first_save_exists(&f.config,old,&AtomicBool::new(false)).unwrap());assert_eq!(fs::read(chosen.join("progress.dat")).unwrap(),b"synthetic progress");
}
#[test]
fn rom_promotion_cemu_conflicting_case_overrides_hold_instead_of_choosing_a_path(){
    let mut f=Fixture::new();let first=f.root.join("first");let second=f.root.join("second");fs::create_dir(&first).unwrap();fs::create_dir(&second).unwrap();f.config.set_path_override("cemu:000500001234ab00",Some(&first)).unwrap();f.config.set_path_override("cemu:000500001234AB00",Some(&second)).unwrap();assert!(crate::batch_discovery::discover_windows_profile(f.scan.clone(),&f.config).is_err());assert!(first.exists() && second.exists());
    let upper=f.root.join("Case");let lower=f.root.join("case");fs::create_dir(&upper).unwrap();#[cfg(unix)]fs::create_dir(&lower).unwrap();f.config.set_path_override("cemu:000500001234ab00",Some(&upper)).unwrap();f.config.set_path_override("cemu:000500001234AB00",Some(&lower)).unwrap();assert!(crate::batch_discovery::discover_windows_profile(f.scan.clone(),&f.config).is_err());
}

#[test]
fn cemu_wua_base_update_and_dlc_are_one_launchable_game_without_saves(){
    let mut f=Fixture::new();fs::remove_file(&f.rom).unwrap();
    let rom=f.root.join("games/Bundle.wua");fs::write(&rom,b"synthetic container, never executed").unwrap();
    let profile=f.scan.locations.roaming.join("Cemu");fs::create_dir_all(&profile).unwrap();
    fs::write(profile.join("title_list_cache.xml"),format!("<title_list>{}</title_list>",["000500001234AB00","0005000E1234AB00","0005000C1234AB00"].iter().map(|id|format!("<title titleId=\"{id}\"><path>{}</path></title>",rom.to_string_lossy())).collect::<String>())).unwrap();
    f.scan.locations.selected.clear();
    let games=f.games();assert_eq!(games.len(),1);assert_eq!(games[0].id,"cemu:000500001234AB00");assert_eq!(games[0].rom_path,rom);
    assert!(!f.save.exists());assert!(!f.root.join("Backups").exists());
}
fn quiver_install(f:&mut Fixture,preferred:Value)->PathBuf{
    fs::remove_file(&f.rom).unwrap();f.scan.locations.selected.clear();
    let root=f.scan.locations.roaming.join("com.quiverlauncher.app");let install=root.join("apps/GenericPort");fs::create_dir_all(&install).unwrap();
    fs::write(root.join("library.json"),b"[]").unwrap();
    fs::write(root.join("installs.json"),serde_json::to_vec(&json!({"game":{"folder":"GenericPort","executables":["extract.exe"]}})).unwrap()).unwrap();
    fs::write(root.join("catalog.json"),serde_json::to_vec(&json!({"game":{"name":"Metadata supplied game","projectName":"GenericRecomp","gameId":"opaque-title","consoles":["gcn"],"launcher":{"preferredExecutables":{"windows":preferred,"linux":preferred}}}})).unwrap()).unwrap();
    install
}
fn program(path:&Path){fs::write(path,b"synthetic program, never executed").unwrap();#[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(path,fs::Permissions::from_mode(0o700)).unwrap();}}
#[test]
fn quiver_installed_game_without_save_uses_metadata_and_keeps_stable_first_save_id(){
    let mut f=Fixture::new();let install=quiver_install(&mut f,json!(["Game.exe"]));let exe=install.join("Game.exe");program(&exe);program(&install.join("extract.exe"));
    let games=f.games();assert_eq!(games.len(),1);let game=&games[0];assert_eq!(game.id,"quiver:genericport");assert_eq!(game.name,"Metadata supplied game");assert_eq!(game.display_emulator.as_deref(),Some("GenericRecomp (Quiver)"));assert_eq!(game.platform,"gamecube");assert_eq!(game.rom_path,exe);assert_eq!(game.as_row()["save_available"],false);
    assert!(crate::batch_discovery::discover_windows_profile(f.scan.clone(),&f.config).unwrap().iter().all(|r|r.id!=game.id));
    f.exe=exe.clone();f.rom=exe;f.save=install.join("save/slot.sav");
    // Quiver sources retain their explicit opt-in requirement. Adding a Steam
    // launch alone does not grant authority over a later discovered directory.
    f.config.set_enabled(&game.id,true).unwrap();let binding=f.bind(false);let result=f.launch(&binding,true).unwrap();
    assert!(prepare_capture(&f.root,KEY,&result.session_id,&mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&AtomicBool::new(false)).unwrap());
    let snapshot=capture_profile_session(&f.root,KEY,&result.session_id,&mut WindowsSessionCaptureSources::new(f.scan.clone()),&mut Guard(false),&mut Quiet,SnapshotMetadata{created_at:"2026-12-08T13:00:00Z".into(),device:"Synthetic".into(),app_version:"Test".into()},&AtomicBool::new(false)).unwrap();
    assert_eq!(snapshot.targets[0].id,game.id);
    let saves=crate::batch_discovery::discover_windows_profile(f.scan.clone(),&f.config).unwrap();
    assert!(!discover(f.scan.clone(),&f.config,&saves).iter().any(|r|r.id==game.id));
}
#[test]
fn quiver_missing_or_ambiguous_program_requires_choice_inside_the_install(){
    let mut f=Fixture::new();let install=quiver_install(&mut f,json!(["Game.exe","Other.exe"]));let exe=install.join("Game.exe");program(&exe);program(&install.join("Other.exe"));program(&install.join("extract.exe"));
    let mut game=f.games().remove(0);assert_eq!(game.rom_path,install);
    let proposal=crate::launch_discovery::resolve(&f.config,&game.id,&game.title_id,&game.emulator,Path::new(""),f.scan.clone(),None,Some(install.clone()));assert_eq!(proposal.state,"choose_program");
    assert!(game.select_path(&f.exe).is_err());
    let refused=crate::launch_discovery::resolve(&f.config,&game.id,&game.title_id,&game.emulator,Path::new(""),f.scan.clone(),Some(f.exe.clone()),Some(install.clone()));assert_ne!(refused.state,"ready");
    game.select_path(&exe).unwrap();let proposal=crate::launch_discovery::resolve(&f.config,&game.id,&game.title_id,&game.emulator,Path::new(""),f.scan.clone(),Some(exe.clone()),Some(install));assert_eq!(proposal.state,"ready");assert!(proposal.arguments.is_empty());assert_eq!(proposal.executable,Some(exe));assert!(!f.root.join("Backups").exists());
    let catalog=f.scan.locations.roaming.join("com.quiverlauncher.app/catalog.json");
    let mut metadata:Value=serde_json::from_slice(&fs::read(&catalog).unwrap()).unwrap();metadata["game"]["launcher"].as_object_mut().unwrap().remove("preferredExecutables");fs::write(catalog,serde_json::to_vec(&metadata).unwrap()).unwrap();
    assert!(checked_metadata(&f.games()[0].rom_path).unwrap().unwrap().is_dir(),"asset executable list must not automatically choose an extractor");
}
#[test]
fn quiver_v3_installed_without_saves_is_visible_and_duplicate_installs_do_not_choose_silently(){
    let mut f=Fixture::new();fs::remove_file(&f.rom).unwrap();f.scan.locations.selected.clear();
    let root=f.root.join("PortableQuiver");let install=root.join("Apps/Port");fs::create_dir_all(&install).unwrap();
    fs::write(root.join("settings.json"),b"{}").unwrap();fs::write(root.join("apps.json"),serde_json::to_vec(&json!({"apps":[{"folderName":"Port","name":"Old installed port"}]})).unwrap()).unwrap();f.scan.locations.selected.insert("quiver".into(),vec![root.clone()]);
    let games=f.games();assert_eq!(games.len(),1);assert_eq!(games[0].id,"quiver:port");assert_eq!(games[0].rom_path,install);
    let other=f.root.join("OtherQuiver");fs::create_dir_all(other.join("Apps/Port")).unwrap();fs::write(other.join("settings.json"),b"{}").unwrap();fs::copy(root.join("apps.json"),other.join("apps.json")).unwrap();f.scan.locations.selected.get_mut("quiver").unwrap().push(other);
    assert!(f.games().is_empty());
}

#[test]
#[ignore="explicit read-only live metadata diagnosis; never load the protected profile"]
fn read_only_installed_library_inventory(){
    let locations=serde_json::from_str(&std::env::var("SAVEBORNE_LIBRARY_READONLY_LOCATIONS").expect("explicit native location input")).unwrap();
    let scan=WindowsScanRequest{locations,config:None,title_library:None,cemu_database:None};
    let games=discover(scan,&SaveborneConfiguration::fresh().unwrap(),&[]);
    for game in games.iter().filter(|g|g.adapter=="cemu" || g.adapter=="quiver"){println!("{} | {} | {}",game.adapter,game.name,if checked_metadata(&game.rom_path).ok().flatten().is_some_and(|m|m.is_file()){"program/game file found"}else{"choose game program"});}
    println!("Cemu games: {}; installed Quiver games: {}",games.iter().filter(|g|g.adapter=="cemu").count(),games.iter().filter(|g|g.adapter=="quiver").count());
}

#[test]
fn quiver_no_save_editor_requires_explicit_opt_in_and_registers_only_the_selected_program(){
    let mut f=Fixture::new();let install=quiver_install(&mut f,json!([]));let exe=install.join("Chosen.exe");program(&exe);
    f.config.record_recovery_key_export().unwrap();let route=f.config.create_cloud_route("google-drive".into(),"account_1".into(),"folder_1".into()).unwrap();let policy=f.config.source_policy_fingerprint().unwrap();let game=f.games().remove(0);
    ConfigurationStore::open(&f.root).unwrap().save(&f.config,KEY,None).unwrap();
    let scan=json!({"locations":{"documents":f.root.join("documents"),"roaming":f.root.join("roaming"),"local":f.root.join("local")}});
    let request=json!({"action":"save","target_id":game.id,"expected_binding":null,"expected_fingerprint":null,"expected_policy":policy,"name":game.name,"executable":exe,"arguments":[],"working_directory":install,"route_id":route.id(),"allow_offline":true,"receive_before_play":true,"rom":{"scan":scan,"path":exe,"enable_first_save_sync":true}});
    let mut unapproved=request.clone();unapproved["rom"]["enable_first_save_sync"]=json!(false);assert!(crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(unapproved).unwrap(),65536).is_err());
    let mut wrong=request.clone();wrong["executable"]=json!(f.exe);wrong["rom"]["path"]=json!(f.exe);assert!(crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(wrong).unwrap(),65536).is_err());
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut current,revision)=store.load(KEY).unwrap().unwrap();
    let other=current.register_launch_binding(LaunchBindingSpec{name:"Other game".into(),executable:f.exe.to_string_lossy().into(),arguments:vec![],working_directory:f.exe.parent().unwrap().to_string_lossy().into(),targets:vec!["mgba:other".into()],destination:None,offline_policy:OfflinePlayPolicy::AllowPlayAndQueue,tracking:LaunchTracking::OwnedProcessTree,enabled:true}).unwrap();
    let mut held=current.prepare_launch_session(other.id()).unwrap();store.save(&current,KEY,Some(&revision)).unwrap();let active_policy=current.source_policy_fingerprint().unwrap();
    let output=crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(request.clone()).unwrap(),65536).unwrap();let output:Value=serde_json::from_str(&String::from_utf16(&output[..output.len()-1]).unwrap()).unwrap();assert_eq!(output["awaiting_first_save"],true);assert_eq!(output["sync_enable_pending"],true);
    let(mut current,_)=store.load(KEY).unwrap().unwrap();let id=output["binding"]["id"].as_str().unwrap();let deferred=pending(&current,id).unwrap().unwrap();assert!(deferred.opt_in_pending());assert_eq!(deferred.game.rom_path,exe);assert_eq!(current.enabled(&game.id),None);assert_eq!(current.source_policy_fingerprint().unwrap(),active_policy);assert_eq!(current.game_sessions_live().unwrap().get(held.id()).unwrap().phase(),held.phase());
    assert_eq!(shortcut_binding(&f, &game.id, "Quiver", Some(&install)), json!({"binding_id":id}));
    assert_eq!(shortcut_binding(&f, &game.id, "Quiver", Some(&f.root)), json!({"binding_id":null}));
    assert_eq!(activate_pending_opt_in(&mut current,id).unwrap_err(),ConfigurationError::Busy);assert_eq!(current.source_policy_fingerprint().unwrap(),active_policy);
    let(mut disabled,_)=store.load(KEY).unwrap().unwrap();disabled.set_enabled(&game.id,false).unwrap();assert_eq!(activate_pending_opt_in(&mut disabled,id).unwrap_err(),ConfigurationError::Changed);assert_eq!(disabled.enabled(&game.id),Some(false));
    // Editing the protected command preserves deferred consent without changing policy.
    let mut edit=request.clone();edit.as_object_mut().unwrap().remove("rom");edit["expected_binding"]=output["binding"]["id"].clone();edit["expected_fingerprint"]=output["binding"]["fingerprint"].clone();
    let edited=crate::launch_settings::edit(&f.root,KEY,serde_json::from_value(edit).unwrap(),65536).unwrap();let edited:Value=serde_json::from_str(&String::from_utf16(&edited[..edited.len()-1]).unwrap()).unwrap();assert_eq!(edited["sync_enable_pending"],true);
    let(mut current,revision)=store.load(KEY).unwrap().unwrap();held.hold_unstarted().unwrap();crate::profile_launch::store_record(&mut current,&held).unwrap();store.save(&current,KEY,Some(&revision)).unwrap();
    let binding=current.launch_binding(id).unwrap().unwrap();f.save=install.join("save/slot.sav");assert!(!f.save.exists());f.launch(&binding,true).unwrap();
    let(config,_)=store.load(KEY).unwrap().unwrap();assert_eq!(config.enabled(&game.id),Some(true));assert!(!pending(&config,id).unwrap().unwrap().opt_in_pending());assert!(config.path_override(&game.id).is_none());assert!(f.save.exists());assert!(!f.root.join("Backups").exists());
}


#[cfg(windows)]
#[test]
fn cloud_rom_without_google_client_refuses_implicit_local_launch_at_native_boundary() {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    unsafe extern "C" fn check(_: *mut c_void, _: *const u16, _: usize, _: *const u16,
        _: usize, _: *const crate::profile_ffi::WideName, _: usize) -> u32 { 0 }
    unsafe extern "C" fn start(_: *mut c_void, _: *const u16, _: usize,
        _: *const crate::profile_launch_ffi::LaunchWideArg, _: usize, _: *const u16, _: usize) -> u32 { 1 }
    unsafe extern "C" fn wait(_: *mut c_void, _: *mut i32) -> u32 { 1 }
    let mut f = Fixture::new();
    let binding = f.bind(true);
    let path: Vec<u16> = f.root.as_os_str().encode_wide().collect();
    let scan = json!({"locations":{"documents":f.root.join("documents"),
        "roaming":f.root.join("roaming"),"local":f.root.join("local")}}).to_string();
    let mut output = vec![0u16; 4096];
    let code = unsafe { crate::profile_launch_ffi::saveborne_profile_launch_local_planned(
        path.as_ptr(), path.len(), KEY.as_ptr(), KEY.len(), binding.id().as_ptr(), binding.id().len(),
        scan.as_ptr(), scan.len(), std::ptr::null(), Some(check), Some(start), Some(wait),
        std::ptr::null_mut(), output.as_mut_ptr(), output.len(),
    ) };
    assert_eq!(code, 129);
    let config = ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
    assert_eq!(config.game_sessions_live().unwrap().iter().count(), 0);
    assert!(!f.save.exists());
}
