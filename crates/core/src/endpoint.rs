//! One provider request for one reviewed draft. See docs/endpoints.md.
use super::{Cancel, Engine, Error, Mailbox, Result, check, now, value};
use crate::device_model::{
    Live,
    prompt::{Context, INSTRUCTIONS, Order, Task},
    review,
};
use pending::{Pending, Stage, Ticket};
use route::{Backend, Network, Route};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spoke_model::{Account, Draft, Provider};
use spoke_sync::inference::Endpoint;
use zeroize::Zeroizing;

mod pending;
mod route;
#[cfg(test)]
mod tests;

// The user confirms the external account's data settings for this review.
// Mailbox setup, earlier approvals and an absent flag never provide this consent.
pub(crate) fn confirm_processing(account: &Account, confirm_no_training: bool) -> Result<()> {
    if !account.sample && account.provider == Provider::Gmail && !confirm_no_training {
        return Err(Error::Denied);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    account_id: String,
    #[serde(flatten)]
    action: Action,
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Action {
    Status,
    Inspect {
        endpoint: Endpoint,
    },
    Setup {
        endpoint: Endpoint,
        confirm_cloud: bool,
        confirm_billing: bool,
    },
    Disconnect,
    Discover {
        endpoint: Endpoint,
        endpoint_id: String,
        #[serde(default, deserialize_with = "ephemeral_key")]
        api_key: Zeroizing<String>,
        confirm_cloud: bool,
        confirm_billing: bool,
    },
    Preview {
        endpoint_id: String,
        draft: Draft,
        task: Task,
        instruction: Option<String>,
    },
    Submit {
        endpoint_id: String,
        request_id: String,
        draft: Draft,
        #[serde(default, deserialize_with = "ephemeral_key")]
        api_key: Zeroizing<String>,
        confirm_cloud: bool,
        confirm_billing: bool,
        #[serde(default)]
        confirm_no_training: bool,
    },
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    PreviewPlan {
        model: String,
        draft: Draft,
        task: Task,
        instruction: Option<String>,
    },
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    SubmitPlan {
        request_id: String,
        draft: Draft,
        confirm_cloud: bool,
        confirm_billing: bool,
        #[serde(default)]
        confirm_no_training: bool,
    },
    Check {
        proposal_id: String,
        draft: Draft,
        message: Option<String>,
    },
    Cancel {
        id: String,
    },
}

fn ephemeral_key<'de, D: Deserializer<'de>>(
    d: D,
) -> std::result::Result<Zeroizing<String>, D::Error> {
    String::deserialize(d).map(Zeroizing::new)
}

#[derive(Default)]
pub struct Service {
    pending: Pending,
}

/// The device model already binds the mailbox generation, sending identity and usable thread
/// content. Add the entire draft, exact provider revisions and the selected model here.
fn current<'a>(
    m: &'a Mailbox,
    draft: &'a Draft,
    route: &impl serde::Serialize,
) -> Result<(Live<'a>, [u8; 32])> {
    let live = Live::load(m, draft)?;
    if !live.keeps_files()
        || live
            .saved
            .as_ref()
            .is_some_and(|s| s.revision == draft.revision && s != draft)
    {
        return Err(Error::Conflict);
    }
    let mut hash = Sha256::new();
    serde_json::to_writer(&mut hash, &(route, live.snapshot, draft))?;
    for mail in &live.messages {
        serde_json::to_writer(&mut hash, &(&mail.id, &mail.revision))?;
    }
    Ok((live, hash.finalize().into()))
}

fn content(prompt: &str) -> [u8; 32] {
    Sha256::new()
        .chain_update(INSTRUCTIONS)
        .chain_update(prompt)
        .finalize()
        .into()
}

impl Service {
    pub fn execute(&self, engine: &Engine, command: Command, cancel: &Cancel) -> Result<Value> {
        self.run(engine, command, cancel, &Network)
    }

    /// Called while removing a mailbox, under the engine lock.
    pub fn forget(&self, account_id: &str) {
        self.pending.cancel(account_id, None);
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    pub(super) fn cancel_plan(&self, account_id: &str) {
        self.pending.cancel_plan(account_id);
    }

    fn run(
        &self,
        engine: &Engine,
        command: Command,
        cancel: &Cancel,
        backend: &impl Backend,
    ) -> Result<Value> {
        let Command { account_id, action } = command;
        let state = engine.lock()?;
        check(cancel)?;
        let m = state.store.mailbox(&account_id)?;
        match action {
            Action::Status => Route::status(m, None),
            Action::Inspect { endpoint } => {
                let candidate = Route::new(m, endpoint.validated_for_discovery()?)?;
                Route::status(m, Some(&candidate))
            }
            Action::Setup {
                endpoint,
                confirm_cloud,
                confirm_billing,
            } => {
                let route = Route::new(m, endpoint.validated()?)?;
                route.confirm(m, confirm_cloud, confirm_billing)?;
                route.save(m)?;
                self.forget(&account_id);
                Route::status(m, None)
            }
            Action::Disconnect => {
                self.forget(&account_id);
                Route::clear(m)?;
                Route::status(m, None)
            }
            Action::Discover {
                endpoint,
                endpoint_id,
                api_key,
                confirm_cloud,
                confirm_billing,
            } => {
                let route = Route::new(m, endpoint.validated_for_discovery()?)?;
                route.confirm(m, confirm_cloud, confirm_billing)?;
                route.verify(&endpoint_id)?;
                drop(state);
                let models = backend.models(&route.endpoint, api_key, cancel)?;
                let state = engine.lock()?;
                check(cancel)?;
                let m = state.store.mailbox(&account_id)?;
                route.confirm(m, confirm_cloud, confirm_billing)?;
                Route::new(m, route.endpoint)?.verify(&endpoint_id)?;
                Ok(json!({"endpointId": endpoint_id, "models": models}))
            }
            Action::Preview {
                endpoint_id,
                draft,
                task,
                instruction,
            } => {
                let route = Route::selected(m)?;
                route.verify(&endpoint_id)?;
                let (ticket, mut reply) = preview(m, &draft, task, instruction, &route)?;
                reply["loopback"] = route.endpoint.local().into();
                reply["endpoint"] = value(&route.endpoint)?;
                reply["endpointId"] = endpoint_id.into();
                check(cancel)?;
                self.pending.add(ticket);
                Ok(reply)
            }
            Action::Submit {
                endpoint_id,
                request_id,
                draft,
                api_key,
                confirm_cloud,
                confirm_billing,
                confirm_no_training,
            } => {
                let mut ticket = self.spend(&account_id, &request_id)?;
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                if ticket.plan.is_some() {
                    return Err(Error::Denied);
                }
                let route = Route::selected(m)?;
                route.confirm(m, confirm_cloud, confirm_billing)?;
                route.verify(&endpoint_id)?;
                if !route.endpoint.local() {
                    confirm_processing(&m.account, confirm_no_training)?;
                }
                let (order, prompt) = start(&mut ticket, m, &draft, &route, cancel)?;
                self.pending.add(ticket);
                drop(state);
                let result = backend.call(&route.endpoint, api_key, INSTRUCTIONS, &prompt, cancel);
                self.finish(engine, &draft, &request_id, order, result, cancel)
            }
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            Action::PreviewPlan {
                model,
                draft,
                task,
                instruction,
            } => {
                let route = std::sync::Arc::new(crate::chatgpt::mail::Route::load(m, &model)?);
                let (mut ticket, mut reply) =
                    preview(m, &draft, task, instruction, route.as_ref())?;
                // Reserve this draft before opening the credential store. A newer request or
                // sign-out can then revoke the reservation while preparation is in progress.
                let id = ticket.id.clone();
                ticket.plan = Some(Box::new(pending::PlanRequest {
                    route: route.clone(),
                    preview: None,
                }));
                let prompt = reply["prompt"].as_str().ok_or(Error::Internal)?;
                self.pending.add(ticket);
                drop(state);
                let prepared = route.prepare(engine, &account_id, cancel, INSTRUCTIONS, prompt);
                let state = engine.lock()?;
                let mut ticket = self.spend(&account_id, &id)?;
                check(cancel)?;
                let (approved_text, identity) = prepared?;
                ticket.current(state.store.mailbox(&account_id)?, &draft)?;
                ticket.plan.as_mut().ok_or(Error::Internal)?.preview = Some(approved_text);
                reply["service"] = "chatgpt".into();
                reply["model"] = model.into();
                reply["identity"] = identity;
                reply["cost"] = crate::chatgpt::COST.into();
                self.pending.add(ticket);
                Ok(reply)
            }
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            Action::SubmitPlan {
                request_id,
                draft,
                confirm_cloud,
                confirm_billing,
                confirm_no_training,
            } => {
                let mut ticket = self.spend(&account_id, &request_id)?;
                if !confirm_cloud || !confirm_billing {
                    return Err(Error::Denied);
                }
                confirm_processing(&m.account, confirm_no_training)?;
                let plan = ticket.plan.as_mut().ok_or(Error::Denied)?;
                let route = plan.route.clone();
                route.verify(m)?;
                let approved = plan.preview.take().ok_or(Error::Unavailable)?;
                let (order, _) = start(&mut ticket, m, &draft, route.as_ref(), cancel)?;
                self.pending.add(ticket);
                drop(state);
                let result = route.submit(engine, &account_id, cancel, approved);
                self.finish(engine, &draft, &request_id, order, result, cancel)
            }
            Action::Check {
                proposal_id,
                draft,
                message,
            } => {
                let ticket = self
                    .pending
                    .take(&account_id, &proposal_id, |s| matches!(s, Stage::Review(_)))?;
                let live = ticket.current(m, &draft)?;
                let Stage::Review(proposed) = ticket.stage else {
                    return Err(Error::Unavailable);
                };
                let kept = live.parts().1;
                let body = review::place(&message.unwrap_or(proposed), kept);
                if body.trim() == kept.trim() {
                    return Err(Error::Invalid);
                }
                let revision = draft.revision.checked_add(1).ok_or(Error::Conflict)?;
                check(cancel)?;
                value(&Draft {
                    body,
                    revision,
                    ..draft
                })
            }
            Action::Cancel { id } => {
                self.pending.cancel(&account_id, Some(&id));
                Ok(Value::Null)
            }
        }
    }

    // Spend the approval even if validation or the request fails. A second submission
    // cannot take the in-flight marker. Cancel, setup and disconnect can revoke it.
    fn spend(&self, account: &str, request: &str) -> Result<Ticket> {
        self.pending
            .take(account, request, |s| matches!(s, Stage::Preview(..)))
    }

    fn finish(
        &self,
        engine: &Engine,
        draft: &Draft,
        request_id: &str,
        order: Order,
        result: Result<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let account_id = &draft.account_id;
        let state = engine.lock()?;
        let running = self
            .pending
            .take(account_id, request_id, |s| matches!(s, Stage::Calling(_)));
        check(cancel)?;
        let mut ticket = running?;
        let text = result?;
        let m = state.store.mailbox(account_id)?;
        let live = ticket.current(m, draft)?;
        let message = review::clean(&text, &m.account, &order.marker).ok_or(Error::Invalid)?;
        let context = Context::gather(&live, &order)?;
        let warnings = review::warnings(&message, &context, &order, !draft.attachments.is_empty());
        ticket.review(message.clone());
        let reply = json!({
            "proposalId": ticket.id, "expiresAt": ticket.expires,
            "text": review::place(&message, live.parts().1), "message": message,
            "sourceIds": context.sources, "revision": draft.revision, "warnings": warnings,
        });
        check(cancel)?;
        self.pending.add(ticket);
        Ok(reply)
    }
}

fn preview(
    m: &Mailbox,
    draft: &Draft,
    task: Task,
    instruction: Option<String>,
    route: &impl serde::Serialize,
) -> Result<(Ticket, Value)> {
    let (live, snapshot) = current(m, draft, route)?;
    let order = Order::new(task, instruction.as_deref().unwrap_or_default());
    let context = Context::gather(&live, &order)?;
    let prompt = context.prompt(&order);
    let ticket = Ticket::preview(draft, snapshot, order, &prompt);
    let reply = json!({
        "accountId": draft.account_id, "threadId": draft.thread_id,
        "draftId": draft.id, "sources": context.excerpts(),
        "requestId": ticket.id, "expiresAt": ticket.expires,
        "instructions": INSTRUCTIONS, "prompt": prompt,
        "sourceIds": context.sources, "omitted": context.omitted,
        "withheld": context.withheld, "shortened": context.shortened,
    });

    Ok((ticket, reply))
}

fn start(
    ticket: &mut Ticket,
    m: &Mailbox,
    draft: &Draft,
    route: &impl serde::Serialize,
    cancel: &Cancel,
) -> Result<(Order, String)> {
    let (order, digest) = ticket.start(cancel)?;
    let (live, snapshot) = current(m, draft, route)?;
    ticket.verify(snapshot)?;
    let prompt = Context::gather(&live, &order)?.prompt(&order);
    if digest != content(&prompt) {
        return Err(Error::Conflict);
    }
    check(cancel)?;
    Ok((order, prompt))
}
