import SwiftUI

struct SettingsPane: View {
    @Environment(Workspace.self) private var model
    @AppStorage("compactList") private var compact = false
    @AppStorage("leadingAction") private var leading = SwipeCommand.read
    @AppStorage("trailingAction") private var trailing = SwipeCommand.archive
    @State private var reviewing: AddressChange?
    @State private var removing: MailAccount?
    @State private var editingSignature: MailAccount?
    @State private var editingSnippets: MailAccount?
    @State private var labelAccount: MailAccount?
    @State private var milestoneAccount: MailAccount?
    @State private var trackingAccount: MailAccount?
    @State private var presentingNotices = false
    @State private var presentingPairing = false
    @State private var busy = false

    private func resolve(_ account: MailAccount, missing: Bool) {
        busy = true
        Task {
            defer { busy = false }
            do { try await model.resolveChanges(account, dismissMissing: missing) }
            catch { model.show(error) }
        }
    }

    private func accountButton(_ title: String, for account: MailAccount, role: ButtonRole? = nil,
                               action: @escaping () -> Void) -> some View {
        Button(role: role, action: action) {
            Text(title).multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityValue(Text(verbatim: account.email))
        .help(Text(verbatim: account.email))
    }

    var body: some View {
        SheetFrame("Settings", done: { model.sheet = nil }) {
            Form {
                Section("Inbox") {
                    #if os(macOS)
                    Toggle("Compact rows", isOn: $compact)
                    #else
                    PreviewLengthPicker()
                    Picker("Swipe right", selection: $leading) { ForEach(SwipeCommand.allCases) { Text($0.title).tag($0) } }
                    Picker("Swipe left", selection: $trailing) { ForEach(SwipeCommand.allCases) { Text($0.title).tag($0) } }
                    #endif
                }
                ForEach(model.accounts) { account in
                    Section {
                        Text(account.email)
                            .mailAddressLayout().font(.headline).textSelection(.enabled)
                            .lineLimit(nil).fixedSize(horizontal: false, vertical: true)
                            .accessibilityAddTraits(.isHeader)
                        if let offer = model.addressChanges[account.id], offer.matches(account) {
                            accountButton("Review address change…", for: account) { reviewing = offer }
                        } else if let message = model.syncIssues[account.id] {
                            Text(message).foregroundStyle(.orange)
                        }
                        if let failures = model.mailFailures[account.id] {
                            if let lost = failures.lostEdits, lost > 0 {
                                Text(lost == 1 ? "One change couldn’t be verified. The message moved or disappeared." :
                                        "\(lost) changes couldn’t be verified. Messages moved or disappeared.")
                                accountButton("Dismiss notice", for: account) { resolve(account, missing: true) }
                            }
                            if failures.retryableChanges > 0 {
                                accountButton("Retry failed changes", for: account) { resolve(account, missing: false) }
                            }
                        }
                        if !account.sample {
                            accountButton("Sign in again", for: account) { model.signIn(account.provider, existing: account) }
                            ReviewAccess(account: account)
                                .accessibilityValue(Text(verbatim: account.email))
                                .help(Text(verbatim: account.email))
                        }
                        accountButton("Signature…", for: account) { editingSignature = account }
                        accountButton("Snippets…", for: account) { editingSnippets = account }
                        accountButton("Auto-labels…", for: account) { labelAccount = account }
                        accountButton("Achievements…", for: account) { milestoneAccount = account }
                        accountButton("Tracking and receipts…", for: account) { trackingAccount = account }
                        if let alerts = model.alerts { ReminderAlertSetting(alerts: alerts, account: account) }
                        accountButton(model.enabledAI.contains(account.id) || model.deviceMailboxes.contains(account.id)
                                      ? "AI settings…" : "Set up AI…", for: account) {
                            model.setupAccount = account.id
                            model.sheet = .ai
                        }
                        accountButton("Remove account…", for: account, role: .destructive) { removing = account }
                    } header: {
                        Text(account.sample ? "Sample account · \(account.shortName)" : account.provider.title)
                    } footer: {
                        Text("Removing \(account.email) from this device also deletes local drafts, queued mail and scheduled mail.")
                            .mailAddressLayout().fixedSize(horizontal: false, vertical: true)
                    }
                }
                if !MailRun.sample {
                    Section {
                        Button("Add account") { model.sheet = .connect }
                    }
                }
                if model.pairing != nil {
                    Section { Button(PairingSettings.menuTitle) { presentingPairing = true } }
                }
                Section {
                    Link("Privacy", destination: HelpPages.privacy)
                    Link("Support", destination: HelpPages.support)
                    Button("Third-party notices") { presentingNotices = true }
                }
            }.formStyle(.grouped).disabled(busy || model.working)
            if model.signingIn { Button("Cancel sign-in") { model.access.cancelSignIn() } }
        }
        .sheet(isPresented: $presentingNotices) { Notices() }
        .sheet(isPresented: $presentingPairing) {
            if let pairing = model.pairing { PairingSettings(center: pairing, accounts: model.accounts) }
        }
        .sheet(item: $labelAccount) { AutoLabels(account: $0) }
        .sheet(item: $trackingAccount) { account in
            if let engine = model.engine { DeliveryOptionsSheet(engine: engine, account: account) }
        }
        .sheet(item: $milestoneAccount) { AchievementSettings(account: $0) }
        .sheet(item: $editingSnippets) { account in SnippetSettings(account: account) }
        .sheet(item: $editingSignature) { account in SignatureSettings(account: account) }
        .alert("Change the sending address?", isPresented: Binding(get: { reviewing != nil },
                set: { if !$0 { reviewing = nil } }), presenting: reviewing) { offer in
            Button("Use new address") {
                Task {
                    do { try await model.confirmAddress(offer) }
                    catch { model.show(error) }
                }
            }
            Button("Cancel", role: .cancel) {}.keyboardShortcut(.defaultAction)
        } message: { offer in
            Text("From \(offer.previousAddress)\nTo \(offer.newAddress)\n\nSaved drafts will use the new address. Queued messages will stay in Outbox for review. Sign in again to resume syncing.")
        }
        .confirmationDialog("Remove from this device?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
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
            Text(ProviderAccess.removalMessage(for: a))
        }
    }
}

struct AISettings: View {
    @Environment(Workspace.self) var model
    @Environment(\.dismiss) var dismiss
    let account: MailAccount
    @State private var busy = false
    @State private var failure: String?
    @State private var style = false
    @State private var availability: DeviceModelError?
    @State private var checkedDevice = false
    @State private var endpoint = false
    private var device: Bool { model.deviceMailboxes.contains(account.id) }
    #if os(macOS)
    @State private var chatGPT = false
    #endif
    private var enabled: Bool { model.enabledAI.contains(account.id) }

