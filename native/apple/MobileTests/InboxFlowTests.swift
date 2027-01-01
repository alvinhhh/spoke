#if os(iOS)
import SwiftUI
import Observation
import XCTest
@testable import Spoke

@MainActor
final class InboxFlowTests: XCTestCase {
    func testSendLaterShowsTheAliasAndMailboxEvenOnANarrowPhone() {
        let sender = ComposerIdentity(accountId: "work", label: "maya@northwind.example",
                                      name: "Maya", address: "support@northwind.example")
        XCTAssertEqual(sender.senderDescription, "support@northwind.example through maya@northwind.example")
        func height(_ address: String, _ size: DynamicTypeSize) -> CGFloat {
            let picker = TimeSheet(title: "Send later", explanation: "", sender: address,
                                   options: [], earliest: .now, current: nil, removeTitle: "Remove time") { _ in }
            let view = picker.fromLine.font(.callout).dynamicTypeSize(size)
            return UIHostingController(rootView: view).sizeThatFits(in: CGSize(width: 273, height: 2000)).height
        }
        for size: DynamicTypeSize in [.large, .accessibility3] {
            XCTAssertGreaterThan(height(sender.senderDescription, size), height(sender.address, size))
        }
    }

    func testOpenSentLeavesAnEmptyOutboxInTheSameMailbox() async throws {
        try await withInbox { mail, _ in
            mail.navigate(.inbox, account: "work")
            try await self.settle(mail)
            mail.open(self.quote, showMobile: true)
            try await self.settle(mail)
            mail.sheet = .outbox
            XCTAssertFalse(mail.canOpenSentFromOutbox)
            await mail.refreshOutbox()
            XCTAssertTrue(mail.canOpenSentFromOutbox)
            mail.openSentFromOutbox(account: "work")
            try await self.settle(mail)
            XCTAssertNil(mail.sheet)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertEqual(mail.folder, .sent)
            XCTAssertEqual(mail.accountId, "work")
        }
    }

