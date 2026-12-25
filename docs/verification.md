# Verification matrix

25 December 2026. Development builds on an Apple M2 Mac with 24 GB RAM. The checks below used synthetic mail. Some tests exercise a native app and others exercise its binding on the build host. No connected mailbox, live delivery or store release is certified by these results.

| Platform | Implemented | Built | Tested on device or host | Still required |
|---|---|---|---|---|
| macOS arm64 | SwiftUI inbox, split reading pane, shortcuts, composer, account settings, Apple Intelligence adapter, follow-up alerts | Native app, release Rust library and separate sample and timing builds | Ran on the Mac. Expanded an inline work reply, compared the USD 650 and USD 800 sources by keyboard, then resumed the saved text. 480 hosted tests passed with the optimized engine, including inline reply, expanding a draft without losing the caret, rapid archive and undo, a writer that becomes busy during quit and a rejected draft save. | Signed provider flows, real model availability, notification delivery, VoiceOver, distribution identity and notarization |
| iOS arm64 | SwiftUI navigation, gestures, attachment picker, review, native authorization, background refresh and local alerts | Release simulator app and unsigned device app. Separate callback test | iPhone 17 Pro simulator on iOS 26.3.1. Reopened a work reply after termination and checked the stored text and sender. Reviewed both quotes from an older draft with an unresolved parent. Reopened a saved Work draft, followed the local suggestion to its source, applied a rewrite and undid it. Cancelled and completed Back swipes and checked the position in a scrolled inbox. Checked zero, one and two preview lines. Sixteen [hosted tests](../native/apple/MobileTests/InboxFlowTests.swift) covered switching while searching, reply identity, background save and reopen, undo after scheduling, swipe actions, share text, text sizing, saving an attachment from the original, reviewing earlier mail without changing the reply, leaving the reader to search and a thread moved during refresh. The browser returned a synthetic result. | Physical signed phone, provider grants, locked launch, background scheduling, Dynamic Type, VoiceOver and latency |
| Android arm64 | Compose, JNI, Keystore, gestures, offline drafts, WorkManager, local alerts and optional CPU inference | ARM64 APK and AAB, with and without the local writer. Separate callback and benchmark builds | API 36 emulator. Passed 11 checks in the standard app and 16 with the writer, including local generation, cancellation and recovery. The writer used an installed test model. A separate download check passed in an earlier run. Saved the original quote with the system file picker and verified all 23 bytes. Compared both prices and returned to the same focused work draft. The browser returned a synthetic result. The standard build passed 518 host tests, lint and native library checks. A live edit from USD 650 to EUR 650 and Friday to Monday flagged both changes. Dismissing preserved the original draft. An earlier writer build passed 505 host tests. | Physical signed phone, provider account selection, process death under load, background restrictions, TalkBack and latency |
| Windows x64 | C# binding, WinUI 3, DPAPI adapter, command palette, reply review, alerts and MSIX packaging tools | MSVC engine and WinUI ZIP built on Windows Server 2025. Also cross-built with GNU on Mac | [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/51846452809/job/160289144123) passed 181 contract and 215 native checks, 800-message timing, MSIX extraction and test registration. The desktop test opened a work reply, used Ctrl+Shift+O to review both quotes, then verified that Esc restored reply focus. The test also opened Cc and Bcc from the To row and checked that Cc received focus. It also checked undo after one or two archives and reopened the inbox after restart. | Saved-account DPAPI, notification behavior, signed MSIX installation, Narrator and latency on a Windows PC |

