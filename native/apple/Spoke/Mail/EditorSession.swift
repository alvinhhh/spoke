import SwiftUI
import Observation

/// Display metadata and a short, read-only quote. Never reuse as editable mail or as a recipient.
struct ReplyTarget: Equatable, Sendable, CustomStringConvertible {
    var description: String { "ReplyTarget(<redacted>)" }
    let key: MailKey
    let newer: Int
    #if os(iOS)
    let excerpt: String
    #endif
    let sender: String
    /// Nil when it is already shown as the sender.
    let address: String?
    let date: Date

    init?(_ message: MailMessage, newer: Int = 0) {
        self.key = MailKey(accountId: message.accountId, threadId: message.threadId)
        self.newer = newer
        #if os(iOS)
        let part = String(message.body.unicodeScalars.prefix(512))
        let quote = part.visibleText.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        excerpt = String(quote.prefix(240))
        #endif
        let name = Self.line(message.senderName), from = Self.line(message.from)
        guard let sender = name ?? from, message.at > 0 else { return nil }
        self.sender = sender
        address = from == sender ? nil : from
        date = message.date
    }

    /// One bounded line, without characters that hide or reorder what is beside it.
    private static func line(_ text: String) -> String? {
        let words = text.visibleText.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let short = String(String.UnicodeScalarView(words.unicodeScalars.prefix(120)))
        let isBlank = short.unicodeScalars.allSatisfy {
            $0.properties.isWhitespace || $0.properties.isDefaultIgnorableCodePoint
        }
        return isBlank ? nil : short
    }

    /// The year is left out only when it is this one.
    func time(_ locale: Locale, now: Date = .now) -> String {
        let style = Date.FormatStyle(locale: locale).month(.abbreviated).day().hour().minute()
        let sameYear = Calendar.autoupdatingCurrent.isDate(date, equalTo: now, toGranularity: .year)
        return date.formatted(sameYear ? style : style.year())
    }

    func details(_ locale: Locale) -> String {
        let people = [sender, address].compactMap { $0 }.map { "\u{2068}\($0)\u{2069}" }
        let full = Date.FormatStyle(date: .long, time: .shortened, locale: locale)
        return (people + [date.formatted(full)]).joined(separator: ", ")
    }
}

@MainActor @Observable
final class EditorSession: Identifiable {
    nonisolated let id: String
    let engine: MailEngine
    let account: MailAccount
    let sender: String
    // The surface stays fixed for the editor's lifetime, including recovery.
    let replyThread: String?
    var reading: ReplyReading?
    private(set) var replyVersion: UInt64 = 0
    /// From the last `original()`. Nil until one succeeds, and again after one fails.
    private var pinnedTarget: ReplyTarget?
    var replyTarget: ReplyTarget? {
        guard let pin = pinnedTarget, draft.id == id, draft.accountId == pin.key.accountId,
              draft.threadId == pin.key.threadId else { return nil }
        return pin
    }
    var expandedHistory: ReplyBoundary?

    func observeReplyChanges(_ changes: MailChange) {
        guard let replyThread, draft.threadId == replyThread,
              changes.reset || changes.keys.contains(MailKey(accountId: account.id, threadId: replyThread)) else { return }
        replyVersion &+= 1
    }

    #if os(macOS)
    var expandedReply = false
    #endif
    let deviceWriter: DeviceWriting
    /// Only for sample accounts.
    private(set) var endpointWriter: EndpointWriter?
    /// Only for sample replies on a phone.
    private(set) var pairedWriter: PairedWriter?
    var draft: ComposeDraft
    var status = ComposerStatus()
    var senderUnavailable: Bool {
        get { status.senderUnavailable }
        set { status.senderUnavailable = newValue }
    }
    var busy = false
    var source: MailMessage?

    struct ReplySource: Decodable, Sendable {
        let message: MailMessage
        let newer: Int
        let earlier: Int
    }

