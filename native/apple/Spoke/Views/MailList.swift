import SwiftUI

enum SwipeCommand: String, CaseIterable, Identifiable {
    case archive, read, star, snooze, trash
    var id: String { rawValue }
    var title: String {
        switch self {
        case .read: return "Read or unread"
        case .star: return "Add or remove star"
        default: return rawValue.capitalized
        }
    }
    func icon(_ row: MailRow) -> String {
        switch self {
        case .archive: return "archivebox"
        case .trash: return "trash"
        case .star: return row.starred ? "star.slash" : "star"
        case .snooze: return "clock"
        case .read: return row.unread ? "envelope.open" : "envelope"
        }
    }
    var color: Color {
        switch self {
        case .archive: return ComposerStyle.accentFill
        case .read: return .blue
        case .snooze: return .indigo
        case .star: return .orange
        case .trash: return .red
        }
    }
    @MainActor func run(_ row: MailRow, in model: Workspace) {
        switch self {
        case .archive: model.perform(.archive, label: "Archived", on: [row.id])
        case .trash: model.perform(.trash, label: "Moved to Trash", on: [row.id])
        case .star: model.perform(.star(!row.starred), label: row.starred ? "Star removed" : "Starred", on: [row.id])
        case .read: model.perform(.read(row.unread), label: row.unread ? "Marked read" : "Marked unread", on: [row.id])
        case .snooze: model.snoozeKeys = [row.id]; model.sheet = .snooze
        }
    }
}

private enum InboxRowInsets {
    #if os(iOS)
    static let defaultPreviewLines = 2
    #else
    static let defaultPreviewLines = 1
    #endif
    static let leading: CGFloat = 16
    static let trailing: CGFloat = 20
    static let selectionWidth: CGFloat = 44
    static let selectionSpacing: CGFloat = 6
    static let unreadWidth: CGFloat = 7
    static let unreadSpacing: CGFloat = 7

    static func senderInset(selecting: Bool) -> CGFloat {
        (selecting ? selectionWidth + selectionSpacing : leading) + unreadWidth + unreadSpacing
    }
}

#if os(iOS)
struct PreviewLengthPicker: View {
    @AppStorage("compactList") private var compact = false
    @AppStorage("previewLines") private var lines = InboxRowInsets.defaultPreviewLines

    var body: some View {
        Picker("Message preview", selection: Binding(
            get: { compact ? 0 : lines },
            set: { count in
                compact = count == 0
                if count > 0 { lines = count }
            }
        )) {
            Text("None").tag(0)
            Text("1 line").tag(1)
            Text("2 lines").tag(2)
        }
    }
}
#endif

/// Keep short, local reads from rebuilding the toolbar or flashing a spinner.
/// The inbox and the reader reserve their own space while a read is in flight.
struct MailProgress: View {
    @State private var visible = false

    var body: some View {
        Color.clear.frame(width: 16, height: 16)
            .overlay {
                if visible { ProgressView().controlSize(.small).accessibilityLabel("Loading mail") }
            }
            .task {
                do { try await Task.sleep(for: .milliseconds(180)) }
                catch { return }
                visible = true
            }
    }
}

struct InboxActivity: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        ZStack {
            if model.syncing || model.fetching { MailProgress() }
        }
        .frame(width: 16, height: 16)
    }
}

struct LoadOlderMail: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        Button("Load more") { model.loadMore() }.disabled(model.fetching)
    }
}

/// One stable list item for each heading and each conversation. A new
/// message at midnight cannot change the identity of the rows below it.
struct InboxEntry: Identifiable {
    enum ID: Hashable {
        case heading(MailKey)
        case conversation(MailKey)
    }
    let id: ID
    let index: Int

    static func items(_ rows: [MailRow], calendar: Calendar = .current, now: Date = Date()) -> [Self] {
        let groups = InboxDateGroup.group(rows, calendar: calendar, now: now)
        var items = [Self]()
        items.reserveCapacity(rows.count + groups.count)
        for group in groups {
            let first = group.rows.startIndex
            items.append(Self(id: .heading(rows[first].id), index: first))
            for i in group.rows.indices {
                items.append(Self(id: .conversation(rows[i].id), index: i))
            }
        }
        return items
    }
}

