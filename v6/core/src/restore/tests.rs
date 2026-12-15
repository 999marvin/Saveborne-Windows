use super::*;
use crate::{BackupSource, SnapshotMetadata, create_local_snapshot};
use std::time::{SystemTime, UNIX_EPOCH};

struct Fixture {
    root: PathBuf,
    encrypted: PathBuf,
    checksum: PathBuf,
    mappings: Vec<RestoreMapping>,
}
const KEY: [u8; 64] = [b'2'; 64];
fn cancel() -> AtomicBool {
    AtomicBool::new(false)
}
impl Fixture {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-restore-{}-{unique}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for path in [
            "source/folder/Öther",
            "source/folder/empty",
            "live/folder",
            "journals",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        fs::write(root.join("source/file.sav"), b"new file bytes").unwrap();
        fs::write(
            root.join("source/folder/Öther/slot.sav"),
            b"new folder bytes",
        )
        .unwrap();
        fs::write(root.join("live/file.sav"), b"old file bytes").unwrap();
        fs::write(root.join("live/folder/old.sav"), b"old folder bytes").unwrap();
        let sources: Vec<BackupSource> = [
            ("custom:file", "file.sav", "FILE"),
            ("custom:folder", "folder", "DIR"),
        ]
        .into_iter()
        .map(|(id, name, kind)| BackupSource {
            id: id.into(),
            name: name.into(),
            emulator: "Synthetic".into(),
            kind: kind.into(),
            path: root.join("source").join(name),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        })
        .collect();
        let snapshot = create_local_snapshot(
            &root.join("store"),
            &sources,
            SnapshotMetadata {
                created_at: "2026-12-02T18:00:00Z".into(),
                device: "Synthetic PC".into(),
                app_version: "test".into(),
            },
            &KEY,
            &cancel(),
        )
        .unwrap();
        let directory = root.join("store/snapshots").join(snapshot.id);
        Self {
            encrypted: directory.join("snapshot.enc"),
            checksum: directory.join("snapshot.enc.sha256"),
            mappings: sources
                .iter()
                .map(|s| RestoreMapping {
                    id: s.id.clone(),
                    destination: root.join("live").join(s.path.file_name().unwrap()),
                })
                .collect(),
            root,
        }
    }
    fn prepare(&self) -> PreparedRestore {
        PreparedRestore::prepare(
            &self.encrypted,
            &self.checksum,
            &KEY,
            &self.mappings,
            &self.root.join("journals"),
            &cancel(),
        )
        .unwrap()
    }
    fn assert_originals(&self) {
        assert_eq!(
            fs::read(self.root.join("live/file.sav")).unwrap(),
            b"old file bytes"
        );
        assert_eq!(
            fs::read(self.root.join("live/folder/old.sav")).unwrap(),
            b"old folder bytes"
        );
        assert!(!self.root.join("live/folder/Öther").exists());
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let expected = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.root.file_name().unwrap());
        assert_eq!(fs::canonicalize(&self.root).unwrap(), expected);
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn encrypted_snapshot_restores_file_directory_and_keeps_originals_for_repeatable_rollback() {
    let fixture = Fixture::new();
    let encrypted_before = fs::read(&fixture.encrypted).unwrap();
    let prepared = fixture.prepare();
    fixture.assert_originals(); // Preparing changes no live bytes.
    let original_file = prepared.journal.workspace(0).join("original");
    let original_folder = prepared.journal.workspace(1).join("original");
    let receipt = prepared.commit(&cancel()).unwrap();
    assert_eq!(
        fs::read(fixture.root.join("live/file.sav")).unwrap(),
        b"new file bytes"
    );
    assert_eq!(
        fs::read(fixture.root.join("live/folder/Öther/slot.sav")).unwrap(),
        b"new folder bytes"
    );
    assert!(fixture.root.join("live/folder/empty").is_dir());
    assert_eq!(fs::read(original_file).unwrap(), b"old file bytes");
    assert_eq!(
        fs::read(original_folder.join("old.sav")).unwrap(),
        b"old folder bytes"
    );
    recover_restore(&receipt.journal_path, &fixture.mappings).unwrap();
    recover_restore(&receipt.journal_path, &fixture.mappings).unwrap();
    fixture.assert_originals();
    assert_eq!(fs::read(&fixture.encrypted).unwrap(), encrypted_before);
    assert_eq!(
        fs::read(fixture.root.join("source/file.sav")).unwrap(),
        b"new file bytes"
    );
}

#[test]
fn interruption_at_every_swap_boundary_recovers_from_persisted_journal() {
    for boundary in 1..=4 {
        let fixture = Fixture::new();
        let prepared = fixture.prepare();
        let journal_path = prepared.journal_path.clone();
        let mut moves = 0;
        assert_eq!(
            prepared.commit_steps(&cancel(), || {
                moves += 1;
                if moves == boundary {
                    Err(RestoreError::Io)
                } else {
                    Ok(())
                }
            }),
            Err(RestoreError::Io)
        );
        drop(prepared); // Simulate process loss; use no in-memory state.
        recover_restore(&journal_path, &fixture.mappings).unwrap();
        recover_restore(&journal_path, &fixture.mappings).unwrap();
        fixture.assert_originals();
    }
}

#[test]
fn handled_failure_rolls_back_whole_batch_and_preserves_a_new_destination() {
    for boundary in 1..=3 {
        let fixture = Fixture::new();
        fs::remove_file(fixture.root.join("live/file.sav")).unwrap(); // Synthetic fixture only.
        let prepared = fixture.prepare();
        let mut moves = 0;
        assert!(matches!(
            prepared.commit_with_hook(&cancel(), || {
                moves += 1;
                if moves == boundary {
                    Err(RestoreError::Io)
                } else {
                    Ok(())
                }
            }),
            Err(RestoreError::Io)
        ));
        assert!(!fixture.root.join("live/file.sav").exists());
        assert_eq!(
            fs::read(fixture.root.join("live/folder/old.sav")).unwrap(),
            b"old folder bytes"
        );
    }
}

#[test]
fn cancellation_edits_overlap_wrong_key_and_unauthorized_journals_do_not_overwrite_data() {
    let fixture = Fixture::new();
    let bad_key = [b'3'; 64];
    assert!(matches!(
        PreparedRestore::prepare(
            &fixture.encrypted,
            &fixture.checksum,
            &bad_key,
            &fixture.mappings,
            &fixture.root.join("journals"),
            &cancel()
        ),
        Err(RestoreError::InvalidSnapshot)
    ));
    assert_eq!(
        fs::read_dir(fixture.root.join("journals")).unwrap().count(),
        0
    );
    let prepared = fixture.prepare();
    assert!(matches!(
        prepared.commit(&AtomicBool::new(true)),
        Err(RestoreError::Cancelled)
    ));
    fixture.assert_originals();
    let prepared = fixture.prepare();
    fs::write(
        fixture.root.join("live/file.sav"),
        b"edited while preparing",
    )
    .unwrap();
    assert!(matches!(
        prepared.commit(&cancel()),
        Err(RestoreError::DestinationChanged)
    ));
    assert_eq!(
        fs::read(fixture.root.join("live/file.sav")).unwrap(),
        b"edited while preparing"
    );
    let mut overlap = fixture.mappings.clone();
    overlap[0].destination = overlap[1].destination.join("slot.sav");
    assert!(matches!(
        PreparedRestore::prepare(
            &fixture.encrypted,
            &fixture.checksum,
            &KEY,
            &overlap,
            &fixture.root.join("journals"),
            &cancel()
        ),
        Err(RestoreError::InvalidSelection)
    ));
    let receipt = fixture.prepare().commit(&cancel()).unwrap();
    let mut unauthorized = fixture.mappings.clone();
    unauthorized[0].destination = fixture.root.join("other.sav");
    assert_eq!(
        recover_restore(&receipt.journal_path, &unauthorized),
        Err(RestoreError::InvalidJournal)
    );
    fs::write(
        fixture.root.join("live/file.sav"),
        b"new progress after restore",
    )
    .unwrap();
    assert_eq!(
        recover_restore(&receipt.journal_path, &fixture.mappings),
        Err(RestoreError::RecoveryConflict)
    );
    assert_eq!(
        fs::read(fixture.root.join("live/file.sav")).unwrap(),
        b"new progress after restore"
    );
    // A conflict holds the entire batch, preserving paired-store consistency.
    // Keep both installed stores and both retained originals unchanged.
    assert_eq!(
        fs::read(fixture.root.join("live/folder/Öther/slot.sav")).unwrap(),
        b"new folder bytes"
    );
    assert!(fixture.root.join("live/folder/empty").is_dir());
    assert!(!fixture.root.join("live/folder/old.sav").exists());
    let journal: Journal = serde_json::from_slice(&fs::read(&receipt.journal_path).unwrap()).unwrap();
    assert_eq!(
        fs::read(journal.workspace(0).join("original")).unwrap(),
        b"edited while preparing"
    );
    assert_eq!(
        fs::read(journal.workspace(1).join("original/old.sav")).unwrap(),
        b"old folder bytes"
    );
}

#[test]
fn exclusive_moves_never_replace_existing_files_or_folders() {
    let fixture = Fixture::new();
    assert!(
        move_exclusive(
            &fixture.root.join("source/file.sav"),
            &fixture.root.join("live/file.sav")
        )
        .is_err()
    );
    assert!(
        move_exclusive(
            &fixture.root.join("source/folder"),
            &fixture.root.join("live/folder")
        )
        .is_err()
    );
    fixture.assert_originals();
}

#[test]
fn raw_rating_groups_cannot_bypass_required_compatibility_preflight() {
    let fixture = Fixture::new();
    let profile = fixture.root.join("source/rksys.dat");
    let rating = fixture.root.join("source/RRRating.pul");
    fs::write(&profile, b"synthetic profile").unwrap();
    fs::write(&rating, b"synthetic rating").unwrap();
    let snapshot = create_local_snapshot(
        &fixture.root.join("paired-store"),
        &[BackupSource {
            id: "dolphin:retrorewind".into(),
            name: "Synthetic pair".into(),
            emulator: "Dolphin".into(),
            kind: "FILE".into(),
            path: profile,
            enabled: true,
            rating_companion: Some(rating),
            paired_store: None,
        }],
        SnapshotMetadata {
            created_at: "2026-12-02T18:00:00Z".into(),
            device: "test".into(),
            app_version: "test".into(),
        },
        &KEY,
        &cancel(),
    )
    .unwrap();
    let directory = fixture
        .root
        .join("paired-store/snapshots")
        .join(snapshot.id);
    let main = RestoreMapping {
        id: "dolphin:retrorewind".into(),
        destination: fixture.root.join("live/rksys.dat"),
    };
    let companion = RestoreMapping {
        id: "saveborne-companion:dolphin:retrorewind:rrrating".into(),
        destination: fixture.root.join("live/RRRating.pul"),
    };
    for selected in [
        vec![main.clone()],
        vec![companion.clone()],
        vec![main, companion],
    ] {
        assert!(matches!(
            PreparedRestore::prepare(
                &directory.join("snapshot.enc"),
                &directory.join("snapshot.enc.sha256"),
                &KEY,
                &selected,
                &fixture.root.join("journals"),
                &cancel()
            ),
            Err(RestoreError::PairedValidationRequired)
        ));
    }
    fixture.assert_originals();
}

#[cfg(windows)]
#[test]
fn junction_destination_is_rejected_without_changing_redirected_save() {
    let fixture = Fixture::new();
    let outside = fixture.root.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file.sav"), b"outside remains untouched").unwrap();
    let junction = fixture.root.join("redirect");
    let status = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(&junction)
        .arg(&outside)
        .output()
        .unwrap();
    assert!(status.status.success());
    let mut mappings = fixture.mappings.clone();
    mappings[0].destination = junction.join("file.sav");
    let result = PreparedRestore::prepare(
        &fixture.encrypted,
        &fixture.checksum,
        &KEY,
        &mappings,
        &fixture.root.join("journals"),
        &cancel(),
    );
    fs::remove_dir(&junction).unwrap(); // Unlink only this synthetic junction.
    assert!(matches!(result, Err(RestoreError::UnsafeDestination)));
    assert_eq!(
        fs::read(outside.join("file.sav")).unwrap(),
        b"outside remains untouched"
    );
    fixture.assert_originals();
}

#[test]
fn generic_file_target_cannot_hide_a_paired_payload_by_renaming_its_destination() {
    let fixture = Fixture::new();
    let source = fixture.root.join("source/rksys.dat");
    fs::write(&source, b"synthetic paired profile").unwrap();
    let snapshot = create_local_snapshot(
        &fixture.root.join("generic-store"),
        &[BackupSource {
            id: "custom:generic".into(),
            name: "Generic name".into(),
            emulator: "Custom".into(),
            kind: "FILE".into(),
            path: source,
            enabled: true,
            rating_companion: None,
            paired_store: None,
        }],
        SnapshotMetadata {
            created_at: "2026-12-02T18:00:00Z".into(),
            device: "test".into(),
            app_version: "test".into(),
        },
        &KEY,
        &cancel(),
    )
    .unwrap();
    let directory = fixture
        .root
        .join("generic-store/snapshots")
        .join(snapshot.id);
    let mappings = [RestoreMapping {
        id: "custom:generic".into(),
        destination: fixture.root.join("live/renamed.sav"),
    }];
    assert!(matches!(
        PreparedRestore::prepare(
            &directory.join("snapshot.enc"),
            &directory.join("snapshot.enc.sha256"),
            &KEY,
            &mappings,
            &fixture.root.join("journals"),
            &cancel()
        ),
        Err(RestoreError::PairedValidationRequired)
    ));
    assert!(!mappings[0].destination.exists());
    fixture.assert_originals();
}
