# Verification matrix

25 December 2026. Development builds on an Apple M2 Mac with 24 GB RAM. The checks below used synthetic mail. Some tests exercise a native app and others exercise its binding on the build host. No connected mailbox, live delivery or store release is certified by these results.

| Platform | Implemented | Built | Tested on device or host | Still required |
|---|---|---|---|---|
| macOS arm64 | SwiftUI inbox, split reading pane, shortcuts, composer, account settings, Apple Intelligence adapter, follow-up alerts | Native app, release Rust library and separate sample and timing builds | Ran on the Mac. Opened the corrected quote, navigated accounts, used commands and reviewed a draft. 464 hosted tests passed with the optimized engine, including inline reply, expanding a draft without losing the caret, rapid archive and undo, a writer that becomes busy during quit and a rejected draft save. | Signed provider flows, real model availability, notification delivery, VoiceOver, distribution identity and notarization |
| iOS arm64 | SwiftUI navigation, gestures, attachment picker, review, native authorization, background refresh and local alerts | Release simulator app and unsigned device app. Separate callback test | iPhone 17 Pro simulator on iOS 26.3.1. Reopened a work reply after termination and checked the stored text and sender. Checked zero, one and two preview lines. Thirteen [hosted tests](../native/apple/MobileTests/InboxFlowTests.swift) covered switching while searching, reply identity, background save and reopen, undo after scheduling, swipe actions, share text, text sizing, saving an attachment from the original, leaving the reader to search and a thread moved during refresh. The browser returned a synthetic result. | Physical signed phone, provider grants, locked launch, background scheduling, Dynamic Type, VoiceOver and latency |
| Android arm64 | Compose, JNI, Keystore, gestures, offline drafts, WorkManager, local alerts and optional CPU inference | ARM64 APK and AAB, with and without the local writer. Separate callback and benchmark builds | API 36 emulator. Passed nine checks in the standard app and 16 with the writer, including local generation, cancellation and recovery. The writer used an installed test model. A separate download check passed in an earlier run. Saved the original quote with the system file picker and verified all 23 bytes. The browser returned a synthetic result. Both builds passed 501 host tests, lint and native library checks. | Physical signed phone, provider account selection, process death under load, background restrictions, TalkBack and latency |
| Windows x64 | C# binding, WinUI 3, DPAPI adapter, command palette, reply review, alerts and MSIX packaging tools | MSVC engine and WinUI ZIP built on Windows Server 2025. Also cross-built with GNU on Mac | [Windows runner](https://github.com/alvinhhh/spoke/actions/runs/51821529608/job/160209372878) passed 166 contract and 199 native checks, 800-message timing, MSIX extraction and test registration. The desktop test confirmed the work reply, keyboard focus after returning, undo after one or two archives, restart and disclosure of the earlier quote. | Saved-account DPAPI, notification behavior, signed MSIX installation, Narrator and latency on a Windows PC |

