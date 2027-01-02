//! Read committed inbox data without waiting for a sync page to finish.
//! The two lanes share neither connections nor cancellation handlers. In
//! particular, an expensive full-text search can't block opening a thread.
use super::*;
use std::sync::{Arc, Mutex, MutexGuard, atomic::AtomicBool};

type Mailboxes = BTreeMap<String, Mailbox>;

#[derive(Clone)]
pub struct InboxReaders(Arc<Connections>);

struct Connections {
    pages: Mutex<Mailboxes>,
    threads: Mutex<Mailboxes>,
    // A clone may outlive Store. Don't let another process recover a database
    // while we still hold a connection to its previous generation.
    _owner: Arc<Owner>,
}

pub struct InboxRead<'a> {
    boxes: MutexGuard<'a, Mailboxes>,
}

pub struct Matches {
    pub rows: Vec<Row>,
    pub more: bool,
    pub incomplete: bool,
    pub offline: bool,
    pub offline_accounts: Vec<String>,
    pub can_try_related: bool,
    pub shorter_query: Option<String>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxCounts {
    inbox: i64,
    important: i64,
    needs_reply: i64,
    waiting: i64,
    newsletters: i64,
    incomplete: bool,
}

/// Drafts and Outbox can belong to a different mailbox than the open
/// search. Count those rows without loading subjects or recipients.
#[derive(Default, Serialize)]
pub struct FolderBadges {
    drafts: i64,
    outbox: i64,
    blocked: bool,
}

impl FolderBadges {
    fn add_mailbox(&mut self, mailbox: &Mailbox) -> Result<()> {
        // A submitted message can still have a draft while filing finishes.
        // It belongs in neither count.
        let mut counts = mailbox.db.prepare_cached(
            "SELECT (SELECT COUNT(*) FROM drafts d
                     WHERE d.conflict<>3 AND d.id NOT IN (SELECT id FROM outbox)),
                    COUNT(*), COUNT(*) FILTER (WHERE state IN ('failed','uncertain'))
             FROM outbox WHERE state<>'submitted'",
        )?;
        counts.query_row([], |row| {
            self.drafts += row.get::<_, i64>(0)?;
            self.outbox += row.get::<_, i64>(1)?;
            self.blocked |= row.get::<_, i64>(2)? > 0;
            Ok(())
        })?;
        Ok(())
    }
}

impl InboxCounts {
    fn add_mailbox(&mut self, mailbox: &Mailbox, clock: i64) -> Result<()> {
        let tx = mailbox.db.unchecked_transaction()?;
        self.incomplete |= mailbox.status()?.0;
        // As in list_inner, snooze affects only Inbox. Category views span folders.
        tx.prepare_cached(
            "SELECT count(*) FILTER (WHERE inbox=1 AND snooze<=?1),
                    count(*) FILTER (WHERE group_name='important'),
                    count(*) FILTER (WHERE group_name='needsReply'),
                    count(*) FILTER (WHERE group_name='waiting'),
                    count(*) FILTER (WHERE group_name='newsletters')
             FROM (SELECT inbox,snooze,coalesce(corrected,category) AS group_name
                   FROM threads WHERE unread=1)",
        )?
        .query_row([clock], |row| {
            self.inbox += row.get::<_, i64>(0)?;
            self.important += row.get::<_, i64>(1)?;
            self.needs_reply += row.get::<_, i64>(2)?;
            self.waiting += row.get::<_, i64>(3)?;
            self.newsletters += row.get::<_, i64>(4)?;
            Ok(())
        })?;
        tx.commit()?;
        Ok(())
    }
}

