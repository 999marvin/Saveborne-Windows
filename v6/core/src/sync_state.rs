//! V5 content identities and peer-scoped three-way decisions. No filesystem writes.
use crate::snapshot_source::{Fingerprints, open_source, source_entries, verify_source};
use crate::{BackupError, BackupSource};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncAction {
    NoSave,
    Identical,
    Send,
    Receive,
    Conflict,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncStateError {
    InvalidState,
    InvalidSignature,
    UnverifiedCompletion,
    Io,
}

#[derive(Default, Serialize, Deserialize)]
pub struct SyncBaselines {
    #[serde(default)]
    last_sync: BTreeMap<String, Value>,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
fn valid_signature(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn valid_peer(value: &str) -> bool {
    value.strip_prefix("trusted:").is_some_and(valid_signature)
}

impl SyncBaselines {
    pub fn import_v5(path: &Path) -> Result<Self, SyncStateError> {
        let mut bytes = Zeroizing::new(Vec::new());
        open_source(path)
            .map_err(|_| SyncStateError::Io)?
            .take(2 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| SyncStateError::Io)?;
        if bytes.len() > 2 * 1024 * 1024 {
            return Err(SyncStateError::InvalidState);
        }
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
        let value = crate::configuration::strict_json::parse(bytes)
            .map_err(|_| SyncStateError::InvalidState)?;
        let state: Self =
            serde_json::from_value(value).map_err(|_| SyncStateError::InvalidState)?;
        if state.last_sync.len() > 5000 {
            return Err(SyncStateError::InvalidState);
        }
        Ok(state)
    }

    pub fn plan(
        &self,
        id: &str,
        peer: &str,
        local: Option<&str>,
        remote: Option<&str>,
    ) -> Result<SyncAction, SyncStateError> {
        if !valid_peer(peer) || id.is_empty() {
            return Err(SyncStateError::InvalidState);
        }
        if local.into_iter().chain(remote).any(|s| !valid_signature(s)) {
            return Err(SyncStateError::InvalidSignature);
        }
        let record = self.last_sync.get(id);
        let base = record
            .filter(|r| r["peer"].as_str() == Some(peer))
            .and_then(|r| r["signature"].as_str())
            .filter(|s| valid_signature(s));
        Ok(match (local, remote) {
            (None, None) => SyncAction::NoSave,
            (Some(_), None) => SyncAction::Send,
            (None, Some(_)) => SyncAction::Receive,
            (Some(local), Some(remote)) if local == remote => SyncAction::Identical,
            (Some(local), Some(remote)) => match base {
                Some(base) if remote == base && local != base => SyncAction::Send,
                Some(base) if local == base && remote != base => SyncAction::Receive,
                _ => SyncAction::Conflict,
            },
        })
    }

    /// Only call after authenticated transfer + destination verification. A
    /// changed source, partial transfer or divergent destination cannot advance
    /// the common baseline. Timestamps never select a synchronization direction.
    pub fn record_verified(
        &mut self,
        id: &str,
        peer: &str,
        expected_source: &str,
        observed_source: &str,
        observed_destination: &str,
        at: &str,
    ) -> Result<(), SyncStateError> {
        if id.is_empty()
            || id.len() > 1024
            || !valid_peer(peer)
            || at.len() > 256
            || at.chars().any(char::is_control)
        {
            return Err(SyncStateError::InvalidState);
        }
        if !valid_signature(expected_source)
            || expected_source != observed_source
            || expected_source != observed_destination
        {
            return Err(SyncStateError::UnverifiedCompletion);
        }
        if !self.last_sync.contains_key(id) && self.last_sync.len() >= 5000 {
            return Err(SyncStateError::InvalidState);
        }
        let record = self.last_sync.entry(id.into()).or_insert_with(|| json!({}));
        if !record.is_object() {
            return Err(SyncStateError::InvalidState);
        }
        record["signature"] = json!(expected_source);
        record["peer"] = json!(peer);
        record["at"] = json!(at);
        Ok(())
    }
}

/// Byte-for-byte V5 hash algorithm for interoperable common baselines. Unlike
/// V5's best-effort walk, unreadable/redirected/changing data fails closed.
pub fn legacy_content_signature(
    source: &BackupSource,
    cancel: &AtomicBool,
) -> Result<String, BackupError> {
    let mut entries = source_entries(source, cancel)?;
    entries.sort_by(|a, b| a.archive_path.cmp(&b.archive_path));
    let mut signature = Sha256::new();
    signature.update(if source.kind == "FILE" {
        b"FILE\0".as_slice()
    } else {
        b"DIR\0".as_slice()
    });
    let mut expected = Fingerprints::new();
    let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
    for entry in entries {
        if cancel.load(Ordering::Relaxed) {
            return Err(BackupError::Cancelled);
        }
        if entry.directory {
            expected.insert(entry.archive_path, (0, [0; 32]));
            continue;
        }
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
        let mut reader = open_source(&entry.path)?;
        let mut digest = Sha256::new();
        let mut size = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(BackupError::Cancelled);
            }
            let count = reader.read(&mut buffer).map_err(|_| BackupError::Io)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            signature.update(&buffer[..count]);
            digest.update(&buffer[..count]);
        }
        if size != entry.size {
            return Err(BackupError::SourceChanged);
        }
        expected.insert(entry.archive_path, (size, digest.finalize().into()));
    }
    verify_source(source, &expected, cancel)?;
    Ok(format!("{:x}", signature.finalize()))
}

#[cfg(test)]
mod tests;
