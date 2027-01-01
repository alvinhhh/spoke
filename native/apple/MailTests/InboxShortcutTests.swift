#if os(macOS)
import AppKit
import XCTest
@testable import Spoke

@MainActor
final class InboxShortcutTests: XCTestCase {
    private func inbox() -> Workspace {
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
        return mail
    }

    private func key(_ text: String, code: UInt16 = 0, flags: NSEvent.ModifierFlags = [],
                     at time: TimeInterval = 1, repeating: Bool = false) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: time, windowNumber: 0, context: nil, characters: text,
            charactersIgnoringModifiers: text, isARepeat: repeating, keyCode: code))
    }

    func testReturnAndKeypadEnterOpenThenUseTheSameReplyAsR() throws {
        for (code, text) in [(UInt16(36), "\r"), (UInt16(76), "\u{3}")] {
            let mail = inbox()
            let monitor = KeyMonitor.Events()
            monitor.model = mail
            var keys = InboxShortcuts()
            let enter = try key(text, code: code)
            XCTAssertEqual(keys.resolve(enter, in: mail, firstResponder: nil), .command(.open))
            XCTAssertEqual(MailCommand.reply.shortcut(in: mail), "R")
            XCTAssertNil(monitor.handle(enter, firstResponder: nil))
            XCTAssertTrue(mail.readerPresented)
            for split in [false, true] {
                mail.showsSplitReader = split
                mail.readerPresented = !split
                XCTAssertEqual(MailCommand.reply.shortcut(in: mail), "↩ / R")
                XCTAssertFalse(MailCommand.open.available(in: mail))
                let reply = keys.resolve(try key("r"), in: mail, firstResponder: nil)
                XCTAssertEqual(reply, .command(.reply))
                XCTAssertEqual(keys.resolve(enter, in: mail, firstResponder: nil), reply)
                XCTAssertEqual(keys.resolve(try key(text, code: code, repeating: true), in: mail, firstResponder: nil), .consume)
            }
            XCTAssertTrue(MailCommand.reply.available(in: mail))
            mail.messages = []
            XCTAssertFalse(MailCommand.reply.available(in: mail))
            XCTAssertNil(monitor.handle(enter, firstResponder: nil))
            XCTAssertFalse(mail.readerPresented)
            XCTAssertNil(mail.editor)
        }
    }

    func testDraftMailboxOwnsNavigationAndNeverActsOnTheConversationBehindIt() throws {
        let mail = inbox()
        let original = mail.selection
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        mail.readerPresented = true
        XCTAssertNil(monitor.handle(try key("g"), firstResponder: nil))
        XCTAssertNil(monitor.handle(try key("d"), firstResponder: nil))
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertNil(mail.presentedSheet)
        for (text, code) in [("\r", UInt16(36)), ("j", 0), ("k", 0), ("\u{7f}", 51), ("e", 0), ("r", 0)] {
            let event = try key(text, code: code)
            XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
        }
        XCTAssertTrue(mail.readerPresented)
        XCTAssertEqual(mail.selection, original)
        XCTAssertNil(mail.editor)
        XCTAssertNil(monitor.handle(try key("k", flags: .command), firstResponder: nil))
        XCTAssertTrue(mail.showingCommands)
        XCTAssertNil(InboxShortcuts.context(mail))
        let choices = MailCommand.palette(in: mail)
        XCTAssertTrue(choices.contains(.compose))
        XCTAssertTrue(choices.contains(.sent))
        XCTAssertFalse(choices.contains(.reply))
        XCTAssertFalse(choices.contains(.archive))
        XCTAssertFalse(choices.contains(.trash))
        mail.showingCommands = false
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertNil(monitor.handle(try key("\u{1b}", code: 53), firstResponder: nil))
        XCTAssertNil(mail.sheet)
        XCTAssertTrue(mail.readerPresented)
        XCTAssertEqual(mail.selection, original)
        XCTAssertTrue(MailCommand.palette(in: mail).contains(.reply))
    }

    func testDraftMailboxLetsGoToAndSearchLeaveTheList() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        mail.sheet = .drafts
        XCTAssertNil(monitor.handle(try key("g"), firstResponder: nil))
        XCTAssertNil(monitor.handle(try key("t"), firstResponder: nil))
        XCTAssertNil(mail.sheet)
        XCTAssertEqual(mail.folder, .sent)
        mail.sheet = .drafts
        XCTAssertNil(monitor.handle(try key("/"), firstResponder: nil))
        XCTAssertNil(mail.sheet)
        XCTAssertTrue(mail.searchFocus)
    }

    func testBindingsAliasesAndReplyAllEligibility() throws {
        let mail = inbox()
        var keys = InboxShortcuts()
        let commands: [(String, MailCommand)] = [
            ("c", .compose), ("j", .next), ("k", .previous), ("x", .mark), ("e", .archive),
            ("z", .undo), ("r", .reply), ("a", .replyAll), ("f", .forward), ("s", .star),
            ("h", .snooze), ("v", .move), ("l", .move), ("u", .read), ("/", .search),
            ("?", .help), ("d", .followUpDone), ("t", .followUpLater)
        ]
        for (text, command) in commands {
            XCTAssertEqual(keys.resolve(try key(text), in: mail, firstResponder: nil), .command(command))
            let repeated = try key(text, repeating: true)
            XCTAssertEqual(keys.resolve(repeated, in: mail, firstResponder: nil),
                           [.next, .previous].contains(command) ? .command(command) : .consume)
        }
        XCTAssertEqual(keys.resolve(try key("R", flags: .shift), in: mail, firstResponder: nil), .command(.replyAll))
        XCTAssertEqual(keys.resolve(try key("?", flags: .shift), in: mail, firstResponder: nil), .command(.help))
        XCTAssertEqual(keys.resolve(try key("k", flags: .command), in: mail, firstResponder: nil), .command(.help))
        XCTAssertEqual(keys.resolve(try key(",", flags: .command), in: mail, firstResponder: nil), .command(.settings))
        XCTAssertEqual(keys.resolve(try key("\u{7F}", code: 51, flags: .command), in: mail, firstResponder: nil), .command(.trash))
        XCTAssertFalse(MailCommand.replyAll.available(in: mail))
        mail.messages[0].canReplyAll = true
        XCTAssertTrue(MailCommand.replyAll.available(in: mail))
        mail.selecting = true
        XCTAssertFalse(MailCommand.reply.available(in: mail))
        XCTAssertFalse(MailCommand.replyAll.available(in: mail))
        mail.selecting = false
        mail.marked = [MailKey(accountId: "work", threadId: "other")]
        XCTAssertFalse(MailCommand.replyAll.available(in: mail))
        XCTAssertFalse(MailCommand.reply.available(in: mail))
        XCTAssertTrue(MailCommand.archive.matches(["archive"], in: mail))
        XCTAssertEqual(MailCommand.archive.label(in: mail), "Done")
    }

    func testGoToUsesTheCurrentMailboxAndNeverRunsTheSuffixAction() throws {
        let destinations: [(String, MailCommand, MailView?, Workspace.Screen?)] = [
            ("e", .done, .archive, nil), ("i", .inbox, .inbox, nil), ("a", .all, .all, nil), ("t", .sent, .sent, nil),
            ("s", .starred, .starred, nil), ("h", .reminders, .reminders, nil),
            ("d", .drafts, nil, .drafts), ("l", .outbox, nil, .outbox)
        ]
        for (suffix, command, folder, sheet) in destinations {
            let mail = inbox()
            mail.query = "estimate"
            let monitor = KeyMonitor.Events()
            monitor.model = mail
            XCTAssertEqual(command.shortcut(in: mail), "G " + suffix.uppercased())
            XCTAssertNil(monitor.handle(try key("g"), firstResponder: nil))
            XCTAssertNil(monitor.handle(try key(suffix, at: 1.4), firstResponder: nil))
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertEqual(mail.sheet, sheet)
            if let folder {
                XCTAssertEqual(mail.folder, folder)
                XCTAssertTrue(mail.query.isEmpty)
                XCTAssertNil(mail.selection)
            }
            XCTAssertTrue(mail.snoozeKeys.isEmpty)
            XCTAssertNil(mail.editor)
        }
    }

    func testFolderGuideCancelsOnFastKeysAndLostContext() async throws {
        let mail = inbox(), guide = FolderKeyGuide()
        let monitor = KeyMonitor.Events()
        monitor.update(KeyMonitor(model: mail, guide: guide))
        let time = ProcessInfo.processInfo.systemUptime
        XCTAssertNil(monitor.handle(try key("g", at: time), firstResponder: nil))
        XCTAssertNotNil(guide.deadline)
        XCTAssertFalse(guide.visible)
        XCTAssertNil(monitor.handle(try key("e", at: time + 0.05), firstResponder: nil))
        XCTAssertEqual(mail.folder, .archive)
        XCTAssertNil(guide.deadline)
        XCTAssertNil(monitor.handle(try key("g", at: time + 0.1), firstResponder: nil))
        monitor.update(KeyMonitor(model: mail, suspended: true, guide: guide))
        XCTAssertNil(guide.deadline)
        try await Task.sleep(for: .milliseconds(220))
        XCTAssertFalse(guide.visible)
    }

    func testPrefixExpiresAndEscapeCancelsOnlyTheSequence() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        XCTAssertNil(monitor.handle(try key("x"), firstResponder: nil))
        XCTAssertNil(monitor.handle(try key("g"), firstResponder: nil))
        XCTAssertNil(monitor.handle(try key("\u{1b}", code: 53), firstResponder: nil))
        XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
        XCTAssertNil(monitor.handle(try key("x"), firstResponder: nil))
        XCTAssertTrue(mail.marked.isEmpty)
        var keys = InboxShortcuts()
        for event in try [key("f"), key("s", repeating: true), key("x")] {
            XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
            XCTAssertEqual(keys.resolve(event, in: mail, firstResponder: nil), .consume)
            XCTAssertEqual(keys.resolve(try key("a"), in: mail, firstResponder: nil), .command(.replyAll))
        }
        XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("s", at: 3), in: mail, firstResponder: nil), .command(.star))
    }

    func testFocusSheetsAndLifecycleCancelGoTo() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let prefix = try key("g"), suffix = try key("i")
        for responder in [NSTextView(), NSTextField(), NSButton()] as [NSResponder] {
            XCTAssertNil(monitor.handle(prefix, firstResponder: nil))
            for event in try [suffix, key("z", flags: .command), key("x"), key("\r", code: 36), key("a"), key("v")] {
                XCTAssertTrue(monitor.handle(event, firstResponder: responder) === event)
            }
            XCTAssertTrue(monitor.handle(suffix, firstResponder: nil) === suffix)
        }
        for cancel in [
            { mail.selection = nil; mail.selection = mail.rows[0].id },
            { mail.accountId = nil },
            { mail.editingSearch = true; monitor.update(KeyMonitor(model: mail)); mail.editingSearch = false },
            { mail.sheet = .commands; monitor.update(KeyMonitor(model: mail)); mail.sheet = nil },
            { monitor.update(KeyMonitor(model: mail, suspended: true)); monitor.update(KeyMonitor(model: mail)) },
            { monitor.remove() }
        ] {
            XCTAssertNil(monitor.handle(prefix, firstResponder: nil))
            cancel()
            XCTAssertTrue(monitor.handle(suffix, firstResponder: nil) === suffix)
        }
        XCTAssertFalse(mail.readerPresented)
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertNil(mail.sheet)
    }

    func testChangingConversationOrFocusDuringGoToNeverFilesTheNextMessage() throws {
        let mail = inbox()
        var keys = InboxShortcuts()
        let responder = NSView()
        for letter in ["e", "a", "l", "s", "d", "h", "t"] {
            XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
            mail.selection = nil
            mail.selection = mail.rows[0].id
            XCTAssertEqual(keys.resolve(try key(letter), in: mail, firstResponder: nil), .consume, letter)
        }
        XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("e"), in: mail, firstResponder: responder), .consume)
        XCTAssertEqual(keys.resolve(try key("e"), in: mail, firstResponder: responder), .command(.archive))
        XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
        keys.reset()
        XCTAssertEqual(keys.resolve(try key("e"), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("g"), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("g", at: 1.4, repeating: true), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("e", at: 1.6), in: mail, firstResponder: nil), .consume)
        XCTAssertEqual(keys.resolve(try key("g", at: 2), in: mail, firstResponder: nil), .consume)
        keys.reset()
        XCTAssertEqual(keys.resolve(try key("e", at: 3.25), in: mail, firstResponder: nil), .command(.archive))
    }

    func testSelectAllKeepsTextControlsAndTheReaderOutOfBulkActions() throws {
        let mail = inbox()
        var shortcuts = InboxShortcuts()
        let event = try key("a", flags: .command)
        XCTAssertEqual(shortcuts.resolve(event, in: mail, firstResponder: NSTextView()), .pass)
        mail.readerPresented = true
        XCTAssertEqual(shortcuts.resolve(event, in: mail, firstResponder: nil), .pass)
        mail.readerPresented = false
        XCTAssertEqual(shortcuts.resolve(event, in: mail, firstResponder: nil), .command(.selectLoaded))
        XCTAssertEqual(shortcuts.resolve(try key("a", flags: .command, repeating: true), in: mail, firstResponder: nil), .consume)
        mail.more = true
        XCTAssertEqual(MailCommand.selectLoaded.label(in: mail), "Select all loaded")
        XCTAssertTrue(MailCommand.selectLoaded.matches(["select", "all"], in: mail))
        MailCommand.selectLoaded.run(in: mail)
        XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
        XCTAssertFalse(MailCommand.open.available(in: mail))
        MailCommand.clearSelection.run(in: mail)
        XCTAssertFalse(mail.selecting)
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertTrue(MailCommand.open.available(in: mail))
    }

    func testEscapeRestoresSearchOnceAfterTryingRelatedResults() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let original = "is:unread  \"project estimate\"  "
        mail.search(original)
        mail.trySuggestedSearch(try XCTUnwrap(MailSearchFlags(original).toggling(.related)))
        XCTAssertEqual(mail.query, "is:related " + original)

        XCTAssertNil(monitor.handle(try key("\u{1b}", code: 53), firstResponder: nil))
        XCTAssertEqual(mail.query, original)
        XCTAssertTrue(mail.searchFocus)

        // The restored query receives the next Escape in the search field.
        mail.searchFocus = false
        mail.escapeSearch()
        XCTAssertEqual(mail.query, "")
        XCTAssertFalse(mail.searchFocus)
    }

    func testEscapeClearsManuallyEnteredOrEditedRelatedSearch() {
        let mail = inbox()
        let wider = "is:related estimate"
        mail.search(wider)
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertEqual(mail.query, "")

        mail.search("estimate")
        mail.trySuggestedSearch(wider)
        mail.search(wider + " 2")
        mail.search(wider)
        mail.escapeSearch()
        XCTAssertEqual(mail.query, "")
        XCTAssertFalse(mail.searchFocus)
    }

    func testRelatedSearchReturnExpiresOnNavigationOrAccountChange() {
        let mail = inbox()
        let wider = "is:related estimate"
        mail.search("estimate")
        mail.trySuggestedSearch(wider)
        mail.navigate(.inbox, account: "work", search: wider)
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertEqual(mail.query, "")

        mail.search("estimate")
        mail.trySuggestedSearch(wider)
        mail.accountId = nil
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertEqual(mail.query, "")
    }

    func testEmptySelectionDoesNotActOnTheHighlightedConversation() throws {
        let mail = inbox()
        let key = try XCTUnwrap(mail.selection)
        mail.selecting = true
        for command in [MailCommand.archive, .star, .read, .snooze, .move, .trash, .moveToInbox, .reply] {
            XCTAssertFalse(command.available(in: mail), command.id)
        }
        mail.toggleMark(key)
        XCTAssertEqual(mail.activeKeys, [key])
        XCTAssertTrue(MailCommand.archive.available(in: mail))
        mail.toggleMark(key)
        XCTAssertTrue(mail.activeKeys.isEmpty)
        XCTAssertFalse(MailCommand.archive.available(in: mail))
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertEqual(mail.activeKeys, [key])
    }

    func testSelectingFiveHundredNeverReplacesAnExistingMarkOrIncludesNewMail() throws {
        let mail = inbox()
        let seed = try XCTUnwrap(mail.rows.first)
        mail.rows = (0...500).map { position in
            var row = seed
            row.threadId = String(position)
            return row
        }
        mail.selection = mail.rows.first?.id
        let last = try XCTUnwrap(mail.rows.last?.id)
        mail.toggleMark(last)
        mail.markRange(through: last)
        XCTAssertEqual(mail.marked, [last])
        XCTAssertEqual(mail.selectLoadedTitle, "Select first 500")
        mail.selectLoaded()
        XCTAssertEqual(mail.marked, [last])
        mail.clearMarks()
        mail.selectLoaded()
        XCTAssertEqual(mail.marked, Set(mail.rows.prefix(500).map(\.id)))
        mail.toggleMark(last)
        XCTAssertEqual(mail.marked.count, 500)
        XCTAssertFalse(mail.marked.contains(last))
        mail.rows.insert(seed, at: 0)
        XCTAssertFalse(mail.marked.contains(seed.id))
        mail.search("estimate")
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertFalse(mail.selecting)
    }

    func testModifiedKeysLeaveNativeControlsAlone() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let flags: [NSEvent.ModifierFlags] = [.command, .shift, .option, .control, [.command, .shift]]
        for flag in flags {
            for event in try [key("g", flags: flag), key("x", flags: flag), key("e", flags: flag),
                              key("\r", code: 36, flags: flag), key(" ", code: 49, flags: flag)] {
                XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
            }
        }
        XCTAssertFalse(mail.readerPresented)
        XCTAssertTrue(mail.marked.isEmpty)
    }

    func testSelectedMessageTextKeepsMenuShortcutsAndNativeSelection() throws {
        let mail = inbox()
        mail.readerPresented = true
        let body = LinkedTextView.reader()
        body.string = "Please keep this sentence."
        let selection = NSRange(location: 7, length: 4)
        body.setSelectedRange(selection)
        let monitor = KeyMonitor.Events()
        monitor.model = mail

        for event in try [key("c", flags: .command), key("a", flags: .command),
                          key("\u{f701}", code: 125), key("e"), key("\u{7f}", code: 51, flags: .command)] {
            XCTAssertTrue(monitor.handle(event, firstResponder: body) === event)
        }
        XCTAssertEqual(body.selectedRange(), selection)
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertNil(monitor.handle(try key("k", flags: .command), firstResponder: body))
        XCTAssertEqual(mail.sheet, .commands)
        mail.sheet = nil
        XCTAssertNil(monitor.handle(try key(",", flags: .command), firstResponder: body))
        XCTAssertEqual(mail.sheet, .options)
        mail.sheet = nil

        for responder in [NSTextView(), NSTextField()] as [NSResponder] {
            XCTAssertNil(monitor.handle(try key("k", flags: .command), firstResponder: responder))
            XCTAssertNil(monitor.handle(try key(",", flags: .command), firstResponder: responder))
            XCTAssertNil(mail.sheet)
        }
        mail.editingSearch = true
        XCTAssertNil(monitor.handle(try key("k", flags: .command), firstResponder: body))
        XCTAssertNil(mail.sheet)
    }

    func testMenuEquivalentsDoNotReopenOrDismissWhileHeld() throws {
        let mail = inbox()
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let commands = try key("k", flags: .command)
        let settings = try key(",", flags: .command)
        mail.editingSearch = true
        XCTAssertNil(monitor.handle(commands, firstResponder: NSTextField()))
        XCTAssertNil(monitor.handle(settings, firstResponder: NSTextField()))
        XCTAssertNil(mail.sheet)
        mail.editingSearch = false
        XCTAssertNil(monitor.handle(commands, firstResponder: nil))
        XCTAssertEqual(mail.sheet, .commands)
        let held = try key("k", flags: .command, repeating: true)
        XCTAssertNil(monitor.handle(held, firstResponder: NSTextField()))
        XCTAssertEqual(mail.sheet, .commands)
        XCTAssertTrue(monitor.handle(commands, firstResponder: NSTextField()) === commands)
        mail.sheet = nil
        XCTAssertNil(monitor.handle(held, firstResponder: nil))
        XCTAssertNil(mail.sheet)
        XCTAssertNil(monitor.handle(settings, firstResponder: nil))
        XCTAssertEqual(mail.sheet, .options)
    }
}
#endif
