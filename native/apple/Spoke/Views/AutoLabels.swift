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
    @State private var applied: (label: String, result: Labels.Applied)?
    @State private var working = false
    @State private var sender = ""
    @State private var cleanup = false

    fileprivate struct Review: Identifiable {
        enum Purpose { case apply(LocalRule), archive(String) }
        enum Outcome { case applied(String, Labels.Applied), archived(MailReceipt) }
        var id = UUID()
        let purpose: Purpose
        let preview: Labels.Preview
    }

    var body: some View {
        SheetFrame(heading, doneTitle: editing != nil ? "Cancel" : cleanup ? "Back" : "Done", done: close) {
            Form {
                Section { Text(verbatim: account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).textSelection(.enabled) }
                if let draft = Binding($editing) {
                    RuleFields(rule: draft)
                } else if cleanup {
                    Section {
                        TextField("Email address", text: $sender)
                            .textContentType(.emailAddress)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            .keyboardType(.emailAddress)
                            .submitLabel(.go)
                            #endif
                            .onSubmit { previewCleanup() }
                        Button("Review conversations", action: previewCleanup).disabled(cleanupAddress.isEmpty)
                    } header: { Text("From") } footer: {
                        Text("Only conversations older than seven days. Starred mail, drafts, snoozes and active reminders are excluded.")
                    }
                } else if let index {
                    if let context, let thread { threadSection(context, thread) }
                    ruleSection(index)
                    let previous = index.undo.filter { $0.receipt != applied?.result.receipt }
                    if !previous.isEmpty { appliedSection(previous) }
                } else if issue != nil {
                    Button("Reload") { run { try await load($0) } }
                } else {
                    ProgressView().controlSize(.small)
                }
            }
            .formStyle(.grouped)
            #if os(iOS)
            .scrollDismissesKeyboard(.interactively)
            #endif
            .safeAreaInset(edge: .bottom, spacing: 0) {
                if issue != nil || applied != nil || editing != nil {
                    actions
                }
            }
            .disabled(working)
            .task(id: account.id) {
                guard let engine = model.engine else { return }
                do { try await load(engine) } catch is CancellationError {} catch { issue = "Couldn’t load labels." }
            }
            .interactiveDismissDisabled(working)
            .sheet(item: $review) { item in
                LabelReview(account: account, source: item.preview, purpose: item.purpose) { result in
                    self.review = nil
                    switch result {
                    case let .archived(receipt):
                        model.recordCleanup(receipt, account: account.id)
                        model.sheet = nil
                        dismiss()
                    case let .applied(label, result):
                        applied = (label, result)
                        model.reload()
                        run { try await load($0) }
                    }
                }
            }
            .mailPrompt("Delete this rule?", isPresented: Binding(
                get: { deleting != nil }, set: { if !$0 { deleting = nil } }
            ), titleVisibility: .visible, presenting: deleting) { row in
                MailPromptAction("Cancel", role: .cancel) {}
                MailPromptAction("Delete rule", role: .destructive) {
                    change(.init(accountId: account.id, action: .delete, id: row.id))
                }
            } message: { _ in Text("Existing labels will stay on their messages.") }
        }
    }

    private func close() {
        guard !working else { return }
        guard editing != nil || cleanup else { dismiss(); return }
        editing = nil
        cleanup = false
        issue = nil
    }

    private var actions: some View {
        VStack(spacing: 0) {
            Divider()
            if let issue {
                Text(issue).foregroundStyle(MailColor.focus).padding(8)
            }
            if let (label, result) = applied {
                if result.count > 0 {
                    HStack {
                        Text(result.count == 1 ? "Applied \(label) to 1 message" : "Applied \(label) to \(result.count) messages")
                            .font(.callout).lineLimit(2)
                        Spacer()
                        undoButton(result.receipt, label: label, count: result.count)
                    }.padding(.horizontal, 16).padding(.vertical, 4)
                } else {
                    Text("No labels changed.").font(.callout).padding(8)
                }
            }
            if let editing {
                HStack {
                    Button { preview(editing) } label: { Text("Preview").touchTarget() }
                        .accessibilityLabel("Preview existing mail")
                    Spacer()
                    Button { save(editing) } label: { Text("Save rule").touchTarget() }
                        .buttonStyle(.borderedProminent)
                        #if os(macOS)
                        .keyboardShortcut(.defaultAction)
                        #endif
                }
                .disabled(!editing.canSave)
                .padding(.horizontal, 16).padding(.vertical, 8)
            }
        }
        .background(.bar)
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
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .touchTarget()
                    }.buttonStyle(.plain)
                        .accessibilityHint("Edit rule")
                    Menu {
                        Button(rule.enabled ? "Pause" : "Enable") {
                            var updated = rule
                            updated.enabled.toggle()
                            save(updated)
                        }
                        Button("Apply to existing mail…") { preview(rule) }
                        Button("Show labeled mail") { search(rule.label) }
                        Divider()
                        Button("Delete rule", role: .destructive) { deleting = rule }
                    } label: { Label(rule.enabled ? "On" : "Off", systemImage: "chevron.down").touchTarget() }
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
                    .touchTarget()
                }.buttonStyle(.plain)
            }
        }
        Button("Clean up a sender…") { startCleanup() }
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
                            Button("Review older mail…") { startCleanup(message.from) }
                        }.menuStyle(.borderlessButton)
                    }.buttonStyle(.borderless)
                }
            }
        }
    }

    private func undoButton(_ receipt: String, label: String, count: Int) -> some View {
        Button {
            change(.init(accountId: account.id, action: .undo, receipt: receipt))
        } label: {
            Text("Undo").touchTarget()
        }
        .buttonStyle(.borderless)
        .fixedSize()
        .accessibilityLabel("Undo applying \(label)")
        .accessibilityValue(count == 1 ? "1 message" : "\(count) messages")
    }

    @ViewBuilder private func appliedSection(_ batches: [Labels.Index.Batch]) -> some View {
        Section("Recent changes") {
            ForEach(batches, id: \.receipt) { receipt in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(receipt.label) · \(receipt.count)")
                        Text(Date(timeIntervalSince1970: Double(receipt.at)), style: .relative)
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer()
                    undoButton(receipt.receipt, label: receipt.label, count: receipt.count)
                }
            }
        }
    }

    private func edit(_ rule: LocalRule) {
        issue = nil
        applied = nil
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
            applied = nil
            if request.action == .save { editing = nil }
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

    private func startCleanup(_ address: String = "") {
        issue = nil
        applied = nil
        sender = address
        cleanup = true
    }

    private var cleanupAddress: String { sender.trimmingCharacters(in: .whitespacesAndNewlines) }

    private func previewCleanup() {
        let address = cleanupAddress
        guard !address.isEmpty else { return }
        run { engine in
            let request = Labels.Request(accountId: account.id, action: .cleanup, sender: address)
            review = try await Review(purpose: .archive(address), preview: engine.extensionCall(request))
        }
    }
}

