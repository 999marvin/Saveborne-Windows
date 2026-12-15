//! Experimental smart receive coordinator. Process/handle guards are still a
//! production integration gate; this module has no normal native UI entry point.
use crate::restore::{PreparedRestore, RestoreMapping, RestoreReceipt, recover_restore};
use crate::{BackupSource, DownloadLimits, SyncAction, SyncBaselines, VerifiedLanSession};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

pub enum ReceiveOutcome {
    NoSave,
    Identical,
    LocalAhead,
    Conflict,
    Applied {
        receipt: RestoreReceipt,
        signature: String,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiveFailure {
    Disabled,
    Cancelled,
    UnsafeDestination,
    PeerUnavailable,
    PeerChanged,
    SourceChanged,
    DownloadRejected,
    PreparationRejected,
    RestoreFailed,
    VerificationFailed,
    InvalidBaseline,
    RecoveryRequired,
    ProcessRunning,
    ProcessInspectionIncomplete,
    ProcessBindingRequired,
}
pub struct ReceiveError {
    pub kind: ReceiveFailure,
    pub journal_path: Option<PathBuf>,
}
fn process_failure(error: crate::ProcessBlock) -> ReceiveFailure {
    match error {
        crate::ProcessBlock::Running { .. } => ReceiveFailure::ProcessRunning,
        crate::ProcessBlock::BindingRequired => ReceiveFailure::ProcessBindingRequired,
        _ => ReceiveFailure::ProcessInspectionIncomplete,
    }
}
fn failure(kind: ReceiveFailure) -> ReceiveError {
    ReceiveError {
        kind,
        journal_path: None,
    }
}
fn cancelled(cancel: &AtomicBool) -> Result<(), ReceiveError> {
    if cancel.load(Ordering::Relaxed) {
        Err(failure(ReceiveFailure::Cancelled))
    } else {
        Ok(())
    }
}
fn local_signature(
    source: &BackupSource,
    cancel: &AtomicBool,
) -> Result<Option<String>, ReceiveError> {
    let exists = crate::discovery_fs::checked_metadata(&source.path)
        .map_err(|_| failure(ReceiveFailure::UnsafeDestination))?
        .is_some();
    if !exists {
        return Ok(None);
    }
    crate::legacy_content_signature(source, cancel)
        .map(Some)
        .map_err(|_| {
            failure(if cancel.load(Ordering::Relaxed) {
                ReceiveFailure::Cancelled
            } else {
                ReceiveFailure::SourceChanged
            })
        })
}
fn same_remote(
    session: &VerifiedLanSession<'_>,
    id: &str,
    kind: &str,
    signature: &str,
) -> Result<(), ReceiveFailure> {
    let targets = session
        .targets()
        .map_err(|_| ReceiveFailure::PeerUnavailable)?;
    if targets.iter().any(|t| {
        t.id == id && t.kind == kind && t.exists && t.signature.as_deref() == Some(signature)
    }) {
        Ok(())
    } else {
        Err(ReceiveFailure::PeerChanged)
    }
}

/// Stages a complete receive, rechecks the peer before commit, then verifies
/// both sides before advancing the caller's baseline. Failed post-commit checks
/// roll back locally. The caller persists successful baseline changes using the
/// encrypted configuration generation/revision API; this function never writes
/// the legacy state file or any peer/cloud save.
pub fn receive_from_peer(
    session: &VerifiedLanSession<'_>,
    source: &BackupSource,
    spool: &Path,
    journals: &Path,
    state: &mut SyncBaselines,
    at: &str,
    limits: DownloadLimits,
    processes: &mut dyn crate::OperationProcessGuard,
    cancel: &AtomicBool,
) -> Result<ReceiveOutcome, ReceiveError> {
    cancelled(cancel)?;
    if !source.enabled {
        return Err(failure(ReceiveFailure::Disabled));
    }
    if at.len() > 256 || at.chars().any(char::is_control) {
        return Err(failure(ReceiveFailure::InvalidBaseline));
    }
    crate::discovery_fs::checked_local_path(&source.path)
        .map_err(|_| failure(ReceiveFailure::UnsafeDestination))?;
    processes
        .ensure_closed(source)
        .map_err(|e| failure(process_failure(e)))?;
    let before = local_signature(source, cancel)?;
    let targets = session
        .targets()
        .map_err(|_| failure(ReceiveFailure::PeerUnavailable))?;
    let remote = targets.iter().find(|t| t.id == source.id);
    if remote.is_some_and(|t| t.kind != source.kind) {
        return Err(failure(ReceiveFailure::PreparationRejected));
    }
    let remote_signature = remote
        .filter(|t| t.exists)
        .and_then(|t| t.signature.as_deref());
    let peer = session.trusted_peer_key();
    match state
        .plan(&source.id, &peer, before.as_deref(), remote_signature)
        .map_err(|_| failure(ReceiveFailure::InvalidBaseline))?
    {
        SyncAction::NoSave => return Ok(ReceiveOutcome::NoSave),
        SyncAction::Send => return Ok(ReceiveOutcome::LocalAhead),
        SyncAction::Conflict => return Ok(ReceiveOutcome::Conflict),
        SyncAction::Identical => {
            let current = local_signature(source, cancel)?;
            let expected = remote_signature.ok_or_else(|| failure(ReceiveFailure::PeerChanged))?;
            state
                .record_verified(
                    &source.id,
                    &peer,
                    expected,
                    current.as_deref().unwrap_or(""),
                    expected,
                    at,
                )
                .map_err(|_| failure(ReceiveFailure::SourceChanged))?;
            return Ok(ReceiveOutcome::Identical);
        }
        SyncAction::Receive => {}
    }
    let remote = remote.ok_or_else(|| failure(ReceiveFailure::PeerChanged))?;
    let expected = remote
        .signature
        .as_deref()
        .ok_or_else(|| failure(ReceiveFailure::PeerChanged))?;
    let mut archive = session
        .download_archive(remote, spool, limits, cancel)
        .map_err(|_| {
            failure(if cancel.load(Ordering::Relaxed) {
                ReceiveFailure::Cancelled
            } else {
                ReceiveFailure::DownloadRejected
            })
        })?;
    let mapping = RestoreMapping {
        id: source.id.clone(),
        destination: source.path.clone(),
    };
    let prepared = PreparedRestore::prepare_received(
        &mut archive,
        &mapping,
        before.as_deref(),
        journals,
        cancel,
    )
    .map_err(|_| failure(ReceiveFailure::PreparationRejected))?;
    same_remote(session, &source.id, &source.kind, expected).map_err(failure)?;
    cancelled(cancel)?;
    processes
        .ensure_closed(source)
        .map_err(|e| failure(process_failure(e)))?;
    let transaction_journal = prepared.journal_path().to_path_buf();
    let receipt = prepared.commit(cancel).map_err(|error| ReceiveError {
        kind: match error {
            crate::restore::RestoreError::RecoveryRequired => ReceiveFailure::RecoveryRequired,
            crate::restore::RestoreError::Cancelled => ReceiveFailure::Cancelled,
            _ => ReceiveFailure::RestoreFailed,
        },
        journal_path: Some(transaction_journal),
    })?;
    // A game starting after commit makes another live rename unsafe. Preserve
    // both the installed payload and retained original for explicit recovery.
    if processes.ensure_closed(source).is_err() {
        return Err(ReceiveError {
            kind: ReceiveFailure::RecoveryRequired,
            journal_path: Some(receipt.journal_path),
        });
    }
    let confirmed = (|| -> Result<String, ReceiveFailure> {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReceiveFailure::Cancelled);
        }
        let current = local_signature(source, cancel)
            .map_err(|e| e.kind)?
            .ok_or(ReceiveFailure::VerificationFailed)?;
        if current != expected {
            return Err(ReceiveFailure::VerificationFailed);
        }
        same_remote(session, &source.id, &source.kind, expected)?;
        state
            .record_verified(&source.id, &peer, expected, expected, &current, at)
            .map_err(|_| ReceiveFailure::InvalidBaseline)?;
        Ok(current)
    })();
    match confirmed {
        Ok(signature) => Ok(ReceiveOutcome::Applied { receipt, signature }),
        Err(kind) => {
            let recovered = recover_restore(&receipt.journal_path, std::slice::from_ref(&mapping));
            Err(ReceiveError {
                kind: if recovered.is_ok() {
                    kind
                } else {
                    ReceiveFailure::RecoveryRequired
                },
                journal_path: Some(receipt.journal_path),
            })
        }
    }
}
