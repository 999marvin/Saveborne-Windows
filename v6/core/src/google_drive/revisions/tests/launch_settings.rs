use super::*;
use crate::launch_settings::{Request, edit};
mod recovery;

pub(super) fn read(f: &Fixture, target: &str) -> Value {
    let output = edit(
        &f.root,
        PROFILE_KEY,
        Request::Read {
            scan: None,
            target_id: target.into(),
        },
        65536,
    )
    .unwrap();
    serde_json::from_str(&String::from_utf16(&output[..output.len() - 1]).unwrap()).unwrap()
}
pub(super) fn request(f: &Fixture, target: &str, state: &Value) -> Request {
    let exe = f.root.join("synthetic-game.exe");
    if !exe.exists() {
        std::fs::write(&exe, b"synthetic executable").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    serde_json::from_value(json!({"action":"save","target_id":target,"expected_binding":state["binding"]["id"],"expected_fingerprint":state["binding"]["fingerprint"],"expected_policy":state["expected_policy"],"name":"Synthetic game","executable":exe,"arguments":["private synthetic argument","with spaces", "quoted\"argument"],"working_directory":f.root,"route_id":f.route.id(),"allow_offline":false})).unwrap()
}
fn bytes(f: &Fixture) -> Vec<u8> {
    std::fs::read(&f.source).unwrap()
}
#[test]
fn editor_roundtrip_preserves_id_arguments_routes_and_save_data() {
    let (f, source, _) = sync::setup();
    let before = bytes(&f);
    let state = read(&f, &source.id);
    assert!(state["binding"].is_null());
    edit(&f.root, PROFILE_KEY, request(&f, &source.id, &state), 65536).unwrap();
    let registered = read(&f, &source.id);
    assert_eq!(registered["binding"]["arguments"][1], "with spaces");
    assert_eq!(registered["binding"]["route_id"], f.route.id());
    assert_eq!(registered["binding"]["allow_offline"], false);
    let mut next = request(&f, &source.id, &registered);
    if let Request::Save {
        arguments,
        allow_offline,
        ..
    } = &mut next
    {
        *arguments = vec!["new private argument".into()];
        *allow_offline = true;
    }
    edit(&f.root, PROFILE_KEY, next, 65536).unwrap();
    let updated = read(&f, &source.id);
    assert_eq!(updated["binding"]["id"], registered["binding"]["id"]);
    assert_ne!(
        updated["binding"]["fingerprint"],
        registered["binding"]["fingerprint"]
    );
    assert_eq!(updated["binding"]["arguments"][0], "new private argument");
    assert_eq!(updated["binding"]["allow_offline"], true);
    let (config, _) = ConfigurationStore::open_existing(&f.root)
        .unwrap()
        .load(PROFILE_KEY)
        .unwrap()
        .unwrap();
    assert!(config.backup_key_context().unwrap() == f.config.backup_key_context().unwrap());
    assert_eq!(
        config.cloud_route(f.route.id()).unwrap().unwrap().id(),
        f.route.id()
    );
    assert_eq!(bytes(&f), before);
    assert_eq!(std::fs::read(&source.path).unwrap(), b"progress A");
}
#[test]
fn editor_refuses_stale_policy_fingerprint_and_disabled_targets() {
    let (f, source, _) = sync::setup();
    let initial = read(&f, &source.id);
    edit(
        &f.root,
        PROFILE_KEY,
        request(&f, &source.id, &initial),
        65536,
    )
    .unwrap();
    let current = read(&f, &source.id);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, baseline) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        edit(
            &f.root,
            PROFILE_KEY,
            request(&f, &source.id, &initial),
            65536
        ),
        Err(5)
    );
    let mut stale = request(&f, &source.id, &current);
    if let Request::Save {
        expected_policy, ..
    } = &mut stale
    {
        *expected_policy = "outdated".into();
    }
    assert_eq!(edit(&f.root, PROFILE_KEY, stale, 65536), Err(5));
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, baseline);
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config.set_enabled(&source.id, false).unwrap();
    store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    let disabled = read(&f, &source.id);
    assert!(
        edit(
            &f.root,
            PROFILE_KEY,
            request(&f, &source.id, &disabled),
            65536
        )
        .is_err()
    );
}
#[test]
fn editor_small_output_and_active_session_refuse_without_commit() {
    let (f, source, _) = sync::setup();
    let initial = read(&f, &source.id);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (_, before) = store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(
        edit(&f.root, PROFILE_KEY, request(&f, &source.id, &initial), 2),
        Err(1)
    );
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, before);
    edit(
        &f.root,
        PROFILE_KEY,
        request(&f, &source.id, &initial),
        65536,
    )
    .unwrap();
    let state = read(&f, &source.id);
    let (mut config, revision) = store.load(PROFILE_KEY).unwrap().unwrap();
    config
        .prepare_launch_session(state["binding"]["id"].as_str().unwrap())
        .unwrap();
    let pending = store.save(&config, PROFILE_KEY, Some(&revision)).unwrap();
    assert_eq!(read(&f,&source.id)["session_active"],true);
    let summary=serde_json::to_value(crate::read_profile_cloud_overview(&f.root,PROFILE_KEY).unwrap()).unwrap();assert_eq!(summary["game_sessions"][0]["phase"],"before_play");assert!(!summary.to_string().contains("synthetic-game.exe") && !summary.to_string().contains("private synthetic argument"));
    assert_eq!(
        edit(&f.root, PROFILE_KEY, request(&f, &source.id, &state), 65536),
        Err(6)
    );
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1, pending);
}
#[test]
fn launch_status_is_bounded_redacted_and_does_not_change_source_policy_or_keys(){
    let(f,source,_)=sync::setup();let initial=read(&f,&source.id);edit(&f.root,PROFILE_KEY,request(&f,&source.id,&initial),65536).unwrap();let state=read(&f,&source.id);let id=state["binding"]["id"].as_str().unwrap().to_owned();let store=ConfigurationStore::open_existing(&f.root).unwrap();let(before,revision)=store.load(PROFILE_KEY).unwrap().unwrap();
    assert_eq!(edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:id.clone(),stage:6,code:81},2),Err(1));assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1,revision);
    assert_eq!(edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:id.clone(),stage:1,code:81},65536),Err(1));
    edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:id,stage:6,code:81},65536).unwrap();let(after,_)=store.load(PROFILE_KEY).unwrap().unwrap();assert_eq!(after.source_policy_fingerprint().unwrap(),before.source_policy_fingerprint().unwrap());assert_eq!(after.backup_key_context().unwrap(),before.backup_key_context().unwrap());
    let public=serde_json::to_value(crate::read_profile_cloud_overview(&f.root,PROFILE_KEY).unwrap()).unwrap();assert_eq!(public["launch_status"][0]["route_id"],f.route.id());assert_eq!(public["launch_status"][0]["code"],81);assert_eq!(public["launch_status"][0]["binding_id"],state["binding"]["id"]);assert_eq!(public["launch_status"][0]["target_ids"][0],source.id);assert!(!public.to_string().contains("private synthetic argument"));assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");
}
#[test]
fn retained_status_history_recovers_prior_failure_without_exporting_private_settings_or_writes(){
    let(f,source,_)=sync::setup();let state=read(&f,&source.id);edit(&f.root,PROFILE_KEY,request(&f,&source.id,&state),65536).unwrap();let state=read(&f,&source.id);let id=state["binding"]["id"].as_str().unwrap().to_owned();
    edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:id.clone(),stage:6,code:55},65536).unwrap();edit(&f.root,PROFILE_KEY,Request::RecordStatus{binding_id:id,stage:2,code:0},65536).unwrap();
    let store=ConfigurationStore::open_existing(&f.root).unwrap();let before=store.load(PROFILE_KEY).unwrap().unwrap().1;
    let output=edit(&f.root,PROFILE_KEY,Request::StatusHistory,65536).unwrap();let text=String::from_utf16(&output[..output.len()-1]).unwrap();let history:Value=serde_json::from_str(&text).unwrap();let rows=history["statuses"].as_array().unwrap();
    assert!(rows.iter().any(|r|r[1]==6 && r[2]==55));assert!(rows.iter().any(|r|r[1]==2 && r[2]==0));assert!(!text.contains("private synthetic argument") && !text.contains("executable") && !text.contains("refresh") && !text.contains("recovery_key"));
    assert_eq!(store.load(PROFILE_KEY).unwrap().unwrap().1,before);assert_eq!(std::fs::read(&source.path).unwrap(),b"progress A");
}

