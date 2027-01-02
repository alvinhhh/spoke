#if os(macOS)
import Security
import SwiftUI

// MARK: Contract

/// The `chatgpt` op. `docs/chatgpt-api.md` explains every field.
enum ChatGPT {
    /// Built-in conversations for the test mailbox. Connected drafts use the composer.
    enum Example: String, Codable, CaseIterable, Identifiable, Sendable {
        case venueBooking, invoiceQuestion, hostileRequest
        var id: Self { self }
        var title: String {
            switch self {
            case .venueBooking: return "Venue booking"
            case .invoiceQuestion: return "Invoice question"
            case .hostileRequest: return "Suspicious request"
            }
        }
    }

    enum Goal: String, Codable, CaseIterable, Identifiable, Sendable {
        case accept, decline, askForDetails
        var id: Self { self }
        var title: String {
            switch self {
            case .accept: return "Agree"
            case .decline: return "Decline"
            case .askForDetails: return "Ask for details"
            }
        }
    }

    struct Command: Encodable, Equatable, Sendable {
        enum Action: String, Encodable, Sendable {
            case status, unlock, connect, cancel, models, verify, setUsage, resumeUsage
            case preview, approve, poll, disconnect, forget
        }
        let op = "chatgpt"
        var accountId = ""
        var action: Action
        var id: String?
        var enablePlan: Bool?
        var model: String?
        var consent: Bool?
        var paused: Bool?
        var maxRequests: Int?
        var thread: Example?
        var goal: Goal?
        var previewId: String?
        var cursor: Int?
    }

    struct Failure: Decodable, Equatable, Sendable {
        enum Recovery: String, Decodable, Sendable {
            case nothing = "none"
            case retry, unlock, forget, signIn, enablePlanUsage, manageUsage, adjustControls
            case chooseModel, reviewAgain, explain, report

            /// A step this version doesn't know is explained. The rest of the reply still counts.
            init(from decoder: Decoder) throws {
                let name = try decoder.singleValueContainer().decode(String.self)
                self = Self(rawValue: name) ?? .explain
            }
        }
        var kind: String
        var recovery: Recovery
        var message: String
        var retryAfterSeconds: Int?
        var reason, code, requestId: String?
    }

    struct Preview: Decodable, Equatable, Sendable {
        struct Cost: Decodable, Equatable, Sendable { let summary: String }
        let id: String
        let expiresAt: Int64
        let thread: Example
        let goal: Goal
        let model, destination, instructions, input: String
        let cost: Cost
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }
    }

    struct Draft: Decodable, Sendable {
        enum Phase: String, Decodable, Sendable { case running, completed, failed, cancelled }
        let id: String
        let phase: Phase
        let thread: Example
        let delta: String
        let cursor: Int
        let more: Bool
        let text: String?
        let error: Failure?
    }

    struct Identity: Decodable, Sendable {
        let label, tag: String
        let email, name: String?
        let emailVerified: Bool
        /// What `label` leaves out.
        var detail: String {
            [name == label ? nil : name, email == nil || emailVerified ? nil : "address not verified"]
                .compactMap { $0 }.joined(separator: ", ")
        }
        /// Everything. The tag tells apart two workspaces that share an address.
        var full: String { [label, detail, "connection \(tag)"].filter { !$0.isEmpty }.joined(separator: ", ") }
    }

    struct SignIn: Decodable, Sendable {
        enum Phase: String, Decodable, Sendable { case starting, waiting, completed, failed, cancelled }
        let id: String
        let phase: Phase
        /// Can hold an ID token, so it is never kept or logged.
        var url: String?
        let expiresAt: Int64?
        let showPlanWelcome: Bool
        let error: Failure?
        var isRunning: Bool { phase == .starting || phase == .waiting }
        var expiry: Date? { expiresAt.map { Date(timeIntervalSince1970: Double($0)) } }
    }

    struct Model: Decodable, Identifiable, Sendable {
        let slug, name: String
        let verified: Bool
        let servedModel: String?
        var id: String { slug }
    }

    struct Usage: Decodable, Sendable {
        enum Status: String, Decodable, Sendable { case ready, paused, capReached, limitReached, notEligible, waitUntil }
        struct Tokens: Decodable, Sendable { let inputTokens, outputTokens: Int64 }
        let state: Status
        let waitUntil: Int64?
        let paused: Bool
        let maxRequests, requestsStarted: Int
        let lastRequest: Tokens?
        let manageUrl: String
    }

    struct State: Decodable, Sendable {
        enum Status: String, Decodable, Sendable {
            case unavailable, notConnected, locked, unreadable, signedOut, planAccessMissing, ready
        }
        struct Unavailable: Decodable, Sendable { let reason: String; let pending: [String] }
        let accountId: String
        let status: Status
        let unavailable: Unavailable?
        let identity: Identity?
        var signIn: SignIn?
        let models: [Model]?
        let usage: Usage?
        let preview: Preview?
        let draft: Draft?
        let revocation: String?
        var error: Failure?

        var connectionLabel: String? {
            switch status {
            case .ready:
                if usage?.paused == true { return "Requests paused" }
                return identity?.label
            case .notConnected: return "Connect a ChatGPT plan"
            case .planAccessMissing: return "Allow access to your plan"
            case .signedOut: return "Sign in again"
            case .locked: return "Unlock to continue"
            case .unreadable: return "Reconnect ChatGPT"
            case .unavailable: return nil
            }
        }

        var allowsSignIn: Bool {
            status != .locked && status != .unreadable && status != .unavailable
        }
    }

    /// An https address on exactly this host, or nothing. The prefix ends the host's name, so what
    /// follows can't add a user, a port or another site.
    static func page(_ address: String?, on host: String) -> URL? {
        guard let address, address.hasPrefix("https://\(host)/") else { return nil }
        return URL(string: address, encodingInvalidCharacters: false)
    }
}

