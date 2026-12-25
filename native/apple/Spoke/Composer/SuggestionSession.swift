import Foundation
import Observation

/// How a finished suggestion relates to the draft as it is now.
enum SuggestionFit: Equatable, Sendable {
    /// The text is the same as when the suggestion was requested.
    case unchanged
    /// The user kept writing. Their text must survive.
    case draftEdited
    /// The suggestion was made for other facts and cannot be used.
    case outdated(String)
}

enum SuggestionPlacement: Equatable, Sendable {
    case replaceMessage
    case addBelowMessage
}

/// Holds a suggestion apart from the draft. It has no way to write to the draft: accepting
/// returns a new body, and the composer applies it like any other edit.
@MainActor
@Observable
final class SuggestionSession {
    enum Phase: Equatable {
        case idle
        case streaming
        case ready
        /// Stopped early by the user, or because something changed.
        case stopped
        case failed(String)
    }

    private struct Acceptance {
        var draftId: String
        var before: String
        var after: String
    }

    static let maximumBytes = 100_000

    private(set) var phase: Phase = .idle
    private(set) var request: SuggestionRequest?
    private(set) var text = ""
    /// How the engine divided the draft for `text`. Without it, the composer's own division counts.
    private(set) var split: DraftSplit?
    private(set) var sources: [SuggestionSource] = []
    private(set) var questions: [String] = []

    private var acceptance: Acceptance?
    @ObservationIgnored private var task: Task<Void, Never>?

    /// Only text the user can see in full may be accepted.
    var isAcceptable: Bool {
        phase == .ready && !trimmedText.isEmpty
    }

    private var trimmedText: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    func start(_ newRequest: SuggestionRequest, using handler: @escaping SuggestionHandler) {
        clear()
        acceptance = nil
        request = newRequest
        phase = .streaming
        task = Task { [weak self] in
            // The task starts after this method returns, and it may have been cleared by then.
            guard !Task.isCancelled, self?.isCurrent(newRequest) == true else { return }
            do {
                let stream = try await handler(newRequest)
                for try await event in stream {
                    guard let self, self.isCurrent(newRequest) else { return }
                    self.receive(event)
                }
                self?.finish(newRequest)
            } catch {
                self?.fail(newRequest, error)
            }
        }
    }

    /// Ends generation and keeps what has arrived for review.
    func stop() {
        guard phase == .streaming else { return }
        task?.cancel()
        task = nil
        if trimmedText.isEmpty { clear() } else { phase = .stopped }
    }

    /// Drops the suggestion. The draft is not involved.
    func clear() {
        task?.cancel()
        task = nil
        request = nil
        phase = .idle
        text = ""
        split = nil
        sources = []
        questions = []
    }

    func fit(with draft: ComposeDraft, threadVersion: String?) -> SuggestionFit {
        guard let request, request.draftId == draft.id, request.threadId == draft.threadId else {
            return .outdated("This suggestion was written for a different message.")
        }
        guard request.accountId == draft.accountId else {
            return .outdated("This suggestion was written for a different account. Ask for a new one.")
        }
        guard request.threadVersion == threadVersion else {
            return .outdated("This thread has a newer message. Ask for a new suggestion.")
        }
        if let split {
            // The engine refuses its text for any other body, so don't offer to add it.
            return split.fits(draft.body) ? .unchanged : .outdated("Your message changed. Ask for a new suggestion.")
        }
        return MessageBody(draft.body).message == request.text ? .unchanged : .draftEdited
    }

    /// Returns the new body, or nil if it is not safe to apply. `reviewedMessage` is the text
    /// the user was shown next to the suggestion, which is the engine's part of the draft if there
    /// is a `split`. If the draft has moved on since, nothing happens. The signature and quoted
    /// history are always kept.
    func preview(
        _ placement: SuggestionPlacement,
        into draft: ComposeDraft,
        reviewedMessage: String,
        threadVersion: String?
    ) -> String? {
        guard isAcceptable else { return nil }
        if case .outdated = fit(with: draft, threadVersion: threadVersion) { return nil }
        if let split { return split.ownText == reviewedMessage ? split.body(placement) : nil }
        let parts = MessageBody(draft.body)
        guard parts.message == reviewedMessage else { return nil }

        let body: String
        switch placement {
        case .replaceMessage: body = parts.replacingMessage(with: trimmedText)
        case .addBelowMessage: body = parts.appendingToMessage(trimmedText)
        }
        return body
    }

    func accept(
        _ placement: SuggestionPlacement,
        into draft: ComposeDraft,
        reviewedMessage: String,
        threadVersion: String?
    ) -> String? {
        guard let body = preview(placement, into: draft, reviewedMessage: reviewedMessage, threadVersion: threadVersion) else { return nil }
        clear()
        acceptance = Acceptance(draftId: draft.id, before: draft.body, after: body)
        return body
    }

