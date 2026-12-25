import XCTest
@testable import Spoke

/// A reply from the paired computer: nothing leaves without an approval, nothing outlives a change,
/// and only the user puts text into the draft.
@MainActor
final class PairingWriterTests: PairingTestCase {
    private static let rest = "\n\n-- \nBest,\nAlex Chen\n\nOn 3 June, maya@paper.example wrote:\n> It is USD 650."

    private let library = PairingLibrary()
    private let world = PairingWorld()
    private lazy var center = PairingCenter(engine: library, host: world.host)
    /// The composer. Nil while the draft can't be edited.
    private var draft: ComposeDraft? = ComposeDraft(
        id: "d1", accountId: "work", threadId: "quote", to: "maya@paper.example", subject: "Quote",
        body: "Thanks Maya." + rest, attachments: [ComposeAttachment(name: "a.txt", mime: "text/plain", data: "QQ==")], revision: 4)
    private var log = [String]()
    private var saveFails = false

    override func setUp() async throws {
        library.devices = [PairingLibrary.device("Mac123", name: "Spoke desktop")]
        library.permissions = ["work"]
        library.thread = try ["q1", "q2"].map(Self.message)
    }

    private static func message(_ id: String) throws -> MailMessage {
        let fields: [String: Any] = [
            "id": id, "accountId": "work", "threadId": "quote", "internetId": id, "inReplyTo": "", "references": [], "from": "maya@paper.example",
            "senderName": "Maya", "subject": "Quote", "body": "It is USD 650.", "revision": "1", "to": [], "cc": [], "at": 1_790_000_000,
            "attachments": [], "labels": [], "unread": false, "starred": false, "folder": "inbox",
        ]
        return try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    private func opened() async throws -> PairedWriter {
        let writer = PairedWriter(account: PairingPhoneTests.work, center: center, save: {
            self.log.append("save:\(self.library.actions.contains("prepare"))")
            if self.saveFails { throw MailFailure(code: "conflict") }
        }, draft: { self.draft })
        writer.open()
        try await eventually("opens") { writer.access != .loading && !writer.isChecking }
        writer.instruction = "Ask them to hold the quote."
        return writer
    }

    private func previewed() async throws -> PairedWriter {
        let writer = try await opened()
        writer.prepare()
        try await eventually("shows the request") { writer.canSend }
        return writer
    }

    private func sending() async throws -> PairedWriter {
        library.holds = ["sendRequest"]
        let writer = try await previewed()
        let before = requests
        writer.send(try XCTUnwrap(writer.preview))
        try await eventually("asks") { self.requests > before }
        return writer
    }

    private func reviewed() async throws -> PairedWriter {
        let writer = try await previewed()
        writer.send(try XCTUnwrap(writer.preview))
        try await eventually("answers") { writer.canAccept }
        return writer
    }

    private var requests: Int { library.actions.filter { $0 == "sendRequest" }.count }

    /// Everything that reached the library, without what only looks.
    private var steps: [String] {
        library.calls.filter { !["status", "reachability"].contains($0.action) && !($0.action == "permission" && $0.fields["enabled"] == nil) }.map(\.action)
    }

    // MARK: Mailbox

    func testTheFirstUseAsksForThisMailbox() async throws {
        library.permissions = ["personal"]
        let writer = try await opened()
        XCTAssertEqual(writer.access, .off)
        writer.prepare()
        try await settle()
        XCTAssertEqual(steps, [])
        XCTAssertTrue(log.isEmpty)

        writer.allow()
        try await eventually("allows") { writer.access == .on }
        XCTAssertEqual(library.permissions, ["personal", "work"])
        // Allowing the mailbox approves no request.
        XCTAssertEqual(steps, ["permission"])
    }

    func testWithoutAComputerNothingCanBeAsked() async throws {
        library.devices = []
        let unpaired = try await opened()
        XCTAssertEqual(unpaired.access, .unpaired)
        XCTAssertFalse(library.actions.contains("permission"))
        unpaired.prepare()
        unpaired.close()
        library.enabled = false
        let off = try await opened()
        XCTAssertEqual(off.access, .unpaired)
        off.prepare()
        try await settle()
        XCTAssertFalse(library.actions.contains("prepare"))
    }

    func testTurningTheMailboxOffEndsAWaitingRequest() async throws {
        let writer = try await sending()
        writer.turnOff()
        XCTAssertEqual(writer.step, .task)
        try await eventually("turns off") { writer.access == .off && self.world.awake == 0 }
        XCTAssertTrue(library.permissions.isEmpty)
    }

    func testAChoiceMadeInTheSettingsEndsAWaitingRequest() async throws {
        let writer = try await sending()
        let settings = PhonePairing(center: center, accounts: [PairingPhoneTests.work]) { .missing }
        settings.open()
        try await eventually("opens") { settings.allowed["work"] == true && !settings.isBusy }
        settings.allow(false, PairingPhoneTests.work)
        try await eventually("ends") { writer.step == .task && writer.access == .off }
        XCTAssertNotNil(writer.notice)
        XCTAssertNil(writer.proposal)
    }

    func testRemovingTheComputerEndsAReview() async throws {
        let writer = try await reviewed()
        let original = try XCTUnwrap(writer.preview?.device)
        let settings = PhonePairing(center: center, accounts: []) { .missing }
        settings.open()
        try await eventually("opens") { settings.computer != nil && !settings.isBusy }
        settings.remove(try XCTUnwrap(settings.computer))
        try await eventually("ends") { writer.isSpent && writer.access == .unpaired }
        XCTAssertFalse(writer.canAccept)
        // What was written stays readable.
        XCTAssertEqual(writer.text, library.answer)
        XCTAssertEqual(writer.answeredBy, original)
        library.devices = [PairingLibrary.device("Mac456", name: "Another Mac")]
        writer.reload()
        try await eventually("pairs another computer") { writer.computer?.tag == "Mac456" }
        XCTAssertEqual(writer.answeredBy, original)
        writer.restart()
        XCTAssertNil(writer.answeredBy)
    }

    // MARK: Request

    func testNothingLeavesBeforeTheUserApprovesTheRequestOnScreen() async throws {
        let writer = try await previewed()
        try await settle()
        XCTAssertEqual(steps, ["prepare"])
        XCTAssertEqual(log, ["save:false"], "The draft is saved first")
        XCTAssertEqual(writer.preview?.brief.instruction, "Ask them to hold the quote.")
        XCTAssertEqual(writer.preview?.device.tag, "Mac123")
        XCTAssertEqual(library.calls.last { $0.action == "prepare" }?.fields["instruction"] as? String, "Ask them to hold the quote.")

        let shown = try XCTUnwrap(writer.preview)
        writer.send(shown)
        writer.send(shown)
        try await eventually("answers") { writer.canAccept }
        XCTAssertEqual(steps, ["prepare", "approveRequest", "sendRequest"])
        XCTAssertEqual(writer.text, library.answer)
        XCTAssertEqual(writer.sources.map(\.id), ["q1"])
        XCTAssertEqual(writer.proposal?.warnings.count, 1)
        XCTAssertEqual(world.awake, 0)
    }

    func testAnotherRequestThanTheOneOnScreenIsNotSent() async throws {
        let writer = try await previewed()
        let first = try XCTUnwrap(writer.preview)
        writer.stop()
        XCTAssertNil(writer.notice)
        writer.send(first)
        try await eventually("is dropped") { self.steps.last == "dismiss" }

        writer.prepare()
        try await eventually("shows another") { writer.canSend }
        XCTAssertNotEqual(writer.preview, first)
        writer.send(first)
        XCTAssertEqual(writer.step, .preview)
        try await settle()
        XCTAssertFalse(library.actions.contains("approveRequest"))
    }

    func testSendingNeedsAConnection() async throws {
        library.reachability = "offline"
        let writer = try await opened()
        writer.prepare()
        try await eventually("shows the request") { writer.step == .preview && !writer.isChecking }
        XCTAssertFalse(writer.canSend)
        writer.send(try XCTUnwrap(writer.preview))
        try await settle()
        XCTAssertFalse(library.actions.contains("approveRequest"))
        library.reachability = "online"
        writer.checkConnection()
        try await eventually("can send") { writer.canSend }
    }

    func testADraftThatCantBeSavedOrEditedIsNotUsed() async throws {
        saveFails = true
        let writer = try await opened()
        writer.prepare()
        try await eventually("reports") { writer.step == .task && writer.notice != nil }
        XCTAssertEqual(writer.notice?.text, "Couldn’t save your message. Try again.")
        saveFails = false
        draft = nil
        writer.prepare()
        try await settle()
        XCTAssertFalse(library.actions.contains("prepare"))
    }

    func testTooLongAnInstructionIsNotSentAnywhere() async throws {
        let writer = try await opened()
        writer.instruction = String(repeating: "é", count: 512)
        XCTAssertTrue(writer.canPrepare)
        writer.instruction += "a"
        XCTAssertTrue(writer.isTooLong)
        writer.prepare()
        try await settle()
        XCTAssertFalse(library.actions.contains("prepare"))
    }

    // MARK: Endings

    func testAnyEditEndsARequest() async throws {
        let edits: [(inout ComposeDraft) -> Void] = [
            { $0.body += "!" }, { $0.subject = "Other" }, { $0.to = "" }, { $0.attachments = [] }, { $0.revision += 1 },
        ]
        let original = draft
        for edit in edits {
            draft = original
            let writer = try await sending()
            edit(&draft!)
            writer.editorChanged()
            XCTAssertEqual(writer.step, .task)
            XCTAssertEqual(writer.notice?.text, "Your message changed. Your computer may already have the text.")
            try await eventually("hangs up") { self.world.awake == 0 && self.steps.last == "dismiss" }
            writer.close()
            try await eventually("pauses") { !self.library.isOpen }
        }
    }

    /// The composer reports edits, but a step doesn't rely on that.
    func testAnEditThatNobodyReportedEndsARequestAsWell() async throws {
        let beforeSending = try await previewed()
        draft!.body += "!"
        beforeSending.send(try XCTUnwrap(beforeSending.preview))
        XCTAssertEqual(beforeSending.notice?.text, "Your message changed. Nothing was sent.")
        beforeSending.close()

        let waiting = try await sending()
        draft!.body += "!"
        library.holds = []
        try await eventually("ends") { waiting.step == .task }
        XCTAssertNil(waiting.proposal)
        waiting.close()

        let reviewing = try await reviewed()
        draft!.body += "!"
        reviewing.accept(.replaceMessage) { _ in XCTFail("Nothing may be added") }
        try await settle()
        XCTAssertFalse(library.actions.contains("apply"))
        XCTAssertTrue(reviewing.isSpent)
        XCTAssertEqual(reviewing.text, library.answer)
    }

    /// The user agreed to a request about another text than the one that is in the draft by then.
    func testAnEditWhileARequestIsApprovedKeepsItHere() async throws {
        for (action, notice) in [("prepare", "Your message changed."), ("approveRequest", "Your message changed. Nothing was sent.")] {
            library.slow = [action]
            let writer = try await opened()
            writer.prepare()
            if action != "prepare" {
                try await eventually("shows the request") { writer.canSend }
                writer.send(try XCTUnwrap(writer.preview))
            }
            try await eventually("starts") { self.library.actions.last == action }
            draft!.body += "!"
            library.slow = []
            try await eventually("ends") { writer.step == .task }
            XCTAssertEqual(writer.notice?.text, notice)
            XCTAssertNil(writer.preview)
            writer.close()
            try await eventually("pauses") { !self.library.isOpen }
        }
        XCTAssertEqual(requests, 0)
    }

    func testTypingDuringTheLastCheckIsNotLost() async throws {
        library.slow = ["apply"]
        let writer = try await reviewed()
        writer.accept(.replaceMessage) { _ in XCTFail("This would drop what the user typed") }
        try await eventually("checks") { self.library.actions.contains("apply") }
        draft!.body += "!"
        library.slow = []
        try await eventually("ends") { writer.isSpent }
        XCTAssertEqual(writer.text, library.answer)
    }

    func testTheUserCanStopAtAnyTime() async throws {
        let writer = try await sending()
        writer.stop()
        XCTAssertEqual(writer.step, .task)
        XCTAssertEqual(writer.notice, Pairing.Notice(text: "Stopped. Your computer may already have the text.", isProblem: false))
        XCTAssertEqual(writer.instruction, "Ask them to hold the quote.")
        try await eventually("hangs up") { self.world.awake == 0 && self.steps.last == "dismiss" }
        library.holds = []
        try await settle()
        XCTAssertNil(writer.proposal)
    }

    func testStoppingHangsUpEvenIfTheRequestCantBeDropped() async throws {
        library.refusals["dismiss"] = ["internal"]
        let writer = try await sending()
        writer.stop()
        try await eventually("hangs up") { self.world.awake == 0 }
        XCTAssertNil(writer.proposal)
    }

    func testTimeRunsOutInEveryStep() async throws {
        let preview = try await previewed()
        world.now += 900
        try await eventually("ends") { preview.step == .task }
        XCTAssertEqual(preview.notice?.text, "Time ran out. Nothing was sent.")
        preview.close()

        world.now -= 900
        let waiting = try await sending()
        world.now += 900
        try await eventually("ends") { waiting.step == .task && self.world.awake == 0 }
        waiting.close()

        world.now -= 900
        library.holds = []
        let review = try await reviewed()
        world.now += 900
        try await eventually("ends") { review.isSpent }
        XCTAssertFalse(review.canAccept)
        XCTAssertEqual(review.text, library.answer)
    }

    func testLeavingSpokeEndsARequest() async throws {
        let writer = try await sending()
        world.leaveSpoke()
        XCTAssertEqual(writer.step, .task)
        try await eventually("pauses") { !self.library.isOpen && self.world.awake == 0 }
        world.returnToSpoke()
        try await eventually("opens") { writer.access == .on && !writer.isChecking }
        XCTAssertEqual(writer.step, .task)
        XCTAssertNotNil(writer.notice)
    }

    func testARefusalIsShownAsWhatItIs() async throws {
        for (code, text) in [("declined", "Your computer declined."), ("failed", "Your computer couldn’t write a reply."),
                             ("offline", "The connection to your computer ended. Your computer may already have the text.")] {
            library.refusals["sendRequest"] = [code]
            let writer = try await previewed()
            writer.send(try XCTUnwrap(writer.preview))
            try await eventually("ends") { writer.step == .task }
            XCTAssertEqual(writer.notice?.text, text)
            writer.close()
        }
        // The mailbox was turned off somewhere else in the meantime.
        let writer = try await opened()
        library.permissions = []
        writer.prepare()
        try await eventually("asks for the mailbox again") { writer.access == .off && writer.step == .task }
    }

    func testClosingEndsEverything() async throws {
        let writer = try await sending()
        writer.close()
        try await eventually("pauses") { !self.library.isOpen && self.world.awake == 0 }
        XCTAssertFalse(writer.isOpen)
        XCTAssertFalse(world.isWatched)
    }

    // MARK: Review

    func testAcceptingAddsExactlyWhatTheUserMadeOfTheText() async throws {
        for (placement, start) in [(SuggestionPlacement.replaceMessage, ""), (.addBelowMessage, "Thanks Maya.\n\n")] {
            let writer = try await reviewed()
            writer.text = "Please hold it until Friday, 5 pm."
            XCTAssertTrue(writer.hasOwnEdits)
            var added = [String]()
            writer.accept(placement) { added.append($0) }
            writer.accept(placement) { added.append($0) }
            try await eventually("adds") { !added.isEmpty }
            XCTAssertEqual(added, [start + "Please hold it until Friday, 5 pm." + Self.rest])
            XCTAssertFalse(writer.isOpen)
            XCTAssertEqual(draft?.body, "Thanks Maya." + Self.rest, "Only the composer changes the draft")
            try await eventually("pauses") { !self.library.isOpen }
        }
    }

    /// The engine keeps everything from the first quoted line on, so none of that is offered for
    /// replacement, and none of it gets lost.
    func testWhatTheUserWroteBelowAQuoteStays() async throws {
        let quote = "On 3 June, maya@paper.example wrote:\n> It is USD 650."
        let drafts: [(body: String, own: String, below: String)] = [
            ("Hi Maya,\n\n> It is USD 650.\nToo much.\n", "Hi Maya,", "\n\n> It is USD 650.\nToo much.\n"),
            (quote + "\n\nThanks Maya.", "", "\n\n" + quote + "\n\nThanks Maya."),
            ("\n\n" + quote, "", "\n\n" + quote),
            ("Thanks Maya. \n", "Thanks Maya.", ""),
            ("", "", ""),
        ]
        for (body, own, below) in drafts {
            for placement in [SuggestionPlacement.replaceMessage, .addBelowMessage] {
                draft?.body = body
                let writer = try await reviewed()
                XCTAssertEqual(writer.ownText, own)
                writer.text = "Please hold it. \n"
                var added: String?
                writer.accept(placement) { added = $0 }
                try await eventually("adds") { !writer.isOpen || writer.isSpent }
                let start = placement == .replaceMessage || own.isEmpty ? "" : own + "\n\n"
                XCTAssertEqual(added, start + "Please hold it." + below)
                try await eventually("pauses") { !self.library.isOpen }
            }
        }
    }

    func testBlankTextIsNotAdded() async throws {
        let writer = try await reviewed()
        writer.text = " \n"
        XCTAssertFalse(writer.canAccept)
        writer.accept(.replaceMessage) { _ in XCTFail("Nothing may be added") }
        try await settle()
        XCTAssertFalse(library.actions.contains("apply"))
    }

    func testTextThatTheEngineRefusesStaysReadable() async throws {
        let writer = try await reviewed()
        writer.text += " Thanks!"
        library.refusals["apply"] = ["conflict"]
        writer.accept(.replaceMessage) { _ in XCTFail("Nothing may be added") }
        try await eventually("reports") { writer.isSpent }
        XCTAssertEqual(writer.text, library.answer + " Thanks!")
        XCTAssertEqual(writer.notice?.isProblem, true)
        writer.restart()
        XCTAssertEqual(writer.step, .task)
        XCTAssertEqual(writer.text, "")
    }

    func testMissingSourcesEndTheRequest() async throws {
        library.thread = []
        let writer = try await previewed()
        writer.send(try XCTUnwrap(writer.preview))
        try await eventually("ends") { writer.step == .task }
        XCTAssertNil(writer.proposal)
    }

    /// The engine can only put the message above the rest. Anything else in its draft is an error.
    func testADraftThatCameBackDifferentIsRefused() async throws {
        let draft = try XCTUnwrap(draft)
        let proposal = try Self.proposal("Hi", text: "Hi" + Self.rest)
        let right = try await PairingClient(engine: Returning(draft: revised(draft, "Hello" + Self.rest))).apply(proposal, draft: draft, message: "Hello")
        XCTAssertEqual(right.body, "Hello" + Self.rest)

        var elsewhere = revised(draft, "Hello" + Self.rest)
        elsewhere.to = "someone@else.example"
        let wrong = [elsewhere, revised(draft, "Bye" + Self.rest), revised(draft, "Hello"), revised(draft, "Hello" + Self.rest.dropLast()),
                     revised(draft, "Hello\n\nPS" + Self.rest)]
        for wrong in wrong {
            do {
                _ = try await PairingClient(engine: Returning(draft: wrong)).apply(proposal, draft: draft, message: "Hello")
                XCTFail("The user didn’t accept this")
            } catch { XCTAssertEqual(error as? MailFailure, MailFailure(code: "conflict")) }
        }
    }

    /// Without that, nobody could tell what a text would replace.
    func testATextForAnotherDraftIsRefused() async throws {
        library.placesIn = "Something else" + Self.rest + "\n> More"
        let writer = try await previewed()
        writer.send(try XCTUnwrap(writer.preview))
        try await eventually("ends") { writer.step == .task }
        XCTAssertNil(writer.proposal)
        XCTAssertNotNil(writer.notice)
    }

    private static func proposal(_ message: String, text: String) throws -> Pairing.Proposal {
        try JSONDecoder().decode(Pairing.Proposal.self, from: JSONSerialization.data(withJSONObject: [
            "proposalId": "o", "message": message, "text": text, "sourceIds": [String](), "warnings": [String](), "expiresAt": 1,
        ] as [String: Any]))
    }

    private func revised(_ draft: ComposeDraft, _ body: String) -> ComposeDraft {
        var draft = draft
        draft.body = body
        draft.revision += 1
        return draft
    }

    private struct Returning: AccountEngine {
        let draft: ComposeDraft

        func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
            try JSONDecoder().decode(T.self, from: JSONEncoder().encode(draft))
        }

        func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {}
    }
}
