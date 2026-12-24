//! Edits that race with provider calls, refreshes, restarts and undo. Synthetic mail only.
use spoke_model::{Account, Message, Mutation, Page};
use spoke_store::{Error, Mailbox, Pending, Store, View};
use std::{collections::BTreeMap, path::Path, sync::Arc};

const KEY: [u8; 32] = [42; 32];

fn setup(path: &Path) -> Store {
    let mut store = Store::open(path, &KEY).unwrap();
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
    for mut account in accounts {
        // Sample accounts skip the provider queue.
        account.sample = false;
        store.register(account).unwrap();
    }
    store
}

fn fixture(id: &str) -> Message {
    serde_json::from_str::<Vec<Message>>(include_str!("../../../fixtures/messages.json"))
        .unwrap()
        .into_iter()
        .find(|m| m.id == id)
        .unwrap()
}

fn page(messages: Vec<Message>) -> Page {
    Page {
        messages,
        ..Page::default()
    }
}

fn gone(id: &str) -> Page {
    Page {
        removed: vec![id.into()],
        ..Page::default()
    }
}

fn to(folder: &str) -> Mutation {
    Mutation::Move {
        folder: folder.into(),
    }
}

fn filed(id: &str, folder: &str) -> Page {
    page(vec![Message {
        folder: folder.into(),
        ..fixture(id)
    }])
}

/// A work mailbox holding one inbox message, `w1` in the thread `launch`.
fn one(dir: &tempfile::TempDir) -> Store {
    let mut store = setup(dir.path());
    mailbox(&mut store)
        .apply(&page(vec![fixture("w1")]), None)
        .unwrap();
    store
}

fn mailbox(store: &mut Store) -> &mut Mailbox {
    store.mailbox_mut("work").unwrap()
}

fn restart(dir: &tempfile::TempDir, store: Store) -> Store {
    drop(store);
    Store::open(dir.path(), &KEY).unwrap()
}

fn edit(work: &mut Mailbox, op: Mutation, receipt: &str) {
    assert_eq!(work.mutate(&["launch".into()], &op, receipt).unwrap(), 1);
}

fn take(work: &mut Mailbox) -> Pending {
    work.take_pending().unwrap().unwrap()
}

fn accept(work: &mut Mailbox, action: Mutation) {
    let job = take(work);
    assert_eq!(job.action, action);
    work.complete_pending(job.seq, true, false).unwrap();
}

fn refuse(work: &Mailbox, job: &Pending) {
    work.complete_pending(job.seq, false, false).unwrap();
}

fn lose(work: &Mailbox, job: &Pending) {
    work.complete_pending(job.seq, false, true).unwrap();
}

fn folder(work: &Mailbox) -> String {
    work.message("w1").unwrap().folder
}

fn idle(work: &mut Mailbox) {
    assert_eq!(work.pending_counts().unwrap(), (0, 0));
    assert!(work.take_pending().unwrap().is_none());
}

fn inbox(work: &Mailbox) -> usize {
    work.list(View::Inbox, "", 100, 10, Arc::default())
        .unwrap()
        .len()
}

#[test]
fn undo_during_a_refused_call_leaves_nothing_to_send_or_retry() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = mailbox(&mut store);
    work.apply(&page(vec![fixture("q1"), fixture("q2")]), None)
        .unwrap();
    assert_eq!(
        work.mutate(&["quote".into()], &Mutation::Archive, "r")
            .unwrap(),
        2
    );
    let job = take(work);
    assert_eq!(work.undo("r").unwrap(), ["quote"]);
    assert_eq!(work.pending_counts().unwrap(), (1, 0));
    refuse(work, &job);
    // A repeated answer changes nothing either.
    refuse(work, &job);
    lose(work, &job);
    idle(work);
    work.retry_failed().unwrap();
    idle(work);
    work.apply(&page(vec![fixture(&job.uid)]), None).unwrap();
    assert!(
        work.thread("quote")
            .unwrap()
            .iter()
            .all(|m| m.folder == "inbox")
    );
}

