#if os(iOS)
import SwiftUI

/// The paired computer, and the mailboxes that may ask it for text.
struct PhonePairingView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var model: PhonePairing
    @State private var removing: Pairing.Device?
    @State private var isTurningOff = false
    @State private var isCameraInterrupted = false
    /// Spoke may be in the app switcher now, which keeps a picture of it.
    @State private var isInactive = false
    @AccessibilityFocusState private var isPromptFocused: Bool

    init(center: PairingCenter, accounts: [MailAccount]) {
        _model = State(initialValue: PhonePairing(center: center, accounts: accounts, camera: CodeScanner.askForCamera))
    }

    var body: some View {
        SheetFrame("Paired computer", done: { dismiss() }) {
            if model.page == .scanning {
                scanner
            } else {
                Form {
                    if let notice = model.notice { Section { row(notice) } }
                    page
                }
                .formStyle(.grouped)
            }
        }
        .onAppear(perform: model.open)
        .onDisappear(perform: model.close)
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.willResignActiveNotification)) { _ in isInactive = true }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in isInactive = false }
        .interactiveDismissDisabled(isPairing)
        .onChange(of: model.page) { _, page in if case .confirm = page { isPromptFocused = true } }
        .announcing(spoken)
        .confirmationDialog(removing.map { "Remove \($0.title)?" } ?? "",
                            isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible, presenting: removing) { device in
            Button("Remove computer", role: .destructive) { model.remove(device) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("This ends open requests." + (model.allowsSetup && isAnyMailboxOn ? " Mailboxes that are turned on stay on for the next computer." : ""))
        }
        .confirmationDialog("Turn off pairing?", isPresented: $isTurningOff, titleVisibility: .visible) {
            Button("Turn off", role: .destructive, action: model.turnOff)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes the computer, turns off pairing for every mailbox and ends open requests.")
        }
    }

    /// The choice for a mailbox outlasts the computer that it was made for.
    private var isAnyMailboxOn: Bool { model.allowed.values.contains(true) }

    private var isPairing: Bool {
        switch model.page {
        case .connecting, .confirm: return true
        case .loading, .broken, .off, .ready, .scanning: return false
        }
    }

    /// What VoiceOver says when it changes.
    private var spoken: String? {
        if let notice = model.notice { return notice.text }
        switch model.page {
        case .scanning: return isCameraInterrupted ? "The camera isn’t available right now" : "Point the camera at the code on your computer"
        case .connecting: return "Code found. Connecting"
        case .confirm: return model.isApproving ? "Waiting for your computer" : "Check the computer and code"
        case .loading, .broken, .off, .ready: return nil
        }
    }

    private func row(_ notice: Pairing.Notice) -> some View {
        ComposerNotice(symbol: notice.isProblem ? "exclamationmark.triangle" : "info.circle", text: notice.text, isProblem: notice.isProblem) {
            if model.isCameraDenied {
                Button("Open Settings") { URL(string: UIApplication.openSettingsURLString).map { openURL($0) } }
            } else if model.canTryAgain {
                Button("Try again", action: model.tryAgain)
            }
        }
    }

    // MARK: Pages

    @ViewBuilder private var page: some View {
        switch model.page {
        case .loading, .scanning:
            ProgressView().frame(maxWidth: .infinity)
        case .broken:
            Section {
                Button("Try again", action: model.load)
                Button("Turn off pairing…", role: .destructive) { isTurningOff = true }
            }
            .disabled(model.isBusy)
        case .off:
            Section {
                if model.allowsSetup {
                    Text("A Mac or Windows PC on the same network can draft replies to sample mail. Review each request on both devices.")
                        .fixedSize(horizontal: false, vertical: true)
                    Button("Turn on pairing", action: model.turnOn)
                } else if !model.hasLeftovers {
                    Text("Pairing is off.")
                }
                if model.hasLeftovers { Button("Erase again", action: model.turnOff) }
            }
            .disabled(model.isBusy)
        case .ready:
            Group {
                computer
                if model.allowsSetup && model.computer != nil { mailboxes }
                Section { Button("Turn off pairing…", role: .destructive) { isTurningOff = true } }
            }
            .disabled(model.isBusy)
        case .connecting:
            Section { PairingWait(text: "Connecting to your computer…", onStop: model.cancel) }
        case .confirm(let prompt):
            confirmation(prompt)
        }
    }

    private var computer: some View {
        Section {
            if let device = model.computer {
                VStack(alignment: .leading, spacing: 2) {
                    DeviceName(device: device)
                    Text("Paired \(device.pairedDate.formatted(date: .abbreviated, time: .shortened))").quiet()
                }
                if model.allowsSetup {
                    connection
                    Button("Pair another computer", action: model.scan)
                }
                Button("Remove computer…", role: .destructive) { removing = device }
            } else if model.allowsSetup {
                Button("Scan code", systemImage: "qrcode.viewfinder", action: model.scan)
            }
            if !model.allowsSetup && model.computer == nil && model.unsaved == nil { Text("No paired computer").quiet() }
            if let device = model.unsaved { Button("Finish removing \(device.title)") { model.remove(device) } }
        } header: {
            Text("Computer")
        } footer: {
            if model.allowsSetup && model.computer == nil { Text("On your computer, open Paired phones in Spoke’s settings and show a code.") }
        }
    }

    private var connection: some View {
        HStack(spacing: 12) {
            if model.isChecking {
                ProgressView()
                Text("Checking the connection…").font(.callout)
            } else {
                Label {
                    Text(connectionText).font(.callout).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: model.reachability == .online ? "checkmark.circle" : "exclamationmark.circle")
                        .foregroundStyle(model.reachability == .online ? MailColor.secondary : .orange)
                }
                Spacer(minLength: 0)
                Button("Check", action: model.checkConnection).buttonStyle(.bordered).touchSized()
                    .accessibilityLabel("Check the connection")
            }
        }
    }

    private var connectionText: String {
        switch model.reachability {
        case .online: return "Connected"
        case .offline: return "Not reachable. Start listening in Paired phones on your computer, on the same network."
        case .refused: return "Your computer removed this phone. Remove it here as well, then pair again."
        case .wrongDevice: return "Another device answered at this address. Check your network, or pair again."
        case .notPaired, nil: return "Couldn’t check the connection."
        }
    }

    private var mailboxes: some View {
        Section {
            if model.mailboxes.isEmpty { Text("Only sample mailboxes can use this for now.").quiet() }
            ForEach(model.mailboxes) { account in
                Toggle(isOn: Binding(get: { model.allowed[account.id] ?? false }, set: { model.allow($0, account) })) {
                    Text(verbatim: account.shortName)
                    Text(verbatim: account.email).font(.callout).foregroundStyle(MailColor.secondary)
                }
                .disabled(model.allowed[account.id] == nil)
            }
        } header: {
            Text("Mailboxes that can ask")
        } footer: {
            Text(PairedWriter.disclosure + " Turning a mailbox off ends its open requests.")
        }
    }

    // MARK: Pairing

    private var scanner: some View {
        VStack(spacing: 16) {
            CodeScanner(onCode: model.found, onInterruption: { isCameraInterrupted = $0 })
                .overlay {
                    if isCameraInterrupted {
                        Text("The camera isn’t available right now.").font(.callout).padding()
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: 12))
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("Camera")
                .accessibilityHint("Point it at the code on your computer")
            Text("Point the camera at the code in Paired phones on your computer.").quiet().multilineTextAlignment(.center)
            Button("Cancel", action: model.cancel).buttonStyle(.bordered).touchSized()
        }
        .padding()
        .onAppear { isCameraInterrupted = false }
    }

    @ViewBuilder private func confirmation(_ prompt: Pairing.DesktopPrompt) -> some View {
        Section {
            LabeledContent("Computer") { Text(verbatim: prompt.name) }
            if let old = prompt.replaces {
                ComposerNotice(symbol: "arrow.triangle.2.circlepath", text: "This phone will forget \(old.title).")
            }
        } header: {
            Text("Pair with this computer?").accessibilityAddTraits(.isHeader).accessibilityFocused($isPromptFocused)
        } footer: {
            if isAnyMailboxOn { Text("Mailboxes that are turned on can then ask this computer. You still approve each request.") }
        }
        Section {
            digits(prompt.code)
        } header: {
            Text("Type these digits on your computer")
        } footer: {
            Text("Only pair if your own computer asks for them.")
        }
        Section {
            if model.isApproving {
                PairingWait(text: "Waiting for your computer…", onStop: model.cancel)
            } else {
                WrappingLayout(spacing: 8) {
                    Button("Pair") { model.confirm(prompt) }.buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                    Button("Cancel", action: model.cancel).buttonStyle(.bordered)
                }
                .touchSized()
            }
        }
    }

    /// Two groups of three. Not in the picture that the app switcher takes.
    private func digits(_ code: String) -> some View {
        Text(verbatim: isInactive ? "••• •••" : "\(code.prefix(3)) \(code.dropFirst(3))")
            .font(.system(.largeTitle, design: .monospaced).weight(.semibold))
            .lineLimit(1).minimumScaleFactor(0.5)
            .frame(maxWidth: .infinity)
            .accessibilityLabel(isInactive ? Text("Hidden") : Text(verbatim: code).speechSpellsOutCharacters())
    }
}
#endif
