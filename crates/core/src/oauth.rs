//! Desktop OAuth. The native host opens the URL in the default system browser.
//! A session owns one random IPv4 loopback port, PKCE verifier and CSRF state.
use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::TryRngCore;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};
use url::Url;
use zeroize::Zeroizing;

const MAIL_SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
const SCOPE: &str = "openid email https://www.googleapis.com/auth/gmail.modify";
const TTL: Duration = Duration::from_secs(180);
#[derive(Default)]
pub(super) struct Sessions(Mutex<BTreeMap<String, Attempt>>);
struct Attempt {
    client: String,
    state: String,
    verifier: Zeroizing<String>,
    redirect: String,
    listener: TcpListener,
    started: Instant,
}
impl Attempt {
    fn check_active(&self, cancel: &Cancel) -> Result<()> {
        check(cancel)?;
        if self.started.elapsed() >= TTL {
            return Err(Error::SignInTimeout);
        }
        Ok(())
    }
}
fn nonce() -> Result<String> {
    let mut bytes = [0; 32];
    rand::rngs::OsRng
        .try_fill_bytes(&mut bytes)
        .map_err(|_| Error::Internal)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn check_client(id: &str) -> Result<()> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        return Err(Error::Unavailable);
    }
    if id.len() > 256 {
        return Err(Error::Invalid);
    }
    let (project, client) = id
        .strip_suffix(".apps.googleusercontent.com")
        .and_then(|prefix| prefix.split_once('-'))
        .ok_or(Error::Invalid)?;
    if project.is_empty()
        || !project.bytes().all(|b| b.is_ascii_digit())
        || client.is_empty()
        || !client
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
impl Sessions {
    pub fn start(&self, client: &str, hint: Option<&str>) -> Result<Value> {
        check_client(client)?;
        if hint.is_some_and(|v| {
            v.len() > 320
                || !v.contains('@')
                || v.chars().any(|c| c.is_whitespace() || c.is_control())
        }) {
            return Err(Error::Invalid);
        }
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| Error::Unavailable)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| Error::Unavailable)?;
        let redirect = format!(
            "http://{}/",
            listener.local_addr().map_err(|_| Error::Unavailable)?
        );
        let verifier = Zeroizing::new(nonce()?);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = nonce()?;
        let session = nonce()?;
        let mut url = Url::parse("https://accounts.google.com/o/oauth2/v2/auth")
            .map_err(|_| Error::Internal)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", client),
            ("response_type", "code"),
            ("redirect_uri", &redirect),
            ("scope", SCOPE),
            ("access_type", "offline"),
            (
                "prompt",
                if hint.is_some() {
                    "consent"
                } else {
                    "select_account consent"
                },
            ),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
        if let Some(email) = hint {
            url.query_pairs_mut().append_pair("login_hint", email);
        }
        let mut pending = self.0.lock().map_err(|_| Error::Internal)?;
        pending.retain(|_, p| p.started.elapsed() < TTL);
        if pending.len() >= 4 {
            return Err(Error::RateLimited);
        }
        pending.insert(
            session.clone(),
            Attempt {
                client: client.into(),
                state,
                verifier,
                redirect,
                listener,
                started: Instant::now(),
            },
        );
        Ok(json!({"url":url.as_str(),"session":session}))
    }
    pub fn cancel(&self, id: &str) -> Result<Value> {
        self.0.lock().map_err(|_| Error::Internal)?.remove(id);
        Ok(Value::Null)
    }

    pub fn finish(&self, id: &str, cancel: &Cancel) -> Result<Value> {
        let p = self
            .0
            .lock()
            .map_err(|_| Error::Internal)?
            .remove(id)
            .ok_or(Error::Invalid)?;
        let code = Zeroizing::new(Self::listen(&p, cancel)?);
        check(cancel)?;
        exchange(
            &[
                ("client_id", &p.client),
                ("code", &code),
                ("redirect_uri", &p.redirect),
                ("code_verifier", &p.verifier),
                ("grant_type", "authorization_code"),
            ],
            None,
        )
    }

    fn listen(p: &Attempt, cancel: &Cancel) -> Result<String> {
        loop {
            p.check_active(cancel)?;
            let (mut conn, addr) = match p.listener.accept() {
                Ok(c) => c,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(35));
                    continue;
                }
                Err(_) => return Err(Error::Unavailable),
            };
            if !addr.ip().is_loopback() {
                continue;
            }
            // Accepted sockets inherit O_NONBLOCK on Darwin. A browser
            // may connect before the first byte of a callback is ready.
            conn.set_nonblocking(false)
                .map_err(|_| Error::Unavailable)?;
            conn.set_read_timeout(Some(Duration::from_millis(500)))
                .map_err(|_| Error::Unavailable)?;
            conn.set_write_timeout(Some(Duration::from_millis(500)))
                .map_err(|_| Error::Unavailable)?;
            let mut bytes = Zeroizing::new(vec![0u8; 65_536]);
            let mut n = 0;
            let start = Instant::now();
            while n < bytes.len() && start.elapsed() < Duration::from_secs(2) {
                p.check_active(cancel)?;
                let previous = n;
                match conn.read(&mut bytes[n..]) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => n += size,
                }
                if bytes[previous.saturating_sub(3)..n]
                    .windows(4)
                    .any(|w| w == b"\r\n\r\n")
                {
                    break;
                }
            }
            p.check_active(cancel)?;
            let code = std::str::from_utf8(&bytes[..n])
                .map_err(|_| Error::Invalid)
                .and_then(|s| callback(s, &p.redirect, &p.state));
            let response = if code.is_ok() {
                "200 OK\r\nCache-Control: no-store\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nReturn to Spoke to finish connecting."
            } else {
                "400 Bad Request\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nSign-in was not completed."
            };
            let _ = write!(conn, "HTTP/1.1 {}", response.replace("Cache-Control:", "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nCache-Control:"));
            if code == Err(Error::Invalid) {
                continue;
            }
            return code;
        }
    }
}
fn callback(raw: &str, redirect: &str, state: &str) -> Result<String> {
    let (headers, _) = raw.split_once("\r\n\r\n").ok_or(Error::Invalid)?;
    let mut lines = headers.split("\r\n");
    let target = lines
        .next()
        .and_then(|v| v.strip_prefix("GET /?"))
        .and_then(|s| s.strip_suffix(" HTTP/1.1"))
        .ok_or(Error::Invalid)?;
    let host = redirect
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix('/'))
        .ok_or(Error::Invalid)?;
    let hosts = lines
        .filter_map(|s| s.split_once(':'))
        .filter(|(s, _)| s.eq_ignore_ascii_case("host"))
        .map(|(_, s)| s.trim())
        .collect::<Vec<_>>();
    if hosts != [host] || target.contains('#') {
        return Err(Error::Invalid);
    }
    let mut fields = BTreeMap::new();
    for (k, v) in url::form_urlencoded::parse(target.as_bytes()) {
        if fields.insert(k, v).is_some() {
            return Err(Error::Invalid);
        }
    }
    if fields.get("state").map(|s| s.as_ref()) != Some(state) {
        return Err(Error::Invalid);
    }
    if fields
        .get("iss")
        .is_some_and(|v| v != "https://accounts.google.com")
    {
        return Err(Error::Invalid);
    }
    if fields.contains_key("error") && fields.contains_key("code") {
        return Err(Error::Invalid);
    }
    if fields.contains_key("error") {
        return Err(Error::Denied);
    }
    let code = fields
        .get("code")
        .filter(|v| !v.is_empty())
        .ok_or(Error::Invalid)?;
    Ok(code.to_string())
}
pub fn refresh(client: &str, refresh: String) -> Result<Value> {
    check_client(client)?;
    let token = Zeroizing::new(refresh);
    if token.is_empty() {
        return Err(Error::Unauthorized);
    }
    exchange(
        &[
            ("client_id", client),
            ("refresh_token", &token),
            ("grant_type", "refresh_token"),
        ],
        Some(&token),
    )
}
fn exchange(fields: &[(&str, &str)], previous: Option<&str>) -> Result<Value> {
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| Error::Unavailable)?;
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(fields)
        .send()
        .map_err(|_| Error::Offline)?;
    let status = response.status().as_u16();
    let mut data = Zeroizing::new(Vec::new());
    response
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|_| Error::Offline)?;
    if data.len() > 65536 {
        return Err(Error::Invalid);
    }
    parse_token(status, &data, previous)
}

