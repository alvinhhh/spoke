#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class FollowUpTests: XCTestCase {
    private let calendar: Calendar = {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(secondsFromGMT: 0)!
        return calendar
    }()
    // Noon in UTC.
    private let now = Date(unixSeconds: 1_790_078_400)
    private let hour: Int64 = 3600

    private func followUp(_ offset: Int64, draft: String = "draft", revision: String = "r1",
                          recipient: String? = "maya@paper.example") -> FollowUp {
        FollowUp(draftId: draft, revision: revision, due: now.unixSeconds + offset, recipient: recipient, count: 1)
    }

    private func row(_ id: String, _ followUp: FollowUp?, at: Int64 = 1) -> MailRow {
        MailRow(accountId: "work", threadId: id, sender: "Alex", subject: "Quote", preview: "", at: at, unread: false,
                starred: false, count: 1, hasAttachments: false, category: "", reason: "", folder: "sent",
                followUp: followUp)
    }

    private func json<T: Encodable>(_ value: T) throws -> NSDictionary {
        try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? NSDictionary)
    }

    // MARK: Contract

    func testListAsksForAllActiveFollowUpsAndDecodesOptionalRecipient() throws {
        XCTAssertEqual(try json(MailRequest(op: "list", view: .reminders)), ["op": "list", "view": "followUps"])
        XCTAssertEqual(MailView.reminders.title, "Follow-ups")

        func decode(_ extra: String) throws -> MailRow {
            try JSONDecoder().decode(MailRow.self, from: Data("""
            {"accountId":"work","threadId":"quote","sender":"Alex","subject":"Quote","preview":"","at":5,
             "unread":false,"starred":false,"count":2,"hasAttachments":false,"category":"","reason":"","folder":"sent"\(extra)}
            """.utf8))
        }
        let named = try decode(#","followUp":{"draftId":"d","revision":"r","due":90,"recipient":"maya@paper.example","count":2}"#)
        XCTAssertEqual(named.followUp, FollowUp(draftId: "d", revision: "r", due: 90, recipient: "maya@paper.example", count: 2))
        XCTAssertEqual(named.listName, "maya@paper.example")
        XCTAssertEqual(named.listDate, Date(unixSeconds: 90))
        // Never fall back to the sender, who is usually the user.
        let unnamed = try decode(#","followUp":{"draftId":"d","revision":"r","due":90,"recipient":null,"count":1}"#)
        XCTAssertEqual(unnamed.listName, "Recipient unavailable")
        let ordinary = try decode("")
        XCTAssertNil(ordinary.followUp)
        XCTAssertEqual(ordinary.listName, "Alex")
        XCTAssertEqual(ordinary.listDate, ordinary.date)
    }

    func testRequestsCarryOnlyTheFieldsOfTheirAction() async throws {
        let item = followUp(0)
        let key = MailKey(accountId: "work", threadId: "quote")
        var sent = [FollowUp.Request]()
        let done = try await item.change(in: key, to: nil) {
            sent.append($0)
            return .init(threadId: "quote", state: .dismissed, receipt: "a")
        }
        let later = try await item.change(in: key, to: Date(unixSeconds: 99)) {
            sent.append($0)
            return .init(threadId: "quote", state: .active, receipt: "b")
        }
        _ = try await FollowUpEdit(key: key, draftId: "draft", revision: "r1", send: {
            sent.append($0)
            return .init(threadId: "quote", state: .active)
        }).undo("b")
        XCTAssertEqual([done, later], ["a", "b"])
        let base: [String: Any] = ["op": "followUp", "accountId": "work"]
        let edit = base.merging(["threadId": "quote", "draftId": "draft", "revision": "r1"]) { $1 }
        XCTAssertEqual(try sent.map { try json($0) }, [
            edit.merging(["action": "dismiss"]) { $1 } as NSDictionary,
            edit.merging(["action": "reschedule", "due": 99]) { $1 } as NSDictionary,
            base.merging(["action": "undo", "receipt": "b"]) { $1 } as NSDictionary,
        ])
    }

    func testAMismatchedResultNeverOffersUndo() async {
        let key = MailKey(accountId: "work", threadId: "quote")
        for reply in [FollowUp.Change(threadId: "other", state: .dismissed, receipt: "a"),
                      .init(threadId: "quote", state: .active, receipt: "a"),
                      .init(threadId: "quote", state: .dismissed), .init(threadId: "quote", state: .dismissed, receipt: "")] {
            do {
                _ = try await followUp(0).change(in: key, to: nil) { _ in reply }
                XCTFail("Accepted \(reply)")
            } catch { XCTAssertEqual(error as? MailFailure, MailFailure(code: "conflict")) }
        }
    }

    // MARK: List

    func testDueAndUpcomingRowsHaveSeparateGroupsInDueOrder() {
        let offsets = [-49, -25, -1, 0, 1, 20, 24 * 9].map { Int64($0) * hour }
        let rows = offsets.enumerated().map { row(String($0), followUp($1), at: Int64(100 - $0)) }
        let groups = InboxDateGroup.group(rows, calendar: calendar, now: now)
        XCTAssertEqual(groups.map { $0.rows.map(\.threadId) }, [["0"], ["1"], ["2", "3"], ["4"], ["5"], ["6"]])
        XCTAssertEqual(Set(groups.map(\.id)).count, groups.count)
        let names = groups.map { $0.rows.first!.followUp!.dayName(at: now, calendar: calendar) }
        XCTAssertEqual(Array(names[1...4]), ["Due yesterday", "Due today", "Later today", "Tomorrow"])
        XCTAssertTrue(names[0].hasPrefix("Due "))
        XCTAssertFalse(names[5].hasPrefix("Due "))
        XCTAssertEqual(followUp(-25 * hour).dayName(at: now, short: true, calendar: calendar), "Yesterday")
        XCTAssertTrue(followUp(0).status(due: true).hasPrefix("Due "))
        XCTAssertEqual(followUp(1).status(due: false), followUp(1).date.composerText + " if no reply")
        XCTAssertFalse(followUp(0).status(due: true).contains("if no reply"))

        // The 1 PM row becomes due without a new page.
        let later = InboxDateGroup.group(rows, calendar: calendar, now: now.addingTimeInterval(3600))
        XCTAssertEqual(later[2].rows.map(\.threadId), ["2", "3", "4"])
    }

    func testARowThatMovedBetweenPagesCannotRepeatAGroup() {
        let rows = [Int64(1), 30, 2, 31].enumerated().map { row(String($0), followUp($1 * hour)) }
        let groups = InboxDateGroup.group(rows, calendar: calendar, now: now)
        XCTAssertEqual(groups.map { $0.rows.count }, [1, 3])
        XCTAssertEqual(groups.flatMap(\.rows), rows)
    }

    func testOrdinaryInboxHeadingsRollOverWithoutNewMail() throws {
        var local = calendar
        local.timeZone = try XCTUnwrap(TimeZone(identifier: "America/Los_Angeles"))
        // The clocks go back on this Sunday. 24 hours from the start is still Sunday.
        let morning = try Date("2026-11-01T07:00:00Z", strategy: .iso8601)
        let midnight = try Date("2026-11-02T08:00:00Z", strategy: .iso8601)
        let message = row("a", nil, at: morning.unixSeconds)
        XCTAssertEqual(FollowUp.nextChange(in: [message], after: morning, calendar: local), midnight)
        XCTAssertEqual(message.dayName(at: midnight.addingTimeInterval(-1), calendar: local), "Today")
        XCTAssertEqual(message.dayName(at: midnight, calendar: local), "Yesterday")
        XCTAssertNotEqual(message.dayName(at: midnight.addingTimeInterval(86400), calendar: local), "Yesterday")
    }

    func testClockWaitsForTheNextDueTimeOrMidnight() {
        XCTAssertNil(FollowUp.nextChange(in: [], after: now, calendar: calendar))
        XCTAssertEqual(FollowUp.nextChange(in: [row("a", nil)], after: now, calendar: calendar),
                       now.addingTimeInterval(12 * 3600))
        let rows = [row("a", followUp(-hour)), row("b", followUp(2 * hour)), row("c", followUp(40 * hour))]
        let first = FollowUp.nextChange(in: rows, after: now, calendar: calendar)
        XCTAssertEqual(first, now.addingTimeInterval(7200))
        XCTAssertEqual(FollowUp.nextChange(in: rows, after: first!, calendar: calendar), now.addingTimeInterval(12 * 3600))
    }

    func testDelaysUseLocalMorningAcrossDaylightSaving() throws {
        var local = calendar
        local.timeZone = try XCTUnwrap(TimeZone(identifier: "America/Los_Angeles"))
        let start = try Date("2026-10-31T22:00:00Z", strategy: .iso8601)
        XCTAssertEqual(FollowUp.Delay.hour.date(from: start, calendar: local), start.addingTimeInterval(3600))
        XCTAssertEqual(FollowUp.Delay.tomorrow.date(from: start, calendar: local),
                       try Date("2026-11-01T17:00:00Z", strategy: .iso8601))
    }

    func testRefreshFindsAMovedSelectionPastTheFirstPage() async throws {
        let rows = (0..<130).map { row(String($0), followUp(Int64($0) * hour)) }
        // The selected row still has its old due time, and its last message is newer than the others.
        let moved = row("100", followUp(0), at: 500)
        let window = MailWindow(accountId: nil, view: .reminders, query: "", visible: 60, adding: nil, retaining: moved)
        let page = try await window.load { request in
            let start = request.offset ?? 0, end = min(rows.count, start + (request.limit ?? 60))
            return MailPage(rows: Array(rows[start..<end]), more: end < rows.count, incomplete: false, offline: false, version: 1)
        }
        XCTAssertTrue(page.rows.contains { $0.threadId == "100" })
        XCTAssertEqual(page.rows.count, 120)
    }

    // MARK: Undo

    @MainActor
    private final class Mailman {
        var sent = [FollowUp.Request]()
        var thread = ""
        var receipt = "receipt"
        var refusal: MailFailure?
        var undoState = FollowUp.Change.State.active

        func send(_ request: FollowUp.Request) throws -> FollowUp.Change {
            sent.append(request)
            if let refusal { throw refusal }
            switch request.action {
            case .list: throw MailFailure(code: "invalid")
            case .dismiss: return .init(threadId: thread, state: .dismissed, receipt: receipt)
            case .reschedule: return .init(threadId: thread, state: .active, receipt: receipt)
            case .undo: return .init(threadId: thread, state: undoState)
            }
        }
    }

    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while mail.fetching || (mail.selection != nil && mail.messages.isEmpty) {
            if ContinuousClock.now >= deadline { throw MailFailure(code: "timeout") }
            await Task.yield()
        }
    }

    private func withInbox(_ test: @MainActor (Workspace, MailKey, Mailman) async throws -> Void) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let secret = Data(repeating: 39, count: 32).base64EncodedString()
        let engine = try await MailEngine.open(directory: directory, key: secret)
        mail.engine = engine
        try await mail.installSample()
        try await settle(mail)
        let key = try XCTUnwrap(mail.selection)
        let mailman = Mailman()
        mailman.thread = key.threadId
        try await test(mail, key, mailman)
        await engine.shutdown()
    }

    func testPaletteUndoTracksThePendingEditAcrossDismissalAndReceiptArrival() async throws {
        try await withInbox { mail, key, mailman in
            mail.changeFollowUp(followUp(0), in: key, to: nil) {
                mailman.receipt = "first"
                return try mailman.send($0)
            }
            mail.sheet = .commands
            let first = PaletteEntry(.undo, in: mail)
            XCTAssertEqual(first.resolve(in: mail), .undo)
            mail.afterSheet = .undo
            mail.sheet = nil

            // Both edits are queued on the same conversation, neither has a receipt yet.
            mail.changeFollowUp(followUp(hour, draft: "b", revision: "r2"), in: key, to: nil) {
                mailman.receipt = "second"
                return try mailman.send($0)
            }
            let second = PaletteEntry(.undo, in: mail)
            XCTAssertNil(PaletteSelection.selected(first).active(in: [second]))
            XCTAssertNil(first.resolve(in: mail))
            mail.sheetDismissed()
            XCTAssertNil(mail.afterSheet)

            mail.sheet = .commands
            mail.afterSheet = .undo
            mail.sheet = nil
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.action), [.dismiss, .dismiss])
            XCTAssertEqual(mail.undo, ["first", "second"])
            XCTAssertEqual(second.resolve(in: mail), .undo)
            XCTAssertEqual(PaletteSelection.selected(second).active(in: [PaletteEntry(.undo, in: mail)]), second)
            mail.sheetDismissed()
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.action), [.dismiss, .dismiss, .undo])
            XCTAssertEqual(mailman.sent.last?.receipt, "second")
            XCTAssertEqual(mail.undo, ["first"])
        }
    }

    func testImmediateUndoWaitsForItsReceiptAndASecondPressSendsNothing() async throws {
        try await withInbox { mail, key, mailman in
            let item = followUp(0)
            mail.changeFollowUp(item, in: key, to: nil) { try mailman.send($0) }
            XCTAssertTrue(mail.isChanging(item, in: key))
            mail.changeFollowUp(item, in: key, to: nil) { try mailman.send($0) }
            XCTAssertTrue(MailCommand.undo.available(in: mail))
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.action), [.dismiss, .undo])
            XCTAssertEqual(mailman.sent.last?.receipt, "receipt")
            XCTAssertEqual(mailman.sent.last?.accountId, key.accountId)
            XCTAssertFalse(mail.canUndo)
            XCTAssertFalse(mail.isChanging(item, in: key))
            XCTAssertEqual(mail.selection, key)
            XCTAssertNil(mail.failure)
        }
    }

    func testLaterKeepsTheSelectionAndOffersUndoInTheNotice() async throws {
        try await withInbox { mail, key, mailman in
            let version = mail.selectionVersion
            mail.changeFollowUp(followUp(0), in: key, to: now) { try mailman.send($0) }
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.due), [now.unixSeconds])
            XCTAssertEqual(mail.notice?.receipt, "receipt")
            XCTAssertEqual(mail.undo, ["receipt"])
            XCTAssertEqual(mail.selection, key)
            XCTAssertEqual(mail.selectionVersion, version)
            // The list has a new revision by now, but the old one is spent until Undo expires.
            XCTAssertTrue(mail.isChanging(followUp(0), in: key))
            XCTAssertFalse(mail.isChanging(followUp(0, revision: "r2"), in: key))

            mailman.undoState = .answered
            mail.undoLast("receipt")
            try await settle(mail)
            XCTAssertNil(mail.notice?.receipt)
            XCTAssertTrue(mail.notice?.message.contains("reply arrived") == true)
        }
    }

    func testARefusedChangeOrExpiredUndoLeavesNothingToRetry() async throws {
        try await withInbox { mail, key, mailman in
            mailman.refusal = MailFailure(code: "conflict")
            mail.changeFollowUp(followUp(0), in: key, to: nil) { try mailman.send($0) }
            try await settle(mail)
            XCTAssertFalse(mail.canUndo)
            XCTAssertNil(mail.notice)
            XCTAssertNotNil(mail.failure)

            mail.failure = nil
            mailman.refusal = nil
            mail.changeFollowUp(followUp(0), in: key, to: nil) { try mailman.send($0) }
            try await settle(mail)
            mailman.refusal = MailFailure(code: "conflict")
            mail.undoLast()
            try await settle(mail)
            XCTAssertFalse(mail.canUndo)
            XCTAssertNil(mail.notice)
            XCTAssertNotNil(mail.failure)
        }
    }

    func testAResultForAnotherFolderDoesNotAnnounceItself() async throws {
        try await withInbox { mail, key, mailman in
            mail.changeFollowUp(followUp(0), in: key, to: nil) { try mailman.send($0) }
            mail.navigate(.sent, account: nil)
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.action), [.dismiss])
            XCTAssertNil(mail.notice)
            XCTAssertTrue(mail.canUndo)
        }
    }

    func testPaletteReminderRejectsAnotherDraftOrRevisionOnTheSameRowAfterDismissal() async throws {
        try await withInbox { mail, key, _ in
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
            let first = followUp(0)
            mail.rows[index].followUp = first
            mail.readerPresented = true
            for command in [MailCommand.followUpDone, .followUpLater] {
                mail.threadFollowUps = nil
                mail.sheet = .commands
                let entry = PaletteEntry(command, in: mail)
                let selection = PaletteSelection.selected(entry)
                // The reader can confirm the row's reminder before replacing it.
                mail.threadFollowUps = ThreadFollowUps(key: key, items: [first])
                XCTAssertEqual(selection.active(in: [PaletteEntry(command, in: mail)]), entry)
                XCTAssertEqual(entry.resolve(in: mail), command)
                mail.afterSheet = command
                mail.sheet = nil
                for replacement in [followUp(0, draft: "b"), followUp(0, revision: "r2")] {
                    mail.threadFollowUps?.items = [replacement]
                    XCTAssertTrue(command.available(in: mail))
                    XCTAssertNil(selection.active(in: [PaletteEntry(command, in: mail)]))
                    XCTAssertNil(entry.resolve(in: mail))
                }
                mail.sheetDismissed()
                XCTAssertNil(mail.afterSheet)
                XCTAssertNil(mail.sheet)
                XCTAssertNil(mail.followUpTarget)
                XCTAssertFalse(mail.hasPendingEdits)
            }

            mail.sheet = .commands
            mail.afterSheet = .followUpLater
            mail.sheet = nil
            mail.sheetDismissed()
            XCTAssertEqual(mail.sheet, .followUp)
            XCTAssertEqual(mail.followUpTarget?.key, key)
            XCTAssertEqual(mail.followUpTarget?.followUp, followUp(0, revision: "r2"))
        }
    }

    func testCommandsNeedAFollowUpOnTheSelectedRow() async throws {
        try await withInbox { mail, key, _ in
            XCTAssertFalse(MailCommand.followUpDone.available(in: mail))
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
            mail.rows[index].followUp = followUp(0)
            XCTAssertTrue(MailCommand.followUpDone.available(in: mail))
            MailCommand.followUpLater.run(in: mail)
            XCTAssertEqual(mail.sheet, .followUp)
            XCTAssertEqual(mail.followUpTarget?.key, key)
            mail.sheet = nil
            mail.marked = [key]
            XCTAssertFalse(MailCommand.followUpLater.available(in: mail))
        }
    }

    // MARK: Reader

    func testReaderShowsEveryFollowUpInAnyFolderWithOneRead() async throws {
        try await withInbox { mail, key, _ in
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
            let first = followUp(0, draft: "a"), second = followUp(hour, draft: "b", revision: "r2")
            XCTAssertEqual(mail.folder, .inbox)
            XCTAssertEqual(mail.readerFollowUps(mail.rows[index]), [])

            var sent = [FollowUp.Request]()
            let visit = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(visit) { sent.append($0); return [first, second] }
            XCTAssertEqual(try sent.map { try json($0) }, [
                ["op": "followUp", "action": "list", "accountId": key.accountId, "threadId": key.threadId]
            ])
            XCTAssertEqual(mail.readerFollowUps(mail.rows[index]), [first, second])
            XCTAssertEqual(mail.followUpVisit, visit)

            // The row in the Follow-ups list shows at once, and the full list then replaces it.
            mail.threadFollowUps = nil
            mail.rows[index].followUp = first
            XCTAssertEqual(mail.readerFollowUps(mail.rows[index]), [first])
            await mail.loadFollowUps(visit) { _ in [] }
            XCTAssertEqual(mail.readerFollowUps(mail.rows[index]), [])
        }
    }

    func testFirstEmptyListLeavesTheReaderAloneAndLaterListsStillReplaceItems() async throws {
        try await withInbox { mail, _, _ in
            let visit = try XCTUnwrap(mail.followUpVisit)
            let row = try XCTUnwrap(mail.selectedRow)
            XCTAssertNil(row.followUp)
            await mail.loadFollowUps(visit) { _ in [] }
            XCTAssertNil(mail.threadFollowUps)
            let first = followUp(0)
            await mail.loadFollowUps(visit) { _ in [first] }
            XCTAssertEqual(mail.readerFollowUps(row), [first])
            await mail.loadFollowUps(visit) { _ in [] }
            XCTAssertEqual(mail.readerFollowUps(row), [])
        }
    }

    func testTheEngineAnswersTheListRequestAndClearsAnEarlierFailure() async throws {
        try await withInbox { mail, _, _ in
            let visit = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(visit) { _ in throw MailFailure(code: "internal") }
            XCTAssertEqual(mail.threadFollowUps?.failed, true)
            await mail.loadFollowUps(visit)
            XCTAssertNotNil(mail.threadFollowUps?.items)
            XCTAssertEqual(mail.threadFollowUps?.failed, false)
        }
    }

    func testNothingIsReadBeforeTheMessagesArrive() async throws {
        try await withInbox { mail, _, _ in
            let visit = try XCTUnwrap(mail.followUpVisit)
            mail.messages = []
            XCTAssertNil(mail.followUpVisit)
            await mail.loadFollowUps(visit) { _ in XCTFail("Read too early"); return [] }
            XCTAssertNil(mail.threadFollowUps)
        }
    }

    func testAListForAnEarlierVisitAccountStoreOrChangeIsDropped() async throws {
        let leave: [(String, @MainActor (Workspace, MailKey) -> Void)] = [
            ("selection", { mail, key in mail.selection = mail.rows.first { $0.id != key }?.id }),
            ("return", { mail, key in mail.selection = nil; mail.selection = key }),
            ("change", { mail, _ in mail.refreshFollowUps() }),
            ("mailbox", { mail, key in mail.navigate(.inbox, account: key.accountId) }),
            ("account", { mail, key in mail.accounts.removeAll { $0.id == key.accountId } }),
            ("store", { mail, _ in mail.engine = nil }),
        ]
        for (name, action) in leave {
            try await withInbox { mail, key, _ in
                let visit = try XCTUnwrap(mail.followUpVisit)
                await mail.loadFollowUps(visit) { _ in
                    action(mail, key)
                    return [self.followUp(0)]
                }
                XCTAssertNil(mail.threadFollowUps, name)
                XCTAssertNotEqual(mail.followUpVisit, visit, name)
            }
        }
    }

    func testAFailedReadKeepsWhatIsOnScreenAndCancellationSaysNothing() async throws {
        try await withInbox { mail, _, _ in
            let visit = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(visit) { _ in throw CancellationError() }
            XCTAssertNil(mail.threadFollowUps)

            let item = followUp(0)
            await mail.loadFollowUps(visit) { _ in [item] }
            await mail.loadFollowUps(visit) { _ in throw MailFailure(code: "internal") }
            XCTAssertEqual(mail.threadFollowUps?.items, [item])
            XCTAssertEqual(mail.threadFollowUps?.failed, true)
            // The same draft twice can't be a valid list.
            await mail.loadFollowUps(visit) { _ in [item, item] }
            XCTAssertEqual(mail.threadFollowUps?.items, [item])
            await mail.loadFollowUps(visit) { _ in [item] }
            XCTAssertEqual(mail.threadFollowUps?.failed, false)
        }
    }

    func testALaterFollowUpChangesOnItsOwnAndWaitsForANewListAfterUndo() async throws {
        try await withInbox { mail, key, mailman in
            let first = followUp(0, draft: "a"), second = followUp(hour, draft: "b", revision: "r2")
            let visit = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(visit) { _ in [first, second] }
            mail.changeFollowUp(second, in: key, to: nil) { try mailman.send($0) }
            XCTAssertTrue(mail.canChangeFollowUp(first, in: key, inReader: true))
            XCTAssertFalse(mail.canChangeFollowUp(second, in: key, inReader: true))
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.draftId), ["b"])
            XCTAssertEqual(mailman.sent.map(\.revision), ["r2"])
            XCTAssertEqual(mail.threadFollowUps?.items, [first])
            XCTAssertNotEqual(mail.followUpVisit, visit)

            mail.undoLast()
            try await settle(mail)
            // Undo gives the draft a new revision, so the old one can't be sent again.
            XCTAssertFalse(mail.canChangeFollowUp(second, in: key, inReader: true))
            let restored = followUp(hour, draft: "b", revision: "r3")
            let next = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(next) { _ in [first, restored] }
            XCTAssertTrue(mail.canChangeFollowUp(restored, in: key, inReader: true))
        }
    }

    func testANewerChangeToTheSameDraftReplacesItsUndo() async throws {
        try await withInbox { mail, key, mailman in
            mailman.receipt = "one"
            mail.changeFollowUp(followUp(0), in: key, to: now) { try mailman.send($0) }
            try await settle(mail)
            mailman.receipt = "other"
            mail.changeFollowUp(followUp(0, draft: "b", revision: "b1"), in: key, to: nil) { try mailman.send($0) }
            try await settle(mail)
            mailman.receipt = "two"
            mail.changeFollowUp(followUp(0, revision: "r2"), in: key, to: nil) { try mailman.send($0) }
            try await settle(mail)
            XCTAssertEqual(mail.undo, ["other", "two"])
        }
    }

    func testUndoStaysWithItsMailboxAndStore() async throws {
        try await withInbox { mail, key, mailman in
            let other = try XCTUnwrap(mail.accounts.first { $0.id != key.accountId })
            mail.changeFollowUp(followUp(0), in: key, to: nil) { try mailman.send($0) }
            try await settle(mail)
            mail.chooseFollowUpTime(.init(key: key, followUp: followUp(0, draft: "b", revision: "b1")))
            XCTAssertEqual(mail.sheet, .followUp)

            mail.navigate(.inbox, account: other.id)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.followUpTarget)
            XCTAssertNil(mail.notice)
            XCTAssertFalse(mail.canUndo)
            mail.undoLast("receipt")
            try await settle(mail)
            XCTAssertEqual(mailman.sent.map(\.action), [.dismiss])

            mail.navigate(.inbox, account: key.accountId)
            XCTAssertTrue(mail.canUndo)
            mail.engine = nil
            XCTAssertFalse(mail.canUndo)
        }
    }

    func testCommandsActOnTheFirstFollowUpOfAnOpenReader() async throws {
        try await withInbox { mail, key, _ in
            let first = followUp(0, draft: "a")
            let visit = try XCTUnwrap(mail.followUpVisit)
            await mail.loadFollowUps(visit) { _ in [first, followUp(hour, draft: "b", revision: "r2")] }
            // Behind the inbox, the reader's list is not on screen.
            XCTAssertFalse(MailCommand.followUpDone.available(in: mail))
            mail.readerPresented = true
            XCTAssertTrue(MailCommand.followUpDone.available(in: mail))
            MailCommand.followUpLater.run(in: mail)
            XCTAssertEqual(mail.followUpTarget?.key, key)
            XCTAssertEqual(mail.followUpTarget?.followUp, first)
        }
    }
}
#endif
