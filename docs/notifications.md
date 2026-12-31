# Mail sync and notifications

Spoke checks mail directly with each provider. Local follow-up alerts work without a relay. There is no push service for incoming mail.

The relay below is an optional design for deployments that need shorter delays. The provider requirements and estimates were checked on 24 December 2026. No relay has been deployed or measured.

## When a reply cancels a follow-up

Spoke looks for an answer from someone on the original recipient list. A reply can arrive in another conversation or before the Sent copy. If the provider changes the message ID, Spoke checks the ID against the confirmed copy in that mailbox. A reply to an earlier edit leaves the newer reminder alone. Without reply headers, the sender, conversation and send time have to match.

If Sent arrives late, Spoke checks the provider's send time against replies it already saw. Moving a reply to Trash does not undo that observation. A later copy in the inbox cannot change a confirmed send time. A corrected time in Sent can restore a follow-up, but the same acknowledged alert won't post again.

For replies without headers, the encrypted mailbox keeps a timestamp and conversation ID for up to 32 recent candidate conversations per send. Once the Sent folder identifies the conversation, Spoke discards the other candidates. Dismissing or replacing the reminder clears its candidates. Spoke can still check an older reply if it is cached. A reply that was never synced, or whose evidence is no longer available, can leave the reminder active.

An older Gmail cache can lack the link between the original ID and the ID in Sent. During sync, Spoke can check the saved item's headers with Gmail. This lookup cannot send a message. If the evidence is incomplete, the reminder stays active.

## Recommendation

Do not build a relay for the first release. Keep syncing directly with Gmail and Microsoft, and say in the app that mail can arrive late while Spoke is in the background.

