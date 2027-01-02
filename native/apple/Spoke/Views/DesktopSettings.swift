#if os(macOS)
import SwiftUI

enum SettingsPage: String, CaseIterable, Identifiable {
    case general, mail, ai, delivery, accounts, shortcuts
    var id: Self { self }

    var title: String {
        switch self {
        case .general: "General"
        case .mail: "Mail"
        case .ai: "AI"
        case .delivery: "Delivery"
        case .shortcuts: "Shortcuts"
        case .accounts: "Accounts"
        }
    }

    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .mail: "envelope"
        case .ai: "sparkles"
        case .delivery: "envelope.open"
        case .shortcuts: "keyboard"
        case .accounts: "person.crop.circle"
        }
    }

    /// These pages change one account, which stays named above the page while it scrolls.
    var needsAccount: Bool { self == .mail || self == .ai || self == .delivery }

    /// The arrow keys stop at either end of the column.
    func moved(by step: Int) -> Self {
        let pages = Self.allCases
        guard let index = pages.firstIndex(of: self) else { return self }
        return pages[min(max(index + step, 0), pages.count - 1)]
    }

    @MainActor
    static func opening(_ model: Workspace) -> (page: Self, account: String?) {
        // The warning names a specific mailbox, even when another account
        // has an address change or the selected conversation belongs to it.
        if let id = model.syncSettingsAccount { return (.accounts, id) }
        if let account = model.settingsGroup.first { return (.accounts, account.id) }
        return opening(model.accounts, offers: model.addressChanges, preferred: model.currentAccount?.id,
                       showAccounts: model.sheet == .accounts)
    }

    @MainActor
    static func detailsToReveal(_ model: Workspace, at now: Date) -> String? {
        guard model.settingsGroup.count < 2, let id = model.syncSettingsAccount,
              let account = model.accounts.first(where: { $0.id == id }),
              model.settingsAttention(account, at: now) != nil || model.accountSyncStatus(account, at: now)?.pause != nil
        else { return nil }
        return id
    }

    /// An address change that needs review takes priority over the requested page.
    static func opening(_ accounts: [MailAccount], offers: [String: AddressChange], preferred: String?,
                        showAccounts: Bool = false, now: Date = Date()) -> (page: Self, account: String?) {
        if let changed = accounts.first(where: { offers[$0.id]?.matches($0, at: now) == true }) {
            return (.accounts, changed.id)
        }
        return (showAccounts ? .accounts : .general, account(preferred, in: accounts)?.id)
    }

    /// A removed account gives way to the first one left.
    static func account(_ id: String?, in accounts: [MailAccount]) -> MailAccount? {
        accounts.first { $0.id == id } ?? accounts.first
    }
}

/// Match the delay control, settings pages and shortcut bindings independently.
struct SettingsSearch {
    let undoSend: Bool
    let pages: [SettingsPage]
    let shortcuts: [ShortcutGuide.Section]

    var isEmpty: Bool { !undoSend && pages.isEmpty && shortcuts.isEmpty }

    init(_ query: String, hasAccount: Bool) {
        let filler: Set<Substring> = ["how", "do", "can", "i", "my", "the", "to", "change", "set", "up", "turn", "on", "off", "use", "with"]
        let terms = query.lowercased().split { !$0.isLetter && !$0.isNumber }.filter { !filler.contains($0) }
        func matches(_ keywords: String) -> Bool {
            let words = keywords.split(separator: " ")
            return !terms.isEmpty && terms.allSatisfy { term in
                words.contains { $0 == term || (term.count > 1 && $0.hasPrefix(term)) }
            }
        }

        let seconds = UndoSendDelay.allCases.map { "\($0.rawValue)s" }.joined(separator: " ")
        undoSend = matches("undo send time sending unsend cancel recall delay timer seconds duration window grace period \(seconds)")
        pages = SettingsPage.allCases.filter { page in
            guard hasAccount || !page.needsAccount else { return false }
            switch page {
            case .general:
                return matches("general inbox layout list reading pane split view preview compact rows density")
                    || matches("show hide mailbox contact sidebar folders people shortcuts below mail")
                    || matches("mark as read when opened automatically")
                    || matches("devices pairing privacy support help notices licenses")
                    || matches("automatic automatically updates download check version what whats s new changelog release notes")
            case .mail:
                return matches("mail writing signature snippets auto labels rules achievements notifications reminders alerts")
                    || matches("email display html formatted email plain text remote images loading pictures senders tracking")
            case .ai:
                return matches("ai assistant apple intelligence local templates writing style prepared replies")
                    || matches("ai local model models server ollama lm studio lmstudio llm openai anthropic compatible endpoint")
                    || matches("ai cloud model provider chatgpt claude")
            case .delivery:
                return matches("tracking delivery options sent with spoke footer read receipts open activity recent opens image service history")
            case .accounts:
                return matches("accounts mailboxes add manage remove delete connect reconnect email address access")
                    || matches("accounts sign in signin again log login reconnect password app authenticate reauthenticate access")
            case .shortcuts:
                return matches("keyboard shortcuts keys hotkeys keybindings bindings cheat sheet")
            }
        }
        shortcuts = ShortcutGuide.results(for: query)
    }
}

