import SwiftUI

enum ComposerStyle {
    static let accent = MailColor.focus
    static let accentFill = adaptive(light: (0.16, 0.16, 0.15), dark: (0.30, 0.29, 0.28))
    static let surface = MailColor.paper
    static let quietSurface = MailColor.field

    #if os(macOS)
    /// Every icon gets a target of this size. Glyphs differ in width, so equal gaps alone look uneven.
    static let target: CGFloat = 28
    /// A borderless menu is only as wide as its label, so its hover background reaches past it.
    static let menuOutset: CGFloat = 6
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
    static let menuOutset: CGFloat = 0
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

/// Keep the primary action legible when the system dims an inactive sheet.
struct DeliveryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var scheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            #if os(macOS)
            .font(.system(size: 13, weight: .medium))
            .padding(.horizontal, 13)
            .frame(minHeight: 31)
            #else
            .font(.body.weight(.semibold))
            .labelStyle(.titleAndIcon)
            .lineLimit(1)
            .padding(.horizontal, 15)
            .frame(minHeight: 44)
            #endif
            .foregroundStyle(scheme == .dark ? Color.black : .white)
            .modifier(DeliveryFill())
            .opacity(isEnabled ? (configuration.isPressed ? 0.75 : 1) : 0.48)
            .fixedSize()
    }
}

private struct DeliveryFill: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.colorScheme) private var scheme
    #if os(macOS)
    @State private var isHovering = false
    #endif

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 8, style: .continuous)
        let fill = scheme == .dark ? Color(white: 0.90) : ComposerStyle.accentFill
        #if os(macOS)
        content
            .background {
                shape.fill(fill).overlay {
                    shape.fill(scheme == .dark ? Color.black : .white)
                        .opacity(isEnabled && isHovering ? 0.1 : 0)
                }
            }
            .onHover { isHovering = $0 }
        #else
        content
            .background(fill, in: shape)
            .contentShape(.hoverEffect, shape)
            .hoverEffect(.highlight, isEnabled: isEnabled)
        #endif
    }
}

#if os(iOS)
/// The menu stays available while writing. Only actions that can submit mail
/// depend on the draft being ready.
struct MobileSendButton<Options: View>: View {
    let title: String
    let hint: String
    let ready: Bool
    let send: () -> Void
    @ViewBuilder let options: () -> Options
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let ink: Color = scheme == .dark ? .black : .white
        HStack(spacing: 0) {
            Button(action: send) {
                Text(title)
                    .font(.body.weight(.semibold))
                    .padding(.horizontal, 16)
                    .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
                    .contentShape(Rectangle())
                    .foregroundStyle(ink.opacity(ready ? 1 : 0.55))
            }
            .buttonStyle(.plain)
            .disabled(!ready)
            .accessibilityHint(hint)
            .accessibilityIdentifier("compose.send")
            Rectangle().fill(ink.opacity(0.28)).frame(width: 1, height: 20)
                .accessibilityHidden(true)
            Menu(content: options) {
                Image(systemName: "chevron.down")
                    .font(.callout.weight(.semibold))
                    .frame(minWidth: ComposerStyle.target, minHeight: ComposerStyle.target)
                    .foregroundStyle(ink)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .accessibilityLabel("More send options")
            .accessibilityIdentifier("compose.sendOptions")
            .accessibilityShowsLargeContentViewer { Label("More send options", systemImage: "chevron.down") }
        }
        .modifier(DeliveryFill())
        .fixedSize()
    }
}
#endif

/// The quiet controls around the message. On a Mac they answer the pointer like the inbox toolbar.
struct ComposerToolStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        #if os(macOS)
        QuietButton().makeBody(configuration: configuration).opacity(isEnabled ? 1 : 0.48)
        #else
        configuration.label
            .pointerHighlight()
            .opacity(isEnabled ? (configuration.isPressed ? 0.6 : 1) : 0.48)
        #endif
    }
}

/// A choice that fills the width of a sheet. Its highlight is wider than the text, which keeps
/// the left edge of the sheet.
struct ComposerRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .padding(.horizontal, 8)
            .contentShape(Rectangle())
            .pointerHighlight(isPressed: configuration.isPressed)
            .padding(.horizontal, -8)
            #if os(iOS)
            .opacity(configuration.isPressed ? 0.6 : 1)
            #endif
    }
}

