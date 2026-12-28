#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class MailPromptTests: XCTestCase {
    func testChoiceUsesPresentedRevisionBeforeDismissing() async {
        for role in [ButtonRole.cancel, .destructive] {
            var selection: Int? = 17
            var revisions: [Int?] = []
            var closes = 0
            let choice = MailPromptAction("Draft", role: role) { revisions.append(selection) }
            choice.perform { selection = nil; closes += 1 }
            XCTAssertEqual(revisions, [17])
            XCTAssertNil(selection)
            XCTAssertEqual(closes, 1)
        }
    }

    func testShortConfirmationFitsAndLongMessagesStayBounded() async {
        let choices = Group {
            MailPromptAction("Keep draft", role: .cancel) {}
            MailPromptAction("Discard draft", role: .destructive) {}
        }
        let small = NSHostingView(rootView: PromptPanel(
            title: "Discard this draft?", message: EmptyView(), actions: choices
        )).fittingSize
        let large = NSHostingView(rootView: PromptPanel(
            title: "Discard this draft?", message: Text(String(repeating: "Line\n", count: 90)), actions: choices
        )).fittingSize
        XCTAssertEqual(small.width, 390, accuracy: 1)
        XCTAssertLessThan(small.height, 160)
        XCTAssertEqual(large.width, small.width, accuracy: 1)
        XCTAssertGreaterThan(large.height, small.height)
        XCTAssertLessThan(large.height, 420)
    }
}
#endif
