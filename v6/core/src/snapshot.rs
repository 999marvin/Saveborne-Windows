//! Exclusive, encrypted local snapshots. No save destination is ever opened for writing.
use crate::discovery_fs::{checked_local_path, checked_metadata, is_redirect};
use crate::snapshot_source::{archive_source, store_outside_sources, verify_source};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    Io,
    InvalidSource,
    UnsafePath,
    InvalidRecoveryKey,
    SourceChanged,
    SizeLimit,
    RandomUnavailable,
    Verification,
    Cancelled,
    PairedSaveRequired,
    InvalidMetadata,
    ProcessRunning,
    ProcessInspectionIncomplete,
    ProcessBindingRequired,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct BackupSource {
    pub id: String,
    pub name: String,
    pub emulator: String,
    pub kind: String,
    pub path: PathBuf,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub rating_companion: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired_store: Option<PathBuf>,
}
fn enabled() -> bool {
    true
}
pub(crate) fn snapshot_id_valid(id: &str) -> bool {
    let hex = |text: &str| text.len() == 32 && text.bytes().all(|c| c.is_ascii_hexdigit());
    hex(id)
        || id.split_once('-').is_some_and(|(stamp, nonce)| {
            !stamp.is_empty()
                && stamp.len() <= 20
                && stamp.bytes().all(|c| c.is_ascii_digit())
                && hex(nonce)
        })
}

pub struct SnapshotMetadata {
    pub created_at: String,
    pub device: String,
    pub app_version: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SnapshotTarget {
    pub id: String,
    pub name: String,
    pub emulator: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub content_signature: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct LocalSnapshot {
    pub schema: u32,
    pub id: String,
    pub created_unix: u64,
    pub created_at: String,
    pub device: String,
    pub app_version: String,
    pub encrypted_bytes: u64,
    pub sha256: String,
    pub targets: Vec<SnapshotTarget>,
    pub skipped_targets: usize,
    #[serde(default = "schema_one")]
    pub format_schema: u32,
    #[serde(default)]
    pub required_groups: Vec<SnapshotGroup>,
}

fn schema_one() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotGroup {
    pub kind: String,
    pub targets: Vec<String>,
}

#[derive(Default)]
pub struct SnapshotHistory {
    pub snapshots: Vec<LocalSnapshot>,
    pub incomplete: usize,
    pub invalid: usize,
}

#[derive(Serialize)]
struct ManifestTarget<'a> {
    id: &'a str,
    name: &'a str,
    emulator: &'a str,
    kind: &'a str,
    archive: String,
    archive_sha256: String,
    content_signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_modified_unix: Option<u64>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn create_file(path: &Path) -> Result<File, BackupError> {
    checked_local_path(path).map_err(|_| BackupError::UnsafePath)?;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x00200000);
    }
    options.open(path).map_err(|_| BackupError::Io)
}

pub(crate) fn private_directory(path: &Path, recursive: bool) -> Result<(), BackupError> {
    checked_local_path(path).map_err(|_| BackupError::UnsafePath)?;
    let mut builder = fs::DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(|_| BackupError::Io)?;
    checked_local_path(path).map_err(|_| BackupError::UnsafePath)
}

fn hash_file(path: &Path) -> Result<[u8; 32], BackupError> {
    let mut input = File::open(path).map_err(|_| BackupError::Io)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let read = input.read(&mut buffer).map_err(|_| BackupError::Io)?;
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    Ok(hash.finalize().into())
}

fn zip_entry<W: Write>(
    zip: &mut rawzip::ZipArchiveWriter<W>,
    name: &str,
    mut input: impl Read,
) -> Result<(), BackupError> {
    let (mut entry, config) = zip.new_file(name).start().map_err(|_| BackupError::Io)?;
    let mut writer = config.wrap(&mut entry);
    std::io::copy(&mut input, &mut writer).map_err(|_| BackupError::Io)?;
    let (_, descriptor) = writer.finish().map_err(|_| BackupError::Io)?;
    entry.finish(descriptor).map_err(|_| BackupError::Io)?;
    Ok(())
}

