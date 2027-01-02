#if os(macOS)
import SwiftUI

// Return keyboard commands to the inbox when a click leaves the search field.
@MainActor func endSearchEditing() {
    guard let window = NSApp.keyWindow, window.firstResponder is NSText else { return }
    window.makeFirstResponder(nil)
}

/// The parent supplies the background, the title bar strip and the trailing edge.
struct MailboxSidebar: View {
    @Environment(Workspace.self) private var model
    var rail = false

    @State private var moreExpanded = false
    @ObservedObject private var updates = MacUpdates.shared
    @AppStorage(ReleaseHistory.seenKey) private var lastSeen = ""
    @State private var showingReleases = false

    private var ready: Bool {
        model.connected && model.editor == nil && model.browsingMailboxes && model.failure == nil
    }

    var body: some View {
        VStack(spacing: 0) {
            accounts
                .padding(.bottom, 12)
            compose
                .padding(.bottom, 16)

            // Draw an edge above Settings only when mailboxes can scroll beneath it.
            ViewThatFits(in: .vertical) {
                destinations
                ScrollView { destinations }
                    .overlay(alignment: .bottom) {
                        Rectangle().fill(MailColor.line).frame(height: 1).allowsHitTesting(false)
                    }
            }
            .frame(maxHeight: .infinity, alignment: .top)

            if let version = updates.available {
                row(updates.ready ? "Restart to Update" : "Update Spoke",
                    icon: "arrow.down.circle", help: "Update to Spoke \(version)") {
                    updates.check()
                }
                .accessibilityIdentifier("sidebar.update")
            } else if MacUpdates.supported && lastSeen != ReleaseHistory.version {
                row("What’s New", icon: "newspaper", help: "What’s New in Spoke") {
                    showingReleases = true
                }
                .accessibilityIdentifier("sidebar.releases")
            }
            row(MailCommand.settings.spec.0, icon: MailCommand.settings.spec.1, help: "Settings  ⌘,") {
                MailCommand.settings.run(in: model)
            }
            .accessibilityIdentifier("sidebar.settings")
            .padding(.vertical, 8)
        }
        .padding(.horizontal, rail ? 8 : 12)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .disabled(!ready)
        .opacity(model.editor == nil ? 1 : 0.76)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Mailboxes")
        .sheet(isPresented: $showingReleases) { ReleaseHistory() }
    }

