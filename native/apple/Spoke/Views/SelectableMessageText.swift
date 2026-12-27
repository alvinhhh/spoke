#if os(iOS)
import SwiftUI
import UIKit

/// A single selection range can span the entire body, including paragraphs
/// below the fold. The surrounding conversation owns scrolling.
struct SelectableMessageText: UIViewRepresentable {
    let text: String
    var runs: [BodyRun] = []
    var searchHit: NSRange? = nil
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
        var lastRuns: [BodyRun] = []
        var lastHit: NSRange?
        var lastSize: DynamicTypeSize?
        var lastWeight: LegibilityWeight?
    }
    func makeCoordinator() -> Coordinator { Coordinator() }

    func updateUIView(_ view: UITextView, context: Context) {
        let state = context.coordinator
        // Canonically equivalent strings can have different UTF-16 offsets.
        let newBody = state.lastText?.utf8.elementsEqual(text.utf8) != true
        let restyle = newBody || state.lastRuns != runs || state.lastSize != size || state.lastWeight != weight
        guard restyle || state.lastHit != searchHit else { return }
        state.lastText = text
        state.lastRuns = runs
        state.lastHit = searchHit
        state.lastSize = size
        state.lastWeight = weight

        // Keep the selection when only the highlight or typography changes.
        if newBody {
            view.text = text
            view.selectedRange = NSRange(location: 0, length: 0)
        }
        let content = view.textStorage
        content.beginEditing()
        defer { content.endEditing() }
        let fullRange = NSRange(location: 0, length: content.length)
        if restyle {
            applyStyles(to: content, range: fullRange, traits: view.traitCollection)
        } else {
            content.removeAttribute(.backgroundColor, range: fullRange)
        }
        if let searchHit, searchHit.location >= 0, searchHit.location < content.length,
           searchHit.length > 0, searchHit.length <= content.length - searchHit.location {
            content.addAttribute(.backgroundColor, value: UIColor(MailColor.searchHighlight), range: searchHit)
        }
    }

    private func applyStyles(to content: NSTextStorage, range: NSRange, traits: UITraitCollection) {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        let traits = traits.modifyingTraits { traits in
            traits.preferredContentSizeCategory = UIContentSizeCategory(size)
            if let weight { traits.legibilityWeight = weight == .bold ? .bold : .regular }
        }
        let regular = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traits)
        content.setAttributes([
            .font: regular,
            .paragraphStyle: style,
            .foregroundColor: UIColor(MailColor.ink)
        ], range: range)
        guard !runs.isEmpty, MessageText.validRuns(runs, in: content.string as NSString) else { return }
        let heading = UIFont.preferredFont(forTextStyle: .headline, compatibleWith: traits)
        var fonts = [Int: UIFont]()
        for run in runs {
            let font = fonts[run.style] ?? Self.font(run.style, regular: regular, heading: heading)
            fonts[run.style] = font
            content.addAttribute(.font, value: font, range: NSRange(location: run.start, length: run.length))
        }
    }

    private static func font(_ style: Int, regular: UIFont, heading: UIFont) -> UIFont {
        let base = style & 8 != 0 ? heading : regular
        var descriptor = base.fontDescriptor
        if style & 4 != 0 { descriptor = descriptor.withDesign(.monospaced) ?? descriptor }
        var traits = descriptor.symbolicTraits
        if style & 1 != 0 { traits.insert(.traitBold) }
        if style & (2 | 16) != 0 { traits.insert(.traitItalic) }
        return UIFont(descriptor: descriptor.withSymbolicTraits(traits) ?? descriptor, size: base.pointSize)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: UITextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let size = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        return CGSize(width: width, height: ceil(size.height))
    }
}
#endif
