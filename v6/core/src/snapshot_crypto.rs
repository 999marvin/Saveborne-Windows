//! Streaming writer for the existing MSSENC6 envelope. The recovery key never changes.
use crate::snapshot::BackupError;
use crate::{FRAME_SIZE, HEADER_SIZE, MAX_PACKAGE_SIZE, derive_cipher, normalize_key};
use chacha20poly1305::{Nonce, aead::AeadInPlace};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use zeroize::Zeroizing;

pub(crate) fn encrypt_package(
    mut input: impl Read,
    length: u64,
    mut output: impl Write,
    recovery_key: &[u8],
    cancel: &AtomicBool,
) -> Result<[u8; 32], BackupError> {
    if length == 0 || length > MAX_PACKAGE_SIZE {
        return Err(BackupError::SizeLimit);
    }
    let master = normalize_key(recovery_key).map_err(|_| BackupError::InvalidRecoveryKey)?;
    let mut random = [0; 24];
    getrandom::getrandom(&mut random).map_err(|_| BackupError::RandomUnavailable)?;
    let mut header = [0; HEADER_SIZE];
    header[..8].copy_from_slice(b"MSSENC6!");
    header[8] = 1;
    header[9..33].copy_from_slice(&random);
    header[33..].copy_from_slice(&length.to_be_bytes());
    let cipher =
        derive_cipher(&master, &header[9..25]).map_err(|_| BackupError::InvalidRecoveryKey)?;
    let mut digest = Sha256::new();
    let mut emit = |bytes: &[u8]| -> Result<(), BackupError> {
        output.write_all(bytes).map_err(|_| BackupError::Io)?;
        digest.update(bytes);
        Ok(())
    };
    emit(&header)?;
    let mut buffer = Zeroizing::new(vec![0; FRAME_SIZE as usize]);
    let mut remaining = length;
    let mut index = 0u32;
    while remaining != 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err(BackupError::Cancelled);
        }
        let count = remaining.min(FRAME_SIZE) as usize;
        input
            .read_exact(&mut buffer[..count])
            .map_err(|_| BackupError::SourceChanged)?;
        let frame = (count as u32).to_be_bytes();
        let sequence = index.to_be_bytes();
        let mut nonce = [0; 12];
        nonce[..8].copy_from_slice(&header[25..33]);
        nonce[8..].copy_from_slice(&sequence);
        let mut aad = [0; HEADER_SIZE + 8];
        aad[..HEADER_SIZE].copy_from_slice(&header);
        aad[HEADER_SIZE..HEADER_SIZE + 4].copy_from_slice(&sequence);
        aad[HEADER_SIZE + 4..].copy_from_slice(&frame);
        let tag = cipher
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), &aad, &mut buffer[..count])
            .map_err(|_| BackupError::Verification)?;
        emit(&frame)?;
        emit(&buffer[..count])?;
        emit(&tag)?;
        remaining -= count as u64;
        index += 1;
    }
    let mut extra = [0; 1];
    if input.read(&mut extra).map_err(|_| BackupError::Io)? != 0 {
        return Err(BackupError::SourceChanged);
    }
    output.flush().map_err(|_| BackupError::Io)?;
    Ok(digest.finalize().into())
}
