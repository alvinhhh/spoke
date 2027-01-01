import AppKit
import XCTest
@testable import Spoke

/// These tests never open an address or touch the clipboard.
final class MessageLinksTests: XCTestCase {
    private let brief = "https://press.example.com/print/brief?set=2#proofs"

    private func message(_ body: String, links: [MessageLink]?, id: String = "m", account: String = "work",
                         thread: String = "t", revision: String = "1", labels: [String] = [],
                         folder: String = "inbox", runs: [BodyRun]? = nil) -> MailMessage {
        MailMessage(id: id, accountId: account, threadId: thread, internetId: "", inReplyTo: "", references: [],
                    from: "maya@example.com", senderName: "Maya", subject: "Proofs", body: body, revision: revision,
                    to: [], cc: [], at: 0, attachments: [], labels: labels, unread: false, starred: false,
                    bodyRuns: runs, webLinks: links, folder: folder)
    }

    private func link(_ url: String, host: String = "press.example.com", in body: String) -> MessageLink {
        let range = (body as NSString).range(of: url, options: .literal)
        return MessageLink(start: range.location, length: range.length, host: host, url: url)
    }

    private func accepts(_ url: String, host: String = "press.example.com") -> Bool {
        let body = "See " + url + " today"
        return !LinkDestination.all(in: message(body, links: [link(url, host: host, in: body)])).isEmpty
    }

    func testAnHTMLOnlyLinkIsBoundToItsSlotAndExactMessageVersion() throws {
        var receipt = message("See attached receipt.", links: nil)
        receipt.readerHtml = #"<a data-spoke-link="7"><strong>View receipt</strong></a>"#
        receipt.contentVersion = "first"
        receipt.formattedLinks = [FormattedLink(slot: 7, host: "press.example.com", url: brief)]
        let review = try XCTUnwrap(LinkReview(receipt))
        let destination = try XCTUnwrap(review.destinations.first)
        XCTAssertEqual(destination.formattedSlot, 7)
        XCTAssertTrue(destination.occurrences.isEmpty)
        XCTAssertEqual(review.destination(for: review.identifier(for: destination)), destination)
        let key = MailKey(accountId: receipt.accountId, threadId: receipt.threadId)
        XCTAssertEqual(review.confirmed(destination, in: [receipt], selection: key), destination)
        receipt.contentVersion = "replacement"
        XCTAssertNil(review.confirmed(destination, in: [receipt], selection: key))
        receipt.contentVersion = "first"
        receipt.formattedLinks = [FormattedLink(slot: 7, host: "press.example.com", url: "https://press.example.com/changed")]
        XCTAssertNil(review.confirmed(destination, in: [receipt], selection: key))
        receipt.readerHtml = nil
        XCTAssertNil(LinkReview(receipt))
    }