#[test]
fn receive_policy_roundtrips_and_older_editor_requests_default_to_review() {
    let (f, source, _) = sync::setup();
    let empty = read(&f, &source.id);
    edit(&f.root, PROFILE_KEY, request(&f, &source.id, &empty), 65536).unwrap();
    let original = read(&f, &source.id);
    assert_eq!(original["binding"]["receive_before_play"], false);
    let store = ConfigurationStore::open_existing(&f.root).unwrap();
    let (config, _) = store.load(PROFILE_KEY).unwrap().unwrap();
    let id = original["binding"]["id"].as_str().unwrap();
    // Omitted false keeps the old serialized registration/fingerprint format.
    assert!(
        serde_json::to_value(&config.launch_bindings().unwrap()[id])
            .unwrap()
            .get("receive_before_play")
            .is_none()
    );
    let mut automatic = request(&f, &source.id, &original);
    if let Request::Save {
        receive_before_play,
        ..
    } = &mut automatic
    {
        *receive_before_play = true;
    }
    edit(&f.root, PROFILE_KEY, automatic, 65536).unwrap();
    let enabled = read(&f, &source.id);
    assert_eq!(enabled["binding"]["id"], original["binding"]["id"]);
    assert_eq!(enabled["binding"]["receive_before_play"], true);
    assert_ne!(
        enabled["binding"]["fingerprint"],
        original["binding"]["fingerprint"]
    );
    // An older native editor omits the new field; no silent receive permission.
    edit(
        &f.root,
        PROFILE_KEY,
        request(&f, &source.id, &enabled),
        65536,
    )
    .unwrap();
    assert_eq!(
        read(&f, &source.id)["binding"]["receive_before_play"],
        false
    );
}
