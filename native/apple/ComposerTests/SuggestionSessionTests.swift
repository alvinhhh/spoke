import XCTest
@testable import Spoke

@MainActor
final class SuggestionSessionTests: XCTestCase {
    private typealias Stream = AsyncThrowingStream<SuggestionEvent, Error>

    private var session: SuggestionSession!
    private var stream: Stream!
    private var feed: Stream.Continuation!

    override func setUp() async throws {
        session = SuggestionSession()
        (stream, feed) = Stream.makeStream()
    }

    private func begin(_ draft: ComposeDraft, threadVersion: String? = "v1") {
        let stream = stream!
        session.start(
            SuggestionRequest(draft: draft, threadVersion: threadVersion, action: .write, instruction: "")
        ) { _ in stream }
    }

    private func wait(
        until condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line
    ) async {
        let deadline = Date().addingTimeInterval(2)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func reply(_ body: String) -> ComposeDraft {
        ComposeDraft(id: "d1", accountId: "work", threadId: "t1", to: "dana@example.com", body: body)
    }

    func testEditingWhileSuggestionStreamsKeepsEveryEdit() async {
        let tail = "\n\n-- \nSam\n\nOn 3 June, dana@example.com wrote:\n> USD 650?"
        var draft = reply("Hi Dana," + tail)
        begin(draft)

        feed.yield(.text("Thanks for "))
        await wait { self.session.text == "Thanks for " }
        draft.body = "Hi Dana, I am away Friday." + tail
        feed.yield(.text("the correction."))
        feed.finish()
        await wait { self.session.phase == .ready }

        XCTAssertEqual(draft.body, "Hi Dana, I am away Friday." + tail)
        XCTAssertEqual(session.fit(with: draft, threadVersion: "v1"), .draftEdited)

        let before = draft.body
        let accepted = session.accept(
            .addBelowMessage, into: draft, reviewedMessage: "Hi Dana, I am away Friday.", threadVersion: "v1")
        XCTAssertEqual(accepted, "Hi Dana, I am away Friday.\n\nThanks for the correction." + tail)

        draft.body = accepted!
        XCTAssertEqual(session.undoAcceptance(in: draft), before)
    }

    func testReplacingNeedsTheTextTheUserReviewed() async {
        var draft = reply("First")
        begin(draft)
        feed.yield(.text("Suggested"))
        feed.finish()
        await wait { self.session.phase == .ready }

        draft.body = "First, then more"
        XCTAssertNil(session.accept(
            .replaceMessage, into: draft, reviewedMessage: "First", threadVersion: "v1"))
        XCTAssertEqual(session.text, "Suggested", "A refused suggestion stays available")
        XCTAssertEqual(session.accept(
            .replaceMessage, into: draft, reviewedMessage: "First, then more", threadVersion: "v1"), "Suggested")
    }

    func testCannotAcceptWhileStreaming() async {
        let draft = reply("")
        begin(draft)
        feed.yield(.text("Half"))
        await wait { self.session.text == "Half" }
        XCTAssertNil(session.accept(
            .replaceMessage, into: draft, reviewedMessage: "", threadVersion: "v1"))
    }

    func testNewerMessageAccountOrDraftMakesSuggestionUnusable() async {
        let draft = reply("")
        begin(draft)
        feed.yield(.text("USD 800 works"))
        feed.finish()
        await wait { self.session.phase == .ready }

        XCTAssertNil(session.accept(.replaceMessage, into: draft, reviewedMessage: "", threadVersion: "v2"))
        var other = ComposeDraft(id: draft.id, accountId: "personal", threadId: draft.threadId)
        XCTAssertNil(session.accept(.replaceMessage, into: other, reviewedMessage: "", threadVersion: "v1"))
        other = ComposeDraft(id: "d2", accountId: draft.accountId, threadId: draft.threadId)
        XCTAssertNil(session.accept(.replaceMessage, into: other, reviewedMessage: "", threadVersion: "v1"))
        XCTAssertEqual(session.fit(with: draft, threadVersion: "v1"), .unchanged)
    }

    func testStoppingCancelsTheStreamAndIgnoresLateText() async {
        let ended = expectation(description: "Host sees the cancellation")
        feed.onTermination = { _ in ended.fulfill() }
        begin(reply(""))
        feed.yield(.text("Early"))
        await wait { self.session.text == "Early" }
        session.stop()
        feed.yield(.text(" late"))
        await fulfillment(of: [ended], timeout: 2)
        XCTAssertEqual(session.text, "Early")
        XCTAssertEqual(session.phase, .stopped)
        XCTAssertFalse(session.isAcceptable)
        XCTAssertNil(session.accept(.replaceMessage, into: reply(""), reviewedMessage: "", threadVersion: "v1"))
    }

    func testClearingOrStoppingRightAwayNeverCallsTheHandler() async {
        var called: [String] = []
        func start(_ name: String) {
            session.start(
                SuggestionRequest(draft: reply(""), threadVersion: nil, action: .write, instruction: name)
            ) { request in
                called.append(request.instruction)
                return Stream { $0.yield(.text(request.instruction)); $0.finish() }
            }
        }
        start("cleared")
        session.clear()
        start("stopped")
        session.stop()
        start("replaced")
        start("kept")
        await wait { self.session.phase == .ready }
        XCTAssertEqual(called, ["kept"])
        XCTAssertEqual(session.text, "kept")
    }

    func testNewRequestIgnoresTheOldHandler() async {
        var release: CheckedContinuation<Void, Never>?
        let draft = reply("")
        session.start(SuggestionRequest(draft: draft, threadVersion: nil, action: .write, instruction: "")) { _ in
            await withCheckedContinuation { release = $0 }
            return Stream { $0.yield(.text("Old")); $0.finish() }
        }
        await wait { release != nil }
        begin(draft)
        release?.resume()
        feed.yield(.text("New"))
        feed.finish()
        await wait { self.session.phase == .ready }
        XCTAssertEqual(session.text, "New")
    }

    func testFailureIsShownAndCannotBeAccepted() async {
        struct Refused: LocalizedError { var errorDescription: String? { "Consent was withdrawn." } }
        let draft = reply("Mine")
        session.start(SuggestionRequest(draft: draft, threadVersion: nil, action: .write, instruction: "")) { _ in
            throw Refused()
        }
        await wait { self.session.phase == .failed("Consent was withdrawn.") }
        XCTAssertFalse(session.isAcceptable)
    }

    func testAStreamThatFailsAfterWritingKeepsSendBlockedUntilDismissed() async {
        struct Interrupted: LocalizedError { var errorDescription: String? { "Interrupted." } }
        let draft = reply("Original")
        begin(draft)
        feed.yield(.text("Incomplete reply"))
        await wait { self.session.text == "Incomplete reply" }
        feed.finish(throwing: Interrupted())
        await wait { self.session.phase == .failed("Interrupted.") }
        XCTAssertEqual(session.text, "Incomplete reply")
        XCTAssertFalse(session.isAcceptable)

        var queued = [ComposeDraft]()
        var notices = [String]()
        func trySend(_ action: ComposerSendAction) {
            let hold = ComposerSendHold(session.phase, isShown: true, hasText: !session.text.isEmpty)
            action.perform(canEdit: true, importing: false, hold: hold, isInstructing: false,
                           announce: { notices.append($0) }, problem: { _ in XCTFail() }) { queued.append(draft) }
        }
        for action in [ComposerSendAction.button, .shortcut, .confirmSubject] { trySend(action) }
        XCTAssertTrue(queued.isEmpty)
        XCTAssertEqual(notices, Array(repeating: ComposerSendHold.incomplete.text, count: 3))
        session.clear()
        trySend(.shortcut)
        XCTAssertEqual(queued, [draft])
        XCTAssertEqual(queued.first?.body, "Original")
    }

    func testEmptyAndOversizedSuggestionsFail() async {
        begin(reply(""))
        feed.finish()
        await wait { self.session.phase == .failed("No suggestion came back.") }

        (stream, feed) = Stream.makeStream()
        begin(reply(""))
        feed.yield(.text(String(repeating: "a", count: SuggestionSession.maximumBytes + 1)))
        await wait { self.session.phase == .failed("The suggestion was too long to review.") }
        XCTAssertFalse(session.isAcceptable)
    }

    func testHiddenDirectionCharactersAreRemoved() async {
        begin(reply(""))
        feed.yield(.text("pay\u{202E} 650\u{0}\nok"))
        feed.finish()
        await wait { self.session.phase == .ready }
        XCTAssertEqual(session.text, "pay 650\nok")
    }

    func testUndoIsNotOfferedAfterMoreEditing() async {
        var draft = reply("")
        begin(draft)
        feed.yield(.text("Suggested"))
        feed.finish()
        await wait { self.session.phase == .ready }
        draft.body = session.accept(.replaceMessage, into: draft, reviewedMessage: "", threadVersion: "v1")!
        XCTAssertTrue(session.canUndoAcceptance(in: draft))
        draft.body += " and mine"
        XCTAssertNil(session.undoAcceptance(in: draft))
    }

    func testRequestLeavesOutSignatureQuoteAndRecipients() throws {
        var draft = reply("Can do.\n\n-- \nSam\n+1 555 0100\n\nOn 3 June, robin@example.com wrote:\n> private quote")
        draft.cc = "alex@example.com"
        draft.bcc = "lee@example.com"
        // A random request ID can contain a short sequence of phone digits.
        let id = try XCTUnwrap(UUID(uuidString: "F6FB48A0-6BFD-4555-AEA0-819F37459328"))
        let request = SuggestionRequest(
            id: id, draft: draft, threadVersion: nil, action: .shorten, instruction: " "
        )
        XCTAssertEqual(request.text, "Can do.")
        let everything = String(describing: request)
        for omitted in ["+1 555 0100", "private quote", "robin@example.com", draft.to, draft.cc, draft.bcc] {
            XCTAssertFalse(everything.contains(omitted), "Unexpected field in request: \(omitted)")
        }
    }

    func testRequestLeavesOutASignatureWithoutTheTrailingSpace() {
        for separator in ["--", "--  ", "\u{2014}"] {
            for tail in ["", "\n\nOn 3 June, dana@example.com wrote:\n> private\nInline 555"] {
                let draft = reply("Can do.\n\n\(separator)\nSam\n+1 555 0100" + tail)
                let request = SuggestionRequest(draft: draft, threadVersion: nil, action: .shorten, instruction: "")
                XCTAssertEqual(request.text, "Can do.")
            }
        }
    }

    func testWriterActionsAndAvailableSpace() throws {
        XCTAssertEqual(SuggestionAction.available(for: .templates), [.write, .shorten, .expand, .changeTone])
        XCTAssertEqual(SuggestionAction.available(for: .device), SuggestionAction.allCases)
        let local = ComposerAIAccess.allowed(destination: "local templates", sharedContext: nil)
        XCTAssertTrue(try XCTUnwrap(local.disclosure(for: "")).contains("Recipients help match"))
        for available: CGFloat in [0, 122, 280, 349, 350, 370, 489, 640, 770] {
            let editor = PhoneReviewSpace.editorHeight(available)
            XCTAssertGreaterThanOrEqual(editor, 0)
            XCTAssertGreaterThanOrEqual(available - editor, min(350, available))
            if available >= 600 { XCTAssertGreaterThan(editor, 170) }
        }
    }

    func testDisclosureSaysWhatIsAndIsNotLeftOut() throws {
        let access = ComposerAIAccess.allowed(destination: "Example AI", sharedContext: "this thread")
        let plain = try XCTUnwrap(access.disclosure(for: "Hi"))
        for part in ["Example AI", "this thread", "instructions", "Mark signatures with “--”", "Recipient fields and files stay out"] {
            XCTAssertTrue(plain.contains(part), part)
        }
        XCTAssertFalse(plain.contains("Inline quotes"))
        XCTAssertTrue(try XCTUnwrap(access.disclosure(for: "Yes\n> Friday?\nFriday")).contains("Inline quotes are included"))
        XCTAssertNil(ComposerAIAccess.off.disclosure(for: "Hi"))
    }

    func testAssistanceIsOffByDefault() {
        XCTAssertEqual(ComposerAssistance().access, .off)
        XCTAssertNil(ComposerAssistance().request)
    }
}

final class SuggestionComparisonTests: XCTestCase {
    private typealias Block = SuggestionComparison.Block

