//! Saveborne discovery, encrypted local snapshots and read-only recovery review.

use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag, aead::AeadInPlace};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use zeroize::Zeroizing;

mod adapters;
mod wii_metadata;
mod lichii_save;
mod batch_discovery;
mod configuration;
mod recovery_export;
mod profile_onboarding;
pub use profile_onboarding::create_profile_from_recovery_key_file;
pub use recovery_export::{
    RecoveryConfirmationError, RecoveryConfirmationResult, confirm_profile_recovery_key_file,
};
pub use recovery_export::{RecoveryExportError, RecoveryExportResult, export_profile_recovery_key};
#[cfg(windows)]
mod profile_ffi;
#[cfg(all(windows, feature = "experimental-restore"))]
mod recovery_ffi;
#[cfg(windows)]
mod target_settings_ffi;
pub use batch_discovery::{
    WindowsScanRequest, cemu_destination_safe, discover_windows,
    discover_windows_retro_rewind_files,
};
pub use configuration::{
    CloudAccountOverview, CloudRouteOverview, ConfigurationError, ConfigurationRevision,
    ConfigurationStore, CustomTargetSettings, ProfileCloudOverview, SaveborneConfiguration,
    TargetEdit, TargetKind, TargetSettingsError, TargetSettingsView, edit_profile_target_settings,
    read_profile_cloud_overview, read_profile_target_settings,
};
mod discovery;
mod discovery_fs;
mod emulator_settings;
mod game_catalog;
#[cfg(windows)]
mod media_ffi;
mod title_identity;
pub use game_catalog::{CatalogDiscoveryBinding, CatalogDiscoveryReport};
mod location_catalog;
pub use game_catalog::{
    AliasResolution, CatalogAlias, CatalogCursor, CatalogError, CatalogGame, CatalogGameRow,
    CatalogInstance, CatalogPage, CatalogSource, GameCatalog, GameIdentity,
};
mod location_search;
pub use location_catalog::{load_location_catalog, save_location_catalog};
mod google_drive;
mod google_oauth;
pub use google_oauth::{
    GoogleAuthorizationCode, GoogleDriveAccount, GoogleOAuthClient, GoogleOAuthError,
    GoogleTokenGrant, PendingGoogleAuthorization, VerifiedGoogleDriveAccount,
};
mod http_client;
mod updates;
pub use google_drive::{
    DownloadedDriveSnapshot, DriveAccessToken, DriveError, DriveRevisionPublication,
    DriveSnapshotPublication, DriveSnapshotReceipt, DriveVault, DriveVaultCreation, GoogleDrive,
    GoogleDriveVaults, PublishedDriveRevision, TransferPhase, TransferProgress,
    VerifiedDriveHistory,
};
mod lan;
mod peer_download;
pub use peer_download::{
    DownloadLimits, LegacyLanAccess, RemoteTarget, VerifiedArchive, VerifiedLanSession,
};
#[cfg(windows)]
mod location_ffi;
mod native_json;
mod pairing;
mod device_enrollment;
pub use device_enrollment::{DeviceEnrollmentError, DeviceEnrollmentHost, DeviceEnrollmentResult, PendingDeviceEnrollment, ShortDeviceEnrollmentHost};
#[cfg(windows)]
mod device_enrollment_ffi;
mod profile_cloud;
mod cloud_budget;
mod profile_cloud_sync;
mod profile_cloud_launch;
#[cfg(feature="experimental-restore")]
mod preplay_receive;
mod launch_settings;
mod background_sync;
mod launch_discovery;
mod rom_library;
mod profile_setup;
pub use profile_setup::{
    GoogleSetupOperation, GoogleSetupResult, SetupVaultEntry, run_profile_google_setup,
};
mod profile_google;
mod profile_publication;
mod profile_snapshot;
pub use profile_google::{GoogleConnectRequest, GoogleConnectResult, run_profile_google_connect};
#[cfg(windows)]
mod profile_cloud_ffi;
mod profile_peer;
pub use profile_cloud::{
    CloudProfileAction, CloudProfileError, CloudProfileEvent, CloudProfilePhase,
    CloudProfileResult, run_profile_cloud_job,
};
#[cfg(windows)]
mod profile_peer_ffi;
pub use profile_peer::{
    PeerAction, PeerJobError, PeerJobResult, PeerOverview, run_profile_peer_job,
};
mod process_guard;
pub use process_guard::{
    InventoryProcessGuard, OperationProcessGuard, ProcessBlock, ProcessPlatform, ProcessRecord,
    ProcessSnapshot, check_process_guard,
};
#[cfg(windows)]
mod process_ffi;
pub use lan::{LanError, PinnedLanEndpoint, legacy_transport_proof};
pub use pairing::{
    PairedPeer, PairingAuthority, PairingChallenge, PairingError, PairingIdentity, PairingRequest,
    PairingResponse, PendingPairing, pairing_code, pairing_seconds_remaining,
};
mod payload;
mod peer_targets;
pub use peer_targets::{target_from_adapter_id, validate_adapter_destination};
mod quiver;
mod windows_roots;
pub use location_search::{
    ExecutableLocation, LocationSearch, LocationSearchProgress, SaveLocationHint, SaveLocationKind,
};
pub use windows_roots::{WindowsLocations, windows_save_roots};
mod cloud_history;
mod discovery_context;
mod game_lifecycle;
mod launch_bindings;
mod profile_launch;
mod session_capture;
mod session_sources;
pub use profile_launch::{
    LaunchExecutionError, LaunchExecutionResult, RegisteredGamePlatform, run_local_profile_game,
    run_local_profile_game_with_sources,
};
pub use session_capture::{
    CaptureQuietWait, CaptureRetentionCause, SessionCaptureError, SessionCaptureSources,
    TimedCaptureQuiet, WindowsSessionCaptureSources, capture_profile_session,
};
pub use session_sources::prepare_profile_session_sources;
#[cfg(windows)]
mod profile_launch_ffi;
pub use cloud_history::{
    CloudHistory, CloudHistoryError, CloudPlan, CloudRevision, CloudSnapshotReference, CloudVaultOverview, CloudVaultGame,
};
pub use launch_bindings::{LaunchBinding, LaunchBindingError, LaunchBindingSpec, LaunchTracking};
mod save_locations;
mod sfo;
mod snapshot;
mod snapshot_crypto;
mod snapshot_source;
mod steam_accounts;
#[cfg(any(test, feature = "experimental-steam-publication"))]
mod steam_publication;
mod steam_shortcuts;
#[cfg(all(windows, feature = "experimental-steam-publication"))]
mod steam_ffi;
pub use steam_accounts::{SteamAccountInstance, discover_steam_account_instances};
#[cfg(feature = "experimental-steam-publication")]
pub use steam_publication::{
    PublishedSteamShortcut, SteamFileImage, SteamPublicationAction, SteamPublicationError,
    SteamPublicationHost, SteamPublicationJob, SteamPublicationRequest,
    abandon_prepared_steam_publication, execute_steam_publication, prepare_steam_publication,
    steam_publication_jobs,
};
mod sync_compare;
mod sync_destination;
mod sync_state;
pub use adapters::{AdapterConfig, discover_adapters, discover_file_adapters};
pub use discovery::{
    discover_cemu_targets, discover_cemu_with_database, discover_cemu_with_options,
};
pub use game_lifecycle::{
    GameLifecycleError, GamePhase, GameSessionRecord, GameSessions, OfflinePlayPolicy,
    ResumeAction, SessionCheck,
};
pub use quiver::discover_quiver;
pub use save_locations::{
    RetroRewindFile, RetroRewindFileRole, choose_retro_rewind_save, discover_retro_rewind_files,
};
pub use snapshot::{
    BackupError, BackupSource, LocalSnapshot, SnapshotGroup, SnapshotHistory, SnapshotMetadata,
    SnapshotTarget, create_guarded_local_snapshot, create_local_snapshot, local_snapshot_history,
};
pub use steam_shortcuts::{
    SteamShortcutError, SteamShortcutOwnership, SteamShortcutPlan, SteamShortcutSpec,
    plan_remove_steam_shortcut, plan_steam_shortcut,
};
pub use sync_compare::{ComparisonError, ComparisonStatus, SaveComparison, compare_saves};
pub use sync_destination::{CloudSyncRoute, SyncDestination};
pub use sync_state::{SyncAction, SyncBaselines, SyncStateError, legacy_content_signature};
mod preview;
pub use payload::PayloadSummary;
pub use preview::{
    SnapshotPreview, TargetPreview, inspect_target_payloads, preview_snapshot,
    verify_target_archives,
};
#[cfg(any(test, feature = "experimental-restore"))]
mod restore;
#[cfg(any(test, feature = "experimental-restore"))]
mod sync_receive;
#[cfg(feature = "experimental-restore")]
pub use sync_receive::{ReceiveError, ReceiveFailure, ReceiveOutcome, receive_from_peer};
#[cfg(any(test, feature = "experimental-restore"))]
mod restore_fs;
mod restore_plan;
#[cfg(feature = "experimental-restore")]
pub use restore::{PreparedRestore, RestoreError, RestoreMapping, RestoreReceipt, recover_restore};
pub use restore_plan::{
    DestinationStatus, LibraryTarget, RestoreDestination, compare_destinations, configured_targets,
};

