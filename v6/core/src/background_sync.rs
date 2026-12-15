//! Background policy and retained-upload eligibility. No spawning or networking.
use crate::{ConfigurationError,GamePhase,SaveborneConfiguration,SyncDestination};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use std::collections::BTreeMap;
#[derive(Clone,Deserialize,Serialize,PartialEq,Eq)]
#[serde(default,deny_unknown_fields)]
pub(crate) struct BackgroundPolicy{pub enabled:bool,pub notifications:bool,pub allow_metered:bool}
impl Default for BackgroundPolicy{fn default()->Self{Self{enabled:false,notifications:true,allow_metered:false}}}
pub(crate) fn view(config:&SaveborneConfiguration,sequence:u64)->Result<Value,ConfigurationError>{
    view_page(config,sequence,0)
}
pub(crate) fn view_page(config:&SaveborneConfiguration,sequence:u64,offset:usize)->Result<Value,ConfigurationError>{
    let mut targets=BTreeMap::new();
    let mut login_count=0usize;
    let statuses=crate::launch_settings::status_rows(config)?;
    let context=config.backup_key_context()?;
    for record in config.game_sessions_live()?.iter(){
        if record.revision().is_none() || record.target_ids().len()!=1{continue;}
        // Login holds are recoverable but cannot run until the account reconnects.
        // Never put them into the agent's retry list or infer them from an error code.
        let login_hold = record.phase()==GamePhase::ReviewRequired
            && config.login_hold_id(&record.target_ids()[0])==Some(record.id());
        if !login_hold && !matches!(record.phase(),GamePhase::PendingSync|GamePhase::Syncing){continue;}
        let Some(SyncDestination::Cloud{route_id})=record.destination()else{continue;};
        let Some(route)=config.cloud_route(route_id)?else{continue;};
        if route.provider()!="google-drive" || route.key_context()!=context{continue;}
        let Some(binding)=config.launch_binding(record.binding_id())?else{continue;};
        if !binding.enabled() || binding.verify_session_identity(record).is_err(){continue;}
        let target=&record.target_ids()[0];if config.target_publication_enabled(target){
            if login_hold { login_count+=1; continue; }
            let last=statuses.get(record.binding_id()).filter(|row|!row.acknowledged)
                .map(|row|(row.sequence,row.stage,row.code)).unwrap_or_default();
            let entry=targets.entry(target.clone()).or_default();
            if last>*entry{*entry=last;}
        }
    }
    let mut page=queue_page(config.background_policy()?,sequence,&targets,offset)?;
    page["login_count"]=json!(login_count);
    Ok(page)
}
fn queue_page(policy:BackgroundPolicy,sequence:u64,targets:&BTreeMap<String,(u64,u32,u32)>,offset:usize)->Result<Value,ConfigurationError>{
    if offset>targets.len(){return Err(ConfigurationError::Changed);}
    // Keep ordinary queues in one profile read, bounding even escaped IDs
    // below the native 65536 UTF-16 unit output capacity.
    let mut remaining=56000usize;
    let mut ids=Vec::new();
    let mut states=Vec::new();
    for (id,&(_,stage,code)) in targets.iter().skip(offset){
        let cost=serde_json::to_string(id).map_err(|_|ConfigurationError::InvalidConfiguration)?.len();
        if cost>remaining{break;}
        remaining-=cost;
        ids.push(id);
        states.push(json!({"stage":stage,"code":code}));
    }
    Ok(json!({"policy":policy,"expected_sequence":sequence,"queue_revision":sequence.to_string(),
        "queued_count":targets.len(),"queued_targets":ids,"queued_status":states}))
}
#[cfg(test)]
mod tests{
    use super::*;use crate::{ConfigurationStore,launch_settings::{self,Request}};use std::fs;
    #[test]
    fn upload_queue_pages_cover_all_sessions_with_bounded_aligned_status(){
        let targets:BTreeMap<_,_>=(0..128u32).map(|i|(format!("{i:03}{}", "\"\\".repeat(510)),(1,7,i))).collect();
        let mut offset=0;
        while offset<targets.len(){
            let page=queue_page(BackgroundPolicy::default(),42,&targets,offset).unwrap();
            assert!(crate::native_json::utf16_result(&page,65536).is_ok());
            assert_eq!(page["queued_count"],128);
            assert_eq!(page["queue_revision"],"42");
            let ids=page["queued_targets"].as_array().unwrap();
            assert!(!ids.is_empty());
            assert_eq!(ids.len(),page["queued_status"].as_array().unwrap().len());
            for (i,id) in ids.iter().enumerate(){
                assert_eq!(id.as_str(),targets.keys().nth(offset+i).map(String::as_str));
                assert_eq!(page["queued_status"][i],json!({"stage":7,"code":offset+i}));
            }
            offset+=ids.len();
        }
        assert_eq!(offset,128);
        assert!(matches!(queue_page(BackgroundPolicy::default(),43,&targets,129),Err(ConfigurationError::Changed)));
        let request:Request=serde_json::from_str(r#"{"action":"background_read"}"#).unwrap();
        assert!(matches!(request,Request::BackgroundRead{offset:0}));
    }
    const KEY:[u8;64]=[b'2';64];
    struct Fixture{root:std::path::PathBuf}
    impl Fixture{
        fn new()->Self{
            let mut random=[0u8;16];getrandom::getrandom(&mut random).unwrap();
            let root=std::env::temp_dir().join(format!("saveborne-background-queue-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>()));fs::create_dir(&root).unwrap();
            ConfigurationStore::open(&root).unwrap().save(&SaveborneConfiguration::fresh().unwrap(),&KEY,None).unwrap();Self{root}
        }
        fn store(&self)->ConfigurationStore{ConfigurationStore::open_existing(&self.root).unwrap()}
    }
    impl Drop for Fixture{
        fn drop(&mut self){assert!(self.root.file_name().unwrap().to_string_lossy().starts_with("saveborne-background-queue-"));assert_eq!(fs::canonicalize(&self.root).unwrap().parent().unwrap(),fs::canonicalize(std::env::temp_dir()).unwrap());fs::remove_dir_all(&self.root).unwrap();}
    }
    #[test]
    fn background_policy_save_preserves_unrelated_commits_and_noop_revisions(){
        let f=Fixture::new();let store=f.store();let(original,displayed)=store.load(&KEY).unwrap().unwrap();let baseline=original.background_policy().unwrap();let key_context=original.backup_key_context().unwrap();
        let(mut current,_)=store.load(&KEY).unwrap().unwrap();current.set_enabled("fixture:other-game",true).unwrap();let source_policy=current.source_policy_fingerprint().unwrap();store.save(&current,&KEY,Some(&displayed)).unwrap();
        let wanted=BackgroundPolicy{enabled:true,notifications:false,allow_metered:false};
        launch_settings::edit(&f.root,&KEY,Request::BackgroundSave{expected_sequence:displayed.sequence,expected_policy:Some(baseline),policy:wanted.clone()},65536).unwrap();
        let(after,saved)=store.load(&KEY).unwrap().unwrap();assert!(after.background_policy().unwrap()==wanted);assert_eq!(after.enabled("fixture:other-game"),Some(true));assert_eq!(after.source_policy_fingerprint().unwrap(),source_policy);assert_eq!(after.backup_key_context().unwrap(),key_context);
        let mut unrelated=after;unrelated.set_enabled("fixture:second-game",true).unwrap();let latest=store.save(&unrelated,&KEY,Some(&saved)).unwrap();
        launch_settings::edit(&f.root,&KEY,Request::BackgroundSave{expected_sequence:saved.sequence,expected_policy:Some(wanted.clone()),policy:wanted},65536).unwrap();
        let(after,revision)=store.load(&KEY).unwrap().unwrap();assert_eq!(revision,latest);assert_eq!(after.enabled("fixture:second-game"),Some(true));
    }
    #[test]
    fn background_policy_save_holds_competing_edits_to_each_preference(){
        for field in 0..3{
            let f=Fixture::new();let store=f.store();let(original,displayed)=store.load(&KEY).unwrap().unwrap();let baseline=original.background_policy().unwrap();
            let(mut current,_)=store.load(&KEY).unwrap().unwrap();let mut competing=baseline.clone();match field{0=>competing.enabled=!competing.enabled,1=>competing.notifications=!competing.notifications,_=>competing.allow_metered=!competing.allow_metered}
            current.set_background_policy(&competing).unwrap();let latest=store.save(&current,&KEY,Some(&displayed)).unwrap();
            assert_eq!(launch_settings::edit(&f.root,&KEY,Request::BackgroundSave{expected_sequence:displayed.sequence,expected_policy:Some(baseline),policy:BackgroundPolicy{enabled:true,notifications:false,allow_metered:false}},65536).unwrap_err(),5);
            let(after,revision)=store.load(&KEY).unwrap().unwrap();assert_eq!(revision,latest);assert!(after.background_policy().unwrap()==competing);
        }
    }
    #[test]
    fn background_policy_save_keeps_legacy_sequence_and_buffer_contracts(){
        let f=Fixture::new();let store=f.store();let(original,displayed)=store.load(&KEY).unwrap().unwrap();let baseline=original.background_policy().unwrap();
        let mut current=original;current.set_enabled("fixture:other-game",true).unwrap();let latest=store.save(&current,&KEY,Some(&displayed)).unwrap();let wanted=BackgroundPolicy{enabled:true,notifications:false,allow_metered:false};
        let legacy=|sequence|serde_json::from_value::<Request>(json!({"action":"background_save","expected_sequence":sequence,"policy":wanted})).unwrap();
        assert_eq!(launch_settings::edit(&f.root,&KEY,legacy(displayed.sequence),65536).unwrap_err(),5);
        for sequence in [0,latest.sequence+1]{assert_eq!(launch_settings::edit(&f.root,&KEY,Request::BackgroundSave{expected_sequence:sequence,expected_policy:Some(baseline.clone()),policy:wanted.clone()},65536).unwrap_err(),5);}
        assert_eq!(launch_settings::edit(&f.root,&KEY,Request::BackgroundSave{expected_sequence:displayed.sequence,expected_policy:Some(baseline),policy:wanted.clone()},2).unwrap_err(),2);assert_eq!(store.load(&KEY).unwrap().unwrap().1,latest);
        assert!(serde_json::from_value::<Request>(json!({"action":"background_save","expected_sequence":latest.sequence,"expected_policy":{"unrecognized":true},"policy":wanted})).is_err());
        launch_settings::edit(&f.root,&KEY,legacy(latest.sequence),65536).unwrap();assert!(store.load(&KEY).unwrap().unwrap().0.background_policy().unwrap()==wanted);
    }
    #[test]fn background_policy_is_opt_in_cas_checked_and_does_not_change_save_policy(){
        let mut random=[0u8;16];getrandom::getrandom(&mut random).unwrap();let root=std::env::temp_dir().join(format!("saveborne-background-policy-{}",random.iter().map(|b|format!("{b:02x}")).collect::<String>()));fs::create_dir(&root).unwrap();let key=&[b'2';64];let store=ConfigurationStore::open(&root).unwrap();let config=SaveborneConfiguration::fresh().unwrap();store.save(&config,key,None).unwrap();let(config,revision)=store.load(key).unwrap().unwrap();let digest=config.source_policy_fingerprint().unwrap();assert!(!config.background_policy().unwrap().enabled);
        let policy=BackgroundPolicy{enabled:true,notifications:false,allow_metered:false};assert_eq!(launch_settings::edit(&root,key,Request::BackgroundSave{expected_policy:None,expected_sequence:revision.sequence+1,policy:policy.clone()},65536).unwrap_err(),5);assert_eq!(launch_settings::edit(&root,key,Request::BackgroundSave{expected_policy:None,expected_sequence:revision.sequence,policy:policy.clone()},2).unwrap_err(),2);assert_eq!(store.load(key).unwrap().unwrap().1.sequence,revision.sequence);
        launch_settings::edit(&root,key,Request::BackgroundSave{expected_policy:None,expected_sequence:revision.sequence,policy:policy.clone()},65536).unwrap();let(after,next)=store.load(key).unwrap().unwrap();assert!(after.background_policy().unwrap()==policy);assert_eq!(after.source_policy_fingerprint().unwrap(),digest);assert_eq!(after.backup_key_context().unwrap(),config.backup_key_context().unwrap());launch_settings::edit(&root,key,Request::BackgroundSave{expected_policy:None,expected_sequence:next.sequence,policy},65536).unwrap();assert_eq!(store.load(key).unwrap().unwrap().1.sequence,next.sequence);
        assert_eq!(fs::canonicalize(&root).unwrap().parent().unwrap(),fs::canonicalize(std::env::temp_dir()).unwrap());assert!(root.file_name().unwrap().to_string_lossy().starts_with("saveborne-background-policy-"));fs::remove_dir_all(root).unwrap();
    }
}
