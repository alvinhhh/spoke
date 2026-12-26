import SwiftUI
import UniformTypeIdentifiers

struct ReadingPane: View {
    @State private var earlierOpen = false
    @State private var revealVersion = 0
    @State private var expanded = Set<String>()
    @State private var visited: MailKey?

    private struct Arrival: Equatable {
        let key: MailKey
        let message: String?
    }

    @Environment(Workspace.self) private var model
    #if os(macOS)
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailShortcuts") private var showShortcuts = true
    @Environment(\.inboxColumns) private var columns
    #endif

    var body: some View {
        Group {
            if let row = model.selectedRow {
                VStack(spacing: 0) {
                    #if os(macOS)
                    if split {
                        HStack {
                            if let a = model.currentAccount {
                                Text(a.shortName).font(.callout).foregroundStyle(MailColor.secondary)
                            }
                            Spacer()
                            ReaderControls(row: row)
                        }.frame(height: 44).padding(.horizontal, 18)
                        Divider()
                    }
                    #else
                    if !model.mobileThread {
                        HStack { Spacer(); ReaderControls(row: row) }.padding(.horizontal, 14)
                        Divider()
                    }
                    #endif
                    conversation(row).id(revealVersion)
                    if model.hasNewMessage {
                        Divider()
                        Button {
                            earlierOpen = false
                            expanded.removeAll()
                            model.revealLatest()
                            revealVersion &+= 1
                        } label: {
                            Label("Read new message", systemImage: "envelope.badge")
                                .font(.body.weight(.medium)).touchTarget()
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(ComposerStyle.accent)
                        .padding(.vertical, 8)
                        .accessibilityIdentifier("reader.latest")
                    }
                    #if os(iOS)
                    if !model.hasNewMessage {
                        ReplyTools(row: row).padding(.horizontal, 21).padding(.vertical, 8)
                            .frame(maxWidth: 640)
                            .frame(maxWidth: .infinity)
                            .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                    }
                    #endif
                }
            } else {
                Text("Select a conversation").foregroundStyle(MailColor.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
    }

    private func conversation(_ row: MailRow) -> some View {
        let match = row.searchMatch?.earlierMessage(in: model.messages, for: row.id)
        return ScrollViewReader { scroll in
            ScrollView {
                // A folded thread contains just a few views. Only the history
                // needs lazy layout when someone unfolds a long exchange.
                VStack(alignment: .leading, spacing: 0) {
                    let delivered = model.messages.filter { $0.folder != "drafts" }
                    let visible = delivered.isEmpty ? model.messages : delivered
                    Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject)
                        #if os(macOS)
                        .font(.system(size: 22, weight: .semibold))
                        #else
                        .font(.title2.weight(.semibold))
                        #endif
                        .foregroundStyle(MailColor.ink)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.isHeader)
                    if let account = model.currentAccount, account.id == row.accountId {
                        let direct = visible.last?.to.contains(where: { $0.caseInsensitiveCompare(account.email) == .orderedSame }) == true
                        Text(verbatim: (direct ? "To " : "Mailbox  ") + account.email + (account.sample ? " · " + account.shortName : ""))
                            .font(.callout).foregroundStyle(MailColor.secondary)
                            #if os(macOS)
                            .lineLimit(2).truncationMode(.middle)
                            #else
                            .fixedSize(horizontal: false, vertical: true)
                            #endif
                            .padding(.top, 6)
                            .accessibilityLabel("Mailbox " + account.email)
                    }
                    if model.summaryLoading {
                        ProgressView().controlSize(.small).padding(.top, 18)
                    }
                    if let result = model.summary {
                        SummaryView(result: result) { ref in
                            model.sourceID = ref
                            if ref != visible.last?.id {
                                earlierOpen = true
                                expanded.insert(ref)
                            }
                            Task { @MainActor in
                                await Task.yield()
                                if model.selection == row.id { scroll.scrollTo(ref, anchor: .top) }
                            }
                        }.padding(.top, 22)
                    }
                    if let issue = model.threadFailure {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(issue).foregroundStyle(MailColor.secondary)
                            Button("Try again") { model.open(row.id) }
                                .accessibilityIdentifier("reader.retry")
                        }
                        .padding(.vertical, 22)
                    } else if model.messages.isEmpty {
                        MailProgress().frame(maxWidth: .infinity).padding(24)
                    }
                    let groupHistory = visible.count > 3
                    if groupHistory {
                        let count = visible.count - 1
                        Button {
                            earlierOpen.toggle()
                            #if os(iOS)
                            if !earlierOpen { expanded.removeAll() }
                            #endif
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: earlierOpen ? "chevron.down" : "chevron.right")
                                    .font(.caption.weight(.medium))
                                    .accessibilityHidden(true)
                                Text("\(count) earlier messages")
                                    .font(.callout.weight(.medium))
                                Spacer()
                            }
                            .foregroundStyle(MailColor.secondary).frame(minHeight: 38).touchTarget()
                            .contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        .accessibilityValue(earlierOpen ? "Expanded" : "Collapsed")
                        #if os(macOS)
                        .padding(.top, 13)
                        #else
                        .accessibilityIdentifier("history")
                        .padding(.top, 4)
                        #endif
                        #if os(iOS)
                        Divider()
                        #endif
                    }
                    if visible.count > 1, !groupHistory || earlierOpen {
                        let history = ForEach(visible.dropLast()) { message in
                            earlier(message, hit: row.searchMatch?.bodyHit(in: message, for: row.id),
                                    onward: onward(from: message, match: match, visible: visible, scroll: scroll))
                                .background(model.sourceID == message.id ? MailColor.selected : .clear)
                                .id(message.id)
                        }
                        if groupHistory {
                            LazyVStack(alignment: .leading, spacing: 0) { history }
                        } else {
                            history.padding(.top, 12)
                        }
                    }
                    if let latest = visible.last {
                        #if os(iOS)
                        if match == nil, groupHistory ? earlierOpen : visible.dropLast().contains(where: { expanded.contains($0.id) }) {
                            Text("Latest message")
                                .font(.callout.weight(.medium)).foregroundStyle(MailColor.secondary)
                                .accessibilityAddTraits(.isHeader).padding(.top, 12)
                        }
                        #endif
                        MessageCard(record: latest, latestInReader: true, identifyLatest: match != nil,
                                    searchHit: row.searchMatch?.bodyHit(in: latest, for: row.id))
                            .padding(.top, visible.count > 1 ? 12 : 20)
                            .background(model.sourceID == latest.id ? MailColor.selected : .clear)
                            .id(latest.id)
                    }
                    #if os(macOS)
                    if !model.hasNewMessage && (split || !showShortcuts || model.selecting || !model.marked.isEmpty) {
                        Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.top, 16)
                        ReplyTools(row: row).padding(.top, 7)
                    } else if !model.hasNewMessage && !delivered.isEmpty {
                        Button { MailCommand.reply.run(in: model) } label: {
                            Label(row.replyLabel, systemImage: "arrowshape.turn.up.left")
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(MailColor.ink)
                                .padding(.horizontal, 7).frame(height: 30).contentShape(Rectangle())
                        }
                        .buttonStyle(QuietButton()).help(row.replyLabel + "  R")
                        .accessibilityIdentifier("reply.inline")
                        .disabled(model.working || model.selection != row.id || !MailCommand.reply.available(in: model))
                        .padding(.leading, -7).padding(.top, 18)
                    }
                    #endif
                }
                #if os(macOS)
                .padding(.top, 22).padding(.bottom, 60)
                .frame(maxWidth: 640, alignment: .leading)
                .padding(.leading, columns?.subject ?? 32)
                .padding(.trailing, columns?.trailing ?? 32)
                .frame(maxWidth: .infinity, alignment: columns == nil ? .center : .leading)
                #else
                .padding(.top, 15).padding(.horizontal, 21).padding(.bottom, 32)
                .frame(maxWidth: 640, alignment: .leading)
                .frame(maxWidth: .infinity)
                #endif
            }.id(row.id)
                .onChange(of: Arrival(key: row.id, message: match), initial: true) { old, next in
                    if old.key != next.key {
                        earlierOpen = false
                        expanded.removeAll()
                        visited = nil
                    }
                    guard let target = next.message, visited != next.key else { return }
                    visited = next.key
                    earlierOpen = true
                    expanded.insert(target)
                    // Leave the subject visible for a short, two-message exchange.
                    if model.messages.first(where: { $0.folder != "drafts" })?.id != target {
                        Task { @MainActor in
                            await Task.yield()
                            guard model.selection == next.key, expanded.contains(target),
                                  model.selectedRow?.searchMatch?.messageId == target else { return }
                            scroll.scrollTo(target, anchor: .top)
                        }
                    }
                }
        }
    }

    private func narrowHistory(_ message: MailMessage) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "chevron.right")
                .font(.caption.weight(.medium)).frame(width: 18)
            #if os(macOS)
            Text(verbatim: message.sender).font(.callout.weight(.medium)).lineLimit(1)
                .foregroundStyle(MailColor.read).layoutPriority(1)
            Text(verbatim: message.historyExcerpt)
                .font(.callout).lineLimit(1)
            Spacer(minLength: 0)
            if !message.attachments.isEmpty { Image(systemName: "paperclip").imageScale(.small) }
            MessageTime(date: message.date)
            #else
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    Text(verbatim: message.sender).font(.callout.weight(.medium)).lineLimit(2)
                        .foregroundStyle(MailColor.read)
                    Spacer(minLength: 0)
                    if !message.attachments.isEmpty { Image(systemName: "paperclip").imageScale(.small) }
                    MessageTime(date: message.date)
                }
                Text(verbatim: message.historyExcerpt).font(.subheadline).lineLimit(1)
            }
            .padding(.vertical, 8)
            #endif
        }
        .foregroundStyle(MailColor.secondary).frame(minHeight: 35).touchTarget()
        .contentShape(Rectangle())
    }

    private func onward(from message: MailMessage, match: String?, visible: [MailMessage],
                        scroll: ScrollViewProxy) -> NewerMessages? {
        guard message.id == match, let latest = visible.last, latest.id != message.id,
              let index = visible.firstIndex(where: { $0.id == message.id }) else { return nil }
        return NewerMessages(count: visible.count - index - 1, date: latest.date) {
            guard model.selection == MailKey(accountId: message.accountId, threadId: message.threadId) else { return }
            scroll.scrollTo(latest.id, anchor: .top)
        }
    }

    private func earlier(_ message: MailMessage, hit: NSRange?, onward: NewerMessages?) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if expanded.contains(message.id) {
                MessageCard(record: message, searchHit: hit, onward: onward, collapse: {
                    expanded.remove(message.id)
                }).padding(.vertical, 12)
            } else {
                Button { expanded.insert(message.id) } label: {
                    #if os(macOS)
                    if let columns {
                        HStack(alignment: .firstTextBaseline, spacing: 0) {
                            EnvelopeClock(message: message, columns: columns)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .medium)).frame(width: 26)
                            Text(verbatim: message.sender).lineLimit(1).font(.body.weight(.medium))
                                .frame(width: columns.senderWidth, alignment: .leading)
                                .padding(.trailing, columns.afterSender)
                            Text(verbatim: message.historyExcerpt)
                                .font(.callout).lineLimit(1)
                            Spacer(minLength: 0)
                            if !message.attachments.isEmpty { Image(systemName: "paperclip").imageScale(.small) }
                        }
                        .frame(minHeight: 39).foregroundStyle(MailColor.secondary)
                        .padding(.leading, columns.time - columns.subject)
                        .contentShape(Rectangle())
                    } else {
                        narrowHistory(message)
                    }
                    #else
                    narrowHistory(message)
                    #endif
                }
                .buttonStyle(.plain)
                #if os(macOS)
                .padding(.leading, columns == nil ? -26 : 0)
                #endif
                .accessibilityLabel("Expand message from " + message.sender)
                .accessibilityValue(message.historyDescription)
                .accessibilityIdentifier("history." + message.id)
            }
            Rectangle().fill(MailColor.line).frame(height: 0.5)
        }
    }
}

