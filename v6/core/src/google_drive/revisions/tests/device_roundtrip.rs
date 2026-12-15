//! Independent device profiles share only a recovery key and encrypted provider
//! objects. All paths, credentials and game processes here are synthetic.
use super::*;
use crate::{CaptureQuietWait, GamePhase, SessionCaptureError, SessionCaptureSources};
use std::fs::{File, OpenOptions};
use std::time::{Duration, SystemTime};

const TARGET: &str = "dolphin:retrorewind";
const NAND: &str = "saveborne-companion:dolphin:retrorewind:nand";

struct Device {
    profile: PathBuf,
    host_key: [u8; 64],
    source: BackupSource,
    route: CloudSyncRoute,
    binding: String,
    name: &'static str,
    fixed_licence: Option<u8>,
    offline: crate::OfflinePlayPolicy,
}
impl Device {
    fn new(root: &Path, name: &'static str, host_key: [u8; 64]) -> Self {
        let profile = root.join(name).join("Profile-v6");
        std::fs::create_dir_all(&profile).unwrap();
        let wizard = root.join(name).join("Games with spaces ü/CT-MKWII");
        Self {
            source: BackupSource {
                id: TARGET.into(),
                name: "Synthetic RetroRewind".into(),
                emulator: "WiiCompiled".into(),
                kind: "DIR".into(),
                enabled: true,
                path: wizard.join("RetroRewind/riivolution/save"),
                paired_store: Some(wizard.join("Recomp/UserData/NAND")),
                rating_companion: None,
            },
            // Replaced by the independently created, protected profile route.
            route: SaveborneConfiguration::fresh()
                .unwrap()
                .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
                .unwrap(),
            profile,
            host_key,
            binding: String::new(),
            name,
            fixed_licence: None,
            offline: crate::OfflinePlayPolicy::Hold,
        }
    }
    fn configure(&mut self) {
        // The native host provisions and validates this private download spool.
        std::fs::create_dir(self.profile.join("Downloads-v1")).unwrap();
        let store = ConfigurationStore::open_existing(&self.profile).unwrap();
        let (mut config, revision) = store.load(&self.host_key).unwrap().unwrap();
        self.route = config
            .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
            .unwrap();
        config
            .set_path_override(&self.source.id, Some(&self.source.path))
            .unwrap();
        if self.source.paired_store.is_some() {
            let wizard = self.profile.parent().unwrap().join("Games with spaces ü/CT-MKWII");
            std::fs::create_dir_all(&wizard).unwrap();
            std::fs::write(wizard.join("config.json"), br#"{"EnableRecomp":true,"RecompUseDolphinData":false}"#).unwrap();
            config
                .set_path_override(NAND, self.source.paired_store.as_deref())
                .unwrap();
        }
        config.set_enabled(&self.source.id, true).unwrap();
        let exe = self.profile.join("synthetic-game.exe");
        std::fs::write(&exe, b"not an executable; never spawned").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        self.binding = config
            .register_launch_binding(crate::LaunchBindingSpec {
                name: "Synthetic RetroRewind".into(),
                executable: exe.to_str().unwrap().into(),
                arguments: vec!["synthetic-private-argument".into()],
                working_directory: self.profile.to_str().unwrap().into(),
                targets: vec![self.source.id.clone()],
                destination: Some(crate::SyncDestination::Cloud {
                    route_id: self.route.id().into(),
                }),
                offline_policy: self.offline,
                tracking: crate::LaunchTracking::OwnedProcessTree,
                enabled: true,
            })
            .unwrap()
            .id()
            .into();
        config
            .set_launch_receive_before_play(&self.binding, true)
            .unwrap();
        store
            .save(&config, &self.host_key, Some(&revision))
            .unwrap();
    }
    fn config(&self) -> SaveborneConfiguration {
        ConfigurationStore::open_existing(&self.profile)
            .unwrap()
            .load(&self.host_key)
            .unwrap()
            .unwrap()
            .0
    }
    fn write_version(&self, version: u8, modified: SystemTime) {
        let mut files = vec![
            (
                self.source.path.join("nested/progress.bin"),
                format!("progress-v{version}").into_bytes(),
            ),
            (
                self.source.path.join(".hidden"),
                b"complete tree includes hidden files".to_vec(),
            ),
        ];
        if let Some(nand) = &self.source.paired_store {
            files.push((
                self.source.path.join("RetroWFC/RMCP/rksys.dat"),
                format!("licence-v{version}").into_bytes(),
            ));
            files.push((
                nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul"),
                format!("VR-v{version}").into_bytes(),
            ));
        }
        if self.fixed_licence.is_some() {
            files.retain(|(path, _)| path.ends_with("RRRating.pul"));
            assert_eq!(files.len(), 1);
        }
        for (path, data) in files {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, data).unwrap();
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(modified))
                .unwrap();
        }
    }
    fn assert_version(&self, version: u8) {
        let licence = self.fixed_licence.unwrap_or(version);
        assert_eq!(
            std::fs::read(self.source.path.join("nested/progress.bin")).unwrap(),
            format!("progress-v{licence}").as_bytes()
        );
        if let Some(nand) = &self.source.paired_store {
            assert_eq!(
                std::fs::read(self.source.path.join("RetroWFC/RMCP/rksys.dat")).unwrap(),
                format!("licence-v{licence}").as_bytes()
            );
            assert_eq!(
                std::fs::read(nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul")).unwrap(),
                format!("VR-v{version}").as_bytes()
            );
        }
        assert_eq!(
            std::fs::read(self.source.path.join(".hidden")).unwrap(),
            b"complete tree includes hidden files"
        );
    }
    fn metadata(&self) -> SnapshotMetadata {
        SnapshotMetadata {
            created_at: "2026-12-07T14:00:00Z".into(),
            device: self.name.into(),
            app_version: "Synthetic round trip".into(),
        }
    }
    fn select(&self, backend: &mut WorkerBackend) {
        backend.profile = self.profile.clone();
        backend.profile_key = self.host_key.to_vec();
        backend.drive.route = self.route.clone();
    }
    fn resolver(&self) -> Box<dyn SessionCaptureSources> {
        if self.source.id != TARGET {
            return Box::new(Resolver(self.source.clone()));
        }
        let root = self.profile.parent().unwrap();
        let scan = serde_json::from_value(serde_json::json!({"locations":{
            "documents":root.join("Documents"), "roaming":root.join("Games with spaces ü"),
            "local":root.join("Local"), "home":root
        }})).unwrap();
        Box::new(crate::WindowsSessionCaptureSources::new(scan))
    }
    fn play_to_capture(&self, backend: &mut WorkerBackend, expected: u8, next: u8, modified: SystemTime) -> String {
        self.select(backend);
        let mut game = Playing {
            device: self,
            expected,
            next,
            modified,
            starts: 0,
        };
        let session = crate::profile_launch::run_local(
            &self.profile,
            &self.host_key,
            &self.binding,
            &mut game,
            Some((
                &mut *self.resolver(),
                &mut sync::Closed,
                &AtomicBool::new(false),
            )),
            Some((backend, &self.metadata())),
        )
        .unwrap_or_else(|error| panic!("{} pre-play failed: {error:?}", self.name));
        assert_eq!(game.starts, 1);
        assert_eq!(session.phase, GamePhase::WaitingForStableSaves);
        self.assert_version(next);
        crate::capture_profile_session(
            &self.profile,
            &self.host_key,
            &session.session_id,
            &mut *self.resolver(),
            &mut sync::Closed,
            &mut Quiet,
            self.metadata(),
            &AtomicBool::new(false),
        )
        .unwrap();
        session.session_id
    }
    fn finish(&self, backend: &mut WorkerBackend, id: &str) -> Result<crate::profile_cloud_launch::FinishedSession, CloudProfileError> {
        crate::profile_cloud_launch::finish_session(
            &self.profile,
            &self.host_key,
            id,
            &mut *self.resolver(),
            &mut sync::Closed,
            &AtomicBool::new(false),
            backend,
            &mut |_| {},
        )
    }
    fn play(&self, backend: &mut WorkerBackend, expected: u8, next: u8, modified: SystemTime) {
        let session = self.play_to_capture(backend, expected, next, modified);
        assert_eq!(self.finish(backend, &session).unwrap().state, "completed");
    }
}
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
impl CaptureQuietWait for Quiet {
    fn wait(&mut self, _: &AtomicBool) -> Result<(), SessionCaptureError> {
        Ok(())
    }
}
struct Playing<'a> {
    device: &'a Device,
    expected: u8,
    next: u8,
    modified: SystemTime,
    starts: usize,
}
impl crate::RegisteredGamePlatform for Playing<'_> {
    fn start(&mut self, _: &str, _: &[String], _: &str) -> Result<(), ()> {
        self.device.assert_version(self.expected);
        assert!(!self.device.source.path.join("obsolete.dat").exists());
        self.starts += 1;
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        self.device.write_version(self.next, self.modified);
        Ok(0)
    }
    fn pin_preplay_restore(&mut self, paths: &[(PathBuf, bool)]) -> Result<(), ()> {
        for (path, file) in paths {
            assert!(path.starts_with(self.device.profile.parent().unwrap()));
            if *file {
                assert!(path.is_file());
            } else {
                std::fs::create_dir_all(path).unwrap();
            }
        }
        Ok(())
    }
}

