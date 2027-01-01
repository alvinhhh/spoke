import SwiftUI

enum ComposerSheet: Identifiable {
    case sendLater, remind, snippets
    var id: Self { self }
}

/// Picks a time for sending or for a follow-up reminder. Both run on this device only.
struct TimeSheet: View {
    let title: String
    let explanation: String
    let sender: String?
    let options: [TimeOption]
    let earliest: Date
    let current: Date?
    let before: Date?
    let removeTitle: String
    let onChoose: (Date?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var customDate: Date
    @State private var problem: String?
    #if os(macOS)
    @FocusState private var focus: MailSheetFocus?
    #endif

    init(
        title: String,
        explanation: String,
        sender: String? = nil,
        options: [TimeOption],
        earliest: Date,
        current: Date?,
        before: Date? = nil,
        removeTitle: String,
        onChoose: @escaping (Date?) -> Void
    ) {
        self.title = title
        self.explanation = explanation
        self.sender = sender
        self.options = options
        let minute = Self.minute(earliest)
        self.earliest = minute < earliest ? minute.addingTimeInterval(60) : minute
        self.current = current
        self.before = before
        self.removeTitle = removeTitle
        self.onChoose = onChoose
        let fallback = options.first?.date ?? earliest.addingTimeInterval(3_600)
        _customDate = State(initialValue: Self.minute(current ?? fallback))
    }

    @ViewBuilder var fromLine: some View {
        if let sender {
            // An alias and its mailbox must never truncate into one address.
            Text(verbatim: "From " + sender)
                .mailAddressLayout()
                .foregroundStyle(MailColor.ink)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    #if os(macOS)
    var body: some View {
        MailActionSheet(title: title, close: { dismiss() }) {
            MailChoiceList(
                groups: [MailChoiceGroup(id: "times", choices: choices)],
                focus: $focus, navigating: focus == .choices)
            Rectangle().fill(MailColor.line)
                .frame(height: 1)
                .padding(.horizontal, MailChoiceMetrics.margin)
                .padding(.top, 6)
            HStack(spacing: MailChoiceMetrics.gap) {
                MailSheetSymbol("calendar")
                DatePicker("Another time", selection: $customDate, in: min(customDate, earliest)...)
                    .labelsHidden()
                    .onChange(of: customDate) { problem = nil }
                Spacer(minLength: 8)
                Button("Set time") { choose(Self.minute(customDate)) }
                    .buttonStyle(.borderedProminent)
                    .tint(ComposerStyle.accentFill)
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, MailChoiceMetrics.margin)
            .padding(.top, 10)
            VStack(alignment: .leading, spacing: 4) {
                if let problem {
                    Text(problem).fontWeight(.medium).foregroundStyle(MailColor.ink)
                }
                fromLine
                Text(verbatim: explanation).foregroundStyle(MailColor.secondary)
            }
            .font(.system(size: 11.5))
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.leading, MailChoiceMetrics.textColumn)
            .padding(.trailing, MailChoiceMetrics.margin)
            .padding(.top, 7)
            .padding(.bottom, 14)
        }
        .tint(ComposerStyle.accent)
        .onAppear { focus = .choices }
    }

    private var choices: [MailChoice] {
        var rows = options.map { option in
            MailChoice(
                id: option.id, symbol: Self.symbol(for: option), title: Text(option.title),
                detail: option.date.composerText
            ) { choose(option.date) }
        }
        if current != nil {
            rows.append(MailChoice(id: "remove", symbol: "minus.circle", title: Text(removeTitle)) { choose(nil) })
        }
        return rows
    }

    private static func symbol(for option: TimeOption) -> String {
        switch option.title {
        case "This evening": return "sunset"
        case "Tomorrow morning", "Monday morning": return "sunrise"
        default: return "clock"
        }
    }
    #else
    var body: some View {
        ComposerSheetFrame(title: title, header: { EmptyView() }) {
            fromLine.font(.callout)
            Text(verbatim: explanation)
                .font(.callout)
                .foregroundStyle(MailColor.secondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(options) { option in
                Button { choose(option.date) } label: {
                    ViewThatFits(in: .horizontal) {
                        HStack {
                            Text(option.title)
                            Spacer(minLength: 16)
                            Text(option.date.composerText).foregroundStyle(MailColor.secondary)
                        }
                        VStack(alignment: .leading) {
                            Text(option.title)
                            Text(option.date.composerText).foregroundStyle(MailColor.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.vertical, 6)
                    .contentShape(Rectangle())
                }
                .buttonStyle(ComposerRowStyle())
                .accessibilityElement(children: .combine)
                Divider()
            }
            DatePicker("Another time", selection: $customDate, in: min(customDate, earliest)...)
                .onChange(of: customDate) { problem = nil }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            VStack(alignment: .leading, spacing: 8) {
                if let problem {
                    Text(problem).font(.callout).fixedSize(horizontal: false, vertical: true)
                }
                actions
            }
            .padding(.horizontal)
            .padding(.vertical, 10)
            .background(.bar)
        }
    }

    private var actions: some View {
        HStack {
            if current != nil {
                Button(removeTitle, role: .destructive) { choose(nil) }
            }
            Spacer()
            Button("Set time") { choose(Self.minute(customDate)) }
                .buttonStyle(.borderedProminent)
                .tint(ComposerStyle.accentFill)
                .keyboardShortcut(.defaultAction)
        }
    }
    #endif

    nonisolated static func minute(_ date: Date, calendar: Calendar = .current) -> Date {
        calendar.dateInterval(of: .minute, for: date)?.start ?? date
    }

    // The picker displays minutes. Saving an unchanged value must not discard
    // seconds from the original time or invalidate its cancellation ticket.
    nonisolated static func replacement(for original: Date, selection: Date) -> Date? {
        let chosen = minute(selection)
        return chosen == minute(original) ? nil : chosen
    }

    nonisolated static func timeProblem(for date: Date?, now: Date, earliest: Date? = nil, before: Date? = nil) -> String? {
        guard let date else { return nil }
        if let before, before <= max(earliest ?? now, now) { return "Move or remove the reminder first." }
        if date.unixSeconds <= now.unixSeconds { return "Choose a future time." }
        if let before, date.unixSeconds >= before.unixSeconds {
            return "Choose a send time before \(before.composerText)."
        }
        if let earliest, date < earliest { return "Choose \(earliest.composerText) or later." }
        return nil
    }

    private func choose(_ date: Date?) {
        if let message = Self.timeProblem(for: date, now: Date(), earliest: earliest, before: before) {
            problem = message
            AccessibilityNotification.Announcement(message).post()
            return
        }
        onChoose(date)
        dismiss()
    }
}

struct SnippetSheet: View {
    let snippets: [ComposerSnippet]
    let onInsert: (ComposerSnippet) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var picker = SnippetPickerState()
    @State private var inserted = false
    @State private var hiddenChoice: String?
    @FocusState private var isSearching: Bool

    var body: some View {
        let matches = picker.matches(in: snippets)
        let chosen = picker.chosen(in: matches)
        ScrollViewReader { scroll in
            sheet(matches, chosen: chosen, scroll: scroll)
                .onChange(of: chosen?.id) {
                    if let chosen { scroll.scrollTo(chosen.id) }
                }
                .onChange(of: picker.query) {
                    if let chosen { scroll.scrollTo(chosen.id, anchor: .top) }
                }
        }
        .onAppear { isSearching = true }
    }

    #if os(macOS)
    private static let rowHeight: CGFloat = 42

    private func sheet(
        _ matches: [ComposerSnippet], chosen: ComposerSnippet?, scroll: ScrollViewProxy
    ) -> some View {
        MailActionSheet(title: "Insert snippet", width: 420, close: { dismiss() }) {
            if snippets.isEmpty {
                message("No snippets for this account.")
                    .padding(.bottom, 8)
            } else {
                search(scroll)
                    .font(.system(size: 13))
                    .foregroundStyle(MailColor.ink)
                    .padding(.leading, 8)
                    .padding(.trailing, 1)
                    .frame(height: 28)
                    .background(MailColor.field, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .strokeBorder(isSearching ? MailColor.focus : Color.clear, lineWidth: 1)
                            .allowsHitTesting(false)
                    }
                    .padding(.horizontal, MailChoiceMetrics.margin)
                    .padding(.bottom, 8)
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        if matches.isEmpty { message("No matches") }
                        ForEach(matches) { snippet in
                            row(snippet, isChosen: snippet.id == chosen?.id)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .scrollBounceBehavior(.basedOnSize)
                // Sized for the whole library, so the sheet keeps its height while a search narrows the
                // list. Half a row shows that there is more below.
                .frame(height: min(CGFloat(snippets.count), 7.5) * Self.rowHeight)
                .padding(.bottom, 8)
            }
        }
        .tint(ComposerStyle.accent)
    }

    private func message(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 13))
            .foregroundStyle(MailColor.secondary)
            .padding(.horizontal, MailChoiceMetrics.margin)
            .frame(height: Self.rowHeight)
    }

    private func row(_ snippet: ComposerSnippet, isChosen: Bool) -> some View {
        Button { insert(snippet) } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: snippet.name)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(MailColor.ink)
                Text(verbatim: Self.preview(snippet.text))
                    .font(.system(size: 12))
                    .foregroundStyle(MailColor.secondary)
            }
            .lineLimit(1)
            .padding(.horizontal, MailChoiceMetrics.padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .frame(height: Self.rowHeight)
        }
        .buttonStyle(SnippetRowStyle(isChosen: isChosen))
        .id(snippet.id)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Text(verbatim: "\(snippet.name), \(snippet.text)"))
        .accessibilityAddTraits(isChosen ? .isSelected : [])
        .background { if isChosen { visibility(of: snippet) } }
        .padding(.horizontal, MailChoiceMetrics.inset)
    }

    /// One line, so a greeting on its own line doesn't hide what follows it.
    private static func preview(_ text: String) -> String {
        text.prefix(300).split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }
    #else
    private func sheet(
        _ matches: [ComposerSnippet], chosen: ComposerSnippet?, scroll: ScrollViewProxy
    ) -> some View {
        ComposerSheetFrame(title: "Insert snippet", header: {
            if !snippets.isEmpty {
                search(scroll)
                    .padding(.horizontal)
                    .padding(.top, 8)
            }
        }) {
            if snippets.isEmpty {
                Text("No snippets for this account.").foregroundStyle(MailColor.secondary)
            } else if matches.isEmpty {
                Text("No matches").foregroundStyle(MailColor.secondary)
            }
            ForEach(matches) { snippet in
                Button { insert(snippet) } label: {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: snippet.name).font(.headline)
                        Text(verbatim: snippet.text).lineLimit(2).foregroundStyle(MailColor.secondary)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(8)
                    .background(
                        snippet.id == chosen?.id ? ComposerStyle.accent.opacity(0.12) : .clear,
                        in: RoundedRectangle(cornerRadius: 6))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .id(snippet.id)
                .accessibilityElement(children: .combine)
                .accessibilityAddTraits(snippet.id == chosen?.id ? .isSelected : [])
                .background { if snippet.id == chosen?.id { visibility(of: snippet) } }
            }
        }
    }
    #endif

    private func search(_ scroll: ScrollViewProxy) -> some View {
        SnippetSearch(query: $picker.query, focus: $isSearching, isPlain: true)
            .onSubmit {
                guard !composing, let row = picker.submission(from: snippets) else { return }
                if hiddenChoice == row.id { scroll.scrollTo(row.id) }
                else { insert(row) }
            }
            .onKeyPress(keys: [.downArrow, .upArrow], phases: [.down, .repeat]) { event in
                guard !composing, event.modifiers.intersection([.command, .control, .option, .shift]).isEmpty
                else { return .ignored }
                return picker.move(event.key == .upArrow ? -1 : 1, among: snippets) ? .handled : .ignored
            }
    }

    /// Return first brings a chosen row that was scrolled away back into view.
    private func visibility(of snippet: ComposerSnippet) -> some View {
        Color.clear.onGeometryChange(for: Bool.self) { row in
            guard let viewport = row.bounds(of: .scrollView) else { return false }
            return viewport.maxY <= 0 || viewport.minY >= row.size.height
        } action: { hidden in
            hiddenChoice = hidden ? snippet.id : nil
        }
    }

    // Let the input method handle its candidates before navigating the list.
    private var composing: Bool {
        #if os(macOS)
        (NSApp.keyWindow?.firstResponder as? NSTextView)?.hasMarkedText() == true
        #else
        false
        #endif
    }

    private func insert(_ snippet: ComposerSnippet) {
        guard !inserted else { return }
        inserted = true
        dismiss()
        onInsert(snippet)
    }
}

struct SnippetPickerState {
    var query = "" {
        didSet {
            if let choice, matches(in: [choice]).isEmpty { self.choice = nil }
        }
    }
    // A default highlight follows ranking. Only arrow navigation pins a result.
    private var choice: ComposerSnippet?

