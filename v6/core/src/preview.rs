use crate::{
    FRAME_SIZE, HEADER_SIZE, InspectError, SnapshotInfo, decrypt_frame, derive_cipher,
    inspect_reader, normalize_key, read_checksum,
};
use chacha20poly1305::ChaCha20Poly1305;
use flate2::read::DeflateDecoder;
use rawzip::{CompressionMethod, RECOMMENDED_BUFFER_SIZE, ZipArchive};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use zeroize::Zeroizing;

const MAX_MANIFEST: u64 = 1024 * 1024;
const MAX_ENTRIES: u64 = 5001;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Verification {
    Preview,
    ArchiveDigests,
    PayloadLayouts,
}

#[derive(Debug)]
pub struct SnapshotPreview {
    pub format_schema: u32,
    pub required_groups: Vec<crate::SnapshotGroup>,
    pub info: SnapshotInfo,
    pub device: String,
    pub created_at: String,
    pub app_version: String,
    pub targets: Vec<TargetPreview>,
}

#[derive(Debug, Deserialize)]
pub struct TargetPreview {
    pub id: String,
    pub name: String,
    pub emulator: String,
    pub kind: String,
    pub archive: String,
    #[serde(default)]
    pub archive_sha256: String,
    #[serde(default)]
    pub content_signature: String,
    #[serde(default)]
    pub source_modified_unix: Option<u64>,
    #[serde(skip)]
    pub payload: Option<crate::PayloadSummary>,
}

#[derive(Deserialize)]
struct Manifest {
    schema: u32,
    device: String,
    created_at: String,
    app_version: String,
    targets: Vec<TargetPreview>,
    #[serde(default)]
    required_groups: Vec<crate::SnapshotGroup>,
}

/// Read authenticated backup metadata without extracting or writing a save.
pub fn preview_snapshot(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
) -> Result<SnapshotPreview, InspectError> {
    open_snapshot(
        encrypted_path,
        checksum_path,
        recovery_key,
        Verification::Preview,
    )
}

/// Verify each embedded save archive against the hash in the authenticated V5
/// manifest. This checks stored archive bytes without extracting members.
pub fn verify_target_archives(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
) -> Result<SnapshotPreview, InspectError> {
    open_snapshot(
        encrypted_path,
        checksum_path,
        recovery_key,
        Verification::ArchiveDigests,
    )
}

/// Verify nested archive hashes and check their Windows payload layout.
pub fn inspect_target_payloads(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
) -> Result<SnapshotPreview, InspectError> {
    open_snapshot(
        encrypted_path,
        checksum_path,
        recovery_key,
        Verification::PayloadLayouts,
    )
}

fn open_snapshot(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
    verification: Verification,
) -> Result<SnapshotPreview, InspectError> {
    Ok(SnapshotSession::open(encrypted_path, checksum_path, recovery_key, verification)?.preview)
}

/// Pins the authenticated encrypted file for the whole staging operation.
pub(crate) struct SnapshotSession {
    #[cfg_attr(not(any(test, feature = "experimental-restore")), allow(dead_code))]
    reader: AuthenticatedReader<File>,
    pub preview: SnapshotPreview,
    pub(crate) encrypted_sha256: [u8; 32],
}

impl SnapshotSession {
    pub(crate) fn for_cloud(
        encrypted: &Path,
        checksum: &Path,
        key: &[u8],
    ) -> Result<Self, InspectError> {
        crate::discovery_fs::checked_local_path(encrypted)?;
        crate::discovery_fs::checked_local_path(checksum)?;
        Self::open(encrypted, checksum, key, Verification::PayloadLayouts)
    }
    #[cfg(any(test, feature = "experimental-restore"))]
    pub(crate) fn for_restore(
        encrypted_path: &Path,
        checksum_path: &Path,
        recovery_key: &[u8],
    ) -> Result<Self, InspectError> {
        Self::open(
            encrypted_path,
            checksum_path,
            recovery_key,
            Verification::Preview,
        )
    }

    fn open(
        encrypted_path: &Path,
        checksum_path: &Path,
        recovery_key: &[u8],
        verification: Verification,
    ) -> Result<Self, InspectError> {
        let (mut reader, info, encrypted_sha256) =
            authenticated_reader(encrypted_path, checksum_path, recovery_key, None)?;
        let manifest = read_manifest(&mut reader, verification)?;
        Ok(Self {
            reader,
            encrypted_sha256,
            preview: SnapshotPreview {
                format_schema: manifest.schema,
                required_groups: manifest.required_groups,
                info,
                device: manifest.device,
                created_at: manifest.created_at,
                app_version: manifest.app_version,
                targets: manifest.targets,
            },
        })
    }

