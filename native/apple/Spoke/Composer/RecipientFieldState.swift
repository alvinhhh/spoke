import Foundation

struct Recipient: Equatable, Sendable, Identifiable {
    let id: UUID
    /// The text as typed or pasted, kept so nothing is lost.
    let raw: String
    let name: String
    let address: String

    init(_ text: String, id: UUID = UUID()) {
        self.id = id
        raw = text.trimmingCharacters(in: .whitespaces)
        if raw.hasSuffix(">"), let open = raw.lastIndex(of: "<") {
            address = raw[raw.index(after: open)...].dropLast().trimmingCharacters(in: .whitespaces)
            name = raw[..<open]
                .trimmingCharacters(in: .whitespaces)
                .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
                .replacingOccurrences(of: "\\\"", with: "\"")
        } else {
            address = raw
            name = ""
        }
    }

    /// The name alone would be misleading if it looks like some other address.
    var displayName: String { name.isEmpty || name.contains("@") ? raw : name }

    /// Catches typing mistakes. The provider has the final say.
    var isValid: Bool {
        let parts = address.split(separator: "@", omittingEmptySubsequences: false)
        guard parts.count == 2, !parts[0].isEmpty else { return false }
        let forbidden: (Character) -> Bool = { $0.isWhitespace || "<>()[],;:\"\\".contains($0) }
        guard !address.contains(where: forbidden) else { return false }
        guard !parts[0].hasPrefix("."), !parts[0].hasSuffix("."), !parts[0].contains("..") else { return false }
        let labels = parts[1].split(separator: ".", omittingEmptySubsequences: false)
        return labels.count >= 2 && labels.allSatisfy {
            !$0.isEmpty && !$0.hasPrefix("-") && !$0.hasSuffix("-")
        }
    }
}

/// Edits one recipient line. `serialized` always includes text that is still being typed,
/// so autosave never drops a half-finished address.
struct RecipientFieldState: Equatable, Sendable {
    private(set) var recipients: [Recipient] = []
    private(set) var entry = ""

    init(_ text: String = "") { load(text) }

    var serialized: String {
        let pending = entry.trimmingCharacters(in: .whitespaces)
        return (recipients.map(\.raw) + (pending.isEmpty ? [] : [pending])).joined(separator: ", ")
    }

    /// Takes a value from the host, unless it is the one this state just produced.
    mutating func sync(from text: String) {
        if text != serialized { load(text) }
    }

    /// Handles typing and pasting. Finished addresses move out of the entry.
    mutating func type(_ text: String) {
        let (complete, rest) = Self.split(text)
        complete.forEach { add($0) }
        entry = complete.isEmpty ? rest : String(rest.drop(while: \.isWhitespace))
        if entry.last == " ", Recipient(entry).isValid { commit() }
    }

    mutating func commit() {
        add(entry)
        entry = ""
    }

    mutating func remove(_ id: Recipient.ID) {
        recipients.removeAll { $0.id == id }
    }

    /// Puts a finished recipient back in the entry, keeping whatever was being typed.
    mutating func edit(_ id: Recipient.ID) {
        guard let recipient = recipients.first(where: { $0.id == id }) else { return }
        remove(id)
        commit()
        entry = recipient.raw
    }

    mutating func removeLast() {
        if entry.isEmpty { _ = recipients.popLast() }
    }

    private mutating func load(_ text: String) {
        recipients = []
        entry = ""
        let (complete, rest) = Self.split(text)
        (complete + [rest]).forEach { add($0) }
    }

    private mutating func add(_ text: String) {
        let recipient = Recipient(text)
        guard !recipient.raw.isEmpty else { return }
        let isRepeat = recipients.contains {
            $0.address.caseInsensitiveCompare(recipient.address) == .orderedSame
        }
        if !isRepeat { recipients.append(recipient) }
    }

    /// Splits on commas, semicolons and line breaks, except commas and semicolons inside
    /// quotes or angle brackets. The last part has no separator after it yet.
    static func split(_ text: String) -> (complete: [String], rest: String) {
        var complete: [String] = []
        var current = ""
        var isQuoted = false, isEscaped = false, isBracketed = false
        for character in text {
            if character.isNewline || (!isQuoted && !isBracketed && (character == "," || character == ";")) {
                complete.append(current)
                current = ""
                isQuoted = false
                isEscaped = false
                isBracketed = false
                continue
            }
            if character.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) {
                continue
            }
            if isEscaped {
                isEscaped = false
            } else if character == "\\" {
                isEscaped = isQuoted
            } else if character == "\"" {
                isQuoted.toggle()
            } else if !isQuoted, character == "<" {
                isBracketed = true
            } else if !isQuoted, character == ">" {
                isBracketed = false
            }
            current.append(character)
        }
        return (complete, current)
    }
}
