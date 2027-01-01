import XCTest
@testable import Spoke

@MainActor
final class MailCoverageTests: XCTestCase {
    private func account(_ id: String) -> MailAccount {
        MailAccount(id: id, provider: .gmail, email: "\(id)@example.test", name: "", aliases: [],
                    signature: "", sample: false)
    }

    private func status(_ pending: Bool?, messages: Int? = nil, incomplete: Bool = true,
                        offline: Bool = false, retryAfter: Int64? = nil) -> MailStatus {
        MailStatus(incomplete: incomplete, offline: offline, localAI: false,
                   historyPending: pending, historyMessages: messages, deviceModel: nil,
                   pending: 0, failed: 0, conflicts: [], retryAfter: retryAfter)
    }

    func testMissingFieldsAndIsolatedGapsStayQuietWithoutClaimingInboxZero() throws {
        let mail = Workspace()
        let home = account("home")
        mail.accounts = [home]
        mail.loading = false
        mail.connected = true
        mail.incomplete = true
        let json = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[]}"#
        let legacy = try JSONDecoder().decode(MailStatus.self, from: Data(json.utf8))
        for gap in [legacy, status(false, messages: 22)] {
            mail.noteLastCheck(gap, for: home)
            XCTAssertNil(mail.coverageMessage)
            XCTAssertTrue(mail.visibleHistory.isEmpty)
            XCTAssertEqual(mail.coverageNote(home), "Some mail may be missing on this device.")
            XCTAssertFalse(mail.canVerifyInboxClear)
            XCTAssertTrue(mail.searchCoverageIncomplete)
        }
    }

    func testAllAccountsAndSelectedAccountUseOnlyPendingMailboxes() throws {
        let mail = Workspace()
        let home = account("home"), work = account("work"), other = account("other")
        mail.accounts = [home, work, other]
        mail.incomplete = true
        mail.noteLastCheck(status(false), for: home)
        let json = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[],"historyPending":true,"historyMessages":31}"#
        mail.noteLastCheck(try JSONDecoder().decode(MailStatus.self, from: Data(json.utf8)), for: work)
        mail.noteLastCheck(status(true), for: other)
        XCTAssertEqual(mail.visibleHistory, [work, other])
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · 31 messages on device")
        XCTAssertEqual(mail.coverageNote(other), "Older mail pending")
        mail.openHistorySettings()
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil
        mail.accountId = home.id
        XCTAssertTrue(mail.visibleHistory.isEmpty)
        mail.accountId = other.id
        XCTAssertEqual(mail.visibleHistory, [other])
        mail.openHistorySettings()
        XCTAssertEqual(mail.syncSettingsAccount, other.id)
    }

    func testCombinedCountNeverAddsVerifiedMessagesToStoredMessages() {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        func count() -> String? {
            Workspace.HistoryProgress.combinedCount(mail.visibleHistory.compactMap { mail.historyProgress($0) })
        }
        var a = status(true, messages: 31)
        var b = status(true, messages: 52)
        mail.noteLastCheck(a, for: work)
        mail.noteLastCheck(status(true), for: home)
        XCTAssertNil(count())
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(count(), "83 on device")
        a.historyChecked = 10
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(count(), "83 on device")
        b.historyChecked = 3
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(count(), "13 checked")
        b.historyChecked = Int.max
        mail.noteLastCheck(b, for: home)
        XCTAssertNil(count())
        mail.noteLastCheck(status(false, incomplete: false), for: home)
        XCTAssertNil(count())
    }

    func testOneFailedFolderLeadsToItsAccountWhileOtherMailKeepsArriving() {
        let mail = Workspace()
        let home = account("home"), work = account("work")
        mail.accounts = [home, work]
        mail.incomplete = true
        var stalled = status(false)
        stalled.historyStalled = true
        mail.noteLastCheck(stalled, for: work)
        mail.noteLastCheck(status(true, messages: 20), for: home)
        XCTAssertEqual(mail.visibleHistory, [home, work])
        XCTAssertEqual(mail.historyProgress(home)?.count, "20 messages on device")
        XCTAssertEqual(mail.coverageNote(work), "Some folders couldn’t update")
        mail.openHistorySettings()
        XCTAssertEqual(mail.syncSettingsAccount, work.id)
        mail.noteLastCheck(status(false, incomplete: false), for: work)
        XCTAssertEqual(mail.visibleHistory, [home])
    }

    func testAStalledFolderDoesNotHideImportProgressInTheSameAccount() {
        let mail = Workspace()
        let work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        var listing = status(true, messages: 34)
        listing.historyStalled = true
        mail.noteLastCheck(listing, for: work)
        XCTAssertEqual(mail.visibleHistory, [work])
        XCTAssertEqual(mail.historyProgress(work)?.inboxTitle, "Older mail")
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · 34 messages on device · Some folders couldn’t update")
    }

    func testRecheckShowsWorkEvenWhenCacheSizeDoesNotChange() throws {
        var checking = status(true, messages: 500)
        checking.historyChecked = 1
        let first = try XCTUnwrap(MailStatus.Coverage(checking))
        XCTAssertEqual(Workspace.HistoryProgress(coverage: first, blocked: false, refreshing: true, at: .now)?.note,
                       "Rechecking mail · 1 message checked")
        checking.historyChecked = 20
        let later = try XCTUnwrap(MailStatus.Coverage(checking))
        XCTAssertEqual(Workspace.HistoryProgress(coverage: later, blocked: false, refreshing: false, at: .now)?.note,
                       "Mail recheck pending · 20 messages checked")
        XCTAssertEqual(Workspace.HistoryProgress(coverage: later, blocked: true, refreshing: true, at: .now)?.state, .paused)
    }

    func testProgressCanSettleWithOrWithoutAnotherGap() {
        let mail = Workspace()
        let home = account("home")
        mail.accounts = [home]
        mail.incomplete = true
        for total in [0, 1, 50] {
            mail.noteLastCheck(status(true, messages: total), for: home)
            XCTAssertEqual(mail.historyProgress(home)?.messages, total)
            XCTAssertEqual(mail.historyProgress(home)?.state, .pending)
        }
        mail.noteLastCheck(status(false), for: home)
        XCTAssertTrue(mail.visibleHistory.isEmpty)
        XCTAssertNotNil(mail.coverageNote(home))
        mail.noteLastCheck(status(false, incomplete: false), for: home)
        XCTAssertNil(mail.coverageNote(home))
        XCTAssertTrue(mail.incomplete)
    }

    func testFailedAndHeldMailboxesNeverLookActive() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let pending = status(true, messages: 1)
        mail.noteLastCheck(pending, for: work)
        mail.noteLastCheck(pending, for: home)
        mail.syncing = true
        mail.syncFailed(work, MailFailure(code: "unauthorized"))
        XCTAssertEqual(mail.visibleSyncIssue?.account, work)
        XCTAssertEqual(mail.coverageNote(work), "Older mail paused · 1 message on device")
        XCTAssertEqual(mail.historyProgress(home)?.state, .pending)
        XCTAssertEqual(mail.visibleHistory, [home])
        mail.syncSucceeded(work, ProviderResult(more: true, changed: 0, incomplete: true))
        XCTAssertEqual(mail.historyProgress(work)?.state, .pending)
        let now = Date(timeIntervalSince1970: 100)
        for held in [status(true, offline: true), status(true, retryAfter: 200)] {
            let coverage = try XCTUnwrap(MailStatus.Coverage(held))
            XCTAssertEqual(Workspace.HistoryProgress(coverage: coverage, blocked: false, refreshing: true, at: now)?.state, .paused)
        }
        let coverage = try XCTUnwrap(MailStatus.Coverage(pending))
        XCTAssertEqual(Workspace.HistoryProgress(coverage: coverage, blocked: false, refreshing: true, at: now)?.state, .refreshing)
        let idle = Workspace.HistoryProgress(coverage: coverage, blocked: false, refreshing: false, at: now)
        let active = Workspace.HistoryProgress(coverage: coverage, blocked: false, refreshing: true, at: now)
        XCTAssertEqual(idle?.inboxTitle, active?.inboxTitle)
        XCTAssertEqual(idle?.inboxTitle, "Older mail")
        XCTAssertEqual(Workspace.HistoryProgress(coverage: coverage, blocked: true, refreshing: true, at: now)?.state, .paused)
    }

    func testProviderHoldPausesHistoryButSendingFailureAloneDoesNot() {
        let mail = Workspace()
        let work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        var status = status(true, messages: 24)
        status.outgoingError = "smtpLogin"
        mail.noteLastCheck(status, for: work)
        let result = ProviderResult(more: true, changed: 0, incomplete: true, outgoingError: "smtpLogin")
        mail.syncSucceeded(work, result)
        XCTAssertNotNil(mail.visibleSyncIssue)
        XCTAssertEqual(mail.historyProgress(work)?.state, .pending)
        mail.syncFailed(work, MailFailure(code: "rateLimited"), status: status)
        XCTAssertEqual(mail.historyProgress(work)?.state, .paused)
        XCTAssertTrue(mail.visibleHistory.isEmpty)
    }

    func testSearchAndOfflineWarningsTakePrecedence() {
        let mail = Workspace()
        let home = account("home")
        mail.accounts = [home]
        mail.incomplete = true
        mail.noteLastCheck(status(true), for: home)
        mail.query = "receipt"
        XCTAssertTrue(mail.visibleHistory.isEmpty)
        XCTAssertEqual(mail.coverageMessage, "Results may be incomplete.")
        XCTAssertTrue(mail.searchCoverageIncomplete)
        mail.offline = true
        XCTAssertEqual(mail.coverageMessage, "Offline. Showing cached mail.")
        mail.query = ""
        XCTAssertTrue(mail.visibleHistory.isEmpty)
        XCTAssertEqual(mail.coverageMessage, "Offline. Showing cached mail.")
        mail.offline = false
        XCTAssertEqual(mail.visibleHistory, [home])
    }

    func testReusedIdentifierAndLateStatusCannotReviveOldProgress() {
        let mail = Workspace()
        let old = account("work")
        let replacement = MailAccount(id: old.id, provider: .graph, email: "new@example.test",
                                      name: "", aliases: [], signature: "", sample: false)
        mail.accounts = [old]
        mail.incomplete = true
        mail.noteLastCheck(status(true, messages: 123), for: old)
        mail.accounts = [replacement]
        mail.noteLastCheck(status(true, messages: 456), for: old)
        XCTAssertNil(mail.coverageNote(replacement))
        XCTAssertTrue(mail.visibleHistory.isEmpty)
    }
}
