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

    var body: some View {
        VStack(spacing: 2) {
            if searchOpen || !model.query.isEmpty {
                searchField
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
            if model.accounts.count > 1 { accountMenu }
        }
        .padding(.horizontal, 3)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .padding(.horizontal, MobileInboxMetrics.margin)
    }

    private var accountMenu: some View {
        Menu {
            Picker("Accounts", selection: Binding(
                get: { model.accountId },
                set: { id in
                    guard id != model.accountId else { return }
                    search = false
                    searchOpen = false
                    model.navigate(model.folder, account: id)
                }
            )) {
                Text("All accounts").tag(String?.none)
                ForEach(model.accounts) { account in
                    Text(verbatim: model.mailboxName(account)).tag(Optional(account.id))
                }
            }.pickerStyle(.inline)
        } label: {
            AccountBadge(account: model.selectedAccount).touchTarget()
        }
        .buttonStyle(.plain)
        .contentShape(.hoverEffect, Circle())
        .hoverEffect(.highlight)
        .accessibilityLabel("Switch account")
        .accessibilityValue(model.searchScope)
        .accessibilityIdentifier("mail.account")
    }

    private var searchField: some View {
        // Keep the same field and focus when the type size changes mid-search.
        let layout = textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 2))
            : AnyLayout(HStackLayout(spacing: 10))
        return layout {
            HStack(spacing: 9) {
                SearchFilterIcon { search = true }
                TextField("Search " + model.searchScope, text: Binding(get: { model.query }, set: { model.search($0) }))
                    .textFieldStyle(.plain).focused($search)
                    .accessibilityIdentifier("mail.search")
                    .autocorrectionDisabled().textInputAutocapitalization(.never).submitLabel(.search)
                    .onSubmit { search = false }
                if !model.query.isEmpty && model.accountId != nil {
                    Button { model.sheet = .saved } label: { Image(systemName: "bookmark").touchTarget() }
                        .buttonStyle(.plain).accessibilityLabel("Save search")
                }
            }
            .padding(.leading, 14).padding(.trailing, 3).frame(minHeight: 50)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            Button("Cancel") { editingSender = false; model.search(""); search = false; searchOpen = false }
                .buttonStyle(.plain).touchTarget().fixedSize()
        }
        .padding(.horizontal, MobileInboxMetrics.margin)
    }
}

private struct MobileInboxTitle: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var textSize

    /// With one account there is no account menu, so its name appears here.
    private var scope: String {
        let name = model.accounts.count == 1 ? model.accounts[0].shortName : model.searchScope
        return model.isSample && !model.isDemo ? name + " · Sample mail" : name
    }

    var body: some View {
        let layout = textSize.isAccessibilitySize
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
                    model.navigate(filtered ? .inbox : .unreadInbox, account: model.accountId)
                } label: {
                    Image(systemName: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                        .foregroundStyle(filtered ? MailColor.accent : MailColor.ink).touchTarget()
                }
                .buttonStyle(.plain).hoverEffect(.highlight)
                .accessibilityLabel(filtered ? "Show all inbox mail" : "Show unread mail")
                .accessibilityIdentifier("mail.unread")
            }
            if !model.outbox.isEmpty {
                Button { model.sheet = .outbox } label: {
                    Label("\(model.outbox.count)", systemImage: "tray.and.arrow.up")
                        .font(.subheadline.monospacedDigit()).touchTarget()
                }
                .buttonStyle(.plain).fixedSize()
                .accessibilityLabel("Outbox, \(model.outbox.count)")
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
                if model.accountId != nil { Button("Saved searches") { model.sheet = .saved } }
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
