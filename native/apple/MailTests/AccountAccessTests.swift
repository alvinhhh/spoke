#if os(macOS)
import AppKit
import XCTest
@testable import Spoke

private final class FakeKeychain: Keychain, @unchecked Sendable {
    enum Action { case add, copy, update, delete }
    struct Entry: Equatable {
        let service, account, group: String
        var value: Data
    }

    private let usesDataProtection: Bool
    private let lock = NSLock()
    private var stored = [Entry]()
    private var log = [Action]()
    private var defaultGroup = "group.first"
    private var refusal: (Action, String) -> OSStatus? = { _, _ in nil }

    init(usesDataProtection: Bool = true) { self.usesDataProtection = usesDataProtection }

    var entries: [Entry] { lock.withLock { stored } }
    var actions: [Action] { lock.withLock { log } }
    var writes: Int { actions.filter { $0 != .copy }.count }

    func names(_ prefix: String) -> [String] { entries.map(\.account).filter { $0.hasPrefix(prefix) } }
    func clear() { lock.withLock { stored = [] } }
    func plant(_ service: String, _ account: String) {
        lock.withLock { stored.append(Entry(service: service, account: account, group: defaultGroup, value: Data([1]))) }
    }
    func moveDefaultGroup(to group: String) { lock.withLock { defaultGroup = group } }
    func refuse(_ rule: @escaping (Action, String) -> OSStatus?) { lock.withLock { refusal = rule } }
    func allow() { refuse { _, _ in nil } }

    private func begin(_ action: Action, _ request: [CFString: Any]) -> OSStatus? {
        XCTAssertEqual(request[kSecClass] as? String, kSecClassGenericPassword as String)
        XCTAssertEqual(request[kSecUseDataProtectionKeychain] as? Bool, usesDataProtection ? true : nil)
        XCTAssertEqual(request[kSecAttrSynchronizable] as? Bool, usesDataProtection ? false : nil)
        log.append(action)
        return refusal(action, request[kSecAttrAccount] as? String ?? "")
    }

    private func matches(_ request: [CFString: Any]) -> [Int] {
        stored.indices.filter { index in
            [(kSecAttrService, stored[index].service), (kSecAttrAccount, stored[index].account), (kSecAttrAccessGroup, stored[index].group)]
                .allSatisfy { key, value in request[key].map { $0 as? String == value } ?? true }
        }
    }

    func add(_ item: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if let status = begin(.add, item) { return status }
            XCTAssertEqual(item[kSecAttrAccessible] as? String, usesDataProtection ? kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String : nil)
            let entry = Entry(service: item[kSecAttrService] as! String, account: item[kSecAttrAccount] as! String,
                              group: item[kSecAttrAccessGroup] as? String ?? defaultGroup, value: item[kSecValueData] as! Data)
            let isTaken = stored.contains { $0.service == entry.service && $0.account == entry.account && $0.group == entry.group }
            if !isTaken { stored.append(entry) }
            return isTaken ? errSecDuplicateItem : errSecSuccess
        }
    }

    func copy(_ query: [CFString: Any], _ result: inout CFTypeRef?) -> OSStatus {
        lock.withLock {
            if let status = begin(.copy, query) { return status }
            let found = matches(query).map { stored[$0] }
            guard let first = found.first else { return errSecItemNotFound }
            if query[kSecReturnData] as? Bool == true {
                result = first.value as CFData
                return errSecSuccess
            }
            let attributes = found.map { [kSecAttrService: $0.service, kSecAttrAccount: $0.account, kSecAttrAccessGroup: $0.group] }
            let isAll = query[kSecMatchLimit] as? String == kSecMatchLimitAll as String
            result = isAll ? attributes as CFArray : attributes[0] as CFDictionary
            return errSecSuccess
        }
    }

    func update(_ query: [CFString: Any], _ change: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if let status = begin(.update, query) { return status }
            let found = matches(query)
            for index in found { stored[index].value = change[kSecValueData] as! Data }
            return found.isEmpty ? errSecItemNotFound : errSecSuccess
        }
    }

    func delete(_ query: [CFString: Any]) -> OSStatus {
        lock.withLock {
            if let status = begin(.delete, query) { return status }
            let found = Set(matches(query))
            stored = stored.indices.filter { !found.contains($0) }.map { stored[$0] }
            return found.isEmpty ? errSecItemNotFound : errSecSuccess
        }
    }
}

@MainActor
private final class Desk: IdentityProviding, AccountEngine {
    private struct Done: Codable {}
    private struct Page: Codable { var more = false, changed = 1 }

    static let people = [
        "ana": person("graph-ana", .graph, "ana@example.test"),
        "ben": person("graph-ben", .graph, "ben@example.test"),
        "eve": person("graph-ana", .graph, "ana@example.test"),
        "gus": person("gmail-gus", .gmail, "gus@example.test"),
        "hal": person("gmail-hal", .gmail, "hal@example.test"),
    ]

    var now = Date(timeIntervalSince1970: 1_000_000)
    var pick = "ana"
    var googleRefreshes: [Bool] = []
    var cached = [String]()
    var perAccountCache = false
    var renewals: [Data?] = []
    var mailboxes = [MailAccount]()
    var rejected = Set<String>()
    var canForce = true
    var password = "app-password"
    var outgoingPassword: String?
    var servers = [String: MailServerSettings]()
    var refusals = [String: Error]()
    var held = Set<String>()
    var registered: @MainActor () async -> Void = {}
    var syncingStandard: @MainActor () async -> Void = {}
    private var log = [(op: String, detail: String)]()
    private var sent = [[String: Any]]()
    private var tokens = [String: NativeToken]()
    private var issued = 0

    private static func person(_ id: String, _ provider: MailProvider, _ email: String) -> MailAccount {
        MailAccount(id: id, provider: provider, email: email, name: "", aliases: [], signature: "", sample: false)
    }

    func calls(_ op: String) -> [String] { log.filter { $0.op == op }.map(\.detail) }
    func requests(_ op: String) -> [NSDictionary] { sent.filter { $0["op"] as? String == op }.map { $0 as NSDictionary } }

    private func refuse(_ op: String) throws { if let error = refusals[op] { throw error } }

    private func accepts(_ value: Any?) -> Bool {
        if let outgoingPassword {
            return value as? [String: String] == ["incoming": password, "outgoing": outgoingPassword]
        }
        return value as? String == password
    }

    private func perform(_ op: String, _ detail: String = "") async throws {
        log.append((op, detail))
        let deadline = Date().addingTimeInterval(5)
        while held.contains(op) {
            guard Date() < deadline else { throw MailFailure(code: "stuck") }
            if op != "renew", op != "googleFinish" { try Task.checkCancellation() }
            await Task { try? await Task.sleep(for: .milliseconds(1)) }.value
        }
        try Task.checkCancellation()
        try refuse(op)
    }

    private func issue(_ subject: String) -> NativeToken {
        issued += 1
        let cache = perAccountCache ? Data("\(subject).cache.\(issued)".utf8) : nil
        let token = NativeToken(accessToken: "\(subject).\(issued)", subject: subject,
                                expiresAt: Int64(now.timeIntervalSince1970) + 3600, credential: cache)
        tokens[subject] = token
        return token
    }

    private func grant(_ subject: String) -> NativeToken {
        let token = issue(subject)
        return NativeToken(accessToken: token.accessToken, subject: subject, expiresAt: token.expiresAt,
                           credential: Data("\(subject).refresh.\(issued)".utf8))
    }

    func signInGoogle(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken {
        try await perform("googleStart", hint ?? "")
        try await perform("googleFinish")
        return grant(pick)
    }

    func renewGoogle(clientId: String, subject: String, credential: Data, forceRefresh: Bool) async throws -> NativeToken {
        let cache = String(decoding: credential, as: UTF8.self)
        googleRefreshes.append(forceRefresh)
        try await perform("googleRefresh", cache)
        guard cache.hasPrefix("\(subject).refresh.") else { throw NativeIdentityError.wrongAccount }
        return grant(subject)
    }

    func signInMicrosoft(clientId: String, hint: String?, presenting: IdentityPresenter) async throws -> NativeToken {
        do {
            try await perform("signIn", hint ?? "")
            if !cached.contains(pick) { cached.append(pick) }
            try refuse("signedIn")
            return issue(pick)
        } catch { throw NativeIdentity.category(of: error) }
    }

    func renewMicrosoft(clientId: String, subject: String, credential: Data?, forceRefresh: Bool) async throws -> NativeToken {
        do {
            renewals.append(credential)
            try await perform("renew", forceRefresh ? subject + " forced" : subject)
            guard cached.contains(subject) else { throw NativeIdentityError.interactionRequired }
            let isFresh = tokens[subject].map { $0.expiresAt > Int64(now.timeIntervalSince1970) } ?? false
            return isFresh && !(forceRefresh && canForce) ? tokens[subject]! : issue(subject)
        } catch { throw NativeIdentity.category(of: error) }
    }

    func microsoftSubjects(clientId: String) throws -> [String] {
        try refuse("subjects")
        return cached
    }

    func disconnectMicrosoft(clientId: String, subject: String) throws {
        log.append(("disconnect", subject))
        try refuse("disconnect")
        cached.removeAll { $0 == subject }
    }

    func discardGoogleSession() { log.append(("discard", "")) }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        if (command as? MailRequest)?.op == "loadMessage" { XCTAssertEqual(lane, .sync) }
        let answer = try await reply(to: command)
        try Task.checkCancellation()
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(answer))
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {
        _ = try await reply(to: command)
        try Task.checkCancellation()
    }

    private func reply(to command: any Encodable) async throws -> any Encodable {
        let request = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as! [String: Any]
        let op = request["op"] as! String
        let detail = ["token", "accountId", "session", "refreshToken", "loginHint"].compactMap { request[$0] as? String }.first ?? ""
        sent.append(request)
        try await perform(op, detail)
        switch op {
        case "accounts": return mailboxes
        case "connect":
            guard !rejected.contains(detail) else { throw MailFailure(code: "unauthorized") }
            let account = Self.people[String(detail.prefix { $0 != "." })]!
            guard request["expectedId"] as? String ?? account.id == account.id else { throw MailFailure(code: "wrongAccount") }
            if !mailboxes.contains(account) { mailboxes.append(account) }
            await registered()
            return account
        case "remove":
            guard mailboxes.contains(where: { $0.id == detail }) else { throw MailFailure(code: "wrongAccount") }
            mailboxes.removeAll { $0.id == detail }
            try refuse("removed")
            return Done()
        case "prepareStandard":
            struct Enrollment: Encodable {
                let account: MailAccount
                let receipt: String?
            }
            var settings = try JSONDecoder().decode(MailServerSettings.self, from: JSONSerialization.data(withJSONObject: request["settings"]!))
            settings.incomingHost = settings.incomingHost.lowercased()
            guard accepts(request["appPassword"]) else { throw MailFailure(code: "unauthorized") }
            let account = Self.person("\(settings.provider)-\(settings.incomingHost)", settings.provider, settings.email)
            guard request["expectedId"] as? String ?? account.id == account.id else { throw MailFailure(code: "wrongAccount") }
            let existing = mailboxes.contains(account)
            if existing, let original = servers[account.id], original != settings {
                throw MailFailure(code: "wrongAccount")
            }
            servers[account.id] = settings
            if !existing { mailboxes.append(account) }
            await registered()
            return Enrollment(account: account, receipt: existing ? "confirmed" : nil)
        case "resumeStandard":
            guard servers[detail] != nil, request["receipt"] as? String == "confirmed" else {
                throw MailFailure(code: "conflict")
            }
            return Done()
        case "serverSettings":
            guard let settings = servers[detail] else { throw MailFailure(code: "wrongAccount") }
            return settings
        case "sync", "backgroundSync", "syncStandard", "checkReplies", "loadMessage":
            guard !rejected.contains(detail), op != "syncStandard" || accepts(request["appPassword"]) else {
                throw MailFailure(code: "unauthorized")
            }
            if op == "syncStandard" { await syncingStandard() }
            return Page()
        default: throw MailFailure(code: "invalid")
        }
    }
}

