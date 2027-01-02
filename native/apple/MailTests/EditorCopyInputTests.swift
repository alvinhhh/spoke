import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class EditorCopyInputTests: XCTestCase {
    /// Deliver a picker result after a particular write, before the editor sees its reply.
    @MainActor
    private final class Store {
        let engine: MailEngine
        var calls: [MailRequest] = []
        var afterWrite: ((ComposeDraft) -> Void)?

        init(_ engine: MailEngine) { self.engine = engine }

        func call(_ request: MailRequest) async throws -> ComposeDraft {
            calls.append(request)
            let result: ComposeDraft
            if request.op == "copyFromPrimary" {
                // Simulate the unavailable alias without changing the sample account.
                let source: ComposeDraft = try await engine.call(.init(op: "openDraft",
                    accountId: "work", draftId: request.draftId))
                var copy: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new))
                copy.body = source.body
                copy.revision = 1
                result = try await engine.call(.init(op: "save", draft: copy, expectedRevision: -1), lane: .write)
            } else {
                result = try await engine.call(request, lane: .write)
            }
            let callback = afterWrite
            afterWrite = nil
            callback?(result)
            return result
        }
    }

    private func fixture() async throws -> (Workspace, EditorSession, Store) {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let key = Data(repeating: 17, count: 32).base64EncodedString()
        let engine = try await MailEngine.open(directory: directory, key: key)
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        let account = try XCTUnwrap(accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id, mode: .new))
        draft.body = "First version"
        draft.revision = 1
        let saved: ComposeDraft = try await engine.call(.init(op: "save", draft: draft, expectedRevision: -1), lane: .write)
        let store = Store(engine)
        let session = EditorSession(engine: engine, draft: saved, account: account, sender: account.email,
                                    existing: true, draftCall: store.call)
        let mail = Workspace()
        mail.engine = engine
        mail.accounts = accounts
        mail.editor = session
        return (mail, session, store)
    }

    private func pickFile(in session: EditorSession) -> AsyncStream<Void>.Continuation {
        let (permission, release) = AsyncStream<Void>.makeStream()
        let editor = DraftEditor(identity: DraftIdentity(session.draft),
                                 draft: Binding(get: { session.draft }, set: { session.draft = $0 }),
                                 autosave: session.autosave)
        session.input.imports.start([URL(fileURLWithPath: "/proof.txt")], into: editor, limit: 100) { _, _, _ in
            for await _ in permission { break }
            return ComposeAttachment(name: "proof.txt", mime: "text/plain", data: "aGk=")
        } onFailure: { XCTFail($0) }
        return release
    }

    private func wait(until ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !ready() {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            await Task.yield()
        }
    }

    func testImportDuringFlushStopsBeforePrimaryCopy() async throws {
        let (mail, session, store) = try await fixture()
        session.senderUnavailable = true
        session.draft.body += " edited"
        session.draft.revision += 1
        var release: AsyncStream<Void>.Continuation?
        defer { release?.finish() }
        store.afterWrite = { _ in release = self.pickFile(in: session) }
        session.copyFromPrimary(in: mail)
        try await wait { !session.busy }
        XCTAssertEqual(store.calls.map(\.op), ["save"])
        XCTAssertTrue(mail.editor === session)
        XCTAssertEqual(session.failure, ComposerInput.Hold.files.rawValue)
        session.input.imports.cancel()
    }

    func testImportDuringPrimaryCopyRetriesOnTheSameCopy() async throws {
        let (mail, session, store) = try await fixture()
        session.senderUnavailable = true
        var release: AsyncStream<Void>.Continuation?
        defer { release?.finish() }
        var saved: ComposeDraft?
        store.afterWrite = { saved = $0; release = self.pickFile(in: session) }
        session.copyFromPrimary(in: mail)
        try await wait { !session.busy }
        XCTAssertTrue(mail.editor === session)
        XCTAssertTrue(session.input.imports.isLoading)
        XCTAssertTrue(session.failure?.contains(ComposerInput.Hold.files.rawValue) == true)
        let copy = try XCTUnwrap(saved)
        release?.finish()
        try await wait { !session.input.imports.isLoading }
        session.copyFromPrimary(in: mail)
        try await wait { !session.busy }
        XCTAssertEqual(store.calls.filter { $0.op == "copyFromPrimary" }.count, 1)
        XCTAssertEqual(mail.editor?.id, copy.id)
        XCTAssertEqual(mail.editor?.draft.attachments.map(\.name), ["proof.txt"])
        XCTAssertEqual(store.calls.last?.expectedRevision, copy.revision)
        XCTAssertEqual(store.calls.last?.draft?.id, copy.id)
    }

    func testChangedPrimaryCopyIsNeverReplacedOrOverwrittenOnRetry() async throws {
        let (mail, session, store) = try await fixture()
        session.senderUnavailable = true
        var release: AsyncStream<Void>.Continuation?
        defer { release?.finish() }
        var saved: ComposeDraft?
        store.afterWrite = { saved = $0; release = self.pickFile(in: session) }
        session.copyFromPrimary(in: mail)
        try await wait { !session.busy }
        session.input.imports.cancel()
        var other = try XCTUnwrap(saved)
        other.body = "Other window"
        other.revision += 1
        let _: ComposeDraft = try await session.engine.call(.init(op: "save", draft: other, expectedRevision: 1), lane: .write)
        session.copyFromPrimary(in: mail)
        try await wait { !session.busy }
        XCTAssertTrue(mail.editor === session)
        XCTAssertEqual(store.calls.map(\.op), ["copyFromPrimary", "openDraft"])
        XCTAssertNotNil(session.failure)
    }

    #if os(iOS)
    func testMarkedTextDuringCopySurvivesEvenWhenTheDraftBytesMatch() async throws {
        for recovering in [false, true] {
            let (mail, session, store) = try await fixture()
            session.senderUnavailable = !recovering
            session.needsRecovery = recovering
            let original = session.draft
            let view = UITextView(frame: CGRect(x: 0, y: 0, width: 320, height: 480))
            let coordinator = BodyEditor.Coordinator(handle: session.input.body, onEdit: { _ in })
            view.delegate = coordinator
            coordinator.apply(original.body, to: view)
            coordinator.textViewDidBeginEditing(view)
            store.afterWrite = { _ in
                view.selectedRange = NSRange(location: 0, length: view.textStorage.length)
                view.setMarkedText(original.body, selectedRange: NSRange(location: 0, length: 0))
                coordinator.textViewDidChange(view)
            }
            if recovering { session.resolveConflict(keepCopy: true, in: mail) }
            else { session.copyFromPrimary(in: mail) }
            try await wait { !session.busy }
            XCTAssertNotNil(view.markedTextRange)
            XCTAssertEqual(session.draft, original)
            XCTAssertTrue(mail.editor === session)
            XCTAssertTrue(session.failure?.contains(ComposerInput.Hold.text.rawValue) == true)
            view.unmarkText()
        }
    }
    #endif

    func testImportDuringRecoveryKeepsTheEditorAndReusesTheRecoveryID() async throws {
        let (mail, session, store) = try await fixture()
        session.needsRecovery = true
        session.draft.body = "My changes"
        session.draft.formatting = [DraftFormat(start: 3, length: 7, style: 1)]
        session.draft.revision += 1
        var release: AsyncStream<Void>.Continuation?
        defer { release?.finish() }
        var saved: ComposeDraft?
        store.afterWrite = { saved = $0; release = self.pickFile(in: session) }
        session.resolveConflict(keepCopy: true, in: mail)
        try await wait { !session.busy }
        XCTAssertTrue(mail.editor === session)
        XCTAssertTrue(session.input.imports.isLoading)
        XCTAssertTrue(session.failure?.contains(ComposerInput.Hold.files.rawValue) == true)
        let copy = try XCTUnwrap(saved)
        let recoveryID = try XCTUnwrap(store.calls.first?.recoveryId)
        release?.finish()
        try await wait { !session.input.imports.isLoading }
        session.resolveConflict(keepCopy: true, in: mail)
        try await wait { !session.busy }
        XCTAssertNil(mail.editor)
        XCTAssertEqual(store.calls.compactMap(\.recoveryId), [recoveryID, recoveryID])
        XCTAssertEqual(store.calls.last?.draft?.id, copy.id)
        XCTAssertEqual(store.calls.last?.expectedRevision, copy.revision)
        let stored: ComposeDraft = try await session.engine.call(.init(op: "openDraft", accountId: "work", draftId: copy.id))
        XCTAssertEqual(stored.attachments.map(\.name), ["proof.txt"])
        XCTAssertEqual(stored.formatting, [DraftFormat(start: 3, length: 7, style: 1)])
    }
}
