import Accessibility
import SwiftUI

enum MailCommand: String, CaseIterable, Identifiable {
    case compose, reply, replyAll, forward, replyFrom, replyAllFrom, forwardFrom, archive, star, read, snooze, followUpDone, followUpLater, trash, move, undo, search, next, previous, summarize, drafts, outbox, all, settings, help
    case inbox, done, moveToInbox, sent, snoozed, starred, reminders, unreadInbox
    #if os(macOS)
    case open
    #endif
    case mark, selectLoaded, clearSelection
    #if os(macOS)
    case readingPane, mailboxSidebar, contactSidebar, accounts, shortcuts
    #endif
    var id: String { rawValue }
    var spec: (String, String, String) {
        switch self {
        case .compose: return ("Compose", "square.and.pencil", "C")
        case .reply: return ("Reply", "arrowshape.turn.up.left", "R")
        case .replyAll: return ("Reply all", "arrowshape.turn.up.left.2", "A")
        case .forward: return ("Forward", "arrowshape.turn.up.right", "F")
        case .replyFrom: return ("Reply from another address…", "arrowshape.turn.up.left", "")
        case .replyAllFrom: return ("Reply all from another address…", "arrowshape.turn.up.left.2", "")
        case .forwardFrom: return ("Forward from another address…", "arrowshape.turn.up.right", "")
        case .archive: return ("Done", "checkmark", "E")
        case .star: return ("Toggle star", "star", "S")
        case .read: return ("Mark read or unread", "envelope", "U")
        case .snooze: return ("Snooze", "clock", "H")
        case .followUpDone: return ("Stop reminder", "bell.slash", "D")
        case .followUpLater: return ("Follow up later…", "bell", "T")
        case .trash: return ("Move to Trash", "trash", "⌘⌫")
        case .move: return ("Move or label", "folder", "V")
        case .undo: return ("Undo last action", "arrow.uturn.backward", "Z")
        case .search: return ("Search mail", "magnifyingglass", "/")
        case .next: return ("Next conversation", "arrow.down", "J")
        case .previous: return ("Previous conversation", "arrow.up", "K")
        case .summarize: return ("Summarize", "text.alignleft", "")
        case .drafts: return ("Drafts", "doc", "G D")
        case .outbox: return ("Outbox", "tray.and.arrow.up", "G L")
        case .all: return ("All Mail", "tray.full", "G A")
        case .inbox: return ("Go to Inbox", MailView.inbox.icon, "G I")
        case .unreadInbox: return ("Unread in Inbox", "envelope.badge", "")
        case .done: return ("Go to Done", MailView.archive.icon, "G E")
        case .moveToInbox: return ("Move to Inbox", MailView.inbox.icon, "")
        case .sent: return ("Go to Sent", MailView.sent.icon, "G T")
        case .snoozed: return ("Go to Snoozed", MailView.snoozed.icon, "")
        case .starred: return ("Go to Starred", MailView.starred.icon, "G S")
        case .reminders: return ("Go to Follow-ups", MailView.reminders.icon, "G H")
        #if os(macOS)
        case .open: return ("Open conversation", "envelope.open", "↩")
        #endif
        case .mark: return ("Select conversation", "checkmark.square", "X")
        case .selectLoaded: return ("Select all", "checklist", "⌘A")
        case .clearSelection: return ("Clear selection", "xmark", "Esc")
        #if os(macOS)
        case .readingPane: return ("Reading pane", "rectangle.split.2x1", "⌥⌘2")
        case .mailboxSidebar: return ("Mailbox sidebar", "sidebar.left", "⌘B")
        case .contactSidebar: return ("Contact sidebar", "sidebar.right", "⌘.")
        case .accounts: return ("Manage accounts", "person.crop.circle", "")
        case .shortcuts: return ("Keyboard shortcuts", "keyboard", "")
        #endif
        case .settings: return ("Settings", "gearshape", "⌘,")
        case .help: return ("Commands and shortcuts", "command", "?")
        }
    }
    @MainActor private func targets(_ model: Workspace) -> [MailRow] {
        if model.marked.isEmpty { return model.selecting ? [] : model.selectedRow.map { [$0] } ?? [] }
        return model.rows.filter { model.marked.contains($0.id) }
    }

