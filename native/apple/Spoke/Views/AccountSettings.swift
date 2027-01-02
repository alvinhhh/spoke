import SwiftUI

/// The one line beside an account in Settings. The account's own page shows the details.
enum AccountAttention {
    static func summary(for account: MailAccount, offer: AddressChange?, issue: String?,
                        status: MailStatus?, now: Date = Date()) -> String? {
        if let offer, offer.matches(account, at: now) { return "Review the address change." }
        if let issue { return issue }
        guard let status, status.failed > 0 else { return nil }
        return status.failed == 1 ? "One change needs attention." : "\(status.failed) changes need attention."
    }
}

extension Workspace {
    func settingsAttention(_ account: MailAccount, at now: Date = .now) -> String? {
        AccountAttention.summary(for: account, offer: addressChanges[account.id], issue: accountSyncStatus(account, at: now)?.attentionMessage,
                                 status: mailFailures[account.id], now: now)
            ?? historyProgress(account, at: now)?.folderIssue
    }
}

/// A later history download doesn't tell us when new mail was checked.
struct AccountChoiceStatus {
    let checked: String?
    let warning: String?
    let pause: String?
    let spoken: String
    let checking: Bool
    let retrying: Bool
    let needsSignIn: Bool

    init(check: MailStatus.Check? = nil, issue: String? = nil, pause: String? = nil,
         checking: Bool = false, at now: Date = .now) {
        self.checking = checking
        self.pause = issue == nil ? pause : nil
        retrying = checking && issue == MailFailure(code: "offline").errorDescription
        checked = check?.inbox == true ? check?.note(at: now) : nil
        needsSignIn = issue == MailFailure(code: "unauthorized").errorDescription || issue == "Sign in again to resume syncing."
        switch issue {
        case nil: warning = nil
        case MailFailure(code: "offline").errorDescription: warning = retrying ? nil : "Offline"
        case _ where needsSignIn: warning = "Sign in again"
        case MailFailure(code: "rateLimited").errorDescription: warning = "Refresh paused"
        case "Review the address change.": warning = "Review address"
        default: warning = "Check account"
        }
        spoken = [checking ? "Checking inbox." : nil, retrying ? nil : issue, self.pause, checked]
            .compactMap { $0 }.joined(separator: " ")
    }
}

extension MailAccount {
    /// The saved connection tells us who hosts a custom domain. Never guess
    /// a connection type from the address or repeat the name in the title.
    func pickerProvider(beside title: String) -> String? {
        guard !sample, !provider.isStandard else { return nil }
        let domain = email.split(separator: "@").last?.lowercased() ?? ""
        let label: String
        switch provider {
        case .gmail:
            guard domain != "gmail.com", domain != "googlemail.com" else { return nil }
            label = "Gmail"
        case .graph:
            guard !["outlook.com", "outlook.co.uk", "outlook.de", "outlook.fr", "outlook.jp",
                    "hotmail.com", "hotmail.co.uk", "hotmail.fr", "hotmail.co.jp",
                    "live.com", "live.co.uk", "live.jp", "msn.com"].contains(domain) else { return nil }
            label = "Outlook"
        default: return nil
        }
        let name = title.trimmingCharacters(in: .whitespacesAndNewlines)
        return [label, provider.title].contains { name.caseInsensitiveCompare($0) == .orderedSame } ? nil : label
    }

    var reconnectLabel: String {
        let action = "Sign in again to \(email)"
        return pickerProvider(beside: email) == nil ? action : "\(action) with \(provider.title)"
    }
}

struct AccountChoiceLabel: View {
    @Environment(\.colorSchemeContrast) private var contrast
    let title: String
    let address: String?
    let status: AccountChoiceStatus
    let provider: String?
    var showsRecovery = false

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            if let checked = status.checked {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        name.fixedSize()
                        Spacer(minLength: 0)
                        time(checked).fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        name
                        time(checked)
                    }
                }
            } else {
                name
            }
            if let address {
                Text(verbatim: address)
                    #if os(macOS)
                    .font(.system(size: 12))
                    #else
                    .font(.footnote)
                    #endif
                    .foregroundStyle(contrast == .increased ? MailColor.ink : MailColor.muted)
            }
            if status.retrying {
                Label("Checking…", systemImage: "arrow.triangle.2.circlepath")
                    .font(.caption).foregroundStyle(MailColor.accent)
            } else if let warning = status.warning {
                HStack(alignment: .firstTextBaseline, spacing: 4) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MailColor.flag)
                    Text(verbatim: showsRecovery ? "Sign-in expired" : warning).foregroundStyle(MailColor.ink)
                }
                .font(.caption)
            } else if let pause = status.pause {
                Label(pause, systemImage: "clock").font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
        .mailAddressLayout().multilineTextAlignment(.leading)
        .lineLimit(nil).fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var name: Text {
        let primary = Text(verbatim: title).foregroundStyle(MailColor.ink)
        if let provider {
            let detail = Text(verbatim: provider).font(.caption)
                .foregroundStyle(contrast == .increased ? MailColor.ink : MailColor.muted)
            return Text("\(primary)  \(detail)")
        }
        return primary
    }

    private func time(_ value: String) -> some View {
        Text(verbatim: value).font(.caption).foregroundStyle(contrast == .increased ? MailColor.ink : MailColor.muted)
    }
}

