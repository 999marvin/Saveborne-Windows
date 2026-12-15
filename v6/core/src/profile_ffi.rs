//! Narrow secret-in/status-out native profile boundary. No credentials in output.
use crate::{ConfigurationError, ConfigurationStore, SaveborneConfiguration};
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(test)]
mod retro_rewind_tests;

#[repr(C)]
pub struct WideName {
    text: *const u16,
    length: usize,
}
pub(crate) type ProcessCheck = unsafe extern "C" fn(
    *mut std::ffi::c_void,
    *const u16,
    usize,
    *const u16,
    usize,
    *const WideName,
    usize,
) -> u32;
struct NativeGuard {
    callback: ProcessCheck,
    context: *mut std::ffi::c_void,
    bindings: std::collections::BTreeMap<String, Vec<String>>,
}
impl crate::OperationProcessGuard for NativeGuard {
    fn ensure_closed(&mut self, source: &crate::BackupSource) -> Result<(), crate::ProcessBlock> {
        self.ensure_launch_closed(&source.id,&source.emulator)
    }
    fn ensure_launch_closed(&mut self, source_id:&str, source_emulator:&str) -> Result<(), crate::ProcessBlock> {
        let id = source_id.encode_utf16().collect::<Vec<_>>();
        let emulator = source_emulator.encode_utf16().collect::<Vec<_>>();
        let bindings = self
            .bindings
            .get(source_id)
            .into_iter()
            .flatten()
            .map(|s| s.encode_utf16().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        let names = bindings
            .iter()
            .map(|s| WideName {
                text: s.as_ptr(),
                length: s.len(),
            })
            .collect::<Vec<_>>();
        match unsafe {
            (self.callback)(
                self.context,
                id.as_ptr(),
                id.len(),
                emulator.as_ptr(),
                emulator.len(),
                names.as_ptr(),
                names.len(),
            )
        } {
            0 => Ok(()),
            1 => Err(crate::ProcessBlock::Running { pid: 0 }),
            3 => Err(crate::ProcessBlock::BindingRequired),
            _ => Err(crate::ProcessBlock::InspectionIncomplete),
        }
    }
}
// Re-read protected bindings for every guard batch. A worker must not retain a
// stale executable policy across separate profile loads or a running game.
pub(crate) struct ProfileProcessGuard<'a> {
    pub(crate) parent: &'a Path,
    pub(crate) key: &'a [u8],
    pub(crate) callback: ProcessCheck,
    pub(crate) context: *mut std::ffi::c_void,
}
impl crate::OperationProcessGuard for ProfileProcessGuard<'_> {
    fn ensure_launch_closed(&mut self,id:&str,emulator:&str)->Result<(),crate::ProcessBlock>{
        let store=ConfigurationStore::open_existing(self.parent).map_err(|_|crate::ProcessBlock::InspectionIncomplete)?;
        let(config,_)=store.load(self.key).map_err(|_|crate::ProcessBlock::InspectionIncomplete)?.ok_or(crate::ProcessBlock::InspectionIncomplete)?;
        let mut guard=NativeGuard{callback:self.callback,context:self.context,bindings:config.operation_process_bindings().map_err(|_|crate::ProcessBlock::InspectionIncomplete)?};
        guard.ensure_launch_closed(id,emulator)
    }
    fn ensure_closed(&mut self, source: &crate::BackupSource) -> Result<(), crate::ProcessBlock> {
        self.ensure_closed_batch(std::slice::from_ref(source))
    }
    fn ensure_closed_batch(
        &mut self,
        sources: &[crate::BackupSource],
    ) -> Result<(), crate::ProcessBlock> {
        let load = || -> Result<_, crate::ConfigurationError> {
            let store = ConfigurationStore::open_existing(self.parent)?;
            let (config, _) = store
                .load(self.key)?
                .ok_or(ConfigurationError::InvalidStore)?;
            config.operation_process_bindings()
        };
        let bindings = load().map_err(|_| crate::ProcessBlock::InspectionIncomplete)?;
        let mut guard = NativeGuard {
            callback: self.callback,
            context: self.context,
            bindings,
        };
        guard.ensure_closed_batch(sources)
    }
}
#[derive(serde::Deserialize)]
struct BackupRequest {
    source: crate::BackupSource,
    reuse_snapshot: Option<String>,
    created_at: String,
    device: String,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SteamRootsRequest {
    roots: Vec<std::path::PathBuf>,
}
#[derive(serde::Serialize)]
struct SteamAccountPreview<'a> {
    instance_id: &'a str,
    user_directory_name: &'a str,
    installation: &'a Path,
}
/// Discover and remember scoped metadata, never writes to Steam. Encoding is
/// bounded before any protected-profile commit. No current account is inferred.
/// # Safety
/// Same independent readable input/writable output contract as profile_discover.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_steam_accounts(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=1048576).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null() || key_len != 64 || request.is_null() || !(1..=1048576).contains(&request_len)
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let request: SteamRootsRequest = serde_json::from_slice(request).map_err(|_| 1u32)?;
        let store = ConfigurationStore::open_existing(Path::new(&parent)).map_err(status)?;
        let (mut config, revision) = store.load(&key).map_err(status)?.ok_or(3u32)?;
        let roots=config.steam_discovery_roots(&request.roots).map_err(status)?;
        let accounts = crate::discover_steam_account_instances(&roots).map_err(status)?;
        let preview: Vec<_> = accounts
            .iter()
            .map(|account| SteamAccountPreview {
                instance_id: account.id(),
                user_directory_name: account.user_directory_name(),
                installation: account.installation(),
            })
            .collect();
        let text = crate::native_json::utf16_result(&preview, capacity).map_err(|_| 2u32)?;
        let mut changed = false;
        for account in &accounts {
            changed |= config
                .register_steam_account_instance(account)
                .map_err(status)?;
        }
        if changed {
            store.save(&config, &key, Some(&revision)).map_err(status)?;
        } else {
            let (_, current) = store.load(&key).map_err(status)?.ok_or(3u32)?;
            if current != revision {
                return Err(5);
            }
        }
        Ok(text)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