    @MainActor static func marksRead(in model: Workspace) -> Bool {
        MailCommand.read.targets(model).contains { $0.unread }
    }

    @MainActor func label(in model: Workspace, isShown: Bool? = nil) -> String {
        if let isShown {
            return (isShown ? "Hide " : "Show ") + spec.0.lowercased()
        }
        switch self {
        case .reply: return model.selectedRow?.replyLabel ?? spec.0
        case .replyAll: return model.selectedRow?.replyAllLabel ?? spec.0
        case .forward: return model.selectedRow?.forwardLabel ?? spec.0
        case .mark:
            return model.selection.map { model.marked.contains($0) } == true ? "Deselect conversation" : spec.0
        case .selectLoaded: return model.selectLoadedTitle
        case .star:
            let rows = targets(model)
            return rows.isEmpty || rows.contains(where: { !$0.starred }) ? "Star" : "Remove star"
        case .read:
            let rows = targets(model)
            return rows.isEmpty || rows.contains(where: { $0.unread }) ? "Mark as read" : "Mark as unread"
        default: return spec.0
        }
    }

    @MainActor func matches(_ terms: [Substring], in model: Workspace, isShown: Bool? = nil) -> Bool {
        guard !terms.isEmpty else { return true }
        // E can advance to another conversation. Keep the mailbox alongside
        // the filing action and require a separate search to finish a follow-up.
        if terms.count == 1 {
            let term = terms[0].lowercased()
            if term == "done" || term == "archive" { return self == .archive || self == .done }
        }
        let name = label(in: model, isShown: isShown)
        if self == .followUpDone {
            // Keep the old name searchable without matching “to done” across “stop” and “done”.
            return [name, "Follow-up done", "Follow up done"].contains { title in
                terms.allSatisfy { title.localizedStandardContains(String($0)) }
            }
        }
        if self == .read {
            // Searching for “mark read” must not offer “Mark as unread”.
            let words = name.split(separator: " ")
            return terms.allSatisfy { term in
                words.contains { $0.lowercased().hasPrefix(term.lowercased()) }
            }
        }
        let aliases: String
        switch self {
        case .compose: aliases = "New message"
        case .selectLoaded: aliases = "Select all loaded conversations"
        case .clearSelection: aliases = "Deselect all cancel selection"
        case .archive: aliases = "Archive"
        case .done:
            let namesMailbox = terms.contains { ["done", "archive", "archived"].contains($0.lowercased()) }
            aliases = namesMailbox ? "Archived open show folder mailbox" : "Archived"
        case .moveToInbox: aliases = "Restore"
        case .trash: aliases = "Delete"
        case .settings: aliases = "Preferences"
        case .unreadInbox: aliases = "Show only filter"
        case .star: aliases = spec.0
        case .reminders: aliases = "Reminders follow ups"
        case .all, .drafts: aliases = "Go to"
        case .outbox: aliases = "Go to Scheduled mail Send later"
        #if os(macOS)
        case .readingPane: aliases = "Split view preview side by side layout"
        case .mailboxSidebar: aliases = "Left navigation folders mailboxes"
        case .contactSidebar: aliases = "Right contacts people details"
        case .accounts: aliases = "Add connect sign in settings mailboxes"
        case .shortcuts: aliases = "Keys keybindings hotkeys cheat sheet"
        #endif
        default: aliases = ""
        }
        return terms.allSatisfy { term in
            name.localizedStandardContains(String(term)) || aliases.localizedStandardContains(String(term))
        }
    }

