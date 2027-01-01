//! The generated message can contain a public image URL, never the revocation
//! credential. Nothing from a message can select where requests are sent.
use super::*;
mod activity;
use spoke_store::{
    Delivery,
    tracking::{Settings, Update},
};
use spoke_sync::{
    DeliveryOptions,
    opens::{Capability, Load, Opens},
};

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    Status {
        draft_id: Option<String>,
    },
    Configure {
        #[serde(deserialize_with = "Option::deserialize")]
        origin: Option<String>,
        pixel: bool,
        receipt: bool,
        spoke_footer: Option<bool>,
        confirmed: bool,
    },
    Choose {
        draft_id: String,
        #[serde(deserialize_with = "Option::deserialize")]
        origin: Option<String>,
        pixel: bool,
        receipt: bool,
        spoke_footer: Option<bool>,
    },
    Events {
        offset: Option<usize>,
    },
    Refresh {
        event_id: String,
        origin: String,
    },
    Revoke {
        event_id: String,
        origin: String,
    },
}

fn settings(m: &Mailbox, draft: Option<&str>) -> Result<Value> {
    settings_with_service(m, draft, option_env!("SPOKE_HOSTED_OPENS") != Some("0"))
}

fn settings_with_service(m: &Mailbox, draft: Option<&str>, offer: bool) -> Result<Value> {
    let s = m.tracking_settings(draft)?;
    let mut result = json!({"accountId":m.account.id,"sample":m.account.sample,"origin":s.origin,
              "pixel":s.pixel,"receipt":s.receipt,"spokeFooter":s.spoke_footer});
    // This is a Settings shortcut only. A draft retains exactly the choices
    // the sender made, including no tracking or a different service.
    if offer && !m.account.sample && draft.is_none() {
        result["hostedOrigin"] = json!(spoke_store::tracking::SPOKE_ORIGIN);
    }
    Ok(result)
}

impl Engine {
    pub(crate) fn tracking(&self, id: &str, cmd: Command, cancel: &Cancel) -> Result<Value> {
        self.tracking_with(id, cmd, cancel, |client, secret, revoke| {
            if revoke {
                client.revoke(secret).map(|()| None)
            } else {
                client.status(secret)
            }
        })
    }

    fn tracking_with(
        &self,
        id: &str,
        cmd: Command,
        cancel: &Cancel,
        check_service: impl FnOnce(&Opens, &Capability, bool) -> spoke_sync::Result<Option<Load>>,
    ) -> Result<Value> {
        use Command::*;
        let mut state = self.lock()?;
        check(cancel)?;
        let m = state.store.mailbox_mut(id)?;
        match cmd {
            Status { draft_id } => settings(m, draft_id.as_deref()),
            Configure {
                origin,
                pixel,
                receipt,
                spoke_footer,
                confirmed,
            } => {
                if !confirmed {
                    return Err(Error::Denied);
                }
                if self.busy.lock().map_err(|_| Error::Internal)?.contains(id) {
                    return Err(Error::Conflict);
                }
                let origin = origin
                    .map(|s| Opens::new(&s).map(|v| v.origin().to_string()))
                    .transpose()?;
                let spoke_footer = spoke_footer.unwrap_or(m.tracking_settings(None)?.spoke_footer);
                m.configure_tracking(&Settings {
                    origin,
                    pixel,
                    receipt,
                    spoke_footer,
                })?;
                settings(m, None)
            }
            Choose {
                draft_id,
                origin,
                pixel,
                receipt,
                spoke_footer,
            } => {
                let spoke_footer =
                    spoke_footer.unwrap_or(m.tracking_settings(Some(&draft_id))?.spoke_footer);
                m.choose_tracking(
                    &draft_id,
                    &Settings {
                        origin,
                        pixel,
                        receipt,
                        spoke_footer,
                    },
                )?;
                settings(m, Some(&draft_id))
            }
            Events { offset } => value(&m.image_events(now(), offset.unwrap_or(0))?),
            Refresh { .. } | Revoke { .. } => {
                let revoke = matches!(cmd, Revoke { .. });
                let (Refresh { event_id, origin } | Revoke { event_id, origin }) = cmd else {
                    return Err(Error::Invalid);
                };
                let mut grant = m.image_grant(&event_id, &origin, now())?;
                if !revoke && !matches!(grant.event.state.as_str(), "active" | "missing") {
                    return Err(Error::Unavailable);
                }
                let client = Opens::new(&origin)?;
                let secret = Capability::parse(&grant.secret)?;
                if !self
                    .busy
                    .lock()
                    .map_err(|_| Error::Internal)?
                    .insert(id.to_owned())
                {
                    return Err(Error::Conflict);
                }
                let _lease = Lease(&self.busy, id.to_owned());
                // Remember a requested removal before trying the service. Even
                // an interrupted DELETE prevents another use of this image.
                if revoke {
                    grant.event = m.image_update(&grant, now(), Update::Removing)?;
                }
                drop(state);
                check(cancel)?;
                let status = check_service(&client, &secret, revoke).map_err(|_| Error::Offline)?;
                let update = match (revoke, status) {
                    (true, _) => Update::Removed,
                    (false, None) => Update::Missing,
                    (false, Some(load)) => Update::Loaded {
                        first: load.first_load_at,
                        last: load.last_load_at,
                        source: load.last_load_source,
                        expires: load.expires_at,
                    },
                };
                let state = self.lock()?;
                let event = state
                    .store
                    .mailbox(id)?
                    .image_update(&grant, now(), update)?;
                value(&event)
            }
        }
    }

