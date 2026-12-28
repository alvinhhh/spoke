#if os(macOS)
import AppKit
import Observation

/// What the Mac side needs from the system. Tests replace it.
struct DeskHost {
    var watchNetworks: @MainActor (_ report: @escaping @MainActor (NetworkState) -> Void) -> @MainActor () -> Void = NetworkWatcher.watch
    var model = DeviceModel()
    /// Where paired phones look for this Mac. Says nothing about any phone.
    var savedAddress: @MainActor () -> String? = { UserDefaults.standard.string(forKey: "pairingAddress") }
    var saveAddress: @MainActor (String?) -> Void = { UserDefaults.standard.set($0, forKey: "pairingAddress") }
    /// Asks for attention without saying what for.
    var attract: @MainActor () -> Void = { if !NSApp.isActive { NSApp.requestUserAttention(.informationalRequest) } }
}

/// Lets the user's phones ask this Mac for text, while its window is open and in sight.
///
/// The user picks a network and says that they trust it before anything listens. Any change of
/// that network ends it. Each phone and each request then needs a decision of its own here. This
/// Mac adds none of its own mail to a request and keeps nothing of it.
@MainActor
@Observable
final class DeskPairing: PairingUser {
    enum Page { case loading, broken, off, ready }

    /// What the user is asked to trust.
    struct Offer: Equatable {
        let network: LocalNetwork
        let address: SocketAddress
        fileprivate let change: Int
    }

    enum Work: Equatable {
        /// The digits are being checked, and then the phone's user has to agree.
        case pairing(Pairing.PhonePrompt)
        case writing(Pairing.DraftPrompt)
        /// The text is on its way, so this can't be stopped any more.
        case returning(Pairing.DraftPrompt)
    }

    private enum Limit {
        /// How long the window can be out of sight.
        static let hidden: TimeInterval = 10
        /// How long to listen without anything happening.
        static let idle: TimeInterval = 3600
        static let writing = Duration.seconds(180)
        /// Polls without an answer.
        static let missed = 3
    }

    static let defaultPort = "48972"

    private(set) var page = Page.loading
    private(set) var isBusy = false
    private(set) var notice: Pairing.Notice?
    private(set) var devices = [Pairing.Device]()
    /// Where this Mac listens, or nil if it doesn't.
    private(set) var address: String?
    private(set) var networks = [LocalNetwork]()
    var choice: LocalNetwork.ID?
    var port = defaultPort
    /// Only once the usual port turned out not to work.
    private(set) var showsPort = false
    var offer: Offer?
    private(set) var invitation: Pairing.Invitation?
    private(set) var phones = [Pairing.PhonePrompt]()
    private(set) var drafts = [Pairing.DraftPrompt]()
    private(set) var work: Work?
    /// The digits that the user read on the phone.
    var code = ""
    private(set) var isModelChecked = false
    /// Why the model of this Mac can't write.
    private(set) var modelProblem: DeviceModelError?
    /// A removal that isn't known to be saved.
    private(set) var unsaved: Pairing.Device?
    /// Turning pairing off left something behind.
    private(set) var hasLeftovers = false

    private let center: PairingCenter
    var allowsSetup: Bool { center.allowsSetup }
    private let desk: DeskHost
    @ObservationIgnored private var visit: PairingCenter.Visit?
    @ObservationIgnored private var stopNetworks: (@MainActor () -> Void)?
    @ObservationIgnored private var network: NetworkState?
    @ObservationIgnored private var networkChange = 0
    /// Whether any part of the window can be seen. It may be covered, minimized or on another desktop.
    @ObservationIgnored var isInSight: @MainActor () -> Bool = { true }
    @ObservationIgnored private var hiddenSince: Date?
    @ObservationIgnored private var lastUse = Date.distantPast
    @ObservationIgnored private var action: Task<Void, Never>?
    @ObservationIgnored private var job: Task<Void, Never>?
    @ObservationIgnored private var watching: Task<Void, Never>?
    /// Goes up when everything open ends, so that whatever arrives for it later is ignored.
    @ObservationIgnored private var turn = 0
    /// Goes up with every decision, so that a poll from before it is ignored.
    @ObservationIgnored private var decisions = 0
    @ObservationIgnored private var missed = 0
    @ObservationIgnored private var declined = Set<String>()
    @ObservationIgnored private var hungUp = false
    /// The prompt on screen at the last poll, and the one that was there for a whole second.
    @ObservationIgnored private var seen: String?
    private var settled: String?

    init(center: PairingCenter, desk: DeskHost = DeskHost()) {
        self.center = center
        self.desk = desk
    }

    private var client: PairingClient { center.client }
    private var now: Date { center.host.now() }

    // MARK: What is on screen

