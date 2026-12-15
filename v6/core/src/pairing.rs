//! V5 protocol-1 compatibility. No sockets or automatic enrollment.
//! Six-digit legacy pairing needs explicit LAN enrollment; it is not a PAKE.
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use chacha20poly1305::{
    ChaCha20Poly1305, KeyInit, Nonce,
    aead::{Aead, Payload},
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use zeroize::Zeroizing;

const MAX_JSON: usize = 16 * 1024;
const MAX_ATTEMPTS: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairingError {
    InvalidIdentity,
    InvalidCode,
    InvalidMessage,
    Authentication,
    Disabled,
    RateLimited,
    Expired,
    ClockMovedBackwards,
    RandomUnavailable,
}

pub struct PairingIdentity {
    device: String,
    port: u16,
    token: Zeroizing<String>,
}
impl PairingIdentity {
    pub fn new(device: String, port: u16, token: String) -> Result<Self, PairingError> {
        let token = Zeroizing::new(token.trim().to_owned());
        if token.chars().count() < 16
            || token.len() > 4096
            || token.chars().any(char::is_control)
            || port == 0
            || device.chars().count() > 120
            || device.chars().any(char::is_control)
        {
            return Err(PairingError::InvalidIdentity);
        }
        Ok(Self {
            device,
            port,
            token,
        })
    }
}

pub fn pairing_code(identity: &PairingIdentity, now: u64) -> String {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(identity.token.as_bytes()).expect("HMAC key length");
    mac.update(format!("marvin-pair-code-v1|{}", now / 300).as_bytes());
    let bytes = mac.finalize().into_bytes();
    format!(
        "{:06}",
        u64::from_be_bytes(bytes[..8].try_into().unwrap()) % 1_000_000
    )
}
pub fn pairing_seconds_remaining(now: u64) -> u64 {
    300 - now % 300
}
pub(crate) fn identity_proof(
    identity: &PairingIdentity,
    challenge: &str,
) -> Result<String, crate::LanError> {
    Ok(crate::lan::proof(&identity.token, challenge)?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn derive_key(code: &str, challenge: &[u8]) -> Result<Zeroizing<[u8; 32]>, PairingError> {
    if code.len() > 128 {
        return Err(PairingError::InvalidCode);
    }
    let clean = Zeroizing::new(code.bytes().filter(u8::is_ascii_digit).collect::<Vec<_>>());
    if clean.len() != 6 || challenge.len() != 24 {
        return Err(PairingError::InvalidCode);
    }
    let mut salt = b"marvin-legacy-pair-v1|".to_vec();
    salt.extend_from_slice(challenge);
    let mut key = Zeroizing::new([0; 32]);
    pbkdf2::pbkdf2_hmac::<Sha256>(&clean, &salt, 200_000, key.as_mut());
    Ok(key)
}
fn decode(value: &str, minimum: usize, maximum: usize) -> Result<Vec<u8>, PairingError> {
    if value.len() > maximum.saturating_mul(4).saturating_div(3) + 4 {
        return Err(PairingError::InvalidMessage);
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(value)
        .or_else(|_| URL_SAFE.decode(value))
        .map_err(|_| PairingError::InvalidMessage)?;
    if !(minimum..=maximum).contains(&bytes.len()) {
        return Err(PairingError::InvalidMessage);
    }
    Ok(bytes)
}
fn random<const N: usize>() -> Result<[u8; N], PairingError> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| PairingError::RandomUnavailable)?;
    Ok(bytes)
}

#[derive(Serialize, Deserialize)]
pub struct PairingChallenge {
    pub protocol: u32,
    pub session_id: String,
    pub challenge: String,
    pub expires_in: u32,
}
#[derive(Serialize, Deserialize)]
struct Sealed {
    nonce: String,
    ciphertext: String,
}
#[derive(Serialize, Deserialize)]
pub struct PairingRequest {
    pub protocol: u32,
    pub session_id: String,
    #[serde(flatten)]
    sealed: Sealed,
}
#[derive(Serialize, Deserialize)]
pub struct PairingResponse {
    pub protocol: u32,
    #[serde(flatten)]
    sealed: Sealed,
}
#[derive(Serialize, Deserialize)]
struct IdentityMessage {
    device: String,
    port: u16,
    legacy_token: String,
}

fn aad(session: &str, direction: &str) -> Vec<u8> {
    format!("marvin-legacy-pair-v1|{session}|{direction}").into_bytes()
}
fn seal(key: &[u8; 32], identity: &PairingIdentity, aad: &[u8]) -> Result<Sealed, PairingError> {
    let bytes = Zeroizing::new(
        serde_json::to_vec(&serde_json::json!({"device":identity.device,
        "port":identity.port,"legacy_token":identity.token.as_str()}))
        .map_err(|_| PairingError::InvalidMessage)?,
    );
    if bytes.len() > MAX_JSON {
        return Err(PairingError::InvalidMessage);
    }
    let nonce = random::<12>()?;
    let ciphertext = ChaCha20Poly1305::new(key.into())
        .encrypt(Nonce::from_slice(&nonce), Payload { msg: &bytes, aad })
        .map_err(|_| PairingError::Authentication)?;
    Ok(Sealed {
        nonce: URL_SAFE_NO_PAD.encode(nonce),
        ciphertext: URL_SAFE_NO_PAD.encode(ciphertext),
    })
}
fn open(key: &[u8; 32], sealed: &Sealed, aad: &[u8]) -> Result<PairingIdentity, PairingError> {
    let nonce = decode(&sealed.nonce, 12, 12)?;
    let ciphertext = decode(&sealed.ciphertext, 17, MAX_JSON)?;
    let bytes = Zeroizing::new(
        ChaCha20Poly1305::new(key.into())
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad,
                },
            )
            .map_err(|_| PairingError::Authentication)?,
    );
    let message: IdentityMessage =
        serde_json::from_slice(&bytes).map_err(|_| PairingError::InvalidMessage)?;
    PairingIdentity::new(message.device, message.port, message.legacy_token)
}

