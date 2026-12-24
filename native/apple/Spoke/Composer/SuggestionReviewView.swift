import SwiftUI

/// Asks for a suggestion and reviews it beside the draft. Nothing here edits the draft.
struct SuggestionReviewView: View {
    let session: SuggestionSession
    let access: ComposerAIAccess
    let fit: SuggestionFit
    /// The user's current text, without signature or quoted history.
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

    private var hasText: Bool { !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Suggested draft").font(.headline).accessibilityAddTraits(.isHeader)
                    Text("Your message stays as it is until you accept.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Close suggestion", systemImage: "xmark", action: onClose)
                    .labelStyle(.iconOnly)
                    .buttonStyle(.borderless)
                    .help("Close suggestion. Your message is not changed.")
            }
            .padding(12)
            Divider()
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
        switch access {
        case .off:
            EmptyView()
        case .unavailable(let reason):
            ComposerNotice(symbol: "exclamationmark.circle", text: reason)
        case .allowed(let destination, let sharedContext):
            if session.phase != .idle { review }
            if session.phase != .streaming { form(destination: destination, sharedContext: sharedContext) }
        }
    }

    // MARK: Request

    @ViewBuilder private func form(destination: String, sharedContext: String?) -> some View {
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
        Text(disclosure(destination: destination, sharedContext: sharedContext))
            .font(.caption).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        if action.needsText, !hasText {
            Text("Write some text first.").font(.callout).foregroundStyle(.secondary)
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

    private func disclosure(destination: String, sharedContext: String?) -> String {
        let shared = sharedContext.map { "your text, the subject and \($0)" } ?? "your text and the subject"
        return "Uses \(shared). Processed by \(destination). Recipients, attachments and your signature are left out."
    }

    // MARK: Review

    @ViewBuilder private var review: some View {
        phaseStatus

        if !session.text.isEmpty {
            if session.isAcceptable, hasText {
                Toggle("Show changes to my text", isOn: $showsChanges).font(.callout)
            }
            SuggestionText(
                text: session.text.trimmingCharacters(in: .newlines),
                original: session.isAcceptable && hasText && showsChanges ? message : nil)
        }
        if !session.questions.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text("Check before sending").font(.subheadline.weight(.semibold))
                ForEach(session.questions, id: \.self) { question in
                    ComposerNotice(symbol: "questionmark.circle", text: question)
                }
            }
        }
        if !session.sources.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Based on").font(.subheadline.weight(.semibold))
                ForEach(session.sources) { source in
                    Button { onOpenSource(source) } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: source.label).underline().foregroundStyle(ComposerStyle.accent)
                            if !source.excerpt.isEmpty {
                                Text(verbatim: "“\(source.excerpt)”")
                                    .font(.caption).foregroundStyle(.secondary).lineLimit(3)
                            }
                        }
                        .multilineTextAlignment(.leading)
                    }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .combine)
                    .accessibilityHint("Opens the message")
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
            ComposerNotice(symbol: "stop.circle", text: "Stopped early. This suggestion may be incomplete.")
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
                primary: hasText ? "Replace my text" : "Use this draft", .replaceMessage,
                secondary: hasText ? "Add below my text" : nil
            ) { onAccept(.addBelowMessage, message) }
        case .draftEdited:
            ComposerNotice(
                symbol: "pencil.line",
                text: "You edited your message after asking for this. Your edits are still there.")
            decisionButtons(
                primary: hasText ? "Add below my text" : "Use this draft", .addBelowMessage,
                secondary: hasText ? "Replace my text…" : nil
            ) { messageToReplace = message }
        }
    }

    private func decisionButtons(
        primary: String,
        _ placement: SuggestionPlacement,
        secondary: String?,
        onSecondary: @escaping () -> Void
    ) -> some View {
        WrappingLayout(spacing: 8) {
            Button(primary) { onAccept(placement, message) }
                .buttonStyle(.borderedProminent)
                .tint(ComposerStyle.accentFill)
                .keyboardShortcut(
                    ComposerCommand.acceptSuggestion.key,
                    modifiers: ComposerCommand.acceptSuggestion.modifiers)
                .help("\(primary) (\(ComposerCommand.acceptSuggestion.shortcutText))")
            if let secondary {
                Button(secondary, action: onSecondary).buttonStyle(.bordered)
            }
        }
        .disabled(!canAccept)
    }
}

/// Shows a suggestion, optionally as changes to the original. Removed words are struck through
/// and added words underlined, so the difference does not rely on color.
private struct SuggestionText: View {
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
                part.foregroundColor = .secondary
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
