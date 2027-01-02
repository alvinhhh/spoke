//! Receives mail over POP3 (RFC 1939) without changing the maildrop.
//!
//! There is no DELE. A session that asked for mail also ends without QUIT, because
//! QUIT lets a server delete what was loaded, or mark it as read, before the caller
//! has stored it. Without QUIT the server must keep everything (sections 6 and 8).
//! Message numbers belong to one session, so pages are tracked by unique-id.
use super::incoming::Incoming;
use crate::{
    Coverage, Error, Result, body_unavailable,
    coverage::{Budget, placeholder},
    parse_mime,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as BASE64};
use sha2::{Digest, Sha256};
use spoke_model::{Message, Page};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    io::{self, BufRead, BufReader, Read, Write},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;

/// Lengths of a status line and a command with their CRLF (RFC 2449, section 4).
const MAX_STATUS: usize = 512;
const MAX_COMMAND: usize = 255;
const MAX_UNIQUE_ID: usize = 70;
/// Maximum number of failed messages held at the back of the queue.
const MAX_RETRY: usize = 16;
/// Changes with the format, so that an unknown cursor starts over.
const CURSOR: &str = "pop1.";
/// A stalled scan adds the next key and optionally the UIDL order digest.
const SCAN_CURSOR: &str = "pop2.";
/// Deferred UIDLs that already had their header request, followed by a regular cursor.
const TOP_CURSOR: &str = "pop3.";
/// A page lost its first transfer. Give this UIDL the next connection.
const FIRST_CURSOR: &str = "pop4.";

#[derive(Clone, Copy)]
struct Limits {
    /// Of a larger message only the header is loaded. Equals the MIME limit.
    message: usize,
    header: usize,
    /// Mail loaded for a page before the next page takes over.
    page: usize,
    listing: usize,
    /// Older messages of a larger maildrop are left out.
    messages: u32,
    /// Time after which a page ends with the messages it has.
    pause: Duration,
    /// Time after which the connection is given up.
    session: Duration,
}

const LIMITS: Limits = Limits {
    message: 36 * 1024 * 1024,
    header: 1024 * 1024,
    page: 32 * 1024 * 1024,
    listing: 16 * 1024 * 1024,
    messages: 100_000,
    pause: Duration::from_secs(30),
    session: Duration::from_secs(15 * 60),
};

/// Signs in and checks that the server can list its mail. Loads no message.
pub(super) fn probe<S: Read + Write>(
    io: impl Into<Incoming<S>>,
    username: &str,
    secret: &str,
) -> Result<()> {
    let mut session = Session::open(io, username, secret, LIMITS)?;
    session.visit_uidls("", |_, _| Ok(()))?;
    session.quit();
    Ok(())
}

/// Validate the cached id before connecting. Resolve its account-scoped UIDL
/// digest to a message number in the same session that will fetch the body.
pub(super) fn find<S: Read + Write>(
    connect: impl FnOnce() -> Result<Incoming<S>>,
    username: &str,
    secret: &str,
    account_id: &str,
    id: &str,
) -> Result<Message> {
    if account_id.is_empty() {
        return Err(Error::AccountMismatch);
    }
    let encoded = id.strip_prefix("pop:").ok_or(Error::Invalid)?;
    let mut wanted = Key::default();
    if encoded.len() != 16 || BASE64.decode_slice(encoded, &mut wanted).ok() != Some(wanted.len()) {
        return Err(Error::Invalid);
    }
    Session::<S>::open(connect()?, username, secret, LIMITS)?.find(account_id, wanted)
}

#[cfg(test)]
pub(super) fn page<S: Read + Write>(
    io: impl Into<Incoming<S>>,
    username: &str,
    secret: &str,
    account_id: &str,
    cursor: Option<&str>,
    limit: u16,
) -> Result<(Page, Coverage)> {
    page_with_recovery(io, username, secret, account_id, cursor, limit, false)
}

/// Loads mail that no earlier page returned, most recent first unless a full
/// retry list requires resuming a scan. Pass `Page.next`, or else `Page.cursor`,
/// to the next call. An unknown cursor is `Expired`.
///
/// A page can be empty and still have a `next`, after one message broke the
/// connection and was moved behind the others. `Coverage.limited` tells that the
/// server has mail that could not be loaded.
///
/// `Page.removed` is always empty. Servers and other clients clear a maildrop on
/// their own, so mail that is gone from it can still be wanted here.
pub(super) fn page_with_recovery<S: Read + Write>(
    io: impl Into<Incoming<S>>,
    username: &str,
    secret: &str,
    account_id: &str,
    cursor: Option<&str>,
    limit: u16,
    skip_failing: bool,
) -> Result<(Page, Coverage)> {
    receive(
        || Session::open(io, username, secret, LIMITS),
        account_id,
        cursor,
        limit,
        skip_failing,
    )
}

