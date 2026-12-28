import Foundation
import XCTest
@testable import Spoke

final class ReaderActionContextTests: XCTestCase {
    private let key = MailKey(accountId: "work", threadId: "quote")
    private let account = MailAccount(id: "work", provider: .gmail, email: "me@example.test", name: "Me",
                                      aliases: ["team@example.test"], signature: "", sample: false)

    private func message(_ id: String = "latest", from: String = "maya@example.test",
                         to: [String] = ["me@example.test"], cc: [String] = [], bcc: [String] = [],
                         folder: String = "inbox", account: String = "work", thread: String = "quote",
                         canReplyAll: Bool? = nil) -> MailMessage {
        MailMessage(id: id, accountId: account, threadId: thread, internetId: "", inReplyTo: "", references: [],
                    from: from, senderName: "Maya", subject: "Quote", body: "Text", revision: "1",
                    to: to, cc: cc, bcc: bcc, at: 1_764_770_400, attachments: [], labels: [],
                    unread: false, starred: false, canReplyAll: canReplyAll, folder: folder)
    }

    private func showsAll(_ message: MailMessage) throws -> Bool {
        try XCTUnwrap(ReaderActionContext(key: key, messages: [message], account: account)).showsReplyAll
    }

    @MainActor
    func testPaletteUsesTheLatestVisibleRecipientsAndBothReplyRoutes() {
        let mail = Workspace()
        mail.accounts = [account]
        mail.selection = key
        mail.messages = [message(cc: ["team@example.test"], bcc: ["hidden@example.test"])]
        let direct = MailCommand.palette(in: mail)
        XCTAssertTrue(direct.contains(.reply))
        XCTAssertTrue(direct.contains(.replyFrom))
        XCTAssertTrue(direct.contains(.forward))
        XCTAssertFalse(direct.contains(.replyAll))
        XCTAssertFalse(direct.contains(.replyAllFrom))
        XCTAssertFalse(direct.contains(.undo))

        mail.messages.append(message("group", cc: ["other@example.test"]))
        let group = MailCommand.palette(in: mail)
        XCTAssertTrue(group.contains(.replyAll))
        XCTAssertTrue(group.contains(.replyAllFrom))
        mail.messages.append(message("direct"))
        XCTAssertEqual(MailCommand.palette(in: mail), direct)
        mail.selection = MailKey(accountId: "personal", threadId: "quote")
        let other = MailCommand.palette(in: mail)
        XCTAssertFalse(other.contains(.reply))
        XCTAssertFalse(other.contains(.forwardFrom))
    }

    func testDirectReplyDoesNotOfferRedundantReplyAll() throws {
        XCTAssertFalse(try showsAll(message()))
        XCTAssertFalse(try showsAll(message(to: ["TEAM@example.test"], cc: ["ME@example.test"])))
        XCTAssertFalse(try showsAll(message(cc: ["MAYA@example.test", "me@example.test"])))
        XCTAssertFalse(try showsAll(message(bcc: ["hidden@example.test"])))
    }

    func testReplyAllAppearsForAdditionalVisibleRecipients() throws {
        XCTAssertTrue(try showsAll(message(to: ["me@example.test", "sam@example.test"])))
        XCTAssertTrue(try showsAll(message(cc: ["sam@example.test", "SAM@example.test"])))
        XCTAssertTrue(try showsAll(message(to: ["list@example.test"])))
    }

    func testSentReplyAlreadyIncludesItsToRecipients() throws {
        XCTAssertFalse(try showsAll(message(from: "me@example.test", to: ["maya@example.test", "sam@example.test"],
                                            folder: "sent")))
        XCTAssertFalse(try showsAll(message(from: "TEAM@example.test", to: ["maya@example.test"],
                                            cc: ["MAYA@example.test", "me@example.test"])))
        XCTAssertTrue(try showsAll(message(from: "me@example.test", to: ["maya@example.test"],
                                           cc: ["sam@example.test"], folder: "sent")))
    }

    func testCoreEligibilityOverridesEnvelopeFallbackInBothDirections() throws {
        XCTAssertFalse(try showsAll(message(cc: ["sam@example.test"], canReplyAll: false)))
        XCTAssertTrue(try showsAll(message(canReplyAll: true)))
    }

    func testLatestDeliveredMessageWinsOverEarlierMatchAndTrailingDraft() throws {
        let earlier = message("match", cc: ["sam@example.test"])
        let latest = message()
        let draft = message("draft", cc: ["sam@example.test"], folder: "drafts")
        let context = try XCTUnwrap(ReaderActionContext(key: key, messages: [earlier, latest, draft], account: account))
        XCTAssertEqual(context.latest.id, "latest")
        XCTAssertFalse(context.showsReplyAll)
    }

    func testContextRejectsOtherMailboxesThreadsAndDraftOnlyConversations() {
        XCTAssertNil(ReaderActionContext(key: key, messages: [message()], account: nil))
        XCTAssertNil(ReaderActionContext(key: .init(accountId: "personal", threadId: "quote"),
                                        messages: [message()], account: account))
        XCTAssertNil(ReaderActionContext(key: key, messages: [message(account: "personal")], account: account))
        XCTAssertNil(ReaderActionContext(key: key, messages: [message(thread: "other")], account: account))
        XCTAssertNil(ReaderActionContext(key: key, messages: [message(folder: "drafts")], account: account))
        XCTAssertNil(ReaderActionContext(key: key, messages: [message(), message(account: "personal")], account: account))
    }

    func testEligibilityDecodesFromNewAndOlderMessages() throws {
        let encoded = try JSONEncoder().encode(message())
        var fields = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        fields.removeValue(forKey: "canReplyAll")
        func decode() throws -> MailMessage {
            try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: fields))
        }
        XCTAssertNil(try decode().canReplyAll)
        fields["canReplyAll"] = false
        XCTAssertEqual(try decode().canReplyAll, false)
        fields["canReplyAll"] = true
        XCTAssertEqual(try decode().canReplyAll, true)
    }
}
