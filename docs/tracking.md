# Delivery options

On Mac, open **Settings → Delivery** and select a mailbox. On iPhone, Android and Windows, open **Delivery options** for the mailbox. A draft can have its own settings.

## Sent with Spoke

Outgoing messages include a Sent with [Spoke](https://spoke.alvinhua.ng/) footer by default. It uses the same address for everyone. Turn it off for a mailbox or just one draft. On Apple devices, choose **More → Delivery options** in the composer. Windows and Android show the switch in the draft.

Spoke adds the footer at send time, after your signature and before quoted mail. Without a signature, it leaves three blank lines after the message. Only the word **Spoke** links to the site in formatted mail. Plain text includes the address. The footer stays out of the editable draft and the copy in your provider’s Drafts folder. Changing the default does not rewrite queued mail.

## Send separately

Put 2 to 25 different addresses in **To** on a new message. Leave **Cc** and **Bcc** empty. Choose **Send separately** and review the delivery options and addresses. On Mac and iPhone, open the arrow beside **Send**. Each person gets a message with just their address in **To**. For a shared conversation, use **Send**.

With image tracking on, each copy gets its own image link. **Opens** can show which copy loaded, even when the subjects match. A forwarded copy, mail proxy or scanner can load the same link. The address alone cannot identify the reader. A regular group message has one link for everyone.

Until delivery starts, **Undo** and **Change time** apply to everyone. Undo restores one draft. Spoke asks before sending it as a group, even after you close and reopen it. Once delivery starts, check each message in **Outbox** or **Sent**. If one copy fails, the others can still go through. If Spoke detects a change to the original provider draft before preparing the copies, check the provider’s Drafts and Sent folders before editing or resending.

## Read receipts

Read receipts are off by default. Requesting one adds a standard `Disposition-Notification-To` header. The recipient or their mail app can decline. Spoke never sends a read receipt automatically.

## Image tracking

Tracking is off by default. Choose **Use Spoke’s service** or enter the address of a compatible [image service](open-service.md). Saving the address leaves tracking off. Turn it on for one draft or set a mailbox default. Changing services clears the previous image choice on drafts and queued mail. It leaves read receipts and the footer alone.

Spoke’s service at `spoke-open.alvinhua.ng` keeps a random image ID, its expiry, the first and most recent load times and a broad category for the latest request. A link expires after 365 days. Cloudflare can retain recovery copies for up to seven more days. The standalone Unix service uses 14 days.

Only a random public image URL appears in the outgoing HTML. The service sees the request’s network address and headers. Spoke’s service does not save either. Spoke keeps the subject, mailbox and recipient details on your device. To control [incoming images](privacy.md#remote-content-and-read-receipts), use **Images** in the mailbox settings.

## Opens

Open **Opens** from the right sidebar to see recent image loads. Each entry lists the message subject, sending mailbox and latest known load. A single-recipient message can show the address. For group mail you see the recipient count. The app looks up these details on the device. It never lists Bcc addresses in this view.

The latest request may look like a phone, tablet, computer, proxy, scanner or AI agent. These are estimates. Forwarding and privacy features can produce loads without a person opening the message. Image blocking or caching can hide loads. A load alone cannot identify the reader.

Select a message and choose **Stop tracking**. For a normal group message this stops the shared link for everyone. For separate messages it affects only the selected copy. You can do this before the first image load. On Mac and iPhone open **Image history** in delivery settings or **Recent opens**. On Android open **Delivery options → Tracked messages**. On Windows open **Tracked images** and select the copy.

If several messages have the same subject, check the recipient and the time the image was added before you confirm. If deletion is unconfirmed, the link may still work. Reconnect and choose **Retry deletion** for that copy. Dismissing a warning only hides it.

Turning off tracking for new messages leaves earlier links active. Disconnecting hides the feed. You can still use delivery settings to stop an earlier link.

## Sending app

Message details can show a mail app named in the sender’s `X-Mailer` or `User-Agent` header. Spoke recognizes Claude, ChatGPT, Codex, Apple Mail, Outlook and Thunderbird. A separate label identifies messages marked as automatic by the sender. Headers can be omitted or forged. Spoke does not infer authorship from writing style.

## Undoing a discard

Undo checks the options shown in the editor against those in the mailbox when the draft was deleted. Both must agree to turn a request back on. Switching image services or disconnecting one cancels the old image choice, even if you reconnect the same address. Read receipts work independently. If a restore is interrupted, a retry preserves any choices you made after the draft returned. An unavailable delivery selection leaves both options off. You can still recover the text and, when the original can be verified, resume the reply.

## Native interface

Mailbox settings and event history use `op: "tracking"`, an `accountId` and one `action`. Dispatch away from the UI thread. Keep the captured account and draft until the action finishes. Discard stale responses. The sending identity and final Send action remain in the composer.

| Action | Arguments | Result |
| --- | --- | --- |
| `status` | Optional `draftId` | Current settings or the effective draft selection |
| `configure` | `origin` (HTTPS origin string or null to remove), `pixel` and `receipt` booleans, optional `spokeFooter`, `confirmed: true` | Updated settings |
| `choose` | `draftId`, `origin` from the displayed settings, `pixel` and `receipt` booleans, optional `spokeFooter` | Saved selection for that editable draft |
| `events` | Optional offset, starting at zero | Up to 100 events, newest first. Continue at the previous offset plus the page length. |
| `refresh` | `eventId`, displayed `origin` | Updated event after one status check |
| `revoke` | `eventId`, displayed `origin` | Updated event after requesting deletion |

Settings return `{accountId, sample, origin, pixel, receipt, spokeFooter}`. Omitting `spokeFooter` when saving preserves its current value. For connected accounts, mailbox settings can also return `hostedOrigin` as a shortcut. Selecting the shortcut fills the field. Only `origin` selects a configured service. A null origin makes image tracking unavailable. Selecting a pixel without a configured origin is invalid. Configure with `pixel: false` and a null origin to remove a service while retaining the independent receipt setting. The ordinary `queue` action captures the current selection. Await pending edits before allowing Send. If saving a draft selection fails, keep the editor open and report the problem.

Events include eventId, subject, origin, createdAt, expiresAt, firstLoadAt, state and recipientCount. The count covers distinct addresses across To, Cc and Bcc. Zero means unknown. Only a single To address can appear in the optional recipient field. For a shared image, show the count without any addresses. These details stay on the device. Times use Unix seconds. The first load is optional. Only a successful registration can add the image to outgoing HTML. A status check never initiates another send.

| State | What the client knows |
| --- | --- |
| `unavailable` | The service did not confirm registration. Mail can go out without an image. An authorized retry can repeat registration with the same capability. |
| `reserved` | The image was registered. Submission with this image has not been recorded. |
| `active` | The image was included in a submission. Delivery might still be uncertain. |
| `missing` | The service did not find the image on the last lookup. Keep any prior observation and allow another check or deletion. |
| `removing` | Removal was requested locally. A network failure or restart leaves the request available for manual retry. Suppress the image on further delivery attempts. |
| `revoked` | The service confirmed deletion. The client clears the capability, load times and source. The local history keeps the subject and single To address or group size until expiry so the sender can identify the stopped link. |

### Separate delivery

An editor response can include `newComposition` and `wasSeparate`. Keep these flags out of draft content. A forward can also have no thread ID, so offer **Send separately** only for a new composition.

`queueSeparately` takes the usual draft, sender, revision and timing fields plus `recipientCount` and the reviewed `delivery` settings. If the settings change before queuing, reload them and ask again. Never fall back to a group send. Outbox returns `separateCount` while one ticket still controls all copies. Each copy gets its own ticket and Message-ID when delivery begins.

On a previously separate draft, ordinary `queue` and `queueAndDone` with multiple recipients require `acknowledgeGroup: true` and the exact saved revision. Ask before setting this flag. If another editor scheduled the draft separately, an older window can receive `groupConfirmationRequired` even without the hint.

### Recent activity

`{"op":"openActivity"}` returns the latest 100 local results across eligible accounts, sorted by most recent load. Include `accountId` to limit the query to one mailbox. Set `statusOnly` to check availability without fetching rows, or `refresh` to check the service. The two flags cannot be combined.

A refresh checks at most 12 events across accounts with a three-second budget. The response includes `accountId`, `enabled`, `partial` and `rows`. Each row includes `accountId`, `eventId`, `sample`, `subject`, `recipient`, `recipientCount`, `firstLoadAt` and `lastLoadAt`. If available, `lastLoadSource` describes the same request as `lastLoadAt`. The legacy service reports only the first load, so both times start at that value. A partial response means some events could not be checked.

Refresh only on request. Keep the previous result visible after a failed refresh, mark it stale and offer retry. On expiry the app removes the history and disables the image for outstanding retries, while preserving a separate receipt request.

The status and deletion capability stays inside the encrypted Rust store. The native client receives only a local event identifier. Disconnecting the service stops new registrations. Earlier URLs may remain active until deletion or the expiry shown in history. Removing the mailbox erases local access to those events. Offer revocation from the history before removal.
