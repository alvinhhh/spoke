#if os(macOS)
import SwiftUI

/// One baseline for the text columns. The enclosing SwiftUI button owns
/// keyboard focus, the accessibility label, the menu and all mouse actions.
struct ConversationLine: NSViewRepresentable {
    struct Content: Equatable {
        let row: MailRow
        let time: String
        let account: String?
        let senderWidth, accountWidth: CGFloat
        let showTools, showCheckbox: Bool
    }

    let content: Content

    func makeNSView(context: Context) -> Line {
        let line = Line(frame: .zero)
        line.setAccessibilityElement(false)
        return line
    }

    func updateNSView(_ line: Line, context: Context) {
        line.content = content
    }

    final class Line: NSView {
        var content: Content? {
            didSet { if content != oldValue { needsDisplay = true } }
        }
        override var isFlipped: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            needsDisplay = true
        }

        private static let timeFont = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .regular)
        private static let countFont = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        private static let metadataFont = NSFont.systemFont(ofSize: 11.5)
        private static let previewFont = NSFont.systemFont(ofSize: 12.5)
        private static let subject = NSFont.systemFont(ofSize: 13.5)
        private static let medium = NSFont.systemFont(ofSize: 13.5, weight: .medium)
        private static let strong = NSFont.systemFont(ofSize: 13.5, weight: .semibold)
        private static let ink = NSColor(MailColor.ink)
        private static let read = NSColor(MailColor.read)
        private static let muted = NSColor(MailColor.muted)
        private static let secondary = NSColor(MailColor.secondary)
        private static let focus = NSColor(MailColor.focus)
        private static let attachment = symbol("paperclip", secondary)
        private static let star = symbol("star.fill", NSColor(MailColor.flag))
        private static let left = paragraph(.left)
        private static let right = paragraph(.right)
        private static let address = paragraph(.right, .byTruncatingMiddle)

        private static func paragraph(_ alignment: NSTextAlignment, _ mode: NSLineBreakMode = .byTruncatingTail) -> NSParagraphStyle {
            let style = NSMutableParagraphStyle()
            style.alignment = alignment
            style.lineBreakMode = mode
            return style
        }

        private static func symbol(_ name: String, _ color: NSColor) -> NSImage? {
            let configuration = NSImage.SymbolConfiguration(pointSize: 11, weight: .regular)
                .applying(.init(paletteColors: [color]))
            return NSImage(systemSymbolName: name, accessibilityDescription: nil)?.withSymbolConfiguration(configuration)
        }

        override func draw(_ dirtyRect: NSRect) {
            guard let content, bounds.width > 0 else { return }
            let row = content.row
            let color = row.unread ? Self.ink : Self.read
            let baseline = (bounds.midY + 4.5).rounded()
            func text(_ value: String, _ x: CGFloat, _ width: CGFloat, _ font: NSFont,
                      _ color: NSColor, _ paragraph: NSParagraphStyle? = nil) {
                guard width > 0, !value.isEmpty else { return }
                let rect = NSRect(x: x, y: baseline - font.ascender, width: width, height: ceil(font.ascender - font.descender + 1))
                (value as NSString).draw(in: rect, withAttributes: [
                    .font: font, .foregroundColor: color, .paragraphStyle: paragraph ?? Self.left
                ])
            }

            text(content.time, 0, 56, Self.timeFont, Self.muted, Self.right)
            if row.unread && !content.showCheckbox {
                Self.focus.setFill()
                NSBezierPath(ovalIn: NSRect(x: 66, y: bounds.midY - 3, width: 6, height: 6)).fill()
            }
            let senderFont = row.unread ? Self.strong : Self.medium
            let senderX: CGFloat = 82
            var senderWidth = content.senderWidth
            if row.count > 1 {
                let count = String(row.count)
                let size = ceil((count as NSString).size(withAttributes: [.font: Self.countFont]).width)
                senderWidth -= size + 5
                let occupied = min(senderWidth, ceil((row.sender as NSString).size(withAttributes: [.font: senderFont]).width))
                text(count, senderX + occupied + 5, size, Self.countFont, Self.secondary)
            }
            text(row.sender, senderX, senderWidth, senderFont, color)

            let end = bounds.maxX - content.accountWidth
            if let account = content.account {
                text(account, end + 5, content.accountWidth - 5, Self.metadataFont, Self.muted, Self.address)
            }
            if !content.showTools {
                var trailing = end
                for image in [row.starred ? Self.star : nil, row.hasAttachments ? Self.attachment : nil].compactMap({ $0 }) {
                    trailing -= image.size.width
                    let rect = NSRect(x: trailing, y: bounds.midY - image.size.height * 0.5,
                                      width: image.size.width, height: image.size.height)
                    image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                    trailing -= 7
                }
            }

            let start = senderX + content.senderWidth + 16
            let available = end - (content.showTools ? 122 : 44) - start
            let subject = row.subject.isEmpty ? "(No subject)" : row.subject
            let subjectFont = row.unread ? Self.medium : Self.subject
            text(subject, start, available, subjectFont, color)
            if !row.preview.isEmpty && available > 0 {
                let offset = ceil((subject as NSString).size(withAttributes: [.font: subjectFont]).width) + 8
                if available - offset >= 18 {
                    text(row.preview, start + offset, available - offset, Self.previewFont, Self.muted)
                }
            }
        }
    }
}
#endif
