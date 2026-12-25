import Foundation

// MARK: Contract

/// The `endpoint` op. `docs/endpoints.md` explains every field.
enum Endpoint {
    enum Provider: String, Codable, CaseIterable, Identifiable, Sendable {
        case openai, anthropic, gemini, mistral, xai, deepseek, ollama, lmStudio, openaiCompatible, anthropicCompatible

        var id: Self { self }
        var title: String {
            switch self {
            case .openai: return "OpenAI"
            case .anthropic: return "Anthropic"
            case .gemini: return "Gemini"
            case .mistral: return "Mistral"
            case .xai: return "xAI"
            case .deepseek: return "DeepSeek"
            case .ollama: return "Ollama"
            case .lmStudio: return "LM Studio"
            case .openaiCompatible: return "OpenAI compatible"
            case .anthropicCompatible: return "Anthropic compatible"
            }
        }
        /// The user enters its address. The engine knows all the others.
        var isCustom: Bool { self == .openaiCompatible || self == .anthropicCompatible }
    }

    struct Target: Codable, Equatable, Sendable {
        var provider: Provider
        var baseUrl = ""
        var model = ""

        func encode(to encoder: Encoder) throws {
            var fields = encoder.container(keyedBy: CodingKeys.self)
            try fields.encode(provider, forKey: .provider)
            if provider.isCustom { try fields.encode(baseUrl, forKey: .baseUrl) }
            try fields.encode(model, forKey: .model)
        }
    }

    /// A destination in the engine's canonical form. The ID covers this copy of the mailbox, the
    /// provider and the address, but not the model. A key is only ever saved and sent under its ID.
    struct Route: Equatable, Sendable {
        let target: Target
        let id: String
        /// The first stop is this device. That says nothing about where the text goes from there.
        let loopback: Bool
    }

    /// Cloud processing and charges are separate decisions, made again for every operation.
    struct Consent: Equatable, Sendable {
        var cloud = false
        var charges = false
        var isComplete: Bool { cloud && charges }
    }

    struct Status: Decodable, Equatable, Sendable {
        let eligible, sampleOnly, enabled, loopback: Bool
        let endpoint: Target?
        let endpointId: String?
    }

    struct Models: Decodable, Sendable {
        let endpointId: String
        let models: [String]
    }

    /// A message as the prompt quotes it. For review on this device only.
    struct Source: Decodable, Equatable, Identifiable, Sendable {
        let id: String
        /// The user wrote it.
        let own: Bool
        /// The exact excerpt, not the whole message.
        let text: String
    }

    /// One request, word for word. The model gets `instructions` and `prompt` and nothing else.
    struct Preview: Decodable, Equatable, Sendable {
        let accountId, draftId: String
        let threadId: String?
        let requestId, endpointId, instructions, prompt: String
        let endpoint: Target
        let loopback, shortened: Bool
        let sourceIds: [String]
        /// One for each of `sourceIds`, oldest first. Empty if the request quotes no mail.
        let sources: [Source]
        let omitted, withheld: Int
        let expiresAt: Int64
        var route: Route { Route(target: endpoint, id: endpointId, loopback: loopback) }
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }

        /// Whether this was made for this draft in this mailbox, and has every message it names.
        func fits(_ draft: ComposeDraft, of account: MailAccount) -> Bool {
            guard accountId == account.id, draft.accountId == account.id,
                  draftId == draft.id, threadId == draft.threadId else { return false }
            guard sources.map(\.id) == sourceIds, Set(sourceIds).count == sourceIds.count else { return false }
            guard threadId != nil || sources.isEmpty else { return false }
            return sources.allSatisfy { !$0.id.isEmpty && !$0.text.allSatisfy(\.isWhitespace) }
        }
    }

    struct Proposal: Decodable, Equatable, Sendable {
        let proposalId: String
        /// Only what the model wrote, without the draft's signature and quoted mail.
        let message: String
        /// The complete proposed body, including the retained signature and quoted mail.
        let text: String
        let sourceIds: [String]
        let revision, expiresAt: Int64
        let warnings: [WritingWarning]
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }
    }

    struct Command: Encodable, Sendable {
        enum Action: String, Encodable, Sendable {
            case status, inspect, setup, disconnect, discover, preview, submit, check, cancel
        }
        let op = "endpoint"
        let accountId: String
        let action: Action
        var endpoint: Target?
        var endpointId, requestId, proposalId, id: String?
        var draft: ComposeDraft?
        var task: SuggestionAction?
        var instruction, message: String?
        var confirmCloud, confirmBilling: Bool?
        var apiKey: String?
    }

    /// Problems on this side of the engine. Its own arrive as a `MailFailure`.
    enum Failure: Error, Equatable {
        case noKey, badKey
        /// Another endpoint is in use than the one the user approved.
        case replaced
        /// The endpoint was turned off, so that an older key can't be used by mistake.
        case keyNotSaved
        case keyNotDeleted
    }
}

