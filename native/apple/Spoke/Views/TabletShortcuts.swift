import SwiftUI

/// One hardware key press in the iPad inbox or reader.
enum TabletShortcut: Equatable {
    case open, back, command(MailCommand)

    @MainActor static func ready(_ model: Workspace) -> Bool {
        model.connected && model.failure == nil && model.editor == nil && model.pendingEditor == nil &&
            model.sheet == nil && model.afterSheet == nil && model.replyReview == nil &&
            model.threadDraftIssue == nil && !model.searchFocus && !model.editingSearch
    }

    /// MailCommand accepts active keys even if a page refresh removed their rows.
    @MainActor private static func canActOnMail(_ model: Workspace) -> Bool {
        guard !model.working, model.canFileConversations else { return false }
        let targets: [MailRow]
        if model.selecting || !model.marked.isEmpty {
            guard !model.mobileThread, !model.marked.isEmpty else { return false }
            targets = model.rows.filter { model.marked.contains($0.id) }
            guard targets.count == model.marked.count else { return false }
        } else {
            guard let row = model.selectedRow else { return false }
            targets = [row]
        }
        return targets.allSatisfy { row in
            guard row.folder != "drafts", model.accountId == nil || model.accountId == row.accountId,
                  model.accounts.contains(where: { $0.id == row.accountId }) else { return false }
            guard row.id == model.selection, model.readerVisible || !model.messages.isEmpty else { return true }
            return model.messages.contains {
                $0.accountId == row.accountId && $0.threadId == row.threadId && $0.folder != "drafts"
            }
        }
    }

    /// `focused` means keyboard navigation is on a control, which then owns Return.
    @MainActor static func resolve(_ key: String, modifiers: EventModifiers = [], focused: Bool = false,
                                   in model: Workspace) -> Self? {
        guard ready(model) else { return nil }
        let key = key.lowercased()
        let modifiers = modifiers.intersection([.command, .control, .option, .shift])
        if modifiers == .command && key == "k" { return .command(.help) }
        let marking = model.selecting || !model.marked.isEmpty
        if !focused && modifiers == .command {
            if key == "a", !model.openingMobileReader, model.canSelectLoaded { return .command(.selectLoaded) }
            if key == "z", model.canUndo { return .command(.undo) }
        }
        if (modifiers == .command && key == "f") || (modifiers.isEmpty && key == "/" && !focused) {
            return marking ? nil : .command(.search)
        }
        guard modifiers.isEmpty else { return nil }
        let command: MailCommand
        switch key {
        case "\u{1b}":
            guard !focused else { return nil }
            if model.openingMobileReader { return .back }
            if marking { return .command(.clearSelection) }
            return nil
        case "x", " ":
            guard !focused, model.showsSplitReader, !model.openingMobileReader else { return nil }
            command = .mark
        case "\r":
            guard !focused else { return nil }
            if !model.readerVisible { return model.selectedRow != nil && !marking ? .open : nil }
            command = .reply
        case "r": command = .reply
        case "a": command = .replyAll
        case "f": command = .forward
        case "c":
            guard !marking, !model.working, model.threadDrafts == nil,
                  !model.newMessageAccounts.isEmpty else { return nil }
            command = .compose
        case "s": command = .star
        case "u": command = .read
        case "h": command = .snooze
        case "v", "l": command = .move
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
        switch command {
        case .archive, .star, .read, .snooze, .move:
            guard canActOnMail(model) else { return nil }
        default: break
        }
        return command.available(in: model) ? .command(command) : nil
    }

    @MainActor func run(in model: Workspace) {
        switch self {
        case .open: model.readSelection()
        case .back:
            if model.openingMobileReader { model.leaveReader() }
        case .command(.move) where model.readerVisible && !model.selecting && model.marked.isEmpty:
            // A conversation can stay in the reader after it leaves the Unread list.
            model.presentFiling(for: model.selection)
        case .command(let command): command.run(in: model)
        }
    }
}

/// Key presses in order, so G can lead to a folder.
@MainActor
struct TabletShortcutSequence {
    enum Action: Equatable {
        case run(TabletShortcut), consume, pass
    }

    private var navigation = FolderShortcut()

    static func visit(_ model: Workspace) -> FolderShortcut.Visit? {
        guard TabletShortcut.ready(model) else { return nil }
        return FolderShortcut.Visit(model, reading: model.mobileThread)
    }

    mutating func cancel() { navigation.cancel() }
    mutating func invalidate(unless visit: FolderShortcut.Visit?) { navigation.invalidate(unless: visit) }

    // UIKit batches simultaneous keys in a Set. If G and E have the same
    // timestamp, opening Done is safe. Filing the current message isn't.
    static func precedes(_ a: (TimeInterval, String), _ b: (TimeInterval, String)) -> Bool {
        if a.0 != b.0 { return a.0 < b.0 }
        return a.1.lowercased() == "g" && b.1.lowercased() != "g"
    }

