import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class TabletShortcutTests: XCTestCase {
    private func inbox(split: Bool = true) -> Workspace {
        let mail = Workspace()
        mail.connected = true
        mail.accounts = [MailAccount(id: "work", provider: .imap, email: "me@example.test",
                                     name: "Me", aliases: [], signature: "", sample: true)]
        mail.accountId = "work"
        mail.rows = [MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                             preview: "", at: 1, unread: true, starred: false, count: 1,
                             hasAttachments: false, category: "", reason: "", folder: "inbox")]
        mail.selection = mail.rows[0].id
        mail.messages = [MailMessage(id: "m", accountId: "work", threadId: "quote", internetId: "",
                                     inReplyTo: "", references: [], from: "maya@example.test", senderName: "Maya",
                                     subject: "Estimate", body: "", revision: "1", to: ["me@example.test"],
                                     cc: [], at: 1, attachments: [], labels: [], unread: true, starred: false,
                                     folder: "inbox")]
        mail.showsSplitReader = split
        return mail
    }

    func testReturnOpensThenRepliesInTheReader() {
        let mail = inbox(split: false)
        XCTAssertEqual(TabletShortcut.resolve("\r", in: mail), .open)
        TabletShortcut.open.run(in: mail)
        XCTAssertTrue(mail.readerVisible)
        XCTAssertEqual(TabletShortcut.resolve("\r", in: mail), .command(.reply))
        XCTAssertEqual(TabletShortcut.resolve("\r", in: inbox()), .command(.reply))
        mail.messages = []
        XCTAssertNil(TabletShortcut.resolve("\r", in: mail))
        let empty = inbox(split: false)
        empty.selection = nil
        XCTAssertNil(TabletShortcut.resolve("\r", in: empty))
    }

    func testLettersUseAvailableCommands() {
        let mail = inbox()
        let keys: [(String, MailCommand)] = [("r", .reply), ("f", .forward), ("e", .archive), ("j", .next), ("k", .previous)]
        for (key, command) in keys {
            XCTAssertEqual(TabletShortcut.resolve(key, in: mail), .command(command))
            XCTAssertEqual(TabletShortcut.resolve(key.uppercased(), in: mail), .command(command))
        }
        XCTAssertNil(TabletShortcut.resolve("a", in: mail))
        mail.messages[0].canReplyAll = true
        XCTAssertEqual(TabletShortcut.resolve("a", in: mail), .command(.replyAll))
        XCTAssertFalse(mail.canUndo)
        XCTAssertNil(TabletShortcut.resolve("z", in: mail))
        for key in ["", "x", "g", " ", "\t", "\u{1b}"] { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
    }

    func testModifiersAndKeyboardFocusKeepTheirKeys() {
        let mail = inbox()
        for modifiers in [.command, .shift, .option, .control, [.command, .shift]] as [EventModifiers] {
            for key in ["\r", "r", "a", "f", "e", "z", "j"] {
                XCTAssertNil(TabletShortcut.resolve(key, modifiers: modifiers, in: mail))
            }
        }
        XCTAssertEqual(TabletShortcut.resolve("k", modifiers: .command, in: mail), .command(.help))
        XCTAssertNil(TabletShortcut.resolve("k", modifiers: [.command, .shift], in: mail))
        XCTAssertEqual(TabletShortcut.resolve("e", modifiers: .capsLock, in: mail), .command(.archive))
        XCTAssertNil(TabletShortcut.resolve("\r", focused: true, in: mail))
        XCTAssertEqual(TabletShortcut.resolve("j", focused: true, in: mail), .command(.next))
        TabletShortcut.command(.help).run(in: mail)
        XCTAssertEqual(mail.sheet, .commands)
        XCTAssertNil(TabletShortcut.resolve("k", modifiers: .command, in: mail))
    }

    func testSearchSheetsAndAlertsSuspendKeys() {
        let changes: [(Workspace) -> Void] = [
            { $0.connected = false }, { $0.searchFocus = true }, { $0.editingSearch = true },
            { $0.sheet = .options }, { $0.afterSheet = .compose }, { $0.failure = "Offline" }
        ]
        for change in changes {
            let mail = inbox()
            XCTAssertTrue(TabletShortcut.ready(mail))
            change(mail)
            XCTAssertFalse(TabletShortcut.ready(mail))
            for key in ["\r", "e", "j"] { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
        }
    }

    func testMarksNeverFileFromTheFullWidthReader() {
        let mail = inbox(split: false)
        mail.marked = [mail.rows[0].id]
        XCTAssertEqual(TabletShortcut.resolve("e", in: mail), .command(.archive))
        for key in ["\r", "j", "k"] { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
        mail.mobileThread = true
        XCTAssertNil(TabletShortcut.resolve("e", in: mail))
        mail.marked = []
        XCTAssertEqual(TabletShortcut.resolve("e", in: mail), .command(.archive))
    }
}
