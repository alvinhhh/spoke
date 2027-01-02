import SwiftUI
import UniformTypeIdentifiers

/// Kept by the editing session so a window close, keyboard shortcut and
/// application quit can all check the same input before saving.
@MainActor
final class ComposerInput {
    enum Hold: String, LocalizedError {
        case files = "Wait for files to finish or cancel the import."
        case text = "Finish entering text in the message, then try again."
        var errorDescription: String? { rawValue }
    }

    let imports = AttachmentImport()
    let body = BodyEditorHandle()

    func hold(for text: String) -> Hold? {
        if imports.isLoading { return .files }
        return body.isReady(for: text) ? nil : .text
    }
}

/// Writes one message. The host owns the draft, storage and the outbox.
///
///     ComposerView(
///         draft: $draft,
///         input: session.input,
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
///             openSource: { link, _, _ in reader.show(link.messageId) }))
///
/// - `draft` must update synchronously. Each edit raises `revision` by one, sets the binding
///   and then autosaves that same value. Never write a saved draft or its revision back,
///   because the user may have typed more by then.
/// - The account is chosen before the composer opens and cannot be changed in it. To send from
///   another account, open a new draft with a new ID.
/// - `undoSendSeconds` sets the earliest follow-up for an immediate send.
/// - Suggestions are off unless `assistance` turns them on.
/// - On a Mac, `inlineReply` in the environment lays a reply out below the message it answers.
///   Keep the composer in one place in the view tree and change only its frame, so that the
///   caret, undo history and focus survive.
struct ComposerView: View {
    @Binding var draft: ComposeDraft
    let input: ComposerInput
    let identities: [ComposerIdentity]
    let snippets: [ComposerSnippet]
    let signatures: [ComposerSignature]
    let status: ComposerStatus
    let assistance: ComposerAssistance
    let isForward: Bool
    /// The draft was queued with Send separately before, so a group needs a confirmation.
    let wasSeparate: Bool
    let configureAssistance: (() -> Void)?
    let handoff: (() -> Void)?
    let showOriginal: (() -> Void)?
    /// Names the message `showOriginal` opens. Nil while that is not known.
    let replyTarget: ReplyTarget?
    let reviewConversation: (() -> Void)?
    /// The writing service selected for this mailbox.
    let endpoint: EndpointWriter?
    /// Available on phones for eligible replies.
    let paired: PairedWriter?
    let attachmentLimit: Int
    let undoSendSeconds: Int
    /// Queues a draft that is gone on another device, once the user chose to send it anyway.
    let sendMissing: (@MainActor (ComposeDraft) async throws -> Void)?
    let sendMissingAndDone: (@MainActor (ComposeDraft) async throws -> Void)?
    let actions: ComposerActions

    init(
        draft: Binding<ComposeDraft>,
        input: ComposerInput,
        identities: [ComposerIdentity],
        snippets: [ComposerSnippet] = [],
        signatures: [ComposerSignature] = [],
        status: ComposerStatus = ComposerStatus(),
        assistance: ComposerAssistance = .off,
        isForward: Bool = false,
        wasSeparate: Bool = false,
        configureAssistance: (() -> Void)? = nil,
        handoff: (() -> Void)? = nil,
        showOriginal: (() -> Void)? = nil,
        replyTarget: ReplyTarget? = nil,
        reviewConversation: (() -> Void)? = nil,
        endpoint: EndpointWriter? = nil,
        paired: PairedWriter? = nil,
        attachmentLimit: Int = 18_000_000,
        undoSendSeconds: Int = 10,
        sendMissing: (@MainActor (ComposeDraft) async throws -> Void)? = nil,
        sendMissingAndDone: (@MainActor (ComposeDraft) async throws -> Void)? = nil,
        actions: ComposerActions
    ) {
        _draft = draft
        self.input = input
        self.identities = identities
        self.snippets = snippets
        self.signatures = signatures
        self.status = status
        self.assistance = assistance
        self.isForward = isForward
        self.wasSeparate = wasSeparate
        self.configureAssistance = configureAssistance
        self.handoff = handoff
        self.showOriginal = showOriginal
        self.replyTarget = replyTarget
        self.reviewConversation = reviewConversation
        self.endpoint = endpoint
        self.paired = paired
        self.attachmentLimit = attachmentLimit
        self.undoSendSeconds = undoSendSeconds
        self.sendMissing = sendMissing
        self.sendMissingAndDone = sendMissingAndDone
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
    let compactRequest: String?
    let addsFooter: Bool
    let unavailable: Bool
    let show: @MainActor @Sendable () -> Void
}

extension EnvironmentValues {
    @Entry var composeDelivery: ComposeDelivery?
    @Entry var composeAccountColor: Color = MailColor.read
}

/// Buttons, shortcuts and confirmations all check the writing and attachment state.
enum ComposerSendAction {
    case button, shortcut, confirmSubject, confirmMissing, confirmSeparate, confirmGroup

    @MainActor
    func perform(canEdit: Bool, importing: Bool, hold: ComposerSendHold?, isInstructing: Bool,
                 announce: (String) -> Void, problem: (String) -> Void, proceed: () -> Void) {
        guard canEdit, !importing else { return }
        if let hold {
            announce(hold.text)
            return
        }
        if self == .shortcut, isInstructing {
            problem("Not sent. You were typing in the writing tools. Choose Send, or go back to your message first.")
            return
        }
        proceed()
    }
}

private struct ComposerContent: View {
    @Environment(\.composeDelivery) private var delivery
    #if os(macOS)
    @Environment(\.inlineReply) private var inline
    /// The recipient and subject fields of an inline reply, once they were needed.
    @State private var showsFields = false
    /// The composer asked for the whole window itself, so it also gives it back.
    @State private var expandedForPanel = false
    #endif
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
    #if os(macOS)
    @State private var isPickingPhoto = false
    #endif
    private var imports: AttachmentImport { host.input.imports }
    @State private var isSubmitting = false
    @State private var checking: Task<Void, Never>?
    @State private var isCanceling = false
    @State private var problem: String?
    @State private var hasUnclearSignature = false
    @State private var subjectConfirmation: ComposerSendConfirmation?
    /// The exact draft the engine refused because it is gone on another device, while asking about it.
    @State private var missingDraft: ComposerSendConfirmation?
    /// Asks who can see whom, for separate messages and for a group that was separate before.
    @State private var audienceConfirmation: ComposerSendConfirmation?
    @State private var isReviewingSeparate = false
    #if os(iOS)
    /// Waits for the sheet to close, so that a question about the send can be shown.
    @State private var approvedAudience: ComposerSendConfirmation?
    #endif
    @State private var asksToDiscard = false
    @Environment(\.composeAccountColor) private var accountColor
    #if os(iOS)
    @State private var showsRoute = false
    @State private var senderVisible = false
    @State private var editingEnvelope = false
    @ScaledMetric(relativeTo: .body) private var largeBodyMinimum: CGFloat = 144
    #endif
    private var bodyHandle: BodyEditorHandle { host.input.body }
    @FocusState private var focus: ComposerField?
    @FocusState private var isInstructing: Bool

    private static let reviewAnchor = "review"
    private static let noticeAnchor = "notices"
    @State private var revealNotice = 0
    @State private var announcedSaveFailure = false

    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.locale) private var locale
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
    private var emptyReply: Bool {
        draft.emptyReply(signature: signatures.first(where: \.isDefault)?.text ?? "")
    }

    private var suggestionsVisible: Bool { showsSuggestion && host.assistance.access != .off }
    private var openEndpoint: EndpointWriter? { host.endpoint.flatMap { $0.isOpen ? $0 : nil } }
    private var openPaired: PairedWriter? { host.paired.flatMap { $0.isOpen ? $0 : nil } }
    private var panelVisible: Bool { suggestionsVisible || openEndpoint != nil || openPaired != nil }
    // Keep the message in place while typing. Full reviews need their own space.
    private var compactPrompt: Bool {
        #if os(macOS)
        if let openEndpoint { return openEndpoint.usesCompactPrompt }
        return suggestionsVisible && openPaired == nil
            && suggestion.phase == .idle && host.assistance.access.isAllowed
            && host.assistance.tools.contains(host.assistance.tool)
        #else
        false
        #endif
    }

    /// The draft stays editable meanwhile. Only sending waits.
    private var hold: ComposerSendHold? {
        if host.status.senderUnavailable { return .senderUnavailable }
        if let openEndpoint { return ComposerSendHold(openEndpoint.step) }
        if let openPaired { return ComposerSendHold(openPaired.step) }
        if checking != nil || suggestion.isEditing { return .reviewing }
        // Edited text can be empty and still be up for review.
        let hasText = !suggestion.text.isEmpty || suggestion.isEdited
        if let pending = ComposerSendHold(suggestion.phase, isShown: suggestionsVisible, hasText: hasText) {
            return pending
        }
        #if os(iOS)
        if suggestionsVisible { return .requesting }
        #endif
        return nil
    }

    private var layout: some View {
        GeometryReader { area in
            let isWide = !compactPrompt && area.size.width >= 780 && !typeSize.isAccessibilitySize
            let panelWidth = min(400, area.size.width * 0.4)
            let bars = barInsets(width: area.size.width, panelWidth: panelVisible && isWide ? panelWidth + 0.5 : 0)
            #if os(macOS)
            let short = inline != nil && (InlineReplyLayout.isShort(area.size.height)
                || (inline?.expanded == false && fieldsVisible))
            #else
            let short = false
            #endif
            VStack(spacing: 0) {
                #if os(macOS)
                if let inline {
                    replyBar(inline)
                } else {
                    topBar(titleBar: area.safeAreaInsets.top, insets: bars)
                }
                #else
                topBar(titleBar: area.safeAreaInsets.top, insets: bars)
                ComposerRule()
                #endif
                HStack(spacing: 0) {
                    GeometryReader { column in
                        let text = textColumn(width: column.size.width)
                        let panelHeight = isWide || compactPrompt ? nil : max(280, column.size.height * 0.5)
                        #if os(macOS)
                        PinnedHeaderLayout(inline: inline?.expanded == false) {
                            header(text, short: short)
                            GeometryReader { rest in
                                writingArea(text, height: rest.size.height,
                                            panelHeight: panelHeight.map { min($0, max(0, rest.size.height)) })
                            }
                        }
                        #else
                        // Keep the draft editable above its own review, with independent scrolling.
                        let available = column.size.height
                        let pinned = suggestionsVisible && !isWide
                        let editorHeight = pinned ? PhoneReviewSpace.editorHeight(available) : available
                        VStack(spacing: 0) {
                            writingArea(text, height: editorHeight, panelHeight: pinned ? nil : panelHeight)
                                .frame(height: editorHeight)
                                .clipped()
                            if pinned {
                                ComposerRule()
                                panel
                            }
                        }
                        #endif
                    }
                    if panelVisible, isWide {
                        ComposerRule(axis: .vertical)
                        panel.frame(width: panelWidth)
                    }
                }
                #if os(iOS)
                if !suggestionsVisible || isWide {
                    ComposerRule()
                    bottomBar(insets: bars)
                }
                #else
                if compactPrompt {
                    writingPanel
                        .frame(maxWidth: ComposerColumn.measure)
                        .padding(.horizontal, ComposerColumn.margin)
                        .padding(.vertical, 10)
                }
                if inline == nil { ComposerRule() }
                bottomBar(insets: bars, short: short)
                #endif
            }
            #if os(macOS)
            .ignoresSafeArea(.container, edges: .top)
            #endif
        }
        #if os(macOS)
        .background(inline == nil ? ComposerStyle.surface : MailColor.raised)
        #else
        .background(ComposerStyle.surface)
        #endif
        .tint(tint)
        .background { shortcuts }
        #if os(macOS)
        .background {
            ComposerKeys { command in
                guard canEdit, sheet == nil, !isPickingFiles, !isPickingPhoto, bodyHandle.formatting.link == nil, !asksToDiscard,
                      subjectConfirmation == nil, missingDraft == nil, audienceConfirmation == nil else { return false }
                switch command {
                case .send: send(.shortcut, intent: .send)
                case .sendAndDone where canSendAndDone: send(.shortcut, intent: .sendAndDone)
                case .sendSeparately where offersSeparateSend: send(.shortcut, intent: .sendSeparately)
                case .cc, .bcc:
                    guard !panelVisible else { return false }
                    showCopyFields(command == .cc ? .cc : .bcc)
                default: return false
                }
                return true
            }
        }
        #endif
    }

