import Foundation
import Observation

/// Writes with the model endpoint of one mailbox, one approved request at a time.
///
/// The user first sees exactly what a request contains and where it goes, then approves it, and
/// reviews the answer apart from the draft. The draft stays editable all along. Any change to it
/// ends a request and makes an answer unusable, so an answer can't replace text it wasn't made for.
/// Nothing here writes to the draft, saves it or sends mail.
@MainActor
@Observable
final class EndpointWriter {
    enum Step { case task, preparing, preview, requesting, review, checking }

    /// Why a request or a review ended. The notice adds what that means.
    private struct Ending: Error {
        let cause: String
        var isProblem = true
        /// Spoke stopped before the request could leave the device.
        var isUnsent = false

        static let stopped = Self(cause: "Stopped.", isProblem: false)
        static let edited = Self(cause: "Your message changed.")
        static let answered = Self(cause: "This conversation changed.")
        static let replaced = Self(cause: "The model provider changed.")
        static let expired = Self(cause: "Time ran out.")
    }

    let client: EndpointClient
    /// The draft on screen, or nil while nobody can edit it.
    private let draft: @MainActor () -> ComposeDraft?
    private let now: @MainActor () -> Date
    private let sleep: @MainActor (Duration) async throws -> Void

    private(set) var isOpen = false
    /// The endpoint in use, or nil if there is none.
    private(set) var route: Endpoint.Route?
    private(set) var usesPlan = false
    #if os(macOS)
    private(set) var planStatus: ChatGPT.State?
    var model = ""
    var planModels: [ChatGPT.Model] { planStatus?.models?.filter { $0.verified && !$0.slug.isEmpty } ?? [] }
    var planChoice: Endpoint.PlanChoice? {
        guard isLoaded, usesPlan, let state = planStatus, state.status == .ready,
              state.error == nil, state.signIn?.isRunning != true,
              let usage = state.usage, !usage.paused, usage.state == .ready,
              let identity = state.identity, !identity.tag.isEmpty, !identity.label.isEmpty,
              planModels.contains(where: { $0.slug == model }) else { return nil }
        return .init(model: model, tag: identity.tag)
    }
    #else
    private var planChoice: Endpoint.PlanChoice? { nil }
    #endif
    private(set) var isLoaded = false
    private(set) var step = Step.task
    private(set) var preview: Endpoint.Preview?
    private(set) var proposal: Endpoint.Proposal?
    /// The approved request behind `proposal`. Stays exactly as long, also when the answer is spent.
    private(set) var answered: Endpoint.Preview?
    /// How the engine divided the draft for the answer.
    private var split: DraftSplit?
    /// The answer can still be read and copied, but not added.
    private(set) var isSpent = false
    private(set) var notice: Endpoint.Notice?
    var action = SuggestionAction.write
    var instruction = ""
    /// Never outlives the one request it was given for.
    var consent = Endpoint.Consent()

    /// What the request was made for, until it ends.
    @ObservationIgnored private var basis: (draft: ComposeDraft, changes: Int)?
    @ObservationIgnored private var deadline: Date?
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var loading: Task<Void, Never>?
    @ObservationIgnored private var work: Task<Void, Never>?
    /// Goes up when something ends, so that whatever arrives for it later is ignored.
    @ObservationIgnored private var turn = 0

