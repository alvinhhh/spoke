import SwiftUI

enum ComposerField: Hashable {
    case to, cc, bcc, subject

    static func correction(for issue: DraftIssue, in draft: ComposeDraft) -> ComposerField? {
        switch issue {
        case .noRecipients: return .to
        case .incompleteAddress(let raw):
            let fields: [(ComposerField, String)] = [(.to, draft.to), (.cc, draft.cc), (.bcc, draft.bcc)]
            return fields.first { _, text in
                RecipientFieldState(text).recipients.contains { !$0.isValid && $0.raw == raw }
            }?.0
        default: return nil
        }
    }
}

struct RecipientField: View {
    let title: String
    let field: ComposerField
    let text: String
    let isEditable: Bool
    var focus: FocusState<ComposerField?>.Binding
    let onChange: (String) -> Void

    @State private var state: RecipientFieldState
    /// What the text field shows. Kept apart from the entry because AppKit ignores a field
    /// value that changes while the field is still reporting a keystroke.
    @State private var typed = ""

    init(
        title: String,
        field: ComposerField,
        text: String,
        isEditable: Bool,
        focus: FocusState<ComposerField?>.Binding,
        onChange: @escaping (String) -> Void
    ) {
        self.title = title
        self.field = field
        self.text = text
        self.isEditable = isEditable
        self.focus = focus
        self.onChange = onChange
        _state = State(initialValue: RecipientFieldState(text))
    }

    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var typeSize

    private var showsSingleAddress: Bool {
        focus.wrappedValue != field && typed.isEmpty && state.entry.isEmpty &&
            state.recipients.count == 1 && state.recipients[0].isValid
    }
    #endif

    private var layout: some Layout {
        let wrapping = WrappingLayout(lastItemMinimum: focus.wrappedValue == field || !typed.isEmpty ? 80 : 24)
        #if os(iOS)
        // Keep the same text field mounted when tapping Add or tabbing into the line.
        return showsSingleAddress ? AnyLayout(HStackLayout(spacing: 4)) : AnyLayout(wrapping)
        #else
        return wrapping
        #endif
    }

    var body: some View {
        layout {
            ForEach(Array(state.recipients.enumerated()), id: \.element.id) { index, recipient in
                chip(recipient, position: index + 1)
            }
            entry
        }
        .onChange(of: text) { state.sync(from: text) }
        .onChange(of: typed) { if typed != state.entry { typed = state.entry } }
        .onChange(of: state.entry) { if typed != state.entry { typed = state.entry } }
        .onChange(of: focus.wrappedValue) { old, new in
            if old == field, new != field { update { $0.commit() } }
        }
    }

