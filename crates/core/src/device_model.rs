//! Prepares one request for a model that runs on this device, and takes its text back for review.
//! docs/device-model.md describes the commands. The app runs the model. Nothing here opens a
//! connection, reads mail outside the draft's own conversation, or saves more than the user's
//! choice.
//!
//! Locks are taken in one order: the mailboxes, then `Service::open`. Nothing waits for the
//! mailboxes while it holds `open`, because `forget` may run with them locked.
use super::{Cancel, Engine, Error, Mailbox, Result, check, now, value};
use prompt::{Context, Order, Task};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use spoke_model::{Attachment, Draft, Message};
use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

pub(crate) mod prompt;
pub(crate) mod review;
#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Command {
    Status {
        account_id: String,
    },
    /// Save or withdraw the user's choice for one mailbox.
    Consent {
        account_id: String,
        enabled: bool,
    },
    /// The user asked for text. `draft` is what they see, saved or not.
    Begin {
        account_id: String,
        draft: Draft,
        task: Task,
        instruction: Option<String>,
        #[serde(default)]
        compact: bool,
    },
    /// The model is done. A request takes one answer, even if that answer is refused.
    Finish {
        account_id: String,
        request_id: String,
        draft: Draft,
        text: String,
    },
    /// Recheck the text being edited without accepting it or spending the proposal.
    Preview {
        account_id: String,
        proposal_id: String,
        draft: Draft,
        message: Option<String>,
    },
    /// The user accepted the text. `message` is what they made of it.
    Check {
        account_id: String,
        proposal_id: String,
        draft: Draft,
        message: Option<String>,
    },
    /// End a request or a proposal.
    Cancel {
        account_id: String,
        id: String,
    },
}

/// Where [`Consent`] is saved. The other AI settings have their own place, so neither changes the
/// other.
const CONSENT: &str = "deviceModel";
/// How long the model may take, and how long its text waits for the user.
const WRITING: Duration = Duration::from_secs(300);
const REVIEW: Duration = Duration::from_secs(900);
/// Open requests and proposals of all mailboxes together. The oldest gives way.
const MAX_OPEN: usize = 8;

/// The user's choice for one mailbox. It says what it covers, so it can never be read as consent
/// for a model that runs elsewhere.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Consent {
    account_id: String,
    on_device_only: bool,
}

pub fn enabled(m: &Mailbox) -> Result<bool> {
    // Anything else that is saved there is no consent. The user can give it again.
    let saved = m.get::<Value>(CONSENT)?;
    let consent = saved.and_then(|saved| serde_json::from_value::<Consent>(saved).ok());
    Ok(consent.is_some_and(|c| c.on_device_only && c.account_id == m.account.id))
}

/// The draft on screen, with its conversation as saved now.
pub(crate) struct Live<'a> {
    m: &'a Mailbox,
    draft: &'a Draft,
    pub(crate) saved: Option<Draft>,
    /// Oldest first, without unsent mail.
    pub(crate) messages: Vec<Message>,
    pub(crate) snapshot: [u8; 32],
}

impl<'a> Live<'a> {
    pub(crate) fn load(m: &'a Mailbox, draft: &'a Draft) -> Result<Self> {
        // Fails unless this mailbox made the draft, for this conversation.
        let sender = m.sender(draft)?;
        if m.own_address(&sender).is_none() {
            return Err(Error::WrongAccount);
        }
        let saved = checked_saved_draft(m, draft)?;
        let mut messages = match draft.thread_id.as_deref().map(|id| m.thread(id)) {
            // Emptied since the draft was made.
            None | Some(Err(spoke_store::Error::Unavailable)) => Vec::new(),
            Some(found) => found?,
        };
        // The provider's copy of a draft can turn up in its own conversation.
        if messages.iter().any(|mail| {
            mail.account_id != m.account.id || Some(&mail.thread_id) != draft.thread_id.as_ref()
        }) {
            return Err(Error::WrongAccount);
        }
        messages.retain(|mail| !mail.is_unsent());
        Ok(Self {
            m,
            draft,
            saved,
            snapshot: snapshot(m, &sender, draft, &messages)?,
            messages,
        })
    }

    /// What the user wrote, and the signature and quoted mail that stay below it.
    pub(crate) fn parts(&self) -> (&'a str, &'a str) {
        let message = spoke_ai::message_text(&self.m.account, &self.draft.body);
        self.draft.body.split_at(message.len())
    }

