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

    func testDisclosureSaysWhatIsAndIsNotLeftOut() throws {
        let access = ComposerAIAccess.allowed(destination: "Example AI", sharedContext: "this thread")
        let plain = try XCTUnwrap(access.disclosure(for: "Hi"))
        for part in ["Example AI", "this thread", "what you ask for", "A signature without that line counts as your text"] {
            XCTAssertTrue(plain.contains(part), part)
        }
        XCTAssertFalse(plain.contains("quoted lines"))
        XCTAssertTrue(try XCTUnwrap(access.disclosure(for: "Yes\n> Friday?\nFriday")).contains("quoted lines in it"))
        XCTAssertNil(ComposerAIAccess.off.disclosure(for: "Hi"))
    }

    func testAssistanceIsOffByDefault() {
        XCTAssertEqual(ComposerAssistance().access, .off)
        XCTAssertNil(ComposerAssistance().request)
    }
}

final class TextChangeTests: XCTestCase {
    func testChangesRebuildBothTexts() {
        let old = "We can pay USD 800 by Friday.\nThanks", new = "We could pay USD 650 by Friday.\n\nThanks, Sam"
        let changes = TextChange.between(old, new)
        XCTAssertEqual(changes.map { change -> String in
            switch change { case .same(let text), .removed(let text): return text; case .added: return "" }
        }.joined(), old)
        XCTAssertEqual(changes.map { change -> String in
            switch change { case .same(let text), .added(let text): return text; case .removed: return "" }
        }.joined(), new)
        XCTAssertTrue(changes.contains(.removed("800 ")))
        XCTAssertTrue(changes.contains(.added("650 ")))
    }
}