    private var compose: some View {
        Button {
            MailCommand.compose.run(in: model)
        } label: {
            HStack(spacing: 9) {
                Image(systemName: "square.and.pencil").font(.system(size: 14, weight: .medium)).frame(width: 18)
                if !rail {
                    Text(MailCommand.compose.spec.0).font(.system(size: 13, weight: .semibold))
                    Spacer(minLength: 0)
                    Text("C").font(.system(size: 11, weight: .medium)).foregroundStyle(MailColor.secondary)
                        .frame(width: 18, height: 18)
                        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 4))
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, rail ? 0 : 10)
            .frame(maxWidth: .infinity, minHeight: 36)
            .foregroundStyle(MailColor.ink)
            .contentShape(Rectangle())
        }
        .buttonStyle(SidebarButton(radius: 9))
        .background {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .fill(MailColor.raised)
                .shadow(color: .black.opacity(0.06), radius: 2, y: 1)
                .overlay {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .strokeBorder(MailColor.ink.opacity(0.12), lineWidth: 0.75)
                }
        }
        .help("New message  C")
        .accessibilityLabel("Compose")
        .accessibilityIdentifier("sidebar.compose")
    }

    private var destinations: some View {
        VStack(alignment: .leading, spacing: 10) {
            VStack(spacing: 0) {
                InboxLabel { count in
                    inbox(count: count)
                }
                mailbox(.starred)
                mailbox(.snoozed)
                mailbox(.reminders)
                mailbox(.archive)
            }
            Rectangle().fill(MailColor.line).frame(height: 1).padding(.horizontal, 9)
            VStack(spacing: 0) {
                row(MailCommand.drafts.spec.0, icon: MailCommand.drafts.spec.1,
                    selected: model.inDrafts, count: draftCount) {
                    MailCommand.drafts.run(in: model)
                }
                .accessibilityIdentifier("sidebar.drafts")
                mailbox(.sent)
                mailbox(.all)
                row(moreExpanded ? "Less" : "More", icon: moreExpanded ? "chevron.up" : "chevron.down") {
                    moreExpanded.toggle()
                }
                .accessibilityIdentifier("sidebar.more")
                .accessibilityValue(moreExpanded ? "Expanded" : "Collapsed")
                if moreExpanded || model.folderBadges.outbox > 0 || model.sheet == .outbox { outbox }
                if moreExpanded || isCurrent(.trash) { mailbox(.trash) }
            }
            if !model.savedSearches.isEmpty || model.savedSearchNeedsRefresh {
                if rail { savedMenu } else { saved }
            }
        }
        .padding(.bottom, 8)
    }

    // MARK: Accounts

    private var accounts: some View {
        let account = model.displayedAccount(model.sidebarAccountId)
        let name = account?.inboxAccessibilityName ?? "All accounts"
        let current = account?.pickerProvider(beside: name).map { "\(name), \($0)" } ?? name
        let label = account.map(model.mailboxName) ?? "All accounts"
        let lastShortcut = min(9, model.accounts.count)
        return DesktopAccountButton {
            HStack(spacing: 6) {
                if !rail, let account, !account.sample {
                    MailboxAddress(address: account.email)
                        .desktopIdentifier("sidebar.address")
                } else {
                    if let account, let mark = MailAccount.inboxMarks(model.accounts)[account.id] {
                        DesktopAccountMark(account: account, mark: mark)
                    } else if let account {
                        DesktopAccountMark(account: account, mark: account.email.prefix(1).uppercased())
                    } else {
                        Emblem().frame(width: 22, height: 22).accessibilityHidden(true)
                    }
                    if !rail {
                        Text(verbatim: label).font(.system(size: 13, weight: .semibold))
                            .lineLimit(1).truncationMode(.middle)
                    }
                }
                if !rail { Spacer(minLength: 0) }
                Image(systemName: rail ? "chevron.down" : "chevron.up.chevron.down")
                    .font(.system(size: rail ? 8 : 10, weight: .medium))
                    .foregroundStyle(MailColor.muted).fixedSize()
            }
            .padding(.horizontal, rail ? 0 : 7)
            .frame(maxWidth: .infinity, minHeight: 36, maxHeight: 36)
            .foregroundStyle(MailColor.ink)
            .contentShape(Rectangle())
            .accessibilityElement(children: .combine)
        }
        .buttonStyle(SidebarButton())
        .help(Text(verbatim: "Switch account  ⌘0–\(lastShortcut)\n\(current)"))
        .accessibilityValue(Text(verbatim: current))
        .desktopIdentifier("sidebar.accounts")
    }

    // MARK: Mailboxes

    // Keep the Inbox button and its focus while counts clear and reload.
    private func inbox(count: String?) -> some View {
        let filtered = !model.inDrafts && model.folder == .unreadInbox && model.query.isEmpty
        return ZStack(alignment: .trailing) {
            row(MailView.inbox.title, icon: MailView.inbox.icon, selected: isCurrent(.inbox),
                count: rail ? count : nil) { open(.inbox) }
                .desktopIdentifier("sidebar.inbox")
            if !rail, let count {
                Button {
                    endSearchEditing()
                    if filtered { open(.inbox) } else { MailCommand.unreadInbox.run(in: model) }
                } label: {
                    Text(verbatim: count).monospacedDigit().font(.system(size: 11, weight: filtered ? .semibold : .regular))
                        .foregroundStyle(filtered ? MailColor.accent : MailColor.secondary)
                        .frame(minWidth: 32, minHeight: 27).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton())
                .help(filtered ? "Show all inbox mail" : "Show unread mail")
                .accessibilityLabel(filtered ? "Show all inbox mail" : "Show unread mail")
                .accessibilityValue(Text(verbatim: count)).accessibilityIdentifier("sidebar.unread")
            }
        }
    }

    private func mailbox(_ view: MailView) -> some View {
        row(view.title, icon: view.icon, selected: isCurrent(view)) { open(view) }
            .desktopIdentifier("sidebar." + view.rawValue)
    }

    private struct InboxLabel<Content: View>: View {
        @Environment(\.inboxCounts) private var counts
        let content: (String?) -> Content
        var body: some View { content(counts?.label(in: .inbox)) }
    }

    private var outbox: some View {
        let badges = model.folderBadges
        return row(MailCommand.outbox.spec.0, icon: MailCommand.outbox.spec.1,
                   count: badges.outbox > 0 ? String(badges.outbox) : nil, attention: badges.blocked) {
            MailCommand.outbox.run(in: model)
        }
        .accessibilityIdentifier("sidebar.outbox")
    }

    // The overview holds the first 100 drafts, so a longer list has no exact total.
    private var draftCount: String? {
        let count = model.folderBadges.drafts
        return count == 0 ? nil : String(count) + (model.folderHasMoreDrafts ? "+" : "")
    }

    private func isCurrent(_ view: MailView) -> Bool {
        guard !model.inDrafts, model.query.isEmpty, !model.filteringSearch else { return false }
        if view == .inbox {
            // The filters above the list belong to Inbox.
            return [.inbox, .unreadInbox, .important, .needsReply, .waiting, .newsletters].contains(model.folder)
        }
        return model.folder == view
    }

    private func open(_ view: MailView) {
        endSearchEditing()
        if model.sheet == .drafts { model.sheet = nil }
        // Returning from a conversation keeps the list, its selection and its scroll position.
        if model.folder == view && model.query.isEmpty && !model.filteringSearch && !model.dueOnly {
            model.readerPresented = false
        } else {
            model.openFolder(view)
        }
    }

    // MARK: Saved searches

    private var savedMenu: some View {
        let current = model.savedSearches.first { isSavedSearch($0) }.map { model.savedSearchTitle($0) }
        return Menu {
            ForEach(model.savedSearches) { search in
                Toggle(isOn: Binding(get: { isSavedSearch(search) }, set: { if $0 { openSavedSearch(search) } })) {
                    Text(verbatim: model.savedSearchTitle(search))
                }.disabled(model.savedSearchNeedsRefresh)
            }
            Divider()
            Button("Edit saved searches…") { model.sheet = .saved }
        } label: {
            line("Saved searches") { symbol("bookmark", active: current != nil) } trailing: { EmptyView() }
        }
        .menuStyle(.button).menuIndicator(.hidden).buttonStyle(SidebarButton(selected: current != nil))
        .help(Text(verbatim: current ?? "Saved searches"))
        .accessibilityLabel("Saved searches")
        .accessibilityValue(Text(verbatim: current ?? ""))
        .accessibilityIdentifier("sidebar.saved")
    }

    private func isSavedSearch(_ search: SavedSearch) -> Bool {
        !model.inDrafts && model.folder == .all && model.query == search.query
            && (search.accountId == model.accountId || model.accounts.count == 1)
    }

    private func openSavedSearch(_ search: SavedSearch) {
        endSearchEditing()
        if model.sheet == .drafts { model.sheet = nil }
        model.openSavedSearch(search)
    }

    private var saved: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("Saved").font(.system(size: 11, weight: .semibold)).foregroundStyle(MailColor.secondary)
                    .accessibilityLabel("Saved searches").accessibilityAddTraits(.isHeader)
                Spacer(minLength: 6)
                Button { model.sheet = .saved } label: {
                    Image(systemName: "ellipsis").font(.system(size: 11, weight: .medium))
                        .foregroundStyle(MailColor.secondary)
                        .frame(width: 24, height: 24).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton())
                .help("Edit saved searches").accessibilityLabel("Edit saved searches")
            }
            .padding(.leading, 8).padding(.trailing, 2)
            ForEach(model.savedSearches) { search in
                let title = model.savedSearchTitle(search)
                row(title, icon: isLabel(search.query) ? "tag" : "bookmark",
                    selected: isSavedSearch(search), help: "\(title)\n\(search.query)") {
                    openSavedSearch(search)
                }.disabled(model.savedSearchNeedsRefresh)
            }
            if model.savedSearchNeedsRefresh {
                Button("Retry saved searches") { Task { await model.reloadSavedSearches() } }
            }
        }
    }

    private func isLabel(_ filter: String) -> Bool {
        filter.split(whereSeparator: \.isWhitespace).contains { $0.lowercased().hasPrefix("label:") }
    }

    // MARK: Rows

    private func row(_ title: String, icon: String, selected: Bool = false,
                     count: String? = nil, attention: Bool = false, help: String? = nil,
                     action: @escaping () -> Void) -> some View {
        let value = (count ?? "") + (attention ? ", needs attention" : "")
        return Button(action: action) {
            line(title, active: selected) {
                symbol(icon, active: selected)
                    .overlay(alignment: .topTrailing) {
                        if rail && attention {
                            Circle().fill(MailColor.focus).frame(width: 5, height: 5).offset(x: 3, y: -2)
                        }
                    }
            } trailing: {
                if let count {
                    HStack(spacing: 4) {
                        if attention { Image(systemName: "exclamationmark.circle") }
                        Text(verbatim: count).monospacedDigit()
                    }
                    .font(.system(size: 11, weight: attention ? .medium : .regular))
                    .foregroundStyle(attention ? MailColor.focus : MailColor.secondary)
                }
            }
        }
        .buttonStyle(SidebarButton(selected: selected))
        .help(Text(verbatim: help ?? (value.isEmpty ? title : "\(title)  \(value)")))
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(Text(verbatim: value))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func line<Mark: View, Trailing: View>(_ title: String, active: Bool = false,
                                                  @ViewBuilder mark: () -> Mark,
                                                  @ViewBuilder trailing: () -> Trailing) -> some View {
        HStack(spacing: 9) {
            mark().frame(width: 18)
            if !rail {
                Text(verbatim: title).font(.system(size: 13, weight: active ? .semibold : .regular))
                    .foregroundStyle(active ? MailColor.ink : MailColor.read)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                trailing()
            }
        }
        .padding(.leading, rail ? 0 : 9).padding(.trailing, rail ? 0 : 10)
        .frame(maxWidth: .infinity, minHeight: 33, maxHeight: 33)
    }

    private func symbol(_ name: String, active: Bool = false) -> some View {
        Image(systemName: name).font(.system(size: 13))
            .foregroundStyle(active ? MailColor.accent : MailColor.muted)
    }
}