    private func blocks(_ original: String, _ suggestion: String) -> [Block] {
        SuggestionComparison(original: original, suggestion: suggestion).blocks
    }

    private func read(_ blocks: [Block], original: Bool = false) -> String {
        blocks.map { block in
            switch block {
            case .same(let text): return text
            case .added(let text): return original ? "" : text
            case .changed(let before, let after, _): return original ? before.text : after.text
            case .removed(let text): return original ? text : ""
            }
        }.joined()
    }

    private func pair(
        _ block: Block?, file: StaticString = #filePath, line: UInt = #line
    ) throws -> (original: SuggestionComparison.Passage, suggested: SuggestionComparison.Passage, isRespaced: Bool) {
        guard case .changed(let original, let suggested, let isRespaced)? = block else {
            XCTFail("Not a changed passage: \(String(describing: block))", file: file, line: line)
            throw CancellationError()
        }
        return (original, suggested, isRespaced)
    }

    func testOnlyTheChangedSentenceAppearsTwiceAndBothVersionsAreWhole() throws {
        let result = blocks(
            "Hi Ada,\n\nThe room is booked. We can pay USD 800 by Friday. See you there.",
            "Hi Ada,\n\nThe room is booked. We can pay USD 650 by Friday. See you there.")
        XCTAssertEqual(result.count, 3)
        XCTAssertEqual(result.first, .same("Hi Ada,\n\nThe room is booked. "))
        XCTAssertEqual(result.last, .same("See you there."))
        let change = try pair(result[1])
        XCTAssertEqual(change.original.text, "We can pay USD 800 by Friday. ")
        XCTAssertEqual(change.suggested.text, "We can pay USD 650 by Friday. ")
        XCTAssertEqual(change.original.changes, ["800"])
        XCTAssertEqual(change.suggested.changes, ["650"])
        XCTAssertFalse(change.isRespaced)
    }

