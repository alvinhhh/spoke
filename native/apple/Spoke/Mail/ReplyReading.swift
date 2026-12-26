import SwiftUI

enum ReplyReading: Hashable, Identifiable {
    case original, conversation, earlier(ReplyBoundary)
    var id: Self { self }

    var earlierThan: ReplyBoundary? {
        if case let .earlier(boundary) = self { return boundary }
        return nil
    }
}

struct ReplyBoundary: Hashable, Sendable {
    let id: String
    let at: Int64

    init(_ message: MailMessage) {
        id = message.id
        at = message.at
    }
}

extension MailMessage {
    var reviewable: Bool {
        folder != "drafts" && !id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && bcc?.isEmpty != false && attachments.allSatisfy { $0.data.isEmpty }
    }
}

struct ReplyPage: Decodable, Sendable {
    let messages: [MailMessage]
    let more: Bool

    func validate(for key: MailKey, before cursor: ReplyBoundary?) throws {
        guard (1...8).contains(messages.count) else { throw MailFailure(code: "conflict") }
        var seen = Set<String>()
        var previous = cursor
        for message in messages {
            guard message.accountId == key.accountId, message.threadId == key.threadId else {
                throw MailFailure(code: "wrongAccount")
            }
            guard message.reviewable, seen.insert(message.id).inserted, message.id != cursor?.id else {
                throw MailFailure(code: "conflict")
            }
            if let previous {
                guard message.at < previous.at ||
                        (message.at == previous.at && message.id.utf8.lexicographicallyPrecedes(previous.id.utf8)) else {
                    throw MailFailure(code: "conflict")
                }
            }
            previous = ReplyBoundary(message)
        }
    }
}

extension EditorSession {
    func conversation(before cursor: ReplyBoundary? = nil) async throws -> ReplyPage {
        guard let replyThread, draft.threadId == replyThread, draft.id == id, draft.accountId == account.id else {
            throw MailFailure(code: "unavailable")
        }
        let key = MailKey(accountId: account.id, threadId: replyThread)
        let page: ReplyPage = try await engine.call(.init(op: "replyConversation",
            accountId: account.id, threadId: replyThread, messageId: cursor?.id, draftId: id), lane: .read)
        try Task.checkCancellation()
        guard draft.threadId == replyThread, draft.id == id, draft.accountId == account.id else {
            throw MailFailure(code: "conflict")
        }
        try page.validate(for: key, before: cursor)
        return page
    }
}

struct ReplyReadFailure {
    let message: String
    let canReview: Bool

    init(_ error: Error) {
        switch (error as? MailFailure)?.code {
        case "unavailable":
            message = "Couldn’t identify the original message."
            canReview = true
        case "conflict":
            message = "The original message changed."
            canReview = true
        default:
            message = "Couldn’t open the original message."
            canReview = false
        }
    }
}

struct ReplyReader: View {
    let session: EditorSession
    @State var mode: ReplyReading
    @Environment(\.dismiss) private var dismiss
    @State private var source: (version: UInt64, value: EditorSession.ReplySource)?
    @State private var returning = false
    @State private var failure: ReplyReadFailure?
    @State private var retry = 0
    @State private var position = ReplyPosition()

    var body: some View {
        SheetFrame(mode == .original ? "Original message" : "Conversation",
                   doneTitle: "Back to draft", done: { dismiss() }) {
            switch mode {
            case .original:
                VStack(spacing: 0) {
                    if returning {
                        Button("Back to conversation") { mode = .conversation }
                            .buttonStyle(.borderless).touchTarget()
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 18).padding(.vertical, 4)
                        Divider()
                    }
                    original.frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            case .conversation, .earlier:
                ReplyConversation(session: session, earlierThan: mode.earlierThan, position: $position) {
                    returning = true
                    mode = .original
                }
            }
        }
        .background(MailColor.paper)
    }