fn enroll(f: &Fixture, desktop: &mut Device, handheld: &mut Device) -> (PathBuf, Vec<u8>) {
    let config = SaveborneConfiguration::fresh_with_recovery_key(Some(&f.key)).unwrap();
    ConfigurationStore::open(&desktop.profile)
        .unwrap()
        .save(&config, &desktop.host_key, None)
        .unwrap();
    let key_file = f.root.join("synthetic-recovery-key.txt");
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&key_file).unwrap();
    crate::export_profile_recovery_key(&desktop.profile, &desktop.host_key, &mut file, true)
        .unwrap();
    drop(file);
    let original_key_file = std::fs::read(&key_file).unwrap();
    crate::create_profile_from_recovery_key_file(
        &handheld.profile,
        &handheld.host_key,
        &mut File::open(&key_file).unwrap(),
        true,
    )
    .unwrap();
    desktop.configure();
    handheld.configure();
    assert!(
        desktop.config().backup_key().unwrap().as_slice()
            == handheld.config().backup_key().unwrap().as_slice()
    );
    assert_ne!(desktop.route.id(), handheld.route.id());
    assert_ne!(
        desktop.config().cloud_device_identity().unwrap(),
        handheld.config().cloud_device_identity().unwrap()
    );
    assert!(
        ConfigurationStore::open_existing(&desktop.profile)
            .unwrap()
            .load(&handheld.host_key)
            .is_err()
    );
    (key_file, original_key_file)
}

#[test]
fn wiicompiled_relaunch_reuses_both_stores_unless_vr_changed_externally() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    desktop.write_version(1, now - Duration::from_secs(600));
    desktop.fixed_licence = Some(1);
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(180));
    let snapshots = desktop.profile.join("Backups/snapshots");
    let count = || std::fs::read_dir(&snapshots).unwrap().count();
    let before = count();
    desktop.play(&mut backend, 2, 3, now - Duration::from_secs(120));
    assert_eq!(count(), before + 1, "unchanged stores need only the post-game backup");
    desktop.write_version(4, now - Duration::from_secs(60));
    desktop.play(&mut backend, 4, 5, now);
    assert_eq!(count(), before + 3, "changed NAND requires another pre-play backup");
}

