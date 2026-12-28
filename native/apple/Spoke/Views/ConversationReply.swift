#if os(macOS)
import SwiftUI

extension EditorSession.ReplySource {
    /// Reuse only the complete pair still on screen. A resumed draft can come
    /// from a different conversation or an older version of the same message.
    func previous(in messages: [MailMessage]) -> MailMessage? {
        // Opening the thread can flip the read flag between the reader
        // snapshot and the reply lookup. All other fields must still agree.
        guard newer == 0, earlier == 1, messages.count == 2, var latest = messages.last else { return nil }
        latest.unread = message.unread
        guard latest == message, message.reviewable,
              let first = messages.first, first.reviewable,
              first.accountId == message.accountId, first.threadId == message.threadId,
              first.id != message.id, first.at < message.at ||
                  (first.at == message.at && first.id.utf8.lexicographicallyPrecedes(message.id.utf8)) else { return nil }
        return first
    }
}

/// Keep one editor, text view and undo history as the reply expands. Load the
/// exact message being answered, including when a draft reopens from Drafts.
struct ConversationReply: View {
    let session: EditorSession
    let thread: String
    var besideList = false
    var navigationInset: CGFloat = 10
    @Environment(Workspace.self) private var model
    @Environment(\.colorSchemeContrast) private var contrast
    private var expanded: Bool { session.expandedReply }
    @State private var source: EditorSession.ReplySource?
    @State private var failure: ReplyReadFailure?
    @State private var retry: UInt64 = 0
    @State private var visibleHeader: ReplyBoundary?
    // Mount the editor once, below the measured original. A refresh or retry
    // must not replace an editor that already owns the caret and undo stack.
    @State private var placed = false
    @State private var envelope = InlineReplyLayout.Envelope.folded

    /// Budget for the editor while comparing long messages. A short original
    /// sizes itself to its text, so a reply starts immediately after it.
    static func editorHeight(in height: CGFloat, comparing: Bool, envelope: InlineReplyLayout.Envelope = .folded) -> CGFloat {
        let minimum = min(284, max(250, height - 256))
        let base = max(minimum, min(380, floor(height * (comparing ? 0.37 : 0.41))))
        // Make room for the address rows without hiding the original or taking over the window.
        let preferred: CGFloat = switch envelope {
        case .folded: base
        case .subject: 318
        case .copies: 380
        }
        return min(height, max(base, min(preferred, height - 172)))
    }

