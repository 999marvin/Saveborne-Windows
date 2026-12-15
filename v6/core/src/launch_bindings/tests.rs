use super::*;
use crate::{
    ConfigurationError, ConfigurationStore, GameLifecycleError, GameSessions,
    SaveborneConfiguration, SteamShortcutSpec, plan_steam_shortcut,
};
use std::{fs, path::PathBuf};
const KEY: &[u8] = &[b'6'; 64];
const PRIVATE_ARG: &str = "synthetic-private-launch-option-not-for-steam";
struct Platform {
    root: PathBuf,
    starts: usize,
    start_error: bool,
    wait_error: bool,
    edit_after_start: bool,
}
impl crate::RegisteredGamePlatform for Platform {
    fn start(&mut self, executable: &str, args: &[String], cwd: &str) -> Result<(), ()> {
        self.starts += 1;
        assert!(!executable.is_empty());
        assert!(args.iter().any(|a| a == PRIVATE_ARG));
        assert_eq!(Path::new(cwd), self.root);
        let store = ConfigurationStore::open_existing(&self.root).unwrap();
        let (mut config, revision) = store.load(KEY).unwrap().unwrap();
        assert!(
            config
                .game_sessions()
                .unwrap()
                .iter()
                .any(|r| r.phase() == crate::GamePhase::Launching)
        );
        if self.edit_after_start {
            config.set_enabled("fixture:concurrent-edit", true).unwrap();
            store.save(&config, KEY, Some(&revision)).unwrap();
        }
        if self.start_error { Err(()) } else { Ok(()) }
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        let (config, _) = ConfigurationStore::open_existing(&self.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap();
        assert!(
            config
                .game_sessions()
                .unwrap()
                .iter()
                .any(|r| r.phase() == crate::GamePhase::Playing)
        );
        if self.wait_error { Err(()) } else { Ok(17) }
    }
}
fn local_binding(f: &Fixture) -> String {
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let mut spec = f.spec(None);
    spec.offline_policy = OfflinePlayPolicy::AllowPlayAndQueue;
    let id = config
        .register_launch_binding(spec)
        .unwrap()
        .id()
        .to_owned();
    ConfigurationStore::open(&f.root)
        .unwrap()
        .save(&config, KEY, None)
        .unwrap();
    id
}
#[test]
fn local_executor_commits_launching_before_start_and_waits_for_tree_before_capture_state() {
    let f = Fixture::new();
    let id = local_binding(&f);
    let mut platform = Platform {
        root: f.root.clone(),
        starts: 0,
        start_error: false,
        wait_error: false,
        edit_after_start: false,
    };
    let result = crate::run_local_profile_game(&f.root, KEY, &id, &mut platform).unwrap();
    assert_eq!(result.phase, crate::GamePhase::WaitingForStableSaves);
    assert_eq!(result.exit_code, 17);
    assert_eq!(platform.starts, 1);
    assert!(matches!(
        crate::run_local_profile_game(&f.root, KEY, &id, &mut platform),
        Err(crate::LaunchExecutionError::Configuration(
            ConfigurationError::Busy
        ))
    ));
    assert_eq!(platform.starts, 1);
    assert!(
        !serde_json::to_string(&result)
            .unwrap()
            .contains(PRIVATE_ARG)
    );
    assert!(!f.root.join("Backups").exists());
}
#[test]
fn local_executor_holds_platform_failures_and_preserves_unrelated_settings() {
    for mode in 0..3 {
        let f = Fixture::new();
        let id = local_binding(&f);
        let mut platform = Platform {
            root: f.root.clone(),
            starts: 0,
            start_error: mode == 0,
            wait_error: mode == 1,
            edit_after_start: mode == 2,
        };
        let result = crate::run_local_profile_game(&f.root, KEY, &id, &mut platform);
        assert!(matches!(
            (mode, &result),
            (0, Err(crate::LaunchExecutionError::PlatformStart))
                | (1, Err(crate::LaunchExecutionError::ObservationFailed))
                | (2, Ok(_))
        ), "mode {mode}, error {:?}", result.as_ref().err());
        if mode == 2 {
            let result = result.unwrap();
            assert_eq!(result.phase, crate::GamePhase::WaitingForStableSaves);
            assert_eq!(result.exit_code, 17);
        }
        let (config, _) = ConfigurationStore::open_existing(&f.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap();
        let records = config.game_sessions().unwrap();
        let record = records.iter().next().unwrap();
        assert_eq!(
            record.phase(),
            if mode == 2 {
                crate::GamePhase::WaitingForStableSaves
            } else {
                crate::GamePhase::ReviewRequired
            }
        );
        if mode == 2 {
            assert_eq!(config.enabled("fixture:concurrent-edit"), Some(true));
            assert!(crate::run_local_profile_game(&f.root, KEY, &id, &mut platform).is_err());
            assert_eq!(platform.starts, 1);
        }
        assert!(!f.root.join("Backups").exists());
    }
}
#[test]
fn local_executor_cannot_bypass_hold_policy_or_a_cloud_preplay_requirement() {
    for cloud in [false, true] {
        let f = Fixture::new();
        let mut config = SaveborneConfiguration::fresh().unwrap();
        let route = config
            .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
            .unwrap();
        let mut spec = f.spec(if cloud {
            Some(SyncDestination::Cloud {
                route_id: route.id().into(),
            })
        } else {
            None
        });
        if cloud {
            spec.offline_policy = OfflinePlayPolicy::AllowPlayAndQueue;
        }
        let id = config
            .register_launch_binding(spec)
            .unwrap()
            .id()
            .to_owned();
        let store = ConfigurationStore::open(&f.root).unwrap();
        let revision = store.save(&config, KEY, None).unwrap();
        let mut platform = Platform {
            root: f.root.clone(),
            starts: 0,
            start_error: false,
            wait_error: false,
            edit_after_start: false,
        };
        assert!(matches!(
            crate::run_local_profile_game(&f.root, KEY, &id, &mut platform),
            Err(crate::LaunchExecutionError::OfflineApprovalRequired)
        ));
        assert_eq!(platform.starts, 0);
        assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    }
}
struct Fixture {
    root: PathBuf,
    program: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-launch-fixture-{id}"));
        fs::create_dir(&root).unwrap();
        let program = root.join("Game – fixture.exe");
        fs::write(
            &program,
            b"synthetic executable placeholder, never executed",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Self { root, program }
    }
    fn spec(&self, destination: Option<SyncDestination>) -> LaunchBindingSpec {
        LaunchBindingSpec {
            name: "Synthetic recompilation".into(),
            executable: self.program.to_str().unwrap().into(),
            arguments: vec![
                "--rom".into(),
                "path with spaces & literal $(text)".into(),
                PRIVATE_ARG.into(),
            ],
            working_directory: self.root.to_str().unwrap().into(),
            targets: vec!["dolphin:fixture".into()],
            destination,
            offline_policy: OfflinePlayPolicy::Hold,
            tracking: LaunchTracking::OwnedProcessTree,
            enabled: true,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::canonicalize(&self.root).unwrap(),
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.root.file_name().unwrap())
        );
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("saveborne-launch-fixture-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}
#[test]
fn encrypted_launch_binding_preserves_arguments_and_ids_but_only_opaque_id_enters_steam_shortcut() {
    let f = Fixture::new();
    let store = ConfigurationStore::open(&f.root).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let backup = config.backup_key().unwrap();
    let route = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
        .unwrap();
    let binding = config
        .register_launch_binding(f.spec(Some(SyncDestination::Cloud {
            route_id: route.id().into(),
        })))
        .unwrap();
    let id = binding.id().to_owned();
    let session = config.prepare_launch_session(&id).unwrap();
    let revision = store.save(&config, KEY, None).unwrap();
    drop(binding);
    let (loaded, loaded_revision) = store.load(KEY).unwrap().unwrap();
    assert_eq!(revision, loaded_revision);
    let binding = loaded.launch_binding(&id).unwrap().unwrap();
    assert!(binding.command().1.iter().any(|a| a == PRIVATE_ARG));
    assert_eq!(binding.target_ids(), ["dolphin:fixture"]);
    assert!(binding.verify_session(&session).is_ok());
    let restored = loaded.game_sessions().unwrap();
    assert_eq!(
        restored
            .get(session.id())
            .unwrap()
            .launch_binding_fingerprint(),
        session.launch_binding_fingerprint()
    );
    let plan = plan_steam_shortcut(
        None,
        &SteamShortcutSpec {
            account: "123".into(),
            binding: id.clone(),
            title: "Synthetic recompilation".into(),
            wrapper: f.program.clone(),
        },
        None,
    )
    .unwrap();
    assert!(
        !plan
            .bytes()
            .windows(PRIVATE_ARG.len())
            .any(|w| w == PRIVATE_ARG.as_bytes())
    );
    assert!(plan.bytes().windows(id.len()).any(|w| w == id.as_bytes()));
    for item in fs::read_dir(f.root.join("saveborne-config-v1")).unwrap() {
        let item = item.unwrap();
        if item.file_type().unwrap().is_file() {
            let bytes = fs::read(item.path()).unwrap();
            assert!(
                !bytes
                    .windows(PRIVATE_ARG.len())
                    .any(|w| w == PRIVATE_ARG.as_bytes())
            );
        }
    }
    assert!(loaded.backup_key().unwrap().as_slice() == backup.as_slice());
}
#[test]
fn binding_edits_cannot_retarget_pending_sessions_or_mutate_frozen_fingerprints() {
    let f = Fixture::new();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let first = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "first".into())
        .unwrap();
    let second = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "second".into())
        .unwrap();
    config.select_cloud_route(first.id()).unwrap();
    assert!(
        matches!(config.selected_sync_destination().unwrap(),Some(SyncDestination::Cloud {route_id}) if route_id==first.id())
    );
    let binding = config
        .register_launch_binding(f.spec(Some(SyncDestination::Cloud {
            route_id: first.id().into(),
        })))
        .unwrap();
    let session = config.prepare_launch_session(binding.id()).unwrap();
    config.select_cloud_route(second.id()).unwrap();
    assert_eq!(
        config.selected_cloud_route().unwrap().unwrap().id(),
        second.id()
    );
    assert!(
        matches!(session.destination(),Some(SyncDestination::Cloud {route_id}) if route_id==first.id())
    );
    let mut spec = f.spec(Some(SyncDestination::Cloud {
        route_id: second.id().into(),
    }));
    spec.arguments.push("different argument".into());
    let next = config
        .replace_launch_binding(binding.id(), &binding.fingerprint().unwrap(), spec)
        .unwrap();
    assert_eq!(binding.id(), next.id());
    assert!(matches!(
        next.verify_session(&session),
        Err(LaunchBindingError::Changed)
    ));
    assert!(matches!(
        config.replace_launch_binding(binding.id(), &binding.fingerprint().unwrap(), f.spec(None)),
        Err(ConfigurationError::Changed)
    ));
    let mut records = GameSessions::default();
    records.save(session.clone()).unwrap();
    let mut modified = serde_json::to_value(&session).unwrap();
    modified["launch_binding_fingerprint"] = serde_json::json!(next.fingerprint().unwrap());
    assert_eq!(
        records.save(serde_json::from_value(modified).unwrap()),
        Err(GameLifecycleError::InvalidRecord)
    );
    config.select_sync_destination(None).unwrap();
    assert!(config.selected_cloud_route().unwrap().is_none());
}
#[test]
fn repeated_launch_requests_coalesce_before_play_and_hold_while_a_game_session_is_active() {
    let f = Fixture::new();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let route = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
        .unwrap();
    let binding = config
        .register_launch_binding(f.spec(Some(SyncDestination::Cloud {
            route_id: route.id().into(),
        })))
        .unwrap();
    let mut record = config.prepare_launch_session(binding.id()).unwrap();
    assert_eq!(
        config.prepare_launch_session(binding.id()).unwrap().id(),
        record.id()
    );
    let mut records = config.game_sessions().unwrap();
    record.after_preplay(crate::SessionCheck::Verified).unwrap();
    records.save(record.clone()).unwrap();
    record.launch_requested().unwrap();
    records.save(record.clone()).unwrap();
    config.set_game_sessions(&records).unwrap();
    assert!(matches!(
        config.prepare_launch_session(binding.id()),
        Err(ConfigurationError::Busy)
    ));
}
#[test]
fn stale_programs_can_be_disabled_without_filesystem_access_and_never_implicitly_reenabled() {
    let f = Fixture::new();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let binding = config.register_launch_binding(f.spec(None)).unwrap();
    fs::remove_file(&f.program).unwrap();
    let reloaded = config.launch_binding(binding.id()).unwrap().unwrap();
    assert!(matches!(
        reloaded.new_session(),
        Err(LaunchBindingError::MissingProgram)
    ));
    let disabled = config
        .set_launch_binding_enabled(binding.id(), &binding.fingerprint().unwrap(), false)
        .unwrap();
    assert!(!disabled.enabled());
    assert!(matches!(
        disabled.new_session(),
        Err(LaunchBindingError::Disabled)
    ));
    assert!(
        config
            .set_launch_binding_enabled(binding.id(), &disabled.fingerprint().unwrap(), true)
            .is_err()
    );
    assert!(
        !config
            .launch_binding(binding.id())
            .unwrap()
            .unwrap()
            .enabled()
    );
}
#[test]
fn aliases_invalid_arguments_disabled_targets_opt_in_stores_handoffs_and_legacy_unbound_sessions_are_held()
 {
    let f = Fixture::new();
    let mut invalid = f.spec(None);
    invalid.executable = f
        .root
        .join("..")
        .join("untrusted.exe")
        .to_str()
        .unwrap()
        .into();
    assert!(matches!(
        LaunchBinding::register(invalid),
        Err(LaunchBindingError::UnsafePath)
    ));
    let mut invalid = f.spec(None);
    invalid.arguments.push("argument\0trailer".into());
    assert!(matches!(
        LaunchBinding::register(invalid),
        Err(LaunchBindingError::Invalid)
    ));
    let mut config = SaveborneConfiguration::fresh().unwrap();
    config.set_enabled("dolphin:fixture", false).unwrap();
    assert!(config.register_launch_binding(f.spec(None)).is_err());
    for id in ["xemu:hdd", "xenia:content", "quiver:game"] {
        let mut spec = f.spec(None);
        spec.targets = vec![id.into()];
        assert!(config.register_launch_binding(spec).is_err());
    }
    let mut handoff = f.spec(None);
    handoff.tracking = LaunchTracking::ExistingServiceHandoff;
    let binding = LaunchBinding::register(handoff).unwrap();
    assert!(matches!(
        binding.new_session(),
        Err(LaunchBindingError::UnsupportedTracking)
    ));
    let direct = LaunchBinding::register(f.spec(None)).unwrap();
    let legacy = GameSessionRecord::for_destination(
        direct.id().into(),
        direct.target_ids().to_vec(),
        None,
        OfflinePlayPolicy::Hold,
    )
    .unwrap();
    assert!(matches!(
        direct.verify_session(&legacy),
        Err(LaunchBindingError::UnboundSession)
    ));
}
