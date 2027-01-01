#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class PaletteDestinationTests: XCTestCase {
    private func matches(_ query: String, in mail: Workspace) -> [MailCommand] {
        let terms = query.split(whereSeparator: \.isWhitespace)
        return MailCommand.palette(in: mail).filter { $0.matches(terms, in: mail) }
    }

    func testDelayedActionsKeepTheirConversationAndFlagDirectionAcrossSync() {
        let mail = Workspace()
        let work = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                           preview: "", at: 2, unread: true, starred: false, count: 2,
                           hasAttachments: false, category: "", reason: "", folder: "inbox")
        var other = work
        other.accountId = "personal"
        mail.rows = [work, other]
        mail.selection = work.id
        let read = PaletteEntry(.read, in: mail)
        let star = PaletteEntry(.star, in: mail)
        let done = PaletteEntry(.archive, in: mail)
        let reply = PaletteEntry(.reply, in: mail)
        mail.rows[0].unread = false
        XCTAssertNil(read.resolve(in: mail))
        XCTAssertEqual(star.resolve(in: mail), .star)
        mail.rows[0].starred = true
        XCTAssertNil(star.resolve(in: mail))
        XCTAssertEqual(done.resolve(in: mail), .archive)
        mail.selection = other.id
        XCTAssertNil(reply.resolve(in: mail))
        mail.marked = [other.id, work.id]
        for action in [MailCommand.archive, .trash, .snooze, .move, .read, .star] {
            let entry = PaletteEntry(action, in: mail)
            mail.rows.reverse()
            XCTAssertEqual(entry.resolve(in: mail), action)
            mail.rows[0].count += 1
            XCTAssertNil(entry.resolve(in: mail))
            XCTAssertNil(PaletteSelection.selected(entry).active(in: [PaletteEntry(action, in: mail)]))
        }
    }

    func testDoneKeepsTheMailboxVisibleWhenNewMailBlocksFiling() throws {
        let mail = Workspace()
        let row = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                          preview: "", at: 2, unread: true, starred: false, count: 2,
                          hasAttachments: false, category: "", reason: "", folder: "inbox")
        mail.rows = [row]
        mail.selection = row.id
        mail.readerPresented = true
        let messages = [1, 2].map { index in
            MailMessage(id: "m\(index)", accountId: "work", threadId: "quote", internetId: "",
                        inReplyTo: "", references: [], from: "maya@example.test", senderName: "Maya",
                        subject: "Estimate", body: "", revision: "1", to: ["me@example.test"],
                        cc: [], at: Int64(index), attachments: [], labels: [], unread: index == 2,
                        starred: false, folder: "inbox")
        }
        mail.messages = [messages[0]]
        for query in ["Done", "Archive"] {
            XCTAssertEqual(matches(query, in: mail), [.archive, .done], query)
        }
        let filing = PaletteSelection.selected(PaletteEntry(.archive, in: mail))
        let generation = try XCTUnwrap(mail.beginThreadRead(row.id, showMobile: false))
        mail.finishThreadRead(.success(messages), for: row.id, generation: generation)
        XCTAssertTrue(mail.hasNewMessage)
        for query in [" Done ", "aRCHIVE"] {
            let commands = matches(query, in: mail)
            XCTAssertEqual(commands, [.done], query)
            XCTAssertNil(filing.active(in: commands.map { PaletteEntry($0, in: mail) }), query)
        }
        XCTAssertFalse(MailCommand.followUpDone.matches(["done"], in: mail))
        XCTAssertTrue(MailCommand.followUpDone.matches(["follow-up", "done"], in: mail))
        for query in ["Go to Done", "Go to Archive", "Archived"] {
            XCTAssertEqual(matches(query, in: mail), [.done], query)
        }
    }

    func testDoneSearchOffersOnlyTheMailboxForDraftsAndMissingTargets() {
        let mail = Workspace()
        let key = MailKey(accountId: "work", threadId: "quote")
        for query in ["Done", "Archive"] {
            mail.selection = key
            mail.sheet = .drafts
            XCTAssertEqual(matches(query, in: mail), [.done])
            mail.sheet = nil
            XCTAssertEqual(matches(query, in: mail), [.done])
            mail.selection = nil
            mail.marked = [key]
            XCTAssertEqual(matches(query, in: mail), [.done])
            mail.clearMarks()
            XCTAssertEqual(matches(query, in: mail), [.done])
        }
    }

    func testDoneSearchKeepsBothChoicesWithoutRetargetingFiling() {
        let mail = Workspace()
        let first = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                            preview: "", at: 2, unread: true, starred: false, count: 1,
                            hasAttachments: false, category: "", reason: "", folder: "inbox")
        var next = first
        next.accountId = "personal"
        mail.rows = [first, next]
        mail.selection = first.id
        let original = PaletteEntry(.archive, in: mail)
        XCTAssertEqual(original.resolve(in: mail), .archive)
        let filing = PaletteSelection.selected(original)
        let mailbox = PaletteEntry(.done, in: mail)

        // E advances the selection even though the next row can also be filed.
        mail.selection = next.id
        XCTAssertNil(original.resolve(in: mail))
        XCTAssertEqual(mailbox.resolve(in: mail), .done)
        for query in [" Done ", "aRCHIVE"] {
            let commands = matches(query, in: mail)
            XCTAssertEqual(commands, [.archive, .done], query)
            let entries = commands.map { PaletteEntry($0, in: mail) }
            XCTAssertNil(filing.active(in: entries))
            XCTAssertEqual(PaletteSelection.initial.active(in: entries)?.command, .archive)
            XCTAssertEqual(PaletteSelection.selected(mailbox).active(in: entries), mailbox)
        }
        for query in ["Go to Done", "Go to Archive", "Done folder", "Archive mailbox", "Open Done", "Show Archived"] {
            XCTAssertEqual(matches(query, in: mail), [.done], query)
        }

        mail.marked = [first.id, next.id]
        XCTAssertEqual(matches("Done", in: mail), [.archive, .done])
        let batch = PaletteSelection.selected(PaletteEntry(.archive, in: mail))
        mail.clearMarks()
        XCTAssertNil(batch.active(in: [PaletteEntry(.archive, in: mail), mailbox]))
        mail.selecting = true
        XCTAssertEqual(matches("Done", in: mail), [.done])
        mail.clearMarks()
        next.folder = "archive"
        mail.rows = [next]
        mail.folder = .archive
        XCTAssertEqual(matches("Done", in: mail), [.done])
        XCTAssertEqual(matches("Restore", in: mail), [.moveToInbox])
        let restore = PaletteEntry(.moveToInbox, in: mail)
        mail.selection = nil
        XCTAssertNil(restore.resolve(in: mail))
    }

    func testPaletteDraftUndoStaysWithTheVisibleNotice() {
        let mail = Workspace()
        mail.accounts = [MailAccount(id: "work", provider: .imap, email: "work@example.test",
                                     name: "Work", aliases: [], signature: "", sample: true)]
        mail.recordCleanup(.init(receipt: "one", changed: 1), account: "work")
        let inbox = PaletteEntry(.undo, in: mail)
        mail.sheet = .drafts
        mail.showingCommands = true
        let draft = PaletteEntry(.undo, in: mail)
        XCTAssertNil(inbox.resolve(in: mail))
        mail.showingCommands = false
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertEqual(draft.resolve(in: mail), .undo)

        mail.showingCommands = true
        mail.announce("Moved to Done", receipt: "one")
        XCTAssertNil(draft.resolve(in: mail))
        let current = PaletteEntry(.undo, in: mail)
        mail.recordCleanup(.init(receipt: "two", changed: 1), account: "work")
        XCTAssertEqual(matches("Undo", in: mail), [.undo])
        XCTAssertNil(PaletteSelection.selected(current).active(in: [PaletteEntry(.undo, in: mail)]))
        XCTAssertNil(current.resolve(in: mail))
        let replacement = PaletteEntry(.undo, in: mail)
        mail.notice = nil
        XCTAssertTrue(mail.canUndo)
        XCTAssertNil(replacement.resolve(in: mail))
        XCTAssertTrue(matches("Undo", in: mail).isEmpty)
    }

    func testPaletteRefreshCannotSubstituteAnotherReturnTarget() {
        let mail = Workspace()
        let filing = PaletteEntry(.archive, in: mail)
        let mailbox = PaletteEntry(.done, in: mail)
        let selection = PaletteSelection.selected(filing)
        XCTAssertEqual(selection.active(in: [PaletteEntry(.reply, in: mail), filing, mailbox]), filing)
        XCTAssertNil(selection.active(in: [PaletteEntry(.followUpDone, in: mail), mailbox]))
        XCTAssertNil(PaletteSelection.selected(nil).active(in: [mailbox]))
        XCTAssertEqual(PaletteSelection.initial.active(in: [mailbox]), mailbox)
    }

    func testInboxMembershipDecodesMissingNullAndExplicitValuesIndependentlyOfNewestFolder() throws {
        let base = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                           preview: "", at: 1, unread: true, starred: false, count: 2,
                           hasAttachments: false, category: "", reason: "", folder: "inbox")
        let encoded = try JSONEncoder().encode(base)
        let memberships: [Any?] = [nil, NSNull(), true, false]
        for folder in ["inbox", "sent", "archive", "snoozed", "trash"] {
            for membership in memberships {
                var fields = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
                fields["folder"] = folder
                fields["inInbox"] = membership
                let row = try JSONDecoder().decode(MailRow.self, from: JSONSerialization.data(withJSONObject: fields))
                let expected = membership as? Bool ?? (folder == "inbox")
                XCTAssertEqual(row.isInInbox, expected, "\(folder), \(String(describing: membership))")
                XCTAssertEqual(row.folder, folder)
            }
        }
    }

    func testDoneRequiresInboxMembershipAndDoneRowsOfferRestore() {
        let mail = Workspace()
        var row = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                          preview: "", at: 1, unread: true, starred: false, count: 2,
                          hasAttachments: false, category: "", reason: "", folder: "sent", inInbox: true)
        for view in [MailView.inbox, .sent, .all, .starred] {
            mail.folder = view
            mail.rows = [row]
            mail.selection = row.id
            XCTAssertTrue(MailCommand.archive.available(in: mail))
            XCTAssertTrue(SwipeCommand.archive.available(row, in: mail))
            XCTAssertEqual(SwipeCommand.filing(row, in: mail), .archive)
        }
        row.folder = "inbox"
        row.inInbox = false
        mail.rows = [row]
        XCTAssertFalse(MailCommand.archive.available(in: mail))
        XCTAssertFalse(SwipeCommand.archive.available(row, in: mail))
        XCTAssertNil(SwipeCommand.filing(row, in: mail))
        mail.query = "estimate"
        XCTAssertEqual(SwipeCommand.filing(row, in: mail), .moveToInbox)
        XCTAssertTrue(MailCommand.moveToInbox.available(in: mail))
        mail.query = ""
        for folder in ["archive", "sent"] {
            row.folder = folder
            mail.rows = [row]
            mail.folder = .archive
            XCTAssertEqual(SwipeCommand.filing(row, in: mail), .moveToInbox)
            XCTAssertTrue(SwipeCommand.moveToInbox.available(row, in: mail))
            XCTAssertTrue(MailCommand.moveToInbox.available(in: mail))
            XCTAssertEqual(SwipeCommand.moveToInbox.title, "Move to Inbox")
        }
        mail.selection = nil
        XCTAssertFalse(MailCommand.archive.available(in: mail))
    }

    func testUnreadInboxFiltersWithinTheCurrentAccountAndClearsBackToInbox() {
        for scope in ["personal", nil] {
            let mail = Workspace()
            mail.navigate(.sent, account: scope, search: "old search")
            mail.readerPresented = true
            XCTAssertTrue(MailCommand.unreadInbox.matches(["unread", "inbox"], in: mail))
            MailCommand.unreadInbox.run(in: mail)
            XCTAssertEqual(mail.folder, .unreadInbox)
            XCTAssertEqual(mail.query, "")
            XCTAssertEqual(mail.accountId, scope)
            XCTAssertFalse(mail.readerPresented)
            XCTAssertTrue(mail.escapeInbox())
            XCTAssertEqual(mail.query, "")
            XCTAssertEqual(mail.folder, .inbox)
            XCTAssertEqual(mail.accountId, scope)
        }
    }

    func testGoToCommandsLeaveSearchInTheSameMailboxWithoutActingOnTheSelection() throws {
        let destinations: [(String, MailCommand, MailView)] = [
            ("Go to Inbox", .inbox, .inbox),
            ("Go to Done", .done, .archive),
            ("Go to Archive", .done, .archive),
            ("Done mailbox", .done, .archive),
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

    func testDoneUsesTheExistingArchiveIdentityAndKeepsReminderCommandsDistinct() throws {
        let mail = Workspace()
        XCTAssertEqual(MailView.archive.title, "Done")
        XCTAssertEqual(MailView.archive.id, "archive")
        XCTAssertEqual(String(decoding: try JSONEncoder().encode(MailView.archive), as: UTF8.self), "\"archive\"")
        XCTAssertEqual(MailAction.archive.kind, "archive")
        XCTAssertEqual(MailCommand.archive.id, "archive")
        XCTAssertEqual(SwipeCommand.archive.id, "archive")
        XCTAssertEqual(SwipeCommand.swipeChoices, [.archive, .read, .star, .snooze, .trash])
        XCTAssertEqual(MailCommand.archive.label(in: mail), "Done")
        XCTAssertEqual(MailCommand.archive.spec.2, "E")
        XCTAssertEqual(MailCommand.undo.spec.2, "Z")
        for query in ["Archive", "Done"] {
            XCTAssertTrue(MailCommand.archive.matches(query.split(separator: " "), in: mail))
        }
        XCTAssertEqual(MailCommand.followUpDone.label(in: mail), "Stop reminder")
        XCTAssertTrue(MailCommand.followUpDone.matches(["stop", "reminder"], in: mail))
        XCTAssertTrue(MailCommand.followUpDone.matches(["follow", "up", "done"], in: mail))
        XCTAssertFalse(MailCommand.followUpDone.matches(["to", "done"], in: mail))
        XCTAssertFalse(MailCommand.followUpDone.matches(["go", "to", "done"], in: mail))
        XCTAssertFalse(MailCommand.archive.matches(["stop", "reminder"], in: mail))
        XCTAssertFalse(MailCommand.done.matches(["stop", "reminder"], in: mail))
        XCTAssertFalse(MailCommand.followUpDone.matches(["archive"], in: mail))
        XCTAssertFalse(MailCommand.archive.matches("follow-up done".split(separator: " "), in: mail))
        XCTAssertFalse(MailCommand.archive.matches("go to done".split(separator: " "), in: mail))
        XCTAssertFalse(MailCommand.done.matches("follow-up done".split(separator: " "), in: mail))
    }

    func testMoveToInboxIsOfferedForSelectedDoneConversations() {
        let mail = Workspace()
        mail.selection = MailKey(accountId: "work", threadId: "quote")
        XCTAssertFalse(MailCommand.moveToInbox.available(in: mail))
        mail.folder = .archive
        XCTAssertFalse(MailCommand.moveToInbox.available(in: mail), "A stale selection must not file a missing conversation")
        mail.rows = [MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                             preview: "", at: 1, unread: false, starred: false, count: 2,
                             hasAttachments: false, category: "", reason: "", folder: "archive")]
        XCTAssertTrue(MailCommand.moveToInbox.available(in: mail))
        XCTAssertEqual(MailCommand.moveToInbox.label(in: mail), "Move to Inbox")
        XCTAssertTrue(MailCommand.moveToInbox.matches(["restore"], in: mail))
        mail.selection = nil
        XCTAssertFalse(MailCommand.moveToInbox.available(in: mail))
    }

    func testClearConfirmationDoesNotRequireHistoryTrackingOrAnEarnedStreak() {
        func history(complete: Bool = true, count: Int = 0, enabled: Bool = false) -> InboxHistory {
            InboxHistory(enabled: enabled, complete: complete, today: false, inboxCount: count,
                         days: 0, streak: 0, best: 0, milestones: [])
        }
        XCTAssertTrue(history().confirmsClear)
        XCTAssertTrue(history(enabled: true).confirmsClear)
        XCTAssertFalse(history(complete: false).confirmsClear)
        XCTAssertFalse(history(count: 1).confirmsClear)
    }

    func testClearConfirmationWaitsForSyncAndCompleteAccessibleInboxCoverage() {
        let mail = Workspace()
        mail.connected = true
        mail.loading = false
        XCTAssertTrue(mail.canVerifyInboxClear)
        mail.syncing = true
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.syncing = false
        mail.incomplete = true
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.incomplete = false
        mail.offline = true
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.offline = false
        mail.fetching = true
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.fetching = false
        mail.more = true
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.more = false
        mail.failure = "Couldn’t open Inbox."
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.failure = nil
        mail.accounts = [MailAccount(id: "work", provider: .imap, email: "work@example.test",
                                    name: "Work", aliases: [], signature: "", sample: true)]
        mail.syncIssues["work"] = "Sign in again."
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.syncIssues = [:]
        XCTAssertTrue(mail.canVerifyInboxClear)
        mail.rows = [MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                            preview: "", at: 1, unread: false, starred: false, count: 1,
                            hasAttachments: false, category: "", reason: "", folder: "inbox")]
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.rows = []
        mail.query = "estimate"
        XCTAssertFalse(mail.canVerifyInboxClear)
        mail.query = ""
        mail.folder = .archive
        XCTAssertFalse(mail.canVerifyInboxClear)
    }
}
#endif
