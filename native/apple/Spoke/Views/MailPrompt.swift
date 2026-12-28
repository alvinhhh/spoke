import SwiftUI

extension View {
    func mailPrompt<Actions: View>(
        _ title: String, isPresented: Binding<Bool>, titleVisibility: Visibility? = nil,
        @ViewBuilder actions: @escaping () -> Actions
    ) -> some View {
        mailPrompt(title, isPresented: isPresented, titleVisibility: titleVisibility,
                   actions: actions, message: { EmptyView() })
    }

    func mailPrompt<Value, Actions: View>(
        _ title: String, isPresented: Binding<Bool>, titleVisibility: Visibility? = nil, presenting value: Value?,
        @ViewBuilder actions: @escaping (Value) -> Actions
    ) -> some View {
        mailPrompt(title, isPresented: isPresented, titleVisibility: titleVisibility, presenting: value,
                   actions: actions, message: { _ in EmptyView() })
    }

    func mailPrompt<Actions: View, Message: View>(
        _ title: String,
        isPresented: Binding<Bool>,
        titleVisibility: Visibility? = nil,
        @ViewBuilder actions: @escaping () -> Actions,
        @ViewBuilder message: @escaping () -> Message
    ) -> some View {
        mailPrompt(title, isPresented: isPresented, titleVisibility: titleVisibility, presenting: true) { _ in
            actions()
        } message: { _ in message() }
    }

    @ViewBuilder func mailPrompt<Value, Actions: View, Message: View>(
        _ title: String,
        isPresented: Binding<Bool>,
        titleVisibility: Visibility? = nil,
        presenting value: Value?,
        @ViewBuilder actions: @escaping (Value) -> Actions,
        @ViewBuilder message: @escaping (Value) -> Message
    ) -> some View {
        #if os(macOS)
        sheet(isPresented: isPresented) {
            if let value {
                PromptPanel(title: title, message: message(value), actions: actions(value))
            }
        }
        #else
        if let titleVisibility {
            confirmationDialog(title, isPresented: isPresented, titleVisibility: titleVisibility,
                               presenting: value, actions: actions, message: message)
        } else {
            alert(title, isPresented: isPresented, presenting: value, actions: actions, message: message)
        }
        #endif
    }
}

#if os(macOS)
struct PromptPanel<Message: View, Actions: View>: View {
    let title: String
    let message: Message
    let actions: Actions
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            VStack(alignment: .leading, spacing: 7) {
                Text(verbatim: title)
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MailColor.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                if Message.self != EmptyView.self {
                    ViewThatFits(in: .vertical) {
                        message.fixedSize(horizontal: false, vertical: true)
                        ScrollView { message.frame(maxWidth: .infinity, alignment: .leading) }
                            .frame(height: 230)
                    }
                    .frame(maxHeight: 230, alignment: .topLeading)
                    .fixedSize(horizontal: false, vertical: true)
                    .font(.system(size: 13))
                    .foregroundStyle(MailColor.read)
                    .lineSpacing(3)
                    .textSelection(.enabled)
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 8) { actions }.fixedSize()
                VStack(alignment: .trailing, spacing: 7) { actions }
            }
            .buttonStyle(PromptButtonFace())
            .frame(maxWidth: .infinity, alignment: .trailing)
        }
        .padding(.horizontal, 22)
        .padding(.vertical, 20)
        .frame(width: 390)
        .fixedSize(horizontal: false, vertical: true)
        .background(MailColor.paper)
        .presentationBackground(MailColor.paper)
        .onExitCommand { dismiss() }
    }
}

// Accessibility invokes a Button's action directly, even with a custom button style.
// Resolve the choice before dismissing since the binding can own the selected draft.
struct MailPromptAction: View {
    @Environment(\.dismiss) private var dismiss
    let title: String
    let role: ButtonRole?
    private let action: () -> Void

    init(_ title: String, role: ButtonRole? = nil, action: @escaping () -> Void) {
        self.title = title
        self.role = role
        self.action = action
    }

    var body: some View {
        Button(role: role) {
            perform { dismiss() }
        } label: {
            Text(verbatim: title)
        }
        .keyboardShortcut(role == .cancel ? .cancelAction : nil)
    }

    func perform(close: () -> Void) {
        action()
        close()
    }
}

private struct PromptButtonFace: ButtonStyle {
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var hovered = false

    func makeBody(configuration: Configuration) -> some View {
        let cancel = configuration.role == .cancel
        let danger = configuration.role == .destructive
        let foreground = danger ? MailColor.danger : cancel ? MailColor.ink : MailColor.accentInk
        let fill = danger ? MailColor.danger.opacity(0.12) : cancel ? MailColor.field : MailColor.accent
        let shape = RoundedRectangle(cornerRadius: 7, style: .continuous)
        configuration.label
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(foreground)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(minWidth: 72, minHeight: 30)
            .background {
                shape.fill(fill)
                shape.fill(foreground.opacity(configuration.isPressed ? 0.14 : hovered ? 0.075 : 0))
                if contrast == .increased { shape.strokeBorder(MailColor.ink.opacity(0.68)) }
            }
            .contentShape(shape)
            .onHover { hovered = $0 }
            .animation(reduceMotion ? nil : .easeOut(duration: 0.10), value: hovered)
    }
}
#else
typealias MailPromptAction = Button<Text>
#endif
