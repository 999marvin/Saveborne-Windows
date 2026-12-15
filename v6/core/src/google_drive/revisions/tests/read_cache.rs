use super::*;

fn setup()->(Fixture,Drive<FakeHttp>,RevisionReadCache,CloudHistory){
    let f=Fixture::new();let mut drive=f.drive();let node=f.node(&mut drive);
    publish_receive_fixture(&f,&mut drive,&node);
    drive.http.revision_reads=0;
    let history=CloudHistory::new(&f.route).unwrap();(f,drive,Default::default(),history)
}
fn observe(f:&Fixture,drive:&mut Drive<FakeHttp>,cache:&mut RevisionReadCache,previous:&CloudHistory)->Result<VerifiedDriveHistory,DriveError>{
    drive.discover_revisions_cached(previous,&f.key,&AtomicBool::new(false),&mut |_|{},Some(cache))
}
fn disk_worker(f:&Fixture)->RevisionReadCache{
    let mut cache=RevisionReadCache::default();cache.cache_encrypted_reads(&f.root);cache
}
fn disk_files(f:&Fixture)->Vec<PathBuf>{
    std::fs::read_dir(f.root.join("HistoryCache-v1")).unwrap().map(|entry|entry.unwrap().path()).filter(|path|path.file_name().unwrap()!="writer.lock").collect()
}
#[test]
fn history_disk_cache_writer_contention_never_blocks_sync_or_overwrites_a_cache(){
    let(f,mut drive,_,previous)=setup();let mut owner=disk_worker(&f);let lease=owner.disk.as_mut().unwrap().begin_observation(&AtomicBool::new(false)).unwrap();
    let first=observe(&f,&mut drive,&mut disk_worker(&f),&previous).unwrap();assert!(disk_files(&f).is_empty());
    drop(lease);let second=observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();assert_eq!(disk_files(&f).len(),1);
    let reads=drive.http.revision_reads;observe(&f,&mut drive,&mut disk_worker(&f),second.history()).unwrap();assert_eq!(drive.http.revision_reads,reads);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn history_disk_cache_new_worker_avoids_body_downloads_but_observes_two_fresh_catalogs(){
    let(f,mut drive,_,previous)=setup();let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);
    drive.http.revision_reads=0;let posts=drive.http.posts;
    let first=observe(&f,&mut drive,&mut disk_worker(&f),&previous).unwrap();
    assert_eq!(drive.http.revision_reads,2);let reads=drive.http.revision_reads;let lists=drive.http.list_calls;
    let second=observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();
    assert_eq!(drive.http.revision_reads,reads);assert_eq!(drive.http.list_calls-lists,2);assert_eq!(serde_json::to_value(second.history()).unwrap(),serde_json::to_value(first.history()).unwrap());assert_eq!(drive.http.posts,posts);
    let files=disk_files(&f);assert_eq!(files.len(),2);
    for path in files{let bytes=std::fs::read(&path).unwrap();assert!(bytes.starts_with(b"SBCRV1!\0"));assert_eq!(path.extension().unwrap(),"enc");assert!(!bytes.windows(b"synthetic-bearer".len()).any(|part|part==b"synthetic-bearer"));}
    assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn history_disk_cache_changed_metadata_missing_digest_and_bad_marker_force_provider_reads(){
    let(f,mut drive,_,previous)=setup();let mut first_cache=disk_worker(&f);let first=observe(&f,&mut drive,&mut first_cache,&previous).unwrap();
    let id=first_cache.entries.keys().next().unwrap().clone();let reads=drive.http.revision_reads;
    drive.http.files.get_mut(&id).unwrap().metadata["version"]=json!("2");drive.http.corrupt_doc=true;
    assert!(matches!(observe(&f,&mut drive,&mut disk_worker(&f),first.history()),Err(DriveError::VerificationFailed)));assert_eq!(drive.http.revision_reads,reads+1);
    drive.http.corrupt_doc=false;drive.http.files.get_mut(&id).unwrap().metadata.as_object_mut().unwrap().remove("sha256Checksum");
    observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();let reads=drive.http.revision_reads;
    observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();assert_eq!(drive.http.revision_reads,reads+1);
    drive.http.files.get_mut(&id).unwrap().metadata["properties"][REVISION_KEY]=json!("0".repeat(64));
    assert!(observe(&f,&mut drive,&mut disk_worker(&f),first.history()).is_err());
    assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn history_disk_cache_damaged_or_linked_entry_falls_back_without_replacing_existing_bytes(){
    for linked in [false,true]{
        let(f,mut drive,_,previous)=setup();let first=observe(&f,&mut drive,&mut disk_worker(&f),&previous).unwrap();let path=disk_files(&f).remove(0);
        std::fs::write(&path,b"damaged cache, not a save").unwrap();let alias=f.root.join("kept-cache-alias.enc");if linked{std::fs::hard_link(&path,&alias).unwrap();}
        let reads=drive.http.revision_reads;let second=observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();
        assert_eq!(serde_json::to_value(second.history()).unwrap(),serde_json::to_value(first.history()).unwrap());assert_eq!(drive.http.revision_reads,reads+1);assert_eq!(std::fs::read(&path).unwrap(),b"damaged cache, not a save");if linked{assert_eq!(std::fs::read(alias).unwrap(),b"damaged cache, not a save");}
        assert_eq!(disk_files(&f),vec![path]);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
    }
}
#[test]
fn history_disk_cache_cannot_hide_catalog_changes_or_history_rollback(){
    let(f,mut drive,_,previous)=setup();let mut first_cache=disk_worker(&f);let first=observe(&f,&mut drive,&mut first_cache,&previous).unwrap();let cached=disk_files(&f);
    drive.http.list_rounds=0;drive.http.bump_version_second_catalog=true;
    assert!(matches!(observe(&f,&mut drive,&mut disk_worker(&f),first.history()),Err(DriveError::HistoryChanged)));
    drive.http.bump_version_second_catalog=false;for id in first_cache.entries.keys(){drive.http.files.remove(id);}
    assert!(matches!(observe(&f,&mut drive,&mut disk_worker(&f),first.history()),Err(DriveError::History(CloudHistoryError::RollbackDetected))));assert_eq!(disk_files(&f),cached);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn history_disk_cache_route_key_and_cancellation_remain_required(){
    let(mut f,mut drive,_,previous)=setup();let mut first_cache=disk_worker(&f);let first=observe(&f,&mut drive,&mut first_cache,&previous).unwrap();let file=&first_cache.entries.values().next().unwrap().0;
    let untouched=f.root.join("cancelled-cache-parent");let mut cancelled_disk=DiskReadCache::for_profile(&untouched);assert!(cancelled_disk.begin_observation(&AtomicBool::new(true)).is_none());assert!(!untouched.exists());
    let disk=first_cache.disk.as_ref().unwrap();assert!(disk.read(&f.route,file,&f.key).is_some());assert!(disk.read(&f.route,file,&[b'9';64]).is_none());
    let foreign=f.config.create_cloud_route("google-drive".into(),"account_1".into(),"folder_other".into()).unwrap();assert!(disk.read(&foreign,file,&f.key).is_none());
    let before=drive.http.revision_reads;let cached=disk_files(&f);
    assert!(matches!(drive.discover_revisions_cached(first.history(),&[b'9';64],&AtomicBool::new(false),&mut |_|{},Some(&mut disk_worker(&f))),Err(DriveError::IdentityChanged)));
    assert!(matches!(drive.discover_revisions_cached(first.history(),&f.key,&AtomicBool::new(true),&mut |_|{},Some(&mut disk_worker(&f))),Err(DriveError::Cancelled)));
    assert_eq!(drive.http.revision_reads,before);assert_eq!(disk_files(&f),cached);
}
#[test]
fn history_disk_cache_unavailable_or_full_is_optional_and_preserves_owned_files(){
    for full in [false,true]{
        let(f,mut drive,_,previous)=setup();let root=f.root.join("HistoryCache-v1");
        if full{std::fs::create_dir(&root).unwrap();std::fs::File::create(root.join("kept.enc")).unwrap().set_len(HISTORY_TRANSFER_LIMIT).unwrap();}else{std::fs::write(&root,b"existing file, not a cache directory").unwrap();}
        let first=observe(&f,&mut drive,&mut disk_worker(&f),&previous).unwrap();let reads=drive.http.revision_reads;
        observe(&f,&mut drive,&mut disk_worker(&f),first.history()).unwrap();assert_eq!(drive.http.revision_reads,reads+1);
        if full{assert_eq!(disk_files(&f),vec![root.join("kept.enc")]);assert_eq!(std::fs::metadata(root.join("kept.enc")).unwrap().len(),HISTORY_TRANSFER_LIMIT);}else{assert_eq!(std::fs::read(root).unwrap(),b"existing file, not a cache directory");}
        assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
    }
}

fn completed_setup() -> (Fixture, Drive<FakeHttp>, DriveRevisionPublication, PublishedDriveRevision) {
    let f = Fixture::new();
    let mut drive = f.drive();
    let node = f.node(&mut drive);
    let cancel = AtomicBool::new(false);
    let intent = drive.prepare_revision(&node, &f.key, &cancel, &mut |_| {}).unwrap();
    let receipt = drive.publish_revision(&intent, &f.key, &cancel, &mut |_| {}).unwrap();
    drive.http.revision_reads = 0;
    (f, drive, intent, receipt)
}

#[test]
fn history_completed_publications_reuse_authenticated_local_bytes_with_fresh_catalogs() {
    let (f, mut drive, intent, receipt) = completed_setup();
    let previous = CloudHistory::new(&f.route).unwrap();
    let mut cache = RevisionReadCache::from_completed(&f.route,
        [PublicationRecord { intent, complete: Some(receipt) }],
        &f.key, &AtomicBool::new(false)).unwrap();
    let lists = drive.http.list_calls;
    let posts = drive.http.posts;
    let observed = observe(&f, &mut drive, &mut cache, &previous).unwrap();
    assert_eq!(observed.history().revision_count(), 1);
    assert_eq!(drive.http.revision_reads, 0);
    assert_eq!(drive.http.list_calls - lists, 2);
    assert_eq!(drive.http.posts, posts);
    assert_eq!(std::fs::read(&f.source).unwrap(), f.original);
}

#[test]
fn history_completed_publications_pending_foreign_and_new_documents_are_read() {
    for pending in [true, false] {
        let (f, mut drive, mut intent, receipt) = completed_setup();
        if !pending { intent.route = "foreign-route".into(); }
        let record = PublicationRecord { intent, complete: (!pending).then_some(receipt) };
        let mut cache = RevisionReadCache::from_completed(&f.route, [record], &f.key, &AtomicBool::new(false)).unwrap();
        let previous = CloudHistory::new(&f.route).unwrap();
        observe(&f, &mut drive, &mut cache, &previous).unwrap();
        assert_eq!(drive.http.revision_reads, 1);
    }
    let (f, mut drive, intent, receipt) = completed_setup();
    let mut cache = RevisionReadCache::from_completed(&f.route,
        [PublicationRecord { intent, complete: Some(receipt) }], &f.key, &AtomicBool::new(false)).unwrap();
    let node = f.node(&mut drive);
    publish_receive_fixture(&f, &mut drive, &node);
    drive.http.revision_reads = 0;
    let observed = observe(&f, &mut drive, &mut cache, &CloudHistory::new(&f.route).unwrap()).unwrap();
    assert_eq!(observed.history().revision_count(), 2);
    assert_eq!(drive.http.revision_reads, 1);
}

#[test]
fn history_completed_publications_require_live_digest_size_and_revision_marker() {
    for change in ["missing_hash", "hash", "size", "marker"] {
        let (f, mut drive, intent, receipt) = completed_setup();
        let id = intent.file.clone();
        let mut cache = RevisionReadCache::from_completed(&f.route,
            [PublicationRecord { intent, complete: Some(receipt) }], &f.key, &AtomicBool::new(false)).unwrap();
        let metadata = &mut drive.http.files.get_mut(&id).unwrap().metadata;
        match change {
            "missing_hash" => { metadata.as_object_mut().unwrap().remove("sha256Checksum"); }
            "hash" => metadata["sha256Checksum"] = json!("0".repeat(64)),
            "size" => metadata["size"] = json!((metadata["size"].as_str().unwrap().parse::<u64>().unwrap() + 1).to_string()),
            "marker" => metadata["properties"][REVISION_KEY] = json!("0".repeat(64)),
            _ => unreachable!(),
        }
        let result = observe(&f, &mut drive, &mut cache, &CloudHistory::new(&f.route).unwrap());
        assert_eq!(drive.http.revision_reads, 1, "{change}");
        assert_eq!(result.is_ok(), change == "missing_hash", "{change}");
        assert_eq!(std::fs::read(&f.source).unwrap(), f.original);
    }
}

#[test]
fn history_completed_publications_never_mask_churn_corruption_or_rollback() {
    let (f, mut drive, intent, receipt) = completed_setup();
    let id = intent.file.clone();
    let mut cache = RevisionReadCache::from_completed(&f.route,
        [PublicationRecord { intent, complete: Some(receipt) }], &f.key, &AtomicBool::new(false)).unwrap();
    let previous = CloudHistory::new(&f.route).unwrap();
    drive.http.list_rounds = 0;
    drive.http.bump_version_second_catalog = true;
    assert!(matches!(observe(&f, &mut drive, &mut cache, &previous), Err(DriveError::HistoryChanged)));
    assert!(cache.entries.is_empty());
    drive.http.bump_version_second_catalog = false;
    let first = observe(&f, &mut drive, &mut cache, &previous).unwrap();
    let reads = drive.http.revision_reads;
    drive.http.files.get_mut(&id).unwrap().metadata["version"] = json!("3");
    drive.http.corrupt_doc = true;
    assert!(matches!(observe(&f, &mut drive, &mut cache, first.history()), Err(DriveError::VerificationFailed)));
    assert_eq!(drive.http.revision_reads, reads + 1);
    drive.http.files.remove(&id);
    assert!(matches!(observe(&f, &mut drive, &mut cache, first.history()), Err(DriveError::History(CloudHistoryError::RollbackDetected))));
}

#[test]
fn history_completed_publications_reject_bad_local_records_key_and_cancellation() {
    let (f, _, intent, receipt) = completed_setup();
    let good = PublicationRecord { intent, complete: Some(receipt) };
    for change in ["ciphertext", "receipt", "key", "cancel", "duplicate"] {
        let mut record = good.clone();
        if change == "ciphertext" { record.intent.ciphertext = STANDARD.encode([1u8; 64]); }
        if change == "receipt" { record.complete.as_mut().unwrap().sha256 = "0".repeat(64); }
        let records = if change == "duplicate" { vec![record.clone(), record] } else { vec![record] };
        let key = if change == "key" { &[b'9'; 64][..] } else { &f.key };
        assert!(RevisionReadCache::from_completed(&f.route, records, key, &AtomicBool::new(change == "cancel")).is_err(), "{change}");
    }
}
#[test]
fn history_read_cache_reuses_only_authenticated_unchanged_documents_with_two_fresh_catalogs(){
    let(f,mut drive,mut cache,previous)=setup();let first=observe(&f,&mut drive,&mut cache,&previous).unwrap();
    let reads=drive.http.revision_reads;assert_eq!(reads,1);let lists=drive.http.list_calls;
    let next=observe(&f,&mut drive,&mut cache,first.history()).unwrap();assert_eq!(drive.http.revision_reads,reads);assert_eq!(drive.http.list_calls-lists,2);assert_eq!(next.history().revision_count(),1);
    // A genuinely new revision is read/authenticated, while the old one is reused.
    let node=f.node(&mut drive);publish_receive_fixture(&f,&mut drive,&node);
    let reads=drive.http.revision_reads;let next=observe(&f,&mut drive,&mut cache,next.history()).unwrap();assert_eq!(drive.http.revision_reads-reads,1);assert_eq!(next.history().revision_count(),2);
    assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}
#[test]
fn history_read_cache_changed_metadata_missing_hash_and_corruption_force_authentication(){
    let(f,mut drive,mut cache,previous)=setup();let first=observe(&f,&mut drive,&mut cache,&previous).unwrap();
    let id=cache.entries.keys().next().unwrap().clone();let reads=drive.http.revision_reads;
    drive.http.files.get_mut(&id).unwrap().metadata["version"]=json!("2");drive.http.corrupt_doc=true;
    assert!(matches!(observe(&f,&mut drive,&mut cache,first.history()),Err(DriveError::VerificationFailed)));assert_eq!(drive.http.revision_reads,reads+1);assert_eq!(cache.entries[&id].0.version.as_deref(),Some("1"));
    drive.http.corrupt_doc=false;drive.http.files.get_mut(&id).unwrap().metadata.as_object_mut().unwrap().remove("sha256Checksum");
    let next=observe(&f,&mut drive,&mut cache,first.history()).unwrap();let reads=drive.http.revision_reads;
    observe(&f,&mut drive,&mut cache,next.history()).unwrap();assert_eq!(drive.http.revision_reads,reads+1);
}
#[test]
fn history_read_cache_never_hides_catalog_changes_rollback_or_wrong_key(){
    let(f,mut drive,mut cache,previous)=setup();let first=observe(&f,&mut drive,&mut cache,&previous).unwrap();
    let known=cache.entries.len();drive.http.list_rounds=0;drive.http.bump_version_second_catalog=true;
    assert!(matches!(observe(&f,&mut drive,&mut cache,first.history()),Err(DriveError::HistoryChanged)));assert_eq!(cache.entries.len(),known);
    drive.http.bump_version_second_catalog=false;
    assert!(matches!(drive.discover_revisions_cached(first.history(),&[b'9';64],&AtomicBool::new(false),&mut |_|{},Some(&mut cache)),Err(DriveError::IdentityChanged)));
    for id in cache.entries.keys(){drive.http.files.remove(id);}
    assert!(matches!(observe(&f,&mut drive,&mut cache,first.history()),Err(DriveError::History(CloudHistoryError::RollbackDetected))));assert_eq!(cache.entries.len(),known);
}
#[test]
fn history_settling_rechecks_two_transient_list_changes_without_replaying_publications(){
    let(f,mut drive,_,previous)=setup();drive.http.unstable_catalog_rounds=4;
    let mut backend=worker_backend(&f,drive);let posts=backend.drive.http.posts;
    let observed=backend.discover_with_retry(&previous,&f.key,&AtomicBool::new(false),&mut |_|{}).unwrap();
    assert_eq!(observed.history().revision_count(),1);assert_eq!(backend.drive.http.list_calls,6);assert_eq!(backend.drive.http.posts,posts);assert_eq!(previous.revision_count(),0);
}
#[test]
fn history_settling_remains_bounded_when_provider_does_not_stabilize(){
    let(f,mut drive,_,previous)=setup();drive.http.unstable_catalog_rounds=100;
    let mut backend=worker_backend(&f,drive);let posts=backend.drive.http.posts;
    assert!(matches!(backend.discover_with_retry(&previous,&f.key,&AtomicBool::new(false),&mut |_|{}),Err(CloudProfileError::Drive(DriveError::HistoryChanged))));
    assert_eq!(backend.drive.http.list_calls,6);assert_eq!(backend.drive.http.posts,posts);assert_eq!(previous.revision_count(),0);
}
#[test]
fn history_settling_does_not_retry_payload_corruption(){
    let(f,mut drive,_,previous)=setup();drive.http.corrupt_doc=true;
    let mut backend=worker_backend(&f,drive);let posts=backend.drive.http.posts;
    assert!(matches!(backend.discover_with_retry(&previous,&f.key,&AtomicBool::new(false),&mut |_|{}),Err(CloudProfileError::Drive(DriveError::VerificationFailed))));
    assert_eq!(backend.drive.http.list_calls,1);assert_eq!(backend.drive.http.posts,posts);
}
#[test]
fn history_settling_cancellation_stops_before_another_observation(){
    let(f,mut drive,_,previous)=setup();drive.http.unstable_catalog_rounds=100;
    let mut backend=worker_backend(&f,drive);let cancel=AtomicBool::new(false);let began=AtomicBool::new(false);
    std::thread::scope(|scope|{
        scope.spawn(||{while !began.load(Ordering::Relaxed){std::thread::sleep(std::time::Duration::from_millis(1));}std::thread::sleep(std::time::Duration::from_millis(25));cancel.store(true,Ordering::Relaxed);});
        assert!(matches!(backend.discover_with_retry(&previous,&f.key,&cancel,&mut |_|{began.store(true,Ordering::Relaxed);}),Err(CloudProfileError::Cancelled|CloudProfileError::Drive(DriveError::Cancelled))));
    });
    assert!(backend.drive.http.list_calls<=2);assert_eq!(std::fs::read(&f.source).unwrap(),f.original);
}

#[test]
fn history_audit_reports_metadata_churn_and_authentication_without_writes(){
    let(f,mut drive,_,_)=setup();drive.http.bump_version_second_catalog=true;let posts=drive.http.posts;
    let audit=drive.audit_history(&f.key,&AtomicBool::new(false)).unwrap();assert_eq!(audit["audit_only"],true);assert_eq!(audit["sample_authenticated"],true);assert_eq!(audit["version_only_changes"],1);assert_eq!(audit["digest_changes"],0);assert_eq!(drive.http.posts,posts);
    drive.http.corrupt_doc=true;let audit=drive.audit_history(&f.key,&AtomicBool::new(false)).unwrap();assert_eq!(audit["sample_authenticated"],false);assert_ne!(audit["sample_status"],0);assert_eq!(drive.http.posts,posts);
}