impl Store {
    /// Only interactive clients need the extra database handles. Keep the
    /// handles out of recovery, schema upgrades and headless store tools.
    pub fn inbox_readers(&mut self) -> Result<InboxReaders> {
        if let Some(readers) = &self.readers {
            return Ok(readers.clone());
        }
        let readers = InboxReaders(Arc::new(Connections {
            pages: Mutex::default(),
            threads: Mutex::default(),
            _owner: self._owner.clone(),
        }));
        {
            let mut slots = readers.update()?;
            let mut lookup = self
                .catalog
                .prepare("SELECT secret FROM accounts WHERE id=?1 AND generation=?2")?;
            for (id, m) in &self.boxes {
                let key = Zeroizing::new(
                    lookup.query_row(params![id, m.generation], |r| r.get::<_, Vec<u8>>(0))?,
                );
                slots.insert(read_pair(
                    &self.path(&m.generation)?,
                    &key,
                    &m.account,
                    &m.generation,
                )?);
            }
        }
        self.readers = Some(readers.clone());
        Ok(readers)
    }
}

pub(super) fn read_pair(
    path: &Path,
    key: &[u8],
    account: &Account,
    generation: &str,
) -> Result<[Mailbox; 2]> {
    let open = || -> Result<Mailbox> {
        let db = connect(path, key, true)?;
        // Page reads need no addresses. The contact query uses the thread
        // connection to exclude the mailbox's own addresses.
        let account = Account {
            id: account.id.clone(),
            sample: account.sample,
            provider: account.provider,
            email: String::new(),
            name: String::new(),
            signature: String::new(),
            aliases: vec![],
        };
        Ok(Mailbox {
            #[cfg(any(windows, test))]
            checkpoints: None,
            db,
            account,
            generation: generation.to_owned(),
        })
    };
    let mut thread = open()?;
    thread.account.email.clone_from(&account.email);
    thread.account.aliases.clone_from(&account.aliases);
    // Search reads both the text index and the timeline from this connection.
    // Keep their hot pages together without growing the thread reader's cache.
    let pages = open()?;
    let cache_kib = if cfg!(any(target_os = "android", target_os = "ios")) {
        4096
    } else {
        8192
    };
    pages.db.pragma_update(None, "cache_size", -cache_kib)?;
    Ok([pages, thread])
}

impl InboxReaders {
    pub fn pages(&self) -> Result<InboxRead<'_>> {
        Ok(InboxRead {
            boxes: self.0.pages.lock().map_err(|_| Error::Storage)?,
        })
    }

    pub fn threads(&self) -> Result<InboxRead<'_>> {
        Ok(InboxRead {
            boxes: self.0.threads.lock().map_err(|_| Error::Storage)?,
        })
    }

    pub(super) fn change_addresses(&self, account: &Account) -> Result<()> {
        let mut thread = self.threads()?;
        let current = &mut thread
            .boxes
            .get_mut(&account.id)
            .ok_or(Error::WrongAccount)?
            .account;
        current.email.clone_from(&account.email);
        current.aliases.clone_from(&account.aliases);
        Ok(())
    }

    // Only registration and removal take both locks, always in this order.
    // Queries never take a writer lock. Removal drains reads before the
    // catalog commit and closes every handle before deleting a mailbox.
    pub(super) fn update(&self) -> Result<Update<'_>> {
        Ok(Update(self.pages()?, self.threads()?))
    }
}

pub(super) struct Update<'a>(InboxRead<'a>, InboxRead<'a>);

impl Update<'_> {
    pub(super) fn insert(&mut self, [page, thread]: [Mailbox; 2]) {
        self.0.boxes.insert(page.account.id.clone(), page);
        self.1.boxes.insert(thread.account.id.clone(), thread);
    }
    pub(super) fn remove(&mut self, id: &str) {
        self.0.boxes.remove(id);
        self.1.boxes.remove(id);
    }
}

