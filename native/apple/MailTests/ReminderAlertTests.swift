import UserNotifications
import XCTest
@testable import Spoke

/// Uses stand-ins for the engine and the notification center. Nothing here may reach the system's.
@MainActor
final class ReminderAlertTests: XCTestCase {
    private var engine: FakeMail!
    private var center: FakeCenter!
    private var alerts: ReminderAlerts!

    private let first = String(repeating: "a1", count: 16), second = String(repeating: "b2", count: 16)
    private let old = String(repeating: "0c", count: 16), new = String(repeating: "0d", count: 16)

    override func setUp() async throws {
        engine = FakeMail()
        center = FakeCenter()
        alerts = make(.mail)
    }

    private func make(_ store: ReminderAlerts.Store) -> ReminderAlerts {
        ReminderAlerts(engine: engine, center: center, store: store)
    }

    private func name(_ id: String, _ store: ReminderAlerts.Store = .mail) -> String { store.prefix + id }

    private func due(_ id: String, _ revision: String, in account: String = "work") {
        engine.boxes[account] = .init(enabled: true, id: id, revision: revision)
    }

    // MARK: Off by default

    func testOffByDefaultAsksTheSystemOnlyOnceAndNeverPrompts() async {
        engine.boxes["work"] = .init()
        for _ in 0..<5 { await alerts.reconcile() }
        XCTAssertTrue(alerts.loaded)
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertEqual(center.log, ["identifiers"])
        XCTAssertEqual(engine.count("list"), 1)

        await alerts.refreshPermission()
        XCTAssertEqual(center.log, ["identifiers"])
    }

    func testAnIsolatedTestHostHasNoStoreToAlertFor() {
        XCTAssertNil(ReminderAlerts.Store.current)
        XCTAssertNil(Workspace().alerts)
    }

    func testADueFollowUpDoesNotPromptWhenPermissionWasNeverGiven() async {
        center.status = .undecided
        due(first, old)
        await alerts.reconcile()
        await alerts.refreshPermission()
        XCTAssertFalse(center.log.contains("prompt"))
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(alerts.blocked("work"), .undecided)
    }

    // MARK: Contract

    func testRequestsMatchTheEngineContract() async throws {
        engine.boxes["work"] = .init(id: first, revision: old)
        await alerts.set(true, for: "work").value
        let sent = engine.sent.map { $0 as NSDictionary }
        XCTAssertEqual(sent, [
            ["op": "reminderAlerts", "action": "set", "accountId": "work", "enabled": true],
            ["op": "reminderAlerts", "action": "list"],
            ["op": "reminderAlerts", "action": "acknowledge", "accountId": "work", "id": first, "revision": old],
        ])
    }

    func testTheNotificationNamesNoMail() {
        let request = SystemAlertCenter.request(name(first))
        XCTAssertEqual(request.identifier, "org.spoke.followup.mail." + first)
        XCTAssertEqual(request.content.title, "Follow-up due")
        XCTAssertEqual(request.content.body, "Open Reminders to review.")
        XCTAssertTrue(request.content.userInfo.isEmpty)
        XCTAssertTrue(request.content.subtitle.isEmpty)
        XCTAssertNil(request.trigger)
    }

    func testAMalformedListChangesNothing() async {
        due(first, old)
        await alerts.reconcile()
        let before = center.log
        let bad: [[FakeMail.Box]] = [
            [.init(enabled: true, id: "Quarterly report", revision: old)],
            [.init(enabled: true, id: first.uppercased(), revision: old)],
            [.init(enabled: true, id: second, revision: nil)],
            [.init(enabled: false, id: second, revision: old)],
            [.init(enabled: true, id: second, revision: old), .init(enabled: true, id: second, revision: new)],
        ]
        engine.isExact = false
        for boxes in bad {
            engine.boxes = Dictionary(uniqueKeysWithValues: boxes.enumerated().map { ("box\($0.offset)", $0.element) })
            await alerts.reconcile()
        }
        XCTAssertEqual(center.log, before)
        XCTAssertEqual(center.visible, [name(first)])
    }

