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
        XCTAssertEqual(session.undoAcceptance(in: draft)?.body, before)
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

    func testLateSuggestionRequiresTheExactEditAndKeepsTheCurrentQuote() async throws {
        let original = "Caf\u{e9}", edited = "Cafe\u{301}"
        var draft = reply(original + "\n\n> Friday?")
        begin(draft)
        feed.yield(.text("How about "))
        await wait { self.session.text == "How about " }
        draft.body = edited + "\n\n> Monday?"
        feed.yield(.text("noon?"))
        feed.finish()
        await wait { self.session.phase == .ready }

        XCTAssertEqual(session.fit(with: draft, threadVersion: "v1"), .draftEdited)
        XCTAssertNil(session.accept(.replaceMessage, into: draft, reviewedMessage: original, threadVersion: "v1"))
        let added = try XCTUnwrap(session.accept(
            .addBelowMessage, into: draft, reviewedMessage: edited, threadVersion: "v1"))
        XCTAssertEqual(Array(added.utf8), Array((edited + "\n\nHow about noon?\n\n> Monday?").utf8))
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

    func testChangedRecipientsMakeASuggestionUnusableUntilTheyAreRestored() async {
        let draft = reply("")
        let stream = stream!
        session.start(
            SuggestionRequest(draft: draft, threadVersion: "v1", action: .write, instruction: ""), for: draft
        ) { _ in stream }
        feed.yield(.text("Hi Dana, USD 650 works."))
        await wait { !self.session.text.isEmpty }
        var others = [draft, draft, draft]
        others[0].to = "robin@example.com"
        others[1].cc = "robin@example.com"
        others[2].bcc = "robin@example.com"
        let reason = SuggestionFit.outdated("The recipients changed. Ask for a new suggestion.")
        XCTAssertEqual(session.fit(with: others[0], threadVersion: "v1"), reason, "Changed while it was written")
        feed.finish()
        await wait { self.session.phase == .ready }

        for other in others {
            XCTAssertEqual(session.fit(with: other, threadVersion: "v1"), reason)
            XCTAssertNil(session.accept(.replaceMessage, into: other, reviewedMessage: "", threadVersion: "v1"))
        }
        // The subject, files and times may change during a review.
        var edited = draft
        edited.subject = "Quote"
        edited.sendAt = 4_000_000_000
        XCTAssertEqual(session.fit(with: edited, threadVersion: "v1"), .unchanged)
        XCTAssertEqual(
            session.accept(.replaceMessage, into: draft, reviewedMessage: "", threadVersion: "v1"),
            "Hi Dana, USD 650 works.")
    }

    func testAskingAgainKeepsUndoForTheReplacedText() async {
        var draft = reply("My own words")
        begin(draft)
        feed.yield(.text("Suggested"))
        feed.finish()
        await wait { self.session.phase == .ready }
        draft.body = session.accept(
            .replaceMessage, into: draft, reviewedMessage: "My own words", threadVersion: "v1")!

        (stream, feed) = Stream.makeStream()
        begin(draft)
        feed.yield(.text("Another"))
        await wait { self.session.text == "Another" }
        session.clear()
        XCTAssertEqual(session.undoAcceptance(in: draft)?.body, "My own words")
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

    func testCancelledHandlerCannotFinishARetryWithTheSameRequestID() async {
        let request = SuggestionRequest(draft: reply("Mine"), threadVersion: "v1", action: .write, instruction: "")
        for fails in [false, true] {
            var release: CheckedContinuation<Void, Never>?
            var returned = false
            session.start(request) { _ in
                await withCheckedContinuation { release = $0 }
                returned = true
                if fails { throw CancellationError() }
                return Stream {
                    $0.yield(.source(SuggestionSource(messageId: "old", label: "Dana", excerpt: "Old quote")))
                    $0.yield(.reviewText("Old answer"))
                    $0.finish()
                }
            }
            await wait { release != nil }
            session.stop()
            let (retry, output) = Stream.makeStream()
            session.start(request) { _ in retry }
            output.yield(.text("New"))
            await wait { self.session.text == "New" }
            release?.resume()
            await wait { returned }
            output.yield(.text(" answer"))
            output.finish()
            await wait { self.session.phase != .streaming }
            XCTAssertEqual(session.phase, .ready)
            XCTAssertEqual(session.text, "New answer")
            XCTAssertTrue(session.sources.isEmpty)
        }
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

/// Editing a suggestion before it is accepted. All drafts and checks here are made up.
@MainActor
final class SuggestionEditingTests: XCTestCase {
    private static let kept = "\r\n\r\n-- \nSam\u{308}\t \n\n> USD 650? \n"
    private var session: SuggestionSession!

    override func setUp() async throws { session = SuggestionSession() }

    /// Checks that end only when the test says so, even if they were canceled.
    @MainActor private final class Checker {
        private(set) var calls: [(id: UUID, input: SuggestionReviewInput, text: String)] = []
        private var waiting: [Int: CheckedContinuation<[String], Error>] = [:]

        func check(_ id: UUID, _ input: SuggestionReviewInput, _ text: String) async throws -> [String] {
            calls.append((id, input, text))
            let index = calls.count - 1
            return try await withCheckedThrowingContinuation { waiting[index] = $0 }
        }
        func finish(_ index: Int, _ result: Result<[String], Error> = .success([])) {
            waiting.removeValue(forKey: index)?.resume(with: result)
        }
    }

    private struct Refused: Error {}

    private func wait(
        until condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line
    ) async {
        let deadline = Date().addingTimeInterval(2)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    /// Long enough for a late result to do harm.
    private func settle() async { try? await Task.sleep(for: .milliseconds(20)) }

    private func reply(_ own: String = "Mine.") -> ComposeDraft {
        ComposeDraft(id: "d1", accountId: "work", threadId: "t1", to: "dana@example.com", body: own + Self.kept)
    }

    private func suggest(
        _ message: String, for draft: ComposeDraft, notice: String? = nil, source: SuggestionSource? = nil
    ) async throws {
        let split = try XCTUnwrap(DraftSplit(of: draft.body, message: message, text: message + Self.kept))
        session.start(SuggestionRequest(draft: draft, threadVersion: "v1", action: .shorten, instruction: "")) { _ in
            AsyncThrowingStream {
                $0.yield(.split(split))
                $0.yield(.question("Old note"))
                if let notice { $0.yield(.notice(notice)) }
                if let source { $0.yield(.source(source)) }
                $0.finish()
            }
        }
        await wait { self.session.phase == .ready }
    }

    private func input(_ draft: ComposeDraft, _ version: String = "v1") -> SuggestionReviewInput {
        SuggestionReviewInput(draft: draft, threadVersion: version)
    }

    private func preview(_ draft: ComposeDraft, _ version: String = "v1") -> String? {
        session.preview(.replaceMessage, into: draft, reviewedMessage: "Mine.", threadVersion: version)
    }

    private func edit(_ text: String, _ draft: ComposeDraft, _ checker: Checker, after delay: Duration = .zero) {
        guard let editor = session.editID else { return XCTFail("No active editor") }
        session.edit(text, editor: editor, for: input(draft), after: delay, using: checker.check)
    }

    func testAnEditIsAcceptedOnlyAfterDoneAndItsCheck() async throws {
        var draft = reply()
        let before = draft.body, checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        XCTAssertFalse(session.isAcceptable, "Opening the editor blocks every way to accept")
        XCTAssertNil(preview(draft))

        edit("Edited", draft, checker)
        XCTAssertEqual(session.editCheck, .checking)
        XCTAssertEqual(session.questions, [], "Notes about the old text are gone")
        await wait { checker.calls.count == 1 }
        session.finishEditing()
        XCTAssertTrue(session.isReviewable)
        XCTAssertNil(session.accept(.replaceMessage, into: draft, reviewedMessage: "Mine.", threadVersion: "v1"))

        checker.finish(0, .success(["Check the amount", "Check the amount"]))
        await wait { self.session.isAcceptable }
        XCTAssertEqual(session.questions, ["Check the amount"])
        XCTAssertEqual(draft.body, before)
        let body = try XCTUnwrap(session.accept(
            .replaceMessage, into: draft, reviewedMessage: "Mine.", threadVersion: "v1"))
        XCTAssertEqual(Array(body.utf8), Array(("Edited" + Self.kept).utf8))
        XCTAssertFalse(session.isEdited)
        draft.body = body
        XCTAssertEqual(session.undoAcceptance(in: draft).map { Array($0.body.utf8) }, Array(before.utf8))
    }

    func testComparisonIncludesTheExactNewlinesThatWillBeApplied() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        edit("Mine.\n", draft, checker)
        session.finishEditing()
        await wait { checker.calls.count == 1 }
        checker.finish(0)
        await wait { self.session.isAcceptable }
        XCTAssertEqual(session.reviewText, "Mine.\n")
        XCTAssertEqual(preview(draft), session.reviewText + Self.kept)
        let comparison = SuggestionComparison(original: "Mine.", suggestion: session.reviewText)
        XCTAssertNotEqual(comparison.blocks, [.same("Mine.")])
    }

    func testUndoOnlyAcceptsTheSameAccountAndExactAppliedBytes() {
        var current = reply()
        let before = current.body
        session.accepted("Caf\u{e9}", into: current)
        current.body = "Cafe\u{301}"
        XCTAssertNil(session.undoAcceptance(in: current))
        current.body = "Caf\u{e9}"
        let other = ComposeDraft(id: current.id, accountId: "personal", body: current.body)
        XCTAssertNil(session.undoAcceptance(in: other))
        XCTAssertEqual(session.undoAcceptance(in: current)?.body, before)
    }

    func testUndoSuggestionRestoresLinkAndPhotoWithoutRevertingOtherEdits() throws {
        var current = reply("Map \u{fffc}")
        let signature = "Sam\u{308}"
        let file = ComposeAttachment(name: "spot.png", mime: "image/png", data: "YQ==")
        current.attachments = [file]
        current.formatting = [
            DraftFormat(start: 0, length: 3, link: "https://example.test/"),
            DraftFormat(start: 4, length: 1, image: 0),
            DraftFormat(style: 1).at((current.body as NSString).range(of: signature)),
        ]
        let original = current
        let newBody = "Go north" + Self.kept
        session.accepted(newBody, into: current)
        current.body = newBody
        XCTAssertEqual(current.formatting, [DraftFormat(style: 1).at((newBody as NSString).range(of: signature))])
        XCTAssertEqual(current.attachments, [file])
        current.subject = "Route"
        var changed = current
        changed.attachments.removeAll()
        XCTAssertNil(session.undoAcceptance(in: changed))
        changed = current
        changed.formatting = nil
        XCTAssertNil(session.undoAcceptance(in: changed))
        let restored = try XCTUnwrap(session.undoAcceptance(in: current))
        XCTAssertEqual(restored.body, original.body)
        XCTAssertEqual(restored.formatting, original.formatting)
        XCTAssertEqual(restored.attachments, original.attachments)
        XCTAssertEqual(restored.subject, "Route")
    }

    func testDoneWithoutAChangeNeedsNoCheck() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        edit("Suggested", draft, checker)
        session.finishEditing()
        XCTAssertFalse(session.isEdited)
        XCTAssertEqual(session.questions, ["Old note"])
        XCTAssertEqual(preview(draft), "Suggested" + Self.kept)
        XCTAssertTrue(checker.calls.isEmpty)
    }

    func testTypingChecksOnlyTheLastTextAndLateAnswersAreIgnored() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        edit("E", draft, checker, after: .seconds(30))
        edit("Ed", draft, checker, after: .seconds(30))
        edit("First", draft, checker)
        await wait { checker.calls.count == 1 }
        edit("Second", draft, checker)
        await wait { checker.calls.count == 2 }
        XCTAssertEqual(checker.calls.map(\.text), ["First", "Second"])

        session.finishEditing()
        checker.finish(0, .success(["Late"]))
        await settle()
        XCTAssertEqual(session.editCheck, .checking)
        XCTAssertNil(preview(draft))
        checker.finish(1)
        await wait { self.session.isAcceptable }
        XCTAssertEqual(session.questions, [])
        XCTAssertEqual(preview(draft), "Second" + Self.kept)
    }

    func testWarningRefreshKeepsSourceNoticesAndExcerpts() async throws {
        let draft = reply(), checker = Checker()
        let notice = "Some text was left out. Check the conversation for later corrections."
        let source = SuggestionSource(messageId: "excerpt", label: "Correspondent", excerpt: "USD 650.\n[left out]")
        try await suggest("Suggested", for: draft, notice: notice, source: source)
        XCTAssertEqual(session.sources, [source])
        session.beginEditing()
        edit("Edited", draft, checker)
        XCTAssertEqual(session.questions, [], "Warnings for the original reply disappear immediately")
        XCTAssertEqual(session.notices, [notice])
        await wait { checker.calls.count == 1 }
        checker.finish(0, .success(["Check the new amount", "Check the new amount"]))
        session.finishEditing()
        await wait { self.session.isAcceptable }
        XCTAssertEqual(session.questions, ["Check the new amount"])
        XCTAssertEqual(session.notices, [notice])
        XCTAssertEqual(session.sources, [source])

        session.clear()
        XCTAssertTrue(session.notices.isEmpty)
    }

    func testDismissalIgnoresAPendingWarningResponse() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft, notice: "Source omitted.")
        session.beginEditing()
        edit("Edited", draft, checker)
        await wait { checker.calls.count == 1 }
        session.clear()
        checker.finish(0, .success(["Late warning"]))
        await settle()
        XCTAssertEqual(session.phase, .idle)
        XCTAssertEqual(session.text, "")
        XCTAssertTrue(session.questions.isEmpty)
        XCTAssertTrue(session.notices.isEmpty)
    }

    func testALateAnswerCannotChangeALaterSuggestion() async throws {
        let draft = reply()
        for result in [Result<[String], Error>.success(["Late"]), .failure(Refused())] {
            let checker = Checker()
            try await suggest("First", for: draft)
            session.beginEditing()
            edit("Edited", draft, checker)
            await wait { checker.calls.count == 1 }

            let first = try XCTUnwrap(session.editID)
            session.clear()
            try await suggest("Second", for: draft)
            session.beginEditing()
            checker.finish(0, result)
            await settle()
            session.edit("From the old editor", editor: first, for: input(draft), using: checker.check)
            XCTAssertTrue(session.isEditing)
            session.finishEditing()
            XCTAssertEqual(session.text, "Second")
            XCTAssertEqual(session.questions, ["Old note"])
            XCTAssertEqual(session.editCheck, .passed)
            XCTAssertFalse(session.isEditing)
            XCTAssertEqual(preview(draft), "Second" + Self.kept)
        }
    }

    func testRetiringADeviceProposalKeepsOnlyTheEditForCopying() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        let edited = "My revised answer.\n"
        edit(edited, draft, checker)
        session.finishEditing()
        await wait { checker.calls.count == 1 }
        checker.finish(0)
        await wait { self.session.isAcceptable }

        session.retireDeviceProposal()
        XCTAssertEqual(session.phase, .recovery)
        XCTAssertEqual(Array(session.reviewText.utf8), Array(edited.utf8))
        XCTAssertNil(session.request)
        XCTAssertNil(session.split)
        XCTAssertTrue(session.sources.isEmpty)
        XCTAssertFalse(session.isAcceptable)
        XCTAssertFalse(session.canEdit)
        XCTAssertNil(preview(draft))
        XCTAssertEqual(ComposerSendHold(session.phase, isShown: true, hasText: true), .reviewing)
        XCTAssertNil(session.accept(.replaceMessage, into: draft, reviewedMessage: "Mine.", threadVersion: "v1"))
        session.clear()
        XCTAssertEqual(session.text, "")
        XCTAssertEqual(session.phase, .idle)
    }

    func testAFailedCheckKeepsTheEditAndCanBeRepeated() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        edit("Edited", draft, checker)
        session.finishEditing()
        await wait { checker.calls.count == 1 }
        checker.finish(0, .failure(Refused()))
        await wait { self.session.editCheck == .failed }
        XCTAssertEqual(session.text, "Edited")
        XCTAssertTrue(session.isReviewable)
        XCTAssertNil(preview(draft))

        session.recheck(for: input(draft), after: .zero, using: checker.check)
        await wait { checker.calls.count == 2 }
        checker.finish(1)
        await wait { self.session.isAcceptable }
        XCTAssertEqual(preview(draft), "Edited" + Self.kept)
    }

    func testACheckIsGoodForOneDraftAndThread() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        edit("See the attached file", draft, checker)
        session.finishEditing()
        await wait { checker.calls.count == 1 }
        checker.finish(0)
        await wait { self.session.isAcceptable }

        var other = draft
        other.cc = "sam@example.com"
        XCTAssertNil(preview(other))
        other = draft
        other.body = "Mine, changed." + Self.kept
        XCTAssertNil(preview(other))
        XCTAssertNil(preview(draft, "v2"))
        XCTAssertNotNil(preview(draft))

        // Nothing is asked about a draft that the suggestion no longer fits.
        session.recheck(for: input(other), after: .zero, using: checker.check)
        XCTAssertEqual(session.editCheck, .waiting)
        XCTAssertFalse(session.isAcceptable)
        XCTAssertEqual(session.text, "See the attached file")
        await settle()
        XCTAssertEqual(checker.calls.count, 1)

        session.recheck(for: input(draft), after: .zero, using: checker.check)
        await wait { checker.calls.count == 2 }
        checker.finish(1)
        await wait { self.session.isAcceptable }
        XCTAssertNotNil(preview(draft), "Taking the change back is enough")
    }

    func testAnEditIsNotCheckedForOtherRecipients() async throws {
        let draft = reply(), checker = Checker()
        let split = try XCTUnwrap(DraftSplit(of: draft.body, message: "Suggested", text: "Suggested" + Self.kept))
        session.start(
            SuggestionRequest(draft: draft, threadVersion: "v1", action: .shorten, instruction: ""), for: draft
        ) { _ in AsyncThrowingStream { $0.yield(.split(split)); $0.finish() } }
        await wait { self.session.phase == .ready }
        session.beginEditing()
        var other = draft
        other.to = "robin@example.com"
        edit("Edited", other, checker)
        XCTAssertEqual(session.editCheck, .waiting)
        await settle()
        XCTAssertTrue(checker.calls.isEmpty)
        XCTAssertEqual(session.text, "Edited")
    }

    func testTextThatCannotBeCheckedIsRefused() async throws {
        let draft = reply(), checker = Checker()
        try await suggest("Suggested", for: draft)
        session.beginEditing()
        for text in [" \n", String(repeating: "a", count: SuggestionSession.maximumEditedLength + 1)] {
            edit(text, draft, checker)
            guard case .invalid = session.editCheck else { return XCTFail("Not refused") }
        }
        await settle()
        XCTAssertTrue(checker.calls.isEmpty)
        edit("", draft, checker)
        session.finishEditing()
        XCTAssertTrue(session.isReviewable && session.canEdit, "Empty text can still be edited")
        XCTAssertNil(preview(draft))

        session.beginEditing()
        edit("pay\u{202E} 650", draft, checker)
        XCTAssertEqual(session.text, "pay 650")
        session.clear()
    }

    func testOnlyADividedAndFinishedSuggestionCanBeEdited() async {
        session.start(SuggestionRequest(draft: reply(), threadVersion: "v1", action: .write, instruction: "")) { _ in
            AsyncThrowingStream { $0.yield(.text("Suggested")); $0.finish() }
        }
        session.beginEditing()
        XCTAssertFalse(session.isEditing)
        await wait { self.session.phase == .ready }
        session.beginEditing()
        XCTAssertFalse(session.isEditing)
        XCTAssertTrue(session.isAcceptable)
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
