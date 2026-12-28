import SwiftUI

/// Lets the composer insert at the caret and move focus into the message.
@MainActor
final class BodyEditorHandle {
    #if os(macOS)
    fileprivate weak var view: NSTextView?
    private var initialCaret: Int?

    // The editor can appear before its AppKit view is attached, especially
    // when Undo replaces an outbox item with a saved reply.
    func requestInitialFocus(at offset: Int) {
        initialCaret = offset
        focusWhenAttached()
    }

    func cancelInitialFocus() { initialCaret = nil }

    fileprivate func focusWhenAttached() {
        guard initialCaret != nil, let view, view.window != nil else { return }
        DispatchQueue.main.async { [weak self, weak view] in
            guard let self, let view, self.view === view, let window = view.window,
                  let offset = self.initialCaret else { return }
            self.initialCaret = nil
            guard view.isEditable, !view.hasMarkedText(), !self.hasPlacedCaret,
                  window.attachedSheet == nil,
                  !((window.firstResponder as? NSTextView)?.isEditable == true && window.firstResponder !== view) else { return }
            self.focus(at: offset)
        }
    }
    #else
    fileprivate weak var view: UITextView?
    #endif
    /// Shift-Tab leaves the message for the field above it.
    var onBacktab: (() -> Void)?
    fileprivate var hasPlacedCaret = false

    /// Autosave includes unfinished input for recovery. Only use a settled draft for
    /// sending or for edits that would replace the keyboard's composition.
    func isReady(for body: String) -> Bool {
        guard let view else { return true }
        #if os(macOS)
        return !view.hasMarkedText() && view.string.utf8.elementsEqual(body.utf8)
        #else
        return view.markedTextRange == nil && view.text.utf8.elementsEqual(body.utf8)
        #endif
    }

    /// Inserts at the caret and supports undo. The caller checks readiness before
    /// falling back to appending when the user hasn't placed the caret yet.
    func insert(_ text: String) -> Bool {
        guard let view, hasPlacedCaret, view.isEditable else { return false }
        #if os(macOS)
        view.breakUndoCoalescing()
        view.insertText(text, replacementRange: view.selectedRange())
        view.breakUndoCoalescing()
        #else
        guard view.markedTextRange == nil else { return false }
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

/// Where a plain-text body shows its signature in a quieter color.
enum BodySignature {
    /// Avoids a full message parse on every keystroke in large pasted drafts.
    static let longestParsedBody = 32_768

    /// From the separator line up to any quoted text, in UTF-16 units. The blank lines above the
    /// separator are left out, so text typed there never starts in the signature's color.
    static func range(in body: String) -> NSRange? {
        guard body.utf16.count <= longestParsedBody else { return nil }
        // Text from a text view is a bridged NSString, which is slow to walk by character.
        var body = body
        body.makeContiguousUTF8()
        let parts = MessageBody(body)
        let gap = parts.signature.prefix(while: \.isWhitespace).utf16.count
        let length = parts.signature.utf16.count - gap
        guard length > 0 else { return nil }
        return NSRange(location: parts.message.utf16.count + gap, length: length)
    }

    #if !os(macOS)
    static let color = UIColor { traits in
        UIColor(traits.accessibilityContrast == .high ? MailColor.read : MailColor.secondary)
            .resolvedColor(with: traits)
    }
    #endif
}

#if os(macOS)

final class MessageTextView: NSTextView {
    var onFocus: (() -> Void)?
    var onAttach: (() -> Void)?
    var onBacktab: (() -> Void)?
    private var leading: CGFloat = 0
    private var trailing: CGFloat = 0

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil { onAttach?() }
    }

    /// Space around the text. It belongs to the view, so a click beside a line still places the
    /// caret and the scroll bar stays at the edge.
    func setMargins(leading: CGFloat, trailing: CGFloat) {
        guard leading != self.leading || trailing != self.trailing else { return }
        self.leading = leading
        self.trailing = trailing
        fitColumn()
        invalidateTextContainerOrigin()
        needsDisplay = true
    }

    private var padding: CGFloat { textContainer?.lineFragmentPadding ?? 0 }

    // AppKit's own inset is the same on both sides.
    override var textContainerOrigin: NSPoint {
        NSPoint(x: leading - padding, y: textContainerInset.height)
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        fitColumn()
    }

    private func fitColumn() {
        guard let textContainer else { return }
        let width = max(40, bounds.width - leading - trailing + 2 * padding)
        // Text that wraps again changes the height, which comes back here with the same width.
        guard textContainer.size.width != width else { return }
        textContainer.size = NSSize(width: width, height: .greatestFiniteMagnitude)
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { onFocus?() }
        return accepted
    }

    override func insertBacktab(_ sender: Any?) { onBacktab?() }
}

/// A plain-text editor that keeps the caret and undo history when the text changes from outside.
struct BodyEditor: NSViewRepresentable {
    let text: String
    let isEditable: Bool
    /// From the edges of the view to the text.
    let leading: CGFloat
    let trailing: CGFloat
    let handle: BodyEditorHandle
    let verticalInset: CGFloat
    let onEdit: (String) -> Void