@MainActor
final class AccountAccessTests: XCTestCase {
    func testSignInDoesNotAssumeThereIsAlreadyAMailbox() {
        for code in ["offline", "rateLimited", "conflict", "unauthorized", "denied"] {
            let failure = MailFailure(code: code)
            XCTAssertNotEqual(failure.signInDescription, failure.errorDescription)
            XCTAssertTrue(failure.signInDescription.localizedCaseInsensitiveContains("sign"))
        }
        for code in ["signInWindow", "signInBrowser", "signInTimeout", "googleClient", "wrongAccount"] {
            let failure = MailFailure(code: code)
            XCTAssertEqual(failure.signInDescription, failure.errorDescription)
        }
    }

    private let keychain = FakeKeychain()
    private let desk = Desk()
    private let folder = FileManager.default.temporaryDirectory
        .appendingPathComponent("spoke-accounts-" + UUID().uuidString, isDirectory: true)
    private let server = MailServerSettings(
        provider: .imap, email: "ida@example.test", username: "ida", incomingHost: "IMAP.example.test", incomingPort: 993,
        smtpUsername: "ida", smtpHost: "smtp.example.test", smtpPort: 465, startTls: false)
    private let sample = MailAccount(
        id: "work", provider: .graph, email: "alex@example.test", name: "", aliases: [], signature: "", sample: true)

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    private func vault(_ installation: String = "first", mailFolder: String? = nil, isOnlyInstallation: Bool = false) -> KeyVault {
        let support = folder.appendingPathComponent(installation, isDirectory: true)
        return KeyVault(bundle: "org.spoke.test", folder: mailFolder, keychain: keychain, usesDataProtection: true,
                        isOnlyInstallation: isOnlyInstallation) { _ in support }
    }

    private func launch(_ vault: KeyVault? = nil) throws -> AccountAccess {
        let vault = vault ?? self.vault()
        _ = try vault.rootKey(createIfMissing: true)
        return AccountAccess(host: AccountHost(
            identity: desk, vault: vault,
            client: { $0 == .gmail ? "google-client" : "microsoft-client" }, presenter: { Self.hiddenWindow() }, now: { self.desk.now }))
    }

    @discardableResult
    private func signIn(_ access: AccountAccess, _ subject: String, existing: MailAccount? = nil) async throws -> MailAccount {
        desk.pick = subject
        return try await access.connect(Desk.people[subject]!.provider, engine: desk, existing: existing)
    }

    private func code<T>(_ work: () async throws -> T) async -> String {
        do {
            _ = try await work()
            return "ok"
        } catch let error as MailFailure { return error.code } catch is CancellationError { return "cancelled" } catch { return "\(error)" }
    }

    private func wait(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(5)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func settle() async { try? await Task.sleep(for: .milliseconds(25)) }

    private func connect(_ access: AccountAccess, _ settings: MailServerSettings? = nil, password: String = "app-password",
                         existing: MailAccount? = nil) async throws -> MailAccount {
        try await access.connect(settings ?? server, password: password, engine: desk, existing: existing)
    }

    private func record(_ account: MailAccount) throws -> [String: Any]? {
        try vault().load(accountId: account.id).map { try JSONSerialization.jsonObject(with: $0) as! [String: Any] }
    }

    private func subject(_ account: MailAccount) throws -> String? { try record(account)?["subject"] as? String }

    private func secret(_ account: MailAccount) throws -> String? {
        try (record(account)?["credential"] as? String).flatMap { Data(base64Encoded: $0) }.map { String(decoding: $0, as: UTF8.self) }
    }

    private func expireTokens() { desk.now += 4000 }

    // MARK: Removing an account

    func testRemovalDeletesTheSignInAndTheModelKeyIndependently() async throws {
        let access = try launch()
        let ben = try await signIn(access, "ben")
        try vault().store(Data("ben".utf8), for: .init(accountId: ben.id, endpointId: "local"))
        let others = keychain.names("endpoint.")
        func signInWithAKey() async throws -> MailAccount {
            let ana = try await signIn(access, "ana")
            try vault().store(Data("ana".utf8), for: .init(accountId: ana.id, endpointId: "local"))
            return ana
        }

        var ana = try await signInWithAKey()
        XCTAssertEqual(keychain.names("endpoint.").count, 2)
        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertEqual(keychain.names("endpoint."), others)
        XCTAssertNil(try record(ana))

        ana = try await signInWithAKey()
        keychain.refuse { action, item in action == .delete && item.hasPrefix("endpoint.") ? errSecInteractionNotAllowed : nil }
        let keyLeft = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(keyLeft, "cleanup")
        XCTAssertEqual(desk.mailboxes, [ben])
        XCTAssertNil(try record(ana), "The sign-in goes anyway")
        XCTAssertEqual(keychain.names("endpoint.").count, 2)
        keychain.allow()
        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertEqual(keychain.names("endpoint."), others)

        ana = try await signInWithAKey()
        desk.refusals["disconnect"] = NativeIdentityError.locked
        let signInLeft = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(signInLeft, "cleanup")
        XCTAssertNotNil(try record(ana))
        XCTAssertEqual(keychain.names("endpoint."), others, "The model key goes anyway")
        XCTAssertNotNil(try record(ben))
    }

    func testARemovalThatFailsHalfwayCanBeFinished() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let ben = try await signIn(access, "ben")
        desk.refusals["disconnect"] = NativeIdentityError.locked

        let first = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(first, "cleanup")
        XCTAssertEqual(desk.mailboxes, [ben])
        XCTAssertEqual(try subject(ana), "ana", "The record names what is left to remove")

        desk.refusals = [:]
        let second = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(second, "ok", "The engine no longer knows the account")
        XCTAssertNil(try record(ana))
        XCTAssertNotNil(try record(ben))
        XCTAssertEqual(desk.cached, ["ben"])
    }

    func testAnInterruptedRemovalIsFinishedAtTheNextLaunch() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let ben = try await signIn(access, "ben")
        let gus = try await signIn(access, "gus")
        desk.mailboxes = [ben]

