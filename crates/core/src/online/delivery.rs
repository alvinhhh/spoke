//! The network is never called with the store locked. Every durable claim is
//! settled, even when the local parent disappeared or the request was cancelled.
use super::*;
use spoke_store::{DraftOutcome, DraftSync, SendOutcome};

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
        let uncertain = self.lock()?.store.mailbox(id)?.uncertain_sends()?;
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
            match client.reconcile(&pending.internet_id) {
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

    fn send_next<T: Transport>(&self, id: &str, client: &Client<T>, cancel: &Cancel) -> Result<()> {
        check(cancel)?;
        let (job, parent) = {
            let mut state = self.lock()?;
            let m = state.store.mailbox_mut(id)?;
            let Some(job) = m.claim(now())? else {
                return Ok(());
            };
            let Ok(parent) = compose::parent(m, &job) else {
                m.settle(&job, SendOutcome::Failed)?;
                return Ok(());
            };
            (job, parent)
        };
        // Only a provider refusal or a failed preflight permits an automatic
        // retry. All transport errors after submission become Ambiguous.
        let result = match client.reconcile(&job.internet_id) {
            Ok(Some(_)) => Ok(()),
            Ok(None) if cancel.load(Ordering::Acquire) => {
                let mut state = self.lock()?;
                settle(
                    state
                        .store
                        .mailbox_mut(id)?
                        .settle(&job, SendOutcome::Retry { at: now() }),
                )?;
                return Err(Error::Cancelled);
            }
            Ok(None) => client.send(&job.draft, parent.as_ref(), &job.internet_id),
            Err(e) => Err(e),
        };
        let outcome = match result {
            Ok(()) => SendOutcome::Submitted,
            Err(Remote::Ambiguous) => SendOutcome::Unknown,
            Err(e) if temporary(e) => SendOutcome::Retry { at: retry_at(e) },
            Err(_) => SendOutcome::Failed,
        };
        settle(self.lock()?.store.mailbox_mut(id)?.settle(&job, outcome))?;
        if let Err(e) = result
            && (temporary(e) || e == Remote::Ambiguous)
        {
            return Err(self.network_error(id, e));
        }
        Ok(())
    }

    pub(super) fn push<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<()> {
        self.reconcile_outbox(id, client, cancel)?;
        self.send_next(id, client, cancel)?;
        for _ in 0..8 {
            check(cancel)?;
            let change = self.lock()?.store.mailbox_mut(id)?.take_pending()?;
            let Some(change) = change else { break };
            let mut result = client.mutate(&change.uid, &change.action);
            if result == Err(Remote::Conflict) && !cancel.load(Ordering::Acquire) {
                // Re-read the revision once after a conditional write loses a race.
                result = client.mutate(&change.uid, &change.action);
            }
            {
                let mut state = self.lock()?;
                state.store.mailbox(id)?.complete_pending(
                    change.seq,
                    result.is_ok(),
                    result.is_err_and(temporary),
                )?;
                if result.is_err_and(|e| !temporary(e)) {
                    state.changed(vec![ThreadKey {
                        account_id: id.to_owned(),
                        thread_id: change.thread_id,
                    }]);
                }
            }
            if result == Err(Remote::Server) {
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
        let outcome = match &result {
            Ok(Some(reference)) => DraftOutcome::Saved(reference),
            Ok(None) => DraftOutcome::Removed,
            Err(Remote::Conflict | Remote::NotFound | Remote::Unsupported) => {
                DraftOutcome::Conflict
            }
            Err(Remote::Invalid | Remote::TooLarge | Remote::Forbidden) => DraftOutcome::Rejected,
            Err(e) if temporary(*e) => DraftOutcome::Retry { at: retry_at(*e) },
            Err(_) => DraftOutcome::Unknown,
        };
        settle(
            self.lock()?
                .store
                .mailbox(id)?
                .settle_draft(&job, outcome, now()),
        )?;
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
        let mut old = job
            .remote
            .as_deref()
            .map(serde_json::from_str::<RemoteDraft>)
            .transpose()
            .map_err(|_| Remote::Conflict)?;
        if job.reconcile {
            // A timed-out create may still be propagating. Never POST a second
            // copy merely because a query came back empty.
            let reference = client
                .find_draft(&item.internet_id)?
                .ok_or(Remote::Ambiguous)?;
            let copy = client.get_draft(&reference)?;
            if !job.wrote_draft(&copy) {
                return Err(Remote::Conflict);
            }
            old = Some(reference);
        }
        let parent = if job.discard {
            None
        } else {
            let state = self.lock().map_err(|_| Remote::Conflict)?;
            let m = state
                .store
                .mailbox(id)
                .map_err(|_| Remote::AccountMismatch)?;
            compose::parent(m, item).map_err(|_| Remote::Conflict)?
        };
        let encode = |r: &RemoteDraft| {
            serde_json::to_string(r)
                .map(Some)
                .map_err(|_| Remote::Ambiguous)
        };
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
            let r =
                client.save_draft(&item.draft, parent.as_ref(), &item.internet_id, reference)?;
            encode(&r)
        };
        match write(old.as_ref()) {
            Err(Remote::Conflict) if old.is_some() => {
                let reference = old.as_ref().ok_or(Remote::Conflict)?;
                let Some(latest) = client.refresh_draft(reference)? else {
                    return if job.discard {
                        Ok(None)
                    } else {
                        Err(Remote::Conflict)
                    };
                };
                let copy = client.get_draft(&latest)?;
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
