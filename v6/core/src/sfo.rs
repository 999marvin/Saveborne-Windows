use std::fs::File;
use std::io::Read;
use std::path::Path;

const MAX_SFO_BYTES: u64 = 1024 * 1024;

pub(crate) fn read_title(path: &Path) -> Option<String> {
    read_metadata(path)?.title
}
pub(crate) struct SfoMetadata {
    pub title: Option<String>,
    title_id: Option<String>,
    disc_id: Option<String>,
}
impl SfoMetadata {
    pub fn game(&self, adapter: &str, name: &str) -> Option<crate::CatalogGame> {
        let (platform, identifier) = match adapter {
            "ppsspp" => ("psp", self.disc_id.as_deref()?),
            "rpcs3" => ("ps3", self.title_id.as_deref()?),
            "vita3k" => ("vita", self.title_id.as_deref()?),
            _ => return None,
        };
        let source = if self.title.is_some() {
            crate::CatalogSource::Adapter
        } else {
            crate::CatalogSource::Legacy
        };
        crate::title_identity::sony(platform, identifier, name, source)
    }
}
pub(crate) fn read_metadata(path: &Path) -> Option<SfoMetadata> {
    let metadata = crate::discovery_fs::checked_metadata(path).ok()??;
    if !metadata.is_file() || metadata.len() > MAX_SFO_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_SFO_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_SFO_BYTES {
        return None;
    }
    parse_metadata(&bytes)
}
fn parse_metadata(bytes: &[u8]) -> Option<SfoMetadata> {
    let (title_id, disc_id) = parse_identifiers(bytes).unwrap_or_default();
    let title = parse_title(bytes);
    (title.is_some() || title_id.is_some() || disc_id.is_some()).then_some(SfoMetadata {
        title,
        title_id,
        disc_id,
    })
}

// Canonical evidence uses stricter bounds/types than V5's display-title parser.
// Preserve the historical friendly-name behavior, but never bless truncated,
// duplicate-key or incorrectly typed identifiers as canonical game metadata.
fn parse_identifiers(bytes: &[u8]) -> Option<(Option<String>, Option<String>)> {
    if bytes.get(..4)? != b"\0PSF" || u32_at(bytes, 4)? != 0x101 {
        return None;
    }
    let key_offset = u32_at(bytes, 8)?;
    let data_offset = u32_at(bytes, 12)?;
    let count = u32_at(bytes, 16)?;
    if count > 4096
        || 20usize.checked_add(count.checked_mul(16)?)? > key_offset
        || key_offset > data_offset
        || data_offset > bytes.len()
    {
        return None;
    }
    let mut keys = std::collections::BTreeSet::new();
    let (mut title_id, mut disc_id) = (None, None);
    for index in 0..count {
        let entry = 20 + index * 16;
        let key_start = key_offset.checked_add(u16_at(bytes, entry)?)?;
        let key_data = bytes.get(key_start..data_offset.min(key_start.checked_add(128)?))?;
        let end = key_data.iter().position(|b| *b == 0)?;
        let key = &key_data[..end];
        if key.is_empty() || !keys.insert(key) {
            return None;
        }
        let format = u16_at(bytes, entry + 2)?;
        let used = u32_at(bytes, entry + 4)?;
        let allocated = u32_at(bytes, entry + 8)?;
        let start = data_offset.checked_add(u32_at(bytes, entry + 12)?)?;
        if used > allocated
            || start.checked_add(allocated)? > bytes.len()
            || !matches!(format, 0x0004 | 0x0204 | 0x0404)
        {
            return None;
        }
        if format == 0x0404 && (used != 4 || allocated != 4) {
            return None;
        }
        if matches!(key, b"TITLE_ID" | b"DISC_ID") {
            if format != 0x0204 || used > 257 {
                return None;
            }
            let value = bytes.get(start..start.checked_add(used)?)?;
            let end = value.iter().position(|b| *b == 0)?;
            if value[end..].iter().any(|b| *b != 0) {
                return None;
            }
            let value = std::str::from_utf8(&value[..end]).ok()?.to_owned();
            if key == b"TITLE_ID" {
                title_id = Some(value);
            } else {
                disc_id = Some(value);
            }
        }
    }
    Some((title_id, disc_id))
}

