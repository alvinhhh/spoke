import Foundation

/// A folder shortcut belongs to the conversation and control where G was pressed.
@MainActor
struct FolderShortcut {
    struct Visit: Equatable {
        let workspace: ObjectIdentifier
        let account: String?
        let folder: MailView
        let query: String
        let dueOnly: Bool
        let selection: UInt64
        let marked: Set<MailKey>
        let selecting, split, reading, drafts: Bool

        @MainActor init(_ model: Workspace, reading: Bool, drafts: Bool = false) {
            workspace = ObjectIdentifier(model)
            account = model.accountId
            folder = model.folder
            query = model.query
            dueOnly = model.dueOnly
            selection = model.selectionVersion
            marked = model.marked
            selecting = model.selecting
            split = model.showsSplitReader
            self.reading = reading
            self.drafts = drafts
        }
    }

    enum Result { case destination(MailCommand), consume, cancelled, other }
    private var prefix: (visit: Visit?, focus: ObjectIdentifier?, start: TimeInterval)?
    private static let timeout: TimeInterval = 1.25
    var deadline: TimeInterval? {
        guard let prefix, prefix.visit != nil else { return nil }
        return prefix.start + Self.timeout
    }
    private static let destinations: [String: MailCommand] = Dictionary(uniqueKeysWithValues: MailCommand.allCases.compactMap { command in
        let key = command.spec.2
        return key.hasPrefix("G ") ? (String(key.dropFirst(2)), command) : nil
    })

    // Retain the deadline. Otherwise a late E can file a different conversation.
    mutating func cancel() { prefix?.visit = nil }
    mutating func clear() { prefix = nil }
    mutating func invalidate(unless visit: Visit?) {
        if prefix?.visit != visit { cancel() }
    }

    mutating func resolve(_ key: String, at time: TimeInterval, visit: Visit,
                          focus: ObjectIdentifier?, repeating: Bool = false) -> Result {
        if key == "G" {
            if repeating { cancel() }
            else { prefix = (visit, focus, time) }
            return .consume
        }
        defer { clear() }
        guard let prefix, (0..<Self.timeout).contains(time - prefix.start) else { return .other }
        guard prefix.visit == visit, prefix.focus == focus else {
            return Self.destinations[key] == nil ? .other : .cancelled
        }
        guard !repeating, let destination = Self.destinations[key] else { return .consume }
        return .destination(destination)
    }
}

#if os(macOS)
import AppKit

@MainActor
struct InboxShortcuts {
    enum Action: Equatable {
        case command(MailCommand), escape, consume, pass
    }

    static func context(_ model: Workspace) -> FolderShortcut.Visit? {
        guard model.connected, model.failure == nil, model.editor == nil, model.pendingEditor == nil,
              model.browsingMailboxes, model.afterSheet == nil, model.replyReview == nil, model.threadDraftIssue == nil,
              !model.searchFocus, !model.editingSearch else { return nil }
        return FolderShortcut.Visit(model, reading: model.readerPresented, drafts: model.sheet == .drafts)
    }

    private var navigation = FolderShortcut()
    var folderDeadline: TimeInterval? { navigation.deadline }
    private static let bindings: [String: MailCommand] = Dictionary(uniqueKeysWithValues: MailCommand.allCases.compactMap { command in
        let key = command.spec.2
        return key.count == 1 ? (key, command) : nil
    })

    mutating func reset() { navigation.cancel() }
    mutating func invalidate(unless context: FolderShortcut.Visit?) { navigation.invalidate(unless: context) }

    mutating func resolve(_ event: NSEvent, in model: Workspace, firstResponder: NSResponder?,
                          suspended: Bool = false) -> Action {
        let modifiers = event.modifierFlags.intersection([.command, .control, .option, .shift])
        let key = event.characters?.uppercased() ?? ""
        let menuKey = modifiers == .command && (key == "K" || key == ",")
        // Selecting message text keeps AppKit's copy and selection shortcuts.
        // Commands and Settings are still available from this read-only view.
        let readerMenuKey = menuKey && ((firstResponder as? LinkedTextView)?.isEditable == false
                                       || FormattedMail.ownsFocus(firstResponder))
        let control = firstResponder is NSText || firstResponder is NSControl || firstResponder is NSTextInputClient
        guard !suspended, let context = Self.context(model), !control || readerMenuKey else {
            navigation.clear()
            // The menu also registers these equivalents. A held ⌘K must not
            // close the palette it just opened, or open it over a search.
            if menuKey && model.editor == nil && (model.sheet == nil || (model.showingCommands && event.isARepeat)) {
                return .consume
            }
            return .pass
        }

        let focus = firstResponder.map(ObjectIdentifier.init)
        guard !event.modifierFlags.contains(.function) || [125, 126, 76].contains(event.keyCode) else {
            navigation.clear()
            return .pass
        }
        if modifiers.isEmpty && !key.isEmpty {
            switch navigation.resolve(key, at: event.timestamp, visit: context, focus: focus, repeating: event.isARepeat) {
            case .destination(let destination): return .command(destination)
            case .consume: return .consume
            case .cancelled: return Self.bindings[key] != nil || key == "L" ? .consume : .pass
            case .other: break
            }
        } else { navigation.clear() }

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