    var chosen: LocalNetwork? { networks.first { $0.id == choice } }
    var canListen: Bool {
        allowsSetup && page == .ready && address == nil && !isBusy && isModelChecked && modelProblem == nil && target != nil
    }
    private var target: SocketAddress? {
        guard let chosen, let port = UInt16(port), port >= 1024 else { return nil }
        return SocketAddress(host: chosen.host, port: port)
    }
    /// The address that phones know, if this Mac would now use another one.
    var formerAddress: String? {
        guard !devices.isEmpty, let saved = desk.savedAddress(), let target, saved != target.text else { return nil }
        return saved
    }

    /// The one decision to make now. Others wait behind it.
    var prompt: Pairing.Prompt? {
        switch work {
        case .pairing(let prompt): return .phone(prompt)
        case .writing(let prompt), .returning(let prompt): return .draft(prompt)
        case nil: return phones.first.map(Pairing.Prompt.phone) ?? drafts.first.map(Pairing.Prompt.draft)
        }
    }
    var waiting: Int { max(0, Set(phones.map(\.id) + drafts.map(\.id)).union(prompt.map { [$0.id] } ?? []).count - 1) }
    /// A click that was meant for something else must not approve a request that just came in.
    var canAnswer: Bool { work == nil && modelProblem == nil && prompt != nil && prompt?.id == settled }
    private var digits: String { code.filter { $0.isASCII && $0.isNumber } }
    var canPair: Bool { work == nil && digits.count == 6 && !phones.isEmpty }

    // MARK: Opening and closing

    func open() {
        guard visit == nil else { return }
        visit = center.enter(self)
        if allowsSetup { stopNetworks = desk.watchNetworks { [weak self] in self?.networkChanged($0) } }
        load()
    }

    /// Stops listening as well.
    func close() {
        guard let visit else { return }
        self.visit = nil
        stopNetworks?()
        stopNetworks = nil
        endAll()
        visit.end()
    }

    func load() {
        endAll()
        page = .loading
        act(.open) { [self] check in
            var status = try await center.status()
            // Only the user starts a listener, on this page. This one was left behind.
            if status.address != nil { status = try await center.stopListening() }
            try check()
            show(status)
            if allowsSetup { try await checkModel(check) }
        }
    }

    func checkModelAgain() { act(.open) { [self] in try await checkModel($0) } }

    private func checkModel(_ check: () throws -> Void) async throws {
        let problem = await desk.model.unavailableReason
        try check()
        modelProblem = problem
        isModelChecked = true
    }

    func pairingPaused() {
        let wasListening = address != nil
        endAll()
        if wasListening { notice = .init(text: "Stopped listening while Spoke was out of sight.", isProblem: false) }
    }

    func pairingReturned() {
        let kept = notice
        load()
        notice = kept
    }

    func pairingChanged() { stopListening() }

    // MARK: Turning on and off

    func turnOn() {
        guard allowsSetup else { return }
        act(.enable) { [self] check in
            let status = try await center.enable()
            try check()
            show(status)
        }
    }

    /// Ends all access and erases every phone.
    func turnOff() {
        endAll()
        act(.open) { [self] check in
            let outcome = try await center.disable()
            if !outcome.status.enabled { desk.saveAddress(nil) }
            hasLeftovers = outcome.isUnsaved
            if !outcome.status.enabled { unsaved = nil }
            try check()
            show(outcome.status)
            notice = outcome.notice
        }
    }

    // MARK: Listening

    private func networkChanged(_ state: NetworkState) {
        guard state != network else { return }
        let saved = desk.savedAddress().flatMap(SocketAddress.init)
        // Phones look for the port that they know as well.
        if network == nil, let saved { port = String(saved.port) }
        network = state
        networkChange += 1
        networks = state.networks
        // The question on screen was about another network.
        offer = nil
        if chosen == nil { choice = (networks.first { $0.host == saved?.host } ?? networks.first)?.id }
        if address != nil { stopListening("Stopped listening because the network changed.") }
    }

    /// Asks whether the user trusts exactly this network.
    func askForTrust() {
        guard canListen, let chosen, let target else { return }
        notice = nil
        offer = Offer(network: chosen, address: target, change: networkChange)
    }

    /// The user trusts the network that they were asked about.
    func listen(_ offer: Offer) {
        self.offer = nil
        guard canListen else { return }
        act(.listen) { [self] check in
            guard offer.change == networkChange else { throw Pairing.Failure.networkChanged }
            do {
                let status = try await client.listen(on: offer.address.text, trusted: true)
                try check()
                // Anything but what the user agreed to has to end.
                guard offer.change == networkChange else { throw Pairing.Failure.networkChanged }
                guard status.address.flatMap(SocketAddress.init) == offer.address else { throw MailFailure(code: "address") }
                show(status)
                lastUse = now
                watch()
            } catch {
                // It may have started anyway.
                let status = try await center.stopListening()
                try check()
                show(status)
                if (error as? MailFailure)?.code == "offline" { showsPort = true }
                throw error
            }
        }
    }

