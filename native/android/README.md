# Spoke for Android

Jetpack Compose client for Android 9 and later. Mail, search, sending and suggestions come from the shared Rust engine through [the binding contract](../../docs/bindings.md). Enter your email address and choose **Continue**. Spoke looks up the domain on this device. For a custom domain, choose the service that hosts the mailbox or **Use IMAP or POP3** to enter server settings. If that’s the only option, Spoke opens the settings directly. To connect another address, use **Add account** in Settings.

Tap **More → Commands** in a mailbox or conversation, or press **Ctrl K**. Use **Enter** to open a conversation and **Enter** again to reply. **E** marks it Done. Use **S** to star it and **U** to switch between read and unread. **H** snoozes, **V** moves and **L** opens Labels. In the inbox, select a conversation with **J** or **K** first. **G** then **E** opens Done, **G** then **D** opens Drafts and **G** then **L** opens Outbox.

On upgrade, Spoke ignores the former sample selection, cancels its periodic work and withdraws its alerts. It leaves the old store and keys untouched. Pending sample jobs exit without opening either store.

## Build

Use JDK 21 and an installed Android SDK with platform 36 and build-tools 36.0.0. On macOS with Homebrew:

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21
export ANDROID_HOME="$HOME/Library/Android/sdk"
```

### UI development

For Kotlin/Compose-only edits, run the affected host test from `native/android`, then edit and repeat:

```sh
./gradlew :app:testDebugUnitTest --tests org.spoke.mail.ContactsScreenTest
```

`ContactsScreenTest` exercises Compose layout and input under Robolectric with `TestApp` and `FakeEngine`; it needs neither a device nor a Rust library. Replace the class name with the relevant test. Add `--offline` once the wrapper, dependencies and Robolectric runtime are cached.

Rebuild Rust before checking the packaged engine whenever Rust code, JNI or the binding contract changes: run `scripts/build-rust.sh android` from the repository root (requires cargo-ndk and NDK 28.2.13676358). Compose layout, copy and styling changes can reuse the existing library. For a debug APK check, run `./gradlew :app:verifyDebugNative`; it depends on `assembleDebug` and checks the packaged native libraries. Host tests alone do not verify the packaged engine or device behavior.

### Native packaging and release checks

Use the full checks below before release. `verifyReleaseNative` builds both release formats through `assembleRelease` and `bundleRelease`.

1. Build the engine for the `aarch64-linux-android` release target from the current source, and leave it at `target/aarch64-linux-android/release/libspoke.so` in the repository root. An older library answers `invalid` to operations it does not know, which this app shows as failed drafts, deliveries or suggestions. A library staged at `app/src/main/jniLibs/arm64-v8a/libspoke.so` takes precedence, so remove a stale one.
2. Run the checks and builds from `native/android`:

```sh
./gradlew :app:verifyDebugNative :app:testDebugUnitTest :app:lintDebug :app:assembleDebugAndroidTest :app:verifyReleaseNative
```

`verifyDebugNative` fails unless the debug APK contains an ARM64 ELF library and nothing for other ABIs. The engine is built for `arm64-v8a` only, so other devices refuse the APK. The JVM tests can run without an engine. `verifyReleaseNative` checks both the unsigned APK and the Android App Bundle. These checks reject test libraries and verify the 16 KiB alignment of every native library, following the [Android page size guide](https://developer.android.com/guide/practices/page-sizes). The base build copies [notices/android/ThirdPartyNotices.txt](../../notices/android/ThirdPartyNotices.txt) into the app's assets and stops if it is missing. People open it from **Settings > Open-source licenses**. The Gradle wrapper script downloads Gradle 8.13 and checks its SHA-256. It needs curl, shasum and unzip. Dependencies come from Google, Maven Central and the plugin portal.

APKs are written to `app/build/outputs/apk/`, bundles to `app/build/outputs/bundle/` and test and lint reports to `app/build/reports/`. Gradle's release builds are unsigned. To sign one for download, see [Direct-download APK](#direct-download-apk).

## On-device writing

The default app has no inference runtime. To add the CPU writer on 64-bit ARM devices with Android 10 or later, use the same release mail engine as above. Run these commands from the repository root with Python 3, curl and NDK 28.2.13676358 installed.

```sh
python3 -B scripts/android_writer.py --fetch
cd native/android
./gradlew -Pspoke.writer=true :app:verifyDebugNative :app:assembleDebugAndroidTest \
  :app:testDebugUnitTest :app:lintDebug :app:verifyReleaseNative
