mod address;
pub(super) use address::address_offer;
mod delivery;
mod gmail_budget;
mod load;
mod search;
mod standard;
pub mod tracking;
use super::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use spoke_model::{Account, Provider};
use spoke_sync::{Client, Error as Remote, RemoteDraft, Transport};
use std::cmp::Reverse;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

// Cursor and next have different lifetimes. For Gmail the continuation embeds
// the original history anchor. Graph uses individual streams per folder.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Stream {
    folder: String,
    cursor: Option<String>,
    next: Option<String>,
    rounds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change_started: Option<i64>,
    // An Inbox delta only covers that folder. A rule can move a reply into
    // another folder before we see it. Remember which feeds still need a poll.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_since: Option<i64>,
    // Last completed Graph page, including the initial listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checked_at: Option<i64>,
    #[serde(default)]
    failures: u8,
}
impl Stream {
    fn incomplete(&self) -> bool {
        self.cursor.is_none()
            || self.next.is_some()
            || self.failures != 0
            || (self.folder == "inbox" && self.pending_since.is_some())
    }

    /// New mail is still arriving page by page. A first listing also has a
    /// continuation, but it leads to older mail. A failing feed waits its turn.
    fn live(&self) -> bool {
        self.failures == 0 && self.cursor.is_some() && self.next.is_some()
    }
    /// The provider dropped the cursor, so the feed is listed again from its
    /// newest mail. A first listing has no start time.
    fn relisting(&self) -> bool {
        self.failures == 0 && self.cursor.is_none() && self.change_started.is_some()
    }
}

const GMAIL_LIST_PAGES: u8 = 3;

// While Gmail lists old messages, the main stream owns the opaque list
// continuation. History has its own anchor, page token and retry count.
#[derive(Serialize, Deserialize)]
struct GmailHistory {
    feed: Stream,
    listed: u8,
}

impl GmailHistory {
    fn due(&self, poll: Poll) -> bool {
        // Reserve a listing turn even across consecutive one-page wakes.
        self.listed > 0
            && (self.listed >= GMAIL_LIST_PAGES
                || self.feed.next.is_some()
                || matches!(poll, Poll::Wake | Poll::ReceiveOnly(Slot::Inbox)))
    }
}

#[derive(Default, Serialize, Deserialize)]
struct SyncState {
    streams: Vec<Stream>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gmail_history: Option<GmailHistory>,
    turn: usize,
    discovered: i64,
    #[serde(default)]
    retry_discovery: i64,
    /// A write or folder walk took the entire last wake. The next wake
    /// can arrive long after the retry time, so reserve a read across restarts.
    #[serde(default)]
    read_first: bool,
    #[serde(default)]
    last_inbox_check: i64,
    /// A failed attempt can reserve a turn, but only a committed read
    /// can tell someone when we last checked their Inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inbox_checked_at: Option<i64>,
    /// First-page IDs already hydrated while Graph is still listing older mail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inbox_head: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inbox_oldest: Option<i64>,
    /// Completion time of the last check past an Inbox page boundary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inbox_ties_checked: Option<i64>,
    /// Start time of the most recent front page and work left from that check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    inbox_scan: Option<(i64, spoke_sync::InboxScan)>,
    /// The OS can stop a wake before the front request returns a page.
    #[serde(default)]
    front_pending: bool,
    /// A cached page ended the front check without closing a gap. Keep
    /// this with the mailbox, since the next scan or delta may expire.
    #[serde(default)]
    inbox_gap: bool,
    #[serde(default)]
    head_failures: u8,
    /// A successful continuation says nothing about a failing body in the
    /// newest batch. Keep its retry count across older pages and restarts.
    #[serde(default)]
    front_failures: u8,
    /// A one-page wake might always be longer than the Inbox polling interval.
    #[serde(default)]
    resume_import: bool,
}

/// Alerts can fetch new mail, but must never flush the outbox or write remote edits.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum SyncMode {
    Foreground,
    /// First page of a launch or an explicit refresh.
    InboxFirst,
    Background,
    BackgroundInboxFirst,
    ReceiveOnly,
}

/// Which folder a page is spent on. Anything but `Rotation` borrows the page
/// and falls back to the saved rotation when it has no folder to offer.
#[derive(Clone, Copy)]
enum Slot {
    Inbox,
    Live,
    // Like Live, after both Inbox and the saved rotation have had a turn.
    AfterRotation,
    Rotation,
    Spare,
}
impl Slot {
    /// One check has eight pages. Two always go to the rotation, so that a feed
    /// without an end cannot keep the other folders from being read.
    fn of(page: usize) -> Self {
        match page {
            0 => Self::Inbox,
            3 => Self::AfterRotation,
            _ if page % 3 == 2 => Self::Rotation,
            _ => Self::Live,
        }
    }
}

#[derive(Clone, Copy)]
enum Poll {
    Foreground(i64),
    InboxFirst {
        background: bool,
    },
    /// The first page of an ordinary background check.
    Wake,
    Continue(Slot),
    ReceiveOnly(Slot),
}

impl Poll {
    fn foreground(self) -> bool {
        matches!(
            self,
            Self::Foreground(_) | Self::InboxFirst { background: false }
        )
    }
}

impl SyncState {
    // A partial first listing may still contain more messages at its
    // oldest timestamp. It only establishes a strict boundary.
    fn inbox_boundary(&self) -> impl Fn(i64) -> bool + use<> {
        let established = self
            .streams
            .iter()
            .any(|s| s.folder == "inbox" && s.cursor.is_some());
        let edge = self.inbox_oldest;
        move |at| established || edge.is_some_and(|oldest| at > oldest)
    }

    fn inbox_due(&self, clock: i64) -> bool {
        !(0..15).contains(&clock.saturating_sub(self.last_inbox_check))
    }

    fn front_due(&self, poll: Poll) -> bool {
        let clock = match poll {
            Poll::InboxFirst { .. } => return true,
            Poll::Foreground(t) => t,
            _ => now(),
        };
        self.head_failures == 0 && self.inbox_due(clock)
    }

    fn reads_front(&self, poll: Poll) -> bool {
        matches!(poll, Poll::InboxFirst { .. })
            || self
                .inbox_scan
                .as_ref()
                .is_none_or(|(_, scan)| scan.reads_front(self.front_due(poll)))
    }

    fn inbox_failures(&self, poll: Poll) -> u8 {
        if self.reads_front(poll) {
            self.front_failures
        } else {
            self.head_failures
        }
    }

    fn check_head(&self, poll: Poll) -> bool {
        let clock = match poll {
            // Check the newest mail even if the last automatic poll was recent.
            // The next ordinary page still owes the Inbox its saved continuation.
            Poll::InboxFirst { .. } => return self.paging_inbox(),
            Poll::Foreground(clock) => clock,
            Poll::Wake
            | Poll::ReceiveOnly(Slot::Inbox | Slot::Live | Slot::AfterRotation)
            | Poll::Continue(Slot::Live | Slot::AfterRotation) => now(),
            _ => return false,
        };
        // An interrupted burst can stay active for many turns. Let an
        // overdue folder listing run in its usual slot between batches.
        if self.inbox_scan.is_some() && self.discovery_due(clock) && self.discover_before(poll) {
            return false;
        }
        !self.resume_import
            && (self.inbox_due(clock)
                || (self.inbox_scan.is_some() && self.inbox_failures(poll) == 0))
            && self.paging_inbox()
    }

