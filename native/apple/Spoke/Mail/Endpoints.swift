import Foundation

extension MailAccount {
    var isConnectedGmail: Bool { !sample && provider == .gmail }

    var allowsChatGPTPlan: Bool {
        #if os(macOS)
        !sample
        #else
        false
        #endif
    }
}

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

        static func choices(for account: MailAccount) -> [Self] {
            if account.isConnectedGmail {
                #if os(macOS)
                return [.openai, .anthropic, .ollama, .lmStudio, .openaiCompatible, .anthropicCompatible]
                #else
                return [.openai, .anthropic]
                #endif
            }
            #if os(iOS)
            if !account.sample { return allCases.filter { $0 != .ollama && $0 != .lmStudio } }
            #endif
            return allCases
        }
    }

    /// One way into the settings, from a settings page or the composer.
    struct Start: Identifiable, Equatable {
        let title: String
        /// Nil for what is already set up.
        let provider: Provider?
        var id: String { title }
        var symbol: String { provider == nil ? "slider.horizontal.3" : "server.rack" }
    }

    static func starts(for account: MailAccount, isSetUp: Bool) -> [Start] {
        if isSetUp { return [Start(title: "Change or disconnect…", provider: nil)] }
        if !account.sample {
            return [Start(title: "Set up a provider…", provider: .openai)]
        }
        return [
            Start(title: "Set up Ollama…", provider: .ollama), Start(title: "Set up LM Studio…", provider: .lmStudio),
            Start(title: "Other provider…", provider: .openai),
        ]
    }

    /// Ollama's names for models that its local server runs in the cloud. Other servers can forward
    /// requests without saying so, which is why the user confirms it as well.
    static func isCloudModel(_ name: String) -> Bool {
        let name = name.lowercased()
        return name.contains(":cloud") || name.contains("-cloud")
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

        /// Checks the address as well as what the engine says about it.
        var matchesDestination: Bool {
            if loopback {
                return (target.provider.isCustom || target.provider == .ollama || target.provider == .lmStudio)
                    && Self.isLoopback(target.baseUrl)
            }
            guard target.provider != .ollama, target.provider != .lmStudio,
                  let url = URLComponents(string: target.baseUrl), url.scheme == "https",
                  url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
                  let host = url.host, !host.isEmpty, host != "localhost" else { return false }
            return !Self.isLoopback(target.baseUrl)
        }

        // Match the exact API origin and prefix before reading a credential.
        var isDirectAPI: Bool {
            switch target.provider {
            case .openai: target.baseUrl == "https://api.openai.com/v1"
            case .anthropic: target.baseUrl == "https://api.anthropic.com/v1"
            default: false
            }
        }

        /// The engine's canonical form has a numeric address, so no name is ever looked up.
        private static func isLoopback(_ address: String) -> Bool {
            guard let url = URLComponents(string: address), url.scheme == "http" || url.scheme == "https",
                  url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
                  let host = url.host else { return false }
            if host == "[::1]" || host == "::1" { return true }
            let parts = host.split(separator: ".", omittingEmptySubsequences: false)
            return parts.count == 4 && parts[0] == "127" && parts.allSatisfy { part in
                UInt8(part).map { String($0) == part } ?? false
            }
        }
    }

    /// What the settings hold, which can be a route that this mailbox may not use. Such a route can
    /// only be replaced or disconnected.
    struct Saved: Equatable, Sendable {
        let route: Route
        let isUsable: Bool
    }

    /// Review the destination and charges separately each time. For loopback servers the
    /// first decision confirms that the model runs locally without forwarding.
    struct Consent: Equatable, Sendable {
        var cloud = false
        var charges = false
        var noTraining = false
        var isComplete: Bool { cloud && charges }
    }

    struct Status: Decodable, Equatable, Sendable {
        let eligible, sampleOnly, enabled, loopback: Bool
        /// Whether the provider restricts this mailbox to models running on this device.
        var localOnly: Bool?
        var gmailDirectOnly: Bool?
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

    struct PlanChoice: Equatable, Sendable {
        let model, tag: String
    }

    struct PlanIdentity: Decodable, Equatable, Sendable {
        let label, tag: String
    }

    /// One request, word for word. Only one destination may be present.
    struct Preview: Decodable, Equatable, Sendable {
        let accountId, draftId: String
        let threadId: String?
        let requestId, instructions, prompt: String
        let endpointId: String?
        let endpoint: Target?
        let loopback: Bool?
        let shortened: Bool
        let service, model, cost: String?
        let identity: PlanIdentity?
        let sourceIds: [String]
        /// One for each of `sourceIds`, oldest first. Empty if the request quotes no mail.
        let sources: [Source]
        let omitted, withheld: Int
        let expiresAt: Int64
        var route: Route? {
            guard service == nil, model == nil, cost == nil, identity == nil,
                  let endpoint, let endpointId, let loopback else { return nil }
            return Route(target: endpoint, id: endpointId, loopback: loopback)
        }
        var plan: PlanChoice? {
            guard service == "chatgpt", endpoint == nil, endpointId == nil, loopback == nil,
                  let model, !model.isEmpty, let cost, !cost.isEmpty, let identity,
                  !identity.label.isEmpty, !identity.tag.isEmpty else { return nil }
            return PlanChoice(model: model, tag: identity.tag)
        }
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }

        /// Whether this was made for this draft in this mailbox, and has every message it names.
        func fits(_ draft: ComposeDraft, of account: MailAccount) -> Bool {
            guard !requestId.isEmpty, !instructions.isEmpty, !prompt.isEmpty,
                  accountId == account.id, draft.accountId == account.id,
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
            case status, inspect, setup, disconnect, discover, preview, submit, previewPlan, submitPlan, check, cancel
        }
        let op = "endpoint"
        let accountId: String
        let action: Action
        var endpoint: Target?
        var endpointId, requestId, proposalId, id: String?
        var model: String?
        var draft: ComposeDraft?
        var task: SuggestionAction?
        var instruction, message: String?
        var confirmCloud, confirmBilling, confirmNoTraining: Bool?
        var apiKey: String?
    }

    /// Problems on this side of the engine. Its own arrive as a `MailFailure`.
    enum Failure: Error, Equatable {
        case noKey, badKey
        /// Another endpoint is in use than the one the user approved.
        case replaced
        /// A connected mailbox needs a model that runs on this device.
        case cloudModel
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
    /// Goes up with every change to a mailbox. The engine drops the requests that were open in that
    /// mailbox before it, and in no other. Never starts over, also not when the mailbox is removed.
    private var counts = [String: Int]()

    init(vault: KeyVault) { self.vault = vault }

    fileprivate func changes(of accountId: String) -> Int { counts[accountId, default: 0] }
    fileprivate func noteChange(of accountId: String) { counts[accountId, default: 0] += 1 }

    /// The mailbox is gone. Fails if a key of it may still be there.
    func forget(_ accountId: String) async throws {
        try await exclusively {
            self.noteChange(of: accountId)
            try await self.clear(accountId)
        }
    }

    /// Deletes the keys that no endpoint uses, such as after an interrupted removal. Without an
    /// answer from the engine nothing is known to be unused, so everything stays. A route that its
    /// mailbox may not use is an answer: nothing can use its key either.
    func reconcile(engine: any AccountEngine) async throws {
        try await exclusively {
            guard try await self.run({ try !$0.endpointKeys().isEmpty }) else { return }
            let accounts: [MailAccount] = try await engine.extensionCall(MailRequest(op: "accounts"), lane: .read)
            var used = [KeyVault.EndpointSlot]()
            for account in accounts where EndpointClient.isOffered(for: account) {
                let saved = try await EndpointClient(account: account, engine: engine, keys: self).stored()
                if let saved, saved.isUsable { used.append(.init(accountId: account.id, endpointId: saved.route.id)) }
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

/// A request uses only the endpoint key or ChatGPT connection approved for this mailbox.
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

    static func isOffered(for account: MailAccount) -> Bool {
        !Endpoint.Provider.choices(for: account).isEmpty
    }

    var isGmail: Bool { account.isConnectedGmail }
    func needsNoTraining(_ preview: Endpoint.Preview) -> Bool { isGmail && preview.route?.loopback != true }
    func approved(_ preview: Endpoint.Preview, _ consent: Endpoint.Consent) -> Bool {
        consent.isComplete && (!needsNoTraining(preview) || consent.noTraining)
    }
    var providers: [Endpoint.Provider] { Endpoint.Provider.choices(for: account) }

    /// Changes whenever the engine may have dropped a request of this mailbox because of an endpoint.
    var changes: Int { keys.changes(of: account.id) }

    // MARK: Setup

    /// The endpoint in use after every change that is still under way.
    func current() async throws -> Endpoint.Route? { try await keys.exclusively { try await selected() } }

    /// Like `current`, but also returns a route that this mailbox may not use. Only for settings.
    func saved() async throws -> Endpoint.Saved? { try await keys.exclusively { try await stored() } }

    fileprivate func stored() async throws -> Endpoint.Saved? { try await saved(in: call(.status)) }

    /// The endpoint in use right now, also in the middle of a change.
    fileprivate func selected() async throws -> Endpoint.Route? { try await route(of: call(.status)) }

    /// Checks what the user typed and returns its canonical form. This contacts nobody.
    func inspect(_ target: Endpoint.Target) async throws -> Endpoint.Route {
        try permit(target)
        let found = try await route(of: call(.inspect) { $0.endpoint = target }, inspecting: true)
        guard let found, found.target.provider == target.provider, found.target.model == target.model else {
            throw MailFailure(code: "conflict")
        }
        return found
    }

    /// Whether this endpoint is in use and has a key. Never reads the key.
    func hasKey(for route: Endpoint.Route) async throws -> Bool {
        // A route that can't be used has no key, so that another one can take its place.
        guard let saved = try await stored(), saved.isUsable, saved.route.id == route.id else { return false }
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
        return route.loopback ? found.models.filter { !Endpoint.isCloudModel($0) } : found.models
    }

    /// Puts an endpoint in use without contacting it. Leaving out `typed` keeps its saved key.
    func setUp(_ route: Endpoint.Route, key typed: String?, consent: Endpoint.Consent) async throws {
        try require(consent)
        try validate(typed)
        try await keys.exclusively {
            guard try await inspect(route.target) == route else { throw Endpoint.Failure.replaced }
            let keepsKey = typed == nil ? try await hasKey(for: route) : false
            guard typed != nil || keepsKey || route.loopback else { throw Endpoint.Failure.noKey }
            keys.noteChange(of: account.id)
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
            keys.noteChange(of: account.id)
            guard try await route(of: call(.disconnect)) == nil else { throw MailFailure(code: "conflict") }
            do { try await keys.clear(account.id) } catch { throw Endpoint.Failure.keyNotDeleted }
        }
    }

    // MARK: Writing

    /// Shows what a request would contain. This contacts nobody.
    #if os(macOS)
    func planStatus() async throws -> ChatGPT.State {
        guard account.allowsChatGPTPlan, !(engine is MailEngine) || MailRun.usesCredentials else {
            throw MailFailure(code: "denied")
        }
        var state: ChatGPT.State = try await engine.extensionCall(
            ChatGPT.Command(accountId: account.id, action: .status), lane: .sync)
        guard state.accountId == account.id, state.preview == nil, state.draft == nil else {
            throw MailFailure(code: "conflict")
        }
        state.signIn?.url = nil
        return state
    }
    #endif

    func preview(_ draft: ComposeDraft, _ task: SuggestionAction, _ instruction: String,
                 plan: Endpoint.PlanChoice? = nil) async throws -> Endpoint.Preview {
        guard draft.accountId == account.id else { throw MailFailure(code: "wrongAccount") }
        let route: Endpoint.Route?
        if let plan {
            guard account.allowsChatGPTPlan, !plan.model.isEmpty, !plan.tag.isEmpty else { throw MailFailure(code: "denied") }
            route = nil
        } else {
            route = try await selected()
            guard route != nil else { throw MailFailure(code: "denied") }
        }
        let preview: Endpoint.Preview = try await call(plan == nil ? .preview : .previewPlan) {
            $0.endpointId = route?.id
            $0.model = plan?.model
            $0.draft = draft
            $0.task = task
            $0.instruction = instruction
        }
        // Only writing quotes mail. Everything else works on the draft alone.
        guard preview.plan == plan, preview.route == route, preview.fits(draft, of: account),
              task == .write || preview.sources.isEmpty else {
            await cancel(preview.requestId)
            throw MailFailure(code: "conflict")
        }
        return preview
    }

    /// Sends the previewed request, once. The engine spends the approval even if this fails.
    func submit(_ preview: Endpoint.Preview, draft: ComposeDraft, consent: Endpoint.Consent) async throws -> Endpoint.Proposal {
        guard approved(preview, consent) else { throw MailFailure(code: "denied") }
        guard preview.fits(draft, of: account) else { throw MailFailure(code: "conflict") }
        let key: String?
        if let route = preview.route {
            key = try await keys.exclusively {
                guard try await selected() == route else { throw Endpoint.Failure.replaced }
                return try await savedKey(for: route)
            }
        } else {
            guard account.allowsChatGPTPlan, preview.plan != nil else { throw MailFailure(code: "denied") }
            key = nil
        }
        try Task.checkCancellation()
        let proposal: Endpoint.Proposal = try await call(preview.plan == nil ? .submit : .submitPlan) {
            $0.endpointId = preview.endpointId
            $0.requestId = preview.requestId
            $0.draft = draft
            $0.apiKey = key
            $0.approve(consent)
            if needsNoTraining(preview) { $0.confirmNoTraining = consent.noTraining }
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

    private func permit(_ target: Endpoint.Target) throws {
        guard providers.contains(target.provider) else { throw MailFailure(code: "denied") }
        if isGmail && target.provider != .openai && target.provider != .anthropic && Endpoint.isCloudModel(target.model) { throw Endpoint.Failure.cloudModel }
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

    /// The route in a status, if this mailbox may use it.
    private func route(of status: Endpoint.Status, inspecting: Bool = false) throws -> Endpoint.Route? {
        guard let route = try anyRoute(of: status) else { return nil }
        guard status.eligible, inspecting || status.enabled, route.matchesDestination,
              !isGmail || route.loopback || route.isDirectAPI else { throw MailFailure(code: "denied") }
        try permit(route.target)
        if route.loopback && Endpoint.isCloudModel(route.target.model) { throw Endpoint.Failure.cloudModel }
        return route
    }

    private func saved(in status: Endpoint.Status) throws -> Endpoint.Saved? {
        guard let route = try anyRoute(of: status) else { return nil }
        return Endpoint.Saved(route: route, isUsable: (try? self.route(of: status)) != nil)
    }

    /// A remote setting saved before consent for this provider is visible only for replacement or removal.
    private func anyRoute(of status: Endpoint.Status) throws -> Endpoint.Route? {
        let stale = !account.sample && !status.eligible && !status.enabled && !status.loopback && status.endpoint != nil
        guard status.eligible || stale, status.sampleOnly == (account.sample || stale),
              account.sample || status.localOnly != nil,
              status.localOnly != true, (status.gmailDirectOnly ?? false) == isGmail else { throw MailFailure(code: "denied") }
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
        guard Self.isOffered(for: account) else { throw MailFailure(code: "denied") }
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

    /// For a saved route that the mailbox may not use.
    static let unusable = "This provider is disabled. Set it up again or disconnect it."

    /// Never repeats what a server said, because that could contain anything.
    static func explain(_ error: Error, during operation: Operation) -> String {
        switch error {
        case Failure.noKey: return "Enter an API key for this provider in Settings."
        case Failure.cloudModel: return "This is a cloud model. Choose one that runs on this device."
        case Failure.replaced: return "The model provider changed."
        case Failure.badKey: return "This API key has spaces or characters that a key can’t have. Copy it again."
        case Failure.keyNotSaved: return "Couldn’t save the API key, so this provider was turned off. Unlock this device and try again."
        case Failure.keyNotDeleted: return "The provider is off, but its API key is still in the Keychain. Spoke will try again to delete it."
        case is KeyVault.Failure: return "Couldn’t open the Keychain. Unlock this device and try again."
        default: break
        }
        switch (operation, (error as? MailFailure)?.code) {
        case (.inspect, "invalid"):
            return "Check the address and model ID. The address needs https and can’t contain a name, password or query. Only a server on this device can use http."
        case (.inspect, "denied"): return "This account can use only a server on this device."
        case (.settings, "denied"): return "This account can’t use a model server."
        case (.models, "invalid"), (.models, "unavailable"):
            return "Couldn’t get a model list from this server. Enter the model ID instead."
        case (.preview, "invalid"):
            return "Spoke can’t make a request from this. Add text or an instruction, shorten a long message, and check the address in To."
        case (.preview, "denied"): return "Set up a model first."
        case (.submit, "invalid"): return "The server refused the request, or its answer had no usable text. Check the model ID."
        case (.submit, "unavailable"): return "The server failed, or its answer was incomplete or too late."
        case (_, "unauthorized"): return "The server didn’t accept the API key. Enter it again in the provider settings."
        case (_, "denied"): return "The server refused this. Check what your API key allows."
        case (_, "rateLimited"): return "The server’s limit is reached. Try again later."
        case (_, "offline"): return "Couldn’t reach the server. Check its address and your connection."
        case (_, "conflict"), (.check, "unavailable"): return "Something changed in the meantime."
        default: return "Spoke couldn’t finish this. Try again."
        }
    }
}
