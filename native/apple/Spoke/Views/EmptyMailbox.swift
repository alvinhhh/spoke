import SwiftUI

/// Shared by the native table, the reading pane's list and the mobile inbox.
struct EmptyMailbox: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        if model.folder == .inbox && model.query.isEmpty {
            ClearedInbox()
        } else {
            MailPlaceholder(title: model.emptyListTitle, symbol: model.query.isEmpty ? model.folder.icon : "magnifyingglass") {
                if model.query.isEmpty && model.folder == .unreadInbox {
                    PlaceholderAction("Show Inbox", id: "inbox.showAll") {
                        model.navigate(.inbox, account: model.accountId)
                    }
                } else if !model.query.isEmpty {
                    let flags = MailSearchFlags(model.query)
                    let account = model.accountId
                    if model.canTryRelated, !flags.contains(.related), let wider = flags.toggling(.related) {
                        PlaceholderAction("Try related results", id: "mail.search.tryRelated") {
                            guard model.query == flags.text, model.accountId == account, model.canTryRelated else { return }
                            model.trySuggestedSearch(wider)
                        }
                    }
                    if let shorter = model.shorterQuery, flags.contains(.related) {
                        PlaceholderAction("Try “\(shorter)”", id: "mail.search.shorter") {
                            guard model.query == flags.text, model.accountId == account,
                                  model.shorterQuery == shorter else { return }
                            model.trySuggestedSearch(shorter)
                        }
                    } else if let original = flags.removingFlags {
                        PlaceholderAction("Clear filters", id: "mail.search.clearFlags") {
                            guard model.query == flags.text else { return }
                            model.search(original)
                            model.searchFocus = true
                        }
                    } else if !model.editingSearch && !model.canTryRelated {
                        PlaceholderAction("Edit search", id: "mail.search.edit") {
                            model.searchFocus = true
                        }
                    }
                }
            }
        }
    }
}

private struct PlaceholderAction: View {
    let title: String
    let id: String
    let action: () -> Void

    init(_ title: String, id: String, action: @escaping () -> Void) {
        self.title = title
        self.id = id
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Text(title).font(.callout.weight(.medium))
                .foregroundStyle(MailColor.read)
                .padding(.horizontal, 14).padding(.vertical, 7)
                .background(MailColor.field, in: RoundedRectangle(cornerRadius: 8))
                .touchTarget()
        }
        #if os(macOS)
        .buttonStyle(QuietButton())
        .desktopIdentifier(id)
        #else
        .buttonStyle(.plain).hoverEffect(.highlight)
        .accessibilityIdentifier(id)
        #endif
    }
}

private struct MailPlaceholder<Actions: View>: View {
    let title: String
    var symbol: String?
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        ViewThatFits(in: .vertical) {
            VStack(spacing: 16) {
                if let symbol {
                    Image(systemName: symbol)
                        .font(.system(size: 29, weight: .light))
                        .foregroundStyle(MailColor.secondary)
                        .accessibilityHidden(true)
                } else {
                    ClearedTray().accessibilityHidden(true)
                }
                information
            }
            .padding(.vertical, 18)
            .fixedSize(horizontal: false, vertical: true)
            information.fixedSize(horizontal: false, vertical: true)
            ScrollView { information.frame(maxWidth: .infinity) }
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var information: some View {
        VStack(spacing: 10) {
            Text(title).font(.title3.weight(.semibold))
                .foregroundStyle(MailColor.ink)
                .accessibilityAddTraits(.isHeader)
            actions()
        }
    }
}

/// A checked note rests in the same tray used for Inbox in the sidebar.
private struct ClearedTray: View {
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 5)
                .fill(MailColor.wash)
                .frame(width: 34, height: 37)
                .rotationEffect(.degrees(-14))
                .offset(x: -6, y: -6)
            RoundedRectangle(cornerRadius: 5)
                .fill(MailColor.raised)
                .overlay {
                    RoundedRectangle(cornerRadius: 5).strokeBorder(MailColor.accent, lineWidth: 1.8)
                    Image(systemName: "checkmark").font(.system(size: 16, weight: .bold))
                        .foregroundStyle(MailColor.accent)
                }
                .frame(width: 33, height: 38)
                .rotationEffect(.degrees(9))
                .offset(x: 3, y: -9)
            Path { p in
                p.move(to: CGPoint(x: 3, y: 0))
                p.addLine(to: CGPoint(x: 17, y: 0))
                p.addCurve(to: CGPoint(x: 39, y: 0), control1: CGPoint(x: 19, y: 10), control2: CGPoint(x: 37, y: 10))
                p.addLine(to: CGPoint(x: 53, y: 0))
                p.addQuadCurve(to: CGPoint(x: 56, y: 3), control: CGPoint(x: 56, y: 0))
                p.addLine(to: CGPoint(x: 56, y: 13))
                p.addQuadCurve(to: CGPoint(x: 51, y: 18), control: CGPoint(x: 56, y: 18))
                p.addLine(to: CGPoint(x: 5, y: 18))
                p.addQuadCurve(to: CGPoint(x: 0, y: 13), control: CGPoint(x: 0, y: 18))
                p.addLine(to: CGPoint(x: 0, y: 3))
                p.addQuadCurve(to: CGPoint(x: 3, y: 0), control: .zero)
                p.closeSubpath()
            }
            .fill(MailColor.paper)
            .stroke(MailColor.read, style: StrokeStyle(lineWidth: 2, lineJoin: .round))
            .frame(width: 56, height: 18).offset(y: 14)
        }
        .frame(width: 62, height: 60)
    }
}

