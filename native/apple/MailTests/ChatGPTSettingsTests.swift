#if os(macOS)
import XCTest
@testable import Spoke

/// Answers like the Rust library, from memory. Nothing reaches a keychain, a browser or the network.
@MainActor
final class ChatGPTDesk {
    typealias JSON = [String: Any]

    var status = "notConnected"
    var unavailable, signIn, identity, usage, preview, draft: JSON?
    var models: [JSON]?
    var revocation: String?
    /// What to refuse an action with, instead of doing it.
    var refusals: [ChatGPT.Command.Action: JSON] = [:]
    /// Actions that stay unanswered until they are removed or stopped.
    var held = Set<ChatGPT.Command.Action>()
    var parts: [JSON] = []
    var address = "https://auth.openai.com/authorize?state=abc&id_token_hint=secret"
    var canOpen = true
    var isBroken = false

    private(set) var commands: [ChatGPT.Command] = []
    private(set) var opened: [URL] = []
    /// Pauses between polls so far, and the longer waits going on now.
    var pauses: [Duration] = []
    private(set) var waits: [Duration] = []
    var clock = Date(timeIntervalSince1970: 1_000_000)
    var unix: Int { Int(clock.timeIntervalSince1970) }
    var actions: [ChatGPT.Command.Action] { commands.map(\.action) }

    static func failure(_ kind: String, _ recovery: String, after: Int? = nil) -> JSON {
        ["kind": kind, "recovery": recovery, "message": "\(kind).", "retryAfterSeconds": after ?? NSNull(),
         "reason": NSNull(), "code": NSNull(), "requestId": NSNull()]
    }

    /// Signed in, with one of two models checked.
    func signIn(checked: Bool = true) {
        status = "ready"
        identity = ["label": "alex@sample.example", "tag": "AAAA", "email": "alex@sample.example", "emailVerified": true, "name": "Alex Rivera"]
        usage = ["state": "ready", "waitUntil": NSNull(), "paused": false, "maxRequests": 20, "requestsStarted": 1,
                 "lastRequest": ["inputTokens": 11, "outputTokens": 3], "manageUrl": "https://chatgpt.com/settings/usage"]
        models = [["slug": "model-a", "name": "Model A", "verified": checked, "servedModel": checked ? "model-a-2026-12-01" : NSNull()],
                  ["slug": "model-b", "name": "Model B", "verified": false, "servedModel": NSNull()]]
    }

    func host(isSigned: Bool = true) -> ChatGPTHost {
        ChatGPTHost(
            state: { try await self.reply(to: $0) },
            draft: { command in
                self.commands.append(command)
                while self.parts.isEmpty { try await Task.sleep(for: .milliseconds(1)) }
                return try Self.decode(self.parts.removeFirst())
            },
            open: { self.opened.append($0); return self.canOpen },
            now: { self.clock },
            sleep: { duration in
                // Polls go on at once. A longer wait ends when the test moves the clock.
                if duration <= .milliseconds(500) {
                    self.pauses.append(duration)
                    return try await Task.sleep(for: .milliseconds(1))
                }
                let end = self.clock.addingTimeInterval(duration / .seconds(1))
                self.waits.append(duration)
                defer { self.waits.remove(at: self.waits.firstIndex(of: duration)!) }
                while self.clock < end { try await Task.sleep(for: .milliseconds(1)) }
            },
            isSigned: isSigned)
    }

    func part(_ phase: String = "running", delta: String = "", cursor: Int = 0, more: Bool = false, text: String? = nil, error: JSON? = nil) -> JSON {
        ["id": draft?["id"] ?? "draft-\(commands.count)", "phase": phase, "thread": "venueBooking", "goal": "accept", "model": "model-a", "delta": delta,
         "cursor": cursor, "more": more, "text": text ?? NSNull(), "tokens": NSNull(), "error": error ?? NSNull()]
    }