    fn paging_inbox(&self) -> bool {
        // A saved nextLink can belong to the first import or to a later
        // batch of changes. Neither can see arrivals after the batch began.
        self.streams
            .iter()
            .any(|stream| stream.folder == "inbox" && stream.next.is_some())
    }

    fn discovery_due(&self, clock: i64) -> bool {
        !self.read_first
            && self.discovered.saturating_add(3600) < clock
            && self.retry_discovery <= clock
    }

    // A slow folder listing can use up an entire wake. Check known feeds
    // first, even when the previous retry time expired while the device slept.
    fn discover_before(&self, poll: Poll) -> bool {
        match poll {
            Poll::Foreground(clock) => {
                // A second account can take longer than the Inbox interval.
                // Once we checked Inbox after discovery came due, let it proceed.
                // While catching up across multiple Inbox batches, pair
                // discovery with the older page we already owe the import.
                (!self.resume_import || self.inbox_scan.is_some())
                    && (!self.inbox_due(clock)
                        || self.last_inbox_check
                            > self
                                .discovered
                                .saturating_add(3600)
                                .max(self.retry_discovery))
            }
            Poll::InboxFirst { .. } | Poll::Wake | Poll::ReceiveOnly(Slot::Inbox) => false,
            Poll::Continue(slot) | Poll::ReceiveOnly(slot) => {
                self.discovered == 0 || matches!(slot, Slot::AfterRotation | Slot::Spare)
            }
        }
    }

    fn index(&self, poll: Poll) -> usize {
        let turn = self.turn % self.streams.len().max(1);
        let slot = match poll {
            Poll::InboxFirst { .. } | Poll::Wake => Slot::Inbox,
            Poll::Continue(slot) | Poll::ReceiveOnly(slot) => slot,
            // A slow front read may already have consumed the full interval.
            // Give the saved rotation a page even if Inbox is due again.
            Poll::Foreground(time) if !self.resume_import && self.inbox_due(time) => Slot::Inbox,
            Poll::Foreground(_) => Slot::Rotation,
        };
        match slot {
            Slot::Inbox => self.streams.iter().position(|s| s.folder == "inbox"),
            Slot::Live | Slot::AfterRotation => self.live(turn),
            Slot::Spare => self.stale_folder(),
            Slot::Rotation => None,
        }
        .unwrap_or_else(|| self.unchecked_after_wrap().unwrap_or(turn))
    }

    // A new Inbox check can interrupt a rotation after earlier folders have
    // already had their turn. Finish those feeds after wrapping back to Inbox.
    fn unchecked_after_wrap(&self) -> Option<usize> {
        if self.turn != 0 {
            return None;
        }
        self.streams.iter().position(|s| s.pending_since.is_some())
    }

    /// The inbox first, then the feed that started last. An older one may be
    /// endless. Equal feeds follow the rotation.
    fn live(&self, turn: usize) -> Option<usize> {
        let count = self.streams.len();
        (0..count)
            .map(|step| (turn + step) % count)
            .filter(|&i| {
                let stream = &self.streams[i];
                // Read the newest page immediately after a cursor expires.
                // Older pages can go back to the normal folder rotation.
                stream.live() || (stream.relisting() && stream.next.is_none())
            })
            .min_by_key(|&i| {
                let stream = &self.streams[i];
                (stream.folder != "inbox", Reverse(stream.change_started))
            })
    }

    fn begin_folder_pass(&mut self, clock: i64) {
        // A borrowed check shortly after the last one continues the same
        // pass. After a long suspension earlier folders need a fresh check.
        if self
            .streams
            .iter()
            .any(|s| s.pending_since.is_some_and(|at| settle_window(at, clock)))
        {
            return;
        }
        // Each wake starts with Inbox. After wrapping, only renew the wait
        // for the folders still outstanding. Reopening the entire pass on
        // every wake would prevent larger accounts from ever reaching rest.
        let finishing = self.unchecked_after_wrap().is_some();
        for stream in &mut self.streams {
            if finishing && stream.pending_since.is_none() {
                continue;
            }
            // Paged deltas have their own wait. Initial backfill and broken
            // feeds keep their turn but must not hold up an alert.
            stream.pending_since = (stream.folder != "inbox"
                && stream.cursor.is_some()
                && stream.next.is_none()
                && stream.failures == 0)
                .then_some(clock);
        }
    }

    // A wake may finish a rotation that started before the device slept.
    // Use any leftover pages for the oldest checks, without reopening the
    // rotation. A large, quiet mailbox must still reach more=false.
    fn stale_folder(&self) -> Option<usize> {
        let inbox = self.streams.iter().find(|s| s.folder == "inbox")?;
        if inbox.failures != 0 || inbox.cursor.is_none() {
            return None;
        }
        self.streams
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.folder != "inbox"
                    && s.failures == 0
                    && s.cursor.is_some()
                    && s.next.is_none()
                    && s.pending_since.is_none()
                    && self
                        .last_inbox_check
                        .saturating_sub(s.checked_at.unwrap_or_default())
                        >= SETTLE_SECONDS
            })
            .min_by_key(|(_, s)| s.checked_at)
            .map(|(index, _)| index)
    }

    fn more(&self, graph: bool) -> bool {
        if !graph {
            // A successful page can hand off to a feed that still needs a retry.
            return self.streams.iter().any(Stream::incomplete);
        }
        (self.discovered == 0 && self.retry_discovery == 0)
            || self.streams.iter().any(|stream| {
                stream.pending_since.is_some()
                    || (stream.failures == 0 && (stream.cursor.is_none() || stream.next.is_some()))
            })
            || self.turn != 0
    }
}
#[derive(Default, Serialize, Deserialize)]
struct Search {
    query: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder: Option<String>,
    next: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    deferred: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retry: Vec<String>,
    hits: usize,
    #[serde(default)]
    limited: bool,
}
struct Lease<'a>(&'a Mutex<HashSet<String>>, String);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if let Ok(mut busy) = self.0.lock() {
            busy.remove(&self.1);
        }
    }
}
fn identity(p: Provider, subject: &str) -> String {
    let scheme = match p {
        Provider::Gmail => "gmail",
        Provider::Graph => "graph",
        Provider::Imap => "imap",
        Provider::Pop3 => "pop3",
    };
    format!("{scheme}-{:x}", Sha256::digest(subject.as_bytes()))
}
// A failing folder must not block a healthy inbox or cause a
// lower-fidelity import from a different folder.
fn content_failures(m: &Mailbox, poll: Poll) -> Result<u8> {
    let cursor = m.get::<SyncState>("sync")?.unwrap_or_default();
    if cursor.check_head(poll) {
        return Ok(cursor.inbox_failures(poll));
    }
    if let Some(history) = cursor.gmail_history.as_ref().filter(|h| h.due(poll)) {
        return Ok(history.feed.failures);
    }
    let index = cursor.index(poll);
    Ok(cursor
        .streams
        .get(index)
        .map_or(0, |stream| stream.failures))
}
fn temporary(e: Remote) -> bool {
    matches!(
        e,
        Remote::RateLimited { .. }
            | Remote::Server
            | Remote::Offline
            | Remote::Unauthorized
            | Remote::WindowClosed
    )
}
pub(super) fn record_result(
    state: &mut State,
    id: &str,
    generation: &str,
    result: &Result<Value>,
) -> Result<()> {
    let m = state.store.mailbox(id)?;
    if m.generation != generation {
        return Err(Error::WrongAccount);
    }
    // Cancelling a local search says nothing about the connection. Keep a
    // previous failure visible until a provider request actually completes.
    if matches!(result, Err(Error::Cancelled)) {
        return Ok(());
    }
    let offline = matches!(
        result,
        Err(Error::Offline | Error::Unauthorized | Error::AddressChanged)
    );
    if m.get::<bool>("offline")?.unwrap_or(false) != offline {
        m.set("offline", &offline)?;
        state.changed(vec![]);
    }
    let m = state.store.mailbox(id)?;
    // A successful page can be followed by a throttled sender lookup.
    // Keep any fresh provider deadline, including one set during cancellation.
    let deadline = m.get::<i64>("retryAfter")?.unwrap_or(0);
    if result.is_ok() && deadline <= now() {
        m.clear("retryAfter")?;
    }
    if matches!(result, Err(Error::RateLimited)) && deadline <= now() {
        m.set("retryAfter", &(now() + 60))?;
    }
    Ok(())
}