#[test]
fn compensation_waits_for_the_call_it_reverses_and_survives_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Trash, "r");
    let job = take(work);
    work.undo("r").unwrap();
    // The trash call is still out. Overtaking it would leave the message in trash.
    assert!(work.take_pending().unwrap().is_none());
    edit(work, Mutation::Archive, "later");
    work.complete_pending(job.seq, true, false).unwrap();
    let mut store = restart(&dir, store);
    let work = mailbox(&mut store);
    // The provider still shows the trashed copy until the reversal arrives.
    work.apply(&filed("w1", "trash"), None).unwrap();
    assert_eq!(folder(work), "archive");
    accept(work, to("inbox"));
    accept(work, Mutation::Archive);
    idle(work);
    assert_eq!(folder(work), "archive");
}

#[test]
fn restart_during_an_undone_call_sends_only_the_reversal() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    edit(mailbox(&mut store), Mutation::Archive, "r");
    let job = take(mailbox(&mut store));
    mailbox(&mut store).undo("r").unwrap();
    let mut store = restart(&dir, store);
    let work = mailbox(&mut store);
    assert_eq!(work.pending_counts().unwrap(), (1, 0));
    // The answer belongs to the previous run.
    refuse(work, &job);
    accept(work, to("inbox"));
    idle(work);
    assert_eq!(folder(work), "inbox");
}

#[test]
fn undo_reverses_a_change_whose_answer_was_lost() {
    for restarted in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = one(&dir);
        edit(mailbox(&mut store), Mutation::Archive, "r");
        let job = take(mailbox(&mut store));
        if restarted {
            store = restart(&dir, store);
        } else {
            lose(mailbox(&mut store), &job);
        }
        let work = mailbox(&mut store);
        // The call did get through, and a search result reveals it before the retry.
        work.apply(&filed("w1", "archive"), None).unwrap();
        assert_eq!(work.undo("r").unwrap(), ["launch"]);
        assert_eq!(folder(work), "inbox");
        accept(work, to("inbox"));
        idle(work);
    }
}

#[test]
fn refusal_after_a_lost_answer_does_not_prove_the_edit_never_landed() {
    for undone_in_flight in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut store = one(&dir);
        let work = mailbox(&mut store);
        edit(work, Mutation::Archive, "r");
        let job = take(work);
        lose(work, &job);
        let again = take(work);
        assert_eq!(again, job);
        if undone_in_flight {
            assert_eq!(work.undo("r").unwrap(), ["launch"]);
            refuse(work, &again);
        } else {
            refuse(work, &again);
            // The first attempt did get through.
            work.apply(&filed("w1", "archive"), None).unwrap();
            assert_eq!(work.undo("r").unwrap(), ["launch"]);
        }
        assert_eq!(folder(work), "inbox");
        accept(work, to("inbox"));
        idle(work);
    }
}

#[test]
fn undo_of_an_unsent_change_needs_no_provider_call() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    edit(mailbox(&mut store), Mutation::Trash, "r");
    let mut store = restart(&dir, store);
    let work = mailbox(&mut store);
    // Another device filed the message while the edit was waiting.
    work.apply(&filed("w1", "Receipts"), None).unwrap();
    assert_eq!(folder(work), "trash");
    assert_eq!(work.undo("r").unwrap(), ["launch"]);
    assert_eq!(folder(work), "Receipts");
    idle(work);
}

#[test]
fn refused_change_returns_to_the_provider_version_until_retried() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Trash, "r");
    let job = take(work);
    refuse(work, &job);
    assert_eq!(work.pending_counts().unwrap(), (0, 1));
    assert_eq!((folder(work).as_str(), inbox(work)), ("inbox", 1));
    // A refresh shows the provider's state, not the refused edit.
    work.apply(&page(vec![fixture("w1")]), None).unwrap();
    assert_eq!(folder(work), "inbox");
    work.retry_failed().unwrap();
    assert_eq!(work.pending_counts().unwrap(), (1, 0));
    assert_eq!((folder(work).as_str(), inbox(work)), ("trash", 0));
    accept(work, Mutation::Trash);
    assert_eq!(folder(work), "trash");
    idle(work);
}

