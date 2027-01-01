import Foundation
import Observation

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

    typealias Selection = DeliverySelection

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

    /// The engine supplies only a single, plain To address here, never a
    /// display name or a list. Ignore malformed optional data in older rows.
    static func copyAddress(_ value: String?) -> String? {
        guard let value, value.utf8.count <= 320,
              !value.unicodeScalars.contains(where: {
                  $0.properties.generalCategory == .control || $0.properties.generalCategory == .format
              }) else { return nil }
        let address = Recipient(value)
        return address.isValid && address.address == value ? value : nil
    }

    struct Event: Decodable, Identifiable, Sendable {
        enum State: String, Decodable, Sendable { case active, unavailable, revoked, reserved, missing, removing }
        let eventId, subject, origin: String
        var recipient: String?
        var recipientCount: Int?
        let createdAt, expiresAt: Int64
        let firstLoadAt: Int64?
        let state: State
        var id: String { eventId }
        var copyAddress: String? {
            // Older events may have an address but no count.
            guard (0...1).contains(recipientCount ?? 0) else { return nil }
            return DeliveryTracking.copyAddress(recipient)
        }

        var audience: String? {
            if let recipientCount, recipientCount > 1 { return "Shared by \(recipientCount) recipients" }
            return copyAddress.map { "To: " + $0 }
        }

        func sameLink(as other: Event) -> Bool {
            id == other.id && origin == other.origin && recipient == other.recipient
                && recipientCount == other.recipientCount
        }

        var stopAction: String { state == .removing ? "Retry deletion" : "Stop tracking" }

        var stopTitle: String {
            if state == .removing { return "Retry deleting this image’s history?" }
            return (recipientCount ?? 0) > 1 ? "Stop tracking for everyone?" : "Stop tracking this image?"
        }

        func actionLabel(_ action: String) -> String {
            if let recipientCount, recipientCount > 1 { return "\(action) for all \(recipientCount) recipients" }
            guard let copyAddress else { return action }
            return "\(action) for the copy to \(copyAddress)"
        }

        var stopExplanation: String {
            let copy = audience.map { $0 + "\n" } ?? ""
            let title = subject.isEmpty ? "(No subject)" : subject
            let added = Date(unixSeconds: createdAt).formatted(.dateTime.year().month().day().hour().minute())
            let recovery = origin == DeliveryTracking.spokeOrigin
                ? " Cloudflare can keep recovery copies for up to 7 more days." : ""
            return copy + "\(title)\nAdded \(added)\n\n"
                + "Ask \(origin) to delete the load history and ignore future requests for this image."
                + recovery
        }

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

    /// Image history is local. Another window or an earlier visit can finish
    /// a check or deletion after this list was read.
    @MainActor @Observable final class History {
        private(set) var items: [Event]?
        private(set) var nextOffset: Int?
        private(set) var loadingPage = false
        private var updating: Event?
        var pending: String? { updating?.id }
        private struct Issue {
            let item: Event
            let revoke: Bool
            let message: String
        }
        private var issues = [Issue]()
        private var readFailed = false
        var problem: String? { issues.last?.message ?? (readFailed ? "Couldn’t load image history." : nil) }
        var problemItem: Event? { issues.last?.item }
        var problemCount: Int { issues.count }
        var canRetryRead: Bool { readFailed && issues.isEmpty }
        func dismissProblem(for item: Event) {
            guard issues.last?.item.sameLink(as: item) == true else { return }
            issues.removeLast()
        }

        // The outcome of one copy must not hide another copy's failed deletion.
        private func report(_ message: String, for item: Event, revoke: Bool) {
            issues.removeAll { $0.item.sameLink(as: item) && (revoke || !$0.revoke) }
            issues.append(Issue(item: item, revoke: revoke, message: message))
        }
        var stopping: Event?
        private let visit = UUID()
        @ObservationIgnored private var needsReload = false
        @ObservationIgnored private var afterPage: CheckedContinuation<Void, Never>?

        func change(for account: String) -> Notification {
            Notification(name: OpenActivity.changed, object: account, userInfo: ["history": visit])
        }

        func accepts(_ note: Notification, for account: String) -> Bool {
            guard note.object as? String == account, let source = note.userInfo?["history"] as? UUID
            else { return false }
            return source != visit
        }

        func load(_ offset: Int = 0, read: (Int) async throws -> [Event]) async {
            guard !loadingPage, pending == nil else {
                if offset == 0 { needsReload = true }
                return
            }
            loadingPage = true
            defer {
                loadingPage = false
                afterPage?.resume()
                afterPage = nil
            }
            // A prompt can dismiss just before its action starts. Remember which
            // copy was on screen while this read was in flight.
            let confirmation = stopping
            var from = offset
            let wanted = max(items?.count ?? 0, offset + 1)
            repeat {
                needsReload = false
                do {
                    var result = from == 0 ? [] : items ?? []
                    var seen = Set(result.map(\.id))
                    var next: Int? = from
                    var extraPages = 0
                    while let start = next {
                        if start >= wanted {
                            // Newer mail can push the chosen copy onto the next page.
                            guard let target = updating ?? stopping ?? confirmation,
                                  !seen.contains(target.id), let last = result.last,
                                  last.createdAt >= target.createdAt, extraPages < 10 else { break }
                            extraPages += 1
                        }
                        let count = seen.count
                        let page = try await read(start)
                        try Task.checkCancellation()
                        result.append(contentsOf: page.filter { seen.insert($0.id).inserted })
                        next = page.count == 100 && seen.count > count ? start + page.count : nil
                        if needsReload { break }
                    }
                    if !needsReload {
                        items = result
                        nextOffset = next
                        readFailed = false
                        if !issues.isEmpty {
                            let stopped = result.filter { $0.state == .revoked }
                            issues.removeAll { issue in stopped.contains { $0.sameLink(as: issue.item) } }
                        }
                        if let stopping, !canUpdate(stopping, revoke: true) { self.stopping = nil }
                    }
                } catch is CancellationError { return }
                catch { readFailed = true }
                from = 0
            } while needsReload
        }

        private func canUpdate(_ event: Event, revoke: Bool) -> Bool {
            guard let current = items?.first(where: { $0.id == event.id }), current.sameLink(as: event) else {
                if revoke { report("This image changed or expired. Spoke couldn’t stop tracking.", for: event, revoke: true) }
                return false
            }
            guard current.state != .revoked else { return false }
            // Delivery or a first load does not change which copy the sender chose to stop.
            return revoke ? event.state != .revoked : current.state == event.state
        }

        func update(_ item: Event, revoke: Bool, read: (Int) async throws -> [Event],
                    request: () async throws -> Event, notify: () -> Void) async {
            guard pending == nil, canUpdate(item, revoke: revoke) else { return }
            updating = item
            if loadingPage {
                // A change in another window can start a read while the confirmation is open.
                // Reserve this one action, then check its target against the new rows.
                await withCheckedContinuation { afterPage = $0 }
                guard canUpdate(item, revoke: revoke) else {
                    updating = nil
                    if needsReload { await load(read: read) }
                    return
                }
            }
            if readFailed { needsReload = true }
            do {
                let result = try await request()
                issues.removeAll { $0.item.sameLink(as: result) && (result.state == .revoked || !$0.revoke) }
                if let index = items?.firstIndex(where: { $0.id == result.id }) { items?[index] = result }
            } catch {
                needsReload = true
                let message = revoke ? "Deletion is unconfirmed. The image may stay active until expiry."
                                     : "Couldn’t check the service. Showing the previous result."
                report(message, for: item, revoke: revoke)
            }
            updating = nil
            notify()
            if needsReload { await load(read: read) }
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
        guard updated.sameLink(as: event) else { throw MailFailure(code: "conflict") }
        return updated
    }
}

extension DeliverySelection {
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
