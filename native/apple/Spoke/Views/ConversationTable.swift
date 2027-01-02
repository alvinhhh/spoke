import SwiftUI
#if os(macOS)
import QuartzCore
#endif

extension MailRow {
    var day: Date { Calendar.current.startOfDay(for: date) }

    func dayName(at now: Date, calendar c: Calendar = .current, locale: Locale = .autoupdatingCurrent) -> String {
        let prefix = related == true ? "Related · " : ""
        if c.isDate(date, inSameDayAs: now) { return prefix + "Today" }
        if let yesterday = c.date(byAdding: .day, value: -1, to: now), c.isDate(date, inSameDayAs: yesterday) {
            return prefix + "Yesterday"
        }
        if c.isDate(date, equalTo: now, toGranularity: .year) {
            return prefix + date.formatted(.dateTime.locale(locale).weekday(.wide).month(.abbreviated).day())
        }
        return prefix + date.formatted(.dateTime.locale(locale).year().month(.abbreviated).day())
    }
}

/// Groups are slices of the page in its original order. Use local day boundaries,
/// including daylight saving changes, without copying or sorting the mail.
struct InboxDateGroup: Identifiable {
    // A search can visit the same date twice, once for each kind of match.
    struct ID: Hashable {
        let day: Date
        let related: Bool
    }
    let day: Date
    let rows: ArraySlice<MailRow>
    var id: ID { ID(day: day, related: rows.first?.related == true) }

    static func group(_ rows: [MailRow], calendar: Calendar = .current, now: Date = Date()) -> [Self] {
        if rows.first?.followUp != nil { return followUps(rows, calendar: calendar, now: now) }
        var groups = [Self]()
        var start = rows.startIndex
        while start < rows.endIndex {
            let day = calendar.startOfDay(for: rows[start].date)
            let related = rows[start].related == true
            var end = start + 1
            while end < rows.endIndex && (rows[end].related == true) == related && rows[end].date >= day { end += 1 }
            groups.append(Self(day: day, rows: rows[start..<end]))
            start = end
        }
        return groups
    }
}

struct InboxDay: View {
    let row: MailRow
    let first: Bool
    let now: Date
    var body: some View {
        Text(row.followUp?.dayName(at: now) ?? row.dayName(at: now))
            #if os(macOS)
            .font(.system(size: 12, weight: .medium)).padding(.top, 9).padding(.bottom, 5)
            #else
            .font(.footnote.weight(.semibold)).padding(.top, first ? 5 : 15).padding(.bottom, 4)
            #endif
            .foregroundStyle(MailColor.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

private extension Workspace.SearchControl {
    var title: String {
        switch self {
        case .search: "Search online"
        case .more: "Find more online"
        case .retry: "Retry online search"
        }
    }

    var identifier: String {
        switch self {
        case .search: "mail.searchOnline"
        case .more: "mail.findMoreOnline"
        case .retry: "mail.retryOnlineSearch"
        }
    }
}

extension Workspace {
    var coverageMessage: String? {
        if offline { return "Offline. Showing cached mail." }
        if providerSearch == .searching || providerSearch == .interrupted || hasMoreOnline { return nil }
        if onlineSearchLimited { return "The provider limited this search." }
        if remoteLimited || (incomplete && !query.isEmpty) { return "Results may be incomplete." }
        return nil
    }
}

struct CoverageNotice: View {
    @Environment(Workspace.self) private var model
    @State private var lastWake = Date.distantPast
    var body: some View {
        let issues = model.syncIssuesInScope(at: max(.now, lastWake))
        let warning = issues.first
        if let message = warning?.displayMessage ?? model.coverageMessage {
            HStack(spacing: 8) {
                Image(systemName: warning?.symbol ?? (model.offline ? "wifi.slash" : "info.circle"))
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    if let warning, model.accountId == nil && model.accounts.count > 1 {
                        Text(verbatim: warning.account.shortName)
                            .fontWeight(.medium).lineLimit(1).truncationMode(.middle)
                    }
                    Text(verbatim: message)
                    if let warning, !warning.isProviderPause, let pause = warning.pauseLabel {
                        Text(verbatim: pause).font(.caption)
                    } else if let warning, let checked = model.lastSyncNote(warning.account) {
                        Text(verbatim: checked).font(.caption)
                    }
                }
                Spacer(minLength: 0)
                if issues.count > 1 {
                    Menu {
                        ForEach(issues, id: \.account.id) { issue in
                            Button { model.openSyncSettings(issue) } label: {
                                Text(verbatim: issue.account.shortName)
                                Text(verbatim: issue.displayMessage)
                            }
                        }
                    } label: {
                        Text("Accounts (\(issues.count))")
                    }
                    .fixedSize()
                    .accessibilityLabel("Account status, \(issues.count) accounts")
                } else if let warning, !warning.isProviderPause {
                    let action = model.inboxRecovery(for: warning)
                    Button { model.recoverInbox(warning, with: action) } label: {
                        Text(verbatim: action.rawValue).padding(.horizontal, 6).padding(.vertical, 4)
                    }
                    .disabled(action == .checking)
                    .id(action)
                    .id(warning.account)
                    #if os(macOS)
                    .buttonStyle(QuietButton())
                    #else
                    .buttonStyle(.borderless)
                    #endif
                    .foregroundStyle(MailColor.accent)
                    .fixedSize()
                    .accessibilityLabel(Text(verbatim: action.label(for: warning.account)))
                    #if os(macOS)
                    .desktopIdentifier("mail.syncAccount")
                    #endif
                }
            }
            .font(.callout).foregroundStyle(MailColor.secondary)
            .padding(.horizontal, 22).padding(.vertical, 9)
            .redrawHistory(at: issues.compactMap(\.pause).min(), lastWake: $lastWake)
        }
        HistoryButton()
        let controls = model.onlineControls
        if model.providerSearch == .searching || !controls.isEmpty {
            HStack(spacing: 16) {
                if controls.isEmpty {
                    Text("Searching online…").foregroundStyle(MailColor.secondary)
                }
                ForEach(controls, id: \.self) { action in
                    let busy = model.activeOnlineControl == action
                    let label = busy ? "Searching online…" : action.title
                    let shortRetry = !busy && action == .retry && controls.contains(.more)
                    Button { model.remoteSearch(more: action == .more) } label: {
                        Text(shortRetry ? "Retry" : label).touchTarget()
                    }
                    .accessibilityLabel(label)
                    .accessibilityIdentifier(action.identifier)
                    .disabled(model.providerSearch == .searching && !busy)
                }
            }
            .buttonStyle(.borderless).font(.callout)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 22)
            #if os(macOS)
            .padding(.vertical, 7)
            #else
            .frame(minHeight: 44)
            #endif
        }
    }
}

// Only the label needs to wake when a folder pause ends, even if the pull is still queued.
extension View {
    func redrawHistory(at deadline: Date?, lastWake: Binding<Date>) -> some View {
        task(id: deadline) {
            guard let deadline else { return }
            do { try await Task.sleep(for: .seconds(max(0, deadline.timeIntervalSinceNow))) }
            catch { return }
            guard !Task.isCancelled else { return }
            lastWake.wrappedValue = max(lastWake.wrappedValue, deadline)
        }
    }
}

private struct HistoryButton: View {
    @Environment(Workspace.self) private var model
    @State private var lastWake = Date.distantPast

