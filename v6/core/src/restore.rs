//! Experimental restore backend. Not connected to native UI or C ABI.
//! Stages every selected target before the first live rename. An immutable,
//! synced intent journal precedes changes; old saves are retained indefinitely.
use crate::preview::SnapshotSession;
use crate::restore_fs::{
    create_directory, fingerprint, move_exclusive, overlaps, validate, write_exclusive,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreError {
    Io,
    InvalidSnapshot,
    InvalidSelection,
    UnsafeDestination,
    DestinationChanged,
    Cancelled,
    RecoveryRequired,
    RecoveryConflict,
    InvalidJournal,
    PairedValidationRequired,
    WritersNotClosed,
    #[cfg(not(any(windows, target_os = "linux")))]
    UnsupportedPlatform,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct RestoreMapping {
    pub id: String,
    pub destination: PathBuf,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    mapping: RestoreMapping,
    kind: String,
    before: Option<String>,
    after: String,
}

#[derive(Serialize, Deserialize)]
struct Journal {
    schema: u32,
    nonce: String,
    entries: Vec<Entry>,
}

impl Journal {
    fn workspace(&self, index: usize) -> PathBuf {
        self.entries[index]
            .mapping
            .destination
            .parent()
            .unwrap()
            .join(format!(".saveborne-restore-{}-{index}", self.nonce))
    }
}

pub struct PreparedRestore {
    journal: Journal,
    journal_path: PathBuf,
}
pub struct RestoreReceipt {
    pub journal_path: PathBuf,
}

fn cancelled(cancel: &AtomicBool) -> Result<(), RestoreError> {
    if cancel.load(Ordering::Relaxed) {
        Err(RestoreError::Cancelled)
    } else {
        Ok(())
    }
}

fn validate_mappings(mappings: &[RestoreMapping]) -> Result<(), RestoreError> {
    if mappings.is_empty() || mappings.len() > 1000 {
        return Err(RestoreError::InvalidSelection);
    }
    let mut ids = HashSet::new();
    for (index, mapping) in mappings.iter().enumerate() {
        validate(&mapping.destination)?;
        if mapping.id.is_empty()
            || !ids.insert(&mapping.id)
            || mappings[..index]
                .iter()
                .any(|other| overlaps(&mapping.destination, &other.destination))
        {
            return Err(RestoreError::InvalidSelection);
        }
        let parent = mapping
            .destination
            .parent()
            .ok_or(RestoreError::UnsafeDestination)?;
        if !fs::metadata(parent).is_ok_and(|m| m.is_dir()) {
            return Err(RestoreError::UnsafeDestination);
        }
    }
    Ok(())
}

impl PreparedRestore {
    pub fn journal_path(&self) -> &Path {
        &self.journal_path
    }
    /// Stage an independently verified V5 peer download. This remains behind
    /// the experimental restore gate and requires the exact reviewed local hash.
    pub fn prepare_received(
        archive: &mut crate::VerifiedArchive,
        mapping: &RestoreMapping,
        expected_local: Option<&str>,
        journal_directory: &Path,
        cancel: &AtomicBool,
    ) -> Result<Self, RestoreError> {
        cancelled(cancel)?;
        validate_mappings(std::slice::from_ref(mapping))?;
        validate(journal_directory)?;
        if mapping.id != archive.target().id
            || !fs::metadata(journal_directory).is_ok_and(|m| m.is_dir())
            || overlaps(&mapping.destination, archive.path())
            || overlaps(&mapping.destination, journal_directory)
        {
            return Err(RestoreError::InvalidSelection);
        }
        let target = archive.target().clone();
        if archive.payload().requires_paired_restore {
            return Err(RestoreError::PairedValidationRequired);
        }
        let before = fingerprint(&mapping.destination, &target.kind)?;
        let source = crate::BackupSource {
            id: mapping.id.clone(),
            name: target.name.clone(),
            emulator: target.emulator.clone(),
            kind: target.kind.clone(),
            path: mapping.destination.clone(),
            enabled: true,
            rating_companion: None,
            paired_store: None,
        };
        let local = if before.is_some() {
            Some(
                crate::legacy_content_signature(&source, cancel)
                    .map_err(|_| RestoreError::DestinationChanged)?,
            )
        } else {
            None
        };
        if local.as_deref() != expected_local {
            return Err(RestoreError::DestinationChanged);
        }
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| RestoreError::Io)?;
        let nonce = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let mut journal = Journal {
            schema: 1,
            nonce,
            entries: vec![Entry {
                mapping: mapping.clone(),
                kind: target.kind.clone(),
                before,
                after: String::new(),
            }],
        };
        let workspace = journal.workspace(0);
        create_directory(&workspace)?;
        let stage = workspace.join("staged");
        archive
            .stage_into(&stage)
            .map_err(|_| RestoreError::InvalidSnapshot)?;
        let staged_source = crate::BackupSource {
            path: stage.clone(),
            ..source
        };
        let entries = crate::snapshot_source::source_entries(&staged_source, cancel)
            .map_err(|_| RestoreError::InvalidSnapshot)?;
        let context = format!("{} {} {}", target.id, target.name, target.title_id).to_lowercase();
        if context.contains("retrorewind")
            || context.contains("retro rewind")
            || context.contains("mario kart wii")
            || context.contains("524d43")
            || target.title_id.to_ascii_uppercase().starts_with("RMC")
            || entries.iter().any(|e| {
                e.path
                    .file_name()
                    .and_then(|v| v.to_str())
                    .is_some_and(|v| {
                        v.eq_ignore_ascii_case("rksys.dat")
                            || v.eq_ignore_ascii_case("RRRating.pul")
                    })
            })
        {
            return Err(RestoreError::PairedValidationRequired);
        }
        let signature = crate::legacy_content_signature(&staged_source, cancel)
            .map_err(|_| RestoreError::InvalidSnapshot)?;
        if target.signature.as_deref() != Some(signature.as_str()) {
            return Err(RestoreError::InvalidSnapshot);
        }
        if fingerprint(&mapping.destination, &target.kind)? != journal.entries[0].before {
            return Err(RestoreError::DestinationChanged);
        }
        journal.entries[0].after =
            fingerprint(&stage, &target.kind)?.ok_or(RestoreError::InvalidSnapshot)?;
        cancelled(cancel)?;
        let journal_path = journal_directory.join(format!("{}.json", journal.nonce));
        write_exclusive(
            &journal_path,
            &serde_json::to_vec(&journal).map_err(|_| RestoreError::InvalidJournal)?,
        )?;
        Ok(Self {
            journal,
            journal_path,
        })
    }

    /// Callers must supply explicitly approved mappings and ensure emulators are
    /// stopped. This experimental API does not claim production race protection.
    pub fn prepare(
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
        mappings: &[RestoreMapping],
        journal_directory: &Path,
        cancel: &AtomicBool,
    ) -> Result<Self, RestoreError> {
        cancelled(cancel)?;
        validate_mappings(mappings)?;
        validate(journal_directory)?;
        if !fs::metadata(journal_directory).is_ok_and(|m| m.is_dir()) {
            return Err(RestoreError::UnsafeDestination);
        }
        if mappings.iter().any(|m| {
            [encrypted, checksum, journal_directory]
                .iter()
                .any(|path| overlaps(&m.destination, path))
        }) {
            return Err(RestoreError::UnsafeDestination);
        }
        let mut session = SnapshotSession::for_restore(encrypted, checksum, key)
            .map_err(|_| RestoreError::InvalidSnapshot)?;
        // A complete WiiCompiled save/NAND capture carries the profile/Mii
        // stores together. File-only legacy pairs still require compatibility
        // preflight. Never authorize half of either group or merge its contents.
        let mut complete_stores=std::collections::BTreeSet::new();
        for group in &session.preview.required_groups {
            if group.targets.iter().any(|id|mappings.iter().any(|m|&m.id==id)) {
                if group.kind!="wiicompiled-stores-v1" || !group.targets.iter().all(|id|mappings.iter().any(|m|&m.id==id)) {
                    return Err(RestoreError::PairedValidationRequired);
                }
                complete_stores.extend(group.targets.iter().cloned());
            }
        }
        let mut random = [0; 16];
        getrandom::getrandom(&mut random).map_err(|_| RestoreError::Io)?;
        let nonce: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let mut journal = Journal {
            schema: 1,
            nonce,
            entries: Vec::new(),
        };
        for mapping in mappings {
            let target = session
                .preview
                .targets
                .iter()
                .find(|t| t.id == mapping.id)
                .filter(|t| matches!(t.kind.as_str(), "FILE" | "DIR"))
                .ok_or(RestoreError::InvalidSelection)?;
            journal.entries.push(Entry {
                mapping: mapping.clone(),
                kind: target.kind.clone(),
                before: fingerprint(&mapping.destination, &target.kind)?,
                after: String::new(),
            });
        }
        for index in 0..journal.entries.len() {
            cancelled(cancel)?;
            let workspace = journal.workspace(index);
            create_directory(&workspace)?;
            let stage = workspace.join("staged");
            let payload = session
                .stage_target(&journal.entries[index].mapping.id, &stage)
                .map_err(|_| RestoreError::InvalidSnapshot)?;
            if payload.requires_paired_restore && !complete_stores.contains(&journal.entries[index].mapping.id) {
                return Err(RestoreError::PairedValidationRequired);
            }
            journal.entries[index].after = fingerprint(&stage, &journal.entries[index].kind)?
                .ok_or(RestoreError::InvalidSnapshot)?;
        }
        cancelled(cancel)?;
        let journal_path = journal_directory.join(format!("{}.json", journal.nonce));
        let bytes = serde_json::to_vec(&journal).map_err(|_| RestoreError::InvalidJournal)?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err(RestoreError::InvalidJournal);
        }
        write_exclusive(&journal_path, &bytes)?;
        Ok(Self {
            journal,
            journal_path,
        })
    }

    /// All originals are retained at workspace/original. On a handled failure,
    /// roll back the entire batch. On interruption, explicitly recover the journal.
    pub fn commit(self, cancel: &AtomicBool) -> Result<RestoreReceipt, RestoreError> {
        self.commit_with_hook(cancel, || Ok(()))
    }

    pub(crate) fn commit_with_hook(
        self,
        cancel: &AtomicBool,
        after_move: impl FnMut() -> Result<(), RestoreError>,
    ) -> Result<RestoreReceipt, RestoreError> {
        if let Err(error) = self.commit_steps(cancel, after_move) {
            // A game starting mid-transaction is not permission to move its
            // directories again. Hold the journal/originals for guarded recovery.
            if error==RestoreError::WritersNotClosed{return Err(RestoreError::RecoveryRequired)}
            return match rollback(&self.journal) {
                Ok(()) => Err(error),
                Err(_) => Err(RestoreError::RecoveryRequired),
            };
        }
        Ok(RestoreReceipt {
            journal_path: self.journal_path,
        })
    }

    fn commit_steps(
        &self,
        cancel: &AtomicBool,
        mut after_move: impl FnMut() -> Result<(), RestoreError>,
    ) -> Result<(), RestoreError> {
        cancelled(cancel)?;
        // Check the whole batch before the first change, then each target again
        // immediately before its swap. Source edits after preparation abort.
        for (index, entry) in self.journal.entries.iter().enumerate() {
            if fingerprint(&entry.mapping.destination, &entry.kind)? != entry.before
                || fingerprint(&self.journal.workspace(index).join("staged"), &entry.kind)?
                    != Some(entry.after.clone())
            {
                return Err(RestoreError::DestinationChanged);
            }
        }
        for (index, entry) in self.journal.entries.iter().enumerate() {
            cancelled(cancel)?;
            let workspace = self.journal.workspace(index);
            if fingerprint(&entry.mapping.destination, &entry.kind)? != entry.before {
                return Err(RestoreError::DestinationChanged);
            }
            if entry.before.is_some() {
                move_exclusive(&entry.mapping.destination, &workspace.join("original"))?;
                after_move()?;
                if fingerprint(&workspace.join("original"), &entry.kind)? != entry.before {
                    return Err(RestoreError::DestinationChanged);
                }
            }
            move_exclusive(&workspace.join("staged"), &entry.mapping.destination)?;
            after_move()?;
            if fingerprint(&entry.mapping.destination, &entry.kind)? != Some(entry.after.clone()) {
                return Err(RestoreError::DestinationChanged);
            }
        }
        for entry in &self.journal.entries {
            if fingerprint(&entry.mapping.destination,&entry.kind)?!=Some(entry.after.clone()){return Err(RestoreError::DestinationChanged)}
        }
        after_move()?;
        write_exclusive(
            &self.journal_path.with_extension("committed"),
            b"Saveborne restore committed\n",
        )
    }
}

