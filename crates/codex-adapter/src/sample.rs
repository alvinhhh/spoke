//! Synthetic messages in the shape app-server 0.180.0 uses, for tests.

use super::{Request, request};
use serde_json::{Value, json};

pub(crate) const MODEL: &str = "sample-model";
pub(crate) const THREAD: &str = "thread-1";
pub(crate) const TURN: &str = "turn-1";
pub(crate) const REPLY: &str = "Thanks, Mara. Tuesday at 10 works for me.";

/// Every request in order. Only the last holds mail.
pub(crate) const REQUESTS: [&str; 6] = [
    "initialize",
    "account/read",
    "configRequirements/read",
    "config/read",
    "thread/start",
    "turn/start",
];

/// A request with an unusable sample token.
pub(crate) fn request(text: &str) -> Request {
    Request::new(request::tests::grant(), MODEL, text.into()).unwrap()
}

/// The answer that lets the conversation go on.
pub(crate) fn answer(method: &str, home: &str, work: &str) -> Value {
    match method {
        "initialize" => json!({
            "userAgent": "Spoke/0.180.0 (Mac OS 27.0.0; arm64) sample (Spoke; 0.1.0)",
            "codexHome": home,
            "platformFamily": "unix",
            "platformOs": "macos"
        }),
        "account/read" => json!({"account": null, "requiresOpenaiAuth": false, "userId": null}),
        "configRequirements/read" => json!({"requirements": null}),
        "config/read" => json!({
            "config": {
                "model": null,
                "model_provider": "openai_chatgpt_plan",
                "model_providers": {"openai_chatgpt_plan": {
                    "name": "ChatGPT plan",
                    "base_url": "https://api.openai.com/v1",
                    "env_key": "ACCESS_TOKEN",
                    "env_key_instructions": null,
                    "experimental_bearer_token": null,
                    "auth": null,
                    "wire_api": "responses",
                    "query_params": null,
                    "http_headers": null,
                    "env_http_headers": null,
                    "request_max_retries": 0,
                    "stream_max_retries": 0,
                    "requires_openai_auth": false,
                    "supports_websockets": false,
                    "supports_standalone_web_search": false
                }}
            },
            "origins": {},
            "layers": [
                {
                    "name": {"type": "sessionFlags"},
                    "version": "sha256:sample",
                    "config": {"model_provider": "openai_chatgpt_plan"}
                },
                {
                    "name": {"type": "user", "file": format!("{home}/config.toml"), "profile": null},
                    "version": "sha256:sample",
                    "config": {}
                },
                {
                    "name": {"type": "system", "file": "/etc/codex/config.toml"},
                    "version": "sha256:sample",
                    "config": {}
                }
            ]
        }),
        "thread/start" => json!({
            "isolatedDynamicTools": true,
            "thread": thread(work),
            "model": MODEL,
            "modelProvider": "openai_chatgpt_plan",
            "serviceTier": null,
            "disabledPluginIds": [],
            "cwd": work,
            "runtimeWorkspaceRoots": [work],
            "instructionSources": [],
            "approvalPolicy": "never",
            "approvalsReviewer": "user",
            "sandbox": {"type": "readOnly", "networkAccess": false},
            "activePermissionProfile": null,
            "reasoningEffort": null,
            "multiAgentMode": "explicitRequestOnly"
        }),
        "turn/start" => json!({"turn": turn("inProgress", Value::Null)}),
        _ => panic!("no answer for {method}"),
    }
}

fn thread(work: &str) -> Value {
    json!({
        "id": THREAD,
        "sessionId": THREAD,
        "preview": "",
        "ephemeral": true,
        "modelProvider": "openai_chatgpt_plan",
        "createdAt": 1_800_000_000,
        "updatedAt": 1_800_000_000,
        "status": {"type": "idle"},
        "cwd": work,
        "cliVersion": "0.180.0",
        "source": "appServer",
        "turns": []
    })
}

fn turn(status: &str, error: Value) -> Value {
    json!({"id": TURN, "items": [], "itemsView": "notLoaded", "status": status, "error": error})
}

