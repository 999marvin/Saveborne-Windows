//! Windows worker bridge. Fixed status/events only; never token/key/error text.
use crate::{
    CloudProfileError, CloudProfileEvent, CloudProfilePhase,
    TransferPhase,
};
use std::ffi::c_void;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use zeroize::{Zeroize, Zeroizing};
type Progress = Option<unsafe extern "C" fn(*mut c_void, u32, u64, u64)>;
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientConfig {
    client_id: String,
    client_secret: Option<String>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NativeSessionSync{action:String,session_id:String,scan:crate::WindowsScanRequest}
/// Local registration validation only; returns its public client ID, not secrets.
/// # Safety
/// Readable client bytes of the given length; independent writable UTF-16 output.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_google_client_id(
    client: *const u8,
    length: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if client.is_null()
        || !(1..=16384).contains(&length)
        || output.is_null()
        || !(4096..=65536).contains(&capacity)
    {
        return 1;
    }
    unsafe { output.write(0) };
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let client = decode_client(unsafe { std::slice::from_raw_parts(client, length) })?;
        crate::native_json::utf16_result(
            &serde_json::json!({"client_id":client.client_id()}),
            capacity,
        )
        .map_err(|_| 41u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
/// Offline protected-profile metadata; never refreshes grants or opens a browser.
/// # Safety
/// Same bounded independent path/key/output contract as profile_cloud.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_cloud_overview(
    parent: *const u16,
    length: usize,
    key: *const u8,
    key_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if key.is_null() || key_len != 64 || output.is_null() || !(4096..=1048576).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    let Some(parent) = (unsafe { crate::windows_path(parent, length) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let overview = crate::read_profile_cloud_overview(std::path::Path::new(&parent), &key)
            .map_err(crate::profile_ffi::status)?;
        crate::native_json::utf16_result(&overview, capacity).map_err(|_| 45u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
/// Interactive sign-in only. Browser callback returns 0 when presentation starts;
/// no raw OAuth data is returned to the native host.
/// # Safety
/// Same independent buffers/token/callback lifetime contract as profile_cloud.
/// Browser/context remain live through return; callbacks must not unwind. The URL
/// slice is valid only during the callback and must never be logged.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_google_connect(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    client: *const u8,
    client_len: usize,
    request: *const u8,
    request_len: usize,
    cancel: *const c_void,
    browser: Option<unsafe extern "C" fn(*mut c_void, *const u16, usize) -> u32>,
    progress: Progress,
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
        || client.is_null()
        || !(1..=16384).contains(&client_len)
        || request.is_null()
        || !(1..=16384).contains(&request_len)
        || browser.is_none()
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let client = Zeroizing::new(unsafe { std::slice::from_raw_parts(client, client_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let cancel = if cancel.is_null() {
        Arc::new(AtomicBool::new(false))
    } else {
        unsafe { &*cancel.cast::<Arc<AtomicBool>>() }.clone()
    };
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let client = decode_client(&client)?;
        let request: crate::GoogleConnectRequest =
            serde_json::from_slice(request).map_err(|_| 1u32)?;
        let result = crate::run_profile_google_connect(
            std::path::Path::new(&parent),
            &key,
            &client,
            request,
            &cancel,
            &mut |url| {
                let wide: Vec<u16> = url.encode_utf16().collect();
                if wide.len() > 8192 {
                    return Err(CloudProfileError::BrowserUnavailable);
                }
                let opened = unsafe { browser.unwrap()(context, wide.as_ptr(), wide.len()) };
                if opened != 0 {
                    return Err(CloudProfileError::BrowserUnavailable);
                }
                Ok(())
            },
            &mut |event| {
                let stage = match event {
                    CloudProfileEvent::Phase(CloudProfilePhase::OpeningProfile) => 1,
                    CloudProfileEvent::Phase(CloudProfilePhase::WaitingForSignIn) => 7,
                    CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile) => 3,
                    _ => return,
                };
                if let Some(callback) = progress {
                    unsafe { callback(context, stage, 0, 0) };
                }
            },
        )
        .map_err(status)?;
        crate::native_json::utf16_result(&result, capacity).map_err(|_| 45u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
pub(crate) fn decode_client(bytes: &[u8]) -> Result<crate::GoogleOAuthClient, u32> {
    let mut config: ClientConfig = serde_json::from_slice(bytes).map_err(|_| 1u32)?;
    crate::GoogleOAuthClient::new(
        std::mem::take(&mut config.client_id),
        config.client_secret.take(),
    )
    .map_err(|_| 41u32)
}
impl Drop for ClientConfig {
    fn drop(&mut self) {
        if let Some(value) = &mut self.client_secret {
            value.zeroize();
        }
    }
}
pub(crate) use crate::profile_cloud::status;
#[unsafe(no_mangle)]
pub extern "C" fn saveborne_cloud_cancel_create() -> *mut c_void {
    Box::into_raw(Box::new(Arc::new(AtomicBool::new(false)))).cast()
}
/// # Safety
/// Token is live from create; must not race destroy or be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_cloud_cancel_request(token: *const c_void) {
    if !token.is_null() {
        unsafe { &*token.cast::<Arc<AtomicBool>>() }.store(true, Ordering::Relaxed);
    }
}
/// # Safety
/// Token is null or live from create; must not race destroy.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_cloud_cancel_requested(token: *const c_void) -> u32 {
    u32::from(!token.is_null()
        && unsafe { &*token.cast::<Arc<AtomicBool>>() }.load(Ordering::Relaxed))
}
/// # Safety
/// Destroy exactly once, after all request/worker calls using the handle returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_cloud_cancel_destroy(token: *mut c_void) {
    if !token.is_null() {
        drop(unsafe { Box::from_raw(token.cast::<Arc<AtomicBool>>()) });
    }
}
/// # Safety
/// Independent readable inputs; writable UTF-16 output 4096..=65536 units.
/// Key is 64 bytes; client JSON/request are 1..=16384 bytes. Token may be null or
/// live from create until this function returns. Callback/context remain live
/// and callback must never unwind. Host pins the existing profile and ancestors.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_cloud(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    client: *const u8,
    client_len: usize,
    request: *const u8,
    request_len: usize,
    cancel: *const c_void,
    progress: Progress,
    context: *mut c_void,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    unsafe{saveborne_profile_cloud_guarded(parent,parent_len,key,key_len,client,client_len,request,request_len,cancel,None,progress,context,output,capacity)}
}
/// Same bounded/pinned input contract as profile_cloud. SynchronizeGame also
/// requires a non-unwinding process callback, valid until this function returns.
/// # Safety
/// All pointers and callbacks follow profile_cloud and profile_backup contracts.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_cloud_guarded(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    client:*const u8,client_len:usize,request:*const u8,request_len:usize,
    cancel:*const c_void,processes:Option<crate::profile_ffi::ProcessCheck>,
    progress:Progress,context:*mut c_void,output:*mut u16,capacity:usize,
) -> u32 {
    unsafe{saveborne_profile_cloud_automatic(parent,parent_len,key,key_len,client,client_len,request,request_len,cancel,processes,None,None,std::ptr::null_mut(),progress,context,output,capacity)}
}
type Pin=unsafe extern "C" fn(*mut c_void,*const u16,usize,u32)->u32;
type RestoreRename=unsafe extern "C" fn(*mut c_void,*const u16,usize,*const u16,usize)->u32;
struct RestorePlatform{pin:Pin,context:*mut c_void}
impl crate::RegisteredGamePlatform for RestorePlatform{
    fn start(&mut self,_:&str,_:&[String],_:&str)->Result<(),()>{Err(())}
    fn wait_tree_exit(&mut self)->Result<i32,()>{Err(())}
    fn pin_preplay_restore(&mut self,paths:&[(std::path::PathBuf,bool)])->Result<(),()>{
        use std::os::windows::ffi::OsStrExt;
        for(path,file)in paths{let wide=path.as_os_str().encode_wide().collect::<Vec<_>>();if unsafe{(self.pin)(self.context,wide.as_ptr(),wide.len(),u32::from(*file))}!=0{return Err(())}}Ok(())
    }
}
/// Same buffer contract as the guarded worker; optional pin callback/context
/// stay live through return. No automatic restore without this host capability.
/// # Safety
/// All pointers/callbacks follow saveborne_profile_cloud_guarded's contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_cloud_automatic(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    client:*const u8,client_len:usize,request:*const u8,request_len:usize,
    cancel:*const c_void,processes:Option<crate::profile_ffi::ProcessCheck>,pin:Option<Pin>,rename:Option<RestoreRename>,pin_context:*mut c_void,
    progress:Progress,context:*mut c_void,output:*mut u16,capacity:usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null()
        || key_len != 64
        || client.is_null()
        || !(1..=16384).contains(&client_len)
        || request.is_null()
        || !(1..=16384).contains(&request_len)
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let client = Zeroizing::new(unsafe { std::slice::from_raw_parts(client, client_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    let cancel = if cancel.is_null() {
        Arc::new(AtomicBool::new(false))
    } else {
        unsafe { &*cancel.cast::<Arc<AtomicBool>>() }.clone()
    };
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let client = decode_client(&client)?;
        let mut resolver=None;
        let action=if serde_json::from_slice::<serde_json::Value>(request).map_err(|_|1u32)?.get("action").and_then(serde_json::Value::as_str)==Some("synchronize_session"){
            let input:NativeSessionSync=serde_json::from_slice(request).map_err(|_|1u32)?;
            if input.action!="synchronize_session"{return Err(1)}
            resolver=Some(crate::WindowsSessionCaptureSources::new(input.scan));
            crate::CloudProfileAction::SynchronizeSession{session_id:input.session_id}
        }else{serde_json::from_slice::<crate::CloudProfileAction>(request).map_err(|_|1u32)?};
        let parent=std::path::Path::new(&parent);
        let mut guard=processes.map(|callback|crate::profile_ffi::ProfileProcessGuard{parent,key:&key,callback,context});
        #[cfg(feature="experimental-restore")]
        let _restore_scope=crate::restore_fs::RenameScope::enter(rename,pin_context);
        let mut platform=if cfg!(feature="experimental-restore"){pin.zip(rename).map(|(pin,_)|RestorePlatform{pin,context:pin_context})}else{None};
        let result = crate::profile_cloud::run_guarded_profile_cloud_job(
            parent,
            &key,
            &client,
            action,
            &cancel,
            &mut |event| {
                let (stage, bytes, total) = match event {
                    CloudProfileEvent::Phase(phase) => (
                        match phase {
                            CloudProfilePhase::OpeningProfile => 1,
                            CloudProfilePhase::WaitingForSignIn => 7,
                            CloudProfilePhase::RefreshingAccount => 2,
                            CloudProfilePhase::SavingProfile => 3,
                            CloudProfilePhase::Connecting => 4,
                            CloudProfilePhase::Publishing => 5,
                            CloudProfilePhase::ReadingHistory => 6,
                            CloudProfilePhase::UploadingSnapshot => 8,
                            CloudProfilePhase::DownloadingSnapshot => 9,
                        },
                        0,
                        0,
                    ),
                    CloudProfileEvent::Transfer(p) => (
                        match p.phase {
                            TransferPhase::Uploading => 10,
                            TransferPhase::Verifying => 11,
                            TransferPhase::Downloading => 12,
                            TransferPhase::ReadingHistory => 13,
                        },
                        p.bytes,
                        p.total,
                    ),
                };
                if let Some(callback) = progress {
                    unsafe { callback(context, stage, bytes, total) };
                }
            },
            guard.as_mut().map(|g|g as &mut dyn crate::OperationProcessGuard),
            resolver.as_mut().map(|r|r as &mut dyn crate::SessionCaptureSources),
            platform.as_mut().map(|p|p as &mut dyn crate::RegisteredGamePlatform),
        )
        .map_err(|error| if resolver.is_some() {
            crate::profile_cloud::session_upload_status(error)
        } else {
            status(error)
        })?;
        crate::native_json::utf16_result(&result, capacity).map_err(|_| 45u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
