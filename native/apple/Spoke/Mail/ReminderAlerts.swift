import Foundation
import Observation
import UserNotifications
#if os(macOS)
import AppKit
#endif

struct ReminderAlertRequest: Encodable, Sendable {
    enum Action: String, Encodable, Sendable { case list, acknowledge, set }
    let op = "reminderAlerts"
    let action: Action
    var accountId, id, revision: String?
    var enabled: Bool?
}

struct ReminderAlertList: Decodable, Sendable {
    struct Mailbox: Decodable, Equatable, Sendable {
        let accountId: String
        let enabled: Bool
        let id, revision: String?
        let notify: Bool
    }
    let mailboxes: [Mailbox]

    /// Anything else must not withdraw or show an alert.
    var isValid: Bool {
        var accounts = Set<String>(), ids = Set<String>()
        return mailboxes.allSatisfy { box in
            guard accounts.insert(box.accountId).inserted else { return false }
            guard let id = box.id, let revision = box.revision else {
                return box.id == nil && box.revision == nil && !box.notify
            }
            return box.enabled && Self.isOpaque(id) && Self.isOpaque(revision) && ids.insert(id).inserted
        }
    }

    fileprivate static func isOpaque(_ value: String) -> Bool {
        value.utf8.count == 32 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }
}

/// A notification is a one-shot hint, never a mailbox address or a command to open a store.
struct ReminderTap: Equatable, Sendable {
    let store: ReminderAlerts.Store
    let id: String
    let expires: ContinuousClock.Instant

    init?(action: String, identifier: String, now: ContinuousClock.Instant = .now) {
        guard action == UNNotificationDefaultActionIdentifier,
              let store = ReminderAlerts.Store.allCases.first(where: { identifier.hasPrefix($0.prefix) }) else { return nil }
        let id = String(identifier.dropFirst(store.prefix.count))
        guard ReminderAlertList.isOpaque(id) else { return nil }
        self.store = store
        self.id = id
        expires = now.advanced(by: .seconds(120))
    }

    func mailbox(in list: ReminderAlertList, accounts: [MailAccount]) -> String? {
        // An acknowledged group remains valid even though notify is now false.
        guard list.isValid, let box = list.mailboxes.first(where: { $0.enabled && $0.id == id }),
              !box.accountId.isEmpty else { return nil }
        let matches = accounts.filter { $0.id == box.accountId }
        guard matches.count == 1, matches.first?.sample == (store == .sample) else { return nil }
        return box.accountId
    }
}

enum AlertPermission: Sendable { case undecided, denied, allowed }

@MainActor
protocol AlertCenter: AnyObject {
    func permission() async -> AlertPermission
    /// The only call that can show the system prompt.
    func requestPermission() async -> AlertPermission
    /// Every alert of this app that is waiting or on screen.
    func identifiers() async -> [String]
    func post(_ identifier: String) async throws
    func withdraw(_ identifiers: [String])
}

/// Decides when to look for replies on account of an alert. Holds no mail and starts nothing itself.
struct AlertSync {
    /// A new alert waits for an attempt this recent. One already shown is checked less often.
    static let recent = Duration.seconds(120), settled = Duration.seconds(900)
    static let limit = Duration.seconds(60)

    private var attempts = [String: ContinuousClock.Instant]()
    private var refused = Set<String>()

    /// Also call this after a failure. An alert must not wait for a provider that can't be reached.
    mutating func finished(_ account: String, failure: String? = nil, at now: ContinuousClock.Instant = .now) {
        attempts[account] = now
        if let failure, ["unauthorized", "addressChanged", "wrongAccount", "denied", "registration"].contains(failure) {
            refused.insert(account)
        } else {
            refused.remove(account)
        }
    }

    /// Alerts of `hold` wait for a sync. `pull` also has mailboxes whose alert a reply may have settled.
    func plan(due: Set<String>, shown: Set<String>, at now: ContinuousClock.Instant = .now) -> (hold: Set<String>, pull: Set<String>) {
        let hold = due.filter { isStale($0, after: Self.recent, now) }
        return (hold, hold.union(shown.filter { isStale($0, after: Self.settled, now) }))
    }

