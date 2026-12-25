# Testing browser return on mobile

[ChatGPT plan sign-in](https://developers.openai.com/siwc/token-sharing-open-source/sign-in) returns through the system browser to an HTTP listener on the device. Spoke keeps this route disabled in the mobile mail clients. A successful loopback check establishes only that one browser request reached a listener. It does not establish identity, consent, plan access, model availability or permission to process real mail.

The test app has its own application ID, `org.spoke.mail.probe`. It uses the production loopback receiver with a fresh random state and fixed test values. It binds to `127.0.0.1` on a temporary port for at most 90 seconds. The only URL it opens goes to that port and ends in `/auth/callback` with synthetic parameters. No authorization or token endpoint is contacted. The test engine refuses all mail operations and opens no mail database. The app needs no mail account, subscription or provider key. Use a test browser profile, which can retain the local URL in history.

## Build

Use the [development prerequisites](../README.md). Run from the repository root without OAuth settings. The tests build into separate directories.

```sh
cargo test --locked -p spoke-plan -p spoke-bridge --features spoke-bridge/callback-probe -- probe

SPOKE_CALLBACK_PROBE=1 scripts/build-rust.sh simulator
SPOKE_CALLBACK_PROBE=1 scripts/build-apple.sh simulator Release

SPOKE_CALLBACK_PROBE=1 scripts/build-rust.sh android
(cd native/android && ./gradlew -Pspoke.probe=true :app:verifyProbeNative)
```

On Apple Silicon, install `target/apple-probe-Release/Build/Products/Release-iphonesimulator/Spoke.app` on an iOS simulator. Install `native/android/app/build/outputs/apk/probe/app-probe.apk` on an arm64 Android test device. For an iPhone, use `ios` in both Apple commands to build the unsigned app, then provision and sign the isolated test bundle for that device. Do not sign it for distribution.

## Run

1. Open **Spoke Callback** and select **Test browser return**.
2. Check that the system browser displays **Return to Spoke**. Switch back to the test app. If the listener had to wait for the app to resume, keep that timing separate from receipt on the first check.
3. Try a second run with the browser left open, then return. Repeat with cancellation, a different default browser and the device locked. Record the result and OS version. Omit the URL and state from the report.
4. A suspended or terminated app can miss the request. Keep phone sign-in unavailable if a return cannot be completed reliably.

## Evidence and remaining checks

On 24 December 2026, an iPhone 17 Pro simulator running iOS 26.3 with Safari and an Android API 36 arm64 emulator with the external Chromium WebView Shell both received the synthetic callback by the first check after returning. The Android test opened a separate browser activity. The test APK declared one activity and only the Internet permission. Neither test used a physical phone.

Before enabling this route, test the actual provider flow with permission on signed physical devices in supported browsers. Verify the saved identity, separate plan-use grant, denial, expiration, cancellation, process interruption, usage limits, model access and grant revocation. Keep the desktop CLI on the desktop. [Device models](device-model.md) and [optional pairing](pairing.md) have their own availability and consent checks.
