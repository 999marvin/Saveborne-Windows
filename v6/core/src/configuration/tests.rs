use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

const KEY: [u8; 64] = [b'4'; 64];

#[test]
fn profile_scan_checks_old_manifests_and_forks_and_skips_uncommitted_generations() {
    let f = Fixture::new();
    let store = ConfigurationStore::open(&f.0).unwrap();
    let cfg = f.config();
    let first = store.save(&cfg, &KEY, None).unwrap();
    let head = store.save(&cfg, &KEY, Some(&first)).unwrap();
    let fork = store.directory.join(format!("{:016x}-{}", first.sequence, "a".repeat(32)));
    fs::create_dir(&fork).unwrap();
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, head);

    let old = store.directory.join(first.id).join("record.json");
    let mut record: Record = serde_json::from_slice(&fs::read(&old).unwrap()).unwrap();
    record.revision.id = fork.file_name().unwrap().to_str().unwrap().into();
    let duplicate = fork.join("record.json");
    fs::write(&duplicate, serde_json::to_vec(&record).unwrap()).unwrap();
    assert!(matches!(store.load(&KEY), Err(ConfigurationError::InvalidStore)));
    fs::remove_file(duplicate).unwrap();
    fs::write(&old, b"damaged").unwrap();
    assert!(matches!(store.load(&KEY), Err(ConfigurationError::InvalidStore)));
}