#if os(macOS)
struct EnvelopeClock: View {
    let message: MailMessage
    let columns: InboxColumns

    var body: some View {
        VStack(alignment: .trailing, spacing: 2) {
            Text(message.date.formatted(columns.clock.format))
                .font(.system(size: 11.5).monospacedDigit())
            if !Calendar.current.isDateInToday(message.date) {
                Text(message.date, format: .dateTime.month(.abbreviated).day())
                    .font(.system(size: 10.5))
            }
        }
        .foregroundStyle(MailColor.secondary)
        .frame(width: columns.clock.width, alignment: .trailing)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(message.date.formatted(date: .complete, time: .shortened))
    }
}
#endif

private struct MessageTime: View {
    let date: Date
    var body: some View {
        Text(date, format: Calendar.current.isDateInToday(date) ?
             .dateTime.hour().minute() : .dateTime.month(.abbreviated).day().hour().minute())
            .font(.footnote.monospacedDigit()).foregroundStyle(MailColor.secondary)
            #if os(macOS)
            .fixedSize()
            #else
            .fixedSize(horizontal: false, vertical: true)
            #endif
    }
}

struct ReaderControls: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    var includesFiling = true
    var body: some View {
        HStack(spacing: 6) {
            #if os(macOS)
            Button { MailCommand.reply.run(in: model) } label: { icon("arrowshape.turn.up.left") }
                .buttonStyle(QuietButton())
                .accessibilityLabel(row.replyLabel).help(row.replyLabel + " (R)")
                .disabled(model.selection != row.id || model.hasNewMessage || model.messages.isEmpty || model.selecting)
            #endif
            if includesFiling {
                tool("Archive", "archivebox", .archive)
                tool("Snooze", "clock", .snooze)
            }
            tool(row.starred ? "Remove star" : "Star", row.starred ? "star.fill" : "star", .star)
            Menu {
                Button(row.unread ? "Mark as read" : "Mark as unread") { SwipeCommand.read.run(row, in: model) }
                Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
                Button("Move or label") { model.sheet = .label }
                Button("Auto-labels and cleanup…") {
                    guard let snapshot = LabelContext(row: row, accounts: model.accounts, messages: model.messages) else { return }
                    model.labelContext = snapshot
                    model.sheet = .autoLabels
                }.disabled(model.messages.isEmpty || model.selection != row.id)
                Menu("Group · " + (MailView(rawValue: row.category)?.title ?? "Other")) {
                    Text(verbatim: row.reason)
                    Divider()
                    ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { item in
                        Button(item.title) { model.classify(item.rawValue, key: row.id) }
                    }
                    Button("Other") { model.classify("other", key: row.id) }
                    Button("Use automatic group") { model.classify(nil, key: row.id) }
                }
                Divider()
                if model.selection == row.id, let text = MailMessage.textForSharing(in: model.messages, key: row.id) {
                    ShareLink(item: text, preview: SharePreview("Message text")) {
                        Label("Share latest message", systemImage: "square.and.arrow.up")
                    }
                }
                Button("Summarize") { model.summarize() }.disabled(model.summaryLoading || model.messages.isEmpty)
                Button("AI settings") { model.setupAccount = row.accountId; model.sheet = .ai }
                Divider()
                Button("Move to Trash", role: .destructive) { SwipeCommand.trash.run(row, in: model) }
            } label: { icon("ellipsis") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("More actions")
        }
        .foregroundStyle(MailColor.secondary)
        #if os(macOS)
        .tint(MailColor.secondary)
        #else
        .tint(.primary)
        #endif
    }

    private func icon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .foregroundStyle(symbol == "star.fill" ? MailColor.flag : MailColor.secondary)
            #if os(macOS)
            .font(.system(size: 15)).frame(width: 30, height: 28)
            #else
            .font(.body).frame(width: 44, height: 44)
            #endif
            .contentShape(Rectangle())
    }
    private func tool(_ name: String, _ symbol: String, _ command: SwipeCommand) -> some View {
        Button { command.run(row, in: model) } label: { icon(symbol) }
            #if os(macOS)
            .buttonStyle(QuietButton())
            #else
            .buttonStyle(.plain)
            #endif
            .accessibilityLabel(name).help(name)
    }
}

