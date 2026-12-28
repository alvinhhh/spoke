import XCTest
@testable import Spoke

final class SearchFilterTests: XCTestCase {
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
