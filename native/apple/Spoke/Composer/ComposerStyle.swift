import SwiftUI

enum ComposerStyle {
    static let accent = MailColor.focus
    static let accentFill = adaptive(light: (0.16, 0.16, 0.15), dark: (0.30, 0.29, 0.28))
    static let surface = MailColor.paper
    static let quietSurface = MailColor.field

    #if os(macOS)
    /// Every icon gets a target of this size. Glyphs differ in width, so equal gaps alone look uneven.
    static let target: CGFloat = 28
    /// 12 pt, for small facts beside a title or an address.
    static let detail = Font.callout

    /// A color token for AppKit text. Resolved for each appearance it is drawn in, which converting
    /// the `Color` once does not promise.
    static func native(_ token: Color) -> NSColor {
        NSColor(name: nil) { appearance in
            var environment = EnvironmentValues()
            environment.colorScheme = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? .dark : .light
            var color: NSColor?
            appearance.performAsCurrentDrawingAppearance {
                color = NSColor(cgColor: token.resolve(in: environment).cgColor)
            }
            return color ?? .textColor
        }
    }
    #else
    static let target: CGFloat = 44
    static let detail = Font.caption
    #endif

    private static func adaptive(
        light: (Double, Double, Double), dark: (Double, Double, Double)
    ) -> Color {
        #if os(macOS)
        return Color(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let value = isDark ? dark : light
            return NSColor(srgbRed: value.0, green: value.1, blue: value.2, alpha: 1)
        })
        #else
        return Color(uiColor: UIColor { traits in
            let value = traits.userInterfaceStyle == .dark ? dark : light
            return UIColor(red: value.0, green: value.1, blue: value.2, alpha: 1)
        })
        #endif
    }
}

/// The sheet can be visible behind a file picker or another window.
/// Keep text and fill together when macOS de-emphasizes inactive controls.
struct DeliveryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var scheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .labelStyle(.titleAndIcon)
            .lineLimit(1)
            .padding(.horizontal, 15)
            #if os(macOS)
            .frame(minHeight: 32)
            #else
            .frame(minHeight: 44)
            #endif
            .foregroundStyle(scheme == .dark ? Color.black : .white)
            .background(scheme == .dark ? Color(white: 0.90) : ComposerStyle.accentFill,
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .opacity(isEnabled ? (configuration.isPressed ? 0.75 : 1) : 0.48)
            .fixedSize()
    }
}

/// The quiet controls around the message. On a Mac they answer the pointer like the inbox toolbar.
struct ComposerToolStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        #if os(macOS)
        QuietButton().makeBody(configuration: configuration).opacity(isEnabled ? 1 : 0.48)
        #else
        configuration.label.opacity(isEnabled ? (configuration.isPressed ? 0.6 : 1) : 0.48)
        #endif
    }
}

/// The hairline that also separates the parts of the inbox.
struct ComposerRule: View {
    var axis = Axis.horizontal

    var body: some View {
        Rectangle().fill(MailColor.line)
            .frame(width: axis == .vertical ? 0.5 : nil, height: axis == .horizontal ? 0.5 : nil)
    }
}

/// Composer commands and their shortcuts. The host can list these in its shortcut help.
enum ComposerCommand: CaseIterable, Identifiable {
    case send, sendLater, remind, delivery, attach, snippets, copyFields, suggest, acceptSuggestion, close

    var id: Self { self }

    var title: String {
        switch self {
        case .send: return "Send"
        case .sendLater: return "Send later"
        case .remind: return "Remind me"
        case .delivery: return "Delivery options"
        case .attach: return "Attach files"
        case .snippets: return "Insert snippet"
        case .copyFields: return "Show Cc and Bcc"
        case .suggest: return "Suggest a draft"
        case .acceptSuggestion: return "Accept suggestion"
        case .close: return "Close and keep draft"
        }
    }

    var key: KeyEquivalent {
        switch self {
        case .send, .acceptSuggestion: return .return
        case .sendLater: return "s"
        case .remind: return "r"
        case .delivery: return "o"
        case .attach: return "a"
        case .snippets: return "k"
        case .copyFields: return "b"
        case .suggest: return "j"
        case .close: return .escape
        }
    }

    var modifiers: EventModifiers {
        switch self {
        case .send: return .command
        case .attach: return [.command, .shift]
        case .close: return []
        default: return [.command, .option]
        }
    }

    var shortcutText: String {
        let name: String
        switch key {
        case .return: name = "↩"
        case .escape: name = "esc"
        default: name = String(key.character).uppercased()
        }
        return (modifiers.contains(.option) ? "⌥" : "")
            + (modifiers.contains(.shift) ? "⇧" : "")
            + (modifiers.contains(.command) ? "⌘" : "")
            + name
    }

    var help: String { "\(title) (\(shortcutText))" }
}

/// A short message with an icon, so meaning never depends on color alone.
struct ComposerNotice<Trailing: View>: View {
    let symbol: String
    let text: String
    var isProblem = false
    @ViewBuilder var trailing: Trailing

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                label.lineLimit(1)
                Spacer(minLength: 8)
                trailing
            }
            VStack(alignment: .leading, spacing: 8) {
                label.fixedSize(horizontal: false, vertical: true)
                trailing
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.callout)
    }

    private var label: some View {
        Label {
            Text(verbatim: text).foregroundStyle(.primary)
        } icon: {
            Image(systemName: symbol).foregroundStyle(isProblem ? MailColor.flag : ComposerStyle.accent)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(isProblem ? "Problem: \(text)" : text)
    }
}

extension ComposerNotice where Trailing == EmptyView {
    init(symbol: String, text: String, isProblem: Bool = false) {
        self.init(symbol: symbol, text: text, isProblem: isProblem) { EmptyView() }
    }
}

/// Gives its content at least `minHeight` inside a scroll view, so flexible parts fill the space.
struct FillingLayout: Layout {
    var minHeight: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let ideal = subviews.first?.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) ?? .zero
        return CGSize(width: proposal.width ?? ideal.width, height: max(ideal.height, minHeight))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// Lays items out in rows. The last item takes the rest of its row.
struct WrappingLayout: Layout {
    var spacing: CGFloat = 6
    var lastItemMinimum: CGFloat?

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 480
        let frames = frames(for: subviews, width: width)
        return CGSize(width: width, height: frames.map(\.maxY).max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (subview, frame) in zip(subviews, frames(for: subviews, width: bounds.width)) {
            subview.place(
                at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                proposal: ProposedViewSize(frame.size))
        }
    }

    private func frames(for subviews: Subviews, width: CGFloat) -> [CGRect] {
        var frames: [CGRect] = []
        var x: CGFloat = 0, y: CGFloat = 0, rowHeight: CGFloat = 0, rowStart = 0

        func finishRow() {
            for index in rowStart..<frames.count {
                frames[index].origin.y += (rowHeight - frames[index].height) / 2
            }
            rowStart = frames.count
        }

        for (index, subview) in subviews.enumerated() {
            let stretches = lastItemMinimum != nil && index == subviews.count - 1
            var size = subview.sizeThatFits(ProposedViewSize(width: width, height: nil))
            size.width = stretches ? lastItemMinimum ?? 0 : min(size.width, width)
            if x > 0, x + size.width > width {
                finishRow()
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            if stretches { size.width = max(0, width - x) }
            frames.append(CGRect(origin: CGPoint(x: x, y: y), size: size))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
        finishRow()
        return frames
    }
}
