# Build and test Spoke

[macOS](#macos) · [Windows](#windows) · [iOS](#ios) · [Android](#android) · [Account setup](#connect-a-mailbox) · [Tests](#check-a-checkout)

## macOS

On an Apple silicon Mac, install Rust with rustup, Xcode with command line tools, and XcodeGen. The initial build downloads open-source dependencies. From the repository root, run

```sh
scripts/run-macos.sh
```

Run `scripts/run-macos.sh --build-only` to print the app path without launching it. macOS may ask for Keychain access if the app signature changes after a rebuild.

### UI edit and test loop

The Apple build script checks the Rust library before every build, test and archive. Cargo reuses it when only Swift files have changed.

The Mac tests use a background process with a separate bundle identifier. They leave an open inbox and its drafts alone. Run a test class or a single method while you edit.

```sh
scripts/build-apple.sh test Debug CommandPaletteTests
scripts/build-apple.sh test Debug InboxWindowTests/testInlineReplyKeepsItsTextViewCaretAndUndoHistory
```

Omit the test names for the full Mac suite. To run directly in Xcode, build the library with `scripts/build-rust.sh macos release` after Rust changes, choose the `SpokeTest` scheme and press Command+U.

## Connect a mailbox

Enter your email address and choose **Continue**. Spoke looks up the domain on your device.

- For Gmail or Outlook, choose **Sign in with Google** or **Sign in with Microsoft**. A build needs the corresponding [provider ID](registration.md#building-with-client-ids).
- For a custom domain, choose the service that hosts the mailbox. Choose **Use IMAP or POP3** to enter server settings. If no other method is available, Spoke goes straight to those settings.
- For supported mail servers, confirm the [server settings](mail-servers.md) before entering an app password. **Connect** checks incoming and outgoing authentication without sending mail.

On a Mac with a saved mailbox, choose **Open inbox**. To add another account, open **Settings → Accounts**.

## Test mail delivery

Install JDK 21, Python 3 and curl. From the repository root, run

```sh
cargo fetch --locked
python3 scripts/mail-server/test.py
```

The tests use eight temporary mailboxes on a local GreenMail server. Spoke sends mail over SMTP and reads it over IMAP and POP3. All three connections use TLS and stay on the loopback interface. One test stops Spoke as soon as the server accepts a message, then checks for duplicates after two restarts. Another connects an IMAP account and a POP3 account to the same client and checks the sender and recipients of each reply after one login fails.

The first run downloads GreenMail from Maven Central or its Google mirror. The script checks the SHA-256 digest on every run, including when it uses the cached JAR.

The server counts deliveries after Reply All, Reply and Forward. The test checks that Cc recipients get the group reply, Bcc recipients get only the original and no delivered message exposes a Bcc header. It also compares the forwarded attachment byte for byte.

It checks Undo, delivery after restart, attachment contents and follow-up cancellation. A fresh IMAP cache verifies that Done moves mail to Archive and Undo returns it to Inbox. POP3 keeps Done local. The server counts delivered copies independently of Spoke.

## iOS

The iOS build requires Xcode, XcodeGen and the matching Rust target. For a simulator, run `rustup target add aarch64-apple-ios-sim` and `scripts/build-apple.sh simulator Release`. Install the resulting `target/apple-Release/Build/Products/Release-iphonesimulator/Spoke.app` on an Apple silicon simulator. For an unsigned device build, run `rustup target add aarch64-apple-ios` and `scripts/build-apple.sh ios Release`. A physical installation requires signing. See [Apple identity](../native/apple/Identity.md).

## Android

Build on macOS or Linux with JDK 21, SDK 36, NDK 28.2.13676358 and cargo-ndk. Set `ANDROID_HOME`, run `rustup target add aarch64-linux-android`, `cargo install cargo-ndk --locked`, `scripts/build-rust.sh android`, then follow the [Android instructions](../native/android/README.md) to package and test the ARM64 APK.

## Windows

The Windows app uses .NET 11 and WinUI 3. With an x64 Visual Studio developer shell, the MSVC Rust toolchain, Perl, the Windows SDK and PowerShell 7.4 or later, run `pwsh -NoProfile -File native/windows/run.ps1`. Append `-BuildOnly` to skip launch. Follow the [Windows instructions](../native/windows/README.md) to package with the matching DLL. For MSIX packaging and signing, see [Windows installation](windows-installation.md).

## Check a checkout

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo build -p spoke-bridge --locked
```

On Mac, run `scripts/test-swift.sh debug` against the debug library. On a .NET 11 host, run the [managed binding checks](../native/windows/README.md). The Android instrumentation tests need a matching emulator or test device. To check recovery after a process exits, run `cargo test --locked -p spoke-store --test recovery` with synthetic mail.

For focused Mac tests, see the [UI edit and test loop](#ui-edit-and-test-loop).

For iPhone tests, choose an installed iPhone in Xcode’s Devices and Simulators window and copy its identifier. Run `SPOKE_SIMULATOR_ID=<identifier> scripts/build-apple.sh test-simulator Debug` with that identifier. These tests use a separate host app, temporary mailboxes and synthetic credentials. They exercise native commands and database recovery without signing in.

The [CI jobs](../.github/workflows/ci.yml) check the Rust workspace and build the four native clients without real accounts. Mac and iPhone run in parallel. Each job reports its own build and test results. The [performance guide](benchmark.md) covers engine timing and separate native frame measurements on 50,000 messages.

## Related search vocabulary

The [English search vocabulary](../crates/store/src/query/neighbors.tsv) ships with the Rust core. Building the app needs no Python packages or model files. To regenerate the table, download `model.safetensors` and `vocab.txt` from [the pinned potion-base-8M revision](https://huggingface.co/minishlab/potion-base-8M/tree/bf8b056651a2c21b8d2565580b8569da283cab23) into one directory. With NumPy installed, run `python3 scripts/search_neighbors.py /path/to/directory`. The script checks both files and keeps up to five neighbors per word by cosine similarity. [Common mail phrases](../crates/store/src/query/related.rs) supplement the vocabulary.

Run `cargo test --release -p spoke-bench --test pipeline related_search -- --ignored --nocapture` for first-page timings over 50,000 synthetic messages in two encrypted mailboxes. This measures the Rust engine through response encoding, excluding native rendering.

## Project layout

- [Model](../crates/model/src/lib.rs), [encrypted mailboxes](../crates/store/src/lib.rs), [provider adapters](../crates/sync/README.md) and [application commands](../crates/core/src/request.rs).
- [Native interface](bindings.md), [writing assistance](../crates/ai/README.md) and [opt-in MCP connector](../crates/handoff/README.md).
- [Privacy](privacy.md), [support](support.md), [account registration](registration.md) and [security reporting](../SECURITY.md).
- [Interface design](../DESIGN.md) and [research](research.md).
- [Apache License 2.0](../LICENSE). [Third-party notices](notices.md) accompany the apps.
