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
            let aliases: String
            switch command {
            case .archive: aliases = "archive mark as done finish file"
            case .snooze: aliases = "postpone defer hide until later remind me"
            case .reply, .replyAll: aliases = "respond answer"
            case .compose: aliases = "new message write email"
            case .trash: aliases = "delete bin"
            case .settings: aliases = "preferences"
            case .readingPane: aliases = "split view preview layout"
            case .reminders: aliases = "reminders follow ups"
            case .clearSelection: aliases = "deselect all"
            default: aliases = ""
            }
            self.init(command.spec.0, base + extra, aliases: aliases)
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
                .replacingOccurrences(of: "+", with: "Plus")
                .replacingOccurrences(of: "-", with: "Minus")
                .replacingOccurrences(of: "\\", with: "Backslash")
                .replacingOccurrences(of: "[", with: "Left bracket")
                .replacingOccurrences(of: "]", with: "Right bracket")
        }

        var spoken: String { keys.map(Self.name).joined(separator: " or ") }

        func matches(_ words: [String]) -> Bool {
            let action = (title + " " + aliases).lowercased()
                .replacingOccurrences(of: "&", with: "and")
                .split { !$0.isLetter && !$0.isNumber }
            // All key names must belong to one binding, even when an action has alternatives.
            return keys.contains { key in
                let chord = Self.name(key).lowercased().split(separator: " ")
                let literal = key.lowercased().replacingOccurrences(of: " ", with: "")
                return words.allSatisfy { term in
                    literal == term || chord.contains(Substring(term))
                        || (term.count > 1 && action.contains { $0.hasPrefix(term) })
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
            if $0 == .suggest { return Row($0.title, ["⌘J", $0.shortcutText], aliases: "writing tools ai") }
            return Row($0.title, [$0.shortcutText], aliases: $0 == .close ? "escape" : "")
        } + [Row("Show Cc and Bcc", ["⌥⌘B"])]),
        Section(title: "Message formatting", rows: [
            Row("Undo typing", ["⌘Z"]), Row("Redo typing", ["⇧⌘Z"])
        ] + BodyFormatting.Shortcut.all.map {
            Row($0.title, [$0.keys], aliases: "formatting " + $0.aliases)
        }),
        Section(title: "Go to", rows: [MailCommand.inbox, .done, .drafts, .outbox, .sent, .starred, .reminders, .all].map { Row($0) }),
        Section(title: "Window", rows: [
            Row(.help), Row(.settings), Row("Refresh mail", ["⌘R"]), Row(.readingPane), Row(.mailboxSidebar),
            Row(.contactSidebar), Row("All accounts", ["⌘0"]), Row("Switch account", ["⌘1–9"])
        ])
    ]

    static func results(for query: String) -> [Section] {
        let terms = query.lowercased().split(whereSeparator: \.isWhitespace).flatMap { token -> [Substring] in
            // A trailing plus or minus in a printed shortcut is the key, not a separator.
            if token.hasSuffix("⌘+") || token.hasSuffix("⌘-") { return [token] }
            return token.split { $0 == "+" || $0 == "-" || $0 == "‑" }
        }
        let filler: Set<Substring> = ["press", "to", "with", "for", "key", "keyboard", "shortcut", "hotkey"]
        let words = terms.filter { !filler.contains($0) }.map { word in
            switch word {
            case "cmd", "⌘": "command"
            case "enter", "↩": "return"
            case "alt", "opt", "⌥": "option"
            case "⇧": "shift"
            case "escape": "esc"
            case "backspace": "delete"
            case "&": "and"
            default: String(word)
            }
        }
        if words.isEmpty { return query.allSatisfy(\.isWhitespace) ? sections : [] }
        return sections.compactMap { section in
            let rows = section.rows.filter { $0.matches(words) }
            return rows.isEmpty ? nil : Section(title: section.title, rows: rows)
        }
    }
}

struct ShortcutSettings: View {
    let sections: [ShortcutGuide.Section]

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            ForEach(sections) { group in
                VStack(alignment: .leading, spacing: 0) {
                    Text(group.title).font(.headline).accessibilityAddTraits(.isHeader)
                        .padding(.bottom, 7)
                    ForEach(group.rows) { row in
                        ShortcutLine(row: row)
                    }
                }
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
