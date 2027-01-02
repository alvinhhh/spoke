import SwiftUI

/// Writes with a model endpoint beside the draft, from the exact request to the answer it brings.
/// Nothing here edits the draft.
struct EndpointPanel: View {
    @Bindable var writer: EndpointWriter
    let draft: ComposeDraft
    let canEdit: Bool
    var isInstructionFocused: FocusState<Bool>.Binding
    /// Gets a body that the engine has just checked against this draft.
    let onAccept: (String) -> Void

    @State private var start: Endpoint.Start?
    #if os(macOS)
    @State private var showsPlan = false
    #endif
    @State private var showsChanges = true
    @State private var showsSources = false

    private var message: String { MessageBody(draft.body).message }
    private var hasText: Bool { !message.allSatisfy(\.isWhitespace) }

    var body: some View {
        Group {
            #if os(macOS)
            if writer.usesCompactPrompt { prompt } else { detail }
            #else
            detail
            #endif
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(title)
        .onChange(of: draft) { writer.editorChanged() }
        .onChange(of: canEdit) { writer.editorChanged() }
        .onChange(of: spoken) { if let spoken { AccessibilityNotification.Announcement(spoken).post() } }
        .sheet(item: $start, onDismiss: writer.reload) { EndpointSettings(client: writer.client, provider: $0.provider) }
        #if os(macOS)
        .sheet(isPresented: $showsPlan, onDismiss: writer.reload) { ChatGPTSettings(account: writer.client.account) }
        #endif
    }

    private var detail: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text(title).font(.headline).accessibilityAddTraits(.isHeader)
                Spacer()
                Button(action: writer.close) { Image(systemName: "xmark").touchTarget() }
                    .buttonStyle(.borderless)
                    .help("Close. Your message is not changed.")
                    .accessibilityLabel("Close")
            }
            .padding(.leading, 12)
            #if os(macOS)
            .padding([.vertical, .trailing], 12)
            #endif
            ComposerRule()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let notice = writer.notice {
                        ComposerNotice(notice)
                    }
                    page
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
            }
            // Starts each page at the top.
            .id(title)
        }
        .background(ComposerStyle.quietSurface)
    }

    private var title: String {
        switch writer.step {
        case .task, .preparing: return writer.title
        case .preview: return "Review request"
        case .requesting: return "Request sent"
        case .review, .checking: return "Suggested draft"
        }
    }

    /// What VoiceOver says when it changes.
    private var spoken: String? {
        if let notice = writer.notice { return notice.text }
        switch writer.step {
        case .preview: return "The request is ready to review"
        case .requesting: return "Request sent. Waiting for an answer"
        case .review: return "The suggested draft is ready to review"
        case .task, .preparing, .checking: return nil
        }
    }

    @ViewBuilder private var page: some View {
        switch writer.step {
        case .task, .preparing: task
        case .preview: if let preview = writer.preview { request(preview) }
        case .requesting: waiting
        case .review, .checking: if let proposal = writer.proposal { review(proposal) }
        }
    }

    // MARK: Task

    @ViewBuilder private var task: some View {
        if !writer.isLoaded {
            if writer.notice == nil {
                ProgressView().controlSize(.small)
            } else {
                Button("Try again", action: writer.reload).buttonStyle(.bordered).largeTouch()
            }
        } else if writer.usesPlan {
            #if os(macOS)
            planSetup
            #endif
        } else if let route = writer.route {
            #if os(iOS)
            VStack(alignment: .leading, spacing: 6) {
                EndpointSummary(account: writer.client.account, route: route)
                choices(isSetUp: true).buttonStyle(.borderless)
            }
            Divider()
            form
            #else
            providerPrompt(route)
            #endif
        } else {
            Text(verbatim: EndpointSummary.introduction(for: writer.client.account))
                .fixedSize(horizontal: false, vertical: true)
            choices(isSetUp: false).buttonStyle(.bordered).largeTouch()
        }
    }

    #if os(macOS)
    private var prompt: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let notice = writer.notice { ComposerNotice(notice) }
            if !writer.isLoaded {
                HStack {
                    ProgressView().controlSize(.small)
                    Text(writer.title).foregroundStyle(MailColor.secondary)
                    Spacer()
                    Button("Cancel", action: writer.close).buttonStyle(.borderless)
                }
                .frame(minHeight: 40)
            } else if writer.usesPlan {
                writingPrompt(source: "ChatGPT · \(modelName(writer.model))") {
                    Picker("ChatGPT model", selection: $writer.model) {
                        ForEach(writer.planModels) { Text(verbatim: $0.name).tag($0.slug) }
                    }
                    .pickerStyle(.inline)
                    Divider()
                    Button("ChatGPT settings…") { showsPlan = true }
                }
            } else if let route = writer.route {
                providerPrompt(route)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
    }

    private func providerPrompt(_ route: Endpoint.Route) -> some View {
        writingPrompt(source: "\(route.target.provider.title) · \(route.target.model)") {
            choices(isSetUp: true)
        }
    }

    private func writingPrompt<Settings: View>(source: String, @ViewBuilder settings: () -> Settings) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Menu {
                settings()
            } label: {
                HStack(spacing: 5) {
                    Text(verbatim: source).lineLimit(1).truncationMode(.middle)
                    Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
                }
                .font(.callout).foregroundStyle(MailColor.secondary).contentShape(Rectangle())
            }
            .menuStyle(.borderlessButton).menuIndicator(.hidden)
            .fixedSize(horizontal: false, vertical: true)
            .disabled(writer.step != .task)
            .accessibilityLabel("Model").accessibilityValue(source)
            .accessibilityIdentifier("compose.model")
            WritingPrompt(
                action: $writer.action, instruction: $writer.instruction, isInstructionFocused: isInstructionFocused,
                actions: SuggestionAction.allCases, templates: false, source: source, helpText: source,
                hasText: hasText, warnsAboutQuotes: false, canRequest: canPrepare, checking: writer.step != .task,
                reviewFirst: true, onRequest: prepare, onClose: writer.close
            ) { EmptyView() }
            if writer.client.account.sample {
                note(EndpointSummary.caution(for: writer.client.account))
            }
        }
    }

    @ViewBuilder private var planSetup: some View {
        if let state = writer.planStatus {
            VStack(alignment: .leading, spacing: 6) {
                if let reason = planIssue(state) { note(reason) }
                if state.usage?.state == .limitReached, let url = ChatGPT.page(state.usage?.manageUrl, on: "chatgpt.com") {
                    Link("Manage usage", destination: url).buttonStyle(.borderedProminent)
                }
                Button(state.status == .notConnected ? "Connect ChatGPT…" : "ChatGPT settings…") { showsPlan = true }
                    .buttonStyle(.borderless)
            }.disabled(writer.step != .task)
        }
    }

    private func modelName(_ slug: String) -> String {
        writer.planModels.first { $0.slug == slug }?.name ?? slug
    }

    private func planIssue(_ state: ChatGPT.State) -> String? {
        if writer.planChoice != nil { return nil }
        if let error = state.error { return error.message }
        if state.signIn?.isRunning == true { return "Finish signing in to ChatGPT." }
        switch state.status {
        case .locked: return "Unlock the keychain to use ChatGPT."
        case .notConnected: return "Connect a ChatGPT plan to request a draft from OpenAI."
        case .signedOut, .planAccessMissing: return "Sign in to use your ChatGPT plan."
        case .unreadable, .unavailable: return "ChatGPT is unavailable for this mailbox."
        case .ready:
            if writer.planModels.isEmpty { return "Choose and test a model in ChatGPT settings." }
            if state.usage?.paused == true { return "ChatGPT requests are paused." }
            if state.usage?.state == .waitUntil, let time = state.usage?.waitUntil {
                return "Try again at \(Date(unixSeconds: time).formatted(date: .omitted, time: .shortened))."
            }
            return "Check the usage limits in ChatGPT settings."
        }
    }
    #endif

    private func choices(isSetUp: Bool) -> some View {
        ForEach(Endpoint.starts(for: writer.client.account, isSetUp: isSetUp)) { item in
            Button { start = item } label: { Text(item.title).touchTarget() }
        }
    }

    #if os(iOS)
    @ViewBuilder private var form: some View {
        Group {
            Picker("Action", selection: $writer.action) {
                ForEach(SuggestionAction.allCases) { Text($0.title).tag($0) }
            }
            .pickerStyle(.menu).touchTarget()
            VStack(alignment: .leading, spacing: 4) {
                Text(writer.action.instructionLabel).font(.callout).accessibilityHidden(true)
                TextField("", text: $writer.instruction, axis: .vertical)
                    .textFieldStyle(.roundedBorder)
                    .lineLimit(1...4)
                    .focused(isInstructionFocused)
                    .accessibilityLabel(writer.action.instructionLabel)
            }
            if !writer.usesPlan { note(EndpointSummary.caution(for: writer.client.account)) }
            if writer.action.needsText, !hasText { Text("Write some text first.").font(.callout) }
            Button("Review request", action: prepare)
            .buttonStyle(.bordered).largeTouch()
            .disabled(!canPrepare)
        }
        .disabled(writer.step != .task)
    }

    #endif

    private func prepare() {
        guard canPrepare, writer.step == .task else { return }
        isInstructionFocused.wrappedValue = false
        writer.prepare()
    }

    private var canPrepare: Bool {
        let hasInstruction = !writer.instruction.allSatisfy(\.isWhitespace)
        return canEdit && (hasText || !writer.action.needsText) && (hasInstruction || !writer.action.needsInstruction)
    }

    // MARK: Request

    @ViewBuilder private func request(_ preview: Endpoint.Preview) -> some View {
        destination(preview)
        Divider()
        excerpt("Text to share", preview.prompt)
        excerpt("Writing instructions", preview.instructions)
        if let scope = scope(of: preview) { note(scope) }
        Divider()
        if preview.plan != nil {
            note("Don’t share children’s personal information.")
            Toggle("Share this text with OpenAI", isOn: $writer.consent.cloud)
            Toggle("Use my ChatGPT plan and any enabled credits", isOn: $writer.consent.charges)
        } else if let route = preview.route {
            EndpointApproval(consent: $writer.consent, loopback: route.loopback)
        }
        if writer.client.needsNoTraining(preview) {
            note(preview.plan != nil
                ? "In ChatGPT Data Controls, turn off “Improve the model for everyone”. Don’t submit this conversation as feedback. Spoke can’t check that setting."
                : "Use a private API account with data sharing for training off. Spoke can’t check that setting.")
            Toggle("This account keeps Gmail text out of training", isOn: $writer.consent.noTraining)
        }
        WrappingLayout(spacing: 8) {
            // No shortcut, so that nobody sends a request by pressing Return.
            Button("Request suggestion", action: writer.submit)
                .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                .disabled(!writer.client.approved(preview, writer.consent) || !canEdit)
            Button("Back", action: writer.stop).buttonStyle(.bordered)
        }
        .largeTouch()
        note("Approve by \(preview.expiry.formatted(date: .omitted, time: .shortened)). Stopping later can’t take the text back or undo charges.")
    }

    @ViewBuilder private func destination(_ preview: Endpoint.Preview) -> some View {
        if let route = preview.route {
            EndpointSummary(account: writer.client.account, route: route)
        }
        #if os(macOS)
        if let plan = preview.plan, let identity = preview.identity, let cost = preview.cost {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    Text(verbatim: "OpenAI · \(modelName(plan.model))").fontWeight(.medium)
                        .help(plan.model)
                    Spacer(minLength: 0)
                    if let url = ChatGPT.page(writer.planStatus?.usage?.manageUrl, on: "chatgpt.com") {
                        Link("Manage usage", destination: url).font(.callout).fixedSize()
                    }
                }
                Grid(alignment: .leading, horizontalSpacing: 10, verticalSpacing: 4) {
                    GridRow {
                        Text("ChatGPT").foregroundStyle(MailColor.secondary)
                        Text(verbatim: identity.label)
                            .help("Connection \(identity.tag)")
                            .accessibilityHint("Connection \(identity.tag)")
                    }
                    GridRow {
                        Text("Mailbox").foregroundStyle(MailColor.secondary)
                        Text(verbatim: writer.client.account.email)
                    }
                }
                .font(.callout)
                note(cost)
            }.textSelection(.enabled)
        }
        #endif
    }

    private func excerpt(_ title: String, _ text: String, spoken: String? = nil) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.subheadline.weight(.semibold))
                .accessibilityLabel(spoken ?? title).accessibilityAddTraits(.isHeader)
            Text(verbatim: text).font(.callout).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 10)
                .overlay(alignment: .leading) { Rectangle().fill(MailColor.line).frame(width: 2) }
        }
    }

    /// Which part of the conversation the prompt holds.
    private func scope(of preview: Endpoint.Preview) -> String? {
        var parts = [String]()
        if preview.omitted > 0 {
            parts.append("\(preview.omitted) of \(preview.omitted + preview.sourceIds.count) messages in this conversation left out.")
        }
        if preview.withheld > 0 {
            parts.append(preview.withheld == 1 ? "1 line that looks like a secret left out." : "\(preview.withheld) lines that look like secrets left out.")
        }
        if preview.shortened { parts.append("The latest message is shortened.") }
        return parts.isEmpty ? nil : parts.joined(separator: " ")
    }

    @ViewBuilder private var waiting: some View {
        if let preview = writer.preview { destination(preview) }
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text("Waiting for an answer…").font(.callout)
            Spacer(minLength: 8)
            Button("Stop", action: writer.stop).buttonStyle(.bordered).largeTouch()
        }
        note("Changing your message ends this request.")
    }

    // MARK: Review

    @ViewBuilder private func review(_ proposal: Endpoint.Proposal) -> some View {
        let ownText = writer.ownText
        let hasText = !ownText.isEmpty
        let compares = hasText && !writer.isSpent
        if compares { Toggle("Show changes to my text", isOn: $showsChanges).font(.callout) }
        SuggestionText(text: proposal.message, original: compares && showsChanges ? ownText : nil)
        if !proposal.warnings.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text("Check before sending").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                ForEach(proposal.warnings, id: \.self) {
                    ComposerNotice(symbol: "questionmark.circle", text: $0.description)
                }
            }
        }
        if let request = writer.answered { sources(of: request) }
        Divider()
        WrappingLayout(spacing: 8) {
            if writer.isSpent {
                Button("Copy") { copy(proposal.message) }.buttonStyle(.bordered)
            } else {
                Button(hasText ? "Replace my text" : "Use this draft") { accept(.replaceMessage) }
                    .buttonStyle(.borderedProminent).tint(ComposerStyle.accentFill)
                    .keyboardShortcut(ComposerCommand.acceptSuggestion.key, modifiers: ComposerCommand.acceptSuggestion.modifiers)
                    .disabled(!writer.canAccept || !canEdit)
                if hasText {
                    Button("Add below my text") { accept(.addBelowMessage) }.buttonStyle(.bordered)
                        .disabled(!writer.canAccept || !canEdit)
                }
            }
            Button("New request", action: writer.restart).buttonStyle(.bordered).disabled(writer.step == .checking)
        }
        .largeTouch()
        if !writer.isSpent {
            note("Names, dates and amounts can be wrong. You can add this until \(proposal.expiry.formatted(date: .omitted, time: .shortened)). It isn’t sent.")
        }
    }

    /// The messages behind the answer, exactly as the approved request quoted them.
    @ViewBuilder private func sources(of request: Endpoint.Preview) -> some View {
        let count = request.sources.count
        if count > 0 {
            DisclosureGroup(isExpanded: $showsSources) {
                VStack(alignment: .leading, spacing: 14) {
                    note(["Newest first.", scope(of: request)].compactMap { $0 }.joined(separator: " "))
                    ForEach(Array(request.sources.reversed().enumerated()), id: \.element.id) { index, source in
                        let author = source.own ? "You" : "Correspondent"
                        excerpt(author, source.text, spoken: "\(author), message \(index + 1) of \(count)")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.top, 8)
            } label: {
                Text("Messages in the request (\(count))").font(.callout).touchTarget()
            }
        } else if request.threadId != nil {
            note("The request had no messages from this conversation.")
        }
    }

    private func accept(_ placement: SuggestionPlacement) { writer.accept(placement, apply: onAccept) }

    private func copy(_ text: String) {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        #else
        UIPasteboard.general.string = text
        #endif
    }

    private func note(_ text: String) -> some View {
        Text(verbatim: text).font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
    }
}