private extension ChatGPT.Failure {
    init(_ message: String, _ recovery: Recovery = .retry, reason: String? = nil) {
        self.init(kind: "spoke", recovery: recovery, message: message, reason: reason)
    }

    /// The command itself failed, so there is no reply with a message.
    init(_ error: Error) {
        switch (error as? MailFailure)?.code {
        case "wrongAccount": self.init("The mailbox changed. Check the connection again.")
        case "unavailable": self.init("ChatGPT is unavailable. Try again.")
        case "denied": self.init("Access was denied. Try again to review the request.")
        default: self.init("Spoke couldn’t do that. Try again.")
        }
    }
}

// MARK: Page

/// What the page uses from the app. Tests replace all of it.
@MainActor
struct ChatGPTHost {
    var state: @MainActor (ChatGPT.Command) async throws -> ChatGPT.State
    var draft: @MainActor (ChatGPT.Command) async throws -> ChatGPT.Draft
    var open: @MainActor (URL) -> Bool
    var now: @MainActor () -> Date
    var sleep: @MainActor (Duration) async throws -> Void
    /// Whether this copy has the protected keychain that a sign-in is kept in.
    var isSigned: Bool

    private static let hasApplicationIdentifier: Bool = {
        guard MailRun.usesCredentials, let task = SecTaskCreateFromSelf(nil) else { return false }
        return SecTaskCopyValueForEntitlement(task, "com.apple.application-identifier" as CFString, nil) != nil
    }()
}

extension ChatGPTHost {
    /// Every command uses the concurrent lane. Even reading the state can wait for the keychain.
    init(engine: MailEngine) {
        self.init(state: {
                      guard MailRun.usesCredentials else { throw MailFailure(code: "unavailable") }
                      return try await engine.extensionCall($0, lane: .sync)
                  },
                  draft: {
                      guard MailRun.usesCredentials else { throw MailFailure(code: "unavailable") }
                      return try await engine.extensionCall($0, lane: .sync)
                  },
                  open: { NSWorkspace.shared.open($0) },
                  now: { Date() },
                  sleep: { try await Task.sleep(for: $0) },
                  isSigned: Self.hasApplicationIdentifier)
    }
}

/// One mailbox's ChatGPT page.
///
/// One action runs at a time, because each reply replaces the whole state. By itself the page only
/// reads that state and follows what the user started, and it stops both when it closes.
@MainActor
@Observable
final class ChatGPTPage {
    enum Step {
        case loading, unlocking, connecting, listing, checking, previewing, sending, saving, cancelling, leaving
        /// These wait for OpenAI, and stopping them loses nothing.
        var canStop: Bool { self == .connecting || self == .listing || self == .checking }
        /// These take too little time to show. What the user asks for meanwhile waits for them.
        var isQuick: Bool { self == .loading || self == .saving }
    }
    /// Where on the page something belongs.
    enum Place { case connection, model, example, requests }
    struct Problem {
        let place: Place
        let failure: ChatGPT.Failure
        let retryAt: Date?
    }
    /// Why no request may start.
    enum Block: Equatable { case paused, capReached(Int), limitReached, notEligible, waiting(Date) }
    struct Limits: Equatable { var paused: Bool; var maxRequests: Int }
    /// A finished draft. The user edits it here, and nothing else reads it.
    struct Suggestion: Equatable {
        let id: String
        let example: ChatGPT.Example
        var text: String
    }

    let account: MailAccount
    private let host: ChatGPTHost

    private(set) var state: ChatGPT.State?
    private(set) var step: Step?
    private(set) var problem: Problem?
    /// Moves when a wait on the page ends, not every second.
    private(set) var now: Date
    /// Text of the draft being written, or nil when none is.
    private(set) var unfinished: String?
    private(set) var sent: ChatGPT.Preview?
    var suggestion: Suggestion?
    var model = ""
    var example = ChatGPT.Example.venueBooking
    var goal = ChatGPT.Goal.accept

    private var reviewing: String?
    private var unsaved: Limits?
    /// Sign-ins and drafts whose outcome this page has already dealt with.
    @ObservationIgnored private var settled = Set<String>()
    @ObservationIgnored private var isOpen = false
    @ObservationIgnored private var turn = 0
    @ObservationIgnored private var action: Task<Void, Never>?
    @ObservationIgnored private var signInWatch: Task<Void, Never>?
    @ObservationIgnored private var draftWatch: Task<Void, Never>?
    @ObservationIgnored private var timer: Task<Void, Never>?

    init(account: MailAccount, host: ChatGPTHost) {
        self.account = account
        self.host = host
        now = host.now()
    }

    var isSigned: Bool { host.isSigned }
    var choice: ChatGPT.Model? { state?.models?.first { $0.slug == model } }
    var limits: Limits {
        unsaved ?? Limits(paused: state?.usage?.paused ?? false, maxRequests: state?.usage?.maxRequests ?? 1)
    }
    var isSigningIn: Bool { step == .connecting || state?.signIn?.isRunning == true }
    var isBusy: Bool { isSigningIn || step?.isQuick == false }
    var needsSignIn: Bool {
        guard account.sample || account.allowsChatGPTPlan, let state else { return false }
        switch state.status {
        case .notConnected, .signedOut, .planAccessMissing: return true
        case .ready:
            guard let problem, problem.place == .connection else { return false }
            return problem.failure.recovery == .signIn || problem.failure.recovery == .enablePlanUsage
                || (state.signIn?.phase == .failed && problem.failure.recovery == .retry)
        case .locked, .unreadable, .unavailable: return false
        }
    }

