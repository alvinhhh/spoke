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
            let star = !(model.selectedRow?.starred ?? false)
            model.perform(.star(star), label: star ? "Starred" : "Star removed")
        case .read:
            let read = model.selectedRow?.unread ?? true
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
    @FocusState private var focused: Bool
    private var filtered: [MailCommand] {
        MailCommand.allCases.filter { search.isEmpty || $0.spec.0.localizedCaseInsensitiveContains(search) }
    }
    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "command").foregroundStyle(.secondary)
                TextField("Find a command", text: $search).textFieldStyle(.plain).focused($focused).font(.title3)
                    .onSubmit { if filtered.indices.contains(selected) { run(filtered[selected]) } }
                    #if os(macOS)
                    .onMoveCommand { direction in
                        if direction == .down { advance(1) }
                        if direction == .up { advance(-1) }
                    }
                    #else
                    .autocorrectionDisabled().textInputAutocapitalization(.never)
                    #endif
                Button("Close") { model.sheet = nil }.buttonStyle(.plain).foregroundStyle(.secondary)
            }.padding(17)
            Divider()
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 3) {
                        ForEach(Array(filtered.enumerated()), id: \.element.id) { index, command in
                            let (name, icon, hint) = command.spec
                            Button { run(command) } label: {
                                HStack {
                                    Image(systemName: icon).frame(width: 26)
                                    Text(name)
                                    Spacer()
                                    #if os(macOS)
                                    Text(hint).monospaced().foregroundStyle(.secondary)
                                    #endif
                                }.padding(10).contentShape(Rectangle())
                                    .background(index == selected ? ComposerStyle.accent.opacity(0.13) : .clear, in: RoundedRectangle(cornerRadius: 8))
                            }.buttonStyle(.plain).disabled(!command.available(in: model)).id(index)
                        }
                        if filtered.isEmpty { Text("No matching commands").foregroundStyle(.secondary).padding() }
                    }.padding(9)
                }.onChange(of: selected) { scroll.scrollTo(selected) }
            }
        }
        .onAppear { focused = true }
        .onChange(of: search) { selected = filtered.firstIndex { $0.available(in: model) } ?? 0 }
        #if os(macOS)
        .onExitCommand { model.sheet = nil }
        .frame(width: 460, height: 460)
        #endif
    }

    private func advance(_ delta: Int) {
        guard !filtered.isEmpty else { return }
        for n in 1...filtered.count {
            let i = (selected + n * delta + filtered.count) % filtered.count
            if filtered[i].available(in: model) { selected = i; return }
        }
    }
    private func run(_ command: MailCommand) {
        guard command.available(in: model) else { return }
        if command == .help { search = ""; selected = 0; return }
        model.afterSheet = command
        model.sheet = nil
    }
}
