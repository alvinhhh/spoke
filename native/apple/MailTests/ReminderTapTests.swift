import UserNotifications
import XCTest
@testable import Spoke

@MainActor
final class ReminderTapTests: XCTestCase {
    private let id = String(repeating: "a", count: 32)
    private let other = String(repeating: "b", count: 32)
    private let store = ReminderAlerts.Store.sample

    private func tap(_ id: String, now: ContinuousClock.Instant = .now) throws -> ReminderTap {
        try XCTUnwrap(ReminderTap(action: UNNotificationDefaultActionIdentifier, identifier: store.prefix + id, now: now))
    }

    private func due(_ id: String, account: String = "work") -> ReminderAlertList.Mailbox {
        .init(accountId: account, enabled: true, id: id, revision: other, notify: false)
    }

    func testOnlyDefaultTapsOnExactOpaqueIdentifiersAreAccepted() throws {
        let name = store.prefix + id
        XCTAssertNil(ReminderTap(action: UNNotificationDismissActionIdentifier, identifier: name))
        XCTAssertNil(ReminderTap(action: "open", identifier: name))
        for invalid in [id, store.prefix + "work", name + ".", name.uppercased(), store.prefix + id.uppercased(),
                        "org.spoke.followup.foreign." + id] {
            XCTAssertNil(ReminderTap(action: UNNotificationDefaultActionIdentifier, identifier: invalid))
        }
        for store in ReminderAlerts.Store.allCases {
            let result = try XCTUnwrap(ReminderTap(action: UNNotificationDefaultActionIdentifier, identifier: store.prefix + id))
            XCTAssertEqual(result.store, store)
            XCTAssertEqual(result.id, id)
        }
    }

    func testMatchingIDMustBeEnabledUniqueAndInThisStore() throws {
        let tap = try self.tap(id)
        func account(sample: Bool) -> MailAccount {
            MailAccount(id: "work", provider: .gmail, email: "a@example.test", name: "A", aliases: [], signature: "", sample: sample)
        }
        let work = account(sample: true)
        let valid = ReminderAlertList(mailboxes: [due(id)])
        XCTAssertEqual(tap.mailbox(in: valid, accounts: [work]), "work")
        XCTAssertNil(tap.mailbox(in: valid, accounts: [account(sample: false)]))
        XCTAssertNil(tap.mailbox(in: valid, accounts: [work, work]))
        let bad: [[ReminderAlertList.Mailbox]] = [
            [], [due(other)], [due(id, account: "removed")], [due(id), due(id, account: "other")],
            [due(id), due(other)], [.init(accountId: "work", enabled: false, id: id, revision: other, notify: false)],
            [.init(accountId: "work", enabled: true, id: id, revision: nil, notify: false)]
        ]
        for rows in bad { XCTAssertNil(tap.mailbox(in: .init(mailboxes: rows), accounts: [work])) }
    }

    private func start(_ mail: Workspace) async throws -> TapLookup {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 23, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        mail.engine = engine
        mail.accounts = try await engine.call(.init(op: "sample"), lane: .write)
        mail.connected = true
        mail.loading = false
        return TapLookup(id: id)
    }

    func testColdTapWaitsForStoreAndConsumesAcknowledgedGroupOnce() async throws {
        let mail = Workspace(), first = try tap(id)
        mail.receiveReminderTap(first)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertNil(mail.engine)
        let lookup = try await start(mail)
        XCTAssertEqual(mail.readyReminderTap, first)
        await mail.openReminderTap(first, store: store, alerts: lookup.alerts)
        XCTAssertEqual(mail.folder, .reminders)
        XCTAssertEqual(mail.accountId, "work")
        XCTAssertTrue(mail.dueOnly)
        mail.navigate(.reminders, account: nil)
        XCTAssertFalse(mail.dueOnly)
        mail.receiveReminderTap(try tap(id))
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(lookup.calls, 1)
    }

    func testNativePanelDuringLookupRequiresFreshReminderBeforeOpening() async throws {
        let mail = Workspace(), first = try tap(id)
        let lookup = try await start(mail)
        mail.receiveReminderTap(first)
        var panel = false
        lookup.onList = {
            lookup.onList = nil
            panel = true
            lookup.id = self.other
        }
        await mail.openReminderTap(first, store: store, alerts: lookup.alerts) {
            defer { panel = false }
            return panel
        }
        XCTAssertEqual(lookup.calls, 2)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(mail.folder, .inbox)
    }

    func testExpiredWrongStoreAndReplacedTapsNeverLookUpMail() async throws {
        let mail = Workspace(), first = try tap(id), last = try tap(other)
        let lookup = try await start(mail)
        mail.receiveReminderTap(try tap(id, now: .now.advanced(by: .seconds(-121))))
        XCTAssertNil(mail.readyReminderTap)
        mail.receiveReminderTap(first)
        mail.receiveReminderTap(last)
        await mail.openReminderTap(first, store: store, alerts: lookup.alerts)
        XCTAssertEqual(mail.readyReminderTap, last)
        await mail.openReminderTap(last, store: .mail, alerts: lookup.alerts)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(lookup.calls, 0)
        XCTAssertEqual(mail.folder, .inbox)
    }