- **No relay can promise delivery.** Apple [does not guarantee background pushes](https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app). Google [suggests normal priority for new mail](https://firebase.google.com/docs/cloud-messaging/android-message-priority), which can wait while the phone sleeps.
- **Only the phone can renew.** Gmail and Microsoft stop reporting changes after at most seven days unless the app asks again. A relay could do that itself only if it held the mailbox's sign-in, and then a break-in would expose the mail.
- **Gmail is hard to offer to everyone.** Google still [recommends polling](https://developers.google.com/workspace/gmail/api/guides/push) for apps on people's own devices. A relay for other people's Gmail probably also needs a paid [security assessment every year](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification).

Measure delays on [real phones](#checks-before-release) for a week before adding a relay. If they are too long, try the following options in order.

1. **Outlook on Android without a relay.** Microsoft Graph can now [send to Web Push addresses itself](https://learn.microsoft.com/en-us/graph/api/resources/subscription?view=graph-rest-1.0). This is described for browsers. Whether it works for an Android app is untested.
2. **Outlook on Android through a relay.**
3. **Gmail**, for people with their own Google project and their own build.
4. **iPhone.** It needs a paid Apple team, and Apple advises against more than two or three silent wakes an hour.

## Scheduled mail

The device where you schedule a message keeps it in **Outbox**. You can change the time or cancel it there. A draft saved with your provider does not make Gmail or Outlook responsible for sending it.

- **Mac** — You can close the window. Leave Spoke running and the Mac awake and online. If you quit, pending mail waits for the next launch.
- **Windows** — Leave Spoke open. You can minimize the window. Closing the app stops delivery until you reopen it.
- **iPhone and Android** — Spoke requests background time for queued mail. The phone can delay or skip that request. Open Spoke on the sending device if the message is overdue.

If the connection drops during a send, check **Sent** before sending another copy. In an empty **Outbox**, **Open Sent** takes you there in the same mailbox. Spoke holds any message whose delivery it cannot confirm.

For a deadline that has to hold while the device is off, schedule the message in the provider's own app. Gmail's [message](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.messages/send) and [draft](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.drafts/send) send methods take no scheduled time. Exchange has a [deferred send property](https://learn.microsoft.com/en-us/office/client-developer/outlook/mapi/pidtagdeferredsendtime-canonical-property). [Microsoft Graph's send response](https://learn.microsoft.com/en-us/graph/api/user-sendmail) only confirms acceptance. Spoke can't use that response to verify Outlook will wait until the requested time.

## Background sync

Open **Settings → Accounts** to check a mailbox. **Inbox checked** records the last successful check for new mail, even while Spoke is downloading older messages. **Last synced** shows the last completed sync if no Inbox time is available. A failed check leaves the previous time in place.

To check one mailbox without switching inboxes, open the account switcher.

- On Mac, hover over the address and click **Refresh**. With the keyboard, choose the address with the arrow keys, press Tab, then Return.
- On iPhone, press and hold the address and choose **Refresh**.
- On Windows, choose **Refresh account** and the address. **F5** checks all accounts, starting with the selected mailbox.
- On Android, choose **Refresh** in **Accounts**.

Spoke checks connected accounts on launch. For Outlook, opening Spoke or choosing **Refresh** checks the newest Inbox mail first, even during an import. The next automatic check can continue downloading older mail.

These intervals start after a successful check. A slow network, a provider's rate limit or a sign-in error can delay the next check.

| App | Sync schedule | Requirements |
|---|---|---|
| [Android](../native/android/app/src/main/java/org/spoke/mail/Sync.kt) | Outlook every 15 seconds, other accounts every minute while visible. Requests a [background check](../native/android/app/src/main/java/org/spoke/mail/Spoke.kt) every 30 minutes with a network connection | Android can [defer work during sleep](https://developer.android.com/training/monitoring-device-state/doze-standby) or [limit it for rarely used apps](https://developer.android.com/topic/performance/power/power-details) |
| [iPhone](../native/apple/Spoke/SpokeApp.swift) | Outlook every 15 seconds, other accounts every 30 seconds while open. Requests another check after 15 minutes in the background or sooner for a scheduled send | [iOS chooses when to run the check](https://developer.apple.com/documentation/backgroundtasks/bgtaskrequest/earliestbegindate). A locked phone can prevent access to mailbox keys |
| [Mac](../native/apple/Spoke/Mail/Workspace.swift) | Outlook every 15 seconds, other accounts every 30 seconds. Both intervals double while inactive | Spoke must be running and the Mac awake |
| [Windows](../native/windows/Binding/SyncPump.cs) | Every 15 seconds while active, every minute while inactive | Spoke must be running and the PC awake |

### Follow-up alerts

These are local alerts for sent messages with reminders. They do not require a relay or an extra mail permission. Turn on **Follow-up alerts** for a mailbox to allow them on this device. A platform permission request can appear when enabling alerts. You can still check follow-ups in the app if you decline.

The [follow-up list](bindings.md#contact-and-thread-follow-ups) includes upcoming reminders. Only due items can trigger an alert. Dismissing or rescheduling a reminder changes it on this device only. The next check drops it from the due group. During the 30-second undo window, Spoke still checks for replies. Undo keeps an answered reminder closed and preserves any alert acknowledgement for the restored date.

Spoke checks for due reminders while it can run. On iOS a background refresh is discretionary. On Android a local worker requests a check every 30 minutes for opted-in connected mail. The OS can defer it. Sample mail uses its own worker. No exact alarm is requested. On desktop the app needs to be open.

A [local decision](bindings.md#follow-up-alerts) groups due reminders by mailbox and uses an opaque notification ID. A banner says “Follow-up due” without a name, address or subject. It means the local mailbox has a due reminder. A reply can already be at the provider when the device is offline. Once a qualifying reply syncs, the next check removes that reminder from the group and withdraws an empty group. Turning alerts off does not dismiss reminders.

Each platform waits for a recent sync attempt before showing a new alert for a connected mailbox. Offline checks rely on cached mail. A reply can be on the next page, in a new listing after the provider dropped its sync cursor, or already filed outside the Microsoft inbox. Spoke gives those updates up to 45 seconds before showing the reminder. Restarts and other busy folders cannot extend the same alert’s wait. Initial backfill, a failed connection and a provider retry delay do not hold an alert. The next check may be later if the app is suspended.

A reminder can request a receive-only check. This honors the provider's retry time. It never submits drafts, sends queued messages or applies mailbox actions.

- On an inactive Mac a new alert can request a check. A displayed alert can request another check after 15 minutes.
- On Android, the background worker can look for replies when an alert is due and the last attempt is over a minute old. It can check an existing banner again after 15 minutes. Tap an alert to open **Follow-ups** for that mailbox. If you’re writing a message, finish or close the draft first. Spoke checks that the reminder is still active before opening the list.
- On iOS and macOS, a mailbox that has finished checking for replies can show an alert while another is still updating. This also applies to iOS background refresh.
- On Windows, a new alert can request one check between regular refreshes when the app is inactive. A refresh due within 30 seconds takes priority. The in-app notice is available if Windows cannot show a banner. Turning off alerts cancels pending banner requests and closing the app waits for the setting to be saved.

A reply can arrive while the OS is showing the banner. Spoke rechecks the group and requests removal, but cannot retract a sound or a banner someone has already seen.

### What happens on a short wake

The phone requests `backgroundSync` once per mailbox. Rust checks the Microsoft inbox before continuing the interrupted folder rotation. A run can fetch up to eight pages, with a shared 20-second HTTP budget. Each page has its own durable checkpoint. Folder-specific failures keep results marked incomplete while other folders continue. An expired wake does not imply a pending send failed.

A cold start on a locked iPhone can still fail. The store key and saved sign-ins are [readable only while the phone is unlocked](https://developer.apple.com/documentation/security/ksecattraccessiblewhenunlockedthisdeviceonly). Spoke requests the next refresh even if it could not unlock this time. An already open cache may sync while its access token remains valid. The OS decides when the next opportunity occurs. These conditions still need physical device testing.

A relay would run into the same gaps. In another way Spoke is ready for one: sync always starts from the app's own saved position, so a lost, late, repeated or forged wake can only cause a delay or an extra check.

## The proposed relay

None of this exists. The relay would be one small service with a small database. It is off by default and never required. Apple [does not allow](https://developer.apple.com/app-store/review/guidelines/) an app to depend on push, or to send sensitive data through it.

```text
Gmail ── Pub/Sub ──┐
                   ├── relay ── Apple or Google push ── Spoke ── Gmail or Microsoft
Outlook (Graph) ───┘
```

1. Spoke itself asks Gmail or Microsoft to report changes to the relay. The relay gets no token that opens mail.
2. The provider tells the relay that a mailbox changed.
3. The relay sends the phone a wake, a message that only says "check for mail".
4. Spoke checks the inboxes of all accounts directly with the providers. It decides itself whether to show a notification.

Every wake is the same, whatever the account, provider or reason:

| Channel | Content | Delivery |
|---|---|---|
| Apple (APNs) | `{"aps":{"content-available":1}}` | Type `background`, priority 5 |
| Google (FCM) | `{"w":"1"}` | Normal priority, one fixed collapse key |
| [Web Push](https://www.rfc-editor.org/rfc/rfc8030) | `{"w":"1"}`, encrypted for the phone | Normal urgency, one fixed topic |

The only other message is a random code, sent while a phone registers. FCM is not encrypted end to end, and Google itself suggests [empty messages](https://firebase.google.com/docs/cloud-messaging/encryption) as one answer to that.

The first change goes out at once. After that the relay waits at least three minutes on Android and 30 minutes on iPhone, and merges whatever arrives in between. This keeps within [Google's allowance](https://firebase.google.com/docs/cloud-messaging/throttling-and-quotas) and [Apple's advice](https://developer.apple.com/documentation/usernotifications/pushing-background-updates-to-your-app). A second message can therefore take half an hour to show up on an iPhone.

- **Visible alerts on iPhone** would be faster. The relay would send "New mail", and [an extension in the app](https://developer.apple.com/documentation/usernotifications/modifying-content-in-newly-delivered-notifications) would fill in the details. But the extension cannot hide an alert without [an entitlement from Apple](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.developer.usernotifications.filtering). Gmail also reports changes that are not new mail, so people would get alerts for nothing.
- **Desktop apps** are left out. They sync while they are open. On Windows, push in the background [needs an Azure registration and package identity](https://learn.microsoft.com/en-us/windows/apps/develop/notifications/push-notifications/push-quickstart).

## What the providers impose

| | Gmail | Outlook |
|---|---|---|
| Reports to | A Pub/Sub topic in [the Google project that owns the sign-in](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/watch) | [Any public HTTPS address](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks) |
| Sends | [Email address and history number](https://developers.google.com/workspace/gmail/api/guides/push), readable | [User, message, tenant and subscription IDs](https://learn.microsoft.com/en-us/graph/outlook-change-notifications-overview). No address, sender or subject |
| Trigger | Any change to mail with the chosen label. There is no filter for new mail only | Mail added to the inbox, if the app asks only for [`created`](https://learn.microsoft.com/en-us/graph/outlook-change-notifications-overview) and sets no filter |
| Speed | One a second per user at most. [Further ones are dropped](https://developers.google.com/workspace/gmail/api/guides/push) | [Under a minute on average, three at most](https://learn.microsoft.com/en-us/graph/change-notifications-overview#latency) |
| Renewal | At least [every seven days](https://developers.google.com/workspace/gmail/api/guides/push). Google advises daily | [Under seven days](https://learn.microsoft.com/en-us/graph/api/resources/subscription?view=graph-rest-1.0), and sooner when Microsoft asks |
| Second device | Must use the same topic. Developers report that [another one is refused](https://stackoverflow.com/questions/31716107) | [Refused as a duplicate](https://learn.microsoft.com/en-us/graph/api/subscription-post-subscriptions?view=graph-rest-1.0#duplicate-subscription-behavior), says Microsoft. Developers report that [it works](https://learn.microsoft.com/en-us/answers/questions/5600330/clarification-on-duplicate-subscription-behavior-f) |

**Outlook may need the phone about once an hour.** Microsoft says that notifications [stop when an access token expires](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks#authentication), generally within an hour, and that it retries for four hours. It can also [ask for renewed access](https://learn.microsoft.com/en-us/graph/change-notifications-lifecycle-events) at any time, from every few minutes to rarely. For mail, one developer [never got such a request](https://learn.microsoft.com/en-us/answers/questions/2122441/outlook-message-subscription-reveived-nothing-abou), another [got them every 15 minutes](https://learn.microsoft.com/en-us/answers/questions/737296/why-am-i-receiving-reauthorizationrequired-lifecyc). If it is hourly, a sleeping phone cannot keep up for long. Measure this before building anything.

**Gmail can cause a loop.** Each `watch` call [sends a notification at once](https://developers.google.com/workspace/gmail/api/guides/push). An app that renews on every wake would keep waking itself, so it renews at most once a day.

## What self-hosting covers

| Step | With the official app | With your own build |
|---|---|---|
| Outlook to relay | Any relay | Any relay |
| Gmail to relay | Not in practice. The maintainer would have to set up a topic for each relay, and their project would carry the addresses of its users | Your own Google project in [Personal mode](https://support.google.com/cloud/answer/15549945), for your own account only |
| Relay to Android | Web Push through [UnifiedPush](https://unifiedpush.org/users/faq/) or [Google's servers](https://unifiedpush.org/kdoc/embedded_fcm_distributor/). FCM's own interface needs the app's Firebase credentials | The same, or your own Firebase project |
| Relay to iPhone | Only through a push gateway that the maintainer runs | Your own [paid Apple team](https://developer.apple.com/help/account/reference/supported-capabilities-ios/) |

With the official app, a relay that is entirely your own is realistic only for Outlook on Android. UnifiedPush [says itself](https://unifiedpush.org/news/20250131_push_for_decentralized/) that Google hardly documents Web Push for apps.

- One Gmail topic for all relays will not do. Pub/Sub [cannot filter by address](https://docs.cloud.google.com/pubsub/docs/subscription-message-filter), so every operator would see everyone's changes.
- The maintainer must never share the Apple key. Whoever has it and a device token can put any text on that phone.

## What each party learns

| Party | Learns |
|---|---|
| Gmail or Microsoft | The relay's address, or the topic. They hold the mail already |
| Pub/Sub, for Gmail | Email address, history number and time of every change. The project's owner can read them |
| Relay | When each mailbox changes, the phone's push address, and its IP address when it registers or renews. In passing also what the provider sends, see above |
| Apple or Google as push service | That this device uses Spoke, and when it is woken. Governments [ask Apple who is behind a push token](https://www.apple.com/legal/transparency/push-token.html) |
| Host and network | IP addresses, times and sizes |

Apart from the mail provider, nobody here gets a password, sender, subject or mail text. The times alone still show when someone gets mail and roughly how much. Merging wakes hides some of this from Apple and Google, but not from the relay.

## Trust and proof of ownership

- **Phone.** The relay sends a random code to the push address. The phone returns it, signed with a key made for this relay. Every later change needs the same key. Nobody can register someone else's phone.
- **Outlook mailbox.** Nothing to prove. An app can subscribe [only to the mailbox of the person signed in](https://learn.microsoft.com/en-us/graph/outlook-change-notifications-overview). Spoke gives Microsoft a random `clientState` and the relay its hash. The relay drops everything that [does not match](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks). If Microsoft refuses a second device, both have to share one entry and prove the account with a [Microsoft ID token](https://learn.microsoft.com/en-us/entra/identity-platform/id-token-claims-reference).
- **Gmail mailbox.** This needs proof, because Pub/Sub names only an address. Otherwise anyone could register a stranger's address and learn when they get mail. Spoke sends a Google ID token that contains the relay's code. The relay checks [signature, audience, issuer, expiry and that Google is authoritative for the address](https://developers.google.com/identity/gsi/web/guides/verify-google-id-token), then keeps only a keyed hash of the address. It never accepts an access token as proof.
- **Pub/Sub.** The relay checks [Google's signed token](https://docs.cloud.google.com/pubsub/docs/authenticate-push-subscriptions) on every delivery, including audience and sender.
- **Strangers.** The operator hands out codes for registering, so the relay is not open to everyone.
- **Addresses from outside.** With Web Push the phone tells the relay where to send. The relay allows only public HTTPS addresses and follows no redirects. When Microsoft [checks the relay's address](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks), the relay repeats the given text as plain text, with a length limit.

A hostile relay, or one that is broken into, can watch when mail arrives, hold back wakes or send too many. It cannot read, change or send mail, because it holds nothing that could. Spoke therefore takes no text, account or address from a wake, limits how often wakes start a sync, and keeps its own schedule.

## Lifecycle and revocation

1. **Turn on.** The user enters the relay's address and a code. Spoke first shows what the relay will learn.
2. **Register.** The phone proves its push address within ten minutes.
3. **Subscribe.** Spoke calls `watch` or creates a subscription for each account the user picks.
4. **Renew.** On launch, in the foreground, in background runs and on a wake. Gmail at most once a day. Outlook whenever the last renewal is more than 30 minutes old, because Microsoft can ask at any time and a wake does not say why. One [`PATCH` with a new expiry](https://learn.microsoft.com/en-us/graph/change-notifications-lifecycle-events) covers both the subscription and the access.
5. **Lapse.** Without renewal the provider stops within seven days, and the relay deletes the entry. Settings show "Paused" and the time of the last wake.
6. **Turn off.** Spoke deletes the relay's entry and the Microsoft subscription, and gives up the push token. Gmail's [`stop`](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/stop) ends reports for the whole mailbox, so only the person's last device calls it. If the phone is offline, Spoke keeps a note and finishes later, as Android already does when it removes an account.

After losing a phone, withdraw Spoke's access in the Google or Microsoft account. The phone can then no longer renew, and its entry lapses within seven days. The person's other devices have to sign in again.

Settings should promise nothing: "Spoke asks for a signal when mail changes. Your phone can still delay or skip it."

## Failures and recovery

| What happens | Effect | Recovery |
|---|---|---|
| Any hop drops or delays a message | Mail is late | The next wake, launch or background run catches up |
| Relay is down | No wakes | Pub/Sub keeps messages for [seven days by default](https://docs.cloud.google.com/pubsub/docs/subscription-properties). One day is enough here. Microsoft [retries for four hours](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks), then drops them. Afterwards one wake per phone will do |
| Relay answers slowly | Microsoft [delays notifications, then drops them](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks#throttling) | Answer first, send the wake after that |
| Relay loses its database | No wakes | It acknowledges and drops what it does not know. Phones register again at their next renewal, with the code they saved. No backup is needed |
| Push token changes | Apple answers [410](https://developer.apple.com/documentation/usernotifications/handling-notification-responses-from-apns), Google [`UNREGISTERED`](https://firebase.google.com/docs/cloud-messaging/manage-tokens) | The relay deletes the entry. Spoke [sends the current token at every launch](https://developer.apple.com/documentation/usernotifications/registering-your-app-with-apns) |
| Push service is down | Wakes are late | Retry with growing pauses, with Apple [after 15 minutes](https://developer.apple.com/documentation/usernotifications/handling-notification-responses-from-apns). Give up after a day |
| Wakes are repeated, out of order or forged | Extra checks | Spoke limits how often it checks |
| Microsoft removes a subscription | [Changes in between are not reported](https://learn.microsoft.com/en-us/graph/change-notifications-lifecycle-events) | The relay sends a wake. Spoke subscribes again and syncs as usual |
| Password changes | Google [ends the sign-in](https://developers.google.com/identity/protocols/oauth2#expiration) | Spoke asks the user to sign in again |
| Saved sync position is too old | | Handled today. Spoke marks the gap and lists the mail again |
| App is force-quit or force-stopped, or the phone is off | Nothing runs on [iPhone](https://developer.apple.com/documentation/uikit/uiapplicationdelegate/application(_:didreceiveremotenotification:fetchcompletionhandler:)) or [Android](https://developer.android.com/about/versions/15/behavior-changes-all) | Spoke syncs and renews when it is next opened |
| 31 days without Gmail traffic | Pub/Sub [removes its idle subscription](https://docs.cloud.google.com/pubsub/docs/subscription-properties) | Set it to never expire |
| A push key leaks | Others can send to phones whose tokens they also have | Revoke it at Apple or Google. Use an Apple key that is [limited to Spoke](https://developer.apple.com/documentation/usernotifications/establishing-a-token-based-connection-to-apns) |

## Secrets and logs

The Apple key, Google service account, Web Push key, hash key and registration codes belong in the host's secret store, not in the image, the database or a URL. Push tokens are encrypted in the database.

Logs may hold the time, provider, kind of result, count and duration, for a week at most. They must never hold:

- request bodies or query strings. Microsoft puts its `validationToken` into the query string.
- `Authorization` headers, ID tokens, `clientState` or codes
- push tokens or Web Push addresses. Such an address [works like a password](https://unifiedpush.org/developers/spec/android/).
- email addresses or their hashes, history numbers, or user, message, tenant and subscription IDs

The web server in front and the host keep logs of their own. Turn off query strings and client addresses there too. The same rules hold for crash reports, metrics and the app's own log.

## Cost

| Item | Price | Note |
|---|---|---|
| Gmail `watch` | None listed | Uses 100 of [6,000 units a minute](https://developers.google.com/workspace/gmail/api/reference/quota) per user. Google plans charges above 80 million units a day, with at least 90 days' notice |
| Microsoft Graph | Not on the [list of paid APIs](https://learn.microsoft.com/en-us/graph/metered-api-list) | At most [1,000 subscriptions](https://learn.microsoft.com/en-us/graph/outlook-change-notifications-overview) per mailbox |
| Pub/Sub | [10 GiB a month free](https://cloud.google.com/pubsub/pricing), then 40 USD per TiB | Counts at least 1 KB per request |
| FCM | [Free](https://firebase.google.com/pricing) | Needs Google Play services on the phone |
| Cloud Run | [Free](https://docs.cloud.google.com/free/docs/free-cloud-features) up to 2 million requests a month | Has to start and answer Microsoft within three seconds |
| Or a small server | [Free](https://docs.cloud.google.com/free/docs/free-cloud-features) in three US regions, plus about 3.65 USD a month for its [public address](https://cloud.google.com/vpc/network-pricing) | One `e2-micro` |
| Apple Developer Program | [99 USD a year](https://developer.apple.com/programs/whats-included/) | Needed for push and for the App Store |
| Google Play | [25 USD once](https://support.google.com/googleplay/android-developer/answer/6112435) | Not needed for push. New personal accounts first need [12 testers for 14 days](https://support.google.com/googleplay/android-developer/answer/14151465) |
| Google security assessment | [Agreed with the assessor](https://support.google.com/cloud/answer/13463817), every year | Assume one for a Gmail relay that serves others, see [registration](registration.md#security-assessment). No official figure was found |

Google's free limits need a billing account and [can change with 30 days' notice](https://docs.cloud.google.com/free/docs/free-cloud-features).

Assume 200 changes a day per mailbox. Ten mailboxes then make 60,000 notifications a month, about 0.12 GB in Pub/Sub, and fit the free limits. A thousand make six million. Pub/Sub then costs around 0.05 USD a month, and Cloud Run is no longer free. The larger cost is time for updates, monitoring, key changes and support.

## Checks before release

Test a locked launch and the next background refresh on a real iPhone. Retain the unlocked-only key policy unless the user explicitly chooses background access. A future setting for [access after first unlock](https://developer.apple.com/documentation/security/ksecattraccessibleafterfirstunlockthisdeviceonly) would allow the app to read keys while the screen is locked. It would also need to migrate existing keys.

A new mail service would also need these changes.

1. A separate switch for new mail alerts. Permission for follow-up alerts does not imply the user wants notifications about incoming mail.
2. On iPhone the push entitlement and the `remote-notification` background mode.
3. On Android a wake that only starts a WorkManager job, because the push handler has [about ten seconds](https://firebase.google.com/docs/cloud-messaging/android/receive).
4. For Gmail an ID token. Neither phone app uses one today.
5. Settings for the relay's address, the time of the last wake, "Paused" and turning off.

## Test checklist

The relay and live delivery checks remain open. Use only test accounts with their owners' permission.

Before building a relay, run these checks.

- [ ] Outlook: subscribe, close the app and send a message every 30 minutes for six hours. Note what still arrives after the token expires. Repeat with and without a lifecycle address, for a personal and a work account.
- [ ] Outlook: offer Graph a Web Push address from an Android app. Note whether it is accepted and what arrives while the phone sleeps.
- [ ] Outlook: create the same subscription from two devices.
- [ ] Gmail: call `watch` from two devices, with one topic and with two. Note what `stop` on one does to the other.
- [ ] Gmail: watch only the inbox, then receive, read, archive, label and send. Note what triggers a notification.
- [ ] Both phones: measure the delay from arrival to notice for a week, without a relay and with the fixes above. Keep only the numbers.

Ownership:

- [ ] Another person's address, another phone's token, and used or expired codes are refused.
- [ ] The address in the ID token matches the one in Gmail's notifications, including capitals, dots, aliases and Workspace accounts.
- [ ] Forged posts with a wrong or missing `clientState` or Google token wake nobody.
- [ ] Nothing that Microsoft sends to the relay works as a token for mail. Its page speaks of [an access token sent to the endpoint](https://learn.microsoft.com/en-us/graph/change-notifications-delivery-webhooks#authentication), but shows only the validation text.

Phones:

- [ ] iPhone: locked, restarted and not yet unlocked, force-quit, Low Power Mode, Background App Refresh off, notifications refused.
- [ ] Android: asleep, in each standby bucket, battery use restricted, force-stopped, without Google Play services, notifications refused.
- [ ] On iPhone, the inboxes of five accounts are checked within the 30 seconds that Apple allows. On Android, the push handler hands over to a job within ten.

Recovery:

- [ ] Relay off for one hour, five hours and two days. Mail is complete after the next sync, and a backlog makes one wake.
- [ ] Relay database deleted. Phones register again without help.
- [ ] Phone off for eight days. Settings show "Paused", and opening Spoke renews.
- [ ] Password changed, and access withdrawn. Reports stop, and Spoke asks for a new sign-in.
- [ ] 1,000 wakes in a minute, repeated and out of order. One sync runs at a time, and nothing appears twice.
- [ ] Renewing `watch` starts no loop.
- [ ] Turning off while offline is finished later. A second device keeps working.

Privacy and operation:

- [ ] Captured wakes are identical for all accounts, providers and reasons.
- [ ] Put marker values into addresses, tokens, codes, `clientState` and IDs. None shows up in the logs of the relay, web server, host or app, also after errors and crashes.
- [ ] The database holds no readable address, message ID or push token.
- [ ] After a cold start, the relay answers Microsoft's address check within 10 seconds and notifications within 3.
- [ ] The bill after a week matches the table.

## Open questions

- Does an Outlook subscription outlive the access token it was made with? The answer decides whether Outlook is practical at all.
- Does Google count an address with a history number as restricted mail data? This page assumes so. Ask Google before running a relay for others.
- Who would run and pay for a gateway for iPhones, and answer legal requests about it?
