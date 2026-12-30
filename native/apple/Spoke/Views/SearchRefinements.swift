import SwiftUI

/// The search field stays the source of truth, including pasted and saved searches.
struct MailSearchFlags {
    enum Flag: String, CaseIterable {
        case related = "is:related"
        case unread = "is:unread"
        case starred = "is:starred"
        case files = "has:attachment"

        var title: String {
            switch self {
            case .related: "Related"
            case .unread: "Unread"
            case .starred: "Starred"
            case .files: "Attachments"
            }
        }

        var symbol: String {
            switch self {
            case .related: "sparkle.magnifyingglass"
            case .unread: "envelope.badge"
            case .starred: "star"
            case .files: "paperclip"
            }
        }
    }

    let text: String
    private struct Token {
        let raw: Substring
        var flag: Flag?
        var sender: String?

        init(_ raw: Substring) {
            self.raw = raw
            if raw.lowercased() == Flag.related.rawValue {
                flag = .related
                return
            }
            // The index strips quotes, folds the operator name and preserves value case.
            let word = raw.replacingOccurrences(of: "\"", with: "")
            guard let colon = word.firstIndex(of: ":") else { return }
            let field = word[..<colon].lowercased()
            let key = field + word[colon...]
            guard key.lowercased() != Flag.related.rawValue else { return }
            flag = Flag(rawValue: key == "has:attachments" ? "has:attachment" : key)
            if field == "from" || field == "sender" {
                sender = String(word[word.index(after: colon)...])
            }
        }
    }
    private var tokens = [Token]()

    init(_ text: String) {
        self.text = text
        var quoted = false
        for raw in text.unicodeScalars.split(whereSeparator: { scalar in
            if scalar == "\"" { quoted.toggle() }
            return !quoted && scalar.properties.isWhitespace
        }) {
            let word = text[raw.startIndex..<raw.endIndex]
            tokens.append(Token(word))
        }
    }

    func contains(_ flag: Flag) -> Bool {
        tokens.contains { $0.flag == flag }
    }

    var removingFlags: String? {
        guard tokens.contains(where: { $0.flag != nil }) else { return nil }
        return removing { $0.flag != nil }
    }

