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
    /// SMTP only. Older account records already include this field.
    pub start_tls: bool,
    /// IMAP STARTTLS or POP3 STLS. Preserve the serialized identity of
    /// existing implicit-TLS mailboxes, including their credential lookup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incoming_start_tls: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSettingsResult {
    pub provider: Option<Provider>,
    pub settings: Option<MailServerSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pop3_settings: Option<MailServerSettings>,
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
            pop3_settings: None,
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
    let (incoming, pop, smtp, port) = match domain.as_str() {
        "gmail.com" | "googlemail.com" => {
            return Ok(Route::without_servers(
                Some(Provider::Gmail),
                Restriction::Oauth,
            ));
        }
        "outlook.com" | "hotmail.com" | "hotmail.co.uk" | "live.com" | "msn.com"
        | "outlook.co.uk" | "outlook.de" | "outlook.fr" | "hotmail.fr" | "live.co.uk"
        | "outlook.jp" | "live.jp" | "hotmail.co.jp" => {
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
        // Hostnames come from provider documentation. Never derive a
        // credential destination by replacing a prefix on a user-entered host.
        "icloud.com" | "me.com" | "mac.com" => ("imap.mail.me.com", None, "smtp.mail.me.com", 587),
        "yahoo.com" | "ymail.com" | "rocketmail.com" | "yahoo.co.uk" | "yahoo.ca" | "yahoo.fr"
        | "yahoo.de" => (
            "imap.mail.yahoo.com",
            Some("pop.mail.yahoo.com"),
            "smtp.mail.yahoo.com",
            465,
        ),
        "aol.com" => ("imap.aol.com", Some("pop.aol.com"), "smtp.aol.com", 465),
        "fastmail.com" | "fastmail.fm" => (
            "imap.fastmail.com",
            Some("pop.fastmail.com"),
            "smtp.fastmail.com",
            465,
        ),
        "zoho.com" | "zohomail.com" => {
            ("imap.zoho.com", Some("pop.zoho.com"), "smtp.zoho.com", 465)
        }
        "gmx.com" => ("imap.gmx.com", Some("pop.gmx.com"), "mail.gmx.com", 465),
        "mail.com" => ("imap.mail.com", Some("pop.mail.com"), "smtp.mail.com", 465),
        "gmx.de" | "gmx.net" | "mein.gmx" => {
            ("imap.gmx.net", Some("pop.gmx.net"), "mail.gmx.net", 587)
        }
        "web.de" => ("imap.web.de", Some("pop3.web.de"), "smtp.web.de", 587),
        "mailbox.org" => (
            "imap.mailbox.org",
            Some("pop3.mailbox.org"),
            "smtp.mailbox.org",
            465,
        ),
        "mail.ru" | "list.ru" | "bk.ru" | "internet.ru" | "inbox.ru" => {
            ("imap.mail.ru", Some("pop.mail.ru"), "smtp.mail.ru", 465)
        }
        "naver.com" => (
            "imap.naver.com",
            Some("pop.naver.com"),
            "smtp.naver.com",
            587,
        ),
        "t-online.de" | "magenta.de" => (
            "secureimap.t-online.de",
            Some("securepop.t-online.de"),
            "securesmtp.t-online.de",
            465,
        ),
        "orange.fr" | "wanadoo.fr" => (
            "imap.orange.fr",
            Some("pop.orange.fr"),
            "smtp.orange.fr",
            465,
        ),
        "free.fr" => ("imap.free.fr", Some("pop.free.fr"), "smtp.free.fr", 587),
        "runbox.com" | "runbox.no" | "rbx.run" | "rbx.email" | "offshore.rocks"
        | "mailhouse.biz" | "runbox.us" | "rbox.me" => (
            "mail.runbox.com",
            Some("mail.runbox.com"),
            "mail.runbox.com",
            465,
        ),
        "daum.net" | "hanmail.net" => ("imap.daum.net", Some("pop.daum.net"), "smtp.daum.net", 465),
        "netvigator.com" | "hkstar.com" => (
            "imap.netvigator.com",
            Some("pop.netvigator.com"),
            "smtp.netvigator.com",
            465,
        ),
        "163.com" => ("imap.163.com", Some("pop.163.com"), "smtp.163.com", 465),
        "126.com" => ("imap.126.com", Some("pop.126.com"), "smtp.126.com", 465),
        name if hinet_mailbox(name) => (name, Some(name), "msr.hinet.net", 465),
        "yandex.com" => ("imap.yandex.com", None, "smtp.yandex.com", 465),
        "yandex.ru" => ("imap.yandex.ru", None, "smtp.yandex.ru", 465),
        _ => ("", None, "", 465),
    };
    let (username, smtp_username) = match domain.as_str() {
        "icloud.com" | "me.com" | "mac.com" => (local, email),
        "yandex.com" | "yandex.ru" | "daum.net" | "hanmail.net" => (local, local),
        name if hinet_mailbox(name) => (local, local),
        _ => (email, email),
    };
    let settings = MailServerSettings {
        provider: Provider::Imap,
        email: email.to_owned(),
        username: username.to_owned(),
        incoming_host: incoming.into(),
        incoming_port: 993,
        smtp_username: smtp_username.to_owned(),
        smtp_host: smtp.into(),
        smtp_port: port,
        start_tls: port == 587,
        incoming_start_tls: false,
    };
    let pop3_settings = pop.map(|host| MailServerSettings {
        provider: Provider::Pop3,
        incoming_host: host.into(),
        incoming_port: 995,
        ..settings.clone()
    });
    Ok(Route {
        provider: (!incoming.is_empty()).then_some(Provider::Imap),
        settings: Some(settings),
        pop3_settings,
        restriction: None,
    })
}