    var body: some View {
        let display = model.historyDisplay(at: max(.now, lastWake))
        VStack(spacing: 0) {
            ForEach(display.rows) { row in
                historyButton(row)
            }
        }
        .redrawHistory(at: display.refreshAt, lastWake: $lastWake)
    }

    private func historyButton(_ row: Workspace.HistoryRow) -> some View {
        let history = row.notice
        return Button { model.openHistorySettings(history) } label: {
            HStack(spacing: 5) {
                if history.needsAttention {
                    Image(systemName: "exclamationmark.triangle")
                        .accessibilityHidden(true)
                }
                HistoryProgressLabel(title: history.title, name: history.name, count: row.count)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: "chevron.right").accessibilityHidden(true)
            }
            .font(.caption).foregroundStyle(MailColor.secondary)
            .padding(.horizontal, 22).padding(.vertical, 6)
            #if os(iOS)
            .frame(minHeight: 44)
            #endif
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(Text(verbatim: row.detail))
        .accessibilityLabel(Text(verbatim: row.detail))
        .accessibilityHint("Show account status")
    }
}

struct HistoryProgressLabel: View {
    let title: String
    let name: String?
    let count: String?

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 5) {
                heading
                if let count { Text(verbatim: "· \(count)") }
            }
            .fixedSize()

            if let count {
                VStack(alignment: .leading, spacing: 2) {
                    heading
                    Text(verbatim: count)
                }
                .fixedSize()
            }

            VStack(alignment: .leading, spacing: 2) {
                if let count {
                    ViewThatFits(in: .horizontal) {
                        Text(verbatim: "\(title) · \(count)").fixedSize()
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: title)
                            Text(verbatim: count)
                        }
                        .lineLimit(nil)
                    }
                } else {
                    Text(verbatim: title).lineLimit(nil)
                }
                if let name {
                    Text(verbatim: name).lineLimit(1).truncationMode(.middle)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .monospacedDigit()
    }

    private var heading: some View {
        HStack(spacing: 5) {
            Text(verbatim: title)
            if let name {
                Text("·")
                Text(verbatim: name)
            }
        }
    }
}

struct SelectionTools: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        HStack(spacing: 4) {
            Button { model.clearMarks() } label: {
                Image(systemName: "xmark").frame(width: 28, height: 28).touchTarget()
            }
            .help("Clear selection").accessibilityLabel("Clear selection")
            .accessibilityIdentifier("selection.clear")
            let count = model.marked.count
            if count == 0 {
                Button(model.selectLoadedTitle) { model.selectLoaded() }
                    .disabled(!model.canSelectLoaded).touchTarget()
                    .accessibilityIdentifier("selection.all")
                Spacer(minLength: 0)
            } else {
                ViewThatFits(in: .horizontal) {
                    Text("\(count) selected").fixedSize()
                    Text("\(count)").fixedSize()
                }
                .monospacedDigit()
                .accessibilityLabel("\(count) selected")
                Spacer(minLength: 0)
                if model.canMarkDone(model.activeKeys) {
                    action(.archive, "Done", "checkmark", title: true)
                } else if MailCommand.moveToInbox.available(in: model) {
                    action(.moveToInbox, "Move to Inbox", MailView.inbox.icon)
                }
                let read = MailCommand.marksRead(in: model)
                action(.read, read ? "Mark as read" : "Mark as unread", read ? "envelope.open" : "envelope")
                action(.trash, "Move to Trash", "trash")
            }
        }
        #if os(macOS)
        .buttonStyle(QuietButton()).font(.system(size: 13, weight: .medium))
        #else
        .buttonStyle(.plain).font(.subheadline.weight(.medium))
        #endif
        .foregroundStyle(MailColor.ink)
        .padding(.horizontal, 10).frame(minHeight: 48)
        .background(MailColor.paper)
        .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
    }

    private func action(_ command: MailCommand, _ label: String, _ icon: String, title: Bool = false) -> some View {
        Button {
            guard !model.marked.isEmpty else { return }
            command.run(in: model)
        } label: {
            ViewThatFits(in: .horizontal) {
                if title {
                    Label(label, systemImage: icon).labelStyle(.titleAndIcon)
                        .padding(.horizontal, 8).fixedSize()
                }
                Image(systemName: icon).frame(width: 30, height: 28)
            }
            .frame(minHeight: 28).touchTarget()
        }
        .disabled(!command.available(in: model))
        .accessibilityIdentifier("selection." + command.id)
        .accessibilityLabel(Text(verbatim: label))
        .help(command == .archive ? "Move to Done  E" : label)
    }
}

/// The inbox uses the shortest unambiguous mailbox label. The reader, help and
/// accessibility text keep the address, as does the sending identity in a draft.
extension MailAccount {
    var inboxAccessibilityName: String {
        if email.isEmpty || shortName == email { return shortName }
        return sample ? "\(sampleLabel), \(email)" : email
    }

    #if os(macOS)
    /// Use the account menu's number when a letter alone would be ambiguous.
    /// Compute these once per account change, never while scrolling.
    static func inboxMarks(_ accounts: [MailAccount]) -> [String: String] {
        guard accounts.count > 1 else { return [:] }
        let labels = inboxLabels(accounts)
        let initials = labels.compactMapValues { label -> String? in
            guard let letter = label.first(where: { $0.isLetter }) else { return nil }
            return String(letter.uppercased().prefix(1))
        }
        let groups = Dictionary(grouping: initials.values, by: { $0 })
        var marks = [String: String]()
        for (index, account) in accounts.enumerated() {
            if let letter = initials[account.id], groups[letter]?.count == 1 {
                marks[account.id] = letter
            } else {
                marks[account.id] = String(index + 1)
            }
        }
        return marks
    }
    #endif

