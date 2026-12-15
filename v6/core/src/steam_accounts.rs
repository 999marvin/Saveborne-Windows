//! Read-only Steam account/install mapping. A directory is not login proof or
//! write authority. Never consults loginusers.vdf, credentials or MostRecent.
use crate::ConfigurationError;
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};
const PREFIX: &str = "steam-instance-v1:";
pub(crate) fn instance_id_valid(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}
fn user_valid(user: &str) -> bool {
    !user.is_empty()
        && user.len() <= 20
        && user.bytes().all(|b| b.is_ascii_digit())
        && user.bytes().any(|b| b != b'0')
}
fn identity(root: &Path, user: &str) -> Result<String, ConfigurationError> {
    let bytes = serde_json::to_vec(&(path_key(root), user))
        .map_err(|_| ConfigurationError::InvalidConfiguration)?;
    let mut hash = Sha256::new();
    hash.update(b"saveborne-steam-account-instance-v1\0");
    hash.update(bytes);
    Ok(format!("{PREFIX}{:x}", hash.finalize()))
}
fn canonical_root(root: &Path) -> Result<PathBuf, ConfigurationError> {
    checked_local_path(root).map_err(|_| ConfigurationError::UnsafePath)?;
    let root = fs::canonicalize(root).map_err(|_| ConfigurationError::Io)?;
    #[cfg(windows)]
    let root = {
        let text = root.to_str().ok_or(ConfigurationError::UnsafePath)?;
        PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))
    };
    checked_local_path(&root).map_err(|_| ConfigurationError::UnsafePath)?;
    Ok(root)
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredSteamAccount {
    schema: u32,
    id: String,
    root: PathBuf,
    user: String,
}
impl StoredSteamAccount {
    pub(crate) fn validate(&self) -> Result<(), ConfigurationError> {
        checked_local_path_syntax(&self.root)?;
        if self.schema != 1
            || !user_valid(&self.user)
            || !instance_id_valid(&self.id)
            || self.id != identity(&self.root, &self.user)?
        {
            return Err(ConfigurationError::InvalidConfiguration);
        }
        Ok(())
    }
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn resolve(&self) -> Result<SteamAccountInstance, ConfigurationError> {
        self.validate()?;
        let root = canonical_root(&self.root)?;
        if identity(&root, &self.user)? != self.id {
            return Err(ConfigurationError::Changed);
        }
        let account = SteamAccountInstance {
            stored: self.clone(),
        };
        account.revalidate()?;
        Ok(account)
    }
}
fn checked_local_path_syntax(path: &Path) -> Result<(), ConfigurationError> {
    crate::discovery_fs::checked_path_syntax(path).map_err(|_| ConfigurationError::UnsafePath)
}
// No Deserialize/Debug: obtain through read-only discovery or protected config.
#[derive(Clone)]
pub struct SteamAccountInstance {
    stored: StoredSteamAccount,
}
impl SteamAccountInstance {
    pub fn id(&self) -> &str {
        &self.stored.id
    }
    pub fn installation(&self) -> &Path {
        &self.stored.root
    }
    pub fn user_directory_name(&self) -> &str {
        &self.stored.user
    }
    pub fn shortcuts_path(&self) -> PathBuf {
        self.stored
            .root
            .join("userdata")
            .join(&self.stored.user)
            .join("config/shortcuts.vdf")
    }
    pub(crate) fn stored(&self) -> &StoredSteamAccount {
        &self.stored
    }
    /// Metadata recheck, not permission to publish. A native publisher must pin
    /// identities, prove Steam closed, journal originals and commit ownership.
    pub fn revalidate(&self) -> Result<(), ConfigurationError> {
        self.stored.validate()?;
        if identity(&canonical_root(&self.stored.root)?, &self.stored.user)? != self.id() {
            return Err(ConfigurationError::Changed);
        }
        let path = self.shortcuts_path();
        let parent = path.parent().ok_or(ConfigurationError::UnsafePath)?;
        if !checked_metadata(parent)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_some_and(|m| m.is_dir())
        {
            return Err(ConfigurationError::Changed);
        }
        checked_local_path(&path).map_err(|_| ConfigurationError::UnsafePath)?;
        if checked_metadata(&path)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_some_and(|m| !m.is_file())
        {
            return Err(ConfigurationError::UnsafePath);
        }
        Ok(())
    }
}
/// Native host supplies registry/user-selected Windows roots or native Linux
/// install roots. No guessed system drive or current/most-recent account.
pub fn discover_steam_account_instances(
    roots: &[PathBuf],
) -> Result<Vec<SteamAccountInstance>, ConfigurationError> {
    if roots.len() > 128 {
        return Err(ConfigurationError::InvalidConfiguration);
    }
    let mut seen = BTreeSet::new();
    let mut result = BTreeMap::new();
    let mut entries = 0usize;
    for root in roots {
        checked_local_path(root).map_err(|_| ConfigurationError::UnsafePath)?;
        if checked_metadata(root)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_none()
        {
            continue;
        }
        let root = canonical_root(root)?;
        if !seen.insert(path_key(&root)) {
            continue;
        }
        let userdata = root.join("userdata");
        if !checked_metadata(&userdata)
            .map_err(|_| ConfigurationError::UnsafePath)?
            .is_some_and(|m| m.is_dir())
        {
            continue;
        }
        for entry in fs::read_dir(&userdata).map_err(|_| ConfigurationError::Io)? {
            entries += 1;
            if entries > 10000 {
                return Err(ConfigurationError::InvalidConfiguration);
            }
            let entry = entry.map_err(|_| ConfigurationError::Io)?;
            let user = entry.file_name();
            let Some(user) = user.to_str().filter(|s| user_valid(s)) else {
                continue;
            };
            let directory = entry.path();
            if !checked_metadata(&directory)
                .map_err(|_| ConfigurationError::UnsafePath)?
                .is_some_and(|m| m.is_dir())
            {
                continue;
            }
            if !checked_metadata(&directory.join("config"))
                .map_err(|_| ConfigurationError::UnsafePath)?
                .is_some_and(|m| m.is_dir())
            {
                continue;
            }
            let account = SteamAccountInstance {
                stored: StoredSteamAccount {
                    schema: 1,
                    id: identity(&root, user)?,
                    root: root.clone(),
                    user: user.into(),
                },
            };
            account.revalidate()?;
            result.insert(account.id().to_owned(), account);
            if result.len() > 128 {
                return Err(ConfigurationError::InvalidConfiguration);
            }
        }
    }
    Ok(result.into_values().collect())
}
#[cfg(test)]
mod tests;
