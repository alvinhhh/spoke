import XCTest
@testable import Spoke

final class SearchFilterTests: XCTestCase {
    func testRelatedResultsRestartTheTimelineWithDistinctHeadings() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        let now: Int64 = 1_800_000_000
        func row(_ id: String, _ at: Int64, related: Bool = false) -> MailRow {
            MailRow(accountId: "work", threadId: id, sender: "Theo", subject: id,
                    preview: "", at: at, unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox", related: related)
        }
        let rows = [row("a", now - 15), row("b", now - 86_400), row("c", now, related: true),
                    row("d", now - 60, related: true), row("e", now - 86_400, related: true)]
        let groups = InboxDateGroup.group(rows, calendar: calendar)
        XCTAssertEqual(groups.map { $0.rows.count }, [1, 1, 2, 1])
        XCTAssertEqual(Set(groups.map(\.id)).count, groups.count)
        XCTAssertEqual(groups.flatMap(\.rows), rows)
        let date = Date(timeIntervalSince1970: Double(now))
        XCTAssertEqual(groups.compactMap { $0.rows.first?.dayName(at: date, calendar: calendar) },
                       ["Today", "Yesterday", "Related · Today", "Related · Yesterday"])
    }

    @MainActor
    func testRefreshKeepsANewerRelatedResultBehindOlderLiteralMatches() async throws {
        let ordinary = (1...60).map { index in
            MailRow(accountId: "work", threadId: "t-\(index)", sender: "Maya", subject: "Pictures",
                    preview: "", at: Int64(100 - index), unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        let photo = MailRow(accountId: "work", threadId: "new", sender: "Theo", subject: "Photos",
                            preview: "", at: 200, unread: true, starred: false, count: 1,
                            hasAttachments: false, category: "", reason: "", folder: "inbox", related: true)
        for retain in [true, false] {
            let window = MailWindow(accountId: nil, view: .inbox, query: "is:related pictures", visible: 60,
                                    adding: nil, retaining: retain ? photo : nil, marked: retain ? [] : [photo])
            let page = try await window.load { request in
                let first = request.offset == 0
                return MailPage(rows: first ? ordinary : [photo], more: first, incomplete: false,
                                offline: false, version: 1)
            }
            XCTAssertEqual(page.rows, ordinary + [photo])
        }
    }

    func testRelatedOnlyChangesTheUnquotedSearchOperator() throws {
        let text = #"from:maya "is:related" subject:"trip details" flight receipts"#
        XCTAssertFalse(MailSearchFlags(text).contains(.related))
        let added = try XCTUnwrap(MailSearchFlags(text).toggling(.related))
        XCTAssertEqual(added, "is:related " + text)
        XCTAssertEqual(MailSearchFlags("IS:RELATED " + added).toggling(.related), text)
        XCTAssertEqual(MailSearchFlags(added).removingFlags, text)
    }

    func testSenderFilterPreservesQuotedTermsAndCompoundSearches() throws {
        let text = #"has:attachment  subject:"first from:Maya" is:starred after:2026-04-08"#
        let filters = MailSearchFlags(text)
        XCTAssertNil(filters.sender)
        let added = try XCTUnwrap(filters.withSender("  Maya Patel "))
        XCTAssertEqual(added, #"from:"Maya Patel" "# + text)
        XCTAssertEqual(MailSearchFlags(added).sender, "Maya Patel")
        XCTAssertEqual(MailSearchFlags(added).withSender("me@test.invalid"), "from:me@test.invalid " + text)
        XCTAssertEqual(MailSearchFlags(added).withSender(""), text)
        let repeated = MailSearchFlags(#"TO:me Sender:"Lena Ortiz" FROM:other is:unread"#)
        XCTAssertEqual(repeated.sender, "Lena Ortiz")
        XCTAssertEqual(repeated.withSender("Zoë"), "TO:me from:Zoë FROM:other is:unread")
        XCTAssertEqual(repeated.withSender(""), "TO:me FROM:other is:unread")
        XCTAssertEqual(MailSearchFlags(#"subject:"quarterly report"#).withSender("Patel"),
                       #"from:Patel subject:"quarterly report"#)
    }

    func testSenderFilterNeverCreatesExtraClausesOrTruncatesMailSearch() throws {
        let initial = MailSearchFlags("")
        XCTAssertNil(initial.withSender("   "))
        XCTAssertNil(initial.withSender("@@"))
        XCTAssertNil(initial.withSender("Maya\nfrom:ali"))
        XCTAssertNil(initial.withSender(#"Rina" is:unread"#))
        XCTAssertNil(initial.withSender("Rina\"\u{301} is:unread"))
        XCTAssertEqual(initial.withSender("Rina \u{301}is:unread"), "from:\"Rina \u{301}is:unread\" ")
        XCTAssertEqual(initial.withSender("Rina is:unread"), #"from:"Rina is:unread" "#)
        let limit = String(repeating: "é", count: 1021)
        XCTAssertEqual(initial.withSender(limit)?.utf8.count, 2048)
        XCTAssertNil(initial.withSender(limit + "x"))
        XCTAssertEqual(MailSearchFlags("sender:alice").withSender(""), "")
        XCTAssertEqual(MailSearchFlags("FROM:").withSender("佐藤"), "from:佐藤")
    }

    func testSearchButtonsKeepThePhraseAndTheMailboxFilters() throws {
        let original = #"subject:"Invoice from Maya" in:archive label:"is:starred project" café"#
        let query = MailSearchFlags(original)
        XCTAssertFalse(query.contains(.starred))
        let withFile = try XCTUnwrap(query.toggling(.files))
        let both = try XCTUnwrap(MailSearchFlags(withFile).toggling(.unread))
        XCTAssertEqual(both, "is:unread has:attachment " + original)
        let one = try XCTUnwrap(MailSearchFlags(both).toggling(.files))
        XCTAssertEqual(MailSearchFlags(one).toggling(.unread), original)
    }

    func testSearchButtonsClearDuplicatesAndRespectOperatorCase() {
        let input = MailSearchFlags(#"IS:unread has:attachments Has:attachment is:STARRED is:unread subject:"is:unread" is:starredness"#)
        XCTAssertTrue(input.contains(.unread))
        XCTAssertTrue(input.contains(.files))
        XCTAssertFalse(input.contains(.starred))
        XCTAssertEqual(input.toggling(.unread), #"has:attachments Has:attachment is:STARRED subject:"is:unread" is:starredness"#)
        XCTAssertEqual(input.toggling(.files), #"IS:unread is:STARRED is:unread subject:"is:unread" is:starredness"#)
        XCTAssertEqual(MailSearchFlags("is:unread\u{3000}is:unread  ").toggling(.unread), "")
    }

    func testFilterBeforeAnOpenQuoteLeavesItsContentsAlone() throws {
        let original = #"from:"Mai is:unread"#
        let parsed = MailSearchFlags(original)
        XCTAssertFalse(parsed.contains(.unread))
        let updated = try XCTUnwrap(parsed.toggling(.unread))
        XCTAssertEqual(updated, "is:unread " + original)
        XCTAssertEqual(MailSearchFlags(updated).toggling(.unread), original)
        XCTAssertEqual(MailSearchFlags("").toggling(.starred), "is:starred ")
    }

    func testRemovingFlagsPreservesWhitespaceInOtherTerms() throws {
        let original = "  from:ali  subject:\"a  b\"\tto: "
        let updated = try XCTUnwrap(MailSearchFlags(original).toggling(.files))
        XCTAssertEqual(MailSearchFlags(updated).removingFlags, original)
        XCTAssertEqual(MailSearchFlags("price  list   is:unread has:attachment").removingFlags, "price  list")
        XCTAssertEqual(MailSearchFlags("is:starred\tprice\t\tlist  has:attachments  ").removingFlags, "price\t\tlist")
    }

    func testFilterButtonsRespectUTF8LimitWithoutTruncatingText() {
        let fits = String(repeating: "é", count: 1019)
        XCTAssertEqual(MailSearchFlags(fits).toggling(.unread)?.utf8.count, 2048)
        XCTAssertNil(MailSearchFlags(fits + "a").toggling(.unread))
        XCTAssertEqual(MailSearchFlags("is:unread " + fits + "a").toggling(.unread), fits + "a")
    }

    private func input(_ query: String, account: String? = "work") -> SearchFilterInput? {
        SearchFilterInput(accountId: account, enabled: ["work", "other"], query: query)
    }

    func testSuggestionsRequireOneSelectedConsentingAccount() throws {
        XCTAssertNil(input("unread", account: nil))
        XCTAssertNil(input("unread", account: "disabled"))
        let source = try XCTUnwrap(input("unread"))
        XCTAssertNotEqual(source, input("unread", account: "other"))
        XCTAssertNotEqual(source, input("unread invoice"))
        XCTAssertNil(SearchFilterInput(accountId: source.accountId, enabled: [], query: source.text))
    }

    func testLiteralTermsAndExistingSyntaxStayUntouched() {
        for text in ["", "  ", "budget", "fromage", "starred:yes", "is:unread", "from:Maya unread",
                     "\"unread mail\"", "unread\nmail", "unread " + String(repeating: "界", count: 681)] {
            XCTAssertNil(input(text), text)
        }
    }

    func testCoreResponseProducesExactEditableQuery() throws {
        let source = try XCTUnwrap(input("Show unread starred mail from Zoë with attachments Q4 report"))
        let json = #"{"from":"Zoë","unread":true,"starred":true,"hasAttachment":true,"text":"Q4 report"}"#
        let filters = try JSONDecoder().decode(SearchFilterInput.Filters.self, from: Data(json.utf8))
        let query = try XCTUnwrap(source.translation(filters))
        XCTAssertEqual(query, "from:Zoë is:unread is:starred has:attachment Q4 report")
        XCTAssertNil(input(query))
    }

    func testSkipEmptyOrInvalidTranslationsWithoutDroppingTerms() throws {
        let source = try XCTUnwrap(input("unread"))
        func translated(_ words: String, sender: String? = nil, unread: Bool = true) -> String? {
            source.translation(.init(from: sender, unread: unread, starred: false, hasAttachment: false, text: words))
        }
        XCTAssertEqual(translated(""), "is:unread")
        XCTAssertNil(translated("from yesterday", unread: false))
        XCTAssertNil(translated("contract – revision"))
        XCTAssertNil(translated("invoice", sender: "Maya Chen"))
        XCTAssertNil(translated("invoice", sender: "!"))
        XCTAssertNil(translated("date:tomorrow"))
        let terms = Array(repeating: "x", count: 48).joined(separator: " ")
        XCTAssertNotNil(translated(terms))
        XCTAssertNil(translated(terms, sender: "maya@example.org"))
        let long = String(repeating: "é", count: 1019)
        XCTAssertEqual(translated(long)?.utf8.count, 2048)
        XCTAssertNil(translated(long + "x"))
    }
}

final class SnippetPickerSelectionTests: XCTestCase {
    private let snippets = (0..<100).map {
        ComposerSnippet(id: "snippet-\($0)", name: "Reply \($0)", text: "Saved response \($0)")
    }

    func testArrowSelectionUsesTheExactFilteredResultAndStopsAtBounds() {
        var picker = SnippetPickerState()
        picker.query = "  response  \n"
        let matches = picker.matches(in: snippets)
        XCTAssertEqual(matches.count, 100)
        for _ in 0..<80 { XCTAssertTrue(picker.move(1, among: snippets)) }
        XCTAssertEqual(picker.chosen(in: matches), snippets[80])
        for _ in 0..<30 { XCTAssertTrue(picker.move(1, among: snippets)) }
        XCTAssertEqual(picker.chosen(in: matches), snippets.last)
        for _ in 0..<110 { XCTAssertTrue(picker.move(-1, among: snippets)) }
        XCTAssertEqual(picker.chosen(in: matches), snippets.first)
    }

    func testImmediateSubmitAndArrowsUseCurrentNameMatchesBeforeBodyMatches() {
        let rows = [
            ComposerSnippet(id: "a", name: "Find a time", text: "What time works best for you?"),
            ComposerSnippet(id: "b", name: "Follow up", text: "Following up"),
            ComposerSnippet(id: "c", name: "Thank you", text: "Thanks for the update.")
        ]
        var picker = SnippetPickerState()
        XCTAssertEqual(picker.submission(from: rows), rows[0])
        picker.query = "fo"
        XCTAssertEqual(picker.submission(from: rows), rows[1])
        picker.query = "for"
        XCTAssertTrue(picker.move(1, among: rows))
        XCTAssertEqual(picker.submission(from: rows), rows[2])
        picker.query = "fo"
        XCTAssertEqual(picker.submission(from: rows), rows[2])
        picker.query = "no results"
        XCTAssertNil(picker.submission(from: rows))
        picker.query = "fo"
        XCTAssertEqual(picker.submission(from: rows), rows[1])
    }

    func testManualChoiceStaysVisibleUntilItStopsMatching() {
        var picker = SnippetPickerState()
        for _ in 0..<12 { XCTAssertTrue(picker.move(1, among: snippets)) }
        picker.query = "Reply 1"
        let matches = picker.matches(in: snippets)
        XCTAssertTrue(matches.contains(snippets[12]))
        XCTAssertEqual(picker.chosen(in: matches), snippets[12])
        XCTAssertTrue(picker.move(1, among: snippets))
        XCTAssertEqual(picker.chosen(in: matches), snippets[13])
        picker.query = ""
        XCTAssertEqual(picker.submission(from: snippets), snippets[13])
        picker.query = "Reply 80"
        XCTAssertEqual(picker.submission(from: snippets), snippets[80])
        picker.query = ""
        XCTAssertEqual(picker.chosen(in: picker.matches(in: snippets)), snippets.first)
    }

    func testEmptyResultsHaveNoSelectionAndWhitespaceRestoresTheLibrary() {
        var picker = SnippetPickerState()
        picker.query = "missing"
        let matches = picker.matches(in: snippets)
        XCTAssertTrue(matches.isEmpty)
        XCTAssertNil(picker.chosen(in: matches))
        XCTAssertFalse(picker.move(1, among: snippets))
        XCTAssertFalse(picker.move(-1, among: snippets))
        picker.query = " \n\t "
        XCTAssertEqual(picker.matches(in: snippets), snippets)
        XCTAssertEqual(picker.chosen(in: picker.matches(in: snippets)), snippets.first)
        XCTAssertNil(picker.chosen(in: []))
    }
}
