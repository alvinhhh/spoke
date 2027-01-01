#if os(macOS)
import SwiftUI

/// Lets a Claude Code session that the user runs draft the reply they are writing. Present it as a
/// sheet over that reply. Nothing is shared until the user approves the preview.
struct HandoffSheet: View {
    @Environment(\.dismiss) private var dismiss
    @State private var handoff: HandoffSession
    @State private var isLeaving = false

    init(session: EditorSession) {
        self.init(handoff: HandoffSession(editor: session, host: HandoffHost(engine: session.engine)))
    }

    /// For tests, which bring a host of their own.
    init(handoff: HandoffSession) { _handoff = State(initialValue: handoff) }

    var body: some View {
        SheetFrame("Hand off reply", done: leave) {
            switch handoff.page {
            case .blank: BlankPage(handoff: handoff)
            case .unavailable(let reason): Text(reason).foregroundStyle(MailColor.secondary).padding(margin)
            case .off: ConsentPage(handoff: handoff)
            case .ready: ReadyPage(handoff: handoff)
            case .preview(let preview): PreviewPage(handoff: handoff, preview: preview).id(preview.id)
            case .open(let status): OpenPage(handoff: handoff, status: status)
            case .review(let proposal): ReviewPage(handoff: handoff, proposal: proposal)
            case .unsaved, .done: SavingPage(handoff: handoff)
            }
        }
        .frame(width: 640, height: 520)
        .interactiveDismissDisabled()
        .onAppear { handoff.open() }
        .onDisappear { handoff.close() }
        .onChange(of: handoff.editor.draft) { handoff.editorChanged() }
        .onChange(of: handoff.editor.busy || handoff.editor.inOutbox) { handoff.editorChanged() }
        .onChange(of: handoff.page == .done) { if handoff.page == .done { dismiss() } }
        .onChange(of: spoken) { if let spoken { AccessibilityNotification.Announcement(spoken).post() } }
        .mailPrompt("Close without adding this text?", isPresented: $isLeaving, titleVisibility: .visible) {
            MailPromptAction("Keep reviewing", role: .cancel) {}
            MailPromptAction("Close", role: .destructive) { dismiss() }
        } message: {
            Text("The returned text will be lost. Your draft stays as it is.")
        }
    }

    private func leave() {
        if handoff.hasUnusedText { isLeaving = true } else { dismiss() }
    }

    /// What VoiceOver says when it changes.
    private var spoken: String? {
        if let notice = handoff.notice { return notice.text }
        switch handoff.page {
        case .open(let status): return status.phase == .read ? "Conversation shared" : "Ready for Claude Code"
        case .review: return "The returned text is ready to review"
        case .done: return "Added to your draft"
        default: return nil
        }
    }
}

// MARK: Pages

private struct BlankPage: View {
    let handoff: HandoffSession

    var body: some View {
        if handoff.notice == nil {
            Busy("Reading the setting for this account…")
        } else {
            PageLayout {
                NoticeRow(handoff: handoff)
            } footer: {
                Button("Try again", action: handoff.load)
            }
        }
    }
}

private struct ConsentPage: View {
    let handoff: HandoffSession

    var body: some View {
        PageLayout {
            NoticeRow(handoff: handoff)
            heading("Draft with Claude Code")
            paragraph("Choose what to share with a session you run on this Mac. Review its reply before adding it to your draft.")
            Divider()
            Disclosures()
        } footer: {
            HStack(spacing: 12) {
                PrimaryButton("Turn on for \(handoff.account.email)", action: handoff.allow)
            }.disabled(handoff.step != nil)
        }
    }
}

private struct ReadyPage: View {
    let handoff: HandoffSession
    @State private var showsSetup: Bool

    init(handoff: HandoffSession) {
        self.handoff = handoff
        _showsSetup = State(initialValue: handoff.isNew)
    }

    var body: some View {
        PageLayout {
            NoticeRow(handoff: handoff)
            if let problem = handoff.setupProblem {
                ComposerNotice(symbol: "exclamationmark.triangle", text: problem, isProblem: true)
            } else {
                paragraph("Preview the conversation before sharing it with Claude Code.")
            }
            if let command = handoff.setupCommand {
                Divider()
                DisclosureGroup("Set up Claude Code", isExpanded: $showsSetup) { setup(command).padding(.top, 8) }
            }
        } footer: {
            HStack(spacing: 12) {
                PrimaryButton("Preview", action: handoff.preview)
                    .keyboardShortcut(.defaultAction).disabled(handoff.setupCommand == nil)
                Busy(handoff.step)
                Spacer(minLength: 8)
                Button("Turn off for this account", action: handoff.disconnect).buttonStyle(.borderless)
            }.disabled(handoff.step != nil)
        }
    }