    func original() async throws -> ReplySource {
        let version = replyVersion
        do {
            let result = try await readOriginal()
            // A read that began before a change must not replace a later one.
            if version == replyVersion { showTarget(ReplyTarget(result.message, newer: result.newer)) }
            return result
        } catch {
            if version == replyVersion, !Task.isCancelled, !(error is CancellationError) { showTarget(nil) }
            throw error
        }
    }

    private func showTarget(_ target: ReplyTarget?) {
        if pinnedTarget != target { pinnedTarget = target }
    }

    private func readOriginal() async throws -> ReplySource {
        guard let tid = draft.threadId, account.id == draft.accountId, draft.id == id else {
            throw MailFailure(code: "unavailable")
        }
        let result: ReplySource = try await engine.call(.init(op: "replySource",
            accountId: account.id, threadId: tid, draftId: id), lane: .read)
        try Task.checkCancellation()
        guard draft.accountId == account.id, draft.id == id, draft.threadId == tid,
              result.message.accountId == account.id, result.message.threadId == tid,
              result.message.reviewable, result.newer >= 0, result.earlier >= 0 else {
            throw MailFailure(code: "conflict")
        }
        return result
    }
    var deviceSource: SuggestionSource?
    var failure: String?
    var needsRecovery = false
    private(set) var submitted = false
    private(set) var deliveryNotice: String?
    private var ticket: String?
    var inOutbox: Bool { !status.outbox.allowsEditing }
    private var pending: ComposeDraft?
    private var lastSaved: Int64?
    var prepared: MailProposal?
    private var proposalId: String?
    private var proposalSources = [MailMessage]()
    private var proposalSplit: DraftSplit?
    /// The division with the message that was last checked. Nil while an edit is unresolved.
    private var reviewedSplit: DraftSplit?
    @ObservationIgnored private var recheckID: UUID?
    @ObservationIgnored private var writer: Task<Void, Never>?
    @ObservationIgnored private var requestID: UUID?

    init(engine: MailEngine, draft: ComposeDraft, account: MailAccount, sender: String, existing: Bool,
         endpointKeys: EndpointKeys? = nil, pairing: PairingCenter? = nil) {
        id = draft.id
        self.engine = engine
        deviceWriter = DeviceWriting(engine: engine, account: account.id)
        self.account = account
        self.sender = sender
        self.draft = draft
        replyThread = draft.threadId
        if existing { lastSaved = draft.revision; status.save = .saved }
        if account.sample, let endpointKeys {
            let client = EndpointClient(account: account, engine: engine, keys: endpointKeys)
            endpointWriter = EndpointWriter(client: client) { [weak self] in
                guard let self, !self.busy, !self.inOutbox else { return nil }
                return self.draft
            }
        }
        #if os(iOS)
        if account.sample, draft.threadId != nil, let pairing {
            pairedWriter = PairedWriter(account: account, center: pairing, save: { [weak self] in
                guard let self else { throw CancellationError() }
                try await self.flush()
            }, draft: { [weak self] in
                guard let self, !self.busy, !self.inOutbox else { return nil }
                return self.draft
            })
        }
        #endif
    }

    private func requireRecovery() {
        pending = nil
        needsRecovery = true
        status.save = .failed("Draft changed elsewhere. Close to save a copy.")
    }

    private func acknowledge(_ saved: ComposeDraft) {
        needsRecovery = false
        lastSaved = saved.revision
        if draft.revision == lastSaved { status.save = .saved }
    }

    func autosave(_ snapshot: ComposeDraft) {
        scheduleSave(snapshot, retryConflict: false)
    }