    private func reply(to command: ChatGPT.Command) async throws -> ChatGPT.State {
        commands.append(command)
        if isBroken { throw MailFailure(code: "internal") }
        while held.contains(command.action) { try await Task.sleep(for: .milliseconds(1)) }
        let refusal = refusals[command.action]
        if refusal == nil { act(on: command) }
        var signIn = signIn
        if command.action == .connect, refusal == nil { signIn?["url"] = address }
        let view: [String: Any?] = [
            "accountId": command.accountId, "status": status, "unavailable": unavailable, "identity": identity, "signIn": signIn,
            "models": models, "usage": usage, "preview": preview, "draft": draft, "revocation": revocation, "error": refusal]
        return try Self.decode(view.mapValues { $0 ?? NSNull() })
    }

    private func act(on command: ChatGPT.Command) {
        switch command.action {
        case .status, .unlock, .poll: break
        case .connect:
            signIn = ["id": "signin-\(commands.count)", "phase": "waiting", "expiresAt": unix + 900, "showPlanWelcome": false]
        case .cancel:
            if signIn?["id"] as? String == command.id { signIn = signIn?["phase"] as? String == "waiting" ? ended(signIn) : nil }
            if draft?["id"] as? String == command.id { draft = draft?["phase"] as? String == "running" ? ended(draft) : nil }
        case .models: signIn(checked: false)
        case .verify: signIn()
        case .setUsage:
            usage?["paused"] = command.paused
            usage?["maxRequests"] = command.maxRequests
            usage?["state"] = command.paused == true ? "paused" : "ready"
        case .resumeUsage: usage?["state"] = "ready"
        case .preview:
            preview = ["id": "preview-\(commands.count)", "expiresAt": unix + 300, "thread": command.thread!.rawValue, "goal": command.goal!.rawValue,
                       "model": command.model!, "destination": "OpenAI", "instructions": "Write a reply.", "input": "Can you confirm?",
                       "cost": ["billing": "chatgptPlan", "requests": 1, "requestsLeft": 19, "inputCharacters": 30, "summary": "One request."]]
        case .approve:
            (preview, draft) = (nil, nil)
            draft = part()
        case .disconnect, .forget:
            status = command.action == .forget ? "notConnected" : "signedOut"
            (models, usage, preview, draft) = (nil, nil, nil, nil)
        }
    }

    private func ended(_ job: JSON?) -> JSON? { job?.merging(["phase": "cancelled"]) { $1 } }

    private static func decode<T: Decodable>(_ json: JSON) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: json))
    }
}

@MainActor
final class ChatGPTSettingsTests: XCTestCase {
    private let desk = ChatGPTDesk()

    private func account(sample: Bool = true, provider: MailProvider = .graph) -> MailAccount {
        MailAccount(id: "work", provider: provider, email: "alex@sample.example", name: "Alex", aliases: [], signature: "", sample: sample)
    }

    private func open(sample: Bool = true, isSigned: Bool = true, provider: MailProvider = .graph) async -> ChatGPTPage {
        let page = ChatGPTPage(account: account(sample: sample, provider: provider), host: desk.host(isSigned: isSigned))
        page.open()
        await idle(page)
        return page
    }

