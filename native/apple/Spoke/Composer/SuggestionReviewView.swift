import SwiftUI

/// Asks for a suggestion and reviews it beside the draft. Nothing here edits the draft.
struct SuggestionReviewView: View {
    let session: SuggestionSession
    let assistance: ComposerAssistance
    private var access: ComposerAIAccess { assistance.access }
    let fit: SuggestionFit
    /// The user's current text, up to the signature line or a quote at the end.
    let message: String
    let canAccept: Bool
    let checking: Bool
    /// Held by the composer, so they survive a change of layout.
    @Binding var action: SuggestionAction
    @Binding var instruction: String
    var isInstructionFocused: FocusState<Bool>.Binding
    let onRequest: () -> Void
    /// The whole suggestion after a change. The draft stays as it is.
    let onEdit: (String, UUID) -> Void
    let onRecheck: () -> Void
    /// The second value is the text the user was shown when they accepted.
    let onAccept: (SuggestionPlacement, String) -> Void
    let onOpenSource: (SuggestionSource, SuggestionSession, UUID) -> Void
    let onConversation: (() -> Void)?
    let onClose: () -> Void
    @Environment(\.dynamicTypeSize) private var typeSize

    @State private var showsChanges = true
    @State private var messageToReplace: String?

    /// The text that the suggestion can replace. The engine can count less than the composer does.
    private var ownText: String { session.split?.ownText ?? message }
    private var hasOwnText: Bool { !ownText.allSatisfy(\.isWhitespace) }
    private var showsComparison: Bool {
        // Text that has changed since is not what the suggestion was made for.
        if session.split != nil, fit != .unchanged { return false }
        return session.isReviewable && !session.text.isEmpty && hasOwnText
    }
    private var offersEditing: Bool {
        assistance.recheck != nil && session.canEdit && fit == .unchanged
    }

    private var hasText: Bool { !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        #if os(macOS)
        if session.phase == .idle, access.isAllowed, assistance.tools.contains(assistance.tool) {
            prompt
        } else {
            reviewPanel
        }
        #else
        reviewPanel
        #endif
    }