    static let fontSize = max(15, NSFont.preferredFont(forTextStyle: .body).pointSize)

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
        view.font = .systemFont(ofSize: Self.fontSize)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 3
        view.defaultParagraphStyle = paragraph
        view.textColor = ComposerStyle.native(MailColor.ink)
        view.drawsBackground = false
        view.textContainerInset = NSSize(width: 0, height: verticalInset)
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: .greatestFiniteMagnitude)
        view.textContainer?.widthTracksTextView = false
        view.setMargins(leading: leading, trailing: trailing)
        view.string = text
        context.coordinator.markFooter(in: view)
        view.setSelectedRange(NSRange(location: 0, length: 0))
        view.setAccessibilityLabel("Message")
        view.onFocus = { [weak handle] in handle?.hasPlacedCaret = true }
        view.onAttach = { [weak handle] in handle?.focusWhenAttached() }
        view.onBacktab = { [weak handle] in handle?.onBacktab?() }
        handle.view = view

        let scroll = NSScrollView()
        scroll.documentView = view
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? MessageTextView else { return }
        if view.textContainerInset.height != verticalInset {
            view.textContainerInset = NSSize(width: 0, height: verticalInset)
        }
        view.setMargins(leading: leading, trailing: trailing)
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
        private let footerColor = ComposerStyle.native(MailColor.secondary)

        init(onEdit: @escaping (String) -> Void) { self.onEdit = onEdit }

        func textDidChange(_ notification: Notification) {
            guard !isApplying, let view = notification.object as? NSTextView else { return }
            markFooter(in: view)
            onEdit(view.string)
        }

        // Layout attributes never enter the draft or the undo manager.
        func markFooter(in view: NSTextView) {
            guard !view.hasMarkedText(), let layout = view.layoutManager else { return }
            let body = view.string
            let length = body.utf16.count
            layout.removeTemporaryAttribute(.foregroundColor, forCharacterRange: NSRange(location: 0, length: length))
            // Avoid a full message parse on every keystroke in large pasted drafts.
            guard length > 0, length <= 32_768 else { return }
            let start = MessageBody(body).message.utf16.count
            guard start < length else { return }
            layout.addTemporaryAttribute(.foregroundColor, value: footerColor,
                                         forCharacterRange: NSRange(location: start, length: length - start))
        }

        func apply(_ text: String, to view: NSTextView) {
            // An unrelated SwiftUI refresh must not commit or replace marked input.
            guard !view.hasMarkedText(), !view.string.utf8.elementsEqual(text.utf8) else { return }
            isApplying = true
            defer { isApplying = false }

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
                markFooter(in: view)
            }
        }
    }
}

#else

private final class MessageTextView: UITextView {
    var onBacktab: (() -> Void)?

    override var keyCommands: [UIKeyCommand]? {
        let back = UIKeyCommand(input: "\t", modifierFlags: .shift, action: #selector(backtab))
        back.wantsPriorityOverSystemBehavior = true
        return [back] + (super.keyCommands ?? [])
    }

    @objc private func backtab() { onBacktab?() }
}

/// A plain-text editor that keeps the caret and undo history when the text changes from outside.
struct BodyEditor: UIViewRepresentable {
    let text: String
    let isEditable: Bool
    /// From the edges of the view to the text.
    let leading: CGFloat
    let trailing: CGFloat
    let handle: BodyEditorHandle
    let verticalInset: CGFloat
    let onEdit: (String) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(handle: handle, onEdit: onEdit) }

