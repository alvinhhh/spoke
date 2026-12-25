import SwiftUI

struct AchievementSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var info: InboxHistory?
    @State private var busy = false
    @State private var issue: String?
    @State private var resetting = false

    var body: some View {
        SheetFrame("Achievements", done: { dismiss() }) {
            Form {
                Section {
                    Toggle("Track inbox streaks", isOn: Binding(
                        get: { info?.enabled ?? false },
                        set: { update($0 ? .enable : .disable) }
                    )).disabled(info == nil)
                } header: { Text(verbatim: account.email) }
                footer: {
                    Text("Clear the full inbox once a day. Snoozed mail still counts. History stays on this device.")
                }
                if let info, info.enabled || info.days > 0 {
                    Section {
                        if info.enabled {
                            if !info.complete {
                                Label("Waiting for a full refresh", systemImage: "arrow.triangle.2.circlepath")
                            } else if info.today {
                                Label("Inbox cleared today", systemImage: "checkmark")
                            } else {
                                LabeledContent("In inbox", value: info.inboxCount.formatted())
                            }
                        }
                        LabeledContent("Current streak", value: days(info.streak))
                        LabeledContent("Longest streak", value: days(info.best))
                        LabeledContent("Total days cleared", value: info.days.formatted())
                    }.monospacedDigit()
                    Section("Milestones") {
                        ForEach(info.milestones, id: \.days) { mark in
                            HStack {
                                Text(mark.days == 1 ? "First clear" : "\(mark.days) days in a row")
                                Spacer()
                                if mark.earned {
                                    Image(systemName: "checkmark").fontWeight(.medium)
                                        .foregroundStyle(MailColor.focus).accessibilityLabel("Reached")
                                } else {
                                    Text("\(info.best) / \(mark.days)").monospacedDigit().foregroundStyle(.secondary)
                                        .accessibilityLabel("Best streak \(info.best) of \(mark.days) days")
                                }
                            }
                        }
                    }
                    if info.days > 0 {
                        Button("Erase history", role: .destructive) { resetting = true }
                    }
                }
                if let issue {
                    Section {
                        Text(issue)
                        Button("Try again") { update(.status) }
                    }
                }
            }
            .formStyle(.grouped)
            .disabled(busy)
            .task(id: account.id) { await run(.status) }
            .confirmationDialog("Erase history and stop tracking?", isPresented: $resetting, titleVisibility: .visible) {
                Button("Erase history", role: .destructive) { update(.reset) }
            }
        }
    }

    private func days(_ n: Int) -> String {
        n == 1 ? "1 day" : "\(n) days"
    }
    private func update(_ action: InboxHistory.Action) { Task { await run(action) } }
    private func run(_ action: InboxHistory.Action) async {
        guard !busy, let engine = model.engine, model.accounts.contains(where: { $0.id == account.id }) else { return }
        busy = true
        defer { busy = false }
        do {
            let value = try await InboxHistory.fetch(engine, accountId: account.id, action: action)
            try Task.checkCancellation()
            guard model.accounts.contains(where: { $0.id == account.id }) else { dismiss(); return }
            issue = nil
            info = value
        } catch is CancellationError {} catch {
            issue = "Couldn’t load inbox history."
        }
    }
}

/// An empty result page cannot establish that the inbox is clear. Ask the
/// engine for each visible account and keep the ordinary empty state on failure.
struct ClearedInbox: View {
    @Environment(Workspace.self) private var model
    @State private var summary: String?
    private var accounts: [MailAccount] {
        model.accounts.filter { model.accountId == nil || model.accountId == $0.id }
    }

    var body: some View {
        VStack(spacing: 9) {
            Image(systemName: summary == nil ? "tray" : "checkmark")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(summary == nil ? MailColor.secondary : MailColor.focus)
                .accessibilityHidden(true)
            Text(summary == nil ? "No conversations" : "Inbox clear")
                .font(.title3.weight(.semibold))
            if let summary { Text(summary).font(.callout).foregroundStyle(MailColor.secondary) }
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: accounts.map(\.id)) {
            summary = nil
            let scope = accounts
            guard !scope.isEmpty, let engine = model.engine else { return }
            var streaks = [String]()
            for box in scope {
                guard let state = try? await InboxHistory.fetch(engine, accountId: box.id),
                      !Task.isCancelled, state.complete, state.inboxCount == 0 else { return }
                if state.enabled && state.today {
                    let count = state.streak == 1 ? "First day" : "\(state.streak) days in a row"
                    streaks.append(scope.count == 1 ? count : "\(box.shortName) · \(count)")
                }
            }
            guard scope == accounts, !Task.isCancelled else { return }
            if !streaks.isEmpty { summary = streaks.joined(separator: "\n") }
        }
    }
}
