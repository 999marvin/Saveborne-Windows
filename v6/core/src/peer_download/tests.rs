use super::*;
use crate::{BackupSource, PairingIdentity, legacy_content_signature, legacy_transport_proof};
use std::net::{TcpListener, TcpStream};
use std::thread::JoinHandle;
use std::time::Duration;

struct Fixture {
    root: PathBuf,
    source: BackupSource,
}
impl Fixture {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-peer-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(root.join("remote/Nested")).unwrap();
        std::fs::write(root.join("remote/slot.sav"), b"new slot").unwrap();
        std::fs::write(root.join("remote/Nested/Öther.sav"), b"new nested slot").unwrap();
        std::fs::create_dir(root.join("spool")).unwrap();
        std::fs::create_dir(root.join("journals")).unwrap();
        std::fs::create_dir(root.join("local")).unwrap();
        std::fs::write(root.join("local/old.sav"), b"old progress").unwrap();
        let source = BackupSource {
            id: "custom:Öther/slot".into(),
            name: "Synthetic".into(),
            emulator: "Synthetic".into(),
            kind: "DIR".into(),
            path: root.join("remote"),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        };
        Self { root, source }
    }
    fn local(&self) -> BackupSource {
        BackupSource {
            path: self.root.join("local"),
            ..self.source.clone()
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.root.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&self.root).unwrap(), expected);
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}
#[derive(Clone, Copy)]
enum Mode {
    Good,
    MissingHash,
    WrongHash,
    BadPayload,
    Truncated,
    DuplicateTargets,
    WrongSignature,
    PairHold,
    ConfirmedReceive,
    ChangedAfterCommit,
    ConflictOnly,
    BlockedBeforeCommit,
    BlockedAfterCommit,
}
fn identity(port: u16) -> PairingIdentity {
    PairingIdentity::new(
        "Synthetic host".into(),
        port,
        "synthetic-peer-token-at-least-sixteen-characters".into(),
    )
    .unwrap()
}
fn header(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        bytes.push(byte[0]);
        assert!(bytes.len() < 16384);
    }
    String::from_utf8(bytes).unwrap()
}
fn response(stream: &mut TcpStream, body: &[u8], extra: &str, length: usize) {
    let text =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n{extra}Connection: close\r\n\r\n");
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.write_all(body);
}
fn peer(fixture: &Fixture, mode: Mode) -> (PinnedLanEndpoint, PairedPeer, JoinHandle<()>) {
    let mut archive = Vec::new();
    crate::snapshot_source::archive_source(&fixture.source, &mut archive, &AtomicBool::new(false))
        .unwrap();
    let signature = legacy_content_signature(&fixture.source, &AtomicBool::new(false)).unwrap();
    if matches!(mode, Mode::BadPayload) {
        archive[0] ^= 1;
    }
    let digest = format!("{:x}", Sha256::digest(&archive));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let request = header(&mut stream);
        assert!(!request.contains("X-Marvin-Token"));
        let path = request.split_whitespace().nth(1).unwrap();
        let challenge = path
            .strip_prefix("/api/transport-proof?challenge=")
            .unwrap();
        let proof = legacy_transport_proof(&identity(port), challenge).unwrap();
        let body = serde_json::to_vec(&serde_json::json!({"proof":proof})).unwrap();
        response(&mut stream, &body, "", body.len());
        drop(stream);
        let (mut stream, _) = listener.accept().unwrap();
        let request = header(&mut stream);
        assert!(request.starts_with("GET /api/targets "));
        assert!(
            request
                .contains("X-Marvin-Token: synthetic-peer-token-at-least-sixteen-characters\r\n")
        );
        let target = serde_json::json!({"id":"custom:Öther/slot","name":if matches!(mode,Mode::PairHold) {"Retro Rewind"} else {"Synthetic"},
            "emulator":"Synthetic","kind":"DIR","exists":true,"size":23,"signature":if matches!(mode,Mode::WrongSignature) {"0".repeat(64)} else {signature},
            "path":"C:/NeverUsePeerDestination"});
        let targets = if matches!(mode, Mode::DuplicateTargets) {
            vec![target.clone(), target.clone()]
        } else {
            vec![target.clone()]
        };
        let body = serde_json::to_vec(&serde_json::json!({"ok":true,"targets":targets})).unwrap();
        response(&mut stream, &body, "", body.len());
        drop(stream);
        if matches!(mode, Mode::DuplicateTargets | Mode::ConflictOnly) {
            return;
        }
        let (mut stream, _) = listener.accept().unwrap();
        let request = header(&mut stream);
        assert!(request.starts_with("GET /api/target/custom%3A%C3%96ther%2Fslot/archive "));
        assert!(
            request
                .contains("X-Marvin-Token: synthetic-peer-token-at-least-sixteen-characters\r\n")
        );
        let extra = if matches!(mode, Mode::MissingHash) {
            String::new()
        } else {
            format!(
                "x-MaRvIn-Sha256: {}\r\n",
                if matches!(mode, Mode::WrongHash) {
                    "0".repeat(64)
                } else {
                    digest
                }
            )
        };
        response(
            &mut stream,
            &archive,
            &extra,
            archive.len()
                + if matches!(mode, Mode::Truncated) {
                    10
                } else {
                    0
                },
        );
        drop(stream);
        if matches!(
            mode,
            Mode::ConfirmedReceive
                | Mode::ChangedAfterCommit
                | Mode::BlockedBeforeCommit
                | Mode::BlockedAfterCommit
        ) {
            let count = if matches!(mode, Mode::BlockedBeforeCommit | Mode::BlockedAfterCommit) {
                1
            } else {
                2
            };
            for phase in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let request = header(&mut stream);
                assert!(request.starts_with("GET /api/targets "));
                let mut target = target.clone();
                if phase == 1 && matches!(mode, Mode::ChangedAfterCommit) {
                    target["signature"] = serde_json::json!("1".repeat(64));
                }
                let body =
                    serde_json::to_vec(&serde_json::json!({"ok":true,"targets":[target]})).unwrap();
                response(&mut stream, &body, "", body.len());
            }
        }
    });
    (
        PinnedLanEndpoint::resolve("127.0.0.1", port, Duration::from_secs(10)).unwrap(),
        PairedPeer::from_identity("127.0.0.1".into(), identity(port)),
        server,
    )
}

