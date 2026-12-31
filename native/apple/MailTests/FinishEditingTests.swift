#if os(macOS)
import XCTest
import SwiftUI
import Observation
@testable import Spoke

@MainActor
final class FinishEditingTests: XCTestCase {
    private func withMail(_ test: @MainActor (Workspace, MailEngine) async throws -> Void) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 43, count: 32).base64EncodedString())
        mail.engine = engine
        do {
            try await mail.installSample()
            await wait { !mail.fetching }
            try await test(mail, engine)
        } catch {
            await engine.shutdown()
            throw error
        }
        await engine.shutdown()
    }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(15)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func reply(in mail: Workspace, _ engine: MailEngine) async throws -> EditorSession {
        let draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        return try await open(draft, in: mail)
    }

    private func open(_ draft: ComposeDraft, in mail: Workspace) async throws -> EditorSession {
        // A reply opens only beside its own conversation.
        if let thread = draft.threadId {
            let row = try XCTUnwrap(mail.rows.first { $0.id.accountId == draft.accountId && $0.id.threadId == thread })
            mail.open(row.id)
        }
        try await mail.present(draft, existing: false)
        return try XCTUnwrap(mail.editor)
    }

    private func write(_ text: String, in session: EditorSession) {
        session.draft.body = text
        session.draft.revision += 1
    }

    private func stored(_ session: EditorSession) async -> ComposeDraft? {
        try? await session.engine.call(.init(op: "openDraft", accountId: session.account.id, draftId: session.id), lane: .write)
    }

    /// Saves a different version, as another window would.
    private func saveElsewhere(_ session: EditorSession) async throws {
        var other = session.draft
        let known = other.revision
        other.body = "Another window"
        other.revision += 1
        let _: ComposeDraft = try await session.engine.call(
            .init(op: "save", draft: other, expectedRevision: known), lane: .write)
    }

    // MARK: Outbox

    func testEmptyOutboxCanOpenSentInTheSelectedAccountOrAllAccounts() async throws {
        try await withMail { mail, _ in
            for scope: String? in ["work", "personal", nil] {
                mail.navigate(.inbox, account: scope, search: "proof")
                await self.wait { !mail.fetching }
                mail.sheet = .outbox
                XCTAssertFalse(mail.canOpenSentFromOutbox)
                await mail.refreshOutbox()
                XCTAssertTrue(mail.canOpenSentFromOutbox)
                mail.openSentFromOutbox(account: scope)
                XCTAssertNil(mail.sheet)
                XCTAssertEqual(mail.folder, .sent)
                XCTAssertEqual(mail.accountId, scope)
                XCTAssertTrue(mail.query.isEmpty)
                await self.wait { !mail.fetching }
            }
        }
    }

    func testOpenSentIgnoresAnOldAccountOrANewQueueEntry() async throws {
        try await withMail { mail, _ in
            mail.accountId = "work"
            mail.sheet = .outbox
            await mail.refreshOutbox()
            XCTAssertTrue(mail.canOpenSentFromOutbox)
            mail.accountId = "personal"
            XCTAssertFalse(mail.canOpenSentFromOutbox)
            await mail.refreshOutbox()
            mail.openSentFromOutbox(account: "work")
            XCTAssertEqual(mail.sheet, .outbox)
            XCTAssertEqual(mail.accountId, "personal")
            mail.outbox = [MailQueue(draftId: "due", accountId: "personal", subject: "Trip",
                                     state: "queued", ticket: "due", due: 1234)]
            mail.openSentFromOutbox(account: "personal")
            XCTAssertEqual(mail.sheet, .outbox)
            XCTAssertFalse(mail.canOpenSentFromOutbox)
        }
    }

    func testEmptyOutboxRequiresAReadOnEveryVisitAndAfterFailure() async throws {
        try await withMail { mail, _ in
            mail.sheet = .outbox
            XCTAssertEqual(mail.outboxPlaceholder, .loading)
            await mail.refreshOutbox()
            XCTAssertEqual(mail.outboxPlaceholder, .loaded)

            mail.sheet = nil
            mail.sheet = .outbox
            XCTAssertEqual(mail.outboxPlaceholder, .loading)
            do {
                try await mail.loadSideLists(atLaunch: false, readOverview: { _, _ in
                    XCTAssertEqual(mail.outboxPlaceholder, .loading)
                    throw MailFailure(code: "storage")
                })
                XCTFail("Expected the overview read to fail")
            } catch let error as MailFailure { XCTAssertEqual(error.code, "storage") }
            XCTAssertEqual(mail.outboxPlaceholder, .failed)
            await mail.refreshOutbox()
            XCTAssertEqual(mail.outboxPlaceholder, .loaded)
        }
    }

    func testReplyOutboxKeepsCachedRowsAndChecksOnlyTheVisibleThread() async throws {
        try await withMail { mail, _ in
            let key = try XCTUnwrap(mail.selection)
            let reply = MailQueue(draftId: "reply", accountId: key.accountId, subject: "Proofs",
                                  state: "queued", ticket: "reply", due: 1234, threadId: key.threadId)
            let other = MailQueue(draftId: "other", accountId: key.accountId, subject: "Quote",
                                  state: "queued", ticket: "other", due: 1235, threadId: "unrelated")
            mail.outbox = [reply, other]
            mail.showReplyOutbox(key)
            XCTAssertEqual(mail.outboxThread, key)
            XCTAssertFalse(mail.showingSavedOutbox)
            XCTAssertNil(mail.outboxPlaceholder)
            mail.outbox = [other]
            XCTAssertEqual(mail.outboxPlaceholder, .loading)
            mail.outbox = [reply, other]
            try? await mail.loadSideLists(atLaunch: false, readOverview: { _, _ in
                throw MailFailure(code: "storage")
            })
            XCTAssertEqual(mail.outboxLoad, .failed)
            XCTAssertTrue(mail.showingSavedOutbox)
            XCTAssertNil(mail.outboxPlaceholder)
            XCTAssertEqual(mail.visibleOutbox, [reply])
            mail.outbox = [other]
            XCTAssertEqual(mail.outboxPlaceholder, .failed)
            XCTAssertFalse(mail.showingSavedOutbox)
            await mail.refreshOutbox()
            XCTAssertEqual(mail.outboxPlaceholder, .loaded)
            XCTAssertFalse(mail.showingSavedOutbox)
            XCTAssertFalse(mail.canOpenSentFromOutbox)
        }
    }

    func testCancelledOutboxReadCannotConfirmAnEmptySnapshot() async throws {
        try await withMail { mail, _ in
            mail.sheet = .outbox
            let read = Task { @MainActor in
                try await mail.loadSideLists(atLaunch: false, readOverview: { engine, request in
                    let snapshot: MailboxOverview = try await engine.call(request)
                    withUnsafeCurrentTask { $0?.cancel() }
                    return snapshot
                })
            }
            do {
                try await read.value
                XCTFail("Expected cancellation before applying the overview")
            } catch is CancellationError {}
            XCTAssertEqual(mail.outboxPlaceholder, .failed)
            XCTAssertFalse(mail.canOpenSentFromOutbox)
            await mail.refreshOutbox()
            XCTAssertEqual(mail.outboxPlaceholder, .loaded)
        }
    }

    func testOnlyTheWinningSideListReadCanSettleOutbox() async throws {
        try await withMail { mail, _ in
            mail.sheet = .outbox
            var pending = false
            var release = false
            let first = Task { @MainActor in
                try await mail.loadSideLists(atLaunch: false, readOverview: { engine, request in
                    let snapshot: MailboxOverview = try await engine.call(request)
                    pending = true
                    await self.wait { release }
                    return snapshot
                })
            }
            await wait { pending }
            do {
                try await mail.loadSideLists(atLaunch: false, readOverview: { _, _ in
                    release = true
                    try await first.value
                    XCTAssertEqual(mail.outboxPlaceholder, .loading)
                    throw MailFailure(code: "storage")
                })
                XCTFail("Expected the winning read to fail")
            } catch let error as MailFailure { XCTAssertEqual(error.code, "storage") }
            XCTAssertEqual(mail.outboxPlaceholder, .failed)

            // A late error must also leave a newer successful refresh intact.
            do {
                try await mail.loadSideLists(atLaunch: false, readOverview: { _, _ in
                    try await mail.loadSideLists()
                    XCTAssertEqual(mail.outboxPlaceholder, .loaded)
                    throw MailFailure(code: "storage")
                })
                XCTFail("Expected the superseded read to throw")
            } catch let error as MailFailure { XCTAssertEqual(error.code, "storage") }
            XCTAssertEqual(mail.outboxPlaceholder, .loaded)
        }
    }

    // MARK: Finishing

    func testSenderDirectoryRequiresOneMailboxAndOneCopyOfEachAddress() throws {
        let account = MailAccount(id: "desk", provider: .gmail, email: "editor@daily.example",
                                  name: "Editor", aliases: [], signature: "", sample: false)
        let team = "letters@daily.example"
        func check(_ list: [String], id: String = "desk", old: String? = nil, saved: Bool = true) throws {
            let options = MailSenderOptions(accountId: id, email: account.email, addresses: list, previousSender: old)
            _ = try options.checked(for: account, saved: saved)
        }
        try check([account.email, team])
        try check([account.email], old: team)
        XCTAssertThrowsError(try check([team, account.email]))
        XCTAssertThrowsError(try check([account.email, team, team.uppercased()]))
        XCTAssertThrowsError(try check([account.email, team], id: "other"))
        XCTAssertThrowsError(try check([account.email], old: team, saved: false))
        XCTAssertThrowsError(try check([account.email, team], old: team))
        XCTAssertThrowsError(try check([account.email, "List <letters@daily.example>"]))
    }

    func testExplicitAddressAndDraftIdentityMustAgree() async throws {
        try await withMail { mail, engine in
            let options: MailSenderOptions = try await engine.call(.init(op: "senderOptions", accountId: "work"))
            let alternate = try XCTUnwrap(options.addresses.dropFirst().first)
            let d: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new, sender: alternate), lane: .write)
            do {
                try await mail.present(d, existing: false, expectedSender: options.email)
                XCTFail("Unexpected primary address")
            } catch { XCTAssertEqual((error as? MailFailure)?.code, "wrongAccount") }
            XCTAssertNil(mail.editor)
            try await mail.present(d, existing: false, expectedSender: alternate.uppercased())
            let editor = try XCTUnwrap(mail.editor)
            XCTAssertEqual(editor.sender, alternate)
            editor.senderUnavailable = true
            XCTAssertTrue(editor.status.senderUnavailable)
            do {
                try await editor.queue(editor.draft)
                XCTFail("Unavailable sender queued")
            } catch { XCTAssertEqual((error as? MailFailure)?.code, "senderUnavailable") }
            XCTAssertFalse(editor.inOutbox)
        }
    }

    func testTheLatestTextIsSavedDuringAutosaveWithoutSending() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("First", in: session)
            session.autosave(session.draft)
            write("Second", in: session)
            let outcome = await mail.finishEditing()
            XCTAssertEqual(outcome, .finished)
            let saved = await stored(session)
            XCTAssertEqual(saved, session.draft)
            XCTAssertFalse(session.inOutbox)
            XCTAssertFalse(session.submitted)
            let queued: [MailQueue] = try await engine.call(.init(op: "outbox", accountId: "work"))
            XCTAssertFalse(queued.contains { $0.draftId == session.id })
        }
    }

    func testCloseAndQuitKeepTheReplyOpenUntilTheSelectedFileIsSaved() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            let input = session.input
            let editor = DraftEditor(identity: DraftIdentity(session.draft),
                                     draft: Binding(get: { session.draft }, set: { session.draft = $0 }),
                                     autosave: session.autosave)
            let (permission, release) = AsyncStream<Void>.makeStream()
            defer { release.finish() }
            input.imports.start([URL(fileURLWithPath: "/proof.txt")], into: editor, limit: 100) { _, _, _ in
                for await _ in permission { break }
                return ComposeAttachment(name: "proof.txt", mime: "text/plain", data: "aGk=")
            } onFailure: { XCTFail($0) }
            editor.apply { $0.body = "Please check the attached proof." }
            session.finish(discard: false, in: mail)
            XCTAssertEqual(session.failure, ComposerInput.Hold.files.rawValue)
            let blocked = await mail.finishEditing()
            XCTAssertEqual(blocked, .pendingInput(.files))
            do {
                try await session.queue(session.draft) { _ in
                    XCTFail("A draft with a pending attachment reached the send queue")
                    throw MailFailure(code: "invalid")
                }
                XCTFail("A draft with a pending attachment was queued")
            } catch let hold as ComposerInput.Hold {
                XCTAssertEqual(hold, .files)
            }
            XCTAssertTrue(mail.editor === session)
            XCTAssertFalse(session.busy)
            release.yield()
            await wait { !input.imports.isLoading }
            XCTAssertNil(input.hold(for: session.draft.body))
            session.finish(discard: false, in: mail)
            await wait { mail.editor == nil }
            let saved = await stored(session)
            XCTAssertEqual(saved?.accountId, "work")
            XCTAssertEqual(saved?.body, "Please check the attached proof.")
            XCTAssertEqual(saved?.attachments.first?.name, "proof.txt")
            XCTAssertEqual(saved?.attachments.first?.data, "aGk=")
            XCTAssertFalse(session.inOutbox)
        }
    }

    func testAnUntouchedDraftIsNotStored() async throws {
        try await withMail { mail, engine in
            let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new), lane: .write)
            let session = try await open(draft, in: mail)
            let outcome = await mail.finishEditing()
            XCTAssertEqual(outcome, .finished)
            let saved = await stored(session)
            XCTAssertNil(saved)
        }
    }

    func testAcceptedEditsFinishFirst() async throws {
        try await withMail { mail, _ in
            let keys = Array(mail.rows.map(\.id).prefix(2))
            for key in keys { mail.perform(.archive, label: "Archived", on: [key]) }
            XCTAssertTrue(mail.undo.isEmpty)
            let outcome = await mail.finishEditing()
            XCTAssertEqual(outcome, .finished)
            XCTAssertEqual(mail.undo.count, keys.count)
        }
    }

    func testARefusedEditStillSavesTheDraft() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("Keep this", in: session)
            mail.perform(MailAction(kind: "invalid"), label: "Invalid")
            let refused = await mail.finishEditing()
            XCTAssertEqual(refused, .editFailed)
            XCTAssertNotNil(mail.failure)
            let saved = await stored(session)
            XCTAssertEqual(saved, session.draft)
            // The refused edit was reported once and has nothing left to finish.
            let again = await mail.finishEditing()
            XCTAssertEqual(again, .finished)
        }
    }

    func testABusyEditorIsWaitedForAndItsNewestTextSaved() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("First", in: session)
            session.busy = true
            var outcome: EditingOutcome?
            Task { outcome = await mail.finishEditing() }
            try await Task.sleep(for: .milliseconds(60))
            XCTAssertNil(outcome)
            write("Second", in: session)
            session.busy = false
            await wait { outcome != nil }
            XCTAssertEqual(outcome, .finished)
            let saved = await stored(session)
            XCTAssertEqual(saved?.body, "Second")
        }
    }

    func testNewWorkAcceptedDuringFlushIsAlsoDrained() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("First", in: session)
            // The first change to save status happens inside flush(). Hold the
            // editor as a concurrent queue or close would, then edit once more.
            withObservationTracking {
                _ = session.status
            } onChange: {
                MainActor.assumeIsolated {
                    session.busy = true
                    Task { @MainActor in
                        try? await Task.sleep(for: .milliseconds(35))
                        session.draft.body = "Last"
                        session.draft.revision += 1
                        session.busy = false
                    }
                }
            }
            let result = await mail.finishEditing()
            XCTAssertEqual(result, .finished)
            XCTAssertFalse(session.busy)
            let saved = await stored(session)
            XCTAssertEqual(saved?.body, "Last")
        }
    }

    func testADiscardedDraftIsNotSavedAgain() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("Saved", in: session)
            try await session.flush()
            write("Not saved", in: session)
            session.finish(discard: true, in: mail)
            let outcome = await mail.finishEditing()
            XCTAssertEqual(outcome, .finished)
            XCTAssertNil(mail.editor)
            let saved = await stored(session)
            XCTAssertNil(saved)
        }
    }

    func testASaveRefusedWhileQueuedElsewhereSucceedsOnRetry() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("Ready", in: session)
            try await session.flush()
            let ready = session.draft
            let queued: MailQueue = try await engine.call(
                .init(op: "queue", draft: ready, sender: session.sender, expectedRevision: ready.revision), lane: .write)
            write("One more line", in: session)
            let refused = await mail.finishEditing()
            XCTAssertEqual(refused, .draftFailed)
            XCTAssertTrue(mail.editor === session)

            let _: ComposeDraft = try await engine.call(
                .init(op: "cancelSend", accountId: "work", draftId: session.id, expectedRevision: ready.revision, ticket: queued.ticket),
                lane: .write)
            let retried = await mail.finishEditing()
            XCTAssertEqual(retried, .finished)
            let saved = await stored(session)
            XCTAssertEqual(saved, session.draft)
        }
    }

    // MARK: Quitting

    func testOnlyTheComposerDefersSheetTerminationToTheDelegate() {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 220, height: 120),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.preventsApplicationTerminationWhenModal = true
        let observer = ComposerQuitPolicy.Observer(frame: .zero)
        window.contentView?.addSubview(observer)
        XCTAssertFalse(window.preventsApplicationTerminationWhenModal)
        observer.removeFromSuperview()
        XCTAssertTrue(window.preventsApplicationTerminationWhenModal)
    }

    func testRejectedEditSurvivesScopeChangeAndExistingError() async throws {
        try await withMail { mail, _ in
            mail.failure = "Unrelated problem"
            mail.perform(MailAction(kind: "invalid"), label: "Invalid")
            mail.navigate(.inbox, account: "personal")
            let result = await mail.finishEditing()
            XCTAssertEqual(result, .editFailed)
            let retry = await mail.finishEditing()
            XCTAssertEqual(retry, .finished)
        }
    }

    func testClosingTheFirstWindowWhileOpeningDoesNotCancelTheMailbox() async throws {
        try await withMail { mail, engine in
            let delegate = QuitDelegate()
            delegate.attach(mail, showWindow: { XCTFail("An inbox refresh should not reopen the window") })
            mail.accounts = []
            mail.connected = false
            var unlocked: CheckedContinuation<Void, Never>?
            let window = Task {
                await delegate.openMailbox(background: false) { workspace, background in
                    XCTAssertFalse(background)
                    await withCheckedContinuation { unlocked = $0 }
                    do {
                        try await workspace.loadAccounts()
                    } catch {
                        XCTFail("Closing the window interrupted startup: \(error)")
                    }
                }
            }
            await wait { unlocked != nil }
            mail.syncsForAlerts = true
            window.cancel()
            var reopened = false
            let secondWindow = Task {
                reopened = true
                await delegate.openMailbox(background: false) { _, _ in
                    XCTFail("Reopening while unlocking should share the first open")
                }
            }
            await wait { reopened }
            unlocked?.resume()
            await window.value
            await secondWindow.value
            XCTAssertTrue(mail.engine === engine)
            XCTAssertEqual(Set(mail.accounts.map(\.id)), ["work", "personal"])
            XCTAssertTrue(mail.connected)
        }
    }

    func testQuittingIsImmediateWithoutAMailbox() {
        let quit = QuitDelegate()
        XCTAssertEqual(quit.requestQuit { _ in XCTFail("Already answered") }, .terminateNow)
        let mail = Workspace()
        quit.attach(mail) { XCTFail("Nothing to show") }
        XCTAssertEqual(quit.requestQuit { _ in XCTFail("Already answered") }, .terminateNow)
    }

    func testAConflictCancelsQuitUntilTheTextIsKept() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("Shared", in: session)
            try await session.flush()
            try await saveElsewhere(session)
            write("My version", in: session)

            let quit = QuitDelegate()
            var shown = 0
            var answers = [Bool]()
            quit.attach(mail) { shown += 1 }
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { !answers.isEmpty }
            XCTAssertEqual(answers, [false])
            XCTAssertEqual(shown, 1)
            XCTAssertTrue(mail.editor === session)
            XCTAssertTrue(session.needsRecovery)
            XCTAssertNotNil(session.failure)
            XCTAssertEqual(session.draft.body, "My version")
            let other = await stored(session)
            XCTAssertEqual(other?.body, "Another window")

            session.resolveConflict(keepCopy: true, in: mail)
            await wait { mail.editor == nil }
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { answers.count == 2 }
            XCTAssertEqual(answers, [false, true])
            XCTAssertEqual(shown, 1)
        }
    }

    func testQuitChecksNewEditsAgainAfterDeliveryFinishes() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("First version", in: session)
            var waiting = true
            var checks = 0
            let quit = QuitDelegate(attempt: LeaveAttempt(), stopDelivery: { current in
                XCTAssertTrue(current === engine)
                checks += 1
                return !waiting
            })
            quit.attach(mail) { XCTFail("Quit should succeed") }
            var answers = [Bool]()
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { checks > 0 }
            XCTAssertTrue(answers.isEmpty)
            write("While sending", in: session)
            waiting = false
            await wait { !answers.isEmpty }
            XCTAssertEqual(answers, [true])
            let saved = await stored(session)
            XCTAssertEqual(saved?.body, "While sending")
        }
    }

    func testRefusedOutboxEditWhileWaitingForDeliveryOnlyVetoesThatQuit() async throws {
        try await withMail { mail, _ in
            var checks = 0
            var rejected = false
            let quit = QuitDelegate(attempt: LeaveAttempt(), stopDelivery: { _ in
                checks += 1
                return checks > 1
            })
            quit.attach(mail) {}
            var answers = [Bool]()
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { checks == 1 }
            mail.editOutbox {
                throw MailFailure(code: "conflict")
            } onError: { _ in rejected = true }
            await wait { rejected && !answers.isEmpty }
            XCTAssertEqual(answers, [false])
            XCTAssertEqual(checks, 1)
            XCTAssertTrue(mail.failure?.contains("Outbox") == true)
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { answers.count == 2 }
            XCTAssertEqual(answers, [false, true])
            XCTAssertEqual(checks, 2)
        }
    }

    func testQuitThatTimesOutDuringDeliveryCanBeRetried() async throws {
        try await withMail { mail, _ in
            var sending = true
            var checks = 0
            let quit = QuitDelegate(attempt: LeaveAttempt(limit: .milliseconds(250)), stopDelivery: { _ in
                checks += 1
                return !sending
            })
            var shows = 0
            quit.attach(mail) { shows += 1 }
            var answers = [Bool]()
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { !answers.isEmpty }
            XCTAssertEqual(answers, [false])
            XCTAssertEqual(shows, 1)
            XCTAssertTrue(mail.failure?.contains("still sending") == true)
            let before = checks
            sending = false
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { answers.count == 2 }
            XCTAssertEqual(answers, [false, true])
            XCTAssertEqual(checks, before + 1)
        }
    }

    func testASlowStoreCancelsQuitAndExplains() async throws {
        try await withMail { mail, engine in
            let session = try await reply(in: mail, engine)
            write("Waiting", in: session)
            session.busy = true
            let quit = QuitDelegate(attempt: LeaveAttempt(limit: .milliseconds(30)))
            quit.attach(mail) {}
            var answers = [Bool]()
            XCTAssertEqual(quit.requestQuit { answers.append($0) }, .terminateLater)
            await wait { !answers.isEmpty }
            XCTAssertEqual(answers, [false])
            XCTAssertNotNil(session.failure)
            session.busy = false
            await wait { session.status.save == .saved }
            XCTAssertEqual(answers, [false])
        }
    }

    func testOneAnswerPerAttemptAndANewAttemptAfterwards() async {
        let attempt = LeaveAttempt()
        var release = false
        var runs = 0
        var answers = [EditingOutcome]()
        XCTAssertTrue(attempt.begin({
            runs += 1
            while !release { try? await Task.sleep(for: .milliseconds(2)) }
            return .draftFailed
        }) { answers.append($0) })
        XCTAssertFalse(attempt.begin({ runs += 1; return .finished }) { answers.append($0) })
        release = true
        await wait { !answers.isEmpty }
        XCTAssertEqual(answers, [.draftFailed])
        XCTAssertTrue(attempt.begin({ runs += 1; return .finished }) { answers.append($0) })
        await wait { answers.count == 2 }
        XCTAssertEqual(answers, [.draftFailed, .finished])
        XCTAssertEqual(runs, 2)
    }

    func testALateResultCannotAnswerANewerAttempt() async throws {
        let attempt = LeaveAttempt(limit: .milliseconds(500))
        var release = false
        var late = false
        var answers = [EditingOutcome]()
        XCTAssertTrue(attempt.begin({
            while !release { try? await Task.sleep(for: .milliseconds(2)) }
            late = true
            return .finished
        }, stopDelivery: {
            XCTFail("A timed out quit must leave delivery running")
            return true
        }) { answers.append($0) })
        await wait { answers == [.slow] }
        var releaseSecond = false
        XCTAssertTrue(attempt.begin({
            while !releaseSecond { try? await Task.sleep(for: .milliseconds(2)) }
            return .draftFailed
        }) { answers.append($0) })
        release = true
        await wait { late }
        try await Task.sleep(for: .milliseconds(10))
        XCTAssertEqual(answers, [.slow])
        releaseSecond = true
        await wait { answers.count == 2 }
        XCTAssertEqual(answers, [.slow, .draftFailed])
    }
}
#endif
