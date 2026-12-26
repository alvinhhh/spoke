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

struct SnippetSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var list = [SavedSnippet]()
    @State private var selected: SavedSnippet?
    @State private var name = ""
    @State private var text = ""
    @State private var editing = false
    @State private var deleting = false
    @State private var discarding = false
    @State private var busy = false
    @State private var failure: String?
    @State private var loaded = false
    @FocusState private var focusName: Bool

    private var changed: Bool {
        editing && (name != (selected?.name ?? "") || text != (selected?.text ?? ""))
    }

    var body: some View {
        SheetFrame(editing ? (selected == nil ? "New snippet" : "Edit snippet") : "Snippets", done: close) {
            Form {
                Section { Text(account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).textSelection(.enabled) }
                if editing {
                    Section {
                        TextField("Name", text: $name).focused($focusName)
                        TextField("Snippet text", text: $text, axis: .vertical)
                            .lineLimit(5...16)
                            .accessibilityLabel("Snippet text")
                    }
                    Section {
                        Button("Save") { save() }
                            .keyboardShortcut("s", modifiers: .command)
                            .disabled(!changed || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ||
                                      text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        Button("Cancel") { cancelEdit() }
                        if selected != nil {
                            Button("Delete snippet", role: .destructive) { deleting = true }
                        }
                    }
                } else if loaded {
                    Section {
                        Button("New snippet", systemImage: "plus") { edit(nil) }.disabled(list.count >= 100)
                        ForEach(list) { item in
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
                    }
                }
                if let failure {
                    Section {
                        Text(failure).foregroundStyle(.red)
                        if !editing { Button("Retry") { Task { await load() } } }
                    }
                }
                if busy { ProgressView().controlSize(.small) }
            }
            .formStyle(.grouped).disabled(busy)
        }
        .interactiveDismissDisabled(busy || changed)
        .task(id: account.id) { await load() }
        .confirmationDialog("Discard changes?", isPresented: $discarding, titleVisibility: .visible) {
            Button("Discard changes", role: .destructive) { cancelEdit() }
            Button("Keep editing", role: .cancel) {}
        }
        .confirmationDialog("Remove this snippet?", isPresented: $deleting, titleVisibility: .visible) {
            Button("Delete snippet", role: .destructive) {
                if let selected {
                    let request = SnippetRequest(accountId: account.id, action: .delete, id: selected.id, revision: selected.revision)
                    Task { await run(request) }
                }
            }
            Button("Cancel", role: .cancel) {}
        }
    }

    private func close() {
        guard !busy else { return }
        if changed { discarding = true } else { dismiss() }
    }

    private func edit(_ item: SavedSnippet?) {
        selected = item
        name = item?.name ?? ""
        text = item?.text ?? ""
        failure = nil
        editing = true
        focusName = true
    }

    private func cancelEdit() {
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
        guard !busy, let engine = model.engine else { return }
        busy = true
        defer { busy = false }
        do {
            list = try await request.run(engine)
            loaded = true
            cancelEdit()
        } catch let error as MailFailure where error.code == "invalid" {
            failure = "Check for hidden characters. Use up to 80 characters for the name and 10,000 for the text."
        } catch let error as MailFailure where error.code == "conflict" || error.code == "unavailable" {
            if let latest = try? await SnippetRequest(accountId: account.id, action: .list).run(engine) {
                list = latest
                if let item = selected, !latest.contains(item) {
                    selected = nil
                    failure = "This snippet changed. Save your text with a new name or cancel to see the latest version."
                    return
                }
            }
            failure = "That name is in use. Choose another name."
        } catch { failure = "Couldn’t open or save snippets. Try again." }
    }
}
