#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

private typealias JSON = [String: Any]

/// A Keychain in memory that can refuse what a test names.
private final class FakeKeychain: Keychain, @unchecked Sendable {
    enum Action { case list, read, save, delete }
    struct Entry: Equatable {
        let service, name: String
        var value: Data
    }

    private let lock = NSLock()
    private var stored = [Entry]()
    private var refused = Set<Action>()
    private var reads = 0

    /// Endpoint keys only. Everything else belongs to the mail store.
    var keys: [Entry] { lock.withLock { stored.filter { $0.name.hasPrefix("endpoint.") } } }
    /// How often an endpoint key was read.
    var keyReads: Int { lock.withLock { reads } }
    func refuse(_ actions: Action...) { lock.withLock { refused = Set(actions) } }

    private static func matches(_ entry: Entry, _ request: [CFString: Any]) -> Bool {
        [(kSecAttrService, entry.service), (kSecAttrAccount, entry.name)].allSatisfy { key, value in
            request[key].map { $0 as? String == value } ?? true
        }
    }

    func add(_ item: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if refused.contains(.save) { return errSecInteractionNotAllowed }
            XCTAssertEqual(item[kSecAttrAccessible] as? String, kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String)
            XCTAssertEqual(item[kSecAttrSynchronizable] as? Bool, false)
            guard !stored.contains(where: { Self.matches($0, item) }) else { return errSecDuplicateItem }
            stored.append(Entry(service: item[kSecAttrService] as! String, name: item[kSecAttrAccount] as! String,
                                value: item[kSecValueData] as! Data))
            return errSecSuccess
        }
    }

    func copy(_ query: [CFString: Any], _ result: inout CFTypeRef?) -> OSStatus {
        lock.withLock {
            let isSecret = query[kSecReturnData] as? Bool == true
            if refused.contains(isSecret ? .read : .list) { return errSecInteractionNotAllowed }
            let found = stored.filter { Self.matches($0, query) }
            guard let first = found.first else { return errSecItemNotFound }
            if isSecret {
                if first.name.hasPrefix("endpoint.") { reads += 1 }
                result = first.value as CFData
            } else {
                let names = found.map { [kSecAttrService: $0.service, kSecAttrAccount: $0.name] }
                let isAll = query[kSecMatchLimit] as? String == kSecMatchLimitAll as String
                result = isAll ? names as CFArray : names[0] as CFDictionary
            }
            return errSecSuccess
        }
    }

    func update(_ query: [CFString: Any], _ change: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if refused.contains(.save) { return errSecInteractionNotAllowed }
            let found = stored.indices.filter { Self.matches(stored[$0], query) }
            for index in found { stored[index].value = change[kSecValueData] as! Data }
            return found.isEmpty ? errSecItemNotFound : errSecSuccess
        }
    }

    func delete(_ query: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if refused.contains(.delete) { return errSecInteractionNotAllowed }
            let count = stored.count
            stored.removeAll { Self.matches($0, query) }
            return stored.count == count ? errSecItemNotFound : errSecSuccess
        }
    }
}

/// A model server on this device. It keeps every request, and can hold back its answers.
private final class Server: @unchecked Sendable {
    struct Request {
        let line: String
        let headers: [String: String]
        let body: JSON
    }

    let port: UInt16
    private let source: any DispatchSourceRead
    private let state = NSCondition()
    private var received = [Request]()
    private var answer = (status: 200, body: "")
    private var isHeld = false

    var requests: [Request] { state.withLock { received } }

    init() throws {
        let listener = socket(AF_INET, SOCK_STREAM, 0)
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var size = socklen_t(MemoryLayout<sockaddr_in>.size)
        let isReady = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(listener, $0, size) == 0 && listen(listener, 8) == 0 && getsockname(listener, $0, &size) == 0
            }
        }
        guard isReady else {
            Darwin.close(listener)
            throw MailFailure(code: "no server")
        }
        port = UInt16(bigEndian: address.sin_port)
        source = DispatchSource.makeReadSource(fileDescriptor: listener, queue: .global())
        source.setEventHandler { [weak self] in
            let client = accept(listener, nil, nil)
            guard client >= 0 else { return }
            // An answer may have to wait, and others must still get theirs.
            DispatchQueue.global().async {
                self?.serve(client)
                Darwin.close(client)
            }
        }
        source.setCancelHandler { Darwin.close(listener) }
        source.activate()
    }

    func close() {
        release()
        source.cancel()
    }

    func reply(_ body: String, status: Int = 200) { state.withLock { answer = (status, body) } }
    func reply(saying text: String) {
        let choice: JSON = ["finish_reason": "stop", "message": ["role": "assistant", "content": text]]
        reply(String(decoding: try! JSONSerialization.data(withJSONObject: ["choices": [choice]]), as: UTF8.self))
    }

    func hold() { state.withLock { isHeld = true } }
    func release() { state.withLock { isHeld = false; state.broadcast() } }

    private func serve(_ client: Int32) {
        // Whoever asked may be gone by the time the answer is ready.
        var isOn: Int32 = 1
        setsockopt(client, SOL_SOCKET, SO_NOSIGPIPE, &isOn, socklen_t(MemoryLayout<Int32>.size))
        guard let request = Self.read(client) else { return }
        let (status, text) = state.withLock {
            received.append(request)
            let answer = answer
            while isHeld { state.wait() }
            return answer
        }
        let body = Data(text.utf8)
        let head = "HTTP/1.1 \(status) Test\r\nContent-Type: application/json\r\nContent-Length: \(body.count)\r\nConnection: close\r\n\r\n"
        _ = (Data(head.utf8) + body).withUnsafeBytes { send(client, $0.baseAddress, $0.count, 0) }
    }

    private static func read(_ client: Int32) -> Request? {
        var data = Data(), buffer = [UInt8](repeating: 0, count: 65_536)
        while true {
            let count = recv(client, &buffer, buffer.count, 0)
            guard count > 0 else { return nil }
            data.append(contentsOf: buffer[..<count])
            guard let end = data.range(of: Data("\r\n\r\n".utf8)) else { continue }
            let lines = String(decoding: data[..<end.lowerBound], as: UTF8.self).components(separatedBy: "\r\n")
            var headers = [String: String]()
            for line in lines.dropFirst() {
                let parts = line.split(separator: ":", maxSplits: 1).map { $0.trimmingCharacters(in: .whitespaces) }
                headers[parts[0].lowercased()] = parts[1]
            }
            let body = data[end.upperBound...]
            guard body.count >= headers["content-length"].flatMap(Int.init) ?? 0 else { continue }
            return Request(line: lines[0], headers: headers, body: (try? JSONSerialization.jsonObject(with: body)) as? JSON ?? [:])
        }
    }
}

/// Hands every command to the Rust library and keeps a copy of it.
@MainActor
private final class Wire: AccountEngine {
    private let engine: MailEngine
    private(set) var sent = [JSON]()
    /// What to refuse an action with, instead of passing it on.
    var refusals = [String: String]()
    /// Happens after the library did its part, while the answer is on its way.
    var during = [String: @MainActor () async throws -> Void]()
    /// What comes back for an action, in place of what the library said.
    var instead = [String: Any]()

    init(_ engine: MailEngine) { self.engine = engine }

    func sent(_ action: String) -> [JSON] { sent.filter { Self.name($0) == action } }

    private static func name(_ command: JSON) -> String { command["action"] as? String ?? command["op"] as! String }

    private func note(_ command: some Encodable) throws -> String {
        let command = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as! JSON
        sent.append(command)
        let name = Self.name(command)
        if let code = refusals[name] { throw MailFailure(code: code) }
        return name
    }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        let name = try note(command)
        let answer: T = try await engine.extensionCall(command, lane: lane)
        try await during[name]?()
        return instead[name] as? T ?? answer
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {
        _ = try note(command)
        try await engine.extensionPerform(command, lane: lane)
    }
}

