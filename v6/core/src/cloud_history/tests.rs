use super::*;
use crate::{ConfigurationStore, SaveborneConfiguration, SnapshotTarget};
use serde_json::json;
use std::sync::atomic::AtomicBool;
#[test]
fn explicit_revision_review_preserves_conflicting_heads_and_rejects_foreign_selection(){
    let route=route("review_fixture");let mut history=CloudHistory::new(&route).unwrap();
    let base=revision(&route,&[],&[("custom:game",'a'),("custom:companion",'c')],'1');
    let left=revision(&route,&[&base],&[("custom:game",'b'),("custom:companion",'c')],'1');
    let right=revision(&route,&[&base],&[("custom:game",'d'),("custom:companion",'e')],'2');
    let foreign=revision(&route,&[],&[("custom:other",'f')],'3');
    history.observe_remote(vec![base.clone(),left.clone(),right.clone(),foreign.clone()]).unwrap();
    let before=serde_json::to_value(&history).unwrap();
    assert!(matches!(history.download_candidate("custom:game"),Err(CloudHistoryError::ConflictingHeads)));
    for selected in [&base,&left,&right]{let reviewed=history.revision_for_review("custom:game",selected.id()).unwrap();assert_eq!(serde_json::to_value(&reviewed).unwrap(),serde_json::to_value(selected).unwrap());}
    assert!(history.revision_for_review("custom:game",foreign.id()).is_err());
    assert!(history.revision_for_review("custom:game",&"0".repeat(64)).is_err());
    assert!(history.revision_for_review("custom:game","../revision").is_err());
    assert_eq!(serde_json::to_value(&history).unwrap(),before);
    assert!(matches!(history.download_candidate("custom:game"),Err(CloudHistoryError::ConflictingHeads)));
}
const KEY: &[u8] = &[b'a'; 64];
fn dated_preview(stamp:u64)->crate::TargetPreview{
    serde_json::from_value(json!({"id":"custom:game","name":"Synthetic","emulator":"Fixture","kind":"FILE","archive":"targets/test.tar.gz","content_signature":"b".repeat(64),"source_modified_unix":stamp})).unwrap()
}
fn dated_history(remote:Option<u64>)->CloudHistory{
    let route=route("dated_fixture");let mut history=CloudHistory::new(&route).unwrap();let mut node=revision(&route,&[],&[("custom:game",'a')],'1');node.body.targets.get_mut("custom:game").unwrap().source_modified_unix=remote;node.id=body_id(&node.body).unwrap();history.observe_remote(vec![node]).unwrap();history
}
#[test]
fn newest_save_policy_distinguishes_restored_bytes_from_new_progress() {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let route = route("rollback_fixture");
    let mut history = CloudHistory::new(&route).unwrap();
    let old = revision(&route, &[], &[("custom:game", 'b')], '1');
    let mut current = revision(&route, &[&old], &[("custom:game", 'a')], '2');
    current.body.targets.get_mut("custom:game").unwrap().source_modified_unix = Some(now - 2000);
    current.id = body_id(&current.body).unwrap();
    history.observe_remote(vec![old, current]).unwrap();
    let mut local = dated_preview(now - 10);
    let decide = |target: &crate::TargetPreview| {
        let plan = history.plan(&target.id, Some(&target.content_signature)).unwrap();
        history.resolve_save_dates(plan, &[target]).action
    };
    assert_eq!(decide(&local), SyncAction::Conflict);
    local.source_modified_unix = Some(now - 3000);
    assert_eq!(decide(&local), SyncAction::Receive);
    local.source_modified_unix = Some(now - 10);
    local.content_signature = "c".repeat(64);
    assert_eq!(decide(&local), SyncAction::Send);
    local.content_signature = "a".repeat(64);
    assert_eq!(decide(&local), SyncAction::Identical);
}
#[test]
fn newest_save_policy_sends_later_save_without_manufacturing_baseline(){
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();let history=dated_history(Some(now-2000));let target=dated_preview(now-500);let before=serde_json::to_value(&history).unwrap();let plan=history.plan(&target.id,Some(&target.content_signature)).unwrap();assert_eq!(plan.action,SyncAction::Conflict);assert_eq!(history.resolve_save_dates(plan,&[&target]).action,SyncAction::Send);assert_eq!(serde_json::to_value(&history).unwrap(),before);
}
#[test]
fn newest_save_policy_receives_later_save_not_later_backup(){
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();let history=dated_history(Some(now-500));let target=dated_preview(now-2000);let plan=history.plan(&target.id,Some(&target.content_signature)).unwrap();let resolved=history.resolve_save_dates(plan,&[&target]);assert_eq!(resolved.action,SyncAction::Receive);assert!(resolved.source.is_some());
}
#[test]
fn newest_save_policy_legacy_date_is_only_a_send_upper_bound(){
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();let history=dated_history(None);let target=dated_preview(now-500);assert_eq!(history.resolve_save_dates(history.plan(&target.id,Some(&target.content_signature)).unwrap(),&[&target]).action,SyncAction::Send);let old=dated_preview(1);assert_eq!(history.resolve_save_dates(history.plan(&old.id,Some(&old.content_signature)).unwrap(),&[&old]).action,SyncAction::Conflict);assert!(utc_seconds("2026-02-30T00:00:00Z").is_none());assert_eq!(utc_seconds("1970-01-01T00:00:00Z"),Some(0));
}
#[test]
fn newest_save_policy_holds_close_future_missing_and_multiple_heads(){
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();for(remote,local)in[(now-500,now-450),(now+600,now-1000),(now-1000,now+600)]{let history=dated_history(Some(remote));let target=dated_preview(local);assert_eq!(history.resolve_save_dates(history.plan(&target.id,Some(&target.content_signature)).unwrap(),&[&target]).action,SyncAction::Conflict);}
    let mut history=dated_history(Some(now-2000));let original=history.revisions.values().next().unwrap().clone();let mut sibling=original.clone();sibling.body.device="2".repeat(64);sibling.id=body_id(&sibling.body).unwrap();history.observe_remote(vec![original,sibling]).unwrap();let target=dated_preview(now-500);assert_eq!(history.resolve_save_dates(history.plan(&target.id,Some(&target.content_signature)).unwrap(),&[&target]).action,SyncAction::Conflict);
}
#[test]
fn explicit_revision_review_pages_are_bounded_and_do_not_choose_a_winner(){
    let route=route("review_pages");let mut history=CloudHistory::new(&route).unwrap();let mut nodes=vec![];
    for index in 0..35{nodes.push(revision(&route,&[],&[("custom:game",'a')],char::from(b'1'+index%8)));nodes.last_mut().unwrap().body.created_at=format!("2026-12-{:02}T00:00:00Z",index+1);let last=nodes.last_mut().unwrap();last.id=body_id(&last.body).unwrap();}
    history.observe_remote(nodes).unwrap();let before=serde_json::to_value(&history).unwrap();
    let first=history.versions_for_review("custom:game",0,Some(&"1".repeat(64))).unwrap();let next=history.versions_for_review("custom:game",32,None).unwrap();
    assert_eq!((first.total,first.versions.len(),next.total,next.versions.len()),(35,32,35,3));
    let ids=first.versions.iter().chain(&next.versions).map(|row|&row.revision_id).collect::<BTreeSet<_>>();assert_eq!(ids.len(),35);
    assert!(history.versions_for_review("custom:game",36,None).is_err());assert!(history.versions_for_review("custom:game",35,None).unwrap().versions.is_empty());
    assert!(history.versions_for_review("custom:missing",0,None).unwrap().versions.is_empty());
    let row=serde_json::to_value(&first.versions[0]).unwrap();assert_eq!(row.as_object().unwrap().len(),5);assert!(row.get("file").is_none() && row.get("sha256").is_none());
    assert_eq!(serde_json::to_value(&history).unwrap(),before);assert!(matches!(history.download_candidate("custom:game"),Err(CloudHistoryError::ConflictingHeads)));
}
pub(super) fn route(folder: &str) -> CloudSyncRoute {
    let root = crate::normalize_key(KEY).unwrap();
    let mut hash = Sha256::new();
    hash.update(b"saveborne-key-context-v1\0");
    hash.update(root.as_ref());
    CloudSyncRoute::create(
        "google-drive".into(),
        "account_1".into(),
        folder.into(),
        format!("{:x}", hash.finalize()),
    )
    .unwrap()
}
pub(super) fn snapshot(targets: &[(&str, char)]) -> LocalSnapshot {
    LocalSnapshot {
        schema: 1,
        id: "f".repeat(32),
        created_unix: 1,
        created_at: "2026-12-03T00:00:00Z".into(),
        device: "Fixture".into(),
        app_version: "Test".into(),
        encrypted_bytes: 1024,
        sha256: "e".repeat(64),
        targets: targets
            .iter()
            .map(|(id, s)| SnapshotTarget {
                id: (*id).into(),
                name: (*id).into(),
                emulator: "Fixture".into(),
                kind: "FILE".into(),
                content_signature: s.to_string().repeat(64),
            })
            .collect(),
        skipped_targets: 0,
        format_schema: 1,
        required_groups: vec![],
    }
}
pub(super) fn receipt(route: &CloudSyncRoute, snapshot: &LocalSnapshot) -> DriveSnapshotReceipt {
    serde_json::from_value(json!({"route":route.id(),"account":route.account_identity(),"folder":route.vault_identity(),"key_context":route.key_context(),"file_id":format!("blob_{}",snapshot.targets[0].content_signature),"bytes":snapshot.encrypted_bytes,"sha256":snapshot.sha256})).unwrap()
}
pub(super) fn revision(
    route: &CloudSyncRoute,
    parents: &[&CloudRevision],
    targets: &[(&str, char)],
    device: char,
) -> CloudRevision {
    let snapshot = snapshot(targets);
    CloudRevision::from_snapshot(
        route,
        &receipt(route, &snapshot),
        &snapshot,
        parents.iter().map(|r| r.id().to_owned()).collect(),
        device.to_string().repeat(64),
    )
    .unwrap()
}
pub(super) fn heads(revision: &CloudRevision) -> BTreeSet<String> {
    [revision.id().to_owned()].into()
}

