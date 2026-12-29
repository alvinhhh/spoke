# Verification matrix

28 December 2026. The tests used fictional mail on an Apple M2 Mac with 24 GB of memory and on GitHub Actions. Earlier simulator and emulator runs are listed separately from the latest host tests.

| Platform | Implemented | Built | Tested on device or host | Still required |
|---|---|---|---|---|
| macOS arm64 | SwiftUI, keyboard navigation, inline replies, split view and follow-ups | Release app with Google and Microsoft sign-in configured | 1,001 tests passed. A separate keyboard test checks that the folder guide leaves focus in the inbox. Return, the command palette and the reply button open the same inline editor. Tests check that loading the original keeps the caret and Undo history intact, switching accounts preserves the sender, and a double-click on Done files only one conversation. Closing a saved reply returned to its row in Drafts. Undo restored a discarded reply with its original thread, recipients and attachment. Tests also cover setup, search, bulk actions, scheduling, pairing recovery and Microsoft sign-in against a local service. | Live grants, supported local models, notification delivery, VoiceOver, distribution signing and notarization |
| iOS arm64 | SwiftUI, keyboard shortcuts, gestures, attachments, native authorization, refresh and alerts | Release simulator app and unsigned device app | The [iPhone suite](https://github.com/alvinhhh/spoke/actions/runs/52391018898/job/162055286137) passed on fa092875. An earlier run passed 47 tests on the iPhone 17 Pro simulator with iOS 26.3.1. [Inbox tests](../native/apple/MobileTests/InboxFlowTests.swift) cover late search results, reply identity, background saves and swipes. A separate test handled a synthetic browser callback. | Physical device tests, provider grants, locked launch, scheduling, Dynamic Type, VoiceOver and latency |
| Android arm64 | Compose, JNI, Keystore, gestures, offline drafts, WorkManager, alerts and optional CPU inference | Debug APK, release APK and AAB | 1,118 host tests, lint and native library checks passed. Tests cover overlapping Done actions, Undo, search, returning to a draft after a failed refresh and rescheduling across a clock change. The debug certificate matched the Google registration. Earlier Android 16 emulator runs passed 13 tests on the standard build and 17 with the on-device writer. Both exercised rescheduling, restarting, rejecting a stale Undo action and restoring the sender, recipients and text. Tests requiring model files were skipped. | Physical device tests, provider grants, process death under load, background restrictions, TalkBack and latency |
| Windows x64 | C# binding, WinUI 3, DPAPI adapter, command palette, reply review, alerts and MSIX packaging tools | MSVC engine and WinUI ZIP built on Windows Server 2025. The current x64 development ZIP was cross-built on macOS with Google and Microsoft sign-in configured | On macOS, 354 contract checks and 399 checks with the native library passed. They cover sender identity, returning to a reordered draft, canceled sends, stale tickets and invalid local times during clock changes. The [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52391018898/job/162055286305) on fa092875 passed the desktop walkthrough, MSIX extraction and test registration. The walkthrough covers search, quoted replies, Cc and Bcc focus, hover actions, a double-click on Done, Undo on a conversation or follow-up, and reopening an edited draft after restart. | Saved-account DPAPI, notification behavior, signed MSIX installation, Narrator and latency on a Windows PC |

See the [setup guide](build.md), [mobile browser test](mobile-authorization.md), [Android checks](../native/android/README.md#checks) and [Windows package guide](windows-installation.md). The [CI workflow](../.github/workflows/ci.yml) describes what a clean runner should do. Check each run for its actual result.

## Mail and recovery

On Mac, selecting Maya’s Work quote and then her Personal invitation changed the sender address and recent conversations together. On iPhone and Android, opening **Press proof timing** and going back restored the USD 650 Work quote. Android showed **Birthday cake** and **Movie on the lawn** only under Personal. **Compose from Personal** used the Personal address and signature. [Screenshots](gallery.md#inbox)

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The Mac save panel exported the 23-byte quote unchanged. The iPhone simulator and Android emulator showed the same file size and receiving account.

The Rust workspace passed 1,611 tests, plus formatting and Clippy. Six tests were excluded from that run. Two passed separately against [GreenMail](build.md#test-mail-delivery) over TLS. The other four use Keychain, live discovery or a recovery subprocess.

[Scheduled replies](../crates/store/src/outbox/filing/tests.rs) stay in the inbox until the server accepts the send. Only the original messages move to Done. A new reply stays in the inbox. [Changing the delivery time](../crates/store/src/outbox/tests/reschedule.rs) keeps the recipients, message ID, attachments and follow-up. Attempts to cancel or deliver with the old ticket fail. Canceling a scheduled reply and sending it normally leaves no second delivery at the original time.

The [delivery test](../crates/core/src/online/standard/tests/greenmail.rs) sends via SMTP, cancels and requeues a reply, changes its delivery time and restarts the client. It checks the server for early or duplicate deliveries. Five local mailboxes check To, Cc and Bcc delivery. Reply All excludes the blind copy, and no delivered message contains a Bcc header. On a new IMAP account, Done creates Archive and moves the message. Reopening the mailbox from an empty cache finds it there. A reply brings the conversation back unread and cancels its follow-up. The POP3 check covers local Done and forwarding an attachment byte for byte.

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
| Idle | Rust | 4.80 | 7.24 | 31.0 |
| Idle | Binding | 6.64 | 7.57 | 30.6 |
| Backfill | Rust | 4.30 | 7.47 | 30.3 |
| Backfill | Binding | 6.16 | 8.00 | 32.1 |

On 28 December, Rust sources `5f2346c363b133f4` ran on an M2 MacBook Air with 24 GB of memory and macOS 27.0. Each layer ran in a separate process. The binding runs committed 1,206 pages during backfill. Peak memory use in the binding tests was 30.1 MiB when idle and 26.5 MiB during backfill.

Across ten launches with the store files evicted from the file cache, process start to first page took a median of 31.1 ms and a maximum of 33.3 ms. With those files cached, the median was 15.3 ms and the maximum was 20.0 ms. The program itself stayed cached in both runs.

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

On 861a9d39, opening a thread and marking it Done still took over 100 ms. Undo took 88.4 ms. The slowest search took 159.7 ms. For the four-message thread, dispatch took 22.4 ms, Rust 0.9 ms and the binding 0.3 ms at p95. Response to first draw took 96.3 ms and the estimated wait from draw to display took 106.5 ms. Each interval has its own p95. Adding them would overstate total latency.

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

The [Windows benchmark](windows-benchmark.md#windows-desktop-runs) used 50,000 messages. Each range brackets p95 between screen captures during sync. Action and search times are the highest p95 upper bounds across the tested cases, in milliseconds.

| Build | Four-message thread | Done | Undo | Submitted search | Typed search |
|---|---:|---:|---:|---:|---:|
| [cde49074](https://github.com/alvinhhh/spoke/actions/runs/52375990441/job/162004026773) | 62.5–92.9 | 92.7 | 82.3 | 122.0 | 154.4 |
| [c08b3804](https://github.com/alvinhhh/spoke/actions/runs/52357295664/job/161939964274) | 37.9–96.7 | 101.0 | 99.2 | 145.2 | 169.7 |
| [dbe54c32](https://github.com/alvinhhh/spoke/actions/runs/52348985002/job/161911400996) | 24.5–91.6 | 96.1 | 99.9 | 223.9 | 170.6 |
| [248fa6e9](https://github.com/alvinhhh/spoke/actions/runs/52340988698/job/161883978239) | 33.2–91.9 | 97.3 | 95.8 | 124.3 | — |
| [3d9070a5](https://github.com/alvinhhh/spoke/actions/runs/52330441058/job/161847836077) | 58.2–101.6 | 93.2 | 83.4 | 135.7 | 171.6 |
| [1795a57b](https://github.com/alvinhhh/spoke/actions/runs/52317114472/job/161802465536) | 70.7–111.6 | 104.5 | 92.9 | 169.6 | 170.7 |

On cde49074, a single message took 58.5–90.3 ms. Done and Undo on a later page stayed below 87 ms. A 120-message conversation took 85.9–103.0 ms, so screen capture cannot establish whether it met the 100 ms target.

The [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52262894420/job/161620865991) logged SQLCipher `VirtualLock` failures (1453). Verify memory locking on a Windows PC before relying on it. The cache encryption tests cover files on disk.

## Release gates

- Complete [owner registration](registration.md) and test both providers with approved test accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. Delivery tests require explicit authorization and approved recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
