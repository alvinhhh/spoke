#if os(macOS)
import SwiftUI

struct ShortcutGuide {
    struct Row: Identifiable {
        let title: String
        let keys: [String]
        let aliases: String
        var id: String { title }

        init(_ title: String, _ keys: [String], aliases: String = "") {
            self.title = title
            self.keys = keys
            self.aliases = aliases
        }

        init(_ command: MailCommand) {
            let base = command.shortcut(readerVisible: true).components(separatedBy: " / ")
            let extra: [String]
            switch command {
            case .compose: extra = ["⌘N"]
            case .search: extra = ["⌘F"]
            case .help: extra = ["⌘K"]
            case .next: extra = ["↓"]
            case .previous: extra = ["↑"]
            case .undo: extra = ["⌘Z"]
            default: extra = []
            }
            self.init(command.spec.0, base + extra, aliases: command == .archive ? "archive" : "")
        }

        static func name(_ key: String) -> String {
            if key.hasPrefix("G ") { return "G then " + String(key.suffix(1)) }
            return key.replacingOccurrences(of: "⌘", with: "Command ")
                .replacingOccurrences(of: "⇧", with: "Shift ")
                .replacingOccurrences(of: "⌥", with: "Option ")
                .replacingOccurrences(of: "↩", with: "Return")
                .replacingOccurrences(of: "⌫", with: "Delete")
                .replacingOccurrences(of: "↓", with: "Down arrow")
                .replacingOccurrences(of: "↑", with: "Up arrow")
        }

        var spoken: String { keys.map(Self.name).joined(separator: " or ") }

        func matches(_ query: String) -> Bool {
            let words = query.lowercased().split { $0.isWhitespace || $0 == "+" }.map { word in
                switch word {
                case "cmd": "command"
                case "enter": "return"
                case "alt": "option"
                default: String(word)
                }
            }
            let action = (title + " " + aliases).lowercased()
            return keys.contains { key in
                let chord = Self.name(key).lowercased().split(separator: " ")
                let literal = key.lowercased().replacingOccurrences(of: " ", with: "")
                return words.allSatisfy { term in
                    literal == term || chord.contains(Substring(term)) || (term.count > 1 && action.contains(term))
                }
            }
        }
    }

    struct Section: Identifiable {
        let title: String
        let rows: [Row]
        var id: String { title }
    }

    static let sections: [Section] = [
        Section(title: "Inbox", rows: [MailCommand.open, .next, .previous, .search, .mark, .selectLoaded, .clearSelection, .archive, .undo, .star, .read, .snooze,
                                          .move, .trash, .followUpDone, .followUpLater].map { Row($0) }),
        Section(title: "In a conversation", rows: [Row(.reply), Row(.replyAll), Row(.forward),
                                                   Row("Back to list", ["esc"], aliases: "escape")]),
        Section(title: "Writing", rows: [Row(.compose)] + ComposerCommand.allCases.map {
            Row($0.title, [$0.shortcutText], aliases: $0 == .close ? "escape" : "")
        }),
        Section(title: "Go to", rows: [MailCommand.inbox, .done, .drafts, .outbox, .sent, .starred, .reminders, .all].map { Row($0) }),
        Section(title: "Window", rows: [
            Row(.help), Row(.settings), Row("Refresh mail", ["⌘R"]), Row(.readingPane), Row(.mailboxSidebar),
            Row(.contactSidebar), Row("All accounts", ["⌘0"]), Row("Switch account", ["⌘1–9"])
        ])
    ]

    static func results(for query: String) -> [Section] {
        if query.isEmpty { return sections }
        return sections.compactMap { section in
            let rows = section.rows.filter { $0.matches(query) }
            return rows.isEmpty ? nil : Section(title: section.title, rows: rows)
        }
    }
}

struct ShortcutSettings: View {
    @State private var query = ""
    @FocusState private var searching: Bool

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(MailColor.muted)
                TextField("Find a shortcut", text: $query)
                    .textFieldStyle(.plain)
                    .focused($searching)
                    .accessibilityIdentifier("settings.shortcutFilter")
                if !query.isEmpty {
                    Button {
                        query = ""
                        searching = true
                    } label: {
                        Image(systemName: "xmark.circle.fill").frame(width: 22, height: 22)
                    }
                    .buttonStyle(QuietButton()).foregroundStyle(MailColor.secondary).accessibilityLabel("Clear search")
                }
            }
            .padding(.horizontal, 10).frame(height: 34)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(searching ? MailColor.accent : MailColor.line)
                    .allowsHitTesting(false)
            }
            .contentShape(Rectangle())
            .onTapGesture { searching = true }
            .onAppear { searching = true }
            .padding(.horizontal, 24).padding(.vertical, 16)
            let results = ShortcutGuide.results(for: query)
            if results.isEmpty {
                Text("No matching shortcuts").foregroundStyle(MailColor.secondary).padding(.top, 30)
                Spacer()
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) {
                        ForEach(results) { group in
                            VStack(alignment: .leading, spacing: 0) {
                                Text(group.title).font(.headline).accessibilityAddTraits(.isHeader)
                                    .padding(.bottom, 7)
                                ForEach(group.rows) { row in
                                    ShortcutLine(row: row)
                                }
                            }
                        }
                    }.padding(.horizontal, 24).padding(.bottom, 20)
                }.id(query)
            }
        }.foregroundStyle(MailColor.ink)
    }
}

private struct ShortcutLine: View {
    let row: ShortcutGuide.Row
    @State private var hovered = false

    var body: some View {
        HStack(spacing: 6) {
            Text(row.title)
            Spacer(minLength: 8)
            ForEach(row.keys, id: \.self) { key in
                if key != row.keys.first {
                    Text("or").font(.caption).foregroundStyle(MailColor.muted)
                }
                CommandKey(key)
            }
        }
        .frame(minHeight: 31)
        .contentShape(Rectangle())
        .background {
            RoundedRectangle(cornerRadius: 6)
                .fill(hovered ? MailColor.inboxHover : .clear)
                .padding(.horizontal, -8)
        }
        .onHover { hovered = $0 }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(row.title))
        .accessibilityValue(Text(verbatim: row.spoken))
    }
}
#endif
