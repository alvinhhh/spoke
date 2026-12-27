import Accessibility
import SwiftUI

enum MailCommand: String, CaseIterable, Identifiable {
    case compose, reply, replyAll, forward, replyFrom, replyAllFrom, forwardFrom, archive, star, read, snooze, followUpDone, followUpLater, trash, move, undo, search, next, previous, summarize, drafts, outbox, all, settings, help
    case inbox, sent, snoozed, starred, reminders
    #if os(macOS)
    case readingPane, mailboxSidebar, contactSidebar
    #endif
    var id: String { rawValue }
    var spec: (String, String, String) {
        switch self {
        case .compose: return ("Compose", "square.and.pencil", "C")
        case .reply: return ("Reply", "arrowshape.turn.up.left", "R")
        case .replyAll: return ("Reply all", "arrowshape.turn.up.left.2", "⇧R")
        case .forward: return ("Forward", "arrowshape.turn.up.right", "F")
        case .replyFrom: return ("Reply from another address…", "arrowshape.turn.up.left", "")
        case .replyAllFrom: return ("Reply all from another address…", "arrowshape.turn.up.left.2", "")
        case .forwardFrom: return ("Forward from another address…", "arrowshape.turn.up.right", "")
        case .archive: return ("Archive", "archivebox", "E")
        case .star: return ("Toggle star", "star", "S")
        case .read: return ("Mark read or unread", "envelope", "U")
        case .snooze: return ("Snooze", "clock", "H")
        case .followUpDone: return ("Follow-up done", "checkmark", "D")
        case .followUpLater: return ("Follow up later…", "bell", "T")
        case .trash: return ("Move to Trash", "trash", "⌘⌫")
        case .move: return ("Move or label", "folder", "L")
        case .undo: return ("Undo last action", "arrow.uturn.backward", "Z")
        case .search: return ("Search mail", "magnifyingglass", "/")
        case .next: return ("Next conversation", "arrow.down", "J")
        case .previous: return ("Previous conversation", "arrow.up", "K")
        case .summarize: return ("Summarize", "text.alignleft", "")
        case .drafts: return ("Drafts", "doc", "")
        case .outbox: return ("Outbox", "tray.and.arrow.up", "")
        case .all: return ("All Mail", "tray.full", "")
        case .inbox: return ("Go to Inbox", MailView.inbox.icon, "")
        case .sent: return ("Go to Sent", MailView.sent.icon, "")
        case .snoozed: return ("Go to Snoozed", MailView.snoozed.icon, "")
        case .starred: return ("Go to Starred", MailView.starred.icon, "")
        case .reminders: return ("Go to Follow-ups", MailView.reminders.icon, "")
        #if os(macOS)
        case .readingPane: return ("Reading pane", "rectangle.split.2x1", "⌥⌘2")
        case .mailboxSidebar: return ("Mailbox sidebar", "sidebar.left", "⌘B")
        case .contactSidebar: return ("Contact sidebar", "sidebar.right", "⌘.")
        #endif
        case .settings: return ("Settings", "gearshape", "⌘,")
        case .help: return ("Commands and shortcuts", "command", "?")
        }
    }
    @MainActor private func targets(_ model: Workspace) -> [MailRow] {
        if model.marked.isEmpty { return model.selectedRow.map { [$0] } ?? [] }
        return model.rows.filter { model.marked.contains($0.id) }
    }

