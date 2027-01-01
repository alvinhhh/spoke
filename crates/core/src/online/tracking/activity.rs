use super::*;
use spoke_store::tracking::OpenActivityRow;

const CHECK_LIMIT: usize = 12;
const FEED_LIMIT: usize = 100;
const REFRESH_BUDGET: Duration = Duration::from_secs(3);

struct Source {
    id: String,
    generation: String,
    origin: String,
    partial: bool,
    blocked: bool,
}

impl Source {
    fn current(&self, m: &Mailbox) -> Result<bool> {
        if m.generation != self.generation {
            return Ok(false);
        }
        Ok(m.activity_origin(now())?.as_ref() == Some(&self.origin))
    }
}

impl Engine {
    pub(crate) fn open_activity(
        &self,
        account: Option<&str>,
        refresh: bool,
        status_only: bool,
        cancel: &Cancel,
    ) -> Result<Value> {
        let deadline = Instant::now() + REFRESH_BUDGET;
        self.activity_with(account, refresh, status_only, cancel, |client, secret| {
            client.status_before(secret, deadline)
        })
    }

    pub(super) fn activity_with(
        &self,
        account: Option<&str>,
        refresh: bool,
        status_only: bool,
        cancel: &Cancel,
        mut status: impl FnMut(&Opens, &Capability) -> spoke_sync::Result<Option<Load>>,
    ) -> Result<Value> {
        check(cancel)?;
        if status_only && refresh {
            return Err(Error::Invalid);
        }
        let mut sources = Vec::new();
        let mut pending = Vec::new();
        {
            let state = self.lock()?;
            if let Some(id) = account {
                state.store.mailbox(id)?;
            }
            for m in state
                .store
                .iter()
                .filter(|m| account.is_none_or(|id| m.account.id == id))
            {
                let Some(origin) = m.activity_origin(now())? else {
                    continue;
                };
                let mut partial = false;
                if refresh && !m.account.sample {
                    let checks = m.image_checks(&origin, now(), CHECK_LIMIT + 1)?;
                    if m.status()?.1 {
                        partial = !checks.is_empty();
                    } else {
                        for (rank, (event, checked)) in checks.into_iter().enumerate() {
                            pending.push((checked, rank, sources.len(), event));
                        }
                    }
                }
                sources.push(Source {
                    id: m.account.id.clone(),
                    generation: m.generation.clone(),
                    origin,
                    partial,
                    blocked: false,
                });
            }
        }

        // A single explicit refresh has a small budget across all accounts.
        // Interleave equally recent mailboxes and carry the rotation across
        // refreshes. Never include multiple image capabilities in a request.
        let start = Instant::now();
        pending.sort_unstable();
        let mut checked = 0;
        for (_, _, index, event) in pending {
            check(cancel)?;
            let source = &mut sources[index];
            if source.blocked {
                continue;
            }
            if checked == CHECK_LIMIT || start.elapsed() >= REFRESH_BUDGET {
                source.partial = true;
                continue;
            }
            // Only requests made against the service spend the shared budget.
            let result = self.refresh_image(source, &event, cancel, &mut |client, secret| {
                checked += 1;
                status(client, secret)
            });
            check(cancel)?;
            if let Err(error) = result {
                source.partial = true;
                // A malformed or revoked event says nothing about the next one.
                source.blocked = matches!(
                    error,
                    Error::Offline
                        | Error::RateLimited
                        | Error::Certificate
                        | Error::SyncBusy
                        | Error::Denied
                ) || match self.lock()?.store.mailbox(&source.id) {
                    Ok(m) => !source.current(m)? || m.status()?.1,
                    Err(_) => true,
                };
            }
        }

        // Re-read the current scope. A removal or change to a different
        // service during another account's request must hide the old rows.
        let mut rows = Vec::new();
        let mut enabled = false;
        let mut partial = false;
        let state = self.lock()?;
        let clock = now();
        for source in sources {
            check(cancel)?;
            let Ok(m) = state.store.mailbox(&source.id) else {
                continue;
            };
            if !source.current(m)? {
                continue;
            }
            enabled = true;
            partial |= source.partial;
            if !status_only {
                if m.account.sample {
                    sample_activity(m, clock, &mut rows)?;
                } else {
                    rows.extend(m.image_activity(&source.origin, clock)?);
                }
            }
        }
        drop(state);
        rows.sort_unstable_by(|a, b| {
            b.last_load_at
                .cmp(&a.last_load_at)
                .then_with(|| a.account_id.cmp(&b.account_id))
                .then_with(|| a.event_id.cmp(&b.event_id))
        });
        rows.truncate(FEED_LIMIT);
        check(cancel)?;
        Ok(json!({"accountId":account,"enabled":enabled,"partial":enabled && partial,"rows":rows}))
    }

