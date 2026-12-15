use super::*;

#[test]
fn quota_decodes_finite_and_over_limit_without_negative_free_space(){
    let quota=DriveStorageQuota::decode(serde_json::json!({"storageQuota":{"limit":"15000","usage":"2600"}})).unwrap();
    assert_eq!(quota.free,Some(12400));assert_eq!(quota.limit,Some(15000));
    assert_eq!(DriveStorageQuota::decode(serde_json::json!({"storageQuota":{"limit":"10","usage":"20"}})).unwrap().free,Some(0));
}
#[test]
fn quota_preserves_absent_limit_and_refuses_malformed_provider_numbers(){
    assert_eq!(DriveStorageQuota::decode(serde_json::json!({"storageQuota":{"usage":"20"}})).unwrap().limit,None);
    for quota in [serde_json::json!({"usage":"-1"}),serde_json::json!({"usage":"1","limit":200}),serde_json::json!({"usage":"18446744073709551615"})]{assert!(DriveStorageQuota::decode(serde_json::json!({"storageQuota":quota})).is_err());}
}
use serde_json::{Value, json};
use std::io::Cursor;
#[derive(Clone)]
struct Fake {
    account: &'static str,
    files: BTreeMap<String, Value>,
    reserved: u32,
    posts: u32,
    lose_ack: bool,
    hide_once: Option<String>,
    mode: u8,
    lists: u32,
}
fn response(code: u16, value: Value) -> Response {
    Response {
        status: code,
        headers: HeaderMap::new(),
        body: Box::new(Cursor::new(serde_json::to_vec(&value).unwrap())),
    }
}
fn folder(id: &str, name: &str) -> Value {
    json!({"id":id,"name":name,"mimeType":FOLDER,"trashed":false,"version":"1","ownedByMe":true,"capabilities":{"canAddChildren":true},"properties":{"saveborneFormat":FORMAT}})
}
impl Fake {
    fn new() -> Self {
        Self {
            account: "account_1",
            files: BTreeMap::from([("old_vault".into(), folder("old_vault", "Existing vault"))]),
            reserved: 0,
            posts: 0,
            lose_ack: false,
            hide_once: None,
            mode: 0,
            lists: 0,
        }
    }
}
impl Http for Fake {
    fn send(
        &mut self,
        method: &str,
        text: &str,
        token: &DriveAccessToken,
        _: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Response, DriveError> {
        assert!(token.0.as_str() == "synthetic-token");
        let url = approved_url(text).unwrap();
        let query: BTreeMap<_, _> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        match (method, url.path()) {
            ("GET", "/drive/v3/about") => {
                Ok(response(200, json!({"user":{"permissionId":self.account}})))
            }
            ("GET", "/drive/v3/files/generateIds") => {
                assert_eq!(query["count"], "1");
                assert_eq!(query["type"], "files");
                self.reserved += 1;
                Ok(response(
                    200,
                    json!({"ids":[format!("reserved_{}",self.reserved)]}),
                ))
            }
            ("GET", "/drive/v3/files") => {
                if query["q"].contains("revision-v1") {
                    return Ok(response(200, json!({"files":[],"incompleteSearch":false})));
                }
                assert!(query["q"].contains(FORMAT) && query["q"].contains(FOLDER));
                assert_eq!(query["spaces"], "drive");
                assert_eq!(query["corpora"], "user");
                self.lists += 1;
                let values: Vec<_> = self.files.values().cloned().collect();
                let page = match self.mode {
                    1 if !query.contains_key("pageToken") => {
                        json!({"files":[],"nextPageToken":"second","incompleteSearch":false})
                    }
                    2 => json!({"files":[],"nextPageToken":"repeated","incompleteSearch":false}),
                    3 => json!({"files":values,"incompleteSearch":true}),
                    4 => {
                        json!({"files":[values[0].clone(),values[0].clone()],"incompleteSearch":false})
                    }
                    _ => json!({"files":values,"incompleteSearch":false}),
                };
                Ok(response(200, page))
            }
            ("GET", path) if path.starts_with("/drive/v3/files/") => {
                let id = path.strip_prefix("/drive/v3/files/").unwrap();
                if self.hide_once.as_deref() == Some(id) {
                    self.hide_once = None;
                    return Ok(response(404, json!({})));
                }
                Ok(match self.files.get(id) {
                    Some(file) => response(200, file.clone()),
                    None => response(404, json!({})),
                })
            }
            ("POST", "/drive/v3/files") => {
                self.posts += 1;
                let mut value: Value = serde_json::from_slice(&body).unwrap();
                let id = value["id"].as_str().unwrap().to_owned();
                assert!(id.starts_with("reserved_"));
                assert_eq!(value["mimeType"], FOLDER);
                assert_eq!(value["properties"]["saveborneFormat"], FORMAT);
                if self.files.contains_key(&id) {
                    return Ok(response(409, json!({})));
                }
                value["trashed"] = json!(false);
                value["version"] = json!("1");
                value["capabilities"] = json!({"canAddChildren":true});
                value["ownedByMe"] = json!(true);
                self.files.insert(id.clone(), value.clone());
                if self.lose_ack {
                    self.lose_ack = false;
                    self.hide_once = Some(id);
                    return Err(DriveError::Unavailable);
                }
                Ok(response(200, value))
            }
            _ => panic!("Unexpected vault protocol operation"),
        }
    }
}
fn vaults() -> Vaults<Fake> {
    Vaults::connect(
        Fake::new(),
        "account_1",
        DriveAccessToken::new("synthetic-token".into()).unwrap(),
        &AtomicBool::new(false),
    )
    .unwrap()
}
struct ProfileFixture(std::path::PathBuf);
const PROFILE_KEY: &[u8] = &[b'5'; 64];
fn setup_profile(export: bool) -> ProfileFixture {
    let fixture = ProfileFixture::new();
    let store = crate::ConfigurationStore::open(&fixture.0).unwrap();
    let mut config = crate::SaveborneConfiguration::fresh().unwrap();
    let route = config
        .create_cloud_route(
            "google-drive".into(),
            "account_1".into(),
            "old_vault".into(),
        )
        .unwrap();
    config.select_cloud_route(route.id()).unwrap();
    store.save(&config, PROFILE_KEY, None).unwrap();
    if export {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(fixture.0.join("private-recovery.key"))
            .unwrap();
        crate::export_profile_recovery_key(&fixture.0, PROFILE_KEY, &mut file, true).unwrap();
    }
    fixture
}
struct SetupWorker {
    api: Vaults<Fake>,
    profile: std::path::PathBuf,
    connections: usize,
    refresh_changed: bool,
    edit_after_connect: bool,
    edit_after_create: bool,
    reject_history: bool,
    change_folder_after_history: bool,
}
impl SetupWorker {
    fn new(fixture: &ProfileFixture) -> Self {
        Self {
            api: vaults(),
            profile: fixture.0.clone(),
            connections: 0,
            refresh_changed: false,
            edit_after_connect: false,
            edit_after_create: false,
            reject_history: false,
            change_folder_after_history: false,
        }
    }
    fn edit(&self) -> Result<(), crate::CloudProfileError> {
        let store = crate::ConfigurationStore::open_existing(&self.profile)?;
        let (mut config, revision) = store.load(PROFILE_KEY)?.unwrap();
        config.set_enabled("fixture:concurrent-setting", true)?;
        store.save(&config, PROFILE_KEY, Some(&revision))?;
        Ok(())
    }
}
impl crate::profile_setup::SetupBackend for SetupWorker {
    fn refresh(
        &mut self,
        config: &mut crate::SaveborneConfiguration,
        account: &str,
        _: &AtomicBool,
    ) -> Result<bool, crate::CloudProfileError> {
        assert_eq!(account, "account_1");
        if self.refresh_changed {
            config.set_enabled("fixture:refreshed-account", true)?;
            self.refresh_changed = false;
            return Ok(true);
        }
        Ok(false)
    }
    fn connect(
        &mut self,
        account: &str,
        cancel: &AtomicBool,
    ) -> Result<(), crate::CloudProfileError> {
        assert_eq!(account, self.api.account);
        self.connections += 1;
        self.api.verify_account(cancel)?;
        if self.edit_after_connect {
            self.edit()?;
            self.edit_after_connect = false;
        }
        Ok(())
    }
    fn list(&mut self, cancel: &AtomicBool) -> Result<Vec<DriveVault>, crate::CloudProfileError> {
        self.api.list(cancel).map_err(Into::into)
    }
    fn prepare(
        &mut self,
        name: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVaultCreation, crate::CloudProfileError> {
        self.api.prepare(name, cancel).map_err(Into::into)
    }
    fn create(
        &mut self,
        intent: &DriveVaultCreation,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, crate::CloudProfileError> {
        let store = crate::ConfigurationStore::open_existing(&self.profile)?;
        let (config, _) = store.load(PROFILE_KEY)?.unwrap();
        assert!(
            config
                .drive_vault_creations()?
                .get(&intent.storage_id())
                .is_some_and(|r| r.intent == *intent)
        );
        let result = self.api.create(intent, cancel)?;
        if self.edit_after_create {
            self.edit()?;
            self.edit_after_create = false;
        }
        Ok(result)
    }
    fn verify(
        &mut self,
        id: &str,
        cancel: &AtomicBool,
    ) -> Result<DriveVault, crate::CloudProfileError> {
        self.api.verify(id, cancel).map_err(Into::into)
    }
    fn history(
        &mut self,
        route: &CloudSyncRoute,
        previous: &crate::CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<crate::VerifiedDriveHistory, crate::CloudProfileError> {
        if self.reject_history {
            return Err(DriveError::VerificationFailed.into());
        }
        let mut drive = Drive::connect(
            self.api.http.clone(),
            route,
            DriveAccessToken::new("synthetic-token".into()).unwrap(),
            cancel,
        )?;
        let result = drive.discover_revisions(previous, key, cancel, progress)?;
        if self.change_folder_after_history {
            self.api.http.files.get_mut(route.vault_identity()).unwrap()["version"] = json!("2");
            self.change_folder_after_history = false;
        }
        Ok(result)
    }
}
fn run_setup(
    fixture: &ProfileFixture,
    backend: &mut SetupWorker,
    operation: crate::GoogleSetupOperation,
) -> Result<crate::GoogleSetupResult, crate::CloudProfileError> {
    crate::profile_setup::setup_with_backend(
        &fixture.0,
        PROFILE_KEY,
        "account_1",
        operation,
        &AtomicBool::new(false),
        &mut |_| {},
        backend,
    )
}
#[test]
fn setup_worker_prepares_resumes_creates_and_selects_only_after_history_verification() {
    use crate::GoogleSetupOperation::*;
    let fixture = setup_profile(true);
    let mut backend = SetupWorker::new(&fixture);
    backend.refresh_changed = true;
    let store = crate::ConfigurationStore::open_existing(&fixture.0).unwrap();
    let (before, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let backup = before.backup_key().unwrap();
    let prior = before.selected_cloud_route().unwrap().unwrap();
    let prepared = run_setup(
        &fixture,
        &mut backend,
        PrepareVault {
            name: "Saveborne new vault".into(),
        },
    )
    .unwrap();
    let id = prepared.items[0].folder_id.clone();
    assert_eq!(backend.api.http.posts, 0);
    assert_eq!(prepared.selected_route_id.as_deref(), Some(prior.id()));
    let listed = run_setup(&fixture, &mut backend, ListVaults { offset: 0 }).unwrap();
    assert!(
        listed
            .items
            .iter()
            .any(|v| v.folder_id == id && v.status == "prepared")
    );
    backend.api.http.lose_ack = true;
    assert!(matches!(
        run_setup(
            &fixture,
            &mut backend,
            CreateVault {
                folder_id: id.clone()
            }
        ),
        Err(crate::CloudProfileError::Drive(
            DriveError::PublicationUncertain
        ))
    ));
    let created = run_setup(
        &fixture,
        &mut backend,
        CreateVault {
            folder_id: id.clone(),
        },
    )
    .unwrap();
    assert_eq!(created.items[0].status, "created");
    assert_eq!(backend.api.http.posts, 1);
    assert_eq!(created.selected_route_id.as_deref(), Some(prior.id()));
    let selected = run_setup(
        &fixture,
        &mut backend,
        SelectVault {
            folder_id: id.clone(),
        },
    )
    .unwrap();
    assert_eq!(selected.history_revisions, Some(0));
    let (config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        config
            .selected_cloud_route()
            .unwrap()
            .unwrap()
            .vault_identity(),
        id
    );
    assert!(config.cloud_route(prior.id()).unwrap().is_some());
    assert!(config.backup_key().unwrap().as_slice() == backup.as_slice());
    assert_eq!(config.enabled("fixture:refreshed-account"), Some(true));
    run_setup(&fixture, &mut backend, SelectVault { folder_id: id }).unwrap();
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    assert_eq!(backend.api.http.posts, 1);
}
#[test]
fn setup_worker_holds_bad_history_folder_changes_and_concurrent_settings_without_switching_routes()
{
    use crate::GoogleSetupOperation::*;
    let fixture = setup_profile(true);
    let mut backend = SetupWorker::new(&fixture);
    let store = crate::ConfigurationStore::open_existing(&fixture.0).unwrap();
    backend.api.http.files.insert(
        "another_vault".into(),
        folder("another_vault", "Another vault"),
    );
    let (before, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let prior = before.selected_cloud_route().unwrap().unwrap();
    backend.reject_history = true;
    assert!(
        run_setup(
            &fixture,
            &mut backend,
            SelectVault {
                folder_id: "another_vault".into()
            }
        )
        .is_err()
    );
    backend.reject_history = false;
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    backend.change_folder_after_history = true;
    assert!(matches!(
        run_setup(
            &fixture,
            &mut backend,
            SelectVault {
                folder_id: "another_vault".into()
            }
        ),
        Err(crate::CloudProfileError::Drive(DriveError::HistoryChanged))
    ));
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    backend.edit_after_connect = true;
    assert!(matches!(
        run_setup(
            &fixture,
            &mut backend,
            PrepareVault {
                name: "Must not be reserved".into()
            }
        ),
        Err(crate::CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    let (current, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        current.selected_cloud_route().unwrap().unwrap().id(),
        prior.id()
    );
    assert_eq!(current.enabled("fixture:concurrent-setting"), Some(true));
    assert_eq!(backend.api.http.reserved, 0);
    assert_eq!(backend.api.http.posts, 0);
}
#[test]
fn setup_worker_recovers_verified_folder_after_completion_cas_failure_and_keeps_newer_settings() {
    use crate::GoogleSetupOperation::*;
    let fixture = setup_profile(true);
    let mut backend = SetupWorker::new(&fixture);
    let id = run_setup(
        &fixture,
        &mut backend,
        PrepareVault {
            name: "Durable folder".into(),
        },
    )
    .unwrap()
    .items[0]
        .folder_id
        .clone();
    backend.edit_after_create = true;
    assert!(matches!(
        run_setup(
            &fixture,
            &mut backend,
            CreateVault {
                folder_id: id.clone()
            }
        ),
        Err(crate::CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    assert_eq!(backend.api.http.posts, 1);
    run_setup(&fixture, &mut backend, CreateVault { folder_id: id }).unwrap();
    assert_eq!(backend.api.http.posts, 1);
    let (config, _) = crate::ConfigurationStore::open_existing(&fixture.0)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(config.enabled("fixture:concurrent-setting"), Some(true));
    assert!(
        config
            .pending_drive_vault_creations("account_1")
            .unwrap()
            .is_empty()
    );
}
#[test]
fn setup_worker_without_key_file_pages_large_escaped_names_within_native_output_limit() {
    use crate::GoogleSetupOperation::*;
    let fixture = setup_profile(false);
    let mut backend = SetupWorker::new(&fixture);
    for i in 0..18 {
        let id = format!("vault_{i:02}");
        backend
            .api
            .http
            .files
            .insert(id.clone(), folder(&id, &"\"".repeat(1024)));
    }
    let result = run_setup(&fixture, &mut backend, ListVaults { offset: 0 }).unwrap();
    assert_eq!(result.items.len(), 16);
    assert_eq!(result.next_offset, Some(16));
    assert!(crate::native_json::utf16_result(&result, 65536).is_ok());
    let second = run_setup(&fixture, &mut backend, ListVaults { offset: 16 }).unwrap();
    assert_eq!(second.items.len(), 3);
    assert_eq!(second.next_offset, None);
    assert_eq!(backend.api.http.posts, 0);
}
impl ProfileFixture {
    fn new() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let nonce: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-vault-profile-fixture-{nonce}"));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for ProfileFixture {
    fn drop(&mut self) {
        assert_eq!(
            std::fs::canonicalize(&self.0).unwrap(),
            std::fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.0.file_name().unwrap())
        );
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("saveborne-vault-profile-fixture-")
        );
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn protected_vault_preparation_reloads_and_acknowledges_creation_without_redirecting_routes_or_changing_keys()
 {
    let fixture = ProfileFixture::new();
    let store = crate::ConfigurationStore::open(&fixture.0).unwrap();
    let key = [b'3'; 64];
    let mut config = crate::SaveborneConfiguration::fresh().unwrap();
    let backup = config.backup_key().unwrap();
    let original = config
        .create_cloud_route(
            "google-drive".into(),
            "account_1".into(),
            "prior_folder".into(),
        )
        .unwrap();
    let cancel = AtomicBool::new(false);
    let mut api = vaults();
    let intent = api.prepare("Saveborne new vault", &cancel).unwrap();
    config.remember_drive_vault_creation(&intent).unwrap();
    store.save(&config, &key, None).unwrap();
    drop(config);
    let (mut current, revision) = store.load(&key).unwrap().unwrap();
    let pending = current.pending_drive_vault_creations("account_1").unwrap();
    assert_eq!(pending.len(), 1);
    assert!(
        current
            .pending_drive_vault_creations("other_account")
            .unwrap()
            .is_empty()
    );
    let mut changed = pending[0].clone();
    changed.name = "Different name".into();
    assert_eq!(
        current.remember_drive_vault_creation(&changed),
        Err(crate::ConfigurationError::Changed)
    );
    assert_eq!(api.http.posts, 0);
    let completed = api.create(&pending[0], &cancel).unwrap();
    current
        .acknowledge_drive_vault_creation(&completed)
        .unwrap();
    store.save(&current, &key, Some(&revision)).unwrap();
    let (mut loaded, _) = store.load(&key).unwrap().unwrap();
    assert!(
        loaded
            .pending_drive_vault_creations("account_1")
            .unwrap()
            .is_empty()
    );
    loaded.acknowledge_drive_vault_creation(&completed).unwrap();
    assert!(loaded.backup_key().unwrap().as_slice() == backup.as_slice());
    assert_eq!(
        loaded
            .cloud_route(original.id())
            .unwrap()
            .unwrap()
            .vault_identity(),
        "prior_folder"
    );
    assert_eq!(api.http.posts, 1);
    assert_eq!(
        api.http.files["old_vault"],
        folder("old_vault", "Existing vault")
    );
}
#[test]
fn reserved_folder_creation_survives_lost_ack_and_serialized_restart_without_changing_existing_folders()
 {
    let cancel = AtomicBool::new(false);
    let mut api = vaults();
    let before = api.http.files["old_vault"].clone();
    let intent = api.prepare("Saveborne – handheld", &cancel).unwrap();
    assert_eq!(api.http.posts, 0);
    let serialized = serde_json::to_vec(&intent).unwrap();
    drop(intent);
    let restored: DriveVaultCreation = serde_json::from_slice(&serialized).unwrap();
    api.http.lose_ack = true;
    assert!(matches!(
        api.create(&restored, &cancel),
        Err(DriveError::PublicationUncertain)
    ));
    assert_eq!(api.http.posts, 1);
    let created = api.create(&restored, &cancel).unwrap();
    assert_eq!(created.folder_id(), restored.folder_id());
    assert_eq!(created.account_identity(), "account_1");
    assert_eq!(created.name(), "Saveborne – handheld");
    assert_eq!(api.http.posts, 1);
    assert_eq!(api.http.files.len(), 2);
    assert_eq!(api.http.files["old_vault"], before);
    assert!(api.create(&restored, &cancel).is_ok());
    assert_eq!(api.http.posts, 1);
    assert!(!serde_json::to_string(&created).unwrap().contains("token"));
}
#[test]
fn folder_discovery_handles_empty_intermediate_pages_and_rejects_incomplete_or_looping_observations()
 {
    let cancel = AtomicBool::new(false);
    let mut api = vaults();
    api.http.mode = 1;
    let found = api.list(&cancel).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].folder_id(), "old_vault");
    assert_eq!(api.http.lists, 2);
    for mode in [2, 3, 4] {
        api.http.mode = mode;
        assert!(api.list(&cancel).is_err());
    }
    assert_eq!(api.http.posts, 0);
    assert_eq!(api.http.reserved, 0);
}
#[test]
fn wrong_accounts_unwritable_shortcuts_shared_drives_and_modified_preparations_never_create_or_change_folders()
 {
    let cancel = AtomicBool::new(false);
    let mut api = vaults();
    let intent = api.prepare("Safe new folder", &cancel).unwrap();
    api.http.account = "other_account";
    assert!(matches!(
        api.create(&intent, &cancel),
        Err(DriveError::IdentityChanged)
    ));
    api.http.account = "account_1";
    for (field, value) in [
        ("trashed", json!(true)),
        ("mimeType", json!("application/vnd.google-apps.shortcut")),
        ("capabilities", json!({"canAddChildren":false})),
        ("driveId", json!("shared_drive")),
        ("ownedByMe", json!(false)),
        ("version", json!("0")),
    ] {
        let mut candidate = folder("old_vault", "Existing vault");
        candidate[field] = value;
        api.http.files.insert("old_vault".into(), candidate);
        assert!(api.verify("old_vault", &cancel).is_err());
    }
    let mut existing = folder(intent.folder_id(), intent.name());
    existing["name"] = json!("Unrelated renamed folder");
    api.http.files.insert(intent.folder_id().into(), existing);
    assert!(matches!(
        api.create(&intent, &cancel),
        Err(DriveError::IdentityChanged)
    ));
    assert_eq!(api.http.posts, 0);
    assert!(api.prepare("\n", &cancel).is_err());
    assert!(api.verify("root", &cancel).is_err());
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        api.create(&intent, &cancel),
        Err(DriveError::Cancelled)
    ));
    assert_eq!(api.http.posts, 0);
}