See the [setup guide](build.md), [mobile browser test](mobile-authorization.md), [Android checks](../native/android/README.md#checks) and [Windows package guide](windows-installation.md). The [CI workflow](../.github/workflows/ci.yml) describes what a clean runner should do. Check each run for its actual result.

## Mail and recovery

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The running Mac sample exported the 23-byte quote using the native save panel. Its bytes matched the fixture. The iPhone simulator and Android emulator showed the same file size and receiving account.

The standard Rust test harness passed 1,071 tests and ignored four cases, including two that require Keychain access, a network discovery check and a recovery helper. All 14 separate local process tests passed in 15 consecutive runs after isolating their test executables. Formatting and Clippy passed. The Windows client passed 183 contract checks and 217 checks on macOS, including tests of the C# binding against the optimized Rust library, editing during recovery and [pairing](pairing.md) cancellation with a simulated model. The [acceptance tests](../crates/core/tests/acceptance.rs) exercise the command surface. The protocol fixtures exercise the following cases.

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
| Idle | Rust | 3.41 | 4.85 | 13.66 |
| Idle | Binding | 6.35 | 6.14 | 14.14 |
| Backfill | Rust | 4.01 | 5.61 | 14.28 |
| Backfill | Binding | 6.97 | 6.26 | 14.43 |

The run used Rust sources `f00ab30a6d1bfbe6` at `da3df22` with the sync checkpoint change. The checkout also contained native interface edits. The harness reported no problems or unchecked conditions. Rust and binding samples ran in separate processes, so their percentiles cannot be subtracted to find the cost of crossing the interface.

In ten launches with the encrypted files evicted from the file cache, process start to first page took a median of 21.4 ms and a maximum of 25.7 ms. With the files cached it took 10.3 ms and 11.7 ms respectively. Program code remained cached. Peak footprint across the binding runs was 35.8 MiB. The binding runs with backfill committed 1,125 synthetic pages.

### macOS

The [81b866b](https://github.com/alvinhhh/spoke/commit/81b866b75c1ccd66d4cc9e52ac9291499535337d) Mac run used the [50,000-message fixture](benchmark.md) on a MacBook Air M2 with 24 GB RAM, macOS 27.0 build 26A428, a 1,280 × 805 window at 2× scale and a 60 Hz display. Each row is one launch with 1,041 results including warm-ups. The times are the slowest group p95 in milliseconds after warm-up. App entry includes copying the test store. The display target after drawing estimates presentation. The network was simulated.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 94.3 | 72.1 | 62.6 | 133.7 | 174.4 | 1,454.2 | 234.4 MiB |
| Sync, 1,295 pages | 176.8 | 76.8 | 65.8 | 180.9 | 239.5 | 524.1 | 267.5 MiB |

The slowest group during sync was the longest thread. At p95 the input waited 92.3 ms for dispatch, the engine took 3.08 ms, the binding took 2.98 ms and the view took 65.1 ms to draw after the reply. The stage percentiles are independent. The host reported a load or thermal warning. Each thread length had only 24 trials. See the [Apple](benchmark.md#visible-time), [Android](android-benchmark.md) and [Windows](windows-benchmark.md) methods.

### iPhone simulator

The iPhone simulator used an iPhone 17 Pro on iOS 26.3.1, 402 × 874 points at 3× on the M2. The 50,000-message fixture ran offline. Each launch reported 1,041 results, including warm-ups. Each time below is the slowest measured group p95 in ms, excluding warm-ups. App entry was measured once per launch, including the test store copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 179.9 | 62.6 | 55.3 | 160.0 | 91.5 | 1,250.1 | 349.5 MiB |
| Sync, 1,757 pages | 181.9 | 80.1 | 55.8 | 149.9 | 91.4 | 1,831.0 | 380.6 MiB |

The forward transition now opens the reader immediately. Back keeps its interactive gesture. The [previous build](https://github.com/alvinhhh/spoke/commit/000555f9b67aded80e2c7bd303f6022d25fdd8bb) took 259.8 ms at rest and 250.7 ms during sync for its slowest open. Both runs used the same fixture and group sizes. In the new run the four-message group took 0.36 ms in the engine, 0.20 ms in the binding and 144.9 ms from reply to drawing at p95 at rest. With sync the corresponding values were 0.26 ms, 0.19 ms and 146.5 ms. The percentiles are independent. The simulator delivered 1,036 of 2,082 callbacks at or after their predicted target, so the [presentation estimate](benchmark.md#apple-receipt-fields) uses the later timestamp. Opening still exceeds 100 ms. Recheck input, display, memory and background suspension on an iPhone.

### Android emulator

The [Android release run](android-benchmark.md) on [81b866b](https://github.com/alvinhhh/spoke/commit/81b866b75c1ccd66d4cc9e52ac9291499535337d) used Android 16, API 36, arm64, 411 × 914 dp at 60 Hz on the M2 host. The app used the speed compilation filter and a release Rust engine. Each of two synthetic accounts held 25,000 messages at the start. Backfill committed another 3,108 pages of 12 messages. The seed was `30980455441355`. All 1,011 measured attempts passed their content and timing checks. The receipt flags both the emulator and an active accessibility service. These results cannot qualify a physical device.

The first activity launch showed the inbox in 572 ms after test setup. This excludes starting the instrumentation process, loading the library (1.5 ms), creating the test key (5.2 ms) and opening the database (13.3 ms). Process peak RSS reached 244 MiB. Times below are input to visible result, p95 in milliseconds. Each workload measured 200 opens to the latest expanded message body and 100 each of archive, undo and search.

| Workload | Cached thread | Archive | Undo | Local search |
|---|---:|---:|---:|---:|
| Idle | 43.0 | 56.6 | 43.9 | 127.6 |
| Backfill | 52.6 | 56.2 | 47.5 | 129.5 |

All eight groups met the targets on this emulator. During backfill, p95 search took 89.9 ms before the call, 9.3 ms in Rust including lock wait, 0.4 ms in the binding, 25.8 ms in UI preparation and 3.8 ms in rendering. The corresponding values for opening cached mail were 2.3, 2.8, 2.0, 42.4 and 7.6 ms. Screen readback adds a conservative delay to visible times. Component percentiles do not sum to an end-to-end percentile. No network was used.

### Windows

The [50,000-message profile](windows-benchmark.md#input-to-screen-with-background-writes) on [Windows Server 2025](https://github.com/alvinhhh/spoke/actions/runs/51846452905/job/160288999366) used `bda70e2`. The slowest submitted query took 169.9 ms at rest and 187.7 ms during sync at p95. Typed search took 256.0 and 253.1 ms. The longest thread group took 102.5 and 119.2 ms. All 480 measured Undo attempts restored a row. With 50 rows during sync, the model restored the row in 16.6 ms, the first matching screen copy took 105.4 ms and confirmation took 500.0 ms at p95. The screen timings miss the targets for opening, archive, Undo and typed search. A physical PC is still needed.

## Release gates

- Complete [owner registration](registration.md) and test both providers with approved test accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. Delivery tests require explicit authorization and approved recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
