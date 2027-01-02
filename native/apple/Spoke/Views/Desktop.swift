#if os(macOS)
import SwiftUI

#if SPOKE_TEST_HOST
// Offscreen windows have no accessibility tree. Report the rendered hit areas to the mouse tests.
extension EnvironmentValues {
    @Entry var sheetControlBounds: (@MainActor @Sendable ([String: CGRect]) -> Void)?
}

struct DesktopControlBounds: PreferenceKey {
    static let defaultValue: [String: CGRect] = [:]
    static func reduce(value: inout [String: CGRect], nextValue: () -> [String: CGRect]) {
        value.merge(nextValue()) { _, new in new }
    }
}
#endif

extension View {
    func desktopIdentifier(_ id: String) -> some View {
        accessibilityIdentifier(id)
            #if SPOKE_TEST_HOST
            .background {
                GeometryReader { proxy in
                    Color.clear.preference(key: DesktopControlBounds.self, value: [id: proxy.frame(in: .named("contentWindow"))])
                }
            }
            #endif
    }
}

/// Only the Mailbox menu installs the account key equivalents.
struct AccountChoices: View {
    let model: Workspace
    var shortcuts = false
    var body: some View {
        choice("All accounts", id: nil, digit: 0)
        Divider()
        ForEach(Array(model.accounts.enumerated()), id: \.element.id) { offset, account in
            choice(model.mailboxName(account), id: account.id, digit: offset + 1)
        }
        Divider()
        Button("Manage accounts…") { MailCommand.accounts.run(in: model) }
            .disabled(!model.canChooseAccount)
    }

    private func choice(_ name: String, id: String?, digit: Int) -> some View {
        let key = shortcuts && digit < 10 ? KeyboardShortcut(KeyEquivalent(Character(String(digit)))) : nil
        return Toggle(isOn: Binding(get: { model.sidebarAccountId == id },
                                    set: { if $0 { model.chooseAccount(id) } })) {
            Text(verbatim: name)
        }
        .keyboardShortcut(key)
        .disabled(!model.canChooseAccount)
    }
}

struct MessageNavigation: View {
    @Environment(Workspace.self) private var model
    let row: MailRow

    var body: some View {
        if let index = model.rows.firstIndex(where: { $0.id == row.id }) {
            HStack(spacing: 2) {
                Text("\(index + 1) of \(model.rows.count)\(model.more ? "+" : "")")
                    .font(.system(size: 12).monospacedDigit()).fixedSize().padding(.trailing, 5)
                arrow("Previous  K", "chevron.up", -1).disabled(index == 0)
                arrow("Next  J", "chevron.down", 1).disabled(index + 1 >= model.rows.count && !model.more)
            }
            .foregroundStyle(MailColor.secondary)
            .disabled(model.selecting || !model.marked.isEmpty)
        }
    }

    private func arrow(_ name: String, _ symbol: String, _ delta: Int) -> some View {
        Button { model.step(delta) } label: {
            Image(systemName: symbol).font(.system(size: 12, weight: .medium))
                .frame(width: 27, height: 27).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(name).help(name)
    }
}

private struct ContactSidebarKey: FocusedValueKey {
    typealias Value = Binding<Bool>
}

extension FocusedValues {
    var contactSidebar: Binding<Bool>? {
        get { self[ContactSidebarKey.self] }
        set { self[ContactSidebarKey.self] = newValue }
    }
}

struct DesktopColumns: Equatable {
    static let bar: CGFloat = 58
    static let sideBySide: CGFloat = 728
    private static let mailboxMinimum: CGFloat = 184
    private static let contactMinimum: CGFloat = 230
    private static let railWidth: CGFloat = 52
    private static let previewMinimum: CGFloat = 352
    private static let readerAndDivider: CGFloat = 440 + 8

    static func narrowReply(width: CGFloat, mailboxes: Bool) -> Bool {
        // Keep the recipient, reply controls and an earlier excerpt readable together.
        width < (mailboxes ? mailboxMinimum : 0) + 620 + contactMinimum
    }

    static func narrowSplit(width: CGFloat, mailboxes: Bool, split: Bool) -> Bool {
        // The compact rail can leave room for both a preview and the contact.
        let minimum = mailboxes ? railWidth + previewMinimum + readerAndDivider : sideBySide
        return split && width < minimum + contactMinimum
    }
    let left, center, right: CGFloat
    let rail: Bool

    var navigationInset: CGFloat { max(10, 78 - left) }

    var listWidths: (minimum: CGFloat, ideal: CGFloat, maximum: CGFloat) {
        let minimum = min(rail ? Self.previewMinimum : 308, center - Self.readerAndDivider)
        let maximum = min(414, max(minimum, center - (rail ? 488 : 548)))
        return (minimum, min(rail ? 368 : 336, maximum), maximum)
    }

