#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class ConversationTableHistoryTests: XCTestCase {
    func testCountGetsAnotherLineWhenOnlyTheHeadingFits() {
        let name = "work@example.test"
        let count = "240 checked · 48 on device"
        let single = height("Older mail", name: name)
        XCTAssertEqual(height("Older mail", name: name, count: count, width: 500), single)
        XCTAssertGreaterThan(height("Older mail", name: name, count: count), single)
        XCTAssertGreaterThan(height("Checking older messages", count: count), single)
    }

    func testLongAddressKeepsItsLineBelowWrappingProgress() {
        let name = "long.department.address@accounts.example.test"
        let count = "240 checked · 48 on device"
        let title = "Checking older messages"
        for size: CGFloat in [12, 22] {
            let progress = height(title, count: count, size: size)
            let both = height(title, name: name, count: count, size: size)
            XCTAssertGreaterThan(both, progress)
            XCTAssertGreaterThan(both, height(title, name: name, size: size))
        }
    }

    func testMailboxTotalCanWrapAtLargerTextSizes() {
        let count = "123,456 on device · 1,234,567 in Gmail"
        let title = "Older mail in 2 accounts"
        for size: CGFloat in [12, 22] {
            XCTAssertGreaterThan(height(title, count: count, size: size),
                                 height(title, count: count, width: 900, size: size))
        }
    }

    private func height(_ title: String, name: String? = nil, count: String? = nil,
                        width: CGFloat = 210, size: CGFloat = 12) -> CGFloat {
        let label = HistoryProgressLabel(title: title, name: name, count: count)
            .font(.system(size: size)).frame(width: width)
        return NSHostingView(rootView: label).fittingSize.height
    }
}

@MainActor
final class ConversationTableFocusTests: XCTestCase {
    func testCheckboxLeavesSearchAndKeepsOtherMarks() async throws {
        try await exerciseResult(checkbox: true)
    }

    func testOpeningStackedResultLeavesSearch() async throws {
        try await exerciseResult(checkbox: false)
    }

    private func exerciseResult(checkbox: Bool) async throws {
        let suite = "table-focus-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(true, forKey: "readerBesideList")
        settings.set(false, forKey: "showMailboxSidebar")
        settings.set(false, forKey: "showContactInNarrowSplit")

        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        mail.engine = try await MailEngine.open(directory: directory,
                                               key: Data(repeating: 39, count: 32).base64EncodedString())
        mail.connected = true
        mail.loading = false
        mail.accounts = [MailAccount(id: "work", provider: .imap, email: "me@example.test",
                                     name: "Me", aliases: [], signature: "", sample: true)]
        mail.accountId = "work"
        mail.query = "estimate"
        mail.rows = ["first", "second"].map { id in
            MailRow(accountId: "work", threadId: id, sender: "Maya", subject: "Estimate",
                    preview: "", at: 1, unread: false, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        let first = mail.rows[0].id, second = mail.rows[1].id
        mail.selection = first

        let host = NSHostingView(rootView: DesktopMail().environment(mail).defaultAppStorage(settings))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 880),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.isRestorable = false
        window.contentView = host
        window.orderForLayout()
        defer { window.close() }

        func rowButton(in view: NSView) -> ConversationLine.RowButton? {
            if let button = view as? ConversationLine.RowButton, button.line.content?.row.id == second { return button }
            for child in view.subviews {
                if let button = rowButton(in: child) { return button }
            }
            return nil
        }
        func selectButton() -> NSButton? {
            rowButton(in: host)?.superview?.subviews.first { $0.toolTip == "Select conversation  X" } as? NSButton
        }
        func waitFor(line: UInt = #line, _ condition: () -> Bool) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(3))
            repeat {
                host.layoutSubtreeIfNeeded()
                if condition() { return }
                try await Task.sleep(for: .milliseconds(10))
            } while ContinuousClock.now < deadline
            XCTFail("Timed out waiting for the table or search editor", line: line)
            throw MailFailure(code: "timeout")
        }

        try await waitFor { mail.showsSplitReader && rowButton(in: host) != nil }
        mail.searchFocus = true
        try await waitFor { mail.editingSearch && window.firstResponder is NSTextView }
        if checkbox {
            mail.selecting = true
            mail.marked = [first]
            try await waitFor { selectButton() != nil }
        }
        let row = try XCTUnwrap(rowButton(in: host))
        let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
        let field = try XCTUnwrap(editor.delegate as AnyObject? as? DesktopSearchInput.Field)
        XCTAssertTrue(field.isQuery)
        XCTAssertTrue(field.currentEditor() === editor)
        XCTAssertEqual(editor.string, "estimate")
        var keys = InboxShortcuts()
        func resolve(_ text: String) throws -> InboxShortcuts.Action {
            let key = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                timestamp: 1, windowNumber: window.windowNumber, context: nil, characters: text,
                charactersIgnoringModifiers: text, isARepeat: false, keyCode: 0))
            return keys.resolve(key, in: mail, firstResponder: window.firstResponder)
        }
        XCTAssertEqual(try resolve("e"), .pass)
        XCTAssertEqual(try resolve("j"), .pass)
        if checkbox {
            try XCTUnwrap(selectButton()).performClick(nil)
        } else {
            row.performClick(nil)
        }
        XCTAssertFalse(window.firstResponder is NSText)
        try await waitFor { !mail.editingSearch }
        XCTAssertEqual(mail.query, "estimate")
        XCTAssertEqual(mail.marked, checkbox ? [first, second] : [])
        if !checkbox { XCTAssertEqual(mail.selection, second) }
        XCTAssertEqual(try resolve("e"), .command(.archive))
        XCTAssertEqual(try resolve("j"), .command(.next))
    }
}
#endif
