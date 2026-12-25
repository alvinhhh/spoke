//! Random histories against a simulated provider: a person who writes, sends and changes their mind,
//! a second mail client, a worker whose requests fail in every way, restarts, and mail that arrives
//! late, twice or out of order. The worker follows the same steps as `online/delivery.rs`.
//!
//! A failure prints its history and seed. `SPOKE_SEEDS=34-34` repeats that one, `1-5000` tries more.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Every one of these must have happened, or the histories prove little.
const COVERED: [&str; 21] = [
    "abandoned",
    "answered",
    "cancelled",
    "claim ran out",
    "conflict",
    "copy deleted",
    "copy found again",
    "copy never arrived",
    "discarded",
    "found to be sent already",
    "given up copy deleted",
    "kept local",
    "known copy gone",
    "late copy deleted",
    "looked in vain",
    "missing copy replaced",
    "own copy with another version",
    "sent and settled",
    "settled by sent copy",
    "queued while missing",
    "sent, but taken back before",
];

struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 33) as usize % sides
    }
    fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.roll(from.len())].clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Place {
    Editor,
    Outbox,
    /// Sent or discarded.
    Gone,
}
struct Mine {
    draft: Draft,
    place: Place,
    /// The Message-ID of the copy in use.
    copy: String,
    /// Its copy was reported missing, and nobody has asked for another one.
    missing: bool,
    /// The other client has changed a copy of it.
    disputed: bool,
    /// The other client has deleted a copy of it.
    deleted: bool,
}
struct RemoteCopy {
    draft: String,
    mid: String,
    content: Draft,
    version: u32,
    /// The other client wrote what it holds now.
    foreign: bool,
    /// It arrived after everyone had given up on it, or will.
    late: bool,
}
struct Sent {
    draft: String,
    mid: String,
    text: String,
    tid: String,
    at: i64,
    answered: bool,
}

/// What becomes of a request and of its answer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fate {
    Fine,
    AnswerLost,
    Lost,
    Busy,
    Refused,
}
#[derive(Debug, Clone)]
enum Answer {
    Saved(String),
    Removed,
    Retry,
    Unknown,
    Rejected,
    Conflict,
    Missing,
}
/// Claimed work. The provider handles it at some point, and the worker reports at another.
struct Flight<J, A> {
    job: J,
    until: i64,
    valid: bool,
    answer: Option<A>,
}
impl<J, A> Flight<J, A> {
    fn new(job: J, now: i64) -> Self {
        Self {
            job,
            until: now + LEASE,
            valid: true,
            answer: None,
        }
    }
}

struct World {
    dice: Dice,
    now: i64,
    /// How far the provider's clock is ahead.
    skew: i64,
    mail: Mailbox,
    mine: Vec<Mine>,
    copies: BTreeMap<u32, RemoteCopy>,
    /// Creations that get through at a later time.
    late: Vec<(i64, RemoteCopy)>,
    /// Message-IDs of creations that may get through, of those that did, and of copies that the
    /// worker has deleted since.
    created: BTreeSet<String>,
    arrived: BTreeSet<String>,
    removed: BTreeSet<String>,
    /// The draft that each of them was made for.
    owners: BTreeMap<String, String>,
    sent: Vec<Sent>,
    /// How often a text may still go out: once each time it is queued.
    asked: BTreeMap<String, u32>,
    remind: BTreeMap<String, Option<i64>>,
    mids: BTreeMap<String, String>,
    sends: Vec<Flight<Delivery, SendOutcome>>,
    syncs: Vec<Flight<DraftSync, Answer>>,
    serial: u32,
    history: Vec<String>,
    seen: BTreeSet<&'static str>,
}
impl Drop for World {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("{}", self.history.join("\n"));
        }
    }
}