impl InboxRead<'_> {
    fn mailbox(&self, id: &str) -> Result<&Mailbox> {
        self.boxes.get(id).ok_or(Error::WrongAccount)
    }

    pub fn contact_context(&self, id: &str, thread: &str) -> Result<Option<ContactContext>> {
        self.mailbox(id)?.contact_context(thread)
    }

    pub fn thread_follow_ups(&self, id: &str, thread: &str) -> Result<Vec<FollowUp>> {
        self.mailbox(id)?.thread_follow_ups(thread)
    }

    pub fn thread(&self, id: &str, thread: &str) -> Result<Vec<ReaderMessage>> {
        self.thread_with(id, thread, |_, messages| messages)
    }

    /// Project the response using the same mailbox snapshot as its messages.
    pub fn thread_with<T>(
        &self,
        id: &str,
        thread: &str,
        project: impl FnOnce(&Mailbox, Vec<ReaderMessage>) -> T,
    ) -> Result<T> {
        let m = self.mailbox(id)?;
        // Payloads and file versions must describe the very same messages.
        let tx = m.db.unchecked_transaction()?;
        let messages = m.reader_thread(thread)?;
        let response = project(m, messages);
        tx.commit()?;
        Ok(response)
    }

    pub fn contact_messages(
        &self,
        id: &str,
        source_thread: &str,
        thread: &str,
        email: &str,
    ) -> Result<Vec<ReaderMessage>> {
        let m = self.mailbox(id)?;
        // Validate both conversations and read file versions in one snapshot.
        let tx = m.db.unchecked_transaction()?;
        let messages = m.contact_messages(source_thread, thread, email)?;
        tx.commit()?;
        Ok(messages)
    }

    pub fn reply_source(
        &self,
        id: &str,
        thread: &str,
        draft: &str,
    ) -> Result<(ReaderMessage, u32, u32)> {
        self.mailbox(id)?.reader_reply_source(thread, draft)
    }

    pub fn reply_conversation(
        &self,
        id: &str,
        thread: &str,
        draft: &str,
        before: Option<&str>,
    ) -> Result<(Vec<ReaderMessage>, bool)> {
        self.mailbox(id)?.reply_conversation(thread, draft, before)
    }

    fn count<T: Default>(
        &self,
        id: Option<&str>,
        add: impl Fn(&mut T, &Mailbox) -> Result<()>,
    ) -> Result<T> {
        let mut counts = T::default();
        if let Some(id) = id {
            add(&mut counts, self.mailbox(id)?)?;
        } else {
            for mailbox in self.boxes.values() {
                add(&mut counts, mailbox)?;
            }
        }
        Ok(counts)
    }

    pub fn inbox_counts(&self, id: Option<&str>, clock: i64) -> Result<InboxCounts> {
        self.count(id, |counts: &mut InboxCounts, m| {
            counts.add_mailbox(m, clock)
        })
    }

    pub fn folder_badges(&self, id: Option<&str>) -> Result<FolderBadges> {
        self.count(id, FolderBadges::add_mailbox)
    }

    pub fn list(
        &self,
        id: Option<&str>,
        view: View,
        query: &str,
        clock: i64,
        page: std::ops::Range<usize>,
        cancel: Arc<AtomicBool>,
    ) -> Result<Matches> {
        let mut matches = Matches {
            rows: vec![],
            more: false,
            incomplete: false,
            offline: false,
            offline_accounts: vec![],
            can_try_related: false,
            shorter_query: None,
        };
        let filter = Filter::for_query(query)?;
        let limit = page
            .end
            .checked_add(1)
            .filter(|&n| n <= i64::MAX as usize && page.start <= page.end)
            .ok_or(Error::Invalid)?;
        let accounts = match id {
            Some(id) => vec![self.mailbox(id)?],
            None => self.boxes.values().collect(),
        };
        let mut snapshots = Vec::new();
        for &m in &accounts {
            if cancel.load(std::sync::atomic::Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            // Hold each search snapshot through the global merge. The
            // message behind a match can change while another account loads.
            let tx = m.db.unchecked_transaction()?;
            let (partial, disconnected) = m.status()?;
            matches.incomplete |= partial;
            if disconnected {
                matches.offline_accounts.push(m.account.id.clone());
            }
            let mut rows = m.list_filtered(view, filter.as_ref(), clock, limit, cancel.clone())?;
            if let Some(filter) = &filter
                && let Some(search) = m.get::<serde_json::Value>("remoteSearch")?
                && search["query"].as_str() == Some(query)
            {
                // The provider page and this cursor commit together. Older
                // caches kept the coverage bit in a separate setting.
                let limited = match search["limited"].as_bool() {
                    Some(limited) => limited,
                    None => m.get::<bool>("searchLimited")?.unwrap_or(true),
                };
                matches.incomplete |= limited
                    || !search["next"].is_null()
                    || ["deferred", "retry"]
                        .iter()
                        .any(|&key| search[key].as_array().is_some_and(|ids| !ids.is_empty()));
                if partial && m.pending_search_hits()? {
                    let known: std::collections::BTreeSet<_> =
                        rows.iter().map(|row| &row.thread_id).collect();
                    matches.rows.extend(
                        m.provider_rows(filter, limit, cancel.clone())?
                            .into_iter()
                            .filter(|row| !known.contains(&row.thread_id)),
                    );
                }
            }
            matches.rows.append(&mut rows);
            if filter.is_some() {
                snapshots.push(tx);
            } else {
                tx.commit()?;
            }
        }
        // A failed login or connection in one mailbox must not make every
        // account look offline. A combined search still has a coverage gap.
        if !matches.offline_accounts.is_empty() {
            if matches.offline_accounts.len() == accounts.len() {
                matches.offline = true;
                matches.offline_accounts.clear();
            } else {
                matches.incomplete = true;
            }
        }
        // Match each mailbox's ordering before applying the global offset.
        let by_due = view == View::FollowUps && filter.is_none();
        let compare = |a: &Row, b: &Row| {
            let order = if by_due {
                let due = |row: &Row| row.follow_up.as_ref().map(|f| f.due);
                due(a).cmp(&due(b))
            } else {
                b.at.cmp(&a.at)
            };
            order
                .then_with(|| a.account_id.cmp(&b.account_id))
                .then_with(|| a.thread_id.cmp(&b.thread_id))
        };
        matches.rows.sort_unstable_by(compare);
        // Only look for related mail if the page (including the lookahead)
        // can reach it. Finish the literal search across *all* mailboxes
        // before filling the remaining slots in the same read snapshots.
        let mut expanded = None;
        if matches.rows.len() < limit
            && let Some(plan) = filter.as_ref().and_then(Filter::expanded)
        {
            let mut related = Vec::new();
            for &m in &accounts {
                related.extend(m.related_rows(
                    &matches.rows,
                    &plan,
                    clock,
                    limit,
                    cancel.clone(),
                )?);
            }
            related.sort_unstable_by(compare);
            matches.rows.extend(related);
            expanded = Some(plan);
        }
        matches.more = matches.rows.len() > page.end;
        if page.start == 0
            && page.end > 0
            && matches.rows.is_empty()
            && let Some(filter) = &filter
        {
            matches.can_try_related =
                query.len() + "is:related ".len() <= 2048 && filter.can_try_related();
            matches.shorter_query = filter.shorter_match(query, &accounts, &cancel)?;
        }
        matches.rows.truncate(page.end);
        matches.rows.drain(..page.start.min(matches.rows.len()));
        if let Some(filter) = filter {
            let boundary = matches.rows.partition_point(|row| !row.related);
            let (literal, related) = matches.rows.split_at_mut(boundary);
            for (m, tx) in accounts.into_iter().zip(snapshots) {
                for (rows, plan) in [
                    (&mut *literal, &filter),
                    (&mut *related, expanded.as_ref().unwrap_or(&filter)),
                ] {
                    if rows.is_empty() {
                        continue;
                    }
                    let Err(error) = m.add_excerpts(rows, plan, &cancel) else {
                        continue;
                    };
                    if matches!(error, Error::Cancelled)
                        || cancel.load(std::sync::atomic::Ordering::Acquire)
                    {
                        return Err(Error::Cancelled);
                    }
                    // Local passages are optional. Preserve the distinction
                    // between confirmed matches and missing-content results.
                    for row in rows {
                        if row.account_id == m.account.id
                            && !matches!(
                                row.search_match.as_ref().map(|m| m.field),
                                Some(MatchField::Provider)
                            )
                        {
                            row.search_match = None;
                        }
                    }
                }
                tx.commit()?;
            }
        }
        Ok(matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(dir: &tempfile::TempDir) -> Store {
        let mut store = Store::open(dir.path(), &[13; 32]).unwrap();
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        let account = accounts.into_iter().find(|a| a.id == "work").unwrap();
        store.register(account).unwrap();
        store
    }

    #[test]
    fn encrypted_views_see_committed_data_and_cannot_mutate_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(&dir);
        let readers = store.inbox_readers().unwrap();
        let writer = store.mailbox("work").unwrap();
        writer.set("marker", &1).unwrap();
        let pages = readers.pages().unwrap();
        let threads = readers.threads().unwrap();
        let page = pages.mailbox("work").unwrap();
        let thread = threads.mailbox("work").unwrap();
        for m in [page, thread] {
            assert_eq!(m.generation, writer.generation);
            assert_eq!(m.get::<i64>("marker").unwrap(), Some(1));
            assert!(m.db.is_readonly(rusqlite::MAIN_DB).unwrap());
            assert!(m.set("marker", &12).is_err());
        }

        let write = writer.db.unchecked_transaction().unwrap();
        writer.set("marker", &2).unwrap();
        let snapshot = page.db.unchecked_transaction().unwrap();
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(1));
        assert_eq!(thread.get::<i64>("marker").unwrap(), Some(1));
        write.commit().unwrap();
        assert_eq!(thread.get::<i64>("marker").unwrap(), Some(2));
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(1));
        snapshot.commit().unwrap();
        assert_eq!(page.get::<i64>("marker").unwrap(), Some(2));
    }

    #[test]
    fn folder_badges_match_pending_and_blocked_mail() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = store(&dir);
        let readers = store.inbox_readers().unwrap();
        let writer = store.mailbox("work").unwrap();
        writer
            .db
            .execute_batch(
                "INSERT INTO drafts (id,revision,payload,updated,conflict) VALUES
             ('ready',1,'',1,0),('queued',1,'',1,0),('discarded',1,'',1,3),('sent',1,'',1,0);
             INSERT INTO outbox (id,subject,due,state,internet_id,payload,created,owner) VALUES
             ('queued','',1,'queued','1','',1,'work'),('sent','',1,'submitted','2','',1,'work');",
            )
            .unwrap();
        for state in ["queued", "failed", "uncertain", "sending", "submitted"] {
            writer
                .db
                .execute("UPDATE outbox SET state=?1 WHERE id='queued'", [state])
                .unwrap();
            let counts = readers
                .pages()
                .unwrap()
                .folder_badges(Some("work"))
                .unwrap();
            assert_eq!(counts.drafts, 1);
            assert_eq!(counts.outbox, i64::from(state != "submitted"));
            assert_eq!(counts.blocked, matches!(state, "failed" | "uncertain"));
        }
    }

    #[test]
    fn inbox_counts_match_unread_rows_by_account_and_at_snooze_deadline() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Store::open(dir.path(), &[13; 32]).unwrap();
        let readers = app.inbox_readers().unwrap();
        assert_eq!(
            serde_json::to_value(readers.pages().unwrap().inbox_counts(None, 0).unwrap()).unwrap(),
            serde_json::json!({"inbox":0,"important":0,"needsReply":0,"waiting":0,
                               "newsletters":0,"incomplete":false})
        );
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        for account in accounts {
            let id = account.id.clone();
            app.register(account).unwrap();
            let m = app.mailbox_mut(&id).unwrap();
            let mail = |uid: &str, tid: &str, folder: &str| spoke_model::Message {
                account_id: id.clone(),
                id: uid.into(),
                thread_id: tid.into(),
                internet_id: format!("{uid}@example.test"),
                from: "sender@example.test".into(),
                folder: folder.into(),
                unread: tid != "read",
                at: 1,
                ..Default::default()
            };
            m.apply(
                &spoke_model::Page {
                    messages: vec![
                        mail("first", "a", "inbox"),
                        mail("second", "a", "inbox"),
                        mail("archived", "b", "archive"),
                        mail("read", "read", "inbox"),
                    ],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
            m.db.execute_batch(
                "UPDATE threads SET category='important';
                 UPDATE threads SET snooze=10 WHERE tid='a';",
            )
            .unwrap();
            if id == "work" {
                m.correct("a", Some("needsReply")).unwrap();
                m.correct("b", Some("waiting")).unwrap();
            } else {
                m.correct("b", Some("newsletters")).unwrap();
            }
            m.set("incomplete", &(id == "work")).unwrap();
        }
        let pages = readers.pages().unwrap();
        assert!(matches!(
            pages.inbox_counts(Some("missing"), 10),
            Err(Error::WrongAccount)
        ));
        for id in [Some("work"), Some("personal"), None] {
            for clock in [9, 10] {
                let counts = serde_json::to_value(pages.inbox_counts(id, clock).unwrap()).unwrap();
                let inbox = pages
                    .list(id, View::UnreadInbox, "", clock, 0..20, Arc::default())
                    .unwrap();
                assert_eq!(counts["inbox"], inbox.rows.len());
                assert_eq!(counts["incomplete"], inbox.incomplete);
                assert!(!inbox.more);
                assert!(inbox.rows.iter().all(|row| {
                    row.thread_id == "a" && row.unread && id.is_none_or(|id| row.account_id == id)
                }));
                let mailboxes = if id.is_some() { 1 } else { 2 };
                assert_eq!(inbox.rows.len(), if clock < 10 { 0 } else { mailboxes });
                let global = pages
                    .list(id, View::Inbox, "is:unread", clock, 0..20, Arc::default())
                    .unwrap();
                assert_eq!(global.rows.len(), 2 * mailboxes);
                if id.is_none() && clock == 10 {
                    let page = |offset| {
                        pages
                            .list(
                                id,
                                View::UnreadInbox,
                                "",
                                clock,
                                offset..offset + 1,
                                Arc::default(),
                            )
                            .unwrap()
                    };
                    let first = page(0);
                    let second = page(1);
                    assert!(first.more && !second.more);
                    assert_ne!(first.rows[0].account_id, second.rows[0].account_id);
                }
                for view in [
                    View::Inbox,
                    View::Important,
                    View::NeedsReply,
                    View::Waiting,
                    View::Newsletters,
                ] {
                    let list = pages
                        .list(id, view, "", clock, 0..20, Arc::default())
                        .unwrap();
                    assert!(!list.more);
                    let key = serde_json::to_value(view).unwrap();
                    let unread = list.rows.iter().filter(|row| row.unread).count();
                    assert_eq!(
                        counts[key.as_str().unwrap()],
                        unread,
                        "{id:?} {view:?} {clock}"
                    );
                    assert_eq!(counts["incomplete"], list.incomplete);
                }
            }
        }
    }

    #[test]
    fn follow_up_pages_order_by_deadline_account_and_thread() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = Store::open(dir.path(), &[13; 32]).unwrap();
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        for account in accounts {
            let id = account.id.clone();
            let sent = |uid: &str, tid: &str, at, to: &[&str]| spoke_model::Message {
                account_id: id.clone(),
                id: uid.into(),
                thread_id: tid.into(),
                internet_id: format!("{uid}@example.test"),
                from: account.email.clone(),
                to: to.iter().map(|s| s.to_string()).collect(),
                cc: vec!["copy@example.test".into()],
                bcc: vec!["blind@example.test".into()],
                at,
                folder: "sent".into(),
                ..Default::default()
            };
            let page = spoke_model::Page {
                messages: vec![
                    sent("first", "a", 1, &["one@example.test", "two@example.test"]),
                    sent("later", "a", 2, &["later@example.test"]),
                    sent("blank", "b", 3, &[]),
                    sent("future", "c", 4, &[]),
                ],
                ..Default::default()
            };
            app.register(account).unwrap();
            let m = app.mailbox_mut(&id).unwrap();
            m.apply(&page, None).unwrap();
            m.db.execute_batch(
                "INSERT INTO reminders(draft,tid,parent,sent_at,due,participants,state) VALUES
                 ('z','a','later@example.test',2,10,'[]','active'),
                 ('a','a','first@example.test',1,10,'[]','active'),
                 ('next','a','later@example.test',2,20,'[]','active'),
                 ('b','b','blank@example.test',3,10,'[\"guess@example.test\"]','active'),
                 ('c','c','future@example.test',4,20,'[]','active')",
            )
            .unwrap();
        }
        let readers = app.inbox_readers().unwrap();
        let pages = readers.pages().unwrap();
        let list = |view, range| {
            pages
                .list(None, view, "", 10, range, Arc::default())
                .unwrap()
        };
        assert_eq!(serde_json::to_value(View::FollowUps).unwrap(), "followUps");
        for (i, key) in [
            "personal/a",
            "personal/b",
            "work/a",
            "work/b",
            "personal/c",
            "work/c",
        ]
        .into_iter()
        .enumerate()
        {
            let page = list(View::FollowUps, i..i + 1);
            assert_eq!(page.more, i < 5);
            let row = &page.rows[0];
            assert_eq!(format!("{}/{}", row.account_id, row.thread_id), key);
            let f = row.follow_up.as_ref().unwrap();
            if row.thread_id == "a" {
                assert_eq!(row.at, 2);
                assert_eq!(f.draft_id, "a");
                assert_eq!(f.recipient.as_deref(), Some("one@example.test"));
                assert_eq!(f.count, 3);
            } else {
                assert_eq!(f.recipient, None);
            }
        }
        let due = list(View::Reminders, 0..10).rows;
        assert_eq!(due.len(), 4);
        assert_eq!(due[0].thread_id, "b");
        assert_eq!(due[2].follow_up.as_ref().unwrap().count, 3);
        let ordinary = serde_json::to_value(&list(View::All, 0..1).rows[0]).unwrap();
        assert!(ordinary.get("followUp").is_none());
    }

    #[test]
    fn tokenizer_failure_preserves_results_and_does_not_swallow_cancellation() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = store(&dir);
        let mail = spoke_model::Message {
            id: "note".into(),
            thread_id: "quote".into(),
            internet_id: "note@example.test".into(),
            account_id: "work".into(),
            body: "A local estimate".into(),
            folder: "inbox".into(),
            ..Default::default()
        };
        app.mailbox_mut("work")
            .unwrap()
            .apply(
                &spoke_model::Page {
                    messages: vec![mail],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let readers = app.inbox_readers().unwrap();
        let pages = readers.pages().unwrap();
        let search = |cancel| pages.list(None, View::Inbox, "estimate", 0, 0..10, cancel);
        let mut expected = search(Arc::default()).unwrap();
        assert!(expected.rows[0].search_match.take().is_some());
        pages
            .mailbox("work")
            .unwrap()
            .db
            .execute_batch("PRAGMA query_only=OFF; DROP TABLE temp.terms; PRAGMA query_only=ON;")
            .unwrap();
        let actual = search(Arc::default()).unwrap();
        assert_eq!(actual.rows, expected.rows);
        assert_eq!(actual.more, expected.more);
        assert_eq!(actual.incomplete, expected.incomplete);
        assert!(matches!(
            search(Arc::new(true.into())),
            Err(Error::Cancelled)
        ));
    }

    #[test]
    fn readers_hold_ownership_and_reopen_after_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = store(&dir);
        let readers = app.inbox_readers().unwrap();
        app.mailbox("work").unwrap().set("marker", &7).unwrap();
        drop(app);
        assert!(Store::open(dir.path(), &[13; 32]).is_err());
        drop(readers);
        let mut app = Store::open(dir.path(), &[13; 32]).unwrap();
        let readers = app.inbox_readers().unwrap();
        assert_eq!(
            readers
                .pages()
                .unwrap()
                .mailbox("work")
                .unwrap()
                .get::<i64>("marker")
                .unwrap(),
            Some(7)
        );
        let path = app.path(&app.mailbox("work").unwrap().generation).unwrap();
        app.remove("work", false).unwrap();
        assert!(!path.exists());
        assert!(matches!(
            readers.threads().unwrap().mailbox("work"),
            Err(Error::WrongAccount)
        ));
    }
}