    private var original: some View {
        Group {
            if let snapshot = source, snapshot.version == session.replyVersion {
                let source = snapshot.value
                let message = source.message
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if source.newer > 0 {
                            NewerMail(count: source.newer) {
                                position = ReplyPosition()
                                mode = .conversation
                            }
                        }
                        Text(verbatim: message.subject.isEmpty ? "(No subject)" : message.subject)
                            .font(.title3.weight(.semibold))
                        MessageCard(record: message, identifyLatest: source.newer == 0, identifyEarlier: source.newer > 0)
                        if source.newer == 0 && !returning {
                            Button("Review conversation") { mode = .conversation }
                                .buttonStyle(.borderless).padding(.top, 8)
                        }
                    }
                    .textSelection(.enabled)
                    .frame(maxWidth: 620, alignment: .leading)
                    .frame(maxWidth: .infinity)
                    .padding(20)
                }
            } else if let failure {
                VStack(spacing: 15) {
                    Text(failure.message).foregroundStyle(MailColor.secondary)
                    if failure.canReview && !returning {
                        Button("Review conversation") { mode = .conversation }
                    } else if !failure.canReview {
                        Button("Try again") { retry += 1 }
                    }
                }.padding()
            } else {
                ProgressView("Opening original…")
            }
        }
        .task(id: [session.replyVersion, UInt64(retry)]) {
            let version = session.replyVersion
            failure = nil
            do {
                let result = try await session.original()
                try Task.checkCancellation()
                guard version == session.replyVersion else { return }
                source = (version, result)
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, version == session.replyVersion else { return }
                source = nil
                failure = ReplyReadFailure(error)
            }
        }
    }
}

struct NewerMail: View {
    let count: Int
    let review: () -> Void

    var body: some View {
        Button(action: review) {
            Label(count == 1 ? "1 newer message" : "\(count) newer messages", systemImage: "arrow.up.message")
                .font(.callout.weight(.medium))
        }
        .buttonStyle(.borderless)
        .accessibilityHint("Review conversation")
    }
}

/// A page cursor is the last message on the preceding page. Keep only these
/// keys and the last visible message, so switching to the original needs no
/// second in-memory copy of the conversation.
struct ReplyPosition {
    private(set) var cursors: [ReplyBoundary] = []
    var visible: String?
    var before: ReplyBoundary? { cursors.last }

    mutating func older(_ page: ReplyPage) {
        guard page.more, let last = page.messages.last else { return }
        cursors.append(ReplyBoundary(last))
        visible = nil
    }

    mutating func newer() {
        guard let previous = cursors.popLast() else { return }
        visible = previous.id
    }

    mutating func start(_ page: ReplyPage, earlierThan target: ReplyBoundary?) {
        if let visible, page.messages.contains(where: { $0.id == visible }) { return }
        visible = nil
        // Keep the original in this page so a short exchange fits on one
        // screen. Never use an earlier-message shortcut after a new arrival.
        if before == nil, let target, let first = page.messages.first, ReplyBoundary(first) == target {
            visible = page.messages.dropFirst().first?.id
        }
    }
}

