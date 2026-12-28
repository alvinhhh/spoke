//! Random histories against a simulated provider: a person who writes, sends and changes their mind,
//! a second mail client that changes, deletes and sends the same drafts, a worker whose requests fail
//! in every way, restarts, and mail that arrives late, twice or out of order. The worker follows the
//! same steps as `online/delivery.rs`. Half of the histories name things like Graph, half like Gmail.
//!
//! A failure prints its history and seed. `SPOKE_SEEDS=34-34` repeats that one, `1-5000` tries more.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// Every one of these must have happened, or the histories prove little.
const COVERED: [&str; 33] = [
    "abandoned",
    "answered",
    "approved sending after copy loss",
    "approved sending after replacing a copy",
    "cancelled",
    "claim ran out",
    "conflict",
    "copy deleted",
    "copy found again",
    "copy looked at",
    "copy never arrived",
    "discarded",
    "edit found before sending",
    "edit found by a look",
    "found to be sent already",
    "given up copy deleted",
    "kept local",
    "known copy gone",
    "known Sent item under another ID",
    "late copy deleted",
    "loss found before sending",
    "looked in vain",
    "missing copy replaced",
    "own copy with another version",
    "queued while missing",
    "refused sending after replacing a copy",
    "refused sending without approval",
    "sent and settled",
    "sent, but taken back before",
    "sent by the other client",
    "sent by the other client before it was queued",
    "sent by the other client with another text",
    "settled by sent copy",
];

type Step = (usize, fn(&mut World));

/// What happens, and how often. If a situation in `COVERED` becomes too rare, change these weights.
/// `--nocapture` shows in how many histories each one occurred.
const STEPS: [Step; 19] = [
    (3, World::compose),
    (3, |w| w.edit(false)),
    (2, |w| w.edit(true)),
    (1, World::save_late),
    (5, World::queue),
    (1, World::cancel),
    (1, World::discard),
    (4, World::abandon),
    (6, World::keep_local),
    (9, World::other_client),
    (4, World::some_sent_copy_arrives),
    (1, World::reply_arrives),
    (6, World::start_send),
    (9, |w| {
        w.start_sync();
    }),
    (8, World::advance_send),
    (16, World::advance_sync),
    (3, World::ask_again),
    (7, World::draft_copy_arrives),
    (1, World::interrupt),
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
    /// Copies that were replaced after they were lost. Any of them may have been sent, and asking for
    /// a replacement did not approve sending.
    missing_copies: BTreeSet<String>,
    /// The other client has changed a copy of it.
    disputed: bool,
    /// The other client has deleted or sent a copy of it.
    deleted: bool,
    /// The item that we know its copy by.
    item: Option<u32>,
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
    /// The other client did this.
    theirs: Option<Theirs>,
}
struct Theirs {
    /// The copy it was. Graph keeps the item, but either provider can replace the Message-ID.
    key: u32,
    content: Draft,
    renamed: bool,
    /// The person at this device cannot know yet.
    secret: bool,
    /// The feed has shown it, and it was recognised as a copy of the draft.
    noticed: bool,
    /// It had the text of the draft when it was noticed. What was asked for as a reminder.
    same: bool,
    remind: Option<i64>,
}

