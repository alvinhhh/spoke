//! Codex settings passed at launch, and the check that they took effect.

use serde_json::{Value, json};

pub(super) const PROVIDER: &str = "openai_chatgpt_plan";

/// Added to the documented command in [`spoke_ai::codex::ARGS`].
pub(super) const EXTRA_ARGS: &[&str] = &[
    // Exit on a setting this Codex does not know. Otherwise it would start
    // with its defaults, which drop the plan provider.
    "--strict-config",
    // One approval is at most one model request. The feature retries lost
    // connections without limit, whatever the two counts say.
    "-c",
    "model_providers.openai_chatgpt_plan.request_max_retries=0",
    "-c",
    "model_providers.openai_chatgpt_plan.stream_max_retries=0",
    "-c",
    "features.unbounded_connection_retries=false",
    // Codex refuses an isolated thread if this turns off a mandatory hook.
    "-c",
    "features.hooks=false",
    // Plugins update themselves in the background.
    "-c",
    "features.plugins=false",
    // Isolation already removes tools. These make that true twice.
    "-c",
    "features.apps=false",
    "-c",
    "features.shell_tool=false",
    "-c",
    "features.unified_exec=false",
    "-c",
    "features.shell_snapshot=false",
    "-c",
    "web_search=\"disabled\"",
    // Neither read nor keep credentials, history or usage data.
    "-c",
    "cli_auth_credentials_store=\"ephemeral\"",
    "-c",
    "history.persistence=\"none\"",
    "-c",
    "analytics.enabled=false",
    "-c",
    "feedback.enabled=false",
    "-c",
    "features.statsig_gates=false",
];

/// The plan provider exactly as launched.
fn provider() -> Value {
    json!({
        "name": "ChatGPT plan",
        "base_url": "https://api.openai.com/v1",
        "env_key": "ACCESS_TOKEN",
        "wire_api": "responses",
        "requires_openai_auth": false,
        "supports_websockets": false,
        "request_max_retries": 0,
        "stream_max_retries": 0,
    })
}

/// Whether Codex reports that provider and nothing more. Other addresses,
/// headers, credentials and credential commands must all be unset.
pub(super) fn is_provider(reported: &Value) -> bool {
    let expected = provider();
    let (Some(expected), Some(reported)) = (expected.as_object(), reported.as_object()) else {
        return false;
    };
    expected
        .iter()
        .all(|(key, value)| reported.get(key) == Some(value))
        && reported.iter().all(|(key, value)| {
            expected.contains_key(key) || value.is_null() || *value == Value::Bool(false)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use spoke_ai::codex::ARGS;

    #[test]
    fn the_checked_provider_is_the_launched_one() {
        let prefix = format!("model_providers.{PROVIDER}.");
        let launched: Value = [ARGS, EXTRA_ARGS]
            .concat()
            .iter()
            .filter_map(|arg| arg.strip_prefix(&prefix)?.split_once('='))
            .map(|(key, value)| (key.to_owned(), serde_json::from_str(value).unwrap()))
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_eq!(launched, provider());
        assert!(ARGS.contains(&format!("model_provider=\"{PROVIDER}\"").as_str()));
    }

    #[test]
    fn a_changed_or_extended_provider_is_noticed() {
        assert!(is_provider(&provider()));
        let mut padded = provider();
        padded["http_headers"] = Value::Null;
        padded["supports_standalone_web_search"] = json!(false);
        assert!(is_provider(&padded));
        for (key, value) in [
            ("base_url", json!("https://api.openai.com/v1/")),
            ("env_key", json!("OPENAI_API_KEY")),
            ("requires_openai_auth", json!(true)),
            ("stream_max_retries", json!(5)),
            ("request_max_retries", Value::Null),
            ("experimental_bearer_token", json!("sample")),
            ("http_headers", json!({"OpenAI-Organization": "sample"})),
            ("env_http_headers", json!({})),
            ("auth", json!({"command": "sample"})),
        ] {
            let mut changed = provider();
            changed[key] = value;
            assert!(!is_provider(&changed), "{key}");
        }
        assert!(!is_provider(&Value::Null));
    }
}