#[test]
fn offline_retry_cannot_skip_a_known_newer_rating_after_download_loss() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    desktop.offline = crate::OfflinePlayPolicy::AllowPlayAndQueue;
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    for device in [&mut desktop, &mut handheld] {
        device.write_version(1, now - Duration::from_secs(600));
        device.fixed_licence = Some(1);
    }
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(120));
    handheld.play(&mut backend, 2, 3, now - Duration::from_secs(60));
    desktop.select(&mut backend);
    let posts = backend.drive.http.posts;
    let downloads = backend.download_calls;
    backend.fail_download = true;
    for offline in [false, true] {
        backend.unavailable = offline;
        let mut game = Playing { device: &desktop, expected: 2, next: 99, modified: now, starts: 0 };
        let result = crate::profile_launch::run_local(
            &desktop.profile, &desktop.host_key, &desktop.binding, &mut game,
            Some((&mut *desktop.resolver(), &mut sync::Closed, &AtomicBool::new(false))),
            Some((&mut backend, &desktop.metadata())),
        );
        assert!(matches!(result, Err(crate::LaunchExecutionError::IncomingSaveUnavailable)));
        assert_eq!(game.starts, 0);
        desktop.assert_version(2);
        assert_eq!(backend.drive.http.posts, posts);
        assert_eq!(backend.download_calls, downloads + 1);
    }
    backend.unavailable = false;
    backend.fail_download = false;
    desktop.play(&mut backend, 3, 4, now);
}

#[test]
fn wiicompiled_new_rating_during_staging_retries_once_before_start() {
    rating_during_staging(false);
}

#[test]
fn wiicompiled_repeated_changes_during_staging_hold_both_stores() {
    rating_during_staging(true);
}

fn rating_during_staging(repeated: bool) {
    struct Pinned<'a>(std::sync::Arc<AtomicBool>, Playing<'a>, usize);
    impl crate::RegisteredGamePlatform for Pinned<'_> {
        fn start(&mut self, exe: &str, args: &[String], cwd: &str) -> Result<(), ()> {
            self.1.start(exe, args, cwd)
        }
        fn wait_tree_exit(&mut self) -> Result<i32, ()> { self.1.wait_tree_exit() }
        fn pin_preplay_restore(&mut self, paths: &[(PathBuf, bool)]) -> Result<(), ()> {
            self.1.device.assert_version(1);
            self.1.pin_preplay_restore(paths)?;
            self.2 += 1;
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    for device in [&mut desktop, &mut handheld] {
        device.write_version(1, now - Duration::from_secs(900));
        device.fixed_licence = Some(1);
    }
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(300));
    let old = backend.drive.http.files.clone();
    desktop.play(&mut backend, 2, 3, now - Duration::from_secs(60));
    let pinned = std::sync::Arc::new(AtomicBool::new(false));
    backend.publish_after_pin.push_back((pinned.clone(), backend.drive.http.files.clone()));
    if repeated {
        desktop.play(&mut backend, 3, 4, now - Duration::from_secs(30));
        backend.publish_after_pin.push_back((pinned.clone(), backend.drive.http.files.clone()));
    }
    backend.drive.http.files = old;
    let posts = backend.drive.http.posts;
    let mut game = Pinned(pinned, Playing { device: &handheld, expected: 3, next: 5, modified: now, starts: 0 }, 0);
    handheld.select(&mut backend);
    let result = crate::profile_launch::run_local(
        &handheld.profile, &handheld.host_key, &handheld.binding, &mut game,
        Some((&mut *handheld.resolver(), &mut sync::Closed, &AtomicBool::new(false))),
        Some((&mut backend, &handheld.metadata())),
    );
    assert!(backend.publish_after_pin.is_empty());
    assert_eq!(game.2, 2);
    if repeated {
        assert!(matches!(result, Err(crate::LaunchExecutionError::Cloud(CloudProfileError::Drive(crate::DriveError::HistoryChanged)))), "{:?}", result.err());
        assert_eq!(game.1.starts, 0);
        assert_eq!(backend.drive.http.posts, posts);
        assert!(handheld.config().recovery_jobs().unwrap().is_empty());
        handheld.assert_version(1);
        desktop.assert_version(4);
        handheld.play(&mut backend, 4, 5, now);
    } else {
        assert!(result.is_ok(), "{:?}", result.err());
        assert_eq!(game.1.starts, 1);
        handheld.assert_version(5);
        desktop.assert_version(3);
    }
}