    private func scheduleSave(_ snapshot: ComposeDraft, retryConflict: Bool) {
        guard id == snapshot.id, snapshot.accountId == account.id, snapshot.revision == draft.revision,
              !inOutbox, lastSaved != snapshot.revision else { return }
        guard !needsRecovery || retryConflict else { return }
        pending = snapshot
        status.save = .saving
        guard writer == nil else { return }
        writer = Task {
            defer { writer = nil }
            while let next = pending {
                pending = nil
                do {
                    let saved: ComposeDraft = try await engine.call(.init(op: "save", draft: next, expectedRevision: lastSaved ?? -1), lane: .write)
                    guard saved == next else {
                        throw MailFailure(code: "conflict")
                    }
                    acknowledge(saved)
                } catch let failure as MailFailure where failure.code == "conflict" {
                    requireRecovery()
                } catch {
                    // The store can commit even if the reply never reaches us.
                    // Only acknowledge an exact match before the next write.
                    let lookup = MailRequest(op: "openDraft", accountId: account.id, draftId: id)
                    if let stored: ComposeDraft = try? await engine.call(lookup, lane: .write), stored == next {
                        acknowledge(stored)
                    } else if pending == nil {
                        status.save = .failed("Keep the draft open and retry.")
                    }
                }
            }
        }
    }

    func flush() async throws {
        guard !inOutbox else { return }
        // Another window may have undone a queued send. Retry against the
        // same acknowledged revision so a newer edit still wins.
        scheduleSave(draft, retryConflict: true)
        await writer?.value
        guard !needsRecovery, draft.revision == lastSaved else { throw MailFailure(code: "conflict") }
    }

    func queue(_ snapshot: ComposeDraft) async throws {
        guard !senderUnavailable else { throw MailFailure(code: "senderUnavailable") }
        guard !busy, !inOutbox, snapshot == draft else { throw MailFailure(code: "conflict") }
        busy = true
        defer { busy = false }
        try await flush()
        guard draft == snapshot else { throw MailFailure(code: "conflict") }
        let request = MailRequest(op: "queue", draft: snapshot, sender: sender, expectedRevision: lastSaved ?? -1)
        let result: MailQueue
        do {
            result = try await engine.call(request, lane: .write)
        } catch let error as MailFailure where error.code == "senderUnavailable" {
            senderUnavailable = true
            throw error
        } catch let error as MailFailure where error.code == "conflict" {
            requireRecovery()
            failure = "Draft changed elsewhere. Save a copy to review both versions."
            throw error
        }
        guard result.draftId == id, result.accountId == account.id, !result.ticket.isEmpty else {
            throw MailFailure(code: "uncertain")
        }
        ticket = result.ticket
        if result.state == "submitted" {
            submitted = true
            cancelSuggestion()
            return
        }
        status.outbox = snapshot.sendAt == nil ? .queued(until: result.date) : .scheduled(for: result.date)
        cancelSuggestion()
    }

    func reconcile(_ outbox: [MailQueue]) async {
        guard inOutbox, !busy, let ticket, !submitted, deliveryNotice == nil else { return }
        let state: String
        if let item = outbox.first(where: { $0.ticket == ticket && $0.draftId == id && $0.accountId == account.id }) {
            state = item.state
        } else {
            // A missing row can also mean another window canceled or replaced
            // this send. Only the matching ticket can prove submission.
            let request = MailRequest(op: "sendState", accountId: account.id, draftId: id, ticket: ticket)
            guard let current: String = try? await engine.call(request),
                  !busy, inOutbox, self.ticket == ticket else { return }
            state = current
        }
        switch state {
        case "submitted": submitted = true
        case "withdrawn": deliveryNotice = "Send changed elsewhere. Check Drafts and Outbox."
        case "uncertain": status.outbox = .unconfirmed
        case "sending": status.outbox = .sending
        case "failed": deliveryNotice = "Couldn’t send. Open Outbox to edit this message."
        default: break
        }
    }

    func cancel() async throws {
        guard !busy, inOutbox, let ticket else { throw MailFailure(code: "conflict") }
        busy = true
        defer { busy = false }
        let request = MailRequest(op: "cancelSend", accountId: account.id, draftId: id,
                                  expectedRevision: draft.revision, ticket: ticket)
        let restored: ComposeDraft = try await engine.call(request, lane: .write)
        guard restored == draft else { throw MailFailure(code: "conflict") }
        self.ticket = nil
        submitted = false
        deliveryNotice = nil
        status = ComposerStatus(save: .saved)
    }

