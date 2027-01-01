use super::*;
use spoke_model::{Account, Draft, Message};
use spoke_store::{Mailbox, OtherReply};

fn canonical<'a>(account: &'a Account, email: &str) -> Option<&'a str> {
    std::iter::once(&account.email)
        .chain(&account.aliases)
        .find(|address| address.eq_ignore_ascii_case(email))
        .map(String::as_str)
}
fn mine(account: &Account, email: &str) -> bool {
    canonical(account, email).is_some()
}

fn choose(account: &Account, mail: &Message, chosen: Option<&str>) -> Result<String> {
    let mut options = Vec::new();
    for addr in mail.to.iter().chain(&mail.cc).chain(&mail.bcc) {
        if let Some(address) = canonical(account, addr)
            && !options.contains(&address)
        {
            options.push(address);
        }
    }
    if options.is_empty() {
        if let Some(from) = canonical(account, &mail.from) {
            options.push(from)
        } else {
            options.push(account.email.as_str());
            options.extend(account.aliases.iter().map(String::as_str))
        }
    }
    let selected = chosen
        .map(|addr| canonical(account, addr).ok_or(Error::WrongAccount))
        .transpose()?;
    // Until a provider has verified send-as access and the outgoing MIME path
    // honors it, require explicit selection of the primary address.
    if !account.sample && !options.contains(&account.email.as_str()) {
        return match selected {
            Some(addr) if addr == account.email => Ok(account.email.clone()),
            Some(_) => Err(Error::Unavailable),
            None => Err(Error::ChooseSender),
        };
    }
    match selected {
        Some(addr) if !options.contains(&addr) => Err(Error::WrongAccount),
        Some(addr) if !account.sample && addr != account.email => Err(Error::Unavailable),
        Some(addr) => Ok(addr.to_owned()),
        None if options.len() == 1 => Ok(options[0].to_owned()),
        None => Err(Error::ChooseSender),
    }
}
/// The provider's Sent copy distinguishes a message from a shared
/// address from one written by this account as that address.
fn gmail_sender(m: &Mailbox, mail: &Message, sent: bool, chosen: Option<&str>) -> Result<String> {
    let options = m.sender_options(None)?;
    if let Some(explicit) = chosen {
        return options
            .find(explicit)
            .map(str::to_owned)
            .ok_or(Error::WrongAccount);
    }
    if sent {
        return options
            .find(&mail.from)
            .map(str::to_owned)
            .ok_or(Error::ChooseSender);
    }
    let mut matches = mail
        .to
        .iter()
        .chain(&mail.cc)
        .chain(&mail.bcc)
        .filter_map(|a| options.find(a));
    // Mailing list or undisclosed recipients. Choosing the only known
    // address silently here could reveal a different identity.
    let first = matches.next().ok_or(Error::ChooseSender)?;
    if matches.any(|addr| addr != first) {
        return Err(Error::ChooseSender);
    }
    Ok(first.to_owned())
}
fn prefix(p: &str, s: &str) -> String {
    if s.to_ascii_lowercase()
        .starts_with(&format!("{}:", p.to_ascii_lowercase()))
    {
        s.into()
    } else {
        format!("{p}: {s}")
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplyStart {
    draft: Draft,
    resumed: bool,
    recipients_changed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    other_reply: Option<OtherReply>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply_context: Option<ReplyContext>,
}

/// Describe the exact saved reply the person is about to edit. A changed
/// envelope and an unverifiable original message require different copy.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReplyContext {
    sender: String,
    parent_verified: bool,
    preview: String,
}

fn reply_recipients(
    m: &Mailbox,
    mail: &Message,
    sender: &str,
    sent: bool,
    reply_all: bool,
) -> Result<(String, String)> {
    let account = &m.account;
    // An address may have belonged to this mailbox when the thread
    // began. Avoid copying the new owner on replies to older mail.
    let history = m.prior_primaries()?;
    let before_rename = history.values().any(|until| mail.at <= *until);
    let former = history.contains_key(&mail.from.to_ascii_lowercase());
    let primary = mail.from.eq_ignore_ascii_case(&account.email);
    // A recycled address can occur on either side of the rename.
    // Trust this mailbox's outgoing copy even if the provider's
    // Sent clock is ahead of the device clock at approval.
    let authored = if sent || (primary && !before_rename) {
        true
    } else if primary || former {
        m.sent_copy(mail)?
    } else {
        mine(account, &mail.from)
    };
    let historical = |addr: &str| {
        (authored && addr.eq_ignore_ascii_case(&mail.from))
            || history
                .get(&addr.to_ascii_lowercase())
                .is_some_and(|until| mail.at <= *until)
    };
    // Without a Sent copy a self-cc from an earlier identity could
    // be either direction. Leave addressing to the person replying.
    let ambiguous = !authored
        && historical(&mail.from)
        && mail
            .to
            .iter()
            .chain(&mail.cc)
            .any(|a| a.eq_ignore_ascii_case(&mail.from));
    if ambiguous {
        return Ok((String::new(), String::new()));
    }

    // A selected Gmail send-as address can be absent from account.aliases.
    // Other shared addresses may belong to a different participant.
    let mut seen = std::collections::BTreeSet::new();
    if !authored && mail.reply_to.is_empty() {
        seen.insert(mail.from.trim().to_ascii_lowercase());
    }
    let mut include = |addr: &str| {
        !mine(account, addr)
            && !addr.eq_ignore_ascii_case(sender)
            && !historical(addr)
            && seen.insert(addr.to_ascii_lowercase())
    };
    let to = if authored {
        mail.to
            .iter()
            .filter(|a| include(a.trim()))
            .cloned()
            .collect::<Vec<_>>()
            .join(", ")
    } else if mail.reply_to.is_empty() {
        mail.from.clone()
    } else {
        // A Reply-To can name a former primary now owned by someone else.
        // If none survive, leave To empty instead of redirecting to From.
        spoke_sync::recipient_entries(&mail.reply_to)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(item, addr)| include(addr).then_some(item))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut cc = Vec::new();
    if reply_all {
        for addr in mail.to.iter().chain(&mail.cc) {
            if include(addr.trim()) {
                cc.push(addr.clone())
            }
        }
    }
    Ok((to, cc.join(", ")))
}

fn reader_target(
    m: &Mailbox,
    mail: &Message,
    gmail: bool,
    sent: bool,
    files: Option<&[Option<spoke_store::AttachmentInfo>]>,
) -> Result<(String, bool)> {
    let sender = if gmail {
        match gmail_sender(m, mail, sent, None) {
            Ok(sender) => sender,
            // Explicit primary selection is permitted when Gmail cannot
            // choose automatically. Keep that reply action available.
            Err(Error::ChooseSender) => m.account.email.clone(),
            Err(error) => return Err(error),
        }
    } else {
        // Every selectable address is already excluded by mine().
        m.account.email.clone()
    };
    // Reply and Reply all have identical To. Only Reply all can add Cc,
    // and reply_recipients never takes those addresses from Bcc.
    let (to, cc) = reply_recipients(m, mail, &sender, sent, true)?;
    let version = m.compose_version(mail, files, sent, (&sender, &to, &cc))?;
    Ok((version, !cc.is_empty()))
}

pub fn reader_thread(
    m: &Mailbox,
    mut messages: Vec<spoke_store::ReaderMessage>,
) -> Result<Vec<spoke_store::ReaderMessage>> {
    // Reply commands target only this message. Older rows need neither primary
    // history nor Sent-copy queries, even in a long conversation.
    if let Some(latest) = messages
        .iter_mut()
        .rev()
        .find(|m| m.message.folder != "drafts")
    {
        let mail = &latest.message;
        let gmail = !m.account.sample && m.account.provider == spoke_model::Provider::Gmail;
        let sent = gmail && m.sent_copy(mail)?;
        let (version, can_reply_all) =
            reader_target(m, mail, gmail, sent, Some(&latest.attachment_info))?;
        latest.compose_version = Some(version);
        latest.can_reply_all = can_reply_all;
    }
    Ok(messages)
}

// Unlike begin_reply, this path must not bind a new origin or pick a different
// reply. A changed or missing parent leaves the saved envelope intact for review.
pub fn open_thread_draft(
    m: &Mailbox,
    thread: &str,
    id: &str,
    revision: i64,
    require_single: bool,
) -> Result<ReplyStart> {
    let opened = m.open_thread_draft(thread, id, revision, require_single)?;
    let draft = opened.draft;
    let context = ReplyContext {
        sender: opened.sender,
        parent_verified: opened.current_parent.is_some(),
        preview: opened.preview,
    };
    let recipients_changed = if let Some(mail) = opened.current_parent {
        let sent = !m.account.sample
            && m.account.provider == spoke_model::Provider::Gmail
            && m.sent_copy(&mail)?;
        let (to, cc) = reply_recipients(m, &mail, &context.sender, sent, opened.reply_all)?;
        !spoke_sync::same_envelope(
            &draft,
            &Draft {
                to,
                cc,
                ..Default::default()
            },
        )
    } else {
        true
    };
    Ok(ReplyStart {
        draft,
        resumed: true,
        recipients_changed,
        reply_context: Some(context),
        other_reply: None,
    })
}

pub fn begin_reply(
    m: &Mailbox,
    thread_id: String,
    mode: Mode,
    explicit: Option<&str>,
    expected: Option<&ComposeSource>,
    now: i64,
) -> Result<ReplyStart> {
    if !matches!(mode, Mode::Reply | Mode::ReplyAll) {
        return Err(Error::Invalid);
    }
    start(m, Some(thread_id), mode, explicit, expected, now, true)
}

/// Test fixtures that create drafts without a reader.
#[cfg(test)]
pub fn compose(
    m: &Mailbox,
    thread_id: Option<String>,
    mode: Mode,
    explicit: Option<&str>,
    now: i64,
) -> Result<Draft> {
    compose_from(m, thread_id, mode, explicit, None, now)
}

pub fn compose_from(
    m: &Mailbox,
    thread_id: Option<String>,
    mode: Mode,
    explicit: Option<&str>,
    expected: Option<&ComposeSource>,
    now: i64,
) -> Result<Draft> {
    // Copy and conflict recovery must always receive a new ID.
    Ok(start(m, thread_id, mode, explicit, expected, now, false)?.draft)
}

fn start(
    m: &Mailbox,
    thread_id: Option<String>,
    mode: Mode,
    explicit: Option<&str>,
    expected: Option<&ComposeSource>,
    now: i64,
    resume: bool,
) -> Result<ReplyStart> {
    let account = &m.account;
    let mut d = Draft {
        id: spoke_store::random_id(),
        account_id: account.id.clone(),
        thread_id: thread_id.clone(),
        ..Default::default()
    };
    let gmail = !account.sample && account.provider == spoke_model::Provider::Gmail;
    let mut sender = account.email.clone();
    let mut other_reply = None;
    if mode == Mode::New {
        if thread_id.is_some() || expected.is_some() {
            return Err(Error::Invalid);
        }
        if let Some(chosen) = explicit {
            sender = m
                .sender_options(None)?
                .find(chosen)
                .ok_or(Error::WrongAccount)?
                .to_owned();
        }
    } else {
        let tid = thread_id.as_deref().ok_or(Error::Invalid)?;
        let thread = match m.thread(tid) {
            Err(spoke_store::Error::Unavailable) if expected.is_some() => {
                return Err(Error::ReplyTargetChanged);
            }
            result => result?,
        };
        let mail =
            thread
                .iter()
                .rev()
                .find(|x| x.folder != "drafts")
                .ok_or(if expected.is_some() {
                    Error::ReplyTargetChanged
                } else {
                    Error::Invalid
                })?;
        // The store may already have newer mail than the native reader. Check
        // before copying any files, resuming a draft or recording its origin.
        if expected.is_some_and(|source| source.id != mail.id) {
            return Err(Error::ReplyTargetChanged);
        }
        let sent = gmail && m.sent_copy(mail)?;
        if let Some(source) = expected {
            let Some(version) = source.version.as_deref() else {
                return Err(Error::ReplyTargetChanged);
            };
            if reader_target(m, mail, gmail, sent, None)?.0 != version {
                return Err(Error::ReplyTargetChanged);
            }
        }
        // A header can address a reply, but it has neither the original
        // text nor the files a forward would copy.
        if mode == Mode::Forward && spoke_sync::body_unavailable(mail) {
            return Err(Error::LoadBeforeForward);
        }
        sender = if gmail {
            gmail_sender(m, mail, sent, explicit)?
        } else {
            choose(account, mail, explicit)?
        };
        if mode == Mode::Forward {
            d.subject = prefix("Fwd", &mail.subject);
            d.body = format!(
                "\n\n---------- Forwarded message ----------\nFrom: {}\nSubject: {}\n\n{}",
                mail.from, mail.subject, mail.body
            );
            for idx in 0..mail.attachments.len() {
                d.attachments.push(m.attachment(&mail.id, idx)?)
            }
            d.thread_id = None;
        } else {
            d.subject = prefix("Re", &mail.subject);
            (d.to, d.cc) = reply_recipients(m, mail, &sender, sent, mode == Mode::ReplyAll)?;
            if resume {
                other_reply = m.other_reply(&mail.thread_id)?;
            }
            let may_resume = resume && matches!(other_reply, None | Some(OtherReply::Drafts));
            if let Some(saved) =
                m.start_reply(&d, &sender, mail, mode == Mode::ReplyAll, may_resume, now)?
            {
                return Ok(ReplyStart {
                    recipients_changed: !spoke_sync::same_envelope(&saved, &d),
                    other_reply: None,
                    resumed: true,
                    reply_context: None,
                    draft: saved,
                });
            }
        }
    }
    if !account.signature.trim().is_empty() {
        d.body = format!("\n\n-- \n{}{}", account.signature, d.body)
    }
    match mode {
        Mode::New => m.new_composition(&d, &sender, now)?,
        Mode::Forward => m.origin(&d, &sender, None, now)?,
        _ => {}
    }
    Ok(ReplyStart {
        draft: d,
        resumed: false,
        recipients_changed: false,
        reply_context: None,
        other_reply,
    })
}
/// Only the headers that a reply repeats. Another client may have moved or deleted the message.
pub fn parent(m: &Mailbox, item: &spoke_store::Delivery) -> Result<Option<Message>> {
    Ok(m.parent(item)?)
}

// The reply command fills in the addressee, subject and signature. None of
// those is a reply. Keep subject-only new mail and attachment-only replies.
fn empty_reply(m: &Mailbox, draft: &Draft) -> Result<bool> {
    if !draft.attachments.is_empty() {
        return Ok(false);
    }
    let body = draft.body.trim_start();
    if !body.is_empty() && !body.starts_with("--") {
        return Ok(false);
    }
    if draft.thread_id.is_none() && !m.was_detached_reply(&draft.id)? {
        return Ok(false);
    }
    if body.is_empty() || body.trim_end() == "--" {
        return Ok(true);
    }
    let Some((marker, rest)) = body.split_once(['\n', '\r']) else {
        return Ok(false);
    };
    if marker.trim_end() != "--" {
        return Ok(false);
    }
    // A postscript or a quoted line can be intentional. Compare the complete
    // remainder, including for replies opened before a signature change.
    Ok(m.matches_reply_signature(&draft.id, rest)?)
}

pub fn validate(m: &Mailbox, d: &Draft) -> Result<()> {
    let sender = m.sender(d)?;
    let options = m.sender_options(Some(&d.id))?;
    if options.find(&sender).is_none() {
        if m.account.provider == spoke_model::Provider::Gmail && !m.account.sample {
            return Err(Error::SenderUnavailable);
        }
        return Err(Error::WrongAccount);
    }
    if d.to.trim().is_empty() || d.to.split([',', ';']).any(|a| a.trim().is_empty()) {
        return Err(Error::Invalid);
    }
    if empty_reply(m, d)? {
        return Err(Error::EmptyReply);
    }
    spoke_sync::outgoing_from(
        &m.account,
        &sender,
        d,
        None,
        &format!("{}@spoke.invalid", d.id),
        &spoke_sync::DeliveryOptions::default(),
    )
    .map_err(Error::from)?;
    Ok(())
}
