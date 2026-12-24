import Foundation
#if os(iOS)
import UIKit
typealias IdentityPresenter = UIViewController
#elseif os(macOS)
import AppKit
typealias IdentityPresenter = NSViewController
#endif

#if canImport(MSAL)
import MSAL
#endif
#if os(iOS) && canImport(GoogleSignIn)
import GoogleSignIn
#endif

struct NativeToken: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let accessToken: String
    let subject: String
    let expiresAt: Int64
    // On iOS, persist the Google user archive only after verifying the mail profile.
    let credential: Data?

    var description: String { "NativeToken(redacted)" }
    var debugDescription: String { description }
}

enum NativeIdentityError: Error {
    case unavailable, configuration, busy, cancelled, interactionRequired
    case missingConsent, wrongAccount, authenticationFailed
}

@MainActor
final class NativeIdentity {
    private static var interactive = false

    static func handle(url: URL, sourceApplication: String? = nil) -> Bool {
        #if os(iOS) && canImport(MSAL)
        if let bundle = Bundle.main.bundleIdentifier,
           url.scheme?.lowercased() == "msauth.\(bundle)".lowercased(), url.host == "auth" {
            return MSALPublicClientApplication.handleMSALResponse(
                url, sourceApplication: sourceApplication
            )
        }
        #endif
        #if os(iOS) && canImport(GoogleSignIn)
        if let scheme = googleCallbackScheme, url.scheme?.lowercased() == scheme {
            return GIDSignIn.sharedInstance.handle(url)
        }
        #endif
        return false
    }

    private static func registered(_ scheme: String) -> Bool {
        let types = Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes") as? [[String: Any]]
        return types?.contains { type in
            let schemes = type["CFBundleURLSchemes"] as? [String]
            return schemes?.contains { $0.lowercased() == scheme.lowercased() } == true
        } == true
    }

    // SDK errors can include request details. Expose only actionable categories.
    private func sanitized(_ error: Error) -> NativeIdentityError {
        if let known = error as? NativeIdentityError { return known }
        if error is CancellationError { return .cancelled }
        let failure = error as NSError
        #if canImport(MSAL)
        if failure.domain == MSALErrorDomain {
            switch failure.code {
            case MSALError.userCanceled.rawValue: return .cancelled
            case MSALError.interactionRequired.rawValue: return .interactionRequired
            case MSALError.serverDeclinedScopes.rawValue: return .missingConsent
            default: break
            }
        }
        #endif
        #if os(iOS) && canImport(GoogleSignIn)
        if failure.domain == GIDSignInError.errorDomain {
            switch failure.code {
            case GIDSignInError.canceled.rawValue: return .cancelled
            case GIDSignInError.refreshTokenExpired.rawValue: return .interactionRequired
            default: break
            }
        }
        #endif
        return .authenticationFailed
    }

    // MARK: Microsoft

    #if canImport(MSAL)
    private static let graphScopes = ["User.Read", "Mail.ReadWrite", "Mail.Send"]

    private func microsoft(_ clientId: String) throws -> MSALPublicClientApplication {
        guard UUID(uuidString: clientId) != nil,
              let bundle = Bundle.main.bundleIdentifier, !bundle.isEmpty,
              Self.registered("msauth.\(bundle)"),
              let url = URL(string: "https://login.microsoftonline.com/common") else {
            throw NativeIdentityError.configuration
        }
        let config = MSALPublicClientApplicationConfig(
            clientId: clientId, redirectUri: "msauth.\(bundle)://auth",
            authority: try MSALAADAuthority(url: url)
        )
        config.cacheConfig.keychainSharingGroup = bundle
        return try MSALPublicClientApplication(configuration: config)
    }

    private func microsoftToken(_ result: MSALResult, expected: String? = nil) throws -> NativeToken {
        guard let subject = result.account.identifier, !subject.isEmpty,
              expected == nil || expected == subject else { throw NativeIdentityError.wrongAccount }
        let graph = "https://graph.microsoft.com/"
        let granted = Set(result.scopes.map { scope in
            let lower = scope.lowercased()
            return lower.hasPrefix(graph) ? String(lower.dropFirst(graph.count)) : lower
        })
        guard Self.graphScopes.allSatisfy({ granted.contains($0.lowercased()) }) else {
            throw NativeIdentityError.missingConsent
        }
        guard !result.extendedLifeTimeToken, !result.accessToken.isEmpty,
              let expiry = result.expiresOn, expiry > Date() else {
            throw NativeIdentityError.interactionRequired
        }
        return NativeToken(accessToken: result.accessToken, subject: subject,
                           expiresAt: Int64(expiry.timeIntervalSince1970), credential: nil)
    }
    #endif