    func testDraftSearchAndModalPreserveTapAndRequireNewLookupAfterInterruption() async throws {
        let mail = Workspace(), tap = try self.tap(id)
        let lookup = try await start(mail)
        let engine = try XCTUnwrap(mail.engine), work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: work.id, mode: .new), lane: .write)
        draft.body = "Unsaved"
        mail.editor = EditorSession(engine: engine, draft: draft, account: work, sender: work.email, existing: false)
        mail.receiveReminderTap(tap)
        await mail.openReminderTap(tap, store: store, alerts: lookup.alerts)
        XCTAssertEqual(mail.editor?.draft.body, "Unsaved")
        mail.editor = nil
        mail.editingSearch = true
        XCTAssertNil(mail.readyReminderTap)
        mail.editingSearch = false
        mail.query = "invoice"
        XCTAssertNil(mail.readyReminderTap)
        mail.query = ""
        mail.working = true
        XCTAssertNil(mail.readyReminderTap)
        mail.working = false
        XCTAssertEqual(lookup.calls, 0)
        lookup.onList = { mail.sheet = .options }
        await mail.openReminderTap(tap, store: store, alerts: lookup.alerts)
        XCTAssertEqual(mail.sheet, .options)
        XCTAssertEqual(mail.folder, .inbox)
        mail.sheet = nil
        lookup.onList = nil
        lookup.id = other
        await mail.openReminderTap(tap, store: store, alerts: lookup.alerts)
        XCTAssertEqual(lookup.calls, 2)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(mail.folder, .inbox)
    }

    func testRefreshRetiringTheGroupDuringLookupForcesRevalidation() async throws {
        let mail = Workspace(), tap = try self.tap(id)
        let lookup = try await start(mail)
        let alerts = lookup.alerts
        mail.receiveReminderTap(tap)
        lookup.onList = {
            lookup.onList = nil
            alerts.beginChecking("work")
            alerts.endChecking("work")
            lookup.id = self.other
        }
        await mail.openReminderTap(tap, store: store, alerts: alerts)
        XCTAssertEqual(lookup.calls, 2)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(mail.folder, .inbox)
    }

    func testSessionEndingDuringValidationInvalidatesTheTap() async throws {
        let mail = Workspace(), tap = try self.tap(id)
        let lookup = try await start(mail)
        mail.receiveReminderTap(tap)
        lookup.onList = { mail.engine = nil }
        await mail.openReminderTap(tap, store: store, alerts: lookup.alerts)
        XCTAssertNil(mail.readyReminderTap)
        XCTAssertEqual(mail.folder, .inbox)
        XCTAssertNil(mail.accountId)
    }

    func testTapStopsPagingAtUpcomingRowsWithoutChangingRegularFollowUps() async throws {
        func row(_ id: String, _ due: Int64) -> MailRow {
            MailRow(accountId: "work", threadId: id, sender: "", subject: "", preview: "", at: 1, unread: false,
                    starred: false, count: 1, hasAttachments: false, category: "", reason: "", folder: "sent",
                    followUp: .init(draftId: id, revision: "r", due: due, recipient: nil, count: 1))
        }
        let due = row("due", 1), future = row("later", 4_000_000_000)
        let window = MailWindow(accountId: "work", view: .reminders, query: "", visible: 60, adding: nil, dueOnly: true)
        let page = try await window.load { request in
            XCTAssertEqual(request.accountId, "work")
            XCTAssertEqual(request.view?.rawValue, "followUps")
            return MailPage(rows: request.offset == 0 ? [due] : [future], more: true, incomplete: false, offline: false, version: 1)
        }
        XCTAssertEqual(page.rows, [due])
        XCTAssertFalse(page.more)
        let ordinary = MailWindow(accountId: "work", view: .reminders, query: "", visible: 60, adding: nil)
        let all = try await ordinary.load { _ in MailPage(rows: [due, future], more: false, incomplete: false, offline: false, version: 1) }
        XCTAssertEqual(all.rows, [due, future])
    }
}

@MainActor
private final class TapLookup: AccountEngine, AlertCenter {
    var id: String
    var onList: (() -> Void)?
    var calls = 0
    var alerts: ReminderAlerts { ReminderAlerts(engine: self, center: self, store: .sample) }
    init(id: String) { self.id = id }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        let json = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command))
        XCTAssertEqual(json as? [String: String], ["op": "reminderAlerts", "action": "list"])
        XCTAssertEqual(lane, .write)
        calls += 1
        let id = self.id
        onList?()
        return try JSONDecoder().decode(T.self, from: Data("""
        {"mailboxes":[{"accountId":"work","enabled":true,"id":"\(id)","revision":"\(id)","notify":false}]}
        """.utf8))
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws { XCTFail() }
    func permission() async -> AlertPermission { XCTFail(); return .denied }
    func requestPermission() async -> AlertPermission { XCTFail(); return .denied }
    func identifiers() async -> [String] { XCTFail(); return [] }
    func post(_ identifier: String) async throws { XCTFail() }
    func withdraw(_ identifiers: [String]) { XCTFail() }
}