    var body: some View {
        SheetFrame(enabled || device ? "AI settings" : "Set up AI", done: { dismiss() }) {
            Form {
                Section("Account") { Text(account.email).mailAddressLayout().textSelection(.enabled) }
                Section {
                    Label("Local templates", systemImage: "internaldrive")
                    Text("Drafts and summaries use the open conversation on this device.").font(.callout).foregroundStyle(.secondary)
                    Button(enabled ? "Disable and erase style" : "Use local templates", role: enabled ? .destructive : nil) {
                        busy = true
                        Task {
                            defer { busy = false }
                            do { try await model.setLocal(!enabled, for: account.id); dismiss() }
                            catch { failure = "Couldn’t update this account. Try again." }
                        }
                    }
                }
                if enabled {
                    Section {
                        Button("Writing style and prepared replies…") {
                            model.forgetPrepared(for: account.id)
                            style = true
                        }
                    }
                }
                Section {
                    Label("Apple Intelligence", systemImage: "cpu")
                    Text("Draft or rewrite text on this device. Replies can include this conversation. Attachments stay out of the request.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                    if let availability {
                        Text(availability.localizedDescription).foregroundStyle(MailColor.secondary).font(.callout)
                    }
                    if !checkedDevice {
                        ProgressView().controlSize(.small)
                    } else if device || availability == nil {
                        Button(device ? "Turn off Apple Intelligence" : "Use Apple Intelligence") {
                            busy = true
                            Task {
                                defer { busy = false }
                                do { try await model.allowDevice(!device, for: account.id); dismiss() }
                                catch { failure = "Couldn’t update this account. Try again." }
                            }
                        }
                    }
                }
                if account.sample {
                    Section {
                        Button("AI endpoint…") { endpoint = true }
                    } footer: {
                        Text("Write with your own API key or a local server. You review every request before it’s sent.")
                    }
                }
                #if os(macOS)
                if account.sample {
                    Section {
                        Button("ChatGPT…") { chatGPT = true }
                    } footer: {
                        Text("Try a preset conversation using a ChatGPT plan. Plan limits apply.")
                    }
                }
                #endif
                if !enabled && !device { Button("Skip") { dismiss() } }
                if let failure { Text(failure).foregroundStyle(.red) }
            }.formStyle(.grouped).disabled(busy)
        }
        .task(id: account.id) {
            availability = await DeviceModel().unavailableReason
            checkedDevice = true
        }
        .sheet(isPresented: $style, onDismiss: {
            Task { await model.refreshPreparation(for: account.id) }
        }) { StyleSettings(account: account) }
        .sheet(isPresented: $endpoint) {
            if let engine = model.engine {
                EndpointSettings(client: EndpointClient(account: account, engine: engine, keys: model.access.endpointKeys))
            }
        }
        #if os(macOS)
        .sheet(isPresented: $chatGPT) { ChatGPTSettings(account: account) }
        #endif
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
            Text(account.email).mailAddressLayout().foregroundStyle(.secondary)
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