impl World {
    fn new(seed: u64) -> Self {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        Self {
            now: 1_000_000,
            skew: dice.roll(4001) as i64 - 2000,
            dice,
            mail: mailbox(),
            mine: vec![],
            copies: BTreeMap::new(),
            late: vec![],
            created: BTreeSet::new(),
            arrived: BTreeSet::new(),
            removed: BTreeSet::new(),
            owners: BTreeMap::new(),
            sent: vec![],
            asked: BTreeMap::new(),
            remind: BTreeMap::new(),
            mids: BTreeMap::new(),
            sends: vec![],
            syncs: vec![],
            serial: 0,
            history: vec![format!("seed {seed}")],
            seen: BTreeSet::new(),
        }
    }
    fn note(&mut self, what: String) {
        self.history.push(format!("{} {what}", self.now));
    }
    fn text(&mut self) -> String {
        self.serial += 1;
        format!("text {}", self.serial)
    }
    fn some(&mut self, place: Place) -> Option<usize> {
        let all = (0..self.mine.len())
            .filter(|&i| self.mine[i].place == place)
            .collect::<Vec<_>>();
        self.dice.pick(&all)
    }
    fn index(&self, id: &str) -> usize {
        self.mine.iter().position(|m| m.draft.id == id).unwrap()
    }
    fn went_out(&self, text: &str) -> bool {
        self.sent.iter().any(|s| s.text == text)
    }
    fn fate(&mut self) -> Fate {
        let all = [
            Fate::Fine,
            Fate::Fine,
            Fate::AnswerLost,
            Fate::Lost,
            Fate::Busy,
            Fate::Refused,
        ];
        self.dice.pick(&all).unwrap()
    }

    fn step(&mut self) {
        let before = self.history.len();
        self.now += self.dice.roll(9) as i64;
        if self.dice.roll(60) == 0 {
            self.now += self.dice.roll(5000) as i64;
        }
        self.late_arrivals();
        // With these weights each situation in `COVERED` occurs in at least 5 of the 60 histories.
        match self.dice.roll(78) {
            0..=2 => self.compose(),
            3..=5 => self.edit(false),
            6..=7 => self.edit(true),
            8 => self.save_late(),
            9..=13 => self.queue(),
            14 => self.cancel(),
            15 => self.discard(),
            16..=19 => self.abandon(),
            20..=25 => self.keep_local(),
            26..=29 => self.other_client(),
            30..=33 => {
                let all = (0..self.sent.len()).collect::<Vec<_>>();
                if let Some(i) = self.dice.pick(&all) {
                    self.sent_copy_arrives(i);
                }
            }
            34 => self.reply_arrives(),
            35..=40 => self.start_send(),
            41..=49 => {
                self.start_sync();
            }
            50..=57 => self.advance_send(),
            58..=73 => self.advance_sync(),
            74..=76 => self.ask_again(),
            _ => self.interrupt(),
        }
        // Whatever did something has left a line.
        if self.history.len() > before {
            self.check();
        }
    }

    // The person.