"$ANDROID_HOME/build-tools/36.0.0/zipalign" -c -P 16 4 app/build/outputs/apk/release/app-release-unsigned.apk
cd ../..
python3 -B scripts/notices.py check --app android --release \
  --built android=native/android/app/build/outputs/apk/release/app-release-unsigned.apk \
  --built android=native/android/app/build/outputs/bundle/release/app-release.aab
```

The build verifies the [LiteRT-LM 0.21.0](https://github.com/google-ai-edge/LiteRT-LM/releases/tag/v0.21.0) archive, compiles the JNI wrapper and appends the runtime's licenses. With Gradle dependencies cached, add `--offline` to reuse the verified archive. The APK and bundle paths are the same for both builds. Keep the outputs separate. The benchmark and callback builds omit the writer.

Install the debug APK and follow [the model setup instructions](../../docs/device-model.md#android). No weights are packaged or downloaded on launch. The in-app download requires Android 14 or later. The system file picker also works on Android 10–13. Allow room for a complete second copy during replacement and another 256 MiB of free storage. A file's size and format alone cannot establish that the model is trustworthy or fits in memory.

## Checks

JVM tests need neither a device nor the engine. `FakeEngine` keeps the mail from [fixtures](../../fixtures) in memory and follows the binding contract. On a device, only instrumentation supplies synthetic mail. The [inbox benchmark](../../docs/android-benchmark.md) injects its prepared engine into the separate benchmark package for that run without saving a mailbox preference.

| Test | Covers |
| --- | --- |
| `EngineTest` | JSON fields, account and revision checks, cancellation, shutdown, errors without message content |
| `AuthorizationTest` | Rejected, late and interrupted sign-ins, app passwords, cleanup that survives a restart, provider errors |
| `StoreUpgradeTest`, `WelcomeScreenTest` | Legacy store selection, provider availability, keyboard navigation and large text |
| `SetupTest` | Known and unknown mail servers, addresses that need another sign-in, failed connections, signing in again |
| `GoogleTest` | Exact scopes, partial consent, refused tokens, addresses that are gone |
| `MicrosoftTest` | Sign-in screens without MSAL's `display-mask`, a stub for Surface Duo that states no license and is left out of the build |
| `SyncTest` | Foreground sync, pauses after failures and rate limits, background passes |
| `EditorTest` | Saving, files, applying and canceling suggestions, sending |
| `MailboxTest` | Lists, selection, search, drafts, outbox, removal, back navigation |
| `RulesTest` | File limits, addresses, dates, comparisons, contrast of every palette |
| `ScreenTest` | The real activity under Robolectric: touches, accessibility actions, rotation, large text, touch sizes, wide windows |

`SampleSmokeTest` and `RecoverySmokeTest` run the packaged engine on an ARM64 device or emulator. Each test uses its own key and temporary folder. They reopen encrypted mail, check that sender identities, saved searches and reminder alerts stay with each account, and reject an outdated suggested reply. `VaultTest` stores synthetic app passwords under a real Keystore key. Use a test profile without connected mailboxes:

```sh
./gradlew :app:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=org.spoke.mail.SampleSmokeTest,org.spoke.mail.RecoverySmokeTest,org.spoke.mail.VaultTest
```

On Linux with KVM, install the Android emulator and the API 35 x86_64 default system image. The [Gradle-managed device](https://developer.android.com/studio/test/managed-devices) opens Spoke with an empty profile, enters mail servers and recreates the activity. Switching addresses must clear the previous servers. It also kills a test process with the store open, recovers a draft and a scheduled reply, and checks that retrying cannot queue a duplicate. A separate test checks that WorkManager queues one network job per deadline and cancels it before it runs. The debug app uses `org.spoke.mail.devicecheck`, has no provider registrations and writes to `app/build/emulator`.

```sh
rustup target add x86_64-linux-android
../../scripts/build-rust.sh android-emulator
./gradlew -Pspoke.emulatorTests=true :app:pixelApi35DebugAndroidTest \
  -Pandroid.testoptions.manageddevices.emulator.gpu=swiftshader_indirect \
  -Pandroid.testInstrumentationRunnerArguments.class=org.spoke.mail.SampleSmokeTest,org.spoke.mail.RecoverySmokeTest,org.spoke.mail.RecoveryProcessTest,org.spoke.mail.VaultTest,org.spoke.mail.FirstRunTest