    init(width: CGFloat, mailboxes: Bool, contact: Bool, split: Bool = false) {
        let full = min(220, max(Self.mailboxMinimum, floor(width * (split ? 0.137 : 0.155))))
        right = contact ? min(292, max(Self.contactMinimum, floor(width * (split ? 0.17 : 0.2)))) : 0
        // Keep labels if the preview fits, or if the reader must stack anyway.
        let available = width - right
        rail = split && mailboxes && available - full < Self.previewMinimum + Self.readerAndDivider
            && available - Self.railWidth >= Self.sideBySide
        left = mailboxes ? (rail ? Self.railWidth : full) : 0
        center = max(0, available - left)
    }
}

/// The Settings sheet can take keyboard focus away from the inbox.
/// Both views must still edit the preference for the same layout.
struct ContactVisibility: DynamicProperty {
    enum Layout { case standard, narrowSplit, narrowReply }

    @Environment(Workspace.self) private var model
    @AppStorage("showContactSidebar") private var standard = true
    @AppStorage("showContactInNarrowSplit") private var narrow = false

    @MainActor func binding(for layout: Layout) -> Binding<Bool> {
        switch layout {
        case .standard: return $standard
        case .narrowSplit: return $narrow
        case .narrowReply:
            @Bindable var model = model
            return $model.narrowReplyContact
        }
    }
}

// Sync can change the unread counts and the loaded selection without changing the
// message on screen. Keep those dependencies in the menus that display them.
private struct InboxViewMenu: View {
    @Environment(Workspace.self) private var model
    @Environment(\.inboxCounts) private var counts

    static let splits: [MailView] = [.inbox, .unreadInbox, .important, .needsReply, .waiting, .newsletters]

    var body: some View {
        let filtered = model.folder == .unreadInbox
        HStack(spacing: 4) {
            menu(title: filtered ? MailView.inbox.title : model.heading)
            if filtered || model.folder == .inbox {
                Button {
                    model.openFolder(filtered ? .inbox : .unreadInbox)
                } label: {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 5) {
                            if !filtered { Image(systemName: "line.3.horizontal.decrease") }
                            Text(filtered ? "Unread" : "Show unread")
                            if filtered { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)) }
                        }.fixedSize()
                        Image(systemName: filtered ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease.circle")
                            .font(.system(size: 14))
                    }
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(filtered ? MailColor.accent : MailColor.read)
                    .padding(.horizontal, 7).frame(minWidth: 28, minHeight: 28)
                    .background(filtered ? MailColor.wash : .clear, in: RoundedRectangle(cornerRadius: 7))
                    .contentShape(Rectangle())
                }
                .buttonStyle(QuietButton())
                .accessibilityLabel(filtered ? "Show all inbox mail" : "Show unread mail")
                .accessibilityAddTraits(filtered ? .isSelected : [])
                .desktopIdentifier("inbox.unread")
                .help(filtered ? "Show all inbox mail" : "Show unread mail")
            }
        }
    }

    private func menu(title: String) -> some View {
        Menu {
            ForEach(Self.splits) { folder in
                Button {
                    if model.folder != folder || !model.query.isEmpty || model.filteringSearch { model.openFolder(folder) }
                } label: {
                    let unread = counts?.label(in: folder).map { "  " + $0 } ?? ""
                    let title = folder.title + unread
                    if folder == model.folder { Label(title, systemImage: "checkmark") }
                    else { Text(title) }
                }
                .accessibilityIdentifier("mail.group." + folder.rawValue)
            }
        } label: {
            HStack(alignment: .center, spacing: 7) {
                Text(title).font(.system(size: 18, weight: .semibold))
                Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(MailColor.secondary)
            }
            .foregroundStyle(MailColor.ink).lineLimit(1).padding(.horizontal, 6).frame(height: 34)
            .contentShape(Rectangle())
        }
        .menuStyle(.button).menuIndicator(.hidden).buttonStyle(QuietButton())
        .accessibilityLabel("Inbox views, " + model.heading).help("Inbox views")
    }
}

private struct InboxSelectionButton: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        let active = model.selecting || !model.marked.isEmpty
        let label = active ? "Clear selection" : model.selectLoadedTitle
        Button {
            if active { model.clearMarks() } else { model.selectLoaded() }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: active ? "minus.square" : "square")
                Text(label)
            }
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(MailColor.read)
            .fixedSize().padding(.horizontal, 7).frame(height: 28)
        }
        .buttonStyle(QuietButton())
        .disabled(!active && !model.canSelectLoaded)
        .accessibilityLabel(label)
        .desktopIdentifier("inbox.selectAll")
        .help(active ? "Clear selection  Esc" : label + "  ⌘A")
    }
}

private struct InboxViewOptions: View {
    @Environment(Workspace.self) private var model
    @Binding var contact: Bool
    @Binding var mailboxes: Bool
    @Binding var compact: Bool
    @Binding var split: Bool
    @Binding var showShortcuts: Bool