#[test]
fn retry_leaves_other_edits_undoable_and_needs_no_reversal_itself() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Star { value: true }, "star");
    edit(work, Mutation::Archive, "archive");
    let job = take(work);
    refuse(work, &job);
    work.retry_failed().unwrap();
    let shown = work.message("w1").unwrap();
    assert_eq!((shown.folder.as_str(), shown.starred), ("archive", true));
    assert_eq!(work.undo("archive").unwrap(), ["launch"]);
    assert_eq!(work.undo("star").unwrap(), ["launch"]);
    assert_eq!(work.message("w1").unwrap(), fixture("w1"));
    idle(work);
}

#[test]
fn undo_of_a_partly_refused_edit_reverses_what_got_through() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = mailbox(&mut store);
    work.apply(&page(vec![fixture("w1"), fixture("w2")]), None)
        .unwrap();
    let tids = ["launch", "visit"].map(String::from);
    assert_eq!(work.mutate(&tids, &Mutation::Archive, "bulk").unwrap(), 2);
    accept(work, Mutation::Archive);
    let job = take(work);
    refuse(work, &job);
    assert_eq!((inbox(work), job.thread_id.as_str()), (1, "visit"));
    assert_eq!(work.undo("bulk").unwrap(), tids);
    assert_eq!(inbox(work), 2);
    let back = take(work);
    assert_eq!((back.uid.as_str(), back.action), ("w1", to("inbox")));
    work.complete_pending(back.seq, true, false).unwrap();
    idle(work);
}

#[test]
fn refusal_keeps_a_provider_change_that_arrived_during_the_call() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Trash, "r");
    let job = take(work);
    // Delta pages deliver this once, so the edit has to remember it.
    work.apply(&filed("w1", "Receipts"), None).unwrap();
    assert_eq!(folder(work), "trash");
    refuse(work, &job);
    assert_eq!(folder(work), "Receipts");
    // Undo clears the failure without another call.
    assert_eq!(work.undo("r").unwrap(), ["launch"]);
    assert_eq!(folder(work), "Receipts");
    idle(work);
}

#[test]
fn newer_edit_outlives_the_refusal_of_an_older_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Star { value: true }, "star");
    edit(work, Mutation::Archive, "old");
    accept(work, Mutation::Star { value: true });
    let job = take(work);
    edit(work, to("Receipts"), "new");
    refuse(work, &job);
    assert_eq!(folder(work), "Receipts");
    assert_eq!(work.pending_counts().unwrap(), (1, 0));
    assert!(work.undo("old").unwrap().is_empty());
    assert_eq!(work.undo("new").unwrap(), ["launch"]);
    // Not back to the archive, which the provider never accepted.
    assert_eq!(folder(work), "inbox");
    assert!(work.message("w1").unwrap().starred);
    idle(work);
}

#[test]
fn retry_never_replays_a_refusal_over_a_newer_decision() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    // Refused, then replaced by an edit to the same property.
    edit(work, Mutation::Star { value: true }, "star");
    edit(work, Mutation::Archive, "archive");
    let star = take(work);
    refuse(work, &star);
    let archive = take(work);
    refuse(work, &archive);
    assert_eq!(work.pending_counts().unwrap(), (0, 2));
    edit(work, Mutation::Trash, "trash");
    accept(work, Mutation::Trash);
    // Replaced by a decision that already matches what is shown.
    assert_eq!(
        work.mutate(&["launch".into()], &Mutation::Star { value: false }, "no")
            .unwrap(),
        0
    );
    idle(work);
    work.retry_failed().unwrap();
    idle(work);
    work.apply(&filed("w1", "trash"), None).unwrap();
    assert_eq!(folder(work), "trash");
    // Undo is a decision too.
    edit(work, to("Receipts"), "file");
    let file = take(work);
    refuse(work, &file);
    assert_eq!(work.undo("trash").unwrap(), ["launch"]);
    work.retry_failed().unwrap();
    accept(work, to("inbox"));
    idle(work);
}

