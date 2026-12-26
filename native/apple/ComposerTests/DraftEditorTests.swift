import SwiftUI
import XCTest
@testable import Spoke

/// Stands in for the host: one binding that can move from draft to draft.
@MainActor
private final class Host {
    var draft: ComposeDraft
    var saved: [ComposeDraft] = []
    /// The binding's value at the moment of each autosave.
    var boundWhenSaved: [ComposeDraft] = []

    init(_ draft: ComposeDraft) { self.draft = draft }

    var editor: DraftEditor {
        DraftEditor(
            identity: DraftIdentity(draft),
            draft: Binding(get: { self.draft }, set: { self.draft = $0 })
        ) {
            self.saved.append($0)
            self.boundWhenSaved.append(self.draft)
        }
    }
}

@MainActor
final class DraftEditorTests: XCTestCase {
    func testEachEditSavesTheBoundValueWithTheNextRevision() {
        let host = Host(ComposeDraft(id: "d", accountId: "work", revision: 7))
        let editor = host.editor
        editor.apply { $0.body = "a" }
        editor.apply { $0.body = "ab"; $0.revision = 0 }
        editor.apply { $0.body = "a" }
        XCTAssertEqual(host.saved.map(\.revision), [8, 9, 10])
        XCTAssertEqual(host.saved.map(\.body), ["a", "ab", "a"])
        XCTAssertEqual(host.saved, host.boundWhenSaved)
    }

    func testCanonicallyEquivalentTextStillSavesTheNewBytes() {
        let host = Host(ComposeDraft(id: "d", accountId: "work", body: "Caf\u{e9}", revision: 1))
        let replacement = "Cafe\u{301}"
        host.editor.apply { $0.body = replacement }
        XCTAssertEqual(host.saved.map(\.revision), [2])
        XCTAssertEqual(host.saved.first.map { Array($0.body.utf8) }, Array(replacement.utf8))
        XCTAssertEqual(Array(host.draft.body.utf8), Array(replacement.utf8))
    }

    func testAnEditThatChangesNothingIsNotSaved() {
        let host = Host(ComposeDraft(id: "d", accountId: "work", body: "a", revision: 7))
        XCTAssertEqual(host.editor.apply { $0.body = "a" }, host.draft)
        XCTAssertEqual(host.draft.revision, 7)
        XCTAssertTrue(host.saved.isEmpty)
    }

    func testRecipientsFromTheHostBecomeBareAddresses() throws {
        let host = Host(ComposeDraft(
            id: "d", accountId: "work", to: "\"Reyes, Dana\" <dana@example.com>, dan", cc: "Sam <s@d.co>", bcc: "k@e.co"))
        let submitted = try XCTUnwrap(host.editor.apply { _ in })
        XCTAssertEqual([submitted.to, submitted.cc, submitted.bcc], ["dana@example.com, dan", "s@d.co", "k@e.co"])
        XCTAssertEqual(host.saved, [submitted])
        XCTAssertEqual(submitted.revision, 1)
    }

    func testLateEditsCannotReachAnotherDraftOrAccount() {
        for other in [
            ComposeDraft(id: "other", accountId: "work"), ComposeDraft(id: "d", accountId: "personal"),
        ] {
            let host = Host(ComposeDraft(id: "d", accountId: "work"))
            let editor = host.editor
            host.draft = other
            XCTAssertNil(editor.current)
            XCTAssertNil(editor.apply { $0.body = "for the first draft" })
            XCTAssertNil(editor.apply { $0 = ComposeDraft(id: "d", accountId: "work", body: "whole") })
            XCTAssertEqual(host.draft, other)
            XCTAssertTrue(host.saved.isEmpty)
        }
    }

    func testAnEditCannotMoveADraftToAnotherAccount() {
        let host = Host(ComposeDraft(id: "d", accountId: "work"))
        host.editor.apply { $0 = ComposeDraft(id: $0.id, accountId: "personal", body: "x") }
        XCTAssertEqual(host.draft.accountId, "work")
        XCTAssertTrue(host.saved.isEmpty)
        XCTAssertTrue(host.draft.isIdentityLocked)
    }
}

@MainActor
final class AttachmentImportTests: XCTestCase {
    /// Holds each file until the test lets it through.
    private actor Gate {
        private var waiting: [CheckedContinuation<Void, Never>] = []
        private(set) var started = 0

        func pass() async {
            started += 1
            await withCheckedContinuation { waiting.append($0) }
        }

        func open() { if !waiting.isEmpty { waiting.removeFirst().resume() } }
    }

    private let gate = Gate()
    private let imports = AttachmentImport()
    private let host = Host(ComposeDraft(id: "d", accountId: "work"))
    private var failures: [String] = []

