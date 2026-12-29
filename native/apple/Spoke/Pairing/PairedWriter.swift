import Foundation
import Observation

/// Has the paired computer write a reply, one approved request at a time.
///
/// First the user lets this mailbox ask at all. Then they see everything that a request holds and
/// which computer gets it, approve exactly that, and review the text apart from the draft. The
/// draft stays editable all along. Any change to it ends the request, so text can't replace
/// something it wasn't made for. Nothing here writes to the draft or sends mail.
@MainActor
@Observable
final class PairedWriter: PairingUser {
    /// What letting a mailbox ask means. Goes wherever the user can turn that on.
    static let disclosure = "When you ask for a reply, Spoke sends your instructions and text from the open conversation to your paired computer. You see and approve each request first."

    enum Access {
        case loading, broken
        /// Pairing is off, or there is no computer.
        case unpaired
        /// The user didn't let this mailbox ask.
        case off
        case on
    }

    enum Step { case task, preparing, preview, sending, review, adding }

    /// Why a request or a review ended. The notice adds what that means.
    private struct Ending: Error {
        let cause: String
        var isProblem = true
        /// The computer may have the text although nothing came back.
        var isUnclear = true

        static let stopped = Self(cause: "Stopped.", isProblem: false)
        static let left = Self(cause: "Stopped because you left Spoke.", isProblem: false)
        static let edited = Self(cause: "Your message changed.")
        static let answered = Self(cause: "This conversation changed.")
        static let replaced = Self(cause: "Your paired computer or its access changed.")
        static let expired = Self(cause: "Time ran out.")
    }

    let account: MailAccount
    let center: PairingCenter
    private let save: @MainActor () async throws -> Void
    /// The draft on screen, or nil while nobody can edit it.
    private let draft: @MainActor () -> ComposeDraft?

    private(set) var isOpen = false
    private(set) var access = Access.loading
    private(set) var computer: Pairing.Device?
    private(set) var isChecking = false
    /// How the last contact with the computer went, or nil if that isn't known.
    private(set) var reachability: Pairing.Reachability?
    /// The choice for this mailbox is being saved.
    private(set) var isChoosing = false
    private(set) var step = Step.task
    private(set) var preview: Pairing.Preview?
    private(set) var proposal: Pairing.Proposal?
    /// Stays with the answer even if the user pairs another computer before closing the review.
    private(set) var answeredBy: Pairing.Device?
    /// The user's part of the draft, which the text can replace. What is below it stays.
    private(set) var ownText = ""
    /// The messages that the text was made from.
    private(set) var sources = [MailMessage]()
    /// The text can still be read and copied, but not added.
    private(set) var isSpent = false
    private(set) var notice: Pairing.Notice?
    var instruction = ""
    /// The suggested text, with the user's own changes to it.
    var text = ""

    /// What the request was made for, until it ends.
    @ObservationIgnored private var basis: ComposeDraft?
    @ObservationIgnored private var handle: String?
    /// The request went out, or could have.
    @ObservationIgnored private var hasLeft = false
    @ObservationIgnored private var deadline: Date?
    @ObservationIgnored private var visit: PairingCenter.Visit?
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private var loading: Task<Void, Never>?
    @ObservationIgnored private var checking: Task<Void, Never>?
    @ObservationIgnored private var work: Task<Void, Never>?
    /// Goes up when something ends, so that whatever arrives for it later is ignored.
    @ObservationIgnored private var turn = 0

    /// `save` has to finish saving the draft, or throw.
    init(account: MailAccount, center: PairingCenter, save: @escaping @MainActor () async throws -> Void,
         draft: @escaping @MainActor () -> ComposeDraft?) {
        self.account = account
        self.center = center
        self.save = save
        self.draft = draft
    }

    private var client: PairingClient { center.client }

