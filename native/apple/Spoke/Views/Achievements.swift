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
                    Text("Streaks count consecutive days you clear the inbox. Snoozed mail still counts. History stays on this device.")
                }
                if let info, info.enabled || info.days > 0 {
                    Section {
                        if info.enabled {
                            if !info.complete {
                                Label("Waiting for a full refresh", systemImage: "arrow.triangle.2.circlepath")
                            } else if info.today {
                                Label(info.inboxCount == 0 ? "Cleared today" : "Cleared earlier today", systemImage: "checkmark")
                            } else {
                                LabeledContent("In inbox", value: info.inboxCount.formatted())
                            }
                        }
                        if info.days > 0 {
                            ViewThatFits(in: .horizontal) {
                                HStack(alignment: .top, spacing: 16) { metrics(info) }
                                VStack(alignment: .leading, spacing: 12) { metrics(info) }
                            }
                        }
                    }.monospacedDigit()
                    if !info.milestones.isEmpty {
                        Section { milestones(info.milestones) }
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
            .mailPrompt("Erase history and stop tracking?", isPresented: $resetting, titleVisibility: .visible) {
                MailPromptAction("Cancel", role: .cancel) {}
                MailPromptAction("Erase history", role: .destructive) { update(.reset) }
            }
        }
    }

    @ViewBuilder
    private func metrics(_ info: InboxHistory) -> some View {
        metric("Current streak", days(info.streak))
        metric("Longest streak", days(info.best))
        metric("Days cleared", info.days.formatted())
    }

    private func metric(_ title: LocalizedStringKey, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.caption).foregroundStyle(.secondary)
            Text(value).font(.headline)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }

    private func milestones(_ marks: [InboxHistory.Milestone]) -> some View {
        let earned = marks.filter(\.earned).count
        return VStack(alignment: .leading, spacing: 10) {
            ProgressView(value: Double(earned), total: Double(marks.count)) {
                Text("Streak milestones")
            } currentValueLabel: {
                Text("\(earned) of \(marks.count)").monospacedDigit()
            }
            .progressViewStyle(.linear)
            .tint(MailColor.focus)
            .accessibilityValue("\(earned) of \(marks.count) earned")
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 14) { milestoneLabels(marks) }
                VStack(alignment: .leading, spacing: 8) { milestoneLabels(marks) }
            }
            .font(.callout)
        }
    }

    private func milestoneLabels(_ marks: [InboxHistory.Milestone]) -> some View {
        ForEach(marks, id: \.days) { mark in
            HStack(spacing: 5) {
                Image(systemName: mark.earned ? "checkmark.circle.fill" : "circle")
                    .foregroundStyle(mark.earned ? MailColor.focus : MailColor.secondary)
                    .accessibilityHidden(true)
                Text(mark.days == 1 ? "First clear" : days(mark.days))
            }
            .accessibilityElement(children: .combine)
            .accessibilityValue(mark.earned ? "Earned" : "Not earned")
        }
    }

    private func days(_ n: Int) -> String {
        n == 1 ? "1 day" : "\(n.formatted()) days"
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
        case clear(String), partial, unavailable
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
        VStack(spacing: 9) {
            Image(systemName: clear ? "checkmark.circle" : "tray")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(clear ? MailColor.focus : MailColor.secondary)
                .accessibilityHidden(true)
            Text(clear ? "Inbox clear" : "No conversations")
                .font(.title3.weight(.semibold))
            if case let .clear(summary)? = result, !summary.isEmpty {
                let details = Text(summary).font(.callout).monospacedDigit()
                    .foregroundStyle(MailColor.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                ViewThatFits(in: .vertical) {
                    details
                    ScrollView { details.frame(maxWidth: .infinity) }
                }
            }
            if clear {
                Button("Go to Done") { MailCommand.done.run(in: model) }
            } else if case .partial? = result {
                Text("Waiting for a full refresh").font(.callout).foregroundStyle(MailColor.secondary)
            } else if case .unavailable? = result {
                Text("Couldn’t verify Inbox.").font(.callout).foregroundStyle(MailColor.secondary)
                Button("Try again") { retry += 1 }
            }
        }
        .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
        .task(id: current) {
            verified = nil
            guard current.ready, !current.accounts.isEmpty, let engine = model.engine else { return }
            var streaks = [String]()
            do {
                for box in current.accounts {
                    let state = try await InboxHistory.fetch(engine, accountId: box.id)
                    guard !Task.isCancelled, current == request else { return }
                    guard state.confirmsClear else {
                        verified = (current, .partial)
                        return
                    }
                    if state.enabled && state.today && state.streak > 0 {
                        let count = "\(state.streak.formatted())-day streak"
                        streaks.append(current.accounts.count == 1 ? count : "\(box.shortName) · \(count)")
                    }
                }
                guard current == request, !Task.isCancelled else { return }
                verified = (current, .clear(streaks.joined(separator: "\n")))
            } catch {
                guard current == request, !Task.isCancelled else { return }
                verified = (current, .unavailable)
            }
        }
    }
}