    // MARK: Showing and withdrawing

    func testAnAlertIsShownOnceAndNotAgainAfterTheUserClearsIt() async {
        due(first, old)
        for _ in 0..<3 { await alerts.reconcile() }
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.count("acknowledge"), 1)

        center.visible.removeAll()
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first)])

        // The engine remembers across launches.
        alerts = make(.mail)
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first)])
    }

    func testAnAcknowledgedAlertStaysWhileItsFollowUpIsDue() async {
        engine.boxes["work"] = .init(enabled: true, id: first, revision: old, acknowledged: old)
        center.visible = [name(first)]
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(first)])
        XCTAssertTrue(center.posts.isEmpty)
    }

    func testNewlyDueMailReplacesTheAlertAndADismissedOneIsWithdrawn() async {
        due(first, old)
        await alerts.reconcile()
        due(second, new)
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first), name(second)])
        XCTAssertEqual(center.visible, [name(second)])

        engine.boxes["work"] = .init(enabled: true)
        await alerts.reconcile()
        XCTAssertTrue(center.visible.isEmpty)
    }

    func testAnAlertPostedBeforeTheAppQuitIsRecordedButNotRepeated() async {
        due(first, old)
        center.visible = [name(first)]
        await alerts.reconcile()
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
    }

    func testOnlyAlertsOfThisStoreAreWithdrawn() async {
        let others: Set = [name(first, .sample), name(first, .development), "org.spoke.other"]
        center.visible = others.union([name(first)])
        await alerts.reconcile()
        XCTAssertEqual(center.visible, others)

        await make(.sample).reconcile()
        XCTAssertEqual(center.visible, others.subtracting([name(first, .sample)]))
    }

    func testClosingTheSampleStoreWithdrawsItsAlertsAndStops() async {
        alerts = make(.sample)
        due(first, old)
        center.visible = [name(second)]
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(second), name(first, .sample)])
        alerts.close()
        due(first, new)
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(second)])
    }

    // MARK: Permission

    func testDenialLeavesTheSettingOffAndIsExplained() async {
        center.status = .undecided
        center.answer = .denied
        engine.boxes["work"] = .init()
        await alerts.set(true, for: "work").value
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertEqual(alerts.blocked("work"), .denied)
        XCTAssertNil(alerts.blocked("home"))
        XCTAssertEqual(engine.count("set"), 0)

        center.status = .allowed
        await alerts.refreshPermission()
        XCTAssertNil(alerts.blocked("work"))
        XCTAssertFalse(alerts.isOn("work"))
    }

    func testRevokedPermissionIsReportedAndTheAlertComesOnceItIsBack() async {
        center.status = .denied
        due(first, old)
        for _ in 0..<4 { await alerts.reconcile() }
        XCTAssertEqual(center.log.filter { $0 == "permission" }.count, 1)
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)
        XCTAssertTrue(alerts.isOn("work"))
        XCTAssertEqual(alerts.blocked("work"), .denied)

        center.status = .allowed
        await alerts.refreshPermission()
        XCTAssertNil(alerts.blocked("work"))
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertFalse(center.log.contains("prompt"))
    }

    func testTurningOffWhileThePromptIsOpenWins() async {
        engine.boxes["work"] = .init()
        await alerts.reconcile()
        center.status = .undecided
        let prompt = Gate()
        center.onPrompt = { await prompt.wait() }
        let on = alerts.set(true, for: "work")
        await prompt.reached()
        XCTAssertTrue(alerts.isOn("work"))
        await alerts.set(false, for: "work").value
        prompt.open()
        await on.value
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertEqual(engine.boxes["work"]?.enabled, false)
        XCTAssertEqual(engine.count("set"), 1)
    }

    func testTurningOffWithdrawsTheAlertAndStopsAskingTheSystem() async {
        due(first, old)
        await alerts.reconcile()
        await alerts.set(false, for: "work").value
        XCTAssertTrue(center.visible.isEmpty)
        let calls = center.log.count
        for _ in 0..<3 { await alerts.reconcile() }
        XCTAssertEqual(center.log.count, calls)
    }

    // MARK: Errors

    func testAFailedListWithdrawsNothing() async {
        due(first, old)
        await alerts.reconcile()
        engine.failures["list"] = MailFailure(code: "storage")
        engine.boxes.removeAll()
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(first)])
        engine.failures.removeAll()
        await alerts.reconcile()
        XCTAssertTrue(center.visible.isEmpty)
    }

    func testAFailedAcknowledgementIsRetriedWithoutAnotherAlert() async {
        due(first, old)
        engine.failures["acknowledge"] = MailFailure(code: "storage")
        await alerts.reconcile()
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.count("acknowledge"), 2)
        engine.failures.removeAll()
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
    }

    func testARefusedPostIsNotAcknowledged() async {
        due(first, old)
        center.refusal = MailFailure(code: "internal")
        await alerts.reconcile()
        await alerts.reconcile()
        XCTAssertEqual(center.posts.count, 1)
        XCTAssertEqual(engine.count("acknowledge"), 0)
        center.refusal = nil
        await alerts.refreshPermission()
        XCTAssertEqual(center.visible, [name(first)])
        XCTAssertEqual(engine.count("acknowledge"), 1)
    }

    func testAStaleAcknowledgementReadsTheListAgain() async {
        due(first, old)
        center.onPost = { [self] in
            center.onPost = nil
            due(first, new)
        }
        await alerts.reconcile()
        // Part of what was due is settled. The alert on screen still stands for the rest.
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, new)
        XCTAssertEqual(engine.count("list"), 2)
    }

    func testPersistentConflictsStop() async {
        due(first, old)
        engine.failures["acknowledge"] = MailFailure(code: "conflict")
        await alerts.reconcile()
        XCTAssertEqual(engine.count("list"), 4)
        XCTAssertEqual(center.posts, [name(first)])
    }

    func testASettingThatCannotBeSavedGoesBack() async {
        engine.boxes["work"] = .init()
        engine.failures["set"] = MailFailure(code: "storage")
        await alerts.set(true, for: "work").value
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertTrue(alerts.couldNotSave("work"))
        XCTAssertNil(alerts.blocked("work"))
    }

    // MARK: Races

    func testRequestsDuringAPassShareOneMore() async {
        due(first, old)
        let post = Gate()
        center.onPost = { await post.wait() }
        let running = Task { await alerts.reconcile() }
        await post.reached()
        let more = (0..<5).map { _ in Task { await alerts.reconcile() } }
        await Task.yield()
        post.open()
        await running.value
        for task in more { await task.value }
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertLessThanOrEqual(engine.count("list"), 3)
    }

    func testAnAccountRemovedWhileItsAlertIsPostedLeavesNothingBehind() async {
        due(first, old)
        due(second, old, in: "home")
        let post = Gate()
        center.onPost = { [self] in
            center.onPost = nil
            await post.wait()
        }
        let running = Task { await alerts.reconcile() }
        await post.reached()
        alerts.beginRemoval(of: "home")
        alerts.beginRemoval(of: "work")
        engine.boxes["work"] = nil
        engine.boxes["home"] = nil
        post.open()
        await alerts.endRemoval(of: "home")
        await alerts.endRemoval(of: "work")
        await running.value
        XCTAssertEqual(center.posts.count, 1)
        XCTAssertTrue(center.visible.isEmpty)
        XCTAssertFalse(alerts.isOn("work"))
    }

    func testARemovalThatFailsKeepsTheAlertComing() async {
        due(first, old)
        alerts.beginRemoval(of: "work")
        await alerts.reconcile()
        XCTAssertTrue(center.posts.isEmpty)
        await alerts.endRemoval(of: "work")
        XCTAssertEqual(center.posts, [name(first)])
    }

    func testPermissionGrantedAfterRemovalDoesNotTurnAlertsOn() async {
        engine.boxes["work"] = .init()
        center.status = .undecided
        let prompt = Gate()
        center.onPrompt = { await prompt.wait() }
        let on = alerts.set(true, for: "work")
        await prompt.reached()
        alerts.beginRemoval(of: "work")
        engine.boxes["work"] = nil
        await alerts.endRemoval(of: "work")
        prompt.open()
        await on.value
        XCTAssertEqual(engine.count("set"), 0)
        XCTAssertFalse(alerts.isOn("work"))
    }

    func testACancelledCallerStillRecordsAnAcceptedAlert() async {
        due(first, old)
        let post = Gate()
        center.onPost = { await post.wait() }
        let caller = Task { await alerts.reconcile() }
        await post.reached()
        caller.cancel()
        post.open()
        await caller.value
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
    }
}