/// Read custom targets from a selected V5 configuration into a bounded JSON result.
///
/// # Safety
/// Config must reference config_len readable UTF-16 units. Output must reference
/// output_capacity writable UTF-16 units. These buffers must not overlap.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_configured_targets(
    config: *const u16,
    config_len: usize,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    unsafe {
        read_library_targets(
            config,
            config_len,
            output,
            output_capacity,
            configured_targets,
        )
    }
}

/// Discover per-title Cemu saves beneath an explicitly selected MLC folder.
///
/// # Safety
/// Root and output follow the same buffer requirements as saveborne_configured_targets.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_discover_cemu(
    root: *const u16,
    root_len: usize,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    unsafe {
        read_library_targets(
            root,
            root_len,
            output,
            output_capacity,
            discover_cemu_targets,
        )
    }
}

/// Discover Cemu saves with an explicitly selected title database.
///
/// # Safety
/// Both paths must point to readable UTF-16 buffers of the supplied lengths.
/// Output follows the requirements of saveborne_configured_targets.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_discover_cemu_with_titles(
    root: *const u16,
    root_len: usize,
    database: *const u16,
    database_len: usize,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    let Some(database) = (unsafe { windows_path(database, database_len) }) else {
        return InspectError::InvalidArguments as u32;
    };
    unsafe {
        read_library_targets(root, root_len, output, output_capacity, |root| {
            discover_cemu_with_database(root, Some(Path::new(&database)))
        })
    }
}