#[test]
fn wiicompiled_rejected_relaunch_preserves_login_retry_for_returning_vr() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    for device in [&mut desktop, &mut handheld] {
        device.write_version(1, now - Duration::from_secs(600));
        device.fixed_licence = Some(1);
    }
    let store = ConfigurationStore::open_existing(&handheld.profile).unwrap();
    let (mut config, revision) = store.load(&handheld.host_key).unwrap().unwrap();
    config.select_sync_destination(Some(crate::SyncDestination::Cloud {
        route_id: handheld.route.id().to_owned(),
    })).unwrap();
    store.save(&config, &handheld.host_key, Some(&revision)).unwrap();
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(120));
    let session = handheld.play_to_capture(&mut backend, 2, 3, now - Duration::from_secs(60));
    let capture = handheld.config().game_sessions_live().unwrap().get(&session).unwrap().revision().unwrap().to_owned();
    let archive = handheld.profile.join("Backups/snapshots").join(&capture).join("snapshot.enc");
    let bytes = std::fs::read(&archive).unwrap();
    let posts = backend.drive.http.posts;
    backend.history_error = Some(DriveError::AuthenticationRequired);
    assert!(matches!(handheld.finish(&mut backend, &session),
        Err(CloudProfileError::Drive(DriveError::AuthenticationRequired))));
    let held = crate::background_sync::view(&handheld.config(), revision.sequence).unwrap();
    assert_eq!(held["login_count"], 1);
    assert_eq!(held["queued_count"], 0);
    assert!(held["queued_targets"].as_array().unwrap().is_empty());
    assert_eq!(handheld.config().resume_google_uploads(handheld.route.account_identity(), None, revision.sequence).unwrap(), 1);
    for _ in 0..2 {
        let mut game = Playing { device: &handheld, expected: 3, next: 99, modified: now, starts: 0 };
        let launch = crate::profile_launch::run_local(
            &handheld.profile, &handheld.host_key, &handheld.binding, &mut game,
            Some((&mut *handheld.resolver(), &mut sync::Closed, &AtomicBool::new(false))),
            Some((&mut backend, &handheld.metadata())),
        );
        assert!(matches!(launch, Err(crate::LaunchExecutionError::Cloud(
            CloudProfileError::Drive(DriveError::AuthenticationRequired)))));
        assert_eq!(game.starts, 0);
        handheld.assert_version(3);
        assert_eq!(backend.drive.http.posts, posts);
    }
    let (mut config, revision) = store.load(&handheld.host_key).unwrap().unwrap();
    let mut statuses = config.launch_status_rows().unwrap();
    statuses.insert(handheld.binding.clone(), crate::launch_settings::RecordedStatus {
        stage: 6, code: 42, sequence: revision.sequence, acknowledged: false,
    });
    config.set_launch_status_rows(&statuses).unwrap();
    assert_eq!(config.resume_google_uploads("wrong_account", None, revision.sequence).unwrap(), 0);
    assert_eq!(config.launch_status_rows().unwrap()[&handheld.binding].code, 42);
    assert_eq!(crate::background_sync::view(&config, revision.sequence).unwrap()["login_count"], 1);
    assert_eq!(config.resume_google_uploads(handheld.route.account_identity(), None, revision.sequence).unwrap(), 1);
    assert_eq!(config.resume_google_uploads(handheld.route.account_identity(), None, revision.sequence).unwrap(), 0);
    let saved = store.save(&config, &handheld.host_key, Some(&revision)).unwrap();
    let statuses = crate::launch_settings::status_rows(&handheld.config()).unwrap();
    let status = &statuses[&handheld.binding];
    assert_eq!((status.stage, status.code, status.sequence), (7, 0, saved.sequence));
    let queue = crate::background_sync::view(&handheld.config(), saved.sequence).unwrap();
    assert_eq!(queue["login_count"], 0);
    assert_eq!(queue["queued_count"], 1);
    assert_eq!(queue["queued_status"][0]["stage"], 7);
    assert_eq!(queue["queued_status"][0]["code"], 0);
    backend.history_error = None;
    assert_eq!(handheld.finish(&mut backend, &session).unwrap().state, "completed");
    assert_eq!(std::fs::read(&archive).unwrap(), bytes);
    let history = handheld.config().cloud_history(handheld.route.id()).unwrap();
    assert_eq!(history.target_heads(TARGET), history.target_heads(NAND));
    desktop.play(&mut backend, 3, 4, now);
    handheld.assert_version(3);
}