struct ReplyTools: View {
    @Environment(Workspace.self) private var model
    let row: MailRow

    #if os(iOS)
    var body: some View {
        let account = model.accounts.first { $0.id == row.accountId }
        let latest = model.messages.last { $0.folder != "drafts" }
        let disabled = account == nil || model.engine == nil || latest == nil
            || model.working || model.selection != row.id || model.replyReview != nil
            || model.editor != nil || model.pendingEditor != nil
        let showAll = !directReplyOnly(latest, account: account)
        ViewThatFits(in: .horizontal) {
            actions(account, showAll: showAll)
            actions(account, showAll: showAll).labelStyle(.iconOnly)
        }
        .font(.callout.weight(.medium))
        .foregroundStyle(MailColor.read).buttonStyle(.plain)
        .disabled(disabled).opacity(disabled ? 0.45 : 1)
    }

    private func directReplyOnly(_ message: MailMessage?, account: MailAccount?) -> Bool {
        guard let message, let account, message.folder != "sent",
              message.to.count == 1, message.cc.isEmpty, message.bcc?.isEmpty != false,
              message.to[0].caseInsensitiveCompare(account.email) == .orderedSame,
              message.from.contains("@"), account.email.contains("@") else { return false }
        return !([account.email] + account.aliases).contains {
            $0.caseInsensitiveCompare(message.from) == .orderedSame
        }
    }

