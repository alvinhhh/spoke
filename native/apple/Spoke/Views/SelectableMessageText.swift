#if os(iOS)
import SwiftUI
import UIKit

/// A single selection range can span the entire body, including paragraphs
/// below the fold. The surrounding conversation owns scrolling.
struct SelectableMessageText: UIViewRepresentable {
    let text: String
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.legibilityWeight) private var weight

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView(usingTextLayoutManager: false)
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.dataDetectorTypes = []
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    final class Coordinator {
        var lastText: String?
        var lastSize: DynamicTypeSize?
        var lastWeight: LegibilityWeight?
    }
    func makeCoordinator() -> Coordinator { Coordinator() }

    func updateUIView(_ view: UITextView, context: Context) {
        let state = context.coordinator
        guard state.lastText != text || state.lastSize != size || state.lastWeight != weight else { return }
        state.lastText = text
        state.lastSize = size
        state.lastWeight = weight
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        let traits = view.traitCollection.modifyingTraits { traits in
            traits.preferredContentSizeCategory = UIContentSizeCategory(size)
            if let weight { traits.legibilityWeight = weight == .bold ? .bold : .regular }
        }
        view.attributedText = NSAttributedString(string: text, attributes: [
            .font: UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits),
            .paragraphStyle: style,
            .foregroundColor: UIColor(MailColor.ink)
        ])
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: UITextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let size = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        return CGSize(width: width, height: ceil(size.height))
    }
}
#endif