    private func wait(_ condition: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        let deadline = Date().addingTimeInterval(5)
        while !condition(), Date() < deadline { try? await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }

    private func idle(_ page: ChatGPTPage, file: StaticString = #filePath, line: UInt = #line) async {
        await wait({ page.step == nil }, file: file, line: line)
    }

    /// Nothing else is asked for by itself.
    private func assertQuiet(file: StaticString = #filePath, line: UInt = #line) async {
        let before = desk.actions
        try? await Task.sleep(for: .milliseconds(30))
        XCTAssertEqual(desk.actions, before, file: file, line: line)
    }

    /// Moves the clock to the end of the page's one timer.
    private func pass(_ seconds: Int, file: StaticString = #filePath, line: UInt = #line) async {
        await wait({ desk.waits == [.seconds(seconds)] }, file: file, line: line)
        desk.clock += TimeInterval(seconds)
    }

    private func review(_ page: ChatGPTPage) async throws -> ChatGPT.Preview {
        page.preview()
        await idle(page)
        return try XCTUnwrap(page.review)
    }

    // MARK: Contract

    func testCommandsCarryOnlyTheirOwnFields() throws {
        func json(_ command: ChatGPT.Command) throws -> NSDictionary {
            try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as? NSDictionary)
        }
        XCTAssertEqual(try json(.init(accountId: "work", action: .status)), ["op": "chatgpt", "accountId": "work", "action": "status"])
        XCTAssertEqual(try json(.init(accountId: "work", action: .verify, model: "model-a", consent: true)),
                       ["op": "chatgpt", "accountId": "work", "action": "verify", "model": "model-a", "consent": true])
        XCTAssertEqual(try json(.init(accountId: "work", action: .setUsage, paused: true, maxRequests: 5)),
                       ["op": "chatgpt", "accountId": "work", "action": "setUsage", "paused": true, "maxRequests": 5])
        XCTAssertEqual(try json(.init(accountId: "work", action: .preview, model: "model-a", thread: .hostileRequest, goal: .askForDetails)),
                       ["op": "chatgpt", "accountId": "work", "action": "preview", "model": "model-a", "thread": "hostileRequest", "goal": "askForDetails"])
        XCTAssertEqual(try json(.init(accountId: "work", action: .poll, id: "draft", cursor: 12)),
                       ["op": "chatgpt", "accountId": "work", "action": "poll", "id": "draft", "cursor": 12])
    }

    func testAnUnknownNextStepIsOnlyExplained() throws {
        func recovery(_ name: String) throws -> ChatGPT.Failure.Recovery {
            let json = try JSONSerialization.data(withJSONObject: ChatGPTDesk.failure("some", name))
            return try JSONDecoder().decode(ChatGPT.Failure.self, from: json).recovery
        }
        XCTAssertEqual(try recovery("none"), .nothing)
        XCTAssertEqual(try recovery("enablePlanUsage"), .enablePlanUsage)
        XCTAssertEqual(try recovery("somethingNew"), .explain)
    }

    func testOnlyAnAddressOnTheExactHostIsAccepted() {
        for good in ["https://auth.openai.com/authorize?state=a%20b", "https://auth.openai.com/"] {
            XCTAssertEqual(ChatGPT.page(good, on: "auth.openai.com")?.absoluteString, good)
        }
        for bad in [nil, "", "http://auth.openai.com/", "https://auth.openai.com", "https://auth.openai.com.evil.example/",
                    "https://auth.openai.com:8443/", "https://user@auth.openai.com/", "https://auth.openai.com@evil.example/",
                    "https://evil.example/https://auth.openai.com/", " https://auth.openai.com/", "https://AUTH.openai.com/",
                    "https://auth.openai.com\\@evil.example/", "https://auth.openai.com/a b", "file:///auth.openai.com/"] {
            XCTAssertNil(ChatGPT.page(bad, on: "auth.openai.com"), bad ?? "nil")
        }
    }

    // MARK: Connection

    func testOpeningOnlyReadsTheState() async {
        desk.signIn()
        desk.preview = ["id": "old", "expiresAt": desk.unix + 300, "thread": "venueBooking", "goal": "accept", "model": "model-a",
                        "destination": "", "instructions": "", "input": "", "cost": ["summary": ""]]
        let page = await open()
        XCTAssertEqual(page.model, "model-a", "A checked model is chosen first")
        XCTAssertEqual(page.state?.identity?.full, "alex@sample.example, Alex Rivera, connection AAAA")
        XCTAssertNil(page.review, "An earlier preview isn't offered again")
        await assertQuiet()
        XCTAssertEqual(desk.actions, [.status])
    }

