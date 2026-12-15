use super::*;
mod lichii;

fn setup() -> (Fixture, BackupSource, WorkerBackend) {
    let (mut f, source, _) = super::setup();
    let profile = f.root.join("Profile-v6");
    std::fs::create_dir(&profile).unwrap();
    f.root = profile;
    prepare_profile_upload(&mut f, true);
    let backend = worker_backend(&f, f.drive());
    (f, source, backend)
}
struct AutoGame {
    inner: Platform,
    allow_pins: bool,
    edit_on_pin: bool,
    pins: usize,
}
impl crate::RegisteredGamePlatform for AutoGame {
    fn start(&mut self, exe: &str, args: &[String], cwd: &str) -> Result<(), ()> {
        if self.inner.source.kind == "DIR" {
            assert_eq!(
                std::fs::read(self.inner.source.path.join("nested/progress.bin")).unwrap(),
                b"remote directory B"
            );
            assert_eq!(
                std::fs::read(
                    self.inner
                        .source
                        .paired_store
                        .as_ref()
                        .unwrap()
                        .join("shared2/Pulsar/RRRating.pul")
                )
                .unwrap(),
                b"remote rating B"
            );
        } else {
            assert_eq!(
                std::fs::read(&self.inner.source.path).unwrap(),
                b"progress B from another device"
            );
        }
        if self.inner.source.kind == "DIR" {
            let store = ConfigurationStore::open_existing(&self.inner.profile).unwrap();
            let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
            let primary = &self.inner.source;
            let companion = BackupSource {
                id: format!("saveborne-companion:{}:nand", primary.id),
                name: "NAND".into(),
                emulator: primary.emulator.clone(),
                kind: "DIR".into(),
                path: primary.paired_store.clone().unwrap(),
                enabled: true,
                rating_companion: None,
                paired_store: None,
            };
            let signatures = BTreeMap::from([
                (
                    primary.id.clone(),
                    crate::legacy_content_signature(primary, &AtomicBool::new(false)).unwrap(),
                ),
                (
                    companion.id.clone(),
                    crate::legacy_content_signature(&companion, &AtomicBool::new(false)).unwrap(),
                ),
            ]);
            let group = crate::SnapshotGroup {
                kind: "wiicompiled-stores-v1".into(),
                targets: signatures.keys().cloned().collect(),
            };
            assert_eq!(
                config
                    .cloud_history(&self.inner.route)
                    .unwrap()
                    .plan_group(&group, Some(&signatures))
                    .unwrap()
                    .action,
                crate::SyncAction::Identical
            );
            self.inner.starts += 1;
            Ok(())
        } else {
            self.inner.start(exe, args, cwd)
        }
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        if self.inner.source.kind == "DIR" {
            Ok(0)
        } else {
            self.inner.wait_tree_exit()
        }
    }
    fn pin_preplay_restore(&mut self, paths: &[(std::path::PathBuf, bool)]) -> Result<(), ()> {
        if !self.allow_pins {
            return Err(());
        }
        for (path, file) in paths {
            assert!(path.starts_with(self.inner.profile.parent().unwrap()));
            if *file {
                assert!(path.is_file());
            } else {
                std::fs::create_dir_all(path).unwrap();
            }
            self.pins += 1;
        }
        if self.edit_on_pin {
            std::fs::write(&self.inner.source.path, b"local edit during download").unwrap();
        }
        Ok(())
    }
}
fn enabled(f: &Fixture, source: &BackupSource) -> String {
    let id = bind(f, source, OfflinePlayPolicy::Hold);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_launch_receive_before_play(&id, true).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    id
}
fn automatic(f: &Fixture, source: &BackupSource) -> AutoGame {
    AutoGame {
        inner: platform(f, source),
        allow_pins: true,
        edit_on_pin: false,
        pins: 0,
    }
}
fn run(
    f: &Fixture,
    source: &BackupSource,
    id: &str,
    backend: &mut WorkerBackend,
    game: &mut dyn crate::RegisteredGamePlatform,
    guard: &mut dyn crate::OperationProcessGuard,
) -> Result<crate::LaunchExecutionResult, LaunchExecutionError> {
    crate::profile_launch::run_local(
        &f.root,
        PROFILE_KEY,
        id,
        game,
        Some((
            &mut Resolver(source.clone()),
            guard,
            &AtomicBool::new(false),
        )),
        Some((backend, &metadata())),
    )
}
fn remote(f: &Fixture, source: &BackupSource, backend: &mut WorkerBackend) {
    let first = capture(f, source);
    sync(f, source, &first, backend).unwrap();
    remote_change(f, source, backend);
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
}
fn jobs(f: &Fixture) -> BTreeMap<String, Value> {
    ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .recovery_jobs()
        .unwrap()
}
#[test]
fn cloud_lifecycle_receive_after_64_restores_keeps_original_and_newest_jobs() {
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    for index in (0..64).rev() {
        config.save_recovery_job(&format!("{index:032x}"), &serde_json::json!({"status":"completed"})).unwrap();
    }
    let old = config.recovery_jobs().unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let mut game = automatic(&f, &source);
    let session = run(&f, &source, &binding, &mut backend, &mut game, &mut Closed).unwrap();
    assert_eq!(game.inner.starts, 1);
    let records = jobs(&f);
    assert_eq!(records.len(), 64);
    assert!(!records.contains_key(&format!("{:032x}", 63)));
    for index in 0..63 {
        let id = format!("{index:032x}");
        assert_eq!(records[&id], old[&id]);
    }
    let (id, job) = records.iter().find(|(_, j)| j["preplay_session"] == session.session_id).unwrap();
    assert_eq!(job["status"], "completed");
    let original = source.path.parent().unwrap().join(format!(".saveborne-restore-{id}-0/original"));
    assert_eq!(std::fs::read(original).unwrap(), b"progress A");
}