private struct ReplyConversation: View {
    let session: EditorSession
    let earlierThan: ReplyBoundary?
    @Binding var position: ReplyPosition
    let showOriginal: () -> Void
    @State private var page: ReplyPage?
    @State private var failure: String?
    @State private var version: UInt64?
    @State private var attempt = 0
    @State private var restart = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Button("Show original", action: showOriginal)
                    .accessibilityHint("The message being answered")
                    .touchTarget()
                Spacer()
                if version == session.replyVersion, position.before != nil {
                    Button("Newer messages") {
                        position.newer()
                        load()
                    }.touchTarget()
                }
            }
            .buttonStyle(.borderless)
            .font(.callout)
            .padding(.horizontal, 18).padding(.vertical, 4)
            Divider()
            if let version, version != session.replyVersion {
                Button("Conversation changed. Show latest messages", action: reload)
                    .buttonStyle(.borderless).padding(10)
                Divider()
            }
            if let page {
                messages(page)
            } else if let failure {
                VStack(spacing: 15) {
                    Text(failure).foregroundStyle(MailColor.secondary)
                    Button(restart ? "Show latest messages" : "Try again") {
                        if restart { reload() } else { load() }
                    }.touchTarget()
                }.padding().frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView("Opening conversation…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .task(id: attempt) {
            let start = session.replyVersion
            do {
                let result = try await session.conversation(before: position.before)
                try Task.checkCancellation()
                version = start
                position.start(result, earlierThan: attempt == 0 ? earlierThan : nil)
                page = result
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                switch (error as? MailFailure)?.code {
                case "unavailable":
                    restart = position.before != nil
                    failure = "No messages are available on this device."
                case "conflict":
                    restart = true
                    failure = "The conversation changed."
                default: failure = "Couldn’t open the conversation."
                }
            }
        }
    }

    private func messages(_ page: ReplyPage) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                ForEach(Array(page.messages.enumerated()), id: \.element.id) { index, message in
                    VStack(alignment: .leading, spacing: 10) {
                        if index != 0 { Divider() }
                        if index == 0 || page.messages[index - 1].subject != message.subject {
                            Text(verbatim: message.subject.isEmpty ? "(No subject)" : message.subject)
                                .font(.headline).accessibilityAddTraits(.isHeader)
                        }
                        let first = index == 0 && position.before == nil
                        let parent = version == session.replyVersion && session.replyTarget?.matches(message) == true
                        MessageCard(record: message, identifyLatest: first && version == session.replyVersion,
                                    identifyEarlier: !first, replyTarget: parent)
                    }
                    // Keep insets inside each scroll target. Jumping to an earlier
                    // message can scroll past padding on the surrounding stack.
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 20)
                    .padding(.top, index == 0 ? 20 : 0)
                    .padding(.bottom, index == page.messages.count - 1 ? 20 : 0)
                    .id(message.id)
                }
            }
            .scrollTargetLayout()
            .textSelection(.enabled)
            .frame(maxWidth: 660, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .scrollPosition(id: $position.visible, anchor: .top)
        .id(attempt)
        .onAppear {
            if attempt > 0, let first = page.messages.first, let last = page.messages.last {
                let range = first.id == last.id ? first.date.formatted() :
                    first.date.formatted() + " to " + last.date.formatted()
                AccessibilityNotification.Announcement("Conversation, " + range).post()
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if version == session.replyVersion && page.more {
                Button("Older messages") {
                    position.older(page)
                    load()
                }
                .buttonStyle(.borderless).touchTarget()
                .frame(maxWidth: .infinity)
                .padding(8)
                .background(MailColor.paper)
                .overlay(alignment: .top) { Divider() }
            }
        }
    }

    private func reload() {
        position = ReplyPosition()
        load()
    }

    private func load() {
        page = nil
        failure = nil
        restart = false
        version = nil
        attempt += 1
    }
}

#if os(iOS)
/// A single received text file. The version refers to the cached attachment, never a local path.
struct ReceivedPreview: Hashable, Sendable, Identifiable, CustomStringConvertible {
    let key: MailKey
    let message, version, name: String
    var id: Self { self }
    var description: String { "ReceivedPreview(<redacted>)" }
}

/// This sits below the editable body and stays out of the outgoing message.
struct ReplyExcerpt: View {
    let target: ReplyTarget
    let open: () -> Void
    let review: (() -> Void)?
    let availableHeight: CGFloat