    var body: some View {
        GeometryReader { area in
            let comparing = source.map { $0.earlier > 0 && session.expandedHistory == ReplyBoundary($0.message) } ?? false
            let top: CGFloat = expanded || area.size.height < 600 ? 36 : DesktopColumns.bar
            let showsBack = !expanded && top == DesktopColumns.bar
            let available = max(0, area.size.height - top - 16)
            let editor = expanded ? available : Self.editorHeight(in: available, comparing: comparing, envelope: envelope)
            let original = max(0, available - editor)
            let inset: CGFloat = besideList ? 16 : ConversationPage.inset
            let shape = RoundedRectangle(cornerRadius: 13, style: .continuous)
            VStack(spacing: 0) {
                if !expanded {
                    ReplyOriginal(session: session, inset: inset, compact: original < 260, source: source,
                                  failure: failure, retry: { retry &+= 1 }, visibleHeader: $visibleHeader, placed: $placed)
                        .frame(maxHeight: original)
                        .fixedSize(horizontal: false, vertical: true)
                        .clipped()
                }
                if placed || expanded {
                    ComposeHost(session: session)
                        .environment(\.inlineReply, InlineReplyLayout(resize: { envelope = $0 }, expanded: expanded, leading: inset,
                            originalSubject: source?.message.subject,
                            headerVisible: !expanded && source.map { ReplyBoundary($0.message) == visibleHeader } == true,
                            hasBackButton: showsBack) {
                            session.expandedReply.toggle()
                        })
                        .frame(height: editor)
                        .clipShape(shape)
                        .overlay {
                            shape.strokeBorder(MailColor.ink.opacity(contrast == .increased ? 0.48 : 0.15), lineWidth: 1)
                                .allowsHitTesting(false)
                        }
                        .shadow(color: .black.opacity(0.065), radius: 8, y: 3)
                }
            }
            .frame(maxWidth: expanded ? 920 : besideList ? 640 + 2 * inset : ConversationPage.width)
            .padding(.horizontal, besideList ? 8 : ConversationPage.margin)
            .padding(.top, top)
            .frame(width: area.size.width, height: area.size.height, alignment: .top)
            .overlay(alignment: .topLeading) {
                if showsBack {
                    Button { session.finish(discard: false, in: model) } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                            Text("Close reply").font(.system(size: 13, weight: .medium))
                        }
                        .foregroundStyle(MailColor.read)
                        .padding(.horizontal, 8).frame(height: 28).contentShape(Rectangle())
                    }
                    .buttonStyle(QuietButton())
                    .accessibilityLabel("Close reply and keep draft")
                    .help("Close reply and keep draft  Esc")
                    .accessibilityIdentifier("reply.back")
                    .frame(height: top)
                    .padding(.leading, besideList ? 14 : navigationInset)
                }
            }
        }
        .background(MailColor.paper)
        .accessibilityAddTraits(.isModal)
        .task(id: [session.replyVersion, retry]) {
            failure = nil
            do {
                let original = try await session.original()
                try Task.checkCancellation()
                guard original.message.threadId == thread else { throw MailFailure(code: "conflict") }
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

/// ScrollViewReader aligns the same fraction of the content and the viewport.
/// Keep a line or two of overlap when reading a long message above a draft.
enum ReplyScroll {
    static func next(height: CGFloat, viewport: CGRect, padding: CGFloat) -> CGFloat? {
        let travel = height - viewport.height
        guard viewport.height > 0, travel > 0, viewport.maxY < height - padding - 1 else { return nil }
        return min(1, (max(0, viewport.minY) + viewport.height * 0.8) / travel)
    }
}

private struct ReplyOriginal: View {
    @Environment(Workspace.self) private var model
    let session: EditorSession
    let inset: CGFloat
    let compact: Bool
    let source: EditorSession.ReplySource?
    let failure: ReplyReadFailure?
    let retry: () -> Void
    @Binding var visibleHeader: ReplyBoundary?
    @Binding var placed: Bool
    @State private var contentHeight: CGFloat?
    @State private var readerHeight: CGFloat = 0
    @State private var fileFocus: UInt = 0
    @State private var nextPage: CGFloat?

    private func earlier(_ source: EditorSession.ReplySource, expanded: Bool, preview: MailMessage?) -> some View {
        let count = source.earlier == 1 ? "1 earlier message" : "\(source.earlier) earlier messages"
        return Button {
            session.expandedHistory = expanded ? nil : ReplyBoundary(source.message)
        } label: {
            if let preview {
                HStack(alignment: .firstTextBaseline, spacing: 0) {
                    Image(systemName: "chevron.right").font(.system(size: 10, weight: .medium)).frame(width: 26)
                    Text(verbatim: preview.sender).font(.body.weight(.medium)).lineLimit(1)
                        .padding(.trailing, 12).layoutPriority(1)
                    Text(verbatim: preview.historyExcerpt).font(.callout).lineLimit(1)
                    Spacer(minLength: 8)
                    Text("Earlier").font(.callout.weight(.medium)).fixedSize()
                }
                .foregroundStyle(MailColor.secondary)
                .frame(minHeight: 24)
                .contentShape(Rectangle())
            } else {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right")
                        .font(.caption.weight(.semibold)).frame(width: 10)
                    Text(verbatim: count).font(.callout.weight(.medium))
                }
                .foregroundStyle(MailColor.read).frame(minHeight: 24).contentShape(Rectangle())
            }
        }
        .buttonStyle(.plain)
        .keyboardShortcut("y", modifiers: [.command, .option])
        .help((expanded ? "Hide " : "Show ") + count + "  ⌥⌘Y")
        .accessibilityLabel(Text(verbatim: count))
        .accessibilityValue(Text(verbatim: preview.map { $0.sender + ", " + $0.historyDescription }
            ?? (expanded ? "Expanded" : "Collapsed")))
        .accessibilityIdentifier("reply.earlier")
    }

    private func messages(_ scroll: ScrollViewProxy) -> some View {
        let padding: CGFloat = compact ? 16 : 24
        // Measure the whole reader. The paging control takes space from the
        // scroll view and would otherwise keep itself visible after a resize.
        let overflows = readerHeight > 0 && (contentHeight ?? 0) > readerHeight + padding + 1
        let canPage = nextPage != nil && overflows
        return ScrollView {
            VStack(alignment: .leading, spacing: compact ? 6 : (session.expandedHistory == nil ? 17 : 10)) {
                if let source {
                    let record = source.message
                    let boundary = ReplyBoundary(record)
                    let expanded = session.expandedHistory == boundary
                    let preview = expanded || model.hasNewMessage ? nil : source.previous(in: model.messages)
                    if compact {
                        // The editor already shows the address. Leave the
                        // available lines for the message being answered.
                        HStack(alignment: .firstTextBaseline, spacing: 12) {
                            ConversationHeading(subject: record.subject, account: nil, message: record, compact: true)
                            if source.earlier > 0 {
                                earlier(source, expanded: expanded, preview: nil)
                            }
                        }
                    } else {
                        ConversationHeading(subject: record.subject, account: nil, message: record)
                        if source.earlier > 0 && preview == nil {
                            earlier(source, expanded: expanded, preview: nil)
                        }
                        if let preview {
                            earlier(source, expanded: false, preview: preview)
                                .padding(.bottom, 5)
                                .overlay(alignment: .bottom) { Divider() }
                        }
                    }
                    if source.earlier > 0 && expanded {
                        EarlierReplyMessages(session: session, original: record)
                            .id(boundary)
                    }
                    VStack(alignment: .leading, spacing: compact ? 8 : 14) {
                        MessageCard(record: record, showsAttachments: false,
                                    identifyLatest: (expanded || preview != nil) && source.newer == 0,
                                    identifyEarlier: source.newer > 0, replyTarget: true,
                                    showFiles: overflows ? {
                                        scroll.scrollTo("reply.files", anchor: .top)
                                        fileFocus &+= 1
                                    } : nil)
                            .accessibilityIdentifier("reply.original")
                            .onGeometryChange(for: ReplyBoundary?.self) { message in
                                guard let viewport = message.bounds(of: .scrollView),
                                      viewport.minY <= 1, viewport.maxY >= min(26, message.size.height) else { return nil }
                                return boundary
                            } action: { visibleHeader = $0 }
                        if !record.attachments.isEmpty {
                            MessageAttachments(record: record, focusRequest: fileFocus)
                                .id("reply.files")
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
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, inset)
            .padding(.top, compact ? 10 : ConversationPage.top)
            .padding(.bottom, padding)
            .id("reply.content")
            .onGeometryChange(for: CGFloat?.self) { content in
                guard source != nil || failure != nil else { return nil }
                return ceil(content.size.height)
            } action: { height in
                guard let height else { return }
                contentHeight = height
                placed = true
            }
            .onGeometryChange(for: CGFloat?.self) { content in
                guard let viewport = content.bounds(of: .scrollView) else { return nil }
                return ReplyScroll.next(height: content.size.height, viewport: viewport, padding: padding)
            } action: { nextPage = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .overlay(alignment: .bottom) {
            if canPage {
                LinearGradient(colors: [MailColor.paper.opacity(0), MailColor.paper],
                               startPoint: .top, endPoint: .bottom)
                    .frame(height: 14).allowsHitTesting(false)
            }
        }
        .padding(.bottom, canPage ? 28 : 0)
        .frame(idealHeight: contentHeight ?? 160)
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { readerHeight = $0 }
        .overlay(alignment: .bottomTrailing) {
            if canPage, let nextPage {
                Button {
                    scroll.scrollTo("reply.content", anchor: UnitPoint(x: 0, y: nextPage))
                } label: {
                    HStack(spacing: 4) {
                        Text("Read more")
                        Image(systemName: "chevron.down").imageScale(.small)
                    }
                    .font(.system(size: 12, weight: .medium))
                    .padding(.leading, 10).padding(.trailing, inset / 2)
                    .frame(height: 28)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain).foregroundStyle(MailColor.read)
                .help("Continue reading the original message").accessibilityLabel("Read more of the original message")
                .accessibilityIdentifier("reply.continue")
            }
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            if let source, source.newer > 0 {
                NewerMail(count: source.newer) { session.reading = .conversation }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, inset).padding(.vertical, 6)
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
                    MessageCard(record: item, identifyEarlier: true)
                        .accessibilityIdentifier("reply.history." + item.id)
                    Divider()
                }
            } else if failed {
                Button("Review conversation") { session.reading = .conversation }
            } else {
                MailProgress()
            }
        }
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
