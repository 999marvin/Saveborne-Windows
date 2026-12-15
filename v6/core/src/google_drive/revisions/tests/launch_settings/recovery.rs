use super::*;
struct Resolver(BackupSource);
impl crate::SessionCaptureSources for Resolver {
    fn resolve(&mut self,_:&crate::SaveborneConfiguration,_:&[String],_:&AtomicBool)->Result<Vec<BackupSource>,crate::SessionCaptureError>{Ok(vec![self.0.clone()])}
}

fn pending(phase:crate::GamePhase)->(Fixture,BackupSource,String){
    let(f,source,_)=sync::setup();let state=read(&f,&source.id);
    edit(&f.root,PROFILE_KEY,request(&f,&source.id,&state),65536).unwrap();
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
    let binding=config.launch_bindings().unwrap().into_keys().next().unwrap();let mut record=config.prepare_launch_session(&binding).unwrap();
    crate::session_sources::freeze(&mut config,&mut record,&mut Resolver(source.clone()),&mut sync::Closed,&AtomicBool::new(false)).unwrap();record.after_preplay(crate::SessionCheck::Verified).unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();record.launch_requested().unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();record.game_started().unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();
    if matches!(phase,crate::GamePhase::WaitingForStableSaves|crate::GamePhase::PendingSync){record.game_tree_exited(0).unwrap();}
    crate::profile_launch::store_record(&mut config,&record).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
    if phase==crate::GamePhase::PendingSync {
        let captured=sync::capture(&f,&source);let snapshot=serde_json::from_slice(&std::fs::read(f.root.join("Backups/snapshots").join(captured).join("record.json")).unwrap()).unwrap();
        let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();record.snapshot_ready(&snapshot).unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();
    }
    std::fs::write(f.root.join("retained-backup"),b"independent retained backup").unwrap();(f,source,record.id().into())
}
fn change(f:&Fixture,source:&BackupSource,id:&str)->Request{
    let mut next=request(f,&source.id,&read(f,&source.id));if let Request::Save{hold_sessions,arguments,..}=&mut next{*hold_sessions=vec![id.into()];*arguments=vec!["--corrected-recomp-launch".into()];}next
}
fn preserved(f:&Fixture,source:&BackupSource){assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");assert_eq!(std::fs::read(f.root.join("retained-backup")).unwrap(),b"independent retained backup");}
#[test]
fn editor_atomically_retains_interrupted_capture_and_saves_arguments(){
    let(f,source,id)=pending(crate::GamePhase::WaitingForStableSaves);let store=ConfigurationStore::open_existing(&f.root).unwrap();let(before,_)=store.load(PROFILE_KEY).unwrap().unwrap();let binding=read(&f,&source.id)["binding"]["id"].clone();
    edit(&f.root,PROFILE_KEY,change(&f,&source,&id),65536).unwrap();let(after,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(after.game_sessions_live().unwrap().get(&id).unwrap().phase(),crate::GamePhase::ReviewRequired);assert_eq!(read(&f,&source.id)["binding"]["arguments"][0],"--corrected-recomp-launch");assert_eq!(read(&f,&source.id)["binding"]["id"],binding);assert_eq!(after.backup_key_context().unwrap(),before.backup_key_context().unwrap());preserved(&f,&source);
}
#[test]
fn editor_stale_review_does_not_change_arguments_or_session(){
    let(f,source,id)=pending(crate::GamePhase::WaitingForStableSaves);let before=read(&f,&source.id);let mut next=change(&f,&source,&id);if let Request::Save{hold_sessions,..}=&mut next{hold_sessions.push("stale-session".into());}assert_eq!(edit(&f.root,PROFILE_KEY,next,65536),Err(5));assert_eq!(read(&f,&source.id),before);preserved(&f,&source);
}
#[test]
fn editor_invalid_command_cannot_commit_a_partial_hold(){
    let(f,source,id)=pending(crate::GamePhase::WaitingForStableSaves);let before=read(&f,&source.id);let mut next=change(&f,&source,&id);if let Request::Save{executable,..}=&mut next{executable.clear();}assert!(edit(&f.root,PROFILE_KEY,next,65536).is_err());assert_eq!(read(&f,&source.id),before);preserved(&f,&source);
}
#[test]
fn editor_cannot_hold_a_playing_record_to_rewrite_its_launch(){
    let(f,source,id)=pending(crate::GamePhase::Playing);let before=read(&f,&source.id);assert_eq!(edit(&f.root,PROFILE_KEY,change(&f,&source,&id),65536),Err(5));assert_eq!(read(&f,&source.id),before);preserved(&f,&source);
}
#[test]
fn editor_atomically_retains_pending_upload_and_saves_arguments(){
    let(f,source,id)=pending(crate::GamePhase::PendingSync);let store=ConfigurationStore::open_existing(&f.root).unwrap();let(before,_)=store.load(PROFILE_KEY).unwrap().unwrap();let retained=before.game_sessions_live().unwrap().get(&id).unwrap().revision().unwrap().to_owned();
    edit(&f.root,PROFILE_KEY,change(&f,&source,&id),65536).unwrap();let(after,_)=store.load(PROFILE_KEY).unwrap().unwrap();let sessions=after.game_sessions_live().unwrap();let old=sessions.get(&id).unwrap();assert_eq!(old.phase(),crate::GamePhase::ReviewRequired);assert_eq!(old.revision(),Some(retained.as_str()));assert_eq!(read(&f,&source.id)["binding"]["arguments"][0],"--corrected-recomp-launch");assert_eq!(after.frozen_session_sources(&id).unwrap().unwrap().fingerprint().unwrap(),before.frozen_session_sources(&id).unwrap().unwrap().fingerprint().unwrap());preserved(&f,&source);
}
fn record_status(f:&Fixture,source:&BackupSource,stage:u32,code:u32)->Value{
    let binding=read(f,&source.id)["binding"]["id"].as_str().unwrap().to_owned();edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:binding,stage,code},65536).unwrap();read(f,&source.id)
}
fn acknowledge(source:&BackupSource,state:&Value)->Request{Request::AcknowledgeStatus{target_id:source.id.clone(),expected_binding:state["binding"]["id"].as_str().unwrap().into(),expected_status_sequence:state["last_status"]["sequence"].as_u64().unwrap()}}
#[test]
fn acknowledge_previous_warning_retains_session_plan_key_and_backups(){
    let(f,source,id)=pending(crate::GamePhase::WaitingForStableSaves);let state=record_status(&f,&source,6,82);let store=ConfigurationStore::open_existing(&f.root).unwrap();let(before,_)=store.load(PROFILE_KEY).unwrap().unwrap();
    edit(&f.root,PROFILE_KEY,acknowledge(&source,&state),65536).unwrap();let updated=read(&f,&source.id);assert_eq!(updated["last_status"]["acknowledged"],true);assert_eq!(updated["last_status"]["code"],82);assert_eq!(updated["last_status"]["stage"],6);let(after,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(serde_json::to_value(before.launch_status_rows().unwrap()).unwrap(),serde_json::to_value(after.launch_status_rows().unwrap()).unwrap());assert_eq!(after.game_sessions_live().unwrap().get(&id).unwrap().phase(),crate::GamePhase::WaitingForStableSaves);assert_eq!(before.backup_key_context().unwrap(),after.backup_key_context().unwrap());assert_eq!(before.frozen_session_sources(&id).unwrap().unwrap().fingerprint().unwrap(),after.frozen_session_sources(&id).unwrap().unwrap().fingerprint().unwrap());preserved(&f,&source);
}
#[test]
fn acknowledge_stale_warning_cannot_dismiss_new_failure(){
    let(f,source,_)=pending(crate::GamePhase::WaitingForStableSaves);let stale=record_status(&f,&source,6,82);let current=record_status(&f,&source,6,83);assert_eq!(edit(&f.root,PROFILE_KEY,acknowledge(&source,&stale),65536),Err(5));assert_eq!(read(&f,&source.id),current);preserved(&f,&source);
}
#[test]
fn acknowledge_cannot_dismiss_running_or_success_status(){
    let(f,source,_)=pending(crate::GamePhase::WaitingForStableSaves);for stage in [2,5]{let current=record_status(&f,&source,stage,0);assert_eq!(edit(&f.root,PROFILE_KEY,acknowledge(&source,&current),65536),Err(5));assert_eq!(read(&f,&source.id),current);}preserved(&f,&source);
}
