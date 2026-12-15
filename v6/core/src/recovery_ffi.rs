//! Explicit Windows recovery. Native callbacks pin inputs and approved parents;
//! restore callers cannot supply destination paths. A separate authenticated
//! settings action binds explicitly chosen local locations; it never restores.
use crate::restore::{PreparedRestore, RestoreMapping, recover_restore};
use crate::{BackupSource, ConfigurationStore, OperationProcessGuard};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};
use zeroize::Zeroizing;
type Pin = unsafe extern "C" fn(*mut std::ffi::c_void, *const u16, usize, u32) -> u32;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    action: String,
    #[serde(default)]
    snapshot: PathBuf,
    #[serde(default)]
    checksum: PathBuf,
    #[serde(default)]
    archive_digest: Option<String>,
    #[serde(default)]
    scan: Option<crate::WindowsScanRequest>,
    #[serde(default)]
    ids: Vec<String>,
    #[serde(default)]
    expected: String,
    #[serde(default)]
    confirmed: bool,
    #[serde(default, deserialize_with = "secret")]
    recovery_key: Zeroizing<String>,
    #[serde(default)]
    job: String,
    #[serde(default)]
    original_settings:Option<PathBuf>,
    #[serde(default)]
    original_key:Option<PathBuf>,
    #[serde(default)]
    destinations:BTreeMap<String,PathBuf>,
    #[serde(default)]
    writers:BTreeMap<String,PathBuf>,
}
fn secret<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
    Option::<String>::deserialize(d).map(|s| Zeroizing::new(s.unwrap_or_default()))
}
fn status(error: crate::ConfigurationError) -> u32 {
    match error {
        crate::ConfigurationError::Changed => 84,
        crate::ConfigurationError::Authentication | crate::ConfigurationError::InvalidKey => 21,
        _ => 85,
    }
}
fn pin(callback: Pin, context: *mut std::ffi::c_void, path: &Path, mode: u32) -> Result<(), u32> {
    crate::discovery_fs::checked_local_path(path).map_err(|_| 83u32)?;
    let wide = path
        .as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .collect::<Vec<_>>();
    if unsafe { callback(context, wide.as_ptr(), wide.len(), mode) } != 0 {
        return Err(83);
    }
    Ok(())
}
/// # Safety
/// Readable independent path/key/request buffers; writable output. Pin must hold
/// ordinary inputs (mode 1), and approved destination/journal parents (mode 0),
/// against redirection until return. Mode 2 pins an existing directory without
/// creating anything. Home is trusted native host context, not request JSON.
/// No callback may unwind or expose secrets.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_recovery(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    home: *const u16,
    home_len: usize,
    request: *const u8,
    request_len: usize,
    processes: Option<crate::profile_ffi::ProcessCheck>,
    pinner: Option<Pin>,
    rename: Option<crate::restore_fs::NativeRename>,
    context: *mut std::ffi::c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || request_len == 0
        || request_len > 1024 * 1024
        || output.is_null()
        || !(4096..=1048576).contains(&capacity)
    {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let home = unsafe { crate::windows_path(home, home_len) };
    let input =
        Zeroizing::new(unsafe { std::slice::from_raw_parts(request, request_len) }.to_vec());
    let _rename_scope=crate::restore_fs::RenameScope::enter(rename,context);
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let request: Request = serde_json::from_slice(&input).map_err(|_| 1u32)?;
        if request.action != "register_locations" && (!request.destinations.is_empty() || !request.writers.is_empty()) { return Err(1); }
        let parent = Path::new(&parent);
        let store = ConfigurationStore::open_existing(parent).map_err(status)?;
        let (mut config, revision) = store.load(&key).map_err(status)?.ok_or(21u32)?;
        if request.action == "interrupted" {
            return crate::native_json::utf16_result(
                &json!({"jobs":config.interrupted_restores().map_err(status)?}),capacity
            ).map_err(|_|3u32);
        }
        if request.action == "connection" {
            return crate::native_json::utf16_result(&config.cloud_recovery_location(), capacity)
                .map_err(|_| 3u32);
        }
        let pinner = pinner.ok_or(83u32)?;
        let mut guard = crate::profile_ffi::ProfileProcessGuard {
            parent,
            key: &key,
            callback: processes.ok_or(83u32)?,
            context,
        };
        if matches!(request.action.as_str(), "rollback" | "rollback_pending") {
            if rename.is_none(){return Err(83);}
            if !request.confirmed {
                return Err(81);
            }
            let jobs = config.recovery_jobs().map_err(status)?;
            let mut job = jobs.get(&request.job).cloned().ok_or(87u32)?;
            if request.action=="rollback_pending"
                && !matches!(job["status"].as_str(),Some("prepared" | "needs_recovery")) {
                return Err(84);
            }
            let mappings: Vec<RestoreMapping> =
                serde_json::from_value(job["mappings"].clone()).map_err(|_| 87u32)?;
            let sources: Vec<BackupSource> =
                serde_json::from_value(job["sources"].clone()).map_err(|_| 87u32)?;
            let journal = PathBuf::from(job["journal"].as_str().ok_or(87u32)?);
            if journal.parent() != Some(&parent.join("RecoveryJobs"))
                || !request.job.bytes().all(|b| b.is_ascii_hexdigit())
                || request.job.len() != 32
            {
                return Err(87);
            }
            for mapping in &mappings {
                pin(
                    pinner,
                    context,
                    mapping.destination.parent().ok_or(83u32)?,
                    0,
                )?;
            }
            pin(pinner, context, &journal, 1)?;
            let hash = format!(
                "{:x}",
                Sha256::digest(std::fs::read(&journal).map_err(|_| 87u32)?)
            );
            if job["journal_hash"] != hash {
                return Err(87);
            }
            guard.ensure_closed_batch(&sources).map_err(|_| 86u32)?;
            recover_restore(&journal, &mappings).map_err(|_| 87u32)?;
            job["status"] = json!("rolled_back");
            config
                .save_recovery_job(&request.job, &job)
                .map_err(status)?;
            store.save_operation(&mut config, &key, Some(&revision)).map_err(|_| 91u32)?;
            return crate::native_json::utf16_result(&json!({"status":"rolled_back"}), capacity)
                .map_err(|_| 3u32);
        }
        if !matches!(request.action.as_str(), "preview" | "restore" | "register_locations") {
            return Err(1);
        }
        pin(pinner, context, &request.snapshot, 1)?;
        pin(pinner, context, &request.checksum, 1)?;
        let mut candidates=if request.recovery_key.is_empty(){store.retained_backup_keys(&key).map_err(status)?}else{vec![Zeroizing::new(request.recovery_key.as_bytes().to_vec())]};
        if !request.recovery_key.is_empty(){crate::normalize_key(request.recovery_key.as_bytes()).map_err(|_|93u32)?;}
        if let Some(path)=&request.original_settings {
            pin(pinner,context,path,1)?;
            let candidate=crate::SaveborneConfiguration::recovery_key_from_settings(path).map_err(|error|match error{crate::ConfigurationError::InvalidKey=>93u32,_=>92u32})?;
            candidates.clear();candidates.push(candidate);
        }
        if let Some(path)=&request.original_key {
            use std::io::Read;
            pin(pinner,context,path,1)?;
            let mut bytes=Zeroizing::new(Vec::new());
            std::fs::File::open(path).map_err(|_|89u32)?.take(8193).read_to_end(&mut bytes).map_err(|_|89u32)?;
            if bytes.len()>8192 {return Err(93);}
            let candidate=crate::recovery_export::key_file_text(&bytes).map_err(|_|93u32)?;
            crate::normalize_key(&candidate).map_err(|_|93u32)?;
            candidates.clear();candidates.push(candidate);
        }
        let mut verified=None;
        for candidate in candidates {
            match crate::preview::SnapshotSession::for_cloud(&request.snapshot,&request.checksum,&candidate) {
                Ok(session)=>{verified=Some((candidate,session));break;}
                Err(crate::InspectError::AuthenticationFailed|crate::InspectError::InvalidRecoveryKey)=>continue,
                Err(crate::InspectError::ChecksumMismatch|crate::InspectError::InvalidChecksum)=>return Err(88),
                Err(crate::InspectError::FileAccess)=>return Err(89),
                Err(error)=>return Err(140+error as u32),
            }
        }
        let (backup_key,session)=verified.ok_or(80u32)?;
        // A history selection may wait behind another operation. The archive
        // and its sidecar could both have changed before this first preview.
        if let Some(selected) = &request.archive_digest {
            if selected.len() != 64 || crate::parse_checksum(selected.as_bytes()).ok() != Some(session.encrypted_sha256) {
                return Err(84);
            }
        }
        let scan = request.scan.ok_or(82u32)?;
        let suggested = config.recomp_recovery_suggestions(&session.preview,&scan.locations.roaming,parent);
        let mut sources =
            crate::batch_discovery::recovery_sources(scan, &config, &session.preview.targets)
                .map_err(|_| 82u32)?;
        let mut reasons=vec!["No unambiguous Windows location matched. Discover this game or review its location in Properties.";sources.len()];
        for (index,(target, source)) in session.preview.targets.iter().zip(&mut sources).enumerate() {
            if source.is_none() && (target.id.starts_with("dolphin-wii:") || target.id.starts_with("primehack:"))
                && config.recovery_location_supported(&session.preview, target)
            {
                reasons[index]="Could not confirm one active Wii save location. Check the emulator’s NAND path, then choose the game’s data folder.";
            }
            if session
                .preview
                .required_groups
                .iter()
                .any(|g| g.kind!="wiicompiled-stores-v1" && g.targets.contains(&target.id))
            {
                *source = None;
                reasons[index]="Paired save held: its matching profile/rating compatibility check is not implemented yet.";
            } else if matches!(
                    target.id.split(':').next(),
                    Some("ryujinx" | "yuzu" | "suyu" | "lichii" | "xemu" | "xenia")
                ) || target.emulator.eq_ignore_ascii_case("Lichii")
            {
                if !source.as_ref().is_some_and(|s|crate::lichii_save::automatic_source(&config,s)) {
                    *source = None;
                    reasons[index]="Whole or ambiguous emulator save store held for explicit compatibility review.";
                }
            }
            if source
                .as_ref()
                .is_some_and(|s| crate::restore_fs::overlaps(&s.path, parent))
            {
                *source = None;
                reasons[index]="Destination overlaps Saveborne's protected profile and cannot be restored here.";
            }
        }
        // A whole-store group is usable only with both reviewed bindings and
        // the correct runtime. One missing/disabled destination holds both.
        for group in &session.preview.required_groups {
            if group.kind=="wiicompiled-stores-v1" {
                let ready=group.targets.iter().all(|id|session.preview.targets.iter().position(|t|&t.id==id).and_then(|i|sources[i].as_ref()).is_some_and(|s|s.kind=="DIR" && s.emulator=="WiiCompiled"
                    && config.path_override(id).is_some_and(|bound|Path::new(bound)==s.path)));
                if !ready {for (i,target) in session.preview.targets.iter().enumerate(){if group.targets.contains(&target.id){sources[i]=None;reasons[i]="Select both complete WiiCompiled save and NAND stores in this game's menu first.";}}}
            }
        }
        let rows=session.preview.targets.iter().zip(&sources).enumerate().map(|(index,(target,source))|json!({"id":target.id,"name":target.name,"kind":target.kind,
            "source_modified_unix":target.source_modified_unix,
            "file_count":target.payload.as_ref().map(|p|p.files),
            "file_bytes":target.payload.as_ref().map(|p|p.file_bytes),
            "path":source.as_ref().map(|s|&s.path),"mapped":source.is_some(),"suggested_path":suggested.get(&target.id),"can_setup":config.recovery_location_supported(&session.preview,target),"can_create_missing":config.recovery_location_supported(&session.preview,target) && target.emulator!="Lichii","status":if source.is_some(){"Windows location matched"}else{reasons[index]}})).collect::<Vec<_>>();
        let expected = format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&(session.encrypted_sha256, &revision, &rows))
                    .map_err(|_| 82u32)?
            )
        );
        let pending = config
            .recovery_jobs()
            .map_err(status)?
            .into_iter()
            .filter(|(_, job)| job["status"] == "prepared" || job["status"] == "needs_recovery")
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        if request.action == "preview" {
            return crate::native_json::utf16_result(&json!({"status":"verified","device":session.preview.device,"created_at":session.preview.created_at,"rows":rows,"groups":session.preview.required_groups,"expected":expected,"pending":pending}),capacity).map_err(|_|3u32);
        }
        if request.action == "register_locations" {
            if !request.confirmed || !request.ids.is_empty() || request.destinations.is_empty() { return Err(81); }
            if expected != request.expected { return Err(84); }
            if !pending.is_empty() { return Err(87); }
            let home=Path::new(home.as_ref().ok_or(83u32)?);
            // Read-only leases only: choosing a future save never creates a file
            // or directory. The later restore reacquires its own mutation pins.
            for path in request.destinations.values() {
                pin(pinner,context,crate::configuration::recovery_existing_parent(path).map_err(|_|83u32)?,2)?;
                if let Some(metadata)=crate::discovery_fs::checked_metadata(path).map_err(|_|83u32)? {
                    pin(pinner,context,path,if metadata.is_dir(){2}else{1})?;
                }
            }
            for path in request.writers.values(){pin(pinner,context,path,1)?;}
            config.register_recovery_locations(&session.preview,&request.destinations,&request.writers,parent,home).map_err(|error|match error {
                crate::TargetSettingsError::Configuration(crate::ConfigurationError::Busy)=>86,
                crate::TargetSettingsError::Configuration(error)=>status(error),
                crate::TargetSettingsError::UnsafePath=>83,
                crate::TargetSettingsError::Duplicate=>94,
                _=>95,
            })?;
            let response=crate::native_json::utf16_result(&json!({"status":"locations_saved"}),capacity).map_err(|_|3u32)?;
            store.save(&config,&key,Some(&revision)).map_err(status)?;
            return Ok(response);
        }
        if !request.confirmed || request.ids.is_empty() || request.ids.len() > 1000 {
            return Err(81);
        }
        if rename.is_none(){return Err(83);}
        if !pending.is_empty() {
            return Err(87);
        }
        if expected != request.expected {
            return Err(84);
        }
        let ids = request.ids.into_iter().collect::<BTreeSet<_>>();
        if session.preview.required_groups.iter().any(|g|g.targets.iter().any(|id|ids.contains(id)) && !g.targets.iter().all(|id|ids.contains(id))){return Err(82)}
        let selected = sources
            .into_iter()
            .flatten()
            .filter(|s| ids.contains(&s.id))
            .collect::<Vec<_>>();
        if selected.len() != ids.len() {
            return Err(82);
        }
        // A manual restore is a local change, not a cloud receipt. Prepare
        // this before touching disk, but only persist it with a successful job.
        let mut statuses = crate::launch_settings::status_rows(&config).map_err(status)?;
        let before = statuses.len();
        if before != 0 {
            let bindings = config.launch_bindings().map_err(status)?;
            for binding in bindings.into_values().map(crate::LaunchBinding) {
                if binding.target_ids().iter().any(|id| ids.contains(id))
                    && statuses.get(binding.id()).is_some_and(|row| {
                        matches!((row.stage, row.code), (5 | 8 | 10, 0) | (6, 128))
                    })
                {
                    statuses.remove(binding.id());
                }
            }
        }
        guard.ensure_closed_batch(&selected).map_err(|_| 86u32)?;
        let mappings = selected
            .iter()
            .map(|s| RestoreMapping {
                id: s.id.clone(),
                destination: s.path.clone(),
            })
            .collect::<Vec<_>>();
        for mapping in &mappings {
            pin(
                pinner,
                context,
                mapping.destination.parent().ok_or(83u32)?,
                0,
            )?;
        }
        let journals = parent.join("RecoveryJobs");
        pin(pinner, context, &journals, 0)?;
        let prepared = PreparedRestore::prepare(
            &request.snapshot,
            &request.checksum,
            &backup_key,
            &mappings,
            &journals,
            &AtomicBool::new(false),
        )
        .map_err(|_| 85u32)?;
        guard.ensure_closed_batch(&selected).map_err(|_| 86u32)?;
        let journal = prepared.journal_path().to_path_buf();
        let job_id = journal
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or(85u32)?
            .to_owned();
        let mut job = json!({"status":"prepared","journal":journal,"journal_hash":format!("{:x}",Sha256::digest(std::fs::read(&journal).map_err(|_|85u32)?)),"mappings":mappings,"sources":selected});
        config.save_recovery_job(&job_id, &job).map_err(status)?;
        let revision = store.save_operation(&mut config, &key, Some(&revision)).map_err(status)?;
        let mut check = || {
            guard.ensure_closed_batch(&selected).map_err(|_| crate::restore::RestoreError::WritersNotClosed)?;
            if !matches!(store.operation_revision_matches(&key, &revision), Ok(true)) {
                return Err(crate::restore::RestoreError::WritersNotClosed);
            }
            Ok(())
        };
        check().map_err(|_| 91u32)?;
        let outcome = prepared.commit_with_hook(&AtomicBool::new(false), check);
        job["status"] = json!(if outcome.is_ok() {
            "completed"
        } else {
            "needs_recovery"
        });
        config.save_recovery_job(&job_id, &job).map_err(status)?;
        if outcome.is_ok() && statuses.len() != before {
            config.set_launch_status_rows(&statuses).map_err(|_| 91u32)?;
        }
        // Never announce success if the durable job still says "prepared".
        let committed = store.save_operation(&mut config, &key, Some(&revision)).map_err(|_| 91u32)?;
        if let Err(error)=outcome {
            return Err(match error {crate::restore::RestoreError::Io=>90,crate::restore::RestoreError::RecoveryRequired=>91,_=>87});
        }
        crate::native_json::utf16_result(
            &json!({"status":"restored","count":ids.len(),"job":job_id,"sequence":committed.sequence}),
            capacity,
        )
        .map_err(|_| 3u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