    /// Keep the receiving account visible even when only one sender is on the loaded page.
    static func rowLabels(_ accounts: [MailAccount], selectedAccount: String?) -> [String: String] {
        guard selectedAccount == nil, accounts.count > 1 else { return [:] }
        return inboxLabels(accounts)
    }

    static func inboxLabels(_ accounts: [MailAccount]) -> [String: String] {
        let parsed = accounts.compactMap { account -> (id: String, local: String, domain: String)? in
            guard !account.sample, let at = account.email.lastIndex(of: "@") else { return nil }
            let domain = String(account.email[account.email.index(after: at)...]).lowercased()
            return (account.id, String(account.email[..<at]), domain)
        }
        let domains = Dictionary(grouping: parsed, by: \.domain)
        let locals = Dictionary(grouping: parsed) { $0.local.lowercased() }
        var names = Dictionary(accounts.map { ($0.id, $0.shortName) }, uniquingKeysWith: { first, _ in first })
        if accounts.contains(where: { !$0.sample }) {
            for account in accounts where account.sample { names[account.id] = account.sampleLabel }
        }
        for address in parsed where !address.domain.isEmpty && !address.local.isEmpty {
            if domains[address.domain]?.count == 1 { names[address.id] = address.domain }
            else if locals[address.local.lowercased()]?.count == 1 { names[address.id] = address.local }
        }
        let collisions = Dictionary(grouping: names.values) { $0.lowercased() }
        for account in accounts where !account.sample {
            if let name = names[account.id], collisions[name.lowercased()]?.count != 1 {
                names[account.id] = account.email
            }
        }
        return names
    }
}

#if os(macOS)
struct ConversationTable: View {
    @Environment(Workspace.self) private var model
    @Environment(\.locale) private var locale
    let compact: Bool
    @State private var now = Date()
    static let headingHeight: CGFloat = 27

    var body: some View {
        VStack(spacing: 0) {
            CoverageNotice()
            if model.rows.isEmpty && !model.showsPageProgress {
                EmptyMailbox()
            } else {
                InboxViewport(model: model, compact: compact, locale: locale, now: now)
            }
            if model.selecting || !model.marked.isEmpty { SelectionTools() }
        }
        .followUpClock(model.rows, now: $now)
    }
}

/// Read a consistent page in SwiftUI. A covered inbox can accept updates
/// without formatting or laying out the conversations behind the reader.
private struct InboxViewport: NSViewRepresentable {
    let model: Workspace
    let rows: [MailRow]
    let accounts: [MailAccount]
    let accountId: String?
    let folder: MailView
    let selection: MailKey?
    let marked, queuedReplyKeys: Set<MailKey>
    let selecting, more, compact, editingSearch: Bool
    let canFile: Bool
    let query: String
    let locale: Locale
    let now: Date
    let showingInbox: Bool
    #if SPOKE_BENCHMARK
    let victim: MailKey?
    #endif
    @Environment(\.isEnabled) var enabled

    init(model: Workspace, compact: Bool, locale: Locale, now: Date) {
        self.model = model
        self.compact = compact
        self.locale = locale
        self.now = now
        rows = model.rows
        accounts = model.accounts
        accountId = model.accountId
        folder = model.folder
        selection = model.selection
        marked = model.marked
        queuedReplyKeys = model.queuedReplyKeys
        selecting = model.selecting
        canFile = model.canFileConversations
        editingSearch = model.editingSearch
        showingInbox = model.showingInbox
        more = model.more
        query = model.query
        #if SPOKE_BENCHMARK
        victim = model.benchmarkVictim
        #endif
    }

    func makeNSView(context: Context) -> InboxScroll { InboxScroll(frame: .zero) }

    func updateNSView(_ scroll: InboxScroll, context: Context) {
        scroll.show(self)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: InboxScroll, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions()
    }
}

/// A day's origin depends only on the number of rows and headings before it.
/// A jump to a distant selection can skip all the intervening views.
@MainActor
struct InboxLayout {
    let days: [InboxDateGroup]
    let count: Int
    let rowHeight: CGFloat
    let heading = ConversationTable.headingHeight
    // Ordinary mail keeps its fixed-height path. Only search results that
    // need a comparison add two lines to the running height.
    static let comparisonHeight: CGFloat = 38
    private let extras: [CGFloat]

    init(days: [InboxDateGroup], compact: Bool) {
        self.days = days
        count = days.last?.rows.endIndex ?? 0
        rowHeight = compact ? 27 : 40
        var offsets = [CGFloat]()
        var total: CGFloat = 0
        for group in days {
            for (index, row) in group.rows.enumerated() {
                if row.searchMatch?.showsLatest(in: row) == true {
                    if offsets.isEmpty {
                        offsets = Array(repeating: 0, count: group.rows.startIndex + index + 1)
                        offsets.reserveCapacity(count + 1)
                    }
                    total += Self.comparisonHeight
                }
                if !offsets.isEmpty { offsets.append(total) }
            }
        }
        extras = offsets
    }

    private func distance(to index: Int) -> CGFloat {
        CGFloat(index) * rowHeight + (extras.isEmpty ? 0 : extras[index])
    }

    func height(of index: Int) -> CGFloat {
        extras.isEmpty ? rowHeight : rowHeight + extras[index + 1] - extras[index]
    }

    func start(_ day: Int) -> CGFloat {
        let index = day < days.count ? days[day].rows.startIndex : count
        return distance(to: index) + CGFloat(day) * heading
    }

    var height: CGFloat { start(days.count) }

    func day(at y: CGFloat) -> Int {
        var low = 0, high = days.count
        while low < high {
            let middle = (low + high) / 2
            if start(middle + 1) <= y { low = middle + 1 } else { high = middle }
        }
        return low
    }

    func origin(of index: Int, day: Int) -> CGFloat {
        distance(to: index) + CGFloat(day + 1) * heading
    }

    func newMailOffset(_ arrivals: InboxArrivals, viewportHeight: CGFloat) -> CGFloat? {
        func offset(_ index: Int) -> CGFloat? {
            guard let day = days.firstIndex(where: { $0.rows.indices.contains(index) }) else { return nil }
            return origin(of: index, day: day) - heading
        }
        // The pinned date covers the first part of the viewport. Other
        // dates between the two messages need space as well.
        let target = arrivals.target { first, last, more in
            guard let top = offset(first), let end = offset(last) else { return false }
            let reserve = more ? NewMailButton.height + NewMailButton.inset : 0
            return end - top + heading + height(of: last) + reserve <= viewportHeight
        }
        return target.flatMap { offset($0.index) }
    }

