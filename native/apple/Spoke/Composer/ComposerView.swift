import SwiftUI
import UniformTypeIdentifiers

/// Writes one message. The host owns the draft, storage and the outbox.
///
///     ComposerView(
///         draft: $draft,
///         identities: identities,
///         snippets: snippets,
///         signatures: signatures,
///         status: ComposerStatus(save: saveState, outbox: outboxState),
///         assistance: assistance,
///         actions: ComposerActions(
///             autosave: { store.save($0) },
///             queueSend: { try await outbox.add($0) },
///             cancelSend: { try await outbox.cancel(draft.id) },
///             close: { dismiss() },
///             discard: { store.delete($0) },
///             openSource: { reader.show($0.messageId) }))
///
/// - `draft` must update synchronously. Each edit raises `revision` by one, sets the binding
///   and then autosaves that same value. Never write a saved draft or its revision back,
///   because the user may have typed more by then.
/// - The account is chosen before the composer opens and cannot be changed in it. To send from
///   another account, open a new draft with a new ID.
/// - `undoSendSeconds` is the outbox delay the host applies. It is only used for wording.
/// - Suggestions are off unless `assistance` turns them on.
struct ComposerView: View {
    @Binding var draft: ComposeDraft
    let identities: [ComposerIdentity]
    let snippets: [ComposerSnippet]
    let signatures: [ComposerSignature]
    let status: ComposerStatus
    let assistance: ComposerAssistance
    let sample: Bool
    let configureAssistance: (() -> Void)?
    let handoff: (() -> Void)?
    /// Only for sample accounts.
    let endpoint: EndpointWriter?
    /// Only for sample replies on a phone.
    let paired: PairedWriter?
    let attachmentLimit: Int
    let undoSendSeconds: Int
    let actions: ComposerActions

    init(
        draft: Binding<ComposeDraft>,
        identities: [ComposerIdentity],
        snippets: [ComposerSnippet] = [],
        signatures: [ComposerSignature] = [],
        status: ComposerStatus = ComposerStatus(),
        assistance: ComposerAssistance = .off,
        sample: Bool = false,
        configureAssistance: (() -> Void)? = nil,
        handoff: (() -> Void)? = nil,
        endpoint: EndpointWriter? = nil,
        paired: PairedWriter? = nil,
        attachmentLimit: Int = 18_000_000,
        undoSendSeconds: Int = 10,
        actions: ComposerActions
    ) {
        _draft = draft
        self.identities = identities
        self.snippets = snippets
        self.signatures = signatures
        self.status = status
        self.assistance = assistance
        self.sample = sample
        self.configureAssistance = configureAssistance
        self.handoff = handoff
        self.endpoint = endpoint
        self.paired = paired
        self.attachmentLimit = attachmentLimit
        self.undoSendSeconds = undoSendSeconds
        self.actions = actions
    }

    var body: some View {
        // A different draft gets fresh view state, so nothing carries over between messages.
        let identity = DraftIdentity(draft)
        ComposerContent(host: self, identity: identity).id(identity)
    }
}

struct ComposeDelivery: Sendable {
    let summary: String
    let enabled: Bool
    let show: @MainActor @Sendable () -> Void
}

extension EnvironmentValues {
    @Entry var composeDelivery: ComposeDelivery?
}

private struct ComposerContent: View {
    @Environment(\.composeDelivery) private var delivery
    let host: ComposerView
    /// The draft this view was made for. The binding may already hold the next one.
    let identity: DraftIdentity

    @State private var suggestion = SuggestionSession()
    @State private var showsSuggestion = false
    @State private var suggestionAction: SuggestionAction = .write
    @State private var suggestionInstruction = ""
    @State private var showsCopyFields = false
    @State private var showsIssues = false
    @State private var sheet: ComposerSheet?
    @State private var isPickingFiles = false
    @State private var imports = AttachmentImport()
    @State private var isSubmitting = false
    @State private var checking: Task<Void, Never>?
    @State private var isCanceling = false
    @State private var problem: String?
    @State private var hasUnclearSignature = false
    @State private var asksAboutSubject = false
    @State private var asksToDiscard = false
    @State private var bodyHandle = BodyEditorHandle()
    @FocusState private var focus: ComposerField?
    @FocusState private var isInstructing: Bool

    private static let reviewAnchor = "review"

    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var labelWidth: CGFloat = 58