struct MailList: View {
    @Environment(Workspace.self) private var model
    @AppStorage("previewLines") private var previewLines = InboxRowInsets.defaultPreviewLines
    @AppStorage("compactList") private var compact = false
    @AppStorage("leadingAction") var leadingAction = SwipeCommand.read
    @AppStorage("trailingAction") var trailingAction = SwipeCommand.archive
    @FocusState private var search: Bool
    @State private var searchOpen = false
    @State private var now = Date()
    #if os(iOS)
    var showsReadingPane = false
    #endif

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            InboxHeader(search: $search, searchOpen: $searchOpen)
            #endif
            CoverageNotice()
            if model.rows.isEmpty && !model.fetching && !model.offline && !model.incomplete
                && model.folder == .inbox && model.query.isEmpty && !model.remoteLimited {
                ClearedInbox()
            } else if model.rows.isEmpty && !model.fetching {
                ContentUnavailableView {
                    Label(model.emptyListTitle, systemImage: model.query.isEmpty ? "tray" : "magnifyingglass")
                } description: {
                    if !model.query.isEmpty && !model.searchCoverageIncomplete {
                        Text("Check the filters or search all accounts.")
                    }
                }
            } else {
                conversations
            }
            if model.selecting || !model.marked.isEmpty { SelectionTools() }
            #if os(iOS)
            if !model.selecting && model.marked.isEmpty {
                InboxBar(search: $search, searchOpen: $searchOpen)
            }
            #endif
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ComposerStyle.surface)
        .followUpClock(model.rows, now: $now)
        #if os(iOS)
        .onChange(of: searchOpen, initial: true) { model.editingSearch = searchOpen }
        .onChange(of: model.accountId) { search = false; searchOpen = false }
        .onChange(of: model.folder) { search = false; searchOpen = false }
        .onChange(of: model.searchFocus, initial: true) {
            if model.searchFocus {
                searchOpen = true
                search = true
                model.searchFocus = false
            }
        }
        #endif
    }

    private var conversations: some View {
        ScrollViewReader { scroll in
            List {
                let page = model.rows
                // List can still draw a retiring cell while a newer query is
                // pending. Its contents belong to this page, not that query.
                let pageQuery = model.query
                #if os(iOS)
                // Rows show the time. Keep their day in view when scrolling or returning to a hit.
                ForEach(InboxDateGroup.group(page, now: now)) { group in
                    Section {
                        ForEach(group.rows.indices.map { InboxEntry(id: .conversation(page[$0].id), index: $0) }) { entry in
                            let row = page[entry.index]
                            entryView(entry, row: row, query: pageQuery)
                                .onGeometryChange(for: Bool.self) { proxy in
                                    let rect = proxy.frame(in: .named("mailList"))
                                    return (rect.minY <= 0 && rect.maxY > 0) || (entry.index == 0 && rect.minY >= 0)
                                } action: { atTop in
                                    if atTop { model.firstVisible = row.id }
                                }
                                .listRowInsets(EdgeInsets())
                                .listRowBackground(Color.clear)
                                .listRowSeparator(.hidden)
                        }
                    } header: {
                        if let first = group.rows.first {
                            InboxDay(row: first, first: group.rows.startIndex == 0, now: now)
                                .padding(.leading, InboxRowInsets.senderInset(selecting: model.selecting))
                                .padding(.trailing, InboxRowInsets.trailing)
                                .textCase(nil)
                                .listRowInsets(EdgeInsets())
                                .listRowBackground(MailColor.paper)
                        }
                    }
                }
                #else
                ForEach(InboxEntry.items(page, now: now)) { entry in
                    entryView(entry, row: page[entry.index], query: pageQuery)
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                }
                #endif
                if model.more {
                    LoadOlderMail()
                        .frame(minHeight: 44)
                }
            }
            .listStyle(.plain).scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            #if os(macOS)
            .contentMargins(.horizontal, 0, for: .scrollContent)
            .environment(\.splitInboxLabels, model.accountId == nil && model.accounts.count > 1
                         ? MailAccount.inboxMarks(model.accounts) : [:])
            .onChange(of: model.selection) {
                if let key = model.selection { scroll.scrollTo(InboxEntry.ID.conversation(key)) }
            }
            #endif
            #if SPOKE_BENCHMARK
            .onChange(of: model.benchmarkVictim) {
                if let key = model.benchmarkVictim { scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .center) }
            }
            #endif
            .onChange(of: model.query) { if let key = model.rows.first?.id { scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .top) } }
            #if os(iOS)
            .coordinateSpace(name: "mailList")
            .onChange(of: model.restoreScroll, initial: true) {
                if let key = model.restoreScroll {
                    scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .top)
                    model.restoreScroll = nil
                }
            }
            .refreshable {
                model.refresh()
                await model.waitForRefresh(cancelOnExit: false)
                if !Task.isCancelled { model.reload() }
            }
            .scrollDismissesKeyboard(.interactively)
            #endif
        }
    }

    @ViewBuilder
    private func entryView(_ entry: InboxEntry, row: MailRow, query: String) -> some View {
        switch entry.id {
        case .heading:
            InboxDay(row: row, first: entry.index == 0, now: now)
                #if os(iOS)
                .padding(.leading, InboxRowInsets.senderInset(selecting: model.selecting))
                .padding(.trailing, InboxRowInsets.trailing)
                #else
                .listRowInsets(EdgeInsets(top: 0, leading: 22, bottom: 0, trailing: 22))
                #endif
        case .conversation:
            messageRow(row)
                #if SPOKE_BENCHMARK
                .background {
                    let first = entry.index == 0
                    if first || model.benchmarkVictim == row.id { BenchmarkMarker(.row(row.id, query, first: first)) }
                }
                #endif
                #if os(macOS)
                .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                #endif
                .onAppear { model.reachedEnd(row.id) }
        }
    }

    private func messageRow(_ row: MailRow) -> some View {
        let checked = model.marked.contains(row.id)
        #if os(macOS)
        let account = model.accounts.first { $0.id == row.accountId }
        let selected = row.id == model.selection && !model.selecting
        #else
        let account = model.accountId != nil ? nil : model.accounts.first { $0.id == row.accountId }
        let selected = showsReadingPane && row.id == model.selection && !model.selecting
        #endif
        return HStack(alignment: .top, spacing: InboxRowInsets.selectionSpacing) {
            if model.selecting {
                Button { mark(row) } label: {
                    Image(systemName: checked ? "checkmark.circle.fill" : "circle").font(.title3)
                        #if os(iOS)
                        .frame(minWidth: InboxRowInsets.selectionWidth, minHeight: 56).contentShape(Rectangle())
                        #endif
                }.buttonStyle(.plain).accessibilityLabel(checked ? "Deselect" : "Select")
                #if os(iOS)
                .accessibilityHidden(true)
                #endif
            }
            Button {
                search = false
                if model.selecting { mark(row); return }
                #if os(macOS)
                if NSEvent.modifierFlags.contains(.command) { mark(row); return }
                model.open(row.id)
                #else
                model.selectConversation(row.id, besideList: showsReadingPane)
                #endif
            } label: {
                ConversationLabel(row: row, account: account, previewLines: compact ? 0 : previewLines,
                                  due: row.followUp?.isDue(at: now) == true)
                    .equatable()
                    #if os(iOS)
                    .padding(.leading, model.selecting ? 0 : InboxRowInsets.leading)
                    .padding(.trailing, InboxRowInsets.trailing)
                    .padding(.vertical, !compact && previewLines == 2 ? 7 : 10)
                    .frame(minHeight: compact || previewLines == 0 || row.preview.isEmpty ? 60 : 80)
                    #endif
                    .contentShape(Rectangle())
            }.buttonStyle(RowPress())
            .accessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
            .accessibilityAddTraits(checked || selected ? .isSelected : [])
        }
        #if os(macOS)
        .padding(.leading, 14).padding(.trailing, 16).padding(.vertical, compact ? 5 : 8)
        #endif
        .background((selected || checked) ? MailColor.selected : Color.clear)
        #if os(iOS)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MailColor.line).frame(height: 0.5)
                .padding(.leading, InboxRowInsets.senderInset(selecting: model.selecting))
                .padding(.trailing, InboxRowInsets.trailing)
                .allowsHitTesting(false)
        }
        #else
        .overlay(alignment: .leading) {
            if selected && !model.editingSearch { Rectangle().fill(MailColor.ink).frame(width: 3) }
        }
        #endif
        .contextMenu {
            Button(checked ? "Deselect" : "Select") {
                #if os(iOS)
                model.selecting = true
                #endif
                mark(row)
            }
            ForEach(SwipeCommand.allCases) { item in
                Button { item.run(row, in: model) } label: { Label(item.title, systemImage: item.icon(row)) }
            }
            Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
        }
        #if os(iOS)
        .swipeActions(edge: .leading) { swipe(leadingAction, row) }
        .swipeActions(edge: .trailing, allowsFullSwipe: trailingAction != .trash) { swipe(trailingAction, row) }
        #endif
    }

    private func mark(_ row: MailRow) {
        if !model.marked.insert(row.id).inserted { model.marked.remove(row.id) }
    }

    private func swipe(_ item: SwipeCommand, _ row: MailRow) -> some View {
        Button { item.run(row, in: model) } label: { Label(item.title, systemImage: item.icon(row)) }.tint(item.color)
    }
}

