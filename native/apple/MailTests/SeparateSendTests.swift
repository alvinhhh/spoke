import SwiftUI
import XCTest
@testable import Spoke

/// One message for each person in To. Fictional people and the sample store only.
@MainActor
final class SeparateSendTests: XCTestCase {
    private static let pair = "maya@paper.example, bo@paper.example"

    private func message(to: String, cc: String = "", bcc: String = "", threadId: String? = nil,
                       sendAt: Int64? = nil, remindAt: Int64? = nil) -> ComposeDraft {
        ComposeDraft(id: "d", accountId: "work", threadId: threadId, to: to, cc: cc, bcc: bcc,
                     subject: "Proofs", body: "Ready", sendAt: sendAt, remindAt: remindAt, revision: 3)
    }

    private func choice(origin: String? = nil, pixel: Bool = false, receipt: Bool = false,
                        footer: Bool = true, account: String = "work", sample: Bool = true) -> DeliveryTracking.Selection {
        var choice = DeliveryTracking.Selection(accountId: account, sample: sample, origin: origin,
                                                pixel: pixel, receipt: receipt)
        choice.spokeFooter = footer
        return choice
    }

    private func people(_ count: Int) -> String {
        (1...count).map { "person\($0)@paper.example" }.joined(separator: ", ")
    }

