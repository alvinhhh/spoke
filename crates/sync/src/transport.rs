//! Synchronous wire boundary. Neither responses nor requests are printable.
use crate::{Error, Result};
use reqwest::{
    blocking,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue, IF_MATCH, RETRY_AFTER},
    redirect, retry,
};
use serde_json::Value;
use spoke_model::Provider;
use std::{
    fmt,
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime},
};
use url::Url;
use zeroize::Zeroizing;

pub use reqwest::Method;
pub(crate) const GMAIL: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
pub(crate) const GOOGLE_USERINFO: &str = "https://openidconnect.googleapis.com/v1/userinfo";
pub(crate) const GRAPH: &str = "https://graph.microsoft.com/v1.0/me";
const MAX_RESPONSE: usize = 56 * 1024 * 1024;
const MIN_WINDOW: Duration = Duration::from_millis(150);
const HEADER_RESERVE: Duration = Duration::from_secs(2);

pub(crate) fn origin(p: Provider) -> Result<&'static str> {
    match p {
        Provider::Gmail => Ok(GMAIL),
        Provider::Graph => Ok(GRAPH),
        Provider::Imap | Provider::Pop3 => Err(Error::Unsupported),
    }
}

pub struct Request {
    pub(crate) method: Method,
    pub(crate) url: Url,
    pub(crate) content_type: Option<&'static str>,
    pub(crate) body: Vec<u8>,
    pub(crate) if_match: Option<String>,
    pub(crate) prefer: Option<String>,
    pub(super) content_deadline: Option<Instant>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

pub(super) fn valid_path_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 2048
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_=$".contains(&b))
}

impl Request {
    pub fn method(&self) -> &Method {
        &self.method
    }
    pub fn url(&self) -> &Url {
        &self.url
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn content_type(&self) -> Option<&'static str> {
        self.content_type
    }
    pub fn if_match(&self) -> Option<&str> {
        self.if_match.as_deref()
    }
    pub fn prefer(&self) -> Option<&str> {
        self.prefer.as_deref()
    }