struct DesktopSettings: View {
    @Environment(Workspace.self) private var model
    let activity: OpenActivitySession
    /// Nil while Escape cancels a sign-in.
    let escape: KeyboardShortcut?
    /// Held by Settings because removing an account also removes its details.
    @Binding var progress: String?
    @State private var page = SettingsPage.general
    @State private var accountId: String?
    @State private var revealAccount: String?
    @State private var showAllAccounts = false
    @State private var lastWake = Date.distantPast
    @State private var editingDelivery = false
    @State private var query = ""
    @FocusState private var searching: Bool

    private var results: SettingsSearch? {
        guard !editingDelivery, !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return SettingsSearch(query, hasAccount: account != nil)
    }

    private func open(_ destination: SettingsPage) {
        query = ""
        page = destination
        searching = destination == .shortcuts
    }

    private var account: MailAccount? { SettingsPage.account(accountId, in: model.accountsInSettings) }
    private var busy: Bool { progress != nil || model.working }

    private var now: Date { max(.now, lastWake) }

    var body: some View {
        let matches = results
        let now = self.now
        let needsAttention = model.accounts.contains { model.settingsAttention($0, at: now) != nil }
        let nextHold = model.accounts.compactMap {
            model.accountSyncStatus($0, at: now)?.pause ?? model.historyProgress($0, at: now)?.heldUntil
        }.min()
        HStack(spacing: 0) {
            SettingsColumn(page: Binding(get: { page }, set: open), filtering: matches != nil,
                           needsAttention: needsAttention)
                .disabled(editingDelivery)
            ComposerRule(axis: .vertical)
            VStack(spacing: 0) {
                HStack(spacing: 8) {
                    Text(matches == nil ? page.title : "Results").font(.title3.bold()).accessibilityAddTraits(.isHeader)
                    Spacer(minLength: 8)
                    if !editingDelivery {
                        searchField
                        Button("Close") { model.sheet = nil }
                            .buttonStyle(ComposerToolStyle()).fontWeight(.medium)
                            .foregroundStyle(MailColor.ink).keyboardShortcut(query.isEmpty ? escape : nil).touchTarget()
                    }
                }.padding(.horizontal, 24).frame(height: 54)
                ComposerRule()
                if matches == nil, page.needsAccount, let account {
                    AccountScope(accounts: model.accounts, account: account) { accountId = $0 }
                        .disabled(busy || editingDelivery)
                    ComposerRule()
                }
                if let matches {
                    ScrollView {
                        searchResults(matches)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 24).padding(.vertical, 20)
                    }.id(query)
                } else if page == .delivery, let account, let engine = model.engine {
                    DeliveryOptionsSheet(engine: engine, account: account, navigationLocked: $editingDelivery)
                        .id(account.id).disabled(busy)
                } else {
                    ScrollViewReader { reader in
                        ScrollView {
                            content(reader)
                                .frame(maxWidth: 480, alignment: .leading)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 24).padding(.vertical, 20)
                        }.id(page)
                    }
                }
            }
        }
        .background(MailColor.paper)
        .redrawHistory(at: nextHold, lastWake: $lastWake)
        .interactiveDismissDisabled(editingDelivery)
        .onChange(of: account?.id) { _, _ in editingDelivery = false }
        .onChange(of: model.settingsGroup) { old, current in
            guard model.sheet == .accounts else { return }
            if old.contains(where: { $0.id == accountId }), !current.contains(where: { $0.id == accountId }) {
                accountId = current.first?.id
            }
        }
        .onChange(of: model.engine == nil) { _, missing in if missing { editingDelivery = false } }
        .onAppear {
            guard accountId == nil else { return }
            (page, accountId) = SettingsPage.opening(model)
            revealAccount = SettingsPage.detailsToReveal(model, at: now)
            if model.sheet == .shortcuts && page == .general { open(.shortcuts) }
        }
    }

    private var searchField: some View {
        HStack(spacing: 6) {
            Button { searching = true } label: {
                Image(systemName: "magnifyingglass").foregroundStyle(MailColor.muted)
            }
            .buttonStyle(QuietButton()).keyboardShortcut("f")
            .accessibilityLabel("Search settings")
            TextField("Search settings", text: $query)
                .textFieldStyle(.plain)
                .focused($searching)
                .accessibilityIdentifier(page == .shortcuts ? "settings.shortcutFilter" : "settings.search")
                .onSubmit {
                    if let results, !results.undoSend, results.pages.count == 1 {
                        open(results.pages[0])
                    }
                }
            if !query.isEmpty {
                Button {
                    query = ""
                    searching = true
                } label: {
                    Image(systemName: "xmark.circle.fill").frame(width: 22, height: 22)
                }
                .buttonStyle(QuietButton()).foregroundStyle(MailColor.secondary)
                .accessibilityLabel("Clear search").keyboardShortcut(escape)
            }
        }
        .padding(.horizontal, 9).frame(maxWidth: 210).frame(height: 30)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 8))
        .overlay {
            RoundedRectangle(cornerRadius: 8)
                .strokeBorder(searching ? MailColor.accent : MailColor.line)
                .allowsHitTesting(false)
        }
    }

    private func searchResults(_ matches: SettingsSearch) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            if matches.isEmpty {
                Text("No matching settings or shortcuts").foregroundStyle(MailColor.secondary)
            }
            if matches.undoSend {
                UndoSendPicker().disabled(busy)
            }
            if !matches.pages.isEmpty {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(matches.pages) { destination in
                        Button { open(destination) } label: {
                            HStack {
                                Label(destination.title, systemImage: destination.symbol)
                                Spacer()
                                Image(systemName: "chevron.right").imageScale(.small)
                                    .foregroundStyle(MailColor.secondary).accessibilityHidden(true)
                            }
                        }.buttonStyle(SettingsRowStyle())
                    }
                }
            }
            if !matches.shortcuts.isEmpty { ShortcutSettings(sections: matches.shortcuts) }
        }
    }

    @ViewBuilder private func content(_ reader: ScrollViewProxy) -> some View {
        switch page {
        case .general: GeneralSettings(activity: activity, busy: busy)
        case .mail: if let account { MailSettings(account: account, busy: busy).id(account.id) }
        case .ai:
            if let account {
                AssistantPage(account: account, busy: busy).id(account.id)
            } else {
                Text("Add an account to set up AI.").foregroundStyle(MailColor.secondary)
            }
        case .delivery: Text("Choose an account to edit delivery options.").foregroundStyle(MailColor.secondary)
        case .shortcuts: ShortcutSettings(sections: ShortcutGuide.sections)
        case .accounts:
            accounts.onChange(of: revealAccount, initial: true) { _, id in
                guard let id else { return }
                revealAccount = nil
                if account?.id == id { reader.scrollTo(DetailsID(account: id), anchor: .top) }
            }
        }
    }

    // ForEach already uses the raw account ID for the button above the details.
    private struct DetailsID: Hashable { let account: String }

    private var accounts: some View {
        let group = model.settingsGroup
        let selected = account?.id
        let focused = !showAllAccounts && group.count < model.accounts.count && group.contains { $0.id == selected }
        let visible = focused ? group : model.accountsInSettings
        return VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 2) {
                ForEach(Array(visible.enumerated()), id: \.element.id) { index, item in
                    Button {
                        accountId = item.id
                        if !group.isEmpty && visible.count > 2 { revealAccount = item.id }
                    } label: {
                        HStack(spacing: 10) {
                            AccountSummary(account: item, showingDetails: item.id == selected && group.count < 2)
                            Spacer(minLength: 0)
                            if item.id == selected {
                                Image(systemName: "checkmark").fontWeight(.semibold)
                                    .desktopIdentifier("settings.selectedAccount")
                                    .foregroundStyle(MailColor.accent).accessibilityHidden(true)
                            }
                        }.padding(.vertical, 9)
                    }
                    .buttonStyle(SettingsChoiceStyle(selected: item.id == selected))
                    .desktopIdentifier("settings.account.\(index + 1)")
                    .padding(.horizontal, -9)
                    .help(Text(verbatim: item.email))
                    .accessibilityAddTraits(item.id == selected ? [.isSelected] : [])
                }
                if focused {
                    SettingsRow("Show all \(model.accounts.count) accounts", symbol: "chevron.down") { showAllAccounts = true }
                        .desktopIdentifier("settings.allAccounts")
                } else {
                    SettingsRow("Add account…", symbol: "plus") { model.sheet = .connect }
                }
            }.disabled(busy)
            if let account {
                ComposerRule()
                AccountDetails(account: account, now: now, folderIssue: model.historyProgress(account, at: now)?.folderIssue,
                               progress: $progress) { page = .mail }.id(DetailsID(account: account.id))
            }
        }
    }
}

