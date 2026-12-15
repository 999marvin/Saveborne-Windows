use super::*;

#[test]
fn relaunch_after_google_reconnect_only_completes_the_unchanged_queued_capture() {
    for changed in [false, true] {
        let (f, source, mut backend) = setup();
        let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
        let run = play(&f, &source, &binding, &mut backend, &mut platform(&f, &source),
            &mut Resolver(source.clone())).unwrap();
        capture_exit(&f, &source, &run.session_id);
        backend.history_error = Some(DriveError::AuthenticationRequired);
        assert!(finish(&f, &source, &run.session_id, &mut backend).is_err());
        let store = ConfigurationStore::open_existing(&f.root).unwrap();
        let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
        assert_eq!(config.resume_google_uploads(f.route.account_identity(), Some(f.route.id()), revision.sequence).unwrap(), 1);
        store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
        let snapshots = f.root.join("Backups/snapshots");
        let count = || std::fs::read_dir(&snapshots).unwrap().count();
        let before = count();
        let archive = snapshots.join(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().revision().unwrap()).join("snapshot.enc");
        let bytes = std::fs::read(&archive).unwrap();
        if changed {
            std::fs::write(&source.path, b"later local progress").unwrap();
        }
        backend.history_error = None;
        let mut game = platform(&f, &source);
        play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
        assert_eq!(game.starts, 1);
        assert_eq!(count(), before + usize::from(changed));
        assert_eq!(std::fs::read(&archive).unwrap(), bytes);
        assert_eq!(phase(&f, &run.session_id), if changed { GamePhase::PendingSync } else { GamePhase::Completed });
        if !changed {
            let (current, sequence) = store.load(PROFILE_KEY).unwrap().unwrap();
            assert_eq!(crate::background_sync::view(&current, sequence.sequence).unwrap()["queued_count"], 0);
            let posts = backend.drive.http.posts;
            assert_eq!(finish(&f, &source, &run.session_id, &mut backend).unwrap().state, "completed");
            assert_eq!(backend.drive.http.posts, posts);
        }
    }
}

#[test]
fn unchanged_save_updates_stale_launch_warning_once_and_still_checks_drive() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let id = capture(&f, &source);
    assert_eq!(sync(&f, &source, &id, &mut backend).unwrap().state, "synchronized");
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let mut statuses = config.launch_status_rows().unwrap();
    statuses.insert(binding.clone(), crate::launch_settings::RecordedStatus {
        stage: 6, code: 42, sequence: revision.sequence, acknowledged: false,
    });
    config.set_launch_status_rows(&statuses).unwrap();
    let warning = store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    assert_eq!(sync(&f, &source, &id, &mut backend).unwrap().state, "synchronized");
    let (config, clean) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert!(clean.sequence > warning.sequence);
    let rows = config.launch_status_rows().unwrap();
    assert_eq!((rows[&binding].stage, rows[&binding].code), (5, 0));
    assert_eq!(sync(&f, &source, &id, &mut backend).unwrap().state, "synchronized");
    assert!(store.load(PROFILE_KEY).unwrap().unwrap().1 == clean);
    backend.history_error = Some(DriveError::AuthenticationRequired);
    assert!(matches!(sync(&f, &source, &id, &mut backend),
        Err(CloudProfileError::Drive(DriveError::AuthenticationRequired))));
    assert!(store.load(PROFILE_KEY).unwrap().unwrap().1 == clean);
}

#[test]
fn verifying_default_vault_does_not_clear_a_steam_conflict_in_another_vault() {
    let (f, source, _) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let other = config.create_cloud_route("google-drive".into(), f.route.account_identity().into(), "default-vault".into()).unwrap();
    config.select_cloud_route(other.id()).unwrap();
    let mut statuses = config.launch_status_rows().unwrap();
    statuses.insert(binding.clone(), crate::launch_settings::RecordedStatus {
        stage: 6, code: 88, sequence: revision.sequence, acknowledged: false,
    });
    config.set_launch_status_rows(&statuses).unwrap();
    crate::profile_cloud_sync::mark_verified_status(&mut config, &source.id, other.id(), revision.sequence + 1).unwrap();
    let statuses = config.launch_status_rows().unwrap();
    let held = &statuses[&binding];
    assert_eq!((held.stage, held.code, held.sequence), (6, 88, revision.sequence));
    crate::profile_cloud_sync::mark_verified_status(&mut config, &source.id, f.route.id(), revision.sequence + 2).unwrap();
    let statuses = config.launch_status_rows().unwrap();
    let done = &statuses[&binding];
    assert_eq!((done.stage, done.code, done.sequence), (5, 0, revision.sequence + 2));
    assert_eq!(config.selected_cloud_route().unwrap().unwrap().id(), other.id());
}