    func stopListening() { stopListening(nil) }

    private func stopListening(_ reason: String?) {
        endAll()
        act(.listen) { [self] check in
            let status = try await center.stopListening()
            try check()
            show(status)
            if let reason { notice = .init(text: reason) }
        }
    }

    /// Looks once a second for whatever ends listening, and then for prompts.
    private func watch() {
        watching?.cancel()
        let awake = center.host.stayAwake()
        // Doesn't keep this alive, so it also ends when the window is just gone.
        watching = Task { [weak self, host = center.host] in
            while !Task.isCancelled, await self?.look() == true {
                do { try await host.sleep(.seconds(1)) } catch { break }
            }
            awake()
        }
    }

    private func look() async -> Bool {
        guard address != nil else { return false }
        hiddenSince = isInSight() ? nil : hiddenSince ?? now
        if let hiddenSince, now.timeIntervalSince(hiddenSince) >= Limit.hidden {
            stopListening("Stopped listening because this window was out of sight.")
            return false
        }
        if now.timeIntervalSince(lastUse) >= Limit.idle {
            stopListening("Stopped listening after an hour without use.")
            return false
        }
        if let invitation, now >= invitation.expiry {
            self.invitation = nil
            notice = .init(text: "The code expired. Show a new one.", isProblem: false)
        }
        let (turn, decisions) = (turn, decisions)
        do {
            let poll = try await client.poll()
            guard turn == self.turn else { return false }
            missed = 0
            if decisions == self.decisions { show(poll) }
        } catch {
            guard turn == self.turn else { return false }
            missed += 1
            if missed >= Limit.missed { stopListening("Stopped listening because of a problem. Start again.") }
        }
        return address != nil
    }

    // MARK: Phones

    /// Shows a new code. The one before it stops working.
    func showCode() {
        guard allowsSetup, address != nil, work == nil else { return }
        act(.invite) { [self] check in
            let invitation = try await client.invite()
            try check()
            self.invitation = invitation
            lastUse = now
        }
    }

    func hideCode() {
        invitation = nil
        Task { [client] in try? await client.cancelInvite() }
    }

    /// Pairs if these are the digits on that phone, and its user agrees as well.
    func pair(_ prompt: Pairing.PhonePrompt) {
        guard canPair, phones.contains(where: { $0.id == prompt.id }) else { return }
        let (typed, before) = (digits, devices)
        code = ""
        start(.pairing(prompt)) { [self] in
            var device: Pairing.Device?
            var problem: Error?
            do { device = try await client.approvePhone(prompt.id, code: typed) } catch {
                if ["code", "invalid"].contains((error as? MailFailure)?.code) {
                    // It still waits for the right digits.
                    return .init(text: Pairing.explain(error, during: .approvePhone))
                }
                problem = error
                device = await center.paired(since: before)
            }
            phones.removeAll { $0.id == prompt.id }
            if let device {
                joined(device)
                // The user can turn a phone away just too late.
                return problem == nil && !declined.contains(prompt.id)
                    ? .init(text: "Paired with \(device.title).", isProblem: false) : Pairing.pairedAnyway(device)
            }
            return problem.flatMap { $0 is CancellationError ? nil : .init(text: Pairing.explain($0, during: .approvePhone)) }
        }
    }

    private func joined(_ device: Pairing.Device) {
        // The engine gave the phone this address with the code.
        if let address { desk.saveAddress(address) }
        devices.removeAll { $0.id == device.id }
        devices.append(device)
        // Saving this pairing saved an earlier removal too.
        unsaved = nil
    }

    /// Ends all access of a phone at once, also for what it asked already.
    func remove(_ device: Pairing.Device) {
        decisions += 1
        act(.open) { [self] check in
            // Stays set if this page closes before the answer.
            unsaved = device
            let outcome = try await center.remove(device)
            if !outcome.isUnsaved { unsaved = nil }
            try check()
            decisions += 1
            devices = outcome.status.devices
            notice = outcome.notice ?? .init(text: "Removed \(device.title).", isProblem: false)
        }
    }

    // MARK: Requests