fn rollback(journal: &Journal) -> Result<(), RestoreError> {
    // Never delete/overwrite installed bytes. Known restored payloads move into
    // the retained workspace; unexpected edits cause a recoverable conflict.
    // Validate the entire batch before moving anything. Otherwise an edit in
    // the NAND could hold that store while reverting only its paired save tree.
    for (index,entry) in journal.entries.iter().enumerate() {
        let workspace=journal.workspace(index);validate(&workspace)?;
        let original=fingerprint(&workspace.join("original"),&entry.kind)?;
        let current=fingerprint(&entry.mapping.destination,&entry.kind)?;
        if original.is_some() {
            if original!=entry.before || current.as_ref().is_some_and(|value|value!=&entry.after){return Err(RestoreError::RecoveryConflict)}
        }else if current!=entry.before
            && fingerprint(&workspace.join("staged"),&entry.kind)?.is_none()
            && !(entry.before.is_none() && current==Some(entry.after.clone())) {
            return Err(RestoreError::RecoveryConflict);
        }
    }
    let mut conflict = false;
    for (index, entry) in journal.entries.iter().enumerate().rev() {
        let recover = || -> Result<(), RestoreError> {
            let workspace = journal.workspace(index);
            validate(&workspace)?;
            let original = workspace.join("original");
            let displaced = workspace.join("rolled-back");
            let before = fingerprint(&original, &entry.kind)?;
            let current = fingerprint(&entry.mapping.destination, &entry.kind)?;
            if before.is_none() {
                if current == entry.before {
                    return Ok(());
                }
                // Still-staged entries were never installed. Preserve edits to
                // their live destinations, including edits causing an abort.
                if fingerprint(&workspace.join("staged"), &entry.kind)?.is_some() {
                    return Ok(());
                }
                // New destination, installed successfully before interruption.
                if entry.before.is_none()
                    && current == Some(entry.after.clone())
                    && fingerprint(&workspace.join("staged"), &entry.kind)?.is_none()
                {
                    return move_exclusive(&entry.mapping.destination, &displaced);
                }
                return Err(RestoreError::RecoveryConflict);
            }
            if before != entry.before {
                return Err(RestoreError::RecoveryConflict);
            }
            if let Some(current) = current {
                if current != entry.after {
                    return Err(RestoreError::RecoveryConflict);
                }
                move_exclusive(&entry.mapping.destination, &displaced)?;
            }
            move_exclusive(&original, &entry.mapping.destination)
        };
        if recover().is_err() {
            conflict = true;
        }
    }
    if conflict {
        Err(RestoreError::RecoveryConflict)
    } else {
        Ok(())
    }
}