/// The key and the version in a reference.
fn version(reference: &str) -> (u32, u32) {
    let r: serde_json::Value = serde_json::from_str(reference).unwrap();
    let tag = r["revision"].as_str().unwrap().trim_end_matches('"');
    let (key, version) = tag.rsplit_once('-').unwrap();
    let key = key.trim_start_matches(|c: char| !c.is_ascii_digit());
    assert!(r["id"].as_str().unwrap().ends_with(&format!(" {key}")));
    (key.parse().unwrap(), version.parse().unwrap())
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

/// A draft as a feed lists it.
fn shown(d: &Draft, mid: &str, id: String, folder: &str) -> Message {
    let list = |field: &str| vec![field.to_owned(); usize::from(!field.is_empty())];
    Message {
        account_id: "work".into(),
        id,
        thread_id: d.thread_id.clone().unwrap_or_else(|| "new".into()),
        internet_id: mid.into(),
        from: ME.into(),
        to: list(&d.to),
        bcc: list(&d.bcc),
        subject: d.subject.clone(),
        body: d.body.clone(),
        folder: folder.into(),
        ..Message::default()
    }
}

struct World {
    dice: Dice,
    /// The connection is good, so most of the trouble comes from the other client.
    calm: bool,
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
    /// Copies that were reported missing. Their claims no longer block a replacement.
    lost: BTreeSet<String>,
    /// Copies that turned up in Sent, by the Message-ID that we gave them.
    found: BTreeSet<String>,
    /// Every version of every copy, as the feed lists it.
    listed: Vec<Message>,
    sent: Vec<Sent>,
    /// How often a text may still go out: once each time it is queued.
    asked: BTreeMap<String, u32>,
    remind: BTreeMap<String, Option<i64>>,
    /// The Message-ID of each text that was picked up, and how often it may have been handed over.
    mids: BTreeMap<String, (String, u32)>,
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
        let mut mail = mailbox();
        if seed.is_multiple_of(2) {
            mail.account.provider = Provider::Graph;
        }
        Self {
            now: 1_000_000,
            skew: dice.roll(4001) as i64 - 2000,
            dice,
            calm: (seed / 2).is_multiple_of(2),
            mail,
            mine: vec![],
            copies: BTreeMap::new(),
            late: vec![],
            created: BTreeSet::new(),
            arrived: BTreeSet::new(),
            removed: BTreeSet::new(),
            owners: BTreeMap::new(),
            lost: BTreeSet::new(),
            found: BTreeSet::new(),
            listed: vec![],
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
    /// Whether we can know that this text went out.
    fn went_out(&self, text: &str) -> bool {
        let known = |s: &Sent| s.theirs.as_ref().is_none_or(|t| t.noticed);
        self.sent.iter().any(|s| s.text == text && known(s))
    }
    fn graph(&self) -> bool {
        self.mail.account.provider == Provider::Graph
    }
    /// The ID of a copy and of its version.
    fn names(&self, key: u32, version: u32) -> (String, String) {
        if self.graph() {
            (format!("item {key}"), format!("W/\"{key}-{version}\""))
        } else {
            (format!("draft {key}"), format!("message {key}-{version}"))
        }
    }
    fn reference(&self, key: u32, version: u32) -> String {
        let (id, revision) = self.names(key, version);
        serde_json::json!({"id":id,"revision":revision}).to_string()
    }
    fn fate(&mut self) -> Fate {
        if self.calm && self.dice.roll(6) > 0 {
            return Fate::Fine;
        }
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
        let mut roll = self.dice.roll(STEPS.iter().map(|(weight, _)| weight).sum());
        for (weight, act) in STEPS {
            if roll < weight {
                act(self);
                break;
            }
            roll -= weight;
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
        if self.dice.roll(3) == 0 {
            d.bcc = "lee@paper.example".into();
        }
        self.note(format!("compose {} {:?}", d.id, d.body));
        self.mail.origin(&d, ME, None, self.now).unwrap();
        self.mail.save(&d, self.now).unwrap();
        self.mine.push(Mine {
            draft: d,
            place: Place::Editor,
            copy: String::new(),
            missing: false,
            missing_copies: BTreeSet::new(),
            disputed: false,
            deleted: false,
            item: None,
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
        let previous = self.mine[i].draft.revision;
        self.mail
            .save_if_current(&d, self.now, Some(previous), true)
            .unwrap();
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
        let replaced = !self.mine[i].missing_copies.is_empty();
        let missing = self.mine[i].missing || replaced;
        let before = (conflict || missing).then(|| dump(&self.mail.db));
        let mut result =
            self.mail
                .queue_if_current(&d, self.now, Some(self.mine[i].draft.revision), false);
        self.note(format!("queue {} {:?}: {result:?}", d.id, d.body));
        if conflict {
            assert_eq!(result, Err(Error::Conflict));
            assert_eq!(dump(&self.mail.db), before.unwrap());
            return;
        }
        if missing {
            assert_eq!(result, Err(Error::DraftMissing));
            assert_eq!(dump(&self.mail.db), before.unwrap());
            self.seen.insert("refused sending without approval");
            if replaced {
                self.seen.insert("refused sending after replacing a copy");
            }
            if self.dice.roll(3) == 0 {
                self.note(format!("leave {} in the editor", d.id));
                return;
            }
            // Save the scheduling choice so the person can approve this exact revision.
            let previous = self.mine[i].draft.revision;
            self.note(format!("save {} revision {}", d.id, d.revision));
            self.mail
                .save_if_current(&d, self.now, Some(previous), false)
                .unwrap();
            let before = dump(&self.mail.db);
            assert_eq!(
                self.mail
                    .queue_if_current(&d, self.now, Some(previous), true),
                Err(Error::Conflict)
            );
            assert_eq!(dump(&self.mail.db), before);
            assert_eq!(
                self.mail
                    .queue_if_current(&d, self.now, Some(d.revision), false),
                Err(Error::DraftMissing)
            );
            assert_eq!(dump(&self.mail.db), before);
            self.note(format!("approve {} revision {}", d.id, d.revision));
            result = self
                .mail
                .queue_if_current(&d, self.now, Some(d.revision), true);
            self.seen.insert("approved sending after copy loss");
            if replaced {
                self.seen.insert("approved sending after replacing a copy");
            }
        }
        let queued = result.unwrap();
        self.remind.insert(d.body.clone(), d.remind_at);
        let earlier = self.mail.earlier_sends().unwrap();
        if self.mine[i].missing || earlier.iter().any(|e| e.draft_id == d.id) {
            self.seen.insert("queued while missing");
            // They want this to go out nevertheless.
            self.told(i);
        }
        self.mine[i].place = if queued.state == "submitted" {
            assert!(self.went_out(&d.body), "it was never sent");
            self.seen.insert("found to be sent already");
            for s in self.sent.iter_mut().filter(|s| s.text == d.body) {
                if let Some(t) = s.theirs.as_mut().filter(|t| t.same) {
                    t.remind = d.remind_at;
                    self.seen
                        .insert("sent by the other client before it was queued");
                }
            }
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
            self.mail
                .discard_if_current(&id, Some(self.mine[i].draft.revision))
                .unwrap();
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
        // Taking the send back does not account for earlier missing copies.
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
        self.told(i);
        let copy = std::mem::take(&mut self.mine[i].copy);
        if self.lost.contains(&copy) && !self.found.contains(&copy) {
            self.mine[i].missing_copies.insert(copy);
        }
        self.mine[i].item = None;
        self.seen
            .insert(if std::mem::take(&mut self.mine[i].missing) {
                "missing copy replaced"
            } else {
                "kept local"
            });
    }

    /// They know that the other client may have sent it, and have decided what to do.
    fn told(&mut self, i: usize) {
        let id = &self.mine[i].draft.id;
        let sent = self.sent.iter_mut().filter(|s| &s.draft == id);
        sent.filter_map(|s| s.theirs.as_mut())
            .for_each(|t| t.secret = false);
    }

    // The provider.

    fn other_client(&mut self) {
        let keys = self.copies.keys().copied().collect::<Vec<_>>();
        let Some(key) = self.dice.pick(&keys) else {
            return;
        };
        let what = self.dice.roll(7);
        let (edited, deleted, sent) = (what < 2, what == 2, what > 4);
        let text = self.text();
        let copy = self.copies.get_mut(&key).unwrap();
        // Reading or moving it makes a new version too.
        copy.version += 1;
        let id = copy.draft.clone();
        if edited {
            copy.content.body = format!("their {text}");
            copy.foreign = true;
        }
        self.list(key);
        let i = self.index(&id);
        self.mine[i].disputed |= edited;
        self.mine[i].deleted |= deleted || sent;
        self.note(format!(
            "other client on copy {key} of {id}: edited {edited}, deleted {deleted}, sent {sent}"
        ));
        if deleted || sent {
            let copy = self.copies.remove(&key).unwrap();
            if sent {
                self.sent_by_other_client(key, copy);
            }
        }
    }
    fn sent_by_other_client(&mut self, key: u32, copy: RemoteCopy) {
        let mine = &self.mine[self.index(&copy.draft)];
        // Anything else was given up here before.
        let secret = mine.copy == copy.mid && !mine.missing;
        let renamed = self.dice.roll(3) == 0;
        let mid = if renamed {
            format!("renamed-{key}@paper.example")
        } else {
            copy.mid
        };
        let tid = copy.content.thread_id.clone();
        self.note(format!("it was sent as {mid}"));
        self.sent.push(Sent {
            draft: copy.draft,
            text: copy.content.body.clone(),
            tid: tid.unwrap_or_else(|| format!("new {key}")),
            mid,
            at: self.now + self.skew,
            answered: false,
            theirs: Some(Theirs {
                key,
                content: copy.content,
                renamed,
                secret,
                noticed: false,
                same: false,
                remind: None,
            }),
        });
    }
    /// A version of a copy as the feed shows it, now or later. Hidden recipients can be missing.
    fn list(&mut self, key: u32) {
        let copy = &self.copies[&key];
        let (id, revision) = self.names(key, copy.version);
        let (id, revision) = if self.graph() {
            let tag = revision.trim_start_matches("W/").trim_matches('"');
            (id, tag.to_owned())
        } else {
            (revision, self.listed.len().to_string())
        };
        let hidden = self.dice.roll(3) > 0;
        let message = shown(&copy.content, &copy.mid, id, "drafts");
        self.listed.push(Message {
            revision,
            bcc: if hidden { message.bcc.clone() } else { vec![] },
            at: self.now + self.skew,
            ..message
        });
    }
    /// Which of so many items a feed reports. Most of the time it is up to date.
    fn news(&mut self, count: usize) -> Option<usize> {
        let first = if self.dice.roll(4) == 0 {
            0
        } else {
            count.saturating_sub(4)
        };
        (count > 0).then(|| first + self.dice.roll(count - first))
    }
    fn draft_copy_arrives(&mut self) {
        let Some(i) = self.news(self.listed.len()) else {
            return;
        };
        let message = self.listed[i].clone();
        self.note(format!(
            "draft {} {} {:?} arrives",
            message.id, message.revision, message.body
        ));
        receive(&mut self.mail, message);
    }
    fn some_sent_copy_arrives(&mut self) {
        if let Some(i) = self.news(self.sent.len()) {
            self.sent_copy_arrives(i);
        }
    }
    fn sent_copy_arrives(&mut self, i: usize) {
        if self.sent[i].theirs.is_some() {
            return self.their_copy_arrives(i);
        }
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
    fn their_copy_arrives(&mut self, i: usize) {
        let graph = self.graph();
        let s = &self.sent[i];
        let t = s.theirs.as_ref().unwrap();
        let id = if graph {
            format!("item {}", t.key)
        } else {
            format!("sent {}", t.key)
        };
        let message = Message {
            thread_id: s.tid.clone(),
            at: s.at,
            ..shown(&t.content, &s.mid, id, "sent")
        };
        let n = self.index(&s.draft);
        let mine = &self.mine[n];
        let id = mine.draft.id.clone();
        // Every copy keeps its original Message-ID in the draft's history, even after keeping
        // the local version of a conflict. The feed can also identify the current Graph item.
        let item = graph && mine.item == Some(t.key);
        let current = item || !mine.copy.is_empty() && mine.copy == s.mid;
        let live = self.mail.draft(&id).unwrap().is_some();
        let known = live && (item || self.owners.get(&s.mid) == Some(&id));
        let (first, renamed) = (!t.noticed, t.renamed);
        let same = s.text == mine.draft.body;
        let state = self.listed(&id);
        self.note(format!(
            "their copy of {id} {:?} arrives",
            self.sent[i].text
        ));
        receive(&mut self.mail, message);
        if !known {
            return;
        }
        // It is no longer missing. What was sent is compared with the draft instead.
        let given = if item {
            self.mine[n].copy.clone()
        } else {
            self.sent[i].mid.clone()
        };
        self.mine[n].missing_copies.remove(&given);
        self.found.insert(given);
        let conflict = self.mail.conflicts().unwrap().contains(&id);
        if current && (item || self.mine[n].item.is_none()) && !conflict {
            // That was the copy itself, so there is none now.
            self.mine[n].missing = true;
        }
        if current {
            let copy = self.mine[n].copy.clone();
            self.lost.insert(copy);
        }
        if renamed {
            self.seen.insert("known Sent item under another ID");
        }
        let now = self.listed(&id);
        let mut remind = None;
        match state.as_deref() {
            Some(_) if same => {
                assert_eq!(now, None, "it has been sent");
                remind = self.remind[&self.sent[i].text];
                // It must not go out from here any more, unless that is under way.
                let text = self.sent[i].text.clone();
                let mut open = self.sends.iter().filter(|f| f.answer.is_none());
                let open = open.any(|f| f.job.draft.body == text);
                self.asked.insert(text, u32::from(open));
                self.seen.insert("sent by the other client");
            }
            Some("queued") if first => {
                assert_ne!(now.as_deref(), Some("queued"), "nobody was told");
                self.seen
                    .insert("sent by the other client with another text");
            }
            _ => assert_eq!(now, state),
        }
        let t = self.sent[i].theirs.as_mut().unwrap();
        t.noticed = true;
        if same && !t.same {
            (t.same, t.remind) = (true, remind);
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
    fn accept(&mut self, job: &Delivery) {
        let (mid, d) = (&job.internet_id, &job.draft);
        self.note(format!("{} {:?} goes out", d.id, d.body));
        // Nobody can find a copy that was renamed before its creation was ever confirmed.
        let blind = job.copy.as_ref().is_some_and(|c| c.remote.is_none());
        let unknown = self.sent.iter().filter(|s| s.draft == d.id);
        let mut unknown = unknown.filter_map(|s| s.theirs.as_ref());
        assert!(
            !unknown.any(|t| t.secret && !(blind && t.renamed)),
            "{} was sent by the other client, and nobody was told",
            d.id
        );
        let asked = self.asked.entry(d.body.clone()).or_default();
        assert!(*asked > 0, "{:?} went out twice or unasked", d.body);
        *asked -= 1;
        self.sent.push(Sent {
            draft: d.id.clone(),
            mid: mid.clone(),
            text: d.body.clone(),
            tid: d.thread_id.clone().unwrap_or_else(|| format!("new {mid}")),
            at: self.now + self.skew,
            answered: false,
            theirs: None,
        });
    }
    /// A new copy exists from now on.
    fn arrive(&mut self, copy: RemoteCopy) -> String {
        self.serial += 1;
        let key = self.serial;
        self.note(format!("copy {key} of {} is there", copy.draft));
        self.arrived.insert(copy.mid.clone());
        self.copies.insert(key, copy);
        self.list(key);
        self.reference(key, 1)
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
        if job.check {
            // This only reads, so a lost answer does no harm.
            return match fate {
                Fate::Busy => Answer::Retry,
                Fate::Refused => Answer::Rejected,
                Fate::Lost | Fate::AnswerLost => Answer::Unknown,
                Fate::Fine => {
                    let (key, _) = version(job.remote.as_ref().unwrap());
                    match self.copies.get(&key) {
                        None => Answer::Missing,
                        Some(c) if job.wrote_draft(&c.content) => {
                            Answer::Saved(self.reference(key, c.version))
                        }
                        Some(_) => {
                            self.seen.insert("edit found by a look");
                            Answer::Conflict
                        }
                    }
                }
            };
        }
        let found = if let Some(reference) = &job.remote {
            let (key, version) = version(reference);
            match self.copies.get(&key) {
                None if job.discard => return Answer::Removed,
                None => return Answer::Missing,
                Some(c) if c.version != version => {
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
                let version = copy.version;
                self.list(key);
                Answer::Saved(self.reference(key, version))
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
            .or_insert((job.internet_id.clone(), 0));
        assert_eq!(known.0, job.internet_id);
        known.1 += 1;
        let same = self
            .mids
            .values()
            .filter(|known| known.0 == job.internet_id);
        assert_eq!(same.count(), 1);
        assert!(
            !self.owners.contains_key(&job.internet_id),
            "that is a copy"
        );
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
            // A request about a copy that is known to be gone cannot do anything any more.
            let open = other.draft.id == d.id && !self.lost.contains(&other.internet_id);
            let same = open || &other.internet_id == mid;
            same && f.valid && f.until >= self.now
        });
        assert!(!busy, "claimed twice");
        if job.check {
            let mine = &self.mine[self.index(&d.id)];
            assert_eq!((&mine.draft, &mine.copy), (d, mid));
            assert!(mine.place != Place::Gone && !mine.missing && job.remote.is_some());
            assert!(!job.discard && !job.reconcile);
            self.seen.insert("copy looked at");
        } else if job.discard {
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
            "claim draft {} {:?} remote {:?} check {} discard {} reconcile {} conclusive {}",
            d.id, d.body, job.remote, job.check, job.discard, job.reconcile, job.conclusive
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
        if !matches!(fate, Fate::Lost | Fate::Busy)
            && let Some(outcome) = self.look(&flight.job)
        {
            flight.answer = Some(outcome);
            return;
        }
        if matches!(fate, Fate::Fine | Fate::AnswerLost) {
            self.accept(&flight.job);
        }
        flight.answer = Some(match fate {
            Fate::Fine => SendOutcome::Submitted,
            Fate::AnswerLost | Fate::Lost => SendOutcome::Unknown,
            Fate::Busy => SendOutcome::Retry { at: self.now + 30 },
            Fate::Refused => SendOutcome::Failed,
        });
    }
    /// Right before a message goes out: what has become of the copy of its draft?
    fn look(&mut self, job: &Delivery) -> Option<SendOutcome> {
        let copy = job.copy.as_ref()?;
        let found = match &copy.remote {
            Some(reference) => {
                let (key, version) = version(reference);
                let same = |c: &RemoteCopy| c.version == version || copy.wrote_draft(&c.content);
                self.copies.get(&key).map(same)
            }
            None => {
                let mut all = self.copies.values();
                match all.find(|c| c.mid == copy.internet_id) {
                    Some(c) => Some(copy.wrote_draft(&c.content)),
                    // No trace of it is no reason to wait.
                    None => (!self.sent.iter().any(|s| s.mid == copy.internet_id)).then_some(true),
                }
            }
        };
        let owner = &self.mine[self.index(&job.draft.id)];
        let outcome = match found {
            Some(true) => return None,
            Some(false) => {
                assert!(owner.disputed, "a false conflict");
                self.seen.insert("edit found before sending");
                SendOutcome::Conflict
            }
            None => {
                assert!(owner.deleted, "it is not missing");
                self.seen.insert("loss found before sending");
                SendOutcome::Missing
            }
        };
        self.note(format!("{} is held: {outcome:?}", job.draft.id));
        Some(outcome)
    }
    fn report_send(&mut self, job: &Delivery, outcome: SendOutcome) -> Result<()> {
        let conflicts = self.mail.conflicts().unwrap();
        let result = self.mail.settle(job, outcome);
        let stopped = matches!(outcome, SendOutcome::Missing | SendOutcome::Conflict);
        let settled = self.listed(&job.draft.id).is_none();
        if stopped && result.is_ok() && !settled {
            // It never left, so its Message-ID is free unless there was another attempt.
            let known = self.mids.get_mut(&job.draft.body).unwrap();
            known.1 -= 1;
            if known.1 == 0 {
                self.mids.remove(&job.draft.body);
            }
            let i = self.index(&job.draft.id);
            if outcome == SendOutcome::Missing {
                self.mine[i].missing |= !conflicts.contains(&job.draft.id);
                let copy = self.mine[i].copy.clone();
                self.lost.insert(copy);
            }
        }
        result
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
        if result.is_ok() && !job.discard {
            let i = self.index(&job.delivery.draft.id);
            match outcome {
                DraftOutcome::Missing => {
                    // A conflict needs a decision anyway.
                    let conflicts = self.mail.conflicts().unwrap();
                    self.mine[i].missing = !conflicts.contains(&self.mine[i].draft.id);
                    self.lost.insert(job.delivery.internet_id.clone());
                }
                // That was before it went missing, if it did.
                DraftOutcome::Saved(reference) => {
                    self.mine[i].item = Some(version(reference).0);
                }
                _ => {}
            }
        }
        result
    }
    /// A report is refused only if the claim ran out, the app was restarted, or the other client's
    /// message has settled the matter.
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
        let settled = self.listed(&flight.job.draft.id).is_none();
        let result = self.report_send(&flight.job, outcome);
        self.note(format!(
            "report {} {outcome:?}: {result:?}",
            flight.job.draft.id
        ));
        if outcome == SendOutcome::Submitted && result.is_ok() {
            self.seen.insert("sent and settled");
        }
        self.accepted(result, flight.valid && !settled, flight.until);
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
            let first = job.remote.is_none() && !job.reconcile;
            if first && !self.calm && self.dice.roll(3) == 0 {
                // What gets lost here is the hardest to clean up.
                fate = Fate::Lost;
            }
            self.handle_sync(&mut flight, fate);
            self.syncs.push(flight);
            return;
        };
        let item = &flight.job.delivery;
        let mine = &self.mine[self.index(&self.owners[&item.internet_id])];
        let replaced = !flight.job.discard && mine.copy != item.internet_id;
        let result = self.report(&flight.job, &answer);
        self.note(format!("report copy of {}: {result:?}", item.draft.id));
        if replaced {
            // The draft has another copy, so nobody wants to know.
            assert_eq!(result, Err(Error::Conflict));
        } else {
            self.accepted(result, flight.valid, flight.until);
        }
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
            loop {
                self.start_send();
                let Some(mut flight) = self.sends.pop() else {
                    break;
                };
                self.handle_send(&mut flight, Fate::Fine);
                let outcome = flight.answer.unwrap();
                self.report_send(&flight.job, outcome).unwrap();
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
        for (what, rest) in [
            ("graves", "conflict=3"),
            ("open questions", "synced<-1 AND conflict=0"),
        ] {
            let rest = format!("SELECT count(*) FROM drafts WHERE {rest}");
            let rest: i64 = self.mail.db.query_row(&rest, [], |r| r.get(0)).unwrap();
            assert_eq!(rest, 0, "{what}");
        }
    }
    fn check_sent(&self, m: &Mine) {
        // What the other client did counts as far as we can know about it.
        let noticed = |s: &Sent| s.theirs.as_ref().is_none_or(|t| t.noticed);
        let sent = || {
            let all = self.sent.iter().filter(move |s| s.draft == m.draft.id);
            all.filter(move |s| noticed(s))
        };
        // A renamed copy is listed by the ID that we gave it. Only Graph still tells which one it was.
        let given = |s: &Sent| match &s.theirs {
            Some(t) if t.renamed => {
                let (item, _) = self.names(t.key, 0);
                let mut versions = self.listed.iter();
                versions.find(|c| c.id == item).unwrap().internet_id.clone()
            }
            _ => s.mid.clone(),
        };
        let earlier = self.mail.earlier_sends().unwrap();
        let earlier = earlier
            .into_iter()
            .filter(|e| e.draft_id == m.draft.id)
            .map(|e| (e.internet_id, e.unchanged))
            .collect::<BTreeSet<_>>();
        let expected = sent()
            .filter(|_| m.place != Place::Gone)
            .map(|s| (given(s), s.text == m.draft.body))
            .collect::<BTreeSet<_>>();
        assert_eq!(earlier, expected, "{}", m.draft.id);

        // A reminder follows what was sent from here, or what it would have been.
        let counts = |s: &&Sent| s.theirs.as_ref().is_none_or(|t| t.same);
        let sent = || sent().filter(counts);
        let reminders = self.mail.reminders().unwrap();
        let reminder = reminders.iter().find(|r| r.draft_id == m.draft.id);
        // Texts are numbered.
        let newest = sent().max_by_key(|s| s.text[5..].parse::<u32>().unwrap());
        let due = newest.and_then(|s| match &s.theirs {
            Some(t) => t.remind,
            None => self.remind[&s.text],
        });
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
    let next = AtomicU64::new(first);
    let play = || {
        let mut seen = vec![];
        loop {
            let seed = next.fetch_add(1, Ordering::Relaxed);
            if seed > last {
                return seen;
            }
            let mut world = World::new(seed);
            for _ in 0..300 {
                world.step();
            }
            world.settle_down();
            if world.sent.iter().any(|s| s.answered) {
                world.seen.insert("answered");
            }
            seen.extend(std::mem::take(&mut world.seen));
        }
    };
    // In how many histories each situation occurred.
    let mut seen = BTreeMap::new();
    std::thread::scope(|scope| {
        for player in [(); 4].map(|()| scope.spawn(play)) {
            for what in player.join().unwrap() {
                *seen.entry(what).or_insert(0) += 1;
            }
        }
    });
    eprintln!("{seen:#?}");
    if asked.is_none() {
        let seen = seen.into_keys().collect::<BTreeSet<_>>();
        assert_eq!(seen, BTreeSet::from(COVERED));
    }
}
