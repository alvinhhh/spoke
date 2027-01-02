//! A reader can fetch a single missing body during backfill. It must never
//! advance a sync cursor, upload drafts or drain the outgoing queue.
use super::*;
use spoke_model::{Message, Page};
use spoke_sync::standard::{MailServerSettings, Server};

enum Destination {
    Provider(String),
    Standard(MailServerSettings),
}

// Old cached HTML was reduced to text and image counts. A user can request
// that one original again, without deleting or re-syncing an entire mailbox.
fn needs_download(mail: &Message) -> bool {
    spoke_sync::body_unavailable(mail)
        || mail.can_request_html()
        || (!mail.id.starts_with("smtp-copy:")
            && !mail.images_scanned
            && mail.body_images.is_empty()
            && (mail.remote_images > mail.suspected_trackers
                || mail.attachments.iter().any(|a| {
                    matches!(
                        a.mime
                            .split(';')
                            .next()
                            .unwrap_or_default()
                            .trim()
                            .to_ascii_lowercase()
                            .as_str(),
                        "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
                    )
                })))
}

impl Engine {
    pub(crate) fn load_message(
        &self,
        target: ThreadKey,
        uid: &str,
        revision: &str,
        access: ReplyAccess,
        cancel: &Cancel,
    ) -> Result<Value> {
        let (standard, secret) = match access {
            ReplyAccess::Provider { token } => (false, Zeroizing::new(token)),
            ReplyAccess::Standard { app_password } => (true, Zeroizing::new(app_password)),
        };
        self.read_one(
            &target,
            uid,
            revision,
            standard,
            cancel,
            |account, destination| {
                let deadline = Instant::now() + Duration::from_secs(45);
                match destination {
                    Destination::Provider(subject) => {
                        let client =
                            Client::background(account, secret.to_string(), &subject, deadline)?;
                        if cancel.load(Ordering::Acquire) {
                            return Err(Remote::WindowClosed);
                        }
                        client.message(uid)
                    }
                    Destination::Standard(settings) => {
                        let subject = settings.subject()?;
                        let server = Server::new(settings, secret, deadline, cancel.clone())?;
                        Client::direct(account, server, &subject)?.message(uid)
                    }
                }
            },
        )
    }

