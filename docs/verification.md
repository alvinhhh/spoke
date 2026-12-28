# Verification matrix

28 December 2026. The tests used fictional mail on an Apple M2 Mac with 24 GB of memory and on GitHub Actions. Earlier simulator and emulator runs are listed separately from the latest host tests.

| Platform | Implemented | Built | Tested on device or host | Still required |
|---|---|---|---|---|
| macOS arm64 | SwiftUI, keyboard navigation, inline replies, split view and follow-ups | Release app with Google and Microsoft sign-in configured | 944 Mac tests passed. The reader returns to the correct body after alternating between accounts. Search tests cover Tab and Return in the From field, including input methods that compose characters before committing them. The tests click Send & Done and Undo send, check the sender after switching accounts and use Escape to cancel repeated edits to the From filter. The inbox test moves 24 conversations to Done, restores them, snoozes them and clears search filters without changing the account or quoted terms. Selecting text in a plain message survives a refresh and clears when you switch conversations. First account setup stays in the main window and moves focus to the email, server or password field. Return, the command palette and the reader button open the same reply editor. Done and Undo update the unread count without waiting for sync. Shortcut tests submit ordinary and scheduled replies, undo each and check the sender, text, send time and Outbox. They open scheduled replies from the reader and from the Undo notice, check both addresses and move the send time by an hour. Changing the tracking service clears the image tracking selection for that mailbox. Tests also cover reply identity, draft recovery and queued sends after switching mailboxes or waking the Mac. Pairing tests covered existing devices and recovery after a storage error. Microsoft callback and renewal tests used a local test service. | Live grants, supported local models, notification delivery, VoiceOver, distribution signing and notarization |
| iOS arm64 | SwiftUI, keyboard shortcuts, gestures, attachments, native authorization, refresh and alerts | Release simulator app and unsigned device app | The [hosted iPhone suite](https://github.com/alvinhhh/spoke/actions/runs/52340988694/job/161883979488) passed on 248fa6e9. An earlier run on the iPhone 17 Pro simulator with iOS 26.3.1 passed 47 tests. [Inbox flows](../native/apple/MobileTests/InboxFlowTests.swift) cover late search results, reply identity, background saves and swipe actions. A separate test handled a synthetic browser callback. | Physical device tests, provider grants, locked launch, scheduling, Dynamic Type, VoiceOver and latency |
| Android arm64 | Compose, JNI, Keystore, gestures, offline drafts, WorkManager, alerts and optional CPU inference | Debug APK, release APK and AAB | 1,032 host tests passed. They cover incomplete sync, snoozed mail and filters in quoted searches. The reader checks the current conversation before changing a scheduled reply. Canceling removes the reply from Outbox even if refresh fails. Tests also cover Cc and Bcc shortcuts, setup in short windows and at large text sizes, overlapping Done actions, Undo, draft recovery and switching between unread and all messages on a phone and tablet. Lint and native library checks passed. The debug signing certificate matched the Google registration. On an Android 16 emulator, the standard build passed 13 tests. The build with the on-device writer passed the same 13 plus four isolation tests. Both runs covered rescheduling a reply, restarting, rejecting the old Undo action and recovering the sender, recipients and text. Tests that require a model download or a local model were skipped. | Physical device tests, provider grants, process death under load, background restrictions, TalkBack and latency |
| Windows x64 | C# binding, WinUI 3, DPAPI adapter, command palette, reply review, alerts and MSIX packaging tools | MSVC engine and WinUI ZIP built on Windows Server 2025. The current x64 development ZIP was cross-built on macOS with Google and Microsoft sign-in configured | On macOS, 341 contract checks and 385 checks with the native library passed. They cover replies queued from a different address, canceled sends, stale tickets and invalid local times during clock changes. The [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52340988694/job/161883979622) on 248fa6e9 passed the desktop walkthrough, MSIX extraction and test registration. The desktop test searched for a match in an earlier message, opened a work reply, used Ctrl+Shift+O to review both quotes, then verified that Esc restored reply focus. The test also opened Cc and Bcc from the To row and checked that Cc received focus. Hover revealed actions without changing the selection. The runner undid an archive, reopened an edited Work draft after restart and used Z to restore a completed follow-up. | Saved-account DPAPI, notification behavior, signed MSIX installation, Narrator and latency on a Windows PC |

See the [setup guide](build.md), [mobile browser test](mobile-authorization.md), [Android checks](../native/android/README.md#checks) and [Windows package guide](windows-installation.md). The [CI workflow](../.github/workflows/ci.yml) describes what a clean runner should do. Check each run for its actual result.

## Mail and recovery

On Mac, selecting Maya’s Work quote and then her Personal invitation changed the sender address and recent conversations together. On iPhone and Android, opening **Press proof timing** and going back restored the USD 650 Work quote. Android showed **Birthday cake** and **Movie on the lawn** only under Personal. **Compose from Personal** used the Personal address and signature. [Screenshots](gallery.md#inbox)

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The Mac save panel exported the 23-byte quote unchanged. The iPhone simulator and Android emulator showed the same file size and receiving account.

The Rust workspace passed 1,580 tests, plus formatting and Clippy. Six tests were excluded from that run. Two passed separately against [GreenMail](build.md#test-mail-delivery) over TLS. The other four use Keychain, live discovery or a recovery subprocess.

[Scheduled replies](../crates/store/src/outbox/filing/tests.rs) stay in the inbox until the server accepts the send. Only the original messages move to Done. A new reply stays in the inbox. [Changing the delivery time](../crates/store/src/outbox/tests/reschedule.rs) keeps the recipients, message ID, attachments and follow-up. Attempts to cancel or deliver with the old ticket fail. Canceling a scheduled reply and sending it normally leaves no second delivery at the original time.

The [delivery test](../crates/core/src/online/standard/tests/greenmail.rs) sends via SMTP, cancels and requeues a reply, changes its delivery time and restarts the client. It checks the server for early or duplicate deliveries. It verifies IMAP archive and restore through a fresh cache, local Done on POP3, attachment bytes, reply headers and cancellation of a follow-up when the reply arrives.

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

The local server checks do not cover delivery to an external provider or synchronization between devices.

## Performance

### Engine and binding

The [release harness](benchmark.md) ran three rounds on 50,000 messages split evenly between two accounts. Each operation ran 100 times per round. The table shows the slowest p95 in each group in milliseconds. The binding includes encoding, the C call and decoding. Timings end before the app draws the result.

| Load | Layer | Cached thread | Action feedback | First search page |
|---|---|---:|---:|---:|
| Idle | Rust | 4.80 | 7.09 | 31.1 |
| Idle | Binding | 6.09 | 7.05 | 31.6 |
| Backfill | Rust | 4.19 | 7.06 | 30.9 |
| Backfill | Binding | 5.95 | 9.49 | 30.9 |

On 28 December, Rust sources `d3799c98703362d5` ran on an M2 MacBook Air with 24 GB of memory and macOS 27.0. Each layer ran in a separate process. The binding runs committed 1,198 pages during backfill and reached a peak footprint of 27.5 MiB.

Across ten launches with the store files evicted from the file cache, process start to first page took a median of 23.8 ms and a maximum of 25.3 ms. With those files cached, the median was 12.5 ms and the maximum was 13.6 ms. The program itself stayed cached in both runs.

### macOS

The [50,000-message workload](benchmark.md) ran on an M2 MacBook Air with 24 GB on macOS 27.0. The 1280 × 805 window ran at 2×. Build `df491b19`, fixture `86d438dd`. Each operation reports the slowest group p95 in milliseconds, measured to the estimated display target. App entry includes the mailbox copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 74.9 | 57.2 | 57.6 | 102.7 | 122.9 | 477.7 | 186.5 MiB |
| Sync, 1,151 pages | 203.7 | 94.4 | 91.0 | 398.6 | 300.4 | 508.1 | 203.4 MiB |

Both runs reported elevated thermal state. The sync run missed both open and search targets. In its slowest cached-open group, p95 was 4.1 ms in Rust, 5.7 ms in the binding, 152.4 ms from the reply to drawing and 38.0 ms from drawing to the estimated display time. The percentiles are independent. In an earlier run of [a16194c](https://github.com/alvinhhh/spoke/commit/a16194ccde7504ba5eb3407a4a9ce8a12d5822a1) with a different build and fixture fingerprint, sync opens were 87.6 ms and local search 129.2 ms. Recheck the more recent workload under controlled host load.

A [hosted Mac run](https://github.com/alvinhhh/spoke/actions/runs/52310855147) on `e2a1a501` used a 1024 × 674 window. During sync, opening a four-message thread took 261.0 ms at p95. The 120-message thread took 238.5 ms. For the four-message thread, Rust took 0.7 ms, the binding took 0.5 ms and the interval from receiving the reply to the first draw was 185.7 ms at p95. Done took 136.1 ms, Undo took 86.6 ms and subject search took 139.9 ms. These independent percentiles estimate the next frame on a virtual display.

On [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114253/job/161802123634), the same hosted workload measured 170.2 ms for a four-message thread and 177.4 ms for a 120-message thread during sync. The four-message thread took 0.8 ms in Rust and 0.7 ms in the binding. The interval to first draw and the estimated wait for the next frame each reached 105.5 ms at p95. The run missed the 100 ms display target.

On [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330440997/job/161847836900), the four-message thread reached 217.8 ms at p95 during sync and the 120-message thread reached 192.3 ms. For the shorter thread, dispatch took 107.5 ms, Rust 1.4 ms and the binding 0.4 ms at p95. The p95 interval from the engine response to first draw was 100.2 ms. The estimated wait from draw to display was 120.6 ms at p95. These percentiles measure separate intervals and cannot be added together.

In the [hosted run on 248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988658/job/161883978835), p95 during sync was 183.0 ms for the four-message thread, 195.3 ms for the 120-message thread, 123.5 ms for Done and 78.0 ms for Undo. The slowest search took 217.5 ms. The four-message thread spent 0.9 ms in Rust and 0.5 ms in the binding at p95. The interval from response to first draw reached 130.0 ms. Opening threads and marking them Done still exceeded the 100 ms target.

### iPhone simulator

The iPhone simulator used an iPhone 17 Pro on iOS 26.3.1, 402 × 874 points at 3× on the M2. The 50,000-message fixture ran offline. Each launch reported 1,041 results, including warm-ups. Each time below is the slowest measured group p95 in ms, excluding warm-ups. App entry was measured once per launch, including the test store copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 94.9 | 58.7 | 56.7 | 119.6 | 73.8 | 1,154.1 | 335.9 MiB |
| Sync, 1,728 pages | 96.8 | 80.0 | 56.5 | 118.6 | 74.9 | 1,093.8 | 365.1 MiB |

Build `8d8adffb`, fixture `842f6e55`, two preview lines. The reader opens immediately and Back retains its interactive gesture. The slowest open was the 120-message group. With sync its p95 was 2.1 ms in Rust, 3.6 ms in the binding and 43.7 ms between the reply and drawing. The simulator delivered 885 of 2,082 callbacks at or after the predicted target, so the [presentation estimate](benchmark.md#apple-receipt-fields) uses the later timestamp. All groups met the targets on this simulator. Check input, display, memory and background suspension on a physical iPhone.

### Android emulator

The [Android release run](android-benchmark.md) on 26 December used Android 16, API 36, arm64, 411 × 914 dp at 60 Hz on the M2 host. The APK had SHA-256 prefix `fe5071e754f995f3` and the speed-profile compilation filter. Two accounts started with 25,000 messages each. Backfill committed 3,105 pages of 12 messages. Seed 21987670329734 produced 1,011 measured attempts. All passed their content and timing checks. The receipt flags the emulator and an active accessibility service. Physical-device qualification remains open.

The first activity launch showed the inbox in 392.1 ms after test setup. This excludes starting the instrumentation process, loading the library (4.6 ms), creating the test key (7.0 ms) and opening the database (37.7 ms). Process peak RSS reached 273.4 MiB. Times below are input to visible result, p95 in milliseconds. Each workload measured 200 opens to the latest expanded message body and 100 each of Archive, Undo and search.

| Workload | Cached thread | Archive | Undo | Local search |
|---|---:|---:|---:|---:|
| Idle | 44.7 | 53.5 | 43.7 | 128.9 |
| Backfill | 53.5 | 55.4 | 44.0 | 130.8 |

All eight groups met the targets on this emulator. During backfill, p95 search took 93.9 ms before the call, 14.2 ms in Rust including lock wait, 0.6 ms in the binding, 26.3 ms in UI preparation and 3.2 ms in rendering. The corresponding values for opening cached mail were 2.0, 3.1, 2.2, 46.5 and 10.2 ms. Reading the screen adds time to visible results. Component percentiles do not sum to an end-to-end percentile. The workload used no network.

### Windows

The [Windows benchmark](windows-benchmark.md#windows-desktop-runs) used 50,000 messages. During sync on [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114472/job/161802465536), p95 upper bounds reached 104.5 ms for Done, 92.9 ms for Undo, 169.6 ms for submitted search and 170.7 ms for typed search. The p95 interval for a typical thread was 70.7–111.6 ms. The capture interval spans the 100 ms target.

During sync on [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330441058/job/161847836077), the p95 upper bounds were 93.2 ms for Done, 83.4 ms for Undo, 135.7 ms for submitted search and 171.6 ms for typed search. A typical thread took 58.2–101.6 ms and a single message took 52.4–113.1 ms. Neither interval establishes a pass or a miss against 100 ms.

During sync on [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988698/job/161883978239), Done reached 97.3 ms, Undo 95.8 ms and search 124.3 ms at the p95 upper bound. Opening a four-message conversation took 33.2–91.9 ms. Opening a 12-message conversation took 48.1–112.1 ms, so the screen captures cannot establish whether it met the 100 ms target.

The [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52262894420/job/161620865991) logged SQLCipher `VirtualLock` failures (1453). Verify memory locking on a Windows PC before relying on it. The cache encryption tests cover files on disk.

## Release gates

- Complete [owner registration](registration.md) and test both providers with approved test accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. Delivery tests require explicit authorization and approved recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