    // Only the user can fix a refused sign-in. The alert then relies on cached mail.
    private func isStale(_ account: String, after age: Duration, _ now: ContinuousClock.Instant) -> Bool {
        guard !refused.contains(account) else { return false }
        return attempts[account].map { now - $0 >= age } ?? true
    }

    /// Expiration can interrupt the tick or stop between mailboxes. Reconcile withdrawals
    /// and recent attempts, leaving unvisited mailboxes for the next refresh.
    @MainActor
    static func afterBackgroundTick(alerts: ReminderAlerts?, refresh: @MainActor () async -> Void) async {
        if !Task.isCancelled { await refresh() }
        await alerts?.reconcile()
    }

    /// Returns false if it left the provider alone. Throws once `limit` has passed.
    @MainActor @discardableResult
    static func attempt(_ account: MailAccount, engine: any AccountEngine, limit: Duration = AlertSync.limit,
                        sync: @escaping @MainActor @Sendable () async throws -> Void) async throws -> Bool {
        guard !account.sample else { return false }
        let work = Task { @MainActor () async throws -> Bool in
            let status: MailStatus = try await engine.extensionCall(MailRequest(op: "status", accountId: account.id), lane: .read)
            guard status.addressChange == nil, Double(status.retryAfter ?? 0) <= Date().timeIntervalSince1970 else { return false }
            try Task.checkCancellation()
            try await sync()
            return true
        }
        let timer = Task {
            try await Task.sleep(for: limit)
            work.cancel()
        }
        defer { timer.cancel() }
        return try await withTaskCancellationHandler { try await work.value } onCancel: { work.cancel() }
    }
}

/// Shows due follow-ups of one mail store as system alerts. The engine decides what is due and
/// remembers what was shown. Nothing is scheduled ahead, and an alert never names any mail.
@MainActor @Observable
final class ReminderAlerts {
    /// Stores share one notification center, so each only touches alerts with its own prefix.
    enum Store: String, CaseIterable {
        case mail, development, sample

        static var current: Store? {
            if MailRun.sample { return .sample }
            guard MailRun.usesCredentials else { return nil }
            #if SPOKE_DEVELOPMENT
            return .development
            #else
            return .mail
            #endif
        }

        var prefix: String { SystemAlertCenter.namespace + rawValue + "." }
    }

    private struct Choice: Equatable {
        let id = UUID()
        let on: Bool
    }

    private(set) var loaded = false
    private(set) var permission: AlertPermission?
    private var enabled = Set<String>()
    private var refused = Set<String>()
    private var unsaved = Set<String>()
    private var choices = [String: Choice]()

    @ObservationIgnored private let engine: any AccountEngine
    @ObservationIgnored private let center: any AlertCenter
    @ObservationIgnored private let prefix: String
    @ObservationIgnored private var running: Task<Void, Never>?
    @ObservationIgnored private var saving: Task<Void, Never>?
    @ObservationIgnored private var again = false
    @ObservationIgnored private var idle = false
    @ObservationIgnored private var closed = false
    @ObservationIgnored private var epoch = 0
    @ObservationIgnored private var checking = Set<String>()
    @ObservationIgnored private var leaving = Set<String>()
    /// Alerts of this store that may be on screen, including those of earlier launches once swept.
    @ObservationIgnored private var shown = Set<String>()
    /// Withdrawn, but the system still listed them afterwards. The next check asks again.
    @ObservationIgnored private var unconfirmed = Set<String>()
    @ObservationIgnored private var swept = false
    /// Alerts the system accepted. The engine picks a new ID when more becomes due, so one of these
    /// only needs recording, even if the app quit before that.
    @ObservationIgnored private var held = Set<String>()
    @ObservationIgnored private var pausedUntil: ContinuousClock.Instant?
    @ObservationIgnored private var retryPost = [String: ContinuousClock.Instant]()
    /// Gets the mailboxes about to alert and those with an alert, and returns the ones that must
    /// wait for a sync. It may start that sync, but doesn't wait. Reconcile again when it ends.
    @ObservationIgnored private let freshen: @MainActor (_ due: Set<String>, _ shown: Set<String>) -> Set<String>