#[test]
fn profile_scan_rejects_redirects_even_if_the_record_is_absent() {
    let f = Fixture::new();
    let store = ConfigurationStore::open(&f.0).unwrap();
    store.save(&f.config(), &KEY, None).unwrap();
    let outside = f.0.join("elsewhere");
    fs::create_dir(&outside).unwrap();
    let link = store.directory.join("interrupted");
    #[cfg(windows)]
    {
        let output = std::process::Command::new("cmd").args(["/d","/c","mklink","/J"])
            .arg(&link).arg(&outside).output().unwrap();
        assert!(output.status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(matches!(store.load(&KEY), Err(ConfigurationError::UnsafePath)));
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}

#[cfg(windows)]
#[test]
fn profile_scan_supports_a_directory_with_an_existing_writer_handle() {
    use std::os::windows::fs::OpenOptionsExt;
    let f = Fixture::new();
    let store = ConfigurationStore::open(&f.0).unwrap();
    let revision = store.save(&f.config(), &KEY, None).unwrap();
    let _writer = File::options().write(true).share_mode(7).custom_flags(0x0200_0000)
        .open(store.directory.join(&revision.id)).unwrap();
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, revision);
}
#[test]
fn operation_presentation_rebase_preserves_renames_across_worker_commits_and_strict_cas(){
    let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let original=f.config();let revision=store.save(&original,&KEY,None).unwrap();
    let(mut worker,_)=store.load(&KEY).unwrap().unwrap();
    edit_profile_target_settings(&f.0,&KEY,&f.0,&revision,TargetEdit::Rename{id:"mgba:other".into(),name:Some("First rename".into())}).unwrap();
    assert!(store.operation_revision_matches(&KEY,&revision).unwrap());
    worker.set_enabled("mgba:worker",true).unwrap();
    assert_eq!(store.save(&worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);
    let revision=store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap();
    assert_eq!(worker.target_display_name("mgba:other"),Some("First rename"));
    edit_profile_target_settings(&f.0,&KEY,&f.0,&revision,TargetEdit::Rename{id:"mgba:other".into(),name:Some("Second rename".into())}).unwrap();
    worker.set_enabled("mgba:worker-two",true).unwrap();
    store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap();
    let(current,_)=store.load(&KEY).unwrap().unwrap();assert_eq!(current.target_display_name("mgba:other"),Some("Second rename"));
    assert_eq!(current.enabled("mgba:worker"),Some(true));assert_eq!(current.enabled("mgba:worker-two"),Some(true));
}
#[test]
fn operation_presentation_rebase_refuses_protected_changes_and_conflicting_names(){
    for kind in 0..4{
        let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let original=SaveborneConfiguration::fresh().unwrap();let revision=store.save(&original,&KEY,None).unwrap();
        let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();
        match kind{0=>current.set_enabled("mgba:source",false).unwrap(),1=>{current.value["cloud"]["recovery_key"]=json!("2".repeat(64));},2=>{current.create_cloud_route("google-drive".into(),"test-account".into(),"test-vault".into()).unwrap();},_=>{current.value["saveborne_target_names"]=json!({"mgba:other":"User choice"});worker.value["saveborne_target_names"]=json!({"mgba:other":"Worker choice"});}}
        let latest=store.save(&current,&KEY,Some(&revision)).unwrap();
        assert_eq!(store.operation_revision_matches(&KEY,&revision).unwrap(),kind==3);
        assert_eq!(store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);
        assert_eq!(store.load(&KEY).unwrap().unwrap().1,latest);
    }
}
#[test]
fn operation_presentation_rebase_authenticates_the_historical_generation(){
    let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let original=f.config();let revision=store.save(&original,&KEY,None).unwrap();
    let(mut worker,_)=store.load(&KEY).unwrap().unwrap();edit_profile_target_settings(&f.0,&KEY,&f.0,&revision,TargetEdit::Rename{id:"mgba:other".into(),name:Some("Current name".into())}).unwrap();
    let latest=store.load(&KEY).unwrap().unwrap().1;
    fs::write(store.directory.join(&revision.id).join("config.enc"),b"corrupted synthetic historical ciphertext").unwrap();
    assert!(store.operation_revision_matches(&KEY,&revision).is_err());assert!(store.save_operation(&mut worker,&KEY,Some(&revision)).is_err());
    assert_eq!(store.load(&KEY).unwrap().unwrap().1,latest);
}
#[test]
fn hidden_library_entries_preserve_data_and_restore_previous_enabled_policy(){
    let f=Fixture::new();let parent=f.0.join("Profile");fs::create_dir(&parent).unwrap();let source=f.0.join("save.dat");fs::write(&source,b"synthetic progress").unwrap();let store=ConfigurationStore::open(&parent).unwrap();let original=f.config();let before=original.source_policy_fingerprint().unwrap();let mut revision=store.save(&original,&KEY,None).unwrap();
    for id in ["custom:Öther","xemu:hdd","mgba:automatic.sav"]{edit_profile_target_settings(&parent,&KEY,&f.0,&revision,TargetEdit::Hide{id:id.into(),name:"Fixture game".into()}).unwrap();let(hidden,next)=store.load(&KEY).unwrap().unwrap();revision=next;assert!(hidden.target_hidden(id));assert!(!hidden.target_publication_enabled(id));assert_eq!(hidden.enabled(id),Some(false));assert_eq!(read_profile_target_settings(&parent,&KEY).unwrap().hidden_targets.get(id).unwrap(),"Fixture game");assert!(hidden.value["cloud"]==original.value["cloud"]);assert!(hidden.value["custom_targets"]==original.value["custom_targets"]);
        edit_profile_target_settings(&parent,&KEY,&f.0,&revision,TargetEdit::RestoreHidden{id:id.into()}).unwrap();let(restored,next)=store.load(&KEY).unwrap().unwrap();revision=next;assert!(!restored.target_hidden(id));assert_eq!(restored.enabled(id),original.enabled(id));assert_eq!(restored.source_policy_fingerprint().unwrap(),before);
    }assert_eq!(fs::read(source).unwrap(),b"synthetic progress");
}
#[test]
fn removing_an_active_game_is_refused_without_changing_configuration(){
    let f=Fixture::new();let executable=f.0.join("Fixture.exe");fs::write(&executable,b"synthetic program, never run").unwrap();#[cfg(unix)]{use std::os::unix::fs::PermissionsExt;fs::set_permissions(&executable,fs::Permissions::from_mode(0o700)).unwrap();}
    let mut config=SaveborneConfiguration::fresh().unwrap();let binding=config.register_launch_binding(crate::LaunchBindingSpec{name:"Fixture".into(),executable:executable.to_str().unwrap().into(),arguments:vec![],working_directory:f.0.to_str().unwrap().into(),targets:vec!["mgba:fixture.sav".into()],destination:None,offline_policy:crate::OfflinePlayPolicy::AllowPlayAndQueue,tracking:crate::LaunchTracking::OwnedProcessTree,enabled:true}).unwrap();config.prepare_launch_session(binding.id()).unwrap();let store=ConfigurationStore::open(&f.0).unwrap();let revision=store.save(&config,&KEY,None).unwrap();assert!(matches!(edit_profile_target_settings(&f.0,&KEY,&f.0,&revision,TargetEdit::Hide{id:"mgba:fixture.sav".into(),name:"Fixture".into()}),Err(TargetSettingsError::Configuration(ConfigurationError::Busy))));assert_eq!(store.load(&KEY).unwrap().unwrap().1,revision);
}
#[test]
#[cfg(feature = "experimental-restore")]
fn recovery_candidates_preserve_current_key_and_revision() {
    let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();
    let mut config=f.config();config.value["cloud"]["recovery_key"]=json!("1".repeat(64));let old=config.backup_key().unwrap();
    let first=store.save(&config,&KEY,None).unwrap();
    config.value["cloud"]["recovery_key"]=json!("2".repeat(64));
    let current=store.save(&config,&KEY,Some(&first)).unwrap();
    let keys=store.retained_backup_keys(&KEY).unwrap();
    assert_eq!(keys.len(),2);
    assert!(keys.iter().any(|k|**k==*old));
    assert!(keys.iter().any(|k|**k==*config.backup_key().unwrap()));
    let (unchanged,revision)=store.load(&KEY).unwrap().unwrap();
    assert_eq!(revision,current);assert_eq!(*unchanged.backup_key().unwrap(),*config.backup_key().unwrap());
}
#[test]
fn game_presentation_rename_preserves_identity_and_rejects_stale_edits() {
    let f = Fixture::new();
    let parent = f.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let original = f.config();
    let identity = original.value["custom_targets"].clone();
    let cloud = original.value["cloud"].clone();
    let revision = store.save(&original, &KEY, None).unwrap();
    edit_profile_target_settings(
        &parent,
        &KEY,
        &f.0,
        &revision,
        TargetEdit::Rename {
            id: "custom:Öther".into(),
            name: Some("Paper Mario".into()),
        },
    )
    .unwrap();
    let (updated, current) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(
        updated.target_display_name("custom:Öther"),
        Some("Paper Mario")
    );
    assert_eq!(updated.value["custom_targets"], identity);
    assert_eq!(updated.value["cloud"], cloud);
    assert!(matches!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &f.0,
            &revision,
            TargetEdit::Rename {
                id: "custom:Öther".into(),
                name: Some("Stale".into())
            }
        ),
        Err(TargetSettingsError::Configuration(
            ConfigurationError::Changed
        ))
    ));
    edit_profile_target_settings(
        &parent,
        &KEY,
        &f.0,
        &current,
        TargetEdit::Rename {
            id: "custom:Öther".into(),
            name: None,
        },
    )
    .unwrap();
    assert_eq!(
        store
            .load(&KEY)
            .unwrap()
            .unwrap()
            .0
            .target_display_name("custom:Öther"),
        None
    );
}
#[test]
fn game_presentation_artwork_is_a_checked_reference_and_keeps_image_bytes() {
    use base64::Engine as _;
    let f = Fixture::new();
    let parent = f.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let image = f.0.join("custom.png");
    let bytes=base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a4xkAAAAASUVORK5CYII=").unwrap();
    fs::write(&image, &bytes).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store.save(&f.config(), &KEY, None).unwrap();
    edit_profile_target_settings(
        &parent,
        &KEY,
        &f.0,
        &revision,
        TargetEdit::Artwork {
            id: "custom:Öther".into(),
            path: Some(image.clone()),
        },
    )
    .unwrap();
    let (updated, current) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(updated.target_artwork("custom:Öther"), image.to_str());
    let held = edit_profile_target_settings(
        &parent,
        &KEY,
        &f.0,
        &current,
        TargetEdit::Artwork {
            id: "custom:Öther".into(),
            path: Some(parent.join("image.png")),
        },
    );
    assert!(matches!(held, Err(TargetSettingsError::UnsafePath)));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, current);
    assert_eq!(fs::read(&image).unwrap(), bytes);
    edit_profile_target_settings(
        &parent,
        &KEY,
        &f.0,
        &current,
        TargetEdit::Artwork {
            id: "custom:Öther".into(),
            path: None,
        },
    )
    .unwrap();
    assert!(
        store
            .load(&KEY)
            .unwrap()
            .unwrap()
            .0
            .target_artwork("custom:Öther")
            .is_none()
    );
    assert_eq!(fs::read(image).unwrap(), bytes);
}
#[test]
fn publication_respects_custom_record_flags_global_overrides_and_opt_in_stores() {
    let f = Fixture::new();
    let mut config = f.config();
    assert!(config.target_publication_enabled("custom:Öther"));
    config.value["enabled_targets"]
        .as_object_mut()
        .unwrap()
        .remove("custom:Öther");
    assert!(!config.target_publication_enabled("custom:Öther"));
    config.set_enabled("custom:Öther", true).unwrap();
    assert!(config.target_publication_enabled("custom:Öther"));
    config.set_enabled("custom:Öther", false).unwrap();
    assert!(!config.target_publication_enabled("custom:Öther"));
    for id in ["xemu:hdd", "xenia:content", "quiver:port"] {
        assert!(!config.target_publication_enabled(id));
        config.set_enabled(id, true).unwrap();
        assert!(config.target_publication_enabled(id));
    }
}
#[test]
fn offline_cloud_overview_is_allowlisted_and_does_not_change_profile_or_credentials() {
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let key_before = config.backup_key().unwrap();
    config.value["cloud"]["provider"] = json!("rclone");
    config.value["cloud"]["remote"] = json!(TOKEN);
    let account = "synthetic_account";
    let client = "123-fixture.apps.googleusercontent.com";
    config.value["saveborne_google_accounts"] = json!({crate::google_oauth::account_storage_id(account,client):{"account":account,"client":client,"refresh":TOKEN,"scope":"https://www.googleapis.com/auth/drive.file"}});
    let route = config
        .create_cloud_route("google-drive".into(), account.into(), "vault_1".into())
        .unwrap();
    config.select_cloud_route(route.id()).unwrap();
    let revision = store.save(&config, &KEY, None).unwrap();
    let before = fs::read(fixture.0.join("legacy.json")).ok();
    let view = read_profile_cloud_overview(&fixture.0, &KEY).unwrap();
    assert!(
        view.recovery_key_valid && !view.recovery_copy_confirmed && view.legacy_cloud_configured
    );
    assert_eq!(view.accounts.len(), 1);
    assert_eq!(view.accounts[0].account_identity, account);
    assert!(view.routes[0].selected && view.routes[0].matches_current_key);
    assert_eq!(view.routes[0].cached_revisions, Some(0));
    let json = serde_json::to_string(&view).unwrap();
    assert!(
        !json.contains(TOKEN)
            && !json.contains("refresh\"")
            && !json.contains("recovery_key\"")
            && !json.contains("key_context")
    );
    let (unchanged, current) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(current, revision);
    assert_eq!(
        unchanged.backup_key().unwrap().as_slice(),
        key_before.as_slice()
    );
    assert_eq!(fs::read(fixture.0.join("legacy.json")).ok(), before);
    config.record_recovery_key_export().unwrap();
    store.save(&config, &KEY, Some(&revision)).unwrap();
    assert!(
        read_profile_cloud_overview(&fixture.0, &KEY)
            .unwrap()
            .recovery_copy_confirmed
    );
}
#[test]
fn offline_cloud_overview_keeps_different_key_routes_held_without_loading_their_history() {
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let mut other = SaveborneConfiguration::fresh().unwrap();
    let route = other
        .create_cloud_route(
            "google-drive".into(),
            "other_account".into(),
            "other_vault".into(),
        )
        .unwrap();
    config.value["saveborne_cloud_routes"] = other.value["saveborne_cloud_routes"].clone();
    let revision = store.save(&config, &KEY, None).unwrap();
    let view = read_profile_cloud_overview(&fixture.0, &KEY).unwrap();
    assert!(
        view.routes.len() == 1
            && view.routes[0].id == route.id()
            && !view.routes[0].matches_current_key
            && !view.routes[0].selected
    );
    assert!(view.routes[0].cached_revisions.is_none() && view.routes[0].pending_uploads.is_none());
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, revision);
    assert!(matches!(
        read_profile_cloud_overview(&fixture.0, &[b'5'; 64]),
        Err(ConfigurationError::Authentication)
    ));
}

