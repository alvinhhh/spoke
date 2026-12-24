import SwiftUI

struct SettingsPane: View {
    @Environment(Workspace.self) private var model
    @AppStorage("compactList") private var compact = false
    @AppStorage("leadingAction") private var leading = SwipeCommand.read
    @AppStorage("trailingAction") private var trailing = SwipeCommand.archive
    @State private var removing: MailAccount?
    @State private var editingSignature: MailAccount?
    @State private var busy = false

    var body: some View {
        SheetFrame("Settings", done: { model.sheet = nil }) {
            Form {
                Section("Inbox") {
                    Toggle("Compact rows", isOn: $compact)
                    #if os(iOS)
                    Picker("Swipe right", selection: $leading) { ForEach(SwipeCommand.allCases) { Text($0.title).tag($0) } }
                    Picker("Swipe left", selection: $trailing) { ForEach(SwipeCommand.allCases) { Text($0.title).tag($0) } }
                    #endif
                }
                ForEach(model.accounts) { account in
                    Section {
                        AccountMark(account: account)
                        if account.sample { Text(account.email).foregroundStyle(.secondary).textSelection(.enabled) }
                        if let message = model.syncIssues[account.id] { Text(message).foregroundStyle(.orange) }
                        if !account.sample {
                            Button("Sign in again") { model.signIn(account.provider, existing: account) }
                        }
                        Button("Signature…") { editingSignature = account }
                        Button(model.enabledAI.contains(account.id) ? "AI settings" : "Set up AI") {
                            model.setupAccount = account.id
                            model.sheet = .ai
                        }
                        Button("Remove account", role: .destructive) { removing = account }
                    } header: { Text(account.sample ? "Sample account" : account.provider == .graph ? "Microsoft" : "Google") }
                }
                Section {
                    Button("Add account") { model.sheet = .connect }
                }
            }.formStyle(.grouped).disabled(busy || model.working)
        }
        .sheet(item: $editingSignature) { account in SignatureSettings(account: account) }
        .confirmationDialog("Remove this account?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible, presenting: removing) { selected in
            Button("Remove account and unsent mail", role: .destructive) {
                busy = true
                Task {
                    defer { busy = false }
                    do { try await model.remove(selected, discard: true) }
                    catch { model.show(error) }
                }
            }
            Button("Cancel", role: .cancel) {}
        } message: { a in
            Text("This deletes cached mail, local drafts, scheduled sends, search and style data for \(a.email) from this device. Check Drafts and Outbox before removing the account.")
        }
    }
}

struct AISettings: View {
    @Environment(Workspace.self) var model
    @Environment(\.dismiss) var dismiss
    let account: MailAccount
    @State private var busy = false
    @State private var failure: String?
    private var enabled: Bool { model.enabledAI.contains(account.id) }

    var body: some View {
        SheetFrame(enabled ? "AI settings" : "Set up AI", done: { dismiss() }) {
            Form {
                Section("Account") { Text(account.email).textSelection(.enabled) }
                Section {
                    Label("Local templates", systemImage: "internaldrive")
                    Text("Drafts and summaries use this conversation and your instructions on this device. No cloud processing or usage charges.").font(.callout).foregroundStyle(.secondary)
                    Button(enabled ? "Disable and erase style" : "Use local templates", role: enabled ? .destructive : nil) {
                        busy = true
                        Task {
                            defer { busy = false }
                            do { try await model.setLocal(!enabled, for: account.id); dismiss() }
                            catch { failure = "Couldn’t update this account. Try again." }
                        }
                    }
                }
                if !enabled { Button("Skip") { dismiss() } }
                if let failure { Text(failure).foregroundStyle(.red) }
            }.formStyle(.grouped).disabled(busy)
        }
    }
}

private struct SignatureSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var text: String
    @State private var saving = false
    @State private var failure: String?

    init(account: MailAccount) {
        self.account = account
        _text = State(initialValue: account.signature)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save") { save() }
                    .buttonStyle(.borderedProminent).keyboardShortcut(.defaultAction)
                    .disabled(text.utf8.count > 32_768 || text == account.signature)
            }
            Text("Signature").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(account.email).foregroundStyle(.secondary)
            TextEditor(text: $text)
                .accessibilityLabel("Signature for \(account.email)")
                .font(.body)
                .frame(minHeight: 130)
                .padding(8)
                .overlay { RoundedRectangle(cornerRadius: 8).stroke(.secondary.opacity(0.5)) }
            if text.utf8.count > 32_768 {
                Text("Shorten the signature to 32 KB or less.").foregroundStyle(.red)
            } else if let failure {
                Text(failure).foregroundStyle(.red)
            } else {
                Text("Applies to new drafts on this device.").font(.callout).foregroundStyle(.secondary)
            }
        }
        .padding(20).disabled(saving).interactiveDismissDisabled(saving || text != account.signature)
        #if os(macOS)
        .frame(width: 460, height: 360)
        #endif
    }

    private func save() {
        guard let engine = model.engine, !saving else { return }
        saving = true
        Task {
            defer { saving = false }
            do {
                let updated: MailAccount = try await engine.call(.init(op: "signature", accountId: account.id, text: text), lane: .write)
                guard updated.id == account.id, let i = model.accounts.firstIndex(where: { $0.id == updated.id }) else {
                    throw MailFailure(code: "wrongAccount")
                }
                model.accounts[i] = updated
                dismiss()
            } catch { failure = "Couldn’t save the signature. Try again." }
        }
    }
}