See the [setup guide](../README.md), [mobile browser test](mobile-authorization.md), [Android checks](../native/android/README.md#checks) and [Windows package guide](windows-installation.md). The [CI workflow](../.github/workflows/ci.yml) describes what a clean runner should do. Check each run for its actual result.

## Mail and recovery

- [Attachment selection](../crates/store/tests/cache.rs) checks the file before saving, even after replacement with the same name and size. The running Mac sample exported the 23-byte quote using the native save panel. Its bytes matched the fixture. The iPhone simulator and Android emulator showed the same file size and receiving account.

The shared workspace passed 1,021 tests, with four ignored cases including two that require Keychain access, a network discovery check and a recovery helper. Formatting and Clippy passed. The Windows client passed 202 checks on macOS, including tests of the C# binding against the optimized Rust library, editing during recovery and [pairing](pairing.md) cancellation with a simulated model. The [acceptance tests](../crates/core/tests/acceptance.rs) exercise the command surface. The protocol fixtures exercise the following cases.

- Searching for a low-priority renewal during backfill, then finding it in the encrypted cache after restart. Prefix searches include matches in older messages of recent threads. The [search checks](../crates/store/tests/cache.rs) compare a short page with a full search, including ties and a page boundary that falls outside the fast path.
- [Rolling back](../crates/store/src/mail.rs) the page and its cursor if writing the coverage flag fails, then replaying the page after reopening the encrypted store. An IMAP listing can finish while other folders still have missing mail.
- Separating work and personal reply identities, rejecting a stale proposal, and linking the corrected USD 650 quote to its source.
- Preserving offline edits and saved drafts through process termination. A [Swift worker](../native/apple/Smoke/Recovery.swift) received `SIGKILL` after saving, and again after scheduling. Reopening the encrypted store returned the corrected reply and archive, then exactly one scheduled item. The Rust send tests separately check that a timed-out send remains uncertain until reconciled.
- Resuming an exact saved reply after a move and rejecting a replacement message, even one with the same identifier. Keeping changed recipients, older versions, pending sends and conflicting drafts available for review.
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

The [a5da3be](https://github.com/alvinhhh/spoke/commit/a5da3bedf490368819aff5e184a894512795af98) Mac run used the [50,000-message fixture](benchmark.md) on a MacBook Air M2 with 24 GB RAM, macOS 27.0 build 26A428, a 1,280 × 805 window at 2× scale and a 60 Hz display. Each row is one launch with 1,041 results including warm-ups. The times are the slowest group p95 in milliseconds after warm-up. App entry includes copying the test store. The display target after drawing estimates presentation. The network was simulated.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 94.5 | 71.3 | 62.5 | 125.8 | 191.0 | 1,584.2 | 198.7 MiB |
| Sync, 1,311 pages | 182.3 | 74.7 | 65.2 | 179.6 | 224.3 | 1,124.7 | 232.3 MiB |

Opening the 120-message thread during sync exceeded 100 ms. Its p95 dispatch delay rose from 2.1 to 86.3 ms while the engine took 3.8 ms during sync, the binding 3.2 ms and drawing after the reply 67.2 ms. The stage percentiles are independent. Host conditions triggered a warning and some groups contained fewer than 100 trials. Repeat on an idle host before drawing conclusions. See the [Apple](benchmark.md#visible-time), [Android](android-benchmark.md) and [Windows](windows-benchmark.md) methods.

### iPhone simulator

The [a5da3be](https://github.com/alvinhhh/spoke/commit/a5da3bedf490368819aff5e184a894512795af98) iPhone run used a simulated iPhone 17 Pro on iOS 26.3.1, 402 × 874 points at 3× on the M2. The 50,000-message fixture ran offline. Each launch reported 1,041 results, including warm-ups. Each time below is the slowest measured group p95 in ms, excluding warm-ups. App entry was measured once per launch, including the test store copy.

| Workload | Cached thread | Archive | Undo | Local search | Typed search | App entry | Peak RSS |
|---|---:|---:|---:|---:|---:|---:|---:|
| Idle | 198.1 | 64.9 | 55.8 | 165.5 | 91.5 | 1,583.2 | 344.5 MiB |
| Sync, 1,774 pages | 184.2 | 79.7 | 55.8 | 150.9 | 91.2 | 1,604.3 | 369.5 MiB |

Opening a four-message thread at rest spent 0.71 ms in the engine, 0.26 ms in the binding and 152.1 ms from reply to drawing at p95. With sync the slowest group was a 120-message thread at 4.97 ms, 3.34 ms and 142.2 ms respectively. The percentiles are independent. The simulator delivered 1,034 of 2,082 callbacks at or after their predicted target, so the [presentation estimate](benchmark.md#apple-receipt-fields) uses the later timestamp. Recheck input, display, memory and background suspension on an iPhone.

### Android emulator

A full [inbox run](android-benchmark.md) on 25 December used Android 16, API 36, arm64, 411 × 914 dp at 60 Hz on the M2 host. The app used the speed compilation filter and a release Rust engine. Each of two synthetic accounts held 25,000 messages at the start. Backfill committed another 3,029 pages of 12 messages. The seed was `30980455441355`. All 1,011 measured attempts passed their content and timing integrity checks. The emulator and variable host load preclude a hardware performance claim.

The first activity launch took 723 ms to show the inbox after test setup. This excludes starting the instrumentation process, loading the library (1.7 ms), creating the test key (5.8 ms) and the first database open (17.8 ms). Peak RSS was 243 MiB. Times below are input to visible result, p95 in milliseconds. There were 200 opens and 100 each of archive, undo and search per workload. The reader at this revision timed the first message under the subject. Subsequent builds time the latest expanded body.

| Workload | Cached thread | Archive | Undo | Local search |
|---|---:|---:|---:|---:|
| Idle | 75.0 | 108.8 | 85.8 | 166.5 |
| Backfill | 112.9 | 145.7 | 176.7 | 237.9 |

Search met 250 ms overall, although some common prefixes took much longer. Archive exceeded 100 ms in both workloads. Opening and undo missed 100 ms during backfill. In the sync run, the p95 search components were 92.3 ms before the call, 88.5 ms in Rust including lock wait, 1.3 ms in the binding, 34.1 ms in UI preparation and 11.1 ms in rendering. The respective values for cached opens were 4.1, 11.7, 3.1, 59.0 and 18.2 ms. Screen readback adds a conservative delay to visible times. Component percentiles do not sum to an end-to-end percentile. No network was used.

### Windows

The [50,000-message profile](windows-benchmark.md#input-to-screen-with-background-writes) ran in a compact window on Windows Server 2025. The slowest submitted queries took 155.6 ms idle and 154.0 ms during sync at p95. Typed search took 215.2 and 223.8 ms. Thread opens, archive and undo missed 100 ms. The slowest undo group took 207.8 ms during sync and spent 97.2 ms waiting for the store lock at p95. The timings include screen capture. Repeat on physical Windows hardware.

## Release gates

- Complete [owner registration](registration.md) and test both providers with approved test accounts. Exercise sign-in denial, revoked grants, tenant restrictions, expired cursors, attachments, concurrent draft edits and sender selection. Delivery tests require explicit authorization and approved recipients.
- Verify model access, retention, human access, training settings and consent separately for each permitted route. A successful browser callback grants no permission to forward messages. Keep unsupported routes closed.
- Validate hardware, notification timing, accessibility, signing, installation, upgrade and removal. Resolve [third-party notice checks](notices.md) and provide production privacy and support contacts before public distribution.
