#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class RapidTriageTests: XCTestCase {
    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while mail.fetching || (mail.selection != nil && mail.messages.isEmpty) {
            if ContinuousClock.now >= deadline { throw MailFailure(code: "timeout") }
            await Task.yield()
        }
    }

    private func withInbox(_ test: @MainActor (Workspace) async throws -> Void) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let key = Data(repeating: 39, count: 32).base64EncodedString()
        let engine = try await MailEngine.open(directory: directory, key: key)
        mail.engine = engine
        try await mail.installSample()
        try await settle(mail)
        try await test(mail)
        await engine.shutdown()
    }

    func testSelectLoadedDoneAndUndoRestoreBothMailboxesTogether() async throws {
        try await withInbox { mail in
            let rows = mail.rows.map(\.id)
            XCTAssertGreaterThan(Set(rows.map(\.accountId)).count, 1)
            MailCommand.selectLoaded.run(in: mail)
            XCTAssertEqual(mail.marked, Set(rows))
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)
            XCTAssertTrue(mail.marked.isEmpty)
            XCTAssertFalse(mail.selecting)
            XCTAssertEqual(mail.undo.count, 1)
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), rows)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testImmediateUndoBindsToNewArchiveEvenWithEarlierReceipt() async throws {
        try await withInbox { mail in
            let keys = mail.rows.map(\.id)
            MailCommand.archive.run(in: mail)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertTrue(MailCommand.undo.available(in: mail))
            try await settle(mail)
            let earlier = try XCTUnwrap(mail.undo.last)

            mail.readSelection()
            MailCommand.archive.run(in: mail)
            XCTAssertFalse(mail.readerPresented)
            XCTAssertEqual(mail.selection, keys[2])
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.undo, [earlier])
            XCTAssertEqual(mail.rows.map(\.id), Array(keys.dropFirst()))
            XCTAssertEqual(mail.selection, keys[1])
            XCTAssertEqual(mail.messages.first?.threadId, keys[1].threadId)
            XCTAssertNil(mail.failure)
        }
    }

    func testBurstSkipsDepartingRowsAndPreservesLaterNavigation() async throws {
        try await withInbox { mail in
            let keys = mail.rows.map(\.id)
            for i in 1...3 {
                MailCommand.archive.run(in: mail)
                XCTAssertEqual(mail.selection, keys[i])
            }
            mail.open(keys[0])
            XCTAssertEqual(mail.selection, keys[3])
            MailCommand.previous.run(in: mail)
            XCTAssertEqual(mail.selection, keys[3])
            MailCommand.undo.run(in: mail)
            MailCommand.next.run(in: mail)
            XCTAssertEqual(mail.selection, keys[4])
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), Array(keys.dropFirst(2)))
            XCTAssertEqual(mail.undo.count, 2)
            XCTAssertEqual(mail.selection, keys[4])
            XCTAssertEqual(mail.messages.first?.threadId, keys[4].threadId)
            XCTAssertNil(mail.failure)
        }
    }

    func testUnchangedArchiveRollsBackOnlyItsOwnFocusChange() async throws {
        try await withInbox { mail in
            let keys = mail.rows.map(\.id)
            let engine = try XCTUnwrap(mail.engine)
            // Another window archived the thread before this window received the change.
            let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [keys[0]], action: .archive), lane: .write)
            mail.readSelection()
            MailCommand.archive.run(in: mail)
            XCTAssertEqual(mail.selection, keys[1])
            try await settle(mail)
            XCTAssertEqual(mail.selection, keys[0])
            XCTAssertTrue(mail.readerPresented)
            XCTAssertTrue(mail.undo.isEmpty)

            MailCommand.archive.run(in: mail)
            MailCommand.next.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.selection, keys[2])
            XCTAssertFalse(mail.readerPresented)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testArchiveToEndThenUndoWithNoEarlierReceipt() async throws {
        try await withInbox { mail in
            let keys = mail.rows.map(\.id)
            mail.open(try XCTUnwrap(keys.last))
            MailCommand.archive.run(in: mail)
            XCTAssertEqual(mail.selection, keys[keys.count - 2])
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.selection, keys.last)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertTrue(mail.undo.isEmpty)

            for _ in keys { MailCommand.archive.run(in: mail) }
            XCTAssertNil(mail.selection)
            XCTAssertFalse(MailCommand.archive.available(in: mail))
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), [keys[0]])
            XCTAssertEqual(mail.selection, keys[0])
            XCTAssertEqual(mail.undo.count, keys.count - 1)
            XCTAssertNil(mail.failure)
        }
    }

    func testExplicitTargetsAndNotificationUndoKeepTheirOwnReceipts() async throws {
        try await withInbox { mail in
            let keys = mail.rows.map(\.id)
            mail.perform(.archive, label: "Archived", on: [keys[3]])
            try await settle(mail)
            let receipt = try XCTUnwrap(mail.notice?.receipt)
            XCTAssertEqual(mail.selection, keys[0])

            mail.marked = [keys[0], keys[2]]
            MailCommand.archive.run(in: mail)
            XCTAssertEqual(mail.selection, keys[0])
            mail.undoLast(receipt)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys.filter { $0 != keys[0] && $0 != keys[2] })
            XCTAssertEqual(mail.undo.count, 1)
            XCTAssertFalse(mail.undo.contains(receipt))
            XCTAssertTrue(mail.marked.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testPendingUndoDoesNotFollowSelectionIntoAnotherAccount() async throws {
        try await withInbox { mail in
            let key = try XCTUnwrap(mail.selection)
            XCTAssertEqual(key.accountId, "work")
            MailCommand.archive.run(in: mail)
            mail.navigate(.inbox, account: "personal")
            XCTAssertFalse(MailCommand.undo.available(in: mail))
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.selection?.accountId, "personal")
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.notice)

            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == key })
            let work = mail.rows.map(\.id)
            MailCommand.archive.run(in: mail)
            MailCommand.undo.run(in: mail)
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            XCTAssertEqual(mail.selection?.accountId, "personal")
            XCTAssertNil(mail.notice)
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), work)
            XCTAssertEqual(mail.undo.count, 1)
            XCTAssertNil(mail.failure)
        }
    }

    func testAlreadyUndoneSecondArchiveRetiresOnlyItsOwnReceipt() async throws {
        try await withInbox { mail in
            let engine = try XCTUnwrap(mail.engine)
            let keys = mail.rows.map(\.id)
            MailCommand.archive.run(in: mail)
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.undo.count, 2)
            let first = try XCTUnwrap(mail.undo.first)
            let second = try XCTUnwrap(mail.notice)
            let receipt = try XCTUnwrap(second.receipt)
            XCTAssertNotEqual(first, receipt)

            // Another window used the second receipt before this window refreshed.
            try await engine.perform(.init(op: "undo", receipt: receipt))
            mail.undoNotice(second)
            let succeeded = await mail.waitForEdits()
            XCTAssertFalse(succeeded)
            try await settle(mail)
            XCTAssertNotNil(mail.failure)
            XCTAssertEqual(mail.rows.map(\.id), Array(keys.dropFirst()))
            XCTAssertEqual(mail.selection, keys[2])
            XCTAssertEqual(mail.undo, [first])
            XCTAssertNil(mail.notice)
            XCTAssertEqual(mail.lastDoneMove?.receipt, first)
            XCTAssertTrue(mail.undoShortcutTargets(first))

            mail.failure = nil
            mail.undoNotice(second)
            mail.undoLast(receipt)
            try await settle(mail)
            XCTAssertEqual(mail.undo, [first])
            XCTAssertNil(mail.failure)
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testConflictingArchiveReceiptCanBeRetriedAfterLaterEditIsUndone() async throws {
        try await withInbox { mail in
            let engine = try XCTUnwrap(mail.engine)
            let key = try XCTUnwrap(mail.selection)
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            let receipt = try XCTUnwrap(mail.undo.last)
            let later: MailReceipt = try await engine.call(
                .init(op: "mutate", keys: [key], action: .trash), lane: .write)
            XCTAssertEqual(later.changed, 1)
            mail.undoLast(receipt)
            try await settle(mail)
            XCTAssertEqual(mail.failure, MailFailure(code: "conflict").errorDescription)
            XCTAssertEqual(mail.undo, [receipt])

            try await engine.perform(.init(op: "undo", receipt: later.receipt))
            mail.failure = nil
            mail.undoLast(receipt)
            try await settle(mail)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.selection, key)
            XCTAssertNil(mail.failure)
        }
    }

    func testUnchangedEditAndRejectedEditCannotUndoEarlierAction() async throws {
        try await withInbox { mail in
            let key = try XCTUnwrap(mail.selection)
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            let earlier = try XCTUnwrap(mail.undo.last)
            let row = try XCTUnwrap(mail.selection)
            mail.perform(.archive, label: "Archived", on: [key])
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.undo, [earlier])
            XCTAssertEqual(mail.selection, row)
            XCTAssertNil(mail.failure)

            mail.perform(MailAction(kind: "invalid"), label: "Invalid")
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertNotNil(mail.failure)
            XCTAssertEqual(mail.undo, [earlier])
            XCTAssertEqual(mail.selection, row)
        }
    }
}
#endif