    func testFormattedLinkReviewRejectsAmbiguousSlotsAndKeepsRealTextRanges() throws {
        var receipt = message(brief, links: [link(brief, in: brief)])
        receipt.readerHtml = #"<a data-spoke-link="4">Review</a>"#
        receipt.contentVersion = "first"
        let target = FormattedLink(slot: 4, host: "press.example.com", url: brief)
        receipt.formattedLinks = [target]
        let combined = LinkDestination.all(in: receipt)
        XCTAssertEqual(combined.count, 1)
        XCTAssertEqual(combined.first?.formattedSlot, 4)
        XCTAssertEqual(combined.first?.occurrences, [0])
        for links in [[target, target], [FormattedLink(slot: 4, host: "other.example.org", url: brief)],
                      [FormattedLink(slot: 0, host: "press.example.com", url: brief)],
                      [FormattedLink(slot: 4, host: "press.example.com", url: "https://a@press.example.com/b")]] {
            receipt.formattedLinks = links
            let plain = LinkDestination.all(in: receipt)
            XCTAssertEqual(plain.count, 1)
            XCTAssertEqual(plain.first?.occurrences, [0])
            XCTAssertNil(plain.first?.formattedSlot)
        }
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

    func testRepeatedAddressesShareReviewButHaveIndependentPressTargets() throws {
        let body = "📎 \(brief) \(proof)\n🖼️ \(brief) \(proof)"
        var first = link(brief, in: body), second = link(proof, in: body)
        let laterFirst = (body as NSString).range(of: brief, options: .backwards).location
        let laterSecond = (body as NSString).range(of: proof, options: .backwards).location
        first.repeats = [laterFirst]
        second.repeats = [laterSecond]
        let raw = try JSONEncoder().encode([first, second])
        let record = message(body, links: try JSONDecoder().decode([MessageLink].self, from: raw))
        let review = try XCTUnwrap(LinkReview(record))
        XCTAssertEqual(review.destinations.map(\.address), [brief, proof])
        let text = render(record, review: review)
        var ids = Set<String>()
        for (index, position) in [(0, first.start), (1, second.start), (0, laterFirst), (1, laterSecond)] {
            let id = try XCTUnwrap(text.attribute(.reviewedLink, at: position, effectiveRange: nil) as? String)
            XCTAssertTrue(ids.insert(id).inserted)
            XCTAssertEqual(review.destination(for: id), review.destinations[index])
        }
        let chosen = review.destinations[1]
        let selection = MailKey(accountId: "work", threadId: "t")
        XCTAssertNotNil(review.confirmed(chosen, in: [record], selection: selection))
        second.repeats = nil
        XCTAssertNil(review.confirmed(chosen, in: [message(body, links: [first, second])], selection: selection))
    }

    func testBadRepeatedOffsetsCannotMarkAnotherAddress() {
        let body = "\(brief)\n\(proof)\n\(brief)\n\(brief)"
        var first = link(brief, in: body)
        let second = link(proof, in: body)
        let end = body.utf16.count - first.length
        for offsets in [[-1], [Int.max], [Int.min], [0], [second.start], [end + 1], [end, end],
                        [end, end - first.length - 1]] {
            first.repeats = offsets
            XCTAssertNil(LinkReview(message(body, links: [first, second])))
        }
        // A nested URL could match exactly inside the longer address. It may not take over its mark.
        let nested = "https://press.example.com/go?next=" + brief
        let text = "\(brief)\n\(nested)"
        first.repeats = [text.utf16.count - first.length]
        XCTAssertNil(LinkReview(message(text, links: [first, link(nested, in: text)])))
    }

    func testAnAddressCannotBeReviewedAsAPrefixOrSuffix() {
        for more in ["7", "..", "/other", "%20more", "&x=1", "🚀"] {
            let text = brief + " " + brief + more
            var entry = link(brief, in: text)
            entry.repeats = [brief.utf16.count + 1]
            XCTAssertNil(LinkReview(message(text, links: [entry])))
        }
        for text in ["prefix" + brief, "<" + brief, brief + "/other"] {
            XCTAssertNil(LinkReview(message(text, links: [link(brief, in: text)])))
        }
        for text in ["(" + brief + ").", "<" + brief + ">", "[" + brief + "]", "'" + brief + "'"] {
            XCTAssertNotNil(LinkReview(message(text, links: [link(brief, in: text)])))
        }
    }

    func testMaximumRepeatCountIsSharedByAllLinks() {
        let body = String(repeating: brief + " " + proof + "\n", count: 18)
        let step = brief.utf16.count + proof.utf16.count + 2
        var first = link(brief, in: body), second = link(proof, in: body)
        first.repeats = (1 ... 16).map { $0 * step }
        second.repeats = (1 ... 16).map { $0 * step + first.length + 1 }
        XCTAssertEqual(LinkReview(message(body, links: [first, second]))?.destinations.count, 2)
        first.repeats?.append(17 * step)
        XCTAssertNil(LinkReview(message(body, links: [first, second])))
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

    // MARK: Links in the text

    private let proof = "https://press.example.com/preview?set=2"

    /// Sam Rivera sends two addresses at the same host.
    private func twoLinks(revision: String = "1", runs: [BodyRun]? = nil) -> MailMessage {
        let body = "Hi, Sam Rivera here.\nPrint: \(brief)\nScreen 👩🏽‍🎨: \(proof)\nThanks"
        return message(body, links: [link(brief, in: body), link(proof, in: body)], revision: revision, runs: runs)
    }

    private func range(of text: String, in record: MailMessage) -> NSRange {
        (record.body as NSString).range(of: text, options: .literal)
    }

    private func content(_ record: MailMessage, hit: NSRange? = nil) -> LinkedText.Content {
        .init(source: .init(record), destinations: LinkDestination.all(in: record), runs: record.bodyRuns ?? [],
              searchHit: hit)
    }

    private func render(_ record: MailMessage, review: LinkReview, hit: NSRange? = nil) -> NSAttributedString {
        LinkedText.render(content(record, hit: hit), review: review, regular: .systemFont(ofSize: 15),
                          heading: .preferredFont(forTextStyle: .headline))
    }

    func testChosenLinkIsReviewedAlone() throws {
        let record = twoLinks()
        let all = try XCTUnwrap(LinkReview(record))
        XCTAssertEqual(all.destinations.map(\.address), [brief, proof])
        XCTAssertEqual(all.destinations.map { all.ordinal($0) }, ["1 of 2", "2 of 2"])
        let chosen = try XCTUnwrap(all.destination(for: all.identifier(for: all.destinations[1])))
        let review = try XCTUnwrap(all.only(chosen))
        XCTAssertEqual(review.destinations.map(\.address), [proof])
        XCTAssertEqual(review.ordinal(chosen), "2 of 2")
        XCTAssertEqual(review.spokenTarget(chosen), "2 of 2, " + chosen.host)
        XCTAssertNil(review.ordinal(all.destinations[0]))
        XCTAssertEqual(review.only(chosen)?.ordinal(chosen), "2 of 2")
        XCTAssertNotEqual(review.id, all.id)

        let key = MailKey(accountId: "work", threadId: "t")
        XCTAssertEqual(review.confirmed(chosen, in: [record], selection: key), chosen)
        XCTAssertNil(review.confirmed(all.destinations[0], in: [record], selection: key))
        XCTAssertNil(review.confirmed(chosen, in: [twoLinks(revision: "2")], selection: key))
        XCTAssertNil(review.only(all.destinations[0]))
        // The overview still lists both.
        XCTAssertEqual(LinkReview.label(for: all.destinations), "Review 2 links")
    }

    func testMarksCoverTheExactTextAndNeverCarryTheAddress() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let text = render(record, review: review)
        XCTAssertEqual(text.string, record.body)
        var marked = [NSRange](), underlined = [NSRange]()
        let whole = NSRange(location: 0, length: text.length)
        text.enumerateAttribute(.reviewedLink, in: whole) { value, range, _ in
            guard let value = value as? String else { return }
            marked.append(range)
            XCTAssertNil(URL(string: value)?.scheme)
            XCTAssertFalse(value.contains("press"))
        }
        text.enumerateAttribute(.underlineStyle, in: whole) { value, range, _ in
            if value != nil { underlined.append(range) }
        }
        text.enumerateAttribute(.link, in: whole) { value, _, _ in XCTAssertNil(value) }
        XCTAssertEqual(marked, [range(of: brief, in: record), range(of: proof, in: record)])
        XCTAssertEqual(underlined, marked)
    }

    func testMarksKeepStylesAndTheSearchHighlight() throws {
        let first = range(of: brief, in: twoLinks())
        let bold = NSRange(location: first.location - 4, length: 10)
        let record = twoLinks(runs: [BodyRun(start: bold.location, length: bold.length, style: 1)])
        let hit = NSRange(location: first.location + 8, length: 5)
        let text = render(record, review: try XCTUnwrap(LinkReview(record)), hit: hit)
        for index in [bold.location, first.location] {
            let font = try XCTUnwrap(text.attribute(.font, at: index, effectiveRange: nil) as? NSFont)
            XCTAssertTrue(font.fontDescriptor.symbolicTraits.contains(.bold))
        }
        let after = try XCTUnwrap(text.attribute(.font, at: NSMaxRange(bold), effectiveRange: nil) as? NSFont)
        XCTAssertFalse(after.fontDescriptor.symbolicTraits.contains(.bold))
        XCTAssertNotNil(text.attribute(.backgroundColor, at: hit.location, effectiveRange: nil))
        XCTAssertNotNil(text.attribute(.reviewedLink, at: hit.location, effectiveRange: nil))
        XCTAssertNil(text.attribute(.backgroundColor, at: NSMaxRange(hit), effectiveRange: nil))
    }

    @MainActor func testOldMarksDoNothing() throws {
        var chosen = [String]()
        func show(_ record: MailMessage) -> LinkedText {
            LinkedText(record: record, content: content(record)) { chosen.append($0.source.revision + " " + $1.address) }
        }
        let coordinator = LinkedText.Coordinator()
        let first = try XCTUnwrap(coordinator.update(show(twoLinks())))
        let old = first.identifier(for: first.destinations[1])
        // An unrelated refresh keeps the marks, and so the selection.
        XCTAssertNil(coordinator.update(show(twoLinks())))
        coordinator.activate(old)
        XCTAssertEqual(chosen, ["1 " + proof])

        let second = try XCTUnwrap(coordinator.update(show(twoLinks(revision: "2"))))
        let current = second.identifier(for: second.destinations[0])
        for identifier in [old, "", proof, second.id.uuidString, current + "0"] { coordinator.activate(identifier) }
        XCTAssertEqual(chosen.count, 1)
        coordinator.activate(current)
        XCTAssertEqual(chosen, ["1 " + proof, "2 " + brief])
        coordinator.reset()
        coordinator.activate(current)
        XCTAssertEqual(chosen.count, 2)
    }

    /// A message body in a window that stays off the screen.
    @MainActor private final class Reader {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 600, height: 300), styleMask: [.titled],
                              backing: .buffered, defer: false)
        let view = LinkedTextView.reader()
        var chosen = [String]()

