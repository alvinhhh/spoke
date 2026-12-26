#if os(macOS)
import SwiftUI

/// The parent supplies the background, the title bar strip and the trailing edge.
struct MailboxSidebar: View {
    @Environment(\.inboxCounts) private var counts
    @Environment(Workspace.self) private var model
    var rail = false

    // Rows stay useful for a few accounts. Beyond that a menu keeps Inbox near the top.
    private static let visibleAccounts = 4
    private static let groups: [[Place]] = [
        [.mail(.inbox), .mail(.starred), .mail(.snoozed), .mail(.reminders)],
        [.drafts, .outbox, .mail(.sent)],
        [.mail(.archive), .mail(.all), .mail(.trash)]
    ]

    private enum Place: Hashable {
        case mail(MailView), drafts, outbox
    }

    private var ready: Bool {
        model.connected && model.editor == nil && model.sheet == nil && model.failure == nil
    }

    var body: some View {
        VStack(spacing: 0) {
            row(MailCommand.compose.spec.0, icon: MailCommand.compose.spec.1, hint: "C", help: "New message  C") {
                MailCommand.compose.run(in: model)
            }
            .accessibilityIdentifier("sidebar.compose")
            .background(MailColor.paper, in: RoundedRectangle(cornerRadius: 6))
            .overlay {
                RoundedRectangle(cornerRadius: 6).strokeBorder(MailColor.line, lineWidth: 1).allowsHitTesting(false)
            }
            .padding(.bottom, 12)

            // Draw an edge above Settings only when mailboxes can scroll beneath it.
            ViewThatFits(in: .vertical) {
                destinations
                ScrollView { destinations }
                    .overlay(alignment: .bottom) {
                        Rectangle().fill(MailColor.line).frame(height: 1).allowsHitTesting(false)
                    }
            }
            .frame(maxHeight: .infinity, alignment: .top)

            row(MailCommand.settings.spec.0, icon: MailCommand.settings.spec.1, hint: "⌘,") {
                MailCommand.settings.run(in: model)
            }
            .accessibilityIdentifier("sidebar.settings")
            .padding(.vertical, 8)
        }
        .padding(.horizontal, 8)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .disabled(!ready)
        .opacity(model.editor == nil ? 1 : 0.5)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Mailboxes")
    }

    private var destinations: some View {
        VStack(alignment: .leading, spacing: 12) {
            if model.accounts.count > 1 || model.selectedAccount != nil {
                accounts
            }
            ForEach(Self.groups, id: \.self) { group in
                VStack(spacing: 0) {
                    ForEach(group, id: \.self) { place($0) }
                }
            }
            if !model.savedSearches.isEmpty {
                if rail { savedMenu } else { saved }
            }
        }
        .padding(.bottom, 8)
    }

    // MARK: Accounts

    @ViewBuilder private var accounts: some View {
        let names = MailAccount.inboxLabels(model.accounts)
        let marks = MailAccount.inboxMarks(model.accounts)
        if model.accounts.count > Self.visibleAccounts {
            let current = model.selectedAccount?.inboxAccessibilityName ?? "All accounts"
            Menu {
                AccountChoices(model: model)
            } label: {
                line(model.selectedAccount.map { names[$0.id] ?? $0.shortName } ?? "All accounts") {
                    if let account = model.selectedAccount { mark(account, marks: marks, included: true) }
                    else { symbol("square.stack") }
                } trailing: {
                    Image(systemName: "chevron.up.chevron.down")
                        .font(.system(size: 9, weight: .semibold)).foregroundStyle(MailColor.secondary)
                }
            }
            .menuStyle(.button).menuIndicator(.hidden).buttonStyle(SidebarButton())
            .disabled(!model.canChooseAccount)
            .help(Text(verbatim: "Switch account  ⌘0–9\n\(current)"))
            .accessibilityLabel("Switch account")
            .accessibilityValue(Text(verbatim: current))
            .accessibilityIdentifier("sidebar.accounts")
        } else {
            VStack(spacing: 0) {
                account("All accounts", spoken: "All accounts", id: nil, digit: 0) {
                    symbol("square.stack", active: model.accountId == nil)
                }
                ForEach(Array(model.accounts.enumerated()), id: \.element.id) { offset, item in
                    account(names[item.id] ?? item.shortName, spoken: item.inboxAccessibilityName,
                            id: item.id, digit: offset + 1) {
                        mark(item, marks: marks, included: model.accountId == nil || model.accountId == item.id)
                    }
                }
            }
        }
    }

    // Selection uses the same weight as the active mailbox.
    private func account<Mark: View>(_ name: String, spoken: String, id: String?, digit: Int,
                                     @ViewBuilder mark: () -> Mark) -> some View {
        let selected = model.accountId == id
        return Button {
            endSearchEditing()
            model.chooseAccount(id)
        } label: {
            line(name, active: selected, mark: mark) { key("⌘\(digit)") }
        }
        .buttonStyle(SidebarButton(selected: rail && selected))
        .disabled(!model.canChooseAccount)
        .help(Text(verbatim: "\(spoken)  ⌘\(digit)"))
        .accessibilityLabel(Text(verbatim: spoken))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("sidebar.account.\(digit)")
    }

