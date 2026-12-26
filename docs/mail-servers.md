# Mail server settings

[Sign-in help](support.md#sign-in) · [Build guide](build.md#connect-a-mailbox) · [Provider registration](registration.md)

Use Google or Microsoft sign-in for Gmail and Outlook. The development builds still need [owner registrations](registration.md) before those buttons work. A provider that requires a proprietary client or a separate bridge may not support direct access. Spoke does not accept an app password for a known Google, Microsoft, Proton or Tuta address.

## Set up another provider

1. Confirm that your plan allows access from a mail client. Enable IMAP and authenticated SMTP with the provider if needed. Create an app password in the provider’s account settings.
2. Enter your email address. Spoke looks up the exact domain on this device. A custom domain can use the same service without matching a preset. Enter the server names and usernames from the provider in that case.
3. Use **IMAP** to keep changes in sync. Choose **POP3** for inbox downloads. POP3 requires a stable message identifier (UIDL). Spoke leaves messages on the server and keeps changes like archiving local. Drafts for either protocol stay on this device.
4. Check both server names, usernames, ports and encryption choices before entering the app password. Both servers must accept the same app password, even if they use different usernames. Editing the destinations clears the password. **Connect** checks incoming access and signs in to SMTP without sending a message.

### Encryption

| Connection | TLS from the first byte | Required STARTTLS |
| --- | ---: | ---: |
| IMAP | 993 | 143 |
| POP3 | 995 | 110 (STLS) |
| SMTP | 465 | 587 |

Use the provider’s instructions for custom ports. **TLS** starts encryption immediately. **STARTTLS** requires a successful upgrade on the same connection before sign-in. Spoke verifies the server certificate and host name in either mode. If the upgrade fails, Spoke closes the connection. Check the name, port and encryption mode with the provider if a connection fails. Stop if the certificate is invalid.

## Suggested servers

These are documented settings, checked on 26 December 2026. The [verification matrix](verification.md) covers tests with synthetic mail. Access can vary by plan, region and administrator policy. A dash means Spoke leaves the POP3 host blank.

| Address domain | IMAP | POP3 | SMTP | Provider instructions |
| --- | --- | --- | --- | --- |
| icloud.com, me.com, mac.com | imap.mail.me.com | — | smtp.mail.me.com 587 | [Apple](https://support.apple.com/en-us/102525) |
| yahoo.com, ymail.com, rocketmail.com and selected Yahoo country domains | imap.mail.yahoo.com | pop.mail.yahoo.com | smtp.mail.yahoo.com 465 | [IMAP](https://help.yahoo.com/kb/SLN4075.html), [POP](https://my.help.yahoo.com/kb/pop-settings-sln4724.html) |
| aol.com | imap.aol.com | pop.aol.com | smtp.aol.com 465 | [AOL](https://help.aol.com/articles/how-do-i-use-other-email-applications-to-send-and-receive-my-aol-mail) |
| fastmail.com, fastmail.fm | imap.fastmail.com | pop.fastmail.com | smtp.fastmail.com 465 | [Fastmail](https://www.fastmail.help/hc/en-us/articles/1500000278342-Server-names-and-ports) |
| zoho.com, zohomail.com | imap.zoho.com | pop.zoho.com | smtp.zoho.com 465 | [IMAP](https://www.zoho.com/mail/help/imap-access.html), [POP](https://www.zoho.com/mail/help/pop-access.html) |
| gmx.com | imap.gmx.com | pop.gmx.com | mail.gmx.com 465 | [IMAP](https://support.gmx.com/pop-imap/imap/server.html), [POP](https://support.gmx.com/pop-imap/pop3/serverdata.html) |
| gmx.de, gmx.net, mein.gmx | imap.gmx.net | pop.gmx.net | mail.gmx.net 587 | [IMAP](https://hilfe.gmx.net/pop-imap/imap/imap-serverdaten.html), [POP](https://hilfe.gmx.net/pop-imap/pop3/serverdaten.html), [app password](https://hilfe.gmx.net/account/logindaten/app-passwort.html) |
| web.de | imap.web.de | pop3.web.de | smtp.web.de 587 | [IMAP](https://hilfe.web.de/pop-imap/imap/imap-serverdaten.html), [POP](https://hilfe.web.de/pop-imap/pop3/serverdaten.html), [app password](https://hilfe.web.de/account/logindaten/app-passwort.html) |
| mail.com | imap.mail.com | pop.mail.com | smtp.mail.com 465 | [IMAP](https://support.mail.com/premium/imap/server.html), [POP](https://support.mail.com/premium/pop3/serverdata.html) |
| mailbox.org | imap.mailbox.org | pop3.mailbox.org | smtp.mailbox.org 465 | [mailbox](https://kb.mailbox.org/en/private/e-mail/e-mail-configuration/), [email password](https://kb.mailbox.org/en/private/security-and-privacy/e-mail-password/) |
| mail.ru, list.ru, bk.ru, internet.ru, inbox.ru | imap.mail.ru | pop.mail.ru | smtp.mail.ru 465 | [Mail](https://help.mail.ru/mail/login/mailer/), [domains](https://help.mail.ru/mail/account/beautiful/) |
| naver.com | imap.naver.com | pop.naver.com | smtp.naver.com 587 | [IMAP](https://help.naver.com/service/30029/contents/21344?osType=COMMONOS), [POP](https://help.naver.com/service/30029/contents/21342?osType=PC) |
| yandex.com | imap.yandex.com | — | smtp.yandex.com 465 | [Yandex](https://www.yandex.com/support/yandex-360/customers/mail/en/mail-clients/others) |
| yandex.ru | imap.yandex.ru | — | smtp.yandex.ru 465 | [Yandex](https://www.yandex.ru/support/yandex-360/customers/mail/ru/mail-clients/others) |

The usual username is the full primary email address. For iCloud, the suggested IMAP username is the part before @, while SMTP uses the full address. For the two Yandex domains above, both fields start with the part before @. You can change either username before signing in.