    func testARewriteShowsTwoWholePassagesWithoutMarks() throws {
        let old = "sorry cant do thursday, something came up. maybe next week?"
        let new = "Thank you for the invitation. Unfortunately I have a conflict and would like to propose another date."
        let result = blocks(old, new)
        XCTAssertEqual(result.count, 1)
        let change = try pair(result.first)
        XCTAssertEqual(change.original.text, old)
        XCTAssertEqual(change.suggested.text, new)
        XCTAssertEqual(change.original.changes + change.suggested.changes, [])
    }

    func testMarksCoverAPhraseButNotTheSpaceAfterIt() throws {
        let change = try pair(blocks("Can we meet on Thursday at the office?", "Can we meet next Friday afternoon at the office?").first)
        XCTAssertEqual(change.original.changes, ["on Thursday"])
        XCTAssertEqual(change.suggested.changes, ["next Friday afternoon"])
    }

    func testWholeSentencesAreAddedAndRemoved() {
        XCTAssertEqual(
            blocks("The report is ready. Thanks.", "The report is ready. It has two parts. Thanks."),
            [.same("The report is ready. "), .added("It has two parts. "), .same("Thanks.")])
        XCTAssertEqual(
            blocks("The report is ready. It has two parts. Thanks.", "The report is ready. Thanks."),
            [.same("The report is ready. "), .removed("It has two parts. "), .same("Thanks.")])
        XCTAssertEqual(
            blocks("The report is ready.", "The report is ready.\n\nThanks."),
            [.whole("The report is ready.", "The report is ready.\n\n", isRespaced: true), .added("Thanks.")])
    }

