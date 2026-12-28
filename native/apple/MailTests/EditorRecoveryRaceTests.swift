import Observation
import XCTest
@testable import Spoke

@MainActor
final class EditorRecoveryRaceTests: XCTestCase {
    private static let key = Data(repeating: 53, count: 32).base64EncodedString()

    private func reply() async throws -> (EditorSession, URL) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Self.key)
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        let account = try XCTUnwrap(accounts.first { $0.id == "work" })
        let draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: account.id, threadId: "quote", mode: .reply), lane: .write)
        let editor = EditorSession(engine: engine, draft: draft, account: account, sender: account.email, existing: false)
        return (editor, directory)
    }

    /// Another window queues the saved reply, then undoes it after our next save is refused.
    private func rejectedReply() async throws -> (EditorSession, URL) {
        let (editor, directory) = try await reply()
        let engine = editor.engine
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        try await editor.flush()
        let saved = editor.draft
        let queued: MailQueue = try await engine.call(
            .init(op: "queue", draft: saved, sender: editor.sender, expectedRevision: saved.revision), lane: .write)
        editor.draft.body = "One more line"
        editor.draft.revision += 1
        try await expectConflict(editor)
        let restored: ComposeDraft = try await engine.call(queued.cancellation, lane: .write)
        XCTAssertEqual(restored, saved)
        return (editor, directory)
    }

    private func expectConflict(_ editor: EditorSession) async throws {
        do {
            try await editor.flush()
            XCTFail("The store should have rejected this revision")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "conflict")
        }
        XCTAssertTrue(editor.needsRecovery)
        guard case .failed = editor.status.save else { return XCTFail("Missing save failure") }
        XCTAssertFalse(editor.status.save.canRetry, "A conflict requires recovery, not an ordinary save")
    }

    private func typeDuringRetry(_ editor: EditorSession) {
        // The retry has selected its snapshot when it changes the save status.
        // Deliver the next edit at that point without racing the worker queue.
        withObservationTracking {
            _ = editor.status.save
        } onChange: {
            MainActor.assumeIsolated {
                editor.draft.body = "Last line"
                editor.draft.revision += 1
                editor.autosave(editor.draft)
            }
        }
    }

    func testAcceptedRetryPersistsEditsMadeDuringRecoveryBeforeFlushReturns() async throws {
        let (editor, directory) = try await rejectedReply()
        typeDuringRetry(editor)
        try await editor.flush()
        XCTAssertEqual(editor.draft.body, "Last line")
        XCTAssertEqual(editor.status.save, .saved)
        XCTAssertFalse(editor.needsRecovery)

        await editor.engine.shutdown()
        let reopened = try await MailEngine.open(directory: directory, key: Self.key)
        addTeardownBlock { await reopened.shutdown() }
        let stored: ComposeDraft = try await reopened.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: editor.id))
        XCTAssertEqual(stored, editor.draft)
        let outbox: [MailQueue] = try await reopened.call(.init(op: "outbox"))
        XCTAssertTrue(outbox.isEmpty)
    }

    func testRejectedRetryKeepsLatestEditOpenAndPreservesOtherWindow() async throws {
        let (editor, _) = try await rejectedReply()
        var other = editor.draft
        other.body = "Other window"
        let _: ComposeDraft = try await editor.engine.call(
            .init(op: "save", draft: other, expectedRevision: other.revision - 1), lane: .write)
        typeDuringRetry(editor)
        try await expectConflict(editor)
        XCTAssertEqual(editor.draft.body, "Last line")
        let stored: ComposeDraft = try await editor.engine.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: editor.id))
        XCTAssertEqual(stored, other)
    }

    func testEmptyOrSignatureOnlyReplyStopsBeforeTheOutbox() async throws {
        let (editor, _) = try await reply()
        let initial = editor.draft
        let signature = editor.account.signature
        for body in ["", " \r\n\t ", initial.body,
                     "\n--\r\n" + signature.replacingOccurrences(of: "\n", with: "\r\n"),
                     "\r-- \r" + signature.replacingOccurrences(of: "\n", with: "\r")] {
            editor.draft.body = body
            editor.draft.revision += 1
            editor.draft.sendAt = Int64(Date().timeIntervalSince1970) + 3600
            XCTAssertTrue(editor.draft.emptyReply(signature: signature))
            do {
                try await editor.queue(editor.draft) { _ in
                    XCTFail("The empty reply reached the queue")
                    throw MailFailure(code: "storage")
                }
                XCTFail("The empty reply was scheduled")
            } catch let failure as MailFailure {
                XCTAssertEqual(failure.code, "emptyReply")
            }
            XCTAssertFalse(editor.inOutbox)
            XCTAssertFalse(editor.busy)
            XCTAssertNil(editor.deliveryNotice)
        }
        var allowed = initial
        allowed.body = "\n\n-- \n \r\n"
        XCTAssertTrue(allowed.emptyReply(signature: " \n"))
        XCTAssertTrue(allowed.emptyReply(signature: ""))
        allowed.body = "--"
        XCTAssertTrue(allowed.emptyReply(signature: signature))
        for text in ["Can we hold the price?" + initial.body, initial.body + "\nP.S. See you Friday.",
                     "> Confirmed", "-- revised", "Thanks!"] {
            allowed.body = text
            XCTAssertFalse(allowed.emptyReply(signature: signature))
        }
        allowed = initial
        allowed.attachments = [.init(name: "note.txt", mime: "text/plain", data: "b2s=")]
        XCTAssertFalse(allowed.emptyReply(signature: signature))
        allowed = initial
        allowed.threadId = nil
        XCTAssertFalse(allowed.emptyReply(signature: signature))
    }

    func testEngineEmptyReplyRejectionKeepsTheEditorOpen() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Hold until Friday?"
        editor.draft.revision += 1
        do {
            try await editor.queue(editor.draft) { _ in throw MailFailure(code: "emptyReply") }
            XCTFail("The engine rejected the reply")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "emptyReply")
        }
        XCTAssertFalse(editor.busy)
        XCTAssertFalse(editor.inOutbox)
        XCTAssertFalse(editor.needsRecovery)
        XCTAssertNil(editor.deliveryNotice)
        editor.draft.body = "Hold until Monday?"
        editor.draft.revision += 1
        try await editor.flush()
        XCTAssertEqual(editor.draft.body, "Hold until Monday?")
    }

    /// Queues with a stubbed engine and returns the request it got, or nil if none was made.
    private func refuse(_ editor: EditorSession, intent: ComposerSendIntent = .send,
                        code: String, acknowledging: Bool, expecting: String, delay: UndoSendDelay = .ten) async throws -> MailRequest? {
        var sent: MailRequest?
        do {
            try await editor.queue(editor.draft, intent: intent, acknowledgeMissing: acknowledging, undoDelay: delay) { request in
                sent = request
                throw MailFailure(code: code)
            }
            XCTFail("The send should have been refused")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, expecting)
        }
        XCTAssertFalse(editor.busy)
        XCTAssertFalse(editor.inOutbox)
        XCTAssertFalse(editor.needsRecovery)
        XCTAssertNil(editor.deliveryNotice)
        XCTAssertNil(editor.failure)
        return sent
    }

    func testSendAndDoneUsesExactQueueRequestAndNormalSendAfterUndo() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        let snapshot = editor.draft
        var operations = [String]()

        for intent in [ComposerSendIntent.sendAndDone, .send] {
            try await editor.queue(snapshot, intent: intent) { request in
                operations.append(request.op)
                let expected = MailRequest(op: intent.operation, draft: snapshot, sender: editor.sender,
                                           expectedRevision: snapshot.revision)
                let encoder = JSONEncoder()
                encoder.outputFormatting = .sortedKeys
                XCTAssertEqual(try encoder.encode(request), try encoder.encode(expected))
                return try await editor.engine.call(request, lane: .write)
            }
            guard case .queued = editor.status.outbox else { return XCTFail("Expected the ordinary undo window") }
            XCTAssertTrue(editor.status.outbox.canCancel(at: .now))
            do {
                try await editor.queue(snapshot, intent: .sendAndDone) { _ in
                    XCTFail("Must not queue a duplicate")
                    throw MailFailure(code: "storage")
                }
                XCTFail("An outbox draft must be locked")
            } catch let error as MailFailure {
                XCTAssertEqual(error.code, "conflict")
            }
            try await editor.cancel()
            XCTAssertEqual(editor.status.outbox, .editing)
            XCTAssertTrue(editor.draft.matchesWrite(snapshot))
            let rows: [MailQueue] = try await editor.engine.call(.init(op: "outbox"))
            XCTAssertFalse(rows.contains { $0.draftId == snapshot.id })
        }
        XCTAssertEqual(operations, ["queueAndDone", "queue"])
    }

    func testSendAndDoneMissingDraftApprovalKeepsIntentAndIsConsumed() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        let first = try await refuse(editor, intent: .sendAndDone, code: "draftMissing", acknowledging: false,
                                     expecting: "draftMissing", delay: .twenty)
        XCTAssertEqual(first?.undoSeconds, 20)
        XCTAssertEqual(first?.op, "queueAndDone")
        XCTAssertNil(first?.acknowledgeMissing)
        let approved = try await refuse(editor, intent: .sendAndDone, code: "storage", acknowledging: true, expecting: "storage")
        XCTAssertEqual(approved?.op, "queueAndDone")
        XCTAssertEqual(approved?.undoSeconds, 20)
        XCTAssertEqual(approved?.acknowledgeMissing, true)
        XCTAssertTrue(try XCTUnwrap(approved?.draft).matchesWrite(editor.draft))
        let reused = try await refuse(editor, intent: .sendAndDone, code: "storage", acknowledging: true, expecting: "conflict")
        XCTAssertNil(reused)
    }

    func testMissingDraftApprovalCannotChangeBetweenSendAndSendAndDone() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        for intent in [ComposerSendIntent.sendAndDone, .send] {
            _ = try await refuse(editor, intent: intent, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
            let other: ComposerSendIntent = intent == .send ? .sendAndDone : .send
            let changed = try await refuse(editor, intent: other, code: "storage", acknowledging: true, expecting: "conflict")
            XCTAssertNil(changed)
        }
        // Choosing ordinary Send after canceling a Send & Done prompt needs no old approval.
        let ordinary = try await refuse(editor, code: "storage", acknowledging: false, expecting: "storage")
        XCTAssertEqual(ordinary?.op, "queue")
        XCTAssertNil(ordinary?.acknowledgeMissing)
    }

    func testSendAndDoneRejectsNewAndForwardedDraftsAndKeepsReplySchedule() async throws {
        let (base, _) = try await reply()
        for (forward, scheduled) in [(false, false), (false, true), (true, false), (true, true)] {
            var draft = base.draft
            draft.body = "Ready"
            draft.threadId = nil
            draft.sendAt = scheduled ? Date.now.addingTimeInterval(3600).unixSeconds : nil
            let editor = EditorSession(engine: base.engine, draft: draft, account: base.account,
                                       sender: base.sender, existing: false, isForward: forward)
            let request = try await refuse(editor, intent: .sendAndDone, code: "storage", acknowledging: false, expecting: "conflict")
            XCTAssertNil(request)
        }
        base.draft.body = "Ready"
        base.draft.sendAt = Date.now.addingTimeInterval(3600).unixSeconds
        base.draft.revision += 1
        let scheduled = try await refuse(base, code: "storage", acknowledging: false, expecting: "storage")
        XCTAssertEqual(scheduled?.op, "queue")
        XCTAssertEqual(scheduled?.draft?.sendAt, base.draft.sendAt)
        XCTAssertNil(scheduled?.undoSeconds)
        let done = try await refuse(base, intent: .sendAndDone, code: "storage", acknowledging: false, expecting: "storage")
        XCTAssertEqual(done?.op, "queueAndDone")
        XCTAssertEqual(done?.draft?.sendAt, base.draft.sendAt)
        XCTAssertNil(done?.undoSeconds)
    }

    func testMissingDraftIsSentOnlyAfterApprovalOfTheExactRevision() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1

        // Nothing was refused yet, so there is nothing to approve.
        let early = try await refuse(editor, code: "storage", acknowledging: true, expecting: "conflict")
        XCTAssertNil(early)

        let first = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        XCTAssertNil(try XCTUnwrap(first).acknowledgeMissing)

        // An edit needs its own refusal, even if the text is put back.
        let reviewed = editor.draft
        editor.draft.revision += 1
        let edited = try await refuse(editor, code: "storage", acknowledging: true, expecting: "conflict")
        XCTAssertNil(edited)
        XCTAssertEqual(editor.draft.body, reviewed.body)

        _ = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        let approved = editor.draft
        // A renewed server copy can clear the visible issue while queue still requires approval.
        let overview: MailboxOverview = try await editor.engine.call(
            .init(op: "mailboxOverview", accountId: editor.account.id, limit: 100, includePreview: false))
        let issues = try XCTUnwrap(overview.delivery[editor.account.id])
        XCTAssertFalse(issues.drafts.contains { $0.draftId == approved.id && $0.state == "missing" })
        XCTAssertTrue(overview.drafts.rows.contains { $0.id == approved.id && $0.revision == approved.revision })
        XCTAssertFalse(overview.outbox.contains { $0.draftId == approved.id })

        var requests = [MailRequest]()
        try await editor.queue(approved, acknowledgeMissing: true) { request in
            requests.append(request)
            // The sample account has no copy elsewhere. Queue it without the approval.
            return try await editor.engine.call(
                .init(op: "queue", draft: request.draft, sender: request.sender,
                      expectedRevision: request.expectedRevision), lane: .write)
        }
        XCTAssertEqual(requests.map(\.acknowledgeMissing), [true])
        XCTAssertEqual(requests.first?.draft, approved)
        XCTAssertEqual(requests.first?.expectedRevision, approved.revision)
        XCTAssertTrue(editor.inOutbox)
    }

    func testMissingDraftApprovalRejectsChangedBodyAtTheSameRevision() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Caf\u{e9}"
        editor.draft.revision += 1
        _ = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        let reviewed = editor.draft

        // Swift String equality alone would accept the different UTF-8 sequence.
        editor.draft.body = "Cafe\u{301}"
        XCTAssertEqual(editor.draft, reviewed)
        XCTAssertFalse(editor.draft.body.utf8.elementsEqual(reviewed.body.utf8))
        let changed = try await refuse(editor, code: "storage", acknowledging: true, expecting: "conflict")
        XCTAssertNil(changed)
        let stored: ComposeDraft = try await editor.engine.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: editor.id))
        XCTAssertTrue(stored.matchesWrite(reviewed))

        editor.draft.revision += 1
        let retry = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        XCTAssertNil(try XCTUnwrap(retry).acknowledgeMissing)
        let approved = try await refuse(editor, code: "storage", acknowledging: true, expecting: "storage")
        XCTAssertEqual(approved?.acknowledgeMissing, true)
        XCTAssertTrue(try XCTUnwrap(approved?.draft).matchesWrite(editor.draft))
    }

    func testApprovalOfAMissingDraftCoversOneAttempt() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        _ = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        let approved = try await refuse(editor, code: "storage", acknowledging: true, expecting: "storage")
        XCTAssertEqual(approved?.acknowledgeMissing, true)
        let reused = try await refuse(editor, code: "storage", acknowledging: true, expecting: "conflict")
        XCTAssertNil(reused)
        let again = try await refuse(editor, code: "draftMissing", acknowledging: false, expecting: "draftMissing")
        XCTAssertNil(try XCTUnwrap(again).acknowledgeMissing)
    }

    func testLostQueueReplyLocksTheEditorWithoutAdoptingAnOutboxTicket() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        let original = editor.draft
        do {
            try await editor.queue(original) { request in
                let _: MailQueue = try await editor.engine.call(request, lane: .write)
                editor.draft.body = "Late binding event"
                editor.autosave(editor.draft)
                throw CancellationError()
            }
            XCTFail("The queue reply was lost")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "uncertain")
        }
        XCTAssertEqual(editor.status.outbox, .unconfirmed)
        XCTAssertTrue(editor.deliveryNotice?.contains("Outbox and Sent") == true)
        XCTAssertFalse(editor.needsRecovery)
        let rows: [MailQueue] = try await editor.engine.call(.init(op: "outbox"))
        XCTAssertEqual(rows.map(\.draftId), [original.id])
        await editor.reconcile(rows)
        XCTAssertFalse(editor.submitted)
        do {
            try await editor.cancel()
            XCTFail("No ticket was acknowledged")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        editor.draft.body = "Later edit"
        XCTAssertEqual(editor.draft, original)
        do {
            try await editor.queue(original) { _ in
                XCTFail("Must not submit twice")
                throw CancellationError()
            }
            XCTFail("The draft must remain locked")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        let remaining: [MailQueue] = try await editor.engine.call(.init(op: "outbox"))
        XCTAssertEqual(remaining, rows)
    }

    func testFailedQueueAllowsEditingOnlyForTheExactStoredDraft() async throws {
        let (editor, _) = try await reply()
        editor.draft.body = "Ready"
        editor.draft.revision += 1
        do {
            try await editor.queue(editor.draft) { _ in throw MailFailure(code: "storage") }
            XCTFail("The send failed")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "storage")
        }
        XCTAssertFalse(editor.inOutbox)
        XCTAssertNil(editor.deliveryNotice)
        do {
            try await editor.queue(editor.draft) { _ in
                var other = editor.draft
                other.revision += 1
                let _: ComposeDraft = try await editor.engine.call(
                    .init(op: "save", draft: other, expectedRevision: editor.draft.revision), lane: .write)
                throw MailFailure(code: "storage")
            }
            XCTFail("A later revision cannot confirm what happened")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "uncertain")
        }
        XCTAssertEqual(editor.status.outbox, .unconfirmed)
    }

    /// Lose the first committed save and the first attempt to read it back.
    @MainActor
    private final class LostSave {
        var calls = [MailRequest]()
        var substitute: ComposeDraft?
        var onRetry: (@MainActor () -> Void)?

        func session(from base: EditorSession, existing: Bool = false) -> EditorSession {
            let engine = base.engine
            return EditorSession(engine: engine, draft: base.draft, account: base.account,
                                 sender: base.sender, existing: existing) { request in
                self.calls.append(request)
                if self.calls.count == 2 {
                    XCTAssertEqual(request.op, "openDraft")
                    throw MailFailure(code: "storage")
                }
                if self.calls.count == 3 { self.onRetry?() }
                if request.op == "openDraft", let substitute = self.substitute { return substitute }
                let result: ComposeDraft = try await engine.call(request, lane: .write)
                if self.calls.count == 1 { throw CancellationError() }
                return result
            }
        }
    }

    private func unconfirmedReply(_ loss: LostSave) async throws -> EditorSession {
        let (base, _) = try await reply()
        let editor = loss.session(from: base)
        editor.draft.body = "Reviewed café"
        editor.draft.revision += 1
        do {
            try await editor.flush()
            XCTFail("The save and lookup replies were lost")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        XCTAssertFalse(editor.needsRecovery)
        guard case .failed = editor.status.save else {
            XCTFail("Unconfirmed save shown as saved")
            return editor
        }
        return editor
    }

    func testRetryFromSaveNoticeConfirmsTheSameRevisionWithoutWritingTwice() async throws {
        let loss = LostSave()
        let editor = try await unconfirmedReply(loss)
        let current = editor.draft
        XCTAssertTrue(editor.status.save.canRetry)
        editor.autosave(current)
        try await editor.flush()
        XCTAssertEqual(editor.status.save, .saved)
        XCTAssertFalse(editor.status.save.canRetry)
        XCTAssertEqual(editor.draft, current)
        XCTAssertEqual(loss.calls.map(\.op), ["save", "openDraft", "openDraft"])
    }

    func testLaterEditUsesTheConfirmedSaveAsItsBase() async throws {
        let loss = LostSave()
        let editor = try await unconfirmedReply(loss)
        let first = editor.draft
        editor.draft.body = "Next edit"
        editor.draft.revision += 1
        try await editor.flush()
        XCTAssertEqual(loss.calls.map(\.op), ["save", "openDraft", "openDraft", "save"])
        XCTAssertEqual(loss.calls.last?.expectedRevision, first.revision)
        XCTAssertEqual(loss.calls.last?.draft, editor.draft)
        XCTAssertEqual(editor.status.save, .saved)
    }

    private func discard(_ editor: EditorSession) async throws -> Workspace {
        let workspace = Workspace()
        workspace.engine = editor.engine
        workspace.accounts = [editor.account]
        workspace.editor = editor
        editor.finish(discard: true, in: workspace)
        for _ in 0..<200 where editor.busy { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertFalse(editor.busy)
        return workspace
    }

    private func editableReply() async throws -> (Workspace, EditorSession) {
        let (editor, _) = try await reply()
        let mail = Workspace()
        mail.engine = editor.engine
        mail.accounts = try await editor.engine.call(.init(op: "accounts"))
        mail.editor = editor
        editor.draft.body = "First saved version"
        editor.draft.revision += 1
        try await editor.flush()
        return (mail, editor)
    }

    private func waitForEditor(_ mail: Workspace) async throws -> EditorSession {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while mail.editor == nil {
            guard ContinuousClock.now < deadline else {
                XCTFail(mail.notice?.message ?? "The canceled send did not reopen")
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(5))
        }
        return try XCTUnwrap(mail.editor)
    }

    func testSendClosesImmediatelyAndUndoReopensTheExactSavedReply() async throws {
        for intent in [ComposerSendIntent.send, .sendAndDone] {
            let (mail, editor) = try await editableReply()
            editor.draft.attachments = [ComposeAttachment(name: "details.txt", mime: "text/plain", data: "aGk=")]
            editor.draft.revision += 1
            let snapshot = editor.draft
            try await editor.queue(snapshot, intent: intent)
            mail.didQueue(editor, intent: intent)
            XCTAssertNil(mail.editor)
            XCTAssertTrue(mail.canUndo)
            let receipt = try XCTUnwrap(mail.notice?.receipt)
            XCTAssertFalse(mail.notice?.message.contains(snapshot.subject) ?? false)
            mail.undoLast(receipt)
            mail.undoLast(receipt) { _ in XCTFail("Duplicate cancellation"); throw MailFailure(code: "conflict") }
            XCTAssertFalse(mail.canUndo)
            let reopened = try await waitForEditor(mail)
            XCTAssertTrue(reopened.draft.matchesWrite(snapshot))
            XCTAssertEqual(reopened.sender, editor.sender)
            XCTAssertEqual(reopened.replyThread, editor.replyThread)
            XCTAssertFalse(reopened.inOutbox)
            XCTAssertNil(mail.notice)
            let queued: [MailQueue] = try await editor.engine.call(.init(op: "outbox"))
            XCTAssertTrue(queued.isEmpty)
        }
    }

    func testUndoDelayGovernsTheQueueAndProgressForEachReceipt() async throws {
        for (delay, intent) in [(UndoSendDelay.five, ComposerSendIntent.send), (.thirty, .sendAndDone)] {
            let (mail, editor) = try await editableReply()
            let start = Date.now.unixSeconds
            try await editor.queue(editor.draft, intent: intent, undoDelay: delay)
            let item = try XCTUnwrap(editor.queuedItem)
            let seconds = Int64(delay.rawValue)
            XCTAssertGreaterThanOrEqual(item.due, start + seconds)
            XCTAssertLessThanOrEqual(item.due, Date.now.unixSeconds + seconds)
            let clock = ContinuousClock.now
            mail.didQueue(editor, intent: intent, now: item.date.addingTimeInterval(-Double(seconds) + 1))
            let receipt = try XCTUnwrap(mail.notice)
            XCTAssertEqual(receipt.sendDuration, .seconds(seconds))
            let deadline = try XCTUnwrap(receipt.sendDeadline)
            XCTAssertGreaterThanOrEqual(clock.duration(to: deadline), .seconds(seconds - 1))
            XCTAssertLessThanOrEqual(ContinuousClock.now.duration(to: deadline), .seconds(seconds - 1))
            mail.undoLast(receipt.receipt)
            let reopened = try await waitForEditor(mail)
            XCTAssertEqual(reopened.draft.id, item.draftId)
        }
    }

    func testSendUndoExpiresAndCannotTargetAnotherAccount() async throws {
        for expired in [true, false] {
            let (mail, editor) = try await editableReply()
            try await editor.queue(editor.draft)
            let item = try XCTUnwrap(editor.queuedItem)
            mail.didQueue(editor, now: expired ? item.date : .now)
            let receipt = mail.notice?.receipt
            XCTAssertEqual(receipt == nil, expired)
            if !expired { mail.accountId = "personal" }
            XCTAssertFalse(mail.canUndo)
            mail.undoLast(receipt) { _ in XCTFail("Expired or out-of-scope ticket"); throw MailFailure(code: "wrongAccount") }
            let _: ComposeDraft = try await editor.engine.call(item.cancellation, lane: .write)
            XCTAssertNil(mail.editor)
        }
    }

    func testLateCancellationDoesNotStealTheNextComposer() async throws {
        let (mail, editor) = try await editableReply()
        try await editor.queue(editor.draft)
        mail.didQueue(editor)
        let ticket = try XCTUnwrap(editor.queuedItem)
        let next = try await reply().0
        let completed = expectation(description: "Cancel returned to Drafts")
        mail.undoLast(mail.notice?.receipt) { request in
            XCTAssertEqual(request.ticket, ticket.ticket)
            XCTAssertEqual(request.accountId, editor.account.id)
            XCTAssertEqual(request.expectedRevision, editor.draft.revision)
            let restored: ComposeDraft = try await editor.engine.call(request, lane: .write)
            mail.editor = next
            completed.fulfill()
            return restored
        }
        await fulfillment(of: [completed], timeout: 5)
        try await mail.loadSideLists()
        XCTAssertTrue(mail.editor === next)
        XCTAssertNil(mail.notice)
        let restored: ComposeDraft = try await editor.engine.call(.init(op: "openDraft", accountId: editor.account.id,
                                                                         draftId: editor.draft.id), lane: .write)
        XCTAssertTrue(restored.matchesWrite(editor.draft))
    }

    func testUndoCannotOfferARetryAfterAmbiguousCancellation() async throws {
        let (mail, editor) = try await editableReply()
        try await editor.queue(editor.draft)
        mail.didQueue(editor)
        let ticket = try XCTUnwrap(editor.queuedItem)
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        mail.undoLast(receipt) { _ in throw MailFailure(code: "uncertain") }
        let until = ContinuousClock.now.advanced(by: .seconds(3))
        while mail.notice == nil && ContinuousClock.now < until {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(mail.notice?.message.contains("Outbox") == true)
        XCTAssertNil(mail.notice?.receipt)
        XCTAssertNil(mail.editor)
        XCTAssertFalse(mail.canUndo)
        let _: ComposeDraft = try await editor.engine.call(ticket.cancellation, lane: .write)
    }

    private func settle(_ editor: EditorSession) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while editor.busy || editor.status.save == .saving {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testDisappearingUpdateAfterLostReceiptOffersACopy() async throws {
        let (mail, base) = try await editableReply()
        let loss = LostSave()
        let editor = loss.session(from: base, existing: true)
        mail.editor = editor
        editor.draft.body = "Keep these edits"
        editor.draft.revision += 1
        editor.autosave(editor.draft)
        try await settle(editor)
        XCTAssertEqual(loss.calls.map(\.op), ["save", "openDraft"])
        XCTAssertFalse(editor.needsRecovery)
        try await editor.engine.perform(.init(op: "discard", accountId: editor.account.id,
                                              draftId: editor.id, expectedRevision: editor.draft.revision))
        editor.finish(discard: false, in: mail)
        try await settle(editor)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertTrue(editor.needsRecovery)
        XCTAssertEqual(editor.draft.body, "Keep these edits")
        XCTAssertEqual(loss.calls.map(\.op), ["save", "openDraft", "openDraft"])
    }

    func testLostDiscardThenCloseNeverTrustsAPreviousSave() async throws {
        let (mail, editor) = try await editableReply()
        var deletes = 0
        editor.finish(discard: true, in: mail) { request in
            deletes += 1
            try await editor.engine.perform(request)
            throw CancellationError()
        }
        try await settle(editor)
        XCTAssertEqual(deletes, 2)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertFalse(mail.canUndo)
        editor.failure = nil
        editor.finish(discard: false, in: mail)
        try await settle(editor)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertTrue(editor.needsRecovery)
        XCTAssertNotNil(editor.failure)
        let drafts: [ComposeDraft] = try await editor.engine.call(.init(op: "drafts", accountId: editor.account.id))
        XCTAssertFalse(drafts.contains { $0.id == editor.id })
    }

    func testTypingAfterFailedDiscardResumesAutosaveOnlyAgainstExactRevision() async throws {
        for changed in [false, true] {
            let (mail, editor) = try await editableReply()
            let first = editor.draft
            editor.finish(discard: true, in: mail) { _ in throw MailFailure(code: "storage") }
            try await settle(editor)
            XCTAssertTrue(mail.editor === editor)
            editor.failure = nil
            var other = first
            if changed {
                other.body = "Another window"
                other.revision += 1
                let stored: ComposeDraft = try await editor.engine.call(
                    .init(op: "save", draft: other, expectedRevision: first.revision), lane: .write)
                XCTAssertEqual(stored, other)
            }
            editor.draft.body = "After discard failed"
            editor.draft.revision += 1
            editor.autosave(editor.draft)
            try await settle(editor)
            let readback: ComposeDraft = try await editor.engine.call(
                .init(op: "openDraft", accountId: editor.account.id, draftId: editor.id))
            XCTAssertEqual(readback, changed ? other : editor.draft)
            XCTAssertEqual(editor.status.save == .saved, !changed)
            if changed {
                editor.finish(discard: false, in: mail)
                try await settle(editor)
                XCTAssertTrue(editor.needsRecovery)
                XCTAssertTrue(mail.editor === editor)
            }
        }
    }

    func testRetryDiscardUndoUsesMostRecentDeliveryChoice() async throws {
        let (mail, editor) = try await editableReply()
        let engine = editor.engine
        let origin = "https://images.example.org"
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil, origin: origin,
                                             pixel: false, receipt: false, confirmed: true)
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id, origin: origin,
                                             pixel: true, receipt: false, confirmed: false)
        editor.finish(discard: true, in: mail) { _ in throw MailFailure(code: "storage") }
        try await settle(editor)
        XCTAssertNotNil(editor.failure)
        editor.failure = nil
        let choice = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id, origin: origin,
                                                      pixel: false, receipt: true, confirmed: false)
        editor.deliverySaved(choice)
        editor.finish(discard: true, in: mail)
        try await settle(editor)
        XCTAssertNil(mail.editor)
        XCTAssertTrue(mail.canUndo)
        mail.undoLast()
        await mail.waitForEdits()
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: editor.account.id))
        let copy = try XCTUnwrap(drafts.first { $0.body == editor.draft.body })
        XCTAssertNotEqual(copy.id, editor.id)
        let actual = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertEqual(actual, choice)
        XCTAssertFalse(actual.pixel)
    }

    func testDiscardRechecksLostSaveBeforeDeleting() async throws {
        let loss = LostSave()
        let editor = try await unconfirmedReply(loss)
        editor.draft.body = "Unsaved change"
        editor.draft.revision += 1
        let workspace = try await discard(editor)
        XCTAssertNil(editor.failure)
        XCTAssertNil(workspace.editor)
        XCTAssertEqual(loss.calls.map(\.op), ["save", "openDraft", "openDraft"])
        let drafts: [ComposeDraft] = try await editor.engine.call(.init(op: "drafts", accountId: editor.account.id))
        XCTAssertFalse(drafts.contains { $0.id == editor.id })
    }

    func testMismatchedReadbackNeverAdvancesTheWriteGuard() async throws {
        let loss = LostSave()
        let editor = try await unconfirmedReply(loss)
        let first = editor.draft
        var wrongRevision = first
        wrongRevision.revision += 1
        var wrongBody = first
        wrongBody.body = "Reviewed cafe\u{301}"
        var wrongRecipient = first
        wrongRecipient.cc = "someone@example.test"
        func replacing(id: String, account: String) -> ComposeDraft {
            ComposeDraft(id: id, accountId: account, threadId: first.threadId, to: first.to, cc: first.cc,
                         bcc: first.bcc, subject: first.subject, body: first.body, attachments: first.attachments,
                         sendAt: first.sendAt, remindAt: first.remindAt, revision: first.revision)
        }
        editor.draft.body = "Keep typing"
        editor.draft.revision += 1
        for other in [wrongRevision, wrongBody, wrongRecipient, replacing(id: "other", account: first.accountId),
                      replacing(id: first.id, account: "other")] {
            loss.substitute = other
            try await expectConflict(editor)
        }
        XCTAssertEqual(loss.calls.filter { $0.op == "save" }.count, 1)
        XCTAssertEqual(loss.calls.filter { $0.op == "openDraft" }.count, 6)
        XCTAssertEqual(editor.draft.body, "Keep typing")
        let workspace = try await discard(editor)
        XCTAssertTrue(workspace.editor === editor)
        XCTAssertNotNil(editor.failure)
        let stored: ComposeDraft = try await editor.engine.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: editor.id))
        XCTAssertEqual(stored, first)
    }

    func testSendDoesNotFollowAnEditDuringSaveReconciliation() async throws {
        let loss = LostSave()
        let editor = try await unconfirmedReply(loss)
        loss.onRetry = { [weak editor] in
            guard let editor else { return }
            editor.draft.body = "Last line"
            editor.draft.revision += 1
            editor.autosave(editor.draft)
        }
        do {
            try await editor.queue(editor.draft) { _ in
                XCTFail("The latest edit was never submitted for review")
                throw CancellationError()
            }
            XCTFail("Send must remain pinned to the reviewed draft")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        XCTAssertEqual(editor.draft.body, "Last line")
        XCTAssertFalse(editor.inOutbox)
        XCTAssertEqual(loss.calls.last?.draft, editor.draft)
    }

    func testLostCopyReplyReplaysOriginalRequestThenSavesLatestEdits() async throws {
        let (editor, _) = try await rejectedReply()
        editor.draft.sendAt = 2_100_000_000
        editor.draft.remindAt = 2_100_001_000
        let original = editor.draft
        var first: MailRequest?
        var committed: ComposeDraft?
        do {
            _ = try await editor.saveRecoveryCopy { request in
                first = request
                let copy: ComposeDraft = try await editor.engine.call(request, lane: .write)
                committed = copy
                throw CancellationError()
            }
            XCTFail("The copy reply was lost")
        } catch is CancellationError {}
        let key = try XCTUnwrap(first?.recoveryId)
        XCTAssertEqual(first?.op, "recoverDraft")
        XCTAssertEqual(key.count, 32)
        XCTAssertTrue(key.allSatisfy { "0123456789abcdef".contains($0) })
        XCTAssertEqual(first?.sender, editor.sender)
        XCTAssertEqual(first?.draft, original)
        let saved = try XCTUnwrap(committed)

        editor.draft.body = "Typed before retry"
        editor.draft.revision += 1
        try await expectConflict(editor) // Closing must not resume writing to the original.
        var writes = [MailRequest]()
        let copy = try await editor.saveRecoveryCopy { request in
            writes.append(request)
            let result: ComposeDraft = try await editor.engine.call(request, lane: .write)
            if request.op == "recoverDraft" {
                XCTAssertEqual(result, saved)
                editor.draft.body = "Typed during retry"
                editor.draft.revision += 1
            }
            return result
        }
        XCTAssertEqual(writes.map(\.op), ["recoverDraft", "save"])
        XCTAssertEqual(writes.first?.recoveryId, key)
        XCTAssertEqual(writes.first?.sender, editor.sender)
        XCTAssertEqual(writes.first?.draft, original)
        XCTAssertNil(writes.last?.recoveryId)
        XCTAssertEqual(writes.last?.expectedRevision, 1)
        XCTAssertEqual(copy.id, saved.id)
        XCTAssertEqual(copy.revision, 2)
        XCTAssertEqual(copy.body, "Typed during retry")
        XCTAssertNil(copy.sendAt)
        XCTAssertNil(copy.remindAt)
        let stored: ComposeDraft = try await editor.engine.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: saved.id))
        XCTAssertEqual(stored, copy)
    }

    func testLostUpdateReplyRetriesGuardedSaveBeforeDrainingNewInput() async throws {
        let (editor, _) = try await rejectedReply()
        var lost: ComposeDraft?
        do {
            _ = try await editor.saveRecoveryCopy { request in
                let result: ComposeDraft = try await editor.engine.call(request, lane: .write)
                if request.op == "save" {
                    lost = result
                    throw CancellationError()
                }
                editor.draft.body = "Second version"
                editor.draft.revision += 1
                return result
            }
            XCTFail("The update reply was lost")
        } catch is CancellationError {}
        let saved = try XCTUnwrap(lost)
        editor.draft.body = "Third version"
        editor.draft.revision += 1
        var writes = [MailRequest]()
        let result = try await editor.saveRecoveryCopy { request in
            writes.append(request)
            return try await editor.engine.call(request, lane: .write)
        }
        XCTAssertEqual(writes.map(\.op), ["save", "save"])
        XCTAssertEqual(writes.first?.draft, saved)
        XCTAssertEqual(writes.compactMap(\.expectedRevision), [1, 2])
        XCTAssertEqual(result.id, saved.id)
        XCTAssertEqual(result.revision, 3)
        XCTAssertEqual(result.body, "Third version")
    }

    func testARejectedUpdateUsesTheCorrectionWithoutForkingTheCopy() async throws {
        let (editor, _) = try await rejectedReply()
        var saved: ComposeDraft?
        do {
            _ = try await editor.saveRecoveryCopy { request in
                if request.op == "save" { throw MailFailure(code: "invalid") }
                let copy: ComposeDraft = try await editor.engine.call(request, lane: .write)
                saved = copy
                editor.draft.body = "Rejected text"
                editor.draft.revision += 1
                return copy
            }
            XCTFail("The update should have been rejected")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "invalid")
        }
        let copy = try XCTUnwrap(saved)
        editor.draft.body = "Corrected text"
        editor.draft.revision += 1
        let updated = try await editor.saveRecoveryCopy { request in
            XCTAssertEqual(request.op, "save")
            XCTAssertEqual(request.draft?.id, copy.id)
            XCTAssertEqual(request.draft?.body, "Corrected text")
            XCTAssertEqual(request.expectedRevision, copy.revision)
            return try await editor.engine.call(request, lane: .write)
        }
        XCTAssertEqual(updated.id, copy.id)
        XCTAssertEqual(updated.revision, 2)
        XCTAssertEqual(updated.body, "Corrected text")
    }

    func testChangedCopyRequiresExplicitNewRecovery() async throws {
        let (editor, _) = try await rejectedReply()
        var firstKey: String?
        var other: ComposeDraft?
        do {
            _ = try await editor.saveRecoveryCopy { request in
                firstKey = request.recoveryId
                var copy: ComposeDraft = try await editor.engine.call(request, lane: .write)
                copy.body = "Other window"
                copy.revision += 1
                let saved: ComposeDraft = try await editor.engine.call(
                    .init(op: "save", draft: copy, expectedRevision: 1), lane: .write)
                other = saved
                throw CancellationError()
            }
            XCTFail("The copy reply was lost")
        } catch is CancellationError {}
        let changed = try XCTUnwrap(other)
        editor.draft.body = "Keep this edit"
        editor.draft.revision += 1
        do {
            _ = try await editor.saveRecoveryCopy { request in
                XCTAssertEqual(request.recoveryId, firstKey)
                return try await editor.engine.call(request, lane: .write)
            }
            XCTFail("Retry must not replace a changed copy")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "conflict")
        }
        XCTAssertTrue(editor.needsRecovery)
        XCTAssertEqual(editor.draft.body, "Keep this edit")
        let fresh = try await editor.saveRecoveryCopy { request in
            XCTAssertNotNil(request.recoveryId)
            XCTAssertNotEqual(request.recoveryId, firstKey)
            return try await editor.engine.call(request, lane: .write)
        }
        XCTAssertNotEqual(fresh.id, changed.id)
        XCTAssertEqual(fresh.body, editor.draft.body)
        let stored: ComposeDraft = try await editor.engine.call(
            .init(op: "openDraft", accountId: editor.account.id, draftId: changed.id))
        XCTAssertEqual(stored, changed)
    }
}
