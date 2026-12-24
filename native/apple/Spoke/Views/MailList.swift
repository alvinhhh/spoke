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

struct MailList: View {
    @Environment(Workspace.self) private var model
    @AppStorage("compactList") private var compact = false
    @AppStorage("leadingAction") var leadingAction = SwipeCommand.read
    @AppStorage("trailingAction") var trailingAction = SwipeCommand.archive
    @FocusState private var search: Bool
    @Environment(\.dynamicTypeSize) var typeSize
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var size
    #endif

    var body: some View {
        @Bindable var model = model
        VStack(spacing: 0) {
            header
            if model.incomplete || model.offline || model.remoteLimited || !model.syncIssues.isEmpty {
                syncStatus
            }
            Divider()
            if model.rows.isEmpty && !model.fetching {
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
            if model.selecting || !model.marked.isEmpty { bulkBar }
            #if os(iOS)
            if !model.selecting && model.marked.isEmpty { mobileBar }
            #endif
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(ComposerStyle.surface)
        .onChange(of: model.searchFocus) {
            if model.searchFocus { search = true; model.searchFocus = false }
        }
    }

    private var header: some View {
        VStack(spacing: 10) {
            HStack(spacing: 11) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(model.heading).font(.title2.bold()).lineLimit(1).accessibilityAddTraits(.isHeader)
                    #if os(macOS)
                    if model.accountId != nil {
                        Text(model.searchScope).font(.caption).foregroundStyle(MailColor.secondary).lineLimit(1)
                    }
                    #endif
                }
                #if os(iOS)
                Button { model.sheet = .folders } label: {
                    HStack(spacing: 5) {
                        Text(model.searchScope).lineLimit(1).truncationMode(.middle)
                        Image(systemName: "chevron.down").font(.caption.weight(.semibold))
                    }.font(.subheadline.weight(.medium)).touchTarget()
                }.accessibilityLabel("Mailboxes, " + model.searchScope)
                #endif
                Spacer()
                if model.fetching || model.syncing { ProgressView().controlSize(.small) }
                #if os(macOS)
                Button { model.sheet = .commands } label: {
                    Text("⌘K").font(.callout.weight(.medium)).foregroundStyle(.secondary)
                        .padding(.horizontal, 7).padding(.vertical, 4)
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(.secondary.opacity(0.25)))
                }.buttonStyle(.plain).accessibilityLabel("Commands").help("Commands and shortcuts")
                #endif
                Menu {
                    Button(model.selecting ? "Cancel selection" : "Select messages") {
                        model.marked.removeAll()
                        model.selecting.toggle()
                    }
                    Button("Refresh") { model.reload(); model.refresh() }
                    Button(compact ? "Comfortable rows" : "Compact rows") { compact.toggle() }
                    if model.accountId != nil {
                        Button("Saved searches") { model.sheet = .saved }
                    }
                    Button("Settings") { model.sheet = .options }
                } label: { Image(systemName: "ellipsis.circle").font(.title3).touchTarget() }
                    .menuStyle(.borderlessButton).fixedSize().accessibilityLabel("Inbox options")
            }
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search mail", text: Binding(get: { model.query }, set: { model.search($0) }), prompt: Text("Search mail").foregroundColor(MailColor.fieldHint))
                    .textFieldStyle(.plain).focused($search)
                    .accessibilityIdentifier("mail.search")
                    .onSubmit { search = false }
                    #if os(iOS)
                    .autocorrectionDisabled().textInputAutocapitalization(.never).submitLabel(.search)
                    #else
                    .onExitCommand { search = false; if !model.query.isEmpty { model.search("") } }
                    #endif
                if model.query.isEmpty {
                    #if os(macOS)
                    Text("/").font(.callout.monospaced()).foregroundStyle(.secondary)
                    #endif
                } else {
                    if model.accountId != nil {
                        Button { model.sheet = .saved } label: { Image(systemName: "bookmark") }
                            .buttonStyle(.plain).accessibilityLabel("Save search")
                    }
                    Button { model.search(""); search = false } label: { Image(systemName: "xmark.circle.fill") }
                        .buttonStyle(.plain).foregroundStyle(.secondary).accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 11)
            #if os(macOS)
            .frame(minHeight: 33)
            #else
            .frame(minHeight: 44)
            #endif
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 9))
            .overlay(RoundedRectangle(cornerRadius: 9).stroke(search ? ComposerStyle.accent : .clear, lineWidth: 1.5))
            .contentShape(Rectangle())
            .onTapGesture { search = true }
            if search && model.query.isEmpty {
                Text("from:  to:  subject:  after:  before:  has:attachment")
                    .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
            }
        }.padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 12)
    }

    private var syncStatus: some View {
        let warning = model.syncIssues.first(where: { model.accountId == nil || model.accountId == $0.key })?.value
        let status = warning ?? (model.offline ? "Offline · Cached mail only" :
            (model.remoteLimited ? "More results may be available online" : "Syncing older mail · Partial results"))
        return HStack {
            Image(systemName: model.offline ? "wifi.slash" : "arrow.triangle.2.circlepath")
            Text(status)
            Spacer()
            if warning != nil { Button("Accounts") { model.sheet = .options }.buttonStyle(.borderless) }
        }.font(.caption).padding(.horizontal, 16).padding(.bottom, 10)
    }

    private var conversations: some View {
        ScrollViewReader { scroll in
            List {
                ForEach(model.rows) { row in
                    messageRow(row)
                        .id(row.id)
                        .listRowBackground(Color.clear)
                        .listRowSeparator(.hidden)
                        .listRowInsets(EdgeInsets(top: 0, leading: 7, bottom: 0, trailing: 7))
                        .onAppear {
                            if row.id == model.rows.last?.id && model.more && !model.fetching { model.reload(nextPage: true) }
                        }
                }
                if model.more {
                    Button("Load more") { model.reload(nextPage: true) }.disabled(model.fetching)
                }
            }
            .listStyle(.plain).scrollContentBackground(.hidden)
            .onChange(of: model.selection) {
                #if os(macOS)
                if let key = model.selection { scroll.scrollTo(key) }
                #endif
            }
            .onChange(of: model.query) { if let key = model.rows.first?.id { scroll.scrollTo(key, anchor: .top) } }
            #if os(iOS)
            .refreshable { model.refresh(); await model.waitForRefresh(); model.reload() }
            .scrollDismissesKeyboard(.interactively)
            #endif
        }
    }

    private func messageRow(_ row: MailRow) -> some View {
        let account = model.accounts.first { $0.id == row.accountId }
        let checked = model.marked.contains(row.id)
        let selected = row.id == model.selection && !model.selecting
        return HStack(alignment: .top, spacing: 6) {
            if model.selecting {
                Button { mark(row) } label: {
                    Image(systemName: checked ? "checkmark.circle.fill" : "circle").font(.title3)
                }.buttonStyle(.plain).accessibilityLabel(checked ? "Deselect" : "Select")
            }
            Button {
                search = false
                if model.selecting { mark(row); return }
                #if os(macOS)
                if NSEvent.modifierFlags.contains(.command) { mark(row); return }
                model.open(row.id)
                #else
                model.open(row.id, showMobile: size != .regular || (UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first?.bounds.width ?? 0) < 780)
                #endif
            } label: {
                ConversationLabel(row: row, account: account, compact: compact && !typeSize.isAccessibilitySize)
                    .contentShape(Rectangle())
            }.buttonStyle(RowPress())
            .accessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
            .accessibilityAddTraits(checked || selected ? .isSelected : [])
        }
        .padding(.horizontal, 8).padding(.vertical, compact ? 7 : 10)
        .background((selected || checked) ? MailColor.selected : Color.clear, in: RoundedRectangle(cornerRadius: 10))
        .overlay(alignment: .bottom) { if !selected && !checked { Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.leading, 22) } }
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

    private var bulkBar: some View {
        HStack(spacing: 17) {
            Button("Done") { model.marked.removeAll(); model.selecting = false }
            Text("\(model.marked.count)").monospacedDigit()
            Spacer()
            Group {
                Button { model.perform(.archive, label: "Archived") } label: { Image(systemName: "archivebox") }.accessibilityLabel("Archive")
                Button { model.perform(.read(true), label: "Marked read") } label: { Image(systemName: "envelope.open") }.accessibilityLabel("Mark read")
                Button { model.perform(.trash, label: "Moved to Trash") } label: { Image(systemName: "trash") }.accessibilityLabel("Move to Trash")
            }.disabled(model.marked.isEmpty)
        }.buttonStyle(.borderless).padding(15).background(.bar)
    }

    private var mobileBar: some View {
        HStack {
            Button { model.sheet = .folders } label: { Label("Mailboxes", systemImage: "tray.full").touchTarget() }
            Spacer()
            Button { model.sheet = .commands } label: { Image(systemName: "command").touchTarget() }.accessibilityLabel("Commands")
            Spacer()
            if !model.outbox.isEmpty {
                Button { model.sheet = .outbox } label: { Label("\(model.outbox.count)", systemImage: "tray.and.arrow.up") }
                Spacer()
            }
            Button { model.compose() } label: { Label("Compose", systemImage: "square.and.pencil").touchTarget() }
                .fontWeight(.semibold).accessibilityIdentifier("compose")
        }.padding(.horizontal, 20).frame(minHeight: 52).background(.bar)
            .labelStyle(.automatic)
            .font(.callout.weight(.medium))
    }
}

