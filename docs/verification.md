# Verification matrix

24 December 2026. Early development builds on an Apple M2 with 24 GB RAM. All mailbox exercises use the same synthetic data in [fixtures](../fixtures). Checks below describe the builds actually exercised. Later changes need fresh builds.

| Platform | Implemented | Built locally | Runtime evidence | Remaining checks |
|---|---|---|---|---|
| macOS arm64 | SwiftUI, C interface, Keychain, native commands and composer | Debug app linked with optimized Rust | Opened the sample on the Mac. Work quote, corrected price and J navigation to Personal were visible. Swift binding smoke and 60 XCTest cases passed. | Repeat on release with the latest changes. Registered identities, VoiceOver, signing and notarization. |
| iOS arm64 | SwiftUI, native navigation, swipes, draft editor and OS credential adapter | Debug simulator app and optimized Rust for device and simulator | iOS 26.3 iPhone 17 Pro simulator. Opened sample, replied from Work, forced a relaunch and recovered the sender and unsent text. | Signed device build, real callback, background refresh, accessibility and performance on hardware. |
| Android arm64 | Compose, JNI, Keystore, account and draft flows | Debug APK with optimized Rust | API 36 emulator. Connected sample instrumentation passed. Opened the inbox, work quote and local suggestion review. | Repeat on updated release. Signed physical device, OS account selection and TalkBack. |
| Windows x64 | WinUI 3 and C# binding | Rust GNU DLL cross-compiled on the Mac | C# smoke ran against the Mac Rust library. No Windows runtime result. | Windows SDK packaging, launch, DPAPI, native input, Narrator and performance on Windows. |

## Core tests

The first headless workflow opens two accounts, lists threads, searches for the renewal, archives and undoes, saves a reply, closes the store and reads it back. Recovery tests include forced process termination and ambiguous send handling. The cache tests check wrong keys, simultaneous opens, symlink paths, stale changes and plaintext markers. Protocol fixtures exercise provider parsing without personal credentials.

## Development artifacts

First-pass local artifacts under the ignored build directory are `dist/macos-debug/Spoke.app`, `dist/ios-simulator-debug/Spoke.app` and `dist/android/Spoke-debug.apk`. The screenshot directory contains captures from the running simulator and emulator. Start the staged Mac build with `open dist/macos-debug/Spoke.app --args --sample`. Install the simulator app and APK on the matching virtual devices and select **Try sample inbox**.

## Release gates

- No maintainer OAuth registrations, live grants or synthetic provider test accounts have been validated yet. Test both vendors, permission denial, revoked grants, tenant restrictions, expired cursors, attachments, draft conflicts and the correct reply identity. Test delivery only to approved test recipients with explicit authorization.
- Confirm opt-in cloud processing separately for each route and provider. Neither a fixture nor successful account authorization verifies model access or permits forwarding mailbox data.
- Reproduce 50,000-message release measurements at idle and while syncing, including the first visible native frame. Target p95 below 100 ms for cached opening and actions, below 250 ms for search. Record startup, memory, binding and render times separately.
- Public distribution requires a maintainer, signed artifacts, provider and store approval, third-party notice review and target hardware validation. No public release has been made.
