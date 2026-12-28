import Foundation

struct InboxHistory: Decodable, Sendable {
    struct Milestone: Decodable, Sendable { let days: Int; let earned: Bool }
    let enabled, complete, today: Bool
    let inboxCount, days, streak, best: Int
    let milestones: [Milestone]
    var confirmsClear: Bool { complete && inboxCount == 0 }
    enum Action: String, Encodable, Sendable { case status, enable, disable, reset }

    private struct Query: Encodable, Sendable {
        let op = "achievements"
        let accountId: String
        let action: Action
        let offsetMinutes = TimeZone.autoupdatingCurrent.secondsFromGMT() / 60
    }

    static func fetch(_ engine: MailEngine, accountId: String, action: Action = .status) async throws -> Self {
        try await engine.extensionCall(Query(accountId: accountId, action: action), lane: .write)
    }
}

struct LocalRule: Codable, Equatable, Sendable {
    var id: String?
    var label = ""
    var enabled = false
    var sender, domain, recipient, subject: String?
    var hasAttachment: Bool?
    var summary: String {
        func condition(_ value: String?, _ describe: (String) -> String) -> String? {
            guard let text = value?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
            return describe(text)
        }
        return [
            condition(sender) { "From \($0)" },
            condition(domain) { "From @\($0)" },
            condition(recipient) { "To or Cc \($0)" },
            condition(subject) { "Subject contains “\($0)”" },
            hasAttachment.map { $0 ? "With files" : "No files" }
        ].compactMap { $0 }.joined(separator: " · ")
    }
    var canSave: Bool {
        !label.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !summary.isEmpty && (sender == nil || domain == nil)
    }
}

enum Labels {
    enum Action: String, Encodable, Sendable {
        case list, save, delete, preview, apply, undo, labels, remove, restore, cleanup
    }
    struct Request: Encodable, Sendable {
        let op = "rules"
        let accountId: String
        let action: Action
        var id: String?
        var rule: LocalRule?
        var threadId: String?
        var messageId: String?
        var messageIds: [String]?
        var label, sender, receipt: String?
    }
    struct Index: Decodable, Sendable {
        struct Batch: Decodable, Sendable {
            let label, receipt: String
            let count: Int
            let at: Int64
        }
        let rules, suggestions: [LocalRule]
        let undo: [Batch]
    }
    struct Thread: Decodable, Sendable {
        struct Entry: Decodable, Sendable {
            let messageId: String
            let labels, exceptions: [String]
        }
        let messages: [Entry]
    }
    struct Hit: Decodable, Sendable {
        let messageId, threadId, sender, subject: String
        let at: Int64
        var date: Date { Date(timeIntervalSince1970: Double(at)) }
    }
    struct Preview: Decodable, Sendable {
        let matches: [Hit]
        let hasMore: Bool
    }
    struct Applied: Decodable, Sendable { let count: Int; let receipt: String }
    struct Archive: Encodable, Sendable {
        let op = "cleanupArchive"
        let accountId: String
        let sender: String
        let threadIds: [String]
    }
}

struct LabelContext: Identifiable {
    let account: MailAccount
    let key: MailKey
    let messages: [MailMessage]
    var id: MailKey { key }

    init?(row: MailRow, accounts: [MailAccount], messages: [MailMessage]) {
        guard let a = accounts.first(where: { $0.id == row.accountId }),
              !messages.isEmpty, messages.allSatisfy({
                  $0.accountId == row.accountId && $0.threadId == row.threadId
              }) else { return nil }
        self.account = a
        self.key = row.id
        self.messages = messages
    }
}