/// A journal is not authorization. The caller must independently approve the
/// exact mapping list; do not recover arbitrary journals found on disk.
pub fn recover_restore(
    journal_path: &Path,
    approved: &[RestoreMapping],
) -> Result<(), RestoreError> {
    validate_mappings(approved)?;
    validate(journal_path)?;
    let mut bytes = Vec::new();
    File::open(journal_path)
        .map_err(|_| RestoreError::Io)?
        .take(2 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| RestoreError::Io)?;
    if bytes.len() > 2 * 1024 * 1024 {
        return Err(RestoreError::InvalidJournal);
    }
    let journal: Journal =
        serde_json::from_slice(&bytes).map_err(|_| RestoreError::InvalidJournal)?;
    if journal.schema != 1
        || journal.nonce.len() != 32
        || !journal.nonce.bytes().all(|b| b.is_ascii_hexdigit())
        || journal_path.file_stem().and_then(|v| v.to_str()) != Some(journal.nonce.as_str())
        || journal.entries.len() != approved.len()
        || journal.entries.iter().zip(approved).any(|(e, a)| {
            &e.mapping != a
                || !matches!(e.kind.as_str(), "FILE" | "DIR")
                || e.after.len() != 64
                || !e.after.bytes().all(|b| b.is_ascii_hexdigit())
                || e.before
                    .as_ref()
                    .is_some_and(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
        })
    {
        return Err(RestoreError::InvalidJournal);
    }
    rollback(&journal)
}

#[cfg(test)]
mod tests;
