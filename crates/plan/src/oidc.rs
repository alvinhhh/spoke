//! OAuth and OpenID Connect, delegated to the `openidconnect` crate.
//!
//! The library creates `state`, `nonce`, and PKCE values, builds every form
//! post, and verifies ID token signatures and claims. This file supplies the
//! pinned endpoints and the checks the library leaves to its caller.

use crate::{
    CancelToken, Error, ErrorKind, HostId, Result, endpoints,
    error::{Grant, HttpDetail, oauth_error},
    lock,
    secret::Secret,
    transport::{Limits, Request, Transport, read_all},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use openidconnect::{
    AccessToken, AccessTokenHash, AdditionalProviderMetadata, AuthUrl, AuthorizationCode,
    ClaimsVerificationError, Client, ClientId, CsrfToken, DiscoveryError, EmptyAdditionalClaims,
    EndpointNotSet, EndpointSet, ErrorResponse, ExtraTokenFields, HttpRequest, HttpResponse,
    IdTokenFields, IssuerUrl, JsonWebKeySet, JsonWebKeySetUrl, LoginHint, Nonce,
    OAuth2TokenResponse, PkceCodeChallenge, PkceCodeVerifier, ProviderMetadata, RedirectUrl,
    RefreshToken, RequestTokenError, RevocationUrl, Scope, SignatureVerificationError,
    StandardErrorResponse, StandardTokenResponse, TokenResponse, TokenUrl,
    core::{
        CoreAuthDisplay, CoreAuthPrompt, CoreAuthenticationFlow, CoreClaimName, CoreClaimType,
        CoreClientAuthMethod, CoreErrorResponseType, CoreGenderClaim, CoreGrantType, CoreIdToken,
        CoreIdTokenVerifier, CoreJsonWebKey, CoreJsonWebKeySet, CoreJweContentEncryptionAlgorithm,
        CoreJweKeyManagementAlgorithm, CoreJwsSigningAlgorithm, CoreResponseMode, CoreResponseType,
        CoreRevocableToken, CoreRevocationErrorResponse, CoreSubjectIdentifierType,
        CoreTokenIntrospectionResponse, CoreTokenType,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

/// Everything requested at every sign-in. `openid` is added by the library.
const SCOPES: [&str; 5] = ["profile", "email", "offline_access", INVOKE, DIRECT];
const INVOKE: &str = "resource.invoke";
const DIRECT: &str = "chatgpt.tokens.use.direct";

/// Allowed clock difference. OpenAI's server samples use 5 seconds; phones and
/// laptops drift further, and RFC 7519 allows up to a few minutes.
const CLOCK_SKEW_SECS: i64 = 60;

/// Longest URL the system browser can be given. Windows refuses to open more
/// than 2,081 characters.
const MAX_URL_BYTES: usize = if cfg!(windows) { 2_081 } else { 32 * 1024 };

#[derive(Clone, Debug, Deserialize, Serialize)]
struct Revocation {
    revocation_endpoint: RevocationUrl,
}
impl AdditionalProviderMetadata for Revocation {}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ExtraFields {
    /// Named in the token reference without a documented format.
    #[serde(default)]
    earliest_refresh_at: Option<Value>,
}
impl ExtraTokenFields for ExtraFields {}

type Metadata = ProviderMetadata<
    Revocation,
    CoreAuthDisplay,
    CoreClientAuthMethod,
    CoreClaimName,
    CoreClaimType,
    CoreGrantType,
    CoreJweContentEncryptionAlgorithm,
    CoreJweKeyManagementAlgorithm,
    CoreJsonWebKey,
    CoreResponseMode,
    CoreResponseType,
    CoreSubjectIdentifierType,
>;

type Tokens = StandardTokenResponse<
    IdTokenFields<
        EmptyAdditionalClaims,
        ExtraFields,
        CoreGenderClaim,
        CoreJweContentEncryptionAlgorithm,
        CoreJwsSigningAlgorithm,
    >,
    CoreTokenType,
>;

type Oidc = Client<
    EmptyAdditionalClaims,
    CoreAuthDisplay,
    CoreGenderClaim,
    CoreJweContentEncryptionAlgorithm,
    CoreJsonWebKey,
    CoreAuthPrompt,
    StandardErrorResponse<CoreErrorResponseType>,
    Tokens,
    CoreTokenIntrospectionResponse,
    CoreRevocableToken,
    CoreRevocationErrorResponse,
    EndpointSet,
    EndpointNotSet,
    EndpointNotSet,
    EndpointSet,
    EndpointSet,
    EndpointNotSet,
>;

/// Runs the library's requests through this crate's transport.
#[derive(Clone, Copy)]
pub(crate) struct Caller<'a> {
    pub(crate) transport: &'a dyn Transport,
    pub(crate) cancel: &'a CancelToken,
}

impl Caller<'_> {
    /// Failures become errors here, so the library only ever parses success
    /// bodies and its own error text is never used.
    fn call(&self, grant: Grant, request: HttpRequest) -> Result<HttpResponse> {
        let (parts, body) = request.into_parts();
        let limits = Limits::SHORT;
        let response = self.transport.send(
            Request {
                method: parts.method,
                url: parts.uri.to_string(),
                headers: parts.headers,
                body: Zeroizing::new(body),
                limits,
            },
            self.cancel,
        )?;
        let body = read_all(response.body, limits.body_bytes)?;
        if response.status != 200 {
            let detail = HttpDetail::read(response.status, &response.headers, &body);
            return Err(oauth_error(grant, detail));
        }
        let mut accepted = http::Response::new(body.to_vec());
        *accepted.headers_mut() = response.headers;
        Ok(accepted)
    }
}

/// Drops the library's error text, which can contain a whole token response.
fn token_error<T: ErrorResponse>(error: RequestTokenError<Error, T>) -> Error {
    match error {
        RequestTokenError::Request(error) => error,
        _ => Error::because(ErrorKind::Protocol, "token_response"),
    }
}

fn discovery_error(error: DiscoveryError<Error>) -> Error {
    match error {
        DiscoveryError::Request(error) => error,
        _ => Error::because(ErrorKind::Protocol, "discovery"),
    }
}

/// Tokens as issued, before anything about them is trusted.
pub(crate) struct Issued {
    pub(crate) access: Secret,
    pub(crate) refresh: Option<Secret>,
    pub(crate) id_token: Option<CoreIdToken>,
    pub(crate) scopes: Option<Vec<String>>,
    pub(crate) expires_in: i64,
    pub(crate) earliest_refresh_at: Option<i64>,
}

impl Issued {
    fn read(tokens: &Tokens) -> Result<Self> {
        let access = tokens.access_token().secret();
        // RFC 6750 characters only, so it cannot split a header.
        let sendable = !access.is_empty()
            && access.len() <= 16 * 1024
            && access
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b));
        if !sendable || *tokens.token_type() != CoreTokenType::Bearer {
            return Err(Error::because(ErrorKind::Protocol, "access_token"));
        }
        let lifetime = tokens
            .expires_in()
            .map_or(3600, |lifetime| lifetime.as_secs().min(86_400));
        Ok(Self {
            access: Secret::new(access.as_str()),
            refresh: tokens
                .refresh_token()
                .map(|token| Secret::new(token.secret().as_str())),
            id_token: tokens.id_token().cloned(),
            scopes: tokens
                .scopes()
                .map(|scopes| scopes.iter().map(|scope| scope.to_string()).collect()),
            expires_in: i64::try_from(lifetime).unwrap_or(3600),
            earliest_refresh_at: tokens
                .extra_fields()
                .extra_fields()
                .earliest_refresh_at
                .as_ref()
                .and_then(Value::as_i64),
        })
    }

    /// Reject tokens that name another registration.
    ///
    /// The access-token payload is read without verifying it, because the API
    /// is its audience, not this app. It can only cause a refusal here.
    pub(crate) fn check_registration(&self, client_id: &str) -> Result<()> {
        let named = self
            .access
            .expose()
            .split('.')
            .nth(1)
            .and_then(|payload| URL_SAFE_NO_PAD.decode(payload).ok())
            .and_then(|payload| serde_json::from_slice::<Value>(&payload).ok())
            .and_then(|claims| claims["client_id"].as_str().map(str::to_owned));
        match named {
            Some(named) if named != client_id => {
                Err(Error::because(ErrorKind::AccountMismatch, "access_token"))
            }
            _ => Ok(()),
        }
    }
}

