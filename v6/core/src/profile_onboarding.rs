//! First-run enrollment with a user-carried recovery-key file. Never changes an
//! existing profile, copies another device's credentials, or authenticates a vault.
use crate::{ConfigurationError, ConfigurationRevision, ConfigurationStore,
    RecoveryConfirmationError, SaveborneConfiguration};
use std::{fs::File, path::Path};

/// Host keeps an ordinary, read-only, single-link file and its ancestors pinned.
/// No source writes. The generation CAS refuses every existing profile, including
/// an unrecognized/corrupt store. Vault history is authenticated separately.
pub fn create_profile_from_recovery_key_file(
    parent: &Path, profile_key: &[u8], source: &mut File, consent: bool,
) -> Result<ConfigurationRevision, RecoveryConfirmationError> {
    if !consent { return Err(RecoveryConfirmationError::ConsentRequired); }
    let text = crate::recovery_export::read_recovery_key_file(source)?;
    crate::normalize_key(&text).map_err(|_| RecoveryConfirmationError::InvalidFile)?;
    let store = ConfigurationStore::open(parent)?;
    if store.load(profile_key)?.is_some() {
        return Err(ConfigurationError::Changed.into());
    }
    let mut config = SaveborneConfiguration::fresh_with_recovery_key(Some(&text))?;
    // The chosen file is the retained copy. This receipt does NOT assert that
    // this key has unlocked any remote vault; history verification still must.
    config.record_recovery_key_confirmation()?;
    Ok(store.save(&config, profile_key, None)?)
}

#[cfg(windows)]
/// # Safety
/// Borrowed synchronous read-only ordinary single-link handle; caller pins its
/// ancestors and prevents writes/replacement for the validation/create sequence.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_recovery_key_file_validate(file: *mut std::ffi::c_void) -> u32 {
    if file.is_null() || file as isize == -1 { return 1; }
    use std::os::windows::io::FromRawHandle;
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let text=crate::recovery_export::read_recovery_key_file(&mut file)?;
        crate::normalize_key(&text).map_err(|_| RecoveryConfirmationError::InvalidFile)?;
        Ok::<_, RecoveryConfirmationError>(())
    })) {
        Ok(Ok(())) => 0,
        Ok(Err(RecoveryConfirmationError::FileAccess)) => 70,
        Ok(Err(RecoveryConfirmationError::InvalidFile)) => 71,
        _ => 7,
    }
}

#[cfg(windows)]
/// # Safety
/// Independent readable UTF16 path, 64-byte profile storage key and writable
/// sequence. Source is a borrowed synchronous read-only handle with pinned
/// ancestors, no reparse points and one link. No secret output or ownership transfer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_create_from_recovery_key_file(
    parent: *const u16, parent_len: usize, key: *const u8, key_len: usize,
    file: *mut std::ffi::c_void, consent: u32, sequence: *mut u64,
) -> u32 {
    if sequence.is_null() { return 1; }
    unsafe { sequence.write(0) };
    if consent != 1 { return 60; }
    if key.is_null() || key_len != 64 || file.is_null() || file as isize == -1 { return 1; }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else { return 1; };
    let key = zeroize::Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    use std::os::windows::io::FromRawHandle;
    let mut file = std::mem::ManuallyDrop::new(unsafe { File::from_raw_handle(file) });
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
        create_profile_from_recovery_key_file(Path::new(&parent), &key, &mut file, true))) {
        Ok(Ok(revision)) => { unsafe { sequence.write(revision.sequence) }; 0 }
        Ok(Err(RecoveryConfirmationError::ConsentRequired)) => 60,
        Ok(Err(RecoveryConfirmationError::Configuration(e))) => crate::profile_ffi::status(e),
        Ok(Err(RecoveryConfirmationError::FileAccess)) => 70,
        Ok(Err(RecoveryConfirmationError::InvalidFile)) => 71,
        _ => 7,
    }
}

#[cfg(test)]
mod tests;
