use spoke_model::{Account, Attachment, Draft, Message, Page};
use spoke_store::{Mailbox, Result, SendOutcome, Store};

const MAYA: &str = "maya+ops@paper.example";
const SELF: &str = "alex@northwind.example";
const ALIAS: &str = "studio@northwind.example";

fn setup() -> Result<(tempfile::TempDir, Store)> {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::open(dir.path(), &[41; 32])?;
    let accounts: Vec<Account> =
        serde_json::from_str(include_str!("../../../fixtures/accounts.json"))?;
    for mut account in accounts {
        account.sample = false;
        store.register(account)?;
    }
    Ok((dir, store))
}

fn mail(id: &str, at: i64, from: &str) -> Message {
    Message {
        account_id: "work".into(),
        thread_id: id.into(),
        id: id.into(),
        internet_id: format!("{id}@paper.example"),
        from: from.into(),
        folder: "inbox".into(),
        subject: format!("Subject {id}"),
        at,
        ..Default::default()
    }
}

fn sent(id: &str, at: i64, to: &[&str]) -> Message {
    Message {
        folder: "sent".into(),
        to: to.iter().map(|s| (*s).to_owned()).collect(),
        ..mail(id, at, SELF)
    }
}

fn apply(m: &mut Mailbox, messages: Vec<Message>) -> Result<()> {
    m.apply(
        &Page {
            messages,
            ..Default::default()
        },
        None,
    )?;
    Ok(())
}

#[test]
fn latest_received_wins_across_replies_and_aliases_without_marking_read() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let mut incoming = mail("selected", 30, "MAYA+Ops@Paper.Example");
    incoming.unread = true;
    incoming.sender_name = " Maya Patel ".into();
    incoming.reply_to = "other@paper.example".into();
    let mut messages = vec![
        mail("earlier", 20, "other@paper.example"),
        sent("reply", 40, &["other@paper.example"]),
        mail("alias", 50, "Me <STUDIO@northwind.example>"),
        mail("primary", 60, SELF),
        mail("bad", 70, "broken <not-an-address>"),
        incoming,
    ];
    for message in &mut messages {
        message.thread_id = "selected".into();
    }
    apply(store.mailbox_mut("work")?, messages)?;
    let mut unrelated = mail("unrelated", 100, MAYA);
    unrelated.account_id = "personal".into();
    apply(store.mailbox_mut("personal")?, vec![unrelated])?;

    let readers = store.inbox_readers()?;
    let reader = readers.threads()?;
    let context = reader.contact_context("work", "selected")?.unwrap();
    assert_eq!(context.name, "Maya Patel");
    assert_eq!(context.email, MAYA);
    assert!(context.recent.is_empty());
    assert!(reader.contact_context("personal", "selected")?.is_none());
    assert!(
        reader
            .thread("work", "selected")?
            .iter()
            .any(|m| m.message.unread)
    );
    Ok(())
}

#[test]
fn sent_only_uses_first_visible_external_recipient_and_rejects_unknown_fields() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    let mut outgoing = sent(
        "sent",
        100,
        &[
            SELF,
            ALIAS,
            "broken",
            r#""Patel, Maya" <Maya+Ops@paper.example>"#,
            "next@example.com",
        ],
    );
    outgoing.sender_name = "Alex".into();
    let mut hidden = sent("hidden", 90, &[SELF, ALIAS]);
    hidden.bcc.push(MAYA.into());
    hidden.cc.push(MAYA.into());
    let mut ambiguous = mail("ambiguous", 80, "a@paper.example, b@paper.example");
    ambiguous.to = vec![MAYA.into()];
    apply(
        m,
        vec![
            outgoing,
            hidden,
            ambiguous,
            mail("bad", 70, "a@b@c"),
            mail("none", 60, ""),
            mail("me", 50, ALIAS),
        ],
    )?;
    let c = m.contact_context("sent")?.unwrap();
    assert_eq!(c.email, MAYA);
    assert_eq!(c.name, "Patel, Maya");
    assert!(c.recent.is_empty());
    for tid in ["hidden", "ambiguous", "bad", "none", "me", "missing"] {
        assert!(m.contact_context(tid)?.is_none(), "{tid}");
    }
    Ok(())
}