    #[cfg(any(test, feature = "experimental-restore"))]
    pub(crate) fn stage_target(
        &mut self,
        id: &str,
        stage: &Path,
    ) -> Result<crate::PayloadSummary, InspectError> {
        stage_target(self, id, stage)
    }
}

fn authenticated_reader(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
    maximum: Option<u64>,
) -> Result<(AuthenticatedReader<File>, SnapshotInfo, [u8; 32]), InspectError> {
    let key = normalize_key(recovery_key)?;
    let expected = read_checksum(checksum_path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Keep the selected file immutable until preview parsing is complete.
        options.share_mode(1); // FILE_SHARE_READ
    }
    let mut file = options
        .open(encrypted_path)
        .map_err(|_| InspectError::FileAccess)?;
    let length = file.metadata().map_err(|_| InspectError::FileAccess)?.len();
    if maximum.is_some_and(|maximum| length > maximum) {
        return Err(InspectError::InvalidEnvelope);
    }
    let info = inspect_reader(&mut file, length, expected, Some(&key))?;
    file.rewind().map_err(|_| InspectError::FileAccess)?;
    let mut header = [0; HEADER_SIZE];
    file.read_exact(&mut header)
        .map_err(|_| InspectError::FileAccess)?;
    let reader = AuthenticatedReader {
        input: file,
        header,
        cipher: derive_cipher(&key, &header[9..25])?,
        length: info.payload_bytes,
        position: 0,
        loaded: None,
        buffer: Zeroizing::new(vec![0; FRAME_SIZE as usize + 16]),
    };
    Ok((reader, info, expected))
}

pub(crate) fn read_authenticated_document(
    encrypted: &Path,
    checksum: &Path,
    key: &[u8],
    limit: u64,
) -> Result<Zeroizing<Vec<u8>>, InspectError> {
    // Bound the file before authentication too, not only after decryption.
    if std::fs::metadata(encrypted)
        .map_err(|_| InspectError::FileAccess)?
        .len()
        > limit + 4096
    {
        return Err(InspectError::InvalidEnvelope);
    }
    let (reader, info, _) = authenticated_reader(encrypted, checksum, key, Some(limit + 4096))?;
    if info.payload_bytes > limit {
        return Err(InspectError::InvalidEnvelope);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    reader
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::InvalidEnvelope)?;
    if bytes.len() as u64 != info.payload_bytes {
        return Err(InspectError::InvalidEnvelope);
    }
    Ok(bytes)
}

#[cfg(any(test, feature = "experimental-restore"))]
fn stage_target(
    session: &mut SnapshotSession,
    id: &str,
    stage: &Path,
) -> Result<crate::PayloadSummary, InspectError> {
    let target = session
        .preview
        .targets
        .iter()
        .find(|target| target.id == id)
        .ok_or(InspectError::InvalidManifest)?;
    let expected = crate::parse_checksum(target.archive_sha256.as_bytes())
        .map_err(|_| InspectError::InvalidManifest)?;
    session
        .reader
        .rewind()
        .map_err(|_| InspectError::FileAccess)?;
    let mut directory = Zeroizing::new(vec![0; RECOMMENDED_BUFFER_SIZE]);
    let archive = ZipArchive::from_seekable(&mut session.reader, &mut directory)
        .map_err(|_| InspectError::InvalidArchive)?;
    let mut entries = archive.entries(&mut directory);
    while let Some(entry) = entries
        .next_entry()
        .map_err(|_| InspectError::InvalidArchive)?
    {
        if entry.file_path().as_ref() != target.archive.as_bytes() {
            continue;
        }
        if entry.compression_method() != CompressionMethod::STORE {
            return Err(InspectError::InvalidSaveArchive);
        }
        let member = archive
            .get_entry(entry.wayfinder())
            .map_err(|_| InspectError::InvalidArchive)?;
        let mut reader = DigestReader {
            inner: member.verifying_reader(member.reader()),
            digest: Sha256::new(),
        };
        // Backup source policy allows at most 16 GiB. Keep a separate small
        // preview budget; restore is an explicit, staged operation.
        let result = crate::payload::extract_payload(
            &mut reader,
            &target.kind,
            stage,
            16 * 1024 * 1024 * 1024,
        );
        let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
        loop {
            let count = reader
                .read(&mut buffer)
                .map_err(|_| InspectError::InvalidSaveArchive)?;
            if count == 0 {
                break;
            }
        }
        if <[u8; 32]>::from(reader.digest.finalize()) != expected {
            return Err(InspectError::InvalidSaveArchive);
        }
        return result;
    }
    Err(InspectError::InvalidManifest)
}