    // Keep spacing, tabs and unfinished phrases in the rest of the field.
    private func removing(_ matches: (Token) -> Bool) -> String {
        var result = ""
        var start = text.startIndex
        for token in tokens {
            guard matches(token) else { continue }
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

    private var senderToken: Token? { tokens.first { $0.sender != nil } }
    var sender: String? { senderToken?.sender }

    static func senderIssue(_ value: String) -> String? {
        if value.unicodeScalars.contains(where: { $0 == "\"" || $0.properties.generalCategory == .control }) {
            return "Use a single line without quotes"
        }
        return value.contains(where: { $0.isLetter || $0.isNumber }) ? nil : "Enter a name or email"
    }

    // Multiple sender clauses are conjunctive. Change just the one displayed.
    func withSender(_ name: String) -> String? {
        let value = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let token = senderToken
        if value.isEmpty {
            guard let token else { return nil }
            return removing { $0.raw.startIndex == token.raw.startIndex }
        }
        guard Self.senderIssue(value) == nil else { return nil }
        let quoted = value.unicodeScalars.contains { $0.properties.isWhitespace }
        let clause = "from:" + (quoted ? "\"\(value)\"" : value)
        let next: String
        if let raw = token?.raw {
            next = text.replacingCharacters(in: raw.startIndex..<raw.endIndex, with: clause)
        } else {
            next = clause + " " + text
        }
        return next.utf8.count <= 2048 ? next : nil
    }

    func toggling(_ flag: Flag) -> String? {
        if contains(flag) {
            return removing { $0.flag == flag }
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
    @Binding var editingSender: Bool
    var onApply: () -> Void
    #if os(macOS)
    var onLeave: () -> Void
    #endif

    var body: some View {
        let flags = MailSearchFlags(model.query)
        Group {
            if editingSender {
                let account = model.accountId
                SenderField(query: flags, close: { returning in
                    guard editingSender else { return }
                    editingSender = false
                    #if os(macOS)
                    if !returning { onLeave() }
                    #endif
                }) { result in
                    guard model.query == flags.text, model.accountId == account else { return }
                    if let result { model.search(result) }
                    onApply()
                    editingSender = false
                }
            } else {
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
                #endif
            }
        }
        #if os(macOS)
        .padding(.bottom, 9)
        #endif
        .onChange(of: model.accountId) { editingSender = false }
        .onChange(of: model.query) { editingSender = false }
    }

    private enum Style { case full, labels, icons }

    private func options(_ flags: MailSearchFlags, style: Style) -> some View {
        HStack(spacing: 6) {
            chip("From", "person", id: "from", style: style, selected: flags.sender != nil) {
                editingSender = true
            }
            ForEach(MailSearchFlags.Flag.allCases, id: \.self) { flag in
                let updated = flags.toggling(flag)
                chip(flag.title, flag.symbol, id: flag.rawValue, style: style,
                     selected: flags.contains(flag), enabled: updated != nil) {
                    guard let updated, model.query == flags.text else { return }
                    model.search(updated)
                    onApply()
                }
            }
        }
    }

    private func chip(_ title: String, _ symbol: String, id: String, style: Style, selected: Bool,
                      enabled: Bool = true, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 4) {
                if style == .icons {
                    Image(systemName: symbol)
                    if selected { Image(systemName: "checkmark").font(.caption2) }
                } else {
                    if selected || style == .full { Image(systemName: selected ? "checkmark" : symbol) }
                    Text(title)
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
        .desktopIdentifier("mail.search." + id)
        .help(enabled ? (id == MailSearchFlags.Flag.related.rawValue
            ? "Include similar wording from mail on this device" : title) : "Shorten the search to add a filter")
        #else
        .buttonStyle(.plain)
        .accessibilityIdentifier("mail.search." + id)
        .hoverEffect(.highlight)
        #endif
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? .isSelected : [])
        .disabled(!enabled)
    }
}

private struct SenderField: View {
    let query: MailSearchFlags
    let close: (Bool) -> Void
    let finish: (String?) -> Void
    @State private var value: String
    #if os(iOS)
    @FocusState private var focused: Bool
    #endif

    init(query: MailSearchFlags, close: @escaping (Bool) -> Void, finish: @escaping (String?) -> Void) {
        self.query = query
        self.close = close
        self.finish = finish
        _value = State(initialValue: query.sender ?? "")
    }

    private func submit() {
        let name = value.trimmingCharacters(in: .whitespacesAndNewlines)
        if value == query.sender || (name.isEmpty && query.sender == nil) { finish(nil) }
        else if let updated = query.withSender(name) {
            finish(updated)
        }
    }

    var body: some View {
        let input = value.trimmingCharacters(in: .whitespacesAndNewlines)
        let unchanged = value == query.sender
        let remove = query.sender != nil && (input.isEmpty || unchanged)
        let updated = query.withSender(remove ? "" : input)
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text("From").foregroundStyle(MailColor.secondary)
                    .fixedSize().accessibilityHidden(true)
                #if os(macOS)
                DesktopSearchInput(search: $value, submit: submit, close: { finish(nil) }, onBlur: close,
                                   purpose: .sender)
                    .frame(minHeight: 24)
                #else
                TextField("Name or email", text: $value)
                    .accessibilityLabel("From").accessibilityIdentifier("mail.search.sender")
                    .textFieldStyle(.plain).focused($focused)
                    .onSubmit(submit)
                    .autocorrectionDisabled().textInputAutocapitalization(.never).submitLabel(.search)
                #endif
                Button { finish(nil) } label: {
                    Image(systemName: "xmark").frame(minWidth: 26, minHeight: 26).touchTarget()
                }
                .foregroundStyle(MailColor.secondary).accessibilityLabel("Cancel sender filter")
                .help("Cancel sender filter")
                Button { if let updated { finish(updated) } } label: {
                    if remove {
                        Text("Remove").font(.callout.weight(.medium))
                            .fixedSize().frame(minHeight: 26).padding(.horizontal, 4).touchTarget()
                    } else {
                        Image(systemName: "checkmark.circle.fill").font(.title3)
                            .frame(minWidth: 26, minHeight: 26).touchTarget()
                    }
                }
                .foregroundStyle(MailColor.accent).disabled(updated == nil)
                .accessibilityLabel(remove ? "Remove sender filter" : "Apply sender filter")
                .help(remove ? "Remove sender filter" : "Apply sender filter")
                #if os(macOS)
                .desktopIdentifier("mail.search.applySender")
                #else
                .accessibilityIdentifier("mail.search.applySender")
                #endif
            }
            #if os(macOS)
            .buttonStyle(QuietButton())
            #else
            .buttonStyle(.plain)
            #endif
            .padding(.leading, 10).padding(.trailing, 3).frame(minHeight: 32)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 10))
            .overlay { RoundedRectangle(cornerRadius: 10).stroke(MailColor.focus).allowsHitTesting(false) }
            if !input.isEmpty && updated == nil {
                Text(MailSearchFlags.senderIssue(input) ?? "Shorten the search")
                    .font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
        #if os(macOS)
        .frame(maxWidth: 302)
        #else
        .padding(.horizontal, MobileInboxMetrics.margin)
        .onAppear { focused = true }
        .onChange(of: focused) { if !focused { close(false) } }
        #endif
    }
}
