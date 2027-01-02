import Observation
import SwiftUI
import UniformTypeIdentifiers

// The split view can keep its reader when two searches open the same
// conversation. Track the actual hit and each visit, including a return to
// the same result after a different selection.
@MainActor
@Observable
final class ReaderHistory {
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
    // A visit token guards deferred scrolls. Updating it on a normal open
    // should not redraw a thread whose messages are already folded.
    @ObservationIgnored private(set) var current: Arrival?
    @ObservationIgnored private var pendingScroll: Task<Void, Never>?
    private var requested: Arrival?
    private(set) var comparingLatest = false

    // A search jump only changes the reading position. Replies still address
    // the latest message, even after the reader returns to a folded hit.
    func compare(_ arrival: Arrival, latest: Bool) -> Bool {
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
    func readLatest(in model: Workspace) {
        guard model.hasNewMessage, let key = model.selection else { return }
        model.revealLatest()
        guard let last = model.messages.last(where: { $0.folder != "drafts" }),
              last.accountId == key.accountId, last.threadId == key.threadId else { return }
        model.allowVisibleImages(in: model.imageScope(for: key))
        requested = Arrival(key: key, visit: model.selectionVersion, latest: last.id)
    }

    // The scroll proxy belongs to one visit. A new destination, a new
    // conversation or leaving the reader retires any jump still awaiting layout.
    func cancelScroll(for arrival: Arrival) {
        guard arrival == current else { return }
        pendingScroll?.cancel()
        pendingScroll = nil
    }

    private func isCurrent(_ arrival: Arrival, in model: Workspace) -> Bool {
        current == arrival && model.selection == arrival.key && model.selectionVersion == arrival.visit
    }

    @discardableResult
    func afterLayout(_ arrival: Arrival, in model: Workspace, initial: Bool = false,
                     _ scroll: @escaping @MainActor () -> Void) -> Task<Void, Never>? {
        // A split reader can mount before its parent sets showsSplitReader.
        // Placing the initial hit doesn't change focus, even behind a reply.
        guard isCurrent(arrival, in: model), initial || (model.readerVisible && model.editor == nil) else { return nil }
        pendingScroll?.cancel()
        pendingScroll = Task { @MainActor in
            await Task.yield()
            guard !Task.isCancelled else { return }
            pendingScroll = nil
            guard isCurrent(arrival, in: model), model.readerVisible, initial || model.editor == nil else { return }
            scroll()
        }
        return pendingScroll
    }

    @discardableResult
    func showSource(_ id: String, of summary: MailProposal, for arrival: Arrival, in model: Workspace,
                    scroll: @escaping @MainActor () -> Void) -> Task<Void, Never>? {
        func source() -> MailMessage? {
            model.messages.first {
                $0.id == id && $0.accountId == arrival.key.accountId && $0.threadId == arrival.key.threadId && $0.folder != "drafts"
            }
        }
        guard isCurrent(arrival, in: model), model.readerVisible, model.editor == nil, model.summary == summary,
              summary.sourceIds.contains(id), let revision = source()?.revision else { return nil }
        model.sourceID = id
        if model.messages.last(where: { $0.folder != "drafts" })?.id != id {
            earlierOpen = true
            expanded.insert(id)
        }
        return afterLayout(arrival, in: model) { [self] in
            guard model.sourceID == id, model.summary == summary, source()?.revision == revision,
                  model.messages.last(where: { $0.folder != "drafts" })?.id == id || (earlierOpen && expanded.contains(id)) else { return }
            scroll()
        }
    }

    func arrive(_ next: Arrival) -> Bool {
        guard current != next else { return false }
        if let current { cancelScroll(for: current) }
        current = next
        if comparingLatest { comparingLatest = false }
        if let requested, requested != next { self.requested = nil }
        let showEarlier = next.match != nil
        if earlierOpen != showEarlier { earlierOpen = showEarlier }
        let opened: Set<String> = next.match.map { [$0] } ?? []
        if expanded != opened { expanded = opened }
        return true
    }
}

private struct ReceivingMailbox: View {
    let account: MailAccount

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            Image(systemName: "tray").font(.caption)
            Text(verbatim: account.email + (account.sample ? " · " + account.shortName : ""))
                .mailAddressLayout()
        }
        .font(.callout).foregroundStyle(MailColor.secondary)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Mailbox " + account.email)
    }
}