// Keep both parts of the address visible when the sidebar is too narrow for one line.
private struct MailboxAddress: View {
    let address: String

    var body: some View {
        ViewThatFits(in: .horizontal) {
            Text(verbatim: address).fixedSize()
            if let at = address.lastIndex(of: "@") {
                VStack(alignment: .leading, spacing: 1) {
                    Text(verbatim: String(address[..<at]))
                    Text(verbatim: String(address[at...])).font(.system(size: 12))
                        .foregroundStyle(MailColor.secondary)
                }
            } else {
                Text(verbatim: address)
            }
        }
        .font(.system(size: 13, weight: .semibold))
        .lineLimit(1).truncationMode(.middle)
    }
}

struct DesktopAccountButton<Label: View>: View {
    @Environment(Workspace.self) private var model
    @State private var presented = false
    var searchMenu: Binding<Bool>?
    @ViewBuilder let label: () -> Label

    private var forSearch: Bool { searchMenu != nil }

    private var enabled: Bool { forSearch ? model.canChooseSearchAccount : model.canChooseAccount }

    var body: some View {
        let menu = searchMenu ?? $presented
        Button {
            if !forSearch { endSearchEditing() }
            menu.wrappedValue.toggle()
        } label: { label() }
        .disabled(!enabled)
        .accessibilityLabel(forSearch ? "Search in" : "Switch account")
        .popover(isPresented: menu, arrowEdge: .bottom) {
            DesktopAccountChooser(forSearch: forSearch)
        }
        .onChange(of: enabled) { if !enabled { menu.wrappedValue = false } }
        .onChange(of: forSearch ? model.accountId : model.sidebarAccountId) { menu.wrappedValue = false }
    }
}