    func visibleRows(day: Int, in rect: CGRect) -> Range<Int> {
        let range = days[day].rows.indices
        let top = start(day) + heading
        func clamp(_ offset: CGFloat) -> Int {
            min(range.upperBound, range.lowerBound + max(0, Int(offset)))
        }
        // The full-width heading obscures the rows beneath it. Keep partially
        // visible rows, but leave covered buttons out of the focus and AX trees.
        let visibleTop = min(rect.maxY, rect.minY + heading)
        if extras.isEmpty {
            return clamp(floor((visibleTop - top) / rowHeight))..<clamp(ceil((rect.maxY - top) / rowHeight))
        }
        func partition(_ before: (Int) -> Bool) -> Int {
            var lo = range.lowerBound, hi = range.upperBound
            while lo < hi {
                let mid = lo + (hi - lo) / 2
                if before(mid) { lo = mid + 1 } else { hi = mid }
            }
            return lo
        }
        let first = partition { origin(of: $0 + 1, day: day) <= visibleTop }
        guard visibleTop < rect.maxY else { return first..<first }
        let end = partition { origin(of: $0, day: day) < rect.maxY }
        return first..<end
    }

    /// Preserve the first surviving conversation's position. A reader at the
    /// top should see incoming mail immediately. A scrolled reader should not
    /// lose their place when the density or search results change.
    func anchoredTop(from old: InboxLayout, in rect: CGRect, excluding arrivals: Set<MailKey> = []) -> CGFloat? {
        guard rect.minY > 0 else { return nil }
        var offsets = [MailKey: CGFloat]()
        func adjusted(_ y: CGFloat, at index: Int) -> CGFloat {
            heading + (y < 0 ? y * height(of: index) : y)
        }
        var day = old.day(at: rect.minY)
        while day < old.days.count && old.start(day) < rect.maxY {
            for index in old.visibleRows(day: day, in: rect) {
                let key = old.days[day].rows[index].id
                // Measure from the unobscured edge so repeated width changes
                // cannot bring another row into view and move the anchor.
                let y = old.origin(of: index, day: day) - rect.minY - old.heading
                let offset = y < 0 ? y / old.height(of: index) : y
                // Most updates leave the first visible row at the same index.
                if offsets.isEmpty, days.indices.contains(day), days[day].rows.indices.contains(index),
                   days[day].rows[index].id == key, !arrivals.contains(key) {
                    return origin(of: index, day: day) - adjusted(offset, at: index)
                }
                offsets[key] = offset
            }
            day += 1
        }
        guard let firstOffset = offsets.values.min() else { return nil }
        // The anchor itself may have been archived. Prefer the earliest visible
        // survivor, even when an incoming message has reordered the page.
        var best: (offset: CGFloat, top: CGFloat)?
        for (day, group) in days.enumerated() {
            for index in group.rows.indices {
                guard let offset = offsets[group.rows[index].id], offset < (best?.offset ?? .infinity) else { continue }
                // A reply can take the anchor itself to the top. Stay with its neighbours.
                if arrivals.contains(group.rows[index].id) { continue }
                best = (offset, origin(of: index, day: day) - adjusted(offset, at: index))
                if offset == firstOffset { return best?.top }
            }
        }
        return best?.top
    }

    func reveal(_ index: Int, in rect: CGRect) -> CGFloat {
        guard index > 0, let day = days.firstIndex(where: { $0.rows.indices.contains(index) }) else { return 0 }
        let y = origin(of: index, day: day)
        if y < rect.minY + heading {
            let preceding = min(rowHeight, max(0, rect.height - heading - height(of: index)))
            return max(0, y - heading - preceding)
        }
        return max(rect.minY, min(y - heading, y + height(of: index) - rect.height))
    }
}

private final class InboxDocument: NSView {
    override var isFlipped: Bool { true }

    // Pinned headings paint above the rows but precede them in reading order.
    var readingOrder: [NSView] = []
    override func accessibilityChildren() -> [Any]? {
        NSAccessibility.unignoredChildren(from: readingOrder)
    }
}

private final class InboxScroll: NSScrollView {
    private let document = InboxDocument(frame: .zero)
    private var page: InboxViewport?
    private var displayed: InboxViewport?
    private var columns: InboxListColumns?
    private var marks = [String: String]()
    private var displayedLayout: InboxLayout?
    private var rows = [MailKey: InboxRow]()
    private var waitingRows = [InboxRow]()
    private var headings = [InboxDateGroup.ID: NSHostingView<DayHeading>]()
    private var footer: NSHostingView<InboxFooter>?
    private var arrivals = InboxArrivals()
    private var newMail: NSHostingView<NewMailButton>?
    private var lastVisible: MailKey?
    private var renderedBounds: NSRect?
    private var rendering = false
    private weak var hoveredRow: InboxRow?
    private lazy var rowTracking = NSTrackingArea(rect: .zero, options: [
        .mouseEnteredAndExited, .mouseMoved, .activeInKeyWindow, .inVisibleRect
    ], owner: self, userInfo: nil)

    override init(frame: NSRect) {
        super.init(frame: frame)
        drawsBackground = false
        hasVerticalScroller = true
        autohidesScrollers = true
        automaticallyAdjustsContentInsets = false
        documentView = document
        addTrackingArea(rowTracking)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func reflectScrolledClipView(_ clipView: NSClipView) {
        super.reflectScrolledClipView(clipView)
        if clipView === contentView { refresh() }
    }

    override func layout() {
        super.layout()
        refresh()
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        refresh()
        updateHover()
    }

    override func viewDidHide() {
        super.viewDidHide()
        clearHover()
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if let window {
            NotificationCenter.default.removeObserver(self, name: NSWindow.didResignKeyNotification, object: window)
            NotificationCenter.default.removeObserver(self, name: NSWindow.didBecomeKeyNotification, object: window)
        }
        clearHover()
        super.viewWillMove(toWindow: newWindow)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard let window else { return }
        for name in [NSWindow.didResignKeyNotification, NSWindow.didBecomeKeyNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(keyChanged), name: name, object: window)
        }
        updateHover()
    }

    @objc private func keyChanged(_ notification: Notification) {
        if notification.name == NSWindow.didResignKeyNotification { clearHover() }
        else { updateHover() }
    }

    override func mouseEntered(with event: NSEvent) {
        if event.trackingArea === rowTracking { updateHover(animated: true) }
        else { super.mouseEntered(with: event) }
    }

    override func mouseMoved(with event: NSEvent) {
        super.mouseMoved(with: event)
        updateHover(animated: true)
    }

    override func mouseExited(with event: NSEvent) {
        if event.trackingArea === rowTracking { clearHover() }
        else { super.mouseExited(with: event) }
    }