@MainActor
extension Workspace {
    var canVerifyInboxClear: Bool {
        folder == .inbox && query.isEmpty && rows.isEmpty && connected &&
            !loading && !fetching && !syncing && !working && !signingIn &&
            !offline && !incomplete && !more && !remoteLimited && failure == nil && visibleSyncIssue == nil
    }
}

/// Confirm every visible account, independently of optional streak tracking.
struct ClearedInbox: View {
    @Environment(Workspace.self) private var model
    @State private var verified: (request: Request, result: Result)?
    @State private var retry = 0
    private struct Request: Equatable {
        let store: ObjectIdentifier?
        let accounts: [MailAccount]
        let version: UInt64
        let ready: Bool
        let retry: Int
    }
    private enum Result {
        case clear(String), snoozed, partial, unavailable
        var isClear: Bool {
            if case .clear = self { return true }
            return false
        }
    }
    private var accounts: [MailAccount] {
        model.accounts.filter { model.accountId == nil || model.accountId == $0.id }
    }
    private var request: Request {
        Request(store: model.engine.map(ObjectIdentifier.init), accounts: accounts,
                version: model.countsVersion, ready: model.canVerifyInboxClear, retry: retry)
    }

    var body: some View {
        let current = request
        let result = current.ready && verified?.request == current ? verified?.result : nil
        let clear = result?.isClear == true
        MailPlaceholder(title: clear ? "Inbox clear" : "No conversations", symbol: clear ? nil : "tray") {
            if case let .clear(summary)? = result {
                if !summary.isEmpty {
                    Text(summary).font(.callout).monospacedDigit().foregroundStyle(MailColor.secondary)
                }
                PlaceholderAction("Go to Done", id: "inbox.goToDone") {
                    MailCommand.done.run(in: model)
                }
                if let move = model.lastDoneMove {
                    PlaceholderAction("Undo move to Done", id: "inbox.undoDone") {
                        guard model.lastDoneMove?.receipt == move.receipt else { return }
                        model.undoLast(move.receipt)
                    }
                    .accessibilityHint(Text(verbatim: move.description))
                    .help(Text(verbatim: move.description))
                }
            } else if case .snoozed? = result {
                PlaceholderAction("View Snoozed", id: "inbox.showSnoozed") {
                    MailCommand.snoozed.run(in: model)
                }
            } else if case .partial? = result {
                Text("Waiting for a full refresh").font(.callout).foregroundStyle(MailColor.secondary)
            } else if case .unavailable? = result {
                Text("Couldn’t verify Inbox.").font(.callout).foregroundStyle(MailColor.secondary)
                PlaceholderAction("Try again", id: "inbox.retry") { retry += 1 }
            }
        }
        .task(id: current) {
            verified = nil
            guard current.ready, !current.accounts.isEmpty, let engine = model.engine else { return }
            var snoozed = false
            var streaks = [String]()
            do {
                for box in current.accounts {
                    let state = try await InboxHistory.fetch(engine, accountId: box.id)
                    guard !Task.isCancelled, current == request else { return }
                    guard state.complete else {
                        verified = (current, .partial)
                        return
                    }
                    // The unfiltered Inbox excludes snoozed threads, but history counts them.
                    if !state.confirmsClear { snoozed = true }
                    if state.enabled && state.today && state.streak > 0 {
                        let count = "\(state.streak.formatted())-day streak"
                        streaks.append(current.accounts.count == 1 ? count : "\(box.shortName) · \(count)")
                    }
                }
                guard current == request, !Task.isCancelled else { return }
                verified = (current, snoozed ? .snoozed : .clear(streaks.joined(separator: "\n")))
            } catch {
                guard current == request, !Task.isCancelled else { return }
                verified = (current, .unavailable)
            }
        }
    }
}
