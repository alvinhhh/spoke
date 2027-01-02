import Foundation

/// Splits a plain-text body into the user's message, the signature and quoted history.
/// The three parts always join back into the original text.
///
/// The message ends at the first line that looks like a signature separator, even one without
/// the usual trailing space, so a signature is not taken for the user's words. That is only a
/// guess, so changing the signature removes no more than what is clearly a signature.
struct MessageBody: Equatable, Sendable {
    private(set) var message: String
    /// Blank lines, the separator line and what follows it, up to any quoted text.
    private(set) var signature: String
    /// Blank lines and the quoted or forwarded message. After a signature this also holds
    /// everything below the first quoted line, such as answers between the quotes.
    private(set) var quote: String

    init(_ body: String) {
        let lines = BodyLines(body)
        let separator = lines.separators.first
        let quoteLine = separator.flatMap { lines.quote(after: $0) } ?? lines.finalQuote

        let quoteFloor = separator.map { lines.ranges[$0].upperBound } ?? body.startIndex
        let quoteIndex = quoteLine.map { max(lines.boundary(before: $0), quoteFloor) } ?? body.endIndex
        let signatureIndex = separator.map { lines.boundary(before: $0) } ?? quoteIndex

        message = String(body[..<signatureIndex])
        signature = String(body[signatureIndex..<quoteIndex])
        quote = String(body[quoteIndex...])
    }

    var text: String { message + signature + quote }

