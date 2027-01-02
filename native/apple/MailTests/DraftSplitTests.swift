import XCTest
@testable import Spoke

/// A reply in the sample conversation, divided as the engine does it.
struct DraftShape {
    static let answer = "Could you hold the price until Friday?"
    private static let signature = "Best,\nAlex Chen\nNorthwind Studio"
    private static let quote = "> The new quote is USD 650."
    private static let history = "On 3 June, maya@paper.example wrote:\n" + quote

    static let originalQuote = Self(name: "original quote", own: "Mine.",
                                    below: "\n\n-- \n" + signature + "\n\n" + history)
    static let inlineReply = Self(name: "inline reply", own: "Hi Maya,", shared: "\n\n" + quote + "\nThat is above our budget.",
                                  below: "\n\n-- \n" + signature)
    static let unmarkedSignature = Self(name: "unmarked signature", own: "Mine.", shared: "\n\n" + signature)
    static let replyBelowQuote = Self(name: "reply below a quote", own: "", shared: history + "\n\nThat works for me.")
    static let all = [originalQuote, inlineReply, unmarkedSignature, replyBelowQuote]
    static let quoting = [originalQuote, inlineReply, replyBelowQuote]

    let name: String
    /// What an answer can replace.
    let own: String
    /// Stays, although the composer counts it as the user's text.
    var shared = ""
    /// Stays, and the composer knows that.
    var below = ""

    var body: String { own + shared + below }
    private var gap: String { own.isEmpty ? "\n\n" : "" }
    var replaced: String { Self.answer + gap + shared + below }
    var added: String { (own.isEmpty ? "" : own + "\n\n") + replaced }

    static func withAnotherQuote(_ text: String) -> String { text.replacingOccurrences(of: "650", with: "560") }
}

final class DraftSplitTests: XCTestCase {
    func testAMessageReplacesOnlyTheUsersOwnText() throws {
        for shape in DraftShape.all {
            let parts = MessageBody(shape.body)
            XCTAssertEqual(parts.message, shape.own + shape.shared, shape.name)
            let split = try XCTUnwrap(DraftSplit(of: shape.body, message: DraftShape.answer, text: shape.replaced))
            XCTAssertEqual(split.ownText, shape.own, shape.name)
            XCTAssertEqual(split.body(.replaceMessage), shape.replaced, shape.name)
            XCTAssertEqual(split.body(.addBelowMessage), shape.added, shape.name)
        }
    }

    func testSpaceBelowTheUsersTextBelongsToNobody() throws {
        let drafts: [(body: String, text: String, own: String, added: String)] = [
            ("", "Hi", "", "Hi"),
            (" \n", "Hi", "", "Hi"),
            ("\n\n> Yes?", "Hi\n\n> Yes?", "", "Hi\n\n> Yes?"),
            ("Mine. \n", "Hi", "Mine.", "Mine.\n\nHi"),
            ("Mine. \n\n> Yes?\nNo.\n", "Hi\n\n> Yes?\nNo.\n", "Mine.", "Mine.\n\nHi\n\n> Yes?\nNo.\n"),
            ("Mine.\r\n\r\n> Yes?\r\nNo.", "Hi\r\n\r\n> Yes?\r\nNo.", "Mine.", "Mine.\n\nHi\r\n\r\n> Yes?\r\nNo."),
        ]
        for (body, text, own, added) in drafts {
            let split = try XCTUnwrap(DraftSplit(of: body, message: "Hi", text: text), body)
            XCTAssertEqual(split.ownText, own, body)
            XCTAssertEqual(split.body(.replaceMessage), text, body)
            XCTAssertEqual(split.body(.addBelowMessage), added, body)
        }
    }

    func testASplitIsGoodForOneBodyAndItsTwoResults() throws {
        for shape in DraftShape.all {
            let split = try XCTUnwrap(DraftSplit(of: shape.body, message: DraftShape.answer, text: shape.replaced))
            XCTAssertTrue(split.fits(shape.body), shape.name)
            for other in [shape.body + " ", shape.body + "\u{200B}", shape.body.replacingOccurrences(of: "\n", with: "\r\n")] {
                XCTAssertFalse(split.fits(other), shape.name)
            }
            for body in [shape.replaced, shape.added] { XCTAssertTrue(split.makes(body), shape.name) }
            for body in [shape.body, DraftShape.answer, shape.replaced + " ", shape.replaced + "\nMore"] {
                XCTAssertFalse(split.makes(body), shape.name + ": " + body)
            }
        }
    }

