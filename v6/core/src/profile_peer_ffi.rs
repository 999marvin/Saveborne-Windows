use crate::{LanError, PeerJobError};
use zeroize::Zeroizing;

pub(crate) fn status(error: PeerJobError) -> u32 {
    match error {
        PeerJobError::Configuration(e) => crate::profile_ffi::status(e),
        PeerJobError::NoPeer => 30,
        PeerJobError::MissingIdentity => 31,
        PeerJobError::LegacyConsentRequired => 32,
        PeerJobError::InvalidPairingInput => 35,
        PeerJobError::Lan(LanError::Authentication) => 34,
        PeerJobError::Lan(LanError::InvalidEndpoint | LanError::Pairing) => 35,
        PeerJobError::Lan(LanError::Rejected) => 36,
        PeerJobError::Lan(LanError::InvalidResponse) => 37,
        PeerJobError::Lan(_) => 33,
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CompareRequest {
    scan: crate::WindowsScanRequest,
    allow_legacy_lan: bool,
}
/// Authenticated read-only comparison. Never consumes an approval or writes a save,
/// profile generation, baseline or remote configuration.
/// # Safety
/// Same independent readable inputs/writable UTF-16 output contract as profile_peer;
/// output capacity is 4096..=1048576 units, request is at most 1 MiB.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_compare(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=1048576).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null() || key_len != 64 || request.is_null() || !(1..=1048576).contains(&request_len)
    {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let request: CompareRequest = serde_json::from_slice(request).map_err(|_| 1u32)?;
        if !request.allow_legacy_lan {
            return Err(32);
        }
        let (config, _) = crate::ConfigurationStore::open_existing(std::path::Path::new(&parent))
            .map_err(crate::profile_ffi::status)?
            .load(&key)
            .map_err(crate::profile_ffi::status)?
            .ok_or(3u32)?;
        let peer = config.paired_peer().map_err(|_| 30u32)?;
        let endpoint = crate::PinnedLanEndpoint::resolve(
            &peer.host,
            peer.port,
            config.peer_timeout().map_err(crate::profile_ffi::status)?,
        )
        .map_err(|e| status(e.into()))?;
        let session = endpoint
            .legacy_session(&peer, crate::LegacyLanAccess::AllowCleartextCredentials)
            .map_err(|e| status(e.into()))?;
        let remote = session.targets().map_err(|e| status(e.into()))?;
        let local = crate::batch_discovery::discover_windows_profile(request.scan, &config)
            .map_err(|_| 2u32)?;
        let rows = crate::compare_saves(
            &config,
            &local,
            &remote,
            &peer.trusted_key(),
            &std::sync::atomic::AtomicBool::new(false),
        )
        .map_err(|_| 39u32)?;
        // Compare by stable logical IDs, not inventory order or display labels.
        let current = session.targets().map_err(|e| status(e.into()))?;
        let identity = |targets: &[crate::RemoteTarget]| {
            targets
                .iter()
                .map(|t| {
                    (
                        t.id.clone(),
                        (t.kind.clone(), t.exists, t.signature.clone()),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        if identity(&remote) != identity(&current) {
            return Err(38);
        }
        let result =
            serde_json::json!({"peer":config.peer_overview(),"observation_only":true,"rows":rows});
        crate::native_json::utf16_result(&result, capacity).map_err(|_| 37u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
/// Explicit enrollment/check; summary is entirely offline. Output is safe metadata.
/// # Safety
/// Parent/request/key point to their readable UTF-16/UTF-8/byte lengths. Output is
/// a separate aligned writable buffer of capacity UTF-16 units. Host clears its
/// own secret inputs. Network actions run synchronously on the caller's worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_profile_peer(
    parent: *const u16,
    parent_len: usize,
    key: *const u8,
    key_len: usize,
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    capacity: usize,
) -> u32 {
    if output.is_null() || !(4096..=65536).contains(&capacity) {
        return 1;
    }
    unsafe { output.write(0) };
    if key.is_null() || key_len != 64 || request.is_null() || !(1..=16384).contains(&request_len) {
        return 1;
    }
    let Some(parent) = (unsafe { crate::windows_path(parent, parent_len) }) else {
        return 1;
    };
    let key = Zeroizing::new(unsafe { std::slice::from_raw_parts(key, key_len) }.to_vec());
    let request =
        Zeroizing::new(unsafe { std::slice::from_raw_parts(request, request_len) }.to_vec());
    match std::panic::catch_unwind(|| -> Result<Vec<u16>, u32> {
        let action: crate::PeerAction = serde_json::from_slice(&request).map_err(|_| 1u32)?;
        let result = crate::run_profile_peer_job(std::path::Path::new(&parent), &key, action)
            .map_err(status)?;
        crate::native_json::utf16_result(&result, capacity).map_err(|_| 37u32)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(code)) => code,
        Err(_) => 7,
    }
}
