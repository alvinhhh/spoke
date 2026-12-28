#if os(macOS) && (SPOKE_LOCAL_MAC || SPOKE_TEST_HOST)
import AppKit
import AuthenticationServices
import Darwin

protocol LocalSignInMessage: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {}
extension LocalSignInMessage {
    var description: String { "Microsoft sign-in (redacted)" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Without an Apple team, MSAL's shared Apple keychain group is unavailable.
/// Use a separate in-memory MSAL session and store its cache with the mailbox.
@MainActor
final class LocalMicrosoft {
    static let scheme = "msauth.org.spoke.mail.mac"
    private static let redirect = "\(scheme)://auth"
    private var anchor: BrowserAnchor?
    private var browser: ASWebAuthenticationSession?
    private var reply: CheckedContinuation<URL, Error>?

    func signIn(clientId: String, hint: String?, window: NSWindow) async throws -> NativeToken {
        anchor = BrowserAnchor(window)
        defer { anchor = nil }
        return try await run(.init(clientId: clientId, hint: hint, subject: nil, cache: nil, forceRefresh: false))
    }

    func renew(clientId: String, subject: String, credential: Data, forceRefresh: Bool) async throws -> NativeToken {
        guard !subject.isEmpty, !credential.isEmpty else { throw NativeIdentityError.interactionRequired }
        return try await run(.init(clientId: clientId, hint: nil, subject: subject, cache: credential, forceRefresh: forceRefresh))
    }

    struct Request: Encodable, Sendable, LocalSignInMessage {
        let clientId: String
        let hint: String?
        let subject: String?
        let cache: Data?
        let forceRefresh: Bool
    }

    struct Response: Decodable, Sendable, LocalSignInMessage {
        let url: URL?
        let error: String?
        let accessToken: String?
        let subject: String?
        let expiresAt: Int64?
        let cache: Data?

        func check() throws {
            switch error {
            case nil: return
            case "cancelled": throw NativeIdentityError.cancelled
            case "signInTimeout": throw NativeIdentityError.signInTimeout
            case "wrongAccount": throw NativeIdentityError.wrongAccount
            case "denied": throw NativeIdentityError.missingConsent
            case "unauthorized": throw NativeIdentityError.interactionRequired
            case "registration": throw NativeIdentityError.configuration
            case "offline": throw NativeIdentityError.offline
            case "rateLimited": throw NativeIdentityError.rateLimited
            default: throw NativeIdentityError.unavailable
            }
        }

        func token(for expected: String?) throws -> NativeToken {
            try check()
            guard url == nil, let accessToken, !accessToken.isEmpty, let cache, !cache.isEmpty,
                  let expiresAt, expiresAt > Int64(Date().timeIntervalSince1970),
                  let subject, !subject.isEmpty else { throw NativeIdentityError.interactionRequired }
            guard expected == nil || expected == subject else { throw NativeIdentityError.wrongAccount }
            return NativeToken(accessToken: accessToken, subject: subject, expiresAt: expiresAt, credential: cache)
        }
    }

    private func run(_ request: Request) async throws -> NativeToken {
        guard MailRun.usesCredentials, Bundle.main.bundleIdentifier == "org.spoke.mail.mac",
              UUID(uuidString: request.clientId) != nil,
              let executable = Bundle.main.url(forAuxiliaryExecutable: "spoke-signin") else {
            throw NativeIdentityError.configuration
        }
        let channel = SignInChannel(executable: executable)
        return try await withTaskCancellationHandler {
            defer { channel.close() }
            try Task.checkCancellation()
            let first = try await channel.exchange(request)
            try Task.checkCancellation()
            if request.subject != nil { return try first.token(for: request.subject) }
            try first.check()
            guard let url = first.url, let state = Self.state(in: url, clientId: request.clientId) else {
                throw NativeIdentityError.configuration
            }
            let callback = try await present(url)
            try Task.checkCancellation()
            guard Self.accepts(callback, state: state) else { throw NativeIdentityError.authenticationFailed }
            let result = try await channel.exchange(["callback": callback.absoluteString])
            try Task.checkCancellation()
            return try result.token(for: nil)
        } onCancel: {
            channel.close()
            Task { @MainActor in self.finish(.failure(NativeIdentityError.cancelled)) }
        }
    }

    // Only the registered authority may open a page, and only its matching answer
    // can return to the MSAL instance holding this request's verifier.
    static func state(in url: URL, clientId: String) -> String? {
        guard let page = URLComponents(url: url, resolvingAgainstBaseURL: false),
              page.scheme == "https", page.host == "login.microsoftonline.com",
              page.user == nil, page.password == nil, page.port == nil, page.fragment == nil,
              page.path.lowercased() == "/common/oauth2/v2.0/authorize",
              page.single("client_id")?.lowercased() == clientId.lowercased(),
              page.single("redirect_uri") == redirect, page.single("response_type") == "code",
              page.single("code_challenge_method") == "S256", page.single("code_challenge") != nil else { return nil }
        return page.single("state")
    }

    static func accepts(_ url: URL, state: String) -> Bool {
        guard let callback = URLComponents(url: url, resolvingAgainstBaseURL: false),
              callback.scheme == scheme, callback.host == "auth",
              callback.path.isEmpty || callback.path == "/", callback.port == nil,
              callback.user == nil, callback.password == nil, (callback.fragment ?? "").isEmpty,
              callback.single("state") == state else { return false }
        let results = callback.queryItems?.filter { $0.name == "code" || $0.name == "error" } ?? []
        return results.count == 1 && !(results[0].value ?? "").isEmpty
    }

    private final class BrowserAnchor: NSObject, ASWebAuthenticationPresentationContextProviding {
        let window: NSWindow
        init(_ window: NSWindow) { self.window = window }
        func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor { window }
    }

    private func present(_ url: URL) async throws -> URL {
        try Task.checkCancellation()
        let timeout = Task {
            try await Task.sleep(for: .seconds(300))
            finish(.failure(NativeIdentityError.signInTimeout))
        }
        defer { timeout.cancel() }
        return try await withCheckedThrowingContinuation { continuation in
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: Self.scheme) { [weak self] url, error in
                Task { @MainActor in
                    if let url, error == nil { self?.finish(.success(url)) }
                    else if (error as? ASWebAuthenticationSessionError)?.code == .canceledLogin {
                        self?.finish(.failure(NativeIdentityError.cancelled))
                    } else { self?.finish(.failure(NativeIdentityError.unavailable)) }
                }
            }
            session.presentationContextProvider = anchor
            session.prefersEphemeralWebBrowserSession = true
            reply = continuation
            browser = session
            if !session.start() { finish(.failure(NativeIdentityError.unavailable)) }
        }
    }

    private func finish(_ result: Result<URL, Error>) {
        guard let continuation = reply else { return }
        reply = nil
        browser?.cancel()
        browser = nil
        continuation.resume(with: result)
    }
}

private extension URLComponents {
    func single(_ name: String) -> String? {
        let matches = queryItems?.filter { $0.name == name } ?? []
        guard matches.count == 1, let value = matches[0].value, !value.isEmpty else { return nil }
        return value
    }
}

/// One short-lived helper per login or renewal. Credentials and authorization
/// codes travel over an anonymous socket, never through arguments or a file.
final class SignInChannel: @unchecked Sendable {
    private let executable: URL
    private let queue = DispatchQueue(label: "org.spoke.mail.signin", qos: .userInitiated)
    private let process = Process()
    private let lock = NSLock()
    private var closed = false
    private var socket: Int32 = -1
    private static let limit = 1 << 20

