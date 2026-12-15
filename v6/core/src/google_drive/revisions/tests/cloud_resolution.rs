use super::sync::{Closed, IdleRestore, capture};
use super::*;
fn history(f: &Fixture) -> crate::CloudHistory {
    ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .cloud_history(f.route.id())
        .unwrap()
}
fn refresh(f: &Fixture, backend: &mut WorkerBackend) {
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        CloudProfileAction::RefreshHistory {
            route_id: f.route.id().into(),
        },
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
    .unwrap();
}
fn heads(f: &Fixture, source: &BackupSource) -> BTreeMap<String, BTreeSet<String>> {
    history(f)
        .versions_for_review(&source.id, 0, None)
        .unwrap()
        .expected_heads
}
fn prepare() -> (Fixture, BackupSource, WorkerBackend, String, String) {
    let (f, source, mut backend) = sync::idle_setup();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
    let first = capture(&f, &source);
    sync::sync(&f, &source, &first, &mut backend).unwrap();
    let original = history(&f)
        .target_heads(&source.id)
        .into_iter()
        .next()
        .unwrap();
    sync::remote_change(&f, &source, &mut backend);
    refresh(&f, &mut backend);
    std::fs::write(&source.path, b"local C worth retaining").unwrap();
    let local = capture(&f, &source);
    (f, source, backend, local, original)
}
fn resolve(
    f: &Fixture,
    source: &BackupSource,
    backend: &mut WorkerBackend,
    local: &str,
    chosen: String,
    expected: BTreeMap<String, BTreeSet<String>>,
    cancel: &AtomicBool,
    events: &mut dyn FnMut(crate::CloudProfileEvent),
    guard: &mut dyn crate::OperationProcessGuard,
) -> Result<crate::profile_cloud_sync::GameSyncResult, CloudProfileError> {
    crate::profile_cloud_sync::resolve_cloud(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        local,
        source.clone(),
        chosen,
        expected,
        cancel,
        events,
        guard,
        backend,
        &mut IdleRestore,
    )
}
#[test]
fn explicit_cloud_choice_can_select_older_revision_and_retains_all_copies() {
    let (f, source, mut backend, local, original) = prepare();
    let expected = heads(&f, &source);
    let parents = expected[&source.id].clone();
    let old = backend.drive.http.files.keys().cloned().collect::<Vec<_>>();
    let key_context = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .backup_key_context()
        .unwrap();
    assert_eq!(
        resolve(
            &f,
            &source,
            &mut backend,
            &local,
            original,
            expected,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut Closed
        )
        .unwrap()
        .state,
        "synchronized"
    );
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
    let current = history(&f);
    assert_eq!(current.target_heads(&source.id).len(), 1);
    assert_eq!(
        current
            .download_candidate(&source.id)
            .unwrap()
            .unwrap()
            .parents(),
        &parents
    );
    assert!(
        old.iter()
            .all(|id| backend.drive.http.files.contains_key(id))
    );
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
    assert_eq!(
        ConfigurationStore::open_existing(&f.root)
            .unwrap()
            .load(PROFILE_KEY)
            .unwrap()
            .unwrap()
            .0
            .backup_key_context()
            .unwrap(),
        key_context
    );
}
#[test]
fn explicit_cloud_choice_stale_heads_never_restores_or_uploads() {
    let (f, source, mut backend, local, original) = prepare();
    let stale = heads(&f, &source);
    local_resolution::fork(&f, &source, stale[&source.id].clone(), '3', &mut backend);
    let posts = backend.drive.http.posts;
    assert!(matches!(
        resolve(
            &f,
            &source,
            &mut backend,
            &local,
            original,
            stale,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut Closed
        ),
        Err(CloudProfileError::Conflict)
    ));
    assert_eq!(backend.download_calls, 0);
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"local C worth retaining"
    );
}
#[test]
fn explicit_cloud_choice_refuses_edit_during_download() {
    let (f, source, mut backend, local, original) = prepare();
    let expected = heads(&f, &source);
    let posts = backend.drive.http.posts;
    let path = source.path.clone();
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        original,
        expected,
        &AtomicBool::new(false),
        &mut |event| {
            if event
                == crate::CloudProfileEvent::Phase(crate::CloudProfilePhase::DownloadingSnapshot)
            {
                std::fs::write(&path, b"edit during download").unwrap();
            }
        },
        &mut Closed,
    );
    assert!(matches!(result, Err(CloudProfileError::LocalChanged)));
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"edit during download"
    );
    assert_eq!(backend.drive.http.posts, posts);
}
#[test]
fn explicit_cloud_choice_running_writer_never_reaches_download() {
    struct Running;
    impl crate::OperationProcessGuard for Running {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
            Err(crate::ProcessBlock::Running { pid: 42 })
        }
    }
    let (f, source, mut backend, local, original) = prepare();
    let expected = heads(&f, &source);
    assert!(matches!(
        resolve(
            &f,
            &source,
            &mut backend,
            &local,
            original,
            expected,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut Running
        ),
        Err(CloudProfileError::Process(_))
    ));
    assert_eq!(backend.download_calls, 0);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"local C worth retaining"
    );
}
#[test]
fn explicit_cloud_choice_cancelled_download_leaves_live_save_intact() {
    let (f, source, mut backend, local, original) = prepare();
    let expected = heads(&f, &source);
    let cancel = AtomicBool::new(false);
    let posts = backend.drive.http.posts;
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        original,
        expected,
        &cancel,
        &mut |event| {
            if event
                == crate::CloudProfileEvent::Phase(crate::CloudProfilePhase::DownloadingSnapshot)
            {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        },
        &mut Closed,
    );
    assert!(matches!(result, Err(CloudProfileError::Cancelled)));
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"local C worth retaining"
    );
    assert_eq!(backend.drive.http.posts, posts);
}
#[test]
fn explicit_cloud_choice_reports_installed_save_when_publication_is_cancelled() {
    let (f, source, mut backend, local, original) = prepare();
    let expected = heads(&f, &source);
    let cancel = AtomicBool::new(false);
    let posts = backend.drive.http.posts;
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        original,
        expected.clone(),
        &cancel,
        &mut |event| {
            if event == crate::CloudProfileEvent::Phase(crate::CloudProfilePhase::Publishing) {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        },
        &mut Closed,
    )
    .unwrap();
    assert_eq!(result.state, "restored_pending_cloud");
    assert_eq!(result.pending_status, Some(48));
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(heads(&f, &source), expected);
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
#[test]
fn explicit_cloud_choice_reports_uncertain_restore_without_claiming_no_changes() {
    struct AfterRename(PathBuf);
    impl crate::OperationProcessGuard for AfterRename {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
            if !self.0.exists() {
                Err(crate::ProcessBlock::Running { pid: 42 })
            } else {
                Ok(())
            }
        }
    }
    let (f, source, mut backend, local, _) = prepare();
    let expected = heads(&f, &source);
    let chosen = expected[&source.id].iter().next().unwrap().clone();
    let posts = backend.drive.http.posts;
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        chosen,
        expected,
        &AtomicBool::new(false),
        &mut |_| {},
        &mut AfterRename(source.path.clone()),
    )
    .unwrap();
    assert_eq!(result.state, "restore_needs_recovery");
    assert_eq!(result.pending_status, Some(111));
    assert_eq!(backend.drive.http.posts, posts);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert!(
        config
            .recovery_jobs()
            .unwrap()
            .values()
            .any(|job| job["status"] == "needs_recovery")
    );
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
#[test]
fn explicit_cloud_choice_restores_and_reconciles_complete_wiicompiled_fork() {
    let (f, original, mut backend) = sync::idle_setup();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
    let live = original.path.parent().unwrap();
    let save = live.join("complete-save");
    let nand = live.join("complete-nand");
    std::fs::create_dir(&save).unwrap();
    std::fs::create_dir(&nand).unwrap();
    std::fs::write(save.join("rksys.dat"), b"profile A").unwrap();
    std::fs::create_dir(nand.join("nested")).unwrap();
    std::fs::write(nand.join("nested/RRRating.pul"), b"VR A").unwrap();
    let source = BackupSource {
        id: "dolphin:retrorewind".into(),
        name: "Synthetic Rewind".into(),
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
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let first = capture(&f, &source);
    sync::sync(&f, &source, &first, &mut backend).unwrap();
    let base = history(&f).target_heads(&source.id);
    std::fs::write(nand.join("nested/RRRating.pul"), b"chosen VR 2").unwrap();
    local_resolution::fork(&f, &source, base.clone(), '2', &mut backend);
    refresh(&f, &mut backend);
    let chosen = history(&f)
        .target_heads(&source.id)
        .into_iter()
        .next()
        .unwrap();
    std::fs::write(save.join("rksys.dat"), b"other profile 3").unwrap();
    std::fs::write(nand.join("nested/RRRating.pul"), b"other VR 3").unwrap();
    local_resolution::fork(&f, &source, base, '3', &mut backend);
    refresh(&f, &mut backend);
    let expected = heads(&f, &source);
    assert_eq!(expected.len(), 2);
    assert!(expected.values().all(|ids| ids.len() == 2));
    let parents = expected[&source.id].clone();
    let old = backend.drive.http.files.keys().cloned().collect::<Vec<_>>();
    std::fs::write(save.join("rksys.dat"), b"local profile C").unwrap();
    std::fs::write(nand.join("nested/RRRating.pul"), b"local VR C").unwrap();
    let local = capture(&f, &source);
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        chosen,
        expected,
        &AtomicBool::new(false),
        &mut |_| {},
        &mut Closed,
    )
    .unwrap();
    assert_eq!(result.state, "synchronized");
    assert_eq!(std::fs::read(save.join("rksys.dat")).unwrap(), b"profile A");
    assert_eq!(
        std::fs::read(nand.join("nested/RRRating.pul")).unwrap(),
        b"chosen VR 2"
    );
    let current = history(&f);
    assert_eq!(current.target_heads(&source.id).len(), 1);
    assert_eq!(
        current.target_heads(&source.id),
        current.target_heads("saveborne-companion:dolphin:retrorewind:nand")
    );
    assert_eq!(
        current
            .download_candidate(&source.id)
            .unwrap()
            .unwrap()
            .parents(),
        &parents
    );
    assert!(
        old.iter()
            .all(|id| backend.drive.http.files.contains_key(id))
    );
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
fn interrupted(f: &Fixture, source: &BackupSource, local: &str, pending: bool) -> (String, String) {
    let exe = f.root.join("synthetic-game.exe");
    std::fs::write(&exe, b"synthetic command, never run").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let binding = config
        .register_launch_binding(crate::LaunchBindingSpec {
            name: "Synthetic launch".into(),
            executable: exe.to_string_lossy().into(),
            arguments: vec![],
            working_directory: f.root.to_string_lossy().into(),
            targets: vec![source.id.clone()],
            destination: Some(crate::SyncDestination::Cloud {
                route_id: f.route.id().into(),
            }),
            offline_policy: crate::OfflinePlayPolicy::Hold,
            tracking: crate::LaunchTracking::OwnedProcessTree,
            enabled: true,
        })
        .unwrap();
    let binding = binding.id().to_owned();
    let mut record = config.prepare_launch_session(&binding).unwrap();
    struct One(BackupSource);
    impl crate::SessionCaptureSources for One {
        fn resolve(
            &mut self,
            _: &crate::SaveborneConfiguration,
            _: &[String],
            _: &AtomicBool,
        ) -> Result<Vec<BackupSource>, crate::SessionCaptureError> {
            Ok(vec![self.0.clone()])
        }
    }
    crate::session_sources::freeze(
        &mut config,
        &mut record,
        &mut One(source.clone()),
        &mut Closed,
        &AtomicBool::new(false),
    )
    .unwrap();
    record.after_preplay(crate::SessionCheck::Verified).unwrap();
    crate::profile_launch::store_record(&mut config, &record).unwrap();
    record.launch_requested().unwrap();
    crate::profile_launch::store_record(&mut config, &record).unwrap();
    if pending {
        record.game_started().unwrap();
        crate::profile_launch::store_record(&mut config, &record).unwrap();
        record.game_tree_exited(0).unwrap();
        crate::profile_launch::store_record(&mut config, &record).unwrap();
        let snapshot = serde_json::from_slice(
            &std::fs::read(
                f.root
                    .join("Backups/snapshots")
                    .join(local)
                    .join("record.json"),
            )
            .unwrap(),
        )
        .unwrap();
        record.snapshot_ready(&snapshot).unwrap();
        crate::profile_launch::store_record(&mut config, &record).unwrap();
    }
    config
        .set_launch_status_rows(&BTreeMap::from([(
            binding.clone(),
            crate::launch_settings::RecordedStatus {
                stage: 6,
                code: 82,
                sequence: revision.sequence + 1,
                acknowledged: false,
            },
        )]))
        .unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    (binding, record.id().into())
}
#[test]
fn explicit_cloud_choice_retains_orphaned_launch_before_restoring() {
    let (f, source, mut backend, local, original) = prepare();
    let (binding, session) = interrupted(&f, &source, &local, false);
    let expected = heads(&f, &source);
    let result = resolve(
        &f,
        &source,
        &mut backend,
        &local,
        original,
        expected,
        &AtomicBool::new(false),
        &mut |_| {},
        &mut Closed,
    )
    .unwrap();
    assert_eq!(result.state, "synchronized");
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        config
            .game_sessions_live()
            .unwrap()
            .get(&session)
            .unwrap()
            .phase(),
        crate::GamePhase::ReviewRequired
    );
    let states = crate::launch_settings::status_rows(&config).unwrap();
    assert_eq!(states[&binding].stage, 5);
    assert_eq!(states[&binding].code, 0);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
}
#[test]
fn explicit_cloud_choice_retains_superseded_pending_capture() {
    let (f, source, mut backend, local, original) = prepare();
    let (_, session) = interrupted(&f, &source, &local, true);
    let expected = heads(&f, &source);
    assert_eq!(
        resolve(
            &f,
            &source,
            &mut backend,
            &local,
            original,
            expected,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut Closed
        )
        .unwrap()
        .state,
        "synchronized"
    );
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    let records = config.game_sessions_live().unwrap();
    let retained = records.get(&session).unwrap();
    assert_eq!(retained.phase(), crate::GamePhase::ReviewRequired);
    assert_eq!(retained.revision(), Some(local.as_str()));
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
fn receive(
    f: &Fixture,
    source: &BackupSource,
    local: &str,
    backend: &mut WorkerBackend,
    guard: &mut dyn crate::OperationProcessGuard,
) -> crate::profile_cloud_sync::GameSyncResult {
    crate::profile_cloud_sync::synchronize_automatic(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        local,
        source.clone(),
        &AtomicBool::new(false),
        &mut |_| {},
        guard,
        backend,
        Some(&mut IdleRestore),
    )
    .unwrap()
}
#[test]
fn automatic_receive_reports_installed_content_when_post_commit_writer_appears() {
    struct AfterCommit(PathBuf);
    impl crate::OperationProcessGuard for AfterCommit {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
            let (config, _) = ConfigurationStore::open_existing(&self.0)
                .unwrap()
                .load(PROFILE_KEY)
                .unwrap()
                .unwrap();
            if config
                .recovery_jobs()
                .unwrap()
                .values()
                .any(|job| job["status"] == "completed")
            {
                Err(crate::ProcessBlock::Running { pid: 42 })
            } else {
                Ok(())
            }
        }
    }
    let (f, source, mut backend, _, _) = prepare();
    std::fs::write(&source.path, b"progress A").unwrap();
    let local = capture(&f, &source);
    let baseline = serde_json::to_value(history(&f)).unwrap()["baselines"].clone();
    let result = receive(
        &f,
        &source,
        &local,
        &mut backend,
        &mut AfterCommit(f.root.clone()),
    );
    assert_eq!(result.state, "restored_pending_cloud");
    assert_eq!(result.pending_status, Some(11));
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"progress B from another device"
    );
    assert_eq!(
        serde_json::to_value(history(&f)).unwrap()["baselines"],
        baseline
    );
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
#[test]
fn automatic_receive_reports_recovery_when_swap_cannot_finish() {
    struct AfterRename(PathBuf);
    impl crate::OperationProcessGuard for AfterRename {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
            if self.0.exists() {
                Ok(())
            } else {
                Err(crate::ProcessBlock::Running { pid: 42 })
            }
        }
    }
    let (f, source, mut backend, _, _) = prepare();
    std::fs::write(&source.path, b"progress A").unwrap();
    let local = capture(&f, &source);
    let result = receive(
        &f,
        &source,
        &local,
        &mut backend,
        &mut AfterRename(source.path.clone()),
    );
    assert_eq!(result.state, "restore_needs_recovery");
    assert_eq!(result.pending_status, Some(111));
    assert!(
        f.root
            .join("Backups/snapshots")
            .join(local)
            .join("snapshot.enc")
            .is_file()
    );
}
#[test]
fn automatic_receive_clears_previous_error_only_after_verification() {
    let (f, source, mut backend, _, _) = prepare();
    let state = launch_settings::read(&f, &source.id);
    crate::launch_settings::edit(
        &f.root,
        PROFILE_KEY,
        launch_settings::request(&f, &source.id, &state),
        65536,
    )
    .unwrap();
    let state = launch_settings::read(&f, &source.id);
    let binding = state["binding"]["id"].as_str().unwrap().to_owned();
    crate::launch_settings::edit(
        &f.root,
        PROFILE_KEY,
        crate::launch_settings::Request::RecordStatus {
            binding_id: binding.clone(),
            stage: 6,
            code: 82,
        },
        65536,
    )
    .unwrap();
    std::fs::write(&source.path, b"progress A").unwrap();
    let local = capture(&f, &source);
    let posts = backend.drive.http.posts;
    assert_eq!(
        receive(&f, &source, &local, &mut backend, &mut Closed).state,
        "synchronized"
    );
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    let statuses = crate::launch_settings::status_rows(&config).unwrap();
    assert_eq!(statuses[&binding].stage, 5);
    assert_eq!(statuses[&binding].code, 0);
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"progress B from another device"
    );
}

