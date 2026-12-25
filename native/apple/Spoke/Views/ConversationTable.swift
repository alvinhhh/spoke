import SwiftUI

extension MailRow {
    var day: Date { Calendar.current.startOfDay(for: date) }
    var dayName: String {
        let c = Calendar.current
        if c.isDateInToday(date) { return "Today" }
        if c.isDateInYesterday(date) { return "Yesterday" }
        if c.isDate(date, equalTo: Date(), toGranularity: .year) {
            return date.formatted(.dateTime.weekday(.wide).month(.abbreviated).day())
        }
        return date.formatted(.dateTime.year().month(.abbreviated).day())
    }
}

/// Groups are slices of the page in its original order. Use local day boundaries,
/// including daylight saving changes, without copying or sorting the mail.
struct InboxDateGroup: Identifiable {
    let id: Date
    let rows: ArraySlice<MailRow>

    static func group(_ rows: [MailRow], calendar: Calendar = .current) -> [Self] {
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
    var body: some View {
        Text(row.dayName)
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
        if warning != nil || model.offline || model.remoteLimited || model.incomplete {
            HStack(spacing: 8) {
                Image(systemName: model.offline ? "wifi.slash" : "arrow.triangle.2.circlepath")
                Text(warning ?? (model.offline ? "Offline. Showing cached mail." :
                     model.remoteLimited ? "More results may be available online." : "Syncing older mail. Results may be incomplete."))
                Spacer()
                if warning != nil { Button("Accounts") { model.sheet = .options }.buttonStyle(.borderless) }
            }
            .font(.callout).foregroundStyle(MailColor.secondary)
            .padding(.horizontal, 22).padding(.vertical, 9)
        }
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
    static let headingHeight: CGFloat = 27

    /// Hang the date beside the first message and keep it visible as the day scrolls.
    /// Narrow windows keep a separate heading above the messages.
    @ViewBuilder
    private func dateHeading(_ row: MailRow, _ columns: InboxColumns) -> some View {
        if columns.marginDates {
            let calendar = Calendar.current
            let label = if calendar.isDateInToday(row.date) || calendar.isDateInYesterday(row.date) {
                row.dayName
            } else if calendar.isDate(row.date, equalTo: Date(), toGranularity: .year) {
                row.date.formatted(.dateTime.locale(locale).month(.abbreviated).day())
            } else {
                row.date.formatted(.dateTime.locale(locale).year(.twoDigits).month(.twoDigits).day(.twoDigits))
            }
            let height: CGFloat = compact ? 27 : 32
            Color.clear.frame(height: 14)
                .overlay(alignment: .bottomLeading) {
                    Text(label)
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(MailColor.secondary)
                        .lineLimit(1).minimumScaleFactor(0.85)
                        .frame(width: columns.time - columns.dateInset - 6, height: height, alignment: .leading)
                        .padding(.leading, columns.dateInset)
                        .offset(y: height)
                        .accessibilityLabel(row.dayName).accessibilityAddTraits(.isHeader)
                }
                .allowsHitTesting(false)
        } else {
            Text(row.dayName)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(MailColor.secondary)
                .accessibilityAddTraits(.isHeader)
                .padding(.leading, columns.time + columns.clock.textInset)
                .frame(maxWidth: .infinity, alignment: .leading)
                .frame(height: Self.headingHeight)
                .background(MailColor.paper)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            CoverageNotice()
            if model.rows.isEmpty && !model.fetching {
                Text(model.query.isEmpty ? "No conversations" : "No local matches")
                    .font(.title3).foregroundStyle(MailColor.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                GeometryReader { g in
                    let width = g.size.width
                    let columns = InboxColumns(width: width, locale: locale, unified: model.accountId == nil ? model.accounts : [])
                    let labels = MailAccount.inboxLabels(model.accounts)
                    ScrollViewReader { scroll in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                                ForEach(InboxDateGroup.group(model.rows)) { group in
                                    Section {
                                        ForEach(group.rows) { row in
                                            TableEntry(row: row, compact: compact, columns: columns,
                                                       account: model.accounts.first { $0.id == row.accountId },
                                                       label: columns.accountWidth > 0 ? labels[row.accountId] : nil,
                                                       selecting: model.selecting,
                                                       selected: !model.selecting && model.selection == row.id,
                                                       marked: model.marked.contains(row.id))
                                                .equatable()
                                                #if SPOKE_BENCHMARK
                                                .background {
                                                    let first = model.rows.first?.id == row.id
                                                    if first || model.benchmarkVictim == row.id { BenchmarkMarker(.row(row.id, model.query, first: first)) }
                                                }
                                                #endif
                                                .id(row.id)
                                                .onAppear {
                                                    if row.id == model.rows.last?.id && model.more && !model.fetching {
                                                        model.reload(nextPage: true)
                                                    }
                                                }
                                        }
                                    } header: {
                                        if let first = group.rows.first {
                                            dateHeading(first, columns)
                                        }
                                    }
                                }
                                if model.more {
                                    LoadOlderMail().buttonStyle(.borderless).padding(24)
                                }
                            }
                            .frame(width: width, alignment: .leading)
                            .padding(.bottom, 28)
                            .frame(maxWidth: .infinity)
                        }
                        .onChange(of: model.selection) { previous, selection in
                            guard let selection else { return }
                            // The pinned heading covers the top of the viewport.
                            // Keep the preceding line in view when walking back up.
                            if selection == model.rows.first?.id {
                                scroll.scrollTo(selection, anchor: .bottom)
                            } else if let previous,
                               let from = model.rows.firstIndex(where: { $0.id == previous }),
                               let to = model.rows.firstIndex(where: { $0.id == selection }),
                               to > 0, to < from {
                                scroll.scrollTo(model.rows[to - 1].id)
                            } else {
                                scroll.scrollTo(selection)
                            }
                        }
                        .onChange(of: model.rows.first?.id) {
                            if !model.query.isEmpty, let key = model.rows.first?.id { scroll.scrollTo(key, anchor: .bottom) }
                        }
                    }
                }
            }
            if model.selecting || !model.marked.isEmpty { SelectionTools() }
        }
    }
}

private struct TableEntry: View, Equatable {
    @Environment(Workspace.self) private var model
    let row: MailRow
    let compact: Bool
    let columns: InboxColumns
    let account: MailAccount?
    let label: String?
    private var clock: ConversationLine.ClockColumn { columns.clock }
    let selecting, selected, marked: Bool
    @State private var hover = false

