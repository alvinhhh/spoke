//! Lends one approved conversation to a Claude Code session the user runs themselves, and
//! brings back proposed text for review. It never starts Claude Code, signs in or sends mail.
//! Connected Gmail mailboxes are refused.
//!
//! The app embeds [`Host`]. Claude Code starts the `spoke-handoff` program, which speaks MCP on
//! stdio and reaches the host over a channel only this OS user can open. README.md covers the
//! setup, what the approval must tell the user, and the limits.
mod connector;
mod host;
mod ipc;
mod wire;

pub use connector::connect;
pub use host::Host;
pub use spoke_ai::{
    Route, Settings,
    mcp::{Excerpt, Shared},
};

use serde::{Deserialize, Serialize};
use spoke_ai::mcp::{Current, Scope};
use spoke_model::{Account, Draft, Message};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// How long an approval stays open, used or not.
pub const TTL: Duration = Duration::from_secs(300);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    /// `Unavailable` for a connected Gmail mailbox, `Empty` if nothing may be shared,
    /// `Limited` if it is too long, `Stale` if anything changed since the preview.
    #[error(transparent)]
    Refused(#[from] spoke_ai::Error),
    #[error("Another handoff is still open")]
    Busy,
    #[error("This device can't open a private channel for Claude Code")]
    Channel,
}

pub type Result<T> = std::result::Result<T, Error>;

/// The app's side of the contract. Both methods run on the host's own thread with no host lock
/// held, so they may take the app's locks.
pub trait App: Send + Sync + 'static {
    /// Current records for an approved draft, or `None` if any are gone, which ends the approval.
    /// Called before text is shared and again before a draft is accepted. Read the saved records.
    /// Do not answer from the values given to [`Host::approve`].
    fn live(&self, target: &Target) -> Option<Live>;

    /// [`Host::status`] may have changed without the app asking.
    fn changed(&self) {}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub account_id: String,
    pub thread_id: String,
    pub draft_id: String,
}

/// Records as they are now. The host reduces them itself, so pass the whole thread.
#[derive(Clone)]
pub struct Live {
    pub settings: Settings,
    pub account: Account,
    /// Address the draft will be sent from.
    pub sender: String,
    pub messages: Vec<Message>,
    pub draft: Draft,
}

impl Live {
    fn scope(&self, only: Option<&[String]>) -> spoke_ai::Result<Scope> {
        let current = Current {
            settings: &self.settings,
            account: &self.account,
            messages: &self.messages,
            draft: &self.draft,
            now: unix_now(),
        };
        Scope::new(&current, &self.sender, only)
    }
}

/// What the user is asked to approve. Show all of it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// Pass this to [`Host::approve`].
    pub id: u64,
    pub target: Target,
    /// Address of the account that owns the conversation.
    pub account: String,
    /// Address the reply would be sent from.
    pub sender: String,
    /// The draft's To, then Cc. "recipient N" in `shared` counts through this list.
    pub recipients: Vec<String>,
    /// All mail content the session will receive.
    pub shared: Shared,
    /// The message behind each entry in `shared`.
    pub message_ids: Vec<String>,
    /// Messages in the thread that stay in the app.
    pub omitted: usize,
    /// Lines left out because they look like credentials.
    pub withheld: usize,
    /// What the user gives their session so it can read this approval, and no other. New for every
    /// preview. Left out for a sample mailbox. Show it only to the user and never save or log it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read_code: Option<String>,
}

/// Text to show beside the user's draft. It serializes like the app's other suggestions.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proposal {
    /// The whole body for review. It keeps the signature and history of the user's draft.
    pub text: String,
    /// Only what the session wrote.
    pub message: String,
    pub source_ids: Vec<String>,
    /// Draft revision the user approved.
    pub revision: i64,
    pub expires_at: i64,
    #[serde(skip)]
    grant: host::Grant,
}

impl Proposal {
    /// Call this when the user accepts the text, before changing the draft. It fails if the
    /// account, sending address, recipients, conversation or draft text changed.
    pub fn check(&self, live: &Live) -> Result<()> {
        if unix_now() >= self.expires_at {
            return Err(spoke_ai::Error::Expired.into());
        }
        self.grant.check(live, Scope::fits)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    Idle,
    /// Approved. No session has read it yet.
    Waiting,
    /// A session has the text and may return one draft.
    Read,
    /// A draft is waiting for [`Host::take`].
    Proposed,
    Revoked,
    Expired,
    /// The account, thread or draft changed, or is gone.
    Stale,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    /// A session received the text. Ending the approval does not take it back.
    pub read: bool,
    /// Whole seconds until the approval ends.
    pub expires_in: u64,
    pub target: Option<Target>,
}

/// The command that adds the connector to Claude Code. Show it for the user to run, and never run
/// it for them. `None` if the path is relative or a shell could misread it.
pub fn setup_command(connector: &Path) -> Option<String> {
    let path = connector.to_str().filter(|_| connector.is_absolute())?;
    let special = |c: char| c.is_control() || "\"$`%!".contains(c) || c == '\\' && !cfg!(windows);
    (!path.contains(special))
        .then(|| format!("claude mcp add --transport stdio spoke -- \"{path}\""))
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}
