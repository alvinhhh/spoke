# Image loads and read receipts

Incoming [remote images](privacy.md#remote-content-and-read-receipts) are blocked by default. Sending a read receipt is never automatic. An outgoing receipt request adds a standard Disposition-Notification-To header. The recipient or their mail software may decline. Requesting a receipt needs no service.

Both options start off. On Mac, open **Settings → Tracking** and choose a mailbox to set its defaults. For one message, use **More → Delivery options** in the composer.

Image tracking requires a separate [image service](open-service.md). Adding or replacing its address leaves tracking off until you enable it. You can save the address for individual messages. Changing services removes tracked images from queued mail and clears saved image choices on drafts. It leaves their receipt requests alone.

Only a random public image URL appears in the outgoing HTML. The service or its network operator can see a request's network address and time. It receives no account, message text or recipient address from Spoke. Image caching, blocking, scanners, forwarding and mail privacy proxies can all affect the result. A request does not prove delivery or tell you who read a message.

## Opens

Open **Opens** from the right sidebar to see recent image loads. Each entry lists the message subject, sending mailbox and latest known load. A message addressed to a single To recipient can show the address. For group mail you see the recipient count. The app looks up these details on the device. It never lists Bcc addresses in this view.

Turning off tracking for new messages leaves earlier activity available while the service is connected. Disconnecting hides the feed. You can still use history to revoke earlier images.

## Undoing a discard

Undo checks the options shown in the editor against those in the mailbox when the draft was deleted. Both must agree to turn a request back on. Switching image services or disconnecting one cancels the old image choice, even if you reconnect the same address. Read receipts work independently. If a restore is interrupted, a retry preserves any choices you made after the draft returned. An unavailable delivery selection leaves both options off. You can still recover the text and, when the original can be verified, resume the reply.

## Native interface

Mailbox settings and event history use `op: "tracking"`, an `accountId` and one `action`. Dispatch away from the UI thread. Keep the captured account and draft until the action finishes. Discard stale responses. The sending identity and final Send action remain in the composer.

| Action | Arguments | Result |
| --- | --- | --- |
| `status` | Optional `draftId` | Current settings or the effective draft selection |
| `configure` | `origin` (HTTPS origin string or null to remove), `pixel` and `receipt` booleans, `confirmed: true` | Updated settings |
| `choose` | `draftId`, `origin` from the displayed settings, `pixel` and `receipt` booleans | Saved selection for that editable draft |
| `events` | Optional offset, starting at zero | Up to 100 events, newest first. Continue at the previous offset plus the page length. |
| `refresh` | `eventId`, displayed `origin` | Updated event after one status check |
| `revoke` | `eventId`, displayed `origin` | Updated event after requesting deletion |

Settings return `{accountId, sample, origin, pixel, receipt}`. A null origin makes image tracking unavailable. Selecting a pixel without a configured origin is invalid. Configure with `pixel: false` and a null origin to remove a service while retaining the independent receipt setting. The ordinary `queue` action captures the current selection. Await pending edits before allowing Send. If saving a draft selection fails, keep the editor open and report the problem.

Events include eventId, subject, origin, createdAt, expiresAt, firstLoadAt and state. Times use Unix seconds. The first load is optional. Only a successful registration can add the image to outgoing HTML. A status check never initiates another send.

| State | What the client knows |
| --- | --- |
| `unavailable` | The service did not confirm registration. Mail can go out without an image. An authorized retry can repeat registration with the same capability. |
| `reserved` | The image was registered. Submission with this image has not been recorded. |
| `active` | The image was included in a submission. Delivery might still be uncertain. |
| `missing` | The service did not find the image on the last lookup. Keep any prior observation and allow another check or deletion. |
| `removing` | Removal was requested locally. A network failure or restart leaves the request available for manual retry. Suppress the image on further delivery attempts. |
| `revoked` | The service confirmed deletion. The client clears the capability and load time. |

### Recent activity

`{"op":"openActivity"}` returns the latest 100 local results across eligible accounts, sorted by most recent load. Include `accountId` to limit the query to one mailbox. Set `statusOnly` to check availability without fetching rows, or `refresh` to check the service. The two flags cannot be combined.

A refresh checks at most 12 events across accounts with a three-second budget. The response includes `accountId`, `enabled`, `partial` and `rows`. Each row includes `accountId`, `eventId`, `sample`, `subject`, `recipient`, `recipientCount`, `firstLoadAt` and `lastLoadAt`. The legacy service reports only the first load, so both times start at that value. A partial response means some events could not be checked.

Refresh only on request. Keep the previous result visible after a failed refresh, mark it stale and offer retry. On expiry the app removes the history and disables the image for outstanding retries, while preserving a separate receipt request.

The status and deletion capability stays inside the encrypted Rust store. The native client receives only a local event identifier. Disconnecting the service stops new registrations. Earlier URLs may remain active until deletion or the 14-day expiry. Removing the mailbox erases local access to those events. Offer revocation from the history before removal.
