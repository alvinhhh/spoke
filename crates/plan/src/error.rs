//! Errors that are safe to log, show, and pass across a native boundary.
//!
//! Server-written text never reaches these types. Machine-readable codes are
//! kept only when they look like codes, so an echoed token or message cannot
//! travel through an error.

use crate::ConnectionId;
use http::HeaderMap;
use serde::{Serialize, Serializer, ser::SerializeStruct};
use serde_json::Value;

/// Shorthand for results in this crate.
pub type Result<T> = std::result::Result<T, Error>;

/// What went wrong. Names are stable. New ones may be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ErrorKind {
    /// The caller cancelled, or signed out while the request was running.
    #[error("The request was cancelled.")]
    Cancelled,
    /// A value supplied by the host app is not acceptable.
    #[error("The app supplied an invalid value.")]
    InvalidInput,
    /// No stored registration exists under this connection ID.
    #[error("This ChatGPT connection is not stored on this device.")]
    UnknownConnection,
    /// The stored record belongs to a different local account.
    #[error("This ChatGPT connection belongs to another account.")]
    BindingMismatch,
    /// The native secret store failed or is locked.
    #[error("The device credential store is unavailable.")]
    SecretStore,
    /// The local sign-in callback could not be opened.
    #[error("The sign-in callback could not be opened on this device.")]
    Loopback,
    /// The user took too long to finish in the browser.
    #[error("Sign-in timed out. Start again.")]
    SignInExpired,
    /// The user declined in the browser.
    #[error("Sign-in was declined.")]
    ConsentDeclined,
    /// The browser returned a contradictory or malformed result.
    #[error("The sign-in response could not be trusted.")]
    CallbackRejected,
    /// First sign-in finished without an issued client ID.
    #[error("ChatGPT did not finish registering this app.")]
    RegistrationIncomplete,
    /// The authorization code was refused.
    #[error("The sign-in code was not accepted. Start again.")]
    ExchangeRejected,
    /// The ID token failed validation. `reason` names the failed check.
    #[error("The ChatGPT identity could not be verified.")]
    IdentityRejected,
    /// A different ChatGPT account or workspace came back.
    #[error("A different ChatGPT account or workspace was returned.")]
    AccountMismatch,
    /// There is no usable session.
    #[error("Sign in to ChatGPT again.")]
    SignInRequired,
    /// The API refused the credential even after renewing it.
    #[error("ChatGPT did not accept this session.")]
    CredentialRejected,
    /// Signed in, but the user did not allow plan usage.
    #[error("ChatGPT plan use is not enabled for this connection.")]
    PlanAccessNotGranted,
    /// This user, workspace, or policy cannot use plan sharing.
    #[error("ChatGPT plan use is not available for this account.")]
    NotEligible,
    /// Another policy or region restriction.
    #[error("ChatGPT plan use is restricted here.")]
    Restricted,
    /// The plan limit or this app's limit was reached.
    #[error("ChatGPT usage limit reached.")]
    UsageLimitReached,
    /// Too many requests in a short time.
    #[error("Too many requests. Try again shortly.")]
    RateLimited,
    /// The user paused plan usage in Spoke.
    #[error("ChatGPT plan use is paused in Spoke.")]
    UsagePaused,
    /// The local request cap was reached.
    #[error("Spoke's own ChatGPT request cap was reached.")]
    LocalCapReached,
    /// Another request is already running on this connection.
    #[error("Another ChatGPT request is still running.")]
    Busy,
    /// A temporary service failure.
    #[error("ChatGPT is temporarily unavailable.")]
    TemporarilyUnavailable,
    /// The connection failed.
    #[error("Could not reach ChatGPT.")]
    Network,
    /// The service took too long.
    #[error("ChatGPT took too long to respond.")]
    Timeout,
    /// The slug is not in the current catalog for this connection.
    #[error("This model is not in the current list for this account.")]
    UnknownModel,
    /// The service says this model cannot be used.
    #[error("This model is not available to this account.")]
    ModelUnavailable,
    /// Run the probe for this model first.
    #[error("Check access to this model first.")]
    ModelNotVerified,
    /// Real mailbox content cannot be sent on this route.
    #[error("ChatGPT plan drafting is not available for real mail yet.")]
    RealMailDisabled,
    /// The approval is missing, used, expired, or for something else.
    #[error("This approval is no longer valid. Review the content again.")]
    ApprovalInvalid,
    /// The service does not accept this kind of request.
    #[error("ChatGPT does not support this request.")]
    UnsupportedRequest,
    /// The registration or permission setup is wrong.
    #[error("This app's ChatGPT registration was not accepted.")]
    Configuration,
    /// The model or a content policy declined.
    #[error("The model declined this request.")]
    Refused,
    /// The model stopped before finishing.
    #[error("The model stopped before finishing.")]
    Incomplete,
    /// The stream ended before completion.
    #[error("The response was interrupted.")]
    Interrupted,
    /// The model returned something other than text.
    #[error("The model returned unexpected output.")]
    UnexpectedOutput,
    /// The reply passed the local size limit.
    #[error("The response was too long.")]
    OutputTooLarge,
    /// The service sent something this crate cannot interpret safely.
    #[error("ChatGPT returned an unexpected response.")]
    Protocol,
}