private struct NoIdentity: IdentityProviding {
    func signInMicrosoft(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken { throw MailFailure(code: "unavailable") }
    func renewMicrosoft(clientId: String, subject: String, credential: Data?, forceRefresh: Bool) async throws -> NativeToken { throw MailFailure(code: "unavailable") }
    func microsoftSubjects(clientId: String) throws -> [String] { [] }
    func disconnectMicrosoft(clientId: String, subject: String) throws {}
    func discardGoogleSession() {}
    func signInGoogle(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken { throw MailFailure(code: "unavailable") }
    func renewGoogle(clientId: String, subject: String, credential: Data, forceRefresh: Bool) async throws -> NativeToken { throw MailFailure(code: "unavailable") }
}

/// Uses the real library with sample mail in a folder of its own. The only server is the one above.
@MainActor
final class EndpointTests: XCTestCase {
    private enum Stage { case preview, request, review }

    private nonisolated static let key = "fixture-only"
    private static let approved = Endpoint.Consent(cloud: true, charges: true)
    private static let incomplete: [Endpoint.Consent] = [.init(), .init(cloud: true), .init(charges: true)]
    private static let answer = DraftShape.answer
    private static let signature = "\n\n-- \nBest,\nAlex Chen\nNorthwind Studio"
    private static let mayBeOut = " The server may already have the text, and charges can still apply."
    private static let notSent = " Nothing was sent."
    private static let copyOnly = " You can copy this suggestion, but Spoke can’t add it anymore."

    private let keychain = FakeKeychain()
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-endpoints-" + UUID().uuidString, isDirectory: true)
    private var vault: KeyVault!
    private var keys: EndpointKeys!
    private var engine: MailEngine!
    private var wire: Wire!
    private var server: Server!
    private var work, personal: MailAccount!
    private var editor: EditorSession!
    private var writer: EndpointWriter!
    private var applied = [String]()
    /// Time that a test lets pass at once.
    private var skipped: TimeInterval = 0

    override func setUp() async throws {
        let folder = folder
        vault = KeyVault(bundle: "org.spoke.test", keychain: keychain, usesDataProtection: true, isOnlyInstallation: false) { _ in folder }
        _ = try vault.rootKey(createIfMissing: true)
        keys = EndpointKeys(vault: vault)
        engine = try await MailEngine.open(directory: folder.appendingPathComponent("mail"), key: Data(repeating: 39, count: 32).base64EncodedString())
        try await addSamples()
        wire = Wire(engine)
        server = try Server()
        server.reply(saying: Self.answer)
    }

    override func tearDown() async throws {
        writer?.close()
        server?.close()
        await engine?.shutdown()
        try? FileManager.default.removeItem(at: folder)
    }

    private func addSamples() async throws {
        let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        work = try XCTUnwrap(accounts.first { $0.id == "work" })
        personal = try XCTUnwrap(accounts.first { $0.id == "personal" })
    }

    private func client(_ account: MailAccount? = nil) -> EndpointClient {
        EndpointClient(account: account ?? work, engine: wire, keys: keys)
    }

    private func target(_ model: String = "model-a", path: String = "v1") -> Endpoint.Target {
        .init(provider: .openaiCompatible, baseUrl: "http://127.0.0.1:\(server.port)/\(path)", model: model)
    }

    /// Puts an endpoint in use, by default the test server.
    @discardableResult
    private func connect(_ target: Endpoint.Target? = nil, key: String? = EndpointTests.key, _ account: MailAccount? = nil) async throws -> Endpoint.Route {
        let route = try await client(account).inspect(target ?? self.target())
        try await client(account).setUp(route, key: key, consent: Self.approved)
        return route
    }

    /// Never contacted, because the tests stop before a request.
    private static let remote = Endpoint.Target(provider: .openaiCompatible, baseUrl: "https://models.invalid/v1", model: "model-a")

    /// Opens a reply to the sample quote with the panel beside it.
    private func compose(_ text: String = "Mine.") async throws {
        writer?.close()
        let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        editor = EditorSession(engine: engine, draft: draft, account: work, sender: "alex@northwind.example", existing: false)
        edit { $0.body = text + $0.body }
        writer = EndpointWriter(client: client(), now: { [unowned self] in Date() + skipped }, sleep: { [unowned self] duration in
            let end = Date() + skipped + TimeInterval(duration.components.seconds)
            while Date() + skipped < end { try await Task.sleep(for: .milliseconds(2)) }
        }) { [unowned self] in editor.busy || editor.inOutbox ? nil : editor.draft }
        writer.open()
        await wait { writer.isLoaded }
    }

    /// Changes the draft the way the composer does. The panel is not told.
    private func edit(_ change: (inout ComposeDraft) -> Void) {
        let editor = editor!
        DraftEditor(identity: DraftIdentity(editor.draft), draft: Binding(get: { editor.draft }, set: { editor.draft = $0 }),
                    autosave: editor.autosave).apply(change)
    }

    /// Asks for a suggestion as far as `stage`. For `.request` the server must hold its answer.
    private func go(to stage: Stage) async throws {
        writer.prepare()
        await wait { writer.step == .preview }
        if stage == .preview { return }
        let count = server.requests.count
        writer.consent = Self.approved
        writer.submit()
        await wait { server.requests.count > count }
        if stage == .review { await wait { writer.step == .review } }
    }

    private func accept(_ placement: SuggestionPlacement = .replaceMessage) { writer.accept(placement) { self.applied.append($0) } }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(20)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    /// Why the request or review ended.
    private func ended(file: StaticString = #filePath, line: UInt = #line) async -> String {
        await wait({ writer.notice != nil }, file: file, line: line)
        XCTAssertNil(writer.preview, file: file, line: line)
        XCTAssertEqual(writer.consent, .init(), file: file, line: line)
        XCTAssertFalse(writer.canAccept, file: file, line: line)
        return writer.notice?.text ?? ""
    }

    private func failure<T>(_ work: () async throws -> T) async -> String {
        do {
            _ = try await work()
            return "none"
        } catch let error as MailFailure {
            return error.code
        } catch {
            return "\(error)"
        }
    }

    // MARK: Contract

    func testOnlyARequestToTheServerCarriesTheKey() async throws {
        let client = client()
        server.reply(#"{"data":[{"id":"model-a"}]}"#)
        let lookup = try await client.inspect(target(""))
        _ = try await client.models(at: lookup, key: Self.key, consent: Self.approved)
        try await connect()
        server.reply(saying: Self.answer)
        try await compose()
        try await go(to: .review)
        accept()
        await wait { !applied.isEmpty }
        try await client.disconnect()
        await wait { !wire.sent("cancel").isEmpty }

        let approval: Set = ["confirmCloud", "confirmBilling"]
        let fields: [String: Set<String>] = [
            "status": [], "disconnect": [], "inspect": ["endpoint"], "cancel": ["id"],
            "setup": approval.union(["endpoint"]),
            "discover": approval.union(["endpoint", "endpointId", "apiKey"]),
            "preview": ["endpointId", "draft", "task", "instruction"],
            "submit": approval.union(["endpointId", "requestId", "draft", "apiKey"]),
            "check": ["proposalId", "draft", "message"],
        ]
        for (action, own) in fields {
            XCTAssertFalse(wire.sent(action).isEmpty, action)
            for command in wire.sent(action) {
                XCTAssertEqual(Set(command.keys), own.union(["op", "accountId", "action"]), action)
                let text = String(decoding: try JSONSerialization.data(withJSONObject: command), as: UTF8.self)
                XCTAssertEqual(text.contains(Self.key), own.contains("apiKey"), action)
            }
        }
        XCTAssertEqual(Set(wire.sent.compactMap { $0["op"] as? String }), ["endpoint"])
    }

    func testOnlyACustomProviderSendsAnAddress() throws {
        func json(_ target: Endpoint.Target) throws -> NSDictionary? {
            try JSONSerialization.jsonObject(with: JSONEncoder().encode(target)) as? NSDictionary
        }
        for provider in Endpoint.Provider.allCases {
            let target = Endpoint.Target(provider: provider, baseUrl: "https://a.example/v1", model: "m")
            var expected = ["provider": provider.rawValue, "model": "m"]
            if provider.isCustom { expected["baseUrl"] = "https://a.example/v1" }
            XCTAssertEqual(try json(target), expected as NSDictionary, provider.rawValue)
        }
    }

    func testEveryProviderHasACanonicalAddress() async throws {
        for provider in Endpoint.Provider.allCases where !provider.isCustom {
            let route = try await client().inspect(.init(provider: provider, model: "m"))
            XCTAssertEqual(route.loopback, [.ollama, .lmStudio].contains(provider), provider.rawValue)
            XCTAssertTrue(route.target.baseUrl.hasPrefix(route.loopback ? "http://127.0.0.1:" : "https://"), provider.rawValue)
        }
        XCTAssertTrue(server.requests.isEmpty)
    }

    func testCommandsNeverPrintWhatTheyHold() {
        let secrets = [Self.key, "user:password", "private.example", "secret-model", "Mail text", "An instruction"]
        let target = Endpoint.Target(provider: .openaiCompatible, baseUrl: "https://user:password@private.example/v1", model: "secret-model")
        let command = Endpoint.Command(accountId: "work", action: .submit, endpoint: target,
                                       draft: ComposeDraft(id: "d", accountId: "work", body: "Mail text"),
                                       instruction: "An instruction", apiKey: Self.key)
        var texts = ["\(command)", String(reflecting: command), "\([command])", "\(target)", String(reflecting: target), "\(Optional(target) as Any)"]
        for value in [command, target] as [Any] {
            var text = ""
            dump(value, to: &text)
            texts.append(text)
        }
        for text in texts {
            for secret in secrets { XCTAssertFalse(text.contains(secret), text) }
        }
    }

    // MARK: Keys

    func testAKeyBelongsToOneMailboxAndEndpoint() async throws {
        let route = try await connect()
        let saved = try XCTUnwrap(keychain.keys.first)
        XCTAssertEqual(keychain.keys.count, 1)
        XCTAssertEqual(saved.value, Data(Self.key.utf8))
        XCTAssertTrue(saved.name.hasSuffix("." + route.id))
        for clear in ["work", "alex", "127.0.0.1", "\(server.port)", "model-a", Self.key] {
            XCTAssertFalse((saved.service + saved.name).contains(clear), clear)
        }

        // The other mailbox gets an ID of its own for the same server, and sends no key there.
        let other = try await connect(key: nil, personal)
        XCTAssertEqual(other.target, route.target)
        XCTAssertNotEqual(other.id, route.id)
        let otherHasKey = try await client(personal).hasKey(for: other)
        XCTAssertFalse(otherHasKey)
        server.reply(#"{"data":[]}"#)
        _ = try await client(personal).models(at: other, key: nil, consent: Self.approved)
        XCTAssertNil(server.requests.last?.headers["authorization"])

        // Neither does this mailbox for another address on the same server.
        let elsewhere = try await client().inspect(target(path: "other/v1"))
        XCTAssertNotEqual(elsewhere.id, route.id)
        let elsewhereHasKey = try await client().hasKey(for: elsewhere)
        XCTAssertFalse(elsewhereHasKey)
        _ = try await client().models(at: elsewhere, key: nil, consent: Self.approved)
        XCTAssertNil(server.requests.last?.headers["authorization"])

        _ = try await client().models(at: route, key: nil, consent: Self.approved)
        XCTAssertEqual(server.requests.last?.headers["authorization"], "Bearer " + Self.key)
        XCTAssertEqual(keychain.keys, [saved])
    }

    func testTheKeyStaysForAnotherModelButNotForAnotherAddress() async throws {
        let first = try await connect()
        let second = try await connect(target("model-b"), key: nil)
        XCTAssertEqual(second.id, first.id)
        XCTAssertEqual(keychain.keys.map(\.value), [Data(Self.key.utf8)])
        try await connect(target("model-b"), key: "sk-new")
        XCTAssertEqual(keychain.keys.map(\.value), [Data("sk-new".utf8)])
        let moved = try await connect(target(path: "other/v1"), key: nil)
        XCTAssertNotEqual(moved.id, first.id)
        XCTAssertEqual(keychain.keys, [])
        // Coming back doesn't bring the old key back.
        try await connect(key: nil)
        let hasKey = try await client().hasKey(for: first)
        XCTAssertFalse(hasKey)
    }

    func testARemoteEndpointNeedsAKeyOfItsOwn() async throws {
        let local = try await connect()
        let setups = wire.sent("setup").count
        for target in [Self.remote, .init(provider: .anthropic, model: "m")] {
            let refused = await failure { try await self.connect(target, key: nil) }
            XCTAssertEqual(refused, "noKey")
        }
        for key in ["", "two words", "sk-ключ", "line\nbreak", String(repeating: "k", count: 4097)] {
            let refused = await failure { try await self.connect(Self.remote, key: key) }
            XCTAssertEqual(refused, "badKey")
        }
        XCTAssertEqual(wire.sent("setup").count, setups)
        let current = try await client().current()
        XCTAssertEqual(current, local)
        XCTAssertEqual(keychain.keys.count, 1)
        let remote = try await connect(Self.remote, key: "sk-remote")
        XCTAssertFalse(remote.loopback)
        XCTAssertEqual(keychain.keys.map(\.value), [Data("sk-remote".utf8)])
    }

    func testAKeyThatCannotBeSavedTurnsTheEndpointOff() async throws {
        try await connect()
        keychain.refuse(.save)
        let refused = await failure { try await self.connect(key: "sk-new") }
        XCTAssertEqual(refused, "keyNotSaved")
        var current = try await client().current()
        XCTAssertNil(current)
        XCTAssertEqual(keychain.keys, [])

        // Not even a key that can't be deleted is used again.
        keychain.refuse()
        let route = try await connect()
        keychain.refuse(.save, .delete)
        let stuck = await failure { try await self.connect(key: "sk-new") }
        XCTAssertEqual(stuck, "keyNotSaved")
        current = try await client().current()
        XCTAssertNil(current)
        XCTAssertEqual(keychain.keys.map(\.value), [Data(Self.key.utf8)])
        let hasKey = try await client().hasKey(for: route)
        XCTAssertFalse(hasKey)
        keychain.refuse()
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(keychain.keys, [])
    }

    func testDisconnectingDeletesTheKeyOrSaysThatItCouldNot() async throws {
        try await connect()
        try await client().disconnect()
        XCTAssertEqual(keychain.keys, [])
        try await connect()
        keychain.refuse(.delete)
        let refused = await failure { try await self.client().disconnect() }
        XCTAssertEqual(refused, "keyNotDeleted")
        let current = try await client().current()
        XCTAssertNil(current)
        XCTAssertEqual(keychain.keys.count, 1)
        keychain.refuse()
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(keychain.keys, [])
    }

    func testCleanupDeletesOnlyWhatNothingUses() async throws {
        try await keys.reconcile(engine: wire)
        XCTAssertTrue(wire.sent.isEmpty, "Without keys there is nothing to ask")

        let route = try await connect()
        let used = try XCTUnwrap(keychain.keys.first)
        try vault.store(Data("a".utf8), for: .init(accountId: "work", endpointId: "old"))
        try vault.store(Data("b".utf8), for: .init(accountId: "gone", endpointId: route.id))
        try vault.store(Data("c".utf8), for: .init(accountId: "personal", endpointId: route.id))
        let all = keychain.keys
        for op in ["accounts", "status"] {
            wire.refusals = [op: "storage"]
            let refused = await failure { try await self.keys.reconcile(engine: self.wire) }
            XCTAssertEqual(refused, "storage")
            XCTAssertEqual(keychain.keys, all, op)
        }
        wire.refusals = [:]
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(keychain.keys, [used])
        XCTAssertEqual(keychain.keyReads, 0)
    }

    func testCleanupKeepsTheKeyOfAConnectedMailbox() async throws {
        let real = MailAccount(id: work.id, provider: .gmail, email: work.email, name: work.name, aliases: [], signature: "", sample: false)
        try vault.store(Data("a".utf8), for: .init(accountId: real.id, endpointId: "local"))
        let used = keychain.keys
        try vault.store(Data("b".utf8), for: .init(accountId: real.id, endpointId: "old"))
        let target = Endpoint.Target(provider: .ollama, baseUrl: "http://127.0.0.1:11434/v1", model: "m")
        wire.instead = ["accounts": [real], "status": Endpoint.Status(
            eligible: true, sampleOnly: false, enabled: true, loopback: true, localOnly: false, gmailDirectOnly: true, endpoint: target, endpointId: "local")]
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(keychain.keys, used)
        wire.instead["status"] = Endpoint.Status(
            eligible: true, sampleOnly: false, enabled: false, loopback: false, localOnly: false, gmailDirectOnly: true, endpoint: nil, endpointId: nil)
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(keychain.keys, [])
    }

    func testCleanupGoesOnPastARouteThatItsMailboxCannotUse() async throws {
        let accounts = [work!, personal!].map {
            MailAccount(id: $0.id, provider: .gmail, email: $0.email, name: $0.name, aliases: [], signature: "", sample: false)
        }
        try vault.store(Data("a".utf8), for: .init(accountId: "personal", endpointId: "local"))
        let used = keychain.keys
        try vault.store(Data("b".utf8), for: .init(accountId: "work", endpointId: "remote"))
        try vault.store(Data("c".utf8), for: .init(accountId: "personal", endpointId: "old"))
        try vault.store(Data("d".utf8), for: .init(accountId: "gone", endpointId: "local"))
        let blocked = Endpoint.Status(eligible: false, sampleOnly: true, enabled: false, loopback: false, localOnly: false, gmailDirectOnly: true,
                                      endpoint: Self.remote, endpointId: "remote")
        let local = Endpoint.Status(eligible: true, sampleOnly: false, enabled: true, loopback: true, localOnly: false, gmailDirectOnly: true,
                                    endpoint: .init(provider: .ollama, baseUrl: "http://127.0.0.1:11434/v1", model: "m"), endpointId: "local")
        wire.instead["accounts"] = accounts
        wire.during["status"] = { [unowned self] in
            wire.instead["status"] = wire.sent.last?["accountId"] as? String == "work" ? blocked : local
        }
        try await keys.reconcile(engine: wire)
        XCTAssertEqual(wire.sent("status").compactMap { $0["accountId"] as? String }, ["work", "personal"])
        XCTAssertEqual(keychain.keys, used)
        XCTAssertEqual(keychain.keyReads, 0)
    }

    func testAKeyFromAnotherInstallationIsNeverUsed() async throws {
        let route = try await connect()
        let before = keychain.keys
        let folder = folder.appendingPathComponent("second")
        func second(isOnlyInstallation: Bool) -> KeyVault {
            KeyVault(bundle: "org.spoke.test", keychain: keychain, usesDataProtection: true, isOnlyInstallation: isOnlyInstallation) { _ in folder }
        }
        let vault = second(isOnlyInstallation: false)
        XCTAssertTrue(try vault.endpointKeys().isEmpty)
        _ = try vault.rootKey(createIfMissing: true)
        XCTAssertNil(try vault.load(.init(accountId: "work", endpointId: route.id)))
        XCTAssertTrue(try vault.leftovers(keeping: []).isEmpty)
        try await EndpointKeys(vault: vault).forget("work")
        XCTAssertEqual(keychain.keys, before)
        // A phone has one installation at a time, so there the older one is over.
        let old = try second(isOnlyInstallation: true).leftovers(keeping: []).filter { $0.kind == .endpoint }
        XCTAssertEqual(old.map(\.name), before.map(\.name))
    }

    func testRemovingASampleMailboxDeletesItsKey() async throws {
        let access = AccountAccess(host: AccountHost(identity: NoIdentity(), vault: vault))
        func use(_ account: MailAccount) async throws -> Endpoint.Route {
            let client = EndpointClient(account: account, engine: engine, keys: access.endpointKeys)
            let route = try await client.inspect(target())
            try await client.setUp(route, key: Self.key, consent: Self.approved)
            return route
        }
        let route = try await use(work)
        _ = try await use(personal)
        try await access.remove(work, discard: true, engine: engine)
        XCTAssertEqual(keychain.keys.count, 1)

        // The same sample again is another mailbox as far as its endpoint is concerned.
        try await access.remove(personal, discard: true, engine: engine)
        XCTAssertEqual(keychain.keys, [])
        try await addSamples()
        let again = EndpointClient(account: work, engine: engine, keys: access.endpointKeys)
        let current = try await again.current()
        XCTAssertNil(current)
        let new = try await use(work)
        XCTAssertEqual(new.target, route.target)
        XCTAssertNotEqual(new.id, route.id)

        keychain.refuse(.delete)
        let refused = await failure { try await access.remove(self.work, discard: true, engine: self.engine) }
        XCTAssertEqual(refused, "cleanup")
        XCTAssertEqual(keychain.keys.count, 1)
        keychain.refuse()
        try await access.reconcile(engine: engine)
        XCTAssertEqual(keychain.keys, [])
    }

    // MARK: Approval

    func testNothingLeavesTheDeviceWithoutBothApprovals() async throws {
        let route = try await connect()
        try await compose()
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        let count = wire.sent.count
        for consent in Self.incomplete {
            let listing = await failure { try await self.client().models(at: route, key: nil, consent: consent) }
            let setup = await failure { try await self.client().setUp(route, key: Self.key, consent: consent) }
            let request = await failure { try await self.client().submit(preview, draft: self.editor.draft, consent: consent) }
            XCTAssertEqual([listing, setup, request], ["denied", "denied", "denied"])
            writer.consent = consent
            writer.submit()
            XCTAssertEqual(writer.step, .preview)
        }
        XCTAssertEqual(wire.sent.count, count)
        XCTAssertEqual(keychain.keyReads, 0)
        XCTAssertTrue(server.requests.isEmpty)
    }

    func testAConnectedMailboxNeverUsesTheEndpointOfASample() async throws {
        let route = try await connect()
        let real = MailAccount(id: work.id, provider: work.provider, email: work.email, name: work.name, aliases: [],
                               signature: "", sample: false)
        let client = client(real)
        let results = [
            await failure { try await client.current() },
            await failure { try await client.inspect(self.target()) },
            await failure { try await client.hasKey(for: route) },
            await failure { try await client.models(at: route, key: Self.key, consent: Self.approved) },
            await failure { try await client.setUp(route, key: Self.key, consent: Self.approved) },
            await failure { try await client.preview(ComposeDraft(id: "d", accountId: "work"), .write, "") },
        ]
        XCTAssertEqual(results, Array(repeating: "denied", count: results.count))
        for action in ["discover", "preview"] { XCTAssertTrue(wire.sent(action).isEmpty, action) }
        XCTAssertEqual(wire.sent("setup").count, 1)
        XCTAssertTrue(server.requests.isEmpty)
        XCTAssertEqual(keychain.keys.count, 1)
        XCTAssertEqual(keychain.keyReads, 0)
        let draft = ComposeDraft(id: "d", accountId: "work")
        XCTAssertNotNil(EditorSession(engine: engine, draft: draft, account: real, sender: "", existing: false, endpointKeys: keys).endpointWriter)
        XCTAssertNotNil(EditorSession(engine: engine, draft: draft, account: work, sender: "", existing: false, endpointKeys: keys).endpointWriter)
    }

    // MARK: Settings

    private func open() async -> EndpointSetup {
        let setup = EndpointSetup(client: client())
        setup.load()
        await wait { setup.isLoaded && !setup.isBusy }
        return setup
    }

    func testListingModelsAndSavingAreReviewedOneByOne() async throws {
        let setup = await open()
        XCTAssertNil(setup.selected)
        setup.choose(.openaiCompatible)
        XCTAssertFalse(setup.canReview)
        setup.address = " http://LOCALHOST:\(server.port) "
        setup.startReview(.listModels)
        await wait { setup.review != nil && !setup.isBusy }
        XCTAssertEqual(setup.review?.route.target.baseUrl, "http://127.0.0.1:\(server.port)/v1")
        XCTAssertEqual(setup.review?.route.loopback, true)
        setup.key = " \(Self.key)\n"
        for consent in Self.incomplete {
            setup.consent = consent
            XCTAssertFalse(setup.canApprove)
            setup.approve()
        }
        XCTAssertTrue(server.requests.isEmpty)

        server.reply(#"{"data":[{"id":"model-a"},{"id":"model-b"}]}"#)
        setup.consent = Self.approved
        setup.approve()
        XCTAssertEqual(setup.consent, .init())
        await wait { !setup.isBusy }
        XCTAssertNil(setup.review)
        XCTAssertEqual(setup.models, ["model-a", "model-b"])
        XCTAssertEqual(server.requests.map(\.line), ["GET /v1/models HTTP/1.1"])
        XCTAssertEqual(server.requests.first?.headers["authorization"], "Bearer " + Self.key)
        XCTAssertEqual(keychain.keys, [])

        setup.model = "model-b"
        setup.startReview(.save)
        await wait { setup.review != nil && !setup.isBusy }
        XCTAssertFalse(setup.canApprove)
        XCTAssertEqual(setup.key.isEmpty, false, "Still the same address")
        setup.consent = Self.approved
        setup.approve()
        await wait { setup.isDone }
        XCTAssertEqual(setup.key, "")
        XCTAssertEqual(server.requests.count, 1)
        XCTAssertEqual(keychain.keys.map(\.value), [Data(Self.key.utf8)])
        let current = try await client().current()
        XCTAssertEqual(current?.target.model, "model-b")
    }

    func testATypedKeyAndAListGoWithTheirAddress() async throws {
        let setup = await open()
        setup.choose(.openaiCompatible)
        setup.address = target().baseUrl
        setup.startReview(.listModels)
        await wait { setup.review != nil && !setup.isBusy }
        setup.key = Self.key
        server.reply(#"{"data":[{"id":"model-a"}]}"#)
        setup.consent = Self.approved
        setup.approve()
        await wait { !setup.models.isEmpty }
        setup.address = "https://models.invalid/v1"
        XCTAssertEqual(setup.models, [])
        setup.model = "model-a"
        setup.startReview(.save)
        await wait { setup.review != nil && !setup.isBusy }
        XCTAssertEqual(setup.key, "")
        XCTAssertEqual(setup.review?.needsKey, true)
        setup.consent = Self.approved
        XCTAssertFalse(setup.canApprove)
        setup.key = Self.key
        XCTAssertTrue(setup.canApprove)
        setup.close()
        XCTAssertEqual(setup.key, "")
        XCTAssertEqual(setup.consent, .init())
    }

    func testAStoppedListingIsIgnored() async throws {
        let setup = await open()
        setup.choose(.openaiCompatible)
        setup.address = target().baseUrl
        setup.startReview(.listModels)
        await wait { setup.review != nil && !setup.isBusy }
        server.reply(#"{"data":[{"id":"model-a"}]}"#)
        server.hold()
        setup.consent = Self.approved
        setup.approve()
        await wait { !server.requests.isEmpty }
        setup.stop()
        XCTAssertFalse(setup.isBusy)
        XCTAssertEqual(setup.notice, .init(text: "Stopped. The server may already have this request, and charges can still apply.", isProblem: false))
        server.release()
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertEqual(setup.models, [])
        XCTAssertNotNil(setup.review)
        setup.leaveReview()
        XCTAssertNil(setup.review)
        XCTAssertNil(setup.notice)
    }

    func testUnsafeAddressesAreRefusedBeforeTheyAreUsed() async throws {
        let setup = await open()
        setup.choose(.anthropicCompatible)
        for address in ["http://models.invalid/v1", "https://user:password@models.invalid/v1", "https://models.invalid/v1?key=a", "ftp://models.invalid", "no address"] {
            setup.address = address
            setup.startReview(.listModels)
            await wait { !setup.isBusy }
            XCTAssertNil(setup.review, address)
            let text = setup.notice?.text ?? ""
            XCTAssertTrue(text.hasPrefix("Check the address"), text)
        }
        setup.choose(.openai)
        XCTAssertEqual(setup.address, "")
        XCTAssertNil(setup.notice)
    }

    func testSavingFinishesAfterTheSheetIsGone() async throws {
        let setup = await open()
        setup.choose(.openaiCompatible)
        setup.address = target().baseUrl
        setup.model = "model-a"
        setup.startReview(.save)
        await wait { setup.review != nil && !setup.isBusy }
        setup.key = Self.key
        setup.consent = Self.approved
        wire.during["setup"] = { try await Task.sleep(for: .milliseconds(80)) }
        setup.approve()
        await wait { !wire.sent("setup").isEmpty }
        setup.close()
        XCTAssertEqual(setup.key, "")
        // The panel reads the endpoint as soon as the sheet closes, and must not miss it.
        try await compose()
        XCTAssertEqual(writer.route?.target.model, "model-a")
        XCTAssertEqual(keychain.keys.map(\.value), [Data(Self.key.utf8)])
    }

    // MARK: Writing

    func testTheServerGetsExactlyWhatWasShown() async throws {
        let route = try await connect()
        try await compose("Thanks, Maya.")
        let draft = editor.draft
        writer.instruction = "Ask to hold the price"
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        XCTAssertEqual(preview.route, route)
        XCTAssertTrue(preview.prompt.contains("Thanks, Maya."))
        XCTAssertTrue(preview.prompt.contains("Ask to hold the price"))
        XCTAssertTrue(server.requests.isEmpty)
        XCTAssertEqual(keychain.keyReads, 0)

        writer.consent = Self.approved
        writer.submit()
        XCTAssertEqual(writer.consent, .init())
        writer.submit()
        await wait { writer.step == .review }
        XCTAssertEqual(server.requests.count, 1)
        let request = try XCTUnwrap(server.requests.first)
        XCTAssertEqual(request.line, "POST /v1/chat/completions HTTP/1.1")
        XCTAssertEqual(request.headers["authorization"], "Bearer " + Self.key)
        XCTAssertEqual(request.body["model"] as? String, "model-a")
        XCTAssertEqual(request.body["messages"] as? [[String: String]],
                       [["role": "system", "content": preview.instructions], ["role": "user", "content": preview.prompt]])
        XCTAssertEqual(Set(request.body.keys), ["model", "messages", "stream", "store", "max_tokens"])
        XCTAssertEqual(writer.proposal?.message, Self.answer)
        XCTAssertEqual(editor.draft, draft)
        XCTAssertTrue(writer.canAccept)
    }

    func testAnAnswerComesWithTheMessagesItsRequestQuoted() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        XCTAssertEqual(preview.sources.map(\.id), preview.sourceIds)
        let newest = try XCTUnwrap(preview.sources.last)
        XCTAssertFalse(newest.own)
        XCTAssertTrue(newest.text.contains("USD 650"), newest.text)
        let prompt = Set(preview.prompt.components(separatedBy: "\n"))
        for line in preview.sources.flatMap({ $0.text.components(separatedBy: "\n") }) {
            XCTAssertTrue(prompt.contains(line.isEmpty ? ">" : "> " + line), line)
        }
        XCTAssertNil(writer.answered)
        writer.consent = Self.approved
        writer.submit()
        await wait { writer.step == .review }
        XCTAssertEqual(writer.answered, preview)

        // Everything but writing works on the draft alone, also in a conversation.
        writer.restart()
        writer.action = .shorten
        try await go(to: .review)
        XCTAssertEqual(writer.answered?.threadId, "quote")
        XCTAssertEqual(writer.answered?.sources, [])
    }

    func testAcceptingReturnsOnlyANewBody() async throws {
        try await connect()
        let before: [MailQueue] = try await engine.call(.init(op: "outbox"))
        for (placement, message) in [(SuggestionPlacement.replaceMessage, Self.answer), (.addBelowMessage, "Mine.\n\n" + Self.answer)] {
            applied = []
            try await compose()
            let draft = editor.draft
            try await go(to: .review)
            accept(placement)
            await wait { !writer.isOpen }
            XCTAssertEqual(applied, [message + Self.signature])
            XCTAssertEqual(editor.draft, draft, "The composer applies it like any other edit")
            try await editor.flush()
            let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
            XCTAssertEqual(saved, draft)
            XCTAssertFalse(editor.inOutbox)
        }
        XCTAssertEqual(server.requests.count, 2)
        let after: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertEqual(after.count, before.count)
    }

    /// The engine decides which part of a draft an answer can replace. The rest stays as it was.
    func testAnAnswerReplacesOnlyTheUsersOwnText() async throws {
        try await connect()
        for shape in DraftShape.all {
            for (placement, body) in [(SuggestionPlacement.replaceMessage, shape.replaced), (.addBelowMessage, shape.added)] {
                applied = []
                try await compose()
                edit { $0.body = shape.body }
                let draft = editor.draft
                try await go(to: .review)
                XCTAssertEqual(writer.ownText, shape.own, shape.name)
                accept(placement)
                await wait { !writer.isOpen || writer.isSpent }
                XCTAssertEqual(applied, [body], shape.name)
                XCTAssertEqual(editor.draft, draft, shape.name)

                let suggestion = SuggestionSession()
                suggestion.accepted(body, into: draft)
                edit { $0.body = body }
                XCTAssertEqual(suggestion.undoAcceptance(in: editor.draft)?.body, shape.body, shape.name)
            }
        }
    }

    /// Without that, nobody could tell what the answer would replace.
    func testAnAnswerForAnotherDraftIsRefused() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        wire.instead["submit"] = try JSONDecoder().decode(Endpoint.Proposal.self, from: JSONSerialization.data(withJSONObject: [
            "proposalId": "p", "message": Self.answer, "text": Self.answer + "\n\n> Another quote", "sourceIds": preview.sourceIds,
            "revision": editor.draft.revision, "expiresAt": preview.expiresAt, "warnings": [String](),
        ] as JSON))
        writer.consent = Self.approved
        writer.submit()
        let text = await ended()
        XCTAssertEqual(text, "Something changed in the meantime." + Self.mayBeOut)
        XCTAssertNil(writer.proposal)
    }

    /// The engine can only put the reviewed body into the draft. Anything else in its answer is an error.
    func testADraftThatCameBackDifferentIsRefused() async throws {
        try await connect()
        try await compose()
        let draft = editor.draft
        let changes: [(inout ComposeDraft) -> Void] = [
            { $0.body += "\nMore" }, { $0.body = Self.answer }, { $0.to = "someone@else.example" }, { $0.revision += 1 },
        ]
        for change in changes {
            try await go(to: .review)
            var other = draft
            other.body = Self.answer + Self.signature
            other.revision += 1
            change(&other)
            wire.instead["check"] = other
            accept()
            let text = await ended()
            XCTAssertEqual(text, "Something changed in the meantime." + Self.copyOnly)
            writer.restart()
        }
        XCTAssertEqual(applied, [])
        XCTAssertEqual(editor.draft, draft)
    }

    func testAcceptedTextCanBeUndoneUntilTheNextEdit() {
        let suggestion = SuggestionSession()
        var draft = ComposeDraft(id: "d", accountId: "work", body: "Mine.")
        suggestion.accepted(Self.answer, into: draft)
        XCTAssertFalse(suggestion.canUndoAcceptance(in: draft))
        draft.body = Self.answer
        XCTAssertTrue(suggestion.canUndoAcceptance(in: draft))
        XCTAssertFalse(suggestion.canUndoAcceptance(in: ComposeDraft(id: "e", accountId: "work", body: Self.answer)))
        draft.body += " Thanks."
        XCTAssertNil(suggestion.undoAcceptance(in: draft))
        draft.body = Self.answer
        XCTAssertEqual(suggestion.undoAcceptance(in: draft)?.body, "Mine.")
        XCTAssertFalse(suggestion.canUndoAcceptance(in: draft))
    }

    func testAnEditEndsAPreview() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        writer.consent.cloud = true
        edit { $0.body = "More. " + $0.body }
        writer.editorChanged()
        var text = await ended()
        XCTAssertEqual(text, "Your message changed." + Self.notSent)

        // Sending checks for itself.
        try await go(to: .preview)
        edit { $0.subject = "Other" }
        writer.consent = Self.approved
        writer.submit()
        text = await ended()
        XCTAssertEqual(text, "Your message changed." + Self.notSent)

        // Undoing an edit doesn't revive anything.
        try await go(to: .preview)
        let draft = editor.draft
        editor.draft.body += "x"
        writer.editorChanged()
        editor.draft = draft
        writer.consent = Self.approved
        writer.submit()
        XCTAssertEqual(writer.step, .task)
        XCTAssertTrue(wire.sent("submit").isEmpty)
        XCTAssertTrue(server.requests.isEmpty)
    }

    func testAnEditEndsARequest() async throws {
        try await connect()
        let edits: [(String, @MainActor () async throws -> Void)] = [
            ("Your message changed.", { self.edit { $0.body = "Still writing. " + $0.body }; self.writer.editorChanged() }),
            // Untold, the panel checks for itself when the answer comes.
            ("Your message changed.", { self.editor.draft.body += "\nStill writing."; self.server.release() }),
            // So does the engine, once the edit is saved.
            ("Something changed in the meantime.", {
                self.edit { $0.body = "Still writing. " + $0.body }
                try await self.editor.flush()
                self.server.release()
            }),
        ]
        for (index, (cause, happen)) in edits.enumerated() {
            server.hold()
            try await compose()
            try await go(to: .request)
            try await happen()
            let draft = editor.draft
            let text = await ended()
            XCTAssertEqual(text, cause + Self.mayBeOut)
            server.release()
            try await Task.sleep(for: .milliseconds(60))
            XCTAssertNil(writer.proposal)
            XCTAssertEqual(writer.step, .task)
            XCTAssertEqual(editor.draft, draft)
            XCTAssertEqual(server.requests.count, index + 1)
        }
    }

    func testAnEditSpendsAnAnswer() async throws {
        try await connect()
        try await compose()
        try await go(to: .review)
        edit { $0.body = "More. " + $0.body }
        accept()
        var text = await ended()
        XCTAssertEqual(text, "Your message changed." + Self.copyOnly)
        XCTAssertTrue(writer.isSpent)
        XCTAssertEqual(writer.proposal?.message, Self.answer)
        accept()
        XCTAssertTrue(wire.sent("check").isEmpty)

        // Also during the very last check.
        writer.restart()
        XCTAssertNil(writer.proposal)
        try await go(to: .review)
        wire.during["check"] = { self.edit { $0.body = "Even more. " + $0.body } }
        accept()
        text = await ended()
        XCTAssertEqual(text, "Your message changed." + Self.copyOnly)
        XCTAssertEqual(applied, [])
        XCTAssertTrue(editor.draft.body.hasPrefix("Even more. More. Mine."))
    }

    func testAChangedQuoteSpendsAnAnswer() async throws {
        try await connect()
        for shape in DraftShape.quoting {
            try await compose()
            edit { $0.body = shape.body }
            try await go(to: .review)
            edit { $0.body = DraftShape.withAnotherQuote($0.body) }
            accept()
            let text = await ended()
            XCTAssertEqual(text, "Your message changed." + Self.copyOnly, shape.name)
        }
        XCTAssertTrue(wire.sent("check").isEmpty)
        XCTAssertEqual(applied, [])
    }

    /// The panel isn't the only one to notice, whether the draft has another quote or only the new body.
    func testTheEngineRefusesAnotherQuote() async throws {
        try await connect()
        for shape in DraftShape.quoting {
            for isInDraft in [true, false] {
                try await compose()
                edit { $0.body = shape.body }
                try await go(to: .review)
                let proposal = try XCTUnwrap(writer.proposal)
                if isInDraft { edit { $0.body = DraftShape.withAnotherQuote($0.body) } }
                let body = DraftShape.withAnotherQuote(shape.replaced)
                let refused = await failure { try await self.client().check(proposal, draft: self.editor.draft, body: body) }
                XCTAssertEqual(refused, "conflict", shape.name)
            }
        }
    }

    func testAChangedConversationSpendsAnAnswer() async throws {
        try await connect()
        try await compose()
        try await go(to: .review)
        let draft = editor.draft
        let thread = [MailKey(accountId: "work", threadId: "quote")]
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: thread, action: .trash), lane: .write)
        accept()
        let text = await ended()
        XCTAssertEqual(text, "Something changed in the meantime." + Self.copyOnly)
        XCTAssertEqual(applied, [])
        XCTAssertEqual(editor.draft, draft)
    }

    func testARequestEndsForOtherReasonsToo() async throws {
        let reasons: [(String, @MainActor () async throws -> Void)] = [
            ("Stopped.", { self.writer.stop() }),
            ("This conversation changed.", { self.writer.conversationChanged() }),
            // The composer reads the endpoint again when its settings close.
            ("The model provider changed.", { try await self.connect(self.target("model-b"), key: nil); self.writer.reload() }),
            // Without that, the engine still refuses the answer.
            ("The model provider changed.", { try await self.client().disconnect(); self.server.release() }),
            ("Your message changed.", { self.editor.busy = true; self.writer.editorChanged() }),
        ]
        for (index, (cause, happen)) in reasons.enumerated() {
            try await connect()
            server.hold()
            try await compose()
            try await go(to: .request)
            try await happen()
            let text = await ended()
            XCTAssertEqual(text, cause + Self.mayBeOut)
            XCTAssertEqual(writer.notice?.isProblem, cause != "Stopped.")
            server.release()
            try await Task.sleep(for: .milliseconds(60))
            XCTAssertNil(writer.proposal, cause)
            XCTAssertEqual(server.requests.count, index + 1, cause)
        }
    }

    func testAChangeInAnotherMailboxEndsNothing() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        let (own, other) = (client().changes, client(personal).changes)
        try await connect(target("model-b"), key: Self.key, personal)
        try await client(personal).disconnect()
        try await keys.forget("personal")
        XCTAssertEqual(client().changes, own)
        XCTAssertEqual(client(personal).changes, other + 3)
        writer.editorChanged()
        XCTAssertEqual(writer.preview, preview)
        XCTAssertNil(writer.notice)

        writer.consent = Self.approved
        writer.submit()
        await wait { writer.step == .review || writer.notice != nil }
        XCTAssertNil(writer.notice)
        XCTAssertEqual(writer.answered, preview)
        XCTAssertTrue(writer.canAccept)
    }

    func testClosingThePanelEndsEverything() async throws {
        try await connect()
        server.hold()
        try await compose()
        let draft = editor.draft
        try await go(to: .request)
        writer.close()
        XCTAssertFalse(writer.isOpen)
        XCTAssertNil(writer.notice)
        server.release()
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertNil(writer.proposal)
        writer.open()
        await wait { writer.isLoaded }
        try await go(to: .review)
        writer.close()
        XCTAssertNil(writer.proposal)
        XCTAssertEqual(editor.draft, draft)
        // The engine has forgotten it as well.
        let id = try XCTUnwrap(wire.sent("submit").last?["requestId"] as? String)
        await wait { wire.sent("cancel").contains { $0["id"] as? String == id } }
    }

    func testApprovalsAndAnswersExpire() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        writer.consent = Self.approved
        skipped = 181
        var text = await ended()
        XCTAssertEqual(text, "Time ran out." + Self.notSent)
        XCTAssertTrue(server.requests.isEmpty)
        skipped = 0
        try await go(to: .review)
        skipped = 901
        text = await ended()
        XCTAssertEqual(text, "Time ran out." + Self.copyOnly)
        accept()
        XCTAssertTrue(wire.sent("check").isEmpty)
        XCTAssertEqual(applied, [])
    }

