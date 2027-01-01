#if os(macOS)
import SwiftUI
import XCTest
@testable import Spoke

private typealias Action = Handoff.Command.Action
private typealias JSON = [String: Any]

/// Answers like the Rust library and plays the user's session. It opens no channel and starts no
/// program. Only the sample mail and the drafts are in a real store.
@MainActor
private final class Desk {
    let engine: MailEngine
    var enabled = true
    var phase = "idle"
    var read = false
    /// The messages that may be shared, out of q1 and q2.
    var messages = ["q1", "q2"]
    var connector: URL? = URL(fileURLWithPath: "/Applications/Spoke.app/Contents/MacOS/spoke-handoff")
    /// What to refuse an action with, instead of doing it.
    var refusals: [Action: String] = [:]
    /// Replaces parts of an answer.
    var changes: [Action: JSON] = [:]
    /// Happens after the library did its part, while the answer is on its way.
    var during: [Action: @MainActor () async throws -> Void] = [:]

    private(set) var commands: [Handoff.Command] = []
    private(set) var copied: [String] = []
    private(set) var pauses: [Duration] = []
    /// Activities that still hold off App Nap.
    private(set) var awake = 0
    private var previews: Int64 = 0
    private var shown, approved: ComposeDraft?
    private var returned = ""

    init(engine: MailEngine) { self.engine = engine }

    var actions: [Action] { commands.map(\.action) }
    /// Whether a session could read the text or return some.
    var isOpen: Bool { ["waiting", "read"].contains(phase) }

    func sessionReads() { (phase, read) = ("read", true) }
    func sessionReturns(_ text: String) { (phase, read, returned) = ("proposed", true, text) }

    func host() -> HandoffHost {
        HandoffHost(
            setup: { try await self.answer($0) }, status: { try await self.answer($0) },
            preview: { try await self.answer($0) }, take: { try await self.answer($0) }, check: { try await self.answer($0) },
            thread: { try await self.engine.call(.init(op: "thread", accountId: $0.accountId, threadId: $0.threadId)) },
            connector: { self.connector },
            copy: { self.copied.append($0); return true },
            sleep: { self.pauses.append($0); try await Task.sleep(for: .milliseconds(3)) },
            stayAwake: { self.awake += 1; return { self.awake -= 1 } })
    }

    func saved(_ id: String) async throws -> ComposeDraft {
        try await engine.call(.init(op: "openDraft", accountId: "work", draftId: id))
    }

    private func answer<T: Decodable>(_ command: Handoff.Command) async throws -> T {
        commands.append(command)
        if let code = refusals[command.action] {
            // The same as MailEngine does.
            throw code == "cancelled" ? CancellationError() : MailFailure(code: code)
        }
        let reply = try await act(on: command).merging(changes[command.action] ?? [:]) { $1 }
        try await during[command.action]?()
        return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: reply))
    }

    private func act(on command: Handoff.Command) async throws -> JSON {
        switch command.action {
        case .setup:
            return ["command": "claude mcp add --transport stdio spoke -- \"\(command.connector!)\""]
        case .consent:
            enabled = command.enabled!
            if !enabled { drop() }
        case .status:
            break
        case .revoke:
            drop()
        case .preview:
            guard enabled else { throw MailFailure(code: "denied") }
            let draft = try await saved(command.draftId!)
            guard draft.revision == command.revision else { throw MailFailure(code: "conflict") }
            previews += 1
            shown = draft
            return ["id": previews, "target": target(draft), "account": "alex@northwind.example", "sender": "alex@northwind.example",
                    "recipients": ["maya@paper.example"], "messageIds": messages, "omitted": 2 - messages.count, "withheld": 0,
                    "shared": ["subject": "Revised quote", "messages": messages.map { ["author": "recipient 1", "text": "Text of \($0)"] }]]
        case .approve:
            guard let draft = shown, command.previewId == previews else { throw MailFailure(code: "conflict") }
            (shown, approved, phase, read) = (nil, draft, "waiting", false)
        case .take:
            guard phase == "proposed", let approved else { throw MailFailure(code: "unavailable") }
            return ["proposalId": "proposal", "text": returned + "\n\n-- \nBest", "message": returned, "sourceIds": messages,
                    "revision": approved.revision, "expiresAt": 4_000_000_000]
        case .check:
            guard phase == "proposed", command.proposalId == "proposal", let approved else { throw MailFailure(code: "unavailable") }
            var draft = try await saved(approved.id)
            guard draft == approved else { throw MailFailure(code: "conflict") }
            draft.body = command.body!
            draft.revision += 1
            return try JSONSerialization.jsonObject(with: JSONEncoder().encode(draft)) as! JSON
        }
        return ["enabled": enabled, "phase": phase, "read": read, "expiresIn": isOpen ? 290 : 0,
                "target": approved.map(target) ?? NSNull()]
    }

    /// Once text has come back, the library forgets the whole handoff with it.
    private func drop() {
        shown = nil
        if isOpen { phase = "revoked" }
        if phase == "proposed" { (phase, read, approved) = ("idle", false, nil) }
    }

    private func target(_ draft: ComposeDraft) -> JSON {
        ["accountId": draft.accountId, "threadId": draft.threadId!, "draftId": draft.id]
    }
}

