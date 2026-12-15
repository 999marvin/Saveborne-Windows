use super::tests::{heads, receipt, revision, route, snapshot};
use super::*;
const FIRST: &str = "dolphin:retrorewind";
const SECOND: &str = "companion:rating";
fn group() -> SnapshotGroup {
    SnapshotGroup {
        kind: "retro_rewind_profile_rating".into(),
        targets: vec![FIRST.into(), SECOND.into()],
    }
}
fn signatures(a: char, b: char) -> BTreeMap<String, String> {
    BTreeMap::from([
        (FIRST.into(), a.to_string().repeat(64)),
        (SECOND.into(), b.to_string().repeat(64)),
    ])
}
fn pair(
    route: &CloudSyncRoute,
    parents: &[&CloudRevision],
    a: char,
    b: char,
    device: char,
) -> CloudRevision {
    let mut snapshot = snapshot(&[(FIRST, a), (SECOND, b)]);
    snapshot.format_schema = 2;
    snapshot.required_groups.push(group());
    CloudRevision::from_snapshot(
        route,
        &receipt(route, &snapshot),
        &snapshot,
        parents.iter().map(|p| p.id().to_owned()).collect(),
        device.to_string().repeat(64),
    )
    .unwrap()
}
fn encoded(history: &CloudHistory) -> Vec<u8> {
    serde_json::to_vec(history).unwrap()
}
#[test]
fn complete_group_has_one_source_and_single_or_partial_operations_stay_held() {
    let route = route("group_vault");
    let root = pair(&route, &[], 'a', 'b', '1');
    let mut history = CloudHistory::new(&route).unwrap();
    assert_eq!(
        history.plan_group(&group(), None).unwrap().action,
        SyncAction::NoSave
    );
    assert_eq!(
        history
            .plan_group(&group(), Some(&signatures('a', 'b')))
            .unwrap()
            .action,
        SyncAction::Send
    );
    history.observe_remote(vec![root.clone()]).unwrap();
    let receive = history.plan_group(&group(), None).unwrap();
    assert_eq!(receive.action, SyncAction::Receive);
    assert_eq!(receive.heads, heads(&root));
    assert_eq!(
        receive.source.unwrap().file_identity(),
        root.snapshot().file_identity()
    );
    let expected = signatures('a', 'b');
    assert_eq!(
        history
            .plan_group(&group(), Some(&expected))
            .unwrap()
            .action,
        SyncAction::Identical
    );
    for id in [FIRST, SECOND] {
        assert!(matches!(
            history.plan(id, Some(&expected[id])),
            Err(CloudHistoryError::RequiredGroup)
        ));
    }
    let partial = BTreeMap::from([(FIRST.into(), "a".repeat(64))]);
    let before = encoded(&history);
    assert!(matches!(
        history.plan_group(&group(), Some(&partial)),
        Err(CloudHistoryError::RequiredGroup)
    ));
    assert!(
        history
            .record_group_verified(&group(), &heads(&root), &expected, &expected, &partial)
            .is_err()
    );
    assert!(
        history
            .record_group_verified(&group(), &heads(&root), &partial, &partial, &partial)
            .is_err()
    );
    assert_eq!(encoded(&history), before);
    history
        .record_group_verified(&group(), &heads(&root), &expected, &expected, &expected)
        .unwrap();
    assert_eq!(history.baselines.len(), 2);
    assert_eq!(history.baselines[FIRST].heads, heads(&root));
    assert_eq!(history.baselines[SECOND].heads, heads(&root));
    let before = encoded(&history);
    history
        .record_group_verified(&group(), &heads(&root), &expected, &expected, &expected)
        .unwrap();
    assert_eq!(encoded(&history), before);
}
#[test]
fn vector_changes_send_or_receive_whole_groups_and_divergent_halves_conflict() {
    let route = route("group_vault");
    let root = pair(&route, &[], 'a', 'b', '1');
    let mut history = CloudHistory::new(&route).unwrap();
    history.observe_remote(vec![root.clone()]).unwrap();
    let original = signatures('a', 'b');
    history
        .record_group_verified(&group(), &heads(&root), &original, &original, &original)
        .unwrap();
    assert_eq!(
        history
            .plan_group(&group(), Some(&signatures('c', 'b')))
            .unwrap()
            .action,
        SyncAction::Send
    );
    let remote = pair(&route, &[&root], 'a', 'd', '2');
    history
        .observe_remote(vec![root.clone(), remote.clone()])
        .unwrap();
    let plan = history.plan_group(&group(), Some(&original)).unwrap();
    assert_eq!(plan.action, SyncAction::Receive);
    assert_eq!(plan.heads, heads(&remote));
    let conflict = history
        .plan_group(&group(), Some(&signatures('c', 'b')))
        .unwrap();
    assert_eq!(conflict.action, SyncAction::Conflict);
    assert!(conflict.source.is_none());
    let before = encoded(&history);
    let updated = signatures('a', 'd');
    assert!(
        history
            .record_group_verified(&group(), &heads(&root), &updated, &updated, &updated)
            .is_err()
    );
    assert_eq!(encoded(&history), before);
    history
        .record_group_verified(&group(), &heads(&remote), &updated, &updated, &updated)
        .unwrap();
    assert_eq!(
        history.baselines[FIRST].heads,
        history.baselines[SECOND].heads
    );
}
#[test]
fn cloud_game_sync_copied_dates_cannot_discard_independent_changes_to_paired_stores() {
    let route = route("group_vault");
    let root = pair(&route, &[], 'a', 'b', '1');
    let mut history = CloudHistory::new(&route).unwrap();
    history.observe_remote(vec![root.clone()]).unwrap();
    let original = signatures('a', 'b');
    history.record_group_verified(&group(), &heads(&root), &original, &original, &original).unwrap();
    let mut remote = pair(&route, &[&root], 'a', 'd', '2');
    for target in remote.body.targets.values_mut() {
        target.source_modified_unix = Some(1_700_001_000);
    }
    remote.id = body_id(&remote.body).unwrap();
    history.observe_remote(vec![root, remote]).unwrap();
    let before = encoded(&history);
    // The local profile changed and the other device changed the rating.
    // Copying a directory can give all files the same newer or older time.
    for stamp in [1_700_000_000u64, 1_700_002_000] {
        let local = signatures('c', 'b');
        let targets = local.iter().map(|(id, signature)| {
            serde_json::from_value(serde_json::json!({
                "id":id, "name":id, "emulator":"Fixture", "kind":"FILE",
                "archive":"targets/test.tar.gz", "content_signature":signature,
                "source_modified_unix":stamp
            })).unwrap()
        }).collect::<Vec<_>>();
        let decision = crate::profile_cloud_sync::plan(&history, &targets, &[group()], &local).unwrap();
        assert_eq!(decision, SyncAction::Conflict);
    }
    assert_eq!(encoded(&history), before);
}

