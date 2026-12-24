//! Values exchanged by the provider adapters, encrypted store and native clients.
//! Identifiers are opaque and unique only within a mailbox. Dates are UTC Unix seconds.
use serde::{Deserialize, Serialize};

/// A larger message can still be indexed by envelope and fetched on demand.
pub const MAX_BODY_BYTES: usize = 25 * 1024 * 1024;
pub const MAX_ATTACHMENT_COUNT: usize = 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Gmail,
    Graph,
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
    pub at: i64,
    pub unread: bool,
    pub starred: bool,
    pub folder: String,
    pub labels: Vec<String>,
    pub attachments: Vec<Attachment>,
    pub revision: String,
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Page {
    pub messages: Vec<Message>,
    pub removed: Vec<String>,
    pub next: Option<String>,
    pub cursor: Option<String>,
}