// MARK: - Navigation

private struct SettingsColumn: View {
    @Binding var page: SettingsPage
    let filtering: Bool
    let needsAttention: Bool
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("Settings").font(.title3.bold()).foregroundStyle(MailColor.ink)
                .accessibilityAddTraits(.isHeader)
                .padding(.horizontal, 9).frame(height: 54)
            ForEach(SettingsPage.allCases) { item in row(item) }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 10)
        .frame(width: 172, alignment: .leading).frame(maxHeight: .infinity)
        .background(MailColor.sidebar)
        .focusable()
        .focused($focused)
        .focusEffectDisabled()
        .defaultFocus($focused, true)
        .onMoveCommand { direction in
            switch direction {
            case .up: page = page.moved(by: -1)
            case .down: page = page.moved(by: 1)
            default: break
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Settings pages")
    }

    private func row(_ item: SettingsPage) -> some View {
        let selected = !filtering && item == page
        let flagged = item == .accounts && needsAttention
        return Button {
            focused = item != .shortcuts
            page = item
        } label: {
            HStack(spacing: 9) {
                Image(systemName: item.symbol).font(.system(size: 13))
                    .foregroundStyle(selected ? MailColor.accent : MailColor.muted)
                    .frame(width: 18).accessibilityHidden(true)
                Text(item.title).fontWeight(selected ? .medium : .regular).foregroundStyle(MailColor.ink)
                Spacer(minLength: 4)
                if flagged {
                    Image(systemName: "exclamationmark.triangle.fill").imageScale(.small)
                        .foregroundStyle(MailColor.flag).accessibilityHidden(true)
                }
            }.frame(height: 34)
        }
        .buttonStyle(SettingsChoiceStyle(selected: selected, focused: focused))
        .accessibilityAddTraits(selected ? [.isSelected] : [])
        .accessibilityValue(flagged ? "Needs attention" : "")
        .accessibilityIdentifier("settings." + item.rawValue)
    }
}

