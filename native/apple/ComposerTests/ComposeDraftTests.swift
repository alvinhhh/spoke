import XCTest
@testable import Spoke

final class ComposeDraftTests: XCTestCase {
    private let work = ComposerIdentity(accountId: "work", label: "Work", name: "Sam", address: "sam@work.example")
    private let now = Date(unixSeconds: 1_800_000_000)

    private func issues(_ draft: ComposeDraft, limit: Int = 100) -> [DraftIssue] {
        draft.issues(identities: [work], attachmentLimit: limit, now: now)
    }

    @MainActor
    func testSendAndDoneEligibilityAndShortcuts() {
        var draft = ComposeDraft(id: "d", accountId: "work", threadId: "thread", to: "a@b.co")
        XCTAssertTrue(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: false))
        XCTAssertFalse(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: true))
        XCTAssertEqual(ComposerSendIntent.sendAndDone.title(for: draft), "Send & Done")
        draft.sendAt = now.unixSeconds
        XCTAssertTrue(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: false))
        XCTAssertFalse(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: true))
        XCTAssertTrue(ComposerSendIntent.send.isAvailable(for: draft, isForward: false))
        XCTAssertEqual(ComposerSendIntent.send.title(for: draft), "Schedule")
        let confirmation = ComposerSendConfirmation(draft: draft, intent: .sendAndDone)
        XCTAssertEqual(confirmation.action, "Schedule & Done")
        XCTAssertFalse(confirmation.approves(draft, intent: .send))
        draft.sendAt = now.unixSeconds + 60
        XCTAssertFalse(confirmation.approves(draft, intent: .sendAndDone))
        draft.sendAt = nil
        draft.threadId = nil
        XCTAssertFalse(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: false))
        draft.threadId = ""
        XCTAssertFalse(ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: false))
        XCTAssertEqual(ComposerCommand.sendAndDone.key, .return)
        XCTAssertEqual(ComposerCommand.sendAndDone.modifiers, [.command, .shift])
        XCTAssertEqual(ComposerCommand.send.modifiers, .command)
    }

    func testSendConfirmationBindsIntentAndExactDraft() {
        var draft = ComposeDraft(id: "d", accountId: "work", threadId: "thread", to: "a@b.co", body: "Caf\u{e9}")
        let confirmation = ComposerSendConfirmation(draft: draft, intent: .sendAndDone)
        XCTAssertTrue(confirmation.approves(draft, intent: .sendAndDone))
        XCTAssertFalse(confirmation.approves(draft, intent: .send))
        draft.revision += 1
        XCTAssertFalse(confirmation.approves(draft, intent: .sendAndDone))
        draft = confirmation.draft
        draft.body = "Cafe\u{301}"
        XCTAssertEqual(draft, confirmation.draft)
        XCTAssertFalse(confirmation.approves(draft, intent: .sendAndDone))
    }

    func testDraftUsesTheHostFieldNames() throws {
        let draft = ComposeDraft(
            id: "d", accountId: "work", threadId: "t", to: "a@b.co",
            attachments: [ComposeAttachment(name: "a.txt", mime: "text/plain", data: "aGk=")],
            sendAt: 1, remindAt: 2, revision: 3)
        let data = try JSONEncoder().encode(draft)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(object.keys), [
            "id", "accountId", "threadId", "to", "cc", "bcc", "subject", "body", "attachments",
            "sendAt", "remindAt", "revision",
        ])
        XCTAssertEqual(try JSONDecoder().decode(ComposeDraft.self, from: data), draft)
        XCTAssertEqual(draft.attachments[0].byteCount, 2)
    }

    /// The Mac pins the sender above the message, so the bar beside Send only says who gets it.
    @MainActor
    func testTheMacNamesTheRecipientAndKeepsRoomToWrite() {
        func summary(to: String = "", cc: String = "", bcc: String = "") -> String {
            ComposerAudience(ComposeDraft(id: "d", accountId: "work", to: to, cc: cc, bcc: bcc)).summary
        }
        XCTAssertEqual(summary(), "No recipients")
        XCTAssertEqual(summary(to: "dana@b.co"), "", "The address is already visible")
        XCTAssertEqual(summary(to: "Dana Reyes <dana@b.co>"), "To dana@b.co", "The field shows only the name")
        XCTAssertEqual(summary(to: "a@b.co", cc: "c@b.co"), "2 recipients")
        XCTAssertEqual(summary(bcc: "private@b.co"), "1 Bcc recipient")
        XCTAssertEqual(summary(bcc: "private@b.co, second@b.co"), "2 Bcc recipients")
        XCTAssertEqual(summary(to: "dana"), "No recipients")

        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 130, available: 420), 130)
        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 138, available: 244, inline: true), 138)
        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 400, available: 244, inline: true), 144)
        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 400, available: 180, inline: true), 90)
        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 900, available: 420), 210)
        XCTAssertEqual(PinnedHeaderLayout.headerHeight(ideal: 900, available: 600), 360)
    }

    func testIssuesBlockSending() {
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "")), [.noAccount, .noRecipients])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "gone", to: "a@b.co")), [.accountUnavailable])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "work", bcc: "a@b.co, dana")), [.incompleteAddress("dana")])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "work", to: "a@b.co")), [])
    }

    func testSendIssuesChooseTheMatchingAddressField() throws {
        var draft = ComposeDraft(id: "d", accountId: "work")
        func target() throws -> ComposerField? {
            ComposerField.correction(for: try XCTUnwrap(issues(draft).first), in: draft)
        }
        XCTAssertEqual(try target(), .to)
        draft.to = "first, a@b.co"
        draft.cc = "second, b@c.co"
        draft.bcc = "third"
        XCTAssertEqual(try target(), .to)
        draft.to = "a@b.co"
        XCTAssertEqual(try target(), .cc)
        draft.cc = "b@c.co"
        XCTAssertEqual(try target(), .bcc)
        XCTAssertNil(ComposerField.correction(for: .incompleteAddress("other"), in: draft))
        XCTAssertNil(ComposerField.correction(for: .sendTimePassed, in: draft))
    }

    func testDeliveryProblemsMatchTheirOutcome() {
        XCTAssertNil(ComposerOutboxState.sending.deliveryProblem)
        XCTAssertNil(ComposerOutboxState.editing.deliveryProblem)
        XCTAssertTrue(ComposerOutboxState.unconfirmed.deliveryProblem?.contains("Check Sent") == true)
        XCTAssertTrue(ComposerOutboxState.failed("Offline.").deliveryProblem?.contains("Offline.") == true)
    }

    func testFollowUpMustComeAfterTheUndoWindow() {
        var draft = ComposeDraft(id: "d", accountId: "work", to: "a@b.co", remindAt: now.unixSeconds + 30)
        func check(_ seconds: Int) -> [DraftIssue] {
            draft.issues(identities: [work], attachmentLimit: 100, undoSendSeconds: seconds, now: now)
        }
        XCTAssertEqual(check(30), [.reminderTooEarly])
        XCTAssertTrue(check(20).isEmpty)
        draft.sendAt = now.unixSeconds + 15
        XCTAssertTrue(check(30).isEmpty)
        draft.sendAt = now.unixSeconds + 4
        draft.remindAt = now.unixSeconds + 10
        XCTAssertEqual(check(5), [.reminderTooEarly])
    }

    func testTimesMustBeAheadAndInOrder() {
        var draft = ComposeDraft(id: "d", accountId: "work", to: "a@b.co", sendAt: now.unixSeconds)
        XCTAssertEqual(issues(draft), [.sendTimePassed])
        draft.sendAt = now.unixSeconds + 100
        draft.remindAt = now.unixSeconds + 100
        XCTAssertEqual(issues(draft), [.reminderTooEarly])
        draft.remindAt = now.unixSeconds + 101
        XCTAssertEqual(issues(draft), [])
    }

    func testUnchangedDeliveryMinuteKeepsTheExactScheduledTime() {
        let start = TimeSheet.minute(now)
        let original = start.addingTimeInterval(52)
        XCTAssertNil(TimeSheet.replacement(for: original, selection: start))
        XCTAssertNil(TimeSheet.replacement(for: original, selection: start.addingTimeInterval(59)))
        XCTAssertEqual(TimeSheet.replacement(for: original, selection: start.addingTimeInterval(60)),
                       start.addingTimeInterval(60))
        XCTAssertEqual(TimeSheet.replacement(for: original, selection: start.addingTimeInterval(-1)),
                       start.addingTimeInterval(-60))
    }

    func testPickerRechecksTheTimeWhenTheActionIsInvoked() {
        let choice = now.addingTimeInterval(3600)
        XCTAssertNil(TimeSheet.timeProblem(for: choice, now: now))
        XCTAssertNotNil(TimeSheet.timeProblem(for: choice, now: choice))
        XCTAssertNotNil(TimeSheet.timeProblem(for: choice, now: choice.addingTimeInterval(1)))
        XCTAssertNotNil(TimeSheet.timeProblem(for: choice.addingTimeInterval(0.5), now: choice))
        XCTAssertNil(TimeSheet.timeProblem(for: nil, now: choice, earliest: choice, before: now))
    }

    func testPickerKeepsTheSendTimeBeforeTheReminder() {
        let send = now.addingTimeInterval(3600)
        let reminder = send.addingTimeInterval(60)
        XCTAssertNil(TimeSheet.timeProblem(for: send, now: now, before: reminder))
        XCTAssertNotNil(TimeSheet.timeProblem(for: reminder, now: now, before: reminder))
        XCTAssertNotNil(TimeSheet.timeProblem(for: reminder.addingTimeInterval(60), now: now, before: reminder))
        XCTAssertNotNil(TimeSheet.timeProblem(for: send, now: now, earliest: reminder))
        XCTAssertNil(TimeSheet.timeProblem(for: reminder, now: now, earliest: reminder))
        XCTAssertEqual(TimeSheet.timeProblem(for: send, now: now, earliest: send, before: send),
                       "Move or remove the reminder first.")
    }

    func testCustomTimeKeepsTheSelectedLocalMinuteAcrossTheRepeatedHour() throws {
        var local = Calendar(identifier: .gregorian)
        local.timeZone = try XCTUnwrap(TimeZone(identifier: "America/Los_Angeles"))
        for time in ["2026-11-01T08:30:00Z", "2026-11-01T09:30:00Z"] {
            let minute = try Date(time, strategy: .iso8601)
            let picked = TimeSheet.minute(minute.addingTimeInterval(42), calendar: local)
            XCTAssertEqual(picked, minute)
            XCTAssertNotNil(TimeSheet.timeProblem(for: picked, now: minute.addingTimeInterval(10)))
        }
    }

    func testAttachmentLimitUsesDecodedSize() {
        let file = ComposeAttachment(name: "a", mime: "text/plain", data: Data(count: 100).base64EncodedString())
        let draft = ComposeDraft(id: "d", accountId: "work", to: "a@b.co", attachments: [file])
        XCTAssertEqual(issues(draft, limit: 100), [])
        XCTAssertEqual(issues(draft, limit: 99), [.attachmentsTooLarge(limit: 99)])
    }

    func testOutboxNeverOffersCancelAfterHandover() {
        XCTAssertTrue(ComposerOutboxState.queued(until: now + 1).canCancel(at: now))
        XCTAssertFalse(ComposerOutboxState.queued(until: now).canCancel(at: now))
        XCTAssertFalse(ComposerOutboxState.sending.canCancel(at: now))
        XCTAssertFalse(ComposerOutboxState.unconfirmed.canCancel(at: now))
        XCTAssertFalse(ComposerOutboxState.unconfirmed.allowsEditing)
        XCTAssertTrue(ComposerOutboxState.failed("").allowsEditing)
    }

    func testDeliveryTimeUsesLocalDaysAcrossMidnightAndClockChanges() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "America/New_York"))
        let locale = Locale(identifier: "en_US")
        for day in [DateComponents(year: 2026, month: 3, day: 8),
                    DateComponents(year: 2026, month: 11, day: 1),
                    DateComponents(year: 2027, month: 1, day: 1)] {
            let midnight = try XCTUnwrap(calendar.date(from: day))
            let eight = try XCTUnwrap(calendar.date(bySettingHour: 8, minute: 0, second: 0, of: midnight))
            func description(_ reference: Date) -> String {
                eight.deliveryTime(relativeTo: reference, calendar: calendar, locale: locale)
            }
            XCTAssertTrue(description(midnight - 1).hasPrefix("Tomorrow at 8:00"))
            XCTAssertTrue(description(midnight).hasPrefix("Today at 8:00"))
            XCTAssertTrue(description(midnight - 90_000).contains(String(try XCTUnwrap(day.year))))
            XCTAssertFalse(description(eight + 90_000).hasPrefix("Today"))
        }
    }

    func testTimeOptionsAreInTheFuture() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "America/New_York"))
        let start = try XCTUnwrap(calendar.date(from: DateComponents(year: 2026, month: 3, day: 6, hour: 9)))
        for hour in 0..<(24 * 8) {
            let moment = start.addingTimeInterval(Double(hour) * 3_600)
            let options = TimeOption.sending(now: moment, calendar: calendar)
            XCTAssertTrue(options.allSatisfy { $0.date > moment })
            XCTAssertEqual(Set(options.map(\.date)).count, options.count)
            XCTAssertEqual(calendar.component(.hour, from: try XCTUnwrap(options.last).date), 8)
        }
    }

    func testAttachmentLoaderChecksSizeAndType() throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).txt")
        try Data("hello".utf8).write(to: url)
        defer { try? FileManager.default.removeItem(at: url) }
        let loaded = try AttachmentLoader.load(url, remaining: 5, limit: 5)
        XCTAssertEqual(loaded.mime, "text/plain")
        XCTAssertEqual(Data(base64Encoded: loaded.data), Data("hello".utf8))
        XCTAssertThrowsError(try AttachmentLoader.load(url, remaining: 4, limit: 5)) {
            XCTAssertEqual($0 as? AttachmentError, .tooLarge(name: url.lastPathComponent, limit: 5))
        }
    }
}