        init(_ text: NSAttributedString) {
            window.isReleasedWhenClosed = false
            view.frame = NSRect(x: 0, y: 0, width: 600, height: 300)
            window.contentView?.addSubview(view)
            view.replaceMessage(text)
            view.activate = { [weak self] in self?.chosen.append($0) }
        }

        /// The middle of the third character.
        func point(in range: NSRange) throws -> NSPoint {
            let layout = try XCTUnwrap(view.layoutManager), container = try XCTUnwrap(view.textContainer)
            layout.ensureLayout(for: container)
            let glyphs = layout.glyphRange(forCharacterRange: NSRange(location: range.location + 2, length: 1),
                                           actualCharacterRange: nil)
            let box = layout.boundingRect(forGlyphRange: glyphs, in: container)
            return NSPoint(x: box.midX, y: box.midY)
        }

        func event(_ type: NSEvent.EventType, at point: NSPoint) throws -> NSEvent {
            let origin = view.textContainerOrigin
            let place = view.convert(NSPoint(x: point.x + origin.x, y: point.y + origin.y), to: nil)
            return try XCTUnwrap(NSEvent.mouseEvent(with: type, location: place, modifierFlags: [], timestamp: 0,
                                                    windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                                    clickCount: 1, pressure: 1))
        }

