import Foundation
import Observation

/// Pairs this phone with the user's computer, and says which mailboxes may ask it for text.
///
/// Pairing needs a code from the computer's own screen, the user's approval here and six digits
/// typed there. Allowing a mailbox is a separate choice and starts out off.
@MainActor
@Observable
final class PhonePairing: PairingUser {
    enum Page: Equatable {
        case loading, broken, off, ready, scanning
        /// Reaching the computer that showed the code.
        case connecting
        /// The user has to agree to this computer. Its digits stay on screen until it's done.
        case confirm(Pairing.DesktopPrompt)
    }

    enum Camera { case allowed, denied, missing }

    private(set) var page = Page.loading
    private(set) var isBusy = false
    private(set) var notice: Pairing.Notice?
    private(set) var computer: Pairing.Device?
    private(set) var isChecking = false
    /// How the last contact with the computer went, or nil if that isn't known.
    private(set) var reachability: Pairing.Reachability?
    /// The user agreed, and the digits have to be typed on the computer now.
    private(set) var isApproving = false
    /// The user can change this in Settings.
    private(set) var isCameraDenied = false
    let mailboxes: [MailAccount]
    /// The user's choice for each mailbox, once it is known.
    private(set) var allowed = [String: Bool]()
    /// A removal that isn't known to be saved.
    private(set) var unsaved: Pairing.Device?
    /// Turning pairing off left something behind.
    private(set) var hasLeftovers = false
    /// The computer couldn't be reached, but the code still works. Only ever in memory.
    private var scanned: String?

    private let center: PairingCenter
    var allowsSetup: Bool { center.allowsSetup && !mailboxes.isEmpty }
    private let camera: @MainActor () async -> Camera
    @ObservationIgnored private var visit: PairingCenter.Visit?
    @ObservationIgnored private var action: Task<Void, Never>?
    @ObservationIgnored private var job: Task<Void, Never>?
    @ObservationIgnored private var checking: Task<Void, Never>?
    /// Goes up when everything open ends, so that whatever arrives for it later is ignored.
    @ObservationIgnored private var turn = 0

    init(center: PairingCenter, accounts: [MailAccount], camera: @escaping @MainActor () async -> Camera) {
        self.center = center
        self.camera = camera
        mailboxes = accounts.filter { !Endpoint.localOnly($0) }
    }

    private var client: PairingClient { center.client }
    var canTryAgain: Bool { page == .ready && scanned != nil && !isBusy }

    // MARK: Opening and closing

    func open() {
        guard visit == nil else { return }
        visit = center.enter(self)
        load()
    }

    /// Hangs up on a computer that was still waiting.
    func close() {
        guard let visit else { return }
        self.visit = nil
        endAll()
        visit.end()
    }

    func load() {
        endAll()
        page = .loading
        act(.open) { [self] check in
            let status = try await center.status()
            try check()
            show(status)
            try await readMailboxes(check)
        }
    }

    func pairingPaused() {
        let wasPairing = switch page {
        case .connecting, .confirm: true
        default: false
        }
        endAll()
        if wasPairing { notice = .init(text: "Pairing stopped because you left Spoke. Scan a new code.", isProblem: false) }
    }

    func pairingReturned() {
        let kept = notice
        load()
        notice = kept
    }

    func pairingChanged() { load() }

    // MARK: Turning on and off

    func turnOn() {
        guard allowsSetup else { return }
        act(.enable) { [self] check in
            let status = try await center.enable()
            try check()
            show(status)
            try await readMailboxes(check)
        }
    }

    /// Ends all access, and erases the computer and every mailbox's choice.
    func turnOff() {
        endAll()
        act(.open) { [self] check in
            let outcome = try await center.disable()
            hasLeftovers = outcome.isUnsaved
            if !outcome.status.enabled { unsaved = nil }
            center.changed(by: self)
            try check()
            show(outcome.status)
            notice = outcome.notice
        }
    }

    // MARK: Computer

    /// Asks for the camera only now, when the user wants to use it.
    func scan() {
        guard allowsSetup, page == .ready else { return }
        act(.scan) { [self] check in
            let access = await camera()
            try check()
            switch access {
            case .allowed: page = .scanning
            case .denied:
                isCameraDenied = true
                notice = .init(text: "Allow the camera for Spoke in Settings to scan a code.")
            case .missing: notice = .init(text: "Scanning a code needs a camera.")
            }
        }
    }

    /// Takes the text of a code just as the camera read it. It goes to the engine and nowhere else.
    func found(_ text: String) { if page == .scanning { connect(text) } }

    /// Uses the last code again, which reached nobody.
    func tryAgain() { if canTryAgain, let scanned { connect(scanned) } }

    private func connect(_ text: String) {
        page = .connecting
        notice = nil
        scanned = nil
        let turn = turn
        job = Task {
            do {
                // The engine takes one at a time.
                await hangUp()
                try Task.checkCancellation()
                let prompt = try await client.scan(text)
                guard turn == self.turn else { return decline(prompt.id) }
                page = .confirm(prompt)
                await watch(prompt)
            } catch {
                // A scan that ends can leave its connection behind.
                await hangUp()
                guard turn == self.turn else { return }
                page = .ready
                if error is CancellationError { return }
                if (error as? MailFailure)?.code == "offline" { scanned = text }
                notice = .init(text: Pairing.explain(error, during: .scan))
            }
        }
    }