#[test]
fn history_checks_exact_visible_addresses_and_reports_current_thread_state() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    let mut first = mail("old", 5, MAYA);
    first.unread = true;
    let mut second = mail("duplicate", 6, MAYA);
    second.thread_id = "old".into();
    let mut latest = mail("latest", 30, "someone@paper.example");
    latest.thread_id = "old".into();
    let mut misleading = mail("name", 101, "other@paper.example");
    misleading.sender_name = MAYA.into();
    misleading.to = vec![MAYA.into()];
    let mut carbon = sent("carbon", 99, &["someone@paper.example"]);
    carbon.cc = vec![MAYA.into()];
    let mut blind = sent("blind", 98, &[]);
    blind.bcc = vec![MAYA.into()];
    let mut messages = vec![
        mail("current", 80, MAYA),
        first,
        second,
        latest,
        misleading,
        carbon,
        blind,
        mail("punctuation", 100, "maya.ops@paper.example"),
        mail("suffix", 100, "maya+ops@paper.example.invalid"),
        sent(
            "sent",
            20,
            &["other@paper.example", "Maya <MAYA+ops@paper.example>"],
        ),
    ];
    for folder in ["spam", "trash", "drafts", "archive"] {
        let mut item = mail(folder, 10, MAYA);
        item.folder = folder.into();
        messages.push(item);
    }
    apply(m, messages)?;
    let context = m.contact_context("current")?.unwrap();
    assert_eq!(context.name, MAYA);
    assert_eq!(
        serde_json::to_value(&context)?["recent"],
        serde_json::json!([
            {"threadId":"old","subject":"Subject latest","at":30,"unread":true},
            {"threadId":"sent","subject":"Subject sent","at":20,"unread":false},
            {"threadId":"archive","subject":"Subject archive","at":10,"unread":false}
        ])
    );
    let log = format!("{context:?} {:?}", context.recent[0]);
    for value in [MAYA, "Subject", "old"] {
        assert!(!log.contains(value));
    }
    Ok(())
}

#[test]
fn frequent_contact_uses_thread_dates_and_finds_older_matches_after_false_positives() -> Result<()>
{
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    let mut messages = vec![mail("current", 1_000, MAYA)];
    for at in (0..130).rev() {
        messages.push(mail(&format!("real-{at}"), at, MAYA));
    }
    apply(m, messages)?;
    let ids = |m: &Mailbox| -> Result<Vec<String>> {
        Ok(m.contact_context("current")?
            .unwrap()
            .recent
            .into_iter()
            .map(|t| t.thread_id)
            .collect())
    };
    let expected = ["real-129", "real-128", "real-127", "real-126", "real-125"];
    assert_eq!(ids(m)?, expected);
    let collisions = (200..720)
        .map(|at| mail(&format!("near-{at}"), at, "maya.ops@paper.example"))
        .collect();
    apply(m, collisions)?;
    assert_eq!(ids(m)?, expected);
    Ok(())
}

#[test]
fn includes_active_follow_ups_from_the_selected_thread() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("work")?;
    apply(m, vec![mail("selected", 90, MAYA)])?;
    let draft = Draft {
        id: "request".into(),
        account_id: "work".into(),
        thread_id: Some("selected".into()),
        to: MAYA.into(),
        body: "Please confirm".into(),
        remind_at: Some(200),
        revision: 1,
        ..Default::default()
    };
    m.origin(&draft, SELF, Some("selected"), 100)?;
    m.queue(&draft, 100)?;
    let job = m.claim(110)?.unwrap();
    m.settle(&job, SendOutcome::Submitted)?;
    let mut copy = sent("copy", 111, &[MAYA]);
    copy.thread_id = "selected".into();
    copy.internet_id = job.internet_id;
    apply(m, vec![copy])?;
    let context = m.contact_context("selected")?.unwrap();
    assert_eq!(context.follow_ups.len(), 1);
    assert_eq!(context.follow_ups, m.thread_follow_ups("selected")?);
    assert_eq!(serde_json::to_value(context)?["followUps"][0]["due"], 200);
    Ok(())
}

#[test]
fn gmail_sent_and_draft_labels_follow_the_mailbox_even_in_another_folder() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("personal")?;
    let mut messages = vec![];
    for (id, label) in [("selected", "SENT"), ("other", "SENT"), ("draft", "DRAFT")] {
        let mut item = mail(id, 10, &m.account.email);
        item.account_id = "personal".into();
        item.labels = vec![label.into()];
        item.to = vec![MAYA.into()];
        messages.push(item);
    }
    let mut draft = mail("draft-from", 15, MAYA);
    draft.account_id = "personal".into();
    draft.labels = vec!["DRAFT".into()];
    messages.push(draft);
    apply(m, messages)?;
    let context = m.contact_context("selected")?.unwrap();
    assert_eq!(context.email, MAYA);
    assert_eq!(context.recent.len(), 1);
    assert_eq!(context.recent[0].thread_id, "other");
    assert!(m.contact_context("draft-from")?.is_none());
    Ok(())
}