/// These hold a key, mail or an address with a password in it, so none of that is ever printed.
extension Endpoint.Command: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    var description: String { "Endpoint.Command(\(action.rawValue))" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: ["action": action.rawValue]) }
}
extension Endpoint.Target: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    var description: String { "Endpoint.Target(\(provider.rawValue))" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: ["provider": provider.rawValue]) }
}

// MARK: Keys

/// Keeps endpoint keys in the OS Keychain, one for each mailbox and endpoint ID, and puts all
/// changes in one order. Setting up, removing and cleaning up can then never undo each other.
@MainActor
final class EndpointKeys {
    private let vault: KeyVault
    private var last: Task<Void, Never>?
    /// Goes up with every change. The engine drops the requests that were open before it.
    fileprivate(set) var changes = 0

    init(vault: KeyVault) { self.vault = vault }

    /// The mailbox is gone. Fails if a key of it may still be there.
    func forget(_ accountId: String) async throws {
        try await exclusively {
            self.changes += 1
            try await self.clear(accountId)
        }
    }

    /// Deletes the keys that no endpoint uses, such as after an interrupted removal. Without an
    /// answer from the engine nothing is known to be unused, so everything stays.
    func reconcile(engine: any AccountEngine) async throws {
        try await exclusively {
            guard try await self.run({ try !$0.endpointKeys().isEmpty }) else { return }
            let accounts: [MailAccount] = try await engine.extensionCall(MailRequest(op: "accounts"), lane: .read)
            var used = [KeyVault.EndpointSlot]()
            for account in accounts where account.sample {
                let route = try await EndpointClient(account: account, engine: engine, keys: self).selected()
                if let route { used.append(.init(accountId: account.id, endpointId: route.id)) }
            }
            try await self.clear(except: used)
        }
    }

    /// Runs one change after the other. Each finishes even if the view that asked for it is gone.
    fileprivate func exclusively<T: Sendable>(_ work: @escaping @MainActor () async throws -> T) async throws -> T {
        let previous = last
        let task = Task {
            await previous?.value
            return try await work()
        }
        last = Task { _ = await task.result }
        return try await task.value
    }

    fileprivate func save(_ key: String, for slot: KeyVault.EndpointSlot) async throws {
        try await run { try $0.store(Data(key.utf8), for: slot) }
    }

    fileprivate func load(_ slot: KeyVault.EndpointSlot) async throws -> String? {
        try await run { try $0.load(slot) }.map { String(decoding: $0, as: UTF8.self) }
    }

    fileprivate func has(_ slot: KeyVault.EndpointSlot) async throws -> Bool {
        try await run { try $0.has(slot) }
    }

    fileprivate func clear(_ accountId: String? = nil, except kept: [KeyVault.EndpointSlot] = []) async throws {
        try await run { vault in
            for item in try vault.endpointKeys(of: accountId, except: kept) { try vault.delete(item) }
        }
    }

    /// The Keychain can wait for the user, so it never runs on the main thread.
    private func run<T: Sendable>(_ work: @escaping @Sendable (KeyVault) throws -> T) async throws -> T {
        let vault = vault
        return try await Task.detached { try work(vault) }.value
    }
}

// MARK: Commands

/// Everything the app does with the endpoint of one sample mailbox.
///
/// A request goes out only for an operation that the user just approved, and only once. It carries
/// the key saved for exactly that mailbox and endpoint. Without one it fails instead of trying
/// another key, model or provider.
@MainActor
struct EndpointClient {
    let account: MailAccount
    private let engine: any AccountEngine
    private let keys: EndpointKeys

    init(account: MailAccount, engine: any AccountEngine, keys: EndpointKeys) {
        self.account = account
        self.engine = engine
        self.keys = keys
    }

    /// Changes whenever the engine may have dropped a request because of an endpoint.
    var changes: Int { keys.changes }

    // MARK: Setup

    /// The endpoint in use after every change that is still under way.
    func current() async throws -> Endpoint.Route? { try await keys.exclusively { try await selected() } }

    /// The endpoint in use right now, also in the middle of a change.
    fileprivate func selected() async throws -> Endpoint.Route? { try await route(of: call(.status)) }

    /// Checks what the user typed and returns its canonical form. This contacts nobody.
    func inspect(_ target: Endpoint.Target) async throws -> Endpoint.Route {
        let found = try await route(of: call(.inspect) { $0.endpoint = target })
        guard let found, found.target.provider == target.provider, found.target.model == target.model else {
            throw MailFailure(code: "conflict")
        }
        return found
    }

