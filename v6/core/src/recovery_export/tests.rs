use super::*;
use crate::SaveborneConfiguration;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool};
const PROFILE: &[u8] = &[b'3'; 64];
const RECOVERY: &[u8] = &[b'a'; 64];
struct Fixture(PathBuf);
fn import_config(path: &Path, bytes: &[u8]) -> Result<SaveborneConfiguration, ConfigurationError> {
    let source = path.join("synthetic-legacy.json");
    fs::write(&source, bytes).unwrap();
    SaveborneConfiguration::import_v5(&source)
}
impl Fixture {
    fn new() -> Self {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).unwrap();
        let suffix: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
        let path = std::env::temp_dir().join(format!("saveborne-export-fixture-{suffix}"));
        fs::create_dir(&path).unwrap();
        let config=import_config(&path, br#"{"config_version":4,"cloud":{"recovery_key":"AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA"}}"#).unwrap();
        ConfigurationStore::open(&path)
            .unwrap()
            .save(&config, PROFILE, None)
            .unwrap();
        Self(path)
    }
    fn store(&self) -> ConfigurationStore {
        ConfigurationStore::open_existing(&self.0).unwrap()
    }
    fn file(&self, name: &str) -> File {
        let mut options = fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(self.0.join(name)).unwrap()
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
                .starts_with("saveborne-export-fixture-")
        );
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn exports_original_normalized_key_decrypts_snapshot_and_records_no_secret_in_result() {
    let f = Fixture::new();
    let (before, old_revision) = f.store().load(PROFILE).unwrap().unwrap();
    assert!(!before.recovery_key_export_recorded().unwrap());
    fs::create_dir(f.0.join("saves")).unwrap();
    let source = f.0.join("saves/slot.sav");
    fs::write(&source, b"synthetic progress").unwrap();
    let cancel = AtomicBool::new(false);
    let snapshot = crate::create_local_snapshot(
        &f.0.join("history"),
        &[crate::BackupSource {
            id: "custom:test".into(),
            name: "Test".into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            path: source.clone(),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        }],
        crate::SnapshotMetadata {
            created_at: "2026-12-03T00:00:00Z".into(),
            device: "Fixture".into(),
            app_version: "Test".into(),
        },
        RECOVERY,
        &cancel,
    )
    .unwrap();
    let directory = f.0.join("history/snapshots").join(snapshot.id);
    let encrypted = directory.join("snapshot.enc");
    let checksum = directory.join("snapshot.enc.sha256");
    let encrypted_before = fs::read(&encrypted).unwrap();
    let mut output = f.file("recovery.key");
    let result = export_profile_recovery_key(&f.0, PROFILE, &mut output, true).unwrap();
    drop(output);
    let text = Zeroizing::new(fs::read(f.0.join("recovery.key")).unwrap());
    assert_eq!(text.len(), 65);
    assert_eq!(&text[..64], RECOVERY);
    assert_eq!(text[64], b'\n');
    assert!(crate::authenticate_snapshot(&encrypted, &checksum, text.as_ref()).is_ok());
    let (after, revision) = f.store().load(PROFILE).unwrap().unwrap();
    assert_eq!(result.profile_sequence, revision.sequence);
    assert_eq!(revision.sequence, old_revision.sequence + 1);
    assert!(after.recovery_key_export_recorded().unwrap());
    assert_eq!(before.backup_key().unwrap(), after.backup_key().unwrap());
    let result = serde_json::to_string(&result).unwrap();
    assert!(!result.contains(std::str::from_utf8(RECOVERY).unwrap()));
    assert!(!result.contains("key"));
    assert_eq!(fs::read(source).unwrap(), b"synthetic progress");
    assert_eq!(fs::read(encrypted).unwrap(), encrypted_before);
}
#[test]
fn confirms_existing_ascii_utf8_and_utf16_key_files_without_changing_keys_or_source() {
    let grouped = "AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA-AAAAAAAA\r\n";
    let mut little = vec![0xff, 0xfe];
    for unit in grouped.encode_utf16() {
        little.extend_from_slice(&unit.to_le_bytes());
    }
    let mut big = vec![0xfe, 0xff];
    for unit in grouped.encode_utf16() {
        big.extend_from_slice(&unit.to_be_bytes());
    }
    let mut utf8 = vec![0xef, 0xbb, 0xbf];
    utf8.extend_from_slice(grouped.as_bytes());
    for content in [
        RECOVERY.to_vec(),
        grouped.as_bytes().to_vec(),
        utf8,
        little,
        big,
    ] {
        let f = Fixture::new();
        let path = f.0.join("existing.key");
        fs::write(&path, &content).unwrap();
        let (before, old) = f.store().load(PROFILE).unwrap().unwrap();
        let mut file = File::open(&path).unwrap();
        let result = confirm_profile_recovery_key_file(&f.0, PROFILE, &mut file, true).unwrap();
        assert!(result.matched);
        let (after, current) = f.store().load(PROFILE).unwrap().unwrap();
        assert!(after.recovery_key_export_recorded().unwrap());
        assert_eq!(result.profile_sequence, current.sequence);
        assert_eq!(current.sequence, old.sequence + 1);
        assert!(before.backup_key().unwrap().as_slice() == after.backup_key().unwrap().as_slice());
        assert!(fs::read(&path).unwrap() == content);
        let public = serde_json::to_string(&result).unwrap();
        assert!(!public.contains("key"));
        assert!(!public.contains(std::str::from_utf8(RECOVERY).unwrap()));
        confirm_profile_recovery_key_file(&f.0, PROFILE, &mut file, true).unwrap();
        assert_eq!(f.store().load(PROFILE).unwrap().unwrap().1, current);
    }
}
#[test]
fn confirmation_holds_mismatch_malformed_oversized_and_unconsented_files_without_receipts() {
    for (content, mismatch) in [
        (vec![b'b'; 64], true),
        (b"not a key".to_vec(), false),
        (vec![b'a'; 4097], false),
        (vec![0xff, 0xfe, 0], false),
        (vec![], false),
    ] {
        let f = Fixture::new();
        let path = f.0.join("existing.key");
        fs::write(&path, &content).unwrap();
        let (_, revision) = f.store().load(PROFILE).unwrap().unwrap();
        let mut file = File::open(&path).unwrap();
        assert!(matches!(
            confirm_profile_recovery_key_file(&f.0, PROFILE, &mut file, false),
            Err(RecoveryConfirmationError::ConsentRequired)
        ));
        let result = confirm_profile_recovery_key_file(&f.0, PROFILE, &mut file, true);
        assert!(matches!(
            (mismatch, result),
            (true, Err(RecoveryConfirmationError::KeyMismatch))
                | (false, Err(RecoveryConfirmationError::InvalidFile))
        ));
        let (config, current) = f.store().load(PROFILE).unwrap().unwrap();
        assert_eq!(current, revision);
        assert!(!config.recovery_key_export_recorded().unwrap());
        assert!(fs::read(path).unwrap() == content);
    }
}
#[test]
fn confirmation_cas_preserves_concurrent_settings_and_key_context_readiness() {
    let f = Fixture::new();
    let path = f.0.join("existing.key");
    fs::write(&path, RECOVERY).unwrap();
    let mut file = File::open(&path).unwrap();
    let result = confirm_with_hook(&f.0, PROFILE, &mut file, true, &mut || {
        let store = f.store();
        let (mut config, revision) = store.load(PROFILE).unwrap().unwrap();
        config
            .set_enabled("fixture:concurrent-setting", true)
            .unwrap();
        store.save(&config, PROFILE, Some(&revision)).unwrap();
    });
    assert!(matches!(
        result,
        Err(RecoveryConfirmationError::MatchedFileProfileCommit(
            ConfigurationError::Changed
        ))
    ));
    let (config, _) = f.store().load(PROFILE).unwrap().unwrap();
    assert_eq!(config.enabled("fixture:concurrent-setting"), Some(true));
    assert!(!config.recovery_key_export_recorded().unwrap());
    confirm_profile_recovery_key_file(&f.0, PROFILE, &mut file, true).unwrap();
    assert!(
        f.store()
            .load(PROFILE)
            .unwrap()
            .unwrap()
            .0
            .recovery_key_export_recorded()
            .unwrap()
    );
    assert!(fs::read(path).unwrap() == RECOVERY);
    let context = config.backup_key_context().unwrap();
    let other=import_config(&f.0,serde_json::to_vec(&serde_json::json!({"config_version":4,"cloud":{"recovery_key":"b".repeat(64)},"saveborne_recovery_key_confirmation":{"schema":1,"key_context":context}})).unwrap().as_slice()).unwrap();
    assert!(!other.recovery_key_export_recorded().unwrap());
}
#[test]
fn rejects_no_consent_wrong_profile_key_nonempty_and_readonly_without_receipt() {
    let f = Fixture::new();
    let (_, revision) = f.store().load(PROFILE).unwrap().unwrap();
    let mut file = f.file("output.key");
    assert!(matches!(
        export_profile_recovery_key(&f.0, PROFILE, &mut file, false),
        Err(RecoveryExportError::ConsentRequired)
    ));
    assert!(matches!(
        export_profile_recovery_key(&f.0, &[b'9'; 64], &mut file, true),
        Err(RecoveryExportError::Configuration(
            ConfigurationError::Authentication
        ))
    ));
    assert_eq!(file.metadata().unwrap().len(), 0);
    file.write_all(b"existing bytes").unwrap();
    assert!(matches!(
        export_profile_recovery_key(&f.0, PROFILE, &mut file, true),
        Err(RecoveryExportError::InvalidDestination)
    ));
    drop(file);
    assert_eq!(fs::read(f.0.join("output.key")).unwrap(), b"existing bytes");
    drop(f.file("readonly.key"));
    let mut readonly = File::open(f.0.join("readonly.key")).unwrap();
    assert!(matches!(
        export_profile_recovery_key(&f.0, PROFILE, &mut readonly, true),
        Err(RecoveryExportError::FileAccess)
    ));
    let (config, current) = f.store().load(PROFILE).unwrap().unwrap();
    assert_eq!(current, revision);
    assert!(!config.recovery_key_export_recorded().unwrap());
}
#[test]
fn competing_profile_edit_keeps_verified_file_and_does_not_overwrite_newer_settings() {
    let f = Fixture::new();
    let mut file = f.file("output.key");
    let error = export_with_hook(&f.0, PROFILE, &mut file, true, &mut || {
        let store = f.store();
        let (mut config, revision) = store.load(PROFILE).unwrap().unwrap();
        config
            .set_process_binding("custom:changed", vec!["fixture.exe".into()])
            .unwrap();
        store.save(&config, PROFILE, Some(&revision)).unwrap();
    });
    assert!(matches!(
        error,
        Err(RecoveryExportError::VerifiedFileProfileCommit(
            ConfigurationError::Changed
        ))
    ));
    drop(file);
    let text = Zeroizing::new(fs::read(f.0.join("output.key")).unwrap());
    assert_eq!(&text[..64], RECOVERY);
    let (config, _) = f.store().load(PROFILE).unwrap().unwrap();
    assert!(!config.recovery_key_export_recorded().unwrap());
    assert!(
        config
            .process_bindings()
            .unwrap()
            .contains_key("custom:changed")
    );
    // Retry creates a different file containing the SAME key; no rotation.
    let mut retry = f.file("retry.key");
    assert!(export_profile_recovery_key(&f.0, PROFILE, &mut retry, true).is_ok());
    drop(retry);
    assert_eq!(*text, fs::read(f.0.join("retry.key")).unwrap());
}
#[test]
fn missing_store_is_not_created_and_stale_or_malformed_receipts_do_not_authorize_setup() {
    let f = Fixture::new();
    let empty = f.0.join("missing");
    fs::create_dir(&empty).unwrap();
    let mut file = f.file("output.key");
    assert!(matches!(
        export_profile_recovery_key(&empty, PROFILE, &mut file, true),
        Err(RecoveryExportError::Configuration(
            ConfigurationError::InvalidStore
        ))
    ));
    assert!(!empty.join("saveborne-config-v1").exists());
    assert_eq!(file.metadata().unwrap().len(), 0);
    let config=import_config(&f.0, br#"{"cloud":{"recovery_key":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},"saveborne_recovery_key_export":{"schema":1,"key_context":"wrong"}}"#).unwrap();
    assert!(!config.recovery_key_export_recorded().unwrap());
    let config=import_config(&f.0, br#"{"cloud":{"recovery_key":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},"saveborne_recovery_key_export":{"schema":1,"unexpected":true}}"#).unwrap();
    assert_eq!(
        config.recovery_key_export_recorded(),
        Err(ConfigurationError::InvalidConfiguration)
    );
}