final class RecipientFieldStateTests: XCTestCase {
    func testTypingCommitsFinishedAddressesAndKeepsPartialText() {
        var state = RecipientFieldState()
        state.type("a@b.co,")
        state.type("dan")
        XCTAssertEqual(state.recipients.map(\.raw), ["a@b.co"])
        XCTAssertEqual(state.entry, "dan")
        XCTAssertEqual(state.serialized, "a@b.co, dan")

        let ids = state.recipients.map(\.id)
        state.sync(from: "a@b.co, dan")
        XCTAssertEqual(state.recipients.map(\.id), ids, "An echo from the host must not disturb typing")
        XCTAssertEqual(state.entry, "dan")
    }

    func testTwoRecipientsWithoutACommaAreRejectedWhole() {
        for text in [
            "Alice <a@example.com> Bob <b@example.com>", "<a@example.com> <b@example.com>",
            "a@example.com Bob <b@example.com>", "a@example.com <b@example.com>",
            "\"Alice\" <a@example.com> \"Bob\" <b@example.com>", "\"Alice <a@example.com>, Bob <b@example.com>",
            "Alice <a@example.com, Bob <b@example.com>", "a@example.com b@example.com",
        ] {
            let state = RecipientFieldState(text)
            XCTAssertEqual(state.recipients.map(\.raw), [text])
            XCTAssertEqual(state.recipients.map(\.isValid), [false], text)
            XCTAssertEqual(state.recipients.first?.displayName, text, "The user must see both")
            XCTAssertEqual(state.serialized, text)
            let draft = ComposeDraft(id: "d", accountId: "work", to: text)
            let identity = ComposerIdentity(accountId: "work", label: "Work", name: "", address: "")
            XCTAssertEqual(draft.issues(identities: [identity], attachmentLimit: 1), [.incompleteAddress(text)])
        }
    }