#if os(iOS)
private struct InboxHeader: View {
    @Environment(Workspace.self) private var model
    @FocusState.Binding var search: Bool
    @Binding var searchOpen: Bool

    var body: some View {
        HStack(spacing: 6) {
            if searchOpen || !model.query.isEmpty {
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
                }.padding(.leading, 12).frame(minHeight: 44)
                    .background(MailColor.field, in: RoundedRectangle(cornerRadius: 11))
                Button("Cancel") { model.search(""); search = false; searchOpen = false }.touchTarget().fixedSize()
            } else {
                Text(model.heading).font(.title2.weight(.semibold)).lineLimit(1)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                InboxActivity()
                Button { searchOpen = true; search = true } label: { Image(systemName: "magnifyingglass").touchTarget() }
                    .accessibilityLabel("Search").accessibilityIdentifier("search")
                Menu {
                    Button(model.selecting ? "Cancel selection" : "Select conversations") {
                        model.marked.removeAll()
                        model.selecting.toggle()
                    }
                    Button("Refresh") { model.reload(); model.refresh() }
                    Menu("Message preview") { PreviewLengthPicker().pickerStyle(.inline) }
                    Button("Commands") { model.sheet = .commands }
                    if model.accountId != nil { Button("Saved searches") { model.sheet = .saved } }
                    Button("Settings") { model.sheet = .options }
                } label: { Image(systemName: "ellipsis").touchTarget() }.accessibilityLabel("Inbox options")
            }
        }
        .foregroundStyle(.primary)
        .padding(.leading, 22).padding(.trailing, 13).padding(.vertical, 2)
    }
}

