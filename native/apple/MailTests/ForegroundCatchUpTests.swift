#if os(macOS)
import Observation
import XCTest
@testable import Spoke

@MainActor
final class ForegroundCatchUpTests: XCTestCase {
    // Keep local status, change tracking and delivery scheduling real. Only
    // the network pages and the timer's clocks come from the test.
    private func combined(provider: MailProvider = .graph) async throws -> Workspace {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 42, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        let sample: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        let mail = Workspace()
        mail.engine = engine
        mail.accounts = sample.map {
            MailAccount(id: $0.id, provider: provider, email: $0.email, name: $0.name,
                        aliases: [], signature: "", sample: false)
        }
        mail.connected = true
        mail.loading = false
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(Set(mail.accounts.map(\.id)), ["work", "personal"])
        return mail
    }

    private var progress: ProviderResult { ProviderResult(more: true, changed: 1, incomplete: true) }

    func testProductiveMailboxesShareThreeRoundsThenWaitForTheNextTick() async throws {
        let mail = try await combined()
        let start = ContinuousClock.now
        let now = Date.now
        for account in mail.accounts { mail.syncSucceeded(account, progress, now: now.addingTimeInterval(-6)) }
        var pages = [String]()
        let pull: Workspace.MailPull = { _, account, mode, _ in
            XCTAssertEqual(mode, .foreground)
            pages.append(account.id)
            return self.progress
        }
        mail.checkForMail(background: false, now: now, clock: .init(instant: { start }), pull: pull)
        await mail.waitForRefresh()
        XCTAssertEqual(pages.count, 6)
        for offset in stride(from: 0, to: pages.count, by: 2) {
            XCTAssertEqual(pages.dropFirst(offset).prefix(2).sorted(), ["personal", "work"])
        }
        mail.checkForMail(background: false, pull: pull)
        await mail.waitForRefresh()
        XCTAssertEqual(pages.count, 6)
    }