    private func setup(_ command: String) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            paragraph("Run this once in Terminal in an empty folder. Start Claude Code there with only the two Spoke tools enabled.")
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(verbatim: command).font(.callout.monospaced()).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(handoff.hasCopied ? "Copied" : "Copy", action: handoff.copySetup)
                    .accessibilityLabel(handoff.hasCopied ? "Setup command copied" : "Copy setup command")
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct PreviewPage: View {
    let handoff: HandoffSession
    let preview: Handoff.Preview
    @State private var noTraining = false

    var body: some View {
        PageLayout {
            Rows {
                row("Account", preview.account)
                row("Reply from", preview.sender)
                row("Reply to", preview.recipients.enumerated().map { "recipient \($0 + 1): \($1)" }.joined(separator: "\n"))
            }
            Divider()
            heading("Conversation to share")
            SharedText(shared: preview.shared)
            note("Check for passwords and private details before sharing.")
            Divider()
            DisclosureGroup("Excluded from the request") { rest }
            DisclosureGroup("Processing and storage") { Disclosures().padding(.top, 8) }
        } footer: {
            if handoff.account.isConnectedGmail {
                note("Use a private Claude Code session with Anthropic. Turn off model improvement and don’t send feedback. Spoke can’t check these settings. Charges may apply.")
                Toggle("This session keeps Gmail text out of training", isOn: $noTraining)
            } else {
                note("Claude Code sends this text to its provider, usually Anthropic. Plan or API charges may apply. Chat history can remain on this Mac.")
            }
            HStack(spacing: 12) {
                // No shortcut, so that nobody shares by pressing Return.
                PrimaryButton("Share once") { handoff.approve(preview, noTraining: noTraining) }
                    .disabled(handoff.step != nil || (handoff.account.isConnectedGmail && !noTraining))
                Button("Don’t share", action: handoff.stop).disabled(handoff.step != nil && handoff.step != .opening)
                Busy(handoff.step)
            }
        }
    }

    @ViewBuilder private var rest: some View {
        if preview.omitted > 0 {
            VStack(alignment: .leading, spacing: 4) {
                paragraph(preview.omitted == 1 ? "1 message of this conversation" : "\(preview.omitted) messages of this conversation")
                ForEach(handoff.kept ?? []) {
                    note("\($0.sender), \($0.date.formatted(date: .abbreviated, time: .shortened))")
                }
            }
        }
        if preview.withheld > 0 {
            paragraph((preview.withheld == 1 ? "1 line that looks" : "\(preview.withheld) lines that look")
                + " like a password or another secret. The text above says “[left out by Spoke]” there.")
        }
        paragraph("Your unsent draft, your signature, attachments, quoted mail, email addresses and full links. The text above says “[address]” or names only the site of a link instead.")
    }
}

private struct OpenPage: View {
    let handoff: HandoffSession
    let status: Handoff.Status

    var body: some View {
        PageLayout {
            if status.phase == .read {
                heading("Waiting for a draft")
                paragraph("Claude Code has read the conversation. Stopping now won’t recall it.")
            } else if !handoff.account.sample {
                heading("Paste the request into Claude Code")
                paragraph("The request gives one session access to the preview. Paste it only in the session you set up for Spoke.")
                PrimaryButton(handoff.hasCopiedRequest ? "Copied" : "Copy request", action: handoff.copyRequest)
                    .disabled(handoff.step != nil || status.read || status.expiresIn <= 0)
                NoticeRow(handoff: handoff)
            } else {
                heading("Open to one session")
                paragraph("Ask for the reply in the Claude Code session that you set up. For example:")
                Text(verbatim: "Use spoke to draft a short reply that asks for the delivery date.")
                    .textSelection(.enabled).padding(.leading, 12)
            }
        } footer: {
            HStack(spacing: 12) {
                ProgressView().controlSize(.small)
                Text("\(Duration.seconds(status.expiresIn).formatted(.time(pattern: .minuteSecond))) left").monospacedDigit()
                Button("Stop", action: handoff.stop).disabled(handoff.step != nil)
                Spacer(minLength: 8)
                note("Close to stop.")
            }
        }
    }
}

private struct ReviewPage: View {
    @Bindable var handoff: HandoffSession
    let proposal: Handoff.Proposal
    @State private var showsShared = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 16) {
                if handoff.hasOwnText {
                    pane("Your draft") {
                        ScrollView {
                            Text(verbatim: handoff.ownText.trimmingCharacters(in: .newlines))
                                .foregroundStyle(Color(nsColor: .textColor)).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 5)
                        }
                    }
                }
                pane("From your Claude Code session") {
                    TextEditor(text: $handoff.text).font(.body).scrollContentBackground(.hidden)
                        .disabled(handoff.step != nil).accessibilityLabel("Returned text")
                }
            }.padding(margin)
            Divider()
            VStack(alignment: .leading, spacing: 12) {
                if handoff.notice != nil {
                    NoticeRow(handoff: handoff)
                } else {
                    note("You can edit the returned text. Check its names, dates and amounts. Your signature and quoted mail stay below it, and nothing is sent. You can add it until \(proposal.expiry.formatted(date: .omitted, time: .shortened)).")
                }
                HStack(spacing: 12) {
                    decision
                    Busy(handoff.step)
                    Spacer(minLength: 8)
                    Button("What was shared") { showsShared = true }.buttonStyle(.borderless)
                        .popover(isPresented: $showsShared) { shared }
                }
            }.padding(.horizontal, margin).padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder private var decision: some View {
        if handoff.isSpent {
            Button("Start again", action: handoff.startAgain).disabled(handoff.step != nil)
        } else {
            Group {
                PrimaryButton(handoff.hasOwnText ? "Replace my text" : "Use this draft") { handoff.accept(.replaceMessage) }
                if handoff.hasOwnText { Button("Add below my text") { handoff.accept(.addBelowMessage) } }
            }.disabled(!handoff.canAccept)
        }
    }

    @ViewBuilder private var shared: some View {
        if let preview = handoff.lastPreview {
            ScrollView { SharedText(shared: preview.shared).padding(16) }.frame(width: 440, height: 260)
        }
    }

    private func pane(_ title: String, @ViewBuilder content: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title).fontWeight(.medium).accessibilityAddTraits(.isHeader)
            content().padding(.vertical, 6)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .overlay { Rectangle().stroke(MailColor.line) }
        }
    }
}

