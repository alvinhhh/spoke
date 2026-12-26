import SwiftUI

/// All editing and review screens retain the account selected at entry. A
/// change of selection in the inbox never supplies a different account.
struct AutoLabels: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    var context: LabelContext?
    @State private var index: Labels.Index?
    @State private var thread: Labels.Thread?
    @State private var editing: LocalRule?
    @State private var review: Review?
    @State private var deleting: LocalRule?
    @State private var issue: String?
    @State private var notice: String?
    @State private var working = false
    @State private var sender = ""
    @State private var cleanup = false

    fileprivate struct Review: Identifiable {
        enum Purpose { case apply(LocalRule), archive(String) }
        var id = UUID()
        let purpose: Purpose
        let preview: Labels.Preview
    }

    var body: some View {
        SheetFrame(heading, done: { if !working { dismiss() } }) {
            Form {
                Section { Text(verbatim: account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).textSelection(.enabled) }
                if let issue { Text(issue).foregroundStyle(MailColor.focus).accessibilityAddTraits(.isStaticText) }
                if let notice { Text(notice).foregroundStyle(MailColor.secondary) }
                if let editing {
                    RuleFields(initial: editing, cancel: { self.editing = nil; issue = nil }, save: save, preview: preview)
                        .id(editing.id ?? editing.label)
                } else if cleanup {
                    Section {
                        TextField("Email address", text: $sender)
                            .textContentType(.emailAddress)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            .keyboardType(.emailAddress)
                            #endif
                        Button("Review conversations") { previewCleanup(sender) }.disabled(sender.isEmpty)
                    } header: { Text("From") } footer: {
                        Text("Only conversations older than seven days. Starred mail, drafts, snoozes and active reminders are excluded.")
                    }
                    Button("Back") { cleanup = false; issue = nil }
                } else if let index {
                    if let context, let thread { threadSection(context, thread) }
                    ruleSection(index)
                    if !index.undo.isEmpty { appliedSection(index) }
                } else if issue != nil {
                    Button("Reload") { run { try await load($0) } }
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .formStyle(.grouped).disabled(working)
            .task(id: account.id) {
                guard let engine = model.engine else { return }
                do { try await load(engine) } catch is CancellationError {} catch { issue = "Couldn’t load labels." }
            }
            .interactiveDismissDisabled(working)
            .sheet(item: $review) { item in
                LabelReview(account: account, source: item.preview, purpose: item.purpose) { result in
                    self.review = nil
                    if let receipt = result {
                        model.recordCleanup(receipt, account: account.id)
                        model.sheet = nil
                        dismiss()
                    } else {
                        notice = "Labels applied. Undo is available under Recent changes."
                        model.reload()
                        run { try await load($0) }
                    }
                }
            }
            .confirmationDialog("Delete this rule?", isPresented: Binding(
                get: { deleting != nil }, set: { if !$0 { deleting = nil } }
            ), titleVisibility: .visible, presenting: deleting) { row in
                Button("Delete rule", role: .destructive) {
                    change(.init(accountId: account.id, action: .delete, id: row.id))
                }
            } message: { _ in Text("Existing labels will stay on their messages.") }
        }
    }

    private var heading: String {
        if let editing { return editing.id == nil ? "New rule" : "Edit rule" }
        return cleanup ? "Sender cleanup" : "Auto-labels"
    }

    @ViewBuilder private func ruleSection(_ index: Labels.Index) -> some View {
        Section {
            ForEach(index.rules, id: \.id) { rule in
                HStack {
                    Button { edit(rule) } label: {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(verbatim: rule.label).foregroundStyle(.primary).fontWeight(.medium)
                            Text(verbatim: rule.summary).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                        }
                    }.buttonStyle(.plain)
                    Spacer()
                    Menu {
                        Button("Edit") { edit(rule) }
                        Button(rule.enabled ? "Pause" : "Enable") {
                            var updated = rule
                            updated.enabled.toggle()
                            save(updated)
                        }
                        Button("Apply to existing mail…") { preview(rule) }
                        Button("Show labeled mail") { search(rule.label) }
                        Divider()
                        Button("Delete rule", role: .destructive) { deleting = rule }
                    } label: { Label(rule.enabled ? "On" : "Off", systemImage: "chevron.down") }
                        .menuStyle(.borderlessButton).fixedSize()
                        .accessibilityLabel("Options for \(rule.label), \(rule.enabled ? "on" : "off")")
                }
            }
            Button("New rule…") { edit(LocalRule()) }
        } header: { Text("Rules") } footer: {
            Text("Labels apply on this device. Rules never hide messages.")
        }
        Section("Suggestions") {
            ForEach(index.suggestions, id: \.label) { rule in
                Button { edit(rule) } label: {
                    HStack {
                        Text(verbatim: rule.label)
                        Spacer()
                        Text(verbatim: rule.summary).font(.callout).foregroundStyle(.secondary)
                        Image(systemName: "chevron.right").font(.caption.weight(.medium))
                            .foregroundStyle(.secondary).accessibilityHidden(true)
                    }
                    .contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        }
        Button("Clean up a sender…") { issue = nil; notice = nil; cleanup = true }
    }

    @ViewBuilder private func threadSection(_ context: LabelContext, _ thread: Labels.Thread) -> some View {
        Section("This conversation") {
            ForEach(context.messages) { message in
                if let entry = thread.messages.first(where: { $0.messageId == message.id }) {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(verbatim: message.sender).fontWeight(.medium)
                            Spacer()
                            Text(message.date, style: .date).font(.caption).foregroundStyle(.secondary)
                        }
                        ForEach(entry.labels, id: \.self) { label in
                            HStack {
                                Button(label) { search(label) }
                                Spacer()
                                Button("Remove") {
                                    change(.init(accountId: account.id, action: .remove, messageId: message.id, label: label))
                                }.accessibilityLabel("Remove \(label)")
                            }
                        }
                        ForEach(entry.exceptions, id: \.self) { label in
                            Button("Restore \(label)") {
                                change(.init(accountId: account.id, action: .restore, messageId: message.id, label: label))
                            }
                        }
                        Menu("From \(message.from)") {
                            Button("Create rule…") { edit(LocalRule(sender: message.from)) }
                            Button("Review older mail…") { sender = message.from; cleanup = true }
                        }.menuStyle(.borderlessButton)
                    }.buttonStyle(.borderless)
                }
            }
        }
    }

    @ViewBuilder private func appliedSection(_ index: Labels.Index) -> some View {
        Section("Recent changes") {
            ForEach(index.undo, id: \.receipt) { receipt in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(receipt.label) · \(receipt.count)")
                        Text(Date(timeIntervalSince1970: Double(receipt.at)), style: .relative)
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button("Undo") { change(.init(accountId: account.id, action: .undo, receipt: receipt.receipt)) }
                }
            }
        }
    }

    private func edit(_ rule: LocalRule) {
        issue = nil
        notice = nil
        editing = rule
    }

    private func search(_ label: String) {
        model.sheet = nil
        dismiss()
        model.navigate(.all, account: account.id, search: "label:\"\(label)\"")
    }

    private func load(_ engine: MailEngine) async throws {
        let result: Labels.Index = try await engine.extensionCall(Labels.Request(accountId: account.id, action: .list))
        var entries: Labels.Thread?
        if let context {
            entries = try await engine.extensionCall(Labels.Request(accountId: context.key.accountId,
                                                                 action: .labels, threadId: context.key.threadId))
        }
        try Task.checkCancellation()
        guard model.accounts.contains(where: { $0.id == account.id }) else { dismiss(); return }
        thread = entries
        index = result
    }

    private func run(_ operation: @escaping @MainActor (MailEngine) async throws -> Void) {
        guard !working, let engine = model.engine, model.accounts.contains(where: { $0.id == account.id }) else { return }
        working = true
        issue = nil
        Task {
            defer { working = false }
            do { try await operation(engine) }
            catch is CancellationError {}
            catch let error as MailFailure where error.code == "invalid" {
                issue = "Check the label, addresses and conditions."
            } catch { issue = "Couldn’t update these labels. Review the rule and try again." }
        }
    }

    private func change(_ request: Labels.Request) {
        run { engine in
            try await engine.extensionPerform(request)
            notice = nil
            editing = nil
            model.reload()
            try await load(engine)
        }
    }

    private func save(_ rule: LocalRule) {
        change(.init(accountId: account.id, action: .save, rule: rule))
    }

    private func preview(_ rule: LocalRule) {
        run { engine in
            let request = Labels.Request(accountId: account.id, action: .preview, rule: rule)
            review = try await Review(purpose: .apply(rule), preview: engine.extensionCall(request))
        }
    }

    private func previewCleanup(_ address: String) {
        run { engine in
            let request = Labels.Request(accountId: account.id, action: .cleanup, sender: address)
            review = try await Review(purpose: .archive(address), preview: engine.extensionCall(request))
        }
    }
}

