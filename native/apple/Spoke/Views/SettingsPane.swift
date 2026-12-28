import SwiftUI

struct UndoSendPicker: View {
    @AppStorage(UndoSendDelay.preference) private var delay: UndoSendDelay = .ten

    var body: some View {
        #if os(macOS)
        HStack(spacing: 16) {
            Text("Undo send")
            Spacer(minLength: 0)
            HStack(spacing: 2) {
                ForEach(UndoSendDelay.allCases, id: \.self) { value in
                    let selected = value == delay
                    Button {
                        delay = value
                    } label: {
                        Text("\(value.rawValue)s")
                            .fontWeight(selected ? .semibold : .regular)
                            .monospacedDigit()
                            .foregroundStyle(selected ? MailColor.paper : MailColor.read)
                            .frame(width: 44, height: 26)
                            .background(selected ? MailColor.ink : .clear, in: RoundedRectangle(cornerRadius: 6))
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(QuietButton())
                    .accessibilityLabel("\(value.rawValue) seconds")
                    .desktopIdentifier("settings.undoSend.\(value.rawValue)")
                    .accessibilityAddTraits(selected ? .isSelected : [])
                    .help("Allow \(value.rawValue) seconds to undo a send")
                }
            }
            .padding(3)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 9))
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Time to undo send")
            .accessibilityIdentifier("settings.undoSend")
        }
        #else
        Picker("Time to undo send", selection: $delay) {
            ForEach(UndoSendDelay.allCases, id: \.self) { value in
                Text("\(value.rawValue) seconds").tag(value)
            }
        }
        .accessibilityIdentifier("settings.undoSend")
        #endif
    }
}

struct SettingsPane: View {
    @Environment(Workspace.self) private var model
    #if os(iOS)
    /// Account ids, so a changed address keeps its page and a removed account loses it.
    @State private var path = [String]()
    #endif
    @State private var activity = OpenActivitySession()
    @State private var progress: String?

    // While signing in, Escape cancels that first.
    private var escape: KeyboardShortcut? { model.signingIn ? nil : KeyboardShortcut.cancelAction }

    var body: some View {
        VStack(spacing: 0) {
            pages
            if model.signingIn {
                footer("Signing in…") {
                    Button("Cancel sign-in") { model.access.cancelSignIn() }.keyboardShortcut(.cancelAction)
                }
            } else if let progress {
                footer(progress) { EmptyView() }
            }
        }
        #if os(macOS)
        .frame(minWidth: 640, idealWidth: 700, minHeight: 435, idealHeight: 520)
        #else
        .onChange(of: model.accounts.map(\.id)) { _, ids in
            path.removeAll { !ids.contains($0) }
        }
        #endif
        .modifier(OpenActivityLookup(session: activity, accountId: model.accountId, opened: false))
    }

    private func footer<Action: View>(_ message: String, @ViewBuilder action: () -> Action) -> some View {
        VStack(spacing: 0) {
            Divider()
            HStack(spacing: 10) {
                ProgressView().controlSize(.small)
                Text(verbatim: message).mailAddressLayout().font(.callout).foregroundStyle(MailColor.secondary)
                Spacer(minLength: 8)
                action()
            }.padding(.horizontal, 17).padding(.vertical, 10)
        }
    }

    #if os(iOS)
    private var pages: some View {
        NavigationStack(path: $path) {
            SettingsHome(activity: activity, busy: progress != nil)
                .navigationTitle("Settings").navigationBarTitleDisplayMode(.inline)
                .toolbar { done(escape) }
                .navigationDestination(for: String.self) { id in
                    AccountPage(id: id, progress: $progress).toolbar { done(nil) }
                }
        }
    }

    private func done(_ shortcut: KeyboardShortcut?) -> some ToolbarContent {
        ToolbarItem(placement: .confirmationAction) {
            Button("Done") { model.sheet = nil }.keyboardShortcut(shortcut)
        }
    }

    private struct AccountPage: View {
        @Environment(Workspace.self) private var model
        let id: String
        @Binding var progress: String?

        var body: some View {
            if let account = model.accounts.first(where: { $0.id == id }) {
                AccountSettings(account: account, progress: $progress)
                    .navigationTitle(Text(verbatim: account.shortName)).navigationBarTitleDisplayMode(.inline)
            }
        }
    }
    #else
    private var pages: some View {
        DesktopSettings(activity: activity, escape: escape, progress: $progress)
    }
    #endif
}

#if os(iOS)
private struct SettingsHome: View {
    @Environment(Workspace.self) private var model
    @AppStorage("markReadOnOpen") private var markReadOnOpen = true
    @AppStorage("leadingAction") private var leading = SwipeCommand.read
    @AppStorage("trailingAction") private var trailing = SwipeCommand.archive
    let activity: OpenActivitySession
    let busy: Bool
    @State private var presentingNotices = false
    @State private var presentingPairing = false
    @State private var showPairing = false

    var body: some View {
        Form {
            Section("Accounts") {
                ForEach(model.accounts) { account in
                    NavigationLink(value: account.id) { AccountSummary(account: account) }
                }
                SettingsAction("Add account") { model.sheet = .connect }
            }
            Section("Inbox") {
                PreviewLengthPicker()
                Toggle("Mark as read when opened", isOn: $markReadOnOpen)
                Picker("Swipe right", selection: $leading) { ForEach(SwipeCommand.swipeChoices) { Text($0.title).tag($0) } }
                Picker("Swipe left", selection: $trailing) { ForEach(SwipeCommand.swipeChoices) { Text($0.title).tag($0) } }
                OpenActivityEntry(session: activity, accountId: model.accountId)
            }
            Section("Sending") { UndoSendPicker() }
            if showPairing && model.pairing != nil {
                Section("Devices") { SettingsAction(PairingSettings.menuTitle) { presentingPairing = true } }
            }
            Section("Help") {
                Link("Privacy", destination: HelpPages.privacy)
                Link("Support", destination: HelpPages.support)
                SettingsAction("Third-party notices") { presentingNotices = true }
            }
        }
        .formStyle(.grouped).disabled(busy || model.working)
        .sheet(isPresented: $presentingNotices) { Notices() }
        .modifier(PairingVisibility(visible: $showPairing, presented: presentingPairing))
        .sheet(isPresented: $presentingPairing) {
            if let pairing = model.pairing { PairingSettings(center: pairing, accounts: model.accounts) }
        }
    }
}
#endif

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

struct SignatureSettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    @State private var text: String
    @State private var saving = false
    @State private var discarding = false
    @State private var failure: String?
    @FocusState private var editing: Bool

    init(account: MailAccount) {
        self.account = account
        _text = State(initialValue: account.signature)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Button("Cancel") {
                    if text == account.signature { dismiss() } else { discarding = true }
                }.keyboardShortcut(.cancelAction)
                Spacer()
                Button("Save") { save() }
                    .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill).keyboardShortcut(.defaultAction)
                    .disabled(text.utf8.count > 32_768 || text == account.signature)
            }
            Text("Signature").font(.title2.bold()).accessibilityAddTraits(.isHeader)
            Text(account.email).mailAddressLayout().foregroundStyle(.secondary)
            TextEditor(text: $text)
                .accessibilityLabel("Signature for \(account.email)")
                .font(.body).focused($editing)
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
        .mailPrompt("Discard changes?", isPresented: $discarding, titleVisibility: .visible) {
            MailPromptAction("Keep editing", role: .cancel) {}
            MailPromptAction("Discard changes", role: .destructive) { dismiss() }
        }
        #if os(macOS)
        .frame(width: 460, height: 360)
        .onAppear { editing = true }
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
