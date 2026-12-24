import Foundation

/// The draft exchanged with the host and stored by the engine.
/// Times are Unix seconds. `threadId` is nil for a new message.
struct ComposeDraft: Codable, Equatable, Sendable, Identifiable {
    var id: String
    var accountId: String
    var threadId: String?
    /// Comma-separated addresses, as they would appear in the message header.
    var to: String
    var cc: String
    var bcc: String
    var subject: String
    var body: String
    var attachments: [ComposeAttachment]
    var sendAt: Int64?
    var remindAt: Int64?
    /// Owned by the host. The composer passes it through and never changes it.
    var revision: Int64

    init(
        id: String,
        accountId: String,
        threadId: String? = nil,
        to: String = "",
        cc: String = "",
        bcc: String = "",
        subject: String = "",
        body: String = "",
        attachments: [ComposeAttachment] = [],
        sendAt: Int64? = nil,
        remindAt: Int64? = nil,
        revision: Int64 = 0
    ) {
        self.id = id
        self.accountId = accountId
        self.threadId = threadId
        self.to = to
        self.cc = cc
        self.bcc = bcc
        self.subject = subject
        self.body = body
        self.attachments = attachments
        self.sendAt = sendAt
        self.remindAt = remindAt
        self.revision = revision
    }

    /// Replies stay on the account that received the thread.
    var isIdentityLocked: Bool { threadId != nil }
}

struct ComposeAttachment: Codable, Equatable, Sendable {
    var name: String
    var mime: String
    /// File contents, base64 encoded.
    var data: String

    init(name: String, mime: String, data: String) {
        self.name = name
        self.mime = mime
        self.data = data
    }

    /// Decoded size, worked out from the base64 length without decoding.
    var byteCount: Int {
        let padding = data.utf8.suffix(2).filter { $0 == UInt8(ascii: "=") }.count
        return max(0, data.utf8.count / 4 * 3 - padding)
    }
}
