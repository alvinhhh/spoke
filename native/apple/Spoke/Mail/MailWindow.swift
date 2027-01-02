import Foundation
import os

/// A search can cover changes that arrived during its debounce. The worker
/// takes that snapshot off the main actor, independently of UI scheduling.
struct LocalSearchRead: Sendable {
    private enum Refresh: Sendable { case none, pending, covered }
    private let refresh = OSAllocatedUnfairLock(initialState: Refresh.none)

    func invalidate() { refresh.withLock { $0 = .pending } }
    var needsReload: Bool { refresh.withLock { $0 == .pending } }

    func load(_ window: MailWindow, fetch: @Sendable (MailRequest) async throws -> MailPage) async throws -> MailPage {
        refresh.withLock { if $0 == .pending { $0 = .covered } }
        do {
            return try await window.load(fetch)
        } catch {
            // A failed snapshot hasn't covered any of the pending changes.
            refresh.withLock { if $0 == .covered { $0 = .pending } }
            throw error
        }
    }
}

/// The binding returns at most 200 summaries at a time. A refresh must cover
/// all the pages the reader has opened before replacing the visible rows.
struct MailWindow: Sendable {
    let accountId: String?
    let view: MailView
    let query: String
    let offset: Int
    let count: Int
    // A related match can be newer than the literal matches above it.
    struct Anchor: Sendable {
        let id: MailKey
        let at: Int64
        var related = false
    }
    private let retaining: Anchor?
    private let marked: [MailRow]
    private let dueOnly: Bool

    init(accountId: String?, view: MailView, query: String, visible: Int, adding: Int?, retaining: MailRow? = nil,
         marked: [MailRow] = [], dueOnly: Bool = false, reveal: Anchor? = nil) {
        self.marked = adding == nil ? marked : []
        self.dueOnly = dueOnly && view == .reminders && query.isEmpty
        self.accountId = accountId
        let anchor = reveal ?? retaining.map { Anchor(id: $0.id, at: $0.at, related: $0.related == true) }
        self.retaining = adding == nil && (accountId == nil || accountId == anchor?.id.accountId) ? anchor : nil
        self.view = view
        self.query = query
        offset = adding == nil ? 0 : visible
        count = adding ?? max(60, visible)
    }

    func load(_ fetch: @Sendable (MailRequest) async throws -> MailPage) async throws -> MailPage {
        var request = MailRequest(op: "list", accountId: accountId, view: view, query: query,
                                  limit: min(200, count), offset: offset)
        // Keep the same due-time ordering as Follow-ups. Upcoming rows form a suffix,
        // so reaching the first one also ends pagination for this alert.
        let now = Date()
        func fetchPage(_ request: MailRequest) async throws -> MailPage {
            let page = try await fetch(request)
            guard dueOnly else { return page }
            let due = page.rows.prefix { $0.accountId == accountId && $0.followUp?.isDue(at: now) == true }
            guard due.count < page.rows.count else { return page }
            return MailPage(rows: Array(due), more: false, incomplete: page.incomplete, offline: page.offline,
                            version: page.version, offlineAccounts: page.offlineAccounts)
        }
        let first = try await fetchPage(request)
        guard first.more, first.rows.count < count || needsOlderRows(first.rows) else { return first }

        var rows = first.rows
        var seen = Set(rows.map(\.id))
        var more = true
        var incomplete = first.incomplete
        var offline = first.offline
        var offlineAccounts = first.offlineAccounts ?? []
        var consumed = first.rows.count
        guard consumed > 0 else { throw MailFailure(code: "invalid") }
        while more && (consumed < count || needsOlderRows(rows, seen: seen)) {
            try Task.checkCancellation()
            request.offset = offset + consumed
            request.limit = consumed < count ? min(200, count - consumed) : 60
            let page = try await fetchPage(request)
            guard !page.more || !page.rows.isEmpty else { throw MailFailure(code: "invalid") }
            // New arrivals between snapshots can repeat a row at a boundary.
            // Advance the offset by the raw page length and keep the first
            // version so no change is lost when the next delta arrives.
            let fresh = page.rows.filter { seen.insert($0.id).inserted }
            guard !page.more || !fresh.isEmpty else { throw MailFailure(code: "invalid") }
            rows.append(contentsOf: fresh)
            consumed += page.rows.count
            more = page.more
            incomplete = incomplete || page.incomplete
            offline = offline || page.offline
            if let disconnected = page.offlineAccounts { offlineAccounts.formUnion(disconnected) }
        }
        return MailPage(rows: rows, more: more, incomplete: incomplete, offline: offline, version: first.version,
                        offlineAccounts: offline || offlineAccounts.isEmpty ? nil : offlineAccounts)
    }

    // A reply can move the oldest selected thread to the top while new
    // arrivals push its neighbors off the page. Check each missing key.
    private func needsOlderRows(_ rows: [MailRow], seen: Set<MailKey>? = nil) -> Bool {
        guard let last = rows.last else { return false }
        let reminders = view == .reminders && query.isEmpty
        func mayFollow(_ at: Int64, related: Bool) -> Bool {
            if (last.related == true) != related { return related }
            return last.at >= at
        }
        if let retaining, reminders || mayFollow(retaining.at, related: retaining.related),
           !(seen?.contains(retaining.id) ?? rows.contains { $0.id == retaining.id }) {
            return true
        }
        guard !marked.isEmpty else { return false }
        let found = seen ?? Set(rows.lazy.map(\.id))
        return marked.contains { row in
            guard !found.contains(row.id) else { return false }
            if reminders, let due = row.followUp?.due, let boundary = last.followUp?.due {
                return boundary <= due
            }
            return mayFollow(row.at, related: row.related == true)
        }
    }
}