    func matches(in snippets: [ComposerSnippet]) -> [ComposerSnippet] {
        let search = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !search.isEmpty else { return snippets }
        var names: [ComposerSnippet] = []
        var bodies: [ComposerSnippet] = []
        for row in snippets {
            if row.name.localizedStandardContains(search) { names.append(row) }
            else if row.text.localizedStandardContains(search) { bodies.append(row) }
        }
        return names + bodies
    }

    func chosen(in matches: [ComposerSnippet]) -> ComposerSnippet? {
        matches.first { $0.id == choice?.id } ?? matches.first
    }

    // Return and arrow events can arrive before the view redraws for a text edit.
    func submission(from snippets: [ComposerSnippet]) -> ComposerSnippet? {
        chosen(in: matches(in: snippets))
    }

    mutating func move(_ step: Int, among snippets: [ComposerSnippet]) -> Bool {
        let matches = matches(in: snippets)
        guard let chosen = chosen(in: matches), let index = matches.firstIndex(of: chosen) else { return false }
        choice = matches[min(max(index + step, 0), matches.count - 1)]
        return true
    }
}

struct SnippetSearch: View {
    @Binding var query: String
    let focus: FocusState<Bool>.Binding
    /// On the Mac, leaves the field's background and border to the sheet around it.
    var isPlain = false