    /// The text to approve. It leaves the page as soon as the choices above it say something else.
    var review: ChatGPT.Preview? {
        guard let preview = state?.preview, preview.id == reviewing, preview.model == model,
              preview.thread == example, preview.goal == goal else { return nil }
        return preview
    }

    var block: Block? {
        guard let usage = state?.usage else { return nil }
        if limits.paused { return .paused }
        switch usage.state {
        case .ready: return nil
        case .paused: return .paused
        case .capReached: return .capReached(usage.maxRequests)
        case .limitReached: return .limitReached
        case .notEligible: return .notEligible
        case .waitUntil:
            let end = Date(timeIntervalSince1970: Double(usage.waitUntil ?? 0))
            return end > now ? .waiting(end) : nil
        }
    }

    /// Whether a button at `place` may ask OpenAI for something.
    func canAsk(at place: Place) -> Bool {
        if place != .connection && needsSignIn { return false }
        if let problem, problem.place == place, let retryAt = problem.retryAt, retryAt > now { return false }
        return !isBusy && unfinished == nil
    }
    /// Whether a button at `place` may use the plan.
    func canSpend(at place: Place) -> Bool { canAsk(at: place) && block == nil }

    // MARK: Opening and closing

    func open() {
        guard !isOpen else { return }
        isOpen = true
        reload()
    }

    func reload() {
        guard step == nil else { return }
        if state?.status == .unavailable { problem = nil }
        act(.loading, at: .connection) { [self] in try await ask(.init(action: .status)) }
    }

    /// Ends every wait this page started. What the user already asked for still finishes: a sign-in
    /// in the browser, an approved draft, saved limits and signing out.
    func close() {
        isOpen = false
        signInWatch?.cancel()
        draftWatch?.cancel()
        draftWatch = nil
        timer?.cancel()
        stop()
    }

    // MARK: Connection

    /// Signs in, or asks again to use the plan if the user has only signed in.
    func connect() {
        guard isSigned, needsSignIn, step == nil, canAsk(at: .connection) else { return }
        let enablePlan = state?.status == .planAccessMissing || problem?.failure.recovery == .enablePlanUsage
        act(.connecting, at: .connection) { [self] in
            let reply = try await ask(.init(action: .connect, enablePlan: enablePlan ? true : nil))
            try Task.checkCancellation()
            // A newer attempt can replace ours. Only our own reply includes its browser address.
            guard reply.allowsSignIn, reply.error == nil, let signIn = reply.signIn, signIn.phase == .waiting,
                  signIn.error == nil, let address = signIn.url,
                  signIn.expiry.map({ $0 > host.now() }) ?? true else { return reply }
            guard state?.identity?.tag == reply.identity?.tag else { throw MailFailure(code: "wrongAccount") }
            let page = ChatGPT.page(address, on: "auth.openai.com")
            if let page, host.open(page) { return reply }
            var stopped = try await ask(.init(action: .cancel, id: signIn.id))
            stopped.error = page == nil
                ? .init("The sign-in page wasn’t on OpenAI’s site, so Spoke didn’t open it.", .report, reason: "signInAddress")
                : .init("Spoke couldn’t open your browser. Try again.")
            return stopped
        }
    }

    /// Stops what is waiting for OpenAI.
    func stop() { if step?.canStop == true { action?.cancel() } }

    /// Stops a sign-in, or dismisses a finished one.
    func cancelSignIn() {
        guard let id = state?.signIn?.id else { return }
        act(.cancelling, at: .connection) { [self] in try await ask(.init(action: .cancel, id: id)) }
    }

    func unlock() { act(.unlocking, at: .connection) { [self] in try await ask(.init(action: .unlock)) } }
    func signOut() { act(.leaving, at: .connection) { [self] in try await ask(.init(action: .disconnect)) } }
    func forget() { act(.leaving, at: .connection) { [self] in try await ask(.init(action: .forget)) } }

    // MARK: Model and limits

    func selectModel(_ slug: String) {
        guard slug != model, canAsk(at: .model), state?.models?.contains(where: { $0.slug == slug }) == true else { return }
        model = slug
        if problem?.place == .model { problem = nil }
    }

    var modelIssue: String? {
        guard let problem, problem.place == .model else { return nil }
        if problem.failure.kind == "protocol", problem.failure.reason == "content_type" {
            return "Spoke couldn’t read the reply. Refresh the list or try another model."
        }
        return problem.failure.message
    }

    func listModels() { act(.listing, at: .model) { [self] in try await ask(.init(action: .models)) } }

    /// Sends the test message. Only the button that agrees to that calls it.
    func check() {
        guard let choice, !choice.verified, canSpend(at: .model) else { return }
        act(.checking, at: .model) { [self] in
            try await ask(.init(action: .verify, model: choice.slug, consent: true))
        }
    }

    func setLimits(paused: Bool? = nil, maxRequests: Int? = nil) {
        guard state?.usage != nil else { return }
        unsaved = Limits(paused: paused ?? limits.paused, maxRequests: min(100, max(1, maxRequests ?? limits.maxRequests)))
        saveLimits()
    }

    /// If something else is running, this happens when it ends. Quick changes are saved as one.
    private func saveLimits() {
        guard let saving = unsaved, step == nil else { return }
        act(.saving, at: .requests) { [self] in
            defer { if unsaved == saving { unsaved = nil } }
            return try await ask(.init(action: .setUsage, paused: saving.paused, maxRequests: saving.maxRequests))
        }
    }