    var body: some View {
        Menu {
            if model.selecting || !model.marked.isEmpty {
                Button("Clear selection") { model.clearMarks() }
            } else {
                Button("Select conversations") { model.selecting = true }.disabled(!model.canSelectLoaded)
            }
            Button(model.selectLoadedTitle) { model.selectLoaded() }.disabled(!model.canSelectLoaded)
            Button("Refresh") { model.reload(); model.refresh() }
            Button("Commands") { model.sheet = .commands }
            Divider()
            Toggle("Mailbox sidebar", isOn: $mailboxes)
            Toggle("Contact sidebar", isOn: $contact)
            Toggle("Compact rows", isOn: $compact)
            Toggle("Reading pane", isOn: $split)
            Toggle("Shortcut bar", isOn: $showShortcuts)
            Divider()
            Button("Settings…") { model.sheet = .options }
        } label: { Image(systemName: "ellipsis").frame(width: 26, height: 28) }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().tint(MailColor.secondary)
            .accessibilityLabel("View options")
    }
}

/// The list and the conversation occupy the same window. Keeping the list
/// mounted while reading preserves its scroll anchor and keyboard selection.
struct DesktopMail: View {
    @Environment(Workspace.self) private var model
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailShortcuts") private var showShortcuts = false
    @AppStorage("compactList") private var compact = false
    @AppStorage("showMailboxSidebar") private var mailboxes = true
    private var contacts = ContactVisibility()
    @State private var mailboxMenu = false
    @State private var readerWidth: CGFloat = 0
    @State private var stackedHeight: CGFloat = 0
    @State private var searchSession: UUID?
    @State private var choosingSearchAccount = false
    private var hasSearch: Bool { activatingSearch || !model.query.isEmpty || model.filteringSearch }
    private var activatingSearch: Bool { searchSession != nil }
    private var searching: Bool { activatingSearch && !editingSender }
    @State private var editingSender = false
    @State private var activity = OpenActivitySession()
    @State private var folderKeys = FolderKeyGuide()