/// Whether both plan permissions were granted. Identity is a separate check.
pub(crate) fn grants_plan_use(scopes: &[String]) -> bool {
    [INVOKE, DIRECT]
        .iter()
        .all(|needed| scopes.iter().any(|scope| scope == needed))
}

/// A verified ChatGPT identity.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Identity {
    pub(crate) issuer: String,
    pub(crate) subject: String,
    pub(crate) email: Option<String>,
    pub(crate) email_verified: bool,
    pub(crate) name: Option<String>,
}

impl Identity {
    /// Email can repeat or change. Issuer and subject identify the account.
    pub(crate) fn is_same_account(&self, other: &Identity) -> bool {
        self.issuer == other.issuer && self.subject == other.subject
    }
}

/// Values that must survive until the browser returns.
pub(crate) struct Attempt {
    pub(crate) state: CsrfToken,
    pub(crate) nonce: Nonce,
    pub(crate) verifier: PkceCodeVerifier,
    pub(crate) redirect: RedirectUrl,
}

/// What to put in the authorization URL.
pub(crate) struct Ask<'a> {
    pub(crate) host_id: &'a HostId,
    pub(crate) redirect: String,
    /// `None` registers a new client.
    pub(crate) client_id: Option<&'a str>,
    pub(crate) id_token_hint: Option<&'a str>,
    pub(crate) login_hint: Option<&'a str>,
    pub(crate) consent: bool,
}