    @MainActor func available(in model: Workspace) -> Bool {
        #if os(macOS)
        if model.sheet == .drafts {
            switch self {
            case .undo: return model.draftUndoReceipt != nil
            case .compose, .search, .inbox, .unreadInbox, .sent, .all, .starred, .reminders, .snoozed,
                 .done, .outbox, .drafts, .mailboxSidebar, .settings, .accounts, .shortcuts, .help:
                return true
            default:
                return false
            }
        }
        #endif
        switch self {
        case .replyFrom, .replyAllFrom, .forwardFrom:
            let base: MailCommand = self == .replyAllFrom ? .replyAll : .reply
            return base.available(in: model) && model.accounts.contains {
                $0.id == model.selection?.accountId && $0.provider == .gmail && !$0.sample
            }
        case .reply, .replyAll, .forward, .summarize:
            guard let selected = model.selection else { return false }
            if self != .summarize && (model.selecting || model.working) { return false }
            if self == .replyAll && !model.accounts.isEmpty {
                let account = model.accounts.first { $0.id == selected.accountId }
                let context = ReaderActionContext(key: selected, messages: model.messages, account: account)
                guard context?.showsReplyAll == true else { return false }
            }
            return !model.hasNewMessage && model.messages.contains {
                $0.folder != "drafts" && $0.accountId == selected.accountId && $0.threadId == selected.threadId
            } && (model.marked.isEmpty || model.marked == [selected])
        case .archive: return model.canMarkDone(model.activeKeys)
        case .star, .read, .snooze, .move, .trash: return !model.activeKeys.isEmpty
        case .moveToInbox:
            let rows = targets(model)
            return model.canFileConversations && !rows.isEmpty && rows.count == model.activeKeys.count &&
                rows.allSatisfy { SwipeCommand.filing($0, in: model) == .moveToInbox }
        case .followUpDone, .followUpLater:
            return model.commandFollowUp != nil
        case .undo: return model.canUndo
        case .next, .previous: return !model.rows.isEmpty
        #if os(macOS)
        case .open: return !model.readerVisible && !model.selecting && model.marked.isEmpty && model.selectedRow != nil
        #endif
        case .mark:
            guard model.showsSplitReader || !model.readerPresented, !model.mobileThread,
                  let key = model.selectedRow?.id else { return false }
            return model.rows.contains { $0.id == key }
        case .selectLoaded: return model.canSelectLoaded
        case .clearSelection: return !model.mobileThread && (model.selecting || !model.marked.isEmpty)
        default: return true
        }
    }
    @MainActor static func palette(in model: Workspace) -> [MailCommand] {
        var commands = allCases.filter { $0 != .help && $0.available(in: model) }
        #if os(macOS)
        if model.sheet != .drafts && model.activeKeys.count == 1 {
            commands.removeAll { $0 == .compose }
            // Keep Reply first even in Done, where archive isn't available.
            let index = commands.firstIndex { $0 == .archive || $0 == .star } ?? commands.endIndex
            commands.insert(.compose, at: index)
        }
        #endif
        return commands
    }

    @MainActor func run(in model: Workspace, visibility: Binding<Bool>? = nil) {
        guard available(in: model) else { return }
        #if os(macOS)
        if model.sheet == .drafts {
            if self == .help { model.showingCommands = true; return }
            if self == .undo {
                if let notice = model.notice { model.undoNotice(notice) }
                return
            }
            if self == .drafts { return }
            if self != .mailboxSidebar { model.sheet = nil }
        }
        #endif
        switch self {
        case .compose: model.compose()
        case .reply: model.compose(.reply)
        case .replyAll: model.compose(.replyAll)
        case .forward: model.compose(.forward)
        case .replyFrom: model.chooseAddress(.reply)
        case .replyAllFrom: model.chooseAddress(.replyAll)
        case .forwardFrom: model.chooseAddress(.forward)
        case .archive: model.perform(.archive, label: "Done")
        case .moveToInbox: model.perform(.restore, label: "Moved to Inbox")
        case .star:
            let star = targets(model).contains { !$0.starred }
            model.perform(.star(star), label: star ? "Starred" : "Star removed")
        case .read:
            let read = Self.marksRead(in: model)
            model.perform(.read(read), label: read ? "Marked read" : "Marked unread")
        case .snooze:
            model.presentSnooze(model.activeKeys, fromReader: model.readerVisible && model.marked.isEmpty)
        case .followUpDone: if let target = model.commandFollowUp { model.changeFollowUp(target) }
        case .followUpLater: if let target = model.commandFollowUp { model.chooseFollowUpTime(target) }
        case .trash: model.perform(.trash, label: "Moved to Trash")
        case .move: model.presentFiling()
        case .undo: model.undoLast()
        case .search:
            #if os(iOS)
            if !model.showsSplitReader { model.leaveReader() }
            #elseif os(macOS)
            // DesktopMail clears searchFocus before the new field becomes first responder.
            model.editingSearch = true
            #endif
            model.searchFocus = true
        case .next: model.step(1)
        case .previous: model.step(-1)
        case .summarize: model.summarize()
        case .drafts: model.openMailboxSheet(.drafts)
        case .outbox: model.openMailboxSheet(.outbox)
        case .all: model.openFolder(.all)
        case .inbox: model.openFolder(.inbox)
        case .unreadInbox: model.openFolder(.unreadInbox)
        case .done: model.openFolder(.archive)
        case .sent: model.openFolder(.sent)
        case .starred: model.openFolder(.starred)
        case .snoozed: model.openFolder(.snoozed)
        case .reminders: model.openFolder(.reminders)
        #if os(macOS)
        case .open: model.readSelection()
        #endif
        case .mark:
            guard let key = model.selection else { return }
            model.toggleMark(key)
            #if os(iOS)
            model.selecting = !model.marked.isEmpty
            #endif
        case .selectLoaded: model.selectLoaded()
        case .clearSelection: model.clearMarks()
        #if os(macOS)
        case .readingPane, .mailboxSidebar, .contactSidebar: visibility?.wrappedValue.toggle()
        case .accounts: model.sheet = .accounts
        case .shortcuts: model.sheet = .shortcuts
        #endif
        case .settings: model.sheet = .options
        case .help: model.sheet = .commands
        }
    }
}

