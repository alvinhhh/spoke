# Apple mail identity

## Package products

| Package | Exact release | Link to |
| --- | --- | --- |
| [AzureAD/microsoft-authentication-library-for-objc](https://github.com/AzureAD/microsoft-authentication-library-for-objc/releases/tag/2.19.2) | `2.19.2` | `MSAL` on macOS and iOS |
| [google/GoogleSignIn-iOS](https://github.com/google/GoogleSignIn-iOS/releases/tag/10.1.0) | `10.1.0` | `GoogleSignIn` on iOS |

Use the repository URLs in Swift Package Manager and link the products to the app targets. The adapters support Swift 5 language mode, macOS 14+ and iOS 17+. These versions were checked against the release manifests, MSAL XCFramework and Google public Objective-C headers using Swift 6.2.4. A build without a product throws `NativeIdentityError.unavailable` for its methods. Check product linkage separately before distribution.

## Microsoft registration

1. Register an Entra public client for organizational directories and personal Microsoft accounts. Use the iOS/macOS platform with each target's signed bundle identifier and the exact redirect `msauth.<bundle-id>://auth`. Pass the application (client) ID to the adapter. The authority is `https://login.microsoftonline.com/common`.
2. Add `msauth.$(PRODUCT_BUNDLE_IDENTIFIER)` to a `CFBundleURLSchemes` array in `CFBundleURLTypes`. On iOS add `msauthv2` and `msauthv3` to `LSApplicationQueriesSchemes` for Authenticator. Forward callbacks once through the host API below. On macOS the system authentication session handles its redirect.
3. Configure delegated Graph permissions `User.Read` for [GET /me](https://learn.microsoft.com/en-us/graph/api/user-get), `Mail.ReadWrite` for mailbox changes and `Mail.Send` for sending. Leave OpenID Connect and offline access to MSAL. MSAL maintains its refresh credentials in its own cache. The adapter explicitly selects the application's private bundle Keychain group. Sign with an application identifier that grants access to this group. The default Microsoft cross-app sharing groups are unnecessary here.
4. The publisher must review [publisher verification](https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview) and provide tenant administrators the requested permissions. Tenant policy can require admin approval or a managed device.

See [MSAL setup](https://learn.microsoft.com/en-us/entra/msal/objc/install-and-configure-msal), [redirect validation](https://learn.microsoft.com/en-us/entra/msal/objc/redirect-uris-ios), [Keychain groups](https://learn.microsoft.com/en-us/entra/msal/objc/howto-v2-keychain-objc) and [Graph permissions](https://learn.microsoft.com/en-us/graph/permissions-reference).

## Google registration

Enable Gmail API in the maintainer's Google Cloud project. Create an **iOS** OAuth client matching the signed bundle ID. Pass its full client ID at runtime. The adapter sets `GIDConfiguration` directly. Add the reversed client ID as a separate URL scheme in `CFBundleURLTypes`, for example `com.googleusercontent.apps.123-example` for `123-example.apps.googleusercontent.com`. See [Google setup](https://developers.google.com/identity/sign-in/ios/start-integrating) and [API access](https://developers.google.com/identity/sign-in/ios/api-access).

Request only `https://www.googleapis.com/auth/gmail.modify` beyond Google Sign-In's basic profile. It covers reading, composing, sending and moving mail to trash. This [restricted Gmail scope](https://developers.google.com/workspace/gmail/api/auth/scopes) requires a production consent screen and [verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) unless an exception applies. The owner must review server data flows, including any optional remote processing, for security assessment requirements. Test users and development approval do not establish public release eligibility.

On macOS use a separate **Desktop app** client with the binding's `googleStart`, `googleFinish` and `googleRefresh` operations and [loopback redirect](https://developers.google.com/identity/protocols/oauth2/native-app). Save the refreshed credential under its verified account ID.

Use separate registrations for forks and development. Ship public client IDs only. Keep client secrets out of apps. Before distribution verify signed callback handling, account switching, denial, revocation, relaunch, removal, privacy disclosures and store review requirements.

## Host interface

- Run synchronous `KeyVault` methods off the UI thread. At first open, call `try KeyVault.rootKey(createIfMissing: isNewStore)`. Only pass true for a known new store. The no-argument form permits creation. Initialize the root before reading or writing account credentials. A successful read yields 32 bytes encoded as padded standard Base64 for `spoke_open`. On an error or zero handle, stop and preserve existing data. Never retry with a fresh key.
- `store(accountId:value:)`, `load(accountId:)` and `remove(accountId:)` operate on one opaque account ID. All throw. Load returns `Data?` and only a missing item returns nil. Use one versioned record per account containing its provider, client ID, SDK subject and any required credential bytes. Keep this record in the Keychain. Never put tokens, archives, callback URLs or SDK errors in logs.
- Create `NativeIdentity()` on the main actor. Call `try await identity.signInMicrosoft(clientId:presenting:)` with a visible NSViewController or UIViewController, or `try await identity.signInGoogle(clientId:presenting:)` with a UIViewController on iOS. Forward iOS open-URL events to `NativeIdentity.handle(url:sourceApplication:)` with the original source application where available. It returns whether the SDK handled the URL. Let the SDK validate the transaction.
- Both methods return `NativeToken` with `accessToken: String`, `subject: String`, `expiresAt: Int64` in Unix seconds and `credential: Data?`. The SDK subject and Rust account ID are separate identifiers. Verify the profile with `connect` before saving a binding. On reconnect pass `expectedId` and require the saved subject. Never reuse another account's token or replace the active binding on cancellation, missing consent or mismatch.
- Renew with `try await identity.renewMicrosoft(clientId:subject:forceRefresh:)` (default false) or `try await identity.renewGoogle(clientId:subject:credential:)` on iOS. Serialize renewal, storage and removal per account. Reject stale results before use or persistence. On `interactionRequired` offer an explicit reconnect. Use `forceRefresh: true` for a rejected Microsoft access token. Never automatically replay a send.
- Microsoft returns nil credential bytes. Save its account identifier and call `try identity.disconnectMicrosoft(clientId:subject:)` to remove only that account's local cache. This leaves browser and broker sessions intact. If an interactive result fails profile verification, clean up a newly cached Microsoft account only after confirming no existing binding uses it.
- Google iOS returns a securely coded [GIDGoogleUser](https://developers.google.com/identity/sign-in/ios/reference/Classes/GIDGoogleUser) archive. Save the new archive after every successful, verified renewal. The adapter clears the SDK's single saved session after sign-in and refreshes the selected archive directly. Never restore a global last user for a mailbox. If an SDK upgrade cannot read a record, reconnect that account.
- On removal, drain in-flight requests, honor Rust's unsent-draft check, and complete `remove` before clearing credentials. For Microsoft remove its SDK cache first. Then call `try KeyVault.remove(accountId:)` for every provider. Surface cleanup failures and retain enough information to retry. Local removal does not revoke provider grants. Users can revoke Google access in [Google Account connections](https://myaccount.google.com/connections).

## Keychain limits

The vault uses a separate root item and hashed account identifiers in an app-specific service. Data Protection items are non-synchronizing and use `kSecAttrAccessibleWhenUnlockedThisDeviceOnly`. Defer access while locked. The root is shared by the installation's encrypted stores. A nonsecret UUID marker under Application Support in the bundle ID directory selects that installation's service. Preserve the marker with existing data. A new container gets a fresh namespace even if old Keychain items survive uninstall. A missing or corrupt marker on an existing store blocks access.

A macOS Debug process without the application-identifier entitlement uses a separate service in the standard local [file-based Keychain](https://developer.apple.com/documentation/technotes/tn3137-on-mac-keychains). This supports unsigned sample builds and does not provide the Data Protection migration guarantee. Use a separate sample directory. Never open production data in this mode. A failed Keychain read never switches stores. SDK-managed caches follow their own access policies.
