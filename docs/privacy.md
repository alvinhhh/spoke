# Privacy and data flows

Development builds, 1 January 2027. This guide covers the source in [alvinhhh/spoke](https://github.com/alvinhhh/spoke). A fork or a service you choose can handle data differently. For the status of each app, see [verification](verification.md). A distributor must identify its operator, publish contact details, and review its final build and disclosures before launch.

## Reading and sending mail

There is no Spoke account or required Spoke mail server. The app communicates with the mail provider you choose. Connecting lets it read and organize mail, keep a local copy, and submit messages you choose to send. A provider can see your account, requests, network address and timing.

| Destination | What goes there |
| --- | --- |
| Google | Google sign-in and Gmail operations under `gmail.modify`. Spoke uses identity information to associate a stable account with its mailbox. |
| Microsoft | Microsoft sign-in, basic profile lookup and Graph mail operations. The delegated permissions include `User.Read`, `Mail.ReadWrite` and `Mail.Send`. |
| Other mail service | The selected IMAP or POP3 server receives its username and app password over TLS. The configured SMTP server receives its username and either the shared app password or the separate SMTP app password you supply. Check **both** hosts before connecting. |
| Message recipients | The sending identity, message headers, content, selected attachments and any receipt or tracking option you selected. Recipients can retain or share what they receive. |

Google and Microsoft sign-in require a registered build. A connection can remain authorized between launches. Opening an account can trigger refreshes, submitted edits, provider draft saves and work you previously queued. A provider search sends query terms to eligible providers. Local searches use the device index. If a provider finds a message before its text is available, Spoke can keep a reference to that version in the encrypted mailbox and show the provider's name in place of a matching passage. A different search replaces these references when its first page arrives. Calendar, contacts and access to other apps are unnecessary for mail.

Spoke’s use and transfer of information from Google Workspace APIs will adhere to the [Google Workspace API User Data and Developer Policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy), including its Limited Use requirements. Spoke does not sell mail, target ads with it or train a general model on it. Real provider data is excluded from the experimental model routes below.

## On this device

The app keeps a catalog and separate encrypted mailbox databases. They contain cached messages and attachment data, a full-text index, draft revisions, pending operations, reminders, preferences and enabled local features. SQLCipher protects those databases at rest. The app can read them while it is running. The encryption does not protect data on an already compromised or unlocked device.

Apple Keychain, Android Keystore-backed storage and Windows DPAPI protect keys or credential records on their respective platforms. The provider’s SDK or system browser may also retain a sign-in session. Keychain and browser state can survive an uninstall.

The Drafts list can show a short excerpt of a draft and whether it has Cc or Bcc recipients. Saving a copy keeps the active draft’s delivery choices. A copy of a sent or removed draft starts with image tracking and read receipts off. Undo can restore the original reply and the options that were on at deletion. The encrypted mailbox keeps up to 1,024 recent entries with a draft ID, delivery choices and the time. For replies it also keeps a reference to the cached message, whether you chose Reply All and a fingerprint of the sender, conversation and original message. These records contain no draft text, attachments or recipient list. Undo uses an entry once, within 24 hours. Opening the mailbox or adding another entry clears expired records. If the original message cannot be verified, Undo restores a standalone draft.

On Apple devices and Android, **Share latest message** passes the plain text of the most recent non-draft message to the system share sheet. This can include quoted text and signatures within that message. Spoke excludes attachments, address fields, separate earlier messages and draft text.

Selecting an attachment lets Spoke read the selected file. Files you export, text you copy, data sent through the share sheet, screenshots, OS backups and notification previews can remain outside the encrypted database. Choose notification visibility in system settings. Background refresh depends on the OS. No push relay is required.

[Follow-up alerts](notifications.md#follow-up-alerts) are optional per mailbox. The system sees generic alert text, a random identifier and the time of the alert. A notification can reveal that a follow-up is due even on the lock screen. It contains no message text or address.

Spoke does not send message text to product analytics or a crash reporting service. System crash diagnostics and reports you submit separately are outside the mail engine. Use synthetic data for bug reports. [Support](support.md)

## Software updates

Direct Mac, Windows and Android builds can [check GitHub for updates](updates.md) automatically. GitHub and its download hosts receive normal web request information, including the IP address, client information and requested files. On Mac, Sparkle includes the app version in its user agent. Update checks do not send account addresses, messages, search terms or sign-in tokens. Turn automatic checks off in Settings. Reading the included release notes works offline.

## Optional writing features

- Local rules and on-device suggestions work on the selected mailbox. A style profile is derived from the sent examples you select. Prepared replies are optional. Suggestions must be reviewed and can be discarded. A suggestion cannot authorize a send or change the recipient.
- On supported devices, the [device model](device-model.md) processes an approved request locally. Apple uses its on-device model. A packaged Windows app can request access to Phi Silica. Windows may download model files if you choose Install. The app shows the request before local generation on Windows. No model output is sent automatically.
- The optional Android writer can import a file from a document provider. A cloud file picker may download that file. If you choose **Download Qwen3 0.6B**, Hugging Face and its file host receive a request for that model and your IP address. Spoke does not send them mail, prompts or mailbox identifiers. Importing or downloading a model does not enable writing in any mailbox. The isolated worker processes each approved request on the device. Remove the shared file in **Settings → On-device model**.
- A [local model server](endpoints.md#use-a-local-model) runs on the same device. It can still save or forward text. Turn off cloud features and forwarding.
- **Gmail**. Version 1.0.2 uses local writing only. In source builds, cloud writing starts off for every mailbox. You can choose OpenAI or Anthropic with a direct API key, or use ChatGPT or Claude Code on desktop. Before each cloud request, check the text and destination and confirm that the account keeps mail out of training. Use a private account or workspace, turn off model improvement and do not share feedback. Spoke cannot verify [provider settings](endpoints.md#gmail). Spoke never gives a writing service your Gmail sign-in or permission to read other messages. Custom remote URLs and phone-to-desktop writing remain unavailable for Gmail.
- You can choose a [cloud provider](endpoints.md#use-a-cloud-provider) for each mailbox. An API key stays in the device’s credential store and goes directly to that provider when needed. Requesting a model list sends no mail. A writing request can contain instructions, draft text and excerpts from the selected conversation. Attachment files are excluded. Check the preview before you approve. The provider can store the text and charge for use. Canceling cannot recall a request already sent.
- Disconnecting a model provider removes its saved key and stops pending requests for that mailbox. Spoke never switches to another provider on failure.
- **[Ask ChatGPT](chatgpt-api.md)** is optional on Mac and Windows. Sign-in connects the selected mailbox to your ChatGPT account. Spoke stores the connection in the Mac keychain or uses Windows data protection for that Windows user. The model check sends a fixed test message. Each approved draft request sends OpenAI the instructions and text shown in the preview, which can include conversation excerpts. Attachment files are excluded. Do not include children’s personal information.
- OpenAI handles that text under its [privacy policy](https://openai.com/policies/privacy-policy/). Check the [data controls for personal accounts](https://openai.com/consumer-privacy/) or your [workspace terms](https://openai.com/enterprise-privacy/) before sharing mail. Spoke requests `store: false`. OpenAI may retain service logs. Requests count toward [plan limits and any enabled credits](https://help.openai.com/en/articles/20001542-using-your-chatgpt-plan-in-other-apps-and-sites). Automatic credit purchases can cost money. To stop, sign out in ChatGPT settings for that mailbox. **Remove** also clears the local connection. Canceling a request cannot retrieve text already sent.
- [Hand off reply](handoff-api.md) on Mac and Windows lets a Claude Code session read the excerpts you approve for one reply. **Copy request** puts a one-time code and instructions on the clipboard. Anyone with access to the code and the local connector could read the preview before the intended session. It expires within five minutes. Claude Code sends the excerpts to its provider and can keep a [local history](https://code.claude.com/docs/en/data-usage). Disable other tools in that session. Stopping prevents a future read but can’t recall text.
- [Desktop pairing](pairing.md) is optional for each Outlook, IMAP or POP3 mailbox. It uses the phone camera to scan a code. The Mac or Windows PC listens on a private address you select. Both devices confirm the pairing. Approving a request on the phone sends the displayed instructions and excerpts to the computer. The computer shows them before asking whether to run its local model. Pairing keys and removal records use separate encrypted stores. Revoke a device or turn pairing off to stop future use. Revocation cannot withdraw text already seen on the other device.
- The [installed Codex route](local-codex.md) is disabled until its isolation requirements can be met. No CLI sign-in file is imported.

## Send separately

[Send separately](tracking.md#send-separately) creates one message per address. The original draft can sync with your mail provider before delivery, including the full To list. Each recipient sees only their own address in the To field. The body and attachments are the same for everyone.

When you enable image tracking, each copy gets a different random link. Spoke matches a link to its recipient on your device. The image service receives no recipient list. Forwarding, caching and automatic image loads can make the activity misleading.

## The footer and sending app

Outgoing mail includes a [Sent with Spoke](https://spoke.alvinhua.ng/) link by default. Everyone gets the same link, with no message or recipient identifier. You can disable it per mailbox or per draft.

When mail headers identify a sending app or an automated message, Spoke can display those details locally. They are self-reported and cannot establish who wrote the message.

## Remote content and read receipts

Spoke displays formatted email by default. It rebuilds supported text, lists, tables, links and pictures from the message and discards sender scripts and forms. Opening older mail may download the original message again from your mail provider to restore its layout. Embedded pictures work offline, including supported PNG, JPEG, single-frame GIF and static WebP images stored directly in the email’s HTML. Spoke never sends a requested read receipt automatically.

**Show formatted email** and **Always load remote images** are separate settings in each mailbox. Both start on. Spoke keeps existing choices. Remote images load when you open a message, including in plain text if images are enabled. Junk and Trash always ask first.

With formatting off, you can allow formatting for a specific sender. With automatic image loading off, choose **Load images once** or allow the sender and the image sites used in that message. A new site needs separate approval. Turning off a switch leaves saved exceptions in place. Remove them in the mailbox’s display settings.

Spoke filters hidden pixels and known tracker addresses, but an ordinary image can still identify a message. The image host can see the request time, your IP address and identifiers in the URL. Someone can forge a From address or use a shared image host. To prevent automatic requests, turn off **Always load remote images** and remove any remote image exceptions. Revoking permission cannot undo an earlier request.

The reader lets you review supported HTTPS links in the message text and formatted email. It makes no request for a preview. Check the complete address before choosing Open. Opening it hands the address to the operating system. The destination can identify a visit by the address itself, even when images are blocked. Copying an address puts it on the system clipboard, which may keep a history or share its contents with other apps or devices.

Outgoing image tracking is off by default. You can choose [Spoke’s image service](open-service.md) or another host. Enabling it for a mailbox or message adds a unique image URL. The host can see the IP address, time and software making each request. The app keeps subjects and recipient addresses on the device when matching these requests to mail. It sends the service no mailbox address or message content.

Spoke’s service runs on Cloudflare. It stores a random image ID, expiry, first and latest load times, and a broad hint about the last request, such as a phone, computer, proxy or scanner. It does not store IP addresses or raw user agents. Links expire up to 365 days after registration. You can revoke a link sooner. Once the service confirms deletion, Spoke clears its local load times and source. The subject and single To address or group size stay in local tracking history until expiry so you can tell which link you stopped. Cloudflare may keep recovery copies for seven more days. The standalone Unix service uses 14 days. Other hosts set their own retention policies.

An image load cannot tell you who read a message. Scanners, forwarding and mail privacy features can generate or hide requests.

Requesting a [standard receipt](tracking.md) is a separate choice. It adds a header with the return address. The recipient can decline it. Disabling or disconnecting image tracking does not delete earlier images. Revoke them from history before removing the mailbox. An unconfirmed deletion can be retried.

## Stop access or remove data

1. In Outbox, check scheduled and uncertain sends first. Cancel any still-pending work you no longer want. Save unsent text elsewhere if needed. A message already accepted by a provider cannot be recalled from here.
2. In Settings, turn off writing features, clear the style profile, revoke paired devices or disconnect an endpoint as desired. You can revoke an API key at its issuer. Removing a key here does not cancel a subscription or erase data another operator has received.
3. Remove the mailbox from **Settings → Accounts**. Review the warning for unsent work. Removal deletes the local mailbox, index, local style and account credentials. If storage or the credential vault is locked, unlock it and finish cleanup. Mail and drafts already at the provider remain there. Delete them at the provider if needed. Repeat on other devices.
4. To review or revoke access, use the provider link in the mailbox settings before removal, or visit [Google linked apps](https://myaccount.google.com/linkedapps), [Microsoft personal app consent](https://account.live.com/consent/Manage) or [Microsoft work and school apps](https://myapplications.microsoft.com/) later. The browser may be signed in to a different account. Check the address before making changes. Revoking access can disconnect other installations, and an organization may require administrator assistance. For IMAP or POP, revoke the incoming app password and any separate SMTP app password at their issuers.

Mail can remain cached while the mailbox is connected. Removing files from a live device cannot guarantee their erasure from older backups, the provider, previously exported copies or recipients’ devices. See [private security reporting](../SECURITY.md) for unintended access or disclosure.
