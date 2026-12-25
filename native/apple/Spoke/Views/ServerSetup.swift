import SwiftUI

/// Show both credential destinations before unlocking the password field.
/// Going back to edit either one clears the previous credential.
struct ServerSetup: View {
    @Environment(Workspace.self) private var model
    let existing: MailAccount?
    @State private var email = ""
    @State private var settings: MailServerSettings?
    @State private var password = ""
    @State private var reviewing = false
    @State private var issue: String?
    @State private var loading = false
    @State private var task: Task<Void, Never>?
    @FocusState private var focus: Field?
    private enum Field { case email, password }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                if existing == nil && settings != nil {
                    Button(action: back) { Label("Back", systemImage: "chevron.left").labelStyle(.iconOnly) }
                        .buttonStyle(.borderless).frame(minWidth: 32, minHeight: 36).disabled(loading)
                }
                Text(existing != nil ? "Sign in again" : settings == nil ? "Other account" : reviewing ? "Connect account" : "Mail servers")
                    .font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Spacer()
                Button("Cancel", action: close).buttonStyle(.borderless).keyboardShortcut(.cancelAction)
            }.padding(.horizontal, 20).frame(minHeight: 54)
            Divider()
            Form {
                if let value = settings, reviewing {
                    Section {
                        Text(value.email).fontWeight(.medium).textSelection(.enabled)
                        destination(value.provider.title, host: value.incomingHost, port: value.incomingPort, user: value.username, tls: "TLS")
                        destination("SMTP", host: value.smtpHost, port: value.smtpPort, user: value.smtpUsername, tls: value.startTls ? "STARTTLS" : "TLS")
                    } footer: {
                        Text(value.provider == .pop3
                             ? "POP3 leaves mail on the server. Folders, read status, stars and drafts stay on this device."
                             : "Drafts stay on this device.")
                    }
                    Section {
                        SecureField("App password", text: $password).focused($focus, equals: .password)
                            .accessibilityIdentifier("server-password")
                            .onSubmit { if ready { connect(value) } }
                    } footer: {
                        Text("Use an app password issued by your provider. Spoke uses it for both servers above.")
                    }
                } else if let bound = Binding($settings) {
                    ServerFields(server: bound)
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
                }
                if let issue {
                    Section { Text(issue).foregroundStyle(.red).accessibilityIdentifier("server-error") }
                }
            }
            .formStyle(.grouped).disabled(loading)
            Divider()
            HStack {
                if loading { ProgressView().controlSize(.small) }
                Spacer()
                Button(reviewing ? "Connect" : "Continue") {
                    if let settings {
                        if reviewing { connect(settings) }
                        else { issue = nil; reviewing = true; focus = .password }
                    } else { lookup() }
                }
                .keyboardShortcut(.defaultAction).buttonStyle(.borderedProminent)
                .disabled(!ready).accessibilityIdentifier("server-continue")
            }.padding(16)
        }
        #if os(macOS)
        .frame(minWidth: 455, idealWidth: 494, minHeight: 445, idealHeight: 582)
        #endif
        .interactiveDismissDisabled(loading)
        .task {
            guard let existing, let engine = model.engine else { focus = .email; return }
            do {
                settings = try await engine.call(.init(op: "serverSettings", accountId: existing.id))
                reviewing = true
                focus = .password
            } catch { issue = "Couldn’t load the saved server settings. Reopen this account and try again." }
        }
        .onDisappear {
            task?.cancel()
            password = ""
        }
    }

    private func destination(_ name: String, host: String, port: Int, user: String, tls: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("\(name) · \(tls)").font(.caption).foregroundStyle(.secondary)
            Text(verbatim: "\(host):\(port)").font(.body.monospaced()).textSelection(.enabled)
            Text(verbatim: user).font(.callout).foregroundStyle(.secondary)
        }.fixedSize(horizontal: false, vertical: true)
    }

    private var ready: Bool {
        if loading || model.working { return false }
        guard let settings else { return existing == nil && !email.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if reviewing { return !password.isEmpty }
        return [settings.incomingHost, settings.username, settings.smtpHost, settings.smtpUsername]
            .allSatisfy { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            && (1...65535).contains(settings.incomingPort) && (1...65535).contains(settings.smtpPort)
    }

    private func close() {
        password = ""
        task?.cancel()
        if model.signingIn { model.access.cancelSignIn() }
        model.sheet = nil
    }

    private func back() {
        issue = nil
        password = ""
        if reviewing { reviewing = false }
        else { settings = nil; focus = .email }
    }

    private func lookup() {
        guard let engine = model.engine, ready else { return }
        issue = nil
        loading = true
        task = Task {
            defer { loading = false }
            do {
                let route: MailSettingsResult = try await engine.call(.init(op: "mailSettings", email: email))
                try Task.checkCancellation()
                if let provider = route.provider, !provider.isStandard {
                    model.signIn(provider)
                } else if let value = route.settings {
                    settings = value
                    reviewing = route.provider != nil
                    focus = reviewing ? .password : nil
                } else if route.restriction == "bridge" {
                    issue = "Proton Mail requires Bridge. Spoke can’t connect through Bridge yet."
                } else {
                    issue = "This provider doesn’t offer direct IMAP or POP3 access."
                }
            } catch is CancellationError { }
            catch { issue = "Enter a complete email address." }
        }
    }

    private func connect(_ value: MailServerSettings) {
        guard let engine = model.engine, ready else { return }
        let secret = password
        password = ""
        issue = nil
        loading = true
        model.working = true
        model.signingIn = true
        task = Task {
            defer { loading = false; model.working = false; model.signingIn = false }
            do {
                let account = try await model.access.connect(value, password: secret, engine: engine, existing: existing)
                // A user can close the sheet just after the credential was saved.
                // Finish updating the account list even if navigation was cancelled.
                try await Task { try await model.loadAccounts() }.value
                guard !Task.isCancelled else { return }
                model.syncIssues.removeValue(forKey: account.id)
                model.sheet = nil
                model.navigate(.inbox, account: account.id)
                model.refresh()
            } catch {
                guard !Task.isCancelled else { return }
                switch (error as? MailFailure)?.code {
                case "unauthorized": issue = "Sign-in failed. Check both usernames and generate a new app password."
                case "certificate": issue = "Can’t verify the server certificate. Check the server name and device clock."
                case "offline": issue = "Can’t reach the mail server. Check the host, port and connection."
                case "wrongAccount": issue = "These settings don’t match the connected account."
                case "invalid": issue = "Check the server names, ports and usernames."
                case "storage": issue = "Can’t save the app password. Unlock this device and try again."
                case "conflict": issue = "This account is refreshing. Try again when it finishes."
                case "cancelled": break
                default: issue = "Couldn’t establish a secure connection. Check the TLS settings and provider’s access rules."
                }
            }
        }
    }
}

private struct ServerFields: View {
    @Binding var server: MailServerSettings
    var body: some View {
        Section {
            Text(server.email).textSelection(.enabled)
            Picker("Incoming", selection: $server.provider) {
                Text("IMAP").tag(MailProvider.imap)
                Text("POP3").tag(MailProvider.pop3)
            }.pickerStyle(.segmented)
                .onChange(of: server.provider) { _, provider in
                    if [993, 995].contains(server.incomingPort) { server.incomingPort = provider == .pop3 ? 995 : 993 }
                    if provider == .pop3 && server.incomingHost.hasPrefix("imap.") {
                        server.incomingHost = ""
                    }
                }
        }
        Section("Incoming · TLS") {
            field("Server", $server.incomingHost)
            port($server.incomingPort)
            field("Username", $server.username)
        }
        Section("Outgoing · SMTP") {
            field("Server", $server.smtpHost)
            Picker("Encryption", selection: $server.startTls) {
                Text("TLS").tag(false)
                Text("STARTTLS").tag(true)
            }.onChange(of: server.startTls) { _, start in
                if [465, 587].contains(server.smtpPort) { server.smtpPort = start ? 587 : 465 }
            }
            port($server.smtpPort)
            field("Username", $server.smtpUsername)
        }
    }
    private func field(_ label: String, _ value: Binding<String>) -> some View {
        TextField(label, text: value).autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never).keyboardType(.asciiCapable)
            #endif
    }
    private func port(_ value: Binding<Int>) -> some View {
        TextField("Port", text: Binding(
            get: { value.wrappedValue == 0 ? "" : String(value.wrappedValue) },
            set: { input in value.wrappedValue = input.isEmpty ? 0 : (Int(input) ?? 0) }
        ))
        #if os(iOS)
        .keyboardType(.numberPad)
        #endif
    }
}
