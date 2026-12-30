import Foundation

/// The native model receives only the two strings returned by begin. It has no
/// mailbox handle, tools, file access or facility for queueing an action.
private struct DeviceCommand: Encodable, Sendable {
    enum Action: String, Encodable, Sendable { case status, consent, begin, finish, preview, check, cancel }
    let op = "deviceModel"
    let action: Action
    let accountId: String
    var enabled: Bool?
    var draft: ComposeDraft?
    var task: SuggestionAction?
    var instruction: String?
    var requestId: String?
    var text: String?
    var proposalId: String?
    var message: String?
    var id: String?
}

private struct DeviceConsent: Decodable, Sendable { let enabled: Bool }

/// Something to compare with the draft or conversation before using a suggestion.
extension WritingWarning {
    var description: String {
        switch kind {
        case "amount": "Check the amount “\(text)” against the latest message."
        case "originalDetail": "Check that the suggestion keeps “\(text)” from the draft."
        case "attachment": "The reply mentions a file, but none is attached."
        case "commitment": "Check that you intend to agree to “\(text)”."
        case "link": "Check the address or file “\(text)”."
        case "placeholder": "Replace “\(text)” before sending."
        default: "Check “\(text)”. It doesn’t appear in the conversation."
        }
    }
}

extension Workspace {
    func deviceEnabled(_ account: String) async throws -> Bool {
        guard let engine else { throw MailFailure(code: "storage") }
        let status: DeviceConsent = try await engine.extensionCall(DeviceCommand(action: .status, accountId: account))
        return status.enabled
    }

    func allowDevice(_ enabled: Bool, for id: String) async throws {
        guard let engine, accounts.contains(where: { $0.id == id }) else { throw MailFailure(code: "wrongAccount") }
        let request = DeviceCommand(action: .consent, accountId: id, enabled: enabled)
        let result: DeviceConsent = try await engine.extensionCall(request, lane: .write)
        guard result.enabled == enabled, accounts.contains(where: { $0.id == id }) else {
            throw MailFailure(code: "conflict")
        }
        if result.enabled {
            deviceMailboxes.insert(id)
        } else {
            deviceMailboxes.remove(id)
            if editor?.account.id == id { editor?.deviceWriter.cancel() }
        }
    }
}

@MainActor
final class DeviceWriting {
    private struct Prompt: Decodable, Sendable {
        let requestId, instructions, prompt: String
        let accountId, draftId: String
        let threadId: String?
        let sourceIds: [String]
        let sources: [Endpoint.Source]
        let omitted, withheld: Int
        let shortened: Bool

        func fits(_ draft: ComposeDraft) -> Bool {
            guard !requestId.isEmpty, !instructions.isEmpty, !prompt.isEmpty, omitted >= 0, withheld >= 0,
                  accountId == draft.accountId, draftId == draft.id,
                  threadId == draft.threadId, threadId != nil || sources.isEmpty,
                  sources.map(\.id) == sourceIds, Set(sourceIds).count == sourceIds.count else { return false }
            return sources.allSatisfy { !$0.id.isEmpty && !$0.text.allSatisfy(\.isWhitespace) }
        }
    }
    private struct Response: Decodable, Sendable {
        let proposalId, message: String
        /// The whole new body, with the message in place of the user's own text.
        let text: String
        let sourceIds: [String]
        let warnings: [WritingWarning]
    }
    private struct Preview: Decodable, Sendable { let warnings: [WritingWarning] }
    private let engine: any AccountEngine
    private let account: String
    private let model: DeviceModel
    private var active: UUID?
    private var ticket: String?
    private var proposal: String?
    private var split: DraftSplit?
    private var reviewedSplit: DraftSplit?
    private var previewID: UUID?
    private var currentDraft: (@MainActor () -> ComposeDraft?)?
    private var reviewVersion: String?
    private var writer: Task<Void, Never>?
    private var review: (draftId: String, threadId: String?, revision: Int64, links: [SuggestionSource])?

    init(engine: any AccountEngine, account: String, model: DeviceModel = DeviceModel()) {
        self.engine = engine
        self.account = account
        self.model = model
    }

    func cancel() {
        active = nil
        writer?.cancel()
        writer = nil
        for id in [ticket, proposal].compactMap({ $0 }) { release(id) }
        ticket = nil
        proposal = nil
        split = nil
        reviewedSplit = nil
        previewID = nil
        currentDraft = nil
        reviewVersion = nil
        review = nil
    }

    func source(_ link: SuggestionSource, for draft: ComposeDraft) -> SuggestionSource? {
        guard let review, proposal != nil, split?.fits(draft.body) == true,
              draft.accountId == account, draft.id == review.draftId,
              draft.threadId == review.threadId, draft.revision == review.revision else { return nil }
        return review.links.first { $0 == link }
    }

    private func release(_ id: String) {
        Task { [engine, account] in
            try? await engine.extensionPerform(DeviceCommand(action: .cancel, accountId: account, id: id), lane: .write)
        }
    }