    func testVerifiedCachedMailAdvancesWhileAQuietMailboxWaits() async throws {
        let mail = try await combined()
        let start = ContinuousClock.now
        var pages = [String: Int]()
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, _, _ in
            pages[account.id, default: 0] += 1
            return ProviderResult(more: true, changed: 0, incomplete: true, checked: account.id == "work" ? 12 : 0)
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["work": 3, "personal": 1])
    }

    func testDecodedHistoryReadyAdvancesOnlyTheReadyMailboxForThreeRounds() async throws {
        let decoder = JSONDecoder()
        let ready = try decoder.decode(ProviderResult.self, from: Data(
            #"{"more":true,"changed":0,"incomplete":true,"checked":0,"historyReady":true}"#.utf8))
        let quiet = try decoder.decode(ProviderResult.self, from: Data(
            #"{"more":true,"changed":0,"incomplete":true,"checked":0}"#.utf8))
        XCTAssertEqual(ready.historyReady, true)
        XCTAssertNil(quiet.historyReady)

        let mail = try await combined()
        let start = ContinuousClock.now
        var pages = [String: Int]()
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, _, _ in
            pages[account.id, default: 0] += 1
            return account.id == "work" ? ready : quiet
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["work": 3, "personal": 1])
    }

    func testHistoryReadyDoesNotOverrideContinuationGuards() async throws {
        let pairs = [
            (ProviderResult(more: false, changed: 0, incomplete: true, historyReady: true),
             ProviderResult(more: true, changed: 0, incomplete: false, historyReady: true)),
            (ProviderResult(more: true, changed: 0, incomplete: nil, historyReady: true),
             ProviderResult(more: true, changed: 0, incomplete: true, limited: true, historyReady: true)),
            (ProviderResult(more: true, changed: 0, incomplete: true, resumeAt: Date.now.unixSeconds + 120, historyReady: true),
             ProviderResult(more: true, changed: 0, incomplete: true, outgoingError: "sendFailed", historyReady: true))
        ]
        for (work, personal) in pairs {
            let mail = try await combined()
            let start = ContinuousClock.now
            var pages = [String: Int]()
            mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, _, _ in
                pages[account.id, default: 0] += 1
                return account.id == "work" ? work : personal
            }
            await mail.waitForRefresh()
            XCTAssertEqual(pages, ["work": 1, "personal": 1], "\(work), \(personal)")
        }
    }

    func testQuietBusyAndLimitedResultsDoNotSpin() async throws {
        let mail = try await combined()
        var pages = [String: Int]()
        let start = ContinuousClock.now
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, _, _ in
            pages[account.id, default: 0] += 1
            if account.id == "work" { throw MailFailure(code: "syncBusy") }
            return ProviderResult(more: true, changed: 0, incomplete: true)
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["personal": 1, "work": 1])

        mail.checkForMail(background: false, now: .now.addingTimeInterval(61), clock: .init(instant: { start })) {
            _, account, _, _ in
            pages[account.id, default: 0] += 1
            var page = self.progress
            if account.id == "work" { page.resumeAt = Date.now.unixSeconds + 120 }
            else { page.limited = true }
            return page
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["personal": 2, "work": 2])
    }

    func testSlowRoundStopsAtTheMonotonicDeadline() async throws {
        let mail = try await combined()
        var instant = ContinuousClock.now
        var pages = [String]()
        mail.checkForMail(background: false, clock: .init(instant: { instant })) { _, account, _, _ in
            pages.append(account.id)
            if pages.count == 2 { instant = instant.advanced(by: .milliseconds(1999)) }
            if pages.count == 3 { instant = instant.advanced(by: .milliseconds(1)) }
            return self.progress
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages.sorted(), ["personal", "personal", "work", "work"])
    }

    func testRoutineRotationDropsOutWhileAnImportContinues() async throws {
        let mail = try await combined()
        let start = ContinuousClock.now
        var pages = [String: Int]()
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, _, _ in
            pages[account.id, default: 0] += 1
            if account.id == "work" { return ProviderResult(more: true, changed: 1, incomplete: false) }
            return ProviderResult(more: true, changed: pages[account.id] == 1 ? 1 : 0, incomplete: true)
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["personal": 2, "work": 1])
    }

    func testNewlyDueInboxGetsOneTurnInsteadOfAnotherImportRound() async throws {
        let mail = try await combined()
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let now = Date.now
        let start = ContinuousClock.now
        mail.syncSucceeded(work, ProviderResult(more: false, changed: 0, incomplete: false),
                           now: now.addingTimeInterval(-14))
        var pages = [String]()
        let clock = Workspace.CatchUpClock(instant: { start }, date: { now.addingTimeInterval(1) })
        mail.checkForMail(background: false, now: now, clock: clock) { _, account, _, _ in
            pages.append(account.id)
            return self.progress
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["personal", "work"])
    }

    func testSendOutsideTheOriginalBatchTakesTheNextTurn() async throws {
        let mail = try await combined()
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: work.id, mode: .new), lane: .write)
        draft.to = "reader@example.test"
        draft.subject = "Agenda"
        draft.body = "Thursday at noon"
        draft.sendAt = Date.now.unixSeconds + 120
        draft.revision += 1
        let item: MailQueue = try await engine.call(.init(op: "queue", draft: draft), lane: .write)
        let now = item.date.addingTimeInterval(-1)
        let early = try await mail.dueForDelivery(at: now)
        XCTAssertTrue(early.isEmpty)
        mail.syncSucceeded(work, ProviderResult(more: false, changed: 0, incomplete: true,
                                                 resumeAt: item.due + 60), now: now)
        let start = ContinuousClock.now
        var pages = [String]()
        mail.checkForMail(background: false, now: now, clock: .init(instant: { start }, date: { item.date })) {
            _, account, mode, _ in
            XCTAssertEqual(mode, .foreground)
            pages.append(account.id)
            return self.progress
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, ["personal", "work"])
    }

    func testExplicitBackgroundAndReturnChecksStaySinglePass() async throws {
        let mail = try await combined()
        var pages = [Workspace.PageMode]()
        let pull: Workspace.MailPull = { _, _, mode, _ in
            pages.append(mode)
            return self.progress
        }
        mail.refresh(only: ["work"], pull: pull)
        await mail.waitForRefresh()
        mail.refresh(only: ["work"], intent: .automatic, pull: pull)
        await mail.waitForRefresh()
        mail.checkForMail(background: true, now: .now.addingTimeInterval(10), pull: pull)
        await mail.waitForRefresh()
        mail.checkForMail(background: false, returning: true, now: .now.addingTimeInterval(10), pull: pull)
        await mail.waitForRefresh()
        XCTAssertEqual(pages, [.inboxFirst, .foreground, .background, .background, .foreground, .foreground])
    }

    func testInboxRequestDuringImportInterruptsTheBurst() async throws {
        let mail = try await combined()
        mail.accounts.removeAll { $0.id != "work" }
        let start = ContinuousClock.now
        var pages = [Workspace.PageMode]()
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, account, mode, _ in
            pages.append(mode)
            if pages.count == 1 {
                XCTAssertFalse(mail.showsRefreshProgress)
                mail.refresh(only: [account.id])
            }
            XCTAssertTrue(mail.showsRefreshProgress)
            return self.progress
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, [.foreground, .inboxFirst])
        XCTAssertFalse(mail.showsRefreshProgress)
    }

    func testTickWhileBusyCannotStartAnotherBurst() async throws {
        let mail = try await combined()
        mail.accounts.removeAll { $0.id != "work" }
        let start = ContinuousClock.now
        var pages = 0
        mail.checkForMail(background: false, clock: .init(instant: { start })) { _, _, _, _ in
            pages += 1
            if pages == 1 { mail.checkForMail(background: false) }
            return self.progress
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, 1)
    }

    func testInboxSpinnerFollowsExplicitRefreshAndStaysQuietDuringRoutineChecks() async throws {
        let mail = try await combined()
        let quiet: Workspace.MailPull = { _, _, _, _ in
            XCTAssertTrue(mail.syncing)
            XCTAssertFalse(mail.showsRefreshProgress)
            return ProviderResult(more: true, changed: 0, incomplete: false)
        }
        mail.checkForMail(background: false, pull: quiet)
        await mail.waitForRefresh()
        XCTAssertFalse(mail.showsRefreshProgress)
        mail.refresh(only: ["work"]) { _, _, _, _ in
            XCTAssertTrue(mail.showsRefreshProgress)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        XCTAssertTrue(mail.showsRefreshProgress)
        await mail.waitForRefresh()
        XCTAssertFalse(mail.showsRefreshProgress)
    }

    func testBackgroundSnapshotKeepsTheInboxVisibleUntilNavigationTakesOver() async throws {
        let mail = try await combined()
        let change = MailChange(keys: [], version: 1, reset: true)
        mail.refreshInbox(after: change)
        XCTAssertTrue(mail.fetching)
        XCTAssertFalse(mail.showsPageProgress)
        mail.reload()
        XCTAssertTrue(mail.showsPageProgress)
        mail.refreshInbox(after: change)
        XCTAssertTrue(mail.showsPageProgress)
        let reread = expectation(description: "The first result stays visible during the queued snapshot")
        withObservationTracking {
            _ = mail.rows
        } onChange: {
            // The first result and the start of the second read share a main-actor turn.
            Task { @MainActor in
                XCTAssertFalse(mail.rows.isEmpty)
                XCTAssertTrue(mail.fetching)
                XCTAssertFalse(mail.showsPageProgress)
                reread.fulfill()
            }
        }
        await fulfillment(of: [reread], timeout: 5)
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while mail.fetching, ContinuousClock.now < deadline { await Task.yield() }
        XCTAssertFalse(mail.fetching)
        XCTAssertFalse(mail.showsPageProgress)
        XCTAssertFalse(mail.rows.isEmpty)
    }

    func testManualRefreshWaitsForBothInboxesThenImportsQuietly() async throws {
        try await checkRefreshProgress(.manual, waitsForPersonal: true)
        try await checkRefreshProgress(.manual, waitsForPersonal: true, provider: .gmail)
        try await checkRefreshProgress(.manual, waitsForPersonal: true, provider: .imap)
    }

    func testExplicitInboxFinishesWhileAnotherMailboxIsStillChecking() async throws {
        try await checkRefreshProgress(.inboxes(["work"]), waitsForPersonal: false)
    }

    private func checkRefreshProgress(_ intent: Workspace.RefreshIntent, waitsForPersonal: Bool,
                                      provider: MailProvider = .graph) async throws {
        let mail = try await combined(provider: provider)
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        var pages = [String: [Workspace.PageMode]]()
        mail.refresh(intent: intent) { _, account, mode, _ in
            pages[account.id, default: []].append(mode)
            XCTAssertTrue(mail.syncing)
            XCTAssertTrue(mail.checkingInbox(account))
            XCTAssertFalse(mail.canRefresh(account))
            if account.id == "personal" {
                // Hold this check until the other result has been applied.
                let deadline = ContinuousClock.now.advanced(by: .seconds(5))
                while mail.checkingInbox(work), ContinuousClock.now < deadline { await Task.yield() }
                XCTAssertTrue(mail.canRefresh(work))
                XCTAssertEqual(mail.showsRefreshProgress, waitsForPersonal)
                mail.accountId = "work"
                XCTAssertFalse(mail.showsRefreshProgress)
                mail.accountId = "personal"
                XCTAssertEqual(mail.showsRefreshProgress, waitsForPersonal)
                mail.accountId = nil
            } else if pages[account.id]?.count == 1 {
                XCTAssertTrue(mail.showsRefreshProgress)
                return self.progress
            } else {
                XCTAssertFalse(mail.showsRefreshProgress)
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        XCTAssertTrue(mail.showsRefreshProgress)
        await mail.waitForRefresh()
        let first: Workspace.PageMode = provider == .graph ? .inboxFirst : .foreground
        XCTAssertEqual(pages["work"], [first, .foreground])
        XCTAssertEqual(pages["personal"], [waitsForPersonal ? first : .foreground])
        XCTAssertFalse(mail.showsRefreshProgress)
        XCTAssertTrue(mail.canRefresh(work))
    }

    func testManualRefreshDuringAutomaticImportShowsOnlyTheJoinedCheck() async throws {
        let mail = try await combined()
        mail.accounts.removeAll { $0.id != "work" }
        var pages = [Workspace.PageMode]()
        mail.refresh(intent: .automatic) { _, _, mode, _ in
            pages.append(mode)
            XCTAssertTrue(mail.syncing)
            XCTAssertEqual(mail.showsRefreshProgress, pages.count == 3)
            if pages.count == 2 {
                mail.refresh()
                mail.checkForMail(background: false)
                XCTAssertTrue(mail.showsRefreshProgress)
            }
            if pages.count < 4 { return self.progress }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        await mail.waitForRefresh()
        XCTAssertEqual(pages, [.foreground, .foreground, .inboxFirst, .foreground])
        XCTAssertFalse(mail.showsRefreshProgress)
    }

    func testManualRefreshSharesAnActiveGoogleOrStandardPageWithoutExtendingTheSpinner() async throws {
        for provider: MailProvider in [.gmail, .imap, .pop3] {
            let mail = try await combined(provider: provider)
            mail.accounts.removeAll { $0.id != "work" }
            var pages = [Workspace.PageMode]()
            mail.refresh(intent: .automatic) { _, _, mode, _ in
                pages.append(mode)
                XCTAssertFalse(mail.showsRefreshProgress)
                if pages.count == 1 {
                    mail.refresh()
                    XCTAssertTrue(mail.showsRefreshProgress)
                    return self.progress
                }
                return ProviderResult(more: false, changed: 0, incomplete: false)
            }
            await mail.waitForRefresh()
            XCTAssertEqual(pages, [.foreground, .foreground])
            XCTAssertFalse(mail.showsRefreshProgress)
        }
    }

    func testCancellationDoesNotLaunchAnotherPage() async throws {
        let mail = try await combined()
        mail.accounts.removeAll { $0.id != "work" }
        let (started, signal) = AsyncStream<Void>.makeStream()
        let (held, release) = AsyncStream<Void>.makeStream()
        defer { release.finish() }
        var pages = 0
        mail.checkForMail(background: false) { _, _, _, _ in
            pages += 1
            signal.finish()
            for await _ in held {}
            return self.progress
        }
        guard mail.syncing else { return XCTFail("Expected the foreground check to start") }
        for await _ in started {}
        mail.refresh(only: ["work"])
        XCTAssertTrue(mail.showsRefreshProgress)
        await mail.stopAccountWork()
        XCTAssertEqual(pages, 1)
        XCTAssertFalse(mail.showsRefreshProgress)
        XCTAssertFalse(mail.syncing)
    }
}
#endif