    private var reviewPanel: some View {
        GeometryReader { area in
            #if os(iOS)
            let pinned = area.size.height >= 336 && area.size.width >= 318 && typeSize <= .xxLarge
            let scrollHeader = area.size.height < 245 || typeSize.isAccessibilitySize
            #else
            let pinned = false
            let scrollHeader = false
            #endif
            // Leaves the heading, Done and the first line of the check in view.
            let editorHeight = min(420, max(120, area.size.height - 186))
            VStack(alignment: .leading, spacing: 0) {
                if !scrollHeader { heading }
                ScrollViewReader { proxy in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            if scrollHeader { heading }
                            content(pinned: pinned, editorHeight: editorHeight)
                                .disabled(checking)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(14)
                        .id("reviewStart")
                    }
                    .scrollDismissesKeyboard(.interactively)
                    .onChange(of: session.phase) {
                        if session.phase == .ready { proxy.scrollTo("reviewStart", anchor: .top) }
                    }
                    .onChange(of: session.isEditing) { proxy.scrollTo("reviewStart", anchor: .top) }
                }
                if pinned && access.isAllowed && (session.phase == .idle || session.isReviewable) {
                    ComposerRule()
                    HStack {
                        if session.phase == .idle {
                            Button("Dismiss", action: onClose).foregroundStyle(MailColor.ink).touchTarget()
                            Spacer()
                            requestButton
                        } else {
                            decision
                        }
                    }
                    .padding(.horizontal, 14).padding(.vertical, 10)
                    .disabled(checking)
                }
            }
        }
        .background(ComposerStyle.quietSurface)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Suggested draft")
        #if os(macOS)
        .onAppear { if session.phase == .idle { isInstructionFocused.wrappedValue = true } }
        #endif
        .mailPrompt(
            "Replace the text you edited?",
            isPresented: Binding(get: { messageToReplace != nil }, set: { if !$0 { messageToReplace = nil } }),
            titleVisibility: .visible
        ) {
            MailPromptAction("Replace my text", role: .destructive) {
                if let messageToReplace { onAccept(.replaceMessage, messageToReplace) }
            }
            MailPromptAction("Keep my text", role: .cancel) {}
        } message: {
            Text("You changed your message after asking for this suggestion. Replacing removes those changes. You can undo it.")
        }
    }

    private var heading: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 3) {
                    Text("Suggested draft").font(.headline).accessibilityAddTraits(.isHeader)
                    if let source = WritingSource(assistance) { WritingSourceLine(source: source) }
                }
                Spacer(minLength: 0)
                #if os(iOS)
                if let onConversation {
                    Button("Conversation", action: onConversation)
                        .disabled(checking)
                        .font(.callout).touchTarget()
                        .accessibilityHint("View the messages without changing this draft")
                }
                #endif
                Button(action: onClose) { Image(systemName: "xmark").touchTarget() }
                    .accessibilityLabel("Close suggestion")
                    .foregroundStyle(MailColor.secondary)
                    .buttonStyle(.borderless)
                    .help("Close suggestion. Your message is not changed.")
            }
            .padding(.leading, 14).padding(.trailing, 6).padding(.vertical, 9)
            ComposerRule()
        }
    }

    @ViewBuilder private func content(pinned: Bool, editorHeight: CGFloat) -> some View {
        if !session.isEditing, assistance.tools.count > 1, let select = assistance.select {
            Picker("Write with", selection: Binding(get: { assistance.tool }, set: { tool in
                guard tool != assistance.tool else { return }
                session.clear()
                assistance.dismiss?()
                select(tool)
            })) {
                ForEach(assistance.tools) { item in
                    Text(item.rawValue).tag(item)
                }
            }
            .pickerStyle(.menu)
            .disabled(session.phase == .streaming)
        }
        switch access {
        case .off:
            EmptyView()
        case .unavailable(let reason):
            ComposerNotice(symbol: "exclamationmark.circle", text: reason)
        case .allowed:
            if session.phase != .idle { review(pinned: pinned, editorHeight: editorHeight) }
            if session.phase != .streaming, !session.isEditing { form(pinned: pinned) }
        }
    }

    #if os(macOS)
    private var prompt: some View {
        WritingPrompt(
            action: $action, instruction: $instruction, isInstructionFocused: isInstructionFocused,
            actions: SuggestionAction.available(for: assistance.tool), templates: templates,
            source: assistance.tool.rawValue, helpText: access.disclosure(for: message) ?? assistance.tool.rawValue,
            hasText: hasText, warnsAboutQuotes: MessageBody(message).messageHasQuotedLines,
            canRequest: canRequest, checking: checking, reviewFirst: false, onRequest: onRequest, onClose: onClose
        ) {
            Divider()
            if assistance.tools.count > 1, let select = assistance.select {
                Picker("Write with", selection: Binding(get: { assistance.tool }, set: { tool in
                    guard tool != assistance.tool else { return }
                    session.clear()
                    assistance.dismiss?()
                    select(tool)
                })) {
                    ForEach(assistance.tools) { item in Text(item.rawValue).tag(item) }
                }
                .pickerStyle(.inline)
            } else {
                Text(assistance.tool.rawValue)
            }
        }
    }
    #endif

    // MARK: Request

    private var templates: Bool { assistance.tool == .templates && assistance.tools.contains(.templates) }

    @ViewBuilder private func form(pinned: Bool) -> some View {
        if session.phase != .idle {
            Divider()
            DisclosureGroup("Ask again") { requestFields(pinned: pinned) }
                .font(.callout)
        } else {
            requestFields(pinned: pinned)
        }
    }

    @ViewBuilder private func requestFields(pinned: Bool) -> some View {
        Picker("Action", selection: $action) {
            ForEach(templates ? SuggestionAction.available(for: .templates) : SuggestionAction.allCases) { item in
                Text(templates && item == .changeTone ? "More formal" : item.title).tag(item)
            }
        }
        .pickerStyle(.menu)
        .onChange(of: templates, initial: true) {
            if templates && action == .translate { action = .write }
        }
        if !templates || action == .write {
            instructionField
        }
        if templates && action == .write && hasOwnText {
            Text("This writes a new reply. To edit the existing draft, choose Shorten or More formal.")
                .font(.callout).foregroundStyle(MailColor.secondary)
        }
        Text(access.disclosure(for: message) ?? "")
            .font(.caption).foregroundStyle(MailColor.secondary)
            .fixedSize(horizontal: false, vertical: true)
        if action.needsText, !hasText {
            Text("Write some text first.").font(.callout).foregroundStyle(MailColor.secondary)
        }
        if !pinned || session.phase != .idle { requestButton }
    }

    private var instructionField: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(action.instructionLabel).font(.callout).accessibilityHidden(true)
            TextField("", text: $instruction, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(1...4)
                .focused(isInstructionFocused)
                .accessibilityLabel(action.instructionLabel)
        }
    }

    private var requestButton: some View {
        Button(session.phase == .idle ? "Get suggestion" : "Get another suggestion") {
            onRequest()
        }
        .disabled(!canRequest)
        #if os(iOS)
        .buttonStyle(.borderedProminent).tint(MailColor.ink).touchTarget()
        #else
        .buttonStyle(.bordered)
        #endif
    }

    private var canRequest: Bool {
        let hasInstruction = !instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if templates && action == .translate { return false }
        return canAccept && (hasText || !action.needsText) && (hasInstruction || !action.needsInstruction || templates)
    }

    // MARK: Review

    @ViewBuilder private func review(pinned: Bool, editorHeight: CGFloat) -> some View {
        phaseStatus

        if session.isEditing {
            editor(height: editorHeight)
        } else {
            if showsComparison || offersEditing { reviewControls }
            if !session.text.isEmpty {
                SuggestionText(
                    text: session.reviewText,
                    original: showsComparison && showsChanges ? ownText : nil)
                    .accessibilityIdentifier("suggestion.reviewText")
            }
        }
        editStatus
        ForEach(session.notices, id: \.self) { notice in
            ComposerNotice(symbol: "exclamationmark.circle", text: notice)
                .accessibilityIdentifier("suggestion.sourceNotice")
        }
        if !session.questions.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text("Check before sending").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                ForEach(session.questions, id: \.self) { question in
                    ComposerNotice(symbol: "questionmark.circle", text: question)
                }
            }
            .accessibilityIdentifier("suggestion.warnings")
        }
        if !session.sources.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Based on").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                ForEach(session.sources) { source in
                    let requestID = session.request?.id
                    Button {
                        if let requestID { onOpenSource(source, session, requestID) }
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: source.label).underline().foregroundStyle(ComposerStyle.accent)
                            if !source.excerpt.isEmpty {
                                Text(verbatim: source.excerpt.split(whereSeparator: \.isWhitespace).joined(separator: " "))
                                    .font(.callout).foregroundStyle(MailColor.secondary).lineLimit(3)
                            }
                        }
                        .multilineTextAlignment(.leading)
                    }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .combine)
                    .accessibilityHint("Opens the source")
                }
            }
        }
        if session.isReviewable && !pinned { decision }
    }

    private var reviewControls: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
            : AnyLayout(HStackLayout(spacing: 12))
        return layout {
            if showsComparison {
                Toggle("Show changes", isOn: $showsChanges).font(.callout)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                Spacer(minLength: 0)
            }
            if offersEditing {
                Button("Edit") { session.beginEditing() }
                    .buttonStyle(.bordered).tint(MailColor.ink).touchTarget()
                    .disabled(!canAccept)
                    .accessibilityLabel("Edit suggestion")
                    .accessibilityHint("Your message does not change until you accept the suggestion")
                    .accessibilityIdentifier("suggestion.edit")
            }
        }
    }

    @ViewBuilder private func editor(height: CGFloat) -> some View {
        HStack(spacing: 12) {
            Text("Edit suggestion").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button {
                isInstructionFocused.wrappedValue = false
                session.finishEditing()
            } label: { Text("Done").fontWeight(.semibold) }
                .buttonStyle(.bordered).tint(MailColor.ink).touchTarget()
                .accessibilityHint("Returns to the review")
                .accessibilityIdentifier("suggestion.done")
        }
        let editorID = session.editID
        TextEditor(text: Binding(get: { session.text }, set: { text in
            if let editorID { onEdit(text, editorID) }
        }))
            .font(.body)
            .scrollContentBackground(.hidden)
            .focused(isInstructionFocused)
            .disabled(!canAccept)
            .padding(6)
            .frame(height: height)
            .background(ComposerStyle.surface)
            .overlay(RoundedRectangle(cornerRadius: 6).strokeBorder(MailColor.line))
            .accessibilityLabel("Suggested text")
            .accessibilityIdentifier("suggestion.text")
            // Also after a change of layout, which makes a new field for the same text.
            .task { isInstructionFocused.wrappedValue = true }
            // Typing and its undo history belong to one suggestion.
            .id(editorID)
        if case .outdated(let reason) = fit {
            ComposerNotice(symbol: "clock.arrow.circlepath", text: reason, isProblem: true)
        }
    }

    @ViewBuilder private var editStatus: some View {
        switch session.editCheck {
        case .passed, .waiting:
            EmptyView()
        case .checking:
            HStack {
                ProgressView().controlSize(.small)
                Text("Checking your edit…").font(.callout)
            }
            .accessibilityElement(children: .combine)
        case .invalid(let reason):
            ComposerNotice(symbol: "exclamationmark.triangle", text: reason, isProblem: true)
        case .failed:
            ComposerNotice(
                symbol: "exclamationmark.triangle",
                text: "Couldn’t check your edit. Try again or ask for a new suggestion.",
                isProblem: true
            ) {
                Button("Check again", action: onRecheck)
            }
        }
    }

    @ViewBuilder private var phaseStatus: some View {
        switch session.phase {
        case .idle, .ready:
            EmptyView()
        case .streaming:
            HStack {
                ProgressView().controlSize(.small)
                Text("Writing a suggestion…").font(.callout)
                Spacer()
                Button("Stop") { session.stop() }
            }
        case .recovery:
            ComposerNotice(
                symbol: "exclamationmark.circle",
                text: "This suggestion can no longer be applied. Copy your edits before asking again.")
        case .stopped:
            if case .outdated(let reason) = fit {
                ComposerNotice(symbol: "clock.arrow.circlepath", text: reason, isProblem: true)
            } else {
                ComposerNotice(symbol: "stop.circle", text: "Stopped. Request a new suggestion to continue.")
            }
        case .failed(let reason):
            ComposerNotice(
                symbol: "exclamationmark.triangle",
                text: "The suggestion failed. \(reason) Your message was not changed.",
                isProblem: true)
        }
    }

    @ViewBuilder private var decision: some View {
        switch fit {
        case .outdated(let reason):
            ComposerNotice(symbol: "clock.arrow.circlepath", text: reason, isProblem: true)
        case .unchanged:
            decisionButtons(
                primary: hasOwnText ? "Replace my text" : "Use this draft", .replaceMessage,
                secondary: hasOwnText ? "Add below my text" : nil
            ) { onAccept(.addBelowMessage, ownText) }
        case .draftEdited:
            ComposerNotice(
                symbol: "pencil.line",
                text: "You edited your message after asking for this. Your edits are still there.")
            decisionButtons(
                primary: hasOwnText ? "Add below my text" : "Use this draft", .addBelowMessage,
                secondary: hasOwnText ? "Replace my text…" : nil
            ) { messageToReplace = ownText }
        }
    }

    @ViewBuilder private func decisionButtons(
        primary: String,
        _ placement: SuggestionPlacement,
        secondary: String?,
        onSecondary: @escaping () -> Void
    ) -> some View {
        WrappingLayout(spacing: 8) {
            Button { onAccept(placement, ownText) } label: { Text(primary).fontWeight(.semibold) }
                #if os(iOS)
                .buttonStyle(.borderedProminent).tint(MailColor.ink).touchTarget()
                #else
                .buttonStyle(.bordered)
                #endif
                .keyboardShortcut(
                    ComposerCommand.acceptSuggestion.key,
                    modifiers: ComposerCommand.acceptSuggestion.modifiers)
                .help("\(primary) (\(ComposerCommand.acceptSuggestion.shortcutText))")
                .accessibilityIdentifier("suggestion.accept")
            if let secondary {
                Button(secondary, action: onSecondary).buttonStyle(.bordered).tint(MailColor.ink).touchTarget()
                    .accessibilityIdentifier("suggestion.accept.secondary")
            }
        }
        .disabled(!canAccept || !session.isAcceptable)
        #if os(macOS)
        Text("Changes the draft only. \(ComposerCommand.acceptSuggestion.shortcutText)")
            .font(.caption).foregroundStyle(MailColor.secondary)
        #endif
    }
}

