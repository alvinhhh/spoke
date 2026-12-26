#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class ReplyIdentityLayoutTests: XCTestCase {
    private func target(at date: Date, newer: Int = 0) throws -> ReplyTarget {
        let fields: [String: Any] = [
            "id": "q1", "accountId": "work", "threadId": "quote", "internetId": "", "inReplyTo": "",
            "references": [String](), "from": "maya@paper.example", "senderName": "Maya Patel",
            "subject": "Quote", "body": "Text", "revision": "1", "to": [String](), "cc": [String](),
            "at": Int64(date.timeIntervalSince1970), "attachments": [String](), "labels": [String](),
            "unread": false, "starred": false, "folder": "inbox"
        ]
        let message = try JSONDecoder().decode(
            MailMessage.self, from: JSONSerialization.data(withJSONObject: fields))
        return try XCTUnwrap(ReplyTarget(message, newer: newer))
    }

    func testTitleCallsAMessageTheLatestOnlyWhileThatIsKnown() throws {
        XCTAssertEqual(InlineReplyLayout.title(newer: nil), "Reply")
        XCTAssertEqual(InlineReplyLayout.title(newer: try target(at: .now).newer), "Reply to latest")
        XCTAssertEqual(InlineReplyLayout.title(newer: try target(at: .now, newer: 1).newer), "Reply to earlier message")
        XCTAssertEqual(InlineReplyLayout.title(newer: 12), "Reply to earlier message")
    }

    func testTimeHasADateUnlessTheMessageIsFromToday() throws {
        let locale = Locale(identifier: "en_US")
        let noon = try XCTUnwrap(Calendar.autoupdatingCurrent.date(
            from: DateComponents(year: 2025, month: 12, day: 3, hour: 12, minute: 5)))
        let message = try target(at: noon)
        let today = InlineReplyLayout.time(message, locale, now: noon.addingTimeInterval(3_600))
        XCTAssertTrue(today.contains("12:05"))
        XCTAssertFalse(today.contains("Dec"))
        let later = noon.addingTimeInterval(2 * 86_400)
        XCTAssertEqual(InlineReplyLayout.time(message, locale, now: later), message.time(locale, now: later))
        XCTAssertTrue(InlineReplyLayout.time(message, locale, now: later).contains("Dec"))
    }

    func testEveryFieldWithRecipientsHasItsOwnLine() {
        let draft = ComposeDraft(
            id: "d1", accountId: "work", threadId: "quote", to: "Maya Patel <maya@paper.example>",
            cc: "sam@paper.example", bcc: "copy@studio.example", subject: "Re: Quote")
        XCTAssertEqual(ReplyRecipients(draft).lines.map(\.spoken), [
            "To maya@paper.example", "Cc sam@paper.example", "Bcc copy@studio.example"
        ])
        var plain = draft
        plain.cc = ""
        plain.bcc = ""
        XCTAssertEqual(ReplyRecipients(plain).lines.map(\.title), ["To"])
    }

    func testRowsTightenOnlyInAShortReply() {
        XCTAssertTrue(InlineReplyLayout.isShort(ConversationReply.editorHeight(in: 570, comparing: false)))
        XCTAssertFalse(InlineReplyLayout.isShort(ConversationReply.editorHeight(in: 800, comparing: false)))
    }
}
#endif
