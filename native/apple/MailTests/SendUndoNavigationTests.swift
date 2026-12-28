#if os(macOS)
import XCTest
@testable import Spoke

/// Undo Send while the user keeps moving. Everything runs against the sample store.
@MainActor
final class SendUndoNavigationTests: XCTestCase {
    private func inbox() async throws -> (Workspace, MailEngine) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 71, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let mail = Workspace()
        mail.engine = engine
        try await mail.installSample()
        mail.loading = false
        try await settle(mail)
        return (mail, engine)
    }

    private func ready(_ predicate: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !predicate() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Timed out", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        try await ready { !mail.fetching && mail.selection != nil && !mail.messages.isEmpty }
    }

    /// Longer than the pause before a notice is offered again.
    private func pause() async throws { try await Task.sleep(for: .milliseconds(800)) }

    private struct Sent {
        let receipt: String
        let item: MailQueue
        let draft: ComposeDraft
    }

    private func send(_ body: String, from mail: Workspace, at date: Int64? = nil) async throws -> Sent {
        let engine = try XCTUnwrap(mail.engine)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id, mode: .new), lane: .write)
        draft.to = "reader@example.com"
        draft.subject = body
        draft.body = body
        draft.sendAt = date
        draft.revision += 1
        let editor = EditorSession(engine: engine, draft: draft, account: account, sender: account.email, existing: false)
        mail.editor = editor
        try await editor.flush()
        try await editor.queue(editor.draft)
        let item = try XCTUnwrap(editor.queuedItem)
        mail.didQueue(editor)
        XCTAssertNil(mail.editor)
        return Sent(receipt: try XCTUnwrap(mail.notice?.receipt), item: item, draft: editor.draft)
    }

    private func moveDown(_ mail: Workspace) throws {
        let next = try XCTUnwrap(mail.rows.first { $0.id != mail.selection })
        mail.open(next.id)
    }

    func testSwitchingAppsAndMailboxesDoesNotStrandTheSend() async throws {
        let (mail, _) = try await inbox()
        let initial = try await mail.dueForDelivery(at: .now)
        XCTAssertTrue(initial.isEmpty)
        let sent = try await send("Keep working", from: mail)
        mail.navigate(.inbox, account: "personal")
        try await settle(mail)
        try await mail.loadSideLists()
        XCTAssertTrue(mail.outbox.isEmpty)
        let early = try await mail.dueForDelivery(at: sent.item.date.addingTimeInterval(-0.1))
        XCTAssertTrue(early.isEmpty)
        let due = try await mail.dueForDelivery(at: sent.item.date)
        XCTAssertEqual(due, ["work"])
        let repeated = try await mail.dueForDelivery(at: sent.item.date.addingTimeInterval(1))
        XCTAssertTrue(repeated.isEmpty)
        XCTAssertEqual(mail.accountId, "personal")
        XCTAssertNil(mail.notice)
    }

    func testInactiveDeliveryReadsTheQueueAgainAfterUndo() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("Never submit this", from: mail)
        let before = try await mail.dueForDelivery(at: sent.item.date.addingTimeInterval(-1))
        XCTAssertTrue(before.isEmpty)
        let _: ComposeDraft = try await engine.call(sent.item.cancellation, lane: .write)
        let due = try await mail.dueForDelivery(at: sent.item.date)
        XCTAssertTrue(due.isEmpty)
    }

    func testInactiveDeliveryRechecksAfterSleepWithoutReleasingFutureMail() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("After lunch", from: mail, at: Int64(Date.now.timeIntervalSince1970) + 7200)
        let restored = Workspace()
        restored.engine = engine
        let future = try await restored.dueForDelivery(at: sent.item.date.addingTimeInterval(-3600))
        XCTAssertTrue(future.isEmpty)
        let due = try await restored.dueForDelivery(at: sent.item.date.addingTimeInterval(10))
        XCTAssertEqual(due, ["work"])
        restored.engine = nil
        let closed = try await restored.dueForDelivery(at: sent.item.date.addingTimeInterval(90))
        XCTAssertTrue(closed.isEmpty)
    }

    func testFirstPageArrivingDuringUndoDoesNotCountAsUserNavigation() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("Before the list has a selection", from: mail)
        mail.selection = nil
        mail.undoLast(sent.receipt) { request in
            let restored: ComposeDraft = try await engine.call(request, lane: .write)
            // Complete the same refresh as closeEditor before the writer returns.
            mail.reload()
            try await self.ready { !mail.fetching && !mail.rows.isEmpty }
            return restored
        }
        try await ready { mail.editor != nil || mail.notice != nil }
        XCTAssertEqual(mail.editor?.draft.id, sent.draft.id)
        XCTAssertNil(mail.notice)
    }

    func testMovingToAnotherRowStillReportsHowTheCancellationEnded() async throws {
        for confirmed in [true, false] {
            let (mail, engine) = try await inbox()
            let sent = try await send("Moved on", from: mail)
            mail.undoLast(nil) { request in
                try self.moveDown(mail)
                guard confirmed else { throw MailFailure(code: "uncertain") }
                return try await engine.call(request, lane: .write)
            }
            try await ready { mail.notice != nil }
            XCTAssertEqual(mail.notice?.message, confirmed
                ? "Send canceled. Open Drafts to continue."
                : "Couldn’t confirm cancellation. Check Outbox and Sent.")
            XCTAssertNil(mail.notice?.receipt)
            XCTAssertNil(mail.editor, "Only an undisturbed Undo may reopen the message")
            XCTAssertFalse(mail.canUndo)
            let outbox: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertEqual(outbox.contains { $0.ticket == sent.item.ticket }, !confirmed)
        }
    }

    func testCancellationOutcomeWaitsBehindALiveUndo() async throws {
        let (mail, engine) = try await inbox()
        _ = try await send("Behind another Undo", from: mail)
        mail.undoLast(nil) { request in
            let draft: ComposeDraft = try await engine.call(request, lane: .write)
            try self.moveDown(mail)
            mail.announce("Moved to Done", receipt: "newer")
            return draft
        }
        try await ready { mail.notice?.receipt == "newer" }
        try await pause()
        XCTAssertEqual(mail.notice?.receipt, "newer")
        mail.notice = nil
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.message, "Send canceled. Open Drafts to continue.")
    }

    func testCancellationOutcomeWaitsForANewerComposerToClose() async throws {
        let (mail, engine) = try await inbox()
        _ = try await send("Behind a composer", from: mail)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id, mode: .new), lane: .write)
        let newer = EditorSession(engine: engine, draft: draft, account: account, sender: account.email, existing: false)
        mail.undoLast(nil) { request in
            let restored: ComposeDraft = try await engine.call(request, lane: .write)
            mail.editor = newer
            return restored
        }
        try await ready { mail.editor === newer }
        try await pause()
        XCTAssertTrue(mail.editor === newer)
        XCTAssertNil(mail.notice)
        mail.editor = nil
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.message, "Send canceled. Open Drafts to continue.")
        XCTAssertNil(mail.editor)
    }

    func testOutcomeInAnotherAccountPointsBackWithoutNamingIt() async throws {
        let (mail, engine) = try await inbox()
        _ = try await send("Switched away", from: mail)
        mail.undoLast(nil) { request in
            let draft: ComposeDraft = try await engine.call(request, lane: .write)
            mail.navigate(.inbox, account: "personal")
            return draft
        }
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.message, "Send canceled. The draft is in its original account.")
        XCTAssertEqual(mail.accountId, "personal")
        XCTAssertNil(mail.editor)
    }

    func testSendStaysCancelableOnlyWhereItsAccountIsShown() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("Scoped", from: mail)

        mail.navigate(.inbox, account: "personal")
        XCTAssertNil(mail.notice)
        XCTAssertFalse(mail.canUndo)
        XCTAssertTrue(mail.undo.isEmpty)
        mail.undoLast(sent.receipt) { _ in XCTFail("Out of scope"); throw MailFailure(code: "wrongAccount") }
        try await pause()
        XCTAssertNil(mail.notice)

        mail.navigate(.inbox, account: "work")
        XCTAssertTrue(mail.canUndo)
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)

        var tickets = [String]()
        mail.undoLast(sent.receipt) { request in
            tickets.append(request.ticket ?? "")
            return try await engine.call(request, lane: .write)
        }
        try await ready { !tickets.isEmpty }
        XCTAssertEqual(tickets, [sent.item.ticket])
    }

    func testDirectScopeChangeHidesTheNoticeImmediately() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Hidden at once", from: mail)
        mail.accountId = "work"
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)
        mail.accountId = "personal"
        XCTAssertNil(mail.notice)
        mail.accountId = nil
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)
    }

    func testRemovedAccountOrClosedStoreForgetsTheSend() async throws {
        for closed in [true, false] {
            let (mail, engine) = try await inbox()
            let sent = try await send("Forgotten", from: mail)
            let accounts = mail.accounts
            if closed {
                mail.engine = nil
                mail.engine = engine
            } else {
                mail.accounts = accounts.filter { $0.id != "work" }
                mail.accounts = accounts
            }
            XCTAssertNil(mail.notice)
            XCTAssertFalse(mail.canUndo)
            mail.undoLast(sent.receipt) { _ in XCTFail("Forgotten send"); throw MailFailure(code: "conflict") }
            try await pause()
            XCTAssertNil(mail.notice)
        }
    }

    func testUndoingTheNewerSendOffersTheEarlierOneAfterItsComposerCloses() async throws {
        let (mail, _) = try await inbox()
        let first = try await send("First", from: mail)
        let second = try await send("Second", from: mail)
        XCTAssertNotEqual(first.receipt, second.receipt)
        try await ready { !mail.fetching }
        mail.undoLast(second.receipt)
        // A second tap on the same button must not reach the earlier send.
        mail.undoLast(second.receipt) { _ in XCTFail("Stale tap"); throw MailFailure(code: "conflict") }
        XCTAssertNil(mail.notice)
        XCTAssertEqual(mail.undo, [first.receipt])
        try await ready { mail.editor != nil }
        XCTAssertEqual(mail.editor?.id, second.item.draftId)
        mail.editor = nil
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.receipt, first.receipt)
        mail.undoLast(second.receipt) { _ in XCTFail("Stale tap"); throw MailFailure(code: "conflict") }
        XCTAssertEqual(mail.undo, [first.receipt])
    }

    func testUndoingAnArchiveOffersTheSendAgainForItsRemainingTime() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Before archiving", from: mail)
        let row = try XCTUnwrap(mail.rows.last { $0.id != mail.selection })
        mail.perform(.archive, label: "Moved to Done", on: [row.id])
        await mail.waitForEdits()
        let archive = try XCTUnwrap(mail.notice?.receipt)
        XCTAssertNotEqual(archive, sent.receipt)
        mail.undoLast(archive)
        await mail.waitForEdits()
        XCTAssertNil(mail.notice, "The send must not appear under a double tap")
        mail.undoLast(archive) { _ in XCTFail("Stale tap"); throw MailFailure(code: "conflict") }
        try await ready { mail.notice != nil }
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)
        XCTAssertTrue(mail.canUndo)
        // It leaves at the original deadline instead of starting a new ten seconds.
        let limit = sent.item.date.addingTimeInterval(1.5)
        while mail.notice != nil, Date.now < limit { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertNil(mail.notice)
        XCTAssertFalse(mail.canUndo)
    }

    func testDismissedSendIsNotOfferedAgainButKeepsUndo() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Dismissed", from: mail)
        mail.notice = nil
        try await pause()
        XCTAssertNil(mail.notice)
        mail.announce("Moved to Done", receipt: "newer")
        mail.notice = nil
        try await pause()
        XCTAssertNil(mail.notice)
        XCTAssertEqual(mail.undo, [sent.receipt])
    }
}
#endif
