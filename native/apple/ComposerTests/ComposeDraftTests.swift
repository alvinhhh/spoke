import XCTest
@testable import Spoke

final class ComposeDraftTests: XCTestCase {
    private let work = ComposerIdentity(accountId: "work", label: "Work", name: "Sam", address: "sam@work.example")
    private let now = Date(unixSeconds: 1_800_000_000)

    private func issues(_ draft: ComposeDraft, limit: Int = 100) -> [DraftIssue] {
        draft.issues(identities: [work], attachmentLimit: limit, now: now)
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

    func testIssuesBlockSending() {
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "")), [.noAccount, .noRecipients])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "gone", to: "a@b.co")), [.accountUnavailable])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "work", bcc: "a@b.co, dana")), [.incompleteAddress("dana")])
        XCTAssertEqual(issues(ComposeDraft(id: "d", accountId: "work", to: "a@b.co")), [])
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

    func testNamesWithCommasAndPastedLists() {
        let text = "\"Reyes, Dana\" <dana@example.com>; b@c.co\nSam <sam@d.co>"
        let state = RecipientFieldState(text)
        XCTAssertEqual(state.recipients.map(\.address), ["dana@example.com", "b@c.co", "sam@d.co"])
        XCTAssertEqual(state.recipients[0].name, "Reyes, Dana")
        XCTAssertTrue(state.recipients.allSatisfy(\.isValid))
        XCTAssertEqual(RecipientFieldState(state.serialized).recipients.map(\.raw), state.recipients.map(\.raw))
    }

    func testLineBreaksNeverReachTheHeader() {
        let state = RecipientFieldState("\"a\r\nBcc: x@y.co\" <a@b.co>\u{0}")
        XCTAssertFalse(state.serialized.contains { $0.isNewline || $0 == "\0" })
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
        let recipient = Recipient("boss@work.example <other@elsewhere.example>")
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
        "On Mon, Dana Reyes\nwrote:\n> hello",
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

    func testChangingAccountNeverKeepsTheOtherSignature() {
        let signatures = [
            ComposerSignature(id: "1", accountId: "personal", name: "P", text: "Sammy"),
            ComposerSignature(id: "2", accountId: "work", name: "W", text: "Sam, Ops", isDefault: true),
        ]
        var draft = ComposeDraft(id: "d", accountId: "personal", body: "Hi\n\n-- \nSammy")
        XCTAssertTrue(draft.changeAccount(to: "work", signatures: signatures))
        XCTAssertEqual(draft.body, "Hi\n\n-- \nSam, Ops")

        draft.body = "Hi\n\n-- \nSam, edited"
        XCTAssertFalse(draft.changeAccount(to: "personal", signatures: signatures), "Edited text needs a look")
        XCTAssertEqual(draft.body, "Hi\n\n-- \nSam, edited")

        var reply = ComposeDraft(id: "r", accountId: "work", threadId: "t")
        _ = reply.changeAccount(to: "personal", signatures: signatures)
        XCTAssertEqual(reply.accountId, "work")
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
