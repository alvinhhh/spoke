# Spoke for Android

Jetpack Compose client for Android 9 and later. The default build has no registered OAuth clients. **Try sample inbox** uses a separate Rust store with two synthetic mailboxes. It requires the native library. Sample sends are simulations.

## Build

Use a JDK 21 installation and an Android SDK with platform 36 and build-tools 36.0.0 already installed. On macOS with Homebrew, run these commands from the repository root.

```sh
export JAVA_HOME=/opt/homebrew/opt/openjdk@21
export ANDROID_HOME="$HOME/Library/Android/sdk"
cd native/android
./gradlew :app:testDebugUnitTest :app:lintDebug :app:assembleDebug :app:assembleDebugAndroidTest
```

The POSIX bootstrap downloads Gradle 8.13 and checks its SHA-256 before extraction. It requires curl, shasum and unzip. Gradle resolves AGP 8.13.2, Kotlin 2.2.21 and the Android dependencies from Google, Maven Central and the plugin portal. Microsoft's public Duo feed is restricted to MSAL's display-mask dependency. SDK auto-download is disabled.

The preceding commands also work for Kotlin-only checks. A successful assembly alone does **not** verify the presence of the Rust engine.

1. Build the shared Android library for the `aarch64-linux-android` release target using the workspace's Rust build. It must export the four JNI functions in [the binding contract](../../docs/bindings.md).
2. Leave the output at `target/aarch64-linux-android/release/libspoke.so` relative to the repository root. Gradle copies this into the generated JNI source directory. An explicit `app/src/main/jniLibs/arm64-v8a/libspoke.so` under this module takes precedence. Remove stale staged copies before changing Rust builds.
3. Run the packaging check, which rebuilds the debug APK and verifies the ARM64 ELF header in the ZIP. This checks presence and ABI. Instrumentation exercises the symbols and JSON contract.

```sh
./gradlew :app:verifyDebugNative
```

On an isolated ARM64 Android test device or emulator, use Android Studio's **Run** for the app and the instrumentation class, or the following Gradle tasks. Choose a fresh test profile with no connected mailboxes. Instrumentation uses an ephemeral random key and a unique cache directory and removes that directory on completion.

```sh
./gradlew :app:installDebug
./gradlew :app:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=org.spoke.mail.SampleSmokeTest
```

Launch **Spoke** from the device launcher. The package is `org.spoke.mail` and the launch activity is `.MainActivity`. Debug artifacts appear under `app/build/outputs/apk/debug/` and `app/build/outputs/apk/androidTest/debug/`. JVM and lint reports appear under `app/build/reports/`. For a production build, supply a matching native library and registered signing identity. The repository provides no release signing credentials.

## Checks

- Host tests use a fake JNI bridge. They exercise JSON field names, Unicode and opaque identifiers, revision and account boundaries, cancellation, concurrent refresh and edits, shutdown, suggestion payloads and error redaction.
- `SampleSmokeTest` uses the packaged JNI engine. It checks the first page and thread order, corrected quote, renewal across accounts, archive and undo, receiving identity, saved draft after reopening, and cancellation of a queued simulation.
- For a UI pass, open **Try sample inbox**, select the work quote, then **Reply**. Verify **From**, edit the message, leave the composer and reopen **Menu → Drafts** after a restart. Test local suggestion consent, review a source and dismiss without replacing the body. Archive using a swipe and undo. Repeat with the checkbox and **Actions**. Set each swipe to **Off** in **Preferences**. Check large text, TalkBack, dark theme and reduced animation settings.
- With a registered test build, test each provider's denial, cancellation, revoked grant and reconnect with a different account. Check a query change and an account switch during a delayed search. Use synthetic test mail only. Live sending and external AI are separate checks.

## Provider registration for maintainers

Use public native registrations for the exact package and signing certificate of each build. Keep signing keys and confidential client secrets outside this module. Set the following Gradle properties in a private build environment or pass them with `-P`. Omission disables the corresponding option. Users of a registered build need no developer configuration.

| Property | Value |
| --- | --- |
| `spoke.googleRegistered` | `true` only after registering Android package `org.spoke.mail` with its signing SHA-1 and enabling Gmail API access |
| `spoke.microsoftClientId` | Public Microsoft Entra application UUID for personal and organizational accounts |
| `spoke.microsoftSignature` | Raw standard Base64 SHA-1 of the Android signing certificate, including trailing `=`. Do not URL-encode this property. |

Google uses [AuthorizationClient](https://developer.android.com/identity/authorization) through Google Play services, with the account picker and [gmail.modify](https://developers.google.com/workspace/gmail/api/auth/scopes). No desktop client, embedded login window or server authorization code is used. Silent requests select the previously verified Google email. Removal clears the app's cached Google access token when available. It does not revoke the user's Google grant or remove the Android system account.

For Microsoft, configure the Android redirect URI **msauth://org.spoke.mail/&lt;URL-encoded signature&gt;**. The manifest receives the decoded path and the [MSAL configuration](https://learn.microsoft.com/en-us/entra/msal/android/msal-configuration) receives the encoded URI. MSAL runs in multiple-account browser mode, without a broker. Requested Graph permissions are Mail.ReadWrite, Mail.Send, and [User.Read for the signed-in profile](https://learn.microsoft.com/en-us/graph/api/user-get). MSAL manages protocol scopes and its own token cache. The client stores the MSAL account identifier encrypted, uses it for silent acquisition and removes only that identity from MSAL on account removal. Reconnect supplies the previously verified Rust account ID as `expectedId`.

Production registrations, restricted-scope approval, tenant policy, release signing and device callback verification are external prerequisites for distribution.

## Data and scheduling

- Android Keystore protects an AES-GCM wrapping key per store. Separate random 32-byte database keys, provider bindings and saved searches live under the app's no-backup directory. Failure to decrypt an existing key stops opening that store. Backup and transfer are disabled. The client does not persist bearer tokens in its own preferences, logs or WorkManager data.
- An application-scoped engine per store serves both UI and WorkManager. A mutex serializes edits. A separate mutex serializes bounded sync work. Read calls run on a limited IO dispatcher. A canceled coroutine requests JNI cancellation and drops late answers. Shutdown waits for outstanding calls. The process holds shared handles for its lifetime.
- Local search is debounced. **Search provider** or **Search connected providers** requests a remote merge for the current query. Search syntax and coverage come from Rust. Saved searches are scoped to the active store and cleared on real account removal. Message bodies are displayed as selectable plain text. No HTML, scripts or remote image requests are rendered. The Android document picker handles attachment import and export. Input is capped at 8 MB per file.
- Draft edits increment revision and debounce saves for 240 ms. Leaving the app requests an immediate save. Force termination before the save commits can lose the last edit. The send confirmation displays sender, recipients and files. Only queued items offer cancellation. Uncertain deliveries direct the user to check Sent. The Rust engine owns send availability, scheduling, reconciliation, snooze and follow-up rules.
- WorkManager passes wake-ups for queued sends, reminders and snoozes to the engine, alongside a 30-minute periodic request. The foreground refresh runs up to three sync pages per mailbox. The background worker requests one. Android can defer work under battery restrictions or while offline. No exact alarms or notification permissions are requested.
- Local AI requires an explicit per-mailbox action. Draft proposals appear separately and replace only the body after review. The suggestion request strips attachment data. Editing cancels pending suggestions. Available generation, source evidence and summary quality depend on the shared engine. The Android client has no cloud-model or desktop CLI integration.