#[test]
fn offline_cloud_devices_keep_local_publisher_first_and_bound_rows_without_writes() {
    let fixture=Fixture::new();let store=ConfigurationStore::open(&fixture.0).unwrap();let mut config=SaveborneConfiguration::fresh().unwrap();
    let local=config.cloud_device_identity().unwrap().unwrap().to_owned();let route=config.create_cloud_route("google-drive".into(),"synthetic_account".into(),"vault_devices".into()).unwrap();config.select_cloud_route(route.id()).unwrap();
    let mut history=crate::CloudHistory::new(&route).unwrap();let mut nodes=vec![];
    for index in 0..35 {
        let signature=format!("{index:064x}");let snapshot=crate::LocalSnapshot{schema:1,id:format!("{index:032x}"),created_unix:1,created_at:"2026-12-07T00:00:00Z".into(),device:"Synthetic".into(),app_version:"Test".into(),encrypted_bytes:1024,sha256:"e".repeat(64),targets:vec![crate::SnapshotTarget{id:"custom:fixture".into(),name:"Fixture".into(),emulator:"Fixture".into(),kind:"FILE".into(),content_signature:signature}],skipped_targets:0,format_schema:1,required_groups:vec![]};
        let receipt=serde_json::from_value(json!({"route":route.id(),"account":route.account_identity(),"folder":route.vault_identity(),"key_context":route.key_context(),"file_id":format!("blob_{index}"),"bytes":1024,"sha256":snapshot.sha256})).unwrap();
        nodes.push(crate::CloudRevision::from_snapshot(&route,&receipt,&snapshot,Default::default(),if index==0{local.clone()}else{format!("{index:064x}")}).unwrap());
    }
    history.observe_remote(nodes).unwrap();config.set_cloud_history(route.id(),&history).unwrap();let before=store.save(&config,&KEY,None).unwrap();
    let view=read_profile_cloud_overview(&fixture.0,&KEY).unwrap();let vault=view.routes[0].vault.as_ref().unwrap();assert_eq!(vault.device_count,35);assert_eq!(vault.devices.len(),32);assert!(vault.devices[0].this_device);assert_eq!(vault.devices[0].identity,local);assert_eq!(vault.devices.iter().filter(|d|d.this_device).count(),1);assert_eq!(store.load(&KEY).unwrap().unwrap().1,before);
    // Explicit, synthetic-only artifact for an authorized native UI check. The
    // host imports it into a fresh DPAPI profile; never export a real profile.
    if let Some(directory)=std::env::var_os("SAVEBORNE_DEVICE_UI_FIXTURE") {
        use std::io::Write;
        let directory=fs::canonicalize(directory).unwrap();let temp=fs::canonicalize(std::env::temp_dir()).unwrap();assert_eq!(directory.parent(),Some(temp.as_path()));assert!(directory.file_name().unwrap().to_string_lossy().starts_with("saveborne-device-ui-fixture-"));
        let mut file=fs::OpenOptions::new().write(true).create_new(true).open(directory.join("synthetic-profile.json")).unwrap();file.write_all(&serde_json::to_vec(&config.value).unwrap()).unwrap();file.sync_all().unwrap();
    }
}
use super::target_settings::*;

#[test]
fn target_settings_batch_is_atomic_and_rejects_nested_batches() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store.save(&fixture.config(), &KEY, None).unwrap();
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::Batch {
                changes: vec![
                    TargetEdit::Enabled {
                        id: "xemu:hdd".into(),
                        enabled: true
                    },
                    TargetEdit::RemoveCustom {
                        id: "custom:missing".into()
                    },
                ]
            }
        ),
        Err(TargetSettingsError::MissingTarget)
    );
    let (unchanged, current) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(current, revision);
    assert_eq!(unchanged.enabled("xemu:hdd"), Some(false));
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::Batch {
                changes: vec![TargetEdit::Batch { changes: vec![] }]
            }
        ),
        Err(TargetSettingsError::InvalidEdit)
    );
    assert!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::Batch {
                changes: vec![
                    TargetEdit::Enabled {
                        id: "xemu:hdd".into(),
                        enabled: true
                    },
                    TargetEdit::CemuSystemTitles { visible: false },
                ]
            }
        )
        .unwrap()
    );
    let (updated, current) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(current.sequence, revision.sequence + 1);
    assert_eq!(updated.enabled("xemu:hdd"), Some(true));
    assert!(
        !updated
            .discovery_settings()
            .unwrap()
            .show_cemu_system_titles
    );
}

