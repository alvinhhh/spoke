import CryptoKit
import Foundation
import Security
import os

protocol Keychain: Sendable {
    func add(_ item: [CFString: Any]) -> OSStatus
    func copy(_ query: [CFString: Any], _ result: inout CFTypeRef?) -> OSStatus
    func update(_ query: [CFString: Any], _ change: [CFString: Any]) -> OSStatus
    func delete(_ query: [CFString: Any]) -> OSStatus
}

/// Window activation and app launch can happen in either order in a hosted test.
/// Neither callback may open a real store or reconcile credentials for synthetic mail.
enum MailRun {
    // A locally signed Mac can include the provider SDKs without a team profile.
    // Keep its cache, secrets and reminders separate from the distributed app.
    #if SPOKE_DEVELOPMENT || (os(macOS) && SPOKE_LOCAL_MAC)
    static let developmentStore = true
    #else
    static let developmentStore = false
    #endif

    static var cacheFolder: String { developmentStore ? "Development" : "Mail" }

    static let testHost: Bool = {
        #if SPOKE_TEST_HOST
        return true
        #else
        let environment = ProcessInfo.processInfo.environment
        return environment["XCTestConfigurationFilePath"] != nil || environment["XCTestBundlePath"] != nil
        #endif
    }()

    static func sampleRequested(arguments: [String], identifier: String?) -> Bool {
        arguments.contains("--fresh-sample") || arguments.contains("--sample") || identifier == "org.spoke.mail.sample"
            || identifier?.hasPrefix("org.spoke.mail.sample.") == true
    }

    enum StoreChoice: Sendable {
        case ask, saved, isolated

        mutating func openSaved() -> Bool {
            guard self == .ask else { return false }
            self = .saved
            return true
        }
    }

    private static let choice = OSAllocatedUnfairLock<StoreChoice>(initialState: {
        #if SPOKE_TEST_HOST || SPOKE_BENCHMARK || SPOKE_CALLBACK_PROBE
        return .isolated
        #else
        // An obsolete shortcut must never fall through to a real mailbox.
        guard !testHost, !sampleRequested(arguments: ProcessInfo.processInfo.arguments,
                                           identifier: Bundle.main.bundleIdentifier) else { return .isolated }
        #if os(macOS) && (SPOKE_DEVELOPMENT || SPOKE_LOCAL_MAC)
        // A rebuilt ad hoc app may have a different Keychain identity.
        return .ask
        #else
        return .saved
        #endif
        #endif
    }())

    static var needsChoice: Bool { choice.withLock { $0 == .ask } }
    static var usesCredentials: Bool { choice.withLock { $0 == .saved } }

    static func openSaved() -> Bool {
        choice.withLock { $0.openSaved() }
    }
}

// A refusal must not look like an empty keychain, which could cause key replacement.
private struct UnavailableKeychain: Keychain {
    func add(_ item: [CFString: Any]) -> OSStatus { errSecInteractionNotAllowed }
    func copy(_ query: [CFString: Any], _ result: inout CFTypeRef?) -> OSStatus { errSecInteractionNotAllowed }
    func update(_ query: [CFString: Any], _ change: [CFString: Any]) -> OSStatus { errSecInteractionNotAllowed }
    func delete(_ query: [CFString: Any]) -> OSStatus { errSecInteractionNotAllowed }
}

#if !SPOKE_TEST_HOST && !SPOKE_BENCHMARK && !SPOKE_CALLBACK_PROBE
private struct SystemKeychain: Keychain {
    func add(_ item: [CFString: Any]) -> OSStatus { SecItemAdd(item as CFDictionary, nil) }
    func copy(_ query: [CFString: Any], _ result: inout CFTypeRef?) -> OSStatus { SecItemCopyMatching(query as CFDictionary, &result) }
    func update(_ query: [CFString: Any], _ change: [CFString: Any]) -> OSStatus { SecItemUpdate(query as CFDictionary, change as CFDictionary) }
    func delete(_ query: [CFString: Any]) -> OSStatus { SecItemDelete(query as CFDictionary) }
}
#endif

