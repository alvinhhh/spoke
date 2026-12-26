import Foundation
import XCTest
@testable import Spoke

/// These tests never open an address or touch the clipboard.
final class MessageLinksTests: XCTestCase {
    private let brief = "https://press.example.com/print/brief?set=2#proofs"

    private func message(_ body: String, links: [MessageLink]?, id: String = "m", account: String = "work",
                         thread: String = "t", revision: String = "1", labels: [String] = [],
                         folder: String = "inbox") -> MailMessage {
        MailMessage(id: id, accountId: account, threadId: thread, internetId: "", inReplyTo: "", references: [],
                    from: "maya@example.com", senderName: "Maya", subject: "Proofs", body: body, revision: revision,
                    to: [], cc: [], at: 0, attachments: [], labels: labels, unread: false, starred: false,
                    webLinks: links, folder: folder)
    }

    private func link(_ url: String, host: String = "press.example.com", in body: String) -> MessageLink {
        let range = (body as NSString).range(of: url, options: .literal)
        return MessageLink(start: range.location, length: range.length, host: host, url: url)
    }

    private func accepts(_ url: String, host: String = "press.example.com") -> Bool {
        let body = "See " + url + " today"
        return !LinkDestination.all(in: message(body, links: [link(url, host: host, in: body)])).isEmpty
    }

    func testScreenReaderCanDistinguishTwoDestinationsAtTheSameHost() throws {
        let second = "https://press.example.com/preview"
        let body = brief + " " + second
        let review = try XCTUnwrap(LinkReview(message(body, links: [link(brief, in: body), link(second, in: body)])))
        XCTAssertEqual(review.destinations.map { review.spokenTarget($0) },
                       ["1 of 2, press.example.com", "2 of 2, press.example.com"])
    }