    func signInMicrosoft(clientId: String, presenting: IdentityPresenter) async throws -> NativeToken {
        #if canImport(MSAL)
        guard !Self.interactive else { throw NativeIdentityError.busy }
        Self.interactive = true
        defer { Self.interactive = false }
        do {
            try Task.checkCancellation()
            let app = try microsoft(clientId)
            let web = MSALWebviewParameters(authPresentationViewController: presenting)
            web.webviewType = .authenticationSession
            let request = MSALInteractiveTokenParameters(scopes: Self.graphScopes, webviewParameters: web)
            request.promptType = .selectAccount
            let result = try await app.acquireToken(with: request)
            try Task.checkCancellation()
            return try microsoftToken(result)
        } catch { throw sanitized(error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func renewMicrosoft(clientId: String, subject: String,
                        forceRefresh: Bool = false) async throws -> NativeToken {
        #if canImport(MSAL)
        guard !subject.isEmpty else { throw NativeIdentityError.wrongAccount }
        do {
            try Task.checkCancellation()
            let app = try microsoft(clientId)
            guard let account = try app.allAccounts().first(where: { $0.identifier == subject }) else {
                throw NativeIdentityError.interactionRequired
            }
            let request = MSALSilentTokenParameters(scopes: Self.graphScopes, account: account)
            request.forceRefresh = forceRefresh
            let result = try await app.acquireTokenSilent(with: request)
            try Task.checkCancellation()
            return try microsoftToken(result, expected: subject)
        } catch { throw sanitized(error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func disconnectMicrosoft(clientId: String, subject: String) throws {
        #if canImport(MSAL)
        guard !subject.isEmpty else { throw NativeIdentityError.wrongAccount }
        do {
            let app = try microsoft(clientId)
            if let account = try app.allAccounts().first(where: { $0.identifier == subject }) {
                try app.remove(account)
            }
        } catch { throw sanitized(error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    // MARK: Google on iOS

    #if os(iOS)
    #if canImport(GoogleSignIn)
    private static let gmailScope = "https://www.googleapis.com/auth/gmail.modify"
    private static var googleCallbackScheme: String?

    private func checkGoogle(_ user: GIDGoogleUser, clientId: String, subject: String) throws {
        guard !subject.isEmpty, user.userID == subject, user.configuration.clientID == clientId else {
            throw NativeIdentityError.wrongAccount
        }
        guard user.grantedScopes?.contains(Self.gmailScope) == true else {
            throw NativeIdentityError.missingConsent
        }
    }

    private func googleToken(_ user: GIDGoogleUser, clientId: String, subject: String) throws -> NativeToken {
        try checkGoogle(user, clientId: clientId, subject: subject)
        guard let expiry = user.accessToken.expirationDate, expiry > Date(),
              !user.accessToken.tokenString.isEmpty, !user.refreshToken.tokenString.isEmpty else {
            throw NativeIdentityError.interactionRequired
        }
        let data = try NSKeyedArchiver.archivedData(withRootObject: user, requiringSecureCoding: true)
        return NativeToken(accessToken: user.accessToken.tokenString, subject: subject,
                           expiresAt: Int64(expiry.timeIntervalSince1970), credential: data)
    }
    #endif

    func signInGoogle(clientId: String, presenting: UIViewController) async throws -> NativeToken {
        #if canImport(GoogleSignIn)
        guard !Self.interactive else { throw NativeIdentityError.busy }
        let scheme = clientId.split(separator: ".").reversed().joined(separator: ".").lowercased()
        guard clientId.hasSuffix(".apps.googleusercontent.com"), Self.registered(scheme) else {
            throw NativeIdentityError.configuration
        }
        Self.interactive = true
        Self.googleCallbackScheme = scheme
        defer {
            Self.googleCallbackScheme = nil
            Self.interactive = false
        }
        do {
            try Task.checkCancellation()
            let sdk = GIDSignIn.sharedInstance
            sdk.configuration = GIDConfiguration(clientID: clientId)
            let result = try await sdk.signIn(withPresenting: presenting, hint: nil,
                                              additionalScopes: [Self.gmailScope])
            // Google saves a single last user. Never restore it for another mailbox.
            defer { sdk.signOut() }
            try Task.checkCancellation()
            guard let subject = result.user.userID else { throw NativeIdentityError.wrongAccount }
            return try googleToken(result.user, clientId: clientId, subject: subject)
        } catch { throw sanitized(error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func renewGoogle(clientId: String, subject: String, credential: Data) async throws -> NativeToken {
        #if canImport(GoogleSignIn)
        do {
            try Task.checkCancellation()
            guard let user = try NSKeyedUnarchiver.unarchivedObject(
                ofClass: GIDGoogleUser.self, from: credential
            ) else { throw NativeIdentityError.interactionRequired }
            try checkGoogle(user, clientId: clientId, subject: subject)
            let refreshed = try await user.refreshTokensIfNeeded()
            try Task.checkCancellation()
            return try googleToken(refreshed, clientId: clientId, subject: subject)
        } catch { throw sanitized(error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }
    #endif
}
