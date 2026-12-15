//! Explicit V5 LAN compatibility. The bearer-token protocol is plaintext HTTP;
//! transport proof authenticates a peer but does not provide TLS confidentiality.
use crate::{LanError, PairedPeer, PayloadSummary, PinnedLanEndpoint};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

pub enum LegacyLanAccess {
    AllowCleartextCredentials,
}
pub struct VerifiedLanSession<'a> {
    endpoint: &'a PinnedLanEndpoint,
    peer: &'a PairedPeer,
}
#[derive(Clone, Deserialize)]
pub struct RemoteTarget {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub emulator: String,
    #[serde(default)]
    pub title_id: String,
    pub kind: String,
    pub exists: bool,
    pub size: u64,
    pub signature: Option<String>,
}
pub struct DownloadLimits {
    pub compressed_bytes: u64,
    pub expanded_bytes: u64,
}
impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            compressed_bytes: 512 * 1024 * 1024,
            expanded_bytes: 512 * 1024 * 1024,
        }
    }
}
pub struct VerifiedArchive {
    #[cfg_attr(not(any(test, feature = "experimental-restore")), allow(dead_code))]
    pub(crate) file: File,
    path: PathBuf,
    target: RemoteTarget,
    payload: PayloadSummary,
    bytes: u64,
    sha256: [u8; 32],
    #[cfg_attr(not(any(test, feature = "experimental-restore")), allow(dead_code))]
    expanded_limit: u64,
}
impl VerifiedArchive {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn target(&self) -> &RemoteTarget {
        &self.target
    }
    pub fn payload(&self) -> &PayloadSummary {
        &self.payload
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }
    #[cfg(any(test, feature = "experimental-restore"))]
    pub(crate) fn stage_into(&mut self, stage: &Path) -> Result<(), LanError> {
        use std::io;
        struct Hashed<R> {
            inner: R,
            digest: Sha256,
        }
        impl<R: Read> Read for Hashed<R> {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let count = self.inner.read(out)?;
                self.digest.update(&out[..count]);
                Ok(count)
            }
        }
        self.file.rewind().map_err(|_| LanError::FileAccess)?;
        let mut reader = Hashed {
            inner: &mut self.file,
            digest: Sha256::new(),
        };
        let result = crate::payload::extract_payload(
            &mut reader,
            &self.target.kind,
            stage,
            self.expanded_limit,
        );
        let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
        while reader
            .read(&mut buffer)
            .map_err(|_| LanError::InvalidArchive)?
            != 0
        {}
        if <[u8; 32]>::from(reader.digest.finalize()) != self.sha256 {
            return Err(LanError::InvalidArchive);
        }
        result.map_err(|_| LanError::InvalidArchive)?;
        Ok(())
    }
}
fn cancelled(cancel: &AtomicBool) -> Result<(), LanError> {
    if cancel.load(Ordering::Relaxed) {
        Err(LanError::Cancelled)
    } else {
        Ok(())
    }
}
pub(crate) fn valid_target(t: &RemoteTarget) -> bool {
    !t.id.is_empty()
        && t.id.len() <= 1024
        && !t.id.chars().any(char::is_control)
        && t.name.len() <= 4096
        && t.emulator.len() <= 256
        && t.title_id.len() <= 128
        && matches!(t.kind.as_str(), "FILE" | "DIR")
        && t.size <= crate::MAX_PACKAGE_SIZE
        && match (t.exists, t.signature.as_deref()) {
            (true, Some(s)) => s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()),
            (false, None) => true,
            _ => false,
        }
}
fn escape_id(id: &str) -> String {
    let mut result = String::new();
    for b in id.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            result.push(b as char);
        } else {
            result.push_str(&format!("%{b:02X}"));
        }
    }
    result
}
impl PinnedLanEndpoint {
    pub fn legacy_session<'a>(
        &'a self,
        peer: &'a PairedPeer,
        _policy: LegacyLanAccess,
    ) -> Result<VerifiedLanSession<'a>, LanError> {
        self.authenticate(peer)?;
        Ok(VerifiedLanSession {
            endpoint: self,
            peer,
        })
    }
}
impl VerifiedLanSession<'_> {
    pub fn trusted_peer_key(&self) -> String {
        self.peer.trusted_key()
    }
    pub fn targets(&self) -> Result<Vec<RemoteTarget>, LanError> {
        let mut response = self.endpoint.response(
            "GET",
            "/api/targets",
            &[],
            &[("X-Marvin-Token", &self.peer.token)],
            1024 * 1024,
        )?;
        if response.status != 200 {
            return Err(LanError::Rejected);
        }
        let mut bytes = Zeroizing::new(Vec::new());
        response
            .body
            .read_to_end(&mut bytes)
            .map_err(|_| LanError::Network)?;
        #[derive(Deserialize)]
        struct Inventory {
            ok: bool,
            targets: Vec<RemoteTarget>,
        }
        let value = crate::configuration::strict_json::parse(&bytes)
            .map_err(|_| LanError::InvalidResponse)?;
        let inventory: Inventory =
            serde_json::from_value(value).map_err(|_| LanError::InvalidResponse)?;
        let mut ids = HashSet::new();
        if !inventory.ok
            || inventory.targets.len() > 5000
            || inventory
                .targets
                .iter()
                .any(|t| !valid_target(t) || !ids.insert(&t.id))
        {
            return Err(LanError::InvalidResponse);
        }
        Ok(inventory.targets)
    }

    /// Downloads into a new owned spool file only. No live save is written.
    /// Failed/incomplete files are retained; only a verified receipt authorizes
    /// further staging. Source paths supplied by a peer are never accepted.
    pub fn download_archive(
        &self,
        target: &RemoteTarget,
        directory: &Path,
        limits: DownloadLimits,
        cancel: &AtomicBool,
    ) -> Result<VerifiedArchive, LanError> {
        cancelled(cancel)?;
        if !valid_target(target)
            || !target.exists
            || limits.compressed_bytes == 0
            || limits.expanded_bytes == 0
            || limits.compressed_bytes > crate::MAX_PACKAGE_SIZE
            || limits.expanded_bytes > crate::MAX_PACKAGE_SIZE
        {
            return Err(LanError::InvalidResponse);
        }
        crate::discovery_fs::checked_local_path(directory).map_err(|_| LanError::FileAccess)?;
        if !std::fs::metadata(directory).is_ok_and(|m| m.is_dir()) {
            return Err(LanError::FileAccess);
        }
        let mut response = self.endpoint.response(
            "GET",
            &format!("/api/target/{}/archive", escape_id(&target.id)),
            &[],
            &[
                ("X-Marvin-Token", &self.peer.token),
                ("X-Marvin-Automatic-Sync", "0"),
            ],
            limits.compressed_bytes,
        )?;
        if response.status != 200 {
            return Err(LanError::Rejected);
        }
        let checksum = response
            .headers
            .get("x-marvin-sha256")
            .filter(|v| v.len() == 64)
            .ok_or(LanError::InvalidArchive)?;
        let expected =
            crate::parse_checksum(checksum.as_bytes()).map_err(|_| LanError::InvalidArchive)?;
        cancelled(cancel)?;
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| LanError::FileAccess)?;
        let name = format!(
            "incoming-{}.tar.gz",
            nonce.iter().map(|b| format!("{b:02x}")).collect::<String>()
        );
        let path = directory.join(name);
        let mut file = crate::snapshot::create_file(&path).map_err(|_| LanError::FileAccess)?;
        let mut digest = Sha256::new();
        let mut bytes = 0u64;
        let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
        loop {
            cancelled(cancel)?;
            let count = response
                .body
                .read(&mut buffer)
                .map_err(|_| LanError::Network)?;
            if count == 0 {
                break;
            }
            file.write_all(&buffer[..count])
                .map_err(|_| LanError::FileAccess)?;
            digest.update(&buffer[..count]);
            bytes += count as u64;
        }
        if bytes != response.length || <[u8; 32]>::from(digest.finalize()) != expected {
            return Err(LanError::InvalidArchive);
        }
        file.sync_all().map_err(|_| LanError::FileAccess)?;
        file.rewind().map_err(|_| LanError::FileAccess)?;
        let payload = crate::payload::inspect_payload_with_limit(
            &mut file,
            &target.kind,
            limits.expanded_bytes,
        )
        .map_err(|_| LanError::InvalidArchive)?;
        cancelled(cancel)?;
        file.rewind().map_err(|_| LanError::FileAccess)?;
        Ok(VerifiedArchive {
            file,
            path,
            target: target.clone(),
            payload,
            bytes,
            sha256: expected,
            expanded_limit: limits.expanded_bytes,
        })
    }
}
#[cfg(test)]
mod tests;