    private var entry: some View {
        TextField("", text: Binding(
            get: { typed },
            set: { new in
                guard new != typed else { return }
                typed = new
                update { $0.type(new) }
            }))
            .textFieldStyle(.plain)
            .autocorrectionDisabled()
            #if os(iOS)
            .keyboardType(.emailAddress)
            .textInputAutocapitalization(.never)
            .textContentType(.emailAddress)
            #endif
            .focused(focus, equals: field)
            .disabled(!isEditable)
            .onSubmit {
                update { $0.commit() }
                focus.wrappedValue = field
            }
            // The Backspace key sends U+007F on a Mac, which .delete does not match.
            .onKeyPress(keys: [.delete, KeyEquivalent("\u{7F}")], phases: .down) { _ in
                guard isEditable, state.entry.isEmpty, let last = state.recipients.last else { return .ignored }
                remove(last)
                return .handled
            }
            .accessibilityLabel("Add \(title) recipient")
            .accessibilityHint("Separate addresses with commas")
            .padding(.vertical, 4)
            #if os(macOS)
            .overlay(alignment: .leading) {
                if isEditable, focus.wrappedValue != field, !state.recipients.isEmpty, typed.isEmpty, state.entry.isEmpty {
                    Image(systemName: "plus").font(.system(size: 11, weight: .medium))
                        .foregroundStyle(MailColor.secondary)
                        .padding(.leading, 4)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            #else
            .frame(width: showsSingleAddress ? 44 : nil)
            .frame(minHeight: showsSingleAddress ? 44 : nil)
            .overlay {
                if showsSingleAddress && isEditable {
                    Image(systemName: "plus.circle")
                        .foregroundStyle(MailColor.secondary)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .contentShape(Rectangle())
                        .onTapGesture { focus.wrappedValue = field }
                        .accessibilityHidden(true)
                }
            }
            #endif
    }

    private func token(_ recipient: Recipient) -> some View {
        HStack(spacing: 4) {
            if !recipient.isValid {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MailColor.flag)
                    .leavesBaselineToText()
            }
            #if os(iOS)
            // Keep Edit and Remove as sibling buttons with separate hit targets.
            editButton(recipient)
            #else
            Text(verbatim: recipient.displayName).lineLimit(1).truncationMode(.middle)
            #endif
            if isEditable {
                Button {
                    remove(recipient)
                } label: {
                    Image(systemName: "xmark").font(.caption2.weight(.semibold)).padding(4)
                        .touchTarget()
                }
                .buttonStyle(.plain)
                .foregroundStyle(MailColor.secondary)
                .leavesBaselineToText()
                .accessibilityLabel("Remove \(recipient.displayName)")
            }
        }
        .padding(.leading, 8)
        .padding(.trailing, isEditable ? 4 : 8)
        .padding(.vertical, 3)
        .background(MailColor.field, in: RoundedRectangle(cornerRadius: 6))
    }

    #if os(iOS)
    private func editButton(_ recipient: Recipient, fillsRow: Bool = false) -> some View {
        let label = typeSize.isAccessibilitySize || !recipient.isValid ? recipient.raw : recipient.displayName
        return Button { edit(recipient) } label: {
            Text(verbatim: label)
                .mailAddressLayout()
                .lineLimit(nil)
                .fixedSize(horizontal: false, vertical: true)
                .multilineTextAlignment(.leading)
                .frame(minWidth: 44, maxWidth: fillsRow ? .infinity : nil, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!isEditable)
    }
    #endif

    @ViewBuilder private func recipientLabel(_ recipient: Recipient) -> some View {
        #if os(iOS)
        if showsSingleAddress {
            editButton(recipient, fillsRow: true)
        } else {
            token(recipient)
        }
        #else
        token(recipient)
        #endif
    }

    private func chip(_ recipient: Recipient, position: Int) -> some View {
        recipientLabel(recipient)
            .help(recipient.isValid ? recipient.address : "Not one complete email address")
            .contextMenu {
                #if os(iOS)
                Section(recipient.isValid ? recipient.address : "Not one complete email address") {
                    recipientActions(recipient)
                }
                #else
                recipientActions(recipient)
                #endif
            }
            #if !os(iOS)
            .onTapGesture(count: 2) { edit(recipient) }
            #endif
            // Adjacent static labels merge into a single item on macOS. Each address
            // needs its own edit action and a Remove action for that address alone.
            .accessibilityRepresentation {
                Button { edit(recipient) } label: {
                    Text(verbatim: recipient.spokenLabel)
                }
                .disabled(!isEditable)
                .accessibilityIdentifier("recipient.\(title).\(position)")
                .accessibilityValue("\(title) recipient \(position) of \(state.recipients.count)")
                .accessibilityHint(isEditable ? "Edit address" : "")
                .accessibilityActions {
                    if isEditable {
                        Button("Remove") { remove(recipient) }
                    }
                }
            }
    }

    @ViewBuilder private func recipientActions(_ recipient: Recipient) -> some View {
        if isEditable {
            Button("Edit") { edit(recipient) }
            Button("Remove") { remove(recipient) }
        }
    }

    private func remove(_ recipient: Recipient) {
        guard isEditable, state.recipients.contains(where: { $0.id == recipient.id }) else { return }
        update { $0.remove(recipient.id) }
        AccessibilityNotification.Announcement("Removed \(recipient.address) from \(title)").post()
    }

    private func edit(_ recipient: Recipient) {
        guard isEditable else { return }
        update { $0.edit(recipient.id) }
        focus.wrappedValue = field
    }

    private func update(_ change: (inout RecipientFieldState) -> Void) {
        guard isEditable else { return }
        change(&state)
        let serialized = state.serialized
        if serialized != text { onChange(serialized) }
    }
}

private extension View {
    /// A row lines its label up with the highest baseline inside it, and an icon beside the
    /// address would be the highest.
    func leavesBaselineToText() -> some View { alignmentGuide(.firstTextBaseline) { $0[.bottom] } }
}