#[test]
fn newer_handheld_rating_retires_only_the_replaced_desktop_retry() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    for device in [&mut desktop, &mut handheld] {
        device.write_version(1, now - Duration::from_secs(600));
        device.fixed_licence = Some(1);
    }
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(240));
    let pending = desktop.play_to_capture(&mut backend, 2, 2, now - Duration::from_secs(180));
    backend.history_error = Some(DriveError::Unavailable);
    assert!(desktop.finish(&mut backend, &pending).is_err());
    let sessions = desktop.config().game_sessions_live().unwrap();
    let old = sessions.get(&pending).unwrap();
    assert_eq!(old.phase(), GamePhase::PendingSync);
    let path = desktop.profile.join("Backups/snapshots").join(old.revision().unwrap()).join("snapshot.enc");
    let bytes = std::fs::read(&path).unwrap();
    backend.history_error = None;
    handheld.play(&mut backend, 2, 3, now - Duration::from_secs(120));
    let posts = backend.drive.http.posts;
    desktop.select(&mut backend);
    backend.fail_download = true;
    let mut game = Playing { device: &desktop, expected: 2, next: 99, modified: now, starts: 0 };
    let failed = crate::profile_launch::run_local(
        &desktop.profile, &desktop.host_key, &desktop.binding, &mut game,
        Some((&mut *desktop.resolver(), &mut sync::Closed, &AtomicBool::new(false))),
        Some((&mut backend, &desktop.metadata())),
    );
    assert!(failed.is_err());
    assert_eq!(game.starts, 0);
    assert!(desktop.config().game_sessions_live().unwrap().get(&pending) == Some(old));
    assert!(desktop.config().frozen_session_sources(&pending).unwrap().is_some());
    desktop.assert_version(2);
    backend.fail_download = false;
    let new = desktop.play_to_capture(&mut backend, 3, 4, now - Duration::from_secs(60));
    let sessions = desktop.config().game_sessions_live().unwrap();
    assert!(sessions.get(&pending).is_none());
    assert!(desktop.config().frozen_session_sources(&pending).unwrap().is_none());
    assert_eq!(sessions.get(&new).unwrap().phase(), GamePhase::PendingSync);
    assert!(desktop.finish(&mut backend, &pending).is_err());
    assert_eq!(backend.drive.http.posts, posts);
    assert_eq!(desktop.finish(&mut backend, &new).unwrap().state, "completed");
    handheld.play(&mut backend, 4, 5, now);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn manual_sync_completes_only_matching_exit_progress_after_verification() {
    // An unchanged save still needs a queue commit, even if its cloud
    // baseline and display status need no other writes.
    for (exit, live, login) in [(2, 2, false), (3, 3, false), (3, 4, false), (2, 2, true), (3, 3, true), (3, 4, true)] {
        let f = Fixture::new();
        let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
        let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
        let _ = enroll(&f, &mut desktop, &mut handheld);
        let now = SystemTime::now();
        desktop.write_version(1, now - Duration::from_secs(900));
        desktop.fixed_licence = Some(1);
        let mut backend = worker_backend(&f, f.drive());
        desktop.play(&mut backend, 1, 2, now - Duration::from_secs(600));
        let pending = desktop.play_to_capture(&mut backend, 2, exit, now - Duration::from_secs(500));
        backend.history_error = Some(if login { DriveError::AuthenticationRequired } else { DriveError::Unavailable });
        assert!(desktop.finish(&mut backend, &pending).is_err());
        let sessions = desktop.config().game_sessions_live().unwrap();
        let row = sessions.get(&pending).unwrap();
        assert_eq!(row.phase(), if login { GamePhase::ReviewRequired } else { GamePhase::PendingSync });
        assert_eq!(desktop.config().login_hold_id(TARGET).is_some(), login);
        let backups = desktop.profile.join("Backups");
        let archive = backups.join("snapshots").join(row.revision().unwrap()).join("snapshot.enc");
        let bytes = std::fs::read(&archive).unwrap();
        if live != exit {
            desktop.write_version(live, now - Duration::from_secs(60));
        }
        let snapshot = crate::create_guarded_local_snapshot(
            &backups, std::slice::from_ref(&desktop.source), desktop.metadata(),
            &desktop.config().backup_key().unwrap(), &mut sync::Closed, &AtomicBool::new(false),
        ).unwrap();
        assert_ne!(row.revision(), Some(snapshot.id.as_str()));
        let synchronize = |backend: &mut WorkerBackend| crate::profile_cloud_sync::synchronize_automatic(
            &desktop.profile, &desktop.host_key, desktop.route.id(), &snapshot.id,
            desktop.source.clone(), &AtomicBool::new(false), &mut |_| {},
            &mut sync::Closed, backend, Some(&mut sync::IdleRestore),
        );
        assert!(synchronize(&mut backend).is_err());
        assert!(desktop.config().game_sessions_live().unwrap().get(&pending) == Some(row));
        assert_eq!(desktop.config().login_hold_id(TARGET).is_some(), login);
        backend.history_error = None;
        assert_eq!(synchronize(&mut backend).unwrap().state, "synchronized");
        let config = desktop.config();
        let sessions = config.game_sessions_live().unwrap();
        let saved = sessions.get(&pending).unwrap();
        assert_eq!(saved.revision(), row.revision());
        assert_eq!(config.login_hold_id(TARGET).is_some(), login && live != exit);
        if live == exit {
            assert_eq!(saved.phase(), GamePhase::Completed);
            assert_eq!(crate::background_sync::view(&config, 1).unwrap()["queued_count"], 0);
            let posts = backend.drive.http.posts;
            assert_eq!(desktop.finish(&mut backend, &pending).unwrap().state, "completed");
            assert_eq!(backend.drive.http.posts, posts);
        } else {
            assert!(saved == row);
        }
        desktop.assert_version(live);
        assert_eq!(std::fs::read(&archive).unwrap(), bytes);
    }
}

#[test]
fn idle_receive_retires_only_the_exact_replaced_exit_stores() {
    for (different_rating, login) in [(false, false), (true, false), (false, true), (true, true)] {
        let f = Fixture::new();
        let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
        let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
        let _ = enroll(&f, &mut desktop, &mut handheld);
        let now = SystemTime::now();
        for device in [&mut desktop, &mut handheld] {
            device.write_version(1, now - Duration::from_secs(900));
            device.fixed_licence = Some(1);
        }
        let mut backend = worker_backend(&f, f.drive());
        desktop.play(&mut backend, 1, 2, now - Duration::from_secs(600));
        let pending = desktop.play_to_capture(&mut backend, 2, 2, now - Duration::from_secs(500));
        backend.history_error = Some(if login { DriveError::AuthenticationRequired } else { DriveError::Unavailable });
        assert!(desktop.finish(&mut backend, &pending).is_err());
        backend.history_error = None;
        let sessions = desktop.config().game_sessions_live().unwrap();
        let row = sessions.get(&pending).unwrap();
        assert_eq!(row.phase(), if login { GamePhase::ReviewRequired } else { GamePhase::PendingSync });
        assert_eq!(desktop.config().login_hold_id(TARGET).is_some(), login);
        let backups = desktop.profile.join("Backups");
        let archive = backups.join("snapshots").join(row.revision().unwrap()).join("snapshot.enc");
        let bytes = std::fs::read(&archive).unwrap();
        handheld.play(&mut backend, 2, 3, now - Duration::from_secs(60));
        desktop.select(&mut backend);
        if different_rating {
            desktop.write_version(1, now - Duration::from_secs(800));
        }
        let snapshot = crate::create_guarded_local_snapshot(
            &backups, std::slice::from_ref(&desktop.source), desktop.metadata(),
            &desktop.config().backup_key().unwrap(), &mut sync::Closed, &AtomicBool::new(false),
        ).unwrap();
        assert_ne!(row.revision(), Some(snapshot.id.as_str()));
        let posts = backend.drive.http.posts;
        let receive = |backend: &mut WorkerBackend| crate::profile_cloud_sync::synchronize_automatic(
            &desktop.profile, &desktop.host_key, desktop.route.id(), &snapshot.id,
            desktop.source.clone(), &AtomicBool::new(false), &mut |_| {},
            &mut sync::Closed, backend, Some(&mut sync::IdleRestore),
        );
        backend.fail_download = true;
        assert!(receive(&mut backend).is_err());
        assert!(desktop.config().game_sessions_live().unwrap().get(&pending) == Some(row));
        assert_eq!(desktop.config().login_hold_id(TARGET).is_some(), login);
        desktop.assert_version(if different_rating { 1 } else { 2 });
        backend.fail_download = false;
        if login && different_rating {
            assert!(matches!(receive(&mut backend), Err(CloudProfileError::Conflict)));
            assert_eq!(desktop.config().login_hold_id(TARGET), Some(pending.as_str()));
            assert!(desktop.config().game_sessions_live().unwrap().get(&pending) == Some(row));
            assert_eq!(std::fs::read(&archive).unwrap(), bytes);
            assert_eq!(backend.drive.http.posts, posts);
            desktop.assert_version(1);
            continue;
        }
        assert_eq!(receive(&mut backend).unwrap().state, "synchronized");
        desktop.assert_version(3);
        let config = desktop.config();
        assert_eq!(config.game_sessions_live().unwrap().get(&pending).is_some(), different_rating);
        assert_eq!(config.login_hold_id(TARGET).is_some(), login && different_rating);
        assert_eq!(config.frozen_session_sources(&pending).unwrap().is_some(), different_rating);
        assert_eq!(backend.drive.http.posts, posts);
        assert_eq!(std::fs::read(&archive).unwrap(), bytes);
    }
}

