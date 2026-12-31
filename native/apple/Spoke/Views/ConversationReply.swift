#if os(macOS)
import SwiftUI

extension Workspace {
    var readerEditor: EditorSession? {
        guard let editor, let thread = editor.replyThread, editor.engine === engine,
              let row = selectedRow, row.id == selection, row.threadId == thread,
              row.accountId == editor.account.id, sheet != .drafts,
              drawsReader || showsSplitReader else { return nil }
        return editor
    }
}

extension EditorSession.ReplySource {
    /// Reuse only the complete pair still on screen. A resumed draft can come
    /// from a different conversation or an older version of the same message.
    func previous(in messages: [MailMessage]) -> MailMessage? {
        guard newer == 0, earlier == 1, messages.count == 2, var latest = messages.last else { return nil }
        // Opening the conversation can mark it read. The original lookup
        // also omits action metadata that only belongs to the live reader.
        latest.unread = message.unread
        if message.composeVersion == nil {
            latest.composeVersion = nil
            latest.canReplyAll = message.canReplyAll
        }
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
    var inReader: CGFloat?
    var originalHeight: CGFloat?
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

    private func composer(height editor: CGFloat, inset: CGFloat, showsBack: Bool, headerVisible: Bool) -> some View {
        let shape = RoundedRectangle(cornerRadius: 13, style: .continuous)
        return ComposeHost(session: session)
            .environment(\.inlineReply, InlineReplyLayout(resize: { envelope = $0 }, expanded: expanded, leading: inset,
                originalSubject: source?.message.subject ?? (headerVisible ? visibleOriginal?.subject : nil),
                headerVisible: headerVisible,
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

    private var visibleOriginal: MailMessage? {
        guard let target = session.replyTarget, target.newer == 0,
              let latest = model.messages.last(where: { $0.folder != "drafts" }),
              target.matches(latest) else { return nil }
        return latest
    }

    // The thread's ScrollView stays mounted. Only the reply controls beneath
    // it change, and expansion resizes the same text view.
    private func inline(height: CGFloat) -> some View {
        let inset: CGFloat = besideList ? 16 : ConversationPage.inset
        let space = max(0, height - 14 - (failure == nil ? 0 : 30))
        // Keep a full signature visible when the addresses wrap onto two lines.
        let preferred = Self.editorHeight(in: space, comparing: false, envelope: envelope)
        // If an attachment needs just a few more points, let the folded reply
        // give them up before making the original scroll.
        let folded = min(preferred, space - (originalHeight ?? 0))
        let editor = expanded ? space : min(space, max(276, envelope == .folded ? folded : preferred))
        let matches = visibleOriginal != nil
        let ready = (source != nil && originalHeight != nil) || failure != nil
        return VStack(alignment: .leading, spacing: 0) {
            if let failure {
                HStack(spacing: 8) {
                    Text(verbatim: failure.message).foregroundStyle(MailColor.secondary)
                    Button("Retry") { retry &+= 1 }.buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                }
                .font(.callout).padding(.horizontal, inset).frame(height: 30)
            }
            // Pinning the parent also moves its attachment into the message header.
            // Reserve the reply's space until that layout has been measured once.
            if placed || ready || expanded {
                composer(height: editor, inset: inset, showsBack: false, headerVisible: matches && !expanded)
                    .onAppear { placed = true }
            } else {
                Color.clear.frame(height: editor)
            }
        }
        .frame(maxWidth: expanded ? 920 : besideList ? 640 + 2 * inset : ConversationPage.width)
        .padding(.horizontal, besideList ? 8 : ConversationPage.margin)
        .padding(.bottom, 14)
        .frame(maxWidth: .infinity)
        .accessibilityIdentifier("reader.reply")
    }

    private var detached: some View {
        GeometryReader { area in
            let comparing = source.map { $0.earlier > 0 && session.expandedHistory == ReplyBoundary($0.message) } ?? false
            let top: CGFloat = expanded || area.size.height < 600 ? 36 : DesktopColumns.bar
            let showsBack = !expanded && top == DesktopColumns.bar
            let available = max(0, area.size.height - top - 16)
            let editor = expanded ? available : Self.editorHeight(in: available, comparing: comparing, envelope: envelope)
            let original = max(0, available - editor)
            let inset: CGFloat = besideList ? 16 : ConversationPage.inset
            VStack(spacing: 0) {
                if !expanded {
                    ReplyOriginal(session: session, inset: inset, limit: original, source: source,
                                  failure: failure, retry: { retry &+= 1 }, visibleHeader: $visibleHeader, placed: $placed)
                        .frame(maxHeight: original)
                        .fixedSize(horizontal: false, vertical: true)
                        .clipped()
                }
                if placed || expanded {
                    composer(height: editor, inset: inset, showsBack: showsBack,
                             headerVisible: !expanded && source.map { ReplyBoundary($0.message) == visibleHeader } == true)
                }
            }
            .frame(maxWidth: expanded ? 920 : besideList ? 640 + 2 * inset : ConversationPage.width)
            .padding(.horizontal, besideList ? 8 : ConversationPage.margin)
            .padding(.top, top)
            .frame(width: area.size.width, height: area.size.height, alignment: .top)
            .overlay(alignment: .topLeading) {
                if showsBack {
                    let saving = session.draft.revision > 0
                    let back = session.draftOrigin != nil ? "Back to Drafts" : (saving ? "Save & close" : "Back to message")
                    let hint = session.draftOrigin != nil ? "Save and return to Drafts" : (saving ? "Save and close reply" : back)
                    Button { session.finish(discard: false, in: model) } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                            Text(back).font(.system(size: 13, weight: .medium))
                            KeyCap("Esc").opacity(0.72)
                        }
                        .foregroundStyle(MailColor.read)
                        .padding(.horizontal, 8).frame(height: 28).contentShape(Rectangle())
                    }
                    .buttonStyle(QuietButton())
                    .accessibilityLabel(hint)
                    .help(hint + "  Esc")
                    .accessibilityIdentifier("reply.back")
                    .frame(height: top)
                    .padding(.leading, besideList ? 14 : navigationInset)
                }
            }
        }
        .background(MailColor.paper)
        .accessibilityAddTraits(.isModal)
    }

    var body: some View {
        Group {
            if let inReader {
                inline(height: inReader)
            } else {
                detached
            }
        }
        .task(id: [session.replyVersion, retry]) {
            failure = nil
            source = nil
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
    struct Fit: Equatable {
        let content: CGFloat
        let viewport: CGFloat

        var overflows: Bool { ReplyScroll.overflows(height: content, limit: viewport, padding: 10) }

        // Wait for a full measurement before adding the button. Keep its
        // space when history changes but the message still needs paging.
        // Removing it for a single layout pass changes the scroll target twice.
        func needsPaging(for height: CGFloat?) -> Bool {
            guard let height, overflows else { return false }
            return ReplyScroll.overflows(height: height, limit: viewport, padding: 10)
        }
    }

    static func overflows(height: CGFloat, limit: CGFloat, padding: CGFloat) -> Bool {
        limit > 0 && height > limit + padding + 1
    }

    static func next(height: CGFloat, viewport: CGRect, padding: CGFloat) -> CGFloat? {
        let travel = height - viewport.height
        guard viewport.height > 0, travel > 0, viewport.maxY < height - padding - 1 else { return nil }
        return min(1, (max(0, viewport.minY) + viewport.height * 0.8) / travel)
    }
}

struct ReplyPageButton: View {
    static let height: CGFloat = 28

    static var fade: some View {
        LinearGradient(colors: [MailColor.paper.opacity(0), MailColor.paper],
                       startPoint: .top, endPoint: .bottom)
            .frame(height: 14)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }

    let scroll: ScrollViewProxy
    let next: CGFloat
    let inset: CGFloat

    var body: some View {
        Button {
            scroll.scrollTo("reply.content", anchor: UnitPoint(x: 0, y: next))
        } label: {
            HStack(spacing: 4) {
                Text("Read more")
                Image(systemName: "chevron.down").imageScale(.small)
            }
            .font(.system(size: 12, weight: .medium))
            .padding(.leading, 10).padding(.trailing, inset / 2)
            .frame(height: Self.height)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain).foregroundStyle(MailColor.read)
        .help("Continue reading the original message").accessibilityLabel("Read more of the original message")
        .desktopIdentifier("reply.continue")
    }
}

private struct ReplyOriginal: View {
    @Environment(Workspace.self) private var model
    let session: EditorSession
    let inset: CGFloat
    let limit: CGFloat
    private var compact: Bool { limit < 260 }
    let source: EditorSession.ReplySource?
    let failure: ReplyReadFailure?
    let retry: () -> Void
    @Binding var visibleHeader: ReplyBoundary?
    @Binding var placed: Bool
    @State private var contentHeight: CGFloat?
    @State private var bannerHeight: CGFloat = 0
    @State private var viewport = CGRect.zero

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
        // Decide whether to reserve the paging strip using the available space
        // before the strip is added. Scrolling to the end must not resize the page.
        let available = max(0, limit - ((source?.newer ?? 0) > 0 ? bannerHeight : 0))
        let height = contentHeight ?? available
        let overflows = ReplyScroll.overflows(height: height, limit: available, padding: padding)
        let nextPage = overflows ? ReplyScroll.next(height: height, viewport: viewport, padding: padding) : nil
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
                    MessageCard(record: record, identifyLatest: (expanded || preview != nil) && source.newer == 0,
                                identifyEarlier: source.newer > 0, replyTarget: true)
                        .accessibilityIdentifier("reply.original")
                        .onGeometryChange(for: ReplyBoundary?.self) { message in
                            guard let viewport = message.bounds(of: .scrollView),
                                  viewport.minY <= 1, viewport.maxY >= min(26, message.size.height) else { return nil }
                            return boundary
                        } action: { visibleHeader = $0 }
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
            .onGeometryChange(for: CGRect.self) { content in
                content.bounds(of: .scrollView) ?? .zero
            } action: { viewport = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .overlay(alignment: .bottom) {
            if nextPage != nil {
                ReplyPageButton.fade
            }
        }
        .padding(.bottom, overflows ? ReplyPageButton.height : 0)
        .frame(idealHeight: height)
        .overlay(alignment: .bottomTrailing) {
            if let nextPage {
                ReplyPageButton(scroll: scroll, next: nextPage, inset: inset)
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
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { bannerHeight = $0 }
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
