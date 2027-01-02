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
        .onAppear {
            if model.settingsGroup.count < 2, let id = model.syncSettingsAccount { path = [id] }
        }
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
    @State private var showingReleases = false
    @State private var presentingPairing = false
    @State private var showPairing = false

    var body: some View {
        Form {
            Section("Accounts") {
                ForEach(model.accountsInSettings) { account in
                    NavigationLink(value: account.id) { AccountSummary(account: account) }
                }
                if !model.isDemo {
                    SettingsAction("Add account") { model.sheet = .connect }
                }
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
            Section("Spoke \(ReleaseHistory.version)") {
                SettingsAction("What’s New") { showingReleases = true }
                #if !SPOKE_DEVELOPMENT && !SPOKE_TEST_HOST && !SPOKE_BENCHMARK && !SPOKE_CALLBACK_PROBE
                Link("View in App Store", destination: URL(string: "https://apps.apple.com/app/id6853884849")!)
                #endif
            }
            Section("Help") {
                Link("Privacy", destination: HelpPages.privacy)
                Link("Support", destination: HelpPages.support)
                SettingsAction("Third-party notices") { presentingNotices = true }
            }
        }
        .formStyle(.grouped).disabled(busy || model.working)
        .sheet(isPresented: $presentingNotices) { Notices() }
        .sheet(isPresented: $showingReleases) { ReleaseHistory() }
        .modifier(PairingVisibility(visible: $showPairing, presented: presentingPairing))
        .sheet(isPresented: $presentingPairing) {
            if let pairing = model.pairing { PairingSettings(center: pairing, accounts: model.accounts) }
        }
    }
}
#endif

struct AISettings: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dismiss) private var dismiss
    let account: MailAccount
    #if os(iOS)
    @State private var style = false
    #endif

    var body: some View {
        SheetFrame("AI settings", done: { dismiss() }) {
            #if os(macOS)
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text(verbatim: account.email)
                        .mailAddressLayout().foregroundStyle(MailColor.secondary).textSelection(.enabled)
                    AssistantPage(account: account, busy: model.working).id(account.id)
                }
                .padding(20)
            }
            #else
            Form {
                Section("Account") { Text(account.email).mailAddressLayout().textSelection(.enabled) }
                Section("On this device") {
                    AIToggles(account: account)
                    if model.enabledAI.contains(account.id) {
                        Button("Writing style and prepared replies…") {
                            model.forgetPrepared(for: account.id)
                            style = true
                        }
                    }
                }
                if !model.isDemo && EndpointClient.isOffered(for: account) {
                    Section(ModelServerControls.title(for: account)) { ModelServerControls(account: account) }
                }
            }.formStyle(.grouped)
            .sheet(isPresented: $style, onDismiss: {
                Task { await model.refreshPreparation(for: account.id) }
            }) { StyleSettings(account: account) }
            #endif
        }
    }
}

/// Turns the two built-in writing tools of one account on and off, in a form or on a settings page.
struct AIToggles: View {
    @Environment(Workspace.self) private var model
    let account: MailAccount
    var busy = false
    @State private var availability: DeviceModelError?
    @State private var checkedDevice = false
    @State private var updating = false
    @State private var erasing = false
    @State private var failure: String?

    private var device: Bool { model.deviceMailboxes.contains(account.id) }
    private var templates: Bool { model.enabledAI.contains(account.id) }

    var body: some View {
        option("Apple Intelligence", symbol: "apple.intelligence", details: deviceSummary,
               isOn: Binding(get: { device }, set: { on in
                   update { try await model.allowDevice(on, for: account.id) }
               }), disabled: busy || updating || !device && (!checkedDevice || availability != nil))
        .accessibilityIdentifier("ai.device")
        .task(id: account.id) {
            checkedDevice = false
            let issue = await DeviceModel().unavailableReason
            guard !Task.isCancelled else { return }
            availability = issue
            checkedDevice = true
        }
        option("Local templates", symbol: "doc.text", details: "Drafts and summaries without a model.",
               isOn: Binding(get: { templates }, set: { on in
                   if on { update { try await model.setLocal(true, for: account.id) } } else { erasing = true }
               }), disabled: busy || updating)
        .accessibilityIdentifier("ai.templates")
        .mailPrompt("Turn off local templates?", isPresented: $erasing, titleVisibility: .visible) {
            MailPromptAction("Turn off and erase style", role: .destructive) {
                update { try await model.setLocal(false, for: account.id) }
            }
            MailPromptAction("Cancel", role: .cancel) {}
        } message: {
            Text("This erases the writing style saved for \(account.email).").mailAddressLayout()
        }
        if let failure { ComposerNotice(symbol: "exclamationmark.triangle", text: failure, isProblem: true) }
    }

    private var deviceSummary: String {
        #if os(macOS)
        switch availability {
        case .unsupportedSystem: return "Requires macOS 26 or later."
        case .notEligible: return "Unavailable on this Mac."
        case .turnedOff: return "Turn on Apple Intelligence in System Settings."
        case .notReady: return "Model not ready. Connect to power and Wi-Fi."
        case nil: return "Draft and rewrite on this Mac."
        default: break
        }
        #endif
        return availability?.localizedDescription ?? "Drafts and rewrites on this device. Replies can use the open conversation, but not its attachments."
    }