    /// These look the same, but the engine compares bytes.
    func testAnotherSpellingOfALetterIsAnotherBody() throws {
        let split = try XCTUnwrap(DraftSplit(of: "Caf\u{E9}", message: "Hi", text: "Hi"))
        XCTAssertTrue(split.fits("Caf\u{E9}"))
        XCTAssertFalse(split.fits("Cafe\u{301}"))
        XCTAssertTrue(split.showing("Caf\u{E9}").makes("Caf\u{E9}"))
        XCTAssertFalse(split.showing("Caf\u{E9}").makes("Cafe\u{301}"))
        XCTAssertNil(DraftSplit(of: "Mine.\n\n> Caf\u{E9}", message: "Hi", text: "Hi\n\n> Cafe\u{301}"))
    }

    func testAnEditedMessageKeepsWhatStaysToTheByte() throws {
        let kept = "\r\n\r\n-- \r\nZoe\u{308}\t \n\n> a\u{202E}b \n"
        let split = try XCTUnwrap(DraftSplit(of: "Mine." + kept, message: "Hi", text: "Hi" + kept))
        for message in ["Edited", "", "Two\n\nparagraphs\n", "-- \nNot a signature", "> Not a quote"] {
            let edited = split.showing(message)
            XCTAssertEqual(edited.ownText, "Mine.")
            XCTAssertTrue(edited.fits("Mine." + kept))
            XCTAssertEqual(Array(edited.body(.replaceMessage).utf8), Array((message + kept).utf8))
            XCTAssertEqual(Array(edited.body(.addBelowMessage).utf8), Array(("Mine.\n\n" + message + kept).utf8))
        }
        XCTAssertFalse(split.showing("Edited").makes("Hi" + kept), "The text before the edit is no longer up for review")
    }

    func testATextForAnotherDraftFitsNothing() {
        for shape in DraftShape.quoting {
            let another = DraftShape.withAnotherQuote(shape.replaced)
            for text in [another, "No. " + shape.replaced, shape.replaced + "\n> More", shape.body] {
                XCTAssertNil(DraftSplit(of: shape.body, message: DraftShape.answer, text: text), shape.name + ": " + text)
            }
        }
    }
}

/// How the review uses the engine's division. The tests in ComposerTests cover it without one.
@MainActor
final class SplitReviewTests: XCTestCase {
    private var session: SuggestionSession!

    override func setUp() async throws { session = SuggestionSession() }

    private func reply(_ body: String) -> ComposeDraft {
        ComposeDraft(id: "d1", accountId: "work", threadId: "t1", to: "maya@paper.example", body: body)
    }

    private func review(_ draft: ComposeDraft, _ events: [SuggestionEvent]) async {
        session.start(SuggestionRequest(draft: draft, threadVersion: "v1", action: .write, instruction: "")) { _ in
            AsyncThrowingStream { feed in
                for event in events { feed.yield(event) }
                feed.finish()
            }
        }
        let deadline = Date().addingTimeInterval(2)
        while session.phase == .streaming, Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertNotEqual(session.phase, .streaming)
    }

    private func split(_ shape: DraftShape) throws -> DraftSplit {
        try XCTUnwrap(DraftSplit(of: shape.body, message: DraftShape.answer, text: shape.replaced))
    }

    func testBothPlacementsUseTheEnginesBoundaries() async throws {
        for shape in DraftShape.all {
            for (placement, body) in [(SuggestionPlacement.replaceMessage, shape.replaced), (.addBelowMessage, shape.added)] {
                var draft = reply(shape.body)
                await review(draft, [.text("Could you"), .reviewText(DraftShape.answer), .split(try split(shape))])
                XCTAssertEqual(session.text, DraftShape.answer, shape.name)
                XCTAssertEqual(session.fit(with: draft, threadVersion: "v1"), .unchanged, shape.name)
                XCTAssertEqual(session.accept(placement, into: draft, reviewedMessage: shape.own, threadVersion: "v1"), body, shape.name)
                XCTAssertNil(session.split)
                draft.body = body
                XCTAssertEqual(session.undoAcceptance(in: draft)?.body, shape.body, shape.name)
            }
        }
    }

