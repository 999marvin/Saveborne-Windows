use super::sync::{Closed, capture, remote_change, setup, sync};
use super::*;
#[cfg(feature="experimental-restore")]
mod automatic;
mod interrupted;
mod contention;
mod history_retry;
use crate::{
    CaptureQuietWait, GamePhase, LaunchExecutionError, OfflinePlayPolicy, SessionCaptureError,
    SessionCaptureSources,
};
struct Resolver(BackupSource);
impl SessionCaptureSources for Resolver {
    fn resolve(
        &mut self,
        _: &SaveborneConfiguration,
        ids: &[String],
        _: &AtomicBool,
    ) -> Result<Vec<BackupSource>, SessionCaptureError> {
        assert_eq!(ids, &[self.0.id.clone()]);
        Ok(vec![self.0.clone()])
    }
}
struct Quiet;
#[test]
fn cloud_lifecycle_source_policy_change_during_upload_is_still_held() {
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    let mut changed=false;
    let result=crate::profile_cloud_launch::finish_session(&f.root,PROFILE_KEY,&run.session_id,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false),&mut backend,&mut |event|{
        if !changed && matches!(event,crate::CloudProfileEvent::Transfer(p) if p.phase==TransferPhase::Uploading && p.total>0 && p.bytes>0){
            let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
            config.set_enabled(&source.id,false).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();changed=true;
        }
    });
    assert!(changed && result.is_err());
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(config.enabled(&source.id),Some(false));
    assert_ne!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Completed);
    let signature=crate::legacy_content_signature(&source,&AtomicBool::new(false)).unwrap();
    assert_ne!(config.cloud_history(f.route.id()).unwrap().plan(&source.id,Some(&signature)).unwrap().action,SyncAction::Identical);
}
#[test]
fn cloud_lifecycle_rename_other_game_during_upload_keeps_sync_and_presentation() {
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();
    capture_exit(&f,&source,&run.session_id);
    let mut renamed=false;
    let result=crate::profile_cloud_launch::finish_session(&f.root,PROFILE_KEY,&run.session_id,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false),&mut backend,&mut |event|{
        if !renamed && matches!(event,crate::CloudProfileEvent::Transfer(p) if p.phase==TransferPhase::Uploading && p.total>0 && p.bytes>0){
            let store=ConfigurationStore::open_existing(&f.root).unwrap();let(config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
            assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Syncing);
            let policy=config.source_policy_fingerprint().unwrap();
            crate::edit_profile_target_settings(&f.root,PROFILE_KEY,&f.root,&revision,crate::TargetEdit::Rename{id:"mgba:other-game".into(),name:Some("Other game renamed during upload".into())}).unwrap();
            assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().0.source_policy_fingerprint().unwrap(),policy);
            renamed=true;
        }
    }).unwrap();
    assert!(renamed);assert_eq!(result.state,"completed");
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(config.target_display_name("mgba:other-game"),Some("Other game renamed during upload"));
    assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Completed);
}
#[test]
fn cloud_lifecycle_artwork_key_change_during_upload_keeps_verified_sync(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(original,_)=store.load(PROFILE_KEY).unwrap().unwrap();let vault=original.backup_key_context().unwrap();let policy=original.source_policy_fingerprint().unwrap();
    let mut changed=false;let fake_key="0123456789abcdef0123456789abcdef";
    let result=crate::profile_cloud_launch::finish_session(&f.root,PROFILE_KEY,&run.session_id,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false),&mut backend,&mut |event|{
        if !changed && matches!(event,crate::CloudProfileEvent::Transfer(p) if p.phase==TransferPhase::Uploading && p.total>0 && p.bytes>0){
            let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();config.set_artwork_api_key(fake_key).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();changed=true;
        }
    });
    assert!(changed,"fixture must edit artwork settings during actual encrypted upload");let result=result.expect("artwork settings must not interrupt save upload");assert_eq!(result.state,"completed");
    let(config,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(config.artwork_api_key(),Some(fake_key));assert_eq!(config.backup_key_context().unwrap(),vault);assert_eq!(config.source_policy_fingerprint().unwrap(),policy);assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Completed);
    let signature=crate::legacy_content_signature(&source,&AtomicBool::new(false)).unwrap();assert_eq!(config.cloud_history(f.route.id()).unwrap().plan(&source.id,Some(&signature)).unwrap().action,SyncAction::Identical);
}
#[test]
fn cloud_lifecycle_notifications_change_during_upload_keeps_verified_sync(){
    let(f,source,mut backend)=setup();let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();config.set_background_policy(&crate::background_sync::BackgroundPolicy{enabled:true,notifications:true,allow_metered:false}).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
    let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    let(original,_)=store.load(PROFILE_KEY).unwrap().unwrap();let vault=original.backup_key_context().unwrap();let source_policy=original.source_policy_fingerprint().unwrap();let mut changed=false;
    let result=crate::profile_cloud_launch::finish_session(&f.root,PROFILE_KEY,&run.session_id,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false),&mut backend,&mut |event|{
        if !changed && matches!(event,crate::CloudProfileEvent::Transfer(p) if p.phase==TransferPhase::Uploading && p.total>0 && p.bytes>0){
            let(config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Syncing);
            let mut policy=config.background_policy().unwrap();policy.notifications=false;
            crate::launch_settings::edit(&f.root,PROFILE_KEY,crate::launch_settings::Request::BackgroundSave{expected_policy:None,expected_sequence:revision.sequence,policy},65536).unwrap();changed=true;
        }
    });
    assert!(changed,"fixture must edit notification preferences during encrypted upload");let result=result.expect("notification preferences must not interrupt save upload");assert_eq!(result.state,"completed");
    let(config,_)=store.load(PROFILE_KEY).unwrap().unwrap();let policy=config.background_policy().unwrap();assert!(!policy.notifications && policy.enabled && !policy.allow_metered);
    assert_eq!(config.backup_key_context().unwrap(),vault);assert_eq!(config.source_policy_fingerprint().unwrap(),source_policy);assert_eq!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::Completed);
    let signature=crate::legacy_content_signature(&source,&AtomicBool::new(false)).unwrap();assert_eq!(config.cloud_history(f.route.id()).unwrap().plan(&source.id,Some(&signature)).unwrap().action,SyncAction::Identical);
}
impl CaptureQuietWait for Quiet {
    fn wait(&mut self, _: &AtomicBool) -> Result<(), SessionCaptureError> {
        Ok(())
    }
}
struct Platform {
    transfer_observed:bool,
    edit_settings: bool,
    profile: PathBuf,
    route: String,
    source: BackupSource,
    starts: usize,
    exit: i32,
    require_cloud: bool,
}
impl crate::RegisteredGamePlatform for Platform {
    fn cloud_progress(&mut self,event:crate::CloudProfileEvent){if matches!(event,crate::CloudProfileEvent::Transfer(p) if p.total>0 && p.bytes>0){self.transfer_observed=true;}}
    fn start(&mut self, _: &str, _: &[String], _: &str) -> Result<(), ()> {
        if self.require_cloud {
            let (config, _) = ConfigurationStore::open_existing(&self.profile)
                .unwrap()
                .load(PROFILE_KEY)
                .unwrap()
                .unwrap();
            let signature =
                crate::legacy_content_signature(&self.source, &AtomicBool::new(false)).unwrap();
            assert_eq!(
                config
                    .cloud_history(&self.route)
                    .unwrap()
                    .plan(&self.source.id, Some(&signature))
                    .unwrap()
                    .action,
                SyncAction::Identical
            );
        }
        self.starts += 1;
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        if self.edit_settings {
            let store = ConfigurationStore::open_existing(&self.profile).unwrap();
            let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
            config.set_artwork_crop(&self.source.id, 0.2, 0.7).unwrap();
            store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
        }
        std::fs::write(
            &self.source.path,
            b"progress after the owned game tree exits",
        )
        .unwrap();
        Ok(self.exit)
    }
}
fn metadata() -> SnapshotMetadata {
    SnapshotMetadata {
        created_at: "2026-12-05T00:00:00Z".into(),
        device: "Synthetic PC".into(),
        app_version: "Test".into(),
    }
}
fn bind(f: &Fixture, source: &BackupSource, policy: OfflinePlayPolicy) -> String {
    let exe = f.root.join("synthetic-game.exe");
    std::fs::write(&exe, b"synthetic executable fixture").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let binding = config
        .register_launch_binding(crate::LaunchBindingSpec {
            name: "Synthetic game".into(),
            executable: exe.to_str().unwrap().into(),
            arguments: vec!["synthetic private argument".into()],
            working_directory: f.root.to_str().unwrap().into(),
            targets: vec![source.id.clone()],
            destination: Some(crate::SyncDestination::Cloud {
                route_id: f.route.id().into(),
            }),
            offline_policy: policy,
            tracking: crate::LaunchTracking::OwnedProcessTree,
            enabled: true,
        })
        .unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    binding.id().into()
}
fn play(
    f: &Fixture,
    _source: &BackupSource,
    binding: &str,
    backend: &mut WorkerBackend,
    platform: &mut Platform,
    resolver: &mut dyn SessionCaptureSources,
) -> Result<crate::LaunchExecutionResult, LaunchExecutionError> {
    crate::profile_launch::run_local(
        &f.root,
        PROFILE_KEY,
        binding,
        platform,
        Some((resolver, &mut Closed, &AtomicBool::new(false))),
        Some((backend, &metadata())),
    )
}
fn capture_exit(f: &Fixture, source: &BackupSource, session: &str) {
    crate::capture_profile_session(
        &f.root,
        PROFILE_KEY,
        session,
        &mut Resolver(source.clone()),
        &mut Closed,
        &mut Quiet,
        metadata(),
        &AtomicBool::new(false),
    )
    .unwrap();
}
fn finish(
    f: &Fixture,
    source: &BackupSource,
    session: &str,
    backend: &mut WorkerBackend,
) -> Result<crate::profile_cloud_launch::FinishedSession, CloudProfileError> {
    crate::profile_cloud_launch::finish_session(
        &f.root,
        PROFILE_KEY,
        session,
        &mut Resolver(source.clone()),
        &mut Closed,
        &AtomicBool::new(false),
        backend,
        &mut |_| {},
    )
}
fn platform(f: &Fixture, source: &BackupSource) -> Platform {
    Platform {
        transfer_observed:false,
        edit_settings: false,
        profile: f.root.clone(),
        route: f.route.id().into(),
        source: source.clone(),
        starts: 0,
        exit: 0,
        require_cloud: true,
    }
}
#[test]
fn cloud_lifecycle_unrelated_profile_edits_during_play_survive_session_completion() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    game.edit_settings = true;
    let run = play(
        &f,
        &source,
        &binding,
        &mut backend,
        &mut game,
        &mut Resolver(source.clone()),
    )
    .unwrap();
    capture_exit(&f, &source, &run.session_id);
    assert_eq!(
        finish(&f, &source, &run.session_id, &mut backend)
            .unwrap()
            .state,
        "completed"
    );
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(config.artwork_crop(&source.id), (0.2, 0.7));
    assert_eq!(backend.drive.http.posts, 2);
}
#[test]
fn cloud_lifecycle_changed_save_after_capture_keeps_both_versions_and_syncs_fresh_progress() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let run = play(&f, &source, &binding, &mut backend, &mut platform(&f, &source),
        &mut Resolver(source.clone())).unwrap();
    capture_exit(&f, &source, &run.session_id);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let config = store.load(PROFILE_KEY).unwrap().unwrap().0;
    let sessions = config.game_sessions_live().unwrap();
    let retained = sessions.get(&run.session_id).unwrap().revision().unwrap();
    let archive = f.root.join("Backups/snapshots").join(retained).join("snapshot.enc");
    let original = std::fs::read(&archive).unwrap();
    let posts = backend.drive.http.posts;
    std::fs::write(&source.path, b"played again before upload").unwrap();
    let error = finish(&f, &source, &run.session_id, &mut backend).err().unwrap();
    assert_eq!(crate::profile_cloud::session_upload_status(error), 130);
    assert_eq!(crate::profile_cloud::session_upload_status(CloudProfileError::RestoreRequired), 111);
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(phase(&f, &run.session_id), GamePhase::ReviewRequired);
    let fresh = capture(&f, &source);
    assert_eq!(sync(&f, &source, &fresh, &mut backend).unwrap().state, "synchronized");
    assert_eq!(backend.drive.http.posts, posts + 1);
    assert_eq!(std::fs::read(archive).unwrap(), original);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"played again before upload");
}

