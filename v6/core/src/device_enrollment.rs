//! Explicit, short-lived, same-network vault-key enrollment. No save transport,
//! account credentials, profile replacement, HTTP or legacy pairing protocol.
//! A code contains a random 256-bit capability, NOT a short numeric password.
//! Treat it like a temporary recovery secret. No forward-secrecy claim is made.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, aead::{Aead, Payload}};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest,Sha256};
use std::{io::{Read, Write}, net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream}, path::Path,
    sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};
use zeroize::Zeroizing;
use crate::{ConfigurationError, ConfigurationStore, SaveborneConfiguration};

const DOMAIN: &[u8] = b"Saveborne device enrollment 1\0";
const FRAME_LIMIT: usize = 4096;
const LIFETIME: Duration = Duration::from_secs(300);
const ATTEMPT_TIME: Duration = Duration::from_secs(10);
const MAX_ATTEMPTS: usize = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum DeviceEnrollmentError {
    ConsentRequired, InvalidCode, InvalidDevice, InvalidAddress, Network,
    Authentication, Expired, Cancelled, AttemptsExhausted, ConfirmationLost,
    ArtworkUnavailable, VaultMismatch, Configuration(ConfigurationError),
}
impl From<ConfigurationError> for DeviceEnrollmentError {
    fn from(error: ConfigurationError) -> Self { Self::Configuration(error) }
}
#[derive(Serialize)]
pub struct DeviceEnrollmentResult {
    pub device: String,
    pub profile_created: bool,
    pub confirmed_to_host: bool,
    pub artwork_copied: bool,
    pub verified_existing: bool,
    pub drive_check: &'static str,
}

// Compare only inside the authenticated pairing exchange. Local route IDs are
// random per installation. Never transmit a folder ID or account identifier.
fn drive_selection(config: &SaveborneConfiguration, challenge: &[u8;32]) -> Vec<u8> {
    let Ok(Some(route)) = config.selected_cloud_route() else { return vec![0] };
    if route.provider() != "google-drive" || config.backup_key_context().ok().as_deref() != Some(route.key_context()) {
        return vec![0];
    }
    let mut digest = Sha256::new();
    digest.update(b"Saveborne paired Drive selection 1");
    digest.update(challenge);
    for part in [route.account_identity(), route.vault_identity()] {
        digest.update((part.len() as u32).to_be_bytes());
        digest.update(part.as_bytes());
    }
    digest.finalize().to_vec()
}