    private func clearHover() {
        hoveredRow?.setPointer(nil)
        hoveredRow = nil
    }

    // Resolve the actual hit after positioning the pinned headings and
    // rebinding rows. Scrolling need not deliver a mouse exit or entry.
    private func updateHover(animated: Bool = false) {
        guard let window, window.isKeyWindow, !isHiddenOrHasHiddenAncestor,
              let root = window.contentView, let layout = displayedLayout else { return clearHover() }
        let point = window.mouseLocationOutsideOfEventStream
        let local = document.convert(point, from: nil)
        let visible = document.visibleRect
        let top = max(visible.minY, contentView.bounds.minY + layout.heading)
        guard visible.contains(local), local.y >= top else { return clearHover() }
        var hit = root.hitTest(root.superview?.convert(point, from: nil) ?? point)
        while let view = hit, view !== document {
            if let row = view as? InboxRow, row.superview === document {
                // Only the first line carries controls, even on a comparison.
                guard row.frame.minY >= top, row.frame.minY + layout.rowHeight <= visible.maxY else {
                    return clearHover()
                }
                if row !== hoveredRow { clearHover() }
                hoveredRow = row
                row.setPointer(row.convert(local, from: document), animated: animated)
                return
            }
            hit = view.superview
        }
        clearHover()
    }

    func show(_ page: InboxViewport) {
        self.page = page
        renderedBounds = nil
        refresh()
    }

    private func refresh() {
        guard !rendering, let page, !isHiddenOrHasHiddenAncestor, !contentView.bounds.isEmpty,
              renderedBounds != contentView.bounds else { return }
        rendering = true
        defer { rendering = false }
        let width = contentView.bounds.width
        let previous = displayed
        let accountsChanged = previous?.accounts != page.accounts || previous?.accountId != page.accountId
        if accountsChanged {
            marks = MailAccount.rowLabels(page.accounts, selectedAccount: page.accountId)
        }
        if accountsChanged || document.frame.width != width || previous?.locale != page.locale {
            columns = InboxListColumns(width: width, locale: page.locale, accountCount: marks.count)
        }
        guard let columns else { return }
        // Midnight changes the headings. A due follow-up can also move between groups.
        let changed = previous?.rows != page.rows
        var moved = Set<MailKey>()
        let place = page.showingInbox ? page.model.takeInboxPlace() : nil
        if let place { arrivals = place.arrivals }
        if place != nil || changed || previous?.accountId != page.accountId || previous?.showingInbox != page.showingInbox {
            moved = arrivals.update(accountId: page.accountId, rows: page.showingInbox ? page.rows : [],
                                    atTop: place == nil && contentView.bounds.minY <= 0)
        }
        let rowsChanged = changed || previous?.now != page.now
        let layout: InboxLayout
        if !rowsChanged, previous?.compact == page.compact, let old = displayedLayout {
            layout = old
        } else {
            let days = rowsChanged ? InboxDateGroup.group(page.rows, now: page.now) : displayedLayout?.days ?? []
            layout = InboxLayout(days: days, compact: page.compact)
        }
        let priorBounds = renderedBounds ?? contentView.bounds
        let footerHeight: CGFloat = page.more ? 68 : 0
        let size = NSSize(width: width, height: max(contentView.bounds.height, layout.height + footerHeight + 28))
        if document.frame.size != size { document.setFrameSize(size) }
        var reveal: CGFloat?
        if place?.atTop == true {
            reveal = 0
        } else if let place, let index = page.rows.firstIndex(where: { $0.id == place.key }),
           let day = layout.days.firstIndex(where: { $0.rows.indices.contains(index) }) {
            reveal = layout.origin(of: index, day: day) - layout.heading - place.offset * layout.height(of: index)
        } else if let previous, previous.query != page.query || previous.folder != page.folder {
            reveal = 0
        } else if previous?.selection != page.selection || previous?.accountId != page.accountId,
                  let selection = page.selection, let index = page.rows.firstIndex(where: { $0.id == selection }) {
            reveal = layout.reveal(index, in: contentView.bounds)
        } else if let old = displayedLayout, previous?.accountId == page.accountId,
                  rowsChanged || old.rowHeight != layout.rowHeight || priorBounds.height > contentView.bounds.height {
            let promoted = moved.union(arrivals.keys)
            reveal = layout.anchoredTop(from: old, in: priorBounds, excluding: promoted)
            // Keep new arrivals in sight at the top. Otherwise move the anchor
            // only as far as needed to keep a fully visible selection in view.
            if priorBounds.minY > 0 || previous?.rows.first?.id == page.rows.first?.id,
               let selection = page.selection, let frame = rows[selection]?.frame,
               frame.minY >= priorBounds.minY + old.heading, frame.maxY <= priorBounds.maxY,
               let index = page.rows.firstIndex(where: { $0.id == selection }),
               !promoted.contains(selection),
               let day = layout.days.firstIndex(where: { $0.rows.indices.contains(index) }) {
                let y = layout.origin(of: index, day: day)
                let bottom = y + layout.height(of: index) - contentView.bounds.height
                reveal = min(y - layout.heading, max(reveal ?? priorBounds.minY, bottom))
            }
        }
        if let reveal {
            let top = max(0, min(reveal, size.height - contentView.bounds.height))
            if top != contentView.bounds.minY { contentView.scroll(to: NSPoint(x: 0, y: top)) }
        }
        displayed = page
        displayedLayout = layout
        let rect = contentView.bounds
        renderedBounds = rect
        if page.showingInbox {
            let day = layout.day(at: rect.minY)
            if rect.minY <= 0 {
                arrivals.reached(0)
                page.model.inboxPlace = page.rows.first.map { .init(key: $0.id, offset: 0, arrivals: arrivals, atTop: true) }
            } else if layout.days.indices.contains(day),
                      let index = layout.visibleRows(day: day, in: rect).first {
                arrivals.reached(index)
                let offset = (layout.origin(of: index, day: day) - rect.minY - layout.heading) / layout.height(of: index)
                page.model.inboxPlace = .init(key: page.rows[index].id, offset: offset, arrivals: arrivals)
            }
        }
        render(page, layout: layout, columns: columns, rect: rect, footerHeight: footerHeight)
    }