    private var draft: ComposeDraft { host.draft }
    private var editor: DraftEditor {
        DraftEditor(identity: identity, draft: host.$draft, autosave: host.actions.autosave)
    }
    private var outbox: ComposerOutboxState { host.status.outbox }
    private var canEdit: Bool { outbox.allowsEditing && !isSubmitting }
    private var snippets: [ComposerSnippet] {
        host.snippets.filter { $0.accountId == nil || $0.accountId == draft.accountId }
    }
    private var signatures: [ComposerSignature] {
        host.signatures.filter { $0.accountId == draft.accountId }
    }
    private var suggestionsVisible: Bool { showsSuggestion && host.assistance.access != .off }
    private var openEndpoint: EndpointWriter? { host.endpoint.flatMap { $0.isOpen ? $0 : nil } }
    private var openPaired: PairedWriter? { host.paired.flatMap { $0.isOpen ? $0 : nil } }
    private var panelVisible: Bool { suggestionsVisible || openEndpoint != nil || openPaired != nil }

    var body: some View {
        GeometryReader { area in
            let isWide = area.size.width >= 780 && !typeSize.isAccessibilitySize
            VStack(spacing: 0) {
                topBar(titleBar: area.safeAreaInsets.top)
                ComposerRule()
                HStack(spacing: 0) {
                    // Scrolls as a whole only when the fields leave too little room to write.
                    GeometryReader { column in
                        ScrollViewReader { scroll in
                            ScrollView {
                                FillingLayout(minHeight: column.size.height) {
                                    VStack(spacing: 0) {
                                        message
                                        if panelVisible, !isWide {
                                            ComposerRule()
                                            panel
                                                .frame(height: max(280, column.size.height * 0.5))
                                                .id(Self.reviewAnchor)
                                                .onAppear { scroll.scrollTo(Self.reviewAnchor, anchor: .bottom) }
                                        }
                                    }
                                }
                            }
                            .scrollDismissesKeyboard(.interactively)
                            .onChange(of: column.size.height) {
                                // Keep the review in view when the keyboard comes or goes for it.
                                if isInstructing { scroll.scrollTo(Self.reviewAnchor, anchor: .bottom) }
                            }
                        }
                    }
                    if panelVisible, isWide {
                        ComposerRule(axis: .vertical)
                        panel.frame(width: min(400, area.size.width * 0.4))
                    }
                }
                ComposerRule()
                bottomBar
            }
            #if os(macOS)
            .ignoresSafeArea(.container, edges: .top)
            #endif
        }
        .background(ComposerStyle.surface)
        .tint(ComposerStyle.accent)
        .background { shortcuts }
        .onAppear {
            #if os(macOS)
            bodyHandle.onBacktab = { [focus = $focus] in focus.wrappedValue = .subject }
            #endif
            placeInitialFocus()
            if host.assistance.prepared && suggestion.phase == .idle {
                showsSuggestion = true
                requestSuggestion()
            }
        }
        .onDisappear {
            checking?.cancel()
            host.assistance.dismiss?()
            closeWriters()
            suggestion.stop()
            imports.cancel()
        }
        .onChange(of: canEdit) {
            guard !canEdit, imports.isLoading else { return }
            imports.cancel()
            problem = "Files that were still being added were not attached."
        }
        .onChange(of: host.assistance.threadVersion) { suggestion.stop() }
        .onChange(of: host.assistance.access) {
            checking?.cancel()
            suggestion.clear()
            host.assistance.dismiss?()
        }
        .onChange(of: suggestion.phase) { _, phase in announce(phase) }
        .onChange(of: showsSuggestion) { if showsSuggestion { closeWriters() } }
        .fileImporter(isPresented: $isPickingFiles, allowedContentTypes: [.data], allowsMultipleSelection: true) {
            attach($0)
        }
        .sheet(item: $sheet, content: sheetContent)
        .confirmationDialog("Send without a subject?", isPresented: $asksAboutSubject, titleVisibility: .visible) {
            Button("Send without a subject") { submit() }
            Button("Add a subject", role: .cancel) { focus = .subject }
        }
        .confirmationDialog("Discard this draft?", isPresented: $asksToDiscard, titleVisibility: .visible) {
            Button("Discard draft", role: .destructive) { discard() }
            Button("Keep draft", role: .cancel) {}
        } message: {
            Text("The text and attachments will be deleted.")
        }
    }