#if os(macOS)
struct ConversationHeading: View {
    let subject: String
    let account: MailAccount?
    let message: MailMessage?
    var compact = false

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(verbatim: subject.isEmpty ? "(No subject)" : subject)
                .font(.system(size: compact ? 19 : ConversationPage.subjectSize, weight: .semibold))
                .foregroundStyle(MailColor.ink)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if let account, message == nil || account.id == message?.accountId {
                ReceivingMailbox(account: account)
                    .lineLimit(2).truncationMode(.middle)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
#endif

#if os(macOS)
/// Keep the same scroll view when a reply opens. Measure outside the
/// paging inset so the control cannot make itself necessary.
private struct ThreadFrame: ViewModifier {
    let height: CGFloat?
    let replying: Bool
    let scroll: ScrollViewProxy
    @Binding var nextPage: CGFloat?
    let replyTarget: String?
    @State private var fit: ReplyScroll.Fit?

    func body(content: Content) -> some View {
        // Position from the last complete measurement. Clearing the target
        // during reflow would jump back to the sender after opening history.
        let initialMessage = fit.flatMap {
            replying && $0.overflows && $0.viewport < 240 ? replyTarget : nil
        }
        let overflow = replying && fit?.needsPaging(for: height) == true
        content
            .overlay(alignment: .bottom) {
                if overflow, nextPage != nil { ReplyPageButton.fade }
            }
            .padding(.bottom, overflow ? ReplyPageButton.height : 0)
            .frame(maxHeight: height)
            .onGeometryChange(for: ReplyScroll.Fit?.self) { area in
                guard replying, let height else { return nil }
                return ReplyScroll.Fit(content: height, viewport: area.size.height)
            } action: { fit = $0 }
            .overlay(alignment: .bottomTrailing) {
                if overflow, let nextPage {
                    ReplyPageButton(scroll: scroll, next: nextPage, inset: ConversationPage.inset)
                }
            }
            // Start at the sender in short windows. A full-size view inside the
            // overlay would center the button over the message instead of below it.
            .task(id: initialMessage) {
                guard let initialMessage else { return }
                await Task.yield()
                guard !Task.isCancelled else { return }
                scroll.scrollTo(initialMessage, anchor: .top)
            }
    }
}
#endif

struct ReadingPane: View {
    @State private var history = ReaderHistory()
    @State private var jumpFocus: ReaderHistory.Position?

    @Environment(Workspace.self) private var model
    #if os(macOS)
    var stacked = false
    private struct ThreadSize: Equatable {
        let page: ReaderHistory.Arrival
        let height: CGFloat
        let pinned: Bool
    }
    private struct ThreadGeometry: Equatable {
        let size: ThreadSize
        let nextPage: CGFloat?
    }
    @State private var measured: ThreadSize?
    // Only the paging control needs the new destination on each scroll.
    @State private var nextPage: CGFloat?
    @AppStorage("readerBesideList") private var split = false
    #else
    @Environment(\.dynamicTypeSize) private var typeSize

    // A stacked reply bar can otherwise consume the entire reading area.
    private var scrollReplyTools: Bool { typeSize.isAccessibilitySize }
    #endif

    var body: some View {
        #if os(macOS)
        GeometryReader { area in
            contents(height: area.size.height)
        }
        #else
        contents(height: 0)
        #endif
    }

    private func contents(height paneHeight: CGFloat) -> some View {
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
                        .disabled(model.editor != nil)
                    }
                    #endif
                    conversation(row)
                        #if os(macOS)
                        .frame(maxHeight: model.readerEditor?.expandedReply == true ? 0 : nil)
                        .clipped()
                        .accessibilityHidden(model.readerEditor?.expandedReply == true)
                        .layoutPriority(model.readerEditor == nil ? 0 : 1)
                        #endif
                    if model.hasNewMessage && model.editor == nil {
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
                    if let session = model.readerEditor, let thread = session.replyThread {
                        let ready = measured?.page.key == row.id && measured?.page.visit == model.selectionVersion
                        ConversationReply(session: session, thread: thread, besideList: split,
                                          inReader: max(0, paneHeight - (stacked ? 34 : 0)),
                                          originalHeight: ready && measured?.pinned == true ? measured?.height : nil)
                            .id(session.id)
                            .layoutPriority(2)
                    } else if split && !model.hasNewMessage {
                        let ready = measured?.page.key == row.id && measured?.page.visit == model.selectionVersion && !model.messages.isEmpty
                        ReplyTools(row: row, besideList: true)
                            .opacity(ready ? 1 : 0)
                            .disabled(!ready)
                            .accessibilityHidden(!ready)
                            .frame(maxWidth: 640, alignment: .leading)
                            .padding(.horizontal, 24).padding(.vertical, 9)
                            .frame(maxWidth: .infinity)
                    }
                    if split || model.readerEditor != nil { Spacer(minLength: 0) }
                    #else
                    if !model.hasNewMessage && !scrollReplyTools {
                        ReplyTools(row: row).padding(.horizontal, 14).padding(.vertical, 8)
                            .frame(maxWidth: 640)
                            .frame(maxWidth: .infinity)
                            .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                    }
                    #endif
                }
            } else if !model.rows.isEmpty {
                Text("Select a conversation").foregroundStyle(MailColor.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
    }

    private func isReplyTarget(_ message: MailMessage) -> Bool {
        #if os(macOS)
        model.readerEditor?.replyTarget?.matches(message) == true
        #else
        false
        #endif
    }

    private func conversation(_ row: MailRow) -> some View {
        #if os(macOS)
        let replying = model.readerEditor != nil
        let fitsContent = split || replying
        let pinned = model.readerEditor?.replyTarget != nil
        #endif
        let match = row.searchMatch?.earlierMessage(in: model.messages, for: row.id)
        let arrival = history.destination(row.id, visit: model.selectionVersion, match: match)
        #if os(macOS)
        let current = fitsContent && measured?.page == arrival && measured?.pinned == pinned ? measured : nil
        let replyTarget: String? = {
            guard pinned, current != nil,
                  model.readerEditor?.expandedReply == false, arrival.match == nil,
                  let latest = model.messages.last(where: { $0.folder != "drafts" }),
                  isReplyTarget(latest) else { return nil }
            return latest.id
        }()
        #endif
        return ScrollViewReader { scroll in
            ScrollView {
                // A folded thread contains just a few views. Only the history
                // needs lazy layout when someone unfolds a long exchange.
                VStack(alignment: .leading, spacing: 0) {
                    let delivered = model.messages.filter { $0.folder != "drafts" }
                    let visible = delivered.isEmpty ? model.messages : delivered
                    #if os(macOS)
                    ConversationHeading(subject: row.subject,
                                        account: model.currentAccount.flatMap { $0.id == row.accountId ? $0 : nil },
                                        message: visible.last, compact: stacked)
                    #else
                    let subject = Text(verbatim: row.subject.isEmpty ? "(No subject)" : row.subject)
                        .font(.title2.weight(.semibold))
                        .foregroundStyle(MailColor.ink)
                        .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.isHeader)
                    if model.mobileThread {
                        HStack(alignment: .top, spacing: 8) {
                            subject
                            ContactButton().padding(.vertical, -8).padding(.trailing, -10)
                        }
                    } else {
                        subject
                    }
                    if let account = model.currentAccount, account.id == row.accountId {
                        ReceivingMailbox(account: account)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 6)
                    }
                    #endif
                    if !delivered.isEmpty { PendingReply(key: row.id) }
                    ReaderFollowUps(row: row)
                    if row.hasDraft == true && model.editor == nil {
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
                            history.showSource(ref, of: result, for: arrival, in: model) {
                                scroll.scrollTo(ref, anchor: .top)
                            }
                        }.padding(.top, 22)
                    }
                    if let issue = model.threadFailure {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(issue).foregroundStyle(MailColor.secondary)
                            Button("Try again") { model.retryThread(row.id) }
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
                                    replyTarget: isReplyTarget(latest),
                                    searchHit: row.searchMatch?.bodyHit(in: latest, for: row.id), onward: back)
                            .padding(.top, visible.count > 1 ? 12 : 17)
                            .background(model.sourceID == latest.id ? MailColor.selected : .clear)
                            .id(latest.id)
                    }
                    #if os(macOS)
                    if !split && !model.hasNewMessage && model.readerEditor == nil {
                        ReplyTools(row: row).padding(.top, 24)
                    }
                    #else
                    if !model.hasNewMessage && scrollReplyTools {
                        ReplyTools(row: row).padding(.top, 24)
                    }
                    #endif
                }
                #if os(macOS)
                .padding(.top, stacked ? 3 : split ? 10 : ConversationPage.top).padding(.bottom, fitsContent ? 10 : 60)
                .frame(maxWidth: split ? 640 : ConversationPage.textWidth, alignment: .leading)
                .padding(.horizontal, split ? 24 : ConversationPage.inset + ConversationPage.margin)
                .frame(maxWidth: .infinity)
                .id("reply.content")
                // Publish the page and height from one layout pass. Pinning a
                // reply moves attachments into the header and changes both.
                .onGeometryChange(for: ThreadGeometry?.self) { proxy in
                    guard fitsContent else { return nil }
                    let viewport = replying && pinned ? proxy.bounds(of: .scrollView) : nil
                    let next = viewport.flatMap { ReplyScroll.next(height: proxy.size.height, viewport: $0, padding: 10) }
                    let size = ThreadSize(page: arrival, height: ceil(proxy.size.height), pinned: pinned)
                    return ThreadGeometry(size: size, nextPage: next)
                } action: { geometry in
                    guard let size = geometry?.size, size.height > 0, model.selection == size.page.key,
                          model.selectionVersion == size.page.visit else { return }
                    if measured != size { measured = size }
                    nextPage = geometry?.nextPage
                }
                #else
                .padding(.top, 15).padding(.horizontal, 21).padding(.bottom, 32)
                .frame(maxWidth: 640, alignment: .leading)
                .frame(maxWidth: .infinity)
                .background { ReaderDoneSwipe(actions: ReaderActions(row, in: model)) }
                #endif
            }
            #if os(macOS)
            .modifier(ThreadFrame(height: current?.height, replying: replying && pinned, scroll: scroll,
                                  nextPage: $nextPage, replyTarget: replyTarget))
            #else
            .accessibilityIdentifier("reader.conversation")
            #endif
            .id(arrival)
                .onDisappear { history.cancelScroll(for: arrival) }
                .onChange(of: arrival, initial: true) { _, next in
                    guard history.arrive(next) else { return }
                    if jumpFocus != nil { jumpFocus = nil }
                    guard let target = next.latest ?? next.match else { return }
                    // Leave the subject visible for a short, two-message exchange.
                    guard next.latest != nil || model.messages.first(where: { $0.folder != "drafts" })?.id != target else { return }
                    history.afterLayout(next, in: model, initial: true) {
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
            history.afterLayout(arrival, in: model) {
                guard isCurrent(), history.comparingLatest == !back,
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
                    narrowHistory(message)
                }
                #if os(macOS)
                .buttonStyle(QuietButton()).padding(.leading, -10)
                .desktopIdentifier("history.open." + message.id)
                #else
                .buttonStyle(.plain)
                #endif
                .accessibilityLabel("Expand message from " + message.sender)
                .accessibilityValue(message.historyDescription)
                .accessibilityIdentifier("history." + message.id)
            }
            Rectangle().fill(MailColor.line).frame(height: 0.5)
        }
    }
}