    /// The user says they changed something in ChatGPT.
    func resumeRequests() { act(.saving, at: .requests) { [self] in try await ask(.init(action: .resumeUsage)) } }

    // MARK: Example

    func preview() {
        guard account.sample, choice?.verified == true, unfinished == nil else { return }
        let command = ChatGPT.Command(action: .preview, model: model, thread: example, goal: goal)
        act(.previewing, at: .example) { [self] in
            let reply = try await ask(command)
            reviewing = reply.error == nil ? reply.preview?.id : nil
            return reply
        }
    }

    func closeReview() { reviewing = nil }

    /// Sends the text the user just read, once. Only the button under that text calls it.
    func approve(_ preview: ChatGPT.Preview) {
        guard account.sample, preview == review, host.now() < preview.expiry, canSpend(at: .example) else { return }
        act(.sending, at: .example) { [self] in
            let reply = try await ask(.init(action: .approve, previewId: preview.id))
            if reply.error == nil { sent = preview }
            return reply
        }
    }

    /// Stops the draft if it is still being written, and drops its text either way.
    func dropDraft() {
        guard let id = state?.draft?.id else { return }
        unfollowDraft()
        settled.insert(id)
        suggestion = nil
        act(.cancelling, at: .example) { [self] in try await ask(.init(action: .cancel, id: id)) }
    }

    // MARK: Requests and replies

    private func ask(_ command: ChatGPT.Command) async throws -> ChatGPT.State {
        try Task.checkCancellation()
        guard command.action == .status || ((account.sample || account.allowsChatGPTPlan)
            && state?.unavailable?.reason != "localOnly") else {
            throw MailFailure(code: "unavailable")
        }
        var command = command
        command.accountId = account.id
        let reply = try await host.state(command)
        guard reply.accountId == account.id else { throw MailFailure(code: "wrongAccount") }
        guard account.sample || (reply.preview == nil && reply.draft == nil) else { throw MailFailure(code: "conflict") }
        return reply
    }

    private func clearConnection() {
        unfollowDraft()
        state = nil
        problem = nil
        reviewing = nil
        sent = nil
        suggestion = nil
        unsaved = nil
        model = ""
    }

    private func handleAccountChange(_ error: Error) -> Bool {
        guard (error as? MailFailure)?.code == "wrongAccount" else { return false }
        clearConnection()
        report(.init(error), at: .connection)
        return true
    }

    /// Runs one action and keeps its reply. It waits for a quick one before it. Only a cancellation
    /// can also follow a slow one.
    private func act(_ next: Step, at place: Place, _ work: @escaping @MainActor () async throws -> ChatGPT.State) {
        guard isOpen || next == .saving, step?.isQuick != false || next == .cancelling else { return }
        turn += 1
        let mine = turn, earlier = action, connection = state?.identity?.tag
        step = next
        if next != .loading || state == nil { problem = nil }
        signInWatch?.cancel()
        action = Task {
            await earlier?.value
            do {
                if let connection, state?.identity?.tag != connection { throw MailFailure(code: "wrongAccount") }
                let reply = try await work()
                keep(reply)
                if let error = reply.error { report(error, at: place) }
            } catch is CancellationError {
                if let reply = await remains(of: next) { keep(reply) }
            } catch {
                if !handleAccountChange(error) { report(.init(error), at: place) }
            }
            guard turn == mine else { return }
            step = nil
            if unsaved != nil { saveLimits() } else { follow() }
        }
    }

    /// The state after the user stopped something. A stopped task can't ask, so a new one does.
    private func remains(of step: Step) async -> ChatGPT.State? {
        await Task {
            guard let reply = try? await ask(.init(action: .status)) else { return nil }
            guard step == .connecting, isOpen, reply.allowsSignIn, state?.identity?.tag == reply.identity?.tag,
                  let signIn = reply.signIn, signIn.isRunning else { return reply }
            return try? await ask(.init(action: .cancel, id: signIn.id))
        }.value
    }

    private func keep(_ reply: ChatGPT.State) {
        var reply = reply
        reply.signIn?.url = nil
        if let previous = state?.identity, previous.tag != reply.identity?.tag {
            clearConnection()
        }
        if !(account.sample || account.allowsChatGPTPlan) || !reply.allowsSignIn { reply.signIn = nil }
        let attempt = reply.signIn
        if let signIn = attempt, signIn.isRunning,
                  settled.contains(signIn.id) || signIn.error != nil || reply.error != nil {
            reply.signIn = nil
        }
        state = reply
        let models = reply.models ?? []
        if !models.contains(where: { $0.slug == model }) {
            model = (models.first(where: \.verified) ?? models.first)?.slug ?? ""
        }
        if let signIn = attempt, signIn.phase == .failed || signIn.error != nil,
           settled.insert(signIn.id).inserted {
            report(signIn.error ?? .init("Sign-in failed. Try again."), at: .connection)
        }
        if suggestion?.id != reply.draft?.id { suggestion = nil }
        if let draft = reply.draft { settle(draft) } else { unfollowDraft() }
        tick()
    }

    /// Replaces provisional text with the outcome, once.
    private func settle(_ draft: ChatGPT.Draft) {
        guard draft.phase != .running else { return }
        unfollowDraft()
        guard settled.insert(draft.id).inserted else { return }
        if draft.phase == .completed {
            suggestion = Suggestion(id: draft.id, example: draft.thread, text: draft.text ?? "")
        } else if let error = draft.error {
            report(error, at: .example)
        }
    }