    func testWithoutItsKeyNothingIsSent() async throws {
        try await connect(Self.remote)
        try await compose()
        try await go(to: .preview)
        keychain.refuse(.read)
        writer.consent = Self.approved
        writer.submit()
        var text = await ended()
        XCTAssertEqual(text, "Couldn’t open the Keychain. Unlock this device and try again." + Self.notSent)

        keychain.refuse()
        for item in try vault.endpointKeys() { try vault.delete(item) }
        try await go(to: .preview)
        writer.consent = Self.approved
        writer.submit()
        text = await ended()
        XCTAssertEqual(text, "Enter an API key for this provider in Settings." + Self.notSent)
        XCTAssertTrue(wire.sent("submit").isEmpty)

        try await connect(Self.remote)
        writer.reload()
        XCTAssertNil(writer.notice, "Solved in the settings")
        try await go(to: .preview)
        try await client().disconnect()
        writer.reload()
        text = await ended()
        XCTAssertEqual(text, "The model provider changed." + Self.notSent)
        await wait { writer.route == nil }
    }

    func testAFailedRequestIsNeverRepeated() async throws {
        let route = try await connect()
        let echo = #"{"error":{"message":"Bad key \#(Self.key)"}}"#
        let problems: [(Int, String, String)] = [
            (401, echo, "The server didn’t accept the API key."), (403, echo, "The server refused this."),
            (404, echo, "The server refused the request"), (429, echo, "The server’s limit is reached."),
            (500, echo, "The server failed"), (307, "", "The server refused this."), (200, "{}", "The server"),
        ]
        try await compose()
        for (index, (status, body, start)) in problems.enumerated() {
            server.reply(body, status: status)
            try await go(to: .request)
            let text = await ended()
            XCTAssertTrue(text.hasPrefix(start), "\(status): \(text)")
            XCTAssertTrue(text.hasSuffix(Self.mayBeOut), text)
            XCTAssertFalse(text.contains(Self.key))
            XCTAssertEqual(server.requests.count, index + 1)
            XCTAssertEqual(writer.step, .task)
        }
        server.close()
        try await Task.sleep(for: .milliseconds(20))
        try await go(to: .preview)
        writer.consent = Self.approved
        writer.submit()
        let text = await ended()
        XCTAssertTrue(text.hasPrefix("Couldn’t reach the server."), text)
        XCTAssertEqual(server.requests.count, problems.count)
        let current = try await client().current()
        XCTAssertEqual(current, route)
    }

