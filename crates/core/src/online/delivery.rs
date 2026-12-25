//! The network is never called with the store locked. Every durable claim is
//! settled, even when the local parent disappeared or the request was cancelled.
use super::*;
use spoke_model::{Draft, Message};
use spoke_store::{Delivery, DraftOutcome, DraftSync, SendOutcome};

fn retry_at(e: Remote) -> i64 {
    now()
        + match e {
            Remote::RateLimited { retry_after } => retry_after.clamp(1, 86_400) as i64,
            Remote::Unauthorized => 1,
            _ => 20,
        }
}

fn settle(result: spoke_store::Result<()>) -> Result<()> {
    match result {
        // A more recent owner or a synced Sent copy has settled this claim.
        Ok(()) | Err(spoke_store::Error::Conflict) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn draft_outcome<'a>(
    job: &DraftSync,
    result: &'a spoke_sync::Result<Option<String>>,
) -> DraftOutcome<'a> {
    match result {
        Ok(Some(reference)) => DraftOutcome::Saved(reference),
        Ok(None) => DraftOutcome::Removed,
        Err(Remote::Conflict) => DraftOutcome::Conflict,
        Err(Remote::NotFound) if job.remote.is_some() || job.reconcile => DraftOutcome::Missing,
        // A failed create can refer to a missing parent. Keep the local copy
        // editable even if the provider cannot save this revision.
        Err(
            Remote::NotFound
            | Remote::SenderCheckFailed
            | Remote::SenderUnavailable
            | Remote::Unsupported
            | Remote::Invalid
            | Remote::TooLarge
            | Remote::Forbidden,
        ) => DraftOutcome::Rejected,
        Err(e) if temporary(*e) => DraftOutcome::Retry { at: retry_at(*e) },
        Err(_) => DraftOutcome::Unknown,
    }
}

fn compare_error(e: Remote) -> Remote {
    // If we cannot read a draft losslessly it may include another person's
    // edits. The user has to resolve that before we touch the remote copy.
    if e == Remote::Unsupported {
        Remote::Conflict
    } else {
        e
    }
}

/// Looks at the copy of a draft without changing it, and returns its current
/// reference if it still is an unsent draft that holds only our own work.
/// `NotFound` means that it was sent, deleted, or never arrived. `Conflict`
/// means that another client changed it, or that we cannot tell.
fn inspect<T: Transport>(
    client: &Client<T>,
    remote: Option<&str>,
    internet_id: &str,
    sender: &str,
    parent: Option<&Message>,
    ours: impl Fn(&Draft) -> bool,
) -> spoke_sync::Result<RemoteDraft> {
    let known = remote
        .map(serde_json::from_str::<RemoteDraft>)
        .transpose()
        .map_err(|_| Remote::Conflict)?;
    let found = match &known {
        Some(reference) => client.refresh_draft(reference)?,
        None => client.find_draft(internet_id)?,
    };
    let latest = found.ok_or(Remote::NotFound)?;
    // Providers also give an untouched draft a new revision.
    if known.as_ref() != Some(&latest) {
        let copy = client
            .compare_draft_from(&latest, spoke_sync::reply_stamp(parent)?, sender)
            .map_err(compare_error)?;
        if !ours(&copy) {
            return Err(Remote::Conflict);
        }
    }
    Ok(latest)
}

#[derive(Debug, PartialEq, Eq)]
enum Decision<'a> {
    Send,
    Stop(SendOutcome),
    Earlier(&'a str),
}

fn preflight<'a, T: Transport>(
    client: &Client<T>,
    job: &'a Delivery,
    parent: Option<&Message>,
    cancel: &Cancel,
) -> spoke_sync::Result<Decision<'a>> {
    if client
        .reconcile_from(&job.internet_id, &job.sender)?
        .is_some()
    {
        return Ok(Decision::Stop(SendOutcome::Submitted));
    }
    // A timed-out submission may already be in Sent before any feed
    // page arrives. The new copy has a different Message-ID and From.
    for (id, from) in &job.earlier_submissions {
        if cancel.load(Ordering::Acquire) {
            return Ok(Decision::Stop(SendOutcome::Retry { at: now() }));
        }
        if client.reconcile_from(id, from)?.is_some() {
            return Ok(Decision::Earlier(id));
        }
    }
    // Another client can send the copy of the draft at any time, and no
    // provider lets us rule that out while we submit. Look at it last.
    if let Some(copy) = &job.copy {
        let state = inspect(
            client,
            copy.remote.as_deref(),
            &copy.internet_id,
            &job.sender,
            parent,
            |d| copy.wrote_draft(d),
        );
        match state {
            Ok(_) => {}
            // The outbox includes a copy only after a known or possible upload.
            // A second client may have sent that copy with a new Message-ID.
            // An empty search cannot justify submitting a second message.
            Err(Remote::NotFound) => return Ok(Decision::Stop(SendOutcome::Missing)),
            Err(Remote::Conflict) => return Ok(Decision::Stop(SendOutcome::Conflict)),
            Err(e) => return Err(e),
        }
    }
    Ok(if cancel.load(Ordering::Acquire) {
        Decision::Stop(SendOutcome::Retry { at: now() })
    } else {
        Decision::Send
    })
}

