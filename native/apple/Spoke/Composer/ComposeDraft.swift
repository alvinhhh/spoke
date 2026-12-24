import Foundation

/// The draft exchanged with the host and stored by the engine.
/// Times are Unix seconds. `threadId` is nil for a new message.
///
/// A draft keeps its `id` and `accountId` for life. The host picks the account before it opens
/// the composer. Sending from another account takes a new draft with a new ID.
struct ComposeDraft: Codable, Equatable, Sendable, Identifiable {
    let id: String
    let accountId: String
    var threadId: String?
    /// Comma-separated. The composer writes complete recipients as bare addresses, without
    /// names. Anything incomplete stays as typed, and `issues` reports it.
    var to: String
    var cc: String
    var bcc: String
    var subject: String
    var body: String
    var attachments: [ComposeAttachment]
    var sendAt: Int64?
    var remindAt: Int64?
    /// Goes up by one with every edit in the composer. The host must not change it while the
    /// draft is open.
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

    /// Always true. A new message is as fixed to its account as a reply is.
    var isIdentityLocked: Bool { true }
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