private struct SettingsChoiceStyle: ButtonStyle {
    let selected: Bool
    var focused = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 9)
            .contentShape(Rectangle())
            .background(selected ? MailColor.selected : .clear, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
            .overlay {
                if selected && focused {
                    RoundedRectangle(cornerRadius: 7, style: .continuous)
                        .strokeBorder(MailColor.focus.opacity(0.62), lineWidth: 1)
                }
            }
            .pointerHighlight(isPressed: configuration.isPressed)
    }
}

/// Names the account that the page changes, and switches it when there are others.
private struct AccountScope: View {
    let accounts: [MailAccount]
    let account: MailAccount
    let choose: (String) -> Void

    var body: some View {
        HStack(spacing: 10) {
            Text("Account").foregroundStyle(MailColor.secondary).accessibilityHidden(true)
            if accounts.count > 1 {
                Menu {
                    Picker("Account", selection: Binding(get: { account.id }, set: choose)) {
                        ForEach(accounts) { item in Text(verbatim: item.settingsName).tag(item.id) }
                    }.pickerStyle(.inline).labelsHidden()
                } label: {
                    HStack(spacing: 7) {
                        Text(verbatim: account.settingsName).mailAddressLayout()
                            .foregroundStyle(MailColor.ink).lineLimit(1).truncationMode(.middle)
                        Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(MailColor.secondary)
                    }
                    .padding(.horizontal, 7).frame(height: 30).contentShape(Rectangle())
                }
                .menuStyle(.button).menuIndicator(.hidden).buttonStyle(QuietButton())
                .accessibilityLabel("Account").accessibilityValue(Text(verbatim: account.settingsName))
                .help(Text(verbatim: account.email))
                .accessibilityIdentifier("settings.account")
            } else {
                Text(verbatim: account.settingsName).mailAddressLayout().foregroundStyle(MailColor.ink)
                    .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    .help(Text(verbatim: account.email))
            }
            Spacer(minLength: 0)
        }.padding(.horizontal, 24).frame(minHeight: 44)
    }
}