    fn compose(&mut self) {
        if self.mine.iter().filter(|m| m.place != Place::Gone).count() > 3 {
            return;
        }
        let n = self.mine.len();
        let mut d = draft(&format!("d{n}"), &self.text());
        d.thread_id = (self.dice.roll(2) == 0).then(|| format!("thread {n}"));
        self.note(format!("compose {} {:?}", d.id, d.body));
        self.mail.origin(&d, ME, None, self.now).unwrap();
        self.mail.save(&d, self.now).unwrap();
        self.mine.push(Mine {
            draft: d,
            place: Place::Editor,
            copy: String::new(),
            missing: false,
            disputed: false,
            deleted: false,
        });
    }
    fn edit(&mut self, unchanged: bool) {
        let Some(i) = self.some(Place::Editor) else {
            return;
        };
        let body = if unchanged {
            self.mine[i].draft.body.clone()
        } else {
            self.text()
        };
        let d = edited(&self.mine[i].draft, &body);
        self.note(format!("save {} {body:?}", d.id));
        self.mail.save(&d, self.now).unwrap();
        self.mine[i].draft = d;
    }
    fn save_late(&mut self) {
        for place in [Place::Outbox, Place::Gone] {
            if let Some(i) = self.some(place) {
                let d = edited(&self.mine[i].draft, "late");
                assert_eq!(self.mail.save(&d, self.now), Err(Error::Conflict));
                assert_eq!(self.mail.queue(&d, self.now), Err(Error::Conflict));
            }
        }
    }
    fn queue(&mut self) {
        let Some(i) = self.some(Place::Editor) else {
            return;
        };
        let mut d = self.mine[i].draft.clone();
        d.revision += 1;
        d.remind_at = (self.dice.roll(3) > 0).then_some(self.now + 1_000_000);
        let conflict = self.mail.conflicts().unwrap().contains(&d.id);
        let result = self.mail.queue(&d, self.now);
        self.note(format!("queue {} {:?}: {result:?}", d.id, d.body));
        if conflict {
            assert_eq!(result, Err(Error::Conflict));
            return;
        }
        self.remind.insert(d.body.clone(), d.remind_at);
        if self.mine[i].missing {
            self.seen.insert("queued while missing");
        }
        self.mine[i].place = if result.unwrap().state == "submitted" {
            assert!(self.went_out(&d.body), "it was never sent");
            self.seen.insert("found to be sent already");
            Place::Gone
        } else {
            *self.asked.entry(d.body.clone()).or_default() += 1;
            Place::Outbox
        };
        self.mine[i].draft = d;
    }
    fn listed(&self, id: &str) -> Option<String> {
        let rows = self.mail.outbox().unwrap();
        rows.into_iter().find(|o| o.draft_id == id).map(|o| o.state)
    }
    fn cancel(&mut self) {
        let Some(i) = self.some(Place::Outbox) else {
            return;
        };
        let d = self.mine[i].draft.clone();
        let state = self.listed(&d.id).unwrap();
        let result = self.mail.cancel(&d.id);
        self.note(format!("cancel {} while {state}", d.id));
        if matches!(state.as_str(), "queued" | "failed") {
            assert_eq!(result.as_ref(), Ok(&d));
            self.mine[i].place = Place::Editor;
            // From here on it must not go out.
            *self.asked.get_mut(&d.body).unwrap() -= 1;
            self.seen.insert("cancelled");
        } else {
            assert_eq!(result, Err(Error::Uncertain));
        }
    }
    fn discard(&mut self) {
        if let Some(i) = self.some(Place::Outbox) {
            let id = self.mine[i].draft.id.clone();
            assert_eq!(self.mail.discard(&id), Err(Error::Conflict));
        }
        if let Some(i) = self.some(Place::Editor) {
            let id = self.mine[i].draft.id.clone();
            self.note(format!("discard {id}"));
            self.mail.discard(&id).unwrap();
            self.mine[i].place = Place::Gone;
            self.seen.insert("discarded");
        }
    }
    fn abandon(&mut self) {
        let waiting = self.mail.uncertain_sends().unwrap();
        let Some(u) = self.dice.pick(&waiting) else {
            return;
        };
        let i = self.index(&u.draft_id);
        assert_eq!(
            self.mail.abandon(&u.draft_id, &u.internet_id, false),
            Err(Error::Uncertain)
        );
        assert_eq!(
            self.mail.abandon(&u.draft_id, "another", true),
            Err(Error::Conflict)
        );
        let back = self.mail.abandon(&u.draft_id, &u.internet_id, true);
        self.note(format!("abandon {}", u.draft_id));
        assert_eq!(back.as_ref(), Ok(&self.mine[i].draft));
        self.mine[i].place = Place::Editor;
        self.asked.insert(back.unwrap().body, 0);
        self.seen.insert("abandoned");
    }
    fn keep_local(&mut self) {
        let mut open = self.mail.conflicts().unwrap();
        let missing = self.mine.iter().filter(|m| m.missing);
        open.extend(missing.map(|m| m.draft.id.clone()));
        let Some(id) = self.dice.pick(&open) else {
            return;
        };
        let i = self.index(&id);
        if self.mine[i].place == Place::Editor {
            self.note(format!("keep local {id}"));
            let kept = self.mail.keep_local(&id);
            assert_eq!(kept.as_ref(), Ok(&self.mine[i].draft));
            self.replace_copy(i);
        }
    }
    /// The person wants a missing copy back, or is just impatient.
    fn ask_again(&mut self) {
        let Some(i) = self.some(Place::Editor) else {
            return;
        };
        let id = self.mine[i].draft.id.clone();
        let result = self.mail.retry_draft(&id);
        self.note(format!("upload {id} again: {result:?}"));
        if self.mail.conflicts().unwrap().contains(&id) {
            assert_eq!(result, Err(Error::Conflict));
        } else {
            result.unwrap();
            if self.mine[i].missing {
                self.replace_copy(i);
            }
        }
    }
    /// The next upload makes another copy.
    fn replace_copy(&mut self, i: usize) {
        self.mine[i].copy.clear();
        self.seen
            .insert(if std::mem::take(&mut self.mine[i].missing) {
                "missing copy replaced"
            } else {
                "kept local"
            });
    }

