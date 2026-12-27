import XCTest
@testable import Spoke

private let account = MailAccount(
    id: "work", provider: .graph, email: "alex@northwind.example", name: "Alex Chen",
    aliases: ["studio@northwind.example"], signature: "", sample: true)

private struct Ignored: Decodable, Sendable {}

/// Stands in for Rust. Answers each operation with fixed JSON and records the exact requests.
/// An operation without an answer is refused as invalid.
private final class StandIn: StyleEngine, @unchecked Sendable {
    private let lock = NSLock()
    private var answers: [String: String]
    private var recorded: [String] = []

    init(_ answers: [String: String]) { self.answers = answers }

    var requests: [String] { lock.withLock { recorded } }
    func answer(_ op: String, with json: String?) { lock.withLock { answers[op] = json } }

    func extensionOptionalCall<Q: Encodable & Sendable, T: Decodable & Sendable>(
        _ command: Q, lane: MailEngine.Lane
    ) async throws -> T? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        let request = try encoder.encode(command)
        let op = (try JSONSerialization.jsonObject(with: request) as? [String: Any])?["op"] as? String
        let json = lock.withLock {
            recorded.append(String(decoding: request, as: UTF8.self))
            return op.flatMap { answers[$0] }
        }
        guard let json else { throw MailFailure(code: "invalid") }
        return json == "null" ? nil : try JSONDecoder().decode(T.self, from: Data(json.utf8))
    }

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(
        _ command: Q, lane: MailEngine.Lane
    ) async throws -> T {
        guard let reply: T = try await extensionOptionalCall(command, lane: lane) else { throw MailFailure(code: "invalid") }
        return reply
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {
        let _: Ignored? = try await extensionOptionalCall(command, lane: lane)
    }
}

private func message(
    _ id: String = "m", account: String = "work", from: String = "alex@northwind.example",
    to: [String] = ["maya@paper.example"], cc: [String] = [], body: String = "Hey Maya,\n\nThanks.",
    labels: [String] = [], folder: String = "sent"
) -> MailMessage {
    MailMessage(
        id: id, accountId: account, threadId: "t", internetId: "", inReplyTo: "", references: [], from: from,
        senderName: "", subject: "", body: body, revision: "1", to: to, cc: cc, at: 0, attachments: [],
        labels: labels, unread: false, starred: false, folder: folder)
}

private func example(_ id: String = "m", to: [String] = ["maya@paper.example"], cc: [String] = []) throws -> StyleExample {
    try XCTUnwrap(StyleExample(message(id, to: to, cc: cc), account: account))
}

private let everyone = #"{"accountId":"work","recipient":null,"greeting":"hi","paragraphBreak":true,"examples":["hi","none","hi"]}"#
private let maya = #"{"accountId":"work","recipient":"maya@paper.example","greeting":"hey","paragraphBreak":false,"examples":["hey"]}"#