struct ConversationLabel: View {
    let row: MailRow
    let account: MailAccount?
    let compact: Bool
    @Environment(\.dynamicTypeSize) private var textSize
    private var large: Bool { textSize.isAccessibilitySize }
    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Circle().fill(row.unread ? ComposerStyle.accent : .clear).frame(width: 7, height: 7)
                .alignmentGuide(.firstTextBaseline) { d in d[.bottom] + 1.5 }
            VStack(alignment: .leading, spacing: 3) {
                HStack(alignment: .firstTextBaseline, spacing: 5) {
                    Text(row.sender).font(.body.weight(row.unread ? .semibold : .regular))
                        .lineLimit(large ? nil : 1).truncationMode(.tail)
                    if row.count > 1 {
                        Text("\(row.count)").monospacedDigit().font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    }
                    Spacer(minLength: 3)
                    if !large { indicators }
                }
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(row.subject.isEmpty ? "(No subject)" : row.subject)
                        .font(.subheadline.weight(row.unread ? .medium : .regular))
                        .lineLimit(large ? nil : 1)
                    if compact { Spacer(minLength: 4); identity }
                }
                if !compact {
                    HStack(alignment: .firstTextBaseline, spacing: 7) {
                        identity
                        Text(row.preview).lineLimit(large ? 3 : 1).font(.subheadline).foregroundStyle(MailColor.secondary)
                            .layoutPriority(-1)
                    }
                }
                if large { HStack { indicators } }
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityValue([row.unread ? "Unread" : "", row.starred ? "Starred" : "", row.hasAttachments ? "Has attachments" : ""].filter { !$0.isEmpty }.joined(separator: ", "))
    }
    @ViewBuilder private var identity: some View {
        if let account {
            Text(account.shortName).font(.caption.weight(.semibold)).foregroundStyle(account.color)
                .lineLimit(1).truncationMode(.middle).frame(maxWidth: account.sample ? nil : 105, alignment: .leading)
                .layoutPriority(1)
        }
    }
    @ViewBuilder private var indicators: some View {
        if row.hasAttachments { Image(systemName: "paperclip").font(.caption).foregroundStyle(MailColor.secondary) }
        if row.starred { Image(systemName: "star.fill").font(.caption).foregroundStyle(MailColor.flag) }
        Text(row.date, format: Calendar.current.isDateInToday(row.date) ? .dateTime.hour().minute() : .dateTime.month(.abbreviated).day())
            .font(.caption.monospacedDigit()).foregroundStyle(MailColor.secondary)
    }
}
