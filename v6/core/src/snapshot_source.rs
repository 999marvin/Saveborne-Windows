//! Source enumeration and stable, read-only tar capture for local snapshots.
use crate::discovery_fs::{
    checked_local_path, checked_metadata, is_redirect, path_key, relative_name,
};
use crate::snapshot::{BackupError, BackupSource};
use flate2::{Compression, write::GzEncoder};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct SourceEntry {
    pub path: PathBuf,
    pub archive_path: String,
    pub directory: bool,
    pub size: u64,
}

fn cancelled(cancel: &AtomicBool) -> Result<(), BackupError> {
    if cancel.load(Ordering::Relaxed) {
        Err(BackupError::Cancelled)
    } else {
        Ok(())
    }
}

pub(crate) fn source_entries(
    source: &BackupSource,
    cancel: &AtomicBool,
) -> Result<Vec<SourceEntry>, BackupError> {
    checked_local_path(&source.path).map_err(|_| BackupError::UnsafePath)?;
    let metadata = checked_metadata(&source.path)
        .map_err(|_| BackupError::UnsafePath)?
        .ok_or(BackupError::InvalidSource)?;
    let file = source.kind == "FILE";
    if !(file && metadata.is_file() || source.kind == "DIR" && metadata.is_dir()) {
        return Err(BackupError::InvalidSource);
    }
    let mut pending = vec![source.path.clone()];
    let mut entries = Vec::new();
    let mut names = HashSet::new();
    let mut bytes = 0u64;
    while let Some(path) = pending.pop() {
        cancelled(cancel)?;
        if entries.len() >= 100_000 {
            return Err(BackupError::SizeLimit);
        }
        let metadata = checked_metadata(&path)
            .map_err(|_| BackupError::UnsafePath)?
            .ok_or(BackupError::SourceChanged)?;
        if is_redirect(&metadata) || !(metadata.is_file() || metadata.is_dir()) {
            return Err(BackupError::UnsafePath);
        }
        let relative = if file {
            path.file_name()
                .and_then(|name| name.to_str())
                .filter(|name| crate::payload::windows_component(name))
                .ok_or(BackupError::UnsafePath)?
                .to_owned()
        } else if path == source.path {
            String::new()
        } else {
            relative_name(&path, &source.path).ok_or(BackupError::UnsafePath)?
        };
        let archive_path = if relative.is_empty() {
            "payload".into()
        } else {
            format!("payload/{relative}")
        };
        if archive_path.len() > 1024 || !names.insert(archive_path.to_lowercase()) {
            return Err(BackupError::UnsafePath);
        }
        if metadata.is_file() {
            bytes = bytes
                .checked_add(metadata.len())
                .filter(|&value| value <= crate::MAX_PACKAGE_SIZE)
                .ok_or(BackupError::SizeLimit)?;
        } else {
            let mut children = Vec::new();
            for entry in std::fs::read_dir(&path).map_err(|_| BackupError::Io)? {
                cancelled(cancel)?;
                let entry = entry.map_err(|_| BackupError::Io)?;
                if children.len() + pending.len() + entries.len() >= 100_000 {
                    return Err(BackupError::SizeLimit);
                }
                let metadata = entry.metadata().map_err(|_| BackupError::Io)?;
                if is_redirect(&metadata) {
                    return Err(BackupError::UnsafePath);
                }
                children.push(entry.path());
            }
            children.sort();
            pending.extend(children.into_iter().rev());
        }
        entries.push(SourceEntry {
            path,
            archive_path,
            directory: metadata.is_dir(),
            size: if metadata.is_file() {
                metadata.len()
            } else {
                0
            },
        });
    }
    Ok(entries)
}

pub(crate) fn open_source(path: &Path) -> Result<File, BackupError> {
    checked_local_path(path).map_err(|_| BackupError::UnsafePath)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1).custom_flags(0x00200000); // READ sharing only; OPEN_REPARSE_POINT
    }
    let file = options.open(path).map_err(|_| BackupError::Io)?;
    let metadata = file.metadata().map_err(|_| BackupError::Io)?;
    if !metadata.is_file() || is_redirect(&metadata) {
        return Err(BackupError::UnsafePath);
    }
    Ok(file)
}

struct HashedReader<'a> {
    file: File,
    hash: Sha256,
    cancel: &'a AtomicBool,
    signature: Option<&'a mut Sha256>,
}
impl Read for HashedReader<'_> {
    fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("Backup cancelled"));
        }
        let count = self.file.read(output)?;
        self.hash.update(&output[..count]);
        if let Some(signature) = &mut self.signature {
            signature.update(&output[..count]);
        }
        Ok(count)
    }
}

pub(crate) type Fingerprints = BTreeMap<String, (u64, [u8; 32])>;
pub(crate) struct CapturedSource {
    pub fingerprints: Fingerprints,
    pub signature: String,
    pub source_modified_unix: Option<u64>,
}