    @MainActor func label(in model: Workspace, isShown: Bool? = nil) -> String {
        if let isShown {
            return (isShown ? "Hide " : "Show ") + spec.0.lowercased()
        }
        switch self {
        case .reply: return model.selectedRow?.replyLabel ?? spec.0
        case .replyAll: return model.selectedRow?.replyAllLabel ?? spec.0
        case .forward: return model.selectedRow?.forwardLabel ?? spec.0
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
        let name = label(in: model, isShown: isShown)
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
        case .trash: aliases = "Delete"
        case .settings: aliases = "Preferences"
        case .star: aliases = spec.0
        case .reminders: aliases = "Reminders follow ups"
        case .all, .drafts, .outbox: aliases = "Go to"
        #if os(macOS)
        case .readingPane: aliases = "Split view preview side by side layout"
        case .mailboxSidebar: aliases = "Left navigation folders mailboxes"
        case .contactSidebar: aliases = "Right contacts people details"
        #endif
        default: aliases = ""
        }
        return terms.allSatisfy { term in
            name.localizedStandardContains(String(term)) || aliases.localizedStandardContains(String(term))
        }
    }

    @MainActor func available(in model: Workspace) -> Bool {
        switch self {
        case .replyFrom, .replyAllFrom, .forwardFrom:
            return MailCommand.reply.available(in: model) && model.accounts.contains {
                $0.id == model.selection?.accountId && $0.provider == .gmail && !$0.sample
            }
        case .reply, .replyAll, .forward, .summarize:
            guard let selected = model.selection else { return false }
            return !model.hasNewMessage && model.messages.contains {
                $0.folder != "drafts" && $0.accountId == selected.accountId && $0.threadId == selected.threadId
            } && (model.marked.isEmpty || model.marked == [selected])
        case .archive, .star, .read, .snooze, .move, .trash: return !model.activeKeys.isEmpty
        case .followUpDone, .followUpLater:
            return model.commandFollowUp != nil
        case .undo: return model.canUndo
        case .next, .previous: return !model.rows.isEmpty
        default: return true
        }
    }
    @MainActor func run(in model: Workspace, visibility: Binding<Bool>? = nil) {
        guard available(in: model) else { return }
        switch self {
        case .compose: model.compose()
        case .reply: model.compose(.reply)
        case .replyAll: model.compose(.replyAll)
        case .forward: model.compose(.forward)
        case .replyFrom: model.chooseAddress(.reply)
        case .replyAllFrom: model.chooseAddress(.replyAll)
        case .forwardFrom: model.chooseAddress(.forward)
        case .archive: model.perform(.archive, label: "Archived")
        case .star:
            let star = targets(model).contains { !$0.starred }
            model.perform(.star(star), label: star ? "Starred" : "Star removed")
        case .read:
            let read = targets(model).contains { $0.unread }
            model.perform(.read(read), label: read ? "Marked read" : "Marked unread")
        case .snooze: model.snoozeKeys = model.activeKeys; model.sheet = .snooze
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
        case .drafts: model.sheet = .drafts
        case .outbox: model.sheet = .outbox
        case .all: model.navigate(.all, account: model.accountId)
        case .inbox: model.navigate(.inbox, account: model.accountId)
        case .sent: model.navigate(.sent, account: model.accountId)
        case .starred: model.navigate(.starred, account: model.accountId)
        case .snoozed: model.navigate(.snoozed, account: model.accountId)
        case .reminders: model.navigate(.reminders, account: model.accountId)
        #if os(macOS)
        case .readingPane, .mailboxSidebar, .contactSidebar: visibility?.wrappedValue.toggle()
        #endif
        case .settings: model.sheet = .options
        case .help: model.sheet = .commands
        }
    }
}

#if os(macOS)
struct KeyMonitor: NSViewRepresentable {
    let model: Workspace