#[cfg(windows)]
unsafe fn read_library_targets(
    config: *const u16,
    config_len: usize,
    output: *mut u16,
    output_capacity: usize,
    reader: impl FnOnce(&Path) -> Result<Vec<LibraryTarget>, InspectError> + std::panic::UnwindSafe,
) -> u32 {
    let Some(config) = (unsafe { windows_path(config, config_len) }) else {
        return InspectError::InvalidArguments as u32;
    };
    unsafe { native_json_output(output, output_capacity, || reader(Path::new(&config))) }
}

/// Run a Windows batch scan described by a bounded UTF-8 request.
///
/// # Safety
/// Request must reference request_len readable bytes. Output must reference
/// output_capacity writable UTF-16 units. The buffers must not overlap.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_discover_windows(
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    if request.is_null() || !(1..=1_048_576).contains(&request_len) {
        return InspectError::InvalidArguments as u32;
    }
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    unsafe {
        native_json_output(output, output_capacity, || {
            let request =
                serde_json::from_slice(request).map_err(|_| InspectError::InvalidConfig)?;
            discover_windows(request)
        })
    }
}

/// Read-only, direct-location lookup for RKSys and rating companions.
/// # Safety
/// Request/output must be non-overlapping readable/writable buffers of the
/// supplied lengths, using UTF-8 input JSON and UTF-16 output JSON.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_retro_rewind_files(
    request: *const u8,
    request_len: usize,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    if request.is_null() || !(1..=1_048_576).contains(&request_len) {
        return InspectError::InvalidArguments as u32;
    }
    let request = unsafe { std::slice::from_raw_parts(request, request_len) };
    unsafe {
        native_json_output(output, output_capacity, || {
            let request =
                serde_json::from_slice(request).map_err(|_| InspectError::InvalidConfig)?;
            discover_windows_retro_rewind_files(request)
        })
    }
}

