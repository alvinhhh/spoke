//! Another client can move or delete a message while the reply to it waits for the outgoing server.
use super::*;
use std::sync::Mutex;

const KEY: [u8; 32] = [57; 32];
const UID: &str = "imap:SU5CT1g:1:2";
const ARCHIVED: &str = "imap:QXJjaGl2ZQ:2:94";
/// The first message of the conversation, and the one that is answered.
const START: &str = "offer@example.test";
const PARENT: &str = "renewal@example.test";

type Sent = Arc<Mutex<Vec<Message>>>;

struct Server {
    settings: MailServerSettings,
    page: Page,
    sent: Sent,
}

impl MailProtocol for Server {
    fn settings(&self) -> &MailServerSettings {
        &self.settings
    }
    fn probe(&self) -> spoke_sync::Result<()> {
        Ok(())
    }
    fn receive(
        &self,
        id: &str,
        _: Option<&str>,
        _: u16,
        _: bool,
    ) -> spoke_sync::Result<(Page, Coverage)> {
        let mut page = self.page.clone();
        for m in &mut page.messages {
            m.account_id = id.into();
        }
        Ok((page, Coverage::default()))
    }
    fn change(&self, uid: &str, op: &Mutation) -> spoke_sync::Result<Option<String>> {
        panic!("unexpected {op:?} on {uid}")
    }
    /// Keeps the message as its recipient would read it.
    fn submit(
        &self,
        account: &Account,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &spoke_sync::DeliveryOptions,
    ) -> spoke_sync::Result<()> {
        let raw = spoke_sync::outgoing_with_options(account, draft, parent, internet_id, options)?;
        let mail = spoke_sync::parse_mime(&raw)?;
        self.sent.lock().unwrap().push(mail);
        Ok(())
    }
}

fn refresh(app: &Engine, id: &str, page: Page, sent: &Sent) {
    let sent = sent.clone();
    app.refresh_servers(id, SyncMode::Foreground, &Arc::default(), |settings, _| {
        Ok(Server {
            settings,
            page,
            sent,
        })
    })
    .unwrap();
}

fn mail(uid: &str, internet_id: &str, earlier: &[&str]) -> Message {
    Message {
        id: uid.into(),
        internet_id: internet_id.into(),
        in_reply_to: earlier.last().copied().unwrap_or_default().into(),
        references: earlier.iter().map(|id| id.to_string()).collect(),
        from: "alice@example.test".into(),
        subject: "Annual renewal".into(),
        folder: "inbox".into(),
        at: 11111,
        ..Message::default()
    }
}

fn page(messages: Vec<Message>, removed: &[&str]) -> Page {
    Page {
        messages,
        removed: removed.iter().map(|id| id.to_string()).collect(),
        cursor: Some("delta".into()),
        ..Page::default()
    }
}

#[test]
fn a_waiting_reply_goes_out_whatever_becomes_of_its_parent() {
    let archived = mail(ARCHIVED, PARENT, &[START]);
    let unrelated = mail(UID, "sale@shop.test", &[]);
    for (provider, change) in [
        (Provider::Imap, page(vec![], &[UID])),
        (Provider::Imap, page(vec![archived], &[UID])),
        (Provider::Imap, page(vec![unrelated.clone()], &[])),
        (Provider::Pop3, page(vec![unrelated], &[])),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let app = Engine::open(dir.path(), &KEY).unwrap();
        let id = fake(provider).register(&app);
        let sent = Sent::default();
        let first = page(vec![mail(UID, PARENT, &[START])], &[]);
        refresh(&app, &id, first, &sent);
        {
            let mut state = app.lock().unwrap();
            let m = state.store.mailbox_mut(&id).unwrap();
            let thread = Some(START.to_owned());
            let mut draft = compose::compose(m, thread, Mode::Reply, None, now() - 60).unwrap();
            draft.body = "Please renew it.".into();
            draft.revision = 1;
            m.save(&draft, now() - 50).unwrap();
            m.queue(&draft, now() - 30).unwrap();
            let resume = now() + 600;
            m.set("smtpRetryAfter", &resume).unwrap();
            assert_eq!(crate::online::next_send_at(m).unwrap(), Some(resume));
            m.set("retryAfter", &(resume + 30)).unwrap();
            assert_eq!(crate::online::next_send_at(m).unwrap(), Some(resume + 30));
            m.clear("retryAfter").unwrap();
            m.set("outgoingError", &"smtpLogin").unwrap();
            assert_eq!(crate::online::next_send_at(m).unwrap(), None);
            m.clear("outgoingError").unwrap();
        }
        refresh(&app, &id, change, &sent);
        assert!(sent.lock().unwrap().is_empty());
        drop(app);

        let app = Engine::open(dir.path(), &KEY).unwrap();
        {
            let state = app.lock().unwrap();
            let m = state.store.mailbox(&id).unwrap();
            assert_eq!(m.outbox().unwrap()[0].state, "queued");
            m.clear("smtpRetryAfter").unwrap();
        }
        refresh(&app, &id, page(vec![], &[]), &sent);

        let sent = sent.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].in_reply_to, PARENT);
        assert_eq!(sent[0].references, [START, PARENT]);
        let state = app.lock().unwrap();
        let m = state.store.mailbox(&id).unwrap();
        assert!(m.outbox().unwrap().is_empty() && m.drafts().unwrap().is_empty());
        let copy = m
            .message(&format!("smtp-copy:{}", sent[0].internet_id))
            .unwrap();
        assert_eq!(copy.thread_id, START);
        assert_eq!(copy.in_reply_to, PARENT);
    }
}
