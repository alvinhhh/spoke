import SwiftUI

struct SavedSnippet: Decodable, Identifiable, Equatable, Sendable {
    let id, accountId: String
    let revision: Int64
    let name, text: String
    var insertion: ComposerSnippet { .init(id: id, name: name, text: text, accountId: accountId) }
}

struct SnippetRequest: Encodable, Sendable {
    enum Action: String, Encodable, Sendable { case list, save, delete }
    let op = "snippets"
    let accountId: String
    let action: Action
    var id: String?
    var revision: Int64?
    var name: String?
    var text: String?

    func run(_ engine: MailEngine) async throws -> [SavedSnippet] {
        let rows: [SavedSnippet] = try await engine.extensionCall(self, lane: .write)
        guard rows.allSatisfy({ $0.accountId == accountId }) else { throw MailFailure(code: "wrongAccount") }
        return rows
    }
}

private enum SnippetIssue: String {
    case load = "Couldn’t load snippets."
    case save = "Couldn’t save the snippet. Try again."
    case delete = "Couldn’t delete the snippet. Try again."
    case refresh = "Couldn’t check the latest snippets. Try again."
    case duplicate = "That name is in use. Choose another."
    case changed = "This snippet changed. Use a new name to save a copy."
    case removed = "This snippet was deleted. Save to create a new snippet."
    case full = "100 snippets saved. Delete one to add another."
    case invalid = "Check for hidden characters or shorten the name (80 characters max) or text (10,000 max)."

    static func conflict(action: SnippetRequest.Action, selected: SavedSnippet?, latest: [SavedSnippet]?) -> Self {
        guard let latest else { return .refresh }
        if let selected {
            guard let current = latest.first(where: { $0.id == selected.id }) else { return .removed }
            if current.revision != selected.revision { return .changed }
        }
        return action == .save ? .duplicate : .refresh
    }
}

struct SnippetSettings: View {
    private enum Field { case name, text }
    private static let limit = 100
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var list = [SavedSnippet]()
    @State private var query = ""
    @FocusState private var searching: Bool
    @State private var selected: SavedSnippet?
    @State private var name = ""
    @State private var text = ""
    @State private var editing = false
    @State private var deleting = false
    @State private var discarding = false
    @State private var busy = false
    @State private var failure: SnippetIssue?
    @State private var loaded = false
    @FocusState private var focus: Field?

    private var changed: Bool {
        editing && (name != (selected?.name ?? "") || text != (selected?.text ?? ""))
    }

    private var full: Bool { selected == nil && list.count >= Self.limit }

    private var searchQuery: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func matchesSearch(_ item: SavedSnippet) -> Bool {
        searchQuery.isEmpty || item.name.localizedStandardContains(searchQuery) || item.text.localizedStandardContains(searchQuery)
    }

