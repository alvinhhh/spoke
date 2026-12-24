//! Offline codecs for the public ChatGPT plan flow. No HTTP client, token
//! storage, sign-in launch, or mail input. Identity verification belongs to
//! the native OAuth component, never to the callback query.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use url::Url;

pub const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
pub const RESOURCE: &str = "https://api.openai.com/v1";
pub const MODELS: &str = "https://api.openai.com/v1/models";
pub const RESPONSES: &str = "https://api.openai.com/v1/responses";
const DYNAMIC: &str = "dynamic_agent_client";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

pub struct Attempt {
    pub url: Url,
    state: String,
    verifier: String,
    nonce: String,
    callback: String,
    returning: Option<String>,
    account: String,
}

pub struct Exchange {
    pub account: String,
    pub nonce: String,
    pub client_id: String,
    pub form: String,
}

impl Attempt {
    pub fn new(account: &str, host_id: &str, port: u16, returning: Option<&str>) -> Result<Self> {
        if account.trim().is_empty()
            || host_id.trim().is_empty()
            || port == 0
            || returning.is_some_and(|s| s == DYNAMIC || s.trim().is_empty())
        {
            return Err(Error::Denied);
        }
        let random = || URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let (state, verifier, nonce) = (random(), random(), random());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let callback = format!("http://127.0.0.1:{port}/auth/callback");
        let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize")
            .map_err(|_| Error::Protocol)?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", returning.unwrap_or(DYNAMIC)),
            ("ext_agent_host_id", host_id),
            ("response_type", "code"),
            ("redirect_uri", &callback),
            ("resource", RESOURCE),
            ("scope", SCOPES),
            ("nonce", &nonce),
            ("state", &state),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if returning.is_none() {
            url.query_pairs_mut()
                .append_pair("agent_name_hint", "Spoke");
        }
        Ok(Self {
            url,
            state,
            verifier,
            nonce,
            callback,
            returning: returning.map(str::to_owned),
            account: account.into(),
        })
    }

    pub fn callback(self, active: &str, uri: &str) -> Result<Exchange> {
        let url = Url::parse(uri).map_err(|_| Error::Protocol)?;
        if active != self.account
            || url.fragment().is_some()
            || uri.split_once('?').map(|v| v.0) != Some(&self.callback)
        {
            return Err(Error::Denied);
        }
        let mut params = std::collections::HashMap::new();
        for (key, val) in url.query_pairs() {
            if params.insert(key, val).is_some() {
                return Err(Error::Denied);
            }
        }
        if params.get("state").map(|s| s.as_ref()) != Some(&self.state)
            || params.contains_key("error")
        {
            return Err(Error::Denied);
        }
        let code = params
            .get("code")
            .filter(|s| !s.trim().is_empty())
            .ok_or(Error::Denied)?;
        let client_id = params
            .get("client_id")
            .map(|s| s.as_ref())
            .or(self.returning.as_deref())
            .ok_or(Error::Denied)?;
        if client_id.trim().is_empty()
            || client_id == DYNAMIC
            || self
                .returning
                .as_deref()
                .is_some_and(|old| old != client_id)
        {
            return Err(Error::Denied);
        }
        let form = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "authorization_code"),
                ("client_id", client_id),
                ("code", code),
                ("redirect_uri", &self.callback),
                ("resource", RESOURCE),
                ("code_verifier", &self.verifier),
            ])
            .finish();
        Ok(Exchange {
            form,
            nonce: self.nonce,
            account: self.account,
            client_id: client_id.into(),
        })
    }
}

/// Check the granted token scopes only after native JWT and registration
/// validation. A successful check by itself never authorizes a mail request.
pub fn check_grant(scopes: &str, expires_at: i64, now: i64) -> Result<()> {
    if expires_at <= now {
        return Err(Error::Expired);
    }
    if !["resource.invoke", "chatgpt.tokens.use.direct"]
        .iter()
        .all(|required| scopes.split_ascii_whitespace().any(|s| s == *required))
    {
        return Err(Error::Denied);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub slug: String,
    pub display_name: String,
}

pub fn catalog(response: &Value) -> Result<Vec<Model>> {
    response["models"]
        .as_array()
        .ok_or(Error::Protocol)?
        .iter()
        .filter(|m| m["visibility"] == "list")
        .map(|value| {
            let m: Model = serde_json::from_value(value.clone()).map_err(|_| Error::Protocol)?;
            if m.slug.trim().is_empty() || m.display_name.trim().is_empty() {
                return Err(Error::Protocol);
            }
            Ok(m)
        })
        .collect()
}

/// Synthetic entitlement probe shape only. No recipient or message parameter.
pub fn probe(model: &Model) -> Value {
    json!({"model":model.slug,"input":[{"role":"user","content":"Reply with OK."}],
        "stream":true,"store":false,"tools":[]})
}

#[derive(Default)]
pub struct Stream {
    text: String,
    terminal: bool,
    response_id: Option<String>,
}

impl Stream {
    /// Pass decoded SSE event data in order. Only the final value may be used
    /// for review. Dropping the stream discards all provisional text.
    pub fn event(&mut self, event: &Value) -> Result<Option<String>> {
        if self.terminal {
            return Err(Error::Interrupted);
        }
        self.terminal = true;
        let kind = event["type"].as_str().ok_or(Error::Protocol)?;
        let response = &event["response"];
        if let Some(id) = response["id"].as_str() {
            if self.response_id.as_ref().is_some_and(|v| v != id) {
                return Err(Error::Scope);
            }
            self.response_id = Some(id.into());
        }
        match kind {
            "response.created"
            | "response.in_progress"
            | "response.output_text.done"
            | "response.content_part.added"
            | "response.content_part.done" => {}
            "response.output_item.added" | "response.output_item.done"
                if matches!(
                    event["item"]["type"].as_str(),
                    Some("message" | "reasoning")
                ) => {}
            "response.output_text.delta" => {
                let delta = event["delta"].as_str().ok_or(Error::Protocol)?;
                if self.text.len() + delta.len() > 32768 {
                    return Err(Error::Limited);
                }
                self.text.push_str(delta);
            }
            "response.completed"
                if response["status"] == "completed"
                    && self.response_id.is_some()
                    && !self.text.trim().is_empty() =>
            {
                return Ok(Some(std::mem::take(&mut self.text)));
            }
            "response.failed" | "error" => {
                self.text.clear();
                return Err(
                    match response["error"]["code"]
                        .as_str()
                        .or_else(|| event["code"].as_str())
                    {
                        Some(
                            "subscription_sharing_usage_limit_exceeded" | "rate_limit_exceeded",
                        ) => Error::Limited,
                        Some("subscription_sharing_usage_unavailable") => Error::Unavailable,
                        Some("invalid_token" | "token_expired") => Error::Expired,
                        _ => Error::Interrupted,
                    },
                );
            }
            _ => return Err(Error::Interrupted),
        }
        self.terminal = false;
        Ok(None)
    }
    pub fn preview(&self) -> &str {
        if self.terminal { "" } else { &self.text }
    }
}
