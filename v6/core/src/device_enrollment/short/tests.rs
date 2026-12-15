use super::*;
use std::{fs,path::PathBuf,sync::Arc,thread};
const FIRST:&[u8]=&[b'2';64];const SECOND:&[u8]=&[b'4';64];
struct Fixture(PathBuf);
impl Fixture{
    fn new()->Self{let root=std::env::temp_dir().join(format!("saveborne-short-{}",URL_SAFE_NO_PAD.encode(random::<16>().unwrap())));fs::create_dir(&root).unwrap();for name in ["first","second"]{fs::create_dir(root.join(name)).unwrap();}let f=Self(root);f.store("first").save(&SaveborneConfiguration::fresh().unwrap(),FIRST,None).unwrap();f}
    fn store(&self,name:&str)->ConfigurationStore{ConfigurationStore::open(&self.0.join(name)).unwrap()}
    fn host(&self)->(Zeroizing<String>,Endpoint,SocketAddrV4,Arc<AtomicBool>,thread::JoinHandle<Result<DeviceEnrollmentResult,DeviceEnrollmentError>>){
        let host=ShortDeviceEnrollmentHost::bind_port(Ipv4Addr::LOCALHOST,"Synthetic desktop".into(),true,0).unwrap();let endpoint=host.endpoint;let SocketAddr::V4(discovery)=host.discovery.local_addr().unwrap()else{panic!("fixture address")};let code=host.code();let cancel=Arc::new(AtomicBool::new(false));let cancelled=cancel.clone();let parent=self.0.join("first");let worker=thread::spawn(move||host.share(&parent,FIRST,&cancelled));(code,endpoint,discovery,cancel,worker)
    }
}
impl Drop for Fixture{fn drop(&mut self){let resolved=fs::canonicalize(&self.0).unwrap();assert_eq!(resolved.parent().unwrap(),fs::canonicalize(std::env::temp_dir()).unwrap());assert!(resolved.file_name().unwrap().to_string_lossy().starts_with("saveborne-short-"));fs::remove_dir_all(resolved).unwrap();}}
#[test]
fn short_pairing_discovers_and_enrolls_without_changing_source(){
    let f=Fixture::new();let(original,revision)=f.store("first").load(FIRST).unwrap().unwrap();let(code,endpoint,discovery,cancel,worker)=f.host();assert_eq!(code.len(),7);let endpoints=discover(&[Ipv4Addr::LOCALHOST],discovery,&cancel).unwrap();assert_eq!(endpoints,vec![endpoint]);
    let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Handheld",endpoints[0],&cancel).unwrap();let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.profile_created && result.confirmed_to_host);assert!(worker.join().unwrap().unwrap().confirmed_to_host);
    let(other,_)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(original.backup_key().unwrap().as_slice(),other.backup_key().unwrap().as_slice());assert_ne!(original.cloud_device_identity().unwrap(),other.cloud_device_identity().unwrap());assert!(!other.recovery_key_export_recorded().unwrap());assert_eq!(revision,f.store("first").load(FIRST).unwrap().unwrap().1);
    assert!(matches!(PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Again",endpoint,&cancel),Err(DeviceEnrollmentError::Network)));
}
#[test]
fn short_pairing_wrong_code_proves_nothing_and_valid_code_still_works(){
    let f=Fixture::new();let(code,endpoint,_,cancel,worker)=f.host();let good=numeric_code(&code).unwrap();let wrong=if good.as_str()=="000000"{"000001"}else{"000000"};assert!(PendingDeviceEnrollment::receive_endpoint(wrong,"Wrong",endpoint,&cancel).is_err());assert!(f.store("second").load(SECOND).unwrap().is_none());
    let pending=PendingDeviceEnrollment::receive_endpoint(&good,"Correct",endpoint,&cancel).unwrap();assert!(pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap().profile_created);assert!(worker.join().unwrap().is_ok());
}
#[test]
fn short_pairing_five_guesses_close_code_without_grant(){
    let f=Fixture::new();let(code,endpoint,_,cancel,worker)=f.host();let wrong=if numeric_code(&code).unwrap().as_str()=="000000"{"000001"}else{"000000"};for _ in 0..MAX_ATTEMPTS{assert!(PendingDeviceEnrollment::receive_endpoint(wrong,"Wrong",endpoint,&cancel).is_err());}assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::AttemptsExhausted)));assert!(f.store("second").load(SECOND).unwrap().is_none());
}
#[test]
fn short_pairing_existing_profile_is_never_replaced(){
    let f=Fixture::new();let original=SaveborneConfiguration::fresh().unwrap();let revision=f.store("second").save(&original,SECOND,None).unwrap();let(code,endpoint,_,cancel,worker)=f.host();let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Handheld",endpoint,&cancel).unwrap();assert!(matches!(pending.commit(&f.0.join("second"),SECOND,&cancel),Err(DeviceEnrollmentError::Configuration(ConfigurationError::Changed))));assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));assert_eq!(f.store("second").load(SECOND).unwrap().unwrap().1,revision);
}
#[test]
fn short_pairing_cancel_expire_and_cancel_after_auth_keep_destination_empty(){
    let f=Fixture::new();let(_,_,_,cancel,worker)=f.host();cancel.store(true,Ordering::Release);assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::Cancelled)));
    let mut host=ShortDeviceEnrollmentHost::bind_port(Ipv4Addr::LOCALHOST,"Host".into(),true,0).unwrap();host.deadline=Instant::now()-Duration::from_secs(1);assert!(matches!(host.share(&f.0.join("first"),FIRST,&AtomicBool::new(false)),Err(DeviceEnrollmentError::Expired)));
    let(code,endpoint,_,cancel,worker)=f.host();let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Handheld",endpoint,&cancel).unwrap();cancel.store(true,Ordering::Release);assert!(matches!(pending.commit(&f.0.join("second"),SECOND,&cancel),Err(DeviceEnrollmentError::Cancelled)));assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));assert!(f.store("second").load(SECOND).unwrap().is_none());
}
#[test]
fn short_pairing_lost_receipt_keeps_successful_profile(){
    let f=Fixture::new();let(code,endpoint,_,cancel,worker)=f.host();let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Handheld",endpoint,&cancel).unwrap();pending.stream.shutdown(std::net::Shutdown::Both).unwrap();let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.profile_created && !result.confirmed_to_host);assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));assert!(f.store("second").load(SECOND).unwrap().is_some());
}
#[test]
fn short_pairing_discovery_rejects_replayed_malformed_and_public_advertisements(){
    let nonce=[7;16];let mut packet=RESPONSE.to_vec();packet.extend(nonce);packet.extend(1234u16.to_be_bytes());packet.extend([9;16]);let source=SocketAddrV4::new(Ipv4Addr::LOCALHOST,4000);assert!(decode_response(&packet,source.into(),&nonce).is_some());assert!(decode_response(&packet,source.into(),&[8;16]).is_none());assert!(decode_response(&packet[..packet.len()-1],source.into(),&nonce).is_none());assert!(decode_response(&packet,SocketAddrV4::new(Ipv4Addr::new(8,8,8,8),4000).into(),&nonce).is_none());packet[RESPONSE.len()+16..RESPONSE.len()+18].fill(0);assert!(decode_response(&packet,source.into(),&nonce).is_none());
    let cancel=AtomicBool::new(true);assert!(matches!(discover(&[Ipv4Addr::LOCALHOST],source,&cancel),Err(DeviceEnrollmentError::Cancelled)));
}
#[test]
fn short_pairing_transcript_roles_and_session_are_bound(){
    let password=Password::new(b"123456");let(a,am)=Spake2::<Ed25519Group>::start_a(&password,&Identity::new(CLIENT),&Identity::new(HOST));let(b,bm)=Spake2::<Ed25519Group>::start_b(&password,&Identity::new(CLIENT),&Identity::new(HOST));let raw_a=a.finish(&bm).unwrap();let raw_b=b.finish(&am).unwrap();let key_a=session_key(raw_a.clone(),&[1;16],&[2;32],&bm,&am);let key_b=session_key(raw_b,&[1;16],&[2;32],&bm,&am);assert_eq!(*key_a,*key_b);let changed=session_key(raw_a,&[3;16],&[2;32],&bm,&am);assert_ne!(*key_a,*changed);let packet=seal(&key_a,&[4;32],b"grant",b"synthetic recovery identity").unwrap();assert!(open(&key_b,&[4;32],b"hello",&packet).is_err());assert!(open(&changed,&[4;32],b"grant",&packet).is_err());
    let (a,am)=Spake2::<Ed25519Group>::start_a(&password,&Identity::new(CLIENT),&Identity::new(HOST));let (other,other_message)=Spake2::<Ed25519Group>::start_a(&password,&Identity::new(CLIENT),&Identity::new(HOST));assert!(a.finish(&other_message).is_err());assert!(other.finish(&am).is_err());
}
#[test]
fn short_pairing_inputs_consent_and_addresses_are_checked_before_discovery(){
    for bad in ["12345","1234567","123 45","12 3456","abc def","１２３４５６"]{assert!(numeric_code(bad).is_err());}assert_eq!(numeric_code("001 234").unwrap().as_str(),"001234");for _ in 0..64{assert!(numeric_code(&fresh_code().unwrap()).is_ok());}
    assert!(matches!(ShortDeviceEnrollmentHost::bind(Ipv4Addr::LOCALHOST,"Host".into(),false),Err(DeviceEnrollmentError::ConsentRequired)));assert!(matches!(ShortDeviceEnrollmentHost::bind(Ipv4Addr::UNSPECIFIED,"Host".into(),true),Err(DeviceEnrollmentError::InvalidAddress)));assert!(matches!(PendingDeviceEnrollment::receive_short("123456","Handheld",&[Ipv4Addr::LOCALHOST],false,&AtomicBool::new(false)),Err(DeviceEnrollmentError::ConsentRequired)));assert!(matches!(PendingDeviceEnrollment::receive_short("123456","Handheld",&[],true,&AtomicBool::new(false)),Err(DeviceEnrollmentError::InvalidAddress)));
}

