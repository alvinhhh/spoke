#if os(iOS)
import SwiftUI

enum MobileInboxMetrics {
    static let margin: CGFloat = 16
    static let composeSize: CGFloat = 56
    /// Room above the bottom safe area for the compose button, its margin and a small gap.
    /// The list's last row and the notice both clear the button by this amount.
    static let composeClearance: CGFloat = margin + composeSize + 12
}

/// Search, mailboxes and accounts share one field. The mailbox title sits below it.
struct MobileInboxHeader: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize
    @FocusState.Binding var search: Bool
    @Binding var searchOpen: Bool
    @State private var editingSender = false
    @State private var showingAccounts = false

    var body: some View {
        VStack(spacing: 2) {
            if searchOpen || !model.query.isEmpty || model.filteringSearch {
                searchField
                if !model.isSample && !model.accounts.isEmpty {
                    let scope = model.mailboxHeading
                    Text(verbatim: scope).font(.footnote).foregroundStyle(MailColor.muted)
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, MobileInboxMetrics.margin)
                        .accessibilityLabel(Text(verbatim: "Search in " + scope))
                }
                if search || editingSender {
                    SearchRefinements(editingSender: $editingSender) { search = true }
                }
            } else {
                searchBar
                MobileInboxTitle()
            }
        }
        .foregroundStyle(MailColor.ink)
        .padding(.top, 6).padding(.bottom, 4)
    }

    private var searchBar: some View {
        HStack(spacing: 0) {
            Button { model.sheet = .folders } label: {
                Image(systemName: "line.3.horizontal").font(.body.weight(.medium)).touchTarget()
            }
            .buttonStyle(.plain).accessibilityLabel("Mailboxes")
            .contentShape(.hoverEffect, Circle())
            .hoverEffect(.highlight)
            Button { searchOpen = true; search = true } label: {
                Text("Search mail").foregroundStyle(MailColor.fieldHint).lineLimit(1)
                    .padding(.horizontal, 6)
                    .frame(maxWidth: .infinity, minHeight: 50, alignment: .leading)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("search")
            .contentShape(.hoverEffect, RoundedRectangle(cornerRadius: 12, style: .continuous))
            .hoverEffect(.highlight)
            if !model.accounts.isEmpty { accountButton(forSearch: false) }
        }
        .padding(.horizontal, 3)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, MobileInboxMetrics.margin)
    }

    private func accountButton(forSearch: Bool) -> some View {
        Button { showingAccounts = true } label: {
            AccountBadge(account: model.displayedAccount(model.accountId)).touchTarget()
        }
        .buttonStyle(.plain)
        .contentShape(.hoverEffect, Circle())
        .hoverEffect(.highlight)
        .disabled(forSearch && !model.canChooseSearchAccount)
        .accessibilityLabel(forSearch ? "Search in" : "Switch account")
        .accessibilityValue(Text(verbatim: MobileAccountName(model.displayedAccount(model.accountId), in: model).spoken))
        .accessibilityIdentifier(forSearch ? "mail.search.account" : "mail.account")
        .popover(isPresented: $showingAccounts, arrowEdge: .top) {
            MobileAccountChooser(forSearch: forSearch) { id in
                showingAccounts = false
                guard id != model.accountId else { return }
                if forSearch {
                    model.chooseSearchAccount(id)
                    return
                }
                search = false
                searchOpen = false
                model.navigate(model.folder, account: id)
            }
        }
    }

    private var searchField: some View {
        // Keep the same field and focus when the type size changes mid-search.
        let layout = textSize > .xxLarge
            ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 2))
            : AnyLayout(HStackLayout(spacing: 10))
        return layout {
            HStack(spacing: 9) {
                SearchFilterIcon { search = true }
                TextField(model.isSample ? "Search " + model.searchScope : "Search mail", text: Binding(get: { model.query }, set: { model.search($0) }))
                    .textFieldStyle(.plain).focused($search)
                    .accessibilityIdentifier("mail.search")
                    .autocorrectionDisabled().textInputAutocapitalization(.never).submitLabel(.search)
                    .onSubmit { search = false }
                if !model.accounts.isEmpty {
                    HStack(spacing: 0) {
                        if !model.query.isEmpty {
                            Button { model.sheet = .saved } label: { Image(systemName: "bookmark").touchTarget() }
                                .buttonStyle(.plain).accessibilityLabel("Save search")
                        }
                        accountButton(forSearch: true)
                    }
                }
            }
            .padding(.leading, 14).padding(.trailing, 3).frame(minHeight: 50)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            Button("Cancel") { editingSender = false; model.closeSearch(); search = false; searchOpen = false }
                .buttonStyle(.plain).touchTarget().fixedSize()
        }
        .padding(.horizontal, MobileInboxMetrics.margin)
    }
}

