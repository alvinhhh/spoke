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
    /// Held by the composer, so they survive a change of layout.
    @Binding var action: SuggestionAction
    @Binding var instruction: String
    var isInstructionFocused: FocusState<Bool>.Binding
    let onRequest: () -> Void
    /// The second value is the text the user was shown when they accepted.
    let onAccept: (SuggestionPlacement, String) -> Void
    let onOpenSource: (SuggestionSource) -> Void
    let onClose: () -> Void

    @State private var showsChanges = true
    @State private var messageToReplace: String?

    /// The text that the suggestion can replace. The engine can count less than the composer does.
    private var ownText: String { session.split?.ownText ?? message }
    private var hasOwnText: Bool { !ownText.allSatisfy(\.isWhitespace) }
    private var showsComparison: Bool {
        // Text that has changed since is not what the suggestion was made for.
        if session.split != nil, fit != .unchanged { return false }
        return session.isAcceptable && hasOwnText
    }

    private var hasText: Bool { !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Suggested draft").font(.headline).accessibilityAddTraits(.isHeader)
                    if let source = WritingSource(assistance) { WritingSourceLine(source: source) }
                }
                Spacer()
                Button(action: onClose) { Image(systemName: "xmark").touchTarget() }
                    .accessibilityLabel("Close suggestion")
                    .buttonStyle(.borderless)
                    .help("Close suggestion. Your message is not changed.")
            }
            .padding(12)
            ComposerRule()
            ScrollView {
                VStack(alignment: .leading, spacing: 14) { content }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
        }
        .background(ComposerStyle.quietSurface)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Suggested draft")
        .onAppear { if session.phase == .idle { isInstructionFocused.wrappedValue = true } }
        .confirmationDialog(
            "Replace the text you edited?",
            isPresented: Binding(get: { messageToReplace != nil }, set: { if !$0 { messageToReplace = nil } }),
            titleVisibility: .visible
        ) {
            Button("Replace my text", role: .destructive) {
                if let messageToReplace { onAccept(.replaceMessage, messageToReplace) }
            }
            Button("Keep my text", role: .cancel) {}
        } message: {
            Text("You changed your message after asking for this suggestion. Replacing removes those changes. You can undo it.")
        }
    }

    @ViewBuilder private var content: some View {
        if assistance.tools.count > 1, let select = assistance.select {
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
            if session.phase != .idle { review }
            if session.phase != .streaming { form }
        }
    }

    // MARK: Request

    @ViewBuilder private var form: some View {
        if session.phase != .idle { Divider() }
        Picker("Action", selection: $action) {
            ForEach(SuggestionAction.allCases) { Text($0.title).tag($0) }
        }
        .pickerStyle(.menu)
        VStack(alignment: .leading, spacing: 4) {
            Text(action.instructionLabel).font(.callout).accessibilityHidden(true)
            TextField("", text: $instruction, axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(1...4)
                .focused(isInstructionFocused)
                .accessibilityLabel(action.instructionLabel)
        }
        Text(access.disclosure(for: message) ?? "")
            .font(.caption).foregroundStyle(MailColor.secondary)
            .fixedSize(horizontal: false, vertical: true)
        if action.needsText, !hasText {
            Text("Write some text first.").font(.callout).foregroundStyle(MailColor.secondary)
        }
        Button(session.phase == .idle ? "Get suggestion" : "Get another suggestion") {
            onRequest()
        }
        .disabled(!canRequest)
        .buttonStyle(.bordered)
    }

    private var canRequest: Bool {
        let hasInstruction = !instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return canAccept && (hasText || !action.needsText) && (hasInstruction || !action.needsInstruction)
    }

    // MARK: Review

    @ViewBuilder private var review: some View {
        phaseStatus

        if !session.text.isEmpty {
            if showsComparison {
                Toggle("Show changes to my text", isOn: $showsChanges).font(.callout)
            }
            SuggestionText(
                text: session.text.trimmingCharacters(in: .newlines),
                original: showsComparison && showsChanges ? ownText : nil)
        }
        if !session.questions.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text("Check before sending").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                ForEach(session.questions, id: \.self) { question in
                    ComposerNotice(symbol: "questionmark.circle", text: question)
                }
            }
        }
        if !session.sources.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Based on").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                ForEach(session.sources) { source in
                    Button { onOpenSource(source) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: source.label).underline().foregroundStyle(ComposerStyle.accent)
                            if !source.excerpt.isEmpty {
                                Text(verbatim: "“\(source.excerpt)”")
                                    .font(.caption).foregroundStyle(MailColor.secondary).lineLimit(3)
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
        if session.isAcceptable { decision }
    }

    @ViewBuilder private var phaseStatus: some View {
        switch session.phase {
        case .idle, .ready:
            EmptyView()
        case .streaming:
            HStack {
                ProgressView().controlSize(.small)
                Text("Writing a suggestion. You can keep editing.").font(.callout)
                Spacer()
                Button("Stop") { session.stop() }
            }
        case .stopped:
            ComposerNotice(symbol: "stop.circle", text: "Stopped. Request a new suggestion to continue.")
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
        // Not filled like Send, because these only change the draft.
        WrappingLayout(spacing: 8) {
            Button { onAccept(placement, ownText) } label: { Text(primary).fontWeight(.semibold) }
                .buttonStyle(.bordered)
                .keyboardShortcut(
                    ComposerCommand.acceptSuggestion.key,
                    modifiers: ComposerCommand.acceptSuggestion.modifiers)
                .help("\(primary) (\(ComposerCommand.acceptSuggestion.shortcutText))")
            if let secondary {
                Button(secondary, action: onSecondary).buttonStyle(.bordered)
            }
        }
        .disabled(!canAccept)
        Text(afterwards)
            .font(.caption).foregroundStyle(MailColor.secondary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var afterwards: String {
        let text = "This only changes your draft. You still choose when to send it."
        #if os(macOS)
        return text + " Shortcut: \(ComposerCommand.acceptSuggestion.shortcutText)."
        #else
        return text
        #endif
    }
}

/// Shows a suggestion, optionally as changes to the original. Removed words are struck through
/// and added words underlined, so the difference does not rely on color.
struct SuggestionText: View {
    let text: String
    let original: String?

    var body: some View {
        let changes = original.map { TextChange.between($0, text) }
        Text(changes.map(attributed) ?? AttributedString(text))
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(changes.map(spoken) ?? text)
    }

    private func attributed(_ changes: [TextChange]) -> AttributedString {
        changes.reduce(into: AttributedString()) { result, change in
            switch change {
            case .same(let text):
                result += AttributedString(text)
            case .removed(let text):
                var part = AttributedString(text)
                part.strikethroughStyle = .single
                part.foregroundColor = MailColor.secondary
                result += part
            case .added(let text):
                var part = AttributedString(text)
                part.underlineStyle = .single
                part.foregroundColor = ComposerStyle.accent
                result += part
            }
        }
    }

    private func spoken(_ changes: [TextChange]) -> String {
        changes.map { change in
            switch change {
            case .same(let text): return text
            case .removed(let text): return "Removed: \(text). "
            case .added(let text): return "Added: \(text). "
            }
        }.joined()
    }
}