#[test]
fn target_settings_preserve_legacy_identity_extensions_keys_and_data() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let home = fixture.0.join("Home");
    fs::create_dir(&home).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let original = fixture.config();
    let revision = store.save(&original, &KEY, None).unwrap();
    let legacy_bytes = fs::read(fixture.0.join("legacy.json")).unwrap();
    let path = fixture.0.join("Saves");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("slot.sav"), b"synthetic progress").unwrap();
    let before = original.source_policy_fingerprint().unwrap();
    assert!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &home,
            &revision,
            TargetEdit::SaveCustom {
                id: Some("custom:Öther".into()),
                name: "New display name".into(),
                emulator: "Recomp".into(),
                kind: TargetKind::Dir,
                path: path.clone(),
                title_id: "RMCP".into(),
            }
        )
        .unwrap()
    );
    let (edited, revision) = store.load(&KEY).unwrap().unwrap();
    let record = &edited.value["custom_targets"][0];
    assert_eq!(record["id"], "custom:Öther");
    assert_eq!(record["extension_field"], 42);
    assert_eq!(record["enabled"], false);
    assert_eq!(edited.value["cloud"], original.value["cloud"]);
    assert_eq!(edited.value["extension"], original.value["extension"]);
    assert_eq!(
        edited.value["path_overrides"],
        original.value["path_overrides"]
    );
    assert_eq!(edited.enabled("custom:Öther"), Some(true));
    assert_ne!(before, edited.source_policy_fingerprint().unwrap());
    let view = read_profile_target_settings(&parent, &KEY).unwrap();
    let json = serde_json::to_string(&view).unwrap();
    assert!(view.custom_targets[0].enabled && view.custom_targets[0].id == "custom:Öther");
    assert!(!json.contains(TOKEN) && !json.contains(RECOVERY) && !json.contains("extension_field"));
    edit_profile_target_settings(
        &parent,
        &KEY,
        &home,
        &revision,
        TargetEdit::RemoveCustom {
            id: "custom:Öther".into(),
        },
    )
    .unwrap();
    let (removed, _) = store.load(&KEY).unwrap().unwrap();
    assert!(
        removed.value["custom_targets"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        removed.enabled("custom:Öther").is_none()
            && removed.path_override("custom:Öther").is_none()
    );
    assert_eq!(
        fs::read(path.join("slot.sav")).unwrap(),
        b"synthetic progress"
    );
    assert_eq!(
        fs::read(fixture.0.join("legacy.json")).unwrap(),
        legacy_bytes
    );
    assert_eq!(removed.value["cloud"], original.value["cloud"]);
}

#[test]
fn target_settings_new_custom_slug_duplicate_and_stable_rename() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store
        .save(&SaveborneConfiguration::fresh().unwrap(), &KEY, None)
        .unwrap();
    let path = fixture.0.join("future/slot.sav");
    let create = || TargetEdit::SaveCustom {
        id: None,
        name: " Straße Save ".into(),
        emulator: "My Engine".into(),
        kind: TargetKind::File,
        path: path.clone(),
        title_id: "".into(),
    };
    edit_profile_target_settings(&parent, &KEY, &fixture.0, &revision, create()).unwrap();
    let view = read_profile_target_settings(&parent, &KEY).unwrap();
    assert_eq!(view.custom_targets[0].id, "custom:my-engine:strasse-save");
    assert_eq!(
        edit_profile_target_settings(&parent, &KEY, &fixture.0, &view.revision, create()),
        Err(TargetSettingsError::Duplicate)
    );
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, view.revision);
    edit_profile_target_settings(
        &parent,
        &KEY,
        &fixture.0,
        &view.revision,
        TargetEdit::SaveCustom {
            id: Some(view.custom_targets[0].id.clone()),
            name: "Renamed".into(),
            emulator: "Other engine".into(),
            kind: TargetKind::File,
            path: path.clone(),
            title_id: "TITLE".into(),
        },
    )
    .unwrap();
    let new = read_profile_target_settings(&parent, &KEY).unwrap();
    assert_eq!(new.custom_targets[0].id, view.custom_targets[0].id);
    assert_eq!(new.custom_targets[0].name, "Renamed");
    assert!(!path.exists());
}

#[test]
fn target_settings_same_location_keeps_one_identity_across_names_and_future_paths() {
    let f = Fixture::new();
    let profile = f.0.join("Profile");
    fs::create_dir(&profile).unwrap();
    let store = ConfigurationStore::open(&profile).unwrap();
    let config = SaveborneConfiguration::fresh().unwrap();
    let context = config.backup_key_context().unwrap();
    let revision = store.save(&config, &KEY, None).unwrap();
    let save = f.0.join("game.sav");
    fs::write(&save, b"synthetic existing save").unwrap();
    let create = |name: &str, emulator: &str, path: &Path| TargetEdit::SaveCustom {
        id: None, name: name.into(), emulator: emulator.into(), kind: TargetKind::File,
        path: path.into(), title_id: String::new(),
    };
    edit_profile_target_settings(&profile, &KEY, &f.0, &revision, create("Original", "Engine", &save)).unwrap();
    let view = read_profile_target_settings(&profile, &KEY).unwrap();
    let identity = view.custom_targets[0].id.clone();
    assert_eq!(edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision,
        create("Different title", "Different engine", &save)), Err(TargetSettingsError::Duplicate));
    let alias = f.0.join(".").join("game.sav");
    assert_eq!(edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision,
        create("Alias title", "Other", &alias)), Err(TargetSettingsError::Duplicate));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, view.revision);
    edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision, TargetEdit::SaveCustom {
        id: Some(identity.clone()), name: "Renamed existing game".into(), emulator: "Engine".into(),
        kind: TargetKind::File, path: save.clone(), title_id: "USER-TITLE".into(),
    }).unwrap();
    let view = read_profile_target_settings(&profile, &KEY).unwrap();
    assert_eq!(view.custom_targets.len(), 1);
    assert_eq!(view.custom_targets[0].id, identity);
    let future = f.0.join("future save/slot.sav");
    edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision, create("Future", "Engine", &future)).unwrap();
    let view = read_profile_target_settings(&profile, &KEY).unwrap();
    assert_eq!(edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision,
        create("Another future name", "Other", &future)), Err(TargetSettingsError::Duplicate));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, view.revision);
    let relocated = f.0.join("relocated/slot.sav");
    edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision, TargetEdit::PathOverride {
        id: identity.clone(), kind: TargetKind::File, path: Some(relocated.clone()),
    }).unwrap();
    let view = read_profile_target_settings(&profile, &KEY).unwrap();
    assert_eq!(edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision,
        create("Duplicate override", "Other", &relocated)), Err(TargetSettingsError::Duplicate));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, view.revision);
    edit_profile_target_settings(&profile, &KEY, &f.0, &view.revision,
        create("Independent original location", "Other", &save)).unwrap();
    let view = read_profile_target_settings(&profile, &KEY).unwrap();
    assert_eq!(view.custom_targets[0].id, identity);
    assert!(view.custom_targets[0].enabled);
    assert!(!relocated.exists());
    assert!(!future.exists());
    assert_eq!(fs::read(save).unwrap(), b"synthetic existing save");
    assert_eq!(store.load(&KEY).unwrap().unwrap().0.backup_key_context().unwrap(), context);
}

#[test]
fn target_settings_cas_idempotence_opt_ins_overrides_and_cemu_visibility() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store.save(&fixture.config(), &KEY, None).unwrap();
    assert!(
        !edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::Enabled {
                id: "xemu:hdd".into(),
                enabled: false
            }
        )
        .unwrap()
    );
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, revision);
    edit_profile_target_settings(
        &parent,
        &KEY,
        &fixture.0,
        &revision,
        TargetEdit::Enabled {
            id: "xemu:hdd".into(),
            enabled: true,
        },
    )
    .unwrap();
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::CemuSystemTitles { visible: false }
        ),
        Err(TargetSettingsError::Configuration(
            ConfigurationError::Changed
        ))
    );
    let (config, revision) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(config.enabled("xemu:hdd"), Some(true));
    assert_eq!(config.enabled("xenia:content"), None);
    assert_eq!(config.enabled("quiver:game"), None);
    let override_path = fixture.0.join("future/other.sav");
    edit_profile_target_settings(
        &parent,
        &KEY,
        &fixture.0,
        &revision,
        TargetEdit::PathOverride {
            id: "dolphin:fixture".into(),
            kind: TargetKind::File,
            path: Some(override_path.clone()),
        },
    )
    .unwrap();
    let view = read_profile_target_settings(&parent, &KEY).unwrap();
    assert_eq!(
        view.path_overrides["dolphin:fixture"],
        override_path.to_str().unwrap()
    );
    edit_profile_target_settings(
        &parent,
        &KEY,
        &fixture.0,
        &view.revision,
        TargetEdit::PathOverride {
            id: "dolphin:fixture".into(),
            kind: TargetKind::File,
            path: None,
        },
    )
    .unwrap();
    let view = read_profile_target_settings(&parent, &KEY).unwrap();
    assert!(!view.path_overrides.contains_key("dolphin:fixture"));
    edit_profile_target_settings(
        &parent,
        &KEY,
        &fixture.0,
        &view.revision,
        TargetEdit::CemuSystemTitles { visible: false },
    )
    .unwrap();
    let view = read_profile_target_settings(&parent, &KEY).unwrap();
    assert!(!view.show_cemu_system_titles);
    assert!(
        !store
            .load(&KEY)
            .unwrap()
            .unwrap()
            .0
            .discovery_settings()
            .unwrap()
            .show_cemu_system_titles
    );
}

