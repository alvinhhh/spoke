#if os(macOS)
import AppKit
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class CommandPaletteTests: XCTestCase {
    func testScheduledMailFindsTheOutbox() {
        let (model, _) = inbox()
        for query in ["Scheduled", "scheduled mail", "Go to scheduled", "Send later", "Outbox"] {
            XCTAssertTrue(MailCommand.outbox.matches(query.split(separator: " "), in: model), query)
        }
    }

    private func inbox() -> (Workspace, KeyMonitor.Events) {
        let mail = Workspace()
        mail.connected = true
        mail.rows = [MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                            preview: "650", at: 1, unread: true, starred: false, count: 1,
                            hasAttachments: false, category: "", reason: "", folder: "inbox")]
        mail.selection = mail.rows[0].id
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        return (mail, monitor)
    }

    func testPaletteFollowsTheReturnTargetAndOnlyOffersPossibleFilingActions() {
        let (model, _) = inbox()
        let inbox = MailCommand.palette(in: model)
        XCTAssertTrue(inbox.contains(.open))
        XCTAssertTrue(inbox.contains(.archive))
        XCTAssertFalse(inbox.contains(.moveToInbox))
        XCTAssertEqual(MailCommand.reply.shortcut(in: model), "R")
        model.readerPresented = true
        XCTAssertFalse(MailCommand.palette(in: model).contains(.open))
        XCTAssertEqual(MailCommand.reply.shortcut(in: model), "↩ / R")
        model.readerPresented = false
        model.selection = nil
        let empty = MailCommand.palette(in: model)
        XCTAssertFalse(empty.contains(.archive))
        XCTAssertFalse(empty.contains(.trash))
        XCTAssertEqual(empty.first, .compose)
        XCTAssertEqual(empty.count, Set(empty).count)
    }

    func testLayoutSearchTogglesThePresentedPreferenceAndNamesTheNextAction() {
        let (model, _) = inbox()
        let cases: [(MailCommand, String)] = [
            (.readingPane, "split view"), (.readingPane, "reading pane"), (.readingPane, "side by side"),
            (.mailboxSidebar, "left sidebar"), (.contactSidebar, "right sidebar"), (.contactSidebar, "contacts")
        ]
        for (command, query) in cases {
            var shown = false
            let value = Binding(get: { shown }, set: { shown = $0 })
            let terms = query.split(separator: " ")
            XCTAssertTrue(command.matches(["show"] + terms, in: model, isShown: shown))
            XCTAssertFalse(command.matches(["hide"] + terms, in: model, isShown: shown))
            command.run(in: model, visibility: value)
            XCTAssertTrue(shown)
            XCTAssertTrue(command.matches(["hide"] + terms, in: model, isShown: shown))
            XCTAssertFalse(command.matches(["show"] + terms, in: model, isShown: shown))
            command.run(in: model, visibility: value)
            XCTAssertFalse(shown)
        }
    }

    func testMailboxSearchIncludesCommonDestinations() {
        let (model, _) = inbox()
        for (query, command) in [("inbox", MailCommand.inbox), ("done", .done), ("archive", .done), ("sent", .sent), ("snoozed", .snoozed),
                                 ("starred", .starred), ("reminders", .reminders), ("follow ups", .reminders)] {
            XCTAssertTrue(command.matches(("go to " + query).split(separator: " "), in: model))
        }
    }

    private func key(_ characters: String, _ code: UInt16, modifiers: NSEvent.ModifierFlags = [],
                     repeating: Bool = false) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
            timestamp: 0, windowNumber: 0, context: nil, characters: characters,
            charactersIgnoringModifiers: characters, isARepeat: repeating, keyCode: code))
    }

    func testReturnPreservesMarkingInSideBySideAndStackedReaders() throws {
        for width in [CGFloat(1000), CGFloat(600)] {
            let columns = DesktopColumns(width: width, mailboxes: false, contact: false, split: true)
            XCTAssertEqual(columns.center >= DesktopColumns.sideBySide, width == 1000)
            for code in [UInt16(36), UInt16(76)] {
                let (mail, monitor) = inbox()
                // DesktopMail uses the same flag for both split orientations.
                mail.showsSplitReader = true
                XCTAssertNil(monitor.handle(try key("\r", code), firstResponder: nil))
                XCTAssertFalse(mail.readerPresented)
                XCTAssertNil(monitor.handle(try key(" ", 49), firstResponder: nil))
                XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
                XCTAssertNil(monitor.handle(try key(" ", 49), firstResponder: nil))
                XCTAssertTrue(mail.marked.isEmpty)
            }
        }
    }

    func testSplitReaderCanMarkEvenWithAnEarlierPresentationFlag() throws {
        let (mail, monitor) = inbox()
        mail.showsSplitReader = true
        mail.readerPresented = true
        XCTAssertNil(monitor.handle(try key(" ", 49), firstResponder: nil))
        XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
    }

    func testReturnOpensTheFullReaderAndEscapeRestoresMarking() throws {
        for code in [UInt16(36), UInt16(76)] {
            let (mail, monitor) = inbox()
            XCTAssertNil(monitor.handle(try key("\r", code), firstResponder: nil))
            XCTAssertTrue(mail.readerPresented)
            let space = try key(" ", 49)
            XCTAssertTrue(monitor.handle(space, firstResponder: nil) === space)
            XCTAssertTrue(mail.marked.isEmpty)
            let escape = try key("\u{1B}", 53)
            XCTAssertNil(monitor.handle(escape, firstResponder: nil))
            XCTAssertFalse(mail.readerPresented)
            XCTAssertTrue(monitor.handle(escape, firstResponder: nil) === escape)
            XCTAssertNil(monitor.handle(space, firstResponder: nil))
            XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
        }
    }

    func testEscapeClearsMarksBeforeLeavingTheFullReaderAndKeepsSplitReaders() throws {
        for split in [false, true] {
            let (mail, monitor) = inbox()
            mail.showsSplitReader = split
            mail.readerPresented = !split
            mail.selecting = true
            mail.marked = [try XCTUnwrap(mail.selection)]
            let escape = try key("\u{1B}", 53)
            XCTAssertNil(monitor.handle(escape, firstResponder: nil))
            XCTAssertFalse(mail.selecting)
            XCTAssertTrue(mail.marked.isEmpty)
            XCTAssertEqual(mail.readerPresented, !split)
            if split {
                XCTAssertTrue(monitor.handle(escape, firstResponder: nil) === escape)
                XCTAssertTrue(mail.readerVisible)
            } else {
                XCTAssertNil(monitor.handle(escape, firstResponder: nil))
                XCTAssertFalse(mail.readerPresented)
            }
        }
    }

    func testFocusedControlsAndTextKeepTheirKeyboardEvents() throws {
        let (mail, monitor) = inbox()
        let responders: [NSResponder] = [NSButton(), NSPopUpButton(frame: .zero, pullsDown: false),
                                         NSSlider(), NSTextField(), NSTextView()]
        let events = try [key("\r", 36), key("\u{3}", 76), key(" ", 49), key("?", 44),
                          key("\u{F701}", 125), key("\u{1B}", 53), key("\u{7F}", 51, modifiers: .command)]
        for responder in responders {
            for event in events {
                XCTAssertTrue(monitor.handle(event, firstResponder: responder) === event)
            }
        }
        XCTAssertFalse(mail.readerPresented)
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertNil(mail.sheet)
    }

    func testSearchAndSheetGuardsKeepInboxKeys() throws {
        let (mail, monitor) = inbox()
        let event = try key("\r", 36)
        mail.searchFocus = true
        XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
        mail.searchFocus = false
        mail.editingSearch = true
        XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
        mail.editingSearch = false
        mail.sheet = .commands
        XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
        mail.sheet = nil
        mail.connected = false
        XCTAssertTrue(monitor.handle(event, firstResponder: nil) === event)
        XCTAssertFalse(mail.readerPresented)
    }

    func testReturnSpaceAndCommandRepeatsDoNotRepeatOneShotActions() throws {
        let (mail, monitor) = inbox()
        for code in [UInt16(36), UInt16(76)] {
            XCTAssertNil(monitor.handle(try key("\r", code, repeating: true), firstResponder: nil))
            XCTAssertFalse(mail.readerPresented)
        }
        let space = try key(" ", 49)
        let repeatedSpace = try key(" ", 49, repeating: true)
        XCTAssertNil(monitor.handle(repeatedSpace, firstResponder: nil))
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertNil(monitor.handle(space, firstResponder: nil))
        XCTAssertNil(monitor.handle(repeatedSpace, firstResponder: nil))
        XCTAssertEqual(mail.marked, [try XCTUnwrap(mail.selection)])
        XCTAssertNil(monitor.handle(try key("?", 44, repeating: true), firstResponder: nil))
        XCTAssertNil(mail.sheet)
        XCTAssertNil(monitor.handle(try key("?", 44), firstResponder: nil))
        XCTAssertEqual(mail.sheet, .commands)
    }

    func testKeyboardInputClearsHoverUntilThePointerMoves() {
        var hover = PaletteHover()
        let pointer = CGPoint(x: 420, y: 300)
        hover.enter(.reply, at: pointer)
        XCTAssertEqual(hover.command, .reply)

        hover.suppress(at: pointer)
        XCTAssertNil(hover.command)
        hover.leave(.reply)
        hover.enter(.move, at: pointer)
        hover.enter(.trash, at: pointer)
        XCTAssertNil(hover.command)

        hover.enter(.trash, at: CGPoint(x: 421, y: 300))
        XCTAssertEqual(hover.command, .trash)
        hover.enter(.move, at: pointer)
        XCTAssertEqual(hover.command, .move)
    }

    func testLateExitDoesNotClearANewerHover() {
        var hover = PaletteHover()
        hover.enter(.compose, at: CGPoint(x: 130, y: 210))
        hover.enter(.archive, at: CGPoint(x: 130, y: 241))
        hover.leave(.compose)
        XCTAssertEqual(hover.command, .archive)
        hover.leave(.archive)
        XCTAssertNil(hover.command)
    }
}
#endif