#[test]
fn cloud_lifecycle_recovery_index_never_evicts_unresolved_or_unknown_jobs() {
    let mut config = crate::SaveborneConfiguration::fresh().unwrap();
    for index in 0..64 {
        let status = ["prepared", "needs_recovery", "unknown"][index % 3];
        config.save_recovery_job(&format!("{index:032x}"), &serde_json::json!({"status":status})).unwrap();
    }
    let before = config.recovery_jobs().unwrap();
    let next = serde_json::json!({"status":"prepared"});
    assert!(config.save_recovery_job("next", &next).is_err());
    assert_eq!(config.recovery_jobs().unwrap(), before);
    let finished = format!("{:032x}", 1);
    config.save_recovery_job(&finished, &serde_json::json!({"status":"rolled_back"})).unwrap();
    config.save_recovery_job("next", &next).unwrap();
    let after = config.recovery_jobs().unwrap();
    assert_eq!(after["next"], next);
    assert!(!after.contains_key(&finished));
    assert!(before.iter().all(|(id, job)| id == &finished || after.get(id) == Some(job)));
}

#[test]
fn receive_before_play_then_postgame_sync_retains_original_and_cloud_history() {
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let old_files = backend.drive.http.files.clone();
    let mut game = automatic(&f, &source);
    let session = run(&f, &source, &binding, &mut backend, &mut game, &mut Closed).unwrap();
    assert_eq!(game.inner.starts, 1);
    assert!(game.pins >= 4);
    assert_eq!(
        phase(&f, &session.session_id),
        GamePhase::WaitingForStableSaves
    );
    let records = jobs(&f);
    assert_eq!(records.len(), 1);
    let (id, job) = records.first_key_value().unwrap();
    assert_eq!(job["status"], "completed");
    let retained = source
        .path
        .parent()
        .unwrap()
        .join(format!(".saveborne-restore-{id}-0/original"));
    assert_eq!(std::fs::read(retained).unwrap(), b"progress A");
    capture_exit(&f, &source, &session.session_id);
    assert_eq!(
        finish(&f, &source, &session.session_id, &mut backend)
            .unwrap()
            .state,
        "completed"
    );
    for (id, file) in old_files {
        assert_eq!(backend.drive.http.files[&id].bytes, file.bytes);
    }
}
#[test]
fn receive_missing_native_capability_holds_without_touching_live_save() {
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let mut game = automatic(&f, &source);
    game.allow_pins = false;
    assert!(matches!(
        run(&f, &source, &binding, &mut backend, &mut game, &mut Closed),
        Err(LaunchExecutionError::Cloud(
            CloudProfileError::RestoreRequired
        ))
    ));
    assert_eq!(game.inner.starts, 0);
    assert_eq!(std::fs::read(source.path).unwrap(), b"progress A");
    assert!(jobs(&f).is_empty());
}
#[test]
fn receive_enabled_still_holds_divergent_local_progress_without_swapping() {
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    std::fs::write(&source.path, b"divergent local progress").unwrap();
    let binding = enabled(&f, &source);
    let mut game = automatic(&f, &source);
    let files = backend.drive.http.files.len();
    assert!(matches!(
        run(&f, &source, &binding, &mut backend, &mut game, &mut Closed),
        Err(LaunchExecutionError::CloudReviewRequired)
    ));
    assert_eq!(game.inner.starts, 0);
    assert_eq!(game.pins, 0);
    assert_eq!(
        std::fs::read(source.path).unwrap(),
        b"divergent local progress"
    );
    assert_eq!(backend.drive.http.files.len(), files);
    assert!(jobs(&f).is_empty());
}
#[test]
fn receive_edit_while_staging_is_preserved_and_launch_is_held() {
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let mut game = automatic(&f, &source);
    game.edit_on_pin = true;
    assert!(matches!(
        run(&f, &source, &binding, &mut backend, &mut game, &mut Closed),
        Err(LaunchExecutionError::Cloud(CloudProfileError::LocalChanged))
    ));
    assert_eq!(game.inner.starts, 0);
    assert_eq!(
        std::fs::read(source.path).unwrap(),
        b"local edit during download"
    );
    assert!(jobs(&f).is_empty());
}
#[test]
fn receive_writer_after_first_swap_keeps_original_and_recovery_journal() {
    struct StartsWhenMoved;
    impl crate::OperationProcessGuard for StartsWhenMoved {
        fn ensure_closed(&mut self, source: &BackupSource) -> Result<(), crate::ProcessBlock> {
            if source.path.exists() {
                Ok(())
            } else {
                Err(crate::ProcessBlock::Running { pid: 4242 })
            }
        }
    }
    let (f, source, mut backend) = setup();
    remote(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let mut game = automatic(&f, &source);
    assert!(matches!(
        run(
            &f,
            &source,
            &binding,
            &mut backend,
            &mut game,
            &mut StartsWhenMoved
        ),
        Err(LaunchExecutionError::Cloud(
            CloudProfileError::RestoreRequired
        ))
    ));
    assert_eq!(game.inner.starts, 0);
    let records = jobs(&f);
    let (id, job) = records.first_key_value().unwrap();
    assert_eq!(job["status"], "needs_recovery");
    let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let (config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
    let rows=config.interrupted_restores().unwrap();
    assert_eq!(rows.len(),1);
    assert_eq!(rows[0]["job"],id.as_str());
    assert_eq!(rows[0]["count"],1);
    assert!(rows[0].get("journal").is_none() && rows[0].get("sources").is_none());
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1,revision);
    let workspace = source
        .path
        .parent()
        .unwrap()
        .join(format!(".saveborne-restore-{id}-0"));
    assert_eq!(
        std::fs::read(workspace.join("original")).unwrap(),
        b"progress A"
    );
    assert_eq!(
        std::fs::read(workspace.join("staged")).unwrap(),
        b"progress B from another device"
    );
}
#[test]
fn receive_complete_wiicompiled_save_and_nand_directories_together() {
    let (f, _, mut backend) = setup();
    let save = f.root.parent().unwrap().join("saves");
    let nand = f.root.parent().unwrap().join("nand");
    std::fs::create_dir_all(save.join("nested")).unwrap();
    std::fs::create_dir_all(nand.join("shared2/Pulsar")).unwrap();
    std::fs::write(save.join("nested/progress.bin"), b"local directory A").unwrap();
    std::fs::write(nand.join("shared2/Pulsar/RRRating.pul"), b"local rating A").unwrap();
    std::fs::write(save.join(".hidden"), b"hidden data").unwrap();
    let source = BackupSource {
        id: "dolphin:retrorewind".into(),
        name: "Synthetic WiiCompiled".into(),
        emulator: "WiiCompiled".into(),
        kind: "DIR".into(),
        path: save.clone(),
        enabled: true,
        rating_companion: None,
        paired_store: Some(nand.clone()),
    };
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_path_override(&source.id, Some(&save)).unwrap();
    config
        .set_path_override("saveborne-companion:dolphin:retrorewind:nand", Some(&nand))
        .unwrap();
    config.set_enabled(&source.id, true).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let initial = capture(&f, &source);
    sync(&f, &source, &initial, &mut backend).unwrap();
    std::fs::write(save.join("nested/progress.bin"), b"remote directory B").unwrap();
    std::fs::write(nand.join("shared2/Pulsar/RRRating.pul"), b"remote rating B").unwrap();
    let incoming = capture(&f, &source);
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        game_publication_action(&f, &incoming, &source.id),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    std::fs::write(save.join("nested/progress.bin"), b"local directory A").unwrap();
    std::fs::write(nand.join("shared2/Pulsar/RRRating.pul"), b"local rating A").unwrap();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
    let binding = enabled(&f, &source);
    let mut game = automatic(&f, &source);
    run(&f, &source, &binding, &mut backend, &mut game, &mut Closed).unwrap();
    assert_eq!(game.inner.starts, 1);
    assert_eq!(std::fs::read(save.join(".hidden")).unwrap(), b"hidden data");
    let records = jobs(&f);
    assert_eq!(
        records.first_key_value().unwrap().1["mappings"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
