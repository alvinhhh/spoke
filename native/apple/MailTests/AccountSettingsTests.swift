import XCTest
@testable import Spoke

final class AccountSettingsTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_000)

    private func account(_ id: String = "one", provider: MailProvider = .gmail, sample: Bool = false) -> MailAccount {
        MailAccount(id: id, provider: provider, email: "\(id)@example.test", name: "", aliases: [], signature: "", sample: sample)
    }

    @MainActor
    func testHeadingDistinguishesOneMailboxFromACombinedInboxWithoutChangingTheFilter() {
        let mail = Workspace()
        let work = account("alex", provider: .graph)
        let home = account("alex+personal")
        mail.accounts = [work]
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.mailboxHeading, work.email)
        XCTAssertEqual(mail.displayedAccount(mail.sidebarAccountId), work)
        XCTAssertNil(mail.displayedAccount("removed"))
        XCTAssertNil(mail.selectedAccount)

        mail.accounts.append(home)
        XCTAssertEqual(mail.mailboxHeading, "All accounts")
        XCTAssertNil(mail.displayedAccount(mail.sidebarAccountId))
        mail.accountId = home.id
        XCTAssertEqual(mail.mailboxHeading, home.email)
        mail.accounts.reverse()
        XCTAssertEqual(mail.mailboxHeading, home.email)
    }

    func testPickerIdentifiesCustomProvidersWithoutRepeatingTheTitleOrAddress() {
        let work = account(provider: .graph)
        XCTAssertEqual(work.pickerProvider(beside: "Work"), "Outlook")
        XCTAssertEqual(work.reconnectLabel, "Sign in again to one@example.test with Microsoft")
        XCTAssertNil(work.pickerProvider(beside: " outlook "))
        XCTAssertNil(work.pickerProvider(beside: "Microsoft"))
        XCTAssertEqual(account().pickerProvider(beside: "Work"), "Gmail")
        XCTAssertNil(account().pickerProvider(beside: "Google"))
        XCTAssertNil(account(sample: true).pickerProvider(beside: "Personal"))
        XCTAssertNil(account(provider: .imap).pickerProvider(beside: "Other"))
        for (provider, address) in [(MailProvider.gmail, "one@GMAIL.com"), (.graph, "one@outlook.jp")] {
            let direct = MailAccount(id: "one", provider: provider, email: address, name: "Work",
                                     aliases: [], signature: "", sample: false)
            XCTAssertNil(direct.pickerProvider(beside: "Work"))
            XCTAssertEqual(direct.reconnectLabel, "Sign in again to \(address)")
        }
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

    private func status(failed: Int, retryAfter: Int64? = nil) -> MailStatus {
        MailStatus(incomplete: false, offline: false, localAI: false, deviceModel: nil, pending: 0, failed: failed,
                   conflicts: [], retryAfter: retryAfter)
    }

    @MainActor
    func testTimedRefreshWithoutHistoryShowsTheInboxDeadlineInsteadOfAnAccountWarning() throws {
        let mail = Workspace(), work = account(), home = account("home")
        mail.accounts = [home, work]
        let limit = MailFailure(code: "rateLimited")
        let due = now.addingTimeInterval(30)
        mail.syncFailed(work, limit, status: status(failed: 0, retryAfter: 1_030), now: now)
        XCTAssertEqual(mail.syncIssues[work.id], limit.errorDescription)
        let inbox = try XCTUnwrap(mail.syncIssuesInScope(at: now).first)
        XCTAssertEqual(inbox.symbol, "clock")
        XCTAssertEqual(inbox.pause, due)
        let label = try XCTUnwrap(inbox.pauseLabel)
        XCTAssertNil(mail.settingsAttention(work, at: now))
        XCTAssertNil(mail.accountChoiceStatus(work, at: now).warning)
        XCTAssertEqual(mail.accountChoiceStatus(work, at: now).spoken, label)
        XCTAssertNil(mail.accountChoiceStatus(home, at: now).pause)
        XCTAssertNil(mail.accountChoiceStatus(work, at: due).pause)
        XCTAssertNil(mail.settingsAttention(work, at: due))
        XCTAssertTrue(mail.syncIssuesInScope(at: due).isEmpty)

        mail.syncFailed(work, MailFailure(code: "unauthorized"), now: due)
        XCTAssertEqual(mail.settingsAttention(work, at: due), MailFailure(code: "unauthorized").errorDescription)
        XCTAssertEqual(mail.accountChoiceStatus(work, at: due).warning, "Sign in again")
        let retry = due.addingTimeInterval(1)
        mail.syncFailed(work, limit, now: retry)
        XCTAssertNil(mail.settingsAttention(work, at: retry))
        XCTAssertEqual(mail.accountSyncStatus(work, at: retry)?.pause, retry.addingTimeInterval(SyncRecovery.fallback))
    }

    @MainActor
    func testCombinedInboxShowsActionableChangesBeforeScheduledRetries() {
        let mail = Workspace(), held = account(), work = account("work"), home = account("home")
        mail.accounts = [held, work, home]
        mail.syncFailed(held, MailFailure(code: "rateLimited"), status: status(failed: 0, retryAfter: 1_030), now: now)
        mail.mailFailures[work.id] = status(failed: 1)
        mail.syncFailed(home, MailFailure(code: "unauthorized"), now: now)
        XCTAssertEqual(mail.syncIssuesInScope(at: now).map(\.account), [home, work, held])
        XCTAssertEqual(mail.syncIssuesInScope(at: now.addingTimeInterval(30)).map(\.account), [home, work])
        for status in [nil, status(failed: 0, retryAfter: 999)] {
            mail.syncFailed(held, MailFailure(code: "rateLimited"), status: status, now: now)
            XCTAssertNil(mail.settingsAttention(held, at: now))
            XCTAssertEqual(mail.syncIssuesInScope(at: now).map(\.account), [home, work, held])
            XCTAssertEqual(mail.syncIssuesInScope(at: now).last?.symbol, "clock")
            XCTAssertEqual(mail.syncIssuesInScope(at: now.addingTimeInterval(SyncRecovery.fallback)).map(\.account), [home, work])
        }
    }

    @MainActor
    func testTimedRefreshDoesNotHideChangesAddressReviewOrFailedSending() {
        let mail = Workspace(), work = account()
        mail.accounts = [work]
        var held = status(failed: 1, retryAfter: 1_030)
        mail.syncFailed(work, MailFailure(code: "rateLimited"), status: held, now: now)
        XCTAssertEqual(mail.settingsAttention(work, at: now), "One change needs attention.")
        XCTAssertEqual(mail.syncIssuesInScope(at: now).first?.message, "One change needs attention.")
        mail.addressChanges[work.id] = offer()
        XCTAssertEqual(mail.settingsAttention(work, at: now), "Review the address change.")
        XCTAssertEqual(mail.accountChoiceStatus(work, at: now).warning, "Review address")
        XCTAssertNil(mail.accountChoiceStatus(work, at: now).pause)
        mail.addressChanges[work.id] = nil
        held.outgoingError = "smtpLogin"
        mail.syncFailed(work, MailFailure(code: "rateLimited"), status: held, now: now)
        XCTAssertEqual(mail.settingsAttention(work, at: now), MailFailure(code: "smtpLogin").errorDescription)
        XCTAssertEqual(mail.settingsAttention(work, at: now.addingTimeInterval(31)), MailFailure(code: "smtpLogin").errorDescription)
    }

    @MainActor
    func testPickerKeepsTheCheckWithTheAffectedMailboxAndSkipsSampleMail() {
        let mail = Workspace()
        let work = account("work", provider: .graph)
        let home = account("home")
        let sample = account("sample", sample: true)
        mail.accounts = [work, home, sample]
        mail.syncFailed(work, MailFailure(code: "unauthorized"))
        mail.mailFailures[home.id] = status(failed: 1)
        mail.syncFailed(sample, MailFailure(code: "offline"))
        XCTAssertEqual(mail.accountChoiceStatus(work).warning, "Sign in again")
        XCTAssertEqual(mail.accountChoiceStatus(work).spoken, MailFailure(code: "unauthorized").errorDescription)
        XCTAssertTrue(mail.accountChoiceStatus(home).spoken.isEmpty)
        XCTAssertTrue(mail.accountChoiceStatus(sample).spoken.isEmpty)
        XCTAssertTrue(mail.accountChoiceStatus(nil).spoken.isEmpty)
        mail.syncFailed(work, MailFailure(code: "offline"))
        XCTAssertEqual(mail.accountChoiceStatus(work).warning, "Offline")
        mail.accounts = [home]
        XCTAssertTrue(mail.accountChoiceStatus(work).spoken.isEmpty)
    }

    @MainActor
    func testLateStatusReadCannotReplaceANewerInboxCheckWithHistory() throws {
        let mail = Workspace()
        let work = account("work", provider: .graph)
        mail.accounts = [work]
        var progress = status(failed: 0)
        progress.inboxCheckedAt = 900
        mail.noteLastCheck(progress, for: work, at: now)
        let time = try XCTUnwrap(mail.accountChoiceStatus(work, at: now).checked)
        progress.inboxCheckedAt = 500
        mail.noteLastCheck(progress, for: work, at: now)
        XCTAssertEqual(mail.accountChoiceStatus(work, at: now).checked, time)
        progress.inboxCheckedAt = nil
        progress.lastSyncedAt = 990
        mail.syncFailed(work, MailFailure(code: "rateLimited"), status: progress, now: now)
        XCTAssertEqual(mail.accountChoiceStatus(work, at: now).checked, time)
        XCTAssertNil(mail.accountChoiceStatus(work, at: now).warning)
        XCTAssertNotNil(mail.accountChoiceStatus(work, at: now).pause)
        XCTAssertNil(mail.accountChoiceStatus(work, at: now.addingTimeInterval(-150)).checked)
    }

    @MainActor
    func testReplacingAnAccountDoesNotReuseThePreviousInboxTime() {
        let mail = Workspace()
        let first = account("work", provider: .graph)
        mail.accounts = [first]
        var status = status(failed: 0)
        status.inboxCheckedAt = 800
        mail.noteLastCheck(status, for: first, at: now)
        XCTAssertNotNil(mail.accountChoiceStatus(first, at: now).checked)
        let replacement = MailAccount(id: first.id, provider: .graph, email: "new@example.test",
                                      name: "", aliases: [], signature: "", sample: false)
        mail.accounts = [replacement]
        mail.noteLastCheck(status, for: first, at: now)
        XCTAssertNil(mail.accountChoiceStatus(replacement, at: now).checked)
    }

    func testPickerOnlyShowsAConfirmedInboxTimeEvenWithARefreshFailure() throws {
        let inbox = MailStatus.Check(date: now.addingTimeInterval(-60), inbox: true)
        let issue = try XCTUnwrap(MailFailure(code: "offline").errorDescription)
        let value = AccountChoiceStatus(check: inbox, issue: issue, at: now)
        XCTAssertEqual(value.checked, inbox.note(at: now))
        XCTAssertEqual(value.warning, "Offline")
        XCTAssertTrue(value.spoken.contains(try XCTUnwrap(value.checked)))
        XCTAssertTrue(value.spoken.contains(issue))
        let retry = AccountChoiceStatus(check: inbox, issue: issue, checking: true, at: now)
        XCTAssertTrue(retry.retrying)
        XCTAssertNil(retry.warning)
        XCTAssertFalse(retry.spoken.contains(issue))
        XCTAssertTrue(retry.spoken.contains("Checking inbox"))
        XCTAssertEqual(retry.checked, value.checked)
        XCTAssertFalse(AccountChoiceStatus(check: inbox, checking: true, at: now).retrying)
        XCTAssertEqual(AccountChoiceStatus(issue: "Sign in again to resume syncing.", checking: true).warning, "Sign in again")
        XCTAssertNil(AccountChoiceStatus(check: inbox, at: now.addingTimeInterval(-120)).checked)
        XCTAssertNil(AccountChoiceStatus(check: .init(date: now, inbox: false), at: now).checked)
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

    @MainActor
    func testFolderAttentionPreservesAccountActionsAndClearsAfterRecovery() {
        let mail = Workspace()
        let work = account()
        mail.accounts = [work]
        var stalled = MailStatus(incomplete: true, offline: false, localAI: false, historyPending: true,
                                 historyMessages: 12, deviceModel: nil, pending: 0, failed: 0,
                                 conflicts: [], retryAfter: nil)
        stalled.historyStalled = true
        mail.noteLastCheck(stalled, for: work, at: now)
        let warning = "Some folders couldn’t update"
        XCTAssertEqual(mail.settingsAttention(work, at: now), warning)
        XCTAssertNil(mail.visibleSyncIssue)
        XCTAssertNil(mail.accountChoiceStatus(work, at: now).warning)

        mail.mailFailures[work.id] = status(failed: 1)
        XCTAssertEqual(mail.settingsAttention(work, at: now), "One change needs attention.")
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.folderIssue, warning)
        let signIn = "Sign in again to resume syncing."
        mail.syncIssues[work.id] = signIn
        XCTAssertEqual(mail.settingsAttention(work, at: now), signIn)
        XCTAssertNil(mail.coverageSummary(work, at: now)?.folderIssue)
        mail.addressChanges[work.id] = offer()
        XCTAssertEqual(mail.settingsAttention(work, at: now), "Review the address change.")
        mail.addressChanges[work.id] = nil
        mail.syncIssues[work.id] = nil
        mail.mailFailures[work.id] = nil
        XCTAssertEqual(mail.settingsAttention(work, at: now), warning)

        stalled.historyStalled = false
        mail.noteLastCheck(stalled, for: work, at: now)
        XCTAssertNil(mail.settingsAttention(work, at: now))
        XCTAssertNil(mail.coverageSummary(work, at: now)?.folderIssue)
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.note, "Older mail pending · 12 messages on device")
    }

    func testAnUnusableAddressOfferNeverHidesTheSyncIssue() {
        let issue = "Couldn’t refresh this account. Try again."
        for (account, offer) in [(account(), offer(expiresAt: 999)), (account(), offer(for: "two")),
                                 (account(sample: true), offer()), (account(provider: .imap), offer())] {
            XCTAssertEqual(AccountAttention.summary(for: account, offer: offer, issue: issue, status: nil, now: now), issue)
        }
    }

    @MainActor
    func testOnlyTheUnchangedExpiredAccountOffersSignInInTheSwitcher() {
        let mail = Workspace()
        let personal = account("home")
        let work = account("work", provider: .graph)
        let sample = account("demo", sample: true)
        let server = account("server", provider: .imap)
        mail.accounts = [personal, work, sample, server]
        mail.loading = false
        mail.connected = true
        mail.accountId = personal.id
        mail.useTestAccountHost(AccountHost(vault: .unavailable, client: { provider in
            guard provider == .graph else { throw MailFailure(code: "registration") }
            return "local-test"
        }, presenter: { throw MailFailure(code: "signInWindow") }))
        func offered(_ row: MailAccount) -> Bool { mail.canRenewInbox(row) }
        XCTAssertFalse(offered(work))
        mail.syncFailed(work, MailFailure(code: "offline"))
        XCTAssertFalse(offered(work))
        for row in [work, sample, server] { mail.syncFailed(row, MailFailure(code: "unauthorized")) }
        XCTAssertTrue(offered(work))
        mail.syncFailed(personal, MailFailure(code: "unauthorized"))
        XCTAssertFalse(offered(personal))
        XCTAssertFalse(offered(sample))
        XCTAssertFalse(offered(server))
        mail.signingIn = true
        XCTAssertFalse(offered(work))
        mail.signingIn = false
        let replacement = MailAccount(id: work.id, provider: work.provider, email: "new@example.test",
                                      name: "New", aliases: [], signature: "", sample: false)
        mail.accounts = [personal, replacement]
        XCTAssertFalse(offered(work))
        XCTAssertFalse(offered(replacement))
        mail.renewInbox(work)
        XCTAssertFalse(mail.signingIn)
        XCTAssertEqual(mail.accountId, personal.id)
        XCTAssertNil(mail.syncIssues[work.id])
    }

    func testOnlyConfiguredBrowserSignInsAreOffered() {
        XCTAssertEqual(ConnectionRoutes(offers: { _ in true }).providers, [.gmail, .graph])
        XCTAssertEqual(ConnectionRoutes(offers: { $0 == .graph }).providers, [.graph])
        XCTAssertTrue(ConnectionRoutes(offers: { $0.isStandard }).providers.isEmpty)
    }
}
