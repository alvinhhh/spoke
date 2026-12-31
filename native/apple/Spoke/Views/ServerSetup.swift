import SwiftUI

enum ServerEntryField: Hashable {
    case email, password, smtpPassword
    case host(incoming: Bool), port(incoming: Bool), user(incoming: Bool)

    func nextServerField(advanced: Bool) -> Self? {
        switch self {
        case .host(let incoming) where advanced: return .port(incoming: incoming)
        case .port(let incoming) where advanced: return .user(incoming: incoming)
        case .host(incoming: true), .user(incoming: true): return .host(incoming: false)
        default: return nil
        }
    }
}

/// Show both credential destinations before unlocking the password field.
/// Going back to edit either one clears both credentials.
struct ServerSetup: View {
    @Environment(Workspace.self) private var model
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.colorScheme) private var scheme
    let existing: MailAccount?
    var routes: ConnectionRoutes?
    private var methods: ConnectionRoutes { routes ?? ConnectionRoutes { model.access.offersSignIn($0) } }
    @State private var email = ""
    @State private var addressRejected = false
    @State private var advanced = false
    @State private var suggested: MailProvider?
    @State private var showChoices = false
    @State private var signingInWith: MailProvider?
    @State private var settings: MailServerSettings?
    @State private var needsServerNames = false
    @State private var otherIncoming: MailServerSettings.IncomingDraft?
    @State private var connected: MailAccount?
    @State private var credentials = ServerSetupCredentials()
    @State private var reviewing = false
    @State private var issue: String?
    @State private var serverProblem: MailServerSettings.EntryProblem?
    @State private var loading = false
    @State private var task: Task<Void, Never>?
    @State private var operationID = UUID()
    @State private var connectionInProgress = false
    @FocusState private var focus: ServerEntryField?
    @State private var pendingField: ServerEntryField?

    private var busy: Bool { loading || model.working }
    private var retrying: Bool { connected != nil || (existing != nil && settings == nil) }
    @State private var editingAddress = false
    private var addressStep: Bool { existing == nil && connected == nil && (settings == nil || editingAddress) }
    private var firstAccount: Bool { model.sheet == .firstServer || (routes != nil && model.accounts.isEmpty) }
    private var choosing: Bool { addressStep && (suggested != nil || showChoices) }
    private var hasAlternative: Bool { !methods.providers.isEmpty }
    private var initialEntry: Bool { firstAccount && addressStep && !choosing }
    private var canGoBack: Bool {
        !busy && existing == nil && connected == nil && (choosing || !addressStep)
    }

    private var actionTitle: String {
        if retrying { return "Try again" }
        if addressStep || !reviewing { return "Continue" }
        return existing == nil ? "Connect" : "Sign in"
    }

    var body: some View {
        GeometryReader { bounds in
            ScrollView {
                VStack(spacing: 18) {
                    Group {
                        if let connected {
                            accountTitle("Account connected", connected.email)
                        } else if choosing {
                            providerChoice
                        } else if addressStep {
                            addressEntry(compact: bounds.size.height < 424)
                        } else if let bound = Binding($settings) {
                            if reviewing {
                                confirmation(bound.wrappedValue)
                            } else {
                                accountTitle("Mail servers", bound.wrappedValue.email)
                                if needsServerNames {
                                    Text("Ask your email provider for the server names, ports, and encryption settings.")
                                        .font(.callout).foregroundStyle(MailColor.secondary)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                ServerFields(server: bound, otherIncoming: $otherIncoming, advanced: $advanced,
                                             focus: $focus, pendingField: $pendingField,
                                             problem: serverProblem, submit: submitServerField)
                                    .onChange(of: settings) { serverProblem = nil }
                                    #if os(iOS)
                                    .toolbar {
                                        ToolbarItemGroup(placement: .keyboard) {
                                            if case .port(let incoming) = focus {
                                                Spacer()
                                                Button("Next") { submitServerField(.port(incoming: incoming)) }
                                            }
                                        }
                                    }
                                    #endif
                                    .task(id: busy ? nil : pendingField) {
                                        guard let field = pendingField else { return }
                                        // The password editor resigns as the host and port fields appear.
                                        await Task.yield()
                                        guard !Task.isCancelled, pendingField == field, !busy,
                                              !reviewing, !addressStep, connected == nil else { return }
                                        pendingField = nil
                                        focus = field
                                    }
                            }
                        } else if let existing {
                            accountTitle("Sign in again", existing.email)
                        }
                    }.disabled(busy)
                    actions
                }
                .modifier(SignInPresentation(viewport: bounds.size, firstAccount: firstAccount && addressStep,
                                             width: initialEntry ? 390 : addressStep ? 344 : 398, verticalPadding: addressStep ? 24 : 16))
            }
            .scrollBounceBehavior(.basedOnSize)
            #if os(iOS)
            .scrollDismissesKeyboard(.interactively)
            #endif
        }
        .foregroundStyle(MailColor.ink)
        .background((firstAccount && addressStep && scheme == .dark ? SignInStyle.night : MailColor.paper).ignoresSafeArea())
        #if os(macOS)
        .frame(minWidth: firstAccount ? nil : 455, idealWidth: 494,
               minHeight: firstAccount ? nil : 370, idealHeight: 565)
        #endif
        .interactiveDismissDisabled(busy)
        .onAppear {
            if let existing, settings == nil { loadSettings(existing) }
            else if addressStep { focus = .email }
        }
        .onDisappear {
            cancelOperation()
            credentials.clear()
        }
        .onChange(of: settings) { credentials.clear() }
        .onChange(of: model.signingIn) {
            if !model.signingIn { signingInWith = nil }
        }
        .onChange(of: existing) {
            cancelOperation()
            credentials = ServerSetupCredentials()
            suggested = nil
            showChoices = false
            signingInWith = nil
            addressRejected = false
            advanced = false
            settings = nil
            otherIncoming = nil
            connected = nil
            reviewing = false
            pendingField = nil
            editingAddress = false
            serverProblem = nil
            issue = nil
            if let existing { loadSettings(existing) }
            else { email = ""; focus = .email }
        }
    }

    // Changing the address must invalidate the previous server pair before
    // Return can use it, even when paste and submit arrive in the same frame.
    private var address: Binding<String> {
        Binding(get: { email }, set: { next in
            guard addressStep, !choosing, !busy, next != email else { return }
            email = next
            addressRejected = false
            advanced = false
            suggested = nil
            showChoices = false
            signingInWith = nil
            credentials = ServerSetupCredentials()
            otherIncoming = nil
            settings = nil
            reviewing = false
            issue = nil
        })
    }

    private func addressEntry(compact: Bool) -> some View {
        VStack(spacing: compact ? 16 : 26) {
            if firstAccount {
                SignInHeading(introduction: methods, compact: compact)
            } else {
                Text("Add account").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            }
            HStack(spacing: 12) {
                Image(systemName: "envelope").foregroundStyle(MailColor.secondary).accessibilityHidden(true)
                TextField("Email address", text: address)
                    .autocorrectionDisabled().focused($focus, equals: .email)
                    .accessibilityIdentifier("server-email")
                    #if os(iOS)
                    .textInputAutocapitalization(.never).keyboardType(.emailAddress).textContentType(.emailAddress)
                    #endif
                    .submitLabel(.continue)
                    .onSubmit(advance)
                    .task(id: !busy && issue != nil) {
                        // Wait for the field to become editable before asking for the keyboard.
                        guard !busy, issue != nil else { return }
                        await Task.yield()
                        guard !Task.isCancelled else { return }
                        focus = .email
                    }
            }
            .serverField(.email, $focus)
        }
    }

    private var providerChoice: some View {
        let available = methods.providers
        let choices = showChoices ? available : suggested.map { [$0] } ?? []
        let hint = email.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(spacing: 24) {
            VStack(spacing: 8) {
                if firstAccount { SignInHeading() }
                else { Text("Add account").font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader) }
                Text(verbatim: hint).mailAddressLayout().foregroundStyle(MailColor.secondary)
                    .multilineTextAlignment(.center).accessibilityIdentifier("setup-address")
            }
            VStack(spacing: 12) {
                ForEach(choices, id: \.self) { provider in
                    ConnectionPane.option("Sign in with \(provider.title)",
                        icon: Image(provider == .gmail ? "GoogleSignIn" : "MicrosoftSignIn").renderingMode(.original),
                        pending: model.signingIn && signingInWith == provider) {
                            guard !busy, choosing, available.contains(provider) else { return }
                            signingInWith = provider
                            model.signIn(provider, loginHint: hint)
                        }
                        .setupIdentifier("sign-in-\(provider.rawValue)")
                        .keyboardShortcut(!showChoices && !busy ? .defaultAction : nil)
                }
                if settings != nil {
                    ConnectionPane.option("Use IMAP or POP3", icon: Image(systemName: "envelope"), secondary: true) {
                        guard !busy, choosing else { return }
                        editingAddress = false
                        if !reviewing { pendingField = .host(incoming: true) }
                    }
                    .setupIdentifier("other-account")
                    .help("IMAP or POP3 with SMTP")
                } else if !showChoices && available.count > 1 {
                    Button("Other sign-in options") { showChoices = true }
                        .foregroundStyle(MailColor.accent).touchTarget().serverButton("setup-alternatives")
                }
            }
        }
    }

    private func accountTitle(_ title: String, _ address: String) -> some View {
        VStack(spacing: 6) {
            Text(title).font(.title2.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Text(verbatim: address).mailAddressLayout().foregroundStyle(MailColor.secondary)
                .multilineTextAlignment(.center).textSelection(.enabled)
        }
    }

    @ViewBuilder
    private func confirmation(_ value: MailServerSettings) -> some View {
        accountTitle(existing == nil ? "Connect account" : "Sign in again", value.email)
        VStack(alignment: .leading, spacing: 11) {
            destination(value.incomingDestination, incoming: true, email: value.email)
            ComposerRule()
            destination(value.smtpDestination, incoming: false, email: value.email)
        }
        .padding(14)
        .background(MailColor.sidebar, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        VStack(alignment: .leading, spacing: 10) {
            if !value.usesICloudServers || credentials.separateSMTP || existing != nil {
                Toggle(isOn: Binding(
                    get: { credentials.separateSMTP },
                    set: { credentials.selectSeparateSMTP($0); issue = nil }
                )) {
                    Text("Use a different password for sending")
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .toggleStyle(.switch).controlSize(.small)
                .touchTarget()
                .accessibilityIdentifier("server-separate-smtp-password")
                .accessibilityHint("Changing this clears the password fields.")
            }
            let passwordTitle = credentials.separateSMTP ? "Incoming app password" :
                (value.usesICloudServers ? "App-specific password" : "App password for both servers")
            SecureField("", text: passwordBinding($credentials.password))
                .focused($focus, equals: .password)
                .accessibilityIdentifier("server-password")
                .accessibilityHint(Text(verbatim: value.passwordDestinations(separateSMTP: credentials.separateSMTP)))
                .submitLabel(credentials.separateSMTP ? .next : .go)
                .onSubmit { submitPassword(.password, for: value) }
                .serverField(.password, $focus, caption: passwordTitle)
                .accessibilityLabel(passwordTitle)
            if credentials.separateSMTP {
                SecureField("", text: passwordBinding($credentials.outgoingPassword))
                    .accessibilityLabel("Outgoing app password")
                    .focused($focus, equals: .smtpPassword)
                    .accessibilityIdentifier("server-smtp-password")
                    .submitLabel(.go)
                    .onSubmit { submitPassword(.smtpPassword, for: value) }
                    .serverField(.smtpPassword, $focus, caption: "Outgoing app password")
            }
            if value.usesICloudServers, let help = URL(string: "https://support.apple.com/en-us/102654") {
                Link(destination: help) {
                    HStack(spacing: 4) {
                        Text("Create an iCloud app-specific password")
                        Image(systemName: "arrow.up.right").imageScale(.small).accessibilityHidden(true)
                    }.touchTarget()
                }.font(.callout).foregroundStyle(MailColor.accent)
            }
            if value.provider == .pop3 {
                Text("POP3 leaves mail on the server. Folders, read status, stars and drafts stay on this device.")
                    .font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .task(id: loading ? nil : credentials.entryID) {
            // Let the server field finish handling Return before handing off its editor.
            await Task.yield()
            guard !Task.isCancelled, !busy, reviewing, !addressStep, connected == nil else { return }
            focus = .password
        }
    }

    private func destination(_ server: MailServerSettings.Destination, incoming: Bool, email: String) -> some View {
        let direction = incoming ? "Incoming" : "Outgoing"
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 3))
            : AnyLayout(HStackLayout(alignment: .center, spacing: 10))
        return layout {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: "\(direction) · \(server.title)")
                    .font(.callout).foregroundStyle(MailColor.secondary)
                Text(verbatim: server.address).mailAddressLayout().fontWeight(.medium)
                    .textSelection(.enabled)
                if server.user != email {
                    Text(verbatim: "Username: \(server.user)").mailAddressLayout().font(.callout)
                        .foregroundStyle(MailColor.secondary).textSelection(.enabled)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            if existing == nil {
                Button { editServers(incoming: incoming) } label: {
                    Text("Edit").font(.callout.weight(.medium))
                        .padding(.horizontal, 6).frame(minHeight: 28).touchTarget()
                }
                .foregroundStyle(MailColor.accent)
                .serverButton(incoming ? "server-edit-incoming" : "server-edit-smtp")
                .accessibilityLabel(incoming ? "Edit incoming server" : "Edit outgoing server")
                .accessibilityHint("Editing servers clears the password fields.")
            }
        }
    }

    private var actions: some View {
        VStack(spacing: 12) {
            if let issue {
                Text(verbatim: issue).foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
                    #if os(macOS)
                    .desktopIdentifier("server-error")
                    #else
                    .accessibilityIdentifier("server-error")
                    #endif
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            if !choosing {
                Button(action: advance) {
                    HStack {
                        if busy { ProgressView().controlSize(.small) }
                        Text(model.signingIn ? "Signing in…" : actionTitle).fontWeight(.semibold)
                        if initialEntry && !busy {
                            Image(systemName: "arrow.right").font(.callout.weight(.semibold)).accessibilityHidden(true)
                        }
                    }
                    #if os(macOS)
                    .font(.system(size: 15))
                    #else
                    .font(.body)
                    #endif
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, minHeight: initialEntry ? 50 : 46)
                    .contentShape(Rectangle())
                }
                .buttonStyle(SignInStyle(primary: true, welcome: initialEntry))
                .keyboardShortcut(.defaultAction).disabled(!ready)
                .setupIdentifier("server-continue")
            }
            if !initialEntry {
                Button(action: goBack) {
                    if canGoBack {
                        Label("Back", systemImage: "chevron.left").touchTarget()
                    } else {
                        Text(model.signingIn ? "Cancel sign-in" : connected == nil ? "Cancel" : "Close").touchTarget()
                    }
                }
                .keyboardShortcut(.cancelAction)
                .foregroundStyle(MailColor.accent)
                .serverButton("setup-back")
            }
        }
    }

    private func goBack() {
        guard canGoBack else {
            if firstAccount && model.signingIn {
                if connectionInProgress {
                    task?.cancel()
                } else {
                    model.access.cancelSignIn()
                }
            } else {
                close()
            }
            return
        }
        let wasChoosing = choosing
        backToAddress()
        if !wasChoosing && hasAlternative {
            showChoices = true
            focus = nil
        } else {
            showChoices = false
            suggested = nil
            focus = .email
        }
    }

    private var ready: Bool {
        if busy || choosing { return false }
        if retrying { return issue != nil }
        if addressStep { return !addressRejected && !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if reviewing { return credentials.ready }
        return settings?.hasServerNames == true
    }

    private func advance() {
        guard ready else { return }
        if let connected {
            loading = true
            issue = nil
            let operation = beginOperation()
            task = Task {
                defer { if operationID == operation { loading = false } }
                await finish(connected, operation: operation)
            }
        } else if addressStep {
            focus = nil
            if settings == nil {
                lookup()
            } else {
                if hasAlternative {
                    showChoices = true
                } else {
                    if !reviewing { pendingField = .host(incoming: true) }
                    editingAddress = false
                }
            }
        } else if let settings {
            if reviewing { connect(settings); return }
            reviewServers(settings)
        } else if let existing {
            loadSettings(existing)
        }
    }

    private func reviewServers(_ settings: MailServerSettings, submitted: ServerEntryField? = nil) {
        let review = settings.trimmingServerNames
        let problem = review.firstProblem
        if let submitted, let next = submitted.nextServerField(advanced: advanced),
           problem?.field != submitted {
            pendingField = next
            return
        }
        serverProblem = problem
        if let problem {
            switch problem.field {
            case .user, .port: advanced = true
            default: break
            }
            pendingField = problem.field
            return
        }
        issue = nil
        focus = nil
        pendingField = nil
        self.settings = review
        credentials.clear()
        reviewing = true
    }

    // Read the latest binding after the editor commits Return.
    private func submitServerField(_ field: ServerEntryField) {
        let operation = operationID
        Task { @MainActor in
            guard operationID == operation, !busy, !addressStep, !reviewing,
                  connected == nil, let settings else { return }
            reviewServers(settings, submitted: field)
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
        if addressStep && model.signingIn { model.access.cancelSignIn() }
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

    private func editServers(incoming: Bool) {
        guard existing == nil, reviewing, !busy else { return }
        issue = nil
        credentials.clear()
        focus = nil
        advanced = true
        pendingField = .host(incoming: incoming)
        reviewing = false
    }

    private func backToAddress() {
        serverProblem = nil
        issue = nil
        credentials.clear()
        pendingField = nil
        editingAddress = true
        focus = .email
    }

    private func lookup() {
        guard ready, existing == nil, settings == nil else { return }
        credentials.clear()
        issue = nil
        loading = true
        let operation = beginOperation()
        let entered = email
        task = Task {
            defer { if operationID == operation { loading = false } }
            do {
                if model.engine == nil {
                    await model.openInbox(fromSetup: true)
                    guard !Task.isCancelled, operationID == operation, model.accounts.isEmpty else { return }
                }
                guard let engine = model.engine else { issue = "Couldn’t open the mail cache."; return }
                let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: entered))
                try Task.checkCancellation()
                guard operationID == operation, addressStep, email == entered else { return }
                switch methods.destination(for: route) {
                case .signIn(let provider):
                    suggested = provider
                case .manual, .choose:
                    guard let value = route.settings else { throw MailFailure(code: "invalid") }
                    needsServerNames = route.provider == nil && value.incomingHost.isEmpty && value.smtpHost.isEmpty
                    settings = value
                    otherIncoming = value.pop3Draft(route.pop3Settings)
                    reviewing = route.provider != nil && value.setupIssue == nil
                    showChoices = route.provider == nil && hasAlternative
                    editingAddress = showChoices
                    pendingField = reviewing || showChoices ? nil : .host(incoming: true)
                case .unavailable(let reason):
                    addressRejected = true
                    issue = reason
                }
            } catch {
                guard !Task.isCancelled, operationID == operation, addressStep, email == entered else { return }
                addressRejected = (error as? MailFailure)?.code == "invalid"
                issue = addressRejected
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

    private func submitPassword(_ field: ServerEntryField, for value: MailServerSettings) {
        guard !busy, reviewing, connected == nil, settings == value else { return }
        if credentials.needsIncomingPassword {
            issue = credentials.separateSMTP ? "Enter the incoming app password." : "Enter the app password."
            focus = .password
        } else if credentials.separateSMTP && field == .password {
            focus = .smtpPassword
        } else if !credentials.ready {
            issue = "Enter the outgoing app password."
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
                try Task.checkCancellation()
                let account = try await model.access.connect(value, password: secret, outgoingPassword: separateSecret,
                                                             engine: engine, existing: existing)
                await finish(account, operation: operation)
            } catch {
                guard !Task.isCancelled else { return }
                credentials.clear()
                switch (error as? MailFailure)?.code {
                case "unauthorized" where value.usesICloudServers:
                    issue = "iCloud rejected the sign-in. Check the usernames and use an app-specific password."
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

    private func finish(_ account: MailAccount, operation: UUID) async {
        if operationID == operation && firstAccount { model.sheet = .firstServer }
        // Once saved, a late Cancel must still open the inbox. A closed or replaced form
        // refreshes the account list without taking over navigation.
        do {
            try await Task { try await model.loadAccounts() }.value
        } catch {
            guard operationID == operation else { return }
            connected = account
            issue = "Signed in, but couldn’t reload the account list."
            return
        }
        guard operationID == operation else { return }
        model.syncIssues.removeValue(forKey: account.id)
        model.sheet = nil
        model.navigate(.inbox, account: account.id)
        model.refresh(intent: .automatic)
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
    var trimmingServerNames: Self {
        var copy = self
        copy.incomingHost = incomingHost.trimmingCharacters(in: .whitespacesAndNewlines)
        copy.smtpHost = smtpHost.trimmingCharacters(in: .whitespacesAndNewlines)
        return copy
    }

    var hasServerNames: Bool {
        !incomingHost.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        !smtpHost.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var usesICloudServers: Bool {
        provider == .imap && incomingHost.lowercased() == "imap.mail.me.com"
            && smtpHost.lowercased() == "smtp.mail.me.com"
    }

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
        let standard = incomingPort == defaultIncomingPort || (enabled && requiresImplicitTLS)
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
    var setupIssue: String? { firstProblem?.message }

    typealias EntryProblem = (field: ServerEntryField, message: String)

    var firstProblem: EntryProblem? {
        for incoming in [true, false] {
            let (name, host, port, user) = incoming
                ? (provider.title, incomingHost, incomingPort, username)
                : ("SMTP", smtpHost, smtpPort, smtpUsername)
            guard !host.isEmpty else { return (.host(incoming: incoming), "Enter the \(name) server name.") }
            let labels = host.split(separator: ".", omittingEmptySubsequences: false)
            guard host.utf8.count <= 253, labels.count > 1, labels.last?.contains(where: { $0.isLetter }) == true,
                  labels.allSatisfy({ label in
                      (1...63).contains(label.utf8.count) && label.first != "-" && label.last != "-"
                          && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
                  })
            else { return (.host(incoming: incoming), "Use a host name like mail.example.com for \(name), without a URL or port.") }
            // Match the engine's OAuth-only endpoints before displaying a password field.
            let normalized = host.lowercased()
            let signInHosts = ["gmail.com", "googlemail.com", "outlook.com", "office365.com",
                               "microsoftonline.com", "google.com", "googleapis.com"]
            if signInHosts.contains(where: { normalized == $0 || normalized.hasSuffix("." + $0) }) {
                return (.host(incoming: incoming), "Go back and sign in with Google or Microsoft for this server.")
            }
            guard (1...65535).contains(port) else {
                return (.port(incoming: incoming), "The \(name) port must be between 1 and 65535.")
            }
            guard !user.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  user.utf8.count <= 512, !user.unicodeScalars.contains(where: { $0.properties.generalCategory == .control })
            else { return (.user(incoming: incoming), "Check the \(name) username.") }
        }
        if let incomingEncryptionIssue { return (.port(incoming: true), incomingEncryptionIssue) }
        if smtpPort == 465 && startTls { return (.port(incoming: false), "Use TLS for SMTP port 465.") }
        if smtpPort == 587 && !startTls { return (.port(incoming: false), "Use STARTTLS for SMTP port 587.") }
        return nil
    }
}

private extension View {
    func setupIdentifier(_ id: String) -> some View {
        #if os(macOS)
        desktopIdentifier(id)
        #else
        accessibilityIdentifier(id)
        #endif
    }

    func serverButton(_ id: String) -> some View {
        #if os(macOS)
        buttonStyle(QuietButton()).desktopIdentifier(id)
        #else
        buttonStyle(.plain).accessibilityIdentifier(id)
        #endif
    }

    @ViewBuilder func serverMenu() -> some View {
        #if os(macOS)
        menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        #else
        self
        #endif
    }

    func serverField(_ field: ServerEntryField, _ focus: FocusState<ServerEntryField?>.Binding,
                     caption: String? = nil) -> some View {
        let focused = focus.wrappedValue == field
        return VStack(alignment: .leading, spacing: 3) {
            if let caption {
                Text(verbatim: caption).font(.caption.weight(.medium)).foregroundStyle(MailColor.secondary)
                    .accessibilityHidden(true).allowsHitTesting(false)
            }
            self.textFieldStyle(.plain)
            #if os(macOS)
                .font(.system(size: 15))
            #endif
        }
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 46)
            .background {
                Color.clear.contentShape(Rectangle()).onTapGesture { focus.wrappedValue = field }
                    .accessibilityHidden(true)
            }
            .overlay {
                RoundedRectangle(cornerRadius: 11, style: .continuous)
                    .strokeBorder(focused ? MailColor.ink : MailColor.secondary.opacity(0.4), lineWidth: focused ? 1.5 : 1)
                    .allowsHitTesting(false)
            }
    }
}

private struct ServerFields: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    @Binding var server: MailServerSettings
    @Binding var otherIncoming: MailServerSettings.IncomingDraft?
    @Binding var advanced: Bool
    @FocusState.Binding var focus: ServerEntryField?
    @Binding var pendingField: ServerEntryField?
    let problem: MailServerSettings.EntryProblem?
    let submit: (ServerEntryField) -> Void

    private var stackFields: Bool { typeSize >= .xxLarge }
    private var pair: AnyLayout {
        stackFields ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 10))
    }

    private var incomingProtocol: Binding<MailProvider> {
        Binding(get: { server.provider }, set: { next in
            guard next != server.provider else { return }
            otherIncoming = server.selectIncomingProtocol(next, restoring: otherIncoming)
        })
    }

    var body: some View {
        fields(incoming: true, host: $server.incomingHost, port: $server.incomingPort, user: $server.username,
               startTls: Binding(get: { server.incomingStartTls }, set: { server.selectIncomingStartTls($0) }))
        if advanced { ComposerRule() }
        fields(incoming: false, host: $server.smtpHost, port: $server.smtpPort, user: $server.smtpUsername,
               startTls: $server.startTls)
            .onChange(of: server.startTls) { _, start in
                if [465, 587].contains(server.smtpPort) { server.smtpPort = start ? 587 : 465 }
            }
        Button {
            pendingField = nil
            if advanced { focus = nil }
            advanced.toggle()
        } label: {
            HStack(spacing: 7) {
                Image(systemName: "chevron.right").font(.caption.weight(.semibold))
                    .rotationEffect(.degrees(advanced ? 90 : 0)).accessibilityHidden(true)
                Text("Usernames, ports and security").font(.callout.weight(.medium))
                Spacer(minLength: 0)
            }
            .foregroundStyle(MailColor.read)
            .touchTarget().contentShape(Rectangle())
        }
        .serverButton("server-advanced")
        .accessibilityValue(advanced ? "Expanded" : "Collapsed")
        .accessibilityHint("Ports, encryption and usernames")
    }

    private func menuLabel(_ value: String) -> some View {
        HStack(spacing: 5) {
            Text(verbatim: value)
            Image(systemName: "chevron.down").font(.caption.weight(.semibold)).accessibilityHidden(true)
        }
        .font(.callout.weight(.medium)).foregroundStyle(MailColor.read)
        .padding(.horizontal, 8).frame(minHeight: 26)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 7))
        .touchTarget()
    }

    private func errorMessage(_ message: String) -> some View {
        Text(verbatim: message)
            .font(.callout).foregroundStyle(.red)
            .fixedSize(horizontal: false, vertical: true)
            #if os(macOS)
            .desktopIdentifier("server-error")
            #else
            .accessibilityIdentifier("server-error")
            #endif
    }

    private func fields(incoming: Bool, host: Binding<String>, port: Binding<Int>,
                        user: Binding<String>, startTls: Binding<Bool>) -> some View {
        let name = incoming ? "Incoming" : "SMTP"
        let portText = Binding(
            get: { port.wrappedValue == 0 ? "" : String(port.wrappedValue) },
            set: { input in
                port.wrappedValue = input.utf8.allSatisfy { (48...57).contains($0) } ? Int(input) ?? 0 : 0
            }
        )
        return VStack(alignment: .leading, spacing: 10) {
            pair {
                HStack(spacing: 7) {
                    Text(incoming ? "Incoming" : "Outgoing").font(.headline).accessibilityAddTraits(.isHeader)
                    if incoming {
                        Menu {
                            Picker("Incoming protocol", selection: incomingProtocol) {
                                Text("IMAP").tag(MailProvider.imap)
                                Text("POP3").tag(MailProvider.pop3)
                            }
                        } label: { menuLabel(server.provider.title) }
                        .serverMenu().accessibilityLabel("Incoming protocol")
                        .accessibilityValue(server.provider.title)
                    } else {
                        Text("SMTP").foregroundStyle(MailColor.secondary)
                    }
                }
                if !stackFields { Spacer(minLength: 0) }
                let upgrade = incoming ? server.incomingUpgradeTitle : "STARTTLS"
                if advanced {
                    Menu {
                        Picker("\(name) encryption", selection: startTls) {
                            Text("TLS").tag(false)
                            Text(verbatim: upgrade).tag(true)
                        }
                    } label: { menuLabel(startTls.wrappedValue ? upgrade : "TLS") }
                    .serverMenu().accessibilityLabel("\(name) encryption")
                    .accessibilityValue(startTls.wrappedValue ? upgrade : "TLS")
                } else {
                    let security = startTls.wrappedValue ? upgrade : "TLS"
                    Button {
                        advanced = true
                        pendingField = .port(incoming: incoming)
                    } label: {
                        HStack(spacing: 5) {
                            Text(verbatim: "\(security) · \(portText.wrappedValue)").monospacedDigit()
                            Image(systemName: "chevron.right").font(.caption.weight(.semibold)).accessibilityHidden(true)
                        }
                        .font(.callout.weight(.medium)).foregroundStyle(MailColor.accent)
                        .padding(.horizontal, 6).frame(minHeight: 28).touchTarget()
                    }
                    .serverButton(incoming ? "server-port-incoming" : "server-port-smtp")
                    .accessibilityLabel(incoming ? "Edit incoming port" : "Edit outgoing port")
                    .accessibilityValue(Text(verbatim: "\(security), \(portText.wrappedValue)"))
                }
            }
            if let problem, problem.field == .host(incoming: incoming)
                || problem.field == .port(incoming: incoming)
                || (!advanced && problem.field == .user(incoming: incoming)) {
                errorMessage(problem.message)
            }
            pair {
                let example = incoming ? (server.provider == .pop3 ? "pop.example.com" : "imap.example.com") : "smtp.example.com"
                #if os(macOS)
                // AppKit brightens the inactive prompt until it looks like an entered server.
                let field = TextField("", text: host)
                    .background(alignment: .leading) {
                        if host.wrappedValue.isEmpty {
                            Text(verbatim: example).foregroundStyle(MailColor.secondary)
                                .lineLimit(1).allowsHitTesting(false).accessibilityHidden(true)
                        }
                    }
                #else
                let field = TextField("", text: host, prompt: Text(verbatim: example))
                #endif
                field.accessibilityLabel("\(name) server")
                    .focused($focus, equals: .host(incoming: incoming))
                    #if os(iOS)
                    .keyboardType(.URL)
                    #endif
                    .submitLabel(incoming || advanced ? .next : .continue)
                    .onSubmit { submit(.host(incoming: incoming)) }
                    .serverField(.host(incoming: incoming), $focus, caption: advanced ? "Server" : nil)
                if advanced {
                    TextField("", text: portText).accessibilityLabel("\(name) port")
                        .focused($focus, equals: .port(incoming: incoming))
                        #if os(iOS)
                        .keyboardType(.asciiCapableNumberPad)
                        #endif
                        .submitLabel(.next)
                        .onSubmit { submit(.port(incoming: incoming)) }
                        .serverField(.port(incoming: incoming), $focus, caption: "Port")
                        .frame(width: stackFields ? nil : 94)
                }
            }
            if advanced {
                if let problem, problem.field == .user(incoming: incoming) {
                    errorMessage(problem.message)
                }
                TextField("", text: user).accessibilityLabel("\(name) username")
                    .focused($focus, equals: .user(incoming: incoming))
                    .submitLabel(incoming ? .next : .continue)
                    .onSubmit { submit(.user(incoming: incoming)) }
                    .serverField(.user(incoming: incoming), $focus, caption: "Username")
                    #if os(macOS)
                    .desktopIdentifier(incoming ? "server-user-incoming" : "server-user-smtp")
                    #endif
            }
        }
        .autocorrectionDisabled()
        #if os(iOS)
        .textInputAutocapitalization(.never)
        #endif
    }
}