    func testSignInOpensOnePageAndForgetsItsAddress() async {
        let page = await open()
        page.connect()
        await wait { desk.actions.count > 4 }
        XCTAssertEqual(desk.opened.map(\.absoluteString), [desk.address])
        XCTAssertTrue(page.isSigningIn)
        XCTAssertFalse(String(reflecting: page.state as Any).contains("id_token_hint"))
        XCTAssertTrue(desk.pauses.contains(.milliseconds(500)))

        desk.signIn(checked: false)
        desk.models = nil
        desk.signIn?["phase"] = "completed"
        desk.signIn?["showPlanWelcome"] = true
        await wait { !page.isSigningIn }
        await assertQuiet()
        XCTAssertEqual(Set(desk.actions), [.status, .connect], "Signing in asks for no model")

        page.cancelSignIn()
        await idle(page)
        XCTAssertNil(page.state?.signIn, "The welcome is shown once")
    }

    func testAPageThatCannotOpenEndsTheSignIn() async {
        let page = await open()
        desk.address = "https://auth.openai.com.evil.example/authorize"
        page.connect()
        await idle(page)
        XCTAssertEqual(desk.opened, [])
        XCTAssertEqual(page.problem?.failure.recovery, .report)

        desk.address = "https://auth.openai.com/authorize"
        desk.canOpen = false
        page.connect()
        await idle(page)
        XCTAssertEqual(page.problem?.failure.recovery, .retry)
        XCTAssertFalse(page.isSigningIn)
        XCTAssertEqual(desk.actions, [.status, .connect, .cancel, .connect, .cancel])
    }

    func testStoppingBeforeTheBrowserOpensNeverOpensIt() async {
        let page = await open()
        desk.held = [.connect]
        page.connect()
        await wait { desk.actions.last == .connect }
        // Rust had already started waiting when the user stopped it.
        desk.signIn = ["id": "late", "phase": "waiting", "expiresAt": desk.unix + 900, "showPlanWelcome": false]
        page.stop()
        await idle(page)
        XCTAssertEqual(desk.opened, [])
        XCTAssertEqual(desk.commands.last?.id, "late")
        XCTAssertFalse(page.isSigningIn)
        XCTAssertNil(page.problem, "The user stopped it")
    }

    func testAWaitingSignInEndsWhenItIsCancelledExpiredOrLost() async {
        let endings: [(String, ChatGPT.Failure.Recovery?, (ChatGPTPage) -> Void)] = [
            ("cancelled", nil, { $0.cancelSignIn() }),
            ("expired", .retry, { _ in self.desk.clock += 930 }),
            ("lost", .retry, { _ in self.desk.isBroken = true })]
        for (name, recovery, end) in endings {
            let page = await open()
            page.connect()
            await wait { page.step == nil && page.isSigningIn }
            end(page)
            await wait { desk.actions.last == .cancel && page.step == nil }
            XCTAssertEqual(page.problem?.failure.recovery, recovery, name)
            await assertQuiet()
            page.close()
        }
    }

    func testAccessToThePlanIsAskedForSeparately() async {
        desk.signIn()
        desk.status = "planAccessMissing"
        let page = await open()
        page.connect()
        await wait { !desk.opened.isEmpty }
        XCTAssertEqual(desk.commands.first { $0.action == .connect }?.enablePlan, true)
    }

    func testConnectedPlansCanSignInButCannotRunASampleConversation() async {
        for provider in [MailProvider.gmail, .graph, .imap, .pop3] {
            let page = await open(sample: false, provider: provider)
            XCTAssertTrue(page.needsSignIn)
            desk.signIn()
            page.reload()
            await idle(page)
            XCTAssertEqual(page.choice?.verified, true)
            page.preview()
            await idle(page)
            XCTAssertNil(page.review)
            desk.status = "notConnected"
        }
        XCTAssertEqual(desk.actions, Array(repeating: .status, count: 8))
    }

    func testOlderEngineAndUnsignedCopyDoNotOpenSignIn() async {
        desk.status = "unavailable"
        desk.unavailable = ["reason": "localOnly", "pending": [String]()]
        let real = await open(sample: false, provider: .gmail)
        for action in [real.connect, real.unlock, real.listModels, real.signOut, real.forget, real.resumeRequests] {
            action()
            await idle(real)
        }
        XCTAssertEqual(desk.actions, [.status])

        desk.status = "notConnected"
        let unsigned = await open(sample: false, isSigned: false)
        unsigned.connect()
        await assertQuiet()
        XCTAssertEqual(desk.actions, [.status, .status])
    }

