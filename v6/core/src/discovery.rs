use crate::{InspectError, LibraryTarget};
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const MAX_DIRECTORY_ENTRIES: usize = 5000;

fn directories(
    path: &Path,
    budget: &mut crate::discovery_fs::ScanBudget,
) -> Result<Vec<PathBuf>, InspectError> {
    let mut result = Vec::new();
    for child in crate::discovery_fs::children(path, budget)? {
        if crate::discovery_fs::checked_metadata(&child)?.is_some_and(|metadata| metadata.is_dir())
        {
            result.push(child);
        }
    }
    Ok(result)
}

fn title_component(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    (name.len() == 8 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| name.to_ascii_uppercase())
}

fn metadata_name(path: &Path) -> Option<String> {
    const MAX_METADATA_BYTES: u64 = 256 * 1024;
    let metadata = crate::discovery_fs::checked_metadata(path).ok()??;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.len() > MAX_METADATA_BYTES
    {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return None;
    }
    parse_metadata_name(std::str::from_utf8(&bytes).ok()?)
}

fn parse_metadata_name(text: &str) -> Option<String> {
    let options = roxmltree::ParsingOptions {
        nodes_limit: 10_000,
        ..Default::default()
    };
    let document = roxmltree::Document::parse_with_options(text, options).ok()?;
    for tag in ["longname_en", "shortname_en", "longname", "shortname"] {
        for node in document.descendants().filter(|node| node.has_tag_name(tag)) {
            let name = node
                .text()
                .unwrap_or("")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !name.is_empty() && name.chars().count() <= 512 {
                return Some(name);
            }
        }
    }
    None
}

fn read_title_database(path: &Path) -> Result<BTreeMap<String, String>, InspectError> {
    const MAX_DATABASE_BYTES: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| InspectError::FileAccess)?
        .take(MAX_DATABASE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| InspectError::FileAccess)?;
    if bytes.len() as u64 > MAX_DATABASE_BYTES {
        return Err(InspectError::InvalidConfig);
    }
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b';')
        .has_headers(false)
        .flexible(true)
        .comment(Some(b'#'))
        .from_reader(bytes);
    let mut titles = BTreeMap::new();
    for (index, record) in reader.byte_records().enumerate() {
        if index >= 50_000 {
            return Err(InspectError::InvalidConfig);
        }
        let record = record.map_err(|_| InspectError::InvalidConfig)?;
        let (Some(id), Some(name)) = (record.get(0), record.get(1)) else {
            continue;
        };
        let Ok(id) = std::str::from_utf8(id) else { continue };
        let name = match std::str::from_utf8(name) {
            Ok(text) => std::borrow::Cow::Borrowed(text),
            Err(_) => encoding_rs::WINDOWS_1252.decode_without_bom_handling(name).0,
        };
        let id: String = id
            .chars()
            .filter(char::is_ascii_hexdigit)
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let name = name.trim();
        if id.len() == 16 && !name.is_empty() && name.chars().count() <= 512 {
            titles.insert(id, name.to_owned());
        }
    }
    Ok(titles)
}

/// Read Cemu's exact per-title save layout without opening save contents.
pub fn discover_cemu_targets(mlc: &Path) -> Result<Vec<LibraryTarget>, InspectError> {
    discover_cemu_with_database(mlc, None)
}

/// Use an explicitly selected V5 semicolon-delimited title database.
pub fn discover_cemu_with_database(
    mlc: &Path,
    database: Option<&Path>,
) -> Result<Vec<LibraryTarget>, InspectError> {
    discover_cemu_with_options(mlc, database, false)
}