    /// `focus` is the control that has keyboard navigation, if any.
    @MainActor mutating func resolve(_ key: String, modifiers: EventModifiers = [], focus: ObjectIdentifier? = nil,
                                     at time: TimeInterval, in model: Workspace) -> Action {
        guard let visit = Self.visit(model) else {
            cancel()
            return .pass
        }
        // Shift or Caps Lock alone has no text and doesn't end a sequence.
        guard !key.isEmpty else { return .pass }
        if modifiers.intersection([.command, .control, .option, .shift]).isEmpty {
            // Return, Space, Tab and arrows belong to a focused control.
            if focus != nil && !(key.count == 1 && key.first?.isLetter == true) {
                navigation.clear()
                return .pass
            }
            switch navigation.resolve(key.uppercased(), at: time, visit: visit, focus: focus) {
            case .destination(let command):
                return command.available(in: model) ? .run(.command(command)) : .consume
            case .consume, .cancelled: return .consume
            case .other: break
            }
        } else { navigation.clear() }
        return TabletShortcut.resolve(key, modifiers: modifiers, focused: focus != nil, in: model).map(Action.run) ?? .pass
    }
}

#if os(iOS)
import UIKit

/// Place once behind the inbox. It draws nothing and stays out of accessibility.
struct TabletShortcuts: View {
    @Environment(Workspace.self) private var model

    var body: some View {
        TabletKeys(model: model, visit: TabletShortcutSequence.visit(model),
                   selection: model.selection, reading: model.mobileThread)
            .frame(width: 0, height: 0)
            .accessibilityHidden(true)
    }
}

private struct TabletKeys: UIViewRepresentable {
    let model: Workspace
    // Nil while a sheet, search or editor has the keys. Changes also end a G sequence.
    let visit: FolderShortcut.Visit?
    // A new conversation removes the old message text, which may have held the keyboard.
    let selection: MailKey?
    let reading: Bool

    func makeUIView(context: Context) -> TabletKeyView { TabletKeyView(model: model) }
    func updateUIView(_ view: TabletKeyView, context: Context) { view.update(visit) }
}

/// Receives keys as first responder, so a text field always keeps its own.
/// Key commands repeat while held. Presses don't, so holding E files one conversation.
final class TabletKeyView: UIView {
    private let model: Workspace
    private var claim: Task<Void, Never>?
    private var sequence = TabletShortcutSequence()
    fileprivate weak var responder: UIResponder?

    init(model: Workspace) {
        self.model = model
        super.init(frame: .zero)
        for name in [UITextField.textDidEndEditingNotification, UIWindow.didBecomeKeyNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(settle), name: name, object: nil)
        }
        for name in [UIWindow.didResignKeyNotification, UIApplication.willResignActiveNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(cancelSequence), name: name, object: nil)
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
    private var focusedControl: ObjectIdentifier? {
        UIFocusSystem.focusSystem(for: self)?.focusedItem.map { ObjectIdentifier($0 as AnyObject) }
    }

    override var canBecomeFirstResponder: Bool { ready }
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? { nil }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        sequence.cancel()
        settle()
    }

    override func resignFirstResponder() -> Bool {
        // Whatever is typed next belongs to a text field or another control.
        sequence.cancel()
        return super.resignFirstResponder()
    }

    @objc private func cancelSequence() { sequence.cancel() }

    fileprivate func update(_ visit: FolderShortcut.Visit?) {
        sequence.invalidate(unless: visit)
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
        guard uncovered, focusedControl == nil else { return false }
        responder = nil
        UIApplication.shared.sendAction(#selector(UIResponder.reportToTabletKeys(_:)), to: nil, from: self, for: nil)
        if responder is UIKeyInput && !FormattedMail.canYieldKeyboard(responder) {
            // Read-only message text may give up the keyboard, but not a selection.
            guard let text = responder as? UITextView, !text.isEditable, text.selectedRange.length == 0 else { return false }
        }
        return becomeFirstResponder()
    }

    override func pressesBegan(_ presses: Set<UIPress>, with event: UIPressesEvent?) {
        let ordered = presses.sorted {
            TabletShortcutSequence.precedes(($0.timestamp, $0.key?.charactersIgnoringModifiers ?? ""),
                                            ($1.timestamp, $1.key?.charactersIgnoringModifiers ?? ""))
        }
        let unhandled = Set(ordered.filter { !handle($0) })
        if !unhandled.isEmpty { super.pressesBegan(unhandled, with: event) }
    }

    private func handle(_ press: UIPress) -> Bool {
        guard ready, uncovered else {
            sequence.cancel()
            return false
        }
        guard let key = press.key else { return false }
        let focus = focusedControl
        let input: String
        switch key.keyCode {
        case .keyboardReturnOrEnter, .keypadEnter: input = "\r"
        case .keyboardEscape: input = "\u{1b}"
        case .keyboardDownArrow, .keyboardUpArrow:
            guard focus == nil else { sequence.cancel(); return false }
            input = key.keyCode == .keyboardDownArrow ? "j" : "k"
        default: input = key.charactersIgnoringModifiers
        }
        var modifiers: EventModifiers = []
        if key.modifierFlags.contains(.command) { modifiers.insert(.command) }
        if key.modifierFlags.contains(.control) { modifiers.insert(.control) }
        if key.modifierFlags.contains(.alternate) { modifiers.insert(.option) }
        if key.modifierFlags.contains(.shift) { modifiers.insert(.shift) }
        switch sequence.resolve(input, modifiers: modifiers, focus: focus, at: press.timestamp, in: model) {
        case .run(let shortcut):
            shortcut.run(in: model)
            return true
        case .consume: return true
        case .pass: return false
        }
    }
}

private extension UIResponder {
    @objc func reportToTabletKeys(_ sender: Any?) { (sender as? TabletKeyView)?.responder = self }
}
#endif
