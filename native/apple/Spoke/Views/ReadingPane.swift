import SwiftUI
import UniformTypeIdentifiers

// The split view can keep its reader when two searches open the same
// conversation. Track the actual hit and each visit, including a return to
// the same result after a different selection.
struct ReaderHistory {
    struct Arrival: Hashable {
        let key: MailKey
        let visit: UInt64
        var match: String?
        var latest: String?
    }

    // A message ID can recur in another mailbox or on a later visit.
    struct Position: Hashable {
        let arrival: Arrival
        let message: String
    }

    var earlierOpen = false
    var expanded = Set<String>()
    private(set) var current: Arrival?
    private var requested: Arrival?
    private(set) var comparingLatest = false

    // A search jump only changes the reading position. Replies still address
    // the latest message, even after the reader returns to a folded hit.
    mutating func compare(_ arrival: Arrival, latest: Bool) -> Bool {
        guard arrival == current, let match = arrival.match else { return false }
        comparingLatest = latest
        if !latest {
            earlierOpen = true
            expanded.insert(match)
        }
        return true
    }

    func destination(_ key: MailKey, visit: UInt64, match: String?) -> Arrival {
        if let requested, requested.key == key, requested.visit == visit { return requested }
        return Arrival(key: key, visit: visit, match: match)
    }

    // An explicit request to read new mail wins over a search hit that
    // became an earlier message. The row can refresh in either order.
    @MainActor mutating func readLatest(in model: Workspace) {
        guard model.hasNewMessage, let key = model.selection else { return }
        model.revealLatest()
        guard let last = model.messages.last(where: { $0.folder != "drafts" }),
              last.accountId == key.accountId, last.threadId == key.threadId else { return }
        requested = Arrival(key: key, visit: model.selectionVersion, latest: last.id)
    }

    mutating func arrive(_ next: Arrival) -> Bool {
        guard current != next else { return false }
        current = next
        comparingLatest = false
        if requested != next { requested = nil }
        earlierOpen = next.match != nil
        expanded.removeAll()
        if let match = next.match { expanded.insert(match) }
        return true
    }
}

struct ReadingPane: View {
    @State private var history = ReaderHistory()
    @State private var jumpFocus: ReaderHistory.Position?

    @Environment(Workspace.self) private var model
    #if os(macOS)
    var stacked = false
    @State private var measured: (page: ReaderHistory.Arrival, height: CGFloat)?
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailShortcuts") private var showShortcuts = false
    @Environment(\.inboxColumns) private var columns
    #endif

