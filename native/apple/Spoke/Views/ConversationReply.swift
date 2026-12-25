#if os(macOS)
import SwiftUI

/// Keep one editor, text view and undo history as the reply expands. Load the
/// exact message being answered, including when a draft reopens from Drafts.
struct ConversationReply: View {
    let session: EditorSession
    let thread: String
    @Environment(\.locale) private var locale
    private var expanded: Bool { session.expandedReply }
    @State private var source: EditorSession.ReplySource?
    @State private var failure: ReplyReadFailure?
    @State private var retry: UInt64 = 0

    static func editorHeight(in height: CGFloat, comparing: Bool) -> CGFloat {
        // Leave the corrected lines visible as well as the previous quote
        // when opening the history in a short reply.
        min(height, max(332, min(550, floor(height * (comparing ? 0.41 : 0.5)))))
    }

    var body: some View {
        GeometryReader { area in
            let columns = InboxColumns(width: area.size.width, locale: locale)
            let comparing = source.map { $0.earlier > 0 && session.expandedHistory == ReplyBoundary($0.message) } ?? false
            let originalHeight = expanded ? 0 : max(0, area.size.height - Self.editorHeight(in: area.size.height, comparing: comparing))
            VStack(spacing: 0) {
                if originalHeight > 0 {
                    ReplyOriginal(session: session, columns: columns, compact: originalHeight < 290,
                                  source: source, failure: failure, retry: { retry &+= 1 })
                        .frame(height: originalHeight)
                        .clipped()
                        .overlay(alignment: .bottom) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                }
                ComposeHost(session: session)
                    .environment(\.inlineReply, InlineReplyLayout(expanded: expanded, leading: columns.subject,
                        senderLeading: columns.sender, originalSubject: source?.message.subject) {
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

private struct ReplyOriginal: View {
    let session: EditorSession
    let columns: InboxColumns
    let compact: Bool
    let source: EditorSession.ReplySource?
    let failure: ReplyReadFailure?
    let retry: () -> Void
    @State private var filesOpen = false

    var body: some View {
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
                    MessageCard(record: record, showsAttachments: false)
                        .environment(\.inboxColumns, columns)
                        .accessibilityIdentifier("reply.original")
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
            .frame(maxWidth: 640, alignment: .leading)
            .padding(.leading, columns.subject).padding(.trailing, columns.trailing)
            .padding(.top, compact ? 8 : 18).padding(.bottom, 26)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollIndicatorsFlash(trigger: source?.message.id)
        .safeAreaInset(edge: .top, spacing: 0) {
            if let source, source.newer > 0 {
                NewerMail(count: source.newer) { session.reading = .conversation }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, columns.subject).padding(.vertical, 6)
                    .background(MailColor.paper)
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if let record = source?.message, !record.attachments.isEmpty {
                // A long original must not hide the file the writer is answering.
                Group {
                    if record.attachments.count == 1 {
                        MessageAttachments(record: record)
                    } else {
                        Button { filesOpen = true } label: {
                            Label("\(record.attachments.count) attachments", systemImage: "paperclip")
                                .font(.callout.weight(.medium)).frame(minHeight: 32)
                        }
                        .buttonStyle(.plain)
                        .popover(isPresented: $filesOpen) {
                            ScrollView {
                                MessageAttachments(record: record).frame(maxWidth: .infinity, alignment: .leading).padding()
                            }
                            .frame(width: 390, height: min(340, CGFloat(record.attachments.count) * 47 + 24))
                        }
                    }
                }
                .id(record.id)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .leading) {
                    HStack(spacing: 26) {
                        EnvelopeClock(message: record, columns: columns)
                        Text(verbatim: record.sender)
                            .font(.caption).foregroundStyle(MailColor.secondary)
                            .lineLimit(1).truncationMode(.tail)
                            .frame(width: columns.senderWidth, alignment: .leading)
                    }
                    .offset(x: columns.time - columns.subject)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("Attachment from \(record.sender), \(record.date.formatted(date: .complete, time: .shortened))")
                }
                .padding(.leading, columns.subject).padding(.trailing, columns.trailing)
                .padding(.vertical, 4)
                .background(MailColor.paper)
                .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
            }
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