    // The provider.

    fn other_client(&mut self) {
        let keys = self.copies.keys().copied().collect::<Vec<_>>();
        let Some(key) = self.dice.pick(&keys) else {
            return;
        };
        let what = self.dice.roll(4);
        let text = self.text();
        let copy = self.copies.get_mut(&key).unwrap();
        // Reading or moving it makes a new version too.
        copy.version += 1;
        let id = copy.draft.clone();
        if what == 0 {
            copy.content.body = format!("their {text}");
            copy.foreign = true;
        } else if what == 1 {
            self.copies.remove(&key);
        }
        let i = self.index(&id);
        self.mine[i].disputed |= what == 0;
        self.mine[i].deleted |= what == 1;
        self.note(format!("other client {what} on copy {key} of {id}"));
    }
    fn sent_copy_arrives(&mut self, i: usize) {
        let s = &self.sent[i];
        let place = self.mine[self.index(&s.draft)].place;
        let message = Message {
            account_id: "work".into(),
            id: format!("copy {}", s.mid),
            thread_id: s.tid.clone(),
            internet_id: s.mid.clone(),
            from: format!("Studio <{ME}>"),
            folder: "sent".into(),
            at: s.at,
            ..Message::default()
        };
        let (id, text) = (s.draft.clone(), s.text.clone());
        self.note(format!("sent copy of {id} {text:?} arrives"));
        receive(&mut self.mail, message);
        if place == Place::Outbox && self.listed(&id).is_none() {
            self.seen.insert("settled by sent copy");
        }
        if place == Place::Editor {
            self.seen.insert("sent, but taken back before");
        }
    }
    fn reply_arrives(&mut self) {
        let all = (0..self.sent.len()).collect::<Vec<_>>();
        let Some(i) = self.dice.pick(&all) else {
            return;
        };
        let stranger = self.dice.roll(3) == 0;
        let s = &mut self.sent[i];
        s.answered |= !stranger;
        let message = Message {
            account_id: "work".into(),
            id: format!("reply {stranger} {}", s.mid),
            thread_id: s.tid.clone(),
            internet_id: format!("reply-{i}@paper.example"),
            in_reply_to: s.mid.clone(),
            from: if stranger { "x@example.org" } else { MAYA }.into(),
            folder: "inbox".into(),
            at: s.at + 60,
            ..Message::default()
        };
        let line = format!("reply to {} {:?}, stranger {stranger}", s.draft, s.text);
        self.note(line);
        receive(&mut self.mail, message);
    }
    /// The provider accepts a message.
    fn accept(&mut self, mid: &str, d: &Draft) {
        self.note(format!("{} {:?} goes out", d.id, d.body));
        let asked = self.asked.entry(d.body.clone()).or_default();
        assert!(*asked > 0, "{:?} went out twice or unasked", d.body);
        *asked -= 1;
        self.sent.push(Sent {
            draft: d.id.clone(),
            mid: mid.into(),
            text: d.body.clone(),
            tid: d.thread_id.clone().unwrap_or_else(|| format!("new {mid}")),
            at: self.now + self.skew,
            answered: false,
        });
    }
    /// A new copy exists from now on.
    fn arrive(&mut self, copy: RemoteCopy) -> String {
        self.serial += 1;
        let key = self.serial;
        self.note(format!("copy {key} of {} is there", copy.draft));
        self.arrived.insert(copy.mid.clone());
        self.copies.insert(key, copy);
        format!("{key}/1")
    }
    fn late_arrivals(&mut self) {
        let (due, later) = std::mem::take(&mut self.late)
            .into_iter()
            .partition::<Vec<_>, _>(|(at, _)| *at <= self.now);
        self.late = later;
        for (_, copy) in due {
            self.arrive(copy);
        }
    }
    /// What the online worker does with a draft.
    fn upload(&mut self, job: &DraftSync, fate: Fate) -> Answer {
        let mid = &job.delivery.internet_id;
        let found = if let Some(reference) = &job.remote {
            let (key, version) = reference.split_once('/').unwrap();
            let key = key.parse::<u32>().unwrap();
            match self.copies.get(&key) {
                None if job.discard => return Answer::Removed,
                None => return Answer::Missing,
                Some(c) if c.version.to_string() != version => {
                    if !job.wrote_draft(&c.content) {
                        return Answer::Conflict;
                    }
                    self.seen.insert("own copy with another version");
                    Some(key)
                }
                Some(_) => Some(key),
            }
        } else if job.reconcile {
            match self.copies.iter().find(|(_, c)| &c.mid == mid) {
                Some((_, c)) if !job.wrote_draft(&c.content) => return Answer::Conflict,
                Some((key, _)) => {
                    self.seen.insert("copy found again");
                    Some(*key)
                }
                None if job.conclusive => return Answer::Missing,
                None => {
                    self.seen.insert("looked in vain");
                    return Answer::Unknown;
                }
            }
        } else {
            None
        };
        match fate {
            Fate::Busy => return Answer::Retry,
            Fate::Refused => return Answer::Rejected,
            Fate::Lost if found.is_some() => return Answer::Unknown,
            Fate::Lost | Fate::Fine | Fate::AnswerLost => {}
        }
        let content = &job.delivery.draft;
        let answer = if let Some(key) = found {
            let copy = self.copies.get_mut(&key).unwrap();
            assert!(!copy.foreign, "the other client's work is lost");
            if job.discard {
                self.seen.insert("copy deleted");
                if copy.late {
                    // Of a draft that is gone, or one that has a new copy by now.
                    self.seen.insert(if self.owners[mid] == content.id {
                        "late copy deleted"
                    } else {
                        "given up copy deleted"
                    });
                }
                self.copies.remove(&key);
                self.removed.insert(mid.clone());
                Answer::Removed
            } else {
                copy.version += 1;
                copy.content = content.clone();
                Answer::Saved(format!("{key}/{}", copy.version))
            }
        } else {
            assert!(!job.discard, "there is nothing to delete");
            assert!(self.created.insert(mid.clone()), "it may exist twice");
            let copy = RemoteCopy {
                draft: content.id.clone(),
                mid: mid.clone(),
                content: content.clone(),
                version: 1,
                foreign: false,
                late: fate == Fate::Lost,
            };
            if copy.late {
                // It never gets through, or some time within two days.
                let longest = [4000, 172_800][self.dice.roll(2)];
                let at = self.now + self.dice.roll(longest) as i64;
                if self.dice.roll(3) > 0 {
                    self.late.push((at, copy));
                }
                return Answer::Unknown;
            }
            Answer::Saved(self.arrive(copy))
        };
        if fate == Fate::AnswerLost {
            Answer::Unknown
        } else {
            answer
        }
    }