    /// Match the inbox initials, including its numeric fallback for shared initials.
    @ViewBuilder private func mark(_ account: MailAccount, marks: [String: String], included: Bool) -> some View {
        if let mark = marks[account.id] {
            let color = account.color
            Text(verbatim: mark).font(.system(size: 11, weight: .semibold).monospacedDigit())
                .foregroundStyle(included ? color : MailColor.secondary)
                .accessibilityHidden(true)
        } else {
            symbol("person.crop.circle", active: included)
        }
    }

    // MARK: Mailboxes

    @ViewBuilder private func place(_ place: Place) -> some View {
        switch place {
        case .mail(let view):
            row(view.title, icon: view.icon, selected: isCurrent(view), count: counts?.label(in: view)) { open(view) }
                .accessibilityIdentifier("sidebar." + view.rawValue)
        case .drafts:
            row(MailCommand.drafts.spec.0, icon: MailCommand.drafts.spec.1, count: draftCount) {
                MailCommand.drafts.run(in: model)
            }
            .accessibilityIdentifier("sidebar.drafts")
        case .outbox:
            let blocked = model.outbox.contains { $0.state == "failed" || $0.state == "uncertain" }
            row(MailCommand.outbox.spec.0, icon: MailCommand.outbox.spec.1,
                count: model.outbox.isEmpty ? nil : String(model.outbox.count), attention: blocked) {
                MailCommand.outbox.run(in: model)
            }
            .accessibilityIdentifier("sidebar.outbox")
        }
    }

    // The overview holds the first 100 drafts, so a longer list has no exact total.
    private var draftCount: String? {
        model.drafts.isEmpty ? nil : String(model.drafts.count) + (model.moreDrafts ? "+" : "")
    }

    private func isCurrent(_ view: MailView) -> Bool {
        guard model.query.isEmpty else { return false }
        if view == .inbox {
            // The filters above the list belong to Inbox.
            return [.inbox, .important, .needsReply, .waiting, .newsletters].contains(model.folder)
        }
        return model.folder == view
    }

    private func open(_ view: MailView) {
        endSearchEditing()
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
        !filter.isEmpty && model.folder == .all && model.query == filter
    }

    private func openSavedSearch(_ filter: String) {
        endSearchEditing()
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

    // A click here leaves the search field focused, and J and K would keep typing into it.
    private func endSearchEditing() {
        guard let window = NSApp.keyWindow, window.firstResponder is NSText else { return }
        window.makeFirstResponder(nil)
    }

    // MARK: Rows

    private func row(_ title: String, icon: String, selected: Bool = false, hint: String? = nil,
                     count: String? = nil, attention: Bool = false, help: String? = nil,
                     action: @escaping () -> Void) -> some View {
        let value = (count ?? "") + (attention ? ", needs attention" : "")
        let detail = hint ?? value
        return Button(action: action) {
            line(title, active: selected) {
                symbol(icon, active: selected)
                    .overlay(alignment: .topTrailing) {
                        if rail && attention {
                            Circle().fill(MailColor.focus).frame(width: 5, height: 5).offset(x: 3, y: -2)
                        }
                    }
            } trailing: {
                if let hint { key(hint) }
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
        .help(Text(verbatim: help ?? (detail.isEmpty ? title : "\(title)  \(detail)")))
        .accessibilityLabel(Text(verbatim: title))
        .accessibilityValue(Text(verbatim: value))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func line<Mark: View, Trailing: View>(_ title: String, active: Bool = false,
                                                  @ViewBuilder mark: () -> Mark,
                                                  @ViewBuilder trailing: () -> Trailing) -> some View {
        HStack(spacing: 8) {
            mark().frame(width: 18)
            if !rail {
                Text(verbatim: title).font(.system(size: 13, weight: active ? .medium : .regular))
                    .foregroundStyle(active ? MailColor.ink : MailColor.read)
                    .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 0)
                trailing()
            }
        }
        .padding(.leading, rail ? 0 : 6).padding(.trailing, rail ? 0 : 8)
        .frame(maxWidth: .infinity, minHeight: 28, maxHeight: 28)
    }

    private func symbol(_ name: String, active: Bool = false) -> some View {
        Image(systemName: name).font(.system(size: 13))
            .foregroundStyle(active ? MailColor.ink : MailColor.secondary)
    }

    private func key(_ text: String) -> some View {
        Text(verbatim: text).font(.system(size: 11, design: .monospaced))
            .foregroundStyle(MailColor.secondary).accessibilityHidden(true)
    }
}

private struct SidebarButton: ButtonStyle {
    var selected = false

    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed, selected: selected)
    }

    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed, selected: Bool
        @Environment(\.isEnabled) private var enabled
        @Environment(\.colorSchemeContrast) private var contrast
        @State private var hovered = false

        // Tint whatever background the window supplies, in either appearance.
        private var shade: Double {
            let base = selected ? 0.08 : hovered && enabled ? 0.045 : 0
            return (base + (pressed ? 0.04 : 0)) * (contrast == .increased ? 1.75 : 1)
        }

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 6, style: .continuous)
            label.background(Color.primary.opacity(shade), in: shape)
                .contentShape(shape)
                .onHover { hovered = $0 }
        }
    }
}
#endif