/// Shows a suggestion, optionally set against the original. Every sentence reads whole. Changed
/// sentences are labeled and changed words underlined, so the difference does not rely on color.
struct SuggestionText: View {
    let text: String
    let original: String?
    @State private var result: (input: SuggestionComparison.Input, comparison: SuggestionComparison)?

    var body: some View {
        if let original {
            let input = SuggestionComparison.Input(original: original, suggestion: text)
            VStack(alignment: .leading, spacing: 12) {
                if let result, result.input == input {
                    let blocks = result.comparison.blocks
                    if case .same? = blocks.first, blocks.count == 1 {
                        Text("No changes").font(.callout).foregroundStyle(MailColor.secondary)
                    }
                    ForEach(Array(blocks.enumerated()), id: \.offset) { ComparisonBlock(block: $0.element) }
                } else {
                    ComparisonBlock(block: .whole(original, text))
                }
            }
            .task(id: input) {
                guard result?.input != input else { return }
                let worker = Task.detached(priority: .userInitiated) {
                    SuggestionComparison(original: input.original, suggestion: input.suggestion)
                }
                let comparison = await withTaskCancellationHandler {
                    await worker.value
                } onCancel: {
                    worker.cancel()
                }
                guard !Task.isCancelled else { return }
                result = (input, comparison)
            }
        } else {
            Text(verbatim: text)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

private struct ComparisonBlock: View {
    let block: SuggestionComparison.Block

    var body: some View {
        switch block {
        case .same(let text):
            passage(nil, text)
        case .removed(let text):
            passage("Removed", text, isOriginal: true)
        case .added(let text):
            passage("Added", text)
        case .changed(let original, let suggested, let isRespaced):
            VStack(alignment: .leading, spacing: 8) {
                passage("Original", original, isOriginal: true)
                passage(isRespaced ? "Suggested, spacing changed" : "Suggested", suggested)
            }
        }
    }

    private func passage(_ title: String?, _ text: String, isOriginal: Bool = false) -> some View {
        passage(title, .init(parts: [.init(text: text, isChanged: false)]), isOriginal: isOriginal)
    }

    private func passage(
        _ title: String?, _ passage: SuggestionComparison.Passage, isOriginal: Bool = false
    ) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            if let title {
                Text(title).font(.caption.weight(.semibold)).foregroundStyle(MailColor.secondary)
                    .accessibilityHidden(true)
            }
            let changes = passage.changes
            let text = passage.text
            let content = changes.isEmpty ? Text(verbatim: text) : Text(marked(passage))
            content
                .foregroundStyle(isOriginal ? MailColor.secondary : Color.primary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                // Names the version with its text, for anyone who does not start at the label.
                .accessibilityLabel(Text(verbatim: title.map { "\($0): \(text)" } ?? text))
                .accessibilityCustomContent(.changedWords, changes.isEmpty ? nil : Text(verbatim: changes.joined(separator: "; ")))
        }
        .padding(.leading, title == nil ? 0 : 10)
        .overlay(alignment: .leading) {
            if title != nil { Rectangle().fill(MailColor.line).frame(width: 2) }
        }
    }

    private func marked(_ passage: SuggestionComparison.Passage) -> AttributedString {
        passage.parts.reduce(into: AttributedString()) { result, part in
            var text = AttributedString(part.text)
            if part.isChanged {
                text.underlineStyle = .single
                text.inlinePresentationIntent = .stronglyEmphasized
            }
            result += text
        }
    }
}

private extension AccessibilityCustomContentKey {
    static let changedWords = AccessibilityCustomContentKey("Changed words")
}

#if os(macOS)
/// Local writing can start here. An external provider must first show the request for review.
struct WritingPrompt<Options: View>: View {
    @Binding var action: SuggestionAction
    @Binding var instruction: String
    var isInstructionFocused: FocusState<Bool>.Binding
    let actions: [SuggestionAction]
    let templates: Bool
    let source: String
    let helpText: String
    let hasText: Bool
    let warnsAboutQuotes: Bool
    let canRequest: Bool
    let checking: Bool
    let reviewFirst: Bool
    let onRequest: () -> Void
    let onClose: () -> Void
    @ViewBuilder let options: () -> Options

    private func actionName(_ item: SuggestionAction) -> String {
        if item == .write { return "Draft" }
        if templates && item == .changeTone { return "More formal" }
        return item.title
    }

    private var placeholder: String {
        switch action {
        case .write: return "What should the draft say?"
        case .shorten, .expand: return "Anything to keep or add?"
        case .translate: return "Translate into…"
        case .changeTone: return "Which tone?"
        }
    }

    private var showsField: Bool { !templates || action == .write }

    /// Choosing a task or model here never starts a request.
    private var promptOptions: some View {
        Menu {
            Picker("Action", selection: $action) {
                ForEach(actions) { item in
                    Text(actionName(item)).tag(item)
                }
            }
            .pickerStyle(.inline)
            options()
        } label: {
            HStack(spacing: 5) {
                Image(systemName: "sparkles").foregroundStyle(MailColor.focus)
                Text(actionName(action)).fontWeight(.medium)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(MailColor.secondary)
            }
            .frame(minHeight: ComposerStyle.target)
            .contentShape(Rectangle())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .foregroundStyle(MailColor.ink)
        .accessibilityLabel("Writing action")
        .accessibilityValue("\(actionName(action)), \(source)")
        .help(helpText)
        .pointerHighlight(outset: 4)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                promptOptions.disabled(checking)
                Divider().frame(height: 16)
                if showsField {
                    TextField(placeholder, text: $instruction, axis: .vertical)
                        .font(.system(size: 14))
                        .lineLimit(1...3)
                        .textFieldStyle(.plain)
                        .foregroundStyle(MailColor.ink)
                        .focused(isInstructionFocused)
                        .accessibilityLabel(action.instructionLabel)
                        .accessibilityIdentifier("compose.prompt")
                        .disabled(checking)
                        .onKeyPress(.return) {
                            if canRequest && !checking { onRequest() }
                            return .handled
                        }
                } else {
                    Text(hasText ? "Use the current draft" : "Write some text first.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                Button(action: onRequest) {
                    if checking {
                        ProgressView().controlSize(.small).frame(width: 28, height: 28)
                    } else if reviewFirst {
                        Text("Review").font(.callout.weight(.semibold))
                            .foregroundStyle(canRequest ? MailColor.ink : MailColor.secondary)
                            .frame(minHeight: 28)
                            .fixedSize()
                    } else {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.system(size: 23, weight: .medium))
                            .frame(width: 28, height: 28)
                            .foregroundStyle(canRequest ? MailColor.ink : MailColor.secondary)
                    }
                }
                .buttonStyle(.plain).disabled(!canRequest || checking)
                .help(reviewFirst ? "Review request (Return)" : "Get suggestion (Return)")
                .accessibilityLabel(reviewFirst ? "Review request" : "Get suggestion")
                .accessibilityIdentifier(reviewFirst ? "compose.reviewRequest" : "compose.request")
                Button(action: onClose) {
                    Image(systemName: "xmark").font(.system(size: 12, weight: .medium))
                        .frame(width: 24, height: 28).foregroundStyle(MailColor.secondary)
                }
                .buttonStyle(ComposerToolStyle())
                .accessibilityLabel("Close writing tools")
                .help("Close writing tools (Esc)")
            }
            .padding(.leading, 12).padding(.trailing, 7).padding(.vertical, 6)
            .background(MailColor.field, in: RoundedRectangle(cornerRadius: 10))
            .overlay {
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(isInstructionFocused.wrappedValue ? MailColor.focus : MailColor.line,
                                  lineWidth: isInstructionFocused.wrappedValue ? 1.5 : 1)
                    .allowsHitTesting(false)
            }
            if showsField && action.needsText && !hasText {
                Text("Write some text first.").font(.callout).foregroundStyle(MailColor.secondary)
            }
            if warnsAboutQuotes {
                Text("Inline quotes are included.").font(.callout).foregroundStyle(MailColor.secondary)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("compose.writingPrompt")
        .onChange(of: templates, initial: true) {
            if templates && action == .translate { action = .write }
        }
        .onChange(of: showsField, initial: true) { isInstructionFocused.wrappedValue = showsField }
    }
}
#endif