/// HiNet's personal mail hosts are MSA and MS1 through MS82. Do not
/// send a password to any other subdomain, including a zero-padded name.
fn hinet_mailbox(domain: &str) -> bool {
    let Some(suffix) = domain
        .strip_prefix("ms")
        .and_then(|s| s.strip_suffix(".hinet.net"))
    else {
        return false;
    };
    matches!(
        suffix.as_bytes(),
        b"a" | [b'1'..=b'9'] | [b'1'..=b'7', b'0'..=b'9'] | [b'8', b'0'..=b'2']
    )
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
        if self.incoming_start_tls && matches!(self.incoming_port, 993 | 995) {
            return Err(Error::Invalid);
        }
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
    fn existing_implicit_tls_accounts_keep_their_exact_credential_identity() {
        let old = r#"{"provider":"imap","email":"ada@example.org","username":"ada","incomingHost":"imap.example.org","incomingPort":1993,"smtpUsername":"ada","smtpHost":"smtp.example.org","smtpPort":587,"startTls":true}"#;
        let settings: MailServerSettings = serde_json::from_str(old).unwrap();
        let mut settings = settings.validated().unwrap();
        assert!(!settings.incoming_start_tls && settings.start_tls);
        assert_eq!(serde_json::to_string(&settings).unwrap(), old);
        let identity = settings.subject().unwrap();
        settings.incoming_start_tls = true;
        let encoded = serde_json::to_string(&settings).unwrap();
        assert!(encoded.contains(r#""incomingStartTls":true"#));
        let reopened: MailServerSettings = serde_json::from_str(&encoded).unwrap();
        assert!(reopened.incoming_start_tls && reopened.start_tls);
        assert_ne!(identity, reopened.subject().unwrap());
        assert!(reopened.validated().is_ok());
    }

    #[test]
    fn required_incoming_upgrade_is_independent_of_smtp_and_rejects_implicit_ports() {
        for (provider, port) in [(Provider::Imap, 143), (Provider::Pop3, 110)] {
            let mut settings = mail_settings("ada@fastmail.com").unwrap().settings.unwrap();
            settings.provider = provider;
            settings.incoming_start_tls = true;
            settings.incoming_port = port;
            assert!(!settings.start_tls);
            assert!(settings.clone().validated().is_ok());
            for invalid in [0, 993, 995] {
                settings.incoming_port = invalid;
                assert!(matches!(settings.clone().validated(), Err(Error::Invalid)));
            }
        }
    }

    #[test]
    fn setup_suggests_only_documented_servers_for_exact_domains() {
        for (aliases, imap, pop, smtp, port) in [
            (
                "gmx.de gmx.net mein.gmx",
                "imap.gmx.net",
                "pop.gmx.net",
                "mail.gmx.net",
                587,
            ),
            ("web.de", "imap.web.de", "pop3.web.de", "smtp.web.de", 587),
            (
                "t-online.de magenta.de",
                "secureimap.t-online.de",
                "securepop.t-online.de",
                "securesmtp.t-online.de",
                465,
            ),
            (
                "orange.fr wanadoo.fr",
                "imap.orange.fr",
                "pop.orange.fr",
                "smtp.orange.fr",
                465,
            ),
            (
                "free.fr",
                "imap.free.fr",
                "pop.free.fr",
                "smtp.free.fr",
                587,
            ),
            (
                "runbox.com runbox.no rbx.run rbx.email offshore.rocks mailhouse.biz runbox.us rbox.me",
                "mail.runbox.com",
                "mail.runbox.com",
                "mail.runbox.com",
                465,
            ),
            (
                "netvigator.com hkstar.com",
                "imap.netvigator.com",
                "pop.netvigator.com",
                "smtp.netvigator.com",
                465,
            ),
            (
                "163.com",
                "imap.163.com",
                "pop.163.com",
                "smtp.163.com",
                465,
            ),
            (
                "126.com",
                "imap.126.com",
                "pop.126.com",
                "smtp.126.com",
                465,
            ),
            (
                "mailbox.org",
                "imap.mailbox.org",
                "pop3.mailbox.org",
                "smtp.mailbox.org",
                465,
            ),
            (
                "mail.ru list.ru bk.ru internet.ru inbox.ru",
                "imap.mail.ru",
                "pop.mail.ru",
                "smtp.mail.ru",
                465,
            ),
            (
                "naver.com",
                "imap.naver.com",
                "pop.naver.com",
                "smtp.naver.com",
                587,
            ),
            (
                "fastmail.com fastmail.fm",
                "imap.fastmail.com",
                "pop.fastmail.com",
                "smtp.fastmail.com",
                465,
            ),
            (
                "yahoo.com ymail.com rocketmail.com yahoo.co.uk yahoo.ca yahoo.fr yahoo.de",
                "imap.mail.yahoo.com",
                "pop.mail.yahoo.com",
                "smtp.mail.yahoo.com",
                465,
            ),
            (
                "aol.com",
                "imap.aol.com",
                "pop.aol.com",
                "smtp.aol.com",
                465,
            ),
            (
                "zoho.com zohomail.com",
                "imap.zoho.com",
                "pop.zoho.com",
                "smtp.zoho.com",
                465,
            ),
            (
                "gmx.com",
                "imap.gmx.com",
                "pop.gmx.com",
                "mail.gmx.com",
                465,
            ),
            (
                "mail.com",
                "imap.mail.com",
                "pop.mail.com",
                "smtp.mail.com",
                465,
            ),
        ] {
            for domain in aliases.split_whitespace() {
                let email = format!("Ada@{}", domain.to_ascii_uppercase());
                let route = mail_settings(&email).unwrap();
                let json = serde_json::to_value(&route).unwrap();
                assert_eq!(json["pop3Settings"]["incomingHost"], pop);
                assert!(json["pop3Settings"].get("incomingStartTls").is_none());
                assert_eq!(route.provider, Some(Provider::Imap));
                let default = route.settings.unwrap().validated().unwrap();
                let alternative = route.pop3_settings.unwrap().validated().unwrap();
                for (settings, provider, host, incoming) in [
                    (&default, Provider::Imap, imap, 993),
                    (&alternative, Provider::Pop3, pop, 995),
                ] {
                    assert_eq!(settings.email, email);
                    assert_eq!(settings.provider, provider);
                    assert_eq!(settings.username, email);
                    assert_eq!(settings.smtp_username, email);
                    assert_eq!(settings.incoming_host, host);
                    assert_eq!(settings.incoming_port, incoming);
                    assert!(!settings.incoming_start_tls);
                    assert_eq!(settings.smtp_host, smtp);
                    assert_eq!(settings.smtp_port, port);
                    assert_eq!(settings.start_tls, port == 587);
                }
                assert_ne!(default.subject().unwrap(), alternative.subject().unwrap());
                let unknown = mail_settings(&format!("ada@other.{domain}")).unwrap();
                assert!(unknown.provider.is_none() && unknown.pop3_settings.is_none());
                assert!(unknown.settings.unwrap().incoming_host.is_empty());
            }
        }
    }

    #[test]
    fn local_id_presets_use_the_provider_only_for_documented_domains() {
        fn check(domain: &str, imap: &str, pop: &str, smtp: &str) {
            let email = format!("Ada@{}", domain.to_ascii_uppercase());
            let route = mail_settings(&email).unwrap();
            assert_eq!(route.provider, Some(Provider::Imap));
            for (candidate, host, port, provider) in [
                (route.settings, imap, 993, Provider::Imap),
                (route.pop3_settings, pop, 995, Provider::Pop3),
            ] {
                let s = candidate.unwrap().validated().unwrap();
                assert_eq!(s.email, email);
                assert_eq!(s.username, "Ada");
                assert_eq!(s.smtp_username, "Ada");
                assert_eq!(s.provider, provider);
                assert_eq!(s.incoming_host, host);
                assert_eq!(s.incoming_port, port);
                assert_eq!(s.smtp_host, smtp);
                assert_eq!(s.smtp_port, 465);
                assert!(!s.start_tls && !s.incoming_start_tls);
            }
        }
        for domain in ["hanmail.net", "daum.net"] {
            check(domain, "imap.daum.net", "pop.daum.net", "smtp.daum.net");
        }
        for domain in std::iter::once(String::from("msa.hinet.net"))
            .chain((1..=82).map(|i| format!("ms{i}.hinet.net")))
        {
            check(&domain, &domain, &domain, "msr.hinet.net");
        }
        for domain in [
            "ms.hinet.net",
            "ms0.hinet.net",
            "ms01.hinet.net",
            "ms83.hinet.net",
            "ms111.hinet.net",
            "ms1.other.hinet.net",
            "msr.hinet.net",
            "ms1.hinet.net.example",
            "mail.daum.net",
            "a.hanmail.net",
            "other.163.com",
            "126.com.example",
        ] {
            let email = format!("Ada@{domain}");
            let route = mail_settings(&email).unwrap();
            assert!(route.provider.is_none() && route.pop3_settings.is_none());
            let s = route.settings.unwrap();
            assert!(s.incoming_host.is_empty() && s.smtp_host.is_empty());
            assert_eq!(s.username, email);
            assert_eq!(s.smtp_username, email);
        }
    }

    #[test]
    fn sign_in_only_routes_and_imap_only_offers_do_not_guess_pop_hosts() {
        for email in [
            "ada@gmail.com",
            "ada@outlook.com",
            "ada@pm.me",
            "ada@tuta.com",
            "ada@icloud.com",
            "ada@unknown.example",
            "ada@yandex.ru",
            "ada@yandex.com",
        ] {
            let route = mail_settings(email).unwrap();
            assert!(route.pop3_settings.is_none());
            assert!(
                serde_json::to_value(route)
                    .unwrap()
                    .get("pop3Settings")
                    .is_none()
            );
        }
        for domain in ["yandex.com", "yandex.ru"] {
            let settings = mail_settings(&format!("Ada@{domain}"))
                .unwrap()
                .settings
                .unwrap()
                .validated()
                .unwrap();
            assert_eq!(settings.username, "Ada");
            assert_eq!(settings.smtp_username, "Ada");
            assert_eq!(settings.incoming_host, format!("imap.{domain}"));
            assert_eq!(settings.smtp_host, format!("smtp.{domain}"));
        }
    }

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
    fn japanese_microsoft_addresses_require_sign_in_even_with_manual_servers() {
        let manual = mail_settings("name@fastmail.com")
            .unwrap()
            .settings
            .unwrap();
        for email in ["name@Outlook.JP", "name@live.jp", "name@HOTMAIL.co.jp"] {
            let route = mail_settings(email).unwrap();
            assert_eq!(route.provider, Some(Provider::Graph));
            assert!(route.restriction == Some(Restriction::Oauth));
            assert!(route.settings.is_none() && route.pop3_settings.is_none());
            for provider in [Provider::Imap, Provider::Pop3] {
                let settings = MailServerSettings {
                    provider,
                    email: email.into(),
                    ..manual.clone()
                };
                assert!(matches!(settings.validated(), Err(Error::Unsupported)));
            }
        }
        for email in [
            "name@notoutlook.jp",
            "name@live.jp.example",
            "name@sub.hotmail.co.jp",
        ] {
            let route = mail_settings(email).unwrap();
            assert!(route.provider.is_none() && route.restriction.is_none());
            assert!(route.settings.unwrap().incoming_host.is_empty());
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
