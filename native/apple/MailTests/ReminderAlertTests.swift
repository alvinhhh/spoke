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

    func testClearingAnAlertStopsPollingButKeepsItsPendingReceipt() async {
        var shown = [Set<String>]()
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { _, visible in
            shown.append(visible)
            return []
        }
        due(first, old)
        engine.failures["acknowledge"] = MailFailure(code: "storage")
        await alerts.reconcile()
        await alerts.reconcile()
        center.visible.removeAll()
        engine.failures.removeAll()
        await alerts.reconcile()
        XCTAssertEqual(shown, [[], ["work"], []])
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
        let calls = center.log.count
        await alerts.reconcile()
        XCTAssertEqual(center.log.count, calls)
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

    func testARefusedPostDoesNotBlockAnotherMailbox() async {
        due(first, old, in: "home")
        due(second, old)
        center.onPost = { [self] in
            center.refusal = center.posts.last == name(first) ? MailFailure(code: "internal") : nil
        }
        await alerts.reconcile()
        center.onPost = nil
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first), name(second)])
        XCTAssertEqual(center.visible, [name(second)])
        XCTAssertNil(engine.boxes["home"]?.acknowledged)
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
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
        XCTAssertEqual(engine.count("list"), 3)
    }

    func testPersistentConflictsStop() async {
        due(first, old)
        engine.failures["acknowledge"] = MailFailure(code: "conflict")
        await alerts.reconcile()
        XCTAssertEqual(engine.count("list"), 5)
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

    func testAMailboxThatCannotBeRecordedDoesNotStopTheNext() async {
        due(first, old, in: "home")
        due(second, old, in: "work")
        for code in ["storage", "conflict"] {
            engine.refused["home"] = MailFailure(code: code)
            await alerts.reconcile()
            XCTAssertNil(engine.boxes["home"]?.acknowledged)
            XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
            XCTAssertEqual(center.posts, [name(first), name(second)])
            engine.boxes["work"]?.acknowledged = nil
        }
        engine.refused.removeAll()
        await alerts.reconcile()
        XCTAssertEqual(engine.boxes["home"]?.acknowledged, old)
        XCTAssertEqual(center.posts, [name(first), name(second)])
    }

    func testAMailboxThatCannotAlertDoesNotKeepAnotherFromBeingRecorded() async {
        due(first, old, in: "home")
        due(second, old, in: "work")
        center.visible = [name(second)]
        center.status = .denied
        await alerts.reconcile()
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)

        engine.boxes["work"]?.acknowledged = nil
        center.status = .allowed
        center.refusal = MailFailure(code: "internal")
        await alerts.refreshPermission()
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertNil(engine.boxes["home"]?.acknowledged)
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
    }

    // MARK: Withdrawals the system has not confirmed

    func testRestartWithoutAccountsRetriesTheSweepUntilTheSystemConfirmsRemoval() async {
        let other = name(second, .sample)
        center.visible = [name(first), other]
        center.ignoredWithdrawals = 1
        engine.failures["list"] = MailFailure(code: "storage")
        await alerts.checkEmptyStore()?.value
        XCTAssertTrue(center.log.isEmpty)
        XCTAssertFalse(alerts.loaded)

        engine.failures.removeAll()
        await alerts.checkEmptyStore()?.value
        XCTAssertTrue(alerts.isWithdrawing)
        XCTAssertEqual(center.visible, [name(first), other])
        await alerts.checkEmptyStore()?.value
        XCTAssertEqual(center.visible, [other])
        XCTAssertEqual(center.withdrawals, [[name(first)], [name(first)]])
        XCTAssertFalse(alerts.isWithdrawing)
        XCTAssertNil(alerts.checkEmptyStore())
        XCTAssertEqual(engine.count("list"), 3)
    }

    func testRestartWithoutAccountsOrNotificationsSweepsOnce() async {
        await alerts.checkEmptyStore()?.value
        XCTAssertNil(alerts.checkEmptyStore())
        XCTAssertEqual(engine.count("list"), 1)
        XCTAssertEqual(center.log, ["identifiers"])
    }

    func testAnUnconfirmedWithdrawalIsRepeatedUntilTheAlertIsGone() async {
        due(first, old)
        await alerts.reconcile()
        center.ignoredWithdrawals = 2
        engine.boxes["work"] = .init()
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(first)])
        XCTAssertTrue(alerts.isWithdrawing)
        await alerts.reconcile()
        XCTAssertTrue(alerts.isWithdrawing)
        await alerts.reconcile()
        XCTAssertTrue(center.visible.isEmpty)
        XCTAssertFalse(alerts.isWithdrawing)
        XCTAssertEqual(center.withdrawals, Array(repeating: [name(first)], count: 3))

        // Off and confirmed, so there is nothing left to ask the system.
        let calls = center.log.count
        await alerts.reconcile()
        XCTAssertEqual(center.log.count, calls)
    }

    func testAnUnconfirmedWithdrawalOutlivesItsAccountAndAFailedList() async {
        due(first, old)
        await alerts.reconcile()
        center.ignoredWithdrawals = 1
        alerts.beginRemoval(of: "work")
        engine.boxes.removeAll()
        await alerts.endRemoval(of: "work")
        XCTAssertTrue(alerts.isWithdrawing)
        engine.failures["list"] = MailFailure(code: "storage")
        await alerts.reconcile()
        XCTAssertTrue(alerts.isWithdrawing)
        engine.failures.removeAll()
        await alerts.reconcile()
        XCTAssertFalse(alerts.isWithdrawing)
        XCTAssertTrue(center.visible.isEmpty)
    }

    func testAnUnconfirmedWithdrawalDoesNotHoldUpANewAlertOrTouchOtherStores() async {
        let other = name(first, .sample)
        due(first, old)
        await alerts.reconcile()
        center.visible.insert(other)
        center.ignoredWithdrawals = 1
        due(second, new)
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(first), name(second), other])
        await alerts.reconcile()
        XCTAssertEqual(center.visible, [name(second), other])
        XCTAssertEqual(center.posts, [name(first), name(second)])
        XCTAssertEqual(center.withdrawals, [[name(first)], [name(first)]])
    }

    // MARK: Syncing first

    func testForegroundRefreshPostsBeforeTheNextMailboxOutlastsTheFreshnessWindow() async {
        let batch = [account(id: "home"), account()]
        due(first, old, in: "home")
        due(second, old)
        var sync = AlertSync()
        var now = ContinuousClock.now
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, shown in
            sync.plan(due: due, shown: shown, at: now).hold
        }
        // Work was recent enough to alert, but a new check may bring a reply.
        sync.finished("work", at: now)
        alerts.beginChecking("home")
        sync.finished("home", at: now)
        alerts.endChecking("home")
        let interim = alerts.betweenMailboxes("home", in: batch)
        alerts.beginChecking("work")
        await interim?.value
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.boxes["home"]?.acknowledged, old)
        XCTAssertNil(engine.boxes["work"]?.acknowledged)

        now = now.advanced(by: .seconds(121))
        sync.finished("work", at: now)
        alerts.endChecking("work")
        XCTAssertEqual(sync.plan(due: ["home", "work"], shown: [], at: now).hold, ["home"])
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first), name(second)])
    }

    func testOnlyCompletedAttemptsWithMoreMailboxesNeedAnInterimPass() async {
        let home = account(id: "home"), work = account()
        let batch = [home, work]
        XCTAssertNil(alerts.betweenMailboxes("work", in: [work]))
        XCTAssertNil(alerts.betweenMailboxes("work", in: batch))
        XCTAssertNil(alerts.betweenMailboxes("home", in: batch, continuing: [home]))
        XCTAssertTrue(engine.sent.isEmpty)

        due(second, old)
        await alerts.betweenMailboxes("work", in: batch, continuing: [home])?.value
        XCTAssertEqual(center.posts, [name(second)])
    }

    func testANewAlertWaitsForASyncAndAReplySettlesIt() async {
        due(first, old, in: "home")
        due(second, old, in: "work")
        var asked = [Set<String>](), waiting: Set = ["home", "work"]
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, _ in
            asked.append(due)
            return due.intersection(waiting)
        }
        await alerts.reconcile()
        XCTAssertEqual(asked, [["home", "work"]])
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)

        // One mailbox is done. The other still waits.
        waiting = ["home"]
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(second)])

        engine.boxes["home"] = .init(enabled: true)
        waiting = []
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(second)])
    }

    func testCheckingOneMailboxDoesNotHoldUpTheOthers() async {
        due(first, old, in: "home")
        due(second, old)
        alerts.beginChecking("work")
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first)])
        alerts.endChecking("work")
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first), name(second)])
    }

    func testAReplyThatArrivesDuringThePermissionCheckInvalidatesTheList() async {
        due(first, old)
        center.onPermission = { [self] in
            center.onPermission = nil
            alerts.beginChecking("work")
            engine.boxes["work"] = .init(enabled: true)
            alerts.endChecking("work")
        }
        await alerts.reconcile()
        XCTAssertEqual(engine.count("list"), 2)
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)
    }

    func testOnlyAnAlertThatCanBeShownAsksForASync() async {
        var asked = [Set<String>](), onScreen = [Set<String>]()
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, shown in
            asked.append(due)
            onScreen.append(shown)
            return []
        }
        engine.boxes["work"] = .init()
        engine.boxes["home"] = .init(enabled: true)
        await alerts.reconcile()
        center.status = .denied
        due(first, old, in: "home")
        await alerts.reconcile()
        XCTAssertEqual(asked, [[], []])
        XCTAssertEqual(onScreen, [[], []])

        center.status = .allowed
        await alerts.refreshPermission()
        await alerts.reconcile()
        XCTAssertEqual(asked.suffix(2), [["home"], []])
        XCTAssertEqual(onScreen.suffix(2), [[], ["home"]])
    }

    func testSyncsForAlertsAreSpacedOut() {
        var sync = AlertSync()
        let start = ContinuousClock.now
        func plan(_ seconds: Int) -> (hold: Set<String>, pull: Set<String>) {
            sync.plan(due: ["due"], shown: ["shown"], at: start.advanced(by: .seconds(seconds)))
        }
        XCTAssertEqual(plan(0).hold, ["due"])
        XCTAssertEqual(plan(0).pull, ["due", "shown"])
        // Also after a failure, so an offline mailbox still alerts.
        sync.finished("due", failure: "offline", at: start)
        sync.finished("shown", at: start)
        XCTAssertEqual(plan(119).hold, [])
        XCTAssertEqual(plan(119).pull, [])
        XCTAssertEqual(plan(120).hold, ["due"])
        XCTAssertEqual(plan(899).pull, ["due"])
        XCTAssertEqual(plan(900).pull, ["due", "shown"])

        let none = sync.plan(due: [], shown: [], at: start.advanced(by: .seconds(9000)))
        XCTAssertTrue(none.hold.isEmpty && none.pull.isEmpty)
    }

    func testARefusedSignInIsNotTriedAgainForAlerts() {
        var sync = AlertSync()
        let start = ContinuousClock.now, later = start.advanced(by: .seconds(9000))
        for code in ["unauthorized", "addressChanged"] {
            sync.finished("work", failure: code, at: start)
            XCTAssertTrue(sync.plan(due: ["work"], shown: ["work"], at: later).hold.isEmpty)
            XCTAssertTrue(sync.plan(due: ["work"], shown: ["work"], at: later).pull.isEmpty)
            sync.finished("work", at: start)
            XCTAssertEqual(sync.plan(due: ["work"], shown: [], at: later).hold, ["work"])
        }
    }

    func testReplyCheckRespectsBackoffAndSkipsSamplesWithoutConsultingTheOutbox() async throws {
        let now = Int64(Date().timeIntervalSince1970)
        let runs = Counter()
        func attempt(sample: Bool = false) async throws -> Bool {
            try await AlertSync.attempt(account(sample: sample), engine: engine) { runs.value += 1 }
        }
        engine.retryAfter = now + 600
        let limited = try await attempt()
        XCTAssertFalse(limited)
        engine.retryAfter = now - 600
        let resumed = try await attempt()
        XCTAssertTrue(resumed)
        let calls = engine.sent.count
        let sample = try await attempt(sample: true)
        XCTAssertFalse(sample)
        XCTAssertEqual(engine.sent.count, calls)
        XCTAssertEqual(engine.sent.compactMap { $0["op"] as? String }, ["status", "status"])
        XCTAssertEqual(runs.value, 1)
    }

    func testReplyCheckLeavesASuspendedMailboxAloneIfStatusIsUnavailable() async {
        engine.failures["status"] = MailFailure(code: "storage")
        let runs = Counter()
        do {
            try await AlertSync.attempt(account(), engine: engine) { runs.value += 1 }
            XCTFail("Expected an error")
        } catch { XCTAssertEqual((error as? MailFailure)?.code, "storage") }
        XCTAssertEqual(runs.value, 0)
    }

    func testAnAttemptEndsAtItsLimit() async {
        do {
            // Ends only by being cancelled.
            try await AlertSync.attempt(account(), engine: engine, limit: .milliseconds(1)) {
                try await Task.sleep(for: .seconds(3600))
            }
            XCTFail("Expected an error")
        } catch { XCTAssertTrue(error is CancellationError) }
    }

    private func account(id: String = "work", sample: Bool = false) -> MailAccount {
        MailAccount(id: id, provider: .gmail, email: "alex@northwind.example", name: "Alex", aliases: [],
                    signature: "", sample: sample)
    }

    // MARK: Races

    func testExpirationDuringTickWithdrawsObsoleteAlertsWithoutPostingUnverifiedMail() async {
        let workspace = Workspace()
        workspace.accounts = [account()]
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, shown in
            workspace.freshen(due: due, shown: shown)
        }
        center.visible = [name(first)]
        due(second, new)
        let tick = Gate()
        let background = Task {
            await tick.wait()
            await AlertSync.afterBackgroundTick(alerts: alerts) { XCTFail("Expired before refresh") }
        }
        await tick.reached()
        background.cancel()
        tick.open()
        await background.value
        XCTAssertEqual(center.withdrawals, [[name(first)]])
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)
    }

    func testBackgroundRefreshPostsBeforeExpirationDuringTheNextMailbox() async {
        let batch = [account(id: "home"), account()]
        due(first, old, in: "home")
        due(second, old)
        var sync = AlertSync()
        var now = ContinuousClock.now
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, shown in
            sync.plan(due: due, shown: shown, at: now).hold
        }
        let stalled = Gate()
        let background = Task {
            await AlertSync.afterBackgroundTick(alerts: alerts) {
                sync.finished("home", at: now)
                let interim = alerts.betweenMailboxes("home", in: batch)
                alerts.beginChecking("work")
                defer { alerts.endChecking("work") }
                await interim?.value
                await stalled.wait()
            }
        }
        await stalled.reached()
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.boxes["home"]?.acknowledged, old)
        XCTAssertNil(engine.boxes["work"]?.acknowledged)

        background.cancel()
        // Time can pass while suspended before cleanup gets to run.
        now = now.advanced(by: .seconds(121))
        stalled.open()
        await background.value
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertEqual(engine.count("acknowledge"), 1)
    }

    func testExpirationBetweenMailboxesOnlyReleasesTheAttemptedOne() async {
        due(first, old, in: "home")
        due(second, old)
        var sync = AlertSync()
        alerts = ReminderAlerts(engine: engine, center: center, store: .mail) { due, shown in
            sync.plan(due: due, shown: shown).hold
        }
        let between = Gate()
        let background = Task {
            await AlertSync.afterBackgroundTick(alerts: alerts) {
                sync.finished("home", failure: "offline")
                await between.wait()
                if !Task.isCancelled { sync.finished("work") }
            }
        }
        await between.reached()
        background.cancel()
        between.open()
        await background.value
        XCTAssertEqual(center.posts, [name(first)])
        XCTAssertNil(engine.boxes["work"]?.acknowledged)
        sync.finished("work")
        await alerts.reconcile()
        XCTAssertEqual(center.posts, [name(first), name(second)])
    }

    private func suspendFinalPermission() -> Gate {
        let permission = Gate()
        // The first check decides whether to sync. The second precedes delivery.
        center.onPermission = { [self] in center.onPermission = { await permission.wait() } }
        return permission
    }

    func testDismissalDuringFinalPermissionDoesNotPostOrBlockAnotherMailbox() async {
        due(first, old, in: "home")
        due(second, old)
        let permission = suspendFinalPermission()
        let running = Task { await alerts.reconcile() }
        await permission.reached()
        engine.boxes["home"] = .init(enabled: true)
        permission.open()
        await running.value
        XCTAssertEqual(center.posts, [name(second)])
        XCTAssertEqual(engine.count("acknowledge"), 1)
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, old)
    }

    func testReschedulingDuringFinalPermissionOnlyPostsTheReplacement() async {
        due(first, old)
        let permission = suspendFinalPermission()
        let running = Task { await alerts.reconcile() }
        await permission.reached()
        due(second, new)
        permission.open()
        await running.value
        XCTAssertEqual(center.posts, [name(second)])
        XCTAssertEqual(engine.boxes["work"]?.acknowledged, new)
    }

    func testUndoDuringFinalPermissionCanLeaveOnlyAlreadyAcknowledgedMail() async {
        due(first, old)
        let permission = suspendFinalPermission()
        let running = Task { await alerts.reconcile() }
        await permission.reached()
        engine.boxes["work"] = .init(enabled: true, id: first, revision: new, acknowledged: new)
        permission.open()
        await running.value
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)
    }

    func testOptOutDuringFinalPermissionPreventsDelivery() async {
        due(first, old)
        let permission = suspendFinalPermission(), saved = Gate()
        engine.onSet = { saved.signal() }
        let running = Task { await alerts.reconcile() }
        await permission.reached()
        let off = alerts.set(false, for: "work")
        await saved.reached()
        permission.open()
        await off.value
        await running.value
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertTrue(center.posts.isEmpty)
        XCTAssertEqual(engine.count("acknowledge"), 0)
    }

    func testDismissalWhilePostingWithdrawsAnAcceptedAlert() async {
        due(first, old)
        let post = Gate()
        center.onPost = { await post.wait() }
        let running = Task { await alerts.reconcile() }
        await post.reached()
        engine.boxes["work"] = .init(enabled: true)
        post.open()
        await running.value
        XCTAssertEqual(center.withdrawals, [[name(first)]])
        XCTAssertTrue(center.visible.isEmpty)
        XCTAssertNil(engine.boxes["work"]?.acknowledged)
    }

    func testOptOutCommittedDuringDeliveryWithdrawsTheLatePost() async {
        due(first, old)
        let post = Gate(), saved = Gate()
        center.onPost = { await post.wait() }
        engine.onSet = { saved.signal() }
        let running = Task { await alerts.reconcile() }
        await post.reached()
        let off = alerts.set(false, for: "work")
        await saved.reached()
        post.open()
        await off.value
        await running.value
        XCTAssertFalse(alerts.isOn("work"))
        XCTAssertEqual(center.withdrawals, [[name(first)]])
        XCTAssertTrue(center.visible.isEmpty)
        XCTAssertNil(engine.boxes["work"]?.acknowledged)
    }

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
        XCTAssertLessThanOrEqual(engine.count("list"), 4)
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
private final class Counter { var value = 0 }

