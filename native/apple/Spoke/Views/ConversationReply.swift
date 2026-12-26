#if os(macOS)
import SwiftUI

/// Keep one editor, text view and undo history as the reply expands. Load the
/// exact message being answered, including when a draft reopens from Drafts.
struct ConversationReply: View {
    let session: EditorSession
    let thread: String
    @Environment(\.locale) private var locale
    @Environment(Workspace.self) private var model
    private var expanded: Bool { session.expandedReply }
    @State private var source: EditorSession.ReplySource?
    @State private var failure: ReplyReadFailure?
    @State private var retry: UInt64 = 0
    @State private var visibleHeader: ReplyBoundary?

    static func editorHeight(in height: CGFloat, comparing: Bool) -> CGFloat {
        // Leave the corrected lines visible as well as the previous quote
        // when opening the history in a short reply.
        let preferred = floor(height * (comparing ? 0.41 : 0.5))
        // At the minimum window height keep about 260 points for the
        // question above the draft. Longer originals scroll independently.
        return min(height, max(284, min(550, preferred)))
    }

    var body: some View {
        GeometryReader { area in
            let columns = InboxColumns(width: area.size.width, locale: locale,
                                       unified: model.accountId == nil ? model.accounts : [])
            let comparing = source.map { $0.earlier > 0 && session.expandedHistory == ReplyBoundary($0.message) } ?? false
            let originalHeight = expanded ? 0 : max(0, area.size.height - Self.editorHeight(in: area.size.height, comparing: comparing))
            VStack(spacing: 0) {
                if originalHeight > 0 {
                    ReplyOriginal(session: session, columns: columns, compact: originalHeight < 290,
                                  source: source, failure: failure, retry: { retry &+= 1 }, visibleHeader: $visibleHeader)
                        .frame(height: originalHeight)
                        .clipped()
                        .overlay(alignment: .bottom) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                }
                ComposeHost(session: session)
                    .environment(\.inlineReply, InlineReplyLayout(expanded: expanded, leading: columns.subject,
                        senderLeading: columns.sender, originalSubject: source?.message.subject,
                        headerVisible: originalHeight > 0 && source.map { ReplyBoundary($0.message) == visibleHeader } == true) {
                        session.expandedReply.toggle()
                    })
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(MailColor.paper.ignoresSafeArea())
        .accessibilityAddTraits(.isModal)
        .task(id: [session.replyVersion, retry]) {
            failure = nil
            do {
                let original = try await session.original()
                guard !Task.isCancelled, original.message.threadId == thread else { return }
                source = original
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                source = nil
                failure = ReplyReadFailure(error)
            }
        }
    }
}

private struct HistoryLoaded: PreferenceKey {
    static let defaultValue = false
    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = value || nextValue()
    }
}

private struct ReplyOriginal: View {
    let session: EditorSession
    let columns: InboxColumns
    let compact: Bool
    let source: EditorSession.ReplySource?
    let failure: ReplyReadFailure?
    let retry: () -> Void
    @Binding var visibleHeader: ReplyBoundary?
    @State private var filesBelow = false
    @State private var fileFocus: UInt = 0
    @State private var overflow: Edge.Set = []
    private let textWidth: CGFloat = 640