    private func render(_ page: InboxViewport, layout: InboxLayout, columns: InboxListColumns,
                        rect: CGRect, footerHeight: CGFloat) {
        let width = rect.width
        let days = layout.days
        var sections = [(day: Int, range: Range<Int>)]()
        var day = layout.day(at: rect.minY)
        while day < days.count && layout.start(day) < rect.maxY {
            sections.append((day, layout.visibleRows(day: day, in: rect)))
            day += 1
        }
        // Keep controls for keys still on screen, including the first responder.
        // Rebind only controls that just scrolled out or changed mailbox.
        let keys = Set(sections.flatMap { $0.range.map { page.rows[$0].id } })
        var spare = rows.keys.filter { !keys.contains($0) }.compactMap { rows.removeValue(forKey: $0) }
        var order = [NSView]()
        var paint = [NSView]()
        var pinned = [NSView]()
        for (day, range) in sections {
            let group = days[day]
            guard let first = group.rows.first else { continue }
            let title = DayHeading(row: first, leading: columns.leading + columns.sender, trailing: columns.trailing,
                                   locale: page.locale, now: page.now)
            let header = headings[group.id] ?? NSHostingView(rootView: title)
            if header.rootView != title { header.rootView = title }
            if header.superview == nil { header.sizingOptions = [] }
            let y = min(max(rect.minY, layout.start(day)), layout.start(day + 1) - layout.heading)
            let frame = CGRect(x: 0, y: y, width: width, height: layout.heading)
            if header.frame != frame { header.frame = frame }
            headings[group.id] = header
            order.append(header)
            pinned.append(header)
            for index in range {
                let row = page.rows[index]
                let view = rows[row.id] ?? spare.popLast() ?? waitingRows.popLast() ?? InboxRow(frame: .zero)
                let frame = NSRect(x: 0, y: layout.origin(of: index, day: day), width: width, height: layout.height(of: index))
                if view.frame != frame { view.frame = frame }
                view.show(TableEntry(source: view, model: page.model, row: row, due: row.followUp?.isDue(at: page.now) == true,
                                     queuedReply: page.queuedReplyKeys.contains(row.id), columns: columns,
                                     account: page.accounts.first { $0.id == row.accountId },
                                     accountMark: marks[row.accountId],
                                     selecting: page.selecting, selected: !page.selecting && page.selection == row.id,
                                     marked: page.marked.contains(row.id), enabled: page.enabled,
                                     focused: page.selection == row.id && !page.editingSearch,
                                     filingCommand: row.isInInbox ? .archive : (page.folder == .archive ? .moveToInbox : nil),
                                     filingEnabled: page.canFile))
                if view.isHidden { view.isHidden = false }
                #if SPOKE_BENCHMARK
                view.markFrame(first: index == 0, victim: page.victim, query: page.query)
                #endif
                rows[row.id] = view
                order.append(view)
                paint.append(view)
            }
        }
        for view in spare { view.detach() }
        // An account switch briefly has no rows. Leave the cleared controls
        // in their window, out of hit testing and accessibility order. Reuse
        // them top to bottom when the new page arrives.
        if page.rows.isEmpty {
            if !spare.isEmpty {
                waitingRows = document.subviews.reversed().compactMap { $0 as? InboxRow }
                for view in waitingRows { view.isHidden = true }
            }
            paint.append(contentsOf: waitingRows.reversed())
        } else {
            waitingRows.removeAll()
        }
        let dates = Set(sections.map { days[$0.day].id })
        headings = headings.filter { dates.contains($0.key) }
        paint += pinned
        if page.more, layout.height < rect.maxY {
            let button = footer ?? NSHostingView(rootView: InboxFooter(model: page.model))
            if button.superview == nil { button.sizingOptions = [] }
            button.frame = CGRect(x: 0, y: layout.height, width: width, height: footerHeight)
            footer = button
            paint.append(button)
            order.append(button)
        } else {
            footer = nil
        }
        if arrivals.pending && page.enabled {
            // Pin the same host as the clip moves. Scrolling never invalidates the SwiftUI page.
            let button = newMail ?? NSHostingView(rootView: NewMailButton { [weak self] in
                guard let self, !self.isHiddenOrHasHiddenAncestor,
                      let layout = self.displayedLayout,
                      let y = layout.newMailOffset(self.arrivals, viewportHeight: self.contentView.bounds.height) else { return }
                self.contentView.scroll(to: NSPoint(x: 0, y: y))
                self.reflectScrolledClipView(self.contentView)
            })
            if newMail == nil {
                button.setFrameSize(button.intrinsicContentSize)
                button.sizingOptions = []
                newMail = button
            }
            button.setFrameOrigin(NSPoint(x: (rect.midX - button.frame.width / 2).rounded(),
                                          y: max(rect.minY, rect.maxY - button.frame.height - NewMailButton.inset)))
            paint.append(button)
            order.insert(button, at: 0)
        } else {
            newMail = nil
        }
        document.readingOrder = order
        if document.subviews != paint { document.subviews = paint }
        updateHover()
        let end = page.more ? page.rows.last?.id : nil
        let visible = end.flatMap { keys.contains($0) ? $0 : nil }
        if let visible, visible != lastVisible { page.model.reachedEnd(visible) }
        lastVisible = visible
    }
}

private struct InboxFooter: View {
    let model: Workspace
    var body: some View {
        LoadOlderMail().environment(model).buttonStyle(.borderless)
            .padding(24).frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct DayHeading: View, Equatable {
    let row: MailRow
    let leading, trailing: CGFloat
    let locale: Locale
    let now: Date

    // Marking the first message read or changing its draft leaves the sticky date intact.
    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.row.listDate == rhs.row.listDate && lhs.row.followUp == rhs.row.followUp &&
            lhs.leading == rhs.leading && lhs.trailing == rhs.trailing &&
            lhs.locale == rhs.locale && lhs.now == rhs.now
    }

    var body: some View {
        HStack(spacing: 10) {
            Text(row.followUp?.dayName(at: now, locale: locale) ?? row.dayName(at: now, locale: locale))
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(MailColor.secondary)
                .lineLimit(1).layoutPriority(1)
                .accessibilityAddTraits(.isHeader)
            Rectangle().fill(MailColor.line).frame(height: 0.5).accessibilityHidden(true)
        }
        .padding(.top, 5)
        .padding(.leading, leading).padding(.trailing, trailing)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
    }
}

@MainActor
private struct TableEntry {
    weak var source: NSView?
    let model: Workspace
    let row: MailRow
    let due, queuedReply: Bool
    let columns: InboxListColumns
    let account: MailAccount?
    let accountMark: String?
    let selecting, selected, marked, enabled, focused: Bool
    let filingCommand: SwipeCommand?
    let filingEnabled: Bool

    func sameText(as other: Self) -> Bool {
        account == other.account && due == other.due && queuedReply == other.queuedReply
            && columns.clock == other.columns.clock && row == other.row
    }