#[test]
fn cloud_lifecycle_full_budget_keeps_session_pending_and_retries_its_retained_capture() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let run = play(
        &f,
        &source,
        &binding,
        &mut backend,
        &mut platform(&f, &source),
        &mut Resolver(source.clone()),
    )
    .unwrap();
    capture_exit(&f, &source, &run.session_id);
    crate::cloud_budget::set_budget(&f.root, PROFILE_KEY, f.route.id(), Some(1048576)).unwrap();
    let mut other = Entry::new(
        "other_backup",
        json!({"mimeType":"application/octet-stream","parents":["folder_1"]}),
        vec![],
    );
    other.metadata["size"] = json!("1048576");
    backend
        .drive
        .http
        .files
        .insert("other_backup".into(), other);
    let files = backend.drive.http.files.len();
    assert!(matches!(
        finish(&f, &source, &run.session_id, &mut backend),
        Err(CloudProfileError::StorageBudgetExceeded)
    ));
    assert_eq!(phase(&f, &run.session_id), GamePhase::PendingSync);
    assert_eq!(backend.drive.http.files.len(), files);
    crate::cloud_budget::set_budget(&f.root, PROFILE_KEY, f.route.id(), None).unwrap();
    assert_eq!(
        finish(&f, &source, &run.session_id, &mut backend)
            .unwrap()
            .state,
        "completed"
    );
    assert!(backend.drive.http.files.contains_key("other_backup"));
    assert_eq!(backend.drive.http.posts, 2);
}
fn phase(f: &Fixture, session: &str) -> GamePhase {
    ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .game_sessions_live()
        .unwrap()
        .get(session)
        .unwrap()
        .phase()
}
#[test]
fn background_queue_uses_only_retained_enabled_postgame_cloud_sessions(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let store=ConfigurationStore::open_existing(&f.root).unwrap();let view=||{let(config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();crate::background_sync::view(&config,revision.sequence).unwrap()};assert_eq!(view()["queued_count"],0);
    let mut game=platform(&f,&source);let run=play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone())).unwrap();assert_eq!(view()["queued_count"],0);capture_exit(&f,&source,&run.session_id);assert_eq!(view()["queued_targets"],serde_json::json!([source.id.clone()]));
    let(mut disabled,revision)=store.load(PROFILE_KEY).unwrap().unwrap();disabled.set_enabled(&source.id,false).unwrap();assert_eq!(crate::background_sync::view(&disabled,revision.sequence).unwrap()["queued_count"],0);
    assert_eq!(finish(&f,&source,&run.session_id,&mut backend).unwrap().state,"completed");assert_eq!(view()["queued_count"],0);assert_eq!(game.starts,1);assert_eq!(backend.drive.http.posts,2);
}
#[test]
fn cloud_lifecycle_repeat_launch_rechecks_drive_without_duplicate_local_archive() {
    for case in ["unchanged", "changed", "damaged", "offline"] {
        let (f, source, mut backend) = setup();
        let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
        let mut game = platform(&f, &source);
        let run = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
        capture_exit(&f, &source, &run.session_id);
        finish(&f, &source, &run.session_id, &mut backend).unwrap();
        let snapshots = f.root.join("Backups/snapshots");
        let count = || std::fs::read_dir(&snapshots).unwrap().count();
        let before = count();
        let lists = backend.drive.http.list_calls;
        let posts = backend.drive.http.posts;
        match case {
            "damaged" => {
                let profile = ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0;
                let sessions = profile.game_sessions_live().unwrap();
                let id = sessions.get(&run.session_id).unwrap().revision().unwrap();
                std::fs::write(snapshots.join(id).join("snapshot.enc.sha256"), b"bad").unwrap();
            }
            "changed" => std::fs::write(&source.path, b"local change outside Saveborne").unwrap(),
            "offline" => backend.unavailable = true,
            _ => {}
        }
        let result = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone()));
        if case == "offline" {
            assert!(matches!(result, Err(LaunchExecutionError::CloudCheckUnavailable)));
            assert_eq!(game.starts, 1);
        } else {
            let second = result.unwrap();
            assert_eq!(game.starts, 2);
            assert!(backend.drive.http.list_calls > lists);
            if case == "unchanged" {
                assert_eq!(count(), before);
                capture_exit(&f, &source, &second.session_id);
                finish(&f, &source, &second.session_id, &mut backend).unwrap();
                let next_lists = backend.drive.http.list_calls;
                play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
                assert_eq!(game.starts, 3);
                assert!(backend.drive.http.list_calls > next_lists);
                assert_eq!(count(), before + 1, "only the post-game capture should be new");
                assert_eq!(backend.drive.http.posts, posts);
                continue;
            }
        }
        assert_eq!(count(), before + usize::from(matches!(case, "damaged" | "changed")), "{case}");
        assert_eq!(backend.drive.http.posts, posts + usize::from(case == "changed"), "{case}");
    }
}

