#if os(macOS)
import AppKit

// A tab may return after Cancel, or after a different mailbox has started setup.
// Reject stale tabs before AppAuth can consume the current authorization.
struct GoogleReturn {
    let scheme: String
    let state: String

    func accepts(_ url: URL) -> Bool {
        guard !state.isEmpty, !scheme.isEmpty,
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme?.lowercased() == scheme, parts.host == nil, parts.user == nil,
              parts.password == nil, parts.port == nil, parts.fragment?.isEmpty != false,
              parts.percentEncodedPath == "/oauth2callback",
              let items = parts.queryItems else { return false }
        let states = items.filter { $0.name == "state" }
        let results = items.filter { $0.name == "code" || $0.name == "error" }
        return states.count == 1 && states[0].value == state &&
            results.count == 1 && results[0].value?.isEmpty == false
    }
}

#if canImport(AppAuth) && canImport(GoogleSignIn)
import AppAuth
import GTMAppAuth

// Open a normal browser tab. The user owns the tab, Spoke owns the pending
// request. AppAuth generates and checks the state, nonce and PKCE challenge.
private final class DefaultBrowser: NSObject, OIDExternalUserAgent {
    let open: (URL) -> Bool

    init(open: @escaping (URL) -> Bool) { self.open = open }

    func present(_ request: OIDExternalUserAgentRequest, session: OIDExternalUserAgentSession) -> Bool {
        guard let url = request.externalUserAgentRequestURL(),
              url.scheme == "https", url.host == "accounts.google.com" else { return false }
        return open(url)
    }

    func dismiss(animated: Bool, completion: @escaping () -> Void) {
        completion()
    }
}

@MainActor
final class MacGoogle {
    static let format = Data("Spoke.AppAuth.1\n".utf8)
    private static let authorization = URL(string: "https://accounts.google.com/o/oauth2/v2/auth")!
    private static let tokenEndpoint = URL(string: "https://oauth2.googleapis.com/token")!
    private static let issuer = URL(string: "https://accounts.google.com")!
    private static var active: MacGoogle?

    private let callback: GoogleReturn
    private var session: OIDExternalUserAgentSession?
    private var waiting: CheckedContinuation<OIDAuthState, Error>?

    private init(callback: GoogleReturn) {
        self.callback = callback
    }

    static func handle(_ url: URL) -> Bool {
        guard let flow = active, flow.callback.accepts(url), let session = flow.session else { return false }
        do {
            try session.resumeExternalUserAgentFlow(url)
            return true
        } catch { return false }
    }

    static func signIn(clientId: String, scheme: String, hint: String?, scope: String,
                       timeout: Duration = .seconds(300),
                       open: @escaping (URL) -> Bool = { NSWorkspace.shared.open($0) }) async throws -> NativeToken {
        guard active == nil else { throw NativeIdentityError.busy }
        guard let redirect = URL(string: scheme + ":/oauth2callback") else { throw NativeIdentityError.configuration }
        let config = OIDServiceConfiguration(authorizationEndpoint: authorization, tokenEndpoint: tokenEndpoint, issuer: issuer)
        var parameters = ["access_type": "offline", "prompt": "consent"]
        if let hint, !hint.isEmpty { parameters["login_hint"] = hint }
        let request = OIDAuthorizationRequest(configuration: config, clientId: clientId, scopes: ["openid", scope],
                                              redirectURL: redirect, responseType: OIDResponseTypeCode,
                                              additionalParameters: parameters)
        guard let state = request.state, !state.isEmpty else { throw NativeIdentityError.configuration }
        let flow = MacGoogle(callback: GoogleReturn(scheme: scheme, state: state))
        active = flow
        defer { if active === flow { active = nil } }
        let grant = try await flow.authorize(request, timeout: timeout, browser: DefaultBrowser(open: open))
        try Task.checkCancellation()
        return try token(GTMAppAuth.AuthSession(authState: grant), clientId: clientId, expected: nil, scope: scope)
    }

