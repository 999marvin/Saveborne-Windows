use crate::discovery_fs::{checked_metadata, is_redirect};
use std::collections::{HashSet, VecDeque};
use std::fs::{self, ReadDir};
use std::path::PathBuf;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ExecutableLocation {
    pub adapter: String,
    pub executable: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SaveLocationKind {
    QuiverLibrary,
    WiiNand,
    RetroRewindNand,
    RetroRewindPack,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct SaveLocationHint {
    pub kind: SaveLocationKind,
    pub path: PathBuf,
}

fn name_is(path: &std::path::Path, expected: &str) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(expected))
}

/// Infer only documented save layouts from filenames. Save bytes are not opened.
fn save_hint(path: &std::path::Path) -> Option<SaveLocationHint> {
    let parent = path.parent()?;
    if ["apps.json", "games.json", "installs.json", "library.json"]
        .iter()
        .any(|name| name_is(path, name))
        && crate::quiver::is_library_root(parent)
    {
        return Some(SaveLocationHint {
            kind: SaveLocationKind::QuiverLibrary,
            path: parent.into(),
        });
    }
    if name_is(path, "RRRating.pul")
        && name_is(parent, "RetroRewind6")
        && name_is(parent.parent()?, "Pulsar")
        && name_is(parent.parent()?.parent()?, "shared2")
    {
        return Some(SaveLocationHint {
            kind: SaveLocationKind::RetroRewindNand,
            path: parent.ancestors().nth(3)?.into(),
        });
    }
    if !name_is(path, "rksys.dat") {
        return None;
    }
    let save = if ["RMCP", "RMCE", "RMCJ", "RMCK"]
        .iter()
        .any(|region| name_is(parent, region))
    {
        parent.parent()?
    } else {
        parent
    };
    if name_is(save, "RetroWFC")
        && name_is(save.parent()?, "save")
        && name_is(save.parent()?.parent()?, "riivolution")
    {
        return Some(SaveLocationHint {
            kind: SaveLocationKind::RetroRewindPack,
            path: save.into(),
        });
    }
    if name_is(parent, "data") {
        let low = parent.parent()?;
        let high = low.parent()?;
        if ["524d4350", "524d4345", "524d434a", "524d434b"]
            .iter()
            .any(|value| name_is(low, value))
            && ["00010000", "00010004"]
                .iter()
                .any(|value| name_is(high, value))
            && name_is(high.parent()?, "title")
        {
            return Some(SaveLocationHint {
                kind: SaveLocationKind::WiiNand,
                path: high.parent()?.parent()?.into(),
            });
        }
    }
    None
}

#[derive(serde::Serialize)]
pub struct LocationSearchProgress {
    pub entries_examined: u64,
    pub skipped: u64,
    pub found: Vec<ExecutableLocation>,
    pub save_hints: Vec<SaveLocationHint>,
    pub complete: bool,
}

/// Incremental metadata-only inventory. The host supplies volumes and priority seeds.
/// Each step bounds work and the depth-first cursor keeps directory handles bounded.
pub struct LocationSearch {
    roots: VecDeque<PathBuf>,
    stack: Vec<ReadDir>,
    found: HashSet<PathBuf>,
    save_hints: HashSet<(SaveLocationKind, PathBuf)>,
    examined: u64,
    skipped: u64,
}