private struct PendingReply: View {
    @Environment(Workspace.self) private var model
    @State private var cancelling = false
    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var typeSize
    @AppStorage("compactList") private var hidePreviews = false
    @AppStorage("previewLines") private var previewLines = 1
    private var showsAddresses: Bool { !hidePreviews && previewLines > 0 }
    #else
    private let showsAddresses = true
    #endif
    let key: MailKey

    var body: some View {
        let replies = model.pendingReplies(to: key)
        if let first = replies.first, model.editor == nil {
            #if os(iOS)
            let layout = AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            let actions = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0))
                : AnyLayout(HStackLayout(spacing: 12))
            #else
            let layout = AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
            let actions = AnyLayout(VStackLayout(alignment: .trailing, spacing: 0))
            #endif
            layout {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Image(systemName: first.waitingForSignIn ? "person.crop.circle.badge.exclamationmark" : "clock")
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        if replies.count == 1 {
                            TimelineView(.periodic(from: .now, by: 60)) { context in
                                Text(first.queuedLabel(at: context.date, reply: true))
                            }
                            if showsAddresses {
                                if let recipient = first.recipientLine {
                                    Text(verbatim: recipient).mailAddressLayout()
                                        .lineLimit(1).truncationMode(.middle)
                                        .help(Text(verbatim: recipient))
                                }
                                if let sender = first.senderLine {
                                    Text(verbatim: sender).mailAddressLayout()
                                        .foregroundStyle(MailColor.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                        .accessibilityIdentifier("reader.queuedSender")
                                }
                            }
                            if first.doneAfterSend == true {
                                Text("Moves to Done after sending").foregroundStyle(MailColor.secondary)
                            }
                        } else {
                            Text("\(replies.count) replies in Outbox")
                            if first.waitingForSignIn { Text("Sign in again to send") }
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
                #if os(macOS)
                Spacer(minLength: 0)
                #endif
                actions {
                    let single = replies.count == 1
                    Button { model.showReplyOutbox(key, changing: single ? first : nil) } label: {
                        HStack(spacing: 5) {
                            Text(single ? "Change time" : "Outbox")
                            if !single {
                                Image(systemName: "chevron.right").font(.caption2.weight(.semibold))
                            }
                        }
                        .padding(.horizontal, 6).frame(minHeight: 26).contentShape(Rectangle()).touchTarget()
                    }
                    #if os(macOS)
                    .foregroundStyle(MailColor.ink)
                    #endif
                    .accessibilityIdentifier("reader.pendingReplies")
                    .help(single ? "Change the send time in Outbox" : "Manage pending replies in Outbox")
                    if replies.count == 1 {
                        Button {
                            guard !cancelling else { return }
                            cancelling = true
                            model.editOutbox {
                                defer { cancelling = false }
                                try await model.restore(first, from: key)
                            }
                        } label: {
                            Text("Cancel and edit").padding(.horizontal, 6).frame(minHeight: 26)
                                .contentShape(Rectangle()).touchTarget()
                        }
                        .disabled(model.selecting || model.working)
                        .help("Return to Drafts and edit this reply")
                        .accessibilityHint("Returns the reply to Drafts and opens it for editing")
                        .accessibilityIdentifier("reader.cancelSend")
                    }
                }
                .fontWeight(.medium)
                .disabled(cancelling)
                #if os(macOS)
                .buttonStyle(QuietButton()).fixedSize(horizontal: true, vertical: false)
                #else
                .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                #endif
            }
            .font(.callout).foregroundStyle(MailColor.read)
            .padding(.vertical, 5)
            #if os(macOS)
            .padding(.top, 6)
            #endif
        }
    }
}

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