    func finish(discard: Bool, in workspace: Workspace) {
        guard !busy else { return }
        if discard && inOutbox {
            failure = "Cancel the send before discarding the draft."
            return
        }
        busy = true
        cancelSuggestion()
        Task {
            defer { busy = false }
            do {
                if discard {
                    await writer?.value
                    try await engine.perform(.init(op: "discard", accountId: account.id, draftId: id, expectedRevision: lastSaved ?? -1))
                } else if !inOutbox && (draft.revision > 0 || lastSaved != nil) {
                    try await flush()
                }
                leave(workspace)
            } catch {
                if needsRecovery || (discard && (error as? MailFailure)?.code == "conflict") {
                    requireRecovery()
                    failure = "The draft changed elsewhere. A copy keeps your text and attachments without scheduling a send or a reminder."
                } else {
                    failure = "Couldn’t finish saving. Keep the draft open and retry."
                }
            }
        }
    }

    private func leave(_ workspace: Workspace) {
        endpointWriter?.close()
        pairedWriter?.close()
        workspace.closeEditor(id)
    }

    func copyFromPrimary(in workspace: Workspace) {
        guard senderUnavailable, workspace.editor === self, !busy, !needsRecovery, !inOutbox else { return }
        busy = true
        cancelSuggestion()
        Task {
            defer { busy = false }
            do {
                try await flush()
                let snapshot = draft
                guard let revision = lastSaved, revision == snapshot.revision, workspace.editor === self else {
                    throw MailFailure(code: "conflict")
                }
                let request = MailRequest(op: "copyFromPrimary", accountId: account.id, draftId: id,
                                          sender: sender, expectedRevision: revision)
                let copy: ComposeDraft = try await engine.call(request, lane: .write)
                let expected = ComposeDraft(id: copy.id, accountId: account.id, threadId: snapshot.threadId,
                    to: snapshot.to, cc: snapshot.cc, bcc: snapshot.bcc, subject: snapshot.subject,
                    body: snapshot.body, attachments: snapshot.attachments, revision: 1)
                guard !copy.id.isEmpty, copy.id != id, copy == expected else { throw MailFailure(code: "wrongAccount") }
                let from: String = try await engine.call(.init(op: "identity", accountId: account.id, draft: copy))
                guard from.caseInsensitiveCompare(account.email) == .orderedSame else { throw MailFailure(code: "wrongAccount") }
                guard snapshot == draft else {
                    failure = "A copy was saved. Your latest edits are still open."
                    return
                }
                try workspace.replaceEditor(self, copy: copy)
                endpointWriter?.close()
                pairedWriter?.close()
            } catch {
                failure = "Couldn’t open the copy. Check Drafts before trying again."
            }
        }
    }

    func resolveConflict(keepCopy: Bool, in workspace: Workspace) {
        guard workspace.editor === self, needsRecovery, !busy, !inOutbox else { return }
        failure = nil
        guard keepCopy else { leave(workspace); return }
        busy = true
        Task {
            defer { busy = false }
            await writer?.value
            let snapshot = draft
            do {
                let request = MailRequest(op: "recoverDraft", draft: snapshot, sender: sender)
                let copy: ComposeDraft = try await engine.call(request, lane: .write)
                let expected = ComposeDraft(id: copy.id, accountId: account.id, threadId: copy.threadId,
                    to: snapshot.to, cc: snapshot.cc, bcc: snapshot.bcc, subject: snapshot.subject,
                    body: snapshot.body, attachments: snapshot.attachments, revision: 1)
                guard !copy.id.isEmpty, copy.id != id, copy == expected,
                      copy.threadId == nil || copy.threadId == snapshot.threadId else { throw MailFailure(code: "wrongAccount") }
                guard snapshot == draft, workspace.editor === self else {
                    failure = "A copy was saved. Your latest edits are still open."
                    return
                }
                leave(workspace)
                workspace.announce(copy.threadId == nil && snapshot.threadId != nil
                    ? "Saved as a new message in Drafts. Check Sent before sending." : "Saved a copy in Drafts.")
            } catch {
                failure = "Couldn’t save a copy. Keep the draft open and retry."
            }
        }
    }

