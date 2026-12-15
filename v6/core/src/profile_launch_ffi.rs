use std::ffi::c_void;
use zeroize::Zeroizing;
/// Explicit private native editor. Returned arguments must never be logged.
/// # Safety
/// Readable independent path/key/request, writable UTF16 output; same pinned
/// existing-profile contract as the other profile workers. No spawn/Steam write.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_settings(parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,request:*const u8,request_len:usize,output:*mut u16,capacity:usize)->u32{
    if key.is_null() || key_len!=64 || request.is_null() || !(1..=128*1024).contains(&request_len) || output.is_null() || !(4096..=65536).contains(&capacity){return 1}
    unsafe{output.write(0)};
    let Some(parent)=(unsafe{crate::windows_path(parent,parent_len)})else{return 1};
    let key=Zeroizing::new(unsafe{std::slice::from_raw_parts(key,key_len)}.to_vec());
    let result=std::panic::catch_unwind(||{let request:crate::launch_settings::Request=serde_json::from_slice(unsafe{std::slice::from_raw_parts(request,request_len)}).map_err(|_|1u32)?;crate::launch_settings::edit(Path::new(&parent),&key,request,capacity)});
    match result{Ok(Ok(text))=>{unsafe{std::ptr::copy_nonoverlapping(text.as_ptr(),output,text.len())};0},Ok(Err(code))=>code,Err(_)=>7}
}
fn launch_status(error: crate::LaunchExecutionError) -> u32 {
    match error {
        crate::LaunchExecutionError::Cloud(error)=>crate::profile_cloud_ffi::status(error),
        crate::LaunchExecutionError::CloudReviewRequired=>88,
        crate::LaunchExecutionError::InterruptedRestore=>139,
        crate::LaunchExecutionError::IncomingSaveUnavailable=>126,
        crate::LaunchExecutionError::CloudCheckUnavailable=>127,
        crate::LaunchExecutionError::CloudSaveWithoutLocalStore=>128,
        crate::LaunchExecutionError::Configuration(e) => crate::profile_ffi::status(e),
        crate::LaunchExecutionError::UnknownBinding => 84,
        crate::LaunchExecutionError::GameFileUnavailable => 117,
        crate::LaunchExecutionError::GameFileRepairPendingSync => 118,
        crate::LaunchExecutionError::OfflineApprovalRequired => 80,
        crate::LaunchExecutionError::PlatformStart => 81,
        crate::LaunchExecutionError::StateAfterStart => 82,
        crate::LaunchExecutionError::ObservationFailed => 83,
        crate::LaunchExecutionError::SourcePlanning => 85,
        crate::LaunchExecutionError::Cancelled => 48,
    }
}
#[repr(C)]
pub struct LaunchWideArg {
    text: *const u16,
    length: usize,
}
type Start = unsafe extern "C" fn(
    *mut c_void,
    *const u16,
    usize,
    *const LaunchWideArg,
    usize,
    *const u16,
    usize,
) -> u32;
type Wait = unsafe extern "C" fn(*mut c_void, *mut i32) -> u32;
type Pin = unsafe extern "C" fn(*mut c_void,*const u16,usize,u32)->u32;
type RestoreRename = unsafe extern "C" fn(*mut c_void,*const u16,usize,*const u16,usize)->u32;
type LaunchProgress=unsafe extern "C" fn(*mut c_void,u32,u64,u64);
struct Platform {
    progress:Option<LaunchProgress>,
    start: Start,
    wait: Wait,
    context: *mut c_void,
    pin: Option<Pin>,
    restore_context: *mut c_void,
}
impl crate::RegisteredGamePlatform for Platform {
    fn cloud_progress(&mut self,event:crate::CloudProfileEvent){if let Some(callback)=self.progress{use crate::{CloudProfileEvent,CloudProfilePhase,TransferPhase};let(stage,done,total)=match event{CloudProfileEvent::Transfer(p)=>(match p.phase{TransferPhase::Uploading=>110,TransferPhase::Verifying=>111,TransferPhase::Downloading=>112,TransferPhase::ReadingHistory=>113},p.bytes,p.total),CloudProfileEvent::Phase(p)=>(match p{CloudProfilePhase::OpeningProfile=>101,CloudProfilePhase::RefreshingAccount=>102,CloudProfilePhase::SavingProfile=>103,CloudProfilePhase::Connecting=>104,CloudProfilePhase::Publishing=>105,CloudProfilePhase::ReadingHistory=>106,CloudProfilePhase::WaitingForSignIn=>107,CloudProfilePhase::UploadingSnapshot=>108,CloudProfilePhase::DownloadingSnapshot=>109},0,0)};unsafe{callback(self.context,stage,done,total)}}}
    fn pin_preplay_restore(&mut self,paths:&[(std::path::PathBuf,bool)])->Result<(),()>{
        use std::os::windows::ffi::OsStrExt;
        let callback=self.pin.ok_or(())?;
        for(path,file)in paths{let wide=path.as_os_str().encode_wide().collect::<Vec<_>>();if unsafe{callback(self.restore_context,wide.as_ptr(),wide.len(),u32::from(*file))}!=0{return Err(())}}
        Ok(())
    }
    fn start(&mut self, executable: &str, arguments: &[String], directory: &str) -> Result<(), ()> {
        let exe = Zeroizing::new(executable.encode_utf16().collect::<Vec<_>>());
        let cwd = Zeroizing::new(directory.encode_utf16().collect::<Vec<_>>());
        let owned_args: Vec<_> = arguments
            .iter()
            .map(|a| Zeroizing::new(a.encode_utf16().collect::<Vec<_>>()))
            .collect();
        let args: Vec<_> = owned_args
            .iter()
            .map(|a| LaunchWideArg {
                text: a.as_ptr(),
                length: a.len(),
            })
            .collect();
        if unsafe {
            (self.start)(
                self.context,
                exe.as_ptr(),
                exe.len(),
                args.as_ptr(),
                args.len(),
                cwd.as_ptr(),
                cwd.len(),
            )
        } == 0
        {
            Ok(())
        } else {
            Err(())
        }
    }
    fn wait_tree_exit(&mut self) -> Result<i32, ()> {
        let mut code = 0;
        if unsafe { (self.wait)(self.context, &mut code) } == 0 {
            Ok(code)
        } else {
            Err(())
        }
    }
}
/// # Safety
/// Independent readable inputs; output is writable 4096..=65536 UTF16 units.
/// Host pins profile/ancestors. Callbacks/context remain live through return,
/// never unwind, and never log command buffers. Command slices live only during
/// start. The platform owns observation and never kills a running game on error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_local(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    binding: *const u8,
    binding_len: usize,
    start: Option<Start>,
    wait: Option<Wait>,
    context: *mut c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null()
        || key_len != 64
        || binding.is_null()
        || binding_len != 32
        || start.is_none()
        || wait.is_none()
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let Ok(binding) =
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(binding, binding_len) })
    else {
        return 1;
    };
    if !crate::launch_bindings::binding_id(binding) {
        return 1;
    }
    let mut platform = Platform {
        progress:None,
        start: start.unwrap(),
        wait: wait.unwrap(),
        context,
        pin:None,restore_context:std::ptr::null_mut(),
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::run_local_profile_game(Path::new(&parent), &key, binding, &mut platform)
    })) {
        Ok(Ok(result)) => match crate::native_json::utf16_result(&result, capacity) {
            Ok(text) => {
                unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
                0
            }
            Err(_) => 82,
        },
        Ok(Err(error)) => launch_status(error),
        Err(_) => 7,
    }
}
use std::path::Path;
/// Trusted native-host boundary, not a launcher IPC schema. Discovery roots
/// come from the host; commands/targets come only from the encrypted binding.
/// # Safety
/// Same buffer/callback contract as launch_local. scan is independent readable
/// UTF8; check/context remain valid until return and must never unwind.
/// cancel is null or a live token from saveborne_cloud_cancel_create. Cancellation
/// prevents pending work; it never terminates or detaches an already started game.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_local_planned(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    binding: *const u8,
    binding_len: usize,
    scan: *const u8,
    scan_len: usize,
    cancel: *const c_void,
    check: Option<crate::profile_ffi::ProcessCheck>,
    start: Option<Start>,
    wait: Option<Wait>,
    context: *mut c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    unsafe{launch_planned(parent,parent_len,key,key_len,binding,binding_len,scan,scan_len,cancel,check,start,wait,context,output,capacity,None,None,None)}
}
/// Cloud-capable trusted host entry. Only the protected binding determines the
/// command and destination. Client/request bytes live through this invocation.
/// # Safety
/// Same bounded/pinned pointer and callback contracts as launch_local_planned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_cloud_planned(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    client:*const u8,client_len:usize,binding:*const u8,binding_len:usize,
    request:*const u8,request_len:usize,cancel:*const c_void,
    check:Option<crate::profile_ffi::ProcessCheck>,start:Option<Start>,wait:Option<Wait>,
    context:*mut c_void,output:*mut u16,capacity:usize,
) -> u32 {
    if client.is_null() || !(1..=16384).contains(&client_len){return 1;}
    unsafe{launch_planned(parent,parent_len,key,key_len,binding,binding_len,request,request_len,cancel,check,start,wait,context,output,capacity,Some(std::slice::from_raw_parts(client,client_len)),None,None)}
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CloudLaunchRequest{scan:crate::WindowsScanRequest,created_at:String,device:String,#[serde(default)]local_only:bool}
/// Native transactional receive capability. Older launch ABIs remain read-only
/// for incoming saves, even when a registration has opted in.
/// # Safety
/// Same pinned buffers/lifetimes as cloud_planned. Pin and rename must hold
/// checked input/parent leases and perform exclusive handle-relative renames.
#[cfg(feature="experimental-restore")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_cloud_restoring(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    client:*const u8,client_len:usize,binding:*const u8,binding_len:usize,
    request:*const u8,request_len:usize,cancel:*const c_void,
    check:Option<crate::profile_ffi::ProcessCheck>,start:Option<Start>,wait:Option<Wait>,
    context:*mut c_void,pin:Option<Pin>,rename:Option<RestoreRename>,restore_context:*mut c_void,
    output:*mut u16,capacity:usize,
)->u32{
    if client.is_null() || !(1..=16384).contains(&client_len) || pin.is_none() || rename.is_none() || restore_context.is_null(){return 1;}
    unsafe{launch_planned(parent,parent_len,key,key_len,binding,binding_len,request,request_len,cancel,check,start,wait,context,output,capacity,Some(std::slice::from_raw_parts(client,client_len)),Some((pin.unwrap(),rename.unwrap(),restore_context)),None)}
}
/// Same restore/lease contract as cloud_restoring; progress is observation only.
/// # Safety
/// The callback/context must remain valid until this synchronous call returns.
#[cfg(feature="experimental-restore")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_launch_cloud_observed(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    client:*const u8,client_len:usize,binding:*const u8,binding_len:usize,
    request:*const u8,request_len:usize,cancel:*const c_void,
    check:Option<crate::profile_ffi::ProcessCheck>,start:Option<Start>,wait:Option<Wait>,
    context:*mut c_void,pin:Option<Pin>,rename:Option<RestoreRename>,restore_context:*mut c_void,
    progress:Option<LaunchProgress>,output:*mut u16,capacity:usize,
)->u32{
    if (client.is_null() && client_len!=0) || client_len>16384 || pin.is_none() || rename.is_none() || restore_context.is_null(){return 1;}
    unsafe{launch_planned(parent,parent_len,key,key_len,binding,binding_len,request,request_len,cancel,check,start,wait,context,output,capacity,Some(if client_len==0{&[]}else{std::slice::from_raw_parts(client,client_len)}),Some((pin.unwrap(),rename.unwrap(),restore_context)),progress)}
}
unsafe fn launch_planned(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,binding:*const u8,binding_len:usize,
    scan:*const u8,scan_len:usize,cancel:*const c_void,check:Option<crate::profile_ffi::ProcessCheck>,
    start:Option<Start>,wait:Option<Wait>,context:*mut c_void,output:*mut u16,capacity:usize,client:Option<&[u8]>,restore:Option<(Pin,RestoreRename,*mut c_void)>,progress:Option<LaunchProgress>,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null()
        || key_len != 64
        || binding.is_null()
        || binding_len != 32
        || scan.is_null()
        || !(1..=1048576).contains(&scan_len)
        || check.is_none()
        || start.is_none()
        || wait.is_none()
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let binding = unsafe { std::slice::from_raw_parts(binding, binding_len) };
    let scan = unsafe { std::slice::from_raw_parts(scan, scan_len) };
    let cancel = if cancel.is_null() {
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))
    } else {
        unsafe { &*cancel.cast::<std::sync::Arc<std::sync::atomic::AtomicBool>>() }.clone()
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<Vec<u16>, u32> {
        let binding = std::str::from_utf8(binding).map_err(|_| 1u32)?;
        if !crate::launch_bindings::binding_id(binding) {
            return Err(1);
        }
        let (scan,metadata,local_only)=if client.is_some(){
            let request:CloudLaunchRequest=serde_json::from_slice(scan).map_err(|_|1u32)?;
            if request.created_at.is_empty() || request.created_at.len()>80 || request.device.is_empty() || request.device.len()>256 || request.device.chars().any(char::is_control){return Err(1)}
            (request.scan,Some(crate::SnapshotMetadata{created_at:request.created_at,device:request.device,app_version:"Saveborne 6 pre-alpha".into()}),request.local_only)
        }else{(serde_json::from_slice::<crate::WindowsScanRequest>(scan).map_err(|_|1u32)?,None,false)};
        if client.is_some_and(|c|c.is_empty()) && !local_only{return Err(1);}
        #[cfg(feature="experimental-restore")]
        let _restore_scope=restore.map(|(_,rename,context)|crate::restore_fs::RenameScope::enter(Some(rename),context));
        let mut guard = crate::profile_ffi::ProfileProcessGuard {
            parent: Path::new(&parent),
            key: &key,
            callback: check.unwrap(),
            context,
        };
        let mut platform = Platform {
            progress,
            start: start.unwrap(),
            wait: wait.unwrap(),
            context,
            pin:restore.map(|r|r.0),restore_context:restore.map(|r|r.2).unwrap_or(std::ptr::null_mut()),
        };
        let store=crate::ConfigurationStore::open_existing(Path::new(&parent)).map_err(crate::profile_ffi::status)?;
        let(mut config,revision)=store.load(&key).map_err(crate::profile_ffi::status)?.ok_or(3u32)?;
        let registered = config.launch_binding(binding).map_err(crate::profile_ffi::status)?.ok_or(84u32)?;
        crate::launch_settings::check_launcher_command(&registered)?;
        if crate::launch_discovery::repair_missing_cemu_game(&mut config,binding,&scan,&cancel).map_err(launch_status)?{
            if cancel.load(std::sync::atomic::Ordering::Relaxed){return Err(48);}
            store.save_operation(&mut config,&key,Some(&revision)).map_err(crate::profile_ffi::status)?;
        }
        let use_cloud = matches!(registered.destination(), Some(crate::SyncDestination::Cloud { .. }));
        if use_cloud && !local_only && client.is_none_or(|value| value.is_empty()) {
            return Err(129);
        }
        let result = if local_only{
            crate::profile_launch::run_local_with_mode(Path::new(&parent),&key,binding,&mut platform,Some((&mut crate::WindowsSessionCaptureSources::new(scan),&mut guard,&cancel)),None,true)
        }else if use_cloud{
            let client=crate::profile_cloud_ffi::decode_client(client.ok_or(129u32)?)?;
            let mut backend=crate::profile_cloud::GoogleBackend::for_profile(&client,Path::new(&parent));
            crate::profile_launch::run_local(Path::new(&parent),&key,binding,&mut platform,Some((&mut crate::WindowsSessionCaptureSources::new(scan),&mut guard,&cancel)),Some((&mut backend,metadata.as_ref().unwrap())))
        }else{crate::run_local_profile_game_with_sources(
            Path::new(&parent),
            &key,
            binding,
            &mut platform,
            &mut crate::WindowsSessionCaptureSources::new(scan),
            &mut guard,
            &cancel,
        )}
        .map_err(launch_status)?;
        crate::native_json::utf16_result(&result, capacity).map_err(|_| 82u32)
    })) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureRequest {
    session_id: String,
    scan: crate::WindowsScanRequest,
    created_at: String,
    device: String,
}
#[derive(serde::Serialize)]
struct CaptureResult {
    session_id: String,
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}
fn capture_reason(error: &crate::SessionCaptureError) -> &'static str {
    use crate::{CaptureRetentionCause as C, SessionCaptureError as E};
    match error {
        E::Configuration(crate::ConfigurationError::Changed) => "profile_changed",
        E::Configuration(_) => "profile_unavailable",
        E::Backup(_) => "backup_verification",
        E::Process(_) => "writers_not_verified",
        E::Cancelled => "cancelled",
        E::InvalidSession => "invalid_session",
        E::AbnormalExitWithoutSave => "abnormal_exit_without_save",
        E::BindingChanged => "binding_changed",
        E::SourcePlan => "source_plan_changed",
        E::Unstable => "save_still_changing",
        E::RetainedSnapshot { cause, .. } => match cause {
            C::Cancelled => "cancelled",
            C::WritersNotVerified => "writers_not_verified",
            C::ProfileChanged => "profile_changed",
            C::SourceChanged => "source_changed",
            C::Verification => "backup_verification",
            C::SessionMismatch => "session_mismatch",
        },
    }
}
/// Resume a waiting session's stable capture, with trusted host discovery and
/// real process inspection. Codes86/87 also return bounded recovery status.
/// # Safety
/// Independent readable inputs; writable output4096..65536 UTF16 units. check
/// cannot unwind. Host pins profile/ancestors and calls off the UI thread.
/// cancel is null or a live token from saveborne_cloud_cancel_create.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_session_capture(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    cancel: *const c_void,
    check: Option<crate::profile_ffi::ProcessCheck>,
    context: *mut c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null()
        || key_len != 64
        || request.is_null()
        || !(1..=1048576).contains(&request_len)
        || check.is_none()
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let cancel = if cancel.is_null() {
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false))
    } else {
        unsafe { &*cancel.cast::<std::sync::Arc<std::sync::atomic::AtomicBool>>() }.clone()
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(
        || -> Result<(u32, Vec<u16>), u32> {
            let request: CaptureRequest = serde_json::from_slice(request).map_err(|_| 1u32)?;
            if !crate::launch_bindings::binding_id(&request.session_id)
                || request.created_at.is_empty()
                || request.created_at.len() > 80
                || request.device.is_empty()
                || request.device.len() > 256
                || request.device.chars().any(char::is_control)
            {
                return Err(1);
            }
            let mut guard = crate::profile_ffi::ProfileProcessGuard {
                parent: Path::new(&parent),
                key: &key,
                callback: check.unwrap(),
                context,
            };
            let mut resolver=crate::WindowsSessionCaptureSources::new(request.scan);
            let prepared=crate::rom_library::prepare_capture(Path::new(&parent),&key,&request.session_id,&mut resolver,&mut guard,&cancel);
            if matches!(prepared,Ok(false)){
                let text=crate::native_json::utf16_result(&CaptureResult{session_id:request.session_id,state:"no_save_yet",snapshot_id:None,reason:None},capacity).map_err(|_|82u32)?;return Ok((0,text));
            }
            if let Err(error) = prepared {
                let code = if matches!(error, crate::SessionCaptureError::AbnormalExitWithoutSave) { 119 } else { 86 };
                let result = CaptureResult {
                    session_id: request.session_id, state: "held", snapshot_id: None,
                    reason: Some(capture_reason(&error)),
                };
                return Ok((code, crate::native_json::utf16_result(&result, capacity).map_err(|_| 82u32)?));
            }
            let result = crate::capture_profile_session(
                Path::new(&parent),
                &key,
                &request.session_id,
                &mut resolver,
                &mut guard,
                &mut crate::TimedCaptureQuiet::default(),
                crate::SnapshotMetadata {
                    created_at: request.created_at,
                    device: request.device,
                    app_version: "Saveborne 6 pre-alpha".into(),
                },
                &cancel,
            );
            let (code, state, snapshot_id, reason) = match result {
                Ok(snapshot) => (0, "captured", Some(snapshot.id), None),
                Err(error @ crate::SessionCaptureError::RetainedSnapshot { .. }) => {
                    let reason = capture_reason(&error);
                    let crate::SessionCaptureError::RetainedSnapshot { snapshot_id, .. } = error
                    else {
                        unreachable!()
                    };
                    (87, "retained", Some(snapshot_id), Some(reason))
                }
                Err(error) => (86, "held", None, Some(capture_reason(&error))),
            };
            let text = crate::native_json::utf16_result(
                &CaptureResult {
                    session_id: request.session_id,
                    state,
                    snapshot_id,
                    reason,
                },
                capacity,
            )
            .map_err(|_| 82u32)?;
            Ok((code, text))
        },
    )) {
        Ok(Ok((code, text))) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            code
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
