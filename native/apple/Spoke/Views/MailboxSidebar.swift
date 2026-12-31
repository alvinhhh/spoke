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
                if moreExpanded || !model.outbox.isEmpty || model.sheet == .outbox { outbox }
                if moreExpanded || isCurrent(.trash) { mailbox(.trash) }
            }
            if !model.savedSearches.isEmpty {
                if rail { savedMenu } else { saved }
            }
        }
        .padding(.bottom, 8)
    }

    // MARK: Accounts

    private var accounts: some View {
        let names = MailAccount.inboxLabels(model.accounts)
        let account = model.accounts.first { $0.id == model.sidebarAccountId }
        let current = account?.inboxAccessibilityName ?? "All accounts"
        let label = account.map { names[$0.id] ?? $0.shortName } ?? "All accounts"
        let lastShortcut = min(9, model.accounts.count)
        return Menu {
            accountChoice("All accounts", id: nil, digit: 0)
            Divider()
            ForEach(Array(model.accounts.enumerated()), id: \.element.id) { index, account in
                accountChoice(account.inboxAccessibilityName, id: account.id, digit: index + 1)
            }
            Divider()
            Button("Manage accounts…") { MailCommand.accounts.run(in: model) }
        } label: {
            line(label, active: true) {
                HStack(spacing: 2) {
                    if let account, let mark = MailAccount.inboxMarks(model.accounts)[account.id] {
                        Text(verbatim: mark).font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(account.color).frame(width: 22, height: 22)
                            .background(account.color.opacity(0.13), in: Circle())
                    } else if rail || account != nil {
                        symbol("person.crop.circle")
                    } else {
                        Emblem().frame(width: 22, height: 22).accessibilityHidden(true)
                    }
                    if rail {
                        Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold))
                            .foregroundStyle(MailColor.muted)
                    }
                }
                .fixedSize()
            } trailing: {
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: 10, weight: .medium)).foregroundStyle(MailColor.muted)
            }
            .accessibilityElement(children: .combine)
        }
        .menuStyle(.button).menuIndicator(.hidden).buttonStyle(SidebarButton())
        .disabled(!model.canChooseAccount)
        .help(Text(verbatim: "Switch account  ⌘0–\(lastShortcut)\n\(current)"))
        .accessibilityLabel("Switch account")
        .accessibilityValue(Text(verbatim: current))
        .accessibilityIdentifier("sidebar.accounts")
    }

    // The menu bar owns the keyboard shortcuts. Keep full addresses here even when labels are compact.
    private func accountChoice(_ name: String, id: String?, digit: Int) -> some View {
        Toggle(isOn: Binding(get: { model.sidebarAccountId == id }, set: { chosen in
            guard chosen else { return }
            endSearchEditing()
            model.chooseAccount(id)
        })) {
            Text(verbatim: name)
        }
        .accessibilityIdentifier("sidebar.account.\(digit)")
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
        let blocked = model.outbox.contains { $0.state == "failed" || $0.state == "uncertain" }
        return row(MailCommand.outbox.spec.0, icon: MailCommand.outbox.spec.1,
                   count: model.outbox.isEmpty ? nil : String(model.outbox.count), attention: blocked) {
            MailCommand.outbox.run(in: model)
        }
        .accessibilityIdentifier("sidebar.outbox")
    }

    // The overview holds the first 100 drafts, so a longer list has no exact total.
    private var draftCount: String? {
        model.drafts.isEmpty ? nil : String(model.drafts.count) + (model.moreDrafts ? "+" : "")
    }

    private func isCurrent(_ view: MailView) -> Bool {
        guard !model.inDrafts, model.query.isEmpty else { return false }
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
        if model.folder == view && model.query.isEmpty && !model.dueOnly {
            model.readerPresented = false
        } else {
            model.navigate(view, account: model.accountId)
        }
    }

    // MARK: Saved searches

    private var savedMenu: some View {
        let names = model.savedSearches.keys.sorted()
        let current = names.first { isSavedSearch(model.savedSearches[$0] ?? "") }
        return Menu {
            ForEach(names, id: \.self) { name in
                let filter = model.savedSearches[name] ?? ""
                Toggle(isOn: Binding(get: { isSavedSearch(filter) }, set: { if $0 { openSavedSearch(filter) } })) {
                    Text(verbatim: name)
                }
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

    private func isSavedSearch(_ filter: String) -> Bool {
        !model.inDrafts && !filter.isEmpty && model.folder == .all && model.query == filter
    }

    private func openSavedSearch(_ filter: String) {
        endSearchEditing()
        if model.sheet == .drafts { model.sheet = nil }
        model.navigate(.all, account: model.accountId, search: filter)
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
            ForEach(model.savedSearches.keys.sorted(), id: \.self) { name in
                let filter = model.savedSearches[name] ?? ""
                row(name, icon: isLabel(filter) ? "tag" : "bookmark", selected: isSavedSearch(filter), help: filter) {
                    openSavedSearch(filter)
                }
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