    private func report(_ failure: ChatGPT.Failure, at place: Place) {
        // Nothing to say when the user stopped it. A closed store has its own message.
        guard failure.recovery != .nothing, state?.status != .locked, state?.status != .unreadable else { return }
        let retryAt = failure.retryAfterSeconds.map { host.now().addingTimeInterval(Double($0)) }
        let connection = state?.status != .ready || failure.recovery == .signIn || failure.recovery == .enablePlanUsage
        problem = Problem(place: connection ? .connection : place, failure: failure, retryAt: retryAt)
        tick()
    }

    // MARK: Following

    private func follow() {
        guard isOpen else { return }
        if let signIn = state?.signIn, signIn.isRunning, !settled.contains(signIn.id) { watchSignIn(signIn) }
        if let draft = state?.draft, draft.phase == .running, draftWatch == nil, !settled.contains(draft.id) {
            watchDraft(draft.id)
        }
    }

    private func unfollowDraft() {
        draftWatch?.cancel()
        draftWatch = nil
        unfinished = nil
    }

    private func watchSignIn(_ signIn: ChatGPT.SignIn) {
        let fallback = host.now().addingTimeInterval(930)
        signInWatch = Task {
            do {
                while let current = state?.signIn, current.id == signIn.id, current.isRunning {
                    guard host.now() < (current.expiry ?? fallback) else { throw MailFailure(code: "timeout") }
                    try await host.sleep(.milliseconds(500))
                    let reply = try await ask(.init(action: .status))
                    try Task.checkCancellation()
                    keep(reply)
                    if let error = reply.error { report(error, at: .connection) }
                    if let replacement = state?.signIn, replacement.isRunning, replacement.id != signIn.id {
                        follow()
                        return
                    }
                }
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled, isOpen, state?.signIn?.id == signIn.id,
                      !handleAccountChange(error) else { return }
                settled.insert(signIn.id)
                // A failed cancellation must not leave a stale browser wait on screen.
                cancelSignIn()
                state?.signIn = nil
                let expired = (error as? MailFailure)?.code == "timeout"
                report(expired ? .init("Sign-in expired. Try again.") : .init(error), at: .connection)
            }
        }
    }

    private func watchDraft(_ id: String) {
        // Rust ends it after three minutes. The rest is slack for a slow reply.
        let end = host.now().addingTimeInterval(210)
        unfinished = ""
        draftWatch = Task {
            do {
                var cursor: Int?
                while true {
                    try Task.checkCancellation()
                    let part = try await host.draft(.init(accountId: account.id, action: .poll, id: id, cursor: cursor))
                    try Task.checkCancellation()
                    guard part.id == id else { throw MailFailure(code: "wrongAccount") }
                    if part.phase != .running { settle(part); break }
                    unfinished? += part.delta
                    let hasMore = part.more && part.cursor > cursor ?? 0
                    cursor = part.cursor
                    if hasMore { continue }
                    guard host.now() < end else { throw MailFailure(code: "timeout") }
                    try await host.sleep(.milliseconds(150))
                }
                // Its use of the plan is known now. A limit being saved may have been read before that.
                await action?.value
                reload()
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled, state?.draft?.id == id else { return }
                dropDraft()
                report(.init("The draft stopped. Preview it again to retry."), at: .example)
            }
        }
    }

    /// Redraws the page when the next wait on it ends. There is never more than one timer.
    private func tick() {
        timer?.cancel()
        now = host.now()
        var ends = [problem?.retryAt, state?.preview?.expiry].compactMap { $0 }
        if case .waiting(let end) = block { ends.append(end) }
        guard isOpen, let next = ends.filter({ $0 > now }).min() else { return }
        timer = Task {
            guard !Task.isCancelled else { return }
            // The deadline can pass before this task starts, for example after sleep.
            let remaining = next.timeIntervalSince(host.now())
            if remaining > 0 { try? await host.sleep(.seconds(remaining)) }
            if !Task.isCancelled { tick() }
        }
    }
}

// MARK: Views

/// Connect a plan for one mailbox. Model checks use a fixed test, never a draft.
struct ChatGPTSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount

    var body: some View {
        SheetFrame("ChatGPT", done: { dismiss() }) {
            if let engine = model.engine {
                ChatGPTForm(page: ChatGPTPage(account: account, host: ChatGPTHost(engine: engine)))
                    .id(account.id).id(account.sample)
            } else {
                ContentUnavailableView("ChatGPT unavailable", systemImage: "exclamationmark.triangle",
                                       description: Text("Reopen settings when the mailbox is available."))
            }
        }
        .frame(width: 500, height: account.sample ? 560 : 435)
    }
}

/// The page without its sheet.
struct ChatGPTForm: View {
    @State private var page: ChatGPTPage
    @State private var isRemoving = false

    init(page: ChatGPTPage) { _page = State(initialValue: page) }

    var body: some View {
        ScrollViewReader { scroll in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ConnectionSection(page: page) { isRemoving = true }
                        .padding(.vertical, 16).id(ChatGPTPage.Place.connection)
                    if page.state?.status == .ready {
                        Divider()
                        ModelSection(page: page).padding(.vertical, 18)
                        if page.account.sample && (page.choice?.verified == true || page.unfinished != nil || page.suggestion != nil) {
                            Divider()
                            ExampleSection(page: page).padding(.vertical, 18).id(ChatGPTPage.Place.example)
                        }
                        Divider()
                        RequestsSection(page: page).padding(.vertical, 18)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 20)
            }
            .onChange(of: page.review?.id) {
                guard page.review != nil else { return }
                // The text has its size only after this update.
                Task { scroll.scrollTo(ChatGPTPage.Place.example, anchor: .top) }
            }
            .onChange(of: page.problem?.failure) {
                guard let problem = page.problem, problem.place == .connection else { return }
                scroll.scrollTo(ChatGPTPage.Place.connection, anchor: .top)
                AccessibilityNotification.Announcement(problem.failure.message).post()
            }
        }
        .onAppear { page.open() }
        .onDisappear { page.close() }
        .onChange(of: page.suggestion?.id) {
            if page.suggestion != nil { AccessibilityNotification.Announcement("Suggested reply ready").post() }
        }
        .mailPrompt("Remove this ChatGPT connection?", isPresented: $isRemoving, titleVisibility: .visible) {
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Remove connection", role: .destructive) { page.forget() }
        } message: {
            Text("Spoke signs out and deletes the connection from this Mac. Do this before using a different ChatGPT account.")
        }
    }
}

