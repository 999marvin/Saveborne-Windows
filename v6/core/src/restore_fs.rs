//! Restore-only filesystem operations. No overwrite or recursive deletion.
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use crate::snapshot_source::{open_source, source_entries};
use crate::{BackupSource, restore::RestoreError};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use zeroize::Zeroizing;

#[cfg(windows)]
pub(crate) type NativeRename=unsafe extern "C" fn(*mut std::ffi::c_void,*const u16,usize,*const u16,usize)->u32;
#[cfg(windows)]
std::thread_local! {static NATIVE_RENAME:std::cell::Cell<Option<(NativeRename,*mut std::ffi::c_void)>>=const{std::cell::Cell::new(None)};}
#[cfg(windows)]
pub(crate) struct RenameScope(Option<(NativeRename,*mut std::ffi::c_void)>);
#[cfg(windows)]
impl RenameScope {
    pub(crate) fn enter(callback:Option<NativeRename>,context:*mut std::ffi::c_void)->Self {Self(NATIVE_RENAME.with(|slot|slot.replace(callback.map(|c|(c,context)))))}
}
#[cfg(windows)]
impl Drop for RenameScope {fn drop(&mut self){NATIVE_RENAME.with(|slot|slot.set(self.0));}}

pub(crate) fn overlaps(a: &Path, b: &Path) -> bool {
    let a = path_key(a);
    let b = path_key(b);
    a.starts_with(&b) || b.starts_with(&a)
}

pub(crate) fn validate(path: &Path) -> Result<(), RestoreError> {
    checked_local_path(path).map_err(|_| RestoreError::UnsafeDestination)?;
    if path.file_name().is_none() {
        return Err(RestoreError::UnsafeDestination);
    }
    Ok(())
}

pub(crate) fn fingerprint(path: &Path, kind: &str) -> Result<Option<String>, RestoreError> {
    validate(path)?;
    if checked_metadata(path)
        .map_err(|_| RestoreError::UnsafeDestination)?
        .is_none()
    {
        return Ok(None);
    }
    let source = BackupSource {
        id: "restore-check".into(),
        name: String::new(),
        emulator: String::new(),
        path: path.into(),
        kind: kind.into(),
        enabled: true,
        rating_companion: None,
        paired_store: None,
    };
    let entries = source_entries(&source, &AtomicBool::new(false))
        .map_err(|_| RestoreError::UnsafeDestination)?;
    let mut digest = Sha256::new();
    let mut buffer = Zeroizing::new(vec![0; 128 * 1024]);
    for entry in entries {
        let name = if kind == "FILE" {
            ""
        } else {
            entry.archive_path.as_str()
        };
        digest.update((name.len() as u64).to_be_bytes());
        digest.update(name.as_bytes());
        digest.update([u8::from(entry.directory)]);
        digest.update(entry.size.to_be_bytes());
        if !entry.directory {
            let mut input = open_source(&entry.path).map_err(|_| RestoreError::Io)?;
            let mut count = 0u64;
            loop {
                let size = input.read(&mut buffer).map_err(|_| RestoreError::Io)?;
                if size == 0 {
                    break;
                }
                count += size as u64;
                digest.update(&buffer[..size]);
            }
            if count != entry.size {
                return Err(RestoreError::DestinationChanged);
            }
        }
    }
    Ok(Some(
        digest
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    ))
}

pub(crate) fn create_directory(path: &Path) -> Result<(), RestoreError> {
    validate(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        return fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|_| RestoreError::Io);
    }
    #[cfg(not(unix))]
    fs::create_dir(path).map_err(|_| RestoreError::Io)
}

pub(crate) fn write_exclusive(path: &Path, bytes: &[u8]) -> Result<(), RestoreError> {
    validate(path)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(path).map_err(|_| RestoreError::Io)?;
    output.write_all(bytes).map_err(|_| RestoreError::Io)?;
    output.sync_all().map_err(|_| RestoreError::Io)?;
    sync_directory(path.parent().ok_or(RestoreError::UnsafeDestination)?)
}

pub(crate) fn sync_directory(path: &Path) -> Result<(), RestoreError> {
    #[cfg(unix)]
    {
        fs::File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|_| RestoreError::Io)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Atomically refuse an occupied destination, including a racing creator.
pub(crate) fn move_exclusive(from: &Path, to: &Path) -> Result<(), RestoreError> {
    validate(from)?;
    validate(to)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        if let Some((callback,context))=NATIVE_RENAME.with(|slot|slot.get()) {
            let from=from.as_os_str().encode_wide().collect::<Vec<_>>();let to=to.as_os_str().encode_wide().collect::<Vec<_>>();
            return if unsafe{callback(context,from.as_ptr(),from.len(),to.as_ptr(),to.len())}==0 {Ok(())}else{Err(RestoreError::Io)};
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        // validate() already permits only absolute local Disk paths and safe
        // components. Use extended spelling only at this Win32 boundary, after
        // normalizing separators; never accept device/UNC syntax from callers.
        let native = |path: &Path| -> Result<Vec<u16>, RestoreError> {
            let normal: std::path::PathBuf = path.components().collect();
            let mut extended = std::ffi::OsString::from(r"\\?\");
            extended.push(normal);
            let text: Vec<u16> = extended.encode_wide().chain(Some(0)).collect();
            if text.len() > 32767 { return Err(RestoreError::UnsafeDestination); }
            Ok(text)
        };
        let from = native(from)?;
        let to = native(to)?;
        // Standalone experimental caller; production Windows host supplies the
        // anchored rename callback above. No replacement or copy/delete fallback.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 8) } == 0 {
            return Err(RestoreError::Io);
        }
    }
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renameat2(
                oldfd: i32,
                old: *const std::ffi::c_char,
                newfd: i32,
                new: *const std::ffi::c_char,
                flags: u32,
            ) -> i32;
        }
        let from = CString::new(from.as_os_str().as_bytes())
            .map_err(|_| RestoreError::UnsafeDestination)?;
        let to =
            CString::new(to.as_os_str().as_bytes()).map_err(|_| RestoreError::UnsafeDestination)?;
        if unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) } != 0 {
            return Err(RestoreError::Io);
        }
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    return Err(RestoreError::UnsupportedPlatform);
    sync_directory(from.parent().ok_or(RestoreError::UnsafeDestination)?)?;
    sync_directory(to.parent().ok_or(RestoreError::UnsafeDestination)?)
}
