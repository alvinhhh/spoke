import Foundation

enum MailProvider: String, Codable, Sendable {
    case gmail, graph, imap, pop3
    var title: String {
        switch self {
        case .gmail: "Google"
        case .graph: "Microsoft"
        case .imap: "IMAP"
        case .pop3: "POP3"
        }
    }

    var isStandard: Bool { self == .imap || self == .pop3 }
}

struct MailServerSettings: Codable, Sendable, Equatable {
    var provider: MailProvider
    var email, username, incomingHost: String
    var incomingPort: Int
    var smtpUsername, smtpHost: String
    var smtpPort: Int
    var startTls: Bool // SMTP
    var incomingStartTls = false
}

extension MailServerSettings {
    private enum CodingKeys: String, CodingKey {
        case provider, email, username, incomingHost, incomingPort, smtpUsername, smtpHost, smtpPort, startTls, incomingStartTls
    }

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        provider = try fields.decode(MailProvider.self, forKey: .provider)
        email = try fields.decode(String.self, forKey: .email)
        username = try fields.decode(String.self, forKey: .username)
        incomingHost = try fields.decode(String.self, forKey: .incomingHost)
        incomingPort = try fields.decode(Int.self, forKey: .incomingPort)
        smtpUsername = try fields.decode(String.self, forKey: .smtpUsername)
        smtpHost = try fields.decode(String.self, forKey: .smtpHost)
        smtpPort = try fields.decode(Int.self, forKey: .smtpPort)
        startTls = try fields.decode(Bool.self, forKey: .startTls)
        // Older saved credentials always used implicit TLS, even on a custom port.
        incomingStartTls = fields.contains(.incomingStartTls) ? try fields.decode(Bool.self, forKey: .incomingStartTls) : false
    }

    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(provider, forKey: .provider)
        try fields.encode(email, forKey: .email)
        try fields.encode(username, forKey: .username)
        try fields.encode(incomingHost, forKey: .incomingHost)
        try fields.encode(incomingPort, forKey: .incomingPort)
        try fields.encode(smtpUsername, forKey: .smtpUsername)
        try fields.encode(smtpHost, forKey: .smtpHost)
        try fields.encode(smtpPort, forKey: .smtpPort)
        try fields.encode(startTls, forKey: .startTls)
        if incomingStartTls { try fields.encode(true, forKey: .incomingStartTls) }
    }
}

struct MailSettingsResult: Decodable, Sendable {
    let provider: MailProvider?
    let settings: MailServerSettings?
    let pop3Settings: MailServerSettings?
    let restriction: String?
}

struct MailAccount: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let provider: MailProvider
    let email, name: String
    let aliases: [String]
    let signature: String
    let sample: Bool
    var shortName: String { sample ? (id == "work" ? "Work" : "Personal") : email }
    var sampleLabel: String { sample ? "\(shortName) · Sample" : shortName }
}

struct MailSenderOptions: Decodable, Sendable {
    let accountId, email: String
    let addresses: [String]
    let previousSender: String?

    func includes(_ address: String) -> Bool {
        addresses.contains { $0.caseInsensitiveCompare(address) == .orderedSame }
    }

    func checked(for account: MailAccount, saved: Bool) throws -> Self {
        func plain(_ value: String) -> Bool {
            let parts = value.split(separator: "@", omittingEmptySubsequences: false)
            return parts.count == 2 && parts.allSatisfy { !$0.isEmpty }
                && value.utf8.count <= 254 && value.utf8.allSatisfy { $0 > 32 && $0 < 127 }
                && !value.contains(where: { "<>,;".contains($0) })
        }
        guard accountId == account.id, account.email.caseInsensitiveCompare(email) == .orderedSame,
              addresses.first?.caseInsensitiveCompare(email) == .orderedSame,
              addresses.count <= 256, addresses.allSatisfy(plain),
              Set(addresses.map { $0.lowercased() }).count == addresses.count else {
            throw MailFailure(code: "wrongAccount")
        }
        if let previousSender {
            guard saved, plain(previousSender), !includes(previousSender) else {
                throw MailFailure(code: "wrongAccount")
            }
        }
        return self
    }
}

struct MailKey: Codable, Hashable, Sendable, Identifiable {
    var accountId, threadId: String
    var id: Self { self }
}

/// One active follow-up. The Follow-ups view adds the earliest to its row. The reader asks for all of them.
struct FollowUp: Codable, Hashable, Sendable {
    let draftId, revision: String
    let due: Int64
    var recipient: String? = nil
    let count: Int

    var date: Date { Date(timeIntervalSince1970: TimeInterval(due)) }
    func isDue(at now: Date) -> Bool { date <= now }
}

struct MailRow: Codable, Hashable, Identifiable, Sendable {
    var accountId, threadId, sender, subject, preview: String
    var at: Int64
    var unread, starred: Bool
    var count: Int
    var hasAttachments: Bool
    var category, reason, folder: String
    var hasDraft: Bool? = nil
    var searchMatch: SearchMatch? = nil
    var followUp: FollowUp? = nil
    var inInbox: Bool? = nil
    var related: Bool? = nil
    var inboxArrival: UInt64? = nil
    var inboxThrough: UInt64? = nil
    var inboxCandidate: UInt64? = nil
    // Older responses identify only the newest message's folder.
    var isInInbox: Bool { inInbox ?? (folder == "inbox") }

    struct ActionTarget: Hashable {
        let key: MailKey
        let at: Int64
        let count: Int
        let folder: String
        let inInbox: Bool
    }

    var actionTarget: ActionTarget {
        ActionTarget(key: id, at: at, count: count, folder: folder, inInbox: isInInbox)
    }

    var replyLabel: String {
        if searchMatch?.earlier == true { return "Reply to latest" }
        return hasDraft == true ? "Reply or resume draft" : "Reply"
    }
    var replyAllLabel: String { searchMatch?.earlier == true ? "Reply all to latest" : "Reply all" }
    var forwardLabel: String { searchMatch?.earlier == true ? "Forward latest" : "Forward" }
    var id: MailKey { MailKey(accountId: accountId, threadId: threadId) }
    var date: Date { Date(timeIntervalSince1970: Double(at)) }
}

