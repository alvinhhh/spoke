import Foundation
import Observation

enum OpenActivity {
    struct Request: Encodable, Equatable, Sendable {
        let op = "openActivity"
        let accountId: String?
        var refresh = false
        var statusOnly = false

        private enum CodingKeys: String, CodingKey { case op, accountId, refresh, statusOnly }

        func encode(to encoder: Encoder) throws {
            var values = encoder.container(keyedBy: CodingKeys.self)
            try values.encode(op, forKey: .op)
            try values.encode(accountId, forKey: .accountId)
            try values.encode(refresh, forKey: .refresh)
            try values.encode(statusOnly, forKey: .statusOnly)
        }
    }

    struct Row: Decodable, Equatable, Identifiable, Sendable {
        struct ID: Hashable, Sendable {
            let accountId, eventId: String
        }
        let accountId, eventId: String
        let threadId: String?
        let recipient: String?
        let recipientCount: Int
        let subject: String
        let firstLoadAt, lastLoadAt: Int64
        let sample: Bool
        /// A guess about the client that fetched the image, never about a reader.
        var lastLoadSource: String? = nil
        var id: ID { ID(accountId: accountId, eventId: eventId) }
        var title: String { subject.isEmpty ? "(No subject)" : subject }
        /// Unfamiliar values stay out of the interface and never hide the load.
        var sourceNote: String? {
            switch lastLoadSource {
            case "phone": "Possibly a phone"
            case "tablet": "Possibly a tablet"
            case "computer": "Possibly a computer"
            case "proxy": "Possibly an image proxy"
            case "scanner": "Possibly a scanner"
            case "agent": "Possibly an AI agent"
            default: nil
            }
        }
        func latestLoad(at time: String) -> String {
            "Latest image load: " + time + (sourceNote.map { " · " + $0 } ?? "")
        }
        var recipients: String {
            if recipientCount == 0 { return "Sent message" }
            if recipientCount == 1, let recipient = DeliveryTracking.copyAddress(recipient) { return "To " + recipient }
            return recipientCount == 1 ? "1 recipient" : "\(recipientCount) recipients"
        }
    }

    struct Response: Decodable, Equatable, Sendable {
        let accountId: String?
        let enabled, partial: Bool
        let rows: [Row]

        func checked(for scope: Scope) throws -> Self {
            guard accountId == scope.accountId else { throw MailFailure(code: "wrongAccount") }
            var seen = Set<Row.ID>()
            for row in rows {
                guard let account = scope.accounts.first(where: { $0.id == row.accountId }),
                      scope.accountId == nil || row.accountId == scope.accountId,
                      row.sample == account.sample, row.recipientCount >= 0,
                      row.firstLoadAt >= 0, row.lastLoadAt >= row.firstLoadAt,
                      seen.insert(row.id).inserted else { throw MailFailure(code: "invalid") }
            }
            return self
        }
    }

    struct Scope: Equatable, Sendable {
        let store: ObjectIdentifier
        let accountId: String?
        let selectedMailbox: String?
        let accounts: [MailAccount]
        let revision: UInt64

        private var selectedAccounts: [MailAccount] {
            accounts.filter { accountId == nil || $0.id == accountId }
        }

        var historyAccounts: [MailAccount] {
            selectedAccounts.filter { !$0.sample }
        }

        func sameMailbox(as other: Self) -> Bool {
            store == other.store && accountId == other.accountId
                && selectedMailbox == other.selectedMailbox && accounts == other.accounts
        }

        var sampleOnly: Bool {
            let selected = selectedAccounts
            return !selected.isEmpty && selected.allSatisfy(\.sample)
        }
    }

    static let changed = Notification.Name("org.spoke.openActivity.changed")
    static let caveat = "Image loads can come from proxies or scanners. They don’t confirm that someone read the message."
}

extension Workspace {
    func openActivityScope(accountId: String?, revision: UInt64) -> OpenActivity.Scope? {
        guard connected, let engine, !accounts.isEmpty,
              accountId == nil || accounts.contains(where: { $0.id == accountId }) else { return nil }
        return .init(store: ObjectIdentifier(engine), accountId: accountId,
                     selectedMailbox: self.accountId, accounts: accounts, revision: revision)
    }
}

/// An account or settings change makes the previous snapshot ineligible before
/// its replacement read starts. Only an explicit opening requests the network.
@MainActor @Observable
final class OpenActivitySession {
    private(set) var scope: OpenActivity.Scope?
    private(set) var enabled = false
    private(set) var rows: [OpenActivity.Row] = []
    private(set) var partial = false
    private(set) var loading = false
    private(set) var problem: String?
    private(set) var revision: UInt64 = 0
    private var checkedStatus = false
    private var generation: UInt64 = 0

    // Replacing the activity list also removes any sheet it presents.
    // A completion may come from another window or a previous visit.
    @ObservationIgnored private var historyVisible = false
    @ObservationIgnored private var refreshAfterHistory = false

    func historyOpened() { historyVisible = true }

    func activityChanged(for mailbox: String?, in account: String?) {
        if let mailbox, let account, mailbox != account { return }
        if historyVisible { refreshAfterHistory = true } else { invalidate() }
    }

    func historyClosed() {
        historyVisible = false
        guard refreshAfterHistory else { return }
        refreshAfterHistory = false
        invalidate()
    }

    func visible(in scope: OpenActivity.Scope?) -> Bool {
        scope != nil && self.scope == scope && enabled
    }

    func invalidate() {
        revision &+= 1
        generation &+= 1
        scope = nil
        clear()
    }

    private func clear() {
        enabled = false
        checkedStatus = false
        rows = []
        partial = false
        problem = nil
        loading = false
    }

    func load(
        _ next: OpenActivity.Scope?, opened: Bool, refresh: Bool = true,
        current: @MainActor () -> OpenActivity.Scope?,
        fetch: @MainActor (OpenActivity.Request) async throws -> OpenActivity.Response
    ) async {
        generation &+= 1
        let visit = generation
        if scope != next { scope = next; clear() }
        guard let next else { return }
        func valid() -> Bool { !Task.isCancelled && generation == visit && current() == next }
        guard valid() else { return }
        defer { if generation == visit { loading = false } }

        if !checkedStatus {
            do {
                let status = try await fetch(.init(accountId: next.accountId, statusOnly: true)).checked(for: next)
                guard valid() else { return }
                enabled = status.enabled
                checkedStatus = true
            } catch {
                guard valid() else { return }
                clear()
                return
            }
        }
        guard opened, enabled, valid() else { return }
        loading = true
        problem = nil

        // Render the local result while the user-requested refresh is in flight.
        do {
            let cached = try await fetch(.init(accountId: next.accountId)).checked(for: next)
            guard valid() else { return }
            apply(cached)
        } catch {
            guard valid() else { return }
        }
        guard refresh, !next.sampleOnly, enabled, valid() else { return }
        do {
            let fresh = try await fetch(.init(accountId: next.accountId, refresh: true)).checked(for: next)
            guard valid() else { return }
            apply(fresh)
        } catch {
            guard valid() else { return }
            problem = "Couldn’t refresh image loads."
        }
    }

    private func apply(_ response: OpenActivity.Response) {
        enabled = response.enabled
        partial = response.enabled && response.partial
        rows = response.enabled ? response.rows.sorted {
            if $0.lastLoadAt != $1.lastLoadAt { return $0.lastLoadAt > $1.lastLoadAt }
            if $0.accountId != $1.accountId { return $0.accountId < $1.accountId }
            return $0.eventId < $1.eventId
        } : []
    }
}