    func propose(_ request: SuggestionRequest, draft: @escaping @MainActor () -> ComposeDraft?) throws
      -> AsyncThrowingStream<SuggestionEvent, Error> {
        guard let original = draft(), original.accountId == account, request.accountId == account,
              original.id == request.draftId, original.threadId == request.threadId,
              original.subject == request.subject, MessageBody(original.body).message == request.text
        else { throw MailFailure(code: "conflict") }
        cancel()
        active = request.id
        currentDraft = draft
        reviewVersion = request.threadVersion
        let (stream, sink) = AsyncThrowingStream<SuggestionEvent, Error>.makeStream()
        let task = Task { [weak self] in
            guard let self else { sink.finish(throwing: CancellationError()); return }
            do {
                try Task.checkCancellation()
                if let reason = await model.unavailableReason { throw reason }
                try Task.checkCancellation()
                let command = DeviceCommand(action: .begin, accountId: account, draft: original.withoutFileBytes,
                                            task: request.action, instruction: request.instruction)
                let input: Prompt = try await engine.extensionCall(command, lane: .write)
                guard active == request.id else { release(input.requestId); throw CancellationError() }
                ticket = input.requestId
                guard input.fits(original), draft() == original else { throw MailFailure(code: "conflict") }
                let text = try await model.write(.init(instructions: input.instructions, prompt: input.prompt)) { delta in
                    sink.yield(.text(delta))
                }
                try Task.checkCancellation()
                guard active == request.id, let latest = draft(), latest == original else {
                    throw MailFailure(code: "conflict")
                }
                let finish = DeviceCommand(action: .finish, accountId: account, draft: latest.withoutFileBytes,
                                           requestId: input.requestId, text: text)
                let result: Response = try await engine.extensionCall(finish, lane: .write)
                guard active == request.id else { release(result.proposalId); throw CancellationError() }
                ticket = nil
                proposal = result.proposalId
                try Task.checkCancellation()
                guard draft() == latest, result.sourceIds == input.sourceIds,
                      let split = DraftSplit(of: latest.body, message: result.message, text: result.text) else {
                    throw MailFailure(code: "conflict")
                }
                // A review link can only open this request's excerpt, even when another
                // suggestion cites the same message. Never look it up in the mailbox.
                let links = input.sources.enumerated().map { index, source in
                    SuggestionSource(messageId: request.id.uuidString + "/" + source.id,
                                     label: (source.own ? "You" : "Correspondent") + " · Message \(index + 1)",
                                     excerpt: source.text)
                }
                review = (latest.id, latest.threadId, latest.revision, links)
                self.split = split
                reviewedSplit = split
                // The provisional stream can include quotes and a signature.
                // Use exactly the engine's message and boundaries before enabling acceptance.
                sink.yield(.reviewText(result.message))
                sink.yield(.split(split))
                for link in links { sink.yield(.source(link)) }
                if input.omitted > 0 || input.withheld > 0 || input.shortened {
                    sink.yield(.notice("Some text was left out. Check the conversation for later corrections."))
                }
                for warning in result.warnings { sink.yield(.question(warning.description)) }
                sink.finish()
            } catch {
                if active == request.id { cancel() }
                sink.finish(throwing: error)
            }
        }
        writer = task
        sink.onTermination = { @Sendable [weak self] reason in
            guard case .cancelled = reason else { return }
            task.cancel()
            Task { @MainActor in if self?.active == request.id { self?.cancel() } }
        }
        return stream
    }

    /// Checks the edited reply against the same full composer snapshot that acceptance uses.
    /// The worker only reads the proposal and its sources; it never invokes the model.
    func preview(_ id: UUID, input: SuggestionReviewInput, message: String) async throws -> [WritingWarning] {
        try Task.checkCancellation()
        guard active == id, let proposal, let split, let snapshot = currentDraft?(),
              snapshot.accountId == account, let review,
              snapshot.id == review.draftId, snapshot.threadId == review.threadId,
              input.threadVersion == reviewVersion,
              SuggestionReviewInput(draft: snapshot, threadVersion: reviewVersion) == input,
              split.fits(snapshot.body) else { throw MailFailure(code: "conflict") }
        let token = UUID()
        previewID = token
        reviewedSplit = nil
        let command = DeviceCommand(action: .preview, accountId: account, draft: snapshot,
                                    proposalId: proposal, message: message)
        let result: Preview = try await engine.extensionCall(command, lane: .read)
        try Task.checkCancellation()
        guard active == id, self.proposal == proposal, previewID == token,
              let latest = currentDraft?(), latest == snapshot,
              latest.body.utf8.elementsEqual(snapshot.body.utf8) else { throw MailFailure(code: "conflict") }
        previewID = nil
        reviewedSplit = split.showing(message)
        return result.warnings
    }

    func check(_ id: UUID, snapshot: ComposeDraft, reviewed: String) async throws {
        // Refusing here doesn't use up the proposal.
        try Task.checkCancellation()
        guard active == id, let proposal, snapshot.accountId == account,
              let split, split.fits(snapshot.body), reviewedSplit?.makes(reviewed) == true,
              let latest = currentDraft?(), latest == snapshot,
              latest.body.utf8.elementsEqual(snapshot.body.utf8) else { throw MailFailure(code: "conflict") }
        previewID = nil
        let command = DeviceCommand(action: .check, accountId: account, draft: snapshot,
                                    proposalId: proposal, message: reviewed)
        let checked: ComposeDraft = try await engine.extensionCall(command, lane: .write)
        try Task.checkCancellation()
        var expected = snapshot
        expected.revision += 1
        expected.body = reviewed
        guard active == id, self.proposal == proposal, checked == expected,
              checked.body.utf8.elementsEqual(expected.body.utf8),
              let current = currentDraft?(), current == snapshot,
              current.body.utf8.elementsEqual(snapshot.body.utf8) else { throw MailFailure(code: "conflict") }
        self.proposal = nil
        reviewedSplit = nil
    }
}

private extension ComposeDraft {
    var withoutFileBytes: Self {
        var copy = self
        for index in copy.attachments.indices { copy.attachments[index].data = "" }
        return copy
    }
}

extension MailMessage {
    var suggestionSource: SuggestionSource {
        .init(messageId: id, label: sender + " · " + date.formatted(date: .abbreviated, time: .shortened),
              excerpt: String(body.prefix(500)))
    }
}
