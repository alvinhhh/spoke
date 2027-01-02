//! Values exchanged by the provider adapters, encrypted store and native clients.
//! Identifiers are opaque and unique only within a mailbox. Dates are UTC Unix seconds.
use serde::{Deserialize, Serialize};

mod embedded;
mod formatting;
pub use embedded::{EMBEDDED_IMAGE_START, EmbeddedImages, MAX_EMBEDDED_IMAGE_BYTES};
pub use formatting::{DraftAlignment, DraftFont, DraftFormat};

/// A larger message can still be indexed by envelope and fetched on demand.
pub const MAX_BODY_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_ATTACHMENT_COUNT: usize = 256;
pub const MAX_BODY_RUNS: usize = 1024;

/// What requested the latest image. A proxy can obscure the original device.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoadSource {
    Unknown,
    Phone,
    Tablet,
    Computer,
    Proxy,
    Scanner,
    Agent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Gmail,
    Graph,
    Imap,
    Pop3,
}
impl Provider {
    /// Mailboxes authenticated directly at an incoming and an outgoing server.
    pub const fn is_standard(self) -> bool {
        matches!(self, Self::Imap | Self::Pop3)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub provider: Provider,
    pub email: String,
    pub name: String,
    pub aliases: Vec<String>,
    pub signature: String,
    pub sample: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub data: String,
}

/// Non-overlapping ranges in the displayed body, measured in UTF-16 code units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyRun {
    pub start: u32,
    pub length: u32,
    /// Combined flags for bold (1), italic (2), code (4), heading (8) and quote (16).
    pub style: u8,
}

/// Placement within the decoded message body. URLs stay in the encrypted
/// message payload. Clients request a picture by position and message version.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyImage {
    /// UTF-16 code units, as in BodyRun.
    pub offset: u32,
    pub alt: String,
    pub source: ImageSource,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ImageSource {
    Attachment(usize),
    Remote(String),
}

impl std::fmt::Debug for ImageSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Attachment(index) => f.debug_tuple("Attachment").field(index).finish(),
            Self::Remote(_) => f.write_str("Remote"),
        }
    }
}

/// Mail apps recognized from X-Mailer or User-Agent. Other values are not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SendingApp {
    Claude,
    ChatGpt,
    Codex,
    AppleMail,
    Outlook,
    Thunderbird,
}

pub mod reader_links;

/// Increment when changes to the reader can recover previously lost content.
pub const READER_HTML_VERSION: u16 = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Message {
    pub account_id: String,
    pub id: String,
    pub thread_id: String,
    pub internet_id: String,
    pub in_reply_to: String,
    pub references: Vec<String>,
    pub from: String,
    pub sender_name: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub reply_to: String,
    pub subject: String,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_runs: Vec<BodyRun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub body_images: Vec<BodyImage>,
    #[serde(skip)]
    pub embedded_images: EmbeddedImages,
    /// Inert presentation rebuilt from the HTML alternative. The canonical body
    /// remains the source for replies, indexing and message comparisons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader_html: Option<String>,
    /// HTTPS candidates referenced by number in the presentation. Readers
    /// receive only the destinations eligible for their native review sheet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub html_targets: Vec<String>,
    /// Absent in older, text-only cache entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html_version: Option<u16>,
    /// The HTML was present but would have displaced a body or file on its page.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub html_deferred: bool,
    /// Older cached messages may have image counts but no placement information.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub images_scanned: bool,
    pub at: i64,
    pub unread: bool,
    pub starred: bool,
    pub folder: String,
    pub labels: Vec<String>,
    pub attachments: Vec<Attachment>,
    /// Includes the hidden or suspicious images excluded from body_images.
    pub remote_images: u32,
    pub suspected_trackers: u32,
    pub receipt_requested: bool,
    /// RFC 3834. Automatic mail stays visible, but does not answer a follow-up.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_submitted: bool,
    /// The app named by the sender's own mail headers. It is unverified and says
    /// nothing about who wrote the message. Absent in older cached messages.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sent_with: Option<SendingApp>,
    pub revision: String,
}

impl Message {
    pub fn is_unsent(&self) -> bool {
        self.folder.eq_ignore_ascii_case("drafts") || self.folder.eq_ignore_ascii_case("outbox")
    }

