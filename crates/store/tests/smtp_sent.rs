//! Local filing is independent of whether a submission server appends to Sent.
use spoke_model::{Account, Attachment, Draft, Message, Mutation, Page, Provider};
use spoke_store::{Delivery, Error, Mailbox, SendOutcome, Store};

const KEY: [u8; 32] = [62; 32];
const SENDER: &str = "sam@work.test";
const REMOTE: &str = "imap:U2VudA:3:42";
const PRIVATE: &str = "archive@work.test";

fn submitting(provider: Provider) -> (tempfile::TempDir, Store, Delivery) {
    submitting_with(provider, |_| {})
}

fn submitting_with(
    provider: Provider,
    edit: impl FnOnce(&mut Draft),
) -> (tempfile::TempDir, Store, Delivery) {
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path(), &KEY).unwrap();
    store
        .register(Account {
            id: "work".into(),
            provider,
            email: SENDER.into(),
            name: "Sam".into(),
            aliases: vec![],
            signature: String::new(),
            sample: false,
        })
        .unwrap();
    let m = store.mailbox_mut("work").unwrap();
    let mut draft = Draft {
        id: "travel".into(),
        account_id: "work".into(),
        to: "jo@studio.test".into(),
        cc: "pat@studio.test".into(),
        bcc: PRIVATE.into(),
        subject: "Booking".into(),
        body: "Can you check the dates?".into(),
        attachments: vec![Attachment {
            name: "dates.txt".into(),
            mime: "text/plain".into(),
            data: "MTIz".into(),
        }],
        revision: 9,
        remind_at: Some(999),
        ..Draft::default()
    };
    edit(&mut draft);
    m.origin(&draft, SENDER, None, 11).unwrap();
    m.queue(&draft, 12).unwrap();
    let job = m.claim(30).unwrap().unwrap();
    (root, store, job)
}

fn provider_copy(job: &Delivery) -> Message {
    Message {
        account_id: "work".into(),
        id: REMOTE.into(),
        internet_id: job.internet_id.clone(),
        from: SENDER.into(),
        at: 34,
        to: vec![job.draft.to.clone()],
        cc: vec![job.draft.cc.clone()],
        subject: job.draft.subject.clone(),
        body: job.draft.body.clone(),
        folder: "sent".into(),
        attachments: job.draft.attachments.clone(),
        ..Message::default()
    }
}

fn sync(m: &mut Mailbox, message: Message) {
    m.apply(
        &Page {
            messages: vec![message],
            ..Default::default()
        },
        None,
    )
    .unwrap();
}

fn verify(m: &Mailbox, job: &Delivery, uid: &str) {
    let thread = m.thread(&job.internet_id).unwrap();
    assert_eq!(thread.len(), 1);
    let mail = &thread[0];
    assert_eq!(mail.id, uid);
    assert_eq!(mail.from, SENDER);
    assert_eq!(mail.folder, "sent");
    assert_eq!(mail.subject, job.draft.subject);
    assert_eq!(mail.body, job.draft.body);
    assert_eq!(mail.to, [job.draft.to.as_str()]);
    assert_eq!(mail.cc, [job.draft.cc.as_str()]);
    assert_eq!(mail.bcc, [PRIVATE]);
    assert_eq!(m.attachment(uid, 0).unwrap().data, "MTIz");
    assert!(m.outbox().unwrap().is_empty());
    assert!(m.drafts().unwrap().is_empty());
    assert_eq!(m.reminders().unwrap().len(), 1);
}

#[test]
fn local_filing_keeps_text_styles_and_pictures_after_expanding_a_link() {
    use spoke_model::{BodyImage, BodyRun, DraftFormat, ImageSource};
    let url = "https://example.test/visit";
    let (root, mut store, job) = submitting_with(Provider::Pop3, |d| {
        d.body = "😀 Map \u{fffc} now".into();
        d.attachments.push(Attachment {
            name: "photo.png".into(),
            mime: "image/png".into(),
            data: "MTIz".into(),
        });
        d.formatting = vec![
            DraftFormat {
                start: 3,
                length: 3,
                style: DraftFormat::BOLD | DraftFormat::UNDERLINE,
                link: Some(url.into()),
                ..Default::default()
            },
            DraftFormat {
                start: 7,
                length: 1,
                image: Some(1),
                ..Default::default()
            },
            DraftFormat {
                start: 9,
                length: 3,
                style: DraftFormat::ITALIC | DraftFormat::STRIKE,
                ..Default::default()
            },
        ];
    });
    store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Submitted)
        .unwrap();
    drop(store);
    let reopened = Store::open(root.path(), &KEY).unwrap();
    let m = reopened.mailbox("work").unwrap();
    let mail = m
        .message(&format!("smtp-copy:{}", job.internet_id))
        .unwrap();
    let prefix = format!("😀 Map <{url}> ");
    assert_eq!(mail.body, format!("{prefix}[photo.png] now"));
    let offset = prefix.encode_utf16().count() as u32;
    assert_eq!(
        mail.body_images,
        [BodyImage {
            offset,
            alt: "photo.png".into(),
            source: ImageSource::Attachment(1),
        }]
    );
    assert_eq!(
        mail.body_runs,
        [
            BodyRun {
                start: 3,
                length: 3,
                style: 1
            },
            BodyRun {
                start: offset + 12,
                length: 3,
                style: 2
            },
        ]
    );
    assert_eq!(mail.bcc, [PRIVATE]);
}

