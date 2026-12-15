//! Bounded legacy LAN enrollment/read-only proof. No save-write HTTP methods.
use crate::{PairedPeer, PairingChallenge, PairingIdentity, PairingResponse, PendingPairing};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LanError {
    InvalidEndpoint,
    Network,
    Timeout,
    InvalidResponse,
    Rejected,
    Authentication,
    Pairing,
    Cancelled,
    FileAccess,
    InvalidArchive,
}

pub struct PinnedLanEndpoint {
    address: SocketAddr,
    host: String,
    port: u16,
    timeout: Duration,
}
impl PinnedLanEndpoint {
    /// Resolution happens once per operation. Redirects and endpoint failover
    /// are unsupported, so credentials cannot follow a server-controlled URL.
    pub fn resolve(host: &str, port: u16, timeout: Duration) -> Result<Self, LanError> {
        if !crate::pairing::valid_host(host)
            || port == 0
            || timeout.is_zero()
            || timeout > Duration::from_secs(60)
        {
            return Err(LanError::InvalidEndpoint);
        }
        let address = (host, port)
            .to_socket_addrs()
            .map_err(|_| LanError::Network)?
            .next()
            .ok_or(LanError::InvalidEndpoint)?;
        Ok(Self {
            address,
            host: host.into(),
            port,
            timeout,
        })
    }
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        limit: usize,
    ) -> Result<(u16, Vec<u8>), LanError> {
        let mut response = self.response(method, path, body, &[], limit as u64)?;
        let mut bytes = Vec::new();
        response
            .body
            .read_to_end(&mut bytes)
            .map_err(|_| LanError::Network)?;
        Ok((response.status, bytes))
    }

    pub(crate) fn response(
        &self,
        method: &str,
        path: &str,
        body: &[u8],
        headers: &[(&str, &str)],
        limit: u64,
    ) -> Result<crate::http_client::Response, LanError> {
        let authority = if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        crate::http_client::request(
            self.address,
            &authority,
            self.timeout,
            method,
            path,
            body,
            headers,
            limit,
        )
    }

    /// Does not persist anything. Enrollment succeeds only after the caller
    /// saves the returned peer through the encrypted configuration store.
    pub fn pair(&self, identity: &PairingIdentity, code: &str) -> Result<PairedPeer, LanError> {
        let (status, bytes) = self.request(
            "POST",
            "/api/pair/challenge",
            b"{\"protocol\":1}",
            16 * 1024,
        )?;
        if status != 200 {
            return Err(LanError::Rejected);
        }
        let challenge: PairingChallenge =
            serde_json::from_slice(&bytes).map_err(|_| LanError::InvalidResponse)?;
        let (pending, request) =
            PendingPairing::begin(self.host.clone(), identity, &challenge, code)
                .map_err(|_| LanError::Pairing)?;
        let bytes = Zeroizing::new(serde_json::to_vec(&request).map_err(|_| LanError::Pairing)?);
        let (status, bytes) = self.request("POST", "/api/pair/finish", &bytes, 16 * 1024)?;
        if status != 200 {
            return Err(LanError::Rejected);
        }
        let response: PairingResponse =
            serde_json::from_slice(&bytes).map_err(|_| LanError::InvalidResponse)?;
        pending
            .complete(&response)
            .map_err(|_| LanError::Authentication)
    }

    pub fn authenticate(&self, peer: &PairedPeer) -> Result<(), LanError> {
        if self.host != peer.host || self.port != peer.port {
            return Err(LanError::InvalidEndpoint);
        }
        let mut nonce = [0; 32];
        getrandom::getrandom(&mut nonce).map_err(|_| LanError::Network)?;
        let challenge = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (status, bytes) = self.request(
            "GET",
            &format!("/api/transport-proof?challenge={challenge}"),
            &[],
            1024 * 1024,
        )?;
        if status != 200 {
            return Err(LanError::Rejected);
        }
        #[derive(serde::Deserialize)]
        struct Proof {
            proof: String,
        }
        let proof: Proof = serde_json::from_slice(&bytes).map_err(|_| LanError::InvalidResponse)?;
        verify_proof(&peer.token, &challenge, &proof.proof)
    }
}
pub fn legacy_transport_proof(
    identity: &PairingIdentity,
    challenge: &str,
) -> Result<String, LanError> {
    crate::pairing::identity_proof(identity, challenge)
}
pub(crate) fn proof(token: &str, challenge: &str) -> Result<[u8; 32], LanError> {
    if challenge.len() != 64 || !challenge.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(LanError::InvalidResponse);
    }
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(token.as_bytes())
        .map_err(|_| LanError::Authentication)?;
    mac.update(format!("mss-transport-v1|{challenge}").as_bytes());
    Ok(mac.finalize().into_bytes().into())
}
fn verify_proof(token: &str, challenge: &str, value: &str) -> Result<(), LanError> {
    if value.len() != 64 {
        return Err(LanError::Authentication);
    }
    let digest = crate::parse_checksum(value.as_bytes()).map_err(|_| LanError::Authentication)?;
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(token.as_bytes())
        .map_err(|_| LanError::Authentication)?;
    mac.update(format!("mss-transport-v1|{challenge}").as_bytes());
    mac.verify_slice(&digest)
        .map_err(|_| LanError::Authentication)
}

#[cfg(test)]
mod tests;