struct MobileAccountName {
    let title: String
    let address: String?
    let provider: String?
    var spoken: String { [title, address, provider].compactMap { $0 }.joined(separator: ", ") }

    @MainActor
    init(_ account: MailAccount?, in model: Workspace) {
        guard let account else {
            title = "All accounts"
            address = nil
            provider = nil
            return
        }
        let name = account.name.trimmingCharacters(in: .whitespacesAndNewlines)
        let email = account.email.trimmingCharacters(in: .whitespacesAndNewlines)
        let title: String
        if account.sample {
            title = model.mailboxName(account)
        } else {
            title = name.isEmpty || name.caseInsensitiveCompare(email) == .orderedSame ? email : name
        }
        self.title = title
        provider = account.pickerProvider(beside: title)
        address = email.isEmpty || title == email ? nil : email
    }
}

struct MobileAccountChooser: View {
    @Environment(\.dismiss) private var dismiss
    var forSearch = false
    let choose: (String?) -> Void

    var body: some View {
        AccountChooserLayout {
            ScrollView { MobileAccountChoices(forSearch: forSearch, choose: choose) }
                .scrollBounceBehavior(.basedOnSize)
        }
        .presentationBackground(MailColor.raised)
        .presentationCompactAdaptation(.popover)
        .accessibilityAction(.escape) { dismiss() }
    }
}

/// Ask for the content height at the available width before limiting the
/// scroll area. Long addresses can wrap differently even at the same text size.
private struct AccountChooserLayout: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = min(proposal.width ?? 320, 360)
        let height = subviews[0].sizeThatFits(.init(width: width, height: nil)).height
        return CGSize(width: width, height: min(height, proposal.height ?? 440, 440))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews[0].place(at: bounds.origin, anchor: .topLeading, proposal: .init(bounds.size))
    }
}

struct MobileAccountChoices: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize
    var forSearch = false
    let choose: (String?) -> Void

    var body: some View {
        VStack(spacing: 2) {
            if forSearch {
                Text("Search in").font(.subheadline.weight(.medium)).foregroundStyle(MailColor.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 10).padding(.vertical, 5).accessibilityAddTraits(.isHeader)
            }
            choice(nil)
            ForEach(model.accounts) { account in
                let renew = model.canRenewInbox(account)
                HStack(spacing: 2) {
                    choice(account, reconnect: renew)
                    if !account.sample && !renew {
                        Button { model.refresh(only: [account.id]) } label: {
                            Image(systemName: "arrow.clockwise").touchTarget()
                        }
                        .disabled(!model.canRefresh(account))
                        .accessibilityLabel(Text(verbatim: "Refresh \(account.email)"))
                    }
                }
                if renew {
                    Button { model.renewInbox(account) } label: {
                        Label("Sign in again", systemImage: "person.crop.circle.badge.checkmark")
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .padding(.horizontal, 10)
                    .accessibilityLabel(Text(verbatim: account.reconnectLabel))
                }
            }
        }
        .padding(8)
    }

    private func choice(_ account: MailAccount?, reconnect: Bool = false) -> some View {
        let selected = model.accountId == account?.id
        let name = MobileAccountName(account, in: model)
        let status = model.accountChoiceStatus(account)
        let stacked = textSize.isAccessibilitySize
        let layout = stacked
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 6))
            : AnyLayout(HStackLayout(spacing: 10))
        return Button { choose(account?.id) } label: {
            layout {
                AccountBadge(account: account)
                    .opacity(status.checking ? 0 : 1)
                    .overlay { if status.checking { ProgressView().controlSize(.small) } }
                AccountChoiceLabel(title: name.title, address: name.address, status: status,
                                   provider: name.provider, showsRecovery: reconnect)
                    .font(.subheadline.weight(.semibold))
            }
            .padding(.trailing, stacked ? 0 : 28)
            .overlay(alignment: stacked ? .topTrailing : .trailing) {
                if selected {
                    Image(systemName: "checkmark")
                        .font(.subheadline.bold())
                        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                        .foregroundStyle(MailColor.accent)
                        .accessibilityHidden(true)
                }
            }
            .padding(.vertical, 8).padding(.horizontal, 10)
            .background(selected ? MailColor.wash : Color.clear, in: RoundedRectangle(cornerRadius: 12))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: name.spoken))
        .accessibilityValue(Text(verbatim: status.spoken))
        .accessibilityAddTraits(selected ? .isSelected : [])
        .contextMenu {
            if let account, !account.sample {
                Button("Refresh", systemImage: "arrow.clockwise") { model.refresh(only: [account.id]) }
                    .disabled(!model.canRefresh(account))
            }
        }
        .accessibilityActions {
            if let account, model.canRefresh(account) {
                Button("Refresh") { model.refresh(only: [account.id]) }
            }
        }
    }
}

