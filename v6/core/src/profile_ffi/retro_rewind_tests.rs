use super::*;
use std::{fs,path::PathBuf};
fn ordinary(path:PathBuf)->PathBuf{let text=path.to_str().unwrap();PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text))}
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self){
        let temp=ordinary(fs::canonicalize(std::env::temp_dir()).unwrap());
        if fs::canonicalize(&self.0).ok().map(ordinary).as_ref()==Some(&self.0)
            && self.0.parent()==Some(temp.as_path())
            && self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-rating-ffi-") {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}
unsafe extern "C" fn closed(_: *mut std::ffi::c_void,_:*const u16,_:usize,_:*const u16,_:usize,_:*const WideName,_:usize)->u32{0}
#[test]
fn saved_wiicompiled_stores_capture_complete_trees_and_refuse_missing_nand(){
    let mut random=[0;16];getrandom::getrandom(&mut random).unwrap();
    let root=ordinary(fs::canonicalize(std::env::temp_dir()).unwrap()).join(format!("saveborne-rating-ffi-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>()));
    fs::create_dir(&root).unwrap();let fixture=Fixture(root);
    let saves=fixture.0.join("pack/riivolution/save");let nand=fixture.0.join("UserData/NAND");
    for (root,relative,bytes) in [(&saves,"RetroWFC/RMCP/rksys.dat",b"synthetic license progress".as_slice()),(&saves,"OtherMod/subfolder/extra.bin",b"other mod progress".as_slice()),(&nand,"shared2/Pulsar/RetroRewind6/RRRating.pul",b"synthetic VR progress".as_slice()),(&nand,"title/other/user.dat",b"other NAND data".as_slice()),(&nand,".hidden",b"hidden NAND data".as_slice())]{
        let path=root.join(relative);fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,bytes).unwrap();
    }
    fs::create_dir(nand.join("empty-subfolder")).unwrap();
    let profile=fixture.0.join("profile");fs::create_dir(&profile).unwrap();
    let mut config=SaveborneConfiguration::fresh().unwrap();
    config.set_path_override("dolphin:retrorewind",Some(&saves)).unwrap();
    config.set_path_override("saveborne-companion:dolphin:retrorewind:nand",Some(&nand)).unwrap();
    let recovery=config.backup_key().unwrap();let key=[b'1';64];ConfigurationStore::open(&profile).unwrap().save(&config,&key,None).unwrap();
    let request=serde_json::to_vec(&serde_json::json!({"source":{"id":"dolphin:retrorewind","name":"Retro Rewind","emulator":"WiiCompiled","kind":"DIR","path":saves,"enabled":true},"created_at":"2026-12-04T00:00:00Z","device":"Synthetic fixture"})).unwrap();
    let wide:Vec<_>=profile.to_str().unwrap().encode_utf16().collect();let mut output=vec![0u16;65536];
    let run=|output:&mut [u16]|unsafe{saveborne_profile_backup(wide.as_ptr(),wide.len(),key.as_ptr(),key.len(),request.as_ptr(),request.len(),Some(closed),std::ptr::null_mut(),output.as_mut_ptr(),output.len())};
    assert_eq!(run(&mut output),0);
    let end=output.iter().position(|v|*v==0).unwrap();
    let snapshot:crate::LocalSnapshot=serde_json::from_str(&String::from_utf16(&output[..end]).unwrap()).unwrap();
    assert_eq!(snapshot.targets.len(),2);assert_eq!(snapshot.required_groups.len(),1);
    assert_eq!(snapshot.required_groups[0].kind,"wiicompiled-stores-v1");
    let folder=profile.join("Backups/snapshots").join(&snapshot.id);
    let preview=crate::inspect_target_payloads(&folder.join("snapshot.enc"),&folder.join("snapshot.enc.sha256"),&recovery).unwrap();
    assert_eq!(preview.targets.iter().find(|t|t.id=="dolphin:retrorewind").unwrap().payload.as_ref().unwrap().files,2);
    assert_eq!(preview.targets.iter().find(|t|t.id=="saveborne-companion:dolphin:retrorewind:nand").unwrap().payload.as_ref().unwrap().files,3);
    assert_eq!(fs::read(saves.join("RetroWFC/RMCP/rksys.dat")).unwrap(),b"synthetic license progress");
    assert_eq!(fs::read(nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul")).unwrap(),b"synthetic VR progress");
    let mut smart: serde_json::Value = serde_json::from_slice(&request).unwrap();
    smart["reuse_snapshot"] = serde_json::json!(snapshot.id);
    smart["created_at"] = serde_json::json!("2026-12-10T00:00:00Z");
    let bytes = serde_json::to_vec(&smart).unwrap();
    let retry = || {
        let mut reply = vec![0u16;65536];
        let status = unsafe { saveborne_profile_backup(wide.as_ptr(), wide.len(), key.as_ptr(), key.len(),
            bytes.as_ptr(), bytes.len(), Some(closed), std::ptr::null_mut(), reply.as_mut_ptr(), reply.len()) };
        assert_eq!(status, 0);
        let end = reply.iter().position(|v| *v==0).unwrap();
        serde_json::from_str::<crate::LocalSnapshot>(&String::from_utf16(&reply[..end]).unwrap()).unwrap()
    };
    let reused = retry();
    assert_eq!(reused.id, snapshot.id);
    assert_eq!(reused.created_at, snapshot.created_at);
    assert_eq!(fs::read_dir(profile.join("Backups/snapshots")).unwrap().count(), 1);
    fs::create_dir(saves.join("new-empty-folder")).unwrap();
    let changed = retry();
    assert_ne!(changed.id, snapshot.id);
    fs::remove_dir(saves.join("new-empty-folder")).unwrap();
    let rating = nand.join("shared2/Pulsar/RetroRewind6/RRRating.pul");
    let modified = fs::metadata(&rating).unwrap().modified().unwrap();
    fs::write(&rating,b"synthetic VR changed!").unwrap();
    fs::File::options().write(true).open(&rating).unwrap().set_modified(modified).unwrap();
    let newer = retry();
    assert_ne!(newer.id, snapshot.id);
    assert_eq!(newer.targets[0].content_signature, snapshot.targets[0].content_signature);
    assert_ne!(newer.targets[1].content_signature, snapshot.targets[1].content_signature);
    assert_eq!(newer.required_groups, snapshot.required_groups);
    // Only this fixture-owned NAND is renamed, modelling an unavailable store.
    fs::rename(&nand,fixture.0.join("unavailable-nand")).unwrap();
    assert_eq!(run(&mut output),9);
    assert_eq!(fs::read_dir(profile.join("Backups/snapshots")).unwrap().count(),3);
}