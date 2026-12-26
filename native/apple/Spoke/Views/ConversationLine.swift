#if os(macOS)
import CoreText
import SwiftUI

/// Fit the excerpt at a natural break. Tail clipping can make an amount
/// like “400 copies” appear to be “40…” in a narrow reading pane.
enum InboxPreview {
    static func fit(_ value: String, font: NSFont, width: CGFloat) -> String {
        guard !value.isEmpty, width > 0 else { return "" }
        let style: [NSAttributedString.Key: Any] = [.font: font]
        let text = NSAttributedString(string: value, attributes: style)
        if text.size().width <= width { return value }
        let available = width - ("…" as NSString).size(withAttributes: style).width
        guard available > 0 else { return "…" }
        let typesetter = CTTypesetterCreateWithAttributedString(text)
        let end = CTTypesetterSuggestLineBreak(typesetter, 0, Double(available))
        let source = value as NSString
        let suffix = source.substring(from: end)
        var prefix = source.substring(to: end)
        // Core Text can fall back to a character break for a long first word.
        if prefix.last?.isNumber == true, suffix.first?.isNumber == true {
            while prefix.last?.isNumber == true { prefix.removeLast() }
        }
        prefix = prefix.trimmingCharacters(in: .whitespacesAndNewlines)
        while let last = prefix.last, last == "." || last == "…" { prefix.removeLast() }
        return prefix + "…"
    }
}

/// The list and the full-width reader share their time, sender and subject
/// positions. Leave more room for the message on small windows.
struct InboxColumns: Equatable {
    let clock: ConversationLine.ClockColumn
    let leading, trailing, senderWidth, accountWidth: CGFloat
    var time: CGFloat { leading + ConversationLine.ClockColumn.inset }
    var sender: CGFloat { leading + clock.sender }
    var afterSender: CGFloat { Self.gap }
    var marginDates: Bool { leading >= 76 }
    var dateInset: CGFloat { max(12, leading - 65) }
    // The reader can use the mailbox column for a longer sender name.
    var readerSenderWidth: CGFloat { senderWidth + accountWidth }
    var subject: CGFloat { sender + readerSenderWidth + afterSender }
    static let toolWidth: CGFloat = 29
    static let toolsWidth = toolWidth * 4

    func hoverActions(in width: CGFloat) -> Range<CGFloat> {
        let edge = max(0, width)
        return max(0, edge - Self.toolsWidth)..<edge
    }
    static let gap: CGFloat = 16

    init(width: CGFloat, locale: Locale, unified: [MailAccount] = []) {
        clock = .init(locale: locale)
        let extra = max(0, floor((width - 1390) * 0.5))
        leading = max(extra, min(78, max(10, floor((width - 860) * 0.23))))
        trailing = max(extra, 10) + 14
        // Use one mailbox column for the page. Changing account on adjacent rows
        // should never move the subject or displace a keyboard action.
        if unified.count < 2 { accountWidth = 0 }
        else if unified.allSatisfy({ $0.sample }) { accountWidth = 65 }
        else { accountWidth = max(85, min(120, floor(width * 0.11))) }
        senderWidth = min(134, max(112, floor(width * 0.15)))
    }
}

private enum InboxColumnsKey: EnvironmentKey {
    static let defaultValue: InboxColumns? = nil
}
extension EnvironmentValues {
    var inboxColumns: InboxColumns? {
        get { self[InboxColumnsKey.self] }
        set { self[InboxColumnsKey.self] = newValue }
    }
}

/// One AppKit button per visible conversation. It owns keyboard focus and
/// accessibility, and its text columns share a single baseline.
@MainActor
struct ConversationLine {
    /// A clock can start with a day period or end with one. Keep its full label and
    /// the hit area of the checkbox clear of the gutter in both cases.
    struct ClockColumn: Equatable {
        static let inset: CGFloat = 12
        fileprivate static let timeFont = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .regular)
        let format: Date.FormatStyle
        let width: CGFloat
        let textInset: CGFloat
        var checkbox: CGFloat { Self.inset + width }
        var sender: CGFloat { checkbox + 26 }

