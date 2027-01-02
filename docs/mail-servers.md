# Mail server settings

[Sign-in help](support.md#sign-in) · [Build guide](build.md#connect-a-mailbox) · [Provider registration](registration.md)

Use Google or Microsoft sign-in for Gmail and Outlook. Those buttons appear in [builds with provider sign-in](registration.md#building-with-client-ids). A provider that requires a proprietary client or a separate bridge may not support direct access. Spoke does not accept an app password for a known Google, Microsoft, Proton or Tuta address.

## Set up another provider

1. Confirm that your plan allows access from a mail client. Enable IMAP and authenticated SMTP with the provider if needed. Create an app password in the provider’s account settings.
2. Enter your address and choose **Continue**. Spoke looks up the exact domain on this device. For a custom domain, choose **Use IMAP or POP3** if prompted, then enter the server names and usernames from the provider. For Google Workspace or Microsoft 365, use the matching sign-in button instead.
3. Use **IMAP** to keep changes in sync. Choose **POP3** for inbox downloads. POP3 requires a stable message identifier (UIDL). Spoke leaves messages on the server and keeps changes like archiving local. Drafts for either protocol stay on this device.
4. Review the two destinations before entering a password. On Mac and iPhone, **Usernames, ports and security** opens the connection settings. To correct a server on the confirmation screen, click **Edit** beside it and reenter the app password. On Android and Windows, choose **Edit servers**. For iCloud, [create an app-specific password](https://support.apple.com/en-us/102654). The incoming username is usually the part before @, while SMTP uses the full email address.
5. By default, Spoke uses the same app password for incoming mail and SMTP, even if the usernames differ. If the provider issues two passwords, enable the separate SMTP password option and enter each one in its own field.
6. Editing the destinations clears both password fields. **Connect** checks incoming access and signs in to SMTP without sending a message.

**Done** moves IMAP mail to the server’s archive. If a new mailbox has no archive, Spoke can create **Archive** when you mark inbox mail Done. This requires a server that supports MOVE and a folder list that identifies the inbox unambiguously. Spoke never creates a trash folder.

If the connection drops during an IMAP move, Spoke checks both folders before applying Undo. If the original was already gone or the server renumbered the destination, Spoke leaves other copies in place. Check the destination folder before moving the message again.

If a POP3 download keeps failing, Spoke checks for other mail and retries the missing message on later refreshes. Servers that support `TOP` can provide the sender and subject first. When the body arrives, the message keeps its place in the conversation, its read status, star and folder.

Once Spoke has accounted for every message in the POP3 mailbox, it can flag new arrivals even while a few downloads are still pending. Retrying an older message does not mark it as new.

You can reply from the header. To forward the original text and attachments, load the full message first.

Spoke stores the shared password or both separate passwords in a single protected native credential record for each mailbox. Passwords are not stored in the mail database.

### Encryption

| Connection | TLS from the first byte | Required STARTTLS |
| --- | ---: | ---: |
| IMAP | 993 | 143 |
| POP3 | 995 | 110 (STLS) |
| SMTP | 465 | 587 |

Use the provider’s instructions for custom ports. **TLS** starts encryption immediately. **STARTTLS** requires a successful upgrade on the same connection before sign-in. Spoke verifies the server certificate and host name in either mode. If the upgrade fails, Spoke closes the connection. Check the name, port and encryption mode with the provider if a connection fails. Stop if the certificate is invalid.

## If the connection drops while sending

SMTP confirms acceptance with a [final reply after the message body](https://www.rfc-editor.org/rfc/rfc5321.html#section-4.2.5). An interruption before Spoke starts writing the final dot cannot complete the message. Once that dot is on its way, Spoke waits for the server’s answer even if sync is cancelled. The connection timeout still applies. A missing or unreadable answer leaves delivery uncertain. Spoke also checks for conflicting replies already received on the connection. It cannot detect an extra answer still in transit.

If Spoke shows **Delivery uncertain**, check the sending account's Sent folder and refresh before deciding whether to send again. Some SMTP services do not save a Sent copy. An empty folder alone cannot confirm a failure.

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
| t-online.de, magenta.de | secureimap.t-online.de | securepop.t-online.de | securesmtp.t-online.de 465 | [Telekom](https://www.telekom.de/hilfe/apps-dienste/e-mail/posteingang-postausgang-server), [mail app password](https://www.telekom.de/hilfe/apps-dienste/e-mail/programm-passwort-verwalten) |
| orange.fr, wanadoo.fr | imap.orange.fr | pop.orange.fr | smtp.orange.fr 465 | [Orange](https://assistance.orange.fr/nid/434630), [enable access](https://assistance.orange.fr/nid/427398) |
| free.fr | imap.free.fr | pop.free.fr | smtp.free.fr 587 | [Free](https://assistance.free.fr/articles/609) |
| runbox.com, runbox.no, rbx.run, rbx.email, offshore.rocks, mailhouse.biz, runbox.us, rbox.me | mail.runbox.com | mail.runbox.com | mail.runbox.com 465 | [Runbox](https://help.runbox.com/email-program-settings/), [domains](https://help.runbox.com/using-the-alternative-runbox-domains/), [app passwords](https://help.runbox.com/more-about-two-factor-authentication-and-app-passwords/) |
| daum.net, hanmail.net | imap.daum.net | pop.daum.net | smtp.daum.net 465 | [Daum](https://cs.daum.net/faq/service/43/category/9234/detail/24081), [SMTP](https://cs.daum.net/faq/service/43/category/9234/detail/18007), [app password](https://cs.daum.net/faq/service/43/category/9234/detail/35948) |
| 163.com, 126.com | imap.163.com or imap.126.com | pop.163.com or pop.126.com | smtp.163.com or smtp.126.com 465 | [NetEase](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2805b28cd2f014c3c), [ports](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac25c12dcb3d46222b6) |
| netvigator.com, hkstar.com | imap.netvigator.com | pop.netvigator.com | smtp.netvigator.com 465 | [NETVIGATOR](https://netvigator.com/eng/tips-and-tutorials/email.html) |
| msa.hinet.net, ms1.hinet.net through ms82.hinet.net | Exact address domain | Exact address domain | msr.hinet.net 465 | [HiNet](https://lib.webmail.hinet.net/statement/F-soft-1.htm), [username](https://lib.webmail.hinet.net/statement/win10Setting.pdf#page=3), [SMTP](https://lib.webmail.hinet.net/statement/smtp-update.pdf#page=1) |

## Before connecting

Use the full primary email address as the username unless your provider specifies otherwise. For iCloud, Spoke suggests the part before @ for IMAP and the full address for SMTP. For Yandex, Daum and HiNet it suggests the part before @ for both. You can edit either username before signing in.

- Telekom requires a mail program password and restricts access abroad. Orange may require enabling POP/IMAP first. For Runbox, sign in with the primary account even when sending from an alias.
- Daum requires two-step verification and an app password. For NetEase, enable the chosen protocol and generate a client authorization code. Spoke pairs each address with the servers on its own domain. On the two listed IMAP hosts, Spoke identifies itself as “Spoke” after login if the server advertises [IMAP ID](https://www.rfc-editor.org/rfc/rfc2971), as described in [NetEase’s setup guidance](https://help.mail.126.com/faqDetail.do?code=d7a5dc8471cd0c0e8b4b8f4f8e49998b374173cfe9171305fa1ce630d7f67ac2eda07326646e6eb0). The identification command contains only the app name.
- Free, NETVIGATOR and HiNet document server settings but we haven’t verified whether they offer separate app passwords. Check with the provider before connecting. Do not enter the password for your main account.