#[test]
fn refused_undo_shows_the_real_state_and_can_be_retried_or_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, to("Receipts"), "first");
    accept(work, to("Receipts"));
    edit(work, Mutation::Trash, "second");
    let job = take(work);
    work.undo("second").unwrap();
    work.complete_pending(job.seq, true, false).unwrap();
    let back = take(work);
    assert_eq!(back.action, to("Receipts"));
    refuse(work, &back);
    // Trash was accepted before undo, and undo was not.
    assert_eq!(folder(work), "trash");
    assert_eq!(work.pending_counts().unwrap(), (0, 1));
    work.retry_failed().unwrap();
    assert_eq!(folder(work), "Receipts");
    let back = take(work);
    refuse(work, &back);
    // Undoing further back replaces the refused reversal.
    assert_eq!(work.undo("first").unwrap(), ["launch"]);
    assert_eq!(folder(work), "inbox");
    let back = take(work);
    refuse(work, &back);
    assert_eq!(folder(work), "trash");
    work.retry_failed().unwrap();
    accept(work, to("inbox"));
    assert_eq!(folder(work), "inbox");
    idle(work);
}

#[test]
fn bulk_undo_restores_what_is_left_and_skips_newer_provider_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let work = mailbox(&mut store);
    let ids = ["q1", "q2", "w1", "w2", "w3"];
    work.apply(&page(ids.map(fixture).into()), None).unwrap();
    let tids = ["quote", "launch", "visit", "layouts"].map(String::from);
    assert_eq!(work.mutate(&tids, &Mutation::Archive, "bulk").unwrap(), 5);
    for _ in ids {
        accept(work, Mutation::Archive);
    }
    // One deleted elsewhere, one filed elsewhere, one refreshed from a stale copy.
    work.apply(&gone("q2"), None).unwrap();
    work.apply(&filed("w1", "Receipts"), None).unwrap();
    work.apply(&page(vec![fixture("w2")]), None).unwrap();
    assert_eq!(work.undo("bulk").unwrap(), ["quote", "visit", "layouts"]);
    let shown = |id: &str| work.message(id).unwrap().folder;
    assert_eq!(["q1", "w2", "w3"].map(shown), ["inbox"; 3]);
    assert_eq!(folder(work), "Receipts");
    let mut sent = vec![];
    while let Some(job) = work.take_pending().unwrap() {
        assert_eq!(job.action, to("inbox"));
        work.complete_pending(job.seq, true, false).unwrap();
        sent.push(job.uid);
    }
    sent.sort();
    // The stale copy must not hide that w2 is still archived at the provider.
    assert_eq!(sent, ["q1", "w2", "w3"]);
    assert!(work.undo("bulk").unwrap().is_empty());
}

#[test]
fn undo_recognizes_a_gmail_label_or_sent_copy_as_its_own_move() {
    let cases = [
        (to("Label_9"), "archive", Some("Label_9")),
        (Mutation::Archive, "sent", None),
    ];
    for (op, reported, label) in cases {
        let dir = tempfile::tempdir().unwrap();
        let mut store = one(&dir);
        let work = mailbox(&mut store);
        edit(work, op.clone(), "r");
        accept(work, op);
        let mut copy = fixture("w1");
        copy.folder = reported.into();
        copy.labels.extend(label.map(String::from));
        work.apply(&page(vec![copy]), None).unwrap();
        assert_eq!(work.undo("r").unwrap(), ["launch"]);
        assert_eq!(folder(work), "inbox");
        accept(work, to("inbox"));
        idle(work);
    }
}

