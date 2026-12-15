//! Independently implemented metadata readers; see upstream links in MIGRATION.md.
//! Proposals only: these labels never authorize a save destination or a restore.
use crate::discovery_fs::{checked_local_path, checked_metadata, path_key};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

/// A Wii disc's first four ID bytes are its NAND title's low word. Only
/// validated Wii headers may establish this relationship; GameCube cards are
/// shared stores and a filename/title label is not sufficient evidence.
pub(crate) fn wii_save_target(disc_id: &str, platform: Option<&str>) -> Option<String> {
    if platform != Some("wii") || disc_id.len() != 6
        || !disc_id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let low: String = disc_id.as_bytes()[..4].iter().map(|b| format!("{b:02X}")).collect();
    Some(format!("dolphin-wii:00010000{low}"))
}

pub(crate) struct Reader {
    bytes: usize,
    reads: usize,
    identities: BTreeMap<Vec<String>, Result<Option<String>, ()>>,
    cached_titles: BTreeMap<Vec<String>, String>,
    platforms: BTreeMap<Vec<String>, String>,
}
impl Reader {
    pub fn new() -> Self {
        Self {
            bytes: 8 * 1024 * 1024,
            reads: 2048,
            identities: BTreeMap::new(),
            cached_titles: BTreeMap::new(),
            platforms: BTreeMap::new(),
        }
    }
    fn prefix(&mut self, path: &Path, limit: usize, whole: bool) -> Result<Option<Vec<u8>>, ()> {
        checked_local_path(path).map_err(|_| ())?;
        let Some(meta) = checked_metadata(path).map_err(|_| ())? else {
            return Ok(None);
        };
        if !meta.is_file() || whole && meta.len() > limit as u64 {
            return Err(());
        }
        if self.bytes == 0 || meta.len().min(limit as u64) > self.bytes as u64 {
            self.bytes = 0;
            return Err(());
        }
        self.reads = self.reads.checked_sub(1).ok_or(())?;
        let mut bytes = vec![];
        if File::open(path)
            .map_err(|_| ())?
            .take((limit + 1).min(self.bytes) as u64)
            .read_to_end(&mut bytes)
            .is_err()
        {
            self.bytes = 0;
            return Err(());
        }
        self.bytes -= bytes.len();
        // A concurrent growth that reaches the remaining budget cannot turn
        // a truncated XML file into an accepted complete metadata document.
        if whole && (bytes.len() > limit || self.bytes == 0) {
            return Err(());
        }
        bytes.truncate(limit);
        Ok(Some(bytes))
    }
    fn xml(&mut self, path: &Path, limit: usize) -> Result<Option<String>, ()> {
        self.prefix(path, limit, true)?
            .map(|bytes| {
                String::from_utf8(bytes)
                    .map(|s| s.trim_start_matches('\u{feff}').to_owned())
                    .map_err(|_| ())
            })
            .transpose()
    }
    pub fn identity(&mut self, path: &Path, cemu: bool) -> Result<Option<String>, ()> {
        let key = path_key(path);
        if let Some(value) = self.identities.get(&key) {
            return value.clone();
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let result = if cemu && extension == "rpx" {
            self.cemu_rpx(path)
        } else if !cemu && matches!(extension.as_str(), "iso" | "gcm" | "rvz" | "wia") {
            self.disc(path, &extension)
        } else {
            Ok(None)
        };
        self.identities.insert(key, result.clone());
        result
    }
    pub fn cached_identity(&self,path:&Path)->Option<String>{self.cached_titles.get(&path_key(path)).cloned()}
    pub fn platform(&self,path:&Path)->Option<&str>{self.platforms.get(&path_key(path)).map(String::as_str)}
    pub fn matches_disc(&self, path: &Path, known: &str, wanted: &str, installed: Option<&str>) -> bool {
        if let Some(installed) = installed {
            return self.platform(path) == Some("wii") && installed.eq_ignore_ascii_case(known);
        }
        known.eq_ignore_ascii_case(wanted)
            || wii_save_target(known, self.platform(path)).is_some_and(|target|
                target.split_once(':').is_some_and(|(_, id)| id.eq_ignore_ascii_case(wanted)))
    }
    fn cemu_rpx(&mut self, path: &Path) -> Result<Option<String>, ()> {
        let code = path.parent().ok_or(())?;
        let mut result = None;
        let files = [
            code.join("app.xml"),
            code.parent().ok_or(())?.join("meta/meta.xml"),
        ];
        for file in files {
            let Some(text) = self.xml(&file, 64 * 1024)? else {
                continue;
            };
            let xml = roxmltree::Document::parse(&text).map_err(|_| ())?;
            let ids = xml
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "title_id")
                .collect::<Vec<_>>();
            if ids.len() != 1 {
                return Err(());
            }
            let id = hex_id(ids[0].text().ok_or(())?).ok_or(())?;
            if result.as_ref().is_some_and(|old| old != &id) {
                return Err(());
            }
            result = Some(id);
        }
        Ok(result)
    }
    fn disc(&mut self, path: &Path, extension: &str) -> Result<Option<String>, ()> {
        let Some(bytes) = self.prefix(path, 0xd8, false)? else {
            return Ok(None);
        };
        let header = if matches!(extension, "rvz" | "wia") {
            let magic = if extension == "rvz" {
                b"RVZ\x01"
            } else {
                b"WIA\x01"
            };
            if bytes.get(..4) != Some(magic.as_slice()) {
                return Ok(None);
            }
            let size = u32::from_be_bytes(bytes.get(12..16).ok_or(())?.try_into().map_err(|_| ())?)
                as usize;
            if !(0x90..=4096).contains(&size) {
                return Err(());
            }
            if checked_metadata(path).map_err(|_| ())?.ok_or(())?.len() < (0x48 + size) as u64 {
                return Err(());
            }
            bytes.get(0x58..0x78).ok_or(())?
        } else {
            let Some(header) = bytes.get(..32) else {
                return Ok(None);
            };
            header
        };
        let wii = header.get(24..28) == Some([0x5d, 0x1c, 0x9e, 0xa3].as_slice());
        let gc = header.get(28..32) == Some([0xc2, 0x33, 0x9f, 0x3d].as_slice());
        if !wii && !gc {
            return Ok(None);
        }
        let id = header.get(..6).ok_or(())?;
        if !id.iter().all(u8::is_ascii_alphanumeric) {
            return Err(());
        }
        self.platforms.insert(path_key(path),if wii{"wii"}else{"gamecube"}.into());
        Ok(Some(
            String::from_utf8(id.to_ascii_uppercase()).map_err(|_| ())?,
        ))
    }
    pub fn cemu_library(
        &mut self,
        profile: &Path,
        base: &Path,
        wanted: &str,
    ) -> Result<(Vec<PathBuf>, Vec<PathBuf>), ()> {
        let mut paths = BTreeMap::new();
        let mut roots = BTreeMap::new();
        for (name, modern) in [("title_list_cache.xml", true), ("settings.xml", false)] {
            let Some(text) = self.xml(&profile.join(name), 1024 * 1024)? else {
                continue;
            };
            let xml = roxmltree::Document::parse(&text).map_err(|_| ())?;
            if !modern {
                for node in xml
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "GamePaths")
                    .flat_map(|n| {
                        n.children()
                            .filter(|c| c.is_element() && c.tag_name().name() == "Entry")
                    })
                {
                    let path =
                        crate::emulator_settings::configured_path(node.text().ok_or(())?, base)
                            .map_err(|_| ())?;
                    roots.entry(path_key(&path)).or_insert(path);
                }
            }
            let entries = xml.descendants().filter(|n| {
                n.is_element()
                    && if modern {
                        n.tag_name().name() == "title"
                            && n.parent()
                                .is_some_and(|p| p.tag_name().name() == "title_list")
                    } else {
                        n.tag_name().name() == "Entry"
                            && n.parent()
                                .is_some_and(|p| p.tag_name().name() == "GameCache")
                    }
            });
            for entry in entries {
                let id = if modern {
                    entry.attribute("titleId").and_then(hex_id)
                } else {
                    child(entry, "title_id")
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|id| format!("{id:016X}"))
                };
                let Some(id)=id else {continue;};
                // A WUA may list the base title, update and DLC at the same
                // container path. Only base games are launch candidates; those
                // additional entries are not conflicting game identities.
                if !id.starts_with("00050000") { continue; }
                if !wanted.is_empty() && !id.eq_ignore_ascii_case(wanted) {
                    continue;
                }
                let Some(value) = child(entry, "path") else {
                    return Err(());
                };
                self.reads=self.reads.checked_sub(1).ok_or(())?;
                let path =
                    crate::emulator_settings::configured_path(value, base).map_err(|_| ())?;
                let Some(meta) = checked_metadata(&path).map_err(|_| ())? else {
                    continue;
                };
                let candidates = if meta.is_file() {
                    vec![path]
                } else if meta.is_dir() {
                    let code = path.join("code");
                    let Some(meta) = checked_metadata(&code).map_err(|_| ())? else {
                        continue;
                    };
                    if !meta.is_dir() {
                        return Err(());
                    }
                    let mut rows = vec![];
                    for item in std::fs::read_dir(code).map_err(|_| ())? {
                        self.reads = self.reads.checked_sub(1).ok_or(())?;
                        let file = item.map_err(|_| ())?.path();
                        if file
                            .extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|e| e.eq_ignore_ascii_case("rpx"))
                        {
                            rows.push(file);
                        }
                    }
                    rows
                } else {
                    return Err(());
                };
                for path in candidates {
                    checked_local_path(&path).map_err(|_| ())?;
                    if !wanted.is_empty() && path.file_stem().and_then(|s| s.to_str()).is_some_and(|s| {
                        s.split(|c: char| !c.is_ascii_hexdigit())
                            .any(|part| part.len() == 16 && !part.eq_ignore_ascii_case(wanted))
                    }) {
                        return Err(());
                    }
                    if self
                        .identity(&path, true)?
                        .is_some_and(|known| !known.eq_ignore_ascii_case(&id))
                    {
                        continue;
                    }
                    let key=path_key(&path);
                    if self.cached_titles.get(&key).is_some_and(|prior|prior!=&id){self.cached_titles.remove(&key);return Err(())}
                    self.cached_titles.insert(key,id.clone());
                    paths.entry(path_key(&path)).or_insert(path);
                }
            }
        }
        Ok((paths.into_values().collect(), roots.into_values().collect()))
    }
}
fn hex_id(text: &str) -> Option<String> {
    let text = text.trim();
    (text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| text.to_ascii_uppercase())
}
fn child<'a, 'input>(node: roxmltree::Node<'a, 'input>, name: &str) -> Option<&'a str> {
    let mut children = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = children.next()?;
    if children.next().is_some() {
        None
    } else {
        first.text()
    }
}