struct BodyRun: Codable, Equatable, Sendable {
    let start, length, style: Int
}

/// A web address found by the mail parser. Offsets count UTF-16 units in the original body.
struct MessageLink: Codable, Equatable, Sendable {
    let start, length: Int
    let host, url: String
    var repeats: [Int]? = nil
}

struct FormattedLink: Codable, Equatable, Sendable {
    let slot: Int
    let host, url: String
}

struct AttachmentPreview: Decodable, Sendable, CustomStringConvertible {
    let text: String
    var description: String { "AttachmentPreview(<redacted>)" }
}

struct AttachmentInfo: Codable, Equatable, Sendable {
    let bytes: Int64
    let version: String
    var canPreviewText: Bool? = nil

    var displaySize: String {
        bytes.formatted(.byteCount(style: .file, spellsOutZero: false))
    }
}

struct PictureLayout: Codable, Equatable, Sendable {
    struct Item: Codable, Equatable, Sendable {
        let offset: Int
        let alt: String
        let remote: Bool
        var sameAs: Int? = nil
    }
    let version: String
    let sender: String?
    let items: [Item]
}

/// The app named by the sender's own mail headers. It is unverified and says
/// nothing about who wrote the message.
enum SendingApp: String, Codable, Sendable {
    case claude, chatGpt, codex, appleMail, outlook, thunderbird, unknown

    /// A name this version does not know must not make the message unreadable.
    init(from decoder: Decoder) throws {
        let name = try? decoder.singleValueContainer().decode(String.self)
        self = name.flatMap(Self.init(rawValue:)) ?? .unknown
    }

    var name: String? {
        switch self {
        case .claude: "Claude"
        case .chatGpt: "ChatGPT"
        case .codex: "Codex"
        case .appleMail: "Apple Mail"
        case .outlook: "Outlook"
        case .thunderbird: "Thunderbird"
        case .unknown: nil
        }
    }
}

struct MailMessage: Codable, Equatable, Identifiable, Sendable {
    let id, accountId, threadId, internetId, inReplyTo: String
    let references: [String]
    let from, senderName, subject, body, revision: String
    let to, cc: [String]
    var bcc: [String]? = nil
    let at: Int64
    let attachments: [ComposeAttachment]
    var attachmentInfo: [AttachmentInfo?]? = nil
    let labels: [String]
    var unread: Bool
    let starred: Bool

    var isUnsent: Bool {
        folder.caseInsensitiveCompare("drafts") == .orderedSame ||
            folder.caseInsensitiveCompare("outbox") == .orderedSame
    }

    func file(at index: Int) -> AttachmentInfo? {
        guard let attachmentInfo, attachmentInfo.count == attachments.count,
              attachmentInfo.indices.contains(index), let file = attachmentInfo[index],
              file.bytes >= 0, !file.version.isEmpty else { return nil }
        return file
    }

    func attachmentRequest(at index: Int, preview: Bool = false) throws -> MailRequest {
        guard let file = file(at: index), !preview || file.canPreviewText == true else {
            throw MailFailure(code: "conflict")
        }
        return MailRequest(op: preview ? "previewAttachment" : "attachment", accountId: accountId, messageId: id,
                           index: index, fileVersion: file.version)
    }

    /// Share only the delivered message in view. Other messages, headers and
    /// draft text never become part of the system share item.
    static func textForSharing(in thread: [MailMessage], key: MailKey) -> String? {
        guard let last = thread.last(where: { $0.folder != "drafts" }),
              last.accountId == key.accountId, last.threadId == key.threadId,
              !last.body.isEmpty, !last.labels.contains("spoke:body-unavailable") else { return nil }
        return last.body
    }

    var bodyRuns: [BodyRun]? = nil
    var readerHtml: String? = nil
    var htmlVersion: Int? = nil
    var needsHtmlRefresh: Bool? = nil
    var canRequestHtml: Bool? = nil
    var canLoadFormatting: Bool {
        guard !isUnsent, !id.hasPrefix("smtp-copy:"), !labels.contains("spoke:body-unavailable"),
              formatSender == nil else { return false }
        // Older layouts can omit actions or embedded pictures.
        if readerHtml != nil {
            return canRequestHtml == true && (needsHtmlRefresh == true || (1...3).contains(htmlVersion ?? 0))
        }
        return needsHtmlRefresh == true || canRequestHtml == true
    }
    var htmlRefreshIssue: String? = nil
    var formatSender: String? = nil
    var webLinks: [MessageLink]? = nil
    var formattedLinks: [FormattedLink]? = nil
    var remoteImages: Int? = nil
    var suspectedTrackers: Int? = nil
    var pictures: PictureLayout? = nil
    var imagesScanned: Bool? = nil
    var needsImageRefresh: Bool {
        guard pictures == nil, imagesScanned != true, folder != "drafts", !id.hasPrefix("smtp-copy:") else { return false }
        return (remoteImages ?? 0) > (suspectedTrackers ?? 0) || attachments.contains {
            let mime = $0.mime.prefix { $0 != ";" }.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return ["image/jpeg", "image/jpg", "image/png", "image/webp", "image/gif"].contains(mime)
        }
    }
    var receiptRequested: Bool? = nil
    var sentWith: SendingApp? = nil
    var autoSubmitted: Bool? = nil
    /// Lines for message details. The app and automatic mail are separate facts.
    var originLabels: [String] {
        var labels = [String]()
        if let app = sentWith?.name { labels.append("Reported mail app · " + app) }
        if autoSubmitted == true { labels.append("Automated message") }
        return labels
    }
    var canReplyAll: Bool? = nil
    var composeVersion: String? = nil
    var contentVersion: String? = nil
    let folder: String
    var sender: String { senderName.isEmpty ? from : senderName }
    var date: Date { Date(timeIntervalSince1970: Double(at)) }
}