#[test]
fn undo_follows_a_message_into_its_new_thread() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Archive, "old");
    accept(work, Mutation::Archive);
    let mut moved = fixture("w1");
    moved.thread_id = "merged".into();
    moved.folder = "archive".into();
    work.apply(&page(vec![moved]), None).unwrap();
    assert_eq!(
        work.mutate(&["merged".into()], &Mutation::Trash, "new")
            .unwrap(),
        1
    );
    // The later edit is on another thread ID but the same message.
    assert_eq!(work.check_undo("old"), Err(Error::Conflict));
    assert_eq!(work.undo("old"), Err(Error::Conflict));
    assert_eq!(work.undo("new").unwrap(), ["merged"]);
    assert_eq!(work.undo("old").unwrap(), ["merged"]);
    assert_eq!(inbox(work), 1);
}

#[test]
fn archive_is_not_sent_once_the_message_left_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    edit(work, Mutation::Archive, "r");
    // Graph would move it out of the folder chosen on the other device.
    work.apply(&filed("w1", "Receipts"), None).unwrap();
    assert_eq!(folder(work), "Receipts");
    assert!(work.take_pending().unwrap().is_none());
    idle(work);
    assert!(work.undo("r").unwrap().is_empty());
}

#[test]
fn edits_without_effect_leave_no_receipt_and_invalid_ones_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    let launch = ["launch".to_owned()];
    let label = |label: &str| Mutation::Label {
        label: label.into(),
        value: true,
    };
    for op in [to(" "), to(&"x".repeat(1025)), label(""), label("\t")] {
        assert_eq!(work.mutate(&launch, &op, "r"), Err(Error::Invalid));
        assert_eq!(work.mutate(&[], &op, "r"), Err(Error::Invalid));
    }
    // An empty receipt marks reversals, which no one may undo.
    let archive = Mutation::Archive;
    assert_eq!(work.mutate(&launch, &archive, ""), Err(Error::Invalid));
    assert_eq!(work.snooze(&launch, 500, ""), Err(Error::Invalid));
    assert_eq!(work.undo(""), Err(Error::Invalid));
    assert_eq!(work.mutate(&[], &archive, "r").unwrap(), 0);
    for op in [to("inbox"), Mutation::Read { value: false }] {
        assert_eq!(work.mutate(&launch, &op, "r").unwrap(), 0);
    }
    assert_eq!(work.snooze(&launch, 0, "r").unwrap(), 0);
    assert!(work.check_undo("r").unwrap().is_empty());
    assert!(work.undo("r").unwrap().is_empty());

    // Repeating a label neither duplicates nor reorders it, here or over a refresh.
    let mut labelled = fixture("w1");
    labelled.labels = vec!["Travel".into(), "Later".into()];
    let labels = labelled.labels.clone();
    edit(work, label("Travel"), "travel");
    work.apply(&page(vec![labelled]), None).unwrap();
    assert_eq!(work.message("w1").unwrap().labels, labels);
    assert_eq!(work.mutate(&launch, &label("Travel"), "again").unwrap(), 0);
    accept(work, label("Travel"));
    idle(work);
}

#[test]
fn snooze_undo_restores_only_the_time_it_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = one(&dir);
    let work = mailbox(&mut store);
    let launch = ["launch".to_owned()];
    assert_eq!(work.snooze(&launch, 500, "a").unwrap(), 1);
    assert_eq!(work.snooze(&launch, 900, "b").unwrap(), 1);
    let missing = ["launch".to_owned(), "missing".to_owned()];
    assert_eq!(work.snooze(&missing, 950, "c"), Err(Error::Unavailable));
    assert_eq!(work.undo("a"), Err(Error::Conflict));
    let snoozed = |work: &Mailbox, now| {
        work.list(View::Snoozed, "", now, 5, Arc::default())
            .unwrap()
            .len()
    };
    assert_eq!(snoozed(work, 899), 1);
    assert_eq!(work.undo("b").unwrap(), ["launch"]);
    assert_eq!((snoozed(work, 499), snoozed(work, 500)), (1, 0));
    // The conversation went away and came back awake. The old time no longer applies.
    assert_eq!(work.snooze(&launch, 900, "d").unwrap(), 1);
    work.apply(&gone("w1"), None).unwrap();
    work.apply(&page(vec![fixture("w1")]), None).unwrap();
    assert!(work.undo("d").unwrap().is_empty());
    assert_eq!(snoozed(work, 100), 0);
    assert_eq!(inbox(work), 1);
}

