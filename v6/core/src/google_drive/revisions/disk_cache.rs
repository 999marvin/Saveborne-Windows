//! Optional ciphertext cache, never an authenticated history observation.
//! Exact fresh metadata selects bytes; every hit still passes digest and AEAD.
use super::*;
use crate::discovery_fs::{checked_local_path, checked_metadata};

pub(super) struct DiskReadCache {
    root: PathBuf,
    budget: Option<(u64, usize)>,
}
impl DiskReadCache {
    pub(super) fn for_profile(parent: &Path) -> Self {
        Self {
            root: parent.join("HistoryCache-v1"),
            budget: None,
        }
    }
    fn path(&self, route: &CloudSyncRoute, file: &DriveFile) -> Option<PathBuf> {
        // A metadata change, even version-only, requires a new provider read.
        if !file.sha256_checksum.as_deref().is_some_and(revision_id) {
            return None;
        }
        let metadata = crate::native_json::json_bytes(&(route, file), JSON_LIMIT as usize).ok()?;
        let mut hash = Sha256::new();
        hash.update(b"saveborne-history-read-cache-v1\0");
        hash.update(metadata);
        Some(self.root.join(format!("{:x}.enc", hash.finalize())))
    }
    pub(super) fn read(
        &self,
        route: &CloudSyncRoute,
        file: &DriveFile,
        key: &[u8],
    ) -> Option<CloudRevision> {
        let path = self.path(route, file)?;
        let size = doc_size(file).ok()?;
        let mut bytes = Vec::new();
        crate::snapshot_source::open_source(&path)
            .ok()?
            .take(size + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        authenticate_revision(&bytes, route, file, key).ok()
    }
    pub(super) fn begin_observation(&mut self, cancel: &AtomicBool) -> Option<File> {
        // A nonblocking, cache-only lease bounds concurrent writers. Readers do
        // not wait for it; an occupied lease only disables this observation's
        // optional writes. The caller drops it on every observation exit.
        self.budget = Some((HISTORY_TRANSFER_LIMIT, FILE_LIMIT));
        check(cancel).ok()?;
        let scan = || -> Option<(File, u64, usize)> {
            checked_local_path(&self.root).ok()?;
            if checked_metadata(&self.root).ok()?.is_none() {
                let _ = crate::snapshot::private_directory(&self.root, false);
            }
            if !checked_metadata(&self.root).ok()??.is_dir() {
                return None;
            }
            let path = self.root.join("writer.lock");
            checked_local_path(&path).ok()?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create(true).truncate(false);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                options.share_mode(3).custom_flags(0x00200000);
            }
            check(cancel).ok()?;
            let lease = options.open(&path).ok()?;
            let metadata = lease.metadata().ok()?;
            if !metadata.is_file()
                || metadata.len() != 0
                || crate::discovery_fs::is_redirect(&metadata)
            {
                return None;
            }
            lease.try_lock().ok()?;
            let mut bytes = 0u64;
            let mut count = 0usize;
            for entry in std::fs::read_dir(&self.root).ok()? {
                check(cancel).ok()?;
                let entry = entry.ok()?;
                if entry.file_name() == "writer.lock" {
                    continue;
                }
                if count >= FILE_LIMIT {
                    return None;
                }
                // This only counts capacity. Validate the root once and inspect
                // each leaf without following redirects; actual reads/writes
                // independently validate their complete path.
                let metadata = std::fs::symlink_metadata(entry.path()).ok()?;
                if !metadata.is_file() || crate::discovery_fs::is_redirect(&metadata) {
                    return None;
                }
                bytes = bytes.checked_add(metadata.len())?;
                if bytes > HISTORY_TRANSFER_LIMIT {
                    return None;
                }
                count += 1;
            }
            Some((lease, bytes, count))
        };
        let (lease, bytes, count) = scan()?;
        self.budget = Some((bytes, count));
        Some(lease)
    }
    fn capacity(&self, size: u64) -> bool {
        self.budget.is_some_and(|(bytes, count)| {
            count <= FILE_LIMIT - 2 && size <= HISTORY_TRANSFER_LIMIT.saturating_sub(bytes)
        })
    }
    pub(super) fn remember(&mut self, route: &CloudSyncRoute, file: &DriveFile, bytes: &[u8]) {
        let Some(path) = self.path(route, file) else {
            return;
        };
        if bytes.len() as u64 != doc_size(file).unwrap_or(0)
            || file.sha256_checksum.as_deref()
                != Some(format!("{:x}", Sha256::digest(bytes)).as_str())
            || !self.capacity(bytes.len() as u64)
        {
            return;
        }
        let mut nonce = [0; 16];
        if getrandom::getrandom(&mut nonce).is_err() {
            return;
        }
        let stage = self
            .root
            .join(format!("read-{:032x}.pending", u128::from_le_bytes(nonce)));
        let Ok(mut output) = crate::snapshot::create_file(&stage) else {
            return;
        };
        let pending = PendingCiphertext(stage);
        // Conservatively reserve the full requested bytes and both possible
        // names, including a failed write or a staging name that cannot unlink.
        if let Some((used, count)) = self.budget.as_mut() {
            *used += bytes.len() as u64;
            *count += 2;
        }
        let complete = output
            .write_all(bytes)
            .and_then(|_| output.sync_all())
            .is_ok();
        drop(output);
        if !complete || checked_local_path(&path).is_err() {
            return;
        }
        // Publish only our complete create-new file. A hard-link publication is
        // atomic and refuses an occupied name on Windows and Linux. Dropping the
        // private staging name leaves one immutable cache file, without replacing
        // a racing creator or modifying any existing file's contents.
        let _ = std::fs::hard_link(&pending.0, &path);
    }
}
struct PendingCiphertext(PathBuf);
impl Drop for PendingCiphertext {
    fn drop(&mut self) {
        if checked_metadata(&self.0)
            .ok()
            .flatten()
            .is_some_and(|m| m.is_file())
        {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}