    pub(crate) fn from_url(method: Method, url: Url) -> Self {
        let prefer = url
            .as_str()
            .starts_with(GRAPH)
            .then(|| r#"IdType="ImmutableId""#.into());
        Self {
            method,
            url,
            content_type: None,
            body: vec![],
            if_match: None,
            prefer,
            content_deadline: None,
        }
    }

    pub(crate) fn endpoint(p: Provider, method: Method, path: &[&str]) -> Result<Self> {
        let mut url = Url::parse(origin(p)?).map_err(|_| Error::Invalid)?;
        for &s in path {
            if !valid_path_segment(s) {
                return Err(Error::Invalid);
            }
            url.path_segments_mut().map_err(|_| Error::Invalid)?.push(s);
        }
        Ok(Self::from_url(method, url))
    }
    pub(crate) fn query(mut self, key: &str, value: &str) -> Self {
        self.url.query_pairs_mut().append_pair(key, value);
        self
    }
    pub(crate) fn page_size(mut self, n: u16) -> Self {
        if let Some(pref) = &mut self.prefer {
            pref.push_str(&format!(", odata.maxpagesize={n}"));
        }
        self
    }
    /// Without this Graph returns even plain text converted to HTML.
    pub(crate) fn text_body(mut self) -> Self {
        if let Some(pref) = &mut self.prefer {
            pref.push_str(r#", outlook.body-content-type="text""#);
        }
        self
    }
    pub(crate) fn json(mut self, body: Value) -> Self {
        self.content_type = Some("application/json");
        self.body = body.to_string().into_bytes();
        self
    }
    pub(crate) fn mime(mut self, encoded: String) -> Self {
        self.content_type = Some("text/plain");
        self.body = encoded.into_bytes();
        self
    }
    pub(crate) fn condition(mut self, etag: &str) -> Result<Self> {
        let value = etag.strip_prefix("W/").unwrap_or(etag);
        let opaque = value
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or(Error::Protocol)?;
        if opaque.is_empty()
            || opaque.len() > 4096
            || !opaque.bytes().all(|b| b.is_ascii_graphic() && b != b'"')
        {
            return Err(Error::Protocol);
        }
        self.if_match = Some(etag.to_owned());
        Ok(self)
    }
}

pub struct Response {
    pub status: u16,
    pub retry_after: Option<u64>,
    pub body: Vec<u8>,
}

pub trait Transport: Send + Sync {
    fn execute(&self, request: Request) -> Result<Response>;
    /// End of the current background wake, if this transport has one.
    fn background_deadline(&self) -> Option<Instant> {
        None
    }
    /// Raw message source only. Returning None requires a separate envelope read.
    fn read_content(&self, request: Request) -> Result<Option<Vec<u8>>> {
        content(self.execute(request))
    }
    /// Only opt in when two independent raw message GETs can safely overlap.
    fn concurrent_reads(&self) -> bool {
        false
    }

    /// Start one lookahead GET. A streaming transport can leave the body on
    /// the connection until the caller has parsed and released the first.
    fn prefetch_content(
        &self,
        request: Request,
    ) -> Result<impl FnOnce() -> Result<Option<Vec<u8>>> + Send>
    where
        Self: Sized,
    {
        let body = self.read_content(request)?;
        Ok(move || Ok(body))
    }

    fn mail_protocol(&self) -> Option<&dyn crate::standard::MailProtocol> {
        None
    }
}

pub(super) struct SearchTransport<'client, 'cancel, T> {
    inner: &'client T,
    cancel: &'cancel AtomicBool,
    content_deadline: std::sync::OnceLock<Instant>,
    stalled: AtomicBool,
}

impl<'client, 'cancel, T: Transport> SearchTransport<'client, 'cancel, T> {
    pub(super) fn new(inner: &'client T, cancel: &'cancel AtomicBool) -> Self {
        Self {
            inner,
            cancel,
            content_deadline: Default::default(),
            stalled: AtomicBool::new(false),
        }
    }

    fn check(&self, request: &Request) -> Result<()> {
        if request.method != Method::GET || !request.body.is_empty() {
            return Err(Error::Unsupported);
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(Error::WindowClosed);
        }
        Ok(())
    }

    // Search can always show an envelope. Keep at least half of the wake
    // for that fallback, even when the shared search budget is longer.
    fn body_deadline(&self, deadline: Instant, now: Instant) -> Instant {
        match self.inner.background_deadline() {
            Some(end) => deadline.min(now + end.saturating_duration_since(now) / 2),
            None => deadline,
        }
    }
}

impl<T: Transport> Transport for SearchTransport<'_, '_, T> {
    fn execute(&self, request: Request) -> Result<Response> {
        self.check(&request)?;
        self.inner.execute(request)
    }

    fn read_content(&self, mut request: Request) -> Result<Option<Vec<u8>>> {
        self.check(&request)?;
        // Listing and resolving custom folders can take several round trips.
        // Start this smaller allowance only when the first body is requested.
        let deadline = *self
            .content_deadline
            .get_or_init(|| Instant::now() + Duration::from_secs(2));
        if self.stalled.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Ok(None);
        }
        request.content_deadline = Some(self.body_deadline(deadline, Instant::now()));
        let result = self.inner.read_content(request);
        if matches!(result, Err(Error::Offline)) {
            self.stalled.store(true, Ordering::Release);
        }
        result
    }
}

pub struct Http {
    provider: Provider,
    inner: blocking::Client,
    bearer: HeaderValue,
    pub(crate) deadline: Option<Instant>,
}

impl Http {
    pub(crate) fn new(provider: Provider, token: String) -> Result<Self> {
        let token = Zeroizing::new(token);
        origin(provider)?;
        if token.is_empty() || token.len() > 65536 || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(Error::Unauthorized);
        }
        let header = Zeroizing::new(format!("Bearer {}", token.as_str()));
        let mut bearer = HeaderValue::from_str(&header).map_err(|_| Error::Unauthorized)?;
        bearer.set_sensitive(true);
        let inner = blocking::Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| Error::Offline)?;
        Ok(Self {
            provider,
            inner,
            bearer,
            deadline: None,
        })
    }
}

fn retry_seconds(s: &str) -> Option<u64> {
    s.parse().ok().or_else(|| {
        Some(
            httpdate::parse_http_date(s)
                .ok()?
                .duration_since(SystemTime::now())
                .unwrap_or_default()
                .as_secs()
                .saturating_add(1),
        )
    })
}

