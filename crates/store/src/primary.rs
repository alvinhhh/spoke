//! An approved rename changes the address of the same provider subject. The
//! mailbox transaction is authoritative. A short journal repairs the catalog
//! if the app exits between the two independently encrypted databases.
use super::*;
use serde::Deserialize;

const HISTORY: &str = "formerPrimaries";
const APPROVED: &str = "approvedPrimary";

#[derive(Serialize, Deserialize)]
struct Primary {
    previous: String,
    email: String,
}

impl Mailbox {
    /// Last approval time for former addresses, never a grant to send as one.
    pub fn prior_primaries(&self) -> Result<BTreeMap<String, i64>> {
        Ok(self.get(HISTORY)?.unwrap_or_default())
    }

    /// Graph can have separate Inbox and Sent copies. A Message-ID alone
    /// comes from the sender and does not establish authorship.
    pub fn sent_copy(&self, mail: &spoke_model::Message) -> Result<bool> {
        if mail.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let gmail = self.account.provider == spoke_model::Provider::Gmail;
        if mail.folder == "sent" || (gmail && mail.labels.iter().any(|label| label == "SENT")) {
            return Ok(true);
        }
        if mail.internet_id.trim().is_empty() {
            return Ok(false);
        }
        let mut stmt = self.db.prepare_cached(
            "SELECT payload FROM messages WHERE internet_id=?1 AND uid<>?2 AND subject=?3
             AND (folder='sent' OR (?4 AND EXISTS(SELECT 1 FROM json_each(messages.labels) WHERE value='SENT')))
             LIMIT 8",
        )?;
        let mut rows = stmt.query(params![mail.internet_id, mail.id, mail.subject, gmail])?;
        while let Some(row) = rows.next()? {
            let copy: spoke_model::Message = parse(&row.get::<_, String>(0)?)?;
            // Copies may have different folder times and Bcc visibility.
            if copy.from.eq_ignore_ascii_case(&mail.from)
                && copy.to == mail.to
                && copy.cc == mail.cc
                && copy.reply_to == mail.reply_to
            {
                return Ok(true);
            }
        }
        // A confirmed Sent copy can be moved or deleted. Do not use its
        // Message-ID to introduce someone absent from the delivery.
        let delivery: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT a.participants,s.sender FROM attempts a LEFT JOIN attempt_content s USING(internet_id)
                 WHERE a.internet_id=?1 AND a.tid=?2 AND a.confirmed=1",
                params![mail.internet_id, mail.thread_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((participants, sender)) = delivery else {
            return Ok(false);
        };
        let bound = match sender {
            Some(from) => from.eq_ignore_ascii_case(&mail.from),
            None => {
                mail.from.eq_ignore_ascii_case(&self.account.email)
                    || self
                        .prior_primaries()?
                        .contains_key(&mail.from.to_ascii_lowercase())
            }
        };
        if !bound {
            return Ok(false);
        }
        let people: Vec<String> = parse(&participants)?;
        Ok(!people.is_empty()
            && mail.to.iter().chain(&mail.cc).all(|a| {
                a.eq_ignore_ascii_case(&mail.from)
                    || people.iter().any(|p| p.eq_ignore_ascii_case(a))
            }))
    }
}

impl Store {
    /// Call only after a provider subject check and an explicit confirmation.
    /// The caller must hold the mailbox exclusively with no active sync lease.
    /// A new sender never inherits permission to send on the old schedule.
    pub fn change_primary(&mut self, id: &str, previous: &str, email: &str) -> Result<Account> {
        let m = self.mailbox(id)?;
        if m.account.sample || m.account.provider.is_standard() || m.account.email != previous {
            return Err(Error::WrongAccount);
        }
        if email.is_empty()
            || email.chars().any(char::is_control)
            || previous.eq_ignore_ascii_case(email)
        {
            return Err(Error::Invalid);
        }
        if self.iter().any(|other| {
            other.account.id != id
                && other.account.provider == m.account.provider
                && std::iter::once(&other.account.email)
                    .chain(&other.account.aliases)
                    .any(|a| a.eq_ignore_ascii_case(email))
        }) {
            return Err(Error::WrongAccount);
        }
        self.finish_primary(id)?;
        let m = self.mailbox(id)?;
        // Never replace an earlier journal while the catalog still needs it.
        if m.get::<Primary>(APPROVED)?.is_some() {
            return Err(Error::Storage);
        }
        if m.account.email != previous {
            return Err(Error::Conflict);
        }
        let mut history = m.get::<BTreeMap<String, i64>>(HISTORY)?.unwrap_or_default();
        history.insert(
            previous.to_ascii_lowercase(),
            time::OffsetDateTime::now_utc().unix_timestamp(),
        );
        let tx = m.db.unchecked_transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES(?1,?2)",
            params![HISTORY, json(&history)?],
        )?;
        // An abandoned in-flight attempt may have reached the provider.
        tx.execute(
            "UPDATE outbox SET state='uncertain' WHERE state='sending'",
            [],
        )?;
        // A late refusal for the previous sender can no longer requeue a job.
        // Proof that a request was accepted still resolves the attempt.
        tx.execute("UPDATE attempts SET claim=NULL WHERE claim IS NOT NULL", [])?;
        // Never turn uncertain or submitted attempts into new deliveries.
        tx.execute("UPDATE outbox SET state='failed' WHERE state='queued'", [])?;
        tx.execute(
            "UPDATE origins SET sender=?1 WHERE sender=?2 COLLATE NOCASE
             AND NOT EXISTS(SELECT 1 FROM retired WHERE draft=origins.id)",
            params![email, previous],
        )?;
        let next = Primary {
            previous: previous.into(),
            email: email.into(),
        };
        tx.execute(
            "INSERT OR REPLACE INTO settings(k,v) VALUES(?1,?2)",
            params![APPROVED, json(&next)?],
        )?;
        tx.execute(
            "DELETE FROM settings WHERE k IN ('addressChange','gmailSendAs','gmailSenderCheck')",
            [],
        )?;
        tx.commit()?;
        self.finish_primary(id)?;
        Ok(self.mailbox(id)?.account.clone())
    }

