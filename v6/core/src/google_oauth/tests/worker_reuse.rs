use super::*;
fn grant(response:Value,account:&str)->VerifiedGoogleDriveAccount{FakeOAuth::new(200,response).grant().bind_identity(account.into(),None).unwrap()}
#[test]
fn bounded_worker_reuses_one_verified_grant_and_cancellation_does_not_refresh(){
    let client=client();let mut config=SaveborneConfiguration::fresh().unwrap();let verified=grant(valid_response(),"account_1");config.remember_google_drive_account(&verified).unwrap();
    let route=config.create_cloud_route("google-drive".into(),"account_1".into(),"folder_1".into()).unwrap();let mut backend=crate::profile_cloud::GoogleBackend::new(&client);let cancel=AtomicBool::new(false);let mut calls=0;
    assert!(!backend.refresh_credentials_with(&mut config,&route,&cancel,|_,_|{calls+=1;Ok(verified)}).unwrap());
    assert!(!backend.refresh_credentials_with(&mut config,&route,&cancel,|_,_|panic!("repeated OAuth refresh")).unwrap());assert_eq!(calls,1);
    cancel.store(true,Ordering::Relaxed);assert!(matches!(backend.refresh_credentials_with(&mut config,&route,&cancel,|_,_|panic!("cancelled refresh")),Err(CloudProfileError::Cancelled)));
}
#[test]
fn bounded_worker_rechecks_rotated_protected_credentials_and_current_account(){
    let client=client();let mut config=SaveborneConfiguration::fresh().unwrap();let verified=grant(valid_response(),"account_1");config.remember_google_drive_account(&verified).unwrap();let route=config.create_cloud_route("google-drive".into(),"account_1".into(),"folder_1".into()).unwrap();let mut backend=crate::profile_cloud::GoogleBackend::new(&client);let cancel=AtomicBool::new(false);
    backend.refresh_credentials_with(&mut config,&route,&cancel,|_,_|Ok(verified)).unwrap();
    let mut response=valid_response();response["refresh_token"]=json!("synthetic-rotated-refresh");let rotated=grant(response,"account_1");config.remember_google_drive_account(&rotated).unwrap();let mut refreshed=false;
    backend.refresh_credentials_with(&mut config,&route,&cancel,|_,_|{refreshed=true;Ok(rotated)}).unwrap();assert!(refreshed);
    let other=grant(valid_response(),"account_2");config.remember_google_drive_account(&other).unwrap();let other_route=config.create_cloud_route("google-drive".into(),"account_2".into(),"folder_2".into()).unwrap();let mut refreshed=false;
    backend.refresh_credentials_with(&mut config,&other_route,&cancel,|_,_|{refreshed=true;Ok(other)}).unwrap();assert!(refreshed);
}
#[test]
fn bounded_worker_grant_reuse_refuses_expiry_client_and_refresh_changes(){
    let mut verified=grant(valid_response(),"account_1");let stored=verified.stored(None).unwrap();assert!(verified.reusable_for(CLIENT,&stored));assert!(!verified.reusable_for("other.apps.googleusercontent.com",&stored));
    let mut response=valid_response();response["refresh_token"]=json!("synthetic-other-refresh");let other=grant(response,"account_1").stored(None).unwrap();assert!(!verified.reusable_for(CLIENT,&other));
    verified.grant.expires=Instant::now()-Duration::from_secs(1);assert!(!verified.reusable_for(CLIENT,&stored));
}
