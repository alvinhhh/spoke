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
    func testAReplyOnlyNeedsPagingWhenTheMessageItselfExceedsTheSpaceAboveTheEditor() {
        XCTAssertFalse(ReplyScroll.overflows(height: 420, limit: 0, padding: 24))
        XCTAssertFalse(ReplyScroll.overflows(height: 420, limit: 412, padding: 24))
        XCTAssertFalse(ReplyScroll.overflows(height: 420, limit: 395, padding: 24))
        XCTAssertTrue(ReplyScroll.overflows(height: 420, limit: 394, padding: 24))
        XCTAssertTrue(ReplyScroll.overflows(height: 420, limit: 395, padding: 16))
    }

    func testOpeningAndClosingHistoryKeepsThePagingInsetUntilTheThreadFits() {
        let collapsed = ReplyScroll.Fit(content: 386, viewport: 222)
        let expanded = ReplyScroll.Fit(content: 554, viewport: 222)
        XCTAssertTrue(collapsed.needsPaging(for: 554))
        XCTAssertTrue(expanded.needsPaging(for: 386))
        XCTAssertFalse(expanded.needsPaging(for: 233))
        XCTAssertFalse(expanded.needsPaging(for: nil))
        // A shrinking editor can make room for the new height in the same pass.
        XCTAssertFalse(ReplyScroll.Fit(content: 195, viewport: 222).needsPaging(for: 386))
        XCTAssertFalse(ReplyScroll.Fit(content: 386, viewport: 420).needsPaging(for: 386))
    }

    func testReadingAboveTheDraftPagesWithOverlapAndStopsBeforeBlankPadding() {
        func page(_ y: CGFloat, height: CGFloat = 200, total: CGFloat = 700) -> CGFloat? {
            ReplyScroll.next(height: total, viewport: CGRect(x: 0, y: y, width: 400, height: height), padding: 16)
        }
        XCTAssertEqual(page(0), 0.32)
        XCTAssertEqual(page(-8), 0.32)
        XCTAssertEqual(page(160), 0.64)
        XCTAssertEqual(page(400), 1)
        XCTAssertEqual(page(0, total: 240), 1)
        XCTAssertNil(page(484))
        XCTAssertNil(page(500))
        XCTAssertNil(page(505))
        XCTAssertNil(page(0, total: 150))
        XCTAssertNil(page(0, height: 0))
    }

    @MainActor func testAddressRowsBorrowSpaceFromTheOriginal() {
        for height: CGFloat in [506, 540, 620, 800, 1100] {
            for comparing in [false, true] {
                let folded = ConversationReply.editorHeight(in: height, comparing: comparing)
                let subject = ConversationReply.editorHeight(in: height, comparing: comparing, envelope: .subject)
                let copies = ConversationReply.editorHeight(in: height, comparing: comparing, envelope: .copies)
                XCTAssertGreaterThanOrEqual(subject, folded)
                XCTAssertGreaterThanOrEqual(copies, subject)
                XCTAssertGreaterThanOrEqual(height - copies, 172)
                XCTAssertGreaterThanOrEqual(copies, min(height - 172, 380))
            }
        }
    }

    @MainActor func testShortWindowKeepsBothTheMessageAndReplyInView() {
        for height: CGFloat in [506, 518, 540, 570, 640, 800, 1100, 1250] {
            let editor = ConversationReply.editorHeight(in: height, comparing: false)
            let comparing = ConversationReply.editorHeight(in: height, comparing: true)
            XCTAssertGreaterThanOrEqual(height - editor, 256)
            XCTAssertLessThanOrEqual(comparing, editor)
            XCTAssertGreaterThanOrEqual(comparing, height < 540 ? 250 : 284)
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
            InlineReplyLayout(expanded: expanded, leading: 240, originalSubject: subject, toggle: {})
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