struct AuthenticatedReader<R> {
    input: R,
    header: [u8; HEADER_SIZE],
    cipher: ChaCha20Poly1305,
    length: u64,
    position: u64,
    loaded: Option<u64>,
    buffer: Zeroizing<Vec<u8>>,
}

impl<R: Read + Seek> Read for AuthenticatedReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() || self.position >= self.length {
            return Ok(0);
        }
        let index = self.position / FRAME_SIZE;
        let size = (self.length - index * FRAME_SIZE).min(FRAME_SIZE) as usize;
        if self.loaded != Some(index) {
            self.loaded = None;
            self.input.seek(SeekFrom::Start(
                HEADER_SIZE as u64 + index * (FRAME_SIZE + 20),
            ))?;
            let mut frame_header = [0; 4];
            self.input.read_exact(&mut frame_header)?;
            if u32::from_be_bytes(frame_header) as usize != size {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "invalid frame length",
                ));
            }
            let frame = &mut self.buffer[..size + 16];
            self.input.read_exact(frame)?;
            decrypt_frame(
                &self.cipher,
                &self.header,
                index as u32,
                frame_header,
                frame,
            )
            .map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "frame authentication failed")
            })?;
            self.loaded = Some(index);
        }
        let start = (self.position % FRAME_SIZE) as usize;
        let count = output.len().min(size - start);
        output[..count].copy_from_slice(&self.buffer[start..start + count]);
        self.position += count as u64;
        Ok(count)
    }
}

impl<R> Seek for AuthenticatedReader<R> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        let position = match position {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(delta) => self.length.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.position.checked_add_signed(delta),
        };
        self.position = position
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid archive offset"))?;
        Ok(self.position)
    }
}