#[test]
fn target_settings_reject_broad_protected_wrong_kind_and_redirected_sources() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let home = fixture.0.join("Home");
    fs::create_dir(&home).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store.save(&fixture.config(), &KEY, None).unwrap();
    let source = fixture.0.join("slot.sav");
    fs::write(&source, b"preserved synthetic save").unwrap();
    let mut paths = vec![
        home.clone(),
        parent.clone(),
        parent.join("future/backup"),
        fixture.0.clone(),
        source.clone(),
        fixture.0.join("../escape"),
    ];
    paths.push(fixture.0.ancestors().last().unwrap().to_path_buf());
    let outside = fixture.0.join("ordinary");
    fs::create_dir(&outside).unwrap();
    let link = fixture.0.join("redirect");
    #[cfg(windows)]
    {
        assert!(
            std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&link)
                .arg(&outside)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    paths.push(link.join("future"));
    for path in paths {
        assert_eq!(
            edit_profile_target_settings(
                &parent,
                &KEY,
                &home,
                &revision,
                TargetEdit::PathOverride {
                    id: "dolphin:fixture".into(),
                    kind: TargetKind::Dir,
                    path: Some(path)
                }
            ),
            Err(TargetSettingsError::UnsafePath)
        );
        assert_eq!(store.load(&KEY).unwrap().unwrap().1, revision);
    }
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &home,
            &revision,
            TargetEdit::PathOverride {
                id: "dolphin:fixture".into(),
                kind: TargetKind::File,
                path: Some(outside)
            }
        ),
        Err(TargetSettingsError::UnsafePath)
    );
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &home,
            &revision,
            TargetEdit::PathOverride {
                id: "custom:Öther".into(),
                kind: TargetKind::File,
                path: Some(source.clone())
            }
        ),
        Err(TargetSettingsError::InvalidEdit)
    );
    assert_eq!(fs::read(source).unwrap(), b"preserved synthetic save");
    fs::remove_dir(&link).unwrap_or_else(|_| fs::remove_file(&link).unwrap());
}