    // MARK: Editing

    /// Every user edit goes through here, so each one is autosaved and none can slip in
    /// while the message is in the outbox.
    private func edit(_ change: (inout ComposeDraft) -> Void) {
        guard canEdit else { return }
        editor.apply(change)
    }

    private func close() {
        imports.cancel()
        host.actions.close()
    }

    private func discard() {
        guard canEdit, let discarded = editor.current else { return }
        suggestion.clear()
        imports.cancel()
        host.actions.discard(discarded)
    }

    private func placeInitialFocus() {
        showsCopyFields = !draft.cc.isEmpty || !draft.bcc.isEmpty
        guard canEdit else { return }
        if draft.to.isEmpty {
            focus = .to
        } else {
            let end = MessageBody(draft.body).message.utf16.count
            // The text view joins the window after this pass.
            Task { bodyHandle.focus(at: end) }
        }
    }

    // MARK: Top bar

    private var heading: String {
        #if os(iOS)
        // A phone has no room for both, and this is the one that must be seen.
        if host.sample { return "Sample · No delivery" }
        #endif
        return draft.threadId == nil ? "New message" : "Reply"
    }

    /// `titleBar` is the height of the window's title bar, or zero in a sheet. The header takes
    /// that row over instead of adding one below it. Its close button stays even beside the
    /// window's own, which does not go through `ComposerActions.close`.
    private func topBar(titleBar: CGFloat) -> some View {
        HStack(spacing: 6) {
            iconButton("Close and keep draft", "xmark", help: ComposerCommand.close.help) { close() }
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(heading).font(.body.weight(.semibold)).foregroundStyle(MailColor.ink)
                    .lineLimit(1).accessibilityAddTraits(.isHeader)
                #if os(macOS)
                if host.sample { Text("Sample · No delivery").fixedSize() }
                #endif
                Spacer(minLength: 4)
                saveStatus
            }
            .font(ComposerStyle.detail).foregroundStyle(MailColor.secondary)
            iconButton("Discard draft", "trash") { asksToDiscard = true }.disabled(!canEdit)
        }
        #if os(macOS)
        // 78 clears the window's buttons, as in the inbox. 8 puts the glyphs on the 16 pt text margin.
        .padding(.leading, titleBar > 0 ? 78 : 8).padding(.trailing, 8)
        .frame(height: titleBar > 0 ? titleBar : 40)
        #else
        .padding(.horizontal, 8).frame(minHeight: 54)
        #endif
    }

    @ViewBuilder private var saveStatus: some View {
        switch host.status.save {
        case .unknown: EmptyView()
        case .saving: Text("Saving…")
        case .saved: Text("Saved").accessibilityLabel("Draft saved")
        case .failed:
            Label {
                Text("Draft not saved").foregroundStyle(MailColor.ink)
            } icon: {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MailColor.flag)
            }
        }
    }

    // MARK: Buttons

    private func icon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            .foregroundStyle(MailColor.secondary)
            .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
            .contentShape(Rectangle())
    }

    private func iconButton(
        _ name: String, _ symbol: String, help: String? = nil, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) { icon(symbol) }
            .buttonStyle(ComposerToolStyle())
            .help(help ?? name)
            .accessibilityLabel(name)
    }

    private func iconMenu(_ name: String, _ symbol: String, @ViewBuilder items: () -> some View) -> some View {
        Menu { items() } label: { icon(symbol) }
            .menuIndicator(.hidden).fixedSize()
            // AppKit shrinks a borderless menu to its glyph, whatever the frame inside the label.
            .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
            .help(name)
            .accessibilityLabel(name)
    }

    private func titledButton(
        _ title: String, _ symbol: String, help: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Label(title, systemImage: symbol).lineLimit(1)
                .padding(.horizontal, 8)
                .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
                .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(help)
    }

    // MARK: Message

    private var message: some View {
        VStack(spacing: 0) {
            notices
            row("From") { sender }
            row("To") {
                HStack(alignment: .firstTextBaseline) {
                    recipients("To", .to, \.to)
                    if !copyFieldsVisible {
                        Button("Cc/Bcc") { showCopyFields() }
                            .buttonStyle(.borderless)
                            .help(ComposerCommand.copyFields.help)
                            .accessibilityLabel("Show Cc and Bcc")
                            .disabled(!canEdit)
                    }
                }
            }
            if copyFieldsVisible {
                row("Cc") { recipients("Cc", .cc, \.cc) }
                row("Bcc") { recipients("Bcc", .bcc, \.bcc) }
            }
            row("Subject") {
                TextField("", text: Binding(
                    get: { draft.subject },
                    set: { new in edit { $0.subject = new.split(whereSeparator: \.isNewline).joined(separator: " ") } }))
                    .textFieldStyle(.plain)
                    .focused($focus, equals: .subject)
                    .onSubmit { bodyHandle.focus() }
                    .disabled(!canEdit)
                    .accessibilityLabel("Subject")
                    .padding(.vertical, 4)
            }
            BodyEditor(text: draft.body, isEditable: canEdit, handle: bodyHandle) { text in
                edit { $0.body = text }
            }
            .overlay(alignment: .topLeading) {
                if draft.body.isEmpty {
                    Text("Write your message")
                        #if os(macOS)
                        .font(.system(size: BodyEditor.fontSize))
                        #endif
                        .foregroundStyle(MailColor.fieldHint)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .frame(minHeight: 180, idealHeight: 180, maxHeight: .infinity)
            attachments
        }
    }

    private var copyFieldsVisible: Bool { showsCopyFields || !draft.cc.isEmpty || !draft.bcc.isEmpty }

    private func showCopyFields() {
        showsCopyFields = true
        focus = .cc
    }

    private func row(_ title: String, @ViewBuilder content: () -> some View) -> some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 8))
        return VStack(spacing: 0) {
            layout {
                Text(title)
                    .foregroundStyle(MailColor.secondary)
                    .frame(width: typeSize.isAccessibilitySize ? nil : labelWidth, alignment: .leading)
                    .accessibilityHidden(true)
                content().frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 16)
            #if os(macOS)
            .padding(.vertical, 5).frame(minHeight: 36)
            #else
            .padding(.vertical, 4).frame(minHeight: 46)
            #endif
            ComposerRule().padding(.horizontal, 16)
        }
    }

    private func recipients(
        _ title: String, _ field: ComposerField, _ path: WritableKeyPath<ComposeDraft, String>
    ) -> some View {
        RecipientField(
            title: title, field: field, text: draft[keyPath: path], isEditable: canEdit, focus: $focus
        ) { text in
            edit { $0[keyPath: path] = text }
        }
    }

    /// The account is fixed before the composer opens, so this only shows it.
    private var sender: some View {
        let current = host.identities.first { $0.accountId == draft.accountId }
        let title = current?.address
        let reason = draft.threadId == nil
            ? "To send from another account, start a new message there."
            : "Replies are sent from the account that received the message."
        return HStack(alignment: .firstTextBaseline, spacing: 9) {
            Text(verbatim: title ?? "Account not available")
                .lineLimit(2).truncationMode(.middle).textSelection(.enabled)
            #if os(macOS)
            if let current, current.label != current.address {
                Text(verbatim: current.label).foregroundStyle(MailColor.secondary).font(ComposerStyle.detail)
            }
            #endif
        }
            .accessibilityElement(children: .ignore)
            .padding(.vertical, 4)
            .help(reason)
            .accessibilityLabel("From \(title ?? "an account that is not available")")
            .accessibilityHint(reason)
    }

    // MARK: Notices

    @ViewBuilder private var notices: some View {
        let issues = showsIssues && canEdit
            ? draft.issues(identities: host.identities, attachmentLimit: host.attachmentLimit) : []
        VStack(alignment: .leading, spacing: 10) {
            outboxNotice
            if case .failed(let reason) = host.status.save {
                ComposerNotice(
                    symbol: "externaldrive.badge.exclamationmark",
                    text: "Your latest changes are not saved. \(reason)", isProblem: true)
            }
            if let problem {
                ComposerNotice(symbol: "exclamationmark.triangle", text: problem, isProblem: true) {
                    Button("Dismiss") { self.problem = nil }
                }
            }
            ForEach(issues, id: \.self) {
                ComposerNotice(symbol: "exclamationmark.triangle", text: $0.message, isProblem: true)
            }
            if hasUnclearSignature {
                ComposerNotice(
                    symbol: "signature",
                    text: "Some text below the signature line was kept, because it may be yours. Check it before sending.",
                    isProblem: true
                ) {
                    Button("Dismiss") { hasUnclearSignature = false }
                }
            }
            if suggestion.canUndoAcceptance(in: draft), canEdit {
                ComposerNotice(symbol: "checkmark", text: "Suggestion added to your message.") {
                    Button("Undo") {
                        if let body = suggestion.undoAcceptance(in: draft) { edit { $0.body = body } }
                    }
                }
            }
            if canEdit { plannedTimes }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .modifier(HiddenWhenEmpty(isEmpty: !hasNotices(issues)))
    }

    private func hasNotices(_ issues: [DraftIssue]) -> Bool {
        var hasSaveProblem = false
        if case .failed = host.status.save { hasSaveProblem = true }
        return outbox != .editing || hasSaveProblem || problem != nil || !issues.isEmpty || hasUnclearSignature
            || suggestion.canUndoAcceptance(in: draft) || draft.sendAt != nil || draft.remindAt != nil
    }

    @ViewBuilder private var plannedTimes: some View {
        if let sendAt = draft.sendAt {
            ComposerNotice(
                symbol: "clock",
                text: "Set to send \(Date(unixSeconds: sendAt).composerText) from this device."
            ) {
                Button("Change") { sheet = .sendLater }
                Button("Remove") { edit { $0.sendAt = nil } }.accessibilityLabel("Remove send time")
            }
        }
        if let remindAt = draft.remindAt {
            ComposerNotice(
                symbol: "bell",
                text: "Reminder on this device \(Date(unixSeconds: remindAt).composerText) if nobody replies."
            ) {
                Button("Change") { sheet = .remind }
                Button("Remove") { edit { $0.remindAt = nil } }.accessibilityLabel("Remove reminder")
            }
        }
    }

    @ViewBuilder private var outboxNotice: some View {
        switch outbox {
        case .editing:
            EmptyView()
        case .queued(let until):
            TimelineView(.periodic(from: .now, by: 1)) { timeline in
                if outbox.canCancel(at: timeline.date) {
                    let seconds = Int(until.timeIntervalSince(timeline.date).rounded(.up))
                    ComposerNotice(symbol: "tray.and.arrow.up", text: "In the outbox. Sends in \(seconds) s.") {
                        cancelButton("Cancel sending")
                    }
                } else {
                    sendingNotice
                }
            }
        case .scheduled(let date):
            ComposerNotice(
                symbol: "clock",
                text: "Scheduled for \(date.composerText). This device must be on and online then."
            ) {
                cancelButton("Cancel and edit")
            }
        case .sending:
            sendingNotice
        case .unconfirmed:
            ComposerNotice(
                symbol: "questionmark.circle",
                text: "The mail service did not confirm this message. It may have been sent. Check your Sent mail before sending it again.",
                isProblem: true)
        case .failed(let reason):
            ComposerNotice(
                symbol: "exclamationmark.triangle", text: "Not sent. \(reason) Your draft is still here.",
                isProblem: true)
        }
    }

    private var sendingNotice: some View {
        ComposerNotice(symbol: "paperplane", text: "Sending. It can no longer be canceled.")
    }

    private func cancelButton(_ title: String) -> some View {
        Button(title) {
            isCanceling = true
            Task {
                do {
                    try await host.actions.cancelSend()
                    problem = nil
                } catch {
                    problem = "Sending was not canceled. \(error.localizedDescription)"
                }
                isCanceling = false
            }
        }
        .buttonStyle(.bordered)
        .disabled(isCanceling)
    }

    // MARK: Attachments

    @ViewBuilder private var attachments: some View {
        if !draft.attachments.isEmpty || imports.isLoading {
            ComposerRule().padding(.horizontal, 16)
            WrappingLayout(spacing: 8) {
                ForEach(Array(draft.attachments.enumerated()), id: \.offset) { index, attachment in
                    attachmentItem(attachment, at: index)
                }
                if imports.isLoading {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text("Adding files…")
                    }
                    .padding(6)
                }
            }
            .font(.callout)
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
        }
    }

    private func attachmentItem(_ attachment: ComposeAttachment, at index: Int) -> some View {
        let size = attachment.byteCount.formatted(.byteCount(style: .file))
        return HStack(spacing: 6) {
            Image(systemName: "doc").foregroundStyle(MailColor.secondary).accessibilityHidden(true)
            Text(verbatim: attachment.name).lineLimit(1).truncationMode(.middle)
            Text(size).foregroundStyle(MailColor.secondary)
            Button {
                edit { draft in
                    guard draft.attachments.indices.contains(index), draft.attachments[index] == attachment
                    else { return }
                    draft.attachments.remove(at: index)
                }
            } label: {
                Image(systemName: "xmark").padding(4).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canEdit)
            .accessibilityLabel("Remove \(attachment.name)")
        }
        .padding(.leading, 8)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
    }

    private func attach(_ result: Result<[URL], Error>) {
        switch result {
        case .failure(let error):
            problem = "No files were attached. \(error.localizedDescription)"
        case .success(let urls):
            guard canEdit else { return }
            imports.start(urls, into: editor, limit: host.attachmentLimit) { problem = $0 }
        }
    }

    // MARK: Bottom bar

    private var bottomBar: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                sendButton
                HStack(spacing: 2) {
                    titledButton("Send later", "clock", help: ComposerCommand.sendLater.help) { sheet = .sendLater }
                    titledButton(
                        "Remind me", "bell", help: "Remind me if nobody replies (\(ComposerCommand.remind.shortcutText))"
                    ) { sheet = .remind }
                }
                Spacer(minLength: 8)
                HStack(spacing: 2) {
                    deliveryButton
                    attachButton
                    iconButton("Insert snippet", "text.badge.plus", help: ComposerCommand.snippets.help) { sheet = .snippets }
                    iconMenu("Signature", "signature") { signatureItems }
                }
                suggestButton
            }
            HStack(spacing: 8) {
                sendButton
                Spacer(minLength: 8)
                attachButton
                suggestButton.labelStyle(.iconOnly)
                iconMenu("More actions", "ellipsis.circle") {
                    Button("Send later", systemImage: "clock") { sheet = .sendLater }
                    Button("Remind me", systemImage: "bell") { sheet = .remind }
                    if let delivery {
                        Button("Delivery options…", systemImage: "checkmark.message") { delivery.show() }
                    }
                    Button("Insert snippet", systemImage: "text.badge.plus") { sheet = .snippets }
                    Menu("Signature", systemImage: "signature") { signatureItems }
                }
            }
        }
        .buttonStyle(.plain)
        .foregroundStyle(MailColor.secondary)
        .tint(MailColor.secondary)
        .menuStyle(.borderlessButton)
        .disabled(!canEdit)
        .padding(.leading, 16)
        #if os(macOS)
        // The writing tools menu ends in 6 pt of its own space.
        .padding(.trailing, 10).padding(.vertical, 8)
        #else
        .padding(.trailing, 8).padding(.vertical, 10)
        #endif
    }

    private var sendButton: some View {
        Button(draft.sendAt == nil ? "Send" : "Schedule", systemImage: "paperplane") { send() }
            .buttonStyle(DeliveryButtonStyle())
            .disabled(imports.isLoading)
            .help("\(ComposerCommand.send.help). \(sendExplanation)")
            .accessibilityHint(sendExplanation)
    }

    private var sendExplanation: String {
        draft.sendAt == nil
            ? "Goes to the outbox first. You can cancel for \(host.undoSendSeconds) seconds."
            : "Waits in the outbox on this device. You can cancel until it is sent."
    }

    private var attachButton: some View {
        iconButton("Attach files", "paperclip", help: ComposerCommand.attach.help) { isPickingFiles = true }
    }

    @ViewBuilder private var deliveryButton: some View {
        if let delivery {
            let help = ComposerCommand.delivery.help
            iconButton(
                "Delivery options", delivery.enabled ? "checkmark.message.fill" : "checkmark.message",
                help: delivery.enabled ? "\(help). On: \(delivery.summary)" : help
            ) { delivery.show() }
                .accessibilityValue(delivery.enabled ? delivery.summary : "Off")
        }
    }

    @ViewBuilder private var suggestButton: some View {
        if host.handoff != nil || host.endpoint != nil || host.paired != nil || host.assistance.access != .off {
            Menu {
                if host.assistance.access != .off {
                    Button(showsSuggestion ? "Hide suggestion" : "Suggest a draft") {
                        showsSuggestion.toggle()
                    }
                }
                if let endpoint = host.endpoint {
                    Button(endpoint.isOpen ? "Hide endpoint" : "Write with endpoint") {
                        if endpoint.isOpen {
                            endpoint.close()
                        } else {
                            closeSuggestion()
                            closeWriters()
                            endpoint.open()
                        }
                    }
                }
                if let paired = host.paired {
                    Button(paired.isOpen ? "Hide paired Mac" : "Write with paired Mac") {
                        if paired.isOpen {
                            paired.close()
                        } else {
                            closeSuggestion()
                            closeWriters()
                            paired.open()
                        }
                    }
                }
                if let handoff = host.handoff {
                    Button("Hand off reply…") {
                        closeSuggestion()
                        closeWriters()
                        handoff()
                    }
                }
                if let configure = host.configureAssistance {
                    Divider()
                    Button(host.assistance.access == .off ? "Set up AI…" : "Writing settings…", action: configure)
                }
            } label: {
                Label("Writing tools", systemImage: "text.bubble")
                    #if os(iOS)
                    .padding(.horizontal, 8).touchTarget()
                    #endif
            }
            .fixedSize()
            // The shortcut only opens suggestions, so it is not promised while they are off.
            .help(host.assistance.access == .off ? "Writing tools" : "Writing tools. \(ComposerCommand.suggest.help)")
        } else if let configure = host.configureAssistance {
            titledButton("Writing tools", "text.bubble", help: "Set up writing tools", action: configure)
                .accessibilityLabel("Set up writing tools")
        }
    }

    @ViewBuilder private var signatureItems: some View {
        ForEach(signatures) { signature in
            Button(signature.name) {
                changeSignature(to: signature.text)
            }
        }
        if signatures.isEmpty { Text("No signatures for this account") }
        Divider()
        Button("No signature") {
            changeSignature(to: nil)
        }
    }

    private func changeSignature(to text: String?) {
        let known = host.signatures.map(\.text)
        edit {
            let body = MessageBody($0.body)
            hasUnclearSignature = body.keepsTextBelowSeparator(known: known)
            $0.body = body.replacingSignature(with: text, known: known)
        }
    }

    /// Shortcuts live here once, because the visible buttons change with the width.
    private var shortcuts: some View {
        ZStack {
            shortcut(.close) { close() }
            Group {
                shortcut(.send) { send() }
                shortcut(.sendLater) { sheet = .sendLater }
                shortcut(.remind) { sheet = .remind }
                if let delivery { shortcut(.delivery) { delivery.show() } }
                shortcut(.attach) { isPickingFiles = true }
                shortcut(.snippets) { sheet = .snippets }
                shortcut(.copyFields) { showCopyFields() }
                if host.assistance.access != .off {
                    shortcut(.suggest) { showsSuggestion.toggle() }
                }
            }
            .disabled(!canEdit)
        }
        .opacity(0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private func shortcut(_ command: ComposerCommand, action: @escaping () -> Void) -> some View {
        Button(command.title, action: action).keyboardShortcut(command.key, modifiers: command.modifiers)
    }

    @ViewBuilder private func sheetContent(_ sheet: ComposerSheet) -> some View {
        let now = Date()
        let sendDate = draft.sendAt.map(Date.init(unixSeconds:))
        switch sheet {
        case .sendLater:
            TimeSheet(
                title: "Send later",
                explanation: "Sent from this device, which must be on and online at that time. You can cancel until then.",
                options: TimeOption.sending(now: now),
                earliest: now.addingTimeInterval(60),
                current: sendDate,
                removeTitle: "Remove time"
            ) { date in
                edit { $0.sendAt = date?.unixSeconds }
            }
        case .remind:
            let sent = max(sendDate ?? now, now)
            TimeSheet(
                title: "Remind me if nobody replies",
                explanation: "Shown on this device only. A reply cancels it once this device has synced.",
                options: TimeOption.reminding(after: sent),
                earliest: sent.addingTimeInterval(60),
                current: draft.remindAt.map(Date.init(unixSeconds:)),
                removeTitle: "Remove reminder"
            ) { date in
                edit { $0.remindAt = date?.unixSeconds }
            }
        case .snippets:
            SnippetSheet(snippets: snippets, onInsert: insert)
        }
    }

    private func insert(_ snippet: ComposerSnippet) {
        if !bodyHandle.insert(snippet.text) {
            edit { $0.body = MessageBody($0.body).appendingToMessage(snippet.text) }
        }
    }

    // MARK: Sending

    private func send() {
        guard canEdit, !imports.isLoading else { return }
        let issues = draft.issues(identities: host.identities, attachmentLimit: host.attachmentLimit)
        showsIssues = !issues.isEmpty
        if let first = issues.first {
            AccessibilityNotification.Announcement(first.message).post()
        } else if draft.subject.allSatisfy(\.isWhitespace) {
            asksAboutSubject = true
        } else {
            submit()
        }
    }

    private func submit() {
        // An empty edit still rewrites recipients the host filled in as bare addresses.
        guard canEdit, !imports.isLoading, let submitted = editor.apply({ _ in }) else { return }
        suggestion.stop()
        closeWriters()
        problem = nil
        isSubmitting = true
        Task {
            do {
                try await host.actions.queueSend(submitted)
            } catch {
                problem = "Not added to the outbox. \(error.localizedDescription)"
            }
            isSubmitting = false
        }
    }

    // MARK: Suggestions

    @ViewBuilder private var panel: some View {
        if let endpoint = openEndpoint {
            EndpointPanel(writer: endpoint, draft: draft, canEdit: canEdit, isInstructionFocused: $isInstructing, onAccept: add)
        } else if let paired = openPaired {
            PairedWriterPanel(writer: paired, draft: draft, canEdit: canEdit, isInstructionFocused: $isInstructing, onAccept: add)
        } else {
            review
        }
    }

    /// Puts in a body that was just checked against this draft.
    private func add(_ body: String) {
        guard canEdit else { return }
        suggestion.accepted(body, into: draft)
        edit { $0.body = body }
        bodyHandle.focus()
    }

    private func closeWriters() {
        host.endpoint?.close()
        host.paired?.close()
    }

    private func closeSuggestion() {
        checking?.cancel()
        suggestion.clear()
        showsSuggestion = false
        host.assistance.dismiss?()
    }

    private var review: some View {
        SuggestionReviewView(
            session: suggestion,
            assistance: host.assistance,
            fit: suggestion.fit(with: draft, threadVersion: host.assistance.threadVersion),
            message: MessageBody(draft.body).message,
            canAccept: canEdit,
            action: $suggestionAction,
            instruction: $suggestionInstruction,
            isInstructionFocused: $isInstructing,
            onRequest: requestSuggestion,
            onAccept: acceptSuggestion,
            onOpenSource: host.actions.openSource,
            onClose: {
                host.assistance.dismiss?()
                suggestion.clear()
                showsSuggestion = false
            })
            .disabled(checking != nil)
    }

    private func requestSuggestion() {
        guard canEdit, host.assistance.access.isAllowed, let handler = host.assistance.request else { return }
        suggestion.start(
            SuggestionRequest(
                draft: draft, threadVersion: host.assistance.threadVersion,
                action: suggestionAction, instruction: suggestionInstruction),
            using: handler)
    }

    private func acceptSuggestion(_ placement: SuggestionPlacement, _ reviewedMessage: String) {
        guard canEdit, checking == nil, host.assistance.access.isAllowed,
              let requestId = suggestion.request?.id else { return }
        let snapshot = draft
        let version = host.assistance.threadVersion
        guard let body = suggestion.preview(placement, into: snapshot, reviewedMessage: reviewedMessage, threadVersion: version) else {
            problem = "The message changed. Review it again."
            return
        }
        checking = Task { @MainActor in
            defer { checking = nil }
            do {
                try await host.assistance.check?(requestId, snapshot, body)
                try Task.checkCancellation()
                guard canEdit, editor.current == snapshot, suggestion.request?.id == requestId,
                      host.assistance.access.isAllowed,
                      suggestion.accept(placement, into: snapshot, reviewedMessage: reviewedMessage, threadVersion: version) == body else {
                    problem = "The draft changed. Review it again."
                    return
                }
                edit { $0.body = body }
                host.assistance.dismiss?()
                showsSuggestion = false
                bodyHandle.focus()
            } catch is CancellationError {
                return
            } catch {
                problem = "Couldn’t verify this suggestion. Request a new one."
            }
        }
    }

    private func announce(_ phase: SuggestionSession.Phase) {
        switch phase {
        case .ready: AccessibilityNotification.Announcement("Suggested draft ready to review").post()
        case .failed: AccessibilityNotification.Announcement("The suggestion failed. Your message was not changed.").post()
        case .idle, .streaming, .stopped: break
        }
    }
}

private struct HiddenWhenEmpty: ViewModifier {
    let isEmpty: Bool

    func body(content: Content) -> some View {
        if !isEmpty { content }
    }
}
