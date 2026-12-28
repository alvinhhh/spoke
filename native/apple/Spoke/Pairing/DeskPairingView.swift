#if os(macOS)
import SwiftUI

/// Paired phones, and what they ask for. Spoke listens only while this is open and in sight.
///
/// A prompt takes the place of everything else. Its buttons come after all of its text and have no
/// shortcut, so that nobody approves by pressing Return.
struct DeskPairingView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var model: DeskPairing
    @State private var removing: Pairing.Device?
    @State private var isTurningOff = false
    @FocusState private var isTypingCode: Bool
    @AccessibilityFocusState private var isPromptFocused: Bool

    init(center: PairingCenter) { self.init(model: DeskPairing(center: center)) }

    /// For tests, which look at each page.
    init(model: DeskPairing) { _model = State(initialValue: model) }

    var body: some View {
        SheetFrame("Paired phones", done: { dismiss() }) {
            Form {
                if let notice = model.notice { Section { ComposerNotice(notice) } }
                if let prompt = model.prompt {
                    decision(prompt)
                } else {
                    page
                }
            }
            .formStyle(.grouped)
        }
        .frame(minWidth: 500, minHeight: 580)
        .background(WindowSight(model: model))
        .onAppear(perform: model.open)
        .onDisappear(perform: model.close)
        .onChange(of: model.prompt?.id) { _, id in
            guard id != nil else { return }
            isPromptFocused = true
            if case .phone = model.prompt { isTypingCode = true }
        }
        .announcing(spoken)
        .mailPrompt("Do you trust this network?", isPresented: isPresent($model.offer), titleVisibility: .visible,
                            presenting: model.offer) { offer in
            MailPromptAction("Cancel", role: .cancel) {}.keyboardShortcut(.defaultAction)
            MailPromptAction("Listen on this network") { model.listen(offer) }
        } message: { offer in
            Text(verbatim: "Devices on \(offer.network.label) can reach Spoke at \(offer.address.text) while this window is open. Only phones that you pair can ask for text.")
        }
        .mailPrompt(removing.map { "Remove \($0.title)?" } ?? "", isPresented: isPresent($removing), titleVisibility: .visible,
                            presenting: removing) { device in
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Remove phone", role: .destructive) { model.remove(device) }
        } message: { _ in
            Text("Removing this phone ends its access and cancels any open requests.")
        }
        .mailPrompt("Turn off pairing?", isPresented: $isTurningOff, titleVisibility: .visible) {
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction("Turn off", role: .destructive, action: model.turnOff)
        } message: {
            Text("This removes every phone and ends open requests.")
        }
    }

    /// What VoiceOver says when it changes.
    private var spoken: String? {
        if let notice = model.notice { return notice.text }
        switch model.work {
        case .pairing: return "Now tap Pair on the phone"
        case .writing: return "Writing a reply"
        case .returning: return "Returning the text"
        case nil: break
        }
        switch model.prompt {
        case .phone: return "A phone wants to pair"
        case .draft: return "A phone asks for a reply"
        case .desktop, nil: return model.address == nil ? nil : "Listening"
        }
    }

    // MARK: Settings

    @ViewBuilder private var page: some View {
        switch model.page {
        case .loading:
            ProgressView().controlSize(.small).frame(maxWidth: .infinity)
        case .broken:
            Section {
                Button("Try again", action: model.load)
                Button("Turn off pairing…", role: .destructive) { isTurningOff = true }
            }
            .disabled(model.isBusy)
        case .off:
            Section {
                if model.allowsSetup {
                    Text("Ask this Mac for a reply from Spoke on your phone. Apple Intelligence writes it here. You approve each phone and each request.")
                        .fixedSize(horizontal: false, vertical: true)
                    modelProblem
                    Button("Turn on pairing", action: model.turnOn).disabled(!model.isModelChecked || model.modelProblem != nil)
                } else if !model.hasLeftovers {
                    Text("Pairing is off.")
                }
                if model.hasLeftovers { Button("Erase again", action: model.turnOff) }
            }
            .disabled(model.isBusy)
        case .ready:
            Group {
                if model.allowsSetup { listening }
                phones
                Section { Button("Turn off pairing…", role: .destructive) { isTurningOff = true } }
            }
            .disabled(model.isBusy)
        }
    }

    @ViewBuilder private var modelProblem: some View {
        if let problem = model.modelProblem {
            ComposerNotice(symbol: "exclamationmark.circle", text: problem.localizedDescription) {
                Button("Check again", action: model.checkModelAgain)
            }
        }
    }

    @ViewBuilder private var listening: some View {
        if let address = model.address {
            Section {
                LabeledContent(model.chosen?.label ?? "Address") { Text(verbatim: address).monospaced().textSelection(.enabled) }
                if let invitation = model.invitation {
                    code(invitation)
                } else {
                    Button("Pair a phone", action: model.showCode)
                }
                Button("Stop listening", action: model.stopListening)
            } header: {
                Text("Listening")
            } footer: {
                Text("Keep this window open and in sight. Requests from your phone appear here.")
            }
        } else if model.modelProblem != nil {
            Section("Listening") { modelProblem }
        } else if model.networks.isEmpty {
            Section("Listening") { Text("Connect this Mac to a private network, such as your Wi-Fi at home.") }
        } else {
            Section {
                Picker("Network", selection: $model.choice) {
                    ForEach(model.networks) { Text(verbatim: $0.title).tag(Optional($0.id)) }
                }
                if model.showsPort { TextField("Port", text: $model.port).monospacedDigit() }
                Button("Start listening…", action: model.askForTrust).disabled(!model.canListen)
            } header: {
                Text("Listening")
            } footer: {
                VStack(alignment: .leading, spacing: 6) {
                    Text("Spoke accepts connections only while this window is open and in sight.")
                    if let address = model.formerAddress {
                        Text(verbatim: "Your phones look for this Mac at \(address). Pair them again to use another address.")
                    }
                }
            }
        }
    }

    private func code(_ invitation: Pairing.Invitation) -> some View {
        VStack(spacing: 10) {
            QRCode(modules: invitation.modules).frame(width: 264, height: 264)
            Text("Scan this with Spoke on your phone.").font(.callout)
            HStack(spacing: 4) {
                Text("Expires in")
                Text(timerInterval: min(.now, invitation.expiry)...invitation.expiry, countsDown: true).monospacedDigit()
            }
            .font(.callout).foregroundStyle(MailColor.secondary)
            .accessibilityElement(children: .combine)
            Button("Hide code", action: model.hideCode)
        }
        .frame(maxWidth: .infinity)
    }

    private var phones: some View {
        Section("Phones") {
            if model.devices.isEmpty { Text("No paired phones").foregroundStyle(MailColor.secondary) }
            ForEach(model.devices) { device in
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        DeviceName(device: device)
                        Text("Paired \(device.pairedDate.formatted(date: .abbreviated, time: .shortened))")
                            .font(.callout).foregroundStyle(MailColor.secondary)
                    }
                    Spacer()
                    Button("Remove…") { removing = device }.accessibilityLabel(Text(verbatim: "Remove \(device.title)"))
                }
            }
            if let device = model.unsaved {
                Button("Finish removing \(device.title)") { model.remove(device) }
            }
        }
    }

    // MARK: Decisions

    @ViewBuilder private func decision(_ prompt: Pairing.Prompt) -> some View {
        switch prompt {
        case .phone(let phone): pairing(phone)
        case .draft(let draft): request(draft)
        case .desktop: EmptyView()
        }
        if model.waiting > 0 {
            Section { Text(model.waiting == 1 ? "1 more is waiting." : "\(model.waiting) more are waiting.").quiet() }
        }
    }

    private func title(_ text: String) -> some View {
        Text(text).accessibilityAddTraits(.isHeader).accessibilityFocused($isPromptFocused)
    }

    private func pairing(_ phone: Pairing.PhonePrompt) -> some View {
        Section {
            LabeledContent("Name") { Text(verbatim: phone.name) }
            if let old = phone.replaces {
                Text(verbatim: "This phone is already paired as \(old.title). Pairing again replaces that.").quiet()
            }
            if model.work == nil {
                LabeledContent("Digits on the phone") {
                    TextField("Digits on the phone", text: $model.code, prompt: Text("Six digits"))
                        .labelsHidden().textFieldStyle(.roundedBorder)
                        .font(.title3.monospacedDigit()).autocorrectionDisabled()
                        .frame(width: 140)
                        .focused($isTypingCode)
                        .onSubmit { model.pair(phone) }
                }
                buttons {
                    Button("Pair") { model.pair(phone) }
                        .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill).disabled(!model.canPair)
                    Button("Decline") { model.decline(.phone(phone)) }.buttonStyle(.bordered)
                }
            } else {
                PairingWait(text: "Now tap Pair on the phone.") { model.decline(.phone(phone)) }
            }
        } header: {
            title("Pair this phone?")
        } footer: {
            Text("If your phone shows no digits, someone else scanned the code. Decline in that case.")
        }
    }

    @ViewBuilder private func request(_ draft: Pairing.DraftPrompt) -> some View {
        Section {
            DeviceName(device: draft.device)
            BriefView(brief: draft.brief)
        } header: {
            title("Write a reply for this phone?")
        }
        Section {
            switch model.work {
            case .writing: PairingWait(text: "Writing…", stop: "Stop", onStop: model.stopWriting)
            case .returning: PairingWait(text: "Returning the text…", onStop: nil)
            case .pairing, nil:
                modelProblem
                buttons {
                    Button("Write and return") { model.answer(draft) }
                        .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                        .disabled(!model.canAnswer || draft.writing)
                    Button("Decline") { model.decline(.draft(draft)) }.buttonStyle(.bordered)
                }
            }
        } footer: {
            Text("Apple Intelligence writes this on your Mac. The text goes to the phone for review, and this Mac keeps nothing.")
        }
    }

    private func buttons(@ViewBuilder _ content: () -> some View) -> some View { WrappingLayout(spacing: 8) { content() } }

    private func isPresent<T>(_ item: Binding<T?>) -> Binding<Bool> {
        Binding(get: { item.wrappedValue != nil }, set: { if !$0 { item.wrappedValue = nil } })
    }
}

