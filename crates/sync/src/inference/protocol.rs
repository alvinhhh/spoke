use super::endpoint::valid_model;
use super::{Endpoint, Error, Provider, Result};
use serde_json::{Value, json};

const OUTPUT_TOKENS: usize = 4096;

impl Endpoint {
    pub(super) fn payload(&self, system: &str, user: &str) -> Value {
        if self.provider.anthropic() {
            return json!({
                "model": self.model,
                "system": system,
                "messages": [{"role": "user", "content": user}],
                "max_tokens": OUTPUT_TOKENS,
                "stream": false,
            });
        }
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user},
            ],
            "stream": false,
        });
        // Only send storage options for APIs with that parameter. Never retry
        // without the privacy option if a compatible server rejects the request.
        if matches!(self.provider, Provider::Openai | Provider::OpenaiCompatible) {
            body["store"] = false.into();
        }
        let cap = if self.provider == Provider::Openai {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        body[cap] = OUTPUT_TOKENS.into();
        body
    }

    pub(super) fn model_ids(&self, response: &Value) -> Result<Vec<String>> {
        if !response["error"].is_null()
            || !(response["has_more"].is_null() || response["has_more"] == false)
        {
            return Err(Error::Unavailable);
        }
        let data = response["data"].as_array().ok_or(Error::Unavailable)?;
        let local = self.local();
        let mut ids = Vec::new();
        for entry in data {
            let id = entry["id"].as_str().ok_or(Error::Unavailable)?;
            if valid_model(id, local) {
                ids.push(id.to_owned());
            }
        }
        ids.sort_unstable();
        ids.dedup();
        Ok(ids)
    }
}

impl Provider {
    pub(super) fn anthropic(self) -> bool {
        matches!(self, Self::Anthropic | Self::AnthropicCompatible)
    }

    pub(super) fn text(self, response: &Value) -> Result<String> {
        if !response["error"].is_null()
            || response["object"] == "chat.completion.chunk"
            || response["type"] == "error"
            || !response["incomplete_details"].is_null()
            || (!response["status"].is_null() && response["status"] != "completed")
        {
            return Err(Error::Unavailable);
        }
        let text = if self.anthropic() {
            messages_text(response)?
        } else {
            chat_text(response)?
        };
        if text.trim().is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(text)
    }
}

fn chat_text(response: &Value) -> Result<String> {
    let [choice] = response["choices"]
        .as_array()
        .ok_or(Error::Unavailable)?
        .as_slice()
    else {
        return Err(Error::Unavailable);
    };
    let message = &choice["message"];
    if choice["finish_reason"] == "content_filter" || !message["refusal"].is_null() {
        return Err(Error::Denied);
    }
    if choice["finish_reason"] != "stop"
        || message["role"] != "assistant"
        || !choice["error"].is_null()
        || !message["error"].is_null()
        || !choice["delta"].is_null()
        || !message["function_call"].is_null()
        || !message["audio"].is_null()
        || !(message["tool_calls"].is_null()
            || message["tool_calls"].as_array().is_some_and(Vec::is_empty))
    {
        return Err(Error::Unavailable);
    }
    message["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or(Error::Unavailable)
}

fn messages_text(response: &Value) -> Result<String> {
    if response["stop_reason"] == "refusal" {
        return Err(Error::Denied);
    }
    if response["type"] != "message"
        || response["role"] != "assistant"
        || response["stop_reason"] != "end_turn"
    {
        return Err(Error::Unavailable);
    }
    let mut text = String::new();
    for block in response["content"].as_array().ok_or(Error::Unavailable)? {
        if block["type"] != "text" {
            return Err(Error::Unavailable);
        }
        text.push_str(block["text"].as_str().ok_or(Error::Unavailable)?);
    }
    Ok(text)
}