    func cancelSuggestion() {
        deviceSource = nil
        source = nil
        deviceWriter.cancel()
        requestID = nil
        if let proposalId {
            Task { try? await engine.perform(.init(op: "cancelSuggestion", accountId: account.id, proposalId: proposalId)) }
        }
        proposalId = nil
        proposalSources = []
        proposalSplit = nil
        reviewedSplit = nil
        recheckID = nil
    }

    func propose(_ request: SuggestionRequest) async throws -> AsyncThrowingStream<SuggestionEvent, Error> {
        guard request.draftId == id, request.threadId == draft.threadId, request.accountId == account.id, !inOutbox,
              request.text == MessageBody(draft.body).message, request.subject == draft.subject else {
            throw MailFailure(code: "conflict")
        }
        let instruction: String
        switch request.action {
        case .shorten, .expand: instruction = request.action.rawValue
        case .changeTone: instruction = "formal"
        case .write: instruction = request.instruction
        case .translate: throw MailFailure(code: "unavailable")
        }
        cancelSuggestion()
        requestID = request.id
        var snapshot = draft
        let hasFiles = !snapshot.attachments.isEmpty
        snapshot.attachments.removeAll()
        let result: MailProposal
        if let prepared, instruction.isEmpty, request.action == .write {
            self.prepared = nil
            result = prepared
        } else {
            result = try await engine.call(.init(op: "suggest", accountId: account.id, threadId: snapshot.threadId,
                                                 draft: snapshot, instruction: instruction, hasAttachments: hasFiles))
        }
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
        var split: DraftSplit?
        if let message = result.message {
            // A shortened text is the user's own, and can still have hidden characters in it.
            split = DraftSplit(of: snapshot.body, message: message, text: result.text)?
                .showing(SuggestionSession.plainText(message))
            guard split != nil else { throw MailFailure(code: "conflict") }
        }
        proposalSources = sources
        proposalSplit = split
        reviewedSplit = split
        return AsyncThrowingStream { [split] continuation in
            if let split {
                continuation.yield(.reviewText(split.message))
                continuation.yield(.split(split))
            } else {
                continuation.yield(.text(MessageBody(result.text).message))
            }
            for warning in result.warnings ?? [] {
                continuation.yield(.question(warning.description))
            }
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
        // The engine checks the draft, but doesn't see the new body.
        if let proposalSplit {
            guard proposalSplit.fits(snapshot.body), reviewedSplit?.makes(body) == true else {
                throw MailFailure(code: "conflict")
            }
        }
        var textOnly = snapshot
        textOnly.attachments.removeAll()
        try await engine.perform(.init(op: "checkSuggestion", accountId: account.id, draft: textOnly, proposalId: proposalId))
        guard requestID == request, self.proposalId == proposalId, draft == snapshot, !inOutbox, !busy else {
            throw MailFailure(code: "conflict")
        }
    }

    /// Compares an edited message with the draft and cited mail on this device. The proposal stays
    /// open, no model is involved, and `input` has no file contents.
    func recheckSuggestion(_ request: UUID, _ input: SuggestionReviewInput, _ edited: String) async throws -> [String] {
        func isCurrent() -> Bool {
            requestID == request && !inOutbox && !busy
                && SuggestionReviewInput(draft: draft, threadVersion: input.threadVersion) == input
        }
        guard let proposalId, let proposalSplit, isCurrent(), proposalSplit.fits(input.draft.body) else {
            throw MailFailure(code: "conflict")
        }
        let id = UUID()
        recheckID = id
        reviewedSplit = nil
        let warnings: [WritingWarning] = try await engine.call(.init(
            op: "suggestionWarnings", accountId: account.id, draft: input.draft, proposalId: proposalId,
            editedBody: edited, hasAttachments: input.hasAttachments))
        try Task.checkCancellation()
        guard recheckID == id, self.proposalId == proposalId, isCurrent() else { throw MailFailure(code: "conflict") }
        reviewedSplit = proposalSplit.showing(edited)
        return warnings.map { $0.description }
    }

    func showSource(_ link: SuggestionSource) {
        source = proposalSources.first { $0.id == link.messageId && $0.accountId == account.id && $0.threadId == draft.threadId }
        deviceSource = source == nil ? deviceWriter.source(link, for: draft) : nil
    }
}

struct ComposeHost: View {
    @Environment(Workspace.self) private var workspace
    @Bindable var session: EditorSession
    @State private var setup = false
    #if os(macOS)
    @Environment(\.inlineReply) private var inlineReply
    @State private var handoff = false
    #endif
    private var offerHandoff: (() -> Void)? {
        #if os(macOS)
        if session.account.sample, session.draft.threadId != nil, !session.busy, !session.inOutbox {
            return { handoff = true }
        }
        #endif
        return nil
    }
    private var showOriginal: (() -> Void)? {
        guard session.draft.threadId != nil else { return nil }
        return { session.reading = .original }
    }
    private var reviewConversation: (() -> Void)? {
        guard session.draft.threadId != nil else { return nil }
        return { session.reading = .conversation }
    }
    @State private var deliveryOptions = false
    @State private var selection: DeliveryTracking.Selection?
    @State private var selectedTool: WritingTool?
    @State private var snippets: [ComposerSnippet] = []