struct DesktopAccountMark: View {
    let account: MailAccount
    let mark: String

    var body: some View {
        Text(verbatim: mark).font(.system(size: 11, weight: .semibold).monospacedDigit())
            .foregroundStyle(account.color).frame(width: 22, height: 22)
            .background(account.color.opacity(0.13), in: Circle())
            .accessibilityHidden(true)
    }
}

struct DesktopAccountChooser: View {
    var forSearch = false

    private enum Target: Hashable {
        case account(String?), refresh(String), renew(MailAccount), manage

        var row: Self {
            if case .refresh(let id) = self { return .account(id) }
            if case .renew(let account) = self { return .account(account.id) }
            return self
        }
    }

    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var cursor: Target?
    @State private var hovered: String?

    private var current: Target { .account(forSearch ? model.accountId : model.sidebarAccountId) }

    var body: some View {
        ViewThatFits(in: .vertical) {
            choices.fixedSize(horizontal: false, vertical: true)
            ScrollViewReader { scroll in
                ScrollView { choices }
                    .frame(height: 400)
                    .onChange(of: cursor ?? current, initial: true) { _, target in
                        scroll.scrollTo(target.row)
                    }
            }
        }
        .frame(width: 320)
        .frame(maxHeight: 400)
        .presentationBackground(MailColor.raised)
        .onChange(of: model.accounts) { cursor = nil }
        .onExitCommand { dismiss() }
        .accessibilityAction(.escape) { dismiss() }
    }