private struct RuleFields: View {
    @State var initial: LocalRule
    var cancel: () -> Void
    var save, preview: (LocalRule) -> Void

    private func field(_ path: WritableKeyPath<LocalRule, String?>) -> Binding<String> {
        Binding(get: { initial[keyPath: path] ?? "" }, set: { initial[keyPath: path] = $0.isEmpty ? nil : $0 })
    }

    var body: some View {
        Section {
            TextField("Label", text: $initial.label)
            Toggle("Label incoming mail", isOn: $initial.enabled)
        } footer: {
            Text("Includes mail downloaded during sync. Preview to label mail already on this device.")
        }
        Section {
            TextField("From address", text: field(\.sender)).disabled(initial.domain != nil)
            TextField("Or exact domain", text: field(\.domain)).disabled(initial.sender != nil)
            TextField("To or Cc address", text: field(\.recipient))
            TextField("Subject contains", text: field(\.subject))
            Picker("Attachments", selection: $initial.hasAttachment) {
                Text("Any").tag(nil as Bool?)
                Text("With files").tag(true as Bool?)
                Text("Without files").tag(false as Bool?)
            }
        } header: { Text("Match all conditions") }
        .autocorrectionDisabled()
        #if os(iOS)
        .textInputAutocapitalization(.never)
        #endif
        Section {
            Button("Preview existing mail…") { preview(initial) }.disabled(!initial.canSave)
            Button("Save rule") { save(initial) }.disabled(!initial.canSave).keyboardShortcut(.defaultAction)
            Button("Cancel", role: .cancel, action: cancel)
        }
    }
}

