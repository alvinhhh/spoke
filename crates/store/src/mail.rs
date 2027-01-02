use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spoke_model::{Attachment, CachedRevision, Message, Page};
use std::collections::{BTreeSet, HashMap};

mod pictures;
pub use pictures::{PictureContext, PictureLayout, PictureSource};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub account_id: String,
    pub thread_id: String,
    pub sender: String,
    pub subject: String,
    pub preview: String,
    pub at: i64,
    pub unread: bool,
    pub starred: bool,
    pub count: u32,
    pub has_attachments: bool,
    #[serde(default)]
    pub has_draft: bool,
    pub category: String,
    pub reason: String,
    pub folder: String,
    /// The newest message can be in Sent while a reply is still in the inbox.
    #[serde(default)]
    pub in_inbox: bool,
    /// Only a live Inbox listing may supply a session-local delivery order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_arrival: Option<u64>,
    /// A delivery in the same mailbox and second may be on a later page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_through: Option<u64>,
    /// A Gmail search may precede history. Acknowledge this order when
    /// visible, but wait for a confirmed delivery before breaking a tie.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox_candidate: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_match: Option<SearchMatch>,
    /// This conversation matched only through the local word model. Keep
    /// the label even if no safe passage can be shown.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub related: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<crate::follow_up::FollowUp>,
}
/// Only the reader needs file versions and web links. Keep these out of provider
/// payloads, message identity, suggestions and shared context.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReaderMessage {
    #[serde(flatten)]
    pub message: Message,
    /// The text and attribution displayed when the reader was opened.
    pub content_version: String,
    /// Set by the composer for the latest non-draft in a thread response.
    pub can_reply_all: bool,
    /// Present on the message that Reply and Forward would use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compose_version: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attachment_info: Vec<Option<AttachmentInfo>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub web_links: Vec<links::WebLink>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub formatted_links: Vec<links::FormattedLink>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pictures: Option<PictureLayout>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_html_refresh: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub can_request_html: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub html_refresh_issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format_sender: Option<String>,
}

impl ReaderMessage {
    /// Provider revisions can stay the same when a cached body is replaced.
    /// Keep this local to the reader so a summary needs no second copy of the body.
    pub fn content_version(mail: &Message) -> Result<String> {
        let mut hash = Sha256::new();
        // Leave cached versions of messages without an app declaration intact.
        if let Some(app) = mail.sent_with {
            hash.update(json(&app)?);
        }
        if let Some(html) = &mail.reader_html {
            hash.update(json(html)?);
            hash.update(json(&mail.html_targets)?);
        }
        hash.update(json(&(
            &mail.account_id,
            &mail.thread_id,
            &mail.id,
            &mail.from,
            &mail.sender_name,
            &mail.reply_to,
            &mail.subject,
            mail.at,
            mail.auto_submitted,
            mail.labels.iter().any(|s| s == "spoke:body-unavailable"),
        ))?);
        hash.update(mail.body.as_bytes());
        Ok(format!("{:x}", hash.finalize()))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    pub bytes: i64,
    pub version: String,
    pub can_preview_text: bool,
}

// A provider can replace an attachment without changing its name, MIME type
// or length. A flag or folder change alone must not interrupt a save.
fn file_version(
    account: &str,
    position: usize,
    file: &Attachment,
    data: &[u8],
) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    hash.update(json(&(account, position, &file.name, &file.mime))?);
    hash.update(data);
    Ok(hash.finalize().into())
}

fn thread_id(db: &Connection, m: &Message) -> Result<String> {
    if !m.thread_id.is_empty() {
        return Ok(m.thread_id.clone());
    }
    // References stay inside this mailbox. Never merge on a subject alone.
    let mut root = m.references.first().filter(|id| !id.is_empty());
    for reference in std::iter::once(&m.in_reply_to).chain(m.references.iter().rev()) {
        if reference.is_empty() {
            continue;
        }
        // Folder copies may share a Message-ID. Only follow it if all copies
        // agree on the conversation, including when using the root as a fallback.
        let mut lookup =
            db.prepare_cached("SELECT DISTINCT tid FROM messages WHERE internet_id=?1 LIMIT 2")?;
        let mut rows = lookup.query([reference])?;
        let Some(row) = rows.next()? else {
            continue;
        };
        let tid: String = row.get(0)?;
        if rows.next()?.is_none() {
            return Ok(tid);
        }
        if root == Some(reference) {
            root = None;
        }
    }
    Ok(root
        .unwrap_or(if m.internet_id.is_empty() {
            &m.id
        } else {
            &m.internet_id
        })
        .clone())
}

mod links;
pub(crate) mod preview;
mod text_attachment;
pub(crate) use preview::draft_excerpt;

pub(crate) const PREVIEW_VERSION: i64 = 1;

fn preview_from_payload(payload: &str) -> serde_json::Result<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Content {
        #[serde(default)]
        body: String,
        #[serde(default)]
        body_runs: Vec<spoke_model::BodyRun>,
    }
    let content: Content = serde_json::from_str(payload)?;
    Ok(preview::message_snippet(&content.body, &content.body_runs))
}

fn classify(m: &Message) -> (&'static str, &'static str) {
    if m.labels.iter().any(|v| {
        matches!(
            v.to_lowercase().as_str(),
            "newsletter" | "category_promotions" | "newsletters"
        )
    }) || m.body.to_lowercase().contains("unsubscribe")
    {
        ("newsletters", "Newsletter label or unsubscribe link")
    } else if m.folder == "sent" {
        ("waiting", "You sent the latest message")
    } else if m.starred || m.labels.iter().any(|x| x.eq_ignore_ascii_case("important")) {
        ("important", "Flagged or marked important")
    } else if m
        .body
        .split_whitespace()
        .any(|word| word.contains('?') && !preview::link(word))
    {
        ("needsReply", "The latest message contains a question")
    } else {
        ("other", "No matching rule")
    }
}
pub(crate) fn insert(
    db: &Connection,
    account: &Account,
    m: &Message,
    old: Option<&Message>,
) -> Result<String> {
    Ok(store_message(db, account, m, old)?.0)
}

enum InboxInsert {
    None,
    Candidate,
    DeferredArrival,
}