// A menu can outlive its presenting view. Bind its actions to one visit,
// including when returning to the same conversation after closing the reader.
@MainActor
struct ReaderActions {
    private let model: Workspace
    private let visit: UInt64
    private let key: MailKey
    private let source: ComposeSource?
    #if os(iOS)
    private let target: MailRow.ActionTarget
    #endif
    private let starred: Bool
    private let unread: Bool

    init(_ row: MailRow, in model: Workspace) {
        self.model = model
        visit = model.readerVisitID
        key = row.id
        source = model.composeSource
        #if os(iOS)
        target = row.actionTarget
        #endif
        starred = row.starred
        unread = row.unread
    }

    var enabled: Bool {
        model.readerVisible && model.readerVisitID == visit && model.selectedRow?.id == key
            && !model.working && model.engine != nil && model.sheet == nil
            && model.editor == nil && model.pendingEditor == nil && model.replyReview == nil
    }

    #if os(iOS)
    // A gesture or menu can span a refresh within the same reader visit.
    var canMarkDone: Bool {
        enabled && target.inInbox && model.selectedRow?.actionTarget == target
            && model.canFileConversations && source != nil && source == model.composeSource
            && model.threadFailure == nil && target.count <= model.messages.lazy.filter { !$0.isUnsent }.count
    }
    #endif

    func run(_ command: SwipeCommand) {
        guard enabled, let current = model.selectedRow else { return }
        #if os(iOS)
        if command == .archive && !canMarkDone { return }
        #endif
        // Keep the intent of the displayed label if a refresh changed a flag.
        if command == .star && current.starred != starred { return }
        if command == .read && (current.unread != unread || unread && model.hasNewMessage) { return }
        command.run(current, in: model, fromReader: true)
    }

    func compose(_ command: MailCommand) {
        guard enabled, let source, source == model.composeSource else { return }
        command.run(in: model)
    }

    func classify(_ category: String?) {
        guard enabled else { return }
        model.classify(category, key: key)
    }
}

#if os(iOS)
private struct ReaderFiling: View {
    @Environment(Workspace.self) private var model
    let row: MailRow

    var body: some View {
        let actions = ReaderActions(row, in: model)
        HStack(spacing: 6) {
            if !row.isInInbox { ReaderDoneButton(row: row, actions: actions) }
            Button { actions.run(.snooze) } label: {
                Label("Snooze", systemImage: "clock").labelStyle(.iconOnly).touchTarget()
            }
            .accessibilityLabel("Snooze").help("Snooze")
        }
        .disabled(!actions.enabled)
        .font(.body).foregroundStyle(MailColor.read).buttonStyle(.plain)
    }
}
#endif

private struct ReaderDoneButton: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    let actions: ReaderActions

    var body: some View {
        if let command = SwipeCommand.filing(row, in: model) {
            Button { actions.run(command) } label: {
                Label(command.title, systemImage: command.icon(row))
                    .labelStyle(.titleAndIcon)
                    .fixedSize(horizontal: false, vertical: true)
                    #if os(macOS)
                    .font(.system(size: 13, weight: .medium))
                    .padding(.horizontal, 9).frame(minHeight: 28)
                    #else
                    .padding(.horizontal, 8).frame(minHeight: 44)
                    #endif
                    .contentShape(Rectangle())
            }
            #if os(macOS)
            .buttonStyle(QuietButton()).help(command == .archive ? "Done (Archive)  E" : command.title)
            #else
            .buttonStyle(.plain).help(command.title)
            #endif
            .accessibilityIdentifier(command == .archive ? "reader.done" : "reader.moveToInbox")
            .accessibilityHint(command == .archive ? "Removes this conversation from Inbox. Undo is available." : "")
            .disabled(!command.available(row, in: model))
        }
    }
}

