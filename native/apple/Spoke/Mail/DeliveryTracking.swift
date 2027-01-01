import Foundation

/// Only settings and local event IDs cross the native boundary. Mail never
/// supplies a destination and the image service never receives a draft.
enum DeliveryTracking {
    static let sampleOrigin = "https://images.example.org"
    static let spokeOrigin = "https://spoke-open.alvinhua.ng"

    /// How long an image added from now on can work. History shows each actual expiry.
    static func retention(for origin: String) -> String {
        origin == spokeOrigin
            ? "New links and load records last up to 365 days. Cloudflare recovery copies can last up to 7 more."
            : "New links last up to 14 days."
    }

    struct Selection: Codable, Equatable, Sendable {
        let accountId: String
        let sample: Bool
        let origin: String?
        let pixel, receipt: Bool
        /// The “Sent with Spoke” link. It needs no image service and no receipt.
        var spokeFooter = true

        private enum CodingKeys: String, CodingKey {
            case accountId, sample, origin, pixel, receipt, spokeFooter
        }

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

    /// Only a mailbox can offer Spoke's service. The offer stays apart from the
    /// selection, so neither a request nor an Undo snapshot can contain it.
    struct MailboxOptions: Decodable, Sendable {
        let selection: Selection
        let offer: String?

        private enum CodingKeys: String, CodingKey { case hostedOrigin }

        init(from decoder: Decoder) throws {
            selection = try Selection(from: decoder)
            let hosted = try decoder.container(keyedBy: CodingKeys.self)
                .decodeIfPresent(String.self, forKey: .hostedOrigin)
            offer = !selection.sample && hosted == DeliveryTracking.spokeOrigin ? hosted : nil
        }
    }

    /// A service can be configured for individual drafts without enabling a default.
    struct Preferences {
        private(set) var original: Selection?
        private(set) var offer: String?
        private var custom = ""
        var address = "" {
            didSet {
                if Self.trimmed(oldValue) != site { pixel = false }
            }
        }
        var pixel = false
        var receipt = false
        var spokeFooter = true

        init(_ choice: Selection? = nil, offer: String? = nil) {
            original = choice
            self.offer = offer
            address = choice?.origin ?? ""
            pixel = choice?.pixel ?? false
            receipt = choice?.receipt ?? false
            spokeFooter = choice?.spokeFooter ?? true
        }

        /// Nil unless this mailbox can switch to or from Spoke's service.
        var switchLabel: String? {
            guard let offer else { return nil }
            return site == offer ? "Use a custom service" : "Use Spoke’s service"
        }

        /// Only fills in the address. Image tracking stays off until it is chosen again.
        mutating func switchService() {
            guard let offer else { return }
            if site == offer {
                address = custom
            } else {
                custom = address
                address = offer
            }
        }

        private static func trimmed(_ address: String) -> String? {
            let value = address.trimmingCharacters(in: .whitespacesAndNewlines)
            return value.isEmpty ? nil : value
        }

        var site: String? { Self.trimmed(address) }

        private var requestsChanged: Bool {
            guard let original else { return false }
            return (!original.sample && original.origin != site)
                || original.receipt != receipt || original.pixel != pixel
        }

        var requiresConfirmation: Bool {
            original?.sample == false && requestsChanged
        }

        var changed: Bool {
            guard let original else { return false }
            return requestsChanged || original.spokeFooter != spokeFooter
        }

        func confirmation(for email: String) -> String {
            guard let original else { return "" }
            var lines = [String]()
            if receipt != original.receipt {
                lines.append(receipt ? "Request read receipts for new messages from \(email)."
                    : "Stop requesting read receipts by default for \(email).")
            }
            if spokeFooter != original.spokeFooter {
                lines.append(spokeFooter ? "Add “Sent with Spoke” to new messages from \(email)."
                    : "Stop adding “Sent with Spoke” by default for \(email).")
            }
            if original.origin != site, original.origin != nil {
                lines.append("Drafts and queued mail will stop using the previous image service. Existing links work until they expire. Stop them in Image history.")
            }
            if let site, site != original.origin || pixel != original.pixel {
                if pixel {
                    lines.append("New messages from \(email) will include an image from \(site). The service can see request times, network addresses and a broad client type, such as phone or proxy. \(DeliveryTracking.retention(for: site))")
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
        var recipient: String?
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
        var pixel, receipt, spokeFooter, confirmed: Bool?
        var eventId: String?
        var offset: Int?

        enum CodingKeys: String, CodingKey {
            case op, action, accountId, draftId, origin, pixel, receipt, spokeFooter, confirmed, eventId, offset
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
            try c.encodeIfPresent(spokeFooter, forKey: .spokeFooter)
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

    static func options(_ engine: MailEngine, account: MailAccount) async throws -> MailboxOptions {
        let options: MailboxOptions = try await engine.extensionCall(Request(action: .status, accountId: account.id))
        guard options.selection.accountId == account.id, options.selection.sample == account.sample else {
            throw MailFailure(code: "wrongAccount")
        }
        return options
    }

    static func save(_ engine: MailEngine, account: MailAccount, draft: String?,
                     origin: String?, pixel: Bool, receipt: Bool, spokeFooter: Bool? = nil,
                     confirmed: Bool) async throws -> Selection {
        let change = try selectionRequest(account: account, draft: draft, origin: origin,
                                          pixel: pixel, receipt: receipt, spokeFooter: spokeFooter,
                                          confirmed: confirmed)
        let choice: Selection = try await engine.extensionCall(change, lane: .write)
        guard choice.accountId == account.id, choice.sample == account.sample,
              choice.pixel == pixel, choice.receipt == receipt,
              spokeFooter == nil || choice.spokeFooter == spokeFooter else { throw MailFailure(code: "conflict") }
        return choice
    }

    static func selectionRequest(account: MailAccount, draft: String?, origin: String?,
                                 pixel: Bool, receipt: Bool, spokeFooter: Bool?,
                                 confirmed: Bool) throws -> Request {
        // A draft can override the pixel setting, but must keep the mailbox's origin.
        let origin = account.sample ? (pixel || origin == sampleOrigin ? sampleOrigin : nil) : origin
        guard (draft != nil || confirmed), !pixel || origin != nil else { throw MailFailure(code: "denied") }
        return Request(action: draft == nil ? .configure : .choose, accountId: account.id,
                       draftId: draft, origin: origin, pixel: pixel, receipt: receipt,
                       spokeFooter: spokeFooter, confirmed: draft == nil ? confirmed : nil)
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

extension DeliveryTracking.Selection {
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
