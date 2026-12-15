use crate::{DeviceEnrollmentError as Error, DeviceEnrollmentHost, PendingDeviceEnrollment, ShortDeviceEnrollmentHost};
use serde::Deserialize;
use std::{ffi::c_void, path::Path, sync::{Arc,atomic::AtomicBool}};
use zeroize::Zeroizing;

fn status(error:Error)->u32 {match error {
    Error::ConsentRequired=>160,Error::InvalidCode=>161,Error::InvalidAddress=>162,
    Error::Network=>163,Error::Authentication=>164,Error::Expired=>165,
    Error::Cancelled=>166,Error::AttemptsExhausted=>167,Error::ConfirmationLost=>168,
    Error::InvalidDevice=>169,Error::ArtworkUnavailable=>170,Error::VaultMismatch=>171,Error::Configuration(error)=>crate::profile_ffi::status(error),
}}
unsafe fn cancel(pointer:*const c_void)->Arc<AtomicBool>{
    if pointer.is_null(){Arc::new(AtomicBool::new(false))}else{unsafe{&*pointer.cast::<Arc<AtomicBool>>()}.clone()}
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShareRequest{ip:std::net::Ipv4Addr,device:String,consent:bool,#[serde(default)]short_code:bool,#[serde(default)]include_artwork:bool}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JoinRequest{#[serde(deserialize_with="secret")]code:Zeroizing<String>,device:String,consent:bool,#[serde(default)]interfaces:Vec<std::net::Ipv4Addr>,#[serde(default)]artwork_only:bool,#[serde(default)]verify_only:bool}
fn secret<'de,D:serde::Deserializer<'de>>(d:D)->Result<Zeroizing<String>,D::Error>{String::deserialize(d).map(Zeroizing::new)}

/// # Safety
/// Independent bounded path/key/request/output buffers. Caller pins the profile
/// and keeps cancellation and callback context live through return. Ready receives
/// a temporary SECRET code, never a log event; it must synchronously copy it into
/// the explicit enrollment UI only. Callback must not unwind. No app UI in Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_device_share(
    parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    request:*const u8,request_len:usize,cancel_pointer:*const c_void,
    ready:Option<unsafe extern "C" fn(*mut c_void,*const u16,usize)->u32>,context:*mut c_void,
    output:*mut u16,capacity:usize,
)->u32{
    if output.is_null() || !(4096..=65536).contains(&capacity){return 1;}
    unsafe{output.write(0)};
    if key.is_null() || key_len!=64 || request.is_null() || !(1..=2048).contains(&request_len) || ready.is_none(){return 1;}
    let Some(parent)=(unsafe{crate::windows_path(parent,parent_len)})else{return 1;};
    let key=Zeroizing::new(unsafe{std::slice::from_raw_parts(key,key_len)}.to_vec());
    let cancelled=unsafe{cancel(cancel_pointer)};
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<Vec<u16>,u32>{
        let request:ShareRequest=serde_json::from_slice(unsafe{std::slice::from_raw_parts(request,request_len)}).map_err(|_|1u32)?;
        // Reject unavailable profiles before opening a listener or presenting a code.
        let store=crate::ConfigurationStore::open_existing(Path::new(&parent)).map_err(crate::profile_ffi::status)?;
        let (config,_)=store.load(&key).map_err(crate::profile_ffi::status)?.ok_or(2u32)?;
        config.backup_key().map_err(crate::profile_ffi::status)?;
        if request.include_artwork && config.artwork_api_key().is_none(){return Err(170);}
        let result=if request.short_code{
            let host=ShortDeviceEnrollmentHost::bind(request.ip,request.device,request.consent).map_err(status)?;
            let code=host.code();let wide=Zeroizing::new(code.encode_utf16().collect::<Vec<_>>());
            if unsafe{ready.unwrap()(context,wide.as_ptr(),wide.len())}!=0{return Err(166);}
            host.share_recording(Path::new(&parent),&key,&cancelled,request.include_artwork,true).map_err(status)?
        }else{
            let host=DeviceEnrollmentHost::bind(request.ip,request.device,request.consent).map_err(status)?;
            let code=host.code();let wide=Zeroizing::new(code.encode_utf16().collect::<Vec<_>>());
            if unsafe{ready.unwrap()(context,wide.as_ptr(),wide.len())}!=0{return Err(166);}
            host.share_with_artwork(Path::new(&parent),&key,&cancelled,request.include_artwork).map_err(status)?
        };
        crate::native_json::utf16_result(&result,capacity).map_err(|_|7u32)
    })){
        Ok(Ok(text))=>{unsafe{std::ptr::copy_nonoverlapping(text.as_ptr(),output,text.len())};0},
        Ok(Err(code))=>code,Err(_)=>7,
    }
}

