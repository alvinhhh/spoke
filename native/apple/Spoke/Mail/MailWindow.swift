import Foundation

/// The binding returns at most 200 summaries at a time. A refresh must cover
/// all the pages the reader has opened before replacing the visible rows.
struct MailWindow: Sendable {
    let accountId: String?
    let view: MailView
    let query: String
    let offset: Int
    let count: Int

    init(accountId: String?, view: MailView, query: String, visible: Int, adding: Int?) {
        self.accountId = accountId
        self.view = view
        self.query = query
        offset = adding == nil ? 0 : visible
        count = adding ?? max(60, visible)
    }

    func load(_ fetch: @Sendable (MailRequest) async throws -> MailPage) async throws -> MailPage {
        var request = MailRequest(op: "list", accountId: accountId, view: view, query: query,
                                  limit: min(200, count), offset: offset)
        let first = try await fetch(request)
        guard first.more, first.rows.count < count else { return first }

        var rows = first.rows
        var seen = Set(rows.map(\.id))
        var more = true
        var incomplete = first.incomplete
        var offline = first.offline
        var consumed = first.rows.count
        guard consumed > 0 else { throw MailFailure(code: "invalid") }
        while more && consumed < count {
            try Task.checkCancellation()
            request.offset = offset + consumed
            request.limit = min(200, count - consumed)
            let page = try await fetch(request)
            guard !page.more || !page.rows.isEmpty else { throw MailFailure(code: "invalid") }
            // New arrivals between snapshots can repeat a row at a boundary.
            // Advance the offset by the raw page length and keep the first
            // version so no change is lost when the next delta arrives.
            rows.append(contentsOf: page.rows.filter { seen.insert($0.id).inserted })
            consumed += page.rows.count
            more = page.more
            incomplete = incomplete || page.incomplete
            offline = offline || page.offline
        }
        return MailPage(rows: rows, more: more, incomplete: incomplete, offline: offline, version: first.version)
    }
}
