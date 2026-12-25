<img src="assets/icon.svg" width="64" height="64" alt="">

# Spoke

Spoke is a native email client with a shared Rust engine. It has a unified inbox, keyboard commands, threaded replies, offline search, draft recovery, delayed sending and optional writing assistance. The two built-in mailboxes use synthetic mail and simulate delivery locally. They work without sign-in, a server or a subscription.

**Development builds are for testing.** Start with **Try sample inbox**. Google and Microsoft sign-in require [maintainer registrations](docs/registration.md) that are absent from the public builds. Other providers can connect directly over IMAP or POP3 and SMTP if they accept app passwords over TLS. Search covers downloaded mail for these accounts. POP3 edits and drafts for standard mail accounts stay on this device. [What has been tested](docs/verification.md).

AI is optional per mailbox. Local templates, summaries and search work without an external service. [On-device drafting](docs/device-model.md) uses Apple Intelligence on supported Apple devices, Phi Silica on eligible Windows PCs with the MSIX installed, or a local model in the optional Android build. In these builds, [ChatGPT](docs/chatgpt-api.md), [model endpoints](docs/endpoints.md), [Claude Code handoff](docs/handoff-api.md) and [desktop pairing](docs/pairing.md) are for synthetic mail only. See [data use](docs/privacy.md) and [why installed Codex is disabled](docs/local-codex.md).

Mail goes directly to the configured providers. [Follow-up alerts](docs/notifications.md) work without a notification server. [Tracking](docs/tracking.md) offers independent choices for hosted pixels and receipt requests. Incoming remote content is blocked.

## Try the sample on an Apple silicon Mac

Install Rust with rustup, Xcode with command line tools, and XcodeGen. The initial build downloads open-source dependencies. From this directory run

```sh
scripts/build-rust.sh macos
SPOKE_SAMPLE=1 scripts/build-apple.sh macos Release
open target/apple-sample-Release/Build/Products/Release/Spoke.app
```

This sample uses a temporary mailbox and skips Keychain. Quitting resets the sample, including its drafts. When you launch the ordinary Mac development build, choose **Try sample inbox** for the same temporary store or **Open saved mail** to use the login Keychain and keep drafts between launches. Rebuilding an ad hoc signed copy can cause macOS to ask for access again.

1. Open the work quote. Check the correction from USD 800 to USD 650. Press J and K to navigate, E to archive, Z to undo and / to search.
2. Search all accounts for `filing renewal`. The newsletter still appears. Open commands with Command+K on Mac or Ctrl+K on Windows.
3. Press R in the quote thread. Check the work address. On Mac, type below the message or press Shift+Command+E to expand or collapse the editor.
4. Choose **Show original** (Shift+Command+O on Mac, Ctrl+Shift+O on Windows) to check the price or save `print-quote.txt`. Saving the file leaves it out of the reply. **Review conversation** shows the messages on this device, even when the original can’t be identified.
5. Close the saved reply. The thread shows **Draft**. Press R again to continue. If you changed recipients, choose whether to keep that draft or start another reply.
6. Schedule a sample reply and press R again. Choose **Open Outbox** to find and cancel it.
7. Optional local templates can suggest text from the conversation after consent. Review the sources before accepting anything. No automated action sends a suggestion.

## Build the other native clients

- **iOS** requires Xcode, XcodeGen and the matching Rust target. For a simulator, run `rustup target add aarch64-apple-ios-sim`, `scripts/build-rust.sh simulator` and `scripts/build-apple.sh simulator Release`. Install the resulting `target/apple-Release/Build/Products/Release-iphonesimulator/Spoke.app` on an Apple silicon simulator. For an unsigned device build use `aarch64-apple-ios` and replace both script arguments with `ios`. A physical installation requires signing. See [Apple identity](native/apple/Identity.md).
- **Android** requires JDK 21, SDK 36, NDK 28.2.13676358 and cargo-ndk. Set `ANDROID_HOME`, run `rustup target add aarch64-linux-android`, `cargo install cargo-ndk --locked`, `scripts/build-rust.sh android`, then follow the [Android instructions](native/android/README.md) to package and test the ARM64 APK.
- **Windows** uses .NET 11 and WinUI 3. On an x64 Visual Studio developer shell with the MSVC Rust toolchain, Perl and the Windows SDK, run `pwsh -NoProfile -File native/windows/build-engine.ps1`. Follow the [Windows instructions](native/windows/README.md) to package with the matching DLL. For MSIX packaging and signing, see [Windows installation](docs/windows-installation.md).

## Check a checkout

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p spoke-bridge --locked
```

On Mac, run `scripts/test-swift.sh debug` against the debug library. Build the Mac release library before `scripts/build-apple.sh test Debug`. On a .NET 11 host, run the [managed binding checks](native/windows/README.md). The Android instrumentation tests need a matching emulator or test device. To check recovery after a process exits, run `cargo test --locked -p spoke-store --test recovery` with synthetic mail.

For iPhone tests, first run `scripts/build-rust.sh simulator`. Choose an installed iPhone in Xcode’s Devices and Simulators window and copy its identifier. Run `SPOKE_SIMULATOR_ID=<identifier> scripts/build-apple.sh test-simulator Debug` with that identifier. These tests use a separate host app, temporary mailboxes and synthetic credentials. They exercise native commands and database recovery without signing in.

The [CI jobs](.github/workflows/ci.yml) check the Rust workspace and build the four native clients without real accounts. The [performance guide](docs/benchmark.md) covers engine timing and separate native frame measurements on 50,000 messages.

## Project layout

- [Model](crates/model/src/lib.rs), [encrypted mailboxes](crates/store/src/lib.rs), [provider adapters](crates/sync/README.md) and [application commands](crates/core/src/request.rs).
- [Native interface](docs/bindings.md), [writing assistance](crates/ai/README.md) and [opt-in MCP connector](crates/handoff/README.md).
- [Privacy](docs/privacy.md), [support](docs/support.md), [account registration](docs/registration.md) and [security reporting](SECURITY.md).
- [Interface design](DESIGN.md) and [research](docs/research.md).
- [Apache License 2.0](LICENSE). [Third-party notices](docs/notices.md) accompany the apps.
