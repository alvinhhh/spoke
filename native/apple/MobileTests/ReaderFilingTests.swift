#if os(iOS)
import XCTest
@testable import Spoke

@MainActor
final class ReaderFilingTests: XCTestCase {
    private let reading = MailKey(accountId: "work", threadId: "quote")
    private let other = MailKey(accountId: "personal", threadId: "weekend")

    private func settle(_ mail: Workspace) async throws {
        let saved = await mail.waitForEdits()
        XCTAssertTrue(saved)
        let deadline = ContinuousClock.now.advanced(by: .seconds(15))
        while mail.fetching || (mail.selection != nil && mail.messages.isEmpty) {
            guard ContinuousClock.now < deadline else {
                XCTFail("Timed out waiting for mail state")
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(2))
        }
    }

    private func withInbox(_ test: @MainActor (Workspace, MailEngine) async throws -> Void) async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let engine = try await MailEngine.open(directory: directory,
            key: Data(repeating: 47, count: 32).base64EncodedString())
        let mail = Workspace()
        mail.engine = engine
        do {
            try await mail.loadAccounts()
            try await mail.installSample()
            try await settle(mail)
            XCTAssertTrue(mail.isSample)
            XCTAssertEqual(mail.accounts.map(\.id), ["work", "personal"])
            mail.open(reading, showMobile: true)
            try await settle(mail)
            XCTAssertTrue(mail.mobileThread)
            mail.marked = [other]
            try await test(mail, engine)
        } catch {
            await engine.shutdown()
            throw error
        }
        await engine.shutdown()
    }

    private func storedRows(_ engine: MailEngine) async throws -> [MailKey: MailRow] {
        let page: MailPage = try await engine.call(.init(op: "list", view: .all, query: "", limit: 60, offset: 0))
        XCTAssertFalse(page.more)
        return Dictionary(uniqueKeysWithValues: page.rows.map { ($0.id, $0) })
    }

    private func versioned(_ message: MailMessage, _ version: String) -> MailMessage {
        var copy = message
        copy.pictures = PictureLayout(version: version, sender: nil,
                                      items: [.init(offset: 0, alt: "Quote", remote: true)])
        copy.needsHtmlRefresh = true
        copy.contentVersion = version
        return copy
    }

    private func queueSplitDone(_ mail: Workspace) throws -> (opened: MailMessage, earlier: MailMessage) {
        let opened = versioned(try XCTUnwrap(mail.messages.last { $0.id == "q2" }), "opened")
        let earlier = versioned(try XCTUnwrap(mail.messages.first { $0.id == "q1" }), "opened")
        mail.leaveReader()
        mail.marked.removeAll()
        mail.markReadOnOpen = false
        mail.showsSplitReader = true
        mail.selectConversation(reading, besideList: true)

        // Complete the explicit open with q2, then backfill q1 with the same version names.
        let ticket = try XCTUnwrap(mail.beginThreadRead(reading, showMobile: false))
        mail.finishThreadRead(.success([opened]), for: reading, generation: ticket)
        mail.messages = [earlier, opened]
        XCTAssertFalse(mail.mobileThread)
        XCTAssertTrue(mail.openedImages(in: opened))
        XCTAssertFalse(mail.openedImages(in: earlier))
        let actions = ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail)
        XCTAssertTrue(actions.canMarkDone)
        actions.run(.archive)
        XCTAssertTrue(mail.canUndo)
        XCTAssertTrue(mail.undo.isEmpty)
        return (opened, earlier)
    }

    private func assertEligibility(_ expected: Bool, for message: MailMessage, in mail: Workspace,
                                   file: StaticString = #filePath, line: UInt = #line) throws {
        XCTAssertEqual(mail.openedImages(in: message), expected, file: file, line: line)
        // MessageLoad excludes sample accounts. Check eligibility without requesting a body.
        let accounts = mail.accounts
        let messages = mail.messages
        defer {
            mail.accounts = accounts
            mail.messages = messages
        }
        mail.accounts = [MailAccount(id: message.accountId, provider: .imap, email: "test@example.test",
                                     name: "Test", aliases: [], signature: "", sample: false)]
        mail.messages = [message]
        let load = try XCTUnwrap(mail.messageLoad(for: message), file: file, line: line)
        XCTAssertEqual(mail.canRefreshFormatting(load), expected, file: file, line: line)
    }

    func testCompactRetryKeepsTheOpenButBackDiscardsDelayedImages() async throws {
        try await withInbox { mail, _ in
            let receipt = versioned(try XCTUnwrap(mail.messages.last), "receipt")
            mail.marked.removeAll()
            mail.markReadOnOpen = false
            for leave in [true, false] {
                mail.leaveReader()
                mail.selectConversation(reading, besideList: false)
                let failure = try XCTUnwrap(mail.beginThreadRead(reading, showMobile: false))
                mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: reading, generation: failure)
                XCTAssertTrue(mail.mobileThread)
                XCTAssertNotNil(mail.threadFailure)
                mail.retryThread(reading)
                let retry = try XCTUnwrap(mail.beginThreadRead(reading, showMobile: false))
                if leave { mail.leaveReader() }
                mail.finishThreadRead(.success([receipt]), for: reading, generation: retry)
                XCTAssertEqual(mail.mobileThread, !leave)
                XCTAssertEqual(mail.openedImages(in: receipt), !leave)
                if leave {
                    XCTAssertNil(mail.selection)
                    XCTAssertTrue(mail.messages.isEmpty)
                } else {
                    try assertEligibility(true, for: receipt, in: mail)
                }
            }
        }
    }

    func testSplitReaderDoneAdvancesToNeighborAndUndoRestoresOnlyOpenedVersions() async throws {
        try await withInbox { mail, engine in
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == reading })
            let neighbor = try XCTUnwrap(mail.rows.dropFirst(index + 1).first ?? mail.rows.prefix(index).last)
            let (opened, earlier) = try queueSplitDone(mail)
            try await settle(mail)

            let filed = try await storedRows(engine)
            XCTAssertEqual(filed[reading]?.isInInbox, false)
            XCTAssertEqual(filed[neighbor.id]?.isInInbox, true)
            XCTAssertEqual(mail.selection, neighbor.id)
            XCTAssertFalse(mail.mobileThread)
            XCTAssertEqual(mail.imageVisit, neighbor.id)
            XCTAssertFalse(mail.openedImages(in: opened))
            let next = try XCTUnwrap(mail.messages.last)
            XCTAssertEqual(MailKey(accountId: next.accountId, threadId: next.threadId), neighbor.id)
            try assertEligibility(false, for: versioned(next, "replacement"), in: mail)

            mail.undoLast()
            try await settle(mail)
            let restored = try await storedRows(engine)
            XCTAssertEqual(restored[reading]?.isInInbox, true)
            XCTAssertEqual(mail.selection, reading)
            XCTAssertEqual(mail.messages.map(\.id), ["q1", "q2"])
            XCTAssertFalse(mail.mobileThread)
            try assertEligibility(true, for: opened, in: mail)
            try assertEligibility(false, for: earlier, in: mail)
            try assertEligibility(false, for: versioned(opened, "replacement"), in: mail)
            XCTAssertNil(mail.failure)
        }
    }

    func testSplitReaderUndoBeforeDoneReceiptRestoresOnlyOpenedVersions() async throws {
        try await withInbox { mail, engine in
            let (opened, earlier) = try queueSplitDone(mail)
            mail.undoLast()
            try await settle(mail)

            let restored = try await storedRows(engine)
            XCTAssertEqual(restored[reading]?.isInInbox, true)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.selection, reading)
            try assertEligibility(true, for: opened, in: mail)
            try assertEligibility(false, for: earlier, in: mail)
            try assertEligibility(false, for: versioned(opened, "replacement"), in: mail)
            XCTAssertNil(mail.failure)
        }
    }

    func testLeavingSplitReaderBeforeDoneReceiptCancelsApproval() async throws {
        try await withInbox { mail, engine in
            let (opened, _) = try queueSplitDone(mail)
            // Return to split view before the write completes, without reopening the row.
            mail.showsSplitReader = false
            mail.showsSplitReader = true
            try await settle(mail)

            let filed = try await storedRows(engine)
            XCTAssertEqual(filed[reading]?.isInInbox, false)
            XCTAssertNil(mail.selection)
            XCTAssertNil(mail.imageVisit)
            mail.undoLast()
            try await settle(mail)
            let restored = try await storedRows(engine)
            XCTAssertEqual(restored[reading]?.isInInbox, true)
            XCTAssertNil(mail.selection)
            XCTAssertNil(mail.imageVisit)
            XCTAssertFalse(mail.openedImages(in: opened))
            XCTAssertNil(mail.failure)
        }
    }

    func testReaderSwipeUsesOnlyConfiguredDoneEdgesAndReleaseDistance() throws {
        func motion(_ x: CGFloat, y: CGFloat = 0, start: CGFloat = 200, delay: TimeInterval = 0.1,
                    leading: SwipeCommand = .read, trailing: SwipeCommand = .archive,
                    rtl: Bool = false) -> ReaderSwipeMotion? {
            ReaderSwipeMotion(start: start, width: 400, translation: CGPoint(x: x, y: y),
                              elapsed: delay, leading: leading, trailing: trailing, rtl: rtl)
        }
        XCTAssertNil(motion(15))
        XCTAssertNil(motion(-15, trailing: .trash))
        XCTAssertNotNil(motion(15, leading: .archive, trailing: .star))
        XCTAssertNotNil(motion(15, rtl: true))
        XCTAssertNil(motion(-15, rtl: true))
        XCTAssertNil(motion(15, start: 16, leading: .archive))
        XCTAssertNil(motion(-15, start: 380))
        XCTAssertNil(motion(-15, y: 17))
        XCTAssertNil(motion(-15, delay: 0.5))

        let swipe = try XCTUnwrap(motion(-15))
        XCTAssertLessThan(swipe.progress(CGPoint(x: -70, y: 0)), 1)
        XCTAssertEqual(swipe.progress(CGPoint(x: -140, y: 12)), 1)
        XCTAssertLessThan(swipe.progress(CGPoint(x: -60, y: 0)), 1)
        XCTAssertEqual(swipe.progress(CGPoint(x: 140, y: 0)), 0)
        XCTAssertEqual(swipe.progress(CGPoint(x: -140, y: 100)), 0)
    }

    func testReaderDoneExpiresOnArrivalAndAfterRevealingNewMail() async throws {
        try await withInbox { mail, engine in
            let row = try XCTUnwrap(mail.selectedRow)
            let conversation = mail.messages
            XCTAssertEqual(conversation.map(\.id), ["q1", "q2"])
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == reading })
            mail.messages = Array(conversation.prefix(1))
            mail.rows[index].count = 1
            let original = ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail)
            XCTAssertTrue(original.canMarkDone)
            mail.rows[index] = row
            XCTAssertFalse(original.canMarkDone)
            let refreshing = ReaderActions(row, in: mail)
            XCTAssertFalse(refreshing.canMarkDone)
            let ticket = try XCTUnwrap(mail.beginThreadRead(reading, showMobile: false))
            mail.finishThreadRead(.success(conversation), for: reading, generation: ticket)
            XCTAssertTrue(mail.hasNewMessage)
            XCTAssertFalse(original.canMarkDone)
            original.run(.archive)
            mail.revealLatest()
            XCTAssertFalse(original.canMarkDone)
            original.run(.archive)
            XCTAssertFalse(refreshing.canMarkDone)
            refreshing.run(.archive)
            try await settle(mail)
            XCTAssertTrue(mail.undo.isEmpty)

            let current = ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail)
            XCTAssertTrue(current.canMarkDone)
            current.run(.archive)
            try await settle(mail)
            let filed = try await storedRows(engine)
            XCTAssertEqual(filed[reading]?.isInInbox, false)
            XCTAssertEqual(filed[other]?.isInInbox, true)
            mail.undoLast()
            try await settle(mail)
            let restored = try await storedRows(engine)
            XCTAssertEqual(restored[reading]?.isInInbox, true)
        }
    }

    func testReaderButtonsIgnoreThePreviousVisitAndActOnlyOnTheVisibleThread() async throws {
        try await withInbox { mail, engine in
            let before = try await storedRows(engine)
            let row = try XCTUnwrap(mail.selectedRow)
            let previous = ReaderActions(row, in: mail)
            XCTAssertTrue(previous.enabled)
            mail.presentFiling(for: row.id)
            mail.leaveReader()
            mail.open(reading, showMobile: true)
            try await settle(mail)
            XCTAssertTrue(mail.filingKeys.isEmpty)
            mail.sheet = nil
            XCTAssertFalse(previous.enabled)
            previous.run(.archive)
            previous.run(.snooze)
            previous.run(.trash)
            previous.compose(.reply)
            try await settle(mail)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.editor)
            XCTAssertTrue(mail.undo.isEmpty)
            let current = ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail)
            current.run(.star)
            try await settle(mail)
            let after = try await storedRows(engine)
            XCTAssertEqual(after[reading]?.starred, !row.starred)
            XCTAssertEqual(after[other], before[other])
            XCTAssertEqual(mail.marked, [other])
        }
    }

    func testReaderFilingSurvivesRefreshAndIgnoresCrossAccountMarks() async throws {
        try await withInbox { mail, engine in
            let before = try await storedRows(engine)
            let row = try XCTUnwrap(before[reading])
            let untouched = try XCTUnwrap(before[other])
            XCTAssertEqual(mail.activeKeys, [other])
            mail.presentFiling(for: reading)
            XCTAssertEqual(mail.sheet, .label)
            XCTAssertEqual(mail.filingKeys, [reading])

            mail.reload()
            try await settle(mail)
            XCTAssertEqual(mail.filingKeys, [reading])
            mail.file(.star(!row.starred), label: "Starred")
            mail.sheet = nil
            try await settle(mail)

            let after = try await storedRows(engine)
            XCTAssertEqual(try XCTUnwrap(after[reading]).starred, !row.starred)
            XCTAssertEqual(after[other], untouched)
            XCTAssertEqual(mail.marked, [other])
            XCTAssertEqual(mail.selection, reading)
            XCTAssertTrue(mail.mobileThread)
            XCTAssertTrue(mail.filingKeys.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testStaleReaderFilingCannotApplyAfterBackOrAccountSwitch() async throws {
        for changeAccount in [false, true] {
            try await withInbox { mail, engine in
                let before = try await storedRows(engine)
                let row = try XCTUnwrap(before[reading])
                mail.presentFiling(for: reading)
                XCTAssertEqual(mail.filingKeys, [reading])
                if changeAccount { mail.navigate(.inbox, account: other.accountId) }
                else { mail.leaveReader() }

                XCTAssertTrue(mail.filingKeys.isEmpty)
                mail.file(.star(!row.starred), label: "Starred")
                mail.sheet = nil
                try await settle(mail)
                let after = try await storedRows(engine)
                XCTAssertEqual(after, before)
                XCTAssertTrue(mail.undo.isEmpty)
                XCTAssertNil(mail.selection)
                XCTAssertFalse(mail.mobileThread)
                XCTAssertNil(mail.failure)
            }
        }
    }

    func testQueuedReaderFilingKeepsItsTargetWhenReturningToListOrChangingAccount() async throws {
        for changeAccount in [false, true] {
            try await withInbox { mail, engine in
                let before = try await storedRows(engine)
                let untouched = try XCTUnwrap(before[other])
                mail.presentFiling(for: reading)
                mail.file(.archive, label: "Archived")
                // Navigate before the queued write can return its receipt.
                if changeAccount { mail.navigate(.inbox, account: other.accountId) }
                else { mail.leaveReader() }
                mail.sheet = nil
                try await settle(mail)

                let after = try await storedRows(engine)
                XCTAssertEqual(try XCTUnwrap(after[reading]).folder, "archive")
                XCTAssertEqual(after[other], untouched)
                XCTAssertFalse(mail.rows.contains { $0.id == reading })
                XCTAssertNil(mail.selection)
                XCTAssertFalse(mail.mobileThread)
                XCTAssertEqual(mail.accountId, changeAccount ? other.accountId : nil)
                XCTAssertNil(mail.failure)
            }
        }
    }

    func testMembershipRefreshInvalidatesReaderAndListFiling() async throws {
        for fromReader in [true, false] {
            try await withInbox { mail, engine in
                if !fromReader { mail.marked = [reading, other] }
                mail.presentFiling(for: fromReader ? reading : nil)
                XCTAssertEqual(Set(mail.filingKeys), fromReader ? [reading] : [reading, other])
                let removed = fromReader ? reading : other
                let receipt: MailReceipt = try await engine.call(
                    .init(op: "mutate", keys: [removed], action: .archive), lane: .write)
                XCTAssertEqual(receipt.changed, 1)
                mail.reload()
                try await settle(mail)
                XCTAssertFalse(mail.rows.contains { $0.id == removed })
                XCTAssertTrue(mail.filingKeys.isEmpty)
                let before = try await storedRows(engine)
                let row = try XCTUnwrap(before[removed])

                mail.file(.star(!row.starred), label: "Starred")
                mail.sheet = nil
                try await settle(mail)
                let after = try await storedRows(engine)
                XCTAssertEqual(after, before)
                XCTAssertTrue(mail.undo.isEmpty)
                if fromReader {
                    XCTAssertNil(mail.selection)
                    XCTAssertFalse(mail.mobileThread)
                    XCTAssertEqual(mail.marked, [other])
                } else {
                    XCTAssertEqual(mail.selection, reading)
                    XCTAssertEqual(mail.marked, [reading])
                }
                XCTAssertNil(mail.failure)
            }
        }
    }
}
#endif