    private func authorize(_ request: OIDAuthorizationRequest, timeout: Duration, browser: DefaultBrowser) async throws -> OIDAuthState {
        let timer = Task {
            try await Task.sleep(for: timeout)
            finish(.failure(NativeIdentityError.signInTimeout))
        }
        defer { timer.cancel() }
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { continuation in
                waiting = continuation
                session = OIDAuthState.authState(byPresenting: request, externalUserAgent: browser) { [weak self] grant, error in
                    Task { @MainActor in
                        if let grant {
                            self?.finish(.success(grant))
                        } else if let failure = error as NSError? {
                            let reason: NativeIdentityError
                            switch (failure.domain, failure.code) {
                            case (OIDGeneralErrorDomain, OIDErrorCode.safariOpenError.rawValue),
                                 (OIDGeneralErrorDomain, OIDErrorCode.browserOpenError.rawValue):
                                reason = .signInBrowser
                            case (OIDOAuthAuthorizationErrorDomain, OIDErrorCodeOAuth.accessDenied.rawValue):
                                reason = .missingConsent
                            default: reason = NativeIdentity.category(of: failure)
                            }
                            self?.finish(.failure(reason))
                        } else {
                            self?.finish(.failure(NativeIdentityError.authenticationFailed))
                        }
                    }
                }
            }
        } onCancel: {
            Task { @MainActor in self.finish(.failure(CancellationError())) }
        }
    }

    private func finish(_ result: Result<OIDAuthState, Error>) {
        guard let waiting else { return }
        self.waiting = nil
        if Self.active === self { Self.active = nil }
        let previous = session
        session = nil
        if case .failure = result { previous?.cancel() }
        waiting.resume(with: result)
    }

    private static func check(_ session: GTMAppAuth.AuthSession, clientId: String, expected: String?, scope: String) throws -> String {
        let state = session.authState
        let request = state.lastAuthorizationResponse.request
        guard request.clientID == clientId, request.configuration.tokenEndpoint == tokenEndpoint,
              request.configuration.authorizationEndpoint == authorization, request.configuration.issuer == issuer,
              let subject = session.userID, !subject.isEmpty, expected == nil || expected == subject else {
            throw NativeIdentityError.wrongAccount
        }
        guard state.scope?.split(separator: " ").contains(Substring(scope)) == true else {
            throw NativeIdentityError.missingConsent
        }
        return subject
    }

    private static func token(_ session: GTMAppAuth.AuthSession, clientId: String, expected: String?, scope: String) throws -> NativeToken {
        let subject = try check(session, clientId: clientId, expected: expected, scope: scope)
        guard let response = session.authState.lastTokenResponse,
              let access = response.accessToken, !access.isEmpty,
              let expiry = response.accessTokenExpirationDate, expiry > Date(),
              session.authState.refreshToken?.isEmpty == false else {
            throw NativeIdentityError.interactionRequired
        }
        let archive = try NSKeyedArchiver.archivedData(withRootObject: session, requiringSecureCoding: true)
        return NativeToken(accessToken: access, subject: subject, expiresAt: Int64(expiry.timeIntervalSince1970),
                           credential: format + archive)
    }

    static func renew(clientId: String, subject: String, credential: Data, forceRefresh: Bool, scope: String) async throws -> NativeToken {
        guard let session = try? NSKeyedUnarchiver.unarchivedObject(ofClass: GTMAppAuth.AuthSession.self,
                                                                     from: Data(credential.dropFirst(format.count))) else {
            throw NativeIdentityError.interactionRequired
        }
        _ = try check(session, clientId: clientId, expected: subject, scope: scope)
        if forceRefresh { session.authState.setNeedsTokenRefresh() }
        do {
            try Task.checkCancellation()
            try await withCheckedThrowingContinuation { (done: CheckedContinuation<Void, Error>) in
                session.authState.performAction(freshTokens: { access, _, error in
                    if let error { done.resume(throwing: error) }
                    else if access?.isEmpty == false { done.resume() }
                    else { done.resume(throwing: NativeIdentityError.interactionRequired) }
                }, additionalRefreshParameters: nil)
            }
            try Task.checkCancellation()
            let updated = GTMAppAuth.AuthSession(authState: session.authState, userID: subject)
            return try token(updated, clientId: clientId, expected: subject, scope: scope)
        } catch { throw NativeIdentity.category(of: error) }
    }
}
#endif
#endif
