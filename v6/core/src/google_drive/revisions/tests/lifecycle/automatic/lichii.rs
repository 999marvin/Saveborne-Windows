use super::*;
struct Game {
    source: BackupSource,
    sibling: PathBuf,
    starts: usize,
    change_layout: bool,
}
impl crate::RegisteredGamePlatform for Game {
    fn start(&mut self, _: &str, _: &[String], _: &str) -> Result<(), ()> {
        assert_eq!(
            std::fs::read(self.source.path.join("nested/progress.dat")).unwrap(),
            b"remote B"
        );
        assert_eq!(
            std::fs::read(self.source.path.join(".hidden")).unwrap(),
            b"preserved hidden save"
        );
        assert_eq!(
            std::fs::read(&self.sibling).unwrap(),
            b"another game's progress"
        );
        self.starts += 1;
        Ok(())
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        std::fs::write(self.source.path.join("nested/progress.dat"), b"postgame C").unwrap();
        Ok(0)
    }
    fn pin_preplay_restore(&mut self, paths: &[(PathBuf, bool)]) -> Result<(), ()> {
        for (path, file) in paths {
            if *file {
                assert!(path.is_file())
            } else {
                std::fs::create_dir_all(path).unwrap();
            }
        }
        if self.change_layout {
            let root = crate::lichii_save::parse(&self.source.path).unwrap().root;
            let future = root.join("account/ffeeddccbbaa99887766554433221100/0100152000022000/0");
            std::fs::create_dir_all(&future).unwrap();
            std::fs::write(future.join("new.dat"), b"new preferred location").unwrap();
        }
        Ok(())
    }
}
fn setup_title(layout: &str) -> (Fixture, BackupSource, WorkerBackend, PathBuf) {
    let (f, _, backend) = setup();
    let root = f.root.parent().unwrap().join("nand/user/save");
    let (title, relative) = match layout {
        "legacy" => (
            "0100152000022000",
            "0000000000000000/00112233445566778899AABBCCDDEEFF/0100152000022000",
        ),
        "account" => (
            "0400486024DEC000",
            "account/00112233445566778899aabbccddeeff/0400486024DEC000/0",
        ),
        "device" => ("0100152000022000", "device/0100152000022000/0"),
        _ => unreachable!(),
    };
    let path = root.join(relative);
    std::fs::create_dir_all(path.join("nested")).unwrap();
    std::fs::write(path.join("nested/progress.dat"), b"local A").unwrap();
    std::fs::write(path.join(".hidden"), b"preserved hidden save").unwrap();
    let sibling = root
        .join("0000000000000000/11111111111111111111111111111111/0100AABBCCDD0000/progress.dat");
    std::fs::create_dir_all(sibling.parent().unwrap()).unwrap();
    std::fs::write(&sibling, b"another game's progress").unwrap();
    let source = BackupSource {
        id: format!("lichii:{title}"),
        name: "Synthetic Lichii title".into(),
        emulator: "Lichii".into(),
        kind: "DIR".into(),
        path,
        enabled: true,
        rating_companion: None,
        paired_store: None,
    };
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config
        .set_path_override(&source.id, Some(&source.path))
        .unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    (f, source, backend, sibling)
}
fn remote_title(f: &Fixture, source: &BackupSource, backend: &mut WorkerBackend) {
    let first = capture(f, source);
    sync(f, source, &first, backend).unwrap();
    std::fs::write(source.path.join("nested/progress.dat"), b"remote B").unwrap();
    let next = capture(f, source);
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        game_publication_action(f, &next, &source.id),
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
    .unwrap();
    std::fs::write(source.path.join("nested/progress.dat"), b"local A").unwrap();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
}
fn round_trip(layout: &str) {
    let (f, mut source, mut backend, sibling) = setup_title(if layout == "custom" {
        "account"
    } else {
        layout
    });
    if layout == "custom" {
        let view = crate::read_profile_target_settings(&f.root, PROFILE_KEY).unwrap();
        crate::edit_profile_target_settings(
            &f.root,
            PROFILE_KEY,
            f.root.parent().unwrap(),
            &view.revision,
            crate::TargetEdit::SaveCustom {
                id: None,
                name: "Custom Lichii".into(),
                emulator: "Lichii".into(),
                kind: crate::TargetKind::Dir,
                path: source.path.clone(),
                title_id: source.id.strip_prefix("lichii:").unwrap().into(),
            },
        )
        .unwrap();
        source.id = crate::read_profile_target_settings(&f.root, PROFILE_KEY)
            .unwrap()
            .custom_targets
            .into_iter()
            .find(|row| row.name == "Custom Lichii")
            .unwrap()
            .id;
    }
    remote_title(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let old_files = backend.drive.http.files.clone();
    let mut game = Game {
        source: source.clone(),
        sibling,
        starts: 0,
        change_layout: false,
    };
    let session = run(&f, &source, &binding, &mut backend, &mut game, &mut Closed).unwrap();
    assert_eq!(game.starts, 1);
    let records = jobs(&f);
    let (id, job) = records.first_key_value().unwrap();
    assert_eq!(job["status"], "completed");
    let retained = source.path.parent().unwrap().join(format!(
        ".saveborne-restore-{id}-0/original/nested/progress.dat"
    ));
    assert_eq!(std::fs::read(retained).unwrap(), b"local A");
    capture_exit(&f, &source, &session.session_id);
    assert_eq!(
        finish(&f, &source, &session.session_id, &mut backend)
            .unwrap()
            .state,
        "completed"
    );
    assert_eq!(
        std::fs::read(source.path.join("nested/progress.dat")).unwrap(),
        b"postgame C"
    );
    for (id, file) in old_files {
        assert_eq!(backend.drive.http.files[&id].bytes, file.bytes);
    }
}
#[test]
fn legacy_title_receives_before_play_and_uploads_after_exit() {
    round_trip("legacy");
}
#[test]
fn future_account_title_receives_before_play_and_uploads_after_exit() {
    round_trip("account");
}
#[test]
fn future_device_title_receives_before_play_and_uploads_after_exit() {
    round_trip("device");
}
#[test]
fn explicitly_declared_custom_title_keeps_its_identity_through_receive_and_upload() {
    round_trip("custom");
}
#[test]
fn newly_preferred_layout_during_staging_holds_launch_and_keeps_both_locations() {
    let (f, source, mut backend, sibling) = setup_title("legacy");
    remote_title(&f, &source, &mut backend);
    let binding = enabled(&f, &source);
    let old_files = backend.drive.http.files.clone();
    let mut game = Game {
        source: source.clone(),
        sibling,
        starts: 0,
        change_layout: true,
    };
    assert!(matches!(
        run(&f, &source, &binding, &mut backend, &mut game, &mut Closed),
        Err(LaunchExecutionError::Cloud(
            CloudProfileError::RestoreRequired
        ))
    ));
    assert_eq!(game.starts, 0);
    assert_eq!(
        std::fs::read(source.path.join("nested/progress.dat")).unwrap(),
        b"local A"
    );
    assert!(jobs(&f).is_empty());
    let future = crate::lichii_save::parse(&source.path)
        .unwrap()
        .root
        .join("account/ffeeddccbbaa99887766554433221100/0100152000022000/0/new.dat");
    assert_eq!(std::fs::read(future).unwrap(), b"new preferred location");
    for (id, file) in old_files {
        assert_eq!(backend.drive.http.files[&id].bytes, file.bytes);
    }
}