/// Persist only trusted-host portable roots/executable hints. The legacy config
/// field and shell known-folder paths are not persisted or imported.
/// # Safety
/// Independent readable path/key/request buffers; request is bounded UTF8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_remember_discovery(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
) -> u32 {
    if key.is_null() || key_len != 64 || request.is_null() || !(1..=1048576).contains(&request_len)
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    match std::panic::catch_unwind(|| -> Result<(), u32> {
        let request: crate::WindowsScanRequest =
            serde_json::from_slice(request).map_err(|_| 1u32)?;
        let store = ConfigurationStore::open_existing(Path::new(&parent)).map_err(status)?;
        let (mut config, revision) = store.load(&key).map_err(status)?.ok_or(3u32)?;
        if config
            .remember_windows_discovery_context(&request)
            .map_err(status)?
        {
            store.save(&config, &key, Some(&revision)).map_err(status)?;
        } else {
            let (_, current) = store.load(&key).map_err(status)?.ok_or(3u32)?;
            if current != revision {
                return Err(5);
            }
        }
        Ok(())
    }) {
        Ok(Ok(())) => 0,
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}

/// Discover using the encrypted profile directly; never emits plaintext settings.
/// # Safety
/// Same bounded path/key/request/output contract as profile_backup, without a callback.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_discover(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    unsafe {
        discover_profile(
            parent,
            parent_len,
            key,
            key_len,
            request,
            request_len,
            output,
            capacity,
            None,
        )
    }
}
/// Native host must hold an owned/private pinned Catalog-v1 directory below the
/// pinned profile throughout this call. Catalog failure does not hide saves.
/// # Safety
/// Same buffers as profile_discover; catalog_status must be writable. Status:
/// 0 indexed, 2 unsafe root, 3 unsupported/foreign store, 4 busy, 5 unavailable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_discover_indexed(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
    catalog_status: *mut u32,
) -> u32 {
    if catalog_status.is_null() {
        return 1;
    }
    unsafe {
        catalog_status.write(5);
        discover_profile(
            parent,
            parent_len,
            key,
            key_len,
            request,
            request_len,
            output,
            capacity,
            Some(&mut *catalog_status),
        )
    }
}
unsafe fn discover_profile(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
    catalog_status: Option<&mut u32>,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || request_len == 0
        || request_len > 1024 * 1024
        || output.is_null()
        || capacity < 4096
        || capacity > 1048576
    {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let indexed = catalog_status.is_some();
    match std::panic::catch_unwind(|| -> Result<(Vec<u16>, u32), u32> {
        let scan =
            serde_json::from_slice::<crate::WindowsScanRequest>(request).map_err(|_| 1u32)?;
        let (config, _) = ConfigurationStore::open_existing(Path::new(&parent))
            .map_err(status)?
            .load(&key)
            .map_err(status)?
            .ok_or(3u32)?;
        let mut targets =
            crate::batch_discovery::discover_windows_profile(scan.clone(), &config).map_err(|_| 3u32)?;
        let mut roms=crate::rom_library::discover(scan,&config,&targets);
        let receipt = indexed.then(|| {
            crate::GameCatalog::open(&Path::new(&parent).join("Catalog-v1"), true).and_then(
                |mut db| {
                    let _ = db.enrich_discovery_names(&mut targets, &config);
                    db.enrich_rom_names(&mut roms,&config);
                    db.record_discovery(&targets)
                },
            )
        });
        let catalog_code = match receipt.as_ref() {
            None | Some(Ok(_)) => 0,
            Some(Err(crate::CatalogError::UnsafePath)) => 2,
            Some(Err(
                crate::CatalogError::UnsupportedSchema | crate::CatalogError::ForeignDatabase,
            )) => 3,
            Some(Err(crate::CatalogError::Busy | crate::CatalogError::Changed)) => 4,
            Some(Err(_)) => 5,
        };
        let mut value = serde_json::to_value(&targets).map_err(|_| 3u32)?;
        if let Some(Ok(report)) = receipt {
            for (row, binding) in value
                .as_array_mut()
                .ok_or(3u32)?
                .iter_mut()
                .zip(report.bindings)
            {
                row["catalog_instance_id"] = serde_json::json!(binding.instance_id);
                row["catalog_game_id"] = serde_json::json!(binding.game_id);
            }
        }
        value.as_array_mut().ok_or(3u32)?.extend(roms.iter().map(|r|{let mut row=r.as_row();if let Some(name)=config.target_display_name(&r.id){row["name"]=serde_json::json!(name)}row}));
        let mut latest = std::collections::BTreeMap::new();
        value.as_array_mut().ok_or(3u32)?.retain(|row|!config.target_hidden(row["id"].as_str().unwrap_or("")));
        // The selected vault may be unavailable. Local discovery must still work.
        if let Some(history) = config.selected_cloud_route().ok().flatten()
            .filter(|route| route.provider() == "google-drive")
            .and_then(|route| config.cloud_history(route.id()).ok())
        {
            history.annotate_library_versions(value.as_array_mut().ok_or(3u32)?);
        }
        if let Ok(history) = crate::local_snapshot_history(&Path::new(&parent).join("Backups")) {
            for snapshot in history.snapshots {
                for target in snapshot.targets {
                    latest
                        .entry(target.id)
                        .or_insert_with(|| (snapshot.created_at.clone(), snapshot.id.clone()));
                }
            }
        }
        for row in value.as_array_mut().ok_or(3u32)? {
            let (last, snapshot_id) = row["id"]
                .as_str()
                .and_then(|id| latest.get(id))
                .cloned()
                .unwrap_or_default();
            row["last_backup"] = serde_json::json!(last);
            if !snapshot_id.is_empty() { row["last_backup_id"] = serde_json::json!(snapshot_id); }
            row["artwork_path"] = serde_json::json!(
                row["id"]
                    .as_str()
                    .and_then(|id| config.target_artwork(id))
                    .unwrap_or("")
            );
            let (x,y)=config.artwork_crop(row["id"].as_str().unwrap_or(""));row["artwork_crop_x"]=serde_json::json!(x);row["artwork_crop_y"]=serde_json::json!(y);
        }
        Ok((
            crate::native_json::utf16_result(&value, capacity).map_err(|_| 3u32)?,
            catalog_code,
        ))
    }) {
        Ok(Ok((text, code))) => {
            if let Some(status) = catalog_status {
                *status = code;
            }
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(e)) => e,
        Err(_) => 7,
    }
}
#[derive(serde::Deserialize)]
struct BindingRequest {
    id: String,
    executable: std::path::PathBuf,
}
/// Add a selected executable to the profile's guard policy, preserving other bindings.
/// # Safety
/// Same readable path/key/request contract as profile_backup. No output buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_bind_process(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || request_len == 0
        || request_len > 128 * 1024
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    match std::panic::catch_unwind(|| -> Result<(), u32> {
        let request: BindingRequest = serde_json::from_slice(request).map_err(|_| 1u32)?;
        crate::discovery_fs::checked_local_path(&request.executable).map_err(|_| 2u32)?;
        if !request
            .executable
            .extension()
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("exe"))
            || !std::fs::metadata(&request.executable).is_ok_and(|m| m.is_file())
        {
            return Err(2);
        }
        let store = ConfigurationStore::open_existing(Path::new(&parent)).map_err(status)?;
        let (mut config, revision) = store.load(&key).map_err(status)?.ok_or(3u32)?;
        let mut bindings = config
            .process_bindings()
            .map_err(status)?
            .remove(&request.id)
            .unwrap_or_default();
        let executable = request.executable.to_str().ok_or(2u32)?.to_owned();
        if !bindings.iter().any(|b| b.eq_ignore_ascii_case(&executable)) {
            bindings.push(executable);
        }
        config
            .set_process_binding(&request.id, bindings)
            .map_err(status)?;
        store.save(&config, &key, Some(&revision)).map_err(status)?;
        Ok(())
    }) {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => e,
        Err(_) => 7,
    }
}