struct MessageLoad: Equatable, Sendable {
    let account: MailAccount
    let key: MailKey
    let messageId, revision: String
    let contentVersion: String?
    let refreshFormatting: Bool
    let automaticFormatting: Bool
    let hasSavedLayout: Bool
    let formattingIssue: String?

    var manualLayoutRefresh: Bool { refreshFormatting && hasSavedLayout && !automaticFormatting }
    var loadForSender: Bool { refreshFormatting && !manualLayoutRefresh }

    init?(_ message: MailMessage, account: MailAccount) {
        guard !account.sample, message.accountId == account.id, message.folder != "drafts",
              message.labels.contains("spoke:body-unavailable") || message.needsImageRefresh || message.canLoadFormatting,
              [account.id, message.threadId, message.id].allSatisfy({
                  !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
              }),
              (account.provider.isStandard && message.revision.isEmpty) ||
                !message.revision.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        self.account = account
        key = MailKey(accountId: account.id, threadId: message.threadId)
        messageId = message.id
        revision = message.revision
        contentVersion = message.contentVersion
        refreshFormatting = message.canLoadFormatting
        automaticFormatting = refreshFormatting && message.needsHtmlRefresh == true
        hasSavedLayout = message.readerHtml != nil
        switch message.htmlRefreshIssue {
        case nil: formattingIssue = nil
        case "notFound": formattingIssue = "The original message is no longer on the server."
        case "tooLarge": formattingIssue = "The original message is too large to load."
        default: formattingIssue = "The original message is unavailable."
        }
    }

    struct PictureReceipt {
        let key: MailKey
        let messageId: String
        let version: String

        func matches(_ message: MailMessage) -> Bool {
            message.accountId == key.accountId && message.threadId == key.threadId && message.id == messageId
                && message.pictures?.version == version && !message.labels.contains("spoke:body-unavailable")
        }
    }

    func pictureReceipt(_ result: ProviderResult) -> PictureReceipt? {
        guard result.changed > 0, let version = result.readerImageVersion, !version.isEmpty else { return nil }
        return PictureReceipt(key: key, messageId: messageId, version: version)
    }

    static func failure(_ error: Error) -> String {
        guard let failure = error as? MailFailure else { return "Couldn’t load this message. Try again." }
        switch failure.code {
        case "conflict", "invalid": return "This message changed. Reopen the conversation."
        case "unavailable": return "This message is unavailable or too large to load."
        case "rateLimited": return "The mail provider is busy. Try again later."
        case "unauthorized": return "Sign in again in Settings to load this message."
        default: return failure.localizedDescription
        }
    }
}

struct MailPage: Decodable, Sendable {
    let rows: [MailRow]
    let more, incomplete, offline: Bool
    let version: UInt64
    var offlineAccounts: Set<String>? = nil
    var canTryRelated: Bool? = nil
    var shorterQuery: String? = nil
}
struct MailReceipt: Decodable, Sendable {
    let receipt: String
    let changed: Int
    var changedKeys: [MailKey]? = nil
}
struct MailChange: Decodable, Sendable {
    let keys: [MailKey]
    let version: UInt64
    let reset: Bool
    var draftMarkersOnly: Bool? = nil

    func affectsMessages(in key: MailKey) -> Bool {
        reset || (draftMarkersOnly != true && keys.contains(key))
    }
}

extension Date {
    func deliveryTime(relativeTo now: Date, calendar: Calendar = .current, locale: Locale = .current) -> String {
        let style = Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar,
                                     timeZone: calendar.timeZone)
        if calendar.isDate(self, inSameDayAs: now) {
            return "Today at \(formatted(style))"
        }
        if let tomorrow = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)),
           calendar.isDate(self, inSameDayAs: tomorrow) {
            return "Tomorrow at \(formatted(style))"
        }
        return formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: locale,
                                          calendar: calendar, timeZone: calendar.timeZone))
    }
}

struct MailQueue: Decodable, Equatable, Identifiable, Sendable {
    #if os(macOS)
    static let schedulingNote = "You can close the window. Sending waits if you quit Spoke or this Mac is asleep or offline."
    static let outboxNote = "Spoke retries queued mail automatically when this Mac is awake and online. You can close the window. Quitting pauses delivery."
    #else
    static let schedulingNote = "iOS can delay background sends. Reopen Spoke while online to retry overdue mail."
    static let outboxNote = "Spoke retries queued mail automatically when open and online. iOS may delay background sends."
    #endif

    let draftId, accountId, subject, state, ticket: String
    let due: Int64
    var threadId: String?
    var doneAfterSend: Bool?
    var toPreview: String?
    var fromPreview: String?
    var needsSignIn: Bool?
    /// How many messages this one ticket stands for until sending starts. Nil for ordinary mail,
    /// and for each message once they are sent on their own.
    var separateCount: Int?
    var separateLabel: String? {
        separateCount.flatMap { $0 > 1 ? "\($0) separate messages" : nil }
    }
    /// A group still in the outbox was only checked, never sent. Its draft is a different matter.
    var heldSeparateNote: String? {
        guard separateLabel != nil, state == "failed" || state == "uncertain" else { return nil }
        return "Spoke hasn’t sent any of these messages. The original draft may have been changed or sent elsewhere. Check Drafts and Sent in your mail account before trying again."
    }
    var waitingForSignIn: Bool { state == "queued" && needsSignIn == true }

    func sameQueuedMessage(as other: Self) -> Bool {
        guard state == "queued", !ticket.isEmpty else { return false }
        var updated = self
        updated.needsSignIn = other.needsSignIn
        return updated == other
    }