#[cfg(windows)]
unsafe fn native_json_output<T: serde::Serialize>(
    output: *mut u16,
    output_capacity: usize,
    reader: impl FnOnce() -> Result<T, InspectError> + std::panic::UnwindSafe,
) -> u32 {
    if output.is_null() || !(1024..=1_048_576).contains(&output_capacity) {
        return InspectError::InvalidArguments as u32;
    }
    unsafe { output.write(0) };
    match std::panic::catch_unwind(|| {
        let rows = reader()?;
        native_json::utf16_result(&rows, output_capacity)
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

const HEADER_SIZE: usize = 41;
const FRAME_SIZE: u64 = 1024 * 1024;
const MAX_PACKAGE_SIZE: u64 = 16 * 1024 * 1024 * 1024;
const MAX_SIDECAR_SIZE: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum InspectError {
    FileAccess = 1,
    InvalidChecksum = 2,
    ChecksumMismatch = 3,
    UnsupportedFormat = 4,
    InvalidEnvelope = 5,
    InvalidArguments = 6,
    InvalidRecoveryKey = 7,
    AuthenticationFailed = 8,
    InvalidArchive = 9,
    InvalidManifest = 10,
    InvalidConfig = 11,
    InvalidSaveArchive = 12,
    InvalidPayload = 13,
}

#[derive(Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct SnapshotInfo {
    pub encrypted_bytes: u64,
    pub payload_bytes: u64,
    pub frame_count: u32,
    pub envelope_version: u32,
}

pub fn inspect_snapshot(
    encrypted_path: &Path,
    checksum_path: &Path,
) -> Result<SnapshotInfo, InspectError> {
    inspect_snapshot_with_key(encrypted_path, checksum_path, None)
}

/// Verify all frames with the candidate key. Plaintext never leaves the frame buffer.
pub fn authenticate_snapshot(
    encrypted_path: &Path,
    checksum_path: &Path,
    recovery_key: &[u8],
) -> Result<SnapshotInfo, InspectError> {
    let key = normalize_key(recovery_key)?;
    inspect_snapshot_with_key(encrypted_path, checksum_path, Some(&key))
}

fn normalize_key(text: &[u8]) -> Result<Zeroizing<[u8; 32]>, InspectError> {
    let mut key = Zeroizing::new([0; 32]);
    let mut digits = text
        .iter()
        .copied()
        .filter(u8::is_ascii_hexdigit)
        .map(|byte| match byte {
            b'0'..=b'9' => byte - b'0',
            _ => byte.to_ascii_lowercase() - b'a' + 10,
        });
    for byte in key.iter_mut() {
        let high = digits.next().ok_or(InspectError::InvalidRecoveryKey)?;
        let low = digits.next().ok_or(InspectError::InvalidRecoveryKey)?;
        *byte = (high << 4) | low;
    }
    if digits.next().is_some() {
        return Err(InspectError::InvalidRecoveryKey);
    }
    Ok(key)
}

fn inspect_snapshot_with_key(
    encrypted_path: &Path,
    checksum_path: &Path,
    key: Option<&[u8; 32]>,
) -> Result<SnapshotInfo, InspectError> {
    let expected = read_checksum(checksum_path)?;
    let mut snapshot = File::open(encrypted_path).map_err(|_| InspectError::FileAccess)?;
    let encrypted_bytes = snapshot
        .metadata()
        .map_err(|_| InspectError::FileAccess)?
        .len();
    inspect_reader(&mut snapshot, encrypted_bytes, expected, key)
}

fn read_checksum(checksum_path: &Path) -> Result<[u8; 32], InspectError> {
    let checksum = File::open(checksum_path).map_err(|_| InspectError::FileAccess)?;
    let mut sidecar = Vec::new();
    checksum
        .take((MAX_SIDECAR_SIZE + 1) as u64)
        .read_to_end(&mut sidecar)
        .map_err(|_| InspectError::FileAccess)?;
    parse_checksum(&sidecar)
}

fn parse_checksum(sidecar: &[u8]) -> Result<[u8; 32], InspectError> {
    if sidecar.len() > MAX_SIDECAR_SIZE {
        return Err(InspectError::InvalidChecksum);
    }
    let token = sidecar
        .split(|byte| byte.is_ascii_whitespace())
        .find(|field| !field.is_empty())
        .ok_or(InspectError::InvalidChecksum)?;
    if token.len() != 64 || !token.iter().all(u8::is_ascii_hexdigit) {
        return Err(InspectError::InvalidChecksum);
    }
    let digest = std::str::from_utf8(token).map_err(|_| InspectError::InvalidChecksum)?;
    let mut parsed = [0; 32];
    for (index, byte) in parsed.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digest[2 * index..2 * index + 2], 16)
            .map_err(|_| InspectError::InvalidChecksum)?;
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn historical_sample() -> Vec<u8> {
        // Generated by V5's August 2026 writer using fixed test-only inputs.
        let hex = concat!(
            "4d5353454e43362101000102030405060708090a0b0c0d0e0f1011121314151617",
            "0000000000000021000000210270f63e48eb5d2a01a642840839b78dc64d50ca57",
            "ccc93fe67b96c79386cfb1db38786c4f24dafa4ac60b27e01dbb006f",
        );
        (0..hex.len())
            .step_by(2)
            .map(|index| u8::from_str_radix(&hex[index..index + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn accepts_the_v5_envelope() {
        let data = historical_sample();
        let digest = Sha256::digest(&data).into();
        assert_eq!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, None),
            Ok(SnapshotInfo {
                encrypted_bytes: 94,
                payload_bytes: 33,
                frame_count: 1,
                envelope_version: 1,
            })
        );
    }

    #[test]
    fn rejects_changed_ciphertext() {
        let mut data = historical_sample();
        let digest = Sha256::digest(&data).into();
        data[60] ^= 1;
        assert_eq!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, None),
            Err(InspectError::ChecksumMismatch)
        );
    }

    #[test]
    fn rejects_inconsistent_frame_length_even_with_matching_checksum() {
        let mut data = historical_sample();
        data[44] = 32;
        let digest = Sha256::digest(&data).into();
        assert_eq!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, None),
            Err(InspectError::InvalidEnvelope)
        );
    }

    #[test]
    fn accepts_uppercase_digest_and_optional_filename() {
        assert_eq!(
            parse_checksum(format!("  {}  test.enc\r\n", "AA".repeat(32)).as_bytes()),
            Ok([0xaa; 32])
        );
        assert_eq!(
            parse_checksum(b"invalid"),
            Err(InspectError::InvalidChecksum)
        );
    }

    #[test]
    fn authenticates_the_historical_writer_fixture_with_formatted_key() {
        let data = historical_sample();
        let digest = Sha256::digest(&data).into();
        let key = normalize_key(["1010"; 16].join("-").as_bytes()).unwrap();
        assert_eq!(&*key, &[0x10; 32]);
        assert!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, Some(&key)).is_ok()
        );
        assert_eq!(
            inspect_reader(
                &mut data.as_slice(),
                data.len() as u64,
                digest,
                Some(&[0x11; 32])
            ),
            Err(InspectError::AuthenticationFailed)
        );
        assert!(matches!(
            normalize_key(b"1234"),
            Err(InspectError::InvalidRecoveryKey)
        ));
    }

    #[test]
    fn detects_corruption_in_the_final_frame_even_if_the_checksum_matches() {
        let key = [0x10; 32];
        let mut header = [0; HEADER_SIZE];
        header[..9].copy_from_slice(b"MSSENC6!\x01");
        header[33..].copy_from_slice(&(FRAME_SIZE + 1).to_be_bytes());
        let cipher = derive_cipher(&key, &header[9..25]).unwrap();
        let mut data = header.to_vec();
        for (index, size) in [(0u32, FRAME_SIZE as u32), (1, 1)] {
            let mut nonce = [0; 12];
            nonce[8..].copy_from_slice(&index.to_be_bytes());
            let mut associated_data = header.to_vec();
            associated_data.extend(index.to_be_bytes());
            associated_data.extend(size.to_be_bytes());
            let mut block = vec![0x42; size as usize];
            let tag = cipher
                .encrypt_in_place_detached(Nonce::from_slice(&nonce), &associated_data, &mut block)
                .unwrap();
            data.extend(size.to_be_bytes());
            data.extend(block);
            data.extend(tag);
        }
        let digest = Sha256::digest(&data).into();
        assert_eq!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, Some(&key))
                .unwrap()
                .frame_count,
            2
        );
        *data.last_mut().unwrap() ^= 1;
        assert_eq!(
            inspect_reader(&mut data.as_slice(), data.len() as u64, digest, Some(&key)),
            Err(InspectError::ChecksumMismatch)
        );
        let replaced_digest = Sha256::digest(&data).into();
        assert_eq!(
            inspect_reader(
                &mut data.as_slice(),
                data.len() as u64,
                replaced_digest,
                Some(&key)
            ),
            Err(InspectError::AuthenticationFailed)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_interface_authenticates_files_with_unicode_names() {
        use std::{fs, os::windows::ffi::OsStrExt, time::SystemTime};

        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("mss-v6-{}-{timestamp}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let snapshot = directory.join("Sicherung 日本語.enc");
        let checksum = directory.join("Sicherung 日本語.enc.sha256");
        let data = historical_sample();
        fs::write(&snapshot, &data).unwrap();
        fs::write(
            &checksum,
            format!("{:x}  Sicherung 日本語.enc\r\n", Sha256::digest(&data)),
        )
        .unwrap();
        let snapshot_path: Vec<_> = snapshot.as_os_str().encode_wide().collect();
        let checksum_path: Vec<_> = checksum.as_os_str().encode_wide().collect();
        let mut output = SnapshotInfo::default();
        let key = b"10".repeat(32);
        let status = unsafe {
            saveborne_authenticate_snapshot(
                snapshot_path.as_ptr(),
                snapshot_path.len(),
                checksum_path.as_ptr(),
                checksum_path.len(),
                key.as_ptr(),
                key.len(),
                &mut output,
            )
        };
        assert_eq!(fs::read(&snapshot).unwrap(), data);
        fs::remove_file(snapshot).unwrap();
        fs::remove_file(checksum).unwrap();
        fs::remove_dir(directory).unwrap();
        assert_eq!(status, 0);
        assert_eq!(output.payload_bytes, 33);
    }
}

fn read_envelope(reader: &mut impl Read, buffer: &mut [u8]) -> Result<(), InspectError> {
    reader.read_exact(buffer).map_err(|error| {
        if error.kind() == io::ErrorKind::UnexpectedEof {
            InspectError::InvalidEnvelope
        } else {
            InspectError::FileAccess
        }
    })
}

fn inspect_reader(
    reader: &mut impl Read,
    encrypted_bytes: u64,
    expected_hash: [u8; 32],
    key: Option<&[u8; 32]>,
) -> Result<SnapshotInfo, InspectError> {
    let mut header = [0; HEADER_SIZE];
    read_envelope(reader, &mut header)?;
    if &header[..8] != b"MSSENC6!" || header[8] != 1 {
        return Err(InspectError::UnsupportedFormat);
    }
    let mut size_bytes = [0; 8];
    size_bytes.copy_from_slice(&header[33..]);
    let payload_bytes = u64::from_be_bytes(size_bytes);
    if !(1..=MAX_PACKAGE_SIZE).contains(&payload_bytes) {
        return Err(InspectError::InvalidEnvelope);
    }
    let frame_count = payload_bytes.div_ceil(FRAME_SIZE);
    if encrypted_bytes != HEADER_SIZE as u64 + payload_bytes + frame_count * 20 {
        return Err(InspectError::InvalidEnvelope);
    }

    let mut hash = Sha256::new();
    hash.update(header);
    let mut remaining = payload_bytes;
    let cipher = key
        .map(|master| derive_cipher(master, &header[9..25]))
        .transpose()?;
    let mut buffer = Zeroizing::new(vec![
        0;
        if cipher.is_some() {
            FRAME_SIZE as usize + 16
        } else {
            128 * 1024
        }
    ]);
    let mut authentication_failed = false;
    for index in 0..frame_count {
        let mut frame_header = [0; 4];
        read_envelope(reader, &mut frame_header)?;
        let size = u64::from(u32::from_be_bytes(frame_header));
        if size != remaining.min(FRAME_SIZE) {
            return Err(InspectError::InvalidEnvelope);
        }
        hash.update(frame_header);
        let mut encrypted_remaining = size + 16;
        while encrypted_remaining > 0 {
            let count = encrypted_remaining.min(buffer.len() as u64) as usize;
            read_envelope(reader, &mut buffer[..count])?;
            hash.update(&buffer[..count]);
            encrypted_remaining -= count as u64;
        }
        if let Some(cipher) = &cipher {
            authentication_failed |= decrypt_frame(
                cipher,
                &header,
                index as u32,
                frame_header,
                &mut buffer[..size as usize + 16],
            )
            .is_err();
        }
        remaining -= size;
    }
    let mut trailing = [0; 1];
    if reader
        .read(&mut trailing)
        .map_err(|_| InspectError::FileAccess)?
        != 0
    {
        return Err(InspectError::InvalidEnvelope);
    }
    if <[u8; 32]>::from(hash.finalize()) != expected_hash {
        return Err(InspectError::ChecksumMismatch);
    }
    if authentication_failed {
        return Err(InspectError::AuthenticationFailed);
    }
    Ok(SnapshotInfo {
        encrypted_bytes,
        payload_bytes,
        frame_count: frame_count as u32,
        envelope_version: u32::from(header[8]),
    })
}

fn decrypt_frame(
    cipher: &ChaCha20Poly1305,
    header: &[u8; HEADER_SIZE],
    index: u32,
    frame_header: [u8; 4],
    sealed: &mut [u8],
) -> Result<(), InspectError> {
    let sequence = index.to_be_bytes();
    let mut nonce = [0; 12];
    nonce[..8].copy_from_slice(&header[25..33]);
    nonce[8..].copy_from_slice(&sequence);
    let mut associated_data = [0; HEADER_SIZE + 8];
    associated_data[..HEADER_SIZE].copy_from_slice(header);
    associated_data[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&sequence);
    associated_data[HEADER_SIZE + 4..].copy_from_slice(&frame_header);
    let (block, tag) = sealed.split_at_mut(sealed.len() - 16);
    cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(&nonce),
            &associated_data,
            block,
            Tag::from_slice(tag),
        )
        .map_err(|_| InspectError::AuthenticationFailed)
}

