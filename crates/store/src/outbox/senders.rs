//! Permission to use a From address is separate from account identity.
//! A shared address may be a second connected mailbox, a correspondent,
//! or both. Never add the send-as directory to the account's own addresses.
use super::*;
use spoke_model::Provider;

const DIRECTORY: &str = "gmailSendAs";

#[derive(Serialize, Deserialize)]
struct Directory {
    primary: String,
    verified: Vec<String>,
    checked: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderOptions {
    pub account_id: String,
    pub email: String,
    pub addresses: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_sender: Option<String>,
}

impl SenderOptions {
    pub fn find(&self, address: &str) -> Option<&str> {
        self.addresses
            .iter()
            .find(|a| a.eq_ignore_ascii_case(address))
            .map(String::as_str)
    }
}

pub(super) fn link_copy(db: &Connection, source: &str, copy: &str, now: i64) -> Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO draft_sources(copy,source)
        SELECT ?1,?2 UNION ALL SELECT ?1,source FROM draft_sources WHERE copy=?2",
        params![copy, source],
    )?;
    remember_sources(db, copy, now)
}

/// link_copy stores every ancestor, even after an intermediate draft is
/// discarded. For delivery evidence also include their other descendants.
/// Keep the links themselves directional for provider draft ownership.
/// The argument is a SQL column or parameter, never a draft ID.
pub(super) fn family(id: &'static str) -> String {
    format!(
        "WITH ancestors(id) AS (SELECT {id} UNION ALL SELECT source FROM draft_sources WHERE copy={id})
         SELECT id FROM ancestors UNION ALL SELECT copy FROM draft_sources WHERE source IN ancestors"
    )
}

/// A second worker must not race a live submission, even if the provider's
/// Sent index is still empty. Also catch old queues and retries that missed
/// the confirmation while they had a lease. Leave other due work eligible.
pub(super) fn hold_duplicates(db: &Connection, owner: &str, now: i64) -> Result<()> {
    db.execute(
        &format!(
            "UPDATE outbox SET state='failed'
             WHERE state='queued' AND owner IN (?1,'separate:'||?1) AND due<=?2 AND EXISTS (
                SELECT 1 FROM attempts a JOIN attempt_content c USING(internet_id)
                JOIN attempt_content pending ON pending.internet_id=outbox.internet_id
                LEFT JOIN outbox other ON other.internet_id=a.internet_id
                WHERE a.draft IN ({}) AND a.draft<>outbox.id AND c.content=pending.content
                AND (a.sent_at IS NOT NULL OR other.state IN ('sending','uncertain'))
             )",
            family("outbox.id")
        ),
        params![owner, now],
    )?;
    Ok(())
}

/// Any member of the family can acquire a provider draft while another
/// one waits offline. Remember possible sends without changing ownership.
pub(super) fn remember_sources(db: &Connection, copy: &str, now: i64) -> Result<()> {
    let mut query = db.prepare_cached(&format!(
        "SELECT s.draft FROM draft_copies s JOIN drafts d ON d.id=s.draft
         WHERE s.draft<>?1 AND s.draft IN ({})
           AND (d.remote IS NOT NULL OR s.busy<>0 OR s.doubt<>0)",
        family("?1")
    ))?;
    let sources = query.query_map([copy], |row| row.get::<_, String>(0))?;
    for source in sources {
        evidence::expect(db, &source?, now)?;
    }
    Ok(())
}

/// The envelope and content of an earlier submission are independent
/// of the new draft's ID, From address, schedule and reminder.
pub(super) fn matching_sources(
    db: &Connection,
    d: &Draft,
    sent: bool,
    mut history: Option<&mut checks::History>,
) -> Result<Vec<(String, String, i64)>> {
    let mut statement = db.prepare_cached(&format!(
        "SELECT s.content,a.internet_id,s.sender,coalesce(w.first_pickup,a.started),h.cursor FROM attempts a
        JOIN attempt_content s USING(internet_id)
        LEFT JOIN delivery_windows w USING(internet_id)
        LEFT JOIN gmail_send_history h USING(internet_id)
        WHERE a.draft IN ({}) AND (a.draft<>?1 OR (a.revision>=0 AND EXISTS (
              SELECT 1 FROM origins o WHERE o.id=?1 AND o.sender<>s.sender COLLATE NOCASE)))
        AND a.started IS NOT NULL AND (a.sent_at IS NOT NULL)=?2
        ORDER BY a.started DESC,a.internet_id",
        family("?1")
    ))?;
    let mut rows = statement.query(params![d.id, sent])?;
    let mut content = None;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let expected: String = row.get(0)?;
        if *content.get_or_insert_with(|| fingerprint::of(d)) == expected {
            if let Some(history) = history.as_deref_mut()
                && let Some(cursor) = row.get::<_, Option<String>>(4)?
            {
                history.insert(row.get(1)?, cursor);
            }
            found.push((row.get(1)?, row.get(2)?, row.get(3)?));
        }
    }
    Ok(found)
}

