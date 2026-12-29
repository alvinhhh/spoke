import Foundation
import Security
#if os(iOS)
import UIKit
typealias IdentityPresenter = UIViewController
#elseif os(macOS)
import AppKit
typealias IdentityPresenter = NSWindow
#endif

#if canImport(MSAL)
import MSAL
#endif
#if canImport(GoogleSignIn)
import GoogleSignIn
import GTMAppAuth
#endif

struct NativeToken: Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    let accessToken: String
    let subject: String
    let expiresAt: Int64
    // Persist the per-account SDK cache only after verifying the mail profile.
    let credential: Data?

    var description: String { "NativeToken(redacted)" }
    var debugDescription: String { description }
}

enum NativeIdentityError: Error {
    case unavailable, configuration, busy, cancelled, signInTimeout, signInWindow, signInBrowser, interactionRequired
    case missingConsent, wrongAccount, authenticationFailed
    case offline, rateLimited, locked
}

@MainActor
protocol IdentityProviding {
    func signInMicrosoft(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken
    func renewMicrosoft(clientId: String, subject: String, credential: Data?, forceRefresh: Bool) async throws -> NativeToken
    func microsoftSubjects(clientId: String) throws -> [String]
    func disconnectMicrosoft(clientId: String, subject: String) throws
    func discardGoogleSession()
    func signInGoogle(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken
    func renewGoogle(clientId: String, subject: String, credential: Data, forceRefresh: Bool) async throws -> NativeToken
}

@MainActor
final class NativeIdentity: IdentityProviding {
    private static var interactive: UUID?

    static func handle(url: URL, sourceApplication: String? = nil) -> Bool {
        #if os(iOS) && canImport(MSAL)
        if let bundle = Bundle.main.bundleIdentifier,
           url.scheme?.lowercased() == "msauth.\(bundle)".lowercased(), url.host == "auth" {
            return MSALPublicClientApplication.handleMSALResponse(
                url, sourceApplication: sourceApplication
            )
        }
        #endif
        #if os(macOS) && canImport(AppAuth) && canImport(GoogleSignIn)
        return MacGoogle.handle(url)
        #else
        #if canImport(GoogleSignIn)
        if let scheme = googleCallbackScheme, url.scheme?.lowercased() == scheme {
            return GIDSignIn.sharedInstance.handle(url)
        }
        #endif
        return false
        #endif
    }

    private static func registered(_ scheme: String) -> Bool {
        let types = Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes") as? [[String: Any]]
        return types?.contains { type in
            let schemes = type["CFBundleURLSchemes"] as? [String]
            return schemes?.contains { $0.lowercased() == scheme.lowercased() } == true
        } == true
    }

    // SDK errors can include request details. Expose only actionable categories.
    static func category(of error: Error) -> NativeIdentityError {
        if let known = error as? NativeIdentityError { return known }
        if error is CancellationError { return .cancelled }
        let failure = error as NSError
        #if canImport(MSAL)
        if failure.domain == MSALErrorDomain {
            switch failure.code {
            case MSALError.userCanceled.rawValue: return .cancelled
            case MSALError.interactionRequired.rawValue: return .interactionRequired
            case MSALError.serverDeclinedScopes.rawValue: return .missingConsent
            default:
                let status = failure.userInfo[MSALHTTPResponseCodeKey].flatMap { Int("\($0)") }
                if let known = status.flatMap(category(ofStatus:)) { return known }
            }
        }
        #endif
        #if canImport(GoogleSignIn)
        if failure.domain == GIDSignInError.errorDomain {
            switch failure.code {
            case GIDSignInError.canceled.rawValue: return .cancelled
            case GIDSignInError.keychain.rawValue: return .locked
            case GIDSignInError.hasNoAuthInKeychain.rawValue, GIDSignInError.refreshTokenExpired.rawValue:
                return .interactionRequired
            case GIDSignInError.mismatchWithCurrentUser.rawValue: return .wrongAccount
            default: break
            }
        }
        #endif
        switch (failure.domain, failure.code) {
        case (NSURLErrorDomain, NSURLErrorCancelled): return .cancelled
        case (NSURLErrorDomain, _): return .offline
        case (NSOSStatusErrorDomain, Int(errSecInteractionNotAllowed)): return .locked
        case (AppAuthError.token, AppAuthError.invalidGrant): return .interactionRequired
        case (AppAuthError.http, let status): if let known = category(ofStatus: status) { return known }
        default: break
        }
        if let cause = failure.userInfo[NSUnderlyingErrorKey] as? Error { return category(of: cause) }
        return .authenticationFailed
    }

    private static func category(ofStatus status: Int) -> NativeIdentityError? {
        switch status {
        case 429: return .rateLimited
        case 408, 500...599: return .offline
        default: return nil
        }
    }

    private enum AppAuthError {
        static let token = "org.openid.appauth.oauth_token"
        static let http = "org.openid.appauth.remote-http"
        static let invalidGrant = -10
    }

    // MARK: Microsoft

    #if canImport(MSAL) && !SPOKE_LOCAL_MAC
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

    #if os(macOS)
    // MSAL needs an attached controller, but SwiftUI sheets can have just a content view.
    static func microsoftPresenter(in window: NSWindow) throws
        -> (viewController: NSViewController, detach: () -> Void) {
        if let existing = window.contentViewController, existing.viewIfLoaded?.window === window {
            return (existing, {})
        }
        guard let content = window.contentView else { throw NativeIdentityError.signInWindow }
        let anchor = NSViewController()
        let view = NSView(frame: .zero)
        anchor.view = view
        content.addSubview(view, positioned: .below, relativeTo: nil)
        return (anchor, { view.removeFromSuperview() })
    }
    #endif

    func signInMicrosoft(clientId: String, hint: String? = nil, presenting: IdentityPresenter) async throws -> NativeToken {
        #if os(macOS) && SPOKE_LOCAL_MAC
        guard Self.interactive == nil else { throw NativeIdentityError.busy }
        guard Self.registered(LocalMicrosoft.scheme) else {
            throw NativeIdentityError.configuration
        }
        Self.interactive = UUID()
        defer { Self.interactive = nil }
        return try await LocalMicrosoft().signIn(clientId: clientId, hint: hint, window: presenting)
        #elseif canImport(MSAL)
        guard Self.interactive == nil else { throw NativeIdentityError.busy }
        let attempt = UUID()
        Self.interactive = attempt
        defer { Self.interactive = nil }
        do {
            try Task.checkCancellation()
            let app = try microsoft(clientId)
            #if os(macOS)
            let controller = try Self.microsoftPresenter(in: presenting)
            defer { controller.detach() }
            let web = MSALWebviewParameters(authPresentationViewController: controller.viewController)
            #else
            let web = MSALWebviewParameters(authPresentationViewController: presenting)
            #endif
            web.webviewType = .authenticationSession
            let request = MSALInteractiveTokenParameters(scopes: Self.graphScopes, webviewParameters: web)
            request.promptType = hint == nil ? .selectAccount : .promptIfNecessary
            request.loginHint = hint
            let result = try await withTaskCancellationHandler {
                try await app.acquireToken(with: request)
            } onCancel: {
                Task { @MainActor in
                    while Self.interactive == attempt, !MSALPublicClientApplication.cancelCurrentWebAuthSession() {
                        try? await Task.sleep(for: .milliseconds(100))
                    }
                }
            }
            try Task.checkCancellation()
            return try microsoftToken(result)
        } catch { throw Self.category(of: error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func renewMicrosoft(clientId: String, subject: String, credential: Data?,
                        forceRefresh: Bool = false) async throws -> NativeToken {
        #if os(macOS) && SPOKE_LOCAL_MAC
        guard let credential, !credential.isEmpty else { throw NativeIdentityError.interactionRequired }
        return try await LocalMicrosoft().renew(clientId: clientId, subject: subject, credential: credential, forceRefresh: forceRefresh)
        #elseif canImport(MSAL)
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
        } catch { throw Self.category(of: error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func microsoftSubjects(clientId: String) throws -> [String] {
        #if os(macOS) && SPOKE_LOCAL_MAC
        // The local build keeps each account's cache in its own vault record.
        return []
        #elseif canImport(MSAL)
        do { return try microsoft(clientId).allAccounts().compactMap(\.identifier) } catch { throw Self.category(of: error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func disconnectMicrosoft(clientId: String, subject: String) throws {
        #if os(macOS) && SPOKE_LOCAL_MAC
        // Removing the vault record also removes this account's MSAL cache.
        return
        #elseif canImport(MSAL)
        guard !subject.isEmpty else { throw NativeIdentityError.wrongAccount }
        do {
            let app = try microsoft(clientId)
            if let account = try app.allAccounts().first(where: { $0.identifier == subject }) {
                try app.remove(account)
            }
        } catch { throw Self.category(of: error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    // MARK: Google

    func discardGoogleSession() {
        #if canImport(GoogleSignIn)
        if Self.googleCallbackScheme == nil { GIDSignIn.sharedInstance.signOut() }
        #endif
    }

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

    func signInGoogle(clientId: String, hint: String? = nil, presenting: IdentityPresenter) async throws -> NativeToken {
        #if canImport(GoogleSignIn)
        let scheme = clientId.split(separator: ".").reversed().joined(separator: ".").lowercased()
        guard clientId.hasSuffix(".apps.googleusercontent.com"), Self.registered(scheme) else {
            throw NativeIdentityError.configuration
        }
        #if os(macOS) && canImport(AppAuth)
        return try await MacGoogle.signIn(clientId: clientId, scheme: scheme, hint: hint, scope: Self.gmailScope)
        #else
        guard Self.googleCallbackScheme == nil else { throw NativeIdentityError.busy }
        Self.googleCallbackScheme = scheme
        defer { Self.googleCallbackScheme = nil }
        do {
            try Task.checkCancellation()
            let sdk = GIDSignIn.sharedInstance
            sdk.configuration = GIDConfiguration(clientID: clientId)
            // Google saves a single last user. Never restore it for another mailbox.
            defer { sdk.signOut() }
            let result = try await sdk.signIn(withPresenting: presenting, hint: hint,
                                              additionalScopes: ["openid", Self.gmailScope])
            try Task.checkCancellation()
            guard let subject = result.user.userID else { throw NativeIdentityError.wrongAccount }
            return try googleToken(result.user, clientId: clientId, subject: subject)
        } catch { throw Self.category(of: error) }
        #endif
        #else
        throw NativeIdentityError.unavailable
        #endif
    }

    func renewGoogle(clientId: String, subject: String, credential: Data, forceRefresh: Bool) async throws -> NativeToken {
        #if canImport(GoogleSignIn)
        #if os(macOS) && canImport(AppAuth)
        if credential.starts(with: MacGoogle.format) {
            return try await MacGoogle.renew(clientId: clientId, subject: subject, credential: credential,
                                              forceRefresh: forceRefresh, scope: Self.gmailScope)
        }
        #endif
        do {
            try Task.checkCancellation()
            guard let user = try? NSKeyedUnarchiver.unarchivedObject(
                ofClass: GIDGoogleUser.self, from: credential
            ) else { throw NativeIdentityError.interactionRequired }
            try checkGoogle(user, clientId: clientId, subject: subject)
            if forceRefresh {
                // After a 401, the token's expiry alone cannot tell us whether it is valid.
                // Refresh only the session decoded for this mailbox.
                guard let session = user.fetcherAuthorizer as? GTMAppAuth.AuthSession else {
                    throw NativeIdentityError.interactionRequired
                }
                session.authState.setNeedsTokenRefresh()
                try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
                    session.authState.performAction(freshTokens: { access, _, error in
                        if let error { done.resume(throwing: error) }
                        else if access?.isEmpty == false { done.resume() }
                        else { done.resume(throwing: NativeIdentityError.interactionRequired) }
                    }, additionalRefreshParameters: nil)
                }
                try Task.checkCancellation()
                return try googleToken(user, clientId: clientId, subject: subject)
            }
            let refreshed = try await user.refreshTokensIfNeeded()
            try Task.checkCancellation()
            return try googleToken(refreshed, clientId: clientId, subject: subject)
        } catch { throw Self.category(of: error) }
        #else
        throw NativeIdentityError.unavailable
        #endif
    }
}
