# Verification matrix

26 December 2026. Development builds on an Apple M2 Mac with 24 GB RAM. The checks below used synthetic mail. Some tests exercise a native app and others exercise its binding on the build host. No connected mailbox, live delivery or store release is certified by these results.

| Platform | Implemented | Built | Tested on device or host | Still required |
|---|---|---|---|---|
| macOS arm64 | SwiftUI, keyboard triage, reading pane, both sidebars, draft review and follow-ups | Release app, separate temporary sample and timing builds | 740 hosted tests passed. Opened a Work reply, compared both prices by keyboard, expanded the editor and reopened the text. Checked contact changes, archive and undo, and saving during quit. | Provider grants, supported local models, notification delivery, VoiceOver, signing and notarization |
| iOS arm64 | SwiftUI navigation, gestures, attachments, draft review, native authorization, refresh and alerts | Release simulator and unsigned device apps. Separate callback test | 47 hosted tests on an iPhone 17 Pro simulator with iOS 26.3.1. [Inbox flows](../native/apple/MobileTests/InboxFlowTests.swift) cover late search results, reply identity, background save and swipe actions. Reopened a Work reply after termination, reviewed the linked quote, applied a rewrite and undid it. Tested browser return with a synthetic result. | Signed phone, provider grants, locked launch, scheduling, Dynamic Type, VoiceOver and latency |
| Android arm64 | Compose, JNI, Keystore, gestures, offline drafts, WorkManager, alerts and optional CPU inference | APK and AAB with and without the writer. Separate callback and timing builds | 774 host tests and 16 checks in the API 36 emulator. An earlier writer build passed 16 device checks, including local generation and cancellation. Opened a Work reminder, checked the reply address, saved all 23 bytes of the original quote, and returned to a draft after reviewing both prices. Tested browser return with a synthetic result. | Signed phone, provider grants, process death under load, background restrictions, TalkBack and latency |
| Windows x64 | C# binding, WinUI 3, DPAPI adapter, command palette, reply review, alerts and MSIX packaging tools | MSVC engine and WinUI ZIP built on Windows Server 2025. Also cross-built with GNU on Mac | [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/52052668216/job/160947154441) on d4cd2141 passed 272 contract and 313 native checks, 800-message timing, MSIX extraction and test registration. The desktop test searched for a match in an earlier message, opened a work reply, used Ctrl+Shift+O to review both quotes, then verified that Esc restored reply focus. The test also opened Cc and Bcc from the To row and checked that Cc received focus. Hover revealed actions without changing the selection. The runner undid an archive, reopened an edited Work draft after restart and used Z to restore a completed follow-up. | Saved-account DPAPI, notification behavior, signed MSIX installation, Narrator and latency on a Windows PC |

See the [setup guide](build.md), [mobile browser test](mobile-authorization.md), [Android checks](../native/android/README.md#checks) and [Windows package guide](windows-installation.md). The [CI workflow](../.github/workflows/ci.yml) describes what a clean runner should do. Check each run for its actual result.

## Mail and recovery

On Mac, selecting Maya’s Work quote and then her Personal invitation changed the sender address and recent conversations together. On iPhone and Android, opening **Press proof timing** and going back restored the USD 650 Work quote. Android showed **Birthday cake** and **Movie on the lawn** only under Personal. **Compose from Personal** used the Personal address and signature. [Screenshots](gallery.md#inbox)

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The running Mac sample exported the 23-byte quote using the native save panel. Its bytes matched the fixture. The iPhone simulator and Android emulator showed the same file size and receiving account.

The local Rust test harness passed 1,488 tests and ignored four cases, including two that require Keychain access, a network discovery check and a recovery helper. All 14 separate local process tests passed in 15 consecutive runs after isolating their test executables. The focused Graph run passed all 58 cases, including a reply filed while the client slept between folder checks. Formatting, Clippy and five callback probe tests passed. On macOS the Windows client passed 272 contract checks, including editing during recovery and [pairing](pairing.md) cancellation with a simulated model. The [acceptance tests](../crates/core/tests/acceptance.rs) exercise the command surface. The protocol fixtures exercise the following cases.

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

The synthetic transports cannot establish provider acceptance, real server behavior, end-to-end delivery or cross-device timing.

## Performance

### Engine and binding

On 25 December the [release harness](benchmark.md) ran the 50,000-message fixture for three rounds on the M2, with 100 samples per operation per round. These are the worst p95 times in milliseconds in each group. The binding includes the round trip through the C interface. Neither layer includes native UI work.

| Load | Layer | Cached thread | Action feedback | First search page |
|---|---|---:|---:|---:|
| Idle | Rust | 5.72 | 6.53 | 22.15 |
| Idle | Binding | 8.57 | 7.87 | 21.48 |
| Backfill | Rust | 4.67 | 8.56 | 22.96 |
| Backfill | Binding | 6.93 | 8.80 | 22.76 |

The release harness used Rust sources `370db878b08dbaa6` at [92ec066](https://github.com/alvinhhh/spoke/commit/92ec066b7ea58552a560cf9f08afd094dfc070fd). It reported no problems or unchecked conditions. Rust and binding samples ran in separate processes. Subtracting their percentiles would give a misleading estimate of binding cost.

In ten launches with the encrypted files evicted from the file cache, process start to first page took a median of 21.9 ms and a maximum of 26.0 ms. With the files cached it took 10.1 ms and 11.5 ms respectively. Program code remained cached. Peak footprint across the binding runs was 29.5 MiB. The binding runs with backfill committed 1,130 synthetic pages.

### macOS

The [50,000-message workload](benchmark.md) ran on an M2 MacBook Air with 24 GB on macOS 27.0. The 1280 × 805 window ran at 2×. Build `df491b19`, fixture `86d438dd`. Each operation reports the slowest group p95 in milliseconds, measured to the estimated display target. App entry includes the mailbox copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 74.9 | 57.2 | 57.6 | 102.7 | 122.9 | 477.7 | 186.5 MiB |
| Sync, 1,151 pages | 203.7 | 94.4 | 91.0 | 398.6 | 300.4 | 508.1 | 203.4 MiB |

Both runs reported elevated thermal state. The sync run missed both open and search targets. In its slowest cached-open group, p95 was 4.1 ms in Rust, 5.7 ms in the binding, 152.4 ms from the reply to drawing and 38.0 ms from drawing to the estimated display time. The percentiles are independent. In an earlier run of [a16194c](https://github.com/alvinhhh/spoke/commit/a16194ccde7504ba5eb3407a4a9ce8a12d5822a1) with a different build and fixture fingerprint, sync opens were 87.6 ms and local search 129.2 ms. Recheck the more recent workload under controlled host load.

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

The [two Windows runs on the same 50,000-message fixture](windows-benchmark.md#latest-compact-diagnostic) used hosted Windows Server 2025 VMs with 960 × 670 windows. During sync the slowest p95 upper bounds on d4cd2141 were 125.3 ms to open a thread, 105.5 ms for Archive, 93.1 ms for Undo, 120.4 ms for submitted search and 164.3 ms for typed search. The earlier run on 84e134b1 measured 96.9, 89.3, 79.5, 119.2 and 150.2 ms respectively. Both include screen capture. The 100 ms target for opens and actions still needs verification on a Windows PC.

## Release gates

- Complete [owner registration](registration.md) and test both providers with approved test accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. Delivery tests require explicit authorization and approved recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
