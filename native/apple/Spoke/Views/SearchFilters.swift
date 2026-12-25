import SwiftUI

struct SearchFilterInput: Hashable, Sendable {
    let accountId: String
    let text: String

    init?(accountId: String?, enabled: Set<String>, query: String) {
        guard let accountId, enabled.contains(accountId), Self.plainWords(query),
              query.split(whereSeparator: \.isWhitespace).contains(where: {
                  ["from", "unread", "starred", "attachments"].contains($0.lowercased())
              }) else { return nil }
        self.accountId = accountId
        text = query
    }

    // The plain-language parser splits on whitespace. Leave quoted phrases
    // and existing operators entirely in the ordinary search field.
    private static func plainWords(_ value: String) -> Bool {
        value.utf8.count <= 2048 && !value.contains(":") && !value.contains("\"")
            && !value.unicodeScalars.contains { $0.properties.generalCategory == .control }
    }

    struct Filters: Decodable, Sendable {
        let from: String?
        let unread, starred, hasAttachment: Bool
        let text: String
    }

    func translation(_ filters: Filters) -> String? {
        guard filters.from != nil || filters.unread || filters.starred || filters.hasAttachment,
              Self.plainWords(filters.text) else { return nil }
        var parts = [String]()
        if let sender = filters.from {
            guard Self.plainWords(sender), !sender.contains(where: \.isWhitespace),
                  sender.contains(where: { $0.isLetter || $0.isNumber }) else { return nil }
            parts.append("from:" + sender)
        }
        // Sender and literal terms count toward the index limit, flags do not.
        let words = filters.text.split(whereSeparator: \.isWhitespace)
        guard parts.count + words.count <= 48,
              words.allSatisfy({ $0.contains(where: { $0.isLetter || $0.isNumber }) }) else { return nil }
        if filters.unread { parts.append("is:unread") }
        if filters.starred { parts.append("is:starred") }
        if filters.hasAttachment { parts.append("has:attachment") }
        if !filters.text.isEmpty { parts.append(filters.text) }
        let query = parts.joined(separator: " ")
        return query.utf8.count <= 2048 && query != text ? query : nil
    }
}

struct SearchFilterIcon: View {
    @Environment(Workspace.self) private var model
    let onApply: () -> Void
    @State private var suggestion: (input: SearchFilterInput, query: String)?
    @State private var showing = false

    private var input: SearchFilterInput? {
        SearchFilterInput(accountId: model.selectedAccount?.id, enabled: model.enabledAI, query: model.query)
    }

    var body: some View {
        let source = input
        ZStack {
            if let suggestion, suggestion.input == source {
                Button { showing = true } label: {
                    Image(systemName: "line.3.horizontal.decrease.circle.fill")
                        .foregroundStyle(Color.accentColor)
                        #if os(iOS)
                        .touchTarget().padding(.leading, -12).padding(.trailing, -8)
                        #else
                        .font(.system(size: 15))
                        #endif
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("mail.search.filters")
                .accessibilityLabel("Suggested filters")
                .help("Suggested filters")
                .popover(isPresented: $showing, arrowEdge: .bottom) {
                    preview(suggestion.query) {
                        showing = false
                        guard input == suggestion.input else { return }
                        model.search(suggestion.query)
                        onApply()
                    }
                }
            } else {
                Image(systemName: "magnifyingglass")
                    #if os(macOS)
                    .font(.system(size: 13, weight: .medium)).foregroundStyle(MailColor.secondary)
                    #else
                    .foregroundStyle(.secondary)
                    #endif
            }
        }
        .task(id: source) {
            showing = false
            suggestion = nil
            guard let source, let engine = model.engine else { return }
            do {
                try await Task.sleep(for: .milliseconds(180))
                guard input == source else { return }
                let filters: SearchFilterInput.Filters = try await engine.call(
                    .init(op: "searchFilters", accountId: source.accountId, text: source.text)
                )
                guard !Task.isCancelled, input == source, let query = source.translation(filters) else { return }
                suggestion = (source, query)
            } catch {
                // A cancelled or unavailable suggestion leaves literal search alone.
            }
        }
    }

    private func preview(_ query: String, apply: @escaping () -> Void) -> some View {
        let text = Text(verbatim: query).font(.body.monospaced())
            .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
        return VStack(alignment: .leading, spacing: 12) {
            Text("Suggested filters").font(.headline)
            ViewThatFits(in: .vertical) {
                text
                ScrollView { text }.frame(height: 160)
            }
            .frame(maxHeight: 160)
            HStack {
                Spacer()
                Button("Cancel") { showing = false }
                Button("Use filters", action: apply).buttonStyle(.borderedProminent)
                    .accessibilityIdentifier("mail.search.applyFilters")
            }
        }
        .padding(16).frame(width: 280)
        .presentationCompactAdaptation(.popover)
    }
}