#[test]
fn provider_deletion_ends_every_change_to_the_message() {
    // Waiting, in flight, refused, and in flight with its reversal queued.
    for stage in 0..4 {
        let dir = tempfile::tempdir().unwrap();
        let mut store = setup(dir.path());
        let work = mailbox(&mut store);
        work.apply(&page(vec![fixture("q1"), fixture("q2")]), None)
            .unwrap();
        let quote = ["quote".to_owned()];
        // Only q2 is unread.
        let read = Mutation::Read { value: true };
        assert_eq!(work.mutate(&quote, &read, "read").unwrap(), 1);
        let job = (stage > 0).then(|| take(work));
        match stage {
            2 => refuse(work, job.as_ref().unwrap()),
            3 => assert_eq!(work.undo("read").unwrap(), ["quote"]),
            _ => {}
        }
        work.apply(&gone("q2"), Some(("sync", "2"))).unwrap();
        assert_eq!(work.message("q2"), Err(Error::Unavailable));
        assert_eq!(work.thread("quote").unwrap(), [fixture("q1")]);
        assert!(
            work.list(View::All, "correction", 100, 5, Arc::default())
                .unwrap()
                .is_empty()
        );
        if let Some(job) = job {
            refuse(work, &job);
        }
        assert!(work.undo("read").unwrap().is_empty());
        work.retry_failed().unwrap();
        idle(work);
    }
}

struct Random(u64);
impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }
}

/// What a provider does with an operation.
fn perform(m: &mut Message, op: &Mutation) {
    match op {
        Mutation::Archive if m.folder != "inbox" => {}
        Mutation::Archive => m.folder = "archive".into(),
        Mutation::Trash => m.folder = "trash".into(),
        Mutation::Move { folder } => m.folder = folder.clone(),
        Mutation::Star { value } => m.starred = *value,
        Mutation::Read { value } => m.unread = !value,
        Mutation::Label { label, value } => {
            m.labels.retain(|l| l != label);
            if *value {
                m.labels.push(label.clone());
            }
        }
    }
}

fn random_edit(random: &mut Random) -> Mutation {
    let value = random.below(2) == 0;
    match random.below(7) {
        0 => Mutation::Trash,
        1 => to(["inbox", "Receipts"][random.below(2)]),
        2 => to("archive"),
        3 => Mutation::Archive,
        4 => Mutation::Star { value },
        5 => Mutation::Read { value },
        _ => Mutation::Label {
            label: ["Travel", "Later"][random.below(2)].into(),
            value,
        },
    }
}

fn assert_shows<'a>(work: &Mailbox, expected: impl IntoIterator<Item = &'a Message>, at: &str) {
    for m in expected {
        let mut m = m.clone();
        let mut shown = work.message(&m.id).unwrap();
        for m in [&mut m, &mut shown] {
            m.labels.sort();
            m.attachments.clear();
        }
        assert_eq!(shown, m, "{at}");
    }
}