struct ReaderControls: View {
    @Environment(Workspace.self) private var model
    let row: MailRow
    var besideList = false
    var body: some View {
        let actions = ReaderActions(row, in: model)
        HStack(spacing: 6) {
            #if os(macOS)
            ReaderDoneButton(row: row, actions: actions)
            Button { if actions.enabled { model.presentFiling(for: row.id) } } label: {
                ViewThatFits(in: .horizontal) {
                    Label("Move", systemImage: "folder")
                        .labelStyle(.titleAndIcon).font(.system(size: 13, weight: .medium))
                        .padding(.horizontal, 8).frame(minHeight: 28).fixedSize()
                    icon("folder")
                }.contentShape(Rectangle())
            }
            .buttonStyle(QuietButton()).help("Move or label  V / L")
            .accessibilityLabel("Move or label").accessibilityIdentifier("reader.file")
            tool("Snooze", "clock") { actions.run(.snooze) }
            #endif
            if !besideList {
                tool(row.starred ? "Remove star" : "Star", row.starred ? "star.fill" : "star") { actions.run(.star) }
            }
            Menu {
                #if os(macOS)
                if besideList {
                    Button(row.starred ? "Remove star" : "Star") { actions.run(.star) }
                    Divider()
                }
                #else
                if row.isInInbox {
                    Button("Done") { actions.run(.archive) }
                        .accessibilityIdentifier("reader.done")
                        .disabled(!actions.canMarkDone)
                }
                #endif
                Button(row.unread ? "Mark as read" : "Mark as unread") { actions.run(.read) }
                if !row.isInInbox && SwipeCommand.filing(row, in: model) == nil {
                    Button("Move to Inbox") { actions.run(.moveToInbox) }
                        .disabled(!SwipeCommand.moveToInbox.available(row, in: model))
                }
                #if os(iOS)
                Button("Move or label") { if actions.enabled { model.presentFiling(for: row.id) } }
                #endif
                Button("Auto-labels and cleanup…") {
                    guard actions.enabled, let current = model.selectedRow,
                          let snapshot = LabelContext(row: current, accounts: model.accounts, messages: model.messages) else { return }
                    model.labelContext = snapshot
                    model.sheet = .autoLabels
                }.disabled(model.messages.isEmpty || model.selection != row.id)
                Menu("Group · " + (MailView(rawValue: row.category)?.title ?? "Other")) {
                    Text(verbatim: row.reason)
                    Divider()
                    ForEach([MailView.important, .needsReply, .waiting, .newsletters]) { item in
                        Button(item.title) { actions.classify(item.rawValue) }
                    }
                    Button("Other") { actions.classify("other") }
                    Button("Use automatic group") { actions.classify(nil) }
                }
                Divider()
                if model.selection == row.id, let text = MailMessage.textForSharing(in: model.messages, key: row.id) {
                    ShareLink(item: text, preview: SharePreview("Message text")) {
                        Label("Share latest message", systemImage: "square.and.arrow.up")
                    }
                }
                Button("Summarize") { if actions.enabled && !model.summaryLoading { model.summarize() } }
                    .disabled(model.summaryLoading || model.hasNewMessage || model.messages.isEmpty || model.selection != row.id)
                Button("AI settings") {
                    guard actions.enabled else { return }
                    model.setupAccount = row.accountId
                    model.sheet = .ai
                }
                Divider()
                Button("Move to Trash", role: .destructive) { actions.run(.trash) }
            } label: { icon("ellipsis") }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel("More actions")
            #if os(iOS)
            .accessibilityIdentifier("reader.more")
            .accessibilityActions {
                if actions.canMarkDone {
                    Button("Done") { actions.run(.archive) }
                }
            }
            #endif
        }
        .disabled(!actions.enabled)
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
    private func tool(_ name: String, _ symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) { icon(symbol) }
            #if os(macOS)
            .buttonStyle(QuietButton())
            #else
            .buttonStyle(.plain)
            #endif
            .accessibilityLabel(name).help(name)
    }
}

// This only controls which actions are visible. The composer still resolves
// recipients and saved drafts through the core's existing reply flow.
struct ReaderActionContext {
    let latest: MailMessage
    let showsReplyAll: Bool

    init?(key: MailKey, messages: [MailMessage], account: MailAccount?) {
        guard let account, account.id == key.accountId,
              let latest = messages.last(where: { $0.folder != "drafts" }),
              latest.accountId == key.accountId, latest.threadId == key.threadId else { return nil }
        self.latest = latest
        if let eligible = latest.canReplyAll {
            showsReplyAll = eligible
            return
        }
        func address(_ value: String) -> String {
            value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        }
        let own = Set(([account.email] + account.aliases).map(address))
        let sender = address(latest.from)
        let authored = latest.folder == "sent" || own.contains(sender)
        let reply = authored ? Set(latest.to.map(address)).subtracting(own) : Set([sender])
        // Bcc is deliberately absent: Reply all must never reveal hidden recipients.
        showsReplyAll = (latest.to + latest.cc).map(address).contains {
            $0.contains("@") && !own.contains($0) && !reply.contains($0)
        }
    }
}

#if os(iOS)
/// Keep the same buttons and menus as the reader changes width. When a line
/// breaks, put Reply first and keep Reply all and Forward together if they fit.
struct ReplyActionLayout: Layout {
    func makeCache(subviews: Subviews) -> [CGSize] {
        subviews.map { $0.sizeThatFits(.unspecified) }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) -> CGSize {
        let frames = frames(width: proposal.width, subviews: subviews, ideal: cache)
        return CGSize(width: frames.map(\.maxX).max() ?? 0, height: frames.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout [CGSize]) {
        for (view, frame) in zip(subviews, frames(width: bounds.width, subviews: subviews, ideal: cache)) {
            view.place(at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                       proposal: ProposedViewSize(frame.size))
        }
    }

    private func frames(width: CGFloat?, subviews: Subviews, ideal: [CGSize]) -> [CGRect] {
        Self.frames(width: width, ideal: ideal) { index, limit in
            subviews[index].sizeThatFits(ProposedViewSize(width: limit, height: nil)).height
        }
    }

    static func frames(width: CGFloat?, ideal: [CGSize], wrappedHeight: (Int, CGFloat) -> CGFloat) -> [CGRect] {
        guard let last = ideal.last else { return [] }
        let limit = width ?? .infinity
        let spacing: CGFloat = 6
        var frames: [CGRect] = []
        var y: CGFloat = 0
        for index in ideal.indices {
            let tail = ideal[index...]
            // Use exactly the same advances as placement, including fractional points.
            let run = tail.dropLast().reduce(CGFloat.zero) { $0 + ($1.width + spacing) } + last.width
            if run <= limit && (index == 0 || tail.count > 1) {
                let height = tail.map(\.height).max() ?? 0
                var x: CGFloat = 0
                for size in tail {
                    frames.append(CGRect(x: x, y: y + (height - size.height) / 2, width: size.width, height: size.height))
                    x += size.width + spacing
                }
                break
            }
            let height = wrappedHeight(index, limit)
            frames.append(CGRect(x: 0, y: y, width: limit, height: height))
            y += height + 4
        }
        return frames
    }
}
#endif

struct ReplyTools: View {
    @Environment(Workspace.self) private var model
    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var typeSize
    #endif
    let row: MailRow
    var besideList = false

