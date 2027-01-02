# Updates and release notes

If you installed [v1.0.2](https://github.com/alvinhhh/spoke/releases/tag/v1.0.2) or earlier, install the first version with automatic updates from [Spoke’s downloads](https://spoke.alvinhua.ng/#downloads) once. The Mac app in v1.0.2 says 1.0.0, build 4. Keep the same operating system account and update in place. There’s no need to sign out, remove the app or clear data.

## Check for updates

- **Mac** — Choose **Spoke → Check for Updates**. Use **Settings → General** to change automatic checks or installation on quit. Install Spoke in Applications before updating. A ready update can wait for the next normal quit. To install it sooner, choose **Restart to Update**.
- **Windows** — Open **Settings → About → Updates and what’s new**. Review the release notes and the Microsoft component terms before downloading. **Restart to update** closes Spoke and opens Setup. If you choose **Later**, Spoke can reuse the download for a day after checking it against the current signed release. Windows may ask you to confirm an unknown publisher. The EXE has no Microsoft Authenticode signature.
- **Portable Windows** — The same button starts the new version in a separate folder beside the old one. The folder needs write access and enough free space. Open the new copy next time and update any shortcut you made. Both copies use the same mail profile.
- **Android APK** — Open **Settings → About → Spoke**. By default Spoke downloads an available APK on an unmetered connection. Android asks you to approve installation. If prompted, allow installs from Spoke, return to Spoke and tap **Install**. You can turn off downloads separately from checks.
- **iPhone and iPad** — Read **What’s New** in Settings. The App Store handles updates for App Store builds. TestFlight handles beta versions.

Direct builds check for stable releases while Spoke is running, normally every six hours. Turn automatic checks off in the same settings to check manually. **What’s New** uses [release notes](../CHANGELOG.md) included in the app and works offline. GitHub links open in your browser.

Mail, drafts, scheduled messages and the search index stay in the existing profile. Updating does not move a scheduled send to your provider. If Spoke needs to be running to send, reopen it after the update. If a download fails verification, keep using the installed app and check again. Do not uninstall the app to troubleshoot an update.

## Test the update feed

On a Mac, set `SPARKLE_TEST_BIN` to the `bin` folder from the [Sparkle 2.11.2 release](https://github.com/sparkle-project/Sparkle/releases/tag/2.11.2), beside `Sparkle.framework`. Run `python3 -B -m unittest discover -s scripts -p 'test_*.py'`. The Mac checks use a disposable signing key and a local feed. They reject unsigned, altered and mismatched feeds and a damaged ZIP. Sparkle updates a temporary test app after a canceled quit and a simulated draft save. The new version reopens that draft. The tests leave installed copies of Spoke and mailboxes untouched.

With Android SDK 36, build-tools 36.0.0 and a JDK, the same command also tests upgrading from an older signed APK. Run the [mailbox recovery check](../native/windows/README.md#check-the-sources) with the previous and current engines to verify that cached messages, drafts and scheduled mail survive the update.

## Publish a stable update

1. Replace `## Unreleased` at the top of [CHANGELOG.md](../CHANGELOG.md) with a heading such as `## 1.0.3 - 2027-01-03` using the actual release date. List only changes in that release, one plain-text bullet per line. The bridge embeds the dated entries at build time.
2. Set the same version in [Apple project settings](../native/apple/project.yml), [Windows desktop settings](../native/windows/Desktop/Spoke.Desktop.csproj) and [Android build settings](../native/android/app/build.gradle.kts) for the platforms being shipped. Increase the Apple build number and Android version code. Use a new stable tag of the form `v1.0.3`. A draft, prerelease or version suffix is ineligible.
3. Build the [registered packages](registration.md#building-with-client-ids) from the release commit. Use the registered Mac target with Sparkle, the [Windows direct package checks](windows-installation.md#build-and-verify-the-direct-downloads) and the signed [Android APK](../native/android/README.md#direct-download-apk). Keep the notarized DMG for first installs. Package the same version of the stapled Mac app as a ZIP for Sparkle.
4. On the signing Mac, verify the final packages and sign the release metadata. Use Python 3.11+, the [Sparkle 2.11.2 tools](https://github.com/sparkle-project/Sparkle/releases/tag/2.11.2), PowerShell with 7-Zip for Windows and the Android SDK for APK checks. Compare each new Mac or Android build with the last public download for that platform. Use `--previous-mac` for the ZIP and `--previous-apk` for the APK. The Mac version and build number must both increase. The APK needs a higher version code and the same signer. Omit the package and its previous download when skipping a platform. Choose a new output directory.

```sh
python3 -B scripts/release_updates.py --version 1.0.3 \
  --sparkle-bin "$SPARKLE_BIN" --output "$out/updates" \
  --previous-mac "$previous/Spoke-mac-arm64.zip" \
  --previous-apk "$previous/Spoke-1.0.2-android-arm64.apk" \
  "$out/Spoke-mac-arm64.zip" "$out/windows/Spoke-Setup.exe" \
  "$out/windows/Spoke-win-x64.zip" "$out/Spoke-1.0.3-android-arm64.apk"
```

5. Attach the verified packages, checksums, `Spoke-updates.json` and `Spoke-mac.xml` to the draft GitHub release. When a new latest release omits Mac, carry forward the last signed Mac feed unchanged so its versioned download URL still works. Never edit a signed file or replace a published build in place.
6. Exercise an upgrade with fictional accounts, cached messages, an unsent draft and a queued send. Check cancel, interrupted download, low disk space, a normal restart and an app that is already up to date. Verify that the same data reopens and that no message is submitted twice. Keep the older release available.
7. Publish the release as stable and latest when ready. Check the public asset links, signatures and notes from the previous updater-enabled build. Verify the displayed version after restart on each platform.

## Signing and privacy

The private Ed25519 key stays in the signing Mac’s Keychain under the account `org.spoke.mail.releases`. Keep a separate protected backup before distributing the first updater-enabled build. The [public key](../crates/bridge/src/updates/public-key.txt) must match [MacUpdates.plist](../native/apple/MacUpdates.plist). Do not replace it in new metadata without a migration for installed clients.

Sparkle verifies the signed feed, bundle identifier and signed ZIP. Windows and Android look through the 30 most recent GitHub releases for the highest newer stable version containing the right package. They verify the signed package name, version, size and SHA-256, then recheck the bytes before installation. Android additionally checks the installed app’s signing certificate, package ID and increasing version code. An unavailable or invalid signature stops the update. See [privacy](privacy.md#software-updates) for what GitHub receives.
