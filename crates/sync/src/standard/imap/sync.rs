//! One call of `page`: what changed comes first, then older mail, newest first.
use super::{
    content::{MAX_MESSAGE, Place, Source, revision},
    cursor::{Folder, Gone, State},
    folders,
    session::{Item, Mark, Session, accept},
    uids::Uids,
};
use crate::{Coverage, Error, Result, coverage::Budget};
use spoke_model::{Message, Page};
use std::{
    collections::{HashMap, HashSet},
    io::{Read, Write},
};

/// Content loaded by one call. A single message of the largest size still fits.
const CALL_BYTES: u64 = MAX_MESSAGE as u64;
/// Messages loaded by one command. Those that arrived are kept if it is cut off.
const BATCH: usize = 20;
const BATCH_BYTES: u64 = 4 * 1024 * 1024;
/// Extra individual FETCHes on the next visit after a group disconnect.
const PROBES: usize = 4;
/// Messages taken from a folder when it is opened for the first time.
const FIRST: usize = 16;
/// Folders opened for the first time by one call, unless nothing else is left.
const STARTS: usize = 3;
/// Bounds the round trips of one call.
const VISITS: usize = 20;
/// A long backlog should not postpone recovery indefinitely.
const COOLDOWN: u8 = 3;
/// Stop rotating past failures if the server drops every single FETCH.
const MAX_HELD: u8 = 4;
const MAX_FOLDERS: usize = 400;
const MAX_REMOVED: usize = 2000;

fn retryable(error: Error) -> bool {
    matches!(
        error,
        Error::Offline | Error::Server | Error::Protocol | Error::TooLarge
    )
}

/// What this call knows about a folder, next to its state in the cursor.
#[derive(Default)]
struct Now {
    title: String,
    mark: Option<Mark>,
    /// Its state differs from the last visit.
    due: bool,
    /// The previous IDs no longer identify the server's messages.
    renumbered: bool,
    /// It cannot be opened at the moment.
    shut: bool,
    /// Messages that could not be loaded.
    failed: Uids,
}

struct Run<'a, S> {
    session: Session<S>,
    account: &'a str,
    state: State,
    now: Vec<Now>,
    open: Option<usize>,
    skip_failing: bool,
    room: usize,
    bytes: u64,
    budget: Budget,
    page: Page,
    limited: bool,
    failure: Option<Error>,
    /// There is something to keep, so an error can wait for the next call.
    progress: bool,
}

pub(super) fn page<S: Read + Write>(
    session: Session<S>,
    account: &str,
    state: State,
    limit: u16,
    skip_failing: bool,
) -> Result<(Page, Coverage)> {
    let mut run = Run {
        session,
        account,
        state,
        now: Vec::new(),
        open: None,
        skip_failing,
        room: limit.clamp(1, 100).into(),
        bytes: CALL_BYTES,
        budget: Budget::default(),
        page: Page::default(),
        limited: false,
        failure: None,
        progress: false,
    };
    let result = run.work();
    if let Err(e) = result
        && !run.progress
    {
        return Err(e);
    }
    run.finish(result.is_ok())
}