    @Environment(EditorSession.self) private var session: EditorSession?
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.locale) private var locale
    @State private var preview: ReceivedPreview?
    @State private var openAfterPreview = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: open) {
                VStack(alignment: .leading, spacing: 5) {
                    let lead = target.newer == 0 ? "Latest from " : "Replying to "
                    let sender = Text(verbatim: lead + "\u{2068}\(target.sender)\u{2069}")
                        .fontWeight(.medium).foregroundStyle(MailColor.ink)
                    let time = HStack(spacing: 6) {
                        Text(verbatim: target.time(locale)).monospacedDigit()
                        Image(systemName: "chevron.forward").imageScale(.small).accessibilityHidden(true)
                    }
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            sender.fixedSize(horizontal: true, vertical: false)
                            Spacer(minLength: 0)
                            time.fixedSize()
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            sender.lineLimit(typeSize.isAccessibilitySize ? 3 : 2)
                            time
                        }
                    }
                    if let address = target.address {
                        Text(verbatim: "\u{2068}\(address)\u{2069}")
                            .lineLimit(typeSize.isAccessibilitySize ? 3 : 1)
                            .truncationMode(.middle)
                    }
                    if target.partial {
                        Text("Part of this message is unavailable.").font(.subheadline.weight(.medium))
                    }
                    if !target.excerpt.isEmpty {
                        Text(verbatim: target.excerpt)
                            .font(.subheadline)
                            .lineLimit(typeSize.isAccessibilitySize ? 2 : (availableHeight < 540 ? 3 : 8))
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .foregroundStyle(MailColor.read)
                .padding(.vertical, 7)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .accessibilityIdentifier("compose.source")
            .accessibilityHint("Show the message this draft replies to")
            if target.attachmentCount > 0 || target.newer > 0 || target.earlier > 0 {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 16) { references }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: 0) { references }
                }
                .fontWeight(.medium)
                .foregroundStyle(MailColor.ink)
            }
        }
        .buttonStyle(.plain)
        .font(.footnote)
        .multilineTextAlignment(.leading)
        .padding(.leading, 12)
        .overlay(alignment: .leading) { Rectangle().fill(MailColor.secondary.opacity(0.5)).frame(width: 2) }
        .fixedSize(horizontal: false, vertical: true)
        .sheet(item: $preview, onDismiss: {
            if openAfterPreview {
                openAfterPreview = false
                open()
            }
        }) { file in
            if let session {
                ReceivedPreviewSheet(file: file, session: session) {
                    openAfterPreview = true
                    preview = nil
                }
            }
        }
    }

    @ViewBuilder private var references: some View {
        if target.attachmentCount > 0 {
            let name = target.attachmentName ?? (target.attachmentCount == 1 ? "1 attachment" : "\(target.attachmentCount) attachments")
            let file = session == nil ? nil : target.preview
            Button {
                if let file { preview = file } else { open() }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: file == nil ? "paperclip" : "doc.text.magnifyingglass")
                    Text(verbatim: name).lineLimit(2).truncationMode(.middle)
                }
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityLabel(Text(verbatim: (file == nil ? "Show " : "Preview ") + name))
            .accessibilityHint(file == nil ? "Show attachments in the original message" : "Preview the received file")
            .accessibilityIdentifier("compose.receivedFile")
        }
        if let review, target.newer > 0 || target.earlier > 0 {
            let label = target.newer > 0
                ? (target.newer == 1 ? "1 newer message" : "\(target.newer) newer messages")
                : (target.earlier == 1 ? "1 earlier message" : "\(target.earlier) earlier messages")
            Button {
                if let session, target.newer == 0, session.replyTarget == target {
                    session.reading = .earlier(target.boundary)
                } else { review() }
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: target.newer > 0 ? "arrow.up.message" : "clock.arrow.circlepath")
                    Text(verbatim: label)
                }
                .frame(minHeight: 44).contentShape(Rectangle())
            }
            .accessibilityHint("Review conversation")
            .accessibilityIdentifier("compose.related")
        }
    }
}

private struct ReceivedPreviewSheet: View {
    let file: ReceivedPreview
    let session: EditorSession
    let showOriginal: () -> Void
    @State private var text: String?
    @State private var failed = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Group {
            if let text, session.replyTarget?.preview == file {
                TextAttachmentPreview(filename: file.name, text: text)
            } else {
                SheetFrame(file.name, done: { dismiss() }) {
                    if failed || session.replyTarget?.preview != file {
                        VStack(spacing: 12) {
                            Text("Can’t preview this file.").foregroundStyle(MailColor.secondary)
                            Button("Show original", action: showOriginal).touchTarget()
                        }.padding()
                    } else {
                        ProgressView("Opening attachment…")
                    }
                }
            }
        }
        .task(id: file) {
            do { text = try await session.previewReceived(file) }
            catch { if !Task.isCancelled { failed = true } }
        }
    }
}
#endif