fn receive<S: Read + Write>(
    open: impl FnOnce() -> Result<Session<S>>,
    account_id: &str,
    cursor: Option<&str>,
    limit: u16,
    skip_failing: bool,
) -> Result<(Page, Coverage)> {
    if account_id.is_empty() {
        return Err(Error::AccountMismatch);
    }
    let mut state = match cursor {
        Some(cursor) => State::decode(cursor).ok_or(Error::Expired)?,
        None => State::default(),
    };
    let mut session = open()?;
    let (listed, cut) = session.maildrop(account_id, &state.done)?;
    let queue = state.queue(&listed);
    let mut batch = Batch::default();
    let mut more = false;
    if queue.is_empty() {
        session.quit();
    } else {
        let limit = limit.clamp(1, 100).into();
        more = load(
            session,
            &queue,
            limit,
            account_id,
            &mut state,
            &mut batch,
            skip_failing,
        )?;
    }
    let mut page = batch.page;
    // Knowing every UIDL is enough to identify future arrivals, even if a
    // few downloads have to wait. A cut or rotating scan gives no such proof.
    if !more && !cut && !state.retry.is_empty() {
        if listed
            .iter()
            .all(|entry| state.done.contains(&entry.key) || state.retry.contains(&entry.key))
        {
            page.pop_waiting = state.retry.iter().map(message_id).collect();
        } else {
            page.pop_overflow = true;
        }
    }
    let coverage = Coverage {
        limited: cut || (!more && !state.retry.is_empty()),
        interrupted: batch.interrupted,
        ..Coverage::of(&page)
    };
    let position = Some(state.encode(&listed));
    if more {
        page.next = position;
    } else {
        page.cursor = position;
    }
    Ok((page, coverage))
}

#[derive(Default)]
struct Batch {
    page: Page,
    interrupted: bool,
}

