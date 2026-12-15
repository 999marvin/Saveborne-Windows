use super::*;
struct Contended {inner:Platform,after_start:bool,waits:usize,hold_ms:u64,worker:Option<std::thread::JoinHandle<()>>}
impl Contended {
    fn contend(&mut self){
        let file=std::fs::OpenOptions::new().read(true).write(true).open(self.inner.profile.join("saveborne-config-v1/profile.lock")).unwrap();file.lock().unwrap();
        let hold_ms=self.hold_ms;self.worker=Some(std::thread::spawn(move||{std::thread::sleep(std::time::Duration::from_millis(hold_ms));drop(file);}));
    }
}
impl crate::RegisteredGamePlatform for Contended {
    fn start(&mut self,exe:&str,args:&[String],cwd:&str)->Result<(),()>{crate::RegisteredGamePlatform::start(&mut self.inner,exe,args,cwd)?;if self.after_start{self.contend();}Ok(())}
    fn wait_tree_exit(&mut self)->Result<i32,()>{self.waits+=1;let code=crate::RegisteredGamePlatform::wait_tree_exit(&mut self.inner)?;if !self.after_start{self.contend();}Ok(code)}
}
fn survives(after_start:bool){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let mut game=Contended{inner:platform(&f,&source),after_start,waits:0,hold_ms:60,worker:None};
    let result=crate::profile_launch::run_local(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),Some((&mut backend,&metadata())));
    if let Some(worker)=game.worker.take(){worker.join().unwrap();}
    let result=result.expect("brief profile contention must not discard a known owned-game lifecycle result");assert_eq!(game.inner.starts,1);assert_eq!(game.waits,1);assert_eq!(result.phase,GamePhase::WaitingForStableSaves);assert_eq!(result.exit_code,0);
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();assert_eq!(config.game_sessions_live().unwrap().get(&result.session_id).unwrap().phase(),GamePhase::WaitingForStableSaves);assert_eq!(std::fs::read(&source.path).unwrap(),b"progress after the owned game tree exits");
}
#[test]fn known_game_start_survives_brief_profile_write_lock(){survives(true)}
#[test]fn known_game_exit_survives_brief_profile_write_lock(){survives(false)}
#[test]
fn persistent_exit_profile_lock_holds_without_replaying_game(){
    let(f,source,mut backend)=setup();let binding=bind(&f,&source,OfflinePlayPolicy::Hold);let mut game=Contended{inner:platform(&f,&source),after_start:false,waits:0,hold_ms:400,worker:None};
    let result=crate::profile_launch::run_local(&f.root,PROFILE_KEY,&binding,&mut game,Some((&mut Resolver(source.clone()),&mut Closed,&AtomicBool::new(false))),Some((&mut backend,&metadata())));game.worker.take().unwrap().join().unwrap();assert!(matches!(result,Err(LaunchExecutionError::StateAfterStart)));assert_eq!(game.inner.starts,1);assert_eq!(game.waits,1);
    let(config,_)=ConfigurationStore::open_existing(&f.root).unwrap().load(PROFILE_KEY).unwrap().unwrap();assert!(config.game_sessions_live().unwrap().iter().any(|r|r.binding_id()==binding && r.phase()==GamePhase::Playing));
}