    func testMissingLinksDecodeAsNone() throws {
        func decode(_ extra: String) throws -> MailMessage {
            try JSONDecoder().decode(MailMessage.self, from: Data("""
            {"id":"m","accountId":"work","threadId":"t","internetId":"","inReplyTo":"","references":[],
             "from":"maya@example.com","senderName":"Maya","subject":"Proofs","body":"See \(brief)","revision":"1",
             "to":[],"cc":[],"at":1,"attachments":[],"labels":[],"unread":false,"starred":false,"folder":"inbox"\(extra)}
            """.utf8))
        }
        let plain = try decode("")
        XCTAssertNil(plain.webLinks)
        // An address in the text alone never becomes a destination.
        XCTAssertTrue(LinkDestination.all(in: plain).isEmpty)
        XCTAssertNil(LinkReview(plain))

        let linked = try decode(#","webLinks":[{"start":4,"length":\#(brief.utf16.count),"host":"press.example.com","url":"\#(brief)"}]"#)
        XCTAssertEqual(LinkDestination.all(in: linked).map(\.address), [brief])
    }

    func testExactAddressSurvivesAfterEmojiAndLeadingSpace() throws {
        let body = "\n  👩🏽‍🎨 Café proofs: \(brief)\n"
        let found = LinkDestination.all(in: message(body, links: [link(brief, in: body)]))
        let destination = try XCTUnwrap(found.first)
        XCTAssertEqual(found.count, 1)
        XCTAssertEqual(destination.host, "press.example.com")
        XCTAssertEqual(destination.address, brief)
        XCTAssertEqual(destination.url.absoluteString, brief)
    }

    func testAddressIsNotNormalized() {
        XCTAssertTrue(accepts("https://press.example.com"))
        XCTAssertTrue(accepts("https://Press.Example.com/A/../b?q=%2F&x=1#"))
        XCTAssertTrue(accepts("https://xn--bcher-kva.example/", host: "xn--bcher-kva.example"))
        XCTAssertTrue(accepts("https://press.example.com/@maya:2"))
    }

    func testUnexpectedDestinationsAreRejected() {
        for url in [
            "http://press.example.com/", "HTTPS://press.example.com/", "javascript:alert(1)",
            "https://press.example.com@other.example/", "https://maya@press.example.com/",
            "https://maya:pw@press.example.com/", "https://press.example.com:443/", "https://press.example.com:/",
            "https://press.example.com\\@other.example/", "https://press.example.com/a\\b",
            "https://press.example.com./", "https://press.example.com.other.example/",
            "https://press.example.com%2eother.example/", "https://press.example.com/caf\u{E9}",
            "https://press.example.com/a b", "https://press.example.com/\u{7}", "https:///press.example.com/",
        ] {
            XCTAssertFalse(accepts(url), url)
        }
    }

    func testHostMustBeALowercasePublicName() {
        for host in ["localhost", "127.0.0.1", "[::1]", "0x7f.0.0.0x1", "press..example", ".example.com", "example.com.",
                     "-press.example.com", "press-.example.com", "pr\u{E4}ss.example.com", "Press.example.com",
                     String(repeating: "a", count: 64) + ".example.com"] {
            XCTAssertFalse(accepts("https://" + host + "/", host: host), host)
        }
    }

    func testLengthLimit() {
        let base = "https://press.example.com/"
        XCTAssertTrue(accepts(base + String(repeating: "a", count: 2048 - base.count)))
        XCTAssertFalse(accepts(base + String(repeating: "a", count: 2049 - base.count)))
    }

    func testRangeMustCoverTheExactText() {
        let body = "See \(brief) today"
        let length = brief.utf16.count
        for (start, count) in [(3, length), (5, length), (4, length - 1), (4, length + 1), (-1, length), (4, -1), (4, 0),
                               (body.utf16.count, length), (Int.max, length), (4, Int.max), (Int.min, Int.min)] {
            let wrong = MessageLink(start: start, length: count, host: "press.example.com", url: brief)
            XCTAssertTrue(LinkDestination.all(in: message(body, links: [wrong])).isEmpty, "\(start), \(count)")
        }
    }

    func testEquivalentCharactersAreNotAnExactMatch() {
        // The Kelvin sign equals K under String comparison.
        let url = "https://press.example.com/K"
        let body = "https://press.example.com/\u{212A}"
        XCTAssertEqual(url, body)
        let match = MessageLink(start: 0, length: url.utf16.count, host: "press.example.com", url: url)
        XCTAssertTrue(LinkDestination.all(in: message(body, links: [match])).isEmpty)
    }

    func testListKeepsTextOrderAndDropsRepeats() {
        let other = "https://studio.example.com/agenda"
        let body = "\(brief) \(other) \(brief)"
        let first = link(brief, in: body)
        let second = link(other, host: "studio.example.com", in: body)
        let again = MessageLink(start: body.utf16.count - brief.utf16.count, length: brief.utf16.count,
                                host: "press.example.com", url: brief)
        XCTAssertEqual(LinkDestination.all(in: message(body, links: [first, second, again])).map(\.address), [brief, other])
        XCTAssertEqual(LinkDestination.all(in: message(body, links: [second, first])).map(\.address), [other])
    }

    func testListLimit() {
        let urls = (10 ..< 43).map { "https://press.example.com/\($0)" }
        let body = urls.joined(separator: "\n")
        let links = urls.map { link($0, in: body) }
        XCTAssertEqual(LinkDestination.all(in: message(body, links: Array(links.prefix(32)))).count, 32)
        XCTAssertTrue(LinkDestination.all(in: message(body, links: links)).isEmpty)
    }

    func testDraftsAndMissingBodiesOfferNoLinks() {
        let links = [link(brief, in: brief)]
        XCTAssertNotNil(LinkReview(message(brief, links: links)))
        XCTAssertNil(LinkReview(message(brief, links: [])))
        XCTAssertNil(LinkReview(message(brief, links: links, folder: "drafts")))
        XCTAssertNil(LinkReview(message(brief, links: links, labels: ["spoke:body-unavailable"])))
    }

    func testActionNamesTheDomainOrTheCount() {
        let other = "https://studio.example.com/agenda"
        let body = "\(brief) \(other)"
        let all = LinkDestination.all(in: message(body, links: [
            link(brief, in: body), link(other, host: "studio.example.com", in: body),
        ]))
        XCTAssertEqual(LinkReview.label(for: Array(all.prefix(1))), "press.example.com")
        XCTAssertEqual(LinkReview.label(for: all), "Review 2 links")
    }

    func testActionNeedsTheReviewedMessage() throws {
        let links = [link(brief, in: brief)]
        let shown = message(brief, links: links)
        let review = try XCTUnwrap(LinkReview(shown))
        let destination = try XCTUnwrap(review.destinations.first)
        let key = MailKey(accountId: "work", threadId: "t")
        XCTAssertEqual(review.confirmed(destination, in: [shown], selection: key), destination)

        XCTAssertNil(review.confirmed(destination, in: [], selection: key))
        XCTAssertNil(review.confirmed(destination, in: [shown], selection: nil))
        XCTAssertNil(review.confirmed(destination, in: [shown], selection: .init(accountId: "personal", threadId: "t")))
        for changed in [
            message(brief, links: links, id: "other"), message(brief, links: links, account: "personal"),
            message(brief, links: links, thread: "other"), message(brief, links: links, revision: "2"),
            message(brief + " ", links: links), message(brief, links: nil),
        ] {
            XCTAssertNil(review.confirmed(destination, in: [changed], selection: key))
        }
    }

    func testActionNeedsAReviewedDestination() throws {
        let other = "https://studio.example.com/agenda"
        let body = "\(brief) \(other)"
        let first = link(brief, in: body)
        let second = link(other, host: "studio.example.com", in: body)
        let review = try XCTUnwrap(LinkReview(message(body, links: [first])))
        let current = message(body, links: [first, second])
        let added = try XCTUnwrap(LinkDestination.all(in: current).last)
        XCTAssertNil(review.confirmed(added, in: [current], selection: .init(accountId: "work", threadId: "t")))
    }

    func testDescriptionsHideAddresses() throws {
        let source = link(brief, in: brief)
        let review = try XCTUnwrap(LinkReview(message(brief, links: [source])))
        for value in [source, review.destinations[0], review.source, review] as [Any] {
            var dumped = ""
            dump(value, to: &dumped)
            for text in [String(describing: value), String(reflecting: value), dumped] {
                XCTAssertFalse(text.contains("press"), "An address was printed")
            }
        }
    }
}
