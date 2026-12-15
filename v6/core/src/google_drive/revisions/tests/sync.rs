use super::*;
pub(super) struct Closed;
pub(super) struct IdleRestore;
#[test]
fn cloud_game_sync_without_recovery_file_keeps_encryption_and_local_progress(){
    let(f,source,mut backend)=setup();
    let snapshot=capture(&f,&source);
    assert_eq!(sync(&f,&source,&snapshot,&mut backend).unwrap().state,"synchronized");
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert!(!config.recovery_key_export_recorded().unwrap());
    assert_eq!(config.backup_key().unwrap().as_slice(),f.key.as_slice());
    assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");
    assert_eq!(backend.drive.http.files["august_backup"].bytes,b"existing backup must remain unchanged");
}
fn publish_without_common_point(f:&Fixture,source:&BackupSource,id:&str,backend:&mut WorkerBackend){run_with_backend(&f.root,PROFILE_KEY,game_publication_action(f,id,&source.id),&AtomicBool::new(false),&mut |_|{},backend).unwrap();assert_eq!(history(f)["baselines"],json!({}));}
fn set_save_age(path:&Path,age:u64){let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(std::time::UNIX_EPOCH+std::time::Duration::from_secs(now-age)).unwrap();}
#[test]
fn automatic_direction_without_common_point_uploads_later_save_and_keeps_remote_history(){
    let(f,source,mut backend)=setup();set_save_age(&source.path,3600);let first=capture(&f,&source);publish_without_common_point(&f,&source,&first,&mut backend);let old_files=backend.drive.http.files.keys().cloned().collect::<Vec<_>>();std::fs::write(&source.path,b"newer local VR fixture").unwrap();set_save_age(&source.path,600);let newer=capture(&f,&source);assert_eq!(sync(&f,&source,&newer,&mut backend).unwrap().state,"synchronized");assert_eq!(backend.drive.http.posts,2);assert!(old_files.iter().all(|id|backend.drive.http.files.contains_key(id)));assert_eq!(std::fs::read(&source.path).unwrap(),b"newer local VR fixture");
}
#[test]
fn automatic_direction_without_common_point_receives_later_save_and_preserves_its_age(){
    let(f,source,mut backend)=idle_setup();set_save_age(&source.path,3600);let first=capture(&f,&source);publish_without_common_point(&f,&source,&first,&mut backend);std::fs::write(&source.path,b"newer remote VR fixture").unwrap();set_save_age(&source.path,600);let remote_stamp=std::fs::metadata(&source.path).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();let remote=capture(&f,&source);publish_without_common_point(&f,&source,&remote,&mut backend);std::fs::write(&source.path,b"progress A").unwrap();set_save_age(&source.path,3600);let local=capture(&f,&source);std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();let posts=backend.drive.http.posts;let result=crate::profile_cloud_sync::synchronize_automatic(&f.root,PROFILE_KEY,f.route.id(),&local,source.clone(),&AtomicBool::new(false),&mut |_|{},&mut Closed,&mut backend,Some(&mut IdleRestore)).unwrap();assert_eq!(result.state,"synchronized");assert_eq!(std::fs::read(&source.path).unwrap(),b"newer remote VR fixture");assert_eq!(backend.drive.http.posts,posts);assert_eq!(std::fs::metadata(&source.path).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),remote_stamp);
}
pub(super) fn idle_setup()->(Fixture,BackupSource,WorkerBackend){
    let(f,mut source,backend)=setup();let live=f.root.with_extension("idle-live");std::fs::create_dir(&live).unwrap();let destination=live.join("game.sav");std::fs::copy(&source.path,&destination).unwrap();source.path=destination;let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();config.set_path_override(&source.id,Some(&source.path)).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();(f,source,backend)
}
impl crate::RegisteredGamePlatform for IdleRestore{
    fn start(&mut self,_:&str,_:&[String],_:&str)->Result<(),()>{panic!("idle sync must never start a game")}
    fn wait_tree_exit(&mut self)->Result<i32,()>{panic!("idle sync must never wait for a game")}
    fn pin_preplay_restore(&mut self,paths:&[(std::path::PathBuf,bool)])->Result<(),()>{for(path,file)in paths{if *file{assert!(path.is_file())}else{std::fs::create_dir_all(path).unwrap();}}Ok(())}
}
#[test]
fn automatic_idle_sync_restores_verified_remote_and_acknowledges_common_point(){
    let(f,source,mut backend)=idle_setup();let first=capture(&f,&source);sync(&f,&source,&first,&mut backend).unwrap();let baseline=history(&f)["baselines"].clone();remote_change(&f,&source,&mut backend);std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();let local=capture(&f,&source);let posts=backend.drive.http.posts;
    let result=crate::profile_cloud_sync::synchronize_automatic(&f.root,PROFILE_KEY,f.route.id(),&local,source.clone(),&AtomicBool::new(false),&mut |_|{},&mut Closed,&mut backend,Some(&mut IdleRestore)).unwrap();
    assert_eq!(result.state,"synchronized");assert!(result.downloaded_digest.is_none());assert!(result.downloaded_snapshot.is_none());assert_eq!(std::fs::read(&source.path).unwrap(),b"progress B from another device");assert_ne!(history(&f)["baselines"],baseline);assert_eq!(backend.drive.http.posts,posts);assert!(f.root.join("Backups/snapshots").join(local).join("snapshot.enc").is_file());
    let restored=capture(&f,&source);assert_eq!(sync(&f,&source,&restored,&mut backend).unwrap().state,"synchronized");assert_eq!(backend.drive.http.posts,posts);
}
#[test]
fn automatic_idle_sync_writer_during_receive_preserves_local_and_common_point(){
    struct Starts(usize);impl crate::OperationProcessGuard for Starts{fn ensure_closed(&mut self,_:&BackupSource)->Result<(),crate::ProcessBlock>{self.0+=1;if self.0>=3{Err(crate::ProcessBlock::Running{pid:42})}else{Ok(())}}}
    let(f,source,mut backend)=idle_setup();let first=capture(&f,&source);sync(&f,&source,&first,&mut backend).unwrap();let baseline=history(&f)["baselines"].clone();remote_change(&f,&source,&mut backend);std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();let local=capture(&f,&source);
    let result=crate::profile_cloud_sync::synchronize_automatic(&f.root,PROFILE_KEY,f.route.id(),&local,source.clone(),&AtomicBool::new(false),&mut |_|{},&mut Starts(0),&mut backend,Some(&mut IdleRestore));assert!(matches!(result,Err(CloudProfileError::Process(crate::ProcessBlock::Running{..}))));assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");assert_eq!(history(&f)["baselines"],baseline);
}
impl crate::OperationProcessGuard for Closed {
    fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
        Ok(())
    }
}
pub(super) fn setup() -> (Fixture, BackupSource, WorkerBackend) {
    let mut f = Fixture::new();
    std::fs::create_dir(f.root.join("live")).unwrap();
    let path = f.root.join("live/game.sav");
    std::fs::write(&path, b"progress A").unwrap();
    let source = BackupSource {
        id: "dolphin:syncfixture".into(),
        name: "Synthetic sync game".into(),
        emulator: "Dolphin".into(),
        kind: "FILE".into(),
        path,
        enabled: true,
        rating_companion: None,
        paired_store: None,
    };
    f.config
        .set_path_override(&source.id, Some(&source.path))
        .unwrap();
    prepare_profile_upload(&mut f, false);
    let backend = worker_backend(&f, f.drive());
    (f, source, backend)
}
pub(super) fn capture(f: &Fixture, source: &BackupSource) -> String {
    crate::create_local_snapshot(
        &f.root.join("Backups"),
        std::slice::from_ref(source),
        SnapshotMetadata {
            created_at: "2026-12-05T00:00:00Z".into(),
            device: "Synthetic PC".into(),
            app_version: "Test".into(),
        },
        &f.key,
        &AtomicBool::new(false),
    )
    .unwrap()
    .id
}
pub(super) fn sync(
    f: &Fixture,
    source: &BackupSource,
    id: &str,
    backend: &mut WorkerBackend,
) -> Result<crate::profile_cloud_sync::GameSyncResult, CloudProfileError> {
    crate::profile_cloud_sync::synchronize(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        id,
        source.clone(),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut Closed,
        backend,
    )
}
fn history(f: &Fixture) -> Value {
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    serde_json::to_value(config.cloud_history(f.route.id()).unwrap()).unwrap()
}
pub(super) fn remote_change(f: &Fixture, source: &BackupSource, backend: &mut WorkerBackend) {
    std::fs::write(&source.path, b"progress B from another device").unwrap();
    let id = capture(f, source);
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        game_publication_action(f, &id, &source.id),
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
    .unwrap();
    std::fs::write(&source.path, b"progress A").unwrap();
}
#[test]
fn cloud_game_sync_uploads_and_records_common_versions_for_sequential_changes() {
    let (f, source, mut backend) = setup();
    let first = capture(&f, &source);
    assert_eq!(
        sync(&f, &source, &first, &mut backend).unwrap().state,
        "synchronized"
    );
    let first_base = history(&f)["baselines"][&source.id].clone();
    assert!(first_base["signature"].is_string());
    assert_eq!(backend.drive.http.posts, 1);
    std::fs::write(&source.path, b"new local progress").unwrap();
    let second = capture(&f, &source);
    assert_eq!(
        sync(&f, &source, &second, &mut backend).unwrap().state,
        "synchronized"
    );
    assert_ne!(history(&f)["baselines"][&source.id], first_base);
    assert_eq!(backend.drive.http.posts, 2);
    let files = backend.drive.http.files.len();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let before = store.load(PROFILE_KEY).unwrap().unwrap().1;
    let connections = backend.connections;
    assert_eq!(
        sync(&f, &source, &second, &mut backend).unwrap().state,
        "synchronized"
    );
    assert!(backend.connections > connections);
    assert!(store.load(PROFILE_KEY).unwrap().unwrap().1 == before);
    assert_eq!(backend.drive.http.files.len(), files);
    assert_eq!(backend.drive.http.snapshots, 2);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"new local progress");
}
#[test]
fn cloud_game_sync_old_progress_requires_a_choice_but_explicit_local_still_works() {
    let (f, source, mut backend) = setup();
    let first = capture(&f, &source);
    assert_eq!(sync(&f, &source, &first, &mut backend).unwrap().state, "synchronized");
    std::fs::write(&source.path, b"new progress B").unwrap();
    let second = capture(&f, &source);
    assert_eq!(sync(&f, &source, &second, &mut backend).unwrap().state, "synchronized");
    let before = history(&f)["baselines"].clone();
    let posts = backend.drive.http.posts;
    let files = backend.drive.http.files.len();
    std::fs::write(&source.path, b"progress A").unwrap();
    let restored = capture(&f, &source);
    let held = sync(&f, &source, &restored, &mut backend).unwrap();
    assert_eq!(held.state, "conflict");
    assert_eq!(serde_json::to_value(&held).unwrap()["matches_earlier_backup"], true);
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(backend.drive.http.files.len(), files);
    assert_eq!(history(&f)["baselines"], before);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
    let config = ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0;
    let cloud = config.cloud_history(f.route.id()).unwrap();
    let heads = std::collections::BTreeMap::from([(source.id.clone(), cloud.target_heads(&source.id))]);
    let result = crate::profile_cloud_sync::resolve_local(
        &f.root, PROFILE_KEY, f.route.id(), &restored, source.clone(), heads,
        &AtomicBool::new(false), &mut |_| {}, &mut Closed, &mut backend,
    ).unwrap();
    assert_eq!(result.state, "synchronized");
    assert_eq!(backend.drive.http.posts, posts + 1);
    assert!(backend.drive.http.files.len() > files);
    assert_eq!(sync(&f, &source, &restored, &mut backend).unwrap().state, "synchronized");
    assert_eq!(backend.drive.http.posts, posts + 1);
}
#[test]
fn cloud_game_sync_downloads_remote_progress_for_review_without_applying_or_advancing_baseline() {
    let (f, source, mut backend) = setup();
    let initial = capture(&f, &source);
    sync(&f, &source, &initial, &mut backend).unwrap();
    let base = history(&f)["baselines"].clone();
    remote_change(&f, &source, &mut backend);
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap(); // Native worker prepares this private spool before entering Rust.
    let local = capture(&f, &source);
    let writes = backend.drive.http.posts;
    let result = sync(&f, &source, &local, &mut backend).unwrap();
    assert_eq!(result.state, "review_download");
    let response = serde_json::to_value(&result).unwrap();
    let bytes = std::fs::read(result.downloaded_snapshot.unwrap()).unwrap();
    assert_eq!(response["downloaded_digest"], format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes)));
    assert_eq!(backend.drive.http.posts, writes);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
    assert_eq!(history(&f)["baselines"], base);
}
#[test]
fn cloud_game_sync_holds_divergent_versions_without_uploading_or_applying() {
    let (f, source, mut backend) = setup();
    let initial = capture(&f, &source);
    sync(&f, &source, &initial, &mut backend).unwrap();
    let base = history(&f)["baselines"].clone();
    remote_change(&f, &source, &mut backend);
    std::fs::write(&source.path, b"different local progress").unwrap();
    let local = capture(&f, &source);
    let count = backend.drive.http.files.len();
    let result = sync(&f, &source, &local, &mut backend).unwrap();
    assert_eq!(result.state, "conflict");
    assert!(!result.matches_earlier_backup);
    assert!(result.downloaded_snapshot.is_none());
    assert_eq!(backend.drive.http.files.len(), count);
    assert_eq!(backend.download_calls, 0);
    assert_eq!(history(&f)["baselines"], base);
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"different local progress"
    );
}
#[test]
fn cloud_game_sync_game_start_after_upload_holds_ack_then_resumes_same_capture() {
    struct Starts(usize);
    impl crate::OperationProcessGuard for Starts {
        fn ensure_closed(&mut self, _: &BackupSource) -> Result<(), crate::ProcessBlock> {
            self.0 += 1;
            if self.0 >= 3 {
                Err(crate::ProcessBlock::Running { pid: 42 })
            } else {
                Ok(())
            }
        }
    }
    let (f, source, mut backend) = setup();
    let initial = capture(&f, &source);
    let result = crate::profile_cloud_sync::synchronize(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        &initial,
        source.clone(),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut Starts(0),
        &mut backend,
    );
    assert!(matches!(
        result,
        Err(CloudProfileError::Process(
            crate::ProcessBlock::Running { .. }
        ))
    ));
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(history(&f)["baselines"], json!({}));
    let count = backend.drive.http.files.len();
    assert_eq!(
        sync(&f, &source, &initial, &mut backend).unwrap().state,
        "synchronized"
    );
    assert_eq!(backend.drive.http.files.len(), count);
    assert!(history(&f)["baselines"][&source.id]["signature"].is_string());
}
#[test]
fn cloud_game_sync_changed_live_save_during_transfer_never_acknowledges_old_capture() {
    let (f, source, mut backend) = setup();
    let initial = capture(&f, &source);
    let path = source.path.clone();
    let result = crate::profile_cloud_sync::synchronize(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        &initial,
        source.clone(),
        &AtomicBool::new(false),
        &mut |event| {
            if event == crate::CloudProfileEvent::Phase(crate::CloudProfilePhase::Publishing) {
                std::fs::write(&path, b"changed while transfer was running").unwrap();
            }
        },
        &mut Closed,
        &mut backend,
    );
    assert!(matches!(result, Err(CloudProfileError::LocalChanged)));
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(history(&f)["baselines"], json!({}));
    assert_eq!(
        std::fs::read(&source.path).unwrap(),
        b"changed while transfer was running"
    );
}
#[test]
fn cloud_game_sync_whole_wiicompiled_stores_advance_only_as_a_complete_group() {
    let (mut f, _, mut backend) = setup();
    let save = f.root.join("complete-save");
    let nand = f.root.join("complete-nand");
    std::fs::create_dir(&save).unwrap();
    std::fs::create_dir(&nand).unwrap();
    std::fs::write(save.join("rksys.dat"), b"profile").unwrap();
    std::fs::write(nand.join("RRRating.pul"), b"VR 9000").unwrap();
    let source = BackupSource {
        id: "dolphin:retrorewind".into(),
        name: "Retro Rewind".into(),
        emulator: "WiiCompiled".into(),
        kind: "DIR".into(),
        path: save,
        enabled: true,
        rating_companion: None,
        paired_store: Some(nand.clone()),
    };
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config
        .set_path_override(&source.id, Some(&source.path))
        .unwrap();
    config
        .set_path_override("saveborne-companion:dolphin:retrorewind:nand", Some(&nand))
        .unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    f.config = config;
    let initial = capture(&f, &source);
    assert_eq!(
        sync(&f, &source, &initial, &mut backend).unwrap().state,
        "synchronized"
    );
    assert_eq!(history(&f)["baselines"].as_object().unwrap().len(), 2);
    let before = history(&f)["baselines"].clone();
    std::fs::write(nand.join("RRRating.pul"), b"VR 9500").unwrap();
    let changed = capture(&f, &source);
    assert_eq!(
        sync(&f, &source, &changed, &mut backend).unwrap().state,
        "synchronized"
    );
    let after = history(&f)["baselines"].clone();
    assert_ne!(
        before["saveborne-companion:dolphin:retrorewind:nand"],
        after["saveborne-companion:dolphin:retrorewind:nand"]
    );
    assert_eq!(
        after[&source.id]["heads"],
        after["saveborne-companion:dolphin:retrorewind:nand"]["heads"]
    );
    let posts = backend.drive.http.posts;
    let stable = store.load(PROFILE_KEY).unwrap().unwrap().1;
    assert_eq!(sync(&f, &source, &changed, &mut backend).unwrap().state, "synchronized");
    assert!(store.load(PROFILE_KEY).unwrap().unwrap().1 == stable);
    std::fs::write(nand.join("RRRating.pul"), b"VR 9000").unwrap();
    let rollback = capture(&f, &source);
    assert_eq!(sync(&f, &source, &rollback, &mut backend).unwrap().state, "conflict");
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(history(&f)["baselines"], after);
    std::fs::write(source.path.join("rksys.dat"), b"fresh profile").unwrap();
    let changed = capture(&f, &source);
    assert_eq!(sync(&f, &source, &changed, &mut backend).unwrap().state, "synchronized");
    assert_eq!(backend.drive.http.posts, posts + 1);

    // From this shared point the handheld changes only VR, while the
    // desktop changes only its profile. Copy times must not pick a winner.
    let profile = source.path.join("rksys.dat");
    let rating = nand.join("RRRating.pul");
    let baseline = history(&f)["baselines"].clone();
    let parents = store.load(PROFILE_KEY).unwrap().unwrap().0
        .cloud_history(f.route.id()).unwrap().target_heads(&source.id);
    std::fs::write(&rating, b"handheld VR").unwrap();
    set_save_age(&profile, 3600);
    set_save_age(&rating, 3600);
    super::local_resolution::fork(&f, &source, parents, '2', &mut backend);
    std::fs::write(&profile, b"desktop profile").unwrap();
    std::fs::write(&rating, b"VR 9000").unwrap();
    let transfers = (backend.drive.http.posts, backend.download_calls);
    for age in [7200, 60] {
        set_save_age(&profile, age);
        set_save_age(&rating, age);
        let local = capture(&f, &source);
        let result = crate::profile_cloud_sync::synchronize_automatic(
            &f.root, PROFILE_KEY, f.route.id(), &local, source.clone(),
            &AtomicBool::new(false), &mut |_| {}, &mut Closed, &mut backend, Some(&mut IdleRestore),
        ).unwrap();
        assert_eq!(result.state, "conflict");
        assert_eq!((backend.drive.http.posts, backend.download_calls), transfers);
        assert_eq!(history(&f)["baselines"], baseline);
        assert_eq!(std::fs::read(&profile).unwrap(), b"desktop profile");
        assert_eq!(std::fs::read(&rating).unwrap(), b"VR 9000");
    }
}
#[test]
#[cfg(windows)]
fn cloud_game_sync_unguarded_native_entry_rejects_live_ack_before_network() {
    let (f, source, _) = setup();
    let snapshot = capture(&f, &source);
    let request=serde_json::to_vec(&json!({"action":"synchronize_game","route_id":f.route.id(),"snapshot_id":snapshot,"source":source})).unwrap();
    let client =
        br#"{"client_id":"123456789-test.apps.googleusercontent.com","client_secret":null}"#;
    let path: Vec<_> = f.root.to_str().unwrap().encode_utf16().collect();
    let mut output = vec![0u16; 65536];
    let status = unsafe {
        crate::profile_cloud_ffi::saveborne_profile_cloud(
            path.as_ptr(),
            path.len(),
            PROFILE_KEY.as_ptr(),
            PROFILE_KEY.len(),
            client.as_ptr(),
            client.len(),
            request.as_ptr(),
            request.len(),
            std::ptr::null(),
            None,
            std::ptr::null_mut(),
            output.as_mut_ptr(),
            output.len(),
        )
    };
    assert_eq!(status, 49);
    assert_eq!(output[0], 0);
    assert_eq!(history(&f)["baselines"], json!({}));
}