    var body: some View {
        HStack(spacing: 4) {
            field
                .autocorrectionDisabled()
                .focused(focus)
            if !query.isEmpty {
                Button {
                    query = ""
                    focus.wrappedValue = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(MailColor.secondary)
                        #if os(iOS)
                        .frame(width: 44, height: 44)
                        #else
                        .frame(width: 26, height: 26)
                        #endif
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Clear search")
                .buttonStyle(.plain)
            }
        }
    }

    @ViewBuilder private var field: some View {
        #if os(macOS)
        if isPlain {
            TextField(
                "Find a snippet", text: $query,
                prompt: Text("Find a snippet").foregroundStyle(MailColor.fieldHint)
            )
            .textFieldStyle(.plain)
        } else {
            TextField("Find a snippet", text: $query).textFieldStyle(.roundedBorder)
        }
        #else
        TextField("Find a snippet", text: $query).textFieldStyle(.roundedBorder)
        #endif
    }
}

#if os(macOS)
/// The search field keeps the keyboard, so its chosen row is filled like a selected conversation.
/// Hover and press match the other mail sheets.
private struct SnippetRowStyle: ButtonStyle {
    let isChosen: Bool

    func makeBody(configuration: Configuration) -> some View {
        Face(label: configuration.label, pressed: configuration.isPressed, isChosen: isChosen)
    }

