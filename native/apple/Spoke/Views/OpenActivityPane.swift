import SwiftUI

/// Shares the same on-demand policy between the desktop inspector and sheets.
struct OpenActivityLookup: ViewModifier {
    @Environment(Workspace.self) private var model
    let session: OpenActivitySession
    let accountId: String?
    let opened: Bool
    var refresh = 0
    var observing = true
    @State private var previous: Visit?

    private struct Visit: Equatable {
        let scope: OpenActivity.Scope?
        let opened: Bool
        let refresh: Int
    }

    func body(content: Content) -> some View {
        let scope = observing ? model.openActivityScope(accountId: accountId, revision: session.revision) : nil
        let visit = Visit(scope: scope, opened: opened, refresh: refresh)
        let engine = model.engine
        content
            .task(id: visit) {
                let requested = opened && (previous?.opened != true || previous?.refresh != refresh)
                previous = visit
                await session.load(scope, opened: opened, refresh: requested, current: {
                    observing ? model.openActivityScope(accountId: accountId, revision: session.revision) : nil
                }, fetch: { request in
                    guard let engine else { throw MailFailure(code: "storage") }
                    return try await engine.extensionCall(request, lane: request.refresh ? .sync : .read)
                })
            }
            .onReceive(NotificationCenter.default.publisher(for: OpenActivity.changed)) { note in
                session.activityChanged(for: note.object as? String, in: accountId)
            }
            .onChange(of: model.sheet?.isSettings == true) { _, _ in session.invalidate() }
            .onDisappear { previous = nil }
    }
}

struct OpenActivityPane: View {
    @Environment(Workspace.self) private var model
    let session: OpenActivitySession
    let scope: OpenActivity.Scope?
    var showsTitle = true
    let refresh: () -> Void
    var open: (OpenActivity.Row, OpenActivity.Scope) -> Void = { _, _ in }
    @State private var history: MailAccount?