private struct InboxBar: View {
    @Environment(Workspace.self) private var model
    @FocusState.Binding var search: Bool
    @Binding var searchOpen: Bool

    var body: some View {
        HStack(spacing: 12) {
            Button { model.sheet = .folders } label: { Image(systemName: "tray.full").touchTarget() }
                .accessibilityLabel("Mailboxes")
            if !model.outbox.isEmpty {
                Button { model.sheet = .outbox } label: {
                    Label("\(model.outbox.count)", systemImage: "tray.and.arrow.up").touchTarget()
                }.accessibilityLabel("Outbox, \(model.outbox.count)")
            }
            Spacer()
            if model.accounts.count > 1 {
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
                            Text(verbatim: account.shortName).tag(Optional(account.id))
                        }
                    }.pickerStyle(.inline)
                } label: {
                    HStack(spacing: 5) {
                        if model.isSample && model.accountId == nil {
                            ViewThatFits(in: .horizontal) {
                                Text("All accounts · Sample").fixedSize()
                                Text("Sample inbox").lineLimit(1)
                            }
                        } else {
                            Text(verbatim: model.searchScope).lineLimit(1).truncationMode(.middle)
                        }
                        Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold))
                    }.font(.subheadline.weight(.medium)).frame(minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Switch account")
                .accessibilityValue(model.searchScope)
                .accessibilityIdentifier("mail.account")
            } else if let account = model.accounts.first {
                Text(account.shortName).font(.footnote).foregroundStyle(MailColor.secondary)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer()
            Button { model.compose() } label: { Image(systemName: "square.and.pencil").touchTarget() }
                .accessibilityLabel("Compose").accessibilityIdentifier("compose")
        }.padding(.horizontal, 14).frame(minHeight: 52)
            .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
            .font(.title3).foregroundStyle(.primary)
    }
}