#if os(macOS)
struct CommandKey: View {
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(verbatim: text)
            .font(.system(size: 11, weight: .medium, design: .monospaced))
            .foregroundStyle(MailColor.muted)
            .padding(.horizontal, 5).frame(minWidth: 21, minHeight: 19)
            .background(MailColor.raised, in: RoundedRectangle(cornerRadius: 5))
            .overlay(RoundedRectangle(cornerRadius: 5).strokeBorder(MailColor.ink.opacity(0.14)))
            .fixedSize().accessibilityHidden(true)
    }
}

@MainActor @Observable
final class FolderKeyGuide {
    private(set) var visible = false
    @ObservationIgnored private var timer: Task<Void, Never>?
    @ObservationIgnored private(set) var deadline: TimeInterval?

    func update(until end: TimeInterval?) {
        guard deadline != end else { return }
        deadline = end
        timer?.cancel()
        // Key events and systemUptime share a clock. Typing G E quickly
        // should never flash the guide or extend the shortcut's deadline.
        timer = Task { [weak self] in
            guard !Task.isCancelled else { return }
            guard let end else { self?.visible = false; return }
            do {
                try await Task.sleep(for: .milliseconds(180))
                let remaining = end - ProcessInfo.processInfo.systemUptime
                guard remaining > 0 else { self?.visible = false; return }
                self?.visible = true
                try await Task.sleep(for: .seconds(remaining))
                self?.visible = false
            } catch {}
        }
    }
}

struct KeyMonitor: NSViewRepresentable {
    let model: Workspace
    let suspended: Bool
    private let inbox: FolderShortcut.Visit?
    private let guide: FolderKeyGuide?

    init(model: Workspace, suspended: Bool = false, guide: FolderKeyGuide? = nil) {
        self.model = model
        self.suspended = suspended
        self.guide = guide
        // Observe transitions even when no keystroke occurs while a sheet or field is active.
        inbox = suspended ? nil : InboxShortcuts.context(model)
    }

    final class Events: NSView {
        private static let resets = [NSWindow.didResignKeyNotification, NSWindow.willBeginSheetNotification]
        private var monitor: Any?
        private var shortcuts = InboxShortcuts()
        private weak var guide: FolderKeyGuide?
        var model: Workspace?
        var suspended = false

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            remove()
            guard let window else { return }
            for name in Self.resets {
                NotificationCenter.default.addObserver(self, selector: #selector(windowChanged(_:)),
                                                       name: name, object: window)
            }
            let events: NSEvent.EventTypeMask = [.keyDown, .leftMouseDown, .rightMouseDown, .otherMouseDown]
            monitor = NSEvent.addLocalMonitorForEvents(matching: events) { [weak self] event in
                guard let self else { return event }
                guard event.type == .keyDown, let window = self.window, window.isKeyWindow,
                      window.attachedSheet == nil, NSApp.modalWindow == nil, event.window == window else {
                    self.reset()
                    return event
                }
                return self.handle(event, firstResponder: window.firstResponder)
            }
        }