#[test]
fn contact_messages_preserve_reader_payload_order_and_unread_state() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let mut first = mail("history", 10, MAYA);
    first.unread = true;
    first.body = "See https://paper.example/report".into();
    first.attachments.push(Attachment {
        name: "note.txt".into(),
        mime: "text/plain".into(),
        data: "YWJj".into(),
    });
    let mut last = mail("last", 20, "other@paper.example");
    last.thread_id = "history".into();
    apply(
        store.mailbox_mut("work")?,
        vec![mail("source", 30, MAYA), last, first],
    )?;
    let readers = store.inbox_readers()?;
    let reader = readers.threads()?;
    let expected = reader.thread("work", "history")?;
    let messages = reader.contact_messages("work", "source", "history", MAYA)?;
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0].message.id, "history");
    assert_eq!(
        serde_json::to_value(messages)?,
        serde_json::to_value(expected)?
    );
    assert!(reader.thread("work", "history")?[0].message.unread);
    Ok(())
}

#[test]
fn contact_messages_recheck_source_identity_and_history_membership() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let other = "other@paper.example";
    let mut reply = mail("reply", 20, other);
    reply.thread_id = "history".into();
    reply.to.push(MAYA.into());
    let mut copy = sent("copy", 5, &[other]);
    copy.cc.push(MAYA.into());
    apply(
        store.mailbox_mut("work")?,
        vec![
            mail("source", 30, MAYA),
            mail("history", 10, MAYA),
            reply,
            copy,
            mail("unrelated", 15, "maya.ops@paper.example"),
        ],
    )?;
    let readers = store.inbox_readers()?;
    let reader = readers.threads()?;
    let read = |source, thread, email| reader.contact_messages("work", source, thread, email);
    assert!(read("source", "history", other)?.is_empty());
    assert!(read("missing", "history", MAYA)?.is_empty());
    for id in ["source", "missing", "unrelated", "copy"] {
        assert!(read("source", id, MAYA)?.is_empty());
    }
    assert_eq!(read("source", "history", MAYA)?.len(), 2);
    let m = store.mailbox_mut("work")?;
    m.apply(
        &Page {
            removed: vec!["history".into()],
            ..Default::default()
        },
        None,
    )?;
    assert!(read("source", "history", MAYA)?.is_empty());
    let mut changed = mail("changed", 40, other);
    changed.thread_id = "source".into();
    apply(m, vec![changed, mail("related", 25, MAYA)])?;
    assert!(read("source", "related", MAYA)?.is_empty());
    Ok(())
}

#[test]
fn contact_messages_require_visible_matches_and_exclude_hidden_mail() -> Result<()> {
    let (_dir, mut store) = setup()?;
    let m = store.mailbox_mut("personal")?;
    let mut outgoing = sent("outgoing", 20, &["other@paper.example", MAYA]);
    outgoing.folder = "archive".into();
    outgoing.labels.push("SENT".into());
    let mut messages = vec![mail("source", 30, MAYA), outgoing];
    for (id, folder, at) in [
        ("spam", "spam", 10),
        ("drafts", "drafts", 11),
        ("label", "inbox", 12),
    ] {
        let mut hidden = mail(id, at, MAYA);
        hidden.folder = folder.into();
        hidden.thread_id = "outgoing".into();
        if id == "label" {
            hidden.labels.push("dRaFt".into());
        }
        messages.push(hidden);
    }
    for message in &mut messages {
        message.account_id = "personal".into();
    }
    apply(m, messages)?;
    let readers = store.inbox_readers()?;
    let reader = readers.threads()?;
    let read = || reader.contact_messages("personal", "source", "outgoing", MAYA);
    let visible = read()?;
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].message.id, "outgoing");
    let mut newest = mail("newest", 40, MAYA);
    newest.account_id = "personal".into();
    newest.thread_id = "outgoing".into();
    newest.labels.push("DRAFT".into());
    let m = store.mailbox_mut("personal")?;
    apply(m, vec![newest.clone()])?;
    assert!(read()?.is_empty());
    newest.labels.clear();
    newest.folder = "trash".into();
    newest.at = 1;
    apply(m, vec![newest])?;
    assert!(read()?.is_empty());
    Ok(())
}
