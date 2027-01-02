#if os(macOS)
import AppKit
import Observation

/// All commands use the message's selection, even while a menu or a sheet
/// has focus. AppKit records replacements in the same undo stack as typing.
@MainActor @Observable
final class BodyFormatting {
    @ObservationIgnored weak var view: MessageTextView?
    private(set) var current = DraftFormat()
    var visible = false
    var link: LinkEdit?

    struct LinkEdit: Identifiable {
        let id = UUID()
        let range: NSRange
        let original: String
        let target: String
    }

    private var editor: MessageTextView? {
        guard let view, view.isEditable, !view.hasMarkedText() else { return nil }
        return view
    }

    func refresh() {
        guard let view, let storage = view.textStorage, !view.hasMarkedText() else { return }
        let selection = view.selectedRange()
        var updated = BodyTypography.style(view.typingAttributes)
        if selection.length > 0, selection.location < storage.length {
            updated = BodyTypography.style(storage.attributes(at: selection.location, effectiveRange: nil))
        }
        if current != updated { current = updated }
    }

    func toggle(_ trait: DraftFormat.Trait) {
        let turnOn = !current.contains(trait)
        change(paragraph: trait == .quote) { $0.set(trait, to: turnOn) }
    }

    func indent(_ delta: Int) {
        change(paragraph: true) {
            let steps = min(8, max(0, ($0.indent ?? 0) + delta))
            $0.indent = steps == 0 ? nil : steps
        }
    }

    private func cycleFont(_ step: Int) {
        let faces: [DraftFormat.Face?] = [nil] + DraftFormat.Face.allCases.map(Optional.some)
        let index = faces.firstIndex(of: current.font) ?? 0
        let next = faces[(index + step + faces.count) % faces.count]
        change { $0.font = next }
    }

    private func changeSize(_ step: Int) {
        let sizes: [Int?] = [10, nil, 18, 26]
        let index = sizes.firstIndex(of: current.size) ?? 1
        let next = index + step
        guard sizes.indices.contains(next) else { return }
        change { $0.size = sizes[next] }
    }

    func change(paragraph: Bool = false, _ update: (inout DraftFormat) -> Void) {
        guard let view = editor, let storage = view.textStorage else { return }
        let selection = view.selectedRange()
        let range = paragraph ? (view.string as NSString).paragraphRange(for: selection) : selection
        let typing = BodyTypography.style(view.typingAttributes)
        if range.length > 0 {
            let replacement = BodyTypography.applying(update, to: storage.attributedSubstring(from: range))
            replace(range, with: replacement, selection: selection)
        }
        if selection.length == 0 {
            var next = typing
            update(&next)
            next.image = nil
            view.window?.makeFirstResponder(view)
            view.typingAttributes = BodyTypography.attributes(next)
        }
        refresh()
    }

    func startLink() {
        guard let view = editor, let storage = view.textStorage else { return }
        var range = view.selectedRange()
        let text = storage.string as NSString
        var url = ""
        if range.location < storage.length || range.location > 0 {
            let position = min(range.location, storage.length - 1)
            func destination(_ offset: Int) -> String? {
                BodyTypography.style(storage.attributes(at: offset, effectiveRange: nil)).link
            }
            if let found = destination(position) {
                url = found
                if range.length == 0 {
                    var start = position, end = position + 1
                    while start > 0 && destination(start - 1) == found { start -= 1 }
                    while end < storage.length && destination(end) == found { end += 1 }
                    range = NSRange(location: start, length: end - start)
                }
            }
        }
        link = LinkEdit(range: range, original: text.substring(with: range), target: url)
    }