private extension MailAccount {
    var settingsName: String { sample ? "\(shortName) · \(email)" : email }
}

// MARK: - Rows

struct SettingsGroup<Content: View>: View {
    let title: String
    let content: Content

    init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: title).mailAddressLayout().font(.headline).foregroundStyle(MailColor.ink)
                .fixedSize(horizontal: false, vertical: true).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 2) { content }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct SettingsRow: View {
    let title: String
    let symbol: String
    var role: ButtonRole?
    let action: () -> Void

    init(_ title: String, symbol: String, role: ButtonRole? = nil, action: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.role = role
        self.action = action
    }

    var body: some View {
        Button(role: role, action: action) { Label(title, systemImage: symbol) }
            .buttonStyle(SettingsRowStyle())
    }
}

/// A full-width row. Its highlight is wider than the text, which keeps the left edge of the page.
struct SettingsRowStyle: ButtonStyle {
    var disabledOpacity = 0.48
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        let destructive = configuration.role == .destructive
        configuration.label
            .labelStyle(SettingsLabelStyle(tint: destructive ? MailColor.danger : MailColor.muted))
            .foregroundStyle(destructive ? MailColor.danger : MailColor.ink)
            .frame(maxWidth: .infinity, minHeight: 31, alignment: .leading)
            .padding(.horizontal, 9)
            .contentShape(Rectangle())
            .pointerHighlight(isPressed: configuration.isPressed)
            .opacity(isEnabled ? 1 : disabledOpacity)
            .padding(.horizontal, -9)
    }
}

private struct SettingsLabelStyle: LabelStyle {
    var tint = MailColor.muted

    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 9) {
            configuration.icon.foregroundStyle(tint).frame(width: 18).accessibilityHidden(true)
            configuration.title.multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        }
    }
}

private extension View {
    /// The same account detail that the phone's rows give to VoiceOver and the pointer.
    func names(_ account: MailAccount) -> some View {
        accessibilityValue(Text(verbatim: account.email)).help(Text(verbatim: account.email))
    }
}

// MARK: - Pages
// Each page disables its own controls while Settings is busy, but never a sheet it has open.

struct LayoutSwitch: ToggleStyle {
    var keepsLabelVisible = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityDifferentiateWithoutColor) private var differentiate
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 12) {
                configuration.label
                let on = configuration.isOn
                Capsule()
                    .fill(on ? MailColor.accent : MailColor.secondary.opacity(0.34))
                    .frame(width: 33, height: 19)
                    .overlay(alignment: on ? .trailing : .leading) {
                        Circle().fill(.white).shadow(color: .black.opacity(0.15), radius: 1, y: 1)
                            .overlay {
                                if differentiate && on {
                                    Image(systemName: "checkmark").font(.system(size: 9, weight: .bold))
                                        .foregroundStyle(MailColor.accent)
                                }
                            }
                            .frame(width: 15, height: 15).padding(2)
                    }
                    .opacity(keepsLabelVisible && !isEnabled ? 0.48 : 1)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.12), value: on)
            }
            .frame(minHeight: 22).contentShape(Rectangle())
        }
        .buttonStyle(SettingsRowStyle(disabledOpacity: keepsLabelVisible ? 1 : 0.48))
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }.toggleStyle(.switch)
        }
    }
}