#endif

#if os(macOS)
private struct SplitInboxLabelsKey: EnvironmentKey {
    static let defaultValue = [String: String]()
}

private extension EnvironmentValues {
    var splitInboxLabels: [String: String] {
        get { self[SplitInboxLabelsKey.self] }
        set { self[SplitInboxLabelsKey.self] = newValue }
    }
}
#endif

// Keep a currency and its amount on one line. Apply only to the displayed
// preview so the message, search offsets and spoken text stay unchanged.
enum PreviewTypography {
    private static let currency = try? NSRegularExpression(
        pattern: #"(?<![\p{L}\p{N}])([A-Z]{3}) (?=[0-9])"#
    )
    private static let codes = Set(Locale.Currency.isoCurrencies.map(\.identifier))

    static func groupedAmounts(_ text: String) -> String {
        guard let currency, text.utf8.contains(where: { (48...57).contains($0) }) else { return text }
        let source = text as NSString
        let matches = currency.matches(in: text, range: NSRange(location: 0, length: source.length))
        guard !matches.isEmpty else { return text }
        let result = NSMutableString(string: text)
        for match in matches where codes.contains(source.substring(with: match.range(at: 1))) {
            result.replaceCharacters(in: NSRange(location: NSMaxRange(match.range) - 1, length: 1), with: "\u{00a0}")
        }
        return result as String
    }
}