#[test]
fn wiicompiled_vr_only_changes_travel_both_ways_before_game_start() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    for device in [&mut desktop, &mut handheld] {
        device.write_version(1, now - Duration::from_secs(600));
        device.fixed_licence = Some(1);
    }
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now - Duration::from_secs(120));
    let first = backend.drive.http.list_calls;
    handheld.play(&mut backend, 2, 3, now - Duration::from_secs(60));
    let second = backend.drive.http.list_calls;
    let snapshots = desktop.profile.join("Backups/snapshots");
    let count = || std::fs::read_dir(&snapshots).unwrap().count();
    let before = count();
    desktop.play(&mut backend, 3, 4, now);
    assert_eq!(count(), before + 2, "only received and post-game captures");
    assert!(backend.drive.http.list_calls - second <= second - first,
        "returning to desktop must not add another history scan");
    handheld.assert_version(3);
    desktop.assert_version(4);
}

#[test]
fn independent_devices_enroll_and_continue_complete_stores_in_both_directions() {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let (key_file, original_key_file) = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    desktop.write_version(1, now - Duration::from_secs(600));
    handheld.write_version(0, now - Duration::from_secs(3600));
    let obsolete = handheld.source.path.join("obsolete.dat");
    std::fs::write(&obsolete, b"retain this replaced local file").unwrap();
    File::options()
        .write(true)
        .open(&obsolete)
        .unwrap()
        .set_times(std::fs::FileTimes::new().set_modified(now - Duration::from_secs(3600)))
        .unwrap();
    let mut backend = worker_backend(&f, f.drive());
    let initial_cloud = backend.drive.http.files.clone();
    desktop.play(&mut backend, 1, 2, now);
    let first_device_cloud = backend.drive.http.files.clone();
    handheld.assert_version(0);
    handheld.play(&mut backend, 2, 3, now);
    desktop.assert_version(2);
    desktop.play(&mut backend, 3, 4, now);
    handheld.assert_version(3);
    desktop.assert_version(4);
    for (id, entry) in initial_cloud {
        assert_eq!(backend.drive.http.files[&id].bytes, entry.bytes);
    }
    assert!(std::fs::read(key_file).unwrap() == original_key_file);
    for device in [&desktop, &handheld] {
        assert!(!device.config().recovery_jobs().unwrap().is_empty());
        assert!(device.profile.join("Backups").is_dir());
    }
    let history = desktop
        .config()
        .cloud_history(desktop.route.id())
        .unwrap()
        .clone();
    assert_eq!(history.target_heads(TARGET).len(), 1);
    assert_eq!(history.target_heads(TARGET), history.target_heads(NAND));
    assert_eq!(history.vault_overview().unwrap().device_count, 2);
    assert!(history.vault_overview().unwrap().snapshots >= 4);
    for (id, entry) in first_device_cloud {
        assert_eq!(backend.drive.http.files[&id].bytes, entry.bytes);
    }
    let jobs = handheld.config().recovery_jobs().unwrap();
    assert!(jobs.iter().any(|(id, job)| job["status"] == "completed"
        && (0..2).any(|index| {
            std::fs::read(handheld.source.path.parent().unwrap().join(format!(
                ".saveborne-restore-{id}-{index}/original/obsolete.dat"
            )))
            .is_ok_and(|bytes| bytes == b"retain this replaced local file")
        })));

    // Both devices changed after the last common point. Equal/close save dates
    // are not evidence of a winner, even if a capture/upload happened later.
    handheld.write_version(5, now);
    handheld.select(&mut backend);
    let before_conflict = backend.drive.http.files.clone();
    let mut game = Playing {
        device: &handheld,
        expected: 5,
        next: 99,
        modified: now,
        starts: 0,
    };
    let refused = crate::profile_launch::run_local(
        &handheld.profile,
        &handheld.host_key,
        &handheld.binding,
        &mut game,
        Some((
            &mut *handheld.resolver(),
            &mut sync::Closed,
            &AtomicBool::new(false),
        )),
        Some((&mut backend, &handheld.metadata())),
    );
    assert!(matches!(
        refused,
        Err(crate::LaunchExecutionError::CloudReviewRequired)
    ));
    assert_eq!(game.starts, 0);
    handheld.assert_version(5);
    desktop.assert_version(4);
    assert_eq!(backend.drive.http.files.len(), before_conflict.len());
    for (id, entry) in &before_conflict {
        assert_eq!(backend.drive.http.files[id].bytes, entry.bytes);
    }

    // The user's explicit Keep this device choice publishes a new immutable
    // child of the reviewed heads, then normal pre-play receive resumes.
    let config = handheld.config();
    let history = config.cloud_history(handheld.route.id()).unwrap();
    let heads = BTreeMap::from([
        (TARGET.into(), history.target_heads(TARGET)),
        (NAND.into(), history.target_heads(NAND)),
    ]);
    let snapshot = crate::create_guarded_local_snapshot(
        &handheld.profile.join("Backups"),
        &[handheld.source.clone()],
        handheld.metadata(),
        &config.backup_key().unwrap(),
        &mut sync::Closed,
        &AtomicBool::new(false),
    )
    .unwrap();
    let result = crate::profile_cloud_sync::resolve_local(
        &handheld.profile,
        &handheld.host_key,
        handheld.route.id(),
        &snapshot.id,
        handheld.source.clone(),
        heads,
        &AtomicBool::new(false),
        &mut |_| {},
        &mut sync::Closed,
        &mut backend,
    )
    .unwrap();
    assert_eq!(result.state, "synchronized");
    handheld.assert_version(5);
    desktop.play(&mut backend, 5, 6, now);
    handheld.assert_version(5);
    desktop.assert_version(6);
    for (id, entry) in before_conflict {
        assert_eq!(backend.drive.http.files[&id].bytes, entry.bytes);
    }
}

