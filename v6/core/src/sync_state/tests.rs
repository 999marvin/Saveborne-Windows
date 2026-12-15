use super::*;
use crate::{ConfigurationStore, SaveborneConfiguration};

#[test]
fn v5_three_way_matrix_never_guesses_a_conflict_from_timestamps_or_other_peers() {
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let c = "c".repeat(64);
    let peer = format!("trusted:{}", "d".repeat(64));
    let mut state = SyncBaselines::default();
    for (local, remote, action) in [
        (None, None, SyncAction::NoSave),
        (Some(a.as_str()), None, SyncAction::Send),
        (None, Some(a.as_str()), SyncAction::Receive),
        (Some(a.as_str()), Some(a.as_str()), SyncAction::Identical),
        (Some(a.as_str()), Some(b.as_str()), SyncAction::Conflict),
    ] {
        assert_eq!(
            state.plan("custom:test", &peer, local, remote).unwrap(),
            action
        );
    }
    state
        .record_verified("custom:test", &peer, &a, &a, &a, "2026-12-02T18:00:00Z")
        .unwrap();
    assert_eq!(
        state
            .plan("custom:test", &peer, Some(&b), Some(&a))
            .unwrap(),
        SyncAction::Send
    );
    assert_eq!(
        state
            .plan("custom:test", &peer, Some(&a), Some(&b))
            .unwrap(),
        SyncAction::Receive
    );
    assert_eq!(
        state
            .plan("custom:test", &peer, Some(&b), Some(&c))
            .unwrap(),
        SyncAction::Conflict
    );
    let other = format!("trusted:{}", "e".repeat(64));
    assert_eq!(
        state
            .plan("custom:test", &other, Some(&a), Some(&b))
            .unwrap(),
        SyncAction::Conflict
    );
    assert_eq!(
        state.record_verified("custom:test", &peer, &a, &b, &a, "now"),
        Err(SyncStateError::UnverifiedCompletion)
    );
    assert_eq!(
        state.record_verified("custom:test", &peer, &a, &a, &b, "now"),
        Err(SyncStateError::UnverifiedCompletion)
    );
    assert_eq!(
        state
            .plan("custom:test", &peer, Some(&a), Some(&b))
            .unwrap(),
        SyncAction::Receive
    );
}

struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("saveborne-sync-{}-{unique}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.0.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&self.0).unwrap(), expected);
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn legacy_baselines_round_trip_in_encrypted_profile_without_rewriting_v5_state() {
    let fixture = Fixture::new();
    let peer = format!("trusted:{}", "d".repeat(64));
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let bytes=serde_json::to_vec(&json!({"last_sync":{"custom:test":{"signature":a,"peer":peer,"at":"old","extension":42}},"extension":{"keep":true}})).unwrap();
    let path = fixture.0.join("state.json");
    std::fs::write(&path, &bytes).unwrap();
    let mut state = SyncBaselines::import_v5(&path).unwrap();
    assert_eq!(
        state
            .plan("custom:test", &peer, Some(&a), Some(&b))
            .unwrap(),
        SyncAction::Receive
    );
    state
        .record_verified("custom:test", &peer, &b, &b, &b, "2026-12-02")
        .unwrap();
    let legacy = fixture.0.join("config.json");
    std::fs::write(&legacy, b"{\"config_version\":4}").unwrap();
    let mut config = SaveborneConfiguration::import_v5(&legacy).unwrap();
    config.set_sync_baselines(&state).unwrap();
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    let key = [b'7'; 64];
    store.save(&config, &key, None).unwrap();
    let loaded = store
        .load(&key)
        .unwrap()
        .unwrap()
        .0
        .sync_baselines()
        .unwrap();
    assert_eq!(
        loaded
            .plan("custom:test", &peer, Some(&a), Some(&b))
            .unwrap(),
        SyncAction::Send
    );
    assert_eq!(loaded.last_sync["custom:test"]["extension"], 42);
    assert_eq!(loaded.extra["extension"]["keep"], true);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
}

#[test]
fn stable_file_and_unicode_directory_signatures_match_v5_byte_layout() {
    let fixture = Fixture::new();
    let file = fixture.0.join("slot.sav");
    std::fs::write(&file, b"abc").unwrap();
    let mut source = BackupSource {
        id: "custom:test".into(),
        name: "test".into(),
        emulator: "test".into(),
        kind: "FILE".into(),
        path: file.clone(),
        enabled: true,
        rating_companion: None,
        paired_store: None,
    };
    assert_eq!(
        legacy_content_signature(&source, &AtomicBool::new(false)).unwrap(),
        format!("{:x}", Sha256::digest(b"FILE\0abc"))
    );
    let folder = fixture.0.join("folder");
    std::fs::create_dir_all(folder.join("empty")).unwrap();
    std::fs::write(folder.join("a.sav"), b"one").unwrap();
    std::fs::write(folder.join("Öther.sav"), b"two").unwrap();
    source.kind = "DIR".into();
    source.path = folder;
    let expected = Sha256::digest("DIR\0a.sav\x003\0oneÖther.sav\x003\0two".as_bytes());
    assert_eq!(
        legacy_content_signature(&source, &AtomicBool::new(false)).unwrap(),
        format!("{expected:x}")
    );
    assert_eq!(
        legacy_content_signature(&source, &AtomicBool::new(true)),
        Err(BackupError::Cancelled)
    );
    assert_eq!(std::fs::read(file).unwrap(), b"abc");
}