private struct ConnectionSection: View {
    let page: ChatGPTPage
    let onRemove: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let state = page.state {
                if let identity = state.identity { row(identity, state.status) }
                if state.status == .unavailable { reasons(state.unavailable) }
                if let text = text(for: state) { paragraph(text) }
                if state.revocation == "unconfirmed" {
                    ComposerNotice(symbol: "exclamationmark.triangle", text: "The sign-in is gone from this Mac, but OpenAI didn’t confirm that it ended. Check the connected apps in ChatGPT’s settings.", isProblem: true)
                }
                if state.status == .ready, let signIn = state.signIn, signIn.phase == .completed, signIn.showPlanWelcome {
                    ComposerNotice(symbol: "checkmark.circle", text: "You’re using your ChatGPT plan") {
                        Button("Got it", action: page.cancelSignIn)
                    }
                }
                actions(state)
            } else if page.step == .loading || page.problem == nil {
                Working("Checking the connection…")
            } else {
                Button("Check again", action: page.reload)
            }
            Trouble(page: page, place: .connection)
        }
    }

    private func row(_ identity: ChatGPT.Identity, _ status: ChatGPT.State.Status) -> some View {
        HStack(spacing: 12) {
            Image(systemName: "person.crop.circle.fill")
                .font(.system(size: 32)).symbolRenderingMode(.hierarchical)
                .foregroundStyle(MailColor.muted).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: identity.label).fontWeight(.semibold)
                    .lineLimit(1).truncationMode(.middle).mailAddressLayout()
                if !identity.detail.isEmpty { note(identity.detail) }
            }
            .textSelection(.enabled)
            .help(Text(verbatim: identity.label))
            Spacer(minLength: 8)
            if page.step == .leaving {
                Working("Signing out…")
            } else if status == .ready || status == .signedOut || status == .planAccessMissing {
                Menu {
                    if status != .signedOut { Button("Sign out", action: page.signOut) }
                    Button("Remove connection…", role: .destructive, action: onRemove)
                } label: {
                    Image(systemName: "ellipsis").font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(MailColor.muted).frame(width: 28, height: 28).contentShape(Rectangle())
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
                .disabled(page.isBusy)
                .accessibilityLabel("ChatGPT account options").help("ChatGPT account options")
            }
        }
    }

    private func text(for state: ChatGPT.State) -> String? {
        switch state.status {
        case .notConnected: return nil
        case .signedOut: return "Sign in with the same ChatGPT account and workspace, or remove this connection to switch."
        case .planAccessMissing: return "Allow Spoke to use your ChatGPT plan to draft replies."
        case .locked: return state.error?.message ?? "Unlock the keychain to use this connection."
        case .unreadable: return state.error?.message ?? "Remove the unreadable sign-in before connecting again."
        case .unavailable, .ready: return nil
        }
    }

    @ViewBuilder private func reasons(_ unavailable: ChatGPT.State.Unavailable?) -> some View {
        if unavailable?.reason == "localOnly" {
            paragraph("This version of Spoke only supports local writing for this account.")
        } else if unavailable?.reason == "unsupportedPlatform" {
            paragraph("Spoke can’t store a ChatGPT sign-in on this Mac.")
        } else if page.problem == nil {
            paragraph("ChatGPT is unavailable.")
        }
    }

    @ViewBuilder private func actions(_ state: ChatGPT.State) -> some View {
        if page.step == .connecting {
            Working("Opening your browser…", stop: "Cancel", action: page.stop)
        } else if page.step == .cancelling && state.signIn?.isRunning == true {
            Working("Cancelling sign-in…")
        } else if state.signIn?.isRunning == true {
            Working("Waiting for browser sign-in…", stop: "Cancel", action: page.cancelSignIn)
        } else if page.needsSignIn {
            if page.isSigned {
                if page.account.allowsChatGPTPlan {
                    Text(verbatim: page.account.email).font(.headline)
                    paragraph("OpenAI processes the text you approve. Requests count toward your ChatGPT plan and may use credits. Don’t share children’s personal information.")
                    if page.account.isConnectedGmail {
                        paragraph("Before sharing Gmail text, turn off “Improve the model for everyone” in ChatGPT Data Controls.")
                    }
                    HStack(spacing: 16) {
                        Link("Spoke privacy", destination: HelpPages.privacy)
                        Link("OpenAI privacy", destination: URL(string: "https://openai.com/policies/privacy-policy/")!)
                    }.font(.callout)
                } else {
                    note("Requests use your ChatGPT plan.")
                }
                ContinueButton(page: page)
            } else {
                note("Use a signed build of Spoke with keychain access to sign in.")
            }
        } else {
            switch state.status {
            case .locked:
                if page.step == .unlocking {
                    Working("Unlocking…")
                } else {
                    Button("Unlock", action: page.unlock).disabled(page.isBusy)
                }
            case .unreadable:
                Button("Remove saved sign-in…", action: onRemove).disabled(page.isBusy)
            case .unavailable where (page.account.sample || page.account.allowsChatGPTPlan) && state.unavailable?.reason != "localOnly":
                if page.step == .loading {
                    Working("Checking the connection…")
                } else {
                    Button("Check again", action: page.reload).disabled(!page.canAsk(at: .connection))
                }
            default:
                EmptyView()
            }
        }
    }
}

