//! IMAP mail over a stream that is already encrypted and checked. Follows RFC 9051
//! and also speaks RFC 3501, which most servers still use.
//!
//! Every call signs in once and does as much as its limits allow. All state that a
//! sync needs is in the cursor, which the caller stores without reading it.
//!
//! A message ID names a folder, its UIDVALIDITY and a UID. A server restore can
//! violate UID stability, so guarded writes also compare the Message-ID header.
mod change;
mod content;
mod cursor;
mod folders;
mod replacement;
mod session;
mod sync;
pub use replacement::{Inventory, covered as covered_folders};
#[cfg(test)]
mod tests;
mod uids;
mod wire;

use super::incoming::Incoming;
use crate::{Coverage, Error, Result};
use content::{Place, Source};
use session::{Session, accept};
use spoke_model::{Message, Mutation, Page};
use std::{
    collections::HashMap,
    io::{Read, Write},
};

/// Literals up to this size are read in any response, for example for folder names.
const NAME_BYTES: usize = 64 * 1024;

/// Only the host verified by TLS can opt a connection into client identification.
pub(super) struct Endpoint<S> {
    stream: Incoming<S>,
    netease: bool,
}

impl<S> Endpoint<S> {
    pub(super) fn new(stream: Incoming<S>, host: &str) -> Self {
        Self {
            stream,
            netease: host.eq_ignore_ascii_case("imap.163.com")
                || host.eq_ignore_ascii_case("imap.126.com"),
        }
    }
}

#[cfg(test)]
impl<S: Read + Write> From<S> for Endpoint<S> {
    fn from(io: S) -> Self {
        Self::new(Incoming::Implicit(io), "mail.example.test")
    }
}

/// Checks that these credentials open the inbox. Nothing on the server changes.
pub(super) fn probe<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
) -> Result<()> {
    let mut session = Session::start(io, username, secret)?;
    session.open(folders::INBOX, false)??;
    session.close();
    Ok(())
}

/// Returns new and changed mail from all folders, then older mail, newest first.
///
/// `Page.next` means that more is waiting. `Page.cursor` means that everything was
/// returned. Pass either one back unchanged. New mail comes first with both.
///
/// If the stream fails after some messages arrived, they are returned with `next`. An
/// error therefore means that nothing was gained. With `skip_failing`, a message that
/// cannot be loaded becomes a placeholder. Use it when the same cursor keeps failing.
///
/// `Expired` means that the cursor cannot be read. Start again without one, and drop
/// messages that did not come back once `cursor` is returned.
pub(super) fn page<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
    account_id: &str,
    cursor: Option<&str>,
    limit: u16,
    skip_failing: bool,
) -> Result<(Page, Coverage)> {
    let state = cursor::State::read(cursor)?;
    let session = Session::start(io, username, secret)?;
    sync::page(session, account_id, state, limit, skip_failing)
}

/// Loads one message. A placeholder means that its content is still unavailable.
pub(super) fn message<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
    account_id: &str,
    id: &str,
) -> Result<Message> {
    let place = Place::read(id)?;
    let mut session = Session::start(io, username, secret)?;
    let listed = folders::arrange(session.list()?);
    let folder = listed.into_iter().find(|m| m.name == place.name);
    // A partial LIST or an uncoded refusal is not evidence of deletion.
    // EXAMINE can still establish that the old UID is no longer valid.
    if session.open(&place.name, false)??.validity != place.validity {
        return Err(Error::NotFound);
    }
    let folder = folder.ok_or(Error::Forbidden)?.folder;
    let (status, mut items) = Source::items(&mut session, &place.uid.to_string())?;
    accept(status, Error::Server)?;
    let item = items.remove(&place.uid).ok_or(Error::NotFound)?;
    if item.has("\\Deleted") {
        return Err(Error::NotFound);
    }
    let source = Source {
        account: account_id,
        folder: &folder,
        name: &place.name,
        validity: place.validity,
    };
    let mut waiting = HashMap::new();
    let mut ready = Vec::new();
    if item.size.unwrap_or_default() > content::MAX_MESSAGE as u64 {
        waiting.insert(place.uid, (item, true));
    } else {
        waiting.insert(place.uid, (item, false));
        let loaded = source.load(&mut session, &mut waiting);
        accept(loaded.1?, Error::Server)?;
        ready = loaded.0;
    }
    let message = match (ready.pop(), waiting.remove(&place.uid)) {
        (Some((_, message)), _) => message,
        (None, Some((item, true))) => source.outline(&mut session, &item)?,
        _ => return Err(Error::NotFound),
    };
    session.close();
    let mut message = crate::coverage::Budget::default().admit(message);
    message.revision = content::revision(&message);
    Ok(message)
}

/// Checks one UID in a read-only session. Only affirmative evidence of disappearance
/// or deletion counts as absence. A refusal or incomplete reply propagates as an error.
pub(super) fn present<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
    id: &str,
) -> Result<bool> {
    let place = Place::read(id)?;
    let mut session = Session::start(io, username, secret).map_err(session::unconfirmed)?;
    let present = change::present(&mut session, &place)?;
    session.close();
    Ok(present)
}

/// Applies one change. After a move it returns the ID that the message has now, which is
/// the old one if it already was in that folder.
///
/// After a move, `None` means that the server did not confirm the new ID. The old one is
/// no longer valid. The next pages remove it and return the message under the new one.
///
/// `NotFound` means that the ID no longer refers to a message, and nothing changed.
/// `Unsupported` means that the server cannot do this safely, or cannot keep it.
/// After `Ambiguous` the change may have been made. A `Conflict` can mean a copy
/// was made but the source survived. Do not retry that move automatically.
pub(super) fn mutate<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
    id: &str,
    op: &Mutation,
) -> Result<Option<String>> {
    mutate_checked(io, username, secret, id, op, None)
}

/// Some("") means the original message had no Message-ID. Only a successful
/// header fetch confirming that absence permits a UID-only write in this case.
pub(super) fn mutate_checked<S: Read + Write>(
    io: impl Into<Endpoint<S>>,
    username: &str,
    secret: &str,
    id: &str,
    op: &Mutation,
    expected_internet_id: Option<&str>,
) -> Result<Option<String>> {
    let place = Place::read(id)?;
    change::check(op)?;
    let mut session = Session::start(io, username, secret).map_err(session::unconfirmed)?;
    let id = change::apply(&mut session, &place, op, expected_internet_id)?;
    session.close();
    Ok(id)
}