impl<S: Read + Write> Run<'_, S> {
    fn work(&mut self) -> Result<()> {
        let pending = self.state.gone.len();
        self.folders()?;
        let mut starts = STARTS;
        let mut visits = 0;
        while visits < VISITS {
            if self.room == 0 || self.bytes == 0 {
                break;
            }
            let Some(i) = self.choose(starts > 0) else {
                break;
            };
            visits += 1;
            let first = self.state.folders[i].mark.is_none();
            if first && i > 0 {
                starts = starts.saturating_sub(1);
            }
            let cooling = self.state.folders[i].cooldown > 0;
            match self.visit(i, first) {
                Ok(()) => self.state.folders[i].cooldown = 0,
                Err(e) if self.session.lost => {
                    self.state.folders[i].cooldown = COOLDOWN;
                    self.limited = true;
                    // Opening or listing a secondary folder can disconnect
                    // before the message retry logic runs. Inbox arrivals can
                    // also reset the account's failure count between attempts.
                    // Defer this visit only until a fresh connection ends the pass.
                    if i > 0
                        && self.open.is_none()
                        && (self.skip_failing || (cooling && self.progress))
                        && (retryable(e) || e == Error::WindowClosed)
                    {
                        self.state.folders[i].defer_visit = true;
                        self.progress = true;
                    } else if !cooling && retryable(e) {
                        // Rotate once before surfacing a stalled read.
                        self.progress |= self.choose(true).is_some_and(|next| next != i);
                    }
                    return Err(e);
                }
                // One folder that cannot be read must not keep the others from syncing.
                Err(e) if i > 0 || (retryable(e) && self.replacing(i)) => {
                    self.now[i].shut = true;
                    self.limited = true;
                }
                Err(e) => return Err(e),
            }
        }
        // Only a full visit budget can strand the same folders on every
        // page. Keep the usual retries on shorter pages and for the Inbox.
        if visits == VISITS {
            for (folder, now) in self.state.folders.iter_mut().zip(&self.now).skip(1) {
                folder.defer_visit |= now.shut && now.mark.is_some();
            }
        }
        if let Some(error) = self.failure {
            return Err(error);
        }
        if self.state.gone.len() > pending
            && let Err(error) = self.verify_destinations()
        {
            self.limited = true;
            return Err(error);
        }
        Ok(())
    }

    /// The opening STATUS pipeline can predate a move observed by EXAMINE.
    /// Check once after the last disappearance. On subsequent pages the
    /// ordinary LIST and STATUS already follow every loss in the cursor.
    fn verify_destinations(&mut self) -> Result<()> {
        let listed = folders::arrange(self.session.list()?);
        if listed.len() > MAX_FOLDERS {
            self.limited = true;
            return Ok(());
        }
        // Remember a newly visible mailbox even if the next LIST omits it.
        // The next page assigns its role and schedules it like any other visit.
        for mailbox in listed {
            if !self.state.folders.iter().any(|f| f.name == mailbox.name) {
                self.state.folders.push(Folder {
                    new_destination: true,
                    ..Folder::named(&mailbox.name)
                });
                self.now.push(Now {
                    due: true,
                    ..Now::default()
                });
            }
        }

        // Leave refused and unfinished visits to their usual retry schedule.
        let (names, checks): (Vec<_>, Vec<_>) = self
            .state
            .folders
            .iter()
            .zip(&mut self.now)
            .filter(|(_, now)| !now.shut && !now.due && now.mark.is_some())
            .map(|(folder, now)| (folder.name.as_str(), now))
            .unzip();
        for (now, mark) in checks.into_iter().zip(self.session.marks(&names)?) {
            match mark {
                Ok(mark) => now.due = now.mark != Some(mark),
                Err(_) => {
                    now.mark = None;
                    self.limited = true;
                }
            }
        }
        Ok(())
    }

    fn replacing(&self, i: usize) -> bool {
        let folder = &self.state.folders[i];
        folder.mark.is_none() && self.state.gone.iter().any(|g| g.name == folder.name)
    }

    fn visit(&mut self, i: usize, first: bool) -> Result<()> {
        let folder = &self.state.folders[i];
        let validity = folder.validity;
        let pending = folder.want.max().max(folder.stale.max());
        if (self.now[i].due || self.open != Some(i)) && !self.refresh(i)? {
            return Ok(());
        }
        let count = if first {
            self.room.min(FIRST)
        } else {
            self.room
        };
        // Several adjacent messages can be broken. Before treating that as
        // an outage, try the far end of one batch. A failed probe here leaves
        // the cursor unchanged, while a real reply lets the import continue.
        if self.skip_failing
            && !self.progress
            && self.state.consecutive_holds >= MAX_HELD
            && let Some(&uid) = self.picks(i, BATCH).last()
        {
            return self.deliver(i, &[uid], 0);
        }
        let folder = &mut self.state.folders[i];
        let last = folder.retry_last.take();
        let split = std::mem::take(&mut folder.isolate_fetch);
        // A partial FETCH can leave holes above have.min(), so news() can
        // include the broken UID too. If a previous attempt already discovered
        // the arrivals, use the highest delivered UID to separate them.
        let boundary = match pending {
            None => 0,
            Some(_) if folder.validity != validity => 0,
            Some(last) if folder.want.max() > Some(last) => last,
            Some(_) => folder.have.max().unwrap_or_default(),
        };
        // Keep a slot for the retry, except on a one-message page where we
        // alternate by letting a peer go first once. Only reorder pending UIDs.
        let mut picks = self.picks(i, if last.is_some() { count.max(2) } else { count });
        if picks.is_empty()
            && let Some(uid) = self.state.folders[i]
                .retry_fetch
                .minus(&self.now[i].failed)
                .max()
        {
            return self.deliver(i, &[uid], 0);
        }
        let retry = last
            .and_then(|uid| picks.iter().position(|&pick| pick == uid))
            .map(|at| picks.remove(at));
        // Keep the UID if its peers also disconnect. Other folders can fill
        // every intervening page, so the caller may never set skip_failing.
        self.state.folders[i].retry_last = retry;
        picks.truncate(count);
        let mut rest = picks.as_slice();
        // A disconnect before any progress cannot update the saved hints.
        // On the skip retry even the first group of peers may be at fault.
        let exhausted = self.skip_failing && !self.progress;
        if exhausted || split {
            // On an ordinary split, save the probes for the interrupted group.
            if !exhausted && let Some(top) = pending {
                let fresh = rest.partition_point(|&uid| uid > top);
                self.deliver(i, &rest[..fresh], 0)?;
                rest = &rest[fresh..];
            }
            if split && let Some(uid) = retry {
                // Leave the split for the peers, even if the header fails.
                self.state.folders[i].isolate_fetch = true;
                if self.room > 0 && self.bytes > 0 {
                    self.deliver(i, &[uid], 0)?;
                    self.state.folders[i].retry_last = None;
                }
                return Ok(());
            }
            for _ in 0..PROBES.min(rest.len().saturating_sub(1)) {
                if self.bytes == 0 {
                    return Ok(());
                }
                self.deliver(i, &rest[..1], 0)?;
                rest = &rest[1..];
            }
        }
        if self.bytes == 0 {
            return Ok(());
        }
        self.deliver(i, rest, boundary)?;
        if let Some(uid) = retry
            && self.room > 0
            && self.bytes > 0
        {
            self.deliver(i, &[uid], 0)?;
        }
        self.state.folders[i].retry_last = None;
        Ok(())
    }

    /// Lists the folders and finds those that changed since the last call.
    fn folders(&mut self) -> Result<()> {
        let mut listed = folders::arrange(self.session.list()?);
        self.limited = listed.len() > MAX_FOLDERS;
        listed.truncate(MAX_FOLDERS);
        let mut known = std::mem::take(&mut self.state.folders);
        let established = !known.is_empty();
        for mailbox in listed {
            let mut folder = match known.iter().position(|f| f.name == mailbox.name) {
                Some(at) => known.remove(at),
                None => Folder {
                    new_destination: established,
                    ..Folder::named(&mailbox.name)
                },
            };
            // A special-use flag can change without changing the raw name,
            // STATUS or any per-message flags. Reclassify in bounded pages.
            let role = if mailbox.role {
                mailbox.folder.as_str()
            } else {
                ""
            };
            if folder.role.as_deref() != Some(role) {
                folder.stale = folder.have.clone();
            }
            folder.role = Some(role.to_owned());
            self.state.folders.push(folder);
            self.now.push(Now {
                title: mailbox.folder,
                ..Now::default()
            });
        }
        let count = self.state.folders.len();
        self.state.folders.extend(known);
        let mut marks = self.marks()?;
        let missing = self.state.folders.split_off(count);
        for (folder, mark) in missing.into_iter().zip(marks.split_off(count)) {
            // A permission error and a missing LIST entry do not confirm deletion.
            if matches!(mark, Err(Error::NotFound)) {
                self.lose(&folder.name, folder.validity, folder.have);
            } else {
                self.limited = true;
                self.state.folders.push(folder);
                self.now.push(Now {
                    shut: true,
                    ..Now::default()
                });
            }
        }
        let round = std::mem::take(&mut self.state.idle);
        self.state.turn = self.state.turn.wrapping_add(round.into());
        let turn = self.state.turn as usize % count;
        for (i, mark) in marks.into_iter().enumerate() {
            let (folder, now) = (&mut self.state.folders[i], &mut self.now[i]);
            now.failed = folder.defer_fetch.clone();
            now.mark = mark.ok();
            let Some(mark) = now.mark else {
                self.limited = true;
                now.shut = i > 0 || folder.defer_status;
                now.due = !now.shut;
                continue;
            };
            let empty = folder.have.is_empty() && folder.want.is_empty();
            // Without a delivered UID, news() cannot tell newly moved
            // messages from older mail, including after a denied STATUS.
            if established && folder.have.is_empty() && mark.messages > 0 {
                folder.new_destination = true;
            }
            if mark.messages == 0 && empty {
                folder.mark = Some(mark);
                folder.defer_visit = false;
                folder.cooldown = 0;
                continue;
            }
            // Without numbered changes a flag can change unnoticed. Each round looks
            // at the inbox and at one other folder in turn.
            folder.check |= round && mark.modseq == 0 && !empty && (i == 0 || i == turn);
            now.due = folder.mark != Some(mark) || folder.check;
            if folder.defer_visit && !round {
                now.shut = true;
                self.limited = true;
            }
        }
        Ok(())
    }

    /// STATUS normally takes one pipeline. If the server closes it, no tag
    /// identifies the culprit. Probe separately on the next connection. Retry
    /// interrupted folders after a few successful pages or at the next round.
    fn marks(&mut self) -> Result<Vec<Result<Mark>>> {
        let folders = &mut self.state.folders;
        let mut marks = vec![Err(Error::Protocol); folders.len()];
        let mut batch = Vec::new();
        for (i, folder) in folders.iter_mut().enumerate() {
            if folder.defer_status && folder.cooldown > 0 && !self.state.idle {
                continue;
            }
            if self.state.isolate || folder.defer_status {
                match self.session.marks(&[&folder.name]) {
                    Ok(result) => {
                        marks[i] = result[0];
                        if folder.defer_status {
                            folder.defer_status = false;
                            folder.cooldown = 0;
                        }
                    }
                    Err(e) => {
                        if retryable(e) {
                            folder.defer_status = true;
                            folder.cooldown = COOLDOWN;
                            self.progress = folders.iter().any(|f| !f.defer_status);
                            self.limited = true;
                        }
                        return Err(e);
                    }
                }
            } else {
                batch.push(i);
            }
        }
        self.state.isolate = false;
        if !batch.is_empty() {
            let names: Vec<_> = batch.iter().map(|&i| folders[i].name.as_str()).collect();
            match self.session.marks(&names) {
                Ok(result) => {
                    for (i, mark) in batch.into_iter().zip(result) {
                        marks[i] = mark;
                    }
                }
                Err(e) => {
                    if retryable(e) && folders.len() > 1 {
                        self.state.isolate = true;
                        self.progress = true;
                        self.limited = true;
                    }
                    return Err(e);
                }
            }
        }
        Ok(marks)
    }

    /// The folder to continue with: changes first, then folders that were never
    /// opened, then the folder whose next older message is likely the newest.
    fn choose(&self, start: bool) -> Option<usize> {
        let folders = self.state.folders.iter().zip(&self.now).enumerate();
        folders
            .filter(|(_, (_, now))| !now.shut)
            .filter_map(|(i, (folder, now))| {
                let new = folder.mark.is_none();
                let older = folder.front.map_or(i64::MIN, i64::saturating_neg);
                let later = now.failed.or(&folder.retry_fetch);
                let rank = if now.due && (i == 0 || !new) {
                    (0, 0)
                } else if !folder.news().minus(&later).is_empty() {
                    (1, 0)
                } else if now.due && start {
                    (2, 0)
                } else if !folder.want.minus(&later).is_empty() {
                    (3, older)
                } else if now.due {
                    (4, 0)
                } else if !folder.retry_fetch.minus(&now.failed).is_empty() {
                    (5, 0)
                } else {
                    return None;
                };
                Some(((folder.cooldown, rank), i))
            })
            .min()
            .map(|(_, i)| i)
    }

    fn picks(&self, i: usize, count: usize) -> Vec<u32> {
        let folder = &self.state.folders[i];
        let later = self.now[i].failed.or(&folder.retry_fetch);
        let news = folder.news();
        let older = folder.want.minus(&news).minus(&later);
        let news = news.minus(&later);
        news.newest().chain(older.newest()).take(count).collect()
    }

    /// Opens a folder and compares its messages and flags with those in the cursor.
    /// Returns `false` if it cannot be opened.
    fn refresh(&mut self, i: usize) -> Result<bool> {
        let due = self.now[i].due;
        let name = self.state.folders[i].name.clone();
        self.open = None;
        let now = match self.session.open(&name, false)? {
            Ok(now) => now,
            // Keep the Inbox error when there is no other work. A successful
            // STATUS followed by a permission denial can be local to one folder.
            Err(e @ (Error::NotFound | Error::Forbidden)) => {
                self.now[i].shut = true;
                if i == 0
                    && (e != Error::Forbidden
                        || self.now[i].mark.is_none()
                        || self.choose(true).is_none())
                {
                    return Err(e);
                }
                self.limited = true;
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        if self.state.folders[i].validity != now.validity {
            // The server numbered the messages again, so the old IDs mean nothing.
            let folder = &mut self.state.folders[i];
            let new = Folder {
                validity: now.validity,
                role: folder.role.take(),
                new_destination: folder.new_destination || folder.validity != 0,
                ..Folder::named(&name)
            };
            let old = std::mem::replace(&mut self.state.folders[i], new);
            self.now[i].renumbered = old.validity != 0;
            self.now[i].failed = Uids::default();
            self.lose(&name, old.validity, old.have);
        }
        let folder = &self.state.folders[i];
        // After a restored backup, known UIDs can belong to other messages.
        let restored = (now.next > 0 && now.next < folder.next) || now.modseq < folder.modseq;
        let known = folder.have.len() + folder.want.len();
        let moved = now.next != folder.next || now.next == 0;
        let mut whole = true;
        if restored || moved || known != u64::from(self.session.exists) {
            whole = self.compare(i, restored, now.next)?;
        }
        self.flags(i, now.modseq, due, restored)?;
        // Only a fully refreshed folder is ready to fetch message bodies.
        self.open = Some(i);
        self.now[i].due = false;
        let folder = &mut self.state.folders[i];
        folder.check = false;
        if !folder.defer_fetch.is_empty() || !folder.retry_fetch.is_empty() {
            let pending = folder.want.or(&folder.stale);
            folder.retry_fetch = folder.retry_fetch.and(&pending);
            folder.defer_fetch = folder.defer_fetch.and(&pending);
            self.now[i].failed = folder.defer_fetch.clone();
        }
        if whole {
            folder.next = now.next;
            folder.mark = self.now[i].mark.or(folder.mark);
        } else {
            // The folder still looks changed, so the next call compares it again.
            folder.mark = None;
            self.limited = true;
        }
        Ok(true)
    }

    /// Finds messages that are new or gone. Returns whether the list is complete.
    fn compare(&mut self, i: usize, restored: bool, next: u32) -> Result<bool> {
        let folder = &self.state.folders[i];
        let (validity, name) = (folder.validity, folder.name.clone());
        let known = folder.have.or(&folder.want);
        let mut all = Uids::default();
        let mut whole = true;
        let count = self.session.exists;
        if count > 0 {
            let first = folder.next;
            if !restored
                && folder.mark.is_some()
                && known.max().is_some_and(|top| top < first)
                && let Some(mark) = self.now[i].mark
                && mark.validity == validity
                && mark.messages == count
                && mark.next > first
                && known.len() < u64::from(mark.messages)
            {
                // An expunge can cancel a missing SEARCH hit in the count. A dense
                // UIDNEXT interval proves we saw every arrival. For sparse UIDs,
                // cross-check just that interval before trusting the old list.
                let span = u64::from(mark.next - first);
                let new = self.above(first - 1, span)?;
                if self.session.exists != count {
                    all = new;
                } else if known.len() + new.len() == u64::from(mark.messages)
                    && new.max().is_some_and(|last| last < mark.next)
                {
                    let confirmed = new.len() == span
                        || match self.session.existing(first, mark.next - 1, 0) {
                            Ok(found) => found == new,
                            // A refused check can still fall back to a full SEARCH.
                            Err(Error::Server | Error::Forbidden | Error::Unsupported)
                                if !self.session.lost =>
                            {
                                false
                            }
                            Err(e) => return Err(e),
                        };
                    if confirmed {
                        all = known.or(&new);
                    }
                }
            }
            if self.session.exists != count {
                whole = false;
            } else if all.len() != u64::from(count) {
                (all, whole) = self.everything(&known)?;
            }
            // An arrival and an expunge can cancel in the count. A UID
            // beyond the EXAMINE snapshot still proves it changed.
            whole &= next == 0 || all.max().is_none_or(|uid| uid < next);
        }
        if !whole {
            all = all.or(&known);
        }
        let folder = &mut self.state.folders[i];
        let lost = folder.have.minus(&all);
        folder.have = folder.have.and(&all);
        // The old lower bound can also disappear in this very SEARCH.
        folder.new_destination |= folder.have.is_empty() && !lost.is_empty();
        let want = all.minus(&folder.have);
        self.progress |= want != folder.want;
        folder.want = want;
        if restored {
            folder.stale = folder.have.clone();
        }
        for set in [
            &mut folder.stale,
            &mut folder.unseen,
            &mut folder.flagged,
            &mut folder.deleted,
        ] {
            *set = set.and(&folder.have);
        }
        self.lose(&name, validity, lost);
        Ok(whole)
    }

    /// Lists the messages above a UID. Some servers cut off a long result without saying
    /// so, and return the newest part. The rest is asked for until there are `enough`.
    fn above(&mut self, uid: u32, enough: u64) -> Result<Uids> {
        let first = uid.saturating_add(1);
        let count = self.session.exists;
        let mut found = self.session.search(&format!("UID {first}:*"))?.above(uid);
        while self.session.exists == count
            && found.len() < enough
            && let Some(low) = found.min().filter(|&low| low > first)
        {
            let older = self.session.search(&format!("UID {first}:{}", low - 1))?;
            let older = older.above(uid).minus(&found);
            if older.is_empty() {
                break;
            }
            found = found.or(&older);
        }
        Ok(found)
    }

    /// Lists all messages of the open folder. What an incomplete answer leaves out must
    /// not count as removed, so the result is compared with the size of the folder.
    /// Returns `false` with it if they still differ.
    fn everything(&mut self, known: &Uids) -> Result<(Uids, bool)> {
        // EXISTS and EXPUNGE can arrive in the same reply as the hits.
        // Keep positive evidence, but never infer absence across a change.
        let count = self.session.exists;
        let size = u64::from(count);
        let mut all = self.above(0, size)?;
        if self.session.exists == count && all.len() < size {
            // The server may not have reported yet that messages were removed.
            self.session.settle()?;
            if self.session.exists == count {
                all = self.above(0, size)?;
            }
        }
        // The size still differs, so ask for the messages that seem to be gone.
        let gone = known.minus(&all);
        if self.session.exists == count
            && all.len() < size
            && let (Some(first), Some(last)) = (gone.min(), gone.max())
        {
            all = all.or(&self.session.existing(first, last, 0)?);
        }
        if self.session.exists != count {
            return Ok((all, false));
        }
        // An empty answer for a folder with messages must not delete all of them.
        if all.is_empty() && size > 0 {
            return Err(Error::Protocol);
        }
        let whole = all.len() == size;
        Ok((all, whole))
    }

    /// Finds messages whose flags changed. The server either numbers its changes, or
    /// the current flags are compared with those that were returned.
    fn flags(&mut self, i: usize, modseq: u64, due: bool, restored: bool) -> Result<()> {
        let folder = &self.state.folders[i];
        let before = folder.modseq;
        let mut checkpoint = modseq;
        let mut stale = folder.stale.clone();
        if let (Some(first), Some(last)) = (folder.have.min(), folder.have.max()) {
            if restored {
                stale = folder.have.clone();
            } else if before > 0 {
                if modseq != before {
                    stale = stale.or(&self.session.existing(first, last, before)?);
                }
            } else if due && folder.keywords.is_none() {
                // An older cursor cannot distinguish an unlabeled message from
                // one that lost its last keyword. Revalidate once, in pages.
                stale = folder.have.clone();
            } else if due {
                let mut seen = Vec::new();
                let mut changed = Vec::new();
                let scan = self.session.scan_flags(first, last, 0, |item| {
                    let uid = item.uid;
                    if !folder.have.contains(uid) || item.flags.is_none() {
                        return;
                    }
                    seen.push(uid);
                    let prior = folder.keywords.as_ref().and_then(|map| map.get(&uid));
                    if item.has("\\Seen") == folder.unseen.contains(uid)
                        || item.has("\\Flagged") != folder.flagged.contains(uid)
                        || item.has("\\Deleted") != folder.deleted.contains(uid)
                        || item.keyword_digest().as_ref() != prior
                    {
                        changed.push(uid);
                    }
                });
                // A refusal for one broken message must not block new mail.
                // An omitted UID says nothing about its flags or presence.
                match scan {
                    Err(Error::Server | Error::Forbidden | Error::Unsupported)
                        if !self.session.lost => {}
                    other => other?,
                }
                if scan.is_err() || !folder.have.differ(&seen.into_iter().collect()).is_empty() {
                    self.limited = true;
                    self.now[i].mark = None;
                    // If CONDSTORE just became available, missed changes can
                    // predate its first checkpoint. Retry the baseline first.
                    checkpoint = 0;
                }
                stale.extend(changed);
            } else {
                // Not compared, so changes from now on cannot be told apart yet.
                return Ok(());
            }
        }
        let folder = &mut self.state.folders[i];
        folder.stale = stale.and(&folder.have);
        folder.modseq = checkpoint;
        if checkpoint > 0 {
            folder.keywords = None;
            for set in [&mut folder.unseen, &mut folder.flagged, &mut folder.deleted] {
                *set = Uids::default();
            }
        } else {
            let keywords = folder.keywords.get_or_insert_with(Default::default);
            keywords.retain(|uid, _| folder.have.contains(*uid));
        }
        Ok(())
    }

    /// Returns the given messages of the open folder, as far as the limits allow.
    fn deliver(&mut self, i: usize, picks: &[u32], boundary: u32) -> Result<()> {
        if picks.is_empty() {
            return Ok(());
        }
        let set: Uids = picks.iter().copied().collect();
        let mut probe = match picks {
            [uid] if self.probe_header(i, *uid) => Source::probe(&mut self.session, *uid)
                .inspect_err(|&e| self.interrupted_fetch(i, picks, e))?,
            _ => None,
        };
        let metadata = Source::items_with_probe(&mut self.session, &set.to_string(), &mut probe);
        let (status, mut items) = match metadata {
            Ok(result) => result,
            Err(e) => {
                if self.session.lost
                    && matches!(e, Error::Offline | Error::Server | Error::WindowClosed)
                    && let Some(item) = probe
                {
                    // Keep the header but end this page on the lost connection.
                    self.outline(i, item)?;
                } else {
                    self.interrupted_fetch(i, picks, e);
                }
                return Err(e);
            }
        };
        let rest = self.session.rest.unwrap_or_default();
        let refused = accept(status, Error::Server).err();
        let mut batch: Vec<Item> = Vec::new();
        let mut bytes = 0;
        for &uid in picks {
            // Keep one metadata request. The server can send bodies oldest
            // first and disconnect before returning any of the new mail.
            if uid <= boundary && batch.first().is_some_and(|item| item.uid > boundary) {
                self.load(i, std::mem::take(&mut batch))?;
                bytes = 0;
            }
            let Some(item) = items.remove(&uid) else {
                if uid <= rest {
                    // The server did not get to it, so the next visit asks again.
                    continue;
                }
                // A confirmation or individual retry can lose the connection.
                self.load(i, std::mem::take(&mut batch))?;
                bytes = 0;
                match refused {
                    None => self.missing(i, uid)?,
                    // One message can make the server refuse all others with it.
                    Some(_) if picks.len() > 1 => self.deliver(i, &[uid], 0)?,
                    Some(_) if self.skip_failing => {
                        let item = probe.take().unwrap_or_else(|| Item {
                            uid,
                            ..Item::default()
                        });
                        self.outline(i, item)?;
                    }
                    Some(e) => self.fail(i, uid, e),
                }
                continue;
            };
            if item.has("\\Deleted") {
                self.hide(i, &item);
                continue;
            }
            let size = item.size.unwrap_or_default();
            if size > MAX_MESSAGE as u64 {
                self.load(i, std::mem::take(&mut batch))?;
                bytes = 0;
                self.outline(i, item)?;
                continue;
            }
            if size > self.bytes {
                self.bytes = 0;
                break;
            }
            self.bytes -= size;
            // One message made the page fail repeatedly. The others in its batch only
            // get through if each is loaded on its own.
            let alone = self.skip_failing && self.page.messages.len() < BATCH;
            if bytes + size > BATCH_BYTES || batch.len() == BATCH || alone {
                self.load(i, std::mem::take(&mut batch))?;
                bytes = 0;
            }
            bytes += size;
            batch.push(item);
            if alone {
                self.load(i, std::mem::take(&mut batch))?;
                bytes = 0;
            }
        }
        self.load(i, batch)
    }

    fn probe_header(&self, i: usize, uid: u32) -> bool {
        let folder = &self.state.folders[i];
        (self.skip_failing && self.page.messages.is_empty())
            || folder.retry_fetch.contains(uid)
            || (folder.isolate_fetch && folder.retry_last == Some(uid))
    }

    fn source<'a>(account: &'a str, folder: &'a Folder, now: &'a Now) -> Source<'a> {
        Source {
            account,
            folder: &now.title,
            name: &folder.name,
            validity: folder.validity,
        }
    }

    fn load(&mut self, i: usize, batch: Vec<Item>) -> Result<()> {
        if batch.is_empty() {
            return Ok(());
        }
        let order: Vec<u32> = batch.iter().map(|item| item.uid).collect();
        // The stream may fail for the third time in the content that comes next. Then
        // the header, which is loaded before, still lets the sync get past it.
        let mut outline = None;
        if self.probe_header(i, batch[0].uid) {
            let source = Self::source(self.account, &self.state.folders[i], &self.now[i]);
            outline = Some(
                source
                    .outline(&mut self.session, &batch[0])
                    .inspect_err(|&e| self.interrupted_fetch(i, &order[..1], e))?,
            );
        }
        let mut waiting: HashMap<u32, (Item, bool)> = batch
            .into_iter()
            .map(|item| (item.uid, (item, false)))
            .collect();
        let source = Self::source(self.account, &self.state.folders[i], &self.now[i]);
        let (mut ready, status) = source.load(&mut self.session, &mut waiting);
        ready.sort_by_key(|(item, _)| order.iter().position(|&uid| uid == item.uid));
        for (item, message) in ready {
            self.give(i, &item, message);
        }
        let status = match status {
            Ok(status) => status,
            Err(e) => {
                if e != Error::Protocol
                    && let Some(message) = outline
                    && let Some((item, _)) = waiting.remove(&order[0])
                {
                    self.give(i, &item, message);
                }
                if waiting.len() > 1 {
                    self.interrupted_fetch(i, &order, e);
                } else if let Some(&uid) = waiting.keys().next() {
                    // A lone remainder can block every batch of older mail.
                    // Without that backlog, keep sharing metadata with arrivals.
                    let oldest = self.state.folders[i].want.min();
                    if order.len() == 1 || oldest.is_some_and(|low| low < uid) {
                        self.interrupted_fetch(i, &[uid], e);
                    }
                }
                return Err(e);
            }
        };
        let refused = accept(status, Error::Server).map(drop);
        for uid in &order {
            let Some((item, empty)) = waiting.remove(uid) else {
                continue;
            };
            match refused {
                // One message can make the server refuse all others with it.
                _ if order.len() > 1 => self.load(i, vec![item])?,
                Ok(()) if !empty => self.missing(i, *uid)?,
                Err(e) if !self.skip_failing && !empty => self.fail(i, *uid, e),
                _ => self.outline(i, item)?,
            }
        }
        Ok(())
    }

    fn interrupted_fetch(&mut self, i: usize, picks: &[u32], error: Error) {
        if !self.session.lost {
            return;
        }
        // A failing header has no safe placeholder. Keep its UID pending
        // without blocking its peers. Don't manufacture progress from a
        // lone interrupted request or a server-wide outage.
        if let [uid] = picks
            && matches!(
                error,
                Error::Offline | Error::Server | Error::WindowClosed | Error::Protocol
            )
            && self.probe_header(i, *uid)
        {
            // Each known retry can only move back to defer_fetch once this pass.
            let known = self.state.folders[i].retry_fetch.contains(*uid);
            if known || self.state.consecutive_holds < MAX_HELD {
                self.now[i].failed.insert(*uid);
                if known
                    || self.state.folders[i].retry_last == Some(*uid)
                    || self.choose(true).is_some()
                    || (self.state.folders.iter().any(|f| !f.defer_fetch.is_empty())
                        && self.state.folders.iter().any(|f| !f.have.is_empty()))
                {
                    self.state.consecutive_holds += u8::from(!known);
                    let folder = &mut self.state.folders[i];
                    if folder.retry_last == Some(*uid) {
                        folder.retry_last = None;
                    }
                    folder.retry_fetch.remove(*uid);
                    folder.defer_fetch.insert(*uid);
                    self.progress = true;
                    return;
                }
            }
        }
        // An arrival can make each interrupted page worth saving. Keep the
        // same fetch hints when the background window ended mid-message,
        // even though the successful deliveries reset the account failures.
        if !retryable(error) && error != Error::WindowClosed {
            return;
        }
        let folder = &mut self.state.folders[i];
        // Retry the newest replacement first if the UID namespace changed
        // and we have not yet received anything under the new numbering.
        if let [uid] = picks
            && folder.retry_last.is_none()
            && !(self.now[i].renumbered && folder.have.is_empty())
        {
            folder.retry_last = Some(*uid);
        } else {
            folder.isolate_fetch = true;
        }
    }

    fn outline(&mut self, i: usize, item: Item) -> Result<()> {
        if item.has("\\Deleted") {
            self.hide(i, &item);
            return Ok(());
        }
        let source = Self::source(self.account, &self.state.folders[i], &self.now[i]);
        let message = source
            .outline(&mut self.session, &item)
            .inspect_err(|&e| self.interrupted_fetch(i, &[item.uid], e))?;
        self.give(i, &item, message);
        Ok(())
    }

    fn give(&mut self, i: usize, item: &Item, message: Message) {
        let mut message = self.budget.admit(message);
        message.revision = revision(&message);
        // It exists, even if the server left it out earlier. If it changed again during
        // this call, only the last version counts.
        let folder = &self.state.folders[i];
        for gone in &mut self.state.gone {
            if gone.name == folder.name && gone.validity == folder.validity {
                gone.uids.remove(item.uid);
            }
        }
        self.page.removed.retain(|id| *id != message.id);
        self.page.messages.retain(|m| m.id != message.id);
        self.page.messages.push(message);
        self.note(i, item);
    }

    /// Another program marked this message as deleted, so it is not shown.
    fn hide(&mut self, i: usize, item: &Item) {
        let folder = &self.state.folders[i];
        if folder.have.contains(item.uid) {
            let place = Place {
                name: folder.name.clone(),
                validity: folder.validity,
                uid: item.uid,
            };
            self.page.removed.push(place.id());
        }
        self.note(i, item);
    }

    /// Remembers that a message was dealt with, and with which flags.
    fn note(&mut self, i: usize, item: &Item) {
        // A verified deletion also proves the server is answering FETCH.
        self.state.consecutive_holds = 0;
        let folder = &mut self.state.folders[i];
        if folder.retry_last == Some(item.uid) {
            folder.retry_last = None;
        }
        folder.want.remove(item.uid);
        folder.stale.remove(item.uid);
        folder.retry_fetch.remove(item.uid);
        folder.have.insert(item.uid);
        if folder.have.min() == Some(item.uid) {
            folder.front = item.date.or(folder.front);
        }
        if folder.modseq == 0 {
            if let Some(keywords) = &mut folder.keywords {
                if let Some(value) = item.keyword_digest() {
                    keywords.insert(item.uid, value);
                } else {
                    keywords.remove(&item.uid);
                }
            }
            for (set, on) in [
                (&mut folder.unseen, !item.has("\\Seen")),
                (&mut folder.flagged, item.has("\\Flagged")),
                (&mut folder.deleted, item.has("\\Deleted")),
            ] {
                if on {
                    set.insert(item.uid);
                } else {
                    set.remove(item.uid);
                }
            }
        }
        self.room = self.room.saturating_sub(1);
        self.progress = true;
    }

    /// A successful FETCH can omit metadata or content. Check the UID alone
    /// before forgetting it or releasing a copy from a previous UIDVALIDITY.
    fn missing(&mut self, i: usize, uid: u32) -> Result<()> {
        let found = match self
            .session
            .source(uid, false)
            .inspect_err(|&e| self.interrupted_fetch(i, &[uid], e))
        {
            Ok(found) => found,
            // A refusal for one UID is not evidence that the message is
            // gone. Leave it pending without discarding the other replies.
            Err(e @ (Error::Server | Error::Unsupported | Error::Forbidden)) => {
                self.fail(i, uid, e);
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if let Some(item) = found {
            if item.has("\\Deleted") {
                self.hide(i, &item);
            } else if self.skip_failing {
                return self.outline(i, item);
            } else {
                self.fail(i, uid, Error::Server);
            }
            return Ok(());
        }
        self.state.consecutive_holds = 0;
        let folder = &mut self.state.folders[i];
        let had = folder.have.contains(uid);
        folder.forget(uid);
        let (name, validity) = (folder.name.clone(), folder.validity);
        if had {
            self.lose(&name, validity, [uid].into_iter().collect());
        }
        Ok(())
    }

    fn fail(&mut self, i: usize, uid: u32, e: Error) {
        self.now[i].failed.insert(uid);
        self.failure = self.failure.or(Some(e));
    }

    fn lose(&mut self, name: &str, validity: u32, uids: Uids) {
        if uids.is_empty() {
            return;
        }
        self.progress = true;
        self.state.gone.push(Gone {
            name: name.into(),
            validity,
            uids,
        });
    }

    /// After renumbering, the same UID can belong to unrelated mail. Leave
    /// old messages available until this folder has been fetched. During a
    /// partial pass the store can retire a verified copy as its replacement arrives.
    /// Returns whether the page limit alone held back any removals.
    fn release(&mut self) -> bool {
        // A moved message is gone from one folder and new in another. It is returned
        // before it is removed, so it does not disappear in between.
        if self.state.gone.is_empty() || self.limited {
            return false;
        }
        if self
            .state
            .folders
            .iter()
            .zip(&self.now)
            .any(|(folder, now)| {
                // Even a folder that has never answered STATUS can receive mail.
                now.shut
                    || now.due
                    || now.mark.is_none()
                    || folder.mark.is_none()
                    || !folder.news().is_empty()
                    || (folder.new_destination && !folder.want.is_empty())
            })
        {
            return false;
        }
        let mut more = false;
        let mut room = MAX_REMOVED.saturating_sub(self.page.removed.len());
        for mut gone in std::mem::take(&mut self.state.gone) {
            let at = self.state.folders.iter().position(|f| f.name == gone.name);
            let mut held = Uids::default();
            if let Some(i) = at {
                let folder = &self.state.folders[i];
                if folder.validity == gone.validity {
                    // A restored mailbox can return to its previous validity.
                    // Keep the old record until its replacement is delivered.
                    held = gone.uids.and(&folder.want);
                    gone.uids = gone.uids.minus(&held);
                } else if !folder.want.is_empty() {
                    self.state.gone.push(gone);
                    continue;
                }
            }
            more |= gone.uids.len() > room as u64;
            for uid in gone.uids.take(room) {
                let place = Place {
                    name: gone.name.clone(),
                    validity: gone.validity,
                    uid,
                };
                self.page.removed.push(place.id());
                room -= 1;
            }
            gone.uids = gone.uids.or(&held);
            if !gone.uids.is_empty() {
                self.state.gone.push(gone);
            }
        }
        more
    }

    fn finish(mut self, healthy: bool) -> Result<(Page, Coverage)> {
        self.limited |= self
            .state
            .folders
            .iter()
            .any(|folder| !folder.defer_fetch.is_empty());
        // An interrupted pass may have seen the expunge but not its destination.
        let removals = healthy && self.release();
        // The caller may apply both lists in any order.
        let removed: HashSet<&String> = self.page.removed.iter().collect();
        self.page.messages.retain(|m| !removed.contains(&m.id));
        let open = self.state.folders.iter().zip(&self.now);
        let left = open.filter(|(_, now)| !now.shut).any(|(folder, now)| {
            now.due
                || folder
                    .want
                    .newest()
                    .chain(folder.stale.newest())
                    .any(|uid| !now.failed.contains(uid))
        });
        // After a failure there can be more that this call did not get to see.
        let more = left || !healthy || removals;
        self.limited |= !more && !self.state.gone.is_empty();
        self.state.idle = !more;
        if !more {
            // Any remaining holds become known retries on the next pass.
            self.state.consecutive_holds = 0;
        }
        self.state.covered.clear();
        for (folder, now) in self.state.folders.iter_mut().zip(&self.now) {
            folder.seen = None;
            if !healthy {
                continue;
            }
            // STATUS can be skipped after a disconnect. A cached UIDVALIDITY
            // alone cannot verify a MOVE source. Empty folders need no SELECT.
            if !now.shut && !now.due {
                folder.seen = now
                    .mark
                    .filter(|mark| {
                        mark.validity == folder.validity
                            || (mark.messages == 0
                                && folder.have.is_empty()
                                && folder.want.is_empty())
                    })
                    .map(|mark| mark.validity);
            }
            folder.cooldown = folder.cooldown.saturating_sub(1);
            folder.defer_visit &= more;
            if !more && !folder.defer_fetch.is_empty() {
                folder.retry_fetch = folder
                    .retry_fetch
                    .or(&std::mem::take(&mut folder.defer_fetch));
            }
            if !now.shut
                && !now.due
                && !now.title.is_empty()
                && now.mark.is_some()
                && folder.mark == now.mark
                && folder.want.is_empty()
                && folder.stale.is_empty()
                && now.failed.is_empty()
                && !self.state.gone.iter().any(|gone| gone.name == folder.name)
            {
                folder.new_destination = false;
                self.state.covered.push(now.title.clone());
            }
        }
        let text = Some(self.state.write()?);
        if more {
            self.page.next = text;
        } else {
            self.page.cursor = text;
        }
        if healthy {
            self.session.close();
        }
        let coverage = Coverage {
            limited: self.limited,
            ..Coverage::of(&self.page)
        };
        Ok((self.page, coverage))
    }
}