pub(super) fn copy_already_sent(db: &Connection, d: &Draft) -> Result<bool> {
    Ok(separate::matches_group(db, d)? || !matching_sources(db, d, true, None)?.is_empty())
}

impl Mailbox {
    fn gmail_directory(&self) -> Result<Option<Directory>> {
        if self.account.provider != Provider::Gmail || self.account.sample {
            return Ok(None);
        }
        Ok(self
            .get::<Directory>(DIRECTORY)?
            .filter(|d| d.primary.eq_ignore_ascii_case(&self.account.email)))
    }

    pub fn sender_check_due(&self, now: i64) -> Result<bool> {
        Ok(self.account.provider == Provider::Gmail
            && !self.account.sample
            && self.gmail_directory()?.is_none_or(|d| {
                d.checked == 0 || !(0..3600).contains(&now.saturating_sub(d.checked))
            })
            && self
                .get::<i64>("gmailSenderCheck")?
                .is_none_or(|last| !(0..300).contains(&now.saturating_sub(last))))
    }

    /// Cache a complete directory for this mailbox. The provider adapter
    /// checks the list again before writing any non-primary From address.
    pub fn set_gmail_senders(
        &self,
        primary: &str,
        verified: Vec<String>,
        checked: i64,
    ) -> Result<bool> {
        if self.account.sample
            || self.account.provider != Provider::Gmail
            || !self.account.email.eq_ignore_ascii_case(primary)
        {
            return Err(Error::WrongAccount);
        }
        let mut seen = std::collections::BTreeSet::from([primary.to_ascii_lowercase()]);
        if verified.len() > 255
            || verified.iter().any(|a| {
                a.len() > 254
                    || !a.bytes().all(|b| b.is_ascii_graphic())
                    || address::strict(a)
                        .is_none_or(|list| list.len() != 1 || !list[0].eq_ignore_ascii_case(a))
                    || !seen.insert(a.to_ascii_lowercase())
            })
        {
            return Err(Error::Invalid);
        }
        let previous = self.gmail_directory()?;
        let changed = previous.as_ref().is_none_or(|d| d.verified != verified);
        self.set(
            DIRECTORY,
            &Directory {
                primary: self.account.email.clone(),
                verified,
                checked,
            },
        )?;
        Ok(changed)
    }

    /// A write-time check can discover revocation before the next directory poll.
    pub fn revoke_gmail_sender(&self, job: &Delivery) -> Result<()> {
        if job.generation != self.generation || job.draft.account_id != self.account.id {
            return Err(Error::WrongAccount);
        }
        let sender = &job.sender;
        if let Some(mut d) = self.gmail_directory()? {
            d.verified.retain(|a| !a.eq_ignore_ascii_case(sender));
            d.checked = 0;
            self.set(DIRECTORY, &d)?;
        }
        Ok(())
    }

    pub fn sender_options(&self, draft_id: Option<&str>) -> Result<SenderOptions> {
        let mut addresses = vec![self.account.email.clone()];
        if self.account.sample {
            addresses.extend(self.account.aliases.iter().cloned());
        } else if let Some(d) = self.gmail_directory()? {
            addresses.extend(d.verified);
        }
        let mut options = SenderOptions {
            account_id: self.account.id.clone(),
            email: self.account.email.clone(),
            addresses,
            previous_sender: None,
        };
        if self.account.provider == Provider::Gmail
            && !self.account.sample
            && let Some(id) = draft_id
        {
            // Do not expose old identities as candidates for new mail. A
            // revoked draft stays editable only under its own stored sender.
            let prior: Option<String> = self
                .db
                .query_row(
                    "SELECT o.sender FROM origins o JOIN drafts d ON d.id=o.id
                 WHERE o.id=?1 AND d.conflict<>3 AND o.id NOT IN (SELECT draft FROM retired)",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            options.previous_sender = prior.filter(|s| options.find(s).is_none());
        }
        Ok(options)
    }

    pub(super) fn canonical_sender(&self, address: &str) -> Result<String> {
        if let Some(own) = self.own_address(address) {
            return Ok(own.to_owned());
        }
        self.sender_options(None)?
            .find(address)
            .map(str::to_owned)
            .ok_or(Error::WrongAccount)
    }
}
