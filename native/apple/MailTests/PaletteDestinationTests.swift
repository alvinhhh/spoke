#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class PaletteDestinationTests: XCTestCase {
    func testGoToCommandsLeaveSearchInTheSameMailboxWithoutActingOnTheSelection() throws {
        let destinations: [(String, MailCommand, MailView)] = [
            ("Go to Inbox", .inbox, .inbox),
            ("Go to Sent", .sent, .sent),
            ("Go to Starred", .starred, .starred),
            ("Go to Snoozed", .snoozed, .snoozed),
            ("Go to Follow-ups", .reminders, .reminders)
        ]
        for scope in ["personal", nil] {
            for (query, command, destination) in destinations {
                let mail = Workspace()
                mail.accounts = ["work", "personal"].map {
                    MailAccount(id: $0, provider: .imap, email: "\($0)@example.test",
                                name: $0, aliases: [], signature: "", sample: true)
                }
                mail.accountId = scope
                mail.folder = .all
                mail.query = "estimate"
                let row = MailRow(accountId: "personal", threadId: "quote", sender: "Maya", subject: "Estimate",
                                  preview: "", at: 1, unread: true, starred: false, count: 1,
                                  hasAttachments: false, category: "", reason: "", folder: "inbox")
                mail.rows = [row]
                mail.selection = row.id
                mail.readerPresented = true
                XCTAssertTrue(MailCommand.star.available(in: mail))
                XCTAssertTrue(MailCommand.snooze.available(in: mail))

                let terms = query.split(separator: " ")
                let matches = MailCommand.allCases.filter { $0.matches(terms, in: mail) && $0.available(in: mail) }
                XCTAssertEqual(matches, [command], query)
                try XCTUnwrap(matches.first).run(in: mail)

                XCTAssertEqual(mail.folder, destination, query)
                XCTAssertEqual(mail.accountId, scope, query)
                XCTAssertTrue(mail.query.isEmpty, query)
                XCTAssertTrue(mail.activeKeys.isEmpty, query)
                XCTAssertFalse(mail.readerPresented, query)
                XCTAssertNil(mail.sheet, query)
                XCTAssertTrue(mail.snoozeKeys.isEmpty, query)
                XCTAssertFalse(mail.hasPendingEdits, query)
            }
        }
    }
}
#endif
