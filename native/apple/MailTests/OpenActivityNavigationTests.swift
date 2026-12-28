import Foundation
import XCTest
@testable import Spoke

@MainActor
final class OpenActivityNavigationTests: XCTestCase {
    private let key = MailKey(accountId: "work", threadId: "quote")

    private func sample() async throws -> Workspace {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 51, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let model = Workspace()
        model.engine = engine
        model.accounts = try await engine.call(.init(op: "sample"), lane: .write)
        model.connected = true
        model.loading = false
        return model
    }

    private func row(account: String = "work", thread: String? = "quote") -> OpenActivity.Row {
        .init(accountId: account, eventId: "image", threadId: thread, recipient: "maya@paper.example", recipientCount: 1,
              subject: "Proofs", firstLoadAt: 100, lastLoadAt: 200, sample: true)
    }

    private func context(_ model: Workspace) throws -> OpenActivity.Scope {
        try XCTUnwrap(model.openActivityScope(accountId: model.accountId, revision: 0))
    }

    private func messages(_ model: Workspace) async throws -> [MailMessage] {
        try await XCTUnwrap(model.engine).call(.init(op: "thread", accountId: key.accountId, threadId: key.threadId))
    }

    private func editor(_ model: Workspace) async throws -> EditorSession {
        let engine = try XCTUnwrap(model.engine)
        let account = try XCTUnwrap(model.accounts.first(where: { $0.id == "work" }))
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id, mode: .new), lane: .write)
        draft.body = "Unsent text"
        return EditorSession(engine: engine, draft: draft, account: account, sender: account.email, existing: false)
    }

    func testCachedConversationOpensWithoutAnExistingSelection() async throws {
        let model = try await sample(), scope = try context(model)
        XCTAssertNil(model.selection)
        XCTAssertTrue(model.rows.isEmpty)
        XCTAssertTrue(model.canOpenActivity(row(), in: scope))
        await model.openActivity(row(), in: scope, presenting: { false })
        XCTAssertEqual(model.accountId, key.accountId)
        XCTAssertEqual(model.folder, .all)
        XCTAssertEqual(model.selection, key)
        XCTAssertTrue(model.rows.contains(where: { $0.id == key }))
        XCTAssertTrue(model.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertTrue(model.query.isEmpty)
        XCTAssertFalse(model.selecting)
    }

    func testSettingsClosesBeforeReaderNavigation() async throws {
        let model = try await sample()
        model.sheet = .options
        let scope = try context(model)
        var panelChecks = 0
        await model.openActivity(row(), in: scope, presenting: {
            XCTAssertNil(model.sheet)
            panelChecks += 1
            return false
        })
        XCTAssertEqual(panelChecks, 1)
        XCTAssertNil(model.sheet)
        XCTAssertEqual(model.selection, key)
    }

    func testCachedJumpPreservesStoredDraftMetadata() async throws {
        let model = try await sample(), scope = try context(model)
        let engine = try XCTUnwrap(model.engine)
        let draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: key.accountId, threadId: key.threadId, mode: .reply), lane: .write)
        let _: ComposeDraft = try await engine.call(.init(op: "save", draft: draft, expectedRevision: -1), lane: .write)
        let stored: MailPage = try await engine.call(.init(op: "list", accountId: key.accountId, view: .all))
        let expected = try XCTUnwrap(stored.rows.first(where: { $0.id == key }))
        XCTAssertEqual(expected.hasDraft, true)
        await model.openActivity(row(), in: scope, presenting: { false })
        XCTAssertEqual(model.selection, key)
        XCTAssertEqual(model.rows.first(where: { $0.id == key }), expected)
        XCTAssertNil(model.editor)
    }

    func testActiveDraftAndUnrelatedModalPreventLookup() async throws {
        let model = try await sample(), scope = try context(model)
        let draft = try await editor(model)
        model.editor = draft
        var calls = 0
        await model.openActivity(row(), in: scope, read: { _ in calls += 1; return [] }, presenting: { false })
        XCTAssertEqual(calls, 0)
        XCTAssertTrue(model.editor === draft)
        XCTAssertEqual(model.editor?.draft.body, "Unsent text")
        XCTAssertNil(model.selection)
        model.editor = nil
        model.sheet = .drafts
        XCTAssertFalse(model.canOpenActivity(row(), in: scope))
        XCTAssertFalse(model.canOpenActivity(row(thread: nil), in: scope))
    }

    func testAccountChangeDuringCachedLookupKeepsNewNavigation() async throws {
        let model = try await sample(), scope = try context(model)
        let cached = try await messages(model)
        var pages = 0
        await model.openActivity(row(), in: scope, read: { requested in
            XCTAssertEqual(requested, self.key)
            model.navigate(.sent, account: "personal")
            return cached
        }, list: { _ in
            pages += 1
            return MailPage(rows: [], more: false, incomplete: false, offline: false, version: 0)
        }, presenting: { false })
        XCTAssertEqual(pages, 0)
        XCTAssertEqual(model.accountId, "personal")
        XCTAssertEqual(model.folder, .sent)
        XCTAssertNotEqual(model.selection, key)
    }

    func testDraftOpenedDuringPageLookupPreventsNavigation() async throws {
        let model = try await sample(), scope = try context(model)
        let engine = try XCTUnwrap(model.engine), draft = try await editor(model)
        let page: MailPage = try await engine.call(.init(op: "list", accountId: "work", view: .all))
        await model.openActivity(row(), in: scope, list: { _ in
            model.editor = draft
            return page
        }, presenting: { false })
        XCTAssertNil(model.accountId)
        XCTAssertNil(model.selection)
        XCTAssertTrue(model.editor === draft)
        XCTAssertEqual(model.editor?.draft.body, "Unsent text")
    }

    func testForeignMessagesAndMissingConversationDoNotNavigate() async throws {
        let model = try await sample(), scope = try context(model)
        let engine = try XCTUnwrap(model.engine)
        let page: MailPage = try await engine.call(.init(op: "list", accountId: "personal", view: .all))
        let personal = try XCTUnwrap(page.rows.first)
        let foreign: [MailMessage] = try await engine.call(.init(op: "thread", accountId: "personal", threadId: personal.threadId))
        var pages = 0
        await model.openActivity(row(), in: scope, read: { _ in foreign }, list: { _ in
            pages += 1
            return page
        }, presenting: { false })
        XCTAssertEqual(pages, 0)
        XCTAssertNil(model.selection)
        await model.openActivity(row(), in: scope, list: { _ in
            MailPage(rows: [], more: false, incomplete: false, offline: false, version: 0)
        }, presenting: { false })
        XCTAssertNil(model.accountId)
        XCTAssertNil(model.selection)
    }

    func testDisconnectedAndReplacedAccountCannotUseOldScope() async throws {
        let model = try await sample(), scope = try context(model)
        model.connected = false
        XCTAssertFalse(model.canOpenActivity(row(), in: scope))
        XCTAssertNil(model.openActivityScope(accountId: nil, revision: 0))
        model.connected = true
        model.accounts.removeAll(where: { $0.id == "work" })
        XCTAssertFalse(model.canOpenActivity(row(), in: scope))
        model.engine = nil
        XCTAssertFalse(model.canOpenActivity(row(), in: scope))
    }

    func testNewerRequestCancelsAnOlderLookupEvenWhenNewTargetIsGone() async throws {
        let model = try await sample(), scope = try context(model)
        let cached = try await messages(model)
        var pages = 0
        await model.openActivity(row(), in: scope, read: { _ in
            await model.openActivity(self.row(thread: "gone"), in: scope, read: { _ in [] }, presenting: { false })
            return cached
        }, list: { _ in
            pages += 1
            return MailPage(rows: [], more: false, incomplete: false, offline: false, version: 0)
        }, presenting: { false })
        XCTAssertEqual(pages, 0)
        XCTAssertNil(model.accountId)
        XCTAssertNil(model.selection)
    }
}
