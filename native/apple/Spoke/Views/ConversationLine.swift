#if os(macOS)
import CoreText
import SwiftUI

/// Fit the excerpt at a natural break. Tail clipping can make an amount
/// like “400 copies” appear to be “40…” in a narrow reading pane.
enum InboxPreview {
    // An ellipsis or a stray initial beside the subject looks like part of the subject.
    static let minimumInlineWidth: CGFloat = 82

    static func fit(_ value: String, font: NSFont, width: CGFloat, inline: Bool = false) -> String {
        guard !value.isEmpty, width > 0 else { return "" }
        let style: [NSAttributedString.Key: Any] = [.font: font]
        let text = NSAttributedString(string: value, attributes: style)
        if text.size().width <= width { return value }
        let available = width - ("…" as NSString).size(withAttributes: style).width
        guard available > 0 else { return inline ? "" : "…" }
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
        // A word break can strand a short prefix ("Your…") even in a wide slot.
        if inline && prefix.utf8.count < 9 { return "" }
        return prefix + "…"
    }
}

/// Identical margins keep the original in place when Reply opens.
enum ConversationPage {
    static let textWidth: CGFloat = 648
    static let inset: CGFloat = 24
    static let margin: CGFloat = 20
    static let width = textWidth + 2 * inset
    static let top: CGFloat = 24
    static let subjectSize: CGFloat = 23
}

/// The list clock sits at the trailing edge. All offsets except the outer
/// insets are relative to the row button, including its hover controls.
struct InboxListColumns: Equatable {
    let clock: ConversationLine.ClockColumn
    let leading, trailing, senderWidth, accountWidth: CGFloat
    static let checkboxWidth: CGFloat = 26
    static let toolWidth: CGFloat = 29
    // Use the same width on selected and hovered rows. Moving the pointer
    // over a button must never change the action under it.
    static func filingWidth(in width: CGFloat) -> CGFloat { width >= 720 ? 94 : toolWidth }
    static let iconSlot: CGFloat = 19

    init(width: CGFloat, locale: Locale, accountCount: Int) {
        clock = .init(locale: locale)
        leading = min(12, max(4, floor(width * 0.01)))
        trailing = leading + 12
        let mailbox: CGFloat = width >= 720 ? 42 : 24
        accountWidth = accountCount < 2 ? 0 : mailbox + 7 * CGFloat(max(0, String(accountCount).count - 2))
        senderWidth = min(196, max(112, floor(width * 0.18)))
    }

    var sender: CGFloat { Self.checkboxWidth }
    var subject: CGFloat { sender + senderWidth + 14 + accountWidth }
    func time(in width: CGFloat) -> CGFloat { width - clock.width }

    func textEnd(in width: CGFloat, starred: Bool, attachment: Bool, tools: Bool, queuedReply: Bool = false) -> CGFloat {
        if tools { return hoverActions(in: width).lowerBound - 8 }
        return time(in: width) - 12 - (starred ? Self.iconSlot : 0) - (attachment ? Self.iconSlot : 0)
            - (queuedReply ? Self.iconSlot : 0)
    }

    func hoverActions(in width: CGFloat) -> Range<CGFloat> {
        let edge = max(0, width)
        return max(0, edge - Self.toolWidth * 3 - Self.filingWidth(in: width))..<edge
    }

    func fitsActions(in width: CGFloat) -> Bool {
        // Keep the sender and at least a short subject when space is tight.
        hoverActions(in: width).lowerBound - 8 >= subject + 72
    }
}