    /// Whether this endpoint is in use and has a key. Never reads the key.
    func hasKey(for route: Endpoint.Route) async throws -> Bool {
        guard try await selected()?.id == route.id else { return false }
        return try await keys.has(slot(route))
    }

    /// Asks one server for its models, once. The request holds no mail.
    func models(at route: Endpoint.Route, key typed: String?, consent: Endpoint.Consent) async throws -> [String] {
        try require(consent)
        try validate(typed)
        let key: String? = try await keys.exclusively {
            guard try await inspect(route.target) == route else { throw Endpoint.Failure.replaced }
            if let typed { return typed }
            return try await savedKey(for: route)
        }
        try Task.checkCancellation()
        let found: Endpoint.Models = try await call(.discover) {
            $0.endpoint = route.target
            $0.endpointId = route.id
            $0.apiKey = key
            $0.approve(consent)
        }
        guard found.endpointId == route.id else { throw MailFailure(code: "conflict") }
        return found.models
    }

    /// Puts an endpoint in use without contacting it. Leaving out `typed` keeps its saved key.
    func setUp(_ route: Endpoint.Route, key typed: String?, consent: Endpoint.Consent) async throws {
        try require(consent)
        try validate(typed)
        try await keys.exclusively {
            guard try await inspect(route.target) == route else { throw Endpoint.Failure.replaced }
            let keepsKey = typed == nil ? try await hasKey(for: route) : false
            guard typed != nil || keepsKey || route.loopback else { throw Endpoint.Failure.noKey }
            keys.changes += 1
            let saved = try await self.route(of: call(.setup) {
                $0.endpoint = route.target
                $0.approve(consent)
            })
            do {
                guard saved == route else { throw MailFailure(code: "conflict") }
                try await keys.clear(account.id, except: keepsKey ? [slot(route)] : [])
                if let typed { try await keys.save(typed, for: slot(route)) }
            } catch {
                // An older key must never stand in for the one the user just entered.
                _ = try? await call(.disconnect) as Endpoint.Status
                try? await keys.clear(account.id)
                throw Endpoint.Failure.keyNotSaved
            }
        }
    }

    /// Takes the endpoint out of use, ends its open requests and deletes its key.
    func disconnect() async throws {
        try await keys.exclusively {
            keys.changes += 1
            guard try await route(of: call(.disconnect)) == nil else { throw MailFailure(code: "conflict") }
            do { try await keys.clear(account.id) } catch { throw Endpoint.Failure.keyNotDeleted }
        }
    }

    // MARK: Writing

    /// Shows what a request would contain. This contacts nobody.
    func preview(_ draft: ComposeDraft, _ task: SuggestionAction, _ instruction: String) async throws -> Endpoint.Preview {
        guard let route = try await selected() else { throw MailFailure(code: "denied") }
        let preview: Endpoint.Preview = try await call(.preview) {
            $0.endpointId = route.id
            $0.draft = draft
            $0.task = task
            $0.instruction = instruction
        }
        // Only writing quotes mail. Everything else works on the draft alone.
        guard preview.route == route, preview.fits(draft, of: account), task == .write || preview.sources.isEmpty else {
            await cancel(preview.requestId)
            throw MailFailure(code: "conflict")
        }
        return preview
    }

    /// Sends the previewed request, once. The engine spends the approval even if this fails.
    func submit(_ preview: Endpoint.Preview, draft: ComposeDraft, consent: Endpoint.Consent) async throws -> Endpoint.Proposal {
        try require(consent)
        guard preview.fits(draft, of: account) else { throw MailFailure(code: "conflict") }
        let key = try await keys.exclusively {
            // Make sure of the destination before reading its key.
            guard try await selected() == preview.route else { throw Endpoint.Failure.replaced }
            return try await savedKey(for: preview.route)
        }
        try Task.checkCancellation()
        let proposal: Endpoint.Proposal = try await call(.submit) {
            $0.endpointId = preview.endpointId
            $0.requestId = preview.requestId
            $0.draft = draft
            $0.apiKey = key
            $0.approve(consent)
        }
        guard proposal.revision == draft.revision, proposal.sourceIds == preview.sourceIds else {
            throw MailFailure(code: "conflict")
        }
        return proposal
    }

    /// Returns the draft with exactly this body. The engine refuses if anything else changed since
    /// the preview. It saves nothing.
    func check(_ proposal: Endpoint.Proposal, draft: ComposeDraft, body: String) async throws -> ComposeDraft {
        let checked: ComposeDraft = try await call(.check) {
            $0.proposalId = proposal.proposalId
            $0.draft = draft
            $0.message = body
        }
        var expected = draft
        expected.body = body
        expected.revision += 1
        guard checked == expected else { throw MailFailure(code: "conflict") }
        return checked
    }