    // The worker.

    fn start_send(&mut self) {
        let Some(job) = self.mail.claim(self.now).unwrap() else {
            return;
        };
        let mine = &self.mine[self.index(&job.draft.id)];
        assert_eq!((mine.place, &mine.draft), (Place::Outbox, &job.draft));
        // A Message-ID stands for one text, and a text keeps its Message-ID.
        let text = job.draft.body.clone();
        let known = self
            .mids
            .entry(text.clone())
            .or_insert(job.internet_id.clone());
        assert_eq!(*known, job.internet_id);
        let same = self.mids.values().filter(|mid| **mid == job.internet_id);
        assert_eq!(same.count(), 1);
        self.note(format!("claim {} {text:?}", job.draft.id));
        self.sends.push(Flight::new(job, self.now));
    }
    fn start_sync(&mut self) -> bool {
        let Some(job) = self.mail.claim_draft(self.now).unwrap() else {
            return false;
        };
        let d = &job.delivery.draft;
        let mid = &job.delivery.internet_id;
        let busy = self.syncs.iter().any(|f| {
            let other = &f.job.delivery;
            let same = other.draft.id == d.id || &other.internet_id == mid;
            same && f.valid && f.until >= self.now
        });
        assert!(!busy, "claimed twice");
        if job.discard {
            let owner = &self.mine[self.index(&self.owners[mid])];
            assert!(d.body.is_empty() && (job.reconcile || job.remote.is_some()));
            assert!(owner.place == Place::Gone || &owner.copy != mid, "in use");
        } else {
            let i = self.index(&d.id);
            let mine = &mut self.mine[i];
            assert_eq!((mine.place, &mine.draft), (Place::Editor, d));
            assert!(!mine.missing, "nobody asked for another copy");
            assert!(mine.copy.is_empty() || &mine.copy == mid);
            mine.copy = mid.clone();
            let owner = self.owners.entry(mid.clone()).or_insert(d.id.clone());
            assert_eq!(*owner, d.id);
        }
        self.note(format!(
            "claim draft {} {:?} remote {:?} discard {} reconcile {} conclusive {}",
            d.id, d.body, job.remote, job.discard, job.reconcile, job.conclusive
        ));
        self.syncs.push(Flight::new(job, self.now));
        true
    }
    fn handle_send(&mut self, flight: &mut Flight<Delivery, SendOutcome>, fate: Fate) {
        // Nothing takes longer than a claim lasts.
        let fate = if self.now > flight.until {
            Fate::Lost
        } else {
            fate
        };
        if matches!(fate, Fate::Fine | Fate::AnswerLost) {
            self.accept(&flight.job.internet_id, &flight.job.draft);
        }
        flight.answer = Some(match fate {
            Fate::Fine => SendOutcome::Submitted,
            Fate::AnswerLost | Fate::Lost => SendOutcome::Unknown,
            Fate::Busy => SendOutcome::Retry { at: self.now + 30 },
            Fate::Refused => SendOutcome::Failed,
        });
    }
    fn handle_sync(&mut self, flight: &mut Flight<DraftSync, Answer>, fate: Fate) {
        let answer = if self.now > flight.until {
            Answer::Unknown
        } else {
            self.upload(&flight.job, fate)
        };
        let mid = &flight.job.delivery.internet_id;
        let id = self.owners[mid].clone();
        self.note(format!("copy of {id}: {fate:?}, {answer:?}"));
        let owner = &self.mine[self.index(&id)];
        match answer {
            Answer::Conflict => {
                assert!(owner.disputed, "a false conflict");
                self.seen.insert("conflict");
            }
            Answer::Missing => {
                let known = self.arrived.contains(mid);
                // Or we deleted it, and the answer to that was lost.
                let ours = flight.job.discard && self.removed.contains(mid);
                assert!(!known || ours || owner.deleted, "it is not missing");
                self.seen.insert(if known {
                    "known copy gone"
                } else {
                    "copy never arrived"
                });
            }
            _ => {}
        }
        flight.answer = Some(answer);
    }
    fn report(&mut self, job: &DraftSync, answer: &Answer) -> Result<()> {
        let outcome = match answer {
            Answer::Saved(reference) => DraftOutcome::Saved(reference),
            Answer::Removed => DraftOutcome::Removed,
            Answer::Retry => DraftOutcome::Retry { at: self.now + 30 },
            Answer::Unknown => DraftOutcome::Unknown,
            Answer::Rejected => DraftOutcome::Rejected,
            Answer::Conflict => DraftOutcome::Conflict,
            Answer::Missing => DraftOutcome::Missing,
        };
        let result = self.mail.settle_draft(job, outcome, self.now);
        if outcome == DraftOutcome::Missing && result.is_ok() && !job.discard {
            let i = self.index(&job.delivery.draft.id);
            self.mine[i].missing = true;
        }
        result
    }
    /// A report is refused only if the claim ran out or the app was restarted.
    fn accepted(&mut self, result: Result<()>, valid: bool, until: i64) {
        if valid && self.now <= until {
            assert_eq!(result, Ok(()));
        } else {
            assert!(matches!(result, Ok(()) | Err(Error::Conflict)));
            self.seen.insert("claim ran out");
        }
    }
    fn advance_send(&mut self) {
        if self.sends.is_empty() {
            return;
        }
        let i = self.dice.roll(self.sends.len());
        let mut flight = self.sends.swap_remove(i);
        let Some(outcome) = flight.answer else {
            let fate = self.fate();
            self.handle_send(&mut flight, fate);
            self.sends.push(flight);
            return;
        };
        let result = self.mail.settle(&flight.job, outcome);
        self.note(format!(
            "report {} {outcome:?}: {result:?}",
            flight.job.draft.id
        ));
        if outcome == SendOutcome::Submitted && result.is_ok() {
            self.seen.insert("sent and settled");
        }
        self.accepted(result, flight.valid, flight.until);
    }
    fn advance_sync(&mut self) {
        if self.syncs.is_empty() {
            return;
        }
        let i = self.dice.roll(self.syncs.len());
        let mut flight = self.syncs.swap_remove(i);
        let Some(answer) = flight.answer.clone() else {
            let mut fate = self.fate();
            let job = &flight.job;
            if job.remote.is_none() && !job.reconcile && self.dice.roll(3) == 0 {
                // What gets lost here is the hardest to clean up.
                fate = Fate::Lost;
            }
            self.handle_sync(&mut flight, fate);
            self.syncs.push(flight);
            return;
        };
        let result = self.report(&flight.job, &answer);
        self.note(format!(
            "report copy of {}: {result:?}",
            flight.job.delivery.draft.id
        ));
        self.accepted(result, flight.valid, flight.until);
    }
    /// The worker, or the whole app, stops. Requests that are under way may still get through.
    fn interrupt(&mut self) {
        let restart = self.dice.roll(3) > 0;
        self.note(format!("interrupted, restart {restart}"));
        for mut flight in std::mem::take(&mut self.sends) {
            if flight.answer.is_none() && self.dice.roll(2) == 0 {
                self.handle_send(&mut flight, Fate::AnswerLost);
            }
            flight.valid &= !restart;
            // Some answers are still reported, too late.
            if flight.answer.is_some() && self.dice.roll(2) == 0 {
                self.sends.push(flight);
            }
        }
        for mut flight in std::mem::take(&mut self.syncs) {
            if flight.answer.is_none() && self.dice.roll(2) == 0 {
                self.handle_sync(&mut flight, Fate::AnswerLost);
            }
            flight.valid &= !restart;
            if flight.answer.is_some() && self.dice.roll(2) == 0 {
                self.syncs.push(flight);
            }
        }
        if restart {
            reopen(&self.mail);
        }
    }

