import SwiftUI

enum SwipeCommand: String, CaseIterable, Identifiable {
    case archive, read, star, snooze, trash, moveToInbox
    var id: String { rawValue }
    static var swipeChoices: [Self] { allCases.filter { $0 != .moveToInbox } }
    var title: String {
        switch self {
        case .archive: return "Done"
        case .moveToInbox: return "Move to Inbox"
        case .read: return "Read or unread"
        case .star: return "Add or remove star"
        default: return rawValue.capitalized
        }
    }
    func icon(_ row: MailRow) -> String {
        switch self {
        case .archive: return "checkmark"
        case .moveToInbox: return MailView.inbox.icon
        case .trash: return "trash"
        case .star: return row.starred ? "star.slash" : "star"
        case .snooze: return "clock"
        case .read: return row.unread ? "envelope.open" : "envelope"
        }
    }
    var color: Color {
        switch self {
        case .archive, .moveToInbox: return ComposerStyle.accentFill
        case .read: return .blue
        case .snooze: return .indigo
        case .star: return .orange
        case .trash: return .red
        }
    }
    @MainActor static func filing(_ row: MailRow, in model: Workspace) -> Self? {
        if row.isInInbox { return .archive }
        return model.folder == .archive || row.folder == "archive" || !model.query.isEmpty ? .moveToInbox : nil
    }

    // Each row already has its own inbox membership. Observing the selection
    // here would rebuild every visible swipe when a reader opens or closes.
    @MainActor func available(_ row: MailRow, in model: Workspace) -> Bool {
        switch self {
        case .archive: return row.isInInbox && model.canFileConversations
        case .moveToInbox: return !row.isInInbox && model.canFileConversations
        default: return true
        }
    }