struct KeyVault: Sendable {
    enum Failure: Error {
        case keychain(OSStatus)
        case invalidItem
        case missingRoot
    }

    struct Item: Sendable {
        enum Kind: String, CaseIterable, Sendable { case root = "sqlcipher.root", account = "account.", attempt = "attempt.", endpoint = "endpoint." }
        let kind: Kind
        let name: String
        fileprivate let service: String

        fileprivate init(_ kind: Kind, _ suffix: String = "", service: String) {
            self.kind = kind
            self.name = kind.rawValue + suffix
            self.service = service
        }

        fileprivate init?(name: String, service: String) {
            guard let kind = Kind.allCases.first(where: { $0 == .root ? name == $0.rawValue : name.hasPrefix($0.rawValue) }) else { return nil }
            self.init(kind, String(name.dropFirst(kind.rawValue.count)), service: service)
        }
    }

    /// Where the key of one model endpoint is saved. The endpoint ID covers this copy of the mailbox,
    /// the provider and its address, so no other destination can ever find the key.
    struct EndpointSlot: Hashable, Sendable { let accountId, endpointId: String }

    // Select the store before making any queries. A failed read must never
    // trigger a retry in a different keychain.
    static var useDataProtection: Bool {
        guard MailRun.usesCredentials else { return false }
        #if os(macOS) && (DEBUG || SPOKE_DEVELOPMENT || SPOKE_LOCAL_MAC)
        guard let task = SecTaskCreateFromSelf(nil) else { return true }
        return SecTaskCopyValueForEntitlement(
            task, "com.apple.application-identifier" as CFString, nil
        ) != nil
        #else
        return true
        #endif
    }

    #if os(iOS)
    private static let isOnlyInstallation = true
    #else
    private static let isOnlyInstallation = false
    #endif

    private static let folder: String? = MailRun.developmentStore ? "development" : nil

    private static var systemKeychain: any Keychain {
        #if !SPOKE_TEST_HOST && !SPOKE_BENCHMARK && !SPOKE_CALLBACK_PROBE
        if MailRun.usesCredentials { return SystemKeychain() }
        #endif
        return UnavailableKeychain()
    }

    static var unavailable: KeyVault {
        KeyVault(bundle: "demo", keychain: UnavailableKeychain(), usesDataProtection: false,
                 isOnlyInstallation: false) { _ in throw Failure.keychain(errSecInteractionNotAllowed) }
    }