/// Capture an immutable backup, allowing SmartSync to reuse verified unchanged data.
/// # Safety
/// Same path/key requirements as profile_import. Request is readable UTF-8 of
/// request_len bytes. Callback/context remain valid synchronously throughout.
/// Output must contain capacity writable UTF-16 units, separate from inputs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_backup(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    callback: Option<ProcessCheck>,
    context: *mut std::ffi::c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || request_len == 0
        || request_len > 128 * 1024
        || output.is_null()
        || capacity < 4096
        || capacity > 1024 * 1024
    {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let Some(callback) = callback else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let result = std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let mut request: BackupRequest = serde_json::from_slice(request).map_err(|_| 1u32)?;
        let store = ConfigurationStore::open_existing(Path::new(&parent)).map_err(status)?;
        let (config, _) = store.load(&key).map_err(status)?.ok_or(3u32)?;
        // The reviewed rating binding is shared with session capture. Never
        // silently create a profile-only Retro Rewind backup when it is absent.
        if request.source.id == "dolphin:retrorewind" && request.source.rating_companion.is_none() {
            if request.source.emulator=="WiiCompiled" {
                if request.source.paired_store.is_none(){request.source.paired_store=config.path_override("saveborne-companion:dolphin:retrorewind:nand").map(Into::into);}
            }else{
                request.source.rating_companion = config.path_override("saveborne-companion:dolphin:retrorewind:rrrating").map(Into::into);
            }
        }
        config
            .authorize_backup_source(&request.source)
            .map_err(|_| 10u32)?;
        let recovery = config.backup_key().map_err(|_| 8u32)?;
        let mut guard = NativeGuard {
            callback,
            context,
            bindings: config.operation_process_bindings().map_err(status)?,
        };
        let snapshot = crate::snapshot::create_snapshot_impl(
            &Path::new(&parent).join("Backups"),
            &[request.source],
            crate::SnapshotMetadata {
                created_at: request.created_at,
                device: request.device,
                app_version: "Saveborne 6 pre-alpha".into(),
            },
            &recovery,
            Some(&mut guard),
            &std::sync::atomic::AtomicBool::new(false),
            request.reuse_snapshot.as_deref(),
        )
        .map_err(|error| match error {
            crate::BackupError::ProcessRunning => 11u32,
            crate::BackupError::ProcessBindingRequired => 12,
            crate::BackupError::ProcessInspectionIncomplete => 13,
            crate::BackupError::PairedSaveRequired => 9,
            _ => 14,
        })?;
        crate::native_json::utf16_result(&snapshot, capacity).map_err(|_| 14u32)
    });
    match result {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(e)) => e,
        Err(_) => 7,
    }
}