/// What the interface should offer next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Recovery {
    /// Nothing. The user stopped it.
    None,
    /// The same action may work later. Honor `retry_after_secs` when present.
    Retry,
    /// Start a sign-in. Reuse `connection` when the error carries one.
    SignIn,
    /// Offer to turn on plan usage for this connection.
    EnablePlanUsage,
    /// Open ChatGPT usage settings.
    ManageUsage,
    /// Change the pause switch or request cap in Spoke.
    AdjustControls,
    /// List models again and choose one.
    ChooseModel,
    /// Show the content again and ask for a new approval.
    ReviewAgain,
    /// Explain the restriction. Repeating the request will not help.
    Explain,
    /// An integration problem. Report it with the request ID.
    Report,
}

impl ErrorKind {
    /// The recovery the interface should offer for this kind.
    pub fn recovery(self) -> Recovery {
        use ErrorKind::*;
        match self {
            Cancelled => Recovery::None,
            SecretStore
            | Loopback
            | RateLimited
            | Busy
            | TemporarilyUnavailable
            | Network
            | Timeout
            | Incomplete
            | Interrupted
            | UnexpectedOutput
            | OutputTooLarge => Recovery::Retry,
            UnknownConnection
            | SignInExpired
            | ConsentDeclined
            | CallbackRejected
            | RegistrationIncomplete
            | ExchangeRejected
            | IdentityRejected
            | AccountMismatch
            | SignInRequired
            | CredentialRejected => Recovery::SignIn,
            PlanAccessNotGranted => Recovery::EnablePlanUsage,
            UsageLimitReached => Recovery::ManageUsage,
            UsagePaused | LocalCapReached => Recovery::AdjustControls,
            UnknownModel | ModelUnavailable | ModelNotVerified => Recovery::ChooseModel,
            ApprovalInvalid => Recovery::ReviewAgain,
            NotEligible | Restricted | RealMailDisabled | Refused => Recovery::Explain,
            InvalidInput | BindingMismatch | UnsupportedRequest | Configuration | Protocol => {
                Recovery::Report
            }
        }
    }
}

/// How a failed response body was structured.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyShape {
    /// `{"error":{"code":...}}`
    ErrorObject,
    /// `{"error":"invalid_grant"}`
    Oauth,
    /// `{"detail":...}`, used by plan admission before a stream opens.
    Detail,
    /// No body.
    Empty,
    /// Anything else.
    Other,
}

/// Diagnostic facts about a failed response. Contains no server prose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HttpDetail {
    /// HTTP status. `200` when the failure arrived inside a stream.
    pub status: u16,
    /// Machine-readable code, when the service sent one.
    pub code: Option<String>,
    /// Request field the service complained about.
    pub param: Option<&'static str>,
    /// Value to quote when contacting OpenAI support.
    pub request_id: Option<String>,
    /// Structure of the failed body.
    pub body: BodyShape,
    /// Delay requested by the service.
    pub retry_after_secs: Option<u32>,
}

