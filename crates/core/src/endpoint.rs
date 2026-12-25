//! One provider request for one reviewed draft. See docs/endpoints.md.
use super::{Cancel, Engine, Error, Mailbox, Result, check, now, value};
use crate::device_model::{
    Live,
    prompt::{Context, INSTRUCTIONS, Order, Task},
    review,
};
use pending::{Pending, Stage, Ticket};
use route::{Backend, Network, Route, confirm};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spoke_model::Draft;
use spoke_sync::inference::Endpoint;
use zeroize::Zeroizing;

mod pending;
mod route;
#[cfg(test)]
mod tests;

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
fn current<'a>(m: &'a Mailbox, draft: &'a Draft, route: &Route) -> Result<(Live<'a>, [u8; 32])> {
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
                confirm(m, confirm_cloud, confirm_billing)?;
                Route::new(m, endpoint.validated()?)?.save(m)?;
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
                confirm(m, confirm_cloud, confirm_billing)?;
                let route = Route::new(m, endpoint.validated_for_discovery()?)?;
                route.verify(&endpoint_id)?;
                drop(state);
                let models = backend.models(&route.endpoint, api_key, cancel)?;
                let state = engine.lock()?;
                check(cancel)?;
                let m = state.store.mailbox(&account_id)?;
                confirm(m, confirm_cloud, confirm_billing)?;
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
                let (live, snapshot) = current(m, &draft, &route)?;
                let order = Order::new(task, instruction.as_deref().unwrap_or_default());
                let context = Context::gather(&live, &order)?;
                let prompt = context.prompt(&order);
                let ticket = Ticket::preview(&draft, snapshot, order, &prompt);
                // Keep the review attached to the exact reduced quotes. Looking
                // the IDs up again could expose newer or withheld text.
                let sources: Vec<_> = context
                    .sources
                    .iter()
                    .zip(&context.mail)
                    .map(|(id, quote)| json!({"id": id, "own": quote.own, "text": quote.text}))
                    .collect();
                let reply = json!({
                    "accountId": draft.account_id, "threadId": draft.thread_id,
                    "draftId": draft.id, "sources": sources,
                    "requestId": ticket.id, "expiresAt": ticket.expires,
                    "endpoint": route.endpoint, "endpointId": endpoint_id,
                    "loopback": route.endpoint.local(),
                    "instructions": INSTRUCTIONS, "prompt": prompt,
                    "sourceIds": context.sources, "omitted": context.omitted,
                    "withheld": context.withheld, "shortened": context.shortened,
                });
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
            } => {
                // Spend the approval even when validation or the call fails. A concurrent submit
                // cannot take the in-flight marker. Cancel, setup and disconnect can revoke it.
                let mut ticket = self.pending.take(&account_id, &request_id, |s| {
                    matches!(s, Stage::Preview(..))
                })?;
                confirm(m, confirm_cloud, confirm_billing)?;
                let route = Route::selected(m)?;
                route.verify(&endpoint_id)?;
                let (order, digest) = ticket.start(cancel)?;
                let prompt = {
                    let (live, snapshot) = current(m, &draft, &route)?;
                    let prompt = Context::gather(&live, &order)?.prompt(&order);
                    ticket.verify(snapshot)?;
                    if digest != content(&prompt) {
                        return Err(Error::Conflict);
                    }
                    prompt
                };
                check(cancel)?;
                self.pending.add(ticket);
                drop(state);
                let result = backend.call(&route.endpoint, api_key, INSTRUCTIONS, &prompt, cancel);

                let state = engine.lock()?;
                let running = self
                    .pending
                    .take(&account_id, &request_id, |s| matches!(s, Stage::Calling(_)));
                check(cancel)?;
                let mut ticket = running?;
                let text = result?;
                let m = state.store.mailbox(&account_id)?;
                let (live, snapshot) = current(m, &draft, &Route::selected(m)?)?;
                ticket.verify(snapshot)?;
                let message =
                    review::clean(&text, &m.account, &order.marker).ok_or(Error::Invalid)?;
                let context = Context::gather(&live, &order)?;
                let warnings =
                    review::warnings(&message, &context, &order, !draft.attachments.is_empty());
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
            Action::Check {
                proposal_id,
                draft,
                message,
            } => {
                let ticket = self
                    .pending
                    .take(&account_id, &proposal_id, |s| matches!(s, Stage::Review(_)))?;
                let (live, snapshot) = current(m, &draft, &Route::selected(m)?)?;
                ticket.verify(snapshot)?;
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
}
