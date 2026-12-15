use super::*;
use crate::profile_google::{GoogleConnectBackend, connect_with_backend};
use crate::{CloudProfileError, CloudProfileEvent, CloudProfilePhase, GoogleConnectRequest};
use crate::{ConfigurationStore, SaveborneConfiguration};
use serde_json::json;
use std::collections::BTreeMap;
mod worker_reuse;

const CLIENT: &str = "123456789-test.apps.googleusercontent.com";
const REFRESH: &str = "synthetic-refresh-token-fixture";
const ACCESS: &str = "synthetic-access-token-fixture";
fn client() -> GoogleOAuthClient {
    GoogleOAuthClient::new(CLIENT.into(), None).unwrap()
}
fn code() -> GoogleAuthorizationCode {
    GoogleAuthorizationCode {
        client: CLIENT.into(),
        redirect: "http://127.0.0.1:49123/".into(),
        verifier: Zeroizing::new("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into()),
        code: Zeroizing::new("synthetic/code+with&encoded?characters".into()),
        deadline: Instant::now() + Duration::from_secs(60),
    }
}
fn valid_response() -> Value {
    json!({"access_token":ACCESS,"refresh_token":REFRESH,"token_type":"Bearer","expires_in":3600,"scope":SCOPE})
}
struct FakeOAuth {
    status: u16,
    body: Vec<u8>,
    forms: Vec<BTreeMap<String, String>>,
}
impl FakeOAuth {
    fn new(status: u16, value: Value) -> Self {
        Self {
            status,
            body: serde_json::to_vec(&value).unwrap(),
            forms: vec![],
        }
    }
    fn grant(&mut self) -> GoogleTokenGrant {
        client()
            .exchange_with(code(), &AtomicBool::new(false), self)
            .unwrap()
    }
}
impl OAuthHttp for FakeOAuth {
    fn post(&mut self, body: &str, _: &AtomicBool) -> Result<OAuthResponse, GoogleOAuthError> {
        let fields = form_urlencoded::parse(body.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        self.forms.push(fields);
        Ok(OAuthResponse {
            status: self.status,
            body: Zeroizing::new(self.body.clone()),
        })
    }
}
fn callback(authority: &str, query: &str) -> Vec<u8> {
    format!("GET /?{query} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n\r\n").into_bytes()
}

#[test]
fn pkce_matches_rfc_vector_and_browser_url_requests_only_app_files() {
    assert_eq!(
        challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    let first = client().begin_authorization().unwrap();
    let second = client().begin_authorization().unwrap();
    assert!(first.address.ip().is_loopback() && first.address.port() != 0);
    assert!(
        first.verifier.as_str() != second.verifier.as_str()
            && first.state.as_str() != second.state.as_str()
    );
    assert!(first.verifier.len() == 43 && first.state.len() == 43);
    let url = reqwest::Url::parse(first.authorization_url()).unwrap();
    assert_eq!(
        url.origin().ascii_serialization(),
        "https://accounts.google.com"
    );
    let fields: BTreeMap<_, _> = url.query_pairs().collect();
    assert_eq!(fields["client_id"], CLIENT);
    assert_eq!(fields["scope"], SCOPE);
    assert_eq!(fields["access_type"], "offline");
    assert_eq!(fields["response_type"], "code");
    assert_eq!(fields["code_challenge_method"], "S256");
    assert_eq!(fields["code_challenge"], challenge(&first.verifier));
    assert_eq!(fields["redirect_uri"], format!("http://{}/", first.address));
    assert!(!first.authorization_url().contains(first.verifier.as_str()));
    assert!(!fields.contains_key("client_secret"));
    for bad in [
        "",
        "stolen-client",
        "id.apps.googleusercontent.com.attacker.invalid",
        "id/evil.apps.googleusercontent.com",
    ] {
        assert!(GoogleOAuthClient::new(bad.into(), None).is_err());
    }
}

#[test]
fn callback_rejects_csrf_ambiguous_fields_wrong_hosts_and_request_smuggling() {
    let authority = "127.0.0.1:49123";
    let request = callback(
        authority,
        "state=synthetic-state&code=a%2Fb%2B%26%3F&scope=ignored-browser-copy",
    );
    assert!(
        parse_callback(&request, authority, "synthetic-state")
            .unwrap()
            .as_str()
            == "a/b+&?"
    );
    for query in [
        "state=wrong&code=x",
        "code=x",
        "state=synthetic-state",
        "state=synthetic-state&code=x&code=y",
        "state=synthetic-state&state=synthetic-state&code=x",
        "state=synthetic-state&code=%zz",
        "state=synthetic-state&code=%00",
        "state=synthetic-state&code=%FF",
        "state=synthetic-state&code=x&error=access_denied",
        "state=synthetic-state&code=x&iss=https%3A%2F%2Fattacker.invalid",
    ] {
        assert!(matches!(
            parse_callback(&callback(authority, query), authority, "synthetic-state"),
            Err(GoogleOAuthError::InvalidCallback)
        ));
    }
    assert!(matches!(
        parse_callback(
            &callback(authority, "state=synthetic-state&error=access_denied"),
            authority,
            "synthetic-state"
        ),
        Err(GoogleOAuthError::Denied)
    ));
    assert!(
        parse_callback(
            &callback("localhost:49123", "state=synthetic-state&code=x"),
            authority,
            "synthetic-state"
        )
        .is_err()
    );
    for request in [
        "POST /?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\n\r\n",
        "GET http://127.0.0.1:49123/?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\n\r\n",
        "GET /?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\nHost: 127.0.0.1:49123\r\n\r\n",
        "GET /?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\nTransfer-Encoding: chunked\r\n\r\n",
        "GET /?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\nContent-Length: 1\r\n\r\nX",
        "GET /?state=s&code=x HTTP/1.1\r\nHost: 127.0.0.1:49123\r\n Folded: bad\r\n\r\n",
    ] {
        assert!(parse_callback(request.as_bytes(), authority, "s").is_err());
    }
}

#[test]
fn real_loopback_ignores_invalid_state_and_exchanges_a_single_valid_code() {
    let client = client();
    let flow = client.begin_authorization().unwrap();
    let address = flow.address;
    let state = flow.state.as_str().to_owned();
    let expected_verifier = flow.verifier.as_str().to_owned();
    let worker = std::thread::spawn(move || {
        for (query, expected) in [
            ("state=wrong&code=ignored".into(), "HTTP/1.1 400"),
            (
                format!("state={state}&code=synthetic%2Fcode%2Bwith%26encoded%3Fcharacters"),
                "HTTP/1.1 200",
            ),
        ] {
            let mut socket = TcpStream::connect_timeout(&address, Duration::from_secs(2)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .write_all(&callback(&address.to_string(), &query))
                .unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            assert!(response.starts_with(expected));
            assert!(
                response.contains("Cache-Control: no-store")
                    && response.contains("Referrer-Policy: no-referrer")
            );
            assert!(!response.contains(&state) && !response.contains("synthetic/code"));
        }
    });
    let code = flow.wait_for_code(&AtomicBool::new(false)).unwrap();
    worker.join().unwrap();
    let mut http = FakeOAuth::new(200, valid_response());
    let grant = client
        .exchange_with(code, &AtomicBool::new(false), &mut http)
        .unwrap();
    assert!(grant.access_token().is_ok());
    assert!(grant.refresh.as_ref().unwrap().as_str() == REFRESH);
    assert_eq!(http.forms.len(), 1);
    let form = &http.forms[0];
    assert_eq!(form["code_verifier"], expected_verifier);
    assert_eq!(form["grant_type"], "authorization_code");
    assert_eq!(form["redirect_uri"], format!("http://{address}/"));
    assert_eq!(form["code"], "synthetic/code+with&encoded?characters");
    assert!(!form.contains_key("state"));
}

#[test]
fn cancellation_expiry_denial_and_wrong_client_never_exchange_tokens() {
    let cancel = AtomicBool::new(true);
    assert!(matches!(
        client()
            .begin_authorization()
            .unwrap()
            .wait_for_code(&cancel),
        Err(GoogleOAuthError::Cancelled)
    ));
    let mut flow = client().begin_authorization().unwrap();
    flow.deadline = Instant::now() - Duration::from_secs(1);
    assert!(matches!(
        flow.wait_for_code(&AtomicBool::new(false)),
        Err(GoogleOAuthError::TimedOut)
    ));
    let mut http = FakeOAuth::new(200, valid_response());
    assert!(matches!(
        client().exchange_with(code(), &cancel, &mut http),
        Err(GoogleOAuthError::Cancelled)
    ));
    let other =
        GoogleOAuthClient::new("999-other.apps.googleusercontent.com".into(), None).unwrap();
    assert!(matches!(
        other.exchange_with(code(), &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::ClientConfiguration)
    ));
    let mut expired = code();
    expired.deadline = Instant::now() - Duration::from_secs(1);
    assert!(matches!(
        client().exchange_with(expired, &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::TimedOut)
    ));
    assert!(http.forms.is_empty());
}

#[test]
fn malformed_token_responses_and_broader_scopes_never_become_credentials() {
    for (field, value) in [
        ("token_type", json!("DPoP")),
        ("access_token", json!("bad\r\nheader")),
        ("access_token", json!("")),
        ("refresh_token", json!("")),
        ("expires_in", json!(30)),
        ("expires_in", json!(86401)),
        ("scope", json!("https://www.googleapis.com/auth/drive")),
        (
            "scope",
            json!(format!(
                "{SCOPE} https://www.googleapis.com/auth/drive.readonly"
            )),
        ),
    ] {
        let mut wire = valid_response();
        wire[field] = value;
        let mut http = FakeOAuth::new(200, wire);
        assert!(
            client()
                .exchange_with(code(), &AtomicBool::new(false), &mut http)
                .is_err()
        );
    }
    for status in [429, 503] {
        let mut http = FakeOAuth {
            status,
            body: b"<html>service unavailable</html>".to_vec(),
            forms: vec![],
        };
        assert!(matches!(
            client().exchange_with(code(), &AtomicBool::new(false), &mut http),
            Err(GoogleOAuthError::Unavailable)
        ));
    }
    let mut http = FakeOAuth::new(
        400,
        json!({"error":"invalid_grant","error_description":"must never reach a log"}),
    );
    assert!(matches!(
        client().exchange_with(code(), &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::ReauthenticationRequired)
    ));
    let mut http = FakeOAuth {
        status: 200,
        body: vec![b' '; RESPONSE_LIMIT as usize + 1],
        forms: vec![],
    };
    assert!(matches!(
        client().exchange_with(code(), &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::InvalidResponse)
    ));
    http.body = br#"{"access_token":"first","access_token":"second"}"#.to_vec();
    assert!(matches!(
        client().exchange_with(code(), &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::InvalidResponse)
    ));
}

#[test]
fn refresh_preserves_offline_grant_and_rejects_identity_changes_without_mutation() {
    let mut http = FakeOAuth::new(200, valid_response());
    let verified = http
        .grant()
        .bind_identity("account_1".into(), None)
        .unwrap();
    let stored = verified.stored(None).unwrap();
    let mut response = valid_response();
    response.as_object_mut().unwrap().remove("refresh_token");
    response.as_object_mut().unwrap().remove("scope");
    let mut http = FakeOAuth::new(200, response);
    let grant = client()
        .refresh_with(&stored, &AtomicBool::new(false), &mut http)
        .unwrap();
    assert!(grant.refresh.as_ref().unwrap().as_str() == REFRESH);
    assert_eq!(http.forms[0]["grant_type"], "refresh_token");
    assert_eq!(http.forms[0]["refresh_token"], REFRESH);
    assert!(matches!(
        grant.bind_identity("account_2".into(), Some("account_1")),
        Err(GoogleOAuthError::IdentityChanged)
    ));
    assert!(stored.refresh.as_str() == REFRESH);
    let mut http = FakeOAuth::new(400, json!({"error":"invalid_grant"}));
    assert!(matches!(
        client().refresh_with(&stored, &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::ReauthenticationRequired)
    ));
    assert!(stored.refresh.as_str() == REFRESH);
    let other =
        GoogleOAuthClient::new("999-other.apps.googleusercontent.com".into(), None).unwrap();
    let calls = http.forms.len();
    assert!(matches!(
        other.refresh_with(&stored, &AtomicBool::new(false), &mut http),
        Err(GoogleOAuthError::ClientConfiguration)
    ));
    assert_eq!(http.forms.len(), calls);
    let mut http = FakeOAuth::new(200, valid_response());
    let mut expired = http.grant();
    expired.expires = Instant::now() - Duration::from_secs(1);
    assert!(matches!(
        expired.access_token(),
        Err(GoogleOAuthError::ReauthenticationRequired)
    ));
}

#[test]
fn encrypted_account_persistence_retains_keys_routes_other_accounts_and_earlier_generations() {
    let mut random = [0; 16];
    getrandom::getrandom(&mut random).unwrap();
    let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let root = std::env::temp_dir().join(format!("saveborne-oauth-fixture-{name}"));
    std::fs::create_dir(&root).unwrap();
    let mut config = SaveborneConfiguration::fresh().unwrap();
    let backup = config.backup_key().unwrap();
    let route = config
        .create_cloud_route("google-drive".into(), "account_1".into(), "folder_1".into())
        .unwrap();
    config
        .select_sync_destination(Some(crate::SyncDestination::Cloud {
            route_id: route.id().into(),
        }))
        .unwrap();
    let store = ConfigurationStore::open(&root).unwrap();
    let key = [b'1'; 64];
    let first = store.save(&config, &key, None).unwrap();
    let first_path = root
        .join("saveborne-config-v1")
        .join(&first.id)
        .join("config.enc");
    let before = std::fs::read(&first_path).unwrap();
    let mut http = FakeOAuth::new(200, valid_response());
    let one = http
        .grant()
        .bind_identity("account_1".into(), None)
        .unwrap();
    config.remember_google_drive_account(&one).unwrap();
    let two = http
        .grant()
        .bind_identity("account_2".into(), None)
        .unwrap();
    config.remember_google_drive_account(&two).unwrap();
    // Re-consent without another refresh token retains only the same account/client's token.
    http.body = serde_json::to_vec(
        &json!({"access_token":ACCESS,"token_type":"Bearer","expires_in":3600,"scope":SCOPE}),
    )
    .unwrap();
    let same = http
        .grant()
        .bind_identity("account_1".into(), None)
        .unwrap();
    config.remember_google_drive_account(&same).unwrap();
    let unknown = http
        .grant()
        .bind_identity("account_3".into(), None)
        .unwrap();
    assert!(matches!(
        unknown.stored(None),
        Err(GoogleOAuthError::OfflineAccessUnavailable)
    ));
    assert!(config.remember_google_drive_account(&unknown).is_err());
    let second = store.save(&config, &key, Some(&first)).unwrap();
    let (loaded, revision) = store.load(&key).unwrap().unwrap();
    assert_eq!(revision, second);
    for id in ["account_1", "account_2"] {
        let account = loaded.google_drive_account(id, CLIENT).unwrap().unwrap();
        assert!(account.refresh.as_str() == REFRESH);
    }
    assert!(
        loaded
            .google_drive_account("account_3", CLIENT)
            .unwrap()
            .is_none()
    );
    assert!(loaded.backup_key().unwrap().as_slice() == backup.as_slice());
    assert!(
        loaded.selected_sync_destination().unwrap() == config.selected_sync_destination().unwrap()
    );
    assert_eq!(std::fs::read(first_path).unwrap(), before);
    for generation in [&first, &second] {
        for file in ["config.enc", "config.enc.sha256", "record.json"] {
            let bytes = std::fs::read(
                root.join("saveborne-config-v1")
                    .join(&generation.id)
                    .join(file),
            )
            .unwrap();
            for secret in [REFRESH.as_bytes(), ACCESS.as_bytes(), backup.as_slice()] {
                assert!(!bytes.windows(secret.len()).any(|part| part == secret));
            }
        }
    }
    let mut value = one.stored(None).unwrap().to_protected_value();
    value["scope"] = json!("https://www.googleapis.com/auth/drive");
    assert!(GoogleDriveAccount::from_value(&value).is_err());
    let expected = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(root.file_name().unwrap());
    assert_eq!(std::fs::canonicalize(&root).unwrap(), expected);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn authenticated_oauth_error_callbacks_end_promptly_without_echoing_provider_details() {
    for (error, expected) in [
        ("invalid_scope", GoogleOAuthError::InsufficientScope),
        ("unauthorized_client", GoogleOAuthError::ClientConfiguration),
        ("admin_policy_enforced", GoogleOAuthError::PermissionDenied),
        ("server_error", GoogleOAuthError::Unavailable),
        (
            "unknown_provider_refusal",
            GoogleOAuthError::InvalidResponse,
        ),
    ] {
        let mut flow = client().begin_authorization().unwrap();
        flow.deadline = Instant::now() + Duration::from_secs(2);
        let address = flow.address;
        let state = flow.state.as_str().to_owned();
        let worker = std::thread::spawn(move || {
            let mut socket = TcpStream::connect_timeout(&address, Duration::from_secs(1)).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            socket
                .write_all(&callback(
                    &address.to_string(),
                    &format!(
                        "state={state}&error={error}&error_description=private-provider-detail"
                    ),
                ))
                .unwrap();
            let mut response = String::new();
            socket.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 400"));
            assert!(!response.contains("private-provider-detail") && !response.contains(&state));
        });
        assert!(
            matches!(flow.wait_for_code(&AtomicBool::new(false)),Err(actual) if actual==expected)
        );
        worker.join().unwrap();
    }
}
const CONNECT_KEY: &[u8] = &[b'1'; 64];
struct ConnectFixture {
    root: std::path::PathBuf,
    backup: Zeroizing<Vec<u8>>,
}
impl ConnectFixture {
    fn new() -> Self {
        let mut bytes = [0; 16];
        getrandom::getrandom(&mut bytes).unwrap();
        let unique: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let root = std::env::temp_dir().join(format!("saveborne-connect-fixture-{unique}"));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("sentinel.sav"), b"untouched fixture progress").unwrap();
        let config = SaveborneConfiguration::fresh().unwrap();
        let backup = config.backup_key().unwrap();
        ConfigurationStore::open(&root)
            .unwrap()
            .save(&config, CONNECT_KEY, None)
            .unwrap();
        Self { root, backup }
    }
    fn read(&self) -> SaveborneConfiguration {
        ConfigurationStore::open_existing(&self.root)
            .unwrap()
            .load(CONNECT_KEY)
            .unwrap()
            .unwrap()
            .0
    }
}
impl Drop for ConnectFixture {
    fn drop(&mut self) {
        assert!(self.read().backup_key().unwrap().as_slice() == self.backup.as_slice());
        assert_eq!(
            std::fs::read(self.root.join("sentinel.sav")).unwrap(),
            b"untouched fixture progress"
        );
        let expected = std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(self.root.file_name().unwrap());
        assert_eq!(std::fs::canonicalize(&self.root).unwrap(), expected);
        std::fs::remove_dir_all(&self.root).unwrap();
    }
}
struct ConnectBackend {
    verified: Option<VerifiedGoogleDriveAccount>,
    calls: usize,
    edit: Option<Box<dyn FnOnce()>>,
    cancel_after_proof: bool,
}
impl ConnectBackend {
    fn new() -> Self {
        Self {
            verified: Some(
                FakeOAuth::new(200, valid_response())
                    .grant()
                    .bind_identity("account_1".into(), None)
                    .unwrap(),
            ),
            calls: 0,
            edit: None,
            cancel_after_proof: false,
        }
    }
}
impl GoogleConnectBackend for ConnectBackend {
    fn authorize(
        &mut self,
        _: Option<&str>,
        cancel: &AtomicBool,
        browser: &mut dyn FnMut(&str) -> Result<(), CloudProfileError>,
    ) -> Result<VerifiedGoogleDriveAccount, CloudProfileError> {
        self.calls += 1;
        browser("https://accounts.google.com/o/oauth2/v2/auth?state=synthetic-fixture")?;
        if let Some(edit) = self.edit.take() {
            edit();
        }
        if self.cancel_after_proof {
            cancel.store(true, Ordering::Relaxed);
        }
        Ok(self.verified.take().unwrap())
    }
}
#[test]
fn profile_connection_stores_verified_account_without_enabling_cloud_or_leaking_tokens() {
    let fixture = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    let mut opened = 0;
    let result = connect_with_backend(
        &fixture.root,
        CONNECT_KEY,
        CLIENT,
        GoogleConnectRequest::default(),
        &AtomicBool::new(false),
        &mut |url| {
            assert!(url.starts_with("https://accounts.google.com/"));
            opened += 1;
            Ok(())
        },
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert_eq!(opened, 1);
    assert_eq!(backend.calls, 1);
    assert_eq!(result.account_identity, "account_1");
    let config = fixture.read();
    assert!(
        config
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_some()
    );
    assert!(config.selected_sync_destination().unwrap().is_none());
    let json = serde_json::to_string(&result).unwrap();
    assert!(!json.contains(REFRESH) && !json.contains(ACCESS) && !json.contains("recovery_key"));
}
#[test]
fn reconnect_requires_fresh_offline_access_and_preserves_existing_grant_on_failure() {
    let fixture = ConnectFixture::new();
    let connect = |request, backend: &mut ConnectBackend| {
        connect_with_backend(
            &fixture.root,
            CONNECT_KEY,
            CLIENT,
            request,
            &AtomicBool::new(false),
            &mut |_| Ok(()),
            &mut |_| {},
            backend,
        )
    };
    connect(GoogleConnectRequest::default(), &mut ConnectBackend::new()).unwrap();
    let mut stale = ConnectBackend::new();
    assert!(connect(GoogleConnectRequest {
        expected_route: Some("a".repeat(32)),
        expected_account: Some("account_1".into()),
    }, &mut stale).is_err());
    assert!(stale.verified.is_some(), "unavailable vault must fail before consent");
    let reconnect = || GoogleConnectRequest {
        expected_route: None,
        expected_account: Some("account_1".into()),
    };
    let mut backend = ConnectBackend::new();
    backend.verified.as_mut().unwrap().grant.refresh = None;
    assert!(matches!(
        connect(reconnect(), &mut backend),
        Err(CloudProfileError::OAuth(GoogleOAuthError::OfflineAccessUnavailable))
    ));
    let saved = || fixture.read().google_drive_account("account_1", CLIENT).unwrap().unwrap();
    assert_eq!(saved().refresh.as_str(), REFRESH);
    let mut fresh = ConnectBackend::new();
    fresh.verified.as_mut().unwrap().grant.refresh = Some(Zeroizing::new("new-synthetic-refresh-grant".into()));
    connect(reconnect(), &mut fresh).unwrap();
    assert_eq!(saved().refresh.as_str(), "new-synthetic-refresh-grant");
}

#[test]
fn profile_connection_rebases_unrelated_settings_and_retries_cas_without_repeating_consent() {
    let fixture = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    let mut saves = 0;
    connect_with_backend(
        &fixture.root,
        CONNECT_KEY,
        CLIENT,
        GoogleConnectRequest::default(),
        &AtomicBool::new(false),
        &mut |_| Ok(()),
        &mut |event| {
            if event == CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile) {
                saves += 1;
                if saves == 1 {
                    let store = ConfigurationStore::open_existing(&fixture.root).unwrap();
                    let (mut config, revision) = store.load(CONNECT_KEY).unwrap().unwrap();
                    config.set_enabled("fixture:concurrent", true).unwrap();
                    store.save(&config, CONNECT_KEY, Some(&revision)).unwrap();
                }
            }
        },
        &mut backend,
    )
    .unwrap();
    assert_eq!(backend.calls, 1);
    assert_eq!(saves, 2);
    let config = fixture.read();
    assert_eq!(config.enabled("fixture:concurrent"), Some(true));
    assert!(
        config
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_some()
    );
}
#[test]
fn profile_connection_never_overwrites_a_newer_same_account_grant() {
    let fixture = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    let root = fixture.root.clone();
    backend.edit = Some(Box::new(move || {
        let mut response = valid_response();
        response["refresh_token"] = json!("synthetic-newer-grant");
        let newer = FakeOAuth::new(200, response)
            .grant()
            .bind_identity("account_1".into(), None)
            .unwrap();
        let store = ConfigurationStore::open_existing(&root).unwrap();
        let (mut config, revision) = store.load(CONNECT_KEY).unwrap().unwrap();
        config.remember_google_drive_account(&newer).unwrap();
        store.save(&config, CONNECT_KEY, Some(&revision)).unwrap();
    }));
    assert!(matches!(
        connect_with_backend(
            &fixture.root,
            CONNECT_KEY,
            CLIENT,
            GoogleConnectRequest::default(),
            &AtomicBool::new(false),
            &mut |_| Ok(()),
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    assert!(
        fixture
            .read()
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .unwrap()
            .refresh
            .as_str()
            == "synthetic-newer-grant"
    );
}
#[test]
fn profile_connection_preserves_verified_consent_on_cancel_but_holds_wrong_identity_and_missing_offline_access()
 {
    let fixture = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    backend.cancel_after_proof = true;
    let cancel = AtomicBool::new(false);
    connect_with_backend(
        &fixture.root,
        CONNECT_KEY,
        CLIENT,
        GoogleConnectRequest::default(),
        &cancel,
        &mut |_| Ok(()),
        &mut |_| {},
        &mut backend,
    )
    .unwrap();
    assert!(cancel.load(Ordering::Relaxed));
    assert!(
        fixture
            .read()
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_some()
    );
    let empty = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    assert!(matches!(
        connect_with_backend(
            &empty.root,
            CONNECT_KEY,
            CLIENT,
            GoogleConnectRequest {
                expected_route: None,
                expected_account: Some("account_2".into())
            },
            &AtomicBool::new(false),
            &mut |_| Ok(()),
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::OAuth(GoogleOAuthError::IdentityChanged))
    ));
    let mut response = valid_response();
    response.as_object_mut().unwrap().remove("refresh_token");
    let mut backend = ConnectBackend::new();
    backend.verified = Some(
        FakeOAuth::new(200, response)
            .grant()
            .bind_identity("account_1".into(), None)
            .unwrap(),
    );
    assert!(matches!(
        connect_with_backend(
            &empty.root,
            CONNECT_KEY,
            CLIENT,
            GoogleConnectRequest::default(),
            &AtomicBool::new(false),
            &mut |_| Ok(()),
            &mut |_| {},
            &mut backend
        ),
        Err(CloudProfileError::OAuth(
            GoogleOAuthError::OfflineAccessUnavailable
        ))
    ));
    assert!(
        empty
            .read()
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_none()
    );
}
#[test]
fn profile_connection_bounds_contention_and_never_opens_browser_without_a_valid_profile() {
    let fixture = ConnectFixture::new();
    let mut backend = ConnectBackend::new();
    let mut saves = 0;
    let result = connect_with_backend(
        &fixture.root,
        CONNECT_KEY,
        CLIENT,
        GoogleConnectRequest::default(),
        &AtomicBool::new(false),
        &mut |_| Ok(()),
        &mut |event| {
            if event == CloudProfileEvent::Phase(CloudProfilePhase::SavingProfile) {
                saves += 1;
                let store = ConfigurationStore::open_existing(&fixture.root).unwrap();
                let (mut config, revision) = store.load(CONNECT_KEY).unwrap().unwrap();
                config
                    .set_enabled(&format!("fixture:edit-{saves}"), true)
                    .unwrap();
                store.save(&config, CONNECT_KEY, Some(&revision)).unwrap();
            }
        },
        &mut backend,
    );
    assert!(matches!(
        result,
        Err(CloudProfileError::Configuration(
            crate::ConfigurationError::Changed
        ))
    ));
    assert_eq!(saves, 3);
    assert_eq!(backend.calls, 1);
    assert!(
        fixture
            .read()
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_none()
    );
    let missing = fixture.root.join("missing");
    let mut opened = 0;
    assert!(
        crate::run_profile_google_connect(
            &missing,
            CONNECT_KEY,
            &client(),
            GoogleConnectRequest::default(),
            &AtomicBool::new(false),
            &mut |_| {
                opened += 1;
                Ok(())
            },
            &mut |_| {}
        )
        .is_err()
    );
    assert_eq!(opened, 0);
    assert!(!missing.exists());
    let result = crate::run_profile_google_connect(
        &fixture.root,
        CONNECT_KEY,
        &client(),
        GoogleConnectRequest::default(),
        &AtomicBool::new(false),
        &mut |_| {
            opened += 1;
            Err(CloudProfileError::BrowserUnavailable)
        },
        &mut |_| {},
    );
    assert!(matches!(result, Err(CloudProfileError::BrowserUnavailable)));
    assert_eq!(opened, 1);
    assert!(
        fixture
            .read()
            .google_drive_account("account_1", CLIENT)
            .unwrap()
            .is_none()
    );
}
