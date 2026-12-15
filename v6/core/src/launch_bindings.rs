//! Protected launch registrations. Steam/IPC receives only the opaque ID. No
//! spawning, shell interpolation, shortcut publishing or argument logging here.
use crate::discovery_fs::{checked_local_path, checked_metadata, checked_path_syntax};
use crate::{GameSessionRecord, OfflinePlayPolicy, SyncDestination};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchTracking {
    OwnedProcessTree,
    ExistingServiceHandoff,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchBindingError {
    Invalid,
    UnsafePath,
    MissingProgram,
    UnsupportedTracking,
    Disabled,
    Changed,
    UnboundSession,
    RandomUnavailable,
}
// Contains private arguments. Deliberately no Debug/Serialize on public input or
// binding. Only the private wire representation enters encrypted configuration.
pub struct LaunchBindingSpec {
    pub name: String,
    pub executable: String,
    pub arguments: Vec<String>,
    pub working_directory: String,
    pub targets: Vec<String>,
    pub destination: Option<SyncDestination>,
    pub offline_policy: OfflinePlayPolicy,
    pub tracking: LaunchTracking,
    pub enabled: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredLaunchBinding {
    schema: u32,
    id: String,
    name: String,
    executable: String,
    arguments: Vec<String>,
    working_directory: String,
    targets: Vec<String>,
    destination: Option<SyncDestination>,
    offline_policy: OfflinePlayPolicy,
    tracking: LaunchTracking,
    enabled: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    receive_before_play: bool,
}
fn is_false(value: &bool) -> bool { !*value }
impl StoredLaunchBinding {
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn validate(&self) -> Result<(), LaunchBindingError> {
        let text =
            |s: &str| !s.trim().is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control);
        let mut ids = BTreeSet::new();
        if self.schema != 1
            || self.receive_before_play && !matches!(&self.destination,Some(SyncDestination::Cloud{..}))
            || !binding_id(&self.id)
            || !text(&self.name)
            || self.executable.len() > 32768
            || self.working_directory.len() > 32768
            || self.arguments.len() > 256
            || self
                .arguments
                .iter()
                .any(|a| a.len() > 32768 || a.contains('\0'))
            || self.arguments.iter().map(|a| a.len() + 1).sum::<usize>() > 65536
            || self.targets.is_empty()
            || self.targets.len() > 5000
            || self.targets.iter().any(|id| !text(id) || !ids.insert(id))
            || self.destination.as_ref().is_some_and(|d| !d.valid())
        {
            return Err(LaunchBindingError::Invalid);
        }
        checked_path_syntax(Path::new(&self.executable))
            .map_err(|_| LaunchBindingError::UnsafePath)?;
        checked_path_syntax(Path::new(&self.working_directory))
            .map_err(|_| LaunchBindingError::UnsafePath)?;
        #[cfg(windows)]
        if !Path::new(&self.executable)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(LaunchBindingError::Invalid);
        }
        Ok(())
    }
}
pub(crate) fn binding_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub struct LaunchBinding(pub(crate) StoredLaunchBinding);
impl LaunchBinding {
    pub fn register(spec: LaunchBindingSpec) -> Result<Self, LaunchBindingError> {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).map_err(|_| LaunchBindingError::RandomUnavailable)?;
        let binding = Self::with_id(bytes.iter().map(|b| format!("{b:02x}")).collect(), spec)?;
        binding.verify_program()?;
        Ok(binding)
    }
    pub(crate) fn with_id(id: String, spec: LaunchBindingSpec) -> Result<Self, LaunchBindingError> {
        let binding = Self(StoredLaunchBinding {
            schema: 1,
            id,
            name: spec.name,
            executable: spec.executable,
            arguments: spec.arguments,
            working_directory: spec.working_directory,
            targets: spec.targets,
            destination: spec.destination,
            offline_policy: spec.offline_policy,
            tracking: spec.tracking,
            enabled: spec.enabled,
            receive_before_play: false,
        });
        binding.0.validate()?;
        Ok(binding)
    }
    pub fn id(&self) -> &str {
        &self.0.id
    }
    pub fn name(&self) -> &str {
        &self.0.name
    }
    pub fn target_ids(&self) -> &[String] {
        &self.0.targets
    }
    pub(crate) fn retarget_single(&self, target: String) -> Result<Self, LaunchBindingError> {
        if self.0.targets.len() != 1 { return Err(LaunchBindingError::Invalid); }
        let mut next = Self(self.0.clone());
        next.0.targets = vec![target];
        next.verify_program()?;
        Ok(next)
    }
    pub fn destination(&self) -> Option<&SyncDestination> {
        self.0.destination.as_ref()
    }
    pub fn enabled(&self) -> bool {
        self.0.enabled
    }
    pub fn receive_before_play(&self) -> bool { self.0.receive_before_play }
    pub(crate) fn set_receive_before_play(&mut self, value: bool) { self.0.receive_before_play=value; }
    pub fn tracking(&self) -> LaunchTracking {
        self.0.tracking
    }
    pub(crate) fn offline_policy(&self)->OfflinePlayPolicy{self.0.offline_policy}
    pub(crate) fn set_enabled(&mut self, enabled: bool) {
        self.0.enabled = enabled;
    }
    pub fn fingerprint(&self) -> Result<String, LaunchBindingError> {
        let bytes =
            Zeroizing::new(serde_json::to_vec(&self.0).map_err(|_| LaunchBindingError::Invalid)?);
        Ok(format!("{:x}", Sha256::digest(bytes.as_slice())))
    }
    pub(crate) fn verify_program(&self) -> Result<(), LaunchBindingError> {
        self.0.validate()?;
        let program = Path::new(&self.0.executable);
        let directory = Path::new(&self.0.working_directory);
        checked_local_path(program).map_err(|_| LaunchBindingError::UnsafePath)?;
        checked_local_path(directory).map_err(|_| LaunchBindingError::UnsafePath)?;
        let metadata = checked_metadata(program)
            .map_err(|_| LaunchBindingError::UnsafePath)?
            .filter(|m| m.is_file())
            .ok_or(LaunchBindingError::MissingProgram)?;
        if !checked_metadata(directory)
            .map_err(|_| LaunchBindingError::UnsafePath)?
            .is_some_and(|m| m.is_dir())
        {
            return Err(LaunchBindingError::MissingProgram);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(LaunchBindingError::MissingProgram);
            }
        }
        #[cfg(not(unix))]
        let _ = metadata;
        Ok(())
    }
    pub fn new_session(&self) -> Result<GameSessionRecord, LaunchBindingError> {
        if !self.0.enabled {
            return Err(LaunchBindingError::Disabled);
        }
        if self.0.tracking != LaunchTracking::OwnedProcessTree {
            return Err(LaunchBindingError::UnsupportedTracking);
        }
        self.verify_program()?;
        let mut record = GameSessionRecord::for_destination(
            self.0.id.clone(),
            self.0.targets.clone(),
            self.0.destination.clone(),
            self.0.offline_policy,
        )
        .map_err(|_| LaunchBindingError::Invalid)?;
        record
            .bind_launch_fingerprint(self.fingerprint()?)
            .map_err(|_| LaunchBindingError::Invalid)?;
        Ok(record)
    }
    /// Binding identity check only; this does not authorize launch. The host must
    /// also commit pre-play verification and the LaunchReady -> Launching lease.
    pub fn verify_session(&self, record: &GameSessionRecord) -> Result<(), LaunchBindingError> {
        self.verify_session_identity(record)?;
        self.verify_program()
    }
    pub(crate) fn verify_session_identity(
        &self,
        record: &GameSessionRecord,
    ) -> Result<(), LaunchBindingError> {
        if !self.0.enabled {
            return Err(LaunchBindingError::Disabled);
        }
        if self.0.tracking != LaunchTracking::OwnedProcessTree {
            return Err(LaunchBindingError::UnsupportedTracking);
        }
        let fingerprint = record
            .launch_binding_fingerprint()
            .ok_or(LaunchBindingError::UnboundSession)?;
        if record.binding_id() != self.id()
            || record.offline_policy() != self.0.offline_policy
            || record.target_ids() != self.target_ids()
            || record.destination() != self.destination()
            || fingerprint != self.fingerprint()?
        {
            return Err(LaunchBindingError::Changed);
        }
        Ok(())
    }
    // Future native executor borrows these only after verifying the stored
    // session fingerprint. Nothing is serialized back to Steam/notifications.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn command(&self) -> (&str, &[String], &str) {
        (
            &self.0.executable,
            &self.0.arguments,
            &self.0.working_directory,
        )
    }
}
#[cfg(test)]
mod tests;