    private func actions(_ account: MailAccount?, showAll: Bool) -> some View {
        HStack(spacing: 12) {
            Button { model.compose(.reply) } label: {
                ViewThatFits(in: .horizontal) {
                    if let account {
                        HStack(spacing: 6) {
                            Label(row.replyLabel, systemImage: "arrowshape.turn.up.left")
                                .labelStyle(.titleAndIcon).fontWeight(.semibold)
                            Text(verbatim: "· " + account.shortName).foregroundStyle(MailColor.secondary)
                        }.fixedSize(horizontal: true, vertical: false)
                    }
                    VStack(spacing: 2) {
                        Text(row.replyLabel).fontWeight(.semibold)
                        if let account {
                            Text(verbatim: account.shortName).font(.caption)
                                .foregroundStyle(MailColor.secondary)
                                .lineLimit(2).truncationMode(.middle)
                        }
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, 5)
                .frame(minWidth: 90, maxWidth: .infinity, minHeight: 48)
                .foregroundStyle(MailColor.ink)
                .background(MailColor.field, in: RoundedRectangle(cornerRadius: 12))
                .contentShape(Rectangle())
            }
            .contextMenu {
                if let account, account.provider == .gmail && !account.sample {
                    Button("Reply from another address…") { model.chooseAddress(.reply) }
                    if showAll {
                        Button("Reply all from another address…") { model.chooseAddress(.replyAll) }
                    }
                    Button("Forward from another address…") { model.chooseAddress(.forward) }
                }
            }
            .accessibilityIdentifier("reply").accessibilityLabel(row.replyLabel)
            .accessibilityValue(account.map { $0.sample ? "\($0.shortName), \($0.email)" : $0.email } ?? "")
            if showAll {
                action("Reply all", icon: "arrowshape.turn.up.left.2", id: "replyAll") { model.compose(.replyAll) }
            }
            action("Forward", icon: "arrowshape.turn.up.right", id: "forward") { model.compose(.forward) }
        }
    }
    #else
    var body: some View {
        ViewThatFits(in: .horizontal) {
            actions
            actions.labelStyle(.iconOnly)
        }
        .font(.system(size: 13, weight: .medium))
        .foregroundStyle(.primary).buttonStyle(.plain)
        .disabled(model.messages.isEmpty || model.working || model.selection != row.id)
    }

    private var actions: some View {
        HStack(spacing: 0) {
            action(row.replyLabel, icon: "arrowshape.turn.up.left", id: "reply") { model.compose(.reply) }
            action("Reply all", icon: "arrowshape.turn.up.left.2", id: "replyAll") { model.compose(.replyAll) }
            action("Forward", icon: "arrowshape.turn.up.right", id: "forward") { model.compose(.forward) }
        }
    }
    #endif

    private func action(_ title: String, icon: String, id: String, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            Label(title, systemImage: icon)
                .fixedSize()
                #if os(macOS)
                .frame(height: 32).padding(.trailing, 22)
                .foregroundStyle(id == "reply" ? MailColor.focus : MailColor.read)
                #else
                .frame(minWidth: 44, minHeight: 44)
                #endif
                .contentShape(Rectangle())
        }
        .accessibilityIdentifier(id).accessibilityLabel(title)
    }
}

