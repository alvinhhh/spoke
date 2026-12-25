use crate::{Error, Result, mime};
use serde::{Deserialize, Serialize};
use spoke_model::Provider;

/// These fields are safe to persist with the encrypted account metadata.
/// A credential never forms part of a suggestion, server address, or mailbox ID.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailServerSettings {
    pub provider: Provider,
    pub email: String,
    pub username: String,
    pub incoming_host: String,
    pub incoming_port: u16,
    pub smtp_username: String,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub start_tls: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSettingsResult {
    pub provider: Option<Provider>,
    pub settings: Option<MailServerSettings>,
    pub restriction: Option<Restriction>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Restriction {
    Oauth,
    Bridge,
    Closed,
}

impl MailSettingsResult {
    fn without_servers(provider: Option<Provider>, restriction: Restriction) -> Self {
        Self {
            provider,
            settings: None,
            restriction: Some(restriction),
        }
    }
}

/// Match only a whole, recognized domain. No DNS lookup, probing, or
/// forwarding a typed address to an autoconfiguration site while the user edits.
pub fn mail_settings(email: &str) -> Result<MailSettingsResult> {
    use MailSettingsResult as Route;
    let email = email.trim();
    mime::address(email)?;
    let (local, domain) = email.rsplit_once('@').ok_or(Error::Invalid)?;
    if !valid_dns_name(domain) {
        return Err(Error::Invalid);
    }
    let domain = domain.to_ascii_lowercase();
    let (incoming, smtp, port) = match domain.as_str() {
        "gmail.com" | "googlemail.com" => {
            return Ok(Route::without_servers(
                Some(Provider::Gmail),
                Restriction::Oauth,
            ));
        }
        "outlook.com" | "hotmail.com" | "hotmail.co.uk" | "live.com" | "msn.com"
        | "outlook.co.uk" | "outlook.de" | "outlook.fr" | "hotmail.fr" | "live.co.uk" => {
            return Ok(Route::without_servers(
                Some(Provider::Graph),
                Restriction::Oauth,
            ));
        }
        s if s.ends_with(".onmicrosoft.com") => {
            return Ok(Route::without_servers(
                Some(Provider::Graph),
                Restriction::Oauth,
            ));
        }
        "protonmail.com" | "protonmail.ch" | "pm.me" | "proton.me" => {
            return Ok(Route::without_servers(None, Restriction::Bridge));
        }
        "tutanota.com" | "tutanota.de" | "tutamail.com" | "tuta.io" | "keemail.me" | "tuta.com" => {
            return Ok(Route::without_servers(None, Restriction::Closed));
        }
        "icloud.com" | "me.com" | "mac.com" => ("imap.mail.me.com", "smtp.mail.me.com", 587),
        "yahoo.com" | "ymail.com" | "rocketmail.com" | "yahoo.co.uk" | "yahoo.ca" | "yahoo.fr"
        | "yahoo.de" => ("imap.mail.yahoo.com", "smtp.mail.yahoo.com", 465),
        "aol.com" => ("imap.aol.com", "smtp.aol.com", 465),
        "fastmail.com" | "fastmail.fm" => ("imap.fastmail.com", "smtp.fastmail.com", 465),
        "zoho.com" | "zohomail.com" => ("imap.zoho.com", "smtp.zoho.com", 465),
        "gmx.com" => ("imap.gmx.com", "mail.gmx.com", 465),
        "mail.com" => ("imap.mail.com", "smtp.mail.com", 465),
        _ => ("", "", 465),
    };
    let username = if incoming == "imap.mail.me.com" {
        local
    } else {
        email
    };
    Ok(Route {
        provider: (!incoming.is_empty()).then_some(Provider::Imap),
        settings: Some(MailServerSettings {
            provider: Provider::Imap,
            email: email.to_owned(),
            username: username.to_owned(),
            incoming_host: incoming.into(),
            incoming_port: 993,
            smtp_username: email.to_owned(),
            smtp_host: smtp.into(),
            smtp_port: port,
            start_tls: port == 587,
        }),
        restriction: None,
    })
}

fn valid_dns_name(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name
            .rsplit('.')
            .next()
            .is_some_and(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
        && name.split('.').all(|part| {
            (1..=63).contains(&part.len())
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn validate_endpoint(host: &str, port: u16) -> Result<()> {
    // Only TLS mail hosts explicitly displayed by the native form. A pasted URL,
    // IP address or a Google/Microsoft endpoint must never receive an app password.
    if port == 0 || !valid_dns_name(host) {
        return Err(Error::Invalid);
    }
    for domain in [
        "gmail.com",
        "googlemail.com",
        "outlook.com",
        "office365.com",
        "microsoftonline.com",
        "google.com",
        "googleapis.com",
    ] {
        if host == domain
            || host
                .strip_suffix(domain)
                .is_some_and(|part| part.ends_with('.'))
        {
            return Err(Error::Unsupported);
        }
    }
    Ok(())
}

impl MailServerSettings {
    pub fn validated(mut self) -> Result<Self> {
        if !self.provider.is_standard() || mail_settings(&self.email)?.restriction.is_some() {
            return Err(Error::Unsupported);
        }
        mime::address(&self.email)?;
        self.incoming_host.make_ascii_lowercase();
        self.smtp_host.make_ascii_lowercase();
        validate_endpoint(&self.incoming_host, self.incoming_port)?;
        validate_endpoint(&self.smtp_host, self.smtp_port)?;
        if self.smtp_port == 465 && self.start_tls || self.smtp_port == 587 && !self.start_tls {
            return Err(Error::Invalid);
        }
        for user in [&self.username, &self.smtp_username] {
            if user.trim().is_empty() || user.len() > 512 || user.contains(char::is_control) {
                return Err(Error::Invalid);
            }
        }
        Ok(self)
    }

    /// Bind the credential to both server destinations, both usernames and
    /// the selected protocol. An edited server is a new connection.
    pub fn subject(&self) -> Result<String> {
        use sha2::{Digest, Sha256};
        let bytes = serde_json::to_vec(self).map_err(|_| Error::Invalid)?;
        Ok(format!("v1:{:x}", Sha256::digest(&bytes)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_providers_without_contacting_them() {
        for email in [
            "name@GMAIL.COM",
            "name@googlemail.com",
            "user@corp.onmicrosoft.com",
            "name@outlook.com",
            "name@live.com",
        ] {
            let info = mail_settings(email).unwrap();
            assert!(info.restriction == Some(Restriction::Oauth));
            assert!(info.provider.is_some() && info.settings.is_none());
        }
        for email in ["name@tuta.com", "name@pm.me"] {
            assert!(mail_settings(email).unwrap().settings.is_none());
        }
        let unknown = mail_settings("person@notgmail.com").unwrap();
        assert!(unknown.provider.is_none());
        assert!(unknown.settings.unwrap().incoming_host.is_empty());
        let cloud = mail_settings("name@iCloud.com").unwrap().settings.unwrap();
        assert_eq!(cloud.username, "name");
        assert_eq!(cloud.smtp_username, "name@iCloud.com");
        assert_eq!(cloud.smtp_port, 587);
        assert!(cloud.start_tls);
        for domain in [
            "yahoo.com",
            "icloud.com",
            "fastmail.com",
            "zoho.com",
            "gmx.com",
            "mail.com",
            "aol.com",
        ] {
            assert!(
                mail_settings(&format!("name@{domain}"))
                    .unwrap()
                    .settings
                    .unwrap()
                    .validated()
                    .is_ok()
            );
        }
    }

    #[test]
    fn rejects_injection_oauth_and_bad_dns_before_opening_a_socket() {
        let base = mail_settings("name@fastmail.com")
            .unwrap()
            .settings
            .unwrap();
        for bad in [
            "localhost",
            "127.0.0.1",
            "mail.test/path",
            "mail.test:993",
            "127.1",
            "a\nx.test",
            "host@example.test",
            "a..b",
            "-bad.example",
            "imap.Gmail.Com",
            "smtp.office365.com",
            "auth.microsoftonline.com",
        ] {
            let mut setup = base.clone();
            setup.incoming_host = bad.into();
            assert!(setup.validated().is_err(), "{bad}");
        }
        let mut setup = base.clone();
        setup.smtp_username = "x\r\nRCPT TO:".into();
        assert!(setup.validated().is_err());
        let mut setup = base.clone();
        setup.email = "me@outlook.com".into();
        assert!(setup.validated().is_err());
        let mut setup = base.clone();
        setup.smtp_port = 587;
        assert!(setup.validated().is_err());
        let mut change = base.clone();
        change.smtp_host = "secondary.example.test".into();
        assert_ne!(base.subject().unwrap(), change.subject().unwrap());
        let mut change = base.clone();
        change.provider = Provider::Pop3;
        assert_ne!(base.subject().unwrap(), change.subject().unwrap());
    }
}
