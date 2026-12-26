import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

struct Notices: View {
    @Environment(\.dismiss) private var dismiss
    @State private var text: String?
    @State private var failed = false

    var body: some View {
        SheetFrame("Third-party notices", done: { dismiss() }) {
            if let text {
                ReadOnlyDocument(text: text, label: "Third-party notices", monospaced: false)
            } else if failed {
                Text("Couldn’t open the bundled notices. Reinstall Spoke and try again.")
                    .padding(20)
            } else {
                ProgressView("Loading notices…")
            }
        }
        .task {
            guard text == nil, !failed else { return }
            let loaded = await Task.detached(priority: .utility) { () -> String? in
                guard let url = Bundle.main.url(forResource: "ThirdPartyNotices", withExtension: "txt") else { return nil }
                return try? String(contentsOf: url, encoding: .utf8)
            }.value
            guard !Task.isCancelled else { return }
            if let loaded, !loaded.isEmpty { text = loaded }
            else { failed = true }
        }
    }
}

#if os(macOS)
struct ReadOnlyDocument: NSViewRepresentable {
    let text: String
    let label: String
    let monospaced: Bool

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        let view = NSTextView(frame: scroll.contentView.bounds)
        view.isEditable = false
        view.isSelectable = true
        view.isRichText = false
        view.drawsBackground = false
        view.isAutomaticLinkDetectionEnabled = false
        view.isAutomaticDataDetectionEnabled = false
        view.font = monospaced ? .monospacedSystemFont(ofSize: 14, weight: .regular) : .systemFont(ofSize: NSFont.systemFontSize)
        view.textColor = .labelColor
        view.textContainerInset = NSSize(width: 16, height: 16)
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true
        view.textContainer?.containerSize = NSSize(width: scroll.contentSize.width, height: CGFloat.greatestFiniteMagnitude)
        view.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        view.setAccessibilityLabel(label)
        scroll.documentView = view
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView, view.string != text else { return }
        view.string = text
    }
}
#else
struct ReadOnlyDocument: UIViewRepresentable {
    let text: String
    let label: String
    let monospaced: Bool

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.isEditable = false
        view.isSelectable = true
        view.dataDetectorTypes = []
        view.font = monospaced
            ? UIFontMetrics(forTextStyle: .body).scaledFont(for: .monospacedSystemFont(ofSize: 16, weight: .regular))
            : .preferredFont(forTextStyle: .body)
        view.adjustsFontForContentSizeCategory = true
        view.textColor = .label
        view.backgroundColor = .clear
        view.textContainerInset = UIEdgeInsets(top: 16, left: 16, bottom: 16, right: 16)
        view.accessibilityLabel = label
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        if view.text != text { view.text = text }
    }
}
#endif
