use super::*;
use std::{fs,path::PathBuf,sync::Arc,thread};
const FIRST:&[u8]=&[b'2';64];const SECOND:&[u8]=&[b'4';64];
struct Fixture(PathBuf);
impl Fixture {
    fn new()->Self{let nonce=random::<16>().unwrap();let suffix:String=nonce.iter().map(|b|format!("{b:02x}")).collect();let root=std::env::temp_dir().join(format!("saveborne-code-{suffix}"));fs::create_dir(&root).unwrap();for name in ["first","second"]{fs::create_dir(root.join(name)).unwrap();}let f=Self(root);f.store("first").save(&SaveborneConfiguration::fresh().unwrap(),FIRST,None).unwrap();f}
    fn store(&self,name:&str)->ConfigurationStore{ConfigurationStore::open(&self.0.join(name)).unwrap()}
    fn host(&self)->(Zeroizing<String>,Arc<AtomicBool>,thread::JoinHandle<Result<DeviceEnrollmentResult,DeviceEnrollmentError>>){
        self.host_artwork(false)
    }
    fn host_artwork(&self,include:bool)->(Zeroizing<String>,Arc<AtomicBool>,thread::JoinHandle<Result<DeviceEnrollmentResult,DeviceEnrollmentError>>){
        let host=DeviceEnrollmentHost::bind(Ipv4Addr::LOCALHOST,"Desktop fixture".into(),true).unwrap();let code=host.code();let cancel=Arc::new(AtomicBool::new(false));let cancelled=cancel.clone();let parent=self.0.join("first");let handle=thread::spawn(move||host.share_with_artwork(&parent,FIRST,&cancelled,include));(code,cancel,handle)
    }
}
impl Drop for Fixture{fn drop(&mut self){assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-code-"));assert_eq!(fs::canonicalize(&self.0).unwrap().parent().unwrap(),fs::canonicalize(std::env::temp_dir()).unwrap());fs::remove_dir_all(&self.0).unwrap();}}
#[test]
fn code_enrollment_roundtrip_retains_source_and_creates_independent_profile(){
    let f=Fixture::new();let (original,revision)=f.store("first").load(FIRST).unwrap().unwrap();let(code,cancel,host)=f.host();
    let pending=PendingDeviceEnrollment::receive(&code,"Handheld fixture",true,&cancel).unwrap();
    let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.profile_created && result.confirmed_to_host);assert_eq!(result.device,"Desktop fixture");
    let accepted=host.join().unwrap().unwrap();assert_eq!(accepted.device,"Handheld fixture");assert!(accepted.confirmed_to_host);
    let(other,_)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(original.backup_key().unwrap().as_slice(),other.backup_key().unwrap().as_slice());
    assert_ne!(original.cloud_device_identity().unwrap(),other.cloud_device_identity().unwrap());assert!(!other.recovery_key_export_recorded().unwrap());
    assert!(f.store("second").load(FIRST).is_err());assert_eq!(revision,f.store("first").load(FIRST).unwrap().unwrap().1);
    assert!(matches!(PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel),Err(DeviceEnrollmentError::Network)));
}
#[test]
fn code_enrollment_refuses_existing_profile_and_never_acknowledges_overwrite(){
    let f=Fixture::new();let original=SaveborneConfiguration::fresh().unwrap();let revision=f.store("second").save(&original,SECOND,None).unwrap();let(code,cancel,host)=f.host();
    let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap();
    assert!(matches!(pending.commit(&f.0.join("second"),SECOND,&cancel),Err(DeviceEnrollmentError::Configuration(ConfigurationError::Changed))));
    assert!(matches!(host.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));
    let(config,after)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(after,revision);assert_eq!(config.backup_key().unwrap().as_slice(),original.backup_key().unwrap().as_slice());
}
#[test]
fn code_enrollment_wrong_secret_and_oversized_frames_do_not_burn_valid_invitation(){
    let f=Fixture::new();let(code,cancel,host)=f.host();let mut wrong=Invitation::parse(&code).unwrap();wrong.secret[0]^=1;
    assert!(PendingDeviceEnrollment::receive(&wrong.code(),"Wrong holder",true,&cancel).is_err());
    let address=Invitation::parse(&code).unwrap().address;let mut malformed=TcpStream::connect(address).unwrap();configure(&malformed).unwrap();let _=receive(&mut malformed,&cancel,Instant::now()+ATTEMPT_TIME).unwrap();malformed.write_all(&u32::MAX.to_be_bytes()).unwrap();drop(malformed);
    let pending=PendingDeviceEnrollment::receive(&code,"Valid holder",true,&cancel).unwrap();assert!(pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap().profile_created);assert!(host.join().unwrap().is_ok());
}
#[test]
fn code_enrollment_global_attempt_limit_stops_listener_without_key_disclosure(){
    let f=Fixture::new();let(code,cancel,host)=f.host();let mut wrong=Invitation::parse(&code).unwrap();wrong.secret[31]^=1;
    for _ in 0..MAX_ATTEMPTS {assert!(PendingDeviceEnrollment::receive(&wrong.code(),"Wrong holder",true,&cancel).is_err());}
    assert!(matches!(host.join().unwrap(),Err(DeviceEnrollmentError::AttemptsExhausted)));assert!(f.store("second").load(SECOND).unwrap().is_none());
}
#[test]
fn code_enrollment_cancel_and_expiry_close_idle_and_partial_connections(){
    let f=Fixture::new();let(_,cancel,host)=f.host();cancel.store(true,Ordering::Release);assert!(matches!(host.join().unwrap(),Err(DeviceEnrollmentError::Cancelled)));
    let mut host=DeviceEnrollmentHost::bind(Ipv4Addr::LOCALHOST,"Host".into(),true).unwrap();host.deadline=Instant::now()+Duration::from_millis(180);let address=host.invite.address;let path=f.0.join("first");let worker=thread::spawn(move||host.share(&path,FIRST,&AtomicBool::new(false)));let mut client=TcpStream::connect(address).unwrap();configure(&client).unwrap();let _=receive(&mut client,&AtomicBool::new(false),Instant::now()+ATTEMPT_TIME).unwrap();client.write_all(&[0,0]).unwrap();assert!(matches!(worker.join().unwrap(),Err(DeviceEnrollmentError::Expired)));
}
#[test]
fn code_enrollment_payload_is_bound_to_session_direction_and_integrity(){
    let secret=random::<32>().unwrap();let challenge=random::<32>().unwrap();let data=b"isolated synthetic secret";let cipher=seal(&secret,&challenge,b"grant",data).unwrap();
    assert!(!cipher.windows(data.len()).any(|part|part==data));assert_eq!(open(&secret,&challenge,b"grant",&cipher).unwrap().as_slice(),data);
    assert!(open(&secret,&challenge,b"hello",&cipher).is_err());let mut different=challenge;different[0]^=1;assert!(open(&secret,&different,b"grant",&cipher).is_err());
    let mut changed=cipher;changed[15]^=1;assert!(open(&secret,&challenge,b"grant",&changed).is_err());
    let first=exchange_challenge(&challenge,&URL_SAFE_NO_PAD.encode([1;32])).unwrap();let next=exchange_challenge(&challenge,&URL_SAFE_NO_PAD.encode([2;32])).unwrap();
    let recorded=seal(&secret,&first,b"grant",data).unwrap();assert!(open(&secret,&next,b"grant",&recorded).is_err());
}
#[test]
fn code_enrollment_invalid_inputs_and_consent_never_open_a_profile(){
    assert!(matches!(DeviceEnrollmentHost::bind(Ipv4Addr::LOCALHOST,"Host".into(),false),Err(DeviceEnrollmentError::ConsentRequired)));
    assert!(matches!(DeviceEnrollmentHost::bind(Ipv4Addr::UNSPECIFIED,"Host".into(),true),Err(DeviceEnrollmentError::InvalidAddress)));
    assert!(matches!(DeviceEnrollmentHost::bind(Ipv4Addr::LOCALHOST,"bad\nname".into(),true),Err(DeviceEnrollmentError::InvalidDevice)));
    let invitation=Invitation{address:SocketAddrV4::new(Ipv4Addr::new(8,8,8,8),443),secret:Zeroizing::new([1;32])};assert!(matches!(Invitation::parse(&invitation.code()),Err(DeviceEnrollmentError::InvalidAddress)));
    for code in ["123456","SBC1-",&"a".repeat(5000)] {assert!(Invitation::parse(code).is_err());}
    assert!(matches!(PendingDeviceEnrollment::receive("123456","Handheld",false,&AtomicBool::new(false)),Err(DeviceEnrollmentError::ConsentRequired)));
}
#[test]
fn code_enrollment_cancelled_authenticated_grant_does_not_create_destination(){
    let f=Fixture::new();let(code,cancel,host)=f.host();let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap();cancel.store(true,Ordering::Release);
    assert!(matches!(pending.commit(&f.0.join("second"),SECOND,&cancel),Err(DeviceEnrollmentError::Cancelled)));
    assert!(matches!(host.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));assert!(f.store("second").load(SECOND).unwrap().is_none());
}
#[test]
fn code_enrollment_lost_receipt_preserves_and_reports_the_created_profile(){
    let f=Fixture::new();let(code,cancel,host)=f.host();let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap();pending.stream.shutdown(std::net::Shutdown::Both).unwrap();
    let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.profile_created);assert!(!result.confirmed_to_host);
    assert!(matches!(host.join().unwrap(),Err(DeviceEnrollmentError::ConfirmationLost)));assert!(f.store("second").load(SECOND).unwrap().is_some());
}

