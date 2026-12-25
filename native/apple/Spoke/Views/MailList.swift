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

#if os(iOS)
struct PreviewLengthPicker: View {
    @AppStorage("compactList") private var compact = false
    @AppStorage("previewLines") private var lines = 1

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

struct MailList: View {
    @Environment(Workspace.self) private var model
    @AppStorage("previewLines") private var previewLines = 1
    @AppStorage("compactList") private var compact = false
    @AppStorage("leadingAction") var leadingAction = SwipeCommand.read
    @AppStorage("trailingAction") var trailingAction = SwipeCommand.archive
    @FocusState private var search: Bool
    @State private var searchOpen = false
    #if os(iOS)
    var showsReadingPane = false
    #endif

    var body: some View {
        VStack(spacing: 0) {
            #if os(iOS)
            header
            #endif
            CoverageNotice()
            if model.rows.isEmpty && !model.fetching && !model.offline && !model.incomplete
                && model.folder == .inbox && model.query.isEmpty && !model.remoteLimited {
                ClearedInbox()
            } else if model.rows.isEmpty && !model.fetching {
                ContentUnavailableView {
                    Label(model.query.isEmpty ? "No conversations" : "No local matches", systemImage: model.query.isEmpty ? "tray" : "magnifyingglass")
                } description: {
                    if model.incomplete || model.remoteLimited || model.offline {
                        Text("Results may be incomplete.")
                    } else if !model.query.isEmpty {
                        Text("Check the filters or search all accounts.")
                    }
                }
            } else {
                conversations
            }
            if model.selecting || !model.marked.isEmpty { SelectionTools() }
            #if os(iOS)
            if !model.selecting && model.marked.isEmpty { mobileBar }
            #endif
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ComposerStyle.surface)
        #if os(iOS)
        .onChange(of: model.searchFocus, initial: true) {
            if model.searchFocus {
                searchOpen = true
                search = true
                model.searchFocus = false
            }
        }
        .toolbar(.hidden, for: .navigationBar)
        #endif
    }

