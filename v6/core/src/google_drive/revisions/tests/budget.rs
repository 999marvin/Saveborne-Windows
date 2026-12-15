use super::*;
use crate::ConfigurationError;
#[test]
fn vault_storage_read_counts_provider_objects_without_writing_cloud_or_requiring_key_export() {
    let mut f = Fixture::new();
    prepare_profile_upload(&mut f, false);
    let mut backend = worker_backend(&f, f.drive());
    let before = backend.drive.http.files["august_backup"].bytes.len() as u64;
    let result = crate::cloud_budget::read_usage(
        &f.root,
        PROFILE_KEY,
        f.route.id(),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(result["used_bytes"], before);
    assert!(result["limit_bytes"].is_null());
    assert_eq!(result["route_id"], f.route.id());
    assert_eq!(backend.drive.http.posts, 0);
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.files.len(), 1);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert!(!config.recovery_key_export_recorded().unwrap());
    assert_eq!(*config.backup_key().unwrap(), *f.key);
}
#[test]
fn vault_storage_read_rejects_incomplete_provider_usage_without_a_placeholder_total() {
    let mut f = Fixture::new();
    prepare_profile_upload(&mut f, false);
    let mut backend = worker_backend(&f, f.drive());
    backend.drive.http.incomplete = true;
    assert!(matches!(
        crate::cloud_budget::read_usage(
            &f.root,
            PROFILE_KEY,
            f.route.id(),
            &AtomicBool::new(false),
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Drive(DriveError::IncompleteHistory))
    ));
    assert_eq!(backend.drive.http.posts, 0);
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.files.len(), 1);
}

fn set(
    f: &Fixture,
    backend: &mut WorkerBackend,
    limit: Option<u64>,
) -> Result<CloudProfileResult, CloudProfileError> {
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        CloudProfileAction::SetStorageBudget {
            route_id: f.route.id().into(),
            limit_bytes: limit,
        },
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
}
fn upload(
    f: &Fixture,
    backend: &mut WorkerBackend,
    id: &str,
) -> Result<CloudProfileResult, CloudProfileError> {
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        CloudProfileAction::UploadSnapshot {
            route_id: f.route.id().into(),
            snapshot_id: id.into(),
        },
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
}
#[test]
fn upload_budget_persists_without_network_or_key_changes() {
    let mut f = Fixture::new();
    prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, stale) = store.load(PROFILE_KEY).unwrap().unwrap();
    let key = config.backup_key().unwrap();
    set(&f, &mut backend, Some(2 * 1024 * 1024)).unwrap();
    let (saved, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        saved.cloud_storage_budget(f.route.id()).unwrap(),
        Some(2 * 1024 * 1024)
    );
    assert_eq!(*saved.backup_key().unwrap(), *key);
    assert!(matches!(
        store.save(&config, PROFILE_KEY, Some(&stale)),
        Err(ConfigurationError::Changed)
    ));
    assert!(set(&f, &mut backend, Some(0)).is_err());
    assert!(set(&f, &mut backend, Some(u64::MAX)).is_err());
    assert_eq!(
        store.load(PROFILE_KEY).unwrap().unwrap().1.sequence,
        revision.sequence
    );
    set(&f, &mut backend, None).unwrap();
    assert_eq!(
        store
            .load(PROFILE_KEY)
            .unwrap()
            .unwrap()
            .0
            .cloud_storage_budget(f.route.id())
            .unwrap(),
        None
    );
    assert_eq!(backend.connections, 0);
    assert_eq!(backend.drive.http.list_calls, 0);
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.posts, 0);
}
#[test]
fn upload_budget_holds_before_creating_remote_objects() {
    let mut f = Fixture::sized(true);
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let source_cipher = std::fs::read(&f.encrypted).unwrap();
    let old = backend.drive.http.files["august_backup"].bytes.clone();
    assert!(source_cipher.len() > 1048576);
    set(&f, &mut backend, Some(1048576)).unwrap();
    assert!(matches!(
        upload(&f, &mut backend, &id),
        Err(CloudProfileError::StorageBudgetExceeded)
    ));
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.posts, 0);
    assert_eq!(backend.drive.http.snapshots, 0);
    assert_eq!(backend.drive.http.files.len(), 1);
    assert_eq!(backend.drive.http.files["august_backup"].bytes, old);
    assert_eq!(std::fs::read(&f.encrypted).unwrap(), source_cipher);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .is_empty()
    );
}
#[test]
fn upload_budget_resume_counts_its_existing_file_once() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    set(&f, &mut backend, Some(1048576)).unwrap();
    upload(&f, &mut backend, &id).unwrap();
    let count = backend.drive.http.files.len();
    let bytes = backend
        .drive
        .vault_usage(None, &AtomicBool::new(false))
        .unwrap()
        .0;
    let mut filler = Entry::new(
        "other_backup",
        json!({"mimeType":"application/octet-stream","parents":["folder_1"]}),
        vec![],
    );
    filler.metadata["size"] = json!((1048576 - bytes).to_string());
    backend
        .drive
        .http
        .files
        .insert("other_backup".into(), filler);
    upload(&f, &mut backend, &id).unwrap();
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.files.len(), count + 1);
    assert_eq!(
        backend
            .drive
            .vault_usage(None, &AtomicBool::new(false))
            .unwrap()
            .0,
        1048576
    );
}
#[test]
fn upload_budget_incomplete_inventory_holds_without_uploading() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    set(&f, &mut backend, Some(1048576)).unwrap();
    backend.drive.http.incomplete = true;
    assert!(matches!(
        upload(&f, &mut backend, &id),
        Err(CloudProfileError::Drive(DriveError::IncompleteHistory))
    ));
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.snapshots, 0);
    assert_eq!(backend.drive.http.posts, 0);
}
#[test]
fn upload_budget_holds_revision_metadata_and_retains_its_pending_record() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    set(&f, &mut backend, Some(1048576)).unwrap();
    upload(&f, &mut backend, &id).unwrap();
    let bytes = backend
        .drive
        .vault_usage(None, &AtomicBool::new(false))
        .unwrap()
        .0;
    let mut filler = Entry::new(
        "other_backup",
        json!({"mimeType":"application/octet-stream","parents":["folder_1"]}),
        vec![],
    );
    filler.metadata["size"] = json!((1048576 - bytes).to_string());
    backend
        .drive
        .http
        .files
        .insert("other_backup".into(), filler);
    let count = backend.drive.http.files.len();
    let result = run_with_backend(
        &f.root,
        PROFILE_KEY,
        game_publication_action(&f, &id, "custom:fixture"),
        &AtomicBool::new(false),
        &mut |_| {},
        &mut backend,
    );
    assert!(matches!(
        result,
        Err(CloudProfileError::StorageBudgetExceeded)
    ));
    assert_eq!(backend.drive.http.files.len(), count);
    assert_eq!(backend.drive.http.posts, 0);
    assert_eq!(backend.drive.http.snapshots, 1);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        config
            .pending_drive_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        config.cloud_history(f.route.id()).unwrap().revision_count(),
        0
    );
}