    var body: some View {
        let account = model.accounts.first { $0.id == row.accountId }
        let context = ReaderActionContext(key: row.id, messages: model.messages, account: account)
        let showAll = context?.showsReplyAll == true
        let disabled = context == nil || model.engine == nil || model.working || model.selection != row.id
            || model.replyReview != nil || model.editor != nil || model.pendingEditor != nil
            || model.selecting || !MailCommand.reply.available(in: model)
        VStack(alignment: .leading, spacing: 4) {
            #if os(macOS)
            // Keep one set of actions, menus and shortcut hints as the column narrows.
            WrappingLayout(spacing: besideList ? 4 : 6) {
                actions(account: account, showAll: showAll)
            }
            .disabled(disabled)
            #else
            ReplyActionLayout {
                actions(account: account, showAll: showAll)
            }
            .disabled(disabled)
            let filing = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                : AnyLayout(HStackLayout(spacing: 8))
            filing {
                ReaderFiling(row: row)
                if !typeSize.isAccessibilitySize { Spacer(minLength: 0) }
                if let account {
                    Text(verbatim: account.shortName).mailAddressLayout()
                        .font(.caption).foregroundStyle(MailColor.secondary)
                        // The header shows the full address. Bound only the pinned copy.
                        .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                        .truncationMode(.middle)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel(account.inboxAccessibilityName)
                }
            }
            #endif
        }
        .font(.callout.weight(.medium))
        .foregroundStyle(MailColor.read)
        #if os(macOS)
        .buttonStyle(QuietButton())
        #else
        .buttonStyle(.plain)
        #endif
    }

    @ViewBuilder
    private func actions(account: MailAccount?, showAll: Bool) -> some View {
        action(.reply, title: row.replyLabel, account: account)
        if showAll {
            action(.replyAll, title: row.replyAllLabel, account: account)
        }
        action(.forward, title: row.forwardLabel, account: account)
    }

    @ViewBuilder
    private func action(_ command: MailCommand, title: String, account: MailAccount?) -> some View {
        let actions = ReaderActions(row, in: model)
        let button = Button { actions.compose(command) } label: {
            HStack(spacing: 7) {
                Label(title, systemImage: command.spec.1)
                    .labelStyle(.titleAndIcon)
                    .fixedSize(horizontal: false, vertical: true)
                #if os(macOS)
                Text(command == .reply && model.readerVisible ? "↩" : command.spec.2)
                    .font(.system(size: 11, weight: .regular))
                    .foregroundStyle(MailColor.secondary)
                    .accessibilityHidden(true)
                #endif
            }
            #if os(macOS)
            .font(.system(size: 13, weight: command == .reply ? .semibold : .medium))
            .frame(minHeight: 33)
            .padding(.horizontal, 11)
            .background(command == .reply ? MailColor.field : .clear, in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .strokeBorder(MailColor.ink.opacity(0.15), lineWidth: 0.75)
                    .allowsHitTesting(false)
            }
            #else
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 9).padding(.vertical, 5).frame(minHeight: 44)
            .background(command == .reply ? MailColor.field : .clear,
                        in: RoundedRectangle(cornerRadius: 10))
            #endif
            .foregroundStyle(command == .reply ? MailColor.ink : MailColor.read)
            .contentShape(Rectangle())
        }
        .accessibilityIdentifier(command.rawValue).accessibilityLabel(title)
        .accessibilityHint(row.hasDraft == true && command != .forward ? "A matching draft will reopen." : "")
        .accessibilityValue(account?.inboxAccessibilityName ?? "")
        #if os(macOS)
        .help(command.shortcutHelp(title + (account.map { " · " + $0.email } ?? ""), in: model))
        #endif