private struct ModelSection: View {
    let page: ChatGPTPage

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                heading("Model")
                Spacer(minLength: 8)
                if let models = page.state?.models {
                    if models.isEmpty {
                        note("No models available")
                    } else {
                        Picker("Model", selection: Binding(get: { page.model }, set: page.selectModel)) {
                            ForEach(models) { Text(verbatim: $0.name).tag($0.slug) }
                        }.labelsHidden().frame(maxWidth: 230, alignment: .trailing)
                    }
                    Button(action: page.listModels) {
                        Image(systemName: "arrow.clockwise").frame(width: 24, height: 24)
                    }
                    .buttonStyle(QuietButton()).foregroundStyle(MailColor.muted)
                    .help("Refresh model list").accessibilityLabel("Refresh model list")
                } else if page.step != .listing {
                    Button("Show models", action: page.listModels)
                }
            }.disabled(!page.canAsk(at: .model))
            if page.step == .listing {
                Working("Getting models…", stop: "Stop", action: page.stop)
            } else if page.step == .checking {
                Working("Testing model…", stop: "Stop", action: page.stop)
            } else if let choice = page.choice {
                if choice.verified {
                    Label("Ready to use", systemImage: "checkmark.circle")
                        .font(.callout).foregroundStyle(MailColor.muted)
                        .help(choice.servedModel ?? choice.name)
                } else {
                    HStack(spacing: 14) {
                        note("No email is shared. The test uses one plan request and may use credits.")
                        Spacer(minLength: 0)
                        Button(page.modelIssue == nil ? "Test model" : "Test again", action: page.check)
                            .disabled(!page.canSpend(at: .model)).fixedSize()
                    }
                }
            }
            Trouble(page: page, place: .model, block: page.choice?.verified == false ? page.block : nil)
        }
    }
}

private struct ExampleSection: View {
    @Bindable var page: ChatGPTPage

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                heading("Example reply")
                Spacer(minLength: 8)
                note("Using ChatGPT plan")
                if page.block != .limitReached { ManageUsage(page: page).buttonStyle(.borderless) }
            }
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) {
                GridRow {
                    label("Message")
                    Picker("Message", selection: $page.example) {
                        ForEach(ChatGPT.Example.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().fixedSize()
                }
                GridRow {
                    label("Reply")
                    Picker("Reply", selection: $page.goal) {
                        ForEach(ChatGPT.Goal.allCases) { Text($0.title).tag($0) }
                    }.labelsHidden().fixedSize()
                }
            }.disabled(page.isBusy || page.unfinished != nil)

            if let text = page.unfinished {
                Working("Writing. This isn’t finished yet.", stop: "Stop", action: page.dropDraft)
                Text(verbatim: text).foregroundStyle(MailColor.secondary)
                    .fixedSize(horizontal: false, vertical: true).accessibilityLabel("Unfinished reply")
            } else if let preview = page.review {
                review(preview)
            } else {
                Button("Preview", action: page.preview).disabled(page.isBusy || page.choice?.verified != true)
                if let suggestion = page.suggestion { result(suggestion) }
            }
            Trouble(page: page, place: .example, block: page.block)
        }
    }

    @ViewBuilder private func review(_ preview: ChatGPT.Preview) -> some View {
        Text("Spoke will send exactly this, once.")
        RequestText(page: page, preview: preview)
        HStack(spacing: 12) {
            if preview.expiry > page.now {
                Button("Send to OpenAI") { page.approve(preview) }
                    .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                    .disabled(!page.canSpend(at: .example))
                Button("Don’t send", action: page.closeReview).disabled(page.isBusy)
                note("Valid until \(clock(preview.expiry)).")
            } else {
                Button("Preview again", action: page.preview).disabled(page.isBusy)
                note("This preview has expired.")
            }
        }
    }

    @ViewBuilder private func result(_ suggestion: ChatGPTPage.Suggestion) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text("Suggested reply to “\(suggestion.example.title)”").fontWeight(.medium)
            Spacer(minLength: 8)
            Button("Discard", action: page.dropDraft).buttonStyle(.borderless).disabled(page.isBusy)
        }.padding(.top, 4)
        TextEditor(text: Binding(get: { page.suggestion?.text ?? "" }, set: { page.suggestion?.text = $0 }))
            .font(.body).frame(height: 150).padding(6)
            .overlay { Rectangle().stroke(MailColor.line) }
            .accessibilityLabel("Suggested reply")
        note("You can edit it here. Spoke doesn’t save it, add it to a draft or send it.")
        if let sent = page.sent {
            DisclosureGroup("What was sent") { RequestText(page: page, preview: sent).padding(.top, 8) }
        }
    }
}

/// Everything in one request, word for word.
private struct RequestText: View {
    let page: ChatGPTPage
    let preview: ChatGPT.Preview