    private var tint: Color {
        #if os(macOS)
        // Beside the inbox the accent means unread.
        if inline != nil { return MailColor.ink }
        #endif
        return ComposerStyle.accent
    }

    private func textColumn(width: CGFloat) -> ComposerColumn {
        let stacks = typeSize.isAccessibilitySize
        #if os(macOS)
        if let inline {
            if compactRoute != nil {
                return ComposerColumn(replyInset: inline.leading)
            }
            return ComposerColumn(
                width: width, labelWidth: labelWidth, stacksLabels: stacks, replyLeading: inline.leading)
        }
        #endif
        return ComposerColumn(width: width, labelWidth: labelWidth, stacksLabels: stacks)
    }

    /// The bars follow the text of an inline reply. Anywhere else they fill the window.
    /// `panelWidth` is zero unless the writing panel is beside the message.
    private func barInsets(width: CGFloat, panelWidth: CGFloat) -> EdgeInsets {
        var insets = EdgeInsets(top: 0, leading: ComposerColumn.margin, bottom: 0, trailing: ComposerColumn.margin)
        #if os(macOS)
        if inline != nil {
            let column = textColumn(width: width - panelWidth)
            insets.leading = column.leading
            insets.trailing = panelWidth + column.trailing
        }
        #endif
        return insets
    }

    private var editingSession: some View {
        layout
        .onAppear {
            #if os(macOS)
            bodyHandle.onBacktab = { [focus = $focus, showsFields = $showsFields] in
                showsFields.wrappedValue = true
                focus.wrappedValue = .subject
            }
            #else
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
            bodyHandle.onBacktab = nil
            #if os(macOS)
            bodyHandle.cancelInitialFocus()
            #endif
        }
        .onChange(of: canEdit) {
            if !canEdit { checking?.cancel() }
            guard !canEdit, imports.isLoading else { return }
            reportImportProblem("Files that were still being added were not attached.")
            imports.cancel()
        }
        .onChange(of: host.assistance.threadVersion) {
            // A check that is still running compares with the thread as it was.
            checking?.cancel()
            suggestion.stop()
        }
        .onChange(of: host.assistance.access) {
            checking?.cancel()
            suggestion.clear()
            host.assistance.dismiss?()
        }
        .onChange(of: suggestion.phase) { _, phase in announce(phase) }
        .onChange(of: showsSuggestion) {
            if showsSuggestion {
                closeWriters()
            } else {
                // Nothing is added once the review is out of sight.
                checking?.cancel()
                suggestion.finishEditing()
            }
        }
        .onChange(of: panelVisible) {
            if !panelVisible, canEdit, focus == nil { bodyHandle.focus() }
        }
        .onChange(of: problem) { if let problem { announceProblem(problem) } }
        .onChange(of: host.status.save) {
            // Keep the caret visible and avoid repeating a disk error on every edit.
            switch host.status.save {
            case .failed(let reason, _) where !announcedSaveFailure:
                announcedSaveFailure = true
                AccessibilityNotification.Announcement("Draft not saved. \(reason)").post()
            case .saved: announcedSaveFailure = false
            default: break
            }
        }
        .onChange(of: outbox.deliveryProblem) {
            if let message = outbox.deliveryProblem { announceProblem(message) }
        }
    }

    /// An edited suggestion was checked against the draft and thread as they were.
    private var reviewingSession: some View {
        editingSession
        .onChange(of: reviewInput) { recheckSuggestion() }
        .onChange(of: suggestion.isAcceptable) {
            if suggestionsVisible, suggestion.isEdited, suggestion.isAcceptable {
                AccessibilityNotification.Announcement(suggestion.questions.isEmpty
                    ? "Edited suggestion ready to review"
                    : "Edited suggestion ready to review. Check the notes before sending.").post()
            }
        }
        .onChange(of: suggestion.editCheck) {
            guard suggestionsVisible else { return }
            switch suggestion.editCheck {
            case .failed:
                AccessibilityNotification.Announcement("Couldn’t check your edit. Your message was not changed.").post()
            case .invalid(let reason):
                AccessibilityNotification.Announcement(reason).post()
            default: break
            }
        }
    }

    private var placedSession: some View {
        reviewingSession
        #if os(macOS)
        .onChange(of: envelopeSize, initial: true) { _, size in inline?.resize?(size) }
        // Once open, the fields stay open until the user folds them. They must not go while
        // someone is still typing in one.
        .onChange(of: ReplyRecipients(draft).needsFields, initial: true) { _, needed in
            if needed { showsFields = true }
        }
        .onChange(of: focus) { if focus != nil { showsFields = true } }
        // A suggestion cannot be reviewed well in the height of a reply.
        .onChange(of: panelVisible) {
            guard let inline else { return }
            if panelVisible, !inline.expanded {
                expandedForPanel = true
                inline.toggle()
            } else if !panelVisible, expandedForPanel {
                expandedForPanel = false
                if inline.expanded { inline.toggle() }
            }
        }
        .onChange(of: inline?.expanded) { if inline?.expanded != true { expandedForPanel = false } }
        // Canceling is offered in the notice, which a short reply may have scrolled away.
        .onChange(of: outbox) { if inline != nil, outbox != .editing { revealNotice += 1 } }
        #endif
    }

    private var separatingSession: some View {
        placedSession
        #if os(iOS)
        // An alert is too small for 25 addresses in large text.
        .sheet(isPresented: Binding(get: { audienceConfirmation != nil },
                                    set: { if !$0 { audienceConfirmation = nil } }), onDismiss: {
            let approved = approvedAudience
            approvedAudience = nil
            if let approved { sendConfirmed(approved) }
        }) {
            if let confirmation = audienceConfirmation {
                AudienceSheet(confirmation: confirmation,
                              sender: senderDescription,
                              canSeparate: canSeparate) {
                    approvedAudience = confirmation
                }
            }
        }
        #else
        .mailPrompt(audienceConfirmation.map { $0.separate?.title(for: $0.draft) ?? GroupSend.title(for: $0.draft) } ?? "Send?",
                    isPresented: Binding(get: { audienceConfirmation != nil },
                                         set: { if !$0 { audienceConfirmation = nil } }),
                    presenting: audienceConfirmation) { confirmation in
            MailPromptAction("Cancel", role: .cancel) {}
            MailPromptAction(confirmation.action) { sendConfirmed(confirmation) }
                .keyboardShortcut(confirmation.isGroup ? nil : .defaultAction)
        } message: { confirmation in
            Text(verbatim: confirmation.separate?.details(for: confirmation.draft, from: senderDescription)
                 ?? GroupSend.details(for: confirmation.draft, from: senderDescription, canSeparate: canSeparate))
        }
        #endif
        .onChange(of: draft.revision) { _, revision in
            if audienceConfirmation?.draft.revision != revision { audienceConfirmation = nil }
        }
    }

    private func sendConfirmed(_ confirmation: ComposerSendConfirmation) {
        guard draft.matchesWrite(confirmation.draft) else {
            problem = "The draft changed. Choose \(confirmation.intent.title(for: draft)) again."
            return
        }
        send(confirmation.isGroup ? .confirmGroup : .confirmSeparate, intent: confirmation.intent,
             approved: confirmation.draft, separate: confirmation.separate, isGroup: confirmation.isGroup)
    }

    private var canSeparate: Bool { offersSeparateSend && SeparateSend.recipients(in: draft) != nil }

    private var senderDescription: String {
        host.identities.first { $0.accountId == draft.accountId }?.senderDescription ?? "an account that is not available"
    }

    var body: some View {
        separatingSession
        .fileImporter(isPresented: $isPickingFiles, allowedContentTypes: [.data], allowsMultipleSelection: true) {
            attach($0)
        }
        #if os(macOS)
        .background {
            Color.clear.frame(width: 0, height: 0)
                .fileImporter(isPresented: $isPickingPhoto, allowedContentTypes: [.png, .jpeg, .gif]) { result in
                    insertPhoto(result)
                }
        }
        .sheet(item: Binding(get: { bodyHandle.formatting.link }, set: { bodyHandle.formatting.link = $0 }),
               onDismiss: { bodyHandle.focus() }) { edit in
            ComposerLinkSheet(editor: bodyHandle.formatting, edit: edit)
        }
        #endif
        .sheet(item: $sheet, content: sheetContent)
        .mailPrompt((subjectConfirmation?.action ?? "Send") + " without a subject?", isPresented: Binding(get: { subjectConfirmation != nil },
            set: { if !$0 { subjectConfirmation = nil } }), titleVisibility: .visible, presenting: subjectConfirmation) { confirmation in
            MailPromptAction(confirmation.action) {
                guard confirmation.approves(draft, intent: confirmation.intent) else { return }
                send(.confirmSubject, intent: confirmation.intent)
            }
            MailPromptAction("Add a subject", role: .cancel) { focus = .subject }
        }
        // The question was about the draft as it was.
        .onChange(of: draft.revision) { missingDraft = nil; subjectConfirmation = nil }
        .mailPrompt((missingDraft?.action ?? "Send") + " anyway?", isPresented: Binding(get: { missingDraft != nil }, set: { if !$0 { missingDraft = nil } }),
               presenting: missingDraft) { refused in
            MailPromptAction("Cancel", role: .cancel) {}.keyboardShortcut(.defaultAction)
            MailPromptAction(refused.action + " anyway", role: .destructive) { send(.confirmMissing, intent: refused.intent, approved: refused.draft, separate: refused.separate, isGroup: refused.isGroup) }
        } message: { _ in
            Text("The draft is missing from the server. It may have been sent on another device. Check Sent first.")
        }
        .mailPrompt("Discard this draft?", isPresented: $asksToDiscard, titleVisibility: .visible) {
            MailPromptAction("Keep draft", role: .cancel) {}
            MailPromptAction("Discard draft", role: .destructive) { discard() }
        } message: {
            Text("This removes the draft and its attachments.")
        }
    }

