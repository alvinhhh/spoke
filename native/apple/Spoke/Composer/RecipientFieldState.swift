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
        if let parts = Self.parts(of: raw) {
            (name, address) = parts
        } else {
            // Not valid as an address, so it is shown and kept whole.
            name = ""
            address = raw
        }
    }

    /// Splits `Dana <dana@example.com>`. Returns nil if there is any other way to read it, such
    /// as two recipients with no comma between them.
    private static func parts(of raw: String) -> (name: String, address: String)? {
        guard raw.hasSuffix(">"), let open = raw.lastIndex(of: "<") else { return nil }
        let address = raw[raw.index(after: open)...].dropLast().trimmingCharacters(in: .whitespaces)
        let label = raw[..<open].trimmingCharacters(in: .whitespaces)
        guard !address.isEmpty else { return nil }

        var unquoted = ""
        var isQuoted = false, isEscaped = false
        for character in label {
            if isEscaped {
                isEscaped = false
            } else if isQuoted, character == "\\" {
                isEscaped = true
            } else if character == "\"" {
                isQuoted.toggle()
            } else if !isQuoted {
                unquoted.append(character)
            }
        }
        // An address outside quotes may be another recipient, unless it repeats this one.
        let isAmbiguous = unquoted.contains("@") && label.caseInsensitiveCompare(address) != .orderedSame
        guard !isQuoted, !isAmbiguous, !unquoted.contains(where: { "<>".contains($0) }) else { return nil }

        let name = label
            .trimmingCharacters(in: CharacterSet(charactersIn: "\""))
            .replacingOccurrences(of: "\\\"", with: "\"")
        return (name, address)
    }

    /// What goes in the draft: the address alone, or the text as typed if it is not valid.
    var serialized: String { isValid ? address : raw }

    /// The name alone would be misleading if it looks like some other address.
    var displayName: String { name.isEmpty || name.contains("@") ? raw : name }

    /// Two people with the same display name must still be distinguishable.
    var spokenLabel: String {
        guard isValid else { return "\(raw), not one complete email address" }
        return name.isEmpty ? address : "\(name), \(address)"
    }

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

/// Edits one recipient line. Names are kept here for display. `serialized` always includes text that is still being typed,
/// so autosave never drops a half-finished address.
struct RecipientFieldState: Equatable, Sendable {
    private(set) var recipients: [Recipient] = []
    private(set) var entry = ""
    /// Keep a correction in the same place in the address list, including in autosaves.
    private var insertion: Int?

    init(_ text: String = "") { load(text) }

    var serialized: String {
        var all = recipients
        all.insert(Recipient(entry), at: insertion ?? all.endIndex)
        return Self.join(all)
    }

    /// Rewrites a recipient line with bare addresses. Leaves a value made by `serialized` as it
    /// is, repeats included, so it never disturbs an address that is still being typed.
    static func bareAddresses(in text: String) -> String {
        let (complete, rest) = split(text)
        return join((complete + [rest]).map { Recipient($0) })
    }

    private static func join(_ recipients: [Recipient]) -> String {
        recipients.map(\.serialized).filter { !$0.isEmpty }.joined(separator: ", ")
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
        if !complete.isEmpty && entry.isEmpty { insertion = nil }
        if entry.last == " ", Recipient(entry).isValid { commit() }
    }

    mutating func commit() {
        add(entry)
        entry = ""
        insertion = nil
    }

    mutating func remove(_ id: Recipient.ID) {
        guard let index = recipients.firstIndex(where: { $0.id == id }) else { return }
        recipients.remove(at: index)
        if let insertion, index < insertion { self.insertion = insertion - 1 }
    }

    /// Puts a finished recipient back in the entry, keeping whatever was being typed.
    mutating func edit(_ id: Recipient.ID) {
        guard recipients.contains(where: { $0.id == id }) else { return }
        commit()
        guard let index = recipients.firstIndex(where: { $0.id == id }) else { return }
        insertion = index
        entry = recipients.remove(at: index).raw
    }

    mutating func removeLast() {
        if entry.isEmpty, let last = recipients.last { remove(last.id) }
    }

    private mutating func load(_ text: String) {
        recipients = []
        entry = ""
        insertion = nil
        let (complete, rest) = Self.split(text)
        (complete + [rest]).forEach { add($0) }
    }

    private mutating func add(_ text: String) {
        let recipient = Recipient(text)
        guard !recipient.raw.isEmpty else { return }
        let isRepeat = recipients.contains {
            $0.address.caseInsensitiveCompare(recipient.address) == .orderedSame
        }
        guard !isRepeat else { return }
        if let insertion {
            recipients.insert(recipient, at: insertion)
            self.insertion = insertion + 1
        } else {
            recipients.append(recipient)
        }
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