    fn read_one(
        &self,
        target: &ThreadKey,
        uid: &str,
        revision: &str,
        standard: bool,
        cancel: &Cancel,
        fetch: impl FnOnce(Account, Destination) -> spoke_sync::Result<Message>,
    ) -> Result<Value> {
        let id = &target.account_id;
        check(cancel)?;
        let (account, generation, destination, cached) = {
            let state = self.lock()?;
            let m = state.store.mailbox(id)?;
            if m.account.sample || m.account.provider.is_standard() != standard {
                return Err(Error::WrongAccount);
            }
            let cached = selected(m, target, uid, revision)?;
            if !needs_download(&cached) {
                return Ok(json!({"more": false, "changed": 0}));
            }
            if m.get::<i64>("retryAfter")?.unwrap_or(0) > now() {
                return Err(Error::RateLimited);
            }
            let destination = if standard {
                if m.get("loginRequired")?.unwrap_or(false) {
                    return Err(Error::Unauthorized);
                }
                Destination::Standard(standard::stored(m)?)
            } else {
                let subject = m.get::<String>("subject")?.ok_or(Error::Unauthorized)?;
                if identity(m.account.provider, &subject) != *id {
                    return Err(Error::WrongAccount);
                }
                Destination::Provider(subject)
            };
            if !self
                .busy
                .lock()
                .map_err(|_| Error::Internal)?
                .insert(id.clone())
            {
                return Err(Error::SyncBusy);
            }
            (m.account.clone(), m.generation.clone(), destination, cached)
        };
        let _lease = Lease(&self.busy, id.clone());
        check(cancel)?;
        let response = fetch(account.clone(), destination);
        let mut state = self.lock()?;
        let m = state.store.mailbox_mut(id)?;
        if m.generation != generation
            || m.account.provider != account.provider
            || !m.account.email.eq_ignore_ascii_case(&account.email)
        {
            return Err(Error::WrongAccount);
        }
        // Quota still counts if the reader closed during the request.
        if let Err(err @ Remote::RateLimited { .. }) = response {
            m.set("retryAfter", &delivery::retry_at(err))?;
        }
        check(cancel)?;
        // A cached body can change without a new provider revision. Only
        // record a repair result against the copy that prompted the request.
        let is_repair =
            |mail: &Message| mail.can_request_html() && !spoke_sync::body_unavailable(mail);
        let formatting = is_repair(&cached);
        let check_repair = |prior: &Message| {
            if formatting != is_repair(prior) {
                return Err(Error::Conflict);
            }
            if !formatting {
                return Ok(());
            }
            // A local read, star, label or move need not cancel a repair.
            // Check eligibility first because a label can mark a partial body.
            let expected = Message {
                unread: prior.unread,
                starred: prior.starred,
                folder: prior.folder.clone(),
                labels: prior.labels.clone(),
                ..cached
            };
            if prior != &expected {
                return Err(Error::Conflict);
            }
            Ok(())
        };
        let result = match response {
            Err(Remote::WindowClosed) => Err(Error::Offline),
            Err(err @ (Remote::TooLarge | Remote::NotFound)) => {
                let prior = selected(m, target, uid, revision)?;
                check_repair(&prior)?;
                if formatting {
                    let reason = if matches!(err, Remote::TooLarge) {
                        "tooLarge"
                    } else {
                        "notFound"
                    };
                    m.record_format_failure(&prior, reason)?;
                    state.changed(vec![target.clone()]);
                }
                Err(Error::Unavailable)
            }
            Err(error) => Err(error.into()),
            Ok(mut mail) => 'save: {
                let prior = selected(m, target, uid, revision)?;
                if mail.account_id != *id || mail.id != uid {
                    return Err(Error::WrongAccount);
                }
                if !needs_download(&prior) {
                    return Ok(json!({"more": false, "changed": 0}));
                }
                check_repair(&prior)?;
                let mismatch = mail.folder == "drafts"
                    || (!prior.internet_id.is_empty() && mail.internet_id != prior.internet_id)
                    || (!standard && mail.thread_id != target.thread_id)
                    || (account.provider == Provider::Gmail
                        && matches!((mail.revision.parse::<u64>(), revision.parse::<u64>()),
                                    (Ok(new), Ok(old)) if new < old));
                if mismatch && !formatting {
                    return Err(Error::Conflict);
                }
                // A single-message read has the entire page allowance. If HTML
                // still does not fit, reopening the reader should not try again.
                // A body placeholder can still benefit from the returned text.
                let lost_layout = prior.reader_html.is_some() && mail.reader_html.is_none();
                if mismatch
                    || spoke_sync::body_unavailable(&mail)
                    || (formatting && (lost_layout || mail.html_deferred))
                {
                    if formatting {
                        m.record_format_failure(&prior, "unavailable")?;
                        state.changed(vec![target.clone()]);
                    }
                    break 'save Err(Error::Unavailable);
                }
                if !spoke_sync::body_unavailable(&prior) {
                    // The provider may return a stale folder or flag snapshot.
                    // Preserve the local triage state when enriching a cached body.
                    mail.images_scanned = true;
                    mail.html_version = Some(spoke_model::READER_HTML_VERSION);
                    mail.starred = prior.starred;
                    mail.unread = prior.unread;
                    mail.labels = prior.labels;
                    mail.folder = prior.folder;
                }
                // IMAP and POP have no provider thread IDs. Keep the thread
                // the reader opened, even if its parent has since arrived.
                mail.thread_id.clone_from(&target.thread_id);
                let touched = m.apply(
                    &Page {
                        messages: vec![mail],
                        ..Default::default()
                    },
                    None,
                )?;
                if touched.is_empty() {
                    return Err(Error::Conflict);
                }
                let keys = touched.iter().map(|tid| key(m, tid)).collect();
                let mut response = json!({"more": false, "changed": touched.len()});
                if let Some(version) = m.reader_image_version(uid)? {
                    response["readerImageVersion"] = Value::String(version);
                }
                state.changed(keys);
                Ok(response)
            }
        };
        record_result(&mut state, id, &generation, &result)?;
        result
    }
}

fn selected(m: &Mailbox, target: &ThreadKey, uid: &str, revision: &str) -> Result<Message> {
    let message = m.message(uid)?;
    if message.account_id != target.account_id || message.id != uid {
        return Err(Error::WrongAccount);
    }
    if message.thread_id != target.thread_id
        || message.revision != revision
        || message.folder == "drafts"
    {
        return Err(Error::Conflict);
    }
    Ok(message)
}

#[cfg(test)]
mod tests;