    var isWithdrawing: Bool { !unconfirmed.isEmpty }

    init(engine: any AccountEngine, center: any AlertCenter, store: Store,
         freshen: @escaping @MainActor (_ due: Set<String>, _ shown: Set<String>) -> Set<String> = { _, _ in [] }) {
        self.engine = engine
        self.center = center
        self.freshen = freshen
        prefix = store.prefix
        #if os(macOS)
        guard store == .sample else { return }
        // Sample mail is gone after quitting. The next sample launch clears what a crash leaves.
        NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.close() }
        }
        #endif
    }

    // MARK: Settings

    func isOn(_ account: String) -> Bool { choices[account]?.on ?? enabled.contains(account) }
    func couldNotSave(_ account: String) -> Bool { unsaved.contains(account) }

    /// Set when this mailbox wants alerts and the system will not show them.
    func blocked(_ account: String) -> AlertPermission? {
        guard refused.contains(account) || (enabled.contains(account) && choices[account] == nil),
              let permission, permission != .allowed else { return nil }
        return permission
    }

    /// The last choice wins, also while the system prompt of an earlier one is still open.
    @discardableResult
    func set(_ on: Bool, for account: String) -> Task<Void, Never> {
        guard !leaving.contains(account) else { return Task {} }
        let choice = Choice(on: on)
        choices[account] = choice
        refused.remove(account)
        unsaved.remove(account)
        return Task {
            if on {
                let answer = await center.requestPermission()
                permission = answer
                pausedUntil = nil
                retryPost.removeAll()
                guard choices[account] == choice else { return }
                guard answer == .allowed else {
                    choices[account] = nil
                    refused.insert(account)
                    return
                }
            }
            let previous = saving
            let task = Task {
                await previous?.value
                await save(choice, for: account)
            }
            saving = task
            await task.value
            await reconcile()
        }
    }

    private func save(_ choice: Choice, for account: String) async {
        guard choices[account] == choice else { return }
        do {
            try await engine.extensionPerform(ReminderAlertRequest(action: .set, accountId: account, enabled: choice.on), lane: .write)
            if choice.on { enabled.insert(account) } else { enabled.remove(account) }
        } catch {
            if choices[account] == choice { unsaved.insert(account) }
        }
        if choices[account] == choice { choices[account] = nil }
        changed()
    }

    /// Notices a change made in the system settings. Never prompts.
    func refreshPermission() async {
        if !enabled.isEmpty || !refused.isEmpty {
            pausedUntil = nil
            retryPost.removeAll()
            let current = await center.permission()
            permission = current
            if current == .allowed { refused.removeAll() }
        }
        await reconcile()
    }

    // MARK: Accounts

    func beginRemoval(of account: String) {
        leaving.insert(account)
        choices[account] = nil
        refused.remove(account)
        unsaved.remove(account)
    }

    /// Call this whether or not the account was removed. The engine knows.
    func endRemoval(of account: String) async {
        leaving.remove(account)
        changed()
        await reconcile()
    }

    func close() {
        closed = true
        // Too late to look whether it worked. The next launch sweeps what is left.
        let names = shown.union(held).union(unconfirmed).union(retryPost.keys)
        if !names.isEmpty { center.withdraw(names.sorted()) }
        shown.removeAll()
        unconfirmed.removeAll()
    }

    // MARK: Reconciling

    // The workspace serializes syncs. A refresh can start or finish while
    // the OS is answering a permission check for an earlier snapshot.
    func beginChecking(_ account: String) {
        checking.insert(account)
        epoch += 1
    }

    func endChecking(_ account: String) {
        checking.remove(account)
        epoch += 1
    }

    /// A previous launch may have quit after removing the last account. Only a
    /// successful pass with no outstanding withdrawals puts the empty store to rest.
    @discardableResult
    func checkEmptyStore() -> Task<Void, Never>? {
        guard !idle, !closed, running == nil else { return nil }
        return Task { await reconcile() }
    }

    /// A later mailbox can outlast the freshness window or the background task.
    /// Check completed attempts without delaying the next mailbox.
    @discardableResult
    func betweenMailboxes(_ account: String, in batch: [MailAccount], continuing: [MailAccount] = []) -> Task<Void, Never>? {
        guard !continuing.contains(where: { $0.id == account }),
              batch.last?.id != account || !continuing.isEmpty else { return nil }
        return Task { await reconcile() }
    }

    private func changed() {
        epoch += 1
        idle = false
    }

    /// Returns after a pass that began no earlier than this call. The work continues if the caller
    /// is cancelled, so an alert the system accepted is also recorded.
    func reconcile() async {
        guard !idle, !closed else { return }
        again = true
        if let running {
            await running.value
            return
        }
        let task = Task {
            var retries = 0
            while again, !closed {
                again = false
                let stale = (try? await pass()) ?? false
                if stale, retries < 3 {
                    retries += 1
                    again = true
                }
            }
            running = nil
        }
        running = task
        await task.value
    }

    private func snapshot(on lane: MailEngine.Lane) async throws -> ReminderAlertList {
        let list: ReminderAlertList = try await engine.extensionCall(ReminderAlertRequest(action: .list), lane: lane)
        guard list.isValid else { throw MailFailure(code: "invalid") }
        return list
    }

    func mailbox(for tap: ReminderTap, accounts: [MailAccount]) async -> String? {
        // Queue behind dismissals and reschedules. Never trust the posting cache.
        guard tap.store.prefix == prefix else { return nil }
        // Activation also starts a refresh. Re-read once if it crossed this lookup.
        for _ in 0..<2 {
            let start = epoch
            guard !closed, !Task.isCancelled, tap.expires > .now,
                  let list = try? await snapshot(on: .write), !closed else { return nil }
            guard start == epoch else { continue }
            guard let account = tap.mailbox(in: list, accounts: accounts),
                  !leaving.contains(account), choices[account]?.on != false else { return nil }
            return account
        }
        return nil
    }

    /// Returns true if the list went out of date on the way.
    private func pass() async throws -> Bool {
        let start = epoch
        let list = try await snapshot(on: .read)
        guard start == epoch else { return true }
        enabled = Set(list.mailboxes.filter(\.enabled).map(\.accountId))
        loaded = true

        if !swept || !shown.isEmpty {
            // Clearing an alert ends reply polling for it. Keep its acceptance receipt
            // even if recording it with the engine failed or delivery is still in flight.
            let found = await center.identifiers()
            shown = Set(found.filter { $0.hasPrefix(prefix) })
            held.formUnion(shown)
            swept = true
            guard start == epoch, !closed else { return true }
        }
        let live = Set(list.mailboxes.compactMap(\.id).map { prefix + $0 })
        let obsolete = held.union(unconfirmed).union(retryPost.keys).subtracting(live)
        held.formIntersection(live)
        retryPost = retryPost.filter { live.contains($0.key) && $0.value > .now }
        unconfirmed = obsolete
        if !obsolete.isEmpty {
            shown.subtract(obsolete)
            center.withdraw(obsolete.sorted())
            // The system removes them later and reports nothing.
            let left = await center.identifiers()
            unconfirmed.formIntersection(left)
            guard start == epoch, !closed else { return true }
        }

        let candidates = list.mailboxes.filter { box in
            guard box.notify, let id = box.id, !held.contains(prefix + id), retryPost[prefix + id] == nil else { return false }
            return !checking.contains(box.accountId) && !leaving.contains(box.accountId) && choices[box.accountId]?.on != false
        }
        // Don't sync for an alert that can't be shown.
        var allowed = false
        if !candidates.isEmpty { allowed = await canPost() }
        guard start == epoch, !closed else { return true }
        let onScreen = list.mailboxes.filter { box in box.id.map { shown.contains(prefix + $0) } ?? false }
        let waiting = freshen(allowed ? Set(candidates.map(\.accountId)) : [], Set(onScreen.map(\.accountId)))

        var stale = false
        // A mailbox that can't alert or be recorded must not keep the later ones from it.
        for box in list.mailboxes where box.notify {
            guard let id = box.id, let revision = box.revision else { continue }
            if !held.contains(prefix + id) {
                guard allowed, candidates.contains(box), !waiting.contains(box.accountId), await canPost() else { continue }
                guard start == epoch, !closed else { return true }
                guard !leaving.contains(box.accountId), choices[box.accountId]?.on != false else { continue }
                // Undo, dismissal and rescheduling can commit without a sync. Queue behind
                // local writes after the last system wait and check the exact due revision.
                let latest = try await snapshot(on: .write)
                guard start == epoch, !closed else { return true }
                guard !leaving.contains(box.accountId), choices[box.accountId]?.on != false else { continue }
                guard latest.mailboxes.contains(box) else {
                    stale = true
                    continue
                }
                // It may have been shown even if the system reports a failure.
                shown.insert(prefix + id)
                do { try await center.post(prefix + id) } catch {
                    if !(await center.identifiers()).contains(prefix + id) {
                        retryPost[prefix + id] = .now.advanced(by: .seconds(60))
                        continue
                    }
                }
                held.insert(prefix + id)
                if closed { center.withdraw([prefix + id]) }
                if start != epoch { return true }
            }
            do {
                let request = ReminderAlertRequest(action: .acknowledge, accountId: box.accountId, id: id, revision: revision)
                try await engine.extensionPerform(request, lane: .write)
            } catch let error as MailFailure where error.code == "conflict" {
                stale = true
            } catch {
                // The next pass records it again without another alert.
            }
        }
        if start == epoch { idle = enabled.isEmpty && shown.isEmpty && unconfirmed.isEmpty }
        return stale
    }

    private func canPost() async -> Bool {
        if let pausedUntil, pausedUntil > .now { return false }
        let current = await center.permission()
        permission = current
        if current != .allowed { pause() }
        return current == .allowed
    }

    // Mail ticks every few seconds. Don't ask the system again that often.
    private func pause() { pausedUntil = .now.advanced(by: .seconds(60)) }
}

