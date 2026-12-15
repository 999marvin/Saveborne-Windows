//! Explicit peer enrollment and connection checks against an encrypted profile.
//! No listener, timers, background network calls or save-changing operations.
use crate::{ConfigurationError, ConfigurationStore, LanError, LegacyLanAccess, PinnedLanEndpoint};
use serde::{Deserialize, Serialize};
use std::path::Path;
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum PeerAction {
    Summary {},
    Pair {
        host: String,
        port: u16,
        device: String,
        #[serde(deserialize_with = "secret")]
        code: Zeroizing<String>,
        allow_legacy_lan: bool,
    },
    Check {
        allow_legacy_lan: bool,
    },
}
fn secret<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}
#[derive(Serialize)]
pub struct PeerOverview {
    pub host: String,
    pub port: u16,
    pub device: String,
    pub paired: bool,
}
#[derive(Serialize)]
pub struct PeerJobResult {
    pub peer: PeerOverview,
    /// True only for this completed proof/inventory operation, never cached status.
    pub connection_verified: bool,
    pub target_count: Option<usize>,
    pub available_saves: Option<usize>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum PeerJobError {
    Configuration(ConfigurationError),
    NoPeer,
    MissingIdentity,
    LegacyConsentRequired,
    InvalidPairingInput,
    Lan(LanError),
}
impl From<ConfigurationError> for PeerJobError {
    fn from(value: ConfigurationError) -> Self {
        Self::Configuration(value)
    }
}
impl From<LanError> for PeerJobError {
    fn from(value: LanError) -> Self {
        Self::Lan(value)
    }
}

/// A successful pair is persisted only after proof from the same pinned endpoint.
/// Profile CAS prevents a concurrent settings edit being overwritten. A remote
/// enrollment may already have succeeded when local verification/persistence fails;
/// no remote undo is attempted. Local server and recovery keys are never replaced.
pub fn run_profile_peer_job(
    parent: &Path,
    key: &[u8],
    action: PeerAction,
) -> Result<PeerJobResult, PeerJobError> {
    let store = ConfigurationStore::open_existing(parent)?;
    let (mut config, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let mut result = PeerJobResult {
        peer: config.peer_overview(),
        connection_verified: false,
        target_count: None,
        available_saves: None,
    };
    // Per-request socket/body deadlines. DNS resolution is still synchronous;
    // callers must run on a worker. No automatic retry or credential fallback.
    match action {
        PeerAction::Summary {} => {}
        PeerAction::Pair {
            host,
            port,
            device,
            code,
            allow_legacy_lan,
        } => {
            if !allow_legacy_lan {
                return Err(PeerJobError::LegacyConsentRequired);
            }
            if code.len() != 6 || !code.bytes().all(|v| v.is_ascii_digit()) {
                return Err(PeerJobError::InvalidPairingInput);
            }
            let identity = config
                .pairing_identity(device)
                .map_err(|_| PeerJobError::MissingIdentity)?;
            let endpoint = PinnedLanEndpoint::resolve(&host, port, config.peer_timeout()?)?;
            let peer = endpoint.pair(&identity, &code)?;
            // authenticate rejects a different advertised port and never follows it.
            endpoint.authenticate(&peer)?;
            config.accept_paired_peer(&peer);
            store.save(&config, key, Some(&revision))?;
            result.peer = config.peer_overview();
            result.connection_verified = true;
        }
        PeerAction::Check { allow_legacy_lan } => {
            if !allow_legacy_lan {
                return Err(PeerJobError::LegacyConsentRequired);
            }
            let peer = config.paired_peer().map_err(|_| PeerJobError::NoPeer)?;
            let endpoint =
                PinnedLanEndpoint::resolve(&peer.host, peer.port, config.peer_timeout()?)?;
            let session =
                endpoint.legacy_session(&peer, LegacyLanAccess::AllowCleartextCredentials)?;
            let targets = session.targets()?;
            result.connection_verified = true;
            result.target_count = Some(targets.len());
            result.available_saves = Some(targets.iter().filter(|v| v.exists).count());
        }
    }
    Ok(result)
}
