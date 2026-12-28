import SwiftUI

/// Show both credential destinations before unlocking the password field.
/// Going back to edit either one clears both credentials.
struct ServerSetup: View {
    @Environment(Workspace.self) private var model
    let existing: MailAccount?
    @State private var email = ""
    @State private var settings: MailServerSettings?
    @State private var otherIncoming: MailServerSettings.IncomingDraft?
    @State private var connected: MailAccount?
    @State private var credentials = ServerSetupCredentials()
    @State private var reviewing = false
    @State private var issue: String?
    @State private var loading = false
    @State private var task: Task<Void, Never>?
    @State private var operationID = UUID()
    @State private var connectionInProgress = false
    @FocusState private var focus: Field?
    private enum Field { case email, password, smtpPassword }

    private var busy: Bool { loading || model.working }
    private var retrying: Bool { connected != nil || (existing != nil && settings == nil) }
    private var title: String {
        if connected != nil { return "Account connected" }
        if existing != nil { return "Sign in again" }
        if settings == nil { return "IMAP or POP3" }
        return reviewing ? "Connect account" : "Mail servers"
    }

    private var actionTitle: String {
        if retrying { return "Try again" }
        if !reviewing { return "Continue" }
        return existing == nil ? "Connect" : "Sign in"
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                if existing == nil && settings != nil && !reviewing {
                    Button(action: back) { Label("Back", systemImage: "chevron.left").labelStyle(.iconOnly) }
                        .buttonStyle(.borderless).frame(minWidth: 32, minHeight: 36).disabled(busy)
                }
                Text(title).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Spacer()
                Button(connected == nil ? "Cancel" : "Close", action: close).buttonStyle(.borderless).keyboardShortcut(.cancelAction)
            }.padding(.horizontal, 20).frame(minHeight: 54)
            Divider()
            Form {
                if let connected {
                    Section { Text(verbatim: connected.email).mailAddressLayout().textSelection(.enabled) }
                } else if let value = settings, reviewing {
                    Section {
                        Text(value.email).mailAddressLayout().fontWeight(.medium).textSelection(.enabled)
                        destination(value.incomingDestination)
                        destination(value.smtpDestination)
                    } footer: {
                        Text(value.provider == .pop3
                             ? "POP3 leaves mail on the server. Folders, read status, stars and drafts stay on this device."
                             : "Drafts stay on this device.")
                    }
                    Section {
                        Toggle("Separate SMTP password", isOn: Binding(
                            get: { credentials.separateSMTP },
                            set: {
                                credentials.selectSeparateSMTP($0)
                                issue = nil
                            }
                        ))
                        .accessibilityIdentifier("server-separate-smtp-password")
                        .accessibilityHint("Changing this clears the password fields.")
                        SecureField(credentials.separateSMTP ? "\(value.provider.title) app password" : "App password",
                                    text: passwordBinding($credentials.password))
                            .focused($focus, equals: .password)
                            .accessibilityIdentifier("server-password")
                            .submitLabel(credentials.separateSMTP ? .next : .go)
                            .onSubmit { submitPassword(.password, for: value) }
                        if credentials.separateSMTP {
                            SecureField("SMTP app password", text: passwordBinding($credentials.outgoingPassword))
                                .focused($focus, equals: .smtpPassword)
                                .accessibilityIdentifier("server-smtp-password")
                                .submitLabel(.go)
                                .onSubmit { submitPassword(.smtpPassword, for: value) }
                        }
                    } footer: {
                        Text(verbatim: value.passwordDestinations(separateSMTP: credentials.separateSMTP))
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .onChange(of: loading ? nil : credentials.entryID, initial: true) { _, entry in
                        if entry != nil { focus = .password }
                    }
                } else if let bound = Binding($settings) {
                    ServerFields(server: bound, otherIncoming: $otherIncoming)
                        .onChange(of: settings) { issue = nil }
                } else if existing == nil {
                    Section {
                        TextField("Email address", text: $email)
                            .autocorrectionDisabled().focused($focus, equals: .email)
                            .accessibilityIdentifier("server-email")
                            #if os(iOS)
                            .textInputAutocapitalization(.never).keyboardType(.emailAddress)
                            #endif
                            .onSubmit { if ready { lookup() } }
                    } footer: {
                        Text("For iCloud, Yahoo, Fastmail and other IMAP or POP3 accounts.")
                    }
                } else if let existing {
                    Section { Text(verbatim: existing.email).mailAddressLayout().textSelection(.enabled) }
                }
            }
            .formStyle(.grouped).disabled(busy)
            Divider()
            if let issue {
                Text(issue).foregroundStyle(.red).accessibilityIdentifier("server-error")
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 16).padding(.top, 12)
            }
            HStack {
                if busy {
                    ProgressView().controlSize(.small)
                } else if reviewing && existing == nil && connected == nil {
                    Button("Edit servers", action: back).accessibilityIdentifier("server-edit")
                }
                Spacer()
                Button(actionTitle, action: advance)
                    .keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
                    .disabled(!ready).accessibilityIdentifier("server-continue")
            }.padding(16)
        }
        #if os(macOS)
        .frame(minWidth: 455, idealWidth: 494, minHeight: 445, idealHeight: 582)
        #endif
        .interactiveDismissDisabled(busy)
        .onAppear {
            if let existing, settings == nil { loadSettings(existing) }
            else if settings == nil { focus = .email }
        }
        .onDisappear {
            cancelOperation()
            credentials.clear()
        }
        .onChange(of: settings) { credentials.clear() }
        .onChange(of: email) {
            credentials = ServerSetupCredentials()
            issue = nil
        }
        .onChange(of: existing) {
            cancelOperation()
            credentials = ServerSetupCredentials()
            settings = nil
            otherIncoming = nil
            connected = nil
            reviewing = false
            issue = nil
            if let existing { loadSettings(existing) }
            else { email = ""; focus = .email }
        }
    }

    private func destination(_ server: MailServerSettings.Destination) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: server.title).font(.caption).foregroundStyle(.secondary)
            Text(verbatim: server.address).mailAddressLayout().font(.body.monospaced()).textSelection(.enabled)
            Text(verbatim: server.user).font(.callout).foregroundStyle(.secondary)
        }.fixedSize(horizontal: false, vertical: true)
    }

    private var ready: Bool {
        if busy { return false }
        if retrying { return issue != nil }
        if reviewing { return credentials.ready }
        return settings != nil || !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private func advance() {
        guard ready else { return }
        if let connected {
            loading = true
            issue = nil
            let operation = beginOperation()
            task = Task {
                defer { if operationID == operation { loading = false } }
                await finish(connected)
            }
        } else if let settings {
            if reviewing { connect(settings); return }
            issue = settings.setupIssue
            guard issue == nil else { return }
            credentials.clear()
            reviewing = true
        } else if let existing {
            loadSettings(existing)
        } else {
            lookup()
        }
    }

    private func loadSettings(_ account: MailAccount) {
        guard !loading else { return }
        credentials.clear()
        guard let engine = model.engine else { issue = "Couldn’t open the mail cache."; return }
        issue = nil
        loading = true
        let operation = beginOperation()
        task = Task {
            defer { if operationID == operation { loading = false } }
            do {
                let saved: MailServerSettings = try await engine.call(.init(op: "serverSettings", accountId: account.id))
                try Task.checkCancellation()
                guard saved.email == account.email, saved.provider == account.provider, saved.provider.isStandard else {
                    issue = "These settings don’t match the account. Reopen it in Settings."
                    return
                }
                if let problem = saved.incomingEncryptionIssue {
                    issue = problem
                    return
                }
                let separate = try await model.access.usesSeparateSMTPPassword(for: account, settings: saved)
                try Task.checkCancellation()
                guard operationID == operation else { return }
                credentials = ServerSetupCredentials(separateSMTP: separate)
                settings = saved
                reviewing = true
            } catch {
                guard !Task.isCancelled else { return }
                switch (error as? MailFailure)?.code {
                case "storage": issue = "Can’t read the saved sign-in. Unlock this device and try again."
                case "wrongAccount": issue = "These settings don’t match the account. Reopen it in Settings."
                default: issue = "Couldn’t load the saved mail servers for \(account.email)."
                }
            }
        }
    }

    private func close() {
        credentials.clear()
        cancelOperation()
        model.sheet = nil
    }

    private func beginOperation() -> UUID {
        operationID = UUID()
        return operationID
    }

    private func cancelOperation() {
        operationID = UUID()
        task?.cancel()
        task = nil
        loading = false
        if connectionInProgress {
            model.access.cancelSignIn()
            connectionInProgress = false
        }
    }

    private func back() {
        issue = nil
        credentials.clear()
        focus = nil
        if reviewing { reviewing = false }
        else { settings = nil; otherIncoming = nil; focus = .email }
    }

    private func lookup() {
        guard ready, existing == nil, settings == nil else { return }
        credentials.clear()
        guard let engine = model.engine else { issue = "Couldn’t open the mail cache."; return }
        issue = nil
        loading = true
        let operation = beginOperation()
        task = Task {
            defer { if operationID == operation { loading = false } }
            do {
                let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: email))
                try Task.checkCancellation()
                if let provider = route.provider, !provider.isStandard {
                    guard model.access.offersSignIn(provider) else {
                        issue = "This address requires \(provider.title) sign-in, which is unavailable in this build."
                        return
                    }
                    model.signIn(provider)
                } else if route.restriction == nil, let value = route.settings, value.provider.isStandard {
                    settings = value
                    otherIncoming = value.pop3Draft(route.pop3Settings)
                    reviewing = route.provider != nil && value.setupIssue == nil
                    focus = nil
                } else if route.restriction == "bridge" {
                    issue = "Proton Mail requires Bridge. Spoke can’t connect through Bridge yet."
                } else {
                    issue = "This provider doesn’t offer direct IMAP or POP3 access."
                }
            } catch {
                guard !Task.isCancelled else { return }
                issue = (error as? MailFailure)?.code == "invalid"
                    ? "Enter a complete email address."
                    : "Couldn’t look up the mail settings. Try again."
            }
        }
    }

    private func passwordBinding(_ text: Binding<String>) -> Binding<String> {
        // A dismissed field can finish editing after the passwords have been cleared.
        let entry = credentials.entryID
        return Binding(get: { text.wrappedValue }, set: { input in
            guard reviewing, !busy, connected == nil, entry == credentials.entryID else { return }
            text.wrappedValue = input
            issue = nil
        })
    }

    private func submitPassword(_ field: Field, for value: MailServerSettings) {
        guard !busy, reviewing, connected == nil, settings == value else { return }
        if credentials.needsIncomingPassword {
            issue = credentials.separateSMTP ? "Enter the \(value.provider.title) app password." : "Enter the app password."
            focus = .password
        } else if credentials.separateSMTP && field == .password {
            focus = .smtpPassword
        } else if !credentials.ready {
            issue = "Enter the SMTP app password."
            focus = .smtpPassword
        } else {
            connect(value)
        }
    }

    private func connect(_ value: MailServerSettings) {
        guard ready, reviewing, connected == nil, value == settings else { return }
        guard let (secret, separateSecret) = credentials.take() else { return }
        focus = nil
        guard let engine = model.engine else {
            issue = "Couldn’t open the mail cache."
            return
        }
        issue = nil
        loading = true
        model.working = true
        model.signingIn = true
        connectionInProgress = true
        let operation = beginOperation()
        task = Task {
            defer {
                if operationID == operation { loading = false }
                connectionInProgress = false
                model.working = false
                model.signingIn = false
            }
            do {
                let account = try await model.access.connect(value, password: secret, outgoingPassword: separateSecret,
                                                             engine: engine, existing: existing)
                await finish(account)
            } catch {
                guard !Task.isCancelled else { return }
                credentials.clear()
                switch (error as? MailFailure)?.code {
                case "unauthorized": issue = credentials.separateSMTP
                    ? "Sign-in failed. Check both usernames and app passwords."
                    : "Sign-in failed. Check the usernames and app password."
                case "denied": issue = "The server refused access. Check that your provider allows \(value.provider.title) and SMTP."
                case "rateLimited": issue = "Too many sign-in attempts. Wait before trying again."
                case "certificate": issue = "Can’t verify the server certificate. Check the server name and device clock."
                case "offline": issue = "Can’t reach the mail server. Check the host, port and connection."
                case "wrongAccount": issue = existing == nil
                    ? "These servers don’t match the saved account. Open Settings and choose Sign in again."
                    : "These settings don’t match the account. Reopen it in Settings."
                case "invalid": issue = credentials.separateSMTP
                    ? "Check both app passwords and server settings."
                    : "Check the app password and server settings."
                case "unavailable": issue = "These servers don’t support this sign-in method. Check your provider’s mail settings."
                case "storage": issue = "Can’t save the sign-in. Unlock this device and try again."
                case "conflict": issue = "This account is refreshing. Try again when it finishes."
                case "cancelled": issue = "The connection timed out. Try again."
                default: issue = "Couldn’t establish a secure connection. Check the TLS settings and provider’s access rules."
                }
            }
        }
    }

    private func finish(_ account: MailAccount) async {
        // The sign-in is saved. Refresh the list even if the sheet closed during sign-in.
        do {
            try await Task { try await model.loadAccounts() }.value
        } catch {
            guard !Task.isCancelled else { return }
            connected = account
            issue = "Signed in, but couldn’t reload the account list."
            return
        }
        guard !Task.isCancelled else { return }
        model.syncIssues.removeValue(forKey: account.id)
        model.sheet = nil
        model.navigate(.inbox, account: account.id)
        model.refresh()
    }
}