struct SummaryView: View {
    @Environment(Workspace.self) private var model
    let result: MailProposal
    let jump: (String) -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Summary").font(.headline)
                Spacer()
                Button { model.summary = nil } label: { Image(systemName: "xmark") }
                    .buttonStyle(.plain).accessibilityLabel("Close summary")
            }
            let facts = result.text.components(separatedBy: "\n\n")
            ForEach(facts.indices, id: \.self) { i in
                VStack(alignment: .leading, spacing: 6) {
                    Text(facts[i]).lineSpacing(3).textSelection(.enabled)
                    if result.sourceIds.indices.contains(i), let ref = model.messages.first(where: { $0.id == result.sourceIds[i] }) {
                        Button { jump(ref.id) } label: {
                            Label(ref.sender + " · " + ref.date.formatted(date: .abbreviated, time: .shortened), systemImage: "arrow.down.right")
                        }.buttonStyle(.borderless).font(.caption)
                    }
                }
            }
            if result.text.isEmpty { Text("No supported details found.").foregroundStyle(MailColor.secondary) }
        }.padding(15).background(ComposerStyle.accent.opacity(0.075), in: RoundedRectangle(cornerRadius: 12))
    }
}

struct FileExport: FileDocument {
    static var readableContentTypes: [UTType] { [.data] }
    let bytes: Data
    init(data: Data) { bytes = data }
    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        bytes = data
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: bytes) }
}

