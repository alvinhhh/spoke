import Foundation
#if os(macOS)
import AppKit
#else
import UIKit
#endif

protocol AccountEngine: Sendable {
    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T
    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws
}
extension MailEngine: AccountEngine {}

extension MailRequest: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    var description: String { "MailRequest(\(op))" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: ["op": op]) }
}

@MainActor
struct AccountHost {
    var identity: any IdentityProviding = NativeIdentity()
    var vault = KeyVault.system
    var client: @MainActor (MailProvider) throws -> String = { try AccountHost.registeredClient($0) }
    var presenter: @MainActor () throws -> IdentityPresenter = { try AccountHost.presenterForSignIn() }
    var now: @MainActor () -> Date = { Date() }

    static func registeredClient(_ provider: MailProvider) throws -> String {
        #if SPOKE_DEVELOPMENT
        throw MailFailure(code: "registration")
        #else
        let key: String
        switch provider {
        case .gmail:
            #if os(macOS) && SPOKE_LOCAL_MAC
            // GoogleSignIn writes its session to the signed app's Keychain group.
            guard KeyVault.useDataProtection else { throw MailFailure(code: "registration") }
            #endif
            key = "SpokeGoogleClientID"
        case .graph: key = "SpokeMicrosoftClientID"
        case .imap, .pop3: throw MailFailure(code: "unavailable")
        }
        guard let value = Bundle.main.object(forInfoDictionaryKey: key) as? String, !value.isEmpty else {
            throw MailFailure(code: "registration")
        }
        return value
        #endif
    }

    #if os(macOS)
    static func signInWindow(key: NSWindow?, main: NSWindow?, visible: [NSWindow]) throws -> NSWindow {
        // An accessibility action or a browser switch can leave the app without a key window.
        let front = key.flatMap { $0 is NSPanel && $0.sheetParent == nil ? nil : $0 }
        guard var window = front ?? main ?? visible.first(where: {
            !($0 is NSPanel) && !$0.isMiniaturized && ($0.canBecomeMain || $0.styleMask.contains(.titled))
        }) else {
            throw MailFailure(code: "signInWindow")
        }
        while let sheet = window.attachedSheet { window = sheet }
        return window
    }
    #endif

    private static func presenterForSignIn() throws -> IdentityPresenter {
        #if os(macOS)
        return try signInWindow(key: NSApp.keyWindow, main: NSApp.mainWindow, visible: NSApp.orderedWindows.filter(\.isVisible))
        #else
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var view = scenes.first(where: { $0.activationState == .foregroundActive })?.keyWindow?.rootViewController else {
            throw MailFailure(code: "signInWindow")
        }
        while let presented = view.presentedViewController { view = presented }
        return view
        #endif
    }
}

/// The OS store holds SDK account identifiers, refresh material and server
/// passwords. Provider requests receive only the credentials they need.
@MainActor
final class AccountAccess {
    private struct Credential: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
        let provider: MailProvider
        let client: String
        let subject: String
        let credential: Data?
        var server: MailServerSettings?

