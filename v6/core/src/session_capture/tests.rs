use super::*;
use crate::{
    GamePhase, LaunchBindingSpec, LaunchTracking, OfflinePlayPolicy, SessionCheck, SyncDestination,
    WindowsLocations,
};
use serde_json::json;
use std::{fs, path::PathBuf};
const KEY: &[u8] = &[b'7'; 64];
fn closed_guard(root: &Path) -> Guard {
    Guard {
        block_at: usize::MAX,
        root: root.into(),
        calls: 0,
        edit_at: usize::MAX,
        running: false,
    }
}
struct Redirected {
    inner: WindowsSessionCaptureSources,
    path: PathBuf,
}
struct CancellingGuard<'a> {
    inner: Guard,
    cancel: &'a AtomicBool,
}
impl OperationProcessGuard for CancellingGuard<'_> {
    fn ensure_closed(&mut self, source: &BackupSource) -> Result<(), ProcessBlock> {
        self.inner.ensure_closed(source)?;
        self.cancel.store(true, Ordering::Relaxed);
        Ok(())
    }
}
#[test]
fn cancelled_local_launch_does_not_spawn_or_commit_a_partial_plan() {
    for before in [true, false] {
        let f = Fixture::configured(false);
        let store = ConfigurationStore::open_existing(&f.root).unwrap();
        let (config, revision) = store.load(KEY).unwrap().unwrap();
        let records = config.game_sessions_live().unwrap();
        let binding = records.get(&f.session).unwrap().binding_id().to_owned();
        let cancel = AtomicBool::new(before);
        let mut platform = LocalPlatform {
            root: f.root.clone(),
            source: f.source.clone(),
            starts: 0,
        };
        let mut guard = CancellingGuard {
            inner: closed_guard(&f.root),
            cancel: &cancel,
        };
        assert!(matches!(
            crate::run_local_profile_game_with_sources(
                &f.root,
                KEY,
                &binding,
                &mut platform,
                &mut f.resolver(),
                &mut guard,
                &cancel
            ),
            Err(crate::LaunchExecutionError::Cancelled)
        ));
        assert_eq!(platform.starts, 0);
        assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
        assert!(!f.root.join("Backups").exists());
        assert_eq!(
            fs::read(&f.source).unwrap(),
            b"synthetic post-game progress"
        );
    }
}
struct CancelAfterStart<'a> {
    inner: LocalPlatform,
    cancel: &'a AtomicBool,
}
impl crate::RegisteredGamePlatform for CancelAfterStart<'_> {
    fn start(&mut self, exe: &str, args: &[String], cwd: &str) -> Result<(), ()> {
        self.inner.start(exe, args, cwd)?;
        self.cancel.store(true, Ordering::Relaxed);
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        self.inner.wait_tree_exit()
    }
}
#[test]
fn cancellation_after_spawn_still_observes_tree_exit_and_holds_capture_until_retry() {
    let f = Fixture::configured(false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let records = config.game_sessions_live().unwrap();
    let binding = records.get(&f.session).unwrap().binding_id().to_owned();
    let cancel = AtomicBool::new(false);
    let mut platform = CancelAfterStart {
        inner: LocalPlatform {
            root: f.root.clone(),
            source: f.source.clone(),
            starts: 0,
        },
        cancel: &cancel,
    };
    let mut guard = closed_guard(&f.root);
    let result = crate::run_local_profile_game_with_sources(
        &f.root,
        KEY,
        &binding,
        &mut platform,
        &mut f.resolver(),
        &mut guard,
        &cancel,
    )
    .unwrap();
    assert_eq!(result.phase, GamePhase::WaitingForStableSaves);
    assert_eq!(
        fs::read(&f.source).unwrap(),
        b"synthetic game wrote progress"
    );
    assert!(matches!(
        capture_profile_session(
            &f.root,
            KEY,
            &f.session,
            &mut f.resolver(),
            &mut guard,
            &mut Quiet { change: None },
            f.metadata(),
            &cancel
        ),
        Err(SessionCaptureError::Cancelled)
    ));
    assert!(!f.root.join("Backups").exists());
    capture(&f, &mut Quiet { change: None }, &mut guard).unwrap();
}
impl SessionCaptureSources for Redirected {
    fn resolve(
        &mut self,
        profile: &SaveborneConfiguration,
        ids: &[String],
        cancel: &AtomicBool,
    ) -> Result<Vec<BackupSource>, SessionCaptureError> {
        let mut sources = self.inner.resolve(profile, ids, cancel)?;
        sources[0].path = self.path.clone();
        Ok(sources)
    }
}
#[test]
fn frozen_paths_reject_external_redirection_without_a_profile_settings_change() {
    let f = Fixture::new();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    let other = f.root.join("Saves/redirected.sav");
    fs::write(&other, b"another synthetic save").unwrap();
    let mut resolver = Redirected {
        inner: f.resolver(),
        path: other.clone(),
    };
    let mut guard = closed_guard(&f.root);
    assert!(matches!(
        capture_profile_session(
            &f.root,
            KEY,
            &f.session,
            &mut resolver,
            &mut guard,
            &mut Quiet { change: None },
            f.metadata(),
            &AtomicBool::new(false)
        ),
        Err(SessionCaptureError::SourcePlan)
    ));
    assert_eq!(guard.calls, 0);
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
    assert!(!f.root.join("Backups").exists());
    assert_eq!(fs::read(other).unwrap(), b"another synthetic save");
    assert_eq!(
        fs::read(&f.source).unwrap(),
        b"synthetic post-game progress"
    );
}
#[test]
fn legacy_session_without_runtime_plan_loads_but_cannot_authorize_capture() {
    let f = Fixture::configured(false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(KEY).unwrap().unwrap();
    let mut records = config.game_sessions_live().unwrap();
    let mut record = records.get(&f.session).unwrap().clone();
    record
        .after_preplay(SessionCheck::DestinationUnavailable)
        .unwrap();
    records.save(record.clone()).unwrap();
    record.launch_requested().unwrap();
    records.save(record.clone()).unwrap();
    record.game_started().unwrap();
    records.save(record.clone()).unwrap();
    record.game_tree_exited(0).unwrap();
    records.save(record).unwrap();
    config.set_game_sessions(&records).unwrap();
    store.save(&config, KEY, Some(&revision)).unwrap();
    let mut guard = closed_guard(&f.root);
    assert!(matches!(
        capture(&f, &mut Quiet { change: None }, &mut guard),
        Err(SessionCaptureError::SourcePlan)
    ));
    assert_eq!(guard.calls, 0);
    assert!(!f.root.join("Backups").exists());
}
#[test]
fn source_planning_roundtrips_and_rechecks_writers_without_rebinding_or_new_generations() {
    let f = Fixture::configured(false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, before) = store.load(KEY).unwrap().unwrap();
    let mut guard = closed_guard(&f.root);
    let cancel = AtomicBool::new(false);
    let fingerprint = crate::prepare_profile_session_sources(
        &f.root,
        KEY,
        &f.session,
        &mut f.resolver(),
        &mut guard,
        &cancel,
    )
    .unwrap();
    let (config, planned) = store.load(KEY).unwrap().unwrap();
    assert_ne!(before, planned);
    assert_eq!(fingerprint.len(), 64);
    assert_eq!(
        config
            .game_sessions_live()
            .unwrap()
            .get(&f.session)
            .unwrap()
            .runtime_source_fingerprint(),
        Some(fingerprint.as_str())
    );
    assert_eq!(
        crate::prepare_profile_session_sources(
            &f.root,
            KEY,
            &f.session,
            &mut f.resolver(),
            &mut guard,
            &cancel
        )
        .unwrap(),
        fingerprint
    );
    assert_eq!(store.load(KEY).unwrap().unwrap().1, planned);
    assert_eq!(guard.calls, 2);
    guard.running = true;
    assert!(matches!(
        crate::prepare_profile_session_sources(
            &f.root,
            KEY,
            &f.session,
            &mut f.resolver(),
            &mut guard,
            &cancel
        ),
        Err(SessionCaptureError::Process(_))
    ));
    guard.running = false;
    let mut redirected = Redirected {
        inner: f.resolver(),
        path: f.root.join("Saves/other.sav"),
    };
    assert!(matches!(
        crate::prepare_profile_session_sources(
            &f.root,
            KEY,
            &f.session,
            &mut redirected,
            &mut guard,
            &cancel
        ),
        Err(SessionCaptureError::SourcePlan)
    ));
    assert_eq!(store.load(KEY).unwrap().unwrap().1, planned);
    assert!(!f.root.join("Backups").exists());
    // Only the deliberately imported V5 fixture is plaintext; generation files
    // must not expose the new runtime path plan or its source filename.
    for generation in fs::read_dir(f.root.join("saveborne-config-v1")).unwrap() {
        let path = generation.unwrap().path();
        if path.is_dir() {
            for file in fs::read_dir(path).unwrap() {
                let bytes = fs::read(file.unwrap().path()).unwrap();
                assert!(!bytes.windows(b"slot.sav".len()).any(|s| s == b"slot.sav"));
                assert!(
                    !bytes
                        .windows(b"saveborne_session_sources".len())
                        .any(|s| s == b"saveborne_session_sources")
                );
            }
        }
    }
}
#[test]
fn planning_cancellation_writers_and_concurrent_settings_leave_no_new_plan() {
    for mode in 0..3 {
        let f = Fixture::configured(false);
        let store = ConfigurationStore::open_existing(&f.root).unwrap();
        let (_, revision) = store.load(KEY).unwrap().unwrap();
        let mut guard = closed_guard(&f.root);
        guard.running = mode == 1;
        guard.edit_at = if mode == 2 { 1 } else { usize::MAX };
        let result = crate::prepare_profile_session_sources(
            &f.root,
            KEY,
            &f.session,
            &mut f.resolver(),
            &mut guard,
            &AtomicBool::new(mode == 0),
        );
        assert!(matches!(
            (mode, result),
            (0, Err(SessionCaptureError::Cancelled))
                | (1, Err(SessionCaptureError::Process(_)))
                | (
                    2,
                    Err(SessionCaptureError::Configuration(
                        ConfigurationError::Changed
                    ))
                )
        ));
        let (config, current) = store.load(KEY).unwrap().unwrap();
        assert!(config.frozen_session_sources(&f.session).unwrap().is_none());
        assert!(
            config
                .game_sessions_live()
                .unwrap()
                .get(&f.session)
                .unwrap()
                .runtime_source_fingerprint()
                .is_none()
        );
        if mode == 2 {
            assert_ne!(current, revision);
            assert_eq!(config.enabled("fixture:concurrent-setting"), Some(true));
        } else {
            assert_eq!(current, revision);
        }
        assert!(!f.root.join("Backups").exists());
    }
}
struct LocalPlatform {
    root: PathBuf,
    source: PathBuf,
    starts: usize,
}
impl crate::RegisteredGamePlatform for LocalPlatform {
    fn start(&mut self, _: &str, _: &[String], _: &str) -> Result<(), ()> {
        let (config, _) = ConfigurationStore::open_existing(&self.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap();
        let records = config.game_sessions_live().unwrap();
        let record = records.iter().next().unwrap();
        assert_eq!(record.phase(), GamePhase::Launching);
        assert!(record.runtime_source_fingerprint().is_some());
        assert!(
            config
                .frozen_session_sources(record.id())
                .unwrap()
                .is_some()
        );
        self.starts += 1;
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        fs::write(&self.source, b"synthetic game wrote progress").unwrap();
        Ok(0)
    }
}
#[test]
fn trusted_local_executor_freezes_before_spawn_then_captures_after_tree_exit() {
    let f = Fixture::configured(false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let records = config.game_sessions_live().unwrap();
    let binding = records.get(&f.session).unwrap().binding_id().to_owned();
    let mut platform = LocalPlatform {
        root: f.root.clone(),
        source: f.source.clone(),
        starts: 0,
    };
    let cancel = AtomicBool::new(false);
    let mut guard = closed_guard(&f.root);
    let result = crate::run_local_profile_game_with_sources(
        &f.root,
        KEY,
        &binding,
        &mut platform,
        &mut f.resolver(),
        &mut guard,
        &cancel,
    )
    .unwrap();
    assert_eq!(result.session_id, f.session);
    assert_eq!(platform.starts, 1);
    assert_eq!(result.phase, GamePhase::WaitingForStableSaves);
    assert!(!f.root.join("Backups").exists());
    let snapshot = capture(&f, &mut Quiet { change: None }, &mut guard).unwrap();
    assert!(crate::snapshot::snapshot_id_valid(&snapshot.id));
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let records = config.game_sessions_live().unwrap();
    let record = records.get(&f.session).unwrap();
    assert_eq!(record.phase(), GamePhase::PendingSync);
    assert_eq!(record.revision(), Some(snapshot.id.as_str()));
    assert_eq!(
        fs::read(&f.source).unwrap(),
        b"synthetic game wrote progress"
    );
}
struct Fixture {
    root: PathBuf,
    source: PathBuf,
    session: String,
}
impl Fixture {
    fn new() -> Self {
        Self::configured(true)
    }
    fn configured(waiting: bool) -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-session-capture-fixture-{id}"));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("Saves")).unwrap();
        let source = root.join("Saves/slot.sav");
        fs::write(&source, b"synthetic post-game progress").unwrap();
        let program = root.join("synthetic.exe");
        fs::write(&program, b"synthetic placeholder, never executed").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let legacy = root.join("fixture-config.json");
        fs::write(&legacy,serde_json::to_vec(&json!({"config_version":4,"cloud":{"recovery_key":"a".repeat(64)},"custom_targets":[{"id":"custom:fixture","name":"Synthetic save","emulator":"Fixture","path":source,"kind":"FILE","enabled":true}]})).unwrap()).unwrap();
        let mut config = SaveborneConfiguration::import_v5(&legacy).unwrap();
        let route = config
            .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
            .unwrap();
        let binding = config
            .register_launch_binding(LaunchBindingSpec {
                name: "Fixture".into(),
                executable: program.to_str().unwrap().into(),
                arguments: vec![],
                working_directory: root.to_str().unwrap().into(),
                targets: vec!["custom:fixture".into()],
                destination: if waiting {
                    Some(SyncDestination::Cloud {
                        route_id: route.id().into(),
                    })
                } else {
                    None
                },
                offline_policy: if waiting {
                    OfflinePlayPolicy::Hold
                } else {
                    OfflinePlayPolicy::AllowPlayAndQueue
                },
                tracking: LaunchTracking::OwnedProcessTree,
                enabled: true,
            })
            .unwrap();
        let mut record = config.prepare_launch_session(binding.id()).unwrap();
        if waiting {
            crate::session_sources::freeze(
                &mut config,
                &mut record,
                &mut Self::resolver_for(&root),
                &mut Guard {
                    block_at: usize::MAX,
                    root: root.clone(),
                    calls: 0,
                    edit_at: usize::MAX,
                    running: false,
                },
                &AtomicBool::new(false),
            )
            .unwrap();
            let mut records = config.game_sessions_live().unwrap();
            record.after_preplay(SessionCheck::Verified).unwrap();
            records.save(record.clone()).unwrap();
            record.launch_requested().unwrap();
            records.save(record.clone()).unwrap();
            record.game_started().unwrap();
            records.save(record.clone()).unwrap();
            record.game_tree_exited(0).unwrap();
            records.save(record.clone()).unwrap();
            config.set_game_sessions(&records).unwrap();
        }
        ConfigurationStore::open(&root)
            .unwrap()
            .save(&config, KEY, None)
            .unwrap();
        Self {
            root,
            source,
            session: record.id().into(),
        }
    }
    fn resolver(&self) -> WindowsSessionCaptureSources {
        Self::resolver_for(&self.root)
    }
    fn resolver_for(root: &Path) -> WindowsSessionCaptureSources {
        WindowsSessionCaptureSources::new(WindowsScanRequest {
            locations: WindowsLocations {
                documents: root.join("Empty/Documents"),
                roaming: root.join("Empty/Roaming"),
                local: root.join("Empty/Local"),
                home: None,
                selected: BTreeMap::new(),
                dolphin_executables: vec![],
                executables: BTreeMap::new(),
            },
            config: None,
            title_library: None,
            cemu_database: None,
        })
    }
    fn metadata(&self) -> SnapshotMetadata {
        SnapshotMetadata {
            created_at: "2026-12-03T00:00:00Z".into(),
            device: "Synthetic fixture".into(),
            app_version: "Test".into(),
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
                .starts_with("saveborne-session-capture-fixture-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}
struct Quiet {
    change: Option<PathBuf>,
}
impl CaptureQuietWait for Quiet {
    fn wait(&mut self, _: &AtomicBool) -> Result<(), SessionCaptureError> {
        if let Some(path) = &self.change {
            fs::write(path, b"simulated active writer change").unwrap();
        }
        Ok(())
    }
}
struct Guard {
    block_at: usize,
    root: PathBuf,
    calls: usize,
    edit_at: usize,
    running: bool,
}
impl OperationProcessGuard for Guard {
    fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), ProcessBlock> {
        self.calls += 1;
        if self.running || self.calls == self.block_at {
            return Err(ProcessBlock::Running { pid: 12345 });
        }
        if self.calls == self.edit_at {
            let store = ConfigurationStore::open_existing(&self.root).unwrap();
            let (mut config, revision) = store.load(KEY).unwrap().unwrap();
            config
                .set_enabled("fixture:concurrent-setting", true)
                .unwrap();
            store.save(&config, KEY, Some(&revision)).unwrap();
        }
        Ok(())
    }
}
fn capture(
    f: &Fixture,
    quiet: &mut Quiet,
    guard: &mut Guard,
) -> Result<LocalSnapshot, SessionCaptureError> {
    capture_profile_session(
        &f.root,
        KEY,
        &f.session,
        &mut f.resolver(),
        guard,
        quiet,
        f.metadata(),
        &AtomicBool::new(false),
    )
}
#[test]
fn real_snapshot_writer_ids_attach_to_post_game_sessions_after_authenticated_capture() {
    let f = Fixture::new();
    let before = fs::read(&f.source).unwrap();
    let mut guard = Guard {
        block_at: usize::MAX,
        root: f.root.clone(),
        calls: 0,
        edit_at: usize::MAX,
        running: false,
    };
    let snapshot = capture(&f, &mut Quiet { change: None }, &mut guard).unwrap();
    assert!(snapshot.id.contains('-'));
    assert!(crate::snapshot::snapshot_id_valid(&snapshot.id));
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let records = config.game_sessions().unwrap();
    let record = records.get(&f.session).unwrap();
    assert_eq!(record.phase(), GamePhase::PendingSync);
    assert_eq!(record.revision(), Some(snapshot.id.as_str()));
    let directory = f.root.join("Backups/snapshots").join(&snapshot.id);
    assert!(
        crate::inspect_target_payloads(
            &directory.join("snapshot.enc"),
            &directory.join("snapshot.enc.sha256"),
            &[b'a'; 64]
        )
        .is_ok()
    );
    assert_eq!(fs::read(&f.source).unwrap(), before);
    assert!(capture(&f, &mut Quiet { change: None }, &mut guard).is_err());
    assert_eq!(
        crate::local_snapshot_history(&f.root.join("Backups"))
            .unwrap()
            .snapshots
            .len(),
        1
    );
}
#[test]
fn changing_sources_and_running_writers_are_held_before_any_backup_commit() {
    for running in [false, true] {
        let f = Fixture::new();
        let mut guard = Guard {
            block_at: usize::MAX,
            root: f.root.clone(),
            calls: 0,
            edit_at: usize::MAX,
            running,
        };
        let mut quiet = Quiet {
            change: if running {
                None
            } else {
                Some(f.source.clone())
            },
        };
        let result = capture(&f, &mut quiet, &mut guard);
        assert!(matches!(
            result,
            Err(SessionCaptureError::Unstable)
                | Err(SessionCaptureError::Process(ProcessBlock::Running { .. }))
        ));
        assert!(!f.root.join("Backups").exists());
        let (config, _) = ConfigurationStore::open_existing(&f.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap();
        assert_eq!(
            config
                .game_sessions()
                .unwrap()
                .get(&f.session)
                .unwrap()
                .phase(),
            GamePhase::WaitingForStableSaves
        );
    }
}
#[test]
fn profile_edit_after_capture_retains_verified_snapshot_without_false_session_ack() {
    let f = Fixture::new();
    let mut guard = Guard {
        block_at: usize::MAX,
        root: f.root.clone(),
        calls: 0,
        edit_at: 4,
        running: false,
    };
    let result = capture(&f, &mut Quiet { change: None }, &mut guard);
    let id = match result {
        Err(SessionCaptureError::RetainedSnapshot {
            snapshot_id,
            cause: CaptureRetentionCause::ProfileChanged,
        }) => snapshot_id,
        _ => panic!("Expected retained snapshot with rejected profile commit"),
    };
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(&id)
            .join("snapshot.enc")
            .is_file()
    );
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(KEY)
        .unwrap()
        .unwrap();
    assert_eq!(config.enabled("fixture:concurrent-setting"), Some(true));
    assert_eq!(
        config
            .game_sessions()
            .unwrap()
            .get(&f.session)
            .unwrap()
            .phase(),
        GamePhase::WaitingForStableSaves
    );
    assert_eq!(
        fs::read(&f.source).unwrap(),
        b"synthetic post-game progress"
    );
}
#[test]
fn writer_reopening_after_snapshot_verification_retains_backup_and_holds_session() {
    let f = Fixture::new();
    let mut guard = Guard {
        root: f.root.clone(),
        calls: 0,
        edit_at: usize::MAX,
        running: false,
        block_at: 5,
    };
    assert!(matches!(
        capture(&f, &mut Quiet { change: None }, &mut guard),
        Err(SessionCaptureError::RetainedSnapshot {
            cause: CaptureRetentionCause::WritersNotVerified,
            ..
        })
    ));
    assert_eq!(
        crate::local_snapshot_history(&f.root.join("Backups"))
            .unwrap()
            .snapshots
            .len(),
        1
    );
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        config
            .game_sessions()
            .unwrap()
            .get(&f.session)
            .unwrap()
            .phase(),
        GamePhase::WaitingForStableSaves
    );
}
#[test]
fn source_policy_edits_after_launch_cannot_redirect_post_game_capture() {
    for mode in 0..3 {
        let f = Fixture::new();
        let store = ConfigurationStore::open_existing(&f.root).unwrap();
        let (mut config, revision) = store.load(KEY).unwrap().unwrap();
        if mode == 1 {
            let other = f.root.join("Saves/other.sav");
            fs::write(&other, b"another synthetic profile").unwrap();
            config
                .set_path_override("custom:fixture", Some(&other))
                .unwrap();
        } else if mode == 0 {
            config.set_enabled("custom:fixture", false).unwrap();
        } else {
            let request:WindowsScanRequest=serde_json::from_value(json!({"locations":{"documents":f.root.join("Empty/Documents"),"roaming":f.root.join("Empty/Roaming"),"local":f.root.join("Empty/Local"),"selected":{"mgba":[f.root.join("Saves")]}}})).unwrap();
            config.remember_windows_discovery_context(&request).unwrap();
        }
        store.save(&config, KEY, Some(&revision)).unwrap();
        let mut guard = Guard {
            root: f.root.clone(),
            calls: 0,
            edit_at: usize::MAX,
            running: false,
            block_at: usize::MAX,
        };
        assert!(matches!(
            capture(&f, &mut Quiet { change: None }, &mut guard),
            Err(SessionCaptureError::BindingChanged)
        ));
        assert_eq!(guard.calls, 0);
        assert!(!f.root.join("Backups").exists());
        assert_eq!(
            fs::read(&f.source).unwrap(),
            b"synthetic post-game progress"
        );
    }
}

#[test]
fn presentation_edits_during_planning_and_postgame_capture_survive_attachment() {
    struct Rename<'a> {
        root: &'a Path,
        calls: usize,
    }
    impl OperationProcessGuard for Rename<'_> {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), ProcessBlock> {
            self.calls += 1;
            let store = ConfigurationStore::open_existing(self.root).unwrap();
            let (_, revision) = store.load(KEY).unwrap().unwrap();
            let edit = crate::TargetEdit::Rename {
                id: "custom:other-game".into(),
                name: Some(format!("Other game {}", self.calls)),
            };
            assert!(crate::edit_profile_target_settings(self.root, KEY, self.root, &revision, edit).unwrap());
            Ok(())
        }
    }
    let planning = Fixture::configured(false);
    let mut guard = Rename { root: &planning.root, calls: 0 };
    for _ in 0..2 {
        crate::prepare_profile_session_sources(
            &planning.root, KEY, &planning.session, &mut planning.resolver(), &mut guard,
            &AtomicBool::new(false),
        ).unwrap();
    }
    let f = Fixture::new();
    let mut guard = Rename { root: &f.root, calls: 0 };
    let snapshot = capture_profile_session(
        &f.root, KEY, &f.session, &mut f.resolver(), &mut guard,
        &mut Quiet { change: None }, f.metadata(), &AtomicBool::new(false),
    ).unwrap();
    assert!(guard.calls >= 4);
    let config = ConfigurationStore::open_existing(&f.root).unwrap().load(KEY).unwrap().unwrap().0;
    let latest = format!("Other game {}", guard.calls);
    assert_eq!(config.target_display_name("custom:other-game"), Some(latest.as_str()));
    let records = config.game_sessions_live().unwrap();
    let record = records.get(&f.session).unwrap();
    assert_eq!(record.phase(), GamePhase::PendingSync);
    assert_eq!(record.revision(), Some(snapshot.id.as_str()));
    assert_eq!(fs::read(&f.source).unwrap(), b"synthetic post-game progress");
}