    func queuedLabel(at now: Date, reply: Bool = false) -> String {
        let time = date.deliveryTime(relativeTo: now)
        if waitingForSignIn { return "Sign in again to send · \(time)" }
        if state == "queued", now.timeIntervalSince(date) >= 60 {
            return reply ? "Reply overdue · \(time)" : "Overdue · \(time)"
        }
        if date <= now { return "Waiting to send · \(time)" }
        return reply ? "Reply scheduled · \(time)" : "Scheduled · \(time)"
    }

    var recipientLine: String? { addressLine("To", toPreview) }
    var senderLine: String? { addressLine("From", fromPreview) }

    private func addressLine(_ label: String, _ preview: String?) -> String? {
        guard let preview else { return nil }
        let address = preview.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return address.isEmpty ? nil : label + " " + address
    }
    var id: String { ticket }
    func belongs(to key: MailKey) -> Bool {
        !key.threadId.isEmpty && accountId == key.accountId && threadId == key.threadId
    }
    var cancellation: MailRequest {
        .init(op: "cancelSend", accountId: accountId, draftId: draftId, ticket: ticket)
    }
    var date: Date { Date(timeIntervalSince1970: Double(due)) }
}
struct MailDraftRow: Decodable, Equatable, Identifiable, Sendable {
    let id, accountId, subject, to: String
    let revision, updated: Int64
    let hasAttachments: Bool
    let hasCc, hasBcc: Bool?
    var preview: String?
    var ccPreview, bccPreview: String?

    mutating func clearPreviews() {
        preview = nil
        ccPreview = nil
        bccPreview = nil
    }

    struct Key: Hashable {
        let accountId, draftId: String
    }
    var key: Key { .init(accountId: accountId, draftId: id) }
    var editDate: Date? {
        guard updated > 0, updated <= Int64(Date().timeIntervalSince1970) + 86400 else { return nil }
        return Date(timeIntervalSince1970: Double(updated))
    }
    var copies: String? {
        switch (hasCc == true, hasBcc == true) {
        case (true, true): "Cc and Bcc"
        case (true, false): "Cc"
        case (false, true): "Bcc"
        default: nil
        }
    }
}
struct DraftPage: Decodable, Equatable, Sendable {
    let rows: [MailDraftRow]
    let more: Bool
}
struct FolderBadges: Decodable, Equatable, Sendable {
    let drafts, outbox: Int
    let blocked: Bool

    static let empty = FolderBadges(drafts: 0, outbox: 0, blocked: false)
}

// Retain identity across identical reads. A button from an old account list
// must not open or remove a newly connected mailbox's search.
final class SavedSearch: Decodable, Sendable, Identifiable, Equatable {
    let name, query: String
    let accountIds: [String]
    var accountId: String? { accountIds.count == 1 ? accountIds[0] : nil }

    static func validate(_ rows: [SavedSearch], allowed: Set<String>) throws {
        var seen: [Data: Set<String>] = [:]
        for row in rows {
            let owners = Set(row.accountIds)
            let key = Data(row.name.utf8)
            guard !owners.isEmpty, owners.count == row.accountIds.count,
                  owners == allowed || (owners.count == 1 && owners.isSubset(of: allowed)),
                  seen[key, default: []].isDisjoint(with: owners) else { throw MailFailure(code: "wrongAccount") }
            seen[key, default: []].formUnion(owners)
        }
    }

    static func == (lhs: SavedSearch, rhs: SavedSearch) -> Bool {
        lhs.accountIds == rhs.accountIds && lhs.name.utf8.elementsEqual(rhs.name.utf8)
            && lhs.query.utf8.elementsEqual(rhs.query.utf8)
    }
}

struct MailboxOverview: Decodable, Sendable {
    let drafts: DraftPage
    let outbox: [MailQueue]
    let delivery: [String: DeliveryIssues]
    let searches: [String: String]
    var savedSearches: [SavedSearch]? = nil

    func validate(scope: String?, accounts: [String], previews: Bool) throws {
        let allowed = Set(scope.map { [$0] } ?? accounts)
        guard allowed.isSubset(of: accounts),
              Set(delivery.keys) == allowed,
              delivery.allSatisfy({ id, issues in issues.uncertain.allSatisfy { $0.accountId == id } }),
              drafts.rows.allSatisfy({
                  allowed.contains($0.accountId) && (previews || ($0.preview == nil && $0.ccPreview == nil && $0.bccPreview == nil))
              }),
              outbox.allSatisfy({ allowed.contains($0.accountId) }),
              scope != nil || searches.isEmpty else { throw MailFailure(code: "wrongAccount") }
        try SavedSearch.validate(savedSearches ?? [], allowed: allowed)
    }
}

struct DeliveryIssues: Decodable, Equatable, Sendable {
    struct Problem: Decodable, Equatable, Sendable {
        let draftId, state: String
        let retryAt: Int64
    }
    struct Unconfirmed: Decodable, Equatable, Sendable {
        let accountId, draftId, internetId, subject: String
        let attemptedAt: Int64
        let replied: Bool
    }
    struct Earlier: Decodable, Equatable, Sendable {
        let draftId, internetId: String
        let sentAt: Int64
        let unchanged: Bool
    }
    let drafts: [Problem]
    let uncertain: [Unconfirmed]
    let earlier: [Earlier]
}
struct AddressChange: Decodable, Equatable, Sendable {
    let accountId, previousAddress, newAddress, challenge: String
    let expiresAt: Int64

    func matches(_ account: MailAccount, at time: Date = Date()) -> Bool {
        !account.sample && !account.provider.isStandard && account.id == accountId
            && account.email == previousAddress && !newAddress.isEmpty && !challenge.isEmpty
            && previousAddress.caseInsensitiveCompare(newAddress) != .orderedSame
            && Double(expiresAt) > time.timeIntervalSince1970
    }

    var request: MailRequest {
        .init(op: "confirmAddress", accountId: accountId, previousAddress: previousAddress,
              newAddress: newAddress, challenge: challenge)
    }
}

