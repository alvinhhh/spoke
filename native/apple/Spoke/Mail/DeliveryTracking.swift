import Foundation

/// Only settings and local event IDs cross the native boundary. Mail never
/// supplies a destination and the image service never receives a draft.
enum DeliveryTracking {
    static let sampleOrigin = "https://images.example.org"

    struct Selection: Codable, Equatable, Sendable {
        let accountId: String
        let sample: Bool
        let origin: String?
        let pixel, receipt: Bool

        var compactRequest: String? {
            switch (pixel, receipt) {
            case (true, true): "Tracking + receipt"
            case (false, false): nil
            default: description
            }
        }

        var description: String {
            switch (pixel, receipt) {
            case (true, true): "Image tracking and read receipt"
            case (true, false): "Image tracking"
            case (false, true): "Read receipt"
            case (false, false): "Delivery options"
            }
        }
    }

    /// A service can be configured for individual drafts without enabling a default.
    struct Preferences {
        private(set) var original: Selection?
        var address = "" {
            didSet {
                if Self.trimmed(oldValue) != site { pixel = false }
            }
        }
        var pixel = false
        var receipt = false

        init(_ choice: Selection? = nil) {
            original = choice
            address = choice?.origin ?? ""
            pixel = choice?.pixel ?? false
            receipt = choice?.receipt ?? false
        }

        private static func trimmed(_ address: String) -> String? {
            let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
            return value.isEmpty ? nil : value
        }

        var site: String? { Self.trimmed(address) }

        var changed: Bool {
            guard let original else { return false }
            return (!original.sample && original.origin != site)
                || original.receipt != receipt || original.pixel != pixel
        }

        func confirmation(for email: String) -> String {
            guard let original else { return "" }
            var lines = [String]()
            if receipt != original.receipt {
                lines.append(receipt ? "Request read receipts for new messages from \(email)."
                    : "Stop requesting read receipts by default for \(email).")
            }
            if original.origin != site, original.origin != nil {
                lines.append("Drafts and queued mail will stop using the previous image service. Existing links can work for up to 14 days. Stop them in Image history.")
            }
            if let site, site != original.origin || pixel != original.pixel {
                if pixel {
                    lines.append("New messages from \(email) will include an image from \(site). The service can see request times and network addresses. Events expire after 14 days.")
                } else if site != original.origin {
                    lines.append("Save \(site) for \(email). Image tracking stays off by default.")
                } else {
                    lines.append("Stop tracking new messages from \(email) by default.")
                }
            }
            return lines.joined(separator: "\n\n")
        }
    }

    struct Event: Decodable, Identifiable, Sendable {
        enum State: String, Decodable, Sendable { case active, unavailable, revoked, reserved, missing, removing }
        let eventId, subject, origin: String
        let createdAt, expiresAt: Int64
        let firstLoadAt: Int64?
        let state: State
        var id: String { eventId }
        var label: String {
            switch state {
            case .reserved: "Image created. Inclusion in sent mail unconfirmed."
            case .missing: "Image not found at the service"
            case .removing: "Deletion unconfirmed"
            case .unavailable: "Image omitted"
            case .revoked: "Tracking stopped"
            case .active: firstLoadAt == nil ? "No image load recorded" : "Images loaded"
            }
        }
    }

    enum Action: String, Encodable, Sendable { case status, configure, choose, events, refresh, revoke }

    struct Request: Encodable, Sendable {
        let op = "tracking"
        let action: Action
        let accountId: String
        var draftId: String?
        var origin: String?
        var pixel, receipt, confirmed: Bool?
        var eventId: String?
        var offset: Int?

        enum CodingKeys: String, CodingKey {
            case op, action, accountId, draftId, origin, pixel, receipt, confirmed, eventId, offset
        }

        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(op, forKey: .op)
            try c.encode(action, forKey: .action)
            try c.encode(accountId, forKey: .accountId)
            try c.encodeIfPresent(draftId, forKey: .draftId)
            if action == .choose || action == .configure {
                // Removing a service requires an explicit null.
                try c.encode(origin, forKey: .origin)
            } else {
                try c.encodeIfPresent(origin, forKey: .origin)
            }
            try c.encodeIfPresent(pixel, forKey: .pixel)
            try c.encodeIfPresent(receipt, forKey: .receipt)
            try c.encodeIfPresent(confirmed, forKey: .confirmed)
            try c.encodeIfPresent(eventId, forKey: .eventId)
            try c.encodeIfPresent(offset, forKey: .offset)
        }
    }

    static func status(_ engine: MailEngine, account: MailAccount, draft: String? = nil) async throws -> Selection {
        let choice: Selection = try await engine.extensionCall(Request(action: .status, accountId: account.id, draftId: draft))
        guard choice.accountId == account.id, choice.sample == account.sample else { throw MailFailure(code: "wrongAccount") }
        return choice
    }

    static func save(_ engine: MailEngine, account: MailAccount, draft: String?,
                     origin: String?, pixel: Bool, receipt: Bool, confirmed: Bool) async throws -> Selection {
        let change = try selectionRequest(account: account, draft: draft, origin: origin,
                                          pixel: pixel, receipt: receipt, confirmed: confirmed)
        let choice: Selection = try await engine.extensionCall(change, lane: .write)
        guard choice.accountId == account.id, choice.sample == account.sample,
              choice.pixel == pixel, choice.receipt == receipt else { throw MailFailure(code: "conflict") }
        return choice
    }

    static func selectionRequest(account: MailAccount, draft: String?, origin: String?,
                                 pixel: Bool, receipt: Bool, confirmed: Bool) throws -> Request {
        // A draft can override the pixel setting, but must keep the mailbox's origin.
        let origin = account.sample ? (pixel || origin == sampleOrigin ? sampleOrigin : nil) : origin
        guard (draft != nil || confirmed), !pixel || origin != nil else { throw MailFailure(code: "denied") }
        return Request(action: draft == nil ? .configure : .choose, accountId: account.id,
                       draftId: draft, origin: origin, pixel: pixel, receipt: receipt,
                       confirmed: draft == nil ? confirmed : nil)
    }

    static func events(_ engine: MailEngine, account: MailAccount, offset: Int = 0) async throws -> [Event] {
        try await engine.extensionCall(Request(action: .events, accountId: account.id, offset: offset))
    }

    static func update(_ event: Event, engine: MailEngine, account: MailAccount, revoke: Bool) async throws -> Event {
        guard !account.sample, event.state != .revoked else { throw MailFailure(code: "denied") }
        let query = Request(action: revoke ? .revoke : .refresh, accountId: account.id,
                            origin: event.origin, eventId: event.eventId)
        let updated: Event = try await engine.extensionCall(query, lane: .sync)
        guard updated.id == event.id, updated.origin == event.origin else { throw MailFailure(code: "conflict") }
        return updated
    }
}