private struct RuleFields: View {
    @Binding var rule: LocalRule
    private enum Field { case label, sender, domain, recipient, subject }
    @FocusState private var focus: Field?

    private func field(_ path: WritableKeyPath<LocalRule, String?>) -> Binding<String> {
        Binding(get: { rule[keyPath: path] ?? "" }, set: { rule[keyPath: path] = $0.isEmpty ? nil : $0 })
    }

    var body: some View {
        Section {
            TextField("Label", text: $rule.label)
                .focused($focus, equals: .label)
                .defaultFocus($focus, .label)
                .submitLabel(.next)
                .onSubmit { focus = rule.domain == nil ? .sender : .domain }
            Toggle("Label incoming mail", isOn: $rule.enabled)
        } footer: {
            Text("Includes mail downloaded during sync. Use Preview to label existing mail.")
        }
        Section {
            TextField("From address", text: field(\.sender))
                .focused($focus, equals: .sender)
                .disabled(rule.domain != nil)
                #if os(iOS)
                .keyboardType(.emailAddress)
                #endif
                .submitLabel(.next)
                .onSubmit { focus = rule.sender == nil ? .domain : .recipient }
            TextField("Or exact domain", text: field(\.domain))
                .focused($focus, equals: .domain)
                .disabled(rule.sender != nil)
                #if os(iOS)
                .keyboardType(.URL)
                #endif
                .submitLabel(.next)
                .onSubmit { focus = .recipient }
            TextField("To or Cc address", text: field(\.recipient))
                .focused($focus, equals: .recipient)
                #if os(iOS)
                .keyboardType(.emailAddress)
                #endif
                .submitLabel(.next)
                .onSubmit { focus = .subject }
            TextField("Subject contains", text: field(\.subject))
                .focused($focus, equals: .subject)
                .submitLabel(.done)
                .onSubmit { focus = nil }
            Picker("Attachments", selection: $rule.hasAttachment) {
                Text("Any").tag(nil as Bool?)
                Text("With files").tag(true as Bool?)
                Text("Without files").tag(false as Bool?)
            }
        } header: { Text("Match all conditions") } footer: {
            if rule.summary.isEmpty { Text("Add at least one condition.") }
        }
        .autocorrectionDisabled()
        #if os(iOS)
        .textInputAutocapitalization(.never)
        #endif
    }
}