struct MailStatus: Decodable, Sendable {
    var addressChange: AddressChange?
    let incomplete, offline, localAI: Bool
    var historyPending: Bool?
    /// All cached messages in this mailbox, including recent arrivals.
    var historyMessages: Int?
    /// Gmail's current mailbox size, independent of the local cache.
    var historyTotal: Int?
    /// An expired checkpoint can require a new pass over existing mail.
    var historyChecked: Int?
    var historyStalled: Bool?
    var historyRetryAfter: Int64?
    var folderListPaused: Bool?
    var historyResumeAt: Int64?
    let deviceModel: Bool?
    let pending, failed: Int
    var lostEdits: Int?
    var outgoingError: String?
    var retryableChanges: Int { max(0, failed - (lostEdits ?? 0)) }
    let conflicts: [String]
    let retryAfter: Int64?
    var nextSendAt: Int64?
    var lastSyncedAt: Int64?
    var inboxCheckedAt: Int64?

    struct Coverage: Equatable {
        let historyPending: Bool
        let messages: Int?
        let rechecked: Int?
        let gmailTotal: Int?
        let stalled: Bool
        let historyRetryAfter: Int64?
        let folderListPaused: Bool
        let historyResumeAt: Int64?
        let offline: Bool
        let retryAfter: Int64?
        let outgoingIssue: String?

        init?(_ status: MailStatus, provider: MailProvider? = nil) {
            guard status.incomplete || status.historyPending == true || status.historyStalled == true else { return nil }
            historyPending = status.historyPending == true
            stalled = status.historyStalled == true
            historyRetryAfter = stalled ? status.historyRetryAfter : nil
            folderListPaused = historyRetryAfter != nil && status.folderListPaused == true
            historyResumeAt = historyPending ? status.historyResumeAt : nil
            rechecked = status.historyChecked.flatMap { $0 >= 0 ? $0 : nil }
            messages = historyPending ? status.historyMessages.flatMap { $0 >= 0 ? $0 : nil } : nil
            if provider == .gmail, historyPending, let total = status.historyTotal,
               let count = status.historyChecked ?? messages, count >= 0, total > 0, count <= total {
                gmailTotal = total
            } else {
                gmailTotal = nil
            }
            offline = status.offline
            retryAfter = status.retryAfter
            outgoingIssue = status.outgoingError.flatMap { MailFailure(code: $0).errorDescription }
        }
    }

    struct Check: Equatable, Sendable {
        let date: Date
        let inbox: Bool

        func note(at now: Date) -> String? {
            guard date <= now else { return nil }
            let today = Calendar.current.isDate(date, inSameDayAs: now)
            let time = date.formatted(date: today ? .omitted : .abbreviated, time: .shortened)
            return inbox ? "Inbox checked \(time)" : "Last synced \(time)"
        }
    }

    func lastSync(for account: MailAccount, at now: Date = .now) -> Check? {
        guard !account.sample else { return nil }
        func check(_ seconds: Int64?, inbox: Bool) -> Check? {
            guard let seconds, seconds > 0, TimeInterval(seconds) <= now.timeIntervalSince1970 else { return nil }
            return Check(date: Date(timeIntervalSince1970: TimeInterval(seconds)), inbox: inbox)
        }
        return check(inboxCheckedAt, inbox: true) ?? check(lastSyncedAt, inbox: false)
    }
}
struct WritingWarning: Decodable, Hashable, Sendable {
    let kind, text: String
}
struct MailProposal: Decodable, Equatable, Sendable {
    let warnings: [WritingWarning]?
    let text: String
    let message: String?
    let sourceIds: [String]
    let revision: Int64
    let proposalId: String?
    let expiresAt: Int64?

    struct Fact: Decodable, Equatable, Sendable {
        struct Source: Decodable, Equatable, Sendable {
            let accountId, threadId, messageId, revision: String
        }
        let source: Source
    }
    var facts: [Fact]? = nil

    // The store may already have a newer copy than the one in the reader.
    // Each run of facts from the same message has one link in the summary.
    func matchesReader(_ key: MailKey, messages: [MailMessage]) -> Bool {
        guard let facts else { return false }
        var links: [String] = []
        for fact in facts {
            let source = fact.source
            guard source.accountId == key.accountId, source.threadId == key.threadId,
                  messages.contains(where: {
                      $0.id == source.messageId && $0.accountId == key.accountId &&
                      $0.threadId == key.threadId && $0.revision == source.revision && !$0.isUnsent
                  }) else { return false }
            if links.last != source.messageId { links.append(source.messageId) }
        }
        return links == sourceIds && text.isEmpty == links.isEmpty
    }
}
struct ProviderResult: Decodable, Sendable {
    let more: Bool
    let changed: Int
    let incomplete: Bool?
    /// A folder read failed, even though the account check returned a result.
    var partial: Bool?
    var limited: Bool?
    var outgoingError: String?
    /// Earliest time to request the next page, in Unix seconds.
    var resumeAt: Int64?
    /// Cached messages may be verified without changing any thread.
    var checked: Int?
    /// A saved history page can be requested immediately after a quiet check.
    var historyReady: Bool?
    var readerImageVersion: String?
}

/// When to read a mailbox again after a provider limit or a spent read budget.
/// Every mailbox waits on its own, and nothing here starts any work.
struct SyncRecovery {
    /// Without a usable time from the provider, and between attempts that didn't get through.
    static let fallback: TimeInterval = 60

    private struct Wait {
        let email: String
        var at: Date
        enum Reason { case provider, budget, retry, nextPage }
        var reason: Reason

        func isDue(at now: Date) -> Bool {
            let remaining = at.timeIntervalSince(now)
            if remaining <= 0 { return true }
            // After a clock correction only local delays can become longer
            // than their original interval. Allow a second of timer skew.
            switch reason {
            case .nextPage: return remaining > 5 + 1
            case .retry: return remaining > SyncRecovery.fallback + 1
            case .provider, .budget: return false
            }
        }
    }
    private var waits = [String: Wait]()
    private struct Check {
        let email: String
        var intervalStart: Date
        enum Outcome { case success, offline, failed }
        let outcome: Outcome
        var retryInbox = false
        enum OfflineRetry: Equatable { case available, pending(Date), used }
        var offlineRetry = OfflineRetry.available
    }
    private var checks = [String: Check]()

