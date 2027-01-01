//! Blocking client for the optional image-load service. Construction and image
//! URL generation are offline. The caller owns consent, scheduling and retries.

use crate::{Error, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{TryRngCore, rngs::OsRng};
use reqwest::{
    Method, StatusCode,
    blocking::{Client, Request},
    header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, HeaderValue},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    time::{Duration, Instant},
};
use url::{Position, Url};
use zeroize::Zeroizing;

mod destination;
#[cfg(test)]
mod tests;

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_STATUS: u64 = 1024;

/// One per outgoing message. Never include the bearer secret in mail or logs.
pub struct Capability {
    secret: Zeroizing<String>,
    public_id: String,
}

impl Capability {
    pub fn new() -> Result<Self> {
        let mut raw = Zeroizing::new([0; 32]);
        OsRng.try_fill_bytes(&mut *raw).map_err(|_| Error::Server)?;
        Ok(Self::from_bytes(&raw))
    }

    pub fn parse(secret: &str) -> Result<Self> {
        let mut raw = Zeroizing::new([0; 32]);
        if secret.len() != 43 || URL_SAFE_NO_PAD.decode_slice(secret, &mut *raw) != Ok(32) {
            return Err(Error::Invalid);
        }
        Ok(Self::from_bytes(&raw))
    }

    fn from_bytes(raw: &[u8; 32]) -> Self {
        Self {
            secret: Zeroizing::new(URL_SAFE_NO_PAD.encode(raw)),
            public_id: URL_SAFE_NO_PAD.encode(Sha256::digest(raw)),
        }
    }

    /// Only for persistence in the encrypted database.
    pub fn expose(&self) -> &str {
        &self.secret
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "LoadResponse")]
pub struct Load {
    pub first_load_at: Option<i64>,
    pub last_load_at: Option<i64>,
    pub last_load_source: Option<spoke_model::LoadSource>,
    pub expires_at: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LoadResponse {
    // The key is required even when the value is null.
    #[serde(deserialize_with = "Option::deserialize")]
    first_load_at: Option<i64>,
    // Distinguish a legacy response without this key from an explicit null.
    #[serde(default, deserialize_with = "deserialize_last_load_at")]
    last_load_at: Option<Option<i64>>,
    last_load_source: Option<spoke_model::LoadSource>,
    expires_at: i64,
}

fn deserialize_last_load_at<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<i64>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<i64>::deserialize(deserializer).map(Some)
}

impl TryFrom<LoadResponse> for Load {
    type Error = &'static str;

    fn try_from(response: LoadResponse) -> std::result::Result<Self, Self::Error> {
        if response.last_load_source.is_some() && response.last_load_at.flatten().is_none() {
            return Err("source without a last load");
        }
        let load = Self {
            last_load_source: response.last_load_source,
            first_load_at: response.first_load_at,
            last_load_at: response.last_load_at.unwrap_or(response.first_load_at),
            expires_at: response.expires_at,
        };
        if load.expires_at <= 0 {
            return Err("invalid load expiry");
        }
        match (load.first_load_at, load.last_load_at) {
            (None, None) => Ok(load),
            (Some(first), Some(last)) if first >= 0 && last >= first && last < load.expires_at => {
                Ok(load)
            }
            _ => Err("invalid load timestamps"),
        }
    }
}

pub struct Opens {
    events: Url,
}

impl Opens {
    pub fn new(origin: &str) -> Result<Self> {
        let mut events = destination::origin(origin)?;
        events.set_path("/v1/events");
        Ok(Self { events })
    }

    pub fn origin(&self) -> &str {
        &self.events[..Position::BeforePath]
    }

    pub fn image_url(&self, token: &Capability) -> String {
        format!("{}/v1/p/{}.gif", self.origin(), token.public_id)
    }

    pub fn register(&self, token: &Capability) -> Result<()> {
        self.send(Method::PUT, token).map(|_| ())
    }

    pub fn status(&self, token: &Capability) -> Result<Option<Load>> {
        self.send(Method::GET, token)
    }

    pub fn status_before(&self, token: &Capability, deadline: Instant) -> Result<Option<Load>> {
        self.send_before(Method::GET, token, deadline.min(Instant::now() + TIMEOUT))
    }

    pub fn revoke(&self, token: &Capability) -> Result<()> {
        self.send(Method::DELETE, token).map(|_| ())
    }

    fn request(&self, method: Method, token: &Capability) -> Result<Request> {
        let accept = if method == Method::GET {
            "application/vnd.spoke.opens+json"
        } else {
            "application/json"
        };
        let mut request = Request::new(method, self.events.clone());
        let bearer = Zeroizing::new(format!("Bearer {}", token.secret.as_str()));
        let mut auth = HeaderValue::from_bytes(bearer.as_bytes()).map_err(|_| Error::Invalid)?;
        auth.set_sensitive(true);
        // Older services require the exact V1 media type for repeat loads.
        // They can ignore the new request header and still return both times.
        if request.method() == Method::GET {
            request
                .headers_mut()
                .insert("spoke-opens-version", HeaderValue::from_static("2"));
        }
        let headers = request.headers_mut();
        headers.insert(AUTHORIZATION, auth);
        headers.insert(ACCEPT, HeaderValue::from_static(accept));
        headers.insert(
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache, no-store"),
        );
        Ok(request)
    }

    fn send(&self, method: Method, token: &Capability) -> Result<Option<Load>> {
        self.send_before(method, token, Instant::now() + TIMEOUT)
    }

    fn send_before(
        &self,
        method: Method,
        token: &Capability,
        deadline: Instant,
    ) -> Result<Option<Load>> {
        if deadline <= Instant::now() {
            return Err(Error::Offline);
        }
        let host = self.events.domain().ok_or(Error::Invalid)?;
        let addresses = destination::resolve(host, deadline)?;
        // Pin this request to the checked answers while retaining the original
        // hostname for certificate verification, SNI and Host.
        let client = Client::builder()
            .resolve_to_addrs(host, &addresses)
            .https_only(true)
            .http1_only()
            .no_proxy()
            .referer(false)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .build()
            .map_err(|_| Error::Offline)?;
        let mut request = self.request(method.clone(), token)?;
        // The request timeout also applies to the async response body, so
        // successive small reads cannot restart the budget.
        *request.timeout_mut() = Some(
            deadline
                .checked_duration_since(Instant::now())
                .ok_or(Error::Offline)?,
        );
        let response = client.execute(request).map_err(|_| Error::Offline)?;
        interpret(method, response.status(), response)
    }
}

fn interpret(method: Method, status: StatusCode, body: impl Read) -> Result<Option<Load>> {
    match (method, status.as_u16()) {
        (Method::PUT | Method::DELETE, 204) | (Method::GET, 404) => Ok(None),
        (Method::GET, 200) => {
            let mut bytes = Zeroizing::new(Vec::new());
            body.take(MAX_STATUS + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::Offline)?;
            if bytes.len() as u64 > MAX_STATUS {
                return Err(Error::TooLarge);
            }
            let load: Load = serde_json::from_slice(&bytes).map_err(|_| Error::Protocol)?;
            Ok(Some(load))
        }
        (_, 401) => Err(Error::Unauthorized),
        (_, 300..=399 | 403) => Err(Error::Forbidden),
        (_, 429) => Err(Error::RateLimited { retry_after: 60 }),
        (_, 500..=599) => Err(Error::Server),
        _ => Err(Error::Protocol),
    }
}
