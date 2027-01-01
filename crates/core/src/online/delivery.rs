//! The network is never called with the store locked. Every durable claim is
//! settled, even when the local parent disappeared or the request was cancelled.
use super::*;
use spoke_model::{Draft, Message, SentProgress};
use spoke_store::{Delivery, DraftOutcome, DraftSync, SendOutcome};
use spoke_sync::{SentLookup, SentSearch, Submission};

const RECONCILE_PAUSE: i64 = 300;

pub(super) fn retry_at(e: Remote) -> i64 {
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

enum DraftWrite {
    Saved(String),
    Deleted,
    Gone,
}

fn draft_outcome<'a>(
    job: &DraftSync,
    result: &'a spoke_sync::Result<DraftWrite>,
) -> DraftOutcome<'a> {
    match result {
        Ok(DraftWrite::Saved(reference)) => DraftOutcome::Saved(reference),
        Ok(DraftWrite::Deleted) => DraftOutcome::Deleted,
        Ok(DraftWrite::Gone) => DraftOutcome::Removed,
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
/// `None` means it was already absent at lookup. If it disappears during
/// comparison, return `NotFound` even if an earlier loss was reviewed.
fn inspect<T: Transport>(
    client: &Client<T>,
    remote: Option<&str>,
    internet_id: &str,
    sender: &str,
    parent: Option<&Message>,
    ours: impl Fn(&Draft) -> bool,
) -> spoke_sync::Result<Option<RemoteDraft>> {
    let known = remote
        .map(serde_json::from_str::<RemoteDraft>)
        .transpose()
        .map_err(|_| Remote::Conflict)?;
    let found = match &known {
        Some(reference) => client.refresh_before_send(reference)?,
        None => client.find_draft(internet_id)?,
    };
    let Some(latest) = found else { return Ok(None) };
    // Providers also give an untouched draft a new revision.
    if known.as_ref() != Some(&latest) {
        let copy = client
            .compare_draft_from(&latest, spoke_sync::reply_stamp(parent)?, sender)
            .map_err(compare_error)?;
        if !ours(&copy) {
            return Err(Remote::Conflict);
        }
    }
    Ok(Some(latest))
}

#[derive(Debug, PartialEq, Eq)]
enum Decision<'a> {
    Send,
    Stop(SendOutcome),
    Found(&'a str, String),
    Continue(&'a str, SentProgress),
    SentCopy(&'a str, Box<Message>),
    ReviewCopy(&'a str),
}

// Within one pickup the missing-copy list is fixed. Keep only the provider
// items whose uncertainty was already present before the draft lookup.
// A provider error without an item identifier is tracked separately.
type ReviewedMatches = std::collections::HashSet<(usize, Option<String>)>;

fn preflight<'a, T: Transport>(
    client: &Client<T>,
    job: &'a Delivery,
    cancel: &Cancel,
    reviewed: &mut ReviewedMatches,
) -> spoke_sync::Result<Decision<'a>> {
    let search = |id: &str| SentSearch {
        progress: job.checked_for(id),
        gmail_history: job.history_before(id),
    };
    // Reconcile attempts under the address used for the original send.
    let prior = job
        .previous_attempt()
        .map(|start| (&job.internet_id, &job.sender, start));
    for (id, from, _) in prior.into_iter().chain(
        job.earlier_submissions
            .iter()
            .map(|(id, from, t)| (id, from, *t)),
    ) {
        if cancel.load(Ordering::Acquire) {
            return Ok(Decision::Stop(SendOutcome::Retry { at: now() }));
        }
        match client.reconcile_attempt(id, from, search(id))? {
            SentLookup::Missing(_) => {}
            SentLookup::Inconclusive(_) => return Err(Remote::Ambiguous),
            SentLookup::Found(uid) => return Ok(Decision::Found(id, uid)),
            SentLookup::Continue(checked) => return Ok(Decision::Continue(id, checked)),
        }
    }
    check_missing_copies(client, job, cancel, reviewed)
}

fn check_missing_copies<'a, T: Transport>(
    client: &Client<T>,
    job: &'a Delivery,
    cancel: &Cancel,
    reviewed: &mut ReviewedMatches,
) -> spoke_sync::Result<Decision<'a>> {
    let search = |id: &str| SentSearch {
        progress: job.checked_for(id),
        gmail_history: job.history_before(id),
    };
    // Sent search can be ahead of the feed that normally reconciles a
    // lost provider draft. A copy may have been edited before it was sent,
    // so a matching identifier alone cannot settle this version.
    for (index, reference) in job.missing_copies.iter().enumerate() {
        if cancel.load(Ordering::Acquire) {
            return Ok(Decision::Stop(SendOutcome::Retry { at: now() }));
        }
        let id = &reference.internet_id;
        // Some older mailboxes no longer have the source sender.
        // A bare ID cannot settle the draft. Require review below.
        if reference.sender.is_empty() {
            continue;
        }
        let lookup =
            client.sent_draft_copy(id, &reference.sender, reference.item.as_deref(), search(id));
        match lookup {
            Ok(SentLookup::Missing(_)) => {}
            Ok(SentLookup::Inconclusive(progress)) if reference.reviewed => {
                if progress.unresolved.is_empty() {
                    reviewed.insert((index, None));
                } else {
                    reviewed.extend(
                        progress
                            .unresolved
                            .into_iter()
                            .map(|uid| (index, Some(uid))),
                    );
                }
            }
            Err(Remote::Ambiguous) if reference.reviewed => {
                reviewed.insert((index, None));
            }
            Ok(SentLookup::Inconclusive(_)) | Err(Remote::Ambiguous) => {
                return Ok(Decision::ReviewCopy(id));
            }
            Err(error) => return Err(error),
            Ok(SentLookup::Found(message)) => {
                return Ok(Decision::SentCopy(id, Box::new(message)));
            }
            Ok(SentLookup::Continue(checked)) => return Ok(Decision::Continue(id, checked)),
        }
    }
    Ok(Decision::Send)
}