struct TemporaryFiles {
    root: PathBuf,
    paths: Vec<PathBuf>,
}
impl TemporaryFiles {
    fn create(&mut self, name: &str) -> Result<(PathBuf, File), BackupError> {
        let path = self.root.join(name);
        let file = create_file(&path)?;
        self.paths.push(path.clone());
        Ok((path, file))
    }
}
impl Drop for TemporaryFiles {
    fn drop(&mut self) {
        // Only individually created staging files are removed. A failed job's
        // encrypted artifacts remain incomplete; no recursive cleanup touches saves.
        for path in &self.paths {
            if path.parent() == Some(self.root.as_path()) && checked_local_path(path).is_ok() {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// Create a new immutable local snapshot. Recovery keys are supplied by the
/// caller, never generated, persisted, logged or rotated by this operation.
/// Low-level capture primitive. Operation clients should use the guarded API.
/// Normal-user write UI remains gated until remaining filesystem integration.
pub fn create_local_snapshot(
    store: &Path,
    sources: &[BackupSource],
    metadata: SnapshotMetadata,
    recovery_key: &[u8],
    cancel: &AtomicBool,
) -> Result<LocalSnapshot, BackupError> {
    create_snapshot_impl(store, sources, metadata, recovery_key, None, cancel, None)
}
pub fn create_guarded_local_snapshot(
    store: &Path,
    sources: &[BackupSource],
    metadata: SnapshotMetadata,
    recovery_key: &[u8],
    processes: &mut dyn crate::OperationProcessGuard,
    cancel: &AtomicBool,
) -> Result<LocalSnapshot, BackupError> {
    create_snapshot_impl(
        store,
        sources,
        metadata,
        recovery_key,
        Some(processes),
        cancel,
        None,
    )
}
fn process_checkpoint(
    guard: &mut Option<&mut dyn crate::OperationProcessGuard>,
    sources: &[BackupSource],
) -> Result<(), BackupError> {
    if let Some(guard) = guard {
        guard
            .ensure_closed_batch(sources)
            .map_err(|error| match error {
                crate::ProcessBlock::Running { .. } => BackupError::ProcessRunning,
                crate::ProcessBlock::BindingRequired => BackupError::ProcessBindingRequired,
                _ => BackupError::ProcessInspectionIncomplete,
            })?;
    }
    Ok(())
}
pub(crate) fn create_snapshot_impl(
    store: &Path,
    sources: &[BackupSource],
    metadata: SnapshotMetadata,
    recovery_key: &[u8],
    mut guard: Option<&mut dyn crate::OperationProcessGuard>,
    cancel: &AtomicBool,
    previous: Option<&str>,
) -> Result<LocalSnapshot, BackupError> {
    crate::normalize_key(recovery_key).map_err(|_| BackupError::InvalidRecoveryKey)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(BackupError::Cancelled);
    }
    if sources.is_empty()
        || sources.len() > 5000
        || metadata.created_at.is_empty()
        || metadata.created_at.len() > 80
        || metadata.device.len() > 512
        || metadata.app_version.len() > 80
    {
        return Err(BackupError::InvalidMetadata);
    }
    let mut selected = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut declared_total = 0u64;
    let mut entry_total = 0usize;
    for source in sources.iter().filter(|source| source.enabled) {
        if source.id.is_empty()
            || source.id.len() > 1024
            || source.name.len() > 4096
            || source.emulator.len() > 256
            || !ids.insert(&source.id)
        {
            return Err(BackupError::InvalidSource);
        }
        if source.id == "dolphin:retrorewind" && (if source.emulator == "WiiCompiled" {source.paired_store.is_none()}else{source.rating_companion.is_none()}) {
            return Err(BackupError::PairedSaveRequired);
        }
        if source.paired_store.is_some() && (source.id!="dolphin:retrorewind" || source.emulator!="WiiCompiled" || source.kind!="DIR" || source.rating_companion.is_some()) {
            return Err(BackupError::PairedSaveRequired);
        }
        checked_local_path(&source.path).map_err(|_| BackupError::UnsafePath)?;
        if checked_metadata(&source.path)
            .map_err(|_| BackupError::UnsafePath)?
            .is_some()
        {
            let entries = crate::snapshot_source::source_entries(source, cancel)?;
            if source.rating_companion.is_some()
                && entries
                    .iter()
                    .filter(|entry| {
                        !entry.directory
                            && entry
                                .path
                                .file_name()
                                .and_then(|name| name.to_str())
                                .is_some_and(|name| name.eq_ignore_ascii_case("rksys.dat"))
                    })
                    .count()
                    != 1
            {
                return Err(BackupError::PairedSaveRequired);
            }
            entry_total += entries.len();
            for entry in entries {
                declared_total = declared_total
                    .checked_add(entry.size)
                    .ok_or(BackupError::SizeLimit)?;
            }
            if entry_total > 100_000 || declared_total > crate::MAX_PACKAGE_SIZE {
                return Err(BackupError::SizeLimit);
            }
            selected.push(source.clone());
        }
    }
    if selected.is_empty() {
        return Err(BackupError::InvalidSource);
    }
    let skipped_targets = sources.len() - selected.len();
    let guard_sources = if guard.is_some() {
        selected.clone()
    } else {
        Vec::new()
    };
    process_checkpoint(&mut guard, &guard_sources)?;
    let mut required_groups = Vec::new();
    let mut companions = Vec::new();
    for source in &selected {
        if let Some(path)=&source.paired_store {
            checked_local_path(path).map_err(|_|BackupError::UnsafePath)?;
            if !checked_metadata(path).map_err(|_|BackupError::UnsafePath)?.is_some_and(|m|m.is_dir()) {
                return Err(BackupError::PairedSaveRequired);
            }
            let first=crate::discovery_fs::path_key(&source.path);let second=crate::discovery_fs::path_key(path);
            if first.starts_with(&second) || second.starts_with(&first){return Err(BackupError::PairedSaveRequired)}
            let id=format!("saveborne-companion:{}:nand",source.id);
            if selected.iter().any(|target|target.id==id){return Err(BackupError::InvalidSource)}
            required_groups.push(SnapshotGroup{kind:"wiicompiled-stores-v1".into(),targets:vec![source.id.clone(),id.clone()]});
            companions.push(BackupSource{id,name:format!("{} — complete NAND",source.name),emulator:source.emulator.clone(),kind:"DIR".into(),path:path.clone(),enabled:true,rating_companion:None,paired_store:None});
        }
        if let Some(path) = &source.rating_companion {
            checked_local_path(path).map_err(|_| BackupError::UnsafePath)?;
            if !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.eq_ignore_ascii_case("RRRating.pul"))
                || !checked_metadata(path)
                    .map_err(|_| BackupError::UnsafePath)?
                    .is_some_and(|metadata| {
                        metadata.is_file() && metadata.len() > 0 && metadata.len() <= 1024 * 1024
                    })
            {
                return Err(BackupError::PairedSaveRequired);
            }
            let id = format!("saveborne-companion:{}:rrrating", source.id);
            if selected.iter().any(|target| target.id == id) {
                return Err(BackupError::InvalidSource);
            }
            required_groups.push(SnapshotGroup {
                kind: "retro-rewind-pair-v1".into(),
                targets: vec![source.id.clone(), id.clone()],
            });
            companions.push(BackupSource {
                id,
                name: format!("{} — rating companion", source.name),
                emulator: "Retro Rewind companion".into(),
                kind: "FILE".into(),
                path: path.clone(),
                enabled: true,
                rating_companion: None,
                paired_store: None,
            });
        }
    }
    // Include complete companion stores in the same preflight budget as primary
    // sources, before creating staging files or starting compression.
    for source in &companions {
        let entries=crate::snapshot_source::source_entries(source,cancel)?;
        entry_total=entry_total.checked_add(entries.len()).ok_or(BackupError::SizeLimit)?;
        for entry in entries {declared_total=declared_total.checked_add(entry.size).ok_or(BackupError::SizeLimit)?;}
        if entry_total>100_000 || declared_total>crate::MAX_PACKAGE_SIZE{return Err(BackupError::SizeLimit)}
    }
    selected.extend(companions);
    if selected.len() > 5000 {
        return Err(BackupError::SizeLimit);
    }
    let format_schema = if required_groups.is_empty() { 1 } else { 2 };
    store_outside_sources(store, &selected)?;
    if guard.is_some() && skipped_targets == 0
        && let Some(id) = previous.filter(|id| valid_id(id))
        && let Some(snapshot) = matching_snapshot(store, id, &selected, &required_groups, &metadata, recovery_key, cancel)?
    {
        process_checkpoint(&mut guard, &guard_sources)?;
        return Ok(snapshot);
    }
    let created_unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BackupError::InvalidMetadata)?
        .as_secs();
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).map_err(|_| BackupError::RandomUnavailable)?;
    let id = format!("{created_unix}-{}", hex(&random));
    let snapshots = store.join("snapshots");
    private_directory(&snapshots, true)?;
    let root = snapshots.join(&id);
    private_directory(&root, false)?;
    let mut staging = TemporaryFiles {
        root: root.clone(),
        paths: Vec::new(),
    };
    let mut archives = Vec::new();
    let mut fingerprints = Vec::new();
    let mut manifest_targets = Vec::new();
    for (index, source) in selected.iter().enumerate() {
        let (path, mut output) = staging.create(&format!(".target-{index:04}.tar.gz"))?;
        fingerprints.push(archive_source(source, &mut output, cancel)?);
        output.sync_all().map_err(|_| BackupError::Io)?;
        drop(output);
        let archive = format!(
            "targets/{index:04}-{}.tar.gz",
            &hex(&Sha256::digest(source.id.as_bytes()))[..16]
        );
        manifest_targets.push(ManifestTarget {
            id: &source.id,
            name: &source.name,
            emulator: &source.emulator,
            kind: &source.kind,
            archive: archive.clone(),
            archive_sha256: hex(&hash_file(&path)?),
            content_signature: fingerprints.last().unwrap().signature.clone(),
            source_modified_unix: fingerprints.last().unwrap().source_modified_unix,
        });
        archives.push((archive, path));
    }
    let manifest = serde_json::json!({"schema":format_schema,"backup_id":id,"created_at":metadata.created_at,"app_version":metadata.app_version,"device":metadata.device,"targets":manifest_targets,"required_groups":required_groups});
    let manifest = crate::native_json::json_bytes(&manifest, 1024 * 1024)
        .map_err(|_| BackupError::InvalidMetadata)?;
    let (package, mut output) = staging.create(".package.zip")?;
    let mut zip = rawzip::ZipArchiveWriter::new(&mut output);
    zip_entry(&mut zip, "manifest.json", manifest.as_slice())?;
    for (name, path) in archives {
        zip_entry(
            &mut zip,
            &name,
            File::open(path).map_err(|_| BackupError::Io)?,
        )?;
    }
    zip.finish().map_err(|_| BackupError::Io)?;
    output.sync_all().map_err(|_| BackupError::Io)?;
    drop(output);
    for (source, fingerprint) in selected.iter().zip(&fingerprints) {
        verify_source(source, &fingerprint.fingerprints, cancel)?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(BackupError::Cancelled);
    }
    let encrypted = root.join("snapshot.enc");
    let mut output = create_file(&encrypted)?;
    let input = File::open(package).map_err(|_| BackupError::Io)?;
    let size = input.metadata().map_err(|_| BackupError::Io)?.len();
    let digest =
        crate::snapshot_crypto::encrypt_package(input, size, &mut output, recovery_key, cancel)?;
    output.sync_all().map_err(|_| BackupError::Io)?;
    let encrypted_bytes = output.metadata().map_err(|_| BackupError::Io)?.len();
    drop(output);
    let checksum = root.join("snapshot.enc.sha256");
    let mut output = create_file(&checksum)?;
    writeln!(output, "{}  snapshot.enc", hex(&digest)).map_err(|_| BackupError::Io)?;
    output.sync_all().map_err(|_| BackupError::Io)?;
    drop(output);
    crate::verify_target_archives(&encrypted, &checksum, recovery_key)
        .map_err(|_| BackupError::Verification)?;
    if cancel.load(Ordering::Relaxed) {
        return Err(BackupError::Cancelled);
    }
    let snapshot = LocalSnapshot {
        schema: 1,
        id,
        created_unix,
        created_at: metadata.created_at,
        device: metadata.device,
        app_version: metadata.app_version,
        encrypted_bytes,
        sha256: hex(&digest),
        targets: selected
            .iter()
            .zip(&fingerprints)
            .map(|(source, capture)| SnapshotTarget {
                id: source.id.clone(),
                name: source.name.clone(),
                emulator: source.emulator.clone(),
                kind: source.kind.clone(),
                content_signature: capture.signature.clone(),
            })
            .collect(),
        skipped_targets,
        format_schema,
        required_groups,
    };
    let bytes = crate::native_json::json_bytes(&snapshot, 1024 * 1024)
        .map_err(|_| BackupError::InvalidMetadata)?;
    process_checkpoint(&mut guard, &guard_sources)?;
    let mut record = create_file(&root.join("record.json"))?;
    record.write_all(&bytes).map_err(|_| BackupError::Io)?;
    record.sync_all().map_err(|_| BackupError::Io)?;
    drop(record);
    #[cfg(unix)]
    {
        File::open(&root)
            .and_then(|file| file.sync_all())
            .map_err(|_| BackupError::Io)?;
    }
    Ok(snapshot)
}