    fn refresh_image(
        &self,
        source: &Source,
        event: &str,
        cancel: &Cancel,
        status: &mut impl FnMut(&Opens, &Capability) -> spoke_sync::Result<Option<Load>>,
    ) -> Result<()> {
        let state = self.lock()?;
        let m = state.store.mailbox(&source.id)?;
        if m.account.sample || !source.current(m)? || m.status()?.1 {
            return Err(Error::Unavailable);
        }
        let grant = m.image_grant(event, &source.origin, now())?;
        if !matches!(grant.event.state.as_str(), "active" | "missing") {
            return Err(Error::Unavailable);
        }
        let client = Opens::new(&source.origin)?;
        let secret = Capability::parse(&grant.secret)?;
        // Reading status must not take the sync lease. A revoke or mailbox
        // removal can proceed while the service is slow. The write below
        // checks the generation, origin, state and original capability.
        if self
            .busy
            .lock()
            .map_err(|_| Error::Internal)?
            .contains(&source.id)
        {
            return Err(Error::SyncBusy);
        }
        check(cancel)?;
        let millis = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
        m.mark_image_check(&grant, millis as i64)?;
        drop(state);

        check(cancel)?;
        let update = match status(&client, &secret).map_err(Error::from)? {
            None => Update::Missing,
            Some(load) => Update::Loaded {
                first: load.first_load_at,
                last: load.last_load_at,
                source: load.last_load_source,
                expires: load.expires_at,
            },
        };
        check(cancel)?;
        let state = self.lock()?;
        let m = state.store.mailbox(&source.id)?;
        if !source.current(m)? {
            return Err(Error::Conflict);
        }
        m.image_update(&grant, now(), update)?;
        Ok(())
    }
}

fn sample_activity(m: &Mailbox, now: i64, rows: &mut Vec<OpenActivityRow>) -> Result<()> {
    // Only the bundled sent examples get simulated loads. A draft the
    // user writes in sample mode never generates fictitious feedback.
    if !m.get::<bool>("seeded")?.unwrap_or(false) {
        return Ok(());
    }
    for (id, delay) in [
        ("w4", 99_000),
        ("ex1", 246_000),
        ("ex2", 241_000),
        ("ex3", 354_000),
        ("ex4", 420_000),
    ] {
        let message = match m.message(id) {
            Err(spoke_store::Error::Unavailable) => continue,
            result => result?,
        };
        let last = message.at.saturating_add(delay);
        if message.folder != "sent"
            || last > now
            || message.at <= now - spoke_store::tracking::LIFETIME
        {
            continue;
        }
        rows.push(OpenActivityRow {
            account_id: m.account.id.clone(),
            event_id: format!("sample-{id}"),
            first_load_at: message.at + 600,
            last_load_at: last,
            last_load_source: None,
            recipient: message.to.first().cloned(),
            recipient_count: message.to.len() as u32,
            subject: message.subject,
            thread_id: Some(message.thread_id),
            sample: true,
        });
    }
    Ok(())
}