#[test]
fn short_pairing_opt_in_updates_only_artwork_on_existing_same_vault(){
    let f=Fixture::new();let(mut source,revision)=f.store("first").load(FIRST).unwrap().unwrap();let artwork="0123456789abcdef0123456789abcdef";source.set_artwork_api_key(artwork).unwrap();let revision=f.store("first").save(&source,FIRST,Some(&revision)).unwrap();let mut original=SaveborneConfiguration::fresh_with_recovery_key(Some(&source.backup_key().unwrap())).unwrap();original.set_enabled("custom:kept",false).unwrap();f.store("second").save(&original,SECOND,None).unwrap();
    let host=ShortDeviceEnrollmentHost::bind_port(Ipv4Addr::LOCALHOST,"Desktop".into(),true,0).unwrap();let endpoint=host.endpoint;let code=host.code();let path=f.0.join("first");let worker=thread::spawn(move||host.share_with_artwork(&path,FIRST,&AtomicBool::new(false),true));let cancel=AtomicBool::new(false);
    let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Handheld",endpoint,&cancel).unwrap().artwork_only();let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.artwork_copied && !result.profile_created && result.confirmed_to_host);assert!(worker.join().unwrap().unwrap().artwork_copied);let(after,_)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(after.artwork_api_key(),Some(artwork));assert_eq!(after.enabled("custom:kept"),Some(false));assert_eq!(after.cloud_device_identity().unwrap(),original.cloud_device_identity().unwrap());assert_eq!(f.store("first").load(FIRST).unwrap().unwrap().1,revision);
}

