use super::*;
fn identity(name: &str) -> PairingIdentity {
    PairingIdentity::new(
        name.into(),
        40000,
        format!("synthetic-{name}-token-at-least-sixteen-characters"),
    )
    .unwrap()
}
fn ip() -> IpAddr {
    "127.0.0.1".parse().unwrap()
}
fn authority() -> PairingAuthority {
    let mut a = PairingAuthority::new(identity("host"));
    a.set_enabled(true);
    a
}

#[test]
fn v5_windows_code_and_bidirectional_encrypted_exchange_keep_credentials_private() {
    let mut host = authority();
    let code = host.code(600).unwrap();
    assert_eq!(code, host.code(899).unwrap());
    assert!(code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()));
    assert_eq!(pairing_seconds_remaining(899), 1);
    assert_eq!(pairing_seconds_remaining(900), 300);
    let challenge = host.challenge(ip(), 600).unwrap();
    let (pending, request) = PendingPairing::begin(
        "127.0.0.1".into(),
        &identity("client"),
        &challenge,
        &format!("{}-{}", &code[..3], &code[3..]),
    )
    .unwrap();
    let wire = serde_json::to_string(&request).unwrap();
    assert!(!wire.contains("synthetic-client-token"));
    let (response, host_peer) = host.finish(ip(), 600, &request).unwrap();
    let client_peer = pending.complete(&response).unwrap();
    assert_eq!(host_peer.token.as_str(), identity("client").token.as_str());
    assert_eq!(client_peer.token.as_str(), identity("host").token.as_str());
    assert!(matches!(
        host.finish(ip(), 600, &request),
        Err(PairingError::Expired)
    ));
    let mut renamed = client_peer;
    let key = renamed.trusted_key();
    renamed.host = "192.168.1.2".into();
    assert_eq!(key, renamed.trusted_key());
    assert!(!key.contains("synthetic"));
}

#[test]
fn wrong_code_ip_expiry_and_rate_limits_never_return_enrollment() {
    let mut host = authority();
    let challenge = host.challenge(ip(), 600).unwrap();
    let correct = host.code(600).unwrap();
    let wrong = format!("{:06}", (correct.parse::<u32>().unwrap() + 1) % 1_000_000);
    let (_, request) =
        PendingPairing::begin("127.0.0.1".into(), &identity("client"), &challenge, &wrong).unwrap();
    assert!(matches!(
        host.finish(ip(), 600, &request),
        Err(PairingError::Authentication)
    ));
    assert!(matches!(
        host.finish(ip(), 600, &request),
        Err(PairingError::Expired)
    ));
    let challenge = host.challenge(ip(), 600).unwrap();
    let (_, request) = PendingPairing::begin(
        "127.0.0.1".into(),
        &identity("client"),
        &challenge,
        &correct,
    )
    .unwrap();
    assert!(matches!(
        host.finish("127.0.0.2".parse().unwrap(), 600, &request),
        Err(PairingError::Expired)
    ));
    let challenge = host.challenge(ip(), 600).unwrap();
    let (_, request) = PendingPairing::begin(
        "127.0.0.1".into(),
        &identity("client"),
        &challenge,
        &correct,
    )
    .unwrap();
    assert!(matches!(
        host.finish(ip(), 690, &request),
        Err(PairingError::Expired)
    ));
    let mut host = authority();
    let request = PairingRequest {
        protocol: 1,
        session_id: "missing".into(),
        sealed: Sealed {
            nonce: String::new(),
            ciphertext: String::new(),
        },
    };
    for _ in 0..5 {
        assert!(matches!(
            host.finish(ip(), 600, &request),
            Err(PairingError::Expired)
        ));
    }
    assert!(matches!(
        host.challenge(ip(), 600),
        Err(PairingError::RateLimited)
    ));
    assert!(host.challenge(ip(), 900).is_ok());
    assert!(matches!(
        host.challenge(ip(), 899),
        Err(PairingError::ClockMovedBackwards)
    ));
    host.set_enabled(false);
    assert!(matches!(
        host.challenge(ip(), 900),
        Err(PairingError::Disabled)
    ));
}

#[test]
fn previous_window_code_only_works_within_v5_thirty_second_grace() {
    for (now, success) in [(930, true), (931, false)] {
        let mut host = authority();
        let code = host.code(899).unwrap();
        let challenge = host.challenge(ip(), 899).unwrap();
        let (_, request) =
            PendingPairing::begin("127.0.0.1".into(), &identity("client"), &challenge, &code)
                .unwrap();
        assert_eq!(host.finish(ip(), now, &request).is_ok(), success);
    }
}

#[cfg(windows)]
#[test]
fn pbkdf2_key_matches_independent_windows_cng_implementation() {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptOpenAlgorithmProvider(
            handle: *mut *mut c_void,
            algorithm: *const u16,
            implementation: *const u16,
            flags: u32,
        ) -> i32;
        fn BCryptDeriveKeyPBKDF2(
            handle: *mut c_void,
            password: *const u8,
            password_len: u32,
            salt: *const u8,
            salt_len: u32,
            iterations: u64,
            output: *mut u8,
            output_len: u32,
            flags: u32,
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
    }
    let mut handle = std::ptr::null_mut();
    let algorithm: Vec<u16> = "SHA256\0".encode_utf16().collect();
    assert_eq!(
        unsafe {
            BCryptOpenAlgorithmProvider(&mut handle, algorithm.as_ptr(), std::ptr::null(), 8)
        },
        0
    );
    let challenge: [u8; 24] = std::array::from_fn(|i| i as u8);
    let mut salt = b"marvin-legacy-pair-v1|".to_vec();
    salt.extend_from_slice(&challenge);
    let mut expected = Zeroizing::new([0u8; 32]);
    let status = unsafe {
        BCryptDeriveKeyPBKDF2(
            handle,
            b"123456".as_ptr(),
            6,
            salt.as_ptr(),
            salt.len() as u32,
            200_000,
            expected.as_mut_ptr(),
            32,
            0,
        )
    };
    unsafe { BCryptCloseAlgorithmProvider(handle, 0) };
    assert_eq!(status, 0);
    assert_eq!(*derive_key("123-456", &challenge).unwrap(), *expected);
}
