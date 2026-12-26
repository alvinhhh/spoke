import Foundation
import XCTest
@testable import Spoke

@MainActor
final class ReplyTargetTests: XCTestCase {
    private func message(name: String, from: String = "maya@example.test", at: Int64 = 1_764_770_400) throws -> MailMessage {
        let fields: [String: Any] = [
            "id": "q1", "accountId": "work", "threadId": "quote", "internetId": "", "inReplyTo": "",
            "references": [String](), "from": from, "senderName": name, "subject": "Quote", "body": "Text",
            "revision": "1", "to": [String](), "cc": [String](), "at": at, "attachments": [String](),
            "labels": [String](), "unread": false, "starred": false, "folder": "inbox"
        ]
        return try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    func testSenderIsOneBoundedVisibleLine() throws {
        let forged = try XCTUnwrap(ReplyTarget(message(name: "Maya\r\n\u{202E}Chen\u{2069}\t\u{200B} Ltd")))
        XCTAssertEqual(forged.sender, "Maya Chen Ltd")
        XCTAssertEqual(forged.address, "maya@example.test")
        let long = try XCTUnwrap(ReplyTarget(message(name: String(repeating: "a", count: 5_000))))
        XCTAssertEqual(long.sender.count, 120)
    }

    func testUnusableFieldsFallBack() throws {
        let unnamed = try XCTUnwrap(ReplyTarget(message(name: "\u{200D} \u{202E}")))
        XCTAssertEqual(unnamed.sender, "maya@example.test")
        XCTAssertNil(unnamed.address)
        XCTAssertNil(ReplyTarget(try message(name: "", from: " \n")))
        XCTAssertNil(ReplyTarget(try message(name: "Maya", at: 0)))
    }

    func testYearIsLeftOutOnlyInTheSameYear() throws {
        let target = try XCTUnwrap(ReplyTarget(message(name: "Maya")))
        let locale = Locale(identifier: "en_US")
        XCTAssertFalse(target.time(locale, now: target.date).contains("2025"))
        XCTAssertTrue(target.time(locale, now: target.date.addingTimeInterval(400 * 86_400)).contains("2025"))
        XCTAssertTrue(target.details(locale).contains("2025"))
    }

    func testTargetFollowsThePinnedMessageAndClearsWhenItCannotBeRead() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let key = Data(repeating: 39, count: 32).base64EncodedString()
        let engine = try await MailEngine.open(directory: directory, key: key)
        mail.engine = engine
        try await mail.installSample()
        mail.loading = false
        try await ready { !mail.fetching && !mail.messages.isEmpty }
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertNil(editor.replyTarget)

        let source = try await editor.original()
        XCTAssertEqual(source.message.id, "q2")
        let target = try XCTUnwrap(ReplyTarget(source.message))
        XCTAssertEqual(editor.replyTarget, target)

        editor.draft.body = "Thanks"
        editor.draft.revision += 1
        XCTAssertEqual(editor.replyTarget, target)

        let canceled = Task { try await editor.original() }
        canceled.cancel()
        _ = try? await canceled.value
        XCTAssertEqual(editor.replyTarget, target)

        editor.draft.threadId = "weekend"
        XCTAssertNil(editor.replyTarget)
        do {
            _ = try await editor.original()
            XCTFail("Another conversation was accepted as the original")
        } catch {}
        XCTAssertNil(editor.replyTarget)
        await engine.shutdown()
    }

    private func ready(_ predicate: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let until = ContinuousClock.now.advanced(by: .seconds(30))
        while !predicate() {
            guard ContinuousClock.now < until else {
                XCTFail("Timed out waiting for mail state", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(25))
        }
    }
}