#[test]
fn vault_devices_count_unique_snapshots_without_presence_or_sync_claims() {
    let route=route("device_fixture");let mut history=CloudHistory::new(&route).unwrap();
    assert!(history.vault_overview().unwrap().devices.is_empty());
    let first=revision(&route,&[],&[("custom:game",'a')],'1');
    let duplicate=revision(&route,&[&first],&[("custom:game",'a')],'1');
    let other=revision(&route,&[&duplicate],&[("custom:game",'b')],'2');
    history.observe_remote(vec![first,duplicate,other]).unwrap();let view=history.vault_overview().unwrap();
    assert_eq!(view.devices.len(),2);assert_eq!(view.devices[0].identity,"1".repeat(64));
    assert_eq!(view.devices[0].snapshots,1);assert_eq!(view.devices[1].snapshots,1);
    assert!(view.devices.iter().all(|d|!d.this_device));
    let encoded=serde_json::to_value(view).unwrap();assert!(encoded["devices"][0].get("online").is_none());
}

#[test]
fn game_cloud_details_follow_the_branch_even_with_reversed_clocks() {
    let route=route("game_source");
    let mut history=CloudHistory::new(&route).unwrap();
    let local="1".repeat(64);
    let mut first=revision(&route,&[],&[("custom:a",'a')],'1');
    first.body.created_at="2026-12-10T18:20:00Z".into();
    first.id=body_id(&first.body).unwrap();
    let mut other=revision(&route,&[&first],&[("custom:a",'b')],'2');
    other.body.created_at="2026-12-09T14:00:00Z".into();
    other.id=body_id(&other.body).unwrap();
    let fork=revision(&route,&[&first],&[("custom:a",'c')],'1');
    history.observe_remote(vec![first.clone(),other.clone()]).unwrap();
    let view=history.vault_overview_for_device(Some(&local)).unwrap();
    let game=&view.games[0];
    assert_eq!(game.created_at,"2026-12-09T14:00:00Z");
    assert_eq!(game.this_device,Some(false));
    assert_eq!(game.version_count,2);
    assert_eq!(history.vault_overview_for_device(Some(&"2".repeat(64))).unwrap().games[0].this_device,Some(true));
    assert!(history.vault_overview().unwrap().games[0].this_device.is_none());
    history.observe_remote(vec![first,other,fork]).unwrap();
    let view=history.vault_overview_for_device(Some(&local)).unwrap();
    let game=&view.games[0];
    assert!(game.conflicting_versions && game.created_at.is_empty());
    assert_eq!(game.version_count,3);
    assert!(serde_json::to_value(game).unwrap().get("this_device").is_none());
}