    // What must hold at any time.

    fn check(&mut self) {
        let drafts = self.mail.drafts().unwrap();
        let conflicts = self.mail.conflicts().unwrap();
        let outbox = self.mail.outbox().unwrap();
        let troubles = self.mail.draft_troubles().unwrap();
        // Looking at one of those that are gone is enough each time.
        let gone = self.some(Place::Gone);
        for i in 0..self.mine.len() {
            if self.mine[i].place == Place::Gone && gone != Some(i) {
                continue;
            }
            let d = self.mine[i].draft.clone();
            let listed = outbox.iter().any(|o| o.draft_id == d.id);
            if self.mine[i].place == Place::Outbox && !listed {
                assert!(self.went_out(&d.body), "{} is lost", d.id);
                self.mine[i].place = Place::Gone;
            }
            let place = self.mine[i].place;
            assert_eq!(listed, place == Place::Outbox, "{}", d.id);
            assert_eq!(drafts.contains(&d), place == Place::Editor, "{}", d.id);
            if conflicts.contains(&d.id) {
                assert!(place != Place::Gone && self.mine[i].disputed);
            }
            let missing = troubles
                .iter()
                .any(|t| t.draft_id == d.id && t.state == "missing");
            let expected = place == Place::Editor && self.mine[i].missing;
            assert_eq!(missing, expected, "{}", d.id);
            let stored = self.mail.draft(&d.id).unwrap();
            assert_eq!(stored, (place != Place::Gone).then_some(d));
        }
        let count = |place: Place| self.mine.iter().filter(|m| m.place == place).count();
        assert_eq!(drafts.len(), count(Place::Editor));
        assert_eq!(outbox.len(), count(Place::Outbox));
        let unsent = drafts.len() + outbox.len() > 0;
        assert_eq!(self.mail.has_unsent().unwrap(), unsent);
    }