    func testStaleFactsAreRefused() async throws {
        let shape = DraftShape.inlineReply, draft = reply(shape.body)
        await review(draft, [.split(try split(shape))])
        func isOffered(_ draft: ComposeDraft, shown: String? = nil, version: String = "v1") -> Bool {
            session.preview(.replaceMessage, into: draft, reviewedMessage: shown ?? shape.own, threadVersion: version) != nil
        }
        XCTAssertTrue(isOffered(draft))
        XCTAssertFalse(isOffered(draft, version: "v2"))
        XCTAssertFalse(isOffered(draft, shown: MessageBody(shape.body).message), "The user was shown other text")
        XCTAssertFalse(isOffered(ComposeDraft(id: "d1", accountId: "personal", threadId: "t1", body: shape.body)))
        XCTAssertFalse(isOffered(ComposeDraft(id: "d2", accountId: "work", threadId: "t1", body: shape.body)))
        XCTAssertFalse(isOffered(ComposeDraft(id: "d1", accountId: "work", threadId: "t2", body: shape.body)))

        let edited = reply(shape.body + " ")
        XCTAssertFalse(isOffered(edited))
        XCTAssertEqual(session.fit(with: edited, threadVersion: "v1"),
                       .outdated("Your message changed. Ask for a new suggestion."))
        XCTAssertTrue(isOffered(draft), "Taking the edit back is enough")
    }

    func testOnlyVisibleTextGoesIntoTheDraft() async throws {
        let split = try XCTUnwrap(DraftSplit(of: "Mine.\n\n> a\u{202E}b", message: "pay\u{202E} 650", text: "pay\u{202E} 650\n\n> a\u{202E}b"))
        await review(reply("Mine.\n\n> a\u{202E}b"), [.split(split)])
        XCTAssertEqual(session.text, "pay 650")
        XCTAssertEqual(session.split?.body(.replaceMessage), "pay 650\n\n> a\u{202E}b")
    }

    func testTextAfterASplitNeedsAnotherOne() async throws {
        let shape = DraftShape.inlineReply
        await review(reply(shape.body), [.split(try split(shape)), .text(" More")])
        XCTAssertNil(session.split)
        await review(reply(shape.body), [.split(try split(shape)), .reviewText("Other")])
        XCTAssertNil(session.split)
    }

    func testATextThatIsTooLongIsRefused() async throws {
        let long = String(repeating: "a", count: SuggestionSession.maximumBytes + 1)
        await review(reply(""), [.split(try XCTUnwrap(DraftSplit(of: "", message: long, text: long)))])
        XCTAssertEqual(session.phase, .failed("The suggestion was too long to review."))
        XCTAssertFalse(session.isAcceptable)
    }
}

/// What the composer shows around the draft, and when it lets a message go.
@MainActor
final class ComposerPresentationTests: XCTestCase {
    private func draft(to: String = "", cc: String = "", bcc: String = "", subject: String = "", body: String = "") -> ComposeDraft {
        ComposeDraft(id: "d1", accountId: "work", to: to, cc: cc, bcc: bcc, subject: subject, body: body)
    }

    func testFieldsAndMessageShareOneEdge() {
        // The host's ideal width, its minimum, and the ideal width with a review beside the message.
        let widths: [(CGFloat, CGFloat)] = [(860, 620), (650, 552), (516, 418), (1_600, 620)]
        for (width, text) in widths {
            let column = ComposerColumn(width: width, labelWidth: 58)
            XCTAssertEqual(column.leading, 82, "\(width)")
            XCTAssertEqual(width - column.leading - column.trailing, text, "\(width)")
            XCTAssertGreaterThanOrEqual(column.trailing, ComposerColumn.margin, "\(width)")
        }
        let phone = ComposerColumn(width: 390, labelWidth: 58)
        XCTAssertEqual([phone.leading, phone.trailing], [16, 16])
        let largeText = ComposerColumn(width: 1_000, labelWidth: 140, stacksLabels: true)
        XCTAssertEqual([largeText.leading, largeText.trailing], [16, 16])
    }

    func testTheMacEditorFollowsItsColumn() throws {
        let view = MessageTextView(usingTextLayoutManager: false)
        let container = try XCTUnwrap(view.textContainer)
        container.widthTracksTextView = false
        view.textContainerInset = NSSize(width: 0, height: 10)
        view.isHorizontallyResizable = false
        view.string = "Hi Maya"
        for width: CGFloat in [860, 650, 1_600, 390] {
            let column = ComposerColumn(width: width, labelWidth: 58)
            view.setFrameSize(NSSize(width: width, height: 300))
            view.setMargins(leading: column.leading, trailing: column.trailing)
            let padding = container.lineFragmentPadding
            XCTAssertEqual(view.textContainerOrigin.x + padding, column.leading, "\(width)")
            XCTAssertEqual(container.size.width - 2 * padding, width - column.leading - column.trailing, "\(width)")
        }
        XCTAssertEqual(view.string, "Hi Maya")
    }