    final class Events: NSView {
        private var monitor: Any?
        var model: Workspace?
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            remove()
            guard window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard let self, let window = self.window,
                      window.isKeyWindow, window.attachedSheet == nil, event.window == window else { return event }
                return self.handle(event, firstResponder: window.firstResponder)
            }
        }
        func handle(_ event: NSEvent, firstResponder: NSResponder?) -> NSEvent? {
            guard let model, model.connected, model.failure == nil, model.editor == nil, model.sheet == nil,
                  !model.searchFocus, !model.editingSearch,
                  !(firstResponder is NSText), !(firstResponder is NSControl),
                  !(firstResponder is NSTextInputClient) else { return event }
            if event.keyCode == 51 && event.modifierFlags.intersection([.command, .control, .option, .shift]) == .command {
                guard MailCommand.trash.available(in: model) else { return event }
                if !event.isARepeat { MailCommand.trash.run(in: model) }
                return nil
            }
            guard !event.modifierFlags.contains(.command), !event.modifierFlags.contains(.control),
                  !event.modifierFlags.contains(.option), let raw = event.characters, !raw.isEmpty else { return event }
            switch event.keyCode {
            case 36, 76:
                // Both split layouts already show the selected conversation.
                if !model.showsSplitReader, !event.isARepeat { model.readSelection() }
                return nil
            case 53:
                return model.escapeInbox() ? nil : event
            case 125, 126:
                model.step(event.keyCode == 125 ? 1 : -1)
                return nil
            case 49:
                guard model.showsSplitReader || !model.readerPresented, let key = model.selection else { return event }
                if !event.isARepeat, !model.marked.insert(key).inserted { model.marked.remove(key) }
                return nil
            default: break
            }
            let match = event.modifierFlags.contains(.shift) && raw.lowercased() == "r" ? "⇧R" : raw.uppercased()
            guard let command = MailCommand.allCases.first(where: { $0.spec.2 == match }) else { return event }
            if !event.isARepeat || [.next, .previous].contains(command) { command.run(in: model) }
            return nil
        }
        func remove() {
            if let monitor { NSEvent.removeMonitor(monitor); self.monitor = nil }
        }
    }
    func makeNSView(context: Context) -> Events {
        let view = Events()
        view.model = model
        return view
    }
    func updateNSView(_ nsView: Events, context: Context) { nsView.model = model }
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

