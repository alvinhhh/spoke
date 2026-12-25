import Foundation

extension PredraftSettings {
    var active: Bool { enabled && !paused && dailyLimit > 0 }
}

private struct AssistanceSettings: Decodable, Sendable {
    let accountId: String
    let predraft: PredraftSettings
}

private struct UpdatePreparation: Encodable, Sendable {
    let op = "setPredraft"
    let accountId: String
    let enabled, paused: Bool
    let dailyLimit: Int
    let excludedSenders: [String]
}

extension Workspace {
    func preparation(for account: String) async throws -> PredraftSettings {
        guard let engine else { throw MailFailure(code: "storage") }
        let current: AssistanceSettings = try await engine.call(.init(op: "getAI", accountId: account))
        guard current.accountId == account else { throw MailFailure(code: "wrongAccount") }
        return current.predraft
    }

    func updatePreparation(_ rules: PredraftSettings, for account: String) async throws {
        guard let engine, enabledAI.contains(account) else { throw MailFailure(code: "denied") }
        let request = UpdatePreparation(accountId: account, enabled: rules.enabled, paused: rules.paused,
                                        dailyLimit: rules.dailyLimit, excludedSenders: rules.excludedSenders)
        try await engine.extensionPerform(request)
        guard enabledAI.contains(account) else { return }
        forgetPrepared(for: account)
        if rules.active { preparingMailboxes.insert(account) }
        prepareReplies()
    }

    func refreshPreparation(for account: String) async {
        forgetPrepared(for: account)
        guard let rules = try? await preparation(for: account),
              rules.active, enabledAI.contains(account) else { return }
        preparingMailboxes.insert(account)
        prepareReplies()
    }

    func forgetPrepared(for account: String) {
        preparationTask?.cancel()
        preparingMailboxes.remove(account)
        preparedReplies = preparedReplies.filter { $0.key.accountId != account }
    }

    /// Give the open conversation priority. A small look-ahead runs on the
    /// utility queue only while the editor is closed. Eligibility, freshness
    /// and the per-mailbox usage budget are checked again by the Rust engine.
    func prepareReplies() {
        preparationTask?.cancel()
        guard let engine, !preparingMailboxes.isEmpty, query.isEmpty, editor == nil,
              pendingEditor == nil, !working, !summaryLoading else { return }
        let keys = rows.prefix(6).map(\.id)
        var candidates = selection.map { [$0] } ?? []
        candidates += keys.filter { $0 != selection }
        candidates = candidates.filter { preparingMailboxes.contains($0.accountId) && enabledAI.contains($0.accountId) }
        guard !candidates.isEmpty else { return }
        let visible = Set(candidates)
        preparedReplies = preparedReplies.filter { visible.contains($0.key) }
        preparationTask = Task(priority: .utility) { [weak self] in
            do {
                try await Task.sleep(for: .milliseconds(250))
                for key in candidates {
                    try Task.checkCancellation()
                    guard let self, self.editor == nil, self.pendingEditor == nil,
                          self.preparingMailboxes.contains(key.accountId),
                          self.rows.contains(where: { $0.id == key }) else { return }
                    let request = MailRequest(op: "predraft", accountId: key.accountId, threadId: key.threadId)
                    let answer: MailProposal? = try? await engine.call(request, lane: .sync)
                    try Task.checkCancellation()
                    guard self.editor == nil, self.preparingMailboxes.contains(key.accountId) else { return }
                    self.preparedReplies[key] = answer
                    try await Task.sleep(for: .milliseconds(120))
                }
            } catch { /* Foreground work always wins. */ }
        }
    }
}
