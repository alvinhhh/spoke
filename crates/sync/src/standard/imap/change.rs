//! Changes on the server. Nothing is deleted, no copy stands in for a move, and a
//! change that the server did not make is never reported as done.
use super::{
    content::{Place, is_label},
    folders::{self, Mailbox},
    session::{Item, Mark, Selected, Session, accept, unconfirmed},
};
use crate::{Error, Result};
use spoke_model::Mutation;
use std::io::{Read, Write};

const MAX_LABEL: usize = 100;

/// Refuses what no server can do, before connecting. A label is stored as a keyword,
/// which cannot contain spaces, accents or some punctuation.
pub(super) fn check(op: &Mutation) -> Result<()> {
    match op {
        Mutation::Label { label, .. } => {
            let atom = |b: u8| b.is_ascii_graphic() && !b"(){%*\"\\]".contains(&b);
            if label.len() <= MAX_LABEL && is_label(label) && label.bytes().all(atom) {
                Ok(())
            } else {
                Err(Error::Unsupported)
            }
        }
        _ => Ok(()),
    }
}

/// Applies a change. After a move it returns the ID that the message has now, or `None`
/// if the server did not confirm where the message went.
pub(super) fn apply<S: Read + Write>(
    session: &mut Session<S>,
    place: &Place,
    op: &Mutation,
    expected: Option<&str>,
    before_move: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<Option<String>> {
    match op {
        Mutation::Star { value } => flag(session, place, "\\Flagged", *value, expected),
        Mutation::Read { value } => flag(session, place, "\\Seen", *value, expected),
        Mutation::Label { label, value } => flag(session, place, label, *value, expected),
        Mutation::Archive => relocate(session, place, "archive", expected, true, before_move),
        Mutation::Trash => relocate(session, place, "trash", expected, false, before_move),
        Mutation::Move { folder } => relocate(session, place, folder, expected, false, before_move),
    }
}

pub(super) fn present<S: Read + Write>(session: &mut Session<S>, place: &Place) -> Result<bool> {
    match open(session, place, false) {
        Ok(_) => Ok(session
            .source(place.uid, false)?
            .is_some_and(|item| !item.has("\\Deleted"))),
        Err(Error::NotFound) => Ok(false),
        Err(error) => Err(error),
    }
}

/// A new UIDVALIDITY invalidates the lookup. It does not prove the original
/// message is gone, which would let Undo act on a copy in another folder.
pub(super) fn open<S: Read + Write>(
    session: &mut Session<S>,
    place: &Place,
    write: bool,
) -> Result<Selected> {
    let now = session.open(&place.name, write)??;
    if now.validity == place.validity {
        Ok(now)
    } else {
        Err(Error::Conflict)
    }
}

/// Read flags and identity together on the selected connection. A guarded write
/// needs a successful header read even if COPYUID is available or the destination
/// cannot be examined. An unguarded move uses the header only to locate the copy.
fn source<S: Read + Write>(
    session: &mut Session<S>,
    uid: u32,
    expected: Option<&str>,
    locate_copy: bool,
) -> Result<(Item, Option<Witness>)> {
    let fetched = match session.source(uid, expected.is_some() || locate_copy) {
        Err(Error::Forbidden | Error::Unsupported | Error::Server)
            if expected.is_none() && locate_copy && !session.lost =>
        {
            session.source(uid, false)?
        }
        result => result?,
    };
    let item = fetched
        .filter(|item| !item.has("\\Deleted"))
        .ok_or(Error::NotFound)?;
    let identity = if let Some(expected) = expected {
        let identity = internet_id(item.body.as_deref())?;
        if identity != expected.trim() {
            return Err(Error::Conflict);
        }
        Some(identity)
    } else if locate_copy {
        internet_id(item.body.as_deref()).ok()
    } else {
        None
    };
    let witness = identity
        .map(|internet_id| Witness {
            uid,
            internet_id,
            size: item.size,
            date: item.date,
        })
        .filter(Witness::complete);
    Ok((item, witness))
}

/// HEADER.FIELDS returns a terminating blank line even when the field is absent.
/// A missing literal, truncated field or multiple IDs cannot establish identity.
fn internet_id(raw: Option<&[u8]>) -> Result<String> {
    let raw = raw.ok_or(Error::Protocol)?;
    if matches!(raw, b"\r\n" | b"\r\n\r\n") {
        return Ok(String::new());
    }
    const FIELD: &[u8] = b"Message-ID:";
    let header = raw.strip_suffix(b"\r\n\r\n").ok_or(Error::Protocol)?;
    let mut lines = header.split(|&b| b == b'\n');
    let first = lines.next().ok_or(Error::Protocol)?;
    if !first
        .get(..FIELD.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(FIELD))
        || lines.any(|line| !line.starts_with(b" ") && !line.starts_with(b"\t"))
        || header.iter().filter(|&&b| b == b'<').count() > 1
    {
        return Err(Error::Protocol);
    }
    if header[FIELD.len()..].trim_ascii().is_empty() {
        return Ok(String::new());
    }
    let id = crate::parse_mime(raw)?.internet_id;
    if id.is_empty() {
        return Err(Error::Protocol);
    }
    Ok(id)
}

fn flag<S: Read + Write>(
    session: &mut Session<S>,
    place: &Place,
    name: &str,
    on: bool,
    expected: Option<&str>,
) -> Result<Option<String>> {
    let now = open(session, place, true)?;
    let (before, _) = source(session, place.uid, expected, false)?;
    if before.has(name) == on {
        return Ok(None);
    }
    // A flag that is not listed would be lost when the connection closes.
    let system = name.starts_with('\\');
    let lasts = |f: &String| f.eq_ignore_ascii_case(name) || (f == "\\*" && !system);
    match &now.permanent {
        Some(flags) if !flags.iter().any(lasts) => {
            return Err(if now.writable {
                Error::Unsupported
            } else {
                Error::Forbidden
            });
        }
        None if !now.writable => return Err(Error::Forbidden),
        _ => {}
    }
    let sign = if on { '+' } else { '-' };
    let (status, after) = session
        .store(place.uid, &format!("{sign}FLAGS ({name})"))
        .map_err(|_| Error::Ambiguous)?;
    let reported = after.map(|flags| Item {
        flags: Some(flags),
        ..Item::default()
    });
    if let Err(error) = accept(status, Error::Unsupported) {
        return Err(if reported.is_some_and(|item| item.has(name) == on) {
            Error::Ambiguous
        } else {
            unconfirmed(error)
        });
    }
    let after = match reported {
        Some(item) => item,
        None => session
            .source(place.uid, false)
            .map_err(|_| Error::Ambiguous)?
            .ok_or(Error::Ambiguous)?,
    };
    if after.has("\\Deleted") {
        Err(Error::Conflict)
    } else if after.has(name) == on {
        Ok(None)
    } else {
        Err(Error::Unsupported)
    }
}

/// Moves a message with a single command. Copying it and deleting the original could
/// lose or double it, so without that command the move is refused.
fn relocate<S: Read + Write>(
    session: &mut Session<S>,
    place: &Place,
    folder: &str,
    expected: Option<&str>,
    archive: bool,
    before_move: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<Option<String>> {
    let (listed, complete) = session.list_with_coverage().map_err(destination_error)?;
    let can_create = archive
        && place.name == folders::INBOX
        && session.can_move()
        && expected.is_some_and(|id| !id.trim().is_empty())
        && complete
        && folders::can_add_archive(&listed);
    let target = match find(folders::arrange(listed), folder) {
        Some(target) if !target.role && matches!(folder, "archive" | "trash") => {
            return Err(Error::Unsupported);
        }
        Some(target) => target,
        None if can_create => {
            // Only Done can create this one conventional folder. Verify the
            // queued message before CREATE and again just before UID MOVE.
            if !open(session, place, true)?.writable {
                return Err(Error::Forbidden);
            }
            source(session, place.uid, expected, false)?;
            session.create_archive().map_err(destination_error)?;
            let (listed, complete) = session.list_with_coverage().map_err(destination_error)?;
            find(folders::arrange(listed), folder)
                .filter(|item| complete && item.role && item.name == "Archive")
                .ok_or(Error::Unsupported)?
        }
        None => return Err(Error::Unsupported),
    };
    if target.name == place.name {
        open(session, place, true)?;
        source(session, place.uid, expected, false)?;
        return Ok(Some(place.id()));
    }
    if !session.can_move() {
        return Err(Error::Unsupported);
    }
    // Even UIDPLUS servers can omit COPYUID. Record the lower bound before
    // moving so that a preexisting copy can never be mistaken for this move.
    let known = destination(session, &target.name).map_err(destination_error)?;
    let clue = known.filter(|mark| mark.next > 0);
    if !open(session, place, true)?.writable {
        return Err(Error::Forbidden);
    }
    let (_, witness) = source(session, place.uid, expected, clue.is_some())?;
    if let Some(mark) = &clue {
        let first = Place {
            name: target.name.clone(),
            validity: mark.validity,
            uid: mark.next,
        };
        before_move(&first.id())?;
    }
    let (status, copied) = session
        .relocate(place.uid, &target.name)
        .map_err(|_| Error::Ambiguous)?;
    accept(status, Error::Unsupported).map_err(destination_error)?;
    // COPYUID alone confirms only the copy, not removal of the source.
    if session
        .source(place.uid, false)
        .map_err(|_| Error::Ambiguous)?
        .is_some()
    {
        return Err(Error::Conflict);
    }
    let uid = match (copied, clue, witness) {
        (Some((validity, uid)), _, _) => {
            if known.is_some_and(|mark| mark.validity != validity || uid < mark.next) {
                return Err(Error::Ambiguous);
            }
            Some((validity, uid))
        }
        (None, Some(mark), Some(source)) => identify(session, &target.name, mark, &source)?,
        _ => None,
    };
    Ok(uid.map(|(validity, uid)| {
        let place = Place {
            name: target.name,
            validity,
            uid,
        };
        place.id()
    }))
}

/// TRYCREATE and NONEXISTENT on MOVE concern the destination, not the source.
fn destination_error(error: Error) -> Error {
    match error {
        Error::NotFound => Error::Unsupported,
        other => other,
    }
}

/// STATUS and a read-only open can each be unavailable even when MOVE works.
fn destination<S: Read + Write>(session: &mut Session<S>, name: &str) -> Result<Option<Mark>> {
    // A server can report UIDVALIDITY without UIDNEXT. It can still rule out
    // a contradictory COPYUID, even though it cannot prove a new arrival.
    let known = session
        .marks(&[name])?
        .pop()
        .and_then(Result::ok)
        .filter(|mark| mark.validity != 0);
    if known.is_some_and(|mark| mark.next != 0) {
        return Ok(known);
    }
    match session.open(name, false)? {
        Err(Error::NotFound) => Err(Error::Unsupported),
        Ok(now) => Ok(Some(Mark {
            validity: now.validity,
            next: now.next,
            messages: session.exists,
            ..Mark::default()
        })),
        Err(_) => Ok(known),
    }
}

/// Only infer an ID when the complete set of arrivals has exactly one match.
fn identify<S: Read + Write>(
    session: &mut Session<S>,
    name: &str,
    mark: Mark,
    source: &Witness,
) -> Result<Option<(u32, u32)>> {
    let Ok(Ok(now)) = session.open(name, false) else {
        return Ok(None);
    };
    if now.validity != mark.validity || now.next == 0 {
        return Ok(None);
    }
    if now.next <= mark.next {
        return Err(Error::Ambiguous);
    }
    let count = session.exists;
    let Ok(mut new) = witnesses(session, &format!("{}:{}", mark.next, now.next - 1)) else {
        return Ok(None);
    };
    new.sort_unstable_by_key(|w| w.uid);
    if session.exists != count
        || count.checked_sub(mark.messages).map(|n| n as usize) != Some(new.len())
        || new.windows(2).any(|pair| pair[0].uid == pair[1].uid)
        || new
            .iter()
            .any(|w| !(mark.next..now.next).contains(&w.uid) || !w.complete())
    {
        return Ok(None);
    }
    let mut same = new.iter().filter(|w| w.same(source));
    let found = same.next().ok_or(Error::Ambiguous)?;
    Ok(same.next().is_none().then_some((now.validity, found.uid)))
}

/// A folder with a role wins over another one that merely has the same title.
fn find(folders: Vec<Mailbox>, wanted: &str) -> Option<Mailbox> {
    let (roles, others): (Vec<_>, Vec<_>) = folders.into_iter().partition(|m| m.role);
    roles.into_iter().chain(others).find(|m| m.folder == wanted)
}

/// What identifies a message in another folder, for a server that does not say where
/// a message went. Size and date alone prove nothing, so the Message-ID is required.
#[derive(Debug)]
struct Witness {
    uid: u32,
    internet_id: String,
    size: Option<u64>,
    date: Option<i64>,
}

impl Witness {
    fn complete(&self) -> bool {
        !self.internet_id.is_empty() && self.size.is_some() && self.date.is_some()
    }

    fn same(&self, other: &Self) -> bool {
        (&self.internet_id, self.size, self.date) == (&other.internet_id, other.size, other.date)
    }
}

fn witnesses<S: Read + Write>(session: &mut Session<S>, set: &str) -> Result<Vec<Witness>> {
    let mut found = Vec::new();
    let query = "(UID INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])";
    let status = session.fetch(set, query, 0, |item| {
        found.push(Witness {
            uid: item.uid,
            internet_id: internet_id(item.body.as_deref()).unwrap_or_default(),
            size: item.size,
            date: item.date,
        });
        Ok(())
    })?;
    accept(status, Error::Server)?;
    // With a part missing, nobody can tell whether a match is the only one.
    if session.rest.is_some() {
        return Err(Error::Server);
    }
    Ok(found)
}
