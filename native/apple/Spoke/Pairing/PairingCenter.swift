import Foundation
#if os(macOS)
import AppKit
#else
import UIKit
#endif

/// What pairing needs from the system. Tests replace it.
struct PairingHost {
    var now: @MainActor () -> Date = { Date() }
    var sleep: @MainActor (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    /// Reports when the user leaves Spoke and when they are back, until the result is called.
    var watchApp: @MainActor (_ report: @escaping @MainActor (_ isAway: Bool) -> Void) -> @MainActor () -> Void = watchSystem
    /// Keeps the device from sleeping by itself while the user waits. The result ends that.
    var stayAwake: @MainActor () -> @MainActor () -> Void = holdAwake
    /// Gives Spoke time to finish something after the user left. The result ends that.
    var keepRunning: @MainActor () -> @MainActor () -> Void = holdBackground
}

/// Something on screen that uses pairing.
@MainActor
protocol PairingUser: AnyObject {
    /// Pairing is paused. Every prompt, code and request is gone, so none may stay on screen.
    func pairingPaused()
    /// The user is back after a pause. Nothing starts again by itself.
    func pairingReturned()
    /// Something else in Spoke changed who is paired or which mailbox may share.
    func pairingChanged()
}

/// The one owner of the engine's pairing session.
///
/// The session is open only while something on screen uses it and the user is in Spoke. Nothing
/// listens, waits or holds a code outside of that.
@MainActor
final class PairingCenter {
    /// Lasts as long as something uses pairing. Letting go of it counts as leaving, so nothing can
    /// keep listening behind a view that is gone.
    @MainActor
    final class Visit {
        private let id: UUID
        private weak var center: PairingCenter?

        fileprivate init(_ id: UUID, _ center: PairingCenter) {
            self.id = id
            self.center = center
        }

        func end() { center?.leave(id) }

        deinit { Task { @MainActor [id, center] in center?.leave(id) } }
    }

    /// How things are after a change. Comes from the engine, whether or not the change failed.
    struct Outcome {
        let status: Pairing.Status
        /// Why the change isn't done, or nil if it is.
        var notice: Pairing.Notice?
        /// It applies already, but has to be repeated to be saved.
        var isUnsaved = false
    }

    private struct Entry { weak var user: (any PairingUser)? }

    let allowsSetup: Bool
    let client: PairingClient
    let host: PairingHost
    private var entries = [UUID: Entry]()
    private var isAway = false
    private var isInUse: Bool { !isAway && !entries.isEmpty }
    private var stopWatching: (@MainActor () -> Void)?
    private var last: Task<Void, Never>?

    init(engine: any AccountEngine, host: PairingHost = PairingHost(), allowsSetup: Bool = true) {
        self.allowsSetup = allowsSetup
        client = PairingClient(engine: engine)
        self.host = host
    }

    // MARK: Who uses it

    // Older installations may still need to revoke a pairing. Checking the
    // saved status never enables pairing or starts a listener.
    static var supportsSetup: Bool {
        #if os(macOS)
        #if arch(arm64)
        if #available(macOS 26, *) { return true }
        #endif
        return false
        #else
        return true
        #endif
    }

    func shouldShowSettings(canPair: Bool) async -> Bool {
        if allowsSetup && canPair { return true }
        let visit = enter(nil)
        defer { visit.end() }
        // If status fails, keep the recovery and removal controls reachable.
        do { return try await status().enabled }
        catch { return !Task.isCancelled }
    }

    func enter(_ user: (any PairingUser)?) -> Visit {
        let id = UUID()
        entries[id] = Entry(user: user)
        if stopWatching == nil {
            stopWatching = host.watchApp { [weak self] in self?.appChanged(isAway: $0) }
        }
        return Visit(id, self)
    }

    private func leave(_ id: UUID) {
        guard entries.removeValue(forKey: id) != nil, entries.isEmpty else { return }
        stopWatching?()
        stopWatching = nil
        isAway = false
        pauseSoon()
    }

    /// For changes that the engine already made.
    func changed(by user: any PairingUser) {
        for case let other? in entries.values.map(\.user) where other !== user { other.pairingChanged() }
    }

    private func appChanged(isAway: Bool) {
        guard isAway != self.isAway else { return }
        self.isAway = isAway
        let users = entries.values.compactMap(\.user)
        if isAway {
            users.forEach { $0.pairingPaused() }
            pauseSoon()
        } else {
            users.forEach { $0.pairingReturned() }
        }
    }

    // MARK: The session

    /// Opens the session if pairing is on. This never starts to listen.
    func status() async throws -> Pairing.Status { try await inOrder { [self] in try await readStatus() } }

    private func readStatus() async throws -> Pairing.Status {
        guard isInUse else { throw CancellationError() }
        return try await client.status()
    }

    /// Turns pairing on. The first time, this also gives the device its identity.
    func enable() async throws -> Pairing.Status {
        try await inOrder { [self] in
            guard isInUse else { throw CancellationError() }
            guard allowsSetup else { throw MailFailure(code: "unavailable") }
            return try await client.enable()
        }
    }

    /// Turns pairing off, and erases who this device trusts and which mailboxes may share.
    func disable() async throws -> Outcome {
        try await inOrder { [self] in
            let isDone = (try? await client.disable()) != nil
            let status = try await readStatus()
            if status.enabled { return Outcome(status: status, notice: .init(text: "Couldn’t turn off pairing. Try again.")) }
            if isDone { return Outcome(status: status) }
            return Outcome(status: status, notice: .init(
                text: "Pairing is off, but Spoke couldn’t erase all of its data. Try again."), isUnsaved: true)
        }
    }

