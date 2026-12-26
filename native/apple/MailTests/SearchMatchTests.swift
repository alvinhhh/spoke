import AppKit
import XCTest
@testable import Spoke

@MainActor
final class SearchMatchTests: XCTestCase {
    private let status = "Gmail match · Message text unavailable"
    private let key = MailKey(accountId: "work", threadId: "quote")

    private func match(_ text: String? = nil, field: SearchMatch.Field = .provider, folder: String = "inbox",
                       earlier: Bool = false, highlights: [SearchMatch.Hit] = []) -> SearchMatch {
        SearchMatch(messageId: "q1", at: 1_764_770_400, folder: folder, earlier: earlier, field: field,
                    text: text ?? status, highlights: highlights)
    }

    private func message(_ id: String, at: Int64, account: String = "work", body: String = "") -> MailMessage {
        MailMessage(id: id, accountId: account, threadId: "quote", internetId: "", inReplyTo: "", references: [],
                    from: "maya@example.test", senderName: "Maya", subject: "Quote", body: body, revision: "1",
                    to: [], cc: [], at: at, attachments: [], labels: [], unread: false, starred: false,
                    folder: "inbox")
    }

    func testProviderMatchDecodesInsideAnInboxRow() throws {
        for text in [status, "Outlook match · Message text unavailable"] {
            let row = try JSONDecoder().decode(MailRow.self, from: Data("""
            {"accountId":"work","threadId":"quote","sender":"Maya","subject":"Quote","preview":"","at":1764770400,
             "unread":false,"starred":false,"count":1,"hasAttachments":false,"category":"","reason":"","folder":"inbox",
             "searchMatch":{"messageId":"q1","at":1764770400,"folder":"inbox","earlier":false,"field":"provider",
                            "text":"\(text)","highlights":[]}}
            """.utf8))
            let found = try XCTUnwrap(row.searchMatch)
            XCTAssertEqual(found.field, .provider)
            XCTAssertEqual(found.text, text)
            XCTAssertNil(found.bodyRange)
            XCTAssertNil(found.quoted)
            XCTAssertTrue(found.hasContext)
            XCTAssertEqual(found.context(latest: row.date), "")
            XCTAssertEqual(row.replyLabel, "Reply")
            XCTAssertFalse(String(describing: found).contains(text))
        }
    }

    func testProviderMatchKeepsMessageAndFolderContext() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        let latest = Date(timeIntervalSince1970: 1_764_770_400 + 5 * 86_400)

