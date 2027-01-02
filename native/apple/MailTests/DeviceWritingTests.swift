#if os(macOS)
import XCTest
@testable import Spoke

/// Goes from a request to the edited draft as the composer does. Uses the real library with sample
/// mail in a folder of its own, and a stand-in for the model.
@MainActor
final class DeviceWritingTests: XCTestCase {
    private struct Consent: Encodable, Sendable {
        let op = "deviceModel", action = "consent", accountId = "work", enabled = true
    }

    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-device-" + UUID().uuidString, isDirectory: true)
    private var engine: MailEngine!
    private var writer: DeviceWriting!
    private var suggestion: SuggestionSession!
    private var draft: ComposeDraft!

    override func setUp() async throws {
        engine = try await MailEngine.open(directory: folder, key: Data(repeating: 39, count: 32).base64EncodedString())
        let _: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        try await engine.extensionPerform(Consent())
        draft = try await engine.call(.init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        writer = DeviceWriting(engine: engine, account: "work", model: DeviceModel(check: { nil }) { _, onText in
            try onText(DraftShape.answer)
        })
        suggestion = SuggestionSession()
    }

    override func tearDown() async throws {
        writer?.cancel()
        suggestion?.clear()
        await engine?.shutdown()
        try? FileManager.default.removeItem(at: folder)
    }

    private func edit(_ body: String) {
        draft.body = body
        draft.revision += 1
    }

    /// Asks for a suggestion for this body, and waits until the user can review it.
    private func review(_ body: String, file: StaticString = #filePath, line: UInt = #line) async {
        edit(body)
        let request = SuggestionRequest(draft: draft, threadVersion: nil, action: .write, instruction: "Ask to hold the price")
        suggestion.start(request) { [self] request in try writer.propose(request) { [self] in draft } }
        let deadline = Date().addingTimeInterval(20)
        while suggestion.phase == .streaming, Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertEqual(suggestion.phase, .ready, file: file, line: line)
    }

    private func check(_ snapshot: ComposeDraft, _ reviewed: String) async -> String {
        guard let id = suggestion.request?.id else { return "no suggestion" }
        do {
            try await writer.check(id, snapshot: snapshot, reviewed: reviewed)
            return "accepted"
        } catch { return (error as? MailFailure)?.code ?? "\(error)" }
    }

    /// Edits the draft only if the engine agrees.
    private func accept(_ placement: SuggestionPlacement = .replaceMessage) async -> String {
        let snapshot = draft!, shown = suggestion.split?.ownText ?? "nothing"
        let body = suggestion.preview(placement, into: snapshot, reviewedMessage: shown, threadVersion: nil)
        guard let body else { return "not offered" }
        let result = await check(snapshot, body)
        XCTAssertEqual(draft, snapshot, "Only the composer changes the draft")
        guard result == "accepted" else { return result }
        XCTAssertEqual(suggestion.accept(placement, into: snapshot, reviewedMessage: shown, threadVersion: nil), body)
        edit(body)
        return result
    }

    func testAcceptingKeepsWhatTheEngineKeeps() async {
        for shape in DraftShape.all {
            for (placement, body) in [(SuggestionPlacement.replaceMessage, shape.replaced), (.addBelowMessage, shape.added)] {
                await review(shape.body)
                XCTAssertEqual(suggestion.text, DraftShape.answer, "Only what is new is up for review")
                XCTAssertEqual(suggestion.split?.ownText, shape.own, shape.name)
                let result = await accept(placement)
                XCTAssertEqual(result, "accepted", shape.name)
                XCTAssertEqual(draft.body, body, shape.name)
                XCTAssertEqual(suggestion.undoAcceptance(in: draft)?.body, shape.body, shape.name)
            }
        }
    }

    /// The engine leaves out only the spaces that end the user's last line.
    func testSpacesLineBreaksAndHiddenCharactersInAQuoteStay() async {
        let kept = "\r\n\r\n> Yes?\u{202E} \r\nNo.\u{200B}  \r\n\n"
        for (placement, start) in [(SuggestionPlacement.replaceMessage, ""), (.addBelowMessage, " Mine.\n\n")] {
            let body = " Mine. " + kept
            await review(body)
            let result = await accept(placement)
            XCTAssertEqual(result, "accepted")
            XCTAssertEqual(Array(draft.body.utf8), Array((start + DraftShape.answer + kept).utf8))
            XCTAssertEqual(suggestion.undoAcceptance(in: draft)?.body, body)
        }
    }

    func testAChangedQuoteIsRefused() async {
        for shape in DraftShape.quoting {
            await review(shape.body)
            let changed = DraftShape.withAnotherQuote(shape.body)
            edit(changed)
            var result = await accept()
            XCTAssertEqual(result, "not offered", shape.name)
            for body in [shape.replaced, DraftShape.withAnotherQuote(shape.replaced)] {
                result = await check(draft, body)
                XCTAssertEqual(result, "conflict", shape.name)
            }
            XCTAssertEqual(draft.body, changed, shape.name)
            edit(shape.body)
            result = await accept()
            XCTAssertEqual(result, "accepted", "Taking the edit back is enough")
            XCTAssertEqual(draft.body, shape.replaced, shape.name)
        }
    }

    func testABodyThatDoesNotFitTheDraftIsRefused() async {
        for shape in DraftShape.quoting {
            for body in [DraftShape.withAnotherQuote(shape.replaced), DraftShape.answer, shape.replaced + "\nMore"] {
                await review(shape.body)
                let result = await check(draft, body)
                XCTAssertEqual(result, "conflict", shape.name + ": " + body)
            }
        }
    }

    func testAChangedConversationIsRefused() async throws {
        await review(DraftShape.inlineReply.body)
        let keys = [MailKey(accountId: "work", threadId: "quote")]
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: keys, action: .trash), lane: .write)
        let result = await accept()
        XCTAssertEqual(result, "conflict")
        XCTAssertEqual(draft.body, DraftShape.inlineReply.body)
    }

    func testOriginalDetailPointsBackToTheDraft() {
        let warning = WritingWarning(kind: "originalDetail", text: "Friday")
        XCTAssertEqual(warning.description, "Check that the suggestion keeps “Friday” from the draft.")
    }

    func testAnOfferIsReviewedAsACommitment() {
        let warning = WritingWarning(kind: "commitment", text: "I can collect")
        XCTAssertEqual(warning.description, "Check the commitment “I can collect”.")
    }

    func testEditedReviewPreviewsWithoutConsumingTheProposal() async throws {
        let shape = DraftShape.inlineReply
        await review(shape.body)
        let id = try XCTUnwrap(suggestion.request?.id), snapshot = draft!
        let input = SuggestionReviewInput(draft: snapshot, threadVersion: nil)
        let warnings = try await writer.preview(id, input: input, message: "Please see the attached file.")
        XCTAssertTrue(warnings.contains { $0.kind == "attachment" })
        XCTAssertEqual(draft, snapshot, "Preview leaves the composer unchanged")

        let edited = "Please see the attached document."
        let updated = try await writer.preview(id, input: input, message: edited)
        XCTAssertTrue(updated.contains { $0.kind == "attachment" })
        let split = try XCTUnwrap(suggestion.split?.showing(edited))
        let result = await check(snapshot, split.body(.replaceMessage))
        XCTAssertEqual(result, "accepted", "Warnings remain advisory and preview does not consume the proposal")
        XCTAssertEqual(draft, snapshot)
    }
}