const ART:&str="0123456789abcdef0123456789abcdef";
fn configure_artwork(f:&Fixture){let(mut config,revision)=f.store("first").load(FIRST).unwrap().unwrap();config.set_artwork_api_key(ART).unwrap();f.store("first").save(&config,FIRST,Some(&revision)).unwrap();}
#[test]
fn artwork_grant_is_opt_in_and_default_wire_stays_legacy_compatible(){
    let encoded=serde_json::to_value(Grant{device:"Host",recovery_key:"synthetic",artwork_key:None}).unwrap();
    assert_eq!(encoded,serde_json::json!({"device":"Host","recovery_key":"synthetic"}));
    let f=Fixture::new();configure_artwork(&f);let(code,cancel,host)=f.host();let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap();
    assert!(pending.grant.artwork_key.is_none());let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(!result.artwork_copied);assert!(host.join().unwrap().is_ok());assert!(f.store("second").load(SECOND).unwrap().unwrap().0.artwork_api_key().is_none());
}
#[test]
fn artwork_opt_in_fresh_enrollment_copies_only_key_not_source_settings(){
    let f=Fixture::new();configure_artwork(&f);let(mut source,revision)=f.store("first").load(FIRST).unwrap().unwrap();source.set_enabled("custom:source",false).unwrap();source.set_path_override("custom:source",Some(&f.0.join("source-only"))).unwrap();let revision=f.store("first").save(&source,FIRST,Some(&revision)).unwrap();
    let(code,cancel,host)=f.host_artwork(true);let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap();let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.artwork_copied && result.profile_created);assert!(!serde_json::to_string(&result).unwrap().contains(ART));assert!(host.join().unwrap().unwrap().artwork_copied);
    let(other,_)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(other.artwork_api_key(),Some(ART));assert_eq!(other.enabled("custom:source"),None);assert_eq!(other.path_override("custom:source"),None);assert_ne!(source.cloud_device_identity().unwrap(),other.cloud_device_identity().unwrap());assert_eq!(revision,f.store("first").load(FIRST).unwrap().unwrap().1);
}
#[test]
fn artwork_only_same_vault_keeps_destination_identity_settings_and_storage_key(){
    let f=Fixture::new();configure_artwork(&f);let(source,source_revision)=f.store("first").load(FIRST).unwrap().unwrap();let kept=f.0.join("kept");let mut original=SaveborneConfiguration::fresh_with_recovery_key(Some(&source.backup_key().unwrap())).unwrap();original.set_artwork_api_key(&"b".repeat(32)).unwrap();original.set_enabled("custom:kept",false).unwrap();original.set_path_override("custom:kept",Some(&kept)).unwrap();original.set_artwork_crop("custom:kept",0.2,0.8).unwrap();original.record_recovery_key_export().unwrap();f.store("second").save(&original,SECOND,None).unwrap();
    let(code,cancel,host)=f.host_artwork(true);let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap().artwork_only();let result=pending.commit(&f.0.join("second"),SECOND,&cancel).unwrap();assert!(result.artwork_copied && !result.profile_created);assert!(host.join().unwrap().is_ok());
    let(after,_)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(after.artwork_api_key(),Some(ART));assert_eq!(after.cloud_device_identity().unwrap(),original.cloud_device_identity().unwrap());assert_eq!(after.backup_key().unwrap().as_slice(),original.backup_key().unwrap().as_slice());assert_eq!(after.enabled("custom:kept"),Some(false));assert_eq!(after.path_override("custom:kept"),kept.to_str());assert_eq!(after.artwork_crop("custom:kept"),(0.2,0.8));assert!(after.recovery_key_export_recorded().unwrap());assert!(f.store("second").load(FIRST).is_err());assert_eq!(source_revision,f.store("first").load(FIRST).unwrap().unwrap().1);
}
#[test]
fn artwork_only_wrong_vault_or_missing_offer_never_changes_existing_profile(){
    for include in [false,true] {let f=Fixture::new();configure_artwork(&f);let mut original=SaveborneConfiguration::fresh().unwrap();original.set_artwork_api_key(&"b".repeat(32)).unwrap();let revision=f.store("second").save(&original,SECOND,None).unwrap();let(code,cancel,host)=f.host_artwork(include);let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap().artwork_only();let result=pending.commit(&f.0.join("second"),SECOND,&cancel);assert!(matches!((include,result),(false,Err(DeviceEnrollmentError::ArtworkUnavailable))|(true,Err(DeviceEnrollmentError::VaultMismatch))));assert!(host.join().unwrap().is_err());assert_eq!(revision,f.store("second").load(SECOND).unwrap().unwrap().1);}
}
#[test]
fn artwork_only_missing_profile_and_cancel_do_not_create_or_change_destination(){
    let f=Fixture::new();configure_artwork(&f);let(code,cancel,host)=f.host_artwork(true);let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap().artwork_only();assert!(pending.commit(&f.0.join("absent"),SECOND,&cancel).is_err());assert!(!f.0.join("absent").exists());assert!(host.join().unwrap().is_err());
    let(source,_)=f.store("first").load(FIRST).unwrap().unwrap();let config=SaveborneConfiguration::fresh_with_recovery_key(Some(&source.backup_key().unwrap())).unwrap();let revision=f.store("second").save(&config,SECOND,None).unwrap();let(code,cancel,host)=f.host_artwork(true);let pending=PendingDeviceEnrollment::receive(&code,"Handheld",true,&cancel).unwrap().artwork_only();cancel.store(true,Ordering::Release);assert!(matches!(pending.commit(&f.0.join("second"),SECOND,&cancel),Err(DeviceEnrollmentError::Cancelled)));assert!(host.join().unwrap().is_err());assert_eq!(revision,f.store("second").load(SECOND).unwrap().unwrap().1);
}
#[test]
fn artwork_grant_validation_and_receipts_reject_unexpected_fields_and_invalid_keys(){
    let f=Fixture::new();let(source,_)=f.store("first").load(FIRST).unwrap().unwrap();let recovery=source.backup_key().unwrap();let recovery=std::str::from_utf8(&recovery).unwrap();
    for invalid in ["".to_owned(),"a".repeat(257),"contains spaces".into(),"abc\n".into()] {let encoded=serde_json::to_vec(&Grant{device:"Host",recovery_key:recovery,artwork_key:Some(&invalid)}).unwrap();let grant:ReceivedGrant=serde_json::from_slice(&encoded).unwrap();assert!(grant.validate().is_err());}
    let extra=serde_json::json!({"device":"Host","recovery_key":recovery,"google_token":"must-not-be-accepted"});assert!(serde_json::from_value::<ReceivedGrant>(extra).is_err());assert!(!valid_receipt(b"artwork-imported",false));assert!(valid_receipt(b"artwork-imported",true));assert!(!valid_receipt(b"anything",true));
}
