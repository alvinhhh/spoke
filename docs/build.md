# Build and test Spoke

[Sample walkthrough](#sample-walkthrough) · [macOS](#macos) · [Windows](#windows) · [iOS](#ios) · [Android](#android) · [Tests](#check-a-checkout)

## macOS

On an Apple silicon Mac, install Rust with rustup, Xcode with command line tools, and XcodeGen. The initial build downloads open-source dependencies. From the repository root, run

```sh
scripts/run-macos.sh --sample
```

This sample uses a temporary mailbox and skips Keychain. Quitting resets the sample, including its drafts. Run `scripts/run-macos.sh --build-only` to build the ordinary app and print its path, or `scripts/run-macos.sh` to launch it. In the ordinary build, choose **Try sample inbox** for the same temporary store or **Open saved mail** to use the login Keychain and keep drafts between launches. Rebuilding an ad hoc signed copy can cause macOS to ask for access again.

### UI edit and test loop

For Swift-only changes, build the Rust engine once. Repeat this step when the Rust code, dependencies, bridge headers or build settings change.

```sh
scripts/build-rust.sh macos release
```

After editing the UI, quit the previous sample with Command+Q. From the repository root, run the focused tests and open the updated sample.

```sh
scripts/build-apple.sh test Debug CommandPaletteTests &&
  SPOKE_SAMPLE=1 scripts/build-apple.sh macos Debug &&
  open target/apple-sample-Debug/Build/Products/Debug/Spoke.app
```

Replace `CommandPaletteTests` with one or more classes or `TestClass/testMethod` names. Omit the names to run the full Mac suite. The test host and sample are isolated from saved mail. These commands reuse the Rust library and helper without invoking Cargo.

## Sample walkthrough

If prompted, choose **Try sample inbox** or **Open sample mail**. The two accounts use fictional mail. Delivery is simulated locally.

On a phone, open **Revised quote for the print run** and tap **Reply**. Check that the sender is the Work address. Open the conversation from the draft to compare Maya’s second message (USD 650) with her first (USD 800). Return to the draft and close it to save your text.

On desktop, the left sidebar lists accounts and folders. Select the two messages from Maya Patel with J and K. The right sidebar shows recent conversations from Work or Personal, depending on which message is selected. Open an older message, then close it to return to the same list. On iPhone, tap the contact icon beside the subject. On Android, open **More actions** and choose **Contact**.

Press Command+K on Mac or Ctrl+K on Windows. Type **split** for the reading pane, **left sidebar** for mailboxes or **right sidebar** for contact details. Press Return to apply the selected command.

Use Command+B and Command+period on Mac or Ctrl+B and Ctrl+period on Windows to toggle the left and right sidebars. In a smaller Mac split view the mailbox names collapse to icons. Hover over an icon to see its name and shortcut. The contact panel can open over the list when there is too little room beside it.

Try these shortcuts from the inbox.

1. Press J and K to navigate, E to archive and Z to undo. Open commands with Command+K on Mac or Ctrl+K on Windows.
2. Press / to search all accounts for `filing renewal`. The newsletter still appears. Clear the search and return to the inbox.
3. Search for `800`. Open **Revised quote for the print run** and find the matching price above the USD 650 correction. On Mac, press Option+Command+Down to jump to the latest message. Press R and check the Work address. On Mac, type below the message or press Shift+Command+E to expand or collapse the editor.
4. Choose **Show original** (Shift+Command+O on Mac, Ctrl+Shift+O on Windows) to check the price or save `print-quote.txt`. Saving the file leaves it out of the reply. **Review conversation** on Mac and **Show conversation** on Windows show earlier messages on this device.
5. Close the saved reply. The thread shows **Draft**. Press R again to continue. If you changed recipients, choose whether to keep that draft or start another reply.
   When there are [multiple drafts](gallery.md#saved-drafts), choose one by its text and recipients. Check the sending address, To, Cc and Bcc before editing.
6. On Mac, use **Send later** (Option+Command+S) to pick a time, then **Remind me** (Option+Command+R) to set a follow-up for after that time. Both settings stay with the draft until you choose **Schedule sample**. Press R again and choose **Open Outbox** to find and cancel the scheduled reply.
7. Open **Follow-ups** on Mac or Windows. Find **Delivery window for proofs** in Work. Move the reminder to a different time or mark it done. Press Z to undo.
8. Enable local templates for Work. Try a suggestion and open the linked source. Applying it changes only the draft.

## Connect a mailbox

Use the ordinary development build to connect a compatible IMAP or POP3 mailbox. On Mac, after building the Rust library, run `scripts/build-apple.sh macos Release` and open `target/apple-Release/Build/Products/Release/Spoke.app`. Choose **Open saved mail** and **Add IMAP or POP3 account**. Use an app password and check the incoming and outgoing server names against your provider’s instructions. Both connections require TLS. See [server suggestions and custom ports](mail-servers.md), [sign-in help](support.md#sign-in) and the [verification matrix](verification.md) before connecting.

Gmail and Outlook use Google or Microsoft sign-in. The project still needs [provider registrations](registration.md). The manual form rejects those providers’ servers.

## iOS

The iOS build requires Xcode, XcodeGen and the matching Rust target. For a simulator, run `rustup target add aarch64-apple-ios-sim`, `scripts/build-rust.sh simulator` and `scripts/build-apple.sh simulator Release`. Install the resulting `target/apple-Release/Build/Products/Release-iphonesimulator/Spoke.app` on an Apple silicon simulator. For an unsigned device build use `aarch64-apple-ios` and replace both script arguments with `ios`. A physical installation requires signing. See [Apple identity](../native/apple/Identity.md).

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

On Mac, run `scripts/test-swift.sh debug` against the debug library. Build the Mac release library before `scripts/build-apple.sh test Debug`. On a .NET 11 host, run the [managed binding checks](../native/windows/README.md). The Android instrumentation tests need a matching emulator or test device. To check recovery after a process exits, run `cargo test --locked -p spoke-store --test recovery` with synthetic mail.

For focused Mac tests and an isolated sample build, use the [UI edit and test loop](#ui-edit-and-test-loop). If simultaneous source edits and compilation leave stale Swift objects or layout failures, stop builds using the same DerivedData directory, remove only `target/apple-Debug` from the repository root, then rerun the test.

For iPhone tests, first run `scripts/build-rust.sh simulator`. Choose an installed iPhone in Xcode’s Devices and Simulators window and copy its identifier. Run `SPOKE_SIMULATOR_ID=<identifier> scripts/build-apple.sh test-simulator Debug` with that identifier. These tests use a separate host app, temporary mailboxes and synthetic credentials. They exercise native commands and database recovery without signing in.

The [CI jobs](../.github/workflows/ci.yml) check the Rust workspace and build the four native clients without real accounts. The [performance guide](benchmark.md) covers engine timing and separate native frame measurements on 50,000 messages.

## Project layout

- [Model](../crates/model/src/lib.rs), [encrypted mailboxes](../crates/store/src/lib.rs), [provider adapters](../crates/sync/README.md) and [application commands](../crates/core/src/request.rs).
- [Native interface](bindings.md), [writing assistance](../crates/ai/README.md) and [opt-in MCP connector](../crates/handoff/README.md).
- [Privacy](privacy.md), [support](support.md), [account registration](registration.md) and [security reporting](../SECURITY.md).
- [Interface design](../DESIGN.md) and [research](research.md).
- [Apache License 2.0](../LICENSE). [Third-party notices](notices.md) accompany the apps.