    func sameControls(as other: Self) -> Bool {
        model === other.model && selected == other.selected && focused == other.focused && marked == other.marked
            && selecting == other.selecting && enabled == other.enabled && accountMark == other.accountMark
            && columns == other.columns && filingCommand == other.filingCommand && filingEnabled == other.filingEnabled
    }

    private var rowTitle: String {
        let subject = row.subject.isEmpty ? "(No subject)" : row.subject
        let compare = row.searchMatch?.showsLatest(in: row) == true
        let latest = compare ? "Latest message, " + row.date.formatted() + ", " + row.preview
            : row.followUp?.status(due: due) ?? row.date.formatted()
        return [row.listName, row.related == true ? "Related" : "", subject, account?.inboxAccessibilityName ?? "", latest, row.searchMatch?.spoken ?? ""]
            .filter { !$0.isEmpty }.joined(separator: ", ")
    }

    private var rowStatus: String {
        var flags = [String]()
        if row.unread { flags.append("Unread") }
        if row.starred { flags.append("Starred") }
        if row.hasDraft == true { flags.append("Saved draft") }
        if queuedReply { flags.append("Reply in Outbox") }
        if row.hasAttachments { flags.append("Has attachments") }
        if row.count > 1 { flags.append("\(row.count) messages") }
        return flags.joined(separator: ", ")
    }

    struct Labels {
        let time, title, status, help: String
    }

    var labels: Labels {
        Labels(time: row.listDate.formatted(columns.clock.format), title: rowTitle,
               status: rowStatus, help: account?.inboxAccessibilityName ?? row.sender)
    }

    func line(_ labels: Labels, tools: Bool, checkbox: Bool, filing: Bool) -> ConversationLine {
        ConversationLine(content: .init(row: row, columns: columns, time: labels.time,
                                        account: accountMark, showTools: tools, showCheckbox: checkbox,
                                        showFiling: filing, graphAccount: account?.provider == .graph, due: due,
                                        queuedReply: queuedReply),
                         title: labels.title, status: labels.status, help: labels.help,
                         selected: selected, marked: marked, open: activate, mark: mark,
                         run: { $0.run(row, in: model) },
                         offersMoveToInbox: filingCommand == .moveToInbox, filingEnabled: filingEnabled)
    }

    // Row controls need not take first responder. Let the search field's
    // normal blur handler finish the session in this table's window.
    private func finishSearchEditing() {
        guard model.editingSearch, let window = source?.window,
              let editor = window.firstResponder as? NSTextView,
              let field = editor.delegate as AnyObject? as? DesktopSearchInput.Field,
              field.currentEditor() === editor else { return }
        window.makeFirstResponder(nil)
    }

    func mark() {
        finishSearchEditing()
        model.toggleMark(row.id)
    }

    private func activate() {
        if model.selecting || NSEvent.modifierFlags.contains(.command) { mark(); return }
        if NSEvent.modifierFlags.contains(.shift), model.selection != nil {
            finishSearchEditing()
            model.markRange(through: row.id)
            return
        }
        open()
    }

    private func open() {
        finishSearchEditing()
        model.open(row.id)
        model.readSelection()
    }

    func menu() -> NSMenu {
        let menu = NSMenu()
        menu.autoenablesItems = false
        menu.addItem(InboxAction(marked ? "Deselect" : "Select", run: mark))
        menu.addItem(InboxAction("Open", run: open))
        menu.addItem(.separator())
        for action in SwipeCommand.allCases {
            if action == .archive && !row.isInInbox || action == .moveToInbox && row.isInInbox { continue }
            let item = InboxAction(action.title) { action.run(row, in: model) }
            item.image = NSImage(systemSymbolName: action.icon(row), accessibilityDescription: nil)
            item.isEnabled = action.available(row, in: model)
            menu.addItem(item)
        }
        return menu
    }
}

private final class InboxAction: NSMenuItem {
    private let run: () -> Void

    init(_ name: String, run: @escaping () -> Void) {
        self.run = run
        super.init(title: name, action: #selector(invoke), keyEquivalent: "")
        target = self
    }

    @available(*, unavailable)
    required init(coder: NSCoder) { fatalError() }

    @objc private func invoke() { run() }
}

/// Keep the row as the keyboard target. Each quick action has only its
/// own hit rectangle and is also available from the row's VoiceOver actions.
private final class InboxActionButton: NSButton {
    private var run: (() -> Void)?
    var hovered = false {
        didSet { if hovered != oldValue { needsDisplay = true } }
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        title = ""
        isBordered = false
        refusesFirstResponder = true
        imagePosition = .imageOnly
        imageHugsTitle = true
        imageScaling = .scaleNone
        target = self
        action = #selector(activate)
        wantsLayer = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func mouseDown(with event: NSEvent) {
        // A row can slide under the pointer between clicks. Only the first
        // click of a double-click belongs to the action the user saw.
        guard event.clickCount < 2 else { return }
        super.mouseDown(with: event)
    }

    @objc private func activate() {
        guard isEnabled, superview != nil else { return }
        run?()
    }

    override func menu(for event: NSEvent) -> NSMenu? { superview?.menu(for: event) }

    func configure(symbol: String?, label: String, tint: NSColor, caption: String = "", run: @escaping () -> Void) {
        self.run = run
        if caption != title {
            font = .systemFont(ofSize: 12, weight: .medium)
            title = caption
            imagePosition = symbol == nil ? .noImage : (caption.isEmpty ? .imageOnly : .imageLeading)
        }
        setAccessibilityLabel(label)
        image = symbol.flatMap { NSImage(systemSymbolName: $0, accessibilityDescription: nil) }?
            .withSymbolConfiguration(.init(pointSize: 13, weight: .medium))
        contentTintColor = tint
    }

    func reveal() {
        guard !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion else { return }
        // Animate only the glyphs. Hit regions and text are final immediately.
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0.35
        fade.toValue = 1
        fade.duration = 0.1
        fade.timingFunction = CAMediaTimingFunction(name: .easeOut)
        layer?.add(fade, forKey: "reveal")
    }

    override func draw(_ dirtyRect: NSRect) {
        if isEnabled && (hovered || isHighlighted) {
            let height = min(23, bounds.height - 2)
            let rect = NSRect(x: 3, y: floor((bounds.height - height) / 2),
                              width: bounds.width - 6, height: height)
            NSColor.labelColor.withAlphaComponent(isHighlighted ? 0.18 : 0.09).setFill()
            NSBezierPath(roundedRect: rect, xRadius: 5, yRadius: 5).fill()
        }
        super.draw(dirtyRect)
    }
}

private final class InboxRow: NSView {
    private let button = ConversationLine.RowButton(frame: .zero)
    private var controls = [InboxActionButton]()
    private var entry: TableEntry?
    private var labels: TableEntry.Labels?
    private var hover = false

