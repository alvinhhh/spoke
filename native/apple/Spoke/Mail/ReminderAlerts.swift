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
    struct Mailbox: Decodable, Sendable {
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

    private static func isOpaque(_ value: String) -> Bool {
        value.utf8.count == 32 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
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

/// Shows due follow-ups of one mail store as system alerts. The engine decides what is due and
/// remembers what was shown. Nothing is scheduled ahead, and an alert never names any mail.
@MainActor @Observable
final class ReminderAlerts {
    /// Stores share one notification center, so each only touches alerts with its own prefix.
    enum Store: String {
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
    @ObservationIgnored private var leaving = Set<String>()
    /// Alerts of this store that may be on screen, including those of earlier launches once swept.
    @ObservationIgnored private var shown = Set<String>()
    @ObservationIgnored private var swept = false
    /// Alerts the system accepted. The engine picks a new ID when more becomes due, so one of these
    /// only needs recording, even if the app quit before that.
    @ObservationIgnored private var held = Set<String>()
    @ObservationIgnored private var pausedUntil: ContinuousClock.Instant?

    init(engine: any AccountEngine, center: any AlertCenter, store: Store) {
        self.engine = engine
        self.center = center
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
        if !shown.isEmpty { center.withdraw(shown.sorted()) }
        shown.removeAll()
    }

    // MARK: Reconciling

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

    /// Returns true if the list went out of date on the way.
    private func pass() async throws -> Bool {
        let start = epoch
        let list: ReminderAlertList = try await engine.extensionCall(ReminderAlertRequest(action: .list), lane: .read)
        guard list.isValid else { throw MailFailure(code: "invalid") }
        guard start == epoch else { return true }
        enabled = Set(list.mailboxes.filter(\.enabled).map(\.accountId))
        loaded = true

        if !swept {
            let found = await center.identifiers()
            held = Set(found.filter { $0.hasPrefix(prefix) })
            shown.formUnion(held)
            swept = true
            guard start == epoch, !closed else { return true }
        }
        let live = Set(list.mailboxes.compactMap(\.id).map { prefix + $0 })
        let obsolete = shown.subtracting(live)
        if !obsolete.isEmpty {
            center.withdraw(obsolete.sorted())
            shown.subtract(obsolete)
        }
        held.formIntersection(live)

        var stale = false
        for box in list.mailboxes where box.notify {
            guard let id = box.id, let revision = box.revision else { continue }
            if !held.contains(prefix + id) {
                guard await canPost() else { break }
                guard start == epoch, !closed else { return true }
                guard !leaving.contains(box.accountId), choices[box.accountId]?.on != false else { continue }
                // It may have been shown even if the system reports a failure.
                shown.insert(prefix + id)
                do { try await center.post(prefix + id) } catch {
                    pause()
                    break
                }
                held.insert(prefix + id)
                if closed { center.withdraw([prefix + id]) }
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
        if start == epoch { idle = enabled.isEmpty && shown.isEmpty }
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
        let delivered = await center.deliveredNotifications().map(\.request.identifier)
        let pending = await center.pendingNotificationRequests().map(\.identifier)
        return delivered + pending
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

    // Without this the system stays silent while Spoke is in front.
    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                            withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler(notification.request.identifier.hasPrefix(Self.namespace) ? [.banner, .list] : [])
    }
}
