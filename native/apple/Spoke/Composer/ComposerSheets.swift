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
        ComposerSheetFrame(title: title) {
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
    @State private var query = ""
    @State private var selection: ComposerSnippet.ID?
    @FocusState private var isSearching: Bool

    private var matches: [ComposerSnippet] {
        query.isEmpty ? snippets : snippets.filter {
            $0.name.localizedStandardContains(query) || $0.text.localizedStandardContains(query)
        }
    }

    private var chosen: ComposerSnippet? { matches.first { $0.id == selection } ?? matches.first }

    var body: some View {
        ComposerSheetFrame(title: "Insert snippet") {
            if snippets.isEmpty {
                Text("There are no snippets for this account yet.").foregroundStyle(MailColor.secondary)
            } else {
                TextField("Search snippets", text: $query)
                    .textFieldStyle(.roundedBorder)
                    .focused($isSearching)
                    .onSubmit { chosen.map(insert) }
                    .onKeyPress(.downArrow) { move(1) }
                    .onKeyPress(.upArrow) { move(-1) }
                if matches.isEmpty {
                    Text("No snippets match “\(query)”.").foregroundStyle(MailColor.secondary)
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
                    .accessibilityElement(children: .combine)
                    .accessibilityAddTraits(snippet.id == chosen?.id ? .isSelected : [])
                }
            }
        }
        .onAppear { isSearching = true }
    }

    private func move(_ step: Int) -> KeyPress.Result {
        guard let chosen, let index = matches.firstIndex(of: chosen) else { return .ignored }
        selection = matches[min(max(index + step, 0), matches.count - 1)].id
        return .handled
    }

    private func insert(_ snippet: ComposerSnippet) {
        dismiss()
        onInsert(snippet)
    }
}

private struct ComposerSheetFrame<Content: View>: View {
    let title: String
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
