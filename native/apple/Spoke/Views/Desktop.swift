#if os(macOS)
import SwiftUI

/// The list and the conversation occupy the same window. Keeping the list
/// mounted while reading preserves its scroll anchor and keyboard selection.
struct DesktopMail: View {
    @Environment(Workspace.self) private var model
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
                    ConversationTable(compact: compact)
                        .opacity(reading ? 0 : 1).allowsHitTesting(!reading)
                        .accessibilityHidden(reading)
                    if reading { ReadingPane() }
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
        .onChange(of: model.selection) { if model.selection == nil { model.readerPresented = false } }
        .onChange(of: split) { model.readerPresented = false }
    }

    private func navigation(_ reading: Bool) -> some View {
        HStack(spacing: 6) {
            if reading {
                icon("Back to " + model.heading, "chevron.left") { model.readerPresented = false }
                    .keyboardShortcut(.escape, modifiers: [])
                Button(model.heading) { model.readerPresented = false }
                    .font(.system(size: 13, weight: .medium)).buttonStyle(.plain)
            } else {
                Button { sidebar.toggle() } label: {
                    HStack(spacing: 7) {
                        Text(model.heading).font(.system(size: 14, weight: .semibold))
                        Image(systemName: "chevron.down").font(.system(size: 11, weight: .semibold)).foregroundStyle(MailColor.secondary)
                        if let account = model.selectedAccount {
                            Text(account.shortName).lineLimit(1).truncationMode(.middle)
                                .foregroundStyle(MailColor.secondary).frame(maxWidth: 150, alignment: .leading)
                        } else if model.accounts.count > 1 {
                            Text("All accounts").font(.system(size: 12)).foregroundStyle(MailColor.secondary).lineLimit(1)
                        }
                    }.padding(.horizontal, 9).frame(height: 30).contentShape(Rectangle())
                }.buttonStyle(QuietButton()).help("Mailboxes").accessibilityLabel("Mailboxes, " + model.heading)
                    .popover(isPresented: $sidebar, arrowEdge: .bottom) {
                        Sidebar(isModal: true).frame(width: 232, height: 545)
                    }
            }
            if model.syncing || model.fetching {
                ProgressView().controlSize(.small).padding(.leading, 4)
            }
            Spacer(minLength: 4)
            if reading, let row = model.selectedRow {
                if let index = model.rows.firstIndex(where: { $0.id == row.id }) {
                    Text("\(index + 1) of \(model.rows.count)\(model.more ? "+" : "")")
                        .monospacedDigit().font(.system(size: 12)).foregroundStyle(MailColor.secondary)
                    icon("Previous  K", "chevron.up") { model.step(-1) }.disabled(index == 0)
                    icon("Next  J", "chevron.down") { model.step(1) }.disabled(index + 1 >= model.rows.count && !model.more)
                    separator
                }
                ReaderControls(row: row)
            } else {
                searchField
                if !model.outbox.isEmpty {
                    Button { model.sheet = .outbox } label: {
                        Label(String(model.outbox.count), systemImage: "tray.and.arrow.up")
                            .padding(.horizontal, 6).frame(height: 28)
                    }.buttonStyle(QuietButton()).help("Outbox")
                }
                icon(split ? "Hide reading pane" : "Show reading pane", split ? "rectangle" : "rectangle.split.2x1") {
                    split.toggle()
                }.keyboardShortcut("2", modifiers: [.command, .option])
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
                    HStack(spacing: 7) {
                        Image(systemName: "square.and.pencil").font(.system(size: 14, weight: .medium))
                        Text("Compose").font(.system(size: 12.5, weight: .semibold))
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
        activatingSearch = true
        searching = true
    }

    private var searchField: some View {
        HStack(spacing: 7) {
            SearchFilterIcon(onApply: activateSearch)
            // An idle text field takes first responder from the inbox at launch.
            if activatingSearch {
                TextField("Search", text: Binding(get: { model.query }, set: { model.search($0) }),
                          prompt: Text("Search").foregroundColor(MailColor.secondary))
                    .textFieldStyle(.plain).focused($searching).font(.system(size: 13))
                    .accessibilityIdentifier("mail.search")
                    .onAppear { searching = true }
                    .onSubmit { searching = false }
                    .onExitCommand { model.search(""); searching = false }
            } else {
                Button(action: activateSearch) {
                    Text(model.query.isEmpty ? "Search" : model.query)
                        .foregroundStyle(model.query.isEmpty ? MailColor.secondary : Color.primary)
                        .font(.system(size: 13)).lineLimit(1).truncationMode(.head)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("mail.search")
                    .accessibilityLabel(model.query.isEmpty ? "Search" : "Edit search, " + model.query)
            }
            if !model.query.isEmpty {
                if model.accountId != nil {
                    Button { model.sheet = .saved } label: { Image(systemName: "bookmark") }
                        .buttonStyle(.plain).accessibilityLabel("Save search")
                }
                Button { model.search(""); searching = false } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain).foregroundStyle(MailColor.secondary).accessibilityLabel("Clear search")
            } else {
                KeyCap("/")
            }
        }
        .padding(.horizontal, 8).frame(width: activatingSearch || !model.query.isEmpty ? 272 : 172, height: 24)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 7))
        .overlay { RoundedRectangle(cornerRadius: 7).stroke(searching ? MailColor.focus : .clear, lineWidth: 1).allowsHitTesting(false) }
        .contentShape(Rectangle()).onTapGesture { if !activatingSearch { activateSearch() } }
        .onChange(of: searching) { if !searching { activatingSearch = false } }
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
            if reading {
                hint("esc", "Back") { model.readerPresented = false }
                hint("R", "Reply") { MailCommand.reply.run(in: model) }
            } else {
                hint("K", "Previous") { model.step(-1) }
                hint("J", "Next") { model.step(1) }
                hint("↩", "Open") { model.readSelection() }
            }
            hint("E", "Archive") { MailCommand.archive.run(in: model) }
            hint("H", "Snooze") { MailCommand.snooze.run(in: model) }
            HStack(spacing: 16) {
                hint("⌘K", "Commands") { model.sheet = .commands }
                Button { showShortcuts = false } label: {
                    Image(systemName: "xmark").font(.system(size: 9, weight: .medium))
                        .foregroundStyle(MailColor.secondary).frame(width: 18, height: 18)
                }.buttonStyle(QuietButton()).help("Hide shortcut bar").accessibilityLabel("Hide shortcut bar")
            }.frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(.horizontal, 15).frame(height: 27)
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