    var body: some View {
        let drafts = model.sheet == .drafts
        let reading = !split && (model.drawsReader || model.readerEditor != nil) && model.selectedRow != nil
        let replying = model.editor?.replyThread != nil
        // The sender sheet can return focus to the window before its dismissal opens the editor.
        let composing = replying || model.pendingEditor != nil
        let detached = replying && model.readerEditor == nil
        GeometryReader { layout in
            // Preserve the user's wide layout when a smaller window needs the room for the message.
            let narrow = DesktopColumns.narrowSplit(width: layout.size.width, mailboxes: mailboxes, split: split)
            let needsRoom = detached && DesktopColumns.narrowReply(width: layout.size.width, mailboxes: mailboxes)
            let mode: ContactVisibility.Layout = needsRoom ? .narrowReply : (narrow ? .narrowSplit : .standard)
            let contact = contacts.binding(for: mode)
            // Switching mailboxes clears the rows before the first page arrives.
            // Keep the reader divider and contact column in place during that gap.
            let empty = model.rows.isEmpty && !model.showsPageProgress && model.selectedRow == nil && model.query.isEmpty
                && !activatingSearch && !replying && !model.selecting && model.marked.isEmpty
            let showReader = split && !empty
            let hideContact = empty && !activity.visible(in: model.openActivityScope(
                accountId: model.accountId, revision: activity.revision))
            let columns = DesktopColumns(width: layout.size.width, mailboxes: mailboxes,
                                         contact: contact.wrappedValue && !hideContact, split: split)
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    if mailboxes {
                        VStack(spacing: 0) {
                            if !columns.rail {
                                HStack(spacing: 3) {
                                    Spacer(minLength: 78)
                                    sidebarControls
                                }
                                .padding(.trailing, 9)
                                .frame(height: DesktopColumns.bar)
                            }
                            MailboxSidebar(rail: columns.rail)
                        }
                        .frame(width: columns.left)
                        .background(MailColor.sidebar)
                        .overlay(alignment: .trailing) { sidebarEdge }
                        .padding(.top, columns.rail ? DesktopColumns.bar : 0)
                        .disabled(composing)
                    }
                    VStack(spacing: 0) {
                        if !showReader || columns.center < DesktopColumns.sideBySide {
                            navigation(reading, columns: columns, contact: contact, empty: empty)
                                .disabled(composing)
                            if activatingSearch && !reading && !replying {
                                SearchRefinements(editingSender: $editingSender, onApply: activateSearch, onLeave: leaveSearch)
                                    .frame(maxWidth: .infinity, alignment: .trailing)
                                    .padding(.horizontal, 16)
                            }
                        }
                        // Keep the reader and its text view in one place in the
                        // hierarchy as the split panes change direction or close.
                        ZStack(alignment: .bottomTrailing) {
                            mailContent(reading, columns: columns, contact: contact, showReader: showReader)
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                            if reading || showReader {
                                let beside = showReader && columns.center >= DesktopColumns.sideBySide
                                let stacked = showReader && !beside
                                ReadingPane(stacked: stacked)
                                    .frame(width: beside ? min(columns.center, max(440, readerWidth)) : nil,
                                           height: stacked ? max(366, stackedHeight) : nil)
                                    .padding(.top, beside ? DesktopColumns.bar : 0)
                            }
                        }
                        .clipped()
                        if !drafts && !reading && !showReader {
                            MailNotice(belowList: true)
                        }
                    }
                    .frame(width: columns.center)
                    .disabled(detached || drafts)
                    .accessibilityHidden(detached || drafts)
                    .opacity(drafts ? 0 : 1)
                    .frame(width: drafts ? columns.center + columns.right : columns.center, alignment: .leading)
                    .overlay {
                        if drafts { draftMailbox(columns) }
                    }
                    .overlay(alignment: .trailing) {
                        if detached, let session = model.editor, let thread = session.replyThread {
                            // A resumed draft can belong to a different conversation.
                            let besideList = split && columns.center >= DesktopColumns.sideBySide
                                && !session.expandedReply && readerWidth >= 440
                                && model.selection?.accountId == session.account.id
                                && model.selection?.threadId == thread
                            ConversationReply(session: session, thread: thread, besideList: besideList,
                                              navigationInset: columns.navigationInset)
                                .id(session.id)
                                .frame(width: besideList ? min(readerWidth, columns.center) : columns.center)
                        }
                    }
                    .overlay(alignment: .bottom) {
                        if !drafts && (reading || showReader) {
                            // In split view keep the notice on the reader side of the divider.
                            let besideList = showReader && columns.center >= DesktopColumns.sideBySide && readerWidth >= 440
                            MailNotice().padding(.leading, besideList ? max(0, columns.center - readerWidth) : 0)
                        }
                    }
                    if contact.wrappedValue && !drafts {
                        ContactSidebar(activity: activity) { contact.wrappedValue = false }
                            .frame(width: columns.right)
                            .disabled(composing || hideContact)
                            .overlay(alignment: .leading) { if !hideContact { sidebarEdge } }
                            .opacity(hideContact ? 0 : 1)
                            .accessibilityHidden(hideContact)
                    }
                }
                if showShortcuts && !composing && !drafts && model.marked.isEmpty && !model.selecting {
                    shortcuts(reading)
                }
            }
            .frame(width: layout.size.width, height: layout.size.height)
            .focusedSceneValue(\.contactSidebar, contact)
            .onChange(of: mode, initial: true) { model.contactLayout = mode }
        }
        .background(MailColor.paper)
        .background(KeyMonitor(model: model, suspended: mailboxMenu || activatingSearch, guide: folderKeys))
        .overlay(alignment: .bottom) {
            FolderKeyBar(guide: folderKeys).allowsHitTesting(false)
        }
        .ignoresSafeArea(.container, edges: .top)
        .onChange(of: model.searchFocus) {
            if model.searchFocus {
                model.readerPresented = false
                activateSearch()
                model.searchFocus = false
            }
        }
        .onChange(of: drafts) { if drafts { leaveSearch() } }
        .onChange(of: model.accountId) { if !model.filteringSearch { leaveSearch() } }
        .onChange(of: model.folder) { leaveSearch() }
        .onChange(of: model.selection) { if model.selection == nil { model.readerPresented = false } }
        .onChange(of: split, initial: true) { old, value in
            if old != value && !value { model.readerPresented = model.readerEditor != nil }
            model.showsSplitReader = value
            if old != value && value { model.readerPresented = false }
        }
    }

    private var sidebarEdge: some View {
        Rectangle().fill(MailColor.line).frame(width: 0.5).allowsHitTesting(false)
    }

    private var mailboxToggle: some View {
        icon((mailboxes ? "Hide" : "Show") + " mailbox sidebar  ⌘B", "sidebar.left") { mailboxes.toggle() }
            .accessibilityIdentifier("sidebar.toggleMailboxes")
    }

    @ViewBuilder private var sidebarControls: some View {
        icon("Commands and keyboard shortcuts  ? / ⌘K", "command") { model.showingCommands = true }
        mailboxToggle
    }

    private func draftMailbox(_ columns: DesktopColumns) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 9) {
                if !mailboxes || columns.rail { sidebarControls }
                icon("Back  Esc", "chevron.left") { model.sheet = nil }
                    .keyboardShortcut(.escape, modifiers: [])
                    .accessibilityIdentifier("drafts.back")
                Text("Drafts").font(.system(size: 16, weight: .semibold))
                    .accessibilityAddTraits(.isHeader)
                Spacer()
                if !mailboxes || columns.rail {
                    accountButton(model.displayedAccount(model.sidebarAccountId).map(model.mailboxName) ?? "All accounts")
                        .desktopIdentifier("drafts.scope")
                        .frame(maxWidth: 170, alignment: .trailing)
                }
            }
            .padding(.leading, columns.navigationInset).padding(.trailing, 16)
            .frame(height: DesktopColumns.bar)
            DraftList()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            MailNotice(belowList: true)
        }
        .background(MailColor.paper)
    }

    @ViewBuilder private func mailContent(_ reading: Bool, columns: DesktopColumns, contact: Binding<Bool>, showReader: Bool) -> some View {
        let width = columns.center
        if showReader {
            if width >= DesktopColumns.sideBySide {
                let list = columns.listWidths
                HSplitView {
                    VStack(spacing: 0) {
                        listHeader(columns: columns, contact: contact)
                        if activatingSearch {
                            SearchRefinements(editingSender: $editingSender, onApply: activateSearch, onLeave: leaveSearch)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 16)
                        }
                        MailList()
                    }
                    .frame(minWidth: list.minimum, idealWidth: list.ideal, maxWidth: list.maximum)
                    .disabled(model.editor != nil)
                    .ignoresSafeArea(.container, edges: .top)
                    VStack(spacing: 0) {
                        HStack(spacing: 6) {
                            if let row = model.selectedRow {
                                MessageNavigation(row: row)
                                Spacer()
                                ReaderControls(row: row, besideList: true)
                            } else {
                                Spacer()
                            }
                            if !contact.wrappedValue { showContactButton(contact) }
                        }
                        .padding(.horizontal, 22).frame(height: DesktopColumns.bar)
                        .disabled(model.editor != nil)
                        Color.clear
                    }
                    .frame(minWidth: 440, maxWidth: .infinity, maxHeight: .infinity)
                    .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { readerWidth = $0 }
                    .ignoresSafeArea(.container, edges: .top)
                }
            } else {
                VSplitView {
                    // This pane has the full column width. Single-line rows leave
                    // room for the message even at the smallest window height.
                    DesktopInbox(model: model, compact: compact, covered: model.editor?.replyThread != nil)
                        .frame(minHeight: 105, idealHeight: 180)
                        .disabled(model.editor != nil)
                    Color.clear
                        .frame(maxWidth: .infinity, minHeight: 366, maxHeight: .infinity)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { stackedHeight = $0 }
                }
            }
        } else {
            DesktopInbox(model: model, compact: compact, covered: reading || model.editor?.replyThread != nil)
                .allowsHitTesting(!reading)
                .accessibilityHidden(reading)
        }
    }

    private func accountButton(_ title: String) -> some View {
        DesktopAccountButton {
            HStack(spacing: 5) {
                Text(verbatim: title).lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: 146, alignment: .leading)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
            }
            .font(.system(size: 12, weight: .medium)).foregroundStyle(MailColor.secondary)
            .frame(height: 28).padding(.horizontal, 5).contentShape(Rectangle())
        }
        .buttonStyle(QuietButton())
        .accessibilityValue(Text(verbatim: title))
        .help(Text(verbatim: "Switch account  ⌘0–9\n" + title))
    }

    private func mailboxPicker(includesAccounts: Bool) -> some View {
        Button { mailboxMenu.toggle() } label: {
            HStack(spacing: 7) {
                Text(model.heading).font(.system(size: 14, weight: .semibold))
                Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(MailColor.secondary)
            }.padding(.horizontal, 9).frame(height: 30).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).help("Mailboxes  ⇧⌘M").accessibilityLabel("Mailboxes, " + model.heading)
            .keyboardShortcut("m", modifiers: [.command, .shift])
            .popover(isPresented: $mailboxMenu, arrowEdge: .bottom) {
                Sidebar(isModal: true, includesAccounts: includesAccounts).frame(width: 240, height: 422)
            }
    }

    private func showContactButton(_ contact: Binding<Bool>) -> some View {
        icon("Show contact sidebar  ⌘.", "sidebar.right") { contact.wrappedValue = true }
            .accessibilityIdentifier("sidebar.toggleContact")
    }

    private func viewOptions(_ contact: Binding<Bool>) -> some View {
        InboxViewOptions(contact: contact, mailboxes: $mailboxes, compact: $compact,
                         split: $split, showShortcuts: $showShortcuts)
    }

    // Live inside the resizable list so its controls never drift over the message.
    private func listHeader(columns: DesktopColumns, contact: Binding<Bool>) -> some View {
        let needsLabel = columns.rail || !mailboxes || (hasSearch && model.accountId != model.sidebarAccountId)
        return VStack(alignment: .leading, spacing: 1) {
            HStack(spacing: 4) {
                if hasSearch {
                    searchField(wide: false, fillsPane: true)
                } else {
                    if columns.rail || !mailboxes { mailboxToggle }
                    if mailboxes && InboxViewMenu.splits.contains(model.folder) {
                        InboxViewMenu()
                    } else {
                        mailboxPicker(includesAccounts: !mailboxes)
                    }
                }
                InboxActivity()
                if !hasSearch {
                    Spacer(minLength: 0)
                    if !mailboxes {
                        icon("Compose  C", "square.and.pencil") { model.compose() }
                            .accessibilityIdentifier("compose")
                    }
                    icon("Search  /", "magnifyingglass") { MailCommand.search.run(in: model) }
                        .accessibilityIdentifier("mail.search")
                }
                viewOptions(contact)
            }
            .padding(.leading, max(columns.navigationInset, 16)).padding(.trailing, 12)
            if needsLabel {
                let title = model.mailboxHeading
                Text(verbatim: title).font(.system(size: 12)).foregroundStyle(MailColor.secondary)
                    .lineLimit(1).truncationMode(.middle).help(Text(verbatim: title))
                    .padding(.horizontal, 16)
                    .desktopIdentifier("mail.scope")
            }
        }
        .frame(height: DesktopColumns.bar)
    }

    private func navigation(_ reading: Bool, columns: DesktopColumns, contact: Binding<Bool>, empty: Bool) -> some View {
        // The rail moves both sidebar controls into the navigation bar.
        let controls: CGFloat = columns.rail ? 2 * (28 + 5) + columns.navigationInset - 10 : 0
        let width = columns.center - controls
        let inboxViews = mailboxes && !hasSearch && InboxViewMenu.splits.contains(model.folder)
        return HStack(spacing: 5) {
            if columns.rail { sidebarControls }
            if !mailboxes { mailboxToggle }
            if reading {
                Button {
                    if model.pendingEditor == nil { model.readerPresented = false }
                } label: {
                    HStack(spacing: 7) {
                        Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                        Text(model.heading).font(.system(size: 13, weight: .medium))
                    }.padding(.horizontal, 8).frame(height: 28).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton()).accessibilityLabel("Back to " + model.heading)
                .keyboardShortcut(model.editor == nil && model.pendingEditor == nil ? KeyboardShortcut(.escape, modifiers: []) : nil)
                .help("Back  Esc")
            } else if inboxViews && width >= 410 {
                InboxViewMenu().padding(.leading, min(22, max(10, floor(columns.center * 0.01) + 10)))
            } else {
                mailboxPicker(includesAccounts: false)
                if !mailboxes && !hasSearch && !model.accounts.isEmpty {
                    accountButton(model.mailboxHeading)
                        .fixedSize(horizontal: true, vertical: false)
                        .desktopIdentifier("mail.scope")
                }
            }
            InboxActivity().padding(.leading, 4)
            Spacer(minLength: 4)
            if reading, let row = model.selectedRow {
                MessageNavigation(row: row)
                separator
                ReaderControls(row: row)
            } else {
                if hasSearch, !split, width >= (mailboxes ? 660 : 810), let row = model.selectedRow {
                    MessageNavigation(row: row)
                    separator
                }
                if !hasSearch, !empty, width >= (mailboxes ? 720 : 900) {
                    InboxSelectionButton()
                }
                searchField(wide: width >= (mailboxes ? 578 : 735))
                if !mailboxes && model.folderBadges.outbox > 0 {
                    Button { model.openMailboxSheet(.outbox) } label: {
                        Label(String(model.folderBadges.outbox), systemImage: "tray.and.arrow.up")
                            .padding(.horizontal, 6).frame(height: 28)
                    }.buttonStyle(QuietButton()).help("Outbox")
                }
                viewOptions(contact)
                if !mailboxes {
                    separator
                    icon("Compose  C", "square.and.pencil") { model.compose() }
                        .accessibilityIdentifier("compose")
                }
            }
            if !contact.wrappedValue && !empty {
                separator
                showContactButton(contact)
            }
        }
        .padding(.leading, columns.navigationInset).padding(.trailing, 14)
        .frame(height: DesktopColumns.bar).background(MailColor.paper)
    }

    private var separator: some View {
        Rectangle().fill(MailColor.line).frame(width: 1, height: 16).padding(.horizontal, 4)
    }

    private func leaveSearch() {
        editingSender = false
        choosingSearchAccount = false
        searchSession = nil
        mailboxMenu = false
        model.editingSearch = false
    }

    private func activateSearch() {
        model.readerPresented = false
        model.editingSearch = true
        editingSender = false
        searchSession = UUID()
    }

    private var searchAccount: some View {
        let account = model.displayedAccount(model.accountId)
        let name = account?.inboxAccessibilityName ?? "All accounts"
        return DesktopAccountButton(searchMenu: $choosingSearchAccount) {
            HStack(spacing: 2) {
                if let account {
                    let mark = MailAccount.inboxMarks(model.accounts)[account.id] ?? account.email.prefix(1).uppercased()
                    DesktopAccountMark(account: account, mark: mark)
                } else {
                    Image(systemName: "person.2").font(.system(size: 12, weight: .medium))
                        .frame(width: 22, height: 22)
                }
                Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold))
            }
            .foregroundStyle(MailColor.secondary).fixedSize()
            .frame(height: 28).contentShape(Rectangle())
        }
        .buttonStyle(QuietButton())
        .accessibilityValue(Text(verbatim: name))
        .help(Text(verbatim: "Search in " + name))
        .desktopIdentifier("mail.search.account")
    }

    private func searchField(wide: Bool, fillsPane: Bool = false) -> some View {
        HStack(spacing: 7) {
            if hasSearch {
                SearchFilterIcon(onApply: activateSearch)
            }
            // An idle text field takes first responder from the inbox at launch.
            if let session = searchSession {
                DesktopSearchInput(
                    search: Binding(get: { model.query }, set: { model.search($0) }),
                    submit: leaveSearch, close: { model.escapeSearch(); leaveSearch() },
                    onBlur: { _ in
                        if session == searchSession && !editingSender && !choosingSearchAccount { leaveSearch() }
                    },
                    purpose: .query
                )
                // A committed filter starts a fresh editor after the sender field
                // resigns. Typing in Search keeps the same editor and selection.
                .id(session)
                .frame(minHeight: 24)
                .desktopIdentifier("mail.search.query")
            } else {
                Button { MailCommand.search.run(in: model) } label: {
                    HStack(spacing: 5) {
                        if model.query.isEmpty { Image(systemName: "magnifyingglass").font(.system(size: 12)).foregroundStyle(MailColor.secondary) }
                        Text(model.query.isEmpty ? (wide ? "Search mail" : "Search") : model.query)
                            .foregroundStyle(model.query.isEmpty ? MailColor.secondary : Color.primary)
                            .font(.system(size: 13)).lineLimit(1).truncationMode(.head)
                        if model.query.isEmpty && wide {
                            Spacer(minLength: 2)
                            Text("/").font(.system(size: 12)).foregroundStyle(MailColor.secondary)
                        }
                    }
                    .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
                    .contentShape(Rectangle())
                }.buttonStyle(QuietButton()).accessibilityIdentifier("mail.search")
                    .accessibilityLabel(model.query.isEmpty ? "Search" : "Edit search, " + model.query)
            }
            if hasSearch && !model.accounts.isEmpty { searchAccount }
            if !model.query.isEmpty || model.filteringSearch {
                if !model.query.isEmpty {
                    Button { model.sheet = .saved } label: { Image(systemName: "bookmark") }
                        .buttonStyle(.plain).accessibilityLabel("Save search")
                }
                Button { model.closeSearch(); leaveSearch() } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).foregroundStyle(MailColor.secondary).accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 11).frame(width: fillsPane ? nil : (hasSearch ? 272 : (wide ? 208 : 92)), height: 32)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 10))
        .overlay { RoundedRectangle(cornerRadius: 10).stroke(searching ? MailColor.focus : .clear, lineWidth: 1).allowsHitTesting(false) }
        .contentShape(Rectangle()).onTapGesture {
            if !activatingSearch { MailCommand.search.run(in: model) }
        }
        .onDisappear { if activatingSearch { leaveSearch() } }
    }

    private func icon(_ name: String, _ symbol: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Image(systemName: symbol).font(.system(size: 14, weight: .regular))
                .foregroundStyle(MailColor.secondary).frame(width: 28, height: 28).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(name).help(name)
    }

    private func shortcuts(_ reading: Bool) -> some View {
        HStack(spacing: 16) {
            Spacer(minLength: 0)
            if searching {
                hint("↩", "Results") { leaveSearch() }
                hint("Esc", model.searchEscapeTitle) { model.escapeSearch(); leaveSearch() }
            } else if model.rows.isEmpty && !model.query.isEmpty {
                hint("/", "Edit search") { activateSearch() }
                hint("Esc", model.searchEscapeTitle) { model.escapeSearch() }
            } else {
                if reading {
                    hint("Esc", "Back to list") { model.readerPresented = false }
                } else {
                    ViewThatFits(in: .horizontal) {
                        if !model.query.isEmpty {
                            HStack(spacing: 16) {
                                hint("J", "Next result") { model.step(1) }
                                hint("K", "Previous result") { model.step(-1) }
                            }.fixedSize()
                        }
                        HStack(spacing: 16) {
                            hint("J", "Next") { model.step(1) }
                            hint("K", "Previous") { model.step(-1) }
                        }
                    }
                    if !split {
                        hint("↩", "Open") { MailCommand.open.run(in: model) }
                            .disabled(!MailCommand.open.available(in: model))
                    }
                }
                if model.selectedRow != nil {
                    hint(MailCommand.reply.shortcut(in: model), MailCommand.reply.label(in: model)) {
                        MailCommand.reply.run(in: model)
                    }
                    .disabled(model.working || !MailCommand.reply.available(in: model))
                }
                if !reading && !split {
                    hint("E", "Done") { MailCommand.archive.run(in: model) }
                        .disabled(!MailCommand.archive.available(in: model))
                        .help("Done (Archive)  E")
                    hint("H", "Snooze") { MailCommand.snooze.run(in: model) }
                }
                hint("Z", "Undo") { MailCommand.undo.run(in: model) }
                    .disabled(!model.canUndo)
                if !reading && !model.query.isEmpty {
                    hint("Esc", model.searchEscapeTitle) { model.escapeSearch() }
                }
            }
            HStack(spacing: 16) {
                hint("⌘K", "Commands") { model.sheet = .commands }
                Button { showShortcuts = false } label: {
                    Image(systemName: "xmark").font(.system(size: 9, weight: .medium))
                        .foregroundStyle(MailColor.secondary).frame(width: 18, height: 18)
                }.buttonStyle(QuietButton()).help("Hide shortcut bar").accessibilityLabel("Hide shortcut bar")
            }.frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(.horizontal, 15).frame(height: 28)
        .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
    }

    private func hint(_ key: String, _ name: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                KeyCap(key)
                Text(name).font(.system(size: 11)).foregroundStyle(MailColor.secondary)
            }.padding(.horizontal, 2).frame(height: 23).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(name)
    }
}

