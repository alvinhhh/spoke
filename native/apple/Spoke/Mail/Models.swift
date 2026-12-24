import Foundation

enum MailProvider: String, Codable, Sendable { case gmail, graph }

struct MailAccount: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let provider: MailProvider
    let email, name: String
    let aliases: [String]
    let signature: String
    let sample: Bool
    var shortName: String { sample ? (id == "work" ? "Work" : "Personal") : email }
}

struct MailKey: Codable, Hashable, Sendable, Identifiable {
    var accountId, threadId: String
    var id: Self { self }
}

struct MailRow: Codable, Hashable, Identifiable, Sendable {
    var accountId, threadId, sender, subject, preview: String
    var at: Int64
    var unread, starred: Bool
    var count: Int
    var hasAttachments: Bool
    var category, reason, folder: String
    var id: MailKey { MailKey(accountId: accountId, threadId: threadId) }
    var date: Date { Date(timeIntervalSince1970: Double(at)) }
}

struct MailMessage: Codable, Equatable, Identifiable, Sendable {
    let id, accountId, threadId, internetId, inReplyTo: String
    let references: [String]
    let from, senderName, subject, body, revision: String
    let to, cc: [String]
    let at: Int64
    let attachments: [ComposeAttachment]
    let labels: [String]
    let unread, starred: Bool
    let folder: String
    var sender: String { senderName.isEmpty ? from : senderName }
    var date: Date { Date(timeIntervalSince1970: Double(at)) }
}

struct MailPage: Decodable, Sendable {
    let rows: [MailRow]
    let more, incomplete, offline: Bool
    let version: UInt64
}
struct MailReceipt: Decodable, Sendable { let receipt: String; let changed: Int }
struct MailChange: Decodable, Sendable { let keys: [MailKey]; let version: UInt64; let reset: Bool }
struct MailQueue: Decodable, Identifiable, Sendable {
    let draftId, accountId, subject, state: String
    let due: Int64
    var id: String { draftId }
    var date: Date { Date(timeIntervalSince1970: Double(due)) }
}
struct MailDraftRow: Decodable, Identifiable, Sendable {
    let id, accountId, subject, to: String
    let revision, updated: Int64
    let hasAttachments: Bool
}
struct DraftPage: Decodable, Sendable {
    let rows: [MailDraftRow]
    let more: Bool
}
struct DeliveryIssues: Decodable, Sendable {
    struct Problem: Decodable, Sendable {
        let draftId, state: String
        let retryAt: Int64
    }
    struct Unconfirmed: Decodable, Sendable {
        let accountId, draftId, internetId, subject: String
        let attemptedAt: Int64
        let replied: Bool
    }
    struct Earlier: Decodable, Sendable {
        let draftId, internetId: String
        let sentAt: Int64
        let unchanged: Bool
    }
    let drafts: [Problem]
    let uncertain: [Unconfirmed]
    let earlier: [Earlier]
}
struct MailStatus: Decodable, Sendable {
    let incomplete, offline, localAI: Bool
    let pending, failed: Int
    let conflicts: [String]
    let retryAfter: Int64?
}
struct MailProposal: Decodable, Sendable {
    let text: String
    let message: String?
    let sourceIds: [String]
    let revision: Int64
    let proposalId: String?
    let expiresAt: Int64?
}
struct ProviderResult: Decodable, Sendable { let more: Bool; let changed: Int; let incomplete: Bool? }
struct AuthorizationStart: Decodable, Sendable { let url: URL; let session: String }
struct AuthorizationTokens: Codable, Sendable { let accessToken, refreshToken: String; let expiresAt: Int64 }
struct MailFilters: Decodable, Sendable {
    let from: String?
    let unread, starred, hasAttachment: Bool
    let text: String
    var query: String {
        [from.map { "from:\($0)" }, unread ? "is:unread" : nil, starred ? "is:starred" : nil,
         hasAttachment ? "has:attachment" : nil, text.isEmpty ? nil : text].compactMap { $0 }.joined(separator: " ")
    }
}

enum MailView: String, Codable, CaseIterable, Identifiable, Sendable {
    case inbox, starred, snoozed, sent, reminders, all, archive, trash, important, needsReply, waiting, newsletters
    var id: String { rawValue }
    var title: String {
        switch self {
        case .all: return "All Mail"
        case .needsReply: return "Needs Reply"
        case .reminders: return "Follow-ups"
        default: return rawValue.capitalized
        }
    }
    var icon: String {
        switch self {
        case .inbox: return "tray"
        case .starred: return "star"
        case .snoozed: return "clock"
        case .sent: return "paperplane"
        case .reminders: return "bell"
        case .all: return "tray.full"
        case .archive: return "archivebox"
        case .trash: return "trash"
        case .important: return "flag"
        case .needsReply: return "arrowshape.turn.up.left"
        case .waiting: return "hourglass"
        case .newsletters: return "newspaper"
        }
    }
}

enum ComposeMode: String, Encodable, Sendable { case new, reply, replyAll, forward }
struct MailAction: Encodable, Sendable {
    let kind: String
    var value: Bool?
    var folder: String?
    var label: String?
    static let archive = MailAction(kind: "archive")
    static let trash = MailAction(kind: "trash")
    static let restore = MailAction(kind: "move", folder: "inbox")
    static func read(_ read: Bool) -> Self { MailAction(kind: "read", value: read) }
    static func star(_ star: Bool) -> Self { MailAction(kind: "star", value: star) }
}

/// Typed envelope shared by the worker queues. Secrets are never persisted in a request log.
struct MailRequest: Encodable, Sendable {
    let op: String
    var accountId, threadId, messageId, draftId: String?
    var view: MailView?
    var query: String?
    var index, limit, offset: Int?
    var keys: [MailKey]?
    var action: MailAction?
    var receipt: String?
    var mode: ComposeMode?
    var draft: ComposeDraft?
    var until: Int64?
    var since: UInt64?
    var enabled, discardUnsent: Bool?
    var provider: MailProvider?
    var token, expectedId, session, clientId, refreshToken, instruction, category, name, text: String?
    var sender, proposalId, editedBody, internetId: String?
    var confirmed: Bool?
}
struct MailFailure: LocalizedError, Equatable, Sendable {
    let code: String
    var errorDescription: String? {
        switch code {
        case "invalid": return "Check the address, dates and attachment size."
        case "storage": return "Couldn’t unlock the mail cache. Unlock this device and try again."
        case "offline": return "Offline. Showing cached mail."
        case "unauthorized": return "Sign in again to refresh this account."
        case "denied": return "Access wasn’t granted."
        case "wrongAccount": return "The account changed. Reopen the original account."
        case "chooseSender": return "Choose the receiving address before replying."
        case "conflict": return "This item changed. Refresh and review it before continuing."
        case "unsent": return "This account has unsent drafts or queued mail."
        case "uncertain": return "Delivery is uncertain. Check Sent before trying again."
        case "rateLimited": return "The provider asked Spoke to wait. Refresh will resume later."
        case "unavailable": return "That action is unavailable for this account."
        case "registration": return "Provider sign-in isn’t configured in this build. You can try the sample inbox."
        case "cancelled": return "Canceled."
        default: return "Couldn’t complete the action. Try again."
        }
    }
}