fn derive_cipher(master: &[u8; 32], salt: &[u8]) -> Result<ChaCha20Poly1305, InspectError> {
    let mut key = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(Some(salt), master)
        .expand(b"marvin-google-drive-backup-v1", key.as_mut())
        .map_err(|_| InspectError::InvalidRecoveryKey)?;
    Ok(ChaCha20Poly1305::new(key.as_ref().into()))
}

/// # Safety
/// Both paths must point to readable UTF-16 arrays of the supplied lengths,
/// and output must point to writable, aligned storage for one SnapshotInfo.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_inspect_snapshot(
    encrypted: *const u16,
    encrypted_len: usize,
    checksum: *const u16,
    checksum_len: usize,
    output: *mut SnapshotInfo,
) -> u32 {
    unsafe {
        inspect_snapshot_ffi(
            encrypted,
            encrypted_len,
            checksum,
            checksum_len,
            None,
            output,
        )
    }
}

/// # Safety
/// The paths and output must satisfy the inspection contract. The key must point
/// to a readable array of key_len bytes for the duration of this call.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_authenticate_snapshot(
    encrypted: *const u16,
    encrypted_len: usize,
    checksum: *const u16,
    checksum_len: usize,
    key: *const u8,
    key_len: usize,
    output: *mut SnapshotInfo,
) -> u32 {
    if key.is_null() || !(1..=512).contains(&key_len) {
        return InspectError::InvalidArguments as u32;
    }
    let key = unsafe { std::slice::from_raw_parts(key, key_len) };
    unsafe {
        inspect_snapshot_ffi(
            encrypted,
            encrypted_len,
            checksum,
            checksum_len,
            Some(key),
            output,
        )
    }
}