    // Moving the keyboard selection should only redraw the two affected rows.
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.selected == rhs.selected && lhs.marked == rhs.marked
            && lhs.selecting == rhs.selecting && lhs.compact == rhs.compact
            && lhs.label == rhs.label && lhs.columns == rhs.columns
            && lhs.account == rhs.account && lhs.row == rhs.row
    }

    private var height: CGFloat { compact ? 27 : 32 }

    private var rowTitle: String {
        let subject = row.subject.isEmpty ? "(No subject)" : row.subject
        return [row.sender, subject, account?.shortName ?? "", row.date.formatted()]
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

    private func entry(tools: Bool, checkbox: Bool) -> some View {
        Button(action: open) {
            ConversationLine(content: .init(row: row, clock: clock, time: row.date.formatted(clock.format),
                                            account: label,
                                            senderWidth: columns.senderWidth, accountWidth: columns.accountWidth,
                                            showTools: tools, showCheckbox: checkbox))
                .allowsHitTesting(false)
                .frame(maxWidth: .infinity, minHeight: height, maxHeight: height)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(account?.email ?? row.sender)
        .accessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
        .accessibilityLabel(rowTitle)
        .accessibilityValue(rowStatus)
        .accessibilityAddTraits(marked || selected ? .isSelected : [])
        .accessibilityAction(named: Text(marked ? "Deselect" : "Select")) { mark() }
        .accessibilityAction(named: "Archive") { SwipeCommand.archive.run(row, in: model) }
        .accessibilityAction(named: Text(row.unread ? "Mark read" : "Mark unread")) { SwipeCommand.read.run(row, in: model) }
        .accessibilityAction(named: "Snooze") { SwipeCommand.snooze.run(row, in: model) }
    }

    var body: some View {
        let tools = hover && !selecting
        let checkbox = selecting || marked || hover
        ZStack {
            entry(tools: tools, checkbox: checkbox)
            if checkbox {
                Button(action: mark) {
                    Image(systemName: marked ? "checkmark.square.fill" : "square")
                        .font(.system(size: 13)).foregroundStyle(marked ? MailColor.focus : MailColor.secondary)
                        .frame(width: 26, height: height).contentShape(Rectangle())
                }
                .buttonStyle(.plain).accessibilityLabel((marked ? "Deselect " : "Select ") + row.sender)
                .padding(.leading, clock.checkbox).frame(maxWidth: .infinity, alignment: .leading)
            }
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
        .frame(height: height)
        .padding(.leading, columns.leading)
        .padding(.trailing, columns.trailing)
        .lineLimit(1)
        .contentShape(Rectangle())
        .background {
            if selected || marked {
                MailColor.inboxSelection.padding(.leading, columns.marginDates ? columns.leading : 0)
            }
        }
        .overlay(alignment: .leading) {
            if selected {
                Rectangle().fill(MailColor.ink).frame(width: 3, height: height)
                    .padding(.leading, columns.marginDates ? columns.leading : 0)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .onHover { hover = $0 }
        .contextMenu {
            Button(marked ? "Deselect" : "Select") { mark() }
            Button("Open") { model.open(row.id); model.readSelection() }
            Divider()
            ForEach(SwipeCommand.allCases) { item in
                Button { item.run(row, in: model) } label: { Label(item.title, systemImage: item.icon(row)) }
            }
            Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
        }
    }

    private func mark() {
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

    private func tool(_ action: SwipeCommand, _ label: String) -> some View {
        Button { action.run(row, in: model) } label: {
            Image(systemName: action.icon(row)).font(.system(size: 13))
                .frame(width: 29, height: 27).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(label).help(label)
    }
}
#endif