    private var choices: some View {
        let marks = MailAccount.inboxMarks(model.accounts)
        let names = MailAccount.inboxLabels(model.accounts)
        return VStack(spacing: 2) {
            if forSearch {
                Text("Search in").font(.subheadline.weight(.medium)).foregroundStyle(MailColor.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 10).padding(.vertical, 5).accessibilityAddTraits(.isHeader)
            }
            row(.account(nil), title: "All accounts") {
                Emblem().frame(width: 22, height: 22)
            }
            .desktopIdentifier("sidebar.account.0")
            ForEach(Array(model.accounts.enumerated()), id: \.element.id) { index, account in
                let title = accountTitle(account, label: names[account.id])
                let active = hovered == account.id || cursor?.row == .account(account.id)
                let reconnect = model.canRenewInbox(account)
                row(.account(account.id), title: title, account: account, reconnect: reconnect) {
                    DesktopAccountMark(account: account, mark: marks[account.id] ?? title.prefix(1).uppercased())
                }
                .desktopIdentifier("sidebar.account.\(index + 1)")
                .overlay(alignment: .trailing) {
                    if reconnect {
                        renewButton(account, index: index)
                    } else if !account.sample {
                        refreshButton(account, index: index, active: active)
                    }
                }
                .onHover { inside in
                    if inside { hovered = account.id }
                    else if hovered == account.id { hovered = nil }
                }
                .accessibilityActions {
                    if reconnect {
                        Button("Sign in again") { activate(.renew(account)) }
                    } else if model.canRefresh(account) {
                        Button("Refresh") { model.refresh(only: [account.id]) }
                    }
                }
            }
            Rectangle().fill(MailColor.line).frame(height: 1).padding(.horizontal, 10).padding(.vertical, 4)
            row(.manage, title: "Manage accounts…") {
                Image(systemName: "gearshape").font(.system(size: 14)).foregroundStyle(MailColor.muted)
                    .frame(width: 22, height: 22)
            }
            .desktopIdentifier("sidebar.account.manage")
        }
        .padding(8)
        .focusable(interactions: .edit)
        .focusEffectDisabled()
        .onKeyPress(phases: [.down, .repeat]) { press($0) }
    }