#[test]
fn cloud_lifecycle_verified_preplay_and_stable_postgame_complete_without_duplicate_publication() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    let run = play(
        &f,
        &source,
        &binding,
        &mut backend,
        &mut game,
        &mut Resolver(source.clone()),
    )
    .unwrap();
    assert!(run.cloud_session);
    assert!(game.transfer_observed,"pre-play provider progress must reach the trusted host");
    assert_eq!(game.starts, 1);
    assert_eq!(run.phase, GamePhase::WaitingForStableSaves);
    assert_eq!(backend.drive.http.posts, 1);
    capture_exit(&f, &source, &run.session_id);
    assert_eq!(phase(&f, &run.session_id), GamePhase::PendingSync);
    assert_eq!(
        finish(&f, &source, &run.session_id, &mut backend)
            .unwrap()
            .state,
        "completed"
    );
    assert_eq!(phase(&f, &run.session_id), GamePhase::Completed);
    assert_eq!(backend.drive.http.posts, 2);
    let files = backend.drive.http.files.len();
    finish(&f, &source, &run.session_id, &mut backend).unwrap();
    assert_eq!(backend.drive.http.files.len(), files);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"progress after the owned game tree exits"
    );
}
#[test]
fn cloud_lifecycle_conflict_holds_launch_without_overwriting_local_or_cloud() {
    let (f, source, mut backend) = setup();
    let id = capture(&f, &source);
    sync(&f, &source, &id, &mut backend).unwrap();
    remote_change(&f, &source, &mut backend);
    std::fs::write(&source.path, b"divergent local progress").unwrap();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    let files = backend.drive.http.files.len();
    assert!(matches!(
        play(
            &f,
            &source,
            &binding,
            &mut backend,
            &mut game,
            &mut Resolver(source.clone())
        ),
        Err(LaunchExecutionError::CloudReviewRequired)
    ));
    assert_eq!(game.starts, 0);
    assert_eq!(backend.drive.http.files.len(), files);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"divergent local progress"
    );
}
#[test]
fn cloud_lifecycle_remote_receive_waits_for_review_and_does_not_start_game() {
    let (f, source, mut backend) = setup();
    let id = capture(&f, &source);
    sync(&f, &source, &id, &mut backend).unwrap();
    remote_change(&f, &source, &mut backend);
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    assert!(matches!(
        play(
            &f,
            &source,
            &binding,
            &mut backend,
            &mut game,
            &mut Resolver(source.clone())
        ),
        Err(LaunchExecutionError::CloudReviewRequired)
    ));
    assert_eq!(game.starts, 0);
    assert_eq!(backend.download_calls, 1);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
}
#[test]
fn cloud_lifecycle_offline_policy_controls_launch_and_keeps_postgame_pending() {
    for policy in [
        OfflinePlayPolicy::Hold,
        OfflinePlayPolicy::AllowPlayAndQueue,
    ] {
        let (f, source, mut backend) = setup();
        backend.unavailable = true;
        let binding = bind(&f, &source, policy);
        let mut game = platform(&f, &source);
        game.require_cloud = false;
        let run = play(
            &f,
            &source,
            &binding,
            &mut backend,
            &mut game,
            &mut Resolver(source.clone()),
        );
        if policy == OfflinePlayPolicy::Hold {
            assert!(matches!(
                run,
                Err(LaunchExecutionError::CloudCheckUnavailable)
            ));
            assert_eq!(game.starts, 0);
        } else {
            let run = run.unwrap();
            capture_exit(&f, &source, &run.session_id);
            assert!(matches!(
                finish(&f, &source, &run.session_id, &mut backend),
                Err(CloudProfileError::Drive(DriveError::Unavailable))
            ));
            assert_eq!(phase(&f, &run.session_id), GamePhase::PendingSync);
            assert_eq!(game.starts, 1);
        }
        assert_eq!(backend.drive.http.posts, 0);
    }
}
#[test]
fn cloud_lifecycle_interrupted_syncing_record_reconciles_same_snapshot() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let run = play(
        &f,
        &source,
        &binding,
        &mut backend,
        &mut platform(&f, &source),
        &mut Resolver(source.clone()),
    )
    .unwrap();
    capture_exit(&f, &source, &run.session_id);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let mut record = config
        .game_sessions_live()
        .unwrap()
        .get(&run.session_id)
        .unwrap()
        .clone();
    record
        .begin_sync_for(&crate::SyncDestination::Cloud {
            route_id: f.route.id().into(),
        })
        .unwrap();
    crate::profile_launch::store_record(&mut config, &record).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let mut measured=false;
    assert_eq!(
        crate::profile_cloud_launch::finish_session(&f.root,PROFILE_KEY,&run.session_id,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false),&mut backend,&mut |event|{if let crate::CloudProfileEvent::Transfer(p)=event{if p.phase==TransferPhase::Uploading && p.total>0 && p.bytes>0{measured=true;}}})
            .unwrap()
            .state,
        "completed"
    );
    assert!(measured,"real transfer progress must reach the native notification observer");
    assert_eq!(backend.drive.http.posts, 2);
}
#[test]
fn launch_editor_can_hold_pending_transfer_without_losing_retained_snapshot() {
    let (f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let run=play(&f,&source,&binding,&mut backend,&mut platform(&f,&source),&mut Resolver(source.clone())).unwrap();capture_exit(&f,&source,&run.session_id);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let (before,revision)=store.load(PROFILE_KEY).unwrap().unwrap();let retained=before.game_sessions_live().unwrap().get(&run.session_id).unwrap().revision().unwrap().to_owned();let source_bytes=std::fs::read(&source.path).unwrap();let posts=backend.drive.http.posts;
    let output=crate::launch_settings::edit(&f.root,PROFILE_KEY,crate::launch_settings::Request::Read{target_id:source.id.clone(),scan:None},65536).unwrap();
    let state:Value=serde_json::from_str(&String::from_utf16(&output[..output.len()-1]).unwrap()).unwrap();
    assert_eq!(state["retryable_sessions"][0]["id"],run.session_id);
    let hold=|ids:Vec<String>|crate::launch_settings::Request::HoldPending{target_id:source.id.clone(),expected_binding:binding.clone(),expected_fingerprint:state["binding"]["fingerprint"].as_str().unwrap().into(),session_ids:ids};
    assert_eq!(crate::launch_settings::edit(&f.root,PROFILE_KEY,hold(vec![]),65536),Err(5));
    assert_eq!(crate::launch_settings::edit(&f.root,PROFILE_KEY,hold(vec![run.session_id.clone()]),2),Err(1));assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1,revision);
    crate::launch_settings::edit(&f.root,PROFILE_KEY,hold(vec![run.session_id.clone()]),65536).unwrap();
    let (after,_)=store.load(PROFILE_KEY).unwrap().unwrap();let records=after.game_sessions_live().unwrap();let record=records.get(&run.session_id).unwrap();assert_eq!(record.phase(),GamePhase::ReviewRequired);assert_eq!(record.revision(),Some(retained.as_str()));assert_eq!(after.backup_key_context().unwrap(),before.backup_key_context().unwrap());assert_eq!(std::fs::read(&source.path).unwrap(),source_bytes);assert_eq!(backend.drive.http.posts,posts);
    assert_eq!(after.frozen_session_sources(&run.session_id).unwrap().unwrap().fingerprint().unwrap(),before.frozen_session_sources(&run.session_id).unwrap().unwrap().fingerprint().unwrap());
}
#[test]
fn launch_editor_can_hold_only_unstarted_checks_and_retains_their_records(){
    for ready in [false,true]{let(f,source,_)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();let mut record=config.prepare_launch_session(&binding).unwrap();if ready{record.after_preplay(crate::SessionCheck::Verified).unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();}store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();let fingerprint=config.launch_binding(&binding).unwrap().unwrap().fingerprint().unwrap();
        crate::launch_settings::edit(&f.root,PROFILE_KEY,crate::launch_settings::Request::HoldPending{target_id:source.id.clone(),expected_binding:binding,expected_fingerprint:fingerprint,session_ids:vec![record.id().into()]},65536).unwrap();let(after,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(after.game_sessions_live().unwrap().get(record.id()).unwrap().phase(),GamePhase::ReviewRequired);assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");}
}
#[test]
fn cloud_lifecycle_abnormal_game_exit_retains_backup_without_publishing_progress() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    game.exit = 1;
    let run = play(
        &f,
        &source,
        &binding,
        &mut backend,
        &mut game,
        &mut Resolver(source.clone()),
    )
    .unwrap();
    capture_exit(&f, &source, &run.session_id);
    assert_eq!(phase(&f, &run.session_id), GamePhase::ReviewRequired);
    assert!(matches!(
        finish(&f, &source, &run.session_id, &mut backend),
        Err(CloudProfileError::InvalidAction)
    ));
    assert_eq!(backend.drive.http.posts, 1);
}
#[test]
fn cloud_lifecycle_changed_source_plan_after_preplay_never_starts_game() {
    struct Redirect {
        source: BackupSource,
        other: PathBuf,
        calls: usize,
    }
    impl SessionCaptureSources for Redirect {
        fn resolve(
            &mut self,
            _: &SaveborneConfiguration,
            _: &[String],
            _: &AtomicBool,
        ) -> Result<Vec<BackupSource>, SessionCaptureError> {
            self.calls += 1;
            let mut source = self.source.clone();
            if self.calls >= 3 {
                source.path = self.other.clone();
            }
            Ok(vec![source])
        }
    }
    let (f, source, mut backend) = setup();
    let other = f.root.join("live/other.sav");
    std::fs::write(&other, b"another save").unwrap();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    assert!(matches!(
        play(
            &f,
            &source,
            &binding,
            &mut backend,
            &mut game,
            &mut Redirect {
                source: source.clone(),
                other,
                calls: 0
            }
        ),
        Err(LaunchExecutionError::SourcePlanning)
    ));
    assert_eq!(game.starts, 0);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
}

#[test]
fn local_only_play_keeps_binding_and_cloud_history_and_never_queues_its_capture(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let store=ConfigurationStore::open_existing(&f.root).unwrap();let before=store.load(PROFILE_KEY).unwrap().unwrap().0;
    let fingerprint=before.launch_binding(&binding).unwrap().unwrap().fingerprint().unwrap();let history=before.cloud_history(f.route.id()).unwrap();let posts=backend.drive.http.posts;
    let mut game=platform(&f,&source);game.require_cloud=false;
    let run=crate::profile_launch::run_local_with_mode(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),Some((&mut backend,&metadata())),true).unwrap();
    assert!(run.local_only && !run.cloud_session);assert_eq!(game.starts,1);assert!(!game.transfer_observed);assert_eq!(backend.drive.http.posts,posts);
    capture_exit(&f,&source,&run.session_id);let after=store.load(PROFILE_KEY).unwrap().unwrap().0;let record=after.game_sessions_live().unwrap().get(&run.session_id).unwrap().clone();assert!(record.local_only());assert_eq!(record.phase(),GamePhase::ReviewRequired);assert!(record.revision().is_some());assert_eq!(after.launch_binding(&binding).unwrap().unwrap().fingerprint().unwrap(),fingerprint);assert_eq!(serde_json::to_value(after.cloud_history(f.route.id()).unwrap()).unwrap(),serde_json::to_value(history).unwrap());assert!(crate::background_sync::view(&after,1).unwrap()["queued_targets"].as_array().unwrap().is_empty());assert!(finish(&f,&source,&run.session_id,&mut backend).is_err());assert_eq!(backend.drive.http.posts,posts);
}
#[cfg(feature="experimental-restore")]
#[test]
fn idle_receive_after_local_only_exit_requires_finished_capture() {
    for exit in [17, 0] {
        let (f,source,mut backend)=super::sync::idle_setup();
        let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
        let mut game=platform(&f,&source);
        game.require_cloud=false;
        game.exit=exit;
        let cancel=AtomicBool::new(false);
        let run=crate::profile_launch::run_local_with_mode(
            &f.root,PROFILE_KEY,&binding,&mut game,
            Some((&mut Resolver(source.clone()),&mut Closed,&cancel)),None,true,
        ).unwrap();
        capture_exit(&f,&source,&run.session_id);
        let store=ConfigurationStore::open_existing(&f.root).unwrap();
        let before=store.load(PROFILE_KEY).unwrap().unwrap().0;
        let record=before.game_sessions_live().unwrap().get(&run.session_id).unwrap().clone();
        assert_eq!(record.finished_local_capture(),exit==0);
        let backup=f.root.join("Backups/snapshots").join(record.revision().unwrap()).join("snapshot.enc");
        let bytes=std::fs::read(&backup).unwrap();
        // A later manual sync established a common point, then the other device advanced.
        let local=capture(&f,&source);
        assert_eq!(sync(&f,&source,&local,&mut backend).unwrap().state,"synchronized");
        let original=std::fs::read(&source.path).unwrap();
        remote_change(&f,&source,&mut backend);
        std::fs::write(&source.path,&original).unwrap();
        std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
        let posts=backend.drive.http.posts;
        let result=crate::profile_cloud_sync::synchronize_automatic(
            &f.root,PROFILE_KEY,f.route.id(),&local,source.clone(),&cancel,&mut |_|{},
            &mut Closed,&mut backend,Some(&mut super::sync::IdleRestore));
        if exit==0 {
            assert_eq!(result.unwrap().state,"synchronized");
            assert_eq!(std::fs::read(&source.path).unwrap(),b"progress B from another device");
        } else {
            assert!(matches!(result,Err(crate::CloudProfileError::Conflict)));
            assert_eq!(std::fs::read(&source.path).unwrap(),original);
        }
        assert_eq!(backend.drive.http.posts,posts);
        assert_eq!(std::fs::read(&backup).unwrap(),bytes);
    }
}
#[test]
fn local_only_play_does_not_skip_closed_writer_or_source_checks(){
    struct Running;impl crate::OperationProcessGuard for Running{fn ensure_closed(&mut self,_:&BackupSource)->Result<(),crate::ProcessBlock>{Err(crate::ProcessBlock::Running{pid:42})}}
    let(f,source,_)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let mut game=platform(&f,&source);game.require_cloud=false;
    assert!(crate::profile_launch::run_local_with_mode(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Running,&AtomicBool::new(false))),None,true).is_err());assert_eq!(game.starts,0);
}
#[test]
fn local_only_play_can_relaunch_after_retained_local_capture(){
    let(f,source,_)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    for _ in 0..2{let mut game=platform(&f,&source);game.require_cloud=false;let run=crate::profile_launch::run_local_with_mode(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),None,true).unwrap();capture_exit(&f,&source,&run.session_id);assert_eq!(game.starts,1);}
}
#[test]
fn local_only_flag_defaults_off_for_existing_session_records(){
    let(f,source,_)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let config=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0;let mut next=config;let record=next.prepare_launch_session(&binding).unwrap();let value=serde_json::to_value(&record).unwrap();assert!(value.get("local_only").is_none());let record:crate::GameSessionRecord=serde_json::from_value(value).unwrap();assert!(!record.local_only());
}
#[test]
fn local_only_play_retries_a_held_cloud_launch_without_resolving_its_conflict(){
    let(f,source,mut backend)=setup();let snapshot=capture(&f,&source);sync(&f,&source,&snapshot,&mut backend).unwrap();
    remote_change(&f,&source,&mut backend);std::fs::write(&source.path,b"divergent local progress").unwrap();
    let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let mut game=platform(&f,&source);
    assert!(matches!(play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone())),Err(LaunchExecutionError::CloudReviewRequired)));assert_eq!(game.starts,0);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let before=store.load(PROFILE_KEY).unwrap().unwrap().0;
    let history=serde_json::to_value(before.cloud_history(f.route.id()).unwrap()).unwrap();let posts=backend.drive.http.posts;
    game.require_cloud=false;let run=crate::profile_launch::run_local_with_mode(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),Some((&mut backend,&metadata())),true).unwrap();
    assert_eq!(game.starts,1);capture_exit(&f,&source,&run.session_id);
    let after=store.load(PROFILE_KEY).unwrap().unwrap().0;assert_eq!(serde_json::to_value(after.cloud_history(f.route.id()).unwrap()).unwrap(),history);assert_eq!(backend.drive.http.posts,posts);
    assert_eq!(after.game_sessions_live().unwrap().get(&run.session_id).unwrap().phase(),GamePhase::ReviewRequired);
    assert!(crate::background_sync::view(&after,1).unwrap()["queued_targets"].as_array().unwrap().is_empty());
}

