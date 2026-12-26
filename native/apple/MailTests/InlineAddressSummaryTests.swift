import XCTest
@testable import Spoke

final class InlineAddressSummaryTests: XCTestCase {
    private let work = ComposerIdentity(
        accountId: "work", label: "Work", name: "Alex Chen", address: "alex@northwind.example")

    private func reply(
        to: String = "maya@paper.example", cc: String = "", bcc: String = "", subject: String = "Re: Quote"
    ) -> ComposeDraft {
        ComposeDraft(id: "d1", accountId: "work", threadId: "quote", to: to, cc: cc, bcc: bcc, subject: subject)
    }

    private func sharesLine(_ draft: ComposeDraft, _ sender: ComposerIdentity?) -> Bool {
        ReplyRecipients(draft).sharesLine(with: sender)
    }

    #if os(macOS)
    @MainActor func testShortWindowKeepsBothTheMessageAndReplyInView() {
        for height: CGFloat in [540, 570, 640, 800, 1100, 1250] {
            let editor = ConversationReply.editorHeight(in: height, comparing: false)
            let comparing = ConversationReply.editorHeight(in: height, comparing: true)
            XCTAssertGreaterThanOrEqual(height - editor, 256)
            XCTAssertLessThanOrEqual(comparing, editor)
            XCTAssertGreaterThanOrEqual(comparing, 284)
            XCTAssertLessThanOrEqual(editor, 550)
        }
    }
    #endif

    func testOnePersonAndAPlainSenderShareALine() {
        XCTAssertTrue(sharesLine(reply(), work))
        let named = reply(to: "Maya Patel <maya@paper.example>")
        XCTAssertTrue(sharesLine(named, work))
        XCTAssertEqual(ReplyRecipients(named).lines, [.init(title: "To", addresses: ["maya@paper.example"])])
    }

    func testOtherRecipientsKeepTheirOwnLine() {
        XCTAssertFalse(sharesLine(reply(to: "maya@paper.example, sam@paper.example"), work))
        XCTAssertFalse(sharesLine(reply(cc: "sam@paper.example"), work))
        XCTAssertFalse(sharesLine(reply(bcc: "sam@paper.example"), work))
        XCTAssertFalse(sharesLine(reply(to: "", cc: "maya@paper.example"), work))
        XCTAssertFalse(sharesLine(reply(to: "", bcc: "maya@paper.example"), work))
        XCTAssertFalse(sharesLine(reply(to: ""), work))
        XCTAssertFalse(sharesLine(reply(to: "maya@"), work))
        XCTAssertFalse(sharesLine(reply(subject: " "), work))
    }

    func testUnusualSendersKeepTheirOwnLine() {
        XCTAssertFalse(sharesLine(reply(), nil))
        var through = work
        through.label = "team@northwind.example"
        XCTAssertFalse(sharesLine(reply(), through))
        var broken = work
        broken.address = "alex"
        XCTAssertFalse(sharesLine(reply(), broken))
    }

    func testOriginalIsInViewOnlyOnceReadAndWhileTheReplySharesTheWindow() {
        func layout(expanded: Bool, subject: String?) -> InlineReplyLayout {
            InlineReplyLayout(expanded: expanded, leading: 240, senderLeading: 90, originalSubject: subject, toggle: {})
        }
        XCTAssertTrue(layout(expanded: false, subject: "Quote").showsOriginal)
        var scrolled = layout(expanded: false, subject: "Quote")
        scrolled.headerVisible = false
        XCTAssertFalse(scrolled.showsOriginal)
        XCTAssertTrue(scrolled.canFold(reply(subject: "Re: Quote")))
        XCTAssertFalse(layout(expanded: true, subject: "Quote").showsOriginal)
        XCTAssertFalse(layout(expanded: false, subject: nil).showsOriginal)
        XCTAssertFalse(layout(expanded: false, subject: "Quote").canFold(reply(subject: "Another subject")))
    }
}