    static var system: KeyVault {
        KeyVault(
            bundle: Bundle.main.bundleIdentifier ?? "Spoke", folder: folder,
            keychain: systemKeychain,
            usesDataProtection: useDataProtection, isOnlyInstallation: isOnlyInstallation
        ) {
            guard MailRun.usesCredentials else { throw Failure.keychain(errSecInteractionNotAllowed) }
            return try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: $0)
        }
    }

    private let bundle: String
    private let folder: String?
    private let keychain: any Keychain
    private let usesDataProtection: Bool
    private let isOnlyInstallation: Bool
    private let support: @Sendable (_ create: Bool) throws -> URL
    private let prefix: String

    init(bundle: String, folder: String? = nil, keychain: any Keychain, usesDataProtection: Bool, isOnlyInstallation: Bool,
         support: @escaping @Sendable (_ create: Bool) throws -> URL) {
        self.bundle = bundle
        self.folder = folder
        self.keychain = keychain
        self.usesDataProtection = usesDataProtection
        self.isOnlyInstallation = isOnlyInstallation
        self.support = support
        prefix = usesDataProtection ? "\(bundle).vault.v1" : "\(bundle).debug.vault.v1"
    }

    // Keychain items may outlive the app container. The marker is a public
    // namespace, never key material. Do not regenerate it for an existing store.
    private func service(createIfMissing: Bool = false) throws -> String {
        let directory = try support(createIfMissing).appendingPathComponent(bundle, isDirectory: true)
        let marker = directory.appendingPathComponent(prefix + ".installation")
        let data: Data
        do {
            data = try Data(contentsOf: marker)
        } catch CocoaError.fileReadNoSuchFile {
            guard createIfMissing else { throw Failure.missingRoot }
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try Self.create(marker)
            data = try Data(contentsOf: marker)
        }
        guard let id = UUID(uuidString: String(decoding: data, as: UTF8.self)) else {
            throw Failure.invalidItem
        }
        return prefix + "." + id.uuidString
    }

    private func recordService() throws -> String { [try service(), folder].compactMap { $0 }.joined(separator: ".") }

    private static func create(_ marker: URL) throws {
        let draft = marker.appendingPathExtension(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: draft) }
        try Data(UUID().uuidString.utf8).write(to: draft)
        let file = try FileHandle(forUpdating: draft)
        try file.synchronize()
        try file.close()
        do {
            try FileManager.default.linkItem(at: draft, to: marker)
        } catch CocoaError.fileWriteFileExists {
            // A competing opener owns the marker. Use only its persisted value.
        }
    }

    private var scope: [CFString: Any] {
        var attributes: [CFString: Any] = [kSecClass: kSecClassGenericPassword]
        if usesDataProtection {
            attributes[kSecUseDataProtectionKeychain] = true
            attributes[kSecAttrSynchronizable] = false
        }
        return attributes
    }

    private func query(_ item: Item) -> [CFString: Any] {
        scope.merging([kSecAttrService: item.service, kSecAttrAccount: item.name]) { $1 }
    }

    // Keep addresses out of searchable Keychain metadata.
    private static func digest(_ id: String) -> String { Data(SHA256.hash(data: Data(id.utf8))).base64EncodedString() }

    private func account(_ id: String) throws -> Item {
        guard !id.isEmpty else { throw Failure.invalidItem }
        return Item(.account, Self.digest(id), service: try recordService())
    }

    private func endpoint(_ slot: EndpointSlot) throws -> Item {
        guard !slot.accountId.isEmpty, !slot.endpointId.isEmpty else { throw Failure.invalidItem }
        return Item(.endpoint, "\(Self.digest(slot.accountId)).\(slot.endpointId)", service: try recordService())
    }

    private func copy(_ request: [CFString: Any]) throws -> CFTypeRef? {
        var result: CFTypeRef?
        let status = keychain.copy(request, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw Failure.keychain(status) }
        guard let result else { throw Failure.invalidItem }
        return result
    }

    private func accessGroup() throws -> String? {
        var request = query(Item(.root, service: try service()))
        request[kSecReturnAttributes] = true
        request[kSecMatchLimit] = kSecMatchLimitOne
        guard let found = try copy(request) else { throw Failure.missingRoot }
        return (found as? [String: Any])?[kSecAttrAccessGroup as String] as? String
    }

    private func add(_ item: Item, _ value: Data) throws -> OSStatus {
        var request = query(item)
        request[kSecValueData] = value
        if usesDataProtection {
            request[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            if item.kind != .root { request[kSecAttrAccessGroup] = try accessGroup() }
        }
        return keychain.add(request)
    }

    private func write(_ item: Item, _ value: Data) throws {
        guard !value.isEmpty else { throw Failure.invalidItem }
        let change: [CFString: Any] = [kSecValueData: value]
        var status = keychain.update(query(item), change)
        if status == errSecItemNotFound { status = try add(item, value) }
        if status == errSecDuplicateItem { status = keychain.update(query(item), change) }
        guard status == errSecSuccess else { throw Failure.keychain(status) }
    }

    func read(_ item: Item) throws -> Data? {
        var request = query(item)
        request[kSecReturnData] = true
        request[kSecMatchLimit] = kSecMatchLimitOne
        guard let result = try copy(request) else { return nil }
        guard let data = result as? Data, !data.isEmpty else { throw Failure.invalidItem }
        return data
    }

    func delete(_ item: Item) throws {
        let status = keychain.delete(query(item))
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Failure.keychain(status) }
    }

    /// Pass false whenever the data directory already contains an encrypted store.
    func rootKey(createIfMissing: Bool) throws -> String {
        let item = Item(.root, service: try service(createIfMissing: createIfMissing))
        if let existing = try read(item) {
            guard existing.count == 32 else { throw Failure.invalidItem }
            return existing.base64EncodedString()
        }
        guard createIfMissing else { throw Failure.missingRoot }

        var bytes = [UInt8](repeating: 0, count: 32)
        let random = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard random == errSecSuccess else { throw Failure.keychain(random) }
        let key = Data(bytes)
        switch try add(item, key) {
        case errSecSuccess:
            return key.base64EncodedString()
        case errSecDuplicateItem:
            // Another process won first use. Only return the persisted key.
            return try rootKey(createIfMissing: false)
        case let status:
            throw Failure.keychain(status)
        }
    }

    func store(accountId: String, value: Data) throws { try write(account(accountId), value) }
    func load(accountId: String) throws -> Data? { try read(account(accountId)) }
    func remove(accountId: String) throws { try delete(account(accountId)) }

    func add(attempt value: Data) throws -> Item {
        let item = Item(.attempt, UUID().uuidString, service: try recordService())
        try write(item, value)
        return item
    }

    func leftovers(keeping accountIds: [String]) throws -> [Item] {
        let installation = try service(), own = try recordService()
        let kept = Set(try accountIds.map { try account($0).name })
        return try items(of: isOnlyInstallation ? nil : own).filter { item in
            // EndpointKeys looks after its own, because only the engine knows which one is in use.
            if item.service == own { return item.kind == .attempt || item.kind == .account && !kept.contains(item.name) }
            return isInstallation(item.service) && !item.service.hasPrefix(installation)
        }
    }

    /// Names only. Listing never reads a secret.
    private func items(of service: String?) throws -> [Item] {
        var request = scope
        request[kSecReturnAttributes] = true
        request[kSecMatchLimit] = kSecMatchLimitAll
        if let service { request[kSecAttrService] = service }
        guard let found = try copy(request) else { return [] }
        guard let entries = found as? [[String: Any]] else { throw Failure.invalidItem }
        return entries.compactMap { entry in
            guard let service = entry[kSecAttrService as String] as? String,
                  let name = entry[kSecAttrAccount as String] as? String else { return nil }
            return Item(name: name, service: service)
        }
    }

    func store(_ key: Data, for slot: EndpointSlot) throws { try write(endpoint(slot), key) }
    func load(_ slot: EndpointSlot) throws -> Data? { try has(slot) ? read(endpoint(slot)) : nil }
    func has(_ slot: EndpointSlot) throws -> Bool {
        try endpointKeys(of: slot.accountId).contains { try $0.name == endpoint(slot).name }
    }

    /// The saved endpoint keys of one mailbox, or of all of them.
    func endpointKeys(of accountId: String? = nil, except kept: [EndpointSlot] = []) throws -> [Item] {
        let own: String
        // Nothing was saved before the first installation. A local server without a key needs none.
        do { own = try recordService() } catch Failure.missingRoot { return [] }
        let names = Set(try kept.map { try endpoint($0).name })
        let prefix = Item.Kind.endpoint.rawValue + (accountId.map { Self.digest($0) + "." } ?? "")
        return try items(of: own).filter { $0.name.hasPrefix(prefix) && !names.contains($0.name) }
    }

    private func isInstallation(_ service: String) -> Bool {
        service.hasPrefix(prefix + ".") && UUID(uuidString: String(service.dropFirst(prefix.count + 1).prefix { $0 != "." })) != nil
    }

    static func rootKey(createIfMissing: Bool) throws -> String { try system.rootKey(createIfMissing: createIfMissing) }
    static func store(accountId: String, value: Data) throws { try system.store(accountId: accountId, value: value) }
    static func load(accountId: String) throws -> Data? { try system.load(accountId: accountId) }
    static func remove(accountId: String) throws { try system.remove(accountId: accountId) }
}