```

On an ARM64 emulator, use the same isolated test package with the ARM64 engine. Connect only the test emulator before running the suite.

```sh
../../scripts/build-rust.sh android
./gradlew -Pspoke.emulatorTests=true -Pspoke.emulatorAbi=arm64-v8a :app:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=org.spoke.mail.SampleSmokeTest,org.spoke.mail.RecoverySmokeTest,org.spoke.mail.RecoveryProcessTest,org.spoke.mail.VaultTest,org.spoke.mail.FirstRunTest
```

`SampleSmokeTest.translationReviewChecksThePriceAndDayAgainAfterEdits` uses a supplied translation to check the packaged engine and the Android client. It drops a price while retaining a quantity, changes a weekday and restores both details. The test checks the edited draft and the empty Outbox. It needs no model or network.

With the writer build, include both `org.spoke.mail.IsolatedWriterTest` and `org.spoke.mail.SampleSmokeTest` in the instrumentation class list. `IsolatedWriterTest` checks missing and invalid input, process separation and idle cancellation. Model generation, cancellation during inference and the corrected-quote workflow are skipped unless `spokeTestModel=1` is set. Place the [exact test model](../../docs/device-model.md#android) at `no_backup/spoke-test.litertlm` in the debug app's private directory and run the following command.

```sh
./gradlew -Pspoke.writer=true :app:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=org.spoke.mail.IsolatedWriterTest,org.spoke.mail.SampleSmokeTest \
  -Pandroid.testInstrumentationRunnerArguments.spokeTestModel=1
