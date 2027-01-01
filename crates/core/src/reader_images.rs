//! Reader pictures are requested by the open message's version and ordinal.
//! A client cannot use this command as an HTTP client or save an arbitrary sender.
use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use spoke_store::{PictureContext, PictureSource};
use std::collections::{BTreeMap, BTreeSet};

const SETTINGS: &str = "readerImages";

#[cfg(test)]
mod tests;

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Command {
    Status,
    Policy {
        message_id: String,
        version: String,
    },
    SetMailbox {
        always: bool,
    },
    SetFormatted {
        formatted: bool,
    },
    SetFormattedSender {
        sender: String,
        allowed: bool,
    },
    AllowSender {
        message_id: String,
        version: String,
    },
    RemoveSender {
        sender: String,
    },
    Load {
        message_id: String,
        version: String,
        index: usize,
        #[serde(default)]
        once: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct Preferences {
    always: bool,
    #[serde(default)]
    sites: BTreeMap<String, BTreeSet<String>>,
}

impl Preferences {
    fn status(&self, m: &Mailbox) -> Result<Value> {
        let mut status = json!({"always": self.always, "formatted": m.reader_formatted()?,
            "senders": self.sites.keys().collect::<Vec<_>>()});
        let senders = m.formatted_senders()?;
        if !senders.is_empty() {
            status["formattedSenders"] = json!(senders);
        }
        Ok(status)
    }

    fn permits(&self, context: &PictureContext) -> bool {
        !context.once_only
            && !context.origins.is_empty()
            && (self.always
                || context
                    .sender
                    .as_ref()
                    .and_then(|s| self.sites.get(s))
                    .is_some_and(|sites| context.origins.is_subset(sites)))
    }
}

fn preferences(m: &Mailbox) -> Result<Preferences> {
    // Only an absent setting opts in. Stored preferences must include a valid switch.
    Ok(m.get(SETTINGS)?.unwrap_or(Preferences {
        always: true,
        sites: BTreeMap::new(),
    }))
}

fn authorize(m: &Mailbox, context: &PictureContext, once: bool) -> Result<()> {
    if once || preferences(m)?.permits(context) {
        Ok(())
    } else {
        Err(Error::Denied)
    }
}

impl Engine {
    pub(crate) fn reader_images(
        &self,
        account: &str,
        command: Command,
        cancel: &Cancel,
        fetch: impl FnOnce(&str) -> spoke_sync::Result<Vec<u8>>,
    ) -> Result<Value> {
        let mut state = self.lock()?;
        check(cancel)?;
        let m = state.store.mailbox(account)?;
        if let Command::Load {
            message_id,
            version,
            index,
            once,
        } = command
        {
            let (context, source) = m.reader_picture(&message_id, &version, index)?;
            if let PictureSource::Remote(url) = &source {
                authorize(m, &context, once)?;
                if !spoke_sync::reader_image::eligible_url(url) {
                    return Err(Error::Denied);
                }
            }
            drop(state);
            check(cancel)?;
            let bytes = match source {
                PictureSource::Embedded(bytes) => bytes,
                PictureSource::Remote(url) => {
                    // Never wait for a third party with the mail store locked.
                    let result = fetch(&url);
                    check(cancel)?;
                    let state = self.lock()?;
                    let m = state.store.mailbox(account)?;
                    let current = m.picture_context(&message_id, &version)?;
                    authorize(m, &current, once)?;
                    result.map_err(|_| Error::Unavailable)?
                }
            };
            spoke_sync::reader_image::validate(&bytes).map_err(|_| Error::Unavailable)?;
            check(cancel)?;
            return Ok(json!({"data": STANDARD.encode(bytes)}));
        }
        let mut prefs = preferences(m)?;
        match command {
            Command::Status => return prefs.status(m),
            Command::SetFormatted { formatted } => {
                m.set_reader_formatted(formatted)?;
                let status = prefs.status(m)?;
                state.changed(vec![]);
                return Ok(status);
            }
            Command::SetFormattedSender { sender, allowed } => {
                m.set_formatted_sender(&sender, allowed)?;
                let status = prefs.status(m)?;
                state.changed(vec![]);
                return Ok(status);
            }
            Command::Policy {
                message_id,
                version,
            } => {
                let context = m.picture_context(&message_id, &version)?;
                return Ok(
                    json!({"allowed": prefs.permits(&context), "onceOnly": context.once_only}),
                );
            }
            Command::SetMailbox { always } => prefs.always = always,
            Command::AllowSender {
                message_id,
                version,
            } => {
                let context = m.picture_context(&message_id, &version)?;
                if context.once_only || context.origins.is_empty() {
                    return Err(Error::Denied);
                }
                let sender = context.sender.ok_or(Error::Invalid)?;
                prefs
                    .sites
                    .entry(sender)
                    .or_default()
                    .extend(context.origins);
            }
            Command::RemoveSender { sender } => {
                prefs.sites.remove(&sender);
            }
            Command::Load { .. } => unreachable!(),
        }
        m.set(SETTINGS, &prefs)?;
        prefs.status(m)
    }
}