@MainActor
final class SystemAlertCenter: NSObject, AlertCenter, UNUserNotificationCenterDelegate {
    // The system holds its delegate weakly, including before the first window appears.
    static let shared = SystemAlertCenter()
    weak var workspace: Workspace?
    nonisolated static let namespace = "org.spoke.followup."
    private let center = UNUserNotificationCenter.current()

    override init() {
        super.init()
        center.delegate = self
    }

    func permission() async -> AlertPermission {
        let settings = await center.notificationSettings()
        switch settings.authorizationStatus {
        case .notDetermined: return .undecided
        case .denied: return .denied
        default:
            // Someone can allow notifications and still turn off every place they appear.
            let places = [settings.alertSetting, settings.notificationCenterSetting, settings.lockScreenSetting]
            return places.contains(.enabled) ? .allowed : .denied
        }
    }

    func requestPermission() async -> AlertPermission {
        _ = try? await center.requestAuthorization(options: [.alert])
        return await permission()
    }

    func identifiers() async -> [String] {
        // In this order, one that is delivered in between is not missed.
        let pending = await center.pendingNotificationRequests().map(\.identifier)
        let delivered = await center.deliveredNotifications().map(\.request.identifier)
        return pending + delivered
    }

    func post(_ identifier: String) async throws {
        try await center.add(Self.request(identifier))
    }

    static func request(_ identifier: String) -> UNNotificationRequest {
        let content = UNMutableNotificationContent()
        content.title = "Follow-up due"
        content.body = "Open Reminders to review."
        return UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
    }

    func withdraw(_ identifiers: [String]) {
        center.removePendingNotificationRequests(withIdentifiers: identifiers)
        center.removeDeliveredNotifications(withIdentifiers: identifiers)
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        guard let tap = ReminderTap(action: response.actionIdentifier, identifier: response.notification.request.identifier) else { return }
        await MainActor.run { workspace?.receiveReminderTap(tap) }
    }

    // Without this the system stays silent while Spoke is in front.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler(notification.request.identifier.hasPrefix(Self.namespace) ? [.banner, .list] : [])
    }
}