    @discardableResult
    func finishLink(_ edit: LinkEdit, label: String, destination: String?) -> Bool {
        guard link?.id == edit.id, let view = editor, let storage = view.textStorage,
              NSMaxRange(edit.range) <= storage.length,
              (storage.string as NSString).substring(with: edit.range) == edit.original else { return false }
        let url = destination.flatMap(DraftFormat.destination)
        guard destination == nil || url != nil else { return false }
        let display = label.isEmpty ? (url ?? edit.original) : label
        let replacement: NSAttributedString
        if display == edit.original {
            replacement = BodyTypography.applying({ $0.link = url }, to: storage.attributedSubstring(from: edit.range))
        } else {
            guard !display.contains("\u{fffc}") else { return false }
            var format = current
            format.link = url
            format.image = nil
            replacement = NSAttributedString(string: display, attributes: BodyTypography.attributes(format))
        }
        let caret = NSRange(location: edit.range.location + replacement.length, length: 0)
        guard replace(edit.range, with: replacement, selection: caret) else { return false }
        link = nil
        var next = current
        next.link = nil
        next.image = nil
        view.typingAttributes = BodyTypography.attributes(next)
        refresh()
        return true
    }

    @discardableResult
    func insertPicture(index: Int, preview: NSTextAttachment) -> Bool {
        guard let view = editor else { return false }
        let range = view.selectedRange()
        let picture = DraftFormat(image: index)
        var attributes = BodyTypography.attributes(picture)
        attributes[.attachment] = preview
        let replacement = NSAttributedString(string: "\u{fffc}", attributes: attributes)
        guard replace(range, with: replacement, selection: NSRange(location: range.location + 1, length: 0)) else { return false }
        view.typingAttributes = BodyTypography.attributes(DraftFormat())
        refresh()
        return true
    }

    enum ListKind { case bullet, number }

    func paste(_ text: NSAttributedString) -> Bool {
        guard let view = editor, text.length > 0 else { return false }
        let range = view.selectedRange()
        let next = NSRange(location: range.location + text.length, length: 0)
        guard replace(range, with: text, selection: next) else { return false }
        // Punctuation following a pasted link shouldn't extend its label.
        var style = current
        style.link = nil
        style.image = nil
        view.typingAttributes = BodyTypography.attributes(style)
        refresh()
        return true
    }

    private static func prefix(in line: String) -> (kind: ListKind, number: Int, length: Int)? {
        if line.hasPrefix("• ") { return (.bullet, 0, 2) }
        let digits = line.prefix(while: { $0.isASCII && $0.isNumber })
        if digits.count <= 6, let n = Int(digits), line.dropFirst(digits.count).hasPrefix(". ") {
            return (.number, n, digits.count + 2)
        }
        return nil
    }

    /// Keep list markers in the text so recipients reading the plain part see them too.
    func list(_ kind: ListKind) {
        guard let view = editor, let storage = view.textStorage else { return }
        let selection = view.selectedRange()
        let range = (storage.string as NSString).paragraphRange(for: selection)
        let result = NSMutableAttributedString(attributedString: storage.attributedSubstring(from: range))
        var lines: [(offset: Int, old: Int)] = []
        var remove = true, pos = 0
        repeat {
            let line = (result.string as NSString).paragraphRange(for: NSRange(location: pos, length: 0))
            let prefix = Self.prefix(in: (result.string as NSString).substring(with: line))
            if prefix?.kind != kind { remove = false }
            lines.append((pos, prefix?.length ?? 0))
            pos = NSMaxRange(line)
        } while pos < result.length
        for (i, line) in lines.enumerated().reversed() {
            let marker = remove ? "" : kind == .bullet ? "• " : "\(i + 1). "
            var format = line.offset < result.length
                ? BodyTypography.style(result.attributes(at: line.offset, effectiveRange: nil)) : current
            format.link = nil
            format.image = nil
            result.replaceCharacters(in: NSRange(location: line.offset, length: line.old),
                with: NSAttributedString(string: marker, attributes: BodyTypography.attributes(format)))
        }
        let caret = max(range.location, selection.location + result.length - range.length)
        let selected = selection.length > 0 ? NSRange(location: range.location, length: result.length)
            : NSRange(location: caret, length: 0)
        replace(range, with: result, selection: selected)
    }