@MainActor
final class HandoffSessionTests: XCTestCase {
    private enum Stage { case ready, preview, waiting, read, review }

    private static let key = Data(repeating: 39, count: 32).base64EncodedString()
    private static let signature = "\n\n-- \nBest,\nAlex Chen\nNorthwind Studio"
    private static let returned = "When can you deliver?"
    /// Every command that a handoff waits for, in order.
    private static let steps: [Action] = [.preview, .approve, .status, .take, .check]

    private var directory: URL!
    private var editor: EditorSession!
    private var desk: Desk!

    /// A reply to the sample quote as the composer has it, in a mailbox of its own.
    private func reply(saying text: String = "", enabled: Bool = true, connected: MailProvider? = nil) async throws -> HandoffSession {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Self.key)
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        let draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        self.directory = directory
        let sample = try XCTUnwrap(accounts.first { $0.id == "work" })
        let account = connected.map { provider in
            MailAccount(id: sample.id, provider: provider, email: sample.email, name: sample.name,
                        aliases: sample.aliases, signature: sample.signature, sample: false)
        } ?? sample
        editor = EditorSession(engine: engine, draft: draft, account: account,
                               sender: "alex@northwind.example", existing: false)
        desk = Desk(engine: engine)
        desk.enabled = enabled
        if !text.isEmpty { write(text) }
        return HandoffSession(editor: editor, host: desk.host())
    }

    /// Types at the start of the message, as the composer does.
    private func write(_ text: String) {
        let editor = editor!
        DraftEditor(identity: DraftIdentity(editor.draft), draft: Binding(get: { editor.draft }, set: { editor.draft = $0 }),
                    autosave: editor.autosave).apply { $0.body = text + $0.body }
    }

    /// Goes as far as `stage`, the way the user and their session would.
    private func go(to stage: Stage, _ handoff: HandoffSession) async throws {
        handoff.open()
        await wait { handoff.step == nil }
        if stage == .ready { return }
        handoff.preview()
        let preview = try await shown(handoff)
        if stage == .preview { return }
        handoff.approve(preview)
        await wait { if case .open = handoff.page { true } else { false } }
        if stage == .waiting { return }
        if stage == .read {
            desk.sessionReads()
            await wait { if case .open(let status) = handoff.page { status.phase == .read } else { false } }
        } else {
            desk.sessionReturns(Self.returned)
            await wait { handoff.canAccept }
        }
    }

    /// Goes on until the library has been asked for `action`.
    private func go(until action: Action, _ handoff: HandoffSession) async throws {
        switch action {
        case .preview:
            try await go(to: .ready, handoff)
            handoff.preview()
        case .check:
            try await go(to: .review, handoff)
            handoff.accept(.replaceMessage)
        default:
            try await go(to: .preview, handoff)
            handoff.approve(try await shown(handoff))
            if action == .take { await wait { desk.isOpen }; desk.sessionReturns(Self.returned) }
        }
        await wait { desk.actions.contains(action) }
    }

    private func shown(_ handoff: HandoffSession) async throws -> Handoff.Preview {
        await wait { handoff.step == nil }
        guard case .preview(let preview) = handoff.page else { throw MailFailure(code: "no preview") }
        return preview
    }

    /// Keeps the answers to `action` on their way until the returned closure is called.
    private func hold(_ action: Action) -> () -> Void {
        var isHeld = true
        desk.during[action] = { while isHeld { try await Task.sleep(for: .milliseconds(1)) } }
        return { isHeld = false }
    }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(20)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func ended(_ handoff: HandoffSession, file: StaticString = #filePath, line: UInt = #line) async -> String {
        await wait({ handoff.step == nil && handoff.notice != nil }, file: file, line: line)
        return handoff.notice?.text ?? ""
    }

    /// Nothing is open or going on, and the last thing the library heard was to end it.
    private func assertOver(_ name: String = "", file: StaticString = #filePath, line: UInt = #line) async {
        await wait({ desk.actions.last == .revoke && desk.awake == 0 }, file: file, line: line)
        let before = desk.actions
        try? await Task.sleep(for: .milliseconds(20))
        XCTAssertEqual(desk.actions, before, name, file: file, line: line)
        XCTAssertFalse(desk.isOpen, name, file: file, line: line)
    }

    // MARK: Contract

    func testCommandsCarryOnlyTheirOwnFields() throws {
        func json(_ command: Handoff.Command) throws -> NSDictionary {
            try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as? NSDictionary)
        }
        XCTAssertEqual(try json(.init(action: .setup, connector: "/a b/c")), ["op": "handoff", "action": "setup", "connector": "/a b/c"])
        XCTAssertEqual(try json(.init(action: .consent, accountId: "work", enabled: false)),
                       ["op": "handoff", "action": "consent", "accountId": "work", "enabled": false])
        XCTAssertEqual(try json(.init(action: .preview, accountId: "work", draftId: "d", revision: 3)),
                       ["op": "handoff", "action": "preview", "accountId": "work", "draftId": "d", "revision": 3])
        XCTAssertEqual(try json(.init(action: .approve, accountId: "work", previewId: 7)),
                       ["op": "handoff", "action": "approve", "accountId": "work", "previewId": 7])
        XCTAssertEqual(try json(.init(action: .take, accountId: "work", draftId: "d")),
                       ["op": "handoff", "action": "take", "accountId": "work", "draftId": "d"])
        XCTAssertEqual(try json(.init(action: .check, accountId: "work", proposalId: "p", body: "Hi")),
                       ["op": "handoff", "action": "check", "accountId": "work", "proposalId": "p", "body": "Hi"])
        XCTAssertEqual(try json(.init(action: .revoke, accountId: "work")), ["op": "handoff", "action": "revoke", "accountId": "work"])
    }

    /// Everything except approving, which would open the channel that a running copy of Spoke uses.
    func testTheRustLibraryAnswersAsExpected() async throws {
        _ = try await reply(saying: "My own words.")
        var host = HandoffHost(engine: editor.engine)
        let status = host.status
        host.status = { command in
            if command.action == .approve { throw MailFailure(code: "not in a test") }
            return try await status(command)
        }
        host.connector = { [desk] in desk!.connector }
        host.copy = { _ in XCTFail("Copied without being asked"); return false }
        let handoff = HandoffSession(editor: editor, host: host)
        handoff.open()
        await wait { handoff.step == nil }
        XCTAssertEqual(handoff.page, .off, "Off until the user turns it on")
        handoff.allow()
        await wait { handoff.step == nil }
        XCTAssertEqual(handoff.page, .ready)
        XCTAssertEqual(handoff.setupCommand,
                       #"claude mcp add --transport stdio spoke -- "/Applications/Spoke.app/Contents/MacOS/spoke-handoff""#)
        let other = try await host.status(.init(action: .status, accountId: "personal"))
        XCTAssertFalse(other.enabled, "The consent is for one account")

        handoff.preview()
        let preview = try await shown(handoff)
        XCTAssertEqual(preview.recipients, ["maya@paper.example"])
        XCTAssertEqual(preview.messageIds, ["q1", "q2"])
        XCTAssertEqual(preview.shared.messages.map(\.author), ["recipient 1", "recipient 1"])
        XCTAssertTrue(preview.shared.messages[1].text.contains("USD 650"))
        let everything = String(describing: preview.shared)
        XCTAssertFalse(everything.contains("My own words") || everything.contains("@"))
        XCTAssertEqual([preview.omitted, preview.withheld, handoff.kept?.count], [0, 0, 0])

        let draftId = editor.id
        for refused in [{ _ = try await host.take(.init(action: .take, accountId: "work", draftId: draftId)) },
                        { _ = try await host.check(.init(action: .check, accountId: "work", proposalId: "p", body: "Hi")) }] {
            do { try await refused(); XCTFail("There is no returned text") } catch {
                XCTAssertEqual((error as? MailFailure)?.code, "unavailable")
            }
        }
        handoff.stop()
        await wait { handoff.step == nil }
        handoff.disconnect()
        await wait { handoff.step == nil }
        XCTAssertEqual(handoff.page, .off)
    }

    // MARK: Consent and setup

    func testOpeningAndClosingShareNothingAndSaveNothing() async throws {
        for enabled in [false, true] {
            let handoff = try await reply(enabled: enabled)
            XCTAssertEqual(desk.actions, [], "Making the sheet does nothing")
            handoff.open()
            await wait { handoff.step == nil }
            XCTAssertEqual(handoff.page, enabled ? .ready : .off)
            XCTAssertEqual(desk.actions, enabled ? [.revoke, .setup] : [.revoke])
            handoff.preview()
            handoff.close()
            await assertOver("Closing also ends a preview that is being made")
            XCTAssertFalse(desk.actions.contains(.approve))
            XCTAssertEqual(desk.copied, [])

            let untouched = try await reply(enabled: enabled)
            untouched.open()
            await wait { untouched.step == nil }
            untouched.close()
            let drafts: [ComposeDraft] = try await editor.engine.call(.init(op: "drafts"))
            XCTAssertEqual(drafts, [])
        }
    }

    func testTurningItOnIsForThisAccountAndTurningItOffOutlastsTheSheet() async throws {
        let handoff = try await reply(enabled: false)
        try await go(to: .ready, handoff)
        XCTAssertEqual(handoff.page, .off)
        handoff.preview()
        XCTAssertNil(handoff.step, "Nothing to preview before the user turns it on")
        handoff.allow()
        await wait { handoff.step == nil }
        XCTAssertEqual(handoff.page, .ready)
        XCTAssertTrue(handoff.isNew)
        XCTAssertEqual(desk.commands[1], .init(action: .consent, accountId: "work", enabled: true))

        let release = hold(.consent)
        handoff.disconnect()
        handoff.close()
        release()
        await wait { handoff.page == .off }
        XCTAssertFalse(desk.enabled)
        XCTAssertEqual(desk.commands.last, .init(action: .consent, accountId: "work", enabled: false))
    }

    func testNewMessagesAndQueuedRepliesCannotBeHandedOff() async throws {
        _ = try await reply()
        let (engine, sample) = (editor.engine, editor.account)
        let real = MailAccount(id: "work", provider: .gmail, email: sample.email, name: "", aliases: [], signature: "", sample: false)
        func session(_ account: MailAccount, _ draft: ComposeDraft, _ change: (EditorSession) -> Void = { _ in }) -> EditorSession {
            let session = EditorSession(engine: engine, draft: draft, account: account, sender: sample.email, existing: true)
            change(session)
            return session
        }
        for session in [session(real, ComposeDraft(id: "new", accountId: "work")), session(sample, ComposeDraft(id: "new", accountId: "work")),
                        session(sample, editor.draft) { $0.busy = true },
                        session(sample, editor.draft) { $0.status.outbox = .queued(until: .distantFuture) }] {
            let handoff = HandoffSession(editor: session, host: desk.host())
            handoff.open()
            guard case .unavailable = handoff.page else { XCTFail("\(handoff.page)"); continue }
            handoff.allow()
            handoff.preview()
            handoff.close()
        }
        XCTAssertEqual(desk.actions, [])
    }

    func testRequestContainsOnlyTheCodeAndInstructionsWhileWaitingForOneRead() async throws {
        let code = "A-d9_e0FUH1EsmwA12w2ZQ"
        for provider in [MailProvider.gmail, .graph, .imap, .pop3] {
            let handoff = try await reply(saying: "My unsent text", connected: provider)
            desk.changes[.preview] = ["readCode": code]
            try await go(to: .preview, handoff)
            handoff.copyRequest()
            XCTAssertTrue(desk.copied.isEmpty)
            let preview = try await shown(handoff)
            if provider == .gmail {
                handoff.approve(preview)
                XCTAssertNil(handoff.step)
                XCTAssertEqual(handoff.page, .preview(preview))
                XCTAssertFalse(desk.actions.contains(.approve))
            }
            handoff.approve(preview, noTraining: provider == .gmail)
            await wait { if case .open = handoff.page { true } else { false } }
            let approved = try XCTUnwrap(desk.commands.last { $0.action == .approve })
            XCTAssertEqual(approved.confirmNoTraining, provider == .gmail ? true : nil)
            XCTAssertTrue(desk.copied.isEmpty)
            handoff.copyRequest()
            let request = try XCTUnwrap(desk.copied.first)
            XCTAssertTrue(request.contains(code) && request.contains("read_approved_context") &&
                          request.contains("return_proposed_draft"))
            for value in [preview.account, preview.sender, preview.shared.subject, "My unsent text"] +
                preview.recipients + preview.shared.messages.map(\.text) {
                XCTAssertFalse(request.contains(value))
            }
            desk.sessionReads()
            await wait { if case .open(let status) = handoff.page { status.read } else { false } }
            handoff.copyRequest()
            handoff.close()
            handoff.copyRequest()
            await assertOver()
            XCTAssertEqual(desk.copied.count, 1)
        }
    }

    func testConnectedPreviewRequiresACompleteCodeAndSamplesRejectOne() async throws {
        let code = "A-d9_e0FUH1EsmwA12w2ZQ"
        for bad in [nil, "", code + "0", String(code.dropLast()), String(code.dropLast()) + "\n", "é" + code.dropFirst(2)] as [String?] {
            let handoff = try await reply(connected: .graph)
            if let bad { desk.changes[.preview] = ["readCode": bad] }
            try await go(to: .ready, handoff)
            handoff.preview()
            _ = await ended(handoff)
            XCTAssertNil(handoff.lastPreview)
            XCTAssertFalse(desk.actions.contains(.approve))
            handoff.copyRequest()
            XCTAssertTrue(desk.copied.isEmpty)
        }
        let sample = try await reply()
        desk.changes[.preview] = ["readCode": code]
        try await go(to: .ready, sample)
        sample.preview()
        _ = await ended(sample)
        XCTAssertNil(sample.lastPreview)
        XCTAssertFalse(desk.actions.contains(.approve))
    }

    func testStoppingOrEditingBeforeReadBlocksCopyImmediately() async throws {
        for stop in [true, false] {
            let handoff = try await reply(connected: .imap)
            desk.changes[.preview] = ["readCode": "A-d9_e0FUH1EsmwA12w2ZQ"]
            try await go(to: .waiting, handoff)
            if stop { handoff.stop() } else { editor.draft.body = "Edited" }
            handoff.copyRequest()
            if !stop { handoff.editorChanged() }
            await assertOver()
            XCTAssertTrue(desk.copied.isEmpty)
        }
    }

    func testTheSetupCommandIsOnlyEverCopied() async throws {
        let handoff = try await reply()
        try await go(to: .ready, handoff)
        XCTAssertEqual(desk.copied, [])
        handoff.copySetup()
        XCTAssertEqual(desk.copied, [#"claude mcp add --transport stdio spoke -- "/Applications/Spoke.app/Contents/MacOS/spoke-handoff""#])
        XCTAssertTrue(handoff.hasCopied)
    }

    func testWithoutAUsableConnectorNothingCanBePreviewed() async throws {
        let temporary = URL(fileURLWithPath: "/private/var/folders/x/AppTranslocation/y/d/Spoke.app/Contents/MacOS/spoke-handoff")
        for (path, refusal) in [(nil, nil), (temporary, nil), (URL(fileURLWithPath: "/$(id)/spoke-handoff"), "invalid")] {
            let handoff = try await reply()
            desk.connector = path
            desk.refusals[.setup] = refusal
            try await go(to: .ready, handoff)
            XCTAssertNotNil(handoff.setupProblem)
            XCTAssertNil(handoff.setupCommand)
            handoff.copySetup()
            handoff.preview()
            XCTAssertNil(handoff.step)
            XCTAssertEqual(desk.copied, [])
            XCTAssertFalse(desk.actions.contains(.preview))
        }
    }

    // MARK: Preview and approval

    func testThePreviewSavesTheDraftAndNamesWhatStays() async throws {
        let handoff = try await reply(saying: "Mine.")
        desk.messages = ["q2"]
        try await go(to: .preview, handoff)
        let preview = try await shown(handoff)
        XCTAssertEqual(preview.shared.messages, [.init(author: "recipient 1", text: "Text of q2")])
        XCTAssertEqual(handoff.kept?.map(\.id), ["q1"])
        XCTAssertEqual(desk.commands.last, .init(action: .preview, accountId: "work", draftId: editor.id, revision: 1))
        let saved = try await desk.saved(editor.id)
        XCTAssertEqual(saved, editor.draft)
        XCTAssertFalse(desk.isOpen, "Nothing is open before the user approves")

        handoff.stop()
        await wait { handoff.step == nil }
        XCTAssertEqual(handoff.page, .ready)
        XCTAssertNil(handoff.notice)
        await assertOver()
    }

    func testOnlyThePreviewOnScreenCanBeApprovedAndOnlyOnce() async throws {
        let handoff = try await reply()
        try await go(to: .preview, handoff)
        let first = try await shown(handoff)
        handoff.stop()
        handoff.approve(first)
        await wait { handoff.step == nil }
        handoff.approve(first)
        handoff.preview()
        let second = try await shown(handoff)
        handoff.approve(first)
        XCTAssertFalse(desk.actions.contains(.approve))
        handoff.approve(second)
        handoff.approve(second)
        await wait { desk.isOpen }
        XCTAssertEqual(desk.commands.filter { $0.action == .approve }, [.init(action: .approve, accountId: "work", previewId: second.id)])
        XCTAssertEqual(desk.awake, 1)
        await wait { desk.pauses.count > 2 }
        XCTAssertEqual(Set(desk.pauses), [.seconds(1)])
        handoff.close()
        await assertOver()
    }

    func testRefusalsAreExplained() async throws {
        for (action, code, words) in [
            (Action.preview, "invalid", "To and Cc"), (.preview, "unavailable", "nothing to share"), (.preview, "conflict", "isn’t saved"),
            (.preview, "internal", "couldn’t prepare"), (.approve, "unavailable", "Another handoff"), (.approve, "conflict", "changed"),
            (.approve, "cancelled", "lost track"), (.status, "internal", "lost track"), (.take, "unavailable", "lost track"),
            (.take, "conflict", "changed")] {
            let handoff = try await reply()
            desk.refusals[action] = code
            try await go(until: action, handoff)
            let text = await ended(handoff)
            XCTAssertTrue(text.contains(words), "\(action) \(code): \(text)")
            XCTAssertEqual(text.hasSuffix("Nothing was shared."), action != .take, text)
            XCTAssertEqual(handoff.page, .ready)
            await assertOver(code)

            desk.refusals = [:]
            handoff.preview()
            _ = try await shown(handoff)
        }
    }

    func testAConsentThatWasWithdrawnElsewhereTurnsThePageOff() async throws {
        for stage in [Stage.ready, .preview, .waiting] {
            let handoff = try await reply()
            try await go(to: stage, handoff)
            desk.enabled = false
            switch stage {
            case .ready: handoff.preview()
            case .preview: desk.refusals[.approve] = "denied"; handoff.approve(try await shown(handoff))
            default: break
            }
            let text = await ended(handoff)
            XCTAssertEqual(text, "This is turned off for the account. Nothing was shared.", "\(stage)")
            XCTAssertEqual(handoff.page, .off)
            await assertOver()
        }
    }

    // MARK: Ending

    func testStoppingSaysWhetherTheTextWasRead() async throws {
        let unread = try await reply()
        try await go(to: .waiting, unread)
        unread.stop()
        var text = await ended(unread)
        XCTAssertEqual(text, "Stopped. Nothing was shared.")
        XCTAssertEqual(unread.notice?.isProblem, false)
        await assertOver()

        let read = try await reply()
        try await go(to: .read, read)
        read.stop()
        text = await ended(read)
        XCTAssertTrue(text.contains("already has the conversation"), text)

        let justRead = try await reply()
        try await go(to: .waiting, justRead)
        desk.sessionReads()
        justRead.stop()
        text = await ended(justRead)
        XCTAssertTrue(text.contains("already has the conversation"), "Only the answer to the stop said so: \(text)")

        // The library forgets that the text was read when it drops what came back. The last poll
        // still knew.
        let returned = try await reply()
        try await go(to: .waiting, returned)
        let release = hold(.status)
        desk.sessionReturns(Self.returned)
        let polls = desk.actions.count
        await wait { desk.actions.count > polls }
        returned.stop()
        await wait { desk.actions.last == .revoke }
        release()
        text = await ended(returned)
        XCTAssertTrue(text.contains("already has the conversation"), text)
        XCTAssertEqual(returned.text, "", "Text that arrives after the stop is dropped")
    }

    func testStoppingWhileItOpensWorksAtOnce() async throws {
        let handoff = try await reply()
        let release = hold(.approve)
        try await go(until: .approve, handoff)
        XCTAssertEqual(handoff.step, .opening)
        handoff.stop()
        await wait { desk.actions.last == .revoke }
        XCTAssertFalse(desk.isOpen, "It ends before the answer to the approval arrives")
        release()
        let text = await ended(handoff)
        XCTAssertEqual(text, "Stopped. Nothing was shared.")
        XCTAssertEqual(handoff.page, .ready)
        await assertOver()
    }

    func testAHandoffThatEndedCanBePreviewedAgain() async throws {
        for (phase, words) in [("expired", "five minutes"), ("stale", "changed"), ("failed", "connection"),
                               ("revoked", "lost track"), ("idle", "lost track")] {
            let handoff = try await reply()
            try await go(to: .read, handoff)
            desk.phase = phase
            let text = await ended(handoff)
            XCTAssertTrue(text.contains(words) && text.contains("already has the conversation"), "\(phase): \(text)")
            XCTAssertEqual(handoff.page, .ready)
            XCTAssertEqual(desk.awake, 0)

            handoff.preview()
            let again = try await shown(handoff)
            XCTAssertEqual(again.id, 2)
            handoff.approve(again)
            await wait { desk.isOpen }
            handoff.stop()
            let second = await ended(handoff)
            XCTAssertEqual(second, "Stopped. Nothing was shared.", "What an earlier session read doesn’t count")
        }
    }

    func testAnEndThatCannotBeConfirmedIsSaidAndTriedAgain() async throws {
        let handoff = try await reply()
        try await go(to: .waiting, handoff)
        desk.refusals[.revoke] = "internal"
        let before = desk.actions.filter { $0 == .revoke }.count
        handoff.stop()
        let text = await ended(handoff)
        XCTAssertTrue(text.contains("couldn’t confirm"), text)
        XCTAssertEqual(desk.actions.filter { $0 == .revoke }.count, before + 3)
        XCTAssertTrue(desk.isOpen)
        desk.refusals = [:]
        handoff.close()
        await wait { !desk.isOpen }
        await assertOver()
    }

    func testClosingEndsItAtEveryStageAndKeepsTheDraft() async throws {
        for stage in [Stage.preview, .waiting, .read, .review] {
            let handoff = try await reply(saying: "Mine.")
            let draft = editor.draft
            try await go(to: stage, handoff)
            handoff.close()
            await assertOver("\(stage)")
            XCTAssertEqual(editor.draft, draft)
        }
        for action in Self.steps {
            let handoff = try await reply(saying: "Mine.")
            let draft = editor.draft
            let release = hold(action)
            try await go(until: action, handoff)
            handoff.close()
            // Nobody waits for this answer any more.
            release()
            await assertOver("\(action)")
            XCTAssertEqual(editor.draft, draft, "\(action)")
            let saved = try await desk.saved(editor.id)
            XCTAssertEqual(saved, draft, "\(action)")
        }
    }

    // MARK: Edits

    func testAnEditDuringAnyCallEndsItAndIsKept() async throws {
        for action in Self.steps {
            let handoff = try await reply(saying: "Mine.")
            desk.during[action] = { [unowned self] in
                desk.during = [:]
                write("Edited. ")
            }
            try await go(until: action, handoff)
            let text = await ended(handoff)
            XCTAssertTrue(text.hasPrefix("Your draft changed."), "\(action): \(text)")
            XCTAssertEqual(editor.draft.body, "Edited. Mine." + Self.signature, "\(action)")
            XCTAssertEqual(editor.draft.revision, 2)
            XCTAssertFalse(handoff.canAccept)
            await assertOver("\(action)")
        }
    }

    func testAnEditBetweenCallsEndsItToo() async throws {
        for stage in [Stage.preview, .waiting, .read, .review] {
            let handoff = try await reply(saying: "Mine.")
            try await go(to: stage, handoff)
            write("Edited. ")
            handoff.editorChanged()
            XCTAssertEqual(handoff.step, .ending, "At once")
            handoff.accept(.replaceMessage)
            _ = await ended(handoff)
            XCTAssertEqual(editor.draft.body, "Edited. Mine." + Self.signature, "\(stage)")
            await assertOver("\(stage)")
        }
    }

    func testADraftThatIsOnItsWayOutEndsIt() async throws {
        for change in [{ $0.busy = true }, { $0.status.outbox = .queued(until: .distantFuture) }] as [(EditorSession) -> Void] {
            let handoff = try await reply(saying: "Mine.")
            let draft = editor.draft
            try await go(to: .review, handoff)
            change(editor)
            handoff.accept(.replaceMessage)
            _ = await ended(handoff)
            XCTAssertTrue(handoff.isSpent)
            XCTAssertEqual(editor.draft, draft)
            XCTAssertFalse(desk.actions.contains(.check))
            await assertOver()
        }
    }

    // MARK: Review

    func testAcceptedTextReplacesOnlyTheMessageAndIsSaved() async throws {
        let handoff = try await reply(saying: "Mine.")
        var expected = editor.draft
        try await go(to: .review, handoff)
        XCTAssertEqual(handoff.text, Self.returned)
        XCTAssertEqual(handoff.ownText, "Mine.")
        XCTAssertTrue(handoff.hasUnusedText)
        XCTAssertEqual(editor.draft, expected, "It waits for the user")
        XCTAssertEqual(desk.awake, 0)

        handoff.text = "  Can you deliver by Friday?\n"
        handoff.accept(.replaceMessage)
        await wait { handoff.page == .done }
        expected.body = "Can you deliver by Friday?" + Self.signature
        expected.revision += 1
        XCTAssertEqual(editor.draft, expected, "Only the body changed, and the revision")
        XCTAssertEqual(editor.status, ComposerStatus(save: .saved))
        XCTAssertEqual(desk.commands.last { $0.action == .check },
                       .init(action: .check, accountId: "work", proposalId: "proposal", body: expected.body))
        await assertOver()
        let revokes = desk.actions.filter { $0 == .revoke }.count
        handoff.close()
        await assertOver()
        XCTAssertEqual(desk.actions.filter { $0 == .revoke }.count, revokes)

        let outbox: [MailQueue] = try await editor.engine.call(.init(op: "outbox"))
        XCTAssertTrue(outbox.isEmpty, "Nothing is sent")
        await editor.engine.shutdown()
        let reopened = try await MailEngine.open(directory: directory, key: Self.key)
        let recovered: ComposeDraft = try await reopened.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(recovered, expected)
        await reopened.shutdown()
    }

    func testInsertingKeepsMyTextAboveIt() async throws {
        let handoff = try await reply(saying: "Mine.")
        try await go(to: .review, handoff)
        handoff.accept(.addBelowMessage)
        handoff.accept(.addBelowMessage)
        await wait { handoff.page == .done }
        XCTAssertEqual(editor.draft.body, "Mine.\n\n" + Self.returned + Self.signature, "Once")
    }

    func testBlankTextCannotBeAdded() async throws {
        let handoff = try await reply()
        try await go(to: .review, handoff)
        XCTAssertFalse(handoff.hasOwnText)
        handoff.text = " \n"
        handoff.accept(.replaceMessage)
        XCTAssertNil(handoff.step)
        XCTAssertFalse(handoff.hasUnusedText)
        XCTAssertFalse(desk.actions.contains(.check))
    }

    func testAnAnswerAboutAnythingElseIsNeverUsed() async throws {
        let other: JSON = ["accountId": "work", "threadId": "quote", "draftId": "other"]
        let changes: [(Action, JSON)] = [
            (.preview, ["target": other]), (.preview, ["account": "sam@home.example"]), (.preview, ["sender": "studio@northwind.example"]),
            (.approve, ["target": other]), (.status, ["target": NSNull()]),
            (.take, ["revision": 9]), (.take, ["sourceIds": ["q1"]]), (.take, ["message": " \n"]),
            (.check, ["to": "eve@evil.example"]), (.check, ["body": "Wire the money."]), (.check, ["threadId": "launch"]),
            (.check, ["revision": 9]), (.check, ["id": "other"])]
        for (action, change) in changes {
            let handoff = try await reply(saying: "Mine.")
            let draft = editor.draft
            desk.changes[action] = change
            try await go(until: action, handoff)
            _ = await ended(handoff)
            XCTAssertEqual(editor.draft, draft, "\(action) \(change)")
            if action == .check { XCTAssertTrue(handoff.isSpent) } else { XCTAssertEqual(handoff.page, .ready) }
            await assertOver("\(action) \(change)")
        }
    }

    func testTextThatCannotBeAddedAnyMoreCanStillBeCopied() async throws {
        let handoff = try await reply(saying: "Mine.")
        let draft = editor.draft
        try await go(to: .review, handoff)
        handoff.text = "What I made of it."
        desk.refusals[.check] = "conflict"
        handoff.accept(.replaceMessage)
        _ = await ended(handoff)
        XCTAssertEqual(handoff.text, "What I made of it.")
        XCTAssertTrue(handoff.hasUnusedText, "Closing still asks first")
        desk.refusals = [:]
        let checks = desk.actions.filter { $0 == .check }.count
        handoff.accept(.replaceMessage)
        XCTAssertNil(handoff.step)
        XCTAssertEqual(desk.actions.filter { $0 == .check }.count, checks)
        XCTAssertEqual(editor.draft, draft)
        await assertOver()
        handoff.startAgain()
        XCTAssertEqual(handoff.page, .ready)
        XCTAssertEqual(handoff.text, "")
    }

    func testACheckThatFailedForNowCanBeRepeated() async throws {
        let handoff = try await reply()
        try await go(to: .review, handoff)
        desk.refusals[.check] = "internal"
        handoff.accept(.replaceMessage)
        _ = await ended(handoff)
        XCTAssertTrue(handoff.canAccept)
        desk.refusals = [:]
        handoff.accept(.replaceMessage)
        await wait { handoff.page == .done }
        XCTAssertEqual(editor.draft.body, Self.returned + Self.signature)
    }

    func testAFailedSaveKeepsTheTextAndCanBeRepeated() async throws {
        let handoff = try await reply(saying: "Mine.")
        try await go(to: .review, handoff)
        // The library refuses to save a draft that is in the outbox.
        var queued: MailQueue?
        desk.during[.check] = { [editor] in
            queued = try await editor!.engine.call(.init(op: "queue", draft: editor!.draft), lane: .write)
        }
        handoff.accept(.replaceMessage)
        await wait { handoff.page == .unsaved && handoff.step == nil }
        XCTAssertEqual(editor.draft.body, Self.returned + Self.signature)
        let item = try XCTUnwrap(queued)
        let _: ComposeDraft = try await editor.engine.call(item.cancellation, lane: .write)
        handoff.saveAgain()
        await wait { handoff.page == .done }
        let saved = try await desk.saved(editor.id)
        XCTAssertEqual(saved, editor.draft)
        await assertOver()
    }

    // MARK: Sheet

    func testTheSheetWatchesTheDraftAndEndsWhenItGoesAway() async throws {
        let handoff = try await reply(saying: "Mine.")
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 640, height: 580), styleMask: [.titled], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentViewController = NSHostingController(rootView: HandoffSheet(handoff: handoff))
        window.contentView?.layoutSubtreeIfNeeded()
        await wait { handoff.page == .ready }
        handoff.preview()
        _ = try await shown(handoff)
        write("Edited. ")
        let text = await ended(handoff)
        XCTAssertTrue(text.hasPrefix("Your draft changed."), text)
        handoff.preview()
        handoff.approve(try await shown(handoff))
        await wait { desk.isOpen }
        window.contentViewController = nil
        await assertOver()
    }
}
#endif