/// The text is in the draft already. This shows only if saving takes long or fails.
private struct SavingPage: View {
    let handoff: HandoffSession

    var body: some View {
        PageLayout {
            if handoff.page == .unsaved {
                ComposerNotice(symbol: "exclamationmark.triangle",
                               text: "The text is in your draft, but Spoke couldn’t save the draft.", isProblem: true)
            }
        } footer: {
            HStack(spacing: 12) {
                Button("Save again", action: handoff.saveAgain).disabled(handoff.page != .unsaved || handoff.step != nil)
                Busy(handoff.step)
            }
        }
    }
}

// MARK: Parts

/// Lines the content up with the title of `SheetFrame`.
private let margin: CGFloat = 17

/// Text that scrolls above the buttons that act on it.
private struct PageLayout<Content: View, Footer: View>: View {
    @ViewBuilder let content: Content
    @ViewBuilder let footer: Footer

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) { content }
                    .frame(maxWidth: .infinity, alignment: .leading).padding(margin)
            }.scrollIndicatorsFlash(onAppear: true)
            Divider()
            VStack(alignment: .leading, spacing: 12) { footer }
                .padding(.horizontal, margin).padding(.vertical, 14).frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

/// What the user has to know before they share anything. `crates/handoff/README.md` lists it.
private struct Disclosures: View {
    var body: some View {
        Rows {
            row("Provider", "Claude Code sends the text to its provider, usually Anthropic. Its data settings and plan or API charges apply.")
            row("History", "By default, Claude Code keeps a readable copy on this Mac for 30 days.")
            row("Access", "One read and one proposed reply in five minutes. You can stop sharing until the first read.")
            row("Other tools", "Mail can contain malicious instructions. Disable other tools in this session. Spoke can’t restrict them.")
            row("Disconnect", "Turn this off for the account and run “claude mcp remove spoke” in the setup folder.")
        }
    }
}

/// All the mail content of a handoff, word for word.
private struct SharedText: View {
    let shared: Handoff.Shared

    var body: some View {
        Rows {
            row("Subject", shared.subject)
            ForEach(Array(shared.messages.enumerated()), id: \.offset) { row($1.author, $1.text) }
        }
    }
}

private struct NoticeRow: View {
    let handoff: HandoffSession

    var body: some View {
        if let notice = handoff.notice {
            ComposerNotice(symbol: notice.isProblem ? "exclamationmark.triangle" : "info.circle",
                           text: notice.text, isProblem: notice.isProblem)
        }
    }
}

/// Says what is going on, but only if it takes long enough to read.
private struct Busy: View {
    let text: String?
    @State private var isVisible = false

    init(_ text: String) { self.text = text }

    init(_ step: HandoffSession.Step?) {
        switch step {
        case .previewing: text = "Preparing the preview…"
        case .opening: text = "Opening…"
        case .ending: text = "Ending…"
        case .adding: text = "Checking…"
        case .saving: text = "Saving…"
        case .loading, .allowing, nil: text = nil
        }
    }

    var body: some View {
        if let text {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(text)
            }
            .opacity(isVisible ? 1 : 0).accessibilityHidden(!isVisible)
            .task {
                try? await Task.sleep(for: .milliseconds(300))
                isVisible = true
            }
            .onDisappear { isVisible = false }
        }
    }
}

private struct PrimaryButton: View {
    let title: String
    let action: () -> Void

    init(_ title: String, action: @escaping () -> Void) {
        self.title = title
        self.action = action
    }

    var body: some View {
        Button(title, action: action).buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
    }
}

private struct Rows<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 12, verticalSpacing: 8) { content }
            .textSelection(.enabled)
    }
}

private func row(_ title: String, _ text: String) -> some View {
    GridRow {
        Text(verbatim: title).foregroundStyle(MailColor.secondary).frame(width: 98, alignment: .leading)
        Text(verbatim: text).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
    }
}
private func heading(_ text: String) -> some View {
    Text(text).font(.headline).accessibilityAddTraits(.isHeader)
}
private func paragraph(_ text: String) -> some View {
    Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
}
private func note(_ text: String) -> some View {
    Text(verbatim: text).font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
}
#endif