#[test]
fn accepted_smtp_mail_is_searchable_after_a_restart_without_an_imap_folder() {
    for provider in [Provider::Pop3, Provider::Imap] {
        let (root, mut store, job) = submitting(provider);
        let m = store.mailbox_mut("work").unwrap();
        m.settle(&job, SendOutcome::Submitted).unwrap();
        let uid = format!("smtp-copy:{}", job.internet_id);
        verify(m, &job, &uid);
        m.mutate(
            std::slice::from_ref(&job.internet_id),
            &Mutation::Star { value: true },
            "star",
        )
        .unwrap();
        assert!(m.message(&uid).unwrap().starred);
        assert!(m.take_pending().unwrap().is_none());
        m.mark_gap(None).unwrap();
        drop(store);
        let mut reopened = Store::open(root.path(), &KEY).unwrap();
        let m = reopened.mailbox_mut("work").unwrap();
        m.undo("star").unwrap();
        assert!(!m.message(&uid).unwrap().starred);
        assert!(m.take_pending().unwrap().is_none());
        let hits = m
            .list(
                spoke_store::View::Sent,
                "dates",
                100,
                20,
                Default::default(),
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        m.settle(&job, SendOutcome::Submitted).unwrap();
        verify(m, &job, &uid);
    }
}

#[test]
fn imap_copy_can_arrive_before_or_after_smtp_confirmation() {
    for early in [false, true] {
        let (_root, mut store, job) = submitting(Provider::Imap);
        let m = store.mailbox_mut("work").unwrap();
        if early {
            sync(m, provider_copy(&job));
        }
        m.settle(&job, SendOutcome::Submitted).unwrap();
        sync(m, provider_copy(&job));
        let mut metadata = provider_copy(&job);
        metadata.attachments[0].data.clear();
        sync(m, metadata);
        verify(m, &job, REMOTE);
        assert_eq!(
            m.message(&format!("smtp-copy:{}", job.internet_id)),
            Err(Error::Unavailable)
        );
        assert!(m.claim(10_000).unwrap().is_none());
    }
}

#[test]
fn unknown_delivery_does_not_create_proof_or_another_attempt() {
    let (root, mut store, job) = submitting(Provider::Imap);
    store
        .mailbox_mut("work")
        .unwrap()
        .settle(&job, SendOutcome::Unknown)
        .unwrap();
    drop(store);
    let mut reopened = Store::open(root.path(), &KEY).unwrap();
    let m = reopened.mailbox_mut("work").unwrap();
    assert_eq!(m.uncertain_sends().unwrap().len(), 1);
    assert!(m.claim(10_000).unwrap().is_none());
    assert_eq!(m.thread(&job.internet_id), Err(Error::Unavailable));
    assert!(m.reminders().unwrap().is_empty());
    sync(m, provider_copy(&job));
    assert!(m.uncertain_sends().unwrap().is_empty());
    verify(m, &job, REMOTE);
}

#[test]
fn a_different_sender_with_the_same_message_id_gets_no_blind_recipients() {
    let (_root, mut store, job) = submitting(Provider::Imap);
    let m = store.mailbox_mut("work").unwrap();
    m.settle(&job, SendOutcome::Submitted).unwrap();
    let mut other = provider_copy(&job);
    other.from = "other@work.test".into();
    sync(m, other);
    let local = m
        .message(&format!("smtp-copy:{}", job.internet_id))
        .unwrap();
    assert_eq!(local.bcc, [PRIVATE]);
    assert!(m.message(REMOTE).unwrap().bcc.is_empty());
}
