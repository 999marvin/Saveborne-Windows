use super::*;
fn capture(f: &Fixture) -> crate::LocalSnapshot {
    let primary = f.root.join("saves/rksys.dat");
    let rating = f.root.join("saves/RRRating.pul");
    if !primary.exists() {
        std::fs::write(&primary, b"synthetic paired profile").unwrap();
    }
    if !rating.exists() {
        std::fs::write(&rating, vec![7u8; 1640]).unwrap();
    }
    crate::create_local_snapshot(
        &f.root.join("Backups"),
        &[BackupSource {
            id: "dolphin:retrorewind".into(),
            name: "Paired fixture".into(),
            emulator: "Recompilation".into(),
            kind: "FILE".into(),
            path: primary,
            enabled: true,
            rating_companion: Some(rating),
            paired_store: None,
        }],
        SnapshotMetadata {
            created_at: "2026-12-03T19:00:00Z".into(),
            device: "Synthetic PC".into(),
            app_version: "Test".into(),
        },
        &f.key,
        &AtomicBool::new(false),
    )
    .unwrap()
}
fn prepare(f: &mut Fixture) -> (String, crate::SnapshotGroup, BTreeMap<String, String>) {
    // Establish the synthetic profile and key-copy receipt using the existing
    // single-snapshot fixture, then capture the real encrypted required group.
    prepare_profile_upload(f, true);
    let snapshot = capture(f);
    let signatures = snapshot
        .targets
        .iter()
        .map(|t| (t.id.clone(), t.content_signature.clone()))
        .collect();
    (snapshot.id, snapshot.required_groups[0].clone(), signatures)
}
fn expected(
    group: &crate::SnapshotGroup,
    heads: &BTreeSet<String>,
) -> BTreeMap<String, BTreeSet<String>> {
    group
        .targets
        .iter()
        .map(|id| (id.clone(), heads.clone()))
        .collect()
}
fn run(
    f: &Fixture,
    id: &str,
    heads: BTreeMap<String, BTreeSet<String>>,
    backend: &mut WorkerBackend,
) -> Result<CloudProfileResult, CloudProfileError> {
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(f, id, heads),
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
}
#[test]
fn paired_publication_retries_one_complete_revision_without_false_baselines() {
    let mut f = Fixture::new();
    let (id, group, signatures) = prepare(&mut f);
    let mut backend = worker_backend(&f, f.drive());
    let heads = expected(&group, &BTreeSet::new());
    let old_blob = std::fs::read(&f.encrypted).unwrap();
    let key = f.config.backup_key().unwrap();
    let first = run(&f, &id, heads.clone(), &mut backend).unwrap();
    assert_eq!(first.published_this_run, 1);
    assert_eq!(first.history_revisions, 1);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let history = config.cloud_history(f.route.id()).unwrap();
    assert_eq!(
        history
            .plan_group(&group, Some(&signatures))
            .unwrap()
            .action,
        SyncAction::Identical
    );
    for id in &group.targets {
        assert!(matches!(
            history.plan(id, None),
            Err(crate::CloudHistoryError::RequiredGroup)
        ));
    }
    let mut changed = signatures.clone();
    changed.insert(group.targets[0].clone(), "e".repeat(64));
    assert_eq!(
        history.plan_group(&group, Some(&changed)).unwrap().action,
        SyncAction::Conflict
    );
    let retry = run(&f, &id, heads, &mut backend).unwrap();
    assert_eq!(retry.published_this_run, 0);
    assert_eq!(retry.verified_snapshot_file, first.verified_snapshot_file);
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(std::fs::read(&f.encrypted).unwrap(), old_blob);
    assert_eq!(config.backup_key().unwrap().as_slice(), key.as_slice());
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}
#[test]
fn paired_lost_ack_recovers_and_incoherent_expectations_or_disabled_members_never_create() {
    let mut f = Fixture::new();
    let (id, group, _) = prepare(&mut f);
    let mut backend = worker_backend(&f, f.drive());
    let heads = expected(&group, &BTreeSet::new());
    let mut bad = heads.clone();
    bad.insert(group.targets[0].clone(), BTreeSet::from(["f".repeat(64)]));
    assert!(matches!(
        run(&f, &id, bad, &mut backend),
        Err(CloudProfileError::InvalidAction)
    ));
    assert_eq!(backend.connections, 0);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_enabled(&group.targets[1], false).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    assert!(matches!(
        run(&f, &id, heads.clone(), &mut backend),
        Err(CloudProfileError::InvalidAction)
    ));
    assert_eq!(backend.connections, 0);
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_enabled(&group.targets[1], true).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    backend.drive.http.lose_ack = true;
    assert!(matches!(
        run(&f, &id, heads.clone(), &mut backend),
        Err(CloudProfileError::Drive(DriveError::PublicationUncertain))
    ));
    assert_eq!(
        store
            .load(PROFILE_KEY)
            .unwrap()
            .unwrap()
            .0
            .pending_drive_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    let retry = run(&f, &id, heads, &mut backend).unwrap();
    assert_eq!(retry.history_revisions, 1);
    assert_eq!(retry.remaining_publications, 0);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
}
#[test]
fn paired_child_preserves_both_members_and_historical_single_half_cannot_be_published() {
    let mut f = Fixture::new();
    let (id, group, original) = prepare(&mut f);
    let mut backend = worker_backend(&f, f.drive());
    run(&f, &id, expected(&group, &BTreeSet::new()), &mut backend).unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let mut history = config.cloud_history(f.route.id()).unwrap();
    let heads = history.frontier();
    // Fixture-only verified completion of both synthetic sides. Production
    // publication must not manufacture this synchronization acknowledgement.
    history
        .record_group_verified(&group, &heads, &original, &original, &original)
        .unwrap();
    config.set_cloud_history(f.route.id(), &history).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    std::fs::write(
        f.root.join("saves/rksys.dat"),
        b"new synthetic paired profile",
    )
    .unwrap();
    let child = capture(&f);
    let result = run(&f, &child.id, expected(&group, &heads), &mut backend).unwrap();
    assert_eq!(result.history_revisions, 2);
    assert_eq!(backend.drive.http.snapshots, 2);
    assert_eq!(backend.drive.http.posts, 2);
    let history = store
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .cloud_history(f.route.id())
        .unwrap();
    let frontier = history.frontier();
    assert_eq!(frontier.len(), 1);
    assert_eq!(
        history
            .revision(frontier.first().unwrap())
            .unwrap()
            .parents(),
        &heads
    );
    let partial = crate::create_local_snapshot(
        &f.root.join("Backups"),
        &[BackupSource {
            id: group.targets[1].clone(),
            name: "Synthetic old single half".into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            path: f.root.join("saves/RRRating.pul"),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        }],
        SnapshotMetadata {
            created_at: "2026-12-03T19:00:01Z".into(),
            device: "Fixture".into(),
            app_version: "Test".into(),
        },
        &f.key,
        &AtomicBool::new(false),
    )
    .unwrap();
    let before = store.load(PROFILE_KEY).unwrap().unwrap().1;
    assert!(matches!(
        run(
            &f,
            &partial.id,
            BTreeMap::from([(group.targets[1].clone(), frontier)]),
            &mut backend
        ),
        Err(CloudProfileError::Drive(DriveError::History(
            crate::CloudHistoryError::RequiredGroup
        )))
    ));
    assert_eq!(backend.drive.http.snapshots, 2);
    assert_eq!(backend.drive.http.posts, 2);
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, before);
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}
#[test]
fn history_download_checks_actual_group_and_signatures_not_only_outer_blob_authentication() {
    let mut f = Fixture::new();
    let (id, group, _) = prepare(&mut f);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    run(&f, &id, expected(&group, &BTreeSet::new()), &mut backend).unwrap();
    let history = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0
        .cloud_history(f.route.id())
        .unwrap();
    let observed = backend
        .drive
        .discover_revisions(&history, &f.key, &cancel, &mut |_| {})
        .unwrap();
    let node = history.frontier().first().unwrap().clone();
    let spool = f.root.join("group-download");
    std::fs::create_dir(&spool).unwrap();
    let good = backend
        .drive
        .download_revision_snapshot(&observed, &node, &spool, &f.key, &cancel, &mut |_| {})
        .unwrap();
    drop(good);
    assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
    // Test-only constructor deliberately models authenticated metadata produced
    // by a buggy peer. Production constructors always derive from the payload.
    let snapshot = crate::local_snapshot_history(&f.root.join("Backups"))
        .unwrap()
        .snapshots
        .into_iter()
        .find(|s| s.id == id)
        .unwrap();
    let config = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap()
        .0;
    let receipt = config
        .drive_snapshot_publications()
        .unwrap()
        .into_values()
        .find_map(|r| r.complete)
        .unwrap();
    for remove_group in [false, true] {
        let mut snapshot = snapshot.clone();
        if remove_group {
            snapshot.required_groups.clear();
            snapshot.format_schema = 1;
        } else {
            snapshot.targets[0].content_signature = "f".repeat(64);
        }
        let invalid = CloudRevision::from_snapshot(
            &f.route,
            &receipt,
            &snapshot,
            BTreeSet::new(),
            "9".repeat(64),
        )
        .unwrap();
        let intent = backend
            .drive
            .prepare_revision(&invalid, &f.key, &cancel, &mut |_| {})
            .unwrap();
        backend
            .drive
            .publish_revision(&intent, &f.key, &cancel, &mut |_| {})
            .unwrap();
        let observed = backend
            .drive
            .discover_revisions(&history, &f.key, &cancel, &mut |_| {})
            .unwrap();
        assert!(matches!(
            backend.drive.download_revision_snapshot(
                &observed,
                invalid.id(),
                &spool,
                &f.key,
                &cancel,
                &mut |_| {}
            ),
            Err(DriveError::History(
                crate::CloudHistoryError::SnapshotMismatch
            ))
        ));
        assert_eq!(std::fs::read_dir(&spool).unwrap().count(), 0);
    }
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}