// More work may mean years of older mail or just another outgoing edit.
// A change feed with a continuation or a replacement for an expired cursor
// can still deliver replies. Graph also tracks the pass across folders.
fn change_start(previous: Option<i64>, live: bool, more: bool, clock: i64) -> Option<i64> {
    (more && (live || previous.is_some())).then(|| previous.unwrap_or(clock))
}

/// Losing a cursor starts a listing with the newest mail, where a reply may be.
/// If that listing expires in turn, its wait goes on and does not start over.
/// A first sync had no cursor to lose and never gets a start.
fn relist_start(previous: Option<i64>, had_cursor: bool, clock: i64) -> Option<i64> {
    if had_cursor { Some(clock) } else { previous }
}

/// How long an alert may wait for a feed that is still delivering changes.
const SETTLE_SECONDS: i64 = 45;
const ALERT_HOLD: &str = "reminderAlertHold.v1";

/// When an alert was first held back. The ID stands for a group of reminders
/// and changes when another one joins. The revision also changes when one is
/// answered, which must not restart the wait for the rest.
#[derive(Serialize, Deserialize)]
struct Hold {
    id: String,
    since: i64,
}

fn settle_window(start: i64, clock: i64) -> bool {
    (0..SETTLE_SECONDS).contains(&clock.saturating_sub(start))
}

pub(super) fn alert_for_mailbox(m: &Mailbox, clock: i64) -> Result<spoke_store::alerts::Alert> {
    let mut alert = m.reminder_alert(clock)?;
    if alert.notify
        && !m.account.sample
        && let Some(id) = alert.id.as_deref()
        && settling(m, clock)?
        && may_hold(m, id, clock)?
    {
        // Keep the same ID and revision. A following page can cancel this
        // reminder, and a completed feed should release it immediately.
        alert.notify = false;
    }
    Ok(alert)
}

/// One feed after another can settle for hours. Every alert has a single wait,
/// saved with the mailbox so that a restart does not begin another.
fn may_hold(m: &Mailbox, id: &str, clock: i64) -> Result<bool> {
    let since = match m.get::<Hold>(ALERT_HOLD)? {
        Some(hold) if hold.id == id => hold.since,
        _ => {
            let id = id.to_owned();
            m.set(ALERT_HOLD, &Hold { id, since: clock })?;
            clock
        }
    };
    Ok(settle_window(since, clock))
}

fn settling(m: &Mailbox, clock: i64) -> Result<bool> {
    if m.status()?.1 || m.get::<i64>("retryAfter")?.is_some_and(|at| at > clock) {
        return Ok(false);
    }
    // Don't silence a reminder indefinitely on a broken or very busy feed.
    let recent = |start: Option<i64>| start.is_some_and(|start| settle_window(start, clock));
    if m.account.provider.is_standard() {
        return Ok(recent(standard::change_started(m)?));
    }
    // A reply can have been moved by another client before we see it. Any fresh
    // feed may bring it, whatever an older one is still doing.
    Ok(m.get::<SyncState>("sync")?.is_some_and(|sync| {
        let history = sync.gmail_history.iter().map(|h| &h.feed);
        sync.streams.iter().chain(history).any(|s| {
            recent(s.pending_since) || ((s.live() || s.relisting()) && recent(s.change_started))
        }) || (settle_window(sync.last_inbox_check, clock) && sync.stale_folder().is_some())
    }))
}

pub(super) fn inbox_checked_at(m: &Mailbox, clock: i64) -> Result<Option<i64>> {
    if m.account.sample || m.account.provider.is_standard() {
        return Ok(None);
    }
    // Status only needs the time. Skip allocating folder and history cursors.
    #[derive(Deserialize)]
    struct Check {
        inbox_checked_at: Option<i64>,
    }
    Ok(m.get::<Check>("sync")?
        .and_then(|s| s.inbox_checked_at)
        .filter(|at| *at > 0 && *at <= clock))
}

fn record_refresh(m: &Mailbox, result: &Result<Value>) -> Result<()> {
    // Search traffic and old cached snapshots cannot certify today's inbox.
    if matches!(result, Ok(page) if page["incomplete"] == false && page["more"] == false)
        && m.status()? == (false, false)
    {
        let at = now();
        m.set("lastFullRefresh", &at)?;
        m.record_clearance(at)?;
    } else {
        m.invalidate_refresh()?;
    }
    Ok(())
}

/// A rejected incoming login blocks the entire refresh. A rejected SMTP
/// login blocks only delivery. Neither can be fixed by a send timer.
pub(super) fn next_send_at(m: &Mailbox) -> Result<Option<i64>> {
    let Some(due) = m.next_send_at()? else {
        return Ok(None);
    };
    if m.delivery_needs_sign_in()? {
        return Ok(None);
    }
    Ok(Some(
        due.max(m.get::<i64>("retryAfter")?.unwrap_or(0))
            .max(m.get::<i64>("smtpRetryAfter")?.unwrap_or(0)),
    ))
}