    #if os(iOS)
    private var header: some View {
        HStack(spacing: 6) {
            if searchOpen || !model.query.isEmpty {
                HStack(spacing: 9) {
                    SearchFilterIcon { search = true }
                    TextField("Search " + model.searchScope, text: Binding(get: { model.query }, set: { model.search($0) }))
                        .textFieldStyle(.plain).focused($search).onAppear { search = true }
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
                Button { searchOpen = true } label: { Image(systemName: "magnifyingglass").touchTarget() }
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
    #endif

    private var conversations: some View {
        ScrollViewReader { scroll in
            List {
                // Each conversation produces one list row. Day boundaries are
                // calculated once from the same page snapshot as the rows.
                ForEach(InboxDateGroup.group(model.rows)) { day in
                    if let first = day.rows.first {
                        InboxDay(row: first, first: day.rows.startIndex == 0)
                            .listRowBackground(Color.clear).listRowSeparator(.hidden)
                            .listRowInsets(EdgeInsets(top: 0, leading: 22, bottom: 0, trailing: 22))
                    }
                    ForEach(day.rows) { row in
                        messageRow(row)
                            #if SPOKE_BENCHMARK
                            .background {
                                let first = model.rows.first?.id == row.id
                                if first || model.benchmarkVictim == row.id { BenchmarkMarker(.row(row.id, model.query, first: first)) }
                            }
                            #endif
                            .listRowBackground(Color.clear)
                            .listRowSeparator(.hidden)
                            .listRowInsets(EdgeInsets(top: 0, leading: 0, bottom: 0, trailing: 0))
                            .onAppear {
                                if row.id == model.rows.last?.id && model.more && !model.fetching { model.loadMore() }
                            }
                    }
                }
                if model.more {
                    LoadOlderMail()
                        .frame(minHeight: 44)
                }
            }
            .listStyle(.plain).scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            #if os(macOS)
            .onChange(of: model.selection) {
                if let key = model.selection { scroll.scrollTo(key) }
            }
            #endif
            #if SPOKE_BENCHMARK
            .onChange(of: model.benchmarkVictim) {
                if let key = model.benchmarkVictim { scroll.scrollTo(key, anchor: .center) }
            }
            #endif
            .onChange(of: model.query) { if let key = model.rows.first?.id { scroll.scrollTo(key, anchor: .top) } }
            #if os(iOS)
            .refreshable { model.refresh(); await model.waitForRefresh(); model.reload() }
            .scrollDismissesKeyboard(.interactively)
            #endif
        }
    }

    private func messageRow(_ row: MailRow) -> some View {
        let account = model.accountId != nil ? nil : model.accounts.first { $0.id == row.accountId }
        let checked = model.marked.contains(row.id)
        #if os(macOS)
        let selected = row.id == model.selection && !model.selecting
        #else
        let selected = showsReadingPane && row.id == model.selection && !model.selecting
        #endif
        return HStack(alignment: .top, spacing: 6) {
            if model.selecting {
                Button { mark(row) } label: {
                    Image(systemName: checked ? "checkmark.circle.fill" : "circle").font(.title3)
                        #if os(iOS)
                        .frame(minWidth: 44, minHeight: 56).contentShape(Rectangle())
                        #endif
                }.buttonStyle(.plain).accessibilityLabel(checked ? "Deselect" : "Select")
            }
            Button {
                search = false
                if model.selecting { mark(row); return }
                #if os(macOS)
                if NSEvent.modifierFlags.contains(.command) { mark(row); return }
                model.open(row.id)
                #else
                model.open(row.id, showMobile: !showsReadingPane)
                #endif
            } label: {
                ConversationLabel(row: row, account: account, previewLines: compact ? 0 : previewLines)
                    #if os(iOS)
                    .padding(.leading, model.selecting ? 0 : 8).padding(.trailing, 22)
                    .padding(.vertical, 8)
                    .frame(minHeight: 56)
                    #endif
                    .contentShape(Rectangle())
            }.buttonStyle(RowPress())
            .accessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
            .accessibilityAddTraits(checked || selected ? .isSelected : [])
        }
        #if os(macOS)
        .padding(.leading, 8).padding(.trailing, 22).padding(.vertical, compact ? 9 : 10)
        #endif
        .background((selected || checked) ? MailColor.selected : Color.clear)
        #if os(macOS)
        .overlay(alignment: .bottom) { if !selected && !checked { Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.horizontal, 22) } }
        #endif
        .contextMenu {
            Button(checked ? "Deselect" : "Select") { mark(row) }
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

    #if os(iOS)
    private var mobileBar: some View {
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
                            Text(account.email).tag(Optional(account.id))
                        }
                    }.pickerStyle(.inline)
                } label: {
                    HStack(spacing: 5) {
                        Text(model.isSample && model.accountId == nil ? "Sample inbox" : model.searchScope)
                            .lineLimit(1).truncationMode(.middle)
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
    #endif
}

struct ConversationLabel: View {
    let row: MailRow
    let account: MailAccount?
    let previewLines: Int
    @Environment(\.dynamicTypeSize) private var textSize
    private var large: Bool { textSize.isAccessibilitySize }
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Circle().fill(row.unread ? MailColor.focus : .clear).frame(width: 7, height: 7)
                .alignmentGuide(.firstTextBaseline) { d in d[.bottom] + 1.5 }
            #if os(iOS)
            mobileSummary
            #else
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(row.sender).font(.body.weight(row.unread ? .semibold : .regular))
                        .lineLimit(large ? nil : 1).truncationMode(.tail)
                    if row.count > 1 {
                        Text("\(row.count)").monospacedDigit().font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    }
                    Spacer(minLength: 3)
                    if !large { identity; indicators }
                }
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if row.hasDraft == true {
                        Text("Draft").font(.caption.weight(.semibold)).foregroundStyle(MailColor.read)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    Text(row.subject.isEmpty ? "(No subject)" : row.subject)
                        .font(.subheadline.weight(row.unread ? .medium : .regular))
                        .lineLimit(large ? nil : 1)
                }
                if previewLines > 0, !row.preview.isEmpty {
                    Text(verbatim: row.preview)
                        .lineLimit(min(2, previewLines))
                        .font(.subheadline).foregroundStyle(MailColor.secondary)
                }
                if large { HStack { identity; indicators } }
            }
            #endif
        }.frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityValue([row.unread ? "Unread" : "", row.starred ? "Starred" : "", row.hasAttachments ? "Has attachments" : ""].filter { !$0.isEmpty }.joined(separator: ", "))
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
                    if textSize < .xxLarge { count }
                    Spacer(minLength: 0)
                    if textSize < .xxLarge { draftMark }
                    time.fixedSize()
                }
            }
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Text(row.subject.isEmpty ? "(No subject)" : row.subject)
                    .font(.subheadline.weight(row.unread ? .medium : .regular))
                    .foregroundStyle(row.unread ? MailColor.ink : MailColor.read)
                    .lineLimit(large ? nil : 1)
                if textSize < .xxLarge {
                    Spacer(minLength: 0)
                    marks
                    accountName.layoutPriority(1)
                }
            }
            if previewLines > 0, !row.preview.isEmpty {
                Text(verbatim: row.preview)
                    .font(.footnote).foregroundStyle(MailColor.secondary)
                    .lineLimit(min(2, previewLines))
            }
            if textSize >= .xxLarge {
                if large { accountName }
                if large || account != nil || row.starred || row.hasAttachments || row.hasDraft == true || row.count > 1 {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        if !large { status }
                        marks
                        if large { time }
                        else { accountName }
                    }
                }
            }
        }
    }

    private var sender: some View {
        Text(row.sender)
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
            Text("Draft").font(.caption.weight(.semibold))
                .foregroundStyle(MailColor.read).fixedSize()
                .padding(.trailing, 3)
        }
    }

    @ViewBuilder private var accountName: some View {
        if let account {
            Text(account.shortName).font(.caption).foregroundStyle(MailColor.secondary)
                .lineLimit(large ? nil : 1).truncationMode(.middle)
                .frame(maxWidth: account.sample || textSize >= .xxLarge ? nil : 105, alignment: .trailing)
        }
    }
    #else
    @ViewBuilder private var identity: some View {
        if let account {
            Text(account.shortName).font(.caption).foregroundStyle(MailColor.secondary)
                .lineLimit(1).truncationMode(.middle).frame(maxWidth: account.sample ? nil : 105, alignment: .leading)
                .layoutPriority(1)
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
        Text(row.date, format: .dateTime.hour().minute())
            .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary)
    }
}