    /// Nothing fails any more, everything arrives, and the person answers every question but one:
    /// conflicts stay.
    fn settle_down(&mut self) {
        self.note("everything works again".into());
        self.sends.clear();
        self.syncs.clear();
        // Long enough for the last look at anything that may turn up late.
        for round in 0..12 {
            self.now += 1000 << round;
            self.late_arrivals();
            for i in 0..self.sent.len() {
                if round % 3 == 0 {
                    self.sent_copy_arrives(i);
                }
            }
            while let Some(job) = self.mail.claim(self.now).unwrap() {
                self.accept(&job.internet_id, &job.draft);
                self.mail.settle(&job, SendOutcome::Submitted).unwrap();
            }
            self.check();
            let conflicts = self.mail.conflicts().unwrap();
            for i in 0..self.mine.len() {
                let m = &self.mine[i];
                let open = m.place == Place::Editor && !conflicts.contains(&m.draft.id);
                if open && (round == 0 || m.missing) {
                    self.mail.retry_draft(&m.draft.id).unwrap();
                    if self.mine[i].missing {
                        self.replace_copy(i);
                    }
                }
            }
            while self.start_sync() {}
            for mut flight in std::mem::take(&mut self.syncs) {
                self.handle_sync(&mut flight, Fate::Fine);
                let answer = flight.answer.unwrap();
                self.report(&flight.job, &answer).unwrap();
            }
            self.check();
        }

        assert!(self.mail.claim_draft(self.now + 99_999).unwrap().is_none());
        for o in self.mail.outbox().unwrap() {
            assert!(matches!(o.state.as_str(), "failed" | "uncertain"));
            let text = &self.mine[self.index(&o.draft_id)].draft.body;
            assert!(
                !self.went_out(text),
                "{text:?} went out, and nobody noticed"
            );
        }
        let conflicts = self.mail.conflicts().unwrap();
        for m in &self.mine {
            let id = &m.draft.id;
            let ours = self
                .copies
                .values()
                .filter(|c| &c.draft == id && !c.foreign)
                .collect::<Vec<_>>();
            let current = ours.iter().all(|c| c.content.body == m.draft.body);
            match m.place {
                Place::Gone => assert!(ours.is_empty(), "{id} left a copy"),
                Place::Editor if !conflicts.contains(id) => {
                    assert!(current, "{id} has an outdated copy");
                    // One that nobody touched, or none, or a new one.
                    let whole = !m.disputed && !m.deleted;
                    assert!(ours.len() == 1 || ours.is_empty() && !whole, "{id}");
                }
                _ => assert!(ours.len() < 2, "{id}"),
            }
            self.check_sent(m);
        }
        let graves = "SELECT count(*) FROM drafts WHERE conflict=3";
        let graves: i64 = self.mail.db.query_row(graves, [], |r| r.get(0)).unwrap();
        assert_eq!(graves, 0);
    }
    fn check_sent(&self, m: &Mine) {
        let sent = || self.sent.iter().filter(move |s| s.draft == m.draft.id);
        let earlier = self.mail.earlier_sends().unwrap();
        let earlier = earlier
            .into_iter()
            .filter(|e| e.draft_id == m.draft.id)
            .map(|e| (e.internet_id, e.unchanged))
            .collect::<BTreeSet<_>>();
        let expected = sent()
            .filter(|_| m.place != Place::Gone)
            .map(|s| (s.mid.clone(), s.text == m.draft.body))
            .collect::<BTreeSet<_>>();
        assert_eq!(earlier, expected, "{}", m.draft.id);

        let reminders = self.mail.reminders().unwrap();
        let reminder = reminders.iter().find(|r| r.draft_id == m.draft.id);
        // Texts are numbered.
        let newest = sent().max_by_key(|s| s.text[5..].parse::<u32>().unwrap());
        let due = newest.and_then(|s| self.remind[&s.text]);
        assert_eq!(reminder.map(|r| r.due), due, "{}", m.draft.id);
        let (Some(reminder), Some(newest)) = (reminder, newest) else {
            return;
        };
        assert_eq!(reminder.thread_id, newest.tid);
        if sent().any(|s| s.mid == newest.mid && s.answered) {
            assert_eq!(reminder.state, "answered");
        } else if sent().all(|s| !s.answered) {
            assert_eq!(reminder.state, "active");
        }
    }
}

#[test]
fn random_histories_lose_nothing_and_send_nothing_twice() {
    let asked = std::env::var("SPOKE_SEEDS").ok();
    let (first, last) = asked.as_ref().map_or((1, 60), |range| {
        let (first, last) = range.split_once('-').unwrap();
        (first.parse().unwrap(), last.parse().unwrap())
    });
    let mut seen = BTreeSet::new();
    for seed in first..=last {
        let mut world = World::new(seed);
        for _ in 0..300 {
            world.step();
        }
        world.settle_down();
        if world.sent.iter().any(|s| s.answered) {
            world.seen.insert("answered");
        }
        seen.append(&mut world.seen);
    }
    if asked.is_none() {
        assert_eq!(seen, BTreeSet::from(COVERED));
    }
}
