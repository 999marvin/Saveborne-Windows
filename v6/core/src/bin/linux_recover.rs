//! Read-only ext4 source, exclusive staging copies; never installs live saves.
use ext4_view::{Ext4, Ext4Read};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};
struct Source {
    file: File,
    base: u64,
    length: u64,
}
#[derive(Default)]
struct Guards {
    paths: std::collections::BTreeSet<std::path::PathBuf>,
    #[cfg(windows)]
    handles: Vec<*mut std::ffi::c_void>,
}
#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        sharing: u32,
        security: *mut std::ffi::c_void,
        creation: u32,
        flags: u32,
        template: *mut std::ffi::c_void,
    ) -> *mut std::ffi::c_void;
    fn GetFileInformationByHandleEx(
        handle: *mut std::ffi::c_void,
        class: u32,
        output: *mut std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
}
impl Guards {
    fn pin(&mut self, path: &Path) -> Result<(), String> {
        for directory in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if self.paths.contains(directory) {
                continue;
            }
            if !safe_parent(directory) {
                return Err("Redirected or invalid staging parent refused.".into());
            }
            #[cfg(windows)]
            {
                use std::os::windows::ffi::OsStrExt;
                let name = directory
                    .as_os_str()
                    .encode_wide()
                    .chain(Some(0))
                    .collect::<Vec<_>>();
                let handle = unsafe {
                    CreateFileW(
                        name.as_ptr(),
                        0x80000000,
                        1,
                        std::ptr::null_mut(),
                        3,
                        0x02200000,
                        std::ptr::null_mut(),
                    )
                };
                if handle as isize == -1 {
                    return Err("Could not lock staging parent against redirection.".into());
                }
                self.handles.push(handle);
                let mut attrs = [0u32; 2];
                if unsafe { GetFileInformationByHandleEx(handle, 9, attrs.as_mut_ptr().cast(), 8) }
                    == 0
                    || attrs[0] & 0x400 != 0
                    || attrs[0] & 0x10 == 0
                {
                    return Err("Unsafe staging parent refused.".into());
                }
            }
            self.paths.insert(directory.to_path_buf());
        }
        Ok(())
    }
    fn create_parents(&mut self, root: &Path, path: &Path) -> Result<(), String> {
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "Staging path escaped root")?;
        let mut current = root.to_path_buf();
        for component in relative.components() {
            current.push(component);
            match fs::create_dir(&current) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => return Err("Could not create staging folder.".into()),
            };
            self.pin(&current)?;
        }
        Ok(())
    }
}
impl Drop for Guards {
    fn drop(&mut self) {
        #[cfg(windows)]
        for handle in &self.handles {
            unsafe { CloseHandle(*handle) };
        }
    }
}
impl Ext4Read for Source {
    fn read(
        &mut self,
        start: u64,
        dst: &mut [u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Raw Windows volumes require sector-aligned reads. The same adapter
        // works with ordinary filesystem images without ever requesting writes.
        let aligned = start / 4096 * 4096;
        let offset = (start - aligned) as usize;
        let count = offset
            .checked_add(dst.len())
            .ok_or("read length overflow")?;
        let count = count.checked_add(4095).ok_or("read length overflow")? / 4096 * 4096;
        if count > 16 * 1024 * 1024 {
            return Err("oversized filesystem read".into());
        }
        if aligned
            .checked_add(count as u64)
            .is_none_or(|end| end > self.length)
        {
            return Err("read outside selected partition".into());
        }
        let absolute = self
            .base
            .checked_add(aligned)
            .ok_or("partition offset overflow")?;
        let mut bytes = vec![0; count];
        self.file.seek(SeekFrom::Start(absolute))?;
        self.file.read_exact(&mut bytes)?;
        dst.copy_from_slice(&bytes[offset..offset + dst.len()]);
        Ok(())
    }
}
fn component(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|c| c.is_control() || "\\/:<>\"|?*".contains(c))
    {
        return false;
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && "123456789¹²³".contains(stem.chars().last().unwrap()))
}
fn save_directory(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    p.ends_with("/mlc01/usr/save")
        || p.ends_with("/dolphin-emu/wii")
        || p.ends_with("/dolphin-emu/gc")
        || p.ends_with("/riivolution/save/retrowfc")
        || p.ends_with("/psp/savedata")
        || (p.contains("/dev_hdd0/home/") && p.ends_with("/savedata"))
        || p.ends_with("/ux0/user/00/savedata")
        || (p.contains("retroarch") && p.ends_with("/saves"))
        || (p.contains("recomp") && p.ends_with("/userdata"))
        || (p.contains("/mame/") && p.ends_with("/nvram"))
}
fn save_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if matches!(name.as_str(), "rksys.dat" | "rrrating.pul") {
        return true;
    }
    name.rsplit_once('.').is_some_and(|(_, ext)| {
        matches!(
            ext,
            "sav" | "srm" | "dsv" | "eep" | "sra" | "fla" | "gci" | "mcr" | "ps2"
        )
    })
}
fn safe_parent(path: &Path) -> bool {
    path.ancestors().all(|p| {
        fs::symlink_metadata(p).is_ok_and(|m| {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return false;
                }
            }
            m.is_dir() && !m.file_type().is_symlink()
        })
    })
}
fn run() -> Result<(), String> {
    let args = std::env::args_os().skip(1).collect::<Vec<_>>();
    if args.len() < 2 || args.len() % 2 != 0 || args[0] != "--source" {
        return Err("Usage: saveborne-linux-recover --source <image or physical disk> [--offset <bytes> --length <bytes>] [--export <NEW staging directory>]".into());
    }
    let mut base = 0;
    let mut limit = None;
    let mut export = None;
    let mut flags = std::collections::BTreeSet::new();
    for pair in args[2..].chunks_exact(2) {
        if !flags.insert(pair[0].clone()) {
            return Err("Duplicate option refused.".into());
        }
        match pair[0].to_str() {
            Some("--offset") => {
                base = pair[1]
                    .to_str()
                    .and_then(|s| s.parse::<u64>().ok())
                    .ok_or("Invalid partition offset")?
            }
            Some("--length") => {
                limit = Some(
                    pair[1]
                        .to_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .ok_or("Invalid partition length")?,
                )
            }
            Some("--export") => export = Some(std::path::PathBuf::from(&pair[1])),
            _ => return Err("Unknown option refused.".into()),
        }
    }
    let source = File::open(&args[1]).map_err(|e| {
        if e.kind() == io::ErrorKind::PermissionDenied {
            "Read-only disk access denied. Run this command from an administrator terminal.".into()
        } else {
            "Source could not be opened for reading.".to_string()
        }
    })?;
    let length = limit
        .or_else(|| source.metadata().ok().map(|m| m.len()))
        .filter(|n| *n > 0)
        .ok_or("Specify the selected partition length for raw-device access")?;
    let volume = Ext4::load(Box::new(Source {
        file: source,
        base,
        length,
    }))
    .map_err(
        |_| "Source is not a supported, readable ext4 filesystem. No disk changes were made.",
    )?;
    let mut guards = Guards::default();
    let destination = if let Some(path) = export {
        if !path.is_absolute() || !path.parent().is_some_and(safe_parent) {
            return Err(
                "Choose a new absolute staging directory under an ordinary existing local folder."
                    .into(),
            );
        }
        #[cfg(windows)]
        if !matches!(path.components().next(),Some(std::path::Component::Prefix(prefix))if matches!(prefix.kind(),std::path::Prefix::Disk(_)))
        {
            return Err("Staging must use an ordinary local drive path.".into());
        }
        guards.pin(path.parent().ok_or("Missing staging parent")?)?;
        fs::create_dir(&path).map_err(|_|"Staging directory already exists or could not be created; nothing was overwritten.")?;
        guards.pin(&path)?;
        Some(path)
    } else {
        None
    };
    let mut stack = vec![("/".to_string(), false, 0usize)];
    let mut visited = 0usize;
    let mut total = 0u64;
    let mut records = Vec::new();
    let mut unreadable = 0usize;
    while let Some((path, inside, depth)) = stack.pop() {
        visited += 1;
        if visited > 250_000 || depth > 64 {
            return Err(
                "Scan limit reached. Retain any staging copies; no live saves were changed.".into(),
            );
        }
        let entries = match volume.read_dir(path.as_str()) {
            Ok(v) => v,
            Err(_) => {
                unreadable += 1;
                continue;
            }
        };
        for entry in entries {
            let entry = match entry {
                Ok(v) => v,
                Err(_) => {
                    unreadable += 1;
                    continue;
                }
            };
            let raw = entry.path();
            let Ok(path) = raw.to_str() else {
                unreadable += 1;
                continue;
            };
            let name = path.rsplit('/').next().unwrap_or("");
            if name == "." || name == ".." {
                continue;
            }
            let kind = entry
                .file_type()
                .map_err(|_| "Could not inspect a source entry.")?;
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                if matches!(
                    name,
                    "proc"
                        | "sys"
                        | "dev"
                        | ".git"
                        | ".cache"
                        | "node_modules"
                        | "roms"
                        | "ROMs"
                        | "lost+found"
                ) || path.ends_with("/steamapps/common")
                {
                    continue;
                }
                let recognized = inside || save_directory(path);
                stack.push((path.into(), recognized, depth + 1));
            } else if kind.is_regular_file() && (inside || save_file(name)) {
                if !path.trim_start_matches('/').split('/').all(component) {
                    unreadable += 1;
                    continue;
                }
                let metadata = entry
                    .metadata()
                    .map_err(|_| "Could not inspect a candidate save.")?;
                let length = metadata.len();
                if length > 4 * 1024 * 1024 * 1024
                    || total.saturating_add(length) > 64 * 1024 * 1024 * 1024
                    || records.len() >= 100_000
                {
                    return Err(
                        "Recovery size/file limit reached; retained staging copies are unchanged."
                            .into(),
                    );
                }
                total += length;
                let mut record = serde_json::json!({"source":path,"bytes":length,"status":"candidate; Windows destination not yet approved"});
                if let Some(root) = &destination {
                    let target = root.join(path.trim_start_matches('/'));
                    let parent = target.parent().ok_or("Invalid staging path")?;
                    guards.create_parents(root, parent)?;
                    if !safe_parent(parent) {
                        return Err("Redirected staging directory refused.".into());
                    }
                    let mut output=OpenOptions::new().write(true).create_new(true).open(&target).map_err(|_|"Staging collision or unsafe filename; no existing file was overwritten.")?;
                    let mut input = volume
                        .open(path)
                        .map_err(|_| "Source save could not be opened.")?;
                    let mut buffer = vec![0; 128 * 1024];
                    let mut hash = Sha256::new();
                    let mut copied = 0u64;
                    loop {
                        let count = input
                            .read_bytes(&mut buffer)
                            .map_err(|_| "Source save read failed.")?;
                        if count == 0 {
                            break;
                        }
                        copied += count as u64;
                        if copied > length {
                            return Err("Source size changed during copy.".into());
                        }
                        output
                            .write_all(&buffer[..count])
                            .map_err(|_| "Staging write failed; partial copy retained.")?;
                        hash.update(&buffer[..count]);
                    }
                    if copied != length {
                        return Err("Source size changed during copy.".into());
                    }
                    output.sync_all().map_err(|_| "Staging flush failed.")?;
                    record["sha256"] = serde_json::json!(format!("{:x}", hash.finalize()));
                    record["staged"] = serde_json::json!(target);
                }
                records.push(record);
            }
        }
    }
    let report = serde_json::json!({"source_read_only":true,"live_saves_modified":false,"candidate_files":records.len(),"candidate_bytes":total,"unreadable_or_skipped":unreadable,"files":records});
    if let Some(root) = destination {
        let mut manifest = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join("recovery-manifest.json"))
            .map_err(|_| "Could not create recovery manifest.")?;
        serde_json::to_writer_pretty(&mut manifest, &report)
            .map_err(|_| "Could not write recovery manifest.")?;
        manifest
            .sync_all()
            .map_err(|_| "Could not flush recovery manifest.")?;
    }
    println!("{}", report);
    Ok(())
}
fn main() {
    if let Err(message) = run() {
        eprintln!("{message}");
        std::process::exit(1)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn candidates_are_conservative() {
        assert!(save_directory("/home/u/.local/share/Cemu/mlc01/usr/save"));
        assert!(save_file("RRRating.pul"));
        assert!(!save_file("config.json"));
        assert!(!save_directory("/home/u/.local/share/Cemu/mlc01/usr/title"));
    }
    #[test]
    fn staging_components_reject_escape_and_devices() {
        for bad in ["..", "a:b", "CON", "aux.txt", "slot.", "LPT1"] {
            assert!(!component(bad));
        }
        assert!(component("slot.sav"));
    }
    #[test]
    fn source_reads_stay_inside_partition() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "saveborne-readonly-partition-{}-{nonce}.bin",
            std::process::id()
        ));
        {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            f.write_all(&[0; 4096]).unwrap();
            f.write_all(&[7; 4096]).unwrap();
        }
        {
            let mut source = Source {
                file: File::open(&path).unwrap(),
                base: 4096,
                length: 4096,
            };
            let mut bytes = [0; 3];
            source.read(3, &mut bytes).unwrap();
            assert_eq!(bytes, [7; 3]);
            assert!(source.read(4095, &mut bytes).is_err());
        }
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("saveborne-readonly-partition-")
        );
        fs::remove_file(path).unwrap();
    }
}