    func testALockedStoreIsReadAgainOnlyWhenAsked() async {
        desk.status = "locked"
        desk.refusals[.status] = ChatGPTDesk.failure("credentialStoreLocked", "unlock")
        let page = await open()
        XCTAssertEqual(page.state?.error?.recovery, .unlock)
        XCTAssertNil(page.problem, "The message is shown once")
        await assertQuiet()
        desk.signIn()
        page.unlock()
        await idle(page)
        XCTAssertEqual(page.state?.status, .ready)
    }

    // MARK: Using the plan

    func testAModelIsCheckedOnlyWhenAsked() async {
        desk.signIn()
        desk.models = nil
        let page = await open()
        page.check()
        page.preview()
        page.listModels()
        await idle(page)
        XCTAssertEqual(desk.actions, [.status, .models])
        page.preview()
        await assertQuiet()
        page.check()
        page.check()
        await idle(page)
        XCTAssertEqual(desk.actions, [.status, .models, .verify], "Two clicks send one message")
        XCTAssertEqual(desk.commands.last?.consent, true)
        XCTAssertEqual(page.choice?.verified, true)
    }

    func testPreviewCanExpireBeforeTheTimerStarts() async throws {
        desk.signIn()
        var host = desk.host()
        host.now = { [desk] in
            let time = desk.clock
            // The Mac sleeps after the preview is displayed, before the timer gets CPU time.
            if let expires = desk.preview?["expiresAt"] as? Int, expires > desk.unix {
                desk.clock = Date(timeIntervalSince1970: Double(expires))
            }
            return time
        }
        let page = ChatGPTPage(account: account(), host: host)
        page.open()
        defer { page.close() }
        await idle(page)
        let preview = try await review(page)
        await wait { page.now >= preview.expiry || !self.desk.waits.isEmpty }
        XCTAssertGreaterThanOrEqual(page.now, preview.expiry)
        XCTAssertTrue(desk.waits.isEmpty)
        page.approve(preview)
        await assertQuiet()
        XCTAssertFalse(desk.actions.contains(.approve))
    }

    func testOnlyTheTextOnScreenCanBeSent() async throws {
        desk.signIn()
        let page = await open()
        let old = try await review(page)
        page.goal = .decline
        XCTAssertNil(page.review)
        page.approve(old)
        let expired = try await review(page)
        XCTAssertEqual(expired.goal, .decline)
        page.approve(old)
        await pass(300)
        await wait { page.now >= expired.expiry }
        page.approve(expired)
        await assertQuiet()
        XCTAssertFalse(desk.actions.contains(.approve))

        let current = try await review(page)
        page.approve(current)
        page.approve(current)
        await wait { page.unfinished != nil }
        XCTAssertEqual(desk.commands.filter { $0.action == .approve }.map(\.previewId), [current.id])
        XCTAssertEqual(page.sent, current)
        page.close()
    }

    func testFinalTextReplacesTheUnfinishedTextAndKeepsEdits() async throws {
        desk.signIn()
        let page = await open()
        page.approve(try await review(page))
        await wait { page.unfinished == "" }
        desk.pauses = []
        desk.parts = [desk.part(delta: "Hi ", cursor: 3, more: true), desk.part(delta: "Mara", cursor: 7)]
        await wait { page.unfinished == "Hi Mara" }
        XCTAssertNil(page.suggestion, "Unfinished text can't be edited")
        XCTAssertEqual(desk.pauses, [.milliseconds(150)], "Waiting text is read at once")
        desk.draft = desk.part("completed", text: "Hi Mara, that works.")
        desk.parts = [desk.part("completed", text: "Hi Mara, that works.")]
        await wait { page.suggestion != nil && page.step == nil }
        XCTAssertNil(page.unfinished)
        XCTAssertEqual(desk.commands.filter { $0.action == .poll }.map(\.cursor), [nil, 3, 7])

        page.suggestion?.text = "Hi Mara, Friday works."
        page.setLimits(maxRequests: 30)
        await idle(page)
        XCTAssertEqual(page.suggestion?.text, "Hi Mara, Friday works.")
        XCTAssertEqual(page.suggestion?.example, .venueBooking)
        page.dropDraft()
        await idle(page)
        XCTAssertNil(page.suggestion)
        XCTAssertNil(desk.draft, "It doesn't come back with the page")
        await assertQuiet()
    }