/// Loads the first messages of the queue. Returns whether another page should
/// follow, which is only the case if this one got something done.
fn load<S: Read + Write>(
    mut session: Session<S>,
    queue: &[Entry],
    limit: usize,
    account_id: &str,
    state: &mut State,
    batch: &mut Batch,
    skip_failing: bool,
) -> Result<bool> {
    let page = &mut batch.page;
    let started = Instant::now();
    let limits = session.limits;
    let sizes = session.sizes()?;
    // A missing LIST row would disable the short RETR check. Validate the
    // queue before downloading so a later gap cannot discard earlier successes.
    // Already downloaded messages and folded copies need no size.
    if queue.iter().any(|entry| !sizes.contains_key(&entry.number)) {
        return Err(Error::Protocol);
    }
    let (mut tried, mut bytes, mut moved, mut failure) = (0, 0, false, None);
    let mut previews = 0;
    // A refusal that won't fit in the cursor would head every refresh. On a
    // stalled page, look past it for a message we can save. Bound the search
    // even for a large maildrop, and give the saved retries a turn as well.
    let (new, retries) = queue.split_at(queue.len() - state.retry.len());
    let can_preview = |entry: &Entry| {
        let size = sizes[&entry.number];
        size > limits.header && size <= limits.message
    };
    // A further disconnect evicts the oldest retry. Take its one chance
    // to load the header first without disturbing the saved scan position.
    if !new.is_empty()
        && retries.len() == MAX_RETRY
        && can_preview(&retries[0])
        && state.tried_top.insert(retries[0].key)
    {
        let entry = &retries[0];
        match session.preview(entry.number) {
            Ok(Some(raw)) => {
                page.messages.push(message(&raw, false, account_id, entry));
                return Ok(true);
            }
            Ok(None) => {}
            Err(_) => {
                batch.interrupted = true;
                return Ok(true);
            }
        }
    }
    let resume = state.scan.take();
    let window = limit.max(MAX_RETRY);
    for entry in new.iter().take(window).chain(retries) {
        if tried >= limit && (failure.is_none() || !page.messages.is_empty()) {
            break;
        }
        let size = sizes[&entry.number];
        let full = size <= limits.message && bytes + size > limits.page;
        let slow = started.elapsed() >= limits.pause;
        if !page.messages.is_empty() && (session.over || full || slow) {
            break;
        }
        tried += 1;
        // Reaching a saved retry past the window means the entire window
        // refused. Preserve the next UIDL even if TOP ends this session.
        if tried == window + 1 {
            state.scan = new.get(window).map(|entry| entry.key);
        }
        let waiting = state.retry.len();
        state.retry.retain(|key| *key != entry.key);
        let known = state.retry.len() < waiting;
        // Once all new UIDLs have had a turn, any saved retry can be
        // interrupted, including the first of several broken messages.
        let recovering = skip_failing && known && tried > new.len();
        let mut header = None;
        let preview = known
            && (can_preview(entry) || (recovering && size <= limits.header))
            && state.tried_top.insert(entry.key);
        if preview {
            match session.preview(entry.number) {
                // A small message may already be readable again. Keep the
                // independent header in reserve until we know how RETR ends.
                Ok(Some(raw)) if size <= limits.header && !session.over => header = Some(raw),
                Ok(Some(raw)) => {
                    previews += 1;
                    bytes += raw.len();
                    page.messages.push(message(&raw, false, account_id, entry));
                    state.defer(entry.key);
                    continue;
                }
                Ok(None) => {} // TOP is optional. Try RETR on this connection.
                Err(Error::Offline) if !page.messages.is_empty() => {
                    // Earlier mail may have consumed this page's time. Let the
                    // header have a turn on a fresh connection.
                    state.tried_top.remove(&entry.key);
                    state.defer(entry.key);
                    batch.interrupted = true;
                    return Ok(!recovering);
                }
                Err(_) => {
                    // The connection may be desynchronized. Save consumption
                    // of the probe so broken TOP cannot prevent a future RETR.
                    state.defer(entry.key);
                    batch.interrupted = true;
                    return Ok(!recovering && tried < queue.len());
                }
            }
        }
        let error = match session.retrieve(entry.number, size) {
            Ok((raw, whole)) => {
                // A recovered retry ends the full-list scan. Its next UIDL
                // has not used a transfer attempt on this connection.
                if known {
                    state.scan = None;
                }
                bytes += raw.len();
                page.messages.push(message(&raw, whole, account_id, entry));
                state.done.insert(entry.key);
                continue;
            }
            Err(e) => e,
        };
        // Keep a refusal behind other mail. A timeout can affect a different
        // healthy download each time, even the first after a long listing.
        let refused = error == Error::NotFound;
        batch.interrupted = !refused;
        if error == Error::Offline
            && !known
            && tried == 1
            && queue.len() > 1
            && state.retry.len() < MAX_RETRY
            && resume != Some(entry.key)
        {
            state.scan = Some(entry.key);
            state.first = true;
            return Ok(true);
        }
        let room = state.retry.len() < MAX_RETRY
            && (refused || page.messages.is_empty() || (skip_failing && resume == Some(entry.key)));
        if known || room {
            state.defer(entry.key);
            moved |= !known;
            if recovering && matches!(error, Error::Offline | Error::Protocol | Error::NotFound) {
                // Never use bytes from a short or interrupted RETR.
                if let Some(raw) = header {
                    bytes += raw.len();
                    previews += 1;
                    page.messages.push(message(&raw, false, account_id, entry));
                }
                // A negative reply leaves the connection usable.
                if refused {
                    continue;
                }
                return Ok(false);
            }
            if preview && can_preview(entry) && page.messages.is_empty() && !moved {
                // TOP was refused and RETR failed. Keep the rotation without
                // rescheduling the same probe on every refresh.
                return Ok(tried < queue.len());
            }
        } else if refused {
            // Leave this message new. Even if every retry recovers, we need
            // another page to account for it before reporting full coverage.
            failure = Some(Error::Server);
            if moved || !page.messages.is_empty() {
                break;
            }
        } else if page.messages.is_empty() {
            // Save the next UIDL on the first overflow too. Otherwise a
            // renumbered, evicted retry can head every subsequent session.
            state.defer(entry.key);
            state.scan = new.get(tried).map(|entry| entry.key);
            return Ok(moved);
        } else if state.retry.len() < MAX_RETRY {
            state.scan = Some(entry.key);
        }
        if !refused {
            // Returning an error would discard the rotation and start every
            // refresh with this same broken message. Save a limited cursor so
            // the other retries get a turn, without paging forever on errors.
            if known
                && tried < queue.len()
                && !moved
                && (page.messages.is_empty() || (skip_failing && tried > new.len()))
            {
                return Ok(false);
            }
            failure = Some(error);
            break;
        }
    }
    // A header does not complete its UIDL. Once the last preview is in
    // hand, wait for the next refresh instead of looping on the same bodies.
    if !moved
        && previews != 0
        && previews == page.messages.len()
        && retries
            .iter()
            .all(|entry| !can_preview(entry) || state.tried_top.contains(&entry.key))
    {
        return Ok(false);
    }
    let progress = moved || !page.messages.is_empty();
    match failure {
        Some(Error::Server) if !progress && state.scan.is_some() => Ok(false),
        Some(error) if !progress => Err(error),
        _ => Ok(progress && (failure.is_some() || tried < queue.len())),
    }
}