    // Remember what failed without scheduling another page until the network
    // returns or the normal retry becomes due.
    func retryInbox(_ account: MailAccount) -> Bool {
        guard account.provider == .graph, let check = checks[account.id], check.email == account.email else { return false }
        return check.retryInbox
    }

    // The last attempt before sleep may itself have been offline.
    mutating func connectionReturned() {
        for (id, check) in checks where check.outcome == .offline {
            checks[id]?.offlineRetry = .available
        }
    }

    /// A successful catch-up in one account shouldn't postpone the others.
    /// A send deadline and an explicit refresh have their own paths.
    func due(_ accounts: [MailAccount], at now: Date, background: Bool, returning: Bool) -> Set<String> {
        Set(accounts.compactMap { account -> String? in
            let id = account.id
            guard !account.sample else { return nil }
            let check = checks[id].flatMap { $0.email == account.email ? $0 : nil }
            let resumed = returning && check?.outcome == .offline
            let retry: Bool
            if case .pending(let at) = check?.offlineRetry { retry = now >= at }
            else { retry = false }
            if let wait = waits[id], wait.email == account.email, !wait.isDue(at: now),
               !(wait.reason == .retry && (resumed || retry)) {
                return nil
            }
            guard let check, !resumed, !retry else { return id }
            let elapsed = now.timeIntervalSince(check.intervalStart)
            if elapsed < 0 { return id }
            if returning && elapsed >= 3 { return id }
            let interval: TimeInterval = account.provider == .graph ? 15 : 30
            let delay = check.outcome == .success ? (background ? interval * 2 : interval) : Self.fallback
            return elapsed >= delay ? id : nil
        })
    }

    func isWaiting(_ account: String) -> Bool { waits[account] != nil }

    /// The usual refresh leaves these alone. A refresh the user asks for doesn't.
    func paused(at now: Date) -> Set<String> {
        Set(waits.filter { $0.value.reason == .provider && $0.value.at > now }.keys)
    }

    func providerPause(_ account: MailAccount, at now: Date) -> Date? {
        guard let wait = waits[account.id], wait.email == account.email,
              wait.reason == .provider, wait.at > now else { return nil }
        return wait.at
    }

    /// Each deadline is returned once. An attempt that gets interrupted has another one later.
    mutating func takeDue(at now: Date) -> Set<String> {
        let due = Set(waits.filter { $0.value.isDue(at: now) }.keys)
        for id in due { postpone(id, at: now) }
        return due
    }

    mutating func succeeded(_ account: MailAccount, more: Bool, resumeAt: Int64?, at now: Date, advancing: Bool = false) {
        checks[account.id] = Check(email: account.email, intervalStart: now, outcome: .success)
        if let resumeAt { wait(account, until: resumeAt, reason: .budget, at: now) }
        else if more {
            // The five-second timer starts before a page finishes. Leave room
            // for the next tick after a productive burst, without spinning on
            // a quiet folder rotation or shortening an explicit provider wait.
            let pause: TimeInterval = advancing ? 2 : 5
            waits[account.id] = Wait(email: account.email, at: now.addingTimeInterval(pause), reason: .nextPage)
        }
        else { waits[account.id] = nil }
    }

    /// Replies are only part of the mailbox, so older mail keeps its place after a budget pause.
    mutating func repliesChecked(_ account: MailAccount, resumeAt: Int64?, at now: Date) {
        if let resumeAt { wait(account, until: resumeAt, reason: .budget, at: now) }
        else if waits[account.id]?.reason == .provider {
            // The receive-only check couldn't push outstanding edits.
            waits[account.id] = Wait(email: account.email, at: now, reason: .retry)
        }
    }

    mutating func failed(_ account: MailAccount, code: String?, retryAfter: Int64?, at now: Date, inboxFirst: Bool = false) {
        let offline = code == "offline"
        // A follow-up can check for replies before the next full Inbox pull.
        // Another offline result must not consume the pending request.
        let retry = offline && (inboxFirst || retryInbox(account))
        // Wi-Fi can come back after wake without a route change. Try
        // once after ten seconds, then keep the usual offline interval.
        var check = Check(email: account.email, intervalStart: now, outcome: offline ? .offline : .failed,
                          retryInbox: retry)
        if offline {
            let previous = checks[account.id]
            let first = previous?.email != account.email || previous?.offlineRetry == .available
            check.offlineRetry = first ? .pending(now.addingTimeInterval(10)) : .used
            // The extra check shouldn't postpone the ordinary one. If the
            // request took the whole minute, start a fresh wait instead.
            if let previous, previous.email == account.email, previous.outcome == .offline,
               (0..<Self.fallback).contains(now.timeIntervalSince(previous.intervalStart)) {
                check.intervalStart = previous.intervalStart
            }
        }
        checks[account.id] = check
        switch code {
        case "rateLimited": wait(account, until: retryAfter, reason: .provider, at: now)
        // Only the user can resolve these.
        case "unauthorized", "addressChanged", "wrongAccount", "denied", "registration": waits[account.id] = nil
        // Being offline doesn't use up the attempt.
        default:
            if let wait = waits[account.id], wait.isDue(at: now) || (offline && wait.reason == .retry) {
                postpone(account.id, at: check.intervalStart)
            }
        }
    }

    /// Drops removed mailboxes and those that now have another address.
    mutating func keep(_ accounts: [MailAccount]) {
        checks = checks.filter { id, check in accounts.contains { $0.id == id && $0.email == check.email } }
        waits = waits.filter { id, wait in accounts.contains { $0.id == id && $0.email == wait.email } }
    }