```

`IsolatedWriterTest.writesAShortEmail` and `cancelEndsARunningGeneration` exercise real CPU generation and cancellation. `SampleSmokeTest.approvedModelWritesAReviewableReplyFromTheCorrectedQuote` uses the real isolated CPU writer against synthetic mail, checks USD 650 replaces USD 800, and checks review and an edited reply without saving or queueing mail. The corrected-quote test uses its own model store and does not overwrite the installed model. These tests read the supplied local model without downloading weights; a missing or incomplete model fails when the flag is enabled.

Separately, `SampleSmokeTest.pinnedModelDownloadDoesNotGrantMailboxAccess` needs `-Pandroid.testInstrumentationRunnerArguments.spokeTestDownload=1` and Android 14 or later. It downloads 331 MiB from Hugging Face, checks the complete digest and verifies that the installation enables neither sample mailbox, then removes its own copy. It requires network access and does not exercise generation. It is skipped by the command above.

By hand, check what these tests cannot see: TalkBack order, scrolling, swipes with haptics, predictive back, the keyboard over the composer, the file picker, and contrast and text size settings. A registered build also needs denial, cancellation, a revoked grant and a reconnect with another account for each provider. Use test mailboxes only.

## Screens

- The heading opens every account, with its full address, and every mailbox. Large windows show the list beside the thread from 840 dp.
- Mail, drafts and the outbox share one row (`Entry` in `Common.kt`). Text starts 24 dp from the edge, and the unread dot hangs in the margin before it. From 1.5 times text size, the time and mailbox move to a line of their own.
- Choose **More → Message preview** from the inbox or **Settings → Message preview**. New installs show one line. Spoke keeps any preview length you chose, including **None**. Search results still show the matching excerpt.
- A red dot and heavier type mark unread mail. The mailbox name identifies the account even with color turned off.
- Text runs in the direction of its own script, whatever the device language is. `Rest` still places it at the start of the line, so a Hebrew subject begins under an English sender.
- Every gesture has a visible control and an accessibility action. Swipes can be changed or turned off in Settings.
- Screen code takes colors, text styles and shapes from `Theme.kt`. `RulesTest` checks that new colors stay readable, also at the system's high contrast setting.

## IMAP and POP3

Enter the email address and choose **Continue**. If Spoke asks for a provider, choose **Use IMAP or POP3**. To add another mailbox, choose **Add account** in Settings.

- Google and Microsoft addresses go on to their own sign-in. Services without IMAP or POP3 get an explanation.
- Servers that are not known are typed in, with a choice between IMAP and POP3.
- The last page shows both servers with port and encryption, and takes the app password. By default both servers receive it. **Use a different password for sending** lets you enter an outgoing app password. Each server receives only its own password. **Connect** signs in at both before the engine stores the mailbox.

The shared password or both separate passwords are encrypted in one credential record under the mailbox's ID once both servers have accepted them. Neither password is part of saved window state or a log, and no other sign-in stands in for them. A credential record that belongs to no mailbox is deleted after a removal, at the next start and in background work.

If a server refuses a password, the engine stops signing in by itself, because repeated failures can lock an account. The inbox then offers **Sign in again**, which shows the stored servers and takes replacement passwords or tries the saved credentials. A mailbox belongs to its servers and user names. To change them, remove it and add it again.

To verify reconnect, connect a test mailbox with separate incoming and SMTP app passwords, then restart the app. In Settings, choose **Sign in again** for that mailbox, leave the password field empty and **Use a different password for sending** off, then choose **Connect** to retry both saved credentials. Check that mail refreshes. Spoke checks both server sign-ins without sending a message. Repeat with a shared-password test mailbox. Record only the result and any error code, without copying passwords or credential records into logs.

Drafts of these mailboxes stay on this device. So do all changes in a POP3 mailbox. Search covers only downloaded mail. An IMAP label is a keyword without spaces or accents, and the label dialog says so. Mail servers need not keep a copy in Sent, so the outbox does not send people there to check an unconfirmed message.

## Provider registration for maintainers

Register public native clients for the exact package and signing certificate of each build. Keep signing keys and client secrets outside this module. Set these Gradle properties in a private build environment or pass them with `-P`. Leaving one out hides that provider.

| Property | Value |
| --- | --- |
| `spoke.googleRegistered` | `true` only after registering Android package `org.spoke.mail` with its signing SHA-1 and enabling Gmail API access |
| `spoke.microsoftClientId` | Public Microsoft Entra application UUID for personal and organizational accounts |
| `spoke.microsoftSignature` | Raw standard Base64 SHA-1 of the Android signing certificate, including trailing `=`. Do not URL-encode this property. |

Google uses [AuthorizationClient](https://developer.android.com/identity/authorization) through Google Play services. There is no desktop client, embedded login window or server authorization code.

- It requests [gmail.modify](https://developers.google.com/workspace/gmail/api/auth/scopes), `openid` and `email`, and no profile or contacts access. The app requires only mail access in Google's answer.
- `openid` and `email` are Google's [standard pair](https://developers.google.com/identity/openid-connect/openid-connect) for identifying an account. With them the engine reads the permanent ID (`sub`) from UserInfo, because an address can pass to someone else. It refuses a token without one, and takes the address from Gmail.
- A new mailbox opens the account picker. Later requests name the mailbox's address. If signing in again fails with that address, the picker opens and the engine checks the chosen account.
- A token that is refused is cleared from the cache, so the next request gets another one.

For Microsoft, configure the Android redirect URI **msauth://org.spoke.mail/&lt;URL-encoded signature&gt;**. The manifest receives the decoded path and the [MSAL configuration](https://learn.microsoft.com/en-us/entra/msal/android/msal-configuration) the encoded URI. MSAL runs in multiple-account browser mode, without a broker. The requested Graph permissions are Mail.ReadWrite, Mail.Send and [User.Read for the signed-in profile](https://learn.microsoft.com/en-us/graph/api/user-get).

MSAL stores a sign-in before Spoke can judge it. Spoke therefore records an encrypted cleanup note first, and clears every stored sign-in that belongs to no mailbox when the attempt ends, at the next start and in background work. Removing a Google account works the same way. It clears tokens on this device. It does not revoke the grant at the provider.

Production registrations, restricted-scope approval, tenant policy, release signing and checks of the device callback are prerequisites for distribution.

## Direct-download APK

`scripts/package-android.sh` packages the arm64 release APK without prompts. Use Python 3.11 or later. Building and verifying need no signing key. Only `sign` opens a release keystore. The version comes from `versionName` and `versionCode` in `app/build.gradle.kts`, currently 1.0.2 and 10002. Raise both for each release. The script needs `ANDROID_HOME`, `JAVA_HOME` for JDK 21, Python 3 and, unless the engine is reused, the Rust tools described under [Build](#build).

Run it from the repository root. First build with the public values registered for the release certificate:

```sh
export SPOKE_MICROSOFT_CLIENT_ID="<Microsoft client ID>"
export SPOKE_ANDROID_MICROSOFT_SIGNATURE="<Base64 SHA-1 registered with Microsoft>"
export SPOKE_ANDROID_GOOGLE_SHA1="<SHA-1 fingerprint registered with Google>"
scripts/package-android.sh build registered --with-writer
```

This builds the engine, runs `verifyReleaseNative` with `spoke.distribution=true` and writes `dist/android/Spoke-1.0.2-android-arm64-registered-unsigned.apk`. `--reuse-engine` packages the existing library in `target` instead, so use it only when that library is current. `--offline` applies to Gradle. The `--with-writer` option includes the isolated CPU writer and its licenses. It does not include model weights. Omit the flag for a smaller build without the writer. Use separate output folders for the two builds.

Signing and verification check that the compiled writer setting matches the isolated service and its libraries. For a build with the writer, cache the pinned runtime on each machine that signs or verifies the APK with `python3 scripts/android_writer.py --fetch`. The checks use the cached archive to verify the runtime and notices.

Then sign, on another machine if the key is kept there:

```sh
export SPOKE_ANDROID_GOOGLE_SHA1="<SHA-1 fingerprint registered with Google>"
export SPOKE_ANDROID_KEYSTORE="<path outside the repository>"
export SPOKE_ANDROID_KEY_ALIAS="<alias>"
export SPOKE_ANDROID_KEYSTORE_PASSWORD_FILE="<path outside the repository>"
scripts/package-android.sh sign dist/android/Spoke-1.0.2-android-arm64-registered-unsigned.apk
scripts/package-android.sh verify dist/android/Spoke-1.0.2-android-arm64.apk
```

The password file holds the password on one line. Set `SPOKE_ANDROID_KEY_PASSWORD_FILE` as well if the key has its own password. The keystore and password files must be readable only by you. Passwords are never arguments, and the script prints neither them nor the paths or alias.

`sign` already runs the same checks as `verify`. They read the APK itself and stop unless it is an aligned, arm64-only release build with one signer, and the signing certificate matches the supplied Google fingerprint and the Microsoft callback in the app. Verify those values in both provider consoles separately. The script refuses to overwrite an APK or its checksum. Each APK gets a `.sha256` file. `SPOKE_ANDROID_OUTPUT` changes the folder.

These are local checks. They cannot tell whether Google and Microsoft hold the same values, so complete the [live checks](../../docs/registration.md#live-checks) with the signed APK. Create the release key yourself and back it up. Without it, installed copies cannot be updated.

### Verify an update

Compare the signed APK with the previous public download. Both signatures must match the registered key. The new APK must have a higher version code. Only the new APK is checked against the current writer runtime and notices. For [in-app updates](../../docs/updates.md), `--update-version` also checks the version inside the new APK and requires direct update support.

    scripts/package-android.sh verify dist/android/Spoke-1.0.3-android-arm64.apk --previous dist/android/Spoke-1.0.2-android-arm64.apk --update-version 1.0.3

### IMAP and POP3 test build

To test release packaging before the registrations or release key exist, unset the three registration variables and run:

```sh
scripts/package-android.sh build imap-pop
scripts/package-android.sh test-sign dist/android/Spoke-1.0.2-android-arm64-imap-pop-unsigned.apk
scripts/package-android.sh verify-test dist/android/Spoke-1.0.2-android-arm64-imap-pop-test.apk
```

`Spoke-1.0.2-android-arm64-imap-pop-test.apk` offers no Google or Microsoft sign-in. It installs separately as `org.spoke.mail.imaptest`. Each test signing uses a throwaway key. Uninstall only the test package before installing another copy. Use synthetic accounts because uninstalling deletes its data. The release verifier refuses this package.

Run `python3 -B scripts/test_package_android.py` to exercise signing and updates with synthetic APKs and temporary keys. This command requires JDK 21, Android platform 36, and Build Tools 36.0.0.

## Data and scheduling

- Android Keystore protects an AES-GCM wrapping key per store. The random 32-byte database key, the Microsoft account identifiers, app passwords and the cleanup note are encrypted in the app's no-backup folder. If an existing key cannot be read, the store does not open and nothing is replaced. Backup and device transfer are off. Spoke does not store or log bearer tokens.
- Each store has one engine per process, shared by windows and WorkManager. Changes run one at a time. Reads run beside them. Canceling a coroutine cancels its engine call.
- While a window is visible, Spoke checks Outlook 15 seconds after a completed sync and other mailboxes after a minute. It checks again when the app returns to the foreground or the network reconnects. Due sends take priority. A long import yields to other mailboxes that are ready to sync. Failures back off for up to five minutes. A provider can require a longer wait.
- Spoke requests a network-connected WorkManager job for each scheduled time and a periodic check every 30 minutes. Reopening the store restores pending delivery jobs. WorkManager asks a visible window to sync. Otherwise it checks due mail first, with one `sync` per message, and calls `backgroundSync` once per mailbox. That call fetches several pages, inbox first, because Outlook is synced folder by folder. IMAP and POP3 mailboxes use `syncStandard` for both. Android can delay delivery past the scheduled time.
- **Follow-up alerts** are optional for each mailbox. Android 13 or later asks for notification access when you enable alerts. An opted-in connected mailbox gets a local reminder check about every 30 minutes while the app is closed. Android can delay it. [Timing and privacy](../../docs/notifications.md#follow-up-alerts).
- Drafts are saved 240 ms after typing stops, or 1.5 seconds when they carry more than about 750 KB of files, and at once when leaving. Files are part of the draft and share one total: 24 MB, or 2 MB from a connected Microsoft account.
- A draft that is missing at the provider may have been sent or deleted on another device. It stays editable here, sending it asks first, and only **Upload again** creates a new copy.
- In **Email display**, each account has separate switches for formatted mail and [remote images](../../docs/privacy.md#remote-content-and-read-receipts). Both start on. You can turn either off and allow individual senders. Junk and Trash always ask before loading remote pictures.
- Swipe a conversation in the direction assigned to Done. Release past the threshold to file it, or slide back to cancel. The reader’s More menu and accessibility actions also offer Done.
- Suggestions are off until someone turns them on for a mailbox. A suggestion appears beside the draft and names the messages it came from. The engine checks it against the current draft and thread, then replaces the text and saves the result in one step. A suggestion that no longer fits cannot be used.