fn read_manifest(
    reader: impl Read + Seek,
    verification: Verification,
) -> Result<Manifest, InspectError> {
    let mut directory = Zeroizing::new(vec![0; RECOMMENDED_BUFFER_SIZE]);
    let archive = ZipArchive::from_seekable(reader, &mut directory)
        .map_err(|_| InspectError::InvalidArchive)?;
    let expected_count = archive.entries_hint();
    if !(1..=MAX_ENTRIES).contains(&expected_count) {
        return Err(InspectError::InvalidArchive);
    }
    let mut entries = archive.entries(&mut directory);
    let mut members = HashMap::new();
    let mut manifest = None;
    while let Some(entry) = entries
        .next_entry()
        .map_err(|_| InspectError::InvalidArchive)?
    {
        let path = entry.file_path();
        let name = std::str::from_utf8(path.as_ref()).map_err(|_| InspectError::InvalidArchive)?;
        if members.len() as u64 >= expected_count
            || name.len() > 240
            || !safe_archive_name(name)
            || members
                .insert(
                    name.to_owned(),
                    (entry.wayfinder(), entry.compression_method()),
                )
                .is_some()
        {
            return Err(InspectError::InvalidArchive);
        }
        if name == "manifest.json" {
            if entry.uncompressed_size_hint() > MAX_MANIFEST {
                return Err(InspectError::InvalidManifest);
            }
            let member = archive
                .get_entry(entry.wayfinder())
                .map_err(|_| InspectError::InvalidArchive)?;
            let mut content = Zeroizing::new(Vec::new());
            match entry.compression_method() {
                CompressionMethod::DEFLATE => member
                    .verifying_reader(DeflateDecoder::new(member.reader()))
                    .take(MAX_MANIFEST + 1)
                    .read_to_end(&mut content),
                CompressionMethod::STORE => member
                    .verifying_reader(member.reader())
                    .take(MAX_MANIFEST + 1)
                    .read_to_end(&mut content),
                _ => return Err(InspectError::InvalidManifest),
            }
            .map_err(|_| InspectError::InvalidManifest)?;
            if content.len() as u64 > MAX_MANIFEST {
                return Err(InspectError::InvalidManifest);
            }
            manifest = Some(
                serde_json::from_slice::<Manifest>(&content)
                    .map_err(|_| InspectError::InvalidManifest)?,
            );
        }
    }
    if members.len() as u64 != expected_count {
        return Err(InspectError::InvalidArchive);
    }
    let mut manifest = manifest.ok_or(InspectError::InvalidManifest)?;
    let mut ids = HashSet::new();
    let mut archives = HashSet::new();
    if !matches!(manifest.schema, 1 | 2)
        || manifest.targets.len() + 1 != members.len()
        || manifest.targets.iter().any(|target| {
            target.id.trim().is_empty()
                || (!target.content_signature.is_empty()
                    && (target.content_signature.len() != 64
                        || crate::parse_checksum(target.content_signature.as_bytes()).is_err()))
                || !ids.insert(&target.id)
                || !archives.insert(&target.archive)
                || !members.contains_key(&target.archive)
                || !target.archive.starts_with("targets/")
                || !target.archive.ends_with(".tar.gz")
        })
    {
        return Err(InspectError::InvalidManifest);
    }
    validate_groups(&manifest)?;
    if verification != Verification::Preview {
        let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
        for target in &mut manifest.targets {
            if target.archive_sha256.len() != 64 {
                return Err(InspectError::InvalidManifest);
            }
            let expected = crate::parse_checksum(target.archive_sha256.as_bytes())
                .map_err(|_| InspectError::InvalidManifest)?;
            let (location, compression) = members[&target.archive];
            // V5 stores its already gzip-compressed tar members without ZIP compression.
            if compression != CompressionMethod::STORE {
                return Err(InspectError::InvalidSaveArchive);
            }
            let member = archive
                .get_entry(location)
                .map_err(|_| InspectError::InvalidSaveArchive)?;
            let mut reader = DigestReader {
                inner: member.verifying_reader(member.reader()),
                digest: Sha256::new(),
            };
            let payload = if verification == Verification::PayloadLayouts {
                // If layout validation fails early, still finish checking the digest.
                Some(crate::payload::inspect_payload(&mut reader, &target.kind))
            } else {
                None
            };
            loop {
                let count = reader
                    .read(&mut buffer)
                    .map_err(|_| InspectError::InvalidSaveArchive)?;
                if count == 0 {
                    break;
                }
            }
            if <[u8; 32]>::from(reader.digest.finalize()) != expected {
                return Err(InspectError::InvalidSaveArchive);
            }
            target.payload = payload.transpose()?;
        }
    }
    Ok(manifest)
}

fn validate_groups(manifest: &Manifest) -> Result<(), InspectError> {
    if (manifest.schema == 1 && !manifest.required_groups.is_empty())
        || (manifest.schema == 2 && manifest.required_groups.is_empty())
    {
        return Err(InspectError::InvalidManifest);
    }
    let index: HashMap<_, _> = manifest
        .targets
        .iter()
        .map(|target| (target.id.as_str(), target))
        .collect();
    let mut grouped = HashSet::new();
    for group in &manifest.required_groups {
        let full_stores=group.kind=="wiicompiled-stores-v1";
        if (!full_stores && group.kind != "retro-rewind-pair-v1")
            || group.targets.len() != 2
            || group
                .targets
                .iter()
                .any(|id| !index.contains_key(id.as_str()) || !grouped.insert(id.as_str()))
            || group.targets[1] != format!("saveborne-companion:{}:{}", group.targets[0],if full_stores{"nand"}else{"rrrating"})
            || index[group.targets[1].as_str()].kind != if full_stores{"DIR"}else{"FILE"}
            || (full_stores && index[group.targets[0].as_str()].kind!="DIR")
            || (full_stores && (group.targets[0]!="dolphin:retrorewind" || group.targets.iter().any(|id|index[id.as_str()].emulator!="WiiCompiled")))
        {
            return Err(InspectError::InvalidManifest);
        }
    }
    Ok(())
}

fn safe_archive_name(name: &str) -> bool {
    !name.contains(['\\', ':', '\0'])
        && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

struct DigestReader<R> {
    inner: R,
    digest: Sha256,
}

impl<R: Read> Read for DigestReader<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(output)?;
        self.digest.update(&output[..count]);
        Ok(count)
    }
}