    var body: some View {
        let account = session.account
        let local = workspace.enabledAI.contains(account.id)
        let device = workspace.deviceMailboxes.contains(account.id)
        let tools: [WritingTool] = (local ? [.templates] : []) + (device ? [.device] : [])
        let tool = selectedTool ?? tools.first ?? .templates
        let identity = ComposerIdentity(accountId: account.id, label: account.shortName, name: account.name, address: session.sender)
        let signatures = account.signature.isEmpty ? [] : [
            ComposerSignature(id: account.id, accountId: account.id, name: account.shortName, text: account.signature, isDefault: true)
        ]
        let thread = workspace.messages.filter { $0.accountId == account.id && $0.threadId == session.draft.threadId }
        let version = thread.map { $0.id + "/" + $0.revision }.joined(separator: "|")
        let access: ComposerAIAccess = tools.contains(tool)
            ? .allowed(destination: tool == .device ? "Apple Intelligence on this device" : "local templates",
                       sharedContext: session.draft.threadId == nil ? nil : "this conversation")
            : .unavailable(reason: "This writing tool is off for this account.")
        let recheck: SuggestionRecheck? = tool == .templates ? session.recheckSuggestion : nil
        let assistance = ComposerAssistance(access: access, tool: tool, tools: tools,
            select: { selectedTool = $0 }, threadVersion: version, prepared: tool == .templates && session.prepared != nil,
            request: { request in
                switch tool {
                case .templates: return try await session.propose(request)
                case .device:
                    guard device, !session.inOutbox, !session.busy else { throw MailFailure(code: "denied") }
                    session.cancelSuggestion()
                    return try session.deviceWriter.propose(request) { [weak session] in
                        guard let session, !session.inOutbox else { return nil }
                        return session.draft
                    }
                }
            }, check: { id, snapshot, body in
                guard session.draft == snapshot, !session.busy, !session.inOutbox else { throw MailFailure(code: "conflict") }
                switch tool {
                case .templates: try await session.checkSuggestion(id, snapshot, body)
                case .device: try await session.deviceWriter.check(id, snapshot: snapshot, reviewed: body)
                }
                guard session.draft == snapshot, !session.busy, !session.inOutbox else { throw MailFailure(code: "conflict") }
            }, recheck: recheck, dismiss: session.cancelSuggestion)
        VStack(spacing: 0) {
            if session.senderUnavailable && !session.needsRecovery {
                VStack(alignment: .leading, spacing: 5) {
                    Text("This account can’t send from \(session.sender) anymore.").foregroundStyle(.secondary)
                    Button("Copy draft to \(account.email)") { session.copyFromPrimary(in: workspace) }
                        .buttonStyle(.borderless)
                        .accessibilityHint("Keeps the original. The copy has no schedule, reminder or tracking.")
                }
                .font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.vertical, 10)
                Divider()
            }
            ComposerView(draft: $session.draft, identities: [identity], snippets: snippets, signatures: signatures,
                         status: session.status, assistance: tools.isEmpty ? .off : assistance,
                         sample: account.sample, configureAssistance: { setup = true }, handoff: offerHandoff,
                         showOriginal: showOriginal, replyTarget: session.replyTarget, reviewConversation: reviewConversation,
                         endpoint: session.endpointWriter, paired: session.pairedWriter,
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
                .id(session.id)
        }
        .disabled(session.busy)
        .environment(\.composeDelivery, ComposeDelivery(
            summary: selection?.description ?? "Delivery options",
            enabled: selection?.pixel == true || selection?.receipt == true,
            isKnown: selection != nil,
            show: { deliveryOptions = true }
        ))
        .sheet(item: $session.reading) { mode in
            ReplyReader(session: session, mode: mode)
        }
        .sheet(isPresented: $deliveryOptions) {
            DeliveryOptionsSheet(engine: session.engine, account: account, draft: session.id) { selection = $0 }
        }
        .task(id: session.id) {
            selection = nil
            let choice = try? await DeliveryTracking.status(session.engine, account: account, draft: session.id)
            if !Task.isCancelled, selection == nil { selection = choice }
        }
        // Edits don't change this ID, so typing never reads the original again.
        .task(id: "\(session.id)/\(session.replyVersion)") {
            #if os(macOS)
            // The view above an inline reply reads the same original.
            guard inlineReply == nil else { return }
            #endif
            guard session.draft.threadId != nil else { return }
            _ = try? await session.original()
        }
        .interactiveDismissDisabled()
        #if os(macOS)
        .frame(minWidth: 650, idealWidth: 860, minHeight: inlineReply == nil ? 540 : 0,
               idealHeight: inlineReply == nil ? 640 : nil)
        #endif
        .task(id: session.id) {
            snippets = []
            let request = SnippetRequest(accountId: account.id, action: .list)
            if let result = try? await request.run(session.engine), !Task.isCancelled {
                snippets = result.map(\.insertion)
            }
        }
        .onChange(of: session.deliveryNotice) {
            if let notice = session.deliveryNotice {
                workspace.announce(notice)
                workspace.closeEditor(session.id)
            }
        }
        .onChange(of: session.submitted) {
            if session.submitted {
                workspace.announce(account.sample ? "Moved to sample Sent" : "Submitted to provider")
                workspace.closeEditor(session.id)
            }
        }
        // The list can also be empty for a moment. The engine makes sure of its own copy in any case.
        .onChange(of: version) { old, new in
            guard !old.isEmpty, !new.isEmpty else { return }
            session.endpointWriter?.conversationChanged()
            session.pairedWriter?.conversationChanged()
        }
        .sheet(isPresented: $setup, onDismiss: { session.endpointWriter?.reload() }) { AISettings(account: account) }
        #if os(macOS)
        .sheet(isPresented: $handoff) { HandoffSheet(session: session) }
        #endif
        .sheet(item: $session.source) { record in
            SheetFrame("Source", done: { session.source = nil }) {
                ScrollView { MessageCard(record: record) }.padding()
            }
        }
        .sheet(item: $session.deviceSource) { link in
            SheetFrame("Source excerpt", done: { session.deviceSource = nil }) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(verbatim: link.label).font(.headline)
                        Text(verbatim: link.excerpt).textSelection(.enabled)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }.padding()
            }
        }
        .alert("Draft", isPresented: Binding(get: { session.failure != nil }, set: { if !$0 { session.failure = nil } })) {
            if session.needsRecovery {
                Button("Save a copy") { session.resolveConflict(keepCopy: true, in: workspace) }
                Button("Discard my changes", role: .destructive) { session.resolveConflict(keepCopy: false, in: workspace) }
                Button("Keep editing", role: .cancel) { session.failure = nil }
            } else {
                Button("OK") { session.failure = nil }
            }
        } message: { Text(session.failure ?? "") }
    }
}
