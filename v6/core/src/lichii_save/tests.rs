use super::*;
use crate::{AdapterConfig, discover_adapters, validate_adapter_destination};
use std::fs;
const MK8: &str = "0100152000022000";
const OOT: &str = "0400486024DEC000";
const USER: &str = "00112233445566778899AABBCCDDEEFF";
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut random = [0u8; 16];
        getrandom::getrandom(&mut random).unwrap();
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-lichii-layout-{suffix}"));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn root(&self) -> PathBuf {
        self.0.join("chosen-save-root")
    }
    fn directory(&self, relative: &str) -> PathBuf {
        let path = self.root().join(relative);
        fs::create_dir_all(&path).unwrap();
        path
    }
    fn adapters(&self) -> AdapterConfig {
        let mut c = AdapterConfig::default();
        c.roots
            .insert("lichii".into(), vec![self.root(), self.root()]);
        c
    }
    fn source(&self, path: PathBuf, title: &str) -> BackupSource {
        BackupSource {
            id: format!("lichii:{title}"),
            name: "Synthetic game".into(),
            emulator: "Lichii".into(),
            kind: "DIR".into(),
            path,
            enabled: true,
            rating_companion: None,
            paired_store: None,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(
            self.0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saveborne-lichii-layout-")
        );
        assert_eq!(
            fs::canonicalize(&self.0).unwrap().parent().unwrap(),
            fs::canonicalize(std::env::temp_dir()).unwrap()
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn discovers_legacy_account_device_and_validates_only_exact_active_destinations() {
    let f = Fixture::new();
    let legacy = f.directory(&format!("0000000000000000/{USER}/{MK8}"));
    let account = f.directory(&format!("account/{}/{OOT}/0", USER.to_ascii_lowercase()));
    let device = f.directory("device/0100AABBCCDD0000/0");
    f.directory(&format!("0000000000000001/{USER}/0100000000001000"));
    f.directory(&format!("account/{USER}/0100000000002000/1"));
    f.directory("cache/0100000000003000");
    let config = f.adapters();
    let rows = discover_adapters(&config).unwrap();
    assert_eq!(rows.len(), 3);
    for path in [legacy, account, device] {
        let row = rows.iter().find(|r| r.path == path).unwrap();
        assert!(row.enabled);
        validate_adapter_destination(&config, row, &path).unwrap();
        assert!(validate_adapter_destination(&config, row, path.parent().unwrap()).is_err());
        assert!(validate_adapter_destination(&config, row, &f.root()).is_err());
    }
}
#[test]
fn prefers_future_layout_using_uuid_byte_order_and_holds_stale_overrides() {
    let f = Fixture::new();
    let old = f.directory(&format!("0000000000000000/{USER}/{OOT}"));
    let future = f.directory(&format!("account/ffeeddccbbaa99887766554433221100/{OOT}/0"));
    let mut adapters = f.adapters();
    let rows = discover_adapters(&adapters).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].path, future);
    let config = SaveborneConfiguration::fresh().unwrap();
    assert!(!automatic_source(&config, &f.source(old.clone(), OOT)));
    assert!(automatic_source(&config, &f.source(future.clone(), OOT)));
    adapters
        .overrides
        .insert(format!("lichii:{OOT}"), old.clone());
    assert!(
        !discover_adapters(&adapters)
            .unwrap()
            .iter()
            .any(|r| r.id == format!("lichii:{OOT}"))
    );
    assert_eq!(adapters.overrides[&format!("lichii:{OOT}")], old);
    let old_device = f.directory(&format!("0000000000000000/{}/{MK8}", "0".repeat(32)));
    let new_device = f.directory(&format!("device/{MK8}/0"));
    assert!(!automatic_source(&config, &f.source(old_device, MK8)));
    assert!(automatic_source(&config, &f.source(new_device, MK8)));
}
#[test]
fn receive_requires_one_reviewed_title_and_holds_aggregate_mixed_or_mismatched_stores() {
    let f = Fixture::new();
    let path = f.directory(&format!("account/{}/{MK8}/0", USER.to_ascii_lowercase()));
    let source = f.source(path.clone(), MK8);
    let mut config = SaveborneConfiguration::fresh().unwrap();
    assert!(automatic_source(&config, &source));
    let second = f.directory(&format!("account/{}/{MK8}/0", "1".repeat(32)));
    assert!(!automatic_source(&config, &source));
    config.set_path_override(&source.id, Some(&path)).unwrap();
    assert!(automatic_source(&config, &source));
    config.set_path_override(&source.id, Some(&second)).unwrap();
    assert!(!automatic_source(&config, &source));
    config.set_path_override(&source.id, Some(&path)).unwrap();
    config.set_enabled("lichii:user-save-store", true).unwrap();
    assert!(!automatic_source(&config, &source));
    config.set_enabled("lichii:user-save-store", false).unwrap();
    assert!(automatic_source(&config, &source));
    let mut wrong = source.clone();
    wrong.id = format!("lichii:{OOT}");
    assert!(!automatic_source(&config, &wrong));
    wrong = source.clone();
    wrong.id = "custom:existing-game".into();
    assert!(!automatic_source(&config, &wrong));
    wrong = source.clone();
    wrong.path = f.root();
    assert!(!automatic_source(&config, &wrong));
    wrong = source.clone();
    wrong.paired_store = Some(f.root());
    assert!(!automatic_source(&config, &wrong));
    f.directory(&format!("device/{MK8}/0"));
    assert!(!automatic_source(&config, &source));
}
#[test]
fn redirected_titles_cannot_be_discovered_or_automatically_restored() {
    let f = Fixture::new();
    let user = f.directory(&format!("0000000000000000/{USER}"));
    let outside = f.0.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("progress.dat"), b"retained synthetic bytes").unwrap();
    let link = user.join(MK8);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let result = std::process::Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link.to_string_lossy().replace('/', "\\"))
            .arg(outside.to_string_lossy().replace('/', "\\"))
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "Junction fixture failed: status {:?}; {}",
            result.status.code(),
            String::from_utf8_lossy(&result.stderr)
        );
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert!(checked_local_path(&link).is_err());
    let config = SaveborneConfiguration::fresh().unwrap();
    assert!(!automatic_source(&config, &f.source(link.clone(), MK8)));
    assert!(
        !discover_adapters(&f.adapters())
            .unwrap()
            .iter()
            .any(|r| r.id == format!("lichii:{MK8}"))
    );
    assert_eq!(
        fs::read(outside.join("progress.dat")).unwrap(),
        b"retained synthetic bytes"
    );
    #[cfg(windows)]
    fs::remove_dir(link).unwrap();
    #[cfg(unix)]
    fs::remove_file(link).unwrap();
}
#[test]
fn custom_identity_requires_its_own_protected_title_and_exact_save_directory() {
    let f = Fixture::new();
    let path = f.directory(&format!("account/{}/{MK8}/0", USER.to_ascii_lowercase()));
    let mut source = f.source(path.clone(), MK8);
    source.id = "custom:existing-game".into();
    let settings = f.0.join("synthetic-settings.json");
    let make = |title: &str| {
        fs::write(&settings,serde_json::to_vec(&serde_json::json!({"config_version":4,"custom_targets":[{"id":source.id,"name":"Custom game","emulator":"Lichii","kind":"DIR","enabled":true,"path":path,"title_id":title}]})).unwrap()).unwrap();
        SaveborneConfiguration::import_v5(&settings).unwrap()
    };
    let config = make(MK8);
    assert!(automatic_source(&config, &source));
    assert!(!automatic_source(&make(OOT), &source));
    assert!(!automatic_source(&make(""), &source));
    let mut wrong = source.clone();
    wrong.path = f.root();
    assert!(!automatic_source(&config, &wrong));
    f.directory(&format!("device/{MK8}/0"));
    assert!(!automatic_source(&config, &source));
}
#[cfg(unix)]
#[test]
fn linux_layout_case_matches_the_emulators_formatted_paths() {
    let f = Fixture::new();
    let bad = f.directory(&format!("account/{USER}/{OOT}/0"));
    assert!(parse(&bad).is_none());
    let good = f.directory(&format!("account/{}/{OOT}/0", USER.to_ascii_lowercase()));
    assert!(parse(&good).is_some());
    let lower = f.directory(&format!(
        "account/{}/{}/0",
        USER.to_ascii_lowercase(),
        OOT.to_ascii_lowercase()
    ));
    assert!(parse(&lower).is_none());
}
