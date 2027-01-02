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
        /// The proposal was retired. Only the user's edited text remains.
        case recovery
        case failed(String)
    }

    /// Whether the text on screen is the text that was checked.
    enum EditCheck: Equatable {
        /// Not edited, or checked since the last edit.
        case passed
        case checking
        /// The draft or thread changed. `fit` says why.
        case waiting
        /// The text cannot be checked as it is.
        case invalid(String)
        case failed
    }

    private struct Acceptance {
        let identity: DraftIdentity
        let before: String
        let formatting: [DraftFormat]?
        let pictures: [Int: ComposeAttachment]
        let after: String
        let afterFormatting: [DraftFormat]?

        init(_ draft: ComposeDraft, replacingWith text: String) {
            identity = DraftIdentity(draft)
            before = draft.body
            formatting = draft.formatting
            var photos: [Int: ComposeAttachment] = [:]
            for index in draft.inlineFiles where draft.attachments.indices.contains(index) {
                photos[index] = draft.attachments[index]
            }
            pictures = photos
            after = text
            var revised = draft
            revised.body = text
            afterFormatting = revised.formatting
        }
    }

    static let maximumBytes = 100_000
    /// The engine checks no more than this, in Unicode scalars.
    static let maximumEditedLength = 16_384

    private(set) var phase: Phase = .idle
    private(set) var request: SuggestionRequest?
    private(set) var text = ""
    /// How the engine divided the draft for `text`. Without it, the composer's own division counts.
    private(set) var split: DraftSplit?
    private(set) var sources: [SuggestionSource] = []
    private(set) var notices: [String] = []
    private(set) var questions: [String] = []
    private(set) var editID: UUID?
    var isEditing: Bool { editID != nil }

    var reviewText: String {
        split == nil && !isEdited ? text.trimmingCharacters(in: .newlines) : text
    }

    /// Stays true after Done, because edited text always needs its own check.
    private(set) var isEdited = false
    private(set) var editCheck: EditCheck = .passed

    private var acceptance: Acceptance?
    /// Who the draft was for. Kept out of the request, because a writer is not given it there.
    private var recipients: [String]?
    /// What the current text was checked against, once that succeeded.
    private var checkedInput: SuggestionReviewInput?
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var checkTask: Task<Void, Never>?
    @ObservationIgnored private var checkID: UUID?

    /// Finished text that is shown for a decision, whether or not it can be accepted yet.
    var isReviewable: Bool {
        phase == .ready && !isEditing && (isEdited || !trimmedText.isEmpty)
    }

    /// Only text the user can see in full may be accepted, and edited text only once it was checked.
    var isAcceptable: Bool {
        phase == .ready && !trimmedText.isEmpty && !isEditing && editCheck == .passed
    }

    /// Without the engine's division, nothing could check an edit.
    var canEdit: Bool { phase == .ready && split != nil && !isEditing }

    private var trimmedText: String { text.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// `draft` is the one the request was made from. With it, the suggestion is only good for the
    /// same recipients. An earlier acceptance can still be undone while its text is untouched.
    func start(
        _ newRequest: SuggestionRequest, for draft: ComposeDraft? = nil, using handler: @escaping SuggestionHandler
    ) {
        clear()
        request = newRequest
        recipients = draft.map(Self.recipients)
        phase = .streaming
        task = Task { [weak self] in
            // The task starts after this method returns, and it may have been cleared by then.
            guard self?.isCurrent(newRequest) == true else { return }
            do {
                let stream = try await handler(newRequest)
                guard self?.isCurrent(newRequest) == true else { return }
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
        recipients = nil
        phase = .idle
        text = ""
        split = nil
        sources = []
        notices = []
        questions = []
        cancelCheck()
        editID = nil
        isEdited = false
        editCheck = .passed
    }

    /// The device may already have consumed this proposal. Never offer it
    /// again, even if the check was cancelled before the result arrived.
    func retireDeviceProposal() {
        let edited = isEdited ? text : nil
        clear()
        if let edited, !edited.isEmpty {
            text = edited
            isEdited = true
            phase = .recovery
        }
    }

    // MARK: Editing

    func beginEditing() {
        guard canEdit else { return }
        editID = UUID()
    }

    func finishEditing() { editID = nil }

    /// Changes the suggestion only. Its division keeps what stays in the draft, to the byte.
    func edit(
        _ new: String, editor: UUID, for input: SuggestionReviewInput,
        after delay: Duration = .milliseconds(350), using handler: @escaping SuggestionRecheck
    ) {
        let new = Self.plainText(new)
        guard editID == editor, !new.utf8.elementsEqual(text.utf8) else { return }
        text = new
        split = split?.showing(new)
        isEdited = true
        recheck(for: input, after: delay, using: handler)
    }

    /// Checks edited text again, after an edit or because the draft or thread changed. Only the
    /// latest check counts.
    func recheck(
        for input: SuggestionReviewInput,
        after delay: Duration = .milliseconds(350), using handler: @escaping SuggestionRecheck
    ) {
        guard isEdited, phase == .ready, let request else { return }
        cancelCheck()
        questions = []
        guard fit(with: input.draft, threadVersion: input.threadVersion) == .unchanged else {
            editCheck = .waiting
            return
        }
        guard !trimmedText.isEmpty else {
            editCheck = .invalid("Write some text to use this suggestion.")
            return
        }
        guard text.unicodeScalars.count <= Self.maximumEditedLength else {
            editCheck = .invalid("This text is too long to check. Shorten it to use this suggestion.")
            return
        }
        editCheck = .checking
        let id = UUID(), edited = text
        checkID = id
        checkTask = Task { [weak self] in
            do {
                try await Task.sleep(for: delay)
                guard self?.checkID == id else { return }
                let warnings = try await handler(request.id, input, edited)
                guard let self, self.checkID == id else { return }
                self.cancelCheck()
                for warning in warnings { self.addQuestion(warning) }
                self.checkedInput = input
                self.editCheck = .passed
            } catch {
                guard let self, self.checkID == id else { return }
                self.cancelCheck()
                self.editCheck = .failed
            }
        }
    }

    private func cancelCheck() {
        checkTask?.cancel()
        checkTask = nil
        checkID = nil
        checkedInput = nil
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
        if let recipients, !zip(recipients, Self.recipients(of: draft)).allSatisfy({ $0.utf8.elementsEqual($1.utf8) }) {
            // The engine refuses these as well. The text may greet or quote someone else.
            return .outdated("The recipients changed. Ask for a new suggestion.")
        }
        if let split {
            // The engine refuses its text for any other body, so don't offer to add it.
            return split.fits(draft.body) ? .unchanged : .outdated("Your message changed. Ask for a new suggestion.")
        }
        return MessageBody(draft.body).message.utf8.elementsEqual(request.text.utf8) ? .unchanged : .draftEdited
    }

    private static func recipients(of draft: ComposeDraft) -> [String] { [draft.to, draft.cc, draft.bcc] }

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
        if isEdited, checkedInput != SuggestionReviewInput(draft: draft, threadVersion: threadVersion) { return nil }
        if case .outdated = fit(with: draft, threadVersion: threadVersion) { return nil }
        if let split { return split.ownText.utf8.elementsEqual(reviewedMessage.utf8) ? split.body(placement) : nil }
        let parts = MessageBody(draft.body)
        guard parts.message.utf8.elementsEqual(reviewedMessage.utf8) else { return nil }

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
        accepted(body, into: draft)
        return body
    }

    /// For text that another writing tool has checked, so that it can be undone the same way.
    func accepted(_ body: String, into draft: ComposeDraft) {
        acceptance = Acceptance(draft, replacingWith: body)
    }

    /// Undo is offered only while the accepted text is untouched, so it cannot remove later edits.
    func canUndoAcceptance(in draft: ComposeDraft) -> Bool {
        guard let acceptance, acceptance.identity == DraftIdentity(draft) else { return false }
        return acceptance.after.utf8.elementsEqual(draft.body.utf8)
            && acceptance.afterFormatting == draft.formatting
            && acceptance.pictures.allSatisfy { index, file in
                draft.attachments.indices.contains(index) && draft.attachments[index] == file
            }
    }

    func undoAcceptance(in draft: ComposeDraft) -> ComposeDraft? {
        guard canUndoAcceptance(in: draft), let acceptance else { return nil }
        self.acceptance = nil
        var restored = draft
        restored.replaceEditorContent(acceptance.before, runs: acceptance.formatting ?? [])
        return restored
    }

    /// A retry can reuse the request ID while the cancelled handler is still returning.
    private func isCurrent(_ candidate: SuggestionRequest) -> Bool {
        !Task.isCancelled && phase == .streaming && request?.id == candidate.id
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
        case .notice(let notice):
            let notice = Self.plainText(notice).trimmingCharacters(in: .whitespacesAndNewlines)
            if !notice.isEmpty, !notices.contains(notice) { notices.append(notice) }
        case .question(let question):
            addQuestion(question)
        }
    }

    private func addQuestion(_ question: String) {
        let question = Self.plainText(question).trimmingCharacters(in: .whitespacesAndNewlines)
        if !question.isEmpty, !questions.contains(question) { questions.append(question) }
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
        phase = trimmedText.isEmpty && questions.isEmpty && notices.isEmpty ? .failed("No suggestion came back.") : .ready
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

/// A suggestion set against the original in whole sentences, in reading order. Without the original
/// sentences, the blocks add up to the suggestion, so all of it can be read before it is accepted.
struct SuggestionComparison: Equatable, Sendable {
    /// Swift String equality also matches canonically equivalent Unicode spellings.
    /// A completed comparison belongs to the exact pair the user was reviewing.
    struct Input: Equatable, Sendable {
        let original: String
        let suggestion: String

        static func == (lhs: Self, rhs: Self) -> Bool {
            lhs.original.utf8.elementsEqual(rhs.original.utf8) &&
                lhs.suggestion.utf8.elementsEqual(rhs.suggestion.utf8)
        }
    }

    struct Passage: Equatable, Sendable {
        struct Part: Equatable, Sendable {
            var text: String
            var isChanged: Bool
        }

        /// Nothing is marked if the passages have little in common, because nearly every word would be.
        let parts: [Part]

        var text: String { parts.count == 1 ? parts[0].text : parts.map(\.text).joined() }
        var changes: [String] { parts.filter(\.isChanged).map(\.text) }
    }

    enum Block: Equatable, Sendable {
        case same(String)
        case removed(String)
        case added(String)
        case changed(original: Passage, suggested: Passage, isRespaced: Bool)

        static func whole(_ original: String, _ suggestion: String, isRespaced: Bool = false) -> Self {
            .changed(
                original: Passage(parts: [.init(text: original, isChanged: false)]),
                suggested: Passage(parts: [.init(text: suggestion, isChanged: false)]),
                isRespaced: isRespaced)
        }
    }

    // Bound segmentation first, then the worst case of each sequence alignment.
    private static let maximumBytes = 24_000
    private static let maximumSentences = 512
    private static let maximumWords = 768

    private(set) var blocks: [Block] = []

    init(original: String, suggestion: String) {
        if original.utf8.elementsEqual(suggestion.utf8) {
            blocks = [.same(suggestion)]
            return
        }
        guard original.utf8.count + suggestion.utf8.count <= Self.maximumBytes,
              let old = Self.sentences(in: original), let new = Self.sentences(in: suggestion),
              old.count + new.count <= Self.maximumSentences, !Task.isCancelled else {
            blocks = [.whole(original, suggestion)]
            return
        }
        let (removed, added) = Self.changes(from: old.map(\.words), to: new.map(\.words))

        var i = 0, j = 0
        while i < old.count || j < new.count {
            let oldStart = i, newStart = j
            while i < old.count, removed.contains(i) { i += 1 }
            while j < new.count, added.contains(j) { j += 1 }
            blocks += Self.replacements(old[oldStart..<i], new[newStart..<j])

            // A sentence can line up by its words but have different indentation or line breaks.
            while i < old.count, j < new.count, !removed.contains(i), !added.contains(j) {
                let start = i, other = j
                let same = old[i].text.utf8.elementsEqual(new[j].text.utf8)
                repeat {
                    i += 1
                    j += 1
                } while i < old.count && j < new.count && !removed.contains(i) && !added.contains(j)
                    && old[i].text.utf8.elementsEqual(new[j].text.utf8) == same
                let after = new[other..<j].map(\.text).joined()
                blocks.append(same ? .same(after) : .whole(old[start..<i].map(\.text).joined(), after, isRespaced: true))
            }
        }
    }

    // MARK: Sentences

    private struct Sentence {
        let text: String
        let words: [[UInt8]]

        init(_ text: String) {
            self.text = text
            words = text.split(whereSeparator: \.isWhitespace).map { Array($0.utf8) }
        }

        var endsLine: Bool { text.last?.isNewline == true }
    }

    /// Keep the line break with the preceding sentence and indentation with the next.
    private static func sentences(in text: String) -> [Sentence]? {
        var starts = Set<String.Index>()
        text.enumerateSubstrings(in: text.startIndex..., options: [.bySentences, .substringNotRequired]) { _, range, _, stop in
            starts.insert(range.lowerBound)
            if starts.count > maximumSentences || Task.isCancelled { stop = true }
        }
        guard starts.count <= maximumSentences, !Task.isCancelled else { return nil }
        var sentences: [Sentence] = []
        var start = text.startIndex, lineEnd: String.Index?
        var hasContent = false, isBetween = false
        for index in text.indices {
            let character = text[index]
            isBetween = isBetween || starts.contains(index)
            if character.isWhitespace {
                if character.isNewline { lineEnd = text.index(after: index) }
                continue
            }
            if hasContent, lineEnd != nil || (isBetween && !endsInAbbreviation(text[start..<index])) {
                let end = lineEnd ?? index
                sentences.append(Sentence(String(text[start..<end])))
                guard sentences.count < maximumSentences, !Task.isCancelled else { return nil }
                start = end
            }
            hasContent = true
            isBetween = false
            lineEnd = nil
        }
        if start < text.endIndex { sentences.append(Sentence(String(text[start...]))) }
        return sentences
    }

    /// "Dr. Ito", "p.m. Friday" and "1. Agenda" stay whole. Joining two short sentences does no harm.
    private static func endsInAbbreviation(_ text: Substring) -> Bool {
        let word = text.reversed().drop(while: \.isWhitespace).prefix(16).prefix { !$0.isWhitespace }.reversed()
        guard word.last == ".", let first = word.first else { return false }
        let letters = word.dropLast()
        return letters.contains(".") || (letters.count <= 4 && (first.isUppercase || first.isNumber))
    }

    // MARK: Changed sentences

    private static func replacements(_ old: ArraySlice<Sentence>, _ new: ArraySlice<Sentence>) -> [Block] {
        if old.isEmpty { return new.isEmpty ? [] : [.added(new.map(\.text).joined())] }
        if new.isEmpty { return [.removed(old.map(\.text).joined())] }
        // Keeps both versions of a paragraph close together in a long message.
        let oldParagraphs = paragraphs(old), newParagraphs = paragraphs(new)
        guard oldParagraphs.count == newParagraphs.count else { return [pair(old, new)] }
        return zip(oldParagraphs, newParagraphs).map { pair($0.0, $0.1) }
    }

    private static func paragraphs(_ sentences: ArraySlice<Sentence>) -> [ArraySlice<Sentence>] {
        var paragraphs: [ArraySlice<Sentence>] = []
        var start = sentences.startIndex
        for index in sentences.indices where sentences[index].endsLine || index == sentences.endIndex - 1 {
            paragraphs.append(sentences[start...index])
            start = index + 1
        }
        return paragraphs
    }

    private static func pair(_ old: ArraySlice<Sentence>, _ new: ArraySlice<Sentence>) -> Block {
        let before = old.map(\.text).joined(), after = new.map(\.text).joined()
        if old.flatMap(\.words) == new.flatMap(\.words) { return .whole(before, after, isRespaced: true) }
        let oldWords = words(in: before), newWords = words(in: after)
        let isRespaced = before.prefix(while: \.isWhitespace) != after.prefix(while: \.isWhitespace)
            || oldWords.last?.space != newWords.last?.space
            || (oldWords.count == newWords.count && oldWords.map(\.space) != newWords.map(\.space))
        let unmarked = Block.whole(before, after, isRespaced: isRespaced)
        guard oldWords.count + newWords.count <= maximumWords, !Task.isCancelled else { return unmarked }
        let (removed, added) = changes(from: oldWords.map { Array($0.text.utf8) }, to: newWords.map { Array($0.text.utf8) })

        func length(_ words: [Word]) -> Int { words.reduce(0) { $0 + $1.text.count } }
        let shared = oldWords.indices.reduce(0) { removed.contains($1) ? $0 : $0 + oldWords[$1].text.count }
        guard shared * 3 >= max(length(oldWords), length(newWords)) else { return unmarked }
        return .changed(
            original: passage(oldWords, changed: removed), suggested: passage(newWords, changed: added),
            isRespaced: isRespaced)
    }

    private static func passage(_ words: [Word], changed: Set<Int>) -> Passage {
        var parts: [Passage.Part] = []
        func append(_ text: String, _ isChanged: Bool) {
            if text.isEmpty { return }
            if parts.last?.isChanged == isChanged {
                parts[parts.count - 1].text += text
            } else {
                parts.append(.init(text: text, isChanged: isChanged))
            }
        }
        for (index, word) in words.enumerated() {
            append(word.text, changed.contains(index))
            // Marks run through a phrase but not past its end.
            append(word.space, changed.contains(index) && changed.contains(index + 1))
        }
        return Passage(parts: parts)
    }

    // MARK: Words

    private struct Word {
        var text = ""
        var space = ""
    }

    private static func words(in text: String) -> [Word] {
        var words: [Word] = []
        var current = Word()
        for character in text {
            if character.isWhitespace {
                current.space.append(character)
            } else {
                if !current.space.isEmpty {
                    words += split(current)
                    current = Word()
                }
                current.text.append(character)
            }
        }
        return words + split(current)
    }

    /// Divides a run of text in a script that has no spaces between words.
    private static func split(_ word: Word) -> [Word] {
        let text = word.text
        guard text.unicodeScalars.contains(where: isUnspaced) else { return [word] }
        var starts = Set<String.Index>()
        text.enumerateSubstrings(in: text.startIndex..., options: [.byWords, .substringNotRequired]) { _, range, _, _ in
            starts.formUnion([range.lowerBound, range.upperBound])
        }
        var words = [Word()]
        for index in text.indices {
            if starts.contains(index), !words[words.count - 1].text.isEmpty { words.append(Word()) }
            words[words.count - 1].text.append(text[index])
        }
        words[words.count - 1].space = word.space
        return words
    }

    private static func isUnspaced(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.value {
        // Thai and Lao, Myanmar, Khmer, Japanese kana.
        case 0x0E00...0x0EFF, 0x1000...0x109F, 0x1780...0x17FF, 0x3040...0x30FF: return true
        default: return scalar.properties.isIdeographic
        }
    }

    private static func changes<Item: Hashable>(from old: [Item], to new: [Item]) -> (removed: Set<Int>, added: Set<Int>) {
        var removed = Set<Int>(), added = Set<Int>()
        for change in new.difference(from: old) {
            switch change {
            case .remove(let offset, _, _): removed.insert(offset)
            case .insert(let offset, _, _): added.insert(offset)
            }
        }
        return (removed, added)
    }
}