private struct LabelReview: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    let source: Labels.Preview
    let purpose: AutoLabels.Review.Purpose
    let finish: (AutoLabels.Review.Outcome) -> Void
    @State private var marked = Set<String>()
    @State private var confirm = false
    @State private var busy = false
    @State private var issue: String?

    private var name: String {
        switch purpose {
        case let .apply(rule): return "Apply \(rule.label)"
        case .archive: return "Move older mail to Done"
        }
    }
    private var actionTitle: String {
        switch purpose {
        case .apply: return "Apply"
        case .archive: return "Move to Done…"
        }
    }

    private var selection: [Labels.Hit] {
        source.matches.filter { marked.contains($0.messageId) }
    }

    private var allSelected: Bool { marked.count == source.matches.count }

    var body: some View {
        SheetFrame(name, doneTitle: "Back", done: { if !busy { dismiss() } }) {
            VStack(spacing: 0) {
                HStack {
                    Text(verbatim: account.email).mailAddressLayout().foregroundStyle(MailColor.secondary).lineLimit(1)
                    Spacer()
                    if !source.matches.isEmpty {
                        Button {
                            if allSelected { marked.removeAll() }
                            else { marked = Set(source.matches.map(\.messageId)) }
                        } label: {
                            Text(allSelected ? "Clear" : source.hasMore ? "Select all shown" : "Select all")
                                .touchTarget()
                        }.buttonStyle(.borderless).layoutPriority(1)
                    }
                }.padding(.horizontal, 16).padding(.vertical, 6)
                if source.matches.isEmpty {
                    ContentUnavailableView("No matches", systemImage: "magnifyingglass")
                } else {
                    if source.hasMore {
                        Text("Showing the first \(source.matches.count) matches.").font(.callout).foregroundStyle(.secondary)
                    }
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
                                }.padding(.vertical, 5).touchTarget()
                            }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(marked.contains(hit.messageId) ? .isSelected : [])
                        }
                    }.listStyle(.plain)
                    Divider()
                    if let issue { Text(issue).foregroundStyle(MailColor.focus).padding(.horizontal, 16) }
                    HStack {
                        Text("\(marked.count) selected").foregroundStyle(.secondary).monospacedDigit()
                        Spacer()
                        Button {
                            switch purpose {
                            case .apply: submit()
                            case .archive: confirm = true
                            }
                        } label: {
                            Text(actionTitle).touchTarget()
                        }.buttonStyle(.borderedProminent).disabled(marked.isEmpty)
                    }.padding(16)
                }
            }.disabled(busy)
        }.interactiveDismissDisabled(busy)
        .mailPrompt("Move \(marked.count) conversations to Done in \(account.shortName)?",
                            isPresented: $confirm, titleVisibility: .visible) {
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Move selected conversations to Done") { submit() }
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
                    let result: Labels.Applied = try await engine.extensionCall(request, lane: .write)
                    finish(.applied(rule.label, result))
                case let .archive(sender):
                    let request = Labels.Archive(accountId: account.id, sender: sender, threadIds: targets.map(\.threadId))
                    let reply: MailReceipt = try await engine.extensionCall(request, lane: .write)
                    finish(.archived(reply))
                }
            } catch let failure as MailFailure where failure.code == "conflict" {
                issue = "These conversations changed. Close this list and preview again."
            } catch { issue = "Couldn’t update these conversations." }
        }
    }
}
