import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class TabletShortcutTests: XCTestCase {
    private func inbox(split: Bool = true, folder: String = "inbox", messageFolder: String = "inbox") -> Workspace {
        let mail = Workspace()
        mail.connected = true
        mail.accounts = [MailAccount(id: "work", provider: .imap, email: "me@example.test",
                                     name: "Me", aliases: [], signature: "", sample: true)]
        mail.accountId = "work"
        mail.rows = [MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                             preview: "", at: 1, unread: true, starred: false, count: 1,
                             hasAttachments: false, category: "", reason: "", folder: folder)]
        mail.selection = mail.rows[0].id
        mail.messages = [MailMessage(id: "m", accountId: "work", threadId: "quote", internetId: "",
                                     inReplyTo: "", references: [], from: "maya@example.test", senderName: "Maya",
                                     subject: "Estimate", body: "", revision: "1", to: ["me@example.test"],
                                     cc: [], at: 1, attachments: [], labels: [], unread: true, starred: false,
                                     folder: messageFolder)]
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
        for key in ["", "g", "\t", "\u{1b}"] { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
    }

    private let mailKeys: [(String, MailCommand)] = [
        ("e", .archive), ("s", .star), ("u", .read), ("h", .snooze), ("v", .move), ("l", .move)
    ]

    func testSplitSelectionFollowsTheVisibleListAndEscapePreservesTheReader() throws {
        let mail = inbox()
        let selected = try XCTUnwrap(mail.selection)
        mail.rows.append(MailRow(accountId: "work", threadId: "later", sender: "Lee", subject: "Plans",
                                 preview: "", at: 2, unread: true, starred: false, count: 1,
                                 hasAttachments: false, category: "", reason: "", folder: "inbox"))
        for key in ["x", " "] {
            XCTAssertEqual(TabletShortcut.resolve(key, in: mail), .command(.mark))
            TabletShortcut.resolve(key, in: mail)?.run(in: mail)
            XCTAssertEqual(mail.marked, [selected])
            TabletShortcut.resolve(key, in: mail)?.run(in: mail)
            XCTAssertTrue(mail.marked.isEmpty)
        }
        var keys = TabletShortcutSequence()
        XCTAssertEqual(keys.resolve("a", modifiers: .command, at: 1, in: mail), .run(.command(.selectLoaded)))
        TabletShortcut.resolve("a", modifiers: .command, in: mail)?.run(in: mail)
        XCTAssertEqual(mail.marked, Set(mail.rows.map(\.id)))
        XCTAssertTrue(mail.selecting)
        XCTAssertEqual(keys.resolve("g", at: 2, in: mail), .consume)
        XCTAssertEqual(keys.resolve("\u{1b}", at: 2.1, in: mail), .consume)
        XCTAssertEqual(keys.resolve("\u{1b}", at: 2.2, in: mail), .run(.command(.clearSelection)))
        TabletShortcut.resolve("\u{1b}", in: mail)?.run(in: mail)
        XCTAssertFalse(mail.selecting)
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertEqual(mail.selection, selected)
        XCTAssertEqual(TabletShortcut.resolve("\r", in: mail), .command(.reply))
    }

    func testCompactReaderOwnsEscapeAndCannotSelectRowsBehindIt() {
        let mail = inbox(split: false)
        XCTAssertNil(TabletShortcut.resolve("x", in: mail))
        XCTAssertNil(TabletShortcut.resolve(" ", in: mail))
        XCTAssertEqual(TabletShortcut.resolve("a", modifiers: .command, in: mail), .command(.selectLoaded))
        mail.mobileThread = true
        XCTAssertNil(TabletShortcut.resolve("a", modifiers: .command, in: mail))
        XCTAssertNil(TabletShortcut.resolve("x", in: mail))
        XCTAssertNil(TabletShortcut.resolve("\u{1b}", focused: true, in: mail))
        XCTAssertEqual(TabletShortcut.resolve("\u{1b}", in: mail), .back)
        TabletShortcut.resolve("\u{1b}", in: mail)?.run(in: mail)
        XCTAssertFalse(mail.mobileThread)
        XCTAssertNil(mail.selection)
        XCTAssertTrue(mail.messages.isEmpty)
        XCTAssertNil(TabletShortcut.resolve("e", in: mail))
    }

    func testSelectionKeysLeaveFocusedControlsAndAccountChangesAlone() {
        let mail = inbox()
        for key in ["x", " ", "\u{1b}"] {
            XCTAssertNil(TabletShortcut.resolve(key, focused: true, in: mail))
        }
        XCTAssertNil(TabletShortcut.resolve("a", modifiers: .command, focused: true, in: mail))
        mail.accountId = "personal"
        XCTAssertNil(TabletShortcut.resolve("e", in: mail))
    }

    func testListSplitAndFullWidthReaderCommands() {
        for (split, reading) in [(false, false), (true, false), (false, true)] {
            let mail = inbox(split: split)
            mail.mobileThread = reading
            var keys = TabletShortcutSequence()
            for (key, command) in mailKeys + [("c", .compose), ("/", .search)] {
                XCTAssertEqual(keys.resolve(key.uppercased(), at: 1, in: mail), .run(.command(command)), key)
            }
            XCTAssertEqual(keys.resolve("f", modifiers: .command, at: 2, in: mail), .run(.command(.search)))
            XCTAssertEqual(keys.resolve("f", at: 3, in: mail), .run(.command(.forward)))
        }
    }

    func testSearchRequestsFocusAndSuspendsShortcuts() {
        for split in [false, true] {
            let mail = inbox(split: split)
            mail.mobileThread = !split
            #if os(iOS)
            let selection = mail.selection
            #endif
            var keys = TabletShortcutSequence()
            XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
            let action = keys.resolve("F", modifiers: .command, at: 1.1, in: mail)
            XCTAssertEqual(action, .run(.command(.search)))
            guard case .run(let shortcut) = action else { continue }
            shortcut.run(in: mail)
            XCTAssertTrue(mail.searchFocus)
            #if os(iOS)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertEqual(mail.selection, split ? selection : nil)
            #endif
            XCTAssertEqual(keys.resolve("s", at: 1.2, in: mail), .pass)
        }
    }

    func testOnlyVisibleMailTargetsCanBeChanged() {
        let mail = inbox()
        let selected = mail.rows[0].id
        let other = MailRow(accountId: "work", threadId: "other", sender: "Lee", subject: "Plans",
                            preview: "", at: 2, unread: false, starred: true, count: 1,
                            hasAttachments: false, category: "", reason: "", folder: "inbox")
        mail.rows.append(other)
        mail.selecting = true
        for (key, _) in mailKeys { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
        mail.marked = [selected, other.id]
        for (key, command) in mailKeys {
            XCTAssertEqual(TabletShortcut.resolve(key, in: mail), .command(command))
        }
        XCTAssertNil(TabletShortcut.resolve("c", in: mail))
        XCTAssertNil(TabletShortcut.resolve("/", in: mail))
        XCTAssertNil(TabletShortcut.resolve("f", modifiers: .command, in: mail))
        TabletShortcut.resolve("h", in: mail)?.run(in: mail)
        XCTAssertEqual(mail.sheet, .snooze)
        XCTAssertEqual(Set(mail.snoozeKeys), mail.marked)
        mail.sheet = nil
        TabletShortcut.resolve("l", in: mail)?.run(in: mail)
        XCTAssertEqual(mail.sheet, .label)
        XCTAssertEqual(Set(mail.filingKeys), mail.marked)
        mail.sheet = nil
        mail.showsSplitReader = false
        mail.mobileThread = true
        for (key, _) in mailKeys { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
        mail.mobileThread = false
        mail.rows.removeLast()
        for (key, _) in mailKeys { XCTAssertNil(TabletShortcut.resolve(key, in: mail)) }
    }

    func testReaderFilingStaysBoundToTheConversation() {
        let mail = inbox(split: false)
        mail.mobileThread = true
        let selected = mail.rows[0].id
        TabletShortcut.resolve("v", in: mail)?.run(in: mail)
        XCTAssertEqual(mail.sheet, .label)
        XCTAssertEqual(mail.filingKeys, [selected])
        mail.selection = nil
        XCTAssertTrue(mail.filingKeys.isEmpty)
    }

    func testDraftOnlyMissingAndBusyTargetsHaveNoMailActions() {
        let stale = inbox(), empty = inbox(), loading = inbox(split: false), busy = inbox(), removed = inbox()
        stale.rows = []
        empty.selection = nil
        loading.mobileThread = true
        loading.messages = []
        busy.working = true
        removed.accounts = []
        for mail in [inbox(split: false, folder: "drafts"), inbox(messageFolder: "drafts"),
                     inbox(split: false, messageFolder: "drafts"),
                     stale, empty, loading, busy, removed] {
            for (key, _) in mailKeys { XCTAssertNil(TabletShortcut.resolve(key, in: mail), key) }
        }
        XCTAssertNil(TabletShortcut.resolve("c", in: busy))
        XCTAssertNil(TabletShortcut.resolve("c", in: removed))
        XCTAssertEqual(TabletShortcut.resolve("c", in: empty), .command(.compose))
        XCTAssertEqual(TabletShortcut.resolve("/", in: empty), .command(.search))
    }

    func testModifiersAndKeyboardFocusKeepTheirKeys() {
        let mail = inbox()
        for modifiers in [.command, .shift, .option, .control, [.command, .shift]] as [EventModifiers] {
            for key in ["\r", "r", "a", "e", "z", "j", "s", "u", "h", "v", "l", "c", "/"] {
                if key == "a" && modifiers == .command { continue }
                XCTAssertNil(TabletShortcut.resolve(key, modifiers: modifiers, in: mail))
            }
            if modifiers != .command { XCTAssertNil(TabletShortcut.resolve("f", modifiers: modifiers, in: mail)) }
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
            for key in ["\r", "e", "j", "s", "u", "h", "v", "l", "c", "/"] {
                XCTAssertNil(TabletShortcut.resolve(key, in: mail))
            }
            XCTAssertNil(TabletShortcut.resolve("f", modifiers: .command, in: mail))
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

    func testSimultaneousGoToDoneKeysNeverFileTheSelection() {
        let mail = inbox()
        for pair in [["e", "G"], ["g", "E"]] {
            var keys = TabletShortcutSequence()
            let ordered = pair.map { (1.0, $0) }.sorted { TabletShortcutSequence.precedes($0, $1) }
            let actions = ordered.map { keys.resolve($0.1, at: $0.0, in: mail) }
            XCTAssertEqual(actions, [.consume, .run(.command(.done))])
        }
        XCTAssertTrue(TabletShortcutSequence.precedes((1, "e"), (1.1, "g")))
    }

    func testGoToVisitsFoldersInTheCurrentAccountAndNeverFiles() {
        let destinations: [(String, MailCommand, MailView?, Workspace.Screen?)] = [
            ("e", .done, .archive, nil), ("i", .inbox, .inbox, nil), ("t", .sent, .sent, nil),
            ("s", .starred, .starred, nil), ("h", .reminders, .reminders, nil), ("a", .all, .all, nil),
            ("d", .drafts, nil, .drafts), ("l", .outbox, nil, .outbox)
        ]
        for split in [true, false] {
            for (key, command, folder, sheet) in destinations {
                let mail = inbox(split: split)
                mail.mobileThread = !split
                mail.query = "estimate"
                let selection = mail.selection
                var keys = TabletShortcutSequence()
                XCTAssertEqual(keys.resolve("G", at: 1, in: mail), .consume)
                let action = keys.resolve(key.uppercased(), at: 2.2, in: mail)
                XCTAssertEqual(action, .run(.command(command)))
                guard case .run(let shortcut) = action else { continue }
                shortcut.run(in: mail)
                XCTAssertEqual(mail.accountId, "work")
                XCTAssertEqual(mail.sheet, sheet)
                if let folder {
                    XCTAssertEqual(mail.folder, folder)
                    XCTAssertTrue(mail.query.isEmpty)
                    XCTAssertNil(mail.selection)
                } else {
                    XCTAssertEqual(mail.selection, selection)
                    // The sheet now has the keys.
                    XCTAssertEqual(keys.resolve("e", at: 2.3, in: mail), .pass)
                }
                XCTAssertNil(mail.editor)
                XCTAssertNil(mail.failure)
            }
        }
    }

    func testSingleKeysAreUnchangedOutsideAGoToSequence() {
        let mail = inbox()
        var keys = TabletShortcutSequence()
        XCTAssertEqual(keys.resolve("e", at: 1, in: mail), .run(.command(.archive)))
        XCTAssertEqual(keys.resolve("\r", at: 1.1, in: mail), .run(.command(.reply)))
        XCTAssertEqual(keys.resolve("k", modifiers: .command, at: 1.2, in: mail), .run(.command(.help)))
        for key in ["i", "d", "t"] { XCTAssertEqual(keys.resolve(key, at: 1.3, in: mail), .pass) }
        for (key, command) in mailKeys {
            XCTAssertEqual(keys.resolve(key, at: 1.3, in: mail), .run(.command(command)))
        }
        let list = inbox(split: false)
        XCTAssertEqual(keys.resolve("\r", at: 1.4, in: list), .run(.open))
    }

    func testUnknownSecondKeyIsSwallowedOnce() {
        let mail = inbox()
        var keys = TabletShortcutSequence()
        for key in ["r", "f", "j", "z", "x", "c", "v", "u", "/", "\r", "\u{1b}", "1"] {
            XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
            XCTAssertEqual(keys.resolve(key, at: 1.1, in: mail), .consume, key)
            XCTAssertEqual(keys.resolve("e", at: 1.2, in: mail), .run(.command(.archive)))
        }
    }

    func testGoToExpiresAndASecondGStartsAgain() {
        let mail = inbox()
        var keys = TabletShortcutSequence()
        XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
        XCTAssertEqual(keys.resolve("e", at: 2.25, in: mail), .run(.command(.archive)))
        XCTAssertEqual(keys.resolve("g", at: 3, in: mail), .consume)
        XCTAssertEqual(keys.resolve("g", at: 4, in: mail), .consume)
        XCTAssertEqual(keys.resolve("e", at: 5, in: mail), .run(.command(.done)))
        XCTAssertEqual(keys.resolve("e", at: 5.1, in: mail), .run(.command(.archive)))
    }

    func testModifiersEndGoToButPressingShiftAloneDoesNot() {
        let mail = inbox()
        var keys = TabletShortcutSequence()
        for modifiers in [.command, .shift, .option, .control] as [EventModifiers] {
            XCTAssertEqual(keys.resolve("g", modifiers: modifiers, at: 1, in: mail), .pass)
            XCTAssertEqual(keys.resolve("i", at: 1.1, in: mail), .pass)
            XCTAssertEqual(keys.resolve("g", at: 2, in: mail), .consume)
            XCTAssertEqual(keys.resolve("e", modifiers: modifiers, at: 2.1, in: mail), .pass)
            XCTAssertEqual(keys.resolve("i", at: 2.2, in: mail), .pass)
        }
        XCTAssertEqual(keys.resolve("g", at: 3, in: mail), .consume)
        XCTAssertEqual(keys.resolve("k", modifiers: .command, at: 3.1, in: mail), .run(.command(.help)))
        XCTAssertEqual(keys.resolve("g", modifiers: .capsLock, at: 4, in: mail), .consume)
        XCTAssertEqual(keys.resolve("", modifiers: .shift, at: 4.1, in: mail), .pass)
        XCTAssertEqual(keys.resolve("e", modifiers: .capsLock, at: 4.2, in: mail), .run(.command(.done)))
    }

    func testChangingTheVisitCancelsGoToWithoutFilingTheNewConversation() {
        let changes: [(Workspace) -> Void] = [
            { $0.accountId = nil }, { $0.folder = .sent }, { $0.query = "invoice" },
            { $0.selection = nil; $0.selection = $0.rows[0].id },
            { $0.marked = [$0.rows[0].id] }, { $0.selecting = true },
            { $0.showsSplitReader = false }, { $0.mobileThread = true }
        ]
        for (index, change) in changes.enumerated() {
            let mail = inbox()
            var keys = TabletShortcutSequence()
            XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
            change(mail)
            XCTAssertEqual(keys.resolve("e", at: 1.1, in: mail), .consume, "Change \(index)")
        }
    }

    func testSearchSheetsAndAlertsCancelGoToEvenAfterTheyClose() {
        let changes: [((Workspace) -> Void, (Workspace) -> Void)] = [
            ({ $0.connected = false }, { $0.connected = true }),
            ({ $0.searchFocus = true }, { $0.searchFocus = false }),
            ({ $0.editingSearch = true }, { $0.editingSearch = false }),
            ({ $0.sheet = .options }, { $0.sheet = nil }),
            ({ $0.afterSheet = .compose }, { $0.afterSheet = nil }),
            ({ $0.failure = "Offline" }, { $0.failure = nil })
        ]
        for (index, (begin, end)) in changes.enumerated() {
            // The view can report the change, or a key can arrive during it.
            for observed in [true, false] {
                let mail = inbox()
                var keys = TabletShortcutSequence()
                XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
                begin(mail)
                XCTAssertNil(TabletShortcutSequence.visit(mail))
                if observed {
                    keys.invalidate(unless: TabletShortcutSequence.visit(mail))
                } else {
                    XCTAssertEqual(keys.resolve("e", at: 1.1, in: mail), .pass)
                }
                end(mail)
                keys.invalidate(unless: TabletShortcutSequence.visit(mail))
                XCTAssertEqual(keys.resolve("e", at: 1.2, in: mail), .consume, "Change \(index)")
                XCTAssertEqual(keys.resolve("e", at: 1.3, in: mail), .run(.command(.archive)))
            }
        }
    }

    func testUnchangedUpdateKeepsGoToAndLosingTheKeyboardCancelsIt() {
        let mail = inbox()
        var keys = TabletShortcutSequence()
        XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
        keys.invalidate(unless: TabletShortcutSequence.visit(mail))
        XCTAssertEqual(keys.resolve("e", at: 1.1, in: mail), .run(.command(.done)))
        XCTAssertEqual(keys.resolve("g", at: 2, in: mail), .consume)
        keys.cancel()
        XCTAssertEqual(keys.resolve("e", at: 2.1, in: mail), .consume)
        XCTAssertEqual(keys.resolve("g", at: 3, in: mail), .consume)
        keys.cancel()
        XCTAssertEqual(keys.resolve("e", at: 4.25, in: mail), .run(.command(.archive)))
    }

    func testFocusedControlsKeepTheirKeysAndMovingFocusCancelsGoTo() {
        let mail = inbox(), first = NSObject(), second = NSObject()
        let one = ObjectIdentifier(first), two = ObjectIdentifier(second)
        var keys = TabletShortcutSequence()
        for key in ["\r", " ", "\t", "/", "UIKeyInputDownArrow"] {
            XCTAssertEqual(keys.resolve("g", focus: one, at: 1, in: mail), .consume)
            XCTAssertEqual(keys.resolve(key, focus: one, at: 1.1, in: mail), .pass)
        }
        XCTAssertEqual(keys.resolve("g", focus: one, at: 2, in: mail), .consume)
        XCTAssertEqual(keys.resolve("e", focus: one, at: 2.1, in: mail), .run(.command(.done)))
        for (before, after) in [(nil, one), (one, two), (one, nil)] as [(ObjectIdentifier?, ObjectIdentifier?)] {
            XCTAssertEqual(keys.resolve("g", focus: before, at: 3, in: mail), .consume)
            XCTAssertEqual(keys.resolve("e", focus: after, at: 3.1, in: mail), .consume)
        }
        withExtendedLifetime((first, second)) {}
    }

    func testGoToWithMarksNavigatesInsteadOfFilingThem() {
        for reading in [false, true] {
            let mail = inbox(split: false)
            mail.marked = [mail.rows[0].id]
            mail.selecting = true
            mail.mobileThread = reading
            var keys = TabletShortcutSequence()
            XCTAssertEqual(keys.resolve("g", at: 1, in: mail), .consume)
            XCTAssertEqual(keys.resolve("e", at: 1.1, in: mail), .run(.command(.done)))
            TabletShortcut.command(.done).run(in: mail)
            XCTAssertEqual(mail.folder, .archive)
            XCTAssertTrue(mail.marked.isEmpty)
            XCTAssertFalse(mail.selecting)
        }
    }
}