    func testShortReplyEnvelopeOnlyReplacesACompleteDirectRoute() throws {
        let me = ComposerIdentity(accountId: "work", label: "Work", name: "Alex", address: "alex@northwind.example")
        var reply = draft(to: "maya@paper.example", subject: "Re: Price")
        XCTAssertNil(ReplyAddressSummary(reply, identity: me))
        reply.threadId = "quote"
        let summary = try XCTUnwrap(ReplyAddressSummary(reply, identity: me))
        XCTAssertEqual(summary.sender, me.address)
        XCTAssertEqual(summary.fromLabel, "From Work")
        var unlabeled = me
        unlabeled.label = me.address
        XCTAssertEqual(ReplyAddressSummary(reply, identity: unlabeled)?.fromLabel, "From")
        XCTAssertEqual(summary.recipient, reply.to)
        XCTAssertNil(ReplyAddressSummary(reply, identity: nil))
        var alias = me
        alias.label = "office@northwind.example"
        XCTAssertNil(ReplyAddressSummary(reply, identity: alias))
        var other = me
        other.accountId = "personal"
        XCTAssertNil(ReplyAddressSummary(reply, identity: other))
        for address in ["", "maya@", "maya@paper.example, maya@paper.example", "Maya <maya@paper.example>"] {
            var extended = reply
            extended.to = address
            XCTAssertNil(ReplyAddressSummary(extended, identity: me))
        }
        for key in [\ComposeDraft.cc, \ComposeDraft.bcc] {
            var copies = reply
            copies[keyPath: key] = "pat@paper.example"
            XCTAssertNil(ReplyAddressSummary(copies, identity: me))
        }
        reply.subject = " "
        XCTAssertNil(ReplyAddressSummary(reply, identity: me))
    }

    func testEachPersonCountsOnce() {
        let quoted = ComposerAudience(draft(to: "\"Reyes, Dana; Sales\" <dana@example.com>, sam@example.com"))
        XCTAssertEqual([quoted.recipients, quoted.incomplete], [2, 0])
        let repeated = ComposerAudience(draft(to: "dana@example.com", cc: "Dana <DANA@example.com>", bcc: "sam@example.com, "))
        XCTAssertEqual([repeated.recipients, repeated.incomplete], [2, 0])
        let one = ComposerAudience(draft(to: "dana@example.com"))
        XCTAssertEqual(one.text, "1 recipient")
        XCTAssertNil(one.problem)
        XCTAssertEqual(one.singleAddress, "dana@example.com")
        XCTAssertNil(ComposerAudience(draft(bcc: "private@example.com")).singleAddress)
        XCTAssertNil(quoted.singleAddress)
    }

    func testOnlyTheAddressFieldsCount() {
        let nobody = ComposerAudience(draft(subject: "Re: sam@example.com", body: "Hi,\n\n> To: dana@example.com"))
        XCTAssertEqual(nobody.text, "no recipients")
        let unfinished = ComposerAudience(draft(to: "dana@example.com, sam@", cc: "kim"))
        XCTAssertEqual(unfinished.text, "1 recipient")
        XCTAssertEqual(unfinished.problem, "2 incomplete addresses")
    }

    func testOnlyBlindCopiesAreCountedAsPrivate() {
        let audience = ComposerAudience(draft(to: "maya@example.com", cc: "review@example.com",
                                              bcc: "Maya <MAYA@example.com>, private@example.com, PRIVATE@example.com"))
        XCTAssertEqual(audience.text, "3 recipients · 1 Bcc")
        XCTAssertEqual(audience.problem, "A Bcc address is visible in To or Cc")
        XCTAssertFalse(audience.summary.contains("@"))
        XCTAssertEqual(audience.compactStatus(request: "Receipt"), "Check addresses · Receipt")
        let only = ComposerAudience(draft(bcc: "private@example.com"))
        XCTAssertNil(only.singleAddress)
        XCTAssertNil(only.problem)
        XCTAssertEqual(only.text, "1 Bcc recipient")
    }

    func testCompactDeliveryKeepsWarningsAndBothRequestsAheadOfRecipients() {
        let valid = ComposerAudience(draft(to: "dana@example.com", bcc: "private@example.com"))
        let unfinished = ComposerAudience(draft(to: "dana@example.com, sam@"))
        XCTAssertEqual(valid.compactStatus(request: nil), "2 recipients · 1 Bcc")
        XCTAssertEqual(valid.compactStatus(request: nil, addsFooter: true), "2 recipients · 1 Bcc · Spoke footer")
        XCTAssertEqual(unfinished.compactStatus(request: "Tracking + receipt", addsFooter: true),
                       "Check addresses · Tracking + receipt · Spoke footer")
        XCTAssertEqual(unfinished.compactStatus(request: nil), "1 incomplete address")
        let both = DeliveryTracking.Selection(accountId: "work", sample: true, origin: nil, pixel: true, receipt: true)
        XCTAssertEqual(valid.compactStatus(request: both.compactRequest), "Tracking + receipt")
        XCTAssertEqual(unfinished.compactStatus(request: both.compactRequest), "Check addresses · Tracking + receipt")
    }

