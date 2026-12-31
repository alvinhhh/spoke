#if os(macOS)
import SwiftUI

/// AppKit's field editor normally consumes the arrow keys to move the insertion point.
/// Only intercept commands aimed at this field, after the input method has handled them.
struct DesktopSearchInput: NSViewRepresentable {
    @Binding var search: String
    var advance: ((Int) -> Void)? = nil
    let submit: () -> Void
    let close: () -> Void
    var onBlur: ((_ movingToSearch: Bool) -> Void)? = nil
    enum Purpose { case commands, query, sender }
    let purpose: Purpose

    final class Field: NSTextField {
        var isQuery = false

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            DispatchQueue.main.async { [weak self, weak window] in
                guard let self, let window, self.window === window else { return }
                if window.makeFirstResponder(self), self.isQuery,
                   let editor = self.currentEditor() {
                    editor.selectedRange = NSRange(location: editor.string.utf16.count, length: 0)
                    editor.scrollRangeToVisible(editor.selectedRange)
                }
            }
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var input: DesktopSearchInput
        init(_ input: DesktopSearchInput) { self.input = input }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSTextField else { return }
            input.search = field.currentEditor()?.string ?? field.stringValue
        }

        func controlTextDidEndEditing(_ notification: Notification) {
            guard let blur = input.onBlur, let field = notification.object as? NSTextField else { return }
            DispatchQueue.main.async { [weak field] in
                guard let field, field.window != nil, field.currentEditor() == nil else { return }
                let editor = field.window?.firstResponder as? NSTextView
                blur((editor?.delegate as? Field)?.isQuery == true)
            }
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            guard !textView.hasMarkedText() else { return false }
            switch selector {
            case #selector(NSResponder.moveDown(_:)), #selector(NSResponder.moveUp(_:)):
                guard let advance = input.advance else { return false }
                advance(selector == #selector(NSResponder.moveDown(_:)) ? 1 : -1)
            case #selector(NSResponder.insertNewline(_:)),
                 #selector(NSResponder.insertTab(_:)) where input.purpose == .sender:
                // An input method may have committed the last word in this event.
                if input.purpose == .sender, input.search != textView.string { input.search = textView.string }
                input.submit()
            case #selector(NSResponder.insertBacktab(_:)) where input.purpose == .sender:
                input.close()
            case #selector(NSResponder.cancelOperation(_:)): input.close()
            default: return false
            }
            return true
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }
    func makeNSView(context: Context) -> Field {
        let field = Field()
        field.stringValue = search
        field.isQuery = purpose == .query
        field.font = .systemFont(ofSize: purpose == .commands ? 15 : 13)
        field.isBordered = false
        field.focusRingType = .none
        field.drawsBackground = false
        field.isAutomaticTextCompletionEnabled = false
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        switch purpose {
        case .commands:
            field.placeholderString = "Search commands"
            field.setAccessibilityLabel("Search commands")
            field.setAccessibilityHelp("Use the up and down arrow keys to select a command. Press Return to run it.")
            field.setAccessibilityIdentifier("commands.search")
        case .query:
            field.cell?.usesSingleLineMode = true
            field.cell?.isScrollable = true
            field.placeholderString = "Search"
            field.setAccessibilityLabel("Search")
            field.setAccessibilityIdentifier("mail.search")
        case .sender:
            field.placeholderString = "Name or email"
            field.setAccessibilityLabel("From")
            field.setAccessibilityHelp("Tab applies the sender and returns to Search. Shift-Tab cancels.")
            field.setAccessibilityIdentifier("mail.search.sender")
        }
        field.delegate = context.coordinator
        return field
    }

    func updateNSView(_ field: Field, context: Context) {
        context.coordinator.input = self
        if let editor = field.currentEditor() as? NSTextView {
            // A filter or suggested search can replace the query without moving focus.
            // Leave ordinary keystrokes, selection and input method composition alone.
            guard field.isQuery, editor.string != search, !editor.hasMarkedText() else { return }
            editor.string = search
            editor.setSelectedRange(NSRange(location: search.utf16.count, length: 0))
            editor.scrollRangeToVisible(editor.selectedRange())
        } else if field.stringValue != search {
            field.stringValue = search
        }
    }
}
#endif
