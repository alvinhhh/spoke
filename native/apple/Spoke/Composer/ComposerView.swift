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
/// - `draft` must update synchronously. Autosave runs after the binding is set. If saving
///   assigns a new revision, write back only `revision`, never the whole saved draft, because
///   the user may have typed more by then.
/// - `undoSendSeconds` is the outbox delay the host applies. It is only used for wording.
/// - Suggestions are off unless `assistance` turns them on.
struct ComposerView: View {
    @Binding var draft: ComposeDraft
    let identities: [ComposerIdentity]
    let snippets: [ComposerSnippet]
    let signatures: [ComposerSignature]
    let status: ComposerStatus
    let assistance: ComposerAssistance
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
        self.attachmentLimit = attachmentLimit
        self.undoSendSeconds = undoSendSeconds
        self.actions = actions
    }

    var body: some View {
        // A different draft gets fresh view state, so nothing carries over between messages.
        ComposerContent(host: self).id(draft.id)
    }
}

private struct ComposerContent: View {
    let host: ComposerView

    @State private var suggestion = SuggestionSession()
    @State private var showsSuggestion = false
    @State private var suggestionAction: SuggestionAction = .write
    @State private var suggestionInstruction = ""
    @State private var showsCopyFields = false
    @State private var showsIssues = false
    @State private var sheet: ComposerSheet?
    @State private var isPickingFiles = false
    @State private var loadingFiles = 0
    @State private var isSubmitting = false
    @State private var isCanceling = false
    @State private var problem: String?
    @State private var hasLeftoverSignature = false
    @State private var asksAboutSubject = false
    @State private var asksToDiscard = false
    @State private var bodyHandle = BodyEditorHandle()
    @FocusState private var focus: ComposerField?
    @FocusState private var isInstructing: Bool

    private static let reviewAnchor = "review"

    @Environment(\.dynamicTypeSize) private var typeSize
    @ScaledMetric(relativeTo: .body) private var labelWidth: CGFloat = 58

    private var draft: ComposeDraft { host.draft }
    private var outbox: ComposerOutboxState { host.status.outbox }
    private var canEdit: Bool { outbox.allowsEditing && !isSubmitting }
    private var snippets: [ComposerSnippet] {
        host.snippets.filter { $0.accountId == nil || $0.accountId == draft.accountId }
    }
    private var signatures: [ComposerSignature] {
        host.signatures.filter { $0.accountId == draft.accountId }
    }
    private var suggestionsVisible: Bool { showsSuggestion && host.assistance.access != .off }