#[test]
fn device_history_reports_recorded_time_per_publisher_without_counting_companions() {
    let route = route("per_device_dates");
    let mut history = CloudHistory::new(&route).unwrap();
    let make = |id: &str, date: &str, device: char| {
        let mut data = snapshot(&[(id, 'a'), ("saveborne-companion:paired", 'b')]);
        data.created_at = date.into();
        CloudRevision::from_snapshot(&route, &receipt(&route, &data), &data, Default::default(),
            device.to_string().repeat(64)).unwrap()
    };
    history.observe_remote(vec![
        make("custom:b", "2026-12-10T18:20:00Z", '1'),
        make("custom:a", "2026-12-09T19:00:00Z", '1'),
        make("custom:a", "2026-12-11T09:30:00Z", '2'),
    ]).unwrap();
    let view = history.vault_overview().unwrap();
    assert_eq!(view.devices[0].game_count, 2);
    assert_eq!(view.devices[0].last_recorded.as_deref(), Some("2026-12-10T18:20:00Z"));
    assert_eq!(view.devices[1].game_count, 1);
    assert_eq!(view.devices[1].last_recorded.as_deref(), Some("2026-12-11T09:30:00Z"));
    assert!(view.games.iter().any(|game| game.conflicting_versions));
}

#[test]
fn vault_devices_reject_invalid_history_before_exposing_metadata() {
    let route=route("device_fixture");let mut history=CloudHistory::new(&route).unwrap();
    let mut node=revision(&route,&[],&[("custom:game",'a')],'1');node.body.device="not-a-device-identity".into();
    history.revisions.insert(node.id.clone(),node);assert!(history.vault_overview().is_err());
}