fn u16_at(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn parse_title(bytes: &[u8]) -> Option<String> {
    if bytes.get(..4)? != b"\0PSF" {
        return None;
    }
    let key_offset = u32_at(bytes, 8)?;
    let data_offset = u32_at(bytes, 12)?;
    let count = u32_at(bytes, 16)?;
    if count > 4096 || key_offset >= bytes.len() || data_offset >= bytes.len() {
        return None;
    }
    for index in 0..count {
        let entry = 20 + index * 16;
        bytes.get(entry..entry + 16)?;
        let key = key_offset.checked_add(u16_at(bytes, entry)?)?;
        let key_data = bytes.get(key..bytes.len().min(key.checked_add(128)?))?;
        let end = key_data.iter().position(|&byte| byte == 0)?;
        if &key_data[..end] != b"TITLE" {
            continue;
        }
        let start = data_offset.checked_add(u32_at(bytes, entry + 12)?)?;
        let available = bytes.len().checked_sub(start)?;
        let used = u32_at(bytes, entry + 4)?.min(available);
        let value = bytes.get(start..start.checked_add(used)?)?;
        let end = value
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(value.len());
        let title = String::from_utf8_lossy(&value[..end])
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        return (!title.is_empty()).then_some(title);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_title_and_rejects_malformed_offsets() {
        let mut bytes = b"\0PSF".to_vec();
        for value in [0x101u32, 36, 42, 1] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(0x204u16.to_le_bytes());
        for value in [12u32, 12, 0] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(b"TITLE\0");
        bytes.extend(b" Game  Name\0");
        assert_eq!(parse_title(&bytes).as_deref(), Some("Game Name"));
        bytes[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_title(&bytes).is_none());
        assert!(parse_title(b"\0PSF").is_none());
    }

    #[test]
    fn canonical_ids_require_explicit_well_formed_unique_string_fields() {
        let bytes = fixture(&[
            ("TITLE", 0x204, b"Synthetic Title\0"),
            ("TITLE_ID", 0x204, b"BLUS12345\0"),
            ("DISC_ID", 0x204, b"ULUS54321\0"),
        ]);
        let metadata = parse_metadata(&bytes).unwrap();
        let psp = metadata.game("ppsspp", "Synthetic Title").unwrap();
        assert_eq!(psp.identity.external_id, "ULUS54321");
        assert_eq!(
            metadata
                .game("rpcs3", "Synthetic Title")
                .unwrap()
                .identity
                .external_id,
            "BLUS12345"
        );
        assert_ne!(
            metadata
                .game("rpcs3", "Synthetic Title")
                .unwrap()
                .identity
                .id()
                .unwrap(),
            metadata
                .game("vita3k", "Synthetic Title")
                .unwrap()
                .identity
                .id()
                .unwrap()
        );
        for entries in [
            vec![
                ("TITLE_ID", 0x204, b"BLUS12345\0".as_slice()),
                ("TITLE_ID", 0x204, b"BLUS12345\0".as_slice()),
            ],
            vec![("TITLE_ID", 0x004, b"BLUS12345\0".as_slice())],
            vec![("TITLE_ID", 0x204, b"BLUS12345\0hidden".as_slice())],
            vec![("TITLE_ID", 0x204, b"BLUS12345".as_slice())],
            vec![("TITLE_ID", 0x204, b"\xffLUS12345\0".as_slice())],
        ] {
            assert!(parse_identifiers(&fixture(&entries)).is_none());
        }
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(parse_identifiers(&truncated).is_none());
        let mut invalid = bytes.clone();
        invalid[8..12].copy_from_slice(&20u32.to_le_bytes());
        assert!(parse_identifiers(&invalid).is_none());
        let display_only = fixture(&[
            ("TITLE", 0x204, b"Old friendly title\0"),
            ("TITLE_ID", 0x404, b"ABCD"),
        ]);
        let metadata = parse_metadata(&display_only).unwrap();
        assert_eq!(metadata.title.as_deref(), Some("Old friendly title"));
        assert!(metadata.game("rpcs3", "Old friendly title").is_none());
        let empty = fixture(&[("TITLE", 0x204, b"BLUS12345\0")]);
        assert!(
            parse_metadata(&empty)
                .unwrap()
                .game("rpcs3", "BLUS12345")
                .is_none()
        );
    }
}

#[cfg(test)]
pub(crate) fn fixture(entries: &[(&str, u16, &[u8])]) -> Vec<u8> {
    let key_start = 20 + entries.len() * 16;
    let mut keys = Vec::new();
    let mut data = Vec::new();
    let mut indices = Vec::new();
    for (key, format, value) in entries {
        indices.extend((keys.len() as u16).to_le_bytes());
        indices.extend(format.to_le_bytes());
        indices.extend((value.len() as u32).to_le_bytes());
        indices.extend((value.len() as u32).to_le_bytes());
        indices.extend((data.len() as u32).to_le_bytes());
        keys.extend(key.as_bytes());
        keys.push(0);
        data.extend_from_slice(value);
    }
    let mut bytes = b"\0PSF".to_vec();
    for value in [
        0x101,
        key_start as u32,
        (key_start + keys.len()) as u32,
        entries.len() as u32,
    ] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(indices);
    bytes.extend(keys);
    bytes.extend(data);
    bytes
}