struct AttentionText: View {
    let message: String
    init(_ message: String) { self.message = message }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MailColor.flag).accessibilityHidden(true)
            Text(message).foregroundStyle(MailColor.ink)
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        }
    }
}

struct AccountSummary: View {
    @Environment(Workspace.self) private var model
    @State private var lastWake = Date.distantPast
    let account: MailAccount
    var showingDetails = false

    var body: some View {
        let now = max(.now, lastWake)
        let coverage = model.coverageSummary(account, at: now)
        let sync = model.accountSyncStatus(account, at: now)
        let attention = model.settingsAttention(account, at: now)
        let markedFolder = showingDetails && attention != nil && attention == coverage?.folderIssue
        HStack(spacing: 11) {
            ContactPortrait(name: account.shortName, address: account.email, size: 34)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: account.shortName).mailAddressLayout().fontWeight(.medium).foregroundStyle(MailColor.ink)
                HStack(spacing: 6) {
                    Text(verbatim: account.sample ? "Sample · \(account.email)" : account.provider.title)
                        .mailAddressLayout().font(.callout).foregroundStyle(MailColor.secondary)
                    if markedFolder, let attention {
                        Image(systemName: "exclamationmark.triangle.fill").font(.caption)
                            .foregroundStyle(MailColor.flag).accessibilityLabel(Text(verbatim: attention))
                    }
                }
                if let note = coverage?.note {
                    Text(verbatim: note).font(.caption).foregroundStyle(MailColor.secondary)
                }
                if let message = attention, !markedFolder {
                    AttentionText(message).font(.callout)
                } else if let label = sync?.pauseLabel {
                    Text(verbatim: label).font(.caption).foregroundStyle(MailColor.secondary)
                }
            }
            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
        .redrawHistory(at: sync?.pause ?? coverage?.retryAt, lastWake: $lastWake)
    }
}

/// A full-width text action. The Mac's default form buttons are hard to scan in a long list.
struct SettingsAction: View {
    let title: String
    var role: ButtonRole?
    let action: () -> Void

    init(_ title: String, role: ButtonRole? = nil, action: @escaping () -> Void) {
        self.title = title
        self.role = role
        self.action = action
    }

    var body: some View {
        Button(role: role, action: action) {
            Text(title).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                #if os(macOS)
                .foregroundStyle(role == .destructive ? Color.red : MailColor.accent)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
                #endif
        }
        #if os(macOS)
        .buttonStyle(.plain)
        #endif
    }
}

/// Everything here belongs to one account. Its address stays in the title while the page scrolls.
struct AccountSettings: View {
    private enum Panel: String, Identifiable {
        case signature, snippets, ai, tracking, labels, achievements
        var id: Self { self }
    }

    @Environment(Workspace.self) private var model
    let account: MailAccount
    /// Held by Settings because removing the account also removes this page.
    @Binding var progress: String?
    @State private var panel: Panel?
    @State private var lastWake = Date.distantPast
    @State private var reviewing: AddressChange?
    @State private var removing: MailAccount?