    func testARejectedEntryIsNotMistakenForARepeat() {
        let state = RecipientFieldState("b@example.com, Alice <a@example.com> Bob <b@example.com>, Dana <>, Sam <>")
        XCTAssertEqual(state.recipients.count, 4)
    }

    func testCompleteRecipientsAreWrittenAsBareAddresses() {
        var state = RecipientFieldState("\"Reyes, Dana\" <dana@example.com>; Sam <sam@d.co>\na@b.co <a@b.co>")
        XCTAssertEqual(state.serialized, "dana@example.com, sam@d.co, a@b.co")
        XCTAssertEqual(state.recipients[0].displayName, "Reyes, Dana")
        let ids = state.recipients.map(\.id)
        state.sync(from: "dana@example.com, sam@d.co, a@b.co")
        XCTAssertEqual(state.recipients.map(\.id), ids, "The echo must not lose the names on screen")

        state.type("Kim <kim@e.co>")
        XCTAssertEqual(state.serialized, "dana@example.com, sam@d.co, a@b.co, kim@e.co")
    }

    func testRewritingALineLeavesTypingAlone() {
        // The second address repeats the first until its last letter is typed.
        var state = RecipientFieldState("dan@example.co")
        for text in ["d", "dan@example.co", "dan@example.com", "Dan <d@e", "\"Dan", "Dan <d@e.co>", "x y"] {
            state.type(text)
            XCTAssertEqual(state.entry, text)
            XCTAssertEqual(RecipientFieldState.bareAddresses(in: state.serialized), state.serialized)
        }
    }

