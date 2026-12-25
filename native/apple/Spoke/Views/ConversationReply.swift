#if os(macOS)
import SwiftUI

/// Keep one editor, text view and undo history as the reply expands. Load the
/// exact message being answered, including when a draft reopens from Drafts.
struct ConversationReply: View {
    let session: EditorSession
    let thread: String
    @Environment(\.locale) private var locale
    private var expanded: Bool { session.expandedReply }

    static func editorHeight(in height: CGFloat) -> CGFloat {
        min(height, max(342, min(550, floor(height * 0.5))))
    }

    var body: some View {
        GeometryReader { area in
            let columns = InboxColumns(width: area.size.width, locale: locale)
            let originalHeight = expanded ? 0 : max(0, area.size.height - Self.editorHeight(in: area.size.height))
            VStack(spacing: 0) {
                ReplyOriginal(session: session, thread: thread, columns: columns, compact: originalHeight < 290)
                    .frame(height: originalHeight)
                    .clipped()
                    .allowsHitTesting(!expanded)
                    .accessibilityHidden(expanded)
                    .overlay(alignment: .bottom) {
                        if !expanded { Rectangle().fill(MailColor.line).frame(height: 0.5) }
                    }
                ComposeHost(session: session)
                    .environment(\.inlineReply, InlineReplyLayout(expanded: expanded, leading: columns.subject, senderLeading: columns.sender) {
                        session.expandedReply.toggle()
                    })
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(MailColor.paper.ignoresSafeArea())
        .accessibilityAddTraits(.isModal)
    }
}

private struct ReplyOriginal: View {
    let session: EditorSession
    let thread: String
    let columns: InboxColumns
    let compact: Bool
    @Environment(Workspace.self) private var model
    @State private var source: EditorSession.ReplySource?
    @State private var failure: String?
    @State private var retry = 0
    @State private var filesOpen = false

    private struct Revision: Equatable {
        let id: String
        let version: String
    }

    private var revisions: [Revision] {
        model.messages.compactMap {
            guard $0.accountId == session.account.id, $0.threadId == thread, $0.folder != "drafts" else { return nil }
            return Revision(id: $0.id, version: $0.revision)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: compact ? 8 : 17) {
                if let source {
                    let record = source.message
                    Text(verbatim: record.subject.isEmpty ? "(No subject)" : record.subject)
                        .font(.system(size: compact ? 18 : 22, weight: .semibold))
                        .foregroundStyle(MailColor.ink).textSelection(.enabled)
                        .accessibilityAddTraits(.isHeader)
                    if source.newer > 0 {
                        Text(source.newer == 1 ? "1 newer message in this conversation" :
                             "\(source.newer) newer messages in this conversation")
                            .font(.callout.weight(.medium)).foregroundStyle(MailColor.secondary)
                    }
                    MessageCard(record: record, showsAttachments: false)
                        .environment(\.inboxColumns, columns)
                        .accessibilityIdentifier("reply.original")
                } else if let failure {
                    Text(failure).foregroundStyle(MailColor.secondary)
                    Button("Try again") { retry += 1 }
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
                .padding(.leading, columns.subject).padding(.trailing, columns.trailing)
                .padding(.vertical, 4)
                .background(MailColor.paper)
                .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
            }
        }
        .task(id: revisions + [Revision(id: session.id, version: String(retry))]) {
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
                failure = (error as? MailFailure)?.code == "conflict"
                    ? "The original message changed. Check the conversation before sending."
                    : "The original message is unavailable. Check the conversation before sending."
            }
        }
    }
}
#endif