impl State {
    // An expired cursor, a throttle or a failed refresh can change what the
    // user should see without returning any new messages.
    fn mark_incomplete(&mut self, id: &str) -> Result<()> {
        let m = self.store.mailbox(id)?;
        if m.get::<bool>("incomplete")? != Some(true) {
            m.set("incomplete", &true)?;
            self.changed(vec![]);
        }
        Ok(())
    }
}

/// A page and the cursor that describes it must reach the cache together.
pub(super) fn commit_page(
    state: &mut State,
    id: &str,
    page: &model::Page,
    cursor: &str,
    more: bool,
) -> Result<(usize, u32)> {
    commit_mail_page(state, id, page, cursor, more, None)
}

fn commit_mail_page(
    state: &mut State,
    id: &str,
    page: &model::Page,
    cursor: &str,
    more: bool,
    live_inbox: Option<&dyn Fn(&model::Message) -> bool>,
) -> Result<(usize, u32)> {
    let m = state.store.mailbox_mut(id)?;
    let was_incomplete = m.get::<bool>("incomplete")?.unwrap_or(!m.account.sample);
    let removed = if m.account.provider == Provider::Graph {
        page.removed.as_slice()
    } else {
        &[]
    };
    let mut arrivals = Vec::new();
    let touched = if m.account.provider == Provider::Imap {
        let inventory = page
            .next
            .as_deref()
            .or(page.cursor.as_deref())
            .map(spoke_sync::standard::ImapInventory::read)
            .unwrap_or_default();
        let replaces = |new: &str, old: &str| inventory.supersedes(new, old);
        m.apply_imap_inventory(
            page,
            cursor,
            more.then_some(&inventory.complete),
            (more && inventory.has_retirements()).then_some(&replaces),
            &|uid| inventory.same_generation(uid),
        )?
    } else if let Some(qualifies) = live_inbox {
        let changes = m.apply_inbox_changes(page, cursor, !more, qualifies)?;
        arrivals = changes.arrivals;
        if m.account.provider == Provider::Gmail && !changes.threads.is_empty() {
            state.arrivals.confirm_history(
                id,
                state.version.load(Ordering::Relaxed) + 1,
                page,
                qualifies,
            );
        }
        changes.threads
    } else {
        m.apply_sync(page, cursor, !more)?
    };
    let n = touched.len();
    if n != 0 || was_incomplete != more {
        let keys = touched
            .into_iter()
            .map(|thread_id| ThreadKey {
                account_id: id.to_owned(),
                thread_id,
            })
            .collect();
        // Register before publishing the change cursor. List readers can
        // only observe arrivals up to the version captured before their read.
        state.arrivals.record(
            id,
            state.version.load(Ordering::Relaxed) + 1,
            arrivals,
            removed,
        );
        state.changed(keys);
    }
    let m = state.store.mailbox(id)?;
    // Report immediate work only. A blocked write stays visible in pending_counts
    // without causing every client to re-fetch its whole inbox in a tight loop.
    let pending = if m.get::<i64>("writeRetryAfter")?.unwrap_or(0) > now() {
        0
    } else {
        m.ready_edits()?
    };
    Ok((n, pending))
}

impl Engine {
    pub(super) fn connect(
        &self,
        provider: Provider,
        token: String,
        expected: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        check(cancel)?;
        if provider.is_standard() {
            return Err(Error::Invalid);
        }
        let p = Client::profile(provider, token)?;
        self.accept_profile(provider, p, expected, cancel)
    }

    fn accept_profile(
        &self,
        provider: Provider,
        p: spoke_sync::Profile,
        expected: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        let id = identity(provider, &p.id);
        if expected.as_ref().is_some_and(|e| *e != id) {
            return Err(Error::WrongAccount);
        }
        let mut s = self.lock()?;
        check(cancel)?;
        if expected.is_some() {
            s.store.mailbox(&id)?;
        }
        if s.store.accounts().iter().any(|old| {
            old.provider == provider
                && old.id != id
                && std::iter::once(&old.email)
                    .chain(&old.aliases)
                    .any(|addr| addr.eq_ignore_ascii_case(&p.email))
        }) {
            // A different person now owns this address. Never merge their
            // credentials or cached data with the previous mailbox.
            return Err(Error::WrongAccount);
        }
        if let Ok(m) = s.store.mailbox(&id) {
            if m.account.sample
                || m.account.provider != provider
                || m.get::<String>("subject")?
                    .is_some_and(|subject| subject != p.id)
            {
                return Err(Error::WrongAccount);
            }
            if !m.account.email.eq_ignore_ascii_case(&p.email) {
                address::offer(m, &p)?;
                s.changed(vec![]);
                return Err(Error::AddressChanged);
            }
            m.clear("addressChange")?;
        }
        let a = Account {
            id: id.clone(),
            provider,
            email: p.email,
            name: p.name,
            signature: String::new(),
            aliases: vec![],
            sample: false,
        };
        s.store.register(a)?;
        let m = s.store.mailbox(&id)?;
        m.set("subject", &p.id)?;
        m.set("offline", &false)?;
        let profile = value(&m.account)?;
        s.changed(vec![]);
        Ok(profile)
    }
    pub(super) fn online(
        &self,
        id: &str,
        token: String,
        query: Option<String>,
        mode: SyncMode,
        cancel: &Cancel,
    ) -> Result<Value> {
        let token = Zeroizing::new(token);
        let (account, generation, subject, pending) = {
            let s = self.lock()?;
            let m = s.store.mailbox(id)?;
            if m.account.sample || m.account.provider.is_standard() {
                return Err(Error::WrongAccount);
            }
            if m.get::<i64>("retryAfter")?.unwrap_or(0) > now() {
                return Err(Error::RateLimited);
            }
            let subject = m.get::<String>("subject")?.ok_or(Error::Unauthorized)?;
            if identity(m.account.provider, &subject) != id {
                return Err(Error::WrongAccount);
            }
            let pending = address::address_offer(m)?.map(|offer| offer.challenge);
            if !self
                .busy
                .lock()
                .map_err(|_| Error::Internal)?
                .insert(id.to_owned())
            {
                return Err(Error::Conflict);
            }
            (m.account.clone(), m.generation.clone(), subject, pending)
        };
        let _lease = Lease(&self.busy, id.to_owned());
        let refreshing = query.is_none();
        let result = (|| {
            check(cancel)?;
            let deadline = Instant::now() + Duration::from_secs(20);
            let foreground = matches!(mode, SyncMode::Foreground | SyncMode::InboxFirst);
            let mut client = if !foreground || !refreshing {
                Client::background(account.clone(), token.to_string(), &subject, deadline)
            } else {
                Client::new_bound(account.clone(), token.to_string(), &subject)
            }
            .map_err(|err| self.network_error(id, err))?;
            check(cancel)?;
            if !foreground {
                return self.background(&account, &mut client, cancel, deadline, mode);
            }
            let page = self.foreground_page(&account, &mut client, query, cancel, mode)?;
            // Mail is committed first. An optional settings endpoint failing
            // must never prevent primary-address mail or mark a page missing.
            if refreshing
                && account.provider == Provider::Gmail
                && page.get("resumeAt").is_none()
                && !cancel.load(Ordering::Acquire)
            {
                let _ = self.refresh_senders(&account, &generation, now(), || {
                    client.discover_gmail_senders(Instant::now() + Duration::from_secs(4))
                });
            }
            Ok(page)
        })();
        let mut s = self.lock()?;
        record_result(&mut s, id, &generation, &result)?;
        // A newer interactive login may have offered a different address while
        // this request was in progress. Only clear the offer we started with.
        if result.is_ok()
            && let Some(prior) = pending
        {
            address::clear_matching(s.store.mailbox(id)?, &prior)?;
        }
        if refreshing {
            record_refresh(s.store.mailbox(id)?, &result)?;
        }
        result
    }