@MainActor
private final class Gate {
    private var isOpen = false, isReached = false

    func open() { isOpen = true }
    func signal() { isReached = true }
    func wait() async {
        signal()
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

/// Recovery after a provider limit or a spent read budget, on a clock the test controls.
@MainActor
final class SyncRecoveryTests: XCTestCase {
    private let start = Date(timeIntervalSince1970: 1_800_000_000)
    private let limited = MailFailure(code: "rateLimited")
    private var mail: Workspace!

    override func setUp() async throws {
        mail = Workspace()
        mail.accounts = [account("work"), account("home")]
    }

    private func account(_ id: String, email: String? = nil) -> MailAccount {
        MailAccount(id: id, provider: .gmail, email: email ?? "\(id)@example.test", name: id, aliases: [],
                    signature: "", sample: false)
    }

    private func at(_ seconds: Double) -> Date { start.addingTimeInterval(seconds) }
    private func epoch(_ seconds: Double) -> Int64 { Int64(at(seconds).timeIntervalSince1970) }

    private func status(_ retryAfter: Int64? = nil, outgoing: String? = nil) -> MailStatus {
        MailStatus(incomplete: true, offline: false, localAI: false, deviceModel: nil, pending: 0, failed: 0,
                   outgoingError: outgoing, conflicts: [], retryAfter: retryAfter)
    }

    private func page(resumeAt: Int64? = nil, outgoing: String? = nil) -> ProviderResult {
        ProviderResult(more: false, changed: 0, incomplete: true, outgoingError: outgoing, resumeAt: resumeAt)
    }

    private func text(_ code: String) -> String? { MailFailure(code: code).errorDescription }

    func testOnlyCompletedRefreshTimesForConnectedAccountsAreVisible() {
        let work = account("work")
        var state = status(123, outgoing: "offline")
        XCTAssertNil(state.lastSync(for: work, at: start))
        for invalid in [Int64.min, -1, 0, epoch(1), .max] {
            state.lastSyncedAt = invalid
            XCTAssertNil(state.lastSync(for: work, at: start))
        }
        state.lastSyncedAt = epoch(-60)
        let mailbox = MailStatus.Check(date: at(-60), inbox: false)
        XCTAssertEqual(state.lastSync(for: work, at: start), mailbox)
        XCTAssertTrue(mailbox.note(at: start)?.hasPrefix("Last synced ") == true)
        for invalid in [Int64.min, -1, 0, epoch(1), .max] {
            state.inboxCheckedAt = invalid
            XCTAssertEqual(state.lastSync(for: work, at: start), mailbox)
        }
        // Archive finished after Inbox. Show when the Inbox was checked.
        state.inboxCheckedAt = epoch(-90)
        let inbox = MailStatus.Check(date: at(-90), inbox: true)
        XCTAssertEqual(state.lastSync(for: work, at: start), inbox)
        XCTAssertTrue(inbox.note(at: start)?.hasPrefix("Inbox checked ") == true)
        XCTAssertNil(inbox.note(at: at(-100)))
        state.lastSyncedAt = nil
        XCTAssertEqual(state.lastSync(for: work, at: start), inbox)
        let sample = MailAccount(id: "work", provider: .gmail, email: work.email,
                                 name: "Sample", aliases: [], signature: "", sample: true)
        XCTAssertNil(state.lastSync(for: sample, at: start))
    }

    func testLaunchAndRefreshUseEachMailboxsLastCheck() {
        let outlook = MailAccount(id: "ms", provider: .graph, email: "me@example.test", name: "Me",
                                  aliases: [], signature: "", sample: false)
        let gmail = account("home")
        let sample = MailAccount(id: "sample", provider: .graph, email: "sample@example.test", name: "Sample",
                                 aliases: [], signature: "", sample: true)
        let accounts = [gmail, outlook, sample]
        var recovery = SyncRecovery()
        func due(_ second: Double, background: Bool = false, returning: Bool = false) -> Set<String> {
            recovery.due(accounts, at: at(second), background: background, returning: returning)
        }
        XCTAssertEqual(due(0), ["home", "ms"])
        recovery.succeeded(outlook, more: false, resumeAt: nil, at: start)
        recovery.succeeded(gmail, more: false, resumeAt: nil, at: at(1))
        XCTAssertEqual(due(2, returning: true), [])
        XCTAssertEqual(due(4, returning: true), ["home", "ms"])
        XCTAssertEqual(due(14), [])
        XCTAssertEqual(due(15), ["ms"])
        XCTAssertEqual(due(29, background: true), [])
        XCTAssertEqual(due(30, background: true), ["ms"])
        XCTAssertEqual(due(31), ["ms", "home"])
        recovery.succeeded(outlook, more: false, resumeAt: nil, at: at(60))
        XCTAssertEqual(due(61, background: true), ["home"])
        XCTAssertEqual(due(-10), ["home", "ms"])
    }

    func testFirstOfflineCheckRetriesIfWifiReturnsWithoutARouteChange() {
        let work = MailAccount(id: "work", provider: .graph, email: "jules@example.test",
                               name: "Work", aliases: [], signature: "", sample: false)
        let personal = account("personal")
        for background in [true, false] {
            var recovery = SyncRecovery()
            func due(_ second: Double) -> Set<String> {
                recovery.due([work, personal], at: at(second), background: background, returning: false)
            }
            recovery.failed(personal, code: "unauthorized", retryAfter: nil, at: start)
            recovery.failed(work, code: "offline", retryAfter: nil, at: start, inboxFirst: true)
            XCTAssertEqual(due(5), [])
            XCTAssertEqual(due(10), ["work"])
            XCTAssertTrue(recovery.retryInbox(work))
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(10))
            XCTAssertEqual(due(20), [])
            XCTAssertEqual(due(59), [])
            XCTAssertEqual(due(60), ["personal", "work"])
            XCTAssertEqual(due(70), ["personal", "work"])
            recovery.succeeded(work, more: false, resumeAt: nil, at: at(71))
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(72))
            XCTAssertFalse(due(81).contains("work"))
            XCTAssertTrue(due(82).contains("work"))
        }
    }

