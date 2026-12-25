import SwiftUI

enum MailCommand: String, CaseIterable, Identifiable {
    case compose, reply, replyAll, forward, archive, star, read, snooze, trash, move, undo, search, next, previous, summarize, drafts, outbox, all, settings, help
    var id: String { rawValue }
    var spec: (String, String, String) {
        switch self {
        case .compose: return ("Compose", "square.and.pencil", "C")
        case .reply: return ("Reply", "arrowshape.turn.up.left", "R")
        case .replyAll: return ("Reply all", "arrowshape.turn.up.left.2", "⇧R")
        case .forward: return ("Forward", "arrowshape.turn.up.right", "F")
        case .archive: return ("Archive", "archivebox", "E")
        case .star: return ("Toggle star", "star", "S")
        case .read: return ("Mark read or unread", "envelope", "U")
        case .snooze: return ("Snooze", "clock", "H")
        case .trash: return ("Move to Trash", "trash", "")
        case .move: return ("Move or label", "folder", "L")
        case .undo: return ("Undo last action", "arrow.uturn.backward", "Z")
        case .search: return ("Search mail", "magnifyingglass", "/")
        case .next: return ("Next conversation", "arrow.down", "J")
        case .previous: return ("Previous conversation", "arrow.up", "K")
        case .summarize: return ("Summarize", "text.alignleft", "")
        case .drafts: return ("Drafts", "doc", "")
        case .outbox: return ("Outbox", "tray.and.arrow.up", "")
        case .all: return ("All Mail", "tray.full", "")
        case .settings: return ("Settings", "gearshape", "⌘,")
        case .help: return ("Commands and shortcuts", "command", "?")
        }
    }
    @MainActor private func targets(_ model: Workspace) -> [MailRow] {
        if model.marked.isEmpty { return model.selectedRow.map { [$0] } ?? [] }
        return model.rows.filter { model.marked.contains($0.id) }
    }

    @MainActor func label(in model: Workspace) -> String {
        switch self {
        case .star:
            let rows = targets(model)
            return rows.isEmpty || rows.contains(where: { !$0.starred }) ? "Star" : "Remove star"
        case .read:
            let rows = targets(model)
            return rows.isEmpty || rows.contains(where: { $0.unread }) ? "Mark as read" : "Mark as unread"
        default: return spec.0
        }
    }