    /// Clients may leave file data out until the last step. Saving such a copy would lose files.
    pub(crate) fn keeps_files(&self) -> bool {
        keeps_files(self.saved.as_ref(), self.draft)
    }
}

/// An editor can be ahead of autosave, but two copies of one revision
/// must agree on every field except files omitted for review.
pub(crate) fn checked_saved_draft(m: &Mailbox, draft: &Draft) -> Result<Option<Draft>> {
    if m.outbox()?.iter().any(|item| item.draft_id == draft.id) {
        return Err(Error::Conflict);
    }
    let saved = m.draft(&draft.id)?;
    if let Some(saved) = &saved {
        let same = saved.body == draft.body
            && saved.formatting == draft.formatting
            && saved.to == draft.to
            && saved.cc == draft.cc
            && saved.bcc == draft.bcc
            && saved.subject == draft.subject
            && saved.send_at == draft.send_at
            && saved.remind_at == draft.remind_at;
        if saved.revision > draft.revision || saved.revision == draft.revision && !same {
            return Err(Error::Conflict);
        }
    }
    Ok(saved)
}

/// A later edit can remove files. An empty placeholder for a saved
/// attachment must never replace its contents.
pub(crate) fn keeps_files(saved: Option<&Draft>, draft: &Draft) -> bool {
    let Some(saved) = saved else { return true };
    if saved.revision == draft.revision {
        return saved.attachments == draft.attachments;
    }
    if draft.attachments.iter().all(|file| !file.data.is_empty()) {
        return true;
    }
    // Consume exact matches first, including genuine zero-byte files. Only
    // leftover empty entries can be placeholders for missing saved contents.
    let mut remaining: Vec<&Attachment> = saved.attachments.iter().collect();
    let mut empty = Vec::new();
    for file in &draft.attachments {
        if let Some(index) = remaining.iter().position(|&old| old == file) {
            remaining.swap_remove(index);
        } else if file.data.is_empty() {
            empty.push(file.name.as_str());
        }
    }
    !remaining
        .iter()
        .any(|file| !file.data.is_empty() && empty.contains(&file.name.as_str()))
}

/// Binds a request to everything it was made from, without keeping any of it. The subject, files
/// and schedule may change during the review. Reading, starring or filing mail changes nothing the
/// model saw, so it doesn't count either.
fn snapshot(m: &Mailbox, sender: &str, draft: &Draft, messages: &[Message]) -> Result<[u8; 32]> {
    let mut digest = Sha256::new();
    let people = (&draft.to, &draft.cc, &draft.bcc);
    let bound = (&draft.id, &draft.thread_id, people, &draft.body);
    serde_json::to_writer(&mut digest, &(&m.generation, &m.account, sender, bound))?;
    for mail in messages {
        let people = (&mail.from, &mail.reply_to, &mail.to, &mail.cc);
        let text = (&mail.subject, &mail.body);
        let usable = (prompt::usable(mail), spoke_sync::body_unavailable(mail));
        serde_json::to_writer(&mut digest, &(&mail.id, mail.at, people, text, usable))?;
    }
    Ok(digest.finalize().into())
}

/// Requests and proposals, in memory only.
#[derive(Default)]
pub struct Service {
    open: Mutex<Vec<Open>>,
}

/// One request or the proposal that came of it. Holds no mail and no draft.
struct Open {
    id: String,
    /// The request this began with, so that ending it also ends what came of it.
    request: String,
    account_id: String,
    draft_id: String,
    revision: i64,
    snapshot: [u8; 32],
    expires_at: i64,
    /// Ends it as well, because the user can set the clock back.
    until: Instant,
    stage: Stage,
}

enum Stage {
    /// The model has the request.
    Writing(Order),
    /// The user has the text.
    Review { message: String, order: Order },
}

impl Open {
    fn new(live: &Live<'_>, request: Option<String>, stage: Stage) -> Self {
        let time = match stage {
            Stage::Writing(_) => WRITING,
            Stage::Review { .. } => REVIEW,
        };
        let id = spoke_store::random_id();
        Self {
            request: request.unwrap_or_else(|| id.clone()),
            id,
            account_id: live.m.account.id.clone(),
            draft_id: live.draft.id.clone(),
            revision: live.draft.revision,
            snapshot: live.snapshot,
            expires_at: now() + time.as_secs() as i64,
            until: Instant::now() + time,
            stage,
        }
    }