    func testTheEngineRefusesADraftThatWasNotShown() async throws {
        try await connect()
        try await compose()
        try await go(to: .preview)
        let preview = try XCTUnwrap(writer.preview)
        var other = editor.draft
        other.body = "Something else." + Self.signature
        let first = await failure { try await self.client().submit(preview, draft: other, consent: Self.approved) }
        XCTAssertEqual(first, "conflict")
        // The attempt used up the approval.
        let second = await failure { try await self.client().submit(preview, draft: self.editor.draft, consent: Self.approved) }
        XCTAssertEqual(second, "unavailable")
        XCTAssertTrue(server.requests.isEmpty)
    }

    // MARK: Composer

    func testTheComposerWatchesTheDraftAndEndsWhenItGoesAway() async throws {
        try await connect()
        let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        editor = EditorSession(engine: engine, draft: draft, account: work, sender: "alex@northwind.example", existing: false, endpointKeys: keys)
        writer = try XCTUnwrap(editor.endpointWriter)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 900, height: 620), styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        let workspace = Workspace()
        window.contentViewController = NSHostingController(rootView: ComposeHost(session: editor).environment(workspace))
        window.contentView?.layoutSubtreeIfNeeded()
        writer.open()
        await wait { writer.isLoaded }
        try await Task.sleep(for: .milliseconds(60))
        try await go(to: .preview)
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertEqual(writer.step, .preview)
        edit { $0.body = "Typed. " + $0.body }
        var text = await ended()
        XCTAssertEqual(text, "Your message changed." + Self.notSent)