fn valid_id(id: &str) -> bool {
    (34..=64).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte) || byte == b'-')
}

fn read_snapshot_record(path: &Path, id: &str) -> Result<LocalSnapshot, BackupError> {
    let record = path.join("record.json");
    checked_local_path(&record).map_err(|_| BackupError::UnsafePath)?;
    let mut bytes = Vec::new();
    File::open(&record)
        .map_err(|_| BackupError::Io)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BackupError::Io)?;
    if bytes.len() > 1024 * 1024 {
        return Err(BackupError::InvalidMetadata);
    }
    let snapshot: LocalSnapshot =
        serde_json::from_slice(&bytes).map_err(|_| BackupError::InvalidMetadata)?;
    if snapshot.schema != 1
        || snapshot.id != id
        || snapshot.targets.is_empty()
        || snapshot.targets.len() > 5000
        || crate::parse_checksum(snapshot.sha256.as_bytes()).is_err()
    {
        return Err(BackupError::InvalidMetadata);
    }
    let encrypted = path.join("snapshot.enc");
    checked_local_path(&encrypted).map_err(|_| BackupError::UnsafePath)?;
    if checked_metadata(&encrypted)
        .map_err(|_| BackupError::UnsafePath)?
        .is_none_or(|metadata| {
            !metadata.is_file() || metadata.len() != snapshot.encrypted_bytes
        })
    {
        return Err(BackupError::InvalidMetadata);
    }
    let checksum = path.join("snapshot.enc.sha256");
    checked_local_path(&checksum).map_err(|_| BackupError::UnsafePath)?;
    if crate::read_checksum(&checksum).map_err(|_| BackupError::InvalidMetadata)?
        != crate::parse_checksum(snapshot.sha256.as_bytes())
            .map_err(|_| BackupError::InvalidMetadata)?
    {
        return Err(BackupError::InvalidMetadata);
    }
    Ok(snapshot)
}