/// Discovered endpoints, all on the issuer's own host.
pub(crate) struct Provider {
    pub(crate) loaded_at: i64,
    issuer: IssuerUrl,
    authorize: AuthUrl,
    token: TokenUrl,
    revoke: RevocationUrl,
    keys_url: JsonWebKeySetUrl,
    keys: Mutex<CoreJsonWebKeySet>,
}

fn on_issuer_host(url: &url::Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some("auth.openai.com")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

impl Provider {
    pub(crate) fn discover(caller: Caller<'_>, now: i64) -> Result<Self> {
        let invalid = || Error::because(ErrorKind::Protocol, "discovery");
        let issuer = IssuerUrl::new(endpoints::ISSUER.into()).map_err(|_| invalid())?;
        let http = |request| caller.call(Grant::Other, request);
        let found = Metadata::discover(&issuer, &http).map_err(discovery_error)?;
        let provider = Self {
            loaded_at: now,
            issuer,
            authorize: found.authorization_endpoint().clone(),
            token: found.token_endpoint().cloned().ok_or_else(invalid)?,
            revoke: found.additional_metadata().revocation_endpoint.clone(),
            keys_url: found.jwks_uri().clone(),
            keys: Mutex::new(found.jwks().clone()),
        };
        let pinned = [
            provider.authorize.url(),
            provider.token.url(),
            provider.revoke.url(),
            provider.keys_url.url(),
        ]
        .into_iter()
        .all(on_issuer_host);
        if pinned { Ok(provider) } else { Err(invalid()) }
    }

    fn client(&self, client_id: &str) -> Oidc {
        Client::new(
            ClientId::new(client_id.to_owned()),
            self.issuer.clone(),
            JsonWebKeySet::default(),
        )
        .set_auth_uri(self.authorize.clone())
        .set_token_uri(self.token.clone())
        .set_revocation_url(self.revoke.clone())
    }

    pub(crate) fn authorize(&self, ask: Ask<'_>) -> Result<(url::Url, Attempt)> {
        let redirect = RedirectUrl::new(ask.redirect.clone())
            .map_err(|_| Error::because(ErrorKind::Loopback, "redirect"))?;
        let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
        let client = self
            .client(ask.client_id.unwrap_or(endpoints::DYNAMIC_CLIENT))
            .set_redirect_uri(redirect.clone());
        let mut request = client
            .authorize_url(
                CoreAuthenticationFlow::AuthorizationCode,
                || CsrfToken::new_random_len(32),
                || Nonce::new_random_len(32),
            )
            .add_scopes(SCOPES.map(|scope| Scope::new(scope.into())))
            .set_pkce_challenge(challenge)
            .add_extra_param("resource", endpoints::RESOURCE)
            .add_extra_param("ext_agent_host_id", ask.host_id.as_str());
        if ask.client_id.is_none() {
            request = request.add_extra_param("agent_name_hint", endpoints::AGENT_NAME);
        }
        if let Some(hint) = ask.id_token_hint {
            request = request.add_extra_param("id_token_hint", hint);
        }
        if let Some(email) = ask.login_hint {
            request = request.set_login_hint(LoginHint::new(email.to_owned()));
        }
        if ask.consent {
            request = request.add_prompt(CoreAuthPrompt::Consent);
        }
        let (url, state, nonce) = request.url();
        if url.as_str().len() > MAX_URL_BYTES && ask.id_token_hint.is_some() {
            // The hint only skips the account picker. Sign-in works without it.
            return self.authorize(Ask {
                id_token_hint: None,
                ..ask
            });
        }
        Ok((
            url,
            Attempt {
                state,
                nonce,
                verifier,
                redirect,
            },
        ))
    }

    pub(crate) fn exchange(
        &self,
        caller: Caller<'_>,
        client_id: &str,
        code: &Secret,
        verifier: PkceCodeVerifier,
        redirect: RedirectUrl,
    ) -> Result<Issued> {
        let http = |request| caller.call(Grant::Code, request);
        let tokens = self
            .client(client_id)
            .set_redirect_uri(redirect)
            .exchange_code(AuthorizationCode::new(code.expose().to_owned()))
            .set_pkce_verifier(verifier)
            .add_extra_param("resource", endpoints::RESOURCE)
            .request(&http)
            .map_err(token_error)?;
        Issued::read(&tokens)
    }

    /// Rotate a session. No `scope` is sent, which keeps the original grant.
    pub(crate) fn refresh(
        &self,
        caller: Caller<'_>,
        client_id: &str,
        refresh: &Secret,
    ) -> Result<Issued> {
        let http = |request| caller.call(Grant::Refresh, request);
        let tokens = self
            .client(client_id)
            .exchange_refresh_token(&RefreshToken::new(refresh.expose().to_owned()))
            .add_extra_param("resource", endpoints::RESOURCE)
            .request(&http)
            .map_err(token_error)?;
        Issued::read(&tokens)
    }

    pub(crate) fn revoke(
        &self,
        caller: Caller<'_>,
        client_id: &str,
        refresh: &Secret,
    ) -> Result<()> {
        let http = |request| caller.call(Grant::Other, request);
        self.client(client_id)
            .revoke_token(RefreshToken::new(refresh.expose().to_owned()).into())
            .map_err(|_| Error::because(ErrorKind::Protocol, "revocation"))?
            .request(&http)
            .map_err(token_error)
    }

    /// Verify a new ID token. Keys are fetched again once if the token names
    /// a key this app has not seen, which is how key rotation looks.
    pub(crate) fn verify(
        &self,
        caller: Caller<'_>,
        id_token: &CoreIdToken,
        client_id: &str,
        nonce: &Nonce,
        access: &Secret,
        now: i64,
    ) -> Result<Identity> {
        let keys = lock(&self.keys).clone();
        let first = self.verify_with(keys, id_token, client_id, nonce, access, now);
        if !matches!(&first, Err(error) if error.reason() == Some("unknown_key")) {
            return first;
        }
        let http = |request| caller.call(Grant::Other, request);
        let keys = CoreJsonWebKeySet::fetch(&self.keys_url, &http).map_err(discovery_error)?;
        *lock(&self.keys) = keys.clone();
        self.verify_with(keys, id_token, client_id, nonce, access, now)
    }

    /// Check that a renewed ID token still names the same account.
    ///
    /// OpenID Connect Core 12.2 requires the same issuer, subject, and
    /// audience. It arrived directly from the token endpoint over TLS, and it
    /// is never adopted, so this can only refuse.
    pub(crate) fn check_same_account(
        &self,
        id_token: &CoreIdToken,
        client_id: &str,
        known: &Identity,
    ) -> Result<()> {
        let verifier = CoreIdTokenVerifier::new_public_client(
            ClientId::new(client_id.to_owned()),
            self.issuer.clone(),
            JsonWebKeySet::default(),
        )
        .insecure_disable_signature_check()
        .set_time_fn(|| SystemTime::into(UNIX_EPOCH));
        let same = id_token
            .claims(&verifier, |_: Option<&Nonce>| Ok(()))
            .is_ok_and(|claims| claims.subject().as_str() == known.subject);
        if same {
            Ok(())
        } else {
            Err(Error::because(
                ErrorKind::AccountMismatch,
                "renewed_identity",
            ))
        }
    }

    fn verify_with(
        &self,
        keys: CoreJsonWebKeySet,
        id_token: &CoreIdToken,
        client_id: &str,
        nonce: &Nonce,
        access: &Secret,
        now: i64,
    ) -> Result<Identity> {
        let rejected = |reason| Error::because(ErrorKind::IdentityRejected, reason);
        let past = u64::try_from(now.saturating_sub(CLOCK_SKEW_SECS)).unwrap_or_default();
        let verifier = CoreIdTokenVerifier::new_public_client(
            ClientId::new(client_id.to_owned()),
            self.issuer.clone(),
            keys,
        )
        .set_allowed_algs([CoreJwsSigningAlgorithm::RsaSsaPkcs1V15Sha256])
        .set_time_fn(move || SystemTime::into(UNIX_EPOCH + Duration::from_secs(past)))
        .set_issue_time_verifier_fn(move |issued| {
            if issued.timestamp() > now.saturating_add(CLOCK_SKEW_SECS) {
                Err(String::new())
            } else {
                Ok(())
            }
        });
        let claims = id_token.claims(&verifier, nonce).map_err(|error| {
            rejected(match error {
                ClaimsVerificationError::Expired(_) => "time",
                ClaimsVerificationError::InvalidAudience(_) => "audience",
                ClaimsVerificationError::InvalidIssuer(_) => "issuer",
                ClaimsVerificationError::InvalidNonce(_) => "nonce",
                ClaimsVerificationError::SignatureVerification(
                    SignatureVerificationError::NoMatchingKey,
                ) => "unknown_key",
                ClaimsVerificationError::SignatureVerification(_) => "signature",
                _ => "token",
            })
        })?;
        // The library documents that it does not check `azp`.
        if claims
            .authorized_party()
            .is_some_and(|party| party.as_str() != client_id)
        {
            return Err(rejected("authorized_party"));
        }
        let subject = claims.subject().as_str();
        if subject.trim().is_empty() || subject.len() > 255 {
            return Err(rejected("subject"));
        }
        if let Some(expected) = claims.access_token_hash() {
            let actual = id_token
                .signing_alg()
                .and_then(|alg| Ok((alg, id_token.signing_key(&verifier)?)))
                .ok()
                .and_then(|(alg, key)| {
                    let access = AccessToken::new(access.expose().to_owned());
                    AccessTokenHash::from_token(&access, alg, key).ok()
                });
            if actual.as_ref() != Some(expected) {
                return Err(rejected("access_token_hash"));
            }
        }
        Ok(Identity {
            issuer: endpoints::ISSUER.into(),
            subject: subject.to_owned(),
            email: claims.email().and_then(|email| label(email.as_str())),
            email_verified: claims.email_verified() == Some(true),
            name: claims
                .name()
                .and_then(|name| name.get(None))
                .and_then(|name| label(name.as_str())),
        })
    }
}

/// Display text from an identity claim, or nothing if it is unsuitable.
fn label(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.chars().count() <= 200 && !text.chars().any(char::is_control))
        .then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_use_needs_both_scopes() {
        let scopes = |text: &str| text.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert!(grants_plan_use(&scopes(
            "openid resource.invoke chatgpt.tokens.use.direct"
        )));
        for missing in [
            "openid email profile offline_access",
            "resource.invoke",
            "chatgpt.tokens.use.direct",
            "resource.invoke chatgpt.tokens.use.direct.extra",
        ] {
            assert!(!grants_plan_use(&scopes(missing)), "{missing}");
        }
    }

    #[test]
    fn a_hint_that_makes_the_url_too_long_is_left_out() {
        let on_issuer = |path: &str| format!("{}{path}", endpoints::ISSUER);
        let provider = Provider {
            loaded_at: 0,
            issuer: IssuerUrl::new(endpoints::ISSUER.into()).unwrap(),
            authorize: AuthUrl::new(on_issuer("/authorize")).unwrap(),
            token: TokenUrl::new(on_issuer("/token")).unwrap(),
            revoke: RevocationUrl::new(on_issuer("/revoke")).unwrap(),
            keys_url: JsonWebKeySetUrl::new(on_issuer("/keys")).unwrap(),
            keys: Mutex::default(),
        };
        let host_id = HostId::parse("urn:uuid:3f2b8c1e-9a4d-4f6b-8c2d-1e5a7b9c0d3f").unwrap();
        for (hint, kept) in [("x".repeat(800), true), ("x".repeat(MAX_URL_BYTES), false)] {
            let ask = Ask {
                host_id: &host_id,
                redirect: "http://127.0.0.1:5000/auth/callback".into(),
                client_id: Some("oaiapp_a"),
                id_token_hint: Some(&hint),
                login_hint: Some("alex@sample.example"),
                consent: false,
            };
            let (url, attempt) = provider.authorize(ask).unwrap();
            assert!(url.as_str().len() <= MAX_URL_BYTES);
            let sent = |name: &str| {
                url.query_pairs()
                    .find(|(key, _)| key == name)
                    .map(|(_, value)| value.into_owned())
            };
            assert_eq!(sent("id_token_hint").is_some(), kept);
            assert_eq!(sent("login_hint").as_deref(), Some("alex@sample.example"));
            assert_eq!(sent("state").as_ref(), Some(attempt.state.secret()));
        }
    }

    #[test]
    fn endpoints_must_stay_on_the_issuer() {
        for (url, expected) in [
            ("https://auth.openai.com/api/accounts/oauth/token", true),
            ("http://auth.openai.com/token", false),
            ("https://auth.openai.com:8443/token", false),
            ("https://auth.openai.com.evil.example/token", false),
            ("https://user@auth.openai.com/token", false),
            ("https://api.openai.com/token", false),
        ] {
            assert_eq!(
                on_issuer_host(&url::Url::parse(url).unwrap()),
                expected,
                "{url}"
            );
        }
    }
}
