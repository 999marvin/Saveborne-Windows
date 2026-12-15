use super::*;
use crate::{
    ConfigurationStore, SaveborneConfiguration, SteamShortcutSpec, plan_remove_steam_shortcut,
    plan_steam_shortcut,
};
const KEY: &[u8] = &[b'5'; 64];
#[test]
fn remembered_portable_roots_are_revalidated_without_moving_or_removing_records(){
    let f=Fixture::new();let root=f.install("PortableSteam","12345");let account=discover_steam_account_instances(std::slice::from_ref(&root)).unwrap().remove(0);let mut config=SaveborneConfiguration::fresh().unwrap();config.register_steam_account_instance(&account).unwrap();
    let roots=config.steam_discovery_roots(&[]).unwrap();assert_eq!(roots.len(),1);assert_eq!(discover_steam_account_instances(&roots).unwrap()[0].id(),account.id());assert_eq!(config.steam_discovery_roots(std::slice::from_ref(&root)).unwrap().len(),1);
    fs::rename(&root,f.0.join("MovedSteam")).unwrap();assert!(config.steam_discovery_roots(&[]).unwrap().is_empty());assert!(config.steam_account_instance(account.id()).is_err());assert!(config.steam_discovery_roots(&vec![root;129]).is_err());
}
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-steam-account-fixture-{id}"));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn install(&self, name: &str, user: &str) -> PathBuf {
        let root = self.0.join(name);
        fs::create_dir_all(root.join("userdata").join(user).join("config")).unwrap();
        root
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert_eq!(
            fs::canonicalize(&self.0).unwrap(),
            fs::canonicalize(std::env::temp_dir())
                .unwrap()
                .join(self.0.file_name().unwrap())
        );
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .starts_with("saveborne-steam-account-fixture-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn same_user_in_two_installs_has_distinct_stable_instances_without_login_file_reads() {
    let f = Fixture::new();
    let a = f.install("SteamA", "12345");
    let b = f.install("Portable Steam B", "12345");
    f.install("SteamA", "54321");
    fs::create_dir_all(a.join("config")).unwrap();
    fs::write(
        a.join("config/loginusers.vdf"),
        b"not parsed; contains synthetic private data",
    )
    .unwrap();
    let first = discover_steam_account_instances(&[a.clone(), b.clone(), a.clone()]).unwrap();
    assert_eq!(first.len(), 3);
    let ids: BTreeSet<_> = first.iter().map(|a| a.id().to_owned()).collect();
    assert_eq!(ids.len(), 3);
    let again = discover_steam_account_instances(&[b, a]).unwrap();
    assert_eq!(ids, again.iter().map(|a| a.id().to_owned()).collect());
    assert!(first.iter().all(|a| instance_id_valid(a.id())));
    assert!(first.iter().all(|a| !a.shortcuts_path().exists()));
}
#[test]
fn protected_catalog_reopens_without_key_changes_and_refuses_a_missing_account_directory() {
    let f = Fixture::new();
    let root = f.install("Steam", "12345");
    let account = discover_steam_account_instances(&[root.clone()])
        .unwrap()
        .pop()
        .unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let key = config.backup_key().unwrap();
    assert!(config.register_steam_account_instance(&account).unwrap());
    assert!(!config.register_steam_account_instance(&account).unwrap());
    assert!(config.steam_account_instance("12345").unwrap().is_none());
    let store = ConfigurationStore::open(&f.0).unwrap();
    store.save(&config, KEY, None).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    let reopened = config
        .steam_account_instance(account.id())
        .unwrap()
        .unwrap();
    assert_eq!(
        reopened.shortcuts_path(),
        root.join("userdata/12345/config/shortcuts.vdf")
    );
    assert!(config.backup_key().unwrap().as_slice() == key.as_slice());
    fs::rename(
        root.join("userdata/12345/config"),
        root.join("userdata/12345/moved-config"),
    )
    .unwrap();
    assert!(config.steam_account_instance(account.id()).is_err());
}
#[test]
fn scoped_receipts_cannot_be_reused_in_another_install_and_legacy_numeric_plans_remain_readable() {
    let f = Fixture::new();
    let roots = [f.install("A", "12345"), f.install("B", "12345")];
    let accounts = discover_steam_account_instances(&roots).unwrap();
    let wrapper = f.0.join("Saveborne.Launcher.exe");
    fs::write(&wrapper, b"synthetic launcher placeholder, never executed").unwrap();
    let spec = SteamShortcutSpec {
        account: accounts[0].id().into(),
        binding: "a".repeat(32),
        title: "Fixture".into(),
        wrapper: wrapper.clone(),
    };
    let plan = plan_steam_shortcut(None, &spec, None).unwrap();
    let receipt = plan.receipt().unwrap();
    assert_eq!(receipt.account(), accounts[0].id());
    assert!(plan_remove_steam_shortcut(plan.bytes(), accounts[1].id(), receipt).is_err());
    assert!(plan_remove_steam_shortcut(plan.bytes(), accounts[0].id(), receipt).is_ok());
    let legacy = SteamShortcutSpec {
        account: "12345".into(),
        binding: "b".repeat(32),
        title: "Legacy fixture".into(),
        wrapper,
    };
    let old = plan_steam_shortcut(None, &legacy, None).unwrap();
    assert!(plan_remove_steam_shortcut(old.bytes(), "12345", old.receipt().unwrap()).is_ok());
    let mut config = SaveborneConfiguration::fresh().unwrap();
    // Fixture metadata models a published new receipt plus a preserved historical
    // numeric receipt. No installation is inferred for the historical account.
    config.record_published_steam_shortcut(receipt).unwrap();
    config
        .record_published_steam_shortcut(old.receipt().unwrap())
        .unwrap();
    let store = ConfigurationStore::open(&f.0).unwrap();
    store.save(&config, KEY, None).unwrap();
    let (config, _) = store.load(KEY).unwrap().unwrap();
    assert!(
        config
            .steam_shortcut_ownership(accounts[0].id(), &"a".repeat(32))
            .unwrap()
            .is_some()
    );
    assert!(
        config
            .steam_shortcut_ownership("12345", &"b".repeat(32))
            .unwrap()
            .is_some()
    );
    assert!(
        plan_steam_shortcut(
            Some(plan.bytes()),
            &SteamShortcutSpec {
                account: accounts[1].id().into(),
                ..spec
            },
            Some(receipt)
        )
        .is_err()
    );
}
#[test]
fn missing_roots_and_non_account_folders_are_not_guessed_as_an_active_user() {
    let f = Fixture::new();
    let root = f.install("Steam", "0");
    f.install("Steam", "nonnumeric");
    fs::create_dir_all(root.join("userdata/12345")).unwrap();
    assert!(
        discover_steam_account_instances(&[root, f.0.join("MissingRoot")])
            .unwrap()
            .is_empty()
    );
    assert!(discover_steam_account_instances(&[PathBuf::from("relative")]).is_err());
}
#[test]
fn stored_identity_tampering_is_rejected_before_it_can_resolve_a_shortcuts_path() {
    let f = Fixture::new();
    let root = f.install("Steam", "12345");
    let account = discover_steam_account_instances(&[root])
        .unwrap()
        .pop()
        .unwrap();
    let mut stored = account.stored.clone();
    stored.user = "54321".into();
    assert!(stored.resolve().is_err());
}
#[test]
fn redirected_account_directories_are_rejected_without_traversal() {
    let f = Fixture::new();
    let root = f.install("Steam", "12345");
    let other = f.install("Other", "54321");
    let link = root.join("userdata").join("54321");
    let target = other.join("userdata").join("54321");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &link).unwrap();
    assert!(discover_steam_account_instances(&[root]).is_err());
    #[cfg(windows)]
    fs::remove_dir(&link).unwrap();
    #[cfg(unix)]
    fs::remove_file(&link).unwrap();
    assert!(target.join("config").is_dir());
}
