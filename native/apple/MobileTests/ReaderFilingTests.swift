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