    private struct Face: View {
        let label: ButtonStyleConfiguration.Label
        let pressed: Bool
        let isChosen: Bool
        @Environment(\.accessibilityReduceMotion) private var reduceMotion
        @Environment(\.colorSchemeContrast) private var contrast
        @State private var hovered = false

        private var fill: Color {
            if pressed { return isChosen ? MailColor.inboxSelectedPressed : MailColor.inboxPressed }
            if hovered { return isChosen ? MailColor.inboxSelectedHover : MailColor.inboxHover }
            return isChosen ? MailColor.inboxSelection : .clear
        }

        var body: some View {
            let shape = RoundedRectangle(cornerRadius: 7, style: .continuous)
            let outlined = contrast == .increased && (isChosen || hovered || pressed)
            label
                .contentShape(Rectangle())
                .background {
                    shape.fill(fill)
                        .overlay {
                            shape.strokeBorder(
                                !outlined ? Color.clear : isChosen ? MailColor.focus : MailColor.ink.opacity(0.65),
                                lineWidth: 1)
                        }
                        .padding(.vertical, 1)
                        .animation(reduceMotion || pressed ? nil : .easeOut(duration: 0.10), value: hovered)
                        .allowsHitTesting(false)
                }
                .onHover { hovered = $0 }
                .onDisappear { hovered = false }
        }
    }
}
#else
/// Scrolls through every address at any text size, with the button always in reach.
struct AudienceSheet: View {
    let confirmation: ComposerSendConfirmation
    let sender: String
    let canSeparate: Bool
    let onConfirm: () -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ComposerSheetFrame(title: confirmation.action, header: { EmptyView() }) {
            if let separate = confirmation.separate {
                Text(verbatim: separate.title(for: confirmation.draft))
                    .font(.headline).fixedSize(horizontal: false, vertical: true)
                ForEach(separate.reviewLines(from: sender), id: \.self) { line($0) }
                Text("To").foregroundStyle(MailColor.secondary)
                ForEach(separate.recipients, id: \.self) { line($0) }
                Divider()
                ForEach(separate.notes(for: confirmation.draft), id: \.self) { line($0) }
            } else {
                Text(verbatim: GroupSend.title(for: confirmation.draft))
                    .font(.headline).fixedSize(horizontal: false, vertical: true)
                line("From: \(sender)")
                ForEach(GroupSend.audience(of: confirmation.draft), id: \.title) { group in
                    Text(verbatim: group.title).foregroundStyle(MailColor.secondary)
                    ForEach(group.addresses, id: \.self) { line($0) }
                }
                Divider()
                ForEach(GroupSend.notes(for: confirmation.draft, canSeparate: canSeparate), id: \.self) { line($0) }
            }
        }
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button {
                onConfirm()
                dismiss()
            } label: {
                Text(confirmation.action).multilineTextAlignment(.center).frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .tint(ComposerStyle.accentFill)
            .accessibilityIdentifier(confirmation.isGroup ? "compose.confirmGroup" : "compose.confirmSeparately")
            .padding(.horizontal).padding(.vertical, 10)
            .background(.bar)
        }
    }

    private func line(_ text: String) -> some View {
        Text(verbatim: text).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
    }
}

private struct ComposerSheetFrame<Header: View, Content: View>: View {
    let title: String
    @ViewBuilder let header: Header
    @ViewBuilder let content: Content
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            .padding()
            Divider()
            header
            ScrollView {
                VStack(alignment: .leading, spacing: 10) { content }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding()
            }
        }
        .tint(ComposerStyle.accent)
        .presentationDetents([.medium, .large])
    }
}
#endif