struct Palette: View {
    @Environment(Workspace.self) private var model
    @State private var search = ""
    @State private var selected: MailCommand?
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
            selected = filtered.first { $0.available(in: model) }
        })
    }

    private var filtered: [MailCommand] {
        let terms = search.split(whereSeparator: \.isWhitespace)
        var commands = MailCommand.allCases
        if !MailCommand.replyFrom.available(in: model) {
            commands.removeAll { $0 == .replyFrom || $0 == .replyAllFrom || $0 == .forwardFrom }
        }
        if !MailCommand.followUpDone.available(in: model) {
            commands.removeAll { $0 == .followUpDone || $0 == .followUpLater }
        }
        #if os(macOS)
        if contact == nil { commands.removeAll { $0 == .contactSidebar } }
        if model.activeKeys.count == 1 {
            // Keep the order stable while a selected conversation is loading.
            commands.removeAll { $0 == .compose }
            commands.insert(.compose, at: commands.firstIndex(of: .archive) ?? commands.endIndex)
        }
        #endif
        if !terms.isEmpty {
            // "Move" should offer filing before Move to Trash.
            commands.removeAll { $0 == .trash }
            commands.append(.trash)
        }
        return commands.filter {
            $0 != .help && $0.matches(terms, in: model, isShown: visibility($0)?.wrappedValue)
        }
    }

    private var selectionLabel: String? {
        let keys = model.activeKeys
        if keys.count > 1 { return "\(keys.count) conversations" }
        guard let key = keys.first, let row = model.rows.first(where: { $0.id == key }) else { return nil }
        let mailbox = model.accounts.first { $0.id == key.accountId }?.shortName ?? ""
        return [mailbox, row.sender, row.subject].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var body: some View {
        let matches = filtered
        let enabled = matches.filter { $0.available(in: model) }
        let active = selected.flatMap { enabled.contains($0) ? $0 : nil } ?? enabled.first
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "command").frame(width: 20).foregroundStyle(MailColor.secondary)
                    .accessibilityHidden(true)
                #if os(macOS)
                PaletteInput(search: query, advance: advance, submit: submit, close: { model.sheet = nil })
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
                Button("esc") { model.sheet = nil }
                    .font(.system(size: 12, design: .monospaced)).foregroundStyle(MailColor.secondary)
                    .buttonStyle(.plain).keyboardShortcut(.cancelAction)
                    .accessibilityLabel("Close commands")
                #else
                Button("Close") { model.sheet = nil }.frame(minHeight: 44)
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
                        ForEach(matches) { command in
                            row(command, active: active == command)
                        }
                        if matches.isEmpty {
                            Text("No matching commands").foregroundStyle(MailColor.secondary)
                                .frame(maxWidth: .infinity, minHeight: 53)
                        }
                    }.padding(6)
                }
                .onChange(of: active) { if let active { scroll.scrollTo(active.id) } }
                .onChange(of: matches) {
                    clearHover()
                    if let active { scroll.scrollTo(active.id) }
                }
            }
        }
        #if os(iOS)
        .onAppear { focused = true }
        #endif
        .onChange(of: enabled, initial: true) {
            // Loading a conversation can insert address choices above the current row.
            clearHover()
            selected = active
        }
        #if os(macOS)
        .onExitCommand { model.sheet = nil }
        .frame(width: 492, height: min(433, max(112, (selectionLabel == nil ? 59 : 85) + CGFloat(matches.count) * 29)))
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MailColor.line, lineWidth: 1))
        .shadow(color: .black.opacity(0.19), radius: 26, y: 12)
        #endif
    }

    private func row(_ command: MailCommand, active: Bool) -> some View {
        let name = command.label(in: model, isShown: visibility(command)?.wrappedValue)
        let enabled = command.available(in: model)
        return Button { run(command) } label: {
            HStack(spacing: 10) {
                #if os(iOS)
                Image(systemName: command.spec.1).frame(width: 20)
                    .foregroundStyle(enabled && active ? MailColor.focus : MailColor.secondary)
                #endif
                Text(name).foregroundStyle(enabled ? MailColor.ink : MailColor.secondary)
                Spacer(minLength: 6)
                #if os(macOS)
                Text(command.spec.2).font(.system(size: 12, design: .monospaced)).foregroundStyle(MailColor.secondary)
                #endif
            }
            .padding(.horizontal, 10)
            #if os(macOS)
            .padding(.leading, 30)
            .frame(height: 29)
            #else
            .frame(minHeight: 46)
            #endif
            .contentShape(Rectangle())
            .background(active && enabled ? MailColor.selected : .clear, in: RoundedRectangle(cornerRadius: 5))
        }
        .buttonStyle(.plain).disabled(!enabled)
        .id(command.id)
        .accessibilityLabel(name).accessibilityIdentifier("commands." + command.id)
        .accessibilityAddTraits(active && enabled ? .isSelected : [])
        #if os(macOS)
        .background(hover.command == command && enabled && !active ? MailColor.secondary.opacity(0.07) : .clear,
                    in: RoundedRectangle(cornerRadius: 5))
        .onContinuousHover { phase in
            // Scrolling changes row-local coordinates even when the mouse hasn't moved.
            if case .active = phase {
                if enabled && hover.command != command {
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
        let enabled = filtered.filter { $0.available(in: model) }
        guard !enabled.isEmpty else { return }
        let index = selected.flatMap { enabled.firstIndex(of: $0) } ?? 0
        let next = enabled[(index + delta + enabled.count) % enabled.count]
        selected = next
        AccessibilityNotification.Announcement(next.label(in: model, isShown: visibility(next)?.wrappedValue)).post()
    }

    private func submit() {
        guard let selected else { return }
        run(selected)
    }

    private func run(_ command: MailCommand) {
        guard model.sheet == .commands, filtered.contains(command), command.available(in: model) else { return }
        #if os(macOS)
        let target = visibility(command)
        model.sheet = nil
        command.run(in: model, visibility: target)
        #else
        model.afterSheet = command
        model.sheet = nil
        #endif
    }
}
