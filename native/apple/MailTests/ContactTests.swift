import Foundation
import XCTest
@testable import Spoke

@MainActor
final class ContactTests: XCTestCase {
    private let quote = MailKey(accountId: "work", threadId: "quote")

    private func sample() async throws -> (Workspace, MailEngine) {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: folder, key: Data(repeating: 53, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: folder)
        }
        let mail = Workspace()
        mail.engine = engine
        mail.accounts = try await engine.call(.init(op: "sample"), lane: .write)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox))
        mail.rows = inbox.rows
        mail.selection = quote
        return (mail, engine)
    }

    private func settle(_ mail: Workspace) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while mail.working {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testUnreadCountsMatchTheUnifiedListAndRespectAccountScope() async throws {
        let (mail, engine) = try await sample()
        for scope: String? in [nil, "personal", "work"] {
            let result: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: scope))
            let rows = mail.rows.filter { $0.unread && (scope == nil || scope == $0.accountId) }
            XCTAssertEqual(result.unread(in: .inbox), rows.count)
            XCTAssertNil(result.label(in: .sent))
        }
    }

    func testContactResponseIncludesRecentThreadsAndFollowUps() throws {
        let contact = try JSONDecoder().decode(MailContact.self, from: Data("""
        {"name":"Dana","email":"dana@example.test",
         "recent":[{"threadId":"older","subject":"Budget","at":4102444800,"unread":true}],
         "followUps":[{"draftId":"d","revision":"1","due":4102444900,"count":1}]}
        """.utf8))
        XCTAssertEqual(contact.recent.first?.threadId, "older")
        XCTAssertEqual(contact.recent.first?.at, 4_102_444_800)
        XCTAssertEqual(contact.recent.first?.unread, true)
        XCTAssertEqual(contact.followUps.first?.draftId, "d")
    }

    func testContactLookupLeavesBodiesAndReadStateAloneAndWritesFromSourceAccount() async throws {
        let (mail, engine) = try await sample()
        let before = try XCTUnwrap(mail.selectedRow)
        let result = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(result)
        XCTAssertEqual(contact.email, "maya@paper.example")
        XCTAssertTrue(mail.messages.isEmpty)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox))
        XCTAssertEqual(inbox.rows.first { $0.id == quote }?.unread, before.unread)
        XCTAssertNil(mail.accountId)
        mail.writeTo(contact, for: quote)
        try await settle(mail)
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.account.id, quote.accountId)
        XCTAssertEqual(editor.sender, editor.account.email)
        XCTAssertEqual(editor.draft.to, contact.email)
        XCTAssertNil(editor.draft.threadId)
        XCTAssertTrue(editor.draft.cc.isEmpty && editor.draft.bcc.isEmpty)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertTrue(mail.editor === editor)
    }

    func testContactDoesNotOutliveTheSelectionOrAccount() async throws {
        let (mail, _) = try await sample()
        let result = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(result)
        mail.accountId = "personal"
        let foreign = try await mail.contactContext(quote)
        XCTAssertNil(foreign)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        mail.accountId = nil
        mail.writeTo(contact, for: quote)
        XCTAssertTrue(mail.working)
        // Leave and return before the composer task gets its first turn.
        mail.selection = nil
        mail.selection = quote
        try await settle(mail)
        XCTAssertNil(mail.editor)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.editor)
        mail.rows = []
        let absent = try await mail.contactContext(quote)
        XCTAssertNil(absent)
    }

    func testRelatedOpensAnArchivedThreadByExactKeyFromSearch() async throws {
        let (mail, engine) = try await sample()
        mail.rows = [try XCTUnwrap(mail.selectedRow)]
        mail.query = "800"
        let result = try await mail.contactContext(quote)
        let thread = try XCTUnwrap(result?.recent.first)
        let target = MailKey(accountId: quote.accountId, threadId: thread.id)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [target], action: .archive), lane: .write)
        mail.openRelated(thread, for: quote)
        XCTAssertEqual(mail.sheet, .related)
        let messages = try await mail.relatedMessages(thread)
        XCTAssertFalse(messages.isEmpty)
        XCTAssertTrue(messages.allSatisfy { $0.accountId == quote.accountId && $0.threadId == target.threadId })
        XCTAssertEqual(mail.selection, quote)
        XCTAssertEqual(mail.folder, .inbox)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.query, "800")
        XCTAssertTrue(mail.messages.isEmpty)
        mail.sheet = nil
        XCTAssertNil(mail.relatedThread)
        mail.accountId = "personal"
        mail.openRelated(thread, for: quote)
        XCTAssertNil(mail.sheet)
        let stale = try await mail.relatedMessages(thread)
        XCTAssertTrue(stale.isEmpty)
    }
}