    private func renewButton(_ account: MailAccount, index: Int) -> some View {
        Button { activate(.renew(account)) } label: {
            Text("Sign in")
                .font(.system(size: 12, weight: .semibold))
                .frame(width: 54, height: 28)
                .contentShape(Rectangle())
        }
            .buttonStyle(QuietButton())
            .foregroundStyle(MailColor.accent)
            .overlay {
                if cursor == .renew(account) {
                    RoundedRectangle(cornerRadius: 6)
                        .strokeBorder(contrast == .increased ? MailColor.ink : MailColor.focus,
                                      lineWidth: contrast == .increased ? 2 : 1)
                        .allowsHitTesting(false)
                }
            }
            .accessibilityLabel(Text(verbatim: account.reconnectLabel))
            .help(Text(verbatim: account.reconnectLabel))
            .desktopIdentifier("sidebar.renew.\(index + 1)")
            .focusable(false)
            .padding(.trailing, 5)
    }

    private func refreshButton(_ account: MailAccount, index: Int, active: Bool) -> some View {
        let busy = model.checkingInbox(account)
        let focused = cursor == .refresh(account.id)
        return Button { model.refresh(only: [account.id]) } label: {
            Image(systemName: "arrow.clockwise")
                .font(.system(size: 12, weight: .medium))
                .frame(width: 24, height: 24)
                .opacity(busy ? 0 : 1)
        }
        .buttonStyle(QuietButton())
        .foregroundStyle(MailColor.secondary)
        .accessibilityLabel(Text(verbatim: busy ? "Checking \(account.email)" : "Refresh \(account.email)"))
        .help(busy ? "Checking this inbox" : "Refresh this inbox")
        .disabled(!model.canRefresh(account))
        .overlay {
            if busy && active {
                ProgressView().controlSize(.small).accessibilityHidden(true).allowsHitTesting(false)
            }
            if focused {
                RoundedRectangle(cornerRadius: 6)
                    .strokeBorder(contrast == .increased ? MailColor.ink : MailColor.focus,
                                  lineWidth: contrast == .increased ? 2 : 1)
                    .allowsHitTesting(false)
            }
        }
        .desktopIdentifier("sidebar.refresh.\(index + 1)")
        .opacity(active ? 1 : 0)
        .allowsHitTesting(active)
        .focusable(false)
        .padding(.trailing, 5)
    }

    private func accountTitle(_ account: MailAccount, label: String?) -> String {
        if account.sample { return model.mailboxName(account) }
        let name = account.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if !name.isEmpty, name.caseInsensitiveCompare(account.email) != .orderedSame { return name }
        if let label, !label.isEmpty, label != account.email { return label }
        return account.provider.title
    }

    private func row(_ target: Target, title: String, account: MailAccount? = nil,
                     reconnect: Bool = false, @ViewBuilder mark: () -> some View) -> some View {
        let selected = target == current
        let address = account?.email ?? ""
        let showAddress = !address.isEmpty && address != title
        let provider = account?.pickerProvider(beside: title)
        let spoken = [title, showAddress ? address : nil, provider].compactMap { $0 }.joined(separator: ", ")
        let status = model.accountChoiceStatus(account)
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        return Button { activate(target) } label: {
            HStack(spacing: 10) {
                mark()
                AccountChoiceLabel(title: title, address: showAddress ? address : nil, status: status,
                                   provider: provider, showsRecovery: reconnect)
                    .font(.system(size: 13, weight: target == .manage ? .medium : .semibold))
                Image(systemName: "checkmark").font(.system(size: 13, weight: .bold))
                    .foregroundStyle(MailColor.accent).opacity(selected ? 1 : 0)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 10).padding(.vertical, 7)
            .padding(.trailing, reconnect ? 58 : (account?.sample == false ? 24 : 0))
        }
        .buttonStyle(SidebarButton(radius: 8))
        .background(selected ? MailColor.wash : Color.clear, in: shape)
        .focusable(false)
        .overlay {
            if cursor == target {
                shape.strokeBorder(contrast == .increased ? MailColor.ink : MailColor.focus,
                                   lineWidth: contrast == .increased ? 2 : 1)
                    .allowsHitTesting(false)
            }
        }
        .accessibilityLabel(Text(verbatim: spoken))
        .accessibilityValue(Text(verbatim: status.spoken))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .id(target)
    }

