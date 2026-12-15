//! Export the existing recovery identity into an exclusively created private
//! file. The native host owns destination creation, ACLs and ancestor pinning.
use crate::{ConfigurationError, ConfigurationStore};
use serde::Serialize;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryExportError {
    ConsentRequired,
    Configuration(ConfigurationError),
    InvalidDestination,
    FileAccess,
    Verification,
    /// The file is complete and verified. Keep it even if recording the receipt
    /// fails; never overwrite it or generate a replacement key.
    VerifiedFileProfileCommit(ConfigurationError),
}
impl From<ConfigurationError> for RecoveryExportError {
    fn from(value: ConfigurationError) -> Self {
        Self::Configuration(value)
    }
}
#[derive(Serialize)]
pub struct RecoveryExportResult {
    pub bytes: u64,
    pub profile_sequence: u64,
}

/// Destination must be a NEW empty owner-only ordinary file, held exclusively
/// with pinned ancestors for this entire call. This function never creates,
/// replaces, deletes or truncates a path. No recovery bytes leave the file API.
pub fn export_profile_recovery_key(
    parent: &Path,
    profile_key: &[u8],
    destination: &mut File,
    consent: bool,
) -> Result<RecoveryExportResult, RecoveryExportError> {
    export_with_hook(parent, profile_key, destination, consent, &mut || {})
}
fn export_with_hook(
    parent: &Path,
    profile_key: &[u8],
    destination: &mut File,
    consent: bool,
    verified: &mut dyn FnMut(),
) -> Result<RecoveryExportResult, RecoveryExportError> {
    if !consent {
        return Err(RecoveryExportError::ConsentRequired);
    }
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let key = config.backup_key()?;
    let normalized = crate::normalize_key(&key).map_err(|_| ConfigurationError::InvalidKey)?;
    let metadata = destination
        .metadata()
        .map_err(|_| RecoveryExportError::FileAccess)?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(RecoveryExportError::InvalidDestination);
    }
    let mut text = Zeroizing::new([0u8; 65]);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for (i, b) in normalized.iter().enumerate() {
        text[i * 2] = HEX[(b >> 4) as usize];
        text[i * 2 + 1] = HEX[(b & 15) as usize];
    }
    text[64] = b'\n';
    destination
        .seek(SeekFrom::Start(0))
        .map_err(|_| RecoveryExportError::FileAccess)?;
    destination
        .write_all(text.as_ref())
        .map_err(|_| RecoveryExportError::FileAccess)?;
    destination
        .sync_all()
        .map_err(|_| RecoveryExportError::FileAccess)?;
    destination
        .seek(SeekFrom::Start(0))
        .map_err(|_| RecoveryExportError::FileAccess)?;
    let mut readback = Zeroizing::new([0u8; 65]);
    destination
        .read_exact(readback.as_mut())
        .map_err(|_| RecoveryExportError::Verification)?;
    if destination
        .metadata()
        .map_err(|_| RecoveryExportError::Verification)?
        .len()
        != 65
        || !bool::from(text.as_ref().ct_eq(readback.as_ref()))
    {
        return Err(RecoveryExportError::Verification);
    }
    verified();
    config
        .record_recovery_key_export()
        .map_err(RecoveryExportError::VerifiedFileProfileCommit)?;
    let saved = store
        .save(&config, profile_key, Some(&revision))
        .map_err(RecoveryExportError::VerifiedFileProfileCommit)?;
    Ok(RecoveryExportResult {
        bytes: 65,
        profile_sequence: saved.sequence,
    })
}