    var body: some View {
        Group {
            if let row = model.selectedRow {
                VStack(spacing: 0) {
                    #if os(iOS)
                    if !model.mobileThread {
                        HStack(spacing: 6) { Spacer(); ReaderControls(row: row); ContactButton() }.padding(.horizontal, 14)
                        Divider()
                    }
                    #endif
                    #if os(macOS)
                    if split && stacked {
                        HStack(spacing: 6) {
                            MessageNavigation(row: row)
                            Spacer()
                            ReaderControls(row: row, besideList: true)
                        }
                        .padding(.horizontal, 22).frame(height: 34)
                    }
                    #endif
                    conversation(row)
                    if model.hasNewMessage {
                        Divider()
                        let readLatest = Button {
                            history.readLatest(in: model)
                        } label: {
                            Label("Read new message", systemImage: "envelope.badge")
                                .font(.body.weight(.medium)).touchTarget()
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(ComposerStyle.accent)
                        .padding(.vertical, 8)
                        .accessibilityIdentifier("reader.latest")
                        #if os(iOS)
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 12) { ReaderFiling(row: row); readLatest }
                            VStack(spacing: 0) { readLatest; ReaderFiling(row: row) }
                        }
                        .padding(.horizontal, 14)
                        #else
                        readLatest
                        #endif
                    }
                    #if os(macOS)
                    if split && !model.hasNewMessage {
                        let ready = measured?.page.key == row.id && measured?.page.visit == model.selectionVersion && !model.messages.isEmpty
                        ReplyTools(row: row, besideList: true)
                            .opacity(ready ? 1 : 0)
                            .disabled(!ready)
                            .accessibilityHidden(!ready)
                            .frame(maxWidth: 640, alignment: .leading)
                            .padding(.horizontal, 24).padding(.vertical, 9)
                            .frame(maxWidth: .infinity)
                    }
                    if split { Spacer(minLength: 0) }
                    #else
                    if !model.hasNewMessage {
                        ReplyTools(row: row).padding(.horizontal, 14).padding(.vertical, 8)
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
        let arrival = history.destination(row.id, visit: model.selectionVersion, match: match)
        return ScrollViewReader { scroll in
            ScrollView {
                // A folded thread contains just a few views. Only the history
                // needs lazy layout when someone unfolds a long exchange.
                VStack(alignment: .leading, spacing: 0) {
                    let delivered = model.messages.filter { $0.folder != "drafts" }
                    let visible = delivered.isEmpty ? model.messages : delivered
                    let subject = Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject)
                        #if os(macOS)
                        .font(.system(size: stacked ? 19 : 22, weight: .semibold))
                        #else
                        .font(.title2.weight(.semibold))
                        #endif
                        .foregroundStyle(MailColor.ink)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.isHeader)
                    #if os(macOS)
                    subject
                    #else
                    if model.mobileThread {
                        HStack(alignment: .top, spacing: 8) {
                            subject
                            ContactButton().padding(.vertical, -8).padding(.trailing, -10)
                        }
                    } else {
                        subject
                    }
                    #endif
                    if let account = model.currentAccount, account.id == row.accountId {
                        let direct = visible.last?.to.contains(where: { $0.caseInsensitiveCompare(account.email) == .orderedSame }) == true
                        Text(verbatim: (direct ? "To " : "Mailbox  ") + account.email + (account.sample ? " · " + account.shortName : "")).mailAddressLayout()
                            .font(.callout).foregroundStyle(MailColor.secondary)
                            #if os(macOS)
                            .lineLimit(2).truncationMode(.middle)
                            #else
                            .fixedSize(horizontal: false, vertical: true)
                            #endif
                            .padding(.top, 6)
                            .accessibilityLabel("Mailbox " + account.email)
                    }
                    ReaderFollowUps(row: row)
                    if row.hasDraft == true {
                        Button { model.openThreadDraft(row.id) } label: {
                            Label("Open draft", systemImage: "square.and.pencil")
                                .font(.body.weight(.medium))
                                .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                        .accessibilityIdentifier("reader.openDraft")
                        .disabled(!model.canOpenThreadDraft(row.id))
                    }
                    if model.summaryLoading {
                        ProgressView().controlSize(.small).padding(.top, 18)
                    }
                    if let result = model.summary {
                        SummaryView(result: result) { ref in
                            model.sourceID = ref
                            if ref != visible.last?.id {
                                history.earlierOpen = true
                                history.expanded.insert(ref)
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
                            history.earlierOpen.toggle()
                            #if os(iOS)
                            if !history.earlierOpen { history.expanded.removeAll() }
                            #endif
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: history.earlierOpen ? "chevron.down" : "chevron.right")
                                    .font(.caption.weight(.medium))
                                    .accessibilityHidden(true)
                                Text("\(count) earlier messages")
                                    .font(.callout.weight(.medium))
                                Spacer()
                            }
                            .foregroundStyle(MailColor.secondary).frame(minHeight: 38).touchTarget()
                            .contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        .accessibilityValue(history.earlierOpen ? "Expanded" : "Collapsed")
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
                    if visible.count > 1, !groupHistory || history.earlierOpen {
                        let olderRows = ForEach(visible.dropLast()) { message in
                            earlier(message, hit: row.searchMatch?.bodyHit(in: message, for: row.id),
                                    onward: jump(from: message, arrival: arrival, visible: visible, scroll: scroll))
                                .background(model.sourceID == message.id ? MailColor.selected : .clear)
                                .id(message.id)
                        }
                        if groupHistory {
                            LazyVStack(alignment: .leading, spacing: 0) { olderRows }
                        } else {
                            olderRows.padding(.top, 12)
                        }
                    }
                    if let latest = visible.last {
                        #if os(iOS)
                        if match == nil, groupHistory ? history.earlierOpen : visible.dropLast().contains(where: { history.expanded.contains($0.id) }) {
                            Text("Latest message")
                                .font(.callout.weight(.medium)).foregroundStyle(MailColor.secondary)
                                .accessibilityAddTraits(.isHeader).padding(.top, 12)
                        }
                        #endif
                        let back = jump(from: latest, arrival: arrival, visible: visible, scroll: scroll)
                        MessageCard(record: latest, latestInReader: true, reviewsLinks: true,
                                    loadTarget: model.messageLoad(for: latest),
                                    identifyLatest: match != nil && back == nil,
                                    searchHit: row.searchMatch?.bodyHit(in: latest, for: row.id), onward: back)
                            .padding(.top, visible.count > 1 ? 12 : 20)
                            .background(model.sourceID == latest.id ? MailColor.selected : .clear)
                            .id(latest.id)
                    }
                    #if os(macOS)
                    if !split && !model.hasNewMessage && (!showShortcuts || model.selecting || !model.marked.isEmpty) {
                        Rectangle().fill(MailColor.line).frame(height: 0.5).padding(.top, 16)
                        ReplyTools(row: row).padding(.top, 7)
                    } else if !split && !model.hasNewMessage && !delivered.isEmpty {
                        Button { MailCommand.reply.run(in: model) } label: {
                            let account = model.accounts.count > 1 ? MailAccount.inboxLabels(model.accounts)[row.accountId] : nil
                            Label(row.replyLabel + (account.map { " · " + $0 } ?? ""), systemImage: "arrowshape.turn.up.left")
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
                .padding(.top, stacked ? 3 : split ? 10 : 22).padding(.bottom, split ? 10 : 60)
                .frame(maxWidth: 640, alignment: .leading)
                .padding(.leading, columns?.subject ?? 24)
                .padding(.trailing, columns?.trailing ?? 24)
                .frame(maxWidth: .infinity, alignment: columns == nil ? .center : .leading)
                // Fit short conversations to their contents so Reply immediately follows
                // the message. A long conversation scrolls above the same fixed controls.
                .onGeometryChange(for: CGFloat.self) { proxy in
                    split ? ceil(proxy.size.height) : 0
                } action: { height in
                    guard height > 0, model.selection == arrival.key, model.selectionVersion == arrival.visit else { return }
                    measured = (arrival, height)
                }
                #else
                .padding(.top, 15).padding(.horizontal, 21).padding(.bottom, 32)
                .frame(maxWidth: 640, alignment: .leading)
                .frame(maxWidth: .infinity)
                #endif
            }
            #if os(macOS)
            .frame(maxHeight: split && measured?.page == arrival ? measured?.height : nil)
            #endif
            .id(arrival)
                .onChange(of: arrival, initial: true) { _, next in
                    guard history.arrive(next) else { return }
                    jumpFocus = nil
                    guard let target = next.latest ?? next.match else { return }
                    // Leave the subject visible for a short, two-message exchange.
                    guard next.latest != nil || model.messages.first(where: { $0.folder != "drafts" })?.id != target else { return }
                    Task { @MainActor in
                        await Task.yield()
                        guard model.selection == next.key, model.selectionVersion == next.visit,
                              history.current == next else { return }
                        if next.latest != nil {
                            guard model.messages.last(where: { $0.folder != "drafts" })?.id == target else { return }
                        } else {
                            guard history.expanded.contains(target), model.selectedRow?.searchMatch?.messageId == target else { return }
                        }
                        scroll.scrollTo(target, anchor: .top)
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
                let sender = Text(verbatim: message.sender).font(.callout.weight(.medium)).lineLimit(2)
                    .foregroundStyle(MailColor.read).multilineTextAlignment(.leading)
                let details = HStack(spacing: 5) {
                    if !message.attachments.isEmpty { Image(systemName: "paperclip").imageScale(.small) }
                    MessageTime(date: message.date)
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 5) { sender; Spacer(minLength: 0); details }
                    VStack(alignment: .leading, spacing: 3) { sender; details }
                }
                Text(verbatim: message.historyExcerpt).font(.subheadline).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 8)
            #endif
        }
        .foregroundStyle(MailColor.secondary).frame(minHeight: 35).touchTarget()
        .contentShape(Rectangle())
    }

    private func jump(from message: MailMessage, arrival: ReaderHistory.Arrival, visible: [MailMessage],
                      scroll: ScrollViewProxy) -> SearchJump? {
        guard let match = arrival.match, let latest = visible.last, latest.id != match,
              let index = visible.firstIndex(where: { $0.id == match }) else { return nil }
        let back = message.id == latest.id
        guard back ? history.comparingLatest : message.id == match else { return nil }
        let target = back ? visible[index] : latest
        return SearchJump(back: back, count: visible.count - index - 1, date: target.date,
                          position: .init(arrival: arrival, message: message.id),
                          request: $jumpFocus) {
            @MainActor func isCurrent() -> Bool {
                model.editor == nil && model.selection == arrival.key && model.selectionVersion == arrival.visit &&
                model.selectedRow?.searchMatch?.earlierMessage(in: model.messages, for: arrival.key) == match &&
                model.messages.last(where: { $0.folder != "drafts" })?.id == latest.id
            }
            guard isCurrent(), history.compare(arrival, latest: !back) else { return }
            Task { @MainActor in
                // Re-expand folded history and lay out the destination before scrolling.
                await Task.yield()
                guard isCurrent(), history.current == arrival, history.comparingLatest == !back,
                      !back || (history.earlierOpen && history.expanded.contains(match)) else { return }
                scroll.scrollTo(target.id, anchor: .top)
                jumpFocus = .init(arrival: arrival, message: target.id)
            }
        }
    }

    private func earlier(_ message: MailMessage, hit: NSRange?, onward: SearchJump?) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if history.expanded.contains(message.id) {
                MessageCard(record: message, reviewsLinks: true, loadTarget: model.messageLoad(for: message),
                            searchHit: hit, onward: onward, collapse: {
                    history.expanded.remove(message.id)
                }).padding(.vertical, 12)
            } else {
                Button { history.expanded.insert(message.id) } label: {
                    #if os(macOS)
                    if let columns {
                        HStack(alignment: .firstTextBaseline, spacing: 0) {
                            EnvelopeClock(message: message, columns: columns)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .medium)).frame(width: 26)
                            Text(verbatim: message.sender).lineLimit(1).font(.body.weight(.medium))
                                .frame(width: columns.readerSenderWidth, alignment: .leading)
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
                .padding(.leading, columns == nil ? -10 : 0)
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

#if os(iOS)
private struct ReaderFiling: View {
    @Environment(Workspace.self) private var model
    let row: MailRow

    var body: some View {
        HStack(spacing: 6) {
            ForEach([SwipeCommand.archive, .snooze]) { command in
                Button { command.run(row, in: model) } label: {
                    Label(command.title, systemImage: command.icon(row)).labelStyle(.iconOnly).touchTarget()
                }
                .accessibilityLabel(command.title).help(command.title)
            }
        }
        .font(.body).foregroundStyle(MailColor.read).buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
    }
}
#endif

struct ReaderControls: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    var includesFiling = true
    var besideList = false
    var body: some View {
        HStack(spacing: 6) {
            #if os(macOS)
            if includesFiling {
                tool("Archive", "archivebox", .archive)
                tool("Snooze", "clock", .snooze)
            }
            #endif
            if !besideList {
                tool(row.starred ? "Remove star" : "Star", row.starred ? "star.fill" : "star", .star)
            }
            Menu {
                #if os(macOS)
                if besideList {
                    Button(row.searchMatch?.earlier == true ? "Forward latest" : "Forward") { MailCommand.forward.run(in: model) }
                        .disabled(!MailCommand.forward.available(in: model))
                    Button(row.starred ? "Remove star" : "Star") { SwipeCommand.star.run(row, in: model) }
                    Divider()
                }
                #endif
                Button(row.unread ? "Mark as read" : "Mark as unread") { SwipeCommand.read.run(row, in: model) }
                Button("Move to Inbox") { model.perform(.restore, label: "Moved to Inbox", on: [row.id]) }
                Button("Move or label") { model.presentFiling(for: row.id) }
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
                Button("Summarize") { if model.selection == row.id { model.summarize() } }
                    .disabled(model.summaryLoading || model.messages.isEmpty || model.selection != row.id)
                Button("AI settings") { model.setupAccount = row.accountId; model.sheet = .ai }
                Divider()
                Button("Move to Trash", role: .destructive) { SwipeCommand.trash.run(row, in: model) }
            } label: { icon("ellipsis") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("More actions")
            .disabled(model.working || model.selection != row.id)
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
    var besideList = false

    private func directReplyOnly(_ message: MailMessage?, account: MailAccount?) -> Bool {
        guard let message, let account, message.folder != "sent",
              message.to.count == 1, message.cc.isEmpty, message.bcc?.isEmpty != false,
              message.to[0].caseInsensitiveCompare(account.email) == .orderedSame,
              message.from.contains("@"), account.email.contains("@") else { return false }
        return !([account.email] + account.aliases).contains {
            $0.caseInsensitiveCompare(message.from) == .orderedSame
        }
    }

    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var textSize

    private var replyTitle: String {
        row.searchMatch?.earlier == true ? "Reply to latest" : "Reply"
    }

    var body: some View {
        let account = model.accounts.first { $0.id == row.accountId }
        let latest = model.messages.last { $0.folder != "drafts" }
        let disabled = account == nil || model.engine == nil || latest == nil
            || model.working || model.selection != row.id || model.replyReview != nil
            || model.editor != nil || model.pendingEditor != nil
        let showAll = !directReplyOnly(latest, account: account)
        let reply = replyButton(account, showAll: showAll)
            .disabled(disabled).opacity(disabled ? 0.45 : 1)
        let others = HStack(spacing: 6) {
            if showAll {
                action(row.replyAllLabel, icon: "arrowshape.turn.up.left.2", id: "replyAll") { model.compose(.replyAll) }
            }
            action(row.forwardLabel, icon: "arrowshape.turn.up.right", id: "forward") { model.compose(.forward) }
        }
        .labelStyle(.iconOnly).font(.body)
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .disabled(disabled).opacity(disabled ? 0.45 : 1)
        Group {
            if textSize.isAccessibilitySize {
                VStack(spacing: 4) {
                    reply
                    HStack {
                        ReaderFiling(row: row)
                        Spacer()
                        others
                    }
                }
            } else {
                HStack(spacing: 6) {
                    ReaderFiling(row: row)
                    reply
                    others
                }
            }
        }
        .font(.callout.weight(.medium))
        .foregroundStyle(MailColor.read).buttonStyle(.plain)
    }

    private func replyButton(_ account: MailAccount?, showAll: Bool) -> some View {
        Button { model.compose(.reply) } label: {
            ViewThatFits(in: .horizontal) {
                if let account {
                    HStack(spacing: 6) {
                        Label(replyTitle, systemImage: "arrowshape.turn.up.left")
                            .labelStyle(.titleAndIcon).fontWeight(.semibold)
                        Text(verbatim: "· " + account.shortName).foregroundStyle(MailColor.secondary)
                    }.fixedSize(horizontal: true, vertical: false)
                }
                VStack(spacing: 2) {
                    Text(replyTitle).fontWeight(.semibold)
                        .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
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
        .accessibilityIdentifier("reply").accessibilityLabel(replyTitle)
        .accessibilityHint(row.hasDraft == true ? "A matching draft will reopen." : "")
        .accessibilityValue(account.map { $0.sample ? "\($0.shortName), \($0.email)" : $0.email } ?? "")
    }
    #else
    var body: some View {
        let accounts = model.accounts
        let account = accounts.first { $0.id == row.accountId }
        let label = accounts.count > 1 ? MailAccount.inboxLabels(accounts)[row.accountId] : nil
        let latest = model.messages.last { $0.folder != "drafts" }
        let showAll = !directReplyOnly(latest, account: account)
        let reply = action(row.replyLabel + (label.map { " · " + $0 } ?? ""),
                           icon: "arrowshape.turn.up.left", id: "reply", email: account?.email) {
            model.compose(.reply)
        }
        let others = Group {
            if showAll {
                action(row.replyAllLabel, icon: "arrowshape.turn.up.left.2", id: "replyAll", email: account?.email) {
                    model.compose(.replyAll)
                }
            }
            if !besideList {
                action(row.forwardLabel, icon: "arrowshape.turn.up.right", id: "forward", email: account?.email) {
                    model.compose(.forward)
                }
            }
        }
        let spacing: CGFloat = besideList ? 4 : 6
        let compact = HStack(spacing: spacing) {
            reply
            others.labelStyle(.iconOnly)
        }
        ViewThatFits(in: .horizontal) {
            if showAll || !besideList {
                HStack(spacing: spacing) {
                    reply
                    others.labelStyle(.titleAndIcon)
                }
            }
            compact
            compact.labelStyle(.iconOnly)
        }
        .font(.system(size: 13, weight: .medium))
        .foregroundStyle(.primary).buttonStyle(QuietButton())
        .disabled(model.working || model.selection != row.id || model.selecting || !MailCommand.reply.available(in: model))
    }

    #endif

    private func action(_ title: String, icon: String, id: String, email: String? = nil, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            #if os(macOS)
            HStack(spacing: 7) {
                Label(title, systemImage: icon).fixedSize()
                if besideList {
                    Text(id == "reply" ? "R" : "⇧R")
                        .font(.system(size: 11, weight: .regular))
                        .foregroundStyle(MailColor.secondary)
                        .accessibilityHidden(true)
                }
            }
            .frame(height: 32)
            .padding(.horizontal, besideList ? 12 : 9)
            .overlay {
                if besideList && id == "reply" {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .strokeBorder(MailColor.muted.opacity(0.38), lineWidth: 1)
                        .allowsHitTesting(false)
                }
            }
            .foregroundStyle(id == "reply" ? MailColor.ink : MailColor.read)
            .contentShape(Rectangle())
            #else
            Label(title, systemImage: icon)
                .fixedSize().frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            #endif
        }
        .accessibilityIdentifier(id).accessibilityLabel(title)
        #if os(macOS)
        .help(title + (email.map { " · " + $0 } ?? ""))
        .accessibilityValue(email ?? "")
        #endif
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

struct SearchJump: View {
    let back: Bool
    let count: Int
    let date: Date
    let position: ReaderHistory.Position
    @Binding var request: ReaderHistory.Position?
    let jump: () -> Void
    @FocusState private var focused: Bool
    @AccessibilityFocusState private var spoken: Bool

    var body: some View {
        Button(action: jump) {
            HStack(spacing: 4) {
                Text(back ? "Back to match" : "Go to latest")
                    #if os(iOS)
                    .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    #endif
                Image(systemName: back ? "arrow.up" : "arrow.down").imageScale(.small).accessibilityHidden(true)
            }
            .font(.footnote.weight(.medium).monospacedDigit())
            .foregroundStyle(MailColor.read)
            .padding(.horizontal, 5).frame(minHeight: 23)
            .touchTarget().contentShape(Rectangle())
        }
        #if os(macOS)
        .buttonStyle(QuietButton()).help(back ? "Back to the earlier match  ⌥⌘↑" : "Go to the latest message  ⌥⌘↓")
        .keyboardShortcut(back ? .upArrow : .downArrow, modifiers: [.option, .command])
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityLabel(Text(verbatim: (back ? "Back to earlier match, " : "Go to latest message, ") + date.formatted()))
        .accessibilityValue(back ? "" : count == 1 ? "1 newer message" : "\(count) newer messages")
        .accessibilityIdentifier(back ? "search.match" : "search.latest")
        .focused($focused)
        .accessibilityFocused($spoken)
        .task(id: request) {
            // Folded history can mount its link after the scroll request.
            // Consume the request here, once this button belongs to the view.
            guard !Task.isCancelled, request == position else { return }
            request = nil
            focused = true
            spoken = true
        }
    }
}

struct MessageCard: View {
    let record: MailMessage
    var showsAttachments = true
    var latestInReader = false
    var reviewsLinks = false
    var loadTarget: MessageLoad? = nil
    var identifyLatest = false
    var identifyEarlier = false
    var replyTarget = false
    private var positionLabel: String {
        if replyTarget && identifyEarlier { return "Replying to this message" }
        return identifyLatest ? "Latest" : "Earlier"
    }
    var searchHit: NSRange? = nil
    var onward: SearchJump? = nil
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
                        .frame(width: columns.readerSenderWidth, alignment: .leading)
                        .padding(.trailing, columns.afterSender)
                    Text(verbatim: record.from).mailAddressLayout().font(.callout)
                        .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                    Image(systemName: showDetails ? "info.circle.fill" : "info.circle")
                        .font(.system(size: 12)).padding(.leading, 6)
                }
                .foregroundStyle(MailColor.secondary).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("From \(record.sender), \(record.from)")
            .accessibilityAddTraits(.isHeader)
            .accessibilityHint(showDetails ? "Hide message details" : "Show message details")
            if identifyLatest || identifyEarlier {
                Text(verbatim: positionLabel).font(.callout.weight(.medium))
                    .foregroundStyle(identifyLatest ? MailColor.work : MailColor.read)
                    .fixedSize(horizontal: false, vertical: true)
                    .layoutPriority(1)
                    .padding(.leading, 12)
            }
        }
        .padding(.leading, columns.time - columns.subject)
    }
    #endif

    @ViewBuilder private var matchHeader: some View {
        if let onward {
            let title = Text(onward.back ? "Latest" : "Earlier match")
                .font(.footnote.weight(.medium)).foregroundStyle(MailColor.read)
                .accessibilityAddTraits(.isHeader)
            let inline = HStack(alignment: .firstTextBaseline, spacing: 10) {
                title
                Spacer(minLength: 0)
                onward
            }
            #if os(iOS)
            ViewThatFits(in: .horizontal) {
                inline
                VStack(alignment: .leading, spacing: 0) {
                    title
                    onward.padding(.leading, -5)
                }
            }
            #else
            inline
            #endif
        }
    }

    @ViewBuilder private var timing: some View {
        let time = MessageTime(date: record.date)
        if identifyLatest || identifyEarlier {
            let title = Text(verbatim: positionLabel).font(.footnote.weight(.medium)).foregroundStyle(MailColor.read)
            #if os(iOS)
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .firstTextBaseline, spacing: 6) { title; time }
                VStack(alignment: .leading, spacing: 2) { title; time }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            #else
            HStack(alignment: .firstTextBaseline, spacing: 6) { title; time }
            #endif
        } else {
            time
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

    private var senderTitle: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(verbatim: record.sender).font(.body.weight(.semibold))
                .foregroundStyle(MailColor.ink)
                #if os(macOS)
                .lineLimit(2).layoutPriority(1)
                #else
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                #endif
            #if os(macOS)
            if record.sender != record.from {
                Text(verbatim: record.from).mailAddressLayout().font(.callout)
                    .lineLimit(1).truncationMode(.middle)
            }
            #endif
            Image(systemName: showDetails ? "info.circle.fill" : "info.circle")
                .font(.subheadline)
        }
    }

    private func narrowHeader(inlineTime: Bool = true) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            #if os(macOS)
            foldMessage
            #endif
            Button { showDetails.toggle() } label: {
                VStack(alignment: .leading, spacing: 2) {
                    senderTitle
                    #if os(iOS)
                    if !showDetails, !record.from.isEmpty, record.sender != record.from {
                        Text(verbatim: record.from).mailAddressLayout()
                            .font(.footnote).multilineTextAlignment(.leading)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    #endif
                }
                .foregroundStyle(MailColor.secondary).touchTarget().contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("From \(record.sender), \(record.from)")
            .accessibilityAddTraits(.isHeader)
            .accessibilityHint(showDetails ? "Hide message details" : "Show message details")
            #if os(iOS)
            .contextMenu {
                if !record.from.isEmpty {
                    Button("Copy address", systemImage: "doc.on.doc") {
                        UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: record.from]],
                                                       options: [.localOnly: true])
                    }
                }
            }
            #endif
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
            VStack(alignment: .leading, spacing: 4) {
                matchHeader
                if let columns { wideHeader(columns) } else { narrowHeader() }
            }
            #else
            VStack(alignment: .leading, spacing: 0) {
                matchHeader
                ViewThatFits(in: .horizontal) {
                    narrowHeader()
                    VStack(alignment: .leading, spacing: 0) {
                        narrowHeader(inlineTime: false)
                        timing
                    }
                }
            }
            #endif
            if showDetails {
                VStack(alignment: .leading, spacing: 6) {
                    Text("From  \(record.from)").mailAddressLayout()
                    Text("To  \(record.to.joined(separator: ", "))").mailAddressLayout()
                    if !record.cc.isEmpty { Text("Cc  \(record.cc.joined(separator: ", "))").mailAddressLayout() }
                    Text(record.date.formatted(date: .complete, time: .shortened))
                }.font(.callout).foregroundStyle(MailColor.secondary).textSelection(.enabled)
            }
            if record.labels.contains("spoke:body-unavailable") {
                if let loadTarget {
                    MessageLoadControl(target: loadTarget, hasText: !record.body.isEmpty)
                } else {
                    Text(record.body.isEmpty ? "Message body unavailable." : "Partial message.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                }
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
            let destinations = reviewsLinks ? LinkDestination.all(in: record) : []
            Group {
                if destinations.isEmpty {
                    MessageText(bodyText: record.body, runs: record.bodyRuns ?? [], searchHit: searchHit)
                        .foregroundStyle(MailColor.ink).textSelection(.enabled).lineSpacing(3)
                } else {
                    LinkedMessageText(record: record, destinations: destinations, searchHit: searchHit)
                }
            }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                #if SPOKE_BENCHMARK
                .background {
                    if latestInReader, !record.body.isEmpty, !record.labels.contains("spoke:body-unavailable") {
                        BenchmarkMarker(.message(MailKey(accountId: record.accountId, threadId: record.threadId)))
                    }
                }
                #endif
            if !destinations.isEmpty { MessageLinks(record: record, destinations: destinations) }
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

private struct MessageLoadControl: View {
    @Environment(Workspace.self) private var model
    let target: MessageLoad
    let hasText: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let issue = model.messageLoadIssue, issue.target == target {
                Text(verbatim: issue.text).foregroundStyle(MailColor.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else if hasText {
                Text("Partial message.").foregroundStyle(MailColor.secondary)
            }
            Button { model.loadMessage(target) } label: {
                HStack(spacing: 8) {
                    if model.loadingMessage == target {
                        ProgressView().controlSize(.small).accessibilityHidden(true)
                        Text("Loading message…").foregroundStyle(MailColor.secondary)
                    } else {
                        Text("Load message").fontWeight(.medium).foregroundStyle(ComposerStyle.accent)
                    }
                }.touchTarget().contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(model.loadingMessage != nil)
            .accessibilityIdentifier("reader.loadMessage." + target.messageId)
        }.font(.callout)
    }
}

struct MessageAttachments: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    var focusRequest: UInt = 0
    #if os(macOS)
    private enum FileAction: Hashable {
        case preview(Int), save(Int), unavailable
    }
    @FocusState private var fileFocus: FileAction?
    @AccessibilityFocusState private var spokenFile: FileAction?
    #endif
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
        #if os(macOS)
        .task(id: focusRequest) {
            guard focusRequest != 0 else { return }
            await Task.yield()
            guard !Task.isCancelled else { return }
            let target: FileAction
            if let index = record.attachments.indices.first(where: { record.file(at: $0) != nil }) {
                target = record.file(at: index)?.canPreviewText == true ? .preview(index) : .save(index)
            } else {
                target = .unavailable
            }
            fileFocus = target
            spokenFile = target
        }
        #endif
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
            let label = Text(verbatim: metadata.name).multilineTextAlignment(.leading)
                .lineLimit(2).truncationMode(.middle).foregroundStyle(MailColor.read)
            #if os(iOS)
            let details = textSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                : AnyLayout(HStackLayout(spacing: 9))
            details {
                VStack(alignment: .leading, spacing: 2) {
                    label
                    if let file {
                        Text(file.displaySize).font(.caption).foregroundStyle(MailColor.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                if canPreview {
                    Text("Preview").fontWeight(.semibold).foregroundStyle(MailColor.ink)
                        .fixedSize(horizontal: !textSize.isAccessibilitySize, vertical: true)
                }
            }
            #else
            label
            if let file {
                Text(file.displaySize).font(.caption).foregroundStyle(MailColor.secondary).fixedSize()
            }
            #endif
        }
        .touchTarget().contentShape(Rectangle())
        return layout {
            if canPreview {
                Button { open(index, previewing: true) } label: { name }
                    .accessibilityLabel(Text(verbatim: "Preview " + metadata.name))
                    .accessibilityIdentifier("previewAttachment.\(index)")
                    .accessibilityValue(Text(verbatim: file?.displaySize ?? ""))
                    .help("Preview attachment")
                    #if os(macOS)
                    .focused($fileFocus, equals: .preview(index))
                    .accessibilityFocused($spokenFile, equals: .preview(index))
                    #endif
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
                #if os(macOS)
                .focused($fileFocus, equals: .save(index))
                .accessibilityFocused($spokenFile, equals: .save(index))
                #endif
            } else {
                let label = Text("Unavailable").foregroundStyle(MailColor.secondary).fixedSize()
                #if os(macOS)
                if index == 0 {
                    label.focusable()
                        .accessibilityLabel(Text(verbatim: metadata.name + " unavailable"))
                        .focused($fileFocus, equals: .unavailable)
                        .accessibilityFocused($spokenFile, equals: .unavailable)
                } else {
                    label
                }
                #else
                label
                #endif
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
