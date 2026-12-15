//! Durable session policy. No spawning, process polling, transfer or save writes.
//! The hosting adapters must supply verified transfer/capture results; a readonly
//! comparison is not a successful pre-play synchronization receipt.
use crate::{LocalSnapshot, SyncDestination};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GamePhase {
    BeforePlay,
    LaunchReady,
    Launching,
    Playing,
    WaitingForStableSaves,
    PendingSync,
    Syncing,
    Completed,
    ReviewRequired,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfflinePlayPolicy {
    Hold,
    AllowPlayAndQueue,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionCheck {
    Verified,
    DestinationUnavailable,
    Conflict,
    ValidationFailed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeAction {
    CheckBeforePlay,
    InspectProcesses,
    VerifyRevisionAndDestination,
    ReconcileTransferReceipt,
    NoAutomaticAction,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameLifecycleError {
    InvalidRecord,
    InvalidTransition,
    SnapshotMismatch,
    PeerMissing,
    DestinationMismatch,
    Capacity,
    RandomUnavailable,
}

fn hex(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|v| v.is_ascii_hexdigit())
}
fn text(text: &str) -> bool {
    !text.is_empty() && text.len() <= 1024 && !text.chars().any(char::is_control)
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameSessionRecord {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    local_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_source_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source_policy_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch_binding_fingerprint: Option<String>,
    id: String,
    binding: String,
    targets: Vec<String>,
    #[serde(alias = "peer")]
    destination: Option<SyncDestination>,
    policy: OfflinePlayPolicy,
    phase: GamePhase,
    offline_before_play: bool,
    exit_code: Option<i32>,
    revision: Option<String>,
}
impl GameSessionRecord {
    pub fn new(
        binding: String,
        targets: Vec<String>,
        peer: Option<String>,
        policy: OfflinePlayPolicy,
    ) -> Result<Self, GameLifecycleError> {
        Self::for_destination(
            binding,
            targets,
            peer.map(|trusted_key| SyncDestination::Peer { trusted_key }),
            policy,
        )
    }
    pub fn for_destination(
        binding: String,
        targets: Vec<String>,
        destination: Option<SyncDestination>,
        policy: OfflinePlayPolicy,
    ) -> Result<Self, GameLifecycleError> {
        let mut nonce = [0u8; 16];
        getrandom::getrandom(&mut nonce).map_err(|_| GameLifecycleError::RandomUnavailable)?;
        let result = Self {
            local_only: false,
            runtime_source_fingerprint: None,
            source_policy_fingerprint: None,
            launch_binding_fingerprint: None,
            id: nonce.iter().map(|b| format!("{b:02x}")).collect(),
            binding,
            targets,
            destination,
            policy,
            phase: GamePhase::BeforePlay,
            offline_before_play: false,
            exit_code: None,
            revision: None,
        };
        result.validate()?;
        Ok(result)
    }
    fn validate(&self) -> Result<(), GameLifecycleError> {
        if self
            .runtime_source_fingerprint
            .as_ref()
            .is_some_and(|s| !hex(s, 64))
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        if self
            .source_policy_fingerprint
            .as_ref()
            .is_some_and(|s| !hex(s, 64))
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        let mut ids = HashSet::new();
        if self
            .launch_binding_fingerprint
            .as_ref()
            .is_some_and(|h| !hex(h, 64))
            || !hex(&self.id, 32)
            || !text(&self.binding)
            || self.targets.is_empty()
            || self.targets.len() > 5000
            || self.targets.iter().any(|id| !text(id) || !ids.insert(id))
            || self
                .destination
                .as_ref()
                .is_some_and(|destination| !destination.valid())
            || self
                .revision
                .as_ref()
                .is_some_and(|r| !crate::snapshot::snapshot_id_valid(r))
            || (matches!(
                self.phase,
                GamePhase::PendingSync | GamePhase::Syncing | GamePhase::Completed
            ) && self.revision.is_none())
            || (self.offline_before_play && self.policy != OfflinePlayPolicy::AllowPlayAndQueue && !self.local_only)
            || (self.local_only && (!matches!(self.destination,Some(SyncDestination::Cloud{..})) || matches!(self.phase,GamePhase::PendingSync|GamePhase::Syncing|GamePhase::Completed)))
            || (self.phase == GamePhase::Completed && self.destination.is_none())
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        let valid_phase = match self.phase {
            GamePhase::BeforePlay => {
                self.revision.is_none() && self.exit_code.is_none() && !self.offline_before_play
            }
            GamePhase::LaunchReady | GamePhase::Launching | GamePhase::Playing => {
                self.revision.is_none()
                    && self.exit_code.is_none()
                    && (self.destination.is_some() || self.offline_before_play)
            }
            GamePhase::WaitingForStableSaves => self.revision.is_none() && self.exit_code.is_some(),
            GamePhase::PendingSync | GamePhase::Syncing | GamePhase::Completed => {
                self.revision.is_some() && self.exit_code == Some(0)
            }
            GamePhase::ReviewRequired => true,
        };
        if !valid_phase {
            return Err(GameLifecycleError::InvalidRecord);
        }
        Ok(())
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn launch_binding_fingerprint(&self) -> Option<&str> {
        self.launch_binding_fingerprint.as_deref()
    }
    pub fn source_policy_fingerprint(&self) -> Option<&str> {
        self.source_policy_fingerprint.as_deref()
    }
    pub fn runtime_source_fingerprint(&self) -> Option<&str> {
        self.runtime_source_fingerprint.as_deref()
    }
    fn bind_runtime_sources(&mut self, fingerprint: String) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::BeforePlay
            || self.runtime_source_fingerprint.is_some()
            || !hex(&fingerprint, 64)
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        self.runtime_source_fingerprint = Some(fingerprint);
        Ok(())
    }
    pub(crate) fn bind_source_policy(
        &mut self,
        fingerprint: String,
    ) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::BeforePlay
            || self.source_policy_fingerprint.is_some()
            || !hex(&fingerprint, 64)
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        self.source_policy_fingerprint = Some(fingerprint);
        Ok(())
    }
    pub(crate) fn bind_launch_fingerprint(
        &mut self,
        fingerprint: String,
    ) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::BeforePlay
            || self.launch_binding_fingerprint.is_some()
            || !hex(&fingerprint, 64)
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        self.launch_binding_fingerprint = Some(fingerprint);
        Ok(())
    }
    pub fn binding_id(&self) -> &str {
        &self.binding
    }
    pub fn target_ids(&self) -> &[String] {
        &self.targets
    }
    pub fn peer_key(&self) -> Option<&str> {
        match self.destination.as_ref() {
            Some(SyncDestination::Peer { trusted_key }) => Some(trusted_key.as_str()),
            _ => None,
        }
    }
    pub fn destination(&self) -> Option<&SyncDestination> {
        self.destination.as_ref()
    }
    pub fn offline_policy(&self) -> OfflinePlayPolicy {
        self.policy
    }
    pub fn phase(&self) -> GamePhase {
        self.phase
    }
    pub(crate) fn local_only(&self)->bool{self.local_only}
    // Local-only captures deliberately never become cloud completions.
    // Older profiles encode both successful offline play and interruptions
    // as ReviewRequired. Only an attached capture after a clean exit is done.
    pub(crate) fn finished_local_capture(&self) -> bool {
        self.local_only()
            && self.phase == GamePhase::ReviewRequired
            && self.exit_code == Some(0)
            && self.revision.is_some()
            && self.runtime_source_fingerprint.is_some()
    }
    pub(crate) fn approve_local_only(&mut self)->Result<(),GameLifecycleError>{
        if self.phase!=GamePhase::BeforePlay || !matches!(self.destination,Some(SyncDestination::Cloud{..})){return Err(GameLifecycleError::InvalidTransition);}
        self.local_only=true;Ok(())
    }
    pub fn revision(&self) -> Option<&str> {
        self.revision.as_deref()
    }
    pub fn after_preplay(&mut self, check: SessionCheck) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::BeforePlay {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.phase = match check {
            SessionCheck::Verified if self.destination.is_some() => GamePhase::LaunchReady,
            SessionCheck::DestinationUnavailable
                if self.policy == OfflinePlayPolicy::AllowPlayAndQueue || self.local_only =>
            {
                self.offline_before_play = true;
                GamePhase::LaunchReady
            }
            _ => GamePhase::ReviewRequired,
        };
        Ok(())
    }
    /// Persist Launching BEFORE asking a platform adapter to spawn the game.
    pub fn launch_requested(&mut self) -> Result<(), GameLifecycleError> {
        self.transition(GamePhase::LaunchReady, GamePhase::Launching)
    }
    pub fn game_started(&mut self) -> Result<(), GameLifecycleError> {
        self.transition(GamePhase::Launching, GamePhase::Playing)
    }
    pub fn launch_failed(&mut self) -> Result<(), GameLifecycleError> {
        self.transition(GamePhase::Launching, GamePhase::ReviewRequired)
    }
    pub(crate) fn hold_unstarted(&mut self)->Result<(),GameLifecycleError>{if !matches!(self.phase,GamePhase::BeforePlay|GamePhase::LaunchReady){return Err(GameLifecycleError::InvalidTransition);}self.phase=GamePhase::ReviewRequired;Ok(())}
    pub(crate) fn hold_interrupted_capture(&mut self)->Result<(),GameLifecycleError>{if self.phase!=GamePhase::WaitingForStableSaves{return Err(GameLifecycleError::InvalidTransition);}self.phase=GamePhase::ReviewRequired;Ok(())}
    pub fn observation_failed(&mut self) -> Result<(), GameLifecycleError> {
        if !matches!(self.phase, GamePhase::Launching | GamePhase::Playing) {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.phase = GamePhase::ReviewRequired;
        Ok(())
    }
    /// Caller must verify the entire relevant tree/session, not only launcher exit.
    pub fn game_tree_exited(&mut self, exit_code: i32) -> Result<(), GameLifecycleError> {
        self.transition(GamePhase::Playing, GamePhase::WaitingForStableSaves)?;
        self.exit_code = Some(exit_code);
        Ok(())
    }
    /// Supply an immutable committed snapshot AFTER stability/process checks.
    /// Metadata matching alone is not capture validation; the capture adapter
    /// must obtain this from the verified local snapshot store, never user JSON.
    pub fn snapshot_ready(&mut self, snapshot: &LocalSnapshot) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::WaitingForStableSaves {
            return Err(GameLifecycleError::InvalidTransition);
        }
        let ids = snapshot
            .targets
            .iter()
            .map(|t| t.id.as_str())
            .collect::<HashSet<_>>();
        let mut expected = self
            .targets
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        if snapshot.required_groups.len() > 1000 {
            return Err(GameLifecycleError::SnapshotMismatch);
        }
        // Preserve complete required companion groups without introducing
        // emulator/path-specific rules into the session state machine.
        loop {
            let before = expected.len();
            for group in &snapshot.required_groups {
                if group
                    .targets
                    .iter()
                    .any(|id| expected.contains(id.as_str()))
                {
                    expected.extend(group.targets.iter().map(String::as_str));
                }
            }
            if expected.len() > 5000 {
                return Err(GameLifecycleError::SnapshotMismatch);
            }
            if expected.len() == before {
                break;
            }
        }
        if !crate::snapshot::snapshot_id_valid(&snapshot.id)
            || !hex(&snapshot.sha256, 64)
            || snapshot.skipped_targets != 0
            || snapshot.encrypted_bytes == 0
            || !matches!(snapshot.format_schema, 1 | 2)
            || (snapshot.format_schema == 1 && !snapshot.required_groups.is_empty())
            || ids.len() != snapshot.targets.len()
            || ids != expected
        {
            return Err(GameLifecycleError::SnapshotMismatch);
        }
        self.revision = Some(snapshot.id.clone());
        self.phase = if self.exit_code == Some(0) && !self.local_only {
            GamePhase::PendingSync
        } else {
            GamePhase::ReviewRequired
        };
        Ok(())
    }
    pub fn begin_sync(&mut self, current_peer: &str) -> Result<(), GameLifecycleError> {
        if self.peer_key() != Some(current_peer) {
            return Err(GameLifecycleError::PeerMissing);
        }
        self.transition(GamePhase::PendingSync, GamePhase::Syncing)
    }
    pub fn begin_sync_for(
        &mut self,
        destination: &SyncDestination,
    ) -> Result<(), GameLifecycleError> {
        if !destination.valid() || self.destination.as_ref() != Some(destination) {
            return Err(GameLifecycleError::DestinationMismatch);
        }
        self.transition(GamePhase::PendingSync, GamePhase::Syncing)
    }
    pub fn finish_sync(&mut self, check: SessionCheck) -> Result<(), GameLifecycleError> {
        if self.phase != GamePhase::Syncing {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.phase = match check {
            SessionCheck::Verified => GamePhase::Completed,
            SessionCheck::DestinationUnavailable => GamePhase::PendingSync,
            _ => GamePhase::ReviewRequired,
        };
        Ok(())
    }
    pub fn resume_action(&self) -> ResumeAction {
        match self.phase {
            GamePhase::BeforePlay | GamePhase::LaunchReady => ResumeAction::CheckBeforePlay,
            GamePhase::Launching | GamePhase::Playing | GamePhase::WaitingForStableSaves => {
                ResumeAction::InspectProcesses
            }
            GamePhase::PendingSync => ResumeAction::VerifyRevisionAndDestination,
            GamePhase::Syncing => ResumeAction::ReconcileTransferReceipt,
            _ => ResumeAction::NoAutomaticAction,
        }
    }
    fn transition(
        &mut self,
        before: GamePhase,
        after: GamePhase,
    ) -> Result<(), GameLifecycleError> {
        if self.phase != before {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.phase = after;
        Ok(())
    }
}
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GameSessions(BTreeMap<String, GameSessionRecord>);
impl GameSessions {
    pub(crate) const LIMIT: usize = 128;
    /// A ROM-only launch has no source plan until its owned tree exits. This
    /// narrow transition never permits replanning an existing save session.
    pub(crate) fn bind_first_save_sources(&mut self,id:&str,fingerprint:String)->Result<GameSessionRecord,GameLifecycleError>{
        let record=self.0.get_mut(id).ok_or(GameLifecycleError::InvalidRecord)?;
        if record.phase!=GamePhase::WaitingForStableSaves || record.runtime_source_fingerprint.is_some() || !hex(&fingerprint,64){return Err(GameLifecycleError::InvalidRecord)}
        record.runtime_source_fingerprint=Some(fingerprint);Ok(record.clone())
    }
    pub(crate) fn retarget_first_save(
        &mut self,expected:&GameSessionRecord,previous:&crate::LaunchBinding,
        next:&crate::LaunchBinding,policy:String,
    )->Result<GameSessionRecord,GameLifecycleError>{
        let record=self.0.get_mut(expected.id()).ok_or(GameLifecycleError::InvalidRecord)?;
        if record!=expected || record.phase!=GamePhase::WaitingForStableSaves ||
            record.exit_code.is_none() || record.revision.is_some() ||
            record.runtime_source_fingerprint.is_some() || !hex(&policy,64) ||
            record.source_policy_fingerprint.is_none() || next.target_ids().len()!=1 {
            return Err(GameLifecycleError::InvalidRecord);
        }
        previous.verify_session_identity(record).map_err(|_|GameLifecycleError::InvalidRecord)?;
        let approved=previous.retarget_single(next.target_ids()[0].clone()).map_err(|_|GameLifecycleError::InvalidRecord)?;
        let fingerprint=next.fingerprint().map_err(|_|GameLifecycleError::InvalidRecord)?;
        if approved.fingerprint().map_err(|_|GameLifecycleError::InvalidRecord)?!=fingerprint {
            return Err(GameLifecycleError::InvalidRecord);
        }
        let mut updated=record.clone();
        updated.targets=next.target_ids().to_vec();
        updated.launch_binding_fingerprint=Some(fingerprint);
        updated.source_policy_fingerprint=Some(policy);
        updated.validate()?;
        next.verify_session_identity(&updated).map_err(|_|GameLifecycleError::InvalidRecord)?;
        *record=updated;
        Ok(record.clone())
    }
    pub(crate) fn bind_runtime_sources(
        &mut self,
        id: &str,
        fingerprint: String,
    ) -> Result<GameSessionRecord, GameLifecycleError> {
        let record = self
            .0
            .get_mut(id)
            .ok_or(GameLifecycleError::InvalidRecord)?;
        record.bind_runtime_sources(fingerprint)?;
        Ok(record.clone())
    }
    pub(crate) fn release_preplay(&mut self, expected: &GameSessionRecord) -> Result<(), GameLifecycleError> {
        if expected.phase != GamePhase::BeforePlay || self.get(expected.id()) != Some(expected)
            || expected.revision.is_some() || expected.exit_code.is_some()
            || expected.runtime_source_fingerprint.is_none()
        {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.0.remove(expected.id());
        Ok(())
    }

    pub(crate) fn release_replaced_upload(&mut self, expected: &GameSessionRecord) -> Result<(), GameLifecycleError> {
        if !matches!(expected.phase, GamePhase::PendingSync | GamePhase::Syncing)
            || expected.exit_code != Some(0) || expected.revision.is_none()
            || self.get(expected.id()) != Some(expected)
        {
            return Err(GameLifecycleError::InvalidTransition);
        }
        self.0.remove(expected.id());
        Ok(())
    }

    // Only the trusted first-save scan may retire a clean, empty launch.
    pub(crate) fn finish_empty_first_play(
        &mut self, expected: &GameSessionRecord,
    ) -> Result<bool, GameLifecycleError> {
        let record = self.0.get_mut(expected.id()).ok_or(GameLifecycleError::InvalidRecord)?;
        if record != expected || record.phase != GamePhase::WaitingForStableSaves
            || record.exit_code.is_none() || record.revision.is_some()
            || record.runtime_source_fingerprint.is_some()
        {
            return Err(GameLifecycleError::InvalidRecord);
        }
        if record.exit_code != Some(0) {
            record.hold_interrupted_capture()?;
            return Ok(false);
        }
        self.0.remove(expected.id());
        Ok(true)
    }

    // Reuse finished slots only. Immutable backup history lives separately.
    pub(crate) fn reserve_launch_slot(&mut self) -> Result<Option<String>, GameLifecycleError> {
        if self.0.len() < Self::LIMIT {
            return Ok(None);
        }
        let id = self.0.values()
            .find(|record| record.phase() == GamePhase::Completed || record.finished_local_capture())
            .ok_or(GameLifecycleError::Capacity)?
            .id().to_owned();
        self.0.remove(&id);
        Ok(Some(id))
    }

    pub(crate) fn prepare_resume(&mut self) {
        for record in self.0.values_mut() {
            if record.phase == GamePhase::LaunchReady {
                record.phase = GamePhase::BeforePlay;
                record.offline_before_play = false;
            }
        }
    }
    pub(crate) fn validate(&self) -> Result<(), GameLifecycleError> {
        if self.0.len() > Self::LIMIT {
            return Err(GameLifecycleError::Capacity);
        }
        for (id, record) in &self.0 {
            record.validate()?;
            if id != record.id() {
                return Err(GameLifecycleError::InvalidRecord);
            }
        }
        Ok(())
    }
    pub fn save(&mut self, record: GameSessionRecord) -> Result<(), GameLifecycleError> {
        record.validate()?;
        if let Some(previous) = self.0.get(record.id()) {
            if previous.local_only != record.local_only
                || previous.runtime_source_fingerprint != record.runtime_source_fingerprint
                || previous.source_policy_fingerprint != record.source_policy_fingerprint
                || previous.launch_binding_fingerprint != record.launch_binding_fingerprint
                || previous.binding != record.binding
                || previous.targets != record.targets
                || previous.destination != record.destination
                || previous.policy != record.policy
            {
                return Err(GameLifecycleError::InvalidRecord);
            }
            if previous == &record {
                return Ok(());
            }
            let allowed = match previous.phase {
                GamePhase::BeforePlay => matches!(
                    record.phase,
                    GamePhase::LaunchReady | GamePhase::ReviewRequired
                ),
                GamePhase::LaunchReady => matches!(record.phase,GamePhase::Launching|GamePhase::ReviewRequired),
                GamePhase::Launching => {
                    matches!(record.phase, GamePhase::Playing | GamePhase::ReviewRequired)
                }
                GamePhase::Playing => matches!(
                    record.phase,
                    GamePhase::WaitingForStableSaves | GamePhase::ReviewRequired
                ),
                GamePhase::WaitingForStableSaves => matches!(
                    record.phase,
                    GamePhase::PendingSync | GamePhase::ReviewRequired
                ),
                GamePhase::PendingSync => record.phase == GamePhase::Syncing,
                GamePhase::Syncing => matches!(
                    record.phase,
                    GamePhase::PendingSync | GamePhase::Completed | GamePhase::ReviewRequired
                ),
                _ => false,
            };
            if !allowed {
                return Err(GameLifecycleError::InvalidTransition);
            }
        }
        if !self.0.contains_key(record.id()) && self.0.len() >= Self::LIMIT {
            return Err(GameLifecycleError::Capacity);
        }
        self.0.insert(record.id.clone(), record);
        Ok(())
    }
    pub fn get(&self, id: &str) -> Option<&GameSessionRecord> {
        self.0.get(id)
    }
    // Only the protected reconnect list can authorize this transition.
    // Generic save() still rejects attempts to reopen arbitrary review records.
    pub(crate) fn resume_after_google_login(&mut self, id: &str) -> bool {
        let Some(record) = self.0.get_mut(id) else { return false };
        if record.phase != GamePhase::ReviewRequired || record.local_only
            || record.exit_code != Some(0) || record.revision.is_none()
            || record.runtime_source_fingerprint.is_none()
            || !matches!(record.destination, Some(SyncDestination::Cloud { .. }))
        {
            return false;
        }
        record.phase = GamePhase::PendingSync;
        true
    }
    pub(crate) fn approve_local_only(&mut self,id:&str)->Result<GameSessionRecord,GameLifecycleError>{
        let record=self.0.get_mut(id).ok_or(GameLifecycleError::InvalidRecord)?;
        record.approve_local_only()?;record.validate()?;Ok(record.clone())
    }
    pub fn iter(&self) -> impl Iterator<Item = &GameSessionRecord> {
        self.0.values()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ConfigurationStore, SaveborneConfiguration, SnapshotTarget};
    fn peer() -> String {
        format!("trusted:{}", "1".repeat(64))
    }
    fn new(policy: OfflinePlayPolicy) -> GameSessionRecord {
        GameSessionRecord::new(
            "game:fixture".into(),
            vec!["custom:fixture".into()],
            Some(peer()),
            policy,
        )
        .unwrap()
    }
    fn snapshot() -> LocalSnapshot {
        LocalSnapshot {
            schema: 1,
            id: "a".repeat(32),
            created_unix: 1,
            created_at: "fixture".into(),
            device: "fixture".into(),
            app_version: "fixture".into(),
            encrypted_bytes: 1,
            skipped_targets: 0,
            format_schema: 1,
            required_groups: vec![],
            sha256: "b".repeat(64),
            targets: vec![SnapshotTarget {
                id: "custom:fixture".into(),
                name: "Fixture".into(),
                emulator: "Fixture".into(),
                kind: "FILE".into(),
                content_signature: String::new(),
            }],
        }
    }
    #[test]
    fn launch_policy_never_treats_offline_permission_as_conflict_or_validation_approval() {
        for check in [SessionCheck::Conflict, SessionCheck::ValidationFailed] {
            let mut session = new(OfflinePlayPolicy::AllowPlayAndQueue);
            session.after_preplay(check).unwrap();
            assert_eq!(session.phase(), GamePhase::ReviewRequired);
            assert_eq!(
                session.launch_requested(),
                Err(GameLifecycleError::InvalidTransition)
            );
        }
        let mut held = new(OfflinePlayPolicy::Hold);
        held.after_preplay(SessionCheck::DestinationUnavailable)
            .unwrap();
        assert_eq!(held.phase(), GamePhase::ReviewRequired);
        let mut offline = new(OfflinePlayPolicy::AllowPlayAndQueue);
        offline
            .after_preplay(SessionCheck::DestinationUnavailable)
            .unwrap();
        offline.launch_requested().unwrap();
        offline.game_started().unwrap();
        assert_eq!(offline.phase(), GamePhase::Playing);
        assert_eq!(
            offline.begin_sync(&peer()),
            Err(GameLifecycleError::InvalidTransition)
        );
    }
    #[test]
    fn post_game_requires_capture_exact_targets_same_peer_and_verified_completion() {
        let mut session = new(OfflinePlayPolicy::Hold);
        session.after_preplay(SessionCheck::Verified).unwrap();
        session.launch_requested().unwrap();
        session.game_started().unwrap();
        assert_eq!(
            session.snapshot_ready(&snapshot()),
            Err(GameLifecycleError::InvalidTransition)
        );
        session.game_tree_exited(0).unwrap();
        let mut wrong = snapshot();
        wrong.targets[0].id = "custom:other".into();
        assert_eq!(
            session.snapshot_ready(&wrong),
            Err(GameLifecycleError::SnapshotMismatch)
        );
        session.snapshot_ready(&snapshot()).unwrap();
        assert_eq!(
            session.resume_action(),
            ResumeAction::VerifyRevisionAndDestination
        );
        assert_eq!(
            session.begin_sync(&format!("trusted:{}", "2".repeat(64))),
            Err(GameLifecycleError::PeerMissing)
        );
        session.begin_sync(&peer()).unwrap();
        assert_eq!(
            session.resume_action(),
            ResumeAction::ReconcileTransferReceipt
        );
        session
            .finish_sync(SessionCheck::DestinationUnavailable)
            .unwrap();
        assert_eq!(session.phase(), GamePhase::PendingSync);
        session.begin_sync(&peer()).unwrap();
        session.finish_sync(SessionCheck::Verified).unwrap();
        assert_eq!(session.phase(), GamePhase::Completed);
        assert_eq!(session.revision(), Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        let mut crash = new(OfflinePlayPolicy::Hold);
        crash.after_preplay(SessionCheck::Verified).unwrap();
        crash.launch_requested().unwrap();
        crash.game_started().unwrap();
        crash.game_tree_exited(17).unwrap();
        crash.snapshot_ready(&snapshot()).unwrap();
        assert_eq!(crash.phase(), GamePhase::ReviewRequired);
        assert!(crash.revision().is_some());
        assert!(crash.begin_sync(&peer()).is_err());
        let mut grouped = new(OfflinePlayPolicy::Hold);
        grouped.after_preplay(SessionCheck::Verified).unwrap();
        grouped.launch_requested().unwrap();
        grouped.game_started().unwrap();
        grouped.game_tree_exited(0).unwrap();
        let mut pair = snapshot();
        pair.format_schema = 2;
        pair.required_groups.push(crate::SnapshotGroup {
            kind: "required-companion".into(),
            targets: vec!["custom:fixture".into(), "companion:fixture".into()],
        });
        assert_eq!(
            grouped.snapshot_ready(&pair),
            Err(GameLifecycleError::SnapshotMismatch)
        );
        pair.targets.push(SnapshotTarget {
            id: "companion:fixture".into(),
            name: "Companion".into(),
            emulator: "Fixture".into(),
            kind: "FILE".into(),
            content_signature: String::new(),
        });
        pair.skipped_targets = 1;
        assert_eq!(
            grouped.snapshot_ready(&pair),
            Err(GameLifecycleError::SnapshotMismatch)
        );
        pair.skipped_targets = 0;
        grouped.snapshot_ready(&pair).unwrap();
        assert_eq!(grouped.phase(), GamePhase::PendingSync);
    }
    #[test]
    fn cloud_selection_does_not_redirect_pending_sessions_and_old_peer_records_still_load() {
        let mut config = SaveborneConfiguration::fresh().unwrap();
        let key_before = config.backup_key().unwrap();
        let drive = config
            .create_cloud_route(
                "google-drive".into(),
                "account-one".into(),
                "vault-one".into(),
            )
            .unwrap();
        let again = config
            .create_cloud_route(
                "google-drive".into(),
                "account-one".into(),
                "vault-one".into(),
            )
            .unwrap();
        assert_eq!(drive.id(), again.id());
        let original = SyncDestination::Cloud {
            route_id: drive.id().into(),
        };
        config
            .select_sync_destination(Some(original.clone()))
            .unwrap();
        let mut session = GameSessionRecord::for_destination(
            "game:cloud-fixture".into(),
            vec!["custom:fixture".into()],
            config.selected_sync_destination().unwrap(),
            OfflinePlayPolicy::Hold,
        )
        .unwrap();
        session.after_preplay(SessionCheck::Verified).unwrap();
        session.launch_requested().unwrap();
        session.game_started().unwrap();
        session.game_tree_exited(0).unwrap();
        session.snapshot_ready(&snapshot()).unwrap();
        let other = config
            .create_cloud_route(
                "provider-b".into(),
                "account-two".into(),
                "vault-two".into(),
            )
            .unwrap();
        let selected = SyncDestination::Cloud {
            route_id: other.id().into(),
        };
        config
            .select_sync_destination(Some(selected.clone()))
            .unwrap();
        assert_eq!(
            session.begin_sync_for(&selected),
            Err(GameLifecycleError::DestinationMismatch)
        );
        assert!(session.destination() == Some(&original));
        session.begin_sync_for(&original).unwrap();
        session
            .finish_sync(SessionCheck::DestinationUnavailable)
            .unwrap();
        assert!(config.cloud_route(drive.id()).unwrap().is_some());
        assert!(config.backup_key().unwrap().as_slice() == key_before.as_slice());
        let unknown = SyncDestination::Cloud {
            route_id: "f".repeat(32),
        };
        assert!(config.select_sync_destination(Some(unknown)).is_err());
        assert!(config.selected_sync_destination().unwrap() == Some(selected));
        let old = new(OfflinePlayPolicy::Hold);
        let mut legacy = serde_json::to_value(&old).unwrap();
        legacy.as_object_mut().unwrap().remove("destination");
        legacy["peer"] = serde_json::json!(peer());
        let migrated: GameSessionRecord = serde_json::from_value(legacy).unwrap();
        assert_eq!(migrated.peer_key(), Some(peer().as_str()));
        assert!(
            serde_json::to_value(migrated)
                .unwrap()
                .get("peer")
                .is_none()
        );
    }
    #[test]
    fn encrypted_restart_rechecks_launch_readiness_and_never_redirects_or_rewinds_a_session() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "saveborne-lifecycle-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let mut config = SaveborneConfiguration::fresh().unwrap();
        let key = [b'1'; 64];
        let store = ConfigurationStore::open(&root).unwrap();
        let mut session = new(OfflinePlayPolicy::Hold);
        let mut records = GameSessions::default();
        records.save(session.clone()).unwrap();
        session.after_preplay(SessionCheck::Verified).unwrap();
        records.save(session.clone()).unwrap();
        config.set_game_sessions(&records).unwrap();
        let revision = store.save(&config, &key, None).unwrap();
        let (mut loaded, _) = store.load(&key).unwrap().unwrap();
        let resumed = loaded.game_sessions().unwrap();
        let mut ready = resumed.get(session.id()).unwrap().clone();
        assert_eq!(ready.phase(), GamePhase::BeforePlay);
        assert!(ready.launch_requested().is_err());
        session.launch_requested().unwrap();
        records.save(session.clone()).unwrap();
        session.game_started().unwrap();
        records.save(session.clone()).unwrap();
        loaded.set_game_sessions(&records).unwrap();
        store.save(&loaded, &key, Some(&revision)).unwrap();
        let recovered = store
            .load(&key)
            .unwrap()
            .unwrap()
            .0
            .game_sessions()
            .unwrap();
        assert_eq!(
            recovered.get(session.id()).unwrap().resume_action(),
            ResumeAction::InspectProcesses
        );
        let mut forged = session.clone();
        forged.binding = "another game".into();
        assert_eq!(records.save(forged), Err(GameLifecycleError::InvalidRecord));
        let mut stale = session.clone();
        stale.phase = GamePhase::Launching;
        assert_eq!(
            records.save(stale),
            Err(GameLifecycleError::InvalidTransition)
        );
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(root.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&root).unwrap(), expected);
        std::fs::remove_dir_all(root).unwrap();
    }
}
