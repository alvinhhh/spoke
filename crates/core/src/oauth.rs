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

const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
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
    if !id.ends_with(".apps.googleusercontent.com")
        || id.len() > 256
        || !id.as_bytes().first().is_some_and(u8::is_ascii_digit)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return Err(Error::Invalid);
    }
    Ok(())
}
impl Sessions {
    pub fn start(&self, client: &str) -> Result<Value> {
        check_client(client)?;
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
            ("prompt", "select_account consent"),
            ("state", &state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ]);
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
    pub fn finish(&self, id: &str, cancel: &Cancel) -> Result<Value> {
        let p = self
            .0
            .lock()
            .map_err(|_| Error::Internal)?
            .remove(id)
            .ok_or(Error::Invalid)?;
        loop {
            check(cancel)?;
            if p.started.elapsed() >= TTL {
                return Err(Error::Cancelled);
            }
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
            conn.set_read_timeout(Some(Duration::from_millis(500)))
                .map_err(|_| Error::Unavailable)?;
            conn.set_write_timeout(Some(Duration::from_millis(500)))
                .map_err(|_| Error::Unavailable)?;
            let mut bytes = Zeroizing::new([0u8; 12288]);
            let mut n = 0;
            let start = Instant::now();
            while n < bytes.len() && start.elapsed() < Duration::from_secs(2) {
                match conn.read(&mut bytes[n..]) {
                    Ok(0) | Err(_) => break,
                    Ok(size) => n += size,
                }
                if bytes[..n].windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let code = std::str::from_utf8(&bytes[..n])
                .map_err(|_| Error::Invalid)
                .and_then(|s| callback(s, &p.redirect, &p.state));
            let response = if code.is_ok() {
                "200 OK\r\nCache-Control: no-store\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nReturn to Spoke to finish connecting."
            } else {
                "400 Bad Request\r\nCache-Control: no-store\r\nConnection: close\r\n\r\nSign-in was not completed."
            };
            let _ = write!(conn, "HTTP/1.1 {response}");
            if code == Err(Error::Invalid) {
                continue;
            }
            let code = Zeroizing::new(code?);
            check(cancel)?;
            return exchange(
                &[
                    ("client_id", &p.client),
                    ("code", &code),
                    ("redirect_uri", &p.redirect),
                    ("code_verifier", &p.verifier),
                    ("grant_type", "authorization_code"),
                ],
                None,
            );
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
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|_| Error::Unavailable)?;
    let response = client
        .post("https://oauth2.googleapis.com/token")
        .form(fields)
        .send()
        .map_err(|_| Error::Offline)?;
    if !response.status().is_success() {
        return Err(Error::Unauthorized);
    }
    let mut data = Zeroizing::new(Vec::new());
    response
        .take(65537)
        .read_to_end(&mut data)
        .map_err(|_| Error::Offline)?;
    if data.len() > 65536 {
        return Err(Error::Invalid);
    }
    let v: Value = serde_json::from_slice(&data)?;
    if !v["token_type"]
        .as_str()
        .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        || !v["scope"]
            .as_str()
            .is_some_and(|s| s.split_whitespace().any(|v| v == SCOPE))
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
        let a = s.start("123-test.apps.googleusercontent.com").unwrap();
        let url = Url::parse(a["url"].as_str().unwrap()).unwrap();
        let fields = url.query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(fields["code_challenge_method"], "S256");
        assert_eq!(fields["scope"], SCOPE);
        assert!(!fields.contains_key("code_verifier"));
        let id = a["session"].as_str().unwrap();
        assert_eq!(s.finish(id, &Arc::new(true.into())), Err(Error::Cancelled));
        assert_eq!(s.finish(id, &Arc::new(false.into())), Err(Error::Invalid));
    }
}
