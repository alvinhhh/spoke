#if os(macOS)
import AppKit
import SwiftUI
import XCTest
@testable import Spoke

@MainActor
final class SettingsPaneTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000)

    private func account(_ id: String) -> MailAccount {
        MailAccount(id: id, provider: .gmail, email: "\(id)@example.test", name: "", aliases: [], signature: "", sample: false)
    }

    private func offer(for id: String, expiresAt: Int64 = 2_000) -> AddressChange {
        AddressChange(accountId: id, previousAddress: "\(id)@example.test", newAddress: "new@example.test",
                      challenge: "challenge", expiresAt: expiresAt)
    }

    func testSettingsOpenOnGeneralForTheCurrentAccount() {
        let accounts = [account("one"), account("two")]
        let opening = SettingsPage.opening(accounts, offers: [:], preferred: "two", now: now)
        XCTAssertEqual(opening.page, .general)
        XCTAssertEqual(opening.account, "two")
        XCTAssertNil(SettingsPage.opening([], offers: [:], preferred: "two", now: now).account)
    }

    func testInboxLayoutSurvivesLeavingGeneralSettings() async throws {
        let suite = "Spoke.SettingsTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        let mail = Workspace()
        mail.sheet = .options
        let content = NSHostingView(rootView: SettingsPane().environment(mail).defaultAppStorage(settings))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 520),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.alphaValue = 0
        window.setFrameOrigin(NSPoint(x: -window.frame.width - 10_000, y: -window.frame.height - 10_000))
        window.contentView = content
        window.orderBack(nil)
        defer { window.close() }

        // Send mouse events straight to the hidden window. SwiftUI may leave
        // its accessibility tree empty in a headless test process.
        func click(_ x: CGFloat, _ y: CGFloat) async throws {
            content.layoutSubtreeIfNeeded()
            let point = NSPoint(x: x, y: content.bounds.height - y)
            for kind in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                let event = try XCTUnwrap(NSEvent.mouseEvent(with: kind, location: point, modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                    context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
                window.sendEvent(event)
            }
            try await Task.sleep(for: .milliseconds(50))
        }

        var saved: Bool? { settings.persistentDomain(forName: suite)?["readerBesideList"] as? Bool }
        func checkLayout(_ expected: Bool?, line: UInt = #line) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(2))
            while saved != expected && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(20))
            }
            XCTAssertEqual(saved, expected, line: line)
        }

        // The entire preview should work, including the empty area below its rows.
        try await Task.sleep(for: .milliseconds(80))
        try await checkLayout(nil)
        try await click(544, 169)
        try await checkLayout(true)
        try await click(72, 214) // Accounts
        try await click(310, 169) // No layout choices on this page
        try await checkLayout(true)
        try await click(72, 73) // General
        try await click(544, 169)
        try await checkLayout(true)
        try await click(310, 169)
        try await checkLayout(false)
        XCTAssertEqual(mail.sheet, .options)
    }

    func testAccountMenuAndPaletteOpenTheSamePage() {
        let mail = Workspace()
        mail.accounts = [account("one"), account("two")]
        XCTAssertTrue(MailCommand.accounts.matches(["add", "account"], in: mail))
        MailCommand.accounts.run(in: mail)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.sheet?.isSettings, true)
        let target = SettingsPage.opening(mail.accounts, offers: [:], preferred: "two", showAccounts: true)
        XCTAssertEqual(target.page, .accounts)
        XCTAssertEqual(target.account, "two")
        let changed = SettingsPage.opening(mail.accounts, offers: ["one": offer(for: "one")],
                                           preferred: "two", showAccounts: true, now: now)
        XCTAssertEqual(changed.account, "one")
        MailCommand.settings.run(in: mail)
        XCTAssertEqual(mail.sheet, .options)
    }

    func testAnAddressToReviewOpensItsAccountUntilItExpires() {
        let accounts = [account("one"), account("two")]
        let current = SettingsPage.opening(accounts, offers: ["two": offer(for: "two")], preferred: "one", now: now)
        XCTAssertEqual(current.page, .accounts)
        XCTAssertEqual(current.account, "two")
        let expired = SettingsPage.opening(accounts, offers: ["two": offer(for: "two", expiresAt: 999)], preferred: "one", now: now)
        XCTAssertEqual(expired.page, .general)
        XCTAssertEqual(expired.account, "one")
    }

    func testARemovedAccountGivesWayToOneThatRemains() {
        XCTAssertEqual(SettingsPage.account("two", in: [account("one"), account("two")])?.id, "two")
        XCTAssertEqual(SettingsPage.account("two", in: [account("one")])?.id, "one")
        XCTAssertNil(SettingsPage.account("two", in: []))
    }

    func testShortcutListCoversInboxAndComposerBindingsWithoutNeedingAnOpenThread() {
        let rows = ShortcutGuide.results(for: "").flatMap(\.rows)
        for command in MailCommand.allCases where !command.spec.2.isEmpty {
            XCTAssertTrue(rows.contains { $0.title == command.spec.0 && $0.keys.contains(command.spec.2) },
                          command.spec.0)
        }
        for command in ComposerCommand.allCases {
            XCTAssertTrue(rows.contains { $0.title == command.title && $0.keys.contains(command.shortcutText) },
                          command.title)
        }
        let workspace = Workspace()
        XCTAssertTrue(MailCommand.palette(in: workspace).contains(.shortcuts))
        XCTAssertTrue(MailCommand.shortcuts.matches(["keyboard", "shortcuts"], in: workspace))
        MailCommand.shortcuts.run(in: workspace)
        XCTAssertEqual(workspace.sheet, .shortcuts)
        XCTAssertTrue(workspace.sheet?.isSettings == true)
    }

    func testFindingShortcutsByActionAliasAndKeyNames() {
        func matches(_ query: String) -> [String] { ShortcutGuide.results(for: query).flatMap(\.rows).map(\.title) }
        XCTAssertEqual(matches("reply enter"), ["Reply"])
        XCTAssertEqual(matches("cmd + shift + return"), ["Send & Done"])
        XCTAssertEqual(matches("⌘K"), ["Commands and shortcuts"])
        XCTAssertEqual(matches("g d"), ["Drafts"])
        XCTAssertEqual(matches("archive"), ["Done"])
        XCTAssertEqual(matches("G then L"), ["Outbox"])
        XCTAssertEqual(matches("sidebar").count, 2)
        XCTAssertTrue(matches("no command with this name").isEmpty)
        XCTAssertEqual(ShortcutGuide.Row.name("⇧⌘↩"), "Shift Command Return")
    }

    func testArrowKeysVisitEveryPageAndStopAtTheEnds() {
        var page = SettingsPage.general
        var visited = [page]
        while page.moved(by: 1) != page {
            page = page.moved(by: 1)
            visited.append(page)
        }
        XCTAssertEqual(visited, SettingsPage.allCases)
        XCTAssertEqual(SettingsPage.general.moved(by: -1), .general)
    }

    func testOnlyAccountPagesNameAnAccountAndEveryPageHasASymbol() {
        XCTAssertEqual(SettingsPage.allCases.filter(\.needsAccount), [.mail, .ai, .delivery])
        for page in SettingsPage.allCases {
            XCTAssertNotNil(NSImage(systemSymbolName: page.symbol, accessibilityDescription: nil), page.symbol)
        }
    }

    func testSettingsFitTheSmallestWindow() {
        let mail = Workspace()
        mail.accounts = [account("one"), account("a.much.longer.address.that.keeps.going.and.going")]
        let window = NSSize(width: 916, height: 570)
        let size = NSHostingController(rootView: SettingsPane().environment(mail)).sizeThatFits(in: window)
        XCTAssertLessThanOrEqual(size.width, window.width)
        XCTAssertLessThanOrEqual(size.height, window.height)
    }
}
#endif