// Credentials live only in this form's state, never in server settings or restoration.
struct ServerSetupCredentials {
    let entryID = UUID()
    var password = ""
    var outgoingPassword = ""
    let separateSMTP: Bool

    init(separateSMTP: Bool = false) {
        self.separateSMTP = separateSMTP
    }

    var needsIncomingPassword: Bool {
        password.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var ready: Bool {
        !needsIncomingPassword
            && (!separateSMTP || !outgoingPassword.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
    }

    mutating func selectSeparateSMTP(_ enabled: Bool) {
        guard enabled != separateSMTP else { return }
        self = Self(separateSMTP: enabled)
    }

    mutating func clear() {
        self = Self(separateSMTP: separateSMTP)
    }

    mutating func take() -> (password: String, outgoingPassword: String?)? {
        defer { clear() }
        guard ready else { return nil }
        return (password, separateSMTP ? outgoingPassword : nil)
    }
}

extension MailServerSettings {
    struct Destination: Equatable {
        let title, address, user: String
    }

    var incomingUpgradeTitle: String { provider == .pop3 ? "STARTTLS (STLS)" : "STARTTLS" }

    var incomingDestination: Destination {
        Destination(title: "\(provider.title) · \(incomingStartTls ? incomingUpgradeTitle : "TLS")",
                    address: "\(incomingHost):\(incomingPort)", user: username)
    }

    var smtpDestination: Destination {
        Destination(title: "SMTP · \(startTls ? "STARTTLS" : "TLS")",
                    address: "\(smtpHost):\(smtpPort)", user: smtpUsername)
    }

    func passwordDestinations(separateSMTP: Bool) -> String {
        if separateSMTP {
            return "Spoke sends the \(provider.title) password to \(incomingDestination.address) and the SMTP password to \(smtpDestination.address)."
        }
        return "Spoke sends the same app password to \(incomingDestination.address) and \(smtpDestination.address)."
    }

    private var defaultIncomingPort: Int {
        if provider == .pop3 { return incomingStartTls ? 110 : 995 }
        return incomingStartTls ? 143 : 993
    }

    private var requiresImplicitTLS: Bool { incomingPort == 993 || incomingPort == 995 }

    mutating func selectIncomingStartTls(_ enabled: Bool) {
        guard enabled != incomingStartTls else { return }
        let standard = incomingPort == defaultIncomingPort || requiresImplicitTLS
        incomingStartTls = enabled
        if standard { incomingPort = defaultIncomingPort }
    }

    // Keep the two incoming forms independent. Outgoing edits are shared.
    struct IncomingDraft {
        let provider: MailProvider
        let email, host, user: String
        let port: Int
        let startTls: Bool

        init(_ value: MailServerSettings) {
            provider = value.provider
            email = value.email
            host = value.incomingHost
            user = value.username
            port = value.incomingPort
            startTls = value.incomingStartTls
        }
    }

    func pop3Draft(_ candidate: MailServerSettings?) -> IncomingDraft? {
        guard provider == .imap, let candidate, candidate.provider == .pop3,
              candidate.email == email, candidate.setupIssue == nil else { return nil }
        return IncomingDraft(candidate)
    }

    mutating func selectIncomingProtocol(_ next: MailProvider, restoring draft: IncomingDraft?) -> IncomingDraft {
        let previous = IncomingDraft(self)
        provider = next
        if let draft, draft.provider == next, draft.email == email {
            incomingHost = draft.host
            incomingStartTls = draft.startTls
            incomingPort = draft.port
            username = draft.user
        } else {
            incomingHost = ""
            incomingStartTls = false
            incomingPort = defaultIncomingPort
            username = email
        }
        return previous
    }

    var incomingEncryptionIssue: String? {
        if incomingStartTls && requiresImplicitTLS {
            return "Use TLS for \(provider.title) port \(incomingPort)."
        }
        return nil
    }

    // Catch entry mistakes before asking for a password. The engine enforces provider restrictions.
    var setupIssue: String? {
        for (name, host, port, user) in [(provider.title, incomingHost, incomingPort, username),
                                         ("SMTP", smtpHost, smtpPort, smtpUsername)] {
            guard !host.isEmpty else { return "Enter the \(name) server name." }
            let labels = host.split(separator: ".", omittingEmptySubsequences: false)
            guard host.utf8.count <= 253, labels.count > 1, labels.last?.contains(where: { $0.isLetter }) == true,
                  labels.allSatisfy({ label in
                      (1...63).contains(label.utf8.count) && label.first != "-" && label.last != "-"
                          && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
                  })
            else { return "Use a host name like mail.example.com for \(name), without a URL or port." }
            guard (1...65535).contains(port) else { return "The \(name) port must be between 1 and 65535." }
            guard !user.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  user.utf8.count <= 512, !user.unicodeScalars.contains(where: { $0.properties.generalCategory == .control })
            else { return "Check the \(name) username." }
        }
        if let incomingEncryptionIssue { return incomingEncryptionIssue }
        if smtpPort == 465 && startTls { return "Use TLS for SMTP port 465." }
        if smtpPort == 587 && !startTls { return "Use STARTTLS for SMTP port 587." }
        return nil
    }
}

private struct ServerFields: View {
    @Binding var server: MailServerSettings
    @Binding var otherIncoming: MailServerSettings.IncomingDraft?

    private var incomingProtocol: Binding<MailProvider> {
        Binding(get: { server.provider }, set: { next in
            guard next != server.provider else { return }
            otherIncoming = server.selectIncomingProtocol(next, restoring: otherIncoming)
        })
    }

    var body: some View {
        Section {
            Text(server.email).mailAddressLayout().textSelection(.enabled)
            Picker("Incoming", selection: incomingProtocol) {
                Text("IMAP").tag(MailProvider.imap)
                Text("POP3").tag(MailProvider.pop3)
            }.pickerStyle(.segmented)
                .accessibilityLabel("Incoming protocol")
        }
        Section("Incoming") {
            field("Server", $server.incomingHost).accessibilityLabel("Incoming server")
            Picker("Encryption", selection: Binding(
                get: { server.incomingStartTls }, set: { server.selectIncomingStartTls($0) }
            )) {
                Text("TLS").tag(false)
                Text(verbatim: server.incomingUpgradeTitle).tag(true)
            }.accessibilityLabel("Incoming encryption")
            port($server.incomingPort).accessibilityLabel("Incoming port")
            field("Username", $server.username).accessibilityLabel("Incoming username")
        }
        Section("Outgoing · SMTP") {
            field("Server", $server.smtpHost).accessibilityLabel("SMTP server")
            Picker("Encryption", selection: $server.startTls) {
                Text("TLS").tag(false)
                Text("STARTTLS").tag(true)
            }
            .accessibilityLabel("SMTP encryption")
            .onChange(of: server.startTls) { _, start in
                if [465, 587].contains(server.smtpPort) { server.smtpPort = start ? 587 : 465 }
            }
            port($server.smtpPort).accessibilityLabel("SMTP port")
            field("Username", $server.smtpUsername).accessibilityLabel("SMTP username")
        }
    }
    private func field(_ label: String, _ value: Binding<String>) -> some View {
        #if os(iOS)
        LabeledContent(label) {
            TextField(label, text: value, prompt: Text("")).labelsHidden().multilineTextAlignment(.trailing)
                .autocorrectionDisabled().textInputAutocapitalization(.never).keyboardType(.asciiCapable)
        }
        #else
        TextField(label, text: value).autocorrectionDisabled()
        #endif
    }
    private func port(_ value: Binding<Int>) -> some View {
        let text = Binding(
            get: { value.wrappedValue == 0 ? "" : String(value.wrappedValue) },
            set: { input in value.wrappedValue = input.isEmpty ? 0 : (Int(input) ?? 0) }
        )
        #if os(iOS)
        return LabeledContent("Port") {
            TextField("Port", text: text, prompt: Text("")).labelsHidden().multilineTextAlignment(.trailing).keyboardType(.numberPad)
        }
        #else
        return TextField("Port", text: text)
        #endif
    }
}
