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
        let older: MailPage = try await engine!.call(.init(op: "list", query: "800"))
        guard let row = older.rows.first, row.id == id, let match = row.searchMatch,
              let original = messages.first, match.earlierMessage(in: messages, for: id) == original.id,
              let amount = match.bodyHit(in: original, for: id) else {
            preconditionFailure("Missing earlier search result")
        }
        precondition(match.text.hasPrefix("The first estimate for 400 copies of Field Notes is USD 800."))
        precondition((original.body as NSString).substring(with: amount) == "800")
        precondition(!match.text.contains("650") && row.preview.contains("650"))
        precondition(match.bodyHit(in: messages.last!, for: id) == nil)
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
        try await engine!.perform(.init(op: "setLocalAI", accountId: "work", enabled: true))
        let proposal: MailProposal = try await engine!.call(.init(op: "suggest", accountId: "work", threadId: "quote", draft: draft, instruction: ""))
        precondition(proposal.sourceIds == [messages.last!.id] && proposal.text.contains("USD 650"))
        precondition(proposal.warnings?.isEmpty == true && proposal.proposalId != nil)
        let check = MailRequest(op: "suggestionWarnings", accountId: "work", draft: draft, proposalId: proposal.proposalId,
                                editedBody: "Could you hold EUR 650 until Monday?", hasAttachments: false)
        let warnings: [WritingWarning] = try await engine!.call(check)
        precondition(warnings.contains(.init(kind: "amount", text: "EUR 650")))
        precondition(warnings.contains(.init(kind: "detail", text: "Monday")))
        try await engine!.perform(.init(op: "cancelSuggestion", accountId: "work", proposalId: proposal.proposalId))
        try await engine!.perform(.init(op: "setLocalAI", accountId: "work", enabled: false))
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
        var paused = queued
        paused.needsSignIn = true
        precondition(paused.sameQueuedMessage(as: queued))
        precondition(paused.queuedLabel(at: queued.date).hasPrefix("Sign in again to send"))
        precondition(queued.queuedLabel(at: queued.date).hasPrefix("Waiting to send"))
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
        try await verifySeparateSend(reopened)
        await reopened.shutdown()

        try await verifySeparateDraftAfterRestart(directory: path, key: key)
        print("Swift sample passed: paging, messages, search, archive, undo, identity, suggestion review, recovery, outbox and separate delivery.")
    }

    private static let recipients = "maya@paper.example, bo@paper.example"

    private static func verifySeparateDraftAfterRestart(directory: URL, key: String) async throws {
        let restarted = try await MailEngine.open(directory: directory, key: key)
        let pending: [ComposeDraft] = try await restarted.call(.init(op: "drafts"))
        let separate = pending.filter { $0.to == recipients }
        precondition(separate.count == 1)
        let row = separate[0]
        let editor: ComposeDraft = try await restarted.call(.init(op: "openDraft", accountId: row.accountId, draftId: row.id))
        precondition(editor.wasSeparate == true && editor.newComposition == true && editor.to == recipients)
        // An older client may send the list entry back without the editor’s hint.
        do {
            let _: MailQueue = try await restarted.call(.init(op: "queue", draft: row), lane: .write)
            preconditionFailure("A reopened draft was queued as a group without confirmation")
        } catch let failure as MailFailure where failure.code == "groupConfirmationRequired" {}
        let outbox: [MailQueue] = try await restarted.call(.init(op: "outbox"))
        precondition(outbox.isEmpty)
        await restarted.shutdown()
    }

    private static func verifySeparateSend(_ engine: MailEngine) async throws {
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new))
        draft.to = recipients
        draft.subject = "Proofs"
        draft.body = "Ready to review"
        draft.revision += 1
        let saved: ComposeDraft = try await engine.call(.init(op: "save", draft: draft), lane: .write)
        var choice = DeliverySelection(accountId: saved.accountId, sample: true, origin: nil, pixel: false, receipt: false)
        var request = MailRequest(op: "queueSeparately", draft: saved, expectedRevision: saved.revision, recipientCount: 2)
        choice.spokeFooter = false
        request.delivery = ConfirmedDelivery(choice)
        do {
            let _: MailQueue = try await engine.call(request, lane: .write)
            preconditionFailure("Queued with a footer the sender did not approve")
        } catch let failure as MailFailure where failure.code == "deliveryChanged" {}
        choice.spokeFooter = true
        request.delivery = ConfirmedDelivery(choice)
        let queued: MailQueue = try await engine.call(request, lane: .write)
        precondition(queued.draftId == saved.id && queued.separateCount == 2)
        let restored: ComposeDraft = try await engine.call(queued.cancellation, lane: .write)
        precondition(restored.id == saved.id && restored.wasSeparate == true && restored.to == recipients)
    }
}