#[test]
fn target_settings_reject_invalid_edits_and_wrong_keys_without_committing() {
    let fixture = Fixture::new();
    let parent = fixture.0.join("Profile");
    fs::create_dir(&parent).unwrap();
    let store = ConfigurationStore::open(&parent).unwrap();
    let revision = store.save(&fixture.config(), &KEY, None).unwrap();
    for edit in [
        TargetEdit::Enabled {
            id: "\n".into(),
            enabled: true,
        },
        TargetEdit::SaveCustom {
            id: None,
            name: " ".into(),
            emulator: "Engine".into(),
            kind: TargetKind::File,
            path: fixture.0.join("future"),
            title_id: "".into(),
        },
        TargetEdit::SaveCustom {
            id: None,
            name: "a".repeat(512),
            emulator: "b".repeat(512),
            kind: TargetKind::File,
            path: fixture.0.join("future"),
            title_id: "".into(),
        },
    ] {
        assert_eq!(
            edit_profile_target_settings(&parent, &KEY, &fixture.0, &revision, edit),
            Err(TargetSettingsError::InvalidEdit)
        );
    }
    assert_eq!(
        edit_profile_target_settings(
            &parent,
            &KEY,
            &fixture.0,
            &revision,
            TargetEdit::RemoveCustom {
                id: "custom:missing".into()
            }
        ),
        Err(TargetSettingsError::MissingTarget)
    );
    assert!(matches!(
        read_profile_target_settings(&parent, &[b'5'; 64]),
        Err(TargetSettingsError::Configuration(
            ConfigurationError::Authentication
        ))
    ));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, revision);
}
const TOKEN: &str = "synthetic-private-token-not-for-production-123456789";
const RECOVERY: &str = "synthetic-original-recovery-key-must-never-be-rotated";
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("saveborne-config-{}-{unique}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn config(&self) -> SaveborneConfiguration {
        let bytes = serde_json::to_vec(&json!({"config_version":3,
            "server":{"token":TOKEN,"port":40123},
            "peer":{"token":TOKEN,"host":"fixture.invalid"},
            "cloud":{"recovery_key":RECOVERY,"remote":"existing-remote","folder":"Marvin Save Sync"},
            "enabled_targets":{"xemu:hdd":false,"custom:Öther":true},
            "path_overrides":{"custom:Öther":self.0.join("chosen/slot.sav")},
            "custom_targets":[{"id":"custom:Öther","path":self.0.join("chosen"),"enabled":false,"extension_field":42}],
            "updates":{"check_on_launch":false,"github_token":TOKEN},
            "extension":{"credential":TOKEN,"roots":["D:/Portable"]},
            "paths":{"dolphin_root":"D:/Portable/Dolphin/User"},
            "cemu":{"show_system_titles":true}
        })).unwrap();
        let source = self.0.join("legacy.json");
        let mut bom = vec![0xef, 0xbb, 0xbf];
        bom.extend_from_slice(&bytes);
        fs::write(&source, &bom).unwrap();
        let config = SaveborneConfiguration::import_v5(&source).unwrap();
        assert_eq!(fs::read(source).unwrap(), bom);
        config
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let expected = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.0.file_name().unwrap());
        assert_eq!(fs::canonicalize(&self.0).unwrap(), expected);
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn independent_setup_creates_protected_settings_without_a_legacy_installation() {
    let fixture = Fixture::new();
    let first = SaveborneConfiguration::fresh().unwrap();
    let second = SaveborneConfiguration::fresh().unwrap();
    let backup = first.backup_key().unwrap();
    assert!(backup.len() == 64 && backup.as_slice() != second.backup_key().unwrap().as_slice());
    assert!(first.pairing_identity("Saveborne fixture".into()).is_ok());
    assert!(first.value["server"]["token"] != first.value["cloud"]["recovery_key"]);
    assert!(
        first.value["updates"]["github_repo"] == "" && first.value["cloud"]["provider"] == "none"
    );
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    store.save(&first, &KEY, None).unwrap();
    let (loaded, revision) = store.load(&KEY).unwrap().unwrap();
    assert!(loaded.backup_key().unwrap().as_slice() == backup.as_slice());
    assert_eq!(
        loaded.cloud_device_identity().unwrap(),
        first.cloud_device_identity().unwrap()
    );
    assert_ne!(
        first.cloud_device_identity().unwrap(),
        second.cloud_device_identity().unwrap()
    );
    assert!(matches!(
        store.save(&second, &KEY, None),
        Err(ConfigurationError::Changed)
    ));
    assert!(store.load(&KEY).unwrap().unwrap().1 == revision);
}
#[test]
fn portable_discovery_context_survives_profile_reopen_without_importing_legacy_or_shell_paths() {
    let f = Fixture::new();
    let root = f.0.join("PortableSaves");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("Portable.sav"), b"synthetic portable progress").unwrap();
    let request:crate::WindowsScanRequest=serde_json::from_value(json!({"locations":{"documents":f.0.join("native-only-documents"),"roaming":f.0.join("native-only-roaming"),"local":f.0.join("native-only-local"),"selected":{"mgba":[root,root]}},"config":f.0.join("never-import-legacy.json")})).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let key = config.backup_key().unwrap();
    let before = config.source_policy_fingerprint().unwrap();
    assert!(config.remember_windows_discovery_context(&request).unwrap());
    assert!(!config.remember_windows_discovery_context(&request).unwrap());
    assert_ne!(config.source_policy_fingerprint().unwrap(), before);
    let stored = serde_json::to_string(&config.value["saveborne_windows_discovery"]).unwrap();
    assert!(!stored.contains("native-only"));
    assert!(!stored.contains("never-import"));
    let store = ConfigurationStore::open(&f.0).unwrap();
    store.save(&config, &KEY, None).unwrap();
    let (config, _) = store.load(&KEY).unwrap().unwrap();
    assert!(config.backup_key().unwrap().as_slice() == key.as_slice());
    let empty:crate::WindowsScanRequest=serde_json::from_value(json!({"locations":{"documents":f.0.join("OtherDocuments"),"roaming":f.0.join("OtherRoaming"),"local":f.0.join("OtherLocal")}})).unwrap();
    let rows = crate::batch_discovery::discover_windows_profile(empty.clone(), &config).unwrap();
    let row = rows
        .iter()
        .find(|row| row.id == "mgba:Portable.sav")
        .unwrap();
    assert_eq!(row.path, root.join("Portable.sav"));
    let mut merged = empty;
    config.apply_windows_discovery_context(&mut merged).unwrap();
    assert_eq!(merged.locations.selected["mgba"].len(), 1);
    assert_eq!(merged.locations.documents, f.0.join("OtherDocuments"));
    assert_eq!(
        fs::read(root.join("Portable.sav")).unwrap(),
        b"synthetic portable progress"
    );
    let mut config = config;
    let next = f.0.join("AnotherPortableRoot");
    merged
        .locations
        .selected
        .insert("mgba".into(), vec![next.clone()]);
    assert!(config.remember_windows_discovery_context(&merged).unwrap());
    assert!(!config.remember_windows_discovery_context(&merged).unwrap());
    merged.locations.selected.clear();
    config.apply_windows_discovery_context(&mut merged).unwrap();
    assert_eq!(merged.locations.selected["mgba"], vec![next, root]);
}
#[test]
fn discovery_context_rejects_bad_paths_and_malformed_versions_without_changing_policy() {
    let f = Fixture::new();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let before = config.source_policy_fingerprint().unwrap();
    // Guard the fingerprint encoding used by already persisted sessions.
    let old = json!({"paths":config.value["paths"],"custom_targets":config.value["custom_targets"],"path_overrides":config.value["path_overrides"],"enabled_targets":config.value["enabled_targets"],"cemu":config.value["cemu"],"process_bindings":config.value["saveborne_process_bindings"]});
    let mut hash = Sha256::new();
    hash.update(b"saveborne-source-policy-v1\0");
    hash.update(serde_json::to_vec(&old).unwrap());
    assert_eq!(before, format!("{:x}", hash.finalize()));
    let mut request:crate::WindowsScanRequest=serde_json::from_value(json!({"locations":{"documents":f.0,"roaming":f.0,"local":f.0,"selected":{"mgba":["relative/save/path"]}}})).unwrap();
    assert!(config.remember_windows_discovery_context(&request).is_err());
    assert_eq!(config.source_policy_fingerprint().unwrap(), before);
    request.locations.selected.clear();
    request
        .locations
        .selected
        .insert("invalid:role".into(), vec![f.0.clone()]);
    assert!(config.remember_windows_discovery_context(&request).is_err());
    assert_eq!(config.source_policy_fingerprint().unwrap(), before);
    config.value["saveborne_windows_discovery"] = json!({"schema":999});
    assert!(
        config
            .apply_windows_discovery_context(&mut request)
            .is_err()
    );
}

#[test]
fn cloud_device_identity_is_created_once_for_legacy_profiles_preserves_keys_and_rejects_malformed_state()
 {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    let backup = config.value["cloud"]["recovery_key"].clone();
    let server = config.value["server"]["token"].clone();
    assert_eq!(config.cloud_device_identity().unwrap(), None);
    let id = config.ensure_cloud_device_identity().unwrap();
    assert_eq!(id.len(), 64);
    assert_eq!(config.ensure_cloud_device_identity().unwrap(), id);
    assert!(
        config.value["cloud"]["recovery_key"] == backup
            && config.value["server"]["token"] == server
    );
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    store.save(&config, &KEY, None).unwrap();
    let (mut loaded, _) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(loaded.cloud_device_identity().unwrap(), Some(id.as_str()));
    loaded.value["saveborne_cloud_device_identity"] = json!("malformed");
    assert_eq!(
        loaded.ensure_cloud_device_identity(),
        Err(ConfigurationError::InvalidConfiguration)
    );
    assert!(loaded.value["saveborne_cloud_device_identity"] == "malformed");
}
#[test]
fn early_cloud_selection_uses_the_shared_destination_and_explicit_clear_does_not_restore_it() {
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let route = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "vault_1".into())
        .unwrap();
    config.value["saveborne_selected_cloud_route"] = json!(route.id());
    assert!(
        matches!(config.selected_sync_destination().unwrap(),Some(crate::SyncDestination::Cloud {route_id}) if route_id==route.id())
    );
    assert_eq!(
        config.selected_cloud_route().unwrap().unwrap().id(),
        route.id()
    );
    config.select_sync_destination(None).unwrap();
    assert!(config.selected_cloud_route().unwrap().is_none());
    assert!(config.value["saveborne_selected_cloud_route"] == route.id());
    config.select_cloud_route(route.id()).unwrap();
    assert!(
        matches!(config.selected_sync_destination().unwrap(),Some(crate::SyncDestination::Cloud {route_id}) if route_id==route.id())
    );
}
#[test]
fn cloud_routes_persist_selection_preserve_identity_and_reject_wrong_or_missing_key_context() {
    let fixture = Fixture::new();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let backup = config.backup_key().unwrap();
    let route = config
        .create_cloud_route(
            "google-drive".into(),
            "opaque-account".into(),
            "opaque-vault".into(),
        )
        .unwrap();
    let destination = crate::SyncDestination::Cloud {
        route_id: route.id().into(),
    };
    config
        .select_sync_destination(Some(destination.clone()))
        .unwrap();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    store.save(&config, &KEY, None).unwrap();
    let (mut loaded, _) = store.load(&KEY).unwrap().unwrap();
    assert!(loaded.selected_sync_destination().unwrap() == Some(destination));
    assert!(loaded.backup_key().unwrap().as_slice() == backup.as_slice());
    let metadata = loaded.cloud_route(route.id()).unwrap().unwrap();
    assert_eq!(metadata.provider(), "google-drive");
    assert_eq!(metadata.account_identity(), "opaque-account");
    // Synthetic in-memory corruption only; the original encrypted generation and
    // its original backup key are left unchanged.
    loaded.value["cloud"]["recovery_key"] = json!("0".repeat(64));
    assert!(matches!(
        loaded.selected_sync_destination(),
        Err(ConfigurationError::InvalidKey)
    ));
    assert!(
        store
            .load(&KEY)
            .unwrap()
            .unwrap()
            .0
            .backup_key()
            .unwrap()
            .as_slice()
            == backup.as_slice()
    );
    let mut missing = fixture.config();
    let before = missing.value["cloud"]["recovery_key"].clone();
    assert!(matches!(
        missing.create_cloud_route("google-drive".into(), "account".into(), "vault".into()),
        Err(ConfigurationError::InvalidKey)
    ));
    assert!(missing.value["cloud"]["recovery_key"] == before);
}