    fn refresh_senders(
        &self,
        account: &Account,
        generation: &str,
        clock: i64,
        fetch: impl FnOnce() -> spoke_sync::Result<Vec<String>>,
    ) -> Result<()> {
        {
            let state = self.lock()?;
            let m = state.store.mailbox(&account.id)?;
            if m.generation != generation || !m.account.email.eq_ignore_ascii_case(&account.email) {
                return Err(Error::WrongAccount);
            }
            if !m.sender_check_due(clock)? {
                return Ok(());
            }
            // Do not repeat a failed request on every backfill page.
            m.set("gmailSenderCheck", &clock)?;
        }
        let verified = fetch();
        let state = self.lock()?;
        let m = state.store.mailbox(&account.id)?;
        if m.generation != generation {
            return Err(Error::WrongAccount);
        }
        if let Err(err @ Remote::RateLimited { .. }) = &verified {
            m.set("retryAfter", &delivery::retry_at(*err))?;
        }
        m.set_gmail_senders(&account.email, verified?, clock)?;
        Ok(())
    }

    /// Read the inbox first, then follow feeds that are still delivering new
    /// mail, while the saved folder rotation keeps its share of the pages.
    /// Reuse the verified connection, but never resubmit writes for each page.
    fn background<T: Transport>(
        &self,
        a: &Account,
        client: &mut Client<T>,
        cancel: &Cancel,
        deadline: Instant,
        mode: SyncMode,
    ) -> Result<Value> {
        let mut changed = 0u64;
        let mut result = json!({"changed":0, "more":true, "incomplete":true});
        for page in 0..8 {
            check(cancel)?;
            if deadline.saturating_duration_since(Instant::now()) < Duration::from_millis(500) {
                break;
            }
            let (poll, failures) = if result["more"] == true {
                let poll = match (page, mode) {
                    (_, SyncMode::ReceiveOnly) => Poll::ReceiveOnly(Slot::of(page)),
                    // A reconnect can resume a requested Inbox check while the app
                    // is inactive. Keep the wake deadline and ordinary continuation pages.
                    (0, SyncMode::BackgroundInboxFirst) if a.provider == Provider::Graph => {
                        Poll::InboxFirst { background: true }
                    }
                    (0, _) => Poll::Wake,
                    _ => Poll::Continue(Slot::of(page)),
                };
                let failures = content_failures(self.lock()?.store.mailbox(&a.id)?, poll)?;
                (poll, failures)
            } else {
                if a.provider != Provider::Graph
                    || !self
                        .lock()?
                        .store
                        .mailbox(&a.id)?
                        .get::<SyncState>("sync")?
                        .is_some_and(|sync| {
                            sync.stale_folder().is_some() || sync.discovery_due(now())
                        })
                {
                    break;
                }
                (Poll::ReceiveOnly(Slot::Spare), 0)
            };
            client.set_content_retry(failures >= 2);
            result = match self.pull_page(a, client, None, cancel, poll) {
                Err(Error::Cancelled) if !cancel.load(Ordering::Acquire) => break,
                other => other?,
            };
            changed += result["changed"].as_u64().ok_or(Error::Internal)?;
        }
        result["changed"] = json!(changed);
        Ok(result)
    }

    fn foreground_page<T: Transport>(
        &self,
        account: &Account,
        client: &mut Client<T>,
        query: Option<String>,
        cancel: &Cancel,
        mode: SyncMode,
    ) -> Result<Value> {
        // Use the same slot for retries and the actual request even if pushing
        // local changes takes us past the priority threshold.
        let poll = if mode == SyncMode::InboxFirst
            && account.provider == Provider::Graph
            && query.is_none()
        {
            Poll::InboxFirst { background: false }
        } else {
            Poll::Foreground(now())
        };
        if query.is_none() {
            let failures = content_failures(self.lock()?.store.mailbox(&account.id)?, poll)?;
            client.set_content_retry(failures >= 2);
        }
        self.pull_page(account, client, query, cancel, poll)
    }

    #[cfg(test)]
    fn pull<T: Transport>(
        &self,
        a: &Account,
        client: &Client<T>,
        query: Option<String>,
        cancel: &Cancel,
    ) -> Result<Value> {
        self.pull_page(a, client, query, cancel, Poll::Foreground(now()))
    }

