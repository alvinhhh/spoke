//! Whether local Codex can be offered, its launch arguments, and a single-use,
//! synthetic app-server transcript. No child-process launcher.
//! Read-only sandboxing alone cannot prevent file reads or tool invocation.
//! `crates/codex-adapter` holds the real transport, which stays off for the
//! reasons in [`availability`]. See `docs/local-codex.md`.
use super::*;
use serde_json::{Value, json};

/// Something Spoke requires that Codex app-server cannot confirm.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub enum Blocker {
    /// Given a plan token, app-server names neither the account nor who pays.
    AccountAndBilling,
    /// A saved Codex sign-in comes with the settings, instructions, tools and
    /// history kept beside it.
    SavedSession,
    /// The only switch that removes tools and instructions is experimental.
    ExperimentalIsolation,
    /// App-server does not report the processes it starts itself.
    ProcessActivity,
}

/// Whether local Codex can be used, for display in settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    /// True only when nothing is blocking. No setting overrides it.
    pub available: bool,
    pub blockers: &'static [Blocker],
    /// One sentence for the user.
    pub reason: &'static str,
    /// What to offer instead, as a separate choice with its own consent.
    /// Never switch to it automatically.
    pub instead: Route,
}

pub const fn availability() -> Availability {
    Availability {
        available: false,
        blockers: &[
            Blocker::AccountAndBilling,
            Blocker::SavedSession,
            Blocker::ExperimentalIsolation,
            Blocker::ProcessActivity,
        ],
        reason: "Codex on this computer can't confirm which account pays, or that your mail stays separate from its tools and settings.",
        instead: Route::ChatGptPlan,
    }
}

pub const ARGS: &[&str] = &[
    "app-server",
    "--listen",
    "stdio://",
    "-c",
    "model_provider=\"openai_chatgpt_plan\"",
    "-c",
    "model_providers.openai_chatgpt_plan.name=\"ChatGPT plan\"",
    "-c",
    "model_providers.openai_chatgpt_plan.base_url=\"https://api.openai.com/v1\"",
    "-c",
    "model_providers.openai_chatgpt_plan.env_key=\"ACCESS_TOKEN\"",
    "-c",
    "model_providers.openai_chatgpt_plan.wire_api=\"responses\"",
    "-c",
    "model_providers.openai_chatgpt_plan.requires_openai_auth=false",
    "-c",
    "model_providers.openai_chatgpt_plan.supports_websockets=false",
];

#[derive(Debug, PartialEq)]
pub enum Step {
    Write(Vec<Value>),
    Wait,
    Complete(String),
}

enum State {
    Initializing,
    Starting,
    WaitingForTurn,
    Streaming,
    Closed,
}

pub struct Session {
    state: State,
    model: String,
    thread: String,
    turn: String,
    output: String,
}

impl Session {
    pub fn initialize(model: &plan::Model) -> (Self, Value) {
        let request = json!({"method":"initialize","id":1,"params":{"clientInfo":{
            "name":"Spoke","title":"Spoke","version":env!("CARGO_PKG_VERSION")}}});
        (
            Self {
                state: State::Initializing,
                model: model.slug.clone(),
                thread: String::new(),
                turn: String::new(),
                output: String::new(),
            },
            request,
        )
    }

    /// Consume one decoded JSONL frame. Abort permanently on unexpected
    /// requests, tool events, wrong IDs, failed turns or transport errors.
    pub fn receive(&mut self, frame: &Value) -> Result<Step> {
        use State::*;
        let prior = std::mem::replace(&mut self.state, Closed);
        if frame.get("error").is_some() {
            return Err(Error::Interrupted);
        }
        let id = frame["id"].as_u64();
        let method = frame["method"].as_str();
        let params = &frame["params"];
        let result = &frame["result"];
        if frame.get("id").is_some() && method.is_some() {
            return Err(Error::Denied);
        }
        match prior {
            Initializing if id == Some(1) && result.is_object() => {
                self.state = Starting;
                Ok(Step::Write(vec![
                    json!({"method":"initialized"}),
                    json!({
                    "method":"thread/start","id":2,"params":{"model":self.model,
                    "ephemeral":true,"approvalPolicy":"never","sandbox":"read-only",
                    "modelProvider":"openai_chatgpt_plan"}}),
                ]))
            }
            Starting
                if id == Some(2)
                    && result["thread"]["ephemeral"] == true
                    && result["model"] == self.model
                    && result["modelProvider"] == "openai_chatgpt_plan" =>
            {
                self.thread = nonempty(&result["thread"]["id"])?;
                self.state = WaitingForTurn;
                Ok(Step::Write(vec![
                    json!({"method":"turn/start","id":3,"params":{"threadId":self.thread,
                    "input":[{"type":"text","text":"Reply with OK."}]}}),
                ]))
            }
            WaitingForTurn if id == Some(3) => {
                self.turn = nonempty(&result["turn"]["id"])?;
                self.state = Streaming;
                Ok(Step::Wait)
            }
            Streaming if params["threadId"] == self.thread => {
                match method {
                    Some("item/agentMessage/delta") if params["turnId"] == self.turn => {
                        let delta = params["delta"].as_str().ok_or(Error::Protocol)?;
                        if self.output.len() + delta.len() > 32768 {
                            return Err(Error::Limited);
                        }
                        self.output.push_str(delta);
                    }
                    Some("turn/completed") if params["turn"]["id"] == self.turn => {
                        if params["turn"]["status"] != "completed" || self.output.trim().is_empty()
                        {
                            return Err(Error::Interrupted);
                        }
                        return Ok(Step::Complete(std::mem::take(&mut self.output)));
                    }
                    Some("turn/started") if params["turn"]["id"] == self.turn => {}
                    Some("item/started" | "item/completed")
                        if params["turnId"] == self.turn
                            && matches!(
                                params["item"]["type"].as_str(),
                                Some("agentMessage" | "userMessage" | "reasoning")
                            ) => {}
                    _ => return Err(Error::Denied),
                }
                self.state = Streaming;
                Ok(Step::Wait)
            }
            _ => Err(Error::Protocol),
        }
    }
}

fn nonempty(value: &Value) -> Result<String> {
    value
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or(Error::Protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_until_nothing_blocks_and_never_a_fallback() {
        let codex = availability();
        assert_eq!(codex.available, codex.blockers.is_empty());
        assert_eq!(codex.instead, Route::ChatGptPlan);
        assert_eq!(
            serde_json::to_value(codex).unwrap(),
            json!({
                "available": false,
                "blockers": [
                    "accountAndBilling",
                    "savedSession",
                    "experimentalIsolation",
                    "processActivity"
                ],
                "reason": codex.reason,
                "instead": "chatGptPlan"
            })
        );
        // Neither choosing Codex nor its suggested alternative enables a route.
        let account: Account = serde_json::from_value(json!({
            "id": "sample", "provider": "gmail", "email": "", "name": "",
            "aliases": [], "signature": "", "sample": true
        }))
        .unwrap();
        for route in [Route::Codex, codex.instead] {
            let mut settings = Settings::new(&account.id);
            settings.route = route;
            assert_eq!(settings.check(&account), Err(Error::Unavailable));
            assert_eq!(settings.route, route);
        }
    }
}
