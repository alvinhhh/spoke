#if os(macOS)
import SwiftUI

/// AppKit's field editor normally consumes the arrow keys to move the insertion point.
/// Only intercept commands aimed at this field, after the input method has handled them.
struct PaletteInput: NSViewRepresentable {
    @Binding var search: String
    let advance: (Int) -> Void
    let submit: () -> Void
    let close: () -> Void

    final class Field: NSTextField {
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let window else { return }
            DispatchQueue.main.async { [weak self, weak window] in
                guard let self, let window, self.window === window else { return }
                window.makeFirstResponder(self)
            }
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var input: PaletteInput
        init(_ input: PaletteInput) { self.input = input }

        func controlTextDidChange(_ notification: Notification) {
            guard let field = notification.object as? NSTextField else { return }
            input.search = field.currentEditor()?.string ?? field.stringValue
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy selector: Selector) -> Bool {
            guard !textView.hasMarkedText() else { return false }
            switch selector {
            case #selector(NSResponder.moveDown(_:)): input.advance(1)
            case #selector(NSResponder.moveUp(_:)): input.advance(-1)
            case #selector(NSResponder.insertNewline(_:)): input.submit()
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
        field.font = .systemFont(ofSize: 15)
        field.placeholderString = "Search commands"
        field.isBordered = false
        field.focusRingType = .none
        field.drawsBackground = false
        field.isAutomaticTextCompletionEnabled = false
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.setAccessibilityLabel("Search commands")
        field.setAccessibilityHelp("Use the up and down arrow keys to select a command. Press Return to run it.")
        field.setAccessibilityIdentifier("commands.search")
        field.delegate = context.coordinator
        return field
    }

    func updateNSView(_ field: Field, context: Context) {
        context.coordinator.input = self
        if field.stringValue != search && field.currentEditor() == nil { field.stringValue = search }
    }
}
#endif
