//! Public Wii save labels and installed disc metadata. These identify library
//! entries and launch candidates; save operations use the discovered target.
use std::{fs::File, io::Read, path::Path};

fn metadata_file(path: &Path) -> Option<File> {
    if !crate::discovery_fs::checked_metadata(path).ok()??.is_file() {
        return None;
    }
    crate::snapshot_source::open_source(path).ok()
}

pub(crate) fn banner_name(data: &Path) -> Option<String> {
    let mut banner = metadata_file(&data.join("banner.bin"))?;
    let mut header = [0; 0xa0];
    banner.read_exact(&mut header).ok()?;
    if &header[..4] != b"WIBN" {
        return None;
    }
    let units: Vec<_> = header[0x20..0x60]
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    let value = String::from_utf16(&units).ok()?;
    let name = value.trim();
    (!name.is_empty()
        && !name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        }))
    .then(|| name.to_owned())
}

/// Read the installed title's disc ID (four game/region bytes and two maker
/// bytes). For games with channels the NAND category is 00010004. Several
/// releases can share the four-byte prefix, so require all six for matching.
pub(crate) fn installed_disc(data: &Path, target: &str) -> Option<String> {
    let title = target.strip_prefix("dolphin-wii:")?;
    if title.len() != 16
        || !title.bytes().all(|c| c.is_ascii_hexdigit())
        || !matches!(&title[..8], "00010000" | "00010004")
        || data.file_name()? != "data"
    {
        return None;
    }
    let low = data.parent()?;
    let high = low.parent()?;
    if !low.file_name()?.to_str()?.eq_ignore_ascii_case(&title[8..])
        || !high
            .file_name()?
            .to_str()?
            .eq_ignore_ascii_case(&title[..8])
        || high.parent()?.file_name()? != "title"
    {
        return None;
    }
    let mut tmd = metadata_file(&low.join("content/title.tmd"))?;
    let mut header = [0; 0x1e4];
    tmd.read_exact(&mut header).ok()?;
    let count = u16::from_be_bytes([header[0x1de], header[0x1df]]) as u64;
    if header[..4] != [0, 1, 0, 1]
        || count == 0
        || count > 512
        || tmd.metadata().ok()?.len() < header.len() as u64 + count * 36
        || header[0x18c..0x194] != u64::from_str_radix(title, 16).ok()?.to_be_bytes()
    {
        return None;
    }
    let id = [&header[0x190..0x194], &header[0x198..0x19a]].concat();
    id.iter()
        .all(u8::is_ascii_alphanumeric)
        .then(|| String::from_utf8_lossy(&id).to_ascii_uppercase())
}
