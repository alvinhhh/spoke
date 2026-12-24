import SwiftUI

enum ComposerStyle {
    /// Teal for text and icons, dark enough to read on light surfaces and light enough on dark ones.
    static let accent = adaptive(light: (0.00, 0.42, 0.45), dark: (0.38, 0.80, 0.80))
    /// Teal behind white button text.
    static let accentFill = adaptive(light: (0.00, 0.42, 0.45), dark: (0.00, 0.46, 0.49))

    #if os(macOS)
    static let surface = Color(nsColor: .textBackgroundColor)
    static let quietSurface = Color(nsColor: .windowBackgroundColor)
    #else
    static let surface = Color(uiColor: .systemBackground)
    static let quietSurface = Color(uiColor: .secondarySystemBackground)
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

/// Composer commands and their shortcuts. The host can list these in its shortcut help.
enum ComposerCommand: CaseIterable, Identifiable {
    case send, sendLater, remind, attach, snippets, copyFields, suggest, acceptSuggestion, close

    var id: Self { self }

    var title: String {
        switch self {
        case .send: return "Send"
        case .sendLater: return "Send later"
        case .remind: return "Remind me"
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
            Image(systemName: symbol).foregroundStyle(isProblem ? Color.orange : ComposerStyle.accent)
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