    init(executable: URL) { self.executable = executable }

    func exchange<T: Encodable & Sendable>(_ message: T) async throws -> LocalMicrosoft.Response {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { [self] in
                do {
                    var data = try JSONEncoder().encode(message)
                    guard data.count < Self.limit else { throw NativeIdentityError.unavailable }
                    data.append(10)
                    let fd = try open()
                    try data.withUnsafeBytes { bytes in
                        var offset = 0
                        while offset < bytes.count {
                            let n = Darwin.write(fd, bytes.baseAddress!.advanced(by: offset), bytes.count - offset)
                            if n < 0 && errno == EINTR { continue }
                            guard n > 0 else { throw NativeIdentityError.unavailable }
                            offset += n
                        }
                    }
                    let line = try readLine(fd)
                    let response = try JSONDecoder().decode(LocalMicrosoft.Response.self, from: line)
                    if response.url == nil {
                        try finishReading(fd)
                    } else if response.error != nil || response.accessToken != nil ||
                                response.subject != nil || response.expiresAt != nil || response.cache != nil {
                        throw NativeIdentityError.unavailable
                    }
                    continuation.resume(returning: response)
                } catch {
                    let issue = error as? NativeIdentityError ?? .unavailable
                    continuation.resume(throwing: lock.withLock { closed } ? NativeIdentityError.cancelled : issue)
                }
            }
        }
    }