pub(crate) fn adapter_for_executable(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "cemu.exe" => Some("cemu"),
        "dolphin.exe" | "dolphin-emu.exe" => Some("dolphin"),
        "primehack.exe" => Some("primehack"),
        "melonds.exe" => Some("melonds"),
        "mgba.exe" | "mgba-qt.exe" => Some("mgba"),
        "duckstation.exe" | "duckstation-qt.exe" | "duckstation-qt-x64-releaseltcg.exe" => {
            Some("duckstation")
        }
        "pcsx2.exe" | "pcsx2-qt.exe" => Some("pcsx2"),
        "ppssppwindows64.exe" | "ppssppwindows.exe" => Some("ppsspp"),
        "retroarch.exe" => Some("retroarch"),
        "rpcs3.exe" => Some("rpcs3"),
        "azahar.exe" | "azahar-qt.exe" => Some("azahar"),
        "citra.exe" | "citra-qt.exe" => Some("citra"),
        "ryujinx.exe" => Some("ryujinx"),
        "yuzu.exe" => Some("yuzu"),
        "suyu.exe" => Some("suyu"),
        "lichii.exe" => Some("lichii"),
        "vita3k.exe" => Some("vita3k"),
        "xemu.exe" => Some("xemu"),
        "xenia.exe" | "xenia_canary.exe" => Some("xenia"),
        "mame.exe" => Some("mame"),
        "rmg.exe" => Some("rmg"),
        "scummvm.exe" => Some("scummvm"),
        "wheelwizard.exe" | "wiicompiled.exe" => Some("wheelwizard"),
        "quiverlauncher.exe" | "quiver-launcher.exe" => Some("quiver"),
        _ => None,
    }
}

