import Foundation

/// Ranges use the same UTF-16 coordinates as the editor. Only these
/// attributes travel with the draft. The mail engine renders both parts.
struct DraftFormat: Codable, Equatable, Hashable, Sendable {
    enum Face: String, Codable, CaseIterable, Sendable {
        case arial, verdana, georgia, times, trebuchet, courier, tahoma, garamond
        var name: String {
            switch self {
            case .times: "Times New Roman"
            case .trebuchet: "Trebuchet MS"
            case .courier: "Courier New"
            default: rawValue.capitalized
            }
        }
    }
    enum Alignment: String, Codable, Sendable { case left, center, right }
    enum Trait: Int, Sendable {
        case bold = 1, italic = 2, underline = 4, strike = 8, quote = 16
    }
    var start = 0
    var length = 0
    var style = 0
    var font: Face?
    var size: Int?
    var color: Int?
    var highlight: Int?
    var link: String?
    var alignment: Alignment?
    var indent: Int?
    var image: Int?

    var range: NSRange { NSRange(location: start, length: length) }
    func contains(_ trait: Trait) -> Bool { style & trait.rawValue != 0 }

    mutating func set(_ trait: Trait, to value: Bool) {
        style = value ? style | trait.rawValue : style & ~trait.rawValue
    }

    func at(_ range: NSRange = NSRange(location: 0, length: 0)) -> Self {
        var copy = self
        copy.start = range.location
        copy.length = range.length
        return copy
    }

    /// The engine checks a proposed edit independently. Compare exact
    /// Unicode scalars so both sides agree even for composed characters.
    struct Edit {
        let range: NSRange
        let shift: Int

        init(from old: String, to new: String) {
            let a = old.unicodeScalars, b = new.unicodeScalars
            let prefix = zip(a, b).lazy.prefix(while: ==).count
            let first = a.dropFirst(prefix), second = b.dropFirst(prefix)
            let suffix = zip(first.reversed(), second.reversed()).lazy.prefix(while: ==).count
            var start = first.startIndex.utf16Offset(in: old)
            var end = first.suffix(suffix).startIndex.utf16Offset(in: old)
            shift = new.utf16.count - old.utf16.count
            // A range may not split CRLF, even when a newline changes form.
            if start > 0, a.prefix(prefix).last == "\r", first.first == "\n" || second.first == "\n" {
                start -= 1
            }
            if suffix > 0, first.suffix(suffix).first == "\n",
               a.dropLast(suffix).last == "\r" || b.dropLast(suffix).last == "\r" {
                end += 1
            }
            range = NSRange(location: start, length: end - start)
        }

        func apply(to runs: [DraftFormat]) -> [DraftFormat] {
            var result: [DraftFormat] = []
            var i = 0
            while i < runs.count {
                // A change of font or emphasis can split one link into
                // several runs. The entire label shares one destination.
                var end = i + 1
                if let url = runs[i].link {
                    while end < runs.count, runs[end].link == url,
                          NSMaxRange(runs[end - 1].range) == runs[end].start { end += 1 }
                }
                let changed = runs[i].start < NSMaxRange(range) && NSMaxRange(runs[end - 1].range) > range.location
                for var run in runs[i..<end] {
                    if changed { run.link = nil }
                    result.append(contentsOf: run.moving(past: self))
                }
                i = end
            }
            return result
        }
    }

    /// An external edit (suggestion, signature or snippet) can only keep
    /// styles on text it didn't replace. In particular, don't inherit a URL.
    private func moving(past edit: Edit) -> [Self] {
        let end = start + length
        if at() == Self() { return [] }
        var result: [Self] = []
        let before = min(end, edit.range.location)
        if before > start {
            result.append(at(NSRange(location: start, length: before - start)))
        }
        let after = max(start, NSMaxRange(edit.range))
        if end > after {
            result.append(at(NSRange(location: after + edit.shift, length: end - after)))
        }
        return result
    }

    static func destination(_ value: String) -> String? {
        var text = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, !text.contains(where: { $0.isWhitespace }),
              text.rangeOfCharacter(from: .controlCharacters.union(CharacterSet(charactersIn: "<>\"\\\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}"))) == nil else { return nil }
        if !text.contains(":") {
            text = (text.contains("@") && !text.contains("/") ? "mailto:" : "https://") + text
        }
        guard var url = URLComponents(string: text), let scheme = url.scheme?.lowercased(),
              url.user == nil, url.password == nil else { return nil }
        url.scheme = scheme
        switch scheme {
        case "https", "http":
            guard let host = url.host, !host.isEmpty else { return nil }
        case "mailto":
            guard url.query == nil, url.fragment == nil, url.host == nil, !url.percentEncodedPath.contains("%"),
                  !url.path.contains("/"), Recipient(url.path).isValid else { return nil }
        default: return nil
        }
        guard let result = url.url?.absoluteString, result.utf8.count <= 2048 else { return nil }
        return result
    }
}

extension ComposeDraft {
    var inlineFiles: Set<Int> { Set(formatting?.compactMap(\.image) ?? []) }

    /// A direct deletion in a text-only editor also deletes the inline file.
    mutating func editPlainText(_ text: String) {
        guard let formatting else { body = text; return }
        let edit = DraftFormat.Edit(from: body, to: text)
        var runs = edit.apply(to: formatting)
        removeUnusedPictures(from: &runs)
        replaceEditorContent(text, runs: runs)
    }

    /// AppKit undo can restore a picture after its file slot has been
    /// removed or reused. Match the original bytes, never a stale slot.
    mutating func applyEditorContent(_ text: String, runs: [DraftFormat], photos: [Int: ComposeAttachment]) {
        var next = runs
        var available = inlineFiles
        for i in next.indices {
            guard let index = next[i].image else { continue }
            guard let photo = photos[next[i].start] else {
                next[i].image = nil
                continue
            }
            if available.contains(index), attachments.indices.contains(index), attachments[index] == photo { continue }
            if let existing = available.first(where: { attachments.indices.contains($0) && attachments[$0] == photo }) {
                next[i].image = existing
            } else {
                next[i].image = attachments.count
                available.insert(attachments.count)
                attachments.append(photo)
            }
        }
        removeUnusedPictures(from: &next)
        replaceEditorContent(text, runs: next)
    }

    mutating func removeUnusedPictures(from next: inout [DraftFormat]) {
        var unused = inlineFiles
        guard !unused.isEmpty else { return }
        for run in next {
            if let file = run.image { unused.remove(file) }
        }
        for index in unused.sorted(by: >) where attachments.indices.contains(index) {
            attachments.remove(at: index)
            for i in next.indices {
                if let image = next[i].image, image > index { next[i].image = image - 1 }
            }
        }
    }

    mutating func replaceEditorContent(_ text: String, runs: [DraftFormat]) {
        // The text view has already moved all ranges, including during undo.
        formatting = nil
        body = text
        formatting = runs.isEmpty ? nil : runs
    }

    mutating func removeFile(at index: Int) {
        attachments.remove(at: index)
        guard let formatting else { return }
        let text = NSMutableString(string: body)
        var removed = 0
        var kept: [DraftFormat] = []
        for var run in formatting {
            run.start -= removed
            if let picture = run.image {
                if picture == index {
                    text.deleteCharacters(in: run.range)
                    removed += run.length
                    continue
                }
                if picture > index { run.image = picture - 1 }
            }
            kept.append(run)
        }
        replaceEditorContent(text as String, runs: kept)
    }
}