    private mutating func wait(_ account: MailAccount, until: Int64?, reason: Wait.Reason, at now: Date) {
        let date = until.map { Date(timeIntervalSince1970: TimeInterval($0)) }
        waits[account.id] = Wait(email: account.email, at: date.flatMap { $0 > now ? $0 : nil }
            ?? now.addingTimeInterval(Self.fallback), reason: reason)
    }

    private mutating func postpone(_ id: String, at now: Date) {
        waits[id]?.at = now.addingTimeInterval(Self.fallback)
        waits[id]?.reason = .retry
    }
}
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
    // The engine's `followUps` view has every active follow-up. Its `reminders` view only has those due.
    case inbox, unreadInbox, starred, snoozed, sent, reminders = "followUps", all, archive, trash, important, needsReply, waiting, newsletters
    var id: String { rawValue }
    var title: String {
        switch self {
        case .unreadInbox: return "Unread"
        case .all: return "All Mail"
        case .archive: return "Done"
        case .needsReply: return "Needs Reply"
        case .reminders: return "Follow-ups"
        default: return rawValue.capitalized
        }
    }
    var icon: String {
        switch self {
        case .inbox: return "tray"
        case .unreadInbox: return "envelope.badge"
        case .starred: return "star"
        case .snoozed: return "clock"
        case .sent: return "paperplane"
        case .reminders: return "bell"
        case .all: return "tray.full"
        case .archive: return "checkmark.circle"
        case .trash: return "trash"
        case .important: return "flag"
        case .needsReply: return "arrowshape.turn.up.left"
        case .waiting: return "hourglass"
        case .newsletters: return "newspaper"
        }
    }
}

enum ComposeMode: String, Encodable, Sendable { case new, reply, replyAll, forward }
enum OtherReply: String, Decodable, Sendable {
    case drafts, outbox, uncertain, withdrawn

    var inDrafts: Bool { self == .drafts || self == .withdrawn }
    var explanation: String {
        switch self {
        case .drafts: "Another reply to this conversation is in Drafts."
        case .outbox: "Another reply to this conversation is in Outbox."
        case .uncertain: "A reply may already have been sent. Check Outbox before replying again."
        case .withdrawn: "An earlier version may have been sent. Check Drafts and Sent before replying again."
        }
    }
}

struct SavedReplyContext: Decodable, Equatable, Sendable {
    let sender: String
    let parentVerified: Bool
    let preview: String
}

struct MailReplyStart: Decodable, Sendable {
    let draft: ComposeDraft
    let resumed, recipientsChanged: Bool
    let otherReply: OtherReply?
    var replyContext: SavedReplyContext?
}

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

struct MailPassword: Encodable, Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    private let incoming: String
    private var outgoing: String?

    init?(incoming: String, outgoing: String? = nil) {
        guard Self.valid(incoming), outgoing.map(Self.valid) ?? true else { return nil }
        self.incoming = incoming
        self.outgoing = outgoing
    }

    private static func valid(_ value: String) -> Bool {
        value.utf8.count <= 1024 && value.unicodeScalars.contains { !$0.properties.isWhitespace }
            && !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    var incomingOnly: Self {
        var copy = self
        copy.outgoing = nil
        return copy
    }

    // The original record is raw UTF-8. LF cannot occur in a password, so it
    // reserves the version tag, separates fields and detects a truncated pair.
    private static let tag = Data("\nSpoke-Mail-Password-1\n".utf8)

    // A damaged or unknown pair still needs two fresh passwords on reconnect.
    static func hasPairPrefix(_ stored: Data) -> Bool { stored.first == 0x0A }

    var stored: Data {
        guard let outgoing else { return Data(incoming.utf8) }
        return Self.tag + Data("\(incoming)\n\(outgoing)\n".utf8)
    }

    init?(stored: Data) {
        if Self.hasPairPrefix(stored) {
            guard stored.starts(with: Self.tag) else { return nil }
            let payload = stored.dropFirst(Self.tag.count)
            let fields: [Data] = payload.split(separator: 0x0A, maxSplits: 2, omittingEmptySubsequences: false)
            guard fields.count == 3, fields[2].isEmpty,
                  let incoming = String(bytes: fields[0], encoding: .utf8),
                  let outgoing = String(bytes: fields[1], encoding: .utf8) else { return nil }
            self.init(incoming: incoming, outgoing: outgoing)
        } else {
            guard let shared = String(data: stored, encoding: .utf8) else { return nil }
            self.init(incoming: shared)
        }
    }

    func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        if let outgoing {
            try value.encode(["incoming": incoming, "outgoing": outgoing])
        } else {
            try value.encode(incoming)
        }
    }

    var description: String { "MailPassword(redacted)" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Typed envelope shared by the worker queues. Secrets are never persisted in a request log.
enum UndoSendDelay: Int, CaseIterable, Sendable {
    case five = 5, ten = 10, twenty = 20, thirty = 30

    static let preference = "undoSendSeconds"
}

struct ViewedMessage: Encodable, Sendable {
    let id, revision: String
    var bodyMissing: Bool? = nil
    var contentVersion: String? = nil
}

struct ComposeSource: Encodable, Sendable, Equatable {
    let id: String
    let version: String?
}

/// Account and draft settings restored with a discarded message.
struct DeliverySelection: Codable, Equatable, Sendable {
    let accountId: String
    let sample: Bool
    let origin: String?
    let pixel, receipt: Bool
    /// The “Sent with Spoke” link. It needs no image service and no receipt.
    var spokeFooter = true

    private enum CodingKeys: String, CodingKey {
        case accountId, sample, origin, pixel, receipt, spokeFooter
    }
}

extension DeliverySelection {
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        accountId = try fields.decode(String.self, forKey: .accountId)
        sample = try fields.decode(Bool.self, forKey: .sample)
        origin = try fields.decodeIfPresent(String.self, forKey: .origin)
        pixel = try fields.decode(Bool.self, forKey: .pixel)
        receipt = try fields.decode(Bool.self, forKey: .receipt)
        spokeFooter = try fields.decodeIfPresent(Bool.self, forKey: .spokeFooter) ?? true
    }
}