/// # Safety
/// Paths and key must be readable for their supplied lengths. A zero config
/// length disables destination comparison. Output must point to writable
/// storage for output_capacity UTF-16 code units.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn saveborne_preview_snapshot(
    encrypted: *const u16,
    encrypted_len: usize,
    checksum: *const u16,
    checksum_len: usize,
    key: *const u8,
    key_len: usize,
    config: *const u16,
    config_len: usize,
    verify_archives: u32,
    output: *mut u16,
    output_capacity: usize,
) -> u32 {
    if key.is_null()
        || !(1..=512).contains(&key_len)
        || output.is_null()
        || !(1024..=65_536).contains(&output_capacity)
    {
        return InspectError::InvalidArguments as u32;
    }
    let Some((encrypted, checksum)) =
        (unsafe { windows_paths(encrypted, encrypted_len, checksum, checksum_len) })
    else {
        return InspectError::InvalidArguments as u32;
    };
    let key = unsafe { std::slice::from_raw_parts(key, key_len) };
    let config = if config_len == 0 {
        None
    } else {
        let Some(config) = (unsafe { windows_path(config, config_len) }) else {
            return InspectError::InvalidArguments as u32;
        };
        Some(config)
    };
    match std::panic::catch_unwind(|| {
        let reader = match verify_archives {
            0 => preview_snapshot,
            1 => verify_target_archives,
            2 => inspect_target_payloads,
            _ => return Err(InspectError::InvalidArguments),
        };
        let preview = reader(Path::new(&encrypted), Path::new(&checksum), key)?;
        let destinations = config
            .as_ref()
            .map(|path| compare_destinations(&preview, Path::new(path)))
            .transpose()?;
        Ok::<_, InspectError>(preview::preview_text(
            &preview,
            destinations.as_deref(),
            output_capacity,
        ))
    }) {
        Ok(Ok(text)) => {
            unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), output, text.len()) };
            0
        }
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