@MainActor
private final class Gate {
    private var isOpen = false, isReached = false

    func open() { isOpen = true }
    func wait() async {
        isReached = true
        await poll { self.isOpen }
    }
    func reached() async { await poll { self.isReached } }

    private func poll(_ done: () -> Bool) async {
        let deadline = Date().addingTimeInterval(5)
        while !done() {
            guard Date() < deadline else { return XCTFail("Timed out") }
            // Also waits in a cancelled task.
            await Task { try? await Task.sleep(for: .milliseconds(1)) }.value
        }
    }
}

@MainActor
private final class FakeCenter: AlertCenter {
    var status = AlertPermission.allowed
    var answer = AlertPermission.allowed
    var refusal: Error?
    var visible = Set<String>()
    var onPrompt: (() async -> Void)?
    var onPost: (() async -> Void)?
    private(set) var posts = [String]()
    private(set) var log = [String]()

    func permission() async -> AlertPermission {
        log.append("permission")
        return status
    }

    func requestPermission() async -> AlertPermission {
        log.append("prompt")
        await onPrompt?()
        if status == .undecided { status = answer }
        return status
    }

    func identifiers() async -> [String] {
        log.append("identifiers")
        return Array(visible)
    }

    func post(_ identifier: String) async throws {
        log.append("post")
        posts.append(identifier)
        await onPost?()
        if let refusal { throw refusal }
        visible.insert(identifier)
    }