extension MailMessage {
    var historyExcerpt: String {
        body.prefix(300).split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
    var historyDescription: String {
        date.formatted(date: .complete, time: .shortened) + ". " + historyExcerpt
    }
}

struct NewerMessages: View {
    let count: Int
    let date: Date
    let jump: () -> Void

    private var latest: String {
        let format = Calendar.current.isDateInToday(date)
            ? Date.FormatStyle().hour().minute()
            : Date.FormatStyle().month(.abbreviated).day().hour().minute()
        return "Latest, " + date.formatted(format)
    }

    var body: some View {
        Button(action: jump) {
            HStack(spacing: 4) {
                #if os(macOS)
                ViewThatFits(in: .horizontal) {
                    Text(verbatim: latest).fixedSize()
                    Text("Latest").fixedSize()
                }
                #else
                Text("Go to latest")
                #endif
                Image(systemName: "arrow.down").imageScale(.small).accessibilityHidden(true)
            }
            .font(.footnote.weight(.medium).monospacedDigit())
            .foregroundStyle(MailColor.read)
            .padding(.horizontal, 5).frame(minHeight: 23)
            .touchTarget().contentShape(Rectangle())
        }
        #if os(macOS)
        .buttonStyle(QuietButton()).help("Go to the latest message")
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityLabel(Text(verbatim: "Go to latest message, " + date.formatted()))
        .accessibilityValue(count == 1 ? "1 newer message" : "\(count) newer messages")
        .accessibilityIdentifier("search.latest")
    }
}

struct MessageCard: View {
    let record: MailMessage
    var showsAttachments = true
    var latestInReader = false
    var identifyLatest = false
    var searchHit: NSRange? = nil
    var onward: NewerMessages? = nil
    var collapse: (() -> Void)? = nil
    @State private var showDetails = false
    #if os(macOS)
    @Environment(\.inboxColumns) private var columns