    var isTooLong: Bool { instruction.utf8.count > Pairing.maximumInstruction }
    var canPrepare: Bool { access == .on && step == .task && !isChoosing && !isTooLong }
    var canSend: Bool { step == .preview && !isChecking && reachability == .online }
    var canAccept: Bool { step == .review && !isSpent && !text.allSatisfy(\.isWhitespace) }
    /// Text that only exists here.
    var hasOwnEdits: Bool { proposal.map { $0.message != text } ?? false }

    // MARK: Opening and closing

    func open() {
        guard !isOpen else { return }
        isOpen = true
        notice = nil
        visit = center.enter(self)
        reload()
    }

    /// Ends whatever is open. The draft stays as it is.
    func close() {
        guard isOpen else { return }
        isOpen = false
        restart()
        loading?.cancel()
        checking?.cancel()
        access = .loading
        computer = nil
        reachability = nil
        isChecking = false
        visit?.end()
        visit = nil
    }

    /// Reads again who is paired and what this mailbox may do, such as after a visit to the settings.
    func reload() {
        guard isOpen else { return }
        loading?.cancel()
        loading = Task {
            do {
                let device = try await center.status().devices.first
                let isAllowed = device == nil ? false : try await center.isAllowed(account.id)
                guard !Task.isCancelled else { return }
                computer = device
                access = device == nil ? .unpaired : isAllowed ? .on : .off
                if basis != nil, access != .on { end(.replaced) }
                checkConnection()
            } catch {
                guard !Task.isCancelled, !(error is CancellationError) else { return }
                access = .broken
                notice = .init(text: Pairing.explain(error, during: .open))
            }
        }
    }

    /// Goes back to the start, also without text that was here to review.
    func restart() {
        proposal = nil
        answeredBy = nil
        ownText = ""
        sources = []
        text = ""
        end(nil)
    }

    func checkConnection() {
        guard isOpen, access == .on, !isChecking else { return }
        isChecking = true
        checking = Task {
            let result = try? await client.reachability()
            guard !Task.isCancelled else { return }
            isChecking = false
            reachability = result
        }
    }

    func pairingPaused() { if basis != nil { end(.left) } }
    func pairingReturned() { reload() }
    func pairingChanged() { reload() }

    /// The draft changed, or nobody can edit it now. Each step also checks for itself.
    func editorChanged() {
        guard basis != nil else { return }
        do { try verify() } catch { fail(error) }
    }

    func conversationChanged() { if basis != nil { end(.answered) } }

    // MARK: Mailbox

    /// Lets this mailbox ask at all. Each request still needs its own approval.
    func allow() { choose(true) }

    /// Takes that back, and ends whatever is open.
    func turnOff() {
        restart()
        choose(false)
    }

    private func choose(_ isAllowed: Bool) {
        guard isOpen, !isChoosing else { return }
        let deviceId = computer?.id
        isChoosing = true
        notice = nil
        Task {
            var problem: Error?
            do { try await center.allow(isAllowed, account.id, deviceId: deviceId) } catch { problem = error }
            isChoosing = false
            center.changed(by: self)
            guard isOpen else { return }
            if let problem { notice = .init(text: Pairing.explain(problem, during: .allow)) }
            // The engine knows what it saved, also after a failure.
            reload()
        }
    }

    // MARK: Request

    /// Shows everything that a request would hold. Nothing leaves the phone.
    func prepare() {
        guard isOpen, canPrepare, let draft = draft() else { return }
        basis = draft
        run(.preparing) { [self, instruction] turn in
            // The engine compares the draft with its saved copy.
            do { try await save() } catch {
                try verify()
                throw Ending(cause: "Couldn’t save your message. Try again.")
            }
            guard turn == self.turn else { return }
            try verify()
            let preview = try await client.prepare(draft, instruction: instruction)
            guard turn == self.turn else { return dismiss(preview.requestId) }
            handle = preview.requestId
            self.preview = preview
            wait(until: preview.expiry)
            try verify()
            step = .preview
            checkConnection()
        }
    }

