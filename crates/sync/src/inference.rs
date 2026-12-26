//! One explicit request per call. The caller owns approval, vault access and scheduling
//! on a blocking worker. Bind credentials to the provider and canonical base returned
//! by `validated` or `validated_for_discovery` before loading a key. Both operations
//! validate again, send only to that base and never follow redirects or retry.
//!
//! Compatible endpoints take an API prefix, e.g. `https://example.org/api/v1`.
//! A bare origin defaults to `/v1`. Loopback identifies the immediate peer only.
//! A local daemon or compatible server can still forward requests elsewhere.
//! No conversation IDs, tools, cache directives or user metadata are sent. OpenAI
//! Chat Completions requests explicitly disable storage. This does not control
//! provider logging or retention. Discovery uses a single bounded models request.
//!
//! Cancellation is cooperative. A blocking connect, send or read can run until its
//! timeout. Cancelling discards the result and cannot undo an already sent request.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::blocking::Client;
use reqwest::header::{
    AUTHORIZATION, CONTENT_RANGE, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

mod endpoint;
mod json;
mod protocol;
#[cfg(test)]
mod tests;

const MAX_INPUT: usize = 256 * 1024;
const MAX_RESPONSE: usize = 2 * 1024 * 1024;
const CALL_TIMEOUT: Duration = Duration::from_secs(90);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Openai,
    Anthropic,
    Gemini,
    Mistral,
    Xai,
    Deepseek,
    Ollama,
    LmStudio,
    OpenaiCompatible,
    AnthropicCompatible,
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Endpoint {
    pub provider: Provider,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
}

// An unvalidated endpoint may contain userinfo or other secrets.
impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Never retain request URLs, keys, error bodies or diagnostics from the network stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Invalid inference settings or request")]
    Invalid,
    #[error("Missing or invalid API key")]
    Unauthorized,
    #[error("Inference request denied")]
    Denied,
    #[error("Inference rate limit reached")]
    RateLimited,
    #[error("Could not reach inference endpoint")]
    Offline,
    #[error("Inference endpoint unavailable or response incomplete")]
    Unavailable,
    #[error("Inference cancelled")]
    Cancelled,
}