fn compare_drive(stream: &mut TcpStream, secret: &[u8;32], challenge: &[u8;32],
    config: &SaveborneConfiguration, host: bool, cancel: &AtomicBool, deadline: Instant)
    -> Result<&'static str,DeviceEnrollmentError> {
    let local = drive_selection(config,challenge);
    let deadline = deadline.min(Instant::now()+Duration::from_secs(3));
    let host_label = b"drive-host";
    let join_label = b"drive-join";
    let outgoing = seal(secret,challenge,if host {host_label} else {join_label},&local)?;
    if host { send(stream,&outgoing,cancel,deadline)?; }
    let incoming = receive(stream,cancel,deadline)?;
    let remote = open(secret,challenge,if host {join_label} else {host_label},&incoming)?;
    if remote.len()!=32 && remote.as_slice()!=[0] {return Err(DeviceEnrollmentError::Authentication);}
    if !host { send(stream,&outgoing,cancel,deadline)?; }
    Ok(match (local.len(),remote.len()) {
        (1,1) => "both_missing",
        (1,_) => "local_missing",
        (_,1) => "peer_missing",
        _ if local==*remote => "same",
        _ => "different",
    })
}
fn device_name(name: &str) -> Result<(), DeviceEnrollmentError> {
    if name.trim().is_empty() || name.len() > 480 || name.chars().count() > 120 || name.chars().any(char::is_control) {
        return Err(DeviceEnrollmentError::InvalidDevice);
    }
    Ok(())
}
fn allowed_address(ip: Ipv4Addr) -> bool { ip.is_private() || ip.is_link_local() || ip.is_loopback() }
struct Invitation { address: SocketAddrV4, secret: Zeroizing<[u8;32]> }
impl Invitation {
    fn parse(code: &str) -> Result<Self, DeviceEnrollmentError> {
        let code=code.trim();
        if code.len()!=56 || !code.starts_with("SBC1-") { return Err(DeviceEnrollmentError::InvalidCode); }
        let bytes=Zeroizing::new(URL_SAFE_NO_PAD.decode(&code[5..]).map_err(|_| DeviceEnrollmentError::InvalidCode)?);
        if bytes.len()!=38 { return Err(DeviceEnrollmentError::InvalidCode); }
        let ip=Ipv4Addr::new(bytes[0],bytes[1],bytes[2],bytes[3]);
        let port=u16::from_be_bytes([bytes[4],bytes[5]]);
        if !allowed_address(ip) || port==0 { return Err(DeviceEnrollmentError::InvalidAddress); }
        let mut secret=Zeroizing::new([0;32]);secret.copy_from_slice(&bytes[6..]);
        Ok(Self{address:SocketAddrV4::new(ip,port),secret})
    }
    fn code(&self) -> Zeroizing<String> {
        let mut bytes=Zeroizing::new(Vec::with_capacity(38));
        bytes.extend(self.address.ip().octets());bytes.extend(self.address.port().to_be_bytes());bytes.extend_from_slice(self.secret.as_ref());
        let encoded=Zeroizing::new(URL_SAFE_NO_PAD.encode(bytes.as_slice()));
        Zeroizing::new(format!("SBC1-{}",encoded.as_str()))
    }
}
fn random<const N: usize>() -> Result<[u8;N], DeviceEnrollmentError> {
    let mut bytes=[0;N];getrandom::getrandom(&mut bytes).map_err(|_| DeviceEnrollmentError::Network)?;Ok(bytes)
}
fn check(cancel: &AtomicBool, deadline: Instant) -> Result<(), DeviceEnrollmentError> {
    if cancel.load(Ordering::Acquire) { return Err(DeviceEnrollmentError::Cancelled); }
    if Instant::now()>=deadline { return Err(DeviceEnrollmentError::Expired); }
    Ok(())
}
fn crypt_key(secret: &[u8;32], challenge: &[u8;32], label: &[u8]) -> Zeroizing<[u8;32]> {
    let mut key=Zeroizing::new([0;32]);
    let mut info=DOMAIN.to_vec();info.extend_from_slice(label);
    Hkdf::<Sha256>::new(Some(challenge),secret).expand(&info,key.as_mut()).expect("fixed HKDF length");key
}
fn aad(challenge: &[u8;32], label: &[u8]) -> Vec<u8> {
    let mut data=DOMAIN.to_vec();data.extend_from_slice(challenge);data.extend_from_slice(label);data
}
fn seal(secret: &[u8;32], challenge: &[u8;32], label: &[u8], clear: &[u8]) -> Result<Vec<u8>,DeviceEnrollmentError> {
    let nonce=random::<12>()?;let key=crypt_key(secret,challenge,label);
    let cipher=ChaCha20Poly1305::new(key.as_ref().into()).encrypt(Nonce::from_slice(&nonce),Payload{msg:clear,aad:&aad(challenge,label)}).map_err(|_|DeviceEnrollmentError::Authentication)?;
    let mut output=nonce.to_vec();output.extend(cipher);Ok(output)
}
fn open(secret: &[u8;32], challenge: &[u8;32], label: &[u8], cipher: &[u8]) -> Result<Zeroizing<Vec<u8>>,DeviceEnrollmentError> {
    if cipher.len()<28 || cipher.len()>FRAME_LIMIT { return Err(DeviceEnrollmentError::Authentication); }
    let key=crypt_key(secret,challenge,label);
    ChaCha20Poly1305::new(key.as_ref().into()).decrypt(Nonce::from_slice(&cipher[..12]),Payload{msg:&cipher[12..],aad:&aad(challenge,label)})
        .map(Zeroizing::new).map_err(|_|DeviceEnrollmentError::Authentication)
}
fn configure(stream: &TcpStream) -> Result<(),DeviceEnrollmentError> {
    stream.set_read_timeout(Some(Duration::from_millis(100))).map_err(|_|DeviceEnrollmentError::Network)?;
    stream.set_write_timeout(Some(Duration::from_millis(100))).map_err(|_|DeviceEnrollmentError::Network)?;Ok(())
}
fn transfer(stream: &mut TcpStream, mut buffer: &mut [u8], writing: bool, cancel: &AtomicBool, deadline: Instant) -> Result<(),DeviceEnrollmentError> {
    while !buffer.is_empty() {
        check(cancel,deadline)?;
        let result=if writing {stream.write(buffer)} else {stream.read(buffer)};
        match result {
            Ok(0)=>return Err(DeviceEnrollmentError::Network),
            Ok(count)=>{buffer=&mut buffer[count..];},
            Err(error) if matches!(error.kind(),std::io::ErrorKind::Interrupted|std::io::ErrorKind::WouldBlock|std::io::ErrorKind::TimedOut)=>{},
            Err(_)=>return Err(DeviceEnrollmentError::Network),
        }
    }
    Ok(())
}
fn send(stream: &mut TcpStream, data: &[u8], cancel: &AtomicBool, deadline: Instant) -> Result<(),DeviceEnrollmentError> {
    if data.is_empty() || data.len()>FRAME_LIMIT { return Err(DeviceEnrollmentError::Authentication); }
    let mut frame=Vec::with_capacity(data.len()+4);frame.extend((data.len() as u32).to_be_bytes());frame.extend_from_slice(data);
    transfer(stream,&mut frame,true,cancel,deadline)
}
fn receive(stream: &mut TcpStream, cancel: &AtomicBool, deadline: Instant) -> Result<Vec<u8>,DeviceEnrollmentError> {
    let mut length=[0;4];transfer(stream,&mut length,false,cancel,deadline)?;
    let length=u32::from_be_bytes(length) as usize;
    if length==0 || length>FRAME_LIMIT { return Err(DeviceEnrollmentError::Authentication); }
    let mut data=vec![0;length];transfer(stream,&mut data,false,cancel,deadline)?;Ok(data)
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello { device: String, nonce: String }
fn exchange_challenge(challenge:&[u8;32],nonce:&str)->Result<[u8;32],DeviceEnrollmentError>{
    let nonce=URL_SAFE_NO_PAD.decode(nonce).map_err(|_|DeviceEnrollmentError::Authentication)?;
    if nonce.len()!=32{return Err(DeviceEnrollmentError::Authentication);}
    let mut digest=Sha256::new();digest.update(DOMAIN);digest.update(challenge);digest.update(nonce);Ok(digest.finalize().into())
}
#[derive(Serialize)]
struct Grant<'a> { device: &'a str, recovery_key: &'a str, #[serde(skip_serializing_if="Option::is_none")] artwork_key: Option<&'a str> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceivedGrant {
    device: String, #[serde(deserialize_with="secret_string")] recovery_key: Zeroizing<String>,
    #[serde(default,deserialize_with="optional_secret")] artwork_key: Option<Zeroizing<String>>,
}
fn secret_string<'de,D:serde::Deserializer<'de>>(d:D)->Result<Zeroizing<String>,D::Error>{String::deserialize(d).map(Zeroizing::new)}
fn optional_secret<'de,D:serde::Deserializer<'de>>(d:D)->Result<Option<Zeroizing<String>>,D::Error>{Option::<String>::deserialize(d).map(|key|key.map(Zeroizing::new))}
impl ReceivedGrant {
    fn validate(&self)->Result<(),DeviceEnrollmentError>{
        device_name(&self.device)?;
        crate::normalize_key(self.recovery_key.as_bytes()).map_err(|_|DeviceEnrollmentError::Authentication)?;
        if self.artwork_key.as_ref().is_some_and(|key|key.is_empty() || key.len()>256 || !key.bytes().all(|c|c.is_ascii_alphanumeric())) {return Err(DeviceEnrollmentError::Authentication);}
        Ok(())
    }
}
fn valid_receipt(receipt:&[u8],artwork:bool)->bool {receipt==b"profile-created" || (artwork && receipt==b"artwork-imported")}

/// A listener exists only during an explicitly opened enrollment operation.
/// It binds ONE selected private IPv4 interface and never changes firewall rules.
/// Five attempts total, five minutes, one encrypted grant; no retry after a grant.
pub struct DeviceEnrollmentHost { listener: TcpListener, invite: Invitation, device: String, deadline: Instant }
impl DeviceEnrollmentHost {
    pub fn bind(ip: Ipv4Addr, device: String, consent: bool) -> Result<Self,DeviceEnrollmentError> {
        if !consent {return Err(DeviceEnrollmentError::ConsentRequired);}
        device_name(&device)?;
        if !allowed_address(ip) {return Err(DeviceEnrollmentError::InvalidAddress);}
        let listener=TcpListener::bind(SocketAddrV4::new(ip,0)).map_err(|_|DeviceEnrollmentError::Network)?;
        listener.set_nonblocking(true).map_err(|_|DeviceEnrollmentError::Network)?;
        let std::net::SocketAddr::V4(address)=listener.local_addr().map_err(|_|DeviceEnrollmentError::Network)? else {return Err(DeviceEnrollmentError::InvalidAddress);};
        let mut secret=Zeroizing::new([0;32]);getrandom::getrandom(secret.as_mut()).map_err(|_|DeviceEnrollmentError::Network)?;
        Ok(Self{listener,invite:Invitation{address,secret},device,deadline:Instant::now()+LIFETIME})
    }
    pub fn code(&self) -> Zeroizing<String> { self.invite.code() }
    /// Host profile is read-only. Source key never leaves Rust as plaintext.
    /// Success means the peer authenticated its receipt AFTER creating its profile.
    pub fn share(self, parent: &Path, profile_key: &[u8], cancel: &AtomicBool) -> Result<DeviceEnrollmentResult,DeviceEnrollmentError> {
        self.share_with_artwork(parent,profile_key,cancel,false)
    }
    pub fn share_with_artwork(self, parent: &Path, profile_key: &[u8], cancel: &AtomicBool, include_artwork: bool) -> Result<DeviceEnrollmentResult,DeviceEnrollmentError> {
        check(cancel,self.deadline)?;
        let store=ConfigurationStore::open_existing(parent)?;
        let (config,_)=store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;
        let recovery=config.backup_key()?;
        let recovery=std::str::from_utf8(&recovery).map_err(|_|ConfigurationError::InvalidKey)?;
        let artwork_key=if include_artwork {Some(config.artwork_api_key().ok_or(DeviceEnrollmentError::ArtworkUnavailable)?)}else{None};
        for _ in 0..MAX_ATTEMPTS {
            let mut stream=loop {
                check(cancel,self.deadline)?;
                match self.listener.accept() {
                    Ok((stream,_))=>break stream,
                    Err(error) if error.kind()==std::io::ErrorKind::WouldBlock=>std::thread::sleep(Duration::from_millis(50)),
                    Err(_)=>return Err(DeviceEnrollmentError::Network),
                }
            };
            configure(&stream)?;
            let deadline=self.deadline.min(Instant::now()+ATTEMPT_TIME);
            let challenge=random::<32>()?;
            let hello=(|| {
                let mut greeting=DOMAIN.to_vec();greeting.extend_from_slice(&challenge);send(&mut stream,&greeting,cancel,deadline)?;
                let request=receive(&mut stream,cancel,deadline)?;
                let clear=open(&self.invite.secret,&challenge,b"hello",&request)?;
                let hello:Hello=serde_json::from_slice(&clear).map_err(|_|DeviceEnrollmentError::Authentication)?;
                device_name(&hello.device)?;exchange_challenge(&challenge,&hello.nonce)?;Ok::<_,DeviceEnrollmentError>(hello)
            })();
            let hello=match hello {Ok(hello)=>hello,Err(_)=>{check(cancel,self.deadline)?;continue;}};
            // From here the capability is consumed, including network/receipt loss.
            let challenge=exchange_challenge(&challenge,&hello.nonce)?;
            let grant=Zeroizing::new(serde_json::to_vec(&Grant{device:&self.device,recovery_key:recovery,artwork_key}).map_err(|_|DeviceEnrollmentError::Authentication)?);
            let sealed=seal(&self.invite.secret,&challenge,b"grant",&grant)?;
            send(&mut stream,&sealed,cancel,deadline).map_err(|_|DeviceEnrollmentError::ConfirmationLost)?;
            let confirmed=(|| {let receipt=receive(&mut stream,cancel,deadline)?;let clear=open(&self.invite.secret,&challenge,b"receipt",&receipt)?;
                if !valid_receipt(&clear,artwork_key.is_some()) {return Err(DeviceEnrollmentError::Authentication);}Ok::<_,DeviceEnrollmentError>(())})();
            confirmed.map_err(|_|DeviceEnrollmentError::ConfirmationLost)?;
            return Ok(DeviceEnrollmentResult{device:hello.device,profile_created:false,confirmed_to_host:true,artwork_copied:artwork_key.is_some(),verified_existing:false,drive_check:"unchecked"});
        }
        Err(DeviceEnrollmentError::AttemptsExhausted)
    }
}
/// Authenticated grant held in zeroizing memory, consumed once by commit. No
/// storage key, Google account grant or foreign paths cross the wire. An artwork
/// API key is included only by explicit source-device opt-in.
pub struct PendingDeviceEnrollment { stream: TcpStream, invite: Invitation, challenge: [u8;32], grant: ReceivedGrant, deadline: Instant, artwork_only: bool, verify_only: bool }
impl PendingDeviceEnrollment {
    pub fn receive(code: &str, device: &str, consent: bool, cancel: &AtomicBool) -> Result<Self,DeviceEnrollmentError> {
        if !consent {return Err(DeviceEnrollmentError::ConsentRequired);}
        device_name(device)?;let invite=Invitation::parse(code)?;
        let deadline=Instant::now()+ATTEMPT_TIME;check(cancel,deadline)?;
        // Numeric endpoint, no DNS, HTTP redirects, proxy or endpoint failover.
        let mut stream=TcpStream::connect_timeout(&invite.address.into(),Duration::from_secs(2)).map_err(|_|DeviceEnrollmentError::Network)?;
        configure(&stream)?;
        let greeting=receive(&mut stream,cancel,deadline)?;
        if greeting.len()!=DOMAIN.len()+32 || !greeting.starts_with(DOMAIN) {return Err(DeviceEnrollmentError::Authentication);}
        let challenge=greeting[DOMAIN.len()..].try_into().map_err(|_|DeviceEnrollmentError::Authentication)?;
        let nonce=URL_SAFE_NO_PAD.encode(random::<32>()?);
        let hello=serde_json::to_vec(&Hello{device:device.into(),nonce:nonce.clone()}).map_err(|_|DeviceEnrollmentError::InvalidDevice)?;
        send(&mut stream,&seal(&invite.secret,&challenge,b"hello",&hello)?,cancel,deadline)?;
        let challenge=exchange_challenge(&challenge,&nonce)?;
        let response=receive(&mut stream,cancel,deadline)?;
        let clear=open(&invite.secret,&challenge,b"grant",&response)?;
        let grant:ReceivedGrant=serde_json::from_slice(&clear).map_err(|_|DeviceEnrollmentError::Authentication)?;
        grant.validate()?;
        Ok(Self{stream,invite,challenge,grant,deadline,artwork_only:false,verify_only:false})
    }
    /// Explicit local purpose, never inferred from an existing destination.
    pub(crate) fn verify_only(mut self)->Self {self.verify_only=true;self}
    pub fn artwork_only(mut self)->Self {self.artwork_only=true;self}
    /// CAS creates a fresh profile only. Receipt loss never undoes or hides a
    /// successful commit. A connection is not a recovery-file export receipt;
    /// the new device must still retain its own recovery copy and sign in.
    pub fn commit(mut self,parent: &Path,profile_key: &[u8],cancel: &AtomicBool) -> Result<DeviceEnrollmentResult,DeviceEnrollmentError> {
        check(cancel,self.deadline)?;
        if self.artwork_only || self.verify_only {return self.commit_existing(parent,profile_key,cancel);}
        let store=ConfigurationStore::open(parent)?;
        if store.load(profile_key)?.is_some() {return Err(ConfigurationError::Changed.into());}
        let mut config=SaveborneConfiguration::fresh_with_recovery_key(Some(self.grant.recovery_key.as_bytes()))?;
        if let Some(key)=&self.grant.artwork_key {config.set_artwork_api_key(key)?;}
        check(cancel,self.deadline)?;
        let receipt=seal(&self.invite.secret,&self.challenge,b"receipt",b"profile-created")?;
        config.remember_pairing(&self.grant.device)?;
        store.save(&config,profile_key,None)?;
        let confirmed_to_host=send(&mut self.stream,&receipt,cancel,self.deadline).is_ok();
        Ok(DeviceEnrollmentResult{device:self.grant.device.clone(),profile_created:true,confirmed_to_host,artwork_copied:self.grant.artwork_key.is_some(),verified_existing:false,drive_check:"unchecked"})
    }
    fn commit_existing(mut self,parent:&Path,profile_key:&[u8],cancel:&AtomicBool)->Result<DeviceEnrollmentResult,DeviceEnrollmentError>{
        if self.artwork_only && self.grant.artwork_key.is_none() {return Err(DeviceEnrollmentError::ArtworkUnavailable);}
        let store=ConfigurationStore::open_existing(parent)?;
        let(mut config,revision)=store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;
        let current=config.backup_key()?;
        let offered=crate::normalize_key(self.grant.recovery_key.as_bytes()).map_err(|_|DeviceEnrollmentError::Authentication)?;
        if *crate::normalize_key(&current).map_err(|_|DeviceEnrollmentError::Authentication)?!=*offered {
            if self.verify_only {
                if let Ok(receipt)=seal(&self.invite.secret,&self.challenge,b"receipt",b"vault-mismatch") {
                    let _=send(&mut self.stream,&receipt,cancel,self.deadline);
                }
            }
            return Err(DeviceEnrollmentError::VaultMismatch);
        }
        if self.verify_only {
            let receipt=seal(&self.invite.secret,&self.challenge,b"receipt",b"vault-matched")?;
            check(cancel,self.deadline)?;
            if config.last_paired_device()!=Some(self.grant.device.as_str()) {
                config.remember_pairing(&self.grant.device)?;
                store.save(&config,profile_key,Some(&revision))?;
            }
            let confirmed_to_host=send(&mut self.stream,&receipt,cancel,self.deadline).is_ok();
            let drive_check=if confirmed_to_host {
                compare_drive(&mut self.stream,&self.invite.secret,&self.challenge,&config,false,cancel,self.deadline).unwrap_or("unchecked")
            } else {"unchecked"};
            return Ok(DeviceEnrollmentResult{device:self.grant.device.clone(),profile_created:false,confirmed_to_host,artwork_copied:false,verified_existing:true,drive_check});
        }
        let key=self.grant.artwork_key.as_ref().ok_or(DeviceEnrollmentError::ArtworkUnavailable)?;
        config.set_artwork_api_key(key)?;
        check(cancel,self.deadline)?;
        let receipt=seal(&self.invite.secret,&self.challenge,b"receipt",b"artwork-imported")?;
        store.save(&config,profile_key,Some(&revision))?;
        let confirmed_to_host=send(&mut self.stream,&receipt,cancel,self.deadline).is_ok();
        Ok(DeviceEnrollmentResult{device:self.grant.device.clone(),profile_created:false,confirmed_to_host,artwork_copied:true,verified_existing:false,drive_check:"unchecked"})
    }
}

mod short;
pub use short::ShortDeviceEnrollmentHost;
#[cfg(test)] mod tests;