    func testSendingWaitsForASuggestionOnScreen() {
        XCTAssertNil(ComposerSendHold(.idle, isShown: true, hasText: false))
        XCTAssertNil(ComposerSendHold(.failed("No answer"), isShown: true, hasText: false))
        for phase in [SuggestionSession.Phase.ready, .stopped] {
            XCTAssertEqual(ComposerSendHold(phase, isShown: true, hasText: true), .reviewing)
            XCTAssertNil(ComposerSendHold(phase, isShown: false, hasText: true))
        }
        for isShown in [true, false] {
            XCTAssertEqual(ComposerSendHold(.streaming, isShown: isShown, hasText: false), .generating)
        }
    }

    func testShortcutAndSubjectConfirmationRespectTheSendChecks() {
        var attempts = [ComposerSendAction]()
        var problem: String?
        func trySend(_ action: ComposerSendAction, importing: Bool = false, typing: Bool = false) {
            action.perform(canEdit: true, importing: importing, hold: nil, isInstructing: typing,
                           announce: { _ in XCTFail() }, problem: { problem = $0 }) { attempts.append(action) }
        }
        trySend(.shortcut, typing: true)
        XCTAssertNotNil(problem)
        for action in [ComposerSendAction.button, .shortcut, .confirmSubject] { trySend(action, importing: true) }
        XCTAssertTrue(attempts.isEmpty)
        trySend(.button, typing: true)
        trySend(.shortcut)
        trySend(.confirmSubject)
        XCTAssertEqual(attempts, [.button, .shortcut, .confirmSubject])
    }

    func testSendingWaitsForOtherWriters() {
        XCTAssertNil(ComposerSendHold(EndpointWriter.Step.task))
        XCTAssertNil(ComposerSendHold(PairedWriter.Step.task))
        // Someone who has just read a request may expect Send to mean that request.
        XCTAssertEqual(ComposerSendHold(EndpointWriter.Step.preview), .requesting)
        XCTAssertEqual(ComposerSendHold(PairedWriter.Step.preview), .requesting)
        XCTAssertEqual(ComposerSendHold(EndpointWriter.Step.requesting), .generating)
        XCTAssertEqual(ComposerSendHold(PairedWriter.Step.sending), .generating)
        for step in [EndpointWriter.Step.review, .checking] { XCTAssertEqual(ComposerSendHold(step), .reviewing) }
        for step in [PairedWriter.Step.review, .adding] { XCTAssertEqual(ComposerSendHold(step), .reviewing) }
    }

    func testTheSourceSaysWhereTheTextWasWritten() {
        let access = ComposerAIAccess.allowed(destination: "Example AI", sharedContext: nil)
        func text(_ tool: WritingTool, _ tools: [WritingTool]) -> String? {
            WritingSource(ComposerAssistance(access: access, tool: tool, tools: tools))?.text
        }
        XCTAssertEqual(text(.templates, [.templates, .device]), "Local templates · On device")
        XCTAssertEqual(text(.device, [.templates, .device]), "Apple Intelligence · On this device")
        XCTAssertEqual(text(.templates, []), "Example AI", "The default tool did not write this")
        XCTAssertNil(WritingSource(.off))

        func route(loopback: Bool) -> Endpoint.Route {
            Endpoint.Route(target: .init(provider: .ollama, baseUrl: "http://example.test", model: "small"), id: "r", loopback: loopback)
        }
        XCTAssertEqual(WritingSource(route(loopback: true)).text, "Ollama small · Local server, may use the cloud")
        XCTAssertEqual(WritingSource(route(loopback: false)).text, "Ollama small · Cloud or remote server")
    }

    func testEveryCommandHasItsOwnShortcut() {
        let shortcuts = ComposerCommand.allCases.map(\.shortcutText)
        XCTAssertEqual(Set(shortcuts).count, shortcuts.count)
        XCTAssertEqual(ComposerCommand.send.shortcutText, "⌘↩")
        XCTAssertEqual(ComposerCommand.cc.shortcutText, "⇧⌘C")
        XCTAssertEqual(ComposerCommand.bcc.shortcutText, "⇧⌘B")
        XCTAssertEqual(ComposerCommand.acceptSuggestion.shortcutText, "⌥⌘U")
        XCTAssertEqual(ComposerCommand.close.shortcutText, "esc", "Shown beside the close button on a Mac")
    }
}
