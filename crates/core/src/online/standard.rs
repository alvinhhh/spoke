//! Passwords for standard mail accounts live in the OS vault. Rust keeps
//! only the validated destinations and usernames in the encrypted mailbox.
use super::*;
use spoke_sync::standard::{MailProtocol, MailServerSettings};

impl ServerPassword {
    pub(crate) fn server(
        self,
        settings: MailServerSettings,
        deadline: Instant,
        cancel: Cancel,
    ) -> spoke_sync::Result<spoke_sync::standard::Server> {
        let (incoming, outgoing) = match self {
            Self::Shared(password) => (password, None),
            Self::Separate { incoming, outgoing } => (incoming, Some(outgoing)),
        };
        spoke_sync::standard::Server::with_outgoing_password(
            settings, incoming, outgoing, deadline, cancel,
        )
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Checkpoint {
    anchor: Option<String>,
    next: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rechecked: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change_started: Option<i64>,
    #[serde(default)]
    incomplete: bool,
    #[serde(default)]
    failures: u8,
    // Count pages that still owe POP content, even if new mail arrived.
    // Keep this apart from failures that release the live alert hold.
    #[serde(default)]
    pop_interruptions: u8,
    // Some means a previous pass accounted for every UIDL. Carry even an
    // empty set across pages to distinguish older mid-import checkpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pop_waiting: Option<Vec<String>>,
    // Running out of time alone doesn't end a live refresh's alert hold.
    #[serde(default)]
    only_deadlines: bool,
    #[serde(default)]
    expirations: u8,
    #[serde(default)]
    retry_after: i64,
}

fn can_start_page(provider: Provider, remaining: Duration) -> bool {
    // Each POP3 page reconnects and lists the maildrop. Don't spend a
    // deferred message's only TOP attempt in the last seconds of a refresh.
    let reserve = if provider == Provider::Pop3 {
        Duration::from_secs(5)
    } else {
        Duration::from_millis(500)
    };
    remaining >= reserve
}

pub(super) fn change_started(m: &Mailbox) -> Result<Option<i64>> {
    Ok(m.get::<Checkpoint>("sync")?
        .filter(|s| (s.failures == 0 || s.only_deadlines) && s.retry_after <= now())
        .and_then(|s| s.change_started))
}

pub(super) fn stored(m: &Mailbox) -> Result<MailServerSettings> {
    if m.account.sample || !m.account.provider.is_standard() {
        return Err(Error::WrongAccount);
    }
    let settings: MailServerSettings = m.get("serverSettings")?.ok_or(Error::Unavailable)?;
    if settings.email != m.account.email
        || settings.provider != m.account.provider
        || identity(settings.provider, &settings.subject()?) != m.account.id
    {
        return Err(Error::WrongAccount);
    }
    Ok(settings)
}

fn reset_outgoing(m: &Mailbox) -> Result<()> {
    m.clear("outgoingError")?;
    m.clear("smtpFailures")?;
    m.clear("smtpRetryAfter")?;
    Ok(())
}

impl Engine {
    fn submit_standard<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        cancel: &Cancel,
    ) -> Result<Option<Error>> {
        let earlier = {
            let state = self.lock()?;
            let m = state.store.mailbox(id)?;
            let issue = m.get::<String>("outgoingError")?;
            if issue.as_deref() == Some("smtpLogin")
                || m.get::<i64>("smtpRetryAfter")?.unwrap_or(0) > now()
            {
                return Ok(None);
            }
            issue
        };
        let result = self.send_next(id, client, cancel);
        check(cancel)?;
        let state = self.lock()?;
        let m = state.store.mailbox(id)?;
        match result {
            Ok(()) => {
                if earlier.is_some() {
                    reset_outgoing(m)?;
                }
                Ok(None)
            }
            Err(Error::Unauthorized) => {
                m.set("outgoingError", &"smtpLogin")?;
                Ok(Some(Error::SmtpLogin))
            }
            Err(Error::Offline | Error::RateLimited | Error::Cancelled) => {
                let failures = m
                    .get::<u8>("smtpFailures")?
                    .unwrap_or(0)
                    .saturating_add(1)
                    .min(6);
                let delay = (60_i64 << (failures - 1)).min(1800);
                m.set("outgoingError", &"smtpUnavailable")?;
                m.set("smtpFailures", &failures)?;
                m.set("smtpRetryAfter", &(now() + delay))?;
                Ok(Some(Error::SmtpUnavailable))
            }
            Err(Error::Uncertain) => Ok(Some(Error::Uncertain)),
            Err(error) => Err(error),
        }
    }

    fn check_move<T: Transport>(
        &self,
        id: &str,
        client: &Client<T>,
        uid: &str,
        cancel: &Cancel,
    ) -> Result<bool> {
        check(cancel)?;
        let present = client.imap_present(uid);
        check(cancel)?;
        let state = self.lock()?;
        let m = state.store.mailbox(id)?;
        match present {
            Ok(present) => m.verify_move(uid, present)?,
            Err(e) => {
                // Keep a refused lookup visible and avoid starving later checks.
                m.defer_recheck(uid, now() + 60)?;
                if matches!(
                    e,
                    Remote::Offline
                        | Remote::Unauthorized
                        | Remote::RateLimited { .. }
                        | Remote::WindowClosed
                        | Remote::AccountMismatch
                        | Remote::Certificate
                ) {
                    drop(state);
                    return Err(self.network_error(id, e));
                }
            }
        }
        Ok(m.move_to_verify(now())?.is_some()
            || (m.get::<i64>("writeRetryAfter")?.unwrap_or_default() <= now()
                && m.ready_edits()? > 0))
    }

    pub(crate) fn server_settings(&self, id: &str) -> Result<MailServerSettings> {
        stored(self.lock()?.store.mailbox(id)?)
    }

    pub(crate) fn connect_servers(
        &self,
        server: &impl MailProtocol,
        expected: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Value> {
        self.enroll_servers(server, expected, cancel, false)
    }

    pub(crate) fn prepare_servers(
        &self,
        server: &impl MailProtocol,
        expected: Option<&str>,
        cancel: &Cancel,
    ) -> Result<Value> {
        self.enroll_servers(server, expected, cancel, true)
    }

    fn enroll_servers(
        &self,
        server: &impl MailProtocol,
        expected: Option<&str>,
        cancel: &Cancel,
        wait_for_vault: bool,
    ) -> Result<Value> {
        check(cancel)?;
        let settings = server.settings().clone().validated()?;
        let id = identity(settings.provider, &settings.subject()?);
        if expected.is_some_and(|old| old != id) || &settings != server.settings() {
            return Err(Error::WrongAccount);
        }
        let registered =
            {
                let s = self.lock()?;
                if expected.is_some() {
                    stored(s.store.mailbox(&id)?)?;
                }
                if s.store.accounts().iter().any(|a| {
                    !a.sample && a.email.eq_ignore_ascii_case(&settings.email) && a.id != id
                }) {
                    return Err(Error::WrongAccount);
                }
                if !self
                    .busy
                    .lock()
                    .map_err(|_| Error::Internal)?
                    .insert(id.clone())
                {
                    return Err(Error::Conflict);
                }
                s.store.mailbox(&id).ok().map(|m| m.generation.clone())
            };
        let _lease = Lease(&self.busy, id.clone());
        check(cancel)?;
        let result = server.probe();
        check(cancel)?;
        match result {
            Err(Remote::WindowClosed) => return Err(Error::Offline),
            other => other?,
        };
        let mut s = self.lock()?;
        check(cancel)?;
        if s.store.mailbox(&id).ok().map(|m| &m.generation) != registered.as_ref()
            || s.store
                .accounts()
                .iter()
                .any(|a| !a.sample && a.email.eq_ignore_ascii_case(&settings.email) && a.id != id)
        {
            return Err(Error::WrongAccount);
        }
        // An Add Account attempt can also resolve to a known mailbox. In
        // either case keep its saved failure state until the vault commits.
        s.reconnects.remove(&id);
        if let Some(generation) = registered {
            let m = s.store.mailbox(&id)?;
            // Older builds could stop after registering the ID but before
            // storing its settings. Only an authenticated Add Account with
            // the same full server identity can repair that missing record.
            if expected.is_none()
                && !m.account.sample
                && m.account.provider == settings.provider
                && m.account.email == settings.email
                && m.get::<MailServerSettings>("serverSettings")?.is_none()
            {
                m.set("serverSettings", &settings)?;
            }
            if stored(m)? != settings {
                return Err(Error::WrongAccount);
            }
            if wait_for_vault {
                let receipt = spoke_store::random_id();
                let result = json!({"account": m.account, "receipt": receipt});
                s.reconnects.insert(
                    id,
                    ServerReconnect {
                        receipt,
                        generation,
                        expires: Instant::now() + Duration::from_secs(300),
                    },
                );
                return Ok(result);
            }
            m.resume_servers()?;
        } else {
            s.store.register_server(
                Account {
                    id: id.clone(),
                    provider: settings.provider,
                    email: settings.email.clone(),
                    name: settings.email.clone(),
                    aliases: vec![],
                    signature: String::new(),
                    sample: false,
                },
                &settings,
            )?;
        }
        s.changed(vec![]);
        let account = &s.store.mailbox(&id)?.account;
        if wait_for_vault {
            Ok(json!({"account": account, "receipt": null}))
        } else {
            value(account)
        }
    }

    pub(crate) fn resume_servers(&self, id: &str, receipt: &str, cancel: &Cancel) -> Result<Value> {
        let mut s = self.lock()?;
        check(cancel)?;
        let pending = s.reconnects.get(id).ok_or(Error::Conflict)?;
        let m = s.store.mailbox(id)?;
        if pending.receipt != receipt
            || pending.generation != m.generation
            || pending.expires <= Instant::now()
            || self.busy.lock().map_err(|_| Error::Internal)?.contains(id)
        {
            return Err(Error::Conflict);
        }
        // The account ID includes every validated server setting. Verify the
        // binding again in case the caller removed the mailbox while saving.
        stored(m)?;
        m.resume_servers()?;
        s.reconnects.remove(id);
        s.changed(vec![]);
        Ok(Value::Null)
    }

    pub(crate) fn sync_servers(
        &self,
        id: &str,
        app_password: ServerPassword,
        mode: SyncMode,
        cancel: &Cancel,
    ) -> Result<Value> {
        self.refresh_servers(id, mode, cancel, |settings, deadline| {
            app_password.server(settings, deadline, cancel.clone())
        })
    }

    pub(crate) fn refresh_servers<P: MailProtocol + 'static>(
        &self,
        id: &str,
        mode: SyncMode,
        cancel: &Cancel,
        connect: impl FnOnce(MailServerSettings, Instant) -> spoke_sync::Result<P>,
    ) -> Result<Value> {
        check(cancel)?;
        let (account, generation, settings) = {
            let s = self.lock()?;
            let m = s.store.mailbox(id)?;
            let settings = stored(m)?;
            if m.get("loginRequired")?.unwrap_or(false) {
                return Err(Error::Unauthorized);
            }
            if m.get::<i64>("retryAfter")?.unwrap_or(0) > now() {
                return Err(Error::RateLimited);
            }
            if !self
                .busy
                .lock()
                .map_err(|_| Error::Internal)?
                .insert(id.to_owned())
            {
                return Err(Error::Conflict);
            }
            (m.account.clone(), m.generation.clone(), settings)
        };
        let _lease = Lease(&self.busy, id.to_owned());
        let mut outgoing_error = None;
        let result = (|| {
            check(cancel)?;
            let background = mode != SyncMode::Foreground;
            let deadline = Instant::now() + Duration::from_secs(if background { 20 } else { 90 });
            let subject = settings.subject()?;
            let server = connect(settings, deadline)?;
            let provider = account.provider;
            let imap = provider == Provider::Imap;
            let mut client = Client::direct(account, server, &subject)?;
            // SMTP cannot look up ambiguous sends. Incoming Sent copies
            // reconcile them when they arrive. An SMTP failure cannot veto
            // incoming sync or pending IMAP edits.
            if mode != SyncMode::ReceiveOnly {
                outgoing_error = self.submit_standard(id, &client, cancel)?;
                self.push_changes(id, &client, cancel)?;
            }
            let mut changed = 0;
            let mut more = true;
            let mut incomplete = true;
            for _ in 0..if background { 8 } else { 1 } {
                check(cancel)?;
                if !can_start_page(provider, deadline.saturating_duration_since(Instant::now())) {
                    break;
                }
                let mut saved: Checkpoint = self
                    .lock()?
                    .store
                    .mailbox(id)?
                    .get("sync")?
                    .unwrap_or_default();
                // A lost import cursor doesn't prevent checking for new mail.
                // Keep one fresh first page and defer its continuation.
                let latest_only = saved.retry_after > now();
                // The previous POP3 listing must account for every UIDL.
                // A complete inventory may still have downloads waiting.
                let live_maildrop = provider == Provider::Pop3
                    && saved.anchor.is_some()
                    && (saved.pop_waiting.is_some() || (!saved.incomplete && saved.next.is_none()));
                let position = if latest_only {
                    None
                } else {
                    saved.next.as_deref().or(saved.anchor.as_deref())
                };
                let interruptions = saved.failures.saturating_add(saved.pop_interruptions);
                client.set_content_retry(interruptions >= 2);
                let got = client.receive(position, if position.is_none() { 16 } else { 100 });
                check(cancel)?;
                let (page, coverage) = match got.and_then(|(page, coverage)| {
                    if position.is_some()
                        && page.next.is_some()
                        && (page.next == saved.next || page.next == saved.anchor)
                    {
                        Err(Remote::Protocol)
                    } else {
                        Ok((page, coverage))
                    }
                }) {
                    Err(Remote::Expired) if position.is_some() => {
                        let mut s = self.lock()?;
                        s.mark_incomplete(id)?;
                        let m = s.store.mailbox(id)?;
                        // IMAP UID validity can change across a reconnect. Keep
                        // the cache until each old location is accounted for.
                        if m.account.provider == Provider::Imap {
                            m.mark_gap(None)?;
                        }
                        let clock = now();
                        let start =
                            relist_start(saved.change_started, saved.anchor.is_some(), clock);
                        let retry_after = if saved.anchor.is_none() {
                            restart_listing(&mut saved.expirations, clock)
                        } else {
                            saved.expirations = 0;
                            0
                        };
                        m.set(
                            "sync",
                            &Checkpoint {
                                change_started: start,
                                expirations: saved.expirations,
                                retry_after,
                                // An interrupted first import also walks cached
                                // messages, but it must never hold new alerts.
                                rechecked: (start.is_some() || m.count()? > 0).then_some(0),
                                ..Default::default()
                            },
                        )?;
                        if retry_after > clock {
                            return Ok(paused_listing(changed));
                        }
                        return Ok(
                            json!({"more":true,"changed":changed,"incomplete":true,"recovering":true}),
                        );
                    }
                    Err(Remote::WindowClosed) => {
                        // Cancellation was checked after receive. IMAP returns
                        // a page for partial progress, so this deadline left
                        // the same cursor stuck. Enable its header retry even
                        // when each attempt runs in a different process.
                        if imap {
                            let state = self.lock()?;
                            check(cancel)?;
                            saved.only_deadlines |= saved.failures == 0;
                            saved.failures = saved.failures.saturating_add(1);
                            state.store.mailbox(id)?.set("sync", &saved)?;
                        }
                        if background {
                            break;
                        }
                        return Err(Error::Offline);
                    }
                    Err(e) => {
                        self.lock()?.mark_incomplete(id)?;
                        if matches!(
                            e,
                            Remote::Protocol | Remote::Offline | Remote::TooLarge | Remote::Server
                        ) {
                            saved.only_deadlines = false;
                            saved.failures = saved.failures.saturating_add(1);
                            self.lock()?.store.mailbox(id)?.set("sync", &saved)?;
                        }
                        return Err(self.network_error(id, e));
                    }
                    Ok(value) => value,
                };
                // A dropped transfer can still save new messages or rotate
                // pending UIDLs. Carry that retry across both kinds of page.
                saved.pop_interruptions = if !imap && (page.next.is_some() || coverage.interrupted)
                {
                    interruptions
                        .saturating_add(u8::from(coverage.interrupted))
                        .min(2)
                } else {
                    0
                };
                saved.failures = 0;
                saved.only_deadlines = false;
                saved.rechecked = (saved.anchor.is_none()
                    && (saved.change_started.is_some() || saved.rechecked.is_some())
                    && page.next.is_some())
                .then(|| {
                    let prior = if latest_only {
                        0
                    } else {
                        saved.rechecked.unwrap_or_default()
                    };
                    prior.saturating_add(verified_items(&page))
                });
                let waiting = saved.pop_waiting.clone().unwrap_or_default();
                if imap {
                    saved.incomplete =
                        coverage.limited || (saved.next.is_some() && saved.incomplete);
                } else if page.next.is_none() {
                    // Only advance the inventory with its anchor. If a new
                    // arrival fails to load, it's still new when it recovers.
                    saved.pop_waiting = if page.pop_overflow && live_maildrop {
                        // A previously owed UIDL may now be outside the
                        // retry queue. Preserve the last known exclusions.
                        Some(waiting.clone())
                    } else {
                        (!page.pop_waiting.is_empty()).then(|| {
                            page.pop_waiting
                                .iter()
                                .filter(|id| !live_maildrop || waiting.contains(id))
                                .cloned()
                                .collect()
                        })
                    };
                    saved.incomplete = coverage.limited;
                } else if live_maildrop {
                    saved.pop_waiting.get_or_insert_default();
                }
                saved.change_started = change_start(
                    saved.change_started,
                    saved.anchor.is_some(),
                    page.next.is_some(),
                    now(),
                );
                saved.next.clone_from(&page.next);
                if saved.next.is_none() {
                    saved.expirations = 0;
                    saved.retry_after = 0;
                    saved.anchor = Some(
                        page.cursor
                            .clone()
                            .filter(|s| !s.is_empty())
                            .ok_or(Error::Unavailable)?,
                    );
                }
                incomplete = saved.incomplete || saved.next.is_some();
                let mut state = self.lock()?;
                check(cancel)?;
                let cursor = serde_json::to_string(&saved)?;
                let (n, pending) = if live_maildrop {
                    commit_mail_page(
                        &mut state,
                        id,
                        &page,
                        &cursor,
                        incomplete,
                        Some(&|message| !waiting.contains(&message.id)),
                    )?
                } else {
                    // An IMAP move back to Inbox also issues a new UID.
                    commit_page(&mut state, id, &page, &cursor, incomplete)?
                };
                changed += n;
                if latest_only && saved.next.is_some() {
                    return Ok(paused_listing(changed));
                }
                more = saved.next.is_some() || (pending > 0 && mode != SyncMode::ReceiveOnly);
                if saved.next.is_none() {
                    break;
                }
            }
            if imap
                && deadline.saturating_duration_since(Instant::now()) >= Duration::from_millis(500)
            {
                // A flag-only check is independent of backfill and inaccessible
                // folders. Repair a missing body only when the pass finished.
                let uid = self.lock()?.store.mailbox(id)?.move_to_verify(now())?;
                if let Some(uid) = uid {
                    more |= self.check_move(id, &client, &uid, cancel)?;
                } else if !incomplete {
                    let (repaired, again) = self.recover_one(id, &client, cancel)?;
                    changed += repaired;
                    more |= again;
                }
            }
            incomplete |= self.lock()?.store.mailbox(id)?.status()?.0;
            Ok(json!({"more":more,"changed":changed,"incomplete":incomplete}))
        })();
        let mut s = self.lock()?;
        record_result(&mut s, id, &generation, &result)?;
        record_refresh(s.store.mailbox(id)?, &result)?;
        // One refused login is enough. Automatic refresh stays paused even
        // after restart, until an explicit reconnect proves a new credential.
        if result == Err(Error::Unauthorized) {
            s.store.mailbox(id)?.set("loginRequired", &true)?;
        }
        let mut page = result?;
        if outgoing_error == Some(Error::Uncertain) {
            return Err(Error::Uncertain);
        }
        // Surface persistent SMTP trouble without slowing or suppressing
        // the normal schedule for incoming folders.
        page["outgoingError"] = value(&s.store.mailbox(id)?.get::<String>("outgoingError")?)?;
        Ok(page)
    }
}

#[cfg(test)]
mod tests;