/// What follows the answer to `thread/start`.
pub(crate) fn thread_started(work: &str) -> Value {
    json!({"method": "thread/started", "params": {"thread": thread(work)}})
}

/// What follows `initialized`.
pub(crate) fn remote_control(status: &str) -> Value {
    json!({"method": "remoteControl/status/changed", "params": {
        "status": status, "installationId": "sample", "serverName": "sample"
    }})
}

pub(crate) fn turn_started() -> Value {
    json!({"method": "turn/started", "params": {
        "threadId": THREAD, "turn": turn("inProgress", Value::Null)
    }})
}

/// A notice about an item in the turn, such as `item/completed`.
pub(crate) fn item(method: &str, item: Value) -> Value {
    json!({"method": method, "params": {
        "threadId": THREAD, "turnId": TURN, "item": item,
        "startedAtMs": 1_800_000_000_000_u64, "completedAtMs": 1_800_000_000_000_u64
    }})
}

pub(crate) fn message(text: &str, phase: Value) -> Value {
    json!({"type": "agentMessage", "id": "message-1", "text": text, "phase": phase})
}

pub(crate) fn delta(text: &str) -> Value {
    json!({"method": "item/agentMessage/delta", "params": {
        "threadId": THREAD, "turnId": TURN, "itemId": "message-1", "delta": text
    }})
}

pub(crate) fn turn_completed(status: &str, error: Value) -> Value {
    json!({"method": "turn/completed", "params": {
        "threadId": THREAD, "turn": turn(status, error)
    }})
}

pub(crate) fn status(status: Value) -> Value {
    json!({"method": "thread/status/changed", "params": {"threadId": THREAD, "status": status}})
}

/// Everything after the answer to `turn/start` when the turn fails. The status
/// comes before the reason.
pub(crate) fn failed_turn(error: &Value, retry: bool) -> Vec<Value> {
    vec![
        status(json!({"type": "active", "activeFlags": []})),
        turn_started(),
        status(json!({"type": "systemError"})),
        json!({"method": "error", "params": {
            "threadId": THREAD, "turnId": TURN, "willRetry": retry, "error": error
        }}),
        turn_completed("failed", error.clone()),
    ]
}

/// Everything after the answer to `turn/start`, ending with a complete reply.
pub(crate) fn whole_turn() -> Vec<Value> {
    let user = json!({"type": "userMessage", "id": "user-1", "content": []});
    let reasoning = json!({"type": "reasoning", "id": "reasoning-1", "summary": [], "content": []});
    let tokens = json!({"totalTokens": 9, "inputTokens": 5, "cachedInputTokens": 0,
        "outputTokens": 4, "reasoningOutputTokens": 0});
    vec![
        status(json!({"type": "active", "activeFlags": []})),
        turn_started(),
        item("item/started", user.clone()),
        item("item/completed", user),
        item("item/started", reasoning.clone()),
        json!({"method": "item/reasoning/summaryTextDelta", "params": {
            "threadId": THREAD, "turnId": TURN, "itemId": "reasoning-1",
            "summaryIndex": 0, "delta": "Checking the date"
        }}),
        item("item/completed", reasoning),
        item("item/started", message("", Value::Null)),
        delta(&REPLY[..20]),
        delta(&REPLY[20..]),
        item("item/completed", message(REPLY, json!("final_answer"))),
        json!({"method": "thread/tokenUsage/updated", "params": {
            "threadId": THREAD, "turnId": TURN,
            "tokenUsage": {"total": tokens, "last": tokens, "modelContextWindow": null}
        }}),
        json!({"method": "account/rateLimits/updated", "params": {"rateLimits": {}}}),
        json!({"method": "turn/moderationMetadata", "params": {
            "threadId": THREAD, "turnId": TURN, "metadata": {}
        }}),
        json!({"method": "model/verification", "params": {
            "threadId": THREAD, "turnId": TURN, "verifications": []
        }}),
        status(json!({"type": "idle"})),
        turn_completed("completed", Value::Null),
    ]
}