/// The review is built entirely from the request and its response.
@MainActor
final class DeviceSourceTests: XCTestCase {
    private typealias JSON = [String: Any]

    @MainActor
    private final class Engine: AccountEngine {
        var begin: JSON = [
            "accountId": "work", "draftId": "d", "threadId": "quote", "requestId": "r",
            "instructions": "Write.", "prompt": "Reply.", "sourceIds": ["z", "a"],
            "omitted": 0, "withheld": 0, "shortened": false,
            "sources": [
                ["id": "z", "own": true, "text": "First question."],
                ["id": "a", "own": false, "text": "Answer.\n[left out]", "body": "Excluded line.",
                 "attachments": ["private.pdf"]]
            ] as [JSON]
        ]
        var finish: JSON = [
            "proposalId": "p", "message": "Thanks.", "text": "Thanks.",
            "sourceIds": ["z", "a"], "warnings": [String]()
        ]
        var calls = [String]()
        var requests = [JSON]()
        var preview: JSON = ["warnings": [["kind": "amount", "text": "9000"]]]
        var holdPreviews = false
        private(set) var previewCount = 0
        private var waiting: [Int: CheckedContinuation<Void, Never>] = [:]
        private(set) var previewUsesReadWorker = true
        var duringFinish: (() -> Void)?