    @MainActor func run(_ row: MailRow, in model: Workspace, fromReader: Bool = false) {
        // A swipe or context menu can outlive the page it came from.
        guard let current = model.currentRow(for: row.id),
              current.actionTarget == row.actionTarget,
              available(current, in: model) else { return }
        if self == .star && current.starred != row.starred { return }
        if self == .read && current.unread != row.unread { return }
        if fromReader, !model.readerVisible || model.selection != row.id { return }
        // Only a reader command follows the selection into the next thread.
        // A row swipe or a reader alongside a batch always targets one row.
        let followsReader = fromReader && model.showsSplitReader && model.marked.isEmpty && !model.selecting
        let targets = followsReader ? nil : [row.id]
        switch self {
        case .archive: model.perform(.archive, label: "Done", on: targets)
        case .moveToInbox: model.perform(.restore, label: "Moved to Inbox", on: targets)
        case .trash: model.perform(.trash, label: "Moved to Trash", on: targets)
        case .star: model.perform(.star(!row.starred), label: row.starred ? "Star removed" : "Starred", on: [row.id])
        case .read: model.perform(.read(row.unread), label: row.unread ? "Marked read" : "Marked unread", on: [row.id])
        case .snooze: model.presentSnooze([row.id], fromReader: fromReader)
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
    static let portrait: CGFloat = 36
    static let gap: CGFloat = 12
    static let splitMargin: CGFloat = 6
    static let splitHorizontal: CGFloat = 14

    static func senderInset(selecting: Bool) -> CGFloat {
        selecting ? selectionWidth + selectionSpacing : leading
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
            if model.showsRefreshProgress || model.showsPageProgress { MailProgress() }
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
    var dateInHeading = false

    static func items(_ rows: [MailRow], calendar: Calendar = .current, now: Date = Date()) -> [Self] {
        let groups = InboxDateGroup.group(rows, calendar: calendar, now: now)
        var items = [Self]()
        items.reserveCapacity(rows.count + groups.count)
        for group in groups {
            let first = group.rows.startIndex
            items.append(Self(id: .heading(rows[first].id), index: first))
            // A row can move across a day boundary between pages and be
            // folded into the preceding group. Keep its own date in that case.
            let day = calendar.dateInterval(of: .day, for: rows[first].listDate)
            for i in group.rows.indices {
                let covered = day.map { $0.start <= rows[i].listDate && rows[i].listDate < $0.end } ?? false
                items.append(Self(id: .conversation(rows[i].id), index: i, dateInHeading: covered))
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
    @State private var placement: InboxPlacement?
    @State private var inboxScroll = InboxScroll()
    var showsReadingPane = false
    #elseif os(macOS)
    @State private var splitPosition: InboxEntry.ID?
    @State private var splitEdge = SplitEdge()
    @State private var splitAnchor = SplitAnchor()
    @State private var arrivals = InboxArrivals()
    @State private var quickActions = SplitActionLayout.none
    @State private var lastArchiveClick: TimeInterval?
    #if SPOKE_TEST_HOST
    var rowMarker: (key: MailKey, view: AnyView)?
    #endif
    #endif

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            MobileInboxHeader(search: $search, searchOpen: $searchOpen)
            #endif
            CoverageNotice()
            if model.rows.isEmpty && !model.showsPageProgress {
                EmptyMailbox()
            } else {
                #if os(iOS)
                GeometryReader { viewport in
                    conversations(in: viewport.frame(in: .global))
                }
                #else
                conversations()
                #endif
            }
            if model.selecting || !model.marked.isEmpty { SelectionTools() }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ComposerStyle.surface)
        .followUpClock(model.rows, now: $now)
        #if os(iOS)
        .overlay(alignment: .bottomTrailing) {
            if !model.selecting && model.marked.isEmpty && !search {
                MobileComposeButton()
            }
        }
        .onChange(of: searchOpen, initial: true) { model.editingSearch = searchOpen }
        .onChange(of: model.accountId) {
            if model.filteringSearch {
                searchOpen = true
            } else {
                search = false
                searchOpen = false
            }
        }
        .onChange(of: model.folder) {
            if !model.filteringSearch { search = false; searchOpen = false }
        }
        .onChange(of: model.searchFocus, initial: true) {
            if model.searchFocus {
                searchOpen = true
                search = true
                model.searchFocus = false
            }
        }
        #elseif os(macOS)
        // Keep these observers alive when a search has no matching rows.
        .onChange(of: model.rows.first?.id) { previous, first in
            // The Inbox position says nothing about which search result is visible.
            // A new query has its own scroll action, but its first page may arrive later.
            if showingResults ? previous == nil : splitEdge.reportedTop {
                splitPosition = first.map(InboxEntry.ID.heading)
            }
        }
        .onChange(of: model.selection, initial: true) {
            splitEdge.restoring = nil
            guard let key = model.selection else {
                splitPosition = nil
                return
            }
            splitPosition = model.rows.first?.id == key ? .heading(key) : .conversation(key)
        }
        .onChange(of: splitInbox, initial: true) { _, inbox in
            if inbox.rows.isEmpty && inbox.position == .fits { splitEdge.observe(.top) }
            if let place = model.takeInboxPlace() {
                arrivals = place.arrivals
                splitAnchor.key = place.key
                splitEdge.restoring = place.atTop || inbox.position == .fits ? nil : place.key
                splitPosition = place.atTop ? .heading(place.key) : .conversation(place.key)
            }
            if let target = splitEdge.restoring, !inbox.rows.contains(where: { $0.id == target }) {
                splitEdge.restoring = nil
            }
            // SwiftUI reports the top of a new scroll view before it restores the target.
            let atTop = splitEdge.atTop
            let moved = arrivals.update(accountId: inbox.accountId, rows: inbox.rows, atTop: atTop)
            if let target = splitEdge.restoring, moved.contains(target) { splitEdge.restoring = nil }
            if let key = splitAnchor.key, !moved.contains(key), !arrivals.contains(key),
               let index = inbox.rows.firstIndex(where: { $0.id == key }) {
                arrivals.reached(index)
                model.inboxPlace = .init(key: key, offset: 0, arrivals: arrivals, atTop: atTop)
            }
        }
        #endif
    }

    @ViewBuilder
    private func inboxViewport<Rows: View>(@ViewBuilder rows: () -> Rows) -> some View {
        #if os(macOS)
        let restoring = splitEdge.restoring != nil
        // A jump to new mail leaves the selection alone. Only pin to the
        // bottom while the last message is also the scroll destination.
        let followsSelection = splitPosition == model.selection.map(InboxEntry.ID.conversation)
        let lastSelected = !restoring && followsSelection && model.rows.count > 1 && model.rows.last?.id == model.selection
        // Mounting a long List inside the resizable split view can reenter
        // AppKit's row delegate while it is still measuring the first page.
        // A Load more button can outlive the rows from the previous search.
        let hasInboxRows = model.showingInbox && !model.rows.isEmpty
        let more = model.more
        let searching = showingResults
        let viewport = ScrollView {
            LazyVStack(spacing: 0, content: rows)
                .scrollTargetLayout()
                .coordinateSpace(name: SplitRowOffset.space)
                .onGeometryChange(for: SplitEdge.Position?.self) { proxy in
                    // Scrolling through matches must not change where the Inbox will resume.
                    guard !searching else { return nil }
                    let frame = proxy.frame(in: .scrollView)
                    let top = frame.minY >= -1
                    if hasInboxRows, let bounds = proxy.bounds(of: .scrollView), frame.height > 0,
                       frame.maxY <= bounds.height + 1 {
                        // A short first page can fill the window within the same frame.
                        // Wait for the rest of the list before treating it as fully visible.
                        if !top { return .bottom }
                        if !more { return .fits }
                    }
                    return top ? .top : .scrolled
                } action: { if let edge = $0 { splitEdge.observe(edge) } }
                .frame(maxWidth: .infinity)
        }
        if #available(macOS 15.0, *) {
            viewport.modifier(SplitScroll(target: splitPosition, lastSelected: lastSelected, more: model.more,
                                          searching: searching, restoring: $splitEdge.restoring))
        } else {
            viewport.scrollPosition(id: $splitPosition, anchor: restoring ? .top : lastSelected ? .bottom : nil)
                .onChange(of: splitPosition) { _, current in
                    if let key = splitEdge.restoring, current != .conversation(key) { splitEdge.restoring = nil }
                }
        }
        #else
        List(content: rows)
            .listStyle(.plain).scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 1)
        #endif
    }

    private func conversations(in listBounds: CGRect = .null) -> some View {
        ScrollViewReader { scroll in
            inboxViewport {
                let page = model.rows
                // List can still draw a retiring cell while a newer query is
                // pending. Its contents belong to this page, not that query.
                let pageQuery = model.query
                let labels = MailAccount.rowLabels(model.accounts, selectedAccount: model.accountId)
                #if os(iOS)
                // Rows show the time. Keep their day in view when scrolling or returning to a hit.
                ForEach(InboxDateGroup.group(page, now: now)) { group in
                    Section {
                        ForEach(group.rows.indices.map { InboxEntry(id: .conversation(page[$0].id), index: $0) }) { entry in
                            let row = page[entry.index]
                            entryView(entry, row: row, query: pageQuery, accountLabels: labels)
                                .onGeometryChange(for: CGFloat?.self) { proxy in
                                    InboxPlacement.offset(row: proxy.frame(in: .global), list: listBounds,
                                                          first: entry.index == 0)
                                } action: { offset in
                                    if let offset { model.trackVisibleRow(row.id, offset: offset, index: entry.index) }
                                }
                                .background {
                                    if entry.index == 0 || placement?.key == row.id {
                                        InboxRowGuide(key: row.id, scroll: inboxScroll, pending: $placement)
                                            .allowsHitTesting(false)
                                    }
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
                let trackingInbox = model.showingInbox
                ForEach(InboxEntry.items(page, now: now)) { entry in
                    entryView(entry, row: page[entry.index], query: pageQuery, accountLabels: labels)
                        .onGeometryChange(for: SplitAnchor.Reading?.self) { proxy in
                            guard trackingInbox else { return nil }
                            let rect = proxy.frame(in: .scrollView)
                            // The scroll view can round a row's origin to a physical pixel.
                            guard rect.minY <= 1, rect.maxY > 1, rect.height > 0 else { return nil }
                            let capacity = Int((proxy.bounds(of: .scrollView)?.height ?? 0) / rect.height)
                            return .init(capacity: capacity, clipped: rect.minY < -1, visit: splitAnchor.visit)
                        } action: { reading in
                            if let reading, case .conversation(let key) = entry.id, model.showingInbox {
                                // A refresh can begin a jump between measuring a row and reporting it.
                                // A clipped row counts for manual scrolling, but cannot finish a jump.
                                if #available(macOS 15, *), reading.clipped && splitEdge.restoring != nil { return }
                                if splitEdge.restoring != nil && !splitEdge.reached(key, index: entry.index) { return }
                                splitAnchor.key = key
                                splitAnchor.visibleRows = reading.capacity
                                splitAnchor.clipped = reading.clipped
                                if arrivals.reachedAny(entry.index) { arrivals.reached(entry.index) }
                                model.inboxPlace = .init(key: key, offset: 0, arrivals: arrivals, atTop: splitEdge.atTop)
                            }
                        }
                }
                #endif
                if model.more {
                    LoadOlderMail()
                        .frame(minHeight: 44)
                }
            }
            #if os(macOS)
            .contentMargins(.horizontal, 0, for: .scrollContent)
            .overlay(alignment: .bottom) {
                if arrivals.pending && !splitEdge.reportedTop {
                    NewMailButton {
                        guard let next = arrivals.target(visibleRows: splitAnchor.visibleRows) else { return }
                        splitEdge.restoring = next.index > 0 ? next.key : nil
                        // Search can replace this list before SwiftUI reports
                        // the destination row's frame. Remember the jump now.
                        splitAnchor.key = next.key
                        if next.index > 0 { arrivals.reached(next.index) }
                        model.inboxPlace = .init(key: next.key, offset: 0, arrivals: arrivals, atTop: next.index == 0)
                        let target: InboxEntry.ID = next.index > 0 ? .conversation(next.key) : .heading(next.key)
                        if splitPosition == target {
                            // A manual scroll can leave the last requested target unchanged.
                            scroll.scrollTo(target, anchor: .top)
                        } else {
                            splitPosition = target
                        }
                    }
                    .padding(.bottom, NewMailButton.inset)
                }
            }
            .onGeometryChange(for: SplitActionLayout.self) { proxy in
                SplitActionLayout(listWidth: proxy.size.width)
            } action: { quickActions = $0 }
            #endif
            #if SPOKE_BENCHMARK
            .onChange(of: model.benchmarkVictim) {
                if let key = model.benchmarkVictim { scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .center) }
            }
            #endif
            #if os(macOS)
            .onChange(of: model.showingInbox ? model.rows : []) { old, new in
                // An absolute scroll offset can drift by a row on refresh. Preserve
                // the jump only while that conversation is still at the top.
                guard splitEdge.position == .scrolled, !splitAnchor.clipped, let key = splitAnchor.key,
                      splitPosition == .conversation(key),
                      let before = old.firstIndex(where: { $0.id == key }),
                      let after = new.firstIndex(where: { $0.id == key }),
                      old[before].at == new[after].at else { return }
                // A date heading can disappear even when the row count stays the same.
                guard before != after || !old[..<before].elementsEqual(new[..<after], by: { $0.at == $1.at }) else { return }
                splitEdge.restoring = key
                scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .top)
            }
            .onChange(of: model.query) {
                // A pasted query can replace the rows in one pass. Start with
                // the first heading and leave the return to the Inbox observer.
                guard !model.showingInbox else { return }
                let first = model.rows.first.map { InboxEntry.ID.heading($0.id) }
                if let first, splitPosition == first { scroll.scrollTo(first, anchor: .top) }
                else { splitPosition = first }
            }
            #elseif os(iOS)
            .onChange(of: model.query) { if let key = model.rows.first?.id { scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .top) } }
            .contentMargins(.bottom, MobileInboxMetrics.composeClearance, for: .scrollContent)
            .overlay(alignment: .bottom) {
                if model.newMailAbove && !searchOpen && !model.selecting && model.marked.isEmpty {
                    Button {
                        model.showNewMail(visibleRows: inboxScroll.visibleRows)
                    } label: {
                        ViewThatFits(in: .horizontal) {
                            Label("New mail", systemImage: "arrow.up").fixedSize()
                            Image(systemName: "arrow.up")
                        }
                        .font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 14).frame(minWidth: 44, minHeight: 44)
                        .foregroundStyle(MailColor.accentInk)
                        .background(MailColor.accent, in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("New mail")
                    .accessibilityHint("Scroll to the new message")
                    .accessibilityIdentifier("inbox.newMail")
                    .padding(.horizontal, MobileInboxMetrics.composeClearance)
                    .padding(.bottom, MobileInboxMetrics.margin + 6)
                }
            }
            .onChange(of: model.inboxScrollRequest, initial: true) {
                if let key = model.restoreScroll {
                    model.restoreScroll = nil
                    // An explicit jump to new mail wins. A refresh must not interrupt a swipe.
                    guard model.revealingArrival(key) || !inboxScroll.moving else {
                        placement = nil
                        return
                    }
                    placement = model.restoreOffset < 0 ? InboxPlacement(key: key, offset: model.restoreOffset) : nil
                    scroll.scrollTo(InboxEntry.ID.conversation(key), anchor: .top)
                }
            }
            .onDisappear { placement = nil }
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
    private func entryView(_ entry: InboxEntry, row: MailRow, query: String, accountLabels: [String: String]) -> some View {
        switch entry.id {
        case .heading:
            InboxDay(row: row, first: entry.index == 0, now: now)
                #if os(iOS)
                .padding(.leading, InboxRowInsets.senderInset(selecting: model.selecting))
                .padding(.trailing, InboxRowInsets.trailing)
                #else
                .padding(.horizontal, InboxRowInsets.splitMargin + InboxRowInsets.splitHorizontal)
                #endif
        case .conversation:
            messageRow(row, accountLabel: accountLabels[row.accountId], dateInHeading: entry.dateInHeading)
                #if SPOKE_BENCHMARK
                .background {
                    let first = entry.index == 0
                    if first || model.benchmarkVictim == row.id { BenchmarkMarker(.row(row.id, query, first: first)) }
                }
                #endif
                .onAppear { model.reachedEnd(row.id) }
        }
    }

    private func messageRow(_ row: MailRow, accountLabel: String?, dateInHeading: Bool) -> some View {
        let checked = model.marked.contains(row.id)
        let account = model.accounts.first { $0.id == row.accountId }
        #if os(macOS)
        let selected = row.id == model.selection && !model.selecting
        let allowsActions = !model.selecting && model.marked.isEmpty
        let vertical: CGFloat = compact ? 7 : 11
        let spacing: CGFloat = 0
        #else
        let selected = showsReadingPane && row.id == model.selection && !model.selecting
        let spacing = InboxRowInsets.selectionSpacing
        #endif
        return HStack(alignment: .top, spacing: spacing) {
            if model.selecting {
                Button {
                    #if os(macOS)
                    activateSplitRow(row)
                    #else
                    mark(row)
                    #endif
                } label: {
                    Image(systemName: checked ? "checkmark.circle.fill" : "circle").font(.title3)
                        #if os(iOS)
                        .frame(minWidth: InboxRowInsets.selectionWidth, minHeight: 56).contentShape(Rectangle())
                        #else
                        .padding(.leading, InboxRowInsets.splitHorizontal)
                        .padding(.trailing, InboxRowInsets.selectionSpacing)
                        .padding(.vertical, vertical)
                        .frame(maxHeight: .infinity, alignment: .top)
                        .contentShape(Rectangle())
                        #endif
                }
                #if os(macOS)
                .buttonStyle(SplitInboxRowPress())
                #else
                .buttonStyle(.plain)
                .hoverEffect(.highlight)
                #endif
                .accessibilityLabel(checked ? "Deselect" : "Select")
                #if os(iOS)
                .accessibilityHidden(true)
                #endif
            }
            Button {
                #if os(macOS)
                activateSplitRow(row)
                #else
                search = false
                if model.selecting { mark(row); return }
                model.selectConversation(row.id, besideList: showsReadingPane)
                #endif
            } label: {
                ConversationLabel(row: row, account: account, previewLines: compact ? 0 : previewLines,
                                  due: row.followUp?.isDue(at: now) == true,
                                  accountLabel: accountLabel,
                                  dateInHeading: dateInHeading, queuedReply: model.queuedReplyKeys.contains(row.id))
                    .equatable()
                    #if os(iOS)
                    .padding(.leading, model.selecting ? 0 : InboxRowInsets.leading)
                    .padding(.trailing, InboxRowInsets.trailing)
                    .padding(.vertical, compact ? 8 : 12)
                    .frame(minHeight: compact || previewLines == 0 || row.preview.isEmpty ? 62 : 86)
                    #else
                    .padding(.leading, model.selecting ? 0 : InboxRowInsets.splitHorizontal)
                    .padding(.trailing, InboxRowInsets.splitHorizontal)
                    .padding(.vertical, vertical)
                    #endif
                    .contentShape(Rectangle())
            }
            #if os(macOS)
            .buttonStyle(SplitInboxRowPress())
            .accessibilityActions {
                if allowsActions {
                    ForEach(SplitActionLayout.three.commands) { command in
                        Button(command.splitTitle(row)) { activateSplitRow(row, command: command) }
                    }
                }
            }
            #else
            .buttonStyle(RowPress())
            .hoverEffect(.highlight)
            #endif
            .accessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
            .accessibilityAddTraits(checked || selected ? .isSelected : [])
        }
        #if os(iOS)
        .background((selected || checked) ? MailColor.selected : Color.clear)
        #else
        .fixedSize(horizontal: false, vertical: true)
        .modifier(SplitRowActions(row: row, layout: quickActions, enabled: allowsActions, compact: compact, selected: selected) {
            activateSplitRow(row, command: $0)
        })
        .modifier(SplitInboxRowSurface(selected: selected || checked))
        .background {
            if #available(macOS 15, *), splitEdge.restoring == row.id {
                GeometryReader { guide in
                    let y = guide.frame(in: .named(SplitRowOffset.space)).minY
                    Color.clear.preference(key: SplitRowOffset.self, value: SplitRowOffset(key: row.id, y: y))
                }
                .allowsHitTesting(false)
            }
        }
        #if SPOKE_TEST_HOST
        .background {
            if let rowMarker, rowMarker.key == row.id { rowMarker.view.allowsHitTesting(false) }
        }
        #endif
        .padding(.horizontal, InboxRowInsets.splitMargin)
        #endif
        .contextMenu {
            Button(checked ? "Deselect" : "Select") {
                #if os(iOS)
                model.selecting = true
                #endif
                mark(row)
            }
            ForEach(SwipeCommand.allCases) { item in
                if (item != .archive || row.isInInbox) && (item != .moveToInbox || !row.isInInbox) {
                    Button { item.run(row, in: model) } label: { Label(item.title, systemImage: item.icon(row)) }
                        .disabled(!item.available(row, in: model))
                }
            }
        }
        #if os(iOS)
        .swipeActions(edge: .leading) { swipe(leadingAction, row) }
        .swipeActions(edge: .trailing, allowsFullSwipe: trailingAction != .trash) { swipe(trailingAction, row) }
        #endif
    }

    #if os(macOS)
    struct SplitEdge {
        enum Position { case fits, top, scrolled, bottom }

        private(set) var position: Position = .top
        var restoring: MailKey?

        var reportedTop: Bool { position == .top || position == .fits }
        var atTop: Bool { restoring == nil && reportedTop }

        mutating func observe(_ position: Position) {
            self.position = position
            // Filing mail during search can leave less than a row of scroll
            // range. At the end, there may be no row crossing the upper edge.
            if position == .fits || position == .bottom { restoring = nil }
        }

        mutating func reached(_ key: MailKey, index: Int) -> Bool {
            // A first estimate can land on either side of the requested row.
            // Counting it as visited would discard arrivals on the way back.
            guard restoring == key else { return false }
            // The restored row can reach the upper edge before the stack
            // reports the scroll. Its initial position must not clear new mail.
            if index > 0 { position = .scrolled }
            restoring = nil
            return true
        }
    }

    // Scrolling only needs to update the anchor, not redraw the Inbox.
    private final class SplitAnchor {
        struct Reading: Equatable {
            let capacity: Int
            let clipped: Bool
            let visit: Int
        }

        // Lazy rows may leave the viewport without a final geometry update.
        // A return to a previously measured row is a new reading position.
        private(set) var visit = 0
        var key: MailKey? {
            didSet { if oldValue != key { visit &+= 1 } }
        }
        var clipped = false
        var visibleRows = 1
    }

    private struct SplitInbox: Equatable {
        let accountId: String?
        let rows: [MailRow]
        // A list that fits and one waiting to scroll both start at y = 0.
        // Keep those measurements distinct even in the same layout pass.
        let position: SplitEdge.Position
    }

    private var showingResults: Bool { model.filteringSearch || !model.query.isEmpty }

    private var splitInbox: SplitInbox {
        SplitInbox(accountId: model.accountId, rows: model.showingInbox ? model.rows : [], position: splitEdge.position)
    }

    private func activateSplitRow(_ row: MailRow, command: SwipeCommand? = nil) {
        let marking = model.selecting || NSEvent.modifierFlags.contains(.command)
        // Filing can replace the button under the pointer with a different
        // conversation. Keep the click sequence on the list, across row removal.
        if let event = NSApp.currentEvent, event.type == .leftMouseUp || event.type == .leftMouseDown {
            if event.clickCount > 1, let previous = lastArchiveClick,
               event.timestamp - previous <= NSEvent.doubleClickInterval {
                lastArchiveClick = event.timestamp
                return
            }
            lastArchiveClick = !marking && (command == .archive || command == .moveToInbox) ? event.timestamp : nil
        }
        endSearchEditing()
        if marking { mark(row) }
        else if let command { command.run(row, in: model) }
        else if NSEvent.modifierFlags.contains(.shift), model.selection != nil { model.markRange(through: row.id) }
        else {
            model.open(row.id)
            model.readSelection()
        }
    }
    #endif

    private func mark(_ row: MailRow) {
        model.toggleMark(row.id)
    }

    @ViewBuilder private func swipe(_ item: SwipeCommand, _ row: MailRow) -> some View {
        if let command = item == .archive ? SwipeCommand.filing(row, in: model) : item {
            if command != .moveToInbox || !row.isInInbox {
                Button { command.run(row, in: model) } label: { Label(command.title, systemImage: command.icon(row)) }
                    .tint(command.color).disabled(!command.available(row, in: model))
            }
        }
    }
}

#if os(iOS)
struct InboxPlacement: Equatable {
    let key: MailKey
    let offset: CGFloat

    // List can host its cells outside its named coordinate space. Use the
    // same screen coordinates for both frames. Points survive keyboard resizes.
    static func offset(row: CGRect, list: CGRect, first: Bool) -> CGFloat? {
        guard !list.isEmpty, row.minY < list.maxY, row.maxY > list.minY,
              first || row.minY <= list.minY else { return nil }
        return min(0, row.minY - list.minY)
    }
}

@MainActor
final class InboxScroll {
    weak var view: UIScrollView?

    var visibleRows: Int {
        guard let list = view as? UICollectionView else { return 1 }
        let viewport = list.bounds.inset(by: list.adjustedContentInset)
        return list.visibleCells.filter { cell in
            let frame = cell.convert(cell.bounds, to: list)
            return frame.minY >= viewport.minY && frame.maxY <= viewport.maxY
        }.count
    }

    var moving: Bool {
        guard let view else { return false }
        return view.isTracking || view.isDragging || view.isDecelerating
    }
}

// The first cell identifies the list without taking over its delegate.
// scrollTo snaps to a whole row, so restore any clipped part after layout.
private struct InboxRowGuide: UIViewRepresentable {
    let key: MailKey
    let scroll: InboxScroll
    @Binding var pending: InboxPlacement?

    func makeUIView(context: Context) -> UIView { UIView() }

    func updateUIView(_ view: UIView, context: Context) {
        let target = pending
        DispatchQueue.main.async { [weak view] in
            let restoring = target?.key == key && pending == target
            if restoring { pending = nil }
            guard let view, view.window != nil else { return }
            var parent = view.superview
            while let current = parent, !(current is UIScrollView) { parent = current.superview }
            guard let list = parent as? UIScrollView else { return }
            scroll.view = list
            guard restoring, let target, !scroll.moving else { return }
            let y = view.convert(.zero, to: list).y - max(1 - view.bounds.height, target.offset)
            let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            let clamped = max(-list.adjustedContentInset.top, min(end, y))
            list.setContentOffset(CGPoint(x: list.contentOffset.x, y: clamped), animated: false)
        }
    }
}
#endif

struct InboxArrivals {
    struct Arrival {
        let key: MailKey
        let index: Int
        let at: Int64
    }

    private var accountId: String?
    // A sent reply can move a conversation without being an incoming message.
    private struct Source: Hashable {
        let accountId: String
        let incoming: Bool
    }
    // Only a live delivery can break a tie. Keep its order paired with
    // its second, including after a conversation is filed or restored.
    private typealias Seen = (at: Int64, order: UInt64)
    private var newest = [Source: Seen]()
    private var oldest: Int64?
    private var waiting = [Arrival]()
    private var candidates = [(key: MailKey, point: Seen, index: Int)]()

    var pending: Bool { !waiting.isEmpty }
    var trackingPosition: Bool { pending || !candidates.isEmpty }

    // The next jump should show every arrival it passes, even if another
    // account delivered a message several screens above the closest one.
    func target(visibleRows: Int) -> Arrival? {
        target { first, last, more in
            last - first < visibleRows - (more ? 1 : 0)
        }
    }

    func target(fitting fits: (Int, Int, Bool) -> Bool) -> Arrival? {
        guard let nearest = waiting.last, let newest = waiting.first else { return nil }
        // The button disappears on the final jump. Otherwise leave room for it.
        if fits(newest.index, nearest.index, false) { return newest }
        var start = nearest
        for earlier in waiting.dropFirst().reversed().dropFirst() {
            guard fits(earlier.index, nearest.index, true) else { break }
            start = earlier
        }
        return start
    }

    func contains(_ key: MailKey) -> Bool { waiting.contains { $0.key == key } }
    var keys: Set<MailKey> { Set(waiting.lazy.map(\.key)) }
    func reachedAny(_ index: Int) -> Bool {
        (waiting.last?.index ?? -1) >= index || (candidates.last?.index ?? -1) >= index
    }

    // Return the conversations to skip when preserving the scroll position.
    // Only incoming messages belong in the New mail shortcut.
    @discardableResult
    mutating func update(accountId: String?, rows: [MailRow], atTop: Bool) -> Set<MailKey> {
        if rows.isEmpty || self.accountId != accountId {
            self.accountId = accountId
            newest.removeAll()
            oldest = nil
            waiting.removeAll()
            candidates.removeAll()
        }
        let unvisited = Dictionary(candidates.lazy.map { ($0.key, $0.point) }, uniquingKeysWith: { _, last in last })
        candidates.removeAll(keepingCapacity: true)
        let earlier = Dictionary(waiting.lazy.map { ($0.key, $0.at) }, uniquingKeysWith: max)
        waiting.removeAll(keepingCapacity: true)
        var moved = Set<MailKey>()
        var updated = newest
        for (index, row) in rows.enumerated() {
            let source = Source(accountId: row.accountId, incoming: row.folder == "inbox")
            let current: Seen = (row.at, source.incoming ? row.inboxArrival ?? 0 : 0)
            // Several Gmail search hits can have the same timestamp and order.
            // Track each unseen row until we pass it or Gmail confirms delivery.
            let candidate = source.incoming ? row.inboxCandidate ?? 0 : 0
            let earlierHit = unvisited.isEmpty ? nil : unvisited[row.id]
            let awaiting = earlierHit?.at == row.at ? earlierHit?.order : nil
            let newTie = newest[source].map { $0.at == row.at && candidate > $0.order } ?? false
            if !atTop, candidate > 0, newTie || candidate == awaiting {
                candidates.append((row.id, (row.at, candidate), index))
                // A reply can promote the row under the reader before delivery
                // is confirmed. Keep the old neighbour as the scroll anchor.
                if newTie { moved.insert(row.id) }
            }
            let through: Seen = (row.at, max(current.order, source.incoming ? row.inboxThrough ?? 0 : 0, candidate))
            if updated[source].map({ through > $0 }) ?? true { updated[source] = through }
            guard !atTop else { continue }
            // Mailboxes absent from the last page may deliver within it. Merely
            // loading older history cannot insert a row above its old end.
            let arrived = newest[source].map { current > $0 } ?? oldest.map { row.at > $0 } ?? false
            if arrived {
                moved.insert(row.id)
            } else if current.order != awaiting && (earlier.isEmpty || earlier[row.id].map({ row.at >= $0 }) != true) {
                continue
            }
            if source.incoming { waiting.append(Arrival(key: row.id, index: index, at: row.at)) }
        }
        newest = updated
        oldest = rows.last?.at
        return moved
    }

    // Keep the rows above the reader when they reach a later arrival first.
    mutating func reached(_ index: Int) {
        while let last = waiting.last, last.index >= index { waiting.removeLast() }
        while let last = candidates.last, last.index >= index { candidates.removeLast() }
    }
}

#if os(macOS)
struct NewMailButton: View {
    static let inset: CGFloat = 8
    static let height: CGFloat = 28
    let reveal: () -> Void

    var body: some View {
        Button(action: reveal) {
            Label("New mail", systemImage: "arrow.up")
                .labelStyle(.titleAndIcon)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(MailColor.ink)
                .padding(.horizontal, 10).frame(height: Self.height)
        }
        .buttonStyle(QuietButton())
        .background(MailColor.paper, in: RoundedRectangle(cornerRadius: 6))
        .overlay { RoundedRectangle(cornerRadius: 6).strokeBorder(MailColor.line).allowsHitTesting(false) }
        .shadow(color: .black.opacity(0.12), radius: 3, y: 1)
        .keyboardShortcut(.upArrow, modifiers: [.control, .command])
        .help("Scroll to new mail  ⌃⌘↑")
        .accessibilityLabel("New mail")
        .accessibilityHint("Scroll to the new message")
        .desktopIdentifier("inbox.newMail")
    }
}

private struct SplitRowOffset: Equatable, PreferenceKey {
    let key: MailKey
    let y: CGFloat

    static let space = "splitInboxRows"
    static let defaultValue: SplitRowOffset? = nil

    static func reduce(value: inout SplitRowOffset?, nextValue: () -> SplitRowOffset?) {
        value = nextValue() ?? value
    }
}

@available(macOS 15.0, *)
private struct SplitScroll: ViewModifier {
    let target: InboxEntry.ID?
    let lastSelected: Bool
    let more: Bool
    let searching: Bool
    @Binding var restoring: MailKey?
    @State private var position = ScrollPosition(idType: InboxEntry.ID.self)

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .defaultScrollAnchor(lastSelected && !more ? .bottom : nil, for: .initialOffset)
            .defaultScrollAnchor(lastSelected && !more && !position.isPositionedByUser ? .bottom : nil, for: .sizeChanges)
            .backgroundPreferenceValue(SplitRowOffset.self) { offset in
                // A lazy stack may refine its estimate more than once during
                // layout. Use only the latest measurement of the requested row.
                if let offset {
                    Color.clear.allowsHitTesting(false).task(id: offset) {
                        guard !Task.isCancelled, offset.key == restoring, !position.isPositionedByUser else { return }
                        position.scrollTo(point: CGPoint(x: 0, y: offset.y))
                    }
                }
            }
            .onScrollGeometryChange(for: Bool.self) { geometry in
                geometry.contentOffset.y + geometry.contentInsets.top <= 1
            } action: { wasTop, atTop in
                // A new query starts at the top. After paging away, let the
                // reader keep their place when a result above them changes.
                if searching, wasTop, !atTop, position.edge == .top {
                    position = ScrollPosition(idType: InboxEntry.ID.self)
                }
            }
            .onScrollGeometryChange(for: Bool.self) { geometry in
                guard let point = position.point else { return false }
                return abs(geometry.contentOffset.y - point.y) > 1
            } action: { _, moved in
                // Page and scrollbar movement can leave an old offset in the
                // binding. Stop following it before the next refresh.
                if moved, restoring == nil, position.point != nil {
                    position = ScrollPosition(idType: InboxEntry.ID.self)
                }
            }
            .onChange(of: position.isPositionedByUser) { _, manual in
                if manual { restoring = nil }
            }
            .onChange(of: target, initial: true) {
                guard let target else {
                    position = ScrollPosition(idType: InboxEntry.ID.self)
                    return
                }
                // A page with a Load more button ends below the last message.
                switch target {
                case .heading:
                    position.scrollTo(edge: .top)
                case .conversation where lastSelected && !more:
                    position.scrollTo(edge: .bottom)
                case .conversation(let key):
                    position.scrollTo(id: target, anchor: restoring == key ? .top : lastSelected ? .bottom : nil)
                }
            }
    }
}

private enum SplitActionLayout: Int {
    case none = 0, two = 2, three = 3

    static let target: CGFloat = 26

    init(listWidth: CGFloat) {
        // Allow for the row insets, account label, sender and message count.
        self = listWidth >= 324 ? .three : listWidth >= 280 ? .two : .none
    }

    var commands: [SwipeCommand] {
        switch self {
        case .none: []
        case .two: [.read, .archive]
        case .three: [.read, .star, .archive]
        }
    }
}

private extension SwipeCommand {
    func splitTitle(_ row: MailRow) -> String {
        switch self {
        case .read: row.unread ? "Mark read" : "Mark unread"
        case .star: row.starred ? "Remove star" : "Star"
        default: title
        }
    }
}

private struct SplitActionSlot: EnvironmentKey {
    static let defaultValue = Self(width: 0, revealed: false)
    let width: CGFloat
    let revealed: Bool
}

private struct SplitIndicators: ViewModifier {
    @Environment(\.splitActionSlot) private var slot

    func body(content: Content) -> some View {
        content
            .fixedSize()
            .frame(minWidth: slot.width, alignment: .trailing)
            // Mask only the drawing. Keep the full spoken timestamp on the row.
            .mask { Rectangle().opacity(slot.revealed ? 0 : 1) }
    }
}

/// The timestamp and controls share the end of the sender line. Only the
/// controls intercept clicks, and the conversation remains the focus target.
private struct SplitRowActions: ViewModifier {
    @Environment(Workspace.self) private var model
    @Environment(\.appearsActive) private var active
    @Environment(\.dynamicTypeSize) private var textSize
    @State private var hovered = false
    let row: MailRow
    let layout: SplitActionLayout
    let enabled: Bool
    let compact: Bool
    let selected: Bool
    let run: (SwipeCommand) -> Void

    func body(content: Content) -> some View {
        let available = active && enabled && layout != .none && !textSize.isAccessibilitySize
        let revealed = available && (hovered || selected)
        let width = CGFloat(layout.rawValue) * SplitActionLayout.target
        content
            .environment(\.splitActionSlot, SplitActionSlot(width: width, revealed: revealed))
            .overlay(alignment: .topTrailing) {
                if revealed {
                    HStack(spacing: 0) {
                        ForEach(layout.commands.compactMap { $0 == .archive ? SwipeCommand.filing(row, in: model) : $0 }) { command in
                            Button { run(command) } label: {
                                Image(systemName: command.icon(row))
                                    .font(.system(size: 13, weight: .medium))
                                    .frame(width: SplitActionLayout.target, height: 24)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(SplitActionStyle())
                            .focusable(false)
                            .help(command.splitTitle(row))
                            .disabled(!command.available(row, in: model))
                        }
                    }
                    .accessibilityHidden(true)
                    .padding(.trailing, InboxRowInsets.splitHorizontal)
                    .padding(.top, compact ? 0 : 4)
                    // A scroll can move the controls without a hover exit.
                    // Only measure the row that's showing them.
                    .background {
                        GeometryReader { proxy in
                            Color.clear.onChange(of: proxy.frame(in: .global).minY) { hovered = false }
                        }
                        .allowsHitTesting(false)
                    }
                    .transition(.identity)
                }
            }
            .onContinuousHover { phase in
                if case .active = phase {
                    if available && !hovered { hovered = true }
                } else { hovered = false }
            }
            .onChange(of: row.id) { hovered = false }
            .onChange(of: available) { hovered = false }
            .onDisappear { hovered = false }
    }
}

private struct SplitActionStyle: ButtonStyle {
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(hovered ? MailColor.ink : MailColor.read)
            .background {
                RoundedRectangle(cornerRadius: 5)
                    .fill(MailColor.ink.opacity(configuration.isPressed ? 0.18 : hovered ? 0.09 : 0))
                    .padding(1)
            }
            .onHover { hovered = $0 }
    }
}

private extension EnvironmentValues {
    var splitActionSlot: SplitActionSlot {
        get { self[SplitActionSlot.self] }
        set { self[SplitActionSlot.self] = newValue }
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

#if os(iOS)
/// Keep avatars local. No remote image lookup when a sender enters the list.
private struct SenderPortrait: View {
    let name: String

    var body: some View {
        let first = name.first { $0.isLetter || $0.isNumber }
        let tones = MailColor.portraitBackgrounds
        let tone = name.utf8.prefix(64).reduce(0) { ($0 &* 31 &+ Int($1)) & 0xffff }
        ZStack {
            Circle().fill(tones[tone % tones.count])
            if let first {
                Text(verbatim: String(first.uppercased().prefix(1)))
                    .font(.system(size: 16, weight: .medium))
                    .lineLimit(1)
            } else {
                Image(systemName: "person").font(.system(size: 16))
            }
        }
        .foregroundStyle(MailColor.read)
        .frame(width: InboxRowInsets.portrait, height: InboxRowInsets.portrait)
        .accessibilityHidden(true)
    }
}
#endif

struct ConversationLabel: View, Equatable {
    // Keep action closures on the current row. Only skip unchanged label
    // content when a sync page updates a different conversation.
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.row == rhs.row && lhs.account == rhs.account && lhs.previewLines == rhs.previewLines && lhs.due == rhs.due
            && lhs.accountLabel == rhs.accountLabel && lhs.dateInHeading == rhs.dateInHeading
            && lhs.queuedReply == rhs.queuedReply
    }

    let row: MailRow
    let account: MailAccount?
    let previewLines: Int
    let due: Bool
    let accountLabel: String?
    let dateInHeading: Bool
    let queuedReply: Bool
    @Environment(\.dynamicTypeSize) private var textSize

    init(row: MailRow, account: MailAccount?, previewLines: Int, due: Bool = false, accountLabel: String? = nil,
         dateInHeading: Bool = false, queuedReply: Bool = false) {
        self.row = row
        self.account = account
        self.previewLines = previewLines
        self.due = due
        self.accountLabel = accountLabel
        self.dateInHeading = dateInHeading
        self.queuedReply = queuedReply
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
        HStack(alignment: .top, spacing: InboxRowInsets.gap) {
            #if os(iOS)
            if textSize < .xxLarge && previewLines > 0 {
                SenderPortrait(name: row.listName)
                    .padding(.top, 2)
            }
            mobileSummary
            #else
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(row.listName).font(.body.weight(row.unread ? .semibold : .medium))
                        .lineLimit(large ? nil : 1).truncationMode(.tail)
                        .overlay(alignment: .leading) {
                            if row.unread {
                                Circle().fill(MailColor.unread).frame(width: 6, height: 6)
                                    .offset(x: -11).accessibilityHidden(true)
                            }
                        }
                    if row.count > 1 {
                        Text("\(row.count)").monospacedDigit().font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    }
                    if queuedReply {
                        Image(systemName: "clock").font(.caption).foregroundStyle(MailColor.secondary)
                            .fixedSize().accessibilityHidden(true).help("Reply in Outbox")
                            .desktopIdentifier("reply.queued")
                    }
                    Spacer(minLength: 3)
                    identity
                    if !large {
                        HStack(alignment: .firstTextBaseline, spacing: 5) { indicators }
                            .modifier(SplitIndicators())
                    }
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
        if row.related == true { values.append("Related") }
        if row.unread { values.append("Unread") }
        if row.starred { values.append("Starred") }
        if row.hasAttachments { values.append("Has attachments") }
        if queuedReply { values.append("Reply in Outbox") }
        if let account { values.append(account.inboxAccessibilityName) }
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
        VStack(alignment: .leading, spacing: large ? 5 : 3) {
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
                    if previewLines == 0 || row.preview.isEmpty || row.searchMatch?.hasContext == true { draftMark }
                }
            }
            if let match = row.searchMatch, match.hasContext {
                matchPreview(match, font: .footnote)
            } else if previewLines > 0, !row.preview.isEmpty {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    if textSize < .xxLarge { draftMark }
                    Text(verbatim: PreviewTypography.groupedAmounts(row.preview))
                        .font(.subheadline).foregroundStyle(MailColor.secondary)
                        .lineLimit(min(2, previewLines))
                }
            }
            if large {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) { indicators }
                    VStack(alignment: .leading, spacing: 2) {
                        HStack { marks }
                        time
                    }
                }
            } else if textSize >= .xxLarge && (queuedReply || row.starred || row.hasAttachments || row.hasDraft == true || row.count > 1) {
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
                .foregroundStyle(MailColor.accent)
                .fixedSize()
                .accessibilityLabel("Draft")
        }
    }

    @ViewBuilder private var accountName: some View {
        if let accountLabel, let account {
            Text(verbatim: accountLabel)
                .font(.caption).foregroundStyle(MailColor.secondary)
                .lineLimit(large ? nil : 1).truncationMode(.middle)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: account.sample || textSize >= .xxLarge ? nil : 88, alignment: .leading)
                .accessibilityHidden(true)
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
        if let accountLabel, let account {
            Text(verbatim: accountLabel).font(.system(size: 11, weight: .medium))
                .foregroundStyle(MailColor.secondary)
                .lineLimit(1).truncationMode(.middle).frame(maxWidth: 85, alignment: .trailing)
                .fixedSize(horizontal: false, vertical: true)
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
            #if os(iOS)
            if queuedReply { Image(systemName: "clock").font(.caption).foregroundStyle(MailColor.secondary) }
            #endif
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
        if !dateInHeading && row.followUp == nil && !calendar.isDateInToday(date) {
            if calendar.isDate(date, equalTo: .now, toGranularity: .year) {
                return Text(date, format: .dateTime.month(.abbreviated).day())
            }
            return Text(date, format: .dateTime.year(.twoDigits).month(.twoDigits).day(.twoDigits))
        }
        #endif
        return Text(date, format: .dateTime.hour().minute())
    }
}