    @MainActor func available(in model: Workspace) -> Bool {
        switch self {
        case .reply, .replyAll, .forward, .summarize: return model.selection != nil && !model.messages.isEmpty
        case .archive, .star, .read, .snooze, .move, .trash: return !model.activeKeys.isEmpty
        case .undo: return !model.undo.isEmpty
        case .next, .previous: return !model.rows.isEmpty
        default: return true
        }
    }
    @MainActor func run(in model: Workspace) {
        guard available(in: model) else { return }
        switch self {
        case .compose: model.compose()
        case .reply: model.compose(.reply)
        case .replyAll: model.compose(.replyAll)
        case .forward: model.compose(.forward)
        case .archive: model.perform(.archive, label: "Archived")
        case .star:
            let star = targets(model).contains { !$0.starred }
            model.perform(.star(star), label: star ? "Starred" : "Star removed")
        case .read:
            let read = targets(model).contains { $0.unread }
            model.perform(.read(read), label: read ? "Marked read" : "Marked unread")
        case .snooze: model.snoozeKeys = model.activeKeys; model.sheet = .snooze
        case .trash: model.perform(.trash, label: "Moved to Trash")
        case .move: model.sheet = .label
        case .undo: model.undoLast()
        case .search: model.searchFocus = true
        case .next: model.step(1)
        case .previous: model.step(-1)
        case .summarize: model.summarize()
        case .drafts: model.sheet = .drafts
        case .outbox: model.sheet = .outbox
        case .all: model.navigate(.all, account: model.accountId)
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
                guard let self, let model = self.model, let window = self.window,
                      window.isKeyWindow, window.attachedSheet == nil, event.window == window,
                      model.connected, model.failure == nil, model.editor == nil, model.sheet == nil,
                      !(window.firstResponder is NSText), !(window.firstResponder is NSTextField),
                      !event.modifierFlags.contains(.command), !event.modifierFlags.contains(.control),
                      !event.modifierFlags.contains(.option), let raw = event.characters, !raw.isEmpty else { return event }
                switch event.keyCode {
                case 36, 76:
                    model.readSelection()
                    return nil
                case 53:
                    if model.selecting || !model.marked.isEmpty { model.selecting = false; model.marked.removeAll() }
                    else if model.readerPresented { model.readerPresented = false }
                    else { return event }
                    return nil
                case 125, 126:
                    model.step(event.keyCode == 125 ? 1 : -1)
                    return nil
                case 49:
                    guard !model.readerPresented, let key = model.selection else { return event }
                    if !event.isARepeat, !model.marked.insert(key).inserted { model.marked.remove(key) }
                    return nil
                default: break
                }
                let match = event.modifierFlags.contains(.shift) && raw.lowercased() == "r" ? "⇧R" : raw.uppercased()
                guard let command = MailCommand.allCases.first(where: { $0.spec.2 == match }) else { return event }
                if !event.isARepeat || [.next, .previous].contains(command) { command.run(in: model) }
                return nil
            }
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
#endif

struct Palette: View {
    @Environment(Workspace.self) private var model
    @State private var search = ""
    @State private var selected = 0
    #if os(macOS)
    @State private var hover: MailCommand?
    #else
    @FocusState private var focused: Bool
    #endif
    private var filtered: [MailCommand] {
        let term = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return MailCommand.allCases.filter {
            $0 != .help && (term.isEmpty || $0.label(in: model).localizedCaseInsensitiveContains(term)
                || $0.spec.0.localizedCaseInsensitiveContains(term))
        }
    }

    var body: some View {
        let matches = filtered
        let active = matches.indices.contains(selected) ? matches[selected] : nil
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "command").frame(width: 20).foregroundStyle(MailColor.secondary)
                #if os(macOS)
                PaletteInput(search: $search, advance: advance, submit: {
                    let current = filtered
                    if current.indices.contains(selected) { run(current[selected]) }
                }, close: { model.sheet = nil })
                .frame(minHeight: 24)
                #else
                TextField("Search commands", text: $search).textFieldStyle(.plain)
                    .focused($focused).font(.title3).accessibilityIdentifier("commands.search")
                    .onSubmit { if let active { run(active) } }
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
            }
        }
        #if os(iOS)
        .onAppear { focused = true }
        #endif
        .onChange(of: search) { selected = matches.firstIndex { $0.available(in: model) } ?? 0 }
        #if os(macOS)
        .onExitCommand { model.sheet = nil }
        .frame(width: 492, height: min(409, max(112, 59 + CGFloat(matches.count) * 35)))
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MailColor.line, lineWidth: 1))
        .shadow(color: .black.opacity(0.19), radius: 26, y: 12)
        #endif
    }

    private func row(_ command: MailCommand, active: Bool) -> some View {
        let name = command.label(in: model)
        let (_, icon, hint) = command.spec
        let enabled = command.available(in: model)
        return Button { run(command) } label: {
            HStack(spacing: 10) {
                Image(systemName: icon).frame(width: 20)
                    .foregroundStyle(enabled && active ? MailColor.focus : MailColor.secondary)
                Text(name).foregroundStyle(enabled ? MailColor.ink : MailColor.secondary)
                Spacer(minLength: 6)
                #if os(macOS)
                Text(hint).font(.system(size: 12, design: .monospaced)).foregroundStyle(MailColor.secondary)
                #endif
            }
            .padding(.horizontal, 10)
            #if os(macOS)
            .frame(height: 35)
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
        // Scrolling new rows under a stationary pointer must never change Return's target.
        .background(hover == command && enabled && !active ? MailColor.secondary.opacity(0.07) : .clear,
                    in: RoundedRectangle(cornerRadius: 5))
        .onHover { inside in
            if inside { hover = command }
            else if hover == command { hover = nil }
        }
        #endif
    }

    private func advance(_ delta: Int) {
        let commands = filtered
        guard !commands.isEmpty else { return }
        for n in 1...commands.count {
            let i = (selected + n * delta + commands.count) % commands.count
            if commands[i].available(in: model) { selected = i; return }
        }
    }

    private func run(_ command: MailCommand) {
        guard command.available(in: model) else { return }
        #if os(macOS)
        model.sheet = nil
        command.run(in: model)
        #else
        model.afterSheet = command
        model.sheet = nil
        #endif
    }
}