/// SwiftUI opacity leaves the scroll view's buttons in the native accessibility tree.
/// Hide the host as a unit, keeping the same scroll view and row views for Back.
struct DesktopInbox: NSViewRepresentable {
    let model: Workspace
    let compact: Bool
    let covered: Bool
    @Environment(\.locale) private var locale

    struct Content: View {
        let model: Workspace
        let compact: Bool
        let locale: Locale

        var body: some View {
            ConversationTable(compact: compact).environment(model).environment(\.locale, locale)
        }
    }

    func makeNSView(context: Context) -> NSHostingView<Content> {
        let host = NSHostingView(rootView: Content(model: model, compact: compact, locale: locale))
        host.sizingOptions = []
        return host
    }

    func updateNSView(_ host: NSHostingView<Content>, context: Context) {
        let current = host.rootView
        if current.model !== model || current.compact != compact || current.locale != locale {
            host.rootView = Content(model: model, compact: compact, locale: locale)
        }
        guard host.isHidden != covered else { return }
        if covered, let focus = host.window?.firstResponder as? NSView, focus === host || focus.isDescendant(of: host) {
            host.window?.makeFirstResponder(nil)
        }
        host.isHidden = covered
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSHostingView<Content>, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions()
    }
}

private struct FolderKeyBar: View {
    let guide: FolderKeyGuide
    private static let primary: [MailCommand] = [.inbox, .done, .drafts, .sent]
    private static let other: [MailCommand] = [.all, .starred, .reminders, .outbox]