    /// Notices when the computer gives up before the user agreed.
    private func watch(_ prompt: Pairing.DesktopPrompt) async {
        let turn = turn
        while (try? await center.host.sleep(.seconds(1))) != nil, turn == self.turn, !isApproving {
            guard let poll = try? await client.poll(), turn == self.turn, !isApproving else { continue }
            guard page == .confirm(prompt), !poll.desktops.contains(where: { $0.id == prompt.id }) else { continue }
            page = .ready
            notice = .init(text: "Your computer ended this. Scan a new code.")
            return
        }
    }

    /// The user agrees to this computer. This waits until the digits are typed there.
    func confirm(_ prompt: Pairing.DesktopPrompt) {
        guard page == .confirm(prompt), !isApproving else { return }
        isApproving = true
        notice = nil
        let (turn, before) = (turn, [computer].compactMap { $0 })
        // Locking the phone would end the wait.
        let awake = center.host.stayAwake()
        job?.cancel()
        job = Task {
            var device: Pairing.Device?
            var problem: Error?
            do { device = try await client.approveDesktop(prompt.id) } catch {
                problem = error
                device = await center.paired(since: before)
            }
            awake()
            // A replacement clears grants before the computer confirms the code.
            // A failed exchange can leave the old computer paired without access.
            center.changed(by: self)
            guard turn == self.turn else { return }
            allowed = [:]
            try? await readMailboxes { [self] in
                if turn != self.turn { throw CancellationError() }
            }
            guard turn == self.turn else { return }
            isApproving = false
            page = .ready
            if let device {
                computer = device
                // Saving this pairing saved an earlier removal too.
                unsaved = nil
                reachability = .online
                notice = problem == nil
                    ? .init(text: "Paired with \(device.title).", isProblem: false) : Pairing.pairedAnyway(device)
            } else if let problem, !(problem is CancellationError) {
                notice = .init(text: Pairing.explain(problem, during: .approveDesktop))
            }
        }
    }

    /// Leaves the camera, stops connecting, or turns the computer away.
    func cancel() {
        switch page {
        case .scanning: page = .ready
        case .connecting: job?.cancel()
        // How it ended is known only once the engine has answered.
        case .confirm where isApproving: job?.cancel()
        case .confirm(let prompt):
            job?.cancel()
            page = .ready
            decline(prompt.id)
        case .loading, .broken, .off, .ready: break
        }
    }

    func checkConnection() {
        guard allowsSetup, page == .ready, computer != nil, !isChecking else { return }
        isChecking = true
        let turn = turn
        checking = Task {
            let result = try? await client.reachability()
            let status = try? await center.status()
            guard turn == self.turn else { return }
            isChecking = false
            reachability = result
            if let status { computer = status.devices.first }
        }
    }

    func remove(_ device: Pairing.Device) {
        act(.open) { [self] check in
            // Stays set if this page closes before the answer.
            unsaved = device
            let outcome = try await center.remove(device)
            if !outcome.isUnsaved { unsaved = nil }
            center.changed(by: self)
            try check()
            computer = outcome.status.devices.first
            if computer == nil { allowed = [:] }
            reachability = nil
            notice = outcome.notice ?? .init(text: "Removed \(device.title).", isProblem: false)
        }
    }

    // MARK: Mailboxes

    /// Lets a mailbox ask the computer, or takes that back and ends what it has open.
    func allow(_ isAllowed: Bool, _ account: MailAccount) {
        guard !isAllowed || (allowsSetup && mailboxes.contains(account)) else { return }
        let deviceId = computer?.id
        act(.allow) { [self] check in
            var problem: Error?
            do { try await center.allow(isAllowed, account.id, deviceId: deviceId) } catch { problem = error }
            center.changed(by: self)
            let choice = problem == nil ? isAllowed : try? await center.isAllowed(account.id)
            try check()
            allowed[account.id] = choice
            if let problem { throw problem }
        }
    }

    private func readMailboxes(_ check: () throws -> Void) async throws {
        guard page == .ready || isApproving else { return }
        for account in mailboxes {
            // One that can't be read stays unknown, which counts as off.
            let choice = try? await center.isAllowed(account.id)
            try check()
            allowed[account.id] = choice
        }
    }

    // MARK: Steps

    private func show(_ status: Pairing.Status) {
        page = status.enabled ? .ready : .off
        computer = status.devices.first
        if !status.enabled { allowed = [:] }
        checkConnection()
    }

    // Both work from a cancelled task as well, which could no longer call the engine itself.

    private func decline(_ id: String) { Task { [client] in try? await client.decline(id) } }

    /// Ends every connection to a computer that isn't paired yet.
    private func hangUp() async {
        await Task { [client] in
            for prompt in (try? await client.poll())?.desktops ?? [] { try? await client.decline(prompt.id) }
        }.value
    }

    /// One short thing at a time. `check` goes after everything that waits.
    private func act(_ operation: Pairing.Operation,
                     _ work: @escaping @MainActor (_ check: () throws -> Void) async throws -> Void) {
        guard !isBusy else { return }
        isBusy = true
        notice = nil
        isCameraDenied = false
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

    /// Drops the code and every prompt from the screen and from memory.
    private func endAll() {
        turn += 1
        for task in [action, job, checking] { task?.cancel() }
        if case .confirm(let prompt) = page, !isApproving { decline(prompt.id) }
        switch page {
        case .scanning, .connecting, .confirm: page = .ready
        case .loading, .broken, .off, .ready: break
        }
        isBusy = false
        isApproving = false
        isChecking = false
        isCameraDenied = false
        notice = nil
        scanned = nil
        reachability = nil
    }
}
