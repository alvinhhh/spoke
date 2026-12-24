import Foundation

/// Splits a plain-text body into the user's message, the signature and quoted history.
/// The three parts always join back into the original text.
struct MessageBody: Equatable, Sendable {
    private(set) var message: String
    /// Blank lines, the "-- " line and the signature.
    private(set) var signature: String
    /// Blank lines and the quoted or forwarded message.
    private(set) var quote: String

    init(_ body: String) {
        let lines = Self.lines(of: body)

        /// The end of the last line with content before `line`, so blank lines go with what follows.
        func boundary(before line: Int, notBefore floor: String.Index) -> String.Index {
            let previous = lines[..<line].last { !Self.isBlank(body[$0]) }
            return max(previous?.upperBound ?? body.startIndex, floor)
        }

        let quoteLine = Self.quoteStart(in: body, lines: lines)
        let signatureLine = lines[..<(quoteLine ?? lines.count)].lastIndex { body[$0] == "-- " }

        let quoteFloor = signatureLine.map { lines[$0].upperBound } ?? body.startIndex
        let quoteIndex = quoteLine.map { boundary(before: $0, notBefore: quoteFloor) } ?? body.endIndex
        let signatureIndex = signatureLine.map { boundary(before: $0, notBefore: body.startIndex) } ?? quoteIndex

        message = String(body[..<signatureIndex])
        signature = String(body[signatureIndex..<quoteIndex])
        quote = String(body[quoteIndex...])
    }

    var text: String { message + signature + quote }

    /// The signature without its separator, or nil if there is none.
    var signatureText: String? {
        guard let marker = signature.range(of: "-- ") else { return nil }
        return signature[marker.upperBound...].trimmingCharacters(in: .whitespacesAndNewlines)
    }

    func replacingMessage(with newMessage: String) -> String {
        let rest = signature + quote
        let needsGap = !newMessage.isEmpty && rest.first.map { !$0.isNewline } == true
        return newMessage + (needsGap ? "\n\n" : "") + rest
    }

    func appendingToMessage(_ addition: String) -> String {
        let existing = message.replacingOccurrences(
            of: "\\s+$", with: "", options: .regularExpression)
        return replacingMessage(with: existing.isEmpty ? addition : existing + "\n\n" + addition)
    }

    func replacingSignature(with newSignature: String?) -> String {
        let trimmed = newSignature?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let block = trimmed.isEmpty ? "" : "\n\n-- \n" + trimmed
        let needsGap = !(message + block).isEmpty && quote.first.map { !$0.isNewline } == true
        return message + block + (needsGap ? "\n\n" : "") + quote
    }

    private static func isBlank(_ text: Substring) -> Bool { text.allSatisfy(\.isWhitespace) }

    private static func lines(of text: String) -> [Range<String.Index>] {
        var result: [Range<String.Index>] = []
        var start = text.startIndex
        for index in text.indices where text[index].isNewline {
            result.append(start..<index)
            start = text.index(after: index)
        }
        result.append(start..<text.endIndex)
        return result
    }

    private static func quoteStart(in body: String, lines: [Range<String.Index>]) -> Int? {
        let forwarded = lines.firstIndex {
            body[$0].hasPrefix("-----Original Message-----") || body[$0].hasPrefix("---------- Forwarded message")
        }
        if let forwarded { return forwarded }

        var start = lines.count
        var hasQuote = false
        while start > 0 {
            let line = body[lines[start - 1]]
            if line.hasPrefix(">") {
                hasQuote = true
            } else if !isBlank(line) {
                break
            }
            start -= 1
        }
        guard hasQuote else { return nil }

        // Include "On 3 June, dana@example.com wrote:", which may wrap onto a second line.
        guard start > 0, body[lines[start - 1]].hasSuffix(":") else { return start }
        let introduction = body[lines[start - 1]]
        if start > 1, !introduction.hasPrefix("On "), body[lines[start - 2]].hasPrefix("On ") { return start - 2 }
        if introduction.contains(where: { $0.isNumber || $0 == "@" }) { return start - 1 }
        return start
    }
}

extension ComposeDraft {
    /// Moves a new message to another account and swaps the signature with it. Returns
    /// false if a signature the user edited was left in place and needs a look.
    mutating func changeAccount(to newAccountId: String, signatures: [ComposerSignature]) -> Bool {
        guard !isIdentityLocked, newAccountId != accountId else { return true }
        accountId = newAccountId

        let parts = MessageBody(body)
        guard let current = parts.signatureText else { return true }
        let isKnown = signatures.contains {
            $0.text.trimmingCharacters(in: .whitespacesAndNewlines) == current
        }
        guard isKnown else { return false }
        let replacement = signatures.first { $0.accountId == newAccountId && $0.isDefault }
        body = parts.replacingSignature(with: replacement?.text)
        return true
    }
}

/// The smallest single replacement that turns one text into another. Used to update the
/// text view without moving the caret or losing undo. The range is in UTF-16 units.
struct TextEdit: Equatable, Sendable {
    var range: NSRange
    var replacement: String

    init(from old: String, to new: String) {
        let prefix = zip(old, new).prefix { $0 == $1 }.count
        let oldRest = old.dropFirst(prefix)
        let newRest = new.dropFirst(prefix)
        let suffix = zip(oldRest.reversed(), newRest.reversed()).prefix { $0 == $1 }.count
        range = NSRange(
            location: old.prefix(prefix).utf16.count,
            length: oldRest.dropLast(suffix).utf16.count)
        replacement = String(newRest.dropLast(suffix))
    }
}