impl Engine {
    pub(super) fn network_error(&self, id: &str, err: Remote) -> Error {
        if matches!(err, Remote::RateLimited { .. })
            && let Ok(state) = self.lock()
            && let Ok(m) = state.store.mailbox(id)
        {
            let _ = m.set("retryAfter", &retry_at(err));
        }
        err.into()
    }

    fn reconcile_outbox<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        let mut uncertain = self.lock()?.store.mailbox(id)?.uncertain_sends()?;
        // The others were stopped before they left this device.
        uncertain.retain(|pending| pending.submitted);
        // Rotate the first item to avoid starving newer messages, and leave
        // time for the foreground sync even when a provider is slow.
        if uncertain.is_empty() {
            return Ok(());
        }
        let start = self
            .lock()?
            .store
            .mailbox(id)?
            .get::<usize>("reconcileStart")?
            .unwrap_or(0)
            % uncertain.len();
        for pending in uncertain
            .iter()
            .cycle()
            .skip(start)
            .take(uncertain.len().min(4))
        {
            check(cancel)?;
            let proof = match &pending.expected_sender {
                Some(sender) => client.reconcile_from(&pending.internet_id, sender),
                None => client.reconcile(&pending.internet_id),
            };
            match proof {
                Ok(Some(_)) => {
                    self.lock()?
                        .store
                        .mailbox_mut(id)?
                        .confirm_sent(&pending.internet_id)?;
                }
                Err(e) if temporary(e) => return Err(self.network_error(id, e)),
                // A negative lookup cannot prove a send failed.
                _ => {}
            }
        }
        self.lock()?
            .store
            .mailbox(id)?
            .set("reconcileStart", &((start + 4) % uncertain.len()))?;
        Ok(())
    }

    pub(super) fn send_next<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        self.send_next_with(id, client, cancel, |job| {
            self.delivery_options(id, job, cancel)
        })
    }

    pub(super) fn send_next_with<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
        prepare: impl FnOnce(&Delivery) -> Result<spoke_sync::DeliveryOptions>,
    ) -> Result<()> {
        check(cancel)?;
        let (job, parent, account) = {
            let mut state = self.lock()?;
            let m = state.store.mailbox_mut(id)?;
            let Some(job) = m.claim(now())? else {
                return Ok(());
            };
            if job.draft.account_id != m.account.id {
                m.settle(&job, SendOutcome::Failed)?;
                return Err(Error::WrongAccount);
            }
            // Even after revocation, reconcile earlier submissions and
            // inspect the provider draft before declaring a definite failure.
            if m.account.provider != Provider::Gmail
                && m.sender_options(None)?.find(&job.sender).is_none()
            {
                m.settle(&job, SendOutcome::Failed)?;
                return Ok(());
            }
            let Ok(parent) = compose::parent(m, &job) else {
                m.settle(&job, SendOutcome::Failed)?;
                return Ok(());
            };
            (job, parent, m.account.clone())
        };
        let mut options = match prepare(&job) {
            Ok(options) => options,
            Err(error) => {
                let outcome = SendOutcome::Retry { at: now() + 20 };
                settle(self.lock()?.store.mailbox_mut(id)?.settle(&job, outcome))?;
                return Err(error);
            }
        };
        // The HTML alternative can exceed the size limit even when the
        // original message fits. Check before the final draft comparison.
        if options.pixel_url.is_some()
            && matches!(
                spoke_sync::outgoing_from(
                    &account,
                    &job.sender,
                    &job.draft,
                    parent.as_ref(),
                    &job.internet_id,
                    &options
                ),
                Err(Remote::TooLarge)
            )
        {
            options.pixel_url = None;
        }
        let mut included_image = false;
        // Only a failed preflight, local connection failure or definite
        // provider refusal permits retry. A lost response stays ambiguous.
        let mut earlier = None;
        let result = match preflight(client, &job, parent.as_ref(), cancel) {
            Ok(Decision::Stop(outcome)) => Ok(outcome),
            Ok(Decision::Earlier(id)) => {
                earlier = Some(id);
                Ok(SendOutcome::Failed)
            }
            Ok(Decision::Send) => {
                included_image = options.pixel_url.is_some();
                client
                    .send_from(
                        &job.sender,
                        &job.draft,
                        parent.as_ref(),
                        &job.internet_id,
                        &options,
                    )
                    .map(|()| SendOutcome::Submitted)
            }
            Err(e) => Err(e),
        };
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(Remote::Ambiguous) => SendOutcome::Unknown,
            Err(e) if temporary(e) => SendOutcome::Retry { at: retry_at(e) },
            Err(_) => SendOutcome::Failed,
        };
        {
            let mut state = self.lock()?;
            let mailbox = state.store.mailbox_mut(id)?;
            settle(mailbox.settle_delivery(&job, outcome, included_image))?;
            if let Some(id) = earlier {
                mailbox.confirm_sent(id)?;
            }
            if matches!(result, Err(Remote::SenderUnavailable)) {
                mailbox.revoke_gmail_sender(&job)?;
            }
            if matches!(outcome, SendOutcome::Submitted) && mailbox.account.provider.is_standard() {
                let tid = job.draft.thread_id.as_ref().unwrap_or(&job.internet_id);
                state.changed(vec![ThreadKey {
                    account_id: id.to_owned(),
                    thread_id: tid.clone(),
                }]);
            }
        }
        if let Err(e) = result
            && (temporary(e) || e == Remote::Ambiguous)
        {
            if account.provider.is_standard() {
                // An SMTP throttle applies only to submission. The incoming
                // server has independent credentials, deadlines and quotas.
                return Err(e.into());
            }
            return Err(self.network_error(id, e));
        }
        check(cancel)
    }

    pub(super) fn push<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        self.reconcile_outbox(id, client, cancel)?;
        self.send_next(id, client, cancel)?;
        self.push_changes(id, client, cancel)
    }

    pub(super) fn push_changes<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        let attempts = if self
            .lock()?
            .store
            .mailbox(id)?
            .get::<i64>("writeRetryAfter")?
            .unwrap_or(0)
            > now()
        {
            0
        } else {
            8
        };
        for _ in 0..attempts {
            check(cancel)?;
            let (imap, change) = {
                let mut state = self.lock()?;
                let m = state.store.mailbox_mut(id)?;
                (
                    m.account.provider == spoke_model::Provider::Imap,
                    m.take_pending()?,
                )
            };
            let Some(change) = change else { break };
            let mut result = if imap {
                client.imap_change(&change.uid, &change.action, &change.internet_id)
            } else {
                client.mutate_with_id(&change.uid, &change.action)
            };
            if !imap && result == Err(Remote::Conflict) && !cancel.load(Ordering::Acquire) {
                // Re-read the revision once after a conditional write loses a race.
                result = client.mutate_with_id(&change.uid, &change.action);
            }
            {
                let mut state = self.lock()?;
                let mailbox = state.store.mailbox(id)?;
                let replacement = result.as_ref().ok().and_then(|id| id.as_deref());
                if imap
                    && result == Err(Remote::NotFound)
                    && matches!(
                        change.action,
                        spoke_model::Mutation::Move { .. }
                            | spoke_model::Mutation::Archive
                            | spoke_model::Mutation::Trash
                    )
                {
                    // The source is gone. Prove a unique matching destination
                    // before accepting the edit or releasing a queued reversal.
                    mailbox.complete_pending_with_id(change.seq, true, false, None)?;
                } else if result == Err(Remote::Ambiguous) {
                    mailbox.uncertain_pending(change.seq)?;
                } else {
                    match mailbox.complete_pending_with_id(
                        change.seq,
                        result.is_ok(),
                        result.as_ref().is_err_and(|e| temporary(*e)),
                        replacement,
                    ) {
                        // A destination already contains different mail. Keep both
                        // rows until sync can settle the move without overwriting.
                        Err(spoke_store::Error::Conflict) if replacement.is_some() => {
                            mailbox.complete_pending_with_id(change.seq, true, false, None)?;
                        }
                        other => other?,
                    }
                }
                if matches!(result, Err(Remote::Server | Remote::Ambiguous)) {
                    mailbox.set("writeRetryAfter", &now().saturating_add(60))?;
                }
                if result == Err(Remote::Expired)
                    && mailbox.account.provider == spoke_model::Provider::Imap
                {
                    mailbox.mark_gap(None)?;
                }
                if replacement.is_some() || result.as_ref().is_err_and(|e| !temporary(*e)) {
                    state.changed(vec![ThreadKey {
                        account_id: id.to_owned(),
                        thread_id: change.thread_id,
                    }]);
                }
            }
            if matches!(result, Err(Remote::Server | Remote::Ambiguous)) {
                // A single failing write should not prevent incoming mail.
                break;
            }
            if let Err(e) = result
                && temporary(e)
            {
                return Err(self.network_error(id, e));
            }
        }
        check(cancel)?;
        let job = self.lock()?.store.mailbox_mut(id)?.claim_draft(now())?;
        let Some(job) = job else { return Ok(()) };
        let result = self.upload(id, client, &job, cancel);
        let outcome = draft_outcome(&job, &result);
        {
            let state = self.lock()?;
            let mailbox = state.store.mailbox(id)?;
            settle(mailbox.settle_draft(&job, outcome, now()))?;
            if matches!(result, Err(Remote::SenderUnavailable)) {
                mailbox.revoke_gmail_sender(&job.delivery)?;
            }
        }
        check(cancel)?;
        if let Err(e) = result
            && temporary(e)
        {
            return Err(self.network_error(id, e));
        }
        Ok(())
    }

    fn upload<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        job: &DraftSync,
        cancel: &Cancel,
    ) -> spoke_sync::Result<Option<String>> {
        let item = &job.delivery;
        let encode = |r: &RemoteDraft| {
            serde_json::to_string(r)
                .map(Some)
                .map_err(|_| Remote::Ambiguous)
        };
        let (parent, link) = {
            let state = self.lock().map_err(|_| Remote::Conflict)?;
            let m = state
                .store
                .mailbox(id)
                .map_err(|_| Remote::AccountMismatch)?;
            if job.discard {
                (None, m.draft_link(job, None).map_err(|_| Remote::Conflict)?)
            } else {
                // Gmail checks the live directory immediately before the
                // write. Its local cache can be empty after a rename.
                if m.account.provider != Provider::Gmail
                    && !job.check
                    && !job.reconcile
                    && m.sender_options(None)
                        .map_err(|_| Remote::Conflict)?
                        .find(&item.sender)
                        .is_none()
                {
                    return Err(Remote::SenderUnavailable);
                }
                let parent = compose::parent(m, item).map_err(|_| Remote::Conflict)?;
                let stamp = spoke_sync::reply_stamp(parent.as_ref())?;
                if !job.check && item.draft.thread_id.is_some() {
                    m.draft_link(job, Some(stamp))
                        .map_err(|_| Remote::Conflict)?;
                }
                (parent, Some(stamp))
            }
        };
        let compare = |reference: &RemoteDraft| {
            let stamp = match link {
                Some(stamp) => stamp,
                None if item.draft.thread_id.is_none() => spoke_sync::reply_stamp(None)?,
                // A legacy cleanup can still delete an unchanged revision by
                // reference, but cannot establish that a changed reply is ours.
                None => return Err(Remote::Conflict),
            };
            client
                .compare_draft_from(reference, stamp, &item.sender)
                .map_err(compare_error)
        };
        if job.check {
            let latest = inspect(
                client,
                job.remote.as_deref(),
                &item.internet_id,
                &item.sender,
                parent.as_ref(),
                |d| job.wrote_draft(d),
            )?;
            return encode(&latest);
        }
        let mut old = job
            .remote
            .as_deref()
            .map(serde_json::from_str::<RemoteDraft>)
            .transpose()
            .map_err(|_| Remote::Conflict)?;
        if job.reconcile {
            // A timed-out create may still be propagating. Never POST a second
            // copy merely because a query came back empty.
            let Some(reference) = client.find_draft(&item.internet_id)? else {
                // A long absence can indicate a deletion on another device.
                // Require a decision before creating a new copy.
                return Err(if job.conclusive {
                    Remote::NotFound
                } else {
                    Remote::Ambiguous
                });
            };
            let copy = compare(&reference)?;
            if !job.wrote_draft(&copy) {
                return Err(Remote::Conflict);
            }
            old = Some(reference);
        }
        let write = |reference: Option<&RemoteDraft>| {
            if cancel.load(Ordering::Acquire) {
                return Err(Remote::Offline);
            }
            if job.discard {
                if let Some(r) = reference {
                    client.delete_draft(r)?;
                }
                return Ok(None);
            }
            let r = client.save_draft_from(
                &item.sender,
                &item.draft,
                parent.as_ref(),
                &item.internet_id,
                reference,
            )?;
            encode(&r)
        };
        match write(old.as_ref()) {
            Err(Remote::Conflict) if old.is_some() => {
                let reference = old.as_ref().ok_or(Remote::Conflict)?;
                let Some(latest) = client.refresh_draft(reference)? else {
                    return if job.discard {
                        Ok(None)
                    } else {
                        Err(Remote::NotFound)
                    };
                };
                let copy = compare(&latest)?;
                if !job.discard && spoke_sync::same_draft(&item.draft, &copy) {
                    return encode(&latest);
                }
                if !job.wrote_draft(&copy) {
                    return Err(Remote::Conflict);
                }
                // One attempt with the exact version whose contents we checked.
                write(Some(&latest))
            }
            result => result,
        }
    }
}

#[cfg(test)]
mod tests;