        func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
            let fields = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as? JSON
            let action = try XCTUnwrap(fields?["action"] as? String)
            calls.append(action)
            requests.append(try XCTUnwrap(fields))
            if action == "finish" { duringFinish?() }
            let answer: JSON
            switch action {
            case "begin": answer = begin
            case "preview":
                if case .read = lane {} else { previewUsesReadWorker = false }
                let index = previewCount
                previewCount += 1
                let result = preview
                if holdPreviews { await withCheckedContinuation { waiting[index] = $0 } }
                answer = result
            case "check":
                var checked = try XCTUnwrap(fields?["draft"] as? JSON)
                checked["revision"] = (checked["revision"] as? Int ?? 0) + 1
                checked["body"] = fields?["message"]
                answer = checked
            default: answer = finish
            }
            return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: answer))
        }

        func finishPreview(_ index: Int) { waiting.removeValue(forKey: index)?.resume() }

        func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {}
    }

    private let engine = Engine()
    private var draft = ComposeDraft(id: "d", accountId: "work", threadId: "quote", body: "Mine.")
    private lazy var writer = DeviceWriting(engine: engine, account: "work", model: DeviceModel(check: { nil }) { _, onText in
        try onText("Thanks.")
    })
    private var requestID: UUID?

    override func tearDown() async throws { writer.cancel() }

    private func review() async throws -> [SuggestionSource] {
        let request = SuggestionRequest(draft: draft, threadVersion: nil, action: .write, instruction: "Reply")
        requestID = request.id
        let stream = try writer.propose(request) { [self] in draft }
        var links = [SuggestionSource]()
        for try await event in stream {
            if case .source(let link) = event { links.append(link) }
        }
        return links
    }

    private func expectConflict(file: StaticString = #filePath, line: UInt = #line) async {
        do {
            _ = try await review()
            XCTFail("Unexpected review", file: file, line: line)
        } catch { XCTAssertEqual((error as? MailFailure)?.code, "conflict", file: file, line: line) }
    }

    func testReviewCallsOutAnyGapInTheSourceText() async throws {
        for key in ["", "omitted", "withheld", "shortened"] {
            engine.begin["omitted"] = key == "omitted" ? 1 : 0
            engine.begin["withheld"] = key == "withheld" ? 1 : 0
            engine.begin["shortened"] = key == "shortened"
            let request = SuggestionRequest(draft: draft, threadVersion: nil, action: .write, instruction: "Reply")
            let stream = try writer.propose(request) { [self] in draft }
            var warnings = [String]()
            for try await event in stream {
                if case .notice(let warning) = event { warnings.append(warning) }
            }
            XCTAssertEqual(warnings.count, key.isEmpty ? 0 : 1)
            writer.cancel()
        }
    }

    func testOnlyTheOrderedExcerptsOpenAndOnlyForThisReview() async throws {
        let long = String(repeating: "Line.\r\n", count: 100) + "[left out]"
        var sources = try XCTUnwrap(engine.begin["sources"] as? [JSON])
        sources[1]["text"] = long
        engine.begin["sources"] = sources
        let links = try await review()
        XCTAssertEqual(engine.calls, ["begin", "finish"])
        XCTAssertEqual(links.map(\.excerpt), ["First question.", long])
        XCTAssertEqual(links.map(\.label), ["You · Message 1", "Correspondent · Message 2"])
        let link = try XCTUnwrap(links.last)
        XCTAssertEqual(writer.source(link, for: draft)?.excerpt, long)
        var altered = link
        altered.excerpt = "Excluded line."
        XCTAssertNil(writer.source(altered, for: draft))
        for other in [ComposeDraft(id: "d", accountId: "personal", threadId: "quote", body: draft.body),
                      ComposeDraft(id: "other", accountId: "work", threadId: "quote", body: draft.body),
                      ComposeDraft(id: "d", accountId: "work", threadId: "other", body: draft.body),
                      ComposeDraft(id: "d", accountId: "work", threadId: "quote", body: draft.body, revision: 1),
                      ComposeDraft(id: "d", accountId: "work", threadId: "quote", body: "Changed.")] {
            XCTAssertNil(writer.source(link, for: other))
        }
        let next = try await review()
        XCTAssertNil(writer.source(link, for: draft))
        writer.cancel()
        let expired = try XCTUnwrap(next.last)
        XCTAssertNil(writer.source(expired, for: draft))
    }

    func testMismatchedOrIncompleteExcerptsNeverReachTheModel() async throws {
        let begin = engine.begin
        let sources = try XCTUnwrap(begin["sources"] as? [JSON])
        let bad: [JSON] = [
            ["accountId": "personal"], ["draftId": "other"], ["threadId": "other"],
            ["omitted": -1], ["withheld": -1], ["instructions": ""], ["prompt": ""],
            ["sources": Array(sources.reversed())], ["sources": [sources[0]]],
            ["sources": [sources[0], sources[0]], "sourceIds": ["z", "z"]],
            ["sources": [sources[0], ["id": "a", "own": false, "text": " \n"] as JSON]]
        ]
        writer = DeviceWriting(engine: engine, account: "work", model: DeviceModel(check: { nil }) { _, _ in
            XCTFail("Invalid source metadata reached the model")
        })
        for replacement in bad {
            engine.begin = begin.merging(replacement) { _, new in new }
            await expectConflict()
        }
        draft.threadId = nil
        engine.begin = begin
        engine.begin["threadId"] = nil
        await expectConflict()
        XCTAssertEqual(engine.calls, Array(repeating: "begin", count: bad.count + 1))
    }

    func testWritingWithoutAThreadNeedsNoSource() async throws {
        draft.threadId = nil
        engine.begin["threadId"] = nil
        engine.begin["sources"] = [JSON]()
        engine.begin["sourceIds"] = [String]()
        engine.finish["sourceIds"] = [String]()
        let links = try await review()
        XCTAssertTrue(links.isEmpty)
    }

    func testFinishMustMatchTheRequestAndCurrentDraft() async {
        for ids in [["a", "z"], ["z"], ["z", "a", "b"], ["z", "z"]] {
            engine.finish["sourceIds"] = ids
            await expectConflict()
        }
        engine.finish["sourceIds"] = ["z", "a"]
        engine.duringFinish = { [unowned self] in draft.revision += 1 }
        await expectConflict()
    }

    private func waitForPreviews(_ count: Int, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(2)
        while engine.previewCount < count, Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertEqual(engine.previewCount, count, file: file, line: line)
    }

    private func expectPreviewConflict(
        _ task: Task<[WritingWarning], Error>, file: StaticString = #filePath, line: UInt = #line
    ) async {
        do {
            _ = try await task.value
            XCTFail("A stale preview succeeded", file: file, line: line)
        } catch { XCTAssertEqual((error as? MailFailure)?.code, "conflict", file: file, line: line) }
    }

    func testPreviewUsesTheFullLiveSnapshotAndCheckStillDecodesABareDraft() async throws {
        draft.attachments = [.init(name: "sample.txt", mime: "text/plain", data: "aGk=")]
        _ = try await review()
        draft.revision += 2
        let id = try XCTUnwrap(requestID), snapshot = draft
        let input = SuggestionReviewInput(draft: snapshot, threadVersion: nil)
        XCTAssertTrue(input.draft.attachments.isEmpty)
        let warnings = try await writer.preview(id, input: input, message: "Pay 9000.")
        XCTAssertEqual(warnings, [.init(kind: "amount", text: "9000")])
        XCTAssertTrue(engine.previewUsesReadWorker)
        let request = try XCTUnwrap(engine.requests.last)
        XCTAssertEqual(request["accountId"] as? String, "work")
        XCTAssertEqual(request["proposalId"] as? String, "p")
        XCTAssertEqual(request["message"] as? String, "Pay 9000.")
        let sent = try JSONDecoder().decode(ComposeDraft.self, from: JSONSerialization.data(withJSONObject: try XCTUnwrap(request["draft"])))
        XCTAssertEqual(sent, snapshot)
        XCTAssertEqual(sent.attachments.first?.data, "aGk=")

        try await writer.check(id, snapshot: snapshot, reviewed: "Pay 9000.")
        XCTAssertEqual(engine.calls, ["begin", "finish", "preview", "check"])
        XCTAssertEqual(draft, snapshot, "Only the composer applies accepted text")
    }

    func testPreviewRejectsAnotherAccountOrThreadVersionWithoutDispatching() async throws {
        _ = try await review()
        let id = try XCTUnwrap(requestID)
        let other = ComposeDraft(id: draft.id, accountId: "personal", threadId: draft.threadId, body: draft.body)
        for input in [SuggestionReviewInput(draft: other, threadVersion: nil),
                      SuggestionReviewInput(draft: draft, threadVersion: "newer")] {
            let task = Task { try await writer.preview(id, input: input, message: "Edited.") }
            await expectPreviewConflict(task)
        }
        XCTAssertEqual(engine.calls, ["begin", "finish"])
    }

    func testOnlyTheLatestPreviewCanSupplyTheEditedSplit() async throws {
        _ = try await review()
        let id = try XCTUnwrap(requestID), snapshot = draft
        let input = SuggestionReviewInput(draft: snapshot, threadVersion: nil)
        engine.holdPreviews = true
        let first = Task { try await writer.preview(id, input: input, message: "First.") }
        await waitForPreviews(1)
        let second = Task { try await writer.preview(id, input: input, message: "Second.") }
        await waitForPreviews(2)
        engine.finishPreview(1)
        _ = try await second.value
        engine.finishPreview(0)
        await expectPreviewConflict(first)
        try await writer.check(id, snapshot: snapshot, reviewed: "Second.")
    }

    func testPreviewRejectsLiveAttachmentChangesAndCancellation() async throws {
        draft.attachments = [.init(name: "sample.txt", mime: "text/plain", data: "aGk=")]
        _ = try await review()
        let id = try XCTUnwrap(requestID)
        let input = SuggestionReviewInput(draft: draft, threadVersion: nil)
        engine.holdPreviews = true
        let changed = Task { try await writer.preview(id, input: input, message: "Edited.") }
        await waitForPreviews(1)
        draft.attachments[0].data = "Ynll"
        engine.finishPreview(0)
        await expectPreviewConflict(changed)

        let cancelled = Task { try await writer.preview(id, input: input, message: "Edited again.") }
        await waitForPreviews(2)
        cancelled.cancel()
        engine.finishPreview(1)
        do {
            _ = try await cancelled.value
            XCTFail("A cancelled check succeeded")
        } catch is CancellationError {} catch { XCTFail("Unexpected error: \(error)") }
    }

    func testDismissalOrANewProposalInvalidatesPendingPreview() async throws {
        for index in 0..<2 {
            _ = try await review()
            let id = try XCTUnwrap(requestID)
            let input = SuggestionReviewInput(draft: draft, threadVersion: nil)
            engine.holdPreviews = true
            let pending = Task { try await writer.preview(id, input: input, message: "Late.") }
            await waitForPreviews(index + 1)
            if index == 0 { writer.cancel() } else { _ = try await review() }
            engine.finishPreview(index)
            await expectPreviewConflict(pending)
        }
    }
}