    func testAStoppedOrFailedDraftLeavesNoText() async throws {
        desk.signIn()
        let page = await open()
        page.approve(try await review(page))
        await wait { page.unfinished == "" }
        desk.parts = [desk.part(delta: "Hi", cursor: 2)]
        await wait { page.unfinished == "Hi" }
        page.dropDraft()
        XCTAssertNil(page.unfinished)
        // It was already complete when the user stopped it.
        desk.parts = [desk.part("completed", text: "Hi Mara")]
        await idle(page)
        await assertQuiet()
        XCTAssertNil(page.suggestion)
        XCTAssertNil(page.problem)

        desk.parts = []
        page.approve(try await review(page))
        await wait { page.unfinished == "" }
        let failed = desk.part("failed", error: ChatGPTDesk.failure("interrupted", "retry"))
        (desk.draft, desk.parts) = (failed, [failed])
        await wait { page.problem != nil && page.step == nil }
        XCTAssertEqual(page.problem?.failure.kind, "interrupted")
        XCTAssertNil(page.unfinished)
        XCTAssertNil(page.review, "The approval is spent")

        // A draft the page can't follow, or one that never ends, doesn't go on unseen.
        for part in [["id": "other"], [:]] as [ChatGPTDesk.JSON] {
            page.approve(try await review(page))
            await wait { page.unfinished == "" }
            desk.clock += 210
            desk.parts = [part.merging(desk.part()) { first, _ in first }]
            await wait { page.problem != nil && page.step == nil }
            XCTAssertNil(page.unfinished)
            XCTAssertEqual(desk.draft?["phase"] as? String, "cancelled")
        }
        await assertQuiet()
    }

    func testChangingModelsClearsTheOldTestMessageAndDoesNotSpendARequest() async {
        desk.signIn(checked: false)
        let page = await open(sample: false)
        var refusal = ChatGPTDesk.failure("protocol", "report")
        refusal["reason"] = "content_type"
        refusal["requestId"] = "private-request-id"
        desk.refusals[.verify] = refusal
        page.check()
        await idle(page)
        XCTAssertEqual(page.modelIssue, "Spoke couldn’t read the reply. Refresh the list or try another model.")
        page.selectModel("missing")
        XCTAssertEqual(page.model, "model-a")
        XCTAssertNotNil(page.modelIssue)
        page.selectModel("model-b")
        XCTAssertNil(page.modelIssue)
        XCTAssertEqual(page.model, "model-b")
        XCTAssertEqual(desk.actions, [.status, .verify])
    }

    func testChangingModelsCannotSkipARetryDelay() async {
        desk.signIn(checked: false)
        let page = await open(sample: false)
        desk.refusals[.verify] = ChatGPTDesk.failure("busy", "retry", after: 20)
        page.check()
        await idle(page)
        page.selectModel("model-b")
        XCTAssertEqual(page.model, "model-a")
        XCTAssertFalse(page.canSpend(at: .model))
        await pass(20)
        await wait { page.canSpend(at: .model) }
        page.selectModel("model-b")
        XCTAssertEqual(page.model, "model-b")
        XCTAssertTrue(page.canSpend(at: .model))
        XCTAssertEqual(desk.actions, [.status, .verify])
    }