    fn over(&self) -> bool {
        now() >= self.expires_at || Instant::now() >= self.until
    }

    /// Whether nothing it was made from has changed, and the draft is no older copy.
    fn fits(&self, live: &Live<'_>) -> bool {
        self.snapshot == live.snapshot && self.revision <= live.draft.revision
    }
}

impl Service {
    pub fn execute(&self, engine: &Engine, command: Command, cancel: &Cancel) -> Result<Value> {
        // Held to the end, also by `cancel`. So a `finish` under way can't leave text behind.
        let state = engine.lock()?;
        check(cancel)?;
        self.open().retain(|o| !o.over());
        let mailbox = |id: &str| {
            let m = state.store.mailbox(id)?;
            if enabled(m)? {
                Ok(m)
            } else {
                Err(Error::Denied)
            }
        };
        match command {
            Command::Status { account_id } => {
                Ok(json!({"enabled": enabled(state.store.mailbox(&account_id)?)?}))
            }
            Command::Consent {
                account_id,
                enabled,
            } => {
                let m = state.store.mailbox(&account_id)?;
                if enabled {
                    let consent = Consent {
                        account_id,
                        on_device_only: true,
                    };
                    m.set(CONSENT, &consent)?;
                } else {
                    m.clear(CONSENT)?;
                    self.forget(&account_id);
                }
                Ok(json!({"enabled": enabled}))
            }
            Command::Begin {
                account_id,
                draft,
                task,
                instruction,
                compact,
            } => {
                let mut order = Order::new(task, instruction.as_deref().unwrap_or_default());
                order.compact = compact;
                self.begin(mailbox(&account_id)?, &draft, order, cancel)
            }
            Command::Finish {
                account_id,
                request_id,
                draft,
                text,
            } => self.finish(mailbox(&account_id)?, &request_id, &draft, &text, cancel),
            Command::Preview {
                account_id,
                proposal_id,
                draft,
                message,
            } => self.preview(
                mailbox(&account_id)?,
                &proposal_id,
                &draft,
                message.as_deref(),
                cancel,
            ),
            Command::Check {
                account_id,
                proposal_id,
                draft,
                message,
            } => self.accept(mailbox(&account_id)?, &proposal_id, draft, message, cancel),
            Command::Cancel { account_id, id } => {
                let ended =
                    |o: &Open| o.account_id == account_id && (o.id == id || o.request == id);
                self.open().retain(|o| !ended(o));
                Ok(Value::Null)
            }
        }
    }

    /// End everything open for one account. Call it when the account is removed. It never waits
    /// for the mailboxes, so the caller may have them locked.
    pub fn forget(&self, account_id: &str) {
        self.open().retain(|o| o.account_id != account_id);
    }

    fn open(&self) -> MutexGuard<'_, Vec<Open>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One per draft. A new request takes the place of what came of an earlier one.
    fn add(&self, new: Open) {
        let mut open = self.open();
        let same = |o: &Open| o.account_id == new.account_id && o.draft_id == new.draft_id;
        open.retain(|o| !same(o));
        if open.len() >= MAX_OPEN {
            open.remove(0);
        }
        open.push(new);
    }

    fn begin(&self, m: &Mailbox, draft: &Draft, order: Order, cancel: &Cancel) -> Result<Value> {
        let live = Live::load(m, draft)?;
        let context = Context::gather(&live, &order)?;
        let (instructions, prompt) = context.device_input(&order);
        let request = Open::new(&live, None, Stage::Writing(order));
        let reply = json!({
            "requestId": request.id,
            "accountId": draft.account_id, "threadId": draft.thread_id,
            "draftId": draft.id, "sources": context.excerpts(),
            "instructions": instructions,
            "prompt": prompt,
            "sourceIds": context.sources,
            "omitted": context.omitted,
            "withheld": context.withheld,
            "shortened": context.shortened,
            "expiresAt": request.expires_at,
        });
        check(cancel)?;
        self.add(request);
        Ok(reply)
    }