        // The conversation loads, reloads and only then changes.
        try await go(to: .preview)
        let thread: [MailMessage] = try await engine.call(.init(op: "thread", accountId: "work", threadId: "quote"))
        XCTAssertEqual(thread.count, 2)
        for messages in [thread, [], thread] {
            workspace.messages = messages
            try await Task.sleep(for: .milliseconds(60))
            XCTAssertEqual(writer.step, .preview)
        }
        workspace.messages.removeLast()
        text = await ended()
        XCTAssertEqual(text, "This conversation changed." + Self.notSent)
        server.hold()
        try await go(to: .request)
        window.contentViewController = nil
        await wait { !writer.isOpen }
        server.release()
        try await Task.sleep(for: .milliseconds(60))
        XCTAssertNil(writer.proposal)
        XCTAssertTrue(editor.draft.body.hasPrefix("Typed. "))
    }
}

/// Answers from fixed JSON, without the library, a server or a key.
@MainActor
private final class Script: AccountEngine {
    var answers = [String: JSON]()
    /// Happens while the answer to an action is on its way.
    var during = [String: @MainActor () -> Void]()
    private(set) var sent = [JSON]()

    func sent(_ action: String) -> [JSON] { sent.filter { $0["action"] as? String == action } }

    private func note(_ command: some Encodable) throws -> String {
        let command = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as! JSON
        sent.append(command)
        return command["action"] as! String
    }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        let action = try note(command)
        during[action]?()
        guard let answer = answers[action] else { throw MailFailure(code: "unavailable") }
        return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: answer))
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws { _ = try note(command) }
}