        if let account, account.provider == .gmail && !account.sample {
            button.contextMenu {
                switch command {
                case .reply:
                    Button("Reply from another address…") { actions.compose(.replyFrom) }
                case .replyAll:
                    Button("Reply all from another address…") { actions.compose(.replyAllFrom) }
                default:
                    Button("Forward from another address…") { actions.compose(.forwardFrom) }
                }
            }
        } else {
            button
        }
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
    var latestInReader = false
    var reviewsLinks = false
    var loadTarget: MessageLoad? = nil
    var identifyLatest = false
    var identifyEarlier = false
    var replyTarget = false
    #if os(macOS)
    @State private var filesExpanded = false
    #endif
    private var positionLabel: String {
        if replyTarget && identifyEarlier { return "Replying to this message" }
        return identifyLatest ? "Latest" : "Earlier"
    }
    var searchHit: NSRange? = nil
    var onward: SearchJump? = nil
    var collapse: (() -> Void)? = nil
    @State private var showDetails = false
    @State private var plainText = false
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
            #if os(macOS)
            .desktopIdentifier("history.fold." + record.id)
            #endif
            .accessibilityLabel("Collapse message from " + record.sender)
            .accessibilityValue(record.historyDescription)
            .accessibilityIdentifier("history." + record.id)
        }
    }

    private var senderTitle: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(verbatim: record.sender).foregroundStyle(MailColor.ink)
                #if os(macOS)
                .font(.system(size: 14, weight: .semibold))
                .lineLimit(2).layoutPriority(1)
                #else
                .font(.body.weight(.semibold))
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                #endif
            #if os(macOS)
            Image(systemName: showDetails ? "chevron.up" : "chevron.down")
                .font(.system(size: 9, weight: .medium))
            #else
            Image(systemName: showDetails ? "info.circle.fill" : "info.circle")
                .font(.subheadline)
            #endif
        }
    }

    private func narrowHeader(inlineTime: Bool = true) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            #if os(macOS)
            foldMessage
            ContactPortrait(name: record.sender, address: record.from, size: 34)
                .alignmentGuide(.firstTextBaseline) { $0.height * 0.46 }
            #endif
            Button { showDetails.toggle() } label: {
                VStack(alignment: .leading, spacing: 2) {
                    senderTitle
                    #if os(macOS)
                    if !showDetails, !record.from.isEmpty, record.sender != record.from {
                        Text(verbatim: record.from).mailAddressLayout().font(.callout)
                            .lineLimit(1).truncationMode(.middle)
                    }
                    #else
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
            #if os(macOS)
            if replyTarget, !record.attachments.isEmpty {
                let count = record.attachments.count
                let name = count == 1 ? "1 attachment" : "\(count) attachments"
                let action = filesExpanded ? "Hide \(name)" : "Show \(name)"
                Button { filesExpanded.toggle() } label: {
                    HStack(spacing: 4) {
                        Image(systemName: "paperclip")
                        if !filesExpanded, count == 1, let file = record.attachments.first, !file.name.isEmpty {
                            Text(verbatim: file.name).lineLimit(1).truncationMode(.middle).frame(maxWidth: 130)
                                .fixedSize(horizontal: false, vertical: true)
                        } else {
                            Text(verbatim: String(count)).fixedSize()
                        }
                        Image(systemName: filesExpanded ? "chevron.up" : "chevron.down").imageScale(.small)
                    }
                    .font(.callout.weight(.medium)).foregroundStyle(MailColor.read)
                    .padding(.horizontal, 6).frame(minHeight: 24)
                    .background(MailColor.field, in: RoundedRectangle(cornerRadius: 6))
                    .contentShape(Rectangle())
                }
                .buttonStyle(QuietButton()).help(action)
                .accessibilityValue(Text(verbatim: count == 1 ? record.attachments.first?.name ?? "" : ""))
                .accessibilityLabel("\(action) from \(record.sender)")
                .desktopIdentifier("reply.showFiles")
            }
            #endif
            if inlineTime { timing }
            #if os(iOS)
            if collapse != nil { foldMessage.padding(.trailing, -8) }
            #endif
        }
        #if os(macOS)
        .padding(.leading, collapse == nil ? 0 : -20)
        #endif
    }

    private var formattedBody: some View {
        MessageText(bodyText: record.body, runs: record.bodyRuns ?? [], searchHit: searchHit)
            .foregroundStyle(MailColor.ink).textSelection(.enabled).lineSpacing(3)
    }

    @ViewBuilder private var unlinkedBody: some View {
        #if os(macOS)
        if latestInReader && !record.body.isEmpty && (record.bodyRuns?.isEmpty ?? true) && searchHit == nil {
            PlainMessageText(source: .init(record))
        } else {
            formattedBody
        }
        #else
        formattedBody
        #endif
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 15) {
            #if os(macOS)
            VStack(alignment: .leading, spacing: 4) {
                matchHeader
                narrowHeader()
                if replyTarget, filesExpanded, !record.attachments.isEmpty {
                    MessageAttachments(record: record, focusFirst: true)
                        .desktopIdentifier("reply.files")
                }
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
                    ForEach(record.originLabels, id: \.self) { Text(verbatim: $0) }
                    if (record.suspectedTrackers ?? 0) > 0 {
                        Label("Possible tracking image blocked", systemImage: "eye.slash")
                    }
                    if reviewsLinks, let loadTarget, loadTarget.refreshFormatting {
                        FormattingRequest(target: loadTarget)
                        if loadTarget.manualLayoutRefresh { FormattingStatus(target: loadTarget) }
                    }
                    if reviewsLinks, record.readerHtml?.isEmpty == false, searchHit == nil {
                        Button(plainText ? "Show formatted email" : "Show plain text") {
                            plainText.toggle()
                        }
                        .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                        .accessibilityIdentifier("reader.format.toggle")
                    }
                }.font(.callout).foregroundStyle(MailColor.secondary).textSelection(.enabled)
            }
            if reviewsLinks, let sender = record.formatSender {
                AllowSenderFormatting(record: record, sender: sender)
                    .font(.callout.weight(.medium))
            }
            if record.labels.contains("spoke:body-unavailable") {
                if let loadTarget {
                    MessageLoadControl(target: loadTarget, hasText: !record.body.isEmpty)
                } else {
                    Text(record.body.isEmpty ? "Message body unavailable." : "Partial message.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                }
            }
            if let loadTarget, loadTarget.refreshFormatting {
                if !loadTarget.manualLayoutRefresh { FormattingStatus(target: loadTarget) }
            } else if record.needsImageRefresh, !record.labels.contains("spoke:body-unavailable"), let loadTarget {
                MessageLoadControl(target: loadTarget, hasText: false, refreshImages: true)
            }
            if (record.remoteImages ?? 0) > (record.suspectedTrackers ?? 0)
                && (record.pictures == nil || !reviewsLinks) && record.readerHtml == nil
                && !((record.needsImageRefresh || record.needsHtmlRefresh == true) && loadTarget != nil) {
                Label("Remote images blocked", systemImage: "photo")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            if record.receiptRequested == true {
                Text("The sender requested a read receipt. No receipt was sent.")
                    .font(.callout).foregroundStyle(MailColor.secondary)
            }
            let destinations = reviewsLinks ? LinkDestination.all(in: record) : []
            if reviewsLinks, searchHit != nil, record.readerHtml?.isEmpty == false {
                Button(plainText ? "Show formatted email" : "Show plain text to see match") {
                    plainText.toggle()
                }
                .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent).font(.callout.weight(.medium))
                .accessibilityIdentifier("reader.format.toggle")
            }
            Group {
                if reviewsLinks, let layout = record.pictures, !layout.items.isEmpty {
                    MessagePictures(record: record, layout: layout, destinations: destinations, searchHit: searchHit, plain: plainText)
                        .id(layout.version)
                } else if reviewsLinks, !plainText, record.readerHtml?.isEmpty == false {
                    ReaderLetter(record: record, destinations: destinations, searchHit: searchHit)
                } else if destinations.isEmpty {
                    unlinkedBody
                } else {
                    LinkedMessageText(record: record, destinations: destinations, searchHit: searchHit)
                }
            }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background {
                    if reviewsLinks, let loadTarget, loadTarget.automaticFormatting {
                        FormattingRefresh(target: loadTarget).id(loadTarget.contentVersion)
                    }
                }
                #if SPOKE_BENCHMARK
                .background {
                    if latestInReader, !record.body.isEmpty, !record.labels.contains("spoke:body-unavailable") {
                        BenchmarkMarker(.message(MailKey(accountId: record.accountId, threadId: record.threadId)))
                    }
                }
                #endif
            if !destinations.isEmpty { MessageLinks(record: record, destinations: destinations) }
            if !replyTarget, !record.attachments.isEmpty {
                MessageAttachments(record: record)
            }
            let visibleLabels = record.labels.filter { !$0.hasPrefix("spoke:") }
            if !visibleLabels.isEmpty {
                Text(visibleLabels.joined(separator: "  ·  ")).font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
    }
}

/// Upgrade only the old message in view. Offscreen replies, background
/// selection changes and automatic mailbox refreshes do not start a download.
private struct FormattingRefresh: View {
    @Environment(Workspace.self) private var model
    @Environment(\.scenePhase) private var phase
    #if os(macOS)
    @Environment(\.appearsActive) private var windowActive
    #endif
    let target: MessageLoad
    @State private var visible = false
    @State private var lastWake = Date.distantPast

    var body: some View {
        #if os(macOS)
        let active = phase == .active && windowActive
        #else
        let active = phase == .active
        #endif
        let resume = visible && active ? model.formattingResumeDate(for: target, at: max(.now, lastWake)) : nil
        let ready = visible && active && model.canRefreshFormatting(target)
        Color.clear
            .allowsHitTesting(false)
            .redrawHistory(at: resume, lastWake: $lastWake)
            .onGeometryChange(for: Bool.self) { area in
                ReaderImagePolicy.onScreen(size: area.size, viewport: area.bounds(of: .scrollView))
            } action: { visible = $0 }
            .task(id: ready ? target : nil) {
                guard ready else { return }
                // Do not hit the provider while arrowing through a list.
                try? await Task.sleep(for: .milliseconds(250))
                if !Task.isCancelled { model.refreshFormattingIfNeeded(target) }
            }
    }
}

private struct FormattingRequest: View {
    @Environment(Workspace.self) private var model
    let target: MessageLoad

    var body: some View {
        if target.formattingIssue == nil, model.messageLoadIssue(for: target) == nil {
            Button(model.formattingAction(for: target)) {
                model.loadMessage(target)
            }
            .disabled(model.loadingMessage != nil)
            .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
            .accessibilityIdentifier("reader.format.load")
        }
    }
}

private struct FormattingStatus: View {
    @Environment(Workspace.self) private var model
    let target: MessageLoad
    @State private var lastWake = Date.distantPast

    var body: some View {
        if let issue = model.messageLoadIssue(for: target) ?? target.formattingIssue {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: issue).foregroundStyle(MailColor.secondary)
                Button("Retry formatting") { model.loadMessage(target) }
                    .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                    .disabled(model.loadingMessage != nil)
            }.font(.callout)
        } else if let delay = model.formattingDelay(for: target, at: max(.now, lastWake)) {
            Text(delay == .offline ? "Showing saved text until mail updates." : "Showing saved text while updates are paused.")
                .font(.callout).foregroundStyle(MailColor.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("reader.format.delay")
                .redrawHistory(at: delay == .providerRetry ? model.formattingResumeDate(for: target) : nil,
                               lastWake: $lastWake)
        }
    }
}