#[test]
fn explicit_migration_preserves_identity_paths_secrets_and_extension_settings() {
    let fixture = Fixture::new();
    let config = fixture.config();
    assert_eq!(config.value["config_version"], 4);
    assert_eq!(config.value["updates"]["check_on_launch"], true);
    assert_eq!(config.value["cloud"]["recovery_key"], RECOVERY);
    assert_eq!(config.value["extension"]["credential"], TOKEN);
    assert_eq!(config.value["server"]["token"], TOKEN);
    assert_eq!(config.value["server"]["port"], 40123);
    assert_eq!(config.value["cemu"]["show_system_titles"], true);
    assert_eq!(config.value["custom_targets"][0]["id"], "custom:Öther");
    assert_eq!(config.value["custom_targets"][0]["kind"], "DIR");
    assert_eq!(config.value["custom_targets"][0]["enabled"], false);
    assert_eq!(config.value["custom_targets"][0]["extension_field"], 42);
    assert_eq!(config.enabled("xemu:hdd"), Some(false));
    let empty = SaveborneConfiguration::from_v5_bytes(b"{}").unwrap();
    assert!(empty.value["cloud"].get("recovery_key").is_none());
    assert!(empty.value["server"].get("token").is_none());
}

#[test]
fn encrypted_generations_round_trip_without_plaintext_credentials_or_overwriting_history() {
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    assert!(store.load(&KEY).unwrap().is_none());
    let mut config = fixture.config();
    let first = store.save(&config, &KEY, None).unwrap();
    let first_ciphertext = fs::read(store.directory.join(&first.id).join("config.enc")).unwrap();
    config.set_enabled("custom:Öther", false).unwrap();
    config
        .set_process_binding(
            "custom:Öther",
            vec!["Recomp.exe".into(), "D:/Portable/Game.exe".into()],
        )
        .unwrap();
    config
        .set_path_override("custom:Öther", Some(&fixture.0.join("new/slot.sav")))
        .unwrap();
    let second = store.save(&config, &KEY, Some(&first)).unwrap();
    assert_eq!(second.sequence, 2);
    assert_eq!(
        fs::read(store.directory.join(&first.id).join("config.enc")).unwrap(),
        first_ciphertext
    );
    let (loaded, revision) = store.load(&KEY).unwrap().unwrap();
    assert_eq!(revision, second);
    assert_eq!(loaded.enabled("custom:Öther"), Some(false));
    assert_eq!(
        loaded.process_bindings().unwrap()["custom:Öther"],
        vec!["Recomp.exe", "D:/Portable/Game.exe"]
    );
    assert_eq!(loaded.value, config.value);
    assert_eq!(loaded.value["cloud"]["recovery_key"], RECOVERY);
    for generation in [&first, &second] {
        for name in ["config.enc", "config.enc.sha256", "record.json"] {
            let bytes = fs::read(store.directory.join(&generation.id).join(name)).unwrap();
            for secret in [TOKEN.as_bytes(), RECOVERY.as_bytes()] {
                assert!(!bytes.windows(secret.len()).any(|window| window == secret));
            }
        }
    }
}

#[test]
fn sync_profile_lock_timeout_keeps_the_original_revision_and_strict_cas() {
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let sync = ConfigurationStore::open_for_sync(&fixture.0).unwrap();
    let mut config = fixture.config();
    let first = store.save(&config, &KEY, None).unwrap();
    let held = store.read_lock().unwrap();
    assert_eq!(sync.save_operation(&mut config, &KEY, Some(&first)), Err(ConfigurationError::Busy));
    drop(held);
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, first);
    let second = store.save(&config, &KEY, Some(&first)).unwrap();
    assert_eq!(sync.save(&config, &KEY, Some(&first)), Err(ConfigurationError::Changed));
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, second);
}

#[test]
fn locking_revision_checks_and_key_authentication_prevent_lost_edits_or_key_rotation() {
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let config = fixture.config();
    let first = store.save(&config, &KEY, None).unwrap();
    assert_eq!(
        store.save(&config, &KEY, None),
        Err(ConfigurationError::Changed)
    );
    let lock = store.lock().unwrap();
    assert!(matches!(store.load(&KEY), Err(ConfigurationError::Busy)));
    drop(lock); // OS releases lock; no stale PID or manual lock deletion.
    let wrong_key = [b'5'; 64];
    assert!(matches!(
        store.load(&wrong_key),
        Err(ConfigurationError::Authentication)
    ));
    assert_eq!(
        store.save(&config, &wrong_key, Some(&first)),
        Err(ConfigurationError::Authentication)
    );
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, first);
    // Domain separation: the raw host key cannot decrypt the profile envelope.
    let directory = store.directory.join(&first.id);
    assert!(
        crate::preview::read_authenticated_document(
            &directory.join("config.enc"),
            &directory.join("config.enc.sha256"),
            &KEY,
            LIMIT
        )
        .is_err()
    );
}

#[test]
fn malformed_future_duplicate_and_corrupt_profiles_fail_closed() {
    for bytes in [
        b"[]".as_slice(),
        b"{\"config_version\":99}",
        b"{\"cloud\":false}",
        b"{\"enabled_targets\":{\"xemu:hdd\":\"yes\"}}",
        b"{\"custom_targets\":[{}]}",
        b"{\"cloud\":{\"recovery_key\":\"first\",\"recovery_key\":\"second\"}}",
    ] {
        assert!(SaveborneConfiguration::from_v5_bytes(bytes).is_err());
    }
    let fixture = Fixture::new();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let first = store.save(&fixture.config(), &KEY, None).unwrap();
    // Synthetic interrupted generation is ignored; the committed head survives.
    fs::create_dir(store.directory.join("interrupted-generation")).unwrap();
    assert_eq!(store.load(&KEY).unwrap().unwrap().1, first);
    let cipher = store.directory.join(&first.id).join("config.enc");
    let mut bytes = fs::read(&cipher).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    fs::write(&cipher, bytes).unwrap();
    assert!(matches!(
        store.load(&KEY),
        Err(ConfigurationError::Authentication)
    ));
    assert_eq!(
        store.save(&fixture.config(), &KEY, Some(&first)),
        Err(ConfigurationError::Authentication)
    );
}