/// Pointer feedback for quiet controls and for menus, which have no style for it. It never changes
/// the layout. Touch without a pointer shows nothing.
private struct PointerHighlight: ViewModifier {
    let isPressed: Bool
    let outset: CGFloat
    @Environment(\.isEnabled) private var isEnabled
    #if os(macOS)
    @State private var isHovering = false
    #endif

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: 6, style: .continuous)
        #if os(macOS)
        content
            .background {
                shape.fill(Color.primary.opacity(isPressed ? 0.12 : 0.06))
                    .frame(minHeight: ComposerStyle.target)
                    .padding(.horizontal, -outset)
                    .opacity(isEnabled && (isHovering || isPressed) ? 1 : 0)
                    .allowsHitTesting(false)
            }
            .onHover { isHovering = $0 }
        #else
        content
            .contentShape(.hoverEffect, shape)
            .hoverEffect(.highlight, isEnabled: isEnabled)
        #endif
    }
}

extension View {
    func pointerHighlight(isPressed: Bool = false, outset: CGFloat = 0) -> some View {
        modifier(PointerHighlight(isPressed: isPressed, outset: outset))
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
    case send, sendAndDone, sendSeparately, sendLater, remind, delivery, attach, snippets, cc, bcc, suggest, acceptSuggestion, close

    var id: Self { self }

    var title: String {
        switch self {
        case .send: return "Send"
        case .sendAndDone: return "Send & Done"
        case .sendSeparately: return "Send separately"
        case .sendLater: return "Send later"
        case .remind: return "Remind me"
        case .delivery: return "Delivery options"
        case .attach: return "Attach files"
        case .snippets: return "Insert snippet"
        case .cc: return "Add Cc"
        case .bcc: return "Add Bcc"
        case .suggest: return "Suggest a draft"
        case .acceptSuggestion: return "Use suggested text"
        case .close: return "Close and keep draft"
        }
    }

    var key: KeyEquivalent {
        switch self {
        case .send, .sendAndDone, .sendSeparately: return .return
        // Far from Return, so that taking a suggestion is never one key away from sending.
        case .acceptSuggestion: return "u"
        case .sendLater: return "s"
        case .remind: return "r"
        case .delivery: return "o"
        case .attach: return "a"
        case .snippets: return "k"
        case .cc: return "c"
        case .bcc: return "b"
        case .suggest: return "j"
        case .close: return .escape
        }
    }

    var modifiers: EventModifiers {
        switch self {
        case .send: return .command
        case .sendAndDone: return [.command, .shift]
        case .attach, .cc, .bcc: return [.command, .shift]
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

/// Where the text of a message starts and ends in the composer. The address fields share it, so
/// that everything the user reads has one left edge and lines of a comfortable length.
struct ComposerColumn: Equatable {
    static let margin: CGFloat = 16
    static let labelGap: CGFloat = 8
    /// About 85 characters at the size of the Mac editor.
    static let measure: CGFloat = 620
    /// With less than this beside the labels, the message uses the full width instead.
    static let minimum: CGFloat = 360

    let leading: CGFloat
    let trailing: CGFloat

    init(width: CGFloat, labelWidth: CGFloat, stacksLabels: Bool = false) {
        let indent = Self.margin + labelWidth + Self.labelGap
        guard !stacksLabels, width - indent - Self.margin >= Self.minimum else {
            leading = Self.margin
            trailing = Self.margin
            return
        }
        leading = indent
        trailing = max(Self.margin, width - indent - Self.measure)
    }
}

/// A reply can show its envelope in fewer lines at large text sizes. Keep
/// the full form for aliases, copies, unfinished input and new messages.
struct ReplyAddressSummary: Equatable {
    let fromLabel, sender, recipient: String

    init?(_ draft: ComposeDraft, identity: ComposerIdentity?) {
        guard let identity, identity.accountId == draft.accountId, identity.mailbox == nil,
              draft.threadId != nil, !draft.subject.allSatisfy(\.isWhitespace),
              draft.cc.isEmpty, draft.bcc.isEmpty else { return nil }
        let addresses = RecipientFieldState(draft.to).recipients
        guard addresses.count == 1, let only = addresses.first, only.isValid,
              only.address == draft.to, Recipient(identity.address).isValid else { return nil }
        fromLabel = identity.label.isEmpty || identity.label.caseInsensitiveCompare(identity.address) == .orderedSame
            ? "From" : "From " + identity.label
        sender = identity.address
        recipient = only.address
    }
}

/// How many people a draft is addressed to, read the same way as the check before sending.
struct ComposerAudience: Equatable {
    /// Someone in two fields gets one message and counts once.
    let recipients: Int
    let blindCopies: Int
    let visibleCopy: Bool
    let singleAddress: String?
    private let showsAddress: Bool
    let incomplete: Int

    init(_ draft: ComposeDraft) {
        let visible = [draft.to, draft.cc].flatMap { RecipientFieldState($0).recipients }
        let blind = RecipientFieldState(draft.bcc).recipients
        let all = visible + blind
        let publicAddresses = Set(visible.filter(\.isValid).map { $0.address.lowercased() })
        let bcc = Set(blind.filter(\.isValid).map { $0.address.lowercased() })
        recipients = publicAddresses.union(bcc).count
        blindCopies = bcc.subtracting(publicAddresses).count
        visibleCopy = !bcc.isDisjoint(with: publicAddresses)
        incomplete = all.filter { !$0.isValid }.count
        // Do not surface an address from a collapsed Bcc field in the footer.
        singleAddress = recipients == 1 && incomplete == 0 && draft.bcc.isEmpty && draft.cc.isEmpty
            ? all.first?.address : nil
        showsAddress = all.count == 1 && all.first?.displayName == singleAddress
    }

    var text: String {
        if blindCopies > 0, blindCopies == recipients {
            return recipients == 1 ? "1 Bcc recipient" : "\(recipients) Bcc recipients"
        }
        let count = recipients == 1 ? "1 recipient" : recipients == 0 ? "no recipients" : "\(recipients) recipients"
        return blindCopies == 0 ? count : "\(count) · \(blindCopies) Bcc"
    }

    // Never push a warning or an enabled delivery option off the trailing
    // edge behind a list of recipients. Never show a Bcc address here.
    func compactStatus(request: String?, addsFooter: Bool = false) -> String {
        let status: String
        if let request {
            status = problem != nil ? "Check addresses · " + request : request
        } else {
            status = problem ?? text
        }
        return addsFooter ? status + " · Spoke footer" : status
    }

    /// The Mac keeps the recipient field on screen. Repeat the address only
    /// if the field is showing a display name instead.
    var summary: String {
        if let singleAddress { return showsAddress ? "" : "To \(singleAddress)" }
        return recipients == 0 ? "No recipients" : text
    }

    var problem: String? {
        switch incomplete {
        case 0: return visibleCopy ? "A Bcc address is visible in To or Cc" : nil
        case 1: return "1 incomplete address"
        default: return "\(incomplete) incomplete addresses"
        }
    }
}

/// Why a message cannot go out yet, although the draft itself is complete. While other text is on
/// screen, Send could be taken to mean that text.
enum ComposerSendHold: Equatable {
    case generating, reviewing, requesting, incomplete, senderUnavailable

    init?(_ phase: SuggestionSession.Phase, isShown: Bool, hasText: Bool) {
        switch phase {
        case .streaming: self = .generating
        case .ready, .stopped, .recovery:
            guard isShown else { return nil }
            self = .reviewing
        case .failed:
            guard isShown, hasText else { return nil }
            self = .incomplete
        case .idle: return nil
        }
    }

    init?(_ step: EndpointWriter.Step) {
        switch step {
        case .task: return nil
        case .preparing, .preview: self = .requesting
        case .requesting: self = .generating
        case .review, .checking: self = .reviewing
        }
    }

    init?(_ step: PairedWriter.Step) {
        switch step {
        case .task: return nil
        case .preparing, .preview: self = .requesting
        case .sending: self = .generating
        case .review, .adding: self = .reviewing
        }
    }

    var text: String {
        switch self {
        case .senderUnavailable: return "Copy this draft to the primary address to send it."
        case .generating: return "Can’t send while a suggestion is being written. Wait for it or stop it."
        case .reviewing: return "Use or close the suggestion before you send."
        case .requesting: return "Finish or close the writing request before you send."
        case .incomplete: return "Close the incomplete suggestion before you send."
        }
    }
}

/// What wrote a suggestion and where it ran. Says no more than the app knows.
struct WritingSource: Equatable {
    let name: String
    let place: String?
    let symbol: String

    /// Both built-in tools run on this device. Any other host only gives a destination.
    init?(_ assistance: ComposerAssistance) {
        if assistance.tools.contains(assistance.tool) {
            name = assistance.tool.rawValue
            switch assistance.tool {
            case .templates: (place, symbol) = ("On device", "internaldrive")
            case .device: (place, symbol) = ("On this device", "cpu")
            }
        } else if case .allowed(let destination, _) = assistance.access {
            (name, place, symbol) = (destination, nil, "text.bubble")
        } else {
            return nil
        }
    }

    init(_ route: Endpoint.Route) {
        name = [route.target.provider.title, route.target.model].filter { !$0.isEmpty }.joined(separator: " ")
        (place, symbol) = route.loopback
            ? ("Local server, may use the cloud", "server.rack") : ("Cloud or remote server", "cloud")
    }

    init(_ plan: Endpoint.PlanChoice) {
        (name, place, symbol) = ("ChatGPT · \(plan.model)", "OpenAI", "cloud")
    }

    /// The computer does not say which model wrote its answer.
    init(_ computer: Pairing.Device) {
        (name, place, symbol) = (computer.title, "Paired Mac, model not reported", "laptopcomputer")
    }

    var text: String { [name, place].compactMap { $0 }.joined(separator: " · ") }
}

/// Stays above a suggestion while it scrolls.
struct WritingSourceLine: View {
    let source: WritingSource

    var body: some View {
        Label {
            Text(verbatim: source.text).lineLimit(2).truncationMode(.middle)
        } icon: {
            Image(systemName: source.symbol)
        }
        .font(ComposerStyle.detail)
        .foregroundStyle(MailColor.secondary)
        .help(source.text)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Written with \(source.text)")
    }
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

/// On phones the review and the editable draft share the height above the keyboard.
/// When the keyboard leaves very little space the review gets the full height.
enum PhoneReviewSpace {
    static func editorHeight(_ available: CGFloat) -> CGFloat {
        max(0, min(available - 350, (available * 0.31).rounded(.down)))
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

#if os(macOS)
/// Keeps the first view above the second, at its full height unless that leaves too little room to
/// write. The first view must be able to scroll what no longer fits.
struct PinnedHeaderLayout: Layout {
    var inline = false

    static func headerHeight(ideal: CGFloat, available: CGFloat, inline: Bool = false) -> CGFloat {
        // An inline reply needs room for the four address rows and the subject.
        // Share the space once even a short reply would otherwise disappear.
        let messageMinimum: CGFloat = inline ? 100 : 240
        return min(ideal, max(available / 2, available - messageMinimum))
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard subviews.count == 2 else { return }
        let ideal = subviews[0].sizeThatFits(ProposedViewSize(width: bounds.width, height: nil)).height
        let height = Self.headerHeight(ideal: ideal, available: bounds.height, inline: inline)
        subviews[0].place(at: bounds.origin, proposal: ProposedViewSize(width: bounds.width, height: height))
        subviews[1].place(
            at: CGPoint(x: bounds.minX, y: bounds.minY + height),
            proposal: ProposedViewSize(width: bounds.width, height: max(0, bounds.height - height)))
    }
}
#endif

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

    // Align the field label with the first address, even when the account
    // name wraps or a recipient editor grows to another line.
    func explicitAlignment(of guide: VerticalAlignment, in bounds: CGRect, proposal: ProposedViewSize,
                           subviews: Subviews, cache: inout ()) -> CGFloat? {
        guard guide == .firstTextBaseline, let first = subviews.first,
              let frame = frames(for: subviews, width: bounds.width).first else { return nil }
        return frame.minY + first.dimensions(in: ProposedViewSize(frame.size))[guide]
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
