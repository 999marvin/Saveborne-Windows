//! Allowlisted artwork metadata; credentials never cross back into the UI.
use zeroize::Zeroizing;
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_media(parent:*const u16,parent_len:usize,key:*const u8,key_len:usize,request:*const u8,request_len:usize,output:*mut u16,capacity:usize)->u32 {
    if key.is_null() || key_len!=64 || request.is_null() || request_len==0 || request_len>65536 || output.is_null() || !(4096..=1048576).contains(&capacity){return 1;}
    unsafe{output.write(0)};
    let Some(parent)=(unsafe{crate::windows_path(parent,parent_len)}) else{return 1;};
    let key=Zeroizing::new(unsafe{std::slice::from_raw_parts(key,key_len)}.to_vec());
    let bytes=Zeroizing::new(unsafe{std::slice::from_raw_parts(request,request_len)}.to_vec());
    match std::panic::catch_unwind(||->Result<Vec<u16>,u32>{
        let action=serde_json::from_slice(&bytes).map_err(|_|102u32)?;
        let result=crate::game_catalog::media::run_profile_media(std::path::Path::new(&parent),&key,action)?;
        crate::native_json::utf16_result(&result,capacity).map_err(|_|3u32)
    }) {Ok(Ok(text))=>{unsafe{std::ptr::copy_nonoverlapping(text.as_ptr(),output,text.len())};0},Ok(Err(code))=>code,Err(_)=>7}
}