#[cfg(feature = "experimental-restore")]
#[test]
fn cloud_lifecycle_refused_preplay_preserves_linked_restore_and_changed_sessions() {
    let (f, source, _) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    for linked in [false, true] {
        let mut config = store.load(PROFILE_KEY).unwrap().unwrap().0;
        let mut record = config.prepare_launch_session(&binding).unwrap();
        crate::session_sources::freeze(&mut config, &mut record, &mut Resolver(source.clone()),
            &mut Closed, &AtomicBool::new(false)).unwrap();
        let job = serde_json::json!({"status":"prepared","preplay_session":record.id()});
        if linked {
            config.save_recovery_job("synthetic", &job).unwrap();
        }
        config.finish_refused_preplay(&record).unwrap();
        assert_eq!(config.frozen_session_sources(record.id()).unwrap().is_some(), linked);
        let sessions = config.game_sessions_live().unwrap();
        if linked {
            assert_eq!(config.recovery_jobs().unwrap()["synthetic"], job);
            assert_eq!(sessions.get(record.id()).unwrap().phase(), GamePhase::ReviewRequired);
        } else {
            assert!(sessions.get(record.id()).is_none());
        }
        assert!(config.finish_refused_preplay(&record).is_err());
    }
}

#[test]
fn cloud_lifecycle_refused_preplay_leaves_last_slot_for_retry() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let command = config.launch_binding(&binding).unwrap().unwrap();
    let mut previous = config.game_sessions_live().unwrap();
    for _ in 1..crate::GameSessions::LIMIT {
        let mut held = command.new_session().unwrap();
        held.hold_unstarted().unwrap();
        previous.save(held).unwrap();
    }
    config.set_game_sessions(&previous).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let mut game = platform(&f, &source);
    backend.unavailable = true;
    for _ in 0..2 {
        let result = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone()));
        assert!(matches!(result, Err(LaunchExecutionError::CloudCheckUnavailable)));
        let current = store.load(PROFILE_KEY).unwrap().unwrap().0;
        let sessions = current.game_sessions_live().unwrap();
        assert_eq!(sessions.iter().count(), previous.iter().count());
        assert!(previous.iter().all(|r| sessions.get(r.id()) == Some(r)));
        assert_eq!(game.starts, 0);
        assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
    }
    backend.unavailable = false;
    let run = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
    assert_eq!(game.starts, 1);
    assert_eq!(phase(&f, &run.session_id), GamePhase::WaitingForStableSaves);
}