    // Called only with the mailbox's sync lease. A failed optional image
    // registration must never turn a send failure into an automatic retry.
    pub(super) fn delivery_options(
        &self,
        id: &str,
        job: &Delivery,
        cancel: &Cancel,
    ) -> Result<DeliveryOptions> {
        self.options_with(id, job, cancel, Opens::register)
    }

    pub(super) fn options_with(
        &self,
        id: &str,
        job: &Delivery,
        cancel: &Cancel,
        register: impl FnOnce(&Opens, &Capability) -> spoke_sync::Result<()>,
    ) -> Result<DeliveryOptions> {
        check(cancel)?;
        // Lost claims and unreadable choices are failures before submission.
        // An unavailable image must not block a separate receipt request.
        let clock = now();
        let selection = self
            .lock()?
            .store
            .mailbox(id)?
            .delivery_settings(job, clock)?;
        let mut options = DeliveryOptions {
            request_receipt: selection.receipt,
            pixel_url: None,
            spoke_footer: selection.spoke_footer,
        };
        let Some(origin) = selection.origin.filter(|_| selection.pixel) else {
            return Ok(options);
        };
        let client = Opens::new(&origin)?;
        let secret = Capability::new()?;
        let reservation =
            self.lock()?
                .store
                .mailbox(id)?
                .reserve_image(job, &origin, secret.expose(), clock);
        let (grant, fresh) = match reservation {
            // Requeueing unchanged content reuses its Message-ID. An image
            // reserved at a previous service cannot follow it to a new one.
            Err(spoke_store::Error::Unavailable) => {
                check(cancel)?;
                return Ok(options);
            }
            result => result?,
        };
        let token = Capability::parse(&grant.secret)?;
        if fresh || grant.event.state == "unavailable" {
            check(cancel)?;
            // PUT is idempotent. Only a later, independently authorized
            // provider attempt can retry an unconfirmed registration.
            if register(&client, &token).is_err() {
                check(cancel)?;
                return Ok(options);
            }
            self.lock()?
                .store
                .mailbox(id)?
                .image_update(&grant, now(), Update::Registered)?;
        } else if grant.event.state != "reserved" {
            return Ok(options);
        }
        check(cancel)?;
        options.pixel_url = Some(client.image_url(&token));
        Ok(options)
    }
}

#[cfg(test)]
mod tests;