#[cfg(windows)]
unsafe fn inspect_snapshot_ffi(
    encrypted: *const u16,
    encrypted_len: usize,
    checksum: *const u16,
    checksum_len: usize,
    key: Option<&[u8]>,
    output: *mut SnapshotInfo,
) -> u32 {
    if output.is_null() {
        return InspectError::InvalidArguments as u32;
    }
    let Some((encrypted, checksum)) =
        (unsafe { windows_paths(encrypted, encrypted_len, checksum, checksum_len) })
    else {
        return InspectError::InvalidArguments as u32;
    };
    match std::panic::catch_unwind(|| {
        let encrypted = Path::new(&encrypted);
        let checksum = Path::new(&checksum);
        if let Some(key) = key {
            authenticate_snapshot(encrypted, checksum, key)
        } else {
            inspect_snapshot(encrypted, checksum)
        }
    }) {
        Ok(Ok(result)) => {
            unsafe { output.write(result) };
            0
        }
        Ok(Err(error)) => error as u32,
        Err(_) => InspectError::InvalidArguments as u32,
    }
}

#[cfg(windows)]
unsafe fn windows_paths(
    encrypted: *const u16,
    encrypted_len: usize,
    checksum: *const u16,
    checksum_len: usize,
) -> Option<(std::ffi::OsString, std::ffi::OsString)> {
    Some(
        (unsafe { windows_path(encrypted, encrypted_len) }?, unsafe {
            windows_path(checksum, checksum_len)
        }?),
    )
}

#[cfg(windows)]
unsafe fn windows_path(path: *const u16, length: usize) -> Option<std::ffi::OsString> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, slice};
    if path.is_null() || !(1..=32767).contains(&length) {
        return None;
    }
    Some(OsString::from_wide(unsafe {
        slice::from_raw_parts(path, length)
    }))
}