    private func option(_ title: String, symbol: String, details: String,
                        isOn: Binding<Bool>, disabled: Bool) -> some View {
        #if os(macOS)
        Toggle(isOn: isOn) {
            AISettingsLabel(title: title, symbol: symbol, detail: details)
                .padding(.vertical, 9)
        }
        .toggleStyle(LayoutSwitch(keepsLabelVisible: true))
        .disabled(disabled)
        #else
        Toggle(isOn: isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(details).font(.callout).foregroundStyle(MailColor.secondary)
                    .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            }.frame(maxWidth: .infinity, alignment: .leading)
        }.disabled(disabled)
        #endif
    }

    private func update(_ change: @escaping @MainActor () async throws -> Void) {
        guard !updating else { return }
        updating = true
        failure = nil
        Task {
            defer { updating = false }
            do { try await change() } catch {
                let text = "Couldn’t update this account. Try again."
                failure = text
                AccessibilityNotification.Announcement(text).post()
            }
        }
    }
}

/// The model server of one account and the ways to set it up, in a form or on a settings page.
/// Reading the status contacts nobody, so it never says that a server is running.
struct ModelServerControls: View {
    @Environment(Workspace.self) private var model
    let account: MailAccount
    var busy = false
    var isPage = false
    @State private var saved: Endpoint.Saved?
    @State private var isLoaded = false
    @State private var problem: String?
    @State private var reads = 0
    @State private var start: Endpoint.Start?

    static func title(for account: MailAccount) -> String { "Model provider" }

    private var client: EndpointClient? {
        model.engine.map { EndpointClient(account: account, engine: $0, keys: model.access.endpointKeys) }
    }

    var body: some View {
        Group {
            #if os(macOS)
            if isPage, !account.sample {
                providerRow
            } else {
                status
            }
            #else
            status
            #endif
        }
        .task(id: reads) { await read() }
        .sheet(item: $start, onDismiss: { reads += 1 }) { start in
            if let client { EndpointSettings(client: client, provider: start.provider) }
        }
        if !isPage || account.sample {
            if isLoaded {
                ForEach(Endpoint.starts(for: account, isSetUp: saved != nil)) { item in
                    button(item.title, item.symbol) { start = item }
                }
            } else if problem != nil {
                button("Try again", "arrow.clockwise") { reads += 1 }
            }
        }
    }

    #if os(macOS)
    private var providerRow: some View {
        AISettingsLink(problem == nil ? "Model provider" : "Retry model provider",
                       symbol: problem == nil ? "server.rack" : "arrow.clockwise", detail: providerDetail) {
            if problem != nil {
                reads += 1
            } else {
                start = Endpoint.starts(for: account, isSetUp: saved != nil).first
            }
        }
        .disabled(busy || !isLoaded && problem == nil)
        .accessibilityIdentifier("ai.server")
    }

    private var providerDetail: String {
        if let problem { return problem }
        guard let saved else { return "Use an API key, Ollama or LM Studio" }
        guard saved.isUsable else { return Endpoint.unusable }
        let target = saved.route.target
        return "\(target.provider.title) · \(target.model)"
    }
    #endif

    private var status: some View {
        VStack(alignment: .leading, spacing: 4) {
            if let problem {
                ComposerNotice(symbol: "exclamationmark.triangle", text: problem, isProblem: true)
            } else if !isLoaded {
                ProgressView().controlSize(.small)
            } else if let saved {
                let route = saved.route
                Text(verbatim: "\(route.target.provider.title) · \(route.target.model)").fontWeight(.medium)
                Text(verbatim: route.target.baseUrl).font(.callout.monospaced())
                if saved.isUsable {
                    details("In the composer, choose Writing tools, then Ask a model.")
                    details(route.loopback ? EndpointSummary.localWarning : "Requests leave this device.")
                } else {
                    ComposerNotice(symbol: "exclamationmark.triangle", text: Endpoint.unusable, isProblem: true)
                }
            } else {
                details(EndpointSummary.introduction(for: account))
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .textSelection(.enabled)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("ai.server")
    }

    private func details(_ text: String) -> some View {
        Text(verbatim: text).font(.callout).foregroundStyle(MailColor.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private func button(_ title: String, _ symbol: String, action: @escaping () -> Void) -> some View {
        let button = Button(action: action) { Label(title, systemImage: symbol) }.disabled(busy)
        #if os(macOS)
        if isPage { button.buttonStyle(SettingsRowStyle()) } else { button }
        #else
        button
        #endif
    }

    private func read() async {
        guard let client else {
            problem = "Couldn’t open this account. Try again."
            return
        }
        do {
            let found = try await client.saved()
            guard !Task.isCancelled else { return }
            (saved, isLoaded, problem) = (found, true, nil)
        } catch {
            guard !Task.isCancelled else { return }
            (saved, isLoaded, problem) = (nil, false, Endpoint.explain(error, during: .settings))
        }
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