    private func wideHeader(_ columns: InboxColumns) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 0) {
            EnvelopeClock(message: record, columns: columns)
            if let collapse {
                Button(action: collapse) {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 10, weight: .medium)).foregroundStyle(MailColor.secondary)
                        .frame(width: 26, height: 22).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Collapse message from " + record.sender)
                .accessibilityValue(record.historyDescription)
                .accessibilityIdentifier("history." + record.id)
            } else {
                Color.clear.frame(width: 26, height: 1)
            }
            Button { showDetails.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: 0) {
                    Text(verbatim: record.sender).font(.body.weight(.semibold)).lineLimit(2)
                        .foregroundStyle(MailColor.ink)
                        .frame(width: columns.senderWidth, alignment: .leading)
                        .padding(.trailing, columns.afterSender)
                    Text(verbatim: record.from).font(.callout)
                        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    Image(systemName: showDetails ? "info.circle.fill" : "info.circle")
                        .font(.system(size: 12)).padding(.leading, 6)
                }
                .foregroundStyle(MailColor.secondary).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("From \(record.sender), \(record.from)")
            .accessibilityHint(showDetails ? "Hide message details" : "Show message details")
            if let onward {
                Spacer(minLength: 10)
                onward
            } else if identifyLatest {
                Spacer(minLength: 10)
                Text("Latest").font(.footnote.weight(.medium)).foregroundStyle(MailColor.read)
            }
        }
        .padding(.leading, columns.time - columns.subject)
    }
    #endif

    private var timing: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            if identifyLatest {
                Text("Latest").font(.footnote.weight(.medium)).foregroundStyle(MailColor.read)
            }
            MessageTime(date: record.date)
            #if os(macOS)
            if let onward { onward }
            #endif
        }
    }

    @ViewBuilder private var foldMessage: some View {
        if let collapse {
            Button(action: collapse) {
                Image(systemName: "chevron.down")
                    .font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    #if os(macOS)
                    .frame(width: 18, height: 20)
                    #else
                    .frame(width: 44, height: 44)
                    #endif
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Collapse message from " + record.sender)
            .accessibilityValue(record.historyDescription)
            .accessibilityIdentifier("history." + record.id)
        }
    }

    private func narrowHeader(inlineTime: Bool = true) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            #if os(macOS)
            foldMessage
            #endif
            Button { showDetails.toggle() } label: {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: record.sender).lineLimit(2).font(.body.weight(.semibold))
                        .foregroundStyle(MailColor.ink).layoutPriority(1)
                    #if os(macOS)
                    if record.sender != record.from {
                        Text(verbatim: record.from).font(.callout)
                            .lineLimit(1).truncationMode(.middle)
                    }
                    #endif
                    Image(systemName: showDetails ? "info.circle.fill" : "info.circle")
                        .font(.subheadline)
                }.foregroundStyle(MailColor.secondary).touchTarget().contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("From \(record.sender), \(record.from)")
            .accessibilityHint(showDetails ? "Hide message details" : "Show message details")
            Spacer(minLength: 0)
            if inlineTime { timing }
            #if os(iOS)
            if collapse != nil { foldMessage.padding(.trailing, -8) }
            #endif
        }
        #if os(macOS)
        .padding(.leading, collapse == nil ? 0 : -26)
        #endif
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            #if os(macOS)
            if let columns { wideHeader(columns) } else { narrowHeader() }
            #else
            VStack(alignment: .leading, spacing: 0) {
                if let onward {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Text("Earlier match").font(.footnote.weight(.medium)).foregroundStyle(MailColor.read)
                            .accessibilityAddTraits(.isHeader)
                        Spacer(minLength: 0)
                        onward
                    }
                }
                ViewThatFits(in: .horizontal) {
                    narrowHeader()
                    VStack(alignment: .leading, spacing: 0) {
                        narrowHeader(inlineTime: false)
                        timing
                    }
                }
                if !showDetails, !record.from.isEmpty, record.sender != record.from {
                    Text(verbatim: record.from)
                        .font(.footnote).foregroundStyle(MailColor.secondary)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .accessibilityHidden(true)
                }
            }
            #endif
            if showDetails {
                VStack(alignment: .leading, spacing: 6) {
                    Text("From  \(record.from)")
                    Text("To  \(record.to.joined(separator: ", "))")
                    if !record.cc.isEmpty { Text("Cc  \(record.cc.joined(separator: ", "))") }
                    Text(record.date.formatted(date: .complete, time: .shortened))
                }.font(.callout).foregroundStyle(MailColor.secondary).textSelection(.enabled)
            }
            if record.labels.contains("spoke:body-unavailable") {
                Text("Message body unavailable. Refresh to try again.").foregroundStyle(MailColor.secondary)
            }
            if (record.suspectedTrackers ?? 0) > 0 {
                Label("Possible tracking image blocked", systemImage: "eye.slash")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            } else if (record.remoteImages ?? 0) > 0 {
                Label("Remote images blocked", systemImage: "photo")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            if record.receiptRequested == true {
                Text("The sender requested a read receipt. No receipt was sent.")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            MessageText(bodyText: record.body, runs: record.bodyRuns ?? [], searchHit: searchHit)
                .foregroundStyle(MailColor.ink).textSelection(.enabled).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                #if SPOKE_BENCHMARK
                .background {
                    if latestInReader, !record.body.isEmpty, !record.labels.contains("spoke:body-unavailable") {
                        BenchmarkMarker(.message(MailKey(accountId: record.accountId, threadId: record.threadId)))
                    }
                }
                #endif
            if showsAttachments, !record.attachments.isEmpty {
                MessageAttachments(record: record)
            }
            let visibleLabels = record.labels.filter { !$0.hasPrefix("spoke:") }
            if !visibleLabels.isEmpty {
                Text(visibleLabels.joined(separator: "  ·  ")).font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
    }
}

struct MessageAttachments: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    @State private var transfer: Task<Void, Never>?
    @State private var preview: Preview?
    @State private var save: Export?
    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var textSize
    #endif

    private struct Preview: Identifiable {
        let id = UUID()
        let title: String
        let text: String
    }

    private struct Export {
        let name: String
        let document: FileExport
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            ForEach(record.attachments.indices, id: \.self) { index in
                attachment(index)
            }
        }
        .disabled(model.engine == nil)
        .sheet(item: $preview) { item in
            TextAttachmentPreview(filename: item.title, text: item.text)
        }
        .background {
            if let save {
                ExportPanel(save: save) { failed in
                    self.save = nil
                    if failed { model.failure = "Couldn’t save the attachment." }
                }
            }
        }
        .onDisappear { reset() }
        .onChange(of: record.accountId) { reset() }
        .onChange(of: record.id) { reset() }
        .onChange(of: record.attachments) { reset() }
        .onChange(of: record.attachmentInfo) { reset() }
    }

    // Only create an export panel after the requested file is available.
    private struct ExportPanel: View {
        let save: Export
        let done: (Bool) -> Void
        @State private var visible = false

        var body: some View {
            Color.clear
                .onAppear { visible = true }
                .fileExporter(isPresented: $visible, document: save.document,
                              contentTypes: [.data], defaultFilename: save.name) { result in
                    if case .failure = result { done(true) } else { done(false) }
                } onCancellation: {
                    done(false)
                }
        }
    }

    private func reset() {
        transfer?.cancel()
        transfer = nil
        preview = nil
        save = nil
    }

    private func attachment(_ index: Int) -> some View {
        let metadata = record.attachments[index]
        let file = record.file(at: index)
        let canPreview = file?.canPreviewText == true
        #if os(iOS)
        let layout = textSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(spacing: 10))
        #else
        let layout = AnyLayout(HStackLayout(spacing: 14))
        #endif
        let name = HStack(spacing: 9) {
            Image(systemName: canPreview ? "doc.text.magnifyingglass" : "doc")
                .foregroundStyle(MailColor.secondary)
            Text(verbatim: metadata.name).multilineTextAlignment(.leading)
                .lineLimit(2).truncationMode(.middle).foregroundStyle(MailColor.read)
            #if os(iOS)
            Spacer(minLength: 0)
            #endif
            if let file {
                Text(file.displaySize).font(.caption).foregroundStyle(MailColor.secondary).fixedSize()
            }
        }
        .touchTarget().contentShape(Rectangle())
        return layout {
            if canPreview {
                Button { open(index, previewing: true) } label: { name }
                    .accessibilityLabel(Text(verbatim: "Preview " + metadata.name))
                    .accessibilityIdentifier("previewAttachment.\(index)")
                    .accessibilityValue(Text(verbatim: file?.displaySize ?? ""))
                    .help("Preview attachment")
            } else {
                name
            }
            if file != nil {
                Button { open(index, previewing: false) } label: {
                    Text("Save").fontWeight(.semibold).foregroundStyle(MailColor.ink)
                        .fixedSize().touchTarget().contentShape(Rectangle())
                }
                .accessibilityLabel(Text(verbatim: "Save " + metadata.name))
                .accessibilityHint("Save attachment to a location you choose")
            } else {
                Text("Unavailable").foregroundStyle(MailColor.secondary).fixedSize()
            }
        }
        .buttonStyle(.plain).font(.callout.weight(.medium))
        #if os(iOS)
        .padding(.horizontal, 12).padding(.vertical, 2)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 10))
        #else
        .frame(minHeight: 32)
        #endif
    }

    private func open(_ index: Int, previewing: Bool) {
        guard let engine = model.engine, transfer == nil, let file = record.file(at: index) else { return }
        let metadata = record.attachments[index]
        transfer = Task {
            defer { if !Task.isCancelled { transfer = nil } }
            do {
                let request = try record.attachmentRequest(at: index, preview: previewing)
                if previewing {
                    let content: AttachmentPreview = try await engine.call(request)
                    guard !Task.isCancelled, engine === model.engine else { return }
                    preview = Preview(title: metadata.name, text: content.text)
                } else {
                    let attachment: ComposeAttachment = try await engine.call(request)
                    try Task.checkCancellation()
                    guard engine === model.engine else { return }
                    guard let data = await Task.detached(priority: .userInitiated, operation: {
                        Data(base64Encoded: attachment.data)
                    }).value, Int64(data.count) == file.bytes, attachment.name == metadata.name
                    else { throw MailFailure(code: "conflict") }
                    guard !Task.isCancelled, engine === model.engine else { return }
                    let clean = String(attachment.name.unicodeScalars.filter {
                        !CharacterSet.controlCharacters.contains($0) && !CharacterSet(charactersIn: "/:\\").contains($0)
                    }).trimmingCharacters(in: CharacterSet(charactersIn: ". ").union(.whitespacesAndNewlines))
                    save = Export(name: clean.isEmpty ? "attachment" : String(clean.prefix(160)),
                                  document: FileExport(data: data))
                }
            } catch {
                guard !Task.isCancelled, engine === model.engine else { return }
                if previewing, (error as? MailFailure)?.code == "invalid" {
                    model.failure = "Can’t preview this file as plain text. You can still save it."
                } else { model.show(error) }
            }
        }
    }
}
