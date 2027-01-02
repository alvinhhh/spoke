import XCTest
@testable import Spoke

@MainActor
final class MailCoverageTests: XCTestCase {
    private func account(_ id: String, provider: MailProvider = .gmail) -> MailAccount {
        MailAccount(id: id, provider: provider, email: "\(id)@example.test", name: "", aliases: [],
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
            XCTAssertNil(mail.historyNotice)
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
        XCTAssertEqual(mail.historyNotice?.accounts, [work, other])
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · 31 messages on device")
        XCTAssertEqual(mail.coverageNote(other), "Older mail pending")
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil
        mail.accountId = home.id
        XCTAssertNil(mail.historyNotice)
        mail.accountId = other.id
        XCTAssertEqual(mail.historyNotice?.accounts, [other])
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.syncSettingsAccount, other.id)
    }

    func testFinishedMailboxStaysOutOfTheCombinedCountWhileItsStatusLoads() {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        mail.noteLastCheck(status(true, messages: 40), for: work)
        mail.noteLastCheck(status(true, messages: 4), for: home)
        mail.syncFailed(work, MailFailure(code: "unauthorized"))
        XCTAssertEqual(mail.historyNotice?.accounts, [home])

        // The list and status reads can complete after the final sync page.
        let last = ProviderResult(more: false, changed: 12, incomplete: false)
        mail.syncSucceeded(work, last)
        XCTAssertNil(mail.coverageNote(work))
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
        XCTAssertEqual(mail.historyNotice?.destination, home.id)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "4 on device")
        mail.noteLastCheck(status(false, incomplete: false), for: work)
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
        mail.syncSucceeded(home, last)
        XCTAssertNil(mail.historyNotice)
        XCTAssertTrue(mail.incomplete, "The list still has to confirm its own coverage")
    }

    func testOnlyAnExplicitCompleteReadCanSettleProgressBeforeTheNextStatus() {
        let mail = Workspace()
        let home = account("home")
        mail.accounts = [home]
        mail.incomplete = true
        mail.noteLastCheck(status(true, messages: 8), for: home)
        for page in [
            ProviderResult(more: false, changed: 0, incomplete: nil),
            ProviderResult(more: false, changed: 0, incomplete: true),
            ProviderResult(more: false, changed: 0, incomplete: false, partial: true),
        ] {
            mail.syncSucceeded(home, page)
            XCTAssertEqual(mail.historyNotice?.accounts, [home])
        }
        mail.repliesChecked(home, ProviderResult(more: false, changed: 0, incomplete: false), status: nil)
        XCTAssertNil(mail.historyNotice)
    }

    func testCombinedNoticeSeparatesRechecksFromImportsAndKeepsCountsInSettings() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        var a = status(true, messages: 31)
        var b = status(true, messages: 52)
        mail.noteLastCheck(a, for: work)
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyNotice?.title, "Older mail in 2 accounts")
        XCTAssertNil(mail.historyNotice?.name)
        a.historyChecked = 10
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(mail.historyNotice?.title, "Mail history in 2 accounts")
        XCTAssertEqual(mail.coverageNote(work), "Mail recheck pending · 10 messages checked")
        b.historyChecked = 3
        mail.noteLastCheck(b, for: home)
        let notice = try XCTUnwrap(mail.historyNotice)
        XCTAssertEqual(notice.title, "Mail recheck in 2 accounts")
        XCTAssertNil(notice.destination)
        b.historyChecked = Int.max
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyNotice, notice)
        mail.noteLastCheck(status(false, incomplete: false), for: home)
        XCTAssertEqual(mail.historyNotice?.title, "Mail recheck")
        XCTAssertEqual(mail.historyNotice?.destination, work.id)
        mail.noteLastCheck(status(false, incomplete: false), for: work)
        XCTAssertNil(mail.historyNotice)
    }

    func testAllAccountsSeparatesDisconnectionFromSignInAndHealthyHistory() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        let json = #"{"rows":[],"version":3,"more":false,"incomplete":true,"offline":false,"offlineAccounts":["work"]}"#
        mail.applyCoverage(try JSONDecoder().decode(MailPage.self, from: Data(json.utf8)))
        mail.noteLastCheck(status(true), for: work)
        mail.noteLastCheck(status(true), for: home)
        XCTAssertEqual(mail.historyNotice?.name, home.shortName)
        XCTAssertNil(mail.coverageMessage)
        XCTAssertTrue(mail.searchCoverageIncomplete)
        XCTAssertEqual(mail.visibleSyncIssue?.account, work)
        XCTAssertEqual(mail.visibleSyncIssue?.symbol, "wifi.slash")
        mail.syncFailed(work, MailFailure(code: "unauthorized"))
        XCTAssertEqual(mail.visibleSyncIssue?.symbol, "exclamationmark.triangle")
        XCTAssertEqual(mail.historyNotice?.destination, home.id)
        mail.syncSucceeded(work, ProviderResult(more: true, changed: 0, incomplete: true))
        // Sync finishes before the coalesced list read comes back.
        XCTAssertFalse(mail.offlineAccounts.contains(work.id))
        XCTAssertNil(mail.visibleSyncIssue)
        XCTAssertEqual(mail.historyNotice?.accounts, [work, home])
        mail.applyCoverage(MailPage(rows: [], more: false, incomplete: true, offline: false, version: 4))
        XCTAssertNil(mail.visibleSyncIssue)
        XCTAssertEqual(mail.historyNotice?.accounts, [work, home])
    }

    func testMultipleStallsDoNotTargetAnUnrelatedImporter() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home"), other = account("other")
        mail.accounts = [home, work, other]
        mail.incomplete = true
        var stalled = status(true)
        stalled.historyStalled = true
        mail.noteLastCheck(status(true), for: home)
        mail.noteLastCheck(stalled, for: work)
        mail.noteLastCheck(stalled, for: other)
        let notice = try XCTUnwrap(mail.historyNotice)
        XCTAssertEqual(notice.title, "Folder sync issues in 2 accounts")
        XCTAssertEqual(notice.accounts, [work, other])
        XCTAssertNil(notice.name)
        XCTAssertEqual(notice.destination, work.id)
        mail.openHistorySettings(notice)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.syncSettingsAccount, work.id)
        XCTAssertEqual(mail.accountsInSettings, [work, other, home])
        XCTAssertNil(mail.accountId)
        #if os(macOS)
        XCTAssertEqual(SettingsPage.opening(mail).account, work.id)
        XCTAssertNil(SettingsPage.detailsToReveal(mail, at: .now))
        #endif
        mail.sheet = nil
        XCTAssertEqual(mail.accountsInSettings, mail.accounts)
        let progress = try XCTUnwrap(mail.historyRows(at: .now).last?.notice)
        XCTAssertEqual(progress.accounts, [home, work, other])
        mail.openHistorySettings(progress)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil
        mail.noteLastCheck(status(true), for: work)
        mail.openHistorySettings(notice)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.syncSettingsAccount)
        XCTAssertEqual(mail.historyNotice?.destination, other.id)
        mail.noteLastCheck(stalled, for: work)
        XCTAssertEqual(mail.historyNotice, notice)
        mail.accountId = other.id
        mail.openHistorySettings(notice)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.historyNotice?.name)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.syncSettingsAccount, other.id)
    }

    func testOneFailedFolderLeadsToItsAccountWhileOtherMailKeepsArriving() throws {
        let mail = Workspace()
        let home = account("home"), work = account("work")
        mail.accounts = [home, work]
        mail.incomplete = true
        var stalled = status(false)
        stalled.historyStalled = true
        mail.noteLastCheck(stalled, for: work)
        mail.noteLastCheck(status(true, messages: 20), for: home)
        let notice = try XCTUnwrap(mail.historyNotice)
        XCTAssertEqual(notice.accounts, [work])
        XCTAssertEqual(notice.title, "Some folders couldn’t update")
        XCTAssertEqual(notice.name, work.shortName)
        XCTAssertTrue(notice.needsAttention)
        XCTAssertEqual(mail.historyProgress(home)?.count, "20 messages on device")
        XCTAssertNil(mail.coverageNote(work))
        XCTAssertEqual(mail.coverageSummary(work, at: .now)?.folderIssue, notice.title)
        XCTAssertEqual(mail.settingsAttention(work), notice.title)
        let rows = mail.historyRows(at: .now)
        XCTAssertEqual(rows.map(\.notice.accounts), [[work], [home]])
        XCTAssertEqual(rows.map(\.count), [nil, "20 on device"])
        let progress = try XCTUnwrap(rows.last)
        mail.openHistorySettings(progress.notice)
        XCTAssertEqual(mail.syncSettingsAccount, home.id)
        mail.sheet = nil
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.syncSettingsAccount, work.id)
        mail.sheet = nil
        mail.noteLastCheck(status(false, incomplete: false), for: work)
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
        XCTAssertEqual(mail.historyNotice?.name, home.shortName)
        mail.openHistorySettings(notice)
        XCTAssertNil(mail.sheet)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.syncSettingsAccount, home.id)
    }

    func testGmailReferenceCountFollowsTheMailboxesBeingChecked() throws {
        let mail = Workspace(), work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let wire = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[],"historyPending":true,"historyMessages":1200,"historyTotal":9100}"#
        var a = try JSONDecoder().decode(MailStatus.self, from: Data(wire.utf8))
        var b = status(true, messages: 15)
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "\(1200.formatted()) on device · \(9100.formatted()) in Gmail")
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · \(1200.formatted()) messages on device · \(9100.formatted()) in Gmail")
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "\(1215.formatted()) on device")
        b.historyTotal = 15
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "\(1215.formatted()) on device · \(9115.formatted()) in Gmail")
        XCTAssertEqual(mail.historyProgress(home)?.count, "15 messages on device")
        b.historyTotal = 100
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "\(1215.formatted()) on device · \(9200.formatted()) in Gmail")
        a.historyChecked = 7
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "7 checked · \(1215.formatted()) on device")
        b.historyChecked = 9
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "16 checked · \(9200.formatted()) in Gmail")
        b.historyTotal = .max
        mail.noteLastCheck(b, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "16 checked")
        mail.accountId = work.id
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "7 checked · \(9100.formatted()) in Gmail")
        a.historyPending = false
        mail.noteLastCheck(a, for: work)
        XCTAssertTrue(mail.historyRows(at: .now).isEmpty)
    }

    func testOnlyPendingGmailListingsWithComparableCountsShowTotals() {
        let mail = Workspace(), work = account("work"), home = account("home", provider: .graph)
        mail.accounts = [work, home]
        mail.incomplete = true
        var a = status(true, messages: 14)
        for invalid in [-1, 0, 12, 14] {
            a.historyTotal = invalid
            mail.noteLastCheck(a, for: work)
            XCTAssertEqual(mail.historyRows(at: .now).first?.count, "14 on device")
        }
        a.historyTotal = 100
        mail.noteLastCheck(a, for: work)
        mail.noteLastCheck(a, for: home)
        XCTAssertEqual(mail.historyRows(at: .now).first?.count, "28 on device")
        XCTAssertEqual(mail.coverageNote(home), "Older mail pending · 14 messages on device")
        a.historyChecked = -1
        mail.noteLastCheck(a, for: work)
        XCTAssertNil(mail.historyProgress(work)?.gmailTotal)
        a.historyChecked = 100
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(mail.historyProgress(work)?.count, "100 messages checked")
    }

    func testCountsStayWithTheirMailboxAndNeverCombineImportsWithRechecks() throws {
        let mail = Workspace(), now = Date.now
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        var a = status(true, messages: 20), b = status(true, messages: 8)
        mail.noteLastCheck(a, for: work)
        mail.noteLastCheck(b, for: home)
        let combined = try XCTUnwrap(mail.historyRows(at: now).first)
        XCTAssertEqual(combined.count, "28 on device")
        XCTAssertTrue(combined.detail.contains("home@example.test · Older mail pending · 8 messages on device"))
        a.historyChecked = 5
        mail.noteLastCheck(a, for: work)
        XCTAssertEqual(mail.historyRows(at: now).first?.count, "5 checked · 28 on device")
        mail.noteLastCheck(status(true), for: home)
        XCTAssertEqual(mail.historyRows(at: now).first?.count, "work@example.test · 5 checked")
        b.historyChecked = 17
        mail.noteLastCheck(b, for: home)
        let checking = try XCTUnwrap(mail.historyRows(at: now).first)
        XCTAssertEqual(checking.count, "22 checked")
        b.historyChecked = .max
        mail.noteLastCheck(b, for: home)
        XCTAssertNil(mail.historyRows(at: now).first?.count)
        mail.openHistorySettings(checking.notice)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil
        mail.accountId = work.id
        XCTAssertEqual(mail.historyRows(at: now).first?.count, "5 checked")
        mail.openHistorySettings(combined.notice)
        XCTAssertNil(mail.sheet)
        mail.accountId = nil
        mail.noteLastCheck(status(true), for: work)
        mail.noteLastCheck(status(true, messages: 8), for: home)
        XCTAssertNil(mail.historyRows(at: now).first?.count)
    }

    func testGmailListingWaitExpiresWithoutChangingTheInboxDestination() throws {
        let mail = Workspace(), work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let until = now.addingTimeInterval(60)
        let time = until.formatted(date: .omitted, time: .standard)
        let json = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[],"historyPending":true,"historyMessages":17,"historyResumeAt":1800000060}"#
        var current = try JSONDecoder().decode(MailStatus.self, from: Data(json.utf8))
        mail.noteLastCheck(current, for: work, at: now)
        let row = try XCTUnwrap(mail.historyRows(at: now).first)
        XCTAssertEqual(row.notice.title, "Older mail")
        XCTAssertEqual(row.count, "17 on device")
        XCTAssertFalse(row.notice.needsAttention)
        XCTAssertEqual(row.refreshAt, until)
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.note, "Older mail resumes after \(time) · 17 messages on device")
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.retryAt, until)
        XCTAssertEqual(mail.coverageSummary(work, at: until)?.note, "Older mail pending · 17 messages on device")
        XCTAssertNil(mail.coverageSummary(work, at: until)?.retryAt)
        XCTAssertEqual(mail.historyRows(at: until).first?.notice, row.notice)
        XCTAssertNil(mail.historyRows(at: until).first?.refreshAt)
        current.historyChecked = 6
        mail.noteLastCheck(current, for: work, at: now)
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.note, "Mail recheck resumes after \(time) · 6 messages checked")
        current.historyStalled = true
        mail.noteLastCheck(current, for: work, at: now)
        XCTAssertTrue(try XCTUnwrap(mail.historyNotice(at: now)).needsAttention)
        XCTAssertNil(mail.coverageSummary(work, at: now)?.retryAt)
        var held = status(true, retryAfter: 1_800_000_080)
        held.historyResumeAt = 1_800_000_060
        mail.noteLastCheck(held, for: work, at: now)
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.note, "Older mail paused")
        XCTAssertNil(mail.historyNotice(at: now))
        for invalid: Int64 in [0, .max, 1_800_000_061] {
            var other = status(true)
            other.historyResumeAt = invalid
            mail.noteLastCheck(other, for: work, at: now)
            XCTAssertNil(mail.coverageSummary(work, at: now)?.retryAt)
        }
    }

    func testAStalledFolderTakesPriorityAndSettingsKeepTheImportProgress() {
        let mail = Workspace()
        let work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        var listing = status(true, messages: 34)
        listing.historyStalled = true
        mail.noteLastCheck(listing, for: work)
        XCTAssertEqual(mail.historyNotice?.accounts, [work])
        XCTAssertEqual(mail.historyNotice?.title, "Some folders couldn’t update")
        XCTAssertEqual(mail.historyProgress(work)?.inboxTitle, "Older mail")
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · 34 messages on device")
        XCTAssertEqual(mail.settingsAttention(work), "Some folders couldn’t update")
        XCTAssertEqual(mail.coverageSummary(work, at: .now)?.folderIssue, mail.settingsAttention(work))
        XCTAssertEqual(mail.historyProgress(work)?.note, "Older mail pending · 34 messages on device · Some folders couldn’t update")
        XCTAssertEqual(mail.historyRows(at: .now).map(\.count), ["34 on device"])
        listing.historyMessages = 58
        mail.noteLastCheck(listing, for: work)
        XCTAssertEqual(mail.historyRows(at: .now).map(\.count), ["58 on device"])
        listing.historyMessages = nil
        mail.noteLastCheck(listing, for: work)
        XCTAssertEqual(mail.historyRows(at: .now).map(\.count), ["Older mail pending"])
        listing.historyPending = false
        mail.noteLastCheck(listing, for: work)
        XCTAssertEqual(mail.historyRows(at: .now).map(\.count), [nil])
    }

    func testAWarningAndATimedPauseKeepProgressInOtherFoldersVisible() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let retry = now.addingTimeInterval(17)
        var warning = status(true, messages: 45)
        warning.historyStalled = true
        warning.historyChecked = 6
        var pause = status(true, messages: 23)
        pause.historyStalled = true
        pause.historyRetryAfter = 1_800_000_017
        mail.noteLastCheck(warning, for: work, at: now)
        mail.noteLastCheck(pause, for: home, at: now)
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.note, "Mail recheck pending · 6 messages checked")
        XCTAssertNil(mail.settingsAttention(home, at: now))
        XCTAssertNil(mail.coverageSummary(home, at: now)?.folderIssue)
        XCTAssertNil(mail.settingsAttention(home, at: retry))
        let rows = mail.historyRows(at: now)
        XCTAssertEqual(rows.map(\.id), [.warning, .progress])
        XCTAssertEqual(rows.map(\.notice.accounts), [[work], [work, home]])
        XCTAssertEqual(rows.map(\.count), [nil, "6 checked · 68 on device"])
        XCTAssertEqual(rows.first?.refreshAt, retry)
        let progress = try XCTUnwrap(rows.last)
        XCTAssertNil(progress.notice.retryAt)
        XCTAssertFalse(progress.notice.needsAttention)
        XCTAssertEqual(progress.notice, mail.historyRows(at: retry).last?.notice)
        mail.openHistorySettings(progress.notice, at: retry)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil
        mail.noteLastCheck(status(false, incomplete: false), for: work, at: now)
        let single = mail.historyRows(at: now)
        XCTAssertEqual(single.map(\.id), [.warning])
        XCTAssertEqual(single.first?.notice.name, home.shortName)
        XCTAssertEqual(single.first?.count, "23 on device")
        XCTAssertEqual(single.first?.notice.retryAt, retry)
        XCTAssertEqual(mail.historyRows(at: retry).map(\.id), [.progress])
        XCTAssertEqual(mail.historyRows(at: retry).first?.count, "23 on device")
        mail.openHistorySettings(try XCTUnwrap(single.first).notice, at: retry)
        XCTAssertNil(mail.sheet)
    }

    func testProviderHoldKeepsFolderAttentionNeutralUntilItEnds() {
        let mail = Workspace()
        let work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let due = now.addingTimeInterval(13)
        var held = status(true, messages: 9, retryAfter: 1_800_000_013)
        held.historyStalled = true
        mail.noteLastCheck(held, for: work, at: now)
        XCTAssertNil(mail.historyNotice(at: now))
        XCTAssertNil(mail.settingsAttention(work, at: now))
        let summary = mail.coverageSummary(work, at: now)
        XCTAssertNil(summary?.folderIssue)
        XCTAssertEqual(summary?.note, "Older mail paused · 9 messages on device")
        XCTAssertEqual(summary?.retryAt, due)
        XCTAssertEqual(mail.settingsAttention(work, at: due), "Some folders couldn’t update")
        XCTAssertEqual(mail.coverageSummary(work, at: due)?.folderIssue, mail.historyNotice(at: due)?.title)
        XCTAssertEqual(mail.coverageSummary(work, at: due)?.note, "Older mail pending · 9 messages on device")
    }

    func testRateLimitFailureReleasesTheFolderWarningAtTheDeadlineWithoutAnotherPull() throws {
        let mail = Workspace(), work = account("work")
        mail.accounts = [work]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let due = now.addingTimeInterval(30)
        var held = status(true, messages: 9, retryAfter: 1_800_000_030)
        held.historyStalled = true
        mail.syncFailed(work, MailFailure(code: "rateLimited"), status: held, now: now)

        let before = due.addingTimeInterval(-1)
        XCTAssertNil(mail.settingsAttention(work, at: before))
        XCTAssertNil(mail.historyNotice(at: before))
        XCTAssertEqual(mail.historyDisplay(at: before).refreshAt, due)
        XCTAssertEqual(mail.coverageSummary(work, at: before)?.retryAt, due)
        XCTAssertEqual(mail.coverageSummary(work, at: before)?.note, "Older mail paused · 9 messages on device")

        let warning = try XCTUnwrap(mail.historyNotice(at: due))
        XCTAssertTrue(warning.needsAttention)
        XCTAssertEqual(warning.title, "Some folders couldn’t update")
        XCTAssertEqual(mail.settingsAttention(work, at: due), warning.title)
        XCTAssertNil(mail.historyDisplay(at: due).refreshAt)
        XCTAssertEqual(mail.coverageSummary(work, at: due)?.note, "Older mail pending · 9 messages on device")
        let later = due.addingTimeInterval(1)
        mail.syncFailed(work, MailFailure(code: "unauthorized"), now: later)
        XCTAssertNil(mail.historyNotice(at: later))
        XCTAssertEqual(mail.settingsAttention(work, at: later), MailFailure(code: "unauthorized").errorDescription)
    }

    #if os(macOS)
    func testOnlyDirectWarningEntryRevealsDetailsBelowALongAccountsList() throws {
        let mail = Workspace(), work = account("work")
        mail.accounts = (0..<24).map { account("home-\($0)") } + [work]
        mail.incomplete = true
        var stalled = status(false)
        stalled.historyStalled = true
        mail.noteLastCheck(stalled, for: work)
        mail.sheet = .accounts
        XCTAssertNil(SettingsPage.detailsToReveal(mail, at: .now))
        mail.sheet = nil
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(SettingsPage.opening(mail).account, work.id)
        XCTAssertEqual(SettingsPage.detailsToReveal(mail, at: .now), work.id)
        mail.sheet = nil
        mail.noteLastCheck(status(true), for: work)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(SettingsPage.opening(mail).account, work.id)
        XCTAssertNil(SettingsPage.detailsToReveal(mail, at: .now))
    }
    #endif

    func testHeldAccountsRejoinProgressWithoutAnotherStatusRead() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let due = now.addingTimeInterval(13)
        let held = status(true, messages: 9, retryAfter: 1_800_000_013)
        mail.noteLastCheck(held, for: work, at: now)
        mail.noteLastCheck(status(true, messages: 4), for: home, at: now)
        let first = mail.historyDisplay(at: now)
        XCTAssertEqual(first.refreshAt, due)
        XCTAssertEqual(first.rows.map(\.notice.accounts), [[home]])
        XCTAssertEqual(first.rows.first?.count, "4 on device")
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.retryAt, due)
        mail.accountId = home.id
        XCTAssertNil(mail.historyDisplay(at: now).refreshAt)
        mail.accountId = work.id
        XCTAssertTrue(mail.historyDisplay(at: now).rows.isEmpty)
        XCTAssertEqual(mail.historyDisplay(at: now).refreshAt, due)
        XCTAssertEqual(mail.historyDisplay(at: due).rows.first?.count, "9 on device")
        mail.accountId = nil
        let both = mail.historyDisplay(at: due)
        XCTAssertEqual(both.rows.map(\.notice.accounts), [[work, home]])
        XCTAssertEqual(both.rows.first?.count, "13 on device")
        XCTAssertNil(both.refreshAt)
        mail.openHistorySettings(try XCTUnwrap(first.rows.first).notice, at: due)
        XCTAssertNil(mail.sheet)
        mail.openHistorySettings(try XCTUnwrap(both.rows.first).notice, at: due)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
    }

    func testFolderDiscoveryWaitDoesNotTurnIntoAnOlderMailImport() throws {
        let mail = Workspace()
        let work = account("work", provider: .graph), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let seconds = Int64(Date.now.timeIntervalSince1970) + 300
        let retry = Date(timeIntervalSince1970: TimeInterval(seconds))
        let json = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[],"historyStalled":true,"historyRetryAfter":\#(seconds),"folderListPaused":true}"#
        var check = try JSONDecoder().decode(MailStatus.self, from: Data(json.utf8))
        mail.noteLastCheck(check, for: work)
        mail.noteLastCheck(status(true, messages: 9), for: home)
        let display = mail.historyDisplay(at: retry.addingTimeInterval(-10))
        let title = "Folder list paused until \(retry.formatted(date: .omitted, time: .shortened))"
        XCTAssertEqual(display.rows.map(\.notice.accounts), [[work], [home]])
        XCTAssertEqual(display.rows.first?.notice.title, title)
        XCTAssertEqual(display.rows.first?.notice.needsAttention, false)
        XCTAssertEqual(display.refreshAt, retry)
        XCTAssertNil(mail.historyProgress(work, at: retry))
        XCTAssertEqual(mail.historyRows(at: retry).map(\.notice.accounts), [[home]])

        var held = status(false, retryAfter: seconds - 240)
        held.historyStalled = true
        held.folderListPaused = true
        held.historyRetryAfter = seconds
        mail.noteLastCheck(held, for: work)
        let earlier = retry.addingTimeInterval(-255)
        let released = retry.addingTimeInterval(-240)
        XCTAssertNil(mail.coverageSummary(work, at: earlier)?.note)
        XCTAssertEqual(mail.historyDisplay(at: earlier).refreshAt, released)
        XCTAssertEqual(mail.historyNotice(at: released)?.title, title)
        XCTAssertEqual(mail.historyDisplay(at: released).refreshAt, retry)

        check.historyPending = true
        mail.noteLastCheck(check, for: work)
        XCTAssertEqual(mail.historyProgress(work, at: retry.addingTimeInterval(-10))?.note, "Older mail pending · \(title)")
        XCTAssertEqual(mail.historyProgress(work, at: retry)?.note, "Older mail pending")
        check.historyRetryAfter = nil
        mail.noteLastCheck(check, for: work)
        XCTAssertEqual(mail.historyProgress(work, at: retry)?.folderIssue, "Some folders couldn’t update")
    }

    func testHistoryPauseDoesNotBlockLiveFoldersOrRequireAttention() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [work, home]
        mail.incomplete = true
        let seconds = Int64(Date.now.timeIntervalSince1970) + 600
        let retry = Date(timeIntervalSince1970: TimeInterval(seconds))
        let time = retry.formatted(date: .omitted, time: .shortened)
        let json = #"{"incomplete":true,"offline":false,"localAI":false,"pending":0,"failed":0,"conflicts":[],"historyStalled":true,"historyRetryAfter":\#(seconds)}"#
        var paused = try JSONDecoder().decode(MailStatus.self, from: Data(json.utf8))
        mail.noteLastCheck(paused, for: work)
        mail.noteLastCheck(status(true, messages: 19), for: home)
        let notice = try XCTUnwrap(mail.historyNotice)
        XCTAssertEqual(notice.accounts, [work])
        XCTAssertFalse(notice.needsAttention)
        XCTAssertEqual(notice.title, "Older mail paused until \(time)")
        XCTAssertEqual(mail.coverageNote(work), notice.title)
        XCTAssertEqual(mail.historyProgress(work, at: retry)?.note, "Older mail pending")
        XCTAssertEqual(mail.coverageNote(home), "Older mail pending · 19 messages on device")

        paused.historyPending = true
        paused.historyMessages = 23
        mail.noteLastCheck(paused, for: work)
        XCTAssertEqual(mail.historyProgress(work)?.state, .pending)
        XCTAssertEqual(mail.historyNotice?.title, "Some folders paused until \(time)")
        XCTAssertEqual(mail.coverageNote(work), "Older mail pending · 23 messages on device · Some folders paused until \(time)")
        XCTAssertEqual(mail.historyProgress(work, at: retry)?.note, "Older mail pending · 23 messages on device")
        mail.noteLastCheck(paused, for: home)
        XCTAssertEqual(mail.historyNotice?.title, "Folders paused in 2 accounts")
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.sheet = nil

        paused.historyRetryAfter = .max
        mail.noteLastCheck(paused, for: home)
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
        XCTAssertEqual(mail.historyNotice?.title, "Some folders couldn’t update")
        XCTAssertTrue(try XCTUnwrap(mail.historyNotice).needsAttention)
        mail.openHistorySettings(notice)
        XCTAssertNil(mail.sheet)
    }

    func testHistoryDeadlineChangesTheDestinationWithoutAnotherPull() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home")
        mail.accounts = [home, work]
        mail.incomplete = true
        let retry = Date(timeIntervalSince1970: 1_800_000_017)
        let before = retry.addingTimeInterval(-0.25)
        var pause = status(false)
        pause.historyStalled = true
        pause.historyRetryAfter = 1_800_000_017
        mail.noteLastCheck(pause, for: work, at: before)
        mail.noteLastCheck(status(true), for: home, at: before)

        let original = try XCTUnwrap(mail.historyNotice(at: before))
        XCTAssertEqual(original.destination, work.id)
        XCTAssertEqual(original.retryAt, retry)
        XCTAssertEqual(mail.coverageSummary(work, at: before)?.retryAt, retry)
        XCTAssertEqual(mail.coverageSummary(work, at: before)?.note, original.title)
        XCTAssertNil(mail.coverageSummary(home, at: before)?.retryAt)

        let current = try XCTUnwrap(mail.historyNotice(at: retry))
        XCTAssertEqual(current.title, "Older mail in 2 accounts")
        XCTAssertEqual(current.accounts, [home, work])
        XCTAssertNil(current.retryAt)
        XCTAssertEqual(mail.coverageSummary(work, at: retry)?.note, "Older mail pending")
        XCTAssertNil(mail.coverageSummary(work, at: retry)?.retryAt)
        mail.openHistorySettings(original, at: retry)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.openHistorySettings(current, at: retry)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
    }

    func testAHiddenPauseStillRejoinsProgressWhenAnotherFolderNeedsAttention() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home"), other = account("other")
        mail.accounts = [work, home, other]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let end = now.addingTimeInterval(11)
        var warning = status(false)
        warning.historyStalled = true
        mail.noteLastCheck(warning, for: work, at: now)
        warning.historyRetryAfter = 1_800_000_011
        mail.noteLastCheck(warning, for: home, at: now)
        mail.noteLastCheck(status(true, messages: 42), for: other, at: now)
        let before = mail.historyRows(at: now)
        XCTAssertEqual(before.map(\.notice.accounts), [[work], [other]])
        XCTAssertEqual(before.first?.refreshAt, end)
        XCTAssertNil(before.first?.notice.retryAt)
        let after = mail.historyRows(at: end)
        XCTAssertEqual(before.map(\.id), after.map(\.id))
        XCTAssertEqual(after.map(\.notice.accounts), [[work], [home, other]])
        XCTAssertNil(after.first?.refreshAt)
        mail.openHistorySettings(try XCTUnwrap(before.last).notice, at: end)
        XCTAssertNil(mail.sheet)
        mail.openHistorySettings(try XCTUnwrap(after.last).notice, at: end)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertNil(mail.syncSettingsAccount)
    }

    func testOnlyVisibleFolderPausesScheduleTheNextHistoryChange() throws {
        let mail = Workspace()
        let work = account("work"), home = account("home"), other = account("other")
        mail.accounts = [work, home, other]
        mail.incomplete = true
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let first = now.addingTimeInterval(11), second = now.addingTimeInterval(19)
        var pause = status(true, messages: 23)
        pause.historyStalled = true
        pause.historyRetryAfter = 1_800_000_019
        mail.noteLastCheck(pause, for: work, at: now)
        pause.historyRetryAfter = 1_800_000_011
        mail.noteLastCheck(pause, for: home, at: now)
        pause.historyRetryAfter = 1_800_000_003
        mail.noteLastCheck(pause, for: other, at: now)
        mail.syncIssues[other.id] = "Sign in again"
        XCTAssertNil(mail.coverageSummary(other, at: now)?.retryAt)
        let combined = try XCTUnwrap(mail.historyNotice(at: now))
        XCTAssertEqual(combined.accounts, [work, home])
        XCTAssertEqual(combined.retryAt, first)
        let remaining = try XCTUnwrap(mail.historyNotice(at: first))
        XCTAssertEqual(remaining.retryAt, second)
        XCTAssertEqual(remaining.destination, work.id)
        XCTAssertNil(mail.historyNotice(at: second)?.retryAt)
        XCTAssertEqual(mail.coverageSummary(work, at: second)?.note, "Older mail pending · 23 messages on device")

        // A rescheduled pause can keep the same caption down to the minute.
        pause.historyRetryAfter = 1_800_000_021
        mail.noteLastCheck(pause, for: work, at: first)
        let rescheduled = try XCTUnwrap(mail.historyNotice(at: first))
        XCTAssertEqual(rescheduled.title, remaining.title)
        XCTAssertEqual(rescheduled.retryAt, second.addingTimeInterval(2))
        mail.openHistorySettings(remaining, at: first)
        XCTAssertNil(mail.sheet)

        mail.syncIssues[other.id] = nil
        pause.historyRetryAfter = .max
        mail.noteLastCheck(pause, for: other, at: now)
        XCTAssertEqual(mail.historyNotice(at: now)?.destination, other.id)
        XCTAssertNil(mail.historyNotice(at: now)?.retryAt)
        mail.accountId = work.id
        XCTAssertEqual(mail.historyNotice(at: now)?.retryAt, rescheduled.retryAt)
        mail.query = "receipt"
        XCTAssertNil(mail.historyNotice(at: now))
        mail.query = ""
        mail.offline = true
        XCTAssertNil(mail.historyNotice(at: now))
        mail.offline = false
        mail.incomplete = false
        XCTAssertNil(mail.historyNotice(at: now))
        XCTAssertEqual(mail.coverageSummary(work, at: now)?.retryAt, rescheduled.retryAt)
    }

    func testHistoryGroupKeepsItsPlaceUntilDismissedButNeverFollowsAReusedLogin() throws {
        let mail = Workspace()
        let other = account("other"), work = account("work"), home = account("home")
        mail.accounts = [other, work, home]
        mail.incomplete = true
        mail.noteLastCheck(status(true), for: work)
        mail.noteLastCheck(status(true), for: home)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.accountsInSettings, [work, home, other])
        XCTAssertEqual(mail.accounts, [other, work, home])
        XCTAssertNil(mail.syncSettingsAccount)
        mail.noteLastCheck(status(false), for: work)
        mail.noteLastCheck(status(true), for: other)
        let renamed = MailAccount(id: home.id, provider: home.provider, email: home.email, name: "Home",
                                  aliases: [], signature: "", sample: false)
        mail.accounts = [other, renamed, work]
        XCTAssertEqual(mail.accountsInSettings, [work, renamed, other])
        let replacement = account(work.id, provider: .graph)
        mail.accounts = [other, replacement, renamed]
        XCTAssertEqual(mail.accountsInSettings, [renamed, other, replacement])
        mail.accounts = [other, work, renamed]
        XCTAssertEqual(mail.accountsInSettings, [renamed, other, work])
        mail.sheet = nil
        mail.sheet = .accounts
        XCTAssertEqual(mail.accountsInSettings, mail.accounts)
        XCTAssertNil(mail.accountId)
    }

    func testSigningBackInFromAWarningKeepsAllAccountsAndTheOtherWarningInView() throws {
        let mail = Workspace()
        let first = account("first"), work = account("work"), home = account("home", provider: .imap)
        mail.accounts = [first, work, home]
        mail.incomplete = true
        mail.noteLastCheck(status(true), for: work)
        mail.noteLastCheck(status(true), for: home)
        mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
        XCTAssertEqual(mail.settingsGroup, [work, home])
        XCTAssertThrowsError(try mail.finishSignIn(first, existing: work))
        try mail.finishSignIn(work, existing: work)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.accountsInSettings, [work, home, first])

        mail.serverAccount = home
        mail.sheet = .servers
        try mail.finishSignIn(home, existing: home)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.syncSettingsAccount, home.id)
        XCTAssertEqual(mail.accountsInSettings, [work, home, first])
        mail.sheet = .servers
        mail.sheet = nil
        XCTAssertTrue(mail.settingsGroup.isEmpty)
        XCTAssertNil(mail.syncSettingsAccount)
    }

    func testNewConnectionsAndOtherAccountsDontInheritAHistoryWarning() throws {
        let mail = Workspace()
        let first = account("first", provider: .imap), work = account("work")
        mail.accounts = [first, work]
        mail.incomplete = true
        mail.noteLastCheck(status(true), for: work)
        for target in [first, nil] {
            mail.openHistorySettings(try XCTUnwrap(mail.historyNotice))
            XCTAssertEqual(mail.settingsGroup, [work])
            mail.serverAccount = target
            mail.sheet = .servers
            XCTAssertTrue(mail.settingsGroup.isEmpty)
            mail.sheet = nil
        }
        try mail.finishSignIn(first, existing: first)
        XCTAssertEqual(mail.accountId, first.id)
        XCTAssertNil(mail.sheet)
    }

    func testReusedAccountCannotOpenAnIdenticalLookingPause() throws {
        let mail = Workspace()
        let old = account("work")
        let replacement = MailAccount(id: old.id, provider: .graph, email: "new@example.test",
                                      name: "", aliases: [], signature: "", sample: false)
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        var pause = status(false)
        pause.historyStalled = true
        pause.historyRetryAfter = 1_800_000_009
        mail.accounts = [old]
        mail.incomplete = true
        mail.noteLastCheck(pause, for: old, at: now)
        let stale = try XCTUnwrap(mail.historyNotice(at: now))
        mail.accounts = [replacement]
        mail.noteLastCheck(pause, for: replacement, at: now)
        XCTAssertNil(mail.coverageSummary(old, at: now))
        let current = try XCTUnwrap(mail.historyNotice(at: now))
        XCTAssertEqual(current.title, stale.title)
        XCTAssertEqual(current.retryAt, stale.retryAt)
        mail.openHistorySettings(stale, at: now)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.syncSettingsAccount)
        mail.openHistorySettings(current, at: now)
        XCTAssertEqual(mail.sheet, .accounts)
        XCTAssertEqual(mail.syncSettingsAccount, replacement.id)
        mail.accounts = [old]
        XCTAssertNil(mail.syncSettingsAccount)
        XCTAssertTrue(mail.settingsGroup.isEmpty)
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
        XCTAssertNil(mail.historyNotice)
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
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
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
        XCTAssertNil(mail.historyNotice)
    }

    func testSearchAndOfflineWarningsTakePrecedence() {
        let mail = Workspace()
        let home = account("home")
        mail.accounts = [home]
        mail.incomplete = true
        mail.noteLastCheck(status(true), for: home)
        mail.query = "receipt"
        XCTAssertNil(mail.historyNotice)
        XCTAssertEqual(mail.coverageMessage, "Results may be incomplete.")
        XCTAssertTrue(mail.searchCoverageIncomplete)
        mail.offline = true
        XCTAssertEqual(mail.coverageMessage, "Offline. Showing cached mail.")
        mail.query = ""
        XCTAssertNil(mail.historyNotice)
        XCTAssertEqual(mail.coverageMessage, "Offline. Showing cached mail.")
        mail.offline = false
        XCTAssertEqual(mail.historyNotice?.accounts, [home])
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
        XCTAssertNil(mail.historyNotice)
    }
}