    /// For text that another writing tool has checked, so that it can be undone the same way.
    func accepted(_ body: String, into draft: ComposeDraft) {
        acceptance = Acceptance(draftId: draft.id, before: draft.body, after: body)
    }

    /// Undo is offered only while the accepted text is untouched, so it cannot remove later edits.
    func canUndoAcceptance(in draft: ComposeDraft) -> Bool {
        acceptance.map { $0.draftId == draft.id && $0.after == draft.body } ?? false
    }

    func undoAcceptance(in draft: ComposeDraft) -> String? {
        guard canUndoAcceptance(in: draft), let acceptance else { return nil }
        self.acceptance = nil
        return acceptance.before
    }

    /// Late events from a stopped or replaced request are ignored.
    private func isCurrent(_ candidate: SuggestionRequest) -> Bool {
        phase == .streaming && request?.id == candidate.id
    }

    private func receive(_ event: SuggestionEvent) {
        switch event {
        case .text(let more):
            show(text + Self.plainText(more))
        case .reviewText(let complete):
            show(Self.plainText(complete))
        case .split(let new):
            // What goes into the draft is what the user can see.
            let message = Self.plainText(new.message)
            show(message)
            split = new.showing(message)
        case .source(let source):
            if !sources.contains(source) { sources.append(source) }
        case .question(let question):
            let question = Self.plainText(question).trimmingCharacters(in: .whitespacesAndNewlines)
            if !question.isEmpty, !questions.contains(question) { questions.append(question) }
        }
    }

    private func show(_ new: String) {
        text = new
        split = nil
        guard text.utf8.count > Self.maximumBytes else { return }
        task?.cancel()
        task = nil
        phase = .failed("The suggestion was too long to review.")
    }

    private func finish(_ finished: SuggestionRequest) {
        guard isCurrent(finished) else { return }
        task = nil
        phase = trimmedText.isEmpty && questions.isEmpty ? .failed("No suggestion came back.") : .ready
    }

    private func fail(_ failed: SuggestionRequest, _ error: Error) {
        guard isCurrent(failed) else { return }
        task = nil
        phase = .failed(error.localizedDescription)
    }

    /// Removes control characters and text-direction overrides that could hide what a suggestion says.
    /// Line breaks stay as they are, so that a comparison shows only what changed.
    static func plainText(_ text: String) -> String {
        var scalars = String.UnicodeScalarView()
        for scalar in text.unicodeScalars {
            switch scalar.value {
            case 0x09, 0x0A, 0x0D: scalars.append(scalar)
            case 0x00...0x1F, 0x7F...0x9F, 0x202A...0x202E, 0x2066...0x2069: continue
            default: scalars.append(scalar)
            }
        }
        return String(scalars)
    }
}

/// Word-by-word differences, in reading order.
enum TextChange: Equatable, Sendable {
    case same(String)
    case removed(String)
    case added(String)

    static func between(_ old: String, _ new: String) -> [TextChange] {
        let oldWords = words(in: old), newWords = words(in: new)
        // Beyond this size a word comparison is slow and hard to read.
        guard oldWords.count + newWords.count <= 4_000 else {
            return old == new ? [.same(old)] : [.removed(old), .added(new)]
        }
        var removed = Set<Int>(), added = Set<Int>()
        for change in newWords.difference(from: oldWords) {
            switch change {
            case .remove(let offset, _, _): removed.insert(offset)
            case .insert(let offset, _, _): added.insert(offset)
            }
        }

        var result: [TextChange] = []
        var oldIndex = 0, newIndex = 0
        while oldIndex < oldWords.count || newIndex < newWords.count {
            if oldIndex < oldWords.count, removed.contains(oldIndex) {
                result.append(.removed(oldWords[oldIndex]))
                oldIndex += 1
            } else if newIndex < newWords.count, added.contains(newIndex) {
                result.append(.added(newWords[newIndex]))
                newIndex += 1
            } else {
                result.append(.same(newWords[newIndex]))
                oldIndex += 1
                newIndex += 1
            }
        }
        return result.reduce(into: []) { merged, change in
            switch (merged.last, change) {
            case (.same(let a), .same(let b)): merged[merged.count - 1] = .same(a + b)
            case (.removed(let a), .removed(let b)): merged[merged.count - 1] = .removed(a + b)
            case (.added(let a), .added(let b)): merged[merged.count - 1] = .added(a + b)
            default: merged.append(change)
            }
        }
    }

    /// Each word carries the space after it, so whole phrases stay together.
    private static func words(in text: String) -> [String] {
        var words: [String] = []
        var current = ""
        for character in text {
            if !character.isWhitespace, current.last?.isWhitespace == true {
                words.append(current)
                current = ""
            }
            current.append(character)
        }
        return current.isEmpty ? words : words + [current]
    }
}