/// The approved options, which the engine compares with the current ones before it queues anything.
struct ConfirmedDelivery: Encodable, Equatable, Sendable {
    let origin: String?
    let pixel, receipt, spokeFooter: Bool

    init(_ choice: DeliverySelection) {
        origin = choice.origin
        pixel = choice.pixel
        receipt = choice.receipt
        spokeFooter = choice.spokeFooter
    }

    private enum CodingKeys: String, CodingKey { case origin, pixel, receipt, spokeFooter }

    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        // No service is a choice too, so it is an explicit null.
        try fields.encode(origin, forKey: .origin)
        try fields.encode(pixel, forKey: .pixel)
        try fields.encode(receipt, forKey: .receipt)
        try fields.encode(spokeFooter, forKey: .spokeFooter)
    }
}

struct MailRequest: Encodable, Sendable {
    let op: String
    var accountId, threadId, messageId, draftId: String?
    var sourceThreadId: String?
    var messageRevision: String?
    var view: MailView?
    var query: String?
    var index, limit, offset: Int?
    var fileVersion: String?
    var includePreview: Bool?
    var includeSavedSearches: Bool?
    var keys: [MailKey]?
    var messages: [ViewedMessage]?
    var action: MailAction?
    var receipt: String?
    var mode: ComposeMode?
    var expectedSource: ComposeSource?
    var draft: ComposeDraft?
    var until: Int64?
    var since: UInt64?
    var enabled, discardUnsent: Bool?
    var provider: MailProvider?
    var token, expectedId, instruction, category, name, text: String?
    var sender, proposalId, editedBody, internetId: String?
    var hasAttachments: Bool?
    var confirmed: Bool?
    var settings: MailServerSettings?
    var appPassword: MailPassword?
    var background: Bool?
    var inboxFirst: Bool?
    var email: String?
    var previousAddress, newAddress, challenge: String?
    var expectedRevision: Int64?
    var ticket: String?
    var recoveryId: String?
    var restoreDelivery: DeliverySelection?
    var undoDiscard: Bool? = nil
    var requireSingle: Bool?
    /// Only for the queue operations, after the user chose to send a missing draft.
    var acknowledgeMissing: Bool?
    var undoSeconds: Int?
    var accountIds: [String]?
    var remove: Bool?
    /// Only for `queueSeparately`, which requires both.
    var recipientCount: Int? = nil
    var delivery: ConfirmedDelivery? = nil
    /// Only for `queue` or `queueAndDone`, after the user agreed that everyone gets one message.
    var acknowledgeGroup: Bool? = nil
}
struct MailFailure: LocalizedError, Equatable, Sendable {
    let code: String
    var signInDescription: String {
        switch code {
        case "offline": return "Check your connection and try signing in again."
        case "rateLimited": return "Wait a few minutes, then try signing in again."
        case "conflict": return "Wait for the account change to finish, then try signing in again."
        case "unauthorized": return "Sign-in failed. Try again."
        case "denied": return "Mail access was denied. Sign in again and allow access to mail, or contact your administrator."
        default: return errorDescription ?? "Sign-in failed. Try again."
        }
    }

    var errorDescription: String? {
        switch code {
        case "invalid": return "Check the address, dates and attachment size."
        case "deliveryUnavailable": return "Couldn’t check delivery options. Try again."
        case "deliveryChanged": return "Delivery options changed. Review them and choose Send again."
        case "groupConfirmationRequired": return "You chose Send separately for this draft before. Choose Send again to review who can see the addresses."
        case "emptyReply": return "Write a reply or attach a file."
        case "loadBeforeForward": return "Load the full message before forwarding it."
        case "replyTargetChanged": return "This conversation changed. Check the latest message."
        case "draftMissing": return "This draft was removed on another device and may have been sent there. Check Sent first."
        case "native": return "This version of Spoke needs a matching mail engine. Reinstall the app."
        case "storage": return "Couldn’t unlock the mail cache. Unlock this device and try again."
        case "certificate": return "Can’t verify the mail server certificate. Check the server name and device clock."
        case "offline": return "Offline. Showing cached mail."
        case "smtpLogin": return "Sending paused. Sign in again to the outgoing server."
        case "smtpUnavailable": return "Outgoing server unavailable. Queued messages will retry."
        case "unauthorized": return "Sign in again to refresh this account."
        case "denied": return "Access wasn’t granted."
        case "syncBusy": return "Sync is in progress. Try again when it finishes."
        case "addressChanged": return "Your mail address changed. Sign in again in Settings to review it."
        case "wrongAccount": return "The account changed. Reopen the original account."
        case "chooseSender": return "Choose a From address."
        case "senderUnavailable": return "This address can no longer send through this account."
        case "conflict": return "This item changed. Refresh and review it before continuing."
        case "cleanup": return "The account was removed. Spoke will retry deleting its saved credentials."
        case "unsent": return "This account has unsent drafts or queued mail."
        case "uncertain": return "Delivery is uncertain. Check Sent before trying again."
        case "rateLimited": return "The provider asked Spoke to wait. Refresh will resume later."
        case "unavailable": return "That action is unavailable for this account."
        case "registration": return "This build isn’t configured for this provider. Install a build with sign-in enabled."
        case "signInWindow": return "Bring Spoke to the front and try signing in again."
        case "signInBrowser": return "Couldn’t open the browser. Check your default browser and try again."
        case "googleAlreadyConnected": return "That Google account is already in Spoke. Choose another account or reconnect in Settings."
        case "googleWindow": return "Close the previous Google sign-in window and try again."
        case "signInTimeout": return "Sign-in timed out. Try again."
        case "googleClient": return "Google didn’t recognize this app. Check for an update to Spoke."
        case "googleRequest": return "Google couldn’t complete sign-in. Try again or check for an update."
        case "cancelled": return "Canceled."
        default: return "Couldn’t complete the action. Try again."
        }
    }
}
