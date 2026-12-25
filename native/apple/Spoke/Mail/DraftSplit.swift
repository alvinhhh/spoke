import Foundation

/// How the engine divided a draft for one suggestion: the user's own text, which the message can
/// replace, and everything below it, which stays.
///
/// Only the engine decides that. It keeps a signature that has no separator, and everything from
/// the first quoted line on, such as answers that the user wrote between quotes.
struct DraftSplit: Equatable, Sendable {
    /// Ends with its last word, without the space below it.
    let ownText: String
    private(set) var message: String
    private let basis: String
    /// What follows the message in the new body: the gap, and then what stays.
    private let rest: String

    /// `text` is the engine's new body, with `message` in place of the user's own text. Nil if it
    /// doesn't fit `body`, because then nobody could tell what the message would replace.
    init?(of body: String, message: String, text: String) {
        guard text.hasPrefix(message) else { return nil }
        let rest = text.dropFirst(message.count)
        let kept = rest.drop(while: \.isWhitespace)
        guard body.hasSuffix(kept) else { return nil }
        let own = body.dropLast(kept.count)
        ownText = own.lastIndex { !$0.isWhitespace }.map { String(own[...$0]) } ?? ""
        self.message = message
        self.rest = String(rest)
        basis = body
    }

    /// Whether `body` is, to the byte, the one that was divided. The engine takes no other either.
    func fits(_ body: String) -> Bool { body.utf8.elementsEqual(basis.utf8) }

    /// The same division for the message as the user sees it.
    func showing(_ message: String) -> Self {
        var copy = self
        copy.message = message
        return copy
    }

    /// The whole new body. Adding puts the message between the user's text and what stays.
    func body(_ placement: SuggestionPlacement) -> String {
        let above = placement == .replaceMessage || ownText.isEmpty ? "" : ownText + "\n\n"
        return above + message + rest
    }

    /// Whether accepting the message can lead to `body`.
    func makes(_ body: String) -> Bool {
        body == self.body(.replaceMessage) || body == self.body(.addBelowMessage)
    }
}