#[test]
fn concurrent_pairs_partial_children_and_changed_group_topology_cannot_select_a_winner() {
    let route = route("group_vault");
    let root = pair(&route, &[], 'a', 'b', '1');
    let left = pair(&route, &[&root], 'c', 'b', '2');
    let right = pair(&route, &[&root], 'a', 'd', '3');
    let mut history = CloudHistory::new(&route).unwrap();
    history
        .observe_remote(vec![root.clone(), left.clone(), right.clone()])
        .unwrap();
    let conflict = history
        .plan_group(&group(), Some(&signatures('c', 'b')))
        .unwrap();
    assert_eq!(conflict.action, SyncAction::Conflict);
    assert!(conflict.source.is_none());
    assert_eq!(
        conflict.heads,
        BTreeSet::from([left.id().into(), right.id().into()])
    );
    let partial = revision(&route, &[&left], &[(FIRST, 'e')], '4');
    history
        .observe_remote(vec![root.clone(), left, right, partial])
        .unwrap();
    assert_eq!(
        history.plan_group(&group(), None).unwrap().action,
        SyncAction::Conflict
    );
    let mut changed = group();
    changed.kind = "different_pairing".into();
    assert!(matches!(
        history.plan_group(&changed, None),
        Err(CloudHistoryError::RequiredGroup)
    ));
    let mut duplicate = group();
    duplicate.targets.push(FIRST.into());
    assert!(history.plan_group(&duplicate, None).is_err());
}
#[test]
fn ungrouped_legacy_heads_remain_readable_but_do_not_authorize_paired_operations() {
    let route = route("group_vault");
    let legacy = revision(&route, &[], &[(FIRST, 'a'), (SECOND, 'b')], '1');
    let mut history = CloudHistory::new(&route).unwrap();
    history.observe_remote(vec![legacy]).unwrap();
    assert_eq!(
        history.plan(FIRST, Some(&"a".repeat(64))).unwrap().action,
        SyncAction::Identical
    );
    assert!(matches!(
        history.plan_group(&group(), Some(&signatures('a', 'b'))),
        Err(CloudHistoryError::RequiredGroup)
    ));
}