        let next = try launch()
        try await next.reconcile(engine: desk)
        XCTAssertNil(try record(ana))
        XCTAssertNil(try record(gus))
        XCTAssertEqual(desk.cached, ["ben"])
        let token = try await next.access(ben, engine: desk)
        XCTAssertTrue(token.hasPrefix("ben."))
    }

    func testALockedVaultStopsARemovalBeforeAnyMailIsDeleted() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        keychain.refuse { action, _ in action == .copy ? errSecInteractionNotAllowed : nil }
        let locked = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(locked, "storage")
        XCTAssertEqual(desk.calls("remove"), [])
        XCTAssertEqual(desk.cached, ["ana"])

        keychain.allow()
        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertNil(try record(ana))
        XCTAssertEqual(desk.cached, [])
    }

    func testRemovalContinuesWhenTheEngineFailsAfterDeleting() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        desk.refusals["removed"] = MailFailure(code: "storage")
        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertNil(try record(ana))
        XCTAssertEqual(desk.cached, [])
    }

    func testARefusedRemovalKeepsTheSignIn() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        desk.refusals["remove"] = MailFailure(code: "unsent")
        let refused = await code { try await access.remove(ana, discard: false, engine: desk) }
        XCTAssertEqual(refused, "unsent")
        desk.refusals["accounts"] = MailFailure(code: "internal")
        let unknown = await code { try await access.remove(ana, discard: false, engine: desk) }
        XCTAssertEqual(unknown, "unsent", "Not knowing is not the same as removed")
        XCTAssertNotNil(try record(ana))
        XCTAssertEqual(desk.cached, ["ana"])
        let token = try await access.access(ana, engine: desk)
        XCTAssertEqual(token, "ana.1")
    }

    func testRemovingADamagedRecordPreservesOtherMicrosoftAccounts() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let ben = try await signIn(access, "ben")
        let gus = try await signIn(access, "gus")
        for account in [ana, gus] { try vault().store(accountId: account.id, value: Data("damaged".utf8)) }

        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertNil(try vault().load(accountId: ana.id))
        XCTAssertEqual(try subject(ben), "ben")
        XCTAssertEqual(desk.cached, ["ben"])
        try await access.remove(gus, discard: true, engine: desk)
        XCTAssertNil(try vault().load(accountId: gus.id))
        XCTAssertEqual(desk.calls("disconnect"), ["ana"])
    }

    func testDamagedRecordCleanupLeavesNewSubjectsToThePendingAttempt() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        try vault().store(accountId: ana.id, value: Data("damaged".utf8))
        let pending: [String: Any] = [
            "client": "MICROSOFT-CLIENT", "before": ["ANA"], "started": desk.now.timeIntervalSinceReferenceDate
        ]
        let attempt = try vault().add(attempt: JSONSerialization.data(withJSONObject: pending))
        desk.cached.append("ben")

        keychain.refuse { action, item in action == .copy && item == attempt.name ? errSecInteractionNotAllowed : nil }
        let locked = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(locked, "cleanup")
        XCTAssertEqual(desk.calls("disconnect"), [])
        XCTAssertNotNil(try vault().load(accountId: ana.id))

        keychain.allow()
        try await access.remove(ana, discard: true, engine: desk)
        XCTAssertEqual(desk.calls("disconnect"), ["ana"])
        XCTAssertEqual(desk.cached, ["ben"])
        XCTAssertNil(try vault().load(accountId: ana.id))
        XCTAssertNotNil(try vault().read(attempt))

        try await launch().reconcile(engine: desk)
        XCTAssertEqual(desk.cached, [])
        XCTAssertNil(try vault().read(attempt))
    }

    func testDamagedRecordCleanupNeedsEveryRemainingBinding() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let ben = try await signIn(access, "ben")
        let saved = try XCTUnwrap(vault().load(accountId: ben.id))
        let damaged = Data("damaged".utf8)
        try vault().store(accountId: ana.id, value: damaged)
        let name = try XCTUnwrap(keychain.entries.first { $0.value == saved }?.account)
        keychain.refuse { action, item in action == .copy && item == name ? errSecInteractionNotAllowed : nil }

        let locked = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(locked, "cleanup")
        XCTAssertEqual(desk.mailboxes, [ben])
        keychain.allow()
        try vault().remove(accountId: ben.id)
        let missing = await code { try await access.reconcile(engine: desk) }
        XCTAssertEqual(missing, "storage")
        try vault().store(accountId: ben.id, value: damaged)
        let unreadable = await code { try await access.reconcile(engine: desk) }
        XCTAssertEqual(unreadable, "storage")
        var otherClient = try XCTUnwrap(JSONSerialization.jsonObject(with: saved) as? [String: Any])
        otherClient["client"] = "different-client"
        try vault().store(accountId: ben.id, value: JSONSerialization.data(withJSONObject: otherClient))
        let ambiguous = await code { try await access.reconcile(engine: desk) }
        XCTAssertEqual(ambiguous, "storage")
        XCTAssertEqual(desk.calls("disconnect"), [])
        XCTAssertEqual(try vault().load(accountId: ana.id), damaged)

        try vault().store(accountId: ben.id, value: saved)
        try await launch().reconcile(engine: desk)
        XCTAssertEqual(desk.cached, ["ben"])
        XCTAssertNil(try vault().load(accountId: ana.id))
    }

    func testDamagedRecordSurvivesUntilMicrosoftCleanupSucceeds() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let damaged = Data("damaged".utf8)
        try vault().store(accountId: ana.id, value: damaged)
        desk.refusals["subjects"] = NativeIdentityError.locked
        let failed = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(failed, "cleanup")
        XCTAssertEqual(desk.calls("disconnect"), [])
        XCTAssertEqual(try vault().load(accountId: ana.id), damaged)

        desk.refusals = ["disconnect": NativeIdentityError.locked]
        let blocked = await code { try await launch().reconcile(engine: desk) }
        XCTAssertEqual(blocked, "storage")
        XCTAssertEqual(desk.cached, ["ana"])
        XCTAssertEqual(try vault().load(accountId: ana.id), damaged)

        desk.refusals = [:]
        keychain.refuse { action, item in action == .delete && item.hasPrefix("account.") ? errSecNotAvailable : nil }
        let interrupted = await code { try await launch().reconcile(engine: desk) }
        XCTAssertEqual(interrupted, "storage")
        XCTAssertEqual(desk.cached, [])
        XCTAssertEqual(try vault().load(accountId: ana.id), damaged)

        keychain.allow()
        try await launch().reconcile(engine: desk)
        XCTAssertEqual(desk.calls("disconnect"), ["ana", "ana"], "Retrying the deletion does not disconnect again")
        XCTAssertNil(try vault().load(accountId: ana.id))
    }

    func testASampleAccountNeedsNoVault() async throws {
        let access = try launch()
        desk.mailboxes = [sample]
        keychain.refuse { _, _ in errSecInteractionNotAllowed }
        let token = await code { try await access.access(sample, engine: desk) }
        XCTAssertEqual(token, "wrongAccount")
        try await access.remove(sample, discard: true, engine: desk)
        XCTAssertEqual(desk.mailboxes, [])
    }

    // MARK: Signing in

    func testReconnectingAsSomeoneElseChangesNothing() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let new = await code { try await signIn(access, "ben", existing: ana) }
        XCTAssertEqual(new, "wrongAccount")
        XCTAssertEqual(desk.mailboxes, [ana])
        XCTAssertEqual(desk.cached, ["ana"], "The account picked by mistake is not left behind")

        let ben = try await signIn(access, "ben")
        let connected = await code { try await signIn(access, "ben", existing: ana) }
        XCTAssertEqual(connected, "wrongAccount")
        XCTAssertEqual(desk.cached, ["ana", "ben"], "An account in use stays")
        XCTAssertEqual(try subject(ana), "ana")
        XCTAssertEqual(try subject(ben), "ben")
        XCTAssertEqual(desk.calls("signIn"), ["", ana.email, "", ana.email])
        XCTAssertEqual(keychain.names("attempt."), [])
    }

    func testAFailedSignInLeavesNothingBehind() async throws {
        let access = try launch()
        desk.cached = ["zoe"]
        let steps: [(String, Error, String)] = [
            ("signedIn", NativeIdentityError.missingConsent, "denied"),
            ("connect", MailFailure(code: "offline"), "offline"),
        ]
        for (op, error, expected) in steps {
            desk.refusals = [op: error]
            let result = await code { try await signIn(access, "ana") }
            XCTAssertEqual(result, expected)
            XCTAssertEqual(desk.cached, ["zoe"], expected)
            XCTAssertEqual(keychain.names("a"), [], expected)
        }

        desk.refusals = [:]
        for step in ["signIn", "connect"] {
            desk.held = [step]
            let count = desk.calls(step).count
            let attempt = Task { try await signIn(access, "ana") }
            await wait { desk.calls(step).count > count }
            access.cancelSignIn()
            let cancelled = await code { try await attempt.value }
            XCTAssertEqual(cancelled, "cancelled")
            XCTAssertEqual(desk.cached, ["zoe"], step)
            XCTAssertEqual(keychain.names("a"), [], step)
        }

        desk.held = []
        keychain.refuse { action, name in action == .add && name.hasPrefix("account.") ? errSecNotAvailable : nil }
        for subject in ["ana", "gus"] {
            let unsaved = await code { try await signIn(access, subject) }
            XCTAssertEqual(unsaved, "storage")
        }
        let server = await code { try await connect(access) }
        XCTAssertEqual(server, "storage")
        XCTAssertEqual(desk.cached, ["zoe"])
        XCTAssertEqual(desk.mailboxes, [])
        XCTAssertEqual(desk.requests("remove").first, ["op": "remove", "accountId": "graph-ana", "discardUnsent": false])

        desk.refusals["remove"] = MailFailure(code: "internal")
        let kept = await code { try await connect(access) }
        XCTAssertEqual(kept, "storage")
        let ida = try XCTUnwrap(desk.mailboxes.first)
        let next = await code { try await access.sync(ida, engine: desk) }
        XCTAssertEqual(next, "unauthorized")
        keychain.allow()
        _ = try await connect(access, existing: ida)
        _ = try await access.sync(ida, engine: desk)
    }

    func testACrashDuringSignInIsCleanedUpAtTheNextLaunch() async throws {
        let crashed = try launch()
        desk.cached = ["zoe"]
        desk.held = ["connect"]
        let attempt = Task { try await signIn(crashed, "ana") }
        await wait { !desk.calls("connect").isEmpty }
        XCTAssertEqual(desk.cached, ["zoe", "ana"])

        try await launch().reconcile(engine: desk)
        XCTAssertEqual(desk.cached, ["zoe"], "Only the interrupted sign-in is undone")
        XCTAssertEqual(keychain.names("attempt."), [])
        crashed.cancelSignIn()
        _ = await attempt.result
    }

    func testAFailedCleanupKeepsTheFirstErrorAndIsRetried() async throws {
        let access = try launch()
        desk.refusals = ["connect": MailFailure(code: "offline"), "disconnect": NativeIdentityError.locked]
        let result = await code { try await signIn(access, "ana") }
        XCTAssertEqual(result, "offline")
        let early = await code { try await access.reconcile(engine: desk) }
        XCTAssertEqual(early, "storage")
        XCTAssertEqual(desk.cached, ["ana"])
        XCTAssertEqual(keychain.names("attempt.").count, 1)

        desk.refusals = [:]
        try await access.reconcile(engine: desk)
        XCTAssertEqual(desk.cached, [])
        XCTAssertEqual(keychain.names("attempt."), [])
    }

    func testAResultThatArrivesAfterARelaunchIsCleanedUp() async throws {
        for isLate in [true, false] {
            let crashed = try launch()
            desk.held = ["signIn"]
            let attempt = Task { try await signIn(crashed, "ana") }
            await wait { keychain.names("attempt.").count == 1 }

            let next = try launch()
            try await next.reconcile(engine: desk)
            XCTAssertEqual(keychain.names("attempt.").count, 1, "Microsoft Authenticator may still answer")
            if isLate { desk.cached = ["ana"] } else { desk.now += 3601 }
            try await next.reconcile(engine: desk)
            XCTAssertEqual(desk.cached, [])
            XCTAssertEqual(keychain.names("attempt."), [])
            crashed.cancelSignIn()
            _ = await attempt.result
        }
    }

    func testNothingIsRemovedWhileAConnectedAccountCannotBeRead() async throws {
        let access = try launch()
        try await signIn(access, "ana")
        let name = try XCTUnwrap(keychain.names("account.").first)
        desk.refusals = ["connect": MailFailure(code: "offline")]
        keychain.refuse { action, item in action == .copy && item == name ? errSecInteractionNotAllowed : nil }
        _ = await code { try await signIn(access, "ben") }
        XCTAssertEqual(desk.cached, ["ana", "ben"])
        let result = await code { try await access.reconcile(engine: desk) }
        XCTAssertEqual(result, "storage")
        XCTAssertEqual(desk.calls("disconnect"), [])

        keychain.allow()
        try await access.reconcile(engine: desk)
        XCTAssertEqual(desk.cached, ["ana"])
        XCTAssertEqual(keychain.names("attempt."), [])
    }

    func testAMailboxNeverMovesToAnotherPerson() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        for existing in [nil, ana] {
            let result = await code { try await signIn(access, "eve", existing: existing) }
            XCTAssertEqual(result, "wrongAccount")
            XCTAssertEqual(try subject(ana), "ana")
            XCTAssertEqual(desk.cached, ["ana"])
        }
    }

    func testReconnectingStopsWhenTheSavedAccountCannotBeRead() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        keychain.refuse { action, name in action == .copy && name.hasPrefix("account.") ? errSecInteractionNotAllowed : nil }
        let result = await code { try await signIn(access, "ana", existing: ana) }
        XCTAssertEqual(result, "storage")
        XCTAssertEqual(desk.calls("connect"), ["ana.1"])
        XCTAssertEqual(desk.cached, ["ana"])
    }

    private static func hiddenWindow() -> NSWindow {
        NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 300), styleMask: [.titled], backing: .buffered, defer: true)
    }

    func testSignInCanUseTheSetupWindowWithoutAKeyWindowOrRootController() throws {
        let setup = Self.hiddenWindow()
        let other = Self.hiddenWindow()
        XCTAssertTrue(try AccountHost.signInWindow(key: setup, main: other, visible: []) === setup)
        XCTAssertTrue(try AccountHost.signInWindow(key: nil, main: setup, visible: [other]) === setup)
        XCTAssertTrue(try AccountHost.signInWindow(key: nil, main: nil, visible: [setup]) === setup)
        XCTAssertThrowsError(try AccountHost.signInWindow(key: nil, main: nil, visible: [])) {
            XCTAssertEqual(($0 as? MailFailure)?.code, "signInWindow")
        }
        let root = try XCTUnwrap(setup.contentView)
        let before = root.subviews
        let anchor = try NativeIdentity.microsoftPresenter(in: setup)
        XCTAssertTrue(anchor.viewController.view.window === setup)
        XCTAssertTrue(setup.contentView === root)
        anchor.detach()
        XCTAssertEqual(root.subviews, before)
        XCTAssertFalse(setup.isVisible)
    }

    func testSignInKeepsAnAttachedController() throws {
        let setup = Self.hiddenWindow()
        let controller = NSViewController()
        controller.view = NSView(frame: setup.frame)
        setup.contentViewController = controller
        let anchor = try NativeIdentity.microsoftPresenter(in: setup)
        XCTAssertTrue(anchor.viewController === controller)
        anchor.detach()
        XCTAssertTrue(controller.view.window === setup)
        XCTAssertFalse(setup.isVisible)
    }

    func testMicrosoftPresenterRejectsADetachedWindow() {
        let setup = Self.hiddenWindow()
        setup.contentView = nil
        XCTAssertThrowsError(try NativeIdentity.microsoftPresenter(in: setup)) {
            XCTAssertEqual(NativeIdentity.category(of: $0), .signInWindow)
        }
        XCTAssertFalse(setup.isVisible)
    }

    // MARK: Signing in through the browser

    func testGoogleOnlyAcceptsTheActiveTabAndExactRedirect() throws {
        let scheme = "com.googleusercontent.apps.test"
        let previous = GoogleReturn(scheme: scheme, state: "before")
        let current = GoogleReturn(scheme: scheme, state: "current")
        let base = scheme + ":/oauth2callback"
        let late = try XCTUnwrap(URL(string: base + "?code=old&state=before"))
        XCTAssertTrue(previous.accepts(late))
        XCTAssertFalse(current.accepts(late))
        for query in ["code=next&state=current&scope=openid", "state=current&error=access_denied",
                      "state=current&code=abc%2F123&authuser=0", "state=current&code=next#"] {
            XCTAssertTrue(current.accepts(try XCTUnwrap(URL(string: base + "?" + query))))
        }
        for request in [
            base + "?code=1", base + "?state=current", base + "?state=current&code=",
            base + "?state=current&state=before&code=1", base + "?state=current&%73tate=current&code=1",
            base + "?state=current&code=1&code=2", base + "?state=current&code=1&error=denied",
            base + "?state=current&code=1#extra", base + "/?state=current&code=1",
            scheme + "://foreign/oauth2callback?state=current&code=1",
            scheme + ":/%6Fauth2callback?state=current&code=1",
            scheme + "-other:/oauth2callback?state=current&code=1",
        ] {
            XCTAssertFalse(current.accepts(try XCTUnwrap(URL(string: request))), request)
        }
    }

    func testCancellingABrowserSignInMakesRoomForTheNext() async throws {
        let access = try launch()
        for step in ["googleStart", "googleFinish"] {
            desk.held = [step]
            let attempt = Task { try await signIn(access, "gus") }
            await wait { !desk.calls(step).isEmpty }
            let busy = await code { try await signIn(access, "gus") }
            XCTAssertEqual(busy, "conflict")
            access.cancelSignIn()
            await settle()
            if step == "googleStart" { desk.held = [] }
            let result = await code { try await attempt.value }
            XCTAssertEqual(result, "cancelled")
        }
        XCTAssertEqual(desk.calls("googleFinish").count, 1)
        XCTAssertTrue(desk.calls("connect").isEmpty)

        desk.held = []
        let gus = try await signIn(access, "gus")
        XCTAssertEqual(try record(gus)?["client"] as? String, "google-client")
        XCTAssertEqual(try subject(gus), "gus")
        XCTAssertTrue(desk.requests("googleStart").isEmpty)
        XCTAssertTrue(desk.requests("googleFinish").isEmpty)
    }

    func testLegacyGoogleCredentialRequiresReconnectAndKeepsMail() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        var old = try XCTUnwrap(record(gus))
        old["client"] = "previous-desktop-client"
        old["subject"] = ""
        old["credential"] = Data("legacy-refresh".utf8).base64EncodedString()
        try vault().store(accountId: gus.id, value: JSONSerialization.data(withJSONObject: old))
        let again = try launch()
        let failure = await code { try await again.access(gus, engine: desk) }
        XCTAssertEqual(failure, "unauthorized")
        XCTAssertTrue(desk.calls("googleRefresh").isEmpty)
        XCTAssertEqual(try secret(gus), "legacy-refresh")
        let other = await code { try await signIn(again, "hal", existing: gus) }
        XCTAssertEqual(other, "wrongAccount")
        XCTAssertEqual(try secret(gus), "legacy-refresh")
        let same = try await signIn(again, "gus", existing: gus)
        XCTAssertEqual(same, gus)
        XCTAssertEqual(try subject(gus), "gus")
        XCTAssertEqual(desk.mailboxes, [gus])
        XCTAssertTrue(desk.requests("googleRefresh").isEmpty)
    }

    func testGoogleSignInRejectsAnUnexpectedSubjectBeforeContactingMail() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        let old = try secret(gus)
        let attempts = desk.calls("connect")
        let failure = await code { try await signIn(access, "hal", existing: gus) }
        XCTAssertEqual(failure, "wrongAccount")
        XCTAssertEqual(desk.calls("connect"), attempts)
        XCTAssertEqual(try secret(gus), old)
    }

    func testServerSetupHintsTheAddressButOnlyBindsTheAuthorizedMailbox() async throws {
        let access = try launch()
        for (subject, provider, operation) in [("ana", MailProvider.graph, "signIn"), ("gus", .gmail, "googleStart")] {
            desk.pick = subject
            let account = try await access.connect(provider, engine: desk, loginHint: "alias@example.test")
            XCTAssertEqual(account, Desk.people[subject])
            XCTAssertEqual(desk.calls(operation), ["alias@example.test"])
            _ = try await access.connect(provider, engine: desk, existing: account, loginHint: "ignored@example.test")
            XCTAssertEqual(desk.calls(operation), ["alias@example.test", account.email])
        }
    }

    func testGoogleChoosingAnExistingAccountDoesNotReplaceItsSession() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        let first = try secret(gus)
        let duplicate = await code {
            try await access.connect(.gmail, engine: desk, loginHint: "hal@example.test")
        }
        XCTAssertEqual(duplicate, "googleAlreadyConnected")
        XCTAssertEqual(desk.mailboxes, [gus])
        XCTAssertEqual(try secret(gus), first)
        XCTAssertTrue(desk.calls("remove").isEmpty)
        let hal = try await signIn(access, "hal")
        XCTAssertEqual(desk.mailboxes, [gus, hal])
        XCTAssertEqual(try secret(gus), first)
    }

    func testReconnectingStaysWithTheSameGoogleAccount() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        let other = await code { try await signIn(access, "hal", existing: gus) }
        XCTAssertEqual(other, "wrongAccount")
        XCTAssertEqual(desk.mailboxes, [gus])
        XCTAssertEqual(desk.calls("remove"), [], "The engine refused the other account before adding it")
        XCTAssertEqual(try secret(gus), "gus.refresh.1")
        try await signIn(access, "gus", existing: gus)
        XCTAssertEqual(desk.calls("googleStart"), ["", gus.email, gus.email])
        XCTAssertEqual(try secret(gus), "gus.refresh.3")
    }

    func testACancelWhileTheMailboxIsAddedLeavesNoMailbox() async throws {
        let access = try launch()
        let attempts = [{ try await self.signIn(access, "ana") }, { try await self.signIn(access, "gus") }, { try await self.connect(access) }]
        desk.registered = {
            self.desk.mailboxes.append(self.sample)
            access.cancelSignIn()
        }
        for attempt in attempts {
            desk.mailboxes = []
            let result = await code(attempt)
            XCTAssertEqual(result, "cancelled")
            XCTAssertEqual(desk.mailboxes, [sample])
            XCTAssertEqual(desk.cached, [])
            XCTAssertEqual(keychain.names("a"), [])
        }

        desk.registered = {}
        for attempt in attempts { _ = try await attempt() }
        let mailboxes = desk.mailboxes, entries = keychain.entries
        desk.registered = { access.cancelSignIn() }
        for attempt in attempts {
            let result = await code(attempt)
            XCTAssertEqual(result, "cancelled")
        }
        XCTAssertEqual(desk.mailboxes, mailboxes, "Accounts that were already there stay")
        XCTAssertEqual(keychain.entries, entries)
        XCTAssertEqual(desk.cached, ["ana"])
    }

    func testRegistrationsThatAppearDuringSignInAreNotRolledBackTogether() async throws {
        let access = try launch()
        let unrelated = MailAccount(id: "other", provider: .imap, email: "other@example.test",
                                    name: "", aliases: [], signature: "", sample: false)
        desk.registered = { self.desk.mailboxes.append(unrelated) }
        keychain.refuse { action, name in action == .add && name.hasPrefix("account.") ? errSecNotAvailable : nil }
        let failure = await code { try await connect(access) }
        XCTAssertEqual(failure, "storage")
        XCTAssertEqual(desk.mailboxes, [unrelated])
        keychain.allow()
        desk.mailboxes = []
        desk.registered = {
            self.desk.mailboxes.append(unrelated)
            access.cancelSignIn()
        }
        let cancelled = await code { try await connect(access) }
        XCTAssertEqual(cancelled, "cancelled")
        XCTAssertEqual(desk.mailboxes.count, 2)
        XCTAssertTrue(desk.mailboxes.contains(unrelated))
        XCTAssertEqual(desk.calls("remove").count, 1)
    }

    func testACancelWhileTheSignInIsSavedIsTooLate() async throws {
        let access = try launch()
        keychain.refuse { action, name in
            if action == .add, name.hasPrefix("account.") { DispatchQueue.main.sync { access.cancelSignIn() } }
            return nil
        }
        for subject in ["ana", "gus"] {
            let account = try await signIn(access, subject)
            XCTAssertNotNil(try record(account))
        }
        let ida = try await connect(access)
        XCTAssertEqual(try secret(ida), "app-password")
        XCTAssertEqual(desk.mailboxes.count, 3)
        XCTAssertEqual(desk.cached, ["ana"])
        XCTAssertEqual(keychain.names("attempt."), [])
    }

    func testAFailedSaveKeepsWhatWorked() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        keychain.refuse { action, _ in action == .update ? errSecNotAvailable : nil }
        let result = await code { try await signIn(access, "gus", existing: gus) }
        XCTAssertEqual(result, "storage")
        let token = try await access.access(gus, engine: desk)
        XCTAssertEqual(token, "gus.1")
    }

    // MARK: Mail servers

    func testLegacyServerSettingsKeepImplicitIncomingTLSEvenOnPort143() throws {
        let legacy = Data("""
        {"provider":"imap","email":"ida@example.test","username":"ida","incomingHost":"imap.example.test",
         "incomingPort":143,"smtpUsername":"send","smtpHost":"smtp.example.test","smtpPort":587,"startTls":true}
        """.utf8)
        let settings = try JSONDecoder().decode(MailServerSettings.self, from: legacy)
        XCTAssertFalse(settings.incomingStartTls)
        XCTAssertEqual(settings.incomingDestination, .init(title: "IMAP · TLS", address: "imap.example.test:143", user: "ida"))
        XCTAssertEqual(settings.smtpDestination, .init(title: "SMTP · STARTTLS", address: "smtp.example.test:587", user: "send"))
        let encoded = try JSONEncoder().encode(settings)
        var fields = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        XCTAssertNil(fields["incomingStartTls"])
        fields["incomingStartTls"] = false
        let explicit = try JSONSerialization.data(withJSONObject: fields)
        XCTAssertEqual(try JSONDecoder().decode(MailServerSettings.self, from: explicit), settings)
    }

    func testPopSuggestionStaysWithItsAddressAndPreservesCustomOutgoingSettings() throws {
        var settings = server
        var pop = server
        pop.provider = .pop3
        pop.incomingHost = "pop.example.test"
        pop.incomingPort = 995
        pop.username = "other-login"
        let object = try JSONSerialization.jsonObject(with: JSONEncoder().encode(pop))
        let encoded = try JSONSerialization.data(withJSONObject: ["pop3Settings": object])
        let route = try JSONDecoder().decode(MailSettingsResult.self, from: encoded)
        let offer = try XCTUnwrap(settings.pop3Draft(route.pop3Settings))
        XCTAssertNil(settings.pop3Draft(server))
        pop.email = "elsewhere@example.test"
        XCTAssertNil(settings.pop3Draft(pop))
        settings.smtpHost = "custom.example.test"
        let imap = settings.selectIncomingProtocol(.pop3, restoring: offer)
        XCTAssertEqual(settings.incomingHost, "pop.example.test")
        XCTAssertEqual(settings.username, "other-login")
        XCTAssertEqual(settings.smtpHost, "custom.example.test")
        settings.email = pop.email
        _ = settings.selectIncomingProtocol(.imap, restoring: imap)
        XCTAssertEqual(settings.incomingHost, "")
        XCTAssertEqual(settings.username, pop.email)
    }

    func testIncomingEncryptionFollowsProtocolAndReviewMatchesRequest() throws {
        var settings = server
        XCTAssertFalse(settings.incomingStartTls)
        XCTAssertEqual(settings.incomingPort, 993)
        settings.selectIncomingStartTls(true)
        XCTAssertNil(settings.setupIssue)
        XCTAssertEqual(settings.incomingDestination, .init(title: "IMAP · STARTTLS", address: "IMAP.example.test:143", user: "ida"))
        let imap = settings.selectIncomingProtocol(.pop3, restoring: nil)
        XCTAssertEqual(settings.incomingPort, 995)
        XCTAssertFalse(settings.incomingStartTls)
        XCTAssertEqual(settings.username, settings.email)
        XCTAssertEqual(settings.incomingHost, "")
        settings.selectIncomingStartTls(true)
        settings.incomingHost = "pop.example.test"
        settings.username = "receive"
        XCTAssertNil(settings.setupIssue)
        let encoded = try JSONEncoder().encode(settings)
        let fields = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        XCTAssertEqual(fields["incomingStartTls"] as? Bool, true)
        XCTAssertEqual(fields["startTls"] as? Bool, false)
        let saved = try JSONDecoder().decode(MailServerSettings.self, from: encoded)
        XCTAssertEqual(saved, settings)
        XCTAssertEqual(saved.incomingDestination, .init(title: "POP3 · STARTTLS (STLS)", address: "pop.example.test:110", user: "receive"))
        XCTAssertEqual(saved.smtpDestination, .init(title: "SMTP · TLS", address: "smtp.example.test:465", user: "ida"))

        settings.selectIncomingStartTls(false)
        XCTAssertEqual(settings.incomingPort, 995)
        let pop = settings.selectIncomingProtocol(.imap, restoring: imap)
        XCTAssertTrue(settings.incomingStartTls)
        XCTAssertEqual(settings.incomingPort, 143)
        settings.selectIncomingStartTls(false)
        XCTAssertEqual(settings, server)
        settings.incomingPort = 4143
        settings.selectIncomingStartTls(true)
        XCTAssertEqual(settings.incomingPort, 4143)
        let custom = settings.selectIncomingProtocol(.pop3, restoring: pop)
        XCTAssertFalse(settings.incomingStartTls)
        XCTAssertEqual(settings.incomingPort, 995)
        settings.selectIncomingStartTls(true)
        XCTAssertEqual(settings, saved)
        _ = settings.selectIncomingProtocol(.imap, restoring: custom)
        settings.selectIncomingStartTls(false)
        XCTAssertEqual(settings.incomingPort, 4143)
        XCTAssertEqual(settings.smtpDestination, server.smtpDestination)
    }

    func testIncomingStartTLSCannotUseImplicitTLSPorts() {
        var settings = server
        for provider in [MailProvider.imap, .pop3] {
            settings.provider = provider
            for port in [993, 995] {
                settings.incomingStartTls = true
                settings.incomingPort = port
                XCTAssertEqual(settings.setupIssue, "Use TLS for \(provider.title) port \(port).")
                settings.selectIncomingStartTls(false)
                XCTAssertEqual(settings.incomingPort, port)
                XCTAssertNil(settings.setupIssue)
            }
        }
    }

    func testChangingOnlyIncomingEncryptionBlocksSavedPasswordUse() async throws {
        let access = try launch()
        var settings = server
        settings.incomingPort = 4143
        settings.selectIncomingStartTls(true)
        let account = try await connect(access, settings)
        XCTAssertEqual(desk.servers[account.id]?.incomingStartTls, true)
        desk.servers[account.id]?.incomingStartTls = false
        let result = await code { try await access.sync(account, engine: desk) }
        XCTAssertEqual(result, "unauthorized")
        XCTAssertEqual(desk.requests("syncStandard"), [])
    }

    private func partial(_ account: MailAccount, revision: String = "001:a", id: String = "m2",
                         folder: String = "inbox", labels: [String] = ["spoke:body-unavailable"]) -> MailMessage {
        MailMessage(id: id, accountId: account.id, threadId: "t1", internetId: "", inReplyTo: "", references: [],
                    from: "sender@example.test", senderName: "", subject: "", body: "Retained text", revision: revision,
                    to: [], cc: [], at: 1, attachments: [], labels: labels, unread: false, starred: false, folder: folder)
    }

    func testManualDownloadsWaitForOnePageInTheirOwnAccount() {
        let queues = MailNetworkQueues()
        let work = queues.queue(for: MailRequest(op: "loadMessage", accountId: "work"))
        for op in ["sync", "syncStandard", "remoteSearch", "backgroundSync", "checkReplies", "loadMessage"] {
            XCTAssertTrue(work === queues.queue(for: MailRequest(op: op, accountId: "work")))
            XCTAssertFalse(work === queues.queue(for: MailRequest(op: op, accountId: "personal")))
        }
        XCTAssertFalse(work === queues.queue(for: nil))
        XCTAssertFalse(work === queues.queue(for: MailRequest(op: "connect", accountId: "work")))
    }

    func testLoadMessageRequiresAnIncompleteDeliveredMessageFromItsOwnMailbox() throws {
        let account = try XCTUnwrap(Desk.people["ana"])
        XCTAssertNil(MessageLoad(partial(sample), account: sample))
        XCTAssertNil(MessageLoad(partial(sample), account: account))
        XCTAssertNil(MessageLoad(partial(account, folder: "drafts"), account: account))
        XCTAssertNil(MessageLoad(partial(account, labels: []), account: account))
        XCTAssertNil(MessageLoad(partial(account, revision: ""), account: account))
        XCTAssertNil(MessageLoad(partial(account, id: "  "), account: account))
        XCTAssertNotEqual(MessageLoad(partial(account), account: account),
                          MessageLoad(partial(account, revision: "001:b"), account: account))
    }

    func testLoadMessageUsesOnlyTheSelectedMessageAndDoesNotRetry() async throws {
        let access = try launch()
        let account = try await signIn(access, "ana")
        _ = try await signIn(access, "ben")
        let target = try XCTUnwrap(MessageLoad(partial(account), account: account))
        let stale = await code { try await access.loadMessage(target, engine: desk, isCurrent: { false }) }
        XCTAssertEqual(stale, "cancelled")
        XCTAssertTrue(desk.requests("loadMessage").isEmpty)
        let result = try await access.loadMessage(target, engine: desk)
        XCTAssertEqual(result.changed, 1)
        XCTAssertEqual(desk.requests("loadMessage"), [["op": "loadMessage", "accountId": account.id, "threadId": "t1",
                                                       "messageId": "m2", "messageRevision": "001:a", "token": "ana.1"]])
        desk.rejected = ["ana.1"]
        let denied = await code { try await access.loadMessage(target, engine: desk) }
        XCTAssertEqual(denied, "unauthorized")
        XCTAssertEqual(desk.requests("loadMessage").count, 2)
        XCTAssertTrue(desk.calls("renew").isEmpty)
        XCTAssertTrue(desk.calls("sync").isEmpty)
        XCTAssertTrue(desk.calls("checkReplies").isEmpty)
    }

    func testLoadMessagePreservesEmptyServerRevisionsAndChecksTheSavedServer() async throws {
        let access = try launch()
        var pop = server
        (pop.provider, pop.incomingPort) = (.pop3, 995)
        for settings in [server, pop] {
            let account = try await connect(access, settings)
            let target = try XCTUnwrap(MessageLoad(partial(account, revision: ""), account: account))
            _ = try await access.loadMessage(target, engine: desk)
            XCTAssertEqual(desk.requests("loadMessage").last,
                           ["op": "loadMessage", "accountId": account.id, "threadId": "t1",
                            "messageId": "m2", "messageRevision": "", "appPassword": "app-password"])
            desk.servers[account.id]?.incomingHost = "other.example.test"
            let denied = await code { try await access.loadMessage(target, engine: desk) }
            XCTAssertEqual(denied, "unauthorized")
        }
        XCTAssertEqual(desk.requests("loadMessage").count, 2)
        XCTAssertTrue(desk.calls("syncStandard").isEmpty)
    }

    func testAServerPasswordIsSentOnlyWithItsOwnRequests() async throws {
        let access = try launch()
        var pop = server
        (pop.provider, pop.incomingPort, pop.smtpPort, pop.startTls) = (.pop3, 995, 587, true)
        for settings in [server, pop] {
            let account = try await connect(access, settings)
            let sent = try JSONSerialization.jsonObject(with: JSONEncoder().encode(settings))
            XCTAssertEqual(desk.requests("prepareStandard").last, ["op": "prepareStandard", "settings": sent, "appPassword": "app-password"])
            for isBackground in [false, true] {
                let page = try await access.sync(account, background: isBackground, engine: desk)
                XCTAssertEqual(page.changed, 1)
                XCTAssertEqual(desk.requests("syncStandard").last,
                               ["op": "syncStandard", "accountId": account.id, "appPassword": "app-password", "background": isBackground])
            }
            _ = try await access.checkReplies(account, engine: desk)
            XCTAssertEqual(desk.requests("checkReplies").last,
                           ["op": "checkReplies", "accountId": account.id, "appPassword": "app-password"])
            let token = await code { try await access.access(account, engine: desk) }
            XCTAssertEqual(token, "unavailable")
            let browser = await code { try await access.connect(settings.provider, engine: desk) }
            XCTAssertEqual(browser, "unavailable")
        }
        var google = server
        google.provider = .gmail
        for (settings, password) in [(google, "app-password"), (server, "")] {
            let result = await code { try await connect(access, settings, password: password) }
            XCTAssertEqual(result, "invalid")
        }
        XCTAssertEqual(desk.requests("prepareStandard").count, 2)
        for op in ["signIn", "renew", "connect", "googleStart", "googleRefresh", "sync", "backgroundSync"] { XCTAssertEqual(desk.calls(op), [], op) }
    }

    func testSeparatePasswordsReachOnlyTheOperationsThatCanSend() async throws {
        var pop = server
        (pop.provider, pop.incomingPort, pop.smtpUsername) = (.pop3, 995, "sender")
        let incoming = "  in:päss  ", outgoing = "out/密碼"
        let pair = ["incoming": incoming, "outgoing": outgoing]
        desk.password = incoming
        desk.outgoingPassword = outgoing
        for settings in [server, pop] {
            let access = try launch()
            let account = try await access.connect(settings, password: incoming, outgoingPassword: outgoing, engine: desk)
            let sent = try JSONSerialization.jsonObject(with: JSONEncoder().encode(settings))
            XCTAssertEqual(desk.requests("prepareStandard").last, ["op": "prepareStandard", "settings": sent, "appPassword": pair])
            XCTAssertTrue(try XCTUnwrap(secret(account)).hasPrefix("\n"))

            let restored = try launch()
            for background in [false, true] {
                _ = try await restored.sync(account, background: background, engine: desk)
                XCTAssertEqual(desk.requests("syncStandard").last,
                               ["op": "syncStandard", "accountId": account.id, "appPassword": pair, "background": background])
            }
            _ = try await restored.checkReplies(account, engine: desk)
            XCTAssertEqual(desk.requests("checkReplies").last,
                           ["op": "checkReplies", "accountId": account.id, "appPassword": incoming])
            let target = try XCTUnwrap(MessageLoad(partial(account, revision: ""), account: account))
            _ = try await restored.loadMessage(target, engine: desk)
            XCTAssertEqual(desk.requests("loadMessage").last,
                           ["op": "loadMessage", "accountId": account.id, "threadId": "t1",
                            "messageId": "m2", "messageRevision": "", "appPassword": incoming])

            desk.servers[account.id]?.smtpUsername = "other"
            let refused = await code { try await restored.sync(account, engine: desk) }
            XCTAssertEqual(refused, "unauthorized")
            try await restored.remove(account, discard: true, engine: desk)
            XCTAssertTrue(keychain.names("account.").isEmpty)
        }
        XCTAssertEqual(desk.calls("syncStandard").count, 4)
    }

    func testReconnectReadsOnlyTheStoredPasswordModeForTheReviewedServers() async throws {
        let access = try launch()
        let shared = try await connect(access, password: desk.password)
        var pop = server
        pop.provider = .pop3
        pop.incomingHost = "pop.example.test"
        pop.incomingPort = 995
        // Equal values still belong to a pair when saved as separate passwords.
        desk.outgoingPassword = desk.password
        let pair = try await access.connect(pop, password: desk.password, outgoingPassword: desk.password, engine: desk)
        let reopened = try launch()
        let writes = keychain.writes
        let saved = try XCTUnwrap(desk.servers[shared.id])
        let sharedMode = try await reopened.usesSeparateSMTPPassword(for: shared, settings: saved)
        let pairMode = try await reopened.usesSeparateSMTPPassword(for: pair, settings: pop)
        XCTAssertFalse(sharedMode)
        XCTAssertTrue(pairMode)
        var changed = pop
        changed.smtpHost = "different.example.test"
        let mismatch = await code { try await reopened.usesSeparateSMTPPassword(for: pair, settings: changed) }
        XCTAssertEqual(mismatch, "wrongAccount")
        XCTAssertEqual(keychain.writes, writes)
        XCTAssertEqual(desk.calls("prepareStandard").count, 2)
        XCTAssertTrue(desk.calls("syncStandard").isEmpty)
    }

    func testUnreadableSignInDoesNotSelectSharedMode() async throws {
        let access = try launch()
        let account = try await connect(access)
        let saved = try XCTUnwrap(desk.servers[account.id])
        var entry = try XCTUnwrap(record(account))
        keychain.refuse { action, _ in action == .copy ? errSecInteractionNotAllowed : nil }
        let locked = await code { try await access.usesSeparateSMTPPassword(for: account, settings: saved) }
        XCTAssertEqual(locked, "storage")
        keychain.allow()
        for bytes in [Data(), Data([0xff]), Data("broken\nshared".utf8)] {
            entry["credential"] = bytes.base64EncodedString()
            try vault().store(accountId: account.id, value: JSONSerialization.data(withJSONObject: entry))
            let separate = try await access.usesSeparateSMTPPassword(for: account, settings: saved)
            XCTAssertTrue(separate)
        }
        try vault().store(accountId: account.id, value: Data([0xff]))
        let corrupt = await code { try await access.usesSeparateSMTPPassword(for: account, settings: saved) }
        XCTAssertEqual(corrupt, "storage")
        try vault().remove(accountId: account.id)
        let missing = try await access.usesSeparateSMTPPassword(for: account, settings: saved)
        XCTAssertTrue(missing)
        XCTAssertEqual(desk.calls("prepareStandard").count, 1)
        desk.outgoingPassword = "replacement"
        _ = try await access.connect(saved, password: desk.password, outgoingPassword: "replacement",
                                     engine: desk, existing: account)
        let restored = try await launch().usesSeparateSMTPPassword(for: account, settings: saved)
        XCTAssertTrue(restored)
    }

    func testPasswordReplacementIsAtomicAcrossRelaunchAndReturnToSharedMode() async throws {
        let access = try launch()
        desk.outgoingPassword = "first"
        let account = try await access.connect(server, password: desk.password, outgoingPassword: "first", engine: desk)
        let original = try XCTUnwrap(vault().load(accountId: account.id))
        XCTAssertEqual(keychain.names("account.").count, 1)
        desk.outgoingPassword = "second"
        keychain.refuse { action, _ in action == .update ? errSecNotAvailable : nil }
        let failed = await code {
            try await access.connect(server, password: desk.password, outgoingPassword: "second", engine: desk, existing: account)
        }
        keychain.allow()
        XCTAssertEqual(failed, "storage")
        XCTAssertEqual(try vault().load(accountId: account.id), original)
        desk.outgoingPassword = "first"
        _ = try await launch().sync(account, engine: desk)

        desk.outgoingPassword = desk.password
        _ = try await access.connect(server, password: desk.password, outgoingPassword: desk.password, engine: desk, existing: account)
        _ = try await launch().sync(account, engine: desk)
        desk.outgoingPassword = nil
        desk.password = #"{"incoming":"looks","outgoing":"structured"}"#
        _ = try await connect(access, password: desk.password, existing: account)
        XCTAssertEqual(try secret(account), desk.password)
        _ = try await launch().sync(account, engine: desk)
        XCTAssertEqual(keychain.names("account.").count, 1)
    }

    func testInvalidPasswordsNeverReachTheEngine() async throws {
        let access = try launch()
        for invalid in ["", "  ", "\nreserved", "a\u{0}b", "bad\r", String(repeating: "é", count: 513)] {
            let incoming = await code { try await access.connect(server, password: invalid, outgoingPassword: "out", engine: desk) }
            let outgoing = await code { try await access.connect(server, password: desk.password, outgoingPassword: invalid, engine: desk) }
            XCTAssertEqual([incoming, outgoing], ["invalid", "invalid"])
        }
        XCTAssertTrue(desk.calls("prepareStandard").isEmpty)
        XCTAssertTrue(keychain.names("account.").isEmpty)
    }

    func testDamagedPairsNeverFallBackToSharedOrIncomingOnly() async throws {
        let access = try launch()
        desk.outgoingPassword = "out"
        let account = try await access.connect(server, password: desk.password, outgoingPassword: "out", engine: desk)
        let saved = try XCTUnwrap(record(account))
        let pair = try XCTUnwrap(secret(account))
        let tag = "\nSpoke-Mail-Password-1\n"
        let broken = ["", "\n", "\nunknown\nin\nout\n", tag, tag + "\nout\n", tag + "in\n\n",
                      String(pair.dropLast()), pair + "extra\n", tag + pair + "out\n", tag + "in\n" + pair]
        let invalidUTF8 = [Data([0xff]), Data((tag + "in\n").utf8) + Data([0xff, 10])]
        var damaged = (broken.map { Data($0.utf8) } + invalidUTF8).map { bytes in
            var entry = saved
            entry["credential"] = bytes.base64EncodedString()
            return (entry, true)
        }
        var conflicting = saved
        conflicting["provider"] = "pop3"
        damaged.append((conflicting, false))
        let settings = try XCTUnwrap(desk.servers[account.id])
        for (entry, expectsPair) in damaged {
            try vault().store(accountId: account.id, value: JSONSerialization.data(withJSONObject: entry))
            if expectsPair {
                let separate = try await access.usesSeparateSMTPPassword(for: account, settings: settings)
                XCTAssertTrue(separate)
            } else {
                let failure = await code { try await access.usesSeparateSMTPPassword(for: account, settings: settings) }
                XCTAssertTrue(["wrongAccount", "storage"].contains(failure))
            }
            let sync = await code { try await access.sync(account, engine: desk) }
            let replies = await code { try await access.checkReplies(account, engine: desk) }
            XCTAssertEqual([sync, replies], ["unauthorized", "unauthorized"])
        }
        XCTAssertTrue(desk.calls("syncStandard").isEmpty)
        XCTAssertTrue(desk.calls("checkReplies").isEmpty)
        _ = try await access.connect(server, password: desk.password, outgoingPassword: "out", engine: desk, existing: account)
        _ = try await launch().sync(account, engine: desk)
        desk.mailboxes = []
        try await launch().reconcile(engine: desk)
        XCTAssertTrue(keychain.names("account.").isEmpty)
    }

    func testAPasswordStaysWithTheServersItWasEnteredFor() async throws {
        let access = try launch()
        let ida = try await connect(access)
        let gus = try await signIn(access, "gus")
        let google = try XCTUnwrap(vault().load(accountId: gus.id))
        let saved = try XCTUnwrap(vault().load(accountId: ida.id))
        desk.servers[ida.id]?.smtpHost = "smtp.example.net"
        let moved = await code { try await access.sync(ida, engine: desk) }
        XCTAssertEqual(moved, "unauthorized")

        desk.servers[ida.id]?.smtpHost = server.smtpHost
        try vault().store(accountId: ida.id, value: google)
        let borrowed = await code { try await access.sync(ida, engine: desk) }
        XCTAssertEqual(borrowed, "unauthorized")
        XCTAssertEqual(desk.requests("syncStandard"), [])

        try vault().store(accountId: ida.id, value: saved)
        _ = try await access.sync(ida, engine: desk)
        XCTAssertEqual(desk.requests("syncStandard").count, 1)
    }

    func testRefreshIsBusyUntilServerReconnectSavesTheNewPassword() async throws {
        let access = try launch()
        let account = try await connect(access)
        desk.password = "new-password"
        var refresh: String?
        desk.registered = {
            // The server accepted the replacement, but the password hasn't been saved yet.
            refresh = await self.code { try await access.sync(account, engine: self.desk) }
        }
        defer { desk.registered = {} }

        _ = try await connect(access, password: desk.password, existing: account)
        XCTAssertEqual(refresh, "syncBusy")
        XCTAssertEqual(desk.requests("syncStandard"), [])

        _ = try await access.sync(account, engine: desk)
        XCTAssertEqual(desk.requests("syncStandard").last?["appPassword"] as? String, "new-password")
    }

    func testCancelledReconnectWaitsForTheCurrentSyncAndKeepsItsPassword() async throws {
        let access = try launch()
        let account = try await connect(access)
        let reads = desk.calls("accounts").count
        var reconnect: Task<MailAccount, Error>?
        desk.syncingStandard = {
            self.desk.password = "replacement"
            await withCheckedContinuation { (started: CheckedContinuation<Void, Never>) in
                reconnect = Task {
                    started.resume()
                    // Match by mailbox email alone, without an existing account ID.
                    return try await self.connect(access, password: "replacement")
                }
            }
            // The outer connect has queued its sign-in task on the main actor.
            await withCheckedContinuation { ready in DispatchQueue.main.async { ready.resume() } }
            let refresh = await self.code { try await access.checkReplies(account, engine: self.desk) }
            XCTAssertEqual(refresh, "syncBusy")
            XCTAssertEqual(self.desk.calls("accounts").count, reads)
            access.cancelSignIn()
        }
        defer { desk.syncingStandard = {} }

        _ = try await access.sync(account, engine: desk)
        let attempt = try XCTUnwrap(reconnect)
        let result = await code { try await attempt.value }
        XCTAssertEqual(result, "cancelled")
        XCTAssertEqual(desk.calls("accounts").count, reads)
        XCTAssertEqual(desk.calls("prepareStandard").count, 1)
        XCTAssertEqual(try secret(account), "app-password")
    }

    func testCancellingTheFirstServerFormStopsTheRequestAndAllowsRetry() async throws {
        let access = try launch()
        desk.held = ["prepareStandard"]
        let attempt = Task { try await connect(access) }
        await wait { desk.calls("prepareStandard").count == 1 }
        attempt.cancel()
        let result = await code { try await attempt.value }
        XCTAssertEqual(result, "cancelled")
        XCTAssertTrue(desk.mailboxes.isEmpty)
        XCTAssertEqual(keychain.names("account."), [])

        desk.held = []
        let account = try await connect(access)
        XCTAssertEqual(desk.mailboxes, [account])
        XCTAssertEqual(try secret(account), "app-password")
    }

    func testAFailedServerSignInKeepsTheSavedPassword() async throws {
        let access = try launch()
        let ida = try await connect(access)
        let typo = await code { try await connect(access, password: "typo", existing: ida) }
        XCTAssertEqual(typo, "unauthorized")
        var other = server
        other.incomingHost = "imap.example.net"
        let elsewhere = await code { try await connect(access, other, existing: ida) }
        XCTAssertEqual(elsewhere, "wrongAccount")
        XCTAssertEqual(desk.mailboxes, [ida])
        XCTAssertEqual(desk.calls("remove"), [])
        desk.held = ["prepareStandard"]
        let attempt = Task { try await connect(access, existing: ida) }
        await wait { desk.calls("prepareStandard").count == 4 }
        access.cancelSignIn()
        let cancelled = await code { try await attempt.value }
        XCTAssertEqual(cancelled, "cancelled")
        desk.held = []
        other = server
        other.smtpHost = "smtp.example.net"
        let changedSMTP = await code { try await connect(access, other, existing: ida) }
        XCTAssertEqual(changedSMTP, "wrongAccount")
        XCTAssertEqual(desk.servers[ida.id]?.smtpHost, server.smtpHost)
        _ = try await access.sync(ida, engine: desk)

        desk.password = "new-password"
        keychain.refuse { action, _ in action == .update ? errSecNotAvailable : nil }
        let unsaved = await code { try await connect(access, password: "new-password", existing: ida) }
        XCTAssertEqual(unsaved, "storage")
        XCTAssertTrue(desk.calls("resumeStandard").isEmpty)
        XCTAssertEqual(try secret(ida), "app-password")
        keychain.allow()
        let refused = await code { try await access.sync(ida, engine: desk) }
        XCTAssertEqual(refused, "unauthorized")
        _ = try await connect(access, password: "new-password", existing: ida)
        XCTAssertEqual(desk.calls("resumeStandard"), [ida.id])
        XCTAssertEqual(try secret(ida), "new-password")
        _ = try await access.sync(ida, engine: desk)
    }

    func testAddingTheSameMailboxResumesAfterSavingEvenWhenCancelledDuringSave() async throws {
        let access = try launch()
        let account = try await connect(access)
        XCTAssertTrue(desk.calls("resumeStandard").isEmpty)
        desk.password = "new-password"
        keychain.refuse { action, name in
            if action == .update, name.hasPrefix("account.") { DispatchQueue.main.sync { access.cancelSignIn() } }
            return nil
        }
        let added = try await connect(access, password: desk.password)
        XCTAssertEqual(added, account)
        XCTAssertEqual(try secret(account), "new-password")
        XCTAssertEqual(desk.requests("resumeStandard"), [["op": "resumeStandard", "accountId": account.id, "receipt": "confirmed"]])
        XCTAssertEqual(desk.mailboxes, [account])
    }

    func testRejectedConfirmationLeavesTheSavedAccountForAnotherSignIn() async throws {
        let access = try launch()
        let account = try await connect(access)
        desk.password = "new-password"
        desk.refusals["resumeStandard"] = MailFailure(code: "conflict")
        let issue = await code { try await connect(access, password: self.desk.password, existing: account) }
        XCTAssertEqual(issue, "conflict")
        XCTAssertEqual(try secret(account), "new-password")
        XCTAssertEqual(desk.mailboxes, [account])
        XCTAssertTrue(desk.calls("remove").isEmpty)
        desk.refusals["resumeStandard"] = nil
        _ = try await connect(access, password: desk.password, existing: account)
        XCTAssertEqual(desk.calls("resumeStandard"), [account.id, account.id])
    }

    func testALockedVaultSendsNoServerPassword() async throws {
        let access = try launch()
        let ida = try await connect(access)
        keychain.refuse { action, _ in action == .copy ? errSecInteractionNotAllowed : nil }
        let sync = await code { try await access.sync(ida, engine: desk) }
        let reconnect = await code { try await connect(access, existing: ida) }
        XCTAssertEqual([sync, reconnect], ["storage", "storage"])
        XCTAssertEqual(desk.requests("syncStandard"), [])
        XCTAssertEqual(desk.requests("prepareStandard").count, 1)
    }

    func testRemovingAServerAccountDeletesItsPassword() async throws {
        let access = try launch()
        let ida = try await connect(access)
        try await access.remove(ida, discard: true, engine: desk)
        XCTAssertEqual(keychain.names("account."), [])
        let removed = await code { try await access.sync(ida, engine: desk) }
        XCTAssertEqual(removed, "unauthorized")

        _ = try await connect(access)
        desk.mailboxes = []
        try await launch().reconcile(engine: desk)
        XCTAssertEqual(keychain.names("account."), [])
    }

    func testRequestsNeverPrintTheirSecrets() throws {
        let password = try XCTUnwrap(MailPassword(incoming: "secret-in", outgoing: "secret-out"))
        let request = MailRequest(op: "syncStandard", token: "secret", appPassword: password)
        var dumped = ""
        dump(request, to: &dumped)
        for text in ["\(request)", String(reflecting: request), dumped] {
            XCTAssertTrue(text.contains("syncStandard"))
            XCTAssertFalse(text.contains("secret"), text)
        }
        for value in [password, password.incomingOnly] {
            var details = ""
            dump(value, to: &details)
            XCTAssertTrue(Mirror(reflecting: value).children.isEmpty)
            for text in ["\(value)", String(reflecting: value), details] {
                XCTAssertFalse(text.contains("secret"))
            }
        }
    }

    // MARK: Renewing

    func testMailRefreshesWhileTheBrowserIsOpen() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        desk.held = ["googleFinish"]
        let attempt = Task { try await signIn(access, "gus") }
        await wait { !desk.calls("googleFinish").isEmpty }
        expireTokens()
        let token = try await access.access(ana, engine: desk)
        XCTAssertEqual(token, "ana.2")
        let removal = await code { try await access.remove(ana, discard: true, engine: desk) }
        XCTAssertEqual(removal, "conflict")
        XCTAssertEqual(desk.calls("remove"), [])
        desk.held = []
        _ = try await attempt.value
    }

    func testMicrosoftRetainsOnlyTheVerifiedCachePerMailboxAcrossLaunches() async throws {
        desk.perAccountCache = true
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let ben = try await signIn(access, "ben")
        expireTokens()
        let second = try launch()
        _ = try await second.access(ben, engine: desk)
        XCTAssertEqual(try secret(ana), "ana.cache.1")
        XCTAssertEqual(try secret(ben), "ben.cache.3")
        desk.rejected = ["ana.4"]
        let rejected = await code { try await second.access(ana, engine: desk) }
        XCTAssertEqual(rejected, "unauthorized")
        XCTAssertEqual(try secret(ana), "ana.cache.1")
        _ = try await second.access(ana, engine: desk)
        XCTAssertEqual(try secret(ana), "ana.cache.5")
        expireTokens()
        let third = try launch()
        _ = try await third.access(ben, engine: desk)
        XCTAssertEqual(desk.renewals, ["ben.cache.2", "ana.cache.1", "ana.cache.1", "ben.cache.3"].map { Data($0.utf8) })
    }

    func testCallersShareOneRenewal() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        expireTokens()
        async let first = access.access(ana, engine: desk)
        async let second = access.access(ana, engine: desk)
        let tokens = try await [first, second]
        XCTAssertEqual(tokens, ["ana.2", "ana.2"])
        XCTAssertEqual(desk.calls("renew"), ["ana"])
    }

    func testARenewalStopsOnlyWhenNobodyWaitsForIt() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        expireTokens()
        desk.held = ["renew"]
        let callers = (0..<3).map { _ in Task { try await access.access(ana, engine: desk) } }
        await wait { !desk.calls("renew").isEmpty }
        callers[0].cancel()
        callers[1].cancel()
        await settle()
        desk.held = []
        let token = try await callers[2].value
        XCTAssertEqual(token, "ana.2")
        XCTAssertEqual(desk.calls("renew").count, 1)

        expireTokens()
        desk.held = ["renew"]
        let only = Task { try await access.access(ana, engine: desk) }
        await wait { desk.calls("renew").count == 2 }
        only.cancel()
        await settle()
        let next = Task { try await access.access(ana, engine: desk) }
        await settle()
        desk.held = []
        let result = await code { try await only.value }
        XCTAssertEqual(result, "cancelled")
        let fresh = try await next.value
        XCTAssertEqual(fresh, "ana.3", "A new caller does not inherit the cancellation")
    }

    func testRemovalWaitsForARenewalAndNothingComesBack() async throws {
        let access = try launch()
        let gus = try await signIn(access, "gus")
        expireTokens()
        desk.held = ["googleRefresh"]
        let renewal = Task { try await access.access(gus, engine: desk) }
        await wait { !desk.calls("googleRefresh").isEmpty }
        let removal = Task { try await access.remove(gus, discard: true, engine: desk) }
        await settle()
        XCTAssertEqual(desk.calls("remove"), [])
        let connecting = await code { try await signIn(access, "gus") }
        XCTAssertEqual(connecting, "conflict")
        try await access.reconcile(engine: desk)
        XCTAssertEqual(desk.calls("discard"), [])
        desk.held = []
        _ = try await renewal.value
        try await removal.value
        XCTAssertNil(try record(gus))
        let result = await code { try await access.access(gus, engine: desk) }
        XCTAssertEqual(result, "unauthorized")
    }

    func testOnlyARefusedGoogleTokenForcesRenewal() async throws {
        let access = try launch()
        let account = try await signIn(access, "gus")
        access.invalidate(account.id)
        let refreshed = try await access.access(account, engine: desk)
        XCTAssertEqual(refreshed, "gus.2")
        _ = try await access.access(account, engine: desk)
        expireTokens()
        _ = try await access.access(account, engine: desk)
        XCTAssertEqual(desk.googleRefreshes, [true, false])
        XCTAssertEqual(try secret(account), "gus.refresh.3")
    }

    func testARefusedTokenIsRefreshedOnce() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        access.invalidate(ana.id)
        let forced = try await access.access(ana, engine: desk)
        XCTAssertEqual(forced, "ana.2")
        expireTokens()
        _ = try await access.access(ana, engine: desk)
        XCTAssertEqual(desk.calls("renew"), ["ana forced", "ana"])

        desk.rejected = ["ana.3"]
        let next = try launch()
        let refused = await code { try await next.access(ana, engine: desk) }
        XCTAssertEqual(refused, "unauthorized", "The provider refused what the SDK still had")
        let token = try await next.access(ana, engine: desk)
        XCTAssertEqual(token, "ana.4")
    }

    func testRequestedInboxKeepsTheGraphPageOnItsOriginalTransport() async throws {
        let access = try launch()
        let outlook = try await signIn(access, "ana")
        let gmail = try await signIn(access, "gus")
        let imap = try await connect(access)
        _ = try await access.sync(outlook, inboxFirst: true, engine: desk)
        _ = try await access.sync(outlook, engine: desk)
        _ = try await access.sync(outlook, background: true, inboxFirst: true, engine: desk)
        _ = try await access.sync(gmail, inboxFirst: true, engine: desk)
        _ = try await access.sync(imap, inboxFirst: true, engine: desk)
        XCTAssertEqual(desk.requests("sync"), [
            ["op": "sync", "accountId": outlook.id, "token": "ana.1", "inboxFirst": true],
            ["op": "sync", "accountId": outlook.id, "token": "ana.1"],
            ["op": "sync", "accountId": gmail.id, "token": "gus.2"]
        ])
        XCTAssertEqual(desk.requests("backgroundSync"), [
            ["op": "backgroundSync", "accountId": outlook.id, "token": "ana.1", "inboxFirst": true]
        ])
        XCTAssertEqual(desk.requests("syncStandard"), [
            ["op": "syncStandard", "accountId": imap.id, "appPassword": "app-password", "background": false]
        ])
    }

    func testSyncSendsTheRightRequestAndRefreshesARefusedToken() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        _ = try await access.sync(ana, engine: desk)
        _ = try await access.sync(ana, background: true, engine: desk)
        _ = try await access.checkReplies(ana, engine: desk)
        XCTAssertEqual(desk.requests("checkReplies"), [["op": "checkReplies", "accountId": ana.id, "token": "ana.1"]])
        XCTAssertEqual(desk.requests("sync"), [["op": "sync", "accountId": ana.id, "token": "ana.1"]])
        XCTAssertEqual(desk.requests("backgroundSync"), [["op": "backgroundSync", "accountId": ana.id, "token": "ana.1"]])

        desk.refusals["sync"] = MailFailure(code: "offline")
        let offline = await code { try await access.sync(ana, engine: desk) }
        XCTAssertEqual(offline, "offline")
        desk.refusals = [:]
        desk.rejected = ["ana.1"]
        let refused = await code { try await access.sync(ana, engine: desk) }
        XCTAssertEqual(refused, "unauthorized")
        XCTAssertEqual(desk.calls("renew"), [])
        _ = try await access.sync(ana, engine: desk)
        XCTAssertEqual(desk.calls("renew"), ["ana forced"])
        XCTAssertEqual(desk.calls("sync"), ["ana.1", "ana.1", "ana.1", "ana.2"])
    }

    func testATokenTheSDKCannotReplaceIsCheckedAgain() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        desk.canForce = false
        access.invalidate(ana.id)
        let token = try await access.access(ana, engine: desk)
        XCTAssertEqual(token, "ana.1", "Only an older token was refused")
        XCTAssertEqual(desk.calls("connect"), ["ana.1", "ana.1"])

        desk.rejected = ["ana.1"]
        access.invalidate(ana.id)
        for _ in 0..<2 {
            let refused = await code { try await access.access(ana, engine: desk) }
            XCTAssertEqual(refused, "unauthorized")
        }
    }

    func testRenewalFailuresKeepTheirMeaning() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let gus = try await signIn(access, "gus")
        expireTokens()
        let failures: [(NativeIdentityError, String)] = [
            (.interactionRequired, "unauthorized"), (.missingConsent, "denied"), (.wrongAccount, "wrongAccount"), (.offline, "offline"),
            (.rateLimited, "rateLimited"), (.locked, "storage"), (.unavailable, "unavailable"), (.configuration, "registration"),
            (.authenticationFailed, "internal"), (.signInTimeout, "signInTimeout"), (.signInWindow, "signInWindow"),
            (.signInBrowser, "signInBrowser"),
        ]
        for (error, expected) in failures {
            desk.refusals = ["renew": error]
            let result = await code { try await access.access(ana, engine: desk) }
            XCTAssertEqual(result, expected)
        }
        for reason in ["offline", "rateLimited", "unauthorized"] {
            desk.refusals = ["googleRefresh": MailFailure(code: reason)]
            let result = await code { try await access.access(gus, engine: desk) }
            XCTAssertEqual(result, reason)
        }

        desk.refusals = [:]
        for status in [errSecInteractionNotAllowed, errSecNotAvailable] {
            keychain.refuse { action, _ in action == .copy ? status : nil }
            let result = await code { try await access.access(ana, engine: desk) }
            XCTAssertEqual(result, "storage", "A locked device does not need a new sign-in")
        }
        keychain.allow()
        let token = try await access.access(ana, engine: desk)
        XCTAssertEqual(token, "ana.3")
    }

    func testProviderErrorsAreSortedByWhatHelps() {
        func error(_ domain: String, _ code: Int, _ cause: Error? = nil) -> NSError {
            NSError(domain: domain, code: code, userInfo: cause.map { [NSUnderlyingErrorKey: $0] } ?? [:])
        }
        let http = "org.openid.appauth.remote-http", grant = "org.openid.appauth.oauth_token"
        let cases: [(Error, NativeIdentityError)] = [
            (CancellationError(), .cancelled),
            (NativeIdentityError.missingConsent, .missingConsent),
            (URLError(.cancelled), .cancelled),
            (URLError(.notConnectedToInternet), .offline),
            (URLError(.timedOut), .offline),
            (error(NSOSStatusErrorDomain, Int(errSecInteractionNotAllowed)), .locked),
            (error(NSOSStatusErrorDomain, Int(errSecDecode)), .authenticationFailed),
            (error(grant, -10), .interactionRequired),
            (error(grant, -2), .authenticationFailed),
            (error("org.openid.appauth.general", -5, URLError(.networkConnectionLost)), .offline),
            (error("org.openid.appauth.general", -6, error(http, 503)), .offline),
            (error(http, 408), .offline),
            (error(http, 429), .rateLimited),
            (error(http, 400), .authenticationFailed),
            (error("unknown", 1, error("unknown", 2)), .authenticationFailed),
        ]
        for (input, expected) in cases { XCTAssertEqual(NativeIdentity.category(of: input), expected, "\(input)") }
    }

    func testOnlyChangedCredentialsAreSaved() async throws {
        let access = try launch()
        let ana = try await signIn(access, "ana")
        let gus = try await signIn(access, "gus")
        expireTokens()
        let writes = keychain.writes
        _ = try await access.access(ana, engine: desk)
        XCTAssertEqual(keychain.writes, writes)

        keychain.refuse { action, _ in action == .update ? errSecNotAvailable : nil }
        _ = try await access.access(gus, engine: desk)
        XCTAssertEqual(try secret(gus), "gus.refresh.2", "The failed write did not fail the renewal")
        keychain.allow()
        expireTokens()
        _ = try await access.access(gus, engine: desk)
        XCTAssertEqual(desk.calls("googleRefresh"), ["gus.refresh.2", "gus.refresh.4"])
        XCTAssertEqual(try secret(gus), "gus.refresh.5")
    }

    // MARK: Cleaning up at launch

    func testAReinstallClearsTheOldInstallationOnly() async throws {
        let old = try launch()
        for subject in ["ana", "ben", "gus"] { try await signIn(old, subject) }
        _ = try await launch(vault(mailFolder: "development")).connect(server, password: "app-password", engine: desk)
        desk.mailboxes = []
        let next = try launch(vault("second", isOnlyInstallation: true))
        try await signIn(next, "ana")
        let service = "org.spoke.test.vault.v1."
        let kept = [("org.other.app", "account.x"), (service + "other", "account.x"), (service + UUID().uuidString, "unknown")]
        for (service, account) in kept { keychain.plant(service, account) }

        desk.refusals["disconnect"] = NativeIdentityError.locked
        let blocked = await code { try await next.reconcile(engine: desk) }
        XCTAssertEqual(blocked, "storage")
        XCTAssertEqual(desk.cached, ["ana", "ben"])
        XCTAssertEqual(keychain.names("account.").count, 4, "Ben’s old record stays until the SDK account is gone")

        desk.refusals = [:]
        try await next.reconcile(engine: desk)
        XCTAssertEqual(desk.cached, ["ana"], "Ana is in use again")
        XCTAssertEqual(keychain.names("sqlcipher.root").count, 1)
        XCTAssertEqual(keychain.entries.count, 2 + kept.count)
        XCTAssertEqual(try vault("second").rootKey(createIfMissing: false), try vault("second").rootKey(createIfMissing: true))
        XCTAssertNotNil(try vault("second").load(accountId: "graph-ana"))
        XCTAssertEqual(desk.calls("discard").count, 2)
    }

    func testNothingIsClearedWithoutProof() async throws {
        let old = try launch()
        for subject in ["ana", "gus"] { try await signIn(old, subject) }
        let before = keychain.entries

        desk.mailboxes = []
        desk.refusals["accounts"] = MailFailure(code: "internal")
        let failed = await code { try await old.reconcile(engine: desk) }
        XCTAssertEqual(failed, "internal")
        XCTAssertEqual(keychain.entries, before)

        desk.refusals = [:]
        try await launch(vault("second")).reconcile(engine: desk)
        XCTAssertEqual(Array(keychain.entries.prefix(before.count)), before, "On a Mac, another copy may own them")
        XCTAssertEqual(desk.cached, ["ana"])
    }

    func testEachMailFolderCleansUpOnlyItsOwnRecords() async throws {
        let registered = try launch(), development = try launch(vault(mailFolder: "development", isOnlyInstallation: true)), other = Desk()
        let ida = try await connect(registered)
        _ = try await development.connect(server, password: "app-password", engine: other)
        XCTAssertEqual(keychain.names("account.").count, 2)
        XCTAssertEqual(keychain.names("sqlcipher.root").count, 1)

        other.mailboxes = []
        try await development.reconcile(engine: other)
        XCTAssertEqual(keychain.names("account.").count, 1)
        _ = try await registered.sync(ida, engine: desk)
        let removed = await code { try await development.sync(ida, engine: other) }
        XCTAssertEqual(removed, "unauthorized")
    }

    func testCleanupAndSignInTakeTurns() async throws {
        let access = try launch()
        desk.held = ["connect"]
        let attempt = Task { try await signIn(access, "ana") }
        await wait { !desk.calls("connect").isEmpty }
        try await access.reconcile(engine: desk)
        XCTAssertEqual(desk.cached, ["ana"])
        desk.held = []
        let ana = try await attempt.value

        desk.held = ["accounts"]
        let cleanup = Task { try await access.reconcile(engine: desk) }
        await wait { desk.calls("discard").count == 1 }
        let next = Task { try await signIn(access, "ben") }
        await settle()
        XCTAssertEqual(desk.calls("signIn").count, 1)
        desk.held = []
        try await cleanup.value
        let ben = try await next.value
        XCTAssertNotNil(try record(ana))
        XCTAssertNotNil(try record(ben))

        desk.held = ["accounts"]
        let another = Task { try await access.reconcile(engine: desk) }
        await wait { desk.calls("discard").count == 2 }
        let removal = Task { try await access.remove(ana, discard: true, engine: desk) }
        await settle()
        XCTAssertEqual(desk.calls("remove"), [])
        desk.held = []
        try await another.value
        try await removal.value
        XCTAssertEqual(desk.cached, ["ben"])
    }

    // MARK: The vault

    func testCompetingLaunchesShareOneInstallation() async throws {
        let vault = vault()
        let keys = try await withThrowingTaskGroup(of: String.self) { group in
            for _ in 0..<16 { group.addTask { try vault.rootKey(createIfMissing: true) } }
            return try await group.reduce(into: Set()) { $0.insert($1) }
        }
        XCTAssertEqual(keys.count, 1)
        XCTAssertEqual(keychain.names("sqlcipher.root").count, 1)
        let directory = folder.appendingPathComponent("first/org.spoke.test")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), ["org.spoke.test.vault.v1.installation"])
    }

    func testADamagedOrMissingInstallationIsNeverReplaced() throws {
        XCTAssertThrowsError(try vault().rootKey(createIfMissing: false)) { error in
            guard case KeyVault.Failure.missingRoot = error else { return XCTFail("\(error)") }
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.appendingPathComponent("first").path))

        let directory = folder.appendingPathComponent("first/org.spoke.test")
        let marker = directory.appendingPathComponent("org.spoke.test.vault.v1.installation")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data("half".utf8).write(to: marker)
        XCTAssertThrowsError(try vault().rootKey(createIfMissing: true)) { error in
            guard case KeyVault.Failure.invalidItem = error else { return XCTFail("\(error)") }
        }
        XCTAssertEqual(try Data(contentsOf: marker), Data("half".utf8))
        XCTAssertEqual(keychain.actions, [])

        let other = vault("second")
        _ = try other.rootKey(createIfMissing: true)
        keychain.clear()
        XCTAssertThrowsError(try other.rootKey(createIfMissing: false)) { error in
            guard case KeyVault.Failure.missingRoot = error else { return XCTFail("\(error)") }
        }
        XCTAssertThrowsError(try other.store(accountId: "a", value: Data([1])))
        XCTAssertEqual(keychain.entries, [])
    }

    func testSavingNeverReadsTheSecretAndKeepsItsAccessGroup() throws {
        let vault = vault()
        _ = try vault.rootKey(createIfMissing: true)
        keychain.moveDefaultGroup(to: "group.second")
        try vault.store(accountId: "a", value: Data([1]))
        XCTAssertEqual(Set(keychain.entries.map(\.group)), ["group.first"])

        let count = keychain.actions.count
        try vault.store(accountId: "a", value: Data([2]))
        XCTAssertEqual(Array(keychain.actions.dropFirst(count)), [.update])
    }

    func testTheFileBasedKeychainWorksTheSameWay() throws {
        let files = FakeKeychain(usesDataProtection: false), support = folder
        let vault = KeyVault(bundle: "org.spoke.test", folder: "development", keychain: files, usesDataProtection: false,
                             isOnlyInstallation: false) { _ in support }
        let key = try vault.rootKey(createIfMissing: true)
        for id in ["a", "b"] { try vault.store(accountId: id, value: Data(id.utf8)) }
        try vault.store(accountId: "a", value: Data([2]))
        XCTAssertEqual(try vault.load(accountId: "a"), Data([2]))
        for item in try vault.leftovers(keeping: ["a"]) { try vault.delete(item) }
        XCTAssertNil(try vault.load(accountId: "b"))
        XCTAssertEqual(files.entries.count, 2)
        XCTAssertTrue(files.entries.allSatisfy { $0.service.hasPrefix("org.spoke.test.debug.vault.v1.") })
        XCTAssertEqual(try vault.rootKey(createIfMissing: false), key)
    }

    func testLosingARaceKeepsWhatTheOtherLaunchCreated() throws {
        func miss(_ missed: FakeKeychain.Action) {
            var isFirst = true
            keychain.refuse { action, _ in
                guard action == missed, isFirst else { return nil }
                isFirst = false
                return errSecItemNotFound
            }
        }
        let first = vault()
        let key = try first.rootKey(createIfMissing: true)
        miss(.copy)
        XCTAssertEqual(try first.rootKey(createIfMissing: true), key)
        try first.store(accountId: "a", value: Data([1]))
        miss(.update)
        try first.store(accountId: "a", value: Data([2]))
        XCTAssertEqual(try first.load(accountId: "a"), Data([2]))
        XCTAssertEqual(keychain.entries.count, 2)

        let directory = folder.appendingPathComponent("second/org.spoke.test"), missing = folder.appendingPathComponent("missing")
        let marker = directory.appendingPathComponent("org.spoke.test.vault.v1.installation")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try FileManager.default.createSymbolicLink(at: marker, withDestinationURL: missing)
        XCTAssertThrowsError(try vault("second").rootKey(createIfMissing: true))
        XCTAssertEqual(try FileManager.default.destinationOfSymbolicLink(atPath: marker.path), missing.path)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: directory.path), [marker.lastPathComponent])
    }
}
#endif
