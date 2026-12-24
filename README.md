<img src="assets/icon.svg" width="64" height="64" alt="">

# Spoke

Spoke is a native email client with a shared Rust engine. It has a unified inbox, keyboard commands, threaded replies, offline search, draft recovery, delayed sending and optional writing assistance. The two built-in mailboxes use synthetic mail and simulate delivery locally. They work without sign-in, a server or a subscription.

**Development build.** The sample inbox is the tested starting point. Live access requires public client registrations for the signed applications. No service credentials or signing keys are included. See the [verification matrix](docs/verification.md) before using a build.

## Try the sample on an Apple silicon Mac

Install Rust with rustup, Xcode with command line tools, and XcodeGen. The initial build downloads open-source dependencies. From this directory run

```sh
scripts/build-rust.sh macos
scripts/build-apple.sh macos Release
open target/apple-Release/Build/Products/Release/Spoke.app --args --sample
```

On a new installation you can also launch the app without arguments and choose **Try sample inbox**. The sample persists across launches. A development Mac build uses the local login Keychain. Rebuilding an ad hoc signed app can prompt for access again.

1. Open the work quote. Check the correction from USD 800 to USD 650. Press J and K to navigate, E to archive, Z to undo and / to search.
2. Search all accounts for `filing renewal`. The newsletter still appears. Open commands with Command+K on Mac or Ctrl+K on Windows.
3. Press R in the quote thread. Check the work address. Edit the draft, wait for **Draft saved**, restart and reopen Drafts. Try a scheduled sample send and cancel it in Outbox.
4. Optional local templates can suggest text from the conversation after consent. Review the sources before accepting anything. No automated action sends a suggestion.

## Build the other native clients

- **iOS** requires Xcode, XcodeGen and the matching Rust target. For a simulator, run `rustup target add aarch64-apple-ios-sim`, `scripts/build-rust.sh simulator` and `scripts/build-apple.sh simulator Release`. Install the resulting `target/apple-Release/Build/Products/Release-iphonesimulator/Spoke.app` on an Apple silicon simulator. For an unsigned device build use `aarch64-apple-ios` and replace both script arguments with `ios`. A physical installation requires signing. See [Apple identity](native/apple/Identity.md).
- **Android** requires JDK 21, SDK 36, NDK 28.2.13676358 and cargo-ndk. Set `ANDROID_HOME`, run `rustup target add aarch64-linux-android`, `cargo install cargo-ndk --locked`, `scripts/build-rust.sh android`, then follow the [Android instructions](native/android/README.md) to package and test the ARM64 APK.
- **Windows** uses .NET 11 and WinUI 3. On an x64 Visual Studio developer shell with the MSVC Rust toolchain, Perl and the Windows SDK, run `cargo build -p spoke-bridge --release --locked`. Follow the [Windows instructions](native/windows/README.md) to package with the matching DLL. The cross-compiled DLL alone does not launch the client.

## Check a checkout

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p spoke-bridge --locked
```

On Mac, run `scripts/test-swift.sh debug` against the debug library. Build the Mac release library before `scripts/build-apple.sh test Debug`. On a .NET 11 host, run the [managed binding checks](native/windows/README.md). The Android instrumentation test needs a matching emulator or test device.

## Project layout

- [Model](crates/model/src/lib.rs), [encrypted mailboxes](crates/store/src/lib.rs), [provider adapters](crates/sync/README.md) and [application commands](crates/core/src/request.rs).
- [Native interface](docs/bindings.md), [writing assistance](crates/ai/README.md) and [opt-in MCP connector](crates/handoff/README.md).
- [Interface design](DESIGN.md) and [research](docs/research.md).
- [Apache License 2.0](LICENSE). Third-party libraries retain their original licenses.