// The library ID is only a hint. Authenticate the encrypted archive and
// compare the exact tar streams, including empty directories and file times.
// A stale, damaged or differently encoded candidate falls back to fresh capture.
fn matching_snapshot(
    store: &Path, id: &str, sources: &[BackupSource], groups: &[SnapshotGroup],
    metadata: &SnapshotMetadata, key: &[u8], cancel: &AtomicBool,
) -> Result<Option<LocalSnapshot>, BackupError> {
    let path = store.join("snapshots").join(id);
    let Ok(record) = read_snapshot_record(&path, id) else { return Ok(None) };
    if record.skipped_targets != 0 || record.targets.len() != sources.len()
        || record.required_groups != groups || record.device != metadata.device
    {
        return Ok(None);
    }
    let Ok(session) = crate::preview::SnapshotSession::for_cloud(
        &path.join("snapshot.enc"), &path.join("snapshot.enc.sha256"), key,
    ) else { return Ok(None) };
    let preview = &session.preview;
    if record.sha256 != hex(&session.encrypted_sha256) || preview.device != metadata.device
        || preview.created_at != record.created_at || preview.targets.len() != sources.len()
        || preview.required_groups != groups || preview.format_schema != record.format_schema
    {
        return Ok(None);
    }
    let mut fingerprints = Vec::new();
    for ((source, target), saved) in sources.iter().zip(&preview.targets).zip(&record.targets) {
        if source.id != target.id || source.kind != target.kind || source.emulator != target.emulator
            || saved.id != target.id || saved.kind != target.kind || saved.emulator != target.emulator
            || saved.content_signature != target.content_signature
        {
            return Ok(None);
        }
        let mut digest = Sha256::new();
        let live = archive_source(source, &mut digest, cancel)?;
        if hex(&digest.finalize()) != target.archive_sha256 || live.signature != target.content_signature
            || live.source_modified_unix != target.source_modified_unix
        {
            return Ok(None);
        }
        fingerprints.push(live.fingerprints);
    }
    for (source, expected) in sources.iter().zip(&fingerprints) {
        verify_source(source, expected, cancel)?;
    }
    Ok(Some(record))
}