private struct GeneralSettings: View {
    @Environment(Workspace.self) private var model
    @AppStorage("markReadOnOpen") private var markReadOnOpen = true
    @AppStorage("compactList") private var compact = false
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailShortcuts") private var showShortcuts = false
    @AppStorage("showMailboxSidebar") private var mailboxes = true
    var contacts = ContactVisibility()
    let activity: OpenActivitySession
    let busy: Bool
    @State private var presentingNotices = false
    @State private var presentingPairing = false
    @State private var showPairing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            SettingsGroup("Inbox layout") {
                HStack(spacing: 16) {
                    InboxLayoutChoice(split: false, selection: $split)
                    InboxLayoutChoice(split: true, selection: $split)
                }.padding(.top, 6)
            }
            VStack(spacing: 3) {
                Toggle(isOn: $compact) { Text("Compact rows").frame(maxWidth: .infinity, alignment: .leading) }
                Toggle(isOn: $mailboxes) { Text("Mailbox sidebar").frame(maxWidth: .infinity, alignment: .leading) }
                    .accessibilityIdentifier("settings.mailboxes")
                Toggle(isOn: contacts.binding(for: model.contactLayout)) {
                    Text("Contact sidebar").frame(maxWidth: .infinity, alignment: .leading)
                }
                .desktopIdentifier("settings.contact")
                Toggle(isOn: $markReadOnOpen) {
                    Text("Mark as read when opened").frame(maxWidth: .infinity, alignment: .leading)
                }
                .accessibilityIdentifier("settings.markRead")
                Toggle(isOn: $showShortcuts) { Text("Show shortcuts below mail").frame(maxWidth: .infinity, alignment: .leading) }
            }
            .toggleStyle(LayoutSwitch()).padding(.vertical, -4)
            ComposerRule()
            UndoSendPicker()
            // Delivery has the activity of a single account.
            if model.accountId == nil,
               activity.visible(in: model.openActivityScope(accountId: nil, revision: activity.revision)) {
                SettingsGroup("All accounts") {
                    OpenActivityEntry(session: activity, accountId: nil).buttonStyle(SettingsRowStyle())
                }
            }
            if showPairing && model.pairing != nil {
                SettingsGroup("Devices") {
                    SettingsRow(PairingSettings.menuTitle, symbol: "iphone") { presentingPairing = true }
                }
            }
            ComposerRule()
            DesktopUpdates()
            ComposerRule()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 20) { helpLinks }.fixedSize()
                VStack(alignment: .leading, spacing: 10) { helpLinks }
            }
            .buttonStyle(ComposerToolStyle()).font(.callout).foregroundStyle(MailColor.secondary)
        }
        .disabled(busy)
        .sheet(isPresented: $presentingNotices) { Notices() }
        .modifier(PairingVisibility(visible: $showPairing, presented: presentingPairing))
        .sheet(isPresented: $presentingPairing) {
            if let pairing = model.pairing { PairingSettings(center: pairing, accounts: model.accounts) }
        }
    }

    @ViewBuilder private var helpLinks: some View {
        Link("Privacy", destination: HelpPages.privacy)
        Link("Support", destination: HelpPages.support)
        Button("Third-party notices") { presentingNotices = true }
    }
}

private struct InboxLayoutChoice: View {
    let split: Bool
    @Binding var selection: Bool
    @State private var hovering = false

    private var selected: Bool { split == selection }
    private var title: String { split ? "Reading pane" : "List" }

    var body: some View {
        Button { selection = split } label: {
            VStack(spacing: 9) {
                preview
                    .frame(height: 92)
                    .background(MailColor.raised)
                    .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 9, style: .continuous)
                            .strokeBorder(selected ? MailColor.focus : hovering ? MailColor.secondary : MailColor.line,
                                          lineWidth: selected ? 1.5 : 1)
                    }
                    .accessibilityHidden(true)
                HStack(spacing: 6) {
                    Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(selected ? MailColor.accent : MailColor.secondary)
                    Text(title).fontWeight(selected ? .medium : .regular).foregroundStyle(MailColor.ink)
                }
            }.contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
        .accessibilityIdentifier(split ? "settings.pane" : "settings.list")
    }

    private var preview: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(0..<4, id: \.self) { index in
                    stroke(0.3).frame(maxWidth: index == 2 ? 15 : 21)
                }
                Spacer(minLength: 0)
            }.padding(9).frame(maxWidth: 40).background(MailColor.field)
            VStack(spacing: 0) {
                ForEach(0..<4, id: \.self) { index in
                    HStack(spacing: 5) {
                        Circle().fill(index < 2 ? MailColor.unread : .clear).frame(width: 4, height: 4)
                        VStack(alignment: .leading, spacing: 3) {
                            stroke(index < 2 ? 0.48 : 0.28).frame(maxWidth: index == 2 ? 28 : 38)
                            stroke(0.13).padding(.trailing, index.isMultiple(of: 2) ? 3 : 10)
                        }
                    }.padding(.horizontal, 6).frame(maxHeight: .infinity)
                        .background(split && index == 0 ? MailColor.selected : .clear)
                }
            }.frame(maxWidth: .infinity).padding(.vertical, 4)
            if split {
                ComposerRule(axis: .vertical)
                VStack(alignment: .leading, spacing: 5) {
                    stroke(0.48).padding(.trailing, 9).padding(.bottom, 5)
                    stroke(0.2)
                    stroke(0.2)
                    stroke(0.2).padding(.trailing, 16)
                    Spacer(minLength: 0)
                }.padding(9).frame(maxWidth: .infinity)
            }
        }
    }

    private func stroke(_ opacity: Double) -> some View {
        Capsule().fill(MailColor.ink.opacity(opacity)).frame(height: 3)
    }
}