        init(locale: Locale, calendar: Calendar = .current) {
            let style = Date.FormatStyle(locale: locale, calendar: calendar, timeZone: calendar.timeZone)
                .hour().minute()
            format = style
            let widths = [11, 23].compactMap { hour -> CGFloat? in
                guard let sample = calendar.date(bySettingHour: hour, minute: 59, second: 0, of: Date()) else { return nil }
                return (sample.formatted(style) as NSString).size(withAttributes: [.font: Self.timeFont]).width
            }
            let textWidth = ceil(widths.max() ?? 54)
            width = max(40, textWidth + 2)
            textInset = width - textWidth
        }
    }

    struct Content: Equatable {
        let row: MailRow
        let clock: ClockColumn
        let time: String
        let account: String?
        let senderWidth, accountWidth: CGFloat
        let showTools, showCheckbox: Bool
        var graphAccount = false
    }

    let content: Content
    let title, status, help: String
    let selected, marked: Bool
    var open: () -> Void
    var mark: () -> Void
    var run: (SwipeCommand) -> Void

    final class RowButton: NSButton {
        let line = Line(frame: .zero)
        private var entry: ConversationLine?
        private var actionVersion = 0

        override init(frame: NSRect) {
            super.init(frame: frame)
            isBordered = false
            title = ""
            target = self
            action = #selector(activate)
            line.setAccessibilityElement(false)
            line.frame = bounds
            line.autoresizingMask = [.width, .height]
            addSubview(line)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }

        @objc private func activate() { entry?.open() }

        override func menu(for event: NSEvent) -> NSMenu? { superview?.menu(for: event) }

        func invalidateActions() {
            actionVersion &+= 1
            entry = nil
            setAccessibilityCustomActions([])
        }

        func show(_ next: ConversationLine) {
            let previous = entry
            entry = next
            line.content = next.content
            if previous?.help != next.help { toolTip = next.help }
            if previous?.title != next.title { setAccessibilityLabel(next.title) }
            if previous?.status != next.status { setAccessibilityValueDescription(next.status) }
            setAccessibilitySelected(next.marked || next.selected)
            let row = next.content.row
            if previous?.content.row.id != row.id {
                setAccessibilityIdentifier("thread." + row.accountId + "." + row.threadId)
            }
            guard previous?.content.row.id != row.id || previous?.marked != next.marked ||
                  previous?.content.row.unread != row.unread else { return }
            actionVersion &+= 1
            let version = actionVersion
            func action(_ name: String, _ perform: @escaping (ConversationLine) -> Void) -> NSAccessibilityCustomAction {
                return NSAccessibilityCustomAction(name: name) { [weak self] in
                    guard let self, self.isEnabled, self.actionVersion == version, let entry = self.entry else { return false }
                    perform(entry)
                    return true
                }
            }
            setAccessibilityCustomActions([
                action(next.marked ? "Deselect" : "Select") { $0.mark() },
                action("Archive") { $0.run(.archive) },
                action(row.unread ? "Mark read" : "Mark unread") { $0.run(.read) },
                action("Snooze") { $0.run(.snooze) }
            ])
        }
    }

    final class Line: NSView {
        var content: Content? {
            didSet {
                if content?.row.preview != oldValue?.row.preview || content?.row.searchMatch != oldValue?.row.searchMatch
                    || (content?.row.searchMatch != nil && content?.row.at != oldValue?.row.at) { preview = nil }
                if content != oldValue { needsDisplay = true }
            }
        }
        override var isFlipped: Bool { true }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
        override func viewDidChangeEffectiveAppearance() {
            super.viewDidChangeEffectiveAppearance()
            preview = nil
            needsDisplay = true
        }

        private static let countFont = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        private static let metadataFont = NSFont.systemFont(ofSize: 12, weight: .regular)
        private static let accountFont = NSFont.systemFont(ofSize: 12, weight: .medium)
        private static let work = NSColor(MailColor.work)
        private static let personal = NSColor(MailColor.personal)
        private static let previewFont = NSFont.systemFont(ofSize: 12.5)
        private static let statusFont = NSFont.systemFont(ofSize: 12.5, weight: .medium)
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
        private static let address = paragraph(.left, .byTruncatingMiddle)
        private static let draft = NSFont.systemFont(ofSize: 11.5, weight: .semibold)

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

        private static let previewStyle: [NSAttributedString.Key: Any] = [
            .font: previewFont,
            NSAttributedString.Key(kCTForegroundColorFromContextAttributeName as String): true
        ]
        private static let ellipsis = CTLineCreateWithAttributedString(
            NSAttributedString(string: "…", attributes: previewStyle))
        private var preview: (width: CGFloat, line: CTLine)?

        private func matchedPreview(_ match: SearchMatch, latest: Date, width: CGFloat) -> NSAttributedString {
            let context = match.context(latest: latest)
            let prefix = context.isEmpty ? "" : context + (match.text.isEmpty ? "" : "  ·  ")
            let label = NSMutableAttributedString(string: prefix, attributes: [
                .font: Self.previewFont, .foregroundColor: Self.read
            ])
            // A status remains distinct even when the two text colors converge.
            let style: [NSAttributedString.Key: Any] = match.field == .provider
                ? [.font: Self.statusFont, .foregroundColor: Self.read] : Self.previewStyle
            let body = NSMutableAttributedString(string: match.text, attributes: style)
            let ranges = match.ranges
            for range in ranges {
                body.setAttributes([
                    .font: NSFont.systemFont(ofSize: Self.previewFont.pointSize, weight: .semibold),
                    .foregroundColor: Self.ink
                ], range: range)
            }
            // A long subject or the hover tools can leave just a few words.
            // Trim the lead-in before sacrificing the word the user searched for.
            if let first = ranges.first, first.location > 0 {
                let line = CTLineCreateWithAttributedString(body)
                let end = CTLineGetOffsetForStringIndex(line, NSMaxRange(first), nil)
                let excess = end + label.size().width + 20 - width
                if excess > 0 {
                    let edge = CTLineGetStringIndexForPosition(line, CGPoint(x: excess + 14, y: 0))
                    let count = min(max(0, edge), first.location)
                    if count > 0 {
                        let trim = (match.text as NSString).rangeOfComposedCharacterSequences(for: NSRange(location: 0, length: count))
                        body.replaceCharacters(in: trim, with: NSAttributedString(string: "…", attributes: Self.previewStyle))
                    }
                }
            }
            label.append(body)
            return label
        }

        // The preview is a single line. Retain just its layout while the
        // same row is on screen. Paint it in the current appearance each time.
        private func drawPreview(_ row: MailRow, x: CGFloat, width: CGFloat, baseline: CGFloat) {
            guard let context = NSGraphicsContext.current?.cgContext else { return }
            if preview?.width != width {
                let text: NSAttributedString
                if let result = row.searchMatch, result.hasContext {
                    text = matchedPreview(result, latest: row.date, width: width)
                } else {
                    let value = InboxPreview.fit(row.preview, font: Self.previewFont, width: width)
                    text = NSAttributedString(string: value, attributes: Self.previewStyle)
                }
                let line = CTLineCreateWithAttributedString(text)
                let fitted = CTLineCreateTruncatedLine(line, Double(width), .end, Self.ellipsis)
                preview = (width, fitted ?? Self.ellipsis)
            }
            guard let line = preview?.line else { return }
            let matrix = context.textMatrix
            let position = context.textPosition
            context.saveGState()
            context.clip(to: CGRect(x: x, y: bounds.minY, width: width, height: bounds.height))
            context.translateBy(x: x, y: baseline)
            context.scaleBy(x: 1, y: -1)
            context.textMatrix = .identity
            context.textPosition = .zero
            Self.muted.setFill()
            CTLineDraw(line, context)
            context.restoreGState()
            context.textMatrix = matrix
            context.textPosition = position
        }

        override func draw(_ dirtyRect: NSRect) {
            guard let content, bounds.width > 0 else { return }
            let row = content.row
            let color = row.unread ? Self.ink : Self.read
            let compare = row.searchMatch?.showsLatest(in: row) == true
            let step = compare ? InboxLayout.comparisonHeight / 2 : 0
            let center = bounds.midY - step
            let baseline = (center + 4.5).rounded()
            func text(_ value: String, _ x: CGFloat, _ width: CGFloat, _ font: NSFont,
                      _ color: NSColor, _ paragraph: NSParagraphStyle? = nil) {
                guard width > 0, !value.isEmpty else { return }
                let rect = NSRect(x: x, y: baseline - font.ascender, width: width, height: ceil(font.ascender - font.descender + 1))
                (value as NSString).draw(in: rect, withAttributes: [
                    .font: font, .foregroundColor: color, .paragraphStyle: paragraph ?? Self.left
                ])
            }

            text(content.time, ClockColumn.inset, content.clock.width, ClockColumn.timeFont, Self.muted, Self.right)
            if row.unread && !content.showCheckbox {
                Self.focus.setFill()
                NSBezierPath(ovalIn: NSRect(x: content.clock.checkbox + 10, y: center - 3, width: 6, height: 6)).fill()
            }
            let senderFont = row.unread ? Self.strong : Self.subject
            let senderX = content.clock.sender
            var senderWidth = content.senderWidth
            if row.count > 1 {
                let count = String(row.count)
                let size = ceil((count as NSString).size(withAttributes: [.font: Self.countFont]).width)
                senderWidth -= size + 5
                let occupied = min(senderWidth, ceil((row.sender as NSString).size(withAttributes: [.font: senderFont]).width))
                text(count, senderX + occupied + 5, size, Self.countFont, Self.secondary)
            }
            text(row.sender, senderX, senderWidth, senderFont, color)

            // Give the mailbox a fixed column beside the sender. Hover actions
            // stay at the same edge in both a single mailbox and All accounts.
            let nameEnd = senderX + content.senderWidth
            if let account = content.account, content.accountWidth > 0 {
                text(account, nameEnd + 8, content.accountWidth - 8, Self.accountFont,
                     content.graphAccount ? Self.work : Self.personal, Self.address)
            }
            var start = nameEnd + content.accountWidth + InboxColumns.gap
            let slot: CGFloat = 21
            let marksEnd = bounds.maxX
            if !content.showTools {
                func accessory(_ image: NSImage?, offset: CGFloat) {
                    guard let image else { return }
                    let rect = NSRect(x: (marksEnd - offset - image.size.width * 0.5).rounded(),
                                      y: center - image.size.height * 0.5,
                                      width: image.size.width, height: image.size.height)
                    image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                }
                if row.starred { accessory(Self.star, offset: slot * 0.5) }
                if row.hasAttachments { accessory(Self.attachment, offset: slot * 1.5) }
            }

            let icons = row.hasAttachments ? slot * 2 : (row.starred ? slot : 0)
            let right = marksEnd - (content.showTools ? InboxColumns.toolsWidth : icons) - 6
            if row.hasDraft == true {
                let label = "Draft"
                let width = ceil((label as NSString).size(withAttributes: [.font: Self.draft]).width)
                text(label, start, min(width, right - start), Self.draft, Self.read)
                start += width + 7
            }
            let available = right - start
            let subject = row.subject.isEmpty ? "(No subject)" : row.subject
            let subjectFont = row.unread ? Self.medium : Self.subject
            let searching = row.searchMatch?.hasContext == true
            let subjectRoom = searching && !compare ? min(available, max(72, available * 0.38)) : available
            text(subject, start, subjectRoom, subjectFont, color)
            if compare {
                // The two prices must not compete with the subject or hover actions.
                // Keep their left edge stable when the mouse crosses the row.
                let column = nameEnd + content.accountWidth + InboxColumns.gap
                let x = marksEnd - column >= 570 ? column : senderX
                let width = marksEnd - x - 6
                guard width > 0 else { return }
                let label = "Latest  ·  "
                let labelWidth = ceil((label as NSString).size(withAttributes: [.font: Self.previewFont]).width)
                let style: [NSAttributedString.Key: Any] = [
                    .font: Self.previewFont, .foregroundColor: Self.read, .paragraphStyle: Self.left
                ]
                let y = baseline + step - Self.previewFont.ascender
                let height = ceil(Self.previewFont.ascender - Self.previewFont.descender)
                (label as NSString).draw(in: NSRect(x: x, y: y, width: min(labelWidth, width), height: height),
                                         withAttributes: style)
                if width > labelWidth {
                    let latest = InboxPreview.fit(row.preview, font: Self.previewFont, width: width - labelWidth)
                    (latest as NSString).draw(in: NSRect(x: x + labelWidth, y: y, width: width - labelWidth, height: height),
                                              withAttributes: [.font: Self.previewFont, .foregroundColor: Self.ink,
                                                               .paragraphStyle: Self.left])
                }
                drawPreview(row, x: x, width: width, baseline: baseline + 2 * step)
            } else if (searching || !row.preview.isEmpty) && available > 0 {
                let offset = min(subjectRoom, ceil((subject as NSString).size(withAttributes: [.font: subjectFont]).width)) + 8
                if available - offset >= 18 {
                    drawPreview(row, x: start + offset, width: available - offset, baseline: baseline)
                }
            }
        }
    }
}
#endif
