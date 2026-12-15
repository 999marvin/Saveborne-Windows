use super::*;
use crate::{ConfigurationStore, PairingAuthority, PairingRequest, SaveborneConfiguration};
use std::io::Write;
use std::net::{TcpListener, TcpStream};

fn identity(name: &str, port: u16) -> PairingIdentity {
    PairingIdentity::new(
        name.into(),
        port,
        format!("synthetic-{name}-token-at-least-sixteen-characters"),
    )
    .unwrap()
}
fn read_request(stream: &mut TcpStream) -> (String, Vec<u8>) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).unwrap();
        header.push(byte[0]);
        assert!(header.len() < 16384);
    }
    let text = String::from_utf8(header).unwrap();
    let length = text
        .split("\r\n")
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .unwrap()
        .parse::<usize>()
        .unwrap();
    assert!(length <= 16384);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    (text, body)
}
fn respond(stream: &mut TcpStream, body: &[u8]) {
    stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).as_bytes()).unwrap();
    stream.write_all(body).unwrap();
}
struct Fixture(std::path::PathBuf);
impl Fixture {
    fn new() -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("saveborne-lan-{}-{unique}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.0.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&self.0).unwrap(), expected);
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn profile_peer_workflow_pairs_reopens_checks_and_never_returns_credentials() {
    let fixture = Fixture::new();
    let legacy = fixture.0.join("legacy.json");
    let original = serde_json::to_vec(&serde_json::json!({"config_version":4,
        "server":{"token":"synthetic-client-token-at-least-sixteen-characters"},
        "cloud":{"recovery_key":"a".repeat(64)}}))
    .unwrap();
    std::fs::write(&legacy, &original).unwrap();
    let config = SaveborneConfiguration::import_v5(&legacy).unwrap();
    let key = [b'7'; 64];
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    store.save(&config, &key, None).unwrap();
    let summary =
        crate::run_profile_peer_job(&fixture.0, &key, crate::PeerAction::Summary {}).unwrap();
    assert!(!summary.peer.paired && !summary.connection_verified);
    assert!(matches!(
        crate::run_profile_peer_job(
            &fixture.0,
            &key,
            crate::PeerAction::Check {
                allow_legacy_lan: false
            }
        ),
        Err(crate::PeerJobError::LegacyConsentRequired)
    ));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut authority = PairingAuthority::new(identity("host", port));
    authority.set_enabled(true);
    let code = authority.code(600).unwrap();
    let server = std::thread::spawn(move || {
        for step in 0..if cfg!(windows) { 8 } else { 5 } {
            let (mut stream, ip) = listener.accept().unwrap();
            let (header, bytes) = read_request(&mut stream);
            let reply = match step {
                0 => {
                    assert!(header.starts_with("POST /api/pair/challenge "));
                    serde_json::to_vec(&authority.challenge(ip.ip(), 600).unwrap()).unwrap()
                }
                1 => {
                    assert!(header.starts_with("POST /api/pair/finish "));
                    let request = serde_json::from_slice(&bytes).unwrap();
                    serde_json::to_vec(&authority.finish(ip.ip(), 600, &request).unwrap().0)
                        .unwrap()
                }
                2 | 3 | 5 => {
                    let path = header.split_whitespace().nth(1).unwrap();
                    let challenge = path
                        .strip_prefix("/api/transport-proof?challenge=")
                        .unwrap();
                    assert!(!header.contains("X-Marvin-Token"));
                    serde_json::to_vec(&serde_json::json!({"proof":legacy_transport_proof(&identity("host",port),challenge).unwrap()})).unwrap()
                }
                _ => {
                    assert!(header.starts_with("GET /api/targets "));
                    assert!(header.contains(
                        "X-Marvin-Token: synthetic-host-token-at-least-sixteen-characters"
                    ));
                    br#"{"ok":true,"targets":[{"id":"custom:fixture","kind":"FILE","exists":false,"size":0,"signature":null}]}"#.to_vec()
                }
            };
            respond(&mut stream, &reply);
        }
    });
    let action = crate::PeerAction::Pair {
        host: "127.0.0.1".into(),
        port,
        device: "Fixture client".into(),
        code: Zeroizing::new(code.clone()),
        allow_legacy_lan: true,
    };
    let paired = crate::run_profile_peer_job(&fixture.0, &key, action).unwrap();
    assert!(paired.connection_verified && paired.peer.paired);
    assert_eq!(paired.peer.device, "host");
    let safe = serde_json::to_string(&paired).unwrap();
    assert!(!safe.contains("token") && !safe.contains("recovery_key") && !safe.contains(&code));
    let (reopened, revision) = store.load(&key).unwrap().unwrap();
    assert_eq!(revision.sequence, 2);
    assert_eq!(
        reopened.backup_key().unwrap().as_slice(),
        b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    assert_eq!(reopened.paired_peer().unwrap().device, "host");
    let snapshot =
        crate::run_profile_peer_job(&fixture.0, &key, crate::PeerAction::Summary {}).unwrap();
    assert!(!snapshot.connection_verified);
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let parent = fixture.0.as_os_str().encode_wide().collect::<Vec<_>>();
        let request = br#"{"action":"check","allow_legacy_lan":true}"#;
        let mut output = vec![0; 65536];
        assert_eq!(
            unsafe {
                crate::profile_peer_ffi::saveborne_profile_peer(
                    parent.as_ptr(),
                    parent.len(),
                    key.as_ptr(),
                    key.len(),
                    request.as_ptr(),
                    request.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            },
            0
        );
        let text =
            String::from_utf16(&output[..output.iter().position(|v| *v == 0).unwrap()]).unwrap();
        let result: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(result["target_count"], 1);
        assert_eq!(result["available_saves"], 0);
        assert!(!text.contains("token") && !text.contains("recovery_key"));
    }
    #[cfg(not(windows))]
    {
        let result = crate::run_profile_peer_job(
            &fixture.0,
            &key,
            crate::PeerAction::Check {
                allow_legacy_lan: true,
            },
        )
        .unwrap();
        assert_eq!(result.target_count, Some(1));
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let parent = fixture.0.as_os_str().encode_wide().collect::<Vec<_>>();
        let request=serde_json::to_vec(&serde_json::json!({"allow_legacy_lan":true,"scan":{"locations":{"documents":fixture.0.join("empty-docs"),"roaming":fixture.0.join("empty-roaming"),"local":fixture.0.join("empty-local")},"config":fixture.0.join("must-not-be-opened.json")}})).unwrap();
        let mut output = vec![0; 65536];
        assert_eq!(
            unsafe {
                crate::profile_peer_ffi::saveborne_profile_compare(
                    parent.as_ptr(),
                    parent.len(),
                    key.as_ptr(),
                    key.len(),
                    request.as_ptr(),
                    request.len(),
                    output.as_mut_ptr(),
                    output.len(),
                )
            },
            0
        );
        let text =
            String::from_utf16(&output[..output.iter().position(|v| *v == 0).unwrap()]).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["observation_only"], true);
        assert_eq!(value["rows"][0]["status"], "remote_only");
        assert!(!text.contains("token"));
    }
    server.join().unwrap();
    assert_eq!(store.load(&key).unwrap().unwrap().1.sequence, 2); // Checks are read-only.
    assert_eq!(std::fs::read(&legacy).unwrap(), original);
}

#[test]
fn failed_profile_peer_proof_preserves_previous_peer_and_profile_generation() {
    let fixture = Fixture::new();
    let legacy = fixture.0.join("legacy.json");
    std::fs::write(&legacy,br#"{"config_version":4,"server":{"token":"synthetic-client-token-at-least-sixteen-characters"}}"#).unwrap();
    let mut config = SaveborneConfiguration::import_v5(&legacy).unwrap();
    config.accept_paired_peer(&PairedPeer::from_identity(
        "old-peer.invalid".into(),
        identity("old", 40000),
    ));
    let old_key = config.paired_peer().unwrap().trusted_key();
    let key = [b'8'; 64];
    let store = ConfigurationStore::open(&fixture.0).unwrap();
    store.save(&config, &key, None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut authority = PairingAuthority::new(identity("host", port));
    authority.set_enabled(true);
    let code = authority.code(600).unwrap();
    let server = std::thread::spawn(move || {
        for step in 0..3 {
            let (mut stream, ip) = listener.accept().unwrap();
            let (_, bytes) = read_request(&mut stream);
            let reply = match step {
                0 => serde_json::to_vec(&authority.challenge(ip.ip(), 600).unwrap()).unwrap(),
                1 => serde_json::to_vec(
                    &authority
                        .finish(ip.ip(), 600, &serde_json::from_slice(&bytes).unwrap())
                        .unwrap()
                        .0,
                )
                .unwrap(),
                _ => serde_json::to_vec(&serde_json::json!({"proof":"0".repeat(64)})).unwrap(),
            };
            respond(&mut stream, &reply);
        }
    });
    let action = crate::PeerAction::Pair {
        host: "127.0.0.1".into(),
        port,
        device: "Fixture client".into(),
        code: Zeroizing::new(code),
        allow_legacy_lan: true,
    };
    assert!(matches!(
        crate::run_profile_peer_job(&fixture.0, &key, action),
        Err(crate::PeerJobError::Lan(LanError::Authentication))
    ));
    server.join().unwrap();
    let (config, revision) = store.load(&key).unwrap().unwrap();
    assert_eq!(revision.sequence, 1);
    assert_eq!(config.paired_peer().unwrap().trusted_key(), old_key);
}

#[test]
fn profile_peer_requires_imported_identity_and_strict_native_input() {
    let fixture = Fixture::new();
    let legacy = fixture.0.join("legacy.json");
    std::fs::write(&legacy, br#"{"config_version":4}"#).unwrap();
    let key = [b'9'; 64];
    ConfigurationStore::open(&fixture.0)
        .unwrap()
        .save(
            &SaveborneConfiguration::import_v5(&legacy).unwrap(),
            &key,
            None,
        )
        .unwrap();
    let pair = |allowed| crate::PeerAction::Pair {
        host: "never-resolve.invalid".into(),
        port: 12345,
        device: "test".into(),
        code: Zeroizing::new("123456".into()),
        allow_legacy_lan: allowed,
    };
    assert!(matches!(
        crate::run_profile_peer_job(&fixture.0, &key, pair(false)),
        Err(crate::PeerJobError::LegacyConsentRequired)
    ));
    assert!(matches!(
        crate::run_profile_peer_job(&fixture.0, &key, pair(true)),
        Err(crate::PeerJobError::MissingIdentity)
    ));
    for bad in [
        br#"{"action":"check","allow_legacy_lan":true,"allow_legacy_lan":false}"#.as_slice(),
        br#"{"action":"summary","token":"must-not-be-accepted"}"#,
    ] {
        assert!(serde_json::from_slice::<crate::PeerAction>(bad).is_err());
    }
}

#[test]
fn loopback_enrollment_persists_both_peers_and_authenticates_the_pinned_endpoint() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut authority = PairingAuthority::new(identity("host", port));
    authority.set_enabled(true);
    let code = authority.code(600).unwrap();
    let root = fixture.0.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, ip) = listener.accept().unwrap();
        let (header, _) = read_request(&mut stream);
        assert!(header.starts_with("POST /api/pair/challenge "));
        let challenge = authority.challenge(ip.ip(), 600).unwrap();
        respond(&mut stream, &serde_json::to_vec(&challenge).unwrap());
        drop(stream);
        let (mut stream, ip) = listener.accept().unwrap();
        let (header, bytes) = read_request(&mut stream);
        assert!(header.starts_with("POST /api/pair/finish "));
        let request: PairingRequest = serde_json::from_slice(&bytes).unwrap();
        let (response, peer) = authority.finish(ip.ip(), 600, &request).unwrap();
        let legacy = root.join("legacy.json");
        std::fs::write(&legacy, b"{\"config_version\":4}").unwrap();
        let mut config = SaveborneConfiguration::import_v5(&legacy).unwrap();
        config.accept_paired_peer(&peer);
        let store = ConfigurationStore::open(&root).unwrap();
        let key = [b'6'; 64];
        store.save(&config, &key, None).unwrap();
        assert_eq!(
            store
                .load(&key)
                .unwrap()
                .unwrap()
                .0
                .paired_peer()
                .unwrap()
                .trusted_key(),
            peer.trusted_key()
        );
        respond(&mut stream, &serde_json::to_vec(&response).unwrap());
        drop(stream);
        let (mut stream, _) = listener.accept().unwrap();
        let (header, _) = read_request(&mut stream);
        let path = header.split_whitespace().nth(1).unwrap();
        let challenge = path
            .strip_prefix("/api/transport-proof?challenge=")
            .unwrap();
        let proof = legacy_transport_proof(&identity("host", port), challenge).unwrap();
        respond(
            &mut stream,
            &serde_json::to_vec(&serde_json::json!({"proof":proof})).unwrap(),
        );
        peer.trusted_key()
    });
    let endpoint = PinnedLanEndpoint::resolve("127.0.0.1", port, Duration::from_secs(10)).unwrap();
    let address = endpoint.address();
    let peer = endpoint.pair(&identity("client", 40000), &code).unwrap();
    endpoint.authenticate(&peer).unwrap();
    assert_eq!(endpoint.address(), address);
    assert_eq!(
        peer.trusted_key(),
        PairedPeer::from_identity("127.0.0.1".into(), identity("host", port)).trusted_key()
    );
    assert_eq!(
        server.join().unwrap(),
        PairedPeer::from_identity("127.0.0.1".into(), identity("client", 40000)).trusted_key()
    );
}

#[test]
fn bounded_http_refuses_redirects_oversize_ambiguous_and_truncated_bodies() {
    for response in [
        "HTTP/1.1 302 Found\r\nLocation: http://untrusted.invalid/\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 1000000000\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort",
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            read_request(&mut stream);
            stream.write_all(response.as_bytes()).unwrap();
        });
        let endpoint =
            PinnedLanEndpoint::resolve("127.0.0.1", port, Duration::from_secs(5)).unwrap();
        assert!(endpoint.pair(&identity("client", 40000), "123456").is_err());
        server.join().unwrap();
    }
    assert!(
        PinnedLanEndpoint::resolve("host\r\nInjected: yes", 40000, Duration::from_secs(5)).is_err()
    );
}

#[test]
fn proof_rejects_wrong_tokens_tampering_and_other_challenges() {
    let challenge = "01".repeat(32);
    let expected = legacy_transport_proof(&identity("host", 40000), &challenge).unwrap();
    assert!(
        verify_proof(
            "synthetic-host-token-at-least-sixteen-characters",
            &challenge,
            &expected
        )
        .is_ok()
    );
    assert!(verify_proof("wrong-token", &challenge, &expected).is_err());
    assert!(
        verify_proof(
            "synthetic-host-token-at-least-sixteen-characters",
            &"02".repeat(32),
            &expected
        )
        .is_err()
    );
    assert!(
        verify_proof(
            "synthetic-host-token-at-least-sixteen-characters",
            &challenge,
            &"0".repeat(64)
        )
        .is_err()
    );
}