fn lichii_roundtrip(title: &str, desktop_layout: &str, handheld_layout: &str, initial_empty: bool) {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let now = SystemTime::now();
    let mut other_titles = Vec::new();
    for (device, layout, version, age) in [
        (&mut desktop, desktop_layout, 1, 600),
        (&mut handheld, handheld_layout, 0, 3600),
    ] {
        let root = device
            .profile
            .parent()
            .unwrap()
            .join("Lichii portable ü/nand/user/save");
        let path = root.join(layout);
        device.source = BackupSource {
            id: format!("lichii:{title}"),
            name: "Synthetic Lichii title".into(),
            emulator: "Lichii".into(),
            kind: "DIR".into(),
            path: path.clone(),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        };
        if initial_empty && version == 0 {
            std::fs::create_dir_all(&device.source.path).unwrap();
        } else {
            device.write_version(version, now - Duration::from_secs(age));
        }
        let other =
            root.join("account/11111111111111111111111111111111/0100AABBCCDD0000/0/other.dat");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"unrelated game must never change").unwrap();
        other_titles.push(other);
        let mut discovery = crate::AdapterConfig::default();
        discovery.roots.insert("lichii".into(), vec![root]);
        let targets = crate::discover_adapters(&discovery).unwrap();
        let found = targets
            .iter()
            .find(|row| row.id == device.source.id)
            .unwrap();
        assert_eq!(found.path, path);
        assert_eq!(found.title_id, title);
        assert!(found.enabled);
        assert!(!targets.iter().any(|row| row.id == "lichii:user-save-store"));
    }
    let (key_file, original) = enroll(&f, &mut desktop, &mut handheld);
    assert!(crate::lichii_save::automatic_source(
        &desktop.config(),
        &desktop.source
    ));
    assert!(crate::lichii_save::automatic_source(
        &handheld.config(),
        &handheld.source
    ));
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now);
    if initial_empty {
        assert_eq!(std::fs::read_dir(&handheld.source.path).unwrap().count(), 0);
    } else {
        handheld.assert_version(0);
    }
    handheld.play(&mut backend, 2, 3, now);
    desktop.assert_version(2);
    desktop.play(&mut backend, 3, 4, now);
    handheld.assert_version(3);
    desktop.assert_version(4);
    for other in other_titles {
        assert_eq!(
            std::fs::read(other).unwrap(),
            b"unrelated game must never change"
        );
    }
    assert!(std::fs::read(key_file).unwrap() == original);
    let history = desktop
        .config()
        .cloud_history(desktop.route.id())
        .unwrap()
        .clone();
    assert_eq!(history.vault_overview().unwrap().device_count, 2);
    assert_eq!(history.target_heads(&desktop.source.id).len(), 1);
    if initial_empty {
        // Once this device has a common point, emptying its save directory is
        // no longer first-run evidence. A concurrent remote change must hold.
        handheld.play(&mut backend, 4, 5, now);
        for file in [
            desktop.source.path.join("nested/progress.bin"),
            desktop.source.path.join(".hidden"),
        ] {
            assert!(file.starts_with(&desktop.source.path));
            std::fs::remove_file(file).unwrap();
        }
        desktop.select(&mut backend);
        let before = backend.drive.http.files.clone();
        let mut game = Playing {
            device: &desktop,
            expected: 99,
            next: 99,
            modified: now,
            starts: 0,
        };
        let held = crate::profile_launch::run_local(
            &desktop.profile,
            &desktop.host_key,
            &desktop.binding,
            &mut game,
            Some((
                &mut *desktop.resolver(),
                &mut sync::Closed,
                &AtomicBool::new(false),
            )),
            Some((&mut backend, &desktop.metadata())),
        );
        assert!(matches!(
            held,
            Err(crate::LaunchExecutionError::CloudReviewRequired)
        ));
        assert_eq!(game.starts, 0);
        assert_eq!(
            std::fs::read_dir(desktop.source.path.join("nested"))
                .unwrap()
                .count(),
            0
        );
        assert!(!desktop.source.path.join(".hidden").exists());
        handheld.assert_version(5);
        assert_eq!(backend.drive.http.files.len(), before.len());
        for (id, entry) in before {
            assert_eq!(backend.drive.http.files[&id].bytes, entry.bytes);
        }
    }
}

