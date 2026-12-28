import SwiftUI

/// The search field stays the source of truth, including pasted and saved searches.
struct MailSearchFlags {
    enum Flag: String, CaseIterable {
        case unread = "is:unread"
        case starred = "is:starred"
        case files = "has:attachment"

        var title: String {
            switch self {
            case .unread: "Unread"
            case .starred: "Starred"
            case .files: "Attachments"
            }
        }

        var symbol: String {
            switch self {
            case .unread: "envelope.badge"
            case .starred: "star"
            case .files: "paperclip"
            }
        }

        fileprivate init?(token: Substring) {
            // The index strips quotes, folds the operator name and preserves value case.
            let word = token.replacingOccurrences(of: "\"", with: "")
            guard let colon = word.firstIndex(of: ":") else { return nil }
            let key = word[..<colon].lowercased() + word[colon...]
            self.init(rawValue: key == "has:attachments" ? "has:attachment" : key)
        }
    }

    let text: String
    private var tokens: [(raw: Substring, flag: Flag?)] = []

    init(_ text: String) {
        self.text = text
        var quoted = false
        for raw in text.unicodeScalars.split(whereSeparator: { scalar in
            if scalar == "\"" { quoted.toggle() }
            return !quoted && scalar.properties.isWhitespace
        }) {
            let word = text[raw.startIndex..<raw.endIndex]
            tokens.append((word, Flag(token: word)))
        }
    }

    func contains(_ flag: Flag) -> Bool {
        tokens.contains { $0.flag == flag }
    }

    var removingFlags: String? {
        guard tokens.contains(where: { $0.flag != nil }) else { return nil }
        return removing { _ in true }
    }

    // Keep spacing, tabs and unfinished phrases in the rest of the field.
    private func removing(_ matches: (Flag) -> Bool) -> String {
        var result = ""
        var start = text.startIndex
        for token in tokens {
            guard let flag = token.flag, matches(flag) else { continue }
            result += text[start..<token.raw.startIndex]
            start = token.raw.endIndex
            if start < text.endIndex { start = text.unicodeScalars.index(after: start) }
        }
        if text[start...].allSatisfy(\.isWhitespace) {
            while result.last?.isWhitespace == true { result.removeLast() }
            return result
        }
        return result + text[start...]
    }

    func toggling(_ flag: Flag) -> String? {
        if contains(flag) {
            return removing { $0 == flag }
        }
        // Prepend so an unfinished quote can't swallow the filter. Leave a
        // separator for the next keystroke when starting from an empty field.
        let next = flag.rawValue + " " + text
        return next.utf8.count <= 2048 ? next : nil
    }
}

/// Only visible while editing. Searching never requires enabling suggestions.
struct SearchRefinements: View {
    @Environment(Workspace.self) private var model
    var onApply: () -> Void

    var body: some View {
        let flags = MailSearchFlags(model.query)
        #if os(iOS)
        ScrollView(.horizontal, showsIndicators: false) {
            options(flags, style: .labels).padding(.horizontal, MobileInboxMetrics.margin)
        }
        .fixedSize(horizontal: false, vertical: true)
        #else
        ViewThatFits(in: .horizontal) {
            options(flags, style: .full)
            options(flags, style: .labels)
            options(flags, style: .icons)
        }
        .padding(.bottom, 9)
        #endif
    }

    private enum Style { case full, labels, icons }

    private func options(_ flags: MailSearchFlags, style: Style) -> some View {
        HStack(spacing: 6) {
            ForEach(MailSearchFlags.Flag.allCases, id: \.self) { flag in
                let selected = flags.contains(flag)
                let updated = flags.toggling(flag)
                Button {
                    guard let updated, model.query == flags.text else { return }
                    model.search(updated)
                    onApply()
                } label: {
                    HStack(spacing: 4) {
                        if style == .icons {
                            Image(systemName: flag.symbol)
                            if selected { Image(systemName: "checkmark").font(.caption2) }
                        } else if style == .full {
                            Image(systemName: selected ? "checkmark" : flag.symbol)
                        } else if selected {
                            Image(systemName: "checkmark")
                        }
                        if style != .icons {
                            Text(flag.title)
                        }
                    }
                    .fixedSize()
                    .foregroundStyle(selected ? MailColor.accent : MailColor.read)
                    #if os(iOS)
                    .font(.subheadline.weight(.medium))
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    #else
                    .font(.system(size: 12, weight: .medium))
                    .padding(.horizontal, 9).frame(minWidth: 30, minHeight: 26)
                    #endif
                    .background(selected ? MailColor.wash : MailColor.field, in: Capsule())
                    #if os(iOS)
                    .frame(minHeight: 44)
                    #endif
                    .contentShape(Rectangle())
                }
                #if os(macOS)
                .buttonStyle(QuietButton())
                .desktopIdentifier("mail.search." + flag.rawValue)
                .help(updated == nil ? "Shorten the search to add a filter" : flag.title)
                #else
                .buttonStyle(.plain)
                .accessibilityIdentifier("mail.search." + flag.rawValue)
                .hoverEffect(.highlight)
                #endif
                .accessibilityLabel(flag.title)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .disabled(updated == nil)
            }
        }
    }
}
