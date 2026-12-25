#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

/// Use the same views, asynchronous worker and encrypted Rust store as a
/// regular window, without loading a keychain or asking for an account.
@MainActor
final class InboxWindowTests: XCTestCase {
    private let secret = Data(repeating: 39, count: 32).base64EncodedString()

    private func ready(_ predicate: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let until = ContinuousClock.now.advanced(by: .seconds(30))
        while !predicate() {
            if ContinuousClock.now >= until {
                XCTFail("Timed out waiting for mail state", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(25))
        }
    }

    private func sample(_ directory: URL) async throws -> Workspace {
        let mail = Workspace()
        mail.engine = try await MailEngine.open(directory: directory, key: secret)
        try await mail.installSample()
        mail.loading = false
        try await ready { !mail.fetching && !mail.messages.isEmpty }
        return mail
    }

    func testSearchSelectionAndRecoverableDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        XCTAssertEqual(mail.rows.prefix(3).map(\.threadId), ["quote", "weekend", "launch"])
        XCTAssertEqual(mail.rows.count, 24)
        let quote = try XCTUnwrap(mail.selectedRow)
        XCTAssertFalse(mail.readerPresented)
        mail.readSelection()
        XCTAssertTrue(mail.readerPresented)
        mail.step(1)
        try await ready { mail.messages.last?.threadId == "weekend" }
        XCTAssertEqual(mail.currentAccount?.id, "personal")
        mail.perform(.archive, label: "Archived")
        try await ready { !mail.fetching && mail.rows.count == 23 }
        XCTAssertFalse(mail.readerPresented)
        XCTAssertEqual(mail.selectedRow?.threadId, "launch")
        mail.undoLast()
        try await ready { !mail.fetching && mail.rows.count == 24 }
        XCTAssertEqual(mail.selectedRow?.threadId, "weekend")
        mail.search("not a match")
        mail.search("filing renewal")
        try await ready { !mail.fetching && mail.rows.count == 1 }
        XCTAssertEqual(mail.selectedRow?.threadId, "renewal")
        mail.search("")
        try await ready { !mail.fetching && mail.rows.count == 24 }
        XCTAssertEqual(mail.selectedRow?.threadId, "weekend")
        mail.search("ceramics")
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertEqual(mail.selectedRow?.id, quote.id)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.sender, "alex@northwind.example")
        XCTAssertEqual(editor.draft.to, "maya@paper.example")
        editor.draft.body = "Did you include the delivery cost?"
        editor.draft.revision += 1
        try await editor.flush()
        await mail.engine?.shutdown()
        let reopened = try await MailEngine.open(directory: directory, key: secret)
        let recovered: ComposeDraft = try await reopened.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(recovered, editor.draft)
        await reopened.shutdown()
    }

    func testRapidSelectionAndSearchKeepTheLastMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let work = try XCTUnwrap(mail.rows.first { $0.accountId == "work" })
        let personal = try XCTUnwrap(mail.rows.first { $0.accountId == "personal" })
        for _ in 0..<12 {
            mail.open(work.id)
            mail.open(personal.id)
        }
        XCTAssertEqual(mail.selection, personal.id)
        try await ready { mail.messages.last?.threadId == personal.threadId }
        XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == "personal" })
        for word in ["filing", "filing renewal", "weekend", "filing renewal"] { mail.search(word) }
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && !mail.rows.isEmpty && !mail.messages.isEmpty }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == "work" })
        XCTAssertNil(mail.failure)
        await mail.engine?.shutdown()
    }

    func testUndoKeepsItsMailboxAndDoesNotChangeAnotherSelection() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = try XCTUnwrap(mail.selection)
        XCTAssertEqual(key.accountId, "work")
        mail.perform(.archive, label: "Archived")
        try await ready { !mail.fetching && mail.rows.count == 23 && mail.notice?.receipt != nil }
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching && mail.messages.first?.accountId == "personal" }
        XCTAssertNil(mail.notice)
        XCTAssertTrue(mail.undo.isEmpty)
        mail.undoLast(receipt)
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "work" }
        XCTAssertEqual(mail.undo, [receipt])
        XCTAssertFalse(mail.rows.contains { $0.id == key })
        mail.undoLast()
        try await ready { !mail.fetching && mail.undo.isEmpty && mail.selection == key && !mail.messages.isEmpty }
        XCTAssertEqual(mail.messages.first?.accountId, "work")
        await mail.engine?.shutdown()
    }

    func testForegroundSearchSurvivesAConcurrentChangeAndAccountSwitch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .star(true)), lane: .write)
        mail.search("filing renewal")
        try await mail.applyChanges()
        try await ready { !mail.fetching && mail.rows.count == 1 }
        XCTAssertEqual(mail.selectedRow?.threadId, "renewal")
        mail.search("ceramics")
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.messages.first?.accountId == "work" }
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertEqual(mail.selection, key)
        XCTAssertNil(mail.failure)
        await engine.shutdown()
    }

    func testPreparingOneMailboxAndPausingKeepsTheDraftUntouched() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = MailKey(accountId: "work", threadId: "launch")
        mail.open(key)
        try await ready { mail.messages.last?.threadId == key.threadId }
        XCTAssertTrue(mail.preparingMailboxes.isEmpty)
        try await mail.setLocal(true, for: "work")
        var rules = PredraftSettings(enabled: true, paused: false, dailyLimit: 1, excludedSenders: [])
        try await mail.updatePreparation(rules, for: "work")
        try await ready { mail.preparedReplies[key] != nil }
        XCTAssertEqual(Set(mail.preparedReplies.keys), [key])
        let proposal = try XCTUnwrap(mail.preparedReplies[key]?.proposalId)
        rules.paused = true
        try await mail.updatePreparation(rules, for: "work")
        XCTAssertTrue(mail.preparingMailboxes.isEmpty)
        XCTAssertTrue(mail.preparedReplies.isEmpty)
        let saved = try await mail.preparation(for: "work")
        XCTAssertEqual(saved, rules)
        rules.paused = false
        rules.excludedSenders = ["northwind.example"]
        try await mail.updatePreparation(rules, for: "work")
        await mail.preparationTask?.value
        XCTAssertNil(mail.preparedReplies[key])
        rules.excludedSenders = []
        try await mail.updatePreparation(rules, for: "work")
        try await ready { mail.preparedReplies[key]?.proposalId == proposal }
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        XCTAssertEqual(session.prepared?.proposalId, proposal)
        XCTAssertEqual(session.draft.to, "theo@northwind.example")
        XCTAssertEqual(session.sender, "alex@northwind.example")
        XCTAssertNotEqual(session.draft.body, session.prepared?.text)
        XCTAssertFalse(mail.enabledAI.contains("personal"))
        await mail.engine?.shutdown()
    }

    func testDeliveryPreferencesStayOnOneMailboxAndDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        let personal = try XCTUnwrap(mail.accounts.first(where: { $0.id == "personal" }))
        let root = "https://images.example.org"
        let before = try await DeliveryTracking.status(engine, account: work)
        XCTAssertFalse(before.pixel || before.receipt)
        do {
            _ = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: root,
                                                pixel: true, receipt: false, confirmed: false)
            XCTFail("Settings require approval")
        } catch let error as MailFailure { XCTAssertEqual(error.code, "denied") }
        let settings = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: root,
                                                      pixel: true, receipt: false, confirmed: true)
        XCTAssertTrue(settings.pixel && settings.sample)
        let other = try await DeliveryTracking.status(engine, account: personal)
        XCTAssertNil(other.origin)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        let choice = try await DeliveryTracking.save(engine, account: work, draft: editor.id, origin: root,
                                                    pixel: false, receipt: true, confirmed: false)
        XCTAssertTrue(choice.receipt && !choice.pixel)
        try await editor.flush()
        let restored = try await DeliveryTracking.status(engine, account: work, draft: editor.id)
        XCTAssertEqual(restored, choice)
        let baseline = try await DeliveryTracking.status(engine, account: work)
        XCTAssertEqual(baseline, settings)
        let history = try await DeliveryTracking.events(engine, account: work)
        XCTAssertTrue(history.isEmpty)
        let disconnected = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: nil,
                                                           pixel: false, receipt: true, confirmed: true)
        XCTAssertNil(disconnected.origin)
        XCTAssertTrue(disconnected.receipt)
        let receiptOnly = try await DeliveryTracking.save(engine, account: work, draft: editor.id, origin: nil,
                                                          pixel: false, receipt: true, confirmed: false)
        XCTAssertEqual(disconnected, receiptOnly)
        await engine.shutdown()
    }

    func testLocalLabelsAndInboxHistoryAreBoundToWork() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        let rule = LocalRule(label: "Studio", enabled: true, domain: "paper.example")
        try await engine.extensionPerform(Labels.Request(accountId: work.id, action: .save, rule: rule))
        let result: Labels.Index = try await engine.extensionCall(Labels.Request(accountId: work.id, action: .list))
        XCTAssertEqual(result.rules.first?.label, "Studio")
        let preview: Labels.Preview = try await engine.extensionCall(Labels.Request(accountId: work.id, action: .preview, rule: rule))
        XCTAssertTrue(preview.matches.contains(where: { $0.messageId == "q2" }))
        let applied: Labels.Applied = try await engine.extensionCall(
            Labels.Request(accountId: work.id, action: .apply, rule: rule, messageIds: ["q2"]), lane: .write)
        XCTAssertEqual(applied.count, 1)
        let hits: MailPage = try await engine.call(.init(op: "list", view: .all, query: "label:Studio"))
        XCTAssertEqual(hits.rows.map(\.id), [MailKey(accountId: "work", threadId: "quote")])
        try await engine.extensionPerform(Labels.Request(accountId: work.id, action: .undo, receipt: applied.receipt))
        let isEmpty: MailPage = try await engine.call(.init(op: "list", view: .all, query: "label:Studio"))
        XCTAssertTrue(isEmpty.rows.isEmpty)
        let before = try await InboxHistory.fetch(engine, accountId: work.id)
        let workKeys = mail.rows.filter { $0.accountId == work.id }.map(\.id)
        XCTAssertEqual(workKeys.count, before.inboxCount)
        let receipt: MailReceipt = try await engine.call(.init(op: "mutate", keys: workKeys, action: .archive), lane: .write)
        let after = try await InboxHistory.fetch(engine, accountId: work.id)
        let personal = try await InboxHistory.fetch(engine, accountId: "personal")
        XCTAssertTrue(after.complete && after.today && after.milestones.first?.earned == true)
        XCTAssertEqual(personal.days, 0)
        try await engine.perform(.init(op: "undo", receipt: receipt.receipt))
        let restored = try await InboxHistory.fetch(engine, accountId: work.id)
        XCTAssertEqual(restored.days, 0)
        XCTAssertEqual(restored.inboxCount, before.inboxCount)
        await engine.shutdown()
    }

    func testOnDeviceReviewUsesTheCorrectionAndNeverMutatesTheDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        try await mail.allowDevice(true, for: "work")
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        let original = session.draft
        let writer = DeviceWriting(engine: engine, account: "work", model: DeviceModel(check: { nil }) { input, emit in
            XCTAssertTrue(input.prompt.contains("650"))
            XCTAssertFalse(input.prompt.contains("alex@harbor.example"))
            try emit("Does")
            try emit("Does USD 650 include shipping?")
        })
        let request = SuggestionRequest(draft: original, threadVersion: nil, action: .write, instruction: "Ask about shipping")
        let stream = try writer.propose(request) { session.draft }
        var reviewed = ""
        var sources = [SuggestionSource]()
        for try await event in stream {
            if case let .reviewText(text) = event { reviewed = text }
            if case let .source(source) = event { sources.append(source) }
        }
        let correction = try XCTUnwrap(sources.first { $0.messageId == request.id.uuidString + "/q2" })
        let shown = try XCTUnwrap(writer.source(correction, for: original))
        XCTAssertTrue(shown.excerpt.contains("650"))
        XCTAssertFalse(shown.excerpt.contains("alex@harbor.example"))
        XCTAssertTrue(reviewed.contains("650"))
        XCTAssertEqual(original, session.draft)
        try await writer.check(request.id, snapshot: original, reviewed: MessageBody(original.body).replacingMessage(with: reviewed))
        XCTAssertNil(writer.source(correction, for: original))
        XCTAssertEqual(original, session.draft)
        XCTAssertTrue(mail.outbox.isEmpty)
        try await mail.allowDevice(false, for: "work")
        await engine.shutdown()
    }

    func testPaletteFieldAcceptsArrowsAndKeepsEditingLocal() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let original = mail.selection
        mail.sheet = .commands
        let content = NSHostingView(rootView: Palette().environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 510, height: 448),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderBack(nil)
        defer { window.close() }
        func locate(_ view: NSView) -> PaletteInput.Field? {
            if let field = view as? PaletteInput.Field { return field }
            for child in view.subviews {
                if let field = locate(child) { return field }
            }
            return nil
        }
        try await ready { locate(content)?.currentEditor() != nil }
        let field = try XCTUnwrap(locate(content))
        let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
        let handler = try XCTUnwrap(field.delegate as? PaletteInput.Coordinator)
        XCTAssertFalse(handler.control(field, textView: editor, doCommandBy: #selector(NSResponder.moveLeft(_:))))
        editor.doCommand(by: #selector(NSResponder.moveDown(_:)))
        editor.doCommand(by: #selector(NSResponder.moveDown(_:)))
        editor.doCommand(by: #selector(NSResponder.moveUp(_:)))
        XCTAssertEqual(mail.selection, original)
        editor.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        try await ready { mail.editor != nil || mail.sheet != nil }
        XCTAssertNil(mail.sheet)
        let reply = try XCTUnwrap(mail.editor)
        XCTAssertEqual(reply.draft.threadId, original?.threadId)
        XCTAssertEqual(reply.draft.accountId, original?.accountId)
    }

    func testNativeInboxAndReader() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let controller = NSHostingController(rootView: RootView().environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                              styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.contentViewController = controller
        window.setContentSize(NSSize(width: 1216, height: 772))
        window.center()
        window.orderBack(nil)
        defer { window.close() }
        for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            window.appearance = NSAppearance(named: appearance)
            mail.readerPresented = false
            try await record(window, "inbox-\(name)")
            mail.readSelection()
            try await record(window, "thread-\(name)")
        }
        // Capture real native content at its natural size, without opening
        // another app or borrowing the user's selection.
        mail.readerPresented = false
        window.appearance = NSAppearance(named: .aqua)
        mail.sheet = .commands
        try await record(window, "commands")
        mail.sheet = nil
        window.contentViewController = nil
        // Standalone captures of sheets should not acquire window controls.
        window.styleMask = [.borderless, .resizable]
        let firstLaunch = Workspace()
        firstLaunch.engine = mail.engine
        try await capture(ConnectionPane().environment(firstLaunch).tint(ComposerStyle.accent)
            .background(ComposerStyle.surface), window, "connect", 510, 540)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        try await capture(AutoLabels(account: work).environment(mail), window, "labels", 510, 550)
        try await capture(AchievementSettings(account: work).environment(mail), window, "achievements", 510, 590)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        session.draft.body = MessageBody(session.draft.body).replacingMessage(with: "Hi Maya,\n\nCould you hold the USD 650 quote until Friday afternoon?")
        session.draft.revision += 1
        try await session.flush()
        try await capture(DeliveryOptionsSheet(engine: session.engine, account: work).environment(mail), window, "delivery-options", 510, 550)
        try await capture(ComposeHost(session: session).environment(mail), window, "composer", 860, 590)
        window.appearance = NSAppearance(named: .darkAqua)
        try await capture(ComposeHost(session: session).environment(mail), window, "composer-dark", 660, 550)
        await mail.engine?.shutdown()
    }

    private func capture<V: View>(_ content: V, _ window: NSWindow, _ name: String, _ width: CGFloat, _ height: CGFloat) async throws {
        window.contentViewController = NSHostingController(rootView: content)
        window.setContentSize(NSSize(width: width, height: height))
        try await record(window, name)
    }

    private func record(_ window: NSWindow, _ name: String) async throws {
        try await Task.sleep(for: .milliseconds(280))
        let view = try XCTUnwrap(window.contentView?.superview)
        view.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let image = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: image)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 18_000)
        let output = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("target/mail-snapshots", isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        try png.write(to: output.appendingPathComponent("macos-\(name).png"), options: .atomic)
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
#endif
