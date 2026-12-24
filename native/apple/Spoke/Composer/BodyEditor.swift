import SwiftUI

/// Lets the composer insert at the caret and move focus into the message.
@MainActor
final class BodyEditorHandle {
    #if os(macOS)
    fileprivate weak var view: NSTextView?
    #else
    fileprivate weak var view: UITextView?
    #endif
    fileprivate var hasPlacedCaret = false

    /// Inserts at the caret and supports undo. Returns false if the user has not been in the
    /// message yet, because there is no meaningful caret position then.
    func insert(_ text: String) -> Bool {
        guard let view, hasPlacedCaret, view.isEditable else { return false }
        #if os(macOS)
        view.breakUndoCoalescing()
        view.insertText(text, replacementRange: view.selectedRange())
        view.breakUndoCoalescing()
        #else
        view.insertText(text)
        #endif
        focus()
        return true
    }

    /// `offset` is in UTF-16 units and applies only until the user places the caret.
    func focus(at offset: Int = 0) {
        guard let view else { return }
        #if os(macOS)
        if !hasPlacedCaret {
            view.setSelectedRange(NSRange(location: min(offset, view.string.utf16.count), length: 0))
        }
        view.window?.makeFirstResponder(view)
        #else
        if !hasPlacedCaret {
            view.selectedRange = NSRange(location: min(offset, view.text.utf16.count), length: 0)
        }
        view.becomeFirstResponder()
        #endif
    }
}

#if os(macOS)

private final class MessageTextView: NSTextView {
    var onFocus: (() -> Void)?

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { onFocus?() }
        return accepted
    }
}

/// A plain-text editor that keeps the caret and undo history when the text changes from outside.
struct BodyEditor: NSViewRepresentable {
    let text: String
    let isEditable: Bool
    let handle: BodyEditorHandle
    let onEdit: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(onEdit: onEdit) }

    func makeNSView(context: Context) -> NSScrollView {
        let view = MessageTextView(usingTextLayoutManager: false)
        view.delegate = context.coordinator
        view.isRichText = false
        view.importsGraphics = false
        view.allowsUndo = true
        view.usesFindBar = true
        view.isContinuousSpellCheckingEnabled = true
        view.isAutomaticDashSubstitutionEnabled = false
        view.isAutomaticQuoteSubstitutionEnabled = false
        view.font = .preferredFont(forTextStyle: .body)
        view.textColor = .textColor
        view.drawsBackground = false
        view.textContainerInset = NSSize(width: 11, height: 10)
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        view.textContainer?.widthTracksTextView = true
        view.string = text
        view.setSelectedRange(NSRange(location: 0, length: 0))
        view.setAccessibilityLabel("Message")
        view.onFocus = { [weak handle] in handle?.hasPlacedCaret = true }
        handle.view = view

        let scroll = NSScrollView()
        scroll.documentView = view
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        context.coordinator.onEdit = onEdit
        context.coordinator.apply(text, to: view)
        view.isEditable = isEditable
        view.isSelectable = true
        handle.view = view
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var onEdit: (String) -> Void
        private var isApplying = false

        init(onEdit: @escaping (String) -> Void) { self.onEdit = onEdit }

        func textDidChange(_ notification: Notification) {
            guard !isApplying, let view = notification.object as? NSTextView else { return }
            onEdit(view.string)
        }

        func apply(_ text: String, to view: NSTextView) {
            guard view.string != text else { return }
            isApplying = true
            defer { isApplying = false }
            if view.hasMarkedText() { view.unmarkText() }

            let wasEditable = view.isEditable
            view.isEditable = true
            defer { view.isEditable = wasEditable }

            // Otherwise undo would treat this change as part of the typing before it.
            view.breakUndoCoalescing()
            defer { view.breakUndoCoalescing() }
            let edit = TextEdit(from: view.string, to: text)
            if view.shouldChangeText(in: edit.range, replacementString: edit.replacement) {
                view.textStorage?.replaceCharacters(in: edit.range, with: edit.replacement)
                view.didChangeText()
            }
        }
    }
}

#else

/// A plain-text editor that keeps the caret and undo history when the text changes from outside.
struct BodyEditor: UIViewRepresentable {
    let text: String
    let isEditable: Bool
    let handle: BodyEditorHandle
    let onEdit: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(handle: handle, onEdit: onEdit) }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.delegate = context.coordinator
        view.font = .preferredFont(forTextStyle: .body)
        view.adjustsFontForContentSizeCategory = true
        view.backgroundColor = .clear
        view.smartDashesType = .no
        view.smartQuotesType = .no
        view.textContainerInset = UIEdgeInsets(top: 10, left: 11, bottom: 10, right: 11)
        view.text = text
        view.selectedRange = NSRange(location: 0, length: 0)
        view.accessibilityLabel = "Message"
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        handle.view = view
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.onEdit = onEdit
        context.coordinator.apply(text, to: view)
        if view.isEditable != isEditable { view.isEditable = isEditable }
        handle.view = view
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var onEdit: (String) -> Void
        private let handle: BodyEditorHandle
        private var isApplying = false

        init(handle: BodyEditorHandle, onEdit: @escaping (String) -> Void) {
            self.handle = handle
            self.onEdit = onEdit
        }

        func textViewDidBeginEditing(_ textView: UITextView) { handle.hasPlacedCaret = true }

        func textViewDidChange(_ textView: UITextView) {
            if !isApplying { onEdit(textView.text) }
        }

        func apply(_ text: String, to view: UITextView) {
            guard view.text != text else { return }
            isApplying = true
            defer { isApplying = false }
            if view.markedTextRange != nil { view.unmarkText() }

            let edit = TextEdit(from: view.text, to: text)
            if let start = view.position(from: view.beginningOfDocument, offset: edit.range.location),
               let end = view.position(from: start, offset: edit.range.length),
               let range = view.textRange(from: start, to: end) {
                view.replace(range, withText: edit.replacement)
            }
            if view.text != text {
                view.text = text
                view.undoManager?.removeAllActions()
            }
        }
    }
}

#endif