fn store_message(
    db: &Connection,
    account: &Account,
    m: &Message,
    old: Option<&Message>,
) -> Result<(String, InboxInsert)> {
    if m.account_id != account.id {
        return Err(Error::WrongAccount);
    }
    if m.id.is_empty()
        || m.id.len() > 4096
        || m.thread_id.len() > 4096
        || m.body.len() > spoke_model::MAX_BODY_BYTES
        || m.attachments.len() > spoke_model::MAX_ATTACHMENT_COUNT
    {
        return Err(Error::Invalid);
    }
    let mut mail = m.clone();
    // Neither IMAP nor POP3 supplies thread IDs. Keep a conversation stable
    // when an older parent arrives midway through a backfill.
    mail.thread_id = match old {
        Some(prior)
            if account.provider.is_standard()
                && m.thread_id.is_empty()
                && prior.internet_id == m.internet_id =>
        {
            prior.thread_id.clone()
        }
        _ => thread_id(db, m)?,
    };
    let placeholder = mail.labels.iter().any(|l| l == "spoke:body-unavailable");
    // A metadata-only refresh is not evidence that an immutable received
    // message lost its contents. Never restore bytes from a different part.
    let prior = old.filter(|v| {
        v.folder != "drafts"
            && mail.folder != "drafts"
            && (mail.internet_id.is_empty() || v.internet_id == mail.internet_id)
    });
    // Even a message with an empty body may have had Auto-Submitted.
    if placeholder && prior.is_some_and(|m| m.auto_submitted) {
        mail.auto_submitted = true;
    }
    if placeholder && mail.sent_with.is_none() {
        mail.sent_with = prior.and_then(|m| m.sent_with);
    }
    // After the first placeholder, only retained_content can distinguish
    // a complete empty message from one whose headers never arrived.
    let retained = if let Some(v) = prior.filter(|_| placeholder)
        && (!v.labels.iter().any(|l| l == "spoke:body-unavailable")
            || !v.body.is_empty()
            || !v.attachments.is_empty()
            || db
                .prepare_cached("SELECT 1 FROM retained_content WHERE uid=?1")?
                .exists([&mail.id])?)
    {
        Some(v)
    } else {
        None
    };
    if let Some(prior) = retained {
        mail.body.clone_from(&prior.body);
        mail.body_runs.clone_from(&prior.body_runs);
        if mail.attachments.is_empty() {
            mail.attachments.clone_from(&prior.attachments);
        }
        if mail.attachments == prior.attachments {
            mail.body_images.clone_from(&prior.body_images);
            mail.images_scanned = prior.images_scanned;
            mail.reader_html.clone_from(&prior.reader_html);
            mail.html_targets.clone_from(&prior.html_targets);
            mail.html_version = prior.html_version;
            mail.html_deferred = prior.html_deferred;
        }
        mail.from.clone_from(&prior.from);
        mail.to.clone_from(&prior.to);
        mail.cc.clone_from(&prior.cc);
        mail.sender_name.clone_from(&prior.sender_name);
        mail.reply_to.clone_from(&prior.reply_to);
        mail.subject.clone_from(&prior.subject);
        mail.remote_images = prior.remote_images;
        mail.suspected_trackers = prior.suspected_trackers;
        mail.receipt_requested = prior.receipt_requested;
        mail.internet_id.clone_from(&prior.internet_id);
        mail.in_reply_to.clone_from(&prior.in_reply_to);
        mail.references.clone_from(&prior.references);
        mail.thread_id.clone_from(&prior.thread_id);
        if mail.at <= 0 {
            mail.at = prior.at;
        }
    }
    outbox::local_sent::restore_blind_recipients(db, account, &mut mail, prior)?;
    if account.provider == spoke_model::Provider::Pop3
        && let Some(prior) = prior.or_else(|| {
            old.filter(|v| {
                v.id == mail.id
                    && v.account_id == mail.account_id
                    && v.folder != "drafts"
                    && mail.folder != "drafts"
                    && v.internet_id.is_empty()
                    && v.labels.iter().any(|l| l == "spoke:body-unavailable")
            })
        })
    {
        // POP3 only gives us a UIDL. Preserve local flags even if a partial
        // message first acquires a Message-ID during this download. This
        // exception does not allow old content or attachments to be reused.
        mail.folder.clone_from(&prior.folder);
        mail.starred = prior.starred;
        mail.unread = prior.unread;
        let unavailable = mail.labels.iter().any(|l| l == "spoke:body-unavailable");
        mail.labels.clone_from(&prior.labels);
        mail.labels.retain(|l| l != "spoke:body-unavailable");
        if unavailable {
            mail.labels.push("spoke:body-unavailable".into());
        }
    }
    operations::overlay(db, &mut mail)?;
    // Same-revision metadata and explicit placeholders may omit bytes.
    // A complete new revision can replace a matching file with an empty one.
    let file_source = prior.filter(|v| placeholder || v.revision == mail.revision);
    let mut data = Vec::new();
    for (index, item) in mail.attachments.iter_mut().enumerate() {
        let bytes = if item.data.is_empty()
            && file_source
                .and_then(|v| v.attachments.get(index))
                .is_some_and(|a| a.name == item.name && a.mime == item.mime)
        {
            db.prepare_cached("SELECT data FROM files WHERE uid=?1 AND position=?2")?
                .query_row(params![mail.id, index as i64], |r| r.get::<_, Vec<u8>>(0))?
        } else {
            STANDARD
                .decode(std::mem::take(&mut item.data))
                .map_err(|_| Error::Invalid)?
        };
        data.push(bytes);
    }
    let preview = preview::message_snippet(&mail.body, &mail.body_runs);
    let sender = if mail.sender_name.trim().is_empty() {
        &mail.from
    } else {
        &mail.sender_name
    };
    // A replacement clears the version in the same statement that changes
    // the preview. Stamp it in this transaction, after any legacy triggers.
    let (rid, version): (i64, i64) = db.prepare_cached(
        "INSERT INTO messages(
            uid,tid,sent_at,internet_id,sender,subject,preview,folder,unread,
            starred,has_files,labels,payload,preview_version)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
         ON CONFLICT(uid) DO UPDATE SET
            tid=excluded.tid,sent_at=excluded.sent_at,internet_id=excluded.internet_id,
            sender=excluded.sender,subject=excluded.subject,preview=excluded.preview,preview_version=0,
            folder=excluded.folder,unread=excluded.unread,starred=excluded.starred,
            has_files=excluded.has_files,labels=excluded.labels,payload=excluded.payload
         RETURNING rowid,preview_version",
    )?.query_row(
        params![
            mail.id,mail.thread_id,mail.at,mail.internet_id,sender,mail.subject,preview,
            mail.folder,mail.unread,mail.starred,!data.is_empty(),json(&mail.labels)?,
            json(&mail)?,PREVIEW_VERSION,
        ],
        |row| Ok((row.get(0)?,row.get(1)?)),
    )?;
    if version != PREVIEW_VERSION {
        db.prepare_cached("UPDATE messages SET preview_version=?1 WHERE rowid=?2")?
            .execute(params![PREVIEW_VERSION, rid])?;
    }
    if !placeholder && old.is_none_or(|m| m.labels.iter().any(|l| l == "spoke:body-unavailable")) {
        crate::rules::observe(db, &mail)?;
    }
    // A metadata refresh can retain the original layout without carrying
    // the embedded bytes again. Never reuse them across a replacement.
    mail.embedded_images.retain_referenced(&mail.body_images);
    let keep_pictures = mail.embedded_images.byte_len() == 0
        && mail
            .body_images
            .iter()
            .any(|p| p.source.embedded_position().is_some())
        && file_source.is_some_and(|prior| {
            prior.body_images == mail.body_images && prior.reader_html == mail.reader_html
        });
    if keep_pictures {
        db.prepare_cached("DELETE FROM files WHERE uid=?1 AND position<?2")?
            .execute(params![mail.id, spoke_model::EMBEDDED_IMAGE_START as i64])?;
    } else {
        db.prepare_cached("DELETE FROM files WHERE uid=?1")?
            .execute([&mail.id])?;
    }
    let save_file = |idx: usize, bytes: &[u8], version: &[u8]| -> Result<()> {
        let idx = idx as i64;
        db.prepare_cached("INSERT INTO files VALUES(?1,?2,?3)")?
            .execute(params![mail.id, idx, bytes])?;
        db.prepare_cached("INSERT INTO file_versions(uid,position,version) VALUES(?1,?2,?3)")?
            .execute(params![mail.id, idx, version])?;
        Ok(())
    };
    for (idx, bytes) in data.into_iter().enumerate() {
        let version = file_version(&account.id, idx, &mail.attachments[idx], &bytes)?;
        save_file(idx, &bytes, &version)?;
    }
    for (idx, bytes) in mail.embedded_images.iter() {
        save_file(idx, bytes, &Sha256::digest(bytes))?;
    }
    db.prepare_cached("INSERT OR REPLACE INTO search(rowid,sender,recipients,subject,body,filename) VALUES(?1,?2,?3,?4,?5,?6)")?
        .execute(params![rid,format!("{} {}",mail.from,sender),format!("{} {}",mail.to.join(" "),mail.cc.join(" ")),mail.subject,mail.body,mail.attachments.iter().map(|a|a.name.as_str()).collect::<Vec<_>>().join(" ")])?;
    let deferred_arrival = if old.is_none() {
        // Progress from an ID to metadata is still a failed body read.
        // Preserve the original deadline and attempt count across queues.
        if placeholder {
            db.prepare_cached(
                "INSERT OR IGNORE INTO recheck(uid,retry_after,failures)
                 SELECT uid,retry_after,failures FROM deferred_reads WHERE uid=?1",
            )?
            .execute([&mail.id])?;
        }
        db.prepare_cached("DELETE FROM deferred_reads WHERE uid=?1 RETURNING arrival")?
            .query_row([&mail.id], |row| row.get::<_, bool>(0))
            .optional()?
            .unwrap_or(false)
    } else {
        false
    };
    if placeholder {
        if old.is_some() && prior.is_none() {
            // Drafts are mutable. A replacement or a different message at
            // the same provider ID cannot inherit any evidence about text.
            db.prepare_cached("DELETE FROM missing_content WHERE uid=?1")?
                .execute([&mail.id])?;
        }
        db.prepare_cached("INSERT OR IGNORE INTO recheck(uid) VALUES(?1)")?
            .execute([&mail.id])?;
        db.prepare_cached("INSERT OR IGNORE INTO missing_content(uid) VALUES(?1)")?
            .execute([&mail.id])?;
        if retained.is_some() {
            db.prepare_cached("INSERT OR IGNORE INTO retained_content(uid) VALUES(?1)")?
                .execute([&mail.id])?;
        }
        if let Some(before) = prior.filter(|v| {
            !v.internet_id.is_empty()
                && v.internet_id == mail.internet_id
                && v.revision != mail.revision
                && v.thread_id == mail.thread_id
                && v.from == mail.from
                && v.subject == mail.subject
                && v.at == mail.at
                && v.to == mail.to
                && v.cc == mail.cc
                && v.labels.iter().any(|l| l == "spoke:body-unavailable")
        }) {
            // Provider revisions also change on read, star and folder
            // updates. Carry the hit only from the exact prior revision.
            db.prepare_cached(
                "UPDATE provider_matches SET revision=?3 WHERE uid=?1 AND revision=?2",
            )?
            .execute(params![mail.id, before.revision, mail.revision])?;
        }
    } else if old.is_some() {
        db.prepare_cached("DELETE FROM recheck WHERE uid=?1")?
            .execute([&mail.id])?;
        db.prepare_cached("DELETE FROM missing_content WHERE uid=?1")?
            .execute([&mail.id])?;
    }
    let incoming = old.is_none()
        && mail.folder == "inbox"
        && !(account.provider == spoke_model::Provider::Gmail
            && mail.labels.iter().any(|l| l == "SENT"))
        && !mail.from.eq_ignore_ascii_case(&account.email)
        && !account
            .aliases
            .iter()
            .any(|x| x.eq_ignore_ascii_case(&mail.from));
    if incoming
        && db
            .prepare_cached(
                "UPDATE threads SET snooze=0 WHERE tid=?1 AND snooze<>0 AND sent_at<=?2",
            )?
            .execute(params![mail.thread_id, mail.at])?
            > 0
    {
        db.prepare_cached("UPDATE changes SET undone=undone|1 WHERE uid IS NULL AND tid=?1")?
            .execute([&mail.thread_id])?;
    }
    if !outbox::local_sent::local(account, &mail.id) {
        outbox::observe(db, account, &mail)?;
    }
    let insert = match (incoming, deferred_arrival) {
        (false, _) => InboxInsert::None,
        (true, true) => InboxInsert::DeferredArrival,
        (true, false) => InboxInsert::Candidate,
    };
    Ok((mail.thread_id, insert))
}
pub(crate) fn rebuild(db: &Connection, tid: &str) -> Result<()> {
    let latest:Option<(i64,String)>=db.prepare_cached("SELECT rowid,payload FROM messages WHERE tid=?1 ORDER BY folder='drafts',sent_at DESC,uid DESC LIMIT 1")?
        .query_row([tid],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((rid, raw)) = latest else {
        db.execute("DELETE FROM threads WHERE tid=?1", [tid])?;
        return Ok(());
    };
    let m: Message = parse(&raw)?;
    let (category, reason) = classify(&m);
    db.prepare_cached("INSERT INTO threads(tid,newest,sent_at,total,unread,starred,has_files,inbox,sent,trash,category,reason)
        SELECT ?1,?2,?3,count(*),max(unread),max(starred),max(has_files),max(folder='inbox'),max(folder='sent'),max(folder='trash'),?4,?5 FROM messages WHERE tid=?1
        AND (folder<>'drafts' OR rowid=?2)
        ON CONFLICT(tid) DO UPDATE SET newest=?2,sent_at=?3,total=excluded.total,unread=excluded.unread,starred=excluded.starred,
        has_files=excluded.has_files,inbox=excluded.inbox,sent=excluded.sent,trash=excluded.trash,category=?4,reason=?5")?
        .execute(params![tid,rid,m.at,category,reason])?;
    Ok(())
}
// Only a sync page changes search coverage. Import and provider-search
// checkpoints may update the cache while a separate sync is still in flight.
type Supersedes<'a> = &'a dyn Fn(&str, &str) -> bool;

struct ObservedInbox<'a> {
    qualifies: &'a dyn Fn(&Message) -> bool,
    entries: &'a mut Vec<InboxDelivery>,
}

pub struct InboxChanges {
    pub threads: Vec<String>,
    pub arrivals: Vec<InboxDelivery>,
}

pub struct InboxDelivery {
    pub id: String,
    pub thread_id: String,
    pub at: i64,
    pub confirmed_by_history: bool,
}

enum PageSource<'a> {
    Import(Option<(&'a str, &'a str)>),
    Repair(ObservedInbox<'a>),
    Search {
        checkpoint: &'a str,
        append: bool,
        arrivals: ObservedInbox<'a>,
    },
    Sync {
        cursor: &'a str,
        complete: bool,
        arrivals: Option<ObservedInbox<'a>>,
    },
    Imap {
        cursor: &'a str,
        folders: Option<&'a [String]>,
        supersedes: Option<Supersedes<'a>>,
        same_generation: &'a dyn Fn(&str) -> Option<bool>,
    },
}

fn cached_revision(
    row: &rusqlite::Row<'_>,
    account: &Account,
    revision: String,
) -> Result<CachedRevision> {
    let mut labels: Vec<String> = parse(&row.get::<_, String>(6)?)?;
    labels.sort_unstable();
    Ok(CachedRevision {
        account_id: account.id.clone(),
        id: row.get(0)?,
        thread_id: row.get(1)?,
        at: row.get(2)?,
        folder: row.get(3)?,
        unread: row.get(4)?,
        starred: row.get(5)?,
        labels,
        revision,
    })
}

// Use the same test before the GET and under the cursor transaction. Probe
// recheck before touching payloads, and check file positions without loading blobs.
// Complete Graph copies from the first formatted reader can still be verified.
// An outdated layout is recovered on open, not by downloading the mailbox again.
fn listing_rechecks(
    db: &Connection,
    account: &Account,
    ids: &[&str],
) -> Result<HashMap<String, CachedRevision>> {
    let mut cached = HashMap::new();
    if account.provider.is_standard() || ids.is_empty() {
        return Ok(cached);
    }
    let graph = account.provider == spoke_model::Provider::Graph;
    let mut stmt = db.prepare_cached(
        "SELECT m.uid,m.tid,m.sent_at,m.folder,m.unread,m.starred,m.labels,
                json_extract(m.payload,'$.revision')
         FROM json_each(?1) ids CROSS JOIN recheck r CROSS JOIN messages m
         WHERE r.uid=ids.value AND m.uid=r.uid
           AND m.folder COLLATE NOCASE NOT IN ('','drafts','outbox') AND m.sent_at>0 AND m.tid<>''
           AND NOT EXISTS(SELECT 1 FROM missing_content WHERE uid=m.uid)
           AND NOT EXISTS(SELECT 1 FROM changes WHERE uid=m.uid
                          AND status IN ('pending','applying','checking','failed','lost'))
           AND json_extract(m.payload,'$.accountId')=?2 AND json_extract(m.payload,'$.id')=m.uid
           AND json_extract(m.payload,'$.threadId')=m.tid AND json_extract(m.payload,'$.at')=m.sent_at
           AND json_extract(m.payload,'$.folder')=m.folder AND json_extract(m.payload,'$.labels')=m.labels
           AND json_extract(m.payload,'$.unread')=m.unread AND json_extract(m.payload,'$.starred')=m.starred
           AND json_type(m.payload,'$.revision')='text'
           AND json_type(m.payload,'$.body')='text' AND json_type(m.payload,'$.attachments')='array'
           AND (?3=0 OR (json_type(m.payload,'$.htmlVersion')='integer'
                         AND json_extract(m.payload,'$.htmlVersion') BETWEEN 1 AND ?4
                         AND coalesce(json_type(m.payload,'$.htmlDeferred'),'false')='false'
                         AND json_type(m.payload,'$.bcc')='array' AND json_array_length(m.payload,'$.bcc')=0))
           AND (json_array_length(m.payload,'$.attachments')>0)=m.has_files
           AND NOT EXISTS(SELECT 1 FROM json_each(m.payload,'$.attachments') a
                          WHERE NOT EXISTS(SELECT 1 FROM files WHERE uid=m.uid AND position=a.key))",
    )?;
    let mut rows = stmt.query(params![
        json(&ids)?,
        account.id,
        graph,
        spoke_model::READER_HTML_VERSION
    ])?;
    while let Some(row) = rows.next()? {
        let revision: String = row.get(7)?;
        // Graph changeKeys are opaque. Only Gmail history IDs are numbers.
        if revision.trim().is_empty() || (!graph && !revision.parse::<u64>().is_ok_and(|n| n > 0)) {
            continue;
        }
        let state = cached_revision(row, account, revision)?;
        if state
            .labels
            .iter()
            .any(|s| s == "spoke:body-unavailable" || (!graph && s == "DRAFT"))
        {
            continue;
        }
        cached.insert(state.id.clone(), state);
    }
    Ok(cached)
}

impl Mailbox {
    pub fn listing_rechecks(&self, ids: &[&str]) -> Result<HashMap<String, CachedRevision>> {
        listing_rechecks(&self.db, &self.account, ids)
    }

    /// Record the IDs affected by an expired checkpoint. A subsequent page
    /// clears the IDs it actually covers in the same transaction as its cursor.
    pub fn mark_gap(&self, folder: Option<&str>) -> Result<()> {
        match folder {
            None => self.db.execute(
                "INSERT OR IGNORE INTO recheck(uid) SELECT uid FROM messages WHERE uid NOT GLOB 'smtp-copy:*'",
                [],
            )?,
            Some(folder) => self.db.execute(
                "INSERT OR IGNORE INTO recheck(uid) SELECT uid FROM messages WHERE folder=?1 AND uid NOT GLOB 'smtp-copy:*'",
                [folder],
            )?,
        };
        Ok(())
    }

    /// One lookup at a time keeps missing content from delaying ordinary mail.
    pub fn next_recheck(&self, clock: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT uid,retry_after FROM recheck WHERE retry_after<=?1
                 AND NOT EXISTS(SELECT 1 FROM imap_moves WHERE imap_moves.uid=recheck.uid)
                 UNION ALL
                 SELECT uid,retry_after FROM deferred_reads WHERE retry_after<=?1
                 ORDER BY retry_after,uid LIMIT 1",
                [clock],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Keep newly added mail ahead of both old listing misses and cached
    /// messages that need to be verified after an expired cursor.
    pub fn next_deferred_arrival(&self, clock: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT uid FROM deferred_reads WHERE arrival=1 AND retry_after<=?1
                 ORDER BY retry_after,uid LIMIT 1",
                [clock],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn next_deferred_read(&self, clock: i64) -> Result<Option<String>> {
        Ok(self
            .db
            .query_row(
                "SELECT uid FROM deferred_reads WHERE retry_after<=?1
                 ORDER BY retry_after,uid LIMIT 1",
                [clock],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Reserve before network I/O so a cancelled wake cannot repeatedly
    /// spend its last seconds on the same ID. A short read timing out should
    /// not postpone a normal retry for days once the listing finishes.
    /// Return the attempt number, starting at one, only if the ID was due.
    pub fn start_import_retry(&self, id: &str, clock: i64) -> Result<Option<i64>> {
        Ok(self
            .db
            .query_row(
                "UPDATE deferred_reads SET retry_after=?2 + CASE import_attempts
                WHEN 0 THEN 60 WHEN 1 THEN 300 WHEN 2 THEN 900 ELSE 3600 END,
                import_attempts=import_attempts+1
             WHERE uid=?1 AND retry_after<=?2 RETURNING import_attempts",
                params![id, clock],
                |row| row.get(0),
            )
            .optional()?)
    }

    pub fn defer_recheck(&self, id: &str, until: i64) -> Result<()> {
        self.schedule_recheck(id, until, "SET retry_after=?2 WHERE uid=?1")
    }

    /// One timeout while verifying a good cached copy can mean the connection
    /// just dropped. Give it a prompt retry behind the other new IDs. Bodies
    /// already known to be unreadable use the regular backoff immediately.
    pub fn retry_first_timeout(&self, id: &str, clock: i64) -> Result<bool> {
        Ok(self.db.execute(
            "UPDATE recheck SET retry_after=?2 WHERE uid=?1 AND retry_after=0
             AND NOT EXISTS(SELECT 1 FROM missing_content WHERE uid=?1)",
            params![id, clock],
        )? != 0)
    }

    /// A failed background read waits one hour, doubling up to one week.
    /// A successful read or removal has already retired the ID. A repeated
    /// notification before the deadline must not count as another attempt.
    pub fn postpone_recheck(&self, id: &str, clock: i64) -> Result<()> {
        self.schedule_recheck(
            id,
            clock,
            "SET retry_after=CAST(?2 + min(3600 << failures, 604800) AS INTEGER),
                 failures=min(failures+1, 8) WHERE uid=?1 AND retry_after<=?2",
        )
    }

    fn schedule_recheck(&self, id: &str, time: i64, update: &str) -> Result<()> {
        for table in ["recheck", "deferred_reads"] {
            let sql = format!("UPDATE {table} {update}");
            if self.db.prepare_cached(&sql)?.execute(params![id, time])? != 0 {
                break;
            }
        }
        Ok(())
    }

    /// Commits a complete page and its continuation together. A crash before
    /// commit replays only upserts, never a partially advanced checkpoint.
    pub fn apply(&mut self, page: &Page, checkpoint: Option<(&str, &str)>) -> Result<Vec<String>> {
        self.apply_page(page, PageSource::Import(checkpoint))
    }

    /// A direct read cannot advance a provider cursor or prove a delivery
    /// by itself. Only a saved history event can confirm a new arrival.
    pub fn apply_repair(&mut self, page: &Page) -> Result<InboxChanges> {
        let mut arrivals = Vec::new();
        let threads = self.apply_page(
            page,
            PageSource::Repair(ObservedInbox {
                qualifies: &|_| false,
                entries: &mut arrivals,
            }),
        )?;
        Ok(InboxChanges { threads, arrivals })
    }

    /// Rechecked after a body download, deletion or sync removes the last
    /// placeholder. Unlike a provider result ceiling, this can clear locally.
    pub fn pending_search_hits(&self) -> Result<bool> {
        Ok(self
            .db
            .query_row("SELECT EXISTS(SELECT 1 FROM provider_matches)", [], |row| {
                row.get(0)
            })?)
    }

    /// The current search, its missing-content hits and its continuation
    /// advance together. Only an actual provider page can supply these hits.
    pub fn apply_search(
        &mut self,
        page: &Page,
        checkpoint: &str,
        append: bool,
    ) -> Result<Vec<String>> {
        Ok(self.apply_search_changes(page, checkpoint, append)?.threads)
    }

    /// A search can be the first read of a new Inbox message. Return the
    /// insertions separately so the caller can check the provider's feed.
    pub fn apply_search_changes(
        &mut self,
        page: &Page,
        checkpoint: &str,
        append: bool,
    ) -> Result<InboxChanges> {
        if self.account.sample
            || !matches!(
                self.account.provider,
                spoke_model::Provider::Gmail | spoke_model::Provider::Graph
            )
        {
            return Err(Error::Invalid);
        }
        let mut arrivals = Vec::new();
        let threads = self.apply_page(
            page,
            PageSource::Search {
                checkpoint,
                append,
                arrivals: ObservedInbox {
                    qualifies: &|_| true,
                    entries: &mut arrivals,
                },
            },
        )?;
        Ok(InboxChanges { threads, arrivals })
    }

    /// Resolve a missing MOVE mapping only after seeing possible duplicates.
    pub fn apply_sync(&mut self, page: &Page, state: &str, complete: bool) -> Result<Vec<String>> {
        self.apply_page(
            page,
            PageSource::Sync {
                cursor: state,
                complete,
                arrivals: None,
            },
        )
    }

    /// A folder elsewhere in the account may be inaccessible or backfilling.
    /// Use only destinations fully listed by the IMAP adapter in this pass.
    pub fn apply_imap_page(
        &mut self,
        page: &Page,
        state: &str,
        folders: &[String],
    ) -> Result<Vec<String>> {
        self.apply_imap_inventory(page, state, Some(folders), None, &|_| Some(true))
    }

    /// Keep the live feed's insert decision with the transaction that
    /// observed the old message, including pending local folder changes.
    pub fn apply_inbox_changes(
        &mut self,
        page: &Page,
        state: &str,
        complete: bool,
        qualifies: &dyn Fn(&Message) -> bool,
    ) -> Result<InboxChanges> {
        let mut arrivals = Vec::new();
        let threads = self.apply_page(
            page,
            PageSource::Sync {
                cursor: state,
                complete,
                arrivals: Some(ObservedInbox {
                    qualifies,
                    entries: &mut arrivals,
                }),
            },
        )?;
        Ok(InboxChanges { threads, arrivals })
    }

    /// During a UIDVALIDITY reset the adapter can identify retired UIDs.
    /// A new UID alone never authorizes discarding the old message. A
    /// complete pass covers every folder, so it needs no list of destinations.
    pub fn apply_imap_inventory(
        &mut self,
        page: &Page,
        state: &str,
        folders: Option<&[String]>,
        supersedes: Option<Supersedes<'_>>,
        same_generation: &dyn Fn(&str) -> Option<bool>,
    ) -> Result<Vec<String>> {
        if self.account.provider != spoke_model::Provider::Imap {
            return Err(Error::WrongAccount);
        }
        self.apply_page(
            page,
            PageSource::Imap {
                cursor: state,
                folders,
                supersedes,
                same_generation,
            },
        )
    }

    fn apply_page(&mut self, page: &Page, mut source: PageSource<'_>) -> Result<Vec<String>> {
        #[cfg(feature = "benchmark")]
        let start = std::time::Instant::now();
        let (supersedes, same_generation) = match source {
            PageSource::Imap {
                supersedes,
                same_generation,
                ..
            } => (supersedes, Some(same_generation)),
            _ => (None, None),
        };
        let (checkpoint, covered, end_of_pass, incomplete) = match source {
            PageSource::Import(checkpoint) => (checkpoint, Some(&[][..]), false, None),
            PageSource::Repair(_) => (None, Some(&[][..]), false, None),
            PageSource::Search { checkpoint, .. } => (
                Some(("remoteSearch", checkpoint)),
                Some(&[][..]),
                false,
                None,
            ),
            PageSource::Sync {
                cursor, complete, ..
            } => (
                Some(("sync", cursor)),
                (!complete).then_some(&[][..]),
                complete,
                Some(!complete),
            ),
            // The end of an IMAP listing pass can still leave other folders incomplete.
            PageSource::Imap {
                cursor, folders, ..
            } => (
                Some(("sync", cursor)),
                folders,
                page.next.is_none(),
                Some(folders.is_some()),
            ),
        };
        let imap = self.account.provider == spoke_model::Provider::Imap;
        let tx = self.db.transaction()?;
        let mut touched = BTreeSet::new();
        if matches!(source, PageSource::Sync { .. }) && !page.revalidated.is_empty() {
            let ids: Vec<_> = page.revalidated.iter().map(|m| m.id.as_str()).collect();
            let current = listing_rechecks(&tx, &self.account, &ids)?;
            let mut retire = tx.prepare_cached("DELETE FROM recheck WHERE uid=?1")?;
            for verified in &page.revalidated {
                if current.get(&verified.id) == Some(verified) {
                    retire.execute([&verified.id])?;
                }
            }
        }
        // Queue before applying positive evidence from this page. Keep an
        // older copy searchable, and never reset a scheduled retry on replay.
        for id in &page.deferred {
            if id.is_empty() || id.len() > 4096 {
                return Err(Error::Invalid);
            }
            tx.prepare_cached(
                "INSERT OR IGNORE INTO recheck(uid) SELECT uid FROM messages WHERE uid=?1",
            )?
            .execute([id])?;
            let arrival = matches!(source, PageSource::Sync { .. })
                && self.account.provider == spoke_model::Provider::Gmail
                && page.gmail_added.contains(id);
            tx.prepare_cached(
                "INSERT INTO deferred_reads(uid,arrival)
                 SELECT ?1,?2 WHERE NOT EXISTS(SELECT 1 FROM messages WHERE uid=?1)
                 ON CONFLICT(uid) DO UPDATE SET arrival=1
                 WHERE excluded.arrival=1 AND deferred_reads.arrival=0",
            )?
            .execute(params![id, arrival])?;
        }
        if matches!(checkpoint, Some(("remoteSearch", _)))
            && !matches!(source, PageSource::Search { append: true, .. })
        {
            tx.execute("DELETE FROM provider_matches", [])?;
        }
        // After an expired cursor, the adapter no longer knows which UIDs it
        // delivered. Only retire those marked for recheck once a full pass
        // confirms a new generation and has delivered the replacements.
        let mut retired = Vec::new();
        if let Some(check) = same_generation.filter(|_| covered.is_none()) {
            let mut query = tx.prepare_cached("SELECT uid FROM recheck")?;
            for row in query.query_map([], |r| r.get::<_, String>(0))? {
                let id = row?;
                if check(&id) == Some(false) {
                    retired.push(id);
                }
            }
        }
        let may_merge = |id: &str| same_generation.is_none_or(|check| check(id) == Some(true));
        for id in page.removed.iter().chain(&retired) {
            tx.prepare_cached("DELETE FROM deferred_reads WHERE uid=?1")?
                .execute([id])?;
            // Removing an obsolete UID during a rebuild says nothing about
            // whether a pending MOVE reached its destination.
            if imap && may_merge(id) && operations::moves::missing(&tx, id)? {
                continue;
            }
            let existing: Option<(i64, String)> = tx
                .query_row("SELECT rowid,tid FROM messages WHERE uid=?1", [id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if let Some((rid, tid)) = existing {
                if imap {
                    operations::moves::lost(&tx, id)?;
                } else {
                    operations::removed(&tx, id)?;
                }
                tx.execute("DELETE FROM search WHERE rowid=?1", [rid])?;
                tx.execute("DELETE FROM messages WHERE rowid=?1", [rid])?;
                touched.insert(tid);
            }
        }
        for m in &page.messages {
            if m.account_id != self.account.id {
                return Err(Error::WrongAccount);
            }
            if imap {
                operations::moves::check_identity(&tx, m, &mut touched)?;
                if operations::moves::source(&tx, &m.id, checkpoint.is_none())? {
                    continue;
                }
            }
            outbox::local_sent::adopt(&tx, &self.account, m)?;
            let old = tx
                .prepare_cached("SELECT payload FROM messages WHERE uid=?1")?
                .query_row([&m.id], |r| r.get::<_, String>(0))
                .optional()?
                .map(|text| parse::<Message>(&text))
                .transpose()?;
            if let Some(prior) = &old {
                // Gmail history IDs are monotonically increasing numbers.
                // Graph changeKey is opaque. Graph sync is serialized per account.
                if self.account.provider == spoke_model::Provider::Gmail
                    && let (Ok(earlier), Ok(later)) =
                        (m.revision.parse::<u64>(), prior.revision.parse::<u64>())
                    && earlier < later
                {
                    continue;
                }
                touched.insert(prior.thread_id.clone());
            }
            let (tid, insert) = store_message(&tx, &self.account, m, old.as_ref())?;
            if let PageSource::Sync {
                arrivals: Some(observed),
                ..
            }
            | PageSource::Repair(observed)
            | PageSource::Search {
                arrivals: observed, ..
            } = &mut source
                && match insert {
                    InboxInsert::None => false,
                    InboxInsert::Candidate => (observed.qualifies)(m),
                    InboxInsert::DeferredArrival => true,
                }
            {
                observed.entries.push(InboxDelivery {
                    id: m.id.clone(),
                    thread_id: tid.clone(),
                    at: m.at,
                    confirmed_by_history: matches!(insert, InboxInsert::DeferredArrival),
                });
            }
            touched.insert(tid);
            if matches!(source, PageSource::Search { .. })
                && m.labels.iter().any(|s| s == "spoke:body-unavailable")
            {
                // Loading the content or deleting the message removes the hit
                // through the foreign key to missing_content.
                tx.prepare_cached(
                    "INSERT OR REPLACE INTO provider_matches(uid,revision) VALUES(?1,?2)",
                )?
                .execute(params![m.id, m.revision])?;
            }
            if old.is_none()
                && let Some(replaces) = supersedes
            {
                operations::moves::retire_duplicate(&tx, m, replaces, &mut touched)?;
            }
        }
        if imap && covered.is_none_or(|folders| !folders.is_empty()) {
            operations::moves::finish(&tx, &mut touched, covered, end_of_pass, may_merge)?;
        }
        for tid in &touched {
            rebuild(&tx, tid)?;
        }
        if page
            .messages
            .iter()
            .any(|message| message.folder == "inbox")
        {
            achievements::received(&tx, self.account.sample)?;
        }
        if let Some((k, state)) = checkpoint {
            if !matches!(
                k,
                "cursor" | "sync" | "remoteSearch" | "seeded" | "sampleHistory"
            ) {
                return Err(Error::Invalid);
            }
            let state = if serde_json::from_str::<serde_json::Value>(state).is_ok() {
                state.to_owned()
            } else if k == "cursor" {
                json(&state)?
            } else {
                return Err(Error::Invalid);
            };
            put_setting(&tx, k, &state)?;
        }
        if self.account.provider == spoke_model::Provider::Gmail
            && incomplete.is_some()
            && let Some(id) = page.cursor.as_deref()
            && id.parse::<u64>().is_ok_and(|n| n > 0)
        {
            put_setting(&tx, "gmailHistory", &json(&id)?)?;
        }
        if let Some(incomplete) = incomplete {
            put_setting(&tx, "incomplete", &json(&incomplete)?)?;
        }
        #[cfg(feature = "benchmark")]
        let commit = std::time::Instant::now();
        tx.commit()?;
        #[cfg(feature = "benchmark")]
        crate::benchmark::record(start, commit);
        #[cfg(any(windows, test))]
        if let Some(worker) = &self.checkpoints {
            worker.page_committed();
        }
        Ok(touched.into_iter().collect())
    }
    pub fn thread(&self, tid: &str) -> Result<Vec<Message>> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT payload FROM messages WHERE tid=?1 ORDER BY sent_at,uid")?;
        let mut cursor = stmt.query([tid])?;
        let mut result = vec![];
        while let Some(row) = cursor.next()? {
            result.push(parse(&row.get::<_, String>(0)?)?);
        }
        if result.is_empty() {
            return Err(Error::Unavailable);
        }
        Ok(result)
    }
    pub fn reader_thread(&self, tid: &str) -> Result<Vec<ReaderMessage>> {
        self.thread(tid)?
            .into_iter()
            .map(|message| self.reader_message(message))
            .collect()
    }

    pub fn reader_formatted(&self) -> Result<bool> {
        Ok(self.get("readerFormatted")?.unwrap_or(true))
    }

    pub fn set_reader_formatted(&self, formatted: bool) -> Result<()> {
        self.set("readerFormatted", &formatted)
    }

    pub fn formatted_senders(&self) -> Result<BTreeSet<String>> {
        Ok(self.get("readerFormattedSenders")?.unwrap_or_default())
    }

    pub fn set_formatted_sender(&self, sender: &str, allowed: bool) -> Result<()> {
        let sender = crate::rules::address(sender)?;
        let mut senders = self.formatted_senders()?;
        if allowed {
            senders.insert(sender);
        } else {
            senders.remove(&sender);
        }
        self.set("readerFormattedSenders", &senders)
    }

    /// The placement version can change independently of the provider revision.
    /// Return it while still holding the lock that installed the requested copy.
    pub fn reader_image_version(&self, uid: &str) -> Result<Option<String>> {
        let message = self.message(uid)?;
        if message.body_images.is_empty() {
            return Ok(None);
        }
        let info = self.file_info(&message)?;
        Ok(self
            .picture_layout(&message, &info)?
            .map(|layout| layout.version))
    }

    pub fn record_format_failure(&self, mail: &Message, reason: &str) -> Result<()> {
        let version = ReaderMessage::content_version(mail)?;
        self.db.execute(
            "INSERT INTO format_failures(uid,revision,version,reason) VALUES(?1,?2,?3,?4)
             ON CONFLICT(uid) DO UPDATE SET revision=excluded.revision,version=excluded.version,
             reason=excluded.reason",
            params![mail.id, mail.revision, version, reason],
        )?;
        Ok(())
    }

    pub(crate) fn reader_message(&self, mut message: Message) -> Result<ReaderMessage> {
        let attachment_info = self.file_info(&message)?;
        let pictures = self.picture_layout(&message, &attachment_info)?;
        let content_version = ReaderMessage::content_version(&message)?;
        let available =
            !message.is_unsent() && !message.labels.iter().any(|s| s == "spoke:body-unavailable");
        let legacy = !self.account.sample && message.can_request_html();
        let mut formatted = available && (message.reader_html.is_some() || legacy);
        let mut format_sender = None;
        if formatted && !self.reader_formatted()? {
            let sender = crate::rules::address(&message.from).ok();
            let allowed = self.formatted_senders()?;
            formatted = sender.as_ref().is_some_and(|s| allowed.contains(s));
            if !formatted {
                format_sender = sender;
            }
        }
        if !formatted {
            message.reader_html = None;
        }
        // Compare the text with the original link slots before consuming
        // them for the native link review sheet.
        let needs_html_refresh = formatted && legacy && message.needs_html_refresh();
        let targets = std::mem::take(&mut message.html_targets);
        let formatted_links = if message.reader_html.is_some() {
            links::in_fragment(targets)
        } else {
            Vec::new()
        };
        let html_refresh_issue = if formatted && legacy {
            self.db
                .prepare_cached("SELECT reason FROM format_failures WHERE uid=?1 AND version=?2")?
                .query_row(params![message.id, content_version], |row| row.get(0))
                .optional()?
        } else {
            None
        };
        message.body_images.clear();
        Ok(ReaderMessage {
            html_refresh_issue,
            pictures,
            formatted_links,
            format_sender,
            content_version,
            needs_html_refresh,
            can_request_html: formatted && legacy,
            can_reply_all: false,
            compose_version: None,
            web_links: if message.folder == "drafts"
                || message.labels.iter().any(|s| s == "spoke:body-unavailable")
            {
                vec![]
            } else {
                links::in_body(&message.body)
            },
            message,
            attachment_info,
        })
    }

    pub(crate) fn file_info(&self, message: &Message) -> Result<Vec<Option<AttachmentInfo>>> {
        if message.attachments.is_empty() {
            return Ok(Vec::new());
        }
        // SQLite can read the length of a BLOB without loading its contents.
        // Only old caches lack a stored version. Compute those on demand until
        // the next sync of this message writes its version.
        let mut stmt = self.db.prepare_cached(
            "SELECT f.position,length(f.data),v.version,
                    CASE WHEN v.version IS NULL THEN f.data END
             FROM files f LEFT JOIN file_versions v USING(uid,position)
             WHERE f.uid=?1 ORDER BY f.position",
        )?;
        let mut rows = stmt.query([&message.id])?;
        // A missing cache entry must not hide the letter or shift the next
        // file into this slot. A genuinely empty file still has a version.
        let mut info: Vec<_> = message.attachments.iter().map(|_| None).collect();
        while let Some(row) = rows.next()? {
            let Ok(index) = usize::try_from(row.get::<_, i64>(0)?) else {
                continue;
            };
            let Some(file) = message.attachments.get(index) else {
                continue;
            };
            let version = match row.get::<_, Option<Vec<u8>>>(2)? {
                Some(data) if data.len() == 32 => hex(&data),
                Some(_) => continue,
                None => hex(&file_version(
                    &self.account.id,
                    index,
                    file,
                    &row.get::<_, Vec<u8>>(3)?,
                )?),
            };
            let bytes = row.get(1)?;
            info[index] = Some(AttachmentInfo {
                bytes,
                version,
                can_preview_text: text_attachment::supported(file, bytes),
            });
        }
        Ok(info)
    }

    pub fn attachment(&self, id: &str, index: usize) -> Result<Attachment> {
        self.read_file(id, index, None)
    }

    pub fn selected_attachment(&self, id: &str, index: usize, version: &str) -> Result<Attachment> {
        self.read_file(id, index, Some(version))
    }

    pub fn preview_attachment(&self, id: &str, index: usize, version: &str) -> Result<String> {
        let (item, data) = self.file_bytes(id, index, Some(version), text_attachment::LIMIT)?;
        text_attachment::decode(&item, data)
    }

    fn read_file(&self, id: &str, index: usize, expected: Option<&str>) -> Result<Attachment> {
        let (mut item, data) = self.file_bytes(id, index, expected, i64::MAX)?;
        item.data = STANDARD.encode(data);
        Ok(item)
    }

    fn file_bytes(
        &self,
        id: &str,
        index: usize,
        expected: Option<&str>,
        limit: i64,
    ) -> Result<(Attachment, Vec<u8>)> {
        if index >= spoke_model::EMBEDDED_IMAGE_START {
            return Err(Error::Unavailable);
        }
        // Refuse an oversized preview before copying the blob into memory.
        let (body, data): (String, Option<Vec<u8>>) = self
            .db
            .query_row(
                "SELECT payload,CASE WHEN length(data)<=?3 THEN data END
             FROM messages JOIN files USING(uid) WHERE uid=?1 AND position=?2",
                params![id, index as i64, limit],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(Error::Unavailable)?;
        // Only small files can be offered for preview. A larger replacement
        // means the reader no longer describes what is in the cache.
        let data = data.ok_or(Error::Conflict)?;
        let mut message: Message = parse(&body)?;
        let item = message.attachments.get_mut(index).ok_or(Error::Storage)?;
        if let Some(version) = expected
            && version != hex(&file_version(&self.account.id, index, item, &data)?)
        {
            return Err(Error::Conflict);
        }
        Ok((std::mem::take(item), data))
    }

    pub fn correct(&self, tid: &str, category: Option<&str>) -> Result<()> {
        if let Some(cat) = category
            && !matches!(
                cat,
                "other" | "newsletters" | "waiting" | "important" | "needsReply"
            )
        {
            return Err(Error::Invalid);
        }
        if self.db.execute(
            "UPDATE threads SET corrected=?1 WHERE tid=?2",
            params![category, tid],
        )? == 0
        {
            return Err(Error::Unavailable);
        }
        Ok(())
    }
    pub fn count(&self) -> Result<i64> {
        Ok(self
            .db
            .query_row("SELECT count(*) FROM messages", [], |r| r.get(0))?)
    }
}
impl Mailbox {
    /// Look up a single page by message ID without reading any bodies.
    pub fn cached_inbox_ids(&self, ids: &[&str]) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT m.uid FROM json_each(?1) AS ids CROSS JOIN messages AS m
             WHERE m.uid=ids.value AND m.folder='inbox'",
        )?;
        Ok(stmt
            .query_map([serde_json::to_string(ids)?], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    /// The front of an Inbox and its change feed can cover the same arrivals.
    /// Never let a local edit, a missing body or an unresolved gap count as a hit.
    pub fn inbox_revisions(&self, ids: &[&str]) -> Result<HashMap<String, CachedRevision>> {
        let mut stmt = self.db.prepare_cached(
            "SELECT m.uid,m.tid,m.sent_at,m.folder,m.unread,m.starred,m.labels,json_extract(m.payload,'$.revision')
             FROM json_each(?1) AS ids CROSS JOIN messages AS m
             WHERE m.uid=ids.value AND m.folder='inbox'
               AND NOT EXISTS(SELECT 1 FROM recheck WHERE uid=m.uid)
               AND NOT EXISTS(SELECT 1 FROM missing_content WHERE uid=m.uid)
               AND NOT EXISTS(SELECT 1 FROM changes WHERE uid=m.uid AND status IN ('pending','applying','checking','failed'))",
        )?;
        let mut rows = stmt.query([serde_json::to_string(ids)?])?;
        let mut cached = HashMap::new();
        while let Some(row) = rows.next()? {
            let revision: String = row.get(7)?;
            if !revision.is_empty() {
                let state = cached_revision(row, &self.account, revision)?;
                cached.insert(state.id.clone(), state);
            }
        }
        Ok(cached)
    }

    pub fn contains(&self, tid: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE tid=?1)",
            [tid],
            |r| r.get(0),
        )?)
    }
    // Keep large payloads out of sorts and only fetch them after LIMIT or
    // when a search hit actually needs the fallback. Use the same snapshot.
    pub(crate) fn legacy_preview(&self, rid: i64) -> Result<String> {
        let mut stmt = self
            .db
            .prepare_cached("SELECT payload FROM messages WHERE rowid=?1")?;
        let mut rows = stmt.query([rid])?;
        let row = rows.next()?.ok_or(Error::Storage)?;
        let payload = row.get_ref(0)?.as_str().map_err(|_| Error::Storage)?;
        Ok(preview_from_payload(payload)?)
    }

    /// Only bundled messages are eligible. Derive from the current local body,
    /// so a removed message stays removed and a later edit stays intact.
    pub fn refresh_sample_previews(&mut self, ids: &[&str]) -> Result<()> {
        if !self.account.sample || !self.get::<bool>("seeded")?.unwrap_or(false) {
            return Err(Error::Invalid);
        }
        let tx = self.db.transaction()?;
        for id in ids {
            let Some(payload) = tx
                .query_row("SELECT payload FROM messages WHERE uid=?1", [id], |r| {
                    r.get::<_, String>(0)
                })
                .optional()?
            else {
                continue;
            };
            if tx.execute(
                "UPDATE messages SET preview=?2,preview_version=0
                 WHERE uid=?1 AND (preview<>?2 OR preview_version<>?3)",
                params![id, preview_from_payload(&payload)?, PREVIEW_VERSION],
            )? != 0
            {
                tx.execute(
                    "UPDATE messages SET preview_version=?2 WHERE uid=?1",
                    params![id, PREVIEW_VERSION],
                )?;
            }
        }
        put_setting(&tx, "samplePreviews", "true")?;
        Ok(tx.commit()?)
    }

    pub fn message(&self, id: &str) -> Result<Message> {
        let raw = self
            .db
            .query_row("SELECT payload FROM messages WHERE uid=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .ok_or(Error::Unavailable)?;
        parse(&raw)
    }
}

#[cfg(test)]
mod repair_tests;

#[cfg(test)]
mod checkpoint_tests {
    use super::*;

    fn mailbox(dir: &tempfile::TempDir, imap: bool) -> Store {
        let mut store = Store::open(dir.path(), &[71; 32]).unwrap();
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        let mut work = accounts.into_iter().find(|a| a.id == "work").unwrap();
        work.sample = false;
        if imap {
            work.provider = spoke_model::Provider::Imap;
        }
        store.register(work).unwrap();
        store
    }

    #[test]
    fn a_reused_message_id_cannot_choose_between_conversations() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, true);
        let mailbox = store.mailbox_mut("work").unwrap();
        let parent = Message {
            id: "first".into(),
            account_id: "work".into(),
            internet_id: "<shared@example.test>".into(),
            subject: "Update".into(),
            from: "sender@example.test".into(),
            folder: "inbox".into(),
            ..Default::default()
        };
        let mut reply = Message {
            id: "reply".into(),
            internet_id: "<reply@example.test>".into(),
            in_reply_to: parent.internet_id.clone(),
            references: vec![parent.internet_id.clone()],
            ..parent.clone()
        };
        let other = Message {
            id: "other".into(),
            internet_id: "<other@example.test>".into(),
            ..parent.clone()
        };
        mailbox
            .apply(
                &Page {
                    messages: vec![
                        parent.clone(),
                        Message {
                            id: "copy".into(),
                            folder: "archive".into(),
                            ..parent.clone()
                        },
                        other.clone(),
                    ],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(thread_id(&mailbox.db, &reply).unwrap(), parent.internet_id);

        let conflict = Message {
            id: "conflict".into(),
            in_reply_to: other.internet_id.clone(),
            ..parent
        };
        mailbox
            .apply(
                &Page {
                    messages: vec![conflict],
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(thread_id(&mailbox.db, &reply).unwrap(), reply.internet_id);
        reply.references.insert(0, other.internet_id.clone());
        assert_eq!(thread_id(&mailbox.db, &reply).unwrap(), other.internet_id);
        reply.thread_id = "provider".into();
        assert_eq!(thread_id(&mailbox.db, &reply).unwrap(), "provider");
    }

    #[test]
    fn sample_previews_refresh_atomically_without_reseeding() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path(), &[71; 32]).unwrap();
        let accounts: Vec<Account> =
            serde_json::from_str(include_str!("../../../fixtures/accounts.json")).unwrap();
        store
            .register(accounts.into_iter().find(|a| a.id == "work").unwrap())
            .unwrap();
        let m = store.mailbox_mut("work").unwrap();
        assert!(matches!(
            m.refresh_sample_previews(&["q2"]),
            Err(Error::Invalid)
        ));
        let mut mail: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
        mail.retain(|v| v.account_id == "work");
        let edited = mail.iter_mut().find(|v| v.id == "q2").unwrap();
        edited.body = "Hi Alex,\n\nCorrection from the printer.".into();
        edited.unread = false;
        edited.starred = true;
        m.apply(
            &Page {
                messages: mail,
                ..Default::default()
            },
            Some(("seeded", "true")),
        )
        .unwrap();
        let before = m.message("q2").unwrap();
        let draft = spoke_model::Draft {
            id: "kept".into(),
            account_id: "work".into(),
            thread_id: Some("quote".into()),
            body: "Checking with the team".into(),
            revision: 1,
            ..Default::default()
        };
        m.origin(&draft, &m.account.email, Some("q2"), 100).unwrap();
        m.save(&draft, 100).unwrap();
        m.db.execute_batch(
            "UPDATE messages SET preview='Hi Alex,',preview_version=0;
             CREATE TEMP TRIGGER stop_refresh BEFORE UPDATE OF preview ON messages
             WHEN NEW.uid='q1' BEGIN SELECT RAISE(ABORT,'interrupted'); END;",
        )
        .unwrap();
        let preview = |m: &Mailbox, id: &str| -> String {
            m.db.query_row("SELECT preview FROM messages WHERE uid=?1", [id], |r| {
                r.get(0)
            })
            .unwrap()
        };
        assert!(m.refresh_sample_previews(&["q2", "q1"]).is_err());
        assert_eq!(preview(m, "q2"), "Hi Alex,");
        assert_eq!(m.get::<bool>("samplePreviews").unwrap(), None);
        m.db.execute_batch("DROP TRIGGER stop_refresh").unwrap();
        m.refresh_sample_previews(&["q2", "missing"]).unwrap();
        drop(store);
        let store = Store::open(dir.path(), &[71; 32]).unwrap();
        let m = store.mailbox("work").unwrap();
        assert_eq!(m.get::<bool>("samplePreviews").unwrap(), Some(true));
        assert_eq!(preview(m, "q1"), "Hi Alex,");
        assert_eq!(preview(m, "q2"), "Correction from the printer.");
        let version: i64 =
            m.db.query_row(
                "SELECT preview_version FROM messages WHERE uid='q2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(version, PREVIEW_VERSION);
        assert_eq!(m.message("q2").unwrap(), before);
        assert_eq!(m.draft("kept").unwrap(), Some(draft));
        assert!(matches!(m.message("missing"), Err(Error::Unavailable)));
        let mut regular = mailbox(&tempfile::tempdir().unwrap(), false);
        let m = regular.mailbox_mut("work").unwrap();
        m.set("seeded", &true).unwrap();
        assert!(matches!(
            m.refresh_sample_previews(&["q2"]),
            Err(Error::Invalid)
        ));
    }

    #[test]
    fn a_partial_imap_rebuild_only_retires_a_proven_unmodified_copy() {
        for case in [
            "copy",
            "body",
            "bytes",
            "missing",
            "ambiguous",
            "queued",
            "other_generation",
            "app_added",
            "app_missing",
            "app_changed",
        ] {
            use spoke_model::SendingApp::{Claude, Codex};
            let dir = tempfile::tempdir().unwrap();
            let mut store = mailbox(&dir, true);
            let m = store.mailbox_mut("work").unwrap();
            let old = Message {
                id: "old".into(),
                account_id: "work".into(),
                internet_id: "<same@example.test>".into(),
                thread_id: "shared".into(),
                from: "a@example.test".into(),
                folder: "inbox".into(),
                unread: true,
                body: "old text".into(),
                at: 1700000000,
                sent_with: matches!(case, "app_missing" | "app_changed").then_some(Codex),
                attachments: vec![Attachment {
                    name: "invoice.txt".into(),
                    mime: "text/plain".into(),
                    data: STANDARD.encode(b"USD 650"),
                }],
                ..Default::default()
            };
            let mut page = Page {
                messages: vec![old.clone()],
                ..Default::default()
            };
            if case == "ambiguous" {
                page.messages.push(Message {
                    id: "other".into(),
                    ..old.clone()
                });
            }
            m.apply(&page, None).unwrap();
            let mut incoming = Message {
                id: "new".into(),
                unread: false,
                ..old
            };
            match case {
                "app_added" => incoming.sent_with = Some(Codex),
                "app_missing" => incoming.sent_with = None,
                "app_changed" => incoming.sent_with = Some(Claude),
                "body" => incoming.body = "revised text".into(),
                "bytes" => incoming.attachments[0].data = STANDARD.encode(b"USD 800"),
                "missing" => {
                    m.db.execute("DELETE FROM files WHERE uid='old'", [])
                        .unwrap();
                }
                "queued" => {
                    m.mutate(
                        &["shared".into()],
                        &spoke_model::Mutation::Read { value: true },
                        "r",
                    )
                    .unwrap();
                }
                _ => (),
            }
            let partial = Page {
                messages: vec![incoming],
                next: Some("more".into()),
                ..Default::default()
            };
            m.apply_imap_inventory(
                &partial,
                "{}",
                Some(&[]),
                Some(&|new, old| new == "new" && old == "old" && case != "other_generation"),
                &|_| Some(true),
            )
            .unwrap();
            drop(store);
            let mut reopened = Store::open(dir.path(), &[71; 32]).unwrap();
            let m = reopened.mailbox_mut("work").unwrap();
            let expected = match case {
                "copy" | "app_added" | "app_missing" => 1,
                "ambiguous" => 3,
                _ => 2,
            };
            assert_eq!(m.count().unwrap(), expected, "{case}");
            assert!(!m.message("new").unwrap().unread);
            if expected > 1 {
                assert_eq!(m.message("old").unwrap().body, "old text", "{case}");
            }
            let app = match case {
                "app_added" | "app_missing" => Some(Codex),
                "app_changed" => Some(Claude),
                _ => None,
            };
            assert_eq!(m.message("new").unwrap().sent_with, app, "{case}");
            if case == "queued" {
                assert_eq!(m.take_pending().unwrap().unwrap().uid, "old");
            }
        }
    }

    #[test]
    fn text_attachment_replaced_by_a_large_file_invalidates_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, false);
        let m = store.mailbox_mut("work").unwrap();
        let messages: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
        let message = messages.into_iter().find(|m| m.id == "q2").unwrap();
        let mut page = Page {
            messages: vec![message],
            ..Default::default()
        };
        m.apply(&page, None).unwrap();
        let old = m.reader_thread("quote").unwrap()[0]
            .attachment_info
            .remove(0)
            .unwrap();
        assert!(old.can_preview_text);
        page.messages[0].attachments[0].data =
            STANDARD.encode(vec![b'a'; text_attachment::LIMIT as usize + 1]);
        m.apply(&page, None).unwrap();
        let current = m.reader_thread("quote").unwrap()[0]
            .attachment_info
            .remove(0)
            .unwrap();
        assert!(!current.can_preview_text);
        assert_eq!(
            m.preview_attachment("q2", 0, &old.version),
            Err(Error::Conflict)
        );
        assert_eq!(
            m.selected_attachment("q2", 0, &current.version).unwrap(),
            page.messages[0].attachments[0]
        );
    }

    #[test]
    fn missing_file_does_not_hide_text_or_reassign_a_valid_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, false);
        let m = store.mailbox_mut("work").unwrap();
        let messages: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
        let mut message = messages.into_iter().find(|m| m.id == "q2").unwrap();
        let empty = Attachment {
            data: String::new(),
            ..message.attachments[0].clone()
        };
        message.attachments.push(empty.clone());
        let page = Page {
            messages: vec![message.clone()],
            ..Default::default()
        };
        m.apply(&page, None).unwrap();
        let old = m.reader_thread("quote").unwrap()[0]
            .attachment_info
            .remove(0)
            .unwrap();
        m.db.execute("DELETE FROM files WHERE uid='q2' AND position=0", [])
            .unwrap();
        let view = m.reader_thread("quote").unwrap();
        assert_eq!(view[0].message.body, message.body);
        let files = &view[0].attachment_info;
        assert_eq!(files.len(), 2);
        assert!(files[0].is_none());
        assert!(serde_json::to_value(&view[0]).unwrap()["attachmentInfo"][0].is_null());
        assert_eq!(
            m.selected_attachment("q2", 0, &old.version),
            Err(Error::Unavailable)
        );
        let current = files[1].as_ref().unwrap();
        assert_eq!(current.bytes, 0);
        assert_eq!(
            m.selected_attachment("q2", 1, &current.version).unwrap(),
            empty
        );
        m.apply(&page, None).unwrap();
        assert_eq!(
            m.selected_attachment("q2", 0, &old.version).unwrap(),
            message.attachments[0]
        );
    }

    #[test]
    fn old_files_are_readable_without_rewriting_the_cache_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, false);
        let m = store.mailbox_mut("work").unwrap();
        let messages: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
        let message = messages.into_iter().find(|m| m.id == "q2").unwrap();
        let page = Page {
            messages: vec![message.clone()],
            ..Default::default()
        };
        m.apply(&page, None).unwrap();
        let version = m.reader_thread("quote").unwrap()[0]
            .attachment_info
            .remove(0)
            .unwrap()
            .version;
        m.db.execute_batch("DROP TABLE file_versions").unwrap();
        drop(store);

        let mut store = Store::open(dir.path(), &[71; 32]).unwrap();
        let m = store.mailbox_mut("work").unwrap();
        let view = m.reader_thread("quote").unwrap();
        assert_eq!(
            view[0].attachment_info[0].as_ref().unwrap().version,
            version
        );
        assert_eq!(
            m.selected_attachment("q2", 0, &version).unwrap(),
            message.attachments[0]
        );
        assert_eq!(
            m.db.query_row("SELECT count(*) FROM file_versions", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );

        m.apply(&page, None).unwrap();
        assert_eq!(
            m.db.query_row("SELECT count(*) FROM file_versions", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            1
        );
        m.db.execute("UPDATE files SET data=x'ff'", []).unwrap();
        assert_eq!(
            m.selected_attachment("q2", 0, &version),
            Err(Error::Conflict)
        );
    }

    #[test]
    fn an_interrupted_coverage_write_cannot_advance_the_mail_or_cursor() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, false);
        let m = store.mailbox_mut("work").unwrap();
        m.apply_sync(&Page::default(), "1", true).unwrap();
        let messages: Vec<Message> =
            serde_json::from_str(include_str!("../../../fixtures/messages.json")).unwrap();
        let page = Page {
            messages: vec![messages.into_iter().find(|m| m.id == "q1").unwrap()],
            ..Default::default()
        };
        m.db.execute_batch(
            "CREATE TEMP TRIGGER interrupt BEFORE UPDATE ON settings WHEN NEW.k='incomplete'
             BEGIN SELECT RAISE(ABORT, 'stop'); END;",
        )
        .unwrap();
        assert!(m.apply_sync(&page, "2", false).is_err());
        drop(store);

        let mut reopened = Store::open(dir.path(), &[71; 32]).unwrap();
        let m = reopened.mailbox_mut("work").unwrap();
        assert_eq!(m.count().unwrap(), 0);
        assert_eq!(m.get::<i32>("sync").unwrap(), Some(1));
        assert!(!m.status().unwrap().0);
        m.apply_sync(&page, "2", false).unwrap();
        assert_eq!(m.count().unwrap(), 1);
        assert_eq!(m.get::<i32>("sync").unwrap(), Some(2));
        assert!(m.status().unwrap().0);
        m.apply(&Page::default(), Some(("remoteSearch", "3")))
            .unwrap();
        assert!(m.status().unwrap().0);
        m.apply_sync(&Page::default(), "4", true).unwrap();
        assert!(!m.status().unwrap().0);
    }

    #[test]
    fn an_imap_pass_can_end_while_the_mailbox_is_still_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, true);
        let m = store.mailbox_mut("work").unwrap();
        m.apply_sync(&Page::default(), "1", true).unwrap();
        assert!(!m.status().unwrap().0);
        m.apply_imap_page(&Page::default(), "2", &["inbox".into()])
            .unwrap();
        assert!(m.status().unwrap().0);
        assert_eq!(m.get::<i32>("sync").unwrap(), Some(2));
    }

    #[test]
    fn an_unchanged_poll_does_not_rewrite_the_same_rows() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = mailbox(&dir, false);
        let m = store.mailbox_mut("work").unwrap();
        m.set("offline", &false).unwrap();
        m.apply_sync(&Page::default(), "42", false).unwrap();
        let changes = m.db.total_changes();
        m.set("offline", &false).unwrap();
        m.apply_sync(&Page::default(), "42", false).unwrap();
        assert_eq!(m.db.total_changes(), changes);
        m.apply_sync(&Page::default(), "43", false).unwrap();
        assert_eq!(m.db.total_changes(), changes + 1);
    }
}