    fn pull_page<T: Transport>(
        &self,
        a: &Account,
        client: &Client<T>,
        query: Option<String>,
        cancel: &Cancel,
        poll: Poll,
    ) -> Result<Value> {
        let id = &a.id;
        let graph = a.provider == Provider::Graph;
        if let Some(q) = query {
            return search::pull(self, a, client, q, cancel);
        }
        check(cancel)?;
        let (mut cursor, sent_yielded) = {
            let state = self.lock()?;
            let m = state.store.mailbox(id)?;
            (
                m.get::<SyncState>("sync")?.unwrap_or_default(),
                m.get::<bool>("reconcileYield")? == Some(true),
            )
        };
        if matches!(
            poll,
            Poll::Foreground(_) | Poll::InboxFirst { .. } | Poll::Wake
        ) && !cursor.read_first
        {
            self.push(id, client, cancel, Some(&mut cursor))?;
        }
        check(cancel)?;
        // Reserve one attempt, not a successful download. If the network
        // repeatedly drops during reads, writes must still get their turn.
        let read_first = cursor.read_first;
        if read_first {
            cursor.read_first = false;
            self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
        }
        if sent_yielded {
            self.lock()?.store.mailbox(id)?.clear("reconcileYield")?;
        }
        if cursor.streams.is_empty() {
            cursor.streams.push(Stream {
                folder: if graph { "inbox" } else { "all" }.into(),
                ..Default::default()
            });
        } else if graph && cursor.check_head(poll) {
            // A nextLink continues an earlier request. Check the newest mail
            // separately, without replacing the continuation or rotating folders.
            let clock = now();
            let fresh = cursor.front_due(poll);
            let live = cursor.inbox_boundary();
            cursor.resume_import = true;
            let resume = cursor.inbox_scan.as_ref().map(|(_, scan)| scan);
            let at_front = cursor.reads_front(poll);
            // An automatic poll alternates the newest arrivals with saved gaps.
            // A second tap should still check the newest mail, keeping both links.
            let peek = resume.filter(|s| !s.at_front() && (at_front || s.needs_front(fresh)));
            // A failed gap uses this clock to schedule its retry. Checking
            // newer mail in the meantime must not keep moving that deadline.
            let retrying_gap = peek.is_some() && at_front && cursor.head_failures != 0;
            if at_front && !retrying_gap {
                cursor.last_inbox_check = clock;
            }
            // A saved continuation cannot satisfy a refresh interrupted here.
            cursor.front_pending |= at_front;
            self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
            let checked = match &cursor.inbox_scan {
                Some((when, scan)) if !scan.at_front() => *when,
                _ => cursor.last_inbox_check,
            };
            // Consult only the IDs on this page. A failed cache lookup costs a
            // repeat download but cannot cause us to skip a message.
            let cached = |ids: &[&str]| {
                self.lock()
                    .and_then(|state| Ok(state.store.mailbox(id)?.cached_inbox_ids(ids)?))
                    .unwrap_or_default()
            };
            let fetched = match peek {
                Some(saved) => client.graph_inbox_arrivals_cached(saved, fresh, 12, &cached),
                None => {
                    // Equal timestamps have no stable secondary order. Periodically
                    // check past an unchanged page without restarting a saved walk.
                    // A short wake has to leave room for the import.
                    let probe = (poll.foreground()
                        && resume.is_none()
                        && cursor.inbox_ties_checked.is_none_or(|finished| {
                            !(0..60).contains(&clock.saturating_sub(finished))
                        }))
                    .then(|| spoke_sync::InboxScan::check_ties(cursor.inbox_oldest));
                    client.graph_inbox_batch_cached(
                        &cursor.inbox_head,
                        cursor.inbox_oldest,
                        resume.or(probe.as_ref()),
                        12,
                        &cached,
                    )
                }
            };
            let (page, mut scan) = match fetched {
                Ok(result) => result,
                Err(Remote::Expired) if resume.is_some() => {
                    // Only this Inbox check expired. Keep the original import intact.
                    if let Some((_, scan)) = &mut cursor.inbox_scan {
                        scan.restart();
                    }
                    self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
                    return Ok(
                        json!({"changed":0, "more":true, "incomplete":true, "recovering":true}),
                    );
                }
                Err(e) => {
                    let damaged =
                        matches!(e, Remote::Server | Remote::Forbidden | Remote::Protocol);
                    if damaged || matches!(e, Remote::Offline | Remote::Invalid) {
                        if at_front {
                            cursor.front_failures = cursor.front_failures.saturating_add(1);
                            if let Some((_, scan)) = &mut cursor.inbox_scan {
                                scan.yield_to_gap();
                            }
                        } else {
                            cursor.head_failures = cursor.head_failures.saturating_add(1);
                        }
                        if !retrying_gap {
                            cursor.last_inbox_check = clock;
                        }
                        // The third attempt can still recover a broken body
                        // from its headers. Only then abandon a failing link.
                        if !at_front
                            && cursor.head_failures >= 3
                            && let Some((_, scan)) = &mut cursor.inbox_scan
                        {
                            scan.restart();
                        }
                        self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
                    }
                    if damaged {
                        check(cancel)?;
                        return Ok(
                            json!({"changed":0, "more":true, "incomplete":true, "partial":true}),
                        );
                    }
                    return Err(self.network_error(id, e));
                }
            };
            check(cancel)?;
            if !retrying_gap {
                cursor.head_failures = 0;
            }
            if at_front {
                cursor.front_failures = 0;
                cursor.front_pending = false;
            }
            if cursor.inbox_head.is_empty()
                && cursor.inbox_oldest.is_none()
                && scan.advanced_past_replay()
                && (page.messages.is_empty()
                    || cursor
                        .streams
                        .iter()
                        .any(|s| s.folder == "inbox" && s.cursor.is_none()))
            {
                // Leave history to the initial import. For an established
                // Inbox, follow new arrivals until a whole page is cached.
                // Neither case proves the next delta has no more arrivals.
                cursor.inbox_gap = true;
                cursor.inbox_scan = scan.take_arrivals().map(|newer| (checked, newer));
            } else if scan.pending() {
                cursor.inbox_scan = Some((checked, scan));
            } else {
                cursor.inbox_scan = scan.take_arrivals().map(|newer| (checked, newer));
                // Finishing newer arrivals does not fill an older unverified gap.
                if !cursor.inbox_gap {
                    cursor.inbox_checked_at = Some(checked);
                    if scan.checked_ties() {
                        cursor.inbox_ties_checked = Some(clock);
                    }
                    (cursor.inbox_head, cursor.inbox_oldest) = scan.boundary();
                }
            }
            let mut state = self.lock()?;
            check(cancel)?;
            let (changed, _) = commit_mail_page(
                &mut state,
                id,
                &page,
                &serde_json::to_string(&cursor)?,
                true,
                Some(&|message| live(message.at)),
            )?;
            return Ok(json!({"more":true,"changed":changed,"incomplete":true}));
        } else if graph
            && !read_first
            && !sent_yielded
            && cursor.discovery_due(now())
            && cursor.discover_before(poll)
        {
            // A continuation already used this wake for mail. Reserving the
            // next one as well would repeatedly skip the outgoing queue.
            cursor.retry_discovery = now() + 300;
            cursor.read_first = poll.foreground();
            self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
            let folders = match client.folders() {
                Ok(folders) => {
                    cursor.discovered = now();
                    cursor.retry_discovery = 0;
                    cursor.read_first = false;
                    folders
                }
                Err(
                    e @ (Remote::Offline
                    | Remote::Unauthorized
                    | Remote::RateLimited { .. }
                    | Remote::AccountMismatch
                    | Remote::WindowClosed),
                ) => {
                    self.lock()?.mark_incomplete(id)?;
                    return Err(self.network_error(id, e));
                }
                Err(_) => {
                    // Discovery and individual folder deltas have separate
                    // permission and availability boundaries. Keep polling
                    // the streams we already know about.
                    cursor.retry_discovery = now() + 300;
                    cursor.read_first = false;
                    Vec::new()
                }
            };
            for folder in folders {
                if !cursor.streams.iter().any(|s| s.folder == folder.id) {
                    cursor.streams.push(Stream {
                        folder: folder.id,
                        ..Default::default()
                    })
                }
            }
            // A short wake may end before the first page of a new folder.
            check(cancel)?;
            self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
        }
        check(cancel)?;
        let previous = cursor.turn % cursor.streams.len();
        let i = cursor.index(poll);
        // A continuation may have only a fraction of a second left. It can
        // finish a history page but mustn't use up the next full attempt.
        if cursor.resume_import
            && (matches!(poll, Poll::Foreground(_))
                || (cursor.streams[i].folder == "inbox"
                    && matches!(
                        poll,
                        Poll::InboxFirst { .. } | Poll::Wake | Poll::ReceiveOnly(Slot::Inbox)
                    )))
        {
            cursor.resume_import = false;
            self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
        }
        // A priority poll borrows a slot. Resume the interrupted rotation.
        let next_turn = if i == previous && cursor.unchecked_after_wrap().is_none() {
            (i + 1) % cursor.streams.len()
        } else {
            previous
        };
        let reading_history = cursor.gmail_history.as_ref().is_some_and(|h| h.due(poll));
        let limit = if reading_history || cursor.streams[i].cursor.is_some() {
            16
        } else {
            12
        };
        // The read budget is independent of the provider's Retry-After.
        // Writes above, local search and other accounts can still proceed.
        let budget = if a.provider == Provider::Gmail {
            let mut state = self.lock()?;
            let clock = now();
            let mailbox = state.store.mailbox(id)?;
            let reads = gmail_budget::Reads::load(mailbox, clock)?;
            if let Some(at) = reads.resume_at(limit) {
                state.mark_incomplete(id)?;
                return Ok(json!({"changed":0,"more":false,"incomplete":true,"resumeAt":at}));
            }
            reads.reserve(mailbox, limit, clock)?;
            if let Some(history) = &mut cursor.gmail_history {
                if reading_history {
                    history.listed = 0;
                } else {
                    history.listed = history.listed.saturating_add(1);
                    if history.listed == 1 {
                        // A slow listing can outlast every background window.
                        // Let the next wake check new mail even after a crash.
                        // Both committed continuations are unchanged.
                        mailbox.set("sync", &cursor)?;
                    }
                }
            }
            Some(reads)
        } else {
            None
        };
        check(cancel)?;
        let stream = match &mut cursor.gmail_history {
            Some(history) if reading_history => &mut history.feed,
            _ => &mut cursor.streams[i],
        };
        let inbox_delta = graph && stream.folder == "inbox" && stream.cursor.is_some();
        let mut added = HashSet::new();
        let first_listing = graph && stream.cursor.is_none() && stream.next.is_none();
        let fetched = if let Some(anchor) = stream.cursor.as_deref() {
            if graph && stream.folder == "inbox" {
                client.graph_inbox_changes_cached(anchor, stream.next.as_deref(), limit, &|ids| {
                    self.lock()
                        .and_then(|state| Ok(state.store.mailbox(id)?.inbox_revisions(ids)?))
                        .unwrap_or_default()
                })
            } else if !graph {
                client
                    .gmail_history(anchor, stream.next.as_deref(), limit)
                    .map(|(page, ids)| {
                        added = ids;
                        page
                    })
            } else {
                client.changes(&stream.folder, Some(anchor), stream.next.as_deref(), limit)
            }
        } else {
            client.backfill(&stream.folder, stream.next.as_deref(), limit)
        };
        if let Some(reads) = budget {
            reads.record(self.lock()?.store.mailbox(id)?, limit, &fetched, now())?;
        }
        // Even a cancelled request consumes quota. Persist the server's pause
        // before returning cancellation, without committing a partial page.
        if let Err(err @ Remote::RateLimited { .. }) = &fetched {
            let mut state = self.lock()?;
            state.mark_incomplete(id)?;
            state
                .store
                .mailbox(id)?
                .set("retryAfter", &delivery::retry_at(*err))?;
        }
        check(cancel)?;
        // Only a new request can restart the polling interval. Following
        // a saved page every few seconds must not postpone new arrivals.
        if stream.folder == "inbox" && stream.next.is_none() {
            cursor.last_inbox_check = now();
        }
        // Only successful pages and handled errors save this new state.
        let confirming = stream.pending_since.take().is_some();
        let page = match fetched {
            Ok(p) => p,
            Err(Remote::Expired) if reading_history && stream.next.is_some() => {
                // Retry the last committed history anchor before discarding a
                // valid listing. Replaying the intervening pages is idempotent.
                stream.next = None;
                stream.failures = 0;
                if let Some(history) = &mut cursor.gmail_history {
                    history.listed = GMAIL_LIST_PAGES;
                }
                self.lock()?.store.mailbox(id)?.set("sync", &cursor)?;
                return Ok(json!({"more":true,"changed":0,"recovering":true}));
            }
            Err(Remote::Expired) => {
                // A lost list token or history anchor invalidates the pair.
                cursor.gmail_history = None;
                let stream = &mut cursor.streams[i];
                let scope = graph.then(|| stream.folder.clone());
                if graph && stream.folder == "inbox" {
                    // The relist replaces any saved scan. Its first page
                    // alone cannot vouch for mail just beyond that scan.
                    cursor.inbox_gap |=
                        confirming || cursor.inbox_scan.is_some() || cursor.front_pending;
                }
                stream.change_started =
                    relist_start(stream.change_started, stream.cursor.is_some(), now());
                stream.cursor = None;
                stream.next = None;
                stream.rounds = 0;
                stream.failures = 0;
                let mut s = self.lock()?;
                s.mark_incomplete(id)?;
                let m = s.store.mailbox(id)?;
                m.mark_gap(scope.as_deref())?;
                m.set("sync", &cursor)?;
                return Ok(json!({"more":true,"changed":0,"recovering":true}));
            }
            Err(Remote::NotFound) if graph && stream.folder != "inbox" => {
                // A deleted folder has no continuation. Other folders must
                // continue, even if a mailbox move is still propagating.
                let gone = cursor.streams.remove(i);
                // A priority poll can remove a folder on either side of
                // the next regular one. Keep that folder in line.
                cursor.turn = (previous - usize::from(i < previous)) % cursor.streams.len().max(1);
                let mut state = self.lock()?;
                state.mark_incomplete(id)?;
                let m = state.store.mailbox(id)?;
                m.mark_gap(Some(&gone.folder))?;
                m.set("sync", &cursor)?;
                return Ok(json!({"more":true,"changed":0,"recovering":true}));
            }
            Err(Remote::RateLimited { .. }) => return Err(Error::RateLimited),
            Err(Remote::WindowClosed) => return Err(Error::Cancelled),
            Err(e) => {
                let mut state = self.lock()?;
                state.mark_incomplete(id)?;
                let m = state.store.mailbox(id)?;
                // A body can time out even when the list and headers work.
                // Count interrupted pages after identity verification. The
                // retry still reads the body before falling back to headers.
                if !matches!(e, Remote::Unauthorized | Remote::AccountMismatch) {
                    stream.failures = stream.failures.saturating_add(1);
                    cursor.turn = next_turn;
                    m.set("sync", &cursor)?;
                    if graph
                        && cursor.streams.len() > 1
                        && matches!(e, Remote::Forbidden | Remote::Server | Remote::Protocol)
                    {
                        return Ok(json!({"changed":0, "more":cursor.more(graph),
                            "incomplete":true, "partial":true}));
                    }
                }
                return Err(e.into());
            }
        };
        if page.next.is_some() && stream.next == page.next {
            return Err(Error::Unavailable);
        }
        // Listing starts with the newest messages. Later pages only fetch
        // older mail. A change feed catches up on its final page instead.
        // A completed older feed supersedes the scan's links but not its
        // unseen messages. Ask from the new anchor before reporting success.
        if stream.folder == "inbox"
            && stream.next.is_some()
            && page.next.is_none()
            && (cursor.inbox_scan.is_some() || cursor.front_pending || cursor.inbox_gap)
        {
            stream.pending_since = Some(now());
            // This anchor covers the old gap. The next change feed only
            // owes one fresh check, even if it also takes several pages.
            cursor.inbox_gap = false;
        }
        let checked = if stream.cursor.is_some() {
            page.next.is_none() && stream.pending_since.is_none()
        } else {
            stream.next.is_none() && (!cursor.inbox_gap || page.next.is_none())
        };
        if checked && (stream.folder == "inbox" || a.provider == Provider::Gmail) {
            cursor.inbox_checked_at = Some(now());
            cursor.inbox_gap = false;
        }
        if stream.folder == "inbox" {
            cursor.resume_import = false;
        }
        if stream.folder == "inbox" && (stream.next.is_none() || page.next.is_none()) {
            cursor.front_pending = false;
        }
        if first_listing && stream.folder == "inbox" {
            cursor.inbox_ties_checked = None;
            cursor.inbox_scan = None;
            cursor.head_failures = 0;
            cursor.front_failures = 0;
            cursor.inbox_oldest = page
                .messages
                .iter()
                .map(|m| m.at)
                .min()
                .filter(|&at| at > 0 && at <= now());
            cursor.inbox_head = page
                .messages
                .iter()
                .rev()
                .take(32)
                .map(|m| m.id.clone())
                .collect();
        }
        if first_listing {
            // A search may have populated the cache before the first delta.
            // Verify any IDs the complete first listing does not cover.
            self.lock()?
                .store
                .mailbox(id)?
                .mark_gap(Some(&stream.folder))?;
        }
        let check_folders = graph
            && stream.folder == "inbox"
            && stream.next.is_none()
            && (stream.cursor.is_some() || stream.change_started.is_some());
        stream.failures = 0;
        stream.change_started = change_start(
            stream.change_started,
            stream.cursor.is_some(),
            page.next.is_some(),
            now(),
        );
        stream.next = page.next.clone();
        if stream.next.is_none() {
            stream.cursor = Some(page.cursor.clone().ok_or(Error::Unavailable)?);
            if stream.folder == "inbox" {
                cursor.inbox_head.clear();
                cursor.inbox_ties_checked = None;
                cursor.inbox_oldest = None;
                cursor.inbox_scan = None;
                cursor.head_failures = 0;
                cursor.front_failures = 0;
            }
            stream.rounds = stream.rounds.saturating_add(1);
            if graph {
                stream.checked_at = Some(now());
            }
        }
        if a.provider == Provider::Gmail && !reading_history {
            let stream = &mut cursor.streams[i];
            if stream.cursor.is_none() && cursor.gmail_history.is_none() {
                // Every listing page returns the original pre-list anchor,
                // including pages resumed from an older saved checkpoint.
                cursor.gmail_history = Some(GmailHistory {
                    feed: Stream {
                        folder: stream.folder.clone(),
                        cursor: Some(page.cursor.clone().ok_or(Error::Unavailable)?),
                        ..Default::default()
                    },
                    listed: 1,
                });
            } else if stream.cursor.is_some()
                && let Some(history) = cursor.gmail_history.take()
            {
                // The final list page still reports the original anchor. Keep
                // the actual history progress, including any unfinished page.
                *stream = history.feed;
                stream.rounds = stream.rounds.saturating_add(1);
            }
        }
        if check_folders {
            cursor.begin_folder_pass(now());
        }
        cursor.turn = next_turn;
        let more = cursor.more(graph)
            || (graph && poll.foreground() && cursor.discovery_due(now()) && !sent_yielded);
        // A routine poll of the next folder need not show a backfill banner.
        let incomplete = graph && cursor.discovered == 0
            || cursor.retry_discovery != 0
            || cursor.streams.iter().any(Stream::incomplete);
        let mut s = self.lock()?;
        check(cancel)?;
        let (n, pending) = commit_mail_page(
            &mut s,
            id,
            &page,
            &serde_json::to_string(&cursor)?,
            incomplete,
            Some(&|message| inbox_delta || added.contains(&message.id)),
        )?;
        drop(s);
        // Only after a complete pass do unmatched IDs need their own fetch.
        // A 404 for the message itself is evidence for removal. Its absence
        // from a list, a partial page, or a failed request never is.
        let (repaired, remains) = if more {
            (0, false)
        } else {
            self.recover_one(id, client, cancel)?
        };
        let incomplete = incomplete || remains || self.lock()?.store.mailbox(id)?.status()?.0;
        let writes = pending > 0 && !matches!(poll, Poll::ReceiveOnly(_));
        Ok(json!({"more":more||writes||remains,"changed":n+repaired,"incomplete":incomplete}))
    }