pub(crate) fn archive_source(
    source: &BackupSource,
    output: impl Write,
    cancel: &AtomicBool,
) -> Result<CapturedSource, BackupError> {
    let mut entries = source_entries(source, cancel)?;
    entries.sort_by(|a, b| a.archive_path.cmp(&b.archive_path));
    let mut signature = Sha256::new();
    signature.update(if source.kind == "FILE" {
        b"FILE\0".as_slice()
    } else {
        b"DIR\0".as_slice()
    });
    let gzip = GzEncoder::new(output, Compression::default());
    let mut archive = tar::Builder::new(gzip);
    let mut fingerprints = BTreeMap::new();
    let mut source_modified_unix = Some(0u64);
    for entry in entries {
        cancelled(cancel)?;
        let mut header = tar::Header::new_gnu();
        header.set_mode(if entry.directory { 0o700 } else { 0o600 });
        header.set_mtime(0);
        header.set_size(entry.size);
        header.set_entry_type(if entry.directory {
            tar::EntryType::Directory
        } else {
            if source.kind == "DIR" {
                signature.update(
                    entry
                        .archive_path
                        .strip_prefix("payload/")
                        .ok_or(BackupError::UnsafePath)?
                        .as_bytes(),
                );
                signature.update(b"\0");
                signature.update(entry.size.to_string().as_bytes());
                signature.update(b"\0");
            }
            tar::EntryType::Regular
        });
        header.set_cksum();
        if entry.directory {
            archive
                .append_data(&mut header, &entry.archive_path, std::io::empty())
                .map_err(|_| BackupError::Io)?;
            fingerprints.insert(entry.archive_path, (0, [0; 32]));
        } else {
            let file = open_source(&entry.path)?;
            let modified=file.metadata().ok().and_then(|m|m.modified().ok()).and_then(|t|t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d|d.as_secs());
            source_modified_unix=source_modified_unix.zip(modified).map(|(a,b)|a.max(b));
            if let Some(stamp)=modified {header.set_mtime(stamp);header.set_cksum();}
            if file.metadata().map_err(|_| BackupError::Io)?.len() != entry.size {
                return Err(BackupError::SourceChanged);
            }
            let mut reader = HashedReader {
                file,
                hash: Sha256::new(),
                cancel,
                signature: Some(&mut signature),
            };
            archive
                .append_data(&mut header, &entry.archive_path, &mut reader)
                .map_err(|_| {
                    if cancel.load(Ordering::Relaxed) {
                        BackupError::Cancelled
                    } else {
                        BackupError::Io
                    }
                })?;
            let mut extra = [0; 1];
            if reader.read(&mut extra).map_err(|_| BackupError::Io)? != 0 {
                return Err(BackupError::SourceChanged);
            }
            fingerprints.insert(
                entry.archive_path,
                (entry.size, reader.hash.finalize().into()),
            );
        }
    }
    archive
        .into_inner()
        .map_err(|_| BackupError::Io)?
        .finish()
        .map_err(|_| BackupError::Io)?
        .flush()
        .map_err(|_| BackupError::Io)?;
    Ok(CapturedSource {
        fingerprints,
        signature: format!("{:x}", signature.finalize()),
        source_modified_unix:source_modified_unix.filter(|v|*v>0),
    })
}

pub(crate) fn verify_source(
    source: &BackupSource,
    expected: &Fingerprints,
    cancel: &AtomicBool,
) -> Result<(), BackupError> {
    let entries = source_entries(source, cancel)?;
    if entries.len() != expected.len() {
        return Err(BackupError::SourceChanged);
    }
    let mut buffer = vec![0; 128 * 1024];
    for entry in entries {
        cancelled(cancel)?;
        let Some((size, digest)) = expected.get(&entry.archive_path) else {
            return Err(BackupError::SourceChanged);
        };
        if *size != entry.size {
            return Err(BackupError::SourceChanged);
        }
        if entry.directory {
            if *digest != [0; 32] {
                return Err(BackupError::SourceChanged);
            }
            continue;
        }
        let mut reader = HashedReader {
            file: open_source(&entry.path)?,
            hash: Sha256::new(),
            cancel,
            signature: None,
        };
        let mut count = 0u64;
        loop {
            let read = reader.read(&mut buffer).map_err(|_| BackupError::Io)?;
            if read == 0 {
                break;
            }
            count += read as u64;
        }
        if count != *size || <[u8; 32]>::from(reader.hash.finalize()) != *digest {
            return Err(BackupError::SourceChanged);
        }
    }
    Ok(())
}

pub(crate) fn store_outside_sources(
    store: &Path,
    sources: &[BackupSource],
) -> Result<(), BackupError> {
    checked_local_path(store).map_err(|_| BackupError::UnsafePath)?;
    let destination = path_key(store);
    for source in sources {
        let root = if source.kind == "FILE" {
            source.path.parent().ok_or(BackupError::UnsafePath)?
        } else {
            &source.path
        };
        let root = path_key(root);
        if destination.starts_with(&root) {
            return Err(BackupError::UnsafePath);
        }
    }
    Ok(())
}
