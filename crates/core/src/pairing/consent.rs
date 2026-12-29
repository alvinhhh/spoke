//! Keep the connections and consent decisions here. The UI gets short-lived handles.
use super::{Cancel, Command, Error, Open, Result, Session};
use crate::device_model::prompt::{Context, INSTRUCTIONS, Order, Quote, Task, visible};
use serde_json::{Value, json};
use spoke_pair::{
    Brief, Device, Incoming, Invitation, MAX_DEVICES, MAX_INVITATION, PendingDesktop, PendingDraft,
    PendingPhone,
};
use spoke_store::random_id;
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(super) struct Prompts(Vec<(String, Prompt)>);

enum Prompt {
    Desktop(Box<PendingDesktop>, Option<Device>),
    Phone(Box<PendingPhone>),
    // Keep cancellation reachable while approve waits for the other user.
    Approving(Cancel),
    ApprovingDesktop(Cancel, Value),
    Draft(Box<PendingDraft>, Option<Writing>),
}

struct Writing {
    id: String,
    marker: String,
}

impl Prompts {
    pub(super) fn prune(&mut self) {
        self.0.retain_mut(|(_, prompt)| match prompt {
            Prompt::Desktop(p, _) => p.check().is_ok(),
            Prompt::Phone(p) => p.check().is_ok(),
            Prompt::Approving(cancel) => !cancel.load(Ordering::Acquire),
            // Reserve the slot until approve has finished, even on decline.
            Prompt::ApprovingDesktop(..) => true,
            Prompt::Draft(p, _) => p.check().is_ok(),
        });
    }

    pub(super) fn approving_desktop(&self) -> bool {
        self.0
            .iter()
            .any(|(_, prompt)| matches!(prompt, Prompt::ApprovingDesktop(..)))
    }

    pub(super) fn stop_listening(&mut self) {
        self.cancel_phones();
        self.0.clear();
    }

    fn cancel_phones(&mut self) {
        self.0.retain(|(_, prompt)| match prompt {
            Prompt::Approving(cancel) => {
                cancel.store(true, Ordering::Release);
                false
            }
            Prompt::Phone(_) => false,
            _ => true,
        });
    }

    fn index(&self, id: &str) -> Result<usize> {
        self.0
            .iter()
            .position(|(key, _)| key == id)
            .ok_or(Error::Conflict)
    }

    fn add(&mut self, prompt: Prompt) {
        self.0.push((random_id(), prompt));
    }

    fn views(&self) -> Vec<Value> {
        self.0.iter().filter_map(|(id, p)| p.view(id)).collect()
    }
}

impl Prompt {
    fn view(&self, id: &str) -> Option<Value> {
        Some(match self {
            Self::Desktop(p, replaces) => json!({
                "promptId": id, "kind": "desktop", "name": p.name(),
                "code": p.code(), "replaces": replaces,
            }),
            Self::Phone(p) => json!({
                "promptId": id, "kind": "phone", "name": p.name(), "replaces": p.replaces(),
            }),
            Self::Draft(p, writing) => json!({
                "promptId": id, "kind": "draft", "device": p.device(),
                "brief": p.brief(), "writing": writing.is_some(),
            }),
            Self::Approving(_) => return None,
            Self::ApprovingDesktop(flag, view) => {
                return (!flag.load(Ordering::Acquire)).then(|| view.clone());
            }
        })
    }
}

impl Session {
    fn poll(&self, open: &mut Open) -> Value {
        let Open {
            listener, prompts, ..
        } = open;
        if let Some(listener) = listener {
            if !listener.is_running() {
                prompts.stop_listening();
            }
            // Bound work even if workers keep filling the queue during this poll.
            for _ in 0..=MAX_DEVICES {
                let Some(incoming) = listener.take() else {
                    break;
                };
                let prompt = match incoming {
                    Incoming::Phone(p) => Prompt::Phone(Box::new(p)),
                    Incoming::Draft(p) => Prompt::Draft(Box::new(p), None),
                    _ => continue,
                };
                prompts.add(prompt);
            }
        }
        // A later request can have superseded one already on screen.
        prompts.prune();
        prompts.0.truncate(MAX_DEVICES + 1);
        let mut status = self.status(open);
        status["prompts"] = Value::Array(open.prompts.views());
        status
    }