    fn recover_one<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<(usize, bool)> {
        check(cancel)?;
        let uid = {
            let state = self.lock()?;
            let mailbox = state.store.mailbox(id)?;
            let clock = now();
            let Some(uid) = mailbox.next_recheck(clock)? else {
                return Ok((0, false));
            };
            if mailbox.account.provider == Provider::Gmail {
                // Rechecking a missing ID needs its own raw GET and may also
                // need metadata. Leave it queued if the next page must wait.
                let reads = gmail_budget::Reads::load(mailbox, clock)?;
                if reads.resume_at(1).is_some() {
                    return Ok((0, true));
                }
                reads.reserve(mailbox, 1, clock)?;
            }
            uid
        };
        let mut page = spoke_model::Page::default();
        match client.message(&uid) {
            Ok(mail) if mail.account_id == id && mail.id == uid => page.messages.push(mail),
            Ok(_) => return Err(Error::WrongAccount),
            Err(Remote::NotFound) => page.removed.push(uid.clone()),
            Err(e) if temporary(e) => return Err(self.network_error(id, e)),
            Err(_) => {} // Postpone a permanently unreadable body.
        }
        check(cancel)?;
        let mut state = self.lock()?;
        let m = state.store.mailbox_mut(id)?;
        let touched = m.apply(&page, None)?;
        m.defer_recheck(&uid, now() + 3600)?;
        let remains = m.next_recheck(now())?.is_some()
            || (m.get::<i64>("writeRetryAfter")?.unwrap_or(0) <= now() && m.ready_edits()? > 0);
        let count = touched.len();
        if count > 0 {
            state.changed(
                touched
                    .into_iter()
                    .map(|thread_id| ThreadKey {
                        account_id: id.to_owned(),
                        thread_id,
                    })
                    .collect(),
            );
        }
        Ok((count, remains))
    }
}

#[cfg(test)]
mod tests;