    private func messages(_ scroll: ScrollViewProxy) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: compact ? 6 : (session.expandedHistory == nil ? 17 : 10)) {
                if let source {
                    let record = source.message
                    let boundary = ReplyBoundary(record)
                    let expanded = session.expandedHistory == boundary
                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        if source.earlier > 0 {
                            Button {
                                session.expandedHistory = expanded ? nil : boundary
                            } label: {
                                HStack(spacing: 6) {
                                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                                        .font(.caption.weight(.semibold)).frame(width: 10)
                                    Text(source.earlier == 1 ? "1 earlier message" : "\(source.earlier) earlier messages")
                                        .font(.callout.weight(.medium))
                                }
                                .foregroundStyle(MailColor.read)
                                .frame(minHeight: 24).contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                            .accessibilityIdentifier("reply.earlier")
                            .frame(width: columns.subject - columns.time - columns.afterSender, alignment: .trailing)
                            .padding(.trailing, columns.afterSender)
                        }
                        Text(verbatim: record.subject.isEmpty ? "(No subject)" : record.subject)
                            .font(.system(size: compact ? 18 : 22, weight: .semibold))
                            .foregroundStyle(MailColor.ink).textSelection(.enabled)
                            .accessibilityAddTraits(.isHeader)
                    }
                    .padding(.leading, source.earlier > 0 ? columns.time - columns.subject : 0)
                    if source.earlier > 0 && expanded {
                        EarlierReplyMessages(session: session, original: record, columns: columns)
                            .id(boundary)
                    }
                    VStack(alignment: .leading, spacing: compact ? 8 : 14) {
                        MessageCard(record: record, showsAttachments: false,
                                    identifyLatest: expanded && source.newer == 0)
                            .environment(\.inboxColumns, columns)
                            .accessibilityIdentifier("reply.original")
                            .onGeometryChange(for: ReplyBoundary?.self) { message in
                                guard let viewport = message.bounds(of: .scrollView),
                                      viewport.minY <= 1, viewport.maxY >= min(26, message.size.height) else { return nil }
                                return boundary
                            } action: { visibleHeader = $0 }
                        if !record.attachments.isEmpty {
                            MessageAttachments(record: record, focusRequest: fileFocus)
                                .id("reply.files")
                                .onGeometryChange(for: Bool.self) { files in
                                    guard let viewport = files.bounds(of: .scrollView) else { return false }
                                    return viewport.maxY < min(28, files.size.height)
                                } action: { filesBelow = $0 }
                        }
                    }
                } else if let failure {
                    Text(failure.message).foregroundStyle(MailColor.secondary)
                    if failure.canReview {
                        Button("Review conversation") { session.reading = .conversation }
                    } else {
                        Button("Try again", action: retry)
                    }
                } else {
                    MailProgress()
                }
            }
            .frame(maxWidth: textWidth, alignment: .leading)
            .padding(.leading, columns.subject).padding(.trailing, columns.trailing)
            .onGeometryChange(for: Edge.Set.self) { content in
                guard let viewport = content.bounds(of: .scrollView) else { return [] }
                var edges: Edge.Set = []
                if viewport.minY > 1 { edges.insert(.top) }
                if content.size.height > viewport.maxY + 1 { edges.insert(.bottom) }
                return edges
            } action: { overflow = $0 }
            // Reveal a short tail once when history arrives. Keep the start of
            // longer exchanges in view and never follow subsequent scrolling.
            .overlayPreferenceValue(HistoryLoaded.self) { loaded in
                if loaded {
                    GeometryReader { content in
                        Color.clear.onAppear {
                            guard let viewport = content.bounds(of: .scrollView), viewport.minY <= 0 else { return }
                            let remaining = content.size.height - viewport.maxY
                            if remaining > 0 && remaining < viewport.height / 3 {
                                scroll.scrollTo("reply.end", anchor: .bottom)
                            }
                        }
                    }
                    .allowsHitTesting(false)
                }
            }
            .padding(.top, compact ? 8 : 18)
            .padding(.bottom, session.expandedHistory == nil ? 26 : 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .id("reply.end")
        }
        .scrollIndicatorsFlash(trigger: overflow.contains(.bottom) ? source?.message.id : nil)
        .overlay {
            GeometryReader { area in
                VStack(alignment: .leading, spacing: 0) {
                    if overflow.contains(.top) { cue(above: true) }
                    Spacer(minLength: 0)
                    if overflow.contains(.bottom) {
                        if let message = source?.message, !message.attachments.isEmpty, filesBelow {
                            let count = message.attachments.count
                            let name = count == 1 ? "1 attachment" : "\(count) attachments"
                            Button {
                                scroll.scrollTo("reply.files", anchor: .top)
                                fileFocus &+= 1
                            } label: {
                                ViewThatFits(in: .horizontal) {
                                    Label(name, systemImage: "paperclip").fixedSize()
                                    Image(systemName: "paperclip")
                                }
                                .font(.callout.weight(.medium)).foregroundStyle(MailColor.read)
                                .frame(minWidth: 24, minHeight: 28).contentShape(Rectangle())
                            }
                            .buttonStyle(QuietButton())
                            .accessibilityLabel("Show \(name) from \(message.sender)")
                            .help("Show \(name)").accessibilityIdentifier("reply.showFiles")
                        } else {
                            cue(above: false)
                        }
                    }
                }
                .padding(.leading, min(columns.subject + textWidth + 12, area.size.width - max(30, columns.trailing)))
                .padding(.trailing, 6)
            }
        }
    }

    private func cue(above: Bool) -> some View {
        let arrow = Image(systemName: above ? "chevron.up" : "chevron.down")
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 4) {
                arrow
                Text(above ? "More above" : "More below")
            }.fixedSize()
            arrow
        }
        .font(.callout.weight(.medium)).foregroundStyle(MailColor.read)
        .frame(height: 24)
        .allowsHitTesting(false).accessibilityHidden(true)
    }

    var body: some View {
        VStack(spacing: 0) {
            if let source, source.newer > 0 {
                NewerMail(count: source.newer) { session.reading = .conversation }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, columns.subject).padding(.vertical, 6)
                    .background(MailColor.paper)
            }
            ScrollViewReader { scroll in messages(scroll) }
        }
    }
}

/// Pull the preceding page only on disclosure. The reply editor stays
/// mounted, with its selection and undo chain, below this scroll view.
private struct EarlierReplyMessages: View {
    let session: EditorSession
    let original: MailMessage
    let columns: InboxColumns
    @State private var page: ReplyPage?
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let page {
                if page.more {
                    Button("Review full conversation") { session.reading = .conversation }
                }
                ForEach(page.messages.reversed()) { item in
                    if item.subject != original.subject {
                        Text(verbatim: item.subject).font(.headline)
                    }
                    MessageCard(record: item)
                        .environment(\.inboxColumns, columns)
                        .accessibilityIdentifier("reply.history." + item.id)
                    Divider()
                }
            } else if failed {
                Button("Review conversation") { session.reading = .conversation }
            } else {
                MailProgress()
            }
        }
        .preference(key: HistoryLoaded.self, value: page != nil)
        .task(id: session.replyVersion) {
            let version = session.replyVersion
            page = nil
            failed = false
            do {
                let result = try await session.conversation(before: ReplyBoundary(original))
                guard !Task.isCancelled, version == session.replyVersion else { return }
                page = result
            } catch {
                if !Task.isCancelled { failed = true }
            }
        }
    }
}
#endif