/// The messages that the user checks an answer against.
@MainActor
final class EndpointSourceTests: XCTestCase {
    private static let approved = Endpoint.Consent(cloud: true, charges: true)
    private static let signature = "\n\n-- \nAlex"
    private static let message = "Thanks for the correction to USD 650."
    private static let quoted: [JSON] = [
        ["id": "q1", "own": true, "text": "Is USD 800 for all 400 copies?"],
        ["id": "q2", "own": false, "text": "A correction: the new quote is USD 650.\n\n[left out]"],
    ]

    private let account = EndpointSourceTests.mailbox("work")
    private var script: Script!
    private var client: EndpointClient!
    private var draft: ComposeDraft!
    private var writer: EndpointWriter!

    private nonisolated static func mailbox(_ id: String) -> MailAccount {
        MailAccount(id: id, provider: .imap, email: id + "@northwind.example", name: "Alex", aliases: [], signature: "", sample: true)
    }

    override func setUp() async throws {
        script = Script()
        let target: JSON = ["provider": "ollama", "baseUrl": "http://127.0.0.1:11434/v1", "model": "m"]
        script.answers = [
            "status": ["eligible": true, "sampleOnly": true, "enabled": true, "loopback": true, "endpoint": target, "endpointId": "e"],
            "preview": [
                "accountId": "work", "threadId": "quote", "draftId": "d", "sources": Self.quoted, "sourceIds": ["q1", "q2"],
                "requestId": "r", "endpointId": "e", "endpoint": target, "loopback": true, "instructions": "Write.", "prompt": "Reply.",
                "omitted": 1, "withheld": 1, "shortened": false, "expiresAt": Int(Date().timeIntervalSince1970) + 180,
            ],
            "submit": [
                "proposalId": "p", "message": Self.message, "text": Self.message + Self.signature, "sourceIds": ["q1", "q2"],
                "revision": 0, "expiresAt": Int(Date().timeIntervalSince1970) + 900, "warnings": [String](),
            ],
        ]
        client = makeClient(for: account)
        draft = ComposeDraft(id: "d", accountId: "work", threadId: "quote", to: "maya@paper.example", body: "Mine." + Self.signature)
        writer = EndpointWriter(client: client, draft: { [unowned self] in draft })
        writer.open()
        await wait { writer.isLoaded }
    }

    override func tearDown() async throws { writer?.close() }

    private func makeClient(for account: MailAccount) -> EndpointClient {
        // Nothing is ever saved here, so this folder is never made.
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-sources-" + UUID().uuidString, isDirectory: true)
        let vault = KeyVault(bundle: "org.spoke.test", keychain: FakeKeychain(), usesDataProtection: true, isOnlyInstallation: false) { _ in folder }
        return EndpointClient(account: account, engine: script, keys: EndpointKeys(vault: vault))
    }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(10)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func review() async {
        writer.prepare()
        await wait { writer.step == .preview }
        writer.consent = Self.approved
        writer.submit()
        await wait { writer.step == .review }
    }

    /// What a preview for the draft fails with, or nil if it is accepted.
    private func refusal(_ task: SuggestionAction = .write) async -> Error? {
        do {
            _ = try await client.preview(draft, task, "")
            return nil
        } catch { return error }
    }

    private func openPlan(_ provider: MailProvider = .graph, verified: Bool = true, paused: Bool = false) async {
        writer.close()
        let connected = MailAccount(id: "work", provider: provider, email: account.email, name: "Alex",
                                    aliases: [], signature: "", sample: false)
        client = makeClient(for: connected)
        let desk = ChatGPTDesk()
        desk.signIn(checked: verified)
        desk.usage?["paused"] = paused
        script.answers["status"] = ["accountId": connected.id, "status": desk.status, "identity": desk.identity!,
                                    "models": desk.models!, "usage": desk.usage!]
        var preview = script.answers["preview"]!
        for field in ["endpoint", "endpointId", "loopback"] { preview[field] = nil }
        preview["service"] = "chatgpt"
        preview["model"] = "model-a"
        preview["cost"] = "One plan request."
        preview["identity"] = ["label": "Alex", "tag": "AAAA"]
        script.answers["previewPlan"] = preview
        script.answers["submitPlan"] = script.answers["submit"]
        writer = EndpointWriter(client: client, draft: { [unowned self] in draft })
        writer.open(plan: true)
        await wait { writer.isLoaded }
    }

    private struct PlanComposer: View {
        let writer: EndpointWriter
        let draft: ComposeDraft
        @FocusState private var focused: Bool

        var body: some View {
            EndpointPanel(writer: writer, draft: draft, canEdit: true, isInstructionFocused: $focused, onAccept: { _ in })
        }
    }

    func testChatGPTPromptStartsWithTheInstructionAndReturnOnlyOpensReview() async throws {
        await openPlan(.gmail)
        let original = draft
        XCTAssertTrue(writer.usesCompactPrompt)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 440, height: 420),
                              styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        defer { window.contentView = nil; window.close() }
        let view = NSHostingView(rootView: PlanComposer(writer: writer, draft: draft).padding(16))
        window.contentView = view
        view.layoutSubtreeIfNeeded()
        await wait { window.firstResponder is NSTextView }
        XCTAssertLessThan(view.fittingSize.height, 145)
        let field = try XCTUnwrap(window.firstResponder as? NSTextView)
        field.insertText("Make it shorter.", replacementRange: NSRange(location: NSNotFound, length: 0))
        await wait { self.writer.instruction == "Make it shorter." }
        let enter = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber,
            context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: false, keyCode: 36))
        window.sendEvent(enter)
        await wait { self.writer.step == .preview }
        XCTAssertFalse(writer.usesCompactPrompt)
        XCTAssertEqual(script.sent("previewPlan").count, 1)
        XCTAssertEqual(writer.consent, .init())
        XCTAssertTrue(script.sent("submitPlan").isEmpty)
        writer.stop()
        XCTAssertTrue(writer.usesCompactPrompt)
        XCTAssertEqual(writer.instruction, "Make it shorter.")
        XCTAssertEqual(draft, original)
    }

    func testConnectedPlanApprovalDoesNotUseTheAPIKeyOrChangeTheDraft() async throws {
        await openPlan(.imap)
        let original = draft
        XCTAssertEqual(writer.title, "Ask ChatGPT")
        XCTAssertEqual(writer.planModels.map(\.slug), ["model-a"])
        writer.prepare()
        await wait { writer.step == .preview }
        XCTAssertEqual(writer.preview?.plan, Endpoint.PlanChoice(model: "model-a", tag: "AAAA"))
        XCTAssertNil(writer.preview?.route)
        for consent in [Endpoint.Consent(), .init(cloud: true), .init(charges: true)] {
            writer.consent = consent
            writer.submit()
            XCTAssertEqual(writer.step, .preview)
        }
        XCTAssertTrue(script.sent("submitPlan").isEmpty)
        writer.consent = Self.approved
        writer.submit()
        writer.submit()
        await wait { writer.step == .review }
        XCTAssertEqual(original, draft)
        XCTAssertTrue(writer.canAccept)
        XCTAssertEqual(script.sent("submitPlan").count, 1)
        let sent = try XCTUnwrap(script.sent("submitPlan").first)
        XCTAssertEqual(Set(sent.keys), ["op", "action", "accountId", "requestId", "draft", "confirmCloud", "confirmBilling"])
        XCTAssertEqual(sent["requestId"] as? String, "r")
        XCTAssertEqual(sent["confirmCloud"] as? Bool, true)
        XCTAssertEqual(sent["confirmBilling"] as? Bool, true)
        XCTAssertEqual(script.sent("previewPlan").first?["model"] as? String, "model-a")
        XCTAssertTrue(script.sent("submit").isEmpty)
        XCTAssertTrue(script.sent("preview").isEmpty)
        XCTAssertEqual(script.sent("status").last?["op"] as? String, "chatgpt")
    }

    func testAChangedPlanOrMixedDestinationDiscardsThePreview() async {
        await openPlan(.pop3)
        for (field, value) in ["identity": ["tag": "other", "label": "Alex"] as Any, "model": "other",
                               "endpointId": "e", "loopback": false, "service": "other", "accountId": "other"] {
            let original = script.answers["previewPlan"]
            let cancelled = script.sent("cancel").count
            script.answers["previewPlan"]?[field] = value
            writer.prepare()
            await wait { self.script.sent("cancel").count > cancelled && self.writer.step == .task }
            XCTAssertNil(writer.preview)
            script.answers["previewPlan"] = original
        }
        XCTAssertTrue(script.sent("submitPlan").isEmpty)
    }

    func testGmailPlanRequiresANewTrainingChoiceForThePreview() async throws {
        await openPlan(.gmail)
        writer.prepare()
        await wait { writer.step == .preview }
        writer.consent = Self.approved
        writer.submit()
        XCTAssertEqual(writer.step, .preview)
        XCTAssertTrue(script.sent("submitPlan").isEmpty)
        writer.consent.noTraining = true
        writer.submit()
        await wait { writer.step == .review }
        XCTAssertEqual(script.sent("submitPlan").count, 1)
        XCTAssertEqual(script.sent("submitPlan").first?["confirmNoTraining"] as? Bool, true)
        XCTAssertEqual(writer.consent, .init())
        XCTAssertTrue(script.sent("submit").isEmpty)
    }

    func testPausedOrUntestedPlansNeverFallBack() async {
        await openPlan(verified: false)
        XCTAssertFalse(writer.usesCompactPrompt)
        writer.prepare()
        XCTAssertNil(writer.planChoice)
        await openPlan(paused: true)
        XCTAssertFalse(writer.usesCompactPrompt)
        writer.prepare()
        XCTAssertNil(writer.planChoice)
        XCTAssertTrue(script.sent("previewPlan").isEmpty)
        XCTAssertTrue(script.sent("preview").isEmpty)
    }

    func testEditingWhileChatGPTRespondsDiscardsTheAnswer() async {
        await openPlan()
        writer.prepare()
        await wait { writer.step == .preview }
        script.during["submitPlan"] = { [unowned self] in
            draft.body = "Edited."
            writer.editorChanged()
        }
        writer.consent = Self.approved
        writer.submit()
        await wait { !script.sent("cancel").isEmpty }
        XCTAssertNil(writer.proposal)
        XCTAssertEqual(draft.body, "Edited.")
        XCTAssertFalse(writer.canAccept)
    }

    func testTheReviewKeepsTheExactExcerptsOfItsRequest() async throws {
        XCTAssertTrue(writer.usesCompactPrompt)
        writer.prepare()
        await wait { writer.step == .preview }
        XCTAssertFalse(writer.usesCompactPrompt)
        XCTAssertNil(writer.answered)
        let preview = try XCTUnwrap(writer.preview)
        writer.consent = Self.approved
        writer.submit()
        await wait { writer.step == .review }
        XCTAssertFalse(writer.usesCompactPrompt)
        XCTAssertEqual(writer.answered, preview)
        XCTAssertEqual(writer.answered?.sources, [
            .init(id: "q1", own: true, text: "Is USD 800 for all 400 copies?"),
            .init(id: "q2", own: false, text: "A correction: the new quote is USD 650.\n\n[left out]"),
        ])
        // The engine has them already. They never go back.
        XCTAssertEqual(Set(try XCTUnwrap(script.sent("submit").first).keys),
                       ["op", "accountId", "action", "endpointId", "requestId", "draft", "confirmCloud", "confirmBilling"])
    }

    func testTheMessagesStayAsLongAsTheAnswer() async throws {
        await review()
        let request = try XCTUnwrap(writer.answered)
        let edited = "More. " + draft.body
        draft.body = edited
        writer.editorChanged()
        XCTAssertTrue(writer.isSpent)
        XCTAssertFalse(writer.canAccept)
        XCTAssertEqual(writer.answered, request, "The answer can still be copied, so it can still be checked")
        XCTAssertEqual(draft.body, edited)
        writer.restart()
        XCTAssertNil(writer.answered)
        await review()
        writer.close()
        XCTAssertNil(writer.answered)
    }

    func testAnEditOnTheWayBringsNoMessages() async throws {
        for action in ["preview", "submit"] {
            script.during = [action: { self.draft.body = "More. " + self.draft.body }]
            writer.prepare()
            if action == "submit" {
                await wait { writer.step == .preview }
                writer.consent = Self.approved
                writer.submit()
            }
            await wait { writer.notice != nil }
            XCTAssertEqual(writer.step, .task, action)
            XCTAssertNil(writer.preview, action)
            XCTAssertNil(writer.proposal, action)
            XCTAssertNil(writer.answered, action)
        }
    }

    func testAPreviewForSomethingElseIsRefused() async throws {
        let blank: [JSON] = [Self.quoted[0], ["id": "q2", "own": false, "text": " \n"]]
        let twice: [JSON] = [Self.quoted[0], Self.quoted[0]]
        let changes: [(name: String, fields: JSON)] = [
            ("other mailbox", ["accountId": "personal"]), ("other draft", ["draftId": "other"]),
            ("other conversation", ["threadId": "other"]), ("no conversation", ["threadId": NSNull()]),
            ("no messages", ["sources": [JSON]()]), ("one message missing", ["sources": [Self.quoted[1]]]),
            ("other order", ["sources": Array(Self.quoted.reversed())]), ("unnamed messages", ["sourceIds": [String]()]),
            ("blank message", ["sources": blank]), ("same message twice", ["sources": twice, "sourceIds": ["q1", "q1"]]),
        ]
        let valid = script.answers["preview"]!
        for (index, change) in changes.enumerated() {
            script.answers["preview"] = valid.merging(change.fields) { $1 }
            let error = await refusal()
            XCTAssertEqual(error as? MailFailure, MailFailure(code: "conflict"), change.name)
            XCTAssertEqual(script.sent("cancel").count, index + 1, change.name)
        }
        script.answers["preview"] = valid
        let error = await refusal()
        XCTAssertNil(error)
    }

    func testAPreviewWithIncompleteMessagesIsRefused() async throws {
        let valid = script.answers["preview"]!
        for field in ["accountId", "draftId", "sources"] {
            var preview = valid
            preview[field] = nil
            script.answers["preview"] = preview
            let error = await refusal()
            XCTAssertTrue(error is DecodingError, field)
        }
        for field in ["id", "own", "text"] {
            var source = Self.quoted[1]
            source[field] = nil
            var preview = valid
            preview["sources"] = [Self.quoted[0], source]
            script.answers["preview"] = preview
            let error = await refusal()
            XCTAssertTrue(error is DecodingError, field)
        }
        writer.prepare()
        await wait { writer.notice != nil }
        XCTAssertEqual(writer.step, .task)
        XCTAssertNil(writer.preview)
        XCTAssertTrue(script.sent("submit").isEmpty)
    }

    func testOnlyWritingQuotesMessages() async throws {
        let tasks = SuggestionAction.allCases.filter { $0 != .write }
        for task in tasks {
            let error = await refusal(task)
            XCTAssertEqual(error as? MailFailure, MailFailure(code: "conflict"), task.rawValue)
        }
        script.answers["preview"]!["sources"] = [JSON]()
        script.answers["preview"]!["sourceIds"] = [String]()
        script.answers["submit"]!["sourceIds"] = [String]()
        for task in tasks {
            writer.action = task
            await review()
            XCTAssertEqual(writer.answered?.sources, [], task.rawValue)
            XCTAssertTrue(writer.canAccept, task.rawValue)
            writer.restart()
        }
        // A new message belongs to no conversation.
        draft.threadId = nil
        script.answers["preview"]!["threadId"] = NSNull()
        writer.action = .write
        await review()
        XCTAssertEqual(writer.answered?.sources, [])
        XCTAssertNil(writer.answered?.threadId)
    }

    func testAnAnswerFromOtherMessagesIsRefused() async throws {
        for ids in [["q2", "q1"], ["q2"], ["q1", "q2", "q3"], []] {
            script.answers["submit"]!["sourceIds"] = ids
            writer.prepare()
            await wait { writer.step == .preview }
            writer.consent = Self.approved
            writer.submit()
            await wait { writer.notice != nil }
            XCTAssertEqual(writer.step, .task, "\(ids)")
            XCTAssertNil(writer.proposal, "\(ids)")
            XCTAssertNil(writer.answered, "\(ids)")
        }
    }

    func testAPreviewIsSentOnlyForItsOwnDraftAndMailbox() async throws {
        let preview = try await client.preview(draft, .write, "")
        let count = script.sent.count
        let other = Self.mailbox("personal")
        let attempts: [(EndpointClient, ComposeDraft)] = [
            (client, ComposeDraft(id: "other", accountId: "work", threadId: "quote")),
            (client, ComposeDraft(id: "d", accountId: "work", threadId: "other")),
            (client, ComposeDraft(id: "d", accountId: "personal", threadId: "quote")),
            (makeClient(for: other), draft),
            (makeClient(for: other), ComposeDraft(id: "d", accountId: "personal", threadId: "quote")),
        ]
        for (client, draft) in attempts {
            do {
                _ = try await client.submit(preview, draft: draft, consent: Self.approved)
                XCTFail("Sent for \(draft.accountId) \(draft.id)")
            } catch { XCTAssertEqual(error as? MailFailure, MailFailure(code: "conflict")) }
        }
        XCTAssertEqual(script.sent.count, count, "Refused before anything is asked")
    }
}