private struct LabelReview: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    let source: Labels.Preview
    let purpose: AutoLabels.Review.Purpose
    let finish: (MailReceipt?) -> Void
    @State private var marked = Set<String>()
    @State private var confirm = false
    @State private var busy = false
    @State private var issue: String?

    private var name: String {
        switch purpose {
        case let .apply(rule): return "Apply \(rule.label)"
        case .archive: return "Archive older mail"
        }
    }
    private var selection: [Labels.Hit] {
        source.matches.filter { marked.contains($0.messageId) }
    }

    var body: some View {
        SheetFrame(name, done: { if !busy { dismiss() } }) {
            VStack(spacing: 0) {
                HStack {
                    Text(verbatim: account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).lineLimit(1)
                    Spacer()
                    if !source.matches.isEmpty {
                        Button(marked.count == source.matches.count ? "Clear" : "Select all shown") {
                            if marked.count == source.matches.count { marked.removeAll() }
                            else { marked = Set(source.matches.map(\.messageId)) }
                        }.buttonStyle(.borderless)
                    }
                }.padding(.horizontal, 16).padding(.vertical, 12)
                if source.matches.isEmpty {
                    ContentUnavailableView("No matches", systemImage: "magnifyingglass")
                } else {
                    List {
                        ForEach(source.matches, id: \.messageId) { hit in
                            Button {
                                if !marked.insert(hit.messageId).inserted { marked.remove(hit.messageId) }
                            } label: {
                                HStack(spacing: 12) {
                                    Image(systemName: marked.contains(hit.messageId) ? "checkmark.circle.fill" : "circle")
                                        .foregroundStyle(marked.contains(hit.messageId) ? MailColor.focus : MailColor.secondary)
                                        .accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(verbatim: hit.subject.isEmpty ? "(No subject)" : hit.subject)
                                            .fontWeight(.medium).lineLimit(2)
                                        Text(verbatim: hit.sender).font(.callout).foregroundStyle(.secondary).lineLimit(1)
                                    }
                                    Spacer()
                                    Text(hit.date, style: .date).font(.caption).foregroundStyle(.secondary)
                                }.contentShape(Rectangle()).padding(.vertical, 5)
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(marked.contains(hit.messageId) ? .isSelected : [])
                        }
                        if source.hasMore { Text("Showing the first 100 matches.").font(.callout).foregroundStyle(.secondary) }
                    }.listStyle(.plain)
                    Divider()
                    if let issue { Text(issue).foregroundStyle(MailColor.focus).padding(.horizontal, 16) }
                    HStack {
                        Text("\(marked.count) selected").foregroundStyle(.secondary).monospacedDigit()
                        Spacer()
                        Button(name) {
                            switch purpose {
                            case .apply: submit()
                            case .archive: confirm = true
                            }
                        }.buttonStyle(.borderedProminent).disabled(marked.isEmpty)
                    }.padding(16)
                }
            }.disabled(busy)
        }.interactiveDismissDisabled(busy)
        .confirmationDialog("Archive \(marked.count) conversations in \(account.shortName)?",
                            isPresented: $confirm, titleVisibility: .visible) {
            Button("Archive selected conversations") { submit() }
        }
    }

    private func submit() {
        let targets = selection
        guard !targets.isEmpty, !busy, let engine = model.engine,
              model.accounts.contains(where: { $0.id == account.id }) else { return }
        busy = true
        Task {
            defer { busy = false }
            do {
                switch purpose {
                case let .apply(rule):
                    let request = Labels.Request(accountId: account.id, action: .apply, rule: rule,
                                                 messageIds: targets.map(\.messageId))
                    let _: Labels.Applied = try await engine.extensionCall(request, lane: .write)
                    finish(nil)
                case let .archive(sender):
                    let request = Labels.Archive(accountId: account.id, sender: sender, threadIds: targets.map(\.threadId))
                    let reply: MailReceipt = try await engine.extensionCall(request, lane: .write)
                    finish(reply)
                }
            } catch let failure as MailFailure where failure.code == "conflict" {
                issue = "These conversations changed. Close this list and preview again."
            } catch { issue = "Couldn’t update these conversations." }
        }
    }
}