#[test]
fn verify_existing_profiles_remembers_both_peers_without_replacing_settings() {
    let f=Fixture::new();
    let source=f.store("first").load(FIRST).unwrap().unwrap().0;
    let mut other=SaveborneConfiguration::fresh_with_recovery_key(Some(&source.backup_key().unwrap())).unwrap();
    other.set_enabled("custom:kept",false).unwrap();
    f.store("second").save(&other,SECOND,None).unwrap();
    for _ in 0..2 {
        let(code,endpoint,_,cancel,worker)=f.host();
        let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Ally",endpoint,&cancel).unwrap().verify_only();
        let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();
        assert!(result.verified_existing && result.confirmed_to_host && !result.profile_created && !result.artwork_copied);
        assert!(worker.join().unwrap().unwrap().verified_existing);
        let after=f.store("second").load(SECOND).unwrap().unwrap().0;
        assert_eq!(after.cloud_device_identity().unwrap(),other.cloud_device_identity().unwrap());
        assert_eq!(after.enabled("custom:kept"),Some(false));
        assert_eq!(after.last_paired_device(),Some("Synthetic desktop"));
        assert_eq!(f.store("first").load(FIRST).unwrap().unwrap().0.last_paired_device(),Some("Ally"));
    }
}
#[test]
fn verify_refuses_missing_and_unrelated_profiles() {
    let f=Fixture::new();
    for existing in [false,true] {
        let revision=if existing {Some(f.store("second").save(&SaveborneConfiguration::fresh().unwrap(),SECOND,None).unwrap())}else{None};
        let(code,endpoint,_,cancel,worker)=f.host();
        let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Ally",endpoint,&cancel).unwrap().verify_only();
        let result=pending.commit(&f.0.join("second"),SECOND,&cancel);
        if existing {assert!(matches!(result,Err(DeviceEnrollmentError::VaultMismatch)));}else{assert!(result.is_err());}
        let host=worker.join().unwrap();
        if existing {assert!(matches!(host,Err(DeviceEnrollmentError::VaultMismatch)));}else{assert!(host.is_err());}
        assert_eq!(f.store("second").load(SECOND).unwrap().map(|x|x.1),revision);
        assert!(f.store("first").load(FIRST).unwrap().unwrap().0.last_paired_device().is_none());
    }
}