/// Black on white in every appearance, with the margin that cameras need.
struct QRCode: View {
    static let margin = 4

    @Environment(\.displayScale) private var scale
    let modules: [[Bool]]

    var body: some View {
        Canvas(opaque: true) { context, size in
            context.fill(Path(CGRect(origin: .zero, size: size)), with: .color(.white))
            let (origin, side) = Self.grid(count: modules.count, size: size, scale: scale)
            var black = Path()
            for (y, row) in modules.enumerated() {
                for (x, isBlack) in row.enumerated() where isBlack {
                    black.addRect(CGRect(x: origin.x + CGFloat(x) * side, y: origin.y + CGFloat(y) * side, width: side, height: side))
                }
            }
            context.fill(black, with: .color(.black), style: FillStyle(antialiased: false))
        }
        .accessibilityElement()
        .accessibilityLabel("Pairing code")
        .accessibilityIgnoresInvertColors()
    }

    /// Whole pixels, so that every module is sharp and just as wide as the others.
    static func grid(count: Int, size: CGSize, scale: CGFloat) -> (origin: CGPoint, side: CGFloat) {
        let pixels = min(size.width, size.height) * scale / CGFloat(count + 2 * margin)
        let side = max(1, pixels.rounded(.down)) / scale
        let inset = { (length: CGFloat) in ((length - side * CGFloat(count)) / 2 * scale).rounded() / scale }
        return (CGPoint(x: inset(size.width), y: inset(size.height)), side)
    }
}

/// Lets the model look whether anyone can see the window that this is in.
private struct WindowSight: NSViewRepresentable {
    let model: DeskPairing

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        model.isInSight = { [weak view] in view?.window?.occlusionState.contains(.visible) ?? false }
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}
}
#endif