/// What a connected mailbox can use, whatever the engine says.
@MainActor
final class ConnectedEndpointTests: XCTestCase {
    private static let approved = Endpoint.Consent(cloud: true, charges: true)
    private static let local = "http://127.0.0.1:11434/v1"

    private var script: Script!
    private var client: EndpointClient!

    override func setUp() async throws {
        script = Script()
        client = makeClient(sample: false)
        answer("status")
    }

    private func makeClient(sample: Bool, provider: MailProvider = .gmail) -> EndpointClient {
        let account = MailAccount(id: "real", provider: provider, email: "real@example.test", name: "", aliases: [], signature: "", sample: sample)
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-connected-" + UUID().uuidString, isDirectory: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        let vault = KeyVault(bundle: "org.spoke.test", keychain: FakeKeychain(), usesDataProtection: true, isOnlyInstallation: false) { _ in folder }
        XCTAssertNoThrow(try vault.rootKey(createIfMissing: true))
        return EndpointClient(account: account, engine: script, keys: EndpointKeys(vault: vault))
    }

    /// Answers as for a connected mailbox, with an endpoint if there is an address.
    private func answer(_ action: String, _ provider: String = "ollama", at address: String? = nil, model: String = "m",
                        changing fields: JSON = [:]) {
        var status: JSON = ["eligible": true, "sampleOnly": false, "localOnly": false, "gmailDirectOnly": true, "enabled": address != nil, "loopback": address != nil]
        if let address {
            status["endpoint"] = ["provider": provider, "baseUrl": address, "model": model]
            status["endpointId"] = "e"
        }
        script.answers[action] = status.merging(fields) { $1 }
    }

    private func failure<T>(_ work: () async throws -> T) async -> String {
        do {
            _ = try await work()
            return "none"
        } catch let error as MailFailure {
            return error.code
        } catch {
            return "\(error)"
        }
    }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(10)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    func testCloudWritingRequiresTheSelectedMailboxKeyAndEachApproval() async throws {
        let url = "https://api.openai.com/v1"
        for service: MailProvider in [.gmail, .graph, .imap, .pop3] {
            let user = makeClient(sample: false, provider: service)
            XCTAssertTrue(EndpointClient.isOffered(for: user.account))
            if service != .gmail { XCTAssertEqual(user.providers, Endpoint.Provider.allCases) }
            XCTAssertEqual(Endpoint.starts(for: user.account, isSetUp: false).map(\.provider), [.openai])
            let remote: JSON = ["gmailDirectOnly": service == .gmail, "loopback": false]
            answer("status", changing: remote)
            answer("inspect", "openai", at: url, changing: remote.merging(["enabled": false]) { $1 })
            let route = try await user.inspect(.init(provider: .openai, model: "m"))
            let missing = await failure { try await user.setUp(route, key: nil, consent: Self.approved) }
            XCTAssertEqual(missing, "noKey")
            let declined: [Endpoint.Consent] = [.init(), .init(cloud: true), .init(charges: true)]
            let calls = script.sent.count
            for consent in declined {
                let refused = await failure { try await user.setUp(route, key: "fixture", consent: consent) }
                XCTAssertEqual(refused, "denied")
            }
            XCTAssertEqual(script.sent.count, calls)
            answer("setup", "openai", at: url, changing: remote)
            try await user.setUp(route, key: "fixture", consent: Self.approved)
            script.answers["status"] = script.answers["setup"]
            let draft = ComposeDraft(id: "d", accountId: "real", to: "recipient@example.test", body: "Hello")
            script.answers["preview"] = [
                "accountId": "real", "draftId": "d", "sources": [], "sourceIds": [],
                "requestId": "r", "endpointId": "e", "endpoint": try XCTUnwrap(script.answers["setup"]?["endpoint"]),
                "loopback": false, "instructions": "Write.", "prompt": "Hello", "omitted": 0, "withheld": 0,
                "shortened": false, "expiresAt": Int(Date().timeIntervalSince1970) + 180,
            ]
            let preview = try await user.preview(draft, .write, "Say hello")
            XCTAssertEqual(preview.route, route)
            XCTAssertNil(script.sent("preview").last?["apiKey"])
            let submits = script.sent("submit").count
            for consent in declined + (service == .gmail ? [Self.approved] : []) {
                let rejected = await failure { try await user.submit(preview, draft: draft, consent: consent) }
                XCTAssertEqual(rejected, "denied")
            }
            XCTAssertEqual(script.sent("submit").count, submits)
            script.answers["submit"] = [
                "proposalId": "p", "message": "Hello!", "text": "Hello!", "sourceIds": [], "revision": draft.revision,
                "expiresAt": Int(Date().timeIntervalSince1970) + 900, "warnings": [],
            ]
            let approved = Endpoint.Consent(cloud: true, charges: true, noTraining: service == .gmail)
            let proposal = try await user.submit(preview, draft: draft, consent: approved)
            XCTAssertEqual(script.sent("submit").last?["confirmNoTraining"] as? Bool, service == .gmail ? true : nil)
            XCTAssertEqual(proposal.message, "Hello!")
            XCTAssertEqual(script.sent("submit").count, submits + 1)
            XCTAssertEqual(script.sent("submit").last?["apiKey"] as? String, "fixture")
            XCTAssertEqual(draft.body, "Hello")
        }
    }