    func testChangedSpacingPreservesBothVersions() throws {
        XCTAssertEqual(
            blocks("First point. Second point. Third point.", "First point.\n\nSecond point. Third point."),
            [.whole("First point. ", "First point.\n\n", isRespaced: true), .same("Second point. Third point.")])
        XCTAssertEqual(blocks("See you  there", "See you there"), [.whole("See you  there", "See you there", isRespaced: true)])
        XCTAssertEqual(blocks("See you there", "See you\nthere"), [.whole("See you there", "See you\nthere", isRespaced: true)])
        // Without the space these are other words.
        XCTAssertEqual(try pair(blocks("It is now here today", "It is nowhere today").first).suggested.changes, ["nowhere"])

        let result = blocks("The room is booked. We leave on Monday.", "The room is booked.\n\nWe leave on Tuesday.")
        XCTAssertTrue(try pair(result.first).isRespaced)
        XCTAssertEqual(try pair(result.last).suggested.changes, ["Tuesday."])
    }

    func testIndentationStaysWithTheChangedLine() throws {
        let result = blocks("Header\n\tpay USD 800  \n", "Header\n    pay USD 650\t\n")
        XCTAssertEqual(result.first, .same("Header\n"))
        let change = try pair(result.last)
        XCTAssertTrue(change.isRespaced)
        XCTAssertEqual(change.original.text, "\tpay USD 800  \n")
        XCTAssertEqual(change.suggested.text, "    pay USD 650\t\n")
        XCTAssertEqual(change.original.changes, ["800"])
        XCTAssertEqual(change.suggested.changes, ["650"])
    }

    func testNoChangesAndCachedResultsRequireExactText() throws {
        let before = "Hi Ada,\r\n\r\nThanks.\r\n", after = "\nHi Ada,\n\nThanks."
        XCTAssertEqual(blocks(before, after), [.whole(before, after, isRespaced: true)])
        let decomposed = "Cafe\u{301} at noon.", composed = "Caf\u{E9} at noon."
        let change = try pair(blocks(decomposed, composed).first)
        XCTAssertFalse(change.isRespaced)
        XCTAssertEqual(Array(change.original.text.utf8), Array(decomposed.utf8))
        XCTAssertEqual(Array(change.suggested.text.utf8), Array(composed.utf8))
        typealias Input = SuggestionComparison.Input
        let key = Input(original: decomposed, suggestion: composed)
        XCTAssertNotEqual(key, Input(original: composed, suggestion: composed))
        XCTAssertNotEqual(key, Input(original: decomposed, suggestion: decomposed))
        XCTAssertEqual(blocks(composed, composed), [.same(composed)])
    }