    var body: some View {
        SheetFrame(editing ? (selected == nil ? "New snippet" : "Edit snippet") : "Snippets",
                   doneTitle: editing ? "Cancel" : "Done", done: close) {
            Form {
                Section { Text(account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).textSelection(.enabled) }
                if editing {
                    Section {
                        TextField("Name", text: $name)
                            .focused($focus, equals: .name)
                            .submitLabel(.next)
                            .onSubmit { focus = .text }
                            .onChange(of: name) {
                                if failure == .duplicate || failure == .invalid || failure == .changed { failure = nil }
                            }
                        TextField("Snippet text", text: $text, axis: .vertical)
                            .focused($focus, equals: .text)
                            .lineLimit(5...16)
                            .accessibilityLabel("Snippet text")
                            .onChange(of: text) { if failure == .invalid { failure = nil } }
                    } footer: {
                        if let failure { Text(failure.rawValue).foregroundStyle(.red) }
                    }
                    Section {
                        Button("Save") { save() }
                            .keyboardShortcut("s", modifiers: .command)
                            .disabled(full || !changed || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                      text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                    if selected != nil {
                        Section {
                            Button("Delete snippet", role: .destructive) { deleting = true }
                        }
                    }
                } else if loaded {
                    if list.count > 5 || !query.isEmpty {
                        Section { SnippetSearch(query: $query, focus: $searching) }
                    }
                    Section {
                        Button("New snippet", systemImage: "plus") { edit(nil) }
                            .keyboardShortcut("n", modifiers: [.command, .shift])
                            .disabled(full)
                    } footer: {
                        if full { Text(SnippetIssue.full.rawValue) }
                    }
                    let matchingSnippets = list.filter(matchesSearch)
                    Section {
                        if !searchQuery.isEmpty && matchingSnippets.isEmpty {
                            Text("No matches").foregroundStyle(MailColor.secondary)
                        }
                        ForEach(matchingSnippets) { item in snippetRow(item) }
                    }
                } else if let failure {
                    Section {
                        Text(failure.rawValue).foregroundStyle(.red)
                        Button("Retry") { Task { await load() } }
                    }
                }
                if busy { ProgressView().controlSize(.small) }
            }
            .formStyle(.grouped).disabled(busy)
            .onChange(of: editing) { if editing { focus = .name } }
        }
        .interactiveDismissDisabled(busy || changed)
        .task(id: account.id) { await load() }
        .mailPrompt("Discard changes?", isPresented: $discarding, titleVisibility: .visible) {
            MailPromptAction("Keep editing", role: .cancel) {}
            MailPromptAction("Discard changes", role: .destructive) { cancelEdit() }
        }
        .mailPrompt("Remove this snippet?", isPresented: $deleting, titleVisibility: .visible) {
            MailPromptAction("Delete snippet", role: .destructive) {
                if let selected {
                    let request = SnippetRequest(accountId: account.id, action: .delete, id: selected.id, revision: selected.revision)
                    Task { await run(request) }
                }
            }
            MailPromptAction("Cancel", role: .cancel) {}
        }
    }

    private func snippetRow(_ item: SavedSnippet) -> some View {
        Button { edit(item) } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: item.name).font(.body.weight(.medium)).foregroundStyle(.primary)
                Text(verbatim: item.text).foregroundStyle(MailColor.secondary).font(.callout).lineLimit(2)
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func close() {
        guard !busy else { return }
        if changed { discarding = true }
        else if editing { cancelEdit() }
        else { dismiss() }
    }

    private func edit(_ item: SavedSnippet?) {
        selected = item
        name = item?.name ?? ""
        text = item?.text ?? ""
        failure = nil
        editing = true
    }

    private func cancelEdit() {
        focus = nil
        editing = false
        selected = nil
        failure = nil
        name = ""
        text = ""
    }

    private func load() async {
        await run(.init(accountId: account.id, action: .list))
    }

    private func save() {
        let command = SnippetRequest(accountId: account.id, action: .save, id: selected?.id,
                                     revision: selected?.revision, name: name, text: text)
        Task { await run(command) }
    }

    private func run(_ request: SnippetRequest) async {
        guard !busy else { return }
        let fallback: SnippetIssue = switch request.action {
        case .list: .load
        case .save: .save
        case .delete: .delete
        }
        guard let engine = model.engine else { failure = fallback; return }
        busy = true
        failure = nil
        defer { busy = false }
        do {
            let latest = try await request.run(engine)
            if request.action == .save, !searchQuery.isEmpty {
                // Keep the result visible even when the edit removed the search words.
                if let id = request.id {
                    if !latest.contains(where: { $0.id == id && matchesSearch($0) }) { query = "" }
                } else {
                    query = ""
                }
            }
            list = latest
            loaded = true
            cancelEdit()
        } catch let error as MailFailure where request.action != .list &&
            (error.code == "conflict" || error.code == "unavailable" || error.code == "invalid") {
            let latest = try? await SnippetRequest(accountId: account.id, action: .list).run(engine)
            if let latest { list = latest }
            let issue: SnippetIssue = error.code == "invalid" ? .invalid :
                .conflict(action: request.action, selected: selected, latest: latest)
            if issue == .changed || issue == .removed { selected = nil }
            failure = full ? .full : issue
            if !full && (issue == .duplicate || issue == .changed) { focus = .name }
        } catch {
            failure = fallback
        }
    }
}
