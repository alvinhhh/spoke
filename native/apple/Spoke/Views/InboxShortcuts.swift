#if os(macOS)
import AppKit

@MainActor
struct InboxShortcuts {
    enum Action: Equatable {
        case command(MailCommand), escape, consume, pass
    }

    // A Go To sequence belongs to the same inbox, selection and first responder.
    struct Context: Equatable {
        let workspace: ObjectIdentifier
        let account: String?
        let folder: MailView
        let query: String
        let dueOnly: Bool
        let selection: UInt64
        let marked: Set<MailKey>
        let selecting, split, reading, drafts: Bool

        @MainActor init?(_ model: Workspace) {
            guard model.connected, model.failure == nil, model.editor == nil, model.pendingEditor == nil,
                  model.browsingMailboxes, model.afterSheet == nil, model.replyReview == nil, model.threadDraftIssue == nil,
                  !model.searchFocus, !model.editingSearch else { return nil }
            workspace = ObjectIdentifier(model)
            account = model.accountId
            folder = model.folder
            query = model.query
            dueOnly = model.dueOnly
            selection = model.selectionVersion
            marked = model.marked
            selecting = model.selecting
            split = model.showsSplitReader
            reading = model.readerPresented
            drafts = model.sheet == .drafts
        }
    }

    private var prefix: (context: Context, focus: ObjectIdentifier?, start: TimeInterval)?
    private static let bindings: [String: MailCommand] = Dictionary(uniqueKeysWithValues: MailCommand.allCases.compactMap { command in
        let key = command.spec.2
        return key.count == 1 || key.hasPrefix("G ") ? (key, command) : nil
    })

    mutating func reset() { prefix = nil }

    mutating func invalidate(unless context: Context?) {
        if prefix?.context != context { reset() }
    }

    mutating func resolve(_ event: NSEvent, in model: Workspace, firstResponder: NSResponder?,
                          suspended: Bool = false) -> Action {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
        let key = event.characters?.uppercased() ?? ""
        let menuKey = modifiers == .command && (key == "K" || key == ",")
        guard !suspended, let context = Context(model), !(firstResponder is NSText), !(firstResponder is NSControl),
              !(firstResponder is NSTextInputClient) else {
            reset()
            // The menu also registers these equivalents. A held ⌘K must not
            // close the palette it just opened, or open it over a search.
            if menuKey && model.editor == nil && (model.sheet == nil || (model.showingCommands && event.isARepeat)) {
                return .consume
            }
            return .pass
        }

        let focus = firstResponder.map(ObjectIdentifier.init)
        let pending = prefix.map {
            $0.context == context && $0.focus == focus && (0..<1.25).contains(event.timestamp - $0.start)
        } ?? false
        reset()

        guard !event.modifierFlags.contains(.function) || [125, 126, 76].contains(event.keyCode) else { return .pass }
        let command: MailCommand
        if modifiers == .command {
            switch key {
            case "Z" where model.canUndo: command = .undo
            case "A" where model.canSelectLoaded: command = .selectLoaded
            case "K": command = .help
            case ",": command = .settings
            default:
                guard event.keyCode == 51, MailCommand.trash.available(in: model) else { return .pass }
                command = .trash
            }
        } else {
            guard !key.isEmpty else { return .pass }
            if pending {
                // An unknown destination must not run the second key as a mail action.
                guard modifiers.isEmpty else { return .pass }
                guard !event.isARepeat, let destination = Self.bindings["G " + key] else { return .consume }
                return .command(destination)
            }
            if modifiers == .shift && (key == "R" || key == "?") {
                guard !event.isARepeat else { return .consume }
                return .command(key == "R" ? .replyAll : .help)
            }
            guard modifiers.isEmpty else { return .pass }
            switch event.keyCode {
            case 36, 76: command = model.readerVisible ? .reply : .open
            case 53: return event.isARepeat ? .consume : .escape
            case 125, 126: command = event.keyCode == 125 ? .next : .previous
            case 49:
                guard MailCommand.mark.available(in: model) else { return .pass }
                command = .mark
            default:
                if key == "G" {
                    if !event.isARepeat { prefix = (context, focus, event.timestamp) }
                    return .consume
                }
                guard key.count == 1, let match = key == "L" ? MailCommand.move : Self.bindings[key] else { return .pass }
                command = match
            }
        }
        // Return, arrows, J/K and Delete belong to the focused draft list.
        if context.drafts && !command.available(in: model) { return .pass }
        if event.isARepeat && command != .next && command != .previous { return .consume }
        return .command(command)
    }
}

extension MailCommand {
    @MainActor func shortcut(in model: Workspace) -> String {
        shortcut(readerVisible: model.readerVisible)
    }

    func shortcut(readerVisible: Bool) -> String {
        switch self {
        case .reply where readerVisible: return "↩ / R"
        case .replyAll: return "A / ⇧R"
        case .mark: return "X / Space"
        case .move: return "V / L"
        default: return spec.2
        }
    }

    @MainActor func shortcutHelp(_ name: String, in model: Workspace) -> String {
        if self == .archive { return "Done (Archive)  E" }
        if self == .reply && model.readerVisible { return name + "  Return or R" }
        let keys = shortcut(in: model)
        if keys.hasPrefix("G ") { return name + "  G then " + String(keys.suffix(1)) }
        return keys.isEmpty ? name : name + "  " + keys
    }
}
#endif