#[test]
fn pairing_compares_selected_drive_accounts_and_folders_without_changing_routes() {
    for (first,second,expected_host,expected_join) in [
        (None,None,"both_missing","both_missing"),
        (Some(("a","f")),None,"peer_missing","local_missing"),
        (None,Some(("a","f")),"local_missing","peer_missing"),
        (Some(("a","f")),Some(("a","f")),"same","same"),
        (Some(("a","f")),Some(("a","g")),"different","different"),
        (Some(("a","f")),Some(("b","f")),"different","different"),
    ] {
        let f=Fixture::new();
        let (mut host,revision)=f.store("first").load(FIRST).unwrap().unwrap();
        let mut join=SaveborneConfiguration::fresh_with_recovery_key(Some(&host.backup_key().unwrap())).unwrap();
        for (config,selection) in [(&mut host,first),(&mut join,second)] {
            if let Some((account,folder))=selection {
                let route=config.create_cloud_route("google-drive".into(),account.into(),folder.into()).unwrap();
                config.select_cloud_route(route.id()).unwrap();
            }
        }
        f.store("first").save(&host,FIRST,Some(&revision)).unwrap();
        f.store("second").save(&join,SECOND,None).unwrap();
        let(code,endpoint,_,cancel,worker)=f.host();
        let pending=PendingDeviceEnrollment::receive_endpoint(&numeric_code(&code).unwrap(),"Ally",endpoint,&cancel).unwrap().verify_only();
        let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();
        assert_eq!(result.drive_check,expected_join);
        assert_eq!(worker.join().unwrap().unwrap().drive_check,expected_host);
        for (name,key,original) in [("first",FIRST,host),("second",SECOND,join)] {
            let after=f.store(name).load(key).unwrap().unwrap().0;
            assert!(after.selected_cloud_route().unwrap()==original.selected_cloud_route().unwrap());
        }
    }
}