        @objc private func windowChanged(_ notification: Notification) { reset() }

        private func reset() {
            shortcuts.reset()
            guide?.update(until: nil)
        }

        func update(_ view: KeyMonitor) {
            model = view.model
            suspended = view.suspended
            guide = view.guide
            shortcuts.invalidate(unless: view.inbox)
            guide?.update(until: shortcuts.folderDeadline)
        }

        func handle(_ event: NSEvent, firstResponder: NSResponder?) -> NSEvent? {
            guard let model else { reset(); return event }
            defer { guide?.update(until: shortcuts.folderDeadline) }
            switch shortcuts.resolve(event, in: model, firstResponder: firstResponder, suspended: suspended) {
            case .command(let command):
                command.run(in: model)
                return nil
            case .escape: return model.escapeInbox() ? nil : event
            case .consume: return nil
            case .pass: return event
            }
        }

        func remove() {
            reset()
            for name in Self.resets { NotificationCenter.default.removeObserver(self, name: name, object: nil) }
            if let monitor { NSEvent.removeMonitor(monitor); self.monitor = nil }
        }
    }
    func makeNSView(context: Context) -> Events {
        let view = Events()
        view.update(self)
        return view
    }
    func updateNSView(_ nsView: Events, context: Context) { nsView.update(self) }
    static func dismantleNSView(_ nsView: Events, coordinator: ()) { nsView.remove() }
}

struct PaletteHover {
    private(set) var command: MailCommand?
    private var stationaryPoint: CGPoint?

    mutating func suppress(at point: CGPoint) {
        command = nil
        stationaryPoint = point
    }

    mutating func enter(_ row: MailCommand, at point: CGPoint) {
        guard point != stationaryPoint else { return }
        stationaryPoint = nil
        command = row
    }

    mutating func leave(_ row: MailCommand) {
        if command == row { command = nil }
    }
}
#endif

// Return and deferred commands must still act on the target the user chose.
struct PaletteEntry: Identifiable, Equatable {
    let command: MailCommand
    private enum Target: Equatable {
        case mailbox
        case rows(Workspace.ActionSelection)
        case followUp(store: ObjectIdentifier, key: MailKey, draftId: String, revision: String)
        case undo(UUID)
        #if os(macOS)
        case draftUndo(notice: UUID, receipt: String)
        #endif
    }
    private let target: Target?
    private let source: ComposeSource?
    private let flagLabel: String?
    var id: String { command.id }

    @MainActor init(_ command: MailCommand, in model: Workspace, selection: Workspace.ActionSelection? = nil) {
        self.command = command
        switch command {
        case .reply, .replyAll, .forward, .replyFrom, .replyAllFrom, .forwardFrom:
            source = model.composeSource
        default:
            source = nil
        }
        switch command {
        case .archive, .moveToInbox, .move, .trash, .snooze, .read, .star,
             .reply, .replyAll, .forward, .replyFrom, .replyAllFrom, .forwardFrom, .summarize:
            target = (selection ?? model.actionSelection(for: model.activeKeys)).map(Target.rows)
        case .followUpDone, .followUpLater:
            if let reminder = model.commandFollowUp, let engine = model.engine {
                target = .followUp(store: ObjectIdentifier(engine), key: reminder.key,
                                   draftId: reminder.followUp.draftId, revision: reminder.followUp.revision)
            } else {
                target = nil
            }
        #if os(macOS)
        case .undo where model.sheet == .drafts:
            if let notice = model.notice, let receipt = model.draftUndoReceipt {
                target = .draftUndo(notice: notice.id, receipt: receipt)
            } else {
                target = nil
            }
        #endif
        case .undo:
            target = model.undoToken.map(Target.undo)
        default:
            target = .mailbox
        }
        flagLabel = command == .read || command == .star ? command.label(in: model) : nil
    }

