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
