use super::*;
use crate::profile_cloud::{CloudBackend, run_with_backend};
use crate::{
    BackupSource, ConfigurationStore, SaveborneConfiguration, SnapshotMetadata, SyncAction,
};
use crate::{
    CloudProfileAction, CloudProfileError, CloudProfileResult, GoogleOAuthClient,
    run_profile_cloud_job,
};
use serde_json::{Value, json};
use std::io::Cursor;
mod groups;
mod read_cache;
mod budget;
mod sync;
mod local_resolution;
#[cfg(feature="experimental-restore")]
mod cloud_resolution;
mod lifecycle;
#[cfg(feature="experimental-restore")]
mod device_roundtrip;
mod launch_settings;

#[derive(Clone)]
struct Entry {
    metadata: Value,
    bytes: Vec<u8>,
}
impl Entry {
    fn new(id: &str, mut metadata: Value, bytes: Vec<u8>) -> Self {
        metadata["id"] = json!(id);
        metadata["size"] = json!(bytes.len().to_string());
        metadata["sha256Checksum"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        metadata["trashed"] = json!(false);
        metadata["version"] = json!("1");
        Self { metadata, bytes }
    }
}
struct Session {
    id: String,
    metadata: Value,
    total: usize,
    bytes: Vec<u8>,
}
#[derive(Default)]
struct FakeHttp {
    omit_completed_snapshot_digest:bool,
    snapshot_metadata_after_read:Option<Value>,
    revision_reads:usize,
    unstable_catalog_rounds:usize,
    files: BTreeMap<String, Entry>,
    session: Option<Session>,
    allocated: BTreeSet<String>,
    reserved: usize,
    snapshots: usize,
    snapshot_puts: usize,
    snapshot_probes: usize,
    expire_session: bool,
    corrupt_snapshot: bool,
    lose_snapshot_ack: bool,
    completed_session: Option<String>,
    posts: usize,
    lose_ack: bool,
    hide_once: Option<String>,
    force_conflict: bool,
    empty_page: bool,
    incomplete: bool,
    repeated_token: bool,
    change_second_catalog: bool,
    bump_version_second_catalog: bool,
    list_rounds: usize,
    list_calls: usize,
    corrupt_doc: bool,
}
fn response(code: u16, value: Value) -> Response {
    Response {
        status: code,
        headers: HeaderMap::new(),
        body: Box::new(Cursor::new(serde_json::to_vec(&value).unwrap())),
    }
}
fn blob(bytes: Vec<u8>) -> Response {
    Response {
        status: 200,
        headers: HeaderMap::new(),
        body: Box::new(Cursor::new(bytes)),
    }
}
fn find(bytes: &[u8], needle: &[u8]) -> usize {
    bytes
        .windows(needle.len())
        .position(|p| p == needle)
        .unwrap()
}
impl Http for FakeHttp {
    fn send(
        &mut self,
        method: &str,
        text: &str,
        token: &DriveAccessToken,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<Response, DriveError> {
        assert!(token.0.as_str() == "synthetic-bearer");
        let url = approved_url(text).unwrap();
        let query: BTreeMap<_, _> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        match (method, url.path()) {
            ("GET", "/drive/v3/about") => {
                Ok(response(200, json!({"user":{"permissionId":"account_1"}})))
            }
            ("GET", "/drive/v3/files/folder_1") => Ok(response(
                200,
                json!({"id":"folder_1","mimeType":"application/vnd.google-apps.folder","trashed":false,"capabilities":{"canAddChildren":true}}),
            )),
            ("GET", "/drive/v3/files/generateIds") => {
                assert_eq!(query["count"], "1");
                assert_eq!(query["space"], "drive");
                assert_eq!(query["type"], "files");
                self.reserved += 1;
                let id = format!("reserved_{}", self.reserved);
                self.allocated.insert(id.clone());
                Ok(response(200, json!({"ids":[id]})))
            }
            ("GET", "/drive/v3/files") => {
                self.list_calls += 1;
                if !query["q"].contains("properties has") {
                    assert_eq!(query["q"],"'folder_1' in parents and trashed = false");
                    assert_eq!(query["pageSize"],"100");
                    let files:Vec<_>=self.files.values().map(|e|e.metadata.clone()).collect();
                    return Ok(response(200,json!({"files":files,"incompleteSearch":self.incomplete})));
                }
                assert!(
                    query["q"].contains("'folder_1' in parents")
                        && query["q"].contains("properties has")
                );
                assert_eq!(query["spaces"], "drive");
                assert_eq!(query["corpora"], "user");
                assert_eq!(query["pageSize"], "50");
                assert!(query["fields"].contains("incompleteSearch"));
                if self.empty_page && !query.contains_key("pageToken") {
                    return Ok(response(
                        200,
                        json!({"files":[],"nextPageToken":"fixture_next","incompleteSearch":self.incomplete}),
                    ));
                }
                if self.empty_page {
                    assert_eq!(query["pageToken"], "fixture_next");
                }
                let mut files: Vec<Value> = self
                    .files
                    .values()
                    .filter(|e| e.metadata["properties"]["saveborneFormat"] == "revision-v1")
                    .map(|e| e.metadata.clone())
                    .collect();
                if self.unstable_catalog_rounds>0{for file in &mut files{file["version"]=json!((self.list_rounds.min(self.unstable_catalog_rounds)+1).to_string());}}
                if self.change_second_catalog && self.list_rounds >= 1 {
                    files.clear();
                }
                if self.bump_version_second_catalog && self.list_rounds >= 1 {
                    for file in &mut files {
                        file["version"] = json!("2");
                    }
                }
                if self.repeated_token {
                    return Ok(response(
                        200,
                        json!({"files":files,"nextPageToken":"repeated","incompleteSearch":false}),
                    ));
                }
                self.list_rounds += 1;
                Ok(response(
                    200,
                    json!({"files":files,"incompleteSearch":self.incomplete}),
                ))
            }
            ("GET", path) if path.starts_with("/drive/v3/files/") => {
                let id = path.strip_prefix("/drive/v3/files/").unwrap();
                if self.hide_once.as_deref() == Some(id) {
                    self.hide_once = None;
                    return Ok(response(
                        404,
                        json!({"error":"synthetic missing acknowledgement"}),
                    ));
                }
                let Some(entry) = self.files.get(id) else {
                    return Ok(response(404, json!({})));
                };
                if query.get("alt").map(String::as_str) == Some("media") {
                    if entry.metadata["properties"]["saveborneFormat"]=="revision-v1"{self.revision_reads+=1;}
                    let mut data = entry.bytes.clone();
                    if self.corrupt_doc
                        && entry.metadata["properties"]["saveborneFormat"] == "revision-v1"
                    {
                        let index = data.len() - 1;
                        data[index] ^= 1;
                    }
                    if self.corrupt_snapshot
                        && entry.metadata["properties"]["saveborneFormat"] == "snapshot-v1"
                    {
                        let index = data.len() - 1;
                        data[index] ^= 1;
                    }
                    if entry.metadata["properties"]["saveborneFormat"]=="snapshot-v1" {
                        if let Some(patch)=self.snapshot_metadata_after_read.take(){
                            let metadata=self.files.get_mut(id).unwrap().metadata.as_object_mut().unwrap();
                            for(key,value)in patch.as_object().unwrap(){if value.is_null(){metadata.remove(key);}else{metadata.insert(key.clone(),value.clone());}}
                        }
                    }
                    Ok(blob(data))
                } else {
                    Ok(response(200, entry.metadata.clone()))
                }
            }
            ("POST", "/upload/drive/v3/files") if query["uploadType"] == "resumable" => {
                self.snapshots += 1;
                let metadata: Value = serde_json::from_slice(&body).unwrap();
                let id = metadata["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("snapshot_{}", self.snapshots));
                if metadata["id"].is_string() {
                    assert!(self.allocated.contains(&id));
                }
                if self.files.contains_key(&id) {
                    return Ok(response(409, json!({})));
                }
                let total = headers
                    .iter()
                    .find(|(k, _)| *k == "X-Upload-Content-Length")
                    .unwrap()
                    .1
                    .parse()
                    .unwrap();
                self.session = Some(Session {
                    id,
                    metadata,
                    total,
                    bytes: vec![],
                });
                let mut out = response(200, json!({}));
                out.headers.insert("Location",HeaderValue::from_static("https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable&upload_id=fixture"));
                Ok(out)
            }
            ("PUT", "/upload/drive/v3/files") => {
                if self.expire_session {
                    self.expire_session = false;
                    self.session = None;
                    return Ok(response(404, json!({})));
                }
                if self.session.is_none() {
                    return Ok(response(
                        200,
                        self.files[self.completed_session.as_ref().unwrap()]
                            .metadata
                            .clone(),
                    ));
                }
                let session = self.session.as_mut().unwrap();
                let range = &headers
                    .iter()
                    .find(|(k, _)| *k == "Content-Range")
                    .unwrap()
                    .1;
                let span = range
                    .strip_prefix("bytes ")
                    .unwrap()
                    .split_once('/')
                    .unwrap();
                assert_eq!(span.1.parse::<usize>().unwrap(), session.total);
                if span.0 == "*" {
                    self.snapshot_probes += 1;
                    assert!(body.is_empty());
                    let mut out = response(308, json!({}));
                    if !session.bytes.is_empty() {
                        out.headers.insert(
                            "Range",
                            HeaderValue::from_str(&format!("bytes=0-{}", session.bytes.len() - 1))
                                .unwrap(),
                        );
                    }
                    return Ok(out);
                }
                self.snapshot_puts += 1;
                let (start, end) = span.0.split_once('-').unwrap();
                assert_eq!(start.parse::<usize>().unwrap(), session.bytes.len());
                assert_eq!(
                    end.parse::<usize>().unwrap() + 1,
                    session.bytes.len() + body.len()
                );
                session.bytes.extend(body);
                if session.bytes.len() < session.total {
                    let mut out = response(308, json!({}));
                    out.headers.insert(
                        "Range",
                        HeaderValue::from_str(&format!("bytes=0-{}", session.bytes.len() - 1))
                            .unwrap(),
                    );
                    return Ok(out);
                }
                assert_eq!(session.bytes.len(), session.total);
                let session = self.session.take().unwrap();
                let entry = Entry::new(&session.id, session.metadata, session.bytes);
                let mut metadata = entry.metadata.clone();
                if self.omit_completed_snapshot_digest{metadata.as_object_mut().unwrap().remove("sha256Checksum");}
                self.completed_session = Some(session.id.clone());
                self.files.insert(session.id, entry);
                if self.lose_snapshot_ack {
                    self.lose_snapshot_ack = false;
                    return Err(DriveError::Unavailable);
                }
                Ok(response(200, metadata))
            }
            ("POST", "/upload/drive/v3/files") if query["uploadType"] == "multipart" => {
                self.posts += 1;
                let content_type = &headers
                    .iter()
                    .find(|(k, _)| *k == "Content-Type")
                    .unwrap()
                    .1;
                let boundary = content_type
                    .strip_prefix("multipart/related; boundary=")
                    .unwrap();
                assert!(
                    body.starts_with(
                        format!(
                            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n"
                        )
                        .as_bytes()
                    )
                );
                let start = find(&body, b"\r\n\r\n") + 4;
                let middle =
                    format!("\r\n--{boundary}\r\nContent-Type: application/octet-stream\r\n\r\n");
                let split = find(&body, middle.as_bytes());
                let metadata: Value = serde_json::from_slice(&body[start..split]).unwrap();
                let end = format!("\r\n--{boundary}--\r\n");
                assert!(body.ends_with(end.as_bytes()));
                let data = body[split + middle.len()..body.len() - end.len()].to_vec();
                assert!(data.starts_with(b"SBCRV1!\0"));
                assert_eq!(metadata["properties"]["saveborneFormat"], "revision-v1");
                assert!(
                    metadata["properties"]["saveborneRevision"]
                        .as_str()
                        .is_some_and(revision_id)
                );
                assert_eq!(metadata["parents"], json!(["folder_1"]));
                assert_eq!(metadata["mimeType"], "application/octet-stream");
                assert!(metadata["name"].as_str().unwrap().ends_with(".sbrev"));
                let id = metadata["id"].as_str().unwrap().to_owned();
                assert!(self.allocated.contains(&id));
                if self.files.contains_key(&id) {
                    return Ok(response(409, json!({"error":"already exists"})));
                }
                let entry = Entry::new(&id, metadata, data);
                let metadata = entry.metadata.clone();
                self.files.insert(id.clone(), entry);
                if self.lose_ack {
                    self.lose_ack = false;
                    self.hide_once = Some(id);
                    return Err(DriveError::Unavailable);
                }
                if self.force_conflict {
                    self.force_conflict = false;
                    return Ok(response(409, json!({})));
                }
                Ok(response(200, metadata))
            }
            _ => panic!("unexpected method/path; no update/delete is permitted"),
        }
    }
}
struct Fixture {
    root: PathBuf,
    cleanup_root: PathBuf,
    key: Zeroizing<Vec<u8>>,
    config: SaveborneConfiguration,
    route: CloudSyncRoute,
    encrypted: PathBuf,
    checksum: PathBuf,
    source: PathBuf,
    original: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        Self::sized(false)
    }
    fn sized(large: bool) -> Self {
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).unwrap();
        let unique: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-drive-history-fixture-{unique}"));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("saves")).unwrap();
        let mut config = SaveborneConfiguration::fresh().unwrap();
        let key = config.backup_key().unwrap();
        let route = config
            .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
            .unwrap();
        let source = root.join("saves/game.sav");
        let original = if large {
            let mut data = vec![0u8; CHUNK * 4 + 700];
            getrandom::getrandom(&mut data).unwrap();
            data
        } else {
            b"isolated synthetic progress".repeat(128)
        };
        std::fs::write(&source, &original).unwrap();
        let snapshot = crate::create_local_snapshot(
            &root.join("store"),
            &[BackupSource {
                id: "custom:fixture".into(),
                name: "Fixture".into(),
                emulator: "Fixture".into(),
                kind: "FILE".into(),
                path: source.clone(),
                enabled: true,
                rating_companion: None,
                paired_store: None,
            }],
            SnapshotMetadata {
                created_at: "2026-12-03T00:00:00Z".into(),
                device: "Fixture".into(),
                app_version: "Test".into(),
            },
            &key,
            &AtomicBool::new(false),
        )
        .unwrap();
        let path = root.join("store/snapshots").join(snapshot.id);
        Self {
            cleanup_root: root.clone(),
            root,
            key,
            config,
            route,
            encrypted: path.join("snapshot.enc"),
            checksum: path.join("snapshot.enc.sha256"),
            source,
            original,
        }
    }
    fn drive(&self) -> Drive<FakeHttp> {
        let mut http = FakeHttp::default();
        http.files.insert(
            "august_backup".into(),
            Entry::new(
                "august_backup",
                json!({"mimeType":"application/octet-stream","parents":["folder_1"]}),
                b"existing backup must remain unchanged".to_vec(),
            ),
        );
        Drive::connect(
            http,
            &self.route,
            DriveAccessToken::new("synthetic-bearer".into()).unwrap(),
            &AtomicBool::new(false),
        )
        .unwrap()
    }
    fn node(&self, drive: &mut Drive<FakeHttp>) -> CloudRevision {
        let cancel = AtomicBool::new(false);
        let receipt = drive
            .upload(
                &self.encrypted,
                &self.checksum,
                &self.key,
                &cancel,
                &mut |_| {},
            )
            .unwrap();
        CloudRevision::from_verified_snapshot(
            &self.route,
            &receipt,
            &self.encrypted,
            &self.checksum,
            &self.key,
            BTreeSet::new(),
            "1".repeat(64),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(std::fs::read(&self.source).unwrap(), self.original);
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.cleanup_root.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&self.cleanup_root).unwrap(), expected);
        std::fs::remove_dir_all(&self.cleanup_root).unwrap();
    }
}