/// Identifies a message within its account, also in a cursor.
type Key = [u8; 12];

fn message_id(key: &Key) -> String {
    format!("pop:{}", BASE64.encode(key))
}

#[derive(Clone, Copy)]
struct Entry {
    number: u32,
    key: Key,
}

/// A unique-id can hold any visible character, so only its digest is passed on.
/// The account is included, so a cursor of another account matches nothing.
fn key(account_id: &str, unique_id: &[u8]) -> Result<Key> {
    if !(1..=MAX_UNIQUE_ID).contains(&unique_id.len())
        || !unique_id.iter().all(u8::is_ascii_graphic)
    {
        return Err(Error::Protocol);
    }
    let digest = Sha256::new()
        .chain_update(account_id)
        .chain_update([0])
        .chain_update(unique_id)
        .finalize();
    Ok(std::array::from_fn(|i| digest[i]))
}

/// What earlier pages did with the messages that are still in the maildrop. Any
/// other message is new, no matter how the server numbers or orders them.
#[derive(Default)]
struct State {
    done: HashSet<Key>,
    /// Failed messages, which are tried again after all others.
    retry: Vec<Key>,
    /// Old cursors hold no attempts, so already stalled messages qualify too.
    tried_top: HashSet<Key>,
    /// Interrupted download, or the first untried key when retries are full.
    /// Both survive changes in server message numbers.
    scan: Option<Key>,
    /// Only an interruption before any progress gets priority over arrivals.
    first: bool,
    /// Keep newest-first scan order only while the listing stays in that order.
    order: Option<Key>,
}

impl State {
    /// When full, return the oldest retry to the scan. It remains absent from done.
    fn defer(&mut self, key: Key) {
        if self.retry.len() == MAX_RETRY {
            self.tried_top.remove(&self.retry.remove(0));
        }
        self.retry.push(key);
    }

    fn decode(cursor: &str) -> Option<Self> {
        let keys = |text: &str| -> Option<Vec<Key>> {
            let bytes = BASE64.decode(text).ok()?;
            let (keys, rest) = bytes.as_chunks();
            rest.is_empty().then(|| keys.to_vec())
        };
        let (tried_top, cursor) = if let Some(rest) = cursor.strip_prefix(TOP_CURSOR) {
            let (encoded, cursor) = rest.split_once('.')?;
            if encoded.is_empty() || encoded.len() > MAX_RETRY * 16 {
                return None;
            }
            (keys(encoded)?.into_iter().collect(), cursor)
        } else {
            (HashSet::new(), cursor)
        };
        let first = cursor.starts_with(FIRST_CURSOR);
        let prefix = if first { FIRST_CURSOR } else { SCAN_CURSOR };
        let (scan, order, fields) = if let Some(rest) = cursor.strip_prefix(prefix) {
            let (text, fields) = rest.split_once('.')?;
            let mut resume = [Key::default(); 2];
            let len = BASE64.decode_slice(text, resume.as_flattened_mut()).ok()?;
            let order = match len {
                n if n == size_of::<Key>() => None,
                n if !first && n == size_of::<[Key; 2]>() => Some(resume[1]),
                _ => return None,
            };
            (Some(resume[0]), order, fields)
        } else {
            (None, None, cursor.strip_prefix(CURSOR)?)
        };
        let (done, retry) = fields.split_once('.')?;
        let retry = keys(retry)?;
        if !tried_top.iter().all(|k| retry.contains(k)) {
            return None;
        }
        Some(Self {
            done: keys(done)?.into_iter().collect(),
            retry,
            tried_top,
            scan,
            first,
            order,
        })
    }

