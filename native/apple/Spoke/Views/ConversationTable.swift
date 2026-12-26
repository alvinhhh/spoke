import SwiftUI

extension MailRow {
    var day: Date { Calendar.current.startOfDay(for: date) }
    var dayName: String { dayName(locale: .autoupdatingCurrent) }

    func dayName(locale: Locale) -> String {
        let c = Calendar.current
        if c.isDateInToday(date) { return "Today" }
        if c.isDateInYesterday(date) { return "Yesterday" }
        if c.isDate(date, equalTo: Date(), toGranularity: .year) {
            return date.formatted(.dateTime.locale(locale).weekday(.wide).month(.abbreviated).day())
        }
        return date.formatted(.dateTime.locale(locale).year().month(.abbreviated).day())
    }
}

/// Groups are slices of the page in its original order. Use local day boundaries,
/// including daylight saving changes, without copying or sorting the mail.
struct InboxDateGroup: Identifiable {
    let id: Date
    let rows: ArraySlice<MailRow>

    static func group(_ rows: [MailRow], calendar: Calendar = .current, now: Date = Date()) -> [Self] {
        if rows.first?.followUp != nil { return followUps(rows, calendar: calendar, now: now) }
        var groups = [Self]()
        var start = rows.startIndex
        while start < rows.endIndex {
            let day = calendar.startOfDay(for: rows[start].date)
            var end = start + 1
            while end < rows.endIndex && rows[end].date >= day { end += 1 }
            groups.append(Self(id: day, rows: rows[start..<end]))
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
        Text(row.followUp?.dayName(at: now) ?? row.dayName)
            #if os(macOS)
            .font(.system(size: 12, weight: .medium)).padding(.top, first ? 18 : 26).padding(.bottom, 9)
            #else
            .font(.footnote.weight(.semibold)).padding(.top, first ? 5 : 15).padding(.bottom, 4)
            #endif
            .foregroundStyle(MailColor.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

struct CoverageNotice: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        let warning = model.visibleSyncIssue
        if let message = warning ?? coverageMessage {
            HStack(spacing: 8) {
                Image(systemName: model.offline ? "wifi.slash" : "arrow.triangle.2.circlepath")
                    .accessibilityHidden(true)
                Text(message)
                Spacer()
                if warning != nil { Button("Accounts") { model.sheet = .options }.buttonStyle(.borderless) }
            }
            .font(.callout).foregroundStyle(MailColor.secondary)
            .padding(.horizontal, 22).padding(.vertical, 9)
        }
        let controls = model.onlineControls
        if model.providerSearch == .searching || !controls.isEmpty {
            HStack(spacing: 16) {
                if controls.isEmpty {
                    Text("Searching online…").foregroundStyle(MailColor.secondary)
                }
                ForEach(controls, id: \.self) { action in
                    let more = action == .more
                    let busy = model.activeOnlineControl == action
                    let retry = controls.contains(.more) ? "Retry" : "Retry online search"
                    Button { model.remoteSearch(more: more) } label: {
                        Text(busy ? "Searching online…" : more ? "Find more online" : retry).touchTarget()
                    }
                    .accessibilityLabel(busy ? "Searching online…" : more ? "Find more online" : "Retry online search")
                    .accessibilityIdentifier(more ? "mail.findMoreOnline" : "mail.retryOnlineSearch")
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

    private var coverageMessage: String? {
        if model.offline { return "Offline. Showing cached mail." }
        if model.providerSearch == .searching || model.providerSearch == .interrupted || model.hasMoreOnline { return nil }
        if model.onlineSearchLimited { return "The provider limited this search." }
        if model.remoteLimited || (model.incomplete && !model.query.isEmpty) { return "Results may be incomplete." }
        return model.incomplete ? "Syncing older mail. Results may be incomplete." : nil
    }
}

struct SelectionTools: View {
    @Environment(Workspace.self) private var model
    var body: some View {
        HStack(spacing: 17) {
            Button("Done") { model.marked.removeAll(); model.selecting = false }
            Text("\(model.marked.count) selected").monospacedDigit().lineLimit(1)
            Spacer()
            Group {
                Button { model.perform(.archive, label: "Archived") } label: { Image(systemName: "archivebox").touchTarget() }.accessibilityLabel("Archive")
                Button { model.perform(.read(true), label: "Marked read") } label: { Image(systemName: "envelope.open").touchTarget() }.accessibilityLabel("Mark read")
                Button { model.perform(.trash, label: "Moved to Trash") } label: { Image(systemName: "trash").touchTarget() }.accessibilityLabel("Move to Trash")
            }.disabled(model.marked.isEmpty)
        }.buttonStyle(.borderless).padding(.horizontal, 20).frame(minHeight: 48).background(.bar)
    }
}

#if os(macOS)
/// The inbox uses the shortest unambiguous mailbox label. The reader, help and
/// accessibility text keep the address, as does the sending identity in a draft.
extension MailAccount {
    var inboxAccessibilityName: String {
        if email.isEmpty || shortName == email { return shortName }
        return sample ? "\(shortName), \(email)" : email
    }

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

    static func inboxLabels(_ accounts: [MailAccount]) -> [String: String] {
        let parsed = accounts.compactMap { account -> (id: String, local: String, domain: String)? in
            guard !account.sample, let at = account.email.lastIndex(of: "@") else { return nil }
            let domain = String(account.email[account.email.index(after: at)...]).lowercased()
            return (account.id, String(account.email[..<at]), domain)
        }
        let domains = Dictionary(grouping: parsed, by: \.domain)
        let locals = Dictionary(grouping: parsed) { $0.local.lowercased() }
        var names = Dictionary(accounts.map { ($0.id, $0.shortName) }, uniquingKeysWith: { first, _ in first })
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

struct ConversationTable: View {
    @Environment(Workspace.self) private var model
    @Environment(\.locale) private var locale
    let compact: Bool
    @State private var now = Date()
    static let headingHeight: CGFloat = 27

    var body: some View {
        VStack(spacing: 0) {
            CoverageNotice()
            if model.rows.isEmpty && !model.fetching {
                Text(model.emptyListTitle)
                    .font(.title3).foregroundStyle(MailColor.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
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
    let marked: Set<MailKey>
    let selecting, more, compact, editingSearch: Bool
    let query: String
    let locale: Locale
    let now: Date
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
        selecting = model.selecting
        editingSearch = model.editingSearch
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
        rowHeight = compact ? 27 : 32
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
    func anchoredTop(from old: InboxLayout, in rect: CGRect) -> CGFloat? {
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
                   days[day].rows[index].id == key {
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
    private var headings = [Date: NSHostingView<DayHeading>]()
    private var footer: NSHostingView<InboxFooter>?
    private var lastVisible: MailKey?
    private var renderedBounds: NSRect?
    private var rendering = false

    override init(frame: NSRect) {
        super.init(frame: frame)
        drawsBackground = false
        hasVerticalScroller = true
        autohidesScrollers = true
        automaticallyAdjustsContentInsets = false
        documentView = document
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
        if accountsChanged { marks = page.accountId == nil ? MailAccount.inboxMarks(page.accounts) : [:] }
        if accountsChanged || document.frame.width != width || previous?.locale != page.locale {
            columns = InboxListColumns(width: width, locale: page.locale, accountCount: marks.count)
        }
        guard let columns else { return }
        // Only follow-ups advance the clock. It can move rows between their groups.
        let rowsChanged = previous?.rows != page.rows || previous?.now != page.now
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
        if let previous, previous.query != page.query || previous.folder != page.folder {
            reveal = 0
        } else if previous?.selection != page.selection || previous?.accountId != page.accountId,
                  let selection = page.selection, let index = page.rows.firstIndex(where: { $0.id == selection }) {
            reveal = layout.reveal(index, in: contentView.bounds)
        } else if let old = displayedLayout, previous?.accountId == page.accountId,
                  rowsChanged || old.rowHeight != layout.rowHeight {
            reveal = layout.anchoredTop(from: old, in: priorBounds)
            // Keep new arrivals in sight at the top. Otherwise move the anchor
            // only as far as needed to keep a fully visible selection in view.
            if priorBounds.minY > 0 || previous?.rows.first?.id == page.rows.first?.id,
               let selection = page.selection, let frame = rows[selection]?.frame,
               frame.minY >= priorBounds.minY + old.heading, frame.maxY <= priorBounds.maxY,
               let index = page.rows.firstIndex(where: { $0.id == selection }),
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
        render(page, layout: layout, columns: columns, rect: rect, footerHeight: footerHeight)
    }

    private func render(_ page: InboxViewport, layout: InboxLayout, columns: InboxListColumns,
                        rect: CGRect, footerHeight: CGFloat) {
        let width = rect.width
        let days = layout.days
        // A stationary pointer need not generate a tracking event when a sync,
        // archive or scroll moves a different conversation underneath it.
        var pointer: NSPoint?
        if let window, window.isVisible, NSApp.isActive {
            let point = document.convert(window.mouseLocationOutsideOfEventStream, from: nil)
            if rect.contains(point), point.y >= rect.minY + layout.heading { pointer = point }
        }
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
            let title = DayHeading(row: first, leading: columns.leading + 12, trailing: columns.trailing,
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
                let view = rows[row.id] ?? spare.popLast() ?? InboxRow(frame: .zero)
                let frame = NSRect(x: 0, y: layout.origin(of: index, day: day), width: width, height: layout.height(of: index))
                if view.frame != frame { view.frame = frame }
                view.show(TableEntry(model: page.model, row: row, due: row.followUp?.isDue(at: page.now) == true,
                                     columns: columns,
                                     account: page.accounts.first { $0.id == row.accountId },
                                     accountMark: marks[row.accountId],
                                     selecting: page.selecting, selected: !page.selecting && page.selection == row.id,
                                     marked: page.marked.contains(row.id), enabled: page.enabled,
                                     focused: page.selection == row.id && !page.editingSearch),
                          hovered: pointer.map { frame.contains($0) } ?? false)
                #if SPOKE_BENCHMARK
                view.markFrame(first: index == 0, victim: page.victim, query: page.query)
                #endif
                rows[row.id] = view
                order.append(view)
                paint.append(view)
            }
        }
        for view in spare { view.detach() }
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
        document.readingOrder = order
        if document.subviews != paint { document.subviews = paint }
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

    var body: some View {
        HStack(spacing: 10) {
            Text(row.followUp?.dayName(at: now, locale: locale) ?? row.dayName(locale: locale))
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(MailColor.secondary)
                .lineLimit(1).layoutPriority(1)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
        }
        .padding(.top, 5)
        .padding(.leading, leading).padding(.trailing, trailing)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
    }
}

@MainActor
private struct TableEntry {
    let model: Workspace
    let row: MailRow
    let due: Bool
    let columns: InboxListColumns
    let account: MailAccount?
    let accountMark: String?
    let selecting, selected, marked, enabled, focused: Bool

    func matches(_ other: Self) -> Bool {
        model === other.model && selected == other.selected && focused == other.focused && marked == other.marked
            && selecting == other.selecting && enabled == other.enabled && accountMark == other.accountMark
            && columns == other.columns && account == other.account && row == other.row && due == other.due
    }

    private var rowTitle: String {
        let subject = row.subject.isEmpty ? "(No subject)" : row.subject
        let compare = row.searchMatch?.showsLatest(in: row) == true
        let latest = compare ? "Latest message, " + row.date.formatted() + ", " + row.preview
            : row.followUp?.status(due: due) ?? row.date.formatted()
        return [row.listName, subject, account?.inboxAccessibilityName ?? "", latest, row.searchMatch?.spoken ?? ""]
            .filter { !$0.isEmpty }.joined(separator: ", ")
    }

    private var rowStatus: String {
        var flags = [String]()
        if row.unread { flags.append("Unread") }
        if row.starred { flags.append("Starred") }
        if row.hasDraft == true { flags.append("Saved draft") }
        if row.hasAttachments { flags.append("Has attachments") }
        if row.count > 1 { flags.append("\(row.count) messages") }
        return flags.joined(separator: ", ")
    }

    func line(tools: Bool, checkbox: Bool) -> ConversationLine {
        ConversationLine(content: .init(row: row, columns: columns, time: row.listDate.formatted(columns.clock.format),
                                        account: accountMark, showTools: tools, showCheckbox: checkbox,
                                        graphAccount: account?.provider == .graph, due: due),
                         title: rowTitle, status: rowStatus, help: account?.inboxAccessibilityName ?? row.sender,
                         selected: selected, marked: marked, open: open, mark: mark,
                         run: { $0.run(row, in: model) })
    }

    func mark() {
        if !model.marked.insert(row.id).inserted { model.marked.remove(row.id) }
    }

    private func open() {
        if model.selecting || NSEvent.modifierFlags.contains(.command) { mark(); return }
        if NSEvent.modifierFlags.contains(.shift), let a = model.rows.firstIndex(where: { $0.id == model.selection }),
           let b = model.rows.firstIndex(where: { $0.id == row.id }) {
            model.marked.formUnion(model.rows[min(a,b)...max(a,b)].map(\.id))
            return
        }
        model.open(row.id)
        model.readSelection()
    }

    func menu() -> NSMenu {
        let menu = NSMenu()
        menu.addItem(InboxAction(marked ? "Deselect" : "Select", run: mark))
        menu.addItem(InboxAction("Open") { model.open(row.id); model.readSelection() })
        menu.addItem(.separator())
        for action in SwipeCommand.allCases {
            let item = InboxAction(action.title) { action.run(row, in: model) }
            item.image = NSImage(systemSymbolName: action.icon(row), accessibilityDescription: nil)
            menu.addItem(item)
        }
        menu.addItem(InboxAction("Move to Inbox") {
            model.perform(.restore, label: "Moved to Inbox", on: [row.id])
        })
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

private struct InboxControls: View {
    let entry: TableEntry
    let tools: Bool
    private var row: MailRow { entry.row }
    private var marked: Bool { entry.marked }

    var body: some View {
        ZStack {
            Button(action: entry.mark) {
                Image(systemName: marked ? "checkmark.square.fill" : "square")
                    .font(.system(size: 13)).foregroundStyle(marked ? MailColor.focus : MailColor.secondary)
                    .frame(width: InboxListColumns.checkboxWidth).frame(maxHeight: .infinity).contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityLabel((marked ? "Deselect " : "Select ") + row.listName)
            .frame(maxWidth: .infinity, alignment: .leading)
            if tools {
                HStack(spacing: 0) {
                    tool(.read, row.unread ? "Mark read" : "Mark unread")
                    tool(.star, row.starred ? "Remove star" : "Star")
                    tool(.snooze, "Snooze")
                    tool(.archive, "Archive")
                }
                .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .padding(.bottom, row.searchMatch?.showsLatest(in: row) == true ? InboxLayout.comparisonHeight : 0)
        .disabled(!entry.enabled)
    }

    private func tool(_ action: SwipeCommand, _ label: String) -> some View {
        Button { action.run(row, in: entry.model) } label: {
            Image(systemName: action.icon(row)).font(.system(size: 13))
                .frame(width: InboxListColumns.toolWidth, height: 27).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(label).help(label)
    }
}

private final class InboxRow: NSView {
    private let button = ConversationLine.RowButton(frame: .zero)
    private var controls: NSHostingView<InboxControls>?
    private var entry: TableEntry?
    private var hover = false

    override init(frame: NSRect) {
        super.init(frame: frame)
        addSubview(button)
        button.autoresizingMask = [.width, .height]
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInActiveApp, .inVisibleRect],
                                       owner: self, userInfo: nil))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    override func mouseEntered(with event: NSEvent) { setHover(true) }
    override func mouseExited(with event: NSEvent) { setHover(false) }

    private func setHover(_ value: Bool) {
        guard hover != value else { return }
        hover = value
        update()
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        guard let entry, entry.enabled else { return nil }
        return entry.menu()
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard frame.contains(point), !isHidden, let entry else { return nil }
        let local = convert(point, from: superview)
        if let controls, entry.row.searchMatch?.showsLatest(in: entry.row) != true ||
            local.y >= InboxLayout.comparisonHeight {
            let x = local.x - controls.frame.minX
            if (0..<InboxListColumns.checkboxWidth).contains(x) ||
                (controls.rootView.tools && entry.columns.hoverActions(in: controls.frame.width).contains(x)) {
                return controls.hitTest(local)
            }
        }
        return button.hitTest(local) ?? self
    }

    func detach() {
        if let responder = window?.firstResponder as? NSView, responder.isDescendant(of: self) {
            window?.makeFirstResponder(nil)
        }
        button.invalidateActions()
        hover = false
        entry = nil
    }

    func show(_ next: TableEntry, hovered: Bool) {
        if entry?.matches(next) == true {
            setHover(hovered)
            return
        }
        if let entry, entry.row.id != next.row.id { detach() }
        hover = hovered
        entry = next
        let columns = next.columns
        let frame = NSRect(x: columns.leading, y: 0, width: max(0, bounds.width - columns.leading - columns.trailing),
                           height: bounds.height)
        if button.frame != frame { button.frame = frame }
        button.isEnabled = next.enabled
        needsDisplay = true
        update()
    }

    private func update() {
        guard let entry else { return }
        let tools = hover && !entry.selecting
        let checkbox = hover || entry.marked || entry.selecting
        button.show(entry.line(tools: tools, checkbox: checkbox))
        if checkbox {
            let content = InboxControls(entry: entry, tools: tools)
            if let controls {
                controls.rootView = content
                controls.frame = button.frame
            } else {
                let view = NSHostingView(rootView: content)
                view.sizingOptions = []
                view.frame = button.frame
                view.autoresizingMask = [.width, .height]
                addSubview(view)
                controls = view
            }
        } else {
            controls?.removeFromSuperview()
            controls = nil
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let entry, entry.selected || entry.marked else { return }
        NSColor(MailColor.inboxSelection).setFill()
        bounds.fill()
        if entry.selected && entry.focused {
            NSColor(MailColor.ink).setFill()
            NSRect(x: 0, y: 0, width: 3, height: bounds.height).fill()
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
