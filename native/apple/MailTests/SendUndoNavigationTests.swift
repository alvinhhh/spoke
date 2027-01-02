#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

/// Undo Send while the user keeps moving. Everything runs against the sample store.
@MainActor
final class SendUndoNavigationTests: XCTestCase {
    func testUndoCountdownFollowsTheOriginalSendDeadlineAndNeverCountsDownASchedule() {
        let now = ContinuousClock.now
        let deadline = now.advanced(by: .seconds(30))
        var notice = Notice(message: "Queued", sendDeadline: deadline, sendDuration: .seconds(30))
        XCTAssertEqual(notice.undoSeconds(at: now), 30)
        XCTAssertEqual(notice.undoSeconds(at: deadline.advanced(by: .milliseconds(-9001))), 10)
        XCTAssertEqual(notice.undoSeconds(at: deadline.advanced(by: .seconds(-9))), 9)
        XCTAssertEqual(notice.undoSeconds(at: deadline.advanced(by: .milliseconds(-1))), 1)
        XCTAssertNil(notice.undoSeconds(at: deadline))
        XCTAssertNil(notice.undoSeconds(at: deadline.advanced(by: .seconds(1))))
        notice.scheduled = true
        XCTAssertNil(notice.undoSeconds(at: now))
        XCTAssertNil(Notice(message: "Done").undoSeconds(at: now))
    }