        func pressLink(_ point: NSPoint, release end: NSPoint? = nil, during change: (() -> Void)? = nil) throws {
            window.makeFirstResponder(view)
            view.mouseDown(with: try event(.leftMouseDown, at: point))
            change?()
            view.mouseUp(with: try event(.leftMouseUp, at: end ?? point))
        }

        // Non-link clicks still use NSTextView's native selection loop.
        func click(_ point: NSPoint) throws {
            NSApplication.shared.postEvent(try event(.leftMouseUp, at: point), atStart: true)
            window.makeFirstResponder(view)
            view.mouseDown(with: try event(.leftMouseDown, at: point))
        }
    }

    @MainActor func testPlainTextKeepsSelectionOnlyForTheSameMessage() throws {
        let body = "Re: 📬 See " + brief
        let view = LinkedTextView.reader()
        let coordinator = PlainMessageText.Coordinator()
        let source = LinkReview.Source(message(body, links: nil))
        coordinator.show(source, in: view)
        XCTAssertEqual(view.string, body)
        XCTAssertFalse(view.isEditable)
        XCTAssertTrue(view.isSelectable)
        XCTAssertFalse(view.isAutomaticLinkDetectionEnabled)
        XCTAssertFalse(view.isAutomaticDataDetectionEnabled)
        let address = (body as NSString).range(of: brief)
        let storage = try XCTUnwrap(view.textStorage)
        XCTAssertNil(storage.attribute(.link, at: address.location, effectiveRange: nil))
        XCTAssertNil(view.activate)
        view.setSelectedRange(address)
        coordinator.show(source, in: view)
        XCTAssertEqual(view.selectedRange(), address)
        for other in [message(body, links: nil, account: "home"),
                      message(body, links: nil, thread: "another"),
                      message(body, links: nil, id: "other"),
                      message(body, links: nil, revision: "2")] {
            coordinator.show(source, in: view)
            view.setSelectedRange(address)
            coordinator.show(.init(other), in: view)
            XCTAssertEqual(view.selectedRange(), NSRange(location: 0, length: 0))
            XCTAssertEqual(view.string, body)
        }
    }

    @MainActor func testPlainReaderRemeasuresAfterChangingBodyOrWidth() throws {
        let view = LinkedTextView.reader()
        let coordinator = PlainMessageText.Coordinator()
        let body = String(repeating: "Please check the revised print quote. ", count: 60)
        coordinator.show(.init(message(body, links: nil)), in: view)
        let narrow = try XCTUnwrap(view.measureMessage(width: 320))
        let wide = try XCTUnwrap(view.measureMessage(width: 610))
        XCTAssertGreaterThan(narrow.height, wide.height)
        XCTAssertEqual(view.measureMessage(width: 320), narrow)
        coordinator.show(.init(message("Approved.", links: nil)), in: view)
        XCTAssertLessThan(try XCTUnwrap(view.measureMessage(width: 320)).height, wide.height)
        XCTAssertEqual(view.string, "Approved.")
    }

    @MainActor func testNewReaderKeepsFirstLayoutAndTracksItsFinalWidth() throws {
        let view = LinkedTextView.reader()
        let container = try XCTUnwrap(view.textContainer)
        let layout = try XCTUnwrap(view.layoutManager)
        let text = String(repeating: "An update on the print run 📬. ", count: 40)
        view.replaceMessage(LinkedText.baseText(text, regular: .systemFont(ofSize: 15)))
        let narrow = try XCTUnwrap(view.measureMessage(width: 280))
        XCTAssertEqual(container.size.width, narrow.width)
        let wide = try XCTUnwrap(view.measureMessage(width: 620))
        XCTAssertGreaterThan(narrow.height, wide.height)
        // SwiftUI can pick an earlier proposal after probing a second width.
        XCTAssertEqual(view.measureMessage(width: 280), narrow)
        view.frame = NSRect(origin: .zero, size: narrow)
        XCTAssertEqual(container.size.width, narrow.width)
        layout.ensureLayout(for: container)
        XCTAssertEqual(ceil(layout.usedRect(for: container).height), narrow.height)
        let selection = (text as NSString).range(of: "run 📬")
        view.setSelectedRange(selection)
        let original = container.size
        _ = try XCTUnwrap(view.measureMessage(width: 480))
        XCTAssertEqual(container.size, original)
        view.frame.size = wide
        XCTAssertEqual(container.size.width, wide.width)
        layout.ensureLayout(for: container)
        XCTAssertEqual(ceil(layout.usedRect(for: container).height), wide.height)
        XCTAssertEqual(view.selectedRange(), selection)
    }

    @MainActor func testLinkLayoutProbesKeepSelectionAndHitTestingAtActualWidth() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let view = reader.view
        let container = try XCTUnwrap(view.textContainer)
        let link = range(of: proof, in: record)
        let target = try reader.point(in: link)
        let original = container.size
        let frame = view.frame
        let selected = range(of: "Sam Rivera", in: record)
        view.setSelectedRange(selected)
        for width: CGFloat? in [nil, 0, -1, .nan, .infinity] {
            XCTAssertNil(view.measureMessage(width: width))
        }
        let narrow = try XCTUnwrap(view.measureMessage(width: 120))
        let wide = try XCTUnwrap(view.measureMessage(width: 560))
        XCTAssertGreaterThan(narrow.height, wide.height)
        XCTAssertEqual(view.measureMessage(width: 120), narrow)
        XCTAssertEqual(view.measureMessage(width: 560), wide)
        XCTAssertEqual(container.size, original)
        XCTAssertEqual(view.frame, frame)
        XCTAssertEqual(view.selectedRange(), selected)
        try reader.pressLink(target)
        XCTAssertEqual(reader.chosen, [review.identifier(at: link.location)])
    }

    @MainActor func testReplacingMessageInvalidatesBothWidthsEvenWhenOnlyFontChanges() throws {
        let reader = Reader(NSAttributedString(string: ""))
        defer { reader.window.close() }
        let view = reader.view
        let text = String(repeating: "Line of type ", count: 12)
        view.replaceMessage(NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 12)]))
        let small = try [160, 400].map { try XCTUnwrap(view.measureMessage(width: CGFloat($0))) }
        view.replaceMessage(NSAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 24)]))
        for size in small {
            XCTAssertGreaterThan(try XCTUnwrap(view.measureMessage(width: size.width)).height, size.height)
        }
    }

    @MainActor func testPressAndReleaseMustBeOnTheSameCopy() throws {
        let body = brief + "\n" + brief
        var entry = link(brief, in: body)
        entry.repeats = [entry.length + 1]
        let record = message(body, links: [entry])
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let first = try reader.point(in: range(of: brief, in: record))
        let last = try reader.point(in: (body as NSString).range(of: brief, options: .backwards))
        XCTAssertTrue(reader.view.acceptsFirstMouse(for: try reader.event(.leftMouseDown, at: first)))
        try reader.pressLink(first, release: last)
        XCTAssertTrue(reader.chosen.isEmpty)
        try reader.pressLink(last)
        XCTAssertEqual(reader.chosen.count, 1)
        XCTAssertEqual(review.destination(for: try XCTUnwrap(reader.chosen.first)), review.destinations.first)
    }

    @MainActor func testReleaseOnAnotherLinkAndDragDoNotActivate() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let first = try reader.point(in: range(of: brief, in: record))
        let last = try reader.point(in: range(of: proof, in: record))
        try reader.pressLink(first, release: last)
        XCTAssertTrue(reader.chosen.isEmpty)
        let drag = try reader.event(.leftMouseDragged, at: last)
        try reader.pressLink(first, release: last) { reader.view.mouseDragged(with: drag) }
        XCTAssertTrue(reader.chosen.isEmpty)
        XCTAssertGreaterThan(reader.view.selectedRange().length, 0)
        XCTAssertTrue(reader.window.firstResponder === reader.view)
        try reader.pressLink(last)
        XCTAssertEqual(reader.chosen, [review.identifier(for: review.destinations[1])])
        XCTAssertFalse(reader.window.firstResponder === reader.view)
    }

    @MainActor func testSmallPointerMovementClicksButDraggingBackDoesNot() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let first = try reader.point(in: range(of: brief, in: record))
        let nearby = NSPoint(x: first.x + 1, y: first.y)
        let jitter = try reader.event(.leftMouseDragged, at: nearby)
        try reader.pressLink(first, release: nearby) { reader.view.mouseDragged(with: jitter) }
        let id = review.identifier(for: review.destinations[0])
        XCTAssertEqual(reader.chosen, [id])
        let last = try reader.point(in: range(of: proof, in: record))
        let drag = try reader.event(.leftMouseDragged, at: last)
        try reader.pressLink(first) {
            reader.view.mouseDragged(with: drag)
            reader.view.mouseDragged(with: jitter)
        }
        XCTAssertEqual(reader.chosen, [id])
    }

    @MainActor func testClickOpensOnlyTheLinkUnderThePointer() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let identifier = review.identifier(for: review.destinations[1])
        try reader.pressLink(try reader.point(in: range(of: proof, in: record)))
        XCTAssertEqual(reader.chosen, [identifier])
        // Mail shortcuts work again after a click that selects nothing.
        XCTAssertFalse(reader.window.firstResponder === reader.view)
        XCTAssertFalse(reader.view.canBecomeKeyView)
        try reader.click(try reader.point(in: range(of: "Sam Rivera", in: record)))
        XCTAssertEqual(reader.chosen.count, 1)
    }

    @MainActor func testMessageChangedDuringAPressOpensNothing() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        // The same words in the same place, from a newer version of the message.
        let newer = twoLinks(revision: "2")
        let next = render(newer, review: try XCTUnwrap(LinkReview(newer)))
        var changed = false
        try reader.pressLink(try reader.point(in: range(of: proof, in: record))) {
            reader.view.textStorage?.setAttributedString(next)
            changed = true
        }
        XCTAssertTrue(changed)
        XCTAssertEqual(reader.chosen, [])
        try reader.pressLink(try reader.point(in: range(of: proof, in: newer)))
        XCTAssertEqual(reader.chosen.count, 1)
    }

    @MainActor func testClicksOnBlankLinesAndPastTheEndAreHarmless() throws {
        for body in [brief, brief + "\n", brief + "\n\n", "\n\n" + brief + "\n\n\n"] {
            let record = message(body, links: [link(brief, in: body)])
            let reader = Reader(render(record, review: try XCTUnwrap(LinkReview(record))))
            defer { reader.window.close() }
            let layout = try XCTUnwrap(reader.view.layoutManager), container = try XCTUnwrap(reader.view.textContainer)
            layout.ensureLayout(for: container)
            let used = layout.usedRect(for: container)
            let line = try reader.point(in: range(of: brief, in: record)).y
            for y in stride(from: CGFloat(-20), through: used.maxY + 60, by: 6) {
                for x in [-10, 5, 590, 900] as [CGFloat] where x != 5 || abs(y - line) > 20 {
                    XCTAssertNotNil(reader.view.menu(for: try reader.event(.rightMouseDown, at: NSPoint(x: x, y: y))))
                }
            }
            try reader.click(NSPoint(x: 5, y: used.maxY + 30))
            try reader.click(NSPoint(x: 590, y: line))
            XCTAssertEqual(reader.chosen, [])
        }
    }

    @MainActor func testSystemActionsStayAwayFromLinks() throws {
        let record = twoLinks()
        let review = try XCTUnwrap(LinkReview(record))
        let reader = Reader(render(record, review: review))
        defer { reader.window.close() }
        let view = reader.view
        let link = range(of: proof, in: record), plain = range(of: "Sam Rivera", in: record)
        let onLink = try reader.event(.rightMouseDown, at: try reader.point(in: link))
        let onPlain = try reader.event(.rightMouseDown, at: try reader.point(in: plain))

        let menu = try XCTUnwrap(view.menu(for: onLink))
        XCTAssertEqual(menu.items.map(\.title), ["Review link"])
        XCTAssertFalse(menu.allowsContextMenuPlugIns)
        menu.performActionForItem(at: 0)
        XCTAssertEqual(reader.chosen, [review.identifier(for: review.destinations[1])])

        // Compare with an ordinary text view, which offers any selection to Services.
        let ordinary = NSTextView(usingTextLayoutManager: false)
        ordinary.isEditable = false
        ordinary.string = record.body
        func offered(_ view: NSTextView, _ range: NSRange) -> [NSPasteboard.PasteboardType] {
            view.setSelectedRange(range)
            XCTAssertFalse(view.writablePasteboardTypes.isEmpty)
            return view.writablePasteboardTypes.filter { view.validRequestor(forSendType: $0, returnType: nil) != nil }
        }
        let across = NSRange(location: plain.location, length: link.location + 3 - plain.location)
        XCTAssertFalse(offered(ordinary, plain).isEmpty)
        XCTAssertEqual(offered(view, plain), offered(ordinary, plain))
        for range in [link, across] {
            XCTAssertFalse(offered(ordinary, range).isEmpty)
            XCTAssertEqual(offered(view, range), [])
            XCTAssertEqual(view.menu(for: onPlain)?.items.map(\.title), ["Copy"])
        }
    }

    func testReviewEmphasizesOnlyTheCheckedHost() throws {
        let url = "https://Press.Example.com/press.example.com?x=1"
        let destination = try XCTUnwrap(LinkDestination.all(in: message(url, links: [link(url, in: url)])).first)
        let text = destination.emphasized
        XCTAssertEqual(String(text.characters), url)
        XCTAssertEqual(text.runs.filter { $0.inlinePresentationIntent == .stronglyEmphasized }
            .map { String(text[$0.range].characters) }, ["Press.Example.com"])
        XCTAssertTrue(text.runs.allSatisfy { $0.link == nil })
    }
}
