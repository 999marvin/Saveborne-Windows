use crate::InspectError;
use flate2::read::MultiGzDecoder;
use std::collections::BTreeMap;
use std::io::{self, Read};
use zeroize::Zeroizing;

const MAX_EXPANDED_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;

#[derive(Debug, PartialEq, Eq)]
pub struct PayloadSummary {
    pub files: usize,
    pub file_bytes: u64,
    pub requires_paired_restore: bool,
}

/// Check the Windows-safe V5 payload shape without extracting any entries.
pub(crate) fn inspect_payload(
    reader: impl Read,
    kind: &str,
) -> Result<PayloadSummary, InspectError> {
    inspect_payload_with_limit(reader, kind, MAX_EXPANDED_BYTES)
}
pub(crate) fn inspect_payload_with_limit(
    reader: impl Read,
    kind: &str,
    limit: u64,
) -> Result<PayloadSummary, InspectError> {
    process_payload(reader, kind, limit, |_, directory, _, _, input| {
        if !directory {
            io::copy(input, &mut io::sink()).map_err(|_| InspectError::InvalidPayload)?;
        }
        Ok(())
    })
}

/// Extract only into a caller-owned, empty staging location. Never a live save.
#[cfg(any(test, feature = "experimental-restore"))]
pub(crate) fn extract_payload(
    reader: impl Read,
    kind: &str,
    stage: &std::path::Path,
    limit: u64,
) -> Result<PayloadSummary, InspectError> {
    if std::fs::symlink_metadata(stage).is_ok() {
        return Err(InspectError::InvalidPayload);
    }
    process_payload(reader, kind, limit, |name, directory, _, modified, input| {
        let relative = name.strip_prefix("payload/").unwrap_or("");
        let path = if kind == "FILE" || relative.is_empty() {
            stage.to_path_buf()
        } else {
            stage.join(relative)
        };
        if directory {
            if kind == "DIR" {
                std::fs::create_dir_all(&path).map_err(|_| InspectError::InvalidPayload)?;
            }
        } else {
            std::fs::create_dir_all(path.parent().ok_or(InspectError::InvalidPayload)?)
                .map_err(|_| InspectError::InvalidPayload)?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut output = options
                .open(path)
                .map_err(|_| InspectError::InvalidPayload)?;
            io::copy(input, &mut output).map_err(|_| InspectError::InvalidPayload)?;
            output
                .sync_all()
                .map_err(|_| InspectError::InvalidPayload)?;
            if modified>0 {let time=std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(modified)).ok_or(InspectError::InvalidPayload)?;output.set_modified(time).map_err(|_|InspectError::InvalidPayload)?;}
        }
        Ok(())
    })
}

fn process_payload(
    reader: impl Read,
    kind: &str,
    limit: u64,
    mut visit: impl FnMut(&str, bool, u64, u64, &mut dyn Read) -> Result<(), InspectError>,
) -> Result<PayloadSummary, InspectError> {
    let decoder = MultiGzDecoder::new(reader).take(limit.saturating_add(1));
    let mut archive = tar::Archive::new(decoder);
    let mut names = BTreeMap::new();
    let mut summary = PayloadSummary {
        files: 0,
        file_bytes: 0,
        requires_paired_restore: false,
    };
    for entry in archive
        .entries()
        .map_err(|_| InspectError::InvalidPayload)?
    {
        let mut entry = entry.map_err(|_| InspectError::InvalidPayload)?;
        let entry_kind = entry.header().entry_type();
        if names.len() >= MAX_ENTRIES || !(entry_kind.is_file() || entry_kind.is_dir()) {
            return Err(InspectError::InvalidPayload);
        }
        let path = entry.path_bytes().into_owned();
        let path = std::str::from_utf8(&path).map_err(|_| InspectError::InvalidPayload)?;
        let path = if entry_kind.is_dir() {
            path.strip_suffix('/').unwrap_or(path)
        } else {
            path
        };
        if path.len() > 1024
            || !(path == "payload" || path.starts_with("payload/"))
            || !path.split('/').all(windows_component)
            || names
                .insert(path.to_lowercase(), entry_kind.is_dir())
                .is_some()
        {
            return Err(InspectError::InvalidPayload);
        }
        if entry_kind.is_dir() {
            if entry.size() != 0 {
                return Err(InspectError::InvalidPayload);
            }
        } else {
            let filename = path.rsplit('/').next().unwrap_or("");
            summary.requires_paired_restore |= filename.eq_ignore_ascii_case("rksys.dat")
                || filename.eq_ignore_ascii_case("RRRating.pul");
            summary.files += 1;
            summary.file_bytes = summary
                .file_bytes
                .checked_add(entry.size())
                .filter(|&size| size <= limit)
                .ok_or(InspectError::InvalidPayload)?;
        }
        let size = entry.size();
        let modified=entry.header().mtime().map_err(|_|InspectError::InvalidPayload)?;
        visit(path, entry_kind.is_dir(), size, modified, &mut entry)?;
        if entry
            .read(&mut [0u8; 1])
            .map_err(|_| InspectError::InvalidPayload)?
            != 0
        {
            return Err(InspectError::InvalidPayload);
        }
    }

    // Keep reading through the gzip trailer, checking for hidden data after tar EOF.
    let mut decoder = archive.into_inner();
    let mut buffer = Zeroizing::new(vec![0; 8192]);
    let mut padding = 0;
    loop {
        let count = decoder
            .read(&mut buffer)
            .map_err(|_| InspectError::InvalidPayload)?;
        if count == 0 {
            break;
        }
        padding += count;
        if buffer[..count].iter().any(|&byte| byte != 0) {
            return Err(InspectError::InvalidPayload);
        }
    }
    if decoder.limit() == 0 || padding < 512 {
        return Err(InspectError::InvalidPayload);
    }

    let shape_ok = match kind {
        "FILE" => {
            summary.files == 1
                && names.iter().all(|(path, &directory)| {
                    if directory {
                        path == "payload"
                    } else {
                        path.split('/').count() == 2
                    }
                })
        }
        "DIR" => {
            names.get("payload") == Some(&true)
                && names.keys().all(|path| {
                    let mut prefix = path.as_str();
                    while let Some((parent, _)) = prefix.rsplit_once('/') {
                        if names.get(parent) == Some(&false) {
                            return false;
                        }
                        prefix = parent;
                    }
                    true
                })
        }
        _ => false,
    };
    if !shape_ok {
        return Err(InspectError::InvalidPayload);
    }
    Ok(summary)
}