// Filter before crossing the native boundary. Even a single archive can
// contain thousands of targets. Review still checks the exact encrypted file.
fn game_history_page(history: &crate::SnapshotHistory, game: &str, offset: usize) -> serde_json::Value {
    const PAGE: usize = 50;
    let clean = |value: &str| value.chars().filter(|ch| !ch.is_control()).take(96).collect::<String>();
    let mut total = 0;
    let mut rows = Vec::new();
    for snapshot in &history.snapshots {
        if !snapshot.targets.iter().any(|target| target.id == game) { continue; }
        if total >= offset && rows.len() < PAGE {
            rows.push(serde_json::json!({
                "id": snapshot.id,
                "created_at": clean(&snapshot.created_at),
                "device": clean(&snapshot.device),
                "encrypted_bytes": snapshot.encrypted_bytes,
                "archive_digest": snapshot.sha256.split_ascii_whitespace().next(),
                "locations": snapshot.targets.len(),
                "skipped": snapshot.skipped_targets,
            }));
        }
        total += 1;
    }
    serde_json::json!({"snapshots": rows, "total": total, "offset": offset,
        "incomplete": history.incomplete, "invalid": history.invalid})
}

/// # Safety
/// Parent, target and writable output are valid for their stated UTF-16 lengths.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_game_history(
    parent: *const u16, parent_len: usize, target: *const u16, target_len: usize,
    offset: usize, output: *mut u16, capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=1024 * 1024).contains(&capacity) || offset > 100_000 {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else { return 1 };
    let Some(game) = (unsafe { crate::windows_path(target, target_len) }).and_then(|v| v.into_string().ok()) else { return 1 };
    match std::panic::catch_unwind(|| {
        let history = crate::local_snapshot_history(&Path::new(&parent).join("Backups")).map_err(|_| 3u32)?;
        crate::native_json::utf16_result(&game_history_page(&history, &game, offset), capacity).map_err(|_| 3u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(e)) => e,
        Err(_) => 7,
    }
}

#[test]
fn game_history_pages_filter_linked_targets_and_keep_distinct_same_time_ids() {
    let mut history = crate::SnapshotHistory::default();
    let target = |id: &str| crate::SnapshotTarget {
        id: id.into(), name: "private-name".repeat(300), emulator: "test".into(),
        kind: "FILE".into(), content_signature: String::new(),
    };
    for index in 0..103 {
        let mut targets = vec![target("nand")];
        if index % 2 == 0 { targets.push(target("game")); }
        history.snapshots.push(crate::LocalSnapshot {
            schema: 1, id: format!("1-{index:032x}"), created_unix: 1,
            created_at: "1970-01-01T00:00:01Z".into(), device: "Test\nPC".into(),
            app_version: String::new(), encrypted_bytes: 4096, sha256: "f".repeat(64),
            targets, skipped_targets: 0, format_schema: 1, required_groups: vec![],
        });
    }
    let first = game_history_page(&history, "game", 0);
    let next = game_history_page(&history, "game", 50);
    assert_eq!(first["total"], 52);
    assert_eq!(first["snapshots"].as_array().unwrap().len(), 50);
    assert_eq!(next["snapshots"].as_array().unwrap().len(), 2);
    assert_eq!(first["snapshots"][49]["id"], history.snapshots[98].id);
    assert_eq!(next["snapshots"][0]["id"], history.snapshots[100].id);
    assert_eq!(next["snapshots"][1]["locations"], 2);
    assert_eq!(next["snapshots"][1]["archive_digest"], "f".repeat(64));
    assert_eq!(next["snapshots"][0]["device"], "TestPC");
    assert!(!first.to_string().contains("private-name"));
    assert_eq!(game_history_page(&history, "unrelated", 0)["total"], 0);
}

/// Return bounded, secret-free local snapshot history; never creates a store.
/// # Safety
/// Parent/output requirements are the same as profile_backup.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_backup_history(
    parent: *const u16,
    parent_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || capacity < 4096 || capacity > 1024 * 1024 {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    match std::panic::catch_unwind(|| {
        let history =
            crate::local_snapshot_history(&Path::new(&parent).join("Backups")).map_err(|_| 3u32)?;
        let value = serde_json::json!({"snapshots":history.snapshots,"incomplete":history.incomplete,"invalid":history.invalid});
        crate::native_json::utf16_result(&value, capacity).map_err(|_| 3u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(e)) => e,
        Err(_) => 7,
    }
}

pub(crate) use crate::configuration::profile_status as status;

/// Create independent Saveborne settings in an empty store; never replace keys
/// or generations. The generated backup key stays in the encrypted profile.
/// # Safety
/// Same bounded path/key/sequence buffer contract as profile_import.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_create(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    sequence: *mut u64,
) -> u32 {
    if key.is_null() || key_len != 64 || sequence.is_null() {
        return 1;
    }
    unsafe { sequence.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    match std::panic::catch_unwind(|| {
        let store = ConfigurationStore::open(Path::new(&parent))?;
        // Check before generating anything. save(None) also enforces exclusivity.
        if store.load(&key)?.is_some() {
            return Err(ConfigurationError::Changed);
        }
        store.save(&SaveborneConfiguration::fresh()?, &key, None)
    }) {
        Ok(Ok(revision)) => {
            unsafe { sequence.write(revision.sequence) };
            0
        }
        Ok(Err(e)) => status(e),
        Err(_) => 7,
    }
}
/// Explicit migration into a NEW profile only. Existing generations are refused.
/// # Safety
/// Path buffers must contain their stated readable UTF-16 lengths; key must
/// contain key_len readable bytes. Sequence must be aligned/writable and must
/// not overlap any input. The host retains and clears its own secret buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_import(
    source: *const u16,
    source_len: usize,
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    sequence: *mut u64,
) -> u32 {
    if sequence.is_null() || key.is_null() || key_len != 64 {
        return 1;
    }
    unsafe { sequence.write(0) };
    let Some(source) = (unsafe { crate::windows_path(source, source_len) }) else {
        return 1;
    };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let result = std::panic::catch_unwind(|| {
        crate::normalize_key(&key).map_err(|_| ConfigurationError::InvalidKey)?;
        let config = SaveborneConfiguration::import_v5(Path::new(&source))?;
        ConfigurationStore::open(Path::new(&parent))?.save(&config, &key, None)
    });
    match result {
        Ok(Ok(revision)) => {
            unsafe { sequence.write(revision.sequence) };
            0
        }
        Ok(Err(e)) => status(e),
        Err(_) => 7,
    }
}

/// Authenticate an existing profile without returning settings or secrets.
/// # Safety
/// Same buffer/sequence requirements as saveborne_profile_import.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_verify(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    sequence: *mut u64,
) -> u32 {
    if sequence.is_null() || key.is_null() || key_len != 64 {
        return 1;
    }
    unsafe { sequence.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let result = std::panic::catch_unwind(|| {
        crate::normalize_key(&key).map_err(|_| ConfigurationError::InvalidKey)?;
        ConfigurationStore::open_existing(Path::new(&parent))?
            .load(&key)?
            .map(|(_, r)| r)
            .ok_or(ConfigurationError::InvalidStore)
    });
    match result {
        Ok(Ok(revision)) => {
            unsafe { sequence.write(revision.sequence) };
            0
        }
        Ok(Err(e)) => status(e),
        Err(_) => 7,
    }
}
