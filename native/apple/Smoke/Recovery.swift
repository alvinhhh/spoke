import Darwin
import Foundation

/// Exercise the native binding and the encrypted WAL without calling shutdown.
/// Each worker has an isolated synthetic mailbox. It never starts a sync loop.
enum Recovery {
    private struct Scenario: Codable {
        let database: URL
        let key: String
        let due: Int64
    }

    private static let reply = "Does the USD 650 estimate still include delivery?\nCafé • 금요일"
    private static let emphasis = DraftFormat(start: 9, length: 7, style: DraftFormat.Trait.bold.rawValue)
    private static let quote = MailKey(accountId: "work", threadId: "quote")
    private static let weekend = MailKey(accountId: "personal", threadId: "weekend")

    static func interrupt(after action: String) async throws -> Never {
        let fixture = try JSONDecoder().decode(Scenario.self, from: FileHandle.standardInput.readDataToEndOfFile())
        let engine = try await MailEngine.open(directory: fixture.database, key: fixture.key)
        if action == "save" {
            let accounts: [MailAccount] = try await engine.call(.init(op: "sample"), lane: .write)
            precondition(accounts.count == 2 && accounts.allSatisfy(\.sample))
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: quote.accountId,
                                                                 threadId: quote.threadId, mode: .reply))
            draft.body = "Checking the print run"
            draft.revision += 1
            let first: ComposeDraft = try await engine.call(.init(op: "save", draft: draft), lane: .write)
            let receipt: MailReceipt = try await engine.call(.init(op: "mutate", keys: [weekend], action: .archive), lane: .write)
            precondition(receipt.changed == 1)
            draft.body = reply
            draft.formatting = [emphasis]
            draft.sendAt = fixture.due
            draft.revision += 1
            let saved: ComposeDraft = try await engine.call(
                .init(op: "save", draft: draft, expectedRevision: first.revision), lane: .write)
            precondition(saved == draft)
        } else {
            precondition(action == "schedule")
            let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts"))
            precondition(drafts.count == 1 && drafts[0].body == reply && drafts[0].sendAt == fixture.due)
            precondition(drafts[0].formatting == [emphasis])
            let queued: MailQueue = try await engine.call(.init(op: "queue", draft: drafts[0]), lane: .write)
            precondition(queued.due == fixture.due && !queued.ticket.isEmpty)
        }
        withExtendedLifetime(engine) {
            // Darwin can return from kill before it schedules signal delivery.
            guard kill(getpid(), SIGKILL) == 0 else { _exit(71) }
            _ = pause()
        }
        _exit(72)
    }

    private static func runWriter(_ action: String, _ fixture: Scenario) async throws {
        try await Task.detached {
            let input = Pipe()
            let worker = Process()
            worker.executableURL = URL(fileURLWithPath: CommandLine.arguments[0])
            worker.arguments = ["--interrupt-after", action]
            worker.standardInput = input
            let data = try JSONEncoder().encode(fixture)
            try worker.run()
            try input.fileHandleForWriting.write(contentsOf: data)
            try input.fileHandleForWriting.close()
            worker.waitUntilExit()
            precondition(worker.terminationReason == .uncaughtSignal && worker.terminationStatus == SIGKILL)
        }.value
    }

    static func verify() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let key = Data((0..<32).map { _ in UInt8.random(in: 0...255) }).base64EncodedString()
        let fixture = Scenario(database: directory, key: key, due: Int64(Date().timeIntervalSince1970) + 3600)

        try await runWriter("save", fixture)
        let first = try await MailEngine.open(directory: directory, key: key)
        let page: MailPage = try await first.call(.init(op: "list"))
        precondition(page.rows.first?.id == quote && !page.rows.contains { $0.id == weekend })
        let drafts: [ComposeDraft] = try await first.call(.init(op: "drafts"))
        precondition(drafts.count == 1)
        let saved = drafts[0]
        precondition(saved.body == reply && saved.threadId == quote.threadId && saved.accountId == quote.accountId)
        precondition(saved.to == "maya@paper.example" && saved.sendAt == fixture.due)
        let before: [MailQueue] = try await first.call(.init(op: "outbox"))
        precondition(before.isEmpty)
        await first.shutdown()

        try await runWriter("schedule", fixture)
        let second = try await MailEngine.open(directory: directory, key: key)
        let items: [MailQueue] = try await second.call(.init(op: "outbox"))
        precondition(items.count == 1 && items[0].draftId == saved.id && items[0].accountId == saved.accountId)
        precondition(items[0].due == fixture.due)
        let restored: ComposeDraft = try await second.call(items[0].cancellation, lane: .write)
        precondition(restored == saved)
        let after: [MailQueue] = try await second.call(.init(op: "outbox"))
        precondition(after.isEmpty)
        await second.shutdown()
        print("Recovered the last draft revision, an archive and one scheduled message after abrupt process exits.")
    }
}