#[test]
fn operation_presentation_background_notifications_survive_worker_commit(){
    for initial in [Some(true),Some(false),None] {
        let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let mut original=SaveborneConfiguration::fresh().unwrap();
        if let Some(notifications)=initial {original.set_background_policy(&crate::background_sync::BackgroundPolicy{enabled:true,notifications,allow_metered:false}).unwrap();}
        let revision=store.save(&original,&KEY,None).unwrap();let(baseline,_)=store.load(&KEY).unwrap().unwrap();let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();
        let mut policy=current.background_policy().unwrap();policy.notifications=!policy.notifications;current.set_background_policy(&policy).unwrap();store.save(&current,&KEY,Some(&revision)).unwrap();
        assert!(store.operation_revision_matches(&KEY,&revision).unwrap(),"Notification-only changes must not invalidate an upload");
        worker.set_enabled("mgba:worker",true).unwrap();assert_eq!(store.save(&worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);
        let next=store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap();let(after,_)=store.load(&KEY).unwrap().unwrap();
        assert_eq!(after.background_policy().unwrap().notifications,policy.notifications);assert_eq!(worker.background_policy().unwrap().notifications,policy.notifications);
        assert_eq!(after.background_policy().unwrap().enabled,policy.enabled);assert_eq!(after.background_policy().unwrap().allow_metered,policy.allow_metered);
        assert_eq!(after.backup_key_context().unwrap(),baseline.backup_key_context().unwrap());assert_eq!(after.value["cloud"],baseline.value["cloud"]);assert_eq!(after.value["server"],baseline.value["server"]);assert_eq!(after.enabled("mgba:worker"),Some(true));
        worker.set_enabled("mgba:worker-next",true).unwrap();store.save_operation(&mut worker,&KEY,Some(&next)).unwrap();assert_eq!(store.load(&KEY).unwrap().unwrap().0.background_policy().unwrap().notifications,policy.notifications);
    }
}
#[test]
fn operation_presentation_background_notification_exception_keeps_delivery_and_unknown_fields_protected(){
    for kind in 0..4 {
        let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let mut original=SaveborneConfiguration::fresh().unwrap();
        original.set_background_policy(&crate::background_sync::BackgroundPolicy{enabled:true,notifications:true,allow_metered:false}).unwrap();
        let revision=store.save(&original,&KEY,None).unwrap();let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();
        current.value["saveborne_background_sync"]["notifications"]=json!(false);
        match kind {0=>current.value["saveborne_background_sync"]["enabled"]=json!(false),1=>current.value["saveborne_background_sync"]["allow_metered"]=json!(true),2=>current.value["saveborne_background_sync"]["unrecognized"]=json!(true),_=>current.value["saveborne_background_sync"]["notifications"]=json!("false")}
        store.save(&current,&KEY,Some(&revision)).unwrap();assert!(!store.operation_revision_matches(&KEY,&revision).unwrap());
        worker.set_enabled("mgba:worker",true).unwrap();assert_eq!(store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);
        let(after,_)=store.load(&KEY).unwrap().unwrap();assert_eq!(after.value["saveborne_background_sync"],current.value["saveborne_background_sync"]);assert_eq!(after.enabled("mgba:worker"),None);
    }
}
#[test]
fn operation_presentation_background_notification_merge_does_not_replace_competing_worker_policy(){
    let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let mut original=SaveborneConfiguration::fresh().unwrap();
    original.set_background_policy(&crate::background_sync::BackgroundPolicy{enabled:true,notifications:true,allow_metered:false}).unwrap();
    let revision=store.save(&original,&KEY,None).unwrap();let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();
    let mut policy=current.background_policy().unwrap();policy.notifications=false;current.set_background_policy(&policy).unwrap();store.save(&current,&KEY,Some(&revision)).unwrap();
    policy=worker.background_policy().unwrap();policy.enabled=false;worker.set_background_policy(&policy).unwrap();
    assert!(store.operation_revision_matches(&KEY,&revision).unwrap());assert_eq!(store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);
    let(after,_)=store.load(&KEY).unwrap().unwrap();assert!(after.background_policy().unwrap().enabled);assert!(!after.background_policy().unwrap().notifications);
}
#[test]
fn operation_presentation_artwork_key_changes_survive_worker_commits_without_weakening_cas(){
    for key in [None,Some(""),Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")] {
        let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let mut original=SaveborneConfiguration::fresh().unwrap();original.set_artwork_api_key("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();original.value["steamgriddb"]["retained_setting"]=json!(true);let revision=store.save(&original,&KEY,None).unwrap();let(baseline,_)=store.load(&KEY).unwrap().unwrap();
        let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();if let Some(key)=key{current.set_artwork_api_key(key).unwrap();}else{current.value["steamgriddb"].as_object_mut().unwrap().remove("api_key");}store.save(&current,&KEY,Some(&revision)).unwrap();
        assert!(store.operation_revision_matches(&KEY,&revision).unwrap());worker.set_enabled("mgba:worker",true).unwrap();assert_eq!(store.save(&worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);let next=store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap();
        let(after,_)=store.load(&KEY).unwrap().unwrap();assert_eq!(after.value["steamgriddb"],current.value["steamgriddb"]);assert_eq!(worker.value["steamgriddb"],current.value["steamgriddb"]);assert_eq!(after.value["cloud"],baseline.value["cloud"]);assert_eq!(after.value["server"],baseline.value["server"]);assert_eq!(after.enabled("mgba:worker"),Some(true));
        worker.set_enabled("mgba:worker-next",true).unwrap();store.save_operation(&mut worker,&KEY,Some(&next)).unwrap();assert_eq!(store.load(&KEY).unwrap().unwrap().0.value["steamgriddb"],current.value["steamgriddb"]);
    }
}
#[test]
fn operation_presentation_artwork_key_exception_rejects_other_settings_and_conflicting_keys(){
    for kind in 0..3 {
        let f=Fixture::new();let store=ConfigurationStore::open(&f.0).unwrap();let original=SaveborneConfiguration::fresh().unwrap();let revision=store.save(&original,&KEY,None).unwrap();let(mut worker,_)=store.load(&KEY).unwrap().unwrap();let(mut current,_)=store.load(&KEY).unwrap().unwrap();
        current.set_artwork_api_key("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap();match kind{0=>current.value["steamgriddb"]["unrecognized_setting"]=json!(true),1=>current.value["server"]["token"]=json!("2".repeat(64)),_=>worker.set_artwork_api_key("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").unwrap()}
        let latest=store.save(&current,&KEY,Some(&revision)).unwrap();assert_eq!(store.operation_revision_matches(&KEY,&revision).unwrap(),kind==2);assert_eq!(store.save_operation(&mut worker,&KEY,Some(&revision)).unwrap_err(),ConfigurationError::Changed);assert_eq!(store.load(&KEY).unwrap().unwrap().1,latest);
    }
}

#[cfg(feature="experimental-restore")]
#[test]
fn interrupted_restores_need_no_snapshot_or_account_and_hide_paths() {
    let mut config=SaveborneConfiguration::fresh().unwrap();
    for (i,status) in ["prepared","needs_recovery","completed","rolled_back"].iter().enumerate() {
        config.save_recovery_job(&format!("{i:032x}"),&json!({
            "status":status,"journal":TOKEN,"journal_hash":TOKEN,
            "sources":[{"name":"Racing","path":TOKEN},{"name":"Racing","path":TOKEN}],
            "mappings":[{"id":"save","destination":TOKEN},{"id":"nand","destination":TOKEN}]
        })).unwrap();
    }
    let rows=config.interrupted_restores().unwrap();
    assert_eq!(rows.len(),2);
    for (i,row) in rows.iter().enumerate() {
        assert_eq!(row,&json!({"job":format!("{i:032x}"),"names":["Racing"],"count":2}));
    }
}
