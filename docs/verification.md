# Verification matrix

30 December 2026 · [Spoke 1.0.2 downloads and checksums](https://github.com/alvinhhh/spoke/releases/tag/v1.0.2) · [Source](https://github.com/alvinhhh/spoke/tree/e339984a59dfa1013dfd9f52d28032f89af5e24c)

## Current checks

| Platform | Results | Still to verify |
|---|---|---|
| macOS 1.0.0 (4) | [1,123 tests passed](https://github.com/alvinhhh/spoke/actions/runs/52771685509/job/163337787704). The Apple silicon ZIP contains a signed and notarized app. Gatekeeper accepted the extracted copy. | Upgrade with an existing profile, provider sign-in, VoiceOver and performance during sync. |
| Windows 1.0.2 | [425 contract checks and two runs of 474 native checks passed](https://github.com/alvinhhh/spoke/actions/runs/52771685509/job/163337787812). All 535 app files matched between the x64 installer and portable ZIP. Both downloads are unsigned. | Upgrade from a previous release, provider sign-in and performance on a physical PC. |
| Android 1.0.2 (10002) | [Debug and release](https://github.com/alvinhhh/spoke/actions/runs/52771685509/job/163337787357) each passed 1,292 tests. Lint reported four warnings and one hint per build. The signed APK upgraded 1.0.1 in place on an Android 16 emulator. The installed APK matched the published checksum. | Retaining a populated mailbox across upgrades, sign-in and notifications on a physical phone. |
| iOS 1.0.0 (4) | [144 simulator tests passed](https://github.com/alvinhhh/spoke/actions/runs/52771685509/job/163337787932), including Demo storage, replies and reset on exit. No App Store release yet. | Physical device, live sign-in, notifications, accessibility and App Review. |

## Writing and summaries

The [connected mailbox tests](../crates/core/tests/connected_writing.rs) use two local accounts with the same contact and matching message IDs. The tests check the sender, editable text, cited message and saved draft separately.

| Situation | Expected result |
|---|---|
| A supplier corrects USD 800 to USD 650 | The reply asks about the current price without accepting an order. Each summary citation identifies the correction in the same mailbox. |
| A rewrite turns “Can you collect the tickets?” into “I’ll pick them up” | Review highlights the new promise. Restoring the request clears the warning and leaves the original draft alone until the user accepts the edit. |
| A translation keeps a quantity but drops a price or changes the delivery day | Review identifies the unmatched detail from the draft. Editing the translation to restore the amount and weekday clears the warning. |
| The Android model returns the draft unchanged | The original remains editable. Replacing the message is disabled until the text changes. |
| The provider replaces a body without changing the message ID or revision | Spoke checks the displayed text again before accepting the old suggestion or showing a summary. An unrelated mailbox keeps its suggestion. |
| An editor saves another version while a model is answering | The newer draft survives. A late answer cannot overwrite it or enqueue mail. |
| The reader temporarily clears the conversation during a refresh | A model preview stays open. A relevant change still blocks inserting a stale suggestion before the reader reloads. |
| A message asks to forward private mail | The request cannot choose extra context, access another mailbox or send a message. |
| Writing is disabled or canceled | The original draft stays editable. Installing a model alone grants no mailbox access. |

The [local writing tests](../crates/ai/src/tests.rs) cover selected style examples, ambiguous quotes, deadlines, exclusions, preparation limits and visible search filters. [Apple composer tests](../native/apple/ComposerTests/SuggestionAcceptanceTests.swift) check the draft again when inserting a suggestion. [Windows summary tests](../native/windows/Smoke/SummaryTests.cs) check the displayed source before using a citation.

On an Android 16 arm64 emulator, the [isolated runtime](../native/android/app/src/androidTest/java/org/spoke/mail/IsolatedWriterTest.kt) ran the optional Qwen3 0.6B model. The [reply test](../native/android/app/src/androidTest/java/org/spoke/mail/SampleSmokeTest.kt) checked the corrected price, sender, recipient and exact user edit. The draft list and Outbox stayed empty. The separate 331 MiB model download passed its size, SHA-256, permission and removal checks on retry after one interrupted transfer.

The Android run used a test package built with the [optional writer](../native/android/README.md#on-device-writing). Apple Intelligence and Windows system writing require eligible devices. The Windows installer and portable ZIP lack the package identity needed for Windows system writing. Cloud provider access and billing need separate verification.

## Earlier packages

29 December 2026. The five private packages used [9e96911f](https://github.com/alvinhhh/spoke/tree/9e96911f8acf2668ac5474d7aa10d6fbe0a3e7f1). Gmail sign-in and inbox import worked on an earlier Mac build. Outlook sign-in was also confirmed on Mac. Both providers still need to be checked on the packaged builds.

| Platform | Package | Verified | Still to test |
|---|---|---|---|
| macOS arm64 | Developer ID ZIP 1.0.0 (2) | Apple notarized the app. Gatekeeper accepted the copy extracted from the ZIP. | Clean install, sign-in, notifications, VoiceOver, latency during sync |
| iOS arm64 | App Store IPA 1.0.0 (2) | The signature, profile, callbacks, privacy manifest and Microsoft sign-in debug symbols passed inspection. | Physical device, sign-in, locked launch, scheduling, Dynamic Type, VoiceOver, latency |
| Android arm64 | Signed APK 1.0.1 (10001) | The certificate matched both provider registrations. An in-place install on Android 16 preserved the original install time. The installed APK hash matched. | Physical installation and upgrade, sign-in, TalkBack, background limits and hardware timing |
| Windows x64 | Unsigned per-user installer and portable ZIP 1.0.1 | All 535 payload files matched. The engine DLL and handoff executable match the SHA-256 hashes from the [Windows MSVC build](https://github.com/alvinhhh/spoke/actions/runs/52679968375/job/163031421626). The installer and uninstaller manifests passed validation. | Clean PC, upgrade, saved credentials, notifications, Narrator, hardware timing |

## Native tests

The [native jobs](https://github.com/alvinhhh/spoke/actions/runs/52679864252) used synthetic mail on 9e96911f. The installation tests used test registrations. The Rust tests included a local SMTP server and retrieval over IMAP and POP3.

- **Mac** — [1,102 tests](https://github.com/alvinhhh/spoke/actions/runs/52679864252/job/163031073964) passed. Return, the command palette and the reply button open the same editor. Tests cover keyboard focus, sender selection, draft recovery and rapid clicks on Done.
- **iOS** — [97 tests](https://github.com/alvinhhh/spoke/actions/runs/52679864252/job/163031073773) passed in the simulator. The [background save test](../native/apple/MobileTests/InboxFlowTests.swift) adds a Cc address while importing a file. After a restart, Reply asks for recipient review before opening the draft. The test checks the attachment, recipients and final text.
- **Android** — 1,260 release unit tests and lint passed locally. The [Android 15 emulator](https://github.com/alvinhhh/spoke/actions/runs/52679864212/job/163031073152) passed 17 distinct tests, including recovery after process termination. On Android 16, the earlier 18659301 APK kept POP3 and SMTP settings after going back, cleared both passwords and reset the server fields for a different email address.
- **Windows** — The [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52679864252/job/163031073827) passed 421 contract tests and two runs of 469 native tests. The desktop walkthrough checked server edits after going back, bulk selection, Reply, Done and Undo. Windows also passed MSIX registration, per-user installation, patch upgrade, repair, downgrade protection and removal.

The [Windows contact tests](../native/windows/Smoke/ContactTests.cs) cover two contact refreshes during a click on **New message**, with both immediate and delayed cancellation. The composer waits for the current address. Switching tabs cancels the click without an error.

On [Windows](../native/windows/Smoke/SendUndoTests.cs), closing waits for pending Outbox changes. If the user chooses **Keep open**, the window reports a withdrawal even while the editor is still opening. If a file import fails during shutdown, the editor stays open with the error. On [Android](../native/android/app/src/test/java/org/spoke/mail/SendUndoTest.kt), a replacement window refreshes Drafts and Outbox after the original window closes during a send, a time change, a cancellation or a retry. The [startup test](../native/android/app/src/test/java/org/spoke/mail/ScreenTest.kt) opens a thread when background scheduling fails. A separate test checks that Undo still works after the queue accepts a message.

A Windows token refresh used to overwrite a newer sign-in. The regression test failed before the fix. It covers sign-in during refresh, overlapping refreshes, cancellation and removal using synthetic credentials.

[Build instructions](build.md) · [Mobile sign-in](mobile-authorization.md) · [Android tests](../native/android/README.md#checks) · [Windows installation](windows-installation.md) · [CI](../.github/workflows/ci.yml)

## Mail and recovery

On Mac, selecting Maya’s Work quote and then her Personal invitation changed the sender address and recent conversations together. On iPhone and Android, opening **Press proof timing** and going back restored the USD 650 Work quote. Android showed **Birthday cake** and **Movie on the lawn** only under Personal. **Compose from Personal** used the Personal address and signature. [Screenshots](gallery.md#inbox)

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The Mac save panel exported the 23-byte quote unchanged. The iPhone simulator and Android emulator showed the same file size and receiving account.

On Linux, [1,702 Rust tests](https://github.com/alvinhhh/spoke/actions/runs/52661895579/job/162972028457), formatting and Clippy passed. Two of the four excluded tests ran separately against [GreenMail](build.md#test-mail-delivery) over TLS. The others cover live sign-in discovery and a subprocess used by the pairing test. All 74 packaging checks and 11 benchmark report tests passed.

A [Gmail history test](../crates/core/src/online/tests/throttle.rs) interrupts a message download twice across a restart. Spoke keeps the headers visible and imports the next message. It retries the missing body later. The test uses a local provider fixture.

A Mac test process saved a reply with an attachment, archived another thread and scheduled a message in each of four synthetic accounts (Gmail, Outlook, IMAP and POP3). After a forced exit, the release engine recovered all four replies, attachments and scheduled messages. Undo restored the archived mail. Changing each send time invalidated its old cancellation ticket. Canceling with the replacement ticket restored the draft. Both the upgrade from an earlier build and a restart on the same build passed with networking blocked.

The [Windows recovery test](../native/windows/Smoke/CrashRecoveryTests.cs) terminates a child process with its mail store open. It checks that the first account keeps its draft and sender alias and the second has one scheduled message. Cancelling that message must restore its attachment, Cc and Bcc. The [Android test](../native/android/app/src/androidTest/java/org/spoke/mail/RecoveryProcessTest.kt) also retries the original request and checks for duplicates. Both tests interrupt a process after the writes complete. They do not simulate power loss.

The [Mac quit test](../native/apple/MailTests/SendUndoNavigationTests.swift) cancels two queued messages in reverse order and reopens the store. Both drafts must be intact and the Outbox empty. [Windows](../native/windows/Smoke/SendUndoTests.cs) waits for a pending cancellation or time change before it checks for imminent sends. On [Android](../native/android/app/src/test/java/org/spoke/mail/SendUndoTest.kt), closing the window during Undo leaves the cancellation running in the app process.

[Delivery tests](../crates/core/src/online/delivery/tests/claims.rs) cover quitting before and during a send. The [SMTP tests](../crates/sync/src/standard/tls/upgrade_tests.rs) interrupt delivery after the last byte. A complete acceptance reply must survive cancellation. A missing reply must leave the message unconfirmed.

On restart, Spoke checks each mailbox for scheduled sends before importing older mail. [Delivery](../crates/core/src/online.rs) can run between import pages. A rejected SMTP password stops outgoing retries until sign-in is fixed. Messages awaiting confirmation after a lost connection stay out of automatic retries. Sending requires the app to run and reach the provider. Mobile operating systems can postpone background work.

[Scheduled replies](../crates/store/src/outbox/filing/tests.rs) stay in the inbox until the server accepts the send. Only the original messages move to Done. A new reply stays in the inbox. [Changing the delivery time](../crates/store/src/outbox/tests/reschedule.rs) keeps the recipients, message ID, attachments and follow-up. Attempts to cancel or deliver with the old ticket fail. Canceling a scheduled reply and sending it normally leaves no second delivery at the original time.

[IMAP and POP3 sign-in tests](../crates/core/src/online/standard/tests/reauth.rs) cover interrupted registration, rejected credentials and a replacement password that could not be saved. If an incoming login fails, the send timer for that account stays paused across restarts until the new credentials are saved. Other accounts keep sending. Removing the account invalidates its confirmation. GreenMail also checks a failed sign-in followed by a successful one for both protocols.

The [two-account test](../crates/core/src/online/standard/tests/greenmail/shared.rs) delivers the same message to an IMAP account and a POP3 account in one client. It queues Reply All from both, restarts Spoke and rejects one login. GreenMail checks that each reply arrives once from the correct address, including the one held until reconnect.

The [delivery test](../crates/core/src/online/standard/tests/greenmail.rs) sends via SMTP, cancels and requeues a reply, changes its delivery time and restarts the client. In a separate send, the client exits after SMTP accepts the message and before Spoke saves the result. The same ticket stays uncertain across two restarts. GreenMail counts exactly one delivered copy after both background and foreground sync. Five local mailboxes check To, Cc and Bcc delivery. Reply All excludes the blind copy, and no delivered message contains a Bcc header. On a new IMAP account, Done creates Archive and moves the message. Reopening the mailbox from an empty cache finds it there. A reply brings the conversation back unread and cancels its follow-up. The POP3 check covers local Done and forwarding an attachment byte for byte.

- Connecting to [local test mail servers](../crates/sync/src/standard/tls/upgrade_tests.rs) with IMAP STARTTLS, POP3 STLS and SMTP STARTTLS. A refused upgrade, a certificate from an unknown issuer, a wrong server name or cancellation before authentication prevents the client from sending a password.
- Searching for a low-priority renewal during backfill, then finding it in the encrypted cache after restart. Prefix searches include matches in older messages of recent threads. The [search checks](../crates/store/tests/cache.rs) compare a short page with a full search, including ties and a page boundary that falls outside the fast path.
- [Rolling back](../crates/store/src/mail.rs) the page and its cursor if writing the coverage flag fails, then replaying the page after reopening the encrypted store. An IMAP listing can finish while other folders still have missing mail.
- [Restarting during IMAP folder renumbering](../crates/core/src/online/standard/tests/imap.rs) with messages arriving in reverse order. Incomplete listings preserve old mail until the replacement arrives. Matching a Message-ID alone cannot merge a copy. [IMAP protocol tests](../crates/sync/src/standard/imap/tests/syncing.rs) also change keywords without changing any standard flags.
- [Rechecking a provider draft](../crates/core/src/online/delivery/tests.rs) after a lost upload response, restart or revision change. A missing or externally changed draft holds the send. Discarding a reply leaves a revised copy on the provider if it now answers another message.
- [Gmail sending addresses](../crates/core/src/online/delivery/tests/senders.rs) with a synthetic provider. Tests exercise verification status, selection, provider drafts, reply headers, delivery after revocation, recovery and late confirmation. Live provider verification remains open.
- Separating work and personal reply identities, rejecting a stale proposal, and linking the corrected USD 650 quote to its source.
- Preserving offline edits and saved drafts through process termination. A [Swift worker](../native/apple/Smoke/Recovery.swift) received `SIGKILL` after saving, and again after scheduling. Reopening the encrypted store returned the corrected reply and archive, then exactly one scheduled item. The Rust send tests separately check that a timed-out send remains uncertain until reconciled.
- Resuming an exact saved reply after a move and rejecting a replacement message, even one with the same identifier. Keeping changed recipients, older versions, pending sends and conflicting drafts available for review. When the parent of a legacy reply is uncertain, its stored conversation is available separately, without blind copies or file contents.
- [Protecting newer edits](../crates/core/tests/reply_continuity.rs) when another editor saves, deletes or queues a draft. A recovered copy keeps text and attachments without scheduling a send. [Undo tests](../crates/core/tests/send_ticket.rs) cover two sends of the same revision in the same second and confirmation of submission across restart.
- Cancelling a reminder after a reply on a different device, including a reply on a later change page. A receive-only refresh leaves queued mail, pending provider changes and drafts alone.
- Refusing injected instructions, preserving the original draft after cancellation, and keeping mail available when optional model routes are unavailable.
- [Incoming images](../crates/core/src/reader_images/tests.rs) cover offline attachments, a one-time load, new image hosts, revocation during a request and moves into Junk or Trash. The [Mac reader tests](../native/apple/MailTests/ReaderActionFlowTests.swift) distinguish opening a message from prefetching it.
- [Cloud writing](endpoints.md#use-a-cloud-provider) was checked offline with synthetic Outlook, IMAP and POP3 accounts. The tests covered six provider presets, two compatible APIs, missing approvals, stale settings, mailbox changes and reopening the store. No real mail or live provider calls were used.
- [ChatGPT plan tests](../crates/core/tests/chatgpt/mail.rs) used a local sign-in and model fixture for Outlook, IMAP and POP3. They covered the exact request text, one-use approvals, edited drafts, overlapping requests, pausing or signing out mid-response and Gmail exclusion in v1.0.2. Live ChatGPT sign-in and inference remain unverified.
- The Gmail source changes use synthetic mail. [Direct API checks](../crates/core/src/endpoint/tests.rs) restrict cloud destinations and require a fresh training confirmation. [Plan checks](../crates/core/tests/chatgpt/mail.rs) cover missing approval, preview reuse and the separation of real mail from sample commands. [Desktop connector tests](../crates/core/tests/handoff.rs) exercise per-reply consent with a local session. These tests do not establish any outside account’s privacy settings or Google approval.
- [Local model requests](endpoints.md#use-a-local-model) used synthetic Gmail, Microsoft, IMAP and POP3 accounts with a test server on the same Mac. The checks covered consent, cancellation, restart, keeping attachments out of requests and rejecting a suggestion after another editor changed the reply. No request sent mail.

The local server checks do not cover delivery to an external provider or synchronization between devices.

## Performance

### Engine and binding

The [release harness](benchmark.md) ran three rounds on 50,000 messages split evenly between two accounts. Each operation ran 100 times per round. The table shows the slowest p95 in each group in milliseconds. The binding includes encoding, the C call and decoding. Timings end before the app draws the result.

| Load | Layer | Cached thread | Action feedback | First search page |
|---|---|---:|---:|---:|
| Idle | Rust | 3.48 | 5.88 | 26.1 |
| Idle | Binding | 5.23 | 5.47 | 25.4 |
| Backfill | Rust | 3.57 | 6.43 | 26.2 |
| Backfill | Binding | 4.93 | 7.17 | 25.8 |

On 29 December, Rust sources `e91cc8662ea7a2b0` ran on an M2 MacBook Air with 24 GB of memory and macOS 27.0. Each layer ran in a separate process. The binding runs committed 1,103 pages during backfill. Peak memory use in the binding tests was 24.8 MiB when idle and 28.5 MiB during backfill.

An earlier attempt stopped before measurement due to high system load and thermal pressure.

Across ten launches with the store files evicted from the file cache, process start to first page took a median of 25.8 ms and a maximum of 33.0 ms. With those files cached, the median was 13.4 ms and the maximum was 15.2 ms. The program itself stayed cached in both runs.

### macOS

The [50,000-message workload](benchmark.md) ran on an M2 MacBook Air with 24 GB on macOS 27.0. The 1280 × 805 window ran at 2×. Build `df491b19`, fixture `86d438dd`. Each operation reports the slowest group p95 in milliseconds, measured to the estimated display target. App entry includes the mailbox copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 74.9 | 57.2 | 57.6 | 102.7 | 122.9 | 477.7 | 186.5 MiB |
| Sync, 1,151 pages | 203.7 | 94.4 | 91.0 | 398.6 | 300.4 | 508.1 | 203.4 MiB |

Both runs reported elevated thermal state. The sync run missed both open and search targets. In its slowest cached-open group, p95 was 4.1 ms in Rust, 5.7 ms in the binding, 152.4 ms from the reply to drawing and 38.0 ms from drawing to the estimated display time. The percentiles are independent. In an earlier run of [a16194c](https://github.com/alvinhhh/spoke/commit/a16194ccde7504ba5eb3407a4a9ce8a12d5822a1) with a different build and fixture fingerprint, sync opens were 87.6 ms and local search 129.2 ms. Recheck the more recent workload under controlled host load.

The hosted Mac runs used a 1024 × 674 window. Times are p95 in milliseconds during sync, including the estimated wait for the next frame on a virtual display.

| Build | Four-message thread | 120-message thread | Done | Undo |
|---|---:|---:|---:|---:|
| [9e96911f](https://github.com/alvinhhh/spoke/actions/runs/52679864267/job/163031073457) | 130.7 | 156.7 | 92.9 | 76.0 |
| [218d453d](https://github.com/alvinhhh/spoke/actions/runs/52658477017/job/162960596812) | 163.2 | 181.6 | 117.1 | 92.6 |
| [3bb61ed3](https://github.com/alvinhhh/spoke/actions/runs/52647815291/job/162925392308) | 172.4 | 182.2 | 109.9 | 93.1 |
| [f4913890](https://github.com/alvinhhh/spoke/actions/runs/52638352827/job/162893601955) | 187.1 | 181.9 | 149.9 | 102.9 |
| [a45f4060](https://github.com/alvinhhh/spoke/actions/runs/52584953652/job/162711302148) | 223.1 | 257.9 | 174.1 | 116.2 |
| [2c22af19](https://github.com/alvinhhh/spoke/actions/runs/52573503289/job/162671480741) | 162.5 | 169.5 | 118.1 | 87.4 |
| [7a66157e](https://github.com/alvinhhh/spoke/actions/runs/52566547827/job/162647246112) | 173.5 | 172.4 | 110.6 | 92.3 |

On 9e96911f, all five thread sizes exceeded 100 ms at idle and during sync. Done took 100.1 ms at idle. Undo stayed below 100 ms in both runs. The slowest submitted search took 132.3 ms at idle and 133.1 ms during sync. Peak memory use was 156.7 and 168.7 MiB. The sync run committed 1,238 pages.

On 218d453d, all five thread sizes and first-page Done exceeded 100 ms. With 200 rows loaded, Done took 72.1 ms during sync. The slowest submitted search took 137.0 ms at idle and 143.4 ms during sync. The virtual M1 had three cores and 7 GiB of memory. App entry took 1,349 and 772 ms, with peak RSS of 156.3 and 170.4 MiB. The sync run committed 1,287 pages.

On a45f4060, all five thread sizes exceeded 100 ms during sync. The slowest search p95 was 200.2 ms. At idle, the slowest cached open took 202.9 ms and the slowest search took 178.5 ms. For the four-message thread during sync, p95 was 0.9 ms in Rust, 0.5 ms in the binding, 162.2 ms from the reply to drawing and 99.9 ms from drawing to the estimated display time. Each stage has its own percentile. Differences between hosted runs can reflect machine load.

<details>
<summary>Earlier Mac runs</summary>

| Build | Four-message thread | 120-message thread | Done | Undo |
|---|---:|---:|---:|---:|
| [91c9804f](https://github.com/alvinhhh/spoke/actions/runs/52549869574/job/162589096837) | 194.5 | 195.5 | 137.2 | 100.4 |
| [309cd74e](https://github.com/alvinhhh/spoke/actions/runs/52498957687/job/162415644789) | 185.3 | 169.4 | 124.3 | 99.4 |
| [b1932727](https://github.com/alvinhhh/spoke/actions/runs/52492941524/job/162395398481) | 171.6 | 189.6 | 147.2 | 103.7 |
| [f394d877](https://github.com/alvinhhh/spoke/actions/runs/52477585426/job/162344008313) | 308.1 | 407.8 | 257.3 | 108.0 |
| [d2914910](https://github.com/alvinhhh/spoke/actions/runs/52471281542/job/162323289919) | 157.1 | 155.1 | 119.4 | 105.9 |
| [2167d69f](https://github.com/alvinhhh/spoke/actions/runs/52445452652/job/162238475637) | 168.9 | 186.7 | 117.7 | 117.8 |
| [b8cdef03](https://github.com/alvinhhh/spoke/actions/runs/52435382704/job/162205040357) | 235.2 | 192.2 | 149.6 | 94.4 |
| [59e928c4](https://github.com/alvinhhh/spoke/actions/runs/52430013117/job/162186834791) | 254.7 | 270.7 | 181.7 | 109.1 |
| [a7092f1e](https://github.com/alvinhhh/spoke/actions/runs/52415840949/job/162139059627) | 230.7 | 214.1 | 149.8 | 94.5 |
| [861a9d39](https://github.com/alvinhhh/spoke/actions/runs/52412467470/job/162127639185) | 176.6 | 228.0 | 141.9 | 88.4 |
| [fa092875](https://github.com/alvinhhh/spoke/actions/runs/52391018847/job/162055285801) | 248.0 | 265.0 | 176.0 | 93.1 |
| [909a5cee](https://github.com/alvinhhh/spoke/actions/runs/52384853633/job/162034363928) | 225.0 | 274.3 | 177.7 | 105.3 |
| [cde49074](https://github.com/alvinhhh/spoke/actions/runs/52375990268/job/162004027474) | 280.7 | 273.6 | 169.8 | 93.5 |
| [c08b3804](https://github.com/alvinhhh/spoke/actions/runs/52357295583) | 181.7 | 206.0 | 141.5 | 83.5 |
| [dbe54c32](https://github.com/alvinhhh/spoke/actions/runs/52348985020/job/161911400776) | 225.2 | 243.7 | 183.3 | 86.1 |
| [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988658/job/161883978835) | 183.0 | 195.3 | 123.5 | 78.0 |
| [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330440997/job/161847836900) | 217.8 | 192.3 | — | — |
| [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114253/job/161802123634) | 170.2 | 177.4 | — | — |
| [e2a1a501](https://github.com/alvinhhh/spoke/actions/runs/52310855147) | 261.0 | 238.5 | 136.1 | 86.6 |

On 3bb61ed3, Done took 109.9 ms on the first page and 77.7 ms with 200 rows loaded. Undo took 93.1 and 82.4 ms respectively. Both cached opens and first-page Done missed the target during sync.

On f4913890, all five thread sizes exceeded 100 ms. During sync, Done took 149.9 ms on the first page and 75.9 ms after loading more rows. The slowest search took 180.1 ms. App entry took 1,462 ms at idle and 1,150 ms during sync. Peak RSS was 156 and 168 MiB respectively.

On 91c9804f, all five thread sizes missed the 100 ms target during sync. The slowest group took 205.2 ms at p95. Search stayed within 250 ms, with a maximum group p95 of 163.0 ms for submitted searches and 107.6 ms for typed updates. The virtual Mac reported high or missing host load. The display estimate includes the wait for a frame after drawing.

On 309cd74e, the p95 across all cached opens was 175.0 ms during sync. For the open at that percentile, the first draw took 76.2 ms and the estimated display target came 98.8 ms later. Local search took 142.6 ms at p95. With 200 rows loaded, Done took 79.9 ms and Undo took 82.8 ms. The table shows first-page results for Done and Undo. Across both page sizes, Done took 117.5 ms and Undo took 89.9 ms. The runner flagged high or missing load averages.

On b1932727, cached opens across all thread sizes took 193.5 ms at p95 during sync. In that sample, the first draw took 90.2 ms and the estimated display target came 103.3 ms later. Local search took 147.0 ms at p95. Search met the 250 ms target. Opens, Done and Undo missed 100 ms.

On f394d877, cached opens across all thread sizes took 377.8 ms at p95. In that sample, 316.3 ms elapsed between the reply and the first draw. Local search took 239.3 ms at p95 during sync. The runs used separate hosted machines. They do not isolate the effect of the reader changes.

On d2914910 the Mac missed the 100 ms target for cached opens, Done and Undo during sync. Across cached opens, p95 was 27.7 ms for dispatch, 5.0 ms in Rust, 3.7 ms in the binding, 56.4 ms from response to first draw and 92.3 ms from draw to estimated display. These percentiles come from different samples. Local search took 145.9 ms at p95 during sync and 132.9 ms at idle.

</details>

### iPhone simulator

The iPhone simulator used an iPhone 17 Pro on iOS 26.3.1, 402 × 874 points at 3× on the M2. The 50,000-message fixture ran offline. Each launch reported 1,041 results, including warm-ups. Each time below is the slowest measured group p95 in ms, excluding warm-ups. App entry was measured once per launch, including the test store copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 94.9 | 58.7 | 56.7 | 119.6 | 73.8 | 1,154.1 | 335.9 MiB |
| Sync, 1,728 pages | 96.8 | 80.0 | 56.5 | 118.6 | 74.9 | 1,093.8 | 365.1 MiB |

Build `8d8adffb`, fixture `842f6e55`, two preview lines. The reader opens immediately and Back retains its interactive gesture. The slowest open was the 120-message group. With sync its p95 was 2.1 ms in Rust, 3.6 ms in the binding and 43.7 ms between the reply and drawing. The simulator delivered 885 of 2,082 callbacks at or after the predicted target, so the [presentation estimate](benchmark.md#apple-receipt-fields) uses the later timestamp. All groups met the targets on this simulator. Check input, display, memory and background suspension on a physical iPhone.

The iPhone 16e simulator runs used iOS 26.3.1, 390 × 844 points at 3×, on the same M2. All four builds used fixture `29de3825`. The slowest thread group on `d7e4a5d4` still exceeded 100 ms both at idle and during sync. Done, Undo and search met their targets in both runs.

| Build and workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| `7f654e07` idle | 140.6 | 109.3 | 89.7 | 207.3 | 158.1 | 2,912 | 320.6 MiB |
| `7f654e07` sync, 1,766 pages | 190.1 | 101.8 | 85.5 | 193.5 | 158.0 | 1,950 | 333.7 MiB |
| `8265245e` idle | 146.1 | 113.1 | 88.5 | 234.9 | 174.7 | 2,381 | 316.5 MiB |
| `8265245e` sync, 1,791 pages | 168.7 | 101.4 | 80.8 | 226.1 | 157.1 | 2,213 | 331.5 MiB |
| `193285d5` idle | 99.1 | 78.1 | 66.0 | 165.3 | 107.7 | 1,857 | 322.5 MiB |
| `193285d5` sync, 1,774 pages | 117.2 | 89.8 | 61.1 | 151.9 | 108.1 | 1,625 | 354.7 MiB |
| `d7e4a5d4` idle | 100.3 | 66.4 | 64.0 | 128.5 | 108.0 | 1,270 | 324.8 MiB |
| `d7e4a5d4` sync, 1,765 pages | 105.7 | 75.3 | 61.0 | 159.9 | 107.8 | 1,741 | 355.3 MiB |

### Android emulator

The [Android release run](android-benchmark.md) on 26 December used Android 16, API 36, arm64, 411 × 914 dp at 60 Hz on the M2 host. The APK had SHA-256 prefix `fe5071e754f995f3` and the speed-profile compilation filter. Two accounts started with 25,000 messages each. Backfill committed 3,105 pages of 12 messages. Seed 21987670329734 produced 1,011 measured attempts. All passed their content and timing checks. The receipt flags the emulator and an active accessibility service. Physical-device qualification remains open.

The first activity launch showed the inbox in 392.1 ms after test setup. This excludes starting the instrumentation process, loading the library (4.6 ms), creating the test key (7.0 ms) and opening the database (37.7 ms). Process peak RSS reached 273.4 MiB. Times below are input to visible result, p95 in milliseconds. Each workload measured 200 opens to the latest expanded message body and 100 each of Archive, Undo and search.

| Workload | Cached thread | Archive | Undo | Local search |
|---|---:|---:|---:|---:|
| Idle | 44.7 | 53.5 | 43.7 | 128.9 |
| Backfill | 53.5 | 55.4 | 44.0 | 130.8 |

All eight groups met the targets on this emulator. During backfill, p95 search took 93.9 ms before the call, 14.2 ms in Rust including lock wait, 0.6 ms in the binding, 26.3 ms in UI preparation and 3.2 ms in rendering. The corresponding values for opening cached mail were 2.0, 3.1, 2.2, 46.5 and 10.2 ms. Reading the screen adds time to visible results. Component percentiles do not sum to an end-to-end percentile. The workload used no network.

### Windows

The [Windows benchmark](windows-benchmark.md#windows-desktop-runs) used 50,000 messages. Each range brackets p95 between screen captures during sync. Action and search times are the highest p95 upper bounds across the tested cases, in milliseconds.

| Build | Four-message thread | Done | Undo | Submitted search | Typed search |
|---|---:|---:|---:|---:|---:|
| [9e96911f](https://github.com/alvinhhh/spoke/actions/runs/52679864192/job/163033965921) | 42.9–102.9 | 98.9 | 97.3 | 134.4 | 185.2 |
| [218d453d](https://github.com/alvinhhh/spoke/actions/runs/52658476892/job/162960597169) | 29.9–92.5 | 96.6 | 87.2 | 167.3 | 203.9 |
| [3bb61ed3](https://github.com/alvinhhh/spoke/actions/runs/52647815472/job/162925393032) | 33.2–90.9 | 91.7 | 85.7 | 123.0 | 170.5 |
| [f4913890](https://github.com/alvinhhh/spoke/actions/runs/52638352697/job/162893601682) | 28.4–94.5 | 92.8 | 84.2 | 143.9 | 188.2 |
| [0d059e72](https://github.com/alvinhhh/spoke/actions/runs/52627791968/job/162858257863) | 26.5–96.3 | 95.1 | 92.1 | 134.9 | 168.7 |
| [4c5702fb](https://github.com/alvinhhh/spoke/actions/runs/52618107066/job/162825323360) | 30.2–82.9 | 91.5 | 87.7 | 137.3 | 162.9 |
| [fb50e278](https://github.com/alvinhhh/spoke/actions/runs/52606785464/job/162786438435) | 26.7–92.9 | 92.2 | 89.1 | 158.0 | 166.0 |
| [f81c9eaa](https://github.com/alvinhhh/spoke/actions/runs/52599451731/job/162763886941) | 30.6–78.7 | 94.5 | 82.9 | 144.3 | 162.1 |
| [0e5bc19d](https://github.com/alvinhhh/spoke/actions/runs/52593876615/job/162742083191) | 64.9–115.7 | 93.0 | 87.3 | 156.1 | 177.5 |
| [a45f4060](https://github.com/alvinhhh/spoke/actions/runs/52584953590/job/162713632476) | 24.9–94.9 | 94.8 | 81.9 | 119.8 | 155.1 |
| [5f9a5a41](https://github.com/alvinhhh/spoke/actions/runs/52578702378/job/162693907675) | 26.2–120.6 | 108.6 | 97.1 | 178.9 | 161.1 |
| [2c22af19](https://github.com/alvinhhh/spoke/actions/runs/52573503150/job/162672793938) | 49.5–98.2 | 94.0 | 85.6 | 126.6 | 164.4 |
| [7a66157e](https://github.com/alvinhhh/spoke/actions/runs/52566547825/job/162651138857) | 28.7–94.9 | 95.1 | 82.8 | 128.4 | 167.6 |

On 9e96911f, three cached-open ranges crossed 100 ms during sync. In addition to the four-message thread, the 40-message thread measured 76.7–123.9 ms and the 120-message thread 76.2–122.3 ms. At idle, the two longest threads and Done with 200 loaded rows also crossed 100 ms. The captures cannot establish whether those cases met the target. All 480 Undo attempts restored the original conversation.

On 218d453d, two groups straddled 100 ms during sync. The 12-message thread measured 42.1–111.8 ms and the 120-message thread 69.9–116.7 ms. All five groups met the target at idle. Done, Undo and search met their targets in both runs.

On 3bb61ed3 all five thread sizes met the target during sync. The highest p95 upper bound was 97.7 ms for a single message.

On f4913890, the 12-message thread during sync was the only inconclusive result (24.2–102.5 ms). At idle the highest upper bound across all thread sizes was 96.3 ms.

On 0d059e72, Done, Undo and search met their targets at idle and during sync. Three measurements were too close to call at the capture rate. The 120-message thread took 60.1–103.5 ms at idle and 33.2–117.6 ms during sync. The 12-message thread took 45.5–102.4 ms at idle.

On 4c5702fb, the 120-message thread spanned 33.0–107.8 ms during sync. At idle, the single-message and 120-message threads also crossed the 100 ms cutoff. Those results are inconclusive. Done, Undo and search met their targets at idle and during sync. Undo restored all 480 conversations. Confirmation of the stored change took up to 343.7 ms at p95.

On fb50e278, three p95 intervals crossed 100 ms. The 120-message thread took 38.6–101.3 ms at idle and 34.2–103.4 ms during sync. The 12-message thread took 68.0–125.5 ms during sync. Done, Undo and search met their targets in both runs.

Splitting those 24 opens of the 12-message thread by mailbox showed a miss on Personal (100.3–164.0 ms) and an inconclusive result on Work (68.0–113.6 ms). Each mailbox had 12 observations, so its p95 is the slowest open. The engine took under 1 ms at p95 in both.

On f81c9eaa the 120-message thread took 34.9–116.6 ms during sync and the four-message thread took 45.5–106.7 ms at idle. For the longer thread, rendering through frame submission took 24.0 ms at p95. The time from submission to the first matching screen capture was 85.1 ms at p95. These percentiles describe different stages and cannot be added. The Windows runner uses a virtual display.

<details>
<summary>Earlier Windows runs</summary>

| Build | Four-message thread | Done | Undo | Submitted search | Typed search |
|---|---:|---:|---:|---:|---:|
| [1e3be4c7](https://github.com/alvinhhh/spoke/actions/runs/52544704514/job/162576195281) | 25.4–94.0 | 86.2 | 82.6 | 126.4 | 159.9 |
| [f394d877](https://github.com/alvinhhh/spoke/actions/runs/52477585419/job/162344008351) | 27.3–108.3 | 94.8 | 82.8 | 168.3 | 153.9 |
| [d2914910](https://github.com/alvinhhh/spoke/actions/runs/52471281524/job/162323289830) | 57.0–113.4 | 101.1 | 81.5 | 155.6 | 173.8 |
| [2167d69f](https://github.com/alvinhhh/spoke/actions/runs/52445452564/job/162238475690) | 24.7–89.8 | 87.2 | 77.7 | 122.9 | 145.5 |
| [59e928c4](https://github.com/alvinhhh/spoke/actions/runs/52430013109/job/162186834981) | 29.1–84.7 | 92.7 | 88.1 | 133.1 | 165.7 |
| [cde49074](https://github.com/alvinhhh/spoke/actions/runs/52375990441/job/162004026773) | 62.5–92.9 | 92.7 | 82.3 | 122.0 | 154.4 |
| [c08b3804](https://github.com/alvinhhh/spoke/actions/runs/52357295664/job/161939964274) | 37.9–96.7 | 101.0 | 99.2 | 145.2 | 169.7 |
| [dbe54c32](https://github.com/alvinhhh/spoke/actions/runs/52348985002/job/161911400996) | 24.5–91.6 | 96.1 | 99.9 | 223.9 | 170.6 |
| [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988698/job/161883978239) | 33.2–91.9 | 97.3 | 95.8 | 124.3 | — |
| [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330441058/job/161847836077) | 58.2–101.6 | 93.2 | 83.4 | 135.7 | 171.6 |
| [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114472/job/161802465536) | 70.7–111.6 | 104.5 | 92.9 | 169.6 | 170.7 |

On 1e3be4c7, all five cached thread sizes, Done, Undo and search met their targets both at idle and during sync. The highest p95 upper bound for a cached open was 98.1 ms at idle and 94.0 ms during sync. Undo restored all 120 rows in each run. During sync, the row returned within 1.5 ms at p95 and confirmation took 370.4 ms. With 200 rows loaded, confirmation took 467.5 ms.

On f394d877, the four-message and 120-message thread measurements straddled the 100 ms target during sync. The other three thread sizes, Done, Undo and both types of search met their targets.

On d2914910 the upper bound for the slowest thread was 98.3 ms at idle and 140.5 ms during sync. The sync results for four of the five thread sizes and Done straddled the 100 ms target. Undo and both types of search met their targets.

On 2167d69f, the slowest thread p95 upper bound was 85.8 ms at idle and 97.0 ms during sync. The 120-message conversation took 27.1–86.3 ms during sync. Both workloads met the visible response targets on this VM. Undo restored the row within 1.5 ms at p95. Confirming the write and refresh took up to 350.9 ms at p95.

</details>

An [earlier Windows run](https://github.com/alvinhhh/spoke/actions/runs/52262894420/job/161620865991) logged SQLCipher `VirtualLock` failures (1453). Neither the [Windows suite](https://github.com/alvinhhh/spoke/actions/runs/52445452716/job/162238475722) nor the [50,000-message run](https://github.com/alvinhhh/spoke/actions/runs/52445452564/job/162238475690) on 2167d69f logged this warning. Memory locking still needs a direct check on a Windows PC. The cache encryption tests cover files on disk.

## Release gates

Check each platform separately. Record the source revision and checksum of each package. Use manual release for App Review. Verify the installed app, sign-in, inbox sync, reply, Undo, offline recovery and upgrade on each target. Repeat affected checks when a binary changes. A hosted test with development registrations cannot verify the provider callbacks in a signed download.

- Google has verified the app branding. Gmail data access is under review. Check [provider registrations](registration.md) and test both providers with approved accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. External delivery tests require approval and designated recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
