//! What the user approved: whose plan pays, which model, and the exact text.

use super::{Error, Result};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use spoke_ai::plan;
use std::fmt;
use zeroize::Zeroizing;

/// Issuer of ChatGPT access tokens.
const ISSUER: &str = "https://auth.openai.com";
/// The longest text accepted, in bytes.
pub const MAX_TEXT: usize = 128 * 1024;

/// The ChatGPT identity verified at sign-in and confirmed by the user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanAccount {
    /// The `sub` claim of the verified ID token.
    pub subject: String,
    /// The client ID that OpenAI issued to this installation.
    pub client_id: String,
}

/// Access to one account's ChatGPT plan. Cleared on drop and never printed.
pub struct Grant(Zeroizing<String>);

impl Grant {
    /// Check a plan access token against the account the user confirmed.
    /// `now` is in Unix seconds.
    ///
    /// This catches API keys, expired tokens, missing plan permission, and
    /// tokens for another account or app. It does not check the signature, so
    /// pass only a token received from OpenAI's token endpoint.
    pub fn new(token: String, account: &PlanAccount, now: i64) -> Result<Self> {
        let token = Zeroizing::new(token);
        if token.trim_start().starts_with("sk-") {
            return Err(Error::SeparateBilling);
        }
        let claims = Claims::read(&token).ok_or(Error::InvalidGrant)?;
        if account.subject.is_empty()
            || account.client_id.is_empty()
            || claims.sub != account.subject
            || claims.client_id != account.client_id
            || claims.iss != ISSUER
            || claims.aud != plan::RESOURCE
            || claims.nbf > now
        {
            return Err(Error::InvalidGrant);
        }
        match plan::check_grant(&claims.scope, claims.exp, now) {
            Ok(()) => Ok(Self(token)),
            Err(spoke_ai::Error::Expired) => Err(Error::Expired),
            Err(_) => Err(Error::InvalidGrant),
        }
    }

    pub(super) fn token(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Grant([redacted])")
    }
}

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    aud: String,
    client_id: String,
    scope: String,
    exp: i64,
    #[serde(default)]
    nbf: i64,
}

impl Claims {
    fn read(token: &str) -> Option<Self> {
        let parts: Vec<&str> = token.split('.').collect();
        let [header, body, signature] = parts[..] else {
            return None;
        };
        // Codex puts the token in a request header, so check every part.
        for part in [header, signature] {
            URL_SAFE_NO_PAD
                .decode(part)
                .ok()
                .filter(|p| !p.is_empty())?;
        }
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()
    }
}

/// One approved request. It can be used once and cannot be copied.
pub struct Request {
    pub(super) grant: Grant,
    pub(super) model: String,
    pub(super) text: String,
}

impl Request {
    /// `model` is the ID the user chose. `text` must be exactly what the user
    /// reviewed. Codex receives it unchanged, with [`INSTRUCTIONS`](crate::INSTRUCTIONS)
    /// and nothing else.
    pub fn new(grant: Grant, model: &str, text: String) -> Result<Self> {
        if model.is_empty()
            || model.len() > 128
            || !model.bytes().all(|byte| byte.is_ascii_graphic())
            || text.trim().is_empty()
            || text.len() > MAX_TEXT
        {
            return Err(Error::InvalidRequest);
        }
        Ok(Self {
            grant,
            model: model.into(),
            text,
        })
    }
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Request([redacted])")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::{Value, json};

    const NOW: i64 = 1_800_000_000;

    fn account() -> PlanAccount {
        PlanAccount {
            subject: "sample-subject".into(),
            client_id: "sample-client".into(),
        }
    }

    fn claims() -> Value {
        json!({
            "iss": "https://auth.openai.com",
            "sub": "sample-subject",
            "aud": "https://api.openai.com/v1",
            "client_id": "sample-client",
            "scope": "chatgpt.tokens.use.direct email offline_access openid profile resource.invoke",
            "iat": NOW - 60, "nbf": NOW - 60, "exp": NOW + 3540, "jti": "sample"
        })
    }

    fn token(claims: &Value) -> String {
        let part = |value: &Value| URL_SAFE_NO_PAD.encode(value.to_string());
        format!(
            "{}.{}.c2FtcGxl",
            part(&json!({"alg": "none"})),
            part(claims)
        )
    }

    /// Access that passes every check here and that OpenAI would refuse.
    pub(crate) fn grant() -> Grant {
        Grant::new(token(&claims()), &account(), NOW).unwrap()
    }

    #[test]
    fn api_keys_are_refused_as_separately_billed() {
        for key in ["sk-proj-sample", "sk-sample", " sk-sample", "sk-a.b.c"] {
            let refused = Grant::new(key.into(), &account(), NOW);
            assert_eq!(refused.err(), Some(Error::SeparateBilling), "{key}");
        }
    }

    #[test]
    fn a_grant_must_match_the_confirmed_account_and_plan() {
        assert!(Grant::new(token(&claims()), &account(), NOW).is_ok());
        for (claim, value) in [
            ("iss", json!("https://auth.openai.com.example.test")),
            ("sub", json!("someone-else")),
            ("sub", json!("")),
            ("aud", json!("https://chatgpt.com/backend-api")),
            ("client_id", json!("another-app")),
            ("scope", json!("resource.invoke")),
            (
                "scope",
                json!("resource.invoke chatgpt.tokens.use.directly"),
            ),
            ("nbf", json!(NOW + 1)),
            ("exp", json!("later")),
            ("scope", Value::Null),
        ] {
            let mut changed = claims();
            changed[claim] = value.clone();
            let refused = Grant::new(token(&changed), &account(), NOW);
            assert_eq!(refused.err(), Some(Error::InvalidGrant), "{claim}: {value}");
        }
        let late = Grant::new(token(&claims()), &account(), NOW + 3540);
        assert_eq!(late.err(), Some(Error::Expired));
        // Blank identities never match, even if a token claims to be blank.
        let mut blank = claims();
        blank["sub"] = json!("");
        let nobody = PlanAccount {
            subject: String::new(),
            ..account()
        };
        let refused = Grant::new(token(&blank), &nobody, NOW);
        assert_eq!(refused.err(), Some(Error::InvalidGrant));
    }

    #[test]
    fn malformed_tokens_are_refused() {
        let good = token(&claims());
        for bad in [
            String::new(),
            "not a token".into(),
            "a.b".into(),
            format!("{good}.extra"),
            format!("{good}\r\nX-Other: 1"),
            good.replacen('.', ".=", 1),
            good.rsplit_once('.').unwrap().0.to_owned() + ".",
        ] {
            let refused = Grant::new(bad, &account(), NOW);
            assert_eq!(refused.err(), Some(Error::InvalidGrant));
        }
    }

    #[test]
    fn requests_have_limits_and_are_never_printed() {
        let make = |model: &str, text: String| Request::new(grant(), model, text);
        assert!(make("sample-model", "x".repeat(MAX_TEXT)).is_ok());
        for (model, text) in [
            ("sample-model", "x".repeat(MAX_TEXT + 1)),
            ("sample-model", " \n".into()),
            ("", "Hello".into()),
            ("two words", "Hello".into()),
        ] {
            assert_eq!(make(model, text).err(), Some(Error::InvalidRequest));
        }
        let request = make("sample-model", "private words".into()).unwrap();
        let printed = format!("{request:?} {:?}", request.grant);
        assert_eq!(printed, "Request([redacted]) Grant([redacted])");
    }
}
