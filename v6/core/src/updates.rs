//! Explicit release checks/downloads. No profile, save, credential persistence or execution.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, sync::atomic::{AtomicBool, Ordering}, time::{Duration,Instant}};
const API: &str = "https://api.github.com/repos/999marvin/Saveborne-Windows";
const LIMIT: u64 = 512 * 1024 * 1024;
pub(crate) const VERSION: &str = include_str!("../../VERSION");
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Error { Access, Network, Metadata, Cancelled, Storage, Verification }
impl Error { fn code(self)->u32 {match self {Self::Access=>200,Self::Network=>201,Self::Metadata=>202,Self::Cancelled=>203,Self::Storage=>204,Self::Verification=>205}} }
#[derive(Clone, Deserialize, Serialize, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Update {version:String,release_id:u64,asset_id:u64,size:u64,sha256:String}
impl Update {fn filename(&self)->String {format!("Saveborne-{}-x64-Setup.exe",self.version)}}
#[derive(Deserialize)]
struct Release {id:u64,tag_name:String,draft:bool,assets:Vec<Asset>}
#[derive(Deserialize)]
struct Asset {id:u64,name:String,size:u64,state:String,digest:Option<String>}
fn version(text:&str)->Option<[u32;3]> {
    let rows=text.split('.').collect::<Vec<_>>();if rows.len()!=3{return None;}
    let mut result=[0;3];
    for(index,row)in rows.iter().enumerate(){if row.is_empty() || row.len()>5 || !row.bytes().all(|v|v.is_ascii_digit()) || (row.len()>1 && row.starts_with('0')){return None;}result[index]=row.parse().ok()?;}
    (result[0]<=255 && result[1]<=255 && result[2]<=65535).then_some(result)
}
fn release_update(release:Release)->Option<Update> {
    if release.draft || release.id==0{return None;}
    let text=release.tag_name.strip_prefix('v')?.strip_suffix("-preview")?;
    version(text)?;let filename=format!("Saveborne-{text}-x64-Setup.exe");
    let mut assets=release.assets.into_iter().filter(|a|a.name==filename);
    let asset=assets.next()?;if assets.next().is_some() || asset.id==0 || asset.state!="uploaded" || !(1024..=LIMIT).contains(&asset.size){return None;}
    let sha256=asset.digest?.strip_prefix("sha256:")?.to_owned();
    if sha256.len()!=64 || !sha256.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)){return None;}
    Some(Update{version:text.into(),release_id:release.id,asset_id:asset.id,size:asset.size,sha256})
}
fn select(bytes:&[u8],current:&str)->Result<Option<Update>,Error> {
    let current=version(current).ok_or(Error::Metadata)?;
    let rows:Vec<Release>=serde_json::from_slice(bytes).map_err(|_|Error::Metadata)?;
    if rows.len()>30{return Err(Error::Metadata);}
    Ok(rows.into_iter().filter_map(release_update).filter(|r|version(&r.version).is_some_and(|v|v>current)).max_by_key(|r|version(&r.version)))
}
fn cancelled(cancel:&AtomicBool)->Result<(),Error>{if cancel.load(Ordering::Relaxed){Err(Error::Cancelled)}else{Ok(())}}
fn client()->Result<reqwest::blocking::Client,Error>{
    reqwest::blocking::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5)).timeout(Duration::from_secs(5)).user_agent("Saveborne-Updater/1").build().map_err(|_|Error::Network)
}
fn response(client:&reqwest::blocking::Client,url:&str,binary:bool)->Result<reqwest::blocking::Response,Error>{
    let request=client.get(url).header("Accept",if binary{"application/octet-stream"}else{"application/vnd.github+json"}).header("X-GitHub-Api-Version","2022-11-28");
    request.send().map_err(|_|Error::Network)
}
fn status(response:&reqwest::blocking::Response)->Result<(),Error>{
    if response.status().is_success(){Ok(())}else if matches!(response.status().as_u16(),401|403|404){Err(Error::Access)}else{Err(Error::Network)}
}
fn metadata(mut response:reqwest::blocking::Response,cancel:&AtomicBool)->Result<Vec<u8>,Error>{
    status(&response)?;let mut output=Vec::new();let mut buffer=[0;16384];
    loop{cancelled(cancel)?;let count=response.read(&mut buffer).map_err(|_|Error::Network)?;if count==0{break;}if output.len()+count>2*1024*1024{return Err(Error::Metadata);}output.extend_from_slice(&buffer[..count]);}Ok(output)
}
fn check(cancel:&AtomicBool)->Result<Option<Update>,Error>{
    cancelled(cancel)?;select(&metadata(response(&client()?,&format!("{API}/releases?per_page=30"),false)?,cancel)?,VERSION.trim())
}
fn allowed_asset_redirect(text:&str)->bool {
    reqwest::Url::parse(text).ok().is_some_and(|url|url.scheme()=="https" && url.username().is_empty() && url.password().is_none() && url.port_or_known_default()==Some(443) && url.host_str()==Some("release-assets.githubusercontent.com") && url.fragment().is_none())
}
fn asset_body(client:&reqwest::blocking::Client,update:&Update,cancel:&AtomicBool)->Result<reqwest::blocking::Response,Error>{
    cancelled(cancel)?;let response=response(client,&format!("{API}/releases/assets/{}",update.asset_id),true)?;
    if response.status().is_redirection(){
        let location=response.headers().get(reqwest::header::LOCATION).and_then(|v|v.to_str().ok()).filter(|v|allowed_asset_redirect(v)).ok_or(Error::Metadata)?;
        // Follow only the validated GitHub asset URL.
        let next=client.get(location).send().map_err(|_|Error::Network)?;status(&next)?;Ok(next)
    }else{status(&response)?;Ok(response)}
}
fn copy_verified(input:&mut dyn Read,output:&mut dyn Write,update:&Update,cancel:&AtomicBool,progress:&mut dyn FnMut(u64,u64))->Result<(),Error>{
    let began=Instant::now();let mut digest=Sha256::new();let mut total=0;let mut header=Vec::new();let mut buffer=[0;65536];progress(0,update.size);
    loop{cancelled(cancel)?;if began.elapsed()>Duration::from_secs(600){return Err(Error::Network);}let count=input.read(&mut buffer).map_err(|_|Error::Network)?;if count==0{break;}total+=count as u64;if total>update.size || total>LIMIT{return Err(Error::Verification);}
        if header.len()<2{header.extend_from_slice(&buffer[..count.min(2-header.len())]);}
        output.write_all(&buffer[..count]).map_err(|_|Error::Storage)?;digest.update(&buffer[..count]);progress(total,update.size);
    }
    cancelled(cancel)?;if total!=update.size || header!=b"MZ" || format!("{:x}",digest.finalize())!=update.sha256{return Err(Error::Verification);}Ok(())
}
struct Staging {directory:PathBuf,path:PathBuf,keep:bool,owned:bool}
impl Drop for Staging {fn drop(&mut self){if !self.keep && crate::discovery_fs::checked_local_path(&self.path).is_ok(){if self.owned{let _=fs::remove_file(&self.path);}let _=fs::remove_dir(&self.directory);}}}
fn download(root:&Path,update:&Update,cancel:&AtomicBool,progress:&mut dyn FnMut(u64,u64))->Result<PathBuf,Error>{
    cancelled(cancel)?;let client=client()?;
    // Re-fetch this exact release; replaced/yanked assets cannot reuse an old approval.
    let release:Release=serde_json::from_slice(&metadata(response(&client,&format!("{API}/releases/{}",update.release_id),false)?,cancel)?).map_err(|_|Error::Metadata)?;
    if release_update(release).as_ref()!=Some(update) || version(&update.version)<=version(VERSION.trim()){return Err(Error::Metadata);}
    crate::discovery_fs::checked_local_path(root).map_err(|_|Error::Storage)?;
    if !root.exists(){crate::snapshot::private_directory(root,true).map_err(|_|Error::Storage)?;}
    if !root.is_dir(){return Err(Error::Storage);}
    let mut random=[0;16];getrandom::getrandom(&mut random).map_err(|_|Error::Storage)?;
    let directory=root.join(format!("download-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>()));
    crate::snapshot::private_directory(&directory,false).map_err(|_|Error::Storage)?;
    let mut staging=Staging{path:directory.join(update.filename()),directory,keep:false,owned:false};
    let mut file=crate::snapshot::create_file(&staging.path).map_err(|_|Error::Storage)?;
    staging.owned=true;
    let mut response=asset_body(&client,update,cancel)?;
    if response.content_length().is_some_and(|v|v!=update.size){return Err(Error::Verification);}
    copy_verified(&mut response,&mut file,update,cancel,progress)?;file.sync_all().map_err(|_|Error::Storage)?;
    cancelled(cancel)?;staging.keep=true;Ok(staging.path.clone())
}
fn verify(root:&Path,path:&Path,update:&Update,cancel:&AtomicBool)->Result<(),Error>{
    if path.file_name().and_then(|v|v.to_str())!=Some(update.filename().as_str()) || path.parent().and_then(Path::parent)!=Some(root)
        || !path.parent().and_then(Path::file_name).and_then(|v|v.to_str()).is_some_and(|v|v.len()==41 && v.starts_with("download-") && v[9..].bytes().all(|b|b.is_ascii_hexdigit())){return Err(Error::Storage);}
    crate::discovery_fs::checked_local_path(path).map_err(|_|Error::Storage)?;
    let mut file=fs::File::open(path).map_err(|_|Error::Storage)?;copy_verified(&mut file,&mut std::io::sink(),update,cancel,&mut |_,_|{})
}
#[derive(Deserialize)]
#[serde(tag="action",rename_all="snake_case",deny_unknown_fields)]
enum Request {Check{},Download{update:Update},Verify{update:Update,path:PathBuf}}
fn run(root:&Path,request:&Request,cancel:&AtomicBool,progress:&mut dyn FnMut(u64,u64))->Result<serde_json::Value,Error>{
    let result=(||match request{Request::Check{}=>Ok(serde_json::json!({"current":VERSION.trim(),"update":check(cancel)?})),Request::Download{update}=>Ok(serde_json::json!({"path":download(root,update,cancel,progress)?})),Request::Verify{update,path}=>{verify(root,path,update,cancel)?;Ok(serde_json::json!({"verified":true}))}})();
    cancelled(cancel)?;result
}
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_update(root:*const u16,root_len:usize,request:*const u8,length:usize,cancel:*const std::ffi::c_void,progress:Option<extern "C" fn(*mut std::ffi::c_void,u64,u64)>,context:*mut std::ffi::c_void,output:*mut u16,capacity:usize)->u32{
    if request.is_null() || !(1..=16384).contains(&length) || output.is_null() || !(4096..=65536).contains(&capacity){return 1;}
    unsafe{output.write(0)};let Some(root)=(unsafe{crate::windows_path(root,root_len)})else{return 1;};
    let request=zeroize::Zeroizing::new(unsafe{std::slice::from_raw_parts(request,length)}.to_vec());
    let local=AtomicBool::new(false);let cancelled=if cancel.is_null(){&local}else{unsafe{&**cancel.cast::<std::sync::Arc<AtomicBool>>()}};
    match std::panic::catch_unwind(||->Result<Vec<u16>,u32>{let request=serde_json::from_slice(&request).map_err(|_|202u32)?;let result=run(Path::new(&root),&request,cancelled,&mut |done,total|{if let Some(callback)=progress{callback(context,done,total)}}).map_err(Error::code)?;crate::native_json::utf16_result(&result,capacity).map_err(|_|2u32)}){
        Ok(Ok(text))=>{unsafe{std::ptr::copy_nonoverlapping(text.as_ptr(),output,text.len())};0},Ok(Err(code))=>code,Err(_)=>7
    }
}
#[cfg(test)]
mod tests;