    /// Scrolls as a whole only when what is in it leaves too little room to write.
    /// `panelHeight` is nil when the writing panel is beside the message instead of below it.
    private func writingArea(_ column: ComposerColumn, height: CGFloat, panelHeight: CGFloat?) -> some View {
        ScrollViewReader { scroll in
            ScrollView {
                FillingLayout(minHeight: height) {
                    VStack(spacing: 0) {
                        message(column, height: height)
                        if panelVisible, let panelHeight {
                            ComposerRule()
                            panel
                                .frame(height: panelHeight)
                                .id(Self.reviewAnchor)
                                .onAppear { scroll.scrollTo(Self.reviewAnchor, anchor: .bottom) }
                        }
                    }
                }
            }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: revealNotice) { scroll.scrollTo(Self.noticeAnchor, anchor: .top) }
            #if os(iOS)
            .onChange(of: focus) {
                if let focus { scroll.scrollTo(focus, anchor: .center) }
            }
            #endif
            .onChange(of: height) {
                // Keep the review in view when the keyboard comes or goes for it.
                if isInstructing { scroll.scrollTo(Self.reviewAnchor, anchor: .bottom) }
            }
        }
    }

    // MARK: Editing

    /// Every user edit goes through here, so each one is autosaved and none can slip in
    /// while the message is in the outbox.
    private func edit(_ change: (inout ComposeDraft) -> Void) {
        guard canEdit else { return }
        editor.apply(change)
    }

    private func bodyReady() -> Bool {
        guard bodyHandle.isReady(for: draft.body) else {
            problem = ComposerInput.Hold.text.rawValue
            return false
        }
        return true
    }

    private func retrySave() {
        guard canEdit, host.status.save.canRetry, let current = editor.current else { return }
        if let hold = host.input.hold(for: current.body) {
            problem = hold.rawValue
            return
        }
        // Reconcile the same revision first. An earlier write may already be durable.
        host.actions.autosave(current)
    }

    private func close() {
        if let hold = host.input.hold(for: draft.body) {
            problem = hold.rawValue
            return
        }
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
            #if os(macOS)
            bodyHandle.requestInitialFocus(at: end)
            #else
            Task { bodyHandle.focus(at: end) }
            #endif
        }
    }

    // MARK: Top bar

    private var heading: String {
        #if os(iOS)
        if host.isForward { return "Forward" }
        #endif
        return draft.threadId == nil ? "New message" : "Reply"
    }

    /// `titleBar` is the height of the window's title bar, or zero in a sheet. The header takes
    /// that row over instead of adding one below it. Its close button stays even beside the
    /// window's own, which does not go through `ComposerActions.close`.
    /// `short` gives some of the row's height to the text of an inline reply.
    private func topBar(titleBar: CGFloat, insets: EdgeInsets) -> some View {
        #if os(macOS)
        // 78 clears the window's buttons, as in the inbox. 8 puts the glyphs on the 16 pt text margin.
        let start: CGFloat = titleBar > 0 ? 78 : 8
        #endif
        return HStack(spacing: 6) {
            #if os(iOS)
            iconButton("Close and keep draft", "xmark", help: ComposerCommand.close.help) { close() }
            phoneHeading
            #else
            closeButton
                .fixedSize(horizontal: true, vertical: false)
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text(heading).font(.body.weight(.semibold)).foregroundStyle(MailColor.ink)
                    .lineLimit(1).accessibilityAddTraits(.isHeader)
                    .layoutPriority(2)
                if let show = host.showOriginal {
                    Button(action: show) {
                        originalLabel
                            .padding(.horizontal, 4)
                            .frame(minHeight: ComposerStyle.target)
                    }
                    .buttonStyle(ComposerToolStyle())
                    .foregroundStyle(MailColor.read)
                    .keyboardShortcut("o", modifiers: [.command, .shift])
                    .help(host.replyTarget.map { "Show original from \($0.details(locale)) (⇧⌘O)" }
                          ?? "Show the message this draft replies to (⇧⌘O)")
                    .accessibilityLabel("Show original")
                    .accessibilityInputLabels(["Show original", "Show original details"])
                    .accessibilityValue(Text(verbatim: host.replyTarget?.details(locale) ?? ""))
                    .accessibilityIdentifier("compose.original")
                    // Takes the room that the heading and the save status leave.
                    .layoutPriority(1)
                }
                Spacer(minLength: 4)
                // Keeps its width, so that saving while someone types doesn't move the label.
                ZStack(alignment: .trailingFirstTextBaseline) {
                    Text("Saving…").hidden()
                    saveStatus
                }
                .fixedSize()
                .layoutPriority(2)
            }
            .font(ComposerStyle.detail).foregroundStyle(MailColor.secondary)
            #endif
            iconButton("Discard draft", "trash") { asksToDiscard = true }.disabled(!canEdit)
        }
        #if os(macOS)
        // The window's edge is over the writing panel while that is open.
        .padding(.leading, start).padding(.trailing, (panelVisible ? ComposerColumn.margin : insets.trailing) - 8)
        .frame(height: titleBar > 0 ? titleBar : 40)
        #else
        .padding(.horizontal, 8).frame(minHeight: 54)
        // Same limit as the bar at the bottom, so that both leave room to write.
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        #endif
    }

    #if os(iOS)
    /// The save status goes below at the largest sizes, where it would squeeze the title.
    private var phoneHeading: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: 10))
        return layout {
            VStack(alignment: .leading, spacing: 1) {
                Text(heading).font(.body.weight(.semibold)).foregroundStyle(MailColor.ink)
                    .lineLimit(1).accessibilityAddTraits(.isHeader)
                    .accessibilityIdentifier("compose.title")
            }
            .layoutPriority(1)
            saveStatus.frame(maxWidth: .infinity, alignment: typeSize.isAccessibilitySize ? .leading : .trailing)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 6)
        .font(ComposerStyle.detail).foregroundStyle(MailColor.secondary)
    }
    #endif

    #if os(macOS)
    private var compactRoute: (recipient: String, sender: ComposerIdentity)? {
        guard !fieldsVisible, (host.replyTarget?.newer ?? 0) == 0,
              let identity = host.identities.first(where: { $0.accountId == draft.accountId }) else { return nil }
        let recipients = ReplyRecipients(draft)
        guard recipients.sharesLine(with: identity), let recipient = recipients.lines.first?.addresses.first,
              recipient.count + identity.senderWithLabel.count <= 72 else { return nil }
        return (recipient, identity)
    }

    /// Keep every address visible. Copies, aliases and multiple recipients use the full rows.
    private func replyBar(_ layout: InlineReplyLayout) -> some View {
        HStack(alignment: .center, spacing: 5) {
            if let route = compactRoute {
                ViewThatFits(in: .horizontal) {
                    HStack(alignment: .firstTextBaseline, spacing: 14) {
                        replyDestination(route.recipient)
                        replySender(route.sender)
                    }.fixedSize()
                    VStack(alignment: .leading, spacing: 1) {
                        replyDestination(route.recipient)
                        replySender(route.sender)
                    }.fixedSize(horizontal: false, vertical: true)
                }
                .layoutPriority(1)
            } else {
                Label(InlineReplyLayout.title(newer: host.replyTarget?.newer),
                      systemImage: "arrowshape.turn.up.left")
                    .font(.body.weight(.medium)).foregroundStyle(MailColor.ink)
                    .accessibilityAddTraits(.isHeader)
            }
            Spacer(minLength: 2)
            if !fieldsVisible && !copyFieldsVisible { copyButtons }
            if let show = host.showOriginal {
                Button(action: show) {
                    ViewThatFits(in: .horizontal) {
                        Label("Show original", systemImage: "text.quote").labelStyle(.titleAndIcon).fixedSize()
                        Text("Original").fixedSize()
                        Image(systemName: "text.quote")
                    }
                    .foregroundStyle(MailColor.secondary)
                    .padding(.horizontal, 6).frame(minHeight: 26).contentShape(Rectangle())
                }
                .buttonStyle(ComposerToolStyle())
                .help(host.replyTarget.map { "Show original from \($0.details(locale)) (⇧⌘O)" }
                      ?? "Show original (⇧⌘O)")
                .accessibilityLabel(layout.showsOriginal ? "Show original details" : "Show original")
                .keyboardShortcut("o", modifiers: [.command, .shift])
                .accessibilityValue(Text(verbatim: host.replyTarget?.details(locale) ?? ""))
                .accessibilityIdentifier("compose.original")
            }
            iconButton(layout.expanded ? "Collapse reply" : "Expand reply",
                       layout.expanded ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                       help: (layout.expanded ? "Collapse reply" : "Expand reply") + " (⇧⌘E)", action: layout.toggle)
                .keyboardShortcut("e", modifiers: [.command, .shift])
                .accessibilityIdentifier("compose.expand")
            if !layout.hasBackButton {
                iconButton("Close and keep draft", "xmark", help: ComposerCommand.close.help) { close() }
                    .accessibilityIdentifier("compose.close")
            }
        }
        .font(.system(size: 13))
        .padding(.leading, layout.leading).padding(.trailing, layout.leading - 6)
        .padding(.top, 10).padding(.bottom, 5)
    }

    private func replyDestination(_ recipient: String) -> some View {
        Button {
            showsFields = true
            focus = .to
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 7) {
                Text("To").foregroundStyle(MailColor.secondary)
                Text(verbatim: recipient).mailAddressLayout().fontWeight(.medium).foregroundStyle(MailColor.ink)
                disclosure("chevron.down")
            }
            .padding(.horizontal, 6).padding(.vertical, 4)
            .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .padding(.leading, -6)
        .help("Edit recipients and subject")
        .accessibilityLabel(Text(verbatim: "To \(recipient)"))
        .accessibilityHint("Edit recipients and subject")
        .accessibilityIdentifier("compose.fields")
    }

    private func replySender(_ identity: ComposerIdentity) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Text("From").foregroundStyle(MailColor.secondary)
            Text(verbatim: identity.address).mailAddressLayout().foregroundStyle(MailColor.ink)
            if identity.senderWithLabel != identity.address {
                Text(verbatim: identity.label).mailAddressLayout()
                    .font(ComposerStyle.detail.weight(.semibold)).foregroundStyle(accountColor)
            }
        }
        .help("Replies are sent from the account that received the message.")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("From")
        .accessibilityValue(Text(verbatim: identity.senderWithLabel))
        .accessibilityHint("Replies are sent from the account that received the message.")
    }

    /// Shows its shortcut wherever there is room. While a writing panel is open, Escape closes
    /// that first, so the shortcut is hidden but keeps its place.
    private var closeButton: some View {
        let command = ComposerCommand.close
        return Button { close() } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 0) {
                    icon("xmark")
                    Text(command.shortcutText).font(.caption).foregroundStyle(MailColor.secondary)
                        .padding(.trailing, 7)
                        .opacity(panelVisible ? 0 : 1)
                }
                .fixedSize()
                icon("xmark")
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(panelVisible ? command.title : command.help)
        .accessibilityLabel(command.title)
        .accessibilityIdentifier("compose.close")
    }

    /// Shortens the sender before anything else, and never the time. Names neither while the
    /// original is in view, because both are right above.
    @ViewBuilder private var originalLabel: some View {
        if let target = host.replyTarget {
            ViewThatFits(in: .horizontal) {
                namedOriginal(target)
                namedOriginal(target, senderWidth: 72)
                genericOriginalLabel
            }
        } else {
            genericOriginalLabel
        }
    }

    private var genericOriginalLabel: some View {
        ViewThatFits(in: .horizontal) {
            Label("Show original", systemImage: "text.quote").labelStyle(.titleAndIcon).fixedSize()
            Image(systemName: "text.quote")
        }
    }

    /// With `senderWidth`, the label fits as soon as that much of the name does.
    private func namedOriginal(
        _ target: ReplyTarget, senderWidth: CGFloat? = nil
    ) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 4) {
            Image(systemName: "text.quote").padding(.trailing, 2)
            Text(verbatim: target.sender).lineLimit(1).truncationMode(.tail).frame(idealWidth: senderWidth)
            Text(verbatim: "· " + target.time(locale)).foregroundStyle(MailColor.secondary).fixedSize()
        }
    }
    #endif

    @ViewBuilder private var saveStatus: some View {
        switch host.status.save {
        case .unknown: EmptyView()
        case .saving: Text("Saving…")
        case .saved:
            ViewThatFits(in: .horizontal) {
                Text("Draft saved").fixedSize()
                Text("Saved").accessibilityLabel("Draft saved")
            }
            #if os(macOS)
            .help(draft.sendAt == nil ? "Saved to Drafts" : "Choose Schedule to queue this draft")
            #endif
        case .failed(let reason, _):
            Button { revealNotice += 1 } label: {
                Label {
                    Text("Draft not saved").foregroundStyle(MailColor.ink)
                } icon: {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MailColor.flag)
                }
                .touchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityHint("Show save error")
            .help(reason)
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
            .accessibilityShowsLargeContentViewer { Label(name, systemImage: symbol) }
    }

    private func iconMenu(_ name: String, _ symbol: String, @ViewBuilder items: () -> some View) -> some View {
        Menu { items() } label: { icon(symbol) }
            .menuIndicator(.hidden).fixedSize()
            // AppKit shrinks a borderless menu to its glyph, whatever the frame inside the label.
            .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
            .pointerHighlight()
            .help(name)
            .accessibilityLabel(name)
            .accessibilityShowsLargeContentViewer { Label(name, systemImage: symbol) }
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

    #if os(macOS)
    /// The sender never scrolls away, which is why the bar at the bottom does not repeat it. The
    /// other fields scroll only when a long list of people would leave too little room to write.
    @ViewBuilder private func header(_ column: ComposerColumn, short: Bool) -> some View {
        if compactRoute != nil {
            Color.clear.frame(height: 0)
        } else {
            addressFields(column, short: short)
        }
    }

    private func addressFields(_ column: ComposerColumn, short: Bool) -> some View {
        VStack(spacing: 0) {
            row("From", column, short: short) { senderLine(short: short) }
                .fixedSize(horizontal: false, vertical: true)
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(spacing: 0) {
                        if fieldsVisible { fields(column, short: short) } else { foldedRecipients(column, short: short) }
                    }
                }
                .scrollBounceBehavior(.basedOnSize)
                // The place to type is at the end of its field.
                .onChange(of: focus) { if let focus { scroll.scrollTo(focus, anchor: .bottom) } }
                .onChange(of: [draft.to, draft.cc, draft.bcc]) {
                    if let focus { scroll.scrollTo(focus, anchor: .bottom) }
                }
            }
            if fieldsVisible { ComposerRule().padding(.top, 6) }
        }
    }

    /// A line each for To, Cc and Bcc, below the sender and with the same left edge.
    private func foldedRecipients(_ column: ComposerColumn, short: Bool) -> some View {
        let lines = ReplyRecipients(draft).lines
        return ForEach(lines, id: \.title) { line in
            row(line.title, column, short: short) {
                recipientSummary(line, isFirst: line == lines.first, short: short)
            }
        }
    }

    /// Only an inline reply that shares the window with its original folds the fields.
    private var fieldsVisible: Bool { showsFields || !canFoldFields }

    private var envelopeSize: InlineReplyLayout.Envelope {
        guard fieldsVisible else { return .folded }
        return copyFieldsVisible ? .copies : .subject
    }

    private var canFoldFields: Bool { inline?.canFold(draft) == true }

    @ViewBuilder private func senderLine(short: Bool) -> some View {
        if fieldsVisible, canFoldFields {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                sender(short: short)
                Button(action: foldFields) { disclosure("chevron.up").padding(4).contentShape(Rectangle()) }
                    .buttonStyle(ComposerToolStyle())
                    .help("Hide recipient and subject fields")
                    .accessibilityLabel("Hide recipient and subject fields")
                    .accessibilityIdentifier("compose.fields")
            }
        } else {
            sender(short: short)
        }
    }

    /// Every line opens the fields. Only the first one shows it.
    private func recipientSummary(_ line: ReplyRecipients.Line, isFirst: Bool, short: Bool) -> some View {
        Button { showsFields = true } label: {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Text(verbatim: line.addresses.joined(separator: ", ")).multilineTextAlignment(.leading)
                if isFirst { disclosure("chevron.down") }
            }
            .padding(.vertical, short ? 3 : 4)
            .padding(.horizontal, 6)
            .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        // The hover background is wider than the text, which keeps the left edge of the message.
        .padding(.horizontal, -6)
        .foregroundStyle(MailColor.ink)
        .help("Show recipient and subject fields")
        .accessibilityLabel(line.spoken)
        .accessibilityHint("Shows the recipient and subject fields")
        .accessibilityIdentifier(isFirst ? "compose.fields" : "compose.fields." + line.title.lowercased())
    }

    private func disclosure(_ symbol: String) -> some View {
        Image(systemName: symbol).font(.system(size: 10, weight: .semibold)).foregroundStyle(MailColor.secondary)
    }

    private func foldFields() {
        let wasTyping = focus != nil
        showsFields = false
        if wasTyping { bodyHandle.focus() }
    }
    #endif

    #if os(iOS)
    /// Keep the beginning of the message in view even when the full form
    /// would fill a screen. Tapping the envelope reveals all editable fields.
    @ViewBuilder private func phoneHeader(_ column: ComposerColumn) -> some View {
        let identity = host.identities.first { $0.accountId == draft.accountId }
        if typeSize.isAccessibilitySize, !editingEnvelope, !copyFieldsVisible,
           !host.status.senderUnavailable, !showsIssues, !host.isForward,
           let route = ReplyAddressSummary(draft, identity: identity) {
            Button { editingEnvelope = true } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(verbatim: route.fromLabel)
                            .fontWeight(.medium)
                            .foregroundStyle(MailColor.secondary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Image(systemName: "chevron.down").font(.caption2.weight(.semibold))
                            .accessibilityHidden(true)
                    }
                    Text(verbatim: route.sender)
                    Text(verbatim: "To " + route.recipient)
                    Text(verbatim: draft.subject)
                        .font(.subheadline.weight(.medium)).foregroundStyle(MailColor.ink)
                }
                .font(.footnote).foregroundStyle(MailColor.read)
                .mailAddressLayout().multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, ComposerColumn.margin)
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("compose.envelope")
            .accessibilityLabel("Show recipients and subject")
            .accessibilityValue(Text(verbatim: "From " + (identity?.senderWithLabel ?? route.sender)
                + ", to " + route.recipient + ", subject " + draft.subject))
            ComposerRule().padding(.horizontal, ComposerColumn.margin)
        } else {
            row("From", column) { sender().accessibilityIdentifier("compose.from") }
                .onGeometryChange(for: Bool.self) { row in
                    guard let viewport = row.bounds(of: .scrollView) else { return false }
                    return viewport.minY <= 0 && viewport.maxY >= row.size.height
                } action: { senderVisible = $0 }
                .onDisappear { senderVisible = false }
            fields(column)
        }
    }
    #endif

    @ViewBuilder private func fields(_ column: ComposerColumn, short: Bool = false) -> some View {
        row("To", column, short: short) {
            let recipientsLayout = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(alignment: .leading, spacing: 4))
                : AnyLayout(HStackLayout(alignment: .firstTextBaseline))
            recipientsLayout {
                recipients("To", .to, \.to)
                if !copyFieldsVisible { copyButtons }
            }
        }
        .id(ComposerField.to)
        if copyFieldsVisible {
            row("Cc", column, short: short) { recipients("Cc", .cc, \.cc) }.id(ComposerField.cc)
            row("Bcc", column, short: short) { recipients("Bcc", .bcc, \.bcc) }.id(ComposerField.bcc)
        }
        row("Subject", column, short: short) {
            TextField("", text: Binding(
                get: { draft.subject },
                set: { new in edit { $0.subject = new.split(whereSeparator: \.isNewline).joined(separator: " ") } }),
                axis: typeSize.isAccessibilitySize ? .vertical : .horizontal)
                .lineLimit(1...4)
                .textFieldStyle(.plain)
                .focused($focus, equals: .subject)
                .onSubmit { bodyHandle.focus() }
                .disabled(!canEdit)
                .accessibilityLabel("Subject")
                .padding(.vertical, 4)
        }
        .id(ComposerField.subject)
    }

    private func message(_ column: ComposerColumn, height: CGFloat) -> some View {
        #if os(macOS)
        let inset: CGFloat = inline?.expanded == false && height < 200 ? 4 : 10
        #else
        let inset: CGFloat = 10
        #endif
        return VStack(spacing: 0) {
            notices
                .padding(.leading, noticeLeading(column) - ComposerColumn.margin)
                .padding(.trailing, column.trailing - ComposerColumn.margin)
                .id(Self.noticeAnchor)
            #if os(iOS)
            phoneHeader(column)
            #endif
            messageEditor(column, inset: inset)
            .overlay(alignment: .topLeading) {
                if draft.body.isEmpty || (draft.body.hasPrefix("\n\n") && emptyReply) {
                    Text(draft.threadId == nil ? "Write your message" : "Write a reply")
                        #if os(macOS)
                        .font(.system(size: BodyEditor.fontSize))
                        #endif
                        .foregroundStyle(MailColor.fieldHint)
                        .padding(.leading, column.leading)
                        .padding(.trailing, column.trailing)
                        .padding(.vertical, inset)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .frame(minHeight: bodyMinimum, idealHeight: bodyMinimum, maxHeight: .infinity)
            attachments(column)
            #if os(iOS)
            if let target = host.replyTarget, let show = host.showOriginal, !panelVisible {
                ReplyExcerpt(target: target, open: show, review: host.reviewConversation, availableHeight: height)
                    .padding(.horizontal, ComposerColumn.margin)
                    .padding(.bottom, 8)
            }
            #endif
        }
    }

    private func messageEditor(_ column: ComposerColumn, inset: CGFloat) -> BodyEditor {
        var editor = BodyEditor(
            text: draft.body, isEditable: canEdit, leading: column.leading, trailing: column.trailing,
            handle: bodyHandle, verticalInset: inset
        ) { text in
            edit { $0.editPlainText(text) }
        }
        #if os(macOS)
        editor.runs = draft.formatting ?? []
        editor.files = draft.attachments
        editor.onFormattedEdit = { text, runs, photos in
            edit { $0.applyEditorContent(text, runs: runs, photos: photos) }
        }
        editor.onPastePhoto = { bytes in addPhoto(bytes, load: AttachmentLoader.clipboardPicture) }
        #endif
        return editor
    }

    /// Two scroll views would compete for the pointer if a short reply asked for more than it has.
    private var bodyMinimum: CGFloat {
        #if os(macOS)
        if inline?.expanded == false { return 96 }
        #else
        // Leave room for complete lines above the original at large type sizes.
        if typeSize.isAccessibilitySize { return max(180, largeBodyMinimum) }
        #endif
        return 180
    }

    private func noticeLeading(_ column: ComposerColumn) -> CGFloat {
        #if os(macOS)
        if inline != nil { return column.leading }
        #endif
        return ComposerColumn.margin
    }

    private var copyFieldsVisible: Bool { showsCopyFields || !draft.cc.isEmpty || !draft.bcc.isEmpty }

    private var copyButtons: some View {
        HStack(spacing: 1) {
            copyButton("Cc", .cc, .cc)
            copyButton("Bcc", .bcc, .bcc)
        }
        .disabled(!canEdit)
        .fixedSize()
    }

    private func copyButton(_ title: String, _ field: ComposerField, _ command: ComposerCommand) -> some View {
        Button { showCopyFields(field) } label: {
            Text(verbatim: title).fontWeight(.medium)
                .foregroundStyle(MailColor.secondary)
                #if os(macOS)
                .padding(.horizontal, 7).frame(minHeight: 26)
                #else
                .frame(minWidth: 44, minHeight: 44)
                #endif
                .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(command.help)
        .accessibilityLabel(command.title)
        .accessibilityIdentifier("compose.show." + title.lowercased())
    }

    private func showCopyFields(_ field: ComposerField) {
        guard canEdit, sheet == nil, !isPickingFiles, !asksToDiscard, !panelVisible,
              subjectConfirmation == nil, missingDraft == nil, audienceConfirmation == nil else { return }
        showsCopyFields = true
        #if os(macOS)
        bodyHandle.cancelInitialFocus()
        showsFields = true
        #else
        editingEnvelope = true
        #endif
        focus = field
    }

    /// The label hangs to the left of the message text, so the values share its left edge. In an
    /// inline reply it ends right beside its value, because the column of the senders is far away.
    private func row(
        _ title: String, _ column: ComposerColumn, short: Bool = false, @ViewBuilder content: () -> some View
    ) -> some View {
        var start = ComposerColumn.margin, end = ComposerColumn.margin
        var labelEdge = Alignment.leading
        #if os(macOS)
        if inline != nil {
            start = max(start, column.leading - ComposerColumn.labelGap - labelWidth)
            end = column.trailing
            labelEdge = .trailing
        }
        #endif
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: ComposerColumn.labelGap))
        return VStack(spacing: 0) {
            layout {
                Text(title)
                    .foregroundStyle(MailColor.secondary)
                    .frame(width: typeSize.isAccessibilitySize ? nil : labelWidth, alignment: labelEdge)
                    .accessibilityHidden(true)
                content().frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.leading, start)
            .padding(.trailing, end)
            #if os(macOS)
            .padding(.vertical, short ? 0 : 2).frame(minHeight: short ? 22 : 30)
            #else
            // A recipient is a 44 pt target. Every row is as tall, so From and To line up.
            .padding(.vertical, 4).frame(minHeight: 52)
            #endif
            #if os(iOS)
            ComposerRule().padding(.horizontal, 16)
            #endif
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
    private func sender(short: Bool = false) -> some View {
        let current = host.identities.first { $0.accountId == draft.accountId }
        let title = current?.address
        let reason = draft.threadId == nil
            ? "To send from another account, start a new message there."
            : "Replies are sent from the account that received the message."
        #if os(macOS)
        // Always the whole address. A label that does not fit beside it goes below.
        let content = WrappingLayout(spacing: 9) {
            Text(verbatim: title ?? "Account not available").textSelection(.enabled)
            if let current, !current.label.isEmpty, current.label.caseInsensitiveCompare(current.address) != .orderedSame {
                Text(verbatim: current.mailbox.map { "through " + $0 } ?? current.label)
                    .font(ComposerStyle.detail.weight(.medium))
                    .foregroundStyle(accountColor)
                    .lineLimit(1).truncationMode(.middle)
            }
        }
        #else
        let content = WrappingLayout(spacing: 8) {
            Text(verbatim: title ?? "Account not available")
                .mailAddressLayout()
                .fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            if let current, !current.label.isEmpty, current.label.caseInsensitiveCompare(current.address) != .orderedSame {
                Text(verbatim: current.mailbox.map { "Through " + $0 } ?? current.label)
                    .mailAddressLayout()
                    .font(.subheadline.weight(.medium)).foregroundStyle(accountColor)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        #endif
        return content
            .accessibilityElement(children: .ignore)
            .accessibilityAddTraits(.isStaticText)
            .padding(.vertical, short ? 3 : 4)
            .help(reason)
            .accessibilityLabel("From")
            .accessibilityValue(Text(verbatim: current?.senderWithLabel ?? "Account not available"))
            .accessibilityHint(reason)
    }

    // MARK: Notices

    @ViewBuilder private var notices: some View {
        let issues = showsIssues && canEdit
            ? draft.issues(identities: host.identities, attachmentLimit: host.attachmentLimit, undoSendSeconds: host.undoSendSeconds) : []
        VStack(alignment: .leading, spacing: 10) {
            outboxNotice
            if case .failed(let reason, _) = host.status.save {
                ComposerNotice(
                    symbol: "externaldrive.badge.exclamationmark",
                    text: "Changes not saved. \(reason)", isProblem: true) {
                    if host.status.save.canRetry && canEdit {
                        Button("Try again") { retrySave() }
                            .accessibilityLabel("Try saving draft again")
                    }
                }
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
                        guard bodyReady() else { return }
                        if let current = editor.current, let restored = suggestion.undoAcceptance(in: current) {
                            edit { $0 = restored }
                        }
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
            || suggestion.canUndoAcceptance(in: draft) || hasPlannedTimes
    }

    private var hasPlannedTimes: Bool {
        #if os(macOS)
        // The send time stays beside Schedule, even with a long message.
        draft.remindAt != nil
        #else
        draft.sendAt != nil || draft.remindAt != nil
        #endif
    }

    private func plannedSendTime(_ sendAt: Int64) -> some View {
        let date = Date(unixSeconds: sendAt)
        // Removing the time changes Schedule to Send. Keep that choice in the picker.
        return TimelineView(.everyMinute) { clock in
            plannedTime(
                date.deliveryTime(relativeTo: clock.date, locale: locale), symbol: "clock", picker: .sendLater,
                help: "Change send time · \(date.composerText)"
            ) { time in
                canEdit ? Text("\(time) · Not scheduled yet") : time
            }
            .accessibilityLabel("Change send time")
            .accessibilityValue(canEdit ? "\(date.composerText), not scheduled yet" : date.composerText)
            .accessibilityHint("Opens the time picker. Choose Schedule to confirm.")
            #if os(macOS)
            .desktopIdentifier("compose.changeSendTime")
            #endif
        }
        .font(.callout)
    }

    @ViewBuilder private var plannedTimes: some View {
        if hasPlannedTimes {
            WrappingLayout(spacing: 8) {
                #if os(iOS)
                if let sendAt = draft.sendAt {
                    plannedSendTime(sendAt)
                }
                #endif
                if let remindAt = draft.remindAt {
                    HStack(spacing: 0) {
                        plannedTime(Date(unixSeconds: remindAt).composerText, symbol: "bell", picker: .remind,
                                    help: "Change reminder") { date in
                            Text("Remind me \(date) if no reply")
                        }
                        .accessibilityHint("Opens the reminder time picker.")
                        iconButton("Remove reminder", "xmark") { edit { $0.remindAt = nil } }
                    }
                }
            }
            .font(.callout)
        }
    }

    private func plannedTime(
        _ time: String, symbol: String, picker: ComposerSheet, help: String, label: (Text) -> Text
    ) -> some View {
        let date = Text(verbatim: time).fontWeight(.medium).foregroundColor(accountColor)
        return Button { sheet = picker } label: {
            HStack(spacing: 6) {
                Image(systemName: symbol).accessibilityHidden(true)
                label(date)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .foregroundStyle(MailColor.secondary)
            .padding(.horizontal, 4)
            .frame(minHeight: ComposerStyle.target)
            .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(help)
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
                text: "Scheduled for \(date.composerText). \(MailQueue.schedulingNote)"
            ) {
                cancelButton("Cancel and edit")
            }
        case .sending:
            sendingNotice
        case .unconfirmed, .failed:
            if let message = outbox.deliveryProblem {
                ComposerNotice(
                    symbol: outbox == .unconfirmed ? "questionmark.circle" : "exclamationmark.triangle",
                    text: message, isProblem: true)
            }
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

    @ViewBuilder private func attachments(_ column: ComposerColumn) -> some View {
        let inlineFiles = draft.inlineFiles
        let files = draft.attachments.enumerated().filter { !inlineFiles.contains($0.offset) }
        if !files.isEmpty || imports.isLoading {
            #if os(iOS)
            ComposerRule().padding(.horizontal, 16)
            #endif
            WrappingLayout(spacing: 8) {
                ForEach(files, id: \.offset) { index, attachment in
                    attachmentItem(attachment, at: index)
                }
                if imports.isLoading {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text("Adding files…")
                        Button("Cancel import") { imports.cancel() }
                            .buttonStyle(.borderless)
                    }
                    .padding(6)
                }
            }
            .font(.callout)
            .padding(.leading, column.leading)
            .padding(.trailing, column.trailing)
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
                    draft.removeFile(at: index)
                }
            } label: {
                Image(systemName: "xmark").padding(4).touchTarget().contentShape(Rectangle())
            }
            .buttonStyle(ComposerToolStyle())
            .disabled(!canEdit)
            .accessibilityLabel("Remove \(attachment.name)")
        }
        .padding(.leading, 8)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(.separator))
    }

    private func reportImportProblem(_ message: String) {
        problem = [problem, message].compactMap { $0 }.joined(separator: " ")
    }

    private func attach(_ result: Result<[URL], Error>) {
        switch result {
        case .failure(let error):
            reportImportProblem("No files were attached. \(error.localizedDescription)")
        case .success(let urls):
            guard canEdit else { return }
            imports.start(urls, into: editor, limit: host.attachmentLimit, onFailure: reportImportProblem)
        }
    }

    #if os(macOS)
    private func insertPhoto(_ result: Result<URL, Error>) {
        switch result {
        case .failure:
            reportImportProblem("Couldn’t open the photo. Choose a PNG, JPEG or GIF.")
        case .success(let url):
            addPhoto(url, load: AttachmentLoader.loadInBackground)
        }
    }

    private func addPhoto<Input: Sendable>(_ input: Input, load: @escaping AttachmentImport.Reader<Input>) {
        guard canEdit, bodyReady() else { return }
        let selection = bodyHandle.formatting.view?.selectedRange()
        let original = draft.body
        imports.read([input], into: editor, limit: host.attachmentLimit, load: load, insertInline: { file, index in
            let format = bodyHandle.formatting
            guard format.view?.selectedRange() == selection, format.view?.string.utf8.elementsEqual(original.utf8) == true,
                  let preview = BodyTypography.preview(file),
                  format.insertPicture(index: index, preview: preview) else {
                reportImportProblem("The photo was attached as a file.")
                return false
            }
            return true
        }, onFailure: reportImportProblem)
    }

    private var formatButton: some View {
        let format = bodyHandle.formatting
        return Button {
            format.visible.toggle()
            bodyHandle.focus()
        } label: {
            Text("Aa").font(.system(size: 15, weight: .medium))
                .foregroundStyle(format.visible ? MailColor.accent : MailColor.secondary)
                .frame(width: ComposerStyle.target, height: ComposerStyle.target)
                .background(format.visible ? MailColor.wash : .clear, in: RoundedRectangle(cornerRadius: 6))
                .contentShape(Rectangle())
        }
        .buttonStyle(ComposerToolStyle())
        .help(format.visible ? "Hide formatting" : "Formatting options")
        .accessibilityLabel("Formatting options")
        .accessibilityAddTraits(format.visible ? .isSelected : [])
        .accessibilityIdentifier("compose.formatting")
    }
    #endif

    // MARK: Bottom bar

    private func bottomBar(insets: EdgeInsets, short: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            #if os(macOS)
            if bodyHandle.formatting.visible, canEdit {
                FormattingBar(editor: bodyHandle.formatting) { isPickingPhoto = true }
                    .padding(.bottom, 7)
            }
            #endif
            sendFacts
            sendActions
        }
        .padding(.leading, insets.leading)
        #if os(macOS)
        // The last menu ends in 6 pt of its own space.
        .padding(.trailing, insets.trailing - 6).padding(.vertical, short ? 5 : 8)
        .padding(.bottom, inline == nil ? 0 : (short ? 5 : 9))
        #else
        .padding(.trailing, 8).padding(.vertical, 10)
        #endif
        // Beyond this the bar would leave a phone no room to write. The same facts are in the
        // fields above at full size.
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }

    private static let factsGap: CGFloat = 8

    /// Who gets the message, right where it is sent. A phone adds the sender, whose field scrolls.
    @ViewBuilder private var sendFacts: some View {
        if let hold {
            Label {
                Text(hold.text).foregroundStyle(MailColor.ink)
            } icon: {
                Image(systemName: "pause.circle").foregroundStyle(MailColor.flag)
            }
            .font(ComposerStyle.detail)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
            .padding(.bottom, Self.factsGap)
        } else {
            let audience = ComposerAudience(draft)
            #if os(macOS)
            if let warning = audience.problem ?? (delivery?.unavailable == true ? "Check delivery options" : nil) {
                Label(warning, systemImage: "exclamationmark.triangle")
                    .font(ComposerStyle.detail)
                    .foregroundStyle(MailColor.flag)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.bottom, Self.factsGap)
            }
            #else
            // Leave the full route one tap away. Only one address can
            // truncate here, so an alias can never merge with its mailbox.
            let current = host.identities.first { $0.accountId == draft.accountId }
            let target = audience.singleAddress ?? audience.text
            let details = facts(audience, route: route(to: target))
            let line = ViewThatFits(in: .horizontal) {
                // The sender row scrolls with the message. While the whole
                // address is in view, keep the account and destination here.
                // Aliases always show both the sender and mailbox.
                if senderVisible, !typeSize.isAccessibilitySize, let current,
                   current.mailbox == nil, current.senderWithLabel != current.senderDescription,
                   let recipient = audience.singleAddress {
                    Text(facts(audience, route: strong(current.label) + AttributedString(" to ") + strong(recipient)))
                        .fixedSize(horizontal: true, vertical: false)
                        .accessibilityLabel(Text(details))
                }
                Text(facts(audience, route: senderFacts + AttributedString(" to ") + strong(target)))
                    .fixedSize(horizontal: true, vertical: false)
                    .accessibilityLabel(Text(details))
                Button { showsRoute = true } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        VStack(alignment: .leading, spacing: 2) {
                            ViewThatFits(in: .horizontal) {
                                Text(senderFacts).fixedSize(horizontal: true, vertical: false)
                                Text(verbatim: current?.address ?? "Account not available")
                                    .mailAddressLayout()
                                    .fontWeight(.semibold).foregroundStyle(MailColor.ink)
                                    .lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                                    .truncationMode(.middle)
                            }
                            Text(verbatim: audience.compactStatus(request: delivery?.compactRequest,
                                                                     addsFooter: delivery?.addsFooter == true))
                                .foregroundStyle(audience.incomplete == 0 ? MailColor.ink : MailColor.flag)
                                .lineLimit(2)
                        }
                        Image(systemName: "info.circle").accessibilityHidden(true)
                    }
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(details))
                .accessibilityHint("Show delivery details")
                .mailPrompt("Delivery details", isPresented: $showsRoute) {
                    MailPromptAction("Done", role: .cancel) {}
                } message: { Text(details) }
            }
            .accessibilityIdentifier("compose.route")
            line
                .font(.footnote)
                .foregroundStyle(MailColor.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.bottom, Self.factsGap)
            #endif
        }
    }

    private func strong(_ text: String) -> AttributedString {
        var part = AttributedString(text)
        part.foregroundColor = MailColor.ink
        return part
    }

    #if os(iOS)
    /// The account and address, or for an alias the address and the mailbox it goes through.
    private var senderFacts: AttributedString {
        guard let sender = host.identities.first(where: { $0.accountId == draft.accountId }) else {
            return AttributedString("From ") + strong("an account that is not available")
        }
        var address = strong(sender.address)
        address.inlinePresentationIntent = .stronglyEmphasized
        if let mailbox = sender.mailbox {
            return AttributedString("From ") + address + AttributedString(" through ") + strong(mailbox)
        }
        guard sender.senderWithLabel != sender.senderDescription else { return AttributedString("From ") + address }
        return strong(sender.label) + AttributedString(" · ") + address
    }
    #endif

    private func route(to target: String) -> AttributedString {
        let sender = host.identities.first { $0.accountId == draft.accountId }
        #if os(iOS)
        let address = sender?.senderWithLabel
        #else
        let address = sender?.senderDescription
        #endif
        return AttributedString("From ") + strong(address ?? "an account that is not available")
            + AttributedString(" to ") + strong(target)
    }

    private func facts(_ audience: ComposerAudience, route: AttributedString) -> AttributedString {
        var line = route
        func add(_ fact: AttributedString) {
            if !line.characters.isEmpty { line += AttributedString(" · ") }
            line += fact
        }
        if let problem = audience.problem { add(strong(problem)) }
        if let delivery, delivery.enabled {
            // The image service can still refuse, so this is not yet a fact about the message.
            add(strong("\(delivery.summary) requested"))
        }
        if delivery?.unavailable == true { add(strong("Check delivery options")) }
        if delivery?.addsFooter == true {
            add(AttributedString("“Sent with Spoke” footer"))
        }
        return line
    }

    #if os(macOS)
    private func desktopSendActions(compact: Bool, directDone: Bool = false,
                                    showLaterTitle: Bool = false, showTimeAbove: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if showTimeAbove, let time = draft.sendAt {
                plannedSendTime(time)
            }
            HStack(spacing: compact ? 4 : 8) {
                desktopSendButton(showOptions: !directDone, showShortcut: !compact || !showLaterTitle)
                if directDone {
                    Button { send(.button, intent: .sendAndDone) } label: {
                        HStack(spacing: 5) {
                            if !compact { Image(systemName: "checkmark.circle") }
                            Text(ComposerSendIntent.sendAndDone.title(for: draft))
                        }
                        .padding(.horizontal, 6).frame(minHeight: ComposerStyle.target)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(ComposerToolStyle())
                    .foregroundStyle(MailColor.read)
                    .fixedSize()
                    .disabled(imports.isLoading || hold != nil || emptyReply)
                    .desktopIdentifier("compose.sendAndDone")
                    .help(sendDoneHelp)
                }
                if let time = draft.sendAt {
                    if !showTimeAbove { plannedSendTime(time).fixedSize() }
                } else {
                    Button { sheet = .sendLater } label: {
                        HStack(spacing: 5) {
                            if !compact || !showLaterTitle { Image(systemName: "calendar.badge.clock") }
                            if !compact || showLaterTitle {
                                Text("Send later…").desktopIdentifier("compose.sendLaterTitle")
                            }
                        }
                        .padding(.horizontal, compact && !showLaterTitle ? 0 : 6)
                        .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(ComposerToolStyle())
                    .foregroundStyle(MailColor.read)
                    .accessibilityLabel("Send later")
                    .fixedSize()
                    .help(ComposerCommand.sendLater.help)
                }
                Spacer(minLength: 4)
                Group {
                    formatButton
                    if !compact, !bodyHandle.formatting.visible {
                        iconButton("Insert link", "link", help: "Insert link  ⌘K") { bodyHandle.formatting.startLink() }
                    }
                    iconButton("Attach files", "paperclip", help: ComposerCommand.attach.help) { isPickingFiles = true }
                    if draft.remindAt == nil {
                        iconButton("Remind me", "bell", help: ComposerCommand.remind.help) { sheet = .remind }
                    }
                    if compact {
                        writingTools(title: "AI").labelStyle(.titleOnly)
                    } else {
                        suggestButton.labelStyle(.titleAndIcon)
                    }
                }
                .modifier(QuietTool())
                if inline != nil, case .failed = host.status.save {
                    saveStatus.font(ComposerStyle.detail)
                }
                iconMenu("More actions", "ellipsis") { moreItems }
                    .modifier(QuietTool())
            }
        }
    }
    #endif

    private var sendActions: some View {
        ViewThatFits(in: .horizontal) {
            #if os(macOS)
            desktopSendActions(compact: false, directDone: canSendAndDone)
            if draft.sendAt == nil {
                desktopSendActions(compact: true, directDone: canSendAndDone, showLaterTitle: true)
            }
            if canSendAndDone {
                desktopSendActions(compact: true, directDone: true)
                if draft.sendAt == nil {
                    desktopSendActions(compact: true, showLaterTitle: true)
                }
            }
            desktopSendActions(compact: true)
            if draft.sendAt != nil { desktopSendActions(compact: true, showTimeAbove: true) }
            #else
            HStack(spacing: 8) {
                sendButton
                titledButton(draft.sendAt == nil ? "Send later" : "Change time", "clock", help: ComposerCommand.sendLater.help) { sheet = .sendLater }
                    .modifier(QuietTool(isTitled: true))
                Spacer(minLength: 8)
                Group {
                    titledButton("Attach", "paperclip", help: ComposerCommand.attach.help) { isPickingFiles = true }
                        .accessibilityLabel("Attach files")
                    suggestButton
                    Menu { moreItems } label: { menuLabel("More", "ellipsis.circle") }
                        .fixedSize()
                        .pointerHighlight(outset: ComposerStyle.menuOutset)
                        .help("Reminder, delivery options, snippets and signature")
                }
                .modifier(QuietTool(isTitled: true))
            }
            HStack(spacing: 8) {
                sendButton
                Spacer(minLength: 8)
                Group { compactTools }.modifier(QuietTool())
            }
            // Keep a writing area when the keyboard and large text compete for height.
            HStack(spacing: 8) {
                sendButton
                Spacer(minLength: 0)
                iconMenu("More actions", "ellipsis.circle") {
                    Button("Attach files", systemImage: "paperclip") { isPickingFiles = true }
                    suggestButton
                    moreItems
                }
            }
            #endif
            VStack(alignment: .leading, spacing: 4) {
                #if os(macOS)
                if let sendAt = draft.sendAt { plannedSendTime(sendAt) }
                #endif
                sendButton
                HStack(spacing: 8) { compactTools }.modifier(QuietTool())
            }
        }
        .disabled(!canEdit)
    }

    @ViewBuilder private var compactTools: some View {
        #if os(macOS)
        formatButton
        #endif
        iconButton("Attach files", "paperclip", help: ComposerCommand.attach.help) { isPickingFiles = true }
        suggestButton.labelStyle(.iconOnly)
        iconMenu("More actions", "ellipsis.circle") {
            #if os(macOS)
            Button(draft.sendAt == nil ? "Send later" : "Change time", systemImage: "clock") { sheet = .sendLater }
            #endif
            moreItems
        }
    }

    @ViewBuilder private var sendAndDoneItem: some View {
        if canSendAndDone {
            Button(ComposerSendIntent.sendAndDone.title(for: draft), systemImage: "checkmark.circle") {
                send(.button, intent: .sendAndDone)
            }
            .disabled(imports.isLoading || hold != nil || emptyReply)
            .accessibilityIdentifier("compose.sendAndDone")
            .help(sendDoneHelp)
        }
    }

    @ViewBuilder private var sendSeparatelyItem: some View {
        if offersSeparateSend {
            Button(ComposerSendIntent.sendSeparately.title(for: draft) + "…", systemImage: "person.2") {
                send(.button, intent: .sendSeparately)
            }
            .disabled(imports.isLoading || hold != nil || isReviewingSeparate)
            .accessibilityIdentifier("compose.sendSeparately")
            .help(separateHelp)
        }
    }

    @ViewBuilder private var moreItems: some View {
        Button(draft.remindAt == nil ? "Remind me" : "Change reminder", systemImage: "bell") { sheet = .remind }
        if let review = host.reviewConversation {
            Button("Review conversation", systemImage: "bubble.left.and.text.bubble.right", action: review)
                .accessibilityIdentifier("compose.conversation")
        }
        #if os(iOS)
        if let show = host.showOriginal {
            Button("Show original", systemImage: "text.quote", action: show)
                .accessibilityValue(Text(verbatim: host.replyTarget?.details(locale) ?? ""))
                .accessibilityIdentifier("compose.original")
        }
        #endif
        if let delivery {
            Button("Delivery options…", systemImage: "checkmark.message") { delivery.show() }
                .accessibilityValue(delivery.unavailable ? "Options unavailable" :
                                        (delivery.addsFooter ? "Sent with Spoke footer on" : "Sent with Spoke footer off"))
        }
        Button("Insert snippet", systemImage: "text.badge.plus") { sheet = .snippets }
        Menu("Signature", systemImage: "signature") { signatureItems }
        #if os(macOS)
        if inline != nil {
            Divider()
            Button("Discard draft…", systemImage: "trash", role: .destructive) { asksToDiscard = true }
                .disabled(!canEdit)
        }
        #endif
    }

    private func menuLabel(_ title: String, _ symbol: String) -> some View {
        Label(title, systemImage: symbol)
            #if os(iOS)
            .padding(.horizontal, 8).touchTarget()
            #endif
    }

    /// Display the shortcut here. Only the shared keyboard handler may register it.
    #if os(macOS)
    private var sendButton: some View { desktopSendButton(showOptions: true) }

    private func desktopSendButton(showOptions: Bool, showShortcut: Bool = true) -> some View {
        let title = ComposerSendIntent.send.title(for: draft)
        let button = HStack(spacing: 0) {
            Button { send(.button) } label: {
                HStack(spacing: 10) {
                    Text(title)
                    if showShortcut {
                        Text(ComposerCommand.send.shortcutText)
                            .font(.system(size: 12)).accessibilityHidden(true)
                    }
                }
            }
            .buttonStyle(DesktopSendButtonStyle())
            if showOptions && (canSendAndDone || offersSeparateSend) {
                Rectangle().fill(MailColor.paper.opacity(0.26)).frame(width: 1, height: 15)
                Menu {
                    sendAndDoneItem
                    sendSeparatelyItem
                    Button(draft.sendAt == nil ? "Send later…" : "Change time…", systemImage: "clock") {
                        sheet = .sendLater
                    }
                } label: {
                    Color.clear.frame(width: 28, height: 31).contentShape(Rectangle())
                }
                .menuStyle(.borderlessButton).menuIndicator(.hidden)
                .frame(width: 28, height: 31)
                .overlay {
                    Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold))
                        .accessibilityHidden(true).allowsHitTesting(false)
                }
                .pointerHighlight()
                .accessibilityLabel("More send options")
                .accessibilityIdentifier("compose.sendOptions")
                .help(canSendAndDone ? sendDoneHelp : separateHelp)
            }
        }
        .modifier(DesktopSendGroup())
        let audience = ComposerAudience(draft)
        return button
            .accessibilityValue(Text(facts(audience, route: route(to: audience.singleAddress ?? audience.text))))
            .disabled(imports.isLoading || hold != nil || emptyReply)
            .help(hold?.text ?? "\(ComposerCommand.send.help). \(sendExplanation)")
            .accessibilityHint(hold?.text ?? sendExplanation)
    }
    #else
    private var sendButton: some View {
        MobileSendButton(title: ComposerSendIntent.send.title(for: draft), hint: hold?.text ?? sendExplanation,
                                ready: !imports.isLoading && hold == nil && !emptyReply,
                                send: { send(.button) }) {
            Button(draft.sendAt == nil ? "Send later" : "Change time", systemImage: "clock") { sheet = .sendLater }
            sendAndDoneItem
            sendSeparatelyItem
        }
    }
    #endif

    private var sendExplanation: String {
        if emptyReply { return "Write a reply or attach a file." }
        if let time = draft.sendAt {
            return "Schedule for \(Date(unixSeconds: time).composerText). \(MailQueue.schedulingNote)"
        }
        return "Undo is available for \(host.undoSendSeconds) seconds."
    }

    private var suggestButton: some View {
        writingTools(title: "Writing tools")
    }

    @ViewBuilder private func writingTools(title: String) -> some View {
        if host.handoff != nil || host.endpoint != nil || host.paired != nil || host.assistance.access != .off {
            Menu {
                if host.assistance.access != .off {
                    Button(suggestTitle) {
                        showsSuggestion.toggle()
                    }
                }
                if let endpoint = host.endpoint {
                    #if os(macOS)
                    if endpoint.client.account.allowsChatGPTPlan && !endpoint.isOpen {
                        Button("Ask ChatGPT") {
                            closeSuggestion()
                            closeWriters()
                            endpoint.open(plan: true)
                        }
                    }
                    #endif
                    Button(endpoint.menuTitle) {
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
                    Button(paired.isOpen ? "Hide paired computer" : "Write with paired computer") {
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
                menuLabel(title, "sparkles")
            }
            .accessibilityLabel("Writing tools")
            .fixedSize()
            .pointerHighlight(outset: ComposerStyle.menuOutset)
            // The shortcut only opens suggestions, so it is not promised while they are off.
            .help(host.assistance.access == .off ? "Writing tools" : "Writing tools. \(ComposerCommand.suggest.help)")
        } else if let configure = host.configureAssistance {
            titledButton(title, "sparkles", help: "Set up writing tools", action: configure)
                .accessibilityLabel("Set up writing tools")
        }
    }

    private var suggestTitle: String {
        if showsSuggestion { return "Hide suggestion" }
        return suggestion.phase == .idle ? "Suggest a draft" : "Show suggestion"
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
        guard bodyReady() else { return }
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
            shortcut(.close) {
                if suggestionsVisible {
                    checking?.cancel()
                    suggestion.stop()
                    showsSuggestion = false
                } else if panelVisible {
                    closeWriters()
                } else {
                    close()
                }
            }
            Group {
                #if os(iOS)
                shortcut(.send) { send(.shortcut) }
                if offersSeparateSend { shortcut(.sendSeparately) { send(.shortcut, intent: .sendSeparately) } }
                #endif
                shortcut(.sendLater) { sheet = .sendLater }
                shortcut(.remind) { sheet = .remind }
                if let delivery { shortcut(.delivery) { delivery.show() } }
                shortcut(.attach) { isPickingFiles = true }
                shortcut(.snippets) { sheet = .snippets }
                #if os(iOS)
                shortcut(.cc) { showCopyFields(.cc) }
                shortcut(.bcc) { showCopyFields(.bcc) }
                #endif
                // Keep the original shortcut for opening both fields.
                Button("Show Cc and Bcc") { showCopyFields(.cc) }
                    .focusable(false)
                    .keyboardShortcut("b", modifiers: [.command, .option])
                if host.assistance.access != .off {
                    shortcut(.suggest) { showsSuggestion.toggle() }
                    #if os(macOS)
                    Button("Suggest a draft") { showsSuggestion.toggle() }
                        .focusable(false)
                        .keyboardShortcut("j", modifiers: .command)
                    #endif
                }
            }
            .disabled(!canEdit)
        }
        .frame(width: 0, height: 0)
        .opacity(0)
        .allowsHitTesting(false)
        .accessibilityElement(children: .ignore)
        .accessibilityHidden(true)
    }

    private func shortcut(_ command: ComposerCommand, action: @escaping () -> Void) -> some View {
        Button(command.title, action: action)
            .accessibilityHidden(true)
            .focusable(false)
            .keyboardShortcut(command.key, modifiers: command.modifiers)
    }

    @ViewBuilder private func sheetContent(_ sheet: ComposerSheet) -> some View {
        let now = Date()
        let sendDate = draft.sendAt.map(Date.init(unixSeconds:))
        switch sheet {
        case .sendLater:
            TimeSheet(
                title: "Send later",
                explanation: "Confirm with Schedule in the draft. \(MailQueue.schedulingNote)",
                sender: host.identities.first { $0.accountId == draft.accountId }?.senderDescription,
                options: TimeOption.sending(now: now),
                earliest: now.addingTimeInterval(60),
                current: sendDate,
                before: draft.remindAt.map(Date.init(unixSeconds:)),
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
        guard canEdit, bodyReady() else { return }
        if !bodyHandle.insert(snippet.text) {
            edit { $0.body = MessageBody($0.body).appendingToMessage(snippet.text) }
        }
    }

    // MARK: Sending

    private var sendDoneHelp: String {
        let action = ComposerSendIntent.sendAndDone.title(for: draft)
        return "\(action) (\(ComposerCommand.sendAndDone.shortcutText)). Move the original messages to Done after sending."
    }

    private var canSendAndDone: Bool {
        host.actions.queueSendAndDone != nil && ComposerSendIntent.sendAndDone.isAvailable(for: draft, isForward: host.isForward)
    }

    /// Cc, Bcc and addresses that need fixing don't hide the choice. Choosing it then says what to change.
    private var offersSeparateSend: Bool {
        host.actions.reviewSeparately != nil && host.actions.queueSeparately != nil
            && !host.isForward && SeparateSend.isOffered(for: draft)
    }

    private var separateHelp: String {
        "Review a separate message for each person in To (\(ComposerCommand.sendSeparately.shortcutText))"
    }

    private func missingSender(for intent: ComposerSendIntent) -> (@MainActor (ComposeDraft) async throws -> Void)? {
        intent == .sendAndDone ? host.sendMissingAndDone : host.sendMissing
    }

    private func announceProblem(_ message: String) {
        AccessibilityNotification.Announcement(message).post()
        revealNotice += 1
    }

    /// `approved` is the refused draft the user chose to send anyway. The usual checks still apply.
    /// `separate` is what the user confirmed for `sendSeparately`. `isGroup` says that they agreed to
    /// one message for everyone.
    private func send(_ action: ComposerSendAction, intent: ComposerSendIntent = .send, approved: ComposeDraft? = nil,
                      separate: SeparateSend? = nil, isGroup: Bool = false) {
        #if os(macOS)
        guard bodyHandle.formatting.link == nil, !isPickingPhoto else { return }
        #endif
        // A fresh Send always replaces any pending confirmation, including Send & Done.
        subjectConfirmation = nil
        missingDraft = nil
        audienceConfirmation = nil
        guard intent != .sendAndDone || canSendAndDone, intent != .sendSeparately || offersSeparateSend else { return }
        action.perform(canEdit: canEdit, importing: imports.isLoading, hold: hold, isInstructing: isInstructing,
                       announce: { AccessibilityNotification.Announcement($0).post() }, problem: { problem = $0 }) {
            guard bodyReady() else { return }
            if emptyReply {
                bodyHandle.focus()
                announceProblem("Write a reply or attach a file.")
                return
            }
            if intent == .sendSeparately, separate == nil {
                // Comes first, so nobody corrects a Cc address only to learn that it can't stay there.
                let reason = SeparateSend.problem(in: draft)
                if let reason, reason == problem { announceProblem(reason) }
                problem = reason
                if reason != nil { return }
            }
            let issues = draft.issues(identities: host.identities, attachmentLimit: host.attachmentLimit, undoSendSeconds: host.undoSendSeconds)
            showsIssues = !issues.isEmpty
            if let first = issues.first {
                if let field = ComposerField.correction(for: first, in: draft) {
                    focus = field
                    AccessibilityNotification.Announcement(first.message).post()
                } else {
                    announceProblem(first.message)
                }
            } else if intent == .sendSeparately {
                if let separate {
                    submit(intent: intent, approved: approved, separate: separate, sendsMissing: action == .confirmMissing)
                } else {
                    reviewSeparateSend()
                }
            } else if host.wasSeparate, !isGroup, GroupSend.needsApproval(for: draft) {
                // Every way to send comes through here. This question also covers a missing subject.
                guard let reviewed = editor.apply({ _ in }) else { return }
                audienceConfirmation = ComposerSendConfirmation(draft: reviewed, intent: intent, isGroup: true)
            } else if action != .confirmSubject, action != .confirmMissing, action != .confirmGroup, draft.subject.allSatisfy(\.isWhitespace) {
                subjectConfirmation = ComposerSendConfirmation(draft: draft, intent: intent)
            } else {
                submit(intent: intent, approved: approved, isGroup: isGroup, sendsMissing: action == .confirmMissing)
            }
        }
    }

    /// Shows who gets a message and the delivery options as they are now. Nothing is queued yet.
    private func reviewSeparateSend() {
        guard !isReviewingSeparate, let review = host.actions.reviewSeparately else { return }
        // Confirm the bare addresses that will be sent, not the names typed with them.
        guard let reviewed = editor.apply({ _ in }) else { return }
        problem = nil
        isReviewingSeparate = true
        Task {
            defer { isReviewingSeparate = false }
            do {
                let delivery = try await review()
                // The user may have moved on. Never cover another question or sheet.
                guard canEdit, sheet == nil, !isPickingFiles, !asksToDiscard,
                      subjectConfirmation == nil, missingDraft == nil, audienceConfirmation == nil else { return }
                guard editor.current?.matchesWrite(reviewed) == true,
                      let separate = SeparateSend(reviewed, delivery: delivery) else {
                    problem = "The draft changed. Choose Send separately again."
                    return
                }
                audienceConfirmation = ComposerSendConfirmation(draft: reviewed, intent: .sendSeparately, separate: separate)
            } catch {
                problem = "Not sent. \(error.localizedDescription)"
            }
        }
    }

    private func submit(intent: ComposerSendIntent, approved: ComposeDraft?, separate: SeparateSend? = nil,
                        isGroup: Bool = false, sendsMissing: Bool = false) {
        // An empty edit still rewrites recipients the host filled in as bare addresses.
        guard let submitted = editor.apply({ _ in }) else { return }
        if let approved, !submitted.matchesWrite(approved) {
            problem = "Not sent. The draft changed. Choose Send again."
            return
        }
        suggestion.stop()
        closeWriters()
        problem = nil
        isSubmitting = true
        Task {
            do {
                if intent == .sendSeparately {
                    // Never fall back to one message that shows everyone's address.
                    guard let separate, let queue = host.actions.queueSeparately else { throw MailFailure(code: "conflict") }
                    try await queue(submitted, separate, sendsMissing)
                } else if isGroup {
                    guard approved != nil, let queue = host.actions.queueGroup else { throw MailFailure(code: "conflict") }
                    try await queue(submitted, intent, sendsMissing)
                } else if approved != nil, let sendMissing = missingSender(for: intent) {
                    try await sendMissing(submitted)
                } else if intent == .sendAndDone, let sendAndDone = host.actions.queueSendAndDone {
                    try await sendAndDone(submitted)
                } else {
                    try await host.actions.queueSend(submitted)
                }
                // Queuing retires the engine proposal, even after Undo Send.
                suggestion.clear()
                showsSuggestion = false
            } catch let error as MailFailure where error.code == "draftMissing"
                        && (intent == .sendSeparately || isGroup || missingSender(for: intent) != nil) {
                missingDraft = ComposerSendConfirmation(draft: submitted, intent: intent, separate: separate, isGroup: isGroup)
            } catch let error as MailFailure where error.code == "groupConfirmationRequired"
                        && intent != .sendSeparately && !isGroup && host.actions.queueGroup != nil {
                // Queued separately in another window since this one opened. Nothing was sent.
                audienceConfirmation = ComposerSendConfirmation(draft: submitted, intent: intent, isGroup: true)
            } catch let error as MailFailure where intent == .sendSeparately {
                problem = "Not added to the outbox. \(error.separateSendDescription)"
            } catch {
                problem = "Not added to the outbox. \(error.localizedDescription)"
            }
            isSubmitting = false
        }
    }

    // MARK: Suggestions

    private var panel: some View {
        VStack(spacing: 0) {
            if let source = panelSource {
                WritingSourceLine(source: source)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(ComposerStyle.quietSurface)
                ComposerRule()
            }
            writingPanel
        }
    }

    /// What wrote the answer that is up for review. The review of built-in tools has its own line.
    private var panelSource: WritingSource? {
        if let endpoint = openEndpoint {
            guard ComposerSendHold(endpoint.step) == .reviewing else { return nil }
            if let route = endpoint.answered?.route { return WritingSource(route) }
            return endpoint.answered?.plan.map { WritingSource($0) }
        }
        guard let paired = openPaired, ComposerSendHold(paired.step) == .reviewing else { return nil }
        return paired.answeredBy.map { WritingSource($0) }
    }

    @ViewBuilder private var writingPanel: some View {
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
        guard canEdit, bodyReady() else { return }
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
        if checking != nil && host.assistance.tool == .device {
            suggestion.retireDeviceProposal()
        } else {
            suggestion.clear()
        }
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
            checking: checking != nil,
            action: $suggestionAction,
            instruction: $suggestionInstruction,
            isInstructionFocused: $isInstructing,
            onRequest: requestSuggestion,
            onEdit: editSuggestion,
            onRecheck: recheckSuggestion,
            onAccept: acceptSuggestion,
            onOpenSource: host.actions.openSource,
            onConversation: host.reviewConversation,
            onClose: closeSuggestion)
    }

    private func requestSuggestion() {
        guard canEdit, host.assistance.access.isAllowed, let handler = host.assistance.request else { return }
        #if os(iOS)
        isInstructing = false
        #else
        if isInstructing { bodyHandle.focus() }
        #endif
        suggestion.start(
            SuggestionRequest(
                draft: draft, threadVersion: host.assistance.threadVersion,
                action: suggestionAction, instruction: suggestionInstruction),
            for: draft, using: handler)
    }

    private var reviewInput: SuggestionReviewInput {
        SuggestionReviewInput(draft: draft, threadVersion: host.assistance.threadVersion)
    }

    private func editSuggestion(_ text: String, _ editor: UUID) {
        guard canEdit, checking == nil, host.assistance.access.isAllowed, let recheck = host.assistance.recheck else { return }
        suggestion.edit(text, editor: editor, for: reviewInput, using: recheck)
    }

    private func recheckSuggestion() {
        guard let recheck = host.assistance.recheck else { return }
        suggestion.recheck(for: reviewInput, using: recheck)
    }

    private func acceptSuggestion(_ placement: SuggestionPlacement, _ reviewedMessage: String) {
        guard canEdit, checking == nil, suggestionsVisible, host.assistance.access.isAllowed, host.assistance.isCurrent(),
              let requestId = suggestion.request?.id, bodyReady() else { return }
        let snapshot = draft
        let version = host.assistance.threadVersion
        guard let body = suggestion.preview(placement, into: snapshot, reviewedMessage: reviewedMessage, threadVersion: version) else {
            problem = "The message changed. Review it again."
            return
        }
        checking = Task { @MainActor in
            defer {
                checking = nil
                if host.assistance.tool == .device && suggestion.request?.id == requestId {
                    suggestion.retireDeviceProposal()
                    host.assistance.dismiss?()
                }
            }
            do {
                try Task.checkCancellation()
                try await host.assistance.check?(requestId, snapshot, body)
                try Task.checkCancellation()
                guard suggestionsVisible, bodyReady() else { return }
                guard canEdit, let current = editor.current, current.matchesWrite(snapshot),
                      suggestion.request?.id == requestId, host.assistance.isCurrent(),
                      host.assistance.access.isAllowed,
                      suggestion.accept(placement, into: snapshot, reviewedMessage: reviewedMessage, threadVersion: version) == body else {
                    problem = "The draft changed. Review it again."
                    return
                }
                edit { $0.body = body }
                host.assistance.dismiss?()
                showsSuggestion = false
                bodyHandle.focus()
            } catch {
                // Closing the review can make the host refuse, which is not a problem to report.
                if Task.isCancelled || error is CancellationError { return }
                problem = "Couldn’t verify this suggestion. Request a new one."
            }
        }
    }

    private func announce(_ phase: SuggestionSession.Phase) {
        switch phase {
        case .ready: AccessibilityNotification.Announcement("Suggested draft ready to review").post()
        case .failed: AccessibilityNotification.Announcement("The suggestion failed. Your message was not changed.").post()
        case .recovery: AccessibilityNotification.Announcement("Your edits are available to copy.").post()
        case .idle, .streaming, .stopped: break
        }
    }
}

#if os(macOS)
/// SwiftUI can match ⌘Return before ⇧⌘Return. Resolve both against the same
/// event so an unavailable Send & Done never falls back to a normal send.
private struct ComposerKeys: NSViewRepresentable {
    @Environment(\.isEnabled) private var enabled
    let handle: (ComposerCommand) -> Bool

    init(_ handle: @escaping (ComposerCommand) -> Bool) { self.handle = handle }

    final class Keys: NSView {
        var handle: ((ComposerCommand) -> Bool)?
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
        override func performKeyEquivalent(with event: NSEvent) -> Bool {
            guard event.type == .keyDown, !event.isARepeat,
                  let window, event.window === window, window.attachedSheet == nil,
                  (window.firstResponder as? NSTextInputClient)?.hasMarkedText() != true else { return false }
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
                .subtracting([.capsLock, .numericPad])
            if event.keyCode == 36 || event.keyCode == 76 {
                switch flags {
                case .command: return handle?(.send) ?? false
                case [.command, .shift]: return handle?(.sendAndDone) ?? false
                case [.command, .option]: return handle?(.sendSeparately) ?? false
                default: return false
                }
            }
            guard flags == [.command, .shift] else { return false }
            switch event.charactersIgnoringModifiers?.lowercased() {
            case "c": return handle?(.cc) ?? false
            case "b": return handle?(.bcc) ?? false
            default: return false
            }
        }
    }

    func makeNSView(context: Context) -> Keys { Keys() }
    func updateNSView(_ view: Keys, context: Context) { view.handle = enabled ? handle : nil }
    static func dismantleNSView(_ view: Keys, coordinator: ()) { view.handle = nil }
}

private struct DesktopSendGroup: ViewModifier {
    @Environment(\.isEnabled) private var enabled

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
        content
            .foregroundStyle(enabled ? MailColor.paper : MailColor.fieldHint)
            .background(enabled ? MailColor.ink : MailColor.field, in: shape)
            .clipShape(shape)
            .fixedSize()
    }
}

private struct DesktopSendButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        let feedback = configuration.isPressed ? 0.18 : (hovered && enabled ? 0.10 : 0)
        configuration.label
            .font(.system(size: 13, weight: .semibold))
            .padding(.horizontal, 13)
            .frame(minHeight: 31)
            .background(MailColor.paper.opacity(feedback))
            .contentShape(Rectangle())
            .onHover { hovered = $0 }
    }
}
#endif

/// The controls beside Send. They set a text color, which Send must not inherit.
private struct QuietTool: ViewModifier {
    var isTitled = false

    func body(content: Content) -> some View {
        #if os(macOS)
        if isTitled {
            quiet(content).labelStyle(.titleOnly)
        } else {
            quiet(content)
        }
        #else
        quiet(content)
        #endif
    }

    private func quiet(_ content: Content) -> some View {
        content
            .buttonStyle(.plain)
            .foregroundStyle(MailColor.secondary)
            .tint(MailColor.secondary)
            .menuStyle(.borderlessButton)
    }
}

private struct HiddenWhenEmpty: ViewModifier {
    let isEmpty: Bool

    func body(content: Content) -> some View {
        if !isEmpty { content }
    }
}