    func continueList() -> Bool {
        guard let view = editor, let storage = view.textStorage, view.selectedRange().length == 0 else { return false }
        let text = view.string as NSString
        let range = text.paragraphRange(for: view.selectedRange())
        let line = text.substring(with: range)
        guard let item = Self.prefix(in: line), view.selectedRange().location >= range.location + item.length else { return false }
        let exiting = line.dropFirst(item.length).allSatisfy(\.isWhitespace)
        let edit = exiting ? NSRange(location: range.location, length: item.length) : view.selectedRange()
        let marker = item.kind == .bullet ? "• " : "\(item.number + 1). "
        var format = current
        format.image = nil
        format.link = nil
        let insertion = NSMutableAttributedString(string: exiting ? "" : "\n" + marker, attributes: BodyTypography.attributes(format))
        let caret = NSRange(location: edit.location + insertion.length, length: 0)
        var tail = NSMaxRange(edit)
        if item.kind == .number {
            // Update only successive numbers in this list. Keep all intervening
            // styles and attachments in the same undo operation as Return.
            let indent = BodyTypography.style(storage.attributes(at: range.location, effectiveRange: nil)).indent
            var pos = NSMaxRange(range), expected = item.number + 1
            while pos < text.length {
                let next = text.paragraphRange(for: NSRange(location: pos, length: 0))
                guard let old = Self.prefix(in: text.substring(with: next)), old.kind == .number,
                      old.number == expected else { break }
                let style = BodyTypography.style(storage.attributes(at: pos, effectiveRange: nil))
                guard style.indent == indent, style.link == nil else { break }
                insertion.append(storage.attributedSubstring(from: NSRange(location: tail, length: pos - tail)))
                let number = expected + (exiting ? -1 : 1)
                insertion.append(NSAttributedString(string: "\(number). ", attributes: BodyTypography.attributes(style)))
                tail = pos + old.length
                pos = NSMaxRange(next)
                expected += 1
            }
        }
        return replace(NSRange(location: edit.location, length: tail - edit.location), with: insertion, selection: caret)
    }

    @discardableResult
    private func replace(_ range: NSRange, with text: NSAttributedString, selection: NSRange) -> Bool {
        guard let view = editor, let storage = view.textStorage else { return false }
        view.window?.makeFirstResponder(view)
        view.breakUndoCoalescing()
        guard view.shouldChangeText(in: range, replacementString: text.string) else { return false }
        storage.replaceCharacters(in: range, with: text)
        view.didChangeText()
        view.setSelectedRange(selection)
        view.scrollRangeToVisible(selection)
        view.breakUndoCoalescing()
        refresh()
        return true
    }

    func key(_ event: NSEvent) -> Bool {
        guard let view = editor, view.window?.firstResponder === view,
              let key = event.charactersIgnoringModifiers?.lowercased() else { return false }
        let flags = event.modifierFlags.intersection([.command, .option, .control, .shift])
        switch (key, flags) {
        case ("b", .command): toggle(.bold)
        case ("i", .command): toggle(.italic)
        case ("u", .command): toggle(.underline)
        case ("k", .command): startLink()
        case ("v", [.command, .shift]): view.pasteAsPlainText(nil)
        case ("\\", .command): change { $0 = DraftFormat() }
        case ("7", [.command, .shift]), ("&", [.command, .shift]): list(.number)
        case ("8", [.command, .shift]), ("*", [.command, .shift]): list(.bullet)
        case ("9", [.command, .shift]), ("(", [.command, .shift]): toggle(.quote)
        case ("5", [.command, .shift]), ("%", [.command, .shift]): cycleFont(-1)
        case ("6", [.command, .shift]), ("^", [.command, .shift]): cycleFont(1)
        case ("-", [.command, .shift]), ("_", [.command, .shift]): changeSize(-1)
        case ("=", [.command, .shift]), ("+", [.command, .shift]): changeSize(1)
        case ("x", [.command, .shift]): toggle(.strike)
        case ("[", .command): indent(-1)
        case ("]", .command): indent(1)
        case ("l", [.command, .shift]): change(paragraph: true) { $0.alignment = .left }
        case ("e", [.command, .shift]): change(paragraph: true) { $0.alignment = .center }
        case ("r", [.command, .shift]): change(paragraph: true) { $0.alignment = .right }
        default: return false
        }
        return true
    }
}
#endif
