//! Only the brief crosses to the desktop. Each step spends its own handle.
//! Earlier handles remain useful only to dismiss the whole request.
use super::{Cancel, Command, Draft, Engine, Error, Result, Session, Value, check, guard, json};
use crate::{
    device_model::{
        Live,
        prompt::{Context, Order, Task},
        review,
    },
    now, value,
};
use sha2::{Digest, Sha256};
use spoke_pair::{
    ApprovedRequest, Device, DraftRequest, Excerpt, MAX_APPROVAL, Proposal, Scope, Target,
};
use spoke_store::{Store, random_id};
use std::{sync::atomic::Ordering, time::Instant};

const MAX_OPEN: usize = 8;

#[derive(Default)]
pub(super) struct Requests(Vec<Request>);

struct Request {
    draft_id: String,
    scope: Scope,
    until: Instant,
    handles: Vec<String>,
    stage: Stage,
}

enum Stage {
    Preview(DraftRequest, Device),
    Approved(ApprovedRequest, Order),
    Waiting(Cancel),
    Review(Proposal, String),
}

impl Request {
    fn recheck<'a>(&self, store: &'a Store, draft: &'a Draft) -> Result<(Live<'a>, Target)> {
        let (live, target) = current(store, &self.scope.target.account_id, draft)?;
        if target != self.scope.target {
            return Err(Error::Conflict);
        }
        if self.expired() {
            return Err(Error::Unavailable);
        }
        Ok((live, target))
    }

    fn expired(&self) -> bool {
        now() >= self.scope.expires_at || Instant::now() >= self.until
    }

    fn stop(&self) {
        if let Stage::Waiting(cancel) = &self.stage {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl Requests {
    fn discard(&mut self, ends: impl Fn(&Request) -> bool) {
        self.0.retain(|r| {
            if r.expired() || ends(r) {
                r.stop();
                return false;
            }
            true
        });
    }

    pub(super) fn forget(&mut self, account: &str) {
        self.discard(|r| r.scope.target.account_id == account);
    }

    fn add(&mut self, request: Request) -> Result<()> {
        if request.expired() {
            return Err(Error::Unavailable);
        }
        self.discard(|r| {
            r.scope.target.account_id == request.scope.target.account_id
                && r.draft_id == request.draft_id
        });
        if self.0.len() >= MAX_OPEN {
            self.0.remove(0).stop();
        }
        self.0.push(request);
        Ok(())
    }

    fn take(&mut self, account: &str, handle: &str, stage: fn(&Stage) -> bool) -> Result<Request> {
        self.discard(|_| false);
        let index = self
            .0
            .iter()
            .position(|r| {
                r.scope.target.account_id == account
                    && r.handles.last().is_some_and(|id| id == handle)
                    && stage(&r.stage)
            })
            .ok_or(Error::Unavailable)?;
        Ok(self.0.remove(index))
    }
}

// The snapshot includes sender, recipients, thread content and mailbox generation.
// Also bind the exact draft and its saved copy. Synced read, star and folder
// changes don't affect the text the user approved.
fn current<'a>(store: &'a Store, account: &str, draft: &'a Draft) -> Result<(Live<'a>, Target)> {
    let m = store.mailbox(account)?;
    if !store.pairing_permission(account)? {
        return Err(Error::Denied);
    }
    let live = Live::load(m, draft)?;
    if !live.keeps_files() {
        return Err(Error::Conflict);
    }
    let thread_id = draft.thread_id.clone().ok_or(Error::Invalid)?;
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, &(live.snapshot, draft, &live.saved))?;
    let target = Target {
        account_id: m.account.id.clone(),
        thread_id,
        revision: format!("{:x}", digest.finalize()),
    };
    Ok((live, target))
}

