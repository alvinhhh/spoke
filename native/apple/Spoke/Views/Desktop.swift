#if os(macOS)
import SwiftUI

/// Both menus use the visible account order. Install the key equivalents
/// only in the menu bar so a keystroke cannot reach two SwiftUI controls.
struct AccountChoices: View {
    let model: Workspace
    var shortcuts = false
    var body: some View {
        choice("All accounts", id: nil, digit: 0)
        Divider()
        ForEach(Array(model.accounts.enumerated()), id: \.element.id) { offset, account in
            choice(account.shortName, id: account.id, digit: offset + 1)
        }
    }

    private func choice(_ name: String, id: String?, digit: Int) -> some View {
        let key = shortcuts && digit < 10 ? KeyboardShortcut(KeyEquivalent(Character(String(digit)))) : nil
        return Toggle(isOn: Binding(get: { model.accountId == id },
                                    set: { if $0 { model.chooseAccount(id) } })) {
            Text(verbatim: name)
        }
        .keyboardShortcut(key)
        .disabled(!model.canChooseAccount)
    }
}

/// The list and the conversation occupy the same window. Keeping the list
/// mounted while reading preserves its scroll anchor and keyboard selection.
struct DesktopMail: View {
    @Environment(Workspace.self) private var model
    @Environment(\.locale) private var locale
    @AppStorage("readerBesideList") private var split = false
    @AppStorage("showMailShortcuts") private var showShortcuts = true
    @AppStorage("compactList") private var compact = false
    @State private var sidebar = false
    @FocusState private var searching: Bool
    @State private var activatingSearch = false

