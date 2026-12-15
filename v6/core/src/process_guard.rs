//! Shared process policy, independent of OS enumeration and application UI.
//! Match image/argv[0] basenames only, never command-line substrings.
use crate::BackupSource;
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy)]
pub enum ProcessPlatform {
    Windows,
    Linux,
}
pub struct ProcessRecord {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub zombie: bool,
}
pub struct ProcessSnapshot {
    pub complete: bool,
    pub processes: Vec<ProcessRecord>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessBlock {
    Running { pid: u32 },
    InspectionIncomplete,
    BindingRequired,
    InvalidPolicy,
}

fn basename(value: &str, platform: ProcessPlatform) -> Option<String> {
    if value.len() > 32767 || value.chars().any(char::is_control) {
        return None;
    }
    let name = value.rsplit(['/', '\\']).next()?.to_lowercase();
    if name.is_empty() || matches!(name.as_str(), "." | "..") {
        return None;
    }
    Some(match platform {
        ProcessPlatform::Windows => name.strip_suffix(".exe").unwrap_or(&name).to_owned(),
        ProcessPlatform::Linux => name,
    })
}
fn builtin(id: &str, emulator: &str) -> &'static [&'static str] {
    let prefix = id.split(':').next().unwrap_or("").to_ascii_lowercase();
    let label = emulator.to_ascii_lowercase();
    let family = if matches!(
        prefix.as_str(),
        "cemu"
            | "dolphin"
            | "primehack"
            | "melonds"
            | "mgba"
            | "duckstation"
            | "pcsx2"
            | "ppsspp"
            | "retroarch"
            | "rpcs3"
            | "azahar"
            | "citra"
            | "ryujinx"
            | "yuzu"
            | "suyu"
            | "lichii"
            | "vita3k"
            | "xemu"
            | "xenia"
            | "mame"
            | "rmg"
            | "scummvm"
    ) {
        prefix.as_str()
    } else {
        label.as_str()
    };
    match family {
        "wiicompiled" => &["WiiCompiled", "WiiCompiled.exe"],
        "cemu" => &["cemu", "cemu.exe"],
        "dolphin" | "dolphin wii" | "dolphin gamecube" => &[
            "dolphin-emu",
            "dolphin-emu.exe",
            "Dolphin.exe",
            "WiiCompiled",
            "WiiCompiled.exe",
        ],
        "primehack" => &[
            "primehack",
            "primehack-git",
            "primehack.exe",
            "dolphin-emu",
            "dolphin-emu.exe",
            "Dolphin.exe",
        ],
        "melonds" => &["melonDS", "melonDS.exe"],
        "mgba" => &["mgba", "mgba-qt", "mgba.exe", "mgba-qt.exe", "mgba-sdl.exe"],
        "duckstation" => &[
            "duckstation",
            "duckstation-qt",
            "duckstation.exe",
            "duckstation-qt.exe",
            "duckstation-qt-x64-ReleaseLTCG.exe",
        ],
        "pcsx2" => &["pcsx2", "pcsx2-qt", "pcsx2.exe", "pcsx2-qt.exe"],
        "ppsspp" => &[
            "PPSSPPSDL",
            "PPSSPPQt",
            "ppsspp",
            "PPSSPPWindows.exe",
            "PPSSPPWindows64.exe",
        ],
        "retroarch" => &["retroarch", "retroarch.exe"],
        "rpcs3" => &["rpcs3", "rpcs3.exe"],
        "azahar" => &["azahar", "azahar-qt", "azahar.exe", "azahar-qt.exe"],
        "citra" => &["citra", "citra-qt", "citra.exe", "citra-qt.exe"],
        "ryujinx" => &["Ryujinx", "Ryujinx.exe"],
        "yuzu" => &["yuzu", "yuzu-mainline", "yuzu.exe", "yuzu-mainline.exe"],
        "suyu" => &["suyu", "suyu.exe"],
        "lichii" => &["lichii", "lichii.exe", "lichii-cli", "lichii-cli.exe", "eden-cli", "eden-cli.exe"],
        "vita3k" => &["Vita3K", "Vita3K.exe"],
        "xemu" => &["xemu", "xemu.exe"],
        "xenia" => &["xenia", "xenia_canary", "xenia.exe", "xenia_canary.exe"],
        "mame" => &["mame", "mame.exe", "mame64.exe"],
        "rmg" => &["RMG", "RMG.exe"],
        "scummvm" => &["scummvm", "scummvm.exe"],
        _ => &[],
    }
}
pub fn check_process_guard(
    id: &str,
    emulator: &str,
    bindings: &[String],
    platform: ProcessPlatform,
    snapshot: &ProcessSnapshot,
) -> Result<(), ProcessBlock> {
    if id.is_empty() || id.len() > 1024 || emulator.len() > 1024 || bindings.len() > 32 {
        return Err(ProcessBlock::InvalidPolicy);
    }
    let defaults = builtin(id, emulator);
    if defaults.is_empty() && bindings.is_empty() {
        return Err(ProcessBlock::BindingRequired);
    }
    let wanted = defaults
        .iter()
        .copied()
        .chain(bindings.iter().map(String::as_str))
        .map(|name| basename(name, platform).ok_or(ProcessBlock::InvalidPolicy))
        .collect::<Result<HashSet<_>, _>>()?;
    if snapshot.processes.len() > 50_000 {
        return Err(ProcessBlock::InspectionIncomplete);
    }
    for process in &snapshot.processes {
        if process.zombie {
            continue;
        }
        if process.pid == 0 {
            return Err(ProcessBlock::InspectionIncomplete);
        }
        let name = basename(&process.name, platform).ok_or(ProcessBlock::InspectionIncomplete)?;
        let argv = process
            .argv0
            .as_deref()
            .map(|name| basename(name, platform).ok_or(ProcessBlock::InspectionIncomplete))
            .transpose()?;
        if wanted.contains(&name) || argv.as_ref().is_some_and(|name| wanted.contains(name)) {
            return Err(ProcessBlock::Running { pid: process.pid });
        }
    }
    if !snapshot.complete {
        return Err(ProcessBlock::InspectionIncomplete);
    }
    Ok(())
}
pub trait OperationProcessGuard {
    fn ensure_launch_closed(&mut self,_id:&str,_emulator:&str)->Result<(),ProcessBlock>{Err(ProcessBlock::InspectionIncomplete)}
    fn ensure_closed(&mut self, source: &BackupSource) -> Result<(), ProcessBlock>;
    fn ensure_closed_batch(&mut self, sources: &[BackupSource]) -> Result<(), ProcessBlock> {
        for source in sources {
            self.ensure_closed(source)?;
        }
        Ok(())
    }
}
pub struct InventoryProcessGuard<F> {
    platform: ProcessPlatform,
    bindings: BTreeMap<String, Vec<String>>,
    provider: F,
}
impl<F: FnMut() -> ProcessSnapshot> InventoryProcessGuard<F> {
    pub fn new(
        platform: ProcessPlatform,
        bindings: BTreeMap<String, Vec<String>>,
        provider: F,
    ) -> Self {
        Self {
            platform,
            bindings,
            provider,
        }
    }
}
impl<F: FnMut() -> ProcessSnapshot> OperationProcessGuard for InventoryProcessGuard<F> {
    fn ensure_launch_closed(&mut self,id:&str,emulator:&str)->Result<(),ProcessBlock>{
        check_process_guard(id,emulator,self.bindings.get(id).map(Vec::as_slice).unwrap_or(&[]),self.platform,&(self.provider)())
    }
    fn ensure_closed(&mut self, source: &BackupSource) -> Result<(), ProcessBlock> {
        let snapshot = (self.provider)();
        check_process_guard(
            &source.id,
            &source.emulator,
            self.bindings
                .get(&source.id)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            self.platform,
            &snapshot,
        )
    }
    fn ensure_closed_batch(&mut self, sources: &[BackupSource]) -> Result<(), ProcessBlock> {
        let snapshot = (self.provider)();
        for source in sources {
            check_process_guard(
                &source.id,
                &source.emulator,
                self.bindings
                    .get(&source.id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                self.platform,
                &snapshot,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lichii_blocks_active_emulator_on_both_platforms() {
        for (platform,name) in [(ProcessPlatform::Windows,"Lichii.exe"),(ProcessPlatform::Linux,"lichii"),(ProcessPlatform::Windows,"eden-cli.exe")] {
            let snapshot=ProcessSnapshot{complete:true,processes:vec![record(name)]};
            assert_eq!(check_process_guard("lichii:user-save-store","Lichii",&[],platform,&snapshot),Err(ProcessBlock::Running{pid:42}));
        }
    }
    fn record(name: &str) -> ProcessRecord {
        ProcessRecord {
            pid: 42,
            name: name.into(),
            argv0: None,
            zombie: false,
        }
    }
    fn check(
        id: &str,
        emulator: &str,
        name: &str,
        platform: ProcessPlatform,
    ) -> Result<(), ProcessBlock> {
        check_process_guard(
            id,
            emulator,
            &[],
            platform,
            &ProcessSnapshot {
                complete: true,
                processes: vec![record(name)],
            },
        )
    }
    #[test]
    fn retains_linux_dolphin_file_manager_exception_and_exact_basename_matching() {
        assert_eq!(
            check(
                "dolphin:test",
                "Dolphin Wii",
                "dolphin",
                ProcessPlatform::Linux
            ),
            Ok(())
        );
        for name in ["/usr/bin/dolphin-emu", "Dolphin.exe", "WiiCompiled"] {
            assert_eq!(
                check("dolphin:test", "Dolphin Wii", name, ProcessPlatform::Linux),
                Err(ProcessBlock::Running { pid: 42 })
            );
        }
        for name in ["not-cemu.exe", "cemu.exe.backup", "editor --file Cemu.exe"] {
            assert_eq!(
                check("cemu:test", "Cemu", name, ProcessPlatform::Windows),
                Ok(())
            );
        }
        let mut process = record("launcher");
        process.argv0 = Some("/opt/emulators/Cemu.exe".into());
        let mut snapshot = ProcessSnapshot {
            complete: true,
            processes: vec![process],
        };
        assert_eq!(
            check_process_guard("cemu:test", "Cemu", &[], ProcessPlatform::Linux, &snapshot),
            Err(ProcessBlock::Running { pid: 42 })
        );
        snapshot.processes[0].zombie = true;
        assert_eq!(
            check_process_guard("cemu:test", "Cemu", &[], ProcessPlatform::Linux, &snapshot),
            Ok(())
        );
    }
    #[test]
    fn covers_all_v5_families_and_windows_executable_forms() {
        for (family, name) in [
            ("cemu", "CEMU.EXE"),
            ("dolphin", "WiiCompiled.exe"),
            ("primehack", "primehack.exe"),
            ("melonds", "melonDS.exe"),
            ("mgba", "mGBA-Qt.exe"),
            ("duckstation", "duckstation-qt-x64-ReleaseLTCG.exe"),
            ("pcsx2", "pcsx2-qt.exe"),
            ("ppsspp", "PPSSPPWindows64.exe"),
            ("retroarch", "retroarch.exe"),
            ("rpcs3", "rpcs3.exe"),
            ("azahar", "azahar-qt.exe"),
            ("citra", "citra-qt.exe"),
            ("ryujinx", "Ryujinx.exe"),
            ("yuzu", "yuzu-mainline.exe"),
            ("suyu", "suyu.exe"),
            ("vita3k", "Vita3K.exe"),
            ("xemu", "xemu.exe"),
            ("xenia", "xenia_canary.exe"),
            ("mame", "mame64.exe"),
            ("rmg", "RMG.exe"),
            ("scummvm", "scummvm.exe"),
        ] {
            assert_eq!(
                check(
                    &format!("{family}:test"),
                    "Display name can change",
                    name,
                    ProcessPlatform::Windows
                ),
                Err(ProcessBlock::Running { pid: 42 })
            );
        }
    }
    #[test]
    fn incomplete_inspection_and_unknown_custom_game_require_explicit_resolution() {
        let snapshot = ProcessSnapshot {
            complete: false,
            processes: vec![],
        };
        assert_eq!(
            check_process_guard(
                "cemu:test",
                "Cemu",
                &[],
                ProcessPlatform::Windows,
                &snapshot
            ),
            Err(ProcessBlock::InspectionIncomplete)
        );
        let snapshot = ProcessSnapshot {
            complete: true,
            processes: vec![record("Recomp.exe")],
        };
        assert_eq!(
            check_process_guard(
                "quiver:game",
                "Quiver",
                &[],
                ProcessPlatform::Windows,
                &snapshot
            ),
            Err(ProcessBlock::BindingRequired)
        );
        assert_eq!(
            check_process_guard(
                "quiver:game",
                "Quiver",
                &["D:/Portable/Recomp.exe".into()],
                ProcessPlatform::Windows,
                &snapshot
            ),
            Err(ProcessBlock::Running { pid: 42 })
        );
    }
}
