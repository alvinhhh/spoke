import Foundation

@main struct Smoke {
    static func main() async throws {
        if CommandLine.arguments.count == 3 && CommandLine.arguments[1] == "--interrupt-after" {
            try await Recovery.interrupt(after: CommandLine.arguments[2])
        }
        try await Recovery.verify()
        let path = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: path) }
        let key = Data((0..<32).map { _ in UInt8.random(in: 0...255) }).base64EncodedString()
        var engine: MailEngine? = try await .open(directory: path, key: key)
        let accounts: [MailAccount] = try await engine!.call(.init(op: "sample"))
        precondition(accounts.count == 2)
        let page: MailPage = try await engine!.call(.init(op: "list", limit: 2))
        let id = MailKey(accountId: "work", threadId: "quote")
        precondition(page.rows.first?.id == id && page.more && page.rows.count == 2)
        let more = MailWindow(accountId: nil, view: .inbox, query: "", visible: page.rows.count, adding: 2)
        let next = try await more.load { [mail = engine!] request in try await mail.call(request) }
        let refresh = MailWindow(accountId: nil, view: .inbox, query: "", visible: 240, adding: nil)
        let all = try await refresh.load { [mail = engine!] request in try await mail.call(request) }
        precondition(next.rows.count == 2 && !all.more)
        precondition(Array(all.rows.prefix(4)) == page.rows + next.rows)
        precondition(Set(all.rows.map(\.id)).count == all.rows.count)
        let messages: [MailMessage] = try await engine!.call(.init(op: "thread", accountId: id.accountId, threadId: id.threadId))
        precondition(messages.last!.body.contains("650"))
        let found: MailPage = try await engine!.call(.init(op: "list", query: "filing renewal"))
        precondition(found.rows.first?.id == MailKey(accountId: "personal", threadId: "renewal"))
        let receipt: MailReceipt = try await engine!.call(.init(op: "mutate", keys: [id], action: .archive), lane: .write)
        precondition(receipt.changed == 1)
        let after: MailPage = try await engine!.call(.init(op: "list"))
        precondition(!after.rows.contains(where: { $0.id == id }))
        try await engine!.perform(.init(op: "undo", receipt: receipt.receipt))
        let undone: MailPage = try await engine!.call(.init(op: "list", limit: 2))
        precondition(undone.rows.first?.id == id)
        var draft: ComposeDraft = try await engine!.call(.init(op: "compose", accountId: "work", threadId: "quote", mode: .reply))
        precondition(draft.accountId == "work" && draft.to == "maya@paper.example")
        draft.body = "Check the updated price — café ✓"
        draft.revision += 1
        let saved: ComposeDraft = try await engine!.call(.init(op: "save", draft: draft), lane: .write)
        await engine!.shutdown()
        engine = nil
        let reopened = try await MailEngine.open(directory: path, key: key)
        let drafts: [ComposeDraft] = try await reopened.call(.init(op: "drafts"))
        precondition(drafts == [saved])
        let queued: MailQueue = try await reopened.call(.init(op: "queue", draft: saved), lane: .write)
        precondition(queued.draftId == saved.id && !queued.ticket.isEmpty && queued.accountId == saved.accountId)
        let returned: ComposeDraft = try await reopened.call(queued.cancellation, lane: .write)
        precondition(returned == saved)
        let replacement: MailQueue = try await reopened.call(.init(op: "queue", draft: saved), lane: .write)
        precondition(replacement.draftId == saved.id && replacement.ticket != queued.ticket)
        do {
            let _: ComposeDraft = try await reopened.call(queued.cancellation, lane: .write)
            preconditionFailure("An old Undo canceled a different send")
        } catch let failure as MailFailure where failure.code == "conflict" {}
        let restored: ComposeDraft = try await reopened.call(replacement.cancellation, lane: .write)
        precondition(restored == saved)
        await reopened.shutdown()
        print("Swift sample passed: paging, messages, search, archive, undo, identity, recovery and outbox.")
    }
}