impl Http {
    fn prepare(&self, req: Request) -> Result<blocking::Request> {
        // Enforce the destination again immediately before adding credentials.
        if self.provider == Provider::Gmail && req.url.as_str() == GOOGLE_USERINFO {
            if req.method != Method::GET
                || !req.body.is_empty()
                || req.content_type.is_some()
                || req.prefer.is_some()
                || req.if_match.is_some()
            {
                return Err(Error::Invalid);
            }
            return self
                .inner
                .get(GOOGLE_USERINFO)
                .header(AUTHORIZATION, self.bearer.clone())
                .build()
                .map_err(|_| Error::Invalid);
        }
        let rest = req
            .url
            .as_str()
            .strip_prefix(origin(self.provider)?)
            .ok_or(Error::Invalid)?;
        if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
            || req.url.fragment().is_some()
        {
            return Err(Error::Invalid);
        }
        let mut builder = self
            .inner
            .request(req.method, req.url)
            .header(AUTHORIZATION, self.bearer.clone());
        if let Some(p) = req.prefer {
            builder = builder.header("Prefer", p);
        }
        if let Some(tag) = req.if_match {
            builder = builder.header(IF_MATCH, tag);
        }
        if let Some(kind) = req.content_type {
            builder = builder.header(CONTENT_TYPE, kind).body(req.body);
        }
        builder.build().map_err(|_| Error::Invalid)
    }

    fn timed_request(&self, req: Request) -> Result<blocking::Request> {
        let content_deadline = req.content_deadline;
        let mut request = self.prepare(req)?;
        let now = Instant::now();
        *request.timeout_mut() = request_timeout(
            self.provider,
            &request,
            self.deadline.map(|end| end.saturating_duration_since(now)),
            content_deadline.map(|end| end.saturating_duration_since(now)),
        )?;
        Ok(request)
    }
}

fn request_timeout(
    provider: Provider,
    request: &blocking::Request,
    window: Option<Duration>,
    content: Option<Duration>,
) -> Result<Option<Duration>> {
    // No bytes have been sent yet. The distinction matters for POSTs.
    if window.is_some_and(|left| left < MIN_WINDOW) {
        return Err(Error::WindowClosed);
    }
    let cap = Duration::from_secs(90);
    if let Some(remaining) = content {
        // The caller has already reserved time for any remaining requests.
        // A second proportional cut here can starve a large message forever.
        if remaining.is_zero() {
            return Err(Error::Offline);
        }
        return Ok(Some(remaining.min(window.unwrap_or(cap)).min(cap)));
    }
    let Some(mut left) = window else {
        return Ok(None);
    };
    // Both ordinary and prefetched MIME reads may need a second GET for
    // headers. Attachments also end in /$value, but have no such fallback.
    if provider == Provider::Graph
        && request.method() == Method::GET
        && let Some(message) = request.url().path().strip_suffix("/$value")
        && let Some((collection, _)) = message.rsplit_once('/')
        && collection.ends_with("/messages")
    {
        left -= HEADER_RESERVE.min(left / 2);
        if left < MIN_WINDOW {
            // Only the body allowance is exhausted. A header GET can still run.
            return Err(Error::Offline);
        }
    }
    Ok(Some(left.min(cap)))
}

impl Http {
    fn open(&self, req: Request) -> Result<blocking::Response> {
        let request = self.timed_request(req)?;
        let writing = request.method() != Method::GET;
        self.inner.execute(request).map_err(|error| {
            // Redirects and retries are disabled. A connection failure is the
            // only network error that proves a write never reached this host.
            // A timeout waiting for a response is still ambiguous.
            if writing && error.is_connect() {
                Error::NotConnected
            } else {
                Error::Offline
            }
        })
    }

    fn collect(reply: blocking::Response) -> Result<Response> {
        let status = reply.status().as_u16();
        let retry_after = reply
            .headers()
            .get(RETRY_AFTER)
            .and_then(|v| v.to_str().ok())
            .and_then(retry_seconds);
        let cap = if (200..300).contains(&status) {
            MAX_RESPONSE
        } else {
            64 * 1024
        };
        if (200..300).contains(&status) && reply.content_length().is_some_and(|n| n > cap as u64) {
            return Err(Error::TooLarge);
        }
        let mut body = Vec::new();
        if reply.take(cap as u64 + 1).read_to_end(&mut body).is_err()
            && (200..300).contains(&status)
        {
            return Err(Error::Offline);
        }
        if body.len() > cap && (200..300).contains(&status) {
            return Err(Error::TooLarge);
        }
        Ok(Response {
            status,
            retry_after,
            body,
        })
    }
}

impl Transport for Http {
    fn background_deadline(&self) -> Option<Instant> {
        self.deadline
    }

    fn execute(&self, req: Request) -> Result<Response> {
        Self::collect(self.open(req)?)
    }

    fn concurrent_reads(&self) -> bool {
        true
    }