    var body: some View {
        if let scope, session.visible(in: scope) {
            VStack(alignment: .leading, spacing: 16) {
                HStack(spacing: 8) {
                    Text(showsTitle ? "Image loads" : scopeTitle(scope))
                        .font(.headline).textSelection(.enabled)
                        .accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 4)
                    Button(action: refresh) {
                        Group {
                            if session.loading { ProgressView().controlSize(.small) }
                            else { Image(systemName: "arrow.clockwise") }
                        }
                        #if os(iOS)
                        .touchTarget()
                        #else
                        .frame(width: 28, height: 28).contentShape(Rectangle())
                        #endif
                    }
                    .buttonStyle(.plain).disabled(session.loading)
                    .accessibilityLabel("Refresh image loads").help("Refresh image loads")
                    .accessibilityIdentifier("opens.refresh")
                }
                if session.rows.isEmpty {
                    Text(session.loading ? "Loading activity…" : "No recent image loads.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                }
                ForEach(session.rows) { row in
                    activity(row, in: scope)
                    if row.id != session.rows.last?.id { Divider() }
                }
                if let problem = session.problem {
                    Text(problem).font(.callout).foregroundStyle(MailColor.secondary)
                        .accessibilityLabel("Error. " + problem)
                }
                if session.partial {
                    Text("Some activity couldn’t be refreshed.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                }
                historyButton(scope.historyAccounts)
                Text(OpenActivity.caveat).font(.caption).foregroundStyle(MailColor.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("opens.activity")
            .sheet(item: $history) { account in
                if let engine = model.engine, scope.store == ObjectIdentifier(engine),
                   scope.historyAccounts.contains(account) {
                    ImageHistory(engine: engine, account: account)
                        .onAppear { session.historyOpened() }
                        .onDisappear { session.historyClosed() }
                }
            }
            .onChange(of: scope.historyAccounts) { _, current in
                if let history, !current.contains(history) { self.history = nil }
            }
            .onChange(of: scope.store) { history = nil }
        }
    }

    @ViewBuilder private func historyButton(_ accounts: [MailAccount]) -> some View {
        if accounts.count == 1, let account = accounts.first {
            Button("Image history…", systemImage: "clock.arrow.circlepath") { history = account }
        } else if !accounts.isEmpty {
            Menu("Image history…", systemImage: "clock.arrow.circlepath") {
                ForEach(accounts) { account in
                    Button { history = account } label: { Text(verbatim: account.email) }
                }
            }
        }
    }

    private func scopeTitle(_ scope: OpenActivity.Scope) -> String {
        scope.accounts.first(where: { $0.id == scope.accountId })?.email ?? "All mailboxes"
    }

    private func activity(_ row: OpenActivity.Row, in scope: OpenActivity.Scope) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if row.sample {
                Text("Sample").font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
            }
            if let thread = row.threadId, !thread.isEmpty {
                Button { open(row, scope) } label: {
                    Text(verbatim: row.title).font(.callout.weight(.medium))
                        .multilineTextAlignment(.leading).textSelection(.disabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        #if os(iOS)
                        .frame(minHeight: 44)
                        #else
                        .padding(.vertical, 3)
                        #endif
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(!model.canOpenActivity(row, in: scope))
                .accessibilityLabel("Open conversation, " + row.title)
                .help("Open conversation").accessibilityIdentifier("opens.conversation")
            } else {
                Text(verbatim: row.title).font(.callout.weight(.medium)).textSelection(.enabled)
            }
            Text(verbatim: row.recipients).mailAddressLayout().font(.callout)
                .foregroundStyle(MailColor.secondary).textSelection(.enabled)
            if scope.accountId == nil,
               let account = scope.accounts.first(where: { $0.id == row.accountId }) {
                Text(verbatim: "From " + account.email).mailAddressLayout().font(.caption)
                    .foregroundStyle(MailColor.secondary).textSelection(.enabled)
            }
            Text("First image load: " + time(row.firstLoadAt))
                .font(.caption).foregroundStyle(MailColor.secondary)
            Text(verbatim: row.latestLoad(at: time(row.lastLoadAt)))
                .font(.caption).foregroundStyle(MailColor.secondary)
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .contain)
    }

    private func time(_ seconds: Int64) -> String {
        Date(unixSeconds: seconds).formatted(.dateTime.year().month(.abbreviated).day().hour().minute())
    }
}

/// Settings remains an entry point even when no conversation is selected.
struct OpenActivityEntry: View {
    @Environment(Workspace.self) private var model
    let session: OpenActivitySession
    let accountId: String?
    @State private var presented = false

    var body: some View {
        let scope = model.openActivityScope(accountId: accountId, revision: session.revision)
        Group {
            if session.visible(in: scope) {
                Button { presented = true } label: { Label("Recent opens…", systemImage: "eye") }
                    .accessibilityIdentifier("opens.settings")
            }
        }
        .sheet(isPresented: $presented) {
            OpenActivitySheet(accountId: accountId)
                .onAppear { session.historyOpened() }
                .onDisappear { session.historyClosed() }
        }
        .onChange(of: scope) { previous, current in
            if let previous, let current, previous.sameMailbox(as: current) { return }
            presented = false
        }
    }
}

private struct OpenActivitySheet: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let accountId: String?
    @State private var session = OpenActivitySession()
    @State private var refresh = 0

    var body: some View {
        let scope = model.openActivityScope(accountId: accountId, revision: session.revision)
        SheetFrame("Recent opens", done: { dismiss() }) {
            ScrollView {
                OpenActivityPane(session: session, scope: scope, showsTitle: false,
                                 refresh: { refresh &+= 1 }, open: { row, scope in
                    // The settings presentation must close before the reader opens.
                    model.requestOpenActivity(row, in: scope)
                    dismiss()
                })
                .padding(18)
            }
        }
        .modifier(OpenActivityLookup(session: session, accountId: accountId, opened: true, refresh: refresh))
        .onChange(of: model.accountId) { _, _ in dismiss() }
        .onChange(of: model.engine == nil) { _, missing in if missing { dismiss() } }
    }
}