    /// Sends the request that the user was shown, once.
    func send(_ shown: Pairing.Preview) {
        guard canSend, shown == preview, let basis else { return }
        do { try verify() } catch { return fail(error) }
        run(.sending) { [self] turn in
            // Locking the phone would end the wait.
            let awake = center.host.stayAwake()
            defer { awake() }
            let approval = try await client.approve(shown, draft: basis)
            guard turn == self.turn else { return }
            try verify()
            hasLeft = true
            let proposal = try await client.send(approval, draft: basis)
            guard turn == self.turn else { return }
            let sources = try await client.sources(of: proposal, draft: basis)
            guard turn == self.turn else { return }
            try verify()
            ownText = Self.withoutTrailingSpace(basis.body.dropLast(proposal.kept.count))
            self.sources = sources
            self.proposal = proposal
            answeredBy = shown.device
            text = proposal.message
            wait(until: proposal.expiry)
            step = .review
        }
    }

    /// Leaves the preview or gives up waiting.
    func stop() {
        switch step {
        case .preparing, .preview: end(nil)
        case .sending: end(.stopped)
        case .task, .review, .adding: break
        }
    }

    // MARK: Review

    /// Has the engine check the draft again and put the text into it, and then hands over the new body.
    func accept(_ placement: SuggestionPlacement, apply: @escaping @MainActor (String) -> Void) {
        guard canAccept, let proposal, let basis else { return }
        do { try verify() } catch { return fail(error) }
        let message = placement == .replaceMessage || ownText.isEmpty ? text : ownText + "\n\n" + text
        run(.adding) { [self] turn in
            let revised = try await client.apply(proposal, draft: basis, message: Self.withoutTrailingSpace(message[...]))
            guard turn == self.turn else { return }
            try verify()
            // Nothing waits between this check and the edit, so no typing can be lost.
            close()
            apply(revised.body)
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
        if draft() != basis { throw Ending.edited }
        if let deadline, center.host.now() >= deadline { throw Ending.expired }
    }

    private func wait(until date: Date?) {
        timer?.cancel()
        deadline = date
        guard let date else { return }
        timer = Task {
            try? await center.host.sleep(.seconds(max(0, date.timeIntervalSince(center.host.now()))))
            if !Task.isCancelled { end(.expired) }
        }
    }

    private func fail(_ error: Error) {
        switch error {
        case let ending as Ending: end(ending)
        // Nothing here cancels a request without ending it first, so the engine did.
        case is CancellationError: end(.replaced)
        default:
            let operation: Pairing.Operation = step == .sending ? .send : step == .adding ? .apply : .prepare
            let isUnclear = (error as? MailFailure)?.code == "offline"
            end(Ending(cause: Pairing.explain(error, during: operation), isUnclear: isUnclear))
        }
        // The computer may be gone, or this mailbox turned off somewhere else.
        reload()
    }

    /// Ends the request in the engine as well, which hangs up on the computer. Text that is already
    /// here stays readable.
    private func end(_ ending: Ending?) {
        let last = step
        turn += 1
        wait(until: nil)
        if last == .sending { work?.cancel() }
        if let handle { dismiss(handle) }
        handle = nil
        basis = nil
        preview = nil
        isSpent = proposal != nil
        step = isSpent ? .review : .task
        notice = ending.map { ending in
            let effect: String?
            switch last {
            case .task, .preparing: effect = nil
            case .preview: effect = "Nothing was sent."
            case .sending: effect = !hasLeft ? "Nothing was sent." : ending.isUnclear ? "Your computer may already have the text." : nil
            case .review, .adding: effect = "You can copy this text, but Spoke can’t add it any more."
            }
            return .init(text: [ending.cause, effect].compactMap { $0 }.joined(separator: " "), isProblem: ending.isProblem)
        }
        hasLeft = false
    }

    private func dismiss(_ handle: String) {
        Task { [client, account] in try? await client.dismiss(handle, accountId: account.id) }
    }

    private static func withoutTrailingSpace(_ text: Substring) -> String {
        String(text.lastIndex { !$0.isWhitespace }.map { text[...$0] } ?? "")
    }
}