#[cfg(windows)]
pub(crate) fn preview_text(
    preview: &SnapshotPreview,
    destinations: Option<&[crate::RestoreDestination]>,
    capacity: usize,
) -> Vec<u16> {
    let clean = |value: &str, limit: usize| {
        value
            .chars()
            .take(limit)
            .map(|character| {
                if character.is_control()
                    || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                {
                    ' '
                } else {
                    character
                }
            })
            .collect::<String>()
    };
    let mut text = Vec::new();
    let header = format!(
        "Device: {}\r\nCreated: {}\r\nApp version: {}\r\nSaved targets: {}\r\nRequired paired groups: {} (restore together)\r\n{}\r\n",
        clean(&preview.device, 180),
        clean(&preview.created_at, 180),
        clean(&preview.app_version, 180),
        preview.targets.len(),
        preview.required_groups.len(),
        if destinations.is_some() {
            "V5 destinations are display candidates. Filesystem checks have not run.\r\n"
        } else {
            ""
        }
    );
    let header_omitted = "\r\nSnapshot metadata shortened.\r\n";
    if header.encode_utf16().count() >= capacity {
        let limit = capacity.saturating_sub(header_omitted.len() + 1);
        for character in header.chars() {
            if text.len() + character.len_utf16() > limit {
                break;
            }
            text.extend(character.encode_utf16(&mut [0; 2]).iter().copied());
        }
        text.extend(header_omitted.encode_utf16());
        text.push(0);
        return text;
    }
    text.extend(header.encode_utf16());
    let truncated = "\r\nAdditional targets omitted from this preview.\r\n";
    let remaining_capacity = capacity.saturating_sub(truncated.len() + 1);
    for (index, target) in preview.targets.iter().enumerate() {
        let label = if target.name.trim().is_empty() {
            &target.id
        } else {
            &target.name
        };
        let mut line = format!(
            "{} · {} · {}",
            clean(label, 180),
            clean(&target.emulator, 180),
            clean(&target.kind, 180)
        );
        if let Some(payload) = &target.payload {
            line.push_str(&format!(
                " · {} files · {} bytes",
                payload.files, payload.file_bytes
            ));
        }
        if let Some(destination) = destinations.and_then(|rows| rows.get(index)) {
            line.push_str(" · ");
            line.push_str(destination.status.label());
            if let Some(path) = &destination.path {
                line.push_str(": ");
                line.push_str(&clean(&path.to_string_lossy(), usize::MAX));
            }
        }
        line.push_str("\r\n");
        if index >= 100 || text.len() + line.encode_utf16().count() > remaining_capacity {
            if text.len() + truncated.len() < capacity {
                text.extend(truncated.encode_utf16());
            }
            break;
        }
        text.extend(line.encode_utf16());
    }
    text.push(0);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::{fs, time::SystemTime};

    #[cfg(windows)]
    #[test]
    fn bounded_windows_metadata_preserves_unicode_characters() {
        with_fixture(
            include_bytes!("../fixtures/v5-preview.enc"),
            |file, checksum| {
                let mut preview = preview_snapshot(file, checksum, &b"10".repeat(32)).unwrap();
                preview.device = "🕹".repeat(180);
                preview.created_at = "🕹".repeat(180);
                preview.app_version = "🕹".repeat(180);
                let text = preview_text(&preview, None, 1024);
                assert!(text.len() <= 1024);
                assert_eq!(text.last(), Some(&0));
                let display = String::from_utf16(&text[..text.len() - 1]).unwrap();
                assert!(display.contains("Snapshot metadata shortened."));
            },
        );
    }

    fn with_fixture<T>(data: &[u8], run: impl FnOnce(&Path, &Path) -> T) -> T {
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("mss-v6-preview-{}-{timestamp}", std::process::id()));
        fs::create_dir(&path).unwrap();
        let file = path.join("fixture.enc");
        let checksum = path.join("fixture.enc.sha256");
        fs::write(&file, data).unwrap();
        fs::write(
            &checksum,
            format!("{:x}  fixture.enc\n", Sha256::digest(data)),
        )
        .unwrap();
        let result = run(&file, &checksum);
        assert_eq!(fs::read(&file).unwrap(), data);
        assert_eq!(fs::read_dir(&path).unwrap().count(), 2);
        fs::remove_file(file).unwrap();
        fs::remove_file(checksum).unwrap();
        fs::remove_dir(path).unwrap();
        result
    }

    fn inspect_fixture(data: &[u8]) -> Result<SnapshotPreview, InspectError> {
        with_fixture(data, |file, checksum| {
            preview_snapshot(file, checksum, &b"10".repeat(32))
        })
    }

    #[test]
    fn lists_authenticated_targets_from_v5_deflated_manifest() {
        let preview = inspect_fixture(include_bytes!("../fixtures/v5-preview.enc")).unwrap();
        assert_eq!(preview.device, "Test device");
        assert_eq!(preview.targets.len(), 1);
        assert_eq!(preview.targets[0].name, "Kart 日本語");
        assert_eq!(preview.targets[0].archive, "targets/0000-fixture.tar.gz");
    }

    #[test]
    fn rejects_authenticated_archive_with_unsafe_member_name() {
        assert!(matches!(
            inspect_fixture(include_bytes!("../fixtures/v5-unsafe-archive.enc")),
            Err(InspectError::InvalidArchive)
        ));
    }

    #[test]
    fn verifies_embedded_digests_separately_from_envelope_authentication() {
        with_fixture(
            include_bytes!("../fixtures/v5-preview.enc"),
            |file, checksum| {
                assert!(verify_target_archives(file, checksum, &b"10".repeat(32)).is_ok());
            },
        );
        with_fixture(
            include_bytes!("../fixtures/v5-unmatched-inner-digest.enc"),
            |file, checksum| {
                let key = b"10".repeat(32);
                assert!(preview_snapshot(file, checksum, &key).is_ok());
                assert!(matches!(
                    verify_target_archives(file, checksum, &key),
                    Err(InspectError::InvalidSaveArchive)
                ));
            },
        );
    }

    #[test]
    fn inspects_v5_file_payload_and_rejects_traversal_with_a_valid_digest() {
        let key = b"10".repeat(32);
        with_fixture(
            include_bytes!("../fixtures/v5-file-payload.enc"),
            |file, checksum| {
                let preview = inspect_target_payloads(file, checksum, &key).unwrap();
                assert_eq!(
                    preview.targets[0].payload,
                    Some(crate::PayloadSummary {
                        files: 1,
                        file_bytes: 18,
                        requires_paired_restore: false,
                    })
                );
            },
        );
        with_fixture(
            include_bytes!("../fixtures/v5-unsafe-payload.enc"),
            |file, checksum| {
                assert!(verify_target_archives(file, checksum, &key).is_ok());
                assert!(matches!(
                    inspect_target_payloads(file, checksum, &key),
                    Err(InspectError::InvalidPayload)
                ));
            },
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_preview_compares_selected_config_without_showing_its_key() {
        use std::os::windows::ffi::OsStrExt;
        with_fixture(
            include_bytes!("../fixtures/v5-preview.enc"),
            |snapshot, checksum| {
                let config = snapshot.with_file_name("config.json");
                let mut original = b"\xef\xbb\xbf".to_vec();
                original.extend(br#"{"config_version":5,"cloud":{"recovery_key":"never display this fixture"},"path_overrides":{"dolphin:fixture":"D:/Fixture Saves/Kart.sav"}}"#);
                fs::write(&config, &original).unwrap();
                let wide = |path: &Path| path.as_os_str().encode_wide().collect::<Vec<_>>();
                let (snapshot, checksum, config_path) =
                    (wide(snapshot), wide(checksum), wide(&config));
                let key = b"10".repeat(32);
                let mut output = [0; 4096];
                let code = unsafe {
                    crate::saveborne_preview_snapshot(
                        snapshot.as_ptr(),
                        snapshot.len(),
                        checksum.as_ptr(),
                        checksum.len(),
                        key.as_ptr(),
                        key.len(),
                        config_path.as_ptr(),
                        config_path.len(),
                        0,
                        output.as_mut_ptr(),
                        output.len(),
                    )
                };
                assert_eq!(fs::read(&config).unwrap(), original);
                fs::remove_file(config).unwrap();
                assert_eq!(code, 0);
                let text = String::from_utf16(
                    &output[..output.iter().position(|&value| value == 0).unwrap()],
                )
                .unwrap();
                assert!(text.contains("Kart 日本語"));
                assert!(text.contains("Override needs review: D:/Fixture Saves/Kart.sav"));
                assert!(!text.contains("never display this fixture"));
            },
        );
    }
}