/// A redacted failure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    kind: ErrorKind,
    reason: Option<&'static str>,
    connection: Option<ConnectionId>,
    http: Option<Box<HttpDetail>>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            reason: None,
            connection: None,
            http: None,
        }
    }

    pub(crate) fn because(kind: ErrorKind, reason: &'static str) -> Self {
        Self {
            reason: Some(reason),
            ..Self::new(kind)
        }
    }

    pub(crate) fn from_http(kind: ErrorKind, detail: HttpDetail) -> Self {
        Self {
            http: Some(Box::new(detail)),
            ..Self::new(kind)
        }
    }

    pub(crate) fn on(mut self, connection: &ConnectionId) -> Self {
        self.connection = Some(connection.clone());
        self
    }

    /// Stable category.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// What the interface should offer next.
    pub fn recovery(&self) -> Recovery {
        self.kind.recovery()
    }

    /// Fixed word naming the failed check, such as `nonce`.
    pub fn reason(&self) -> Option<&'static str> {
        self.reason
    }

    /// Set when an issued registration exists and must be reused.
    pub fn connection(&self) -> Option<&ConnectionId> {
        self.connection.as_ref()
    }

    /// Response facts, when a service answered.
    pub fn http(&self) -> Option<&HttpDetail> {
        self.http.as_deref()
    }

    /// Delay requested by the service.
    pub fn retry_after_secs(&self) -> Option<u32> {
        self.http().and_then(|detail| detail.retry_after_secs)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.kind.fmt(f)
    }
}

impl std::error::Error for Error {}

impl Serialize for Error {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("Error", 6)?;
        out.serialize_field("kind", &self.kind)?;
        out.serialize_field("recovery", &self.recovery())?;
        out.serialize_field("message", &self.kind.to_string())?;
        out.serialize_field("reason", &self.reason)?;
        out.serialize_field("connection", &self.connection)?;
        out.serialize_field("http", &self.http)?;
        out.end()
    }
}

/// Keep a value only if it looks like a documented code: short lowercase
/// words joined by underscores, with few digits. Opaque tokens are longer,
/// mixed case, or full of digits, so an echoed one is dropped.
fn code(text: &str) -> Option<String> {
    let word = |word: &str| {
        (1..=24).contains(&word.len())
            && word
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    (text.len() <= 64 && digits <= 3 && text.split('_').all(word)).then(|| text.to_owned())
}

/// Name the request field a `param` such as `input[0].content` points into.
/// Only fields this crate sends can be reported, so nothing else is kept.
fn field(text: &str) -> Option<&'static str> {
    let root = text.split(['.', '[']).next()?;
    ["model", "input", "instructions", "store", "stream"]
        .into_iter()
        .find(|field| *field == root)
}

/// Keep a request ID only in a format OpenAI uses: a short prefixed ID, or a
/// UUID with or without hyphens.
fn request_id(text: &str) -> Option<String> {
    let prefixed = ["req_", "wfr_"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix));
    let valid = match prefixed {
        Some(rest) => {
            (1..=64).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        }
        None => {
            matches!(text.len(), 32 | 36)
                && text.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        }
    };
    valid.then(|| text.to_owned())
}

impl HttpDetail {
    /// Read a failed response without keeping its prose.
    pub(crate) fn read(status: u16, headers: &HeaderMap, body: &[u8]) -> Self {
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let json = serde_json::from_slice::<Value>(body).ok();
        let (shape, found_code, param) = match json.as_ref() {
            Some(Value::Object(map)) => match (map.get("error"), map.get("detail")) {
                (Some(Value::Object(error)), _) => (
                    BodyShape::ErrorObject,
                    error.get("code").and_then(Value::as_str),
                    error.get("param").and_then(Value::as_str),
                ),
                (Some(Value::String(error)), _) => (BodyShape::Oauth, Some(error.as_str()), None),
                (_, Some(detail)) => (
                    BodyShape::Detail,
                    detail.get("code").and_then(Value::as_str),
                    None,
                ),
                _ => (
                    BodyShape::Other,
                    map.get("code").and_then(Value::as_str),
                    None,
                ),
            },
            _ if body.iter().all(u8::is_ascii_whitespace) => (BodyShape::Empty, None, None),
            _ => (BodyShape::Other, None, None),
        };
        Self {
            status,
            code: found_code.and_then(code),
            param: param.and_then(field),
            request_id: ["openai-request-id", "x-request-id"]
                .into_iter()
                .find_map(|name| header(name).and_then(request_id)),
            body: shape,
            retry_after_secs: header("retry-after")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .map(|secs| secs.clamp(1, 3600)),
        }
    }

    /// Facts about a failure reported inside an open stream.
    pub(crate) fn in_stream(
        found_code: Option<&str>,
        param: Option<&str>,
        request_id: Option<String>,
    ) -> Self {
        Self {
            status: 200,
            code: found_code.and_then(code),
            param: param.and_then(field),
            request_id,
            body: BodyShape::ErrorObject,
            retry_after_secs: None,
        }
    }
}