private func saved(_ profiles: String...) -> String { #"{"greeting":"hi","profiles":[\#(profiles.joined(separator: ","))]}"# }

private func assistant(_ account: String = "work", enabled: Bool = true, limit: Int = 5) -> String {
    #"{"accountId":"\#(account)","route":"local","predraft":{"enabled":\#(enabled),"paused":false,"#
        + #""dailyLimit":\#(limit),"excludedSenders":["registry.example"],"day":20000,"used":2,"seen":[1]}}"#
}

@MainActor
final class StyleSettingsTests: XCTestCase {
    private func store(_ answers: [String: String]) -> (StyleStore, StandIn) {
        let engine = StandIn(answers)
        return (StyleStore(engine: engine, account: account), engine)
    }

    // MARK: Storing changes

    func testQuickChangesAreStoredOneAtATimeAndEndWithTheLast() async {
        var written: [Int] = []
        var finishFirst: CheckedContinuation<Void, Never>?
        let setting = StoredSetting(0) { next in
            written.append(next)
            if next == 1 { await withCheckedContinuation { finishFirst = $0 } }
        }
        setting.value = 1
        while finishFirst == nil { await Task.yield() }
        setting.value = 2
        setting.value = 3
        XCTAssertEqual(written, [1])
        XCTAssertTrue(setting.isSaving)
        finishFirst?.resume()
        let succeeded = await setting.settle()
        XCTAssertTrue(succeeded)
        XCTAssertEqual(written, [1, 3])
        XCTAssertEqual(setting.value, 3)
        XCTAssertFalse(setting.isSaving)
    }

    func testAFailedWritePutsBackWhatIsStored() async {
        var works = false
        let setting = StoredSetting("stored") { _ in if !works { throw MailFailure(code: "storage") } }
        setting.value = "new"
        XCTAssertEqual(setting.value, "new", "A change shows at once")
        var succeeded = await setting.settle()
        XCTAssertFalse(succeeded)
        XCTAssertEqual(setting.value, "stored")
        XCTAssertNotNil(setting.failure)

        works = true
        setting.value = "new"
        succeeded = await setting.settle()
        XCTAssertTrue(succeeded)
        XCTAssertEqual(setting.value, "new")
        XCTAssertNil(setting.failure)
    }

    func testAChangeMadeDuringAFailingWriteIsStillStored() async {
        var fail: CheckedContinuation<Void, Error>?
        let setting = StoredSetting(0) { next in
            if next == 1 { try await withCheckedThrowingContinuation { fail = $0 } }
        }
        setting.value = 1
        while fail == nil { await Task.yield() }
        setting.value = 2
        fail?.resume(throwing: MailFailure(code: "storage"))
        let succeeded = await setting.settle()
        XCTAssertTrue(succeeded)
        XCTAssertEqual(setting.value, 2)
    }

    func testRevertingAnInFlightCorrectionStillNeedsAWrite() async {
        var written: [StyleGreeting] = []
        var resume: CheckedContinuation<Void, Never>?
        let setting = StoredSetting(StyleGreeting.hi) { next in
            written.append(next)
            if next == .hey { await withCheckedContinuation { resume = $0 } }
        }
        setting.value = .hey
        while resume == nil { await Task.yield() }
        setting.value = .hi
        XCTAssertTrue(setting.isSaving)
        resume?.resume()
        _ = await setting.settle()
        XCTAssertEqual(written, [.hey, .hi])
        XCTAssertFalse(setting.isSaving)
    }

    // MARK: Choosing examples

    func testOnlyMailSentFromThisAccountCanBeAnExample() {
        let usable = [
            message(), message(from: "Alex <STUDIO@northwind.example>"), message(labels: ["SENT"], folder: "archive"),
        ]
        for mail in usable { XCTAssertNotNil(StyleExample(mail, account: account)) }
        // Rust refuses the whole selection for any one of these.
        let unusable = [
            message(account: "personal"), message(from: "maya@paper.example"), message(folder: "inbox"), message(body: " \n"),
            message(labels: ["SENT"], folder: "Trash"), message(labels: ["SENT"], folder: "drafts"),
            message(labels: ["DRAFT"]), message(labels: ["TRASH"]), message(labels: ["SPAM"]),
        ]
        for mail in unusable { XCTAssertNil(StyleExample(mail, account: account)) }
    }

    func testAnExampleShowsOnlyWhatThePersonWrote() throws {
        let quote = "On 3 June, maya@paper.example wrote:\n> The quote is USD 650."
        let short = message(body: "Hey Maya,\n\nThanks.\n\n-- \nAlex Chen\n\n" + quote)
        let shown = try XCTUnwrap(StyleExample(short, account: account))
        XCTAssertEqual(shown.text, "Hey Maya,\n\nThanks.")
        XCTAssertEqual(shown.opening, shown.text)
        XCTAssertNil(StyleExample(message(body: quote), account: account))

        let long = (1...9).map { "Line \($0)" }.joined(separator: "\n")
        let cut = try XCTUnwrap(StyleExample(message(body: long), account: account))
        XCTAssertEqual(cut.text, long)
        XCTAssertEqual(cut.opening, (1...6).map { "Line \($0)" }.joined(separator: "\n"))
    }

    func testAPersonIsOfferedOnlyWhileEveryExampleWentToThemAlone() throws {
        var selection = ExampleSelection()
        XCTAssertNil(selection.person)
        selection.toggle(try example("a", to: ["Maya <MAYA@paper.example>"]))
        selection.toggle(try example("b"))
        XCTAssertEqual(selection.person, "maya@paper.example")
        var copied = message("bcc")
        copied.bcc = ["june@field.example"]
        let others = [
            try XCTUnwrap(StyleExample(copied, account: account)),
            try example("c", to: ["june@field.example"]),
            try example("d", cc: ["june@field.example"]),
            try example("e", to: ["maya@paper.example", "june@field.example"]),
        ]
        for other in others {
            selection.toggle(other)
            XCTAssertNil(selection.person)
            selection.toggle(other)
            XCTAssertEqual(selection.person, "maya@paper.example")
        }
    }

    func testSwappingTheExamplesNeverPicksSomeoneElse() throws {
        var selection = ExampleSelection()
        let toMaya = try example("a")
        selection.toggle(toMaya)
        XCTAssertNil(selection.audience)
        selection.picked = "maya@paper.example"
        XCTAssertEqual(selection.audience, "maya@paper.example")
        selection.toggle(try example("b", to: ["june@field.example"]))
        XCTAssertNil(selection.audience)
        selection.toggle(toMaya)
        XCTAssertEqual(selection.person, "june@field.example")
        XCTAssertNil(selection.audience)
    }

    func testASelectionStopsAtTheLimitButCanStillShrink() throws {
        var selection = ExampleSelection()
        for id in 0...ExampleSelection.limit { selection.toggle(try example("\(id)")) }
        XCTAssertEqual(selection.examples.count, ExampleSelection.limit)
        XCTAssertTrue(selection.isFull)
        selection.toggle(try example("0"))
        XCTAssertEqual(selection.examples.count, ExampleSelection.limit - 1)
    }

    func testAConversationOffersOnlyThePersonsOwnMessages() async throws {
        let thread = [message("in", from: "maya@paper.example", folder: "inbox"), message("out")]
        let json = String(decoding: try JSONEncoder().encode(thread), as: UTF8.self)
        let (store, engine) = store(["thread": json, "list": #"{"rows":[],"more":true,"incomplete":false,"offline":false,"version":1}"#])
        let offered = try await store.examples(in: "t")
        XCTAssertEqual(offered.map(\.id), ["out"])
        let page = try await store.sent(from: 40)
        XCTAssertTrue(page.more)
        XCTAssertEqual(engine.requests, [
            #"{"accountId":"work","op":"thread","threadId":"t"}"#,
            #"{"accountId":"work","limit":40,"offset":40,"op":"list","view":"sent"}"#,
        ])
    }

    func testSentRowsAndChosenIDsCannotCrossAccounts() async throws {
        let foreignRow = #"{"accountId":"personal","threadId":"t","sender":"Alex","subject":"Private","preview":"Example","at":0,"unread":false,"starred":false,"count":1,"hasAttachments":false,"folder":"sent","category":"","reason":""}"#
        let page = #"{"rows":[\#(foreignRow)],"more":false,"incomplete":false,"offline":false,"version":1}"#
        let (store, engine) = store(["list": page])
        do {
            _ = try await store.sent(from: 0)
            XCTFail("Another account’s sent mail was offered")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "wrongAccount")
        }
        let personal = MailAccount(id: "personal", provider: .graph, email: "alex@home.example", name: "Alex",
                                   aliases: [], signature: "", sample: true)
        let old = try XCTUnwrap(StyleExample(message(account: personal.id, from: personal.email), account: personal))
        do {
            try await store.learn(from: [old], for: nil)
            XCTFail("An old message ID was reused on the current account")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "wrongAccount")
        }
        XCTAssertEqual(engine.requests.count, 1)
    }

    // MARK: Writing style

    func testLearningSendsTheChosenMessagesWithConsentAndReadsTheResult() async throws {
        let (store, engine) = store(["style": maya, "getStyle": saved(maya, everyone)])
        try await store.learn(from: [example("a"), example("b")], for: "maya@paper.example")
        XCTAssertEqual(store.styles?.map(\.value.recipient), [nil, "maya@paper.example"], "Everyone comes first")
        try await store.learn(from: [example("a")], for: nil)
        XCTAssertEqual(engine.requests, [
            #"{"accountId":"work","consent":true,"messageIds":["a","b"],"op":"style","recipient":"maya@paper.example"}"#,
            #"{"accountId":"work","op":"getStyle"}"#,
            #"{"accountId":"work","consent":true,"messageIds":["a"],"op":"style"}"#,
            #"{"accountId":"work","op":"getStyle"}"#,
        ])
    }

    func testAnEditSendsTheWholeProfile() async throws {
        let (store, engine) = store(["getStyle": saved(everyone, maya), "editStyle": maya])
        await store.loadStyles()
        XCTAssertEqual(store.styles?.map(\.value.counts), ["2 Hi, 1 none", "1 Hey"])
        store.styles?.last?.value.greeting = .hello
        let finished = await store.finish()
        XCTAssertTrue(finished)
        XCTAssertEqual(engine.requests.last, #"{"accountId":"work","op":"editStyle","profile":{"accountId":"work","#
            + #""examples":["hey"],"greeting":"hello","paragraphBreak":false,"recipient":"maya@paper.example"}}"#)
    }

    func testExampleCountsPutNoneLastOnATie() throws {
        let json = everyone.replacingOccurrences(of: #"["hi","none","hi"]"#, with: #"["none","hello"]"#)
        XCTAssertEqual(try JSONDecoder().decode(StyleProfile.self, from: Data(json.utf8)).counts, "1 Hello, 1 none")
    }

    func testClearingErasesEveryGreeting() async throws {
        let (store, engine) = store(["getStyle": saved(everyone, maya)])
        await store.loadStyles()
        do {
            try await store.clear()
            XCTFail("The refusal was not reported")
        } catch {}
        XCTAssertEqual(store.styles?.count, 2)
        engine.answer("clearStyle", with: "null")
        try await store.clear()
        XCTAssertEqual(store.styles?.count, 0)
        XCTAssertEqual(engine.requests.last, #"{"accountId":"work","op":"clearStyle"}"#)
    }

    func testUnreadableProfilesCanStillBeErased() async throws {
        let (store, engine) = store(["getStyle": #"{"profiles":[{}]}"#, "clearStyle": "null"])
        XCTAssertFalse(store.canClear)
        await store.loadStyles()
        XCTAssertNil(store.styles)
        XCTAssertTrue(store.canClear)
        try await store.clear()
        XCTAssertEqual(engine.requests.last, #"{"accountId":"work","op":"clearStyle"}"#)
        XCTAssertFalse(store.stylesFailed)
        XCTAssertFalse(store.canClear)
        XCTAssertEqual(store.styles?.count, 0)
    }

    func testClearErrorDoesNotLeaveErasedProfilesOnScreen() async {
        let (store, engine) = store(["getStyle": saved(maya)])
        await store.loadStyles()
        engine.answer("getStyle", with: "null")
        do {
            try await store.clear()
            XCTFail("The history error was not reported")
        } catch {}
        XCTAssertEqual(store.styles?.count, 0)
        XCTAssertFalse(store.isClearing)
        XCTAssertFalse(store.canClear)
    }

    // MARK: Reading

    func testNothingSavedIsNotAFailure() async {
        let (store, engine) = store(["getStyle": "null"])
        await store.loadStyles()
        XCTAssertEqual(store.styles?.count, 0)
        XCTAssertFalse(store.stylesFailed)
        engine.answer("getStyle", with: nil)
        await store.loadStyles()
        XCTAssertNil(store.styles, "An old list would look current")
        XCTAssertTrue(store.stylesFailed)
    }

    func testUnreadPredraftsCannotBeEdited() async {
        let (store, engine) = store([:])
        await store.loadPredraft()
        XCTAssertNil(store.predraft, "Saving defaults would erase the stored exclusions")
        XCTAssertTrue(store.predraftFailed)
        store.entry = "list.example"
        await store.exclude()
        XCTAssertEqual(engine.requests, [#"{"accountId":"work","op":"getAI"}"#])
    }

    func testAnotherAccountsSettingsAreNotShown() async {
        let foreign = maya.replacingOccurrences(of: "work", with: "personal")
        let (store, engine) = store(["getStyle": saved(everyone), "getAI": assistant()])
        await store.loadStyles()
        await store.loadPredraft()
        XCTAssertNotNil(store.styles)
        XCTAssertNotNil(store.predraft)
        engine.answer("getStyle", with: saved(everyone, foreign))
        engine.answer("getAI", with: assistant("personal"))
        await store.loadStyles()
        await store.loadPredraft()
        XCTAssertNil(store.styles)
        XCTAssertNil(store.predraft)
    }

    // MARK: Pre-drafts

    func testEveryPredraftChangeKeepsTheOtherValues() async {
        let (store, engine) = store(["getAI": assistant(), "setPredraft": "null"])
        await store.loadPredraft()
        store.predraft?.value.paused = true
        let finished = await store.finish()
        XCTAssertTrue(finished)
        XCTAssertEqual(engine.requests.last, #"{"accountId":"work","dailyLimit":5,"enabled":true,"#
            + #""excludedSenders":["registry.example"],"op":"setPredraft","paused":true}"#)
    }

    func testTurningOnPredraftsStartsWithAUsableLimit() async {
        let (store, engine) = store(["getAI": assistant(enabled: false, limit: 0)])
        await store.loadPredraft()
        XCTAssertEqual(store.predraft?.value.dailyLimit, 10)
        XCTAssertEqual(engine.requests.count, 1, "Reading stores nothing")
        // Zero with pre-drafts on is somebody's choice, so it shows as it is.
        engine.answer("getAI", with: assistant(limit: 0))
        await store.loadPredraft()
        XCTAssertEqual(store.predraft?.value.dailyLimit, 0)
    }

    func testFinishingStoresASenderThatWasTypedButNotAdded() async {
        let (store, _) = store(["getAI": assistant(), "setPredraft": "null"])
        await store.loadPredraft()
        for typed in [" News <news@list.example> ", "@field.example", "REGISTRY.example"] {
            store.entry = typed
            XCTAssertFalse(store.isFinished)
            let finished = await store.finish()
            XCTAssertTrue(finished)
            XCTAssertTrue(store.isFinished)
        }
        XCTAssertEqual(store.predraft?.value.excludedSenders, ["registry.example", "news@list.example", "@field.example"])
    }

    func testARefusedSenderGoesBackInTheField() async {
        let (store, engine) = store(["getAI": assistant()])
        await store.loadPredraft()
        // The first two are caught here. Rust refuses the last.
        for typed in ["someone", "a@b.example, c@d.example", "-bad.example"] {
            store.entry = typed
            let finished = await store.finish()
            XCTAssertFalse(finished)
            XCTAssertEqual(store.entry, typed)
            XCTAssertTrue(store.entryRefused)
            XCTAssertEqual(store.predraft?.value.excludedSenders, ["registry.example"])
        }
        XCTAssertEqual(engine.requests.count, 2)
        store.entry = "good.example"
        XCTAssertFalse(store.entryRefused)
    }
}