    func testCloudAccessRejectsDisabledRoutesAndContradictoryStatus() async throws {
        let user = makeClient(sample: false, provider: .graph)
        let url = "https://models.example/v1"
        for fields: JSON in [["sampleOnly": true], ["localOnly": NSNull()], ["localOnly": true], ["loopback": true], ["enabled": false]] {
            let remote: JSON = ["gmailDirectOnly": false, "loopback": false]
            answer("status", "openaiCompatible", at: url, changing: remote.merging(fields) { $1 })
            let result = await failure { try await user.current() }
            XCTAssertEqual(result, "denied", "\(fields)")
        }
        for bad in ["http://models.example/v1", "https://user@models.example/v1", "https://localhost/v1", "https://127.0.0.1/v1"] {
            answer("status", "openaiCompatible", at: bad, changing: ["gmailDirectOnly": false, "loopback": false])
            let result = await failure { try await user.current() }
            XCTAssertEqual(result, "denied", bad)
        }
        answerWithABlockedRoute()
        script.answers["status"]?["gmailDirectOnly"] = false
        let stale = try await user.saved()
        XCTAssertEqual(stale?.isUsable, false)
        let current = await failure { try await user.current() }
        XCTAssertEqual(current, "denied")
        XCTAssertEqual(Set(script.sent.compactMap { $0["action"] as? String }), ["status"])
    }

    func testLocalModelsStayLocalWhenTheMailboxAlsoAllowsCloud() async throws {
        let user = makeClient(sample: false, provider: .pop3)
        answer("inspect", at: Self.local, model: "", changing: ["gmailDirectOnly": false])
        answer("status", at: Self.local, changing: ["gmailDirectOnly": false])
        let route = try await user.inspect(.init(provider: .ollama))
        script.answers["discover"] = ["endpointId": "e", "models": ["local", "large:cloud", "large-cloud"]]
        let models = try await user.models(at: route, key: nil, consent: Self.approved)
        XCTAssertEqual(models, ["local"])
        answer("status", at: Self.local, model: "other:cloud", changing: ["gmailDirectOnly": false])
        let result = await failure { try await user.current() }
        XCTAssertEqual(result, "cloudModel")
    }

    func testOnlyACanonicalAddressOnThisDeviceIsAccepted() async {
        let target = Endpoint.Target(provider: .openaiCompatible, baseUrl: "typed", model: "m")
        for address in [Self.local, "http://127.0.0.2:8080/v1", "http://[::1]:8080/v1", "https://127.0.0.1/v1"] {
            answer("inspect", "openaiCompatible", at: address)
            let result = await failure { try await self.client.inspect(target) }
            XCTAssertEqual(result, "none", address)
            answer("inspect", "openaiCompatible", at: address, changing: ["loopback": false])
            let remote = await failure { try await self.client.inspect(target) }
            XCTAssertEqual(remote, "denied", address)
        }
        for address in ["https://models.example/v1", "http://localhost:8080/v1", "http://127.0.0.1.example/v1", "http://127.1/v1",
                        "http://127.0.0.01/v1", "http://192.168.0.2/v1", "http://0.0.0.0/v1", "http://user@127.0.0.1/v1", "ftp://127.0.0.1/v1", ""] {
            answer("inspect", "openaiCompatible", at: address)
            let result = await failure { try await self.client.inspect(target) }
            XCTAssertEqual(result, "denied", address)
            // Not even one that is saved already.
            answer("status", "openaiCompatible", at: address)
            let saved = await failure { try await self.client.current() }
            XCTAssertEqual(saved, "denied", address)
        }
    }

    func testGmailRefusesAnUnexpectedAPIAddressEvenIfReportedEligible() async {
        for (provider, url) in [("openai", "https://api.openai.com/v1"), ("anthropic", "https://api.anthropic.com/v1")] {
            for address in [url, url + "/proxy", "https://models.example/v1"] {
                answer("status", provider, at: address, changing: ["loopback": false])
                let result = await failure { try await self.client.current() }
                XCTAssertEqual(result, address == url ? "none" : "denied")
            }
        }
    }

    func testUnlistedProvidersAndForwardedModelsNeverReachTheEngine() async throws {
        for provider in Endpoint.Provider.allCases where !client.providers.contains(provider) {
            let result = await failure { try await self.client.inspect(.init(provider: provider, model: "m")) }
            XCTAssertEqual(result, "denied", provider.rawValue)
        }
        for model in ["gpt-oss:120b-cloud", "qwen3:CLOUD"] {
            let result = await failure { try await self.client.inspect(.init(provider: .ollama, model: model)) }
            XCTAssertEqual(result, "cloudModel", model)
        }
        XCTAssertTrue(script.sent.isEmpty)

        // They are left out of the server's own list as well.
        answer("inspect", at: Self.local, model: "")
        let route = try await client.inspect(.init(provider: .ollama))
        script.answers["discover"] = ["endpointId": "e", "models": ["llama3.2", "gpt-oss:120b-cloud"]]
        let models = try await client.models(at: route, key: nil, consent: Self.approved)
        XCTAssertEqual(models, ["llama3.2"])
    }

    func testTheEngineMustAgreeOnTheKindOfMailbox() async {
        for fields: JSON in [["eligible": false], ["sampleOnly": true], ["localOnly": true], ["localOnly": NSNull()],
                             ["gmailDirectOnly": false], ["gmailDirectOnly": NSNull()]] {
            answer("status", changing: fields)
            let result = await failure { try await self.client.current() }
            XCTAssertEqual(result, "denied", "\(fields)")
        }
        let sample = makeClient(sample: true)
        answer("status")
        let mistaken = await failure { try await sample.current() }
        XCTAssertEqual(mistaken, "denied")
        answer("status", changing: ["sampleOnly": true, "gmailDirectOnly": false])
        let right = await failure { try await sample.current() }
        XCTAssertEqual(right, "none")
    }

    /// A cloud route that was saved while the mailbox was a sample, as the engine reports it now.
    private func answerWithABlockedRoute() {
        answer("status", "gemini", at: "https://generativelanguage.googleapis.com/v1beta/openai",
               changing: ["eligible": false, "sampleOnly": true, "enabled": false, "loopback": false])
    }

    private func openSettings() async -> EndpointSetup {
        let setup = EndpointSetup(client: client)
        setup.load()
        await wait { !setup.isBusy }
        XCTAssertTrue(setup.isLoaded)
        XCTAssertNil(setup.notice)
        return setup
    }

    func testABlockedRouteIsNeverUsed() async throws {
        answerWithABlockedRoute()
        let saved = try await client.saved()
        let route = try XCTUnwrap(saved?.route)
        XCTAssertEqual(saved?.isUsable, false)
        XCTAssertEqual(route.target.provider, .gemini)
        let hasKey = try await client.hasKey(for: route)
        XCTAssertFalse(hasKey)
        let results = [
            await failure { try await self.client.current() },
            await failure { try await self.client.preview(ComposeDraft(id: "d", accountId: "real"), .write, "") },
            await failure { try await self.client.inspect(route.target) },
            await failure { try await self.client.models(at: route, key: nil, consent: Self.approved) },
            await failure { try await self.client.setUp(route, key: "fixture-only", consent: Self.approved) },
        ]
        XCTAssertEqual(results, Array(repeating: "denied", count: results.count))
        XCTAssertEqual(Set(script.sent.compactMap { $0["action"] as? String }), ["status"])

        // An engine that lets it through changes nothing.
        answer("status", "openaiCompatible", at: "https://models.example/v1")
        let mistaken = try await client.saved()
        XCTAssertEqual(mistaken?.isUsable, false)
        // An answer that contradicts itself, or means another kind of mailbox, is still refused.
        for fields: JSON in [["sampleOnly": false], ["gmailDirectOnly": false], ["enabled": true]] {
            answerWithABlockedRoute()
            script.answers["status"]!.merge(fields) { $1 }
            let result = await failure { try await self.client.saved() }
            XCTAssertEqual(result, "denied", "\(fields)")
        }
    }

    func testABlockedRouteCanBeDisconnected() async throws {
        answerWithABlockedRoute()
        let setup = await openSettings()
        XCTAssertEqual(setup.saved?.isUsable, false)
        XCTAssertEqual(setup.provider, .openai)
        XCTAssertEqual(setup.model, "")
        answer("disconnect")
        script.during["disconnect"] = { self.answer("status") }
        setup.disconnect()
        await wait { !setup.isBusy }
        XCTAssertNil(setup.notice)
        XCTAssertNil(setup.selected)
        XCTAssertEqual(script.sent("disconnect").count, 1)
    }

    func testABlockedRouteCanBeReplaced() async throws {
        answerWithABlockedRoute()
        let setup = await openSettings()
        setup.choose(.ollama)
        answer("inspect", at: Self.local, changing: ["enabled": false])
        answer("setup", at: Self.local)
        setup.model = "m"
        setup.startReview(.save)
        await wait { !setup.isBusy }
        XCTAssertNil(setup.notice)
        XCTAssertEqual(setup.review?.hasKey, false)
        XCTAssertEqual(setup.review?.needsKey, false)
        script.during["setup"] = { self.answer("status", at: Self.local) }
        setup.consent = Self.approved
        setup.approve()
        await wait { !setup.isBusy }
        XCTAssertTrue(setup.isDone)
        let current = try await client.current()
        XCTAssertEqual(current?.target.provider, .ollama)
    }

    func testBothApprovalsAreStillNeeded() async throws {
        answer("inspect", at: Self.local)
        let route = try await client.inspect(.init(provider: .ollama, model: "m"))
        let count = script.sent.count
        for consent in [Endpoint.Consent(), .init(cloud: true), .init(charges: true)] {
            let listing = await failure { try await self.client.models(at: route, key: nil, consent: consent) }
            let setup = await failure { try await self.client.setUp(route, key: nil, consent: consent) }
            XCTAssertEqual([listing, setup], ["denied", "denied"])
        }
        XCTAssertEqual(script.sent.count, count)
        answer("setup", at: Self.local)
        try await client.setUp(route, key: nil, consent: Self.approved)
        XCTAssertEqual(script.sent("setup").count, 1)
    }

    func testSettingsOfferDirectProvidersAndLocalServers() async {
        XCTAssertEqual(client.providers, [.openai, .anthropic, .ollama, .lmStudio, .openaiCompatible, .anthropicCompatible])
        for (requested, expected) in [(nil, Endpoint.Provider.openai), (.lmStudio, .lmStudio), (.anthropic, .anthropic), (.gemini, .openai)] as [(Endpoint.Provider?, Endpoint.Provider)] {
            let setup = EndpointSetup(client: client, provider: requested)
            setup.load()
            await wait { setup.isLoaded && !setup.isBusy }
            XCTAssertEqual(setup.provider, expected)
            setup.choose(.gemini)
            XCTAssertEqual(setup.provider, expected)
            setup.choose(.ollama)
            setup.model = "gpt-oss:120b-cloud"
            setup.startReview(.save)
            await wait { setup.notice != nil }
            XCTAssertNil(setup.review)
        }
        let account = client.account
        XCTAssertEqual(Endpoint.starts(for: account, isSetUp: false).map(\.provider), [.openai])
        XCTAssertEqual(Endpoint.starts(for: account, isSetUp: true).map(\.provider), [nil])
    }
}
#endif