#[test]
fn lichii_mk8_continues_between_independent_legacy_and_account_layouts() {
    lichii_roundtrip(
        "0100152000022000",
        "0000000000000000/00112233445566778899AABBCCDDEEFF/0100152000022000",
        "account/ffeeddccbbaa99887766554433221100/0100152000022000/0",
        false,
    );
}

#[test]
fn lichii_switch2_continues_between_independent_device_and_account_layouts() {
    lichii_roundtrip(
        "0400486024DEC000",
        "device/0400486024DEC000/0",
        "account/ffeeddccbbaa99887766554433221100/0400486024DEC000/0",
        false,
    );
}

#[test]
fn new_device_receives_into_an_authorized_empty_title_before_first_play() {
    lichii_roundtrip(
        "0100152000022000",
        "0000000000000000/00112233445566778899AABBCCDDEEFF/0100152000022000",
        "account/ffeeddccbbaa99887766554433221100/0100152000022000/0",
        true,
    );
}

fn empty_store_pair(with_cloud_fork: bool) {
    let f = Fixture::new();
    let mut desktop = Device::new(&f.root, "Desktop", [b'1'; 64]);
    let mut handheld = Device::new(&f.root, "Handheld", [b'2'; 64]);
    let _ = enroll(&f, &mut desktop, &mut handheld);
    let now = SystemTime::now();
    desktop.write_version(1, now - Duration::from_secs(600));
    std::fs::create_dir_all(&handheld.source.path).unwrap();
    std::fs::create_dir_all(handheld.source.paired_store.as_ref().unwrap()).unwrap();
    let mut backend = worker_backend(&f, f.drive());
    desktop.play(&mut backend, 1, 2, now);
    if with_cloud_fork {
        // Model another enrolled publisher's concurrent root, through the real
        // authenticated snapshot/revision format and the synthetic provider.
        desktop.write_version(7, now);
        let config = desktop.config();
        let key = config.backup_key().unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = crate::create_guarded_local_snapshot(
            &desktop.profile.join("Backups"),
            &[desktop.source.clone()],
            desktop.metadata(),
            &key,
            &mut sync::Closed,
            &cancel,
        )
        .unwrap();
        let directory = desktop.profile.join("Backups/snapshots").join(snapshot.id);
        let encrypted = directory.join("snapshot.enc");
        let checksum = directory.join("snapshot.enc.sha256");
        let receipt = backend
            .drive
            .upload(&encrypted, &checksum, &key, &cancel, &mut |_| {})
            .unwrap();
        let node = CloudRevision::from_verified_snapshot(
            &desktop.route,
            &receipt,
            &encrypted,
            &checksum,
            &key,
            BTreeSet::new(),
            "3".repeat(64),
        )
        .unwrap();
        let intent = backend
            .drive
            .prepare_revision(&node, &key, &cancel, &mut |_| {})
            .unwrap();
        backend
            .drive
            .publish_revision(&intent, &key, &cancel, &mut |_| {})
            .unwrap();
        handheld.select(&mut backend);
        let before = backend.drive.http.files.clone();
        let mut game = Playing {
            device: &handheld,
            expected: 99,
            next: 99,
            modified: now,
            starts: 0,
        };
        let held = crate::profile_launch::run_local(
            &handheld.profile,
            &handheld.host_key,
            &handheld.binding,
            &mut game,
            Some((
                &mut *handheld.resolver(),
                &mut sync::Closed,
                &cancel,
            )),
            Some((&mut backend, &handheld.metadata())),
        );
        assert!(matches!(
            held,
            Err(crate::LaunchExecutionError::CloudReviewRequired)
        ));
        assert_eq!(game.starts, 0);
        for path in [
            &handheld.source.path,
            handheld.source.paired_store.as_ref().unwrap(),
        ] {
            assert_eq!(std::fs::read_dir(path).unwrap().count(), 0);
        }
        let history = handheld
            .config()
            .cloud_history(handheld.route.id())
            .unwrap()
            .clone();
        assert_eq!(history.target_heads(TARGET).len(), 2);
        assert_eq!(history.target_heads(TARGET), history.target_heads(NAND));
        assert!(!history.has_verified_target(TARGET) && !history.has_verified_target(NAND));
        assert_eq!(backend.drive.http.files.len(), before.len());
        for (id, entry) in before {
            assert_eq!(backend.drive.http.files[&id].bytes, entry.bytes);
        }
    } else {
        handheld.play(&mut backend, 2, 3, now);
        desktop.play(&mut backend, 3, 4, now);
        handheld.assert_version(3);
        desktop.assert_version(4);
        let history = handheld
            .config()
            .cloud_history(handheld.route.id())
            .unwrap()
            .clone();
        assert!(history.has_verified_target(TARGET) && history.has_verified_target(NAND));
        assert_eq!(history.target_heads(TARGET), history.target_heads(NAND));
        for path in [
            &handheld.source.path,
            handheld.source.paired_store.as_ref().unwrap(),
        ] {
            assert!(handheld.config().recovery_jobs().unwrap().iter().any(
                |(id, job)| job["status"] == "completed"
                    && (0..2).any(|index| {
                        std::fs::read_dir(
                            path.parent()
                                .unwrap()
                                .join(format!(".saveborne-restore-{id}-{index}/original")),
                        )
                        .is_ok_and(|mut entries| entries.next().is_none())
                    })
            ));
        }
    }
}

#[test]
fn first_play_receives_the_entire_empty_wiicompiled_store_pair_atomically() {
    empty_store_pair(false);
}

#[test]
fn empty_new_device_never_selects_between_two_authenticated_cloud_heads() {
    empty_store_pair(true);
}
