//! Message IDs, and how a message is built from what the server returns.
use super::{
    session::{Item, Session, accept},
    wire::Status,
};
use crate::{BODY_UNAVAILABLE, Error, Result, coverage::placeholder};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use spoke_model::Message;
use std::{
    collections::HashMap,
    io::{Read, Write},
};

/// The size limit of `parse_mime`.
pub(super) const MAX_MESSAGE: usize = 36 * 1024 * 1024;
const MAX_HEADER: usize = 1024 * 1024;

/// Keywords that mail programs and filters set for their own use.
const INTERNAL: [&str; 6] = [
    "Junk",
    "NonJunk",
    "NotJunk",
    "Forwarded",
    "Redirected",
    "MDNSent",
];

/// Where a message is. The protocol guarantees that this never refers to another
/// message, not even after the folder was deleted and created again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pub name: String,
    pub validity: u32,
    pub uid: u32,
}

impl Place {
    pub fn id(&self) -> String {
        let name = URL_SAFE_NO_PAD.encode(&self.name);
        format!("imap:{name}:{}:{}", self.validity, self.uid)
    }

    pub fn read(id: &str) -> Result<Self> {
        let mut parts = id.strip_prefix("imap:").ok_or(Error::Invalid)?.split(':');
        let (Some(name), Some(validity), Some(uid), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(Error::Invalid);
        };
        let name = URL_SAFE_NO_PAD.decode(name).map_err(|_| Error::Invalid)?;
        let place = Self {
            name: String::from_utf8(name).map_err(|_| Error::Invalid)?,
            validity: validity.parse().map_err(|_| Error::Invalid)?,
            uid: uid.parse().map_err(|_| Error::Invalid)?,
        };
        let usable = !place.name.is_empty() && !place.name.contains(['\r', '\n', '\0']);
        // Every message has one ID only, so another spelling is not accepted.
        if usable && place.validity > 0 && place.uid > 0 && place.id() == id {
            Ok(place)
        } else {
            Err(Error::Invalid)
        }
    }
}

/// Whether a keyword is meant for people.
pub(super) fn is_label(keyword: &str) -> bool {
    !keyword.is_empty()
        && !keyword.starts_with(['\\', '$'])
        && keyword != BODY_UNAVAILABLE
        && !INTERNAL.iter().any(|i| i.eq_ignore_ascii_case(keyword))
}

impl Item {
    pub fn has(&self, flag: &str) -> bool {
        let flags = self.flags.as_deref().unwrap_or_default();
        flags.iter().any(|f| f.eq_ignore_ascii_case(flag))
    }

    /// The order of FLAGS is immaterial. Store only a fixed-size fingerprint
    /// for a message with visible keywords, regardless of how many it has.
    pub fn keyword_digest(&self) -> Option<String> {
        let mut labels: Vec<_> = self
            .flags
            .iter()
            .flatten()
            .filter(|f| is_label(f))
            .map(String::as_str)
            .collect();
        labels.sort_unstable();
        labels.dedup();
        (!labels.is_empty()).then(|| digest(&labels.join(" ")))
    }
}

/// The folder that messages are read from.
pub(super) struct Source<'a> {
    pub account: &'a str,
    /// The value of `Message.folder`.
    pub folder: &'a str,
    pub name: &'a str,
    pub validity: u32,
}