/// No Debug/Serialize implementation: accepted credentials are not display data.
pub struct PairedPeer {
    pub host: String,
    pub device: String,
    pub port: u16,
    pub(crate) token: Zeroizing<String>,
}
impl PairedPeer {
    pub(crate) fn from_identity(host: String, identity: PairingIdentity) -> Self {
        Self {
            host,
            device: identity.device,
            port: identity.port,
            token: identity.token,
        }
    }
    pub fn trusted_key(&self) -> String {
        use sha2::Digest;
        format!("trusted:{:x}", Sha256::digest(self.token.as_bytes()))
    }
}
pub(crate) fn valid_host(host: &str) -> bool {
    host.parse::<IpAddr>().is_ok()
        || (!host.is_empty()
            && host.len() <= 253
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')))
}

pub struct PendingPairing {
    host: String,
    session_id: String,
    key: Zeroizing<[u8; 32]>,
}
impl PendingPairing {
    pub fn begin(
        host: String,
        identity: &PairingIdentity,
        challenge: &PairingChallenge,
        code: &str,
    ) -> Result<(Self, PairingRequest), PairingError> {
        if !valid_host(&host)
            || challenge.protocol != 1
            || challenge.session_id.len() > 128
            || challenge.session_id.is_empty()
            || !challenge.session_id.is_ascii()
            || challenge.expires_in > 90
            || challenge.expires_in == 0
        {
            return Err(PairingError::InvalidMessage);
        }
        let key = derive_key(code, &decode(&challenge.challenge, 24, 24)?)?;
        let sealed = seal(&key, identity, &aad(&challenge.session_id, "request"))?;
        Ok((
            Self {
                host,
                session_id: challenge.session_id.clone(),
                key,
            },
            PairingRequest {
                protocol: 1,
                session_id: challenge.session_id.clone(),
                sealed,
            },
        ))
    }
    pub fn complete(self, response: &PairingResponse) -> Result<PairedPeer, PairingError> {
        if response.protocol != 1 {
            return Err(PairingError::InvalidMessage);
        }
        Ok(PairedPeer::from_identity(
            self.host,
            open(
                &self.key,
                &response.sealed,
                &aad(&self.session_id, "response"),
            )?,
        ))
    }
}

struct Session {
    challenge: [u8; 24],
    ip: IpAddr,
    expires: u64,
}
pub struct PairingAuthority {
    identity: PairingIdentity,
    enabled: bool,
    sessions: HashMap<String, Session>,
    attempts: HashMap<IpAddr, VecDeque<u64>>,
    last_now: u64,
}
impl PairingAuthority {
    pub fn new(identity: PairingIdentity) -> Self {
        Self {
            identity,
            enabled: false,
            sessions: HashMap::new(),
            attempts: HashMap::new(),
            last_now: 0,
        }
    }
    /// Enrollment is explicit and off by default. Disabling burns live challenges.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.sessions.clear();
        }
    }
    pub fn code(&self, now: u64) -> Result<String, PairingError> {
        if self.enabled {
            Ok(pairing_code(&self.identity, now))
        } else {
            Err(PairingError::Disabled)
        }
    }
    fn prune(&mut self, now: u64) -> Result<(), PairingError> {
        if now < self.last_now {
            return Err(PairingError::ClockMovedBackwards);
        }
        self.last_now = now;
        self.sessions.retain(|_, s| s.expires > now);
        self.attempts.retain(|_, attempts| {
            while attempts
                .front()
                .is_some_and(|&t| now.saturating_sub(t) >= 300)
            {
                attempts.pop_front();
            }
            !attempts.is_empty()
        });
        Ok(())
    }
    pub fn challenge(&mut self, ip: IpAddr, now: u64) -> Result<PairingChallenge, PairingError> {
        self.prune(now)?;
        if !self.enabled {
            return Err(PairingError::Disabled);
        }
        if self
            .attempts
            .get(&ip)
            .is_some_and(|a| a.len() >= MAX_ATTEMPTS)
            || self.sessions.values().filter(|s| s.ip == ip).count() >= MAX_ATTEMPTS
            || self.sessions.len() >= 256
        {
            return Err(PairingError::RateLimited);
        }
        let id = URL_SAFE_NO_PAD.encode(random::<24>()?);
        let challenge = random::<24>()?;
        self.sessions.insert(
            id.clone(),
            Session {
                challenge,
                ip,
                expires: now.saturating_add(90),
            },
        );
        Ok(PairingChallenge {
            protocol: 1,
            session_id: id,
            challenge: URL_SAFE_NO_PAD.encode(challenge),
            expires_in: 90,
        })
    }
    /// Caller persists the accepted peer BEFORE returning the response to the
    /// network. A failed configuration commit must not report pairing success.
    pub fn finish(
        &mut self,
        ip: IpAddr,
        now: u64,
        request: &PairingRequest,
    ) -> Result<(PairingResponse, PairedPeer), PairingError> {
        self.prune(now)?;
        if !self.enabled {
            return Err(PairingError::Disabled);
        }
        if self.attempts.len() >= 1024 && !self.attempts.contains_key(&ip) {
            return Err(PairingError::RateLimited);
        }
        let attempts = self.attempts.entry(ip).or_default();
        if attempts.len() >= MAX_ATTEMPTS {
            return Err(PairingError::RateLimited);
        }
        attempts.push_back(now);
        let session = self
            .sessions
            .remove(&request.session_id)
            .ok_or(PairingError::Expired)?;
        if session.ip != ip || session.expires <= now {
            return Err(PairingError::Expired);
        }
        if request.protocol != 1 {
            return Err(PairingError::InvalidMessage);
        }
        let mut timestamps = vec![now];
        if now >= 300 && now % 300 <= 30 {
            timestamps.push(now - 300);
        }
        for timestamp in timestamps {
            let code = Zeroizing::new(pairing_code(&self.identity, timestamp));
            let key = derive_key(&code, &session.challenge)?;
            if let Ok(identity) = open(&key, &request.sealed, &aad(&request.session_id, "request"))
            {
                let response = PairingResponse {
                    protocol: 1,
                    sealed: seal(&key, &self.identity, &aad(&request.session_id, "response"))?,
                };
                return Ok((
                    response,
                    PairedPeer::from_identity(ip.to_string(), identity),
                ));
            }
        }
        Err(PairingError::Authentication)
    }
}

#[cfg(test)]
mod tests;
