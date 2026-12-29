import AppAuth
import Foundation

// The browser and the token service run in memory. No registered client or account is used.
private let client = "test.apps.googleusercontent.com"
private let scheme = "com.googleusercontent.apps.test"
private let scope = "https://www.googleapis.com/auth/gmail.modify"

private final class TokenService: URLProtocol {
    private static let lock = NSLock()
    private static var replies = [Data]()

    static func enqueue(subject: String, nonce: String?, mailbox: Bool = true) throws {
        let now = Int(Date().timeIntervalSince1970)
        var claims: [String: Any] = ["iss": "https://accounts.google.com", "sub": subject,
                                     "aud": "test.apps.googleusercontent.com", "iat": now, "exp": now + 3600]
        claims["nonce"] = nonce
        func part(_ fields: [String: Any]) throws -> String {
            try JSONSerialization.data(withJSONObject: fields).base64EncodedString()
                .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
                .replacingOccurrences(of: "=", with: "")
        }
        // AppAuth takes ID tokens directly from the configured token endpoint.
        let id = try part(["alg": "RS256"]) + "." + part(claims) + ".Zml4dHVyZQ"
        var reply: [String: Any] = ["token_type": "Bearer", "expires_in": 3600, "id_token": id,
                                    "scope": mailbox ? "openid " + scope : "openid",
                                    "access_token": nonce == nil ? "renewed" : "initial"]
        if nonce != nil { reply["refresh_token"] = "fixture-refresh" }
        let data = try JSONSerialization.data(withJSONObject: reply)
        lock.withLock { replies.append(data) }
    }

    static var remaining: Int { lock.withLock { replies.count } }
    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        precondition(request.httpMethod == "POST" && request.url?.absoluteString == "https://oauth2.googleapis.com/token")
        let data = Self.lock.withLock { Self.replies.removeFirst() }
        let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: "HTTP/1.1",
                                      headerFields: ["Content-Type": "application/json"])!
        client!.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client!.urlProtocol(self, didLoad: data)
        client!.urlProtocolDidFinishLoading(self)
    }
    override func stopLoading() {}
}

@main @MainActor
private enum GoogleChecks {
    private static var opened: URL?
    private static func signIn(timeout: Duration = .seconds(3)) async throws -> NativeToken {
        try await MacGoogle.signIn(clientId: client, scheme: scheme, hint: "a@example.test", scope: scope, timeout: timeout) {
            opened = $0
            return true
        }
    }

    private static func begin() async -> (Task<NativeToken, Error>, String, String) {
        opened = nil
        let attempt = Task { try await signIn() }
        for _ in 0..<100 where opened == nil { try? await Task.sleep(for: .milliseconds(10)) }
        guard let opened, opened.host == "accounts.google.com", opened.scheme == "https",
              let items = URLComponents(url: opened, resolvingAgainstBaseURL: false)?.queryItems else {
            fatalError("No browser request")
        }
        let query = Dictionary(uniqueKeysWithValues: items.map { ($0.name, $0.value ?? "") })
        precondition(query["client_id"] == client && query["login_hint"] == "a@example.test")
        precondition(query["redirect_uri"] == scheme + ":/oauth2callback" && query["response_type"] == "code")
        precondition(Set(query["scope"]!.components(separatedBy: " ")) == ["openid", scope])
        precondition(query["code_challenge_method"] == "S256" && !query["code_challenge"]!.isEmpty)
        precondition(query["client_secret"] == nil && query["code_verifier"] == nil)
        precondition(!query["state"]!.isEmpty && !query["nonce"]!.isEmpty)
        return (attempt, query["state"]!, query["nonce"]!)
    }

    private static func reply(_ state: String, result: String = "code=fake") -> Bool {
        NativeIdentity.handle(url: URL(string: scheme + ":/oauth2callback?state=" + state + "&" + result)!)
    }

    private static func expect(_ expected: NativeIdentityError, _ operation: () async throws -> NativeToken) async {
        do { _ = try await operation(); fatalError("Unexpected grant") }
        catch { precondition(NativeIdentity.category(of: error) == expected, "Expected \(expected), got \(NativeIdentity.category(of: error))") }
    }

    static func main() async throws {
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [TokenService.self]
        OIDURLSessionProvider.setSession(URLSession(configuration: config))
        await expect(.signInBrowser) {
            try await MacGoogle.signIn(clientId: client, scheme: scheme, hint: nil, scope: scope, timeout: .seconds(1)) { _ in false }
        }
        await expect(.signInTimeout) { try await signIn(timeout: .milliseconds(30)) }
        let (cancelled, old, _) = await begin()
        await expect(.busy) { try await signIn() }
        cancelled.cancel()
        await expect(.cancelled) { try await cancelled.value }
        let (denied, current, _) = await begin()
        precondition(!reply(old) && reply(current, result: "error=access_denied"))
        await expect(.missingConsent) { try await denied.value }
        let (partial, limited, nonce) = await begin()
        try TokenService.enqueue(subject: "one", nonce: nonce, mailbox: false)
        precondition(reply(limited))
        await expect(.missingConsent) { try await partial.value }
        let (success, state, challenge) = await begin()
        try TokenService.enqueue(subject: "one", nonce: challenge)
        precondition(!reply(limited) && !reply(state, result: "code=fake#unexpected"))
        precondition(reply(state, result: "code=fake#"))
        let token = try await success.value
        precondition(token.subject == "one" && token.accessToken == "initial" && !reply(state))
        let identity = NativeIdentity()
        func renew(_ credential: Data, subject: String = "one", force: Bool = true) async throws -> NativeToken {
            try await identity.renewGoogle(clientId: client, subject: subject, credential: credential, forceRefresh: force)
        }
        let credential = token.credential!
        await expect(.wrongAccount) { try await renew(credential, subject: "two") }
        let cached = try await renew(credential, force: false)
        precondition(cached.accessToken == token.accessToken)
        try TokenService.enqueue(subject: "one", nonce: nil)
        let refreshed = try await renew(credential)
        precondition(refreshed.accessToken == "renewed")
        try TokenService.enqueue(subject: "two", nonce: nil)
        await expect(.wrongAccount) { try await renew(refreshed.credential!) }
        precondition(TokenService.remaining == 0)
        print("Mac browser sign-in, cancellation, retry, consent, refresh and mailbox isolation passed.")
    }
}