    var body: some View {
        Form {
            status
            Section("Writing and sending") {
                action("Signature…") { panel = .signature }
                action("Snippets…") { panel = .snippets }
                action(model.enabledAI.contains(account.id) || model.deviceMailboxes.contains(account.id)
                       ? "AI settings…" : "Set up AI…") { panel = .ai }
                action("Delivery options…") { panel = .tracking }
            }
            Section("Email display") { ReaderImagesSettings(account: account).id(account.id) }
            Section("Inbox") {
                action("Auto-labels…") { panel = .labels }
                action("Achievements…") { panel = .achievements }
                if let alerts = model.alerts { ReminderAlertSetting(alerts: alerts, account: account) }
            }
            if !model.isDemo {
                Section {
                    if !account.sample {
                        ReviewAccess(account: account)
                            #if os(macOS)
                            .menuStyle(.button).buttonStyle(.plain).foregroundStyle(MailColor.accent)
                            #endif
                            .accessibilityValue(Text(verbatim: account.email))
                            .help(Text(verbatim: account.email))
                    }
                    action("Remove account…", role: .destructive) { removing = account }
                } footer: {
                    Text("Removing \(account.email) from this device also deletes local drafts, queued mail and scheduled mail.")
                        .mailAddressLayout().fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .formStyle(.grouped)
        .disabled(progress != nil || model.working)
        .sheet(item: $panel) { panel in
            switch panel {
            case .signature: SignatureSettings(account: account)
            case .snippets: SnippetSettings(account: account)
            case .ai: AISettings(account: account)
            case .tracking:
                if let engine = model.engine { DeliveryOptionsSheet(engine: engine, account: account) }
            case .labels: AutoLabels(account: account)
            case .achievements: AchievementSettings(account: account)
            }
        }
        .mailPrompt("Change the sending address?", isPresented: Binding(get: { reviewing != nil },
                set: { if !$0 { reviewing = nil } }), presenting: reviewing) { offer in
            MailPromptAction("Use new address") {
                run("Changing address…") { try await model.confirmAddress(offer) }
            }
            MailPromptAction("Cancel", role: .cancel) {}.keyboardShortcut(.defaultAction)
        } message: { offer in
            Text("From \(offer.previousAddress)\nTo \(offer.newAddress)\n\nSaved drafts will use the new address. Queued messages will stay in Outbox for review. Sign in again to resume syncing.")
        }
        .mailPrompt("Remove from this device?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible, presenting: removing) { selected in
            MailPromptAction("Remove account and unsent mail", role: .destructive) {
                run("Removing \(selected.email)…") { try await model.remove(selected, discard: true) }
            }
            MailPromptAction("Cancel", role: .cancel) {}
        } message: { selected in
            Text(ProviderAccess.removalMessage(for: selected))
        }
    }

    private var status: some View {
        let now = max(.now, lastWake)
        let coverage = model.coverageSummary(account, at: now)
        let sync = model.accountSyncStatus(account, at: now)
        return Section {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: account.email)
                    .mailAddressLayout().font(.headline).textSelection(.enabled)
                    .accessibilityAddTraits(.isHeader)
                Text(account.sample ? "Sample account" : account.provider.title)
                    .font(.callout).foregroundStyle(MailColor.secondary)
                if let note = model.lastSyncNote(account) {
                    Text(verbatim: note).font(.footnote).foregroundStyle(MailColor.secondary)
                }
                if let note = coverage?.note {
                    Text(verbatim: note).font(.footnote).foregroundStyle(MailColor.secondary)
                }
            }.fixedSize(horizontal: false, vertical: true)
            if let offer = model.addressChanges[account.id], offer.matches(account, at: now) {
                AttentionText("This account’s address changed.")
                action("Review address change…") { reviewing = offer }
            } else if let message = sync?.attentionMessage {
                AttentionText(message)
            } else if let label = sync?.pauseLabel {
                Text(verbatim: label).font(.footnote).foregroundStyle(MailColor.secondary)
            }
            if let failures = model.mailFailures[account.id] {
                if let lost = failures.lostEdits, lost > 0 {
                    AttentionText(lost == 1 ? "One change couldn’t be verified. The message moved or disappeared." :
                                    "\(lost) changes couldn’t be verified. Messages moved or disappeared.")
                    action("Dismiss notice") { resolve(missing: true) }
                }
                if failures.retryableChanges > 0 {
                    action("Retry failed changes") { resolve(missing: false) }
                }
            }
            if !account.sample {
                if let message = coverage?.folderIssue { AttentionText(message) }
                action("Refresh") { model.refresh(only: [account.id]) }
                    .disabled(!model.canRefresh(account))
                action("Sign in again") { model.signIn(account.provider, existing: account) }
            }
        }
        .redrawHistory(at: sync?.pause ?? coverage?.retryAt, lastWake: $lastWake)
    }

    private func action(_ title: String, role: ButtonRole? = nil, perform: @escaping () -> Void) -> some View {
        SettingsAction(title, role: role, action: perform)
            .accessibilityValue(Text(verbatim: account.email))
            .help(Text(verbatim: account.email))
    }

    private func resolve(missing: Bool) {
        run("Updating changes…") { try await model.resolveChanges(account, dismissMissing: missing) }
    }

    private func run(_ label: String, _ work: @escaping @MainActor () async throws -> Void) {
        guard progress == nil else { return }
        progress = label
        Task { @MainActor in
            defer { progress = nil }
            do { try await work() }
            catch { model.show(error) }
        }
    }
}