    init(client: EndpointClient, now: @escaping @MainActor () -> Date = { Date() },
         sleep: @escaping @MainActor (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
         draft: @escaping @MainActor () -> ComposeDraft?) {
        self.client = client
        self.now = now
        self.sleep = sleep
        self.draft = draft
    }

    var canAccept: Bool { step == .review && !isSpent }
    /// The user's part of the draft, which the answer can replace. What is below it stays.
    var ownText: String { split?.ownText ?? "" }

    // MARK: Opening and closing

    func open(plan: Bool = false) {
        guard !isOpen, !plan || client.account.allowsChatGPTPlan else { return }
        usesPlan = plan
        isOpen = true
        reload()
    }

    /// Reads the endpoint again, such as after its settings were on screen.
    func reload() {
        guard isOpen else { return }
        // An older problem may just have been solved there.
        if basis == nil, !isSpent { notice = nil }
        editorChanged()
        loading?.cancel()
        isLoaded = false
        loading = Task {
            do {
                #if os(macOS)
                if usesPlan {
                    let state = try await client.planStatus()
                    guard !Task.isCancelled else { return }
                    planStatus = state
                    if !planModels.contains(where: { $0.slug == model }) { model = planModels.first?.slug ?? "" }
                    isLoaded = true
                    if let usage = state.usage, usage.state == .waitUntil, let end = usage.waitUntil {
                        let delay = Date(timeIntervalSince1970: Double(end)).timeIntervalSince(now())
                        guard delay > 0 else { return }
                        try await sleep(.seconds(delay))
                        if !Task.isCancelled && step == .task { reload() }
                    }
                    return
                }
                #endif
                let selected = try await client.current()
                guard !Task.isCancelled else { return }
                route = selected
                isLoaded = true
            } catch {
                guard !Task.isCancelled else { return }
                isLoaded = false
                notice = .init(text: explain(error, during: .settings))
            }
        }
    }

    /// Ends whatever is open. The draft stays as it is.
    func close() {
        guard isOpen else { return }
        isOpen = false
        restart()
        loading?.cancel()
        isLoaded = false
        usesPlan = false
        route = nil
        #if os(macOS)
        planStatus = nil
        model = ""
        #endif
    }

    /// Goes back to the start, also without an answer that was here to review.
    func restart() {
        proposal = nil
        answered = nil
        split = nil
        end(nil)
        if usesPlan { reload() }
    }

    /// The draft changed, or nobody can edit it now. Each step also checks for itself.
    func editorChanged() {
        guard basis != nil else { return }
        do { try verify() } catch { fail(error) }
    }

    func conversationChanged() {
        if basis != nil { end(.answered) }
    }

    // MARK: Request

    /// Shows what a request would contain. Nothing leaves the device.
    func prepare() {
        guard isOpen, step == .task, let draft = draft() else { return }
        let choice = planChoice
        guard !usesPlan || choice != nil else { return }
        basis = (draft, client.changes)
        run(.preparing) { [self, action, instruction] turn in
            let preview = try await client.preview(draft, action, instruction, plan: choice)
            guard turn == self.turn else { return await client.cancel(preview.requestId) }
            self.preview = preview
            route = preview.route
            wait(until: preview.expiry)
            try verify()
            step = .preview
        }
    }

    /// Sends the request on screen, once. It consumes this review's approvals.
    func submit() {
        let given = consent
        guard step == .preview, let preview, client.approved(preview, given), let basis else { return }
        do { try verify() } catch { return fail(error) }
        consent = .init()
        wait(until: nil)
        run(.requesting) { [self] turn in
            let proposal = try await client.submit(preview, draft: basis.draft, consent: given)
            guard turn == self.turn else { return }
            wait(until: proposal.expiry)
            try verify()
            guard let split = DraftSplit(of: basis.draft.body, message: proposal.message, text: proposal.text) else {
                throw MailFailure(code: "conflict")
            }
            self.split = split
            self.proposal = proposal
            answered = preview
            step = .review
        }
    }

    /// Leaves the preview or gives up waiting.
    func stop() {
        switch step {
        case .preparing, .preview: end(nil)
        case .requesting: end(.stopped)
        case .task, .review, .checking: break
        }
    }

    // MARK: Review

    /// Has the engine check the answer against the draft again, and then hands over the new body.
    func accept(_ placement: SuggestionPlacement, apply: @escaping @MainActor (String) -> Void) {
        guard canAccept, let proposal, let split, let basis else { return }
        do { try verify() } catch { return fail(error) }
        run(.checking) { [self] turn in
            let checked = try await client.check(proposal, draft: basis.draft, body: split.body(placement))
            guard turn == self.turn else { return }
            try verify()
            // Nothing waits between this check and the edit, so no typing can be lost.
            close()
            apply(checked.body)
        }
    }

    // MARK: Steps

    private func run(_ next: Step, _ work: @escaping @MainActor (Int) async throws -> Void) {
        turn += 1
        let turn = turn
        step = next
        notice = nil
        self.work = Task {
            do { try await work(turn) } catch { if turn == self.turn { fail(error) } }
        }
    }

    /// Goes before and after everything that waits.
    private func verify() throws {
        guard let basis else { throw CancellationError() }
        if !usesPlan && client.changes != basis.changes { throw Ending.replaced }
        if draft() != basis.draft { throw Ending.edited }
        if let deadline, now() >= deadline { throw Ending.expired }
    }

    private func wait(until date: Date?) {
        timer?.cancel()
        deadline = date
        guard let date else { return }
        timer = Task {
            try? await sleep(.seconds(max(0, date.timeIntervalSince(now()))))
            if !Task.isCancelled { end(.expired) }
        }
    }

    private func explain(_ error: Error, during operation: Endpoint.Operation) -> String {
        if usesPlan {
            switch (error as? MailFailure)?.code {
            case "unauthorized": return "Sign in again in ChatGPT settings."
            case "denied": return "Check the model and usage limits in ChatGPT settings."
            case "rateLimited": return "ChatGPT’s usage limit was reached. Check usage before trying again."
            case "offline": return "Couldn’t reach OpenAI. Check your connection."
            case "unavailable" where operation == .settings: return "Couldn’t load ChatGPT settings."
            case "unavailable": return "This request is no longer available. Review a new request to try again."
            default: break
            }
        }
        return Endpoint.explain(error, during: operation)
    }

    private func fail(_ error: Error) {
        switch error {
        case let ending as Ending: end(ending)
        // Nothing here cancels a request without ending it first, so the engine did.
        case is CancellationError: end(.replaced)
        default:
            let operation: Endpoint.Operation = step == .requesting ? .submit : step == .checking ? .check : .preview
            // These come before the request does.
            let isUnsent = error is Endpoint.Failure || error is KeyVault.Failure
            end(Ending(cause: explain(error, during: operation), isUnsent: isUnsent))
        }
    }

    /// Ends the request in the engine as well. An answer that is already here stays readable.
    private func end(_ ending: Ending?) {
        let last = step
        turn += 1
        wait(until: nil)
        // Preparing a plan request can wait for the keychain.
        if last == .requesting || (usesPlan && last == .preparing) { work?.cancel() }
        if let id = preview?.requestId { Task { [client] in await client.cancel(id) } }
        basis = nil
        preview = nil
        consent = .init()
        isSpent = proposal != nil
        step = isSpent ? .review : .task
        notice = ending.map { ending in
            let effect: String?
            switch last {
            case .task, .preparing: effect = nil
            case .preview: effect = "Nothing was sent."
            case .requesting where ending.isUnsent: effect = "Nothing was sent."
            case .requesting: effect = "The server may already have the text, and charges can still apply."
            case .review, .checking: effect = "You can copy this suggestion, but Spoke can’t add it anymore."
            }
            return .init(text: [ending.cause, effect].compactMap { $0 }.joined(separator: " "), isProblem: ending.isProblem)
        }
    }
}