    override init(frame: NSRect) {
        super.init(frame: frame)
        addSubview(button)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    func setPointer(_ point: NSPoint?, animated: Bool = false) {
        let inside = point != nil && entry?.enabled == true
        if hover != inside {
            hover = inside
            update(animated: animated)
        }
        for control in controls {
            control.hovered = inside && point.map { control.frame.contains($0) } == true
        }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        guard let entry, entry.enabled else { return nil }
        return entry.menu()
    }

    func detach() {
        if let responder = window?.firstResponder as? NSView, responder.isDescendant(of: self) {
            window?.makeFirstResponder(nil)
        }
        button.invalidateActions()
        #if SPOKE_BENCHMARK
        marker?.removeFromSuperview()
        marker = nil
        #endif
        for control in controls { control.removeFromSuperview() }
        controls.removeAll()
        hover = false
        entry = nil
        labels = nil
    }

    func show(_ next: TableEntry) {
        let columns = next.columns
        let frame = NSRect(x: columns.leading, y: 0, width: max(0, bounds.width - columns.leading - columns.trailing),
                           height: bounds.height)
        // Selection and hover change controls without changing the clock or
        // VoiceOver text. Always bind actions to the current entry.
        if let entry, entry.sameText(as: next) {
            if button.frame == frame, entry.sameControls(as: next) { return }
        } else {
            if let entry, entry.row.id != next.row.id { detach() }
            labels = next.labels
        }
        entry = next
        if button.frame != frame { button.frame = frame }
        button.isEnabled = next.enabled
        update(rebind: true)
    }

    private func update(rebind: Bool = false, animated: Bool = false) {
        guard let entry else { return }
        needsDisplay = true
        let row = entry.row
        let fits = !entry.selecting && entry.columns.fitsActions(in: button.frame.width)
        let tools = hover && fits
        let filing = entry.selected && fits && entry.filingCommand != nil
        let checkbox = (hover || entry.marked || entry.selecting) && button.frame.width >= InboxListColumns.checkboxWidth
        if rebind, let labels {
            button.show(entry.line(labels, tools: tools, checkbox: checkbox, filing: filing))
        } else {
            button.line.showControls(tools: tools, checkbox: checkbox)
        }
        let extra = row.searchMatch?.showsLatest(in: row) == true ? InboxLayout.comparisonHeight : 0
        let height = bounds.height - extra
        func control(_ index: Int, frame: NSRect) -> InboxActionButton {
            if index == controls.count {
                let view = InboxActionButton(frame: frame)
                addSubview(view)
                controls.append(view)
                if animated { view.reveal() }
            }
            let view = controls[index]
            view.isEnabled = entry.enabled
            view.frame = frame
            return view
        }
        // Keep the selected row's Done button in the same hit region through
        // pointer entry and exit. Only the other controls come and go on hover.
        let width = InboxListColumns.toolWidth
        let filingWidth = InboxListColumns.filingWidth(in: button.frame.width)
        let start = button.frame.minX + entry.columns.hoverActions(in: button.frame.width).lowerBound
        var count = 0
        defer {
            while controls.count > count { controls.removeLast().removeFromSuperview() }
        }
        func action(_ command: SwipeCommand, _ label: String, slot: Int) {
            let rect = NSRect(x: start + CGFloat(slot) * width, y: extra + floor((height - 27) / 2),
                              width: slot == 3 ? filingWidth : width, height: 27)
            let tool = control(count, frame: rect)
            count += 1
            tool.isEnabled = entry.enabled && command.available(row, in: entry.model)
            tool.toolTip = command == .archive ? "Move to Done  E" : label
            let titled = slot == 3 && filingWidth > width
            let title = command == .archive ? "Mark done" : label
            let symbol = command == .moveToInbox && titled ? nil : command.icon(row)
            let caption = titled ? label : ""
            tool.configure(symbol: symbol, label: title, tint: NSColor(MailColor.ink), caption: caption) {
                command.run(row, in: entry.model)
            }
        }
        if (tools || filing), let command = entry.filingCommand {
            action(command, command.title, slot: 3)
        }
        if checkbox {
            let check = control(count, frame: NSRect(x: button.frame.minX, y: extra,
                                                     width: InboxListColumns.checkboxWidth, height: height))
            count += 1
            check.toolTip = entry.marked ? "Deselect conversation" : "Select conversation  X"
            check.configure(symbol: entry.marked ? "checkmark.square.fill" : "square",
                            label: (entry.marked ? "Deselect " : "Select ") + row.listName,
                            tint: NSColor(entry.marked ? MailColor.focus : MailColor.secondary), run: entry.mark)
        }
        if tools {
            action(.read, row.unread ? "Mark read" : "Mark unread", slot: 0)
            action(.star, row.starred ? "Remove star" : "Star", slot: 1)
            action(.snooze, "Snooze", slot: 2)
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let entry, hover || entry.selected || entry.marked else { return }
        let highlight = bounds.insetBy(dx: min(10, entry.columns.leading), dy: 1)
        let path = NSBezierPath(roundedRect: highlight, xRadius: 8, yRadius: 8)
        if entry.selected || entry.marked {
            NSColor(hover ? MailColor.inboxSelectedHover : MailColor.inboxSelection).setFill()
        } else {
            NSColor(MailColor.inboxHover).setFill()
        }
        path.fill()
        if entry.selected && entry.focused && (!entry.row.unread || NSWorkspace.shared.accessibilityDisplayShouldIncreaseContrast) {
            NSColor(MailColor.accent).setFill()
            let mark = NSRect(x: highlight.minX, y: bounds.midY - 7, width: 2, height: 14)
            NSBezierPath(roundedRect: mark, xRadius: 1.5, yRadius: 1.5).fill()
        }
    }

    #if SPOKE_BENCHMARK
    private var marker: NSHostingView<BenchmarkMarker>?

    func markFrame(first: Bool, victim: MailKey?, query: String) {
        guard let key = entry?.row.id, first || victim == key else {
            marker?.removeFromSuperview()
            marker = nil
            return
        }
        let content = BenchmarkMarker(.row(key, query, first: first))
        if let marker {
            if marker.rootView.content != content.content { marker.rootView = content }
        } else {
            let view = NSHostingView(rootView: content)
            view.sizingOptions = []
            view.frame = bounds
            view.autoresizingMask = [.width, .height]
            addSubview(view, positioned: .below, relativeTo: button)
            marker = view
        }
    }
    #endif
}
#endif