    var body: some View {
        let reading = !split && model.readerPresented && model.selectedRow != nil
        VStack(spacing: 0) {
            navigation(reading)
            Rectangle().fill(MailColor.line).frame(height: 0.5)
            if split {
                HSplitView {
                    MailList().frame(minWidth: 315, idealWidth: 368, maxWidth: 430)
                    ReadingPane().frame(minWidth: 457, maxWidth: .infinity, maxHeight: .infinity)
                }
            } else {
                ZStack {
                    DesktopInbox(model: model, compact: compact, covered: reading || model.editor?.replyThread != nil)
                        .allowsHitTesting(!reading)
                        .accessibilityHidden(reading)
                    if reading {
                        GeometryReader { space in
                            ReadingPane()
                                .environment(\.inboxColumns, InboxColumns(width: space.size.width, locale: locale,
                                                              unified: model.accountId == nil ? model.accounts : []))
                        }
                    }
                }
            }
            if showShortcuts && model.marked.isEmpty && !model.selecting {
                shortcuts(reading)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MailColor.paper)
        .background(KeyMonitor(model: model))
        .ignoresSafeArea(.container, edges: .top)
        .onChange(of: model.searchFocus) {
            if model.searchFocus {
                model.readerPresented = false
                activateSearch()
                model.searchFocus = false
            }
        }
        .onChange(of: model.accountId) {
            searching = false
            activatingSearch = false
            sidebar = false
        }
        .onChange(of: model.selection) { if model.selection == nil { model.readerPresented = false } }
        .onChange(of: split, initial: true) { old, value in
            model.showsSplitReader = value
            if old != value { model.readerPresented = false }
        }
    }

    private func navigation(_ reading: Bool) -> some View {
        HStack(spacing: 6) {
            if reading {
                Button { model.readerPresented = false } label: {
                    HStack(spacing: 7) {
                        Image(systemName: "chevron.left").font(.system(size: 11, weight: .semibold))
                        Text(model.heading).font(.system(size: 13, weight: .medium))
                    }.padding(.horizontal, 8).frame(height: 28).contentShape(Rectangle())
                }
                .buttonStyle(QuietButton()).accessibilityLabel("Back to " + model.heading)
                .keyboardShortcut(model.editor == nil ? KeyboardShortcut(.escape, modifiers: []) : nil)
                .help("Back  Esc")
            } else {
                Button { sidebar.toggle() } label: {
                    HStack(spacing: 7) {
                        Text(model.heading).font(.system(size: 14, weight: .semibold))
                        Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(MailColor.secondary)
                    }.padding(.horizontal, 9).frame(height: 30).contentShape(Rectangle())
                }.buttonStyle(QuietButton()).help("Mailboxes  ⇧⌘M").accessibilityLabel("Mailboxes, " + model.heading)
                    .keyboardShortcut("m", modifiers: [.command, .shift])
                    .popover(isPresented: $sidebar, arrowEdge: .bottom) {
                        Sidebar(isModal: true, includesAccounts: false).frame(width: 240, height: 422)
                    }
                if model.accounts.count > 1 || model.selectedAccount != nil {
                    Menu {
                        AccountChoices(model: model)
                    } label: {
                        HStack(spacing: 5) {
                            Text(verbatim: model.searchScope).lineLimit(1).truncationMode(.middle)
                                .frame(maxWidth: 146, alignment: .leading)
                            Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
                        }
                        .font(.system(size: 12, weight: .medium)).foregroundStyle(MailColor.secondary)
                        .frame(height: 28).padding(.horizontal, 5).contentShape(Rectangle())
                    }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize(horizontal: true, vertical: false)
                    .disabled(!model.canChooseAccount)
                    .accessibilityIdentifier("mail.scope")
                    .accessibilityLabel("Switch account").accessibilityValue(model.searchScope)
                    .help("Switch account  ⌘0–9")
                }
            }
            InboxActivity().padding(.leading, 4)
            Spacer(minLength: 4)
            if reading, let row = model.selectedRow {
                if let index = model.rows.firstIndex(where: { $0.id == row.id }) {
                    Text("\(index + 1) of \(model.rows.count)\(model.more ? "+" : "")")
                        .monospacedDigit().font(.system(size: 12)).foregroundStyle(MailColor.secondary)
                    icon("Previous  K", "chevron.up") { model.step(-1) }.disabled(index == 0)
                    icon("Next  J", "chevron.down") { model.step(1) }.disabled(index + 1 >= model.rows.count && !model.more)
                    separator
                }
                ReaderControls(row: row, includesFiling: !showShortcuts || model.selecting || !model.marked.isEmpty)
            } else {
                searchField
                if !model.outbox.isEmpty {
                    Button { model.sheet = .outbox } label: {
                        Label(String(model.outbox.count), systemImage: "tray.and.arrow.up")
                            .padding(.horizontal, 6).frame(height: 28)
                    }.buttonStyle(QuietButton()).help("Outbox")
                }
                Menu {
                    Button("Select conversations") { model.selecting = true }
                    Button("Refresh") { model.reload(); model.refresh() }
                    Button("Commands") { model.sheet = .commands }
                    Divider()
                    Toggle("Compact rows", isOn: $compact)
                    Toggle("Reading pane", isOn: $split)
                    Toggle("Shortcut bar", isOn: $showShortcuts)
                    Divider()
                    Button("Settings…") { model.sheet = .options }
                } label: { Image(systemName: "ellipsis").frame(width: 26, height: 28) }
                    .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize().tint(MailColor.secondary)
                    .accessibilityLabel("View options")
                separator
                Button { model.compose() } label: {
                    HStack(spacing: 5) {
                        KeyCap("C")
                        Text("Compose").font(.system(size: 13, weight: .medium))
                    }.frame(height: 30).padding(.horizontal, 8).contentShape(Rectangle())
                }.buttonStyle(QuietButton()).help("New message  C").accessibilityIdentifier("compose")
            }
        }
        .padding(.leading, 78).padding(.trailing, 12)
        .frame(height: 34).background(MailColor.paper)
    }

    private var separator: some View {
        Rectangle().fill(MailColor.line).frame(width: 1, height: 16).padding(.horizontal, 4)
    }

    private func activateSearch() {
        model.readerPresented = false
        if activatingSearch { searching = true }
        else { activatingSearch = true }
    }

    private var searchField: some View {
        HStack(spacing: 7) {
            if activatingSearch || !model.query.isEmpty {
                SearchFilterIcon(onApply: activateSearch)
            }
            // An idle text field takes first responder from the inbox at launch.
            if activatingSearch {
                TextField("Search", text: Binding(get: { model.query }, set: { model.search($0) }),
                          prompt: Text("Search").foregroundColor(MailColor.secondary))
                    .textFieldStyle(.plain).focused($searching).font(.system(size: 13))
                    .accessibilityIdentifier("mail.search")
                    // The mouse-up on the replaced button can otherwise
                    // reclaim first responder after the field appears.
                    .task {
                        await Task.yield()
                        guard !Task.isCancelled, activatingSearch else { return }
                        searching = true
                    }
                    .onSubmit { searching = false }
                    .onExitCommand { model.search(""); searching = false }
            } else {
                Button { MailCommand.search.run(in: model) } label: {
                    HStack(spacing: 5) {
                        if model.query.isEmpty { KeyCap("/") }
                        Text(model.query.isEmpty ? "Search" : model.query)
                            .foregroundStyle(model.query.isEmpty ? MailColor.secondary : Color.primary)
                            .font(.system(size: 13)).lineLimit(1).truncationMode(.head)
                    }
                    .frame(maxWidth: .infinity, minHeight: 26, alignment: .leading)
                    .contentShape(Rectangle())
                }.buttonStyle(QuietButton()).accessibilityIdentifier("mail.search")
                    .accessibilityLabel(model.query.isEmpty ? "Search" : "Edit search, " + model.query)
            }
            if !model.query.isEmpty {
                if model.accountId != nil {
                    Button { model.sheet = .saved } label: { Image(systemName: "bookmark") }
                        .buttonStyle(.plain).accessibilityLabel("Save search")
                }
                Button { model.search(""); searching = false } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).foregroundStyle(MailColor.secondary).accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 8).frame(width: activatingSearch || !model.query.isEmpty ? 272 : 74, height: 26)
        .background(activatingSearch || !model.query.isEmpty ? MailColor.field : .clear, in: RoundedRectangle(cornerRadius: 6))
        .overlay { RoundedRectangle(cornerRadius: 7).stroke(searching ? MailColor.focus : .clear, lineWidth: 1).allowsHitTesting(false) }
        .contentShape(Rectangle()).onTapGesture {
            if !activatingSearch { MailCommand.search.run(in: model) }
        }
        .onChange(of: searching) {
            model.editingSearch = searching
            if !searching { activatingSearch = false }
        }
        .onDisappear { model.editingSearch = false }
    }

    private func icon(_ name: String, _ symbol: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            Image(systemName: symbol).font(.system(size: 14, weight: .regular))
                .foregroundStyle(MailColor.secondary).frame(width: 28, height: 28).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(name).help(name)
    }

    private func shortcuts(_ reading: Bool) -> some View {
        HStack(spacing: 16) {
            Text("Sample inbox").font(.system(size: 11)).foregroundStyle(MailColor.secondary)
                .opacity(model.isSample ? 1 : 0).accessibilityHidden(!model.isSample)
                .frame(maxWidth: .infinity, alignment: .leading)
            if searching {
                hint("↩", "Results") { searching = false }
                hint("Esc", "Close search") { model.search(""); searching = false }
            } else if model.rows.isEmpty && !model.query.isEmpty {
                hint("/", "Edit search") { activateSearch() }
                hint("Esc", "Close search") { model.search("") }
            } else {
                if reading {
                    Group {
                        hint("R", MailCommand.reply.label(in: model)) { MailCommand.reply.run(in: model) }.accessibilityIdentifier("reply")
                        hint("⇧R", MailCommand.replyAll.label(in: model)) { MailCommand.replyAll.run(in: model) }.accessibilityIdentifier("replyAll")
                        hint("F", MailCommand.forward.label(in: model)) { MailCommand.forward.run(in: model) }.accessibilityIdentifier("forward")
                    }
                    .disabled(model.working || !MailCommand.reply.available(in: model))
                } else {
                    ViewThatFits(in: .horizontal) {
                        if !model.query.isEmpty {
                            HStack(spacing: 16) {
                                hint("J", "Next result") { model.step(1) }
                                hint("K", "Previous result") { model.step(-1) }
                            }.fixedSize()
                        }
                        HStack(spacing: 16) {
                            hint("J", "Next") { model.step(1) }
                            hint("K", "Previous") { model.step(-1) }
                        }
                    }
                    if !split {
                        hint("↩", "Open") { model.readSelection() }
                        if model.marked.isEmpty && model.selection != nil {
                            hint("R", MailCommand.reply.label(in: model)) { MailCommand.reply.run(in: model) }
                                .disabled(model.working || !MailCommand.reply.available(in: model))
                        }
                    }
                }
                hint("E", "Archive") { MailCommand.archive.run(in: model) }
                hint("H", "Snooze") { MailCommand.snooze.run(in: model) }
                hint("Z", "Undo") { MailCommand.undo.run(in: model) }
                    .disabled(!model.canUndo)
                if !reading && !model.query.isEmpty {
                    hint("Esc", "Close search") { model.search("") }
                }
            }
            HStack(spacing: 16) {
                hint("⌘K", "Commands") { model.sheet = .commands }
                Button { showShortcuts = false } label: {
                    Image(systemName: "xmark").font(.system(size: 9, weight: .medium))
                        .foregroundStyle(MailColor.secondary).frame(width: 18, height: 18)
                }.buttonStyle(QuietButton()).help("Hide shortcut bar").accessibilityLabel("Hide shortcut bar")
            }.frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(.horizontal, 15).frame(height: 28)
        .overlay(alignment: .top) { Rectangle().fill(MailColor.line).frame(height: 0.5) }
    }

    private func hint(_ key: String, _ name: String, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                KeyCap(key)
                Text(name).font(.system(size: 11)).foregroundStyle(MailColor.secondary)
            }.padding(.horizontal, 2).frame(height: 23).contentShape(Rectangle())
        }.buttonStyle(QuietButton()).accessibilityLabel(name)
    }
}