#[cfg(windows)]
/// # Safety
/// Independent readable profile/key buffers, writable output of 4096..=65536
/// UTF-16 units. Host pins profile and destination ancestors. File is a live,
/// synchronous READ/WRITE handle to an exclusively CREATE_NEW, single-link,
/// owner-only, non-reparse ordinary file, held until return. Rust borrows it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_export_recovery_key(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    file: *mut std::ffi::c_void,
    consent: u32,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if consent != 1 {
        return 60;
    }
    if key.is_null() || key_len != 64 || file.is_null() || file as isize == -1 {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    use std::os::windows::io::FromRawHandle;
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        export_profile_recovery_key(Path::new(&parent), &key, &mut file, true)
    })) {
        Ok(Ok(result)) => match crate::native_json::utf16_result(&result, capacity) {
            Ok(text) => {
                unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
                0
            }
            Err(_) => 65, // File verified, receipt already recorded; no secret output.
        },
        Ok(Err(RecoveryExportError::ConsentRequired)) => 60,
        Ok(Err(RecoveryExportError::Configuration(e))) => crate::profile_ffi::status(e),
        Ok(Err(RecoveryExportError::InvalidDestination)) => 62,
        Ok(Err(RecoveryExportError::FileAccess)) => 63,
        Ok(Err(RecoveryExportError::Verification)) => 64,
        Ok(Err(RecoveryExportError::VerifiedFileProfileCommit(_))) => 65,
        Err(_) => 7,
    }
}

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryConfirmationError {
    ConsentRequired,
    Configuration(ConfigurationError),
    FileAccess,
    InvalidFile,
    KeyMismatch,
    MatchedFileProfileCommit(ConfigurationError),
}
impl From<ConfigurationError> for RecoveryConfirmationError {
    fn from(e: ConfigurationError) -> Self {
        Self::Configuration(e)
    }
}
#[derive(Serialize)]
pub struct RecoveryConfirmationResult {
    pub matched: bool,
    pub profile_sequence: u64,
}
pub(crate) fn key_file_text(bytes: &[u8]) -> Result<Zeroizing<Vec<u8>>, RecoveryConfirmationError> {
    let mut text = Zeroizing::new(Vec::new());
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        if bytes.len() % 2 != 0 {
            return Err(RecoveryConfirmationError::InvalidFile);
        }
        let little = bytes[0] == 0xff;
        for pair in bytes[2..].chunks_exact(2) {
            let unit = if little {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            };
            if unit > 127 {
                return Err(RecoveryConfirmationError::InvalidFile);
            }
            text.push(unit as u8);
        }
    } else {
        text.extend_from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes));
    }
    if text
        .iter()
        .any(|b| !b.is_ascii_hexdigit() && !b.is_ascii_whitespace() && *b != b'-')
    {
        return Err(RecoveryConfirmationError::InvalidFile);
    }
    Ok(text)
}
/// Verify an explicitly chosen existing key file against the profile's current
/// key. Never imports/replaces/exports a key, writes a source file or reveals it.
/// Host holds an ordinary read-only file and ancestor/write-stability leases.
pub fn confirm_profile_recovery_key_file(
    parent: &Path,
    profile_key: &[u8],
    source: &mut File,
    consent: bool,
) -> Result<RecoveryConfirmationResult, RecoveryConfirmationError> {
    confirm_with_hook(parent, profile_key, source, consent, &mut || {})
}
fn confirm_with_hook(
    parent: &Path,
    profile_key: &[u8],
    source: &mut File,
    consent: bool,
    verified: &mut dyn FnMut(),
) -> Result<RecoveryConfirmationResult, RecoveryConfirmationError> {
    if !consent {
        return Err(RecoveryConfirmationError::ConsentRequired);
    }
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store
        .load(profile_key)?
        .ok_or(ConfigurationError::InvalidStore)?;
    let text = read_recovery_key_file(source)?;
    let candidate =
        crate::normalize_key(&text).map_err(|_| RecoveryConfirmationError::InvalidFile)?;
    let key = config.backup_key()?;
    let expected = crate::normalize_key(&key).map_err(|_| ConfigurationError::InvalidKey)?;
    if !bool::from(candidate.as_ref().ct_eq(expected.as_ref())) {
        return Err(RecoveryConfirmationError::KeyMismatch);
    }
    verified();
    let saved = if config.recovery_key_export_recorded()? {
        let (_, current) = store
            .load(profile_key)?
            .ok_or(ConfigurationError::InvalidStore)?;
        if current != revision {
            return Err(RecoveryConfirmationError::MatchedFileProfileCommit(
                ConfigurationError::Changed,
            ));
        }
        revision
    } else {
        config
            .record_recovery_key_confirmation()
            .map_err(RecoveryConfirmationError::MatchedFileProfileCommit)?;
        store
            .save(&config, profile_key, Some(&revision))
            .map_err(RecoveryConfirmationError::MatchedFileProfileCommit)?
    };
    Ok(RecoveryConfirmationResult {
        matched: true,
        profile_sequence: saved.sequence,
    })
}
// Borrowed, host-pinned ordinary file; no path reopen or source writes.
pub(crate) fn read_recovery_key_file(source: &mut File) -> Result<Zeroizing<Vec<u8>>, RecoveryConfirmationError> {
    let metadata = source
        .metadata()
        .map_err(|_| RecoveryConfirmationError::FileAccess)?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 4096 {
        return Err(RecoveryConfirmationError::InvalidFile);
    }
    source
        .seek(SeekFrom::Start(0))
        .map_err(|_| RecoveryConfirmationError::FileAccess)?;
    let mut bytes = Zeroizing::new(Vec::new());
    Read::by_ref(source)
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| RecoveryConfirmationError::FileAccess)?;
    if bytes.len() as u64 != metadata.len()
        || source
            .metadata()
            .map_err(|_| RecoveryConfirmationError::FileAccess)?
            .len()
            != metadata.len()
    {
        return Err(RecoveryConfirmationError::InvalidFile);
    }
    key_file_text(&bytes)
}
#[cfg(windows)]
/// # Safety
/// Independent readable profile/key buffers and writable 4096..65536 UTF16 output.
/// Source is an ordinary single-link read-only non-reparse synchronous file
/// handle, with pinned ancestors and read-only sharing held through this call.
/// The function borrows the handle; no secret bytes leave this boundary.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_confirm_recovery_key_file(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    file: *mut std::ffi::c_void,
    consent: u32,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if consent != 1 {
        return 60;
    }
    if key.is_null() || key_len != 64 || file.is_null() || file as isize == -1 {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    use std::os::windows::io::FromRawHandle;
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        confirm_profile_recovery_key_file(Path::new(&parent), &key, &mut file, true)
    })) {
        Ok(Ok(result)) => match crate::native_json::utf16_result(&result, capacity) {
            Ok(text) => {
                unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
                0
            }
            Err(_) => 75,
        },
        Ok(Err(RecoveryConfirmationError::ConsentRequired)) => 60,
        Ok(Err(RecoveryConfirmationError::Configuration(e))) => crate::profile_ffi::status(e),
        Ok(Err(RecoveryConfirmationError::FileAccess)) => 70,
        Ok(Err(RecoveryConfirmationError::InvalidFile)) => 71,
        Ok(Err(RecoveryConfirmationError::KeyMismatch)) => 74,
        Ok(Err(RecoveryConfirmationError::MatchedFileProfileCommit(_))) => 75,
        Err(_) => 7,
    }
}
