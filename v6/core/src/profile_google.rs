//! Interactive consent and protected account commit. It never selects a vault,
//! starts transfers, generates keys or rewrites an existing recovery identity.
use crate::{
    CloudProfileError, CloudProfileEvent, CloudProfilePhase, ConfigurationError,
    ConfigurationStore, GoogleDriveAccount, GoogleOAuthClient, GoogleOAuthError,
    VerifiedGoogleDriveAccount,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GoogleConnectRequest {
    pub expected_account: Option<String>,
    pub expected_route: Option<String>,
}

impl GoogleConnectRequest {
    fn checked_route(&self, config: &crate::SaveborneConfiguration)
        -> Result<Option<crate::CloudSyncRoute>, CloudProfileError>
    {
        let Some(id) = self.expected_route.as_deref() else { return Ok(None) };
        let route = config.cloud_route(id)?.ok_or(ConfigurationError::Changed)?;
        if route.provider() != "google-drive"
            || Some(route.account_identity()) != self.expected_account.as_deref()
            || route.key_context() != config.backup_key_context()?
        {
            return Err(ConfigurationError::Changed.into());
        }
        Ok(Some(route))
    }
}
#[derive(Serialize)]
pub struct GoogleConnectResult {
    pub account_identity: String,
    pub client_id: String,
    pub profile_sequence: u64,
    pub resumed_uploads: usize,
}
pub(crate) trait GoogleConnectBackend {
    fn authorize(
        &mut self,
        expected: Option<&str>,
        cancel: &AtomicBool,
        browser: &mut dyn FnMut(&str) -> Result<(), CloudProfileError>,
    ) -> Result<VerifiedGoogleDriveAccount, CloudProfileError>;
}
struct BrowserBackend<'a>(&'a GoogleOAuthClient);
impl GoogleConnectBackend for BrowserBackend<'_> {
    fn authorize(
        &mut self,
        expected: Option<&str>,
        cancel: &AtomicBool,
        browser: &mut dyn FnMut(&str) -> Result<(), CloudProfileError>,
    ) -> Result<VerifiedGoogleDriveAccount, CloudProfileError> {
        let pending = self.0.begin_authorization()?;
        if cancel.load(Ordering::Relaxed) {
            return Err(CloudProfileError::Cancelled);
        }
        browser(pending.authorization_url())?;
        let code = pending.wait_for_code(cancel)?;
        self.0
            .exchange(code, cancel)?
            .verify_account(expected, cancel)
            .map_err(Into::into)
    }
}
/// Must be started by an explicit sign-in action, off the UI thread. The browser
/// callback presents only the generated Google URL; never log it or its nonce.
pub fn run_profile_google_connect(
    parent: &Path,
    key: &[u8],
    client: &GoogleOAuthClient,
    request: GoogleConnectRequest,
    cancel: &AtomicBool,
    browser: &mut dyn FnMut(&str) -> Result<(), CloudProfileError>,
    progress: &mut dyn FnMut(CloudProfileEvent),
) -> Result<GoogleConnectResult, CloudProfileError> {
    connect_with_backend(
        parent,
        key,
        client.client_id(),
        request,
        cancel,
        browser,
        progress,
        &mut BrowserBackend(client),
    )
}
fn same_account(a: Option<&GoogleDriveAccount>, b: Option<&GoogleDriveAccount>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_credentials(b),
        _ => false,
    }
}
pub(crate) fn connect_with_backend(
    parent: &Path,
    key: &[u8],
    client_id: &str,
    request: GoogleConnectRequest,
    cancel: &AtomicBool,
    browser: &mut dyn FnMut(&str) -> Result<(), CloudProfileError>,
    progress: &mut dyn FnMut(CloudProfileEvent),
    backend: &mut dyn GoogleConnectBackend,
) -> Result<GoogleConnectResult, CloudProfileError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CloudProfileError::Cancelled);
    }
    if request.expected_account.as_ref().is_some_and(|id| {
        id.is_empty()
            || id.len() > 256
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    }) {
        return Err(CloudProfileError::InvalidAction);
    }
    progress(CloudProfileEvent::Phase(CloudProfilePhase::OpeningProfile));
    let store = ConfigurationStore::open_existing(parent)?;
    let (initial, _) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
    let pinned = request.checked_route(&initial)?;
    progress(CloudProfileEvent::Phase(
        CloudProfilePhase::WaitingForSignIn,
    ));
    let verified = backend.authorize(request.expected_account.as_deref(), cancel, browser)?;
    if verified.client_id() != client_id {
        return Err(GoogleOAuthError::ClientConfiguration.into());
    }
    if request
        .expected_account
        .as_ref()
        .is_some_and(|id| id != verified.account_identity())
    {
        return Err(GoogleOAuthError::IdentityChanged.into());
    }
    let original = initial.google_drive_account(verified.account_identity(), client_id)?;
    // Demand an offline token for a new account. Re-consent may retain only the
    // same account/client's already stored token, never another account's grant.
    // A reconnect is repairing a rejected grant. Reusing the old refresh
    // token here would report success and fail again on the next transfer.
    verified.stored(if request.expected_account.is_some() {
        None
    } else {
        original.as_ref()
    })?;
    for _ in 0..3 {
        let (mut current, revision) = store.load(key)?.ok_or(ConfigurationError::InvalidStore)?;
        let latest = current.google_drive_account(verified.account_identity(), client_id)?;
        if !same_account(original.as_ref(), latest.as_ref()) || request.checked_route(&current)? != pinned {
            return Err(ConfigurationError::Changed.into());
        }
        // After proof, retain the grant even if cancellation arrives. Rebase only
        // this account onto current settings, preserving routes, keys and edits.
        current.remember_google_drive_account(&verified)?;
        let resumed_uploads = if request.expected_account.is_some() {
            current.resume_google_uploads(verified.account_identity(), request.expected_route.as_deref(), revision.sequence)?
        } else { 0 };
        progress(CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile));
        match store.save(&current, key, Some(&revision)) {
            Ok(saved) => {
                return Ok(GoogleConnectResult {
                    account_identity: verified.account_identity().into(),
                    client_id: client_id.into(),
                    profile_sequence: saved.sequence,
                    resumed_uploads,
                });
            }
            Err(ConfigurationError::Changed) => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(ConfigurationError::Changed.into())
}