    fn encode(&self, listed: &[Entry]) -> String {
        let keys = listed.iter().map(|entry| entry.key);
        let done: Vec<Key> = keys.filter(|key| self.done.contains(key)).collect();
        let [done, retry] = [&done, &self.retry].map(|keys| BASE64.encode(keys.as_flattened()));
        let cursor = match self.scan {
            Some(key) => {
                let resume = match self.order {
                    Some(order) => BASE64.encode([key, order].as_flattened()),
                    None => BASE64.encode(key),
                };
                let prefix = if self.first {
                    FIRST_CURSOR
                } else {
                    SCAN_CURSOR
                };
                format!("{prefix}{resume}.{done}.{retry}")
            }
            None => format!("{CURSOR}{done}.{retry}"),
        };
        let tried_top: Vec<Key> = self
            .retry
            .iter()
            .filter(|k| self.tried_top.contains(*k))
            .copied()
            .collect();
        if tried_top.is_empty() {
            cursor
        } else {
            format!(
                "{TOP_CURSOR}{}.{cursor}",
                BASE64.encode(tried_top.as_flattened())
            )
        }
    }

    /// Returns what is left to load and forgets failed messages that are gone.
    fn queue(&mut self, listed: &[Entry]) -> Vec<Entry> {
        // Even an oversized input cursor gets only one bounded retry pass.
        // Any excess messages remain eligible as new mail.
        self.retry.truncate(MAX_RETRY);
        let find = |key: &Key| listed.iter().find(|entry| entry.key == *key);
        let failed: Vec<Entry> = self.retry.iter().filter_map(find).copied().collect();
        // A full list saves the next untried UIDL. Once a deletion ends
        // that scan, it must not count as a previous transfer attempt.
        if !self.first && self.retry.len() == MAX_RETRY && failed.len() < MAX_RETRY {
            self.scan = None;
        }
        self.retry = failed.iter().map(|entry| entry.key).collect();
        self.tried_top.retain(|key| self.retry.contains(key));
        let new =
            |entry: &&Entry| !self.done.contains(&entry.key) && !self.retry.contains(&entry.key);
        let mut queue: Vec<_> = listed.iter().filter(new).copied().collect();
        let order = || {
            let mut hash = Sha256::new();
            for entry in listed {
                hash.update(entry.key);
            }
            let digest = hash.finalize();
            std::array::from_fn(|i| digest[i])
        };
        let first = std::mem::take(&mut self.first);
        if failed.len() < MAX_RETRY {
            // A new arrival or renumbering must not displace the one
            // fresh attempt and restart this cycle on another UIDL.
            match self
                .scan
                .and_then(|key| queue.iter().position(|entry| entry.key == key))
            {
                Some(at) if first => queue[..=at].rotate_right(1),
                None => self.scan = None,
                _ => {}
            }
            self.order = None;
        } else if let Some(anchor) = self.scan {
            // Once the listing changes, stay in key order for the rest of
            // this scan. Following even a saved UIDL in a changing order
            // would let the server keep moving mail behind the scan.
            self.order = self.order.filter(|saved| *saved == order());
            let start = if self.order.is_some() {
                queue
                    .iter()
                    .position(|entry| entry.key == anchor)
                    .unwrap_or(0)
            } else {
                queue.sort_unstable_by_key(|entry| entry.key);
                queue.partition_point(|entry| entry.key < anchor)
            };
            queue.rotate_left(start);
        } else {
            self.order = Some(order());
            // Start after the last retry in this session's numbering.
            let last = failed[MAX_RETRY - 1];
            let start = queue.partition_point(|entry| entry.number >= last.number);
            queue.rotate_left(start);
        }
        queue.extend(failed);
        queue
    }
}

/// Builds a message from what was loaded of it. Mail in POP3 never changes, so the
/// revision only tells whether the content is there.
fn message(raw: &[u8], whole: bool, account_id: &str, entry: &Entry) -> Message {
    let header = header(raw);
    let mut message = match whole.then(|| parse_mime(raw)) {
        Some(Ok(message)) => Budget::default().admit(message),
        _ => placeholder(parse_mime(header).unwrap_or_default()),
    };
    if message.at == 0 {
        message.at = received(header).unwrap_or_default();
    }
    let revision = if body_unavailable(&message) { "0" } else { "1" };
    Message {
        account_id: account_id.into(),
        id: message_id(&entry.key),
        folder: "inbox".into(),
        unread: true,
        revision: revision.into(),
        ..message
    }
}

fn header(raw: &[u8]) -> &[u8] {
    let start = &raw[..raw.len().min(LIMITS.header)];
    let end = start.windows(4).position(|w| w == b"\r\n\r\n");
    end.map_or(start, |end| &start[..end + 2])
}