pub(crate) fn windows_component(value: &str) -> bool {
    if matches!(value, "" | "." | "..")
        || value.ends_with(['.', ' '])
        || value.contains(['/', '\\', ':', '<', '>', '|', '?', '*', '"'])
        || value.chars().any(char::is_control)
    {
        return false;
    }
    let basename = value
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if matches!(basename.as_str(), "CON" | "NUL" | "PRN" | "AUX") {
        return false;
    }
    !["COM", "LPT"].into_iter().any(|prefix| {
        basename.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::GzEncoder};
    #[test]
    fn a_single_windows_component_cannot_contain_path_separators() {
        for value in [
            "../Outside",
            "Nested/Inner",
            "/absolute",
            "Nested\\Inner",
            "C:relative",
            ".",
            "..",
        ] {
            assert!(!windows_component(value));
        }
        for value in ["Port", "Straße", "slot.sav"] {
            assert!(windows_component(value));
        }
    }

    fn tarball(entries: &[(&str, tar::EntryType, &[u8])]) -> Vec<u8> {
        let encoder = GzEncoder::new(Vec::new(), Compression::fast());
        let mut archive = tar::Builder::new(encoder);
        for &(name, kind, bytes) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(kind);
            header.set_size(bytes.len() as u64);
            if kind.is_symlink() {
                header.set_link_name("elsewhere").unwrap();
            }
            archive.append_data(&mut header, name, bytes).unwrap();
        }
        archive.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn counts_nested_directory_payload_entries() {
        let bytes = tarball(&[
            ("payload", tar::EntryType::Directory, &[]),
            ("payload/slot", tar::EntryType::Directory, &[]),
            ("payload/slot/first.sav", tar::EntryType::Regular, b"one"),
            ("payload/second.sav", tar::EntryType::Regular, b"two"),
        ]);
        assert_eq!(
            inspect_payload(bytes.as_slice(), "DIR"),
            Ok(PayloadSummary {
                files: 2,
                file_bytes: 6,
                requires_paired_restore: false,
            })
        );
        assert_eq!(
            inspect_payload(bytes.as_slice(), "FILE"),
            Err(InspectError::InvalidPayload)
        );
    }

    #[test]
    fn rejects_windows_aliases_links_and_damaged_gzip() {
        for specs in [
            vec![
                ("payload", tar::EntryType::Directory, &b""[..]),
                ("payload/slot.sav", tar::EntryType::Regular, &b"a"[..]),
                ("payload/SLOT.SAV", tar::EntryType::Regular, &b"b"[..]),
            ],
            vec![
                ("payload", tar::EntryType::Directory, &b""[..]),
                ("payload/shortcut", tar::EntryType::Symlink, &b""[..]),
            ],
            vec![
                ("payload", tar::EntryType::Directory, &b""[..]),
                ("payload/COM¹.sav", tar::EntryType::Regular, &b"a"[..]),
            ],
        ] {
            assert_eq!(
                inspect_payload(tarball(&specs).as_slice(), "DIR"),
                Err(InspectError::InvalidPayload)
            );
        }
        let mut damaged = tarball(&[("payload/slot.sav", tar::EntryType::Regular, b"save")]);
        let trailer = damaged.len() - 8;
        damaged[trailer] ^= 1;
        assert_eq!(
            inspect_payload(damaged.as_slice(), "FILE"),
            Err(InspectError::InvalidPayload)
        );
    }
}