/// Plays random edits, undo, lost answers, restarts and refreshes against a model provider.
/// `hostile` adds refusals, retries and edits from another device.
fn race(seed: u64, hostile: bool) {
    let mut random = Random(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed));
    let dir = tempfile::tempdir().unwrap();
    let mut store = setup(dir.path());
    let original = ["q1", "q2"].map(fixture);
    let mut provider = BTreeMap::from(original.clone().map(|m| (m.id.clone(), m)));
    let refresh = |provider: &BTreeMap<String, Message>| page(provider.values().cloned().collect());
    mailbox(&mut store)
        .apply(&refresh(&provider), None)
        .unwrap();
    let mut edits: Vec<(String, Mutation)> = vec![];
    let mut calls: Vec<Pending> = vec![];
    // A call got through without an answer, and no refresh has shown it yet.
    let mut unseen = false;
    for step in 0..80 {
        let at = format!("seed {seed} step {step}");
        let work = mailbox(&mut store);
        match random.below(14) {
            // Answers outpace edits, so undo meets changes in flight and the queue often empties.
            0 | 1 if work.pending_counts().unwrap().0 < 3 => {
                let op = random_edit(&mut random);
                if work.mutate(&["quote".into()], &op, &at).unwrap() > 0 {
                    edits.push((at.clone(), op));
                }
            }
            2 | 3 if !edits.is_empty() => {
                let last = edits.len() - 1;
                let pick = [last, last, random.below(edits.len())][random.below(3)];
                let undone = work.undo(&edits[pick].0);
                if pick == last && !hostile {
                    assert_eq!(undone.as_deref(), Ok(&["quote".to_owned()][..]), "{at}");
                } else if !hostile {
                    assert_eq!(undone, Err(Error::Conflict), "{at}");
                }
                if undone.is_ok() {
                    edits.remove(pick);
                }
            }
            4..=6 => calls.extend(work.take_pending().unwrap()),
            7..=11 if !calls.is_empty() => {
                let call = calls.remove(random.below(calls.len()));
                let copy = provider.get_mut(&call.uid).unwrap();
                let mut changed = copy.clone();
                perform(&mut changed, &call.action);
                match random.below(6) {
                    // Providers accept what is already in place.
                    0 if hostile && changed != *copy => refuse(work, &call),
                    1 => lose(work, &call),
                    2 => {
                        *copy = changed;
                        unseen = true;
                        lose(work, &call);
                    }
                    _ => {
                        *copy = changed;
                        work.complete_pending(call.seq, true, false).unwrap();
                    }
                }
            }
            12 if random.below(3) == 0 => {
                // Some of the interrupted calls got through.
                for call in calls.drain(..) {
                    if random.below(2) == 0 {
                        perform(provider.get_mut(&call.uid).unwrap(), &call.action);
                        unseen = true;
                    }
                }
                store = restart(&dir, store);
            }
            12 if hostile => work.retry_failed().unwrap(),
            _ => {
                if hostile && random.below(3) == 0 {
                    let folder = ["Elsewhere", "inbox"][random.below(2)];
                    provider.get_mut("q1").unwrap().folder = folder.into();
                }
                work.apply(&refresh(&provider), None).unwrap();
                unseen = false;
            }
        }
        let work = mailbox(&mut store);
        if !hostile {
            let mut expected = original.clone();
            for m in &mut expected {
                edits.iter().for_each(|(_, op)| perform(m, op));
            }
            assert_shows(work, &expected, &at);
        }
        // Whatever was refused or undone, nothing may cover the provider's version now.
        if !unseen && calls.is_empty() && work.pending_counts().unwrap().0 == 0 {
            assert_shows(work, provider.values(), &at);
        }
    }
    // The connection recovers and every remaining call goes through.
    let work = mailbox(&mut store);
    for call in calls {
        lose(work, &call);
    }
    work.retry_failed().unwrap();
    while let Some(call) = work.take_pending().unwrap() {
        perform(provider.get_mut(&call.uid).unwrap(), &call.action);
        work.complete_pending(call.seq, true, false).unwrap();
    }
    idle(work);
    if hostile {
        work.apply(&refresh(&provider), None).unwrap();
    }
    assert_shows(work, provider.values(), &format!("seed {seed} settled"));
}

#[test]
fn random_races_show_exactly_the_edits_that_were_not_undone() {
    (1..=12).for_each(|seed| race(seed, false));
}

#[test]
fn random_refusals_and_remote_edits_never_hide_the_provider_version() {
    (1..=12).for_each(|seed| race(seed, true));
}
