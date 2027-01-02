//! Mailbox protocols that do not use an HTTP provider API.
mod connection;
pub use connection::Server;
mod imap;
pub use imap::{Inventory as ImapInventory, covered_folders as imap_covered_folders};
mod incoming;
mod pop3;
mod settings;
mod smtp;
mod tls;
pub use settings::{MailServerSettings, MailSettingsResult, Restriction, mail_settings};

use crate::{Client, Coverage, Error, Request, Response, Result, Transport};
use spoke_model::{Account, Draft, Message, Mutation, Page, Provider};

/// Operations at a mail server. The protocol owns the connection, user names
/// and in-memory passwords. Its caller never turns those into an HTTP request.
pub trait MailProtocol: Send + Sync {
    fn settings(&self) -> &MailServerSettings;
    fn probe(&self) -> Result<()>;
    fn receive(
        &self,
        account_id: &str,
        cursor: Option<&str>,
        limit: u16,
        skip_failing: bool,
    ) -> Result<(Page, Coverage)>;
    fn find(&self, _account_id: &str, _id: &str) -> Result<Message> {
        Err(Error::Unsupported)
    }
    fn change(&self, id: &str, op: &Mutation) -> Result<Option<String>>;
    /// Implementations with direct IMAP access can check flags without reading mail.
    fn imap_present(&self, account_id: &str, id: &str) -> Result<bool> {
        match self.find(account_id, id) {
            Ok(_) => Ok(true),
            Err(Error::NotFound) => Ok(false),
            Err(error) => Err(error),
        }
    }
    /// The network implementation checks the Message-ID on the writing connection.
    /// In-memory implementations can rely on their existing identity guarantees.
    /// Before MOVE, record the earliest possible destination ID if known.
    /// A failed checkpoint must stop the command before it reaches the server.
    fn imap_change(
        &self,
        id: &str,
        op: &Mutation,
        _expected_internet_id: &str,
        _before_move: &mut dyn FnMut(&str) -> Result<()>,
    ) -> Result<Option<String>> {
        self.change(id, op)
    }
    fn submit(
        &self,
        account: &Account,
        draft: &Draft,
        parent: Option<&Message>,
        internet_id: &str,
        options: &crate::DeliveryOptions,
    ) -> Result<()>;
}

pub struct Direct(Box<dyn MailProtocol>);

impl Transport for Direct {
    fn execute(&self, _: Request) -> Result<Response> {
        Err(Error::Unsupported)
    }
    fn mail_protocol(&self) -> Option<&dyn MailProtocol> {
        Some(self.0.as_ref())
    }
}

impl Client<Direct> {
    /// Recheck both destinations before the first socket is opened, even
    /// for refreshes triggered while the app is in the background.
    pub fn direct(
        account: Account,
        protocol: impl MailProtocol + 'static,
        expected: &str,
    ) -> Result<Self> {
        let settings = protocol.settings().clone().validated()?;
        if account.sample
            || account.id.is_empty()
            || account.provider != settings.provider
            || account.email != settings.email
            || settings.subject()? != expected
            || &settings != protocol.settings()
        {
            return Err(Error::AccountMismatch);
        }
        Ok(Self {
            account,
            transport: Direct(Box::new(protocol)),
            gmail_total: None,
            folder_ids: Default::default(),
            retry: crate::ContentRetry::Strict,
            window: None,
        })
    }
}

impl<T: Transport> Client<T> {
    /// Checks whether this IMAP UID is still visible, without downloading the message.
    /// A true result alone does not verify the message's identity.
    pub fn imap_present(&self, id: &str) -> Result<bool> {
        if self.account.provider != Provider::Imap {
            return Err(Error::Unsupported);
        }
        self.protocol()?.imap_present(&self.account.id, id)
    }

    /// Applies an IMAP change using the cached message's internet_id as a guard.
    /// A conflict requires reconciliation before retrying, even if MOVE returned OK.
    pub fn imap_change(
        &self,
        id: &str,
        op: &Mutation,
        expected_internet_id: &str,
        before_move: &mut dyn FnMut(&str) -> Result<()>,
    ) -> Result<Option<String>> {
        if self.account.provider != Provider::Imap {
            return Err(Error::Unsupported);
        }
        self.protocol()?
            .imap_change(id, op, expected_internet_id, before_move)
    }

    pub fn receive(&self, cursor: Option<&str>, limit: u16) -> Result<(Page, Coverage)> {
        let (mut page, coverage) = self.protocol()?.receive(
            &self.account.id,
            cursor,
            limit.clamp(1, 100),
            self.retry.allows_headers(),
        )?;
        if page
            .messages
            .iter()
            .any(|m| m.account_id != self.account.id || m.id.is_empty())
        {
            return Err(Error::AccountMismatch);
        }
        // Use account-local References and In-Reply-To for providers without thread ids.
        for message in &mut page.messages {
            message.thread_id.clear();
        }
        Ok((page, coverage))
    }

    pub(crate) fn protocol(&self) -> Result<&dyn MailProtocol> {
        self.transport.mail_protocol().ok_or(Error::Unsupported)
    }
}
