import SwiftUI
import Observation

@MainActor @Observable
final class EditorSession: Identifiable {
    nonisolated let id: String
    let engine: MailEngine
    let account: MailAccount
    let sender: String
    var draft: ComposeDraft
    var status = ComposerStatus()
    var busy = false
    var source: MailMessage?
    var failure: String?
    var submitted = false
    var inOutbox: Bool { !status.outbox.allowsEditing }
    private var pending: ComposeDraft?
    private var lastSaved: Int64?
    private var proposalId: String?
    private var proposalSources = [MailMessage]()
    @ObservationIgnored private var writer: Task<Void, Never>?
    @ObservationIgnored private var requestID: UUID?

    init(engine: MailEngine, draft: ComposeDraft, account: MailAccount, sender: String, existing: Bool) {
        id = draft.id
        self.engine = engine
        self.account = account
        self.sender = sender
        self.draft = draft
        if existing { lastSaved = draft.revision; status.save = .saved }
    }

    func autosave(_ snapshot: ComposeDraft) {
        guard id == snapshot.id, snapshot.accountId == account.id, snapshot.revision == draft.revision,
              !inOutbox, lastSaved != snapshot.revision else { return }
        pending = snapshot
        status.save = .saving
        guard writer == nil else { return }
        writer = Task {
            defer { writer = nil }
            while let next = pending {
                pending = nil
                do {
                    let saved: ComposeDraft = try await engine.call(.init(op: "save", draft: next), lane: .write)
                    guard saved.id == id && saved.accountId == account.id && saved.revision == next.revision else {
                        throw MailFailure(code: "conflict")
                    }
                    lastSaved = saved.revision
                    if draft.revision == lastSaved { status.save = .saved }
                } catch {
                    if pending == nil { status.save = .failed("Couldn’t save changes. Keep this window open and retry.") }
                }
            }
        }
    }

    func flush() async throws {
        guard !inOutbox else { return }
        autosave(draft)
        await writer?.value
        guard draft.revision == lastSaved else { throw MailFailure(code: "conflict") }
    }

    func queue(_ snapshot: ComposeDraft) async throws {
        guard !busy, !inOutbox, snapshot == draft else { throw MailFailure(code: "conflict") }
        busy = true
        defer { busy = false }
        try await flush()
        guard draft == snapshot else { throw MailFailure(code: "conflict") }
        let result: MailQueue = try await engine.call(.init(op: "queue", draft: snapshot), lane: .write)
        guard result.draftId == id && result.accountId == account.id else { throw MailFailure(code: "uncertain") }
        if result.state == "submitted" {
            submitted = true
            cancelSuggestion()
            return
        }
        status.outbox = snapshot.sendAt == nil ? .queued(until: result.date) : .scheduled(for: result.date)
        cancelSuggestion()
    }

    func reconcile(_ outbox: [MailQueue]) {
        guard inOutbox, !busy else { return }
        guard let item = outbox.first(where: { $0.draftId == id && $0.accountId == account.id }) else {
            submitted = true
            return
        }
        switch item.state {
        case "uncertain": status.outbox = .unconfirmed
        case "sending": status.outbox = .sending
        case "failed":
            failure = "Couldn’t send. Return to the outbox to edit this message."
            submitted = true
        default: break
        }
    }

    func cancel() async throws {
        guard !busy, inOutbox else { throw MailFailure(code: "conflict") }
        busy = true
        defer { busy = false }
        let restored: ComposeDraft = try await engine.call(.init(op: "cancelSend", accountId: account.id, draftId: id), lane: .write)
        guard restored.id == id && restored.accountId == account.id && restored.revision == draft.revision else {
            throw MailFailure(code: "conflict")
        }
        submitted = false
        status = ComposerStatus(save: .saved)
    }

    func finish(discard: Bool, in workspace: Workspace) {
        guard !busy else { return }
        busy = true
        cancelSuggestion()
        Task {
            defer { busy = false }
            do {
                if discard {
                    guard !inOutbox else { throw MailFailure(code: "conflict") }
                    await writer?.value
                    try await engine.perform(.init(op: "discard", accountId: account.id, draftId: id))
                } else if !inOutbox && (draft.revision > 0 || lastSaved != nil) {
                    try await flush()
                }
                workspace.closeEditor(id)
            } catch { failure = "Couldn’t finish saving. Keep the draft open and retry." }
        }
    }

    func cancelSuggestion() {
        requestID = nil
        if let proposalId {
            Task { try? await engine.perform(.init(op: "cancelSuggestion", accountId: account.id, proposalId: proposalId)) }
        }
        proposalId = nil
        proposalSources = []
    }