/// The same for local templates, with the library's own rules in place of a model.
@MainActor
final class TemplateWritingTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("spoke-templates-" + UUID().uuidString, isDirectory: true)
    private var engine: MailEngine!
    private var editor: EditorSession!
    private var suggestion: SuggestionSession!

    override func setUp() async throws {
        engine = try await MailEngine.open(directory: folder, key: Data(repeating: 41, count: 32).base64EncodedString())
        let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        try await engine.perform(.init(op: "setLocalAI", accountId: "work", enabled: true))
        let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        let work = try XCTUnwrap(accounts.first { $0.id == "work" })
        editor = EditorSession(engine: engine, draft: draft, account: work, sender: work.email, existing: false)
        suggestion = SuggestionSession()
    }

    override func tearDown() async throws {
        await engine?.shutdown()
        try? FileManager.default.removeItem(at: folder)
    }

    private func edit(_ body: String) {
        editor.draft.body = body
        editor.draft.revision += 1
    }

    private func review(_ body: String, _ action: SuggestionAction = .write,
                        _ instruction: String = "Reply asking whether they can hold the corrected quote through Friday.",
                        file: StaticString = #filePath, line: UInt = #line) async {
        edit(body)
        let request = SuggestionRequest(draft: editor.draft, threadVersion: nil, action: action, instruction: instruction)
        suggestion.start(request) { [editor] in try await editor!.propose($0) }
        let deadline = Date().addingTimeInterval(20)
        while suggestion.phase == .streaming, Date() < deadline { try? await Task.sleep(for: .milliseconds(2)) }
        XCTAssertEqual(suggestion.phase, .ready, file: file, line: line)
        XCTAssertNotNil(suggestion.split, file: file, line: line)
    }

    private func check(_ snapshot: ComposeDraft, _ body: String) async -> String {
        guard let id = suggestion.request?.id else { return "no suggestion" }
        do {
            try await editor.checkSuggestion(id, snapshot, body)
            return "accepted"
        } catch { return (error as? MailFailure)?.code ?? "\(error)" }
    }

    private func accept(_ placement: SuggestionPlacement) async -> String {
        let snapshot = editor.draft, shown = suggestion.split?.ownText ?? "nothing"
        let body = suggestion.preview(placement, into: snapshot, reviewedMessage: shown, threadVersion: nil)
        guard let body else { return "not offered" }
        let result = await check(snapshot, body)
        XCTAssertEqual(editor.draft, snapshot, "Only the composer changes the draft")
        guard result == "accepted" else { return result }
        XCTAssertEqual(suggestion.accept(placement, into: snapshot, reviewedMessage: shown, threadVersion: nil), body)
        edit(body)
        editor.cancelSuggestion()
        return result
    }

    func testAcceptingKeepsWhatTheEngineKeeps() async {
        for shape in DraftShape.all {
            for (placement, body) in [(SuggestionPlacement.replaceMessage, shape.replaced), (.addBelowMessage, shape.added)] {
                await review(shape.body)
                let text = suggestion.text
                XCTAssertTrue(text.contains("650"), text)
                XCTAssertFalse(text.contains("\n"), "Nothing that stays comes along: " + text)
                XCTAssertEqual(suggestion.split?.ownText, shape.own, shape.name)
                let result = await accept(placement)
                XCTAssertEqual(result, "accepted", shape.name)
                XCTAssertEqual(editor.draft.body, body.replacingOccurrences(of: DraftShape.answer, with: text), shape.name)
                XCTAssertEqual(suggestion.undoAcceptance(in: editor.draft)?.body, shape.body, shape.name)
                XCTAssertFalse(editor.inOutbox)
            }
        }
    }

    func testSourceShowsCurrentSuggestionIncludingPendingEdits() async throws {
        await review(DraftShape.inlineReply.body)
        let snapshot = editor.draft
        let request = try XCTUnwrap(suggestion.request?.id)
        let link = try XCTUnwrap(suggestion.sources.first)
        editor.showSource(link, review: suggestion, request: request)
        let opened = try XCTUnwrap(editor.source)
        XCTAssertEqual(opened.record?.id, link.messageId)
        XCTAssertTrue(suggestion.reviewText.contains("650"))
        XCTAssertEqual(editor.sourceSuggestion(opened, threadVersion: nil), suggestion.reviewText)
        editor.source = nil

        suggestion.beginEditing()
        let edit = try XCTUnwrap(suggestion.editID)
        let input = SuggestionReviewInput(draft: snapshot, threadVersion: nil)
        let wording = "Can you hold the $625 price?\n\nThanks."
        suggestion.edit(wording, editor: edit, for: input) { _, _, _ in [] }
        editor.showSource(link, review: suggestion, request: request)
        let edited = try XCTUnwrap(editor.source)
        XCTAssertEqual(suggestion.editCheck, .checking)
        XCTAssertEqual(editor.sourceSuggestion(edited, threadVersion: nil), wording)
        XCTAssertNil(editor.sourceSuggestion(opened, threadVersion: nil))
        suggestion.edit(" \n", editor: edit, for: input) { _, _, _ in [] }
        XCTAssertNil(editor.sourceSuggestion(edited, threadVersion: nil))
        XCTAssertEqual(editor.draft, snapshot)
        XCTAssertFalse(editor.inOutbox)
    }

    func testSourceRejectsMismatchedAndRetiredReviews() async throws {
        await review(DraftShape.inlineReply.body)
        let request = try XCTUnwrap(suggestion.request?.id)
        let link = try XCTUnwrap(suggestion.sources.first)
        var altered = link
        altered.excerpt += "Unrelated."
        editor.showSource(altered, review: suggestion, request: request)
        XCTAssertNil(editor.source)
        editor.showSource(link, review: suggestion, request: UUID())
        XCTAssertNil(editor.source)

        let snapshot = editor.draft
        editor.showSource(link, review: suggestion, request: request)
        let opened = try XCTUnwrap(editor.source)
        XCTAssertNil(editor.sourceSuggestion(opened, threadVersion: "new message"))
        editor.draft = ComposeDraft(id: snapshot.id, accountId: "personal", threadId: snapshot.threadId,
                                    subject: snapshot.subject, body: snapshot.body)
        XCTAssertNil(editor.sourceSuggestion(opened, threadVersion: nil))
        editor.source = nil
        editor.showSource(link, review: suggestion, request: request)
        XCTAssertNil(editor.source)
        editor.draft = snapshot
        editor.showSource(link, review: suggestion, request: request)
        let reopened = try XCTUnwrap(editor.source)
        suggestion.clear()
        XCTAssertNil(editor.sourceSuggestion(reopened, threadVersion: nil))
        editor.cancelSuggestion()
        XCTAssertNil(editor.source)
    }

    /// Unlike the device route, this one also keeps the spaces that end the user's last line.
    func testSpacesLineBreaksAndHiddenCharactersInAQuoteStay() async {
        let kept = " \r\n\r\n> Yes?\u{202E} \r\nNo.\u{200B}  \r\n\n"
        for (placement, start) in [(SuggestionPlacement.replaceMessage, ""), (.addBelowMessage, " Mine.\n\n")] {
            let body = " Mine." + kept
            await review(body)
            let text = suggestion.text
            let result = await accept(placement)
            XCTAssertEqual(result, "accepted")
            XCTAssertEqual(Array(editor.draft.body.utf8), Array((start + text + kept).utf8))
            XCTAssertEqual(suggestion.undoAcceptance(in: editor.draft)?.body, body)
        }
    }

    /// The user's text keeps its line breaks. What nobody can see in it is not put back.
    func testAShortenedTextIsWhatTheUserSees() async {
        let own = "We need it\r\nin order to \u{2067}print\u{2069}.", shape = DraftShape.inlineReply
        let body = own + shape.shared + shape.below
        await review(body, .shorten, "")
        XCTAssertEqual(Array(suggestion.text.utf8), Array("We need it\r\nto print.".utf8))
        let result = await accept(.replaceMessage)
        XCTAssertEqual(result, "accepted")
        XCTAssertEqual(editor.draft.body, "We need it\r\nto print." + shape.shared + shape.below)
        XCTAssertEqual(suggestion.undoAcceptance(in: editor.draft)?.body, body)
    }

    func testAnotherBodyOrDraftIsRefused() async {
        for shape in DraftShape.quoting {
            await review(shape.body)
            for body in [suggestion.text, DraftShape.withAnotherQuote(shape.body), shape.body, ""] {
                let result = await check(editor.draft, body)
                XCTAssertEqual(result, "conflict", shape.name + ": " + body)
            }
            let changed = shape.body + " "
            edit(changed)
            let result = await accept(.replaceMessage)
            XCTAssertEqual(result, "not offered", shape.name)
            XCTAssertEqual(editor.draft.body, changed, shape.name)
        }
    }

    func testAChangedConversationIsRefused() async throws {
        let shape = DraftShape.inlineReply
        await review(shape.body)
        let keys = [MailKey(accountId: "work", threadId: "quote")]
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: keys, action: .trash), lane: .write)
        let result = await accept(.addBelowMessage)
        XCTAssertNotEqual(result, "accepted")
        XCTAssertEqual(editor.draft.body, shape.body)
    }
}
#endif