    fn prefetch_content(
        &self,
        request: Request,
    ) -> Result<impl FnOnce() -> Result<Option<Vec<u8>>> + Send> {
        if request.method != Method::GET || !request.body.is_empty() {
            return Err(Error::Unsupported);
        }
        let reply = self.open(request)?;
        // Surface rate limits and authentication failures before any
        // metadata fallback. Error bodies have their own small cap.
        let pending = if reply.status().is_success() {
            Some(reply)
        } else {
            content(Self::collect(reply))?;
            None
        };
        Ok(move || match pending {
            Some(reply) => content(Self::collect(reply)),
            None => Ok(None),
        })
    }
}

pub(crate) fn checked(res: Response) -> Result<Vec<u8>> {
    if (200..300).contains(&res.status) {
        return Ok(res.body);
    }
    let detail: Value = serde_json::from_slice(&res.body).unwrap_or_default();
    let code = detail
        .pointer("/error/code")
        .and_then(Value::as_str)
        .unwrap_or("");
    let reason = detail
        .pointer("/error/errors/0/reason")
        .and_then(Value::as_str)
        .unwrap_or("");
    Err(match res.status {
        401 => Error::Unauthorized,
        403 if matches!(
            reason,
            "rateLimitExceeded" | "userRateLimitExceeded" | "quotaExceeded" | "dailyLimitExceeded"
        ) =>
        {
            Error::RateLimited {
                retry_after: res.retry_after.unwrap_or(60),
            }
        }
        403 => Error::Forbidden,
        404 => Error::NotFound,
        409 | 412 => Error::Conflict,
        410 => Error::Expired,
        413 => Error::TooLarge,
        429 => Error::RateLimited {
            retry_after: res.retry_after.unwrap_or(60).max(1),
        },
        400 if matches!(
            code,
            "SyncStateNotFound"
                | "InvalidDeltaToken"
                | "syncStateNotFound"
                | "resyncRequired"
                | "ErrorInvalidSyncStateData"
        ) =>
        {
            Error::Expired
        }
        400 | 422 => Error::Invalid,
        408 | 500..=599 => Error::Server,
        _ => Error::Protocol,
    })
}

/// Exchange uses these codes, at any status, for items that stay unreadable.
/// https://learn.microsoft.com/en-us/exchange/client-developer/web-service-reference/responsecode
const UNREADABLE: [&str; 7] = [
    "ErrorContentConversionFailed",
    "ErrorCorruptData",
    "ErrorDataSizeLimitExceeded",
    "ErrorItemCorrupt",
    "ErrorMessageSizeExceeded",
    "ErrorMimeContentConversionFailed",
    "ErrorMimeContentInvalid",
];

/// Specific codes can be nested below a general one.
fn unreadable(body: &[u8]) -> bool {
    let detail: Value = serde_json::from_slice(body).unwrap_or_default();
    let mut level = detail.get("error");
    while let Some(error) = level {
        if error["code"]
            .as_str()
            .is_some_and(|code| UNREADABLE.contains(&code))
        {
            return true;
        }
        level = error.get("innererror").or_else(|| error.get("innerError"));
    }
    false
}

/// Reads one item. Returns `None` if this item is refused for good, and an error
/// if a later request can succeed or if the reason is not specific to the item.
pub(crate) fn content(result: Result<Response>) -> Result<Option<Vec<u8>>> {
    let res = match result {
        Err(Error::TooLarge) => return Ok(None),
        other => other?,
    };
    // Do not let a conversion error in a response body override the
    // provider's authentication or backoff instructions.
    if res.status == 503
        && let Some(after) = res.retry_after
    {
        return Err(Error::RateLimited {
            retry_after: after.max(1),
        });
    }
    if matches!(res.status, 401 | 403 | 429) {
        return checked(res).map(Some);
    }
    if matches!(res.status, 400 | 405 | 406 | 413 | 415 | 422 | 501)
        || (!(200..300).contains(&res.status) && unreadable(&res.body))
    {
        return Ok(None);
    }
    checked(res).map(Some).map_err(gone)
}

/// `Expired` asks the caller to restart a stream. A single item is just gone.
pub(crate) fn gone(e: Error) -> Error {
    if e == Error::Expired {
        Error::NotFound
    } else {
        e
    }
}

