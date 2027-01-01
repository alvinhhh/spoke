# Google and Microsoft sign-in

Maintainers register the app once per environment. Each user signs in to their own mailbox through Google or Microsoft. The device exchanges the authorization code, stores credentials in the OS credential store and syncs directly with the provider. No Spoke callback server or shared mailbox is involved.

Source builds omit OAuth client IDs by default. [IMAP, POP3 and SMTP](mail-servers.md) work independently.

## Development setup

1. In [Google Cloud](https://console.cloud.google.com/), enable the [Gmail API](https://console.cloud.google.com/apis/library/gmail.googleapis.com) in a development project. In [Google Auth Platform](https://console.cloud.google.com/auth/overview), enter the support and developer contact addresses. Select **External**, keep the project in **Testing**, and add the test accounts. Configure [scopes and clients](#clients).
2. In [Microsoft Entra](https://entra.microsoft.com/), create one [public client](#registration) for all four platforms. Use the **Application (client) ID**. Check the saved redirects against the [platform table](#registration-values).
3. Configure the [build](#building-with-client-ids) with the Windows desktop client ID, separate Apple client IDs and their reversed schemes, the registered Android signing certificate hash and the Microsoft client ID. Keep signing keys and credential downloads out of the repository.
4. Use dedicated test mailboxes for [sign-in and renewal](#live-checks). The [test matrix](verification.md) distinguishes simulated callbacks from live provider tests.

The [privacy](privacy.md) and [support](support.md) pages on GitHub cover development builds. Public verification requires project-owned URLs.

## Distribution

1. Confirm the permanent names: `org.spoke.mail.mac` on the Mac, `org.spoke.mail` on iPhone and Android, and the name Spoke. Redirects, keychains, store listings and saved mail depend on them.
2. Choose a domain you control for the home page, privacy policy and support address.
3. Register from accounts that belong to the project, with a second owner on each. A Microsoft registration [cannot move to another tenant](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app), and Google [emails its deadlines](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) to project owners.
4. Publish the [privacy policy](#privacy-policy) and a help page about deleting data.
5. Create separate development and production registrations. Settle the open points with the development ones.
6. Submit Google [verification](#verification) and complete Microsoft [publisher verification](#registration).
7. Get the certificates and store accounts under [Signing and stores](#signing-and-stores). Keep keys out of the repository and record who can renew them.
8. Submit the listings, with access for reviewers.

## Registration values

| | macOS | iPhone and iPad | Android | Windows |
| --- | --- | --- | --- | --- |
| App identifier | `org.spoke.mail.mac` | `org.spoke.mail` | `org.spoke.mail` | None |
| Google client type | iOS | iOS | Android | Desktop app |
| Google redirect | Reversed Mac client ID | Reversed iOS client ID | None. Google checks the package name and certificate | `http://127.0.0.1:<random port>/`, assigned at sign-in |
| Microsoft platform | iOS / macOS | iOS / macOS | Android | Mobile and desktop applications |
| Microsoft redirect | `msauth.org.spoke.mail.mac://auth` | `msauth.org.spoke.mail://auth` | `msauth://org.spoke.mail/<URL-encoded signature>` | `http://localhost` |
| Certificate that sign-in depends on | Team signature with a provisioning profile, for the keychain | Same | SHA-1 of the key that signs the installed app | None |

- Every app uses the same Microsoft client ID. One registration can hold all four redirects.
- Choose the [iOS application type](https://developers.google.com/identity/sign-in/ios/start-integrating) for each Apple bundle. Enter its exact bundle ID and team. Reverse the components of each client ID for its URL scheme.
- For a direct [Android download](../native/android/README.md#direct-download-apk), use the SHA-1 of the certificate that signs the APK. Register a Google Android client for that fingerprint and package. Keep the debug client separate. Back up the [release keystore](https://developer.android.com/studio/publish/app-signing) and its password separately. Future updates use this key.
- In Microsoft Entra, add an Android platform with the same package and the Base64 signature hash. Keep the other redirects. Spoke uses one [MSAL](https://learn.microsoft.com/en-us/entra/msal/android/msal-configuration) redirect per build and disables broker sign-in. Use the raw Base64 value in the build settings. Encode it once in the redirect URI.
- If using [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756), register the certificate on the installed app. It can differ from the upload certificate.

Convert the certificate's hexadecimal SHA-1 fingerprint to the Microsoft signature hash with this command.

```sh
echo "<SHA-1 fingerprint>" | tr -d ':' | xxd -r -p | openssl base64
```

For the code behind these values, see [Apple](../native/apple/Identity.md), [Android](../native/android/README.md#provider-registration-for-maintainers) and [Windows](../native/windows/README.md#registration-and-local-data).

## Google

### Clients

1. Create a production project and a separate development project. Google [requires the split](https://developers.google.com/identity/protocols/oauth2/policies).
2. Enable the Gmail API, choose **External**, and declare `openid`, `email` and `https://www.googleapis.com/auth/gmail.modify`. The Google SDK on iOS also requests `profile`. Google lists the email and profile scopes as `userinfo.email` and `userinfo.profile` in [Data Access](https://developers.google.com/workspace/guides/configure-oauth-consent).
3. Create the clients from the table. Google shows a client secret [only once](https://support.google.com/cloud/answer/15549257), so keep the Windows client secret in the project's password manager. Spoke does not use it.

`gmail.modify` covers reading, changing, drafting and sending mail, and the mailbox address. `openid` lets the engine read the permanent account ID, `sub`, because [an address can change](https://developers.google.com/identity/openid-connect/openid-connect). The Windows and Android flows ask for `email` alongside `openid` as in Google's [basic request](https://developers.google.com/identity/openid-connect/openid-connect#sendauthrequest). On iOS, Google's library also requests the basic profile. On macOS, Spoke asks for just `openid` and `gmail.modify` in the default browser. Test each platform with a reassigned address and a denied mail scope.

Together they bring up Google's [checkbox screen](https://developers.google.com/identity/protocols/oauth2/resources/granular-permissions), where someone can continue without ticking Gmail. Spoke treats that as denied access. Its message should say to sign in again and tick the box.

### Desktop client secret

**Open.** On Windows, Spoke uses PKCE and sends no `client_secret`. Google's [installed-app guide](https://developers.google.com/identity/protocols/oauth2/native-app) marks the field optional. For renewal, it exempts Android, iOS and Chrome clients by name, but not Desktop ones. Developers [report](https://discuss.google.dev/t/desktop-oauth-pkce-exchange-returns-invalid-request-after-successful-loopback-callback-with-no-client-secret/390526) that new Desktop clients fail with `client_secret is missing`.

Test initial authorization and renewal separately on Windows with a dedicated test mailbox. If Google rejects a request, record the platform, the failing step and the provider error code. Leave the affected sign-in flow out of the release until both steps work. Keep client secrets out of the apps, build configuration and repository. Do not include a callback URL, request body, grant or token in a bug report.

### Sending addresses

The existing `gmail.modify` scope covers [listing Gmail sending addresses](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.settings.sendAs/list). Spoke requests only the address, primary flag and [verification status](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users.settings.sendAs). It requires one primary that matches the connected mailbox and offers only alternates marked `accepted`. Adding or verifying an address happens in Gmail. Spoke does not change the user's Gmail settings.

Before distribution, use an approved test account with one verified and one pending address. Test a direct reply, a list message and a message addressed to both identities. Remove the alternate after saving a draft and again while a send is scheduled. Verify that Spoke never substitutes the primary without a new draft and explicit approval. With permission for delivery testing, compare the received From, reply headers and optional receipt address against the selection. Check the Sent copy too. A settings lookup and a send are separate provider requests, so the grant can change between them.

### Verification

`gmail.modify` is a [restricted scope](https://developers.google.com/workspace/gmail/api/auth/scopes), so a public app needs [Google's review](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification). Email clients are an [approved use](https://developers.google.com/workspace/workspace-api-user-data-developer-policy).

1. Verify the domain and publish the home page and privacy policy on it.
2. Pass brand verification. Google estimates 2 to 3 business days.
3. Explain why a narrower scope is not enough. Spoke reads, archives, labels, drafts and sends.
4. Attach an unlisted YouTube video in English. It must show the app name on the consent screen, the client ID in the address bar, and mail in use on every client. Delete clients that are not ready.
5. Answer Google's emails. Google [estimates six weeks](https://support.google.com/cloud/answer/13463817), without a guarantee.

Test in the development project. An unverified project is limited to [100 users in its lifetime](https://support.google.com/cloud/answer/15549945), and in Testing status access expires after 7 days. Never ship a new scope before Google approves it.

### Security assessment

**Open.** Google's pages differ. The [developer guide](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) requires a yearly assessment for apps that can access restricted data from or through a third-party server. The [Help Center](https://support.google.com/cloud/answer/13465431) describes one for every app with restricted scopes. Google says when to start. Any fee goes to an independent assessor.

| Where Gmail data goes | Plan |
| --- | --- |
| Only to the device, including a model that runs there with forwarding disabled. | Describe it in the submission and ask whether an assessment applies. Do not claim an exemption, or pay for an assessment, before Google answers. |
| To a cloud model, directly or through another program on the computer | Assume an assessment. See [Cloud AI](#cloud-ai). |
| Through a relay run by the project | Assume an assessment. Even a wake-up signal involves user data, because each [Gmail notification](https://developers.google.com/workspace/gmail/api/guides/push) contains the address. |
| Through a relay that someone hosts themselves | They need their own Google project and build. Gmail [notifies only the project](https://developers.google.com/workspace/gmail/api/reference/rest/v1/users/watch) that made the request. |

No relay exists in the code. Google recommends polling for installed apps, which is what Spoke does. Ask again whenever a server is added.

### Stored mail and removal

**Open.** Two rules do not quite fit an offline mail client.

- **Offline copies.** The [Workspace policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy) allows email clients, but also rules out permanent copies and long-lived caches. Describe the encrypted local store in the submission and ask the reviewer to confirm it.
- **Revoking access.** Google asks apps to [revoke tokens they no longer need](https://developers.google.com/identity/protocols/oauth2/policies). Removing an account clears only this device. Revoking would [sign Spoke out everywhere](https://developers.google.com/identity/protocols/oauth2/native-app), because it applies to the whole project. The account settings link to [Google linked apps](https://myaccount.google.com/linkedapps). Test [removal at Google](https://support.google.com/accounts/answer/13533235?hl=en) with two installed clients. Confirm the behavior of each refresh and recovery flow.

Spoke opens only a fixed provider address. It supplies no account hint, token or return URL and cannot tell whether the user revoked access in the browser. Test switching the active browser account before visiting these pages. For Microsoft, test both [personal accounts](https://account.live.com/consent/Manage) and [work or school permissions](https://support.microsoft.com/en-us/accounts-billing/work-school/edit-or-revoke-application-permissions-in-the-my-apps-portal), including administrator-granted permissions that users cannot revoke themselves.

### Workspace accounts

Third-party apps are allowed by default. An administrator can [restrict Gmail](https://knowledge.workspace.google.com/admin/apps/control-which-apps-access-google-workspace-data), which blocks Spoke until they trust its client IDs. Publish the IDs on the help page, as [Google suggests](https://developers.google.com/identity/protocols/oauth2/production-readiness/google-workspace).

## Microsoft

### Registration

1. [Register](https://learn.microsoft.com/en-us/entra/identity-platform/quickstart-register-app) in a work tenant the project will keep. Choose **Any Entra ID Tenant + Personal Microsoft accounts**.
2. Add the redirects under the platforms in the table. Do not add a Web platform or a client secret.
3. Add the delegated Graph permissions `User.Read`, `Mail.ReadWrite` and `Mail.Send`. Microsoft's library adds `offline_access`, which keeps people signed in.
4. Set a publisher domain and complete [publisher verification](https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview). It is free, but needs a verified Microsoft partner account and a domain other than `onmicrosoft.com`.

### Sending from another mailbox

Spoke requests delegated `Mail.Send` for the signed-in mailbox. Sending as a different Microsoft mailbox [also requires delegated permission and Exchange rights](https://learn.microsoft.com/en-us/graph/outlook-send-mail-from-other-user). Spoke does not request `Mail.Send.Shared` or treat an address on an incoming message as permission to send through it.

### Consent

These permissions do not [need an administrator by definition](https://learn.microsoft.com/en-us/graph/permissions-reference), and they work with personal accounts. In a work tenant, its policy decides.

- **Expect administrator approval.** Microsoft's [managed policy](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/manage-app-consent-policies), the default for new tenants, does not let people approve `Mail.ReadWrite` themselves. It exempts six named mail clients. The page describes no way to join them and no exception for verified publishers.
- **Verify the publisher anyway.** Otherwise tenants with risk-based consent [stop people from approving](https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview) most new apps that ask for more than a basic profile.
- **Help administrators.** Publish the client ID, the permissions and the [approval link](https://learn.microsoft.com/en-us/entra/identity/enterprise-apps/grant-admin-consent): `https://login.microsoftonline.com/<tenant>/adminconsent?client_id=<client ID>`.
- **Managed devices may not work.** Some tenants accept only [managed devices or approved apps](https://learn.microsoft.com/en-us/entra/identity/conditional-access/concept-conditional-access-grant). On Android and Windows, Spoke signs in without Microsoft's broker app, so such a policy may block it. Test before promising support.

### Terms

The [Microsoft API terms](https://learn.microsoft.com/en-us/legal/microsoft-apis/terms-of-use) limit mail access to sync and backup unless the customer specifically allows more. They also require deleting data when someone uninstalls the app. macOS and Windows keep Spoke's files after that, so the help page must explain how to delete them.

## Cloud AI

Each mailbox can use a [cloud model](endpoints.md#use-a-cloud-provider) with a separate API key. Mac and Windows also support [ChatGPT plan sign-in](chatgpt-api.md). Each mailbox starts with sharing off. Users review the destination and text for each request. Spoke never uses mail for model training.

- **Gmail.** Google’s [FAQ](https://support.google.com/cloud/answer/13463817) allows models running on the device or tailored exclusively to a user or organization. The v1.0.2 release uses local writing only for Gmail. Source builds add [reviewed requests](endpoints.md#gmail) to the OpenAI and Anthropic APIs and, on desktop, ChatGPT and Claude Code. The sender confirms training is off for each request. Spoke cannot verify an outside account’s settings. That confirmation alone does not establish that Google considers the use personalized. The [Workspace user data policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy) also restricts transfers and training.
- **Outlook.** [Microsoft API terms, sections 3(c) and 5](https://learn.microsoft.com/en-us/legal/microsoft-apis/terms-of-use) require specific customer permission for additional uses. Approval to sync a mailbox does not cover processing by a model. Spoke requests that permission separately.

### Workspace access and optional writing tools

As of 26 December 2026, [Google lists a 1 February 2027 effective date](https://developers.google.com/workspace/terms) for its [Workspace AI Tools Addendum](https://workspace.google.com/terms/ai-tools/). The addendum addresses tools driven by models or agents and systematic retrieval for model indexing or queries. It specifies a Google MCP access path for covered tools, with a certified internal-use exception.

Spoke fetches mail for a local inbox and search index. Models cannot issue provider requests or choose new mail to retrieve. Before enabling Gmail in a release, give Google separate descriptions of ordinary sync, user-selected on-device drafting, automatic preparation and any proposed external processing. Confirm which paths fall under the addendum, including its storage, deletion and access restrictions. Do not assume that a user-owned desktop, a personal API key or direct requests from a phone remove the need for review.

### Enabling an external model

When adding a provider or preparing a release:

1. Record its retention, human access and training terms for the exact account type and interface.
2. Before releasing the Gmail change, update the existing Google verification submission and demo. Separate the released local flow from the proposed external providers. Include the data and controls below and confirm assessment requirements with Google.
3. Ask for permission in the app, for each mailbox, naming the company that receives the mail. Apple's [guideline 5.1.2](https://developer.apple.com/app-store/review/guidelines/) requires disclosure and explicit permission for third-party AI.
4. Update the privacy policy and every store declaration.

### Gmail writing review

The proposed change uses the mailbox content already available to Spoke. It adds no Google scope. A user chooses a particular draft or reply and reviews the exact text before each request. No background request, sending authority, Google token or attachment file is passed to the writing provider.

| User choice | What leaves the device | Who handles the request |
| --- | --- | --- |
| API key | Approved instructions and text, which can include the subject, draft and selected excerpts | OpenAI or Anthropic at its built-in API address |
| ChatGPT on Mac or Windows | Approved instructions and text and the selected model | OpenAI under the user's ChatGPT plan |
| Claude Code on Mac or Windows | One local session can read an approved subject and reduced excerpts once, for up to five minutes | The user's Claude Code session sends text to its configured provider. Gmail instructions require direct Anthropic use with training off. |

Show the separate consent, the ability to cancel, the proposal review and how to disconnect. Record provider retention, logs, user feedback and Claude Code history. A canceled request cannot retrieve text already shared. The app rejects custom remote URLs and phone-to-computer writing for Gmail. A local program can still forward text, so disclose the need to disable forwarding.

An agent that chooses what to retrieve from Gmail would have a different data flow. Use the [Google Gmail MCP server](https://developers.google.com/workspace/gmail/api/guides/configure-mcp-server) with an agent-specific OAuth client for such an integration. Do not reuse the mail client's token. Spoke's [Claude Code connector](handoff-api.md) only returns reviewed text and accepts a proposed reply.

## Privacy policy

Host it on the same domain as the home page. Link it from the home page, Google's consent screen, each store listing and each app. It must cover:

- what Spoke reads, keeps on the device and sends, and to whom
- that Gmail data follows Google's [Limited Use rules](https://developers.google.com/workspace/workspace-api-user-data-developer-policy)
- how long mail is kept, how to delete it, and how to withdraw access at [Google](https://myaccount.google.com/connections), [Microsoft personal accounts](https://account.live.com/consent/Manage) and [work accounts](https://myapps.microsoft.com)

All clients describe mail access and the local copy before sign-in. Verify the disclosure on the installed build, including reconnect and adding a second account.

## Building with client IDs

Keep the IDs in a private build environment. Google's [API terms](https://developers.google.com/terms) do not allow them in open source projects. Build the engine first with `scripts/build-rust.sh` for Apple and Android, or `native/windows/build-engine.ps1` on Windows. Configured development builds have been packaged for all four platforms. Live sign-in and renewal still need provider test accounts.

For development, omit `SPOKE_DISTRIBUTION=1`, `-Pspoke.distribution=true` and `-Distribution`. Use `:app:assembleDebug` for the Android debug certificate. Pass public client IDs to the build through `SPOKE_GOOGLE_CLIENT_ID` and `SPOKE_MICROSOFT_CLIENT_ID`. Use the Google client for the target platform.

### Local Mac build

For Microsoft sign-in, set `SPOKE_MICROSOFT_CLIENT_ID` and install the .NET 11 SDK. Leave both Google settings unset for an ad hoc build.

```sh
SPOKE_APPLE_SPEC=registered.yml SPOKE_DISTRIBUTION=0 scripts/build-apple.sh macos Release
```

Open `target/apple-Release/Build/Products/Release/Spoke.app`. This build uses the [local sign-in helper](../native/apple/Identity.md#local-mac-builds) and the login Keychain. The helper is only included when Microsoft sign-in is configured. No client secret, signing team or server is required to build it. Google sign-in requires a team-signed app with the Keychain group below.

### Distribution builds

**macOS and iOS** use separate Google clients on the same Apple team. On an Apple silicon Mac, install [the build tools](build.md#macos), Python 3.11 or later, and the signing identities and profiles for that team. Each app’s Keychain group is its application identifier. The Mac also needs a Developer ID Application identity. Use new archive and export paths for each build.

```sh
export SPOKE_APPLE_SPEC=registered.yml SPOKE_DISTRIBUTION=1 SPOKE_SIGN_ARCHIVE=1
export DEVELOPMENT_TEAM="<team ID>" SPOKE_MICROSOFT_CLIENT_ID="<Microsoft client ID>"
out="$PWD/dist/apple"
mkdir -p "$out"

# Mac app and drag-to-Applications disk image
export SPOKE_GOOGLE_CLIENT_ID="<Mac client ID, type iOS>"
export SPOKE_GOOGLE_REVERSE_ID="<reversed Mac client ID>"
SPOKE_ARCHIVE_PATH="$out/Mac.xcarchive" scripts/build-apple.sh macos Release
python3 scripts/apple_export.py macos "$out/Mac.xcarchive" "$out/Mac"
python3 -m venv "$out/tools"
"$out/tools/bin/python" -m pip install --require-hashes -r scripts/requirements-dmg.txt
"$out/tools/bin/python" scripts/package-macos.py "$out/Mac/Spoke.app" "$out/Spoke.dmg" \
  --identity "<Developer ID Application fingerprint>"

# iPhone and iPad
rustup target add aarch64-apple-ios
export SPOKE_GOOGLE_CLIENT_ID="<iOS client ID>" SPOKE_GOOGLE_REVERSE_ID="<reversed iOS client ID>"
SPOKE_ARCHIVE_PATH="$out/iOS.xcarchive" scripts/build-apple.sh ios Release
python3 scripts/apple_export.py ios "$out/iOS.xcarchive" "$out/iOS"
```

Each archive includes MSAL crash symbols. The build downloads the matching [Microsoft symbol ZIP](https://github.com/AzureAD/microsoft-authentication-library-for-objc/releases/tag/2.19.2) and checks its SHA-256 and framework UUIDs. For an offline build, point `SPOKE_MSAL_SYMBOLS` at an absolute directory containing `MSAL-iOS.framework.dSYM.zip` or `MSAL-macOS.framework.dSYM.zip`. If the download failed after Xcode created the archive, run `python3 scripts/apple_symbols.py ios "$out/iOS.xcarchive" --source "$SPOKE_MSAL_SYMBOLS"` before export. The symbols stay in the archive, outside the app.

For each new App Store Connect upload, increment `CURRENT_PROJECT_VERSION` in [project.yml](../native/apple/project.yml) before archiving. The export preserves that build number.

If Xcode needs to register bundle IDs or request profiles, the team owner can enable `SPOKE_ALLOW_PROVISIONING=1` for archive creation and pass `--allow-provisioning` to the export command. Both can change the developer account. Without these switches, supply the profiles in advance.

The export checks client IDs, callbacks, signatures, certificates, entitlements and provisioning profiles. For a direct Mac download choose a DMG or ZIP. Run these steps with the Mac environment above. The commands that submit a file to Apple require authorization from the team.

**Disk image.** The packager mounts the signed image read-only and compares the app to the export. Use `--verify-only` to repeat that check locally. For distribution, [notarize the outer disk image](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow). A ticket for the app alone does not cover the DMG.

```sh
xcrun notarytool submit "$out/Spoke.dmg" --keychain-profile "<notary profile>" --wait
# After Apple reports Accepted
xcrun stapler staple "$out/Spoke.dmg"
"$out/tools/bin/python" scripts/package-macos.py "$out/Mac/Spoke.app" "$out/Spoke.dmg" --verify-release
```

**ZIP.** In Xcode Organizer, submit the Mac archive for Developer ID notarization. After Apple approves it, export the stapled app and package it. This path works with the Xcode account alone. The packager extracts the ZIP and checks the app, ticket and Gatekeeper verdict before saving the download.

```sh
xcodebuild -exportNotarizedApp -archivePath "$out/Mac.xcarchive" -exportPath "$out/Notarized"
python3 scripts/package-macos.py "$out/Notarized/Spoke.app" "$out/Spoke-mac-arm64.zip" --zip
```

Test the final download on a clean Mac. Generate checksums after stapling.

The IPA has an App Store distribution profile. Use App Store Connect for TestFlight or App Store distribution. Neither export command uploads a build. Check the signed apps on a clean install, upgrade and reinstall. Confirm which Keychain items survive each step and that a locked device never causes a replacement key to be created.

**Android** uses the package name and signing certificate for Google and the public Entra application ID and callback hash for Microsoft. [Build and sign the direct APK](../native/android/README.md#direct-download-apk). Check the final APK against the values saved in both consoles before testing sign-in.

**Windows** starts with a self-contained x64 ZIP. [Build the per-user installer](windows-installation.md#build-and-verify-the-direct-downloads) from that same ZIP. Both downloads are unsigned unless you sign them separately.

```sh
pwsh -NoProfile -File native/windows/build-engine.ps1
pwsh -NoProfile -File native/windows/build.ps1 -Distribution -GoogleClientId "<Windows client ID>" -MicrosoftClientId "<Microsoft client ID>"
```

## Signing and stores

| Route | Requirements | Before distribution |
| --- | --- | --- |
| Mac download | Developer ID signature, hardened runtime and [notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution). The keychain needs an access group [allowed by a provisioning profile](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains). | Notarization and Gatekeeper checks on a clean Mac |
| Mac App Store | [App Sandbox](https://developer.apple.com/app-store/review/guidelines/) and App Review | A test in the sandbox |
| App Store | [Xcode 26 and the iOS 26 SDK](https://developer.apple.com/support/upcoming-requirements/), a [privacy manifest](https://developer.apple.com/documentation/bundleresources/describing-use-of-required-reason-api), a [privacy label](https://developer.apple.com/app-store/app-privacy-details/) and [encryption answers](https://developer.apple.com/documentation/security/complying-with-encryption-export-regulations), because Spoke includes SQLCipher | Review of the bundled manifest, privacy answers and the encryption entry in `Info.plist` |
| Android APK | [Release signing](https://developer.android.com/studio/publish/app-signing), matching Google and Microsoft registrations, and [developer verification](https://developer.android.com/developer-verification) where required | Sign-in and updates on a device |
| Google Play | [Play signing](https://support.google.com/googleplay/android-developer/answer/9842756), a [Data safety form](https://support.google.com/googleplay/android-developer/answer/10787469) and [reviewer access](https://support.google.com/googleplay/android-developer/answer/9859455). Personal accounts opened after 13 November 2023 also need [12 testers for 14 days](https://support.google.com/googleplay/android-developer/answer/14151465). | Release signing |
| Windows download | A [trusted certificate](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options). New files can still show a [SmartScreen warning](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation). | A signing step |
| Microsoft Store | An MSIX, which Microsoft signs, or an [MSI or EXE](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options) that you sign. Generative AI must be [disclosed](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies). | Either package |

If reviewers need a live account, use a dedicated test mailbox containing only fictional mail. Put access instructions in the store’s private review notes.

On iPhone and iPad, **Demo** on the email setup screen opens two fictional mailboxes without signing in. Reviewers can search, archive, undo, draft and reply. Send saves a copy in the demo’s Sent folder. **Exit demo** clears the session. Live sign-in, sync and delivery require a mail provider. Get [Apple’s approval under guideline 2.1(a)](https://developer.apple.com/app-store/review/guidelines/#app-completeness) before relying on the demo in place of a review account.

## Forks and development builds

Do not reuse Spoke's client IDs, name, icon or domain. Approval belongs to a registration, so a public fork needs its own.

1. Change the identifiers:
   - `PRODUCT_BUNDLE_IDENTIFIER` for both apps in `native/apple/project.yml`
   - `applicationId` in `native/android/app/build.gradle.kts`
   - the `SpokeMail` folder and mutex in `native/windows/Desktop/App.cs`, and the same folder in `crates/plan-vault/src/dpapi.rs`. Otherwise the fork opens the official app's data.
   - the service names in `crates/plan-vault/src/keychain.rs` and `crates/handoff/src/ipc/mod.rs`
2. Create a Google project and a Microsoft registration with those identifiers.
3. Choose who can use the Google project:
   - **Only you:** [Personal mode](https://support.google.com/cloud/answer/15544987) needs no review and does not expire. It works only for the account that created it and can never become a public app.
   - **Named testers:** External, in Testing. Up to 100 people, who sign in again every 7 days.
   - **One Workspace organization:** Internal.
   - **Everyone:** your own verification.
4. Build with your own values and run the [live checks](#live-checks).

## Recovery

Use **Sign in again** in Settings. Do not remove the account as a fix, because that also deletes its local mail and drafts. Spoke hides provider error text, but the browser usually shows the code.

| What happens | Likely cause | What to do |
| --- | --- | --- |
| The mailbox address changed | The same provider account has a new primary address | Confirm both addresses in Settings, sign in again and review held drafts before sending |
| Spoke says sign-in is not set up | The build has no ID for that provider | Build again with the values above |
| `redirect_uri_mismatch`, AADSTS50011, AADSTS700016 or AADSTS50194 | The redirect, signature, client ID or account type differs from the registration | Compare it with the [table](#registration-values) |
| On Windows, the browser returns to Spoke but Google rejects the app | Google refused the desktop client or the code exchange | See [Desktop client secret](#desktop-client-secret) |
| Access is denied although the person agreed | Gmail was not ticked | Sign in again and tick it |
| Gmail asks for sign-in every 7 days | The Google project is in Testing | Expected in development |
| `admin_policy_enforced` | A Workspace administrator restricts Gmail | Ask them to trust the client ID |
| AADSTS65001 or AADSTS90094 | The tenant needs administrator approval | Send the [approval link](#consent) |
| AADSTS53003 | The tenant's access policy blocks the sign-in | Ask the administrator |
| AADSTS7000218 | Microsoft expects a secret, probably because the redirect is registered as Web | Move it to the platform in the table |
| Sign-in ends after a password change or a long break | Google drops access [unused for six months](https://developers.google.com/identity/protocols/oauth2), Microsoft [after 90 days](https://learn.microsoft.com/en-us/entra/identity-platform/refresh-tokens) | Sign in again |
| `deleted_client` | Google [deletes clients](https://support.google.com/cloud/answer/15549257) unused for six months | Restore it within 30 days. After that, ship a build with a new one. |
| Android sign-in works in debug only | The installed certificate differs from the registered one | Verify the signed APK and add the matching Google client and Entra redirect |
| A registered Mac build cannot open its mail | The signature does not allow the keychain group | Fix the signature. Never create a new key for existing mail. |
| Google rejects the review | The reasons are in Google's email | Gmail access stops, and saved mail stays on the device. Correct the points and submit again. |
| A signing key or client secret leaks | | Replace it. Report exposed mail to `security@google.com` or `secure@microsoft.com`. |

## Live checks

Run these for both providers on every system, with the signed and installed app and test mailboxes only.

- Connect, cancel and refuse. With Google, also leave Gmail unticked.
- Reconnect an existing mailbox and pick another account. Spoke must refuse the mismatch and keep the original mailbox. Use Add account to connect a second mailbox separately.
- Change a test account's primary address. Confirm both addresses, reconnect and verify the mailbox still has its signature and drafts. Pending sends must stop. Give the old address to a separate test identity and verify that it receives neither old drafts nor access to the original cache.
- For Microsoft, test a mailbox where the [SMTP address and sign-in name](https://learn.microsoft.com/en-us/graph/api/resources/user?view=graph-rest-1.0) differ. A change in the sign-in name alone must never offer a new sender.
- Restart, wait until the access token expires, and sync.
- Withdraw access at the provider and sign in again. Drafts must still be there.
- Remove the account. Its mail and saved sign-in must be gone from the device.
- Use a Workspace account, a Microsoft 365 tenant with the default consent policy, and one that requires a managed device.
- Install the signed APK on an arm64 device, confirm the certificate, and test both providers. Check return from the browser, silent renewal, and an update signed with the same key. Repeat for each distribution channel that uses a different certificate.