        var description: String { "Credential(redacted)" }
        var debugDescription: String { description }
        var customMirror: Mirror { Mirror(self, children: [:]) }
    }

    private struct Attempt: Codable, Sendable {
        let client: String
        let before: [String]
        let started: Date
    }

    private struct Binding: Hashable {
        let client, subject: String

        init(_ client: String, _ subject: String) {
            self.client = client.lowercased()
            self.subject = subject.lowercased()
        }
    }

    @MainActor
    private final class Renewal {
        let task: Task<String, Error>
        private var callers = 0

        init(_ task: Task<String, Error>) { self.task = task }

        func token() async throws -> String {
            callers += 1
            return try await withTaskCancellationHandler {
                try await task.value
            } onCancel: {
                Task { @MainActor in
                    self.callers -= 1
                    if self.callers == 0 { self.task.cancel() }
                }
            }
        }
    }

    private static let lateResultWindow: TimeInterval = 3600

    /// The only thing a sample account can have in the vault. A connected one has its sign-in as well.
    let endpointKeys: EndpointKeys
    private let host: AccountHost
    private let allowsSignIn: Bool
    private var active = [String: NativeToken]()
    private var refused = Set<String>()
    private var unsaved = [String: Credential]()
    private var renewals = [String: Renewal]()
    private var queues = [String: Task<Void, Never>]()
    private var signIn: Task<MailAccount, Error>?
    // A reconnect can keep the same mailbox ID and change only the SMTP
    // password. Drain requests using the old pair before probing its replacement.
    private var serverRequests = [String: Int]()
    private var connectingServer: String?
    private var serverDrained: CheckedContinuation<Void, Never>?
    private var cleanup: Task<Void, Error>?
    private var removals = 0

    init(host: AccountHost, allowsSignIn: Bool = true) {
        self.host = host
        self.allowsSignIn = allowsSignIn
        endpointKeys = EndpointKeys(vault: host.vault)
    }
    convenience init() { self.init(host: AccountHost()) }

    func offersSignIn(_ provider: MailProvider) -> Bool {
        guard allowsSignIn else { return false }
        switch provider {
        case .imap, .pop3: return true
        case .gmail, .graph: return (try? host.client(provider).isEmpty) == false
        }
    }

    func connect(_ provider: MailProvider, engine: any AccountEngine, existing: MailAccount? = nil,
                 loginHint: String? = nil) async throws -> MailAccount {
        let hint = existing?.email ?? loginHint
        return try await exclusively {
            switch provider {
            case .graph:
                return try await self.connectMicrosoft(self.host.client(provider), existing, engine, hint: hint)
            case .gmail:
                let client = try self.host.client(provider)
                let token = try await self.googleConsent(client, hint: hint)
                try Task.checkCancellation()
                guard !token.subject.isEmpty, token.credential?.isEmpty == false else {
                    throw NativeIdentityError.interactionRequired
                }
                return try await self.bind(token, provider, client, existing, engine)
            case .imap, .pop3:
                throw MailFailure(code: "unavailable")
            }
        }
    }

    func connect(_ settings: MailServerSettings, password: String, outgoingPassword: String? = nil,
                 engine: any AccountEngine, existing: MailAccount? = nil) async throws -> MailAccount {
        guard settings.provider.isStandard, let secret = MailPassword(incoming: password, outgoing: outgoingPassword) else {
            throw MailFailure(code: "invalid")
        }
        return try await exclusively {
            let email = settings.email.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            self.connectingServer = email
            defer { self.connectingServer = nil }
            if self.serverRequests[email] != nil {
                await withCheckedContinuation { self.serverDrained = $0 }
                try Task.checkCancellation()
            }
            let request = MailRequest(op: "prepareStandard", expectedId: existing?.id, settings: settings, appPassword: secret)
            return try await self.register(request, settings.provider, nil, existing, engine) { id in
                let server = try await self.server(of: id, engine)
                return Credential(provider: settings.provider, client: "", subject: "", credential: secret.stored, server: server)
            }
        }
    }

    func cancelSignIn() { signIn?.cancel() }

    func access(_ account: MailAccount, engine: any AccountEngine) async throws -> String {
        let id = account.id
        guard !account.sample else { throw MailFailure(code: "wrongAccount") }
        guard !account.provider.isStandard else { throw MailFailure(code: "unavailable") }
        if let token = current(id) { return token }
        try Task.checkCancellation()
        let renewal: Renewal
        if let shared = renewals[id], !shared.task.isCancelled {
            renewal = shared
        } else {
            renewal = Renewal(queue(id) { try await self.renew(account, engine) })
            renewals[id] = renewal
        }
        defer { if renewals[id] === renewal { renewals[id] = nil } }
        do { return try await renewal.token() } catch { throw Self.failure(for: error) ?? MailFailure(code: "internal") }
    }

    func invalidate(_ id: String) {
        active[id] = nil
        refused.insert(id)
    }

    func sync(_ account: MailAccount, background: Bool = false, inboxFirst: Bool = false,
              engine: any AccountEngine, isCurrent: @MainActor () -> Bool = { true }) async throws -> ProviderResult {
        let request = account.provider.isStandard
            ? MailRequest(op: "syncStandard", accountId: account.id, background: background)
            : MailRequest(op: background ? "backgroundSync" : "sync", accountId: account.id,
                          inboxFirst: account.provider == .graph && !background && inboxFirst ? true : nil)
        return try await update(account, request, engine, isCurrent: isCurrent)
    }

    /// An alert may refresh incoming mail. It cannot release an outgoing message.
    func checkReplies(_ account: MailAccount, engine: any AccountEngine) async throws -> ProviderResult {
        try await update(account, MailRequest(op: "checkReplies", accountId: account.id), engine)
    }

    func loadMessage(_ target: MessageLoad, engine: any AccountEngine,
                     isCurrent: @MainActor () -> Bool = { true }) async throws -> ProviderResult {
        let request = MailRequest(op: "loadMessage", accountId: target.key.accountId, threadId: target.key.threadId,
                                  messageId: target.messageId, messageRevision: target.revision)
        return try await update(target.account, request, engine, isCurrent: isCurrent)
    }

    private func update(_ account: MailAccount, _ command: MailRequest, _ engine: any AccountEngine,
                        isCurrent: @MainActor () -> Bool = { true }) async throws -> ProviderResult {
        var request = command
        if account.provider.isStandard {
            let email = account.email.lowercased()
            guard connectingServer != email else { throw MailFailure(code: "syncBusy") }
            serverRequests[email, default: 0] += 1
            defer {
                serverRequests[email]? -= 1
                if serverRequests[email] == 0 {
                    serverRequests[email] = nil
                    if connectingServer == email {
                        serverDrained?.resume()
                        serverDrained = nil
                    }
                }
            }
            let secret = try await password(for: account, engine)
            request.appPassword = command.op == "syncStandard" ? secret : secret.incomingOnly
            guard isCurrent() else { throw CancellationError() }
            return try await engine.extensionCall(request, lane: .sync)
        }
        request.token = try await access(account, engine: engine)
        guard isCurrent() else { throw CancellationError() }
        do {
            return try await engine.extensionCall(request, lane: .sync)
        } catch let error as MailFailure where error.code == "unauthorized" {
            invalidate(account.id)
            throw error
        }
    }

    func remove(_ account: MailAccount, discard: Bool, engine: any AccountEngine) async throws {
        guard signIn == nil else { throw MailFailure(code: "conflict") }
        removals += 1
        defer { removals -= 1 }
        let cleanup = cleanup
        do {
            try await queue(account.id) {
                _ = await cleanup?.result
                try await self.erase(account, discard: discard, engine)
            }.value
        } catch { throw Self.failure(for: error) ?? MailFailure(code: "internal") }
    }

    func reconcile(engine: any AccountEngine) async throws {
        guard signIn == nil, removals == 0 else { return }
        let task = cleanup ?? Task {
            // Neither cleanup waits for the other one to succeed.
            let endpoints = await Task { try await self.endpointKeys.reconcile(engine: engine) }.result
            try await self.clearLeftovers(engine)
            try endpoints.get()
        }
        cleanup = task
        defer { if cleanup == task { cleanup = nil } }
        do { try await task.value } catch { throw Self.failure(for: error) ?? MailFailure(code: "internal") }
    }

    // MARK: Signing in

    private func exclusively(_ work: @escaping @MainActor () async throws -> MailAccount) async throws -> MailAccount {
        // Both OAuth and manual server setup pass here before contacting a provider.
        guard allowsSignIn else { throw MailFailure(code: "unavailable") }
        guard signIn == nil, removals == 0 else { throw MailFailure(code: "conflict") }
        let cleanup = cleanup
        let task = Task {
            _ = await cleanup?.result
            try Task.checkCancellation()
            return try await work()
        }
        signIn = task
        defer { signIn = nil }
        do {
            return try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
        } catch { throw Self.failure(for: error) ?? error }
    }

    // An iOS system sheet may outlive setup. Never accept a grant after Cancel.
    private func googleConsent(_ client: String, hint: String?) async throws -> NativeToken {
        let presenter = try host.presenter()
        let (results, sender) = AsyncThrowingStream<NativeToken, Error>.makeStream()
        let attempt = Task { [identity = host.identity] in
            do {
                try Task.checkCancellation()
                let token = try await identity.signInGoogle(clientId: client, hint: hint, presenting: presenter)
                sender.yield(token)
                sender.finish()
            } catch NativeIdentityError.busy {
                sender.finish(throwing: MailFailure(code: "googleWindow"))
            } catch { sender.finish(throwing: error) }
        }
        defer { attempt.cancel() }
        var iterator = results.makeAsyncIterator()
        guard let token = try await iterator.next() else { throw CancellationError() }
        return token
    }

    private func connectMicrosoft(_ client: String, _ existing: MailAccount?, _ engine: any AccountEngine,
                                  hint: String?) async throws -> MailAccount {
        let presenter = try host.presenter()
        let attempt = Attempt(client: client, before: try host.identity.microsoftSubjects(clientId: client), started: host.now())
        let entry = try await vault { try $0.add(attempt: JSONEncoder().encode(attempt)) }
        do {
            let token = try await host.identity.signInMicrosoft(clientId: client, hint: hint, presenting: presenter)
            let account = try await bind(token, .graph, client, existing, engine)
            try? await vault { try $0.delete(entry) }
            return account
        } catch {
            await Task { try? await self.abandon(attempt, entry, engine) }.value
            throw error
        }
    }

    private func abandon(_ attempt: Attempt, _ entry: KeyVault.Item, _ engine: any AccountEngine) async throws {
        let added = try added(by: attempt)
        if !added.isEmpty {
            try release(added, of: attempt.client, keeping: try await bindings(of: try await accounts(engine)))
        }
        try await vault { try $0.delete(entry) }
    }

    private func bind(_ token: NativeToken, _ provider: MailProvider, _ client: String, _ existing: MailAccount?,
                      _ engine: any AccountEngine) async throws -> MailAccount {
        let request = MailRequest(op: "connect", provider: provider, token: token.accessToken, expectedId: existing?.id)
        return try await register(request, provider, token, existing, engine) { _ in
            Credential(provider: provider, client: client, subject: token.subject, credential: token.credential)
        }
    }

    private struct ServerEnrollment: Decodable, Sendable {
        let account: MailAccount
        let receipt: String?
    }

    private func register(_ request: MailRequest, _ provider: MailProvider, _ token: NativeToken?, _ existing: MailAccount?,
                          _ engine: any AccountEngine, _ record: @escaping @MainActor (String) async throws -> Credential) async throws -> MailAccount {
        let subject = token?.subject ?? ""
        if let existing { try await check(subject, for: existing.id) }
        let before = Set(try await accounts(engine).map(\.id))
        var registeredID: String?
        var canRollBack = existing == nil
        do {
            let account: MailAccount
            let receipt: String?
            if provider.isStandard {
                let enrollment: ServerEnrollment = try await engine.extensionCall(request, lane: .sync)
                account = enrollment.account
                receipt = enrollment.receipt
                if receipt != nil { canRollBack = false }
                guard before.contains(account.id) == (receipt != nil), receipt?.isEmpty != true else {
                    throw MailFailure(code: "conflict")
                }
            } else {
                account = try await engine.extensionCall(request, lane: .sync)
                receipt = nil
            }
            registeredID = account.id
            guard account.provider == provider, !account.sample, existing == nil || account.id == existing?.id else {
                throw MailFailure(code: "wrongAccount")
            }
            try Task.checkCancellation()
            try await queue(account.id) {
                try await self.check(subject, for: account.id)
                if provider == .gmail, existing == nil, before.contains(account.id) {
                    throw MailFailure(code: "googleAlreadyConnected")
                }
                let credential = try await record(account.id)
                if self.signIn?.isCancelled == true { throw CancellationError() }
                try await self.save(credential, for: account.id)
                // The per-account queue outlives cancellation of the sign-in
                // form. Once the password changes, finish restoring sync.
                if let receipt {
                    try await engine.extensionPerform(
                        MailRequest(op: "resumeStandard", accountId: account.id, receipt: receipt), lane: .sync)
                }
                self.forget(account.id)
                self.active[account.id] = token
            }.value
            return account
        } catch {
            if canRollBack {
                await Task { try? await self.undo(registeredID, provider: provider, keeping: before, engine) }.value
            }
            throw error
        }
    }

    private func undo(_ id: String?, provider: MailProvider, keeping before: Set<String>, _ engine: any AccountEngine) async throws {
        // Cancellation can lose the registration response. Only remove a
        // mailbox we can identify without guessing between new accounts.
        let candidates = try await accounts(engine).filter {
            !$0.sample && $0.provider == provider && !before.contains($0.id) && (id == nil || $0.id == id)
        }
        guard candidates.count == 1, let account = candidates.first else { return }
        try await engine.extensionPerform(MailRequest(op: "remove", accountId: account.id, discardUnsent: false), lane: .sync)
    }

    private func check(_ subject: String, for id: String) async throws {
        guard let record = try await load(id), !record.subject.isEmpty, record.subject != subject else { return }
        throw MailFailure(code: "wrongAccount")
    }

    private func server(of id: String, _ engine: any AccountEngine) async throws -> MailServerSettings {
        try await engine.extensionCall(MailRequest(op: "serverSettings", accountId: id), lane: .read)
    }

    func usesSeparateSMTPPassword(for account: MailAccount, settings: MailServerSettings) async throws -> Bool {
        guard !account.sample, account.provider.isStandard, settings.provider == account.provider,
              settings.email == account.email else { throw MailFailure(code: "wrongAccount") }
        try Task.checkCancellation()
        do {
            return try await queue(account.id) {
                // An absent entry can be replaced. A locked vault still throws.
                // Only a valid shared entry may suggest reusing a password.
                guard let record = try await self.load(account.id) else { return true }
                guard record.provider == account.provider, record.client.isEmpty, record.subject.isEmpty,
                      record.server == settings else { throw MailFailure(code: "wrongAccount") }
                guard let data = record.credential else { return true }
                return MailPassword.hasPairPrefix(data) || MailPassword(stored: data) == nil
            }.value
        } catch { throw Self.failure(for: error) ?? MailFailure(code: "internal") }
    }

    // MARK: Renewal

    private func password(for account: MailAccount, _ engine: any AccountEngine) async throws -> MailPassword {
        guard !account.sample else { throw MailFailure(code: "wrongAccount") }
        do {
            return try await queue(account.id) {
                guard let record = try await self.load(account.id), record.provider == account.provider,
                      record.client.isEmpty, record.subject.isEmpty, record.server?.provider == account.provider,
                      let data = record.credential, let secret = MailPassword(stored: data),
                      record.server == (try await self.server(of: account.id, engine)) else { throw MailFailure(code: "unauthorized") }
                return secret
            }.value
        } catch { throw Self.failure(for: error) ?? MailFailure(code: "internal") }
    }

    private func current(_ id: String) -> String? {
        guard let token = active[id], token.expiresAt > Int64(host.now().timeIntervalSince1970) + 90 else { return nil }
        return token.accessToken
    }

    private func renew(_ account: MailAccount, _ engine: any AccountEngine) async throws -> String {
        let id = account.id
        try Task.checkCancellation()
        if let token = current(id) { return token }
        let stored = try await load(id)
        guard let record = unsaved[id] ?? stored else { throw MailFailure(code: "unauthorized") }
        guard record.provider == account.provider else { throw MailFailure(code: "wrongAccount") }
        // Earlier Mac builds stored a desktop refresh token. Reconnect those
        // mailboxes before attempting to decode an Apple SDK credential.
        if record.provider == .gmail, record.subject.isEmpty { throw MailFailure(code: "unauthorized") }
        guard record.client == (try host.client(account.provider)) else { throw MailFailure(code: "wrongAccount") }
        let token = try await renewed(record, force: refused.contains(id))
        guard token.subject == record.subject else { throw MailFailure(code: "wrongAccount") }
        let request = MailRequest(op: "connect", provider: record.provider, token: token.accessToken, expectedId: id)
        do {
            let verified: MailAccount = try await engine.extensionCall(request, lane: .sync)
            guard verified.id == id else { throw MailFailure(code: "wrongAccount") }
        } catch let error as MailFailure where error.code == "unauthorized" {
            refused.insert(id)
            throw error
        }
        let update = Credential(provider: record.provider, client: record.client, subject: record.subject, credential: token.credential)
        forget(id)
        if update != stored {
            do { try await save(update, for: id) } catch { unsaved[id] = update }
        }
        active[id] = token
        return token.accessToken
    }

    private func renewed(_ record: Credential, force: Bool) async throws -> NativeToken {
        if record.provider == .graph {
            return try await host.identity.renewMicrosoft(clientId: record.client, subject: record.subject,
                                                          credential: record.credential, forceRefresh: force)
        }
        guard record.provider == .gmail else { throw MailFailure(code: "unavailable") }
        guard let secret = record.credential else { throw MailFailure(code: "unauthorized") }
        return try await host.identity.renewGoogle(clientId: record.client, subject: record.subject, credential: secret, forceRefresh: force)
    }

    // MARK: Removal and cleanup

    private func erase(_ account: MailAccount, discard: Bool, _ engine: any AccountEngine) async throws {
        let id = account.id
        var record: Credential?
        var isUnreadable = false
        var hasEndpoint = false
        if account.sample {
            hasEndpoint = (try? await EndpointClient(account: account, engine: engine, keys: endpointKeys).current()) != nil
        } else if let data = try await vault({ try $0.load(accountId: id) }) {
            record = try? Self.decode(data)
            isUnreadable = record == nil && account.provider == .graph
        }
        do {
            try await engine.extensionPerform(MailRequest(op: "remove", accountId: id, discardUnsent: discard), lane: .sync)
        } catch {
            guard let remaining = try? await accounts(engine), !remaining.contains(where: { $0.id == id }) else { throw error }
        }
        forget(id)
        guard !account.sample else {
            do { try await endpointKeys.forget(id) } catch { if hasEndpoint { throw MailFailure(code: "cleanup") } }
            return
        }
        // Neither deletion waits for the other one to succeed.
        var isClean = true
        do { try await endpointKeys.forget(id) } catch { isClean = false }
        do {
            if isUnreadable {
                let remaining = try await accounts(engine)
                let bound = try await bindings(of: remaining)
                try await releaseUnbound(keeping: bound, among: leftovers(keeping: remaining))
            } else if let record, record.provider == .graph {
                try host.identity.disconnectMicrosoft(clientId: record.client, subject: record.subject)
            }
            try await vault { try $0.remove(accountId: id) }
        } catch { isClean = false }
        guard isClean else { throw MailFailure(code: "cleanup") }
    }

    private func leftovers(keeping accounts: [MailAccount]) async throws -> [KeyVault.Item] {
        let ids = accounts.map(\.id)
        return try await vault { try $0.leftovers(keeping: ids) }
    }

    private func clearLeftovers(_ engine: any AccountEngine) async throws {
        host.identity.discardGoogleSession()
        let accounts = try await accounts(engine)
        let leftovers = try await leftovers(keeping: accounts)
        guard !leftovers.isEmpty else { return }
        let bound = try await bindings(of: accounts)
        var failure: Error?
        for item in leftovers {
            do { try await clear(item, keeping: bound, among: leftovers) } catch { failure = failure ?? error }
        }
        if let failure { throw failure }
    }

    private func clear(_ item: KeyVault.Item, keeping bound: Set<Binding>, among leftovers: [KeyVault.Item]) async throws {
        switch item.kind {
        case .root, .endpoint:
            break
        case .account:
            guard let data = try await vault({ try $0.read(item) }) else { return }
            if let record: Credential = try? Self.decode(data) {
                if record.provider == .graph { try release([record.subject], of: record.client, keeping: bound) }
            } else {
                try await releaseUnbound(keeping: bound, among: leftovers)
            }
        case .attempt:
            guard let attempt: Attempt = try await read(item) else { return }
            let added = try added(by: attempt)
            guard !added.isEmpty || host.now().timeIntervalSince(attempt.started) >= Self.lateResultWindow else { return }
            try release(added, of: attempt.client, keeping: bound)
        }
        try await vault { try $0.delete(item) }
    }

    private func added(by attempt: Attempt) throws -> [String] {
        let before = Set(attempt.before.map { $0.lowercased() })
        return try host.identity.microsoftSubjects(clientId: attempt.client).filter { !before.contains($0.lowercased()) }
    }

    // A damaged record cannot name its subject. Leave any additions since a
    // pending sign-in to that attempt's own cleanup, including late results.
    private func releaseUnbound(keeping bound: Set<Binding>, among leftovers: [KeyVault.Item]) async throws {
        let client = try host.client(.graph)
        guard !client.isEmpty, bound.allSatisfy({ $0.client == client.lowercased() }) else { throw KeyVault.Failure.invalidItem }
        var eligible: Set<String>?
        for item in leftovers where item.kind == .attempt {
            guard let attempt: Attempt = try await read(item) else { continue }
            guard !attempt.client.isEmpty else { throw KeyVault.Failure.invalidItem }
            guard attempt.client.lowercased() == client.lowercased() else { continue }
            let before = Set(attempt.before.map { $0.lowercased() })
            eligible = eligible?.intersection(before) ?? before
        }
        let subjects = try host.identity.microsoftSubjects(clientId: client).filter { eligible?.contains($0.lowercased()) ?? true }
        try release(subjects, of: client, keeping: bound)
    }

    private func release(_ subjects: [String], of client: String, keeping bound: Set<Binding>) throws {
        for subject in subjects where !bound.contains(Binding(client, subject)) {
            try host.identity.disconnectMicrosoft(clientId: client, subject: subject)
        }
    }

    private func bindings(of accounts: [MailAccount]) async throws -> Set<Binding> {
        var bound = Set<Binding>()
        for account in accounts where account.provider == .graph && !account.sample {
            guard let record = try await load(account.id), record.provider == .graph,
                  !record.client.isEmpty, !record.subject.isEmpty else { throw KeyVault.Failure.invalidItem }
            bound.insert(Binding(record.client, record.subject))
        }
        return bound
    }

    // MARK: Shared state

    private func queue<T: Sendable>(_ id: String, _ work: @escaping @MainActor () async throws -> T) -> Task<T, Error> {
        let previous = queues[id]
        let task = Task {
            await previous?.value
            return try await work()
        }
        queues[id] = Task { _ = await task.result }
        return task
    }

    private func forget(_ id: String) {
        active[id] = nil
        refused.remove(id)
        unsaved[id] = nil
    }

    private func accounts(_ engine: any AccountEngine) async throws -> [MailAccount] {
        try await engine.extensionCall(MailRequest(op: "accounts"), lane: .read)
    }

    private func vault<T: Sendable>(_ work: @escaping @Sendable (KeyVault) throws -> T) async throws -> T {
        let vault = host.vault
        return try await Task.detached { try work(vault) }.value
    }

    private func load(_ id: String) async throws -> Credential? {
        try await vault { try $0.load(accountId: id).map(Self.decode) }
    }

    private func read<T: Decodable & Sendable>(_ item: KeyVault.Item) async throws -> T? {
        try await vault { try $0.read(item).map(Self.decode) }
    }

    private func save(_ record: Credential, for id: String) async throws {
        try await vault { try $0.store(accountId: id, value: JSONEncoder().encode(record)) }
    }

    private nonisolated static func decode<T: Decodable>(_ data: Data) throws -> T {
        do { return try JSONDecoder().decode(T.self, from: data) } catch { throw KeyVault.Failure.invalidItem }
    }

    private static func failure(for error: Error) -> Error? {
        switch error {
        case is CancellationError, is MailFailure: return error
        case is KeyVault.Failure: return MailFailure(code: "storage")
        case let error as NativeIdentityError: return error.failure
        default: return nil
        }
    }
}

private extension NativeIdentityError {
    var failure: Error? {
        switch self {
        case .cancelled: return CancellationError()
        case .signInTimeout: return MailFailure(code: "signInTimeout")
        case .signInWindow: return MailFailure(code: "signInWindow")
        case .signInBrowser: return MailFailure(code: "signInBrowser")
        case .interactionRequired: return MailFailure(code: "unauthorized")
        case .missingConsent: return MailFailure(code: "denied")
        case .wrongAccount: return MailFailure(code: "wrongAccount")
        case .offline: return MailFailure(code: "offline")
        case .rateLimited: return MailFailure(code: "rateLimited")
        case .locked: return MailFailure(code: "storage")
        case .configuration: return MailFailure(code: "registration")
        case .unavailable: return MailFailure(code: "unavailable")
        case .busy, .authenticationFailed: return nil
        }
    }
}
