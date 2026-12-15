//! Six-digit, explicitly opened local pairing. Discovery exposes only an opaque
//! instance/endpoint, never the code, a code hash, or a recovery identity.
//! SPAKE2 derives the channel key; both roles confirm it before any grant.
//! A code allows at most five online guesses and expires after five minutes.
use super::*;
use socket2::{Domain, Protocol, Socket, Type};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::net::{SocketAddr, UdpSocket};

const SHORT_DOMAIN: &[u8] = b"Saveborne short enrollment 2\0";
const QUERY: &[u8] = b"Saveborne discover 2\0";
const RESPONSE: &[u8] = b"Saveborne pairing 2\0";
const GROUP: Ipv4Addr = Ipv4Addr::new(239,255,83,66);
const PORT: u16 = 45483;
const CLIENT: &[u8] = b"Saveborne enrollment 2 joining device";
const HOST: &[u8] = b"Saveborne enrollment 2 configured device";
const DISCOVERY_TIME: Duration = Duration::from_secs(2);

fn numeric_code(input: &str) -> Result<Zeroizing<String>,DeviceEnrollmentError> {
    let input=input.trim();
    let plain=if input.len()==7 && input.as_bytes()[3]==b' ' {format!("{}{}",&input[..3],&input[4..])}else{input.to_owned()};
    let code=Zeroizing::new(plain);
    if code.len()!=6 || !code.bytes().all(|byte|byte.is_ascii_digit()) {return Err(DeviceEnrollmentError::InvalidCode);}
    Ok(code)
}
fn fresh_code()->Result<Zeroizing<String>,DeviceEnrollmentError>{
    // Rejection sampling avoids a modulo bias in the one-million-code space.
    loop {let number=u32::from_be_bytes(random::<4>()?);if number<4_294_000_000{return Ok(Zeroizing::new(format!("{:06}",number%1_000_000)));}}
}
fn session_key(key: Vec<u8>,instance:&[u8;16],challenge:&[u8;32],host:&[u8],client:&[u8])->Zeroizing<[u8;32]>{
    let key=Zeroizing::new(key);let mut digest=Sha256::new();digest.update(SHORT_DOMAIN);digest.update(instance);digest.update(challenge);digest.update(host);digest.update(client);let transcript:[u8;32]=digest.finalize().into();let derived=Zeroizing::new(<[u8;32]>::from(Sha256::digest(&key)));crypt_key(&derived,&transcript,SHORT_DOMAIN)
}
fn udp(ip:Ipv4Addr,port:u16,discovery_listener:bool)->Result<UdpSocket,DeviceEnrollmentError>{
    let socket=Socket::new(Domain::IPV4,Type::DGRAM,Some(Protocol::UDP)).map_err(|_|DeviceEnrollmentError::Network)?;
    // No address reuse: ordinary concurrent listeners fail rather than sharing.
    let bind_ip=if discovery_listener && !ip.is_loopback(){Ipv4Addr::UNSPECIFIED}else{ip};
    socket.bind(&SocketAddrV4::new(bind_ip,port).into()).map_err(|_|DeviceEnrollmentError::Network)?;
    socket.set_multicast_if_v4(&ip).map_err(|_|DeviceEnrollmentError::Network)?;
    socket.set_multicast_ttl_v4(1).map_err(|_|DeviceEnrollmentError::Network)?;
    if discovery_listener && !ip.is_loopback(){socket.join_multicast_v4(&GROUP,&ip).map_err(|_|DeviceEnrollmentError::Network)?;}
    socket.set_nonblocking(true).map_err(|_|DeviceEnrollmentError::Network)?;Ok(socket.into())
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Endpoint{address:SocketAddrV4,instance:[u8;16]}
fn decode_response(packet:&[u8],source:SocketAddr,nonce:&[u8;16])->Option<Endpoint>{
    let SocketAddr::V4(source)=source else{return None;};
    if !allowed_address(*source.ip()) || packet.len()!=RESPONSE.len()+34 || !packet.starts_with(RESPONSE) || packet[RESPONSE.len()..RESPONSE.len()+16]!=nonce[..]{return None;}
    let tail=&packet[RESPONSE.len()+16..];let port=u16::from_be_bytes([tail[0],tail[1]]);if port==0{return None;}
    Some(Endpoint{address:SocketAddrV4::new(*source.ip(),port),instance:tail[2..].try_into().ok()?})
}
fn discover(interfaces:&[Ipv4Addr],target:SocketAddrV4,cancel:&AtomicBool)->Result<Vec<Endpoint>,DeviceEnrollmentError>{
    if interfaces.is_empty() || interfaces.len()>8 || interfaces.iter().any(|ip|!allowed_address(*ip)){return Err(DeviceEnrollmentError::InvalidAddress);}
    let sockets:Vec<_>=interfaces.iter().filter_map(|ip|udp(*ip,0,false).ok()).collect();if sockets.is_empty(){return Err(DeviceEnrollmentError::Network);}
    let nonce=random::<16>()?;let mut request=QUERY.to_vec();request.extend(nonce);let started=Instant::now();let deadline=started+DISCOVERY_TIME;let mut sent=0;let mut found=Vec::new();let mut first=None;
    loop {
        check(cancel,deadline)?;
        if started.elapsed()>=Duration::from_millis(sent*400) && sent<3 {for socket in &sockets{let _=socket.send_to(&request,target);}sent+=1;}
        for socket in &sockets {for _ in 0..16 {let mut packet=[0;128];match socket.recv_from(&mut packet){Ok((length,source))=>{if let Some(endpoint)=decode_response(&packet[..length],source,&nonce){if !found.contains(&endpoint) && found.len()<8{found.push(endpoint);first.get_or_insert(Instant::now());}}},Err(error) if error.kind()==std::io::ErrorKind::WouldBlock=>break,Err(_)=>break}}}
        if found.len()==8 || first.is_some_and(|time:Instant|time.elapsed()>=Duration::from_millis(150)){return Ok(found);}
        if started.elapsed()+Duration::from_millis(25)>=DISCOVERY_TIME{return Err(DeviceEnrollmentError::Network);}
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub struct ShortDeviceEnrollmentHost{listener:TcpListener,discovery:UdpSocket,reply:UdpSocket,endpoint:Endpoint,code:Zeroizing<String>,device:String,deadline:Instant}
impl ShortDeviceEnrollmentHost{
    pub fn bind(ip:Ipv4Addr,device:String,consent:bool)->Result<Self,DeviceEnrollmentError>{Self::bind_port(ip,device,consent,PORT)}
    fn bind_port(ip:Ipv4Addr,device:String,consent:bool,port:u16)->Result<Self,DeviceEnrollmentError>{
        if !consent{return Err(DeviceEnrollmentError::ConsentRequired);}device_name(&device)?;if !allowed_address(ip){return Err(DeviceEnrollmentError::InvalidAddress);}
        let listener=TcpListener::bind(SocketAddrV4::new(ip,0)).map_err(|_|DeviceEnrollmentError::Network)?;listener.set_nonblocking(true).map_err(|_|DeviceEnrollmentError::Network)?;
        let SocketAddr::V4(address)=listener.local_addr().map_err(|_|DeviceEnrollmentError::Network)? else{return Err(DeviceEnrollmentError::InvalidAddress);};
        Ok(Self{listener,discovery:udp(ip,port,true)?,reply:udp(ip,0,false)?,endpoint:Endpoint{address,instance:random::<16>()?},code:fresh_code()?,device,deadline:Instant::now()+LIFETIME})
    }
    pub fn code(&self)->Zeroizing<String>{Zeroizing::new(format!("{} {}",&self.code[..3],&self.code[3..]))}
    pub fn share(self,parent:&Path,profile_key:&[u8],cancel:&AtomicBool)->Result<DeviceEnrollmentResult,DeviceEnrollmentError>{
        self.share_with_artwork(parent,profile_key,cancel,false)
    }
    pub fn share_with_artwork(self,parent:&Path,profile_key:&[u8],cancel:&AtomicBool,include_artwork:bool)->Result<DeviceEnrollmentResult,DeviceEnrollmentError>{
        self.share_recording(parent,profile_key,cancel,include_artwork,false)
    }
    pub(crate) fn share_recording(self,parent:&Path,profile_key:&[u8],cancel:&AtomicBool,include_artwork:bool,record_new:bool)->Result<DeviceEnrollmentResult,DeviceEnrollmentError>{
        check(cancel,self.deadline)?;let store=ConfigurationStore::open_existing(parent)?;let(config,_)=store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;let recovery=config.backup_key()?;let recovery=std::str::from_utf8(&recovery).map_err(|_|ConfigurationError::InvalidKey)?;let artwork_key=if include_artwork {Some(config.artwork_api_key().ok_or(DeviceEnrollmentError::ArtworkUnavailable)?)}else{None};let mut replies=0;
        for _ in 0..MAX_ATTEMPTS {
            let mut stream=loop {check(cancel,self.deadline)?;
                // Bounded discovery work before accepting a TCP attempt. Neither
                // request nor response contains a password-derived verifier.
                for _ in 0..16 {let mut packet=[0;128];match self.discovery.recv_from(&mut packet){Ok((length,source))=>{if replies<256 && length==QUERY.len()+16 && packet[..QUERY.len()]==*QUERY {if let SocketAddr::V4(source)=source {if allowed_address(*source.ip()){let mut response=RESPONSE.to_vec();response.extend_from_slice(&packet[QUERY.len()..length]);response.extend(self.endpoint.address.port().to_be_bytes());response.extend(self.endpoint.instance);let _=self.reply.send_to(&response,source);replies+=1;}}}},Err(error) if error.kind()==std::io::ErrorKind::WouldBlock=>break,Err(_)=>return Err(DeviceEnrollmentError::Network)}}
                match self.listener.accept(){Ok((stream,SocketAddr::V4(source))) if allowed_address(*source.ip())=>break stream,Ok(_)=>continue,Err(error) if error.kind()==std::io::ErrorKind::WouldBlock=>std::thread::sleep(Duration::from_millis(20)),Err(_)=>return Err(DeviceEnrollmentError::Network)}
            };
            configure(&stream)?;let deadline=self.deadline.min(Instant::now()+ATTEMPT_TIME);
            let authenticated=(||{
                let challenge=random::<32>()?;let(state,message)=Spake2::<Ed25519Group>::start_b(&Password::new(self.code.as_bytes()),&Identity::new(CLIENT),&Identity::new(HOST));
                let mut greeting=SHORT_DOMAIN.to_vec();greeting.extend(self.endpoint.instance);greeting.extend(challenge);greeting.extend_from_slice(&message);send(&mut stream,&greeting,cancel,deadline)?;
                let peer=receive(&mut stream,cancel,deadline)?;if peer.len()!=33{return Err(DeviceEnrollmentError::Authentication);}
                let key=session_key(state.finish(&peer).map_err(|_|DeviceEnrollmentError::Authentication)?,&self.endpoint.instance,&challenge,&message,&peer);
                let request=receive(&mut stream,cancel,deadline)?;let clear=open(&key,&challenge,b"hello",&request)?;let hello:Hello=serde_json::from_slice(&clear).map_err(|_|DeviceEnrollmentError::Authentication)?;device_name(&hello.device)?;let bound=exchange_challenge(&challenge,&hello.nonce)?;Ok::<_,DeviceEnrollmentError>((key,bound,hello))
            })();
            let(key,challenge,hello)=match authenticated{Ok(value)=>value,Err(_)=>{check(cancel,self.deadline)?;continue;}};
            // One authenticated joining device consumes this code permanently,
            // including lost grant/receipt. Never re-send it to another peer.
            let clear=Zeroizing::new(serde_json::to_vec(&Grant{device:&self.device,recovery_key:recovery,artwork_key}).map_err(|_|DeviceEnrollmentError::Authentication)?);let cipher=seal(&key,&challenge,b"grant",&clear)?;
            send(&mut stream,&cipher,cancel,deadline).map_err(|_|DeviceEnrollmentError::ConfirmationLost)?;
            let receipt=receive(&mut stream,cancel,deadline).and_then(|cipher|open(&key,&challenge,b"receipt",&cipher)).map_err(|_|DeviceEnrollmentError::ConfirmationLost)?;
            if receipt.as_slice()==b"vault-mismatch" {return Err(DeviceEnrollmentError::VaultMismatch);}
            let mut drive_check="unchecked";
            let verified_existing=receipt.as_slice()==b"vault-matched";
            if !verified_existing && !valid_receipt(&receipt,artwork_key.is_some()){return Err(DeviceEnrollmentError::ConfirmationLost);}
            if verified_existing || (record_new && receipt.as_slice()==b"profile-created") {
                let (mut current,revision)=store.load(profile_key)?.ok_or(ConfigurationError::InvalidStore)?;
                if current.backup_key_context()?!=config.backup_key_context()? {return Err(DeviceEnrollmentError::VaultMismatch);}
                if current.last_paired_device()!=Some(hello.device.as_str()) {
                    current.remember_pairing(&hello.device)?;
                    store.save(&current,profile_key,Some(&revision))?;
                }
                if verified_existing {
                    drive_check=compare_drive(&mut stream,&key,&challenge,&current,true,cancel,deadline).unwrap_or("unchecked");
                }
            }
            return Ok(DeviceEnrollmentResult{device:hello.device,profile_created:false,confirmed_to_host:true,artwork_copied:!verified_existing && artwork_key.is_some(),verified_existing,drive_check});
        }Err(DeviceEnrollmentError::AttemptsExhausted)
    }
}
impl PendingDeviceEnrollment{
    pub fn receive_short(code:&str,device:&str,interfaces:&[Ipv4Addr],consent:bool,cancel:&AtomicBool)->Result<Self,DeviceEnrollmentError>{
        if !consent{return Err(DeviceEnrollmentError::ConsentRequired);}device_name(device)?;let code=numeric_code(code)?;
        let destination=if interfaces.iter().all(Ipv4Addr::is_loopback){Ipv4Addr::LOCALHOST}else{GROUP};
        let endpoints=discover(interfaces,SocketAddrV4::new(destination,PORT),cancel)?;let mut error=DeviceEnrollmentError::Authentication;
        for endpoint in endpoints{check(cancel,Instant::now()+ATTEMPT_TIME)?;match Self::receive_endpoint(&code,device,endpoint,cancel){Ok(pending)=>return Ok(pending),Err(DeviceEnrollmentError::Cancelled)=>return Err(DeviceEnrollmentError::Cancelled),Err(next)=>error=next}}
        Err(error)
    }
    fn receive_endpoint(code:&str,device:&str,endpoint:Endpoint,cancel:&AtomicBool)->Result<Self,DeviceEnrollmentError>{
        let deadline=Instant::now()+ATTEMPT_TIME;check(cancel,deadline)?;
        let mut stream=TcpStream::connect_timeout(&endpoint.address.into(),Duration::from_secs(2)).map_err(|_|DeviceEnrollmentError::Network)?;configure(&stream)?;
        let greeting=receive(&mut stream,cancel,deadline)?;
        if greeting.len()!=SHORT_DOMAIN.len()+81 || !greeting.starts_with(SHORT_DOMAIN) || greeting[SHORT_DOMAIN.len()..SHORT_DOMAIN.len()+16]!=endpoint.instance{return Err(DeviceEnrollmentError::Authentication);}
        let challenge=greeting[SHORT_DOMAIN.len()+16..SHORT_DOMAIN.len()+48].try_into().map_err(|_|DeviceEnrollmentError::Authentication)?;let message=&greeting[SHORT_DOMAIN.len()+48..];
        let(state,ours)=Spake2::<Ed25519Group>::start_a(&Password::new(code.as_bytes()),&Identity::new(CLIENT),&Identity::new(HOST));send(&mut stream,&ours,cancel,deadline)?;
        let secret=session_key(state.finish(message).map_err(|_|DeviceEnrollmentError::Authentication)?,&endpoint.instance,&challenge,message,&ours);
        let nonce=URL_SAFE_NO_PAD.encode(random::<32>()?);let hello=serde_json::to_vec(&Hello{device:device.into(),nonce:nonce.clone()}).map_err(|_|DeviceEnrollmentError::InvalidDevice)?;send(&mut stream,&seal(&secret,&challenge,b"hello",&hello)?,cancel,deadline)?;
        let challenge=exchange_challenge(&challenge,&nonce)?;let response=receive(&mut stream,cancel,deadline)?;let clear=open(&secret,&challenge,b"grant",&response)?;let grant:ReceivedGrant=serde_json::from_slice(&clear).map_err(|_|DeviceEnrollmentError::Authentication)?;grant.validate()?;
        Ok(Self{stream,invite:Invitation{address:endpoint.address,secret},challenge,grant,deadline,artwork_only:false,verify_only:false})
    }
}

#[cfg(test)] mod tests;
