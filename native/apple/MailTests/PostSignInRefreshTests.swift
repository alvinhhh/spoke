#if os(macOS)
import XCTest
@testable import Spoke

/// A page can start with the old sign-in while the browser is open and only be
/// refused after the new one is saved. That late answer says nothing about the
/// new sign-in, so it must not leave the mailbox asking for another.
@MainActor
final class PostSignInRefreshTests: XCTestCase {
    /// Refuses the old sign-in, but only once the test lets that page finish.
    @MainActor
    private final class Provider {
        enum SignIn: Equatable { case old, new }
        struct Read: Equatable {
            let account: String
            let signIn: SignIn
        }

        var signIn = SignIn.old
        private(set) var reads = [Read]()
        private var held: CheckedContinuation<Void, Never>?
        var isHoldingPage: Bool { held != nil }

        func page(_ account: MailAccount) async throws -> ProviderResult {
            // Like a request in flight, a page keeps the sign-in it started with.
            let used = signIn
            reads.append(Read(account: account.id, signIn: used))
            guard used == .old else { return ProviderResult(more: false, changed: 0, incomplete: false) }
            await withCheckedContinuation { held = $0 }
            throw MailFailure(code: "unauthorized")
        }

        func finishOldPage() {
            held?.resume()
            held = nil
        }
    }

    func testGmailReadsAgainWhenAnOldPageIsRefusedAfterSignIn() async throws {
        try await checkOldPageRefusedAfterSignIn(to: .gmail, whileReading: .graph)
    }

    /// Outlook already remembers a request made while its page is in flight.
    func testOutlookReadsAgainWhenAnOldPageIsRefusedAfterSignIn() async throws {
        try await checkOldPageRefusedAfterSignIn(to: .graph, whileReading: .gmail)
    }

    func testIMAPChecksTheNewPasswordAfterAnOldPageIsRefused() async throws {
        try await checkOldPageRefusedAfterSignIn(to: .imap, whileReading: .gmail)
    }

    func testPOPChecksTheNewPasswordAfterAnOldPageIsRefused() async throws {
        try await checkOldPageRefusedAfterSignIn(to: .pop3, whileReading: .graph)
    }

    private func checkOldPageRefusedAfterSignIn(to renewed: MailProvider, whileReading other: MailProvider) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        // No vault, client or window: nothing here can reach a real sign-in.
        mail.useTestAccountHost(AccountHost(
            vault: .unavailable,
            client: { _ in throw MailFailure(code: "registration") },
            presenter: { throw MailFailure(code: "signInWindow") }))
        mail.engine = try await MailEngine.open(
            directory: directory, key: Data(repeating: 41, count: 32).base64EncodedString())
        try await mail.installSample()
        mail.loading = false
        try await ready("sample mail") { !mail.fetching && !mail.messages.isEmpty }
        mail.accounts = mail.accounts.enumerated().map { index, account in
            MailAccount(id: account.id, provider: index == 0 ? renewed : other, email: account.email,
                        name: "", aliases: [], signature: "", sample: false)
        }
        let target = try XCTUnwrap(mail.accounts.first)
        let reading = try XCTUnwrap(mail.accounts.dropFirst().first)

        // Read a conversation in the other mailbox, away from the default row.
        mail.chooseAccount(reading.id)
        try await ready("the other mailbox") {
            mail.accountId == reading.id && !mail.fetching && !mail.rows.isEmpty && !mail.messages.isEmpty
        }
        let thread = try XCTUnwrap(mail.rows.last).id
        mail.open(thread)
        try await ready("the open conversation") { mail.messages.last?.threadId == thread.threadId }

        // The sign-in expired, and a timed check began while the browser was open.
        mail.syncFailed(target, MailFailure(code: "unauthorized"))
        XCTAssertTrue(mail.accountChoiceStatus(target).needsSignIn)
        let provider = Provider()
        defer { provider.finishOldPage() }
        mail.refresh(only: [target.id], intent: .automatic) { _, account, _, _ in
            try await provider.page(account)
        }
        try await ready("the old page") { provider.isHoldingPage }
        XCTAssertTrue(mail.checkingInbox(target))

        // signIn(keepInbox:) needs the provider to verify the address, so stand in
        // for its return: the new sign-in is saved, then it makes this same call.
        provider.signIn = .new
        try mail.finishSignIn(target, existing: target, keepInbox: true)
        XCTAssertEqual(provider.reads, [.init(account: target.id, signIn: .old)],
                       "The old page is still in flight")

        provider.finishOldPage()
        // A follow-up starts in the same turn that ends this refresh, so an idle
        // workspace means that none is coming.
        try await ready("the refresh to end") { !mail.syncing }
        try await ready("the inbox to settle") { !mail.fetching }

        XCTAssertEqual(provider.reads, [.init(account: target.id, signIn: .old), .init(account: target.id, signIn: .new)],
                       "The refresh requested by sign-in must run once the old page ends")
        XCTAssertNil(mail.syncIssues[target.id], "A refusal of the old sign-in must not outlive the new one")
        XCTAssertFalse(mail.accountChoiceStatus(target).needsSignIn)
        XCTAssertFalse(mail.checkingInbox(target))

        XCTAssertEqual(mail.accountId, reading.id)
        XCTAssertEqual(mail.selection, thread)
        XCTAssertEqual(mail.messages.last?.threadId, thread.threadId)
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == reading.id })
        XCTAssertNil(mail.syncIssues[reading.id])
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.failure)
        await mail.engine?.shutdown()
    }

    private func ready(_ state: String, _ predicate: @MainActor () -> Bool,
                       file: StaticString = #filePath, line: UInt = #line) async throws {
        let until = ContinuousClock.now.advanced(by: .seconds(30))
        while !predicate() {
            if ContinuousClock.now >= until {
                XCTFail("Timed out waiting for \(state)", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }
}
#endif
