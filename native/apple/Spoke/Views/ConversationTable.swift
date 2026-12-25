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

struct InboxDay: View {
    let row: MailRow
    let first: Bool
    var body: some View {
        Text(row.dayName)
            #if os(macOS)
            .font(.system(size: 12, weight: .medium)).padding(.top, first ? 18 : 26).padding(.bottom, 9)
            #else
            .font(.footnote.weight(.medium)).padding(.top, first ? 10 : 19).padding(.bottom, 7)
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
struct ConversationTable: View {
    @Environment(Workspace.self) private var model
    let compact: Bool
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
                    let gutter = max(10, (width - 1080) / 2)
                    ScrollViewReader { scroll in
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 0) {
                                let rows = model.rows
                                ForEach(Array(rows.enumerated()), id: \.element.id) { i, row in
                                    VStack(spacing: 0) {
                                        if i == 0 || rows[i - 1].day != row.day {
                                            HStack(spacing: 12) {
                                                Text(row.dayName).font(.system(size: 11.5, weight: .semibold))
                                                    .foregroundStyle(MailColor.secondary)
                                                    .accessibilityAddTraits(.isHeader).fixedSize()
                                                Rectangle().fill(MailColor.line).frame(height: 0.5)
                                            }
                                            .padding(.leading, gutter + 20).padding(.trailing, gutter + 14)
                                            .padding(.top, i == 0 ? 12 : 15).padding(.bottom, 6)
                                        }
                                        TableEntry(row: row, compact: compact, width: width, gutter: gutter,
                                                   account: model.accounts.first { $0.id == row.accountId },
                                                   unified: model.accountId == nil, selecting: model.selecting,
                                                   selected: !model.selecting && model.selection == row.id,
                                                   marked: model.marked.contains(row.id))
                                            .equatable()
                                            #if SPOKE_BENCHMARK
                                            .background { if i == 0 || model.benchmarkVictim == row.id { BenchmarkMarker(.row(row.id, model.query, first: i == 0)) } }
                                            #endif
                                    }
                                    .id(row.id)
                                    .onAppear {
                                        if row.id == model.rows.last?.id && model.more && !model.fetching {
                                            model.reload(nextPage: true)
                                        }
                                    }
                                }
                                if model.more {
                                    Button("Load more") { model.reload(nextPage: true) }
                                        .buttonStyle(.borderless).padding(24).disabled(model.fetching)
                                }
                            }
                            .frame(width: width, alignment: .leading)
                            .padding(.bottom, 28)
                            .frame(maxWidth: .infinity)
                        }
                        .onChange(of: model.selection) { if let key = model.selection { scroll.scrollTo(key) } }
                        .onChange(of: model.rows.first?.id) {
                            if !model.query.isEmpty, let key = model.rows.first?.id { scroll.scrollTo(key, anchor: .top) }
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
    let width: CGFloat
    let gutter: CGFloat
    let account: MailAccount?
    let unified, selecting, selected, marked: Bool
    @State private var hover = false

    // Moving the keyboard selection should only redraw the two affected rows.
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.selected == rhs.selected && lhs.marked == rhs.marked
            && lhs.selecting == rhs.selecting && lhs.compact == rhs.compact
            && lhs.unified == rhs.unified && lhs.width == rhs.width && lhs.gutter == rhs.gutter
            && lhs.account == rhs.account && lhs.row == rhs.row
    }

    private var height: CGFloat { compact ? 29 : 35 }
    private var senderWidth: CGFloat { max(122, min(156, width * 0.15)) }
    private var mailboxWidth: CGFloat {
        guard unified, let account else { return 0 }
        return account.sample ? 65 : max(85, min(145, width * 0.125))
    }

    private var rowTitle: String {
        let subject = row.subject.isEmpty ? "(No subject)" : row.subject
        return [row.sender, subject, account?.shortName ?? "", row.date.formatted()]
            .filter { !$0.isEmpty }.joined(separator: ", ")
    }

    private var rowStatus: String {
        var flags = [String]()
        if row.unread { flags.append("Unread") }
        if row.starred { flags.append("Starred") }
        if row.hasAttachments { flags.append("Has attachments") }
        if row.count > 1 { flags.append("\(row.count) messages") }
        return flags.joined(separator: ", ")
    }

    private func entry(tools: Bool, checkbox: Bool) -> some View {
        Button(action: open) {
            ConversationLine(content: .init(row: row, time: row.date.formatted(.dateTime.hour().minute()),
                                            account: unified ? account?.shortName : nil,
                                            senderWidth: senderWidth, accountWidth: mailboxWidth,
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
                .padding(.leading, 56).frame(maxWidth: .infinity, alignment: .leading)
            }
            if tools {
                HStack(spacing: 0) {
                    tool(.read, row.unread ? "Mark read" : "Mark unread")
                    tool(.star, row.starred ? "Remove star" : "Star")
                    tool(.snooze, "Snooze")
                    tool(.archive, "Archive")
                }
                .padding(.trailing, mailboxWidth).frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
        .frame(height: height)
        .padding(.trailing, 14)
        .lineLimit(1)
        .contentShape(Rectangle())
        .background(selected || marked ? MailColor.selected : hover ? MailColor.field : .clear, in: RoundedRectangle(cornerRadius: 5))
        .overlay(alignment: .leading) {
            if selected {
                Capsule().fill(MailColor.focus)
                    .frame(width: 2.5, height: height - 12)
                    .padding(.leading, 4)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
        }
        .onHover { hover = $0 }
        .padding(.horizontal, gutter)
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