    private func fields(_ value: some Encodable) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? [String: Any])
    }

    // MARK: Who can get one

    func testOnlyTwoToTwentyFiveDistinctPeopleInToCanGetSeparateMessages() {
        for (count, allowed) in [(1, false), (2, true), (25, true), (26, false)] {
            XCTAssertEqual(SeparateSend.recipients(in: message(to: people(count)))?.count, allowed ? count : nil, "\(count)")
        }
        XCTAssertNil(SeparateSend.recipients(in: message(to: "")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: "maya@paper.example, MAYA@Paper.example")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: "maya@paper.example, MAYA@Paper.example, bo@paper.example")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: Self.pair + ", bo@")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: Self.pair, cc: "lee@paper.example")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: Self.pair, bcc: "lee@paper.example")))
        XCTAssertNil(SeparateSend.recipients(in: message(to: Self.pair, threadId: "quote")))
    }

    func testTheChoiceIsHiddenForOneRecipientAndForReplies() {
        let one = "maya@paper.example"
        for draft in [message(to: ""), message(to: one), message(to: one + ", ", cc: " "), message(to: "", cc: one),
                      message(to: "", bcc: one), message(to: Self.pair, threadId: "quote")] {
            XCTAssertFalse(SeparateSend.isOffered(for: draft), "\(draft.to) | \(draft.cc) | \(draft.bcc)")
        }
    }

    func testTheChoiceStaysVisibleAndExplainsWhatToChange() throws {
        let one = "maya@paper.example"
        let cases: [(ComposeDraft, String)] = [
            (message(to: Self.pair, cc: "lee@paper.example"), "Move everyone to To"),
            (message(to: one, cc: "lee@"), "Move everyone to To"),
            (message(to: one, bcc: one), "Move everyone to To"),
            (message(to: "", bcc: Self.pair), "Move everyone to To"),
            (message(to: one + ", MAYA@paper.example"), "at least 2 different people"),
            (message(to: Self.pair + ", MAYA@paper.example"), "Remove repeated addresses"),
            (message(to: people(26)), "up to 25 people"),
        ]
        for (draft, advice) in cases {
            XCTAssertTrue(SeparateSend.isOffered(for: draft), advice)
            XCTAssertTrue(try XCTUnwrap(SeparateSend.problem(in: draft)).contains(advice), advice)
            XCTAssertNil(SeparateSend(draft, delivery: choice()), "Nothing to confirm until it is fixed")
        }
        XCTAssertNil(SeparateSend.problem(in: message(to: Self.pair)))
        // The usual check names an incomplete address in To.
        let incomplete = message(to: one + ", bo@")
        XCTAssertTrue(SeparateSend.isOffered(for: incomplete))
        XCTAssertNil(SeparateSend(incomplete, delivery: choice()))
        XCTAssertTrue(incomplete.issues(identities: [], attachmentLimit: 1).contains(.incompleteAddress("bo@")))
    }

    func testIntentNeedsADraftStartedAsNew() {
        let draft = message(to: Self.pair)
        let intent = ComposerSendIntent.sendSeparately
        XCTAssertTrue(intent.isAvailable(for: draft, isForward: false, isNew: true))
        XCTAssertFalse(intent.isAvailable(for: draft, isForward: false), "Unknown origin is not new")
        XCTAssertFalse(intent.isAvailable(for: draft, isForward: true, isNew: true))
        XCTAssertFalse(intent.isAvailable(for: message(to: Self.pair, threadId: "quote"), isForward: false, isNew: true))
        XCTAssertEqual(intent.title(for: draft), "Send separately")
        XCTAssertEqual(intent.title(for: message(to: Self.pair, sendAt: 9)), "Schedule separately")
        XCTAssertEqual(ComposerSendIntent.send.operation, "queue")
        XCTAssertEqual(ComposerSendIntent.sendAndDone.operation, "queueAndDone")
    }

    // MARK: What is confirmed

    func testConfirmationNamesEveryoneAndStatesTheDeliveryChoices() throws {
        let plain = message(to: Self.pair)
        let off = try XCTUnwrap(SeparateSend(plain, delivery: choice()))
        XCTAssertEqual(off.title(for: plain), "Send separately to 2 people?")
        let text = off.details(for: plain, from: "sam@work.example")
        for part in ["From: sam@work.example", "maya@paper.example\nbo@paper.example", "only their own address",
                     "Image tracking: off."] {
            XCTAssertTrue(text.contains(part), part)
        }
        for word in ["own image", "receipt", "reminder", "Scheduled", "subject", "signature"] {
            XCTAssertFalse(text.localizedCaseInsensitiveContains(word), word)
        }
        let image = "Image tracking: requested through images.example.org. Each message gets its own image."
        let receipt = "Read receipt: requested"
        for (pixel, asks) in [(true, false), (false, true), (true, true)] {
            let on = try XCTUnwrap(SeparateSend(plain, delivery: choice(origin: DeliveryTracking.sampleOrigin,
                                                                       pixel: pixel, receipt: asks, footer: pixel)))
            let text = on.details(for: plain, from: "sam@work.example")
            XCTAssertEqual(text.components(separatedBy: image).count, pixel ? 2 : 1)
            XCTAssertEqual(text.components(separatedBy: receipt).count, asks ? 2 : 1)
            XCTAssertEqual(text.components(separatedBy: "footer: \(pixel ? "on" : "off")").count, 2)
            XCTAssertEqual(text.contains("doesn’t show who opened it"), pixel)
        }
        let later = message(to: Self.pair, sendAt: 1_900_000_000, remindAt: 1_900_100_000)
        let planned = try XCTUnwrap(SeparateSend(later, delivery: choice()))
        XCTAssertEqual(planned.title(for: later), "Schedule 2 separate messages?")
        let times = planned.details(for: later, from: "sam@work.example")
        XCTAssertTrue(times.contains("Scheduled for") && times.contains("its own reminder"))
    }

    func testDeliveryChoicesComeBeforeALongAddressList() throws {
        let draft = message(to: people(25))
        let separate = try XCTUnwrap(SeparateSend(draft, delivery: choice(
            origin: DeliveryTracking.sampleOrigin, pixel: true, receipt: true)))
        let text = separate.details(for: draft, from: "sam@work.example")
        let lines = separate.reviewLines(from: "sam@work.example")
        XCTAssertEqual(lines.first, "From: sam@work.example")
        XCTAssertEqual(lines.count, 4)
        let first = try XCTUnwrap(text.range(of: "person1@paper.example")).lowerBound
        for part in ["Image tracking:", "Read receipt:", "footer: on"] {
            XCTAssertLessThan(try XCTUnwrap(text.range(of: part)).lowerBound, first, part)
            XCTAssertTrue(lines.dropFirst().contains { $0.contains(part) }, part)
            XCTAssertFalse(separate.notes(for: draft).contains { $0.contains(part) }, part)
        }
    }

    func testConfirmationBindsTheDraftThePeopleAndTheOptions() throws {
        let snapshot = message(to: Self.pair)
        let separate = try XCTUnwrap(SeparateSend(snapshot, delivery: choice()))
        let confirmation = ComposerSendConfirmation(draft: snapshot, intent: .sendSeparately, separate: separate)
        XCTAssertTrue(confirmation.approves(snapshot, intent: .sendSeparately, separate: separate))
        XCTAssertFalse(confirmation.approves(snapshot, intent: .send))
        XCTAssertFalse(confirmation.approves(snapshot, intent: .sendSeparately))
        for other in [choice(receipt: true), choice(footer: false), choice(origin: DeliveryTracking.sampleOrigin)] {
            XCTAssertFalse(confirmation.approves(snapshot, intent: .sendSeparately,
                                                 separate: SeparateSend(snapshot, delivery: other)))
        }
        var edited = snapshot
        edited.revision += 1
        XCTAssertFalse(confirmation.approves(edited, intent: .sendSeparately, separate: separate))
        XCTAssertNil(SeparateSend(snapshot, delivery: choice(account: "personal")))
    }

    func testDeliveryEncodesExactlyTheApprovedOptionsWithAnExplicitNull() throws {
        let none = try fields(SeparateSend.Delivery(choice(footer: false)))
        XCTAssertEqual(Set(none.keys), ["origin", "pixel", "receipt", "spokeFooter"])
        XCTAssertTrue(none["origin"] is NSNull)
        XCTAssertEqual(none["pixel"] as? Bool, false)
        XCTAssertEqual(none["spokeFooter"] as? Bool, false)
        let tracked = try fields(SeparateSend.Delivery(choice(origin: DeliveryTracking.sampleOrigin, pixel: true, receipt: true)))
        XCTAssertEqual(tracked["origin"] as? String, DeliveryTracking.sampleOrigin)
        XCTAssertEqual(tracked["pixel"] as? Bool, true)
        XCTAssertEqual(tracked["receipt"] as? Bool, true)
        XCTAssertEqual(tracked["spokeFooter"] as? Bool, true)
        let ordinary = try fields(MailRequest(op: "queue", draft: message(to: Self.pair)))
        XCTAssertNil(ordinary["recipientCount"])
        XCTAssertNil(ordinary["delivery"])
    }

    func testSeparateCountIsAbsentForOrdinaryMail() throws {
        func item(_ extra: String) throws -> MailQueue {
            try JSONDecoder().decode(MailQueue.self, from: Data("""
            {"draftId":"d","accountId":"work","subject":"Proofs","state":"queued","ticket":"t","due":100\(extra)}
            """.utf8))
        }
        XCTAssertNil(try item("").separateCount)
        XCTAssertNil(try item("").separateLabel)
        let group = try item(#","separateCount":3"#)
        XCTAssertEqual(group.separateLabel, "3 separate messages")
        XCTAssertEqual(group.cancellation.ticket, "t")
        XCTAssertFalse(group.sameQueuedMessage(as: try item("")))
    }

    func testAHeldGroupSaysNothingWasSentAndWhereToLook() throws {
        func item(_ state: String, _ extra: String) throws -> MailQueue {
            try JSONDecoder().decode(MailQueue.self, from: Data("""
            {"draftId":"d","accountId":"work","subject":"Proofs","state":"\(state)","ticket":"t","due":100\(extra)}
            """.utf8))
        }
        for state in ["failed", "uncertain"] {
            let note = try XCTUnwrap(item(state, #","separateCount":2"#).heldSeparateNote)
            XCTAssertTrue(note.contains("hasn’t sent any") && note.contains("Drafts and Sent"))
            XCTAssertNil(try item(state, "").heldSeparateNote, "An ordinary message may have been delivered")
        }
        for state in ["queued", "sending"] { XCTAssertNil(try item(state, #","separateCount":2"#).heldSeparateNote) }
    }

    func testNewCompositionIsReadButNeverComparedOrWritten() throws {
        func decode(_ extra: String) throws -> ComposeDraft {
            try JSONDecoder().decode(ComposeDraft.self, from: Data("""
            {"id":"d","accountId":"work","to":"","cc":"","bcc":"","subject":"","body":"","attachments":[],"revision":1\(extra)}
            """.utf8))
        }
        let known = try decode(#","newComposition":true"#), unknown = try decode("")
        XCTAssertEqual(known.newComposition, true)
        XCTAssertNil(unknown.newComposition)
        XCTAssertTrue(known.matchesWrite(unknown))
        XCTAssertNil(try fields(known)["newComposition"])
        var edited = known
        edited.body = "Ready"
        XCTAssertEqual(edited.newComposition, true)
        XCTAssertNotEqual(edited, known)
    }

    // MARK: Queuing

    private func open(_ directory: URL) async throws -> MailEngine {
        try await MailEngine.open(directory: directory, key: Data(repeating: 47, count: 32).base64EncodedString())
    }

    private func inbox(
        at directory: URL = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    ) async throws -> (Workspace, MailEngine) {
        let engine = try await open(directory)
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let mail = Workspace()
        mail.engine = engine
        try await mail.installSample()
        mail.loading = false
        try await settle(mail)
        return (mail, engine)
    }

    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        try await ready { !mail.fetching && mail.selection != nil && !mail.messages.isEmpty }
    }

    private func ready(_ predicate: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !predicate() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Timed out", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private func compose(_ mail: Workspace, isNew: Bool = true, isForward: Bool = false,
                        sendAt: Int64? = nil) async throws -> EditorSession {
        let engine = try XCTUnwrap(mail.engine)
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id, mode: .new), lane: .write)
        if !isNew {
            // As from an engine that doesn't know where the draft came from.
            draft = ComposeDraft(id: draft.id, accountId: draft.accountId, revision: draft.revision)
        }
        draft.to = Self.pair
        draft.subject = "Proofs"
        draft.body = "Ready"
        draft.sendAt = sendAt
        draft.revision += 1
        return EditorSession(engine: engine, draft: draft, account: account, sender: account.email,
                             existing: false, isForward: isForward, isNew: isNew)
    }

    private func approval(_ editor: EditorSession, _ delivery: DeliveryTracking.Selection? = nil) throws -> SeparateSend {
        try XCTUnwrap(SeparateSend(editor.draft, delivery: delivery ?? choice()))
    }

    /// Simulate a missing or mismatched count on a legacy response.
    private func incompleteReply(_ request: MailRequest, _ engine: MailEngine, count: Int?) async throws -> MailQueue {
        var item: MailQueue = try await engine.call(.init(op: "queue", draft: request.draft, sender: request.sender,
                                                          expectedRevision: request.expectedRevision), lane: .write)
        item.separateCount = count
        return item
    }

    private func refuse(_ editor: EditorSession, _ separate: SeparateSend?, code: String, expecting: String,
                        acknowledging: Bool = false) async throws -> [MailRequest] {
        var requests = [MailRequest]()
        do {
            try await editor.queue(editor.draft, intent: .sendSeparately, separate: separate,
                                   acknowledgeMissing: acknowledging) { request in
                requests.append(request)
                throw MailFailure(code: code)
            }
            XCTFail("The send should have been refused")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, expecting)
        }
        XCTAssertFalse(editor.busy)
        XCTAssertFalse(editor.inOutbox)
        XCTAssertFalse(editor.needsRecovery)
        XCTAssertNil(editor.deliveryNotice)
        return requests
    }

    func testRequestCarriesTheCountAndOptionsAndUndoRestoresOneDraft() async throws {
        let (mail, engine) = try await inbox()
        let editor = try await compose(mail)
        let snapshot = editor.draft
        var requests = [MailRequest]()
        try await editor.queue(snapshot, intent: .sendSeparately, separate: approval(editor), undoDelay: .twenty) { request in
            requests.append(request)
            // Nothing is sent before the draft is on disk.
            let stored: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: snapshot.id))
            XCTAssertTrue(stored.matchesWrite(snapshot))
            return try await engine.call(request, lane: .write)
        }
        XCTAssertEqual(requests.count, 1)
        let sent = try fields(XCTUnwrap(requests.first))
        XCTAssertEqual(Set(sent.keys), ["op", "draft", "sender", "expectedRevision", "undoSeconds", "recipientCount", "delivery"])
        XCTAssertEqual(sent["op"] as? String, "queueSeparately")
        XCTAssertEqual(sent["recipientCount"] as? Int, 2)
        XCTAssertEqual(sent["undoSeconds"] as? Int, 20)
        XCTAssertEqual(editor.queuedItem?.separateCount, 2)
        try await editor.cancel()
        XCTAssertEqual(editor.status.outbox, .editing)
        XCTAssertTrue(editor.draft.matchesWrite(snapshot))
        XCTAssertEqual(requests.count, 1, "Undo never sends again")
        let rows: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertFalse(rows.contains { $0.draftId == snapshot.id })
    }

    func testScheduledGroupKeepsItsTimeWithoutAnUndoDelay() async throws {
        let (mail, _) = try await inbox()
        let time = Date.now.addingTimeInterval(3600).unixSeconds
        let editor = try await compose(mail, sendAt: time)
        let request = try await refuse(editor, approval(editor), code: "storage", expecting: "storage").first
        XCTAssertEqual(request?.op, "queueSeparately")
        XCTAssertEqual(request?.draft?.sendAt, time)
        XCTAssertNil(request?.undoSeconds)
    }

    func testUnknownOrForwardedDraftsAndMissingApprovalNeverReachTheEngine() async throws {
        let (mail, _) = try await inbox()
        for (isNew, isForward) in [(false, false), (false, true), (true, true)] {
            let editor = try await compose(mail, isNew: isNew, isForward: isForward)
            let requests = try await refuse(editor, approval(editor), code: "storage", expecting: "conflict")
            XCTAssertTrue(requests.isEmpty)
        }
        let editor = try await compose(mail)
        let unapproved = try await refuse(editor, nil, code: "storage", expecting: "conflict")
        XCTAssertTrue(unapproved.isEmpty)
        let approved = try approval(editor)
        editor.draft.to += ", lee@paper.example"
        editor.draft.revision += 1
        let changed = try await refuse(editor, approved, code: "storage", expecting: "conflict")
        XCTAssertTrue(changed.isEmpty, "Another person needs another confirmation")
    }

    func testRefusalKeepsTheDraftAndNeverFallsBackToOneMessage() async throws {
        let (mail, engine) = try await inbox()
        let editor = try await compose(mail)
        for code in ["deliveryChanged", "invalid", "tooLarge"] {
            let requests = try await refuse(editor, approval(editor), code: code, expecting: code)
            XCTAssertEqual(requests.map(\.op), ["queueSeparately"])
        }
        let rows: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertFalse(rows.contains { $0.draftId == editor.id })
        XCTAssertTrue(MailFailure(code: "tooLarge").separateSendDescription.contains("too large"))
        XCTAssertTrue(MailFailure(code: "deliveryChanged").separateSendDescription.contains("Send separately again"))
    }

    func testMissingDraftApprovalIsBoundToTheConfirmedOptions() async throws {
        let (mail, _) = try await inbox()
        let editor = try await compose(mail)
        let separate = try approval(editor)
        let other = try approval(editor, choice(receipt: true))
        _ = try await refuse(editor, separate, code: "draftMissing", expecting: "draftMissing")
        let changed = try await refuse(editor, other, code: "storage", expecting: "conflict", acknowledging: true)
        XCTAssertTrue(changed.isEmpty)
        _ = try await refuse(editor, separate, code: "draftMissing", expecting: "draftMissing")
        let approved = try await refuse(editor, separate, code: "storage", expecting: "storage", acknowledging: true)
        XCTAssertEqual(approved.first?.acknowledgeMissing, true)
        XCTAssertEqual(approved.first?.op, "queueSeparately")
    }

    func testAnUnexpectedCountLocksTheDraftInsteadOfSendingAgain() async throws {
        for count in [nil, 3] as [Int?] {
            let (mail, engine) = try await inbox()
            let editor = try await compose(mail)
            var calls = 0
            do {
                try await editor.queue(editor.draft, intent: .sendSeparately, separate: approval(editor)) { request in
                    calls += 1
                    return try await self.incompleteReply(request, engine, count: count)
                }
                XCTFail("The reply does not match what was confirmed")
            } catch let failure as MailFailure {
                XCTAssertEqual(failure.code, "uncertain")
            }
            XCTAssertEqual(calls, 1)
            XCTAssertEqual(editor.status.outbox, .unconfirmed)
            XCTAssertTrue(editor.deliveryNotice?.contains("Outbox and Sent") == true)
        }
    }

    // MARK: Undo in the inbox

    private func queueGroup(_ mail: Workspace, _ engine: MailEngine, sendAt: Int64? = nil,
                            separately: Bool = true) async throws -> EditorSession {
        let editor = try await compose(mail, sendAt: sendAt)
        mail.editor = editor
        let intent: ComposerSendIntent = separately ? .sendSeparately : .send
        try await editor.queue(editor.draft, intent: intent, separate: separately ? approval(editor) : nil) { request in
            try await engine.call(request, lane: .write)
        }
        XCTAssertEqual(editor.queuedItem?.separateCount, separately ? 2 : nil)
        mail.didQueue(editor, intent: intent)
        XCTAssertNil(mail.editor)
        try await settle(mail)
        return editor
    }

    func testUndoReopensTheOneDraftAsNewWithoutQueuingIt() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await queueGroup(mail, engine)
        XCTAssertEqual(mail.notice?.message, "Queued · 2 separate messages")
        mail.undoLast(mail.notice?.receipt)
        try await ready { mail.editor != nil }
        let restored = try XCTUnwrap(mail.editor)
        XCTAssertTrue(restored.draft.matchesWrite(sent.draft))
        XCTAssertTrue(restored.isNew)
        XCTAssertFalse(restored.inOutbox)
        await mail.waitForEdits()
        let rows: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertFalse(rows.contains { $0.draftId == sent.id })
    }

    func testOutboxUndoKeepsANewMessageNewHoweverItWasQueued() async throws {
        for separately in [true, false] {
            let (mail, engine) = try await inbox()
            let sent = try await queueGroup(mail, engine, sendAt: Date.now.addingTimeInterval(3600).unixSeconds,
                                            separately: separately)
            let item = try XCTUnwrap(sent.queuedItem)
            mail.sheet = .outbox
            try await mail.loadSideLists()
            try await mail.restore(item)
            mail.sheetDismissed()
            let restored = try XCTUnwrap(mail.editor)
            XCTAssertTrue(restored.draft.matchesWrite(sent.draft))
            XCTAssertEqual(restored.draft.newComposition, true)
            XCTAssertTrue(restored.isNew)
            XCTAssertFalse(restored.inOutbox)
        }
    }

    func testASavedNewMessageStaysNewWhenReopenedAndAfterARestart() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let (mail, engine) = try await inbox(at: directory)
        let editor = try await compose(mail)
        try await editor.flush()
        let request = MailRequest(op: "openDraft", accountId: "work", draftId: editor.id)
        let saved: ComposeDraft = try await engine.call(request)
        XCTAssertEqual(saved.newComposition, true)
        try await mail.present(saved)
        XCTAssertEqual(mail.editor?.isNew, true)
        XCTAssertFalse(mail.drafts.contains { $0.id == saved.id })
        mail.closeEditor(saved.id)
        // Closing starts a refresh. Wait for it to publish the draft before
        // checking for idle, or the read can still own the cache at restart.
        try await ready { mail.drafts.contains { $0.id == saved.id } }
        try await settle(mail)
        await engine.shutdown()

        let reopened = try await open(directory)
        addTeardownBlock { await reopened.shutdown() }
        let later: ComposeDraft = try await reopened.call(request)
        XCTAssertEqual(later.newComposition, true)
        XCTAssertTrue(later.matchesWrite(editor.draft))
    }

    func testASavedForwardIsNeverNewWhenReopened() async throws {
        let (mail, engine) = try await inbox()
        try await ready { mail.composeSource != nil }
        mail.compose(.forward)
        try await ready { mail.editor != nil && !mail.working }
        let forward = try XCTUnwrap(mail.editor)
        forward.draft.to = Self.pair
        forward.draft.revision += 1
        try await forward.flush()
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: forward.account.id, draftId: forward.id))
        XCTAssertNil(saved.newComposition)
        mail.closeEditor(saved.id)
        try await settle(mail)
        try await mail.present(saved)
        XCTAssertEqual(mail.editor?.isNew, false)
        XCTAssertEqual(mail.editor?.isForward, false, "The action is no longer known, so only the engine can say")
    }

    // MARK: One message after a separate one

    /// The draft as the engine returns it once it was queued separately.
    private func marked(_ draft: ComposeDraft) throws -> ComposeDraft {
        var value = try fields(draft)
        value["wasSeparate"] = true
        return try JSONDecoder().decode(ComposeDraft.self, from: JSONSerialization.data(withJSONObject: value))
    }

    private func marking(_ base: EditorSession) -> EditorSession {
        EditorSession(engine: base.engine, draft: base.draft, account: base.account, sender: base.sender,
                      existing: false, isNew: true) { request in
            try self.marked(try await base.engine.call(request, lane: .write))
        }
    }

    /// Queues as one message. Returns the requests that got as far as the engine.
    private func sendGroup(_ editor: EditorSession, _ snapshot: ComposeDraft? = nil, intent: ComposerSendIntent = .send,
                           separate: SeparateSend? = nil, acknowledged: Bool, missing: Bool = false,
                           code: String = "storage", expecting: String) async throws -> [MailRequest] {
        var requests = [MailRequest]()
        do {
            try await editor.queue(snapshot ?? editor.draft, intent: intent, separate: separate,
                                   acknowledgeGroup: acknowledged, acknowledgeMissing: missing) { request in
                requests.append(request)
                throw MailFailure(code: code)
            }
            XCTFail("The send should have been refused")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, expecting)
        }
        XCTAssertFalse(editor.busy || editor.inOutbox || editor.needsRecovery)
        XCTAssertNil(editor.deliveryNotice)
        return requests
    }

    func testWasSeparateIsReadButNeverComparedOrWritten() throws {
        let plain = message(to: Self.pair), known = try marked(plain)
        XCTAssertNil(plain.wasSeparate)
        XCTAssertEqual(known.wasSeparate, true)
        XCTAssertTrue(known.matchesWrite(plain))
        XCTAssertNil(try fields(known)["wasSeparate"])
        XCTAssertNil(try fields(MailRequest(op: "queue", draft: known))["acknowledgeGroup"])
    }

    func testOnlyMoreThanOneRecipientNeedsAGroupConfirmation() {
        for (to, cc, bcc, expected) in [("maya@paper.example", "", "", false), ("maya@paper.example, ", " ", "", false),
                                        (Self.pair, "", "", true), ("maya@paper.example, MAYA@paper.example", "", "", true),
                                        ("maya@paper.example", "bo@paper.example", "", true),
                                        ("maya@paper.example", "", "bo@paper.example", true)] {
            XCTAssertEqual(GroupSend.needsApproval(for: message(to: to, cc: cc, bcc: bcc)), expected, "\(to) \(cc) \(bcc)")
        }
    }

    func testGroupConfirmationSaysWhatIsVisibleAndKeepsBccHidden() {
        let draft = message(to: Self.pair, cc: "lee@paper.example", bcc: "ana@paper.example")
        let text = GroupSend.details(for: draft, from: "sam@work.example", canSeparate: false)
        XCTAssertTrue(text.contains("can see who is in To and Cc."))
        XCTAssertTrue(text.contains("Bcc (hidden from the others):\nana@paper.example"))
        XCTAssertFalse(text.contains("cancel and choose Send separately"))
        let simple = GroupSend.details(for: message(to: Self.pair), from: "sam@work.example", canSeparate: true)
        XCTAssertTrue(simple.contains("can see who is in To.") && simple.contains("cancel and choose Send separately"))
        XCTAssertFalse(simple.contains("Cc"))
        XCTAssertEqual(ComposerSendConfirmation(draft: draft, intent: .send, isGroup: true).action, "Send as group")
        XCTAssertEqual(ComposerSendConfirmation(draft: message(to: Self.pair, sendAt: 9), intent: .send, isGroup: true).action,
                       "Schedule as group")
        XCTAssertFalse(ComposerSendConfirmation(draft: draft, intent: .send, isGroup: true).approves(draft, intent: .send))
    }

    func testAStaleEditorLearnsFromItsSaveAndNeedsApprovalOfThatRevision() async throws {
        let (mail, _) = try await inbox()
        for time in [nil, Date.now.addingTimeInterval(3600).unixSeconds] {
            let editor = marking(try await compose(mail, sendAt: time))
            XCTAssertFalse(editor.wasSeparate)
            let first = try await sendGroup(editor, acknowledged: false, expecting: "groupConfirmationRequired")
            XCTAssertTrue(first.isEmpty)
            XCTAssertTrue(editor.wasSeparate)

            let reviewed = editor.draft
            editor.draft.to += ", lee@paper.example"
            editor.draft.revision += 1
            let stale = try await sendGroup(editor, reviewed, acknowledged: true, expecting: "conflict")
            XCTAssertTrue(stale.isEmpty, "An edit needs another confirmation")

            let approved = try await sendGroup(editor, acknowledged: true, expecting: "storage")
            XCTAssertEqual(approved.map(\.op), ["queue"])
            XCTAssertEqual(approved.first?.acknowledgeGroup, true)
            XCTAssertEqual(approved.first?.expectedRevision, editor.draft.revision)
            XCTAssertEqual(approved.first?.draft, editor.draft)
            let again = try await sendGroup(editor, acknowledged: false, expecting: "groupConfirmationRequired")
            XCTAssertTrue(again.isEmpty, "An approval covers one attempt")

            editor.draft.to = "maya@paper.example"
            editor.draft.revision += 1
            let single = try await sendGroup(editor, acknowledged: false, expecting: "storage")
            XCTAssertEqual(single.count, 1)
            XCTAssertNil(single.first?.acknowledgeGroup)
        }
    }

    func testAnEngineRefusalIsRememberedAndOtherDraftsSendAsBefore() async throws {
        let (mail, _) = try await inbox()
        let editor = try await compose(mail)
        let ordinary = try await sendGroup(editor, acknowledged: false, expecting: "storage")
        XCTAssertEqual(ordinary.count, 1)
        XCTAssertNil(ordinary.first?.acknowledgeGroup)
        XCTAssertFalse(editor.wasSeparate)
        let refused = try await sendGroup(editor, acknowledged: false, code: "groupConfirmationRequired",
                                          expecting: "groupConfirmationRequired")
        XCTAssertEqual(refused.count, 1)
        XCTAssertTrue(editor.wasSeparate)
        let local = try await sendGroup(editor, acknowledged: false, expecting: "groupConfirmationRequired")
        XCTAssertTrue(local.isEmpty)
    }

    func testGroupApprovalNeverJoinsASeparateSendAndBindsAMissingDraft() async throws {
        let (mail, _) = try await inbox()
        let editor = marking(try await compose(mail))
        let separate = try approval(editor)
        let mixed = try await sendGroup(editor, intent: .sendSeparately, separate: separate, acknowledged: true, expecting: "conflict")
        XCTAssertTrue(mixed.isEmpty)
        let alone = try await sendGroup(editor, intent: .sendSeparately, separate: separate, acknowledged: false, expecting: "storage")
        XCTAssertEqual(alone.map(\.op), ["queueSeparately"])
        XCTAssertNil(alone.first?.acknowledgeGroup)

        _ = try await sendGroup(editor, acknowledged: true, code: "draftMissing", expecting: "draftMissing")
        let dropped = try await sendGroup(editor, acknowledged: false, missing: true, expecting: "conflict")
        XCTAssertTrue(dropped.isEmpty)
        _ = try await sendGroup(editor, acknowledged: true, code: "draftMissing", expecting: "draftMissing")
        let both = try await sendGroup(editor, acknowledged: true, missing: true, expecting: "storage")
        XCTAssertEqual(both.first?.acknowledgeGroup, true)
        XCTAssertEqual(both.first?.acknowledgeMissing, true)
    }

    func testSendAndDoneCarriesTheSameApproval() async throws {
        let (mail, engine) = try await inbox()
        let account = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: account.id, threadId: "quote", mode: .reply), lane: .write)
        draft.to = Self.pair
        draft.body = "Ready"
        draft.revision += 1
        let editor = EditorSession(engine: engine, draft: try marked(draft), account: account, sender: account.email, existing: false)
        XCTAssertTrue(editor.wasSeparate)
        let blocked = try await sendGroup(editor, intent: .sendAndDone, acknowledged: false, expecting: "groupConfirmationRequired")
        XCTAssertTrue(blocked.isEmpty)
        let approved = try await sendGroup(editor, intent: .sendAndDone, acknowledged: true, expecting: "storage")
        XCTAssertEqual(approved.map(\.op), ["queueAndDone"])
        XCTAssertEqual(approved.first?.acknowledgeGroup, true)
        XCTAssertEqual(approved.first?.expectedRevision, editor.draft.revision)
    }

    func testACopyOpenedInPlaceKeepsTheQuestion() async throws {
        let (mail, _) = try await inbox()
        let editor = marking(try await compose(mail))
        try await editor.flush()
        XCTAssertTrue(editor.wasSeparate)
        mail.editor = editor
        // The editor must still ask if a copy from an older app lacks the mark.
        let copy = try await compose(mail).draft
        XCTAssertNil(copy.wasSeparate)
        try mail.replaceEditor(editor, copy: copy)
        XCTAssertEqual(mail.editor?.id, copy.id)
        XCTAssertEqual(mail.editor?.wasSeparate, true)
    }

    func testUndoOfASeparateSendNeedsApprovalBeforeTheEngineQueuesAGroup() async throws {
        let (mail, engine) = try await inbox()
        let sent = try await queueGroup(mail, engine)
        XCTAssertTrue(sent.wasSeparate)
        mail.undoLast(mail.notice?.receipt)
        try await ready { mail.editor != nil }
        let restored = try XCTUnwrap(mail.editor)
        XCTAssertEqual(restored.draft.wasSeparate, true)
        XCTAssertTrue(restored.wasSeparate)
        await mail.waitForEdits()

        // The engine refuses even if an editor doesn't ask.
        let bare = MailRequest(op: "queue", draft: restored.draft, sender: restored.sender,
                               expectedRevision: restored.draft.revision)
        do {
            let _: MailQueue = try await engine.call(bare, lane: .write)
            XCTFail("A group was queued without approval")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "groupConfirmationRequired")
        }
        try await restored.queue(restored.draft, acknowledgeGroup: true)
        XCTAssertNil(restored.queuedItem?.separateCount)
        try await restored.cancel()
        XCTAssertTrue(restored.wasSeparate)
    }

    private func show(_ editor: EditorSession, in mail: Workspace) -> NSWindow {
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 540),
                              styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(rootView: ComposeHost(session: editor).environment(mail))
        window.orderForLayout()
        window.contentView?.layoutSubtreeIfNeeded()
        return window
    }

    private func close(_ window: NSWindow) {
        if let sheet = window.attachedSheet { window.endSheet(sheet) }
        window.close()
    }

    private func optionCommandReturn(in window: NSWindow) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: [.option, .command], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: "\r", charactersIgnoringModifiers: "\r",
            isARepeat: false, keyCode: 36))
    }

    func testOptionCommandReturnOpensTheSeparateReviewWithoutSubmitting() async throws {
        let (mail, _) = try await inbox()
        let editor = try await compose(mail)
        let window = show(editor, in: mail)
        defer { close(window) }
        XCTAssertEqual(ComposerCommand.sendSeparately.shortcutText, "⌥⌘↩")
        let key = try optionCommandReturn(in: window)
        guard window.performKeyEquivalent(with: key) else { return XCTFail("No shortcut for Send separately") }
        try await ready { window.attachedSheet != nil }
        XCTAssertFalse(window.performKeyEquivalent(with: key))
        XCTAssertNil(editor.queuedItem)
        XCTAssertFalse(editor.inOutbox)
    }

    func testOptionCommandReturnNeverSendsADraftThatCannotBeSeparated() async throws {
        let one = "maya@paper.example"
        let cases: [(String, String, String, Bool)] = [
            (Self.pair, "lee@", "", true), (one, "", "bo@paper.example", true), (one + ", bo@", "", "", true),
            (people(26), "", "", true), (one, "", "", false),
        ]
        for (to, cc, bcc, handled) in cases {
            let (mail, engine) = try await inbox()
            let editor = try await compose(mail)
            editor.draft.to = to
            editor.draft.cc = cc
            editor.draft.bcc = bcc
            editor.draft.revision += 1
            let window = show(editor, in: mail)
            defer { close(window) }
            XCTAssertEqual(window.performKeyEquivalent(with: try optionCommandReturn(in: window)), handled, "\(to) \(cc) \(bcc)")
            try await Task.sleep(for: .milliseconds(200))
            XCTAssertNil(window.attachedSheet, "There is nothing to confirm")
            XCTAssertNil(editor.queuedItem)
            XCTAssertFalse(editor.busy || editor.inOutbox)
            let rows: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertFalse(rows.contains { $0.draftId == editor.id })
        }
    }

    func testComposingMarksOnlyAKnownNewMessage() async throws {
        let (mail, _) = try await inbox()
        mail.compose(.new, from: try XCTUnwrap(mail.accounts.first { $0.id == "work" }))
        try await ready { mail.editor != nil }
        XCTAssertEqual(mail.editor?.isNew, true)
        mail.closeEditor(try XCTUnwrap(mail.editor?.id))
        try await settle(mail)
        try await ready { mail.editor == nil && !mail.working && mail.composeSource != nil }
        mail.compose(.forward)
        try await ready { mail.editor != nil }
        XCTAssertEqual(mail.editor?.isNew, false)
        XCTAssertEqual(mail.editor?.isForward, true)
    }
}
