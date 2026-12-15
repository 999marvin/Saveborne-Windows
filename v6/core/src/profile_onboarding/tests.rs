use super::*;
use std::{fs, path::PathBuf, sync::atomic::AtomicBool};
const FIRST: &[u8] = &[b'2';64];
const SECOND: &[u8] = &[b'4';64];
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let mut nonce=[0u8;16];getrandom::getrandom(&mut nonce).unwrap();
        let suffix:String=nonce.iter().map(|b|format!("{b:02x}")).collect();
        let root=std::env::temp_dir().join(format!("saveborne-onboard-{suffix}"));
        fs::create_dir(&root).unwrap();
        for name in ["first","second"] {fs::create_dir(root.join(name)).unwrap();}
        Self(root)
    }
    fn store(&self,name:&str)->ConfigurationStore {ConfigurationStore::open(&self.0.join(name)).unwrap()}
}
impl Drop for Fixture {
    fn drop(&mut self) {
        assert!(self.0.file_name().unwrap().to_string_lossy().starts_with("saveborne-onboard-"));
        assert_eq!(fs::canonicalize(&self.0).unwrap().parent().unwrap(),fs::canonicalize(std::env::temp_dir()).unwrap());
        fs::remove_dir_all(&self.0).unwrap();
    }
}
#[test]
fn exported_copy_enrolls_independent_device_and_authenticates_its_snapshot() {
    let f=Fixture::new();let config=SaveborneConfiguration::fresh().unwrap();
    f.store("first").save(&config,FIRST,None).unwrap();
    let key_file=f.0.join("copy.key");
    let mut exported=fs::OpenOptions::new().read(true).write(true).create_new(true).open(&key_file).unwrap();
    crate::export_profile_recovery_key(&f.0.join("first"),FIRST,&mut exported,true).unwrap();drop(exported);
    let source_before=fs::read(&key_file).unwrap();
    let (_,first_revision)=f.store("first").load(FIRST).unwrap().unwrap();
    let mut source=File::open(&key_file).unwrap();
    let enrolled=create_profile_from_recovery_key_file(&f.0.join("second"),SECOND,&mut source,true).unwrap();
    assert_eq!(enrolled.sequence,1);
    let (other,revision)=f.store("second").load(SECOND).unwrap().unwrap();
    assert_eq!(enrolled,revision);assert!(other.recovery_key_export_recorded().unwrap());
    assert!(other.backup_key().unwrap().as_slice()==config.backup_key().unwrap().as_slice());
    assert_ne!(other.cloud_device_identity().unwrap(),config.cloud_device_identity().unwrap());
    assert!(f.store("second").load(FIRST).is_err());
    fs::create_dir(f.0.join("saves")).unwrap();let save=f.0.join("saves/slot.sav");fs::write(&save,b"isolated cross-device progress").unwrap();
    let snapshot=crate::create_local_snapshot(&f.0.join("history"),&[crate::BackupSource {
        id:"custom:onboarding".into(),name:"Fixture".into(),emulator:"Fixture".into(),kind:"FILE".into(),path:save.clone(),enabled:true,rating_companion:None,paired_store:None,
    }],crate::SnapshotMetadata {created_at:"2026-12-06T00:00:00Z".into(),device:"Fixture".into(),app_version:"Test".into()},&config.backup_key().unwrap(),&AtomicBool::new(false)).unwrap();
    let history=f.0.join("history/snapshots").join(snapshot.id);
    assert!(crate::authenticate_snapshot(&history.join("snapshot.enc"),&history.join("snapshot.enc.sha256"),&other.backup_key().unwrap()).is_ok());
    assert_eq!(fs::read(key_file).unwrap(),source_before);
    assert_eq!(fs::read(save).unwrap(),b"isolated cross-device progress");
    assert_eq!(f.store("first").load(FIRST).unwrap().unwrap().1,first_revision);
}
#[test]
fn refuses_missing_consent_invalid_files_and_every_existing_generation() {
    let f=Fixture::new();let key_file=f.0.join("copy.key");fs::write(&key_file,[b'a';64]).unwrap();
    let mut source=File::open(&key_file).unwrap();
    assert!(matches!(create_profile_from_recovery_key_file(&f.0.join("second"),SECOND,&mut source,false),Err(RecoveryConfirmationError::ConsentRequired)));
    assert!(!f.0.join("second/saveborne-config-v1").exists());
    drop(source);
    for data in [vec![],vec![b'a';63],vec![b'z';64],vec![b'a';4097],b"{\"cloud\":{}}".to_vec()] {
        fs::write(&key_file,&data).unwrap();let mut file=File::open(&key_file).unwrap();
        assert!(matches!(create_profile_from_recovery_key_file(&f.0.join("second"),SECOND,&mut file,true),Err(RecoveryConfirmationError::InvalidFile)));
        assert!(!f.0.join("second/saveborne-config-v1").exists());
        assert_eq!(fs::read(&key_file).unwrap(),data);
    }
    fs::write(&key_file,[b'a';64]).unwrap();let mut source=File::open(&key_file).unwrap();
    let original=SaveborneConfiguration::fresh().unwrap();let revision=f.store("second").save(&original,SECOND,None).unwrap();
    assert!(matches!(create_profile_from_recovery_key_file(&f.0.join("second"),SECOND,&mut source,true),Err(RecoveryConfirmationError::Configuration(ConfigurationError::Changed))));
    let (kept,current)=f.store("second").load(SECOND).unwrap().unwrap();assert_eq!(revision,current);
    assert!(kept.backup_key().unwrap().as_slice()==original.backup_key().unwrap().as_slice());
    assert!(create_profile_from_recovery_key_file(&f.0.join("second"),FIRST,&mut source,true).is_err());
    // A malformed history must not be interpreted as a fresh profile.
    let bad=f.0.join("first/saveborne-config-v1");fs::create_dir(&bad).unwrap();fs::write(bad.join("unexpected"),b"retained").unwrap();
    assert!(create_profile_from_recovery_key_file(&f.0.join("first"),FIRST,&mut source,true).is_err());
    assert_eq!(fs::read(bad.join("unexpected")).unwrap(),b"retained");
}