/// Classify a failure from the models or responses endpoint.
pub(crate) fn api_error(detail: HttpDetail) -> Error {
    use ErrorKind::*;
    let kind = match detail.code.as_deref() {
        Some("subscription_sharing_usage_limit_exceeded" | "insufficient_quota") => {
            UsageLimitReached
        }
        Some(
            "subscription_sharing_usage_unavailable"
            | "subscription_sharing_user_unavailable"
            | "server_error",
        ) => TemporarilyUnavailable,
        Some("subscription_sharing_user_not_eligible") => NotEligible,
        Some("subscription_sharing_unsupported_capability") => UnsupportedRequest,
        Some(
            "subscription_sharing_route_not_supported"
            | "chatpass_v2_scope_not_authorized"
            | "chatpass_v2_invalid_authorization_context",
        ) => Configuration,
        Some("subscription_sharing_invalid_user" | "invalid_token" | "token_expired") => {
            CredentialRejected
        }
        Some("rate_limit_exceeded") => RateLimited,
        Some("model_not_found") => ModelUnavailable,
        Some(
            "invalid_prompt"
            | "bio_policy"
            | "misalignment_policy_violation"
            | "content_policy_violation"
            | "moderation_blocked",
        ) => Refused,
        _ => match detail.status {
            // Inside a stream there is no status to fall back on.
            200 => Interrupted,
            401 => CredentialRejected,
            403 => Restricted,
            408 | 504 => Timeout,
            429 => RateLimited,
            400 | 404 | 405 | 409 | 413 | 415 | 422 => UnsupportedRequest,
            500..=599 => TemporarilyUnavailable,
            _ => Protocol,
        },
    };
    Error::from_http(kind, detail)
}

/// Which token-endpoint call failed. The same code means different things.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Grant {
    Code,
    Refresh,
    /// Discovery, keys, and revocation.
    Other,
}

/// Classify a failure from the authorization server.
pub(crate) fn oauth_error(grant: Grant, detail: HttpDetail) -> Error {
    use ErrorKind::*;
    let kind = match (grant, detail.code.as_deref()) {
        (Grant::Code, Some("invalid_grant")) => ExchangeRejected,
        (Grant::Code, Some("access_denied")) => ConsentDeclined,
        (
            Grant::Refresh,
            Some(
                "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused",
            ),
        ) => SignInRequired,
        (
            _,
            Some("invalid_client" | "unauthorized_client" | "invalid_scope" | "invalid_target"),
        ) => Configuration,
        (_, Some("temporarily_unavailable" | "server_error")) => TemporarilyUnavailable,
        _ => match detail.status {
            408 | 504 => Timeout,
            429 => RateLimited,
            500..=599 => TemporarilyUnavailable,
            400..=499 => Configuration,
            _ => Protocol,
        },
    };
    Error::from_http(kind, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_codes_survive_and_tokens_do_not() {
        for known in [
            "subscription_sharing_usage_limit_exceeded",
            "chatpass_v2_invalid_authorization_context",
            "invalid_base64_image",
            "server_error",
        ] {
            assert_eq!(code(known).as_deref(), Some(known));
        }
        for token in [
            "",
            "rt_9fK2mQ7xLp0aZ",
            // Hex, base32, and long lowercase text.
            "9f86d081884c7d659a2feaa0c55ad015",
            "mfrggzdfmztwq2lknnwg23tpobyxe43uov3ho6dzpi",
            "abcdefghijklmnopqrstuvwxyzabcdefghij",
            "eyJhbGciOiJSUzI1NiJ9.e30.c2ln",
            "with space",
            "line\nbreak",
        ] {
            assert_eq!(code(token), None, "{token}");
        }
    }

    #[test]
    fn other_facts_are_limited_to_known_shapes() {
        assert_eq!(field("input[0].content"), Some("input"));
        assert_eq!(field("model"), Some("model"));
        assert_eq!(field("rt_secret"), None);
        for good in [
            "req_0123456789abcdef0123456789abcdef",
            "3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f",
        ] {
            assert_eq!(request_id(good).as_deref(), Some(good));
        }
        for bad in ["", "rt_secret", "eyJhbGciOiJSUzI1NiJ9", "req_", "req_a b"] {
            assert_eq!(request_id(bad), None, "{bad}");
        }
    }
}