#[test]
fn explicit_local_choice_only_retires_superseded_upload_after_verification() {
    let (f, source, mut backend, old, _) = prepare();
    let (_, id) = interrupted(&f, &source, &old, true);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let read = || store.load(PROFILE_KEY).unwrap().unwrap().0;
    let original = read().game_sessions_live().unwrap().get(&id).unwrap().clone();
    let backup = f.root.join("Backups/snapshots").join(&old).join("snapshot.enc");
    let bytes = std::fs::read(&backup).unwrap();
    let expected = heads(&f, &source);
    std::fs::write(&source.path, b"latest local progress").unwrap();
    let chosen = capture(&f, &source);
    let mut choose = |snapshot: &str| crate::profile_cloud_sync::resolve_local(
        &f.root, PROFILE_KEY, f.route.id(), snapshot, source.clone(), expected.clone(),
        &AtomicBool::new(false), &mut |_| {}, &mut Closed, &mut backend,
    );
    assert!(choose(&old).is_err());
    assert!(read().game_sessions_live().unwrap().get(&id) == Some(&original));
    assert_eq!(choose(&chosen).unwrap().state, "synchronized");
    let config = read();
    let sessions = config.game_sessions_live().unwrap();
    let retained = sessions.get(&id).unwrap();
    assert_eq!(retained.phase(), crate::GamePhase::ReviewRequired);
    assert_eq!(retained.revision(), Some(old.as_str()));
    assert_eq!(retained.runtime_source_fingerprint(), original.runtime_source_fingerprint());
    assert!(config.frozen_session_sources(&id).unwrap().is_some());
    assert_eq!(std::fs::read(backup).unwrap(), bytes);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"latest local progress");
    assert_eq!(crate::background_sync::view(&config, 0).unwrap()["queued_count"], 0);
}