    func testNamesWithCommasAndPastedLists() {
        let text = "\"Reyes, Dana\" <dana@example.com>; b@c.co\nSam <sam@d.co>"
        let state = RecipientFieldState(text)
        XCTAssertEqual(state.recipients.map(\.address), ["dana@example.com", "b@c.co", "sam@d.co"])
        XCTAssertEqual(state.recipients[0].name, "Reyes, Dana")
        XCTAssertTrue(state.recipients.allSatisfy(\.isValid))
        XCTAssertEqual(RecipientFieldState(state.serialized).recipients.map(\.address), state.recipients.map(\.address))
    }

    func testLineBreaksNeverReachTheHeader() {
        let state = RecipientFieldState("\"a\r\nBcc: x@y.co\" <a@b.co>\u{0}")
        XCTAssertFalse(state.serialized.contains { $0.isNewline || $0 == "\0" })
    }

    func testEachAddressHasASeparateLabelAndStableActions() {
        var state = RecipientFieldState("Dana <press@print.example>, Dana <proof@print.example>, front@print.example")
        let recipients = state.recipients
        XCTAssertEqual(recipients.map(\.spokenLabel), [
            "Dana, press@print.example", "Dana, proof@print.example", "front@print.example",
        ])
        XCTAssertEqual(Recipient("unfinished").spokenLabel, "unfinished, not one complete email address")
        state.remove(recipients[0].id)
        state.edit(recipients[1].id)
        XCTAssertEqual(state.entry, "Dana <proof@print.example>")
        // A repeated action from an old accessibility element cannot affect its neighbor.
        state.remove(recipients[1].id)
        state.removeLast()
        XCTAssertEqual(state.recipients, [recipients[2]])
        XCTAssertEqual(state.entry, "Dana <proof@print.example>")
    }

