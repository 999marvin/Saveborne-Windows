use super::*;
fn saved(f:&Fixture,id:&str)->crate::GameSessionRecord{ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap().0.game_sessions_live().unwrap().get(id).unwrap().clone()}
fn seed(f:&Fixture,source:&BackupSource,binding:&str,phase:GamePhase)->String{
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();let mut record=config.prepare_launch_session(binding).unwrap();crate::session_sources::freeze(&mut config,&mut record,&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false)).unwrap();record.after_preplay(crate::SessionCheck::Verified).unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();
    if matches!(phase,GamePhase::Launching|GamePhase::Playing|GamePhase::WaitingForStableSaves){record.launch_requested().unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();}
    if matches!(phase,GamePhase::Playing|GamePhase::WaitingForStableSaves){record.game_started().unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();}
    if phase==GamePhase::WaitingForStableSaves{record.game_tree_exited(0).unwrap();crate::profile_launch::store_record(&mut config,&record).unwrap();}
    store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();record.id().into()
}
fn resumes(phase:GamePhase){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let old=seed(&f,&source,&binding,phase);let mut game=platform(&f,&source);let result=play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone())).unwrap();assert_eq!(game.starts,1);assert_ne!(result.session_id,old);assert_eq!(saved(&f,&old).phase(),GamePhase::ReviewRequired);assert_eq!(saved(&f,&result.session_id).phase(),GamePhase::WaitingForStableSaves);
}
#[test]fn stopped_launch_ready_record_does_not_block_next_owned_launch(){resumes(GamePhase::LaunchReady)}
#[test]fn stopped_launching_record_is_retained_before_next_owned_launch(){resumes(GamePhase::Launching)}
#[test]fn stopped_playing_record_is_retained_before_next_owned_launch(){resumes(GamePhase::Playing)}
#[test]fn stopped_capture_record_is_retained_before_next_owned_launch(){resumes(GamePhase::WaitingForStableSaves)}
#[test]
fn interrupted_session_with_running_writer_is_never_reclassified_or_spawned(){
    struct Running;impl crate::OperationProcessGuard for Running{fn ensure_closed(&mut self,_:&BackupSource)->Result<(),crate::ProcessBlock>{Err(crate::ProcessBlock::Running{pid:42})}}
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let old=seed(&f,&source,&binding,GamePhase::Playing);let mut game=platform(&f,&source);let posts=backend.drive.http.posts;let result=crate::profile_launch::run_local(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Running,&AtomicBool::new(false))),Some((&mut backend,&metadata())));assert!(matches!(result,Err(LaunchExecutionError::ObservationFailed)));assert_eq!(saved(&f,&old).phase(),GamePhase::Playing);assert_eq!(game.starts,0);assert_eq!(backend.drive.http.posts,posts);
}
#[test]
fn interrupted_playing_with_changed_source_policy_is_not_silently_discarded(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let old=seed(&f,&source,&binding,GamePhase::Playing);let store=ConfigurationStore::open_existing(&f.root).unwrap();let(mut config,revision)=store.load(PROFILE_KEY).unwrap().unwrap();config.set_enabled("custom:changed-policy",true).unwrap();store.save(&config,PROFILE_KEY,Some(&revision)).unwrap();let mut game=platform(&f,&source);let result=play(&f,&source,&binding,&mut backend,&mut game,&mut Resolver(source.clone()));assert!(result.is_err());assert_eq!(saved(&f,&old).phase(),GamePhase::Playing);assert_eq!(game.starts,0);
}