    /// The text view adds 5 pt of its own on each side.
    private var insets: UIEdgeInsets { UIEdgeInsets(top: verticalInset, left: leading - 5, bottom: verticalInset, right: trailing - 5) }

    func makeUIView(context: Context) -> UITextView {
        let view = MessageTextView()
        view.onBacktab = { [weak handle] in handle?.onBacktab?() }
        view.delegate = context.coordinator
        view.font = .preferredFont(forTextStyle: .body)
        view.adjustsFontForContentSizeCategory = true
        view.backgroundColor = .clear
        view.smartDashesType = .no
        view.smartQuotesType = .no
        view.textContainerInset = insets
        view.text = text
        view.selectedRange = NSRange(location: 0, length: 0)
        context.coordinator.markSignature(in: view)
        view.accessibilityLabel = "Message"
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        handle.view = view
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.onEdit = onEdit
        context.coordinator.apply(text, to: view)
        if view.textContainerInset != insets { view.textContainerInset = insets }
        if view.isEditable != isEditable { view.isEditable = isEditable }
        handle.view = view
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var onEdit: (String) -> Void
        private let handle: BodyEditorHandle
        private var isApplying = false
        private var lastText: String?

        init(handle: BodyEditorHandle, onEdit: @escaping (String) -> Void) {
            self.handle = handle
            self.onEdit = onEdit
        }

        func textViewDidBeginEditing(_ textView: UITextView) {
            handle.view = textView
            handle.hasPlacedCaret = true
            lastText = textView.text
        }

        func textViewDidChange(_ textView: UITextView) {
            guard !isApplying else { return }
            markSignature(in: textView)
            let text = textView.text ?? ""
            lastText = text
            onEdit(text)
        }

        // Leaving the message can finalize input without another change callback.
        func textViewDidEndEditing(_ textView: UITextView) {
            guard !isApplying else { return }
            if let lastText, !lastText.utf8.elementsEqual(textView.text.utf8) {
                textViewDidChange(textView)
            } else {
                markSignature(in: textView)
            }
        }

        /// Colors the signature in the text storage. The draft is plain text, so the color never
        /// enters it, and an attribute change is not an undo step. The color moves with the text,
        /// so most keystrokes change nothing here. `layoutManager` would switch the view to TextKit 1.
        func markSignature(in view: UITextView) {
            // Changing attributes under marked text can end the composition.
            guard view.markedTextRange == nil else { return }
            let storage = view.textStorage
            let signature = BodySignature.range(in: view.text) ?? NSRange(location: storage.length, length: 0)

            var changes: [(range: NSRange, color: UIColor)] = []
            storage.enumerateAttribute(
                .foregroundColor, in: NSRange(location: 0, length: storage.length)
            ) { value, run, _ in
                if value as? UIColor == BodySignature.color {
                    // Other colors outside the signature belong to the system.
                    let before = min(run.upperBound, signature.lowerBound) - run.lowerBound
                    if before > 0 { changes.append((NSRange(location: run.lowerBound, length: before), .label)) }
                    let after = max(run.lowerBound, signature.upperBound)
                    if after < run.upperBound {
                        changes.append((NSRange(location: after, length: run.upperBound - after), .label))
                    }
                } else {
                    let inside = NSIntersectionRange(run, signature)
                    if inside.length > 0 { changes.append((inside, BodySignature.color)) }
                }
            }
            if !changes.isEmpty {
                storage.beginEditing()
                for change in changes {
                    storage.addAttribute(.foregroundColor, value: change.color, range: change.range)
                }
                storage.endEditing()
            }

            // The next character takes the color of the text it joins.
            let caret = view.selectedRange.location
            let isInside = caret > signature.lowerBound && caret <= signature.upperBound
            let isMarked = view.typingAttributes[.foregroundColor] as? UIColor == BodySignature.color
            if isInside != isMarked {
                view.typingAttributes[.foregroundColor] = isInside ? BodySignature.color : UIColor.label
            }
        }

        func apply(_ text: String, to view: UITextView) {
            // A redraw can arrive before UIKit reports the final text. Never replay the
            // previous draft over that input or force the keyboard to commit it.
            guard view.markedTextRange == nil, view.text != text else { return }
            if let lastText, view.text != lastText { return }
            isApplying = true
            defer { isApplying = false }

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
            lastText = view.text
            markSignature(in: view)
        }
    }
}

#endif