/// Returns when the last server accepted the message. POP3 has no date of its own,
/// and mail that was sent without one would be listed as the oldest.
fn received(header: &[u8]) -> Option<i64> {
    const NAME: &[u8] = b"Received:";
    let mut lines = header.split_inclusive(|&b| b == b'\n');
    let named = |line: &&[u8]| {
        line.get(..NAME.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(NAME))
    };
    let mut field = lines.find(named)?.to_vec();
    for line in lines.take_while(|line| line.starts_with(b" ") || line.starts_with(b"\t")) {
        field.extend_from_slice(line);
    }
    let (_, date) = field.split_at(field.iter().rposition(|&b| b == b';')? + 1);
    let date = [&b"Date:"[..], date].concat();
    parse_mime(&date).ok().map(|message| message.at)
}

/// Gives up on a server that keeps a session open with a trickle of data.
struct Timed<S> {
    io: S,
    until: Instant,
}

impl<S: Read> Read for Timed<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if Instant::now() >= self.until {
            return Err(io::ErrorKind::TimedOut.into());
        }
        self.io.read(buf)
    }
}

struct Session<S> {
    io: BufReader<Timed<S>>,
    limits: Limits,
    /// Messages in the maildrop, once it has been listed.
    count: u32,
    /// The rest of a reply was not read, so no other reply can be.
    over: bool,
}

impl<S: Read + Write> Session<S> {
    fn new(io: S, limits: Limits) -> Self {
        let until = Instant::now() + limits.session;
        Self {
            io: BufReader::with_capacity(16 * 1024, Timed { io, until }),
            limits,
            count: 0,
            over: false,
        }
    }

    fn open(
        io: impl Into<Incoming<S>>,
        username: &str,
        secret: &str,
        limits: Limits,
    ) -> Result<Self> {
        for text in [username, secret] {
            // A line break would end the command and start another one.
            let fits = text.len() <= MAX_COMMAND - "USER \r\n".len();
            if text.is_empty() || !fits || text.contains(char::is_control) {
                return Err(Error::Invalid);
            }
        }
        let (io, greeting) = io.into().begin();
        let mut session = Self::new(io, limits);
        if greeting {
            session.status(Error::Server, false)?;
        }
        session.ask("USER", username, Error::Unauthorized)?;
        session.ask("PASS", secret, Error::Unauthorized)?;
        Ok(session)
    }

    /// Frees the maildrop at once. Only for a session that loaded no mail.
    fn quit(mut self) {
        let _ = self.ask("QUIT", "", Error::Server);
    }

    /// Lists the download window and any completed UIDLs still in the maildrop.
    fn maildrop(&mut self, account_id: &str, done: &HashSet<Key>) -> Result<(Vec<Entry>, bool)> {
        let mut known = HashSet::new();
        let mut listed = Vec::new();
        self.visit_uidls(account_id, |entry, in_window| {
            // Identical copies of a message can share a unique-id.
            // Arrivals can push a download out of the window. Keep its key
            // until it disappears from UIDL so a later deletion cannot replay it.
            if (in_window || done.contains(&entry.key)) && known.insert(entry.key) {
                listed.push(entry);
            }
            Ok(())
        })?;
        Ok((listed, self.count > self.limits.messages))
    }

    /// Visit every UIDL, including older copies outside the download window.
    fn visit_uidls(
        &mut self,
        account_id: &str,
        mut visit: impl FnMut(Entry, bool) -> Result<()>,
    ) -> Result<()> {
        let text = self.ask("STAT", "", Error::Server)?;
        let (count, rest) = word(&text);
        self.count = u32::try_from(digits(count)?).map_err(|_| Error::Protocol)?;
        digits(word(rest).0)?;
        let oldest = self.count.saturating_sub(self.limits.messages);
        let text = self.listing("UIDL", Error::Unsupported)?;
        let ids = entries(&text, self.count)?;
        // A short listing would forget completed downloads and pending retries.
        // Count message numbers before folding identical copies by unique-id.
        if ids.len() != self.count as usize {
            return Err(Error::Protocol);
        }
        for (number, unique_id) in ids {
            let key = key(account_id, unique_id)?;
            visit(Entry { number, key }, number > oldest)?;
        }
        Ok(())
    }