    func testCorrectingAnAddressPreservesOrderThroughAutosaveAndTab() {
        let initial = "front@print.example, proof@print.example, press@print.example"
        var state = RecipientFieldState(initial)
        let ids = state.recipients.map(\.id)
        state.edit(ids[1])
        XCTAssertEqual(state.serialized, initial)
        state.type("correct")
        XCTAssertEqual(state.serialized, "front@print.example, correct, press@print.example")
        state.sync(from: state.serialized)
        XCTAssertEqual(state.entry, "correct")
        state.type("correct@print.example")
        state.commit()
        XCTAssertEqual(state.serialized, "front@print.example, correct@print.example, press@print.example")
        XCTAssertEqual(state.recipients.first?.id, ids.first)
        XCTAssertEqual(state.recipients.last?.id, ids.last)
    }

    func testAddressCorrectionTracksRemovalsAndAPastedList() {
        var state = RecipientFieldState("first@a.co, second@a.co, third@a.co")
        let ids = state.recipients.map(\.id)
        state.edit(ids[1])
        state.remove(ids[0])
        state.type("a@b.co, b@b.co")
        XCTAssertEqual(state.serialized, "a@b.co, b@b.co, third@a.co")
        state.edit(ids[2])
        state.type("last@b.co,")
        state.type("next@b.co")
        state.commit()
        XCTAssertEqual(state.serialized, "a@b.co, b@b.co, last@b.co, next@b.co")
        state.edit(state.recipients[0].id)
        state.sync(from: "replacement@b.co")
        state.type("after@b.co")
        XCTAssertEqual(state.serialized, "replacement@b.co, after@b.co")
    }

