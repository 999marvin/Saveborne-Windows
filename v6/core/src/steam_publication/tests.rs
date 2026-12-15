use super::*;
use crate::{
    LaunchBindingSpec, LaunchTracking, OfflinePlayPolicy, discover_steam_account_instances,
};
use std::fs;
const KEY: &[u8] = &[b'8'; 64];
const PRIVATE: &str = "synthetic-private-existing-Steam-entry";
struct Fixture {
    root: PathBuf,
    account: String,
    binding: String,
    wrapper: PathBuf,
    original: Vec<u8>,
}
impl Fixture {
    fn new() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-steam-publication-fixture-{id}"));
        fs::create_dir(&root).unwrap();
        let steam = root.join("Steam");
        fs::create_dir_all(steam.join("userdata/12345/config")).unwrap();
        let account = discover_steam_account_instances(&[steam])
            .unwrap()
            .pop()
            .unwrap();
        let wrapper = root.join("Saveborne.Launcher.exe");
        fs::write(&wrapper, b"synthetic launcher placeholder, never executed").unwrap();
        let program = root.join("SyntheticGame.exe");
        fs::write(&program, b"synthetic program, never executed").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let mut config = SaveborneConfiguration::fresh().unwrap();
        config.register_steam_account_instance(&account).unwrap();
        let binding = config
            .register_launch_binding(LaunchBindingSpec {
                name: "Fixture".into(),
                executable: program.to_str().unwrap().into(),
                arguments: vec!["synthetic-private-game-option".into()],
                working_directory: root.to_str().unwrap().into(),
                targets: vec!["dolphin:fixture".into()],
                destination: None,
                offline_policy: OfflinePlayPolicy::AllowPlayAndQueue,
                tracking: LaunchTracking::OwnedProcessTree,
                enabled: true,
            })
            .unwrap()
            .id()
            .to_owned();
        ConfigurationStore::open(&root)
            .unwrap()
            .save(&config, KEY, None)
            .unwrap();
        let original = plan_steam_shortcut(
            None,
            &SteamShortcutSpec {
                account: account.id().into(),
                binding: "f".repeat(32),
                title: PRIVATE.into(),
                wrapper: wrapper.clone(),
            },
            None,
        )
        .unwrap()
        .bytes()
        .to_vec();
        fs::write(account.shortcuts_path(), &original).unwrap();
        Self {
            root,
            account: account.id().into(),
            binding,
            wrapper,
            original,
        }
    }
    fn request(&self) -> SteamPublicationRequest {
        SteamPublicationRequest {
            icon:None,
            account_id: self.account.clone(),
            binding_id: self.binding.clone(),
            action: SteamPublicationAction::Upsert {
                title: "Synthetic registered game".into(),
                wrapper: self.wrapper.clone(),
            },
        }
    }
    fn config(&self) -> SaveborneConfiguration {
        ConfigurationStore::open_existing(&self.root)
            .unwrap()
            .load(KEY)
            .unwrap()
            .unwrap()
            .0
    }
    fn path(&self) -> PathBuf {
        self.config()
            .steam_account_instance(&self.account)
            .unwrap()
            .unwrap()
            .shortcuts_path()
    }
    fn host(&self) -> Host {
        Host {
            profile: self.root.clone(),
            writes: 0,
            closed: true,
            lose_ack: false,
            edit_profile: false,
            race_edit: false,
        }
    }
    fn prepare(&self, host: &mut Host) -> String {
        prepare_steam_publication(
            &self.root,
            KEY,
            self.request(),
            host,
            &AtomicBool::new(false),
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::canonicalize(&self.root).unwrap(),
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.root.file_name().unwrap())
        );
        assert!(
            self.root
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("saveborne-steam-publication-fixture-")
        );
        fs::remove_dir_all(&self.root).unwrap();
    }
}
// Test-only adapter writes exclusively under Fixture's checked synthetic root.
// It is not a native transaction implementation or production write authority.
struct Host {
    profile: PathBuf,
    writes: usize,
    closed: bool,
    lose_ack: bool,
    edit_profile: bool,
    race_edit: bool,
}
impl SteamPublicationHost for Host {
    fn ensure_closed(&mut self, _: &SteamAccountInstance) -> Result<(), ()> {
        if self.closed { Ok(()) } else { Err(()) }
    }
    fn inspect(&mut self, account: &SteamAccountInstance) -> Result<SteamFileImage, ()> {
        assert!(account.shortcuts_path().starts_with(&self.profile));
        let bytes = match fs::read(account.shortcuts_path()) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return Err(()),
        };
        let identity = digest(
            bytes
                .as_deref()
                .unwrap_or(b"synthetic missing-file identity"),
        );
        SteamFileImage::new(identity, bytes).map_err(|_| ())
    }
    fn publish_if_unchanged(
        &mut self,
        account: &SteamAccountInstance,
        identity: &str,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), ()> {
        self.ensure_closed(account)?;
        if self.race_edit {
            self.race_edit = false;
            fs::write(
                account.shortcuts_path(),
                b"synthetic foreign concurrent edit",
            )
            .unwrap();
        }
        let image = self.inspect(account)?;
        if image.identity != identity || image.bytes() != expected {
            return Err(());
        }
        self.writes += 1;
        fs::write(account.shortcuts_path(), replacement).unwrap();
        if self.edit_profile {
            self.edit_profile = false;
            let store = ConfigurationStore::open_existing(&self.profile).unwrap();
            let (mut config, revision) = store.load(KEY).unwrap().unwrap();
            config
                .set_enabled("fixture:concurrent-setting", true)
                .unwrap();
            store.save(&config, KEY, Some(&revision)).unwrap();
        }
        if self.lose_ack {
            self.lose_ack = false;
            Err(())
        } else {
            Ok(())
        }
    }
}
#[test]
fn explicitly_readding_deleted_shortcut_publishes_current_title_and_retains_others() {
    let f=Fixture::new();
    let mut host=f.host();
    let id=f.prepare(&mut host);
    execute_steam_publication(&f.root,KEY,&id,&mut host,&AtomicBool::new(false)).unwrap();
    // User deletes the Steam entry; Saveborne still holds its prior receipt.
    fs::write(f.path(),&f.original).unwrap();
    let mut request=f.request();
    request.action=SteamPublicationAction::Upsert{title:"Full corrected library title".into(),wrapper:f.wrapper.clone()};
    let next=prepare_steam_publication(&f.root,KEY,request,&mut host,&AtomicBool::new(false)).unwrap();
    assert_eq!(fs::read(f.path()).unwrap(),f.original);
    execute_steam_publication(&f.root,KEY,&next,&mut host,&AtomicBool::new(false)).unwrap();
    let published=fs::read(f.path()).unwrap();
    assert!(published.windows(PRIVATE.len()).any(|part|part==PRIVATE.as_bytes()));
    assert!(published.windows(b"Full corrected library title".len()).any(|part|part==b"Full corrected library title"));
    let mut request=f.request();
    request.action=SteamPublicationAction::Upsert{title:"Full corrected library title".into(),wrapper:f.wrapper.clone()};
    let retried=prepare_steam_publication(&f.root,KEY,request,&mut host,&AtomicBool::new(false)).unwrap();
    execute_steam_publication(&f.root,KEY,&retried,&mut host,&AtomicBool::new(false)).unwrap();
    assert_eq!(fs::read(f.path()).unwrap(),published);
    assert_eq!(host.writes,2);
    assert_eq!(f.config().launch_bindings().unwrap().len(),1);
}
#[test]
fn encrypted_original_precedes_publication_and_owned_removal_preserves_other_entries() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    assert_eq!(host.writes, 0);
    assert_eq!(fs::read(f.path()).unwrap(), f.original);
    let record = f
        .config()
        .steam_publications()
        .unwrap()
        .remove(&id)
        .unwrap();
    let intent = read_intent(&f.root, KEY, &record).unwrap();
    assert_eq!(
        B64.decode(intent.before.as_ref().unwrap()).unwrap(),
        f.original
    );
    let encrypted = fs::read(journal_path(&f.root, &id).unwrap()).unwrap();
    assert!(encrypted.starts_with(MAGIC));
    assert!(
        !encrypted
            .windows(PRIVATE.len())
            .any(|s| s == PRIVATE.as_bytes())
    );
    let published =
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)).unwrap();
    assert!(!published.removed);
    assert_eq!(published.job_id, id);
    assert!(published.app_id >= 0x80000000);
    assert_eq!(host.writes, 1);
    assert!(
        f.config()
            .steam_shortcut_ownership(&f.account, &f.binding)
            .unwrap()
            .is_some()
    );
    let remove = prepare_steam_publication(
        &f.root,
        KEY,
        SteamPublicationRequest {
            icon:None,
            account_id: f.account.clone(),
            binding_id: f.binding.clone(),
            action: SteamPublicationAction::Remove,
        },
        &mut host,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(
        execute_steam_publication(&f.root, KEY, &remove, &mut host, &AtomicBool::new(false))
            .unwrap()
            .removed
    );
    assert_eq!(fs::read(f.path()).unwrap(), f.original);
    assert!(
        f.config()
            .steam_shortcut_ownership(&f.account, &f.binding)
            .unwrap()
            .is_none()
    );
    assert!(journal_path(&f.root, &id).unwrap().exists());
    assert!(journal_path(&f.root, &remove).unwrap().exists());
}
#[test]
fn uncertain_write_reconciles_after_restart_without_rewriting_or_duplicate_profile_generations() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    host.lose_ack = true;
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)),
        Err(SteamPublicationError::Uncertain { .. })
    ));
    assert_eq!(host.writes, 1);
    assert!(
        f.config()
            .steam_shortcut_ownership(&f.account, &f.binding)
            .unwrap()
            .is_none()
    );
    execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)).unwrap();
    assert_eq!(host.writes, 1);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, revision) = store.load(KEY).unwrap().unwrap();
    execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)).unwrap();
    assert_eq!(host.writes, 1);
    assert_eq!(store.load(KEY).unwrap().unwrap().1, revision);
}
#[test]
fn concurrent_settings_after_write_hold_ownership_then_reconcile_preserving_settings() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    host.edit_profile = true;
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)),
        Err(SteamPublicationError::Finalization { .. })
    ));
    assert_eq!(host.writes, 1);
    assert!(
        f.config()
            .steam_shortcut_ownership(&f.account, &f.binding)
            .unwrap()
            .is_none()
    );
    execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)).unwrap();
    assert_eq!(host.writes, 1);
    assert_eq!(f.config().enabled("fixture:concurrent-setting"), Some(true));
}
#[test]
fn foreign_file_edits_are_never_overwritten_and_the_encrypted_original_remains() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    host.race_edit = true;
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)),
        Err(SteamPublicationError::Uncertain { .. })
    ));
    assert_eq!(host.writes, 0);
    assert_eq!(
        fs::read(f.path()).unwrap(),
        b"synthetic foreign concurrent edit"
    );
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)),
        Err(SteamPublicationError::Changed)
    ));
    let record = f
        .config()
        .steam_publications()
        .unwrap()
        .remove(&id)
        .unwrap();
    let intent = read_intent(&f.root, KEY, &record).unwrap();
    assert_eq!(
        B64.decode(intent.before.as_ref().unwrap()).unwrap(),
        f.original
    );
}
#[test]
fn cancellation_running_steam_and_duplicate_pending_requests_cannot_write() {
    let f = Fixture::new();
    let mut host = f.host();
    host.closed = false;
    assert!(
        prepare_steam_publication(
            &f.root,
            KEY,
            f.request(),
            &mut host,
            &AtomicBool::new(false)
        )
        .is_err()
    );
    assert!(f.config().steam_publications().unwrap().is_empty());
    host.closed = true;
    let id = f.prepare(&mut host);
    assert!(matches!(
        prepare_steam_publication(
            &f.root,
            KEY,
            f.request(),
            &mut host,
            &AtomicBool::new(false)
        ),
        Err(SteamPublicationError::Busy)
    ));
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(true)),
        Err(SteamPublicationError::Cancelled)
    ));
    assert_eq!(host.writes, 0);
    assert_eq!(fs::read(f.path()).unwrap(), f.original);
}
#[test]
fn tampered_journal_and_wrong_key_fail_before_a_host_write() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    let record = f
        .config()
        .steam_publications()
        .unwrap()
        .remove(&id)
        .unwrap();
    assert!(matches!(
        read_intent(&f.root, &[b'9'; 64], &record),
        Err(SteamPublicationError::Authentication)
    ));
    let path = journal_path(&f.root, &id).unwrap();
    let mut encrypted = fs::read(&path).unwrap();
    let end = encrypted.len() - 1;
    encrypted[end] ^= 1;
    fs::write(path, encrypted).unwrap();
    assert!(matches!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)),
        Err(SteamPublicationError::Authentication)
    ));
    assert_eq!(host.writes, 0);
    assert_eq!(fs::read(f.path()).unwrap(), f.original);
}
#[test]
fn restart_listing_and_abandonment_preserve_originals_and_cannot_cancel_uncertain_writes() {
    let f = Fixture::new();
    let mut host = f.host();
    let id = f.prepare(&mut host);
    let jobs = steam_publication_jobs(&f.root, KEY).unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].job_id, id);
    assert_eq!(jobs[0].state, "prepared");
    assert_eq!(jobs[0].account_id, f.account);
    assert_eq!(jobs[0].binding_id, f.binding);
    abandon_prepared_steam_publication(&f.root, KEY, &id).unwrap();
    assert_eq!(
        steam_publication_jobs(&f.root, KEY).unwrap()[0].state,
        "abandoned"
    );
    assert_eq!(host.writes, 0);
    assert_eq!(fs::read(f.path()).unwrap(), f.original);
    assert!(journal_path(&f.root, &id).unwrap().exists());
    assert!(
        execute_steam_publication(&f.root, KEY, &id, &mut host, &AtomicBool::new(false)).is_err()
    );
    let next = f.prepare(&mut host);
    assert_ne!(id, next);
    host.lose_ack = true;
    assert!(
        execute_steam_publication(&f.root, KEY, &next, &mut host, &AtomicBool::new(false)).is_err()
    );
    assert!(abandon_prepared_steam_publication(&f.root, KEY, &next).is_err());
    execute_steam_publication(&f.root, KEY, &next, &mut host, &AtomicBool::new(false)).unwrap();
    assert_eq!(host.writes, 1);
}
