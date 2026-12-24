import CryptoKit
import Foundation
import Security

struct KeyVault {
    enum Failure: Error {
        case keychain(OSStatus)
        case invalidItem
        case missingRoot
    }

    // Select the store before making any queries. A failed read must never
    // trigger a retry in a different keychain.
    private static let useDataProtection: Bool = {
        #if os(macOS) && (DEBUG || SPOKE_DEVELOPMENT)
        guard let task = SecTaskCreateFromSelf(nil) else { return true }
        return SecTaskCopyValueForEntitlement(
            task, "com.apple.application-identifier" as CFString, nil
        ) != nil
        #else
        return true
        #endif
    }()

    // Keychain items may outlive the app container. The marker is a public
    // namespace, never key material. Do not regenerate it for an existing store.
    private let service: String

    private init(createIfMissing: Bool = false) throws {
        let bundle = Bundle.main.bundleIdentifier ?? "Spoke"
        let prefix = Self.useDataProtection ? "\(bundle).vault.v1" : "\(bundle).debug.vault.v1"
        let directory = try FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil,
            create: createIfMissing
        ).appendingPathComponent(bundle, isDirectory: true)
        let marker = directory.appendingPathComponent(prefix + ".installation")
        let data: Data
        do {
            data = try Data(contentsOf: marker)
        } catch CocoaError.fileReadNoSuchFile {
            guard createIfMissing else { throw Failure.missingRoot }
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            do {
                try Data(UUID().uuidString.utf8).write(to: marker, options: .withoutOverwriting)
            } catch CocoaError.fileWriteFileExists {
                // A competing opener owns the marker. Use only its persisted value.
            }
            data = try Data(contentsOf: marker)
        }
        guard let id = UUID(uuidString: String(decoding: data, as: UTF8.self)) else {
            throw Failure.invalidItem
        }
        service = prefix + "." + id.uuidString
    }

    private func query(_ account: String) -> [CFString: Any] {
        var attributes: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: account
        ]
        if Self.useDataProtection {
            attributes[kSecUseDataProtectionKeychain] = true
            attributes[kSecAttrSynchronizable] = false
        }
        return attributes
    }

    private static func account(_ id: String) throws -> String {
        guard !id.isEmpty else { throw Failure.invalidItem }
        // Keep addresses out of searchable Keychain metadata.
        return "account." + Data(SHA256.hash(data: Data(id.utf8))).base64EncodedString()
    }

    private func read(_ item: String) throws -> Data? {
        var request = query(item)
        request[kSecReturnData] = true
        request[kSecMatchLimit] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(request as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw Failure.keychain(status) }
        guard let data = result as? Data, !data.isEmpty else { throw Failure.invalidItem }
        return data
    }

    private func add(_ item: String, value: Data) -> OSStatus {
        var request = query(item)
        request[kSecValueData] = value
        if Self.useDataProtection {
            request[kSecAttrAccessible] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        }
        return SecItemAdd(request as CFDictionary, nil)
    }

    /// Pass false whenever the data directory already contains an encrypted store.
    static func rootKey(createIfMissing: Bool) throws -> String {
        let vault = try KeyVault(createIfMissing: createIfMissing)
        let item = "sqlcipher.root"
        if let existing = try vault.read(item) {
            guard existing.count == 32 else { throw Failure.invalidItem }
            return existing.base64EncodedString()
        }
        guard createIfMissing else { throw Failure.missingRoot }

        var bytes = [UInt8](repeating: 0, count: 32)
        let random = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard random == errSecSuccess else { throw Failure.keychain(random) }
        let key = Data(bytes)
        switch vault.add(item, value: key) {
        case errSecSuccess:
            return key.base64EncodedString()
        case errSecDuplicateItem:
            // Another process won first use. Only return the persisted key.
            return try rootKey(createIfMissing: false)
        case let status:
            throw Failure.keychain(status)
        }
    }

    static func store(accountId: String, value: Data) throws {
        guard !value.isEmpty else { throw Failure.invalidItem }
        let vault = try KeyVault()
        let item = try account(accountId)
        let status: OSStatus
        if try vault.read(item) == nil {
            status = vault.add(item, value: value)
        } else {
            let change: [CFString: Any] = [kSecValueData: value]
            status = SecItemUpdate(vault.query(item) as CFDictionary, change as CFDictionary)
        }
        guard status == errSecSuccess else { throw Failure.keychain(status) }
    }

    static func load(accountId: String) throws -> Data? {
        try KeyVault().read(account(accountId))
    }

    static func remove(accountId: String) throws {
        let status = SecItemDelete(try KeyVault().query(account(accountId)) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw Failure.keychain(status)
        }
    }
}
