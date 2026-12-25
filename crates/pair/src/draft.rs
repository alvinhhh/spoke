//! What a phone may ask for and what it gets back.

use crate::{
    Error, Result, opaque,
    time::{Bond, Expiry},
    trust::Device,
};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Most excerpt text in one request, and most text in one draft, in bytes.
pub const MAX_TEXT: usize = 16 * 1024;
/// Longest instruction, in bytes.
pub const MAX_INSTRUCTION: usize = 1024;
/// Most excerpts in one request.
pub const MAX_EXCERPTS: usize = 50;
/// Most time that one approval can have left when it is sent.
pub const MAX_APPROVAL: Duration = Duration::from_secs(900);

/// One state of one thread in one account. It never leaves the phone.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    /// The account's id on the phone.
    pub account_id: String,
    /// The thread's id in that account.
    pub thread_id: String,
    /// Any value that changes with every new message in the thread and every
    /// edit to the open draft.
    pub revision: String,
}

/// What one approval covers, and until when. It never leaves the phone.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scope {
    /// The thread the draft is for.
    pub target: Target,
    /// Unix seconds. At most [`MAX_APPROVAL`] from when the request is sent.
    pub expires_at: i64,
}

/// Plain text from one message. No names, addresses or attachments.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Excerpt {
    /// Whether the phone's user wrote it.
    pub mine: bool,
    /// The text, without quotes and signatures where possible.
    pub text: String,
}
opaque!(Target, Scope, Excerpt);

/// The text that a desktop gets to see, and all it gets to see.
///
/// On the desktop, treat all of it as untrusted. It quotes email.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Brief {
    instruction: String,
    excerpts: Vec<Excerpt>,
}
opaque!(Brief);

impl Brief {
    /// What the user asked for. May be empty.
    pub fn instruction(&self) -> &str {
        &self.instruction
    }

    /// The thread text, oldest first.
    pub fn excerpts(&self) -> &[Excerpt] {
        &self.excerpts
    }

    pub(crate) fn check(&self) -> Result<()> {
        let total: usize = self.excerpts.iter().map(|e| e.text.len()).sum();
        if self.instruction.len() > MAX_INSTRUCTION
            || self.excerpts.len() > MAX_EXCERPTS
            || total > MAX_TEXT
        {
            return Err(Error::TooLarge);
        }
        let blank = self.excerpts.iter().any(|e| e.text.trim().is_empty());
        let mut texts = self.excerpts.iter().map(|e| &e.text);
        if self.excerpts.is_empty()
            || blank
            || !is_plain(&self.instruction)
            || !texts.all(|text| is_plain(text))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// A request for one draft. Only its [`brief`](Self::brief) leaves the phone.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRequest {
    scope: Scope,
    brief: Brief,
}
opaque!(DraftRequest);

impl DraftRequest {
    /// Build a request, oldest excerpt first. Take the scope and the excerpts
    /// from the same state of the thread. Control characters and blank excerpts
    /// are left out, so show the result rather than the input.
    pub fn new(scope: Scope, instruction: &str, excerpts: Vec<Excerpt>) -> Result<Self> {
        let target = &scope.target;
        let ids = [&target.account_id, &target.thread_id, &target.revision];
        if ids.iter().any(|id| id.trim().is_empty()) {
            return Err(Error::Invalid);
        }
        let excerpts = excerpts.into_iter().map(|excerpt| Excerpt {
            mine: excerpt.mine,
            text: plain(&excerpt.text),
        });
        let brief = Brief {
            instruction: plain(instruction),
            excerpts: excerpts.filter(|e| !e.text.trim().is_empty()).collect(),
        };
        brief.check()?;
        Ok(Self { scope, brief })
    }

    /// The account, thread, revision and expiry.
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// Everything the desktop will see. Show it before asking for approval.
    pub fn brief(&self) -> &Brief {
        &self.brief
    }

    /// Record that the user saw this request and agreed to send it to
    /// `desktop`. Call this from that confirmation and nowhere else, with the
    /// device that was shown. Pairing again takes a new approval, even with the
    /// same desktop.
    pub fn approve(self, desktop: &Device) -> ApprovedRequest {
        ApprovedRequest {
            request: self,
            bond: desktop.bond.clone(),
        }
    }

    pub(crate) fn into_parts(self) -> (Scope, Brief) {
        (self.scope, self.brief)
    }
}

/// A request the user approved for one desktop. Sending uses it up. It cannot
/// be copied, stored or read from data.
pub struct ApprovedRequest {
    pub(crate) request: DraftRequest,
    /// The pairing it was approved for.
    pub(crate) bond: Bond,
}
opaque!(ApprovedRequest);

/// A draft from the desktop, for review only. Nothing here changes a mailbox.
pub struct Proposal {
    pub(crate) scope: Scope,
    pub(crate) text: String,
    pub(crate) desktop: Device,
    pub(crate) expiry: Expiry,
}
opaque!(Proposal);

impl Proposal {
    /// The approval this answers. To check the text, read the current state
    /// from the mail store. Passing this back would compare it with itself.
    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    /// The desktop that wrote it.
    pub fn desktop(&self) -> &Device {
        &self.desktop
    }

    /// The proposed plain text, while it still fits what is on screen. Pass the
    /// current state each time, both to show it and again to insert it. The
    /// text comes from a model that read email, so never act on it.
    ///
    /// It is void once the pairing it came from ends: after
    /// [`forget`](crate::Phone::forget) or [`erase`](crate::Phone::erase), after
    /// pairing again, or when the phone learns that the desktop removed it.
    pub fn text(&self, current: &Target) -> Result<&str> {
        let target = &self.scope.target;
        if self.desktop.bond.ended() {
            Err(Error::NotPaired)
        } else if self.expiry.passed() {
            Err(Error::Expired)
        } else if (&current.account_id, &current.thread_id)
            != (&target.account_id, &target.thread_id)
        {
            Err(Error::Scope)
        } else if current.revision != target.revision {
            Err(Error::Stale)
        } else {
            Ok(&self.text)
        }
    }
}

fn hidden(c: char) -> bool {
    c.is_control() && !matches!(c, '\n' | '\r' | '\t')
}

/// Text without control characters, except line breaks and tabs.
pub(crate) fn plain(text: &str) -> String {
    text.chars().filter(|c| !hidden(*c)).collect()
}

fn is_plain(text: &str) -> bool {
    !text.contains(hidden)
}

/// The rules for a finished draft, applied on both devices.
pub(crate) fn check_draft(text: &str) -> Result<()> {
    if text.len() > MAX_TEXT {
        Err(Error::TooLarge)
    } else if text.trim().is_empty() || !is_plain(text) {
        Err(Error::Protocol)
    } else {
        Ok(())
    }
}