    var body: some View {
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) {
            row("To", preview.destination)
            if let identity = page.state?.identity { row("Account", identity.full) }
            row("Model", name)
            row("Cost", preview.cost.summary)
            row("Instructions", preview.instructions)
            row("Content", preview.input)
        }.textSelection(.enabled)
    }

    private var name: String {
        let name = page.state?.models?.first { $0.slug == preview.model }?.name
        return name.map { $0 == preview.model ? $0 : "\($0) (\(preview.model))" } ?? preview.model
    }

    private func row(_ title: String, _ text: String) -> some View {
        GridRow {
            label(title)
            Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct RequestsSection: View {
    let page: ChatGPTPage

    var body: some View {
        if let usage = page.state?.usage {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    heading("Usage")
                    Spacer()
                    if page.block != .limitReached {
                        ManageUsage(page: page).font(.callout).buttonStyle(.plain).foregroundStyle(MailColor.accent)
                    }
                }
                HStack(alignment: .center, spacing: 16) {
                    VStack(alignment: .leading, spacing: 5) {
                        note("\(requests(usage.requestsStarted)) since Spoke opened")
                        ProgressView(value: Double(min(usage.requestsStarted, page.limits.maxRequests)),
                                     total: Double(page.limits.maxRequests))
                            .tint(MailColor.accent).accessibilityLabel("Session usage")
                    }
                    Spacer(minLength: 4)
                    Stepper("Limit \(page.limits.maxRequests)", value: Binding(
                        get: { page.limits.maxRequests }, set: { page.setLimits(maxRequests: $0) }), in: 1...100)
                        .monospacedDigit().fixedSize().accessibilityLabel("Request limit")
                        .accessibilityValue(requests(page.limits.maxRequests))
                }
                Toggle(isOn: Binding(get: { page.limits.paused }, set: { page.setLimits(paused: $0) })) {
                    Text("Pause requests").frame(maxWidth: .infinity, alignment: .leading)
                }.toggleStyle(LayoutSwitch())
                Trouble(page: page, place: .requests)
            }
        }
    }
}

/// What went wrong at one place, or why requests are held, with the way out if there is one here.
private struct Trouble: View {
    let page: ChatGPTPage
    let place: ChatGPTPage.Place
    var block: ChatGPTPage.Block?

    private var failure: ChatGPT.Failure? { page.problem?.place == place ? page.problem?.failure : nil }

    private var text: String? {
        var reason = place == .model ? page.modelIssue : failure?.message
        var end = failure == nil ? nil : page.problem?.retryAt
        switch block {
        case .paused: reason = reason ?? "Requests are paused."
        case .capReached(let limit): reason = reason ?? "Spoke stopped after \(requests(limit)). Raise the limit to send more."
        case .limitReached: reason = reason ?? "ChatGPT usage limit reached."
        case .notEligible: reason = reason ?? "ChatGPT plan use is not available for this account."
        case .waiting(let date): reason = reason ?? "ChatGPT asked Spoke to wait."; end = date
        case nil: break
        }
        guard let reason else { return nil }
        guard let end, end > page.now else { return reason }
        return reason + (end.timeIntervalSince(page.now) < 60 ? " Try again in a moment." : " Try again after \(clock(end)).")
    }

    var body: some View {
        if let text {
            ComposerNotice(symbol: "exclamationmark.triangle", text: text, isProblem: true) {
                HStack(spacing: 12) {
                    if block == .paused {
                        Button("Resume") { page.setLimits(paused: false) }
                    } else if block == .limitReached {
                        Button("Allow requests again", action: page.resumeRequests)
                        ManageUsage(page: page).buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                    }
                }
            }
        }
    }
}

private struct Working: View {
    let text: String
    var stop: String?
    var action: () -> Void = {}

    init(_ text: String, stop: String? = nil, action: @escaping () -> Void = {}) {
        self.text = text
        self.stop = stop
        self.action = action
    }

    var body: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text(text)
            if let stop { Button(stop, action: action).padding(.leading, 4) }
        }
    }
}

private struct ManageUsage: View {
    let page: ChatGPTPage
    var body: some View {
        if let url = ChatGPT.page(page.state?.usage?.manageUrl, on: "chatgpt.com") {
            Link("Manage usage", destination: url)
        }
    }
}

/// OpenAI asks for this button wherever a sign-in starts. Its logo has to come from OpenAI.
private struct ContinueButton: View {
    let page: ChatGPTPage
    @State private var hovering = false
    var body: some View {
        Button("Continue with ChatGPT", action: page.connect)
            .buttonStyle(Inverse(hovering: hovering))
            .onHover { hovering = $0 }
            .help("Open ChatGPT sign-in in your browser")
            .disabled(page.step != nil || !page.canAsk(at: .connection))
    }

    private struct Inverse: ButtonStyle {
        @Environment(\.isEnabled) private var isEnabled
        let hovering: Bool
        func makeBody(configuration: Configuration) -> some View {
            configuration.label.fontWeight(.medium).foregroundStyle(MailColor.paper)
                .padding(.horizontal, 14).frame(height: 30)
                .background(Color(nsColor: .textColor), in: RoundedRectangle(cornerRadius: 6))
                .opacity(isEnabled ? (configuration.isPressed ? 0.75 : hovering ? 0.88 : 1) : 0.4)
        }
    }
}

private func heading(_ text: String) -> some View {
    Text(text).font(.headline).accessibilityAddTraits(.isHeader)
}
private func paragraph(_ text: String) -> some View {
    Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
}
private func note(_ text: String) -> some View {
    Text(verbatim: text).font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
}
private func label(_ text: String) -> some View {
    Text(text).foregroundStyle(MailColor.secondary).frame(width: 80, alignment: .leading)
}
private func requests(_ count: Int) -> String { count == 1 ? "1 request" : "\(count) requests" }
private func clock(_ date: Date) -> String {
    date.formatted(date: Calendar.current.isDateInToday(date) ? .omitted : .abbreviated, time: .shortened)
}
#endif
