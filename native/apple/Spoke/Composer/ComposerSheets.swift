import SwiftUI

enum ComposerSheet: Identifiable {
    case sendLater, remind, snippets
    var id: Self { self }
}

/// Picks a time for sending or for a follow-up reminder. Both run on this device only.
struct TimeSheet: View {
    let title: String
    let explanation: String
    let options: [TimeOption]
    let earliest: Date
    let current: Date?
    let before: Date?
    let removeTitle: String
    let onChoose: (Date?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var customDate: Date
    @State private var problem: String?

    init(
        title: String,
        explanation: String,
        options: [TimeOption],
        earliest: Date,
        current: Date?,
        before: Date? = nil,
        removeTitle: String,
        onChoose: @escaping (Date?) -> Void
    ) {
        self.title = title
        self.explanation = explanation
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

    var body: some View {
        ComposerSheetFrame(title: title, header: { EmptyView() }) {
            Text(explanation)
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

    nonisolated static func minute(_ date: Date, calendar: Calendar = .current) -> Date {
        calendar.dateInterval(of: .minute, for: date)?.start ?? date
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
    @FocusState private var isSearching: Bool

    var body: some View {
        let matches = picker.matches(in: snippets)
        let chosen = picker.chosen(in: matches)
        ScrollViewReader { scroll in
            ComposerSheetFrame(title: "Insert snippet", header: {
                if !snippets.isEmpty {
                    SnippetSearch(query: $picker.query, focus: $isSearching)
                        .onSubmit { if let row = picker.submission(from: snippets) { insert(row) } }
                        .onKeyPress(.downArrow) { picker.move(1, among: snippets) ? .handled : .ignored }
                        .onKeyPress(.upArrow) { picker.move(-1, among: snippets) ? .handled : .ignored }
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
                }
            }
            .onChange(of: chosen?.id) {
                if let chosen { scroll.scrollTo(chosen.id) }
            }
            .onChange(of: picker.query) {
                if let first = matches.first { scroll.scrollTo(first.id, anchor: .top) }
            }
        }
        .onAppear { isSearching = true }
    }

    private func insert(_ snippet: ComposerSnippet) {
        dismiss()
        onInsert(snippet)
    }
}

struct SnippetPickerState {
    var query = "" {
        didSet {
            if query != oldValue { selection = nil }
        }
    }
    private(set) var selection: ComposerSnippet.ID?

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
        matches.first { $0.id == selection } ?? matches.first
    }

    // Return and arrow events can arrive before the view redraws for a text edit.
    func submission(from snippets: [ComposerSnippet]) -> ComposerSnippet? {
        chosen(in: matches(in: snippets))
    }

    mutating func move(_ step: Int, among snippets: [ComposerSnippet]) -> Bool {
        let matches = matches(in: snippets)
        guard let chosen = chosen(in: matches), let index = matches.firstIndex(of: chosen) else { return false }
        selection = matches[min(max(index + step, 0), matches.count - 1)].id
        return true
    }
}

struct SnippetSearch: View {
    @Binding var query: String
    let focus: FocusState<Bool>.Binding

    var body: some View {
        HStack(spacing: 4) {
            TextField("Find a snippet", text: $query)
                .textFieldStyle(.roundedBorder)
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
        #if os(macOS)
        .frame(width: 420, height: 380)
        #else
        .presentationDetents([.medium, .large])
        #endif
    }
}