impl Source<'_> {
    /// Builds a message, or a placeholder if there is no usable content.
    fn message(&self, item: &Item, raw: &[u8], whole: bool) -> Message {
        let (parsed, complete) = match crate::parse_mime(raw) {
            Ok(message) => (message, whole),
            // What makes one message unreadable is mostly in its body.
            Err(_) => (crate::parse_mime(header(raw)).unwrap_or_default(), false),
        };
        let place = Place {
            name: self.name.into(),
            validity: self.validity,
            uid: item.uid,
        };
        let id = place.id();
        let flags = item.flags.iter().flatten();
        let message = Message {
            account_id: self.account.into(),
            thread_id: thread(&parsed, &id),
            id,
            at: item.date.unwrap_or(parsed.at),
            unread: !item.has("\\Seen"),
            starred: item.has("\\Flagged"),
            folder: self.folder.into(),
            labels: flags.filter(|f| is_label(f)).cloned().collect(),
            ..parsed
        };
        if complete {
            message
        } else {
            placeholder(message)
        }
    }

    /// A size request can disconnect even when the header is readable. Only
    /// trust one complete answer, with flags and header for the same UID.
    pub fn probe<S: Read + Write>(session: &mut Session<S>, uid: u32) -> Result<Option<Item>> {
        let exists = session.exists;
        let mut found = None;
        let mut ambiguous = false;
        let query = "(UID FLAGS INTERNALDATE BODY.PEEK[HEADER])";
        let status = session.fetch(&uid.to_string(), query, MAX_HEADER, |item| {
            if item.uid == uid {
                ambiguous |= found.is_some();
                found = Some(item);
            } else {
                // Unsolicited flag changes for other UIDs are allowed.
                ambiguous |= item.body.is_some();
            }
            Ok(())
        })?;
        if ambiguous
            || session.exists != exists
            || session.rest.is_some()
            || status.code("MESSAGELIMIT").is_some()
            || status.code("UIDVALIDITY").is_some()
            || status.code("CLOSED").is_some()
            || accept(status, Error::Server).is_err()
        {
            return Ok(None);
        }
        Ok(found.filter(|item| {
            item.flags.is_some()
                && item
                    .body
                    .as_ref()
                    .is_some_and(|raw| raw.len() <= MAX_HEADER && !raw.trim_ascii().is_empty())
        }))
    }

    /// Fetches flags, dates and sizes. Messages that no longer exist are left out.
    pub fn items<S: Read + Write>(
        session: &mut Session<S>,
        set: &str,
    ) -> Result<(Status, HashMap<u32, Item>)> {
        Self::items_with_probe(session, set, &mut None)
    }

    pub fn items_with_probe<S: Read + Write>(
        session: &mut Session<S>,
        set: &str,
        probe: &mut Option<Item>,
    ) -> Result<(Status, HashMap<u32, Item>)> {
        let exists = session.exists;
        let mut items = HashMap::new();
        let query = "(UID FLAGS INTERNALDATE RFC822.SIZE)";
        let status = session.fetch(set, query, 0, |item| {
            // Even a partial reply can contradict the earlier flags or date.
            if let Some(earlier) = probe.as_ref()
                && earlier.uid == item.uid
                && ((item.flags.is_some() && item.flags != earlier.flags)
                    || item.date.zip(earlier.date).is_some_and(|(a, b)| a != b))
            {
                *probe = None;
            }
            // Flags alone can also come from a change made elsewhere.
            if item.flags.is_some() && (item.size.is_some() || item.date.is_some()) {
                items.insert(item.uid, item);
            }
            Ok(())
        });
        if session.exists != exists {
            *probe = None;
        }
        let status = status?;
        if let Some(earlier) = probe
            && let Some(item) = items.get_mut(&earlier.uid)
        {
            item.body = earlier.body.take();
            item.date = item.date.or(earlier.date);
        }
        Ok((status, items))
    }

    /// Loads whole messages without marking them as read. `waiting` keeps those that
    /// did not arrive, and `true` for each that the server returned without content.
    /// Messages that arrived before an error are in the result as well.
    pub fn load<S: Read + Write>(
        &self,
        session: &mut Session<S>,
        waiting: &mut HashMap<u32, (Item, bool)>,
    ) -> (Vec<(Item, Message)>, Result<Status>) {
        let mut ready = Vec::new();
        let set: super::uids::Uids = waiting.keys().copied().collect();
        let status = session.fetch(&set.to_string(), "(UID BODY.PEEK[])", MAX_MESSAGE, |got| {
            if let Some(raw) = got.body {
                if let Some((item, _)) = waiting.remove(&got.uid) {
                    let message = self.message(&item, &raw, true);
                    ready.push((item, message));
                }
            } else if got.flags.is_none()
                && let Some((_, empty)) = waiting.get_mut(&got.uid)
            {
                *empty = true;
            }
            Ok(())
        });
        (ready, status)
    }

    /// Loads the header alone and returns a placeholder.
    pub fn outline<S: Read + Write>(
        &self,
        session: &mut Session<S>,
        item: &Item,
    ) -> Result<Message> {
        if let Some(raw) = &item.body {
            return Ok(self.message(item, raw, false));
        }
        let mut raw = Vec::new();
        let set = item.uid.to_string();
        // A refusal leaves out the header too. The message is still listed.
        session.fetch(&set, "(UID BODY.PEEK[HEADER])", MAX_HEADER, |got| {
            if got.uid == item.uid {
                raw = got.body.unwrap_or(std::mem::take(&mut raw));
            }
            Ok(())
        })?;
        Ok(self.message(item, &raw, false))
    }
}

/// The part before the first empty line.
fn header(raw: &[u8]) -> &[u8] {
    let raw = &raw[..raw.len().min(MAX_HEADER)];
    let end = (1..raw.len())
        .find(|&n| raw[n] == b'\n' && (raw[n - 1] == b'\n' || raw[..n].ends_with(b"\n\r")));
    &raw[..end.map_or(raw.len(), |n| n + 1)]
}

/// Replies name the first message of their thread, so its ID identifies the thread
/// without looking at other messages.
fn thread(message: &Message, id: &str) -> String {
    let first = message.references.first().map(String::as_str);
    let root = [
        first,
        Some(&message.in_reply_to),
        Some(&message.internet_id),
    ]
    .into_iter()
    .flatten()
    .map(|id| id.trim().trim_matches(['<', '>']))
    .find(|id| !id.is_empty())
    .unwrap_or(id);
    format!("imap:{}", digest(root))
}

/// Differs whenever a message returned under the same ID differs.
pub(super) fn revision(message: &Message) -> String {
    let state = format!(
        "{} {} {}",
        message.unread,
        message.starred,
        message.labels.join(" ")
    );
    digest(&state)
}

fn digest(text: &str) -> String {
    URL_SAFE_NO_PAD.encode(&Sha256::digest(text)[..15])
}
