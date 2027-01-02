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
    var body: String {
        didSet {
            guard let runs = formatting, !oldValue.utf8.elementsEqual(body.utf8) else { return }
            // Rewriting the message must never discard a file. A picture
            // without a position in the new text becomes a normal attachment.
            let edit = DraftFormat.Edit(from: oldValue, to: body)
            let rebased = edit.apply(to: runs)
            formatting = rebased.isEmpty ? nil : rebased
        }
    }
    var formatting: [DraftFormat]?
    var attachments: [ComposeAttachment]
    var sendAt: Int64?
    var remindAt: Int64?
    /// Goes up by one with every edit in the composer. The host must not change it while the
    /// draft is open.
    var revision: Int64
    /// True only from the engine, for a draft it knows was started as a new message. Copies,
    /// replies and forwards leave it out. It describes the origin and is not part of the content,
    /// so it is never compared or written back.
    private(set) var newComposition: Bool?
    /// Also only from the engine: this draft was queued with Send separately before.
    private(set) var wasSeparate: Bool?

    init(
        id: String,
        accountId: String,
        threadId: String? = nil,
        to: String = "",
        cc: String = "",
        bcc: String = "",
        subject: String = "",
        body: String = "",
        formatting: [DraftFormat]? = nil,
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
        self.formatting = formatting
        self.attachments = attachments
        self.sendAt = sendAt
        self.remindAt = remindAt
        self.revision = revision
    }

    private enum CodingKeys: String, CodingKey {
        case id, accountId, threadId, to, cc, bcc, subject, body, formatting, attachments, sendAt, remindAt, revision
        case newComposition, wasSeparate
    }

    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(id, forKey: .id)
        try fields.encode(accountId, forKey: .accountId)
        try fields.encodeIfPresent(threadId, forKey: .threadId)
        try fields.encode(to, forKey: .to)
        try fields.encode(cc, forKey: .cc)
        try fields.encode(bcc, forKey: .bcc)
        try fields.encode(subject, forKey: .subject)
        try fields.encode(body, forKey: .body)
        try fields.encodeIfPresent(formatting, forKey: .formatting)
        try fields.encode(attachments, forKey: .attachments)
        try fields.encodeIfPresent(sendAt, forKey: .sendAt)
        try fields.encodeIfPresent(remindAt, forKey: .remindAt)
        try fields.encode(revision, forKey: .revision)
    }

    static func == (a: Self, b: Self) -> Bool {
        a.id == b.id && a.accountId == b.accountId && a.threadId == b.threadId && a.revision == b.revision
            && a.to == b.to && a.cc == b.cc && a.bcc == b.bcc && a.subject == b.subject && a.body == b.body && a.formatting == b.formatting
            && a.sendAt == b.sendAt && a.remindAt == b.remindAt && a.attachments == b.attachments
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