impl Session {
    pub(super) fn write(
        &self,
        engine: &Engine,
        command: Command,
        cancel: &Cancel,
    ) -> Result<Value> {
        let phone = self.peer.phone()?;
        // Serializes local transitions, including dismissal. Leave a cancellable
        // slot and release both locks before connecting or waiting for text.
        let state = engine.lock()?;
        check(cancel)?;
        let take = |account: &str, id: &str, stage: fn(&Stage) -> bool| {
            self.open(cancel)?.writing.take(account, id, stage)
        };
        match command {
            Command::Dismiss { account_id, handle } => {
                self.open(cancel)?.writing.discard(|r| {
                    r.scope.target.account_id == account_id && r.handles.contains(&handle)
                });
                Ok(Value::Null)
            }
            Command::Prepare {
                account_id,
                draft,
                instruction,
            } => {
                let (live, target) = current(&state.store, &account_id, &draft)?;
                let order = Order::new(Task::Write, &instruction);
                let context = Context::gather(&live, &order)?;
                let excerpts = context
                    .mail
                    .into_iter()
                    .map(|q| Excerpt {
                        mine: q.own,
                        text: q.text,
                    })
                    .collect();
                let until = Instant::now() + MAX_APPROVAL;
                let expires_at = now() + MAX_APPROVAL.as_secs() as i64;
                let scope = Scope { target, expires_at };
                let request = DraftRequest::new(scope.clone(), &order.instruction, excerpts)?;
                let id = random_id();
                let mut open = self.open(cancel)?;
                let device = phone.desktop().ok_or(spoke_pair::Error::NotPaired)?;
                let reply = json!({
                    "requestId": id,
                    "device": device,
                    "brief": request.brief(),
                    "expiresAt": expires_at,
                });
                open.writing.add(Request {
                    draft_id: draft.id,
                    scope,
                    until,
                    handles: vec![id],
                    stage: Stage::Preview(request, device),
                })?;
                Ok(reply)
            }
            Command::ApproveRequest {
                account_id,
                draft,
                request_id,
            } => {
                let mut request = take(&account_id, &request_id, |s| {
                    matches!(s, Stage::Preview(..))
                })?;
                request.recheck(&state.store, &draft)?;
                let Stage::Preview(preview, mut device) = request.stage else {
                    return Err(Error::Unavailable);
                };
                let mut open = self.open(cancel)?;
                let desktop = phone.desktop().ok_or(spoke_pair::Error::NotPaired)?;
                // A reachability check can change last_seen without changing the pairing.
                device.last_seen = desktop.last_seen;
                if device != desktop {
                    return Err(Error::Conflict);
                }
                let order = Order::new(Task::Write, preview.brief().instruction());
                request.stage = Stage::Approved(preview.approve(&device), order);
                let id = random_id();
                request.handles.push(id.clone());
                open.writing.add(request)?;
                Ok(json!({"approvalId": id}))
            }
            Command::SendRequest {
                account_id,
                draft,
                approval_id,
            } => {
                let mut request = take(&account_id, &approval_id, |s| {
                    matches!(s, Stage::Approved(..))
                })?;
                request.recheck(&state.store, &draft)?;
                let Stage::Approved(approved, order) = request.stage else {
                    return Err(Error::Unavailable);
                };
                request.stage = Stage::Waiting(cancel.clone());
                self.open(cancel)?.writing.add(request)?;
                drop(state);

                let result = phone
                    .send(approved, cancel)
                    .and_then(|waiting| waiting.wait(cancel));

                let state = engine.lock()?;
                // Even a cancelled or failed call must spend the approval.
                let pending = guard(&self.state)?
                    .writing
                    .take(&account_id, &approval_id, |s| {
                        matches!(s, Stage::Waiting(_))
                    });
                check(cancel)?;
                let mut request = pending?;
                let proposal = result?;
                let m = state.store.mailbox(&account_id)?;
                let (live, target) = request.recheck(&state.store, &draft)?;
                let message = review::clean(proposal.text(&target)?, &m.account, &order.marker)
                    .ok_or(Error::Invalid)?;
                let context = Context::gather(&live, &order)?;
                let warnings =
                    review::warnings(&message, &context, &order, !draft.attachments.is_empty());
                let id = random_id();
                let reply = json!({
                    "proposalId": id,
                    "message": message,
                    "text": review::place(&message, live.parts().1),
                    "sourceIds": context.sources,
                    "warnings": warnings,
                    "expiresAt": request.scope.expires_at,
                });
                let mut open = self.open(cancel)?;
                proposal.text(&target)?;
                request.stage = Stage::Review(proposal, message);
                request.handles.push(id);
                open.writing.add(request)?;
                Ok(reply)
            }
            Command::Apply {
                account_id,
                mut draft,
                proposal_id,
                message,
            } => {
                let request = take(&account_id, &proposal_id, |s| {
                    matches!(s, Stage::Review(..))
                })?;
                let (live, target) = request.recheck(&state.store, &draft)?;
                let Stage::Review(proposal, proposed) = &request.stage else {
                    return Err(Error::Unavailable);
                };
                let kept = live.parts().1;
                let body = review::place(message.as_deref().unwrap_or(proposed), kept);
                if body.trim() == kept.trim() {
                    return Err(Error::Invalid);
                }
                draft.body = body;
                draft.revision = draft.revision.checked_add(1).ok_or(Error::Conflict)?;
                let updated = value(&draft)?;
                let _open = self.open(cancel)?;
                if request.expired() {
                    return Err(Error::Unavailable);
                }
                proposal.text(&target)?;
                Ok(updated)
            }
            _ => Err(Error::Unavailable),
        }
    }
}
