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

    func testOpeningCombinedHistoryStartsWithAMailboxThatIsActuallyImporting() throws {
        let mail = Workspace()
        let other = account("other"), work = account("work"), home = account("home")
        mail.accounts = [other, work, home]
        mail.incomplete = true
        let status = MailStatus(incomplete: true, offline: false, localAI: false, historyPending: true,
                                deviceModel: nil, pending: 0, failed: 0, conflicts: [], retryAfter: nil)
        mail.noteLastCheck(status, for: work)
        mail.noteLastCheck(status, for: home)
        let combined = try XCTUnwrap(mail.historyNotice)
        XCTAssertEqual(combined.accounts, [work, home])
        mail.openHistorySettings(combined)
        XCTAssertEqual(SettingsPage.opening(mail).account, work.id)
        XCTAssertNil(SettingsPage.detailsToReveal(mail, at: .now))
        XCTAssertNil(mail.accountId)
        mail.sheet = nil
        mail.sheet = .accounts
        XCTAssertEqual(SettingsPage.opening(mail).account, other.id)
    }

    func testFolderWarningRevealsRefreshBelowALongListOfAccounts() async throws {
        let mail = Workspace()
        let work = account("work")
        mail.accounts = (1...24).map { account("inbox\($0)") } + [work]
        mail.incomplete = true
        var status = MailStatus(incomplete: true, offline: false, localAI: false,
                                historyPending: false, deviceModel: nil, pending: 0,
                                failed: 0, conflicts: [], retryAfter: nil)
        status.historyStalled = true
        mail.noteLastCheck(status, for: work)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.syncSettingsAccount, work.id)
        try await checkRefreshInLongAccountList(mail)
    }

    func testFolderWarningGroupShowsBothAccountsAndRevealsRefreshForTheChoice() async throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = (1...24).map { account("inbox\($0)") } + [work, home]
        mail.incomplete = true
        var status = MailStatus(incomplete: true, offline: false, localAI: false,
                                historyPending: false, deviceModel: nil, pending: 0,
                                failed: 0, conflicts: [], retryAfter: nil)
        status.historyStalled = true
        mail.noteLastCheck(status, for: work)
        mail.noteLastCheck(status, for: home)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(Array(mail.accountsInSettings.prefix(2)), [work, home])
        try await checkRefreshInLongAccountList(mail, choosingSecond: true)
        XCTAssertNil(mail.accountId)
    }

    private func checkRefreshInLongAccountList(_ mail: Workspace, choosingSecond: Bool = false) async throws {
        var frames = [String: CGRect]()
        let host = NSHostingView(rootView: SettingsPane().environment(mail)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { bounds in
                MainActor.assumeIsolated { frames = bounds }
            })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 520),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.alphaValue = 0
        window.setFrameOrigin(NSPoint(x: -10_000, y: -10_000))
        window.contentView = host
        window.orderBack(nil)
        defer { window.close() }

        func visible(_ id: String, line: UInt = #line) async throws -> CGRect {
            let deadline = ContinuousClock.now.advanced(by: .seconds(3))
            while frames[id].map({ host.bounds.contains($0) && $0.minY > 54 }) != true && ContinuousClock.now < deadline {
                host.layoutSubtreeIfNeeded()
                try await Task.sleep(for: .milliseconds(20))
            }
            let frame = try XCTUnwrap(frames[id], line: line)
            XCTAssertGreaterThan(frame.minY, 54, line: line)
            XCTAssertTrue(host.bounds.contains(frame), "\(id) was outside Settings: \(frame)", line: line)
            return frame
        }
        if choosingSecond {
            _ = try await visible("settings.account.1")
            let second = try await visible("settings.account.2")
            _ = try await visible("settings.refreshAccount")
            XCTAssertNil(frames["settings.account.3"])
            try window.clickContent(second.midX, second.midY)
            let deadline = ContinuousClock.now.advanced(by: .seconds(2))
            while frames["settings.selectedAccount"].map(second.intersects) != true && ContinuousClock.now < deadline {
                try await Task.sleep(for: .milliseconds(20))
            }
            XCTAssertTrue(second.intersects(try XCTUnwrap(frames["settings.selectedAccount"])))
            _ = try await visible("settings.refreshAccount")
            let all = try await visible("settings.allAccounts")
            try window.clickContent(all.midX, all.midY)
            _ = try await visible("settings.account.3")
            let first = try await visible("settings.account.1")
            try window.clickContent(first.midX, first.midY)
        }
        _ = try await visible("settings.refreshAccount")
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
            try window.clickContent(x, y)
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

    private func clickInboxNotice(_ mail: Workspace) async throws {
        var action: CGRect?
        let host = NSHostingView(rootView: CoverageNotice().environment(mail)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { action = frames["mail.syncAccount"] }
            })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 340, height: 128),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.alphaValue = 0
        window.setFrameOrigin(NSPoint(x: -10_000, y: -10_000))
        window.contentView = host
        window.orderBack(nil)
        defer { window.close() }

        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        while action == nil && ContinuousClock.now < deadline {
            host.layoutSubtreeIfNeeded()
            try await Task.sleep(for: .milliseconds(10))
        }
        let frame = try XCTUnwrap(action)
        XCTAssertTrue(host.bounds.contains(frame))
        try window.clickContent(frame.midX, frame.midY)
    }

    func testSplitSearchKeepsTheInboxActivityIndicator() async throws {
        let settingsName = "inbox-activity-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: settingsName))
        defer { settings.removePersistentDomain(forName: settingsName) }
        settings.set(true, forKey: "readerBesideList")
        settings.set(false, forKey: "showContactSidebar")
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 84, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let mail = Workspace()
        mail.engine = engine
        let sample: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        mail.accounts = sample.map { account($0.id) }
        mail.connected = true
        mail.loading = false
        let (held, release) = AsyncStream<Void>.makeStream()
        defer { release.finish() }
        mail.refresh(only: ["work"]) { _, _, _, _ in
            for await _ in held {}
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        let host = NSHostingView(rootView: DesktopMail().environment(mail).defaultAppStorage(settings))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1340, height: 680),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.alphaValue = 0
        window.setFrameOrigin(NSPoint(x: -10_000, y: -10_000))
        window.contentView = host
        window.orderBack(nil)
        defer { window.close() }

        func hasProgress(_ view: NSView) -> Bool {
            if view.isHidden || view.visibleRect.isEmpty { return false }
            if view is NSProgressIndicator { return true }
            return view.subviews.contains { hasProgress($0) }
        }
        func expectProgress(_ visible: Bool, line: UInt = #line) async throws {
            let deadline = ContinuousClock.now.advanced(by: .seconds(2))
            repeat {
                try await Task.sleep(for: .milliseconds(20))
                host.layoutSubtreeIfNeeded()
                if hasProgress(host) == visible { return }
            } while ContinuousClock.now < deadline
            XCTFail("Expected Inbox progress visible = \(visible)", line: line)
        }
        try await expectProgress(true)
        mail.query = "is:unread"
        try await expectProgress(true)
        release.finish()
        await mail.waitForRefresh()
        try await expectProgress(false)
        mail.fetching = true
        try await expectProgress(true)
        XCTAssertEqual(mail.query, "is:unread")
    }

    func testInboxWarningOffersSignInWithoutLeavingTheCombinedSearch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        mail.engine = try await MailEngine.open(directory: directory, key: Data(repeating: 36, count: 32).base64EncodedString())
        var presentations = 0
        mail.useTestAccountHost(AccountHost(vault: .unavailable, client: { provider in
            XCTAssertEqual(provider, .graph)
            return "local-test"
        }, presenter: {
            presentations += 1
            throw MailFailure(code: "signInWindow")
        }))
        let outlook = MailAccount(id: "work", provider: .graph, email: "work@example.test",
                                  name: "Work", aliases: [], signature: "", sample: false)
        mail.accounts = [account("home"), outlook]
        mail.connected = true
        mail.loading = false
        mail.query = "quote"
        mail.syncFailed(outlook, MailFailure(code: "unauthorized"))
        try await clickInboxNotice(mail)
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        while (presentations == 0 || mail.signingIn) && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(presentations, 1)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.query, "quote")
        XCTAssertNotNil(mail.syncIssues[outlook.id])
        await mail.engine?.shutdown()
    }

    func testInboxWarningOpensAccountsFromTheCombinedInbox() async throws {
        let mail = Workspace()
        mail.accounts = [account("one"), account("two")]
        mail.syncFailed(mail.accounts[1], MailFailure(code: "unauthorized"))
        try await clickInboxNotice(mail)
        let opened = ContinuousClock.now.advanced(by: .seconds(1))
        while mail.sheet == nil && ContinuousClock.now < opened {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.accountId)
        mail.syncIssues.removeAll()
        let opening = SettingsPage.opening(mail)
        XCTAssertEqual(opening.page, .accounts)
        XCTAssertEqual(opening.account, "two")
        mail.sheet = nil
        mail.sheet = .accounts
        XCTAssertNil(mail.syncSettingsAccount)
        XCTAssertEqual(SettingsPage.opening(mail).account, "one")
    }

    func testInboxWarningDoesNotSwitchToAnotherFailingMailbox() throws {
        let mail = Workspace()
        mail.accounts = [account("one"), account("two")]
        mail.syncIssues = ["one": "Offline", "two": "Sign in again"]
        let issue = try XCTUnwrap(mail.visibleSyncIssue)
        XCTAssertEqual(issue.account.id, "one")
        mail.accountId = "two"
        mail.openSyncSettings(issue)
        XCTAssertNil(mail.sheet)
        let other = try XCTUnwrap(mail.visibleSyncIssue)
        XCTAssertEqual(other.account.id, "two")
        mail.openSyncSettings(other)
        XCTAssertEqual(SettingsPage.opening(mail).account, "two")
        mail.accounts.removeLast()
        XCTAssertNil(mail.syncSettingsAccount)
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
        XCTAssertEqual(matches("⌘K"), ["Insert link", "Commands and shortcuts"])
        XCTAssertEqual(ShortcutGuide.results(for: "⌘K").map(\.title), ["Message formatting", "Window"])
        XCTAssertEqual(matches("g d"), ["Drafts"])
        XCTAssertEqual(matches("archive"), ["Done"])
        XCTAssertEqual(matches("G then L"), ["Outbox"])
        XCTAssertEqual(matches("sidebar").count, 2)
        XCTAssertTrue(matches("no command with this name").isEmpty)
        XCTAssertEqual(ShortcutGuide.Row.name("⇧⌘↩"), "Shift Command Return")
    }

    func testWritingShortcutsAreFindableByActionAndSpokenOrPrintedKey() {
        func rows(_ query: String) -> [ShortcutGuide.Row] {
            SettingsSearch(query, hasAccount: true).shortcuts.flatMap(\.rows)
        }
        XCTAssertEqual(rows("writing tools").map(\.keys), [["⌘J", "⌥⌘J"]])
        XCTAssertEqual(rows("⌘J").map(\.title), ["Suggest a draft"])
        XCTAssertEqual(rows("⌥⌘B").map(\.title), ["Show Cc and Bcc"])
        XCTAssertEqual(rows("formatting").map(\.keys), BodyFormatting.Shortcut.all.map { [$0.keys] })
        XCTAssertEqual(rows("paste plain text").map(\.keys), [["⇧⌘V"]])
        XCTAssertEqual(rows("remove formatting").map(\.keys), [["⌘\\"]])
        XCTAssertEqual(rows("cmd backslash").map(\.title), ["Clear formatting"])
        XCTAssertEqual(rows("⌘[").first?.spoken, "Command Left bracket")
        XCTAssertEqual(rows("⇧⌘+").map(\.title), ["Increase text size"])
        XCTAssertEqual(rows("⇧⌘-").map(\.title), ["Decrease text size"])
        XCTAssertEqual(rows("cmd shift minus").map(\.keys), [["⇧⌘-"]])
        XCTAssertEqual(rows("cmd + shift + plus").map(\.keys), [["⇧⌘+"]])
        XCTAssertEqual(rows("⌘+k").map(\.title), rows("cmd k").map(\.title))
    }

    func testSettingsSearchFindsUndoDelayWithoutConfusingItWithUndoLastAction() {
        for query in ["How do I change the undo send time?", "unsend", "send delay", "cancel sending", "30 seconds"] {
            let results = SettingsSearch(query, hasAccount: false)
            XCTAssertTrue(results.undoSend, query)
            XCTAssertTrue(results.pages.isEmpty, query)
            XCTAssertTrue(results.shortcuts.isEmpty, query)
        }
        let undo = SettingsSearch("undo last action", hasAccount: true)
        XCTAssertFalse(undo.undoSend)
        XCTAssertEqual(undo.shortcuts.flatMap(\.rows).map(\.title), ["Undo last action"])
    }

    func testSettingsSearchRoutesAccountAliasesAndSkipsUnavailablePages() {
        for query in ["account", "add mailbox", "sign-in", "sign‑in again", "log in", "login", "app password", "reconnect"] {
            XCTAssertEqual(SettingsSearch(query, hasAccount: false).pages, [.accounts], query)
        }
        XCTAssertEqual(SettingsSearch("split view", hasAccount: true).pages, [.general])
        XCTAssertEqual(SettingsSearch("keybindings", hasAccount: true).pages, [.shortcuts])
        for (query, page) in [("signature", SettingsPage.mail), ("Apple Intelligence", .ai), ("read receipts", .delivery)] {
            XCTAssertEqual(SettingsSearch(query, hasAccount: true).pages, [page])
            XCTAssertTrue(SettingsSearch(query, hasAccount: false).isEmpty)
        }
        XCTAssertTrue(SettingsSearch("unknown option", hasAccount: true).isEmpty)
    }

    func testSettingsSearchFindsAIByToolAndServer() {
        for query in ["AI", "set up AI", "turn on Apple Intelligence", "Ollama", "LM Studio", "lmstudio", "local model", "local templates", "ChatGPT"] {
            XCTAssertEqual(SettingsSearch(query, hasAccount: true).pages, [.ai], query)
        }
    }

    func testSettingsSearchFindsRemoteImagesInMail() {
        for query in ["remote images", "load pictures", "images senders", "html", "formatted email", "plain text"] {
            XCTAssertEqual(SettingsSearch(query, hasAccount: true).pages, [.mail], query)
        }
        XCTAssertEqual(SettingsSearch("tracking", hasAccount: true).pages, [.mail, .delivery])
        XCTAssertEqual(SettingsSearch("footer", hasAccount: true).pages, [.delivery])
        XCTAssertEqual(SettingsSearch("image service", hasAccount: true).pages, [.delivery])
    }

    func testSettingsSearchKeepsShortcutContextAndAlternativeKeysSeparate() {
        func rows(_ query: String) -> [ShortcutGuide.Row] {
            SettingsSearch(query, hasAccount: true).shortcuts.flatMap(\.rows)
        }
        let reply = SettingsSearch("Return reply", hasAccount: true).shortcuts
        XCTAssertEqual(reply.map(\.title), ["In a conversation"])
        XCTAssertEqual(reply.flatMap(\.rows).map(\.keys), [["↩", "R"]])
        XCTAssertEqual(rows("enter respond").map(\.title), ["Reply"])
        XCTAssertEqual(rows("H snooze").map(\.title), ["Snooze"])
        XCTAssertEqual(rows("press H to snooze").map(\.title), ["Snooze"])
        XCTAssertEqual(rows("shortcut for Return to reply").map(\.title), ["Reply"])
        XCTAssertEqual(rows("postpone").map(\.keys), [["H"]])
        XCTAssertEqual(rows("mark as done").map(\.keys), [["E"]])
        XCTAssertEqual(rows("go to done").map(\.keys), [["G E"]])
        XCTAssertEqual(rows("cmd-shift-enter").map(\.title), ["Send & Done"])
        XCTAssertFalse(rows("return r").contains { $0.title == "Reply" })
        XCTAssertTrue(rows("⌘ H snooze").isEmpty)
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
