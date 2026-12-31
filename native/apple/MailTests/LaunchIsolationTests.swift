import AppKit
import Security
import XCTest
@testable import Spoke

@MainActor
final class LaunchIsolationTests: XCTestCase {
    func testOlderCopiesAndCurrentBuildShareOneInbox() {
        for id in ["org.spoke.mail.mac", "org.spoke.mail.sample", "org.spoke.mail.sample.copy"] {
            XCTAssertTrue(MailLaunch.isMailbox(id), id)
        }
        for id in [nil, "org.spoke.mail.mac.testhost", "org.spoke.mail.samples", "org.spoke.mail.probe"] {
            XCTAssertFalse(MailLaunch.isMailbox(id))
        }
    }

    func testOnlyOneInboxStartsAndTheNextRunWorksAfterExit() throws {
        let lock = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: lock) }
        try Data("old pid".utf8).write(to: lock)
        var starts: [Int] = []
        MailLaunch.withExclusiveAccess(at: lock) {
            starts.append(1)
            MailLaunch.withExclusiveAccess(at: lock) { starts.append(2) }
        }
        MailLaunch.withExclusiveAccess(at: lock) { starts.append(3) }
        XCTAssertEqual(starts, [1, 3])
    }

    func testMacTestProcessStaysInTheBackground() {
        XCTAssertEqual(Bundle.main.bundleIdentifier, "org.spoke.mail.mac.testhost")
        XCTAssertTrue(Bundle.main.object(forInfoDictionaryKey: "LSBackgroundOnly") as? Bool == true)
        XCTAssertNil(Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes"))
        XCTAssertEqual(NSApp.activationPolicy(), .prohibited)
        XCTAssertFalse(NSApp.windows.contains { $0.isVisible && $0.alphaValue > 0 && $0.canBecomeMain })
    }

    func testStartingAHostedWindowDoesNotOpenTheMailStore() async {
        guard MailRun.testHost, !MailRun.usesCredentials else {
            XCTFail("An app test must be isolated from installed accounts")
            return
        }
        let mail = Workspace()
        await mail.start()
        await mail.start(background: true)
        XCTAssertNil(mail.engine)
        XCTAssertTrue(mail.accounts.isEmpty)
        XCTAssertNil(mail.failure)
    }

    private func sampleBeforeAccountLoad() async throws -> Workspace {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 42, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try FileManager.default.removeItem(at: directory)
        }
        let _: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
        let mail = Workspace()
        mail.engine = engine
        return mail
    }

    func testLaunchRecoversFromOneOverviewStorageFailure() async throws {
        let mail = try await sampleBeforeAccountLoad()
        var reads = 0
        try await mail.loadAccounts(atLaunch: true) { engine, request in
            reads += 1
            XCTAssertTrue(engine === mail.engine)
            XCTAssertEqual(request.op, "mailboxOverview")
            XCTAssertNil(request.accountId)
            XCTAssertEqual(request.includePreview, false)
            if reads == 1 { throw MailFailure(code: "storage") }
            return try await engine.call(request)
        }
        XCTAssertEqual(reads, 2)
        XCTAssertFalse(mail.accounts.isEmpty)
        XCTAssertEqual(Set(mail.delivery.keys), Set(mail.accounts.map(\.id)))
    }

    func testLaunchPropagatesPersistentOverviewFailureAndOrdinaryLoadsNeverRetry() async throws {
        let mail = try await sampleBeforeAccountLoad()
        for (launch, code, expected) in [(true, "storage", 2), (false, "storage", 1), (true, "unauthorized", 1)] {
            var reads = 0
            do {
                try await mail.loadAccounts(atLaunch: launch) { _, _ in
                    reads += 1
                    throw MailFailure(code: code)
                }
                XCTFail("The account load should fail")
            } catch let failure as MailFailure {
                XCTAssertEqual(failure.code, code)
            }
            XCTAssertEqual(reads, expected)
            XCTAssertTrue(mail.delivery.isEmpty)
        }
    }

    func testLaunchRejectsAnIncompleteOverviewAfterRecovery() async throws {
        let mail = try await sampleBeforeAccountLoad()
        var reads = 0
        do {
            try await mail.loadAccounts(atLaunch: true) { _, _ in
                reads += 1
                if reads == 1 { throw MailFailure(code: "storage") }
                return MailboxOverview(drafts: .init(rows: [], more: false), outbox: [], delivery: [:], searches: [:])
            }
            XCTFail("Missing delivery data should fail validation")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "wrongAccount")
        }
        XCTAssertEqual(reads, 2)
        XCTAssertTrue(mail.delivery.isEmpty)
    }

    func testCancelledLaunchDoesNotRepeatOverviewRead() async throws {
        let mail = try await sampleBeforeAccountLoad()
        let task = Task { @MainActor in
            var reads = 0
            do {
                try await mail.loadAccounts(atLaunch: true) { _, _ in
                    reads += 1
                    withUnsafeCurrentTask { $0?.cancel() }
                    throw MailFailure(code: "storage")
                }
                XCTFail("Cancellation should stop startup")
            } catch is CancellationError {}
            return reads
        }
        let reads = try await task.value
        XCTAssertEqual(reads, 1)
    }

    func testLegacyAndCurrentSampleLaunchesUseTheSameIsolation() async {
        for option in ["--sample", "--fresh-sample"] {
            XCTAssertTrue(MailRun.sampleRequested(arguments: ["Spoke", option], identifier: "org.spoke.mail.mac"))
        }
        XCTAssertTrue(MailRun.sampleRequested(arguments: ["Spoke"], identifier: "org.spoke.mail.sample"))
        XCTAssertTrue(MailRun.sampleRequested(arguments: ["Spoke"], identifier: "org.spoke.mail.sample.copy"))
        XCTAssertFalse(MailRun.sampleRequested(arguments: ["Spoke"], identifier: "org.spoke.mail.mac"))
    }

    func testStoreCanOnlyBeUnlockedOnceAndNeverByATestHost() {
        var choice = MailRun.StoreChoice.ask
        XCTAssertTrue(choice.openSaved())
        XCTAssertFalse(choice.openSaved())
        XCTAssertEqual(choice, .saved)
        var test = MailRun.StoreChoice.isolated
        XCTAssertFalse(test.openSaved())
        XCTAssertFalse(MailRun.openSaved())
        XCTAssertFalse(MailRun.usesCredentials)
    }

    func testTestHostCannotReadOrCreateAnInstallationKey() throws {
        guard MailRun.testHost, !MailRun.usesCredentials else {
            XCTFail("Test host could reach the system keychain")
            return
        }
        for create in [true, false] {
            XCTAssertThrowsError(try KeyVault.rootKey(createIfMissing: create)) { error in
                guard case KeyVault.Failure.keychain(errSecInteractionNotAllowed) = error else {
                    XCTFail("Expected refusal before looking for an installation marker")
                    return
                }
            }
        }
    }
}