/// SwiftUI opacity leaves the scroll view's buttons in the native accessibility tree.
/// Hide the host as a unit, keeping the same scroll view and row views for Back.
struct DesktopInbox: NSViewRepresentable {
    let model: Workspace
    let compact: Bool
    let covered: Bool
    @Environment(\.locale) private var locale

    struct Content: View {
        let model: Workspace
        let compact: Bool
        let locale: Locale

        var body: some View {
            ConversationTable(compact: compact).environment(model).environment(\.locale, locale)
        }
    }

    func makeNSView(context: Context) -> NSHostingView<Content> {
        let host = NSHostingView(rootView: Content(model: model, compact: compact, locale: locale))
        host.sizingOptions = []
        return host
    }

    func updateNSView(_ host: NSHostingView<Content>, context: Context) {
        let current = host.rootView
        if current.model !== model || current.compact != compact || current.locale != locale {
            host.rootView = Content(model: model, compact: compact, locale: locale)
        }
        guard host.isHidden != covered else { return }
        if covered, let focus = host.window?.firstResponder as? NSView, focus === host || focus.isDescendant(of: host) {
            host.window?.makeFirstResponder(nil)
        }
        host.isHidden = covered
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView: NSHostingView<Content>, context: Context) -> CGSize? {
        proposal.replacingUnspecifiedDimensions()
    }
}

private struct KeyCap: View {
    let key: String
    init(_ key: String) { self.key = key }

    var body: some View {
        Text(key).font(.system(size: 11, weight: .medium, design: .monospaced))
            .foregroundStyle(MailColor.read).accessibilityHidden(true)
    }
}

struct QuietButton: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed)
    }
    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed: Bool
        @State private var hovered = false
        var body: some View {
            label.background(Color.primary.opacity(pressed ? 0.11 : hovered ? 0.055 : 0), in: RoundedRectangle(cornerRadius: 5))
                .onHover { hovered = $0 }
        }
    }
}
#endif