#[test]
fn cloud_receive_worker_disc_review_downloads_only_the_selected_channel_revision() {
    let (f, mut source, mut backend) = setup();
    source.id = "dolphin-wii:00010004524D4350".into();
    source.emulator = "Dolphin Wii".into();
    source.kind = "DIR".into();
    source.path = f.root.join("channel/data");
    std::fs::create_dir_all(&source.path).unwrap();
    let live = source.path.join("progress.dat");
    std::fs::write(&live, b"channel progress").unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_path_override(&source.id, Some(&source.path)).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let id = capture(&f, &source);
    publish_without_common_point(&f, &source, &id, &mut backend);
    std::fs::write(&live, b"keep local progress").unwrap();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
    let posts = backend.drive.http.posts;
    let cancel = AtomicBool::new(false);
    let list: CloudProfileAction = serde_json::from_value(json!({
        "action":"list_game_versions", "route_id":f.route.id(),
        "target_id":"dolphin-wii:00010000524D4350", "offset":0, "disc_id":"RMCP01"
    })).unwrap();
    let page = run_with_backend(&f.root, PROFILE_KEY, list, &cancel, &mut |_| {}, &mut backend)
        .unwrap().review_versions.unwrap();
    assert_eq!(page.target_id, source.id);
    assert_eq!(page.total, 1);
    assert_eq!(backend.download_calls, 0);
    let download = CloudProfileAction::DownloadGameRevision {
        route_id: f.route.id().into(), target_id: page.target_id,
        revision_id: page.versions[0].revision_id.clone(),
    };
    let response = run_with_backend(&f.root, PROFILE_KEY, download, &cancel, &mut |_| {}, &mut backend).unwrap();
    let original = std::fs::read(f.root.join("Backups/snapshots").join(&id).join("snapshot.enc")).unwrap();
    assert_eq!(serde_json::to_value(&response).unwrap()["downloaded_digest"],
        format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&original)));
    let path = response.downloaded_snapshot.unwrap();
    assert_eq!(std::fs::read(path).unwrap(),
        std::fs::read(f.root.join("Backups/snapshots").join(id).join("snapshot.enc")).unwrap());
    assert_eq!(backend.download_calls, 1);
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(std::fs::read(live).unwrap(), b"keep local progress");
    assert_eq!(history(&f)["baselines"], json!({}));
}