    // The helper handles one sign-in, then exits. Only a browser challenge
    // leaves the socket open for a callback. An extra line can arrive in a
    // separate read even when the helper wrote both lines at once.
    private func finishReading(_ fd: Int32) throws {
        shutdown(fd, SHUT_WR)
        var byte: UInt8 = 0
        while true {
            let count = Darwin.read(fd, &byte, 1)
            if count < 0 && errno == EINTR { continue }
            guard count == 0 else { throw NativeIdentityError.unavailable }
            if lock.withLock({ closed }) { throw NativeIdentityError.cancelled }
            return
        }
    }

    private func readLine(_ fd: Int32) throws -> Data {
        var line = Data()
        var buffer = [UInt8](repeating: 0, count: 8192)
        while line.count < Self.limit {
            let count = Darwin.read(fd, &buffer, buffer.count)
            if count < 0 && errno == EINTR { continue }
            if count == 0 && line.isEmpty { throw NativeIdentityError.configuration }
            guard count > 0, count <= Self.limit - line.count else { throw NativeIdentityError.unavailable }
            if let end = buffer[..<count].firstIndex(of: 10) {
                guard end == count - 1 else { throw NativeIdentityError.unavailable }
                line.append(contentsOf: buffer[..<end])
                return line
            }
            line.append(contentsOf: buffer[..<count])
        }
        throw NativeIdentityError.unavailable
    }

    private func open() throws -> Int32 {
        let existing = try lock.withLock {
            guard !closed else { throw NativeIdentityError.cancelled }
            return socket
        }
        if existing != -1 { return existing }
        var ends: [Int32] = [-1, -1]
        guard socketpair(AF_UNIX, SOCK_STREAM, 0, &ends) == 0 else { throw NativeIdentityError.unavailable }
        let child = FileHandle(fileDescriptor: ends[1], closeOnDealloc: true)
        defer { try? child.close() }
        do {
            var on: Int32 = 1
            var timeout = timeval(tv_sec: 130, tv_usec: 0)
            let size = socklen_t(MemoryLayout.size(ofValue: timeout))
            guard fcntl(ends[0], F_SETFD, FD_CLOEXEC) == 0, fcntl(ends[1], F_SETFD, FD_CLOEXEC) == 0,
                  setsockopt(ends[0], SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size)) == 0,
                  setsockopt(ends[0], SOL_SOCKET, SO_RCVTIMEO, &timeout, size) == 0,
                  setsockopt(ends[0], SOL_SOCKET, SO_SNDTIMEO, &timeout, size) == 0 else {
                throw NativeIdentityError.unavailable
            }
            process.executableURL = executable
            process.environment = [:]
            process.currentDirectoryURL = executable.deletingLastPathComponent()
            process.standardInput = child
            process.standardOutput = child
            process.standardError = FileHandle.nullDevice
            do { try process.run() }
            catch { throw NativeIdentityError.configuration }
            return try lock.withLock {
                guard !closed else { throw NativeIdentityError.cancelled }
                socket = ends[0]
                return socket
            }
        } catch {
            Darwin.close(ends[0])
            throw error
        }
    }

    func close() {
        lock.withLock {
            guard !closed else { return }
            closed = true
            let fd = socket
            if fd != -1 { shutdown(fd, SHUT_RDWR) }
            queue.async { [self] in
                if fd != -1 { Darwin.close(fd) }
                if process.isRunning { process.terminate() }
            }
        }
    }
}
#endif
