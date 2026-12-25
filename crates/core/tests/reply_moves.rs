//! A move by another IMAP client arrives as a new UID and a deletion.
use spoke_core::model::{Account, Attachment, Draft, Message, Page, Provider};
use spoke_store::{Error, Mailbox, Store};
use tempfile::TempDir;

const ME: &str = "alex@northwind.example";
const ORIGINAL: &str = "imap:SU5CT1g:1:2";
const MOVED: &str = "imap:V29yaw:2:94";
const THREAD: &str = "order@paper.example";

fn apply(mail: &mut Mailbox, messages: Vec<Message>, removed: &[&str]) {
    mail.apply(
        &Page {
            messages,
            removed: removed.iter().map(|id| id.to_string()).collect(),
            ..Page::default()
        },
        None,
    )
    .unwrap();
}

fn start(mail: &Mailbox, uid: &str, id: &str) -> Option<Draft> {
    let draft = Draft {
        account_id: "work".into(),
        id: id.into(),
        thread_id: Some(THREAD.into()),
        ..Draft::default()
    };
    mail.start_reply(&draft, ME, &mail.message(uid).unwrap(), false, true, 100)
        .unwrap()
}

fn saved(internet_id: &str) -> (TempDir, Store, Message, Draft) {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &[72; 32]).unwrap();
    store
        .register(Account {
            id: "work".into(),
            provider: Provider::Imap,
            email: ME.into(),
            name: "Alex".into(),
            aliases: vec![],
            signature: String::new(),
            sample: true,
        })
        .unwrap();
    let mail = store.mailbox_mut("work").unwrap();
    let mut message = Message {
        account_id: "work".into(),
        id: ORIGINAL.into(),
        internet_id: internet_id.into(),
        references: vec![THREAD.into()],
        from: "maya@paper.example".into(),
        to: vec![ME.into()],
        subject: "Paper".into(),
        body: "How many copies?".into(),
        folder: "inbox".into(),
        at: 50,
        attachments: vec![Attachment {
            name: "terms.txt".into(),
            mime: "text/plain".into(),
            data: "YWJj".into(),
        }],
        ..Message::default()
    };
    apply(mail, vec![message.clone()], &[]);
    assert_eq!(start(mail, ORIGINAL, "saved"), None);
    let draft = Draft {
        id: "saved".into(),
        account_id: "work".into(),
        thread_id: Some(THREAD.into()),
        body: "Please print 400.".into(),
        revision: 1,
        ..Draft::default()
    };
    mail.save(&draft, 101).unwrap();
    message.id = MOVED.into();
    message.folder = "Work".into();
    message.starred = true;
    message.revision = "moved".into();
    (dir, store, message, draft)
}

#[test]
fn moved_original_can_be_read_and_resumed_after_restart() {
    let (dir, mut store, moved, draft) = saved("request@paper.example");
    apply(store.mailbox_mut("work").unwrap(), vec![moved], &[ORIGINAL]);
    drop(store);
    let store = Store::open(dir.path(), &[72; 32]).unwrap();
    let mail = store.mailbox("work").unwrap();
    let (source, newer) = mail.reply_source(THREAD, &draft.id).unwrap();
    assert_eq!(source.id, MOVED);
    assert!(source.attachments[0].data.is_empty());
    assert_eq!(newer, 0);
    assert_eq!(start(mail, MOVED, "fresh"), Some(draft));
}

#[test]
fn an_overlapping_copy_is_not_a_newer_message() {
    let (_dir, mut store, moved, draft) = saved("request@paper.example");
    let mail = store.mailbox_mut("work").unwrap();
    let mut next = moved.clone();
    next.id = "imap:V29yaw:2:95".into();
    next.body = "Correction".into();
    apply(mail, vec![moved, next.clone()], &[]);
    assert_eq!(mail.reply_source(THREAD, &draft.id).unwrap().1, 1);
    assert_eq!(start(mail, MOVED, "fresh"), Some(draft.clone()));
    assert_eq!(start(mail, &next.id, "other"), None);
    next.id = ORIGINAL.into();
    apply(mail, vec![next], &[]);
    assert_eq!(mail.reply_source(THREAD, &draft.id).unwrap().0.id, MOVED);
}

#[test]
fn empty_message_id_requires_the_bound_uid() {
    let (_dir, mut store, moved, draft) = saved("");
    let mail = store.mailbox_mut("work").unwrap();
    assert_eq!(start(mail, ORIGINAL, "same"), Some(draft.clone()));
    apply(mail, vec![moved], &[ORIGINAL]);
    assert_eq!(start(mail, MOVED, "fresh"), None);
    assert_eq!(
        mail.reply_source(THREAD, &draft.id),
        Err(Error::Unavailable)
    );
}

#[test]
fn a_reused_message_id_needs_the_same_thread_and_content() {
    let (_dir, mut store, mut moved, draft) = saved("request@paper.example");
    let mail = store.mailbox_mut("work").unwrap();
    let mut elsewhere = moved.clone();
    elsewhere.id = "imap:V29yaw:2:95".into();
    elsewhere.thread_id = "elsewhere".into();
    let mut unsent = moved.clone();
    unsent.id = "imap:V29yaw:2:96".into();
    unsent.folder = "drafts".into();
    moved.attachments[0].name = "other.txt".into();
    apply(mail, vec![elsewhere, unsent, moved], &[ORIGINAL]);
    assert_eq!(start(mail, MOVED, "fresh"), None);
    assert_eq!(mail.reply_source(THREAD, &draft.id), Err(Error::Conflict));
}

#[test]
fn unrelated_reuses_cannot_hide_a_bound_uid_or_trigger_unbounded_body_reads() {
    let (_dir, mut store, moved, draft) = saved("request@paper.example");
    let mail = store.mailbox_mut("work").unwrap();
    let mut messages = vec![moved];
    for number in 1..=12 {
        let mut other = messages[0].clone();
        other.id = format!("imap:V29yaw:2:{}", 100 + number);
        other.at += number;
        messages.push(other);
    }
    apply(mail, messages, &[]);
    let (bound, newer) = mail.reply_source(THREAD, &draft.id).unwrap();
    assert_eq!(bound.id, ORIGINAL);
    assert_eq!(newer, 12);
    apply(mail, vec![], &[ORIGINAL]);
    // The exact copy is now behind too many mismatched candidates.
    assert_eq!(mail.reply_source(THREAD, &draft.id), Err(Error::Conflict));
}