    func testAnEarlyRetryNeverPostponesTheOrdinaryCheckOrSpinsAfterALongRequest() {
        let work = account("work")
        for (finished, next) in [(10.0, 60.0), (48, 60), (60, 120), (79, 139)] {
            var recovery = SyncRecovery()
            func due(_ second: Double) -> Set<String> {
                recovery.due([work], at: at(second), background: false, returning: false)
            }
            recovery.failed(work, code: "offline", retryAfter: nil, at: start)
            XCTAssertEqual(due(10), ["work"])
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(finished))
            XCTAssertEqual(due(next - 1), [])
            XCTAssertEqual(due(next), ["work"])
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(next))
            XCTAssertEqual(due(next + 59), [])
            XCTAssertEqual(due(next + 60), ["work"])
        }
    }

    func testReturningWhileOfflineKeepsTheOriginalRetryTime() {
        let work = account("work")
        for resume in [25.0, 55.0] {
            var recovery = SyncRecovery()
            func due(_ second: Double) -> Set<String> {
                recovery.due([work], at: at(second), background: false, returning: false)
            }
            recovery.failed(work, code: "offline", retryAfter: nil, at: start)
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(10))
            recovery.connectionReturned()
            XCTAssertEqual(recovery.due([work], at: at(resume), background: false, returning: true), ["work"])
            recovery.failed(work, code: "offline", retryAfter: nil, at: at(resume))
            let next = min(60, resume + 10)
            XCTAssertEqual(due(next - 1), [])
            XCTAssertEqual(due(next), ["work"])
            if next < 60 {
                recovery.failed(work, code: "offline", retryAfter: nil, at: at(next))
                XCTAssertEqual(due(59), [])
                XCTAssertEqual(due(60), ["work"])
            }
        }
    }

    func testOfflineRetryKeepsBothProviderAndReadBudgetDeadlines() {
        let work = account("work"), personal = account("personal")
        var recovery = SyncRecovery()
        recovery.failed(work, code: "rateLimited", retryAfter: epoch(80), at: start)
        recovery.succeeded(personal, more: true, resumeAt: epoch(120), at: start)
        for account in [work, personal] {
            recovery.failed(account, code: "offline", retryAfter: nil, at: at(1))
        }
        for returning in [false, true] {
            let due = recovery.due([work, personal], at: at(65), background: true, returning: returning)
            XCTAssertTrue(due.isEmpty)
        }
        XCTAssertEqual(recovery.takeDue(at: at(80)), ["work"])
        XCTAssertEqual(recovery.takeDue(at: at(120)), ["personal"])
    }

    func testReturningOrWakingRespectsBothRetryAndQuotaDeadlines() {
        let work = account("work"), home = account("home")
        var recovery = SyncRecovery()
        recovery.failed(work, code: "rateLimited", retryAfter: epoch(120), at: start)
        recovery.succeeded(home, more: true, resumeAt: epoch(60), at: start)
        let live = [work, home]
        XCTAssertEqual(recovery.due(live, at: at(59), background: false, returning: true), [])
        XCTAssertEqual(recovery.due(live, at: at(61), background: true, returning: true), ["home"])
        recovery.failed(home, code: "offline", retryAfter: nil, at: at(62))
        XCTAssertEqual(recovery.due(live, at: at(71), background: true, returning: false), [])
        XCTAssertEqual(recovery.due(live, at: at(72), background: true, returning: false), ["home"])
        recovery.failed(home, code: "offline", retryAfter: nil, at: at(72))
        XCTAssertEqual(recovery.due(live, at: at(119), background: true, returning: false), [])
        XCTAssertEqual(recovery.takeDue(at: at(120)), ["work"])
    }

    func testHistoryContinuesOnTheNextTickWithoutWakingAPausedMailbox() {
        let work = account("work"), home = account("home"), limited = account("limited")
        for background in [false, true] {
            var recovery = SyncRecovery()
            recovery.succeeded(work, more: true, resumeAt: nil, at: at(0.4), advancing: true)
            recovery.succeeded(home, more: true, resumeAt: epoch(60), at: at(0.6))
            recovery.failed(limited, code: "rateLimited", retryAfter: epoch(90), at: at(0.7))
            func due(_ second: Double) -> Set<String> {
                let now = at(second)
                let ready = recovery.due([work, home, limited], at: now, background: background, returning: false)
                return ready.union(recovery.takeDue(at: now))
            }
            XCTAssertEqual(due(0.8), [])
            XCTAssertEqual(due(5), ["work"])
            recovery.succeeded(work, more: true, resumeAt: nil, at: at(7.4), advancing: true)
            XCTAssertEqual(due(10), ["work"])
            recovery.succeeded(work, more: false, resumeAt: nil, at: at(10.8))
            XCTAssertEqual(due(15), [])
            XCTAssertEqual(recovery.takeDue(at: at(59)), [])
            XCTAssertEqual(recovery.takeDue(at: at(60)), ["home"])
            XCTAssertEqual(recovery.takeDue(at: at(90)), ["limited"])
        }
    }

    func testLocalPageDelayDoesNotFreezeWhenTheClockMovesBack() {
        let work = account("work"), home = account("home"), limited = account("limited")
        var recovery = SyncRecovery()
        recovery.succeeded(work, more: true, resumeAt: nil, at: at(600), advancing: true)
        recovery.succeeded(home, more: true, resumeAt: epoch(630), at: at(600))
        recovery.failed(limited, code: "rateLimited", retryAfter: epoch(690), at: at(600))
        for returning in [false, true] {
            XCTAssertEqual(recovery.due([work, home, limited], at: at(0),
                                        background: false, returning: returning), ["work"])
        }
    }

    func testLocalDelaysRestartAfterAFailedCheckFollowingAClockCorrection() {
        let work = account("work")
        for code in ["offline", "syncBusy"] {
            for retrying in [false, true] {
                var recovery = SyncRecovery()
                recovery.succeeded(work, more: true, resumeAt: nil, at: at(600), advancing: true)
                if retrying { XCTAssertEqual(recovery.takeDue(at: at(606)), ["work"]) }
                XCTAssertEqual(recovery.due([work], at: at(0), background: false, returning: false), ["work"])
                recovery.failed(work, code: code, retryAfter: nil, at: at(0))
                XCTAssertEqual(recovery.due([work], at: at(1), background: false, returning: false), [])
                XCTAssertEqual(recovery.due([work], at: at(1), background: false, returning: true),
                               code == "offline" ? ["work"] : [])
                XCTAssertEqual(recovery.takeDue(at: at(59)), [])
                XCTAssertEqual(recovery.takeDue(at: at(60)), ["work"])
            }
        }
    }

    func testTimerClaimsAClockCorrectionOnlyOnceAndKeepsExternalDeadlines() {
        let work = account("work"), home = account("home"), limited = account("limited")
        var recovery = SyncRecovery()
        recovery.succeeded(work, more: true, resumeAt: nil, at: at(600))
        recovery.succeeded(home, more: true, resumeAt: epoch(630), at: at(600))
        recovery.failed(limited, code: "rateLimited", retryAfter: epoch(690), at: at(600))
        XCTAssertEqual(recovery.takeDue(at: at(0)), ["work"])
        XCTAssertEqual(recovery.takeDue(at: at(1)), [])
        recovery.succeeded(work, more: false, resumeAt: nil, at: at(2))
        XCTAssertEqual(recovery.takeDue(at: at(629)), [])
        XCTAssertEqual(recovery.takeDue(at: at(630)), ["home"])
        recovery.succeeded(home, more: false, resumeAt: nil, at: at(630))
        XCTAssertEqual(recovery.takeDue(at: at(690)), ["limited"])
    }

    func testOnlyAdvancingHistoryShortensThePageWait() {
        let work = account("work"), home = account("home")
        let ready = ProviderResult(more: true, changed: 0, incomplete: true, historyReady: true)
        mail.syncSucceeded(work, ready, now: at(0.4))
        mail.syncSucceeded(home, .init(more: true, changed: 0, incomplete: true), now: at(0.5))
        XCTAssertEqual(mail.dueForRecovery(at: at(2)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(5)), ["work"])
        XCTAssertEqual(mail.dueForRecovery(at: at(5.5)), ["home"])
        for held in [
            ProviderResult(more: true, changed: 1, incomplete: false),
            ProviderResult(more: true, changed: 1, incomplete: true, limited: true),
            ProviderResult(more: true, changed: 1, incomplete: true, outgoingError: "smtpLogin")
        ] {
            mail.syncSucceeded(work, held, now: at(10.4))
            XCTAssertEqual(mail.dueForRecovery(at: at(15)), [])
            XCTAssertEqual(mail.dueForRecovery(at: at(15.5)), ["work"])
        }
    }

    func testOfflineCheckAfterAnExpiredPageWaitGetsOneEarlyRetry() {
        let work = account("work")
        var recovery = SyncRecovery()
        func due(_ second: Double) -> Set<String> {
            recovery.due([work], at: at(second), background: true, returning: false)
        }
        recovery.succeeded(work, more: true, resumeAt: nil, at: start)
        XCTAssertEqual(recovery.takeDue(at: at(100)), ["work"])
        recovery.failed(work, code: "offline", retryAfter: nil, at: at(100))
        XCTAssertEqual(due(109), [])
        XCTAssertEqual(due(110), ["work"])
        recovery.failed(work, code: "offline", retryAfter: nil, at: at(110))
        XCTAssertEqual(due(120), [])
        XCTAssertEqual(due(159), [])
        XCTAssertEqual(recovery.takeDue(at: at(159)), [])
        XCTAssertEqual(due(160), ["work"])
        XCTAssertEqual(recovery.takeDue(at: at(160)), ["work"])
    }

    func testReconnectingSkipsTheLocalRetryDelayOnlyAfterAnOfflineAttempt() {
        let work = account("work")
        var recovery = SyncRecovery()
        func due(_ second: Double) -> Set<String> {
            recovery.due([work], at: at(second), background: true, returning: true)
        }
        recovery.failed(work, code: "rateLimited", retryAfter: epoch(60), at: start)
        XCTAssertEqual(due(59), [])
        XCTAssertEqual(recovery.takeDue(at: at(60)), ["work"])
        recovery.failed(work, code: "offline", retryAfter: nil, at: at(61))
        XCTAssertTrue(recovery.due([work], at: at(62), background: false, returning: false).isEmpty)
        XCTAssertEqual(due(62), ["work"])
        recovery.succeeded(work, more: true, resumeAt: epoch(180), at: at(63))
        recovery.failed(work, code: "offline", retryAfter: nil, at: at(64))
        XCTAssertEqual(due(65), [])
        XCTAssertEqual(due(180), ["work"])
    }

    func testReconnectAndChangedMailboxDoNotWaitForARegularCheck() {
        let old = account("work"), new = account("work", email: "other@example.test")
        var recovery = SyncRecovery()
        recovery.failed(old, code: "offline", retryAfter: nil, at: start)
        XCTAssertEqual(recovery.due([old], at: at(4), background: true, returning: false), [])
        XCTAssertEqual(recovery.due([old], at: at(4), background: true, returning: true), ["work"])
        recovery.keep([new])
        XCTAssertEqual(recovery.due([new], at: at(4), background: true, returning: false), ["work"])
    }

    func testAlertCheckPublishesTheProviderPauseAndClearsItOnRecovery() throws {
        let work = account("work")
        var held = status(epoch(1200))
        held.historyPending = true
        mail.incomplete = true
        mail.repliesCheckFailed(work, limited, status: held, now: start)
        let issue = try XCTUnwrap(mail.syncIssuesInScope(at: at(5)).first)
        XCTAssertEqual(issue.account, work)
        XCTAssertEqual(issue.symbol, "clock")
        XCTAssertEqual(issue.pause, at(1200))
        XCTAssertTrue(issue.displayMessage.hasPrefix("Refresh paused until "))
        XCTAssertEqual(mail.historyProgress(work, at: at(10))?.state, .paused)
        XCTAssertTrue(mail.syncIssuesInScope(at: at(1199)).first?.isProviderPause == true)
        XCTAssertNil(mail.syncIssuesInScope(at: at(1200)).first?.pause)
        XCTAssertEqual(mail.dueForRecovery(at: at(1200)), ["work"])
        mail.repliesChecked(work, page(), status: status(), now: at(1201))
        XCTAssertTrue(mail.syncIssuesInScope(at: at(1201)).isEmpty)
        XCTAssertNil(mail.historyProgress(work, at: at(1201)))
    }

    func testSuccessfulAlertDuringProviderHoldAllowsPendingChangesToResume() {
        let work = account("work")
        mail.repliesCheckFailed(work, limited, status: status(epoch(1200)), now: start)
        XCTAssertEqual(mail.pausedByProvider(at: at(599)), ["work"])
        mail.repliesChecked(work, page(), status: status(), now: at(600))
        XCTAssertTrue(mail.pausedByProvider(at: at(600)).isEmpty)
        XCTAssertTrue(mail.syncIssuesInScope(at: at(600)).isEmpty)
        XCTAssertEqual(mail.dueForRecovery(at: at(600)), ["work"])
    }

    func testAnExpiredPauseDoesNotDisableTheAccountsActionForASendingError() throws {
        let work = account("work")
        mail.repliesCheckFailed(work, limited, status: status(epoch(600), outgoing: "smtpLogin"), now: start)
        let shown = try XCTUnwrap(mail.syncIssuesInScope(at: at(1)).first)
        XCTAssertNotNil(shown.pause)
        mail.repliesChecked(work, page(), status: status(nil, outgoing: "smtpLogin"), now: at(2))
        XCTAssertNil(mail.visibleSyncIssue?.pause)
        mail.recoverInbox(shown, with: .settings)
        XCTAssertEqual(mail.syncSettingsAccount, work.id)
    }

    func testAlertProviderHoldKeepsTheSendingIssueAndIgnoresReplacedMailboxes() throws {
        let work = account("work")
        mail.repliesCheckFailed(work, limited, status: status(epoch(600), outgoing: "smtpLogin"), now: start)
        let issue = try XCTUnwrap(mail.syncIssuesInScope(at: at(1)).first)
        XCTAssertEqual(issue.displayMessage, text("smtpLogin"))
        XCTAssertEqual(issue.pause, at(600))
        XCTAssertNotNil(issue.pauseLabel)
        XCTAssertFalse(issue.isProviderPause)
        mail.accounts = [account("work", email: "new@example.test")]
        mail.repliesCheckFailed(work, limited, status: status(epoch(900)), now: at(2))
        XCTAssertTrue(mail.syncIssuesInScope(at: at(3)).isEmpty)
        XCTAssertTrue(mail.pausedByProvider(at: at(3)).isEmpty)
    }

    func testProviderDeadlineIsTakenOnceAndLeavesTheOtherMailboxAlone() {
        mail.syncFailed(account("work"), limited, status: status(epoch(20)), now: start)
        XCTAssertEqual(mail.syncIssues["work"], text("rateLimited"))
        XCTAssertNil(mail.syncIssues["home"])
        XCTAssertEqual(mail.pausedByProvider(at: at(19)), ["work"])
        XCTAssertEqual(mail.dueForRecovery(at: at(19)), [])
        XCTAssertEqual(mail.pausedByProvider(at: at(20)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(20)), ["work"])
        XCTAssertEqual(mail.dueForRecovery(at: at(20)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(25)), [])

        mail.syncSucceeded(account("work"), page(), now: at(26))
        XCTAssertNil(mail.syncIssues["work"])
        XCTAssertEqual(mail.dueForRecovery(at: at(9000)), [])
    }

    func testMailboxesWaitForTheirOwnDeadlines() {
        mail.syncFailed(account("work"), limited, status: status(epoch(300)), now: start)
        mail.syncFailed(account("home"), limited, status: status(epoch(10)), now: start)
        XCTAssertEqual(mail.dueForRecovery(at: at(10)), ["home"])
        // A second limit replaces the first one.
        mail.syncFailed(account("home"), limited, status: status(epoch(400)), now: at(11))
        XCTAssertEqual(mail.dueForRecovery(at: at(300)), ["work"])
        XCTAssertEqual(mail.pausedByProvider(at: at(300)), ["home"])
    }

    func testMissingOrPastDeadlineWaitsAMinute() {
        for value in [nil, status(), status(epoch(-5)), status(epoch(0))] {
            mail.syncFailed(account("work"), limited, status: value, now: start)
            XCTAssertEqual(mail.dueForRecovery(at: at(59)), [])
            XCTAssertEqual(mail.dueForRecovery(at: at(60)), ["work"])
        }
        mail.syncSucceeded(account("work"), page(resumeAt: epoch(-5)), now: start)
        XCTAssertEqual(mail.dueForRecovery(at: at(59)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(60)), ["work"])
    }

    func testOfflineRecoveryIsRepeatedAndARefusedSignInIsNot() {
        mail.syncFailed(account("work"), limited, status: status(epoch(20)), now: start)
        XCTAssertEqual(mail.dueForRecovery(at: at(20)), ["work"])
        mail.syncFailed(account("work"), MailFailure(code: "offline"), now: at(100))
        XCTAssertEqual(mail.syncIssues["work"], text("offline"))
        // The usual refresh is not held back while offline.
        XCTAssertEqual(mail.pausedByProvider(at: at(101)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(159)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(160)), ["work"])
        mail.syncFailed(account("work"), MailFailure(code: "unauthorized"), now: at(161))
        XCTAssertEqual(mail.dueForRecovery(at: at(9000)), [])
        // Without a limit first, being offline schedules nothing.
        mail.syncFailed(account("home"), MailFailure(code: "offline"), now: start)
        XCTAssertEqual(mail.dueForRecovery(at: at(9000)), [])
    }

    func testReadBudgetResumesWithoutAnIssueOrAPause() throws {
        let json = #"{"more":false,"changed":2,"incomplete":true,"resumeAt":\#(epoch(30))}"#
        let data = try JSONDecoder().decode(ProviderResult.self, from: Data(json.utf8))
        mail.syncSucceeded(account("work"), data, now: start)
        XCTAssertNil(mail.syncIssues["work"])
        XCTAssertNil(mail.visibleSyncIssue)
        XCTAssertEqual(mail.pausedByProvider(at: at(1)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(29)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(30)), ["work"])

        let plain = try JSONDecoder().decode(ProviderResult.self, from: Data(#"{"more":false,"changed":0}"#.utf8))
        XCTAssertNil(plain.resumeAt)
    }

    func testOutgoingProblemStaysVisible() {
        mail.syncFailed(account("work"), limited, status: status(epoch(20), outgoing: "smtpLogin"), now: start)
        XCTAssertEqual(mail.syncIssues["work"], text("smtpLogin"))
        XCTAssertEqual(mail.dueForRecovery(at: at(20)), ["work"])
        mail.syncSucceeded(account("work"), page(resumeAt: epoch(80), outgoing: "smtpUnavailable"), now: at(21))
        XCTAssertEqual(mail.syncIssues["work"], text("smtpUnavailable"))
        XCTAssertEqual(mail.dueForRecovery(at: at(80)), ["work"])
    }

    func testResumedPassKeepsRunningUntilTheLastPage() {
        mail.syncFailed(account("work"), limited, status: status(epoch(10)), now: start)
        XCTAssertEqual(mail.dueForRecovery(at: at(10)), ["work"])
        let more = ProviderResult(more: true, changed: 1, incomplete: true)
        mail.syncSucceeded(account("work"), more, now: at(12))
        XCTAssertEqual(mail.dueForRecovery(at: at(13)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(14)), ["work"])
        XCTAssertEqual(mail.dueForRecovery(at: at(17)), [])
        mail.syncSucceeded(account("work"), page(), now: at(18))
        XCTAssertEqual(mail.dueForRecovery(at: at(9000)), [])
    }

    func testAlertCheckResumesPendingEditsButKeepsABudgetPause() {
        mail.syncFailed(account("work"), limited, status: status(epoch(20)), now: start)
        mail.repliesChecked(account("work"), page(), status: nil, now: at(5))
        XCTAssertEqual(mail.syncIssues["work"], text("rateLimited"))
        mail.repliesChecked(account("work"), page(), status: status(outgoing: "smtpLogin"), now: at(21))
        XCTAssertEqual(mail.syncIssues["work"], text("smtpLogin"))
        XCTAssertEqual(mail.dueForRecovery(at: at(21)), ["work"])
        mail.syncSucceeded(account("work"), page(), now: at(22))

        mail.syncSucceeded(account("home"), page(resumeAt: epoch(30)), now: start)
        mail.repliesChecked(account("home"), page(), status: status(), now: at(5))
        XCTAssertEqual(mail.dueForRecovery(at: at(29)), [])
        XCTAssertEqual(mail.dueForRecovery(at: at(30)), ["home"])

        // An alert's check leaves an unrelated notice as it was.
        mail.syncIssues["work"] = "Sign in again."
        mail.repliesChecked(account("work"), page(), status: nil, now: at(40))
        XCTAssertEqual(mail.syncIssues["work"], "Sign in again.")
    }

    func testRemovalAndAddressChangeForgetTheDeadline() {
        for id in ["work", "home"] {
            mail.syncFailed(account(id), limited, status: status(epoch(20)), now: start)
        }
        mail.accounts = [account("work", email: "new@example.test")]
        mail.syncIssues = [:]
        XCTAssertEqual(mail.pausedByProvider(at: at(1)), [])
        // A late answer for the old address is not about this mailbox any more.
        mail.syncFailed(account("work"), limited, status: status(epoch(20)), now: at(2))
        mail.syncSucceeded(account("home"), page(resumeAt: epoch(20)), now: at(2))
        XCTAssertTrue(mail.syncIssues.isEmpty)
        XCTAssertEqual(mail.dueForRecovery(at: at(9000)), [])
    }

    func testOtherAccountChangesKeepTheDeadline() {
        mail.syncFailed(account("work"), limited, status: status(epoch(20)), now: start)
        mail.accounts = [MailAccount(id: "work", provider: .gmail, email: "work@example.test", name: "Alex",
                                     aliases: ["alex@example.test"], signature: "Alex", sample: false)]
        XCTAssertEqual(mail.dueForRecovery(at: at(20)), ["work"])
    }
}

@MainActor
private final class FakeCenter: AlertCenter {
    var status = AlertPermission.allowed
    var answer = AlertPermission.allowed
    var refusal: Error?
    var visible = Set<String>()
    var onPrompt: (() async -> Void)?
    var onPermission: (() async -> Void)?
    var onPost: (() async -> Void)?
    /// The system can still list an alert after it was asked to remove it.
    var ignoredWithdrawals = 0
    private(set) var posts = [String]()
    private(set) var withdrawals = [[String]]()
    private(set) var log = [String]()

    func permission() async -> AlertPermission {
        log.append("permission")
        await onPermission?()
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
        withdrawals.append(identifiers)
        guard ignoredWithdrawals == 0 else { return ignoredWithdrawals -= 1 }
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
    var onSet: (() -> Void)?
    /// Acknowledgements that fail, by mailbox.
    var refused = [String: Error]()
    var retryAfter: Int64?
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

    private func respond<Q: Encodable>(_ command: Q) throws -> Any {
        let request = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as? [String: Any]
        if let request, let op = request["op"] as? String, op == "status" {
            sent.append(request)
            if let failure = failures[op] { throw failure }
            return ["incomplete": false, "offline": false, "localAI": false, "pending": 0, "failed": 0,
                    "conflicts": [String](), "retryAfter": retryAfter.map { $0 as Any } ?? NSNull()] as [String: Any]
        }
        guard let request, request["op"] as? String == "reminderAlerts", let action = request["action"] as? String else {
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
            return ["mailboxes": list] as [String: Any]
        }
        guard let account = request["accountId"] as? String, var box = boxes[account] else { throw MailFailure(code: "wrongAccount") }
        if action == "set" {
            box.enabled = request["enabled"] as? Bool ?? false
        } else {
            if let failure = refused[account] { throw failure }
            guard box.enabled, box.id == request["id"] as? String, box.revision == request["revision"] as? String else {
                throw MailFailure(code: "conflict")
            }
            box.acknowledged = box.revision
        }
        boxes[account] = box
        if action == "set" { onSet?() }
        return [String: Any]()
    }
}