#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod timeout_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_closed_background_window_stops_before_any_network_io() {
        let mut http = Http::new(Provider::Graph, "synthetic".into()).unwrap();
        http.deadline = Some(Instant::now());
        let request = Request::endpoint(Provider::Graph, Method::GET, &["messages"]).unwrap();
        assert!(matches!(http.execute(request), Err(Error::WindowClosed)));
    }

    #[test]
    fn bearer_is_sensitive_and_bound_to_its_provider() {
        let http = Http::new(Provider::Graph, "synthetic".into()).unwrap();
        let request = http
            .prepare(Request::endpoint(Provider::Graph, Method::GET, &["messages"]).unwrap())
            .unwrap();
        assert_eq!(request.headers()[AUTHORIZATION], "Bearer synthetic");
        assert!(request.headers()[AUTHORIZATION].is_sensitive());
        assert!(!format!("{:?}", request.headers()).contains("synthetic"));
        for bad in [
            GMAIL,
            "http://graph.microsoft.com/v1.0/me",
            "https://graph.microsoft.com/v1.0/meToo",
            "https://graph.microsoft.com@elsewhere.test/v1.0/me",
        ] {
            assert!(matches!(
                http.prepare(Request::from_url(Method::GET, Url::parse(bad).unwrap())),
                Err(Error::Invalid)
            ));
        }
        assert!(matches!(
            Http::new(Provider::Gmail, "bad\r\nvalue".into()),
            Err(Error::Unauthorized)
        ));
    }
    #[test]
    fn google_identity_is_a_single_read_only_endpoint() {
        let google = Http::new(Provider::Gmail, "synthetic".into()).unwrap();
        let graph = Http::new(Provider::Graph, "synthetic".into()).unwrap();
        let request =
            |method: Method, path: &str| Request::from_url(method, Url::parse(path).unwrap());
        let login = google
            .prepare(request(Method::GET, GOOGLE_USERINFO))
            .unwrap();
        assert!(login.headers()[AUTHORIZATION].is_sensitive());
        assert!(
            graph
                .prepare(request(Method::GET, GOOGLE_USERINFO))
                .is_err()
        );
        assert!(
            google
                .prepare(request(Method::POST, GOOGLE_USERINFO))
                .is_err()
        );
        for suffix in ["?source=test", "/mail", "#fragment", ".test"] {
            let path = format!("{GOOGLE_USERINFO}{suffix}");
            assert!(google.prepare(request(Method::GET, &path)).is_err());
        }
    }
    fn reply(status: u16, body: &str) -> Result<Response> {
        Ok(Response {
            status,
            retry_after: None,
            body: body.into(),
        })
    }
    #[test]
    fn only_lasting_refusals_of_one_item_count_as_unreadable() {
        assert_eq!(content(reply(200, "mail")), Ok(Some(b"mail".to_vec())));
        for status in [400, 405, 406, 413, 415, 422, 501] {
            assert_eq!(content(reply(status, "")), Ok(None));
        }
        assert_eq!(content(Err(Error::TooLarge)), Ok(None));
        for (status, error) in [
            (401, Error::Unauthorized),
            (403, Error::Forbidden),
            (404, Error::NotFound),
            (408, Error::Server),
            (409, Error::Conflict),
            (410, Error::NotFound),
            (423, Error::Protocol),
            (429, Error::RateLimited { retry_after: 60 }),
            (500, Error::Server),
            (503, Error::Server),
        ] {
            assert_eq!(content(reply(status, "")), Err(error));
        }
        assert_eq!(content(Err(Error::Offline)), Err(Error::Offline));
        for status in [401, 429, 503] {
            let mut res = reply(status, r#"{"error":{"code":"ErrorCorruptData"}}"#).unwrap();
            res.retry_after = Some(180);
            let expected = if status == 401 {
                Error::Unauthorized
            } else {
                Error::RateLimited { retry_after: 180 }
            };
            assert_eq!(content(Ok(res)), Err(expected));
        }
    }
    #[test]
    fn exchange_codes_are_found_at_any_status_and_depth() {
        let nested = |code: &str| {
            format!(
                r#"{{"error":{{"code":"General","innerError":{{"code":"Next","innererror":{{"code":"{code}"}}}}}}}}"#
            )
        };
        for code in UNREADABLE {
            assert_eq!(content(reply(500, &nested(code))), Ok(None));
            // Mail that happens to contain such a document is still mail.
            assert!(content(reply(200, &nested(code))).unwrap().is_some());
        }
        for code in ["ErrorInternalServerTransientError", "ErrorServerBusy"] {
            assert_eq!(content(reply(500, &nested(code))), Err(Error::Server));
        }
    }
    #[test]
    fn retry_headers() {
        assert_eq!(retry_seconds("15"), Some(15));
        assert_eq!(retry_seconds("Thu, 01 Jan 1970 00:00:00 GMT"), Some(1));
        assert_eq!(retry_seconds("bad"), None);
    }
}