    func testNothingIsSentWhileRequestsAreHeld() async throws {
        desk.signIn()
        let page = await open()
        page.model = "model-b"
        for (state, block) in [("paused", ChatGPTPage.Block.paused), ("capReached", .capReached(20)), ("limitReached", .limitReached),
                               ("notEligible", .notEligible), ("waitUntil", .waiting(desk.clock + 60))] {
            desk.usage?["state"] = state
            desk.usage?["waitUntil"] = desk.unix + 60
            page.reload()
            await idle(page)
            XCTAssertEqual(page.block, block)
            page.check()
        }
        XCTAssertFalse(desk.actions.contains(.verify))
        // The wait ends by itself.
        await pass(60)
        await wait { page.block == nil }
        page.check()
        await idle(page)
        XCTAssertEqual(desk.actions.last, .verify)
    }

    func testARefusalKeepsTheApprovalAndWaitsItsTurn() async throws {
        desk.signIn()
        let page = await open()
        let preview = try await review(page)
        desk.refusals[.approve] = ChatGPTDesk.failure("busy", "retry", after: 20)
        page.approve(preview)
        await idle(page)
        XCTAssertEqual(page.problem?.place, .example)
        XCTAssertEqual(page.review, preview, "The approval is still good")
        page.approve(preview)
        XCTAssertEqual(desk.actions.filter { $0 == .approve }.count, 1)
        desk.refusals = [:]
        await pass(20)
        await wait { page.canSpend(at: .example) }
        page.approve(preview)
        await wait { page.unfinished != nil }
        page.close()
    }

    func testTheLastLimitWinsEvenAfterThePageCloses() async {
        desk.signIn()
        let page = await open()
        desk.held = [.setUsage]
        page.setLimits(maxRequests: 21)
        await wait { desk.actions.last == .setUsage }
        page.setLimits(maxRequests: 22)
        page.setLimits(paused: true)
        XCTAssertEqual(page.block, .paused, "Pausing counts at once")
        page.close()
        desk.held = []
        await idle(page)
        let saved = desk.commands.filter { $0.action == .setUsage }
        XCTAssertEqual(saved.map(\.maxRequests), [21, 22])
        XCTAssertEqual(saved.map(\.paused), [false, true])
        XCTAssertEqual(page.limits, .init(paused: true, maxRequests: 22))
    }

    func testAClickWaitsForALimitBeingSaved() async {
        desk.signIn()
        let page = await open()
        desk.held = [.setUsage]
        page.setLimits(maxRequests: 5)
        page.preview()
        page.preview()
        XCTAssertEqual(page.step, .previewing)
        await wait { desk.actions.last == .setUsage }
        await assertQuiet()
        desk.held = []
        await idle(page)
        XCTAssertNotNil(page.review)
        XCTAssertEqual(page.limits.maxRequests, 5)
        XCTAssertEqual(desk.actions, [.status, .setUsage, .preview])

        page.setLimits(maxRequests: 6)
        page.resumeRequests()
        await idle(page)
        XCTAssertEqual(desk.actions.suffix(2), [.setUsage, .resumeUsage])
    }

    func testClosingEndsEveryWaitButSigningOutFinishes() async throws {
        desk.signIn()
        let page = await open()
        page.model = "model-b"
        desk.held = [.verify, .disconnect]
        page.check()
        await wait { desk.actions.last == .verify }
        page.close()
        await idle(page)
        XCTAssertEqual(desk.actions, [.status, .verify, .status], "The stopped check leaves only a look at the state")
        await assertQuiet()

        page.open()
        await idle(page)
        page.signOut()
        await wait { desk.actions.last == .disconnect }
        page.close()
        desk.held = []
        await idle(page)
        XCTAssertEqual(page.state?.status, .signedOut)

        desk.status = "notConnected"
        page.open()
        await idle(page)
        page.connect()
        await wait { !desk.opened.isEmpty && page.step == nil }
        page.close()
        await assertQuiet()
        XCTAssertEqual(desk.signIn?["phase"] as? String, "waiting", "The browser can still finish it")
    }
}
#endif