    @MainActor func resolve(in model: Workspace) -> MailCommand? {
        guard target != nil, self == PaletteEntry(command, in: model) else { return nil }
        return command
    }
}

enum PaletteSelection {
    case initial
    case selected(PaletteEntry?)

    // Only opening the palette or editing the query picks a default.
    // A refresh may remove the Return target, but cannot substitute another.
    func active(in matches: [PaletteEntry]) -> PaletteEntry? {
        switch self {
        case .initial: return matches.first
        case .selected(let entry): return entry.flatMap { matches.contains($0) ? $0 : nil }
        }
    }
}

struct Palette: View {
    @Environment(Workspace.self) private var model
    @State private var search = ""
    @State private var selection = PaletteSelection.initial
    #if os(macOS)
    @State private var hover = PaletteHover()
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailboxSidebar") private var mailboxes = true
    @FocusedValue(\.contactSidebar) private var contact
    #else
    @FocusState private var focused: Bool
    #endif

    private func visibility(_ command: MailCommand) -> Binding<Bool>? {
        #if os(macOS)
        switch command {
        case .readingPane: return $split
        case .mailboxSidebar: return $mailboxes
        // DesktopMail chooses a separate preference in a narrow split.
        case .contactSidebar: return contact
        default: return nil
        }
        #else
        return nil
        #endif
    }

    private func clearHover() {
        #if os(macOS)
        hover.suppress(at: NSEvent.mouseLocation)
        #endif
    }

    private var query: Binding<String> {
        Binding(get: { search }, set: { value in
            guard search != value else { return }
            clearHover()
            search = value
            // A field editor can send Return before SwiftUI renders the new results.
            selection = .selected(filtered.first)
        })
    }

    private var filtered: [PaletteEntry] {
        let terms = search.split(whereSeparator: \.isWhitespace)
        var commands = MailCommand.palette(in: model)
        #if os(macOS)
        if contact == nil { commands.removeAll { $0 == .contactSidebar } }
        #endif
        if !terms.isEmpty, let index = commands.firstIndex(of: .trash) {
            // "Move" should offer filing before Move to Trash.
            commands.remove(at: index)
            commands.append(.trash)
        }
        let selection = model.actionSelection(for: model.activeKeys)
        return commands.filter {
            $0.matches(terms, in: model, isShown: visibility($0)?.wrappedValue)
        }.map { PaletteEntry($0, in: model, selection: selection) }
    }