    func testAnUpcomingSendCanRequestAnEarlierBackgroundRefresh() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let soon = now.addingTimeInterval(90)
        XCTAssertEqual(Workspace.nextRefresh(at: now, sendAt: soon), soon)
        let regular = now.addingTimeInterval(900)
        XCTAssertEqual(Workspace.nextRefresh(at: now, sendAt: nil), regular)
        XCTAssertEqual(Workspace.nextRefresh(at: now, sendAt: now.addingTimeInterval(-10)), now.addingTimeInterval(60))
        XCTAssertEqual(Workspace.nextRefresh(at: now, sendAt: now.addingTimeInterval(3600)), regular)
    }

    func testRoutineBackgroundingCannotPostponeAnEarlierSend() async {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let soon = now.addingTimeInterval(120)
        var pending: Date?
        var requests = [Date]()
        let scheduler = MailRefreshSchedule(pending: { pending }) { deadline in
            await Task.yield()
            requests.append(deadline)
            pending = deadline
        }
        let first = Task { await scheduler.request(at: now, sendAt: soon) }
        await Task.yield()
        // A second save was cancelled and could not read the queue.
        await scheduler.request(at: now, sendAt: nil)
        await first.value
        await scheduler.request(at: now, sendAt: soon.addingTimeInterval(600))
        XCTAssertEqual(requests, [soon])

        // The system retains the request across an app restart.
        let next = MailRefreshSchedule(pending: { pending }) { deadline in
            requests.append(deadline)
            pending = deadline
        }
        await next.request(at: now, sendAt: nil)
        XCTAssertEqual(requests, [soon])
        let earlier = now.addingTimeInterval(45)
        await next.request(at: now, sendAt: earlier)
        XCTAssertEqual(requests, [soon, earlier])
        pending = nil
        await next.request(at: earlier, sendAt: earlier)
        XCTAssertEqual(requests.last, earlier.addingTimeInterval(60))
    }

    func testRejectedRefreshCanRetryWithoutAddingAnotherQueuedReply() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let editor = try await reply(to: quote, in: mail)
            write("Please save a copy for Friday.", in: editor)
            let now = Date.now
            editor.draft.sendAt = now.unixSeconds + 120
            try await editor.queue(editor.draft)
            let item = try XCTUnwrap(editor.queuedItem)
            mail.didQueue(editor)
            var attempts = [Date]()
            let scheduler = MailRefreshSchedule(pending: { now.addingTimeInterval(900) }) { date in
                attempts.append(date)
                if attempts.count == 1 { throw MailFailure(code: "denied") }
            }
            await scheduler.request(at: now, sendAt: item.date)
            XCTAssertEqual(scheduler.failedDeadline, item.date)
            await scheduler.request(at: now, sendAt: nil)
            XCTAssertNil(scheduler.failedDeadline)
            XCTAssertEqual(attempts, [item.date, item.date])
            let queued: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertEqual(queued.map(\.ticket), [item.ticket])
            XCTAssertEqual(queued.first?.due, item.due)
        }
    }

    func testOnlyAnIdleExpiredInboxCanOfferSignIn() throws {
        let mail = Workspace()
        let outlook = MailAccount(id: "work", provider: .graph, email: "work@example.test",
                                  name: "Work", aliases: [], signature: "", sample: false)
        mail.accounts = [outlook]
        mail.loading = false
        mail.connected = true
        mail.useTestAccountHost(AccountHost(vault: .unavailable, client: { _ in "local-test" },
                                            presenter: { throw MailFailure(code: "signInWindow") }))
        XCTAssertFalse(mail.canRenewInbox(outlook))
        mail.syncFailed(outlook, MailFailure(code: "unauthorized"))
        XCTAssertTrue(mail.canRenewInbox(outlook))
        let warning = try XCTUnwrap(mail.visibleSyncIssue)
        XCTAssertEqual(mail.inboxRecovery(for: warning), .signIn)
        XCTAssertEqual(Workspace.InboxRecovery.signIn.label(for: outlook), outlook.reconnectLabel)
        mail.signingIn = true
        XCTAssertEqual(mail.inboxRecovery(for: warning), .settings)
        XCTAssertFalse(mail.canRenewInbox(outlook))
        mail.signingIn = false
        mail.sheet = .outbox
        XCTAssertFalse(mail.canRenewInbox(outlook))
        mail.sheet = nil
        mail.accounts = []
        XCTAssertFalse(mail.canRenewInbox(outlook))
    }

    private let quote = MailKey(accountId: "work", threadId: "quote")
    private let weekend = MailKey(accountId: "personal", threadId: "weekend")
    private let renewal = MailKey(accountId: "personal", threadId: "renewal")

    private func withInbox(_ test: @MainActor (Workspace, URL) async throws -> Void) async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await launch(directory)
        do {
            try await test(mail, directory)
        } catch {
            await mail.engine?.shutdown()
            throw error
        }
        await mail.engine?.shutdown()
    }

    private func launch(_ directory: URL) async throws -> Workspace {
        let mail = Workspace()
        mail.engine = try await MailEngine.open(directory: directory, key: Data(repeating: 47, count: 32).base64EncodedString())
        try await mail.loadAccounts()
        if mail.accounts.isEmpty { try await mail.installSample() } else { mail.reload() }
        try await settle(mail)
        XCTAssertEqual(mail.accounts.map(\.id), ["work", "personal"])
        XCTAssertTrue(mail.isSample)
        return mail
    }

    private func until(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Timed out", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        try await until { !mail.fetching && (mail.selection == nil || !mail.messages.isEmpty) }
    }

    private func reply(to key: MailKey, in mail: Workspace) async throws -> EditorSession {
        mail.open(key, showMobile: true)
        try await settle(mail)
        MailCommand.reply.run(in: mail)
        try await until { !mail.working }
        return try XCTUnwrap(mail.editor)
    }

    private func write(_ text: String, in session: EditorSession) {
        session.draft.body = text
        session.draft.revision += 1
    }

    private func navigation(in controller: UIViewController?) -> MailNavigation? {
        if let stack = controller as? MailNavigation { return stack }
        for child in controller?.children ?? [] {
            if let stack = navigation(in: child) { return stack }
        }
        return nil
    }

    func testDemoPresentsAnIndependentInboxAndCleansUpOnDismissal() async throws {
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let original = Workspace()
        let window = UIWindow(windowScene: scene)
        let host = UIViewController()
        window.rootViewController = host
        window.isHidden = false
        defer { window.isHidden = true; window.rootViewController = nil }

        let temporary = FileManager.default.temporaryDirectory
        func demos() throws -> Set<String> {
            Set(try FileManager.default.contentsOfDirectory(atPath: temporary.path)
                .filter { $0.hasPrefix("SpokeDemo-") })
        }
        let existing = try demos()
        let cover = UIHostingController(rootView: DemoInbox().environment(original))
        cover.modalPresentationStyle = .fullScreen
        host.present(cover, animated: false)
        try await until { self.navigation(in: cover)?.viewIfLoaded?.window === window }
        XCTAssertEqual(try demos().subtracting(existing).count, 1)
        XCTAssertTrue(original.accounts.isEmpty)
        XCTAssertNil(original.engine)
        XCTAssertFalse(original.isDemo)
        host.dismiss(animated: false)
        try await until { host.presentedViewController == nil && (try? demos()) == existing }
    }

    func testDemoCannotConnectAnAccountOrReuseAnotherStore() async throws {
        let demo = try await DemoInboxSession.open()
        defer { Task { await demo.close() } }
        let mail = demo.mail
        try await settle(mail)
        let engine = try XCTUnwrap(mail.engine)
        XCTAssertTrue(mail.isDemo && mail.isSample)
        XCTAssertEqual(mail.accounts.map(\.id), ["work", "personal"])
        XCTAssertNil(mail.alerts)
        XCTAssertNil(mail.pairing)
        await mail.start()
        XCTAssertTrue(mail.engine === engine)
        for provider in [MailProvider.gmail, .graph, .imap, .pop3] {
            XCTAssertFalse(mail.access.offersSignIn(provider))
            mail.signIn(provider)
            XCTAssertNil(mail.sheet)
        }
        do {
            _ = try await mail.access.connect(.gmail, engine: engine)
            XCTFail("Demo accepted an account")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "unavailable")
        }
        let settings = MailServerSettings(provider: .imap, email: "casey@example.test", username: "casey",
                                          incomingHost: "imap.example.test", incomingPort: 993, smtpUsername: "casey",
                                          smtpHost: "smtp.example.test", smtpPort: 465, startTls: false)
        do {
            _ = try await mail.access.connect(settings, password: "example", engine: engine)
            XCTFail("Demo accepted a mail server")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "unavailable")
        }
        do {
            try await mail.remove(try XCTUnwrap(mail.accounts.first), discard: true)
            XCTFail("Demo removed an account")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "unavailable")
        }
        let marker = demo.directory.appendingPathComponent("existing")
        try Data([1]).write(to: marker)
        do {
            let other = try await MailEngine.openDemo(directory: demo.directory)
            await other.shutdown()
            XCTFail("Demo reopened an existing mail directory")
        } catch {
            XCTAssertEqual(try Data(contentsOf: marker), Data([1]))
        }
        await demo.close()
        XCTAssertNil(mail.engine)
        XCTAssertFalse(FileManager.default.fileExists(atPath: demo.directory.path))
    }

    func testDemoReplyMovesToSampleSentAndExitResetsMailAndSettings() async throws {
        let demo = try await DemoInboxSession.open()
        defer { Task { await demo.close() } }
        let mail = demo.mail
        try await settle(mail)
        let engine = try XCTUnwrap(mail.engine)
        let flag = UUID().uuidString
        mail.preferences.set(true, forKey: flag)
        XCTAssertNil(UserDefaults.standard.object(forKey: flag))
        XCTAssertTrue(mail.areInInbox([quote, weekend]))
        mail.perform(.archive, label: "Done", on: [weekend])
        try await settle(mail)
        XCTAssertFalse(mail.areInInbox([weekend]))
        MailCommand.undo.run(in: mail)
        try await settle(mail)
        XCTAssertTrue(mail.areInInbox([weekend]))
        let editor = try await reply(to: quote, in: mail)
        XCTAssertNil(editor.endpointWriter)
        XCTAssertNil(editor.pairedWriter)
        write("Demo reply for the print run.", in: editor)
        try await editor.queue(editor.draft, undoDelay: .five)
        let queued = try XCTUnwrap(editor.queuedItem)
        XCTAssertEqual(queued.accountId, quote.accountId)
        mail.didQueue(editor)
        try await Task.sleep(for: .seconds(max(0, queued.date.timeIntervalSinceNow) + 0.05))
        await mail.tick(allowRefresh: false)
        let request = MailRequest(op: "thread", accountId: quote.accountId, threadId: quote.threadId)
        let messages: [MailMessage] = try await engine.call(request)
        let sent = try XCTUnwrap(messages.first { $0.id == "sent-\(editor.id)" })
        XCTAssertEqual(sent.folder, "sent")
        XCTAssertTrue(sent.body.contains("Demo reply for the print run."))
        await demo.close()
        XCTAssertNil(mail.preferences.object(forKey: flag))
        XCTAssertFalse(FileManager.default.fileExists(atPath: demo.directory.path))

        let next = try await DemoInboxSession.open()
        defer { Task { await next.close() } }
        try await settle(next.mail)
        XCTAssertNotEqual(demo.directory, next.directory)
        let fresh: [MailMessage] = try await XCTUnwrap(next.mail.engine).call(request)
        XCTAssertFalse(fresh.contains { $0.id == sent.id })
        XCTAssertTrue(next.mail.areInInbox([quote, weekend]))
        await next.close()
    }

    func testReplyButtonFramesUseTheSameRowsForMeasurementAndPlacement() {
        let ideal = [CGSize(width: 120, height: 44), CGSize(width: 386.0 / 3, height: 48),
                     CGSize(width: 259.0 / 3, height: 44)]
        for width: CGFloat in [210, 240, 320, 346.5, 347, 390, 640] {
            let measured = ReplyActionLayout.frames(width: width, ideal: ideal) { _, _ in 60 }
            let placed = ReplyActionLayout.frames(width: measured.map(\.maxX).max(), ideal: ideal) { _, _ in 60 }
            XCTAssertEqual(placed, measured)
            XCTAssertEqual(placed.count, 3)
            for (index, frame) in placed.enumerated() {
                XCTAssertGreaterThanOrEqual(frame.height, 44)
                XCTAssertLessThanOrEqual(frame.maxX, width)
                XCTAssertFalse(placed.prefix(index).contains { $0.intersects(frame) })
            }
            if width >= 347 {
                XCTAssertEqual(placed.map(\.midY), [24, 24, 24])
            } else if width >= 240 {
                XCTAssertEqual(placed.map(\.midY), [30, 88, 88])
            } else {
                XCTAssertEqual(placed.map(\.minY), [0, 64, 128])
            }
        }
    }

    func testReaderActionsFitNarrowScreensAndReflowWithReplyAllAndLargerText() async throws {
        try await withInbox { mail, _ in
            mail.open(quote, showMobile: true)
            try await settle(mail)
            var row = try XCTUnwrap(mail.selectedRow)
            row.hasDraft = false
            let index = try XCTUnwrap(mail.messages.lastIndex { $0.folder != "drafts" })
            mail.messages[index].canReplyAll = false

            func controls(_ row: MailRow, _ size: DynamicTypeSize) -> some View {
                ReplyTools(row: row)
                    .padding(.horizontal, 14)
                    .environment(mail)
                    .environment(\.dynamicTypeSize, size)
            }
            let host = UIHostingController(rootView: controls(row, .large))
            @MainActor func height(_ width: CGFloat) -> CGFloat {
                let fit = host.sizeThatFits(in: CGSize(width: width, height: 4000))
                XCTAssertLessThanOrEqual(fit.width, width + 1)
                XCTAssertGreaterThanOrEqual(fit.height, 44 + 4 + 44)
                return fit.height
            }
            let pair = height(320)
            XCTAssertEqual(pair, height(640), accuracy: 1)
            let narrowPair = height(276)
            mail.messages[index].canReplyAll = true
            host.rootView = controls(row, .large)
            let wide = height(640)
            XCTAssertEqual(wide, pair, accuracy: 1)
            // At this width Reply and Forward fit together, but a group needs a second row.
            XCTAssertGreaterThanOrEqual(height(276), narrowPair + 44)
            XCTAssertGreaterThanOrEqual(height(320), height(390))
            row.hasDraft = true
            host.rootView = controls(row, .large)
            XCTAssertGreaterThan(height(320), wide)
            row.searchMatch = SearchMatch(messageId: "prior", at: row.at, folder: "inbox", earlier: true,
                                          field: .body, text: "quote", highlights: [])
            host.rootView = controls(row, .large)
            let folded = height(320)
            XCTAssertGreaterThanOrEqual(folded, wide + 44)
            XCTAssertLessThan(height(640), folded)
            host.rootView = controls(row, .accessibility5)
            XCTAssertGreaterThan(height(320), folded)
            XCTAssertGreaterThanOrEqual(height(320), height(390))
            XCTAssertGreaterThan(height(390), height(640))
            host.rootView = controls(row, .large)
            XCTAssertEqual(height(320), folded, accuracy: 1)

            // A long receiving address is also shown in full above the message.
            // It must not push the message offscreen from the fixed footer.
            let account = try XCTUnwrap(mail.accounts.firstIndex { $0.id == row.accountId })
            let domain = Array(repeating: String(repeating: "w", count: 50), count: 3).joined(separator: ".")
            let address = String(repeating: "m", count: 60) + "@" + domain + ".example"
            mail.accounts[account] = MailAccount(id: row.accountId, provider: .gmail, email: address, name: "",
                                                 aliases: [], signature: "", sample: false)
            let longAddress = UIHostingController(rootView: controls(row, .large))
            let narrow = CGSize(width: 320, height: 4000)
            XCTAssertEqual(longAddress.sizeThatFits(in: narrow).height, folded, accuracy: 1)
            longAddress.rootView = controls(row, .accessibility5)
            XCTAssertGreaterThan(longAddress.sizeThatFits(in: narrow).height, folded)
        }
    }

    func testPlainMessageSupportsSelectionAndDynamicTypeWithoutActivatingLinks() throws {
        let lines = "USD 650 👩‍💻\n" + String(repeating: "abc 123 https://example.invalid/\n", count: 24)
        var body = lines + "Last line"
        func textView(in root: UIView) -> UITextView? {
            if let found = root as? UITextView { return found }
            for subview in root.subviews {
                if let found = textView(in: subview) { return found }
            }
            return nil
        }

        let display = { (size: DynamicTypeSize) in
            MessageText(bodyText: body, runs: [])
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.dynamicTypeSize, size)
        }
        let host = UIHostingController(rootView: display(.large))
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let window = UIWindow(windowScene: scene)
        let container = UIViewController()
        window.rootViewController = container
        window.isHidden = false
        defer { window.isHidden = true; window.rootViewController = nil }
        container.addChild(host)
        container.view.addSubview(host.view)
        host.didMove(toParent: container)
        host.safeAreaRegions = []
        func measure(width: CGFloat) throws -> CGFloat {
            let fit = host.sizeThatFits(in: CGSize(width: width, height: 20_000))
            XCTAssertLessThanOrEqual(fit.width, width + 1)
            host.view.frame = CGRect(origin: .zero, size: fit)
            host.view.setNeedsLayout()
            host.view.layoutIfNeeded()
            let view = try XCTUnwrap(textView(in: host.view))
            XCTAssertEqual(view.text, body)
            XCTAssertFalse(view.isEditable)
            XCTAssertTrue(view.isSelectable)
            XCTAssertFalse(view.isScrollEnabled)
            XCTAssertTrue(view.dataDetectorTypes.isEmpty)
            let manager = view.layoutManager
            manager.ensureLayout(for: view.textContainer)
            let actual = manager.usedRect(for: view.textContainer)
            let glyphs = manager.glyphRange(for: view.textContainer)
            let content = body.trimmingCharacters(in: .newlines) as NSString
            let end = manager.glyphIndexForCharacter(at: content.length - 1)
            let last = manager.boundingRect(forGlyphRange: NSRange(location: end, length: 1), in: view.textContainer)
            let detail = "Host \(fit), view \(view.bounds), text \(actual), last \(last), proposed \(view.sizeThatFits(fit))"
            XCTAssertEqual(NSMaxRange(glyphs), manager.numberOfGlyphs, detail)
            XCTAssertGreaterThanOrEqual(view.bounds.height + 1, last.maxY, detail)
            XCTAssertGreaterThanOrEqual(fit.height + 1, last.maxY, detail)
            return fit.height
        }
        let wide = try measure(width: 400)
        let narrow = try measure(width: 224)
        XCTAssertGreaterThan(narrow, wide)
        host.rootView = display(.accessibility2)
        XCTAssertGreaterThan(try measure(width: 224), narrow)
        // A trailing newline can affect the suggested height. The last visible
        // glyph must fit in the actual, non-scrolling text view either way.
        body = lines
        host.rootView = display(.large)
        _ = try measure(width: 400)
        _ = try measure(width: 224)
    }

    func testConversationRowFitsACompactSelectionAndGrowsWithTextSize() {
        let account = MailAccount(id: "work", provider: .graph, email: "personal-mailbox@research.example",
                                  name: "Alex", aliases: [], signature: "", sample: false)
        let row = MailRow(accountId: account.id, threadId: "quote", sender: "Maya Patel and print team",
                          subject: "Revised quote for the print run", preview: "The new total is USD 650.",
                          at: 1_790_000_000, unread: true, starred: true, count: 120,
                          hasAttachments: true, category: "", reason: "", folder: "inbox", hasDraft: true)
        for width in [CGFloat(228), 360] {
            var sizes: [CGSize] = []
            for size in [DynamicTypeSize.large, .xxLarge, .accessibility3] {
                let label = ConversationLabel(row: row, account: account, previewLines: 1, accountLabel: account.email)
                    .environment(\.dynamicTypeSize, size)
                let host = UIHostingController(rootView: label)
                let fit = host.sizeThatFits(in: CGSize(width: width, height: 2400))
                XCTAssertLessThanOrEqual(fit.width, width + 1)
                XCTAssertGreaterThan(fit.height, 40)
                sizes.append(fit)
            }
            XCTAssertGreaterThan(sizes[1].height, sizes[0].height)
            XCTAssertGreaterThan(sizes[2].height, sizes[1].height)
        }
    }

    func testSendAndTimeMenuFitBesideMoreOnANarrowPhone() {
        for title in ["Send", "Schedule"] {
            for size in [DynamicTypeSize.large, .accessibility2] {
                for ready in [true, false] {
                    let button = MobileSendButton(title: title, hint: "", ready: ready, send: {}) {
                        Button("Change time") {}
                        Button("Schedule & Done") {}
                    }
                    .environment(\.dynamicTypeSize, size)
                    let host = UIHostingController(rootView: button)
                    // Leave 28 points for the bar insets, 44 for More and 8 for spacing.
                    let available = CGFloat(320 - 28 - 44 - 8)
                    let fit = host.sizeThatFits(in: CGSize(width: available, height: 120))
                    XCTAssertGreaterThanOrEqual(fit.height, 44)
                    XCTAssertGreaterThanOrEqual(fit.width, 89)
                    XCTAssertLessThanOrEqual(fit.width, available)
                }
            }
        }
    }

    private struct AccountSearch: View {
        @FocusState private var focused: Bool

        var body: some View {
            MobileInboxHeader(search: $focused, searchOpen: .constant(true))
        }
    }

    func testChangingTheSearchMailboxPreservesTextAndClearsUnrelatedSelections() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.search("800")
            try await settle(mail)
            let row = try XCTUnwrap(mail.rows.first)
            mail.marked = [row.id]
            mail.chooseSearchAccount("missing")
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.marked, [row.id])
            mail.chooseSearchAccount("work")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertEqual(mail.query, "800")
            XCTAssertTrue(mail.marked.isEmpty)
            XCTAssertTrue(mail.rows.contains { $0.id == quote })
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
            XCTAssertTrue(mail.onlineControls.isEmpty)
            mail.chooseSearchAccount(nil)
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.query, "800")
            mail.closeSearch()
            try await settle(mail)
            mail.chooseSearchAccount("personal")
            XCTAssertNil(mail.accountId)
        }
    }

    func testAccountSearchMovesCancelBelowTheFieldAtAccessibilitySizes() async throws {
        try await withInbox { mail, _ in
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            mail.search("from:maya@paper.example")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertFalse(mail.query.isEmpty) // The save button also occupies space.
            for width in [CGFloat(320), 375] {
                for size in [DynamicTypeSize.large, .xxLarge, .xxxLarge, .accessibility1, .accessibility5] {
                    let bar = AccountSearch().environment(mail).environment(\.dynamicTypeSize, size)
                    let host = UIHostingController(rootView: bar)
                    let fit = host.sizeThatFits(in: CGSize(width: width, height: 600))
                    XCTAssertLessThanOrEqual(fit.width, width + 1)
                    if size > .xxLarge {
                        XCTAssertGreaterThanOrEqual(fit.height, 50 + 44)
                    } else {
                        XCTAssertLessThan(fit.height, 50 + 44)
                    }
                }
            }
        }
    }

    func testMailboxAddressFitsOnANarrowPhoneAndTracksSearchIndependently() {
        let mail = Workspace()
        let address = "a.very.long.mailbox+personal@research-department.example"
        let work = MailAccount(id: "work", provider: .graph, email: address, name: "Alex",
                               aliases: [], signature: "", sample: false)
        mail.accounts = [work]
        XCTAssertEqual(mail.mailboxHeading, address)
        XCTAssertEqual(MobileAccountName(mail.displayedAccount(nil), in: mail).address, address)
        for size in [DynamicTypeSize.large, .xxLarge, .accessibility1, .accessibility5] {
            let bar = AccountSearch().environment(mail).environment(\.dynamicTypeSize, size)
            let fit = UIHostingController(rootView: bar).sizeThatFits(in: CGSize(width: 320, height: 800))
            XCTAssertLessThanOrEqual(fit.width, 321)
        }
        mail.accounts.append(MailAccount(id: "home", provider: .gmail, email: "alex@home.example", name: "Alex",
                                         aliases: [], signature: "", sample: false))
        XCTAssertEqual(mail.mailboxHeading, "All accounts")
        mail.accountId = "home"
        XCTAssertEqual(mail.mailboxHeading, "alex@home.example")
    }

    func testAccountChooserAnnouncesTheAddressOnceAndDistinguishesMatchingNames() {
        let mail = Workspace()
        func account(_ name: String, _ email: String, sample: Bool = false) -> MailAccount {
            MailAccount(id: sample ? "work" : email, provider: .gmail, email: email, name: name,
                        aliases: [], signature: "", sample: sample)
        }
        let work = account(" Alex \n", "alex@work.example")
        let home = account("Alex", "alex@home.example")
        mail.accounts = [work, home]
        XCTAssertEqual(MobileAccountName(nil, in: mail).spoken, "All accounts")
        XCTAssertEqual(MobileAccountName(work, in: mail).spoken, "Alex, alex@work.example, Gmail")
        XCTAssertEqual(MobileAccountName(home, in: mail).spoken, "Alex, alex@home.example, Gmail")
        for name in ["  ", " ALEX@work.example "] {
            let label = MobileAccountName(account(name, work.email), in: mail)
            XCTAssertEqual(label.title, work.email)
            XCTAssertNil(label.address)
            XCTAssertEqual(label.spoken, work.email + ", Gmail")
        }
        let sample = account("Alex", "demo@work.example", sample: true)
        mail.accounts = [sample, home]
        XCTAssertEqual(MobileAccountName(sample, in: mail).spoken, "Work · Sample, demo@work.example")
    }

    func testAccountChooserFitsTwoAccountsAndBoundsOverflowAtAccessibilitySizes() {
        let mail = Workspace()
        mail.accounts = [
            MailAccount(id: "work", provider: .graph, email: "alexandra.patel@research-department.example",
                        name: "Alexandra Patel", aliases: [], signature: "", sample: false),
            MailAccount(id: "home", provider: .gmail, email: "alexandra.patel@home.example",
                        name: "Alexandra Patel", aliases: [], signature: "", sample: false)
        ]
        let status = MailStatus(incomplete: true, offline: false, localAI: false, deviceModel: nil, pending: 0,
                                failed: 0, conflicts: [], retryAfter: nil, inboxCheckedAt: 1_780_000_000)
        mail.noteLastCheck(status, for: mail.accounts[0])
        mail.syncFailed(mail.accounts[0], MailFailure(code: "unauthorized"))
        mail.accountId = "home"
        for width in [CGFloat(320), 375] {
            // Also allow for a popover inset on both sides of the phone.
            for available in [width, width - 64] {
                for size in [DynamicTypeSize.large, .accessibility5] {
                    let rows = MobileAccountChoices { _ in XCTFail("Unexpected selection") }
                        .environment(mail).environment(\.dynamicTypeSize, size)
                    let chooser = MobileAccountChooser { _ in XCTFail("Unexpected selection") }
                        .environment(mail).environment(\.dynamicTypeSize, size)
                    let proposal = CGSize(width: available, height: 4000)
                    let host = UIHostingController(rootView: chooser)
                    let fit = host.sizeThatFits(in: proposal)
                    XCTAssertEqual(fit.width, min(available, 360), accuracy: 1)
                    let content = UIHostingController(rootView: rows)
                        .sizeThatFits(in: CGSize(width: fit.width, height: proposal.height))
                    XCTAssertLessThanOrEqual(content.width, fit.width + 1)
                    XCTAssertGreaterThanOrEqual(content.height, 3 * 44)
                    if size.isAccessibilitySize {
                        XCTAssertGreaterThan(content.height, 440)
                        XCTAssertEqual(fit.height, 440, accuracy: 1)
                        let short = host.sizeThatFits(in: CGSize(width: available, height: 220))
                        XCTAssertEqual(short.height, 220, accuracy: 1)
                    } else {
                        XCTAssertLessThan(fit.height, 440)
                        XCTAssertEqual(fit.height, content.height, accuracy: 1)
                    }
                }
            }
        }
    }

    func testPreviewKeepsAmountsTogetherWithoutChangingSourceTextOrOffsets() {
        let source = "🌿 Use USD 650, not GBP 800. Send PDF 2 and 42USD 10."
        let display = PreviewTypography.groupedAmounts(source)
        XCTAssertEqual(display, "🌿 Use USD\u{a0}650, not GBP\u{a0}800. Send PDF 2 and 42USD 10.")
        XCTAssertEqual(display.utf16.count, source.utf16.count)
        XCTAssertEqual((display as NSString).range(of: "800"), (source as NSString).range(of: "800"))
        XCTAssertTrue(source.contains("USD 650"))
    }

    func testShorterSearchStaysInTheMailboxAndExpiresOnEdit() async throws {
        try await withInbox { mail, _ in
            let original = "photo credit corrections"
            mail.navigate(.inbox, account: "work", search: original)
            try await settle(mail)
            XCTAssertNil(mail.shorterQuery)
            let related = try XCTUnwrap(MailSearchFlags(original).toggling(.related))
            mail.trySuggestedSearch(related)
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)
            let shorter = try XCTUnwrap(mail.shorterQuery)
            XCTAssertEqual(shorter, "photo credit")
            XCTAssertEqual(mail.emptyListTitle, "No matches for “photo credit corrections” on this device")
            mail.trySuggestedSearch(shorter)
            XCTAssertNil(mail.shorterQuery)
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertTrue(mail.rows.contains { $0.threadId == "credits" && $0.related != true })
            mail.search(related)
            try await settle(mail)
            XCTAssertEqual(mail.shorterQuery, shorter)
            mail.navigate(.inbox, account: "personal", search: related)
            XCTAssertNil(mail.shorterQuery)
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)
            XCTAssertNil(mail.shorterQuery)
        }
    }

    func testRelatedSearchOpensTheQuoteInTheReceivingMailbox() async throws {
        try await withInbox { mail, _ in
            mail.search("revised price")
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)
            XCTAssertTrue(mail.canTryRelated)
            let wider = try XCTUnwrap(MailSearchFlags(mail.query).toggling(.related))
            mail.search(wider)
            try await settle(mail)
            let row = try XCTUnwrap(mail.rows.first)
            XCTAssertEqual(row.id, quote)
            XCTAssertEqual(row.related, true)
            let labels = MailAccount.rowLabels(mail.accounts, selectedAccount: mail.accountId)
            XCTAssertEqual(labels[row.accountId], "Work")
            let editor = try await reply(to: row.id, in: mail)
            XCTAssertEqual(editor.draft.accountId, row.accountId)
            let original = try await editor.original()
            XCTAssertTrue(original.message.body.contains("USD 650"))
        }
    }

    func testEarlierSearchHitSurvivesDynamicTypeAndRepliesToTheLatestMessage() async throws {
        try await withInbox { mail, _ in
            mail.search("800")
            try await settle(mail)
            let row = try XCTUnwrap(mail.rows.first { $0.id == quote })
            let match = try XCTUnwrap(row.searchMatch)
            XCTAssertTrue(match.spoken.contains("USD 800"))
            let hidden = ConversationLabel(row: row, account: nil, previewLines: 0)
            XCTAssertNil(hidden.latestPreview)
            XCTAssertEqual(hidden.spokenMatch(match), match.spoken)
            XCTAssertFalse(hidden.spokenMatch(match).contains("USD 650"))
            let standard = ConversationLabel(row: row, account: nil, previewLines: 2)
            XCTAssertEqual(standard.latestPreview, row.preview)
            XCTAssertTrue(standard.spokenMatch(match).contains("USD 650"))
            XCTAssertTrue(standard.spokenMatch(match).contains("USD 800"))
            for size in [DynamicTypeSize.large, .accessibility3] {
                let view = ConversationLabel(row: row, account: nil, previewLines: 0)
                    .environment(\.dynamicTypeSize, size)
                let host = UIHostingController(rootView: view)
                let fit = host.sizeThatFits(in: CGSize(width: 245, height: 2400))
                XCTAssertLessThanOrEqual(fit.width, 246)
                XCTAssertGreaterThan(fit.height, 51)
            }
            let editor = try await reply(to: row.id, in: mail)
            XCTAssertEqual(match.earlierMessage(in: mail.messages, for: row.id), "q1")
            let original = try await editor.original()
            XCTAssertEqual(original.message.id, "q2")
            XCTAssertTrue(original.message.body.contains("USD 650"))
            let source = try XCTUnwrap(editor.replyTarget)
            XCTAssertEqual(source.key, quote)
            XCTAssertTrue(source.excerpt.contains("USD 650"))
            XCTAssertFalse(source.excerpt.contains("USD 800"))
            XCTAssertTrue(source.excerpt.hasPrefix("Hi Alex,\nA correction"))
            XCTAssertFalse(source.excerpt.contains("\n\n"))
            XCTAssertFalse(editor.draft.body.contains(source.excerpt))
            XCTAssertFalse(String(describing: source).contains("650"))
            XCTAssertEqual(editor.draft.accountId, "work")
        }
    }

    func testReplyUsesTheReceivingMailboxInAllAccounts() async throws {
        try await withInbox { mail, _ in
            XCTAssertNil(mail.accountId)
            for (key, sender, signature, other) in [
                (weekend, "alex@harbor.example", "Cheers,", "Northwind Studio"),
                (quote, "alex@northwind.example", "Northwind Studio", "Cheers,"),
            ] {
                let session = try await reply(to: key, in: mail)
                XCTAssertEqual(session.account.id, key.accountId)
                XCTAssertEqual(session.sender, sender)
                XCTAssertEqual(session.draft.accountId, key.accountId)
                XCTAssertEqual(session.draft.threadId, key.threadId)
                XCTAssertEqual(session.draft.to, "maya@paper.example")
                XCTAssertTrue(session.draft.body.contains(signature))
                XCTAssertFalse(session.draft.body.contains(other))
                session.finish(discard: false, in: mail)
                try await until { mail.editor == nil }
            }
            XCTAssertNil(mail.failure)
        }
    }

    func testOriginalFileLoadsOnlyWhenSelectedAndStaysOutOfTheReply() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let session = try await reply(to: quote, in: mail)
            let original = try await session.original().message
            let info = try XCTUnwrap(original.file(at: 0))
            XCTAssertEqual(info, mail.messages.last?.file(at: 0))
            XCTAssertTrue(original.attachments.allSatisfy { $0.data.isEmpty })
            var request = try original.attachmentRequest(at: 0)
            let file: ComposeAttachment = try await engine.call(request)
            let bytes = try XCTUnwrap(Data(base64Encoded: file.data))
            XCTAssertEqual(Int64(bytes.count), info.bytes)
            request.fileVersion = "replaced"
            do {
                let _: ComposeAttachment = try await engine.call(request)
                XCTFail("Saved a different file")
            } catch let error as MailFailure {
                XCTAssertEqual(error.code, "conflict")
            }
            XCTAssertTrue(session.draft.attachments.isEmpty)
        }
    }

    func testReplyReferencesStayOnTheReceivingAccountAndOutsideTheDraft() async throws {
        try await withInbox { mail, _ in
            let editor = try await reply(to: quote, in: mail)
            let saved = editor.draft
            let original = try await editor.original()
            let source = try XCTUnwrap(editor.replyTarget)
            XCTAssertTrue(source.excerpt.contains("Friday?"))
            XCTAssertEqual(source.earlier, 1)
            XCTAssertEqual(source.newer, 0)
            XCTAssertEqual(source.boundary, ReplyBoundary(original.message))
            XCTAssertTrue(source.matches(original.message))
            XCTAssertFalse(source.partial)
            let route = ReplyReading.earlier(source.boundary)
            let page = try await editor.conversation()
            XCTAssertEqual(page.messages.map(\.id), ["q2", "q1"])
            XCTAssertTrue(page.messages[0].body.contains("USD 650"))
            XCTAssertTrue(page.messages[1].body.contains("USD 800"))
            XCTAssertFalse(source.matches(page.messages[1]))
            XCTAssertTrue(source.excerpt.contains("Friday?\nMaya"))
            var position = ReplyPosition()
            position.start(page, earlierThan: route.earlierThan)
            XCTAssertEqual(position.visible, "q1")
            XCTAssertNil(position.before)
            let file = try XCTUnwrap(source.preview)
            XCTAssertEqual(file.name, "print-quote.txt")
            XCTAssertFalse(String(describing: file).contains("print-quote"))
            let text = try await editor.previewReceived(file)
            XCTAssertEqual(text.trimmingCharacters(in: .whitespacesAndNewlines), "400 copies — USD 650")
            for other in [
                ReceivedPreview(key: weekend, message: file.message, version: file.version, name: file.name),
                ReceivedPreview(key: file.key, message: "q1", version: file.version, name: file.name),
                ReceivedPreview(key: file.key, message: file.message, version: "changed", name: file.name)
            ] {
                do {
                    _ = try await editor.previewReceived(other)
                    XCTFail("Opened an attachment outside the verified reply")
                } catch let error as MailFailure {
                    XCTAssertEqual(error.code, "conflict")
                }
            }
            editor.observeReplyChanges(MailChange(keys: [weekend], version: 1, reset: false))
            XCTAssertEqual(editor.replyTarget, source)
            editor.observeReplyChanges(MailChange(keys: [quote], version: 2, reset: false, draftMarkersOnly: true))
            XCTAssertEqual(editor.replyTarget, source)
            editor.observeReplyChanges(MailChange(keys: [quote], version: 3, reset: false))
            XCTAssertNil(editor.replyTarget)
            do {
                _ = try await editor.previewReceived(file)
                XCTFail("An unverified reference offered a received file")
            } catch let error as MailFailure {
                XCTAssertEqual(error.code, "conflict")
            }
            _ = try await editor.original()
            XCTAssertEqual(editor.replyTarget, source)
            XCTAssertEqual(editor.draft, saved)
            for size in [DynamicTypeSize.large, .accessibility3] {
                let passage = ReplyExcerpt(target: source, open: {}, review: {}, availableHeight: 610)
                    .environment(editor)
                    .environment(\.dynamicTypeSize, size)
                let host = UIHostingController(rootView: passage)
                let fit = host.sizeThatFits(in: CGSize(width: 262, height: 3000))
                XCTAssertLessThanOrEqual(fit.width, 263)
                XCTAssertGreaterThan(fit.height, 88)
            }
        }
    }

    func testHistoryPagingAndReturningToTheDraftUseDifferentAnchors() async throws {
        try await withInbox { mail, _ in
            let editor = try await reply(to: quote, in: mail)
            let page = try await editor.conversation()
            let current = try XCTUnwrap(page.messages.first)
            let old = try XCTUnwrap(page.messages.last)
            var history = ReplyPosition()
            history.start(page, earlierThan: ReplyBoundary(old))
            XCTAssertNil(history.visible, "New mail arrived above the target. Start at the latest.")
            history.visible = old.id
            history.start(page, earlierThan: nil)
            XCTAssertEqual(history.visible, old.id, "Returning from the original should preserve the scroll position.")
            history.older(page)
            XCTAssertNil(history.before, "There is no further page.")

            let first = ReplyPage(messages: [current], more: true)
            history.older(first)
            XCTAssertNil(history.visible)
            XCTAssertEqual(history.before, ReplyBoundary(current))
            let second = try await editor.conversation(before: history.before)
            XCTAssertEqual(second.messages.map(\.id), [old.id])
            history.newer()
            XCTAssertEqual(history.visible, current.id)
            XCTAssertNil(history.before)
            history.visible = "retired"
            history.start(page, earlierThan: nil)
            XCTAssertNil(history.visible)
        }
    }

    func testSignatureColorFollowsEditsWithoutChangingTextOrSelection() {
        let body = "Hello 👋\n\n-- \nKind regards,\nAlex"
        let view = UITextView()
        view.font = .preferredFont(forTextStyle: .body)
        view.text = body
        let caret = NSRange(location: 2, length: 2)
        view.selectedRange = caret
        var edits: [String] = []
        let coordinator = BodyEditor.Coordinator(handle: BodyEditorHandle()) { edits.append($0) }
        coordinator.markSignature(in: view)
        let color: (Int) -> UIColor? = { view.textStorage.attribute(.foregroundColor, at: $0, effectiveRange: nil) as? UIColor }
        let split = (body as NSString).range(of: "-- ").location
        XCTAssertNotEqual(color(split - 1), BodySignature.color)
        XCTAssertEqual(color(split), BodySignature.color)
        XCTAssertEqual(view.text, body)
        XCTAssertEqual(view.selectedRange, caret)
        view.textStorage.replaceCharacters(in: NSRange(location: split, length: 2), with: "P.S.")
        coordinator.textViewDidChange(view)
        XCTAssertNotEqual(color(split + 5), BodySignature.color)
        XCTAssertEqual(edits, [body.replacingOccurrences(of: "--", with: "P.S.")])
        coordinator.apply(body, to: view)
        XCTAssertEqual(color(split), BodySignature.color)
        XCTAssertEqual(view.text, body)
        XCTAssertEqual(edits.count, 1)
    }

    func testOnlyTheLastLocallyCheckedEditCanReplaceAReply() async throws {
        try await withInbox { mail, _ in
            try await mail.setLocal(true, for: "work")
            let session = try await reply(to: quote, in: mail)
            let draft = session.draft
            let request = SuggestionRequest(draft: draft, threadVersion: "v1", action: .write, instruction: "")
            let input = SuggestionReviewInput(draft: draft, threadVersion: "v1")
            let stream = try await session.propose(request)
            var parts: DraftSplit?
            for try await value in stream {
                if case .split(let split) = value { parts = split }
            }
            let split = try XCTUnwrap(parts)
            let first = "Is EUR 650 or USD 800 due on Monday?"
            let warnings = try await session.recheckSuggestion(request.id, input, first)
            for term in ["EUR 650", "USD 800", "Monday"] {
                XCTAssertTrue(warnings.contains { $0.contains(term) })
            }
            let corrected = "Is USD 650 due on Friday?"
            let valid = try await session.recheckSuggestion(request.id, input, corrected)
            XCTAssertTrue(valid.isEmpty)
            do {
                try await session.checkSuggestion(request.id, draft, split.showing(first).body(.replaceMessage))
                XCTFail("No longer the checked edit")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
            try await session.checkSuggestion(request.id, draft, split.showing(corrected).body(.replaceMessage))
            XCTAssertEqual(session.draft, draft)
            XCTAssertEqual(session.sender, "alex@northwind.example")
            XCTAssertFalse(session.inOutbox)
            XCTAssertFalse(mail.enabledAI.contains("personal"))
        }
    }

    func testReviewConversationDoesNotReplaceAnOriginalOrChangeTheDraft() async throws {
        try await withInbox { mail, _ in
            let session = try await reply(to: quote, in: mail)
            let draft = session.draft
            let original = try await session.original()
            XCTAssertEqual(original.earlier, 1)
            let page = try await session.conversation()
            XCTAssertEqual(page.messages.map(\.id), ["q2", "q1"])
            XCTAssertFalse(page.more)
            XCTAssertEqual(page.messages.first, original.message)
            let earlier = try await session.conversation(before: ReplyBoundary(original.message))
            XCTAssertEqual(earlier.messages.map(\.id), ["q1"])
            XCTAssertEqual(session.draft, draft)
            XCTAssertEqual(session.sender, "alex@northwind.example")
            XCTAssertEqual(mail.selection, quote)
        }
    }

    func testSwitchingAccountsCancelsAnOpeningReply() async throws {
        try await withInbox { mail, _ in
            mail.open(quote, showMobile: true)
            try await settle(mail)
            MailCommand.reply.run(in: mail)
            XCTAssertTrue(mail.working)
            mail.navigate(.inbox, account: "personal")
            try await until { !mail.working }
            try await settle(mail)
            XCTAssertNil(mail.editor)
            XCTAssertNil(mail.pendingEditor)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertTrue(mail.rows.contains { $0.id == weekend })
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "personal" })

            let session = try await reply(to: weekend, in: mail)
            XCTAssertEqual(session.sender, "alex@harbor.example")
            XCTAssertNil(mail.failure)
        }
    }

    func testDelayedDoneCannotFileAnOpenReplyOrASelectionIncludingIt() async throws {
        try await withInbox { mail, _ in
            let session = try await reply(to: quote, in: mail)
            write("Keep this attached to the print run.", in: session)
            mail.perform(.archive, label: "Done", on: [quote])
            mail.perform(.archive, label: "Done", on: [weekend, quote])
            session.autosave(session.draft)
            try await until { session.status.save == .saved && !mail.fetching }
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertTrue(mail.areInInbox([quote, weekend]))
            XCTAssertEqual(mail.editor?.id, session.id)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertNil(mail.failure)
        }
    }

    func testBackgroundingKeepsTheLatestReplyAndArchiveAfterReopening() async throws {
        try await withInbox { mail, directory in
            let session = try await reply(to: quote, in: mail)
            write("First", in: session)
            session.autosave(session.draft)
            write("Please hold USD 650 until Friday.\n\nMerci, à bientôt", in: session)
            mail.perform(.archive, label: "Archived", on: [weekend])
            mail.finishEditingInBackground()
            try await until { session.status.save == .saved && mail.undo.count == 1 && !mail.fetching }
            await mail.engine?.shutdown()

            let reopened = try await launch(directory)
            XCTAssertFalse(reopened.rows.contains { $0.id == weekend })
            XCTAssertEqual(reopened.drafts.map(\.id), [session.id])
            XCTAssertTrue(reopened.outbox.isEmpty)
            let recovered = try await reply(to: quote, in: reopened)
            XCTAssertEqual(recovered.draft, session.draft)
            XCTAssertEqual(recovered.sender, "alex@northwind.example")
            XCTAssertEqual(recovered.status.save, .saved)
            XCTAssertNil(reopened.failure)
            await reopened.engine?.shutdown()
        }
    }

    func testBackgroundSaveWaitsForAttachmentAndRecoversFinalEditsAfterRestart() async throws {
        try await withInbox { mail, directory in
            let session = try await reply(to: quote, in: mail)
            let editor = DraftEditor(identity: DraftIdentity(session.draft),
                                     draft: Binding(get: { session.draft }, set: { session.draft = $0 }),
                                     autosave: session.autosave)
            let file = ComposeAttachment(name: "quote.txt", mime: "text/plain",
                                         data: Data("USD 650".utf8).base64EncodedString())
            let (files, loader) = AsyncStream<ComposeAttachment>.makeStream()
            defer { loader.finish() }
            let load: AttachmentImport.Loader = { _, _, _ in
                for await attachment in files { return attachment }
                throw CancellationError()
            }
            session.input.imports.start([directory.appendingPathComponent(file.name)], into: editor,
                                        limit: 1024, load: load, onFailure: { XCTFail($0) })

            // Only the background flush can save this revision while the file is pending.
            write("Merci, à bient", in: session)
            var outcome: EditingOutcome?
            let save = Task {
                outcome = await mail.finishEditing()
                XCTAssertFalse(session.input.imports.isLoading)
                XCTAssertEqual(session.status.save, .saved)
                XCTAssertEqual(session.draft.attachments, [file])
            }
            defer { save.cancel() }
            try await until { session.status.save == .saved || outcome != nil }
            XCTAssertNil(outcome)
            var expected = session.draft
            expected.body = "Merci, à bientôt"
            expected.cc = "proof@paper.example"
            expected.attachments = [file]
            expected.revision += 2
            editor.apply {
                $0.body += "ôt"
                $0.cc = expected.cc
            }
            loader.yield(file)
            try await until { outcome != nil }
            XCTAssertEqual(outcome, .finished)
            await mail.engine?.shutdown()

            let reopened = try await launch(directory)
            XCTAssertEqual(reopened.drafts.map(\.id), [session.id])
            XCTAssertTrue(reopened.outbox.isEmpty)
            // Adding Cc changes the recipients. Reply must review the saved
            // envelope before putting the draft back in the editor.
            reopened.open(quote, showMobile: true)
            try await settle(reopened)
            MailCommand.reply.run(in: reopened)
            try await until { !reopened.working }
            XCTAssertNil(reopened.editor)
            let review = try XCTUnwrap(reopened.replyReview)
            XCTAssertEqual(review.key, quote)
            XCTAssertTrue(review.draft.matchesWrite(expected))
            reopened.resolveReply(review, continueDraft: true)
            try await until { !reopened.working }
            let recovered = try XCTUnwrap(reopened.editor)
            XCTAssertNil(reopened.replyReview)
            XCTAssertTrue(recovered.draft.matchesWrite(expected))
            XCTAssertEqual(reopened.drafts.map(\.id), [session.id])
            XCTAssertTrue(reopened.outbox.isEmpty)
            XCTAssertNil(reopened.failure)
            await reopened.engine?.shutdown()
        }
    }

    func testOpenDraftReturnsToTheSavedReplyInTheSameConversation() async throws {
        try await withInbox { mail, _ in
            let session = try await reply(to: quote, in: mail)
            write("Please confirm the USD 650 quote.", in: session)
            session.finish(discard: false, in: mail)
            try await until { mail.editor == nil && mail.selectedRow?.hasDraft == true }
            XCTAssertTrue(mail.canOpenThreadDraft(quote))
            XCTAssertFalse(mail.canOpenThreadDraft(weekend))
            mail.openThreadDraft(quote)
            try await until { !mail.working }
            let recovered = try XCTUnwrap(mail.editor)
            XCTAssertEqual(recovered.draft, session.draft)
            XCTAssertEqual(recovered.sender, session.sender)
            XCTAssertNil(recovered.prepared)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.failure)
        }
    }

    func testAClosedReplyOpensFromDraftsAfterTheSheetIsDismissed() async throws {
        try await withInbox { mail, _ in
            let session = try await reply(to: quote, in: mail)
            write("Friday works.", in: session)
            session.finish(discard: false, in: mail)
            try await until { mail.editor == nil }

            mail.sheet = .drafts
            try await mail.loadSideLists()
            try await until { mail.drafts.contains { $0.id == session.id } }
            let row = try XCTUnwrap(mail.drafts.first { $0.id == session.id })
            XCTAssertEqual(row.accountId, "work")
            try await mail.present(row)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.editor)
            XCTAssertNotNil(mail.pendingEditor)

            mail.sheetDismissed()
            XCTAssertNil(mail.pendingEditor)
            XCTAssertEqual(mail.editor?.draft, session.draft)
            XCTAssertEqual(mail.editor?.sender, "alex@northwind.example")
            XCTAssertNil(mail.failure)
            let resumed = try XCTUnwrap(mail.editor)
            write("Thursday instead.", in: resumed)
            resumed.finish(discard: false, in: mail)
            try await until { mail.editor == nil }
            XCTAssertNil(mail.sheet)
            mail.restoreDraftList()
            XCTAssertEqual(mail.sheet, .drafts)
            XCTAssertEqual(mail.draftLocation?.key, row.key)
            try await mail.loadSideLists()
            let updated = try XCTUnwrap(mail.drafts.first { $0.key == row.key })
            XCTAssertEqual(updated.preview, "Thursday instead.")
            try await mail.present(updated)
            mail.sheetDismissed()
            let next = try XCTUnwrap(mail.editor)
            next.finish(discard: false, in: mail)
            try await until { mail.editor == nil }
            mail.navigate(.inbox, account: "personal")
            mail.restoreDraftList()
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.draftLocation)
            XCTAssertEqual(mail.accountId, "personal")
        }
    }

    func testArchiveReturnsToTheListAndRapidUndoStaysInItsAccount() async throws {
        try await withInbox { mail, _ in
            let keys = mail.rows.map(\.id)
            XCTAssertEqual(Array(keys.prefix(2)), [quote, weekend])
            mail.open(quote, showMobile: true)
            try await settle(mail)
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertNil(mail.selection)
            XCTAssertTrue(mail.messages.isEmpty)
            XCTAssertEqual(mail.rows.map(\.id), Array(keys.dropFirst()))

            for key in keys[1...2] { mail.perform(.archive, label: "Archived", on: [key]) }
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), Array(keys.dropFirst(2)))
            XCTAssertEqual(mail.undo.count, 2)

            mail.navigate(.inbox, account: "work")
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys.filter { $0.accountId == "work" })
            XCTAssertTrue(mail.undo.isEmpty)

            mail.navigate(.inbox, account: nil)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys.filter { $0 != weekend })
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testShareUsesTheCorrectionAndDownloadRequiresTheSameMessage() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            mail.open(quote, showMobile: true)
            try await settle(mail)
            let correction = try XCTUnwrap(mail.messages.last)
            let text = try XCTUnwrap(MailMessage.textForSharing(in: mail.messages, key: quote))
            XCTAssertEqual(text, correction.body)
            XCTAssertTrue(text.contains("USD 650"))
            XCTAssertFalse(text.contains("USD 800"))
            XCTAssertNil(MailMessage.textForSharing(in: mail.messages, key: weekend))
            XCTAssertEqual(correction.file(at: 0)?.bytes, 23)
            let preview: AttachmentPreview = try await engine.call(correction.attachmentRequest(at: 0, preview: true))
            XCTAssertEqual(preview.text, "400 copies — USD 650\n")
            let request = try correction.attachmentRequest(at: 0)
            let file: ComposeAttachment = try await engine.call(request)
            XCTAssertEqual(file.name, "print-quote.txt")
            XCTAssertEqual(Data(base64Encoded: file.data), Data("400 copies — USD 650\n".utf8))
            XCTAssertThrowsError(try correction.attachmentRequest(at: 1))
            var changed = request
            changed.accountId = weekend.accountId
            do {
                let _: ComposeAttachment = try await engine.call(changed)
                XCTFail("The personal mailbox returned the work attachment")
            } catch is MailFailure {}
        }
    }

    func testOpeningAConversationDoesNotInvalidateOtherSwipeActions() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.id == weekend })
            withObservationTracking {
                XCTAssertTrue(SwipeCommand.archive.available(row, in: mail))
                XCTAssertFalse(mail.marked.contains(row.id))
            } onChange: {
                XCTFail("An unrelated selection or a single swipe changed the row's controls")
            }
            mail.open(quote, showMobile: true)
            try await settle(mail)
            mail.leaveReader()
            let other = try XCTUnwrap(mail.rows.first { $0.id == quote })
            SwipeCommand.archive.run(other, in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == quote })
            XCTAssertTrue(mail.rows.contains { $0.id == weekend })
            XCTAssertEqual(mail.undo.count, 1)
        }
    }

    func testDelayedRowActionsDoNotIncludeANewReply() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.id == quote })
            var earlier = row
            earlier.at -= 1
            var fewer = row
            fewer.count -= 1
            var moved = row
            moved.inInbox = !row.isInInbox
            for stale in [earlier, fewer, moved] {
                for command in SwipeCommand.allCases {
                    command.run(stale, in: mail)
                    XCTAssertFalse(mail.hasPendingEdits, command.title)
                    XCTAssertNil(mail.snoozeRequest, command.title)
                }
            }
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.rows.first { $0.id == quote }, row)
        }
    }

    func testFileSwipeRechecksTheMailboxAndMembershipWhenItFinishes() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.id == quote })
            SwipeCommand.archive.run(row, in: mail)
            try await settle(mail)
            mail.navigate(.archive, account: quote.accountId)
            try await settle(mail)
            let done = try XCTUnwrap(mail.rows.first { $0.id == quote })
            XCTAssertFalse(done.isInInbox)
            SwipeCommand.archive.run(row, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            mail.navigate(.inbox, account: weekend.accountId)
            try await settle(mail)
            for command in SwipeCommand.allCases {
                command.run(command == .moveToInbox ? done : row, in: mail)
                XCTAssertFalse(mail.hasPendingEdits, command.title)
                XCTAssertNil(mail.snoozeRequest, command.title)
            }
            mail.navigate(.archive, account: quote.accountId)
            try await settle(mail)
            XCTAssertTrue(mail.rows.contains { $0.id == quote })
            SwipeCommand.moveToInbox.run(done, in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == quote })
            mail.navigate(.inbox, account: quote.accountId)
            try await settle(mail)
            XCTAssertTrue(mail.rows.contains { $0.id == quote })
            SwipeCommand.moveToInbox.run(done, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertNil(mail.failure)
        }
    }

    func testSwipeTargetsTheRowAndUndoRestoresIt() async throws {
        try await withInbox { mail, _ in
            let starting = mail.rows
            let target = try XCTUnwrap(starting.first { $0.id == weekend })
            mail.open(quote)
            try await settle(mail)
            SwipeCommand.read.run(target, in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.first { $0.id == weekend }?.unread, !target.unread)
            SwipeCommand.read.run(target, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertEqual(mail.rows.first { $0.id == quote }, starting.first { $0.id == quote })
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows, starting)
            SwipeCommand.star.run(target, in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows.first { $0.id == weekend }?.starred, !target.starred)
            SwipeCommand.star.run(target, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertEqual(mail.undo.count, 1)
            MailCommand.undo.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.rows, starting)
            SwipeCommand.snooze.run(target, in: mail)
            XCTAssertEqual(mail.snoozeKeys, [weekend])
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testScheduledReplyStillComesDueWhileViewingAnotherMailbox() async throws {
        try await withInbox { mail, _ in
            let initial = try await mail.dueForDelivery(at: .now)
            XCTAssertTrue(initial.isEmpty)
            let editor = try await reply(to: quote, in: mail)
            write("Please send the updated estimate.", in: editor)
            editor.draft.sendAt = Int64(Date().timeIntervalSince1970) + 3600
            try await editor.queue(editor.draft)
            let item = try XCTUnwrap(editor.queuedItem)
            mail.didQueue(editor)
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            try await mail.loadSideLists()
            XCTAssertTrue(mail.outbox.isEmpty)
            let early = try await mail.dueForDelivery(at: item.date.addingTimeInterval(-1))
            XCTAssertTrue(early.isEmpty)
            let due = try await mail.dueForDelivery(at: item.date)
            XCTAssertEqual(due, [quote.accountId])
            XCTAssertEqual(mail.accountId, "personal")
            XCTAssertTrue(mail.outbox.isEmpty)
        }
    }

    func testSeparateScheduleKeepsTheFooterChoiceAndNeverTurnsIntoAGroupOnUndo() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
            let initial = try await DeliveryTracking.status(engine, account: work)
            XCTAssertFalse(initial.pixel)
            XCTAssertTrue(initial.spokeFooter)
            let choice = try await DeliveryTracking.save(engine, account: work, draft: nil,
                                                         origin: nil, pixel: true, receipt: false,
                                                         spokeFooter: false, confirmed: true)
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: work.id, mode: .new), lane: .write)
            draft.to = "maya@paper.example, bo@paper.example"
            draft.subject = "Printer quotes"
            draft.body = "Could you confirm the estimate?"
            draft.sendAt = Int64(Date().timeIntervalSince1970) + 3600
            draft.revision += 1
            let editor = EditorSession(engine: engine, draft: draft, account: work, sender: work.email,
                                       existing: false, isNew: true)
            let separate = try XCTUnwrap(SeparateSend(draft, delivery: choice))
            let lines = separate.reviewLines(from: work.email)
            XCTAssertEqual(lines.first, "From: " + work.email)
            XCTAssertTrue(lines.contains { $0.contains("Each message gets its own image") })
            XCTAssertTrue(lines.contains("“Sent with Spoke” footer: off."))
            try await editor.queue(draft, intent: .sendSeparately, separate: separate)
            XCTAssertEqual(editor.queuedItem?.separateCount, 2)
            try await editor.cancel()
            XCTAssertTrue(editor.wasSeparate)
            let saved = try await DeliveryTracking.status(engine, account: work, draft: draft.id)
            XCTAssertEqual(saved, choice)
            do {
                try await editor.queue(editor.draft)
                XCTFail("Undo must not silently expose one recipient to another")
            } catch let failure as MailFailure {
                XCTAssertEqual(failure.code, "groupConfirmationRequired")
            }
            let remaining: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertTrue(remaining.isEmpty)
        }
    }

    func testUndoScheduledSendRecoversExactlyOneEditableDraft() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let editor = try await reply(to: quote, in: mail)
            write("Is paper included in the new estimate?", in: editor)
            editor.draft.sendAt = Int64(Date().timeIntervalSince1970) + 3600
            let snapshot = editor.draft
            try await editor.queue(snapshot)
            XCTAssertTrue(editor.inOutbox)
            let queued: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertEqual(queued.map(\.draftId), [editor.id])
            XCTAssertEqual(queued.first?.accountId, quote.accountId)
            XCTAssertEqual(queued.first?.due, snapshot.sendAt)
            try await editor.cancel()
            XCTAssertFalse(editor.inOutbox)
            XCTAssertFalse(editor.submitted)
            let remaining: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertTrue(remaining.isEmpty)
            let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: quote.accountId, draftId: editor.id))
            XCTAssertEqual(saved, snapshot)
            XCTAssertEqual(editor.draft, saved)
        }
    }

    func testNewMailCanPushTheOpenThreadPastAnEntirePage() async throws {
        let rows = (0..<180).map { n in
            MailRow(accountId: "work", threadId: "thread-\(n)", sender: "Maya", subject: "Proof",
                    preview: "", at: Int64(500 - n), unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        let window = MailWindow(accountId: "work", view: .inbox, query: "", visible: 60,
                                adding: nil, retaining: rows[124])
        let page = try await window.load { request in
            XCTAssertEqual(request.accountId, "work")
            let offset = try XCTUnwrap(request.offset)
            let count = try XCTUnwrap(request.limit)
            XCTAssertEqual(count, 60)
            XCTAssertTrue([0, 60, 120].contains(offset))
            return MailPage(rows: Array(rows[offset..<(offset + count)]), more: true,
                            incomplete: offset == 60, offline: offset == 120, version: 10)
        }
        XCTAssertEqual(page.rows, rows)
        XCTAssertTrue(page.incomplete && page.more && page.offline)

        let switched = MailWindow(accountId: "personal", view: .inbox, query: "", visible: 60,
                                  adding: nil, retaining: rows[124])
        _ = try await switched.load { request in
            XCTAssertEqual(request.accountId, "personal")
            XCTAssertEqual(request.offset, 0)
            let personal = rows.prefix(60).map { value in
                var row = value
                row.accountId = "personal"
                return row
            }
            return MailPage(rows: personal, more: true, incomplete: false, offline: false, version: 11)
        }
    }

    func testAnOpenRowSnapshotNeverOutlivesItsAccountOrSelection() async throws {
        try await withInbox { mail, _ in
            mail.open(quote, showMobile: true)
            try await settle(mail)
            let i = try XCTUnwrap(mail.rows.firstIndex { $0.id == quote })
            mail.rows[i].subject = "Updated proof"
            XCTAssertEqual(mail.selectedRow?.subject, "Updated proof")
            mail.navigate(.inbox, account: "personal")
            XCTAssertNil(mail.selectedRow)
            XCTAssertTrue(mail.messages.isEmpty)
            try await settle(mail)
            XCTAssertNil(mail.selectedRow)
            mail.open(weekend, showMobile: true)
            try await settle(mail)
            XCTAssertEqual(mail.selectedRow?.id, weekend)
        }
    }

    private struct CompactStack: View {
        let mail: Workspace
        var body: some View {
            MailStack(model: mail, split: false, reading: mail.mobileThread)
        }
    }

    func testSwitchingMailboxesBeforeTheNextLayoutReturnsToTheInbox() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let messages: [MailMessage] = try await engine.call(
                .init(op: "thread", accountId: quote.accountId, threadId: quote.threadId))
            let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
            let window = UIWindow(windowScene: scene)
            window.rootViewController = UIHostingController(rootView: CompactStack(mail: mail))
            window.isHidden = false
            defer { window.isHidden = true; window.rootViewController = nil }
            try await until { self.navigation(in: window.rootViewController)?.viewIfLoaded?.window === window }
            let stack = try XCTUnwrap(navigation(in: window.rootViewController))
            let inbox = try XCTUnwrap(stack.topViewController)

            @MainActor func finish() throws {
                let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: true))
                mail.finishThreadRead(.success(messages), for: quote, generation: generation)
                XCTAssertTrue(mail.mobileThread)
            }

            // Open and dismiss in one main-actor turn after initial presentation has settled.
            try finish()
            try await until { stack.viewControllers.count == 2 && stack.topViewController?.viewIfLoaded?.window === window }
            mail.leaveReader()
            try await until { stack.topViewController === inbox && stack.isNavigationBarHidden }
            window.layoutIfNeeded()
            try withTransaction(Transaction(animation: nil)) {
                try finish()
                mail.leaveReader()
            }
            window.layoutIfNeeded()
            try await until { stack.topViewController === inbox && stack.isNavigationBarHidden }

            try finish()
            mail.navigate(.inbox, account: "personal")
            XCTAssertFalse(mail.mobileThread)
            try await settle(mail)
            try await until { stack.topViewController === inbox && stack.isNavigationBarHidden }
            XCTAssertEqual(stack.viewControllers.count, 1)
            XCTAssertTrue(mail.rows.contains { $0.id == weekend })
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "personal" })
        }
    }

    func testBackReusesTheInboxAndOpeningAnotherMailboxUsesTheNewThread() async throws {
        try await withInbox { mail, _ in
            let navigation = MailNavigation(model: mail)
            let windowScene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
            let window = UIWindow(windowScene: windowScene)
            window.rootViewController = navigation
            window.isHidden = false
            defer { window.isHidden = true; window.rootViewController = nil }
            let inbox = try XCTUnwrap(navigation.topViewController)
            XCTAssertTrue(navigation.isNavigationBarHidden)
            mail.open(quote, showMobile: true)
            try await settle(mail)
            navigation.setReading(mail.mobileThread)
            try await until { !navigation.isNavigationBarHidden }
            let reader = try XCTUnwrap(navigation.topViewController)
            XCTAssertFalse(inbox === reader)
            XCTAssertEqual(navigation.viewControllers.count, 2)
            XCTAssertNotNil(reader.navigationItem.rightBarButtonItem)
            XCTAssertTrue(navigation.interactivePopGestureRecognizer?.isEnabled == true)
            navigation.popViewController(animated: false)
            try await until { !mail.mobileThread && navigation.isNavigationBarHidden }
            XCTAssertTrue(inbox === navigation.topViewController)
            XCTAssertTrue(mail.activeKeys.isEmpty)
            XCTAssertFalse(MailCommand.trash.available(in: mail))
            XCTAssertFalse(MailCommand.reply.available(in: mail))
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            mail.open(weekend, showMobile: true)
            try await settle(mail)
            navigation.setReading(mail.mobileThread)
            XCTAssertTrue(reader === navigation.topViewController)
            XCTAssertEqual(mail.selection, weekend)
            XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == "personal" })
            mail.navigate(.inbox, account: "work")
            navigation.setReading(mail.mobileThread)
            XCTAssertTrue(inbox === navigation.topViewController)
            XCTAssertFalse(mail.mobileThread)
        }
    }

    func testReadingTheNewReplyWinsOverAnOlderSearchHit() async throws {
        try await withInbox { mail, _ in
            mail.search("800")
            try await settle(mail)
            mail.open(quote, showMobile: true)
            try await settle(mail)
            let hit = try XCTUnwrap(mail.selectedRow?.searchMatch)
            let conversation = mail.messages
            XCTAssertEqual(conversation.map(\.id), ["q1", "q2"])
            mail.messages = Array(conversation.prefix(1))
            let history = ReaderHistory()
            @MainActor func destination() -> ReaderHistory.Arrival {
                history.destination(quote, visit: mail.selectionVersion,
                                    match: hit.earlierMessage(in: mail.messages, for: quote))
            }
            XCTAssertTrue(history.arrive(destination()))
            XCTAssertNil(history.current?.match)
            let ticket = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
            mail.finishThreadRead(.success(conversation), for: quote, generation: ticket)
            XCTAssertTrue(mail.hasNewMessage)
            XCTAssertFalse(MailCommand.reply.available(in: mail))
            history.readLatest(in: mail)
            XCTAssertEqual(hit.earlierMessage(in: mail.messages, for: quote), "q1")
            let revealed = destination()
            XCTAssertTrue(history.arrive(revealed))
            XCTAssertEqual(history.current?.latest, "q2")
            XCTAssertNil(history.current?.match)
            XCTAssertFalse(history.earlierOpen)
            XCTAssertTrue(history.expanded.isEmpty)
            XCTAssertFalse(history.arrive(destination()))
            XCTAssertTrue(MailCommand.reply.available(in: mail))

            // Returning from the results should find the older estimate again.
            mail.leaveReader()
            mail.open(quote, showMobile: true)
            try await settle(mail)
            XCTAssertTrue(history.arrive(destination()))
            XCTAssertEqual(history.expanded, ["q1"])
            XCTAssertNil(history.current?.latest)
            let returned = destination()
            XCTAssertTrue(history.compare(returned, latest: true))
            history.earlierOpen = false
            history.expanded.removeAll()
            XCTAssertTrue(history.compare(returned, latest: false))
            XCTAssertTrue(history.earlierOpen)
            XCTAssertEqual(history.expanded, ["q1"])
            XCTAssertFalse(history.compare(revealed, latest: false))
            XCTAssertEqual(mail.messages.last?.id, "q2")
            XCTAssertTrue(MailCommand.reply.available(in: mail))
        }
    }

    func testNewReplyLeavesReadingPositionAndCommandsBoundToTheVisibleMessage() async throws {
        try await withInbox { mail, _ in
            mail.open(quote, showMobile: true)
            try await settle(mail)
            let correction = mail.messages
            XCTAssertEqual(correction.map(\.id), ["q1", "q2"])
            mail.messages = Array(correction.prefix(1))
            for _ in 0..<2 {
                let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
                mail.finishThreadRead(.success(correction), for: quote, generation: generation)
                XCTAssertEqual(mail.messages.last?.id, "q1")
                XCTAssertTrue(mail.hasNewMessage)
                XCTAssertFalse(MailCommand.reply.available(in: mail))
                XCTAssertFalse(MailCommand.summarize.available(in: mail))
            }
            mail.revealLatest()
            XCTAssertEqual(mail.messages.last?.id, "q2")
            XCTAssertFalse(mail.hasNewMessage)
            XCTAssertTrue(MailCommand.reply.available(in: mail))

            mail.messages = Array(correction.prefix(1))
            let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
            mail.finishThreadRead(.success(correction), for: quote, generation: generation)
            XCTAssertTrue(mail.hasNewMessage)
            mail.leaveReader()
            mail.revealLatest()
            XCTAssertTrue(mail.messages.isEmpty)
            XCTAssertFalse(mail.hasNewMessage)
            XCTAssertFalse(MailCommand.trash.available(in: mail))
            MailCommand.next.run(in: mail)
            try await settle(mail)
            XCTAssertTrue(mail.mobileThread)
        }
    }

    func testAConversationMovedElsewhereReturnsToTheList() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            mail.open(quote, showMobile: true)
            try await settle(mail)
            XCTAssertTrue(mail.mobileThread)
            let result: MailReceipt = try await engine.call(
                MailRequest(op: "mutate", keys: [quote], action: .archive), lane: .write)
            XCTAssertEqual(result.changed, 1)
            mail.reload()
            try await settle(mail)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertNil(mail.selection)
            XCTAssertTrue(mail.messages.isEmpty)
            XCTAssertFalse(mail.rows.contains { $0.id == quote })
        }
    }

    func testEmptyFailedAndMismatchedReadsCanRetryBeforeAndAfterPresentation() async throws {
        try await withInbox { mail, _ in
            mail.open(weekend)
            try await settle(mail)
            let otherAccount = mail.messages
            XCTAssertFalse(otherAccount.isEmpty)
            let errors: [Result<[MailMessage], Error>] = [.success([]), .failure(MailFailure(code: "offline")), .success(otherAccount)]
            for wait in [false, true] {
                for response in errors {
                    mail.mobileThread = false
                    let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: true))
                    if wait { try await until { mail.mobileThread } }
                    mail.finishThreadRead(response, for: quote, generation: generation)
                    XCTAssertTrue(mail.mobileThread)
                    XCTAssertNotNil(mail.threadFailure)
                    XCTAssertTrue(mail.messages.isEmpty)
                    XCTAssertNil(mail.failure)
                }
            }
            mail.open(quote)
            try await settle(mail)
            XCTAssertNil(mail.threadFailure)
            XCTAssertEqual(mail.messages.last?.id, "q2")
            let stale = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
            let refresh = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
            mail.finishThreadRead(.success(otherAccount), for: quote, generation: stale)
            XCTAssertNil(mail.threadFailure)
            mail.finishThreadRead(.failure(MailFailure(code: "offline")), for: quote, generation: refresh)
            XCTAssertNotNil(mail.threadFailure)
            XCTAssertEqual(mail.messages.last?.id, "q2")
            mail.open(weekend)
            try await settle(mail)
            XCTAssertNil(mail.threadFailure)
            XCTAssertEqual(mail.messages, otherAccount)
        }
    }

    func testPendingReaderCannotReopenAfterLeavingOrSwitching() async throws {
        try await withInbox { mail, _ in
            mail.open(renewal, showMobile: true)
            XCTAssertEqual(TabletShortcut.resolve("\u{1b}", in: mail), .back)
            TabletShortcut.resolve("\u{1b}", in: mail)?.run(in: mail)
            try await settle(mail)
            try await Task.sleep(for: .milliseconds(35))
            XCTAssertFalse(mail.mobileThread)
            XCTAssertNil(mail.selection)
            XCTAssertTrue(mail.messages.isEmpty)
            XCTAssertNil(TabletShortcut.resolve("e", in: mail))

            mail.open(quote, showMobile: true)
            mail.mobileThread = false
            try await settle(mail)
            try await Task.sleep(for: .milliseconds(35))
            XCTAssertFalse(mail.mobileThread)
            mail.open(renewal, showMobile: true)
            mail.open(quote, showMobile: true)
            try await settle(mail)
            XCTAssertTrue(mail.mobileThread)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertTrue(mail.messages.allSatisfy { $0.threadId == quote.threadId && $0.accountId == quote.accountId })
            mail.mobileThread = false
            mail.open(renewal, showMobile: true)
            MailCommand.search.run(in: mail)
            try await settle(mail)
            try await Task.sleep(for: .milliseconds(35))
            XCTAssertFalse(mail.mobileThread)
        }
    }

    func testConversationIdentitySurvivesAnInsertedFirstRow() async throws {
        try await withInbox { mail, _ in
            let rows = mail.rows
            XCTAssertGreaterThan(rows.count, 2)
            let entries = InboxEntry.items(rows)
            XCTAssertEqual(entries.first?.id, .heading(try XCTUnwrap(rows.first).id))
            XCTAssertEqual(Set(entries.map(\.id)).count, entries.count)
            let conversations = entries.compactMap { item -> InboxEntry.ID? in
                guard case .conversation(let key) = item.id else { return nil }
                XCTAssertEqual(key, rows[item.index].id)
                return item.id
            }
            XCTAssertEqual(conversations, rows.map { .conversation($0.id) })
            let before = InboxEntry.items(Array(rows.dropFirst())).map(\.id)
            for key in conversations.dropFirst() {
                XCTAssertTrue(before.contains(key))
            }
        }
    }

    func testCancelSearchRestoresSplitReadingAndListPositionIndependently() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.open(quote)
            try await settle(mail)
            mail.firstVisible = renewal
            mail.search("Maya")
            try await settle(mail)
            mail.search("")
            try await settle(mail)
            XCTAssertEqual(mail.restoreScroll, renewal)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertFalse(mail.mobileThread)
        }
    }

    func testClosingAccountSearchReturnsToTheCombinedInboxAndItsPlace() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.showsSplitReader = true
            mail.open(quote)
            try await settle(mail)
            mail.firstVisible = renewal
            mail.search("Maya")
            try await settle(mail)
            mail.chooseSearchAccount("personal")
            try await settle(mail)
            mail.chooseSearchAccount("work")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            mail.closeSearch()
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(Set(mail.rows.map(\.accountId)), ["work", "personal"])
            XCTAssertEqual(mail.restoreScroll, renewal)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertFalse(mail.mobileThread)
        }
    }

    func testClosingSearchReturnsToTheNextConversationIfTheFirstVisibleOneWasFiled() async throws {
        try await withInbox { mail, _ in
            let engine = try XCTUnwrap(mail.engine)
            let first = try XCTUnwrap(mail.rows.dropFirst().first)
            let next = try XCTUnwrap(mail.rows.dropFirst(2).first)
            mail.trackVisibleRow(first.id, offset: -12)
            mail.search("spokeabsentmail")
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)
            try await engine.perform(.init(op: "mutate", keys: [first.id], action: .archive))
            mail.closeSearch()
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == first.id })
            XCTAssertEqual(mail.restoreScroll, next.id)
            XCTAssertEqual(mail.restoreOffset, 0)
            XCTAssertNil(mail.selection)
        }
    }

    func testChoosingAnAccountBeforeTypingKeepsTheOriginalReadingPosition() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.showsSplitReader = true
            mail.open(quote)
            try await settle(mail)
            mail.firstVisible = renewal
            mail.editingSearch = true
            mail.chooseSearchAccount("work")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertTrue(mail.query.isEmpty)
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
            mail.search("Maya")
            mail.search("")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertTrue(mail.onlineControls.isEmpty)
            mail.search("800")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            mail.search("")
            try await settle(mail)
            mail.closeSearch()
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.restoreScroll, renewal)
            XCTAssertEqual(mail.selection, quote)
        }
    }

    func testOnlyTheLeadingRowTracksItsOffsetFromTheInbox() {
        let inbox = CGRect(x: 0, y: 197, width: 390, height: 613)
        let clipped = CGRect(x: 0, y: 150, width: 390, height: 105)
        XCTAssertEqual(InboxPlacement.offset(row: clipped, list: inbox, first: false), -47)
        // The keyboard changes the available height before the first keystroke.
        var smaller = inbox
        smaller.size.height = 310
        XCTAssertEqual(InboxPlacement.offset(row: clipped, list: smaller, first: false), -47)
        let next = clipped.offsetBy(dx: 0, dy: clipped.height)
        XCTAssertNil(InboxPlacement.offset(row: next, list: inbox, first: false))
        XCTAssertEqual(InboxPlacement.offset(row: next, list: inbox, first: true), 0)
        XCTAssertNil(InboxPlacement.offset(row: clipped.offsetBy(dx: 0, dy: -58), list: inbox, first: true))
        XCTAssertNil(InboxPlacement.offset(row: clipped, list: .null, first: true))
    }

    private func inbox(in view: UIView) -> UIScrollView? {
        if let list = view as? UIScrollView, list.contentSize.height > list.bounds.height + 400 { return list }
        for child in view.subviews {
            if let list = inbox(in: child) { return list }
        }
        return nil
    }

    func testReturningFromSearchKeepsTheClippedRowAndRevealsUnreadMailOnDemand() async throws {
        try await withInbox { mail, _ in
            let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
            let window = UIWindow(windowScene: scene)
            let current = mail.rows
            let newest = try XCTUnwrap(current.first)
            mail.loading = false
            mail.rows = []
            mail.rows = Array(current.dropFirst())
            let host = UIHostingController(rootView: MailList().environment(mail).defaultAppStorage(mail.preferences))
            window.rootViewController = host
            window.isHidden = false
            defer { window.isHidden = true; window.rootViewController = nil }

            try await until { self.inbox(in: host.view) != nil }
            try await until { mail.firstVisible == mail.rows.first?.id }
            let list = try XCTUnwrap(self.inbox(in: host.view))
            list.setContentOffset(CGPoint(x: 0, y: 355), animated: false)
            try await until { mail.firstVisible != mail.rows.first?.id && mail.visibleOffset < -1 }
            let key = try XCTUnwrap(mail.firstVisible)
            let offset = mail.visibleOffset
            mail.search("renewal")
            try await settle(mail)
            try await until { mail.firstVisible == self.renewal }
            mail.closeSearch()
            try await settle(mail)
            try await until { mail.firstVisible == key && abs(mail.visibleOffset - offset) < 1 }
            XCTAssertTrue(mail.newMailAbove)
            mail.showNewMail()
            try await until { mail.firstVisible == newest.id && !mail.newMailAbove }
            XCTAssertEqual(mail.rows.first, newest)
            XCTAssertTrue(newest.unread)
            XCTAssertNil(mail.selection)

            list.setContentOffset(CGPoint(x: 0, y: 355), animated: false)
            try await until { mail.firstVisible != newest.id && mail.visibleOffset < -1 }
            let reading = try XCTUnwrap(mail.firstVisible)
            let clipped = mail.visibleOffset
            var second = newest
            second.threadId = "next"
            second.at += 60
            mail.rows.insert(second, at: 0)
            try await until {
                mail.restoreScroll == nil && mail.firstVisible == reading &&
                    abs(mail.visibleOffset - clipped) < 1 && list.contentOffset.y > 355
            }
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertNil(mail.selection)
        }
    }

    private func arrivalRows(_ mail: Workspace) throws -> [MailRow] {
        let original = try XCTUnwrap(mail.rows.first)
        return (0..<64).map { i in
            var row = original
            row.threadId = "new-mail-" + String(i)
            row.accountId = i < 40 ? "work" : "personal"
            row.at = 1000 - Int64(i)
            row.unread = true
            return row
        }
    }

    func testNewMailScrollsToBothScreensOfAnActualList() async throws {
        try await withInbox { mail, _ in
            let rows = try self.arrivalRows(mail)
            mail.loading = false
            mail.rows = []
            mail.rows = rows.filter { $0.id != rows[0].id && $0.id != rows[40].id }
            let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
            let window = UIWindow(windowScene: scene)
            let host = UIHostingController(rootView: MailList().environment(mail).defaultAppStorage(mail.preferences))
            window.rootViewController = host
            window.isHidden = false
            defer { window.isHidden = true; window.rootViewController = nil }

            try await until { self.inbox(in: host.view) != nil && mail.firstVisible == rows[1].id }
            let list = try XCTUnwrap(self.inbox(in: host.view))
            let scroll = InboxScroll()
            scroll.view = list
            list.setContentOffset(CGPoint(x: 0, y: list.contentSize.height - list.bounds.height), animated: false)
            try await until { rows.suffix(20).contains { $0.id == mail.firstVisible } && scroll.visibleRows > 1 }
            let reading = mail.firstVisible
            mail.rows = Array(rows.dropFirst())
            mail.rows = rows
            try await until { mail.restoreScroll == nil && mail.firstVisible == reading && mail.newMailAbove }
            mail.showNewMail(visibleRows: scroll.visibleRows)
            // The pinned date covers a sliver of the preceding row. Check the
            // whole message frame rather than the list's first realized cell.
            let collection = try XCTUnwrap(list as? UICollectionView)
            @MainActor func visible(_ index: Int) -> Bool {
                let path = IndexPath(item: index, section: 0)
                guard let cell = collection.cellForItem(at: path) else { return false }
                return list.bounds.inset(by: list.adjustedContentInset).contains(cell.convert(cell.bounds, to: list))
            }
            try await until { visible(40) && mail.restoreScroll == nil }
            XCTAssertFalse(visible(0))
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertNil(mail.selection)
            mail.showNewMail(visibleRows: scroll.visibleRows)
            try await until { visible(0) && mail.firstVisible == rows[0].id && !mail.newMailAbove }
            XCTAssertTrue(mail.rows[0].unread && mail.rows[40].unread)
            XCTAssertNil(mail.selection)
        }
    }

    func testNewMailVisitsDistantArrivalsWithoutOpeningEither() async throws {
        try await withInbox { mail, _ in
            let rows = try arrivalRows(mail)
            let reading = rows[60].id
            mail.rows = []
            mail.rows = rows.filter { $0.id != rows[0].id && $0.id != rows[40].id }
            mail.trackVisibleRow(reading, offset: -27)
            mail.rows = Array(rows.dropFirst())
            mail.rows = rows
            XCTAssertEqual(mail.restoreScroll, reading)
            XCTAssertEqual(mail.restoreOffset, -27)
            mail.restoreScroll = nil
            mail.showNewMail(visibleRows: 8)
            XCTAssertEqual(mail.restoreScroll, rows[40].id)
            mail.restoreScroll = nil
            mail.trackVisibleRow(rows[40].id, offset: 0)
            XCTAssertTrue(mail.newMailAbove)
            mail.showNewMail()
            XCTAssertEqual(mail.restoreScroll, rows[0].id)
            mail.restoreScroll = nil
            mail.trackVisibleRow(rows[0].id, offset: 0)
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertTrue(mail.rows[0].unread && mail.rows[40].unread)
            XCTAssertNil(mail.selection)
        }
    }

    func testScrollingPastAGmailHitBeforeHistoryArrivesKeepsItQuiet() async throws {
        try await withInbox { mail, _ in
            var head = try XCTUnwrap(mail.rows.first)
            head.at = 100
            head.folder = "inbox"
            var hit = head
            hit.threadId = "search-hit"
            hit.inboxCandidate = 7
            var anchor = head
            anchor.threadId = "reading"
            anchor.at = 60
            mail.rows = []
            mail.rows = [head, anchor]
            mail.trackVisibleRow(anchor.id, offset: 0, index: 1)
            mail.rows = [head, hit, anchor]
            XCTAssertFalse(mail.newMailAbove)
            mail.restoreScroll = nil
            mail.trackVisibleRow(hit.id, offset: 0, index: 1)
            mail.trackVisibleRow(anchor.id, offset: 0, index: 2)
            hit.inboxArrival = hit.inboxCandidate
            hit.inboxCandidate = nil
            mail.rows = [head, hit, anchor]
            XCTAssertFalse(mail.newMailAbove)
        }
    }

    func testSearchHitsMovingTheReadingRowDoNotAcknowledgeTheRestOfTheBatch() async throws {
        try await withInbox { mail, _ in
            var head = try XCTUnwrap(mail.rows.first)
            head.at = 100
            head.folder = "inbox"
            var reading = head
            reading.threadId = "reading"
            reading.at = 60
            var neighbor = reading
            neighbor.threadId = "neighbor"
            neighbor.at = 50
            var middle = head
            middle.threadId = "middle"
            middle.at = 80
            mail.rows = []
            mail.rows = [head, middle, reading, neighbor]
            mail.trackVisibleRow(reading.id, offset: -12, index: 2)
            reading.at = head.at
            reading.count += 1
            reading.inboxCandidate = 7
            var other = reading
            other.threadId = "other"
            mail.rows = [head, reading, other, middle, neighbor]
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertEqual(mail.restoreScroll, neighbor.id)
            mail.restoreScroll = nil
            mail.trackVisibleRow(neighbor.id, offset: 0, index: 4)
            other.inboxCandidate = nil
            other.inboxArrival = 7
            mail.rows = [head, reading, other, middle, neighbor]
            XCTAssertTrue(mail.newMailAbove)
            mail.showNewMail()
            XCTAssertEqual(mail.restoreScroll, other.id)
        }
    }

    func testJumpToNewMailUsesTheMailboxThatReceivedIt() async throws {
        try await withInbox { mail, _ in
            var head = try XCTUnwrap(mail.rows.first)
            head.accountId = "work"
            head.at = 120
            var message = head
            message.accountId = "personal"
            message.at = 105
            message.unread = true
            var previous = message
            previous.threadId = "last-seen"
            previous.at = 90
            var anchor = head
            anchor.at = 80
            anchor.threadId = "reading"
            mail.rows = []
            mail.rows = [head, previous, anchor]
            mail.trackVisibleRow(anchor.id, offset: -27)
            mail.rows = [head, message, previous, anchor]
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertEqual(mail.restoreScroll, anchor.id)
            XCTAssertEqual(mail.restoreOffset, -27)
            mail.restoreScroll = nil
            mail.showNewMail()
            XCTAssertEqual(mail.restoreScroll, message.id)
            mail.restoreScroll = nil
            mail.trackVisibleRow(message.id, offset: 0)
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertTrue(mail.rows[1].unread)
            XCTAssertNil(mail.selection)

            mail.trackVisibleRow(anchor.id, offset: -27)
            mail.rows.remove(at: 1)
            mail.rows.insert(message, at: 1)
            XCTAssertFalse(mail.newMailAbove, "Undo is not an arrival")
            mail.trackVisibleRow(head.id, offset: 0)
            message.at += 1
            mail.rows[1] = message
            XCTAssertFalse(mail.newMailAbove, "The new row is already in view")
        }
    }

    func testFirstMessageForAnUnseenAccountCanArriveBelowAnotherAccount() async throws {
        try await withInbox { mail, _ in
            var work = try XCTUnwrap(mail.rows.first)
            work.accountId = "work"
            work.at = 120
            var reading = work
            reading.threadId = "reading"
            reading.at = 80
            var personal = work
            personal.accountId = "personal"
            personal.at = 105
            mail.rows = []
            mail.rows = [work, reading]
            mail.trackVisibleRow(reading.id, offset: -8)
            mail.rows = [work, personal, reading]
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertEqual(mail.restoreScroll, reading.id)
            mail.showNewMail()
            XCTAssertEqual(mail.restoreScroll, personal.id)
        }
    }

    func testSentReplyPreservesTheReadingPositionWithoutAnAlert() async throws {
        try await withInbox { mail, _ in
            let inbox = mail.rows
            var sent = try XCTUnwrap(inbox.last)
            mail.trackVisibleRow(sent.id, offset: -40)
            sent.at = try XCTUnwrap(inbox.first?.at) + 60
            sent.count += 1
            sent.inInbox = true
            sent.folder = "sent"
            mail.rows = [sent] + inbox.dropLast()
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertEqual(mail.restoreScroll, inbox.dropLast().last?.id)
            XCTAssertNil(mail.selection)
        }
    }

    func testReplyInTheLeadingClippedThreadDoesNotAcknowledgeNewMail() async throws {
        try await withInbox { mail, _ in
            let inbox = mail.rows
            var updated = try XCTUnwrap(inbox.last)
            mail.trackVisibleRow(updated.id, offset: -40)
            updated.at = try XCTUnwrap(inbox.first?.at) + 60
            updated.count += 1
            mail.rows = [updated] + inbox.dropLast()
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertNotEqual(mail.restoreScroll, updated.id)
            XCTAssertNil(mail.selection)
        }
    }

    func testNewMailAboveASavedSearchReturnPreservesTheReadingPosition() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            let engine = try XCTUnwrap(mail.engine)
            try await engine.perform(.init(op: "saveSearch", accountId: "personal", query: "renewal", name: "Bills"))
            try await mail.loadSideLists()
            let search = try XCTUnwrap(mail.savedSearches.first { $0.name == "Bills" })
            let full = mail.rows
            let arrival = try XCTUnwrap(full.first)
            let anchor = try XCTUnwrap(full.last).id
            mail.rows = []
            mail.rows = Array(full.dropFirst())
            mail.trackVisibleRow(anchor, offset: -34)
            mail.openSavedSearch(search)
            try await settle(mail)
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertEqual(mail.accountId, "personal")
            mail.closeSearch()
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.restoreScroll, anchor)
            XCTAssertEqual(mail.restoreOffset, -34, accuracy: 0.001)
            XCTAssertTrue(mail.newMailAbove)
            mail.restoreScroll = nil
            mail.trackVisibleRow(anchor, offset: -34)
            mail.showNewMail()
            XCTAssertEqual(mail.restoreScroll, arrival.id)
            XCTAssertEqual(mail.restoreOffset, 0)
            mail.restoreScroll = nil
            mail.trackVisibleRow(arrival.id, offset: 0)
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertEqual(mail.rows.first, arrival)
            XCTAssertTrue(arrival.unread)
            XCTAssertNil(mail.selection)
        }
    }

    func testInboxRetainsTheVisibleRowUntilNewMailIsRevealed() async throws {
        try await withInbox { mail, _ in
            let anchor = try XCTUnwrap(mail.rows.last).id
            mail.trackVisibleRow(anchor, offset: -45)
            var incoming = try XCTUnwrap(mail.rows.first)
            mail.rows.removeFirst()
            mail.rows.insert(incoming, at: 0)
            XCTAssertFalse(mail.newMailAbove, "Undo must not count as an arrival")
            XCTAssertNil(mail.restoreScroll)
            incoming.threadId = "arrival"
            incoming.at += 1
            mail.rows.insert(incoming, at: 0)
            XCTAssertTrue(mail.newMailAbove)
            XCTAssertEqual(mail.restoreScroll, anchor)
            XCTAssertEqual(mail.restoreOffset, -45, accuracy: 0.001)
            mail.restoreScroll = nil
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            XCTAssertFalse(mail.newMailAbove)
            XCTAssertNil(mail.restoreScroll)
            XCTAssertNil(mail.selection)
        }
    }

    func testClosingSearchAtTopShowsTheNewInboxHead() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            let full = mail.rows
            let arrival = try XCTUnwrap(full.first)
            // The Inbox on screen predates the newest message in storage.
            mail.rows = []
            mail.rows = Array(full.dropFirst())
            mail.firstVisible = try XCTUnwrap(mail.rows.first).id
            mail.search("Maya")
            try await settle(mail)
            mail.chooseSearchAccount("personal")
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "personal")
            mail.closeSearch()
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.rows.first, arrival)
            XCTAssertNil(mail.restoreScroll, "The previous first conversation must not hide new mail.")
            XCTAssertNil(mail.selection)
        }
    }

    func testSavedSearchFromAllAccountsKeepsTheOriginalInboxAndScrollPosition() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.showsSplitReader = true
            let engine = try XCTUnwrap(mail.engine)
            try await engine.perform(.init(op: "saveSearch", accountId: "work", query: "800", name: "Quotes"))
            try await engine.perform(.init(op: "saveSearch", accountId: "personal", query: "renewal", name: "Quotes"))
            try await mail.loadSideLists()
            let work = try XCTUnwrap(mail.savedSearches.first { $0.accountId == "work" })
            XCTAssertEqual(Set(mail.savedSearches.map { mail.savedSearchTitle($0) }), ["Quotes · Work", "Quotes · Personal"])
            mail.open(quote)
            try await settle(mail)
            mail.firstVisible = renewal
            mail.sheet = .saved
            mail.openSavedSearch(work)
            try await settle(mail)
            XCTAssertNil(mail.sheet)
            XCTAssertEqual(mail.query, "800")
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertNil(mail.folderAccountId)
            try await mail.loadSideLists()
            XCTAssertEqual(Set(mail.savedSearches.map { mail.savedSearchTitle($0) }), ["Quotes · Work", "Quotes · Personal"])
            XCTAssertTrue(mail.rows.contains { $0.id == quote })
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })

            try await mail.saveSearch(name: "Offers", filter: "Maya", revision: mail.savedSearchRevision)
            XCTAssertEqual(mail.savedSearches.first { $0.name == "Offers" }?.accountIds, ["work"])
            mail.openSavedSearch(try XCTUnwrap(mail.savedSearches.first { $0.accountId == "personal" }))
            try await settle(mail)
            XCTAssertEqual(mail.query, "renewal")
            XCTAssertEqual(mail.accountId, "personal")
            XCTAssertEqual(mail.savedSearchScope, "All accounts")
            XCTAssertEqual(mail.searchScope, "Personal")
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "personal" })

            try await engine.perform(.init(op: "editSavedSearch", query: "is:unread", name: "Unread",
                                           accountIds: ["personal", "work"], remove: false))
            await mail.reloadSavedSearches()
            let all = try XCTUnwrap(mail.savedSearches.first { $0.name == "Unread" })
            XCTAssertEqual(Set(all.accountIds), ["work", "personal"])
            mail.openSavedSearch(all)
            try await settle(mail)
            XCTAssertEqual(mail.query, "is:unread")
            XCTAssertNil(mail.accountId)
            mail.closeSearch()
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.folder, .inbox)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertEqual(mail.restoreScroll, renewal)
        }
    }

    func testSavedSearchCanReloadWhenTheOutboxCountFails() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            try await mail.saveSearch(name: "Invoices", filter: "invoice", revision: mail.savedSearchRevision)
            mail.search("invoice")
            mail.chooseSearchAccount("work")
            try await settle(mail)
            try await mail.loadSideLists()
            let read = mail.readSavedSearches
            mail.readSavedSearches = { _, _ in throw MailFailure(code: "storage") }
            await mail.reloadSavedSearches()
            XCTAssertTrue(mail.savedSearchNeedsRefresh)
            mail.readSavedSearches = read
            var requested = false
            try await mail.loadSideLists(
                atLaunch: false, readOverview: { try await $0.call($1) }, readBadges: { _, _ in
                    requested = true
                    throw MailFailure(code: "storage")
                })
            XCTAssertTrue(requested)
            XCTAssertFalse(mail.savedSearchNeedsRefresh)
            XCTAssertEqual(Set(try XCTUnwrap(mail.savedSearches.first).accountIds), ["work", "personal"])
        }
    }

    func testSavedSearchKeepsKnownRowsWhenAnEditAndReadbackFail() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            let revision = mail.savedSearchRevision
            try await mail.saveSearch(name: "Invoices", filter: "invoice", revision: revision)
            let known = try XCTUnwrap(mail.savedSearches.first)
            let read = mail.readSavedSearches
            var writes = 0, reads = 0
            mail.writeSavedSearch = { _, _ in writes += 1; throw MailFailure(code: "storage") }
            mail.readSavedSearches = { _, _ in reads += 1; throw MailFailure(code: "storage") }
            do {
                try await mail.saveSearch(name: "Quotes", filter: "800", revision: revision)
                XCTFail("The write failed")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "storage") }
            XCTAssertEqual(writes, 1)
            XCTAssertEqual(reads, 1)
            XCTAssertEqual(mail.savedSearches, [known])
            XCTAssertTrue(mail.savedSearchNeedsRefresh)
            mail.openSavedSearch(known)
            XCTAssertTrue(mail.query.isEmpty)
            mail.readSavedSearches = read
            await mail.reloadSavedSearches()
            XCTAssertFalse(mail.savedSearchNeedsRefresh)
            XCTAssertEqual(mail.savedSearches, [known])
            XCTAssertEqual(writes, 1)
            mail.openSavedSearch(known)
            XCTAssertTrue(mail.query.isEmpty, "The row from the failed read is no longer current")
            mail.openSavedSearch(try XCTUnwrap(mail.savedSearches.first))
            try await settle(mail)
            XCTAssertEqual(mail.query, "invoice")
        }
    }

    func testSavedSearchRejectsMissingRepeatedAndPartialOwners() throws {
        func validate(_ owners: [[String]]) throws {
            let data = try JSONSerialization.data(withJSONObject: owners.map {
                ["name": "Invoices", "query": "invoice", "accountIds": $0] as [String: Any]
            })
            let rows = try JSONDecoder().decode([SavedSearch].self, from: data)
            try SavedSearch.validate(rows, allowed: ["a", "b", "c"])
        }
        XCTAssertNoThrow(try validate([["a"], ["b"]]))
        XCTAssertNoThrow(try validate([["a", "b", "c"]]))
        for owners in [[[]], [["a", "a"]], [["a"], ["a"]], [["a", "b"]], [["d"]], [["a", "b", "c"], ["a"]]] {
            XCTAssertThrowsError(try validate(owners))
        }
    }

    func testUndoRestoresOnlyMissingCopiesAfterAPartialRemoval() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            try await mail.saveSearch(name: "Invoices", filter: "invoice", revision: mail.savedSearchRevision)
            let shared = try XCTUnwrap(mail.savedSearches.first)
            let write = mail.writeSavedSearch
            mail.writeSavedSearch = { engine, request in
                XCTAssertEqual(Set(request.accountIds ?? []), ["work", "personal"])
                XCTAssertEqual(request.remove, true)
                try await engine.perform(.init(op: "editSavedSearch", query: request.query, name: request.name,
                                               accountIds: ["personal"], remove: true))
                throw MailFailure(code: "storage")
            }
            let undo = try? await mail.removeSavedSearch(shared)
            XCTAssertEqual(mail.savedSearches.map(\.accountIds), [["work"]])
            mail.writeSavedSearch = write
            let recovery = try XCTUnwrap(undo)
            XCTAssertEqual(recovery.result, .partial)
            try await mail.restoreSavedSearch(recovery)
            XCTAssertEqual(mail.savedSearches, [shared])
        }
    }

    func testRemovalWithLostConfirmationCanBeUndoneWithoutReplacingAnotherFilter() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            try await mail.saveSearch(name: "Invoices", filter: "invoice", revision: mail.savedSearchRevision)
            let shared = try XCTUnwrap(mail.savedSearches.first)
            let write = mail.writeSavedSearch
            let read = mail.readSavedSearches
            mail.writeSavedSearch = { engine, request in
                try await write(engine, request)
                throw MailFailure(code: "storage")
            }
            mail.readSavedSearches = { _, _ in throw MailFailure(code: "storage") }
            let undo = try await mail.removeSavedSearch(shared)
            XCTAssertEqual(undo.result, .unknown)
            XCTAssertTrue(mail.savedSearchNeedsRefresh)
            XCTAssertEqual(mail.savedSearches, [shared])
            mail.readSavedSearches = read
            mail.writeSavedSearch = write
            await mail.reloadSavedSearches()
            XCTAssertTrue(mail.savedSearches.isEmpty)
            let engine = try XCTUnwrap(mail.engine)
            try await engine.perform(.init(op: "saveSearch", accountId: "work", query: "new", name: shared.name))
            do {
                try await mail.restoreSavedSearch(undo)
                XCTFail("A newer filter should block Undo")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
            XCTAssertEqual(mail.savedSearches.map(\.query), ["new"])
            XCTAssertEqual(mail.savedSearches.map(\.accountIds), [["work"]])
        }
    }

    func testSavedSearchUndoUsesOnlyTheOriginalMailboxesAndRejectsStaleRows() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            let revision = mail.savedSearchRevision
            try await mail.saveSearch(name: "Invoices", filter: "invoice", revision: revision)
            let shared = try XCTUnwrap(mail.savedSearches.first)
            XCTAssertEqual(Set(shared.accountIds), ["work", "personal"])
            let undo = try await mail.removeSavedSearch(shared)
            XCTAssertTrue(mail.savedSearches.isEmpty)
            try await mail.restoreSavedSearch(undo)
            XCTAssertEqual(mail.savedSearches, [shared])
            mail.openSavedSearch(shared)
            XCTAssertTrue(mail.query.isEmpty)
            do {
                _ = try await mail.removeSavedSearch(shared)
                XCTFail("A removed row referred to a new copy")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
            let current = try XCTUnwrap(mail.savedSearches.first)
            let second = try await mail.removeSavedSearch(current)
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            do {
                try await mail.restoreSavedSearch(second)
                XCTFail("Restored into a different mailbox selection")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "wrongAccount") }
            do {
                try await mail.saveSearch(name: "New", filter: "800", revision: revision)
                XCTFail("An old form saved into the new account")
            } catch let failure as MailFailure { XCTAssertEqual(failure.code, "wrongAccount") }
            try await mail.loadSideLists()
            XCTAssertTrue(mail.savedSearches.isEmpty)
        }
    }

    func testFolderAndSavedSearchKeepTheMailboxChosenBeforeSearching() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.showsSplitReader = true
            mail.open(quote)
            try await settle(mail)
            mail.firstVisible = renewal
            mail.search("Maya")
            mail.chooseSearchAccount("work")
            try await mail.saveSearch(name: "Quotes", filter: "800", revision: mail.savedSearchRevision)
            mail.openSavedSearch(try XCTUnwrap(mail.savedSearches.first))
            try await settle(mail)
            XCTAssertNil(mail.folderAccountId)
            XCTAssertEqual(mail.query, "800")
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertEqual(mail.folder, .all)
            XCTAssertTrue(mail.rows.contains { $0.id == quote })
            mail.openFolder(.inbox)
            try await settle(mail)
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.selection, quote)
            XCTAssertEqual(mail.restoreScroll, renewal)
            XCTAssertTrue(mail.query.isEmpty)
            mail.navigate(.inbox, account: "personal")
            mail.search("Maya")
            mail.chooseSearchAccount("work")
            mail.openFolder(.sent)
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "personal")
            XCTAssertEqual(mail.folder, .sent)
            XCTAssertTrue(mail.query.isEmpty)
            for target in [Workspace.Screen.drafts, .outbox] {
                mail.search("Maya")
                mail.chooseSearchAccount("work")
                XCTAssertEqual(mail.folderAccountId, "personal")
                XCTAssertEqual(mail.accountId, "work")
                mail.openMailboxSheet(target)
                XCTAssertEqual(mail.sheet, target)
                XCTAssertEqual(mail.accountId, "personal")
                XCTAssertFalse(mail.filteringSearch)
                mail.sheet = nil
                try await settle(mail)
            }
        }
    }

    func testSearchingAllAccountsKeepsTheOriginalOutboxBadge() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            let engine = try XCTUnwrap(mail.engine)
            for account in ["personal", "work"] {
                var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account, mode: .new), lane: .write)
                draft.to = "desk@example.org"
                draft.body = "Check dates"
                draft.revision += 1
                let _: MailQueue = try await engine.call(.init(op: "queue", draft: draft), lane: .write)
            }
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            try await mail.loadSideLists()
            XCTAssertEqual(mail.folderBadges.outbox, 1)
            mail.search("Maya")
            mail.chooseSearchAccount(nil)
            try await settle(mail)
            try await mail.loadSideLists()
            XCTAssertNil(mail.accountId)
            XCTAssertEqual(mail.outbox.count, 2)
            XCTAssertEqual(mail.folderBadges.outbox, 1)
            mail.openMailboxSheet(.outbox)
            try await until { mail.outbox.count == 1 }
            XCTAssertEqual(mail.outbox.first?.accountId, "personal")
            XCTAssertEqual(mail.accountId, "personal")
        }
    }

    func testASeparateMailboxChoiceSupersedesTheTemporarySearchFilter() async throws {
        try await withInbox { mail, _ in
            mail.loading = false
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            mail.search("Maya")
            mail.chooseSearchAccount(nil)
            XCTAssertNil(mail.accountId)
            mail.closeSearch()
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "personal")
            mail.search("Maya")
            mail.chooseSearchAccount(nil)
            mail.navigate(.inbox, account: "work")
            mail.search("800")
            mail.closeSearch()
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
        }
    }

    func testCancelSearchWithoutAVisibleAnchorNeverScrollsToAClosedThread() async throws {
        try await withInbox { mail, _ in
            mail.open(renewal)
            try await settle(mail)
            mail.firstVisible = nil
            mail.search("Maya")
            try await settle(mail)
            mail.search("")
            try await settle(mail)
            XCTAssertNil(mail.restoreScroll)
            XCTAssertNil(mail.selection)
        }
    }

    func testUnreadInboxSkipsDoneAndSurvivesSearchUntilCleared() async throws {
        try await withInbox { mail, _ in
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            let expected = mail.rows.filter(\.unread).map(\.id)
            let archived = try XCTUnwrap(expected.first)
            mail.perform(.archive, label: "Done", on: [archived])
            try await settle(mail)
            MailCommand.unreadInbox.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.folder, .unreadInbox)
            XCTAssertEqual(mail.rows.map(\.id), Array(expected.dropFirst()))
            mail.search("is:unread")
            try await settle(mail)
            XCTAssertTrue(mail.rows.contains { $0.id == archived })
            mail.search("")
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), Array(expected.dropFirst()))
            MailCommand.inbox.run(in: mail)
            try await settle(mail)
            XCTAssertEqual(mail.accountId, "work")
            XCTAssertEqual(mail.folder, .inbox)
            XCTAssertTrue(mail.rows.contains { !$0.unread })
        }
    }

    func testCancelSearchReturnsToTheVisibleThreadUnlessTheMailboxChanged() async throws {
        try await withInbox { mail, _ in
            mail.firstVisible = renewal
            mail.search("Maya")
            try await settle(mail)
            mail.search("Maya Patel")
            try await settle(mail)
            mail.search("")
            try await settle(mail)
            XCTAssertEqual(mail.restoreScroll, renewal)
            XCTAssertNil(mail.selection)
            mail.firstVisible = weekend
            mail.search("registry")
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            XCTAssertNil(mail.restoreScroll)
            XCTAssertNil(mail.firstVisible)
            XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        }
    }

    func testImageVisitsFollowExplicitOpensEvenWithMarkAsReadOff() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.selectConversation(quote, besideList: false)
            try await settle(mail)
            XCTAssertTrue(mail.mobileThread)
            XCTAssertEqual(mail.imageVisit, quote)
            mail.leaveReader()
            XCTAssertNil(mail.imageVisit)

            mail.showsSplitReader = true
            mail.open(weekend)
            try await settle(mail)
            XCTAssertNil(mail.imageVisit, "Prefetching a split preview must not load remote images")
            mail.selectConversation(weekend, besideList: true)
            try await settle(mail)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertEqual(mail.imageVisit, weekend)
            mail.open(quote)
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testLeavingBeforeTheReaderAppearsCancelsTheImageVisit() async throws {
        try await withInbox { mail, _ in
            mail.selectConversation(quote, besideList: false)
            mail.leaveReader()
            mail.selectConversation(weekend, besideList: false)
            try await settle(mail)
            XCTAssertEqual(mail.imageVisit, weekend)
            XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == weekend.accountId })
            let stale = mail.imageScope(for: weekend)
            mail.leaveReader()
            mail.allowVisibleImages(in: stale)
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testSearchLeavesTheCompactReader() async throws {
        try await withInbox { mail, _ in
            mail.open(quote, showMobile: true)
            try await settle(mail)
            MailCommand.search.run(in: mail)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertTrue(mail.searchFocus)
            mail.search("filing renewal")
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), [renewal])
            XCTAssertNil(mail.selection)
            XCTAssertTrue(mail.messages.isEmpty)
        }
    }

    func testSwitchingAccountsReplacesASearchInProgress() async throws {
        try await withInbox { mail, _ in
            let keys = mail.rows.map(\.id)
            mail.search("filing renewal")
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            XCTAssertEqual(mail.query, "")
            XCTAssertEqual(mail.rows.map(\.id), keys.filter { $0.accountId == "work" })
            mail.search("filing renewal")
            try await settle(mail)
            XCTAssertTrue(mail.rows.isEmpty)

            mail.navigate(.inbox, account: nil)
            mail.search("quote")
            mail.search("filing renewal")
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), [renewal])
            mail.search("")
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertNil(mail.selection)
            XCTAssertNil(mail.failure)
        }
    }
}
#endif
