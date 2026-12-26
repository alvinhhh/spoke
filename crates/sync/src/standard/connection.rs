use super::{MailProtocol, MailServerSettings, imap, incoming, pop3, smtp, tls};
use crate::{Coverage, DeliveryOptions, Error, Result};
use incoming::Incoming;
use spoke_model::{Account, Draft, Message, Mutation, Page, Provider};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Instant;
use zeroize::Zeroizing;

/// One foreground or background sync window. No sockets or secrets are kept
/// in the mailbox or shared between accounts.
pub struct Server {
    settings: MailServerSettings,
    secret: Zeroizing<String>,
    deadline: Instant,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn new(
        settings: MailServerSettings,
        secret: Zeroizing<String>,
        deadline: Instant,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let settings = settings.validated()?;
        if secret.trim().is_empty() || secret.len() > 1024 || secret.contains(char::is_control) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            settings,
            secret,
            deadline,
            stop,
        })
    }

    fn check(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            Err(Error::WindowClosed)
        } else {
            Ok(())
        }
    }

    fn incoming(&self) -> Result<Incoming<tls::Secure>> {
        self.check()?;
        let s = &self.settings;
        let upgrade: Option<tls::Upgrade> = match (s.incoming_start_tls, s.provider) {
            (false, _) => None,
            (true, Provider::Imap) => Some(incoming::imap),
            (true, Provider::Pop3) => Some(incoming::pop3),
            _ => return Err(Error::Invalid),
        };
        let socket = tls::open(
            &s.incoming_host,
            s.incoming_port,
            self.deadline,
            upgrade,
            self.stop.clone(),
        )?;
        self.check()?;
        // Both branches require a completed and verified TLS handshake.
        Ok(if upgrade.is_some() {
            Incoming::Upgraded(socket)
        } else {
            Incoming::Implicit(socket)
        })
    }

    fn imap(&self) -> Result<imap::Endpoint<tls::Secure>> {
        Ok(imap::Endpoint::new(
            self.incoming()?,
            &self.settings.incoming_host,
        ))
    }

    fn outgoing(&self) -> Result<tls::Secure> {
        self.check()?;
        let s = &self.settings;
        let start: Option<tls::Upgrade> = if s.start_tls {
            Some(smtp::start_tls)
        } else {
            None
        };
        // Keep time for receiving even if the outgoing port never answers.
        let reserve = self.deadline.saturating_duration_since(Instant::now()) / 3;
        let socket = tls::open(
            &s.smtp_host,
            s.smtp_port,
            self.deadline - reserve,
            start,
            self.stop.clone(),
        )?;
        self.check()?;
        Ok(socket)
    }
}

impl MailProtocol for Server {
    fn settings(&self) -> &MailServerSettings {
        &self.settings
    }
    fn probe(&self) -> Result<()> {
        let s = &self.settings;
        match s.provider {
            Provider::Imap => imap::probe(self.imap()?, &s.username, &self.secret)?,
            Provider::Pop3 => pop3::probe(self.incoming()?, &s.username, &self.secret)?,
            _ => return Err(Error::Invalid),
        }
        smtp::probe(
            self.outgoing()?,
            &s.smtp_username,
            &self.secret,
            s.start_tls,
        )
    }

    fn receive(
        &self,
        account_id: &str,
        cursor: Option<&str>,
        limit: u16,
        skip_failing: bool,
    ) -> Result<(Page, Coverage)> {
        let s = &self.settings;
        match s.provider {
            Provider::Imap => imap::page(
                self.imap()?,
                &s.username,
                &self.secret,
                account_id,
                cursor,
                limit,
                skip_failing,
            ),
            Provider::Pop3 => pop3::page(
                self.incoming()?,
                &s.username,
                &self.secret,
                account_id,
                cursor,
                limit,
            ),
            _ => Err(Error::Invalid),
        }
    }

    fn change(&self, id: &str, op: &Mutation) -> Result<Option<String>> {
        if self.settings.provider != Provider::Imap {
            return Err(Error::Unsupported);
        }
        imap::mutate(self.imap()?, &self.settings.username, &self.secret, id, op)
    }

    fn imap_present(&self, _account_id: &str, id: &str) -> Result<bool> {
        if self.settings.provider != Provider::Imap {
            return Err(Error::Unsupported);
        }
        imap::present(self.imap()?, &self.settings.username, &self.secret, id)
    }

    fn imap_change(
        &self,
        id: &str,
        op: &Mutation,
        expected_internet_id: &str,
    ) -> Result<Option<String>> {
        if self.settings.provider != Provider::Imap {
            return Err(Error::Unsupported);
        }
        imap::mutate_checked(
            self.imap()?,
            &self.settings.username,
            &self.secret,
            id,
            op,
            Some(expected_internet_id),
        )
    }

    fn find(&self, account_id: &str, id: &str) -> Result<Message> {
        let s = &self.settings;
        match s.provider {
            Provider::Imap => {
                imap::message(self.imap()?, &s.username, &self.secret, account_id, id)
            }
            Provider::Pop3 => pop3::find(
                || self.incoming(),
                &s.username,
                &self.secret,
                account_id,
                id,
            ),
            _ => Err(Error::Unsupported),
        }
    }

    fn submit(
        &self,
        account: &Account,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &DeliveryOptions,
    ) -> Result<()> {
        let s = &self.settings;
        if account.sample
            || account.provider != s.provider
            || account.email != s.email
            || account.id != draft.account_id
            || parent.is_some_and(|m| m.account_id != account.id)
        {
            return Err(Error::AccountMismatch);
        }
        smtp::submit(
            self.outgoing()?,
            &s.smtp_username,
            &self.secret,
            s.start_tls,
            account,
            draft,
            parent,
            internet_id,
            options,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::standard::mail_settings;
    use std::time::Duration;
    #[test]
    fn cancelled_authentication_does_no_io() {
        let settings = mail_settings("test@icloud.com").unwrap().settings.unwrap();
        let cancelled = Arc::new(AtomicBool::new(true));
        let build = |s: &str| {
            Server::new(
                settings.clone(),
                Zeroizing::new(s.to_owned()),
                Instant::now() + Duration::from_secs(4),
                cancelled.clone(),
            )
        };
        assert!(matches!(build("a\nb"), Err(Error::Invalid)));
        let server = build("fixture").unwrap();
        assert_eq!(server.probe(), Err(Error::WindowClosed));
        assert_eq!(server.imap_present("work", "id"), Err(Error::WindowClosed));
        assert_eq!(
            server.imap_change("id", &Mutation::Archive, "one@example.test"),
            Err(Error::WindowClosed)
        );
        assert_eq!(
            server.receive("work", None, 1, false),
            Err(Error::WindowClosed)
        );
        let mut pop = server;
        pop.settings.provider = Provider::Pop3;
        assert_eq!(pop.find("work", "pop:1"), Err(Error::Invalid));
        assert_eq!(
            pop.find("work", "pop:atpjvwCJAeFmunAN"),
            Err(Error::WindowClosed)
        );
    }
}