    pub(super) fn prompt(
        &self,
        engine: &super::Engine,
        command: Command,
        cancel: &Cancel,
    ) -> Result<Value> {
        use Command::*;
        // Take the store lock before the session, only when changing computers.
        let mail = matches!(command, ApproveDesktop { .. })
            .then(|| engine.lock())
            .transpose()?;
        let mut open = self.open(cancel)?;
        match command {
            Invite | CancelInvite => {
                if !super::DESKTOP {
                    return Err(Error::Unavailable);
                }
                let host = self.peer.host()?;
                host.cancel_invitation();
                open.prompts.cancel_phones();
                if matches!(command, CancelInvite) {
                    return Ok(Value::Null);
                }
                let listener = open
                    .listener
                    .as_ref()
                    .filter(|l| l.is_running())
                    .ok_or(Error::Unavailable)?;
                let invitation = host.invite(listener.address(), MAX_INVITATION)?;
                drop(open);
                let qr = invitation.qr()?;
                let rows: Vec<String> = (0..qr.size())
                    .map(|y| {
                        (0..qr.size())
                            .map(|x| if qr.is_dark(x, y) { '1' } else { '0' })
                            .collect()
                    })
                    .collect();
                Ok(json!({"rows":rows, "expiresAt":invitation.expires_at()}))
            }
            Scan { invitation } => {
                let phone = self.peer.phone()?;
                open.prompts.prune();
                if !open.prompts.0.is_empty() {
                    return Err(Error::Conflict);
                }
                drop(open);
                let pending = phone.pair(Invitation::parse(&invitation)?, cancel)?;
                let mut open = self.open(cancel)?;
                if !open.prompts.0.is_empty() {
                    return Err(Error::Conflict);
                }
                // Approval must name exactly the desktop shown to the user.
                let replaces = pending.replaces();
                open.prompts
                    .add(Prompt::Desktop(Box::new(pending), replaces));
                open.prompts.views().pop().ok_or(Error::Internal)
            }
            Poll => Ok(self.poll(&mut open)),
            ApprovePhone { prompt_id, code } => {
                let index = open.prompts.index(&prompt_id)?;
                let slot = &mut open.prompts.0[index].1;
                let pending = std::mem::replace(slot, Prompt::Approving(cancel.clone()));
                let Prompt::Phone(mut phone) = pending else {
                    *slot = pending;
                    return Err(Error::Conflict);
                };
                drop(open);
                let result = phone.approve(&code, cancel);
                // Cleanup can race a decline, poll, or pause. The protocol's
                // result is authoritative even if the prompt has disappeared.
                let mut open = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(index) = open.prompts.index(&prompt_id) {
                    if matches!(
                        result,
                        Err(spoke_pair::Error::Code | spoke_pair::Error::Invalid)
                    ) && !cancel.load(Ordering::Acquire)
                    {
                        open.prompts.0[index].1 = Prompt::Phone(phone);
                    } else {
                        open.prompts.0.remove(index);
                    }
                }
                Ok(serde_json::to_value(result?)?)
            }
            ApproveDesktop { prompt_id } => {
                let index = open.prompts.index(&prompt_id)?;
                self.peer.phone()?;
                let slot = &mut open.prompts.0[index].1;
                if !matches!(slot, Prompt::Desktop(..)) {
                    return Err(Error::Conflict);
                }
                let view = slot.view(&prompt_id).ok_or(Error::Internal)?;
                // Clear grants before a change can reach disk. Do not hold the mail
                // lock while the desktop user types the confirmation code.
                mail.ok_or(Error::Internal)?
                    .store
                    .clear_pairing_permissions()?;
                let waiting = Prompt::ApprovingDesktop(cancel.clone(), view);
                let Prompt::Desktop(p, replaces) = std::mem::replace(slot, waiting) else {
                    return Err(Error::Internal);
                };
                open.writing = Default::default();
                drop(open);
                let result = p.approve(replaces.as_ref(), cancel);
                let mut open = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(index) = open.prompts.index(&prompt_id) {
                    open.prompts.0.remove(index);
                }
                if result.is_ok() {
                    open.writing = Default::default();
                }
                Ok(serde_json::to_value(result?)?)
            }
            Decline { prompt_id } => {
                let index = open.prompts.index(&prompt_id)?;
                if let Prompt::ApprovingDesktop(flag, _) = &open.prompts.0[index].1 {
                    flag.store(true, Ordering::Release);
                    return Ok(Value::Null);
                }
                let (_, prompt) = open.prompts.0.remove(index);
                drop(open);
                match prompt {
                    Prompt::Desktop(p, _) => p.decline(),
                    Prompt::Phone(p) => p.decline(),
                    Prompt::Approving(flag) | Prompt::ApprovingDesktop(flag, _) => {
                        flag.store(true, Ordering::Release)
                    }
                    Prompt::Draft(p, _) => p.decline(),
                }
                Ok(Value::Null)
            }
            BeginWriting { prompt_id } => {
                if !super::DESKTOP {
                    return Err(Error::Unavailable);
                }
                let index = open.prompts.index(&prompt_id)?;
                let Prompt::Draft(p, writing @ None) = &mut open.prompts.0[index].1 else {
                    return Err(Error::Conflict);
                };
                p.check()?;
                let id = random_id();
                let order = Order::new(Task::Write, p.brief().instruction());
                let prompt = model_prompt(p.brief(), &order);
                *writing = Some(Writing {
                    id: id.clone(),
                    marker: order.marker,
                });
                Ok(json!({
                    "writingId": id, "instructions": INSTRUCTIONS, "prompt": prompt,
                }))
            }
            FinishWriting {
                prompt_id,
                writing_id,
                text,
            } => {
                let index = open.prompts.index(&prompt_id)?;
                let entry = open.prompts.0.remove(index);
                let (p, marker) = match entry {
                    (_, Prompt::Draft(p, Some(w))) if w.id == writing_id => (p, w.marker),
                    other => {
                        open.prompts.0.insert(index, other);
                        return Err(Error::Conflict);
                    }
                };
                drop(open);
                // approve rechecks expiry, connection and pairing before returning any text.
                p.approve(cancel, |_, _| {
                    // Only the desktop knows the delimiter used in this prompt.
                    Some(
                        visible(&text, true)
                            .lines()
                            .filter(|line| !line.contains(&marker))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                })?;
                Ok(Value::Null)
            }
            _ => Err(Error::Invalid),
        }
    }
}

fn model_prompt(brief: &Brief, order: &Order) -> String {
    let context = Context {
        mail: brief
            .excerpts()
            .iter()
            .map(|excerpt| Quote {
                own: excerpt.mine,
                text: visible(&excerpt.text, false).trim().into(),
            })
            .collect(),
        ..Context::default()
    };
    context.prompt(order)
}