    /// The signature without its separator, or nil if there is none.
    var signatureText: String? {
        let block = signature.drop(while: \.isWhitespace)
        guard !block.isEmpty else { return nil }
        return block.drop { !$0.isNewline }.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// Whether the user's part contains quoted lines, such as when they answer between them.
    var messageHasQuotedLines: Bool {
        message.split(whereSeparator: \.isNewline).contains { $0.hasPrefix(">") }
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

    /// Removes the old signature if it is clearly one, and keeps everything else. `known` holds
    /// the user's saved signatures, which can be told apart from text typed below them.
    func replacingSignature(with newSignature: String?, known: [String] = []) -> String {
        let body = text
        let lines = BodyLines(body)
        let removed: Range<String.Index>
        if let old = lines.signature(known: known) {
            let restIsBlank = (old.upperBound..<lines.ranges.count).allSatisfy(lines.isBlank)
            removed = lines.boundary(before: old.lowerBound)
                ..< (restIsBlank ? body.endIndex : lines.ranges[old.upperBound - 1].upperBound)
        } else {
            let end = lines.finalQuote.map(lines.boundary) ?? body.endIndex
            removed = end..<end
        }

        let trimmed = newSignature?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let start = body[..<removed.lowerBound] + (trimmed.isEmpty ? "" : "\n\n-- \n" + trimmed)
        let rest = body[removed.upperBound...]
        let needsGap = !start.isEmpty && rest.first.map { !$0.isNewline } == true
        return String(start) + (needsGap ? "\n\n" : "") + rest
    }

    /// Whether changing the signature leaves text below a separator that may belong to it.
    func keepsTextBelowSeparator(known: [String] = []) -> Bool {
        let lines = BodyLines(text)
        guard let first = lines.separators.first else { return false }
        let removed = lines.signature(known: known) ?? 0..<0
        return (first..<(lines.quote(after: first) ?? lines.end)).contains {
            !removed.contains($0) && !lines.isBlank($0)
        }
    }
}

/// Finds the landmarks in a body. Works in whole lines.
private struct BodyLines {
    let body: String
    let ranges: [Range<String.Index>]
    /// First line of a forwarded message, or of quoted text with nothing below it.
    private(set) var finalQuote: Int?

    init(_ body: String) {
        self.body = body
        var ranges: [Range<String.Index>] = []
        var start = body.startIndex
        for index in body.indices where body[index].isNewline {
            ranges.append(start..<index)
            start = body.index(after: index)
        }
        ranges.append(start..<body.endIndex)
        self.ranges = ranges
        finalQuote = findFinalQuote()
    }

    /// Where the final quote starts, or the end of the text.
    var end: Int { finalQuote ?? ranges.count }

    /// Lines before the final quote that look like "-- ". Mail apps and users often drop the
    /// space, and some keyboards turn the dashes into one long dash.
    var separators: [Int] {
        (0..<end).filter { ["--", "\u{2014}"].contains(self[$0].trimmingCharacters(in: .whitespaces)) }
    }

    subscript(line: Int) -> Substring { body[ranges[line]] }

    func isBlank(_ line: Int) -> Bool { self[line].allSatisfy(\.isWhitespace) }

    /// The end of the last line with content before `line`, so blank lines go with what follows.
    func boundary(before line: Int) -> String.Index {
        (0..<line).last { !isBlank($0) }.map { ranges[$0].upperBound } ?? body.startIndex
    }

    /// The first quoted text below a separator, whether or not anything follows it.
    func quote(after separator: Int) -> Int? {
        let quoted = (separator + 1..<end).first { self[$0].hasPrefix(">") }
        return quoted.map(introduction) ?? finalQuote
    }

    /// The lines that are clearly a signature: a saved one, or else the paragraph directly
    /// below an exact "-- " line. Later paragraphs may be the user's own text.
    func signature(known: [String]) -> Range<Int>? {
        let separators = separators
        let saved = known
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .map { $0.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline).map(Self.trimmed) }
            .sorted { $0.count > $1.count }

        for separator in separators.reversed() {
            let limit = quote(after: separator) ?? end
            guard let first = (separator + 1..<limit).first(where: { !isBlank($0) }) else { continue }
            for signature in saved {
                let next = first + signature.count
                guard next <= limit, next == limit || isBlank(next) else { continue }
                if (first..<next).map({ Self.trimmed(self[$0]) }) == signature { return separator..<next }
            }
        }

        guard let separator = separators.last(where: { self[$0] == "-- " }) else { return nil }
        let rest = separator + 1..<(quote(after: separator) ?? end)
        let next = rest.first { isBlank($0) || separators.contains($0) } ?? rest.upperBound
        if next == rest.lowerBound, !rest.allSatisfy(isBlank) { return nil }
        return separator..<next
    }

    private static func trimmed(_ line: Substring) -> String { line.trimmingCharacters(in: .whitespaces) }

    private func findFinalQuote() -> Int? {
        let forwarded = ranges.indices.first {
            self[$0].hasPrefix("-----Original Message-----") || self[$0].hasPrefix("---------- Forwarded message")
        }
        if let forwarded { return forwarded }

        var start = ranges.count
        var hasQuote = false
        while start > 0 {
            if self[start - 1].hasPrefix(">") {
                hasQuote = true
            } else if !isBlank(start - 1) {
                break
            }
            start -= 1
        }
        return hasQuote ? introduction(before: start) : nil
    }

    /// Includes "On 3 June, dana@example.com wrote:", which may wrap onto a second line.
    private func introduction(before quote: Int) -> Int {
        guard let last = (0..<quote).last(where: { !isBlank($0) }), self[last].hasSuffix(":") else { return quote }
        if last > 0, !self[last].hasPrefix("On "), self[last - 1].hasPrefix("On ") { return last - 1 }
        return self[last].contains { $0.isNumber || $0 == "@" } ? last : quote
    }
}

/// The smallest single replacement that turns one text into another. Used to update the
/// text view without moving the caret or losing undo. The range is in UTF-16 units.
struct TextEdit: Equatable, Sendable {
    var range: NSRange
    var replacement: String

    init(from old: String, to new: String) {
        let prefix = zip(old, new).prefix { String($0).utf8.elementsEqual(String($1).utf8) }.count
        let oldRest = old.dropFirst(prefix)
        let newRest = new.dropFirst(prefix)
        let suffix = zip(oldRest.reversed(), newRest.reversed()).prefix { String($0).utf8.elementsEqual(String($1).utf8) }.count
        range = NSRange(
            location: old.prefix(prefix).utf16.count,
            length: oldRest.dropLast(suffix).utf16.count)
        replacement = String(newRest.dropLast(suffix))
    }
}