    private func start(_ names: [String], failing: Bool = false) {
        let gate = gate
        imports.start(names.map { URL(fileURLWithPath: "/\($0)") }, into: host.editor, limit: 100) { url, _, _ in
            await gate.pass()
            if failing { throw AttachmentError.unreadable(name: url.lastPathComponent) }
            return ComposeAttachment(name: url.lastPathComponent, mime: "text/plain", data: "aGk=")
        } onFailure: { self.failures.append($0) }
    }

    private func wait(
        until condition: () async -> Bool, file: StaticString = #filePath, line: UInt = #line
    ) async {
        let deadline = Date().addingTimeInterval(2)
        while Date() < deadline {
            if await condition() { return }
            try? await Task.sleep(for: .milliseconds(1))
        }
        XCTFail("Timed out", file: file, line: line)
    }

    private func waitForStart(_ count: Int, line: UInt = #line) async {
        await wait(until: { await gate.started == count }, line: line)
    }

    /// Long enough for a wrongly surviving task to do its damage.
    private func settle() async { try? await Task.sleep(for: .milliseconds(50)) }

    func testFilesAreAddedInOrderAndKeepLaterEdits() async {
        start(["a", "b"])
        await waitForStart(1)
        XCTAssertTrue(imports.isLoading)
        host.editor.apply { $0.body = "typed meanwhile" }
        await gate.open()
        await waitForStart(2)
        await gate.open()
        await wait { !imports.isLoading }
        XCTAssertEqual(host.draft.attachments.map(\.name), ["a", "b"])
        XCTAssertEqual(host.draft.body, "typed meanwhile")
        XCTAssertEqual(host.saved.map(\.revision), [1, 2, 3])
    }

    func testConcurrentBatchesCannotSpendTheSameRemainingBytesTwice() async {
        for name in ["one.txt", "two.txt"] {
            let gate = gate
            imports.start([URL(fileURLWithPath: "/" + name)], into: host.editor, limit: 3) { url, room, _ in
                XCTAssertEqual(room, 3)
                await gate.pass()
                return ComposeAttachment(name: url.lastPathComponent, mime: "text/plain", data: "aGk=")
            } onFailure: { self.failures.append($0) }
        }
        await waitForStart(2)
        await gate.open()
        await gate.open()
        await wait { !imports.isLoading }
        XCTAssertEqual(host.saved.count, 1)
        XCTAssertEqual(host.draft.attachments.count, 1)
        XCTAssertEqual(failures.count, 1)
        XCTAssertTrue(failures.first?.contains("limit") == true)
    }

    func testAFileNeverLandsInAnotherDraftOrAccount() async {
        for other in [
            ComposeDraft(id: "personal", accountId: "personal"), ComposeDraft(id: "d", accountId: "personal"),
        ] {
            host.draft = ComposeDraft(id: "d", accountId: "work")
            let before = await gate.started
            start(["work.pdf", "second.pdf"])
            await waitForStart(before + 1)
            host.draft = other
            await gate.open()
            await wait { !imports.isLoading }
            XCTAssertEqual(host.draft, other)
            XCTAssertTrue(host.saved.isEmpty)
            let started = await gate.started
            XCTAssertEqual(started, before + 1, "The next file must not even be read")
        }
    }

    func testCancelingStopsAFileThatIsBeingRead() async {
        start(["a", "b"])
        await waitForStart(1)
        imports.cancel()
        XCTAssertFalse(imports.isLoading)
        await gate.open()
        await settle()
        XCTAssertTrue(host.draft.attachments.isEmpty)
        XCTAssertTrue(host.saved.isEmpty, "A save here would bring a discarded draft back")
        let started = await gate.started
        XCTAssertEqual(started, 1)
    }

    func testCancelReportsEarlierFailuresBeforeTheCurrentReadReturns() async {
        start(["missing.txt", "denied.txt", "pending.txt"], failing: true)
        for count in 1...2 {
            await waitForStart(count)
            await gate.open()
        }
        await waitForStart(3)
        imports.cancel()
        imports.cancel()
        XCTAssertEqual(failures, ["“missing.txt” could not be read. “denied.txt” could not be read."])
        XCTAssertFalse(imports.isLoading)
        await gate.open()
    }

    func testCancelDoesNotReportEarlierFailuresToAnotherDraft() async {
        start(["missing.txt", "pending.txt"], failing: true)
        await waitForStart(1)
        await gate.open()
        await waitForStart(2)
        host.draft = ComposeDraft(id: "other", accountId: "work")
        imports.cancel()
        XCTAssertTrue(failures.isEmpty)
        await gate.open()
    }

    func testFailuresAreReportedOnlyForTheOpenDraft() async {
        start(["a"], failing: true)
        await waitForStart(1)
        await gate.open()
        await wait { !imports.isLoading }
        XCTAssertEqual(failures, ["“a” could not be read."])

        start(["b"], failing: true)
        await waitForStart(2)
        imports.cancel()
        await gate.open()
        await settle()
        XCTAssertEqual(failures.count, 1)
    }
}