#[test]
fn sequential_changes_use_verified_baselines_and_stale_acknowledgements_cannot_advance_them() {
    let route = route("folder_1");
    let root = revision(&route, &[], &[("custom:game", 'a')], '1');
    let mut history = CloudHistory::new(&route).unwrap();
    assert_eq!(
        history.plan("custom:game", None).unwrap().action,
        SyncAction::NoSave
    );
    assert_eq!(
        history
            .plan("custom:game", Some(&"a".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Send
    );
    history.observe_remote(vec![root.clone()]).unwrap();
    assert_eq!(
        history
            .plan("custom:game", Some(&"b".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Conflict
    );
    history
        .record_verified(
            "custom:game",
            &heads(&root),
            &"a".repeat(64),
            &"a".repeat(64),
            &"a".repeat(64),
        )
        .unwrap();
    assert_eq!(
        history
            .plan("custom:game", Some(&"b".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Send
    );
    let next = revision(&route, &[&root], &[("custom:game", 'b')], '2');
    history
        .observe_remote(vec![next.clone(), root.clone()])
        .unwrap();
    assert_eq!(
        history
            .plan("custom:game", Some(&"a".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Receive
    );
    assert_eq!(
        history
            .plan("custom:game", Some(&"c".repeat(64)))
            .unwrap()
            .action,
        SyncAction::Conflict
    );
    assert!(matches!(
        history.record_verified(
            "custom:game",
            &heads(&root),
            &"b".repeat(64),
            &"b".repeat(64),
            &"b".repeat(64)
        ),
        Err(CloudHistoryError::UnverifiedCompletion)
    ));
    assert!(matches!(
        history.record_verified(
            "custom:game",
            &heads(&next),
            &"b".repeat(64),
            &"b".repeat(64),
            &"c".repeat(64)
        ),
        Err(CloudHistoryError::UnverifiedCompletion)
    ));
    history
        .record_verified(
            "custom:game",
            &heads(&next),
            &"b".repeat(64),
            &"b".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
    let plan = history.plan("custom:game", Some(&"b".repeat(64))).unwrap();
    assert_eq!(plan.action, SyncAction::Identical);
    assert_eq!(plan.heads, heads(&next));
    assert_eq!(
        plan.source.unwrap().file_identity(),
        next.snapshot().file_identity()
    );
}

#[test]
fn offline_branches_never_pick_a_timestamp_winner_and_explicit_merge_keeps_both_parents() {
    let route = route("folder_1");
    let root = revision(&route, &[], &[("game", 'a')], '1');
    let left = revision(&route, &[&root], &[("game", 'b')], '2');
    let mut right = revision(&route, &[&root], &[("game", 'c')], '3');
    right.body.created_at = "2099-12-31T23:59:59Z".into();
    right.id = body_id(&right.body).unwrap();
    let mut history = CloudHistory::new(&route).unwrap();
    history
        .observe_remote(vec![root.clone(), left.clone(), right.clone()])
        .unwrap();
    for local in [
        None,
        Some("a".repeat(64)),
        Some("b".repeat(64)),
        Some("c".repeat(64)),
    ] {
        let plan = history.plan("game", local.as_deref()).unwrap();
        assert_eq!(plan.action, SyncAction::Conflict);
        assert!(plan.source.is_none());
        assert_eq!(plan.heads.len(), 2);
    }
    let merged = revision(&route, &[&left, &right], &[("game", 'b')], '4');
    history
        .observe_remote(vec![merged.clone(), right, left, root])
        .unwrap();
    assert_eq!(history.frontier(), heads(&merged));
    assert_eq!(merged.parents().len(), 2);
    assert_eq!(
        history.plan("game", Some(&"b".repeat(64))).unwrap().action,
        SyncAction::Identical
    );
}

#[test]
fn per_title_frontiers_preserve_other_games_and_identical_branches_can_share_content() {
    let route = route("folder_1");
    let root = revision(&route, &[], &[("game_a", 'a'), ("game_b", 'b')], '1');
    let next_b = revision(&route, &[&root], &[("game_b", 'c')], '2');
    let mut history = CloudHistory::new(&route).unwrap();
    history
        .observe_remote(vec![root.clone(), next_b.clone()])
        .unwrap();
    let a = history.plan("game_a", Some(&"a".repeat(64))).unwrap();
    assert_eq!(a.action, SyncAction::Identical);
    assert_eq!(a.heads, heads(&root));
    assert_eq!(history.plan("game_b", None).unwrap().heads, heads(&next_b));
    let same_a = revision(&route, &[&root], &[("game_a", 'a')], '3');
    let another_a = revision(&route, &[&root], &[("game_a", 'a')], '4');
    history
        .observe_remote(vec![root, next_b, same_a, another_a])
        .unwrap();
    let a = history.plan("game_a", Some(&"a".repeat(64))).unwrap();
    assert_eq!(a.action, SyncAction::Identical);
    assert_eq!(a.heads.len(), 2);
    history
        .record_verified(
            "game_a",
            &a.heads,
            &"a".repeat(64),
            &"a".repeat(64),
            &"a".repeat(64),
        )
        .unwrap();
}

#[test]
fn missing_ancestors_remote_removal_wrong_vault_and_required_groups_hold_without_mutation() {
    let route = route("folder_1");
    let root = revision(&route, &[], &[("game", 'a')], '1');
    let next = revision(&route, &[&root], &[("game", 'b')], '2');
    let mut empty = CloudHistory::new(&route).unwrap();
    assert!(matches!(
        empty.observe_remote(vec![next.clone()]),
        Err(CloudHistoryError::MissingParents)
    ));
    assert_eq!(empty.revision_count(), 0);
    let mut history = CloudHistory::new(&route).unwrap();
    history.observe_remote(vec![root.clone()]).unwrap();
    assert!(matches!(
        history.observe_remote(vec![next]),
        Err(CloudHistoryError::RollbackDetected)
    ));
    assert_eq!(history.revision_count(), 1);
    let other = revision(
        &super::tests::route("other_folder"),
        &[],
        &[("game", 'a')],
        '3',
    );
    assert!(matches!(
        history.observe_remote(vec![root.clone(), other]),
        Err(CloudHistoryError::IdentityChanged)
    ));
    let mut corrupt = root.clone();
    corrupt.body.targets.get_mut("game").unwrap().signature = "b".repeat(64);
    assert!(matches!(
        history.observe_remote(vec![root, corrupt]),
        Err(CloudHistoryError::InvalidRevision)
    ));
    let mut pair = snapshot(&[("dolphin:retrorewind", 'a'), ("companion:rating", 'b')]);
    pair.format_schema = 2;
    pair.required_groups.push(SnapshotGroup {
        kind: "retro_rewind_profile_rating".into(),
        targets: vec!["dolphin:retrorewind".into(), "companion:rating".into()],
    });
    let node = CloudRevision::from_snapshot(
        &route,
        &receipt(&route, &pair),
        &pair,
        BTreeSet::new(),
        "1".repeat(64),
    )
    .unwrap();
    let mut paired = CloudHistory::new(&route).unwrap();
    paired.observe_remote(vec![node]).unwrap();
    for id in ["dolphin:retrorewind", "companion:rating"] {
        assert!(matches!(
            paired.plan(id, None),
            Err(CloudHistoryError::RequiredGroup)
        ));
    }
}

#[test]
fn encrypted_revision_is_private_tamper_evident_and_portable_between_routes_for_the_same_vault() {
    let route = route("folder_1");
    let node = revision(&route, &[], &[("custom:private_game", 'a')], '1');
    let first = node.encrypt(&route, KEY).unwrap();
    let second = node.encrypt(&route, KEY).unwrap();
    assert_ne!(first, second);
    assert!(
        !first
            .windows(b"custom:private_game".len())
            .any(|part| part == b"custom:private_game")
    );
    let same = super::tests::route("folder_1");
    assert_ne!(same.id(), route.id());
    assert_eq!(
        CloudRevision::decrypt(&first, &same, KEY).unwrap().id(),
        node.id()
    );
    for offset in [8, 24, HEADER, first.len() - 1] {
        let mut bad = first.clone();
        bad[offset] ^= 1;
        assert!(CloudRevision::decrypt(&bad, &route, KEY).is_err());
    }
    for end in [0, 8, HEADER, first.len() - 1] {
        assert!(CloudRevision::decrypt(&first[..end], &route, KEY).is_err());
    }
    assert!(CloudRevision::decrypt(&first, &super::tests::route("other_folder"), KEY).is_err());
    assert!(CloudRevision::decrypt(&first, &route, &[b'b'; 64]).is_err());
    let mut old = snapshot(&[("game", 'a')]);
    old.targets[0].content_signature.clear();
    assert!(matches!(
        CloudRevision::from_snapshot(
            &route,
            &receipt(&route, &old),
            &old,
            BTreeSet::new(),
            "1".repeat(64)
        ),
        Err(CloudHistoryError::LegacySnapshot)
    ));
}

#[test]
fn encrypted_profile_retains_observed_graph_baselines_keys_and_rejects_rewinds() {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).unwrap();
    let name: String = random.iter().map(|v| format!("{v:02x}")).collect();
    let directory = std::env::temp_dir().join(format!("saveborne-history-fixture-{name}"));
    std::fs::create_dir(&directory).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let key = config.backup_key().unwrap();
    let route = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
        .unwrap();
    let mut history = config.cloud_history(route.id()).unwrap();
    let root = revision(&route, &[], &[("game", 'a')], '1');
    history.observe_remote(vec![root.clone()]).unwrap();
    history
        .record_verified(
            "game",
            &heads(&root),
            &"a".repeat(64),
            &"a".repeat(64),
            &"a".repeat(64),
        )
        .unwrap();
    let mut stale = history.clone();
    config.set_cloud_history(route.id(), &history).unwrap();
    let next = revision(&route, &[&root], &[("game", 'b')], '2');
    history.observe_remote(vec![root, next.clone()]).unwrap();
    stale.revisions = history.revisions.clone();
    history
        .record_verified(
            "game",
            &heads(&next),
            &"b".repeat(64),
            &"b".repeat(64),
            &"b".repeat(64),
        )
        .unwrap();
    config.set_cloud_history(route.id(), &history).unwrap();
    assert!(config.set_cloud_history(route.id(), &stale).is_err());
    let store = ConfigurationStore::open(&directory).unwrap();
    let profile_key = [b'1'; 64];
    store.save(&config, &profile_key, None).unwrap();
    let (loaded, _) = store.load(&profile_key).unwrap().unwrap();
    let restored = loaded.cloud_history(route.id()).unwrap();
    assert_eq!(restored.revision_count(), 2);
    assert_eq!(
        restored.plan("game", Some(&"c".repeat(64))).unwrap().action,
        SyncAction::Send
    );
    assert!(loaded.backup_key().unwrap().as_slice() == key.as_slice());
    let expected = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(directory.file_name().unwrap());
    assert_eq!(std::fs::canonicalize(&directory).unwrap(), expected);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn production_revision_constructor_uses_authenticated_snapshot_not_plaintext_history_record() {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).unwrap();
    let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let directory = std::env::temp_dir().join(format!("saveborne-cloud-capture-fixture-{name}"));
    std::fs::create_dir(&directory).unwrap();
    std::fs::create_dir(directory.join("saves")).unwrap();
    let source = directory.join("saves/slot.sav");
    let original = b"isolated synthetic game progress";
    std::fs::write(&source, original).unwrap();
    let cancel = AtomicBool::new(false);
    let source = crate::BackupSource {
        id: "custom:fixture".into(),
        name: "Fixture".into(),
        emulator: "Fixture".into(),
        kind: "FILE".into(),
        path: source,
        enabled: true,
        rating_companion: None,
        paired_store: None,
    };
    let snapshot = crate::create_local_snapshot(
        &directory.join("store"),
        &[source.clone()],
        crate::SnapshotMetadata {
            created_at: "2026-12-03T00:00:00Z".into(),
            device: "Fixture".into(),
            app_version: "Test".into(),
        },
        KEY,
        &cancel,
    )
    .unwrap();
    let root = directory.join("store/snapshots").join(&snapshot.id);
    let encrypted = root.join("snapshot.enc");
    let checksum = root.join("snapshot.enc.sha256");
    let route = route("folder_1");
    let receipt = receipt(&route, &snapshot);
    let node = CloudRevision::from_verified_snapshot(
        &route,
        &receipt,
        &encrypted,
        &checksum,
        KEY,
        BTreeSet::new(),
        "1".repeat(64),
    )
    .unwrap();
    assert_eq!(
        node.body.targets["custom:fixture"].signature,
        crate::legacy_content_signature(&source, &cancel).unwrap()
    );
    std::fs::write(
        root.join("record.json"),
        b"invalid plaintext metadata must not become cloud history",
    )
    .unwrap();
    let same = CloudRevision::from_verified_snapshot(
        &route,
        &receipt,
        &encrypted,
        &checksum,
        KEY,
        BTreeSet::new(),
        "1".repeat(64),
    )
    .unwrap();
    assert_eq!(same.id(), node.id());
    let mut forged = snapshot.clone();
    forged.sha256 = "d".repeat(64);
    assert!(matches!(
        CloudRevision::from_verified_snapshot(
            &route,
            &super::tests::receipt(&route, &forged),
            &encrypted,
            &checksum,
            KEY,
            BTreeSet::new(),
            "1".repeat(64)
        ),
        Err(CloudHistoryError::SnapshotMismatch)
    ));
    assert_eq!(std::fs::read(&source.path).unwrap(), original);
    let expected = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(directory.file_name().unwrap());
    assert_eq!(std::fs::canonicalize(&directory).unwrap(), expected);
    std::fs::remove_dir_all(directory).unwrap();
}

#[test]
fn metadata_limits_fail_before_replacing_observed_history() {
    let route = route("folder_1");
    let root = revision(&route, &[], &[("game", 'a')], '1');
    let mut history = CloudHistory::new(&route).unwrap();
    history.observe_remote(vec![root.clone()]).unwrap();
    assert!(matches!(
        history.observe_remote(vec![root.clone(); NODES + 1]),
        Err(CloudHistoryError::HistoryLimit)
    ));
    let mut remote = vec![root.clone()];
    for index in 0..128 {
        let mut node = root.clone();
        node.body.device = format!("{index:064x}");
        node.body.targets = (0..100)
            .map(|id| {
                (
                    format!("custom:slot-{id:04}"),
                    Target {
                        kind: "FILE".into(),
                        signature: "a".repeat(64),
                        source_modified_unix:None,
                    },
                )
            })
            .collect();
        node.id = body_id(&node.body).unwrap();
        remote.push(node);
    }
    assert!(matches!(
        history.observe_remote(remote),
        Err(CloudHistoryError::HistoryLimit)
    ));
    assert_eq!(history.revision_count(), 1);
    assert_eq!(history.frontier(), heads(&root));
}


#[test]
fn library_recovery_hints_distinguish_direct_versions_from_possible_channels() {
    let route = route("library_hint");
    let mut history = CloudHistory::new(&route).unwrap();
    let disc = "dolphin-wii:00010000524D4350";
    let channel = "dolphin-wii:00010004524D4350";
    let first = revision(&route, &[], &[(channel, 'a')], '1');
    let rows = || vec![
        serde_json::json!({"id":channel}),
        serde_json::json!({"id":disc,"title_id":"RMCP01","emulator":"Dolphin","save_available":false}),
        serde_json::json!({"id":disc,"title_id":"RMCE01","emulator":"Dolphin","save_available":false}),
        serde_json::json!({"id":disc,"title_id":"RMCP01","emulator":"Dolphin","save_available":true}),
        serde_json::json!({"id":"unrelated"}),
    ];
    let mut library = rows();
    history.annotate_library_versions(&mut library);
    assert_eq!(library, rows());
    history.observe_remote(vec![first.clone()]).unwrap();
    history.annotate_library_versions(&mut library);
    assert_eq!(library[0]["cached_cloud_versions"], 1);
    assert_eq!(library[1]["possible_cloud_channel"], true);
    assert!(library[1]["cached_cloud_versions"].is_null());
    assert_eq!(library[2..], rows()[2..]);
    let second = revision(&route, &[&first], &[(channel, 'b')], '2');
    let direct = revision(&route, &[], &[(disc, 'c')], '3');
    history.observe_remote(vec![first, second, direct]).unwrap();
    let mut library = rows();
    history.annotate_library_versions(&mut library);
    assert_eq!(library[0]["cached_cloud_versions"], 2);
    assert_eq!(library[1]["cached_cloud_versions"], 1);
    assert!(library[1]["possible_cloud_channel"].is_null());
}

#[test]
fn wii_channel_review_keeps_the_real_revision_identity_and_prefers_direct_saves() {
    let route = route("disc_review");
    let mut history = CloudHistory::new(&route).unwrap();
    let disc = "dolphin-wii:00010000524D4350";
    let channel = "dolphin-wii:00010004524D4350";
    let installed = revision(&route, &[], &[(channel, 'a')], '1');
    history.observe_remote(vec![installed.clone()]).unwrap();
    let before = serde_json::to_value(&history).unwrap();
    let page = history.versions_for_library(disc, Some("RMCP01"), 0, None).unwrap();
    assert_eq!(page.target_id, channel);
    assert_eq!(page.versions[0].revision_id, installed.id());
    assert_eq!(page.expected_heads[channel], heads(&installed));
    assert!(!page.expected_heads.contains_key(disc));
    assert!(history.revision_for_review(disc, installed.id()).is_err());
    assert!(history.revision_for_review(channel, installed.id()).is_ok());
    for candidate in [None, Some("RMCE01"), Some("RMCP"), Some("RMCP!?")] {
        let page = history.versions_for_library(disc, candidate, 0, None).unwrap();
        assert_eq!(page.target_id, disc);
        assert!(page.versions.is_empty());
    }
    assert_eq!(serde_json::to_value(&history).unwrap(), before);
    let ordinary = revision(&route, &[], &[(disc, 'b')], '2');
    history.observe_remote(vec![installed, ordinary.clone()]).unwrap();
    let page = history.versions_for_library(disc, Some("RMCP01"), 0, None).unwrap();
    assert_eq!(page.target_id, disc);
    assert_eq!(page.total, 1);
    assert_eq!(page.versions[0].revision_id, ordinary.id());
}