/// List committed history without decrypting saves or trusting it as a restore
/// authorization. Restore must authenticate the selected snapshot again.
pub fn local_snapshot_history(store: &Path) -> Result<SnapshotHistory, BackupError> {
    checked_local_path(store).map_err(|_| BackupError::UnsafePath)?;
    let root = store.join("snapshots");
    let mut history = SnapshotHistory::default();
    if checked_metadata(&root)
        .map_err(|_| BackupError::UnsafePath)?
        .is_none()
    {
        return Ok(history);
    }
    for (index, entry) in fs::read_dir(&root)
        .map_err(|_| BackupError::Io)?
        .enumerate()
    {
        if index >= 100_000 {
            return Err(BackupError::SizeLimit);
        }
        let entry = entry.map_err(|_| BackupError::Io)?;
        let metadata = entry.metadata().map_err(|_| BackupError::Io)?;
        if is_redirect(&metadata) || !metadata.is_dir() {
            history.invalid += 1;
            continue;
        }
        let path = entry.path();
        let Some(id) = path
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|id| valid_id(id))
        else {
            history.invalid += 1;
            continue;
        };
        let record = path.join("record.json");
        if checked_metadata(&record)
            .map_err(|_| BackupError::UnsafePath)?
            .is_none()
        {
            history.incomplete += 1;
            continue;
        }
        match read_snapshot_record(&path, id) {
            Ok(snapshot) => history.snapshots.push(snapshot),
            Err(_) => history.invalid += 1,
        }
    }
    history.snapshots.sort_by(|a, b| {
        b.created_unix
            .cmp(&a.created_unix)
            .then_with(|| b.id.cmp(&a.id))
    });
    Ok(history)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir()
                .join(format!("saveborne-snapshot-{}-{nonce}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }
        fn source(&self, id: &str, path: PathBuf, kind: &str) -> BackupSource {
            BackupSource {
                id: id.into(),
                name: id.into(),
                emulator: "Synthetic fixture".into(),
                kind: kind.into(),
                path,
                enabled: true,
                rating_companion: None,
                paired_store: None,
            }
        }
        fn store(&self) -> PathBuf {
            self.0.join("history-store")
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
    fn metadata() -> SnapshotMetadata {
        SnapshotMetadata {
            created_at: "2026-12-02T18:00:00+00:00".into(),
            device: "Synthetic Windows PC".into(),
            app_version: "Saveborne 6 pre-alpha".into(),
        }
    }
    const KEY: [u8; 64] = [b'0'; 64]; // Synthetic only; never used by an installed profile.

    #[test]
    fn guarded_batch_uses_one_inventory_per_checkpoint_and_holds_commit_if_an_emulator_starts() {
        for starts in [false, true] {
            let fixture = Fixture::new();
            let sources = vec![
                fixture.source("cemu:first", fixture.write("saves/a.sav", b"one"), "FILE"),
                fixture.source("cemu:second", fixture.write("saves/b.sav", b"two"), "FILE"),
            ];
            let checks = std::cell::Cell::new(0);
            let mut guard = crate::InventoryProcessGuard::new(
                crate::ProcessPlatform::Windows,
                Default::default(),
                || {
                    checks.set(checks.get() + 1);
                    crate::ProcessSnapshot {
                        complete: true,
                        processes: if starts && checks.get() == 2 {
                            vec![crate::ProcessRecord {
                                pid: 42,
                                name: "Cemu.exe".into(),
                                argv0: None,
                                zombie: false,
                            }]
                        } else {
                            vec![]
                        },
                    }
                },
            );
            let result = create_guarded_local_snapshot(
                &fixture.store(),
                &sources,
                metadata(),
                &KEY,
                &mut guard,
                &AtomicBool::new(false),
            );
            assert_eq!(checks.get(), 2); // Two targets share each fresh inventory.
            let history = local_snapshot_history(&fixture.store()).unwrap();
            if starts {
                assert!(matches!(result, Err(BackupError::ProcessRunning)));
                assert!(history.snapshots.is_empty());
                assert_eq!(history.incomplete, 1);
            } else {
                assert!(result.is_ok());
                assert_eq!(history.snapshots.len(), 1);
            }
            assert_eq!(fs::read(&sources[0].path).unwrap(), b"one");
            assert_eq!(fs::read(&sources[1].path).unwrap(), b"two");
        }
    }

    #[test]
    fn creates_compressed_encrypted_file_and_directory_snapshots_and_lists_history() {
        let fixture = Fixture::new();
        let mut state = 1234567u32;
        let data: Vec<u8> = (0..1_300_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let file = fixture.write("saves-a/Game.sav", &data);
        let directory_file = fixture.write("saves-b/Nested/Öther.sav", &vec![42; 256 * 1024]);
        fs::create_dir_all(fixture.0.join("saves-b/empty")).unwrap();
        let mut disabled = fixture.source("custom:disabled", file.clone(), "FILE");
        disabled.enabled = false;
        let sources = vec![
            fixture.source("mgba:Game.sav", file.clone(), "FILE"),
            fixture.source("custom:folder", fixture.0.join("saves-b"), "DIR"),
            disabled,
            fixture.source("custom:missing", fixture.0.join("missing/game.sav"), "FILE"),
        ];
        let cancel = AtomicBool::new(false);
        let snapshot =
            create_local_snapshot(&fixture.store(), &sources, metadata(), &KEY, &cancel).unwrap();
        assert_eq!(snapshot.targets.len(), 2);
        assert_eq!(snapshot.skipped_targets, 2);
        assert_eq!(snapshot.format_schema, 1);
        let root = fixture.store().join("snapshots").join(&snapshot.id);
        let encrypted = root.join("snapshot.enc");
        let checksum = root.join("snapshot.enc.sha256");
        let preview = crate::inspect_target_payloads(&encrypted, &checksum, &KEY).unwrap();
        assert_eq!(preview.targets.len(), 2);
        for target in &preview.targets {
            let source = sources
                .iter()
                .find(|source| source.id == target.id)
                .unwrap();
            assert_eq!(
                target.content_signature,
                crate::legacy_content_signature(source, &cancel).unwrap()
            );
            assert_eq!(
                snapshot
                    .targets
                    .iter()
                    .find(|t| t.id == target.id)
                    .unwrap()
                    .content_signature,
                target.content_signature
            );
        }
        assert_eq!(preview.targets[0].id, "mgba:Game.sav");
        assert!(preview.info.frame_count >= 2);
        assert!(snapshot.encrypted_bytes < 1_300_000 + 256 * 1024);
        assert_eq!(fs::read(&file).unwrap(), data);
        assert_eq!(fs::read(&directory_file).unwrap(), vec![42; 256 * 1024]);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 3); // no plaintext staging remains
        let first = fs::read(&encrypted).unwrap();
        let second =
            create_local_snapshot(&fixture.store(), &sources, metadata(), &KEY, &cancel).unwrap();
        assert_ne!(snapshot.id, second.id);
        assert_ne!(snapshot.sha256, second.sha256); // fresh salt/nonce, same recovery key
        assert_eq!(fs::read(&encrypted).unwrap(), first);
        let history = local_snapshot_history(&fixture.store()).unwrap();
        assert_eq!(history.snapshots.len(), 2);
        assert_eq!(history.incomplete, 0);
        assert_eq!(history.invalid, 0);
        assert!(matches!(
            crate::authenticate_snapshot(&encrypted, &checksum, &[b'1'; 64]),
            Err(crate::InspectError::AuthenticationFailed)
        ));
    }

    #[test]
    fn preserves_rating_companions_in_required_atomic_groups() {
        let fixture = Fixture::new();
        let save = fixture.write("game/rksys.dat", b"unmodified-raw-profile-fixture");
        let rating = fixture.write(
            "nand/shared2/Pulsar/RetroRewind6/RRRating.pul",
            &vec![7; 1640],
        );
        let mut source = fixture.source("dolphin:retrorewind", save.clone(), "FILE");
        assert!(matches!(
            create_local_snapshot(
                &fixture.store(),
                &[source.clone()],
                metadata(),
                &KEY,
                &AtomicBool::new(false)
            ),
            Err(BackupError::PairedSaveRequired)
        ));
        assert!(!fixture.store().exists());
        source.rating_companion = Some(rating.clone());
        let snapshot = create_local_snapshot(
            &fixture.store(),
            &[source],
            metadata(),
            &KEY,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(snapshot.format_schema, 2); // legacy V5 rejects, rather than restoring half a pair
        assert_eq!(snapshot.required_groups.len(), 1);
        assert_eq!(snapshot.targets.len(), 2);
        let root = fixture.store().join("snapshots").join(snapshot.id);
        let preview = crate::inspect_target_payloads(
            &root.join("snapshot.enc"),
            &root.join("snapshot.enc.sha256"),
            &KEY,
        )
        .unwrap();
        assert_eq!(preview.format_schema, 2);
        assert_eq!(preview.required_groups[0].targets.len(), 2);
        assert_eq!(fs::read(save).unwrap(), b"unmodified-raw-profile-fixture");
        assert_eq!(fs::read(rating).unwrap(), vec![7; 1640]);
    }

    #[test]
    fn rejects_bad_keys_unsafe_outputs_and_cancelled_jobs_before_creating_files() {
        let fixture = Fixture::new();
        let source = fixture.source("test", fixture.write("save/game.sav", b"unchanged"), "FILE");
        assert!(matches!(
            create_local_snapshot(
                &fixture.store(),
                &[source.clone()],
                metadata(),
                b"bad",
                &AtomicBool::new(false)
            ),
            Err(BackupError::InvalidRecoveryKey)
        ));
        assert!(!fixture.store().exists());
        assert!(matches!(
            create_local_snapshot(
                &fixture.0.join("save/history"),
                &[source.clone()],
                metadata(),
                &KEY,
                &AtomicBool::new(false)
            ),
            Err(BackupError::UnsafePath)
        ));
        assert!(!fixture.0.join("save/history").exists());
        assert!(matches!(
            create_local_snapshot(
                &fixture.store(),
                &[source],
                metadata(),
                &KEY,
                &AtomicBool::new(true)
            ),
            Err(BackupError::Cancelled)
        ));
        assert!(!fixture.store().exists());
    }

    #[test]
    fn source_changes_and_added_files_fail_stability_validation() {
        let fixture = Fixture::new();
        let path = fixture.write("save/game.sav", b"first");
        let source = fixture.source("test", fixture.0.join("save"), "DIR");
        let cancel = AtomicBool::new(false);
        let captured = archive_source(&source, std::io::sink(), &cancel).unwrap();
        fs::write(&path, b"other").unwrap();
        assert!(matches!(
            verify_source(&source, &captured.fingerprints, &cancel),
            Err(BackupError::SourceChanged)
        ));
        fs::write(&path, b"first").unwrap();
        fixture.write("save/new.sav", b"new");
        assert!(matches!(
            verify_source(&source, &captured.fingerprints, &cancel),
            Err(BackupError::SourceChanged)
        ));
    }

    #[test]
    fn incomplete_or_invalid_history_is_reported_without_replacing_existing_files() {
        let fixture = Fixture::new();
        let snapshots = fixture.store().join("snapshots");
        fs::create_dir_all(snapshots.join("1740000000-00000000000000000000000000000001")).unwrap();
        let invalid = snapshots.join("1740000000-00000000000000000000000000000002");
        fs::create_dir(&invalid).unwrap();
        fs::write(invalid.join("record.json"), b"invalid-existing-record").unwrap();
        assert!(create_file(&invalid.join("record.json")).is_err());
        let history = local_snapshot_history(&fixture.store()).unwrap();
        assert_eq!(history.incomplete, 1);
        assert_eq!(history.invalid, 1);
        assert!(history.snapshots.is_empty());
        assert_eq!(
            fs::read(invalid.join("record.json")).unwrap(),
            b"invalid-existing-record"
        );
    }

    #[test]
    fn source_junctions_are_rejected_without_capturing_outside_data() {
        let fixture = Fixture::new();
        let outside = fixture.write("outside/private.sav", b"must-not-be-captured");
        let source_root = fixture.0.join("source");
        fs::create_dir(&source_root).unwrap();
        let link = source_root.join("redirect");
        #[cfg(windows)]
        {
            assert!(
                std::process::Command::new("cmd")
                    .args(["/C", "mklink", "/J"])
                    .arg(&link)
                    .arg(outside.parent().unwrap())
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.parent().unwrap(), &link).unwrap();
        let source = fixture.source("test", source_root, "DIR");
        assert!(matches!(
            create_local_snapshot(
                &fixture.store(),
                &[source],
                metadata(),
                &KEY,
                &AtomicBool::new(false)
            ),
            Err(BackupError::UnsafePath)
        ));
        assert!(!fixture.store().exists());
        assert_eq!(fs::read(outside).unwrap(), b"must-not-be-captured");
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
    }
}
