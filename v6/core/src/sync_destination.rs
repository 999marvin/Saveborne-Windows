//! Destination identity is independent of provider credentials and UI selection.
//! Pending revisions must never silently follow a changed account/vault/key.
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncDestination {
    Peer { trusted_key: String },
    Cloud { route_id: String },
}
impl SyncDestination {
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Peer { trusted_key } => trusted_key
                .strip_prefix("trusted:")
                .is_some_and(|s| hex(s, 64)),
            Self::Cloud { route_id } => hex(route_id, 32),
        }
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ModernDestination {
    Peer { trusted_key: String },
    Cloud { route_id: String },
}
#[derive(Deserialize)]
#[serde(untagged)]
enum StoredDestination {
    LegacyPeer(String),
    Modern(ModernDestination),
}
impl<'de> Deserialize<'de> for SyncDestination {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let destination = match StoredDestination::deserialize(deserializer)? {
            StoredDestination::LegacyPeer(trusted_key)
            | StoredDestination::Modern(ModernDestination::Peer { trusted_key }) => {
                Self::Peer { trusted_key }
            }
            StoredDestination::Modern(ModernDestination::Cloud { route_id }) => {
                Self::Cloud { route_id }
            }
        };
        if !destination.valid() {
            return Err(serde::de::Error::custom("Invalid sync destination"));
        }
        Ok(destination)
    }
}
fn hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|v| v.is_ascii_hexdigit())
}
fn identity(s: &str) -> bool {
    !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control)
}
/// Immutable non-credential descriptor; OAuth tokens belong in protected account
/// storage, not Steam launch options, notification arguments or session records.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CloudSyncRoute {
    id: String,
    provider: String,
    account_identity: String,
    vault_identity: String,
    key_context: String,
}
impl CloudSyncRoute {
    pub(crate) fn create(
        provider: String,
        account_identity: String,
        vault_identity: String,
        key_context: String,
    ) -> Result<Self, crate::ConfigurationError> {
        let mut bytes = [0u8; 16];
        getrandom::getrandom(&mut bytes).map_err(|_| crate::ConfigurationError::Io)?;
        let route = Self {
            id: bytes.iter().map(|b| format!("{b:02x}")).collect(),
            provider,
            account_identity,
            vault_identity,
            key_context,
        };
        if !route.valid() {
            return Err(crate::ConfigurationError::InvalidConfiguration);
        }
        Ok(route)
    }
    pub(crate) fn valid(&self) -> bool {
        hex(&self.id, 32)
            && !self.provider.is_empty()
            && self.provider.len() <= 64
            && self
                .provider
                .bytes()
                .all(|v| v.is_ascii_lowercase() || v.is_ascii_digit() || v == b'-')
            && identity(&self.account_identity)
            && identity(&self.vault_identity)
            && hex(&self.key_context, 64)
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn provider(&self) -> &str {
        &self.provider
    }
    pub fn account_identity(&self) -> &str {
        &self.account_identity
    }
    pub fn vault_identity(&self) -> &str {
        &self.vault_identity
    }
    pub(crate) fn key_context(&self) -> &str {
        &self.key_context
    }
}