#[test]
fn durable_snapshot_resumes_after_two_chunks_from_encrypted_profile_without_new_file_or_session() {
    let mut f = Fixture::sized(true);
    let mut drive = f.drive();
    let cancel = AtomicBool::new(false);
    let mut intent = drive
        .prepare_snapshot(&f.encrypted, &f.checksum, &f.key, &cancel)
        .unwrap();
    assert_eq!(drive.http.snapshots, 0);
    let id = intent.file_id().to_owned();
    f.config
        .remember_drive_snapshot_publication(&intent)
        .unwrap();
    let store = ConfigurationStore::open(&f.root).unwrap();
    let profile_key = [b'4'; 64];
    let mut revision = store.save(&f.config, &profile_key, None).unwrap();
    let mut checkpoint = |next: &crate::DriveSnapshotPublication| {
        f.config
            .remember_drive_snapshot_publication(next)
            .map_err(|_| DriveError::CheckpointFailed)?;
        revision = store
            .save(&f.config, &profile_key, Some(&revision))
            .map_err(|_| DriveError::CheckpointFailed)?;
        Ok(())
    };
    let result = drive.publish_snapshot(
        &mut intent,
        &f.encrypted,
        &f.checksum,
        &f.key,
        &cancel,
        &mut |event| {
            if event.phase == TransferPhase::Uploading && event.bytes >= CHUNK as u64 * 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &mut checkpoint,
    );
    assert!(matches!(result, Err(DriveError::Cancelled)));
    assert_eq!(drive.http.snapshot_puts, 2);
    assert_eq!(drive.http.snapshots, 1);
    assert!(!drive.http.files.contains_key(&id));
    drop(intent);
    let (mut current, mut revision) = store.load(&profile_key).unwrap().unwrap();
    let mut resumed = current
        .pending_drive_snapshot_publications(f.route.id())
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(resumed.file_id(), id);
    cancel.store(false, Ordering::Relaxed);
    let receipt = drive
        .publish_snapshot(
            &mut resumed,
            &f.encrypted,
            &f.checksum,
            &f.key,
            &cancel,
            &mut |_| {},
            &mut |next| {
                current
                    .remember_drive_snapshot_publication(next)
                    .map_err(|_| DriveError::CheckpointFailed)?;
                revision = store
                    .save(&current, &profile_key, Some(&revision))
                    .map_err(|_| DriveError::CheckpointFailed)?;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(drive.http.snapshots, 1);
    assert_eq!(drive.http.snapshot_probes, 1);
    assert_eq!(drive.http.snapshot_puts, 5);
    current.acknowledge_drive_snapshot(&receipt).unwrap();
    store.save(&current, &profile_key, Some(&revision)).unwrap();
    assert!(
        current
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .is_empty()
    );
    // Completion reconciliation is read-only: no new session/chunks or deletion.
    assert!(
        drive
            .publish_snapshot(
                &mut resumed,
                &f.encrypted,
                &f.checksum,
                &f.key,
                &cancel,
                &mut |_| {},
                &mut |_| panic!("unexpected checkpoint")
            )
            .is_ok()
    );
    assert_eq!(drive.http.snapshots, 1);
    assert_eq!(drive.http.files.len(), 2);
    assert_eq!(
        drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
    let node = CloudRevision::from_verified_snapshot(
        &f.route,
        &receipt,
        &f.encrypted,
        &f.checksum,
        &f.key,
        BTreeSet::new(),
        "1".repeat(64),
    )
    .unwrap();
    assert!(
        drive
            .prepare_revision(&node, &f.key, &cancel, &mut |_| {})
            .is_ok()
    );
}
#[test]
fn durable_snapshot_session_checkpoint_failure_sends_no_data_and_expiry_reuses_reserved_id() {
    let mut f = Fixture::new();
    let mut drive = f.drive();
    let cancel = AtomicBool::new(false);
    let mut intent = drive
        .prepare_snapshot(&f.encrypted, &f.checksum, &f.key, &cancel)
        .unwrap();
    f.config
        .remember_drive_snapshot_publication(&intent)
        .unwrap();
    let id = intent.file_id().to_owned();
    assert!(matches!(
        drive.publish_snapshot(
            &mut intent,
            &f.encrypted,
            &f.checksum,
            &f.key,
            &cancel,
            &mut |_| {},
            &mut |_| Err(DriveError::CheckpointFailed)
        ),
        Err(DriveError::CheckpointFailed)
    ));
    assert_eq!(drive.http.snapshot_puts, 0);
    assert!(!drive.http.files.contains_key(&id));
    // Save session first, then simulate expiry before any data is accepted.
    drive.http.expire_session = true;
    assert!(matches!(
        drive.publish_snapshot(
            &mut intent,
            &f.encrypted,
            &f.checksum,
            &f.key,
            &cancel,
            &mut |_| {},
            &mut |next| {
                f.config.remember_drive_snapshot_publication(next).unwrap();
                Ok(())
            }
        ),
        Err(DriveError::SessionExpired)
    ));
    assert_eq!(intent.file_id(), id);
    let mut resumed = f
        .config
        .pending_drive_snapshot_publications(f.route.id())
        .unwrap()
        .pop()
        .unwrap();
    let receipt = drive
        .publish_snapshot(
            &mut resumed,
            &f.encrypted,
            &f.checksum,
            &f.key,
            &cancel,
            &mut |_| {},
            &mut |next| {
                f.config.remember_drive_snapshot_publication(next).unwrap();
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(receipt.file_id(), id);
    assert_eq!(drive.http.files.len(), 2);
    assert_eq!(drive.http.snapshot_puts, 1);
}
#[test]
fn durable_snapshot_lost_final_ack_is_reconciled_but_corrupt_readback_and_changed_binding_are_held()
{
    let mut f = Fixture::new();
    let mut drive = f.drive();
    let cancel = AtomicBool::new(false);
    let mut intent = drive
        .prepare_snapshot(&f.encrypted, &f.checksum, &f.key, &cancel)
        .unwrap();
    f.config
        .remember_drive_snapshot_publication(&intent)
        .unwrap();
    drive.http.lose_snapshot_ack = true;
    drive.http.corrupt_snapshot = true;
    assert!(matches!(
        drive.publish_snapshot(
            &mut intent,
            &f.encrypted,
            &f.checksum,
            &f.key,
            &cancel,
            &mut |_| {},
            &mut |next| {
                f.config.remember_drive_snapshot_publication(next).unwrap();
                Ok(())
            }
        ),
        Err(DriveError::VerificationFailed)
    ));
    assert_eq!(drive.http.files.len(), 2);
    assert_eq!(drive.http.snapshot_puts, 1);
    assert_eq!(
        f.config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    drive.http.corrupt_snapshot = false;
    assert!(
        drive
            .publish_snapshot(
                &mut intent,
                &f.encrypted,
                &f.checksum,
                &f.key,
                &cancel,
                &mut |_| {},
                &mut |_| panic!("unexpected new session")
            )
            .is_ok()
    );
    let mut modified = serde_json::to_value(&intent).unwrap();
    modified["receipt"]["file_id"] = json!("other_id");
    let mut changed: crate::DriveSnapshotPublication = serde_json::from_value(modified).unwrap();
    assert_eq!(
        f.config.remember_drive_snapshot_publication(&changed),
        Err(crate::ConfigurationError::Changed)
    );
    let count = drive.http.snapshots;
    assert!(matches!(
        drive.publish_snapshot(
            &mut changed,
            &f.encrypted,
            &f.checksum,
            &[b'9'; 64],
            &cancel,
            &mut |_| {},
            &mut |_| panic!("must not checkpoint")
        ),
        Err(DriveError::IdentityChanged)
    ));
    assert_eq!(drive.http.snapshots, count);
    let mut invalid = serde_json::to_value(&intent).unwrap();
    invalid["session"] = json!("https://evil.invalid/upload_id=fixture");
    let mut invalid: crate::DriveSnapshotPublication = serde_json::from_value(invalid).unwrap();
    assert!(
        drive
            .publish_snapshot(
                &mut invalid,
                &f.encrypted,
                &f.checksum,
                &f.key,
                &cancel,
                &mut |_| {},
                &mut |_| panic!("must not checkpoint")
            )
            .is_err()
    );
}
#[test]
fn snapshot_publication_accepts_late_matching_optional_digest_without_reupload(){
    let f=Fixture::new();let mut drive=f.drive();let cancel=AtomicBool::new(false);
    let mut intent=drive.prepare_snapshot(&f.encrypted,&f.checksum,&f.key,&cancel).unwrap();
    drive.http.omit_completed_snapshot_digest=true;
    let receipt=drive.publish_snapshot(&mut intent,&f.encrypted,&f.checksum,&f.key,&cancel,&mut |_|{},&mut |_|Ok(())).unwrap();
    let puts=drive.http.snapshot_puts;let creates=drive.http.snapshots;
    let again=drive.publish_snapshot(&mut intent,&f.encrypted,&f.checksum,&f.key,&cancel,&mut |_|{},&mut |_|panic!("must reuse the same upload")).unwrap();
    assert_eq!(receipt.file_id(),again.file_id());assert_eq!(drive.http.snapshot_puts,puts);assert_eq!(drive.http.snapshots,creates);
}
#[test]
fn snapshot_publication_late_digest_does_not_hide_changed_metadata(){
    for patch in [json!({"sha256Checksum":"0".repeat(64)}),json!({"version":"2"}),json!({"parents":["other_folder"]}),json!({"size":"1"}),json!({"properties":{"saveborneFormat":"other"}}),json!({"trashed":true}),json!({"id":"other_id"})]{
        let f=Fixture::new();let mut drive=f.drive();let cancel=AtomicBool::new(false);
        let mut intent=drive.prepare_snapshot(&f.encrypted,&f.checksum,&f.key,&cancel).unwrap();
        drive.http.omit_completed_snapshot_digest=true;drive.http.snapshot_metadata_after_read=Some(patch);
        assert!(drive.publish_snapshot(&mut intent,&f.encrypted,&f.checksum,&f.key,&cancel,&mut |_|{},&mut |_|Ok(())).is_err());
        assert_eq!(drive.http.snapshots,1);assert_eq!(drive.http.snapshot_puts,1);assert_eq!(drive.http.posts,0);
    }
    // Disappearance of a previously supplied digest is still a changed observation.
    let f=Fixture::new();let mut drive=f.drive();let cancel=AtomicBool::new(false);
    let mut intent=drive.prepare_snapshot(&f.encrypted,&f.checksum,&f.key,&cancel).unwrap();drive.http.snapshot_metadata_after_read=Some(json!({"sha256Checksum":null}));
    assert!(matches!(drive.publish_snapshot(&mut intent,&f.encrypted,&f.checksum,&f.key,&cancel,&mut |_|{},&mut |_|Ok(())),Err(DriveError::HistoryChanged)));
}
#[test]
fn snapshot_publication_late_digest_still_requires_authenticated_readback(){
    let f=Fixture::new();let mut drive=f.drive();let cancel=AtomicBool::new(false);
    let mut intent=drive.prepare_snapshot(&f.encrypted,&f.checksum,&f.key,&cancel).unwrap();drive.http.omit_completed_snapshot_digest=true;drive.http.corrupt_snapshot=true;
    assert!(matches!(drive.publish_snapshot(&mut intent,&f.encrypted,&f.checksum,&f.key,&cancel,&mut |_|{},&mut |_|Ok(())),Err(DriveError::VerificationFailed)));
    assert_eq!(drive.http.snapshots,1);assert_eq!(drive.http.posts,0);
}
#[test]
fn snapshot_publication_profile_worker_commits_late_digest_upload_and_revision_once(){
    let mut f=Fixture::new();let snapshot=prepare_profile_upload(&mut f,true);let mut backend=worker_backend(&f,f.drive());
    backend.drive.http.omit_completed_snapshot_digest=true;let cancel=AtomicBool::new(false);
    let first=run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&snapshot,"custom:fixture"),&cancel,&mut |_|{},&mut backend).unwrap();
    assert_eq!(first.published_this_run,1);assert_eq!(first.remaining_publications,0);assert_eq!(first.history_revisions,1);
    let files=backend.drive.http.files.len();let puts=backend.drive.http.snapshot_puts;
    let again=run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&snapshot,"custom:fixture"),&cancel,&mut |_|{},&mut backend).unwrap();
    assert_eq!(again.published_this_run,0);assert_eq!(backend.drive.http.files.len(),files);assert_eq!(backend.drive.http.snapshot_puts,puts);assert_eq!(backend.drive.http.posts,1);
    let config=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0;
    assert!(config.pending_drive_snapshot_publications(f.route.id()).unwrap().is_empty());
    assert_eq!(serde_json::to_value(config.cloud_history(f.route.id()).unwrap()).unwrap()["baselines"],json!({}));
}
#[test]
fn persisted_reserved_id_recovers_uncertain_publication_after_restart_without_duplicate_creation() {
    let mut fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(drive.http.posts, 0);
    fixture.config.remember_drive_publication(&intent).unwrap();
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    let profile_key = [b'1'; 64];
    let first = store.save(&fixture.config, &profile_key, None).unwrap();
    drive.http.lose_ack = true;
    assert!(matches!(
        drive.publish_revision(&intent, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::PublicationUncertain)
    ));
    assert_eq!(drive.http.posts, 1);
    assert!(drive.http.files.contains_key(intent.file_id()));
    let (mut loaded, revision) = store.load(&profile_key).unwrap().unwrap();
    assert_eq!(revision, first);
    let mut pending = loaded
        .pending_drive_publications(fixture.route.id())
        .unwrap();
    assert_eq!(pending.len(), 1);
    let resumed = pending.pop().unwrap();
    assert!(resumed == intent);
    let http = drive.http;
    let mut drive = Drive::connect(
        http,
        &fixture.route,
        DriveAccessToken::new("synthetic-bearer".into()).unwrap(),
        &cancel,
    )
    .unwrap();
    let complete = drive
        .publish_revision(&resumed, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(drive.http.posts, 1);
    assert_eq!(drive.http.reserved, 1);
    loaded.acknowledge_drive_publication(&complete).unwrap();
    loaded.acknowledge_drive_publication(&complete).unwrap();
    store.save(&loaded, &profile_key, Some(&revision)).unwrap();
    let (reopened, _) = store.load(&profile_key).unwrap().unwrap();
    assert!(
        reopened
            .pending_drive_publications(fixture.route.id())
            .unwrap()
            .is_empty()
    );
    assert!(reopened.backup_key().unwrap().as_slice() == fixture.key.as_slice());
    assert_eq!(
        drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
    let other = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    assert_ne!(other.file_id(), intent.file_id());
    assert!(loaded.remember_drive_publication(&other).is_err());
}

#[test]
fn paginated_history_authenticates_all_documents_rechecks_catalog_and_retains_snapshot_retrieval() {
    let fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    drive
        .publish_revision(&intent, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    let mut duplicate = drive.http.files[intent.file_id()].clone();
    duplicate.metadata["id"] = json!("duplicate_document");
    drive
        .http
        .files
        .insert("duplicate_document".into(), duplicate);
    drive.http.empty_page = true;
    let previous = CloudHistory::new(&fixture.route).unwrap();
    let mut progress = Vec::new();
    let observed = drive
        .discover_revisions(&previous, &fixture.key, &cancel, &mut |p| progress.push(p))
        .unwrap();
    assert_eq!(observed.history().revision_count(), 1);
    assert_eq!(observed.observed_file_count(), 2);
    assert_eq!(drive.http.list_calls, 4);
    let signature = crate::legacy_content_signature(
        &BackupSource {
            id: "custom:fixture".into(),
            name: "Fixture".into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            path: fixture.source.clone(),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        },
        &cancel,
    )
    .unwrap();
    assert_eq!(
        observed
            .history()
            .plan("custom:fixture", Some(&signature))
            .unwrap()
            .action,
        SyncAction::Identical
    );
    assert!(
        progress
            .iter()
            .any(|p| p.phase == TransferPhase::ReadingHistory && p.bytes == p.total)
    );
    let receipt = drive
        .reference_receipt(observed.history().revision(node.id()).unwrap())
        .unwrap();
    let spool = fixture.root.join("spool");
    std::fs::create_dir(&spool).unwrap();
    let download = drive
        .download(&receipt, &spool, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    crate::inspect_target_payloads(
        &download.encrypted_path(),
        &download.checksum_path(),
        &fixture.key,
    )
    .unwrap();
    drop(download);
    assert_eq!(std::fs::read_dir(spool).unwrap().count(), 0);
    assert_eq!(previous.revision_count(), 0);
}

#[test]
fn incomplete_looping_changed_and_corrupt_history_never_replace_a_previous_observation() {
    let fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    drive
        .publish_revision(&intent, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    let previous = CloudHistory::new(&fixture.route).unwrap();
    drive.http.incomplete = true;
    assert!(matches!(
        drive.discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::IncompleteHistory)
    ));
    drive.http.incomplete = false;
    drive.http.repeated_token = true;
    assert!(matches!(
        drive.discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::IncompleteHistory)
    ));
    drive.http.repeated_token = false;
    drive.http.list_rounds = 0;
    drive.http.change_second_catalog = true;
    assert!(matches!(
        drive.discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::HistoryChanged)
    ));
    drive.http.change_second_catalog = false;
    drive.http.corrupt_doc = true;
    assert!(matches!(
        drive.discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::VerificationFailed)
    ));
    drive.http.corrupt_doc = false;
    let observed = drive
        .discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    drive.http.files.remove(intent.file_id());
    assert!(matches!(
        drive.discover_revisions(observed.history(), &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::History(CloudHistoryError::RollbackDetected))
    ));
    assert_eq!(observed.history().revision_count(), 1);
    assert_eq!(
        drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}

#[test]
fn raced_creation_corrupt_readback_modified_intent_and_cancellation_hold_publication() {
    let fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    let mut wrong = intent.clone();
    wrong.route = "0".repeat(32);
    assert!(matches!(
        drive.publish_revision(&wrong, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::IdentityChanged)
    ));
    assert_eq!(drive.http.posts, 0);
    wrong = intent.clone();
    wrong.sha256 = "0".repeat(64);
    assert!(matches!(
        drive.publish_revision(&wrong, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::VerificationFailed)
    ));
    assert_eq!(drive.http.posts, 0);
    cancel.store(true, Ordering::Relaxed);
    assert!(matches!(
        drive.publish_revision(&intent, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::Cancelled)
    ));
    assert_eq!(drive.http.posts, 0);
    cancel.store(false, Ordering::Relaxed);
    drive.http.force_conflict = true;
    drive.http.corrupt_doc = true;
    assert!(matches!(
        drive.publish_revision(&intent, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::VerificationFailed)
    ));
    assert_eq!(drive.http.posts, 1);
    drive.http.corrupt_doc = false;
    drive
        .publish_revision(&intent, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    assert_eq!(drive.http.posts, 1);
}

#[test]
fn monotonic_file_version_detects_catalog_changes_when_optional_sha_is_absent() {
    let fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    drive
        .publish_revision(&intent, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    drive
        .http
        .files
        .get_mut(intent.file_id())
        .unwrap()
        .metadata
        .as_object_mut()
        .unwrap()
        .remove("sha256Checksum");
    drive.http.bump_version_second_catalog = true;
    let previous = CloudHistory::new(&fixture.route).unwrap();
    assert!(matches!(
        drive.discover_revisions(&previous, &fixture.key, &cancel, &mut |_| {}),
        Err(DriveError::HistoryChanged)
    ));
    assert_eq!(previous.revision_count(), 0);
}

fn publish_receive_fixture(f:&Fixture,drive:&mut Drive<FakeHttp>,node:&CloudRevision){
    let cancel=AtomicBool::new(false);let intent=drive.prepare_revision(node,&f.key,&cancel,&mut |_|{}).unwrap();
    drive.publish_revision(&intent,&f.key,&cancel,&mut |_|{}).unwrap();
}
fn prepare_receive_fixture(f:&Fixture){
    ConfigurationStore::open(&f.root).unwrap().save(&f.config,PROFILE_KEY,None).unwrap();
    std::fs::create_dir(f.root.join("Downloads-v1")).unwrap();
}
#[test]
fn cloud_receive_worker_retains_only_verified_download_without_applying_or_advancing_baselines(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);prepare_receive_fixture(&f);
    let mut backend=worker_backend(&f,drive);let remote_before=backend.drive.http.files.len();
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameSnapshot{route_id:f.route.id().into(),target_id:"custom:fixture".into()},&AtomicBool::new(false),&mut |_|{},&mut backend).unwrap();
    let path=PathBuf::from(result.downloaded_snapshot.unwrap());assert!(path.starts_with(f.root.join("Downloads-v1")));assert_eq!(std::fs::read(&path).unwrap(),std::fs::read(&f.encrypted).unwrap());
    assert_eq!(backend.download_calls,1);assert_eq!(backend.drive.http.files.len(),remote_before);
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(serde_json::to_value(config.cloud_history(f.route.id()).unwrap()).unwrap()["baselines"],json!({}));
    assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn cloud_receive_worker_holds_multiple_heads_before_fetching_payload(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);
    let receipt=node.download_receipt(&f.route).unwrap();let other=CloudRevision::from_verified_snapshot(&f.route,&receipt,&f.encrypted,&f.checksum,&f.key,BTreeSet::new(),"2".repeat(64)).unwrap();publish_receive_fixture(&f,&mut drive,&other);prepare_receive_fixture(&f);
    let mut backend=worker_backend(&f,drive);
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameSnapshot{route_id:f.route.id().into(),target_id:"custom:fixture".into()},&AtomicBool::new(false),&mut |_|{},&mut backend);
    assert!(matches!(result,Err(CloudProfileError::Conflict)));assert_eq!(backend.download_calls,0);assert_eq!(std::fs::read_dir(f.root.join("Downloads-v1")).unwrap().count(),0);
}
#[test]
fn cloud_receive_worker_cancellation_discards_only_its_new_download(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);prepare_receive_fixture(&f);
    let mut backend=worker_backend(&f,drive);let cancel=AtomicBool::new(false);
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameSnapshot{route_id:f.route.id().into(),target_id:"custom:fixture".into()},&cancel,&mut |event|{if matches!(event,crate::CloudProfileEvent::Transfer(TransferProgress{phase:TransferPhase::Downloading,..})){cancel.store(true,Ordering::Relaxed)}},&mut backend);
    assert!(matches!(result,Err(CloudProfileError::Cancelled)));assert_eq!(backend.download_calls,1);assert_eq!(std::fs::read_dir(f.root.join("Downloads-v1")).unwrap().count(),0);
}
#[test]
fn cloud_receive_worker_missing_revision_reports_no_backup_without_downloading(){
    let f=Fixture::new();prepare_receive_fixture(&f);let mut backend=worker_backend(&f,f.drive());
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameSnapshot{route_id:f.route.id().into(),target_id:"custom:fixture".into()},&AtomicBool::new(false),&mut |_|{},&mut backend);
    assert!(matches!(result,Err(CloudProfileError::NoRemoteSnapshot)));assert_eq!(backend.download_calls,0);assert_eq!(std::fs::read_dir(f.root.join("Downloads-v1")).unwrap().count(),0);
}
#[test]
fn explicit_cloud_revision_review_lists_then_downloads_without_resolving_conflict(){
    let f=Fixture::new();let mut drive=f.drive();let first=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&first);
    let receipt=first.download_receipt(&f.route).unwrap();let other=CloudRevision::from_verified_snapshot(&f.route,&receipt,&f.encrypted,&f.checksum,&f.key,BTreeSet::new(),"2".repeat(64)).unwrap();publish_receive_fixture(&f,&mut drive,&other);prepare_receive_fixture(&f);
    let mut backend=worker_backend(&f,drive);let remote=backend.drive.http.files.len();let posts=backend.drive.http.posts;
    let listed=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::ListGameVersions{route_id:f.route.id().into(),target_id:"custom:fixture".into(),offset:0,disc_id:None},&AtomicBool::new(false),&mut |_|{},&mut backend).unwrap().review_versions.unwrap();
    assert_eq!(listed.total,2);assert!(listed.versions.iter().any(|row|row.revision_id==other.id()));assert_eq!(backend.download_calls,0);
    let selected=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameRevision{route_id:f.route.id().into(),target_id:"custom:fixture".into(),revision_id:other.id().into()},&AtomicBool::new(false),&mut |_|{},&mut backend).unwrap();
    assert_eq!(std::fs::read(selected.downloaded_snapshot.unwrap()).unwrap(),std::fs::read(&f.encrypted).unwrap());
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();let history=config.cloud_history(f.route.id()).unwrap();assert_eq!(history.target_heads("custom:fixture").len(),2);assert_eq!(serde_json::to_value(history).unwrap()["baselines"],json!({}));assert_eq!(config.backup_key().unwrap().as_slice(),f.key.as_slice());
    assert_eq!(std::fs::read(&f.source).unwrap(),f.original);assert_eq!(backend.download_calls,1);assert_eq!(backend.drive.http.files.len(),remote);assert_eq!(backend.drive.http.posts,posts);
}
#[test]
fn explicit_cloud_revision_review_refuses_wrong_target_or_missing_id_before_payload(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);prepare_receive_fixture(&f);let mut backend=worker_backend(&f,drive);
    for(target,id)in[("custom:other",node.id().to_owned()),("custom:fixture","0".repeat(64))]{let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameRevision{route_id:f.route.id().into(),target_id:target.into(),revision_id:id},&AtomicBool::new(false),&mut |_|{},&mut backend);assert!(matches!(result,Err(CloudProfileError::SelectedRevisionUnavailable)));}
    assert_eq!(backend.download_calls,0);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn explicit_cloud_revision_review_authenticates_the_selected_manifest_and_never_falls_back(){
    let f=Fixture::new();let mut drive=f.drive();let good=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&good);let receipt=good.download_receipt(&f.route).unwrap();
    let mut record:crate::LocalSnapshot=serde_json::from_slice(&std::fs::read(f.encrypted.parent().unwrap().join("record.json")).unwrap()).unwrap();record.targets[0].content_signature="a".repeat(64);
    let wrong=CloudRevision::from_snapshot(&f.route,&receipt,&record,BTreeSet::new(),"2".repeat(64)).unwrap();publish_receive_fixture(&f,&mut drive,&wrong);prepare_receive_fixture(&f);let mut backend=worker_backend(&f,drive);
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::DownloadGameRevision{route_id:f.route.id().into(),target_id:"custom:fixture".into(),revision_id:wrong.id().into()},&AtomicBool::new(false),&mut |_|{},&mut backend);
    assert!(matches!(result,Err(CloudProfileError::Drive(DriveError::History(CloudHistoryError::SnapshotMismatch)))));assert_eq!(backend.download_calls,1);assert_eq!(std::fs::read_dir(f.root.join("Downloads-v1")).unwrap().count(),0);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn cloud_receive_retention_rejects_signed_metadata_that_does_not_match_snapshot(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);let receipt=node.download_receipt(&f.route).unwrap();
    let mut record:crate::LocalSnapshot=serde_json::from_slice(&std::fs::read(f.encrypted.parent().unwrap().join("record.json")).unwrap()).unwrap();record.targets[0].content_signature="a".repeat(64);
    let wrong=CloudRevision::from_snapshot(&f.route,&receipt,&record,BTreeSet::new(),"2".repeat(64)).unwrap();
    let spool=f.root.join("Downloads-v1");std::fs::create_dir(&spool).unwrap();let cancel=AtomicBool::new(false);
    let downloaded=drive.download(&receipt,&spool,&f.key,&cancel,&mut |_|{}).unwrap();
    assert!(matches!(downloaded.retain_for_review(&wrong,&f.key,&cancel),Err(DriveError::History(CloudHistoryError::SnapshotMismatch))));assert_eq!(std::fs::read_dir(&spool).unwrap().count(),0);
}
struct WorkerBackend {
    profile_key:Vec<u8>,
    unavailable:bool,
    download_calls:usize,
    fail_download:bool,
    publish_after_pin: std::collections::VecDeque<(std::sync::Arc<AtomicBool>, BTreeMap<String, Entry>)>,
    drive: Drive<FakeHttp>,
    profile: PathBuf,
    refresh_marker: bool,
    cancel_after_refresh: bool,
    concurrent_edit: bool,
    connections: usize,
    history_fail_once: bool,
    history_error: Option<DriveError>,
    assert_refresh_committed: bool,
    concurrent_edit_after_snapshot: bool,
}
const PROFILE_KEY: &[u8] = &[b'1'; 64];
fn prepare_profile_upload(f: &mut Fixture, export_key: bool) -> String {
    let id = f
        .encrypted
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    let target = f.root.join("Backups/snapshots").join(&id);
    std::fs::create_dir_all(&target).unwrap();
    std::fs::copy(&f.encrypted, target.join("snapshot.enc")).unwrap();
    std::fs::copy(&f.checksum, target.join("snapshot.enc.sha256")).unwrap();
    let store = ConfigurationStore::open(&f.root).unwrap();
    store.save(&f.config, PROFILE_KEY, None).unwrap();
    if export_key {
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(f.root.join("private-recovery.key")).unwrap();
        crate::export_profile_recovery_key(&f.root, PROFILE_KEY, &mut file, true).unwrap();
        f.config = store.load(PROFILE_KEY).unwrap().unwrap().0;
    }
    id
}
#[test]
fn profile_snapshot_worker_resumes_durable_session_and_acknowledges_only_a_verified_immutable_blob()
{
    let mut f = Fixture::sized(true);
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    backend.refresh_marker = true;
    let cancel = AtomicBool::new(false);
    let action = || CloudProfileAction::UploadSnapshot {
        route_id: f.route.id().into(),
        snapshot_id: id.clone(),
    };
    let interrupted = run_with_backend(
        &f.root,
        PROFILE_KEY,
        action(),
        &cancel,
        &mut |event| {
            if matches!(event,crate::CloudProfileEvent::Transfer(TransferProgress {phase:TransferPhase::Uploading,bytes,..}) if bytes>=CHUNK as u64*2)
            {
                cancel.store(true, Ordering::Relaxed);
            }
        },
        &mut backend,
    );
    assert!(matches!(interrupted, Err(CloudProfileError::Cancelled)));
    assert_eq!(backend.drive.http.snapshot_puts, 2);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(config.enabled("fixture:refresh-committed"), Some(true));
    assert_eq!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    cancel.store(false, Ordering::Relaxed);
    let result = run_with_backend(
        &f.root,
        PROFILE_KEY,
        action(),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert!(result.verified_snapshot_file.is_some());
    assert_eq!(result.published_this_run, 0);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.snapshot_puts, 5);
    let (config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        config.cloud_history(f.route.id()).unwrap().revision_count(),
        0
    );
    let again = run_with_backend(
        &f.root,
        PROFILE_KEY,
        action(),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(again.verified_snapshot_file, result.verified_snapshot_file);
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 0);
    assert!(config.backup_key().unwrap().as_slice() == f.key.as_slice());
    let output = serde_json::to_string(&again).unwrap();
    assert!(!output.contains("upload_id"));
    assert!(!output.contains("recovery_key"));
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}
#[test]
fn profile_snapshot_worker_without_key_file_rejects_bad_ids_and_stale_settings_before_cloud_creates()
{
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, false);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    let action = || CloudProfileAction::UploadSnapshot {
        route_id: f.route.id().into(),
        snapshot_id: id.clone(),
    };
    for bad in [
        "../snapshot",
        "2026-../x",
        "1-ffffffffffffffffffffffffffffffff:stream",
        "1-ffffffffffffffffffffffffffffffff/other",
    ] {
        assert!(matches!(
            run_with_backend(
                &f.root,
                PROFILE_KEY,
                CloudProfileAction::UploadSnapshot {
                    route_id: f.route.id().into(),
                    snapshot_id: bad.into()
                },
                &cancel,
                &mut |_| {},
                &mut backend
            ),
            Err(CloudProfileError::InvalidAction)
        ));
    }
    backend.concurrent_edit = true;
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            action(),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    assert_eq!(backend.drive.http.snapshots, 0);
    assert_eq!(backend.drive.http.reserved, 0);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(config.enabled("fixture:concurrent-setting"), Some(true));
    assert!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            action(),
            &cancel,
            &mut |_| {},
            &mut backend
        )
        .is_ok()
    );
}
#[test]
fn profile_snapshot_worker_retains_completed_blob_after_ack_cas_failure_and_reconciles_without_reupload()
 {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    backend.concurrent_edit_after_snapshot = true;
    let cancel = AtomicBool::new(false);
    let action = || CloudProfileAction::UploadSnapshot {
        route_id: f.route.id().into(),
        snapshot_id: id.clone(),
    };
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            action(),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(config.enabled("fixture:after-upload"), Some(true));
    assert_eq!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.snapshot_puts, 1);
    assert!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            action(),
            &cancel,
            &mut |_| {},
            &mut backend
        )
        .is_ok()
    );
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.snapshot_puts, 1);
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(config.enabled("fixture:after-upload"), Some(true));
    assert!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .is_empty()
    );
}
fn publication_action(
    f: &Fixture,
    id: &str,
    heads: BTreeMap<String, BTreeSet<String>>,
) -> CloudProfileAction {
    CloudProfileAction::PublishSnapshotRevision {
        route_id: f.route.id().into(),
        snapshot_id: id.into(),
        device_identity: None,
        expected_heads: heads,
    }
}
#[test]
fn vault_overview_deduplicates_shared_blob_references(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);
    let other=CloudRevision::from_verified_snapshot(&f.route,&node.download_receipt(&f.route).unwrap(),&f.encrypted,&f.checksum,&f.key,BTreeSet::new(),"2".repeat(64)).unwrap();
    let mut history=CloudHistory::new(&f.route).unwrap();history.observe_remote(vec![node.clone(),other]).unwrap();
    let view=history.vault_overview().unwrap();assert_eq!(view.snapshots,1);assert_eq!(view.backup_bytes,node.snapshot().bytes());assert_eq!(view.games.len(),1);
}
#[test]
fn vault_overview_second_game_publication_keeps_the_first_games_history(){
    let mut f=Fixture::new();let first=prepare_profile_upload(&mut f,true);let mut backend=worker_backend(&f,f.drive());let cancel=AtomicBool::new(false);
    run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&first,"custom:fixture"),&cancel,&mut |_|{},&mut backend).unwrap();
    let source=f.root.join("second-game");std::fs::create_dir(&source).unwrap();std::fs::write(source.join("progress.bin"),b"different synthetic game").unwrap();
    let snapshot=crate::create_local_snapshot(&f.root.join("Backups"),&[BackupSource{id:"lichii:user-save-store".into(),name:"Second synthetic game".into(),emulator:"Lichii".into(),kind:"DIR".into(),path:source,enabled:true,rating_companion:None,paired_store:None}],SnapshotMetadata{created_at:"2026-12-04T22:00:00Z".into(),device:"Fixture".into(),app_version:"Test".into()},&f.key,&cancel).unwrap();
    let result=run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&snapshot.id,"lichii:user-save-store"),&cancel,&mut |_|{},&mut backend).unwrap();
    assert_eq!(result.history_revisions,2);assert_eq!(backend.drive.http.posts,2);
}
#[test]
fn vault_overview_reports_conflicting_heads_without_claiming_latest_or_synced(){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);
    let mut record:crate::LocalSnapshot=serde_json::from_slice(&std::fs::read(f.encrypted.parent().unwrap().join("record.json")).unwrap()).unwrap();record.targets[0].content_signature="b".repeat(64);
    let other=CloudRevision::from_snapshot(&f.route,&node.download_receipt(&f.route).unwrap(),&record,BTreeSet::new(),"2".repeat(64)).unwrap();
    let mut history=CloudHistory::new(&f.route).unwrap();history.observe_remote(vec![node,other]).unwrap();
    let view=history.vault_overview().unwrap();assert!(view.games[0].conflicting_versions);assert!(view.games[0].created_at.is_empty());
    let output=serde_json::to_string(&view).unwrap();assert!(!output.contains("recovery_key"));assert!(!output.contains("synchronized"));
}
fn game_publication_action(f: &Fixture, id: &str, target: &str) -> CloudProfileAction {
    CloudProfileAction::PublishGameSnapshot {
        route_id: f.route.id().into(), snapshot_id: id.into(), target_id: target.into(),
    }
}
#[test]
fn game_cloud_upload_publishes_and_retries_without_duplicate_objects_or_baselines() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    let first = run_with_backend(&f.root, PROFILE_KEY, game_publication_action(&f,&id,"custom:fixture"), &cancel, &mut |_|{}, &mut backend).unwrap();
    assert_eq!(first.published_this_run,1);
    let count = backend.drive.http.files.len();
    let again = run_with_backend(&f.root, PROFILE_KEY, game_publication_action(&f,&id,"custom:fixture"), &cancel, &mut |_|{}, &mut backend).unwrap();
    assert!(first.verified_snapshot_file.is_some());
    // Equal cloud content needs no new upload and returns no new file receipt.
    assert_eq!(again.published_this_run,0);
    assert_eq!(backend.drive.http.files.len(),count);
    assert_eq!(backend.drive.http.snapshots,1);
    assert_eq!(backend.drive.http.posts,1);
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(serde_json::to_value(config.cloud_history(f.route.id()).unwrap()).unwrap()["baselines"],json!({}));
}
#[test]
fn game_cloud_upload_rejects_wrong_game_and_cancel_before_network() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f,true);
    let mut backend = worker_backend(&f,f.drive());
    assert!(matches!(run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&id,"another:game"),&AtomicBool::new(false),&mut |_|{},&mut backend),Err(CloudProfileError::InvalidAction)));
    assert!(matches!(run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&id,"custom:fixture"),&AtomicBool::new(true),&mut |_|{},&mut backend),Err(CloudProfileError::Cancelled)));
    assert_eq!(backend.connections,0);
    assert_eq!(backend.drive.http.snapshots,0);
    assert_eq!(backend.drive.http.posts,0);
}
#[test]
fn game_cloud_upload_holds_divergent_remote_without_creating_objects() {
    let (f, source, mut backend) = sync::setup();
    // Different authenticated saves with the same age are an unresolved
    // conflict. A hard-coded legacy December 3 date would instead authorize
    // sending today's local save under the explicit newest-save policy.
    let stamp = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    let set_stamp = || std::fs::OpenOptions::new().write(true).open(&source.path).unwrap().set_modified(stamp).unwrap();
    set_stamp();
    let id = sync::capture(&f, &source);
    std::fs::write(&source.path, b"different remote progress").unwrap();
    set_stamp();
    let remote_id = sync::capture(&f, &source);
    std::fs::write(&source.path, b"progress A").unwrap();
    set_stamp();
    let remote_dir = f.root.join("Backups/snapshots").join(remote_id);
    let encrypted = remote_dir.join("snapshot.enc");
    let checksum = remote_dir.join("snapshot.enc.sha256");
    let cancel = AtomicBool::new(false);
    let receipt = backend.drive.upload(&encrypted, &checksum, &f.key, &cancel, &mut |_| {}).unwrap();
    let remote = CloudRevision::from_verified_snapshot(&f.route, &receipt, &encrypted, &checksum,
        &f.key, BTreeSet::new(), "2".repeat(64)).unwrap();
    publish_receive_fixture(&f, &mut backend.drive, &remote);
    let count=backend.drive.http.files.len();
    let snapshots=backend.drive.http.snapshots;
    let error = run_with_backend(&f.root,PROFILE_KEY,game_publication_action(&f,&id,&source.id),&cancel,&mut |_|{},&mut backend).err();
    assert!(matches!(error, Some(CloudProfileError::Conflict)), "unexpected hold: {error:?}");
    assert_eq!(backend.drive.http.files.len(),count);
    assert_eq!(backend.drive.http.snapshots,snapshots);
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(serde_json::to_value(config.cloud_history(f.route.id()).unwrap()).unwrap()["baselines"],json!({}));
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
}
#[test]
fn snapshot_revision_producer_publishes_and_retries_idempotently_without_acknowledging_live_save_baselines()
 {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    let heads = BTreeMap::from([("custom:fixture".into(), BTreeSet::new())]);
    let first = run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(&f, &id, heads.clone()),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(first.published_this_run, 1);
    assert_eq!(first.history_revisions, 1);
    assert_eq!(first.remaining_publications, 0);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(backend.drive.http.files.len(), 3);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    let retried = run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(&f, &id, heads),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(retried.published_this_run, 0);
    assert_eq!(retried.verified_snapshot_file, first.verified_snapshot_file);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
    let (config, current) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(revision, current);
    let current_heads = config.cloud_history(f.route.id()).unwrap().frontier();
    let identical = run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(
            &f,
            &id,
            BTreeMap::from([("custom:fixture".into(), current_heads)]),
        ),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(identical.published_this_run, 0);
    assert_eq!(identical.observed_history_files, 1);
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, revision);
    // A different local save is still divergent: publication did not prove the
    // live destination equals this backup or manufacture a synchronization base.
    assert_eq!(
        config
            .cloud_history(f.route.id())
            .unwrap()
            .plan("custom:fixture", Some(&"b".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Conflict
    );
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}
#[test]
fn snapshot_revision_producer_recovers_lost_metadata_commit_without_duplicate_upload_or_revision() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    backend.drive.http.lose_ack = true;
    let heads = BTreeMap::from([("custom:fixture".into(), BTreeSet::new())]);
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            publication_action(&f, &id, heads.clone()),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Drive(DriveError::PublicationUncertain))
    ));
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        config
            .pending_drive_publications(f.route.id())
            .unwrap()
            .len(),
        1
    );
    assert!(
        config
            .pending_drive_snapshot_publications(f.route.id())
            .unwrap()
            .is_empty()
    );
    let recovered = run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(&f, &id, heads),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(recovered.history_revisions, 1);
    assert_eq!(recovered.remaining_publications, 0);
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
}
#[test]
fn snapshot_revision_producer_rejects_stale_heads_and_disabled_targets_before_any_cloud_create() {
    let mut f = Fixture::new();
    let id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    let identity = f.config.cloud_device_identity().unwrap().unwrap();
    let different = format!(
        "{}{}",
        if identity.starts_with('0') { '1' } else { '0' },
        &identity[1..]
    );
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            CloudProfileAction::PublishSnapshotRevision {
                route_id: f.route.id().into(),
                snapshot_id: id.clone(),
                device_identity: Some(different),
                expected_heads: BTreeMap::from([("custom:fixture".into(), BTreeSet::new())]),
            },
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::InvalidAction)
    ));
    assert_eq!(backend.connections, 0);
    let wrong = BTreeMap::from([("custom:fixture".into(), BTreeSet::from(["f".repeat(64)]))]);
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            publication_action(&f, &id, wrong),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Drive(DriveError::HistoryChanged))
    ));
    assert_eq!(backend.drive.http.snapshots, 0);
    assert_eq!(backend.drive.http.reserved, 0);
    assert_eq!(backend.drive.http.posts, 0);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_enabled("custom:fixture", false).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let heads = BTreeMap::from([("custom:fixture".into(), BTreeSet::new())]);
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            publication_action(&f, &id, heads),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::InvalidAction)
    ));
    assert_eq!(backend.drive.http.snapshots, 0);
}
#[test]
fn snapshot_revision_producer_holds_divergent_content_without_new_cloud_objects_or_baseline_changes()
 {
    let mut f = Fixture::new();
    let first_id = prepare_profile_upload(&mut f, true);
    let mut backend = worker_backend(&f, f.drive());
    let cancel = AtomicBool::new(false);
    run_with_backend(
        &f.root,
        PROFILE_KEY,
        publication_action(
            &f,
            &first_id,
            BTreeMap::from([("custom:fixture".into(), BTreeSet::new())]),
        ),
        &cancel,
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let heads = config.cloud_history(f.route.id()).unwrap().frontier();
    // Change only this owned fixture to model another local play session. There
    // is deliberately no proven last-sync baseline for that divergent content.
    f.original = b"a different synthetic play session".repeat(128);
    std::fs::write(&f.source, &f.original).unwrap();
    let snapshot = crate::create_local_snapshot(
        &f.root.join("Backups"),
        &[BackupSource {
            id: "custom:fixture".into(),
            name: "Fixture".into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            path: f.source.clone(),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        }],
        SnapshotMetadata {
            created_at: "2026-12-03T00:01:00Z".into(),
            device: "Fixture".into(),
            app_version: "Test".into(),
        },
        &f.key,
        &cancel,
    )
    .unwrap();
    assert!(matches!(
        run_with_backend(
            &f.root,
            PROFILE_KEY,
            publication_action(
                &f,
                &snapshot.id,
                BTreeMap::from([("custom:fixture".into(), heads.clone())])
            ),
            &cancel,
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Conflict)
    ));
    assert_eq!(backend.drive.http.snapshots, 1);
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(backend.drive.http.files.len(), 3);
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let history = config.cloud_history(f.route.id()).unwrap();
    assert_eq!(history.frontier(), heads);
    assert_eq!(
        history
            .plan(
                "custom:fixture",
                Some(&snapshot.targets[0].content_signature)
            )
            .unwrap()
            .action,
        SyncAction::Conflict
    );
}
impl CloudBackend for WorkerBackend {
    fn vault_usage(&mut self,existing:Option<&str>,cancel:&AtomicBool)->Result<(u64,u64),CloudProfileError>{self.drive.vault_usage(existing,cancel).map_err(Into::into)}
    fn download_snapshot(&mut self,receipt:&DriveSnapshotReceipt,spool:&Path,key:&[u8],cancel:&AtomicBool,progress:&mut dyn FnMut(TransferProgress))->Result<crate::DownloadedDriveSnapshot,CloudProfileError>{
        self.download_calls+=1;
        if self.fail_download { return Err(CloudProfileError::Drive(DriveError::Unavailable)); }
        self.drive.download(receipt,spool,key,cancel,progress).map_err(Into::into)
    }
    fn prepare_revision(
        &mut self,
        node: &CloudRevision,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<DriveRevisionPublication, CloudProfileError> {
        self.drive
            .prepare_revision(node, key, cancel, progress)
            .map_err(Into::into)
    }
    fn prepare_snapshot(
        &mut self,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
    ) -> Result<crate::DriveSnapshotPublication, CloudProfileError> {
        self.drive
            .prepare_snapshot(encrypted, checksum, key, cancel)
            .map_err(Into::into)
    }
    fn publish_snapshot(
        &mut self,
        intent: &mut crate::DriveSnapshotPublication,
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
        checkpoint: &mut dyn FnMut(&crate::DriveSnapshotPublication) -> Result<(), DriveError>,
    ) -> Result<DriveSnapshotReceipt, CloudProfileError> {
        let store = ConfigurationStore::open_existing(&self.profile)?;
        let (config, _) = store.load(&self.profile_key)?.unwrap();
        assert!(
            config
                .pending_drive_snapshot_publications(intent.route_id())?
                .iter()
                .any(|r| r == intent)
                || config
                    .drive_snapshot_publications()?
                    .values()
                    .any(|r| r.intent == *intent && r.complete.is_some())
        );
        let receipt = self.drive.publish_snapshot(
            intent, encrypted, checksum, key, cancel, progress, checkpoint,
        )?;
        if self.concurrent_edit_after_snapshot {
            let (mut current, revision) = store.load(&self.profile_key)?.unwrap();
            current.set_enabled("fixture:after-upload", true)?;
            store.save(&current, &self.profile_key, Some(&revision))?;
            self.concurrent_edit_after_snapshot = false;
        }
        Ok(receipt)
    }
    fn refresh_credentials(
        &mut self,
        config: &mut SaveborneConfiguration,
        _: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<bool, CloudProfileError> {
        // A sentinel models changed credentials here; OAuth grant validation has
        // separate protocol tests. This fixture checks commit-before-network order.
        if self.refresh_marker {
            config.set_enabled("fixture:refresh-committed", true)?;
            self.refresh_marker = false;
            if self.cancel_after_refresh {
                cancel.store(true, Ordering::Relaxed);
            }
            return Ok(true);
        }
        Ok(false)
    }
    fn connect(
        &mut self,
        route: &CloudSyncRoute,
        cancel: &AtomicBool,
    ) -> Result<(), CloudProfileError> {
        if self.unavailable{return Err(CloudProfileError::Drive(DriveError::Unavailable))}
        self.connections += 1;
        assert_eq!(route.id(), self.drive.route.id());
        self.drive.verify_route(cancel)?;
        if self.concurrent_edit {
            let store = ConfigurationStore::open_existing(&self.profile)?;
            let (mut config, revision) = store.load(&self.profile_key)?.unwrap();
            config.set_enabled("fixture:concurrent-setting", true)?;
            store.save(&config, &self.profile_key, Some(&revision))?;
            self.concurrent_edit = false;
        }
        Ok(())
    }
    fn publish(
        &mut self,
        intent: &DriveRevisionPublication,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<PublishedDriveRevision, CloudProfileError> {
        let store = ConfigurationStore::open_existing(&self.profile)?;
        let (config, _) = store.load(&self.profile_key)?.unwrap();
        assert!(
            config
                .pending_drive_publications(intent.route_id())?
                .iter()
                .any(|pending| pending == intent)
                || config
                    .drive_publications()?
                    .values()
                    .any(|r| r.intent == *intent && r.complete.is_some())
        );
        if self.assert_refresh_committed {
            assert_eq!(config.enabled("fixture:refresh-committed"), Some(true));
        }
        self.drive
            .publish_revision(intent, key, cancel, progress)
            .map_err(Into::into)
    }
    fn discover(
        &mut self,
        previous: &CloudHistory,
        key: &[u8],
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(TransferProgress),
    ) -> Result<VerifiedDriveHistory, CloudProfileError> {
        if self.publish_after_pin.front().is_some_and(|(pin, _)| pin.swap(false, std::sync::atomic::Ordering::SeqCst)) {
            self.drive.http.files = self.publish_after_pin.pop_front().unwrap().1;
        }
        if let Some(error)=self.history_error{return Err(CloudProfileError::Drive(error));}
        if self.history_fail_once {self.history_fail_once=false;return Err(CloudProfileError::Drive(DriveError::HistoryChanged));}
        self.drive
            .discover_revisions(previous, key, cancel, progress)
            .map_err(Into::into)
    }
}
fn worker_backend(fixture: &Fixture, drive: Drive<FakeHttp>) -> WorkerBackend {
    WorkerBackend {
        profile_key:PROFILE_KEY.to_vec(),
        unavailable:false,
        download_calls:0,
        fail_download:false,
        publish_after_pin: Default::default(),
        drive,
        profile: fixture.root.clone(),
        refresh_marker: false,
        cancel_after_refresh: false,
        concurrent_edit: false,
        connections: 0,
        history_fail_once: false,
        history_error: None,
        assert_refresh_committed: false,
        concurrent_edit_after_snapshot: false,
    }
}
fn run_worker(
    fixture: &Fixture,
    backend: &mut WorkerBackend,
    max_jobs: u16,
    cancel: &AtomicBool,
) -> Result<CloudProfileResult, CloudProfileError> {
    run_with_backend(
        &fixture.root,
        PROFILE_KEY,
        CloudProfileAction::ResumePublications {
            route_id: fixture.route.id().into(),
            max_jobs,
        },
        cancel,
        &mut |_| {},
        backend,
    )
}

#[test]
fn profile_worker_commits_before_create_persists_ack_and_history_and_avoids_unchanged_generations()
{
    let mut fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    fixture.config.remember_drive_publication(&intent).unwrap();
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    store.save(&fixture.config, PROFILE_KEY, None).unwrap();
    let mut backend = worker_backend(&fixture, drive);
    backend.refresh_marker = true;
    backend.assert_refresh_committed = true;
    let result = run_worker(&fixture, &mut backend, 4, &cancel).unwrap();
    assert_eq!(result.published_this_run, 1);
    assert_eq!(result.remaining_publications, 0);
    assert_eq!(result.history_revisions, 1);
    let (loaded, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(revision.sequence, result.profile_sequence);
    assert_eq!(
        loaded
            .cloud_history(fixture.route.id())
            .unwrap()
            .revision_count(),
        1
    );
    assert!(loaded.backup_key().unwrap().as_slice() == fixture.key.as_slice());
    let second = run_worker(&fixture, &mut backend, 4, &cancel).unwrap();
    assert_eq!(second.profile_sequence, result.profile_sequence);
    assert_eq!(second.published_this_run, 0);
    assert_eq!(backend.drive.http.posts, 1);
    assert_eq!(
        backend.drive.http.files["august_backup"].bytes,
        b"existing backup must remain unchanged"
    );
}

#[test]
fn profile_worker_rejects_stale_profile_before_create_and_retains_concurrent_settings() {
    let mut fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    fixture.config.remember_drive_publication(&intent).unwrap();
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    store.save(&fixture.config, PROFILE_KEY, None).unwrap();
    let mut backend = worker_backend(&fixture, drive);
    backend.concurrent_edit = true;
    assert!(matches!(
        run_worker(&fixture, &mut backend, 4, &cancel),
        Err(CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    let (loaded, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(loaded.enabled("fixture:concurrent-setting"), Some(true));
    assert_eq!(
        loaded
            .pending_drive_publications(fixture.route.id())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(backend.drive.http.posts, 0);
}

#[test]
fn profile_worker_keeps_uncertain_job_and_cancelled_verified_refresh_for_safe_resume() {
    let mut fixture = Fixture::new();
    let mut drive = fixture.drive();
    let node = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive
        .prepare_revision(&node, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    fixture.config.remember_drive_publication(&intent).unwrap();
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    store.save(&fixture.config, PROFILE_KEY, None).unwrap();
    let mut backend = worker_backend(&fixture, drive);
    backend.refresh_marker = true;
    backend.cancel_after_refresh = true;
    assert!(matches!(
        run_worker(&fixture, &mut backend, 4, &cancel),
        Err(CloudProfileError::Cancelled)
    ));
    assert_eq!(backend.connections, 0);
    assert_eq!(backend.drive.http.posts, 0);
    let (loaded, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(loaded.enabled("fixture:refresh-committed"), Some(true));
    assert_eq!(
        loaded
            .pending_drive_publications(fixture.route.id())
            .unwrap()
            .len(),
        1
    );
    cancel.store(false, Ordering::Relaxed);
    backend.drive.http.lose_ack = true;
    assert!(matches!(
        run_worker(&fixture, &mut backend, 4, &cancel),
        Err(CloudProfileError::Drive(DriveError::PublicationUncertain))
    ));
    assert_eq!(
        store
            .load(PROFILE_KEY)
            .unwrap()
            .unwrap()
            .0
            .pending_drive_publications(fixture.route.id())
            .unwrap()
            .len(),
        1
    );
    run_worker(&fixture, &mut backend, 4, &cancel).unwrap();
    assert_eq!(backend.drive.http.posts, 1);
}

#[test]
fn profile_worker_orders_pending_parent_before_child_and_respects_the_batch_limit() {
    let mut fixture = Fixture::new();
    let mut drive = fixture.drive();
    let root = fixture.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let receipt = drive
        .upload(
            &fixture.encrypted,
            &fixture.checksum,
            &fixture.key,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    let child = CloudRevision::from_verified_snapshot(
        &fixture.route,
        &receipt,
        &fixture.encrypted,
        &fixture.checksum,
        &fixture.key,
        [root.id().into()].into(),
        "2".repeat(64),
    )
    .unwrap();
    let child_intent = drive
        .prepare_revision(&child, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    let root_intent = drive
        .prepare_revision(&root, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    fixture
        .config
        .remember_drive_publication(&child_intent)
        .unwrap();
    fixture
        .config
        .remember_drive_publication(&root_intent)
        .unwrap();
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    store.save(&fixture.config, PROFILE_KEY, None).unwrap();
    let mut backend = worker_backend(&fixture, drive);
    let first = run_worker(&fixture, &mut backend, 1, &cancel).unwrap();
    assert_eq!(first.remaining_publications, 1);
    assert!(backend.drive.http.files.contains_key(root_intent.file_id()));
    assert!(
        !backend
            .drive
            .http
            .files
            .contains_key(child_intent.file_id())
    );
    let second = run_worker(&fixture, &mut backend, 1, &cancel).unwrap();
    assert_eq!(second.remaining_publications, 0);
    assert_eq!(second.history_revisions, 2);
    assert_eq!(backend.drive.http.posts, 2);
}

#[test]
fn profile_worker_invalid_bounds_missing_profile_account_and_unknown_parents_never_create_cloud_files()
 {
    let mut fixture = Fixture::new();
    let drive = fixture.drive();
    let mut backend = worker_backend(&fixture, drive);
    let cancel = AtomicBool::new(false);
    for max in [0, 17] {
        assert!(matches!(
            run_worker(&fixture, &mut backend, max, &cancel),
            Err(CloudProfileError::InvalidAction)
        ));
    }
    assert!(!fixture.root.join("saveborne-config-v1").exists());
    let client =
        GoogleOAuthClient::new("123-test.apps.googleusercontent.com".into(), None).unwrap();
    let action = || CloudProfileAction::RefreshHistory {
        route_id: fixture.route.id().into(),
    };
    assert!(matches!(
        run_profile_cloud_job(
            &fixture.root,
            PROFILE_KEY,
            &client,
            action(),
            &cancel,
            &mut |_| {}
        ),
        Err(CloudProfileError::Configuration(_))
    ));
    assert!(!fixture.root.join("saveborne-config-v1").exists());
    let store = ConfigurationStore::open(&fixture.root).unwrap();
    store.save(&fixture.config, PROFILE_KEY, None).unwrap();
    assert!(matches!(
        run_profile_cloud_job(
            &fixture.root,
            PROFILE_KEY,
            &client,
            action(),
            &cancel,
            &mut |_| {}
        ),
        Err(CloudProfileError::MissingAccount)
    ));
    let root = fixture.node(&mut backend.drive);
    let receipt = backend
        .drive
        .upload(
            &fixture.encrypted,
            &fixture.checksum,
            &fixture.key,
            &cancel,
            &mut |_| {},
        )
        .unwrap();
    let orphan = CloudRevision::from_verified_snapshot(
        &fixture.route,
        &receipt,
        &fixture.encrypted,
        &fixture.checksum,
        &fixture.key,
        [root.id().into()].into(),
        "2".repeat(64),
    )
    .unwrap();
    let intent = backend
        .drive
        .prepare_revision(&orphan, &fixture.key, &cancel, &mut |_| {})
        .unwrap();
    fixture.config.remember_drive_publication(&intent).unwrap();
    let (_, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    store
        .save(&fixture.config, PROFILE_KEY, Some(&revision))
        .unwrap();
    assert!(matches!(
        run_worker(&fixture, &mut backend, 4, &cancel),
        Err(CloudProfileError::Drive(DriveError::History(
            CloudHistoryError::MissingParents
        )))
    ));
    assert_eq!(backend.connections, 0);
    assert_eq!(backend.drive.http.posts, 0);
}

#[test]
fn profile_worker_handles_transient_readers_and_writers_without_replaying_drive() {
    use crate::{CloudProfileEvent, CloudProfilePhase};
    let f = Fixture::new();
    let mut drive = f.drive();
    let node = f.node(&mut drive);
    publish_receive_fixture(&f, &mut drive, &node);
    prepare_receive_fixture(&f);
    let mut backend = worker_backend(&f, drive);
    let posts = backend.drive.http.posts;
    let lock = f.root.join("saveborne-config-v1/profile.lock");
    for write_history in [true, false] {
        let mut reader = None;
        let mut scans = 0;
        let result = run_with_backend(
            &f.root, PROFILE_KEY, CloudProfileAction::RefreshHistory { route_id: f.route.id().into() },
            &AtomicBool::new(false), &mut |event| {
                if event == CloudProfileEvent::Phase(CloudProfilePhase::ReadingHistory) { scans += 1; }
                let stage = if write_history { CloudProfilePhase::SavingProfile } else { CloudProfilePhase::ReadingHistory };
                if event == CloudProfileEvent::Phase(stage) {
                    let guard = std::fs::OpenOptions::new().read(true).write(true).open(&lock).unwrap();
                    if write_history { guard.try_lock_shared().unwrap(); } else { guard.try_lock().unwrap(); }
                    reader = Some(std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(45));
                        drop(guard);
                    }));
                }
            }, &mut backend,
        );
        reader.unwrap().join().unwrap();
        assert_eq!(result.unwrap().history_revisions, 1);
        assert_eq!(scans, 1);
        assert_eq!(backend.drive.http.posts, posts);
    }
}

#[test]
fn vault_overview_history_retry_reads_again_without_creating_cloud_objects(){
    let f=Fixture::new();prepare_receive_fixture(&f);let mut backend=worker_backend(&f,f.drive());backend.history_fail_once=true;
    let result=run_with_backend(&f.root,PROFILE_KEY,CloudProfileAction::RefreshHistory{route_id:f.route.id().into()},&AtomicBool::new(false),&mut |_|{},&mut backend).unwrap();
    assert_eq!(result.history_revisions,0);assert!(!backend.history_fail_once);assert_eq!(backend.drive.http.posts,0);assert_eq!(backend.drive.http.snapshots,0);
}