    fn finish(
        &self,
        m: &Mailbox,
        request_id: &str,
        draft: &Draft,
        text: &str,
        cancel: &Cancel,
    ) -> Result<Value> {
        // Taken out first, so a second answer finds nothing, whatever becomes of this one.
        let request = {
            let mut open = self.open();
            let mine = |o: &Open| o.id == request_id && o.account_id == m.account.id;
            let at = open
                .iter()
                .position(|o| mine(o) && matches!(o.stage, Stage::Writing(_)))
                .ok_or(Error::Unavailable)?;
            open.remove(at)
        };
        let live = Live::load(m, draft)?;
        if !request.fits(&live) {
            return Err(Error::Conflict);
        }
        let Stage::Writing(order) = request.stage else {
            return Err(Error::Unavailable);
        };
        let mut message = review::clean(text, &m.account, &order.marker).ok_or(Error::Invalid)?;
        // The same mail as in the request, because nothing has changed since.
        let context = Context::gather(&live, &order)?;
        // Windows AI can mark generated text anywhere, even in the middle of a price.
        // Review the visible words, then keep one mark without carrying arbitrary hidden text.
        const WINDOWS_AI_MARK: &str = "\u{200b}\u{034f}\u{2060}\u{200b}";
        let warnings = review::warnings(&message, &context, &order, !draft.attachments.is_empty());
        if text.contains(WINDOWS_AI_MARK) {
            message.push_str(WINDOWS_AI_MARK);
        }
        let proposal = Open::new(
            &live,
            Some(request.id),
            Stage::Review {
                message: message.clone(),
                order,
            },
        );
        let reply = json!({
            "proposalId": proposal.id,
            "text": review::place(&message, live.parts().1),
            "message": message,
            "sourceIds": context.sources,
            "revision": draft.revision,
            "expiresAt": proposal.expires_at,
            "warnings": warnings,
        });
        check(cancel)?;
        self.add(proposal);
        Ok(reply)
    }

    fn preview(
        &self,
        m: &Mailbox,
        proposal_id: &str,
        draft: &Draft,
        message: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let mut open = self.open();
        let mine = |o: &Open| o.id == proposal_id && o.account_id == m.account.id;
        let found = open.iter().position(mine).ok_or(Error::Unavailable)?;
        if !matches!(open[found].stage, Stage::Review { .. }) {
            return Err(Error::Unavailable);
        }
        let live = Live::load(m, draft).and_then(|live| {
            open[found]
                .fits(&live)
                .then_some(live)
                .ok_or(Error::Conflict)
        });
        if matches!(live, Err(Error::Conflict)) {
            open.remove(found);
        }
        let live = live?;
        let Stage::Review {
            message: proposed,
            order,
        } = &open[found].stage
        else {
            return Err(Error::Unavailable);
        };
        let context = Context::gather(&live, order)?;
        // A client may pass the whole body. Its kept signature and quoted mail
        // are not claims made by the edited reply.
        let message = spoke_ai::message_text(&m.account, message.unwrap_or(proposed));
        let message = prompt::visible(message, true);
        let warnings = review::warnings(&message, &context, order, !draft.attachments.is_empty());
        check(cancel)?;
        Ok(json!({"warnings": warnings}))
    }

    /// The whole draft with the accepted text, for the app to save. Spends the proposal.
    fn accept(
        &self,
        m: &Mailbox,
        proposal_id: &str,
        draft: Draft,
        message: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let mut open = self.open();
        let mine = |o: &Open| o.id == proposal_id && o.account_id == m.account.id;
        let found = open.iter().position(mine).ok_or(Error::Unavailable)?;
        let Stage::Review {
            message: proposed, ..
        } = &open[found].stage
        else {
            return Err(Error::Unavailable);
        };
        let message = message.unwrap_or_else(|| proposed.clone());
        let live = Live::load(m, &draft).and_then(|live| {
            let fits = open[found].fits(&live) && live.keeps_files();
            fits.then_some(live).ok_or(Error::Conflict)
        });
        // The text no longer fits. After any other trouble the user can try again.
        if matches!(live, Err(Error::Conflict)) {
            open.remove(found);
        }
        let kept = live?.parts().1;
        let body = review::place(&message, kept);
        if body.trim() == kept.trim() {
            // Nothing is no answer, with or without a signature below it.
            return Err(Error::Invalid);
        }
        let revision = draft.revision.checked_add(1).ok_or(Error::Conflict)?;
        let updated = value(&Draft {
            revision,
            ..draft.with_body(body)
        })?;
        check(cancel)?;
        open.remove(found);
        Ok(updated)
    }
}
