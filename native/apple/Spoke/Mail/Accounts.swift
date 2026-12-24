import Foundation
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// The OS store holds SDK account identifiers and refresh material. Only short
/// lived access tokens enter individual Rust provider requests.
@MainActor
final class AccountAccess {
    private let native = NativeIdentity()
    private var renewing = Set<String>()
    private var connecting = false
    private var active = [String: NativeToken]()
    private struct Credential: Codable, Sendable {
        let provider: MailProvider
        let client: String
        let subject: String
        let credential: Data?
    }

    private func configuration(_ provider: MailProvider) throws -> String {
        #if SPOKE_DEVELOPMENT
        throw MailFailure(code: "registration")
        #else
        let key = provider == .gmail ? "SpokeGoogleClientID" : "SpokeMicrosoftClientID"
        guard let value = Bundle.main.object(forInfoDictionaryKey: key) as? String, !value.isEmpty else {
            throw MailFailure(code: "registration")
        }
        return value
        #endif
    }

    private func presenter() throws -> IdentityPresenter {
        #if os(macOS)
        guard let view = NSApp.keyWindow?.contentViewController else { throw MailFailure(code: "unavailable") }
        #else
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        guard var view = scenes.first(where: { $0.activationState == .foregroundActive })?.keyWindow?.rootViewController else {
            throw MailFailure(code: "unavailable")
        }
        while let presented = view.presentedViewController { view = presented }
        #endif
        return view
    }

    private func load(_ id: String) async throws -> Credential {
        try await Task.detached {
            guard let data = try KeyVault.load(accountId: id) else { throw MailFailure(code: "unauthorized") }
            return try JSONDecoder().decode(Credential.self, from: data)
        }.value
    }

    private func persist(_ account: MailAccount, _ client: String, _ token: NativeToken) async throws {
        let record = Credential(provider: account.provider, client: client, subject: token.subject, credential: token.credential)
        try await Task.detached {
            let bytes = try JSONEncoder().encode(record)
            try KeyVault.store(accountId: account.id, value: bytes)
        }.value
        active[account.id] = token
    }

    func connect(_ provider: MailProvider, engine: MailEngine, existing: MailAccount? = nil) async throws -> MailAccount {
        guard !connecting, renewing.isEmpty else { throw MailFailure(code: "conflict") }
        let client = try configuration(provider)
        connecting = true
        defer { connecting = false }
        let token: NativeToken
        switch provider {
        case .graph:
            token = try await native.signInMicrosoft(clientId: client, presenting: presenter())
        case .gmail:
            #if os(macOS)
            let start: AuthorizationStart = try await engine.call(.init(op: "googleStart", clientId: client), lane: .sync)
            guard start.url.scheme == "https", start.url.host == "accounts.google.com", NSWorkspace.shared.open(start.url)
            else { throw MailFailure(code: "unavailable") }
            let fresh: AuthorizationTokens = try await engine.call(.init(op: "googleFinish", session: start.session), lane: .sync)
            token = NativeToken(accessToken: fresh.accessToken, subject: "", expiresAt: fresh.expiresAt, credential: Data(fresh.refreshToken.utf8))
            #else
            token = try await native.signInGoogle(clientId: client, presenting: presenter())
            #endif
        }
        if let existing, let previous = try? await load(existing.id), previous.subject != token.subject {
            throw MailFailure(code: "wrongAccount")
        }
        let request = MailRequest(op: "connect", provider: provider, token: token.accessToken, expectedId: existing?.id)
        let result: MailAccount = try await engine.call(request, lane: .sync)
        guard result.provider == provider, !result.sample, existing == nil || result.id == existing?.id else {
            throw MailFailure(code: "wrongAccount")
        }
        try await persist(result, client, token)
        return result
    }

    func access(_ account: MailAccount, engine: MailEngine) async throws -> String {
        let id = account.id
        guard !account.sample else { throw MailFailure(code: "wrongAccount") }
        if let token = active[id], token.expiresAt > Int64(Date().timeIntervalSince1970) + 90 { return token.accessToken }
        guard !connecting, renewing.insert(id).inserted else { throw MailFailure(code: "conflict") }
        defer { renewing.remove(id) }
        let record = try await load(id)
        guard record.provider == account.provider, record.client == (try configuration(account.provider)) else { throw MailFailure(code: "wrongAccount") }
        let token: NativeToken
        if record.provider == .graph {
            token = try await native.renewMicrosoft(clientId: record.client, subject: record.subject)
        } else {
            guard let secret = record.credential else { throw MailFailure(code: "unauthorized") }
            #if os(macOS)
            let request = MailRequest(op: "googleRefresh", clientId: record.client, refreshToken: String(decoding: secret, as: UTF8.self))
            let fresh: AuthorizationTokens = try await engine.call(request, lane: .sync)
            token = NativeToken(accessToken: fresh.accessToken, subject: record.subject, expiresAt: fresh.expiresAt, credential: Data(fresh.refreshToken.utf8))
            #else
            token = try await native.renewGoogle(clientId: record.client, subject: record.subject, credential: secret)
            #endif
        }
        guard token.subject == record.subject else { throw MailFailure(code: "wrongAccount") }
        let verified: MailAccount = try await engine.call(.init(op: "connect", provider: record.provider, token: token.accessToken, expectedId: id), lane: .sync)
        guard verified.id == id else { throw MailFailure(code: "wrongAccount") }
        try await persist(verified, record.client, token)
        return token.accessToken
    }

    func invalidate(_ id: String) { active.removeValue(forKey: id) }

    func remove(_ account: MailAccount, discard: Bool, engine: MailEngine) async throws {
        guard !connecting, !renewing.contains(account.id) else { throw MailFailure(code: "conflict") }
        renewing.insert(account.id)
        defer { renewing.remove(account.id) }
        try await engine.perform(.init(op: "remove", accountId: account.id, discardUnsent: discard))
        active.removeValue(forKey: account.id)
        if !account.sample {
            if let credential = try? await load(account.id), credential.provider == .graph {
                try native.disconnectMicrosoft(clientId: credential.client, subject: credential.subject)
            }
            try await Task.detached { try KeyVault.remove(accountId: account.id) }.value
        }
    }
}