    func testQueuedSenderIsOptionalAndNeverChangesTheCancellationTicket() throws {
        let old = Data(#"{"draftId":"one","accountId":"work","subject":"Proof","state":"queued","ticket":"prior","due":100}"#.utf8)
        var item = try JSONDecoder().decode(MailQueue.self, from: old)
        let request = item.cancellation
        XCTAssertNil(item.senderLine)
        item.fromPreview = " \n\t "
        XCTAssertNil(item.senderLine)
        item.fromPreview = "  studio@northwind.example\n"
        item.toPreview = "alex@paper.example,\r\n   maya@paper.example"
        XCTAssertEqual(item.senderLine, "From studio@northwind.example")
        XCTAssertEqual(item.recipientLine, "To alex@paper.example, maya@paper.example")
        XCTAssertEqual(item.cancellation.accountId, request.accountId)
        XCTAssertEqual(item.cancellation.draftId, request.draftId)
        XCTAssertEqual(item.cancellation.ticket, request.ticket)
    }

    func testSignInHoldKeepsTheTimeAndTicketAndStopsPromisingDelivery() throws {
        let decoder = JSONDecoder()
        func message(_ state: String = "queued", _ account: String = "work", ticket: String = "one") throws -> MailQueue {
            try decoder.decode(MailQueue.self, from: JSONSerialization.data(withJSONObject: [
                "accountId": account, "draftId": "draft", "subject": "Quote", "state": state,
                "ticket": ticket, "due": 200, "needsSignIn": true
            ] as [String: Any]))
        }
        let held = try message()
        var resumed = held
        resumed.needsSignIn = nil
        let before = Date(timeIntervalSince1970: 100)
        let after = Date(timeIntervalSince1970: 201)
        XCTAssertTrue(held.waitingForSignIn)
        for now in [before, after] {
            let expected = "Sign in again to send · " + held.date.deliveryTime(relativeTo: now)
            XCTAssertEqual(held.queuedLabel(at: now), expected)
            XCTAssertEqual(held.queuedLabel(at: now, reply: true), expected)
        }
        XCTAssertTrue(resumed.queuedLabel(at: before, reply: true).hasPrefix("Reply scheduled"))
        XCTAssertTrue(resumed.queuedLabel(at: before).hasPrefix("Scheduled"))
        XCTAssertTrue(resumed.queuedLabel(at: after).hasPrefix("Waiting to send"))
        XCTAssertTrue(resumed.queuedLabel(at: resumed.date.addingTimeInterval(59)).hasPrefix("Waiting to send"))
        XCTAssertTrue(resumed.queuedLabel(at: resumed.date.addingTimeInterval(60)).hasPrefix("Overdue"))
        let late = held.date.addingTimeInterval(15 * 60)
        let dueTime = held.date.deliveryTime(relativeTo: late)
        XCTAssertEqual(resumed.queuedLabel(at: late, reply: true), "Reply overdue · \(dueTime)")
        XCTAssertEqual(resumed.queuedLabel(at: late), "Overdue · \(dueTime)")
        XCTAssertEqual(held.queuedLabel(at: late, reply: true), "Sign in again to send · \(dueTime)")
        XCTAssertTrue(resumed.sameQueuedMessage(as: held))
        XCTAssertEqual(resumed.cancellation.ticket, held.cancellation.ticket)
        XCTAssertFalse(try held.sameQueuedMessage(as: message("queued", "personal")))
        XCTAssertFalse(try held.sameQueuedMessage(as: message(ticket: "replacement")))
        for state in ["sending", "failed", "uncertain"] {
            let other = try message(state)
            XCTAssertFalse(other.waitingForSignIn)
            XCTAssertFalse(other.sameQueuedMessage(as: held))
        }
    }

    func testOutboxClockFollowsTheLastQueuedReplyForEachMailbox() {
        let mail = Workspace()
        let key = MailKey(accountId: "work", threadId: "shared")
        let personal = MailKey(accountId: "personal", threadId: key.threadId)
        func item(_ ticket: String, _ thread: String? = "shared", account: String = "work",
                  state: String = "queued") -> MailQueue {
            MailQueue(draftId: ticket, accountId: account, subject: "", state: state,
                      ticket: ticket, due: 100, threadId: thread)
        }
        mail.outbox = [item("a"), item("b"), item("c", account: "personal"), item("new", nil),
                       item("empty", ""), item("blank", " "), item("no-account", account: ""),
                       item("other", "other", state: "failed"), item("unknown", "other", state: "uncertain")]
        XCTAssertEqual(mail.queuedReplyKeys, [key, personal])
        mail.outbox.removeFirst()
        XCTAssertEqual(mail.queuedReplyKeys, [key, personal])
        mail.outbox.removeFirst()
        XCTAssertEqual(mail.queuedReplyKeys, [personal])
        mail.outbox = [item("c", account: "personal", state: "sending")]
        XCTAssertTrue(mail.queuedReplyKeys.isEmpty)
        mail.outbox = [item("retry")]
        XCTAssertEqual(mail.queuedReplyKeys, [key])
        mail.outbox = []
        XCTAssertTrue(mail.queuedReplyKeys.isEmpty)
    }

    private func inbox(
        at directory: URL = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    ) async throws -> (Workspace, MailEngine) {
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

    private func send(_ body: String, from mail: Workspace, at date: Int64? = nil,
                      accountId: String = "work") async throws -> Sent {
        let engine = try XCTUnwrap(mail.engine)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == accountId })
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

    func testASecondDueMessageDoesNotWaitForTheNextMinute() async throws {
        let (mail, engine) = try await inbox()
        let deadline = Int64(Date.now.timeIntervalSince1970) + 3600
        let first = try await send("Proof", from: mail, at: deadline)
        let second = try await send("Estimate", from: mail, at: deadline)
        mail.navigate(.inbox, account: "personal")
        try await settle(mail)
        let due = try await mail.dueForDelivery(at: first.item.date)
        XCTAssertEqual(due, ["work"])
        let _: ComposeDraft = try await engine.call(first.item.cancellation, lane: .write)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == first.item.accountId })
        try await mail.updateAfterSync(account, now: first.item.date)
        let again = try await mail.dueForDelivery(at: second.item.date.addingTimeInterval(5))
        XCTAssertEqual(again, ["work"])
        let repeated = try await mail.dueForDelivery(at: second.item.date.addingTimeInterval(10))
        XCTAssertTrue(repeated.isEmpty)
        XCTAssertEqual(mail.accountId, "personal")
    }

    func testSendRejoinsAnImportOnlyWhenDueEvenAfterItsMailboxPaused() async throws {
        let (mail, _) = try await inbox()
        let personal = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let sent = try await send("Review", from: mail, at: Date.now.unixSeconds + 120)
        let active = [personal, work]
        let due = sent.item.date
        let pause = ProviderResult(more: false, changed: 0, incomplete: true, outgoingError: nil,
                                   resumeAt: due.unixSeconds + 30)
        mail.syncSucceeded(work, pause, now: due.addingTimeInterval(-10))
        let early = await mail.refreshBatch([personal], active: active, at: due.addingTimeInterval(-1))
        XCTAssertEqual(early, [personal])
        let onTime = await mail.refreshBatch([personal], active: active, at: due)
        XCTAssertEqual(onTime, [work, personal])
        let again = await mail.refreshBatch([personal], active: active, at: due.addingTimeInterval(1))
        XCTAssertEqual(again, [personal])
    }

    func testDueSenderAlreadyImportingGetsOneTurnAndFailedSenderWaits() async throws {
        let (mail, _) = try await inbox()
        let personal = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let at = Date.now.unixSeconds + 120
        let sent = try await send("Review", from: mail, at: at)
        _ = try await send("Flight", from: mail, at: at, accountId: "personal")
        let active = [personal, work]
        let due = sent.item.date
        mail.deliveryPullFailed("personal", started: due)
        let batch = await mail.refreshBatch(active, active: active, at: due)
        XCTAssertEqual(batch, [work, personal])
        let held = await mail.refreshBatch([work], active: active, at: due.addingTimeInterval(59))
        XCTAssertEqual(held, [work])
        let retry = await mail.refreshBatch([work], active: active, at: due.addingTimeInterval(60))
        XCTAssertEqual(retry, [personal, work])
    }

    func testUndoWhileImportingClearsThePrioritySend() async throws {
        let (mail, engine) = try await inbox()
        let personal = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let sent = try await send("Cancel", from: mail, at: Date.now.unixSeconds + 120)
        let due = sent.item.date
        let before = await mail.refreshBatch([personal], active: mail.accounts, at: due.addingTimeInterval(-1))
        XCTAssertEqual(before, [personal])
        let _: ComposeDraft = try await engine.call(sent.item.cancellation, lane: .write)
        let after = await mail.refreshBatch([personal], active: mail.accounts, at: due)
        XCTAssertEqual(after, [personal])
    }

    func testAPullThatFailedBeforeTheSendWasDueDoesNotPostponeIt() async throws {
        let (mail, _) = try await inbox()
        let now = Date.now
        let first = try await mail.dueForDelivery(at: now)
        XCTAssertTrue(first.isEmpty)
        let sent = try await send("Estimate", from: mail, at: now.unixSeconds + 30)
        mail.deliveryPullFailed("work", started: now.addingTimeInterval(4))
        let due = try await mail.dueForDelivery(at: sent.item.date)
        XCTAssertEqual(due, ["work"])
    }

    func testASecondMailboxDoesNotRushTheFailedOneAfterASignatureEdit() async throws {
        let (mail, _) = try await inbox()
        let deadline = Date.now.unixSeconds + 3600
        let sent = try await send("Proof", from: mail, at: deadline)
        _ = try await send("Tickets", from: mail, at: deadline, accountId: "personal")
        let start = sent.item.date
        let first = try await mail.dueForDelivery(at: start)
        XCTAssertEqual(first, ["work", "personal"])
        mail.deliveryPullFailed("personal", started: start)
        let index = try XCTUnwrap(mail.accounts.firstIndex { $0.id == "work" })
        let work = mail.accounts[index]
        mail.accounts[index] = MailAccount(id: work.id, provider: work.provider, email: work.email,
                                           name: work.name, aliases: work.aliases, signature: "New", sample: work.sample)
        try await mail.updateAfterSync(work, now: start)
        let next = try await mail.dueForDelivery(at: start.addingTimeInterval(5))
        XCTAssertEqual(next, ["work"])
        let held = try await mail.dueForDelivery(at: start.addingTimeInterval(59))
        XCTAssertTrue(held.isEmpty)
        let retry = try await mail.dueForDelivery(at: start.addingTimeInterval(60))
        XCTAssertEqual(retry, ["work", "personal"])
    }

    func testTwoWaitingMessagesDoNotKeepRetryingAFailedPull() async throws {
        let (mail, _) = try await inbox()
        let deadline = Int64(Date.now.timeIntervalSince1970) + 3600
        let first = try await send("Proof", from: mail, at: deadline)
        _ = try await send("Estimate", from: mail, at: deadline)
        let start = first.item.date
        for seconds in [0, 1, 5, 10, 15, 20, 59, 60] {
            let due = try await mail.dueForDelivery(at: start.addingTimeInterval(Double(seconds)))
            XCTAssertEqual(due, seconds % 60 == 0 ? ["work"] : [])
        }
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

    func testQuitChecksTheOtherMailboxAndKeepingSpokeOpenPreservesTheTicket() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("Next week", from: mail, at: Date.now.unixSeconds + 7 * 86_400)
        let sampleDeadline = await mail.nextQueuedSend()
        XCTAssertNil(sampleDeadline)
        // Keep the local test store. Only the window sees these accounts as live.
        mail.accountId = "personal"
        mail.outbox = []
        mail.accounts = mail.accounts.map {
            MailAccount(id: $0.id, provider: $0.provider, email: $0.email, name: $0.name, aliases: [],
                        signature: "", sample: false)
        }
        let next = await mail.nextQueuedSend()
        XCTAssertEqual(next, sent.item.date)
        var answers = [Bool]()
        var prompts = 0
        let delegate = QuitDelegate()
        delegate.attach(mail) { XCTFail("Should not reopen the inbox") }
        XCTAssertEqual(delegate.confirmPendingMail({ due in
            XCTAssertEqual(due, sent.item.date)
            prompts += 1
            return false
        }, reply: { answers.append($0) }), .terminateLater)
        try await ready { !answers.isEmpty }
        XCTAssertEqual(answers, [false])
        XCTAssertEqual(prompts, 1)
        let _: ComposeDraft = try await engine.call(sent.item.cancellation, lane: .write)
        let afterUndo = await mail.nextQueuedSend()
        XCTAssertNil(afterUndo)
        XCTAssertEqual(delegate.confirmPendingMail({ _ in
            XCTFail("Already canceled")
            return false
        }, reply: { answers.append($0) }), .terminateLater)
        try await ready { answers.count == 2 }
        XCTAssertEqual(answers, [false, true])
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

    func testQuitAfterUndoWaitsForBothCancellationsAndRestartsWithDrafts() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (mail, engine) = try await inbox(at: directory)
        let first = try await send("First", from: mail)
        let second = try await send("Second", from: mail)
        var started = false
        var release = false
        defer { release = true }
        mail.undoLast(first.receipt) { request in
            started = true
            try await self.ready { release }
            return try await engine.call(request, lane: .write)
        }
        try await ready { started }
        mail.undoLast(second.receipt)
        try await ready { mail.editor?.id == second.draft.id }
        var answers = [Bool]()
        let quit = QuitDelegate(attempt: LeaveAttempt(), stopDelivery: { store in
            XCTAssertTrue(release, "An accepted Undo is still waiting to write")
            return store.tryStopDelivery()
        })
        quit.attach(mail) { XCTFail("Should be safe to quit") }
        XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertTrue(answers.isEmpty)
        release = true
        try await ready { !answers.isEmpty }
        XCTAssertEqual(answers, [true])
        await engine.shutdown()

        let fresh = try await MailEngine.open(directory: directory, key: Data(repeating: 71, count: 32).base64EncodedString())
        addTeardownBlock { await fresh.shutdown() }
        let remaining: [MailQueue] = try await fresh.call(.init(op: "outbox"))
        XCTAssertTrue(remaining.isEmpty)
        for sent in [first, second] {
            let saved: ComposeDraft = try await fresh.call(.init(op: "openDraft", accountId: sent.item.accountId,
                                                                 draftId: sent.item.draftId))
            XCTAssertEqual(saved.body, sent.draft.body)
        }
    }

    func testQuitWaitsForCancelAndEditAndStaysOpenIfItFails() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Hold for edits", from: mail)
        mail.sheet = .outbox
        var started = false
        var release = false
        defer { release = true }
        var refused: MailFailure?
        mail.editOutbox {
            try await mail.restore(sent.item) { _, _ in
                started = true
                try await self.ready { release }
                throw MailFailure(code: "conflict")
            }
        } onError: { error in
            refused = error as? MailFailure
        }
        try await ready { started }
        let quit = QuitDelegate(attempt: LeaveAttempt(), stopDelivery: { _ in
            XCTFail("The cancellation was refused")
            return true
        })
        var shown = 0
        quit.attach(mail) { shown += 1 }
        var answers = [Bool]()
        XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertTrue(answers.isEmpty)
        release = true
        try await ready { !answers.isEmpty }
        XCTAssertEqual(refused?.code, "conflict")
        XCTAssertEqual(answers, [false])
        XCTAssertEqual(shown, 1)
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

    func testMovingASendKeepsTheOtherTicketAndRestoresTheNewTime() async throws {
        let (mail, engine) = try await inbox()
        let due = Date.now.addingTimeInterval(3600).unixSeconds
        let first = try await send("Proofs", from: mail, at: due)
        let second = try await send("Proofs", from: mail, at: due + 600)
        XCTAssertEqual(mail.outbox.map(\.ticket), [first.item.ticket, second.item.ticket])
        try await settle(mail)
        mail.sheet = .outbox
        try await mail.loadSideLists()
        let chosen = Date(timeIntervalSince1970: Double(due + 1800))
        do {
            try await mail.changeSendTime(first.item, to: Date.now.addingTimeInterval(-60))
            XCTFail("Past time accepted")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "invalid")
        }
        XCTAssertEqual(mail.outbox.map(\.ticket), [first.item.ticket, second.item.ticket])
        try await mail.changeSendTime(first.item, to: chosen)
        XCTAssertEqual(mail.outbox.map(\.due), [second.item.due, chosen.unixSeconds])
        XCTAssertEqual(mail.outbox.first, second.item)
        let moved = try XCTUnwrap(mail.outbox.last)
        XCTAssertNotEqual(moved.ticket, first.item.ticket)
        XCTAssertEqual(moved.draftId, first.item.draftId)
        XCTAssertEqual(mail.notice?.receipt, second.receipt)
        do {
            try await mail.changeSendTime(first.item, to: chosen.addingTimeInterval(60))
            XCTFail("Stale schedule accepted")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "conflict")
        }
        try await mail.restore(moved)
        mail.sheetDismissed()
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.id, first.item.draftId)
        XCTAssertEqual(editor.draft.body, first.draft.body)
        XCTAssertEqual(editor.draft.sendAt, chosen.unixSeconds)
        let remaining: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertEqual(remaining, [second.item])
    }

    func testOutboxCanEditOneScheduleWithoutAnUndoReceipt() async throws {
        let (mail, engine) = try await inbox()
        let due = Date.now.addingTimeInterval(3600).unixSeconds
        let later = try await send("Proofs", from: mail, at: due + 3600)
        let sooner = try await send("Proofs", from: mail, at: due)
        try await settle(mail)
        // A new workspace has no undo history. Outbox must use the durable ticket.
        let next = Workspace()
        next.engine = engine
        next.accounts = mail.accounts
        next.connected = true
        next.loading = false
        XCTAssertFalse(next.canUndo)
        MailCommand.outbox.run(in: next)
        XCTAssertEqual(next.sheet, .outbox)
        try await next.loadSideLists()
        XCTAssertEqual(next.outbox.map(\.ticket), [sooner.item.ticket, later.item.ticket])
        try await next.restore(try XCTUnwrap(next.outbox.last))
        next.sheetDismissed()
        let editor = try XCTUnwrap(next.editor)
        XCTAssertEqual(editor.id, later.item.draftId)
        XCTAssertEqual(editor.draft.sendAt, due + 3600)
        XCTAssertEqual(editor.account.id, later.item.accountId)
        let remaining: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertEqual(remaining.map(\.ticket), [sooner.item.ticket])
    }

    func testReaderOnlyOpensPendingRepliesForItsOwnAccountAndThread() async throws {
        let (mail, _) = try await inbox()
        let key = try XCTUnwrap(mail.selection)
        let other = try XCTUnwrap(mail.accounts.first { $0.id != key.accountId })
        func row(_ ticket: String, _ account: String, _ thread: String?, state: String = "queued") -> MailQueue {
            MailQueue(draftId: ticket, accountId: account, subject: "Proofs", state: state, ticket: ticket,
                      due: 1234, threadId: thread, doneAfterSend: true)
        }
        let first = row("one", key.accountId, key.threadId)
        let last = row("two", key.accountId, key.threadId)
        let old = try JSONDecoder().decode(MailQueue.self, from: Data(
            #"{"draftId":"old","accountId":"work","subject":"Proofs","state":"queued","ticket":"old","due":1234}"#.utf8))
        XCTAssertNil(old.threadId)
        XCTAssertNil(old.doneAfterSend)
        mail.outbox = [old, row("other", other.id, key.threadId), row("unrelated", key.accountId, "other")]
        mail.showReplyOutbox(key)
        XCTAssertNil(mail.sheet)
        mail.outbox.append(row("failed", key.accountId, key.threadId, state: "failed"))
        mail.showReplyOutbox(key)
        XCTAssertNil(mail.sheet)
        mail.outbox.append(contentsOf: [first, last])
        mail.showReplyOutbox(key, changing: first)
        XCTAssertNil(mail.sheet)
        mail.showReplyOutbox(.init(accountId: other.id, threadId: key.threadId))
        XCTAssertNil(mail.sheet)
        mail.showReplyOutbox(key)
        XCTAssertEqual(mail.sheet, .outbox)
        XCTAssertEqual(mail.visibleOutbox.map(\.ticket), ["failed", "one", "two"])
        mail.sheet = nil
        XCTAssertNil(mail.outboxThread)
        XCTAssertNil(mail.replyListAccount)
        XCTAssertEqual(mail.visibleOutbox, mail.outbox)
        mail.outbox = [first]
        mail.showReplyOutbox(key, changing: last)
        XCTAssertNil(mail.sheet)
        mail.showReplyOutbox(key, changing: first)
        XCTAssertEqual(mail.sheet, .outbox)
        mail.outbox = [last]
        XCTAssertNil(mail.takeTimeChange())
        mail.sheet = nil
        mail.showReplyOutbox(key, changing: last)
        XCTAssertEqual(mail.takeTimeChange(), last)
        XCTAssertNil(mail.takeTimeChange())
    }

    func testReturningOnlineOrChangingNetworksRequestsFreshMailOnlyOnce() {
        typealias Route = MailConnection.Route
        XCTAssertFalse(Route.wifi.shouldRefresh(after: nil))
        XCTAssertFalse(Route.wifi.shouldRefresh(after: .wifi))
        XCTAssertFalse(Route.offline.shouldRefresh(after: .ethernet))
        XCTAssertTrue(Route.ethernet.shouldRefresh(after: .offline))
        XCTAssertTrue(Route.wifi.shouldRefresh(after: .ethernet))
        XCTAssertTrue(Route.cellular.shouldRefresh(after: .wifi))
    }

    private func outlookInbox() async throws -> Workspace {
        let (mail, _) = try await inbox()
        mail.accounts = mail.accounts.map {
            MailAccount(id: $0.id, provider: .graph, email: $0.email, name: $0.name,
                        aliases: [], signature: "", sample: false)
        }
        return mail
    }

    func testRetryInCombinedInboxChecksOnlyTheOfflineMailboxAndKeepsSearch() async throws {
        let mail = try await outlookInbox()
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        mail.query = "quote"
        mail.syncFailed(work, MailFailure(code: "offline"))
        let issue = try XCTUnwrap(mail.visibleSyncIssue)
        XCTAssertEqual(mail.inboxRecovery(for: issue), .retry)
        XCTAssertEqual(Workspace.InboxRecovery.retry.label(for: work), "Retry checking \(work.email)")
        var requested = [String]()
        let pull: Workspace.MailPull = { _, account, mode, _ in
            requested.append(account.id)
            XCTAssertEqual(mode, .inboxFirst)
            XCTAssertEqual(mail.inboxRecovery(for: issue), .checking)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.recoverInbox(issue, with: .retry, pull: pull)
        mail.recoverInbox(issue, with: .retry, pull: pull)
        try await ready { !mail.syncing }
        XCTAssertEqual(requested, [work.id])
        XCTAssertNil(mail.visibleSyncIssue)
        XCTAssertNil(mail.accountId)
        XCTAssertNil(mail.sheet)
        XCTAssertEqual(mail.query, "quote")
    }

    func testRetryDoesNotFollowAChangedWarningOrAnotherMailbox() async throws {
        let mail = try await outlookInbox()
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let home = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        mail.syncFailed(work, MailFailure(code: "offline"))
        let issue = try XCTUnwrap(mail.visibleSyncIssue)
        let pull: Workspace.MailPull = { _, _, _, _ in
            XCTFail("An old Retry button must not refresh another inbox")
            throw MailFailure(code: "offline")
        }
        mail.accountId = home.id
        mail.recoverInbox(issue, with: .retry, pull: pull)
        XCTAssertFalse(mail.syncing)
        mail.accountId = nil
        mail.syncFailed(home, MailFailure(code: "offline"))
        mail.recoverInbox(issue, with: .retry, pull: pull)
        XCTAssertFalse(mail.syncing)
        mail.accountId = work.id
        mail.syncFailed(work, MailFailure(code: "rateLimited"))
        XCTAssertEqual(mail.inboxRecovery(for: try XCTUnwrap(mail.visibleSyncIssue)), .settings)
        mail.recoverInbox(issue, with: .retry, pull: pull)
        XCTAssertNil(mail.sheet)
        XCTAssertFalse(mail.syncing)
    }

    func testManualOutlookRefreshShowsArrivalsAcrossAnUnchangedPage() async throws {
        let mail = try await outlookInbox()
        let engine = try XCTUnwrap(mail.engine)
        let original = mail.rows.map(\.id)
        let first = try XCTUnwrap(original.first)
        let second = try XCTUnwrap(original.dropFirst().first { $0.accountId == first.accountId })

        // Keep both arrivals out of the cached inbox until their respective pulls commit.
        let later: MailReceipt = try await engine.call(
            .init(op: "mutate", keys: [second], action: .archive), lane: .write)
        let earlier: MailReceipt = try await engine.call(
            .init(op: "mutate", keys: [first], action: .archive), lane: .write)
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.rows.map(\.id), original.filter { $0 != first && $0 != second })
        XCTAssertEqual(Set(mail.rows.map(\.accountId)), ["work", "personal"])

        // The table offers New mail only when the reader is away from the top.
        mail.selection = try XCTUnwrap(mail.rows.last?.id)
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 840, height: 360),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.isRestorable = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        func table(in view: NSView) -> NSScrollView? {
            if let scroll = view as? NSScrollView { return scroll }
            for child in view.subviews {
                if let scroll = table(in: child) { return scroll }
            }
            return nil
        }
        try await ready {
            content.layoutSubtreeIfNeeded()
            return (table(in: content)?.documentVisibleRect.minY ?? 0) > 0
        }
        let scroll = try XCTUnwrap(table(in: content))
        let document = try XCTUnwrap(scroll.documentView)
        func showsNewMail() -> Bool {
            content.layoutSubtreeIfNeeded()
            return document.subviews.contains {
                $0 is NSHostingView<NewMailButton> && !$0.isHidden && $0.frame.intersects(scroll.documentVisibleRect)
            }
        }
        XCTAssertFalse(showsNewMail())

        let (unchanged, releaseSecond) = AsyncStream<Void>.makeStream()
        let (arrival, releaseThird) = AsyncStream<Void>.makeStream()
        defer {
            releaseSecond.finish()
            releaseThird.finish()
        }
        var page = 0
        mail.refresh { _, account, _, store in
            guard account.id == first.accountId else {
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
            page += 1
            switch page {
            case 1:
                try await store.perform(.init(op: "undo", receipt: earlier.receipt))
                return ProviderResult(more: true, changed: 1, incomplete: true)
            case 2:
                for await _ in unchanged {}
                return ProviderResult(more: true, changed: 0, incomplete: true)
            case 3:
                for await _ in arrival {}
                try await store.perform(.init(op: "undo", receipt: later.receipt))
                return ProviderResult(more: false, changed: 1, incomplete: false)
            default:
                XCTFail("Unexpected fourth Outlook page")
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
        }
        // The unchanged page can itself trigger a reload. Don't let it mask a late first page.
        try await ready { !mail.syncing || (page == 2 && mail.rows.first?.id == first && showsNewMail()) }
        XCTAssertEqual(page, 2)
        XCTAssertTrue(showsNewMail())
        releaseSecond.finish()

        try await ready { !mail.syncing || (page == 3 && !mail.fetching) }
        XCTAssertEqual(page, 3)
        XCTAssertTrue(mail.syncing)
        XCTAssertEqual(mail.rows.map(\.id), original.filter { $0 != second })
        XCTAssertTrue(showsNewMail())

        releaseThird.finish()
        try await ready { !mail.syncing && !mail.fetching }
        XCTAssertEqual(mail.rows.map(\.id), original)
    }

    func testInboxFirstIsConsumedOncePerMailboxDuringImport() async throws {
        let mail = try await outlookInbox()
        var pages = [String: [Workspace.PageMode]]()
        let pull: Workspace.MailPull = { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            return ProviderResult(more: pages[account.id]?.count == 1, changed: 0, incomplete: false)
        }
        mail.refresh(pull: pull)
        try await ready { !mail.syncing }
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        mail.refresh(intent: .inboxes(["personal"]), pull: pull)
        try await ready { !mail.syncing }
        XCTAssertEqual(pages["work"], [.inboxFirst, .foreground, .foreground, .foreground])
        XCTAssertEqual(pages["personal"], [.inboxFirst, .foreground, .foreground, .inboxFirst])
    }

    func testManualInboxCheckDuringBackgroundPageSurvivesATickAndRunsOnce() async throws {
        let mail = try await outlookInbox()
        var pages = [String: [Workspace.PageMode]]()
        var release = false
        defer { release = true }
        mail.refresh(background: true) { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            while !release { try await Task.sleep(for: .milliseconds(10)) }
            return ProviderResult(more: true, changed: 0, incomplete: false)
        }
        try await ready { pages.count == 2 }
        mail.refresh(only: ["work"])
        mail.checkForMail(background: true)
        mail.refresh(only: ["work"])
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(pages["work"], [.background, .inboxFirst])
        XCTAssertEqual(pages["personal"], [.background])
    }

    func testQueuedInboxCheckDoesNotCrossAProviderHoldOrReplacementLogin() async throws {
        let mail = try await outlookInbox()
        let original = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var pages = [String: [Workspace.PageMode]]()
        var release = false
        defer { release = true }
        let pull: Workspace.MailPull = { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            while !release { try await Task.sleep(for: .milliseconds(10)) }
            if account == work { throw MailFailure(code: "rateLimited") }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.refresh(background: true, pull: pull)
        try await ready { pages.count == 2 }
        mail.refresh()
        let replacement = MailAccount(id: original.id, provider: .graph, email: "other@example.test",
                                      name: "", aliases: [], signature: "", sample: false)
        mail.accounts = [work, replacement]
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(mail.pausedByProvider(), [work.id])
        mail.refresh(only: [work.id], pull: pull)
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        XCTAssertEqual(pages[work.id], [.background])
        XCTAssertEqual(pages[replacement.id], [.background, .foreground])
    }

    func testReconnectAndRefreshWhileAnotherMailCheckIsStarting() async throws {
        for explicit in [false, true] {
            let mail = try await outlookInbox()
            let outlook = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
            mail.syncFailed(outlook, MailFailure(code: "offline"))
            var attempts: [String] = []
            mail.refresh(only: ["work"], intent: .automatic) { _, account, mode, _ in
                XCTAssertEqual(mode, explicit ? .inboxFirst : .foreground)
                attempts.append(account.id)
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
            // No suspension here. The task exists, but the first page has not started.
            if explicit { mail.refresh() }
            else { mail.checkForMail(background: false, returning: true) }
            try await ready { !mail.syncing }
            XCTAssertEqual(attempts.sorted(), ["personal", "work"])
            XCTAssertNil(mail.syncIssues[outlook.id])
        }
    }

    func testOfflineWakeRechecksTheDueMailboxWithoutAnotherNetworkEvent() async throws {
        let (mail, _) = try await inbox()
        let sendAt = Date.now.unixSeconds + 120
        let sent = try await send("Quote", from: mail, at: sendAt)
        mail.accounts = mail.accounts.map {
            MailAccount(id: $0.id, provider: .graph, email: $0.email, name: $0.name,
                        aliases: [], signature: "", sample: false)
        }
        let work = try XCTUnwrap(mail.accounts.first { $0.id == sent.item.accountId })
        let wake = sent.item.date.addingTimeInterval(900)
        let due = try await mail.dueForDelivery(at: wake)
        XCTAssertEqual(due, [work.id])
        mail.deliveryPullFailed(work.id, started: wake)
        mail.syncFailed(work, MailFailure(code: "offline"), now: wake)

        // A different account is still connecting when Wi-Fi recovers.
        var attempts: [String] = []
        var release = false
        defer { release = true }
        mail.refresh(background: true, only: ["personal"], intent: .automatic) { _, account, mode, _ in
            attempts.append(account.id)
            XCTAssertEqual(mode, .background)
            if account.id == "personal" {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { attempts == ["personal"] }
        mail.checkForMail(background: true, now: wake.addingTimeInterval(10))
        try await ready { attempts.contains(work.id) }
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(attempts, ["personal", "work"])
    }

    func testWakeGetsOneEarlyRetryEvenWhenAlreadyOfflineBeforeSleep() async throws {
        let mail = try await outlookInbox()
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        mail.syncFailed(work, MailFailure(code: "offline"), now: .now.addingTimeInterval(-3600))

        var attempts = 0
        var release = false
        defer { release = true }
        mail.refresh(background: true, only: ["personal"], intent: .automatic) { _, account, _, _ in
            if account.id == "personal" {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
            } else {
                attempts += 1
                if attempts == 1 { throw MailFailure(code: "offline") }
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.checkForMail(background: true, returning: true)
        try await ready { attempts == 1 && !mail.checkingInbox(work) }
        let finished = Date.now
        mail.checkForMail(background: true, now: finished.addingTimeInterval(10))
        try await ready { attempts == 2 }
        release = true
        try await ready { !mail.syncing }
        XCTAssertNil(mail.syncIssues[work.id])
    }

    func testDeadlineDuringAnUnsuccessfulPullRemainsDue() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Flight", from: mail, at: Date.now.unixSeconds + 120)
        mail.accounts = mail.accounts.map {
            MailAccount(id: $0.id, provider: .graph, email: $0.email, name: $0.name,
                        aliases: [], signature: "", sample: false)
        }
        var started: [String] = []
        var release = false
        defer { release = true }
        mail.refresh(only: ["work"]) { _, account, mode, _ in
            XCTAssertEqual(mode, account.id == "work" ? .inboxFirst : .foreground)
            started.append(account.id)
            if account.id == "work" {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { started == ["work"] }
        mail.checkForMail(background: true, now: sent.item.date)
        // The second mailbox only starts after the tick has read the delivery schedule.
        try await ready { started.contains("personal") }
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(started, ["work", "personal"])
        let due = try await mail.dueForDelivery(at: sent.item.date.addingTimeInterval(1))
        XCTAssertEqual(due, ["work"])
    }

    func testManualOutlookRefreshChecksInboxAgainAfterNetworkChanges() async throws {
        let mail = try await outlookInbox()
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        var modes: [Workspace.PageMode] = []
        var release = false
        defer { release = true }
        mail.refresh(only: [account.id]) { _, mailbox, mode, _ in
            guard mailbox.id == account.id else { return ProviderResult(more: false, changed: 0, incomplete: false) }
            modes.append(mode)
            if modes.count == 1 {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { modes.count == 1 }
        mail.checkForMail(background: false, returning: true)
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(modes, [.inboxFirst, .inboxFirst])
        XCTAssertNil(mail.syncIssues[account.id])
        mail.refresh(only: [account.id], intent: .automatic) { _, _, mode, _ in
            modes.append(mode)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { !mail.syncing }
        XCTAssertEqual(modes, [.inboxFirst, .inboxFirst, .foreground])
    }

    func testReconnectAfterAnOfflineRefreshRetriesJustTheRequestedInbox() async throws {
        let mail = try await outlookInbox()
        var pages = [String: [Workspace.PageMode]]()
        let pull: Workspace.MailPull = { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            if account.id == "work", pages[account.id]?.count == 2 {
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        mail.refresh(only: ["work"], pull: pull)
        try await ready { !mail.syncing }
        XCTAssertNotNil(mail.syncIssues["work"])
        XCTAssertEqual(pages["work"], [.foreground, .inboxFirst])

        // Wi-Fi comes back after the failed pull has finished. The next automatic
        // page must still check the Inbox, even if history is already in progress.
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        XCTAssertNil(mail.syncIssues["work"])
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        XCTAssertEqual(pages["work"], [.foreground, .inboxFirst, .inboxFirst, .foreground])
        XCTAssertEqual(pages["personal"], [.foreground, .foreground, .foreground])
    }

    func testFailedAlertDoesNotForgetAnInterruptedOutlookInboxCheck() async throws {
        let mail = try await outlookInbox()
        let account = try XCTUnwrap(mail.accounts.first)
        var recovery = SyncRecovery()
        let now = Date.now
        recovery.failed(account, code: "offline", retryAfter: nil, at: now, inboxFirst: true)
        // A reminder checks for replies while the same mailbox is still offline.
        recovery.failed(account, code: "offline", retryAfter: nil, at: now.addingTimeInterval(1))
        XCTAssertTrue(recovery.retryInbox(account))
        XCTAssertEqual(recovery.due([account], at: now.addingTimeInterval(2), background: true, returning: true), [account.id])
        recovery.succeeded(account, more: false, resumeAt: nil, at: now.addingTimeInterval(3))
        recovery.failed(account, code: "offline", retryAfter: nil, at: now.addingTimeInterval(4))
        XCTAssertFalse(recovery.retryInbox(account))
    }

    func testReconnectDuringABackgroundInboxRetryKeepsItsBudgetAndChecksOnlyOnceMore() async throws {
        let mail = try await outlookInbox()
        let account = try XCTUnwrap(mail.accounts.first)
        mail.accounts = [account]
        mail.refresh { _, _, _, _ in throw MailFailure(code: "offline") }
        try await ready { !mail.syncing }
        var modes = [Workspace.PageMode]()
        var release = false
        defer { release = true }
        mail.refresh(background: true, intent: .automatic) { _, _, mode, _ in
            modes.append(mode)
            if modes.count == 1 {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { modes.count == 1 }
        mail.checkForMail(background: true, returning: true)
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(modes, [.backgroundInboxFirst, .backgroundInboxFirst])
        XCTAssertNil(mail.syncIssues[account.id])
    }

    func testOfflineRefreshDoesNotUpgradeBackgroundWorkOrFollowAReplacementLogin() async throws {
        let mail = try await outlookInbox()
        let outlook = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let original = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        mail.refresh { _, _, _, _ in throw MailFailure(code: "offline") }
        try await ready { !mail.syncing }
        let replacement = MailAccount(id: original.id, provider: .graph, email: "new@example.test",
                                      name: "", aliases: [], signature: "", sample: false)
        mail.accounts = [outlook, replacement]
        var pages = [String: [Workspace.PageMode]]()
        let pull: Workspace.MailPull = { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.refresh(background: true, only: [outlook.id], intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        mail.refresh(intent: .automatic, pull: pull)
        try await ready { !mail.syncing }
        XCTAssertEqual(pages[outlook.id], [.backgroundInboxFirst, .foreground])
        XCTAssertEqual(pages[replacement.id], [.foreground])
        XCTAssertTrue(Workspace.PageMode.backgroundInboxFirst.usesBackgroundBudget)
        XCTAssertTrue(Workspace.PageMode.backgroundInboxFirst.checksInboxFirst)
    }

    func testReconnectingDuringAStalledCheckRetriesOnlyAnOfflineFailure() async throws {
        for failure in ["offline", "unauthorized", "rateLimited", "uncertain", "success"] {
            let (mail, _) = try await inbox()
            let original = try XCTUnwrap(mail.accounts.first)
            let outlook = MailAccount(id: original.id, provider: .graph, email: original.email,
                                      name: original.name, aliases: [], signature: "", sample: false)
            mail.accounts = [outlook]
            var attempts = 0
            var release = false
            defer { release = true }
            mail.refresh(background: true) { _, account, _, _ in
                XCTAssertEqual(account.id, outlook.id)
                attempts += 1
                if attempts == 1 {
                    while !release { try await Task.sleep(for: .milliseconds(10)) }
                    if failure != "success" { throw MailFailure(code: failure) }
                }
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
            try await ready { attempts == 1 }
            mail.checkForMail(background: true, returning: true)
            mail.checkForMail(background: false, returning: true)
            release = true
            try await ready { !mail.syncing }
            XCTAssertEqual(attempts, failure == "offline" ? 2 : 1, failure)
            if failure == "offline" { XCTAssertNil(mail.syncIssues[outlook.id]) }
        }
    }

    func testCheckingOnlyOutlookDuringAReminderDoesNotRefreshGmail() async throws {
        let (sample, engine) = try await inbox()
        // A demo workspace has no credential store. An attempted refresh
        // leaves a local failure for exactly the accounts it tried.
        let suite = UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let mail = Workspace(demoPreferences: defaults)
        mail.engine = engine
        mail.accounts = sample.accounts.map {
            MailAccount(id: $0.id, provider: $0.id == "work" ? .gmail : .graph,
                        email: $0.email, name: $0.name, aliases: [], signature: "", sample: false)
        }
        let outlook = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let gmail = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        mail.syncsForAlerts = true
        XCTAssertEqual(mail.freshen(due: [gmail.id], shown: []), [gmail.id])
        mail.refresh(only: [outlook.id])
        XCTAssertTrue(mail.checkingInbox(outlook))
        XCTAssertFalse(mail.checkingInbox(gmail))
        try await ready { !mail.syncing && mail.syncIssues[outlook.id] != nil }
        XCTAssertNil(mail.syncIssues[gmail.id])
        XCTAssertFalse(mail.checkingInbox(outlook))
    }

    func testManualOutlookRefreshDoesNotWaitForOtherSignIns() async throws {
        let (mail, _) = try await inbox()
        mail.accounts = mail.accounts.map {
            MailAccount(id: $0.id, provider: $0.id == "work" ? .gmail : .graph,
                        email: $0.email, name: $0.name, aliases: [], signature: "", sample: false)
        }
        let outlook = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let gmail = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var attempts = [String]()
        var release = false
        defer { release = true }
        mail.refresh { _, account, _, _ in
            attempts.append(account.id)
            if account == gmail {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
            } else if attempts.filter({ $0 == outlook.id }).count == 1 {
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { mail.syncIssues[outlook.id] != nil && attempts.count == 2 }
        XCTAssertTrue(mail.canRefresh(outlook))
        XCTAssertFalse(mail.canRefresh(gmail))
        // Settings requests only this mailbox. Two quick taps must coalesce.
        mail.refresh(only: [outlook.id])
        XCTAssertFalse(mail.canRefresh(outlook))
        // Saving a signature reloads the same mailbox while its request is queued.
        let edited = MailAccount(id: outlook.id, provider: outlook.provider, email: outlook.email,
                                 name: outlook.name, aliases: [], signature: "Regards", sample: false)
        mail.accounts = [gmail, edited]
        XCTAssertFalse(mail.canRefresh(edited))
        mail.refresh(only: [edited.id])
        try await ready { mail.syncIssues[outlook.id] == nil && mail.canRefresh(edited) }
        XCTAssertFalse(mail.canRefresh(gmail))
        XCTAssertTrue(mail.syncing)
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(attempts.sorted(), ["personal", "personal", "work"])
    }

    func testTargetedRefreshDoesNotLoseAnotherRequestOrBreakAProviderHold() async throws {
        let (mail, _) = try await inbox()
        let active = mail.accounts.map {
            MailAccount(id: $0.id, provider: .graph, email: $0.email,
                        name: $0.name, aliases: [], signature: "", sample: false)
        }
        let held = MailAccount(id: "held", provider: .graph, email: "held@example.test",
                               name: "Held", aliases: [], signature: "", sample: false)
        let waiting = MailAccount(id: "waiting", provider: .gmail, email: "waiting@example.test",
                                  name: "Waiting", aliases: [], signature: "", sample: false)
        mail.accounts = active + [held, waiting]
        mail.syncFailed(held, MailFailure(code: "rateLimited"))
        XCTAssertFalse(mail.canRefresh(held))
        var attempts = [String]()
        var release = false
        defer { release = true }
        mail.refresh(only: [waiting.id]) { _, account, _, _ in
            attempts.append(account.id)
            if account == waiting {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
                throw MailFailure(code: "offline")
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { attempts == [waiting.id] }
        for item in active + [held, waiting] { mail.refresh(only: [item.id]) }
        try await ready { attempts.count >= 3 }
        release = true
        try await ready { !mail.syncing }
        XCTAssertEqual(attempts.sorted(), ["personal", "waiting", "work"])
        XCTAssertNotNil(mail.syncIssues[held.id])
        XCTAssertTrue(mail.canRefresh(waiting))
    }

    func testOutlookShowsFreshMailWhileAnotherAccountWaitsToSignIn() async throws {
        for inactive in [false, true] {
            let (mail, _) = try await inbox()
            mail.accounts = mail.accounts.sorted { $0.id > $1.id }.map {
                MailAccount(id: $0.id, provider: $0.id == "work" ? .gmail : .graph,
                            email: $0.email, name: $0.name, aliases: [], signature: "", sample: false)
            }
            let outlook = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
            let message = try XCTUnwrap(mail.rows.first { $0.accountId == outlook.id })
            // The store has this row but the visible page still predates it.
            mail.rows.removeAll { $0.id == message.id }
            mail.syncFailed(outlook, MailFailure(code: "offline"))
            var attempts: [String] = []
            var release = false
            defer { release = true }
            mail.refresh(background: inactive) { _, account, mode, _ in
                let first = account == outlook && !attempts.contains(account.id)
                XCTAssertEqual(mode, inactive ? .background : (first ? .inboxFirst : .foreground))
                attempts.append(account.id)
                if account.id == "work" {
                    while !release { try await Task.sleep(for: .milliseconds(10)) }
                }
                return ProviderResult(more: false, changed: 1, incomplete: false)
            }
            try await ready {
                attempts.count == 2 && mail.syncIssues[outlook.id] == nil &&
                !mail.fetching && mail.rows.contains { $0.id == message.id }
            }
            XCTAssertTrue(mail.syncing)
            mail.checkForMail(background: inactive, now: .now.addingTimeInterval(inactive ? 31 : 16))
            try await ready { attempts.count == 3 }
            XCTAssertTrue(mail.syncing)
            release = true
            try await ready { !mail.syncing }
            XCTAssertEqual(attempts.sorted(), ["personal", "personal", "work"])
        }
    }

    func testThirdAccountShowsOutlookMailWhileTwoSignInsArePending() async throws {
        let (mail, _) = try await inbox()
        let personal = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        let outlook = MailAccount(id: personal.id, provider: .graph, email: personal.email,
                                  name: personal.name, aliases: [], signature: "", sample: false)
        let stalled = ["work", "studio"].map {
            MailAccount(id: $0, provider: .gmail, email: "\($0)@northwind.example",
                        name: $0, aliases: [], signature: "", sample: false)
        }
        mail.accountId = nil
        mail.accounts = stalled + [outlook]
        let message = try XCTUnwrap(mail.rows.first { $0.accountId == outlook.id })
        mail.rows.removeAll { $0.id == message.id }
        mail.syncFailed(outlook, MailFailure(code: "offline"))

        var waiting = Set<String>()
        var release = false
        defer { release = true }
        mail.refresh(background: true) { _, account, _, _ in
            if account.id == outlook.id {
                return ProviderResult(more: false, changed: 1, incomplete: false)
            }
            waiting.insert(account.id)
            defer { waiting.remove(account.id) }
            let deadline = ContinuousClock.now.advanced(by: .seconds(3))
            while !release && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(10))
            }
            throw MailFailure(code: "unauthorized")
        }
        try await ready {
            !mail.syncing || (waiting.count == 2 && mail.syncIssues[outlook.id] == nil &&
                !mail.fetching && mail.rows.contains { $0.id == message.id })
        }
        XCTAssertEqual(waiting, Set(stalled.map(\.id)), "Outlook should show new mail before either sign-in finishes")
        release = true
        try await ready { !mail.syncing && !mail.fetching }
        for account in stalled { XCTAssertNotNil(mail.syncIssues[account.id]) }
        XCTAssertNil(mail.syncIssues[outlook.id])
    }

    func testSignInChangesReachTheOutboxWhileTheOtherMailboxWaits() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await send("Printer", from: mail, at: Date.now.addingTimeInterval(3600).unixSeconds)
        try await settle(mail)
        // Use two connected account descriptors over a local fixture. No provider
        // or credential store is used. Each pull below sees the real encrypted queue.
        mail.accounts = mail.accounts.sorted { $0.id > $1.id }.map {
            MailAccount(id: $0.id, provider: .imap, email: $0.email, name: $0.name,
                        aliases: $0.aliases, signature: $0.signature, sample: false)
        }
        XCTAssertEqual(mail.accounts.map(\.id), ["work", "personal"])
        try await mail.loadSideLists()
        for attempt in ["reconnected", "smtpLogin", "unauthorized"] {
            // The store has a newer version than the displayed queue. A
            // refusal is a reason to read it, never a reason to guess its state.
            let marker = MailQueue(draftId: "stale", accountId: "work", subject: "Stale", state: "queued",
                                   ticket: "earlier", due: sent.item.due)
            var previous = sent.item
            if attempt == "reconnected" { previous.needsSignIn = true }
            mail.outbox = [previous, marker]
            var order = [String]()
            mail.refresh(background: true) { _, account, _, source in
                XCTAssertTrue(source === engine)
                order.append(account.id)
                if account.id == "work" {
                    if attempt == "unauthorized" { throw MailFailure(code: attempt) }
                    return ProviderResult(more: false, changed: 0, incomplete: false,
                                          outgoingError: attempt == "smtpLogin" ? attempt : nil)
                }
                try await self.ready { mail.outbox == [sent.item] }
                XCTAssertEqual(mail.outbox, [sent.item], attempt)
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
            try await ready { !mail.syncing }
            XCTAssertEqual(order.sorted(), ["personal", "work"])
        }
    }

    func testSignInDuringUndoKeepsTheSameNoticeAndDeadline() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Proof", from: mail)
        try await settle(mail)
        let notice = try XCTUnwrap(mail.notice)
        XCTAssertEqual(notice.message, "Queued")
        var held = sent.item
        held.needsSignIn = true
        mail.outbox = [held]
        XCTAssertEqual(mail.notice?.message, "Sign in again to send")
        XCTAssertEqual(mail.notice?.id, notice.id)
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)
        XCTAssertEqual(mail.notice?.sendDeadline, notice.sendDeadline)
        mail.outbox = [sent.item]
        XCTAssertEqual(mail.notice?.message, notice.message)
        XCTAssertEqual(mail.notice?.id, notice.id)
        XCTAssertEqual(mail.notice?.sendDeadline, notice.sendDeadline)
        XCTAssertTrue(mail.undoShortcutTargets(sent.receipt))
        mail.undoLast()
        try await ready { mail.editor?.id == sent.item.draftId }
        XCTAssertEqual(mail.editor?.draft.body, "Proof")
    }

    func testSignInChangeKeepsNumberAndScheduleWhenCyclingReceipts() async throws {
        let (mail, _) = try await inbox()
        let first = try await send("First", from: mail)
        let last = try await send("Next", from: mail, at: Date.now.addingTimeInterval(3600).unixSeconds)
        try await settle(mail)
        let notice = try XCTUnwrap(mail.notice)
        XCTAssertEqual(notice.message, "Scheduled · \(last.item.date.deliveryTime(relativeTo: .now)) #2")
        var held = last.item
        held.needsSignIn = true
        mail.outbox = [held, first.item]
        XCTAssertEqual(mail.notice?.message, "Sign in again to send #2")
        mail.showOtherSend(for: last.receipt)
        XCTAssertEqual(mail.notice?.message, "Queued")
        mail.showOtherSend(for: first.receipt)
        XCTAssertEqual(mail.notice?.message, "Sign in again to send #2")
        XCTAssertEqual(mail.notice?.sendDeadline, notice.sendDeadline)
        XCTAssertEqual(mail.notice?.scheduled, true)
        mail.outbox = [first.item, last.item]
        XCTAssertEqual(mail.notice?.message, notice.message)
        XCTAssertEqual(mail.notice?.sendDeadline, notice.sendDeadline)
    }

    func testSwitchingSendReceiptsPreservesDeadlinesAndMovesKeyboardUndo() async throws {
        let (mail, engine) = try await inbox()
        let first = try await send("Scheduled", from: mail, at: Date.now.addingTimeInterval(3600).unixSeconds)
        let deadline = try XCTUnwrap(mail.notice?.sendDeadline)
        XCTAssertFalse(mail.hasOtherSend(for: first.receipt))
        let last = try await send("Now", from: mail)
        try await settle(mail)
        XCTAssertTrue(mail.hasOtherSend(for: last.receipt))
        mail.showOtherSend(for: last.receipt)
        XCTAssertEqual(mail.notice?.receipt, first.receipt)
        XCTAssertEqual(mail.notice?.sendDeadline, deadline)
        XCTAssertEqual(mail.notice?.scheduled, true)
        XCTAssertTrue(mail.undoShortcutTargets(first.receipt))
        XCTAssertFalse(mail.undoShortcutTargets(last.receipt))
        mail.showOtherSend(for: last.receipt) // Stale click.
        XCTAssertEqual(mail.notice?.receipt, first.receipt)
        mail.showOtherSend(for: first.receipt)
        XCTAssertEqual(mail.notice?.receipt, last.receipt)
        mail.showOtherSend(for: last.receipt)
        mail.undoLast()
        try await ready { mail.editor?.id == first.item.draftId }
        let pending: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertEqual(pending.map(\.ticket), [last.item.ticket])
    }

    func testScheduledLinkReturnsOnlyWithItsOwnSend() async throws {
        let (mail, _) = try await inbox()
        let scheduled = try await send("Next week", from: mail, at: Date.now.addingTimeInterval(3600).unixSeconds)
        XCTAssertEqual(mail.notice?.scheduled, true)
        let immediate = try await send("Now", from: mail)
        XCTAssertEqual(mail.notice?.scheduled, false)
        try await settle(mail)
        mail.undoLast(immediate.receipt)
        try await ready { mail.editor?.id == immediate.item.draftId }
        mail.editor = nil
        try await ready { mail.notice?.receipt == scheduled.receipt }
        XCTAssertEqual(mail.notice?.scheduled, true)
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

    func testReofferedSendUsesItsOriginalDeadlineInsteadOfANoticeTimer() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Returning to my send", from: mail)
        let shown = try XCTUnwrap(mail.notice)
        let deadline = try XCTUnwrap(shown.sendDeadline)

        // Make the generic notice timer finish first, as it can after an archive is undone.
        mail.announce(shown.message, receipt: sent.receipt, for: .zero)
        try await pause()
        XCTAssertLessThan(ContinuousClock.now, deadline)
        XCTAssertEqual(mail.notice?.receipt, sent.receipt)
        XCTAssertEqual(mail.notice?.sendDeadline, deadline)
        XCTAssertTrue(mail.undoShortcutTargets(sent.receipt))

        // A later, unrelated notice must still get its own timer.
        mail.announce("Moved to Done", for: .zero)
        XCTAssertEqual(mail.notice?.message, "Moved to Done")
        try await ready { mail.notice?.receipt == sent.receipt }
        XCTAssertEqual(mail.notice?.sendDeadline, deadline)
    }

    func testUndoingAnArchiveOffersTheSendAgainForItsRemainingTime() async throws {
        let (mail, _) = try await inbox()
        let sent = try await send("Before archiving", from: mail)
        let deadline = try XCTUnwrap(mail.notice?.sendDeadline)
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
        XCTAssertEqual(mail.notice?.sendDeadline, deadline)
        try await Task.sleep(until: deadline, clock: .continuous)
        // Expired sends are unavailable even if the main actor has not cleared the notice yet.
        XCTAssertFalse(mail.canUndo)
        try await ready { mail.notice == nil }
        XCTAssertFalse(mail.undo.contains(sent.receipt))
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