fn check(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

impl Endpoint {
    /// Send a single non-streaming, text-only turn and return complete assistant text.
    pub fn call(
        &self,
        api_key: Zeroizing<String>,
        system: &str,
        user: &str,
        cancel: &AtomicBool,
    ) -> Result<String> {
        check(cancel)?;
        if system.len().saturating_add(user.len()) > MAX_INPUT || user.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let endpoint = self.clone().validated()?;
        let body = endpoint.payload(system, user);
        let text = endpoint
            .request(api_key, Some(body), cancel)
            .and_then(|response| endpoint.provider.text(&response));
        check(cancel)?;
        text
    }

    /// Explicit discovery only. A selected model is optional. No prompt is sent.
    pub fn models(&self, api_key: Zeroizing<String>, cancel: &AtomicBool) -> Result<Vec<String>> {
        check(cancel)?;
        let endpoint = self.clone().validated_for_discovery()?;
        let models = endpoint
            .request(api_key, None, cancel)
            .and_then(|response| endpoint.model_ids(&response));
        check(cancel)?;
        models
    }

    fn request(
        &self,
        api_key: Zeroizing<String>,
        payload: Option<Value>,
        cancel: &AtomicBool,
    ) -> Result<Value> {
        let anthropic = self.provider.anthropic();
        let auth = self.auth_header(api_key)?;
        let timeout = if payload.is_some() {
            CALL_TIMEOUT
        } else {
            DISCOVERY_TIMEOUT
        };
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(8))
            .timeout(timeout)
            .build()
            .map_err(|_| Error::Unavailable)?;
        let mut request = if let Some(body) = payload {
            let method = if anthropic {
                "messages"
            } else {
                "chat/completions"
            };
            client
                .post(format!("{}/{method}", self.base_url))
                .header("content-type", "application/json")
                .body(serde_json::to_vec(&body).map_err(|_| Error::Invalid)?)
        } else {
            let suffix = if anthropic {
                "models?limit=1000"
            } else {
                "models"
            };
            client.get(format!("{}/{suffix}", self.base_url))
        };
        if anthropic {
            request = request.header("anthropic-version", "2023-06-01");
        }
        if let Some((name, header)) = auth {
            request = request.header(name, header);
        }
        check(cancel)?;
        let deadline = Instant::now() + timeout;
        let sent = request.header("accept", "application/json").send();
        check(cancel)?;
        let response = sent.map_err(|error| {
            if error.is_connect() || error.is_timeout() {
                Error::Offline
            } else {
                Error::Unavailable
            }
        })?;
        match response.status().as_u16() {
            200 => (),
            400 | 404 | 413 | 422 => return Err(Error::Invalid),
            401 => return Err(Error::Unauthorized),
            300..=399 | 403 | 451 => return Err(Error::Denied),
            429 => return Err(Error::RateLimited),
            _ => return Err(Error::Unavailable),
        }
        check_headers(response.headers())?;
        let length = response.content_length();
        read_response(response, length, deadline, cancel)
    }

    fn auth_header(&self, api_key: Zeroizing<String>) -> Result<Option<(HeaderName, HeaderValue)>> {
        if api_key.is_empty() {
            return if self.local() {
                Ok(None)
            } else {
                Err(Error::Unauthorized)
            };
        }
        if api_key.len() > 4096 || !api_key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Unauthorized);
        }
        let (name, secret) = if self.provider.anthropic() {
            (HeaderName::from_static("x-api-key"), api_key)
        } else {
            (
                AUTHORIZATION,
                Zeroizing::new(format!("Bearer {}", api_key.as_str())),
            )
        };
        let mut header =
            HeaderValue::from_bytes(secret.as_bytes()).map_err(|_| Error::Unauthorized)?;
        header.set_sensitive(true);
        Ok(Some((name, header)))
    }
}

// A dropped event stream or a byte range can contain one valid JSON object.
// Some compatible servers omit Content-Type, but an explicit type must be JSON.
fn check_headers(headers: &HeaderMap) -> Result<()> {
    if headers.contains_key(CONTENT_RANGE) {
        return Err(Error::Unavailable);
    }
    let values = headers.get_all(CONTENT_TYPE);
    let mut types = values.iter();
    if let Some(header) = types.next() {
        let raw = header.to_str().map_err(|_| Error::Unavailable)?;
        let mime = raw.split(';').next().unwrap_or_default().trim();
        if types.next().is_some() || !mime.eq_ignore_ascii_case("application/json") {
            return Err(Error::Unavailable);
        }
    }
    Ok(())
}

fn check_read(deadline: Instant, cancel: &AtomicBool) -> Result<()> {
    check(cancel)?;
    if Instant::now() >= deadline {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn read_response(
    mut reader: impl std::io::Read,
    length: Option<u64>,
    deadline: Instant,
    cancel: &AtomicBool,
) -> Result<Value> {
    check_read(deadline, cancel)?;
    if length.is_some_and(|n| n > MAX_RESPONSE as u64) {
        return Err(Error::Unavailable);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    let mut buf = Zeroizing::new([0; 8192]);
    loop {
        check_read(deadline, cancel)?;
        let read = reader.read(&mut buf[..]);
        check_read(deadline, cancel)?;
        let n = read.map_err(|_| Error::Unavailable)?;
        if bytes.len() + n > MAX_RESPONSE {
            return Err(Error::Unavailable);
        }
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    if length.is_some_and(|n| n != bytes.len() as u64) {
        return Err(Error::Unavailable);
    }
    let result = json::parse(&bytes).map_err(|_| Error::Unavailable);
    check_read(deadline, cancel)?;
    result
}
