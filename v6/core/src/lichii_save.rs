//! Logical save directories, independently implemented from Lichii's documented
//! GetFullPath/GetFutureSaveDataPath contract. Never reads NAND keys or containers.
use crate::discovery_fs::{ScanBudget, checked_local_path, checked_metadata, children, path_key};
use crate::{BackupSource, InspectError, SaveborneConfiguration};
use std::path::{Path, PathBuf};
pub(crate) struct TitleDirectory {
    pub root: PathBuf,
    pub title: String,
    pub path: PathBuf,
    pub device: bool,
}
fn name(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}
fn hex(path: &Path, len: usize) -> bool {
    name(path).is_some_and(|s| s.len() == len && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn named(path: &Path, wanted: &str) -> bool {
    name(path).is_some_and(|s| {
        if cfg!(windows) {
            s.eq_ignore_ascii_case(wanted)
        } else {
            s == wanted
        }
    })
}
fn directory(path: &Path) -> bool {
    checked_metadata(path)
        .ok()
        .flatten()
        .is_some_and(|m| m.is_dir())
}
fn formatted_case(path: &Path, upper: bool) -> bool {
    cfg!(windows)
        || name(path).is_some_and(|s| {
            if upper {
                s == s.to_ascii_uppercase()
            } else {
                s == s.to_ascii_lowercase()
            }
        })
}
pub(crate) fn parse(path: &Path) -> Option<TitleDirectory> {
    let (root, title, device) = if named(path, "0") {
        let title = path.parent()?;
        if !hex(title, 16) || !formatted_case(title, true) {
            return None;
        }
        let owner = title.parent()?;
        if named(owner, "device") {
            (owner.parent()?, title, true)
        } else {
            let account = owner.parent()?;
            if !hex(owner, 32) || !formatted_case(owner, false) || !named(account, "account") {
                return None;
            }
            (account.parent()?, title, false)
        }
    } else {
        if !hex(path, 16) || !formatted_case(path, true) {
            return None;
        }
        let user = path.parent()?;
        let space = user.parent()?;
        if !hex(user, 32) || !formatted_case(user, true) || !named(space, "0000000000000000") {
            return None;
        }
        (
            space.parent()?,
            path,
            name(user)?.bytes().all(|b| b == b'0'),
        )
    };
    let title = name(title)?.to_ascii_uppercase();
    if title.bytes().all(|b| b == b'0') {
        return None;
    }
    Some(TitleDirectory {
        root: root.into(),
        title,
        path: path.into(),
        device,
    })
}
// Future account UUID is the byte sequence of u128 user_id. Legacy formatting
// prints its high/low u64 words; reversing byte pairs converts that representation.
fn shadowed_legacy(entry: &TitleDirectory) -> Result<bool, InspectError> {
    if named(&entry.path, "0") {
        return Ok(false);
    }
    let user = name(entry.path.parent().ok_or(InspectError::InvalidConfig)?)
        .ok_or(InspectError::InvalidConfig)?;
    let title = format!("{}00", &entry.title[..14]);
    let future = if user.bytes().all(|b| b == b'0') {
        entry.root.join("device").join(title).join("0")
    } else {
        let uuid = user
            .as_bytes()
            .rchunks_exact(2)
            .flatten()
            .copied()
            .map(char::from)
            .collect::<String>()
            .to_ascii_lowercase();
        entry.root.join("account").join(uuid).join(title).join("0")
    };
    Ok(checked_metadata(&future)?.is_some_and(|m| m.is_dir()))
}
pub(crate) fn directories(
    root: &Path,
    budget: &mut ScanBudget,
) -> Result<Vec<TitleDirectory>, InspectError> {
    if !directory(root) {
        return Ok(vec![]);
    }
    let mut result = vec![];
    for group in children(root, budget)? {
        if !directory(&group) {
            continue;
        }
        if named(&group, "0000000000000000") || named(&group, "account") {
            let modern = named(&group, "account");
            for user in children(&group, budget)? {
                if !hex(&user, 32) || !directory(&user) {
                    continue;
                }
                for title in children(&user, budget)? {
                    if !hex(&title, 16) || !directory(&title) {
                        continue;
                    }
                    let path = if modern { title.join("0") } else { title };
                    if directory(&path) {
                        if let Some(entry) = parse(&path) {
                            if !shadowed_legacy(&entry).unwrap_or(true) {
                                result.push(entry);
                            }
                        }
                    }
                }
            }
        } else if named(&group, "device") {
            for title in children(&group, budget)? {
                if !hex(&title, 16) || !directory(&title) {
                    continue;
                }
                let path = title.join("0");
                if directory(&path) {
                    if let Some(entry) = parse(&path) {
                        result.push(entry);
                    }
                }
            }
        }
    }
    Ok(result)
}
/// A frozen host-resolved source is not permission to restore a whole store.
/// Recheck the logical title, real directory, active layout and local user choice.
pub(crate) fn automatic_source(config: &SaveborneConfiguration, source: &BackupSource) -> bool {
    if source.emulator != "Lichii"
        || source.kind != "DIR"
        || !source.enabled
        || source.rating_companion.is_some()
        || source.paired_store.is_some()
        || config.enabled("lichii:user-save-store") == Some(true)
        || (config.path_override("lichii:user-save-store").is_some()
            && config.enabled("lichii:user-save-store") != Some(false))
        || config.authorize_backup_source(source).is_err()
        || checked_local_path(&source.path).is_err()
        || !directory(&source.path)
    {
        return false;
    }
    let Some(entry) = parse(&source.path) else {
        return false;
    };
    let native = source.id == format!("lichii:{}", entry.title);
    // Preserve existing custom IDs only with the explicit protected declaration,
    // exact authorized path and the same physical-layout checks. Catalog artwork
    // identities or a remote title label never grant destination permission.
    let declared = !native
        && config.discovery_settings().is_ok_and(|settings| {
            settings.custom.iter().any(|row| {
                row.id == source.id
                    && row.kind == "DIR"
                    && row.emulator == "Lichii"
                    && row.title_id.eq_ignore_ascii_case(&entry.title)
            })
        });
    if !native && !declared {
        return false;
    }
    let Ok(candidates) = directories(&entry.root, &mut ScanBudget::new()) else {
        return false;
    };
    let candidates = candidates
        .iter()
        .filter(|row| row.title == entry.title)
        .collect::<Vec<_>>();
    // Account + device stores can both belong to the same game. Until that
    // multi-store group is represented atomically, choosing one is insufficient.
    if candidates.iter().any(|row| row.device != entry.device) {
        return false;
    }
    let exact = path_key(&source.path);
    candidates.iter().any(|row| path_key(&row.path) == exact)
        && (candidates.len() == 1
            || declared
            || config
                .path_override(&source.id)
                .is_some_and(|p| path_key(Path::new(p)) == exact))
}
#[cfg(test)]
mod tests;