    /// Drops a preview, a running request or its answer. A request that is out can't be taken back.
    func cancel(_ requestId: String) async {
        try? await engine.extensionPerform(command(.cancel) { $0.id = requestId }, lane: .sync)
    }

    // MARK: Parts

    private func require(_ consent: Endpoint.Consent) throws {
        guard consent.isComplete else { throw MailFailure(code: "denied") }
    }

    private func slot(_ route: Endpoint.Route) -> KeyVault.EndpointSlot {
        .init(accountId: account.id, endpointId: route.id)
    }

    private func validate(_ key: String?) throws {
        guard let key else { return }
        guard !key.isEmpty, key.utf8.count <= 4096, key.utf8.allSatisfy({ (0x21...0x7E).contains($0) }) else {
            throw Endpoint.Failure.badKey
        }
    }

    /// Only the endpoint in use has a key, and only a local server can do without one.
    private func savedKey(for route: Endpoint.Route) async throws -> String? {
        if try await hasKey(for: route), let key = try await keys.load(slot(route)) { return key }
        guard route.loopback else { throw Endpoint.Failure.noKey }
        return nil
    }

    private func route(of status: Endpoint.Status) throws -> Endpoint.Route? {
        guard status.eligible, status.sampleOnly else { throw MailFailure(code: "denied") }
        guard let target = status.endpoint, let id = status.endpointId else {
            guard status.endpoint == nil, status.endpointId == nil, !status.enabled else { throw MailFailure(code: "conflict") }
            return nil
        }
        return Endpoint.Route(target: target, id: id, loopback: status.loopback)
    }

    private func command(_ action: Endpoint.Command.Action, _ fill: (inout Endpoint.Command) -> Void = { _ in }) -> Endpoint.Command {
        var command = Endpoint.Command(accountId: account.id, action: action)
        fill(&command)
        return command
    }

    /// Uses the concurrent lane, so that a slow server holds up neither the mail nor a cancellation.
    private func call<T: Decodable & Sendable>(_ action: Endpoint.Command.Action,
                                               _ fill: (inout Endpoint.Command) -> Void = { _ in }) async throws -> T {
        guard account.sample else { throw MailFailure(code: "denied") }
        return try await engine.extensionCall(command(action, fill), lane: .sync)
    }
}

private extension Endpoint.Command {
    mutating func approve(_ consent: Endpoint.Consent) {
        confirmCloud = consent.cloud
        confirmBilling = consent.charges
    }
}

// MARK: Problems

extension Endpoint {
    struct Notice: Equatable {
        let text: String
        var isProblem = true
    }

    enum Operation { case settings, inspect, models, preview, submit, check }

    /// Never repeats what a server said, because that could contain anything.
    static func explain(_ error: Error, during operation: Operation) -> String {
        switch error {
        case Failure.noKey: return "This endpoint has no saved API key. Enter one in its settings."
        case Failure.replaced: return "The endpoint changed."
        case Failure.badKey: return "This API key has spaces or characters that a key can’t have. Copy it again."
        case Failure.keyNotSaved: return "Couldn’t save the API key, so this endpoint was turned off. Unlock this device and try again."
        case Failure.keyNotDeleted: return "The endpoint is off, but its API key is still in the Keychain. Spoke will try again to delete it."
        case is KeyVault.Failure: return "Couldn’t open the Keychain. Unlock this device and try again."
        default: break
        }
        switch (operation, (error as? MailFailure)?.code) {
        case (.inspect, "invalid"):
            return "Check the address and model ID. The address needs https and can’t contain a name, password or query. Only a server on this device can use http."
        case (.models, "invalid"), (.models, "unavailable"):
            return "Couldn’t get a model list from this server. Enter the model ID instead."
        case (.preview, "invalid"):
            return "Spoke can’t make a request from this. Add text or an instruction, shorten a long message, and check the address in To."
        case (.preview, "denied"): return "Set up an endpoint first."
        case (.submit, "invalid"): return "The server refused the request, or its answer had no usable text. Check the model ID."
        case (.submit, "unavailable"): return "The server failed, or its answer was incomplete or too late."
        case (_, "unauthorized"): return "The server didn’t accept the API key. Enter it again in the endpoint settings."
        case (_, "denied"): return "The server refused this. Check what your API key allows."
        case (_, "rateLimited"): return "The server’s limit is reached. Try again later."
        case (_, "offline"): return "Couldn’t reach the server. Check its address and your connection."
        case (_, "conflict"), (.check, "unavailable"): return "Something changed in the meantime."
        default: return "Spoke couldn’t finish this. Try again."
        }
    }
}