struct ConversationLabel: View, Equatable {
    // Keep action closures on the current row. Only skip unchanged label
    // content when a sync page updates a different conversation.
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.row == rhs.row && lhs.account == rhs.account && lhs.previewLines == rhs.previewLines && lhs.due == rhs.due
    }

    let row: MailRow
    let account: MailAccount?
    let previewLines: Int
    let due: Bool
    #if os(macOS)
    @Environment(\.splitInboxLabels) private var labels
    #endif
    @Environment(\.dynamicTypeSize) private var textSize

    init(row: MailRow, account: MailAccount?, previewLines: Int, due: Bool = false) {
        self.row = row
        self.account = account
        self.previewLines = previewLines
        self.due = due
    }

    private var large: Bool { textSize.isAccessibilitySize }
    private var showsLatest: Bool { row.searchMatch?.showsLatest(in: row) == true }

    // A search still explains its hit when previews are hidden. Neither the
    // row nor its accessibility label should add the unrequested message.
    var latestPreview: String? {
        #if os(iOS)
        guard previewLines > 0 else { return nil }
        #endif
        return showsLatest ? row.preview : nil
    }

    func spokenMatch(_ match: SearchMatch) -> String {
        latestPreview.map { "Latest message, \($0), \(match.spoken)" } ?? match.spoken
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: InboxRowInsets.unreadSpacing) {
            Circle().fill(row.unread ? MailColor.focus : .clear)
                .frame(width: InboxRowInsets.unreadWidth, height: InboxRowInsets.unreadWidth)
                .alignmentGuide(.firstTextBaseline) { d in d[.bottom] + 1.5 }
            #if os(iOS)
            mobileSummary
            #else
            identity
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(row.listName).font(.body.weight(row.unread ? .semibold : .regular))
                        .lineLimit(large ? nil : 1).truncationMode(.tail)
                    if row.count > 1 {
                        Text("\(row.count)").monospacedDigit().font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    }
                    Spacer(minLength: 3)
                    if !large { indicators.fixedSize() }
                }
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if row.hasDraft == true {
                        Text("Draft").font(.caption.weight(.semibold)).foregroundStyle(MailColor.read)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject)
                            .font(.system(size: 12.5, weight: row.unread ? .medium : .regular))
                            .lineLimit(large ? nil : 1)
                            .layoutPriority(1)
                        if previewLines == 1 && !large && row.searchMatch?.hasContext != true && !row.preview.isEmpty {
                            inlinePreview
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                if let match = row.searchMatch, match.hasContext {
                    matchPreview(match, font: .subheadline)
                } else if (large || previewLines > 1) && previewLines > 0 && !row.preview.isEmpty {
                    Text(verbatim: row.preview)
                        .lineLimit(min(2, previewLines))
                        .font(.subheadline).foregroundStyle(MailColor.secondary)
                }
                if large { HStack { Spacer(minLength: 0); indicators.fixedSize() } }
            }
            #endif
        }.frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityValue(accessibilityStatus)
    }

    private var accessibilityStatus: String {
        var values = [String]()
        if row.unread { values.append("Unread") }
        if row.starred { values.append("Starred") }
        if row.hasAttachments { values.append("Has attachments") }
        #if os(macOS)
        if let account { values.append(account.inboxAccessibilityName) }
        #endif
        return values.joined(separator: ", ")
    }

    private func matchPreview(_ match: SearchMatch, font: Font) -> some View {
        let context = match.context(latest: row.date)
        let compare = showsLatest
        var passage = AttributedString(match.text)
        // A status uses the context style so it doesn't read as message text.
        if match.field == .provider {
            passage.font = font.weight(.medium)
            passage.foregroundColor = MailColor.read
        }
        for range in match.ranges {
            if let hit = Range(range, in: passage) {
                passage[hit].font = font.weight(.semibold)
                passage[hit].foregroundColor = MailColor.ink
            }
        }
        var prefix = AttributedString(context)
        prefix.font = font.weight(.medium)
        prefix.foregroundColor = MailColor.read
        if !context.isEmpty && !match.text.isEmpty { prefix += AttributedString("  ·  ") }
        return Group {
            if compare || (large && !context.isEmpty) {
                VStack(alignment: .leading, spacing: 2) {
                    if let latestPreview {
                        Text(verbatim: PreviewTypography.groupedAmounts(latestPreview))
                            .lineLimit(large ? 3 : min(2, max(1, previewLines)))
                    }
                    Text(verbatim: context)
                        .font(compare ? .caption.weight(.semibold) : font.weight(.medium))
                        .foregroundStyle(MailColor.read)
                    if !match.text.isEmpty { Text(passage).lineLimit(large ? 3 : 2) }
                }
            } else {
                Text(prefix + passage).lineLimit(large ? 3 : 2)
            }
        }
        .font(font).foregroundStyle(MailColor.secondary)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: spokenMatch(match)))
    }

    #if os(iOS)
    private var mobileSummary: some View {
        VStack(alignment: .leading, spacing: large ? 4 : 1) {
            if large {
                sender
                if row.count > 1 || row.hasDraft == true {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .firstTextBaseline) { status }
                        VStack(alignment: .leading, spacing: 2) { status }
                    }
                }
            } else {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    sender
                    if textSize < .xxLarge {
                        count
                        accountName
                    }
                    Spacer(minLength: 0)
                    time.fixedSize()
                }
            }
            if textSize >= .xxLarge { accountName }
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Text(row.subject.isEmpty ? "(No subject)" : row.subject)
                    .font(.subheadline.weight(row.unread ? .medium : .regular))
                    .foregroundStyle(row.unread ? MailColor.ink : MailColor.read)
                    .lineLimit(large ? nil : 1)
                if textSize < .xxLarge {
                    Spacer(minLength: 0)
                    marks
                    draftMark
                }
            }
            if let match = row.searchMatch, match.hasContext {
                matchPreview(match, font: .footnote)
            } else if previewLines > 0, !row.preview.isEmpty {
                Text(verbatim: PreviewTypography.groupedAmounts(row.preview))
                    .font(.footnote).foregroundStyle(MailColor.secondary)
                    .lineLimit(min(2, previewLines))
            }
            if large {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) { indicators }
                    VStack(alignment: .leading, spacing: 2) {
                        HStack { marks }
                        time
                    }
                }
            } else if textSize >= .xxLarge && (row.starred || row.hasAttachments || row.hasDraft == true || row.count > 1) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    status
                    marks
                }
            }
        }
    }

    private var sender: some View {
        Text(row.listName)
            .font(.callout.weight(row.unread ? .semibold : .regular))
            .foregroundStyle(MailColor.ink)
            .lineLimit(large ? nil : 1)
    }

    @ViewBuilder private var status: some View {
        count
        draftMark
    }

    @ViewBuilder private var count: some View {
        if row.count > 1 {
            Text("(\(row.count))").monospacedDigit().font(.caption.weight(.medium))
                .foregroundStyle(MailColor.secondary).fixedSize()
                .accessibilityLabel("\(row.count) messages")
        }
    }

    @ViewBuilder private var draftMark: some View {
        if row.hasDraft == true {
            Text("Draft")
                .font(.caption.weight(.semibold))
                .foregroundStyle(MailColor.read)
                .fixedSize()
                .accessibilityLabel("Draft")
        }
    }

    @ViewBuilder private var accountName: some View {
        if let account {
            Text(verbatim: account.shortName)
                .font(.caption.weight(.semibold)).foregroundStyle(account.color)
                .lineLimit(large ? nil : 1).truncationMode(.middle)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: account.sample || textSize >= .xxLarge ? nil : 115, alignment: .leading)
                .accessibilityLabel(Text(verbatim: account.shortName))
        }
    }
    #else
    // The subject takes priority. Never shorten it to make room for an excerpt.
    private var inlinePreview: some View {
        let font = NSFont.systemFont(ofSize: 12.5)
        return Text(" ").font(Font(font))
            .frame(minWidth: 0, maxWidth: .infinity)
            .overlay(alignment: .leading) {
                GeometryReader { area in
                    let width = area.size.width - 8
                    if width >= InboxPreview.minimumInlineWidth {
                        Text(verbatim: InboxPreview.fit(row.preview, font: font, width: width, inline: true))
                            .font(Font(font)).lineLimit(1).foregroundStyle(MailColor.secondary)
                            .padding(.leading, 8)
                    }
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(Text(verbatim: row.preview))
    }

    @ViewBuilder private var identity: some View {
        if let account, let label = labels[account.id] {
            Text(verbatim: label).font(.system(size: 11, weight: .medium))
                .foregroundStyle(account.provider == .graph ? MailColor.work : MailColor.personal)
                .frame(minWidth: 14).fixedSize()
                .help(account.inboxAccessibilityName).accessibilityHidden(true)
        }
    }
    #endif
    @ViewBuilder private var indicators: some View {
        marks
        time
    }

    @ViewBuilder private var marks: some View {
        Group {
            if row.hasAttachments { Image(systemName: "paperclip").font(.caption).foregroundStyle(MailColor.secondary) }
            if row.starred { Image(systemName: "star.fill").font(.caption).foregroundStyle(MailColor.flag) }
        }
        #if os(iOS)
        .accessibilityHidden(true)
        #endif
    }

    private var time: some View {
        let date = row.listDate
        let stamp = timestamp(date)
        let spoken = row.followUp.map { Text(verbatim: $0.status(due: due)) }
            ?? Text(date, format: .dateTime.year().month(.wide).day().hour().minute())
        let compare = showsLatest
        return (compare ? Text("Latest \(stamp)") : stamp)
            .accessibilityLabel(compare ? Text("Latest \(spoken)") : spoken)
            .font(.caption.monospacedDigit()).foregroundStyle(due ? MailColor.ink : MailColor.secondary)
    }

    private func timestamp(_ date: Date) -> Text {
        #if os(macOS)
        let calendar = Calendar.autoupdatingCurrent
        if row.followUp == nil && !calendar.isDateInToday(date) {
            if calendar.isDate(date, equalTo: .now, toGranularity: .year) {
                return Text(date, format: .dateTime.month(.abbreviated).day())
            }
            return Text(date, format: .dateTime.year(.twoDigits).month(.twoDigits).day(.twoDigits))
        }
        #endif
        return Text(date, format: .dateTime.hour().minute())
    }
}
