import XCTest
@testable import Spoke

final class AccountSettingsTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000)

    private func account(_ id: String = "one", provider: MailProvider = .gmail, sample: Bool = false) -> MailAccount {
        MailAccount(id: id, provider: provider, email: "\(id)@example.test", name: "", aliases: [], signature: "", sample: sample)
    }

    @MainActor
    func testNewMessageAfterTryingSamplesUsesOnlyConnectedSendersInAllAccounts() {
        let mail = Workspace()
        let work = account("work", sample: true)
        let personal = account("personal", provider: .graph, sample: true)
        let connected = account("first", provider: .imap)
        let other = account("second", provider: .pop3)
        XCTAssertTrue(mail.newMessageAccounts.isEmpty)
        mail.accounts = [work, personal]
        XCTAssertEqual(mail.newMessageAccounts, [work, personal])
        XCTAssertEqual(mail.mailboxName(work), "Work")
        mail.accounts.append(connected)
        XCTAssertEqual(mail.newMessageAccounts, [connected])
        XCTAssertEqual(mail.mailboxName(work), "Work · Sample")
        XCTAssertEqual(MailAccount.inboxLabels(mail.accounts)["work"], "Work · Sample")
        mail.accounts.append(other)
        XCTAssertEqual(mail.newMessageAccounts, [connected, other])
        mail.accountId = other.id
        XCTAssertEqual(mail.newMessageAccounts, [other])
        mail.accountId = work.id
        XCTAssertEqual(mail.newMessageAccounts, [work])
        XCTAssertEqual(mail.searchScope, "Work · Sample")
        mail.accounts.removeAll { $0.id == work.id }
        XCTAssertTrue(mail.newMessageAccounts.isEmpty)
        mail.accountId = nil
        XCTAssertEqual(mail.newMessageAccounts, [connected, other])
    }

    private func offer(for id: String = "one", expiresAt: Int64 = 2_000) -> AddressChange {
        AddressChange(accountId: id, previousAddress: "\(id)@example.test", newAddress: "new@example.test",
                      challenge: "challenge", expiresAt: expiresAt)
    }

    private func status(failed: Int) -> MailStatus {
        MailStatus(incomplete: false, offline: false, localAI: false, deviceModel: nil, pending: 0, failed: failed,
                   conflicts: [], retryAfter: nil)
    }

    @MainActor
    func testBlockedInboxTakesPriorityOverAFailedChangeInAnotherMailbox() throws {
        let mail = Workspace()
        let gmail = account()
        let outlook = account("two", provider: .graph)
        mail.accounts = [gmail, outlook]
        mail.mailFailures[gmail.id] = status(failed: 1)
        mail.syncFailed(outlook, MailFailure(code: "unauthorized"))
        let issue = try XCTUnwrap(mail.visibleSyncIssue)
        XCTAssertEqual(issue.account, outlook)
        XCTAssertEqual(mail.visibleSyncIssues.map(\.account), [outlook, gmail])
        let other = try XCTUnwrap(mail.visibleSyncIssues.last)
        mail.openSyncSettings(other)
        XCTAssertEqual(mail.syncSettingsAccount, gmail.id)
        mail.sheet = nil
        mail.openSyncSettings(issue)
        XCTAssertEqual(mail.syncSettingsAccount, outlook.id)
        mail.sheet = nil
        mail.accountId = gmail.id
        XCTAssertEqual(mail.visibleSyncIssues.map(\.account), [gmail])
        mail.accountId = nil
        mail.mailFailures.removeAll()
        mail.openSyncSettings(other)
        XCTAssertNil(mail.sheet)
        XCTAssertEqual(mail.visibleSyncIssue?.account, outlook)
    }

    func testAttentionLeadsWithTheStepThatUnblocksTheAccount() {
        let issue = "Sign in again to resume syncing."
        XCTAssertEqual(AccountAttention.summary(for: account(), offer: offer(), issue: issue, status: status(failed: 2), now: now),
                       "Review the address change.")
        XCTAssertEqual(AccountAttention.summary(for: account(), offer: nil, issue: issue, status: status(failed: 2), now: now), issue)
        XCTAssertEqual(AccountAttention.summary(for: account(), offer: nil, issue: nil, status: status(failed: 1), now: now),
                       "One change needs attention.")
        XCTAssertEqual(AccountAttention.summary(for: account(), offer: nil, issue: nil, status: status(failed: 2), now: now),
                       "2 changes need attention.")
        XCTAssertNil(AccountAttention.summary(for: account(), offer: nil, issue: nil, status: status(failed: 0), now: now))
    }

    func testAnUnusableAddressOfferNeverHidesTheSyncIssue() {
        let issue = "Couldn’t refresh this account. Try again."
        for (account, offer) in [(account(), offer(expiresAt: 999)), (account(), offer(for: "two")),
                                 (account(sample: true), offer()), (account(provider: .imap), offer())] {
            XCTAssertEqual(AccountAttention.summary(for: account, offer: offer, issue: issue, status: nil, now: now), issue)
        }
    }

    func testOnlyConfiguredBrowserSignInsAreOffered() {
        XCTAssertEqual(ConnectionRoutes(offers: { _ in true }).providers, [.gmail, .graph])
        XCTAssertEqual(ConnectionRoutes(offers: { $0 == .graph }).providers, [.graph])
        XCTAssertTrue(ConnectionRoutes(offers: { $0.isStandard }).providers.isEmpty)
    }
}