/// Where requests go. Shows only what the engine will use, never the address as it was typed.
struct EndpointSummary: View {
    static func caution(for account: MailAccount) -> String {
        if account.sample { return "Use made-up text only. Don’t enter real mail, passwords or other private details." }
        if account.isConnectedGmail { return "Keep training off for cloud requests and forwarding off for local models." }
        return "Review the provider and the text before each request."
    }

    static func introduction(for account: MailAccount) -> String {
        #if os(macOS)
        if account.isConnectedGmail { return "Use an OpenAI or Anthropic API key, or run a model on this Mac." }
        return "Use a provider API key or a model on this Mac."
        #else
        if account.isConnectedGmail { return "Use an OpenAI or Anthropic API key for writing suggestions." }
        return "Use a provider API key for writing suggestions."
        #endif
    }

    /// What is known about a server on this device, which is only where it is.
    static let localWarning = "This server is on this device, but it can forward requests to the cloud or charge for them."

    let account: MailAccount
    let route: Endpoint.Route

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: [route.target.provider.title, route.target.model].filter { !$0.isEmpty }.joined(separator: " · "))
                .fontWeight(.medium)
            Text(verbatim: route.target.baseUrl).font(.callout.monospaced())
            Text(verbatim: "For \(account.email). " + (route.loopback
                ? Self.localWarning : "Requests leave this device."))
                .font(.callout).foregroundStyle(MailColor.secondary)
        }
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .combine)
    }
}