/// One AppKit button per visible conversation. It owns keyboard focus and
/// accessibility, and its text columns share a single baseline.
@MainActor
struct ConversationLine {
    /// Reserve space for the day period on either side of the digits.
    struct ClockColumn: Equatable {
        fileprivate static let timeFont = NSFont.monospacedDigitSystemFont(ofSize: 12, weight: .regular)
        let format: Date.FormatStyle
        let width: CGFloat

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
        }
    }

    struct Content: Equatable {
        let row: MailRow
        let columns: InboxListColumns
        let time: String
        let account: String?
        var showTools, showCheckbox: Bool
        var showFiling = false
        var graphAccount = false
        var due = false
        var queuedReply = false
    }

    let content: Content
    let title, status, help: String
    let selected, marked: Bool
    var open: () -> Void
    var mark: () -> Void
    var run: (SwipeCommand) -> Void
    var offersMoveToInbox = false
    var filingEnabled = true

    var filingCommand: SwipeCommand? {
        content.row.isInInbox ? .archive : (offersMoveToInbox ? .moveToInbox : nil)
    }

    final class RowButton: NSButton {
        let line = Line(frame: .zero)
        private var entry: ConversationLine?
        private var actionVersion = 0
        private var pressedRow: MailKey?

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

        override func mouseDown(with event: NSEvent) {
            pressedRow = entry?.content.row.id
            defer { pressedRow = nil }
            super.mouseDown(with: event)
        }

        @objc private func activate() {
            // A sync can recycle this button during AppKit's tracking loop.
            guard pressedRow == nil || pressedRow == entry?.content.row.id else { return }
            entry?.open()
        }

        override func menu(for event: NSEvent) -> NSMenu? { superview?.menu(for: event) }

        func invalidateActions() {
            actionVersion &+= 1
            entry = nil
            line.content = nil
            toolTip = nil
            setAccessibilityCustomActions([])
            setAccessibilityLabel(nil)
            setAccessibilityValueDescription(nil)
            setAccessibilityIdentifier(nil)
            setAccessibilitySelected(false)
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
                  previous?.content.row.unread != row.unread || previous?.content.row.starred != row.starred ||
                  previous?.filingCommand != next.filingCommand || previous?.filingEnabled != next.filingEnabled else { return }
            actionVersion &+= 1
            let version = actionVersion
            func action(_ name: String, _ perform: @escaping (ConversationLine) -> Void) -> NSAccessibilityCustomAction {
                return NSAccessibilityCustomAction(name: name) { [weak self] in
                    guard let self, self.isEnabled, self.actionVersion == version, let entry = self.entry else { return false }
                    perform(entry)
                    return true
                }
            }
            var actions = [action(next.marked ? "Deselect" : "Select") { $0.mark() }]
            if let command = next.filingCommand, next.filingEnabled {
                actions.append(action(command.title) { $0.run(command) })
            }
            actions += [
                action(row.unread ? "Mark read" : "Mark unread") { $0.run(.read) },
                action(row.starred ? "Remove star" : "Star") { $0.run(.star) },
                action("Snooze") { $0.run(.snooze) }
            ]
            setAccessibilityCustomActions(actions)
        }
    }

    final class Line: NSView {
        // A pointer transition does not change the row's accessibility state
        // or require reformatting its dates and account information.
        func showControls(tools: Bool, checkbox: Bool) {
            guard var content else { return }
            content.showTools = tools
            content.showCheckbox = checkbox
            self.content = content
        }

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
        private static let accountFont = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .medium)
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
        private static let queued = symbol("clock", secondary)
        private static let attachment = symbol("paperclip", secondary)
        private static let star = symbol("star.fill", NSColor(MailColor.flag))
        private static let left = paragraph(.left)
        private static let right = paragraph(.right)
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

        // Quartz image masks use zero for fully visible ink. Share one strip
        // across rows so the fade needs no background color or offscreen layer.
        private static let hoverMask: CGImage? = {
            let width = 2048, fade = 18
            var samples = Data(repeating: 0, count: width - fade)
            for i in 1...fade { samples.append(UInt8(255 * i / fade)) }
            guard let provider = CGDataProvider(data: samples as CFData) else { return nil }
            return CGImage(maskWidth: width, height: 1, bitsPerComponent: 8, bitsPerPixel: 8,
                           bytesPerRow: width, provider: provider, decode: nil, shouldInterpolate: true)
        }()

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
                    let value = InboxPreview.fit(row.preview, font: Self.previewFont, width: width, inline: true)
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
            Self.secondary.setFill()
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
                      _ color: NSColor, _ paragraph: NSParagraphStyle? = nil, at y: CGFloat? = nil) {
                guard width > 0, !value.isEmpty else { return }
                let rect = NSRect(x: x, y: (y ?? baseline) - font.ascender, width: width,
                                  height: ceil(font.ascender - font.descender + 1))
                (value as NSString).draw(in: rect, withAttributes: [
                    .font: font, .foregroundColor: color, .paragraphStyle: paragraph ?? Self.left
                ])
            }

            let columns = content.columns
            if row.unread && !content.showCheckbox {
                let x = (columns.sender - 6) / 2
                NSColor(MailColor.unread).setFill()
                NSBezierPath(ovalIn: NSRect(x: x, y: center - 3, width: 6, height: 6)).fill()
            }
            let senderFont = row.unread ? Self.strong : Self.medium
            let senderX = columns.sender
            var senderWidth = columns.senderWidth + columns.accountWidth
            if let account = content.account, columns.accountWidth > 0 {
                let size = ceil((account as NSString).size(withAttributes: [.font: Self.accountFont]).width)
                let labelWidth = min(size, senderWidth * 0.42)
                senderWidth -= labelWidth + 7
                text(account, senderX + senderWidth + 7, labelWidth, Self.accountFont,
                     content.graphAccount ? Self.work : Self.personal, Self.right)
            }
            if row.count > 1 {
                let count = String(row.count)
                let size = ceil((count as NSString).size(withAttributes: [.font: Self.countFont]).width)
                senderWidth -= size + 5
                let occupied = min(senderWidth, ceil((row.listName as NSString).size(withAttributes: [.font: senderFont]).width))
                text(count, senderX + occupied + 5, size, Self.countFont, Self.secondary)
            }
            text(row.listName, senderX, senderWidth, senderFont, color)

            var start = columns.subject
            let searching = row.searchMatch?.hasContext == true
            // Inline matches trim their leading context to fit. Give them a
            // stable width so the matched word never moves on pointer entry.
            let reserve = searching && !compare && columns.fitsActions(in: bounds.width)
            let restingWidth = bounds.width - (content.showFiling ? InboxListColumns.filingWidth(in: bounds.width) : 0)
            let right = columns.textEnd(in: reserve ? bounds.width : restingWidth, starred: row.starred,
                                        attachment: row.hasAttachments, tools: reserve, queuedReply: content.queuedReply)
            if !content.showTools {
                let time = columns.time(in: restingWidth)
                text(content.time, time, columns.clock.width, ClockColumn.timeFont,
                     content.due ? Self.ink : Self.muted, Self.right)
                var edge = time - 6
                func accessory(_ image: NSImage?) {
                    guard let image else { return }
                    let slot = InboxListColumns.iconSlot
                    let rect = NSRect(x: (edge - (slot + image.size.width) / 2).rounded(),
                                      y: center - image.size.height * 0.5,
                                      width: image.size.width, height: image.size.height)
                    image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
                    edge -= slot
                }
                if row.starred { accessory(Self.star) }
                if row.hasAttachments { accessory(Self.attachment) }
                if content.queuedReply { accessory(Self.queued) }
            }
            // Fit at the resting width even when the actions cover the tail.
            // Only the first line shares vertical space with the buttons.
            let visibleEnd = content.showTools ? columns.textEnd(in: bounds.width, starred: row.starred,
                                                                 attachment: row.hasAttachments, tools: true) : right
            let hoverContext = visibleEnd < right ? NSGraphicsContext.current?.cgContext : nil
            if let context = hoverContext {
                context.saveGState()
                if let mask = Self.hoverMask {
                    let width = max(CGFloat(mask.width), bounds.width)
                    let rect = CGRect(x: visibleEnd - width, y: bounds.minY, width: width, height: bounds.height)
                    context.clip(to: rect, mask: mask)
                } else {
                    context.clip(to: CGRect(x: 0, y: bounds.minY, width: max(0, visibleEnd), height: bounds.height))
                }
            }
            func badge(_ label: String) {
                let width = ceil((label as NSString).size(withAttributes: [.font: Self.draft]).width)
                text(label, start, min(width, right - start), Self.draft, NSColor(MailColor.accent))
                start += width + 7
            }
            if row.related == true { badge("Related") }
            if row.hasDraft == true { badge("Draft") }
            let available = max(0, right - start)
            let subject = row.subject.isEmpty ? "(No subject)" : row.subject
            let subjectFont = row.unread ? Self.strong : Self.subject
            let subjectRoom = searching && !compare ? min(available, max(72, available * 0.38)) : available
            text(subject, start, subjectRoom, subjectFont, color)
            if !compare && (searching || !row.preview.isEmpty) && available > 0 {
                let offset = min(subjectRoom, ceil((subject as NSString).size(withAttributes: [.font: subjectFont]).width)) + 12
                if available - offset >= (searching ? 18 : InboxPreview.minimumInlineWidth) {
                    drawPreview(row, x: start + offset, width: available - offset, baseline: baseline)
                }
            }
            hoverContext?.restoreGState()
            if compare {
                // The two prices must not compete with the subject or hover actions.
                // Keep their left edge stable when the mouse crosses the row.
                let x = bounds.width - columns.subject >= 570 ? columns.subject : senderX
                let width = bounds.width - x - 6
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
            }
        }
    }
}
#endif