#[test]
fn cloud_lifecycle_full_journal_keeps_pending_and_review_records_and_all_backups() {
    let (f, source, mut backend) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let mut game = platform(&f, &source);
    let run = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
    capture_exit(&f, &source, &run.session_id);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let command = config.launch_binding(&binding).unwrap().unwrap();
    let mut sessions = config.game_sessions_live().unwrap();
    let snapshot = sessions.get(&run.session_id).unwrap().revision().unwrap().to_owned();
    let file = f.root.join("Backups/snapshots").join(&snapshot).join("snapshot.enc");
    let encrypted = std::fs::read(&file).unwrap();
    for _ in 1..128 {
        let mut held = command.new_session().unwrap();
        held.hold_unstarted().unwrap();
        sessions.save(held).unwrap();
    }
    config.set_game_sessions(&sessions).unwrap();
    assert!(config.prepare_launch_session(&binding).is_err());
    let unchanged = config.game_sessions_live().unwrap();
    assert!(sessions.iter().all(|r| unchanged.get(r.id()) == Some(r)));
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    assert_eq!(finish(&f, &source, &run.session_id, &mut backend).unwrap().state, "completed");
    let posts = backend.drive.http.posts;
    let next = play(&f, &source, &binding, &mut backend, &mut game, &mut Resolver(source.clone())).unwrap();
    let (after, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let current = after.game_sessions_live().unwrap();
    assert_eq!(current.iter().count(), 128);
    assert!(current.get(&run.session_id).is_none());
    assert!(after.frozen_session_sources(&run.session_id).unwrap().is_none());
    assert!(after.frozen_session_sources(&next.session_id).unwrap().is_some());
    assert!(sessions.iter().filter(|r| r.phase() == GamePhase::ReviewRequired)
        .all(|r| current.get(r.id()) == Some(r)));
    assert_eq!(std::fs::read(file).unwrap(), encrypted);
    assert_eq!(backend.drive.http.posts, posts);
}

#[test]
fn local_only_play_reuses_only_verified_clean_exit_slots_without_cloud_success() {
    let (f, source, _) = setup();
    let binding = bind(&f, &source, OfflinePlayPolicy::Hold);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let mut game = platform(&f, &source);
    game.require_cloud = false;
    let mut ids = Vec::new();
    for exit in [17, 0] {
        game.exit = exit;
        let run = crate::profile_launch::run_local_with_mode(
            &f.root, PROFILE_KEY, &binding, &mut game,
            Some((&mut Resolver(source.clone()), &mut Closed, &AtomicBool::new(false))), None, true,
        ).unwrap();
        capture_exit(&f, &source, &run.session_id);
        ids.push(run.session_id);
    }
    let overview = crate::read_profile_cloud_overview(&f.root, PROFILE_KEY).unwrap();
    assert_eq!(overview.game_sessions.len(), 1);
    assert_eq!(overview.game_sessions[0].phase, GamePhase::ReviewRequired);
    let (mut config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let mut records = config.game_sessions_live().unwrap();
    assert!(!records.get(&ids[0]).unwrap().finished_local_capture());
    let clean = records.get(&ids[1]).unwrap();
    assert!(clean.finished_local_capture());
    assert_eq!(clean.phase(), GamePhase::ReviewRequired);
    let backup = f.root.join("Backups/snapshots").join(clean.revision().unwrap()).join("snapshot.enc");
    let bytes = std::fs::read(&backup).unwrap();
    let command = config.launch_binding(&binding).unwrap().unwrap();
    for _ in 2..crate::GameSessions::LIMIT {
        let mut held = command.new_session().unwrap();
        held.hold_unstarted().unwrap();
        records.save(held).unwrap();
    }
    config.set_game_sessions(&records).unwrap();
    config.prepare_launch_session(&binding).unwrap();
    let after = config.game_sessions_live().unwrap();
    assert!(after.get(&ids[0]) == records.get(&ids[0]));
    assert!(after.get(&ids[1]).is_none());
    assert!(config.frozen_session_sources(&ids[0]).unwrap().is_some());
    assert!(config.frozen_session_sources(&ids[1]).unwrap().is_none());
    assert_eq!(crate::background_sync::view(&config, 0).unwrap()["queued_count"], 0);
    assert_eq!(std::fs::read(backup).unwrap(), bytes);
}


#[test]
fn first_rom_launch_checks_drive_before_creating_an_unrelated_save() {
    struct First(BackupSource);
    impl SessionCaptureSources for First {
        fn first_save_exists(&mut self, _: &SaveborneConfiguration, id: &str, _: &AtomicBool)
            -> Result<bool, SessionCaptureError> {
            assert_eq!(id, self.0.id);
            Ok(self.0.path.exists())
        }
        fn resolve(&mut self, _: &SaveborneConfiguration, ids: &[String], _: &AtomicBool)
            -> Result<Vec<BackupSource>, SessionCaptureError> {
            assert_eq!(ids, &[self.0.id.clone()]);
            Ok(vec![self.0.clone()])
        }
    }
    struct Idle;
    impl crate::OperationProcessGuard for Idle {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> { Ok(()) }
        fn ensure_launch_closed(&mut self, _: &str, _: &str) -> Result<(), crate::ProcessBlock> { Ok(()) }
    }
    for (remote, policy) in [
        (false, OfflinePlayPolicy::Hold), (true, OfflinePlayPolicy::Hold),
        (false, OfflinePlayPolicy::AllowPlayAndQueue), (true, OfflinePlayPolicy::AllowPlayAndQueue),
    ] {
        let (f, source, mut backend) = setup();
        let store = ConfigurationStore::open_existing(&f.root).unwrap();
        if remote {
            let file = std::fs::OpenOptions::new().write(true).open(&source.path).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(600)).unwrap();
            drop(file);
            let id = capture(&f, &source);
            run_with_backend(&f.root, PROFILE_KEY, game_publication_action(&f, &id, &source.id),
                &AtomicBool::new(false), &mut |_| {}, &mut backend).unwrap();
        }
        std::fs::remove_file(&source.path).unwrap();
        let binding = bind(&f, &source, policy);
        let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
        let command = config.launch_binding(&binding).unwrap().unwrap();
        let path = f.root.join("example.rvz");
        std::fs::write(&path, b"synthetic disc").unwrap();
        let rom = crate::rom_library::RomGame {
            id: source.id.clone(), name: source.name.clone(), emulator: "Dolphin".into(),
            display_emulator: None, adapter: "dolphin".into(), title_id: String::new(),
            platform: "Wii".into(), rom_path: path,
        };
        let row = crate::rom_library::PendingRom::new(rom, &command).unwrap();
        config.set_pending_roms(&std::collections::BTreeMap::from([(binding.clone(), row)])).unwrap();
        store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
        let mut game = platform(&f, &source);
        game.require_cloud = false;
        let cancel = AtomicBool::new(false);
        if policy == OfflinePlayPolicy::Hold {
            let unchecked = crate::profile_launch::run_local_with_mode(&f.root, PROFILE_KEY, &binding, &mut game,
                Some((&mut First(source.clone()), &mut Idle, &cancel)), None, false);
            assert!(matches!(unchecked, Err(LaunchExecutionError::OfflineApprovalRequired)));
            assert_eq!(game.starts, 0);
        }
        let posts = backend.drive.http.posts;
        let lists = backend.drive.http.list_calls;
        let launch = |game: &mut Platform, backend: &mut WorkerBackend, local| {
            crate::profile_launch::run_local_with_mode(&f.root, PROFILE_KEY, &binding, game,
                Some((&mut First(source.clone()), &mut Idle, &cancel)), Some((backend, &metadata())), local)
        };
        backend.unavailable = true;
        assert!(matches!(launch(&mut game, &mut backend, false), Err(LaunchExecutionError::CloudCheckUnavailable)));
        assert_eq!(game.starts, 0);
        backend.unavailable = false;
        let result = launch(&mut game, &mut backend, false);
        assert!(backend.drive.http.list_calls > lists);
        if remote {
            assert!(matches!(result, Err(LaunchExecutionError::CloudSaveWithoutLocalStore)));
            assert_eq!(game.starts, 0);
            assert!(!source.path.exists());
            let session = launch(&mut game, &mut backend, true).unwrap();
            assert!(session.local_only && !session.cloud_session);
            assert!(crate::rom_library::prepare_capture(&f.root, PROFILE_KEY, &session.session_id,
                &mut First(source.clone()), &mut Idle, &cancel).unwrap());
            capture_exit(&f, &source, &session.session_id);
            let id = capture(&f, &source);
            assert_eq!(sync(&f, &source, &id, &mut backend).unwrap().state, "conflict");
        } else {
            let session = result.unwrap();
            assert!(session.cloud_session && !session.local_only);
            let config = store.load(PROFILE_KEY).unwrap().unwrap().0;
            let sessions = config.game_sessions_live().unwrap();
            let record = sessions.get(&session.session_id).unwrap();
            assert_eq!(record.offline_policy(), policy);
            assert_eq!(serde_json::to_value(record).unwrap()["offline_before_play"], false);
        }
        assert_eq!(game.starts, 1);
        assert_eq!(backend.drive.http.posts, posts);
        assert_eq!(backend.download_calls, 0);
    }
}

#[cfg(feature="experimental-restore")]
#[test]
fn interrupted_restore_holds_only_affected_launch_before_any_transfer() {
    let (f,source,mut backend)=setup();
    let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    let store=ConfigurationStore::open_existing(&f.root).unwrap();
    let original=std::fs::read(&source.path).unwrap();
    let mut game=platform(&f,&source);
    game.require_cloud=false;
    let calls=backend.drive.http.list_calls;
    for status in ["prepared","needs_recovery","rolled_back"] {
        let (mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
        config.save_recovery_job("synthetic",&json!({"status":status,"mappings":[{"id":"other"},{"id":source.id}]})).unwrap();
        store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
        if status=="rolled_back" {break;}
        for local in [true,false] {
            let result=crate::profile_launch::run_local_with_mode(
                &f.root,PROFILE_KEY,&binding,&mut game,
                Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),
                Some((&mut backend,&metadata())),local);
            assert!(matches!(result,Err(LaunchExecutionError::InterruptedRestore)));
            assert_eq!(game.starts,0);
            assert_eq!(backend.drive.http.list_calls,calls);
            assert_eq!(std::fs::read(&source.path).unwrap(),original);
        }
    }
    let (mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
    config.save_recovery_job("separate",&json!({"status":"prepared","mappings":[{"id":"other"}]})).unwrap();
    store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
    let run=crate::profile_launch::run_local_with_mode(
        &f.root,PROFILE_KEY,&binding,&mut game,
        Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),None,true).unwrap();
    assert!(run.local_only && game.starts==1);
}

#[test]
fn full_budget_before_play_can_retry_locally_without_publication() {
    let (f,source,mut backend)=setup();
    let binding=bind(&f,&source,OfflinePlayPolicy::Hold);
    crate::cloud_budget::set_budget(&f.root, PROFILE_KEY, f.route.id(), Some(1048576)).unwrap();
    let mut other=Entry::new("other_backup",json!({"mimeType":"application/octet-stream","parents":["folder_1"]}),vec![]);
    other.metadata["size"]=json!("1048576");
    backend.drive.http.files.insert("other_backup".into(),other);
    let posts=backend.drive.http.posts;
    let mut game=platform(&f,&source);
    let result=play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone()));
    assert!(matches!(result,Err(LaunchExecutionError::Cloud(CloudProfileError::StorageBudgetExceeded))));
    assert_eq!(game.starts,0);
    game.require_cloud=false;
    let run=crate::profile_launch::run_local_with_mode(
        &f.root,PROFILE_KEY,&binding,&mut game,
        Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),Some((&mut backend,&metadata())),true).unwrap();
    capture_exit(&f,&source,&run.session_id);
    assert!(run.local_only && game.starts==1);
    assert_eq!(backend.drive.http.posts,posts);
    let config=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0;
    assert!(config.game_sessions_live().unwrap().get(&run.session_id).unwrap().finished_local_capture());
}
