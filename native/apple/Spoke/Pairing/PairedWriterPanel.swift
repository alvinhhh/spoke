import SwiftUI

/// Writes with the paired computer beside the draft, from the exact request to the text it brings.
/// Nothing here edits the draft.
struct PairedWriterPanel: View {
    @Bindable var writer: PairedWriter
    let draft: ComposeDraft
    let canEdit: Bool
    var isInstructionFocused: FocusState<Bool>.Binding
    /// Gets a body that the engine has just checked against this draft.
    let onAccept: (String) -> Void

    @State private var showsSettings = false
    @State private var source: MailMessage?
    /// What the user wants to do although it drops their own edits.
    @State private var discarding: Discard?
    @AccessibilityFocusState private var isTitleFocused: Bool

    private enum Discard { case close, restart }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader).accessibilityFocused($isTitleFocused)
                Spacer()
                Button { leave(.close) } label: { Image(systemName: "xmark").touchTarget() }
                    .buttonStyle(.borderless)
                    .help("Close. Your message is not changed.")
                    .accessibilityLabel("Close")
            }
            .padding(.leading, 12)
            #if os(macOS)
            .padding([.vertical, .trailing], 12)
            #endif
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let notice = writer.notice { ComposerNotice(notice) }
                    page
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
            }
            // Starts each page at the top.
            .id(title)
        }
        .background(ComposerStyle.quietSurface)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .onChange(of: draft) { writer.editorChanged() }
        .onChange(of: canEdit) { writer.editorChanged() }
        // Follows a button that is gone. An answer that arrives later must not interrupt anyone.
        .onChange(of: writer.step) { _, step in if step == .preview || step == .sending { isTitleFocused = true } }
        .announcing(spoken)
        .sheet(isPresented: $showsSettings, onDismiss: writer.reload) {
            PairingSettings(center: writer.center, accounts: [writer.account])
        }
        .sheet(item: $source) { message in
            SheetFrame("Source", done: { source = nil }) { ScrollView { MessageCard(record: message) }.padding() }
        }
        .confirmationDialog("Discard your changes to this text?",
                            isPresented: Binding(get: { discarding != nil }, set: { if !$0 { discarding = nil } }),
                            titleVisibility: .visible, presenting: discarding) { action in
            Button("Discard changes", role: .destructive) { carryOut(action) }
            Button("Keep editing", role: .cancel) {}
        }
    }

    private var title: String {
        switch writer.step {
        case .task, .preparing: return writer.access == .off ? "Let this mailbox ask?" : "Write with paired computer"
        case .preview: return "Review request"
        case .sending: return "Asking your computer"
        case .review, .adding: return "Suggested reply"
        }
    }

    /// What VoiceOver says when it changes. Never any mail.
    private var spoken: String? {
        if let notice = writer.notice { return notice.text }
        return writer.step == .review ? "The suggested reply is ready to review" : nil
    }

    @ViewBuilder private var page: some View {
        switch writer.step {
        case .task, .preparing: start
        case .preview: if let preview = writer.preview { request(preview) }
        case .sending: waiting
        case .review, .adding: if let proposal = writer.proposal { review(proposal) }
        }
    }

    // MARK: Start

    @ViewBuilder private var start: some View {
        switch writer.access {
        case .loading: ProgressView().controlSize(.small)
        case .broken: Button("Try again", action: writer.reload).buttonStyle(.bordered).touchSized()
        case .unpaired:
            Text("Pair a Mac or Windows PC to draft this reply. You approve the text on both devices.")
                .fixedSize(horizontal: false, vertical: true)
            Button("Pair a computer…") { showsSettings = true }.buttonStyle(.bordered).touchSized()
        case .off: consent
        case .on: form
        }
    }

    @ViewBuilder private var consent: some View {
        parties
        Text(PairedWriter.disclosure).fixedSize(horizontal: false, vertical: true)
        WrappingLayout(spacing: 8) {
            Button("Allow for this mailbox", action: writer.allow).buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
            Button("Not now", action: writer.close).buttonStyle(.bordered)
        }
        .touchSized()
        .disabled(writer.isChoosing)
        Text("You can turn this off here or in Settings at any time.").quiet()
    }

    @ViewBuilder private var form: some View {
        parties
        connection
        Divider()
        Group {
            VStack(alignment: .leading, spacing: 4) {
                Text("What should the reply say?").font(.callout).accessibilityHidden(true)
                TextField("", text: $writer.instruction, prompt: Text("Optional"), axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(1...4)
                    .focused(isInstructionFocused)
                    .accessibilityLabel("What should the reply say? Optional")
            }
            if writer.isTooLong { ComposerNotice(symbol: "exclamationmark.triangle", text: "Shorten what you ask for.", isProblem: true) }
            Button("Review request") {
                isInstructionFocused.wrappedValue = false
                writer.prepare()
            }
            .buttonStyle(.bordered).touchSized()
            .disabled(!writer.canPrepare || !canEdit)
        }
        .disabled(writer.step != .task)
        Divider()
        HStack {
            Text("This mailbox can ask your computer.").quiet()
            Spacer(minLength: 8)
            Button("Turn off", action: writer.turnOff).buttonStyle(.bordered).touchSized().disabled(writer.isChoosing)
                .accessibilityLabel("Turn off for this mailbox")
        }
    }

    /// Which mailbox asks which computer.
    @ViewBuilder private var parties: some View {
        if let computer = writer.preview?.device ?? writer.computer {
            VStack(alignment: .leading, spacing: 4) {
                DeviceName(device: computer)
                Text(verbatim: "For \(writer.account.email)").quiet()
            }
        }
    }

    @ViewBuilder private var connection: some View {
        if writer.isChecking {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Checking the connection…").font(.callout)
            }
        } else if writer.reachability != .online {
            ComposerNotice(symbol: "exclamationmark.triangle", text: connectionProblem, isProblem: true) {
                HStack(spacing: 8) {
                    Button("Check again", action: writer.checkConnection)
                    if writer.reachability != .offline { Button("Settings…") { showsSettings = true } }
                }
                .buttonStyle(.bordered).touchSized()
            }
        }
    }

    private var connectionProblem: String {
        switch writer.reachability {
        case .offline: return "Your computer can’t be reached. Start listening in Paired phones there, on the same network."
        case .refused, .notPaired: return "Your computer removed this phone. Pair again."
        case .wrongDevice: return "Another device answered at your computer’s address."
        case .online, nil: return "Couldn’t check the connection."
        }
    }

    // MARK: Request

    @ViewBuilder private func request(_ preview: Pairing.Preview) -> some View {
        parties
        Divider()
        Text("Only the text below goes to the computer.").quiet()
        BriefView(brief: preview.brief)
        Divider()
        connection
        WrappingLayout(spacing: 8) {
            // No shortcut, so that nobody sends a request by pressing Return.
            Button("Send request") { writer.send(preview) }
                .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                .disabled(!writer.canSend || !canEdit)
            Button("Back", action: writer.stop).buttonStyle(.bordered)
        }
        .touchSized()
        Text("Send by \(time(preview.expiry)). Stopping later can’t take the text back.").quiet()
    }

    @ViewBuilder private var waiting: some View {
        parties
        PairingWait(text: "Waiting for your computer…", stop: "Stop", onStop: writer.stop)
        Text("Approve this in Paired phones on your computer, and keep Spoke open here. Changing your message ends the request.").quiet()
        if let preview = writer.preview { Text("Ends at \(time(preview.expiry)) at the latest.").quiet() }
    }

    // MARK: Review

    @ViewBuilder private func review(_ proposal: Pairing.Proposal) -> some View {
        let hasText = !writer.ownText.isEmpty
        if hasText, !writer.isSpent {
            section("Your text") {
                Text(verbatim: writer.ownText.trimmingCharacters(in: .newlines)).font(.callout).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        section("Suggested text") {
            TextField("Suggested text", text: $writer.text, axis: .vertical)
                .textFieldStyle(.roundedBorder).labelsHidden()
                .lineLimit(3...)
                .disabled(writer.step == .adding)
        }
        if !proposal.warnings.isEmpty {
            section(writer.hasOwnEdits ? "Warnings for the original suggestion" : "Check before sending") {
                ForEach(proposal.warnings, id: \.self) { ComposerNotice(symbol: "questionmark.circle", text: $0.description) }
            }
        }
        if !writer.sources.isEmpty {
            section("Based on") {
                ForEach(writer.sources) { message in
                    Button { source = message } label: {
                        Text(verbatim: message.suggestionSource.label).underline().foregroundStyle(ComposerStyle.accent)
                            .multilineTextAlignment(.leading).touchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Opens the message")
                }
            }
        }
        Divider()
        WrappingLayout(spacing: 8) {
            if writer.isSpent {
                Button("Copy") { copy(writer.text) }.buttonStyle(.bordered)
            } else {
                Group {
                    Button(hasText ? "Replace my text" : "Use this reply") { accept(.replaceMessage) }
                        .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                        .keyboardShortcut(ComposerCommand.acceptSuggestion.key, modifiers: ComposerCommand.acceptSuggestion.modifiers)
                    if hasText { Button("Add below my text") { accept(.addBelowMessage) }.buttonStyle(.bordered) }
                }
                .disabled(!writer.canAccept || !canEdit)
            }
            Button("New request") { leave(.restart) }.buttonStyle(.bordered).disabled(writer.step == .adding)
        }
        .touchSized()
        if !writer.isSpent {
            Text("Names, dates and amounts can be wrong. You can add this until \(time(proposal.expiry)). It isn’t sent.").quiet()
        }
    }

    private func section(_ title: String, @ViewBuilder _ content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
            content()
        }
    }

    private func accept(_ placement: SuggestionPlacement) { writer.accept(placement, apply: onAccept) }

    private func leave(_ action: Discard) {
        if writer.hasOwnEdits { discarding = action } else { carryOut(action) }
    }

    private func carryOut(_ action: Discard) {
        switch action {
        case .close: writer.close()
        case .restart: writer.restart()
        }
    }

    private func time(_ date: Date) -> String { date.formatted(date: .omitted, time: .shortened) }

    private func copy(_ text: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #else
        UIPasteboard.general.string = text
        #endif
    }
}