private struct MessageLoadControl: View {
    @Environment(Workspace.self) private var model
    let target: MessageLoad
    let hasText: Bool
    var refreshImages = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let issue = model.messageLoadIssue(for: target) {
                Text(verbatim: issue).foregroundStyle(MailColor.secondary)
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
                        Text(refreshImages ? "Refresh message for images" : "Load message")
                            .fontWeight(.medium).foregroundStyle(ComposerStyle.accent)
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
    var focusFirst = false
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
        .task {
            guard focusFirst else { return }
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
        let layout = AnyLayout(HStackLayout(spacing: 4))
        #endif
        let name = HStack(spacing: 9) {
            #if os(macOS)
            Image(systemName: "doc")
                .foregroundStyle(MailColor.secondary)
                .accessibilityHidden(true)
            #else
            Image(systemName: canPreview ? "doc.text.magnifyingglass" : "doc")
                .foregroundStyle(MailColor.secondary)
                .accessibilityHidden(true)
            #endif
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
            label.foregroundStyle(MailColor.ink).truncationMode(.middle)
            if let file {
                Text(file.displaySize).font(.caption).foregroundStyle(MailColor.secondary).fixedSize()
            }
            #endif
        }
        .touchTarget().contentShape(Rectangle())
        return layout {
            #if os(macOS)
            name.padding(.trailing, 6)
            #endif
            if canPreview {
                Button { open(index, previewing: true) } label: {
                    #if os(macOS)
                    Text("Preview").fixedSize().padding(.horizontal, 6).frame(height: 26)
                    #else
                    name
                    #endif
                }
                    .accessibilityLabel(Text(verbatim: "Preview " + metadata.name))
                    #if os(iOS)
                    .accessibilityIdentifier("previewAttachment.\(index)")
                    #else
                    .desktopIdentifier("previewAttachment.\(index)")
                    #endif
                    .accessibilityValue(Text(verbatim: file?.displaySize ?? ""))
                    .help("Preview attachment")
                    #if os(macOS)
                    .focused($fileFocus, equals: .preview(index))
                    .accessibilityFocused($spokenFile, equals: .preview(index))
                    #endif
            }
            #if os(iOS)
            if !canPreview { name }
            #endif
            if file != nil {
                Button { open(index, previewing: false) } label: {
                    #if os(macOS)
                    Text("Save").fixedSize().padding(.horizontal, 6).frame(height: 26)
                    #else
                    Text("Save").fontWeight(.semibold).foregroundStyle(MailColor.ink)
                        .fixedSize().touchTarget().contentShape(Rectangle())
                    #endif
                }
                .accessibilityLabel(Text(verbatim: "Save " + metadata.name))
                .accessibilityHint("Save attachment to a location you choose")
                #if os(macOS)
                .desktopIdentifier("saveAttachment.\(index)")
                .help("Save attachment…")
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
        .font(.callout.weight(.medium))
        #if os(iOS)
        .buttonStyle(.plain).padding(.horizontal, 12).padding(.vertical, 2)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 10))
        #else
        .buttonStyle(QuietButton()).foregroundStyle(MailColor.ink)
        .padding(.leading, 10).padding(.trailing, 4).padding(.vertical, 3)
        .background(MailColor.sidebar, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(MailColor.line))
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