private struct MobileInboxTitle: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize

    private var scope: String {
        let name = model.mailboxHeading
        return model.isSample && !model.isDemo ? name + " · Sample mail" : name
    }

    var body: some View {
        let layout = textSize.isAccessibilitySize || !model.isSample
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
        HStack(spacing: 4) {
            layout {
                Text(model.heading).font(.title2.weight(.semibold)).lineLimit(1)
                    .layoutPriority(1).accessibilityAddTraits(.isHeader)
                Text(verbatim: scope).font(.footnote).foregroundStyle(MailColor.muted)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 0)
            InboxActivity()
            if (model.folder == .inbox || model.folder == .unreadInbox) && !model.selecting && model.marked.isEmpty {
                let filtered = model.folder == .unreadInbox
                Button {
                    model.openFolder(filtered ? .inbox : .unreadInbox)
                } label: {
                    Image(systemName: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                        .foregroundStyle(filtered ? MailColor.accent : MailColor.ink).touchTarget()
                }
                .buttonStyle(.plain).hoverEffect(.highlight)
                .accessibilityLabel(filtered ? "Show all inbox mail" : "Show unread mail")
                .accessibilityIdentifier("mail.unread")
            }
            if model.folderBadges.outbox > 0 {
                Button { model.openMailboxSheet(.outbox) } label: {
                    Label("\(model.folderBadges.outbox)", systemImage: "tray.and.arrow.up")
                        .font(.subheadline.monospacedDigit()).touchTarget()
                }
                .buttonStyle(.plain).fixedSize()
                .accessibilityLabel("Outbox, \(model.folderBadges.outbox)")
            }
            Menu {
                if model.selecting || !model.marked.isEmpty {
                    Button("Clear selection") { model.clearMarks() }
                } else {
                    Button("Select conversations") { model.selecting = true }.disabled(!model.canSelectLoaded)
                }
                Button(model.selectLoadedTitle) { model.selectLoaded() }.disabled(!model.canSelectLoaded)
                Button("Refresh") { model.reload(); model.refresh() }
                Menu("Message preview") { PreviewLengthPicker().pickerStyle(.inline) }
                Button("Commands") { model.sheet = .commands }
                Button("Saved searches") { model.sheet = .saved }
                Button("Settings") { model.sheet = .options }
            } label: { Image(systemName: "ellipsis").touchTarget() }
                .buttonStyle(.plain).accessibilityLabel("Inbox options")
                .contentShape(.hoverEffect, Circle())
                .hoverEffect(.highlight)
        }
        .padding(.leading, MobileInboxMetrics.margin + 2)
        // Centers More below the account badge.
        .padding(.trailing, MobileInboxMetrics.margin + 3)
    }
}

/// The selected account's initial, or a stack for all accounts. Its button supplies the name.
private struct AccountBadge: View {
    let account: MailAccount?
    @ScaledMetric(relativeTo: .footnote) private var scaled: CGFloat = 30

    var body: some View {
        let size = min(44, max(28, scaled))
        Group {
            if let account {
                Text(verbatim: account.shortName.prefix(1).uppercased())
                    .foregroundStyle(MailColor.paper)
                    .frame(width: size, height: size)
                    .background(account.color, in: Circle())
            } else {
                Image(systemName: "square.stack")
                    .foregroundStyle(MailColor.accent)
                    .frame(width: size, height: size)
                    .background(MailColor.wash, in: Circle())
            }
        }
        .font(.system(size: size * 0.45, weight: .semibold))
        .accessibilityHidden(true)
    }
}

/// Place over the bottom trailing corner of the list, inside the safe area.
struct MobileComposeButton: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        Button { model.compose() } label: {
            Image(systemName: "pencil").font(.system(size: 23, weight: .medium))
                .foregroundStyle(MailColor.accentInk)
                .frame(width: MobileInboxMetrics.composeSize, height: MobileInboxMetrics.composeSize)
                .background(MailColor.accent, in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(ComposePress())
        .contentShape(.hoverEffect, Circle())
        .hoverEffect(.lift)
        .shadow(color: .black.opacity(0.18), radius: 8, y: 3)
        .accessibilityLabel("Compose").accessibilityIdentifier("compose")
        .accessibilityShowsLargeContentViewer { Label("Compose", systemImage: "pencil") }
        .padding(.trailing, MobileInboxMetrics.margin)
        .padding(.bottom, MobileInboxMetrics.margin)
    }
}

private struct ComposePress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .overlay { Circle().fill(.black.opacity(configuration.isPressed ? 0.14 : 0)) }
    }
}
#endif
