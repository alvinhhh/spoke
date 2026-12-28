import SwiftUI

/// One hardware key press in the iPad inbox or reader.
enum TabletShortcut: Equatable {
    case open, command(MailCommand)

    @MainActor static func ready(_ model: Workspace) -> Bool {
        model.connected && model.failure == nil && model.editor == nil && model.pendingEditor == nil &&
            model.sheet == nil && model.afterSheet == nil && model.replyReview == nil &&
            model.threadDraftIssue == nil && !model.searchFocus && !model.editingSearch
    }

    /// `focused` means keyboard navigation is on a control, which then owns Return.
    @MainActor static func resolve(_ key: String, modifiers: EventModifiers = [], focused: Bool = false,
                                   in model: Workspace) -> Self? {
        guard ready(model) else { return nil }
        let key = key.lowercased()
        let modifiers = modifiers.intersection([.command, .control, .option, .shift])
        if modifiers == .command && key == "k" { return .command(.help) }
        guard modifiers.isEmpty else { return nil }
        let marking = model.selecting || !model.marked.isEmpty
        let command: MailCommand
        switch key {
        case "\r":
            guard !focused else { return nil }
            if !model.readerVisible { return model.selectedRow != nil && !marking ? .open : nil }
            command = .reply
        case "r": command = .reply
        case "a": command = .replyAll
        case "f": command = .forward
        case "e":
            // Marks belong to the list. They can't be seen from the full-width reader.
            guard !model.mobileThread || !marking else { return nil }
            command = .archive
        case "z": command = .undo
        case "j", "k":
            // Without a split, stepping would cover the list during a selection.
            guard model.showsSplitReader || !marking else { return nil }
            command = key == "j" ? .next : .previous
        default: return nil
        }
        return command.available(in: model) ? .command(command) : nil
    }

    @MainActor func run(in model: Workspace) {
        switch self {
        case .open: model.readSelection()
        case .command(let command): command.run(in: model)
        }
    }
}

#if os(iOS)
import UIKit

/// Place once behind the inbox. It draws nothing and stays out of accessibility.
struct TabletShortcuts: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        TabletKeys(model: model, ready: TabletShortcut.ready(model),
                   selection: model.selection, reading: model.mobileThread)
            .frame(width: 0, height: 0)
            .accessibilityHidden(true)
    }
}

private struct TabletKeys: UIViewRepresentable {
    let model: Workspace
    let ready: Bool
    // A new conversation removes the old message text, which may have held the keyboard.
    let selection: MailKey?
    let reading: Bool

    func makeUIView(context: Context) -> TabletKeyView { TabletKeyView(model: model) }
    func updateUIView(_ view: TabletKeyView, context: Context) { view.settle() }
}

/// Receives keys as first responder, so a text field always keeps its own.
/// Key commands repeat while held. Presses don't, so holding E files one conversation.
final class TabletKeyView: UIView {
    private let model: Workspace
    private var claim: Task<Void, Never>?
    fileprivate weak var responder: UIResponder?

    init(model: Workspace) {
        self.model = model
        super.init(frame: .zero)
        for name in [UITextField.textDidEndEditingNotification, UIWindow.didBecomeKeyNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(settle), name: name, object: nil)
        }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError() }

    private var ready: Bool {
        traitCollection.userInterfaceIdiom == .pad && TabletShortcut.ready(model)
    }
    private var uncovered: Bool {
        window?.isKeyWindow == true && window?.rootViewController?.presentedViewController == nil
    }
    private var controlHasFocus: Bool { UIFocusSystem.focusSystem(for: self)?.focusedItem != nil }

    override var canBecomeFirstResponder: Bool { ready }
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? { nil }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        settle()
    }

    /// A sheet can still be leaving when the model is ready, so try for two seconds.
    @objc func settle() {
        claim?.cancel()
        claim = Task { @MainActor [weak self] in
            for _ in 0..<20 {
                guard !Task.isCancelled, let self, self.window != nil else { return }
                guard self.ready else {
                    if self.isFirstResponder { _ = self.resignFirstResponder() }
                    return
                }
                if self.isFirstResponder || self.takeKeyboard() { return }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    private func takeKeyboard() -> Bool {
        guard uncovered, !controlHasFocus else { return false }
        responder = nil
        UIApplication.shared.sendAction(#selector(UIResponder.reportToTabletKeys(_:)), to: nil, from: self, for: nil)
        if responder is UIKeyInput {
            // Read-only message text may give up the keyboard, but not a selection.
            guard let text = responder as? UITextView, !text.isEditable, text.selectedRange.length == 0 else { return false }
        }
        return becomeFirstResponder()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let unhandled = presses.filter { !handle($0) }
        if !unhandled.isEmpty { super.pressesBegan(unhandled, with: event) }
    }

    private func handle(_ press: UIPress) -> Bool {
        guard ready, uncovered, let key = press.key else { return false }
        let enter = key.keyCode == .keyboardReturnOrEnter || key.keyCode == .keypadEnter
        var modifiers: EventModifiers = []
        if key.modifierFlags.contains(.command) { modifiers.insert(.command) }
        if key.modifierFlags.contains(.control) { modifiers.insert(.control) }
        if key.modifierFlags.contains(.alternate) { modifiers.insert(.option) }
        if key.modifierFlags.contains(.shift) { modifiers.insert(.shift) }
        guard let shortcut = TabletShortcut.resolve(enter ? "\r" : key.charactersIgnoringModifiers,
                                                    modifiers: modifiers, focused: controlHasFocus, in: model) else { return false }
        shortcut.run(in: model)
        return true
    }
}

private extension UIResponder {
    @objc func reportToTabletKeys(_ sender: Any?) { (sender as? TabletKeyView)?.responder = self }
}
#endif
