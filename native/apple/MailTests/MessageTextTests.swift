import SwiftUI
import XCTest
@testable import Spoke

final class MessageTextTests: XCTestCase {
    private let text = "📎 Plan [open](file:///private) <img>"

    func testDisplayRunsDoNotActivateMarkupOrReplaceWords() throws {
        let runs = [BodyRun(start: 0, length: 2, style: 16), BodyRun(start: 3, length: 4, style: 7)]
        let rendered = try XCTUnwrap(MessageText.formatted(text, runs))
        XCTAssertEqual(String(rendered.characters), text)
        XCTAssertEqual(rendered.runs.filter { $0.font != nil }.count, 2)
        XCTAssertTrue(rendered.runs.allSatisfy { $0.link == nil })
    }

    func testRejectsOutOfBoundsAndSurrogateSplits() {
        for (start, length, mask) in [(1,1,1), (0,1,2), (.max,1,4), (1,.max,8), (0,-1,16), (3,1,32)] {
            XCTAssertNil(MessageText.formatted(text,[BodyRun(start: start, length: length, style: mask)]))
        }
        let overlapping = [BodyRun(start: 2, length: 3, style: 1), BodyRun(start: 4, length: 3, style: 1)]
        XCTAssertNil(MessageText.formatted(text,overlapping))
        let long = String(repeating: "a", count: 1025)
        XCTAssertNil(MessageText.formatted(long, (0..<1025).map { BodyRun(start: $0, length: 1, style: 1) }))
    }
}
