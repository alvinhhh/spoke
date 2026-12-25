import SwiftUI

enum ReplyReading: String, Identifiable {
    case original, conversation
    var id: Self { self }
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
    @State private var source: EditorSession.ReplySource?
    @State private var failure: ReplyReadFailure?
    @State private var retry = 0

    var body: some View {
        SheetFrame(mode == .original ? "Original message" : "Conversation", done: { dismiss() }) {
            switch mode {
            case .original: original
            case .conversation:
                ReplyConversation(session: session)
                    .safeAreaInset(edge: .top, spacing: 0) {
                        HStack {
                            Button("Show original") { mode = .original }
                                .buttonStyle(.borderless).touchTarget()
                                .accessibilityHint("The message being answered")
                            Spacer()
                            Text("Newest first").foregroundStyle(MailColor.secondary)
                        }
                        .font(.callout)
                        .padding(.horizontal, 18).padding(.vertical, 6)
                        .background(MailColor.paper)
                        .overlay(alignment: .bottom) { Divider() }
                    }
            }
        }
        .background(MailColor.paper)
    }

    private var original: some View {
        Group {
            if let source {
                let message = source.message
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if source.newer > 0 {
                            NewerMail(count: source.newer) { mode = .conversation }
                        }
                        Text(verbatim: message.subject.isEmpty ? "(No subject)" : message.subject)
                            .font(.title3.weight(.semibold))
                        MessageCard(record: message)
                        if source.newer == 0 {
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
                    if failure.canReview {
                        Button("Review conversation") { mode = .conversation }
                    } else {
                        Button("Try again") { retry += 1 }
                    }
                }.padding()
            } else {
                ProgressView("Opening original…")
            }
        }
        .task(id: [session.replyVersion, UInt64(retry)]) {
            failure = nil
            do {
                source = try await session.original()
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

private struct ReplyConversation: View {
    let session: EditorSession
    @State private var page: ReplyPage?
    @State private var failure: String?
    @State private var version: UInt64?
    @State private var path: [ReplyBoundary] = []
    @State private var attempt = 0

    var body: some View {
        VStack(spacing: 0) {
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
                    Button("Try again", action: reload)
                }.padding()
            } else {
                ProgressView("Opening conversation…")
            }
        }
        .task(id: attempt) {
            let start = session.replyVersion
            do {
                let result = try await session.conversation(before: path.last)
                version = start
                page = result
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled else { return }
                switch (error as? MailFailure)?.code {
                case "unavailable": failure = "No messages are available on this device."
                case "conflict": failure = "The conversation changed. Reload to see the latest messages."
                default: failure = "Couldn’t open the conversation."
                }
            }
        }
    }

    private func messages(_ page: ReplyPage) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                ForEach(Array(page.messages.enumerated()), id: \.element.id) { index, message in
                    if index != 0 { Divider() }
                    if index == 0 || page.messages[index - 1].subject != message.subject {
                        Text(verbatim: message.subject.isEmpty ? "(No subject)" : message.subject)
                            .font(.headline).accessibilityAddTraits(.isHeader)
                    }
                    MessageCard(record: message)
                }
            }
            .textSelection(.enabled)
            .frame(maxWidth: 620, alignment: .leading)
            .frame(maxWidth: .infinity)
            .padding(20)
        }
        .id(attempt)
        .safeAreaInset(edge: .bottom, spacing: 0) {
            if version == session.replyVersion, !path.isEmpty || page.more {
                HStack {
                    if !path.isEmpty {
                        Button("Newer messages") {
                            path.removeLast()
                            load()
                        }
                    }
                    Spacer()
                    if page.more, let last = page.messages.last {
                        Button("Older messages") {
                            path.append(ReplyBoundary(last))
                            load()
                        }
                    }
                }
                .buttonStyle(.borderless)
                .padding(14)
                .background(MailColor.paper)
                .overlay(alignment: .top) { Divider() }
            }
        }
    }

    private func reload() {
        path = []
        load()
    }

    private func load() {
        page = nil
        failure = nil
        version = nil
        attempt += 1
    }
}