#[test]
fn postgame_history_retry_retains_capture_and_queue_then_completes_without_duplicate_upload(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(config,_)=store.load(PROFILE_KEY).unwrap().unwrap();let capture=config.game_sessions_live().unwrap().get(&run.session_id).unwrap().revision().unwrap().to_owned();
    let encrypted=f.root.join("Backups/snapshots").join(&capture).join("snapshot.enc");let bytes=std::fs::read(&encrypted).unwrap();let posts=backend.drive.http.posts;
    for error in [DriveError::HistoryChanged, DriveError::StorageFull, DriveError::Unavailable] {
        backend.history_error=Some(error);
        assert!(matches!(finish(&f,&source,&run.session_id,&mut backend),Err(CloudProfileError::Drive(actual)) if actual==error));
        assert_eq!(phase(&f,&run.session_id),GamePhase::PendingSync);
    }
    let(config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(crate::background_sync::view(&config,revision.sequence).unwrap()["queued_targets"],json!([source.id.clone()]));
    assert_eq!(backend.drive.http.posts,posts);assert_eq!(std::fs::read(&encrypted).unwrap(),bytes);
    backend.history_error=None;assert_eq!(finish(&f,&source,&run.session_id,&mut backend).unwrap().state,"completed");
    let(config,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().revision(),Some(capture.as_str()));assert_eq!(std::fs::read(&encrypted).unwrap(),bytes);
    let posts=backend.drive.http.posts;assert_eq!(finish(&f,&source,&run.session_id,&mut backend).unwrap().state,"completed");assert_eq!(backend.drive.http.posts,posts);
    assert_eq!(std::fs::read(&source.path).unwrap(),b"progress after the owned game tree exits");
}

#[test]
fn postgame_history_retry_does_not_retry_authentication_rollback_or_invalid_history(){
    for error in [DriveError::AuthenticationRequired,DriveError::PermissionDenied,DriveError::VerificationFailed,DriveError::History(crate::CloudHistoryError::Authentication),DriveError::History(crate::CloudHistoryError::RollbackDetected),DriveError::History(crate::CloudHistoryError::MissingParents),DriveError::History(crate::CloudHistoryError::InvalidHistory)]{
        let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);let posts=backend.drive.http.posts;
        let login=matches!(&error,DriveError::AuthenticationRequired);
        backend.history_error=Some(error);assert!(finish(&f,&source,&run.session_id,&mut backend).is_err());assert_eq!(phase(&f,&run.session_id),GamePhase::ReviewRequired);assert_eq!(backend.drive.http.posts,posts);
        let store=ConfigurationStore::open_existing(&f.root).unwrap();
        let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
        assert_eq!(crate::background_sync::view(&config,revision.sequence).unwrap()["queued_count"],0);
        config.select_sync_destination(Some(crate::SyncDestination::Cloud{route_id:f.route.id().to_owned()})).unwrap();
        assert_eq!(config.resume_google_uploads("wrong_account", None, revision.sequence).unwrap(),0);
        if login {
            let (mut later,_)=store.load(PROFILE_KEY).unwrap().unwrap();
            later.select_sync_destination(config.selected_sync_destination().unwrap()).unwrap();
            later.prepare_launch_session(&binding).unwrap();
            assert_eq!(later.resume_google_uploads(f.route.account_identity(), None, revision.sequence).unwrap(),0);
        }
        let other = config.create_cloud_route("google-drive".into(), f.route.account_identity().into(), "other-vault".into()).unwrap();
        config.select_cloud_route(other.id()).unwrap();
        let mut statuses = config.launch_status_rows().unwrap();
        statuses.insert(binding.clone(), crate::launch_settings::RecordedStatus {
            stage: 6, code: 88, sequence: revision.sequence, acknowledged: false,
        });
        config.set_launch_status_rows(&statuses).unwrap();
        assert_eq!(config.resume_google_uploads(f.route.account_identity(), None, revision.sequence).unwrap(), 0);
        assert_eq!(config.resume_google_uploads(f.route.account_identity(), Some(f.route.id()), revision.sequence).unwrap(),usize::from(login));
        assert_eq!(config.selected_cloud_route().unwrap().unwrap().id(), other.id());
        assert_eq!(config.launch_status_rows().unwrap()[&binding].code, 88);
        assert_eq!(config.resume_google_uploads(f.route.account_identity(), None, revision.sequence).unwrap(),0);
        if login {
            assert_eq!(crate::background_sync::view(&config,revision.sequence).unwrap()["queued_targets"],json!([source.id.clone()]));
            store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
            backend.history_error=None;
            assert_eq!(finish(&f,&source,&run.session_id,&mut backend).unwrap().state,"completed");
            let posted=backend.drive.http.posts;
            assert!(posted>posts);
            assert_eq!(finish(&f,&source,&run.session_id,&mut backend).unwrap().state,"completed");
            assert_eq!(backend.drive.http.posts,posted);
        }
    }
}

#[test]
fn postgame_history_retry_never_turns_unverified_preplay_into_offline_permission(){
    for policy in [OfflinePlayPolicy::Hold,OfflinePlayPolicy::AllowPlayAndQueue]{
        let(f,source,mut backend)=setup();let binding=bind(&f,&source,policy);backend.history_error=Some(DriveError::HistoryChanged);let mut game=platform(&f,&source);
        assert!(matches!(play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone())),Err(LaunchExecutionError::Cloud(CloudProfileError::Drive(DriveError::HistoryChanged)))));
        assert_eq!(game.starts,0);assert_eq!(backend.drive.http.posts,0);assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");
    }
}

#[test]
fn postgame_history_retry_rechecks_changed_local_save_before_any_publication(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    backend.history_error=Some(DriveError::HistoryChanged);assert!(finish(&f,&source,&run.session_id,&mut backend).is_err());backend.history_error=None;
    std::fs::write(&source.path,b"newer local progress outside this capture").unwrap();let posts=backend.drive.http.posts;
    assert!(finish(&f,&source,&run.session_id,&mut backend).is_err());assert_ne!(phase(&f,&run.session_id),GamePhase::Completed);assert_eq!(backend.drive.http.posts,posts);assert_eq!(std::fs::read(&source.path).unwrap(),b"newer local progress outside this capture");
}
