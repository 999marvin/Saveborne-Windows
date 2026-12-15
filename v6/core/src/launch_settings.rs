//! Explicit native launch editor. Private command arguments never enter logs or Steam.
use crate::{
    ConfigurationError, ConfigurationStore, GamePhase, LaunchBinding, LaunchBindingSpec,
    LaunchTracking, OfflinePlayPolicy, SaveborneConfiguration, SyncDestination,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::Path;
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    SessionSummary,
    SteamShortcut {
        target_id: String,
        emulator: String,
        rom_path: Option<std::path::PathBuf>,
        #[serde(default)]
        scan: Option<crate::WindowsScanRequest>,
    },
    StatusHistory,
    /// Display metadata only: no command, source path or launch permission.
    Label { #[serde(default)] binding_id:Option<String>, #[serde(default)] target_id:Option<String> },
    BackgroundRead{#[serde(default)] offset:usize},
    BackgroundSave{
        expected_sequence:u64,
        #[serde(default)] expected_policy:Option<crate::background_sync::BackgroundPolicy>,
        policy:crate::background_sync::BackgroundPolicy,
    },
    Diagnose {scan:crate::WindowsScanRequest},
    Resolve {target_id:String,title_id:String,emulator:String,save_path:std::path::PathBuf,scan:crate::WindowsScanRequest,#[serde(default)]program:Option<std::path::PathBuf>,#[serde(default)]game_file:Option<std::path::PathBuf>},
    RecordStatus {binding_id:String,stage:u32,code:u32},
    Read {
        target_id: String,
        #[serde(default)]
        scan: Option<crate::WindowsScanRequest>,
    },
    AcknowledgeStatus {target_id:String,expected_binding:String,expected_status_sequence:u64},
    HoldPending {
        target_id: String,
        expected_binding: String,
        expected_fingerprint: String,
        session_ids: Vec<String>,
    },
    Save {
        target_id: String,
        expected_binding: Option<String>,
        expected_fingerprint: Option<String>,
        expected_policy: String,
        name: String,
        executable: String,
        arguments: Vec<String>,
        working_directory: String,
        route_id: String,
        allow_offline: bool,
        #[serde(default)]
        receive_before_play: bool,
        #[serde(default)]
        hold_sessions: Vec<String>,
        #[serde(default)]
        rom: Option<RomSetup>,
    },
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RomSetup{pub scan:crate::WindowsScanRequest,pub path:std::path::PathBuf,#[serde(default)]pub enable_first_save_sync:bool}
fn existing(
    config: &SaveborneConfiguration,
    target: &str,
) -> Result<Option<LaunchBinding>, ConfigurationError> {
    let mut matching = config
        .launch_bindings()?
        .into_values()
        .map(LaunchBinding)
        .filter(|binding| binding.target_ids().iter().any(|id| id == target));
    let result = matching.next();
    if matching.next().is_some() || result.as_ref().is_some_and(|b| b.target_ids() != [target]) {
        return Err(ConfigurationError::Changed);
    }
    let legacy = crate::rom_library::legacy_wii_binding(config, target)?;
    if result.is_some() && legacy.is_some() { return Err(ConfigurationError::Changed); }
    Ok(result.or(legacy))
}
// A disc registration can still own the command before first play promotes
// its installed channel save. Only verified metadata can bridge those IDs.
fn command_target(
    config: &SaveborneConfiguration,
    target: &str,
    scan: Option<&crate::WindowsScanRequest>,
) -> Result<String, ConfigurationError> {
    if let Some(scan) = scan {
        if let Some(binding) = crate::rom_library::channel_wii_binding(config, target, scan)? {
            let [owner] = binding.target_ids() else { return Err(ConfigurationError::Changed); };
            if existing(config, target)?.is_some() || existing(config, owner)?.as_ref().map(|b| b.id()) != Some(binding.id()) {
                return Err(ConfigurationError::Changed);
            }
            return Ok(owner.clone());
        }
    }
    Ok(target.to_owned())
}

fn missing_retro_arguments(binding: &LaunchBinding) -> bool {
    let (program, args, _) = binding.command();
    binding.target_ids() == ["dolphin:retrorewind"]
        && args.iter().all(|arg| arg.trim().is_empty())
        && Path::new(program).file_name().is_some_and(|name|
            ["WiiCompiled-Setup.exe", "WheelWizard.exe", "WheelWizardWindows.exe"]
                .iter().any(|known| name.eq_ignore_ascii_case(known)))
}

// Steam calls the helper by opaque ID, without passing through the editor.
// Check the current command before any pre-play cloud work or session changes.
pub(crate) fn check_launcher_command(binding: &LaunchBinding) -> Result<(), u32> {
    binding.verify_program().map_err(|_| 122u32)?;
    let (program, args, _) = binding.command();
    let empty_dolphin = matches!(binding.target_ids(), [id] if id.starts_with("dolphin-wii:")
        || id.starts_with("dolphin-gc:") || id.starts_with("rom:dolphin:"))
        && Path::new(program).file_name().is_some_and(|s| s.eq_ignore_ascii_case("Dolphin.exe"))
        && args.iter().all(|arg| arg.trim().is_empty());
    if empty_dolphin || missing_retro_arguments(binding) {
        return Err(137);
    }
    Ok(())
}

/// Publishing a shortcut references an existing command. Only setup or gameplay
/// can change that command or activate deferred first-save consent.
fn steam_shortcut_binding(
    config: &SaveborneConfiguration,
    target: &str,
    emulator: &str,
    rom_path: Option<&Path>,
    scan: Option<&crate::WindowsScanRequest>,
) -> Result<Value, ConfigurationError> {
    let owner = command_target(config, target, scan)?;
    let Some(binding) = existing(config, &owner)?.filter(|b| b.enabled()) else {
        return Ok(json!({"binding_id":null}));
    };
    // A valid opaque ID does not guarantee its executable and working
    // directory still exist on this device. Never publish a known broken command.
    if binding.verify_program().is_err() {
        return Ok(json!({"binding_id":null,"repair_program":true}));
    }
    if missing_retro_arguments(&binding) {
        return Ok(json!({"binding_id":null,"repair_arguments":true}));
    }
    let ready = if let Some(path) = rom_path {
        let Some(SyncDestination::Cloud { route_id }) = binding.destination() else {
            return Ok(json!({"binding_id":null}));
        };
        let Some(route) = config.cloud_route(route_id)? else { return Ok(json!({"binding_id":null})); };
        route.provider() == "google-drive"
            && route.key_context() == config.backup_key_context()?
            && config.enabled(target) != Some(false)
            && config.pending_roms()?.get(binding.id()).is_some_and(|rom| rom.matches_shortcut(&binding, emulator, path))
    } else {
        !matches!(emulator, "Lichii" | "Cemu" | "Dolphin" | "Dolphin Wii" | "Dolphin GameCube")
            || binding.command().1.iter().any(|arg| !arg.trim().is_empty())
    };
    Ok(json!({"binding_id":ready.then(|| binding.id().to_owned())}))
}

fn view(config: &SaveborneConfiguration, target: &str) -> Result<Value, ConfigurationError> {
    let selected = existing(config, target)?;
    let binding=selected.as_ref().map(|b|{
        let command=b.command();let route=match b.destination(){Some(SyncDestination::Cloud{route_id})=>Some(route_id.clone()),_=>None};
        Ok::<_,ConfigurationError>(json!({"id":b.id(),"program_ready":b.verify_program().is_ok(),"repair_arguments":missing_retro_arguments(b),"fingerprint":b.fingerprint().map_err(|_|ConfigurationError::InvalidConfiguration)?,"name":b.name(),"executable":command.0,"arguments":command.1,"working_directory":command.2,"route_id":route,"allow_offline":b.offline_policy()==OfflinePlayPolicy::AllowPlayAndQueue,"receive_before_play":b.receive_before_play()}))
    }).transpose()?;
    let hint = config
        .process_bindings()?
        .remove(target)
        .unwrap_or_default()
        .into_iter()
        .find(|p| Path::new(p).is_absolute());
    let mut active = false;
    let mut sessions = Vec::new();
    let mut reviewable = Vec::new();
    let mut last_status = None;
    let mut pending = None;
    if let Some(binding) = selected {
        let records = config.game_sessions_live()?;
        for record in records.iter().filter(|record| record.binding_id() == binding.id()) {
            let phase = record.phase();
            let retryable = matches!(phase, GamePhase::PendingSync | GamePhase::Syncing);
            let can_review = retryable || matches!(phase, GamePhase::BeforePlay | GamePhase::LaunchReady | GamePhase::WaitingForStableSaves);
            active |= can_review || matches!(phase, GamePhase::Launching | GamePhase::Playing);
            if can_review {
                let row = json!({"id":record.id(),"phase":phase});
                if retryable {
                    sessions.push(row.clone());
                }
                reviewable.push(row);
            }
        }
        last_status = status_rows(config)?.remove(binding.id()).map(|row|
            json!({"stage":row.stage,"code":row.code,"sequence":row.sequence,"acknowledged":row.acknowledged}));
        pending = config.pending_roms()?.remove(binding.id());
    }
    let awaiting_first_save = pending.is_some();
    let sync_enable_pending = pending.is_some_and(|rom| rom.opt_in_pending());
    Ok(json!({"command_target":target,"binding":binding,"awaiting_first_save":awaiting_first_save,"sync_enable_pending":sync_enable_pending,"expected_policy":config.source_policy_fingerprint()?,"executable_hint":hint,"session_active":active,"retryable_sessions":sessions,"reviewable_sessions":reviewable,"last_status":last_status}))
}
pub(crate) fn edit(
    parent: &Path,
    key: &[u8],
    request: Request,
    capacity: usize,
) -> Result<Vec<u16>, u32> {
    let store = ConfigurationStore::open_existing(parent).map_err(crate::configuration::profile_status)?;
    let (mut config, revision) = store
        .load(key)
        .map_err(crate::configuration::profile_status)?
        .ok_or(3u32)?;
    if let Request::SteamShortcut { target_id, emulator, rom_path, scan } = &request {
        if target_id.is_empty() || target_id.len() > 1024 || target_id.chars().any(char::is_control) {
            return Err(1);
        }
        let reusable = steam_shortcut_binding(&config, target_id, emulator, rom_path.as_deref(),scan.as_ref())
            .map_err(crate::configuration::profile_status)?;
        return crate::native_json::utf16_result(&reusable, capacity)
            .map_err(|_| 2u32);
    }
    if let Request::Label{binding_id,target_id}=&request {
        let binding=match(binding_id,target_id){
            (Some(id),None)=>config.launch_binding(id).map_err(crate::configuration::profile_status)?,
            (None,Some(target))=>existing(&config,target).map_err(crate::configuration::profile_status)?,
            _=>return Err(1),
        }.ok_or(5u32)?;
        let target=crate::rom_library::pending(&config,binding.id()).ok().flatten()
            .and_then(|rom|rom.promoted_game(&binding).ok().flatten()).map(|game|game.id)
            .or_else(||binding.target_ids().first().cloned());
        let name=target.as_ref().and_then(|id|{
            let labels=crate::game_catalog::media::offline_labels(parent,&config,&[id.clone()]).ok()?;
            labels["labels"][0]["name"].as_str().filter(|name|*name!=id).map(str::to_owned)
        }).unwrap_or_else(||binding.name().into());
        return crate::native_json::utf16_result(&json!({"name":name}),capacity).map_err(|_|2u32);
    }
    if matches!(&request,Request::BackgroundRead{..}|Request::BackgroundSave{..}){
        if let Request::BackgroundSave{expected_sequence,expected_policy,policy}=&request{
            let mut current_revision=revision;
            for _ in 0..4{
                let before=config.background_policy().map_err(crate::configuration::profile_status)?;
                // New clients compare the displayed policy, preserving unrelated
                // commits. Older clients retain their exact-sequence contract.
                if *expected_sequence==0 || *expected_sequence>current_revision.sequence
                    || expected_policy.as_ref().map_or(*expected_sequence!=current_revision.sequence,|expected|expected!=&before){return Err(5);}
                let changed=before!=*policy;if changed{config.set_background_policy(policy).map_err(crate::configuration::profile_status)?;}
                let output=crate::native_json::utf16_result(&crate::background_sync::view(&config,current_revision.sequence+u64::from(changed)).map_err(crate::configuration::profile_status)?,capacity).map_err(|_|2u32)?;
                if !changed{return Ok(output);}
                match store.save(&config,key,Some(&current_revision)){
                    Ok(_)=>return Ok(output),
                    Err(ConfigurationError::Changed) if expected_policy.is_some()=>{(config,current_revision)=store.load(key).map_err(crate::configuration::profile_status)?.ok_or(3u32)?;}
                    Err(error)=>return Err(crate::configuration::profile_status(error)),
                }
            }
            return Err(5);
        }
        let Request::BackgroundRead{offset}=request else{unreachable!()};
        return crate::native_json::utf16_result(&crate::background_sync::view_page(&config,revision.sequence,offset).map_err(crate::configuration::profile_status)?,capacity).map_err(|_|2u32);
    }
    if matches!(&request,Request::SessionSummary){
        let sessions=config.game_sessions_live().map_err(crate::configuration::profile_status)?.iter().map(|record|json!({"targets":record.target_ids(),"phase":record.phase()})).collect::<Vec<_>>();
        return crate::native_json::utf16_result(&json!({"sessions":sessions}),capacity).map_err(|_|2u32);
    }
    if matches!(&request,Request::StatusHistory){return crate::native_json::utf16_result(&json!({"statuses":store.retained_launch_status(key).map_err(crate::configuration::profile_status)?}),capacity).map_err(|_|1u32)}
    if let Request::Diagnose{scan}=&request{
        let discovery=crate::batch_discovery::discover_windows_profile(scan.clone(),&config);
        let sessions=config.game_sessions_live().map_err(crate::configuration::profile_status)?.iter().map(|record|json!({"targets":record.target_ids(),"phase":record.phase()})).collect::<Vec<_>>();
        return crate::native_json::utf16_result(&json!({"discovery_code":discovery.as_ref().err().map(|e|*e as u32).unwrap_or(0),"targets":discovery.as_ref().map(|r|r.len()).unwrap_or(0),"sessions":sessions}),capacity).map_err(|_|2u32);
    }
    if let Request::Resolve{target_id,title_id,emulator,save_path,scan,program,game_file}=&request{
        if target_id.is_empty() || target_id.len()>1024 || target_id.chars().any(char::is_control) || title_id.len()>256 || emulator.len()>128{return Err(1)}
        let owner = command_target(&config, target_id, Some(scan)).map_err(crate::configuration::profile_status)?;
        let mut output=view(&config,&owner).map_err(crate::configuration::profile_status)?;
        if target_id == "dolphin:retrorewind" && emulator.eq_ignore_ascii_case("WiiCompiled") {
            if let [game] = crate::launch_discovery::retro_programs(scan, save_path).as_slice() {
                output["retro_program"] = json!(game);
            }
        }
        let program=program.clone().or_else(||output["binding"]["executable"].as_str().map(std::path::PathBuf::from));
        output["proposal"]=serde_json::to_value(crate::launch_discovery::resolve(&config,target_id,title_id,emulator,save_path,scan.clone(),program,game_file.clone())).map_err(|_|1u32)?;return crate::native_json::utf16_result(&output,capacity).map_err(|_|2u32);
    }
    if let Request::RecordStatus{binding_id,stage,code}=&request{
        if !crate::launch_bindings::binding_id(binding_id) || !(1..=10).contains(stage) || *code>255 || (*stage<5 && *code!=0){return Err(1);}
        if config.launch_binding(binding_id).map_err(crate::configuration::profile_status)?.is_none(){return Err(84);}
        let mut states=crate::launch_settings::status_rows(&config).map_err(crate::configuration::profile_status)?;
        states.insert(binding_id.clone(),RecordedStatus{stage:*stage,code:*code,sequence:revision.sequence.saturating_add(1),acknowledged:false});
        if states.len()>128{return Err(1);}
        let output=crate::native_json::utf16_result(&json!({"recorded":true}),capacity).map_err(|_|1u32)?;
        config.set_launch_status_rows(&states).map_err(crate::configuration::profile_status)?;
        store.save(&config,key,Some(&revision)).map_err(crate::configuration::profile_status)?;return Ok(output);
    }
    let target = match &request {
        Request::Read { target_id, .. } | Request::Save { target_id, .. } | Request::HoldPending {target_id,..} | Request::AcknowledgeStatus{target_id,..} => target_id,
        Request::SteamShortcut { .. } | Request::SessionSummary|Request::StatusHistory|Request::Label{..}|Request::RecordStatus{..}|Request::Resolve{..}|Request::Diagnose{..}|Request::BackgroundRead{..}|Request::BackgroundSave{..}=>unreachable!(),
    };
    if target.is_empty() || target.len() > 1024 || target.chars().any(char::is_control) {
        return Err(1);
    }
    let target = match &request {
        Request::Read { scan, .. } => command_target(&config, target, scan.as_ref()).map_err(crate::configuration::profile_status)?,
        _ => target.clone(),
    };
    let mut save = false;
    if let Request::AcknowledgeStatus{expected_binding,expected_status_sequence,..}=&request {
        let binding=existing(&config,&target).map_err(crate::configuration::profile_status)?.ok_or(5u32)?;
        if binding.id()!=expected_binding{return Err(5);}
        let mut states=status_rows(&config).map_err(crate::configuration::profile_status)?;let row=states.get_mut(expected_binding).ok_or(5u32)?;
        if row.sequence!=*expected_status_sequence || row.stage!=6 || row.code==0{return Err(5);}
        let mut reviewed=config.reviewed_launch_status().map_err(crate::configuration::profile_status)?;reviewed.insert(expected_binding.clone(),row.sequence);if reviewed.len()>128{return Err(2);}config.set_reviewed_launch_status(&reviewed).map_err(crate::configuration::profile_status)?;save=true;
    }
    // Trusted native host holds the profile execution lease. This only suspends
    // post-game transfer records for explicit review; retained snapshots, frozen
    // plans, revision receipts and cloud objects are never removed or altered.
    if let Request::HoldPending {expected_binding,expected_fingerprint,session_ids,..}=&request {
        let binding=existing(&config,&target).map_err(crate::configuration::profile_status)?.ok_or(5u32)?;
        if binding.id()!=expected_binding || binding.fingerprint().map_err(|_|5u32)?!=*expected_fingerprint{return Err(5);}
        let mut sessions=config.game_sessions_live().map_err(crate::configuration::profile_status)?;
        let expected=sessions.iter().filter(|r|r.binding_id()==binding.id() && matches!(r.phase(),GamePhase::BeforePlay|GamePhase::LaunchReady|GamePhase::WaitingForStableSaves|GamePhase::PendingSync|GamePhase::Syncing)).map(|r|r.id().to_owned()).collect::<Vec<_>>();
        if expected.is_empty() || &expected!=session_ids{return Err(5);}
        for id in session_ids {let mut record=sessions.get(id).cloned().ok_or(5u32)?;if matches!(record.phase(),GamePhase::BeforePlay|GamePhase::LaunchReady){record.hold_unstarted().map_err(|_|5u32)?;}else if record.phase()==GamePhase::WaitingForStableSaves{record.hold_interrupted_capture().map_err(|_|5u32)?;}else{if record.phase()==GamePhase::PendingSync{let destination=record.destination().cloned().ok_or(5u32)?;record.begin_sync_for(&destination).map_err(|_|5u32)?;sessions.save(record.clone()).map_err(|_|5u32)?;}record.finish_sync(crate::SessionCheck::ValidationFailed).map_err(|_|5u32)?;}sessions.save(record).map_err(|_|5u32)?;}
        config.set_game_sessions(&sessions).map_err(crate::configuration::profile_status)?;
        let mut states=status_rows(&config).map_err(crate::configuration::profile_status)?;states.insert(expected_binding.clone(),RecordedStatus{stage:6,code:48,sequence:revision.sequence.saturating_add(1),acknowledged:false});config.set_launch_status_rows(&states).map_err(crate::configuration::profile_status)?;save=true;
    }
    if let Request::Save {
        expected_binding,
        mut expected_fingerprint,
        expected_policy,
        name,
        executable,
        arguments,
        working_directory,
        route_id,
        allow_offline,
        receive_before_play,
        hold_sessions,
        rom,
        ..
    } = request
    {
        if config
            .source_policy_fingerprint()
            .map_err(crate::configuration::profile_status)?
            != expected_policy
        {
            return Err(5);
        }
        let mut defer_first_save_opt_in=false;
        let rom=if let Some(setup)=rom{
            let saves=crate::batch_discovery::discover_windows_profile(setup.scan.clone(),&config).map_err(|_|85u32)?;
            if saves.iter().any(|r|r.id.eq_ignore_ascii_case(&target)){return Err(5)}
            let mut game=crate::rom_library::discover(setup.scan.clone(),&config,&saves).into_iter().find(|r|r.id==target).ok_or(5u32)?;
            game.select_path(&setup.path).map_err(|_|5u32)?;
            // Recompute the same trusted proposal; a ROM registration cannot
            // smuggle a different command through the ordinary Save request.
            let proposal=crate::launch_discovery::resolve(&config,&target,&game.title_id,&game.emulator,Path::new(""),setup.scan,Some(executable.clone().into()),Some(game.rom_path.clone()));
            if proposal.state!="ready" || proposal.executable.as_ref().map(|p|p.to_string_lossy())!=Some(executable.as_str().into()) || proposal.arguments!=arguments || proposal.working_directory.as_ref().map(|p|p.to_string_lossy())!=Some(working_directory.as_str().into()){return Err(1)}
            if game.adapter=="quiver" && config.enabled(&target)!=Some(true){
                // Native first-play confirmation explicitly opts this game in.
                // Preserve an existing disable. Steam registration may retain
                // consent while another game's frozen policy is still in use.
                if !setup.enable_first_save_sync || config.enabled(&target)==Some(false){return Err(2);}
                defer_first_save_opt_in=crate::rom_library::source_policy_in_use(&config).map_err(crate::configuration::profile_status)?;
                if !defer_first_save_opt_in{config.set_enabled(&target,true).map_err(crate::configuration::profile_status)?;}
            }
            Some(game)
        }else{None};
        let mut prior = existing(&config, &target).map_err(crate::configuration::profile_status)?;
        if prior.as_ref().map(|b| b.id()) != expected_binding.as_deref()
            || prior
                .as_ref()
                .map(|b| b.fingerprint().map_err(|_| 5u32))
                .transpose()?
                .as_deref()
                != expected_fingerprint.as_deref()
        {
            return Err(5);
        }
        if let Some(binding) = &prior {
            if !hold_sessions.is_empty() {
                let mut sessions = config.game_sessions_live().map_err(crate::configuration::profile_status)?;
                let expected = sessions.iter().filter(|r| r.binding_id()==binding.id() && matches!(r.phase(),GamePhase::BeforePlay|GamePhase::LaunchReady|GamePhase::WaitingForStableSaves|GamePhase::PendingSync|GamePhase::Syncing)).map(|r|r.id().to_owned()).collect::<Vec<_>>();
                if expected != hold_sessions { return Err(5); }
                for id in &hold_sessions {
                    let mut record = sessions.get(id).cloned().ok_or(5u32)?;
                    match record.phase() {
                        GamePhase::BeforePlay|GamePhase::LaunchReady => record.hold_unstarted().map_err(|_|5u32)?,
                        GamePhase::WaitingForStableSaves => record.hold_interrupted_capture().map_err(|_|5u32)?,
                        _ => {
                            if record.phase()==GamePhase::PendingSync { let destination=record.destination().cloned().ok_or(5u32)?;record.begin_sync_for(&destination).map_err(|_|5u32)?;sessions.save(record.clone()).map_err(|_|5u32)?; }
                            record.finish_sync(crate::SessionCheck::ValidationFailed).map_err(|_|5u32)?;
                        }
                    }
                    sessions.save(record).map_err(|_|5u32)?;
                }
                config.set_game_sessions(&sessions).map_err(crate::configuration::profile_status)?;
            }
            if config
                .game_sessions_live()
                .map_err(crate::configuration::profile_status)?
                .iter()
                .any(|r| {
                    r.binding_id() == binding.id()
                        && matches!(
                            r.phase(),
                            GamePhase::BeforePlay
                                | GamePhase::LaunchReady
                                | GamePhase::Launching
                                | GamePhase::Playing
                                | GamePhase::WaitingForStableSaves
                                | GamePhase::PendingSync
                                | GamePhase::Syncing
                        )
                })
            {
                return Err(6);
            }
        } else if !hold_sessions.is_empty() {
            return Err(5);
        }
        if let Some(binding) = &prior {
            if binding.target_ids() != [target.clone()] && config.promote_pending_rom_binding(binding.id()).map_err(crate::configuration::profile_status)? {
                let updated = config.launch_binding(binding.id()).map_err(crate::configuration::profile_status)?.ok_or(5u32)?;
                expected_fingerprint = Some(updated.fingerprint().map_err(|_|5u32)?);
                prior = Some(updated);
            }
        }
        let route = config
            .cloud_route(&route_id)
            .map_err(crate::configuration::profile_status)?
            .filter(|r| r.provider() == "google-drive")
            .ok_or(49u32)?;
        if config
            .backup_key_context()
            .map_err(crate::configuration::profile_status)?
            != route.key_context()
        {
            return Err(49);
        }
        let spec = LaunchBindingSpec {
            name,
            executable: executable.clone(),
            arguments,
            working_directory,
            targets: vec![target.clone()],
            destination: Some(SyncDestination::Cloud { route_id }),
            offline_policy: if allow_offline {
                OfflinePlayPolicy::AllowPlayAndQueue
            } else {
                OfflinePlayPolicy::Hold
            },
            tracking: LaunchTracking::OwnedProcessTree,
            enabled: true,
        };
        let deferred_game=if defer_first_save_opt_in{rom.clone()}else if let Some(binding)=&prior{config.pending_roms().map_err(crate::configuration::profile_status)?.remove(binding.id()).filter(|row|row.opt_in_pending()).map(|row|row.game().clone())}else{None};
        let deferred=deferred_game.is_some();
        let registered=if let Some(game)=deferred_game{
            let previous=prior.as_ref().map(|binding|Ok::<_,u32>((binding.id(),expected_fingerprint.as_deref().ok_or(5u32)?))).transpose()?;
            config.register_deferred_quiver_launch(spec,game,previous,receive_before_play).map_err(crate::configuration::profile_status)?
        }else{match prior {
            Some(binding) => {
                config
                    .replace_launch_binding(
                        binding.id(),
                        expected_fingerprint.as_deref().ok_or(5u32)?,
                        spec,
                    )
                    .map_err(crate::configuration::profile_status)?
            }
            None => {
                config
                    .register_launch_binding(spec)
                    .map_err(crate::configuration::profile_status)?
            }
        }};
        if !deferred{config.set_launch_receive_before_play(registered.id(),receive_before_play).map_err(crate::configuration::profile_status)?;}
        let registered=config.launch_binding(registered.id()).map_err(crate::configuration::profile_status)?.ok_or(5u32)?;
        if !deferred {if let Some(game)=rom{
            let mut rows=config.pending_roms().map_err(crate::configuration::profile_status)?;
            let mut pending=crate::rom_library::PendingRom::new(game,&registered).map_err(crate::configuration::profile_status)?;pending.defer_opt_in(defer_first_save_opt_in);
            rows.insert(registered.id().into(),pending);
            if rows.len()>128{return Err(2)}config.set_pending_roms(&rows).map_err(crate::configuration::profile_status)?;
        }else if config.pending_roms().map_err(crate::configuration::profile_status)?.contains_key(registered.id()){
            // Editing a pending command keeps its first-play marker bound to
            // the new protected command. It never grants a save destination.
            let previous=config.pending_roms().map_err(crate::configuration::profile_status)?.remove(registered.id()).ok_or(5u32)?;
            let mut pending=crate::rom_library::PendingRom::new(previous.game().clone(),&registered).map_err(crate::configuration::profile_status)?;pending.defer_opt_in(previous.opt_in_pending());
            let mut rows=config.pending_roms().map_err(crate::configuration::profile_status)?;rows.insert(registered.id().into(),pending);config.set_pending_roms(&rows).map_err(crate::configuration::profile_status)?;
        }}
        // The protected binding itself supplies the process guard. Do not
        // rewrite global save policy merely to create a Steam registration.
        save = true;
    }
    // Capacity validation precedes the commit, including explicit private editor
    // output. A small caller buffer cannot report failure after mutating settings.
    let output = crate::native_json::utf16_result(
        &view(&config, &target).map_err(crate::configuration::profile_status)?,
        capacity,
    )
    .map_err(|_| 1u32)?;
    if save {
        store
            .save(&config, key, Some(&revision))
            .map_err(crate::configuration::profile_status)?;
    }
    Ok(output)
}
#[derive(serde::Serialize,serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordedStatus{pub stage:u32,pub code:u32,pub sequence:u64,#[serde(skip)]pub acknowledged:bool}
pub(crate) fn status_rows(config:&SaveborneConfiguration)->Result<std::collections::BTreeMap<String,RecordedStatus>,ConfigurationError>{
    let mut rows=config.launch_status_rows()?;let reviewed=config.reviewed_launch_status()?;for(id,row)in &mut rows{row.acknowledged=reviewed.get(id)==Some(&row.sequence);}
    if rows.len()>128 || rows.iter().any(|(id,row)|!crate::launch_bindings::binding_id(id) || !(1..=10).contains(&row.stage) || row.code>255 || (row.acknowledged && (row.stage!=6 || row.code==0))){return Err(ConfigurationError::InvalidConfiguration);}Ok(rows)
}

#[cfg(test)]
mod label_tests {
    use super::*;
    #[test]
    fn notification_labels_keep_commands_private_and_do_not_change_profile_state(){
        let n=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();let root=std::env::temp_dir().join(format!("saveborne-label-{}-{n}",std::process::id()));std::fs::create_dir(&root).unwrap();
        struct Owned(std::path::PathBuf);impl Drop for Owned{fn drop(&mut self){assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-label-"));assert_eq!(std::fs::canonicalize(&self.0).unwrap().parent().unwrap(),std::fs::canonicalize(std::env::temp_dir()).unwrap());std::fs::remove_dir_all(&self.0).unwrap();}}
        let _owned=Owned(root.clone());let program=root.join("PrivateProgram.exe");std::fs::write(&program,b"synthetic metadata, never run").unwrap();
        #[cfg(unix)] {use std::os::unix::fs::PermissionsExt;std::fs::set_permissions(&program,std::fs::Permissions::from_mode(0o700)).unwrap();}
        let mut config=SaveborneConfiguration::fresh().unwrap();let key=[b'8';64];let backup=config.backup_key().unwrap();let binding=config.register_launch_binding(LaunchBindingSpec{name:"My game & sequel".into(),executable:program.to_str().unwrap().into(),arguments:vec!["--private-fixture-argument".into()],working_directory:root.to_str().unwrap().into(),targets:vec!["mgba:label-fixture.sav".into()],destination:None,offline_policy:OfflinePlayPolicy::AllowPlayAndQueue,tracking:LaunchTracking::OwnedProcessTree,enabled:true}).unwrap();
        let store=ConfigurationStore::open(&root).unwrap();let revision=store.save(&config,&key,None).unwrap();
        let label=|request|{let units=edit(&root,&key,request,4096).unwrap();let text=String::from_utf16(&units[..units.len()-1]).unwrap();assert!(!text.contains("private-fixture-argument") && !text.contains("PrivateProgram") && !text.contains(root.to_str().unwrap()));serde_json::from_str::<Value>(&text).unwrap()};
        assert_eq!(label(Request::Label{binding_id:Some(binding.id().into()),target_id:None}),json!({"name":"My game & sequel"}));
        crate::edit_profile_target_settings(&root,&key,&root,&revision,crate::TargetEdit::Rename{id:"mgba:label-fixture.sav".into(),name:Some("My renamed game".into())}).unwrap();let revision=store.load(&key).unwrap().unwrap().1;
        assert_eq!(label(Request::Label{binding_id:None,target_id:Some("mgba:label-fixture.sav".into())}),json!({"name":"My renamed game"}));
        for request in [Request::Label{binding_id:None,target_id:None},Request::Label{binding_id:Some(binding.id().into()),target_id:Some("mgba:label-fixture.sav".into())},Request::Label{binding_id:Some("f".repeat(32)),target_id:None}] {assert!(edit(&root,&key,request,4096).is_err());}
        assert!(edit(&root,&key,Request::Label{binding_id:Some(binding.id().into()),target_id:None},2).is_err());
        let(saved,current)=store.load(&key).unwrap().unwrap();assert_eq!(current,revision);assert_eq!(saved.backup_key().unwrap(),backup);assert_eq!(saved.launch_binding(binding.id()).unwrap().unwrap().command().1,["--private-fixture-argument"]);
    }
}