private struct MailSettings: View {
    private enum Panel: String, Identifiable {
        case signature, snippets, labels, achievements
        var id: Self { self }
    }

    @Environment(Workspace.self) private var model
    let account: MailAccount
    let busy: Bool
    @State private var panel: Panel?

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            SettingsGroup("Writing") {
                SettingsRow("Signature…", symbol: "signature") { panel = .signature }.names(account)
                SettingsRow("Snippets…", symbol: "text.quote") { panel = .snippets }.names(account)
            }
            SettingsGroup("Inbox") {
                SettingsRow("Auto-labels…", symbol: "tag") { panel = .labels }.names(account)
                SettingsRow("Achievements…", symbol: "trophy") { panel = .achievements }.names(account)
            }
            SettingsGroup("Email display") { ReaderImagesSettings(account: account).id(account.id) }
            if let alerts = model.alerts {
                SettingsGroup("Notifications") {
                    VStack(alignment: .leading, spacing: 8) {
                        ReminderAlertSetting(alerts: alerts, account: account)
                    }.toggleStyle(.checkbox).padding(.vertical, 3)
                }
            }
        }
        .disabled(busy)
        .sheet(item: $panel) { panel in
            switch panel {
            case .signature: SignatureSettings(account: account)
            case .snippets: SnippetSettings(account: account)
            case .labels: AutoLabels(account: account)
            case .achievements: AchievementSettings(account: account)
            }
        }
    }
}

struct AssistantPage: View {
    @Environment(Workspace.self) private var model
    let account: MailAccount
    let busy: Bool
    @State private var presentingStyle = false
    @State private var presentingChatGPT = false
    @State private var connection: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            SettingsGroup("On this Mac") {
                AIToggles(account: account, busy: busy)
                if model.enabledAI.contains(account.id) {
                    AISettingsLink("Writing style and prepared replies", symbol: "text.alignleft") {
                        model.forgetPrepared(for: account.id)
                        presentingStyle = true
                    }.names(account).disabled(busy)
                }
            }
            if !model.isDemo {
                SettingsGroup("Connections") {
                    if account.sample || account.allowsChatGPTPlan {
                        AISettingsLink("ChatGPT", symbol: "text.bubble",
                                       detail: connection ?? (account.sample ? "Try a sample conversation" : "Account and usage")) {
                            presentingChatGPT = true
                        }
                        .disabled(busy)
                        .task(id: presentingChatGPT) {
                            guard !presentingChatGPT, let engine = model.engine else { return }
                            let host = ChatGPTHost(engine: engine)
                            let result = try? await host.state(.init(accountId: account.id, action: .status))
                            guard !Task.isCancelled, engine === model.engine else { return }
                            connection = result?.accountId == account.id ? result?.connectionLabel : nil
                        }
                    }
                    if EndpointClient.isOffered(for: account) {
                        ModelServerControls(account: account, busy: busy, isPage: true)
                    }
                }
            }
        }
        .sheet(isPresented: $presentingStyle, onDismiss: {
            Task { await model.refreshPreparation(for: account.id) }
        }) { StyleSettings(account: account) }
        .sheet(isPresented: $presentingChatGPT) { ChatGPTSettings(account: account) }
    }
}