    var body: some View {
        if guide.visible {
            ViewThatFits(in: .horizontal) {
                row(Self.primary + Self.other)
                VStack(spacing: 6) {
                    row(Self.primary)
                    row(Self.other)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .frame(maxWidth: .infinity)
            .background(MailColor.paper)
            .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
            .accessibilityElement(children: .combine)
            .desktopIdentifier("shortcuts.folders")
        }
    }

    private func row(_ commands: [MailCommand]) -> some View {
        HStack(spacing: 15) {
            ForEach(commands) { command in
                let (label, _, keys) = command.spec
                let suffix = String(keys.suffix(1))
                let title = String(label.trimmingPrefix("Go to "))
                HStack(spacing: 5) {
                    CommandKey(suffix)
                    Text(title).font(.system(size: 12)).foregroundStyle(MailColor.read)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(title), \(suffix)")
            }
        }.fixedSize()
    }
}

struct KeyCap: View {
    let key: String
    init(_ key: String) { self.key = key }

    var body: some View {
        Text(key).font(.system(size: 11, weight: .medium, design: .monospaced))
            .foregroundStyle(MailColor.read).accessibilityHidden(true)
    }
}

struct QuietButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed)
    }
    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed: Bool
        @Environment(\.isEnabled) private var enabled
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @Environment(\.colorSchemeContrast) private var contrast
        @State private var hovered = false

        var body: some View {
            let active = enabled && (pressed || hovered)
            let shape = RoundedRectangle(cornerRadius: 6, style: .continuous)
            label
                .contentShape(Rectangle())
                .background {
                    shape.fill(MailColor.ink.opacity(!active ? 0 : pressed ? 0.14 : 0.075))
                        .overlay {
                            if active && contrast == .increased {
                                shape.strokeBorder(MailColor.ink.opacity(0.65), lineWidth: 1)
                            }
                        }
                        .animation(reduceMotion || pressed ? nil : .easeOut(duration: 0.10), value: active)
                        .allowsHitTesting(false)
                }
                .onHover { hovered = $0 }
                .onDisappear { hovered = false }
        }
    }
}
#endif