pub fn discover_cemu_with_options(
    mlc: &Path,
    database: Option<&Path>,
    show_system_titles: bool,
) -> Result<Vec<LibraryTarget>, InspectError> {
    let titles = database
        .map(read_title_database)
        .transpose()?
        .unwrap_or_default();
    let save_root = mlc.join("usr/save");
    if !crate::discovery_fs::checked_metadata(&save_root)?.is_some_and(|metadata| metadata.is_dir())
    {
        return Err(InspectError::FileAccess);
    }
    let mut targets = Vec::new();
    let mut remaining = crate::discovery_fs::ScanBudget::limited(MAX_DIRECTORY_ENTRIES);
    for high in directories(&save_root, &mut remaining)? {
        let Some(high_id) = title_component(&high) else {
            continue;
        };
        if high_id == "00050010" && !show_system_titles {
            continue;
        }
        for low in directories(&high, &mut remaining)? {
            let Some(low_id) = title_component(&low) else {
                continue;
            };
            let user = low.join("user");
            if !crate::discovery_fs::checked_metadata(&user)?
                .is_some_and(|metadata| metadata.is_dir())
            {
                continue;
            }
            if targets.len() >= MAX_DIRECTORY_ENTRIES {
                return Err(InspectError::InvalidConfig);
            }
            let title_id = format!("{high_id}{low_id}");
            let metadata = mlc
                .join("usr/title")
                .join(high.file_name().unwrap())
                .join(low.file_name().unwrap())
                .join("meta/meta.xml");
            let xml_name = metadata_name(&metadata);
            let source = if xml_name.is_some() {
                crate::CatalogSource::Adapter
            } else if titles.contains_key(&title_id) {
                crate::CatalogSource::Catalog
            } else {
                crate::CatalogSource::Legacy
            };
            let name = xml_name
                .or_else(|| titles.get(&title_id).cloned())
                .unwrap_or_else(|| {
                    if title_id == "000500001014B800" {
                        "New Super Mario Bros. U".into()
                    } else {
                        format!("Wii U {title_id}")
                    }
                });
            targets.push(LibraryTarget {
                display_emulator: None,
                game: crate::title_identity::nintendo(
                    "wii-u",
                    &title_id,
                    &name,
                    source,
                    "Cemu title directory layout",
                ),
                id: format!("cemu:{title_id}"),
                title_id,
                name,
                emulator: "Cemu".into(),
                kind: "DIR".into(),
                path: user,
                enabled: true,
                review: "Discovered save folder".into(),
            });
        }
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    #[test]
    fn title_database_accepts_legacy_encoding_without_reading_notes_as_utf8() {
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path=std::env::temp_dir().join(format!("saveborne-title-encoding-{}-{stamp}.csv",std::process::id()));
        std::fs::write(&path,b"'000500001F600B00';Paper Mario Color Splash;bad note \xe9\r\n'0005000010171F00';Pok\xe9mon;\r\n").unwrap();
        let titles=super::read_title_database(&path).unwrap();
        assert_eq!(titles["000500001F600B00"],"Paper Mario Color Splash");
        assert_eq!(titles["0005000010171F00"],"Pokémon");std::fs::remove_file(path).unwrap();
    }
    use super::*;

    #[test]
    fn reads_metadata_names_with_v5_priority_and_rejects_bad_xml() {
        let xml = "<menu><shortname_en>Short</shortname_en><longname_en>Game &amp;   More 日本語</longname_en></menu>";
        assert_eq!(
            parse_metadata_name(xml).as_deref(),
            Some("Game & More 日本語")
        );
        assert_eq!(
            parse_metadata_name("<menu><shortname>Fallback</shortname></menu>").as_deref(),
            Some("Fallback")
        );
        assert!(parse_metadata_name("<broken>").is_none());
        assert_eq!(
            parse_metadata_name("<menu><longname_en/><shortname_en>Short</shortname_en></menu>")
                .as_deref(),
            Some("Short")
        );
        assert!(parse_metadata_name("<!DOCTYPE menu [<!ENTITY x SYSTEM 'file:///secret'>]><menu><longname_en>&x;</longname_en></menu>").is_none());
    }

    #[test]
    fn discovers_exact_game_saves_and_preserves_title_identity() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("saveborne-cemu-{}-{unique}", std::process::id()));
        for path in [
            "usr/save/00050000/101abcde/user",
            "usr/save/00050010/10000000/user",
            "usr/save/invalid/101abcde/user",
            "usr/save/00050000/11111111/meta",
        ] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        let save = root.join("usr/save/00050000/101abcde/user/save.dat");
        fs::write(&save, b"synthetic-save").unwrap();
        let metadata_dir = root.join("usr/title/00050000/101abcde/meta");
        fs::create_dir_all(&metadata_dir).unwrap();
        fs::write(
            metadata_dir.join("meta.xml"),
            "<menu><longname_en>Fixture Game 日本語</longname_en></menu>",
        )
        .unwrap();
        let targets = discover_cemu_targets(&root).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(
            discover_cemu_with_options(&root, None, true).unwrap().len(),
            2
        );
        assert_eq!(targets[0].id, "cemu:00050000101ABCDE");
        assert_eq!(targets[0].name, "Fixture Game 日本語");
        let database = root.join("wiiu_titles.csv");
        fs::write(&database, "\u{feff}# fixture\nTitleID;Name\n00050000101abcde;\"Database; Game 日本語\";extra\ninvalid;Skip\n").unwrap();
        let with_database = discover_cemu_with_database(&root, Some(&database)).unwrap();
        assert_eq!(with_database[0].name, "Fixture Game 日本語");
        fs::remove_file(metadata_dir.join("meta.xml")).unwrap();
        let with_database = discover_cemu_with_database(&root, Some(&database)).unwrap();
        assert_eq!(with_database[0].name, "Database; Game 日本語");
        assert_eq!(with_database[0].id, targets[0].id);
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            let root_path: Vec<u16> = root.as_os_str().encode_wide().collect();
            let database_path: Vec<u16> = database.as_os_str().encode_wide().collect();
            let mut output = vec![0; 4096];
            let status = unsafe {
                crate::saveborne_discover_cemu_with_titles(
                    root_path.as_ptr(),
                    root_path.len(),
                    database_path.as_ptr(),
                    database_path.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            };
            assert_eq!(status, 0);
            let end = output.iter().position(|&unit| unit == 0).unwrap();
            let json = String::from_utf16(&output[..end]).unwrap();
            let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(rows[0]["name"], "Database; Game 日本語");
            assert_eq!(rows[0]["id"], targets[0].id);
        }
        fs::write(&database, [0xff, 0xfe, 0xfd]).unwrap();
        assert!(discover_cemu_with_database(&root, Some(&database)).is_err());
        assert_eq!(targets[0].path, save.parent().unwrap());
        assert_eq!(fs::read(&save).unwrap(), b"synthetic-save");
        assert!(discover_cemu_targets(&root.join("missing")).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