    func testEditingKeepsBothTexts() {
        var state = RecipientFieldState("a@b.co, c@d.co")
        state.type("e@f")
        state.edit(state.recipients[0].id)
        XCTAssertEqual(state.entry, "a@b.co")
        XCTAssertEqual(state.recipients.map(\.raw), ["c@d.co", "e@f"])
    }

    func testRepeatsAreDroppedAndMisleadingNamesShown() {
        XCTAssertEqual(RecipientFieldState("a@b.co, A@B.co").recipients.count, 1)
        let recipient = Recipient("\"boss@work.example\" <other@elsewhere.example>")
        XCTAssertTrue(recipient.isValid)
        XCTAssertEqual(recipient.displayName, recipient.raw)
    }

    func testValidity() {
        for bad in ["dana", "a@b", "a b@c.co", "@c.co", "a@@c.co", "a@.co", "a@-c.co", "Dana <>", "a..b@c.co"] {
            XCTAssertFalse(Recipient(bad).isValid, bad)
        }
        for good in ["a+b@c.co", "Dana <d@e.example>", "ü@exämple.de"] { XCTAssertTrue(Recipient(good).isValid, good) }
    }
}

final class MessageBodyTests: XCTestCase {
    private let samples = [
        "", "Hi", "Hi\n\n", "-- \nSam", "\n\n-- \nSam", "Hi\n\n-- \nSam\n\nOn 3 June, a@b.co wrote:\n> x\n>\n> y\n",
        "Hi\r\n\r\n-- \r\nSam", "> only quote", "a\n> b\nc", "-- ", "Hi\n\n---------- Forwarded message ---------\nFrom: x",
        "On Mon, Dana Reyes\nwrote:\n> hello", "Hi\n--\nSam", "Hi\r\n--\r\nSam\r\n\r\n> x\r\nanswer", "--",
        "Hi\n\n-- \nSam\n\nOn 3 June, a@b.co wrote:\n> x\nanswer\n> y", "a\n-- \n> b\n-- \nc", "a\n--\nb\n\n-- \nSam",
    ]

    func testPartsAlwaysJoinBack() {
        for sample in samples { XCTAssertEqual(MessageBody(sample).text, sample) }
    }

    func testFindsMessageSignatureAndQuote() {
        let body = MessageBody("Hi\n\n-- \nSam\n\nOn 3 June, a@b.co wrote:\n> x")
        XCTAssertEqual(body.message, "Hi")
        XCTAssertEqual(body.signatureText, "Sam")
        XCTAssertEqual(body.quote, "\n\nOn 3 June, a@b.co wrote:\n> x")
        XCTAssertEqual(MessageBody("On Mon, Dana Reyes\nwrote:\n> hello").message, "")
        XCTAssertEqual(MessageBody("a\n> b\nc").message, "a\n> b\nc")
    }

    func testSignatureSwapLeavesTheRestAlone() {
        let quote = "\n\nOn 3 June, a@b.co wrote:\n> x"
        XCTAssertEqual(
            MessageBody("Hi\n\n-- \nSam" + quote).replacingSignature(with: "Sam B."), "Hi\n\n-- \nSam B." + quote)
        XCTAssertEqual(MessageBody("Hi\n\n-- \nSam" + quote).replacingSignature(with: nil), "Hi" + quote)
    }