/// Two separate decisions. Both start out off for every operation.
struct EndpointApproval: View {
    @Binding var consent: Endpoint.Consent
    let loopback: Bool

    var body: some View {
        Group {
            Toggle(loopback ? "The model runs on this device with cloud forwarding off" : "Allow cloud processing",
                   isOn: $consent.cloud)
            Toggle("Accept possible charges", isOn: $consent.charges)
        }
        #if os(iOS)
        .frame(minHeight: 44)
        #endif
    }
}

extension EndpointWriter {
    #if os(macOS)
    var usesCompactPrompt: Bool {
        guard isOpen, step == .task || step == .preparing else { return false }
        if !isLoaded { return notice == nil }
        return usesPlan ? planChoice != nil : route != nil
    }
    #endif

    var title: String { usesPlan ? "Ask ChatGPT" : "Ask a model" }
    var menuTitle: String { isOpen ? "Hide suggestion panel" : title }
}

extension ComposerNotice where Trailing == EmptyView {
    init(_ notice: Endpoint.Notice) {
        self.init(symbol: notice.isProblem ? "exclamationmark.triangle" : "info.circle", text: notice.text, isProblem: notice.isProblem)
    }
}

private extension View {
    /// Bordered buttons are smaller than a touch target unless they are large.
    func largeTouch() -> some View {
        #if os(iOS)
        controlSize(.large)
        #else
        self
        #endif
    }
}