    pub(super) fn finish_primary(&mut self, id: &str) -> Result<()> {
        let m = self.mailbox_mut(id)?;
        let Some(next) = m.get::<Primary>(APPROVED)? else {
            return Ok(());
        };
        let profile = &mut m.account;
        if profile.sample || profile.provider.is_standard() {
            return Err(Error::Storage);
        }
        if profile.email == next.previous {
            if profile.name.eq_ignore_ascii_case(&next.previous) {
                profile.name.clone_from(&next.email);
            }
            // A provider may immediately assign the old address to another person.
            profile.aliases.retain(|a| {
                !a.eq_ignore_ascii_case(&next.email) && !a.eq_ignore_ascii_case(&next.previous)
            });
            profile.email = next.email;
        } else if profile.email != next.email {
            return Err(Error::Storage);
        }
        if let Some(readers) = &self.readers {
            readers.change_addresses(&self.mailbox(id)?.account)?;
        }
        // The journal and the active account now agree. A temporary catalog
        // write failure can wait for the next open without blocking other accounts.
        let _ = self.mirror_primary(id);
        Ok(())
    }

    fn mirror_primary(&self, id: &str) -> Result<()> {
        let serialized = json(&self.mailbox(id)?.account)?;
        let changed = self.catalog.execute(
            "UPDATE accounts SET profile=?1 WHERE id=?2",
            params![serialized, id],
        )?;
        if changed != 1 {
            return Err(Error::Storage);
        }
        self.mailbox(id)?.clear(APPROVED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: [u8; 32] = [91; 32];
    const OLD: &str = "alex@northwind.example";
    const NEW: &str = "alex@studio.example";

    fn seeded(path: &Path) -> Store {
        let mut store = Store::open(path, &ROOT).unwrap();
        let mut accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        let mut account = accounts.remove(0);
        account.sample = false;
        store.register(account).unwrap();
        store.set_signature("work", "Studio").unwrap();
        store
    }

    fn verify_recovery(path: &Path) {
        for _ in 0..2 {
            let store = Store::open(path, &ROOT).unwrap();
            let m = store.mailbox("work").unwrap();
            assert_eq!(m.account.email, NEW);
            assert_eq!(m.account.name, "Alex Chen");
            assert_eq!(m.account.signature, "Studio");
            assert_eq!(m.account.aliases, ["studio@northwind.example"]);
            let previous = m.prior_primaries().unwrap();
            assert_eq!(previous.len(), 1);
            assert!(previous[OLD] > 0);
            assert!(m.get::<Primary>(APPROVED).unwrap().is_none());
        }
    }

    #[test]
    fn a_filed_copy_requires_confirmed_delivery_to_these_recipients() {
        let dir = tempfile::tempdir().unwrap();
        let store = seeded(dir.path());
        let m = store.mailbox("work").unwrap();
        let mut mail = spoke_model::Message {
            id: "filed".into(),
            internet_id: "test@spoke.invalid".into(),
            thread_id: "conversation".into(),
            account_id: "work".into(),
            folder: "archive".into(),
            from: OLD.into(),
            to: vec![OLD.into(), "supplier@paper.example".into()],
            ..Default::default()
        };
        m.db.execute(
            "INSERT INTO attempts(internet_id,draft,revision,tid,participants) VALUES(?1,'review',4,?2,?3)",
            params![mail.internet_id, mail.thread_id, json(&["supplier@paper.example"]).unwrap()]
        ).unwrap();
        assert!(!m.sent_copy(&mail).unwrap());
        m.db.execute("UPDATE attempts SET confirmed=1", []).unwrap();
        assert!(m.sent_copy(&mail).unwrap());
        let mut shared = mail.clone();
        shared.from = "team@studio.example".into();
        shared.to.remove(0);
        assert!(!m.sent_copy(&shared).unwrap());
        m.db.execute(
            "INSERT INTO attempt_content VALUES(?1,?2,'test')",
            params![mail.internet_id, shared.from],
        )
        .unwrap();
        assert!(m.sent_copy(&shared).unwrap());
        assert!(!m.sent_copy(&mail).unwrap());
        m.db.execute("DELETE FROM attempt_content", []).unwrap();
        mail.cc.push("other@studio.example".into());
        assert!(!m.sent_copy(&mail).unwrap());
        mail.cc.clear();
        mail.thread_id = "another-thread".into();
        assert!(!m.sent_copy(&mail).unwrap());
        mail.account_id = "personal".into();
        assert_eq!(m.sent_copy(&mail), Err(Error::WrongAccount));
    }

    #[test]
    fn existing_contact_reader_tracks_a_new_primary_address() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = seeded(dir.path());
        let readers = store.inbox_readers().unwrap();
        let contact = || {
            readers
                .threads()
                .unwrap()
                .contact_context("work", "notice")
                .unwrap()
        };
        store
            .mailbox_mut("work")
            .unwrap()
            .apply(
                &spoke_model::Page {
                    messages: vec![spoke_model::Message {
                        account_id: "work".into(),
                        thread_id: "notice".into(),
                        id: "message".into(),
                        internet_id: "notice@studio.example".into(),
                        from: NEW.into(),
                        to: vec![OLD.into()],
                        folder: "inbox".into(),
                        at: 1,
                        ..Default::default()
                    }],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(contact().unwrap().email, NEW);
        store.change_primary("work", OLD, NEW).unwrap();
        assert!(contact().is_none());
    }

    #[test]
    fn interrupted_catalog_write_repairs_exactly_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = seeded(dir.path());
        store
            .catalog
            .execute_batch(
                "CREATE TEMP TRIGGER fail_catalog BEFORE UPDATE ON accounts
             BEGIN SELECT RAISE(ABORT,'injected catalog failure'); END;",
            )
            .unwrap();
        assert_eq!(store.change_primary("work", OLD, NEW).unwrap().email, NEW);
        let m = store.mailbox("work").unwrap();
        assert_eq!(m.account.email, NEW);
        assert_eq!(m.get::<Primary>(APPROVED).unwrap().unwrap().email, NEW);
        assert!(matches!(
            store.change_primary("work", NEW, "third@studio.example"),
            Err(Error::Storage)
        ));
        drop(store);
        verify_recovery(dir.path());
    }

    #[test]
    fn interrupted_journal_removal_does_not_duplicate_aliases() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = seeded(dir.path());
        store.mailbox("work").unwrap().db.execute_batch(
            "CREATE TEMP TRIGGER fail_cleanup BEFORE DELETE ON settings
             WHEN OLD.k='approvedPrimary' BEGIN SELECT RAISE(ABORT,'injected cleanup failure'); END;",
        ).unwrap();
        assert_eq!(store.change_primary("work", OLD, NEW).unwrap().email, NEW);
        drop(store);
        verify_recovery(dir.path());
    }
}