    fn find(mut self, account_id: &str, wanted: Key) -> Result<Message> {
        let mut found = None;
        self.visit_uidls(account_id, |entry, in_window| {
            // Paging folds copies together. An exact lookup cannot choose one.
            if entry.key == wanted && found.replace((entry, in_window)).is_some() {
                return Err(Error::Protocol);
            }
            Ok(())
        })?;
        let (entry, in_window) = found.ok_or(Error::NotFound)?;
        if !in_window {
            return Err(Error::TooLarge);
        }
        let size = *self.sizes()?.get(&entry.number).ok_or(Error::Protocol)?;
        // A header alone cannot repair a cached body. Skip TOP and its fallback.
        if size > self.limits.message {
            return Err(Error::TooLarge);
        }
        let (raw, whole) = self.retrieve(entry.number, size)?;
        if !whole {
            return Err(Error::TooLarge);
        }
        Ok(message(&raw, whole, account_id, &entry))
    }

    fn sizes(&mut self) -> Result<HashMap<u32, usize>> {
        let text = self.listing("LIST", Error::Server)?;
        // More may follow the size.
        entries(&text, self.count)?
            .into_iter()
            .map(|(number, value)| {
                let size = digits(word(value).0)?;
                Ok((number, usize::try_from(size).unwrap_or(usize::MAX)))
            })
            .collect()
    }

    fn listing(&mut self, command: &str, refused: Error) -> Result<Vec<u8>> {
        let mut text = Vec::new();
        self.ask(command, "", refused)?;
        self.content(&mut text, self.limits.listing)?;
        Ok(text)
    }

    /// Ask for a complete header independently of the interrupted body.
    fn preview(&mut self, number: u32) -> Result<Option<Vec<u8>>> {
        if !self.accepts("TOP", &format!("{number} 0"))? {
            return Ok(None);
        }
        let mut raw = Vec::new();
        match self.content(&mut raw, self.limits.header) {
            // Some servers send body lines even for TOP 0. Leave them unread.
            Err(Error::TooLarge) => self.over = true,
            result => result?,
        }
        if !raw[..raw.len().min(self.limits.header)]
            .windows(4)
            .any(|w| w == b"\r\n\r\n")
        {
            return Err(Error::Protocol);
        }
        Ok(Some(raw))
    }

    /// Loads a message and tells whether it is whole. `NotFound` means that the
    /// server refused. After any other error the session cannot be used.
    fn retrieve(&mut self, number: u32, size: usize) -> Result<(Vec<u8>, bool)> {
        let large = size > self.limits.message;
        // Not every server has TOP. The start of the message will do then.
        let top = large && self.accepts("TOP", &format!("{number} 0"))?;
        if !top && !self.accepts("RETR", &number.to_string())? {
            return Err(Error::NotFound);
        }
        let limit = if large {
            self.limits.header
        } else {
            self.limits.message
        };
        let mut raw = Vec::new();
        match self.content(&mut raw, limit) {
            Err(Error::TooLarge) => {
                self.over = true;
                Ok((raw, false))
            }
            // LIST counts CRLFs but not the extra dots used on the wire.
            // Some servers undercount line endings. A shorter RETR, however,
            // may be a truncated message with a perfectly valid MIME prefix.
            // Do not issue another command after an unexpected terminator.
            Ok(()) if !top && raw.len() < size => {
                if large {
                    // RETR was the fallback for TOP. Keep only the header,
                    // exactly as for any other message over the download limit.
                    self.over = true;
                    Ok((raw, false))
                } else {
                    Err(Error::Protocol)
                }
            }
            read => read.map(|()| (raw, !top)),
        }
    }

    /// Asks for mail. The reason of a refusal does not matter, because servers also
    /// call the failure to read a single damaged message a temporary system error.
    fn accepts(&mut self, command: &str, argument: &str) -> Result<bool> {
        match self.ask(command, argument, Error::NotFound) {
            Ok(_) => Ok(true),
            Err(e @ (Error::Offline | Error::Protocol)) => Err(e),
            Err(_) => Ok(false),
        }
    }

    /// Sends a command and returns the text after `+OK`. An error reply that does
    /// not give a reason becomes `refused`.
    fn ask(&mut self, command: &str, argument: &str, refused: Error) -> Result<Vec<u8>> {
        self.silent()?;
        let space = if argument.is_empty() { "" } else { " " };
        // This allocates once, so no other copy of a password stays in memory.
        let line = Zeroizing::new([command, space, argument, "\r\n"].concat());
        let io = &mut self.io.get_mut().io;
        io.write_all(line.as_bytes())
            .and_then(|()| io.flush())
            .map_err(|_| Error::Offline)?;
        self.status(refused, command == "PASS")
    }