    private func press(_ event: KeyPress) -> KeyPress.Result {
        guard event.modifiers.intersection([.command, .control, .option]).isEmpty,
              !event.modifiers.contains(.shift) || event.key == .tab else { return .ignored }
        let start = cursor ?? current
        switch event.key {
        case .leftArrow:
            guard start != start.row else { return .ignored }
            cursor = start.row
        case .rightArrow:
            guard case .account(let id?) = start,
                  let account = model.accounts.first(where: { $0.id == id }),
                  model.canRefresh(account) else { return .ignored }
            cursor = model.canRenewInbox(account) ? .renew(account) : .refresh(id)
        case .upArrow, .downArrow, .tab:
            var targets: [Target] = [.account(nil)]
            for account in model.accounts {
                targets.append(.account(account.id))
                if event.key == .tab {
                    // A background check can replace Sign in with Refresh. Retain
                    // the old cursor's position until the user moves it.
                    if start != start.row && start.row == .account(account.id) {
                        targets.append(start)
                    } else if model.canRenewInbox(account) {
                        targets.append(.renew(account))
                    } else if model.canRefresh(account) {
                        targets.append(.refresh(account.id))
                    }
                }
            }
            targets.append(.manage)
            let index = targets.firstIndex(of: event.key == .tab ? start : start.row) ?? 0
            let previous = event.key == .upArrow || event.modifiers.contains(.shift)
            let next = index + (previous ? -1 : 1)
            if event.key == .tab {
                cursor = targets[(next + targets.count) % targets.count]
            } else if targets.indices.contains(next) {
                cursor = targets[next]
            }
        case .return, .space:
            if event.phase == .down { activate(start) }
        default: return .ignored
        }
        return .handled
    }

    private func activate(_ target: Target) {
        switch target {
        case .renew(let account):
            guard model.canRenewInbox(account) else { return }
            dismiss()
            model.renewInbox(account)
        case .refresh(let id):
            guard let account = model.accounts.first(where: { $0.id == id }),
                  model.canRefresh(account), !model.canRenewInbox(account) else { return }
            model.refresh(only: [id])
        case .account(let id):
            guard model.canChooseAccount else { return }
            dismiss()
            if forSearch { model.chooseSearchAccount(id) } else { model.chooseAccount(id) }
        case .manage:
            guard model.canChooseAccount else { return }
            dismiss()
            MailCommand.accounts.run(in: model)
        }
    }
}

private struct SidebarButton: ButtonStyle {
    var selected = false
    var radius: CGFloat = 7

    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed,
             selected: selected, radius: radius)
    }

    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed, selected: Bool
        let radius: CGFloat
        @Environment(\.isEnabled) private var enabled
        @Environment(\.colorSchemeContrast) private var contrast
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @State private var hovered = false

        private var hovering: Bool { enabled && hovered }
        private var pressing: Bool { enabled && pressed }

        // Keep the current mailbox stronger than a neighboring row's hover.
        private var shade: Double {
            let base = selected ? 0.075 : hovering ? 0.045 : 0
            let feedback = pressing ? 0.06 : selected && hovering ? 0.015 : 0
            return (base + feedback) * (contrast == .increased ? 1.75 : 1)
        }

        private var border: Color {
            guard contrast == .increased else { return .clear }
            return .primary.opacity(selected ? 0.5 : pressing ? 0.4 : hovering ? 0.25 : 0)
        }

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
            label.background(MailColor.ink.opacity(shade), in: shape)
                .overlay {
                    shape.strokeBorder(border, lineWidth: selected ? 1.5 : 1)
                        .allowsHitTesting(false)
                }
                .contentShape(shape)
                .onHover { hovered = $0 && enabled }
                .animation(reduceMotion || !enabled ? nil : .easeOut(duration: 0.12), value: hovering)
                .animation(reduceMotion || !enabled ? nil : .easeOut(duration: 0.08), value: pressing)
        }
    }
}
#endif