    /// Ends all access under this pairing at once, also for what is open.
    func remove(_ device: Pairing.Device) async throws -> Outcome {
        try await inOrder { [self] in
            var isDone = true
            do { _ = try await client.remove(device.id) } catch {
                // Saving anything about pairing saves an earlier removal too, and then nothing is left to do.
                isDone = (error as? MailFailure)?.code == "notPaired"
            }
            let status = try await readStatus()
            if status.devices.contains(where: { $0.id == device.id }) {
                return Outcome(status: status, notice: .init(text: "Couldn’t remove \(device.title). Try again."))
            }
            if isDone { return Outcome(status: status) }
            // A removal applies at once, before it is saved.
            return Outcome(status: status, notice: .init(
                text: "\(device.title) has no access now, but Spoke couldn’t save that. Try again before you quit Spoke."),
                isUnsaved: true)
        }
    }

    /// The device that was paired although its approval failed. Ending the wait can come just too
    /// late, so nothing but the status says how it went.
    func paired(since before: [Pairing.Device]) async -> Pairing.Device? {
        let devices = (try? await status())?.devices ?? []
        return devices.first { new in !before.contains { $0.isSamePairing(as: new) } }
    }

    /// Ends every connection, code and prompt, and opens the session again without a listener.
    func stopListening() async throws -> Pairing.Status {
        try await inOrder { [self] in
            try await pause()
            let status = try await readStatus()
            guard status.address == nil else { throw Pairing.Failure.stillListening }
            return status
        }
    }

    func isAllowed(_ accountId: String) async throws -> Bool {
        try await inOrder { [client] in try await client.isAllowed(accountId) }
    }

    /// Lets one mailbox ask the computer, or ends that and whatever it has open.
    func allow(_ allowed: Bool, _ accountId: String, deviceId: String?) async throws {
        try await inOrder { [client] in try await client.allow(allowed, accountId, deviceId: deviceId) }
    }

    private func pauseSoon() {
        let done = host.keepRunning()
        Task {
            // The next visitor finds out if this failed, because its status still has an address.
            try? await inOrder { [self] in try await pause() }
            done()
        }
    }

    private func pause() async throws {
        for attempt in 1...3 {
            if (try? await client.pause()) != nil { return }
            if attempt < 3 { try? await host.sleep(.milliseconds(300)) }
        }
        throw Pairing.Failure.stillListening
    }

    /// One at a time, in order and to the end, whatever happens to the caller. A removal is saved
    /// before a pause can end its session, and a pause ends before anything opens the next one.
    private func inOrder<T: Sendable>(_ work: @escaping @MainActor () async throws -> T) async throws -> T {
        let earlier = last
        let task = Task {
            await earlier?.value
            return try await work()
        }
        last = Task { _ = await task.result }
        return try await task.value
    }
}

// MARK: System

private extension PairingHost {
    /// Each pair of notifications is a reason of its own to be away. Waking a Mac doesn't show an
    /// app that was hidden before.
    @MainActor static func watchSystem(_ report: @escaping @MainActor (Bool) -> Void) -> @MainActor () -> Void {
        typealias Reason = (center: NotificationCenter, away: Notification.Name, back: Notification.Name)
        #if os(macOS)
        let workspace = NSWorkspace.shared.notificationCenter
        let reasons: [Reason] = [
            (.default, NSApplication.didHideNotification, NSApplication.didUnhideNotification),
            (workspace, NSWorkspace.willSleepNotification, NSWorkspace.didWakeNotification),
            (workspace, NSWorkspace.screensDidSleepNotification, NSWorkspace.screensDidWakeNotification),
            (workspace, NSWorkspace.sessionDidResignActiveNotification, NSWorkspace.sessionDidBecomeActiveNotification),
        ]
        #else
        let reasons: [Reason] = [
            (.default, UIApplication.didEnterBackgroundNotification, UIApplication.willEnterForegroundNotification),
        ]
        #endif

        @MainActor final class Active { var reasons = Set<Int>() }
        let active = Active()
        let observers = reasons.enumerated().flatMap { index, reason in
            [(reason.away, true), (reason.back, false)].map { name, isAway in
                (reason.center, reason.center.addObserver(forName: name, object: nil, queue: .main) { _ in
                    MainActor.assumeIsolated {
                        if isAway { active.reasons.insert(index) } else { active.reasons.remove(index) }
                        report(!active.reasons.isEmpty)
                    }
                })
            }
        }
        return { observers.forEach { $0.removeObserver($1) } }
    }

    #if os(macOS)
    /// Keeps macOS from slowing Spoke down behind other windows. The Mac itself can still sleep.
    @MainActor static func holdAwake() -> @MainActor () -> Void {
        let activity = ProcessInfo.processInfo.beginActivity(
            options: .userInitiatedAllowingIdleSystemSleep, reason: "Connected to a paired phone")
        return { ProcessInfo.processInfo.endActivity(activity) }
    }

    @MainActor static func holdBackground() -> @MainActor () -> Void { {} }
    #else
    @MainActor private static var waits = 0

    /// Locking the phone ends every wait, so it shouldn't lock by itself during one.
    @MainActor static func holdAwake() -> @MainActor () -> Void {
        waits += 1
        UIApplication.shared.isIdleTimerDisabled = true
        return {
            waits -= 1
            UIApplication.shared.isIdleTimerDisabled = waits > 0
        }
    }

    @MainActor static func holdBackground() -> @MainActor () -> Void {
        @MainActor final class Hold {
            var id = UIBackgroundTaskIdentifier.invalid
            func end() {
                UIApplication.shared.endBackgroundTask(id)
                id = .invalid
            }
        }
        let hold = Hold()
        hold.id = UIApplication.shared.beginBackgroundTask(withName: "Pause pairing") { hold.end() }
        return { if hold.id != .invalid { hold.end() } }
    }
    #endif
}
