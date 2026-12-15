use super::{ConfigurationError, checked_local_path, checked_metadata, open_source};
use std::fs::{DirEntry, File};
use std::path::Path;

/// One scan under the existing profile lock. Nothing is cached between scans.
pub(super) struct RecordScan {
    #[cfg(windows)]
    pinned_store: Option<Vec<File>>,
}

impl RecordScan {
    pub(super) fn new(_store: &Path) -> Self {
        Self {
            #[cfg(windows)]
            pinned_store: pin_store(_store),
        }
    }

    pub(super) fn open_record(
        &self,
        directory: &Path,
        entry: &DirEntry,
    ) -> Result<Option<File>, ConfigurationError> {
        let path = directory.join("record.json");
        #[cfg(windows)]
        if self.pinned_store.is_some() {
            use std::os::windows::fs::OpenOptionsExt;
            crate::discovery_fs::checked_path_syntax(directory)
                .map_err(|_| ConfigurationError::UnsafePath)?;
            // Validate and hold this child too. All components from the drive
            // root through the generation now deny writes and renames.
            if let Some(_generation) = pin_directory(directory) {
                let file = match File::options()
                    .read(true)
                    .share_mode(1)
                    .custom_flags(OPEN_REPARSE_POINT)
                    .open(&path)
                {
                    Ok(file) => file,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(_) => return Err(ConfigurationError::InvalidStore),
                };
                let metadata = file
                    .metadata()
                    .map_err(|_| ConfigurationError::InvalidStore)?;
                if crate::discovery_fs::is_redirect(&metadata) {
                    return Err(ConfigurationError::UnsafePath);
                }
                if !metadata.is_file() {
                    return Err(ConfigurationError::InvalidStore);
                }
                return Ok(Some(file));
            }
        }
        // Also supports directories readable by the original path checks when
        // sharing or traversal permissions prevent taking a Windows pin.
        checked_local_path(directory).map_err(|_| ConfigurationError::UnsafePath)?;
        if !entry.metadata().is_ok_and(|metadata| metadata.is_dir()) {
            return Err(ConfigurationError::InvalidStore);
        }
        if checked_metadata(&path)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_none()
        {
            return Ok(None);
        }
        open_source(&path)
            .map(Some)
            .map_err(|_| ConfigurationError::InvalidStore)
    }
}

#[cfg(windows)]
const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

#[cfg(windows)]
fn pin_directory(path: &Path) -> Option<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const BACKUP_SEMANTICS: u32 = 0x0200_0000;
    let file = File::options()
        .read(true)
        .share_mode(1)
        .custom_flags(BACKUP_SEMANTICS | OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    (metadata.is_dir() && !crate::discovery_fs::is_redirect(&metadata)).then_some(file)
}

#[cfg(windows)]
fn pin_store(store: &Path) -> Option<Vec<File>> {
    crate::discovery_fs::checked_path_syntax(store).ok()?;
    let ancestors: Vec<_> = store.ancestors().collect();
    ancestors.into_iter().rev().map(pin_directory).collect()
}
