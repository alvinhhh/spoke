import SwiftUI

struct InboxCounts: Decodable, Equatable, Sendable {
    let inbox, important, needsReply, waiting, newsletters: Int
    let incomplete: Bool

    func unread(in view: MailView) -> Int {
        switch view {
        case .inbox: inbox
        case .important: important
        case .needsReply: needsReply
        case .waiting: waiting
        case .newsletters: newsletters
        default: 0
        }
    }

    func label(in view: MailView) -> String? {
        let count = unread(in: view)
        guard count > 0 else { return nil }
        return count > 99 ? "99+" : String(count) + (incomplete ? "+" : "")
    }
}

private struct InboxCountKey: EnvironmentKey {
    static let defaultValue: InboxCounts? = nil
}

extension EnvironmentValues {
    var inboxCounts: InboxCounts? {
        get { self[InboxCountKey.self] }
        set { self[InboxCountKey.self] = newValue }
    }
}

/// Run once for all visible groups. A different mailbox never inherits the previous numbers.
struct InboxCountSource: ViewModifier {
    @Environment(Workspace.self) private var model
    @State private var reading: Request?
    @State private var loaded: Scope?
    @State private var counts: InboxCounts?

    private struct Scope: Equatable {
        let store: ObjectIdentifier?
        let accounts: [MailAccount]
        let accountId: String?
    }
    private struct Request: Equatable {
        let scope: Scope
        let version: UInt64
    }
    private var scope: Scope {
        Scope(store: model.engine.map(ObjectIdentifier.init), accounts: model.accounts, accountId: model.folderAccountId)
    }

    // Keep one read alive through a burst of changes. Once it completes,
    // SwiftUI schedules one more if a newer version arrived in the meantime.
    // A different mailbox always replaces the request immediately.
    private func request(for current: Scope) -> Request {
        if let reading, reading.scope == current { return reading }
        return Request(scope: current, version: model.countsVersion)
    }

    func body(content: Content) -> some View {
        let current = scope
        let request = request(for: current)
        content.environment(\.inboxCounts, loaded == current ? counts : nil)
            .task(id: request) {
                guard !Task.isCancelled, let engine = model.engine, !current.accounts.isEmpty,
                      current == scope else { return }
                reading = request
                defer {
                    if !Task.isCancelled, reading == request { reading = nil }
                }
                // Never put the count ahead of an inbox read or a burst of keyboard actions.
                do {
                    let localEdit = model.localCountsVersion == request.version
                    try await Task.sleep(for: .milliseconds(loaded == current && !localEdit ? 320 : 90))
                    let result: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: current.accountId))
                    guard !Task.isCancelled, current == scope else { return }
                    if loaded != current { loaded = current }
                    if counts != result { counts = result }
                } catch {
                    if !Task.isCancelled, current == scope { counts = nil }
                }
            }
    }
}