struct AISettingsLabel: View {
    let title: String
    let symbol: String
    var detail: String?

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol).font(.system(size: 15))
                .foregroundStyle(MailColor.muted).frame(width: 20).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: title).fontWeight(.medium).foregroundStyle(MailColor.ink)
                if let detail {
                    Text(verbatim: detail).font(.callout).foregroundStyle(MailColor.secondary)
                        .mailAddressLayout()
                }
            }
            .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct AISettingsLink: View {
    let title: String
    let symbol: String
    let detail: String?
    let action: () -> Void

    init(_ title: String, symbol: String, detail: String? = nil, action: @escaping () -> Void) {
        self.title = title
        self.symbol = symbol
        self.detail = detail
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                AISettingsLabel(title: title, symbol: symbol, detail: detail)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(MailColor.secondary).frame(width: 22).accessibilityHidden(true)
            }.padding(.vertical, 9)
        }.buttonStyle(SettingsRowStyle())
    }
}

private struct AccountDetails: View {
    @Environment(Workspace.self) private var model
    let account: MailAccount
    let now: Date
    let folderIssue: String?
    @Binding var progress: String?
    let openMail: () -> Void
    @State private var reviewing: AddressChange?
    @State private var removing: MailAccount?

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            SettingsGroup(account.settingsName) {
                if !account.sample {
                    HStack {
                        VStack(alignment: .leading, spacing: 3) {
                            if let note = model.lastSyncNote(account) {
                                Text(verbatim: note).font(.callout).foregroundStyle(MailColor.secondary)
                            }
                            if let folderIssue { AttentionText(folderIssue) }
                        }
                        Spacer(minLength: 8)
                        Button("Refresh") { model.refresh(only: [account.id]) }
                            .names(account)
                            .desktopIdentifier("settings.refreshAccount")
                            .disabled(!model.canRefresh(account))
                    }
                }
                attention
                Button(action: openMail) {
                    HStack {
                        Label("Mail preferences", systemImage: "envelope")
                        Spacer()
                        Image(systemName: "chevron.right").font(.caption)
                            .foregroundStyle(MailColor.secondary).accessibilityHidden(true)
                    }
                }.buttonStyle(SettingsRowStyle()).names(account)
                if !account.sample {
                    SettingsRow(account.provider.isStandard ? "Reconnect with app password…" : "Sign in again",
                                symbol: "arrow.clockwise") {
                        model.signIn(account.provider, existing: account)
                    }.names(account)
                    access
                }
            }
            ComposerRule()
            VStack(alignment: .leading, spacing: 4) {
                SettingsRow("Remove " + account.shortName + "…", symbol: "trash", role: .destructive) { removing = account }
                    .names(account)
                Text("Deletes local drafts and unsent mail, including scheduled messages.")
                    .mailAddressLayout().font(.callout).foregroundStyle(MailColor.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .disabled(progress != nil || model.working)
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

    @ViewBuilder private var attention: some View {
        let sync = model.accountSyncStatus(account, at: now)
        if let offer = model.addressChanges[account.id], offer.matches(account, at: now) {
            AttentionText("This account’s address changed.")
            SettingsRow("Review address change…", symbol: "at") { reviewing = offer }.names(account)
        } else if let message = sync?.attentionMessage {
            AttentionText(message)
        } else if let label = sync?.pauseLabel {
            Text(verbatim: label).font(.callout).foregroundStyle(MailColor.secondary)
        }
        if let failures = model.mailFailures[account.id] {
            if let lost = failures.lostEdits, lost > 0 {
                AttentionText(lost == 1 ? "One change couldn’t be verified. The message moved or disappeared." :
                                "\(lost) changes couldn’t be verified. Messages moved or disappeared.")
                SettingsRow("Dismiss notice", symbol: "xmark") { resolve(missing: true) }.names(account)
            }
            if failures.retryableChanges > 0 {
                SettingsRow("Retry failed changes", symbol: "arrow.triangle.2.circlepath") { resolve(missing: false) }
                    .names(account)
            }
        }
    }

    /// Microsoft has two access pages, so its row is a menu.
    @ViewBuilder private var access: some View {
        if ProviderAccess.destinations(for: account).count > 1 {
            ReviewAccess(account: account)
                .menuStyle(.button).buttonStyle(.plain).foregroundStyle(MailColor.ink)
                .fixedSize().frame(minHeight: 31).padding(.leading, 27).names(account)
        } else {
            ReviewAccess(account: account).buttonStyle(SettingsRowStyle()).names(account)
        }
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
#endif