        XCTAssertEqual(match().spoken, "Match in latest message, Gmail match, Message text unavailable")
        XCTAssertEqual(match(folder: "archive").context(latest: latest, calendar: calendar), "Archive")
        let sent = match(folder: "sent", earlier: true)
        let context = sent.context(latest: latest, calendar: calendar)
        XCTAssertTrue(context.hasPrefix("Earlier match · "))
        XCTAssertTrue(context.hasSuffix(" · Sent"))
        XCTAssertTrue(sent.spoken.hasPrefix("Match in earlier message, "))
        XCTAssertTrue(sent.spoken.hasSuffix(", Sent, Gmail match, Message text unavailable"))
        // An ordinary result in the latest Inbox message still shows its preview.
        XCTAssertFalse(match("Quote", field: .body).hasContext)
        XCTAssertFalse(match("").hasContext)
    }

    func testEarlierMatchComparesWithLatestMessageOnly() {
        var row = inboxRow(preview: "The corrected quote is USD 650.")
        let earlier = match("USD 800", field: .body, earlier: true)
        XCTAssertTrue(earlier.showsLatest(in: row))
        XCTAssertFalse(match("USD 650", field: .body, highlights: [.init(start: 4, length: 3)]).showsLatest(in: row))
        XCTAssertFalse(match("Quote", field: .subject, folder: "sent").showsLatest(in: row))
        XCTAssertFalse(match("Quote", field: .body).showsLatest(in: row))
        row.folder = "drafts"
        XCTAssertFalse(earlier.showsLatest(in: row))
        row.folder = "inbox"
        row.preview = " \n\t"
        XCTAssertFalse(earlier.showsLatest(in: row))
    }

    func testQuotedLatestBodyKeepsCurrentPreviewAndAttributesTheExcerpt() throws {
        let row = inboxRow(preview: "The corrected quote is USD 650.")
        var quoted = try JSONDecoder().decode(SearchMatch.self, from: Data("""
        {"messageId":"q2","at":1764770400,"folder":"inbox","earlier":false,"field":"body",
         "text":"USD 800","highlights":[{"start":4,"length":3}],"quoted":true}
        """.utf8))
        XCTAssertTrue(quoted.hasContext)
        XCTAssertTrue(quoted.showsLatest(in: row))
        XCTAssertEqual(quoted.context(latest: row.date), "Quoted text")
        XCTAssertEqual(quoted.spoken, "Match in latest message, Quoted text, USD 800")
        quoted.quoted = false
        XCTAssertFalse(quoted.showsLatest(in: row))
        XCTAssertEqual(quoted.context(latest: row.date), "")
    }

    func testDraftIsNeverAttributedToAnEarlierSentMessage() {
        let row = inboxRow(preview: "USD 650")
        var draft = match("USD 800", field: .body, folder: "drafts", earlier: true)
        XCTAssertTrue(draft.showsLatest(in: row))
        XCTAssertEqual(draft.context(latest: row.date), "Draft")
        XCTAssertEqual(draft.spoken, "Match in a draft, USD 800")
        draft.quoted = true
        XCTAssertEqual(draft.context(latest: row.date), "Draft · Quoted text")
        XCTAssertEqual(draft.spoken, "Match in a draft, Quoted text, USD 800")
        XCTAssertTrue(match("USD 800", field: .body, folder: "drafts").showsLatest(in: row))
    }

    func testProviderComparisonDoesNotRepeatAnUnavailableTextStatus() {
        let earlier = match(earlier: true)
        XCTAssertTrue(earlier.showsLatest(in: inboxRow(preview: "USD 650")))
        XCTAssertFalse(earlier.showsLatest(in: inboxRow(preview: " \(status) ")))
        XCTAssertFalse(match().showsLatest(in: inboxRow(preview: "USD 650")))
    }

    func testProviderMatchOpensOnlyItsExactMessage() {
        let found = match(earlier: true)
        let source = message("q1", at: found.at)
        let latest = message("q2", at: found.at + 60)
        XCTAssertEqual(found.earlierMessage(in: [source, latest], for: key), "q1")
        XCTAssertNil(found.earlierMessage(in: [message("q1", at: found.at + 1), latest], for: key))
        XCTAssertNil(found.earlierMessage(in: [message("q0", at: found.at), latest], for: key))
        XCTAssertNil(found.earlierMessage(in: [message("q1", at: found.at, account: "personal"), latest], for: key))
        XCTAssertNil(match().earlierMessage(in: [source, latest], for: key))
    }

    func testProviderMatchNeverHighlightsTextOrBody() {
        var found = match(highlights: [.init(start: 0, length: 5)])
        found.bodyRange = .init(start: 0, length: 5)
        XCTAssertTrue(found.ranges.isEmpty)
        // The body can arrive after the search, and even contain the same words.
        XCTAssertNil(found.bodyHit(in: message("q1", at: found.at, body: status), for: key))
    }

    func testMarkupInAProviderMatchStaysLiteral() {
        let text = "**Gmail** [match](https://example.test) <b>text</b>"
        let found = match(text)
        XCTAssertEqual(found.text, text)
        XCTAssertEqual(found.spoken, "Match in latest message, " + text)
        XCTAssertTrue(found.ranges.isEmpty)
    }

    func testInboxLineShowsTheStatusInsteadOfThePreview() throws {
        let plain = try image(preview: "Can you confirm 800 copies?")
        let found = try image(preview: "Can you confirm 800 copies?", match: match())
        XCTAssertNotEqual(found, plain)
        XCTAssertEqual(try image(preview: "", match: match()), found)
        XCTAssertEqual(try image(preview: "", match: match(highlights: [.init(start: 0, length: 5)])), found)
        // The status is styled differently from a passage with the same words.
        XCTAssertNotEqual(try image(preview: "", match: match(folder: "sent")),
                          try image(preview: "", match: match(field: .body, folder: "sent")))
    }

    private func inboxRow(preview: String, match: SearchMatch? = nil) -> MailRow {
        MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Quote", preview: preview,
                at: 1_764_770_400, unread: false, starred: false, count: 1, hasAttachments: false,
                category: "", reason: "", folder: "inbox", searchMatch: match)
    }

    private func image(preview: String, match: SearchMatch? = nil) throws -> Data {
        let width = 765, height = 36
        let row = inboxRow(preview: preview, match: match)
        let line = ConversationLine.Line(frame: NSRect(x: 0, y: 0, width: width, height: height))
        line.content = .init(row: row, columns: InboxListColumns(width: CGFloat(width), locale: Locale(identifier: "en_US"),
                                                            accountCount: 1), time: "09:41", account: nil,
                             showTools: false, showCheckbox: false)
        let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: width * 4, bitsPerPixel: 32))
        let graphics = try XCTUnwrap(NSGraphicsContext(bitmapImageRep: bitmap))
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = graphics
        let canvas = graphics.cgContext
        canvas.clear(line.bounds)
        canvas.translateBy(x: 0, y: line.bounds.height)
        canvas.scaleBy(x: 1, y: -1)
        line.draw(line.bounds)
        return Data(bytes: try XCTUnwrap(bitmap.bitmapData), count: bitmap.bytesPerRow * height)
    }
}