    func propose(_ request: SuggestionRequest) async throws -> AsyncThrowingStream<SuggestionEvent, Error> {
        guard request.draftId == id, request.threadId == draft.threadId, request.accountId == account.id, !inOutbox,
              request.text == MessageBody(draft.body).message, request.subject == draft.subject else {
            throw MailFailure(code: "conflict")
        }
        let instruction: String
        switch request.action {
        case .shorten, .expand: instruction = request.action.rawValue
        case .changeTone, .write: instruction = request.instruction
        case .translate: instruction = "translate " + request.instruction
        }
        cancelSuggestion()
        requestID = request.id
        var snapshot = draft
        snapshot.attachments.removeAll()
        let result: MailProposal = try await engine.call(.init(op: "suggest", accountId: account.id, threadId: snapshot.threadId,
                                                            draft: snapshot, instruction: instruction))
        guard !Task.isCancelled, requestID == request.id, result.revision == snapshot.revision else { throw CancellationError() }
        proposalId = result.proposalId
        var records = [MailMessage]()
        if let tid = snapshot.threadId {
            records = try await engine.call(.init(op: "thread", accountId: account.id, threadId: tid))
        }
        try Task.checkCancellation()
        guard requestID == request.id else { throw CancellationError() }
        let sources = records.filter { $0.accountId == account.id && $0.threadId == request.threadId && result.sourceIds.contains($0.id) }
        guard Set(sources.map(\.id)) == Set(result.sourceIds) else { throw MailFailure(code: "conflict") }
        proposalSources = sources
        return AsyncThrowingStream { continuation in
            continuation.yield(.text(result.message ?? MessageBody(result.text).message))
            for mail in sources {
                continuation.yield(.source(.init(messageId: mail.id, label: mail.sender + " · " + mail.date.formatted(date: .abbreviated, time: .shortened),
                                                  excerpt: String(mail.body.prefix(500)))))
            }
            continuation.finish()
        }
    }

    func checkSuggestion(_ request: UUID, _ snapshot: ComposeDraft, _ body: String) async throws {
        guard let proposalId, requestID == request, draft == snapshot, !inOutbox, !busy,
              !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw MailFailure(code: "conflict") }
        try await engine.perform(.init(op: "checkSuggestion", accountId: account.id, draft: snapshot, proposalId: proposalId))
        guard requestID == request, self.proposalId == proposalId, draft == snapshot, !inOutbox, !busy else {
            throw MailFailure(code: "conflict")
        }
    }

    func showSource(_ link: SuggestionSource) {
        source = proposalSources.first { $0.id == link.messageId && $0.accountId == account.id && $0.threadId == draft.threadId }
    }
}

struct ComposeHost: View {
    @Environment(Workspace.self) private var workspace
    @Bindable var session: EditorSession
    @State private var setup = false

    var body: some View {
        let account = session.account
        let enabled = workspace.enabledAI.contains(account.id)
        let identity = ComposerIdentity(accountId: account.id, label: account.shortName, name: account.name, address: session.sender)
        let snippets = [
            ComposerSnippet(id: "thanks", name: "Thank you", text: "Thanks for the update."),
            ComposerSnippet(id: "time", name: "Find a time", text: "What time works best for you?"),
            ComposerSnippet(id: "follow", name: "Follow up", text: "Just checking in. Is there anything else you need from me?")
        ]
        let signatures = account.signature.isEmpty ? [] : [
            ComposerSignature(id: account.id, accountId: account.id, name: account.shortName, text: account.signature, isDefault: true)
        ]
        let thread = workspace.messages.filter { $0.accountId == account.id && $0.threadId == session.draft.threadId }
        let version = thread.map { $0.id + "/" + $0.revision }.joined(separator: "|")
        let assistance = ComposerAssistance(access: .allowed(destination: "local templates", sharedContext: session.draft.threadId == nil ? nil : "this conversation"),
                                           threadVersion: version, request: session.propose,
                                           check: session.checkSuggestion, dismiss: session.cancelSuggestion)
        VStack(spacing: 0) {
            if account.sample || !enabled {
                HStack {
                    if account.sample { Label("Sample outbox · No delivery", systemImage: "tray").font(.caption).foregroundStyle(.secondary) }
                    Spacer()
                    if !enabled { Button("Set up AI") { setup = true }.buttonStyle(.borderless) }
                }.padding(.horizontal).padding(.vertical, 7)
                Divider()
            }
            ComposerView(draft: $session.draft, identities: [identity], snippets: snippets, signatures: signatures,
                         status: session.status, assistance: enabled ? assistance : .off,
                         actions: ComposerActions(autosave: session.autosave,
                            queueSend: { draft in
                                try await session.queue(draft)
                                try? await workspace.loadSideLists()
                            },
                            cancelSend: {
                                try await session.cancel()
                                try? await workspace.loadSideLists()
                            },
                            close: { session.finish(discard: false, in: workspace) },
                            discard: { _ in session.finish(discard: true, in: workspace) },
                            openSource: session.showSource))
        }
        .interactiveDismissDisabled()
        #if os(macOS)
        .frame(minWidth: 650, idealWidth: 860, minHeight: 540, idealHeight: 640)
        #endif
        .onChange(of: session.submitted) {
            if session.submitted {
                workspace.announce(session.failure ?? (account.sample ? "Moved to sample Sent" : "Submitted to provider"))
                workspace.closeEditor(session.id)
            }
        }
        .sheet(isPresented: $setup) { AISettings(account: account) }
        .sheet(item: $session.source) { record in
            SheetFrame("Source", done: { session.source = nil }) {
                ScrollView { MessageCard(record: record) }.padding()
            }
        }
        .alert("Draft", isPresented: Binding(get: { session.failure != nil }, set: { if !$0 { session.failure = nil } })) {
            Button("OK") { session.failure = nil }
        } message: { Text(session.failure ?? "") }
    }
}