    func testChangingTheSignatureKeepsHistoryAndInlineAnswers() {
        let history = "\n\nOn 3 June, a@b.co wrote:\n> Friday?"
        for tail in [
            history + "\nYes, Friday.", history + "\nYes.\n> And price?", history + "\nYes.\n> And price?\nUSD 650",
            history + "\n\nYes.\n\n> And price?\n\n\n", "\n\nDana schreef:\n> Friday?\nYes",
            "\nOn Mon, Dana Reyes\nwrote:\n\n> Friday?\nYes",
        ] {
            let body = MessageBody("Hi\n\n-- \nSam\n+1 555" + tail)
            XCTAssertEqual(body.message, "Hi")
            XCTAssertEqual(body.replacingSignature(with: nil), "Hi" + tail)
            XCTAssertEqual(body.replacingSignature(with: "New"), "Hi\n\n-- \nNew" + tail)
            XCTAssertEqual(body.replacingMessage(with: "Hello"), "Hello\n\n-- \nSam\n+1 555" + tail)
        }
    }

    func testTextBelowTheSignatureIsKept() {
        let body = MessageBody("Hi\n\n-- \nSam\n\nPS: call me")
        XCTAssertEqual(body.replacingSignature(with: nil), "Hi\n\nPS: call me")
        XCTAssertEqual(body.replacingSignature(with: "New"), "Hi\n\n-- \nNew\n\nPS: call me")
        XCTAssertTrue(body.keepsTextBelowSeparator())
        XCTAssertFalse(MessageBody("Hi\n\n-- \nSam").keepsTextBelowSeparator())

        let unclear = "Hi\n\n-- \n\nIs this mine?"
        XCTAssertEqual(MessageBody(unclear).replacingSignature(with: nil), unclear)
    }

    func testASavedSignatureIsRemovedInFull() {
        let known = ["Sam", "Sam\n\nConfidential"]
        for separator in ["-- ", "--", "\u{2014}"] {
            let body = MessageBody("Hi\r\n\r\n\(separator)\r\nSam\r\n\r\nConfidential\r\n\r\nPS: mine")
            XCTAssertEqual(body.replacingSignature(with: nil, known: known), "Hi\r\n\r\nPS: mine")
        }
        let body = MessageBody("Hi\n\n-- \nSam\n\nConfidential\n")
        XCTAssertEqual(body.replacingSignature(with: nil, known: known), "Hi")
        XCTAssertFalse(body.keepsTextBelowSeparator(known: known))
    }

    func testDashesWithoutTheSpaceEndTheMessageButAreNotDeleted() {
        for separator in ["--", "--  ", " --", "\u{2014}"] {
            let text = "Hi\n\n\(separator)\nSam\n+1 555"
            let body = MessageBody(text)
            XCTAssertEqual(body.message, "Hi")
            XCTAssertEqual(body.signatureText, "Sam\n+1 555")
            XCTAssertEqual(body.replacingSignature(with: nil), text)
            XCTAssertEqual(body.replacingSignature(with: "New"), text + "\n\n-- \nNew")
            XCTAssertTrue(body.keepsTextBelowSeparator())
        }
        XCTAssertEqual(MessageBody("Well -- yes\n--force\n---").message, "Well -- yes\n--force\n---")

        let options = MessageBody("A\n--\nB\n\n-- \nSam")
        XCTAssertEqual(options.message, "A")
        XCTAssertEqual(options.replacingSignature(with: "New"), "A\n--\nB\n\n-- \nNew")
    }

    func testASecondSignatureChangeReplacesTheFirst() {
        let quote = "\n\nOn 3 June, a@b.co wrote:\n> x"
        for start in ["Hi", "Hi\n--\nmaybe mine", "Hi\n> old\nanswer"] {
            let first = MessageBody(start + quote).replacingSignature(with: "One")
            XCTAssertEqual(first, start + "\n\n-- \nOne" + quote)
            XCTAssertEqual(MessageBody(first).replacingSignature(with: "Two"), start + "\n\n-- \nTwo" + quote)
        }
    }

    func testTextEditReproducesTheNewText() {
        let texts = samples + ["Hi 👩‍👩‍👧", "Hi 👩‍👩‍👦 there", "aaa", "aaaa", "Hi Dana"]
        for old in texts {
            for new in texts {
                let edit = TextEdit(from: old, to: new)
                let result = (old as NSString).replacingCharacters(in: edit.range, with: edit.replacement)
                XCTAssertEqual(result, new)
            }
        }
    }
}