    /// An older cache may contain only a short text alternative. Permit an
    /// explicit request for the original even without a hint that it was HTML.
    pub fn can_request_html(&self) -> bool {
        if self.is_unsent() || self.id.starts_with("smtp-copy:") {
            return false;
        }
        if self.html_deferred {
            return true;
        }
        match self.html_version {
            None | Some(0) => true,
            // A short text alternative may have no trace of a missing button.
            // Let the reader request the original from message details.
            Some(1..=3) => {
                self.reader_html.is_some() || self.has_html_parts() || self.empty_letter()
            }
            _ => false,
        }
    }

    /// Avoid automatically re-fetching ordinary plain letters on upgrade.
    pub fn needs_html_refresh(&self) -> bool {
        if !self.can_request_html() {
            return false;
        }
        if self.html_deferred || self.empty_letter() {
            return true;
        }
        // Version 2 could hide an entire presentation table, leaving only
        // the text alternative and the image count. Even a regular logo
        // inside that table counted as a possible tracker.
        if matches!(self.html_version, Some(2 | 3)) {
            return self.html_version == Some(2)
                && self.reader_html.is_none()
                && self.remote_images != 0
                && self.body_images.is_empty()
                && self.body_runs.is_empty();
        }
        if self.html_version == Some(1)
            && let Some(layout) = &self.reader_html
        {
            return reader_links::missing_action(&self.body, layout, &self.html_targets);
        }
        self.reader_html.is_some() || self.has_html_parts() || self.body.contains("\n\n\n\n")
    }

    fn empty_letter(&self) -> bool {
        self.body.trim().is_empty() && self.body_images.is_empty() && self.attachments.is_empty()
    }

    fn has_html_parts(&self) -> bool {
        self.remote_images != 0 || !self.body_images.is_empty() || !self.body_runs.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub account_id: String,
    pub thread_id: Option<String>,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub body: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub formatting: Vec<DraftFormat>,
    pub attachments: Vec<Attachment>,
    pub send_at: Option<i64>,
    pub remind_at: Option<i64>,
    pub revision: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadKey {
    pub account_id: String,
    pub thread_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Mutation {
    Archive,
    Trash,
    Move { folder: String },
    Star { value: bool },
    Read { value: bool },
    Label { label: String, value: bool },
}

/// Local state compared with the provider before skipping a body download.
/// A listing checks it again when it commits a change to the repair queue.
/// Labels are sorted because their order is not part of the revision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedRevision {
    pub account_id: String,
    pub id: String,
    pub thread_id: String,
    pub revision: String,
    pub at: i64,
    pub folder: String,
    pub unread: bool,
    pub starred: bool,
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Page {
    pub messages: Vec<Message>,
    pub removed: Vec<String>,
    /// Listed IDs whose content and metadata could not be read on a retry.
    /// The store records them for repair alongside the provider continuation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred: Vec<String>,
    /// Gmail history distinguishes new messages from changes to old ones.
    /// Only a live provider page can supply this evidence.
    #[serde(skip)]
    pub gmail_added: std::collections::HashSet<String>,
    /// Exactly the UIDLs still waiting for content after an otherwise complete
    /// POP3 listing. Only an authenticated listing can supply this evidence.
    #[serde(skip)]
    pub pop_waiting: Vec<String>,
    /// The POP3 listing was complete but more UIDLs remained than the
    /// cursor could defer. Keep an existing baseline without creating one.
    #[serde(skip)]
    pub pop_overflow: bool,
    /// Only a live relist can attest to a cached revision.
    #[serde(skip)]
    pub revalidated: Vec<CachedRevision>,
    /// Successful full reads that also used a metadata probe.
    #[serde(skip)]
    pub gmail_extra_metadata: usize,
    pub next: Option<String>,
    pub cursor: Option<String>,
}

/// Per-message progress through a provider's Sent history. An unreadable
/// item can be deferred while looking for positive proof, never excluded.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentProgress {
    pub checked: Vec<String>,
    pub unresolved: Vec<String>,
}

impl SentProgress {
    pub fn is_empty(&self) -> bool {
        self.checked.is_empty() && self.unresolved.is_empty()
    }

    pub fn len(&self) -> usize {
        self.checked.len() + self.unresolved.len()
    }
}