#[test]
fn authenticated_inventory_and_streamed_archive_are_verified_without_writing_live_saves() {
    let fixture = Fixture::new();
    let (endpoint, peer, server) = peer(&fixture, Mode::Good);
    let session = endpoint
        .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
        .unwrap();
    let targets = session.targets().unwrap();
    assert_eq!(targets.len(), 1);
    assert!(matches!(
        session.download_archive(
            &targets[0],
            &fixture.root.join("spool"),
            DownloadLimits::default(),
            &AtomicBool::new(true)
        ),
        Err(LanError::Cancelled)
    ));
    assert_eq!(
        std::fs::read_dir(fixture.root.join("spool"))
            .unwrap()
            .count(),
        0
    );
    let archive = session
        .download_archive(
            &targets[0],
            &fixture.root.join("spool"),
            DownloadLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
    assert_eq!(archive.payload().files, 2);
    assert_eq!(archive.payload().file_bytes, 23);
    assert!(archive.bytes() > 0);
    assert_eq!(
        Sha256::digest(std::fs::read(archive.path()).unwrap()).as_slice(),
        archive.sha256()
    );
    assert_eq!(
        std::fs::read(fixture.root.join("local/old.sav")).unwrap(),
        b"old progress"
    );
    #[cfg(windows)]
    assert!(std::fs::write(archive.path(), b"cannot modify a pinned verified archive").is_err());
    server.join().unwrap();
}

#[test]
fn missing_corrupt_truncated_and_invalid_archives_never_get_a_verified_receipt() {
    for mode in [
        Mode::MissingHash,
        Mode::WrongHash,
        Mode::BadPayload,
        Mode::Truncated,
    ] {
        let fixture = Fixture::new();
        let (endpoint, peer, server) = peer(&fixture, mode);
        let session = endpoint
            .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
            .unwrap();
        let target = session.targets().unwrap().remove(0);
        assert!(
            session
                .download_archive(
                    &target,
                    &fixture.root.join("spool"),
                    DownloadLimits::default(),
                    &AtomicBool::new(false)
                )
                .is_err()
        );
        assert_eq!(
            std::fs::read(fixture.root.join("local/old.sav")).unwrap(),
            b"old progress"
        );
        server.join().unwrap();
    }
    let fixture = Fixture::new();
    let (endpoint, peer, server) = peer(&fixture, Mode::DuplicateTargets);
    assert!(
        endpoint
            .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
            .unwrap()
            .targets()
            .is_err()
    );
    server.join().unwrap();
}

#[test]
fn verified_peer_receive_uses_reviewed_local_revision_retains_rollback_and_advances_only_matching_baseline()
 {
    use crate::restore::{PreparedRestore, RestoreMapping};
    use crate::{SyncAction, SyncBaselines};
    let fixture = Fixture::new();
    let (endpoint, peer, server) = peer(&fixture, Mode::Good);
    let session = endpoint
        .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
        .unwrap();
    let target = session.targets().unwrap().remove(0);
    let mut archive = session
        .download_archive(
            &target,
            &fixture.root.join("spool"),
            DownloadLimits::default(),
            &AtomicBool::new(false),
        )
        .unwrap();
    server.join().unwrap();
    let local = fixture.local();
    let before = legacy_content_signature(&local, &AtomicBool::new(false)).unwrap();
    let trusted = session.trusted_peer_key();
    let mut state = SyncBaselines::default();
    state
        .record_verified(&target.id, &trusted, &before, &before, &before, "baseline")
        .unwrap();
    assert_eq!(
        state
            .plan(
                &target.id,
                &trusted,
                Some(&before),
                target.signature.as_deref()
            )
            .unwrap(),
        SyncAction::Receive
    );
    let mapping = RestoreMapping {
        id: target.id.clone(),
        destination: local.path.clone(),
    };
    let prepared = PreparedRestore::prepare_received(
        &mut archive,
        &mapping,
        Some(&before),
        &fixture.root.join("journals"),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(
        std::fs::read(local.path.join("old.sav")).unwrap(),
        b"old progress"
    );
    let receipt = prepared.commit(&AtomicBool::new(false)).unwrap();
    let after = legacy_content_signature(&local, &AtomicBool::new(false)).unwrap();
    let source_after = legacy_content_signature(&fixture.source, &AtomicBool::new(false)).unwrap();
    assert_eq!(after, source_after);
    assert_eq!(
        std::fs::read(local.path.join("Nested/Öther.sav")).unwrap(),
        b"new nested slot"
    );
    state
        .record_verified(
            &target.id,
            &trusted,
            target.signature.as_ref().unwrap(),
            &source_after,
            &after,
            "verified",
        )
        .unwrap();
    assert_eq!(
        state
            .plan(&target.id, &trusted, Some(&after), Some(&source_after))
            .unwrap(),
        SyncAction::Identical
    );
    let nonce = receipt.journal_path.file_stem().unwrap().to_str().unwrap();
    assert_eq!(
        std::fs::read(
            fixture
                .root
                .join(format!(".saveborne-restore-{nonce}-0/original/old.sav"))
        )
        .unwrap(),
        b"old progress"
    );
}

#[test]
fn stale_local_revision_wrong_remote_signature_and_pair_hold_block_peer_receive() {
    use crate::restore::{PreparedRestore, RestoreError, RestoreMapping};
    for mode in [Mode::Good, Mode::WrongSignature, Mode::PairHold] {
        let fixture = Fixture::new();
        let (endpoint, peer, server) = peer(&fixture, mode);
        let session = endpoint
            .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
            .unwrap();
        let target = session.targets().unwrap().remove(0);
        let mut archive = session
            .download_archive(
                &target,
                &fixture.root.join("spool"),
                DownloadLimits::default(),
                &AtomicBool::new(false),
            )
            .unwrap();
        server.join().unwrap();
        let local = fixture.local();
        let before = legacy_content_signature(&local, &AtomicBool::new(false)).unwrap();
        if matches!(mode, Mode::Good) {
            std::fs::write(
                local.path.join("new-progress.sav"),
                b"progress made while downloading",
            )
            .unwrap();
        }
        let mapping = RestoreMapping {
            id: target.id.clone(),
            destination: local.path.clone(),
        };
        let result = PreparedRestore::prepare_received(
            &mut archive,
            &mapping,
            Some(&before),
            &fixture.root.join("journals"),
            &AtomicBool::new(false),
        );
        let expected = match mode {
            Mode::Good => RestoreError::DestinationChanged,
            Mode::WrongSignature => RestoreError::InvalidSnapshot,
            _ => RestoreError::PairedValidationRequired,
        };
        assert!(matches!(result,Err(error) if error==expected));
        assert_eq!(
            std::fs::read(local.path.join("old.sav")).unwrap(),
            b"old progress"
        );
        if matches!(mode, Mode::Good) {
            assert_eq!(
                std::fs::read(local.path.join("new-progress.sav")).unwrap(),
                b"progress made while downloading"
            );
        }
    }
}

#[test]
fn smart_receive_coordinates_network_verification_rollback_and_conflict_preservation() {
    use crate::sync_receive::{ReceiveFailure, ReceiveOutcome, receive_from_peer};
    use crate::{SyncAction, SyncBaselines};
    for mode in [
        Mode::ConfirmedReceive,
        Mode::ChangedAfterCommit,
        Mode::ConflictOnly,
        Mode::BlockedBeforeCommit,
        Mode::BlockedAfterCommit,
    ] {
        let fixture = Fixture::new();
        let (endpoint, peer, server) = peer(&fixture, mode);
        let session = endpoint
            .legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)
            .unwrap();
        let local = fixture.local();
        let before = legacy_content_signature(&local, &AtomicBool::new(false)).unwrap();
        let trusted = session.trusted_peer_key();
        let mut state = SyncBaselines::default();
        if !matches!(mode, Mode::ConflictOnly) {
            state
                .record_verified(
                    &local.id,
                    &trusted,
                    &before,
                    &before,
                    &before,
                    "old baseline",
                )
                .unwrap();
        }
        let mut checks = 0;
        let bindings = std::collections::BTreeMap::from([(
            local.id.clone(),
            vec!["SyntheticGame.exe".into()],
        )]);
        let mut guard = crate::InventoryProcessGuard::new(
            crate::ProcessPlatform::Windows,
            bindings,
            move || {
                checks += 1;
                let blocked = matches!(mode, Mode::BlockedBeforeCommit) && checks == 2
                    || matches!(mode, Mode::BlockedAfterCommit) && checks == 3;
                crate::ProcessSnapshot {
                    complete: true,
                    processes: if blocked {
                        vec![crate::ProcessRecord {
                            pid: 99999,
                            name: "SyntheticGame.exe".into(),
                            argv0: None,
                            zombie: false,
                        }]
                    } else {
                        vec![]
                    },
                }
            },
        );
        let result = receive_from_peer(
            &session,
            &local,
            &fixture.root.join("spool"),
            &fixture.root.join("journals"),
            &mut state,
            "2026-12-02T18:00:00Z",
            DownloadLimits::default(),
            &mut guard,
            &AtomicBool::new(false),
        );
        server.join().unwrap();
        let remote = legacy_content_signature(&fixture.source, &AtomicBool::new(false)).unwrap();
        match mode {
            Mode::ConfirmedReceive => {
                assert!(
                    matches!(result,Ok(ReceiveOutcome::Applied {signature,receipt}) if signature==remote && receipt.journal_path.is_file())
                );
                assert_eq!(
                    legacy_content_signature(&local, &AtomicBool::new(false)).unwrap(),
                    remote
                );
                assert_eq!(
                    state
                        .plan(&local.id, &trusted, Some(&before), Some(&remote))
                        .unwrap(),
                    SyncAction::Send
                );
            }
            Mode::ChangedAfterCommit => {
                assert!(
                    matches!(result,Err(error) if error.kind==ReceiveFailure::PeerChanged && error.journal_path.is_some())
                );
                assert_eq!(
                    std::fs::read(local.path.join("old.sav")).unwrap(),
                    b"old progress"
                );
                assert!(!local.path.join("Nested").exists());
                assert_eq!(
                    state
                        .plan(&local.id, &trusted, Some(&before), Some(&remote))
                        .unwrap(),
                    SyncAction::Receive
                );
            }
            Mode::BlockedBeforeCommit => {
                assert!(matches!(result,Err(error) if error.kind==ReceiveFailure::ProcessRunning));
                assert_eq!(
                    std::fs::read(local.path.join("old.sav")).unwrap(),
                    b"old progress"
                );
                assert_eq!(
                    state
                        .plan(&local.id, &trusted, Some(&before), Some(&remote))
                        .unwrap(),
                    SyncAction::Receive
                );
            }
            Mode::BlockedAfterCommit => {
                assert!(
                    matches!(result,Err(error) if error.kind==ReceiveFailure::RecoveryRequired && error.journal_path.is_some())
                );
                assert_eq!(
                    legacy_content_signature(&local, &AtomicBool::new(false)).unwrap(),
                    remote
                );
                assert_eq!(
                    state
                        .plan(&local.id, &trusted, Some(&before), Some(&remote))
                        .unwrap(),
                    SyncAction::Receive
                );
            }
            _ => {
                assert!(matches!(result, Ok(ReceiveOutcome::Conflict)));
                assert_eq!(
                    std::fs::read_dir(fixture.root.join("spool"))
                        .unwrap()
                        .count(),
                    0
                );
                assert_eq!(
                    std::fs::read(local.path.join("old.sav")).unwrap(),
                    b"old progress"
                );
            }
        }
    }
}