impl LocationSearch {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        let mut seen = HashSet::new();
        let roots = roots
            .into_iter()
            .filter(|path| seen.insert(path.clone()))
            .collect();
        Self {
            roots,
            stack: Vec::new(),
            found: HashSet::new(),
            save_hints: HashSet::new(),
            examined: 0,
            skipped: 0,
        }
    }

    pub fn step(&mut self, entry_budget: usize) -> LocationSearchProgress {
        let mut found = Vec::new();
        let mut save_hints = Vec::new();
        let limit = entry_budget.min(10_000) as u64;
        let started = self.examined;
        while self.examined - started < limit && found.len() + save_hints.len() < 16 {
            if self.stack.is_empty() {
                let Some(root) = self.roots.pop_front() else {
                    break;
                };
                if crate::quiver::is_library_root(&root)
                    && self
                        .save_hints
                        .insert((SaveLocationKind::QuiverLibrary, root.clone()))
                {
                    save_hints.push(SaveLocationHint {
                        kind: SaveLocationKind::QuiverLibrary,
                        path: root.clone(),
                    });
                }
                match checked_metadata(&root) {
                    Ok(Some(metadata)) if metadata.is_dir() => match fs::read_dir(root) {
                        Ok(entries) => self.stack.push(entries),
                        Err(_) => self.skipped += 1,
                    },
                    _ => self.skipped += 1,
                }
                continue;
            }
            let Some(entry) = self.stack.last_mut().unwrap().next() else {
                self.stack.pop();
                continue;
            };
            self.examined += 1;
            let Ok(entry) = entry else {
                self.skipped += 1;
                continue;
            };
            // Windows directory enumeration already carries this metadata.
            // DirEntry::metadata does not follow symlinks on either platform.
            let Ok(metadata) = entry.metadata() else {
                self.skipped += 1;
                continue;
            };
            if is_redirect(&metadata) {
                self.skipped += 1;
                continue;
            }
            if metadata.is_dir() {
                if self.stack.len() >= 128 {
                    self.skipped += 1;
                    continue;
                }
                let path = entry.path();
                // Recheck the directory and its ancestors before descent; the
                // enumeration record could predate a redirect replacement.
                if !checked_metadata(&path)
                    .ok()
                    .flatten()
                    .is_some_and(|m| m.is_dir())
                {
                    self.skipped += 1;
                    continue;
                }
                match fs::read_dir(path) {
                    Ok(entries) => self.stack.push(entries),
                    Err(_) => self.skipped += 1,
                }
            } else if metadata.is_file() {
                let name = entry.file_name();
                if name.eq_ignore_ascii_case("rksys.dat")
                    || name.eq_ignore_ascii_case("RRRating.pul")
                    || ["apps.json", "games.json", "installs.json", "library.json"]
                        .iter()
                        .any(|key| name.eq_ignore_ascii_case(key))
                {
                    if let Some(hint) = save_hint(&entry.path()) {
                        if self.save_hints.insert((hint.kind, hint.path.clone())) {
                            save_hints.push(hint);
                        }
                    }
                }
                let Some(adapter) = name.to_str().and_then(adapter_for_executable) else {
                    continue;
                };
                let path = entry.path();
                if self.found.insert(path.clone()) {
                    found.push(ExecutableLocation {
                        adapter: adapter.into(),
                        executable: path,
                    });
                }
            }
        }
        LocationSearchProgress {
            entries_examined: self.examined,
            skipped: self.skipped,
            found,
            save_hints,
            complete: self.stack.is_empty() && self.roots.is_empty(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_rating_and_profile_layouts_on_arbitrary_roots_without_reading_save_bytes() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-save-hints-{}-{unique}",
            std::process::id()
        ));
        for relative in [
            "drive-a/Unusual/NAND/shared2/Pulsar/RetroRewind6/RRRating.pul",
            "drive-a/Unusual/NAND/title/00010004/524d4350/data/rksys.dat",
            "drive-b/Mods/riivolution/save/RetroWFC/RMCP/rksys.dat",
            "drive-b/Random/rksys.dat",
            "drive-b/Random/RRRating.pul",
        ] {
            let path = root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, b"not-a-valid-save-format").unwrap();
        }
        let mut search = LocationSearch::new(vec![root.join("drive-a"), root.join("drive-b")]);
        let mut hints = Vec::new();
        let mut previous = 0;
        loop {
            let progress = search.step(2);
            assert!(progress.entries_examined - previous <= 2);
            previous = progress.entries_examined;
            assert!(progress.found.is_empty());
            hints.extend(progress.save_hints);
            if progress.complete {
                break;
            }
        }
        assert_eq!(hints.len(), 3);
        assert!(
            hints
                .iter()
                .any(|hint| hint.kind == SaveLocationKind::RetroRewindNand
                    && hint.path == root.join("drive-a/Unusual/NAND"))
        );
        assert!(
            hints
                .iter()
                .any(|hint| hint.kind == SaveLocationKind::WiiNand
                    && hint.path == root.join("drive-a/Unusual/NAND"))
        );
        assert!(
            hints
                .iter()
                .any(|hint| hint.kind == SaveLocationKind::RetroRewindPack
                    && hint.path == root.join("drive-b/Mods/riivolution/save/RetroWFC"))
        );
        assert_eq!(
            fs::read(root.join("drive-b/Random/RRRating.pul")).unwrap(),
            b"not-a-valid-save-format"
        );
        let expected = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(root.file_name().unwrap());
        assert_eq!(fs::canonicalize(&root).unwrap(), expected);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn incrementally_finds_portable_executables_on_multiple_roots() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-location-search-{}-{unique}",
            std::process::id()
        ));
        for path in [
            "drive-a/Unusual/Deep/Install/Dolphin.exe",
            "drive-b/Portable/PPSSPPWindows64.exe",
            "drive-b/Other/not-an-emulator.exe",
        ] {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"fixture-executable").unwrap();
        }
        let mut search = LocationSearch::new(vec![
            root.join("drive-a"),
            root.join("drive-b"),
            root.join("missing"),
        ]);
        let mut found = Vec::new();
        let mut previous = 0;
        loop {
            let progress = search.step(1);
            assert!(progress.entries_examined - previous <= 1);
            previous = progress.entries_examined;
            found.extend(progress.found);
            if progress.complete {
                break;
            }
        }
        found.sort_by(|left, right| left.adapter.cmp(&right.adapter));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].adapter, "dolphin");
        assert_eq!(found[1].adapter, "ppsspp");
        fs::remove_dir_all(root).unwrap();
    }
}