/// # Safety
/// Request is a bounded readable UTF8 object, pending is an independent writable
/// pointer. Success transfers an opaque pending grant; caller must consume it with
/// commit or destroy it exactly once. No profile/key/directory is created here.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_device_receive(
    request:*const u8,request_len:usize,cancel_pointer:*const c_void,pending:*mut *mut c_void,
)->u32{
    if pending.is_null(){return 1;}unsafe{pending.write(std::ptr::null_mut())};
    if request.is_null() || !(1..=2048).contains(&request_len){return 1;}
    let cancelled=unsafe{cancel(cancel_pointer)};
    match std::panic::catch_unwind(||->Result<PendingDeviceEnrollment,u32>{
        let request:JoinRequest=serde_json::from_slice(unsafe{std::slice::from_raw_parts(request,request_len)}).map_err(|_|1u32)?;
        if request.verify_only && (request.artwork_only || request.code.trim().starts_with("SBC1-")) {return Err(1u32);}
        let pending=if request.code.trim().starts_with("SBC1-"){PendingDeviceEnrollment::receive(&request.code,&request.device,request.consent,&cancelled).map_err(status)}else{PendingDeviceEnrollment::receive_short(&request.code,&request.device,&request.interfaces,request.consent,&cancelled).map_err(status)}?;
        Ok(if request.verify_only {pending.verify_only()}else if request.artwork_only {pending.artwork_only()}else{pending})
    }){
        Ok(Ok(value))=>{unsafe{pending.write(Box::into_raw(Box::new(value)).cast())};0},
        Ok(Err(code))=>code,Err(_)=>7,
    }
}
/// # Safety
/// Pending is a unique live pointer returned by receive. Always consumed, even
/// if other arguments are invalid. Independent bounded profile/key/output buffers;
/// caller pins the private destination and owns its local storage-key protection.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_device_commit(
    pending:*mut c_void,parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,
    cancel_pointer:*const c_void,output:*mut u16,capacity:usize,
)->u32{
    if pending.is_null(){return 1;}let pending=unsafe{Box::from_raw(pending.cast::<PendingDeviceEnrollment>())};
    if output.is_null() || !(4096..=65536).contains(&capacity){return 1;}unsafe{output.write(0)};
    if key.is_null() || key_len!=64{return 1;}
    let Some(parent)=(unsafe{crate::windows_path(parent,parent_len)})else{return 1;};
    let key=Zeroizing::new(unsafe{std::slice::from_raw_parts(key,key_len)}.to_vec());let cancelled=unsafe{cancel(cancel_pointer)};
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(||->Result<Vec<u16>,u32>{
        let result=pending.commit(Path::new(&parent),&key,&cancelled).map_err(status)?;
        crate::native_json::utf16_result(&result,capacity).map_err(|_|7u32)
    })){
        Ok(Ok(text))=>{unsafe{std::ptr::copy_nonoverlapping(text.as_ptr(),output,text.len())};0},
        Ok(Err(code))=>code,Err(_)=>7,
    }
}
/// # Safety
/// Null or a unique unconsumed pending pointer; no concurrent calls.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_device_pending_destroy(pending:*mut c_void){
    if !pending.is_null(){drop(unsafe{Box::from_raw(pending.cast::<PendingDeviceEnrollment>())});}
}