    fn status(&mut self, refused: Error, password_reply: bool) -> Result<Vec<u8>> {
        let mut line = Vec::new();
        self.line(&mut line, MAX_STATUS).map_err(|e| match e {
            Error::TooLarge => Error::Protocol,
            _ => e,
        })?;
        let (status, text) = word(line.strip_suffix(b"\r\n").ok_or(Error::Protocol)?);
        match status {
            b"+OK" => Ok(text.to_vec()),
            b"-ERR" if password_reply && maildrop_locked(text) => Err(IN_USE),
            b"-ERR" => Err(reason(text).unwrap_or(refused)),
            _ => Err(Error::Protocol),
        }
    }

    /// Reads the lines of a reply and removes the dots that were added to them.
    /// Only CRLF ends a line. If a bare LF did, the text of a message could end it
    /// early and pose as the replies that follow.
    fn content(&mut self, out: &mut Vec<u8>, limit: usize) -> Result<()> {
        const END: &[u8] = b".\r\n";
        let mut start = 0;
        loop {
            self.line(out, (limit + END.len()).saturating_sub(out.len()))?;
            if !out.ends_with(b"\r\n") {
                continue;
            }
            if &out[start..] == END {
                out.truncate(start);
                return self.silent();
            }
            if out[start] == b'.' {
                out.remove(start);
            }
            start = out.len();
        }
    }

    /// Appends everything up to the next LF.
    fn line(&mut self, out: &mut Vec<u8>, room: usize) -> Result<()> {
        let mut io = self.io.by_ref().take(room as u64);
        let read = io.read_until(b'\n', out).map_err(|_| Error::Offline)?;
        if read > 0 && out.ends_with(b"\n") {
            Ok(())
        } else if read == room {
            Err(Error::TooLarge)
        } else {
            Err(Error::Offline)
        }
    }

    /// A server only speaks when asked. Anything else that it sent would be taken
    /// for the reply to the next command.
    fn silent(&self) -> Result<()> {
        if self.io.buffer().is_empty() {
            Ok(())
        } else {
            Err(Error::Protocol)
        }
    }
}

// A server can still hold the previous page's session open on reconnect.
const IN_USE: Error = Error::RateLimited { retry_after: 30 };

/// RFC 1939 gives these two uncoded PASS failures for a busy maildrop.
/// Don't infer a transient failure from "locked" in an account error.
fn maildrop_locked(text: &[u8]) -> bool {
    let text = text.trim_ascii();
    let text = text.strip_suffix(b".").unwrap_or(text);
    text.eq_ignore_ascii_case(b"maildrop already locked")
        || text.eq_ignore_ascii_case(b"unable to lock maildrop")
}

/// Reads the response codes of RFC 2449 and RFC 3206.
fn reason(text: &[u8]) -> Option<Error> {
    let end = text.iter().position(|&b| b == b']')?;
    let code = text[..end].strip_prefix(b"[")?.to_ascii_uppercase();
    let mut levels = code.split(|&b| b == b'/');
    match (levels.next()?, levels.next()) {
        (b"AUTH", _) => Some(Error::Unauthorized),
        (b"SYS", Some(b"PERM")) => Some(Error::Forbidden),
        (b"SYS", _) => Some(Error::Server),
        (b"IN-USE", _) => Some(IN_USE),
        // The reply does not say how long to wait.
        (b"LOGIN-DELAY", _) => Some(Error::RateLimited { retry_after: 300 }),
        _ => None,
    }
}

/// Splits at the first space.
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let mut parts = text.splitn(2, |&b| b == b' ');
    let mut next = || parts.next().unwrap_or_default();
    (next(), next())
}

/// Reads a number. The standard parser would also accept a sign.
fn digits(text: &[u8]) -> Result<u64> {
    let text = std::str::from_utf8(text).map_err(|_| Error::Protocol)?;
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Protocol);
    }
    text.parse().map_err(|_| Error::Protocol)
}

/// Splits a listing into message numbers and values, most recent message first.
fn entries(text: &[u8], count: u32) -> Result<Vec<(u32, &[u8])>> {
    let mut entries = Vec::new();
    for line in text.split_inclusive(|&b| b == b'\n') {
        let (number, value) = word(line.strip_suffix(b"\r\n").ok_or(Error::Protocol)?);
        let number = u32::try_from(digits(number)?).map_err(|_| Error::Protocol)?;
        if !(1..=count).contains(&number) {
            return Err(Error::Protocol);
        }
        entries.push((number, value));
    }
    entries.sort_unstable_by_key(|entry| Reverse(entry.0));
    if entries.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(Error::Protocol);
    }
    Ok(entries)
}
