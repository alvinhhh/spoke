import XCTest
@testable import Spoke

@MainActor
final class DiscardUndoTests: XCTestCase {
    private func sample() async throws -> (Workspace, MailEngine) {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: folder, key: Data(repeating: 67, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: folder)
        }
        let mail = Workspace()
        mail.engine = engine
        mail.accounts = try await engine.call(.init(op: "sample"), lane: .write)
        return (mail, engine)
    }

    private func compose(_ mail: Workspace, reply: Bool = false, sender: String? = nil) async throws -> EditorSession {
        let engine = try XCTUnwrap(mail.engine)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id,
            threadId: reply ? "quote" : nil, mode: reply ? .reply : .new, sender: sender), lane: .write)
        if !reply { draft.to = "recipient@example.test" }
        draft.body = "Initial draft"
        draft.revision += 1
        let editor = EditorSession(engine: engine, draft: draft, account: account,
                                   sender: sender ?? account.email, existing: false)
        mail.editor = editor
        try await editor.flush()
        return editor
    }

    private func finished(_ editor: EditorSession) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while editor.busy {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    func testLostDeleteAndRecoveryResponsesKeepOneCopyWithOriginalSenderAndLatestContent() async throws {
        let (mail, engine) = try await sample()
        let options: MailSenderOptions = try await engine.call(.init(op: "senderOptions", accountId: "work"))
        let alias = try XCTUnwrap(options.addresses.dropFirst().first)
        let editor = try await compose(mail, sender: alias)
        let revision = editor.draft.revision
        editor.draft.subject = "Unsaved subject"
        editor.draft.body = "Reviewed cafe\u{301}"
        editor.draft.cc = "copy@example.test"
        editor.draft.bcc = "private@example.test"
        editor.draft.attachments = [.init(name: "note.txt", mime: "text/plain", data: "SGVsbG8=")]
        editor.draft.sendAt = 2_100_000_000
        editor.draft.remindAt = 2_100_001_000
        editor.draft.revision += 1
        let snapshot = editor.draft
        var deletes = [MailRequest]()
        editor.finish(discard: true, in: mail) { request in
            deletes.append(request)
            try await engine.perform(request)
            if deletes.count == 1 { throw CancellationError() }
        }
        try await finished(editor)
        XCTAssertNil(mail.editor)
        XCTAssertNil(editor.failure)
        XCTAssertEqual(deletes.map(\.op), ["discard", "discard"])
        XCTAssertEqual(deletes.compactMap(\.draftId), [snapshot.id, snapshot.id])
        XCTAssertEqual(deletes.compactMap(\.expectedRevision), [revision, revision])
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        XCTAssertEqual(mail.undo, [receipt])

        var writes = [MailRequest]()
        var committed: ComposeDraft?
        mail.undoLast(receipt) { request in
            writes.append(request)
            committed = try await engine.call(request, lane: .write)
            throw CancellationError()
        }
        mail.undoLast(receipt)
        await mail.waitForEdits()
        XCTAssertEqual(mail.notice?.receipt, receipt)
        XCTAssertTrue(mail.canUndo)
        let copy = try XCTUnwrap(committed)
        let next = try await compose(mail)
        next.draft.body = "Keep this editor open"
        next.draft.revision += 1
        mail.undoLast(nil) { request in
            writes.append(request)
            return try await engine.call(request, lane: .write)
        }
        await mail.waitForEdits()
        XCTAssertTrue(mail.editor === next)
        XCTAssertEqual(next.draft.body, "Keep this editor open")
        XCTAssertFalse(mail.canUndo)
        XCTAssertEqual(writes.map(\.op), ["recoverDraft", "recoverDraft"])
        let id = try XCTUnwrap(writes.first?.recoveryId)
        XCTAssertEqual(id.count, 32)
        XCTAssertTrue(id.allSatisfy { "0123456789abcdef".contains($0) })
        for request in writes {
            XCTAssertEqual(request.recoveryId, id)
            XCTAssertEqual(request.undoDiscard, true)
            XCTAssertEqual(request.draft, snapshot)
            XCTAssertTrue(request.draft?.body.utf8.elementsEqual(snapshot.body.utf8) == true)
            XCTAssertEqual(request.sender, alias)
        }
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        XCTAssertEqual(drafts.filter { $0.subject == snapshot.subject }, [copy])
        XCTAssertFalse(drafts.contains { $0.id == snapshot.id })
        XCTAssertEqual(copy.attachments, snapshot.attachments)
        XCTAssertNil(copy.sendAt)
        XCTAssertNil(copy.remindAt)
        let from: String = try await engine.call(.init(op: "identity", accountId: "work", draft: copy))
        XCTAssertEqual(from, alias)
        let queue: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertTrue(queue.isEmpty)
        XCTAssertTrue(mail.notice?.message.contains("reminder") == true)
    }

    func testUnconfirmedDiscardStaysOpenAndRetriesTheOriginalGuard() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        let savedRevision = editor.draft.revision
        var attempts = [MailRequest]()
        editor.finish(discard: true, in: mail) { request in
            attempts.append(request)
            try await engine.perform(request)
            throw CancellationError()
        }
        try await finished(editor)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertNotNil(editor.failure)
        XCTAssertFalse(mail.canUndo)
        editor.failure = nil
        editor.draft.body = "Latest edit"
        editor.draft.revision += 1
        editor.autosave(editor.draft)
        editor.finish(discard: true, in: mail) { request in
            attempts.append(request)
            try await engine.perform(request)
        }
        try await finished(editor)
        XCTAssertEqual(attempts.compactMap(\.expectedRevision), [savedRevision, savedRevision, savedRevision])
        XCTAssertNil(mail.editor)
        mail.undoLast()
        await mail.waitForEdits()
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        XCTAssertEqual(drafts.filter { $0.body == "Latest edit" }.count, 1)
    }

    private func discard(_ mail: Workspace, _ editor: EditorSession) async throws -> String {
        editor.finish(discard: true, in: mail)
        try await finished(editor)
        XCTAssertNil(mail.editor)
        return try XCTUnwrap(mail.notice?.receipt)
    }

    func testQueuedUndoFinishesDeliveryChecksAfterSwitchingAccounts() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        let origin = "https://images.example.org"
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil,
            origin: origin, pixel: false, receipt: false, confirmed: true)
        let choice = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id,
            origin: origin, pixel: true, receipt: true, confirmed: false)
        let receipt = try await discard(mail, editor)
        var restored: ComposeDraft?
        mail.undoLast(receipt) { request in
            XCTAssertEqual(mail.accountId, "personal")
            let copy: ComposeDraft = try await engine.call(request, lane: .write)
            restored = copy
            return copy
        }
        // Stay on the main actor until the filter changes, before the queued task can run.
        mail.accountId = "personal"
        XCTAssertNil(mail.notice)
        XCTAssertFalse(mail.canUndo)
        let succeeded = await mail.waitForEdits()
        XCTAssertTrue(succeeded)
        let copy = try XCTUnwrap(restored)
        let actual = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertEqual(actual, choice)
        XCTAssertNil(mail.notice)
        mail.accountId = "work"
        XCTAssertTrue(mail.undo.isEmpty)
    }

    func testSwitchDuringRecoveryStillRejectsWrongSender() async throws {
        let (mail, engine) = try await sample()
        let options: MailSenderOptions = try await engine.call(.init(op: "senderOptions", accountId: "work"))
        let editor = try await compose(mail)
        _ = try await discard(mail, editor)
        let alias = try XCTUnwrap(options.addresses.first { $0 != editor.account.email })
        let saved = DiscardedDraft(account: editor.account, sender: alias, draft: editor.draft, delivery: nil)
        mail.recordDiscard(saved, engine: engine, generation: mail.discardGeneration)
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        var copyReturned = false
        mail.undoLast(receipt) { request in
            let copy: ComposeDraft = try await engine.call(.init(op: "recoverDraft", draft: request.draft,
                sender: editor.account.email, recoveryId: request.recoveryId), lane: .write)
            XCTAssertTrue(saved.accepts(copy))
            copyReturned = true
            mail.accountId = "personal"
            return copy
        }
        let succeeded = await mail.waitForEdits()
        XCTAssertTrue(copyReturned)
        XCTAssertFalse(succeeded)
        XCTAssertNil(mail.notice?.receipt)
        XCTAssertFalse(mail.notice?.message.contains("sender") == true)
        mail.accountId = "work"
        XCTAssertEqual(mail.undo, [receipt])
    }

    func testSwitchDuringRecoveryKeepsRetryWithoutOverwritingNewDeliveryChoices() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        let origin = "https://images.example.org"
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil,
            origin: origin, pixel: false, receipt: false, confirmed: true)
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id,
            origin: origin, pixel: true, receipt: true, confirmed: false)
        let receipt = try await discard(mail, editor)
        var committed: ComposeDraft?
        var ids = [String]()
        mail.undoLast(receipt) { request in
            ids.append(try XCTUnwrap(request.recoveryId))
            committed = try await engine.call(request, lane: .write)
            mail.accountId = "personal"
            throw CancellationError()
        }
        let succeeded = await mail.waitForEdits()
        XCTAssertFalse(succeeded)
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.notice?.receipt)
        XCTAssertEqual(mail.notice?.message, "Couldn’t confirm recovery. Switch back to retry Undo.")
        mail.undoLast(receipt)
        XCTAssertFalse(mail.hasPendingEdits)
        let copy = try XCTUnwrap(committed)
        let first = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertTrue(first.pixel && first.receipt)
        let changed = try await DeliveryTracking.save(engine, account: editor.account, draft: copy.id,
            origin: origin, pixel: false, receipt: false, confirmed: false)
        mail.accountId = "work"
        XCTAssertEqual(mail.undo, [receipt])
        mail.undoLast(receipt) { request in
            ids.append(try XCTUnwrap(request.recoveryId))
            return try await engine.call(request, lane: .write)
        }
        let retried = await mail.waitForEdits()
        XCTAssertTrue(retried)
        XCTAssertEqual(ids.map { "discard-" + $0 }, [receipt, receipt])
        let actual = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertEqual(actual, changed)
        XCTAssertTrue(mail.notice?.message.contains("image tracking") == true)
        XCTAssertFalse(mail.canUndo)
        mail.accountId = "personal"
        XCTAssertNil(mail.notice)
    }

    func testNewDiscardDuringRecoveryPreservesBothRequestsAndNewerNotice() async throws {
        let (mail, engine) = try await sample()
        let first = try await discard(mail, compose(mail))
        let next = try await compose(mail)
        var second: String?
        mail.undoLast(first) { request in
            second = try await self.discard(mail, next)
            return try await engine.call(request, lane: .write)
        }
        let succeeded = await mail.waitForEdits()
        XCTAssertTrue(succeeded)
        let latest = try XCTUnwrap(second)
        XCTAssertEqual(mail.undo, [latest])
        XCTAssertEqual(mail.notice?.receipt, latest)
        mail.undoLast(latest)
        await mail.waitForEdits()
        XCTAssertTrue(mail.undo.isEmpty)
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        XCTAssertEqual(drafts.filter { $0.body == next.draft.body }.count, 2)
    }

    func testRequestedDiscardsAreBoundedAndNeverEvictRunningUndo() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        let first = try await discard(mail, editor)
        func record() throws -> String {
            let saved = DiscardedDraft(account: editor.account, sender: editor.account.email,
                                       draft: editor.draft, delivery: nil)
            mail.recordDiscard(saved, engine: engine, generation: mail.discardGeneration)
            return try XCTUnwrap(mail.notice?.receipt)
        }
        var attempts = [String]()
        mail.undoLast(first) { _ in
            attempts.append(first)
            throw CancellationError()
        }
        let second = try record()
        mail.undoLast(second) { _ in
            attempts.append(second)
            throw CancellationError()
        }
        let third = try record()
        XCTAssertFalse(mail.canUndo)
        mail.undoLast(third) { _ in
            XCTFail("Both recovery slots are busy")
            throw CancellationError()
        }
        XCTAssertEqual(mail.notice?.receipt, third)
        let succeeded = await mail.waitForEdits()
        XCTAssertFalse(succeeded)
        XCTAssertEqual(attempts, [first, second])
        XCTAssertNotNil(mail.failure)
        XCTAssertEqual(mail.notice?.receipt, third)
        XCTAssertTrue(mail.canUndo)
        XCTAssertEqual(mail.undo, [first, second, third])
        mail.undoLast(third) { _ in throw CancellationError() }
        await mail.waitForEdits()
        XCTAssertEqual(mail.undo, [second, third])
        _ = try record()
        mail.accountId = "personal"
        mail.accountId = "work"
        XCTAssertEqual(mail.undo, [second, third])
        let accounts = mail.accounts
        mail.accounts.removeAll { $0.id == "work" }
        mail.accounts = accounts
        XCTAssertTrue(mail.undo.isEmpty)
    }

    func testAccountRemovalOrStoreReplacementInvalidatesRequestedUndoPermanently() async throws {
        let (mail, engine) = try await sample()
        let first = try await discard(mail, compose(mail))
        mail.undoLast(first) { _ in
            XCTFail("The old store’s queued request must not run")
            throw CancellationError()
        }
        mail.engine = nil
        mail.engine = engine
        await mail.waitForEdits()
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.notice)
        let second = try await discard(mail, compose(mail))
        mail.undoLast(second) { _ in
            let accounts = mail.accounts
            mail.accounts.removeAll { $0.id == "work" }
            mail.accounts = accounts
            throw CancellationError()
        }
        await mail.waitForEdits()
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.notice)
    }

    func testDiscardInDraftsAndUndoRestoreOnlyTheSelectedReply() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail, reply: true)
        editor.draft.cc = "copy@example.test"
        editor.draft.bcc = "private@example.test"
        editor.draft.attachments = [.init(name: "note.txt", mime: "text/plain", data: "SGVsbG8=")]
        editor.draft.revision += 1
        try await editor.flush()
        let expected = editor.draft
        mail.editor = nil
        mail.sheet = .drafts
        try await mail.loadSideLists()
        let row = try XCTUnwrap(mail.drafts.first { $0.key.accountId == "work" && $0.id == expected.id })
        try await mail.discardListedDraft(row)
        XCTAssertFalse(mail.drafts.contains { $0.key == row.key })
        let saved = try XCTUnwrap(mail.notice)
        XCTAssertTrue(mail.draftDiscardNotice)
        XCTAssertNotNil(saved.receipt)
        XCTAssertEqual(mail.draftUndoReceipt, saved.receipt)
        XCTAssertTrue(MailCommand.undo.available(in: mail))
        MailCommand.undo.run(in: mail)
        mail.undoNotice(saved)
        await mail.waitForEdits()
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.draftUndoReceipt)
        XCTAssertFalse(MailCommand.undo.available(in: mail))
        let work = mail.drafts.filter { $0.accountId == "work" && $0.id != expected.id }
        let copy = try XCTUnwrap(work.first)
        XCTAssertEqual(work.count, 1)
        let draft: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: copy.id))
        XCTAssertEqual(draft.threadId, expected.threadId)
        XCTAssertEqual(draft.to, expected.to)
        XCTAssertEqual(draft.cc, expected.cc)
        XCTAssertEqual(draft.bcc, expected.bcc)
        XCTAssertEqual(draft.body, expected.body)
        XCTAssertEqual(draft.attachments, expected.attachments)
    }

    func testDraftListRefusesANewerSaveOrAnAccountChange() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        mail.editor = nil
        mail.sheet = .drafts
        try await mail.loadSideLists()
        let row = try XCTUnwrap(mail.drafts.first { $0.id == editor.id })
        var changed = editor.draft
        changed.revision += 1
        changed.body = "A later change"
        try await engine.perform(.init(op: "save", draft: changed, expectedRevision: row.revision))
        do {
            try await mail.discardListedDraft(row)
            XCTFail("A newer revision must survive")
        } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
        let updated = try XCTUnwrap(mail.drafts.first { $0.id == editor.id })
        XCTAssertEqual(updated.revision, changed.revision)
        mail.accountId = "personal"
        try await mail.discardListedDraft(updated)
        XCTAssertTrue(mail.undo.isEmpty)
        let stored: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(stored.body, changed.body)
    }

    func testDraftsShortcutCannotUndoAnInvisibleEdit() async throws {
        let (mail, _) = try await sample()
        let editor = try await compose(mail)
        editor.finish(discard: true, in: mail)
        try await finished(editor)
        let discarded = try XCTUnwrap(mail.notice)
        mail.sheet = .drafts
        mail.dismissNotice(discarded)
        XCTAssertTrue(mail.canUndo)
        XCTAssertFalse(MailCommand.undo.available(in: mail))
        MailCommand.undo.run(in: mail)
        await mail.waitForEdits()
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertEqual(mail.undo, [try XCTUnwrap(discarded.receipt)])
        XCTAssertTrue(mail.drafts.isEmpty)
    }

    func testDifferentMailboxFilterRefusesDiscardBeforeDelete() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        mail.accountId = "personal"
        editor.finish(discard: true, in: mail) { _ in XCTFail("Must not delete a draft outside the filter") }
        try await finished(editor)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertNotNil(editor.failure)
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.notice)
        let stored: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(stored, editor.draft)
    }

    func testLateDiscardCannotRepublishUndoAfterChangingAccounts() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        editor.finish(discard: true, in: mail) { request in
            try await engine.perform(request)
            mail.accountId = "personal"
            mail.accountId = nil
        }
        try await finished(editor)
        XCTAssertNil(mail.editor)
        XCTAssertFalse(mail.canUndo)
        XCTAssertNil(mail.notice)
    }

    func testReplyUndoRestoresOriginalAndDeliveryChoicesAndResumes() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail, reply: true)
        let original = try await editor.original()
        let origin = "https://images.example.org"
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil,
            origin: origin, pixel: false, receipt: false, confirmed: true)
        let choice = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id,
            origin: origin, pixel: true, receipt: true, confirmed: false)
        editor.finish(discard: true, in: mail)
        try await finished(editor)
        mail.undoLast()
        await mail.waitForEdits()
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        let copy = try XCTUnwrap(drafts.first { $0.body == editor.draft.body && $0.id != editor.id })
        XCTAssertEqual(copy.threadId, "quote")
        let source: EditorSession.ReplySource = try await engine.call(.init(op: "replySource",
            accountId: "work", threadId: "quote", draftId: copy.id), lane: .read)
        XCTAssertEqual(source.message.id, original.message.id)
        XCTAssertEqual(mail.notice?.message, "Restored to Drafts.")
        let restored = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertEqual(restored, choice)
        XCTAssertFalse(mail.canUndo)
        let start: MailReplyStart = try await engine.call(.init(op: "beginReply", accountId: "work",
            threadId: "quote", mode: .reply), lane: .write)
        XCTAssertTrue(start.resumed)
        XCTAssertFalse(start.recipientsChanged)
        XCTAssertEqual(start.draft, copy)
    }

    func testReplyUndoWithoutDeliveryChoicesStillRestoresOriginal() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail, reply: true)
        let original = try await editor.original()
        let saved = DiscardedDraft(account: editor.account, sender: editor.sender, draft: editor.draft, delivery: nil)
        _ = try await discard(mail, editor)
        XCTAssertNil(saved.request.restoreDelivery)
        XCTAssertEqual(saved.request.undoDiscard, true)
        let copy: ComposeDraft = try await engine.call(saved.request, lane: .write)
        XCTAssertEqual(copy.threadId, "quote")
        let source: EditorSession.ReplySource = try await engine.call(.init(op: "replySource",
            accountId: "work", threadId: "quote", draftId: copy.id), lane: .read)
        XCTAssertEqual(source.message.id, original.message.id)
    }

    func testReplyUndoWarnsWhenRecoveryReturnsDetachedCopy() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail, reply: true)
        let receipt = try await discard(mail, editor)
        mail.undoLast(receipt) { request in
            XCTAssertEqual(request.undoDiscard, true)
            // Ordinary recovery supplies a real detached copy for the fallback path.
            let ordinary = MailRequest(op: "recoverDraft", draft: request.draft,
                sender: request.sender, recoveryId: request.recoveryId)
            XCTAssertNil(ordinary.undoDiscard)
            let copy: ComposeDraft = try await engine.call(ordinary, lane: .write)
            XCTAssertNil(copy.threadId)
            return copy
        }
        await mail.waitForEdits()
        XCTAssertTrue(mail.notice?.message.contains("new message") == true)
        XCTAssertFalse(mail.canUndo)
    }

    func testChangedImageServiceCannotInheritApproval() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        let origin = "https://images.example.org"
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil,
            origin: origin, pixel: true, receipt: true, confirmed: true)
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: editor.id,
            origin: origin, pixel: true, receipt: true, confirmed: false)
        editor.finish(discard: true, in: mail)
        try await finished(editor)
        _ = try await DeliveryTracking.save(engine, account: editor.account, draft: nil,
            origin: nil, pixel: false, receipt: false, confirmed: true)
        mail.undoLast()
        await mail.waitForEdits()
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        let copy = try XCTUnwrap(drafts.first { $0.body == editor.draft.body && $0.id != editor.id })
        let restored = try await DeliveryTracking.status(engine, account: editor.account, draft: copy.id)
        XCTAssertFalse(restored.pixel)
        XCTAssertTrue(restored.receipt)
        XCTAssertTrue(mail.notice?.message.contains("image tracking") == true)
    }

    func testConflictDoesNotRetryOrOfferUndoForAnotherWindowsDraft() async throws {
        let (mail, engine) = try await sample()
        let editor = try await compose(mail)
        var other = editor.draft
        other.body = "Other window"
        other.revision += 1
        let _: ComposeDraft = try await engine.call(.init(op: "save", draft: other,
            expectedRevision: editor.draft.revision), lane: .write)
        var attempts = 0
        editor.finish(discard: true, in: mail) { request in
            attempts += 1
            try await engine.perform(request)
        }
        try await finished(editor)
        XCTAssertEqual(attempts, 1)
        XCTAssertTrue(mail.editor === editor)
        XCTAssertTrue(editor.needsRecovery)
        XCTAssertFalse(mail.canUndo)
        let stored: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(stored, other)
    }

    func testOnlyLatestDiscardSurvivesAndAccountOrStoreChangesClearIt() async throws {
        let (mail, _) = try await sample()
        func discard() async throws -> String {
            let editor = try await compose(mail)
            editor.finish(discard: true, in: mail)
            try await finished(editor)
            return try XCTUnwrap(mail.notice?.receipt)
        }
        let first = try await discard()
        let second = try await discard()
        XCTAssertNotEqual(first, second)
        XCTAssertEqual(mail.undo, [second])
        mail.undoLast(first)
        XCTAssertFalse(mail.hasPendingEdits)
        mail.accountId = "personal"
        mail.accountId = nil
        XCTAssertFalse(mail.canUndo)
        XCTAssertNil(mail.notice)
        _ = try await discard()
        let accounts = mail.accounts
        mail.accounts.removeAll { $0.id == "work" }
        mail.accounts = accounts
        XCTAssertFalse(mail.canUndo)
        _ = try await discard()
        mail.engine = nil
        XCTAssertFalse(mail.canUndo)
        XCTAssertNil(mail.notice)
    }
}
