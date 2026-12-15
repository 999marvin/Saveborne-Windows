//! Installed-app Google OAuth. System-browser presentation is a native-host job.
//! No embedded browser, borrowed OAuth client, token revocation or key generation.
use crate::{DriveAccessToken, DriveError};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mio::{Events, Interest, Poll, Token};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

const AUTHORIZATION: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
const SCOPE: &str = "https://www.googleapis.com/auth/drive.file";
const FLOW_TIMEOUT: Duration = Duration::from_secs(180);
const RESPONSE_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GoogleOAuthError {
    ClientConfiguration,
    InvalidCallback,
    Denied,
    Cancelled,
    TimedOut,
    Unavailable,
    InvalidResponse,
    ReauthenticationRequired,
    InsufficientScope,
    PermissionDenied,
    StorageFull,
    IdentityChanged,
    OfflineAccessUnavailable,
}
fn cancelled(cancel: &AtomicBool) -> Result<(), GoogleOAuthError> {
    if cancel.load(Ordering::Relaxed) {
        Err(GoogleOAuthError::Cancelled)
    } else {
        Ok(())
    }
}
fn valid_secret(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && value.bytes().all(|c| (b'!'..=b'~').contains(&c))
}
fn valid_client(id: &str) -> bool {
    id.len() <= 256
        && id
            .strip_suffix(".apps.googleusercontent.com")
            .is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
            })
}
fn valid_account(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
fn random_token() -> Result<Zeroizing<String>, GoogleOAuthError> {
    let mut random = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(random.as_mut()).map_err(|_| GoogleOAuthError::Unavailable)?;
    Ok(Zeroizing::new(URL_SAFE_NO_PAD.encode(random.as_ref())))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Supply Saveborne's own registered Desktop client. It cannot be treated as a
/// confidential client; an optional Google-issued client secret is never logged.
pub struct GoogleOAuthClient {
    id: String,
    secret: Option<Zeroizing<String>>,
}
impl GoogleOAuthClient {
    pub fn new(id: String, secret: Option<String>) -> Result<Self, GoogleOAuthError> {
        let secret = secret.map(Zeroizing::new);
        if !valid_client(&id) || secret.as_ref().is_some_and(|s| !valid_secret(s, 8192)) {
            return Err(GoogleOAuthError::ClientConfiguration);
        }
        Ok(Self { id, secret })
    }
    pub fn client_id(&self) -> &str {
        &self.id
    }
    pub fn begin_authorization(&self) -> Result<PendingGoogleAuthorization, GoogleOAuthError> {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        let address = listener
            .local_addr()
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        let mut listener = mio::net::TcpListener::from_std(listener);
        let poll = Poll::new().map_err(|_| GoogleOAuthError::Unavailable)?;
        poll.registry()
            .register(&mut listener, Token(0), Interest::READABLE)
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        let verifier = random_token()?;
        let state = random_token()?;
        let redirect = format!("http://{address}/");
        let mut url = reqwest::Url::parse(AUTHORIZATION)
            .map_err(|_| GoogleOAuthError::ClientConfiguration)?;
        url.query_pairs_mut()
            .append_pair("client_id", &self.id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPE)
            .append_pair("access_type", "offline")
            .append_pair("prompt", "select_account consent")
            .append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("state", &state);
        Ok(PendingGoogleAuthorization {
            listener,
            poll,
            address,
            redirect,
            verifier,
            state,
            client: self.id.clone(),
            url: Zeroizing::new(url.to_string()),
            deadline: Instant::now() + FLOW_TIMEOUT,
        })
    }
    pub fn exchange(
        &self,
        code: GoogleAuthorizationCode,
        cancel: &AtomicBool,
    ) -> Result<GoogleTokenGrant, GoogleOAuthError> {
        self.exchange_with(code, cancel, &mut NetworkOAuth)
    }
    fn exchange_with(
        &self,
        code: GoogleAuthorizationCode,
        cancel: &AtomicBool,
        http: &mut dyn OAuthHttp,
    ) -> Result<GoogleTokenGrant, GoogleOAuthError> {
        cancelled(cancel)?;
        if code.client != self.id {
            return Err(GoogleOAuthError::ClientConfiguration);
        }
        if Instant::now() >= code.deadline {
            return Err(GoogleOAuthError::TimedOut);
        }
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", self.id.as_str()),
            ("redirect_uri", code.redirect.as_str()),
            ("code", code.code.as_str()),
            ("code_verifier", code.verifier.as_str()),
        ];
        self.token_request(&fields, None, cancel, http)
    }
    /// Refresh proves the same Drive identity before returning a storable result.
    /// Failure leaves the existing protected profile/refresh token untouched.
    pub fn refresh(
        &self,
        account: &GoogleDriveAccount,
        cancel: &AtomicBool,
    ) -> Result<VerifiedGoogleDriveAccount, GoogleOAuthError> {
        let grant = self.refresh_with(account, cancel, &mut NetworkOAuth)?;
        grant.verify_account(Some(account.account_identity()), cancel)
    }
    fn refresh_with(
        &self,
        account: &GoogleDriveAccount,
        cancel: &AtomicBool,
        http: &mut dyn OAuthHttp,
    ) -> Result<GoogleTokenGrant, GoogleOAuthError> {
        if !account.valid() || account.client != self.id {
            return Err(GoogleOAuthError::ClientConfiguration);
        }
        let fields = [
            ("grant_type", "refresh_token"),
            ("client_id", self.id.as_str()),
            ("refresh_token", account.refresh.as_str()),
        ];
        self.token_request(&fields, Some(account.refresh.as_str()), cancel, http)
    }
    fn token_request(
        &self,
        fields: &[(&str, &str)],
        previous_refresh: Option<&str>,
        cancel: &AtomicBool,
        http: &mut dyn OAuthHttp,
    ) -> Result<GoogleTokenGrant, GoogleOAuthError> {
        cancelled(cancel)?;
        let mut serializer = form_urlencoded::Serializer::new(String::new());
        serializer.extend_pairs(fields.iter().copied());
        if let Some(secret) = &self.secret {
            serializer.append_pair("client_secret", secret);
        }
        let body = Zeroizing::new(serializer.finish());
        let response = http.post(&body, cancel)?;
        cancelled(cancel)?;
        if response.body.len() as u64 > RESPONSE_LIMIT {
            return Err(GoogleOAuthError::InvalidResponse);
        }
        if response.status == 429 || (500..=599).contains(&response.status) {
            return Err(GoogleOAuthError::Unavailable);
        }
        let mut wire: TokenResponse = serde_json::from_slice(&response.body)
            .map_err(|_| GoogleOAuthError::InvalidResponse)?;
        if response.status != 200 {
            return Err(match wire.error.as_deref() {
                Some("invalid_grant") => GoogleOAuthError::ReauthenticationRequired,
                Some("access_denied") => GoogleOAuthError::Denied,
                Some("invalid_client" | "unauthorized_client") => {
                    GoogleOAuthError::ClientConfiguration
                }
                _ if response.status == 429 || response.status >= 500 => {
                    GoogleOAuthError::Unavailable
                }
                _ => GoogleOAuthError::InvalidResponse,
            });
        }
        if wire.error.is_some()
            || wire.token_type.as_deref() != Some("Bearer")
            || !wire
                .access_token
                .as_deref()
                .is_some_and(|v| valid_secret(v, 8192))
            || wire
                .refresh_token
                .as_deref()
                .is_some_and(|v| !valid_secret(v, 8192))
            || !wire.expires_in.is_some_and(|v| (31..=86400).contains(&v))
        {
            return Err(GoogleOAuthError::InvalidResponse);
        }
        // A refresh may omit the unchanged scope; the persisted grant is validated.
        let scope = wire
            .scope
            .as_deref()
            .or(previous_refresh.map(|_| SCOPE))
            .ok_or(GoogleOAuthError::InsufficientScope)?;
        if scope.split_ascii_whitespace().collect::<Vec<_>>() != [SCOPE] {
            return Err(GoogleOAuthError::InsufficientScope);
        }
        let refresh = wire
            .refresh_token
            .take()
            .or_else(|| previous_refresh.map(str::to_owned))
            .map(Zeroizing::new);
        Ok(GoogleTokenGrant {
            client: self.id.clone(),
            access: Zeroizing::new(wire.access_token.take().unwrap()),
            refresh,
            expires: Instant::now() + Duration::from_secs(wire.expires_in.unwrap() - 30),
        })
    }
}

pub struct PendingGoogleAuthorization {
    listener: mio::net::TcpListener,
    poll: Poll,
    address: SocketAddr,
    redirect: String,
    verifier: Zeroizing<String>,
    state: Zeroizing<String>,
    client: String,
    url: Zeroizing<String>,
    deadline: Instant,
}
impl PendingGoogleAuthorization {
    /// Contains an anti-CSRF nonce. Open via the system browser; do not log it.
    pub fn authorization_url(&self) -> &str {
        &self.url
    }
    pub fn wait_for_code(
        mut self,
        cancel: &AtomicBool,
    ) -> Result<GoogleAuthorizationCode, GoogleOAuthError> {
        let mut events = Events::with_capacity(4);
        let mut attempts = 0;
        loop {
            cancelled(cancel)?;
            let remaining = self
                .deadline
                .checked_duration_since(Instant::now())
                .ok_or(GoogleOAuthError::TimedOut)?;
            match self
                .poll
                .poll(&mut events, Some(remaining.min(Duration::from_millis(250))))
            {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(GoogleOAuthError::Unavailable),
            }
            loop {
                let (stream, peer) = match self.listener.accept() {
                    Ok(pair) => pair,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(_) => return Err(GoogleOAuthError::Unavailable),
                };
                attempts += 1;
                if attempts > 16 {
                    return Err(GoogleOAuthError::InvalidCallback);
                }
                if !peer.ip().is_loopback() {
                    continue;
                }
                let mut stream: TcpStream = stream.into();
                stream
                    .set_nonblocking(false)
                    .map_err(|_| GoogleOAuthError::Unavailable)?;
                let request = read_callback_request(&mut stream, self.deadline, cancel);
                let result = request.and_then(|request| {
                    parse_callback(&request, &self.address.to_string(), &self.state)
                });
                match result {
                    Ok(code) => {
                        reply(&mut stream, true);
                        return Ok(GoogleAuthorizationCode {
                            client: self.client,
                            redirect: self.redirect,
                            verifier: self.verifier,
                            code,
                            deadline: self.deadline,
                        });
                    }
                    Err(
                        error @ (GoogleOAuthError::Denied
                        | GoogleOAuthError::PermissionDenied
                        | GoogleOAuthError::InsufficientScope
                        | GoogleOAuthError::ClientConfiguration
                        | GoogleOAuthError::Unavailable
                        | GoogleOAuthError::InvalidResponse),
                    ) => {
                        reply(&mut stream, false);
                        return Err(error);
                    }
                    Err(GoogleOAuthError::Cancelled) => return Err(GoogleOAuthError::Cancelled),
                    Err(_) => reply(&mut stream, false),
                }
            }
        }
    }
}
pub struct GoogleAuthorizationCode {
    client: String,
    redirect: String,
    verifier: Zeroizing<String>,
    code: Zeroizing<String>,
    deadline: Instant,
}

fn read_callback_request(
    stream: &mut TcpStream,
    flow_deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Zeroizing<Vec<u8>>, GoogleOAuthError> {
    let deadline = flow_deadline.min(Instant::now() + Duration::from_secs(2));
    let mut request = Zeroizing::new(Vec::new());
    let mut buffer = Zeroizing::new([0u8; 1024]);
    loop {
        cancelled(cancel)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or(GoogleOAuthError::InvalidCallback)?;
        stream
            .set_read_timeout(Some(remaining.min(Duration::from_millis(250))))
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        match stream.read(buffer.as_mut()) {
            Ok(0) => return Err(GoogleOAuthError::InvalidCallback),
            Ok(count) => {
                request.extend_from_slice(&buffer[..count]);
                if request.len() > 8192 {
                    return Err(GoogleOAuthError::InvalidCallback);
                }
                if request.windows(4).any(|s| s == b"\r\n\r\n") {
                    return Ok(request);
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(_) => return Err(GoogleOAuthError::InvalidCallback),
        }
    }
}
fn parse_callback(
    request: &[u8],
    authority: &str,
    state: &str,
) -> Result<Zeroizing<String>, GoogleOAuthError> {
    let bad = GoogleOAuthError::InvalidCallback;
    if request.len() > 8192 || !request.ends_with(b"\r\n\r\n") {
        return Err(bad);
    }
    let request = std::str::from_utf8(request).map_err(|_| bad)?;
    let mut lines = request[..request.len() - 4].split("\r\n");
    let first = lines.next().ok_or(bad)?;
    let mut parts = first.split(' ');
    if parts.next() != Some("GET") {
        return Err(bad);
    }
    let target = parts.next().ok_or(bad)?;
    if !matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0"))
        || parts.next().is_some()
        || !target.starts_with("/?")
        || target.contains('#')
        || target.chars().any(|c| c.is_control() || c == ' ')
    {
        return Err(bad);
    }
    let mut host = false;
    let mut names = std::collections::HashSet::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or(bad)?;
        if name.is_empty() || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(bad);
        }
        let name = name.to_ascii_lowercase();
        if !names.insert(name.clone()) || value.chars().any(|c| c.is_control() && c != '\t') {
            return Err(bad);
        }
        match name.as_str() {
            "host" => {
                if value.trim() != authority {
                    return Err(bad);
                }
                host = true;
            }
            "transfer-encoding" => return Err(bad),
            "content-length" if value.trim() != "0" => return Err(bad),
            _ => {}
        }
    }
    if !host {
        return Err(bad);
    }
    let query = &target[2..];
    let mut index = 0;
    while index < query.len() {
        if query.as_bytes()[index] == b'%' {
            if index + 2 >= query.len()
                || !query.as_bytes()[index + 1..index + 3]
                    .iter()
                    .all(u8::is_ascii_hexdigit)
            {
                return Err(bad);
            }
            index += 3;
        } else {
            index += 1;
        }
    }
    let mut fields = std::collections::BTreeMap::new();
    for (name, value) in form_urlencoded::parse(query.as_bytes()) {
        if fields
            .insert(name.into_owned(), Zeroizing::new(value.into_owned()))
            .is_some()
        {
            return Err(bad);
        }
    }
    let supplied = fields.get("state").ok_or(bad)?;
    if supplied.as_bytes().ct_eq(state.as_bytes()).unwrap_u8() != 1 {
        return Err(bad);
    }
    if fields
        .get("iss")
        .is_some_and(|issuer| issuer.as_str() != "https://accounts.google.com")
    {
        return Err(bad);
    }
    if let Some(error) = fields.get("error") {
        if fields.contains_key("code") {
            return Err(bad);
        }
        return Err(match error.as_str() {
            "access_denied" => GoogleOAuthError::Denied,
            "admin_policy_enforced" | "org_internal" => GoogleOAuthError::PermissionDenied,
            "invalid_scope" => GoogleOAuthError::InsufficientScope,
            "invalid_request"
            | "unauthorized_client"
            | "invalid_client"
            | "redirect_uri_mismatch" => GoogleOAuthError::ClientConfiguration,
            "temporarily_unavailable" | "server_error" => GoogleOAuthError::Unavailable,
            _ => GoogleOAuthError::InvalidResponse,
        });
    }
    let code = fields.remove("code").ok_or(bad)?;
    if !valid_secret(&code, 4096) {
        return Err(bad);
    }
    Ok(code)
}
fn reply(stream: &mut TcpStream, ok: bool) {
    let body = if ok {
        "Sign-in received. You can close this tab and return to Saveborne."
    } else {
        "Sign-in was not completed. Return to Saveborne."
    };
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
        if ok { "200 OK" } else { "400 Bad Request" },
        body.len()
    );
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let _ = stream.write_all(response.as_bytes());
}

struct OAuthResponse {
    status: u16,
    body: Zeroizing<Vec<u8>>,
}
trait OAuthHttp {
    fn post(&mut self, body: &str, cancel: &AtomicBool) -> Result<OAuthResponse, GoogleOAuthError>;
}
struct NetworkOAuth;
impl OAuthHttp for NetworkOAuth {
    fn post(&mut self, body: &str, cancel: &AtomicBool) -> Result<OAuthResponse, GoogleOAuthError> {
        cancelled(cancel)?;
        let client = crate::google_drive::shared_http_client()
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        let response = client
            .post(TOKEN_ENDPOINT)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept-Encoding", "identity")
            .body(body.to_owned())
            .send()
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        let status = response.status().as_u16();
        let mut bytes = Zeroizing::new(Vec::new());
        response
            .take(RESPONSE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| GoogleOAuthError::Unavailable)?;
        cancelled(cancel)?;
        if bytes.len() as u64 > RESPONSE_LIMIT {
            return Err(GoogleOAuthError::InvalidResponse);
        }
        Ok(OAuthResponse {
            status,
            body: bytes,
        })
    }
}
#[derive(Deserialize)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    token_type: Option<String>,
    expires_in: Option<u64>,
    scope: Option<String>,
    error: Option<String>,
}
impl Drop for TokenResponse {
    fn drop(&mut self) {
        if let Some(value) = &mut self.access_token {
            value.zeroize();
        }
        if let Some(value) = &mut self.refresh_token {
            value.zeroize();
        }
    }
}
pub struct GoogleTokenGrant {
    client: String,
    access: Zeroizing<String>,
    refresh: Option<Zeroizing<String>>,
    expires: Instant,
}
impl GoogleTokenGrant {
    fn access_token(&self) -> Result<DriveAccessToken, GoogleOAuthError> {
        if Instant::now() >= self.expires {
            return Err(GoogleOAuthError::ReauthenticationRequired);
        }
        DriveAccessToken::new(self.access.as_str().to_owned())
            .map_err(|_| GoogleOAuthError::InvalidResponse)
    }
    /// Store no credentials before Google's Drive endpoint proves this account.
    pub fn verify_account(
        self,
        expected: Option<&str>,
        cancel: &AtomicBool,
    ) -> Result<VerifiedGoogleDriveAccount, GoogleOAuthError> {
        let token = self.access_token()?;
        let identity =
            crate::google_drive::token_account_identity(&token, cancel).map_err(|e| match e {
                DriveError::AuthenticationRequired => GoogleOAuthError::ReauthenticationRequired,
                DriveError::PermissionDenied => GoogleOAuthError::PermissionDenied,
                DriveError::StorageFull => GoogleOAuthError::StorageFull,
                DriveError::Cancelled => GoogleOAuthError::Cancelled,
                DriveError::Unavailable => GoogleOAuthError::Unavailable,
                _ => GoogleOAuthError::InvalidResponse,
            })?;
        self.bind_identity(identity, expected)
    }
    fn bind_identity(
        self,
        identity: String,
        expected: Option<&str>,
    ) -> Result<VerifiedGoogleDriveAccount, GoogleOAuthError> {
        if !valid_account(&identity) || expected.is_some_and(|id| id != identity) {
            return Err(GoogleOAuthError::IdentityChanged);
        }
        Ok(VerifiedGoogleDriveAccount {
            identity,
            grant: self,
        })
    }
}
pub struct VerifiedGoogleDriveAccount {
    identity: String,
    grant: GoogleTokenGrant,
}
impl VerifiedGoogleDriveAccount {
    // Reuse only inside one bounded worker, while the verified access grant is
    // fresh and the protected account/client/refresh credentials are unchanged.
    pub(crate) fn reusable_for(&self,client:&str,account:&GoogleDriveAccount)->bool{
        self.client_id()==client && self.account_identity()==account.account_identity()
            && Instant::now()<self.grant.expires
            && self.stored(Some(account)).is_ok_and(|stored|stored.same_credentials(account))
    }
    pub fn account_identity(&self) -> &str {
        &self.identity
    }
    pub fn client_id(&self) -> &str {
        &self.grant.client
    }
    pub fn access_token(&self) -> Result<DriveAccessToken, GoogleOAuthError> {
        self.grant.access_token()
    }
    pub(crate) fn stored(
        &self,
        previous: Option<&GoogleDriveAccount>,
    ) -> Result<GoogleDriveAccount, GoogleOAuthError> {
        let previous = previous
            .filter(|p| p.account == self.identity && p.client == self.grant.client && p.valid());
        let refresh = self
            .grant
            .refresh
            .as_deref()
            .map(|s| s.as_str())
            .or_else(|| previous.map(|p| p.refresh.as_str()))
            .ok_or(GoogleOAuthError::OfflineAccessUnavailable)?;
        Ok(GoogleDriveAccount {
            account: self.identity.clone(),
            client: self.grant.client.clone(),
            refresh: Zeroizing::new(refresh.to_owned()),
        })
    }
}
/// Long-lived credentials can only leave the core through encrypted configuration
/// generations. No public raw-token getter, Debug or Serialize implementation.
pub struct GoogleDriveAccount {
    account: String,
    client: String,
    refresh: Zeroizing<String>,
}
impl GoogleDriveAccount {
    pub(crate) fn same_credentials(&self, other: &Self) -> bool {
        self.account == other.account
            && self.client == other.client
            && self
                .refresh
                .as_bytes()
                .ct_eq(other.refresh.as_bytes())
                .unwrap_u8()
                == 1
    }
    pub fn account_identity(&self) -> &str {
        &self.account
    }
    pub fn client_id(&self) -> &str {
        &self.client
    }
    pub(crate) fn storage_id(&self) -> String {
        account_storage_id(&self.account, &self.client)
    }
    fn valid(&self) -> bool {
        valid_account(&self.account)
            && valid_client(&self.client)
            && valid_secret(&self.refresh, 8192)
    }
    pub(crate) fn from_value(value: &Value) -> Result<Self, GoogleOAuthError> {
        let map = value.as_object().ok_or(GoogleOAuthError::InvalidResponse)?;
        if map.len() != 4 || map.get("scope").and_then(Value::as_str) != Some(SCOPE) {
            return Err(GoogleOAuthError::InvalidResponse);
        }
        let get = |key| {
            map.get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(GoogleOAuthError::InvalidResponse)
        };
        let account = Self {
            account: get("account")?,
            client: get("client")?,
            refresh: Zeroizing::new(get("refresh")?),
        };
        if !account.valid() {
            return Err(GoogleOAuthError::InvalidResponse);
        }
        Ok(account)
    }
    pub(crate) fn to_protected_value(&self) -> Value {
        serde_json::json!({"account":self.account,"client":self.client,"scope":SCOPE,"refresh":self.refresh.as_str()})
    }
}
pub(crate) fn account_storage_id(account: &str, client: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"saveborne-google-account-v1\0");
    hash.update(client.as_bytes());
    hash.update(b"\0");
    hash.update(account.as_bytes());
    format!("{:x}", hash.finalize())
}

#[cfg(test)]
mod tests;