fn parse_token(status: u16, data: &[u8], previous: Option<&str>) -> Result<Value> {
    match status {
        429 => return Err(Error::RateLimited),
        408 | 500..=599 => return Err(Error::Offline),
        200 => {}
        _ => {
            let problem = serde_json::from_slice::<Value>(data).unwrap_or(Value::Null);
            return Err(match problem["error"].as_str() {
                Some("invalid_client" | "unauthorized_client") => Error::GoogleClient,
                Some("invalid_request") => match problem["error_description"].as_str() {
                    Some("client_secret is missing" | "client_secret is missing.") => {
                        Error::GoogleClient
                    }
                    _ => Error::GoogleRequest,
                },
                Some("invalid_grant") => Error::Unauthorized,
                Some("access_denied" | "insufficient_scope") => Error::Denied,
                Some("temporarily_unavailable" | "server_error") => Error::Offline,
                _ => Error::Unavailable,
            });
        }
    }
    let v: Value = serde_json::from_slice(data)?;
    if !v["token_type"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        || !v["scope"]
            .as_str()
            .is_some_and(|s| s.split_whitespace().any(|v| v == MAIL_SCOPE))
    {
        return Err(Error::Denied);
    }
    let access = v["access_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unauthorized)?;
    let refresh = v["refresh_token"]
        .as_str()
        .or(previous)
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unauthorized)?;
    let ttl = v["expires_in"]
        .as_i64()
        .filter(|ttl| *ttl > 0 && *ttl <= 86400)
        .ok_or(Error::Unauthorized)?;
    Ok(json!({"accessToken":access,"refreshToken":refresh,"expiresAt":now()+ttl}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_client_ids_require_a_numeric_project_and_ascii_client() {
        let suffix = ".apps.googleusercontent.com";
        for prefix in ["0-_", "1--", "0123-aZ_09-b"] {
            assert_eq!(check_client(&format!("{prefix}{suffix}")), Ok(()));
        }
        for prefix in ["", "1", "-a", "1-", "1x-a", "1-a.b", "1-a b", "1-é", "１-a"] {
            assert_eq!(
                check_client(&format!("{prefix}{suffix}")),
                Err(Error::Invalid)
            );
        }
        let longest = format!("1-{}{suffix}", "a".repeat(256 - 2 - suffix.len()));
        assert_eq!(check_client(&longest), Ok(()));
        assert_eq!(check_client(&format!("1{longest}")), Err(Error::Invalid));
        assert_eq!(
            check_client("1-a.apps.googleusercontent.com.test"),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn reject_swapped_origin_issuer_state_and_duplicates() {
        let redirect = "http://127.0.0.1:41839/";
        let valid = "GET /?state=bound&code=ab%2Fcd HTTP/1.1\r\nHost: 127.0.0.1:41839\r\n\r\n";
        assert_eq!(callback(valid, redirect, "bound").unwrap(), "ab/cd");
        for bad in [
            "state=wrong",
            "state=bound&state=bound",
            "iss=https://example.org&state=bound",
            "state=bound&code=x",
        ] {
            assert!(callback(&valid.replace("state=bound", bad), redirect, "bound").is_err());
        }
        assert!(callback(&valid.replace("41839", "8888"), redirect, "bound").is_err());
        assert_eq!(
            callback(
                &valid.replace("code=ab%2Fcd", "error=access_denied"),
                redirect,
                "bound"
            ),
            Err(Error::Denied)
        );
    }
    #[test]
    fn pkce_and_cancellation_are_per_attempt() {
        let s = Sessions::default();
        let a = s
            .start("123-test.apps.googleusercontent.com", None)
            .unwrap();
        let url = Url::parse(a["url"].as_str().unwrap()).unwrap();
        let fields = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(fields["code_challenge_method"], "S256");
        assert_eq!(fields["scope"], SCOPE);
        let scope: Vec<&str> = fields["scope"].split_ascii_whitespace().collect();
        assert_eq!(scope, ["openid", "email", MAIL_SCOPE]);
        assert!(!fields.contains_key("code_verifier"));
        assert!(!fields.contains_key("client_secret"));
        let id = a["session"].as_str().unwrap();
        assert_eq!(s.finish(id, &Arc::new(true.into())), Err(Error::Cancelled));
        assert_eq!(s.finish(id, &Arc::new(false.into())), Err(Error::Invalid));
    }

    #[test]
    fn expired_attempts_report_timeout_unless_explicitly_cancelled() {
        let sessions = Sessions::default();
        for (cancel, expected) in [(false, "signInTimeout"), (true, "cancelled")] {
            let session = sessions
                .start("123-test.apps.googleusercontent.com", None)
                .unwrap();
            let id = session["session"].as_str().unwrap();
            sessions.0.lock().unwrap().get_mut(id).unwrap().started = Instant::now() - TTL;
            let error = sessions.finish(id, &Arc::new(cancel.into())).unwrap_err();
            assert_eq!(error.to_string(), expected);
            assert!(sessions.0.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn a_cancelled_browser_drops_the_port_and_only_its_own_hint() {
        let sessions = Sessions::default();
        let client = "123-test.apps.googleusercontent.com";
        let a = sessions.start(client, Some("a+b@example.test")).unwrap();
        let url = Url::parse(a["url"].as_str().unwrap()).unwrap();
        let parts = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(parts["login_hint"], "a+b@example.test");
        assert_eq!(parts["prompt"], "consent");
        let b = sessions.start(client, None).unwrap();
        assert!(!b["url"].as_str().unwrap().contains("login_hint"));
        let port = parts["redirect_uri"]
            .trim_start_matches("http://")
            .trim_end_matches('/');
        let id = a["session"].as_str().unwrap();
        assert!(TcpListener::bind(port).is_err());
        sessions.cancel(id).unwrap();
        sessions.cancel(id).unwrap();
        assert!(TcpListener::bind(port).is_ok());
        assert_eq!(sessions.0.lock().unwrap().len(), 1);
        assert_eq!(
            sessions.start(client, Some("a@b.test\n")),
            Err(Error::Invalid)
        );
    }

    #[test]
    fn a_delayed_loopback_request_can_follow_an_abandoned_connection() {
        let sessions = Sessions::default();
        let a = sessions
            .start("123-test.apps.googleusercontent.com", None)
            .unwrap();
        let attempt = sessions
            .0
            .lock()
            .unwrap()
            .remove(a["session"].as_str().unwrap())
            .unwrap();
        let port = attempt.listener.local_addr().unwrap();
        let state = attempt.state.clone();
        let caller = std::thread::spawn(move || {
            let idle = std::net::TcpStream::connect(port).unwrap();
            let mut browser = std::net::TcpStream::connect(port).unwrap();
            browser
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            std::thread::sleep(Duration::from_millis(150));
            drop(idle);
            std::thread::sleep(Duration::from_millis(150));
            write!(browser, "GET /?code=synthetic&state={state} HTTP/1.1\r\n").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            write!(browser, "Host: {port}\r\n\r\n").unwrap();
            let mut reply = String::new();
            browser.read_to_string(&mut reply).unwrap();
            assert!(reply.starts_with("HTTP/1.1 200"));
            assert!(!reply.contains(&state) && !reply.contains("synthetic"));
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let expected = cancel.clone();
        let (stop, end) = std::sync::mpsc::channel();
        let deadline = std::thread::spawn(move || {
            if end.recv_timeout(Duration::from_secs(8)).is_err() {
                expected.store(true, std::sync::atomic::Ordering::Release);
            }
        });
        let result = Sessions::listen(&attempt, &cancel);
        let _ = stop.send(());
        deadline.join().unwrap();
        caller.join().unwrap();
        assert_eq!(result.unwrap().as_str(), "synthetic");
    }

    #[test]
    fn both_grants_return_only_stable_error_codes_and_prioritize_http_failures() {
        for (status, text, expected) in [
            (400, "invalid_grant", "unauthorized"),
            (401, "invalid_client", "googleClient"),
            (400, "unauthorized_client", "googleClient"),
            (400, "invalid_request", "googleRequest"),
            (503, "invalid_grant", "offline"),
            (500, "invalid_client", "offline"),
            (408, "unauthorized_client", "offline"),
            (429, "invalid_request", "rateLimited"),
            (403, "access_denied", "denied"),
            (403, "insufficient_scope", "denied"),
            (400, "temporarily_unavailable", "offline"),
            (400, "server_error", "offline"),
            (400, "private-provider-detail", "unavailable"),
        ] {
            let data = serde_json::to_vec(&json!({
                "error": text,
                "error_description": "synthetic private description",
                "access_token": "synthetic private token"
            }))
            .unwrap();
            for previous in [None, Some("previous")] {
                let error = parse_token(status, &data, previous).unwrap_err();
                assert_eq!(error.to_string(), expected);
            }
        }
    }

    #[test]
    fn both_grants_recognize_only_exact_missing_client_secret_descriptions() {
        for (description, expected) in [
            ("client_secret is missing", "googleClient"),
            ("client_secret is missing.", "googleClient"),
            ("client_id is missing.", "googleRequest"),
            ("client_secret is missing..", "googleRequest"),
            ("client_secret is missing ", "googleRequest"),
            ("client_secret is missing.\nprivate detail", "googleRequest"),
            ("private detail: client_secret is missing", "googleRequest"),
        ] {
            let data = serde_json::to_vec(&json!({
                "error": "invalid_request",
                "error_description": description,
            }))
            .unwrap();
            for previous in [None, Some("previous")] {
                let error = parse_token(400, &data, previous).unwrap_err();
                assert_eq!(error.to_string(), expected);
            }
        }
    }

    #[test]
    fn both_grants_require_mail_scope_and_only_refresh_can_reuse_a_token() {
        let response = |scopes| {
            serde_json::to_vec(&json!({"token_type":"Bearer","scope":scopes,
            "access_token":"synthetic","expires_in":3600}))
            .unwrap()
        };
        for previous in [None, Some("previous")] {
            assert_eq!(
                parse_token(200, &response("openid"), previous),
                Err(Error::Denied)
            );
        }
        assert_eq!(
            parse_token(200, &response(SCOPE), None),
            Err(Error::Unauthorized)
        );
        assert_eq!(
            parse_token(200, &response(SCOPE), Some("previous")).unwrap()["refreshToken"],
            "previous"
        );
    }
}