    func withdraw(_ identifiers: [String]) {
        log.append("withdraw")
        visible.subtract(identifiers)
    }
}

/// Follows the reminderAlerts contract of the engine, including the JSON.
@MainActor
private final class FakeMail: AccountEngine {
    struct Box {
        var enabled = false
        var id, revision, acknowledged: String?
    }

    var boxes = [String: Box]()
    var failures = [String: Error]()
    /// Turn off to send boxes the engine never would.
    var isExact = true
    private(set) var sent = [[String: Any]]()

    func count(_ action: String) -> Int { sent.filter { $0["action"] as? String == action }.count }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: respond(command)))
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {
        _ = try respond(command)
    }

    private func respond<Q: Encodable>(_ command: Q) throws -> [String: Any] {
        guard let request = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as? [String: Any],
              request["op"] as? String == "reminderAlerts", let action = request["action"] as? String else {
            throw MailFailure(code: "invalid")
        }
        sent.append(request)
        if let failure = failures[action] { throw failure }
        if action == "list" {
            let list = boxes.sorted { $0.key < $1.key }.map { entry -> [String: Any] in
                let box = entry.value, isShared = box.enabled || !isExact
                var item: [String: Any] = ["accountId": entry.key, "enabled": box.enabled, "id": NSNull(), "revision": NSNull()]
                if isShared, let id = box.id { item["id"] = id }
                if isShared, let revision = box.revision { item["revision"] = revision }
                item["notify"] = box.enabled && box.id != nil && box.acknowledged != box.revision
                return item
            }
            return ["mailboxes": list]
        }
        guard let account = request["accountId"] as? String, var box = boxes[account] else { throw MailFailure(code: "wrongAccount") }
        if action == "set" {
            box.enabled = request["enabled"] as? Bool ?? false
        } else {
            guard box.id == request["id"] as? String, box.revision == request["revision"] as? String else {
                throw MailFailure(code: "conflict")
            }
            box.acknowledged = box.revision
        }
        boxes[account] = box
        return [:]
    }
}