    /// Writes with the model of this Mac and returns the text, once.
    func answer(_ prompt: Pairing.DraftPrompt) {
        guard canAnswer, !prompt.writing, prompt.id == settled else { return }
        hungUp = false
        start(.writing(prompt)) { [self] in
            // A request can be started only once, so this comes first.
            if let problem = await desk.model.unavailableReason {
                modelProblem = problem
                return nil
            }
            do {
                let order = try await client.beginWriting(prompt.id)
                let text = try await write(order)
                try Task.checkCancellation()
                work = .returning(prompt)
                try await client.finishWriting(prompt.id, order, text: text)
                drafts.removeAll { $0.id == prompt.id }
                return .init(text: "Returned a reply to \(prompt.device.title).", isProblem: false)
            } catch {
                // Also if the request isn't listed any more, so that no phone keeps waiting. This
                // task may be cancelled, so it can't do that itself.
                await Task { [client] in try? await client.decline(prompt.id) }.value
                forget(prompt.id)
                if error is CancellationError, !hungUp { return .init(text: "Stopped. Nothing was returned.", isProblem: false) }
                return .init(text: hungUp ? "The phone stopped waiting." : Pairing.explain(error, during: .write))
            }
        }
    }

    /// Stops the model. The phone hears that this Mac declined.
    func stopWriting() { if case .writing = work { job?.cancel() } }

    /// Also ends an approval that waits for the phone.
    func decline(_ prompt: Pairing.Prompt) {
        code = ""
        forget(prompt.id)
        Task { [client] in try? await client.decline(prompt.id) }
    }

    private func forget(_ id: String) {
        decisions += 1
        declined.insert(id)
        phones.removeAll { $0.id == id }
        drafts.removeAll { $0.id == id }
    }

    private func write(_ order: Pairing.Order) async throws -> String {
        let writing = Task { [model = desk.model] in
            try await model.write(.init(instructions: order.instructions, prompt: order.prompt)) { _ in }
        }
        let limit = Task { [host = center.host] in
            try await host.sleep(Limit.writing)
            writing.cancel()
        }
        defer { limit.cancel() }
        do {
            return try await withTaskCancellationHandler { try await writing.value } onCancel: { writing.cancel() }
        } catch is CancellationError where !Task.isCancelled {
            throw MailFailure(code: "expired")
        }
    }

    // MARK: Steps

    private func show(_ status: Pairing.Status) {
        page = status.enabled ? .ready : .off
        devices = status.devices
        address = status.address
    }

    private func show(_ poll: Pairing.Poll) {
        guard poll.status.address != nil else { return stopListening("Stopped listening because the connection was lost.") }
        devices = poll.status.devices
        let known = Set(phones.map(\.id) + drafts.map(\.id) + [prompt?.id].compactMap { $0 })
        phones = poll.phones.filter { !declined.contains($0.id) }
        drafts = poll.drafts.filter { !declined.contains($0.id) }
        // A phone uses up the code by scanning it.
        if !phones.isEmpty { invitation = nil }
        if !Set(phones.map(\.id) + drafts.map(\.id)).isSubset(of: known) {
            lastUse = now
            desk.attract()
        }
        if case .writing(let prompt) = work, !drafts.contains(where: { $0.id == prompt.id }) {
            hungUp = true
            job?.cancel()
        }
        let current = prompt?.id
        if current != seen { code = "" }
        settled = current == seen ? current : nil
        seen = current
    }

    /// One short thing at a time. `check` goes after everything that waits.
    private func act(_ operation: Pairing.Operation,
                     _ work: @escaping @MainActor (_ check: () throws -> Void) async throws -> Void) {
        guard !isBusy else { return }
        isBusy = true
        notice = nil
        let turn = turn
        action = Task {
            var problem: Error?
            do {
                try await work { if turn != self.turn { throw CancellationError() } }
            } catch { problem = error }
            guard turn == self.turn else { return }
            isBusy = false
            guard let problem, !(problem is CancellationError) else { return }
            if page == .loading { page = .broken }
            notice = .init(text: Pairing.explain(problem, during: operation))
        }
    }

    /// The one decision that is being carried out.
    private func start(_ next: Work, _ carryOut: @escaping @MainActor () async -> Pairing.Notice?) {
        decisions += 1
        lastUse = now
        work = next
        notice = nil
        let turn = turn
        job = Task {
            let result = await carryOut()
            guard turn == self.turn else { return }
            decisions += 1
            lastUse = now
            work = nil
            if let result { notice = result }
        }
    }

    /// Drops every prompt, code and request from the screen and from memory.
    private func endAll() {
        turn += 1
        for task in [action, job, watching] { task?.cancel() }
        isBusy = false
        notice = nil
        address = nil
        offer = nil
        invitation = nil
        phones = []
        drafts = []
        work = nil
        code = ""
        missed = 0
        hiddenSince = nil
        declined = []
        seen = nil
        settled = nil
    }
}

extension Pairing.Prompt: Identifiable {
    var id: String {
        switch self {
        case .phone(let prompt): return prompt.id
        case .desktop(let prompt): return prompt.id
        case .draft(let prompt): return prompt.id
        }
    }
}
#endif