    var body: some View {
        GeometryReader { area in
            let isWide = area.size.width >= 780 && !typeSize.isAccessibilitySize
            VStack(spacing: 0) {
                topBar
                Divider()
                HStack(spacing: 0) {
                    // Scrolls as a whole only when the fields leave too little room to write.
                    GeometryReader { column in
                        ScrollViewReader { scroll in
                            ScrollView {
                                FillingLayout(minHeight: column.size.height) {
                                    VStack(spacing: 0) {
                                        message
                                        if suggestionsVisible, !isWide {
                                            Divider()
                                            review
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
                    if suggestionsVisible, isWide {
                        Divider()
                        review.frame(width: min(400, area.size.width * 0.4))
                    }
                }
                Divider()
                bottomBar
            }
        }
        .background(ComposerStyle.surface)
        .tint(ComposerStyle.accent)
        .background { shortcuts }
        .onAppear(perform: placeInitialFocus)
        .onDisappear { suggestion.stop() }
        .onChange(of: host.assistance.threadVersion) { suggestion.stop() }
        .onChange(of: host.assistance.access) { _, access in
            if !access.isAllowed { suggestion.clear() }
        }
        .onChange(of: suggestion.phase) { _, phase in announce(phase) }
        .fileImporter(isPresented: $isPickingFiles, allowedContentTypes: [.data], allowsMultipleSelection: true) {
            attach($0)
        }
        .sheet(item: $sheet, content: sheetContent)
        .confirmationDialog("Send without a subject?", isPresented: $asksAboutSubject, titleVisibility: .visible) {
            Button("Send without a subject") { submit() }
            Button("Add a subject", role: .cancel) { focus = .subject }
        }
        .confirmationDialog("Discard this draft?", isPresented: $asksToDiscard, titleVisibility: .visible) {
            Button("Discard draft", role: .destructive) {
                suggestion.clear()
                host.actions.discard(draft)
            }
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
        var next = draft
        change(&next)
        guard next != draft else { return }
        host.draft = next
        host.actions.autosave(next)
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

    private var topBar: some View {
        HStack(spacing: 12) {
            Button("Close") { host.actions.close() }
                .help(ComposerCommand.close.help)
            Text(draft.isIdentityLocked ? "Reply" : "New message")
                .font(.headline)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            saveStatus
            Button("Discard draft", systemImage: "trash") { asksToDiscard = true }
                .labelStyle(.iconOnly)
                .help("Discard draft")
                .disabled(!canEdit)
        }
        .buttonStyle(.borderless)
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
    }

    @ViewBuilder private var saveStatus: some View {
        switch host.status.save {
        case .unknown: EmptyView()
        case .saving: Text("Saving…").font(.caption).foregroundStyle(.secondary)
        case .saved: Text("Draft saved").font(.caption).foregroundStyle(.secondary)
        case .failed:
            Label("Draft not saved", systemImage: "exclamationmark.triangle.fill")
                .font(.caption).foregroundStyle(.orange)
        }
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
                        .foregroundStyle(.secondary)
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
                    .foregroundStyle(.secondary)
                    .frame(width: typeSize.isAccessibilitySize ? nil : labelWidth, alignment: .leading)
                    .accessibilityHidden(true)
                content().frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 5)
            Divider().padding(.leading, 16)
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

    @ViewBuilder private var sender: some View {
        let current = host.identities.first { $0.accountId == draft.accountId }
        let title = current.map { "\($0.label): \($0.address)" }
        if draft.isIdentityLocked {
            Label(title ?? "Account not available", systemImage: "lock")
                .padding(.vertical, 4)
                .help("Replies are sent from the account that received the message.")
                .accessibilityLabel("From \(title ?? "an account that is not available")")
                .accessibilityHint("Replies are sent from the account that received the message.")
        } else {
            Menu {
                ForEach(host.identities) { identity in
                    Button { changeAccount(to: identity.accountId) } label: {
                        if identity.accountId == draft.accountId {
                            Label("\(identity.label): \(identity.address)", systemImage: "checkmark")
                        } else {
                            Text("\(identity.label): \(identity.address)")
                        }
                    }
                }
            } label: {
                Text(title ?? "Choose an account")
            }
            .menuStyle(.borderlessButton)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.vertical, 4)
            .disabled(!canEdit)
            .accessibilityLabel("Send from")
            .accessibilityValue(title ?? "No account chosen")
        }
    }

    private func changeAccount(to accountId: String) {
        edit { hasLeftoverSignature = !$0.changeAccount(to: accountId, signatures: host.signatures) }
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
            if hasLeftoverSignature {
                ComposerNotice(
                    symbol: "signature",
                    text: "You edited the signature, so it was kept. Check that it suits this account.",
                    isProblem: true
                ) {
                    Button("Dismiss") { hasLeftoverSignature = false }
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
        return outbox != .editing || hasSaveProblem || problem != nil || !issues.isEmpty || hasLeftoverSignature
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
        if !draft.attachments.isEmpty || loadingFiles > 0 {
            Divider()
            WrappingLayout(spacing: 8) {
                ForEach(Array(draft.attachments.enumerated()), id: \.offset) { index, attachment in
                    attachmentItem(attachment, at: index)
                }
                if loadingFiles > 0 {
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
            Image(systemName: "doc").foregroundStyle(.secondary).accessibilityHidden(true)
            Text(verbatim: attachment.name).lineLimit(1).truncationMode(.middle)
            Text(size).foregroundStyle(.secondary)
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
            let limit = host.attachmentLimit
            loadingFiles += 1
            Task {
                var failures: [String] = []
                for url in urls {
                    let remaining = limit - draft.attachments.reduce(0) { $0 + $1.byteCount }
                    do {
                        let attachment = try await Task.detached {
                            try AttachmentLoader.load(url, remaining: remaining, limit: limit)
                        }.value
                        edit { $0.attachments.append(attachment) }
                    } catch {
                        failures.append(error.localizedDescription)
                    }
                }
                loadingFiles -= 1
                if !failures.isEmpty { problem = failures.joined(separator: " ") }
            }
        }
    }

    // MARK: Bottom bar

    private var bottomBar: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 14) {
                sendButton
                Button("Send later", systemImage: "clock") { sheet = .sendLater }
                    .help(ComposerCommand.sendLater.help)
                Button("Remind me", systemImage: "bell") { sheet = .remind }
                    .help(ComposerCommand.remind.help)
                Spacer(minLength: 12)
                attachButton
                Button("Snippets", systemImage: "text.badge.plus") { sheet = .snippets }
                    .help(ComposerCommand.snippets.help)
                Menu("Signature", systemImage: "signature") { signatureItems }.fixedSize()
                suggestButton
            }
            HStack(spacing: 18) {
                sendButton
                Spacer(minLength: 8)
                attachButton.labelStyle(.iconOnly)
                suggestButton.labelStyle(.iconOnly)
                Menu("More", systemImage: "ellipsis.circle") {
                    Button("Send later", systemImage: "clock") { sheet = .sendLater }
                    Button("Remind me", systemImage: "bell") { sheet = .remind }
                    Button("Insert snippet", systemImage: "text.badge.plus") { sheet = .snippets }
                    Menu("Signature", systemImage: "signature") { signatureItems }
                }
                .labelStyle(.iconOnly)
                .fixedSize()
            }
        }
        .buttonStyle(.borderless)
        .menuStyle(.borderlessButton)
        .disabled(!canEdit)
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
    }

    private var sendButton: some View {
        Button(draft.sendAt == nil ? "Send" : "Schedule", systemImage: "paperplane") { send() }
            .buttonStyle(.borderedProminent)
            .tint(ComposerStyle.accentFill)
            .disabled(loadingFiles > 0)
            .help("\(ComposerCommand.send.help). \(sendExplanation)")
            .accessibilityHint(sendExplanation)
    }

    private var sendExplanation: String {
        draft.sendAt == nil
            ? "Goes to the outbox first. You can cancel for \(host.undoSendSeconds) seconds."
            : "Waits in the outbox on this device. You can cancel until it is sent."
    }

    private var attachButton: some View {
        Button("Attach", systemImage: "paperclip") { isPickingFiles = true }
            .help(ComposerCommand.attach.help)
            .accessibilityLabel("Attach files")
    }

    @ViewBuilder private var suggestButton: some View {
        if host.assistance.access != .off {
            Button("Suggest", systemImage: "text.bubble") { showsSuggestion.toggle() }
                .help(ComposerCommand.suggest.help)
                .accessibilityLabel(showsSuggestion ? "Hide suggested draft" : "Suggest a draft")
        }
    }

    @ViewBuilder private var signatureItems: some View {
        ForEach(signatures) { signature in
            Button(signature.name) {
                edit { $0.body = MessageBody($0.body).replacingSignature(with: signature.text) }
                hasLeftoverSignature = false
            }
        }
        if signatures.isEmpty { Text("No signatures for this account") }
        Divider()
        Button("No signature") {
            edit { $0.body = MessageBody($0.body).replacingSignature(with: nil) }
            hasLeftoverSignature = false
        }
    }

    /// Shortcuts live here once, because the visible buttons change with the width.
    private var shortcuts: some View {
        ZStack {
            shortcut(.close) { host.actions.close() }
            Group {
                shortcut(.send) { send() }
                shortcut(.sendLater) { sheet = .sendLater }
                shortcut(.remind) { sheet = .remind }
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
        guard canEdit, loadingFiles == 0 else { return }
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
        guard canEdit else { return }
        suggestion.stop()
        problem = nil
        isSubmitting = true
        let submitted = draft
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

    private var review: some View {
        SuggestionReviewView(
            session: suggestion,
            access: host.assistance.access,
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
                suggestion.clear()
                showsSuggestion = false
            })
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
        guard canEdit, host.assistance.access.isAllowed else { return }
        let body = suggestion.accept(
            placement, into: draft, reviewedMessage: reviewedMessage,
            threadVersion: host.assistance.threadVersion)
        guard let body else {
            problem = "Your message changed, so the suggestion was not added. Review it again."
            return
        }
        edit { $0.body = body }
        showsSuggestion = false
        bodyHandle.focus()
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