    func testAbbreviationsDoNotCutASentence() throws {
        let change = try pair(blocks("Please ask Dr. Ito about Monday.", "Please ask Dr. Ito about Tuesday.").first)
        XCTAssertEqual(change.original.text, "Please ask Dr. Ito about Monday.")
        XCTAssertEqual(change.suggested.text, "Please ask Dr. Ito about Tuesday.")
    }

    func testUnicodeStaysWhole() throws {
        let emoji = try pair(blocks("Lunch with the team 👩‍👩‍👧 today", "Lunch with the team 👩‍👩‍👧‍👦 today").first)
        XCTAssertEqual(emoji.original.changes, ["👩‍👩‍👧"])
        XCTAssertEqual(emoji.suggested.changes, ["👩‍👩‍👧‍👦"])

        let arabic = try pair(blocks("سنلتقي في المكتب يوم الخميس مع Sam.", "سنلتقي في المكتب يوم الجمعة مع Sam.").first)
        XCTAssertEqual(arabic.original.text, "سنلتقي في المكتب يوم الخميس مع Sam.")
        XCTAssertEqual(arabic.original.changes, ["الخميس"])
        XCTAssertEqual(arabic.suggested.changes, ["الجمعة"])

        // No spaces between words. Which words the system finds can vary.
        let japanese = try pair(blocks("明日の会議は三時に始まります。", "明日の会議は四時に始まります。").first)
        let marked = japanese.suggested.changes.joined()
        XCTAssertTrue(marked.contains("四"))
        XCTAssertFalse(marked.contains("会議"))
        XCTAssertEqual(japanese.suggested.text, "明日の会議は四時に始まります。")
    }

    func testLongMessagesKeepVersionsOfAParagraphTogether() throws {
        let old = (1...40).map { "Item \($0) will arrive at the office on Monday." }.joined(separator: "\n\n")
        let new = old.replacingOccurrences(of: "Monday", with: "Tuesday")
        let result = blocks(old, new)
        XCTAssertEqual(result.count, 40)
        for block in result { XCTAssertEqual(try pair(block).suggested.changes, ["Tuesday."]) }
        XCTAssertEqual(read(result), new)
    }

    func testTextBeyondTheLimitsIsStillShownInFull() throws {
        let words = (1...2_100).map { "word\($0)" }.joined(separator: " ")
        let change = try pair(blocks(words, words + " more").first)
        XCTAssertEqual(change.original.text, words)
        XCTAssertEqual(change.suggested.text, words + " more")
        XCTAssertEqual(change.suggested.changes, [])

        let lines = (1...1_100).map { "Line \($0)" }.joined(separator: "\n")
        let result = blocks(lines, lines + "\nLast")
        XCTAssertEqual(result.count, 1)
        XCTAssertEqual(read(result), lines + "\nLast")
        XCTAssertEqual(blocks(lines, lines), [.same(lines)])

        let long = String(repeating: "Dr. 李さん\t", count: 10_000)
        XCTAssertEqual(blocks(long, long + "¥850"), [.whole(long, long + "¥850")])
        XCTAssertEqual(blocks(long, long), [.same(long)])
    }

    func testBothVersionsCanAlwaysBeReadVerbatim() {
        let texts = [
            "", "\t  \n", " \n\tif ready:\r\n    pay(800)  \n", "if ready:\n\tpay(650)",
            "Cafe\u{301} at noon.", "Caf\u{E9} at noon.",
            "Hi Ada,\n\nCan we meet Thursday? I am free at 3 p.m. Friday too.\n\n  - Agenda\n  - Budget",
            "Hi Ada,\nCould we meet Friday?  I am free at 3 p.m. Friday too.\n\n\n1. Budget\n\t2. Agenda\n\nThanks",
            "OK",
            "שלום Ada, נתראה ביום שני.\nTak 👍🏽! \u{00A0}Vi ses…",
        ]
        for original in texts {
            for suggestion in texts {
                let result = blocks(original, suggestion)
                XCTAssertEqual(Array(read(result, original: true).utf8), Array(original.utf8))
                XCTAssertEqual(Array(read(result).utf8), Array(suggestion.utf8))
                if !original.utf8.elementsEqual(suggestion.utf8) {
                    XCTAssertNotEqual(result, [.same(suggestion)])
                }
            }
        }
    }
}