enum GroupDraft {
    Absent,
    Removed,
}

/// Retire the provider's multi-recipient draft before any private copy can be sent.
fn remove_group_draft<T: Transport>(
    client: &Client<T>,
    job: &mut Delivery,
    cancel: &Cancel,
) -> spoke_sync::Result<GroupDraft> {
    if cancel.load(Ordering::Acquire) {
        return Err(Remote::WindowClosed);
    }
    let Some(copy) = &job.copy else {
        return Ok(GroupDraft::Absent);
    };
    let latest = inspect(
        client,
        copy.remote.as_deref(),
        &copy.internet_id,
        &job.sender,
        None,
        |d| copy.wrote_draft(d),
    )?;
    let Some(latest) = latest else {
        return if job.accept_group_absence() {
            Ok(GroupDraft::Absent)
        } else {
            Err(Remote::NotFound)
        };
    };
    client.verify_before_send(&latest)?;
    if cancel.load(Ordering::Acquire) {
        return Err(Remote::WindowClosed);
    }
    if client.delete_existing_draft(&latest)? {
        Ok(GroupDraft::Removed)
    } else {
        Err(Remote::NotFound)
    }
}

/// The copy can be changed by another client at any time. No provider
/// offers atomic compare-and-send, so inspect after preparing the request.
fn final_check<T: Transport>(
    client: &Client<T>,
    job: &Delivery,
    parent: Option<&Message>,
    cancel: &Cancel,
) -> spoke_sync::Result<Option<SendOutcome>> {
    if cancel.load(Ordering::Acquire) {
        return Ok(Some(SendOutcome::Retry { at: now() }));
    }
    if let Some(copy) = &job.copy {
        match inspect(
            client,
            copy.remote.as_deref(),
            &copy.internet_id,
            &job.sender,
            parent,
            |d| copy.wrote_draft(d),
        )
        .and_then(|found| client.verify_before_send(&found.ok_or(Remote::NotFound)?))
        {
            Ok(()) => {}
            // A second client may have sent the copy with a new Message-ID.
            Err(Remote::NotFound) => return Ok(Some(SendOutcome::Missing)),
            Err(Remote::Conflict) => return Ok(Some(SendOutcome::Conflict)),
            Err(e) => return Err(e),
        }
    }
    Ok(cancel
        .load(Ordering::Acquire)
        .then(|| SendOutcome::Retry { at: now() }))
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
        let (uncertain, start) = {
            let state = self.lock()?;
            let m = state.store.mailbox(id)?;
            // Only an incoming read can spend this turn. An outbox-only
            // push can still send independent messages while it is pending.
            if m.get::<bool>("reconcileYield")? == Some(true) {
                return Ok(());
            }
            if let Some(at) = m.get::<i64>("reconcileRetryAfter")? {
                // A clock change must not hold up Sent lookups indefinitely.
                if (1..=RECONCILE_PAUSE).contains(&at.saturating_sub(now())) {
                    return Ok(());
                }
                m.clear("reconcileRetryAfter")?;
            }
            let mut uncertain = m.uncertain_sends()?;
            // The others were stopped before they left this device.
            uncertain.retain(|pending| pending.submitted);
            if uncertain.is_empty() {
                return Ok(());
            }
            let start = m.get::<usize>("reconcileStart")?.unwrap_or(0) % uncertain.len();
            (uncertain, start)
        };
        let mut next = start;
        let mut remaining = uncertain.len();
        let mut interrupted = None;
        for pending in uncertain
            .iter()
            .cycle()
            .skip(start)
            .take(uncertain.len().min(4))
        {
            check(cancel)?;
            let current = next;
            next = (next + 1) % remaining;
            let proof = match &pending.expected_sender {
                Some(sender) => {
                    let checked = self.lock()?.store.mailbox(id)?.checked_uncertain(pending)?;
                    client.reconcile_attempt(
                        &pending.internet_id,
                        sender,
                        SentSearch {
                            progress: Some(&checked),
                            gmail_history: pending.gmail_history.as_deref(),
                        },
                    )
                }
                None => client.reconcile(&pending.internet_id).map(SentLookup::from),
            };
            match proof {
                Ok(
                    SentLookup::Continue(checked)
                    | SentLookup::Missing(checked)
                    | SentLookup::Inconclusive(checked),
                ) if !checked.is_empty() => {
                    self.lock()?
                        .store
                        .mailbox_mut(id)?
                        .continue_uncertain(pending, &checked)?;
                }
                Ok(SentLookup::Found(uid)) => {
                    self.lock()?
                        .store
                        .mailbox_mut(id)?
                        .confirm_sent_item(&pending.internet_id, Some(&uid))?;
                    // The next item takes the confirmed item's position.
                    remaining -= 1;
                    next = if current < remaining { current } else { 0 };
                }
                Err(e @ (Remote::WindowClosed | Remote::Offline)) => {
                    interrupted = Some(e);
                    break;
                }
                // One Sent item can be inaccessible or keep returning 5xx.
                // End this batch and rotate it behind other pending reads.
                // Independent queued messages and incoming sync may proceed.
                Err(Remote::Forbidden | Remote::Server) => break,
                Err(
                    e @ (Remote::RateLimited { .. }
                    | Remote::Unauthorized
                    | Remote::AccountMismatch
                    | Remote::AddressChanged
                    | Remote::Certificate),
                ) => return Err(self.network_error(id, e)),
                // A negative lookup cannot prove a send failed.
                _ => {}
            }
        }
        let state = self.lock()?;
        let m = state.store.mailbox(id)?;
        m.set("reconcileStart", &next)?;
        interrupted.map_or(Ok(()), |error| Err(error.into()))
    }

    fn check_sources<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        job: &Delivery,
        cancel: &Cancel,
    ) -> spoke_sync::Result<Option<SendOutcome>> {
        // A different client may have sent the original and
        // replaced every searchable Message-ID. Recheck that
        // the source is still an unsent draft.
        for source in job.missing_copies.iter().filter(|copy| copy.check_source) {
            if cancel.load(Ordering::Acquire) {
                return Ok(Some(SendOutcome::Retry { at: now() }));
            }
            if !source.sender.is_empty()
                && let Some(item) = &source.item
                && client.draft_by_id(item)?.is_some()
            {
                continue;
            }
            self.lock()
                .and_then(|mut state| {
                    settle(state.store.mailbox_mut(id)?.hold_missing_source(
                        job,
                        &source.internet_id,
                        now(),
                    ))
                })
                .map_err(|_| Remote::Ambiguous)?;
            return Ok(Some(SendOutcome::Failed));
        }
        Ok(None)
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
        let (mut job, parent, account, _delivery) = {
            let mut state = self.lock()?;
            let m = state.store.mailbox_mut(id)?;
            let delivery = self.delivery_stopped.read().map_err(|_| Error::Internal)?;
            if *delivery {
                return Ok(());
            }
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
            (job, parent, m.account.clone(), delivery)
        };
        // The parent ticket is never a message. No image, MIME body or
        // provider submission may be created for the group.
        let mut options = match if job.is_separate() {
            Ok(spoke_sync::DeliveryOptions::default())
        } else {
            prepare(&job)
        } {
            Ok(options) => options,
            Err(error) => {
                let outcome = SendOutcome::Retry { at: now() + 20 };
                settle(self.lock()?.store.mailbox_mut(id)?.settle(&job, outcome))?;
                return Err(error);
            }
        };
        // The HTML alternative can exceed the size limit even when the
        // original message fits. Check before the final draft comparison.
        let too_large = |choices: &spoke_sync::DeliveryOptions| {
            matches!(
                spoke_sync::outgoing_from(
                    &account,
                    &job.sender,
                    &job.draft,
                    parent.as_ref(),
                    &job.internet_id,
                    choices
                ),
                Err(Remote::TooLarge)
            )
        };
        if (options.pixel_url.is_some() || options.spoke_footer) && too_large(&options) {
            // Preserve the explicit image choice if removing the optional
            // signature alone gets the message under the limit.
            options.spoke_footer = false;
            if options.pixel_url.is_some() && too_large(&options) {
                options.pixel_url = None;
            }
        }
        let mut included_image = false;
        // Only a failed preflight, local connection failure or definite
        // provider refusal permits retry. A lost response stays ambiguous.
        let mut earlier = None;
        let mut provider_id = None;
        let mut reviewed = ReviewedMatches::new();
        let decision = preflight(client, &job, cancel, &mut reviewed).and_then(|decision| {
            if job.is_separate() && matches!(decision, Decision::Send) {
                if let Some(outcome) = self.check_sources(id, client, &job, cancel)? {
                    return Ok(Decision::Stop(outcome));
                }
                if cancel.load(Ordering::Acquire) {
                    return Ok(Decision::Stop(SendOutcome::Retry { at: now() }));
                }
                client.check_sender(&job.sender)?;
            }
            Ok(decision)
        });
        let decision = match decision {
            Ok(Decision::Send) if job.is_separate() => {
                job.checked_separate_sources();
                if !self
                    .lock()?
                    .store
                    .mailbox_mut(id)?
                    .begin_group_lookup(&mut job, now())?
                {
                    return Ok(());
                }
                match remove_group_draft(client, &mut job, cancel) {
                    Ok(GroupDraft::Removed) => {
                        if !self
                            .lock()?
                            .store
                            .mailbox_mut(id)?
                            .confirm_separate_removal(&mut job)?
                        {
                            return Ok(());
                        }
                        Ok(Decision::Send)
                    }
                    // Another client could have sent the draft between the Sent
                    // check and this lookup. Before accepting a reviewed absence,
                    // check Sent again using the references captured at pickup.
                    Ok(GroupDraft::Absent) if job.copy.is_some() => {
                        let mut latest = ReviewedMatches::new();
                        match check_missing_copies(client, &job, cancel, &mut latest) {
                            Ok(Decision::Send) if !latest.is_subset(&reviewed) => {
                                Ok(Decision::Stop(SendOutcome::Missing))
                            }
                            other => other,
                        }
                    }
                    Ok(GroupDraft::Absent) => Ok(Decision::Send),
                    // An unacknowledged DELETE is not evidence of absence.
                    // Keep the reference. The next pickup compares the draft
                    // again and holds for review if it has actually disappeared.
                    Err(Remote::Ambiguous) => Ok(Decision::Stop(SendOutcome::Retry {
                        at: retry_at(Remote::Ambiguous),
                    })),
                    Err(Remote::NotFound) => Ok(Decision::Stop(SendOutcome::Missing)),
                    Err(Remote::Conflict) => Ok(Decision::Stop(SendOutcome::Conflict)),
                    Err(Remote::WindowClosed) => {
                        Ok(Decision::Stop(SendOutcome::Retry { at: now() }))
                    }
                    Err(error) => Err(error),
                }
            }
            other => other,
        };
        let result = match decision {
            Ok(Decision::Stop(outcome)) => Ok(outcome),
            Ok(Decision::Found(id, uid)) if id == job.internet_id => {
                provider_id = Some(uid);
                Ok(SendOutcome::Submitted)
            }
            Ok(Decision::Found(id, uid)) => {
                earlier = Some((id.to_owned(), uid));
                Ok(SendOutcome::Failed)
            }
            Ok(Decision::Continue(candidate, checked)) => {
                return settle(self.lock()?.store.mailbox_mut(id)?.continue_preflight(
                    &job,
                    candidate,
                    &checked,
                    now(),
                ));
            }
            Ok(Decision::ReviewCopy(candidate)) => {
                return settle(self.lock()?.store.mailbox_mut(id)?.hold_missing_source(
                    &job,
                    candidate,
                    now(),
                ));
            }
            Ok(Decision::SentCopy(copy, message)) => {
                let mut state = self.lock()?;
                let mailbox = state.store.mailbox_mut(id)?;
                let touched = match mailbox.settle_found_copy(&job, copy, &message) {
                    Err(spoke_store::Error::Conflict) => return Ok(()),
                    result => result?,
                };
                state.changed(
                    touched
                        .into_iter()
                        .map(|thread_id| ThreadKey {
                            account_id: id.to_owned(),
                            thread_id,
                        })
                        .collect(),
                );
                return Ok(());
            }
            Ok(Decision::Send) if job.is_separate() => {
                let mut state = self.lock()?;
                if state.store.mailbox_mut(id)?.expand_separate(&job, now())? {
                    state.draft_changed(&job.draft);
                }
                return Ok(());
            }
            Ok(Decision::Send) => client
                .submit_from_checked(
                    &job.sender,
                    &job.draft,
                    parent.as_ref(),
                    &job.internet_id,
                    &options,
                    || {
                        if let Some(outcome) = self.check_sources(id, client, &job, cancel)? {
                            return Ok(Some(outcome));
                        }
                        let hold = final_check(client, &job, parent.as_ref(), cancel)?;
                        if hold.is_some() {
                            return Ok(hold);
                        }
                        let allowed = self
                            .lock()
                            .and_then(|mut state| {
                                Ok(state.store.mailbox_mut(id)?.may_submit(&job, now())?)
                            })
                            .map_err(|_| Remote::Ambiguous)?;
                        if !allowed {
                            return Ok(Some(SendOutcome::Failed));
                        }
                        if cancel.load(Ordering::Acquire) {
                            return Ok(Some(SendOutcome::Retry { at: now() }));
                        }
                        included_image = options.pixel_url.is_some();
                        Ok(None)
                    },
                )
                .map(|submission| match submission {
                    Submission::Held(reason) => reason,
                    Submission::Accepted { provider_id: item } => {
                        provider_id = item;
                        SendOutcome::Submitted
                    }
                }),
            // A failed Sent lookup happens before submission. Hold this
            // ticket for another check, but keep reading the same account.
            Err(Remote::Server) if !account.provider.is_standard() => Ok(SendOutcome::Retry {
                at: retry_at(Remote::Server),
            }),
            Err(e) => Err(e),
        };
        let outcome = match result {
            Ok(outcome) => outcome,
            // Revocation can race with another client sending the provider
            // draft. Keep the missing-copy warning even if the alias is gone.
            Err(Remote::SenderUnavailable) if job.copy.is_some() => {
                match final_check(client, &job, parent.as_ref(), cancel) {
                    Ok(Some(outcome)) => outcome,
                    Ok(None) => SendOutcome::Failed,
                    Err(_) => SendOutcome::Unknown,
                }
            }
            Err(Remote::Ambiguous) => SendOutcome::Unknown,
            Err(e) if temporary(e) => SendOutcome::Retry { at: retry_at(e) },
            Err(_) => SendOutcome::Failed,
        };
        {
            let mut state = self.lock()?;
            let mailbox = state.store.mailbox_mut(id)?;
            settle(mailbox.settle_delivery_with_item(
                &job,
                outcome,
                included_image,
                provider_id.as_deref(),
            ))?;
            if let Some((id, uid)) = earlier {
                mailbox.confirm_sent_item(&id, Some(&uid))?;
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
        incoming: Option<&mut SyncState>,
    ) -> Result<()> {
        let lookup = self.reconcile_outbox(id, client, cancel);
        let sent_interrupted = lookup.is_err();
        let result = lookup.and_then(|_| self.flush_writes(id, client, cancel));
        // Reserve a read only when an incoming check actually lost its turn.
        // An outbox-only caller can retry independently when connectivity returns.
        if let Some(cursor) = incoming
            && matches!(
                result,
                Err(Error::Offline | Error::Cancelled | Error::Uncertain)
            )
            && !cancel.load(Ordering::Acquire)
        {
            let state = self.lock()?;
            let m = state.store.mailbox(id)?;
            if sent_interrupted {
                // Leave unrelated queued messages eligible. A sparse wake can
                // arrive well after the short pause for a failing Sent lookup.
                m.set("reconcileYield", &true)?;
                m.set(
                    "reconcileRetryAfter",
                    &now().saturating_add(RECONCILE_PAUSE),
                )?;
            } else {
                cursor.read_first = true;
                m.set("sync", cursor)?;
            }
        }
        result
    }

    fn flush_writes<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        self.send_next(id, client, cancel)?;
        self.push_changes(id, client, cancel)?;
        check(cancel)?;
        let pending = self
            .lock()?
            .store
            .mailbox_mut(id)?
            .next_reply_check(now())?;
        if let Some(item) = pending {
            let verified = match client.verify_sent_headers(
                &item.uid,
                &item.original,
                &item.wire,
                &item.sender,
            ) {
                Ok(matches) => matches,
                Err(Remote::NotFound) => false,
                Err(Remote::Server) => return Ok(()),
                Err(e) if temporary(e) => return Err(self.network_error(id, e)),
                Err(_) => false,
            };
            check(cancel)?;
            self.lock()?
                .store
                .mailbox_mut(id)?
                .resolve_reply_check(&item, verified)?;
        }
        Ok(())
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
                client.imap_change(
                    &change.uid,
                    &change.action,
                    &change.internet_id,
                    &mut |first| {
                        if cancel.load(Ordering::Acquire) {
                            return Err(Remote::WindowClosed);
                        }
                        let state = self.lock().map_err(|_| Remote::Server)?;
                        let mailbox = state
                            .store
                            .mailbox(id)
                            .map_err(|_| Remote::AccountMismatch)?;
                        mailbox
                            .record_move_bound(change.seq, &change.uid, first)
                            .map_err(|_| Remote::Server)
                    },
                )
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
                    mailbox.missing_move_source(change.seq)?;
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
    ) -> spoke_sync::Result<DraftWrite> {
        let item = &job.delivery;
        let encode = |r: &RemoteDraft| {
            serde_json::to_string(r)
                .map(DraftWrite::Saved)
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
            )?
            .ok_or(Remote::NotFound)?;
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
                return if let Some(r) = reference
                    && client.delete_existing_draft(r)?
                {
                    Ok(DraftWrite::Deleted)
                } else {
                    Ok(DraftWrite::Gone)
                };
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
                        Ok(DraftWrite::Gone)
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