    private var selectionLabel: String? {
        if model.sheet == .drafts { return nil }
        let keys = model.activeKeys
        if keys.count > 1 { return "\(keys.count) conversations" }
        guard let key = keys.first, let row = model.rows.first(where: { $0.id == key }) else { return nil }
        let mailbox = model.accounts.first { $0.id == key.accountId }?.shortName ?? ""
        return [mailbox, row.sender, row.subject].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        let matches = filtered
        let active = selection.active(in: matches)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "command").frame(width: 20).foregroundStyle(MailColor.secondary)
                    .accessibilityHidden(true)
                #if os(macOS)
                DesktopSearchInput(search: query, advance: advance, submit: submit, close: close,
                                   purpose: .commands)
                    .frame(minHeight: 24)
                #else
                TextField("Search commands", text: query).textFieldStyle(.plain)
                    .focused($focused).font(.title3).accessibilityIdentifier("commands.search")
                    .onSubmit(submit)
                    .onKeyPress(keys: [.upArrow, .downArrow], phases: [.down, .repeat]) { event in
                        guard event.modifiers.intersection([.command, .control, .option, .shift]).isEmpty else {
                            return .ignored
                        }
                        advance(event.key == .upArrow ? -1 : 1)
                        return .handled
                    }
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
                #endif
                #if os(macOS)
                Button(action: close) {
                    CommandKey("esc").padding(3)
                }
                    .buttonStyle(QuietButton()).keyboardShortcut(.cancelAction)
                    .accessibilityLabel("Close commands")
                #else
                Button("Close", action: close).frame(minHeight: 44)
                #endif
            }
            .padding(.horizontal, 16)
            .frame(minHeight: 46)
            if let selectionLabel {
                Text(selectionLabel)
                    .font(.callout).foregroundStyle(MailColor.secondary)
                    .lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, 46).padding(.trailing, 16).padding(.bottom, 10)
                    .accessibilityLabel("Selected: \(selectionLabel)")
            }
            Rectangle().fill(MailColor.line).frame(height: 0.5)
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(matches) { entry in
                            row(entry, active: active == entry)
                        }
                        if matches.isEmpty {
                            Text("No matching commands").foregroundStyle(MailColor.secondary)
                                .frame(maxWidth: .infinity, minHeight: 53)
                        }
                    }.padding(6)
                }
                .onChange(of: active) { if let active { scroll.scrollTo(active.id) } }
                .onChange(of: matches, initial: true) {
                    // A late message can add recipient choices above the current row.
                    clearHover()
                    selection = .selected(active)
                    if let active { scroll.scrollTo(active.id) }
                }
            }
        }
        #if os(iOS)
        .onAppear { focused = true }
        #endif
        #if os(macOS)
        .onExitCommand(perform: close)
        .frame(width: 492, height: min(425, max(112, (selectionLabel == nil ? 59 : 85) + CGFloat(matches.count) * 34)))
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MailColor.line, lineWidth: 1))
        .shadow(color: .black.opacity(0.19), radius: 26, y: 12)
        #endif
    }

    private func row(_ entry: PaletteEntry, active: Bool) -> some View {
        let command = entry.command
        let name = command.label(in: model, isShown: visibility(command)?.wrappedValue)
        return Button { run(entry) } label: {
            HStack(spacing: 10) {
                Image(systemName: command.spec.1).frame(width: 20)
                    .foregroundStyle(active ? MailColor.focus : MailColor.secondary)
                    .accessibilityHidden(true)
                Text(name).foregroundStyle(MailColor.ink)
                Spacer(minLength: 6)
                #if os(macOS)
                let keys = command.shortcut(in: model)
                if !keys.isEmpty { CommandKey(keys) }
                #endif
            }
            .padding(.horizontal, 10)
            #if os(macOS)
            .frame(height: 34)
            #else
            .frame(minHeight: 46)
            #endif
            .contentShape(Rectangle())
            .background(active ? MailColor.selected : .clear, in: RoundedRectangle(cornerRadius: 5))
        }
        .buttonStyle(.plain)
        .id(command.id)
        .accessibilityLabel(name).accessibilityIdentifier("commands." + command.id)
        .accessibilityAddTraits(active ? .isSelected : [])
        #if os(macOS)
        .help(command.shortcutHelp(name, in: model))
        .background(hover.command == command && !active ? MailColor.secondary.opacity(0.07) : .clear,
                    in: RoundedRectangle(cornerRadius: 5))
        .onContinuousHover { phase in
            // Scrolling changes row-local coordinates even when the mouse hasn't moved.
            if case .active = phase {
                if hover.command != command {
                    hover.enter(command, at: NSEvent.mouseLocation)
                }
            } else {
                hover.leave(command)
            }
        }
        #endif
    }

    private func advance(_ delta: Int) {
        clearHover()
        let enabled = filtered
        guard !enabled.isEmpty else { return }
        let current = selection.active(in: enabled)
        let index = current.flatMap { enabled.firstIndex(of: $0) } ?? (delta > 0 ? -1 : 0)
        let next = enabled[(index + delta + enabled.count) % enabled.count]
        selection = .selected(next)
        let command = next.command
        AccessibilityNotification.Announcement(command.label(in: model, isShown: visibility(command)?.wrappedValue)).post()
    }

    private func submit() {
        guard case .selected(let selected?) = selection else { return }
        run(selected)
    }

    private func close() {
        #if os(macOS)
        model.showingCommands = false
        #else
        model.sheet = nil
        #endif
    }

    private func run(_ entry: PaletteEntry) {
        let command = entry.command
        guard filtered.contains(entry), command.available(in: model) else { return }
        #if os(macOS)
        guard model.showingCommands else { return }
        let target = visibility(command)
        close()
        entry.resolve(in: model)?.run(in: model, visibility: target)
        #else
        guard model.sheet == .commands else { return }
        model.afterSheet = command
        model.sheet = nil
        #endif
    }
}
