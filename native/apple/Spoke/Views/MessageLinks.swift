import SwiftUI
import UniformTypeIdentifiers

/// Addresses stay out of logs, assertion output and dumps.
protocol RedactedLink: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {}
extension RedactedLink {
    var description: String { "\(Self.self)(<redacted>)" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: []) }
}
extension MessageLink: RedactedLink {}
extension FormattedLink: RedactedLink {}

/// A web address that matches the message text and that Foundation reads the same way.
struct LinkDestination: Equatable, Identifiable, Sendable, RedactedLink {
    let start: Int
    let occurrences: [Int]
    let host: String
    let address: String
    let url: URL
    private(set) var formattedSlot: Int?
    var id: Int { start }

    init?(_ link: MessageLink, in body: NSString) {
        guard link.start >= 0, link.length == link.url.utf16.count, link.start <= body.length - link.length,
              // String equality would accept canonically equivalent characters.
              body.substring(with: NSRange(location: link.start, length: link.length)).utf16.elementsEqual(link.url.utf16)
        else { return nil }
        self.init(address: link.url, host: link.host, start: link.start, occurrences: [link.start] + (link.repeats ?? []))
    }

    private init?(address: String, host: String, start: Int, occurrences: [Int]) {
        guard address.utf8.count <= 2048, address.hasPrefix("https://"),
              address.utf8.allSatisfy({ (0x21 ... 0x7E).contains($0) && $0 != UInt8(ascii: "\\") }),
              Self.isPublicName(host),
              // Rules out credentials and ports before any URL parser sees the address.
              address.dropFirst(8).prefix(while: { !"/?#".contains($0) }).lowercased() == host,
              let url = URL(string: address, encodingInvalidCharacters: false), url.absoluteString == address,
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == "https", parts.encodedHost?.lowercased() == host,
              parts.user == nil, parts.password == nil, parts.port == nil
        else { return nil }
        self.start = start
        self.occurrences = occurrences
        self.host = host
        self.address = address
        self.url = url
    }

    /// The whole address, with the checked host standing out.
    var emphasized: AttributedString {
        var host = AttributedString(address.dropFirst(8).prefix(self.host.count))
        host.inlinePresentationIntent = .stronglyEmphasized
        host.foregroundColor = MailColor.ink
        return AttributedString("https://") + host + AttributedString(address.dropFirst(8 + self.host.count))
    }

    private static func isPublicName(_ host: String) -> Bool {
        let labels = host.utf8.split(separator: UInt8(ascii: "."), omittingEmptySubsequences: false)
        let letters = UInt8(ascii: "a") ... UInt8(ascii: "z")
        let digits = UInt8(ascii: "0") ... UInt8(ascii: "9")
        let hyphen = UInt8(ascii: "-")
        guard host.utf8.count <= 253, labels.count > 1, let top = labels.last, top.count > 1,
              let first = top.first, letters.contains(first) else { return false }
        return labels.allSatisfy { label in
            (1 ... 63).contains(label.count) && label.first != hyphen && label.last != hyphen
                && label.allSatisfy { letters.contains($0) || digits.contains($0) || $0 == hyphen }
        }
    }

    /// An exact match alone can mark a shorter address inside a longer one.
    /// Check the edges of Rust's range without discovering any new links.
    private static func whole(_ range: NSRange, in body: NSString) -> Bool {
        func character(_ index: Int) -> Unicode.Scalar? {
            index >= 0 && index < body.length ? Unicode.Scalar(body.character(at: index)) : nil
        }
        let opener = character(range.location - 1)
        if range.location != 0 {
            guard let opener, opener.properties.isWhitespace || "<\"(['".unicodeScalars.contains(opener) else { return false }
        }
        var index = NSMaxRange(range)
        if opener == "<" { return character(index) == ">" }
        var closer: Unicode.Scalar? = opener == "[" ? "]" : opener == "'" ? "'" : nil
        while index < body.length {
            guard let next = character(index) else { return false }
            if next.properties.isWhitespace || "<>\"".unicodeScalars.contains(next) { return true }
            if next == ".", character(index + 1) == "." { return false }
            if next == closer { closer = nil }
            else if !".,!?;:)".unicodeScalars.contains(next) { return false }
            index += 1
        }
        return true
    }

    static func all(in message: MailMessage) -> [LinkDestination] {
        let plain = textLinks(in: message)
        guard !message.isUnsent, !message.labels.contains("spoke:body-unavailable"),
              let html = message.readerHtml, !html.isEmpty, message.contentVersion?.isEmpty == false,
              let links = message.formattedLinks, (1 ... 32).contains(links.count),
              Set(links.map(\.slot)).count == links.count else { return plain }
        var result = plain
        var targets = Set<String>()
        for link in links {
            // Negative IDs can't collide with an offset in the plain version.
            // Only real text occurrences are used to construct native ranges.
            guard (0..<32).contains(link.slot), targets.insert(link.url).inserted,
                  html.contains("<a data-spoke-link=\"\(link.slot)\">"),
                  var checked = LinkDestination(address: link.url, host: link.host, start: -1 - link.slot, occurrences: [])
            else { continue }
            if let i = result.firstIndex(where: { $0.address == checked.address }) {
                result[i].formattedSlot = link.slot
            } else {
                checked.formattedSlot = link.slot
                result.append(checked)
            }
        }
        return result
    }

    /// The parser sends at most 32 distinct addresses in text order. Leave out any that don't check out.
    private static func textLinks(in message: MailMessage) -> [LinkDestination] {
        guard let links = message.webLinks, (1 ... 32).contains(links.count), message.folder != "drafts",
              !message.labels.contains("spoke:body-unavailable") else { return [] }
        let body = message.body as NSString
        var result = [LinkDestination]()
        var seen = Set<String>()
        var end = 0
        let hasRepeats = links.contains { $0.repeats?.isEmpty == false }
        var remaining = 32
        var ranges = [NSRange]()
        for link in links {
            let later = link.repeats ?? []
            guard later.count <= remaining else { return [] }
            remaining -= later.count
            guard link.start >= end, let destination = LinkDestination(link, in: body),
                  seen.insert(destination.address).inserted else {
                // With interleaved ranges an invalid entry could conceal an overlap.
                if hasRepeats { return [] }
                continue
            }
            var previous = -1
            for start in destination.occurrences {
                guard start > previous, start <= body.length - link.length else { return [] }
                let range = NSRange(location: start, length: link.length)
                guard whole(range, in: body) else { return [] }
                if start != link.start, !body.substring(with: range).utf16.elementsEqual(link.url.utf16) { return [] }
                ranges.append(range)
                previous = start
            }
            result.append(destination)
            end = link.start + link.length
        }
        if hasRepeats {
            ranges.sort { $0.location < $1.location }
            for (left, right) in zip(ranges, ranges.dropFirst()) where NSMaxRange(left) > right.location { return [] }
        }
        return result
    }
}

/// One review belongs to one exact version of a message.
struct LinkReview: Identifiable, RedactedLink {
    struct Source: Equatable, RedactedLink {
        let accountId, threadId, messageId, revision, body: String
        let contentVersion: String?

        init(_ message: MailMessage) {
            accountId = message.accountId
            threadId = message.threadId
            messageId = message.id
            revision = message.revision
            contentVersion = message.contentVersion
            body = message.body
        }
    }

    let id = UUID()
    let source: Source
    let destinations: [LinkDestination]
    private let originalPosition: String?

    init?(_ message: MailMessage) {
        self.init(rendering: message)
        guard !destinations.isEmpty else { return nil }
    }

    fileprivate init(rendering message: MailMessage) {
        source = Source(message)
        destinations = LinkDestination.all(in: message)
        originalPosition = nil
    }

    private init(source: Source, destination: LinkDestination, position: String?) {
        self.source = source
        destinations = [destination]
        originalPosition = position
    }

    /// A review of one address, for a link chosen in the text.
    func only(_ destination: LinkDestination) -> LinkReview? {
        guard destinations.contains(destination) else { return nil }
        return LinkReview(source: source, destination: destination, position: ordinal(destination))
    }

    /// Marks a link in the text. It says nothing about the address, and only this review understands it.
    func identifier(for destination: LinkDestination) -> String { identifier(at: destination.start) }

    // Each copy has its own mark. A press that ends on another copy is not a click.
    func identifier(at start: Int) -> String { "\(id.uuidString)/\(start)" }

    func destination(for identifier: String) -> LinkDestination? {
        destinations.first { entry in
            entry.occurrences.isEmpty ? self.identifier(for: entry) == identifier
                : entry.occurrences.contains { self.identifier(at: $0) == identifier }
        }
    }

    /// Check again when an action runs, against the conversation that is open now.
    func confirmed(_ destination: LinkDestination, in messages: [MailMessage], selection: MailKey?) -> LinkDestination? {
        guard selection == MailKey(accountId: source.accountId, threadId: source.threadId),
              destinations.contains(destination),
              let message = messages.first(where: { Source($0) == source }) else { return nil }
        return LinkDestination.all(in: message).first { $0 == destination }
    }

    func ordinal(_ link: LinkDestination) -> String? {
        guard let index = destinations.firstIndex(of: link) else { return nil }
        if destinations.count == 1 { return originalPosition }
        return "\(index + 1) of \(destinations.count)"
    }

    func spokenTarget(_ link: LinkDestination) -> String {
        ordinal(link).map { $0 + ", " + link.host } ?? link.host
    }

    static func label(for destinations: [LinkDestination]) -> String {
        destinations.count == 1 ? destinations[0].host : "Review \(destinations.count) links"
    }
}

/// The quiet action below a message body. It only opens the review.
struct MessageLinks: View {
    let record: MailMessage
    let destinations: [LinkDestination]
    @State private var review: LinkReview?

    var body: some View {
        Button { review = LinkReview(record) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 7) {
                Image(systemName: "link").imageScale(.small)
                    .foregroundStyle(MailColor.secondary).accessibilityHidden(true)
                Text(verbatim: LinkReview.label(for: destinations)).mailAddressLayout()
                    .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            }
            .font(.callout.weight(.medium)).foregroundStyle(MailColor.read)
            #if os(macOS)
            .padding(.horizontal, 7).padding(.vertical, 5)
            #endif
            .touchTarget()
        }
        #if os(macOS)
        .buttonStyle(QuietButton()).padding(.leading, -7)
        .help(destinations.count == 1 ? "Review this link before opening it" : "Review these links before opening one")
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityLabel(Text(verbatim: destinations.count == 1
            ? "Review link to " + destinations[0].host : LinkReview.label(for: destinations)))
        .accessibilityIdentifier("reviewLinks")
        .linkReview($review, for: record)
    }
}

/// Shows a review and closes it when the message changes or leaves the screen.
private struct LinkReviewPresenter: ViewModifier {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    @Binding var review: LinkReview?

    func body(content: Content) -> some View {
        content
            .sheet(item: $review) { shown in
                LinkReviewSheet(review: shown, confirm: { destination in
                    guard review?.id == shown.id else { return nil }
                    return shown.confirmed(destination, in: model.messages, selection: model.selection)
                }, close: {
                    if review?.id == shown.id { review = nil }
                })
            }
            .onChange(of: LinkReview.Source(record)) { review = nil }
            .onDisappear { review = nil }
    }
}
extension View {
    func linkReview(_ review: Binding<LinkReview?>, for record: MailMessage) -> some View {
        modifier(LinkReviewPresenter(record: record, review: review))
    }
}

private struct LinkReviewSheet: View {
    let review: LinkReview
    let confirm: (LinkDestination) -> LinkDestination?
    let close: () -> Void
    @Environment(\.openURL) private var openURL
    @FocusState private var closeFocused: Bool
    @State private var copied: Int?
    @State private var opening = false
    @State private var failed: Int?
    @State private var copyFailed: Int?
    #if os(iOS)
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var contentHeight: CGFloat = 0

    private var sheetSizes: Set<PresentationDetent> {
        if typeSize.isAccessibilitySize || review.destinations.count > 2 { return [.large] }
        // Size from the scroll content, which is independent of the visible
        // viewport. Leave room for Close, the drag indicator and divider.
        let preferred = contentHeight > 0 ? contentHeight + 72 : (short ? 310 : 520)
        return [.height(preferred), .large]
    }
    #endif

    private static let copyFailure = "Couldn’t copy the link. Try again."

    private static let failure = "Couldn’t open this link. Copy it and paste it into a browser."

    private var short: Bool {
        review.destinations.count == 1 && review.destinations[0].address.utf8.count <= 120
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Text(review.destinations.count == 1 ? "Review link" : "Review links")
                    .font(.headline)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                Button(action: close) {
                    Text("Close").fixedSize()
                        #if os(iOS)
                        .frame(minWidth: 44, minHeight: 44)
                        #endif
                }
                .keyboardShortcut(.cancelAction)
                .focused($closeFocused)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            #if os(iOS)
            .padding(.top, 8)
            #endif
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    Text("Opening a link can tell the sender you visited it.")
                        .font(.callout).foregroundStyle(MailColor.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    ForEach(review.destinations) { destination in
                        if destination.id != review.destinations.first?.id { Divider() }
                        row(destination)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
                #if os(iOS)
                .onGeometryChange(for: CGFloat.self) { content in
                    ceil(content.size.height)
                } action: { contentHeight = $0 }
                #endif
            }
        }
        .foregroundStyle(MailColor.ink)
        .background(MailColor.paper)
        // No action answers Return, and focus starts on Close.
        .defaultFocus($closeFocused, true)
        .task(id: copied) {
            guard copied != nil else { return }
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled { copied = nil }
        }
        #if os(macOS)
        .frame(minWidth: 380, idealWidth: 480, minHeight: short ? 250 : 300, idealHeight: short ? 270 : 420)
        #else
        .presentationDetents(sheetSizes)
        .presentationDragIndicator(.visible)
        #endif
    }

    private func row(_ destination: LinkDestination) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            if let ordinal = review.ordinal(destination) {
                Text(verbatim: "Link " + ordinal).font(.callout.weight(.medium).monospacedDigit())
                    .foregroundStyle(MailColor.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityHidden(true)
            }
            Text(verbatim: destination.host).font(.title3.weight(.semibold)).mailAddressLayout()
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityLabel(Text(verbatim: review.spokenTarget(destination)))
                .accessibilityAddTraits(.isHeader)
            Text(destination.emphasized).font(.callout.monospaced()).mailAddressLayout()
                .foregroundStyle(MailColor.read)
                .fixedSize(horizontal: false, vertical: true)
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 10) { actions(destination) }
                VStack(alignment: .leading, spacing: 8) { actions(destination) }
            }
            .buttonStyle(.bordered)
            #if os(iOS)
            .controlSize(.large).tint(MailColor.ink)
            #endif
            .padding(.top, 6)
            if failed == destination.id || copyFailed == destination.id {
                Text(copyFailed == destination.id ? Self.copyFailure : Self.failure).font(.callout).foregroundStyle(MailColor.focus)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func actions(_ destination: LinkDestination) -> some View {
        let done = copied == destination.id
        let target = review.spokenTarget(destination)
        Button { copy(destination) } label: {
            // Keep the width so Open link stays in place.
            Text("Copy link").opacity(done ? 0 : 1)
                .overlay { if done { Text("Copied").fixedSize() } }
        }
        .accessibilityLabel(Text(verbatim: (done ? "Copied, " : "Copy link, ") + target))
        Button("Open link") { open(destination) }
            .disabled(opening)
            .accessibilityLabel(Text(verbatim: "Open link, " + target))
    }

    private func copy(_ destination: LinkDestination) {
        guard let link = confirm(destination) else { return close() }
        // Links can contain personal access codes. Keep this copy on this device.
        copied = nil
        copyFailed = nil
        #if os(macOS)
        NSPasteboard.general.prepareForNewContents(with: .currentHostOnly)
        guard NSPasteboard.general.setString(link.address, forType: .string) else {
            copyFailed = destination.id
            AccessibilityNotification.Announcement(Self.copyFailure).post()
            return
        }
        #else
        UIPasteboard.general.setItems([[UTType.utf8PlainText.identifier: link.address]],
                                      options: [.localOnly: true])
        #endif
        copied = destination.id
        AccessibilityNotification.Announcement("Link copied").post()
    }

    private func open(_ destination: LinkDestination) {
        guard !opening else { return }
        guard let link = confirm(destination) else { return close() }
        opening = true
        failed = nil
        copyFailed = nil
        openURL(link.url) { accepted in
            Task { @MainActor in
                opening = false
                if accepted { return close() }
                // The review may have closed while the system was looking for a browser.
                guard confirm(destination) != nil else { return }
                failed = destination.id
                AccessibilityNotification.Announcement(Self.failure).post()
            }
        }
    }
}

extension NSAttributedString.Key {
    /// The system never sees a link: the text has no `.link` attribute to open, preview, drag or copy.
    #if os(macOS)
    static let reviewedLink = NSAttributedString.Key("org.spoke.mail.reviewedLink")
    #else
    static let reviewedLink = NSAttributedString.Key.textItemTag
    #endif
}

extension NSAttributedString {
    func hasReviewedLink(in range: NSRange) -> Bool {
        let range = NSIntersectionRange(range, NSRange(location: 0, length: length))
        var found = false
        enumerateAttribute(.reviewedLink, in: range) { value, _, stop in
            if value != nil { found = true; stop.pointee = true }
        }
        return found
    }
}

/// A message body whose checked links open their own review.
struct LinkedMessageText: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    let destinations: [LinkDestination]
    var searchHit: NSRange? = nil
    var pictures: [ReaderPicture] = []
    var pictureWidth: CGFloat = 0
    @State private var review: LinkReview?
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.legibilityWeight) private var weight

    var body: some View {
        let content = LinkedText.Content(source: .init(record), destinations: destinations, runs: record.bodyRuns ?? [],
                                         searchHit: searchHit, size: size, weight: weight,
                                         pictures: pictures, pictureWidth: pictureWidth)
        LinkedText(record: record, content: content) { shown, destination in
            guard let current = shown.confirmed(destination, in: model.messages, selection: model.selection) else { return }
            review = shown.only(current)
        }
        .linkReview($review, for: record)
    }
}

struct LinkedText {
    struct Content: Equatable {
        let source: LinkReview.Source
        let destinations: [LinkDestination]
        let runs: [BodyRun]
        var searchHit: NSRange? = nil
        var size = DynamicTypeSize.large
        var weight: LegibilityWeight? = nil
        var pictures: [ReaderPicture] = []
        var pictureWidth: CGFloat = 0
    }

    let record: MailMessage
    let content: Content
    let choose: (LinkReview, LinkDestination) -> Void

    /// Holds the review the visible text was marked with. New text gets a new one, so an old mark does nothing.
    @MainActor
    final class Coordinator: NSObject {
        private var content: Content?
        private(set) var review: LinkReview?
        private var choose: ((LinkReview, LinkDestination) -> Void)?

        /// Returns the review to mark the text with, or nil when the text on screen is still right.
        func update(_ text: LinkedText) -> LinkReview? {
            choose = text.choose
            guard content != text.content else { return nil }
            content = text.content
            review = LinkReview(rendering: text.record)
            return review
        }

        func reset() {
            content = nil
            review = nil
            choose = nil
        }

        func activate(_ identifier: String) {
            guard let review, let destination = review.destination(for: identifier) else { return }
            choose?(review, destination)
        }
    }

    @MainActor func makeCoordinator() -> Coordinator { Coordinator() }

    #if os(macOS)
    typealias PlatformFont = NSFont
    private static func native(_ color: Color) -> NSColor { ComposerStyle.native(color) }
    #else
    typealias PlatformFont = UIFont
    private static func native(_ color: Color) -> UIColor { UIColor(color) }
    #endif

    static func baseText(_ text: String, regular: PlatformFont) -> NSMutableAttributedString {
        let paragraph = NSMutableParagraphStyle()
        #if os(macOS)
        // Text rounds each line up, so this matches its spacing of 3 in other messages.
        paragraph.lineSpacing = 4
        #else
        paragraph.lineSpacing = 3
        #endif
        return NSMutableAttributedString(string: text, attributes: [
            .font: regular, .paragraphStyle: paragraph, .foregroundColor: native(MailColor.ink),
        ])
    }

    static func render(_ content: Content, review: LinkReview, regular: PlatformFont,
                       heading: PlatformFont) -> NSAttributedString {
        let text = content.source.body
        let result = baseText(text, regular: regular)
        // The same check as other messages. Styles that fail it leave plain text.
        if MessageText.formatted(text, content.runs) != nil {
            for run in content.runs {
                result.addAttribute(.font, value: font(run.style, regular: regular, heading: heading),
                                    range: NSRange(location: run.start, length: run.length))
            }
        }
        if let hit = content.searchHit, hit.location >= 0, hit.location < result.length,
           hit.length > 0, hit.length <= result.length - hit.location {
            result.addAttribute(.backgroundColor, value: native(MailColor.searchHighlight), range: hit)
        }
        for destination in review.destinations {
            for start in destination.occurrences {
                let range = NSRange(location: start, length: destination.address.utf16.count)
                result.addAttributes([.reviewedLink: review.identifier(at: start),
                                      .underlineStyle: NSUnderlineStyle.single.rawValue], range: range)
                #if os(macOS)
                result.addAttribute(.cursor, value: NSCursor.pointingHand, range: range)
                #endif
            }
        }
        // Apply UTF-16 link and style ranges before introducing attachment characters.
        ReaderPicture.insert(content.pictures, into: result, width: content.pictureWidth)
        return result
    }

    private static func font(_ style: Int, regular: PlatformFont, heading: PlatformFont) -> PlatformFont {
        let base = style & 8 != 0 ? heading : regular
        var descriptor = base.fontDescriptor
        if style & 4 != 0 { descriptor = descriptor.withDesign(.monospaced) ?? descriptor }
        var traits = descriptor.symbolicTraits
        #if os(macOS)
        if style & 1 != 0 { traits.insert(.bold) }
        if style & (2 | 16) != 0 { traits.insert(.italic) }
        return NSFont(descriptor: descriptor.withSymbolicTraits(traits), size: base.pointSize) ?? base
        #else
        if style & 1 != 0 { traits.insert(.traitBold) }
        if style & (2 | 16) != 0 { traits.insert(.traitItalic) }
        return UIFont(descriptor: descriptor.withSymbolicTraits(traits) ?? descriptor, size: base.pointSize)
        #endif
    }
}

#if os(macOS)
/// Layout long, selectable plain text once per reader width. It has no link actions.
struct PlainMessageText: NSViewRepresentable {
    let source: LinkReview.Source

    @MainActor final class Coordinator {
        private var displayed: LinkReview.Source?

        func show(_ source: LinkReview.Source, in view: LinkedTextView) {
            // Sync often returns the same message. Leave the selection in place on refresh,
            // but never carry it into a different message with identical text.
            guard source != displayed else { return }
            displayed = source
            view.replaceMessage(LinkedText.baseText(source.body, regular: .systemFont(ofSize: 15)))
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> LinkedTextView { LinkedTextView.reader() }

    func updateNSView(_ view: LinkedTextView, context: Context) {
        context.coordinator.show(source, in: view)
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView view: LinkedTextView, context: Context) -> CGSize? {
        view.measureMessage(width: proposal.width)
    }
}

extension LinkedText: NSViewRepresentable {
    func makeNSView(context: Context) -> LinkedTextView {
        let view = LinkedTextView.reader()
        view.activate = { [weak coordinator = context.coordinator] in coordinator?.activate($0) }
        return view
    }

    func updateNSView(_ view: LinkedTextView, context: Context) {
        guard let review = context.coordinator.update(self) else { return }
        view.replaceMessage(Self.render(content, review: review, regular: .systemFont(ofSize: 15),
                                        heading: .preferredFont(forTextStyle: .headline)))
        view.setAccessibilityCustomActions(review.destinations.map { destination in
            let identifier = review.identifier(for: destination)
            return NSAccessibilityCustomAction(name: "Review link, " + review.spokenTarget(destination)) { [weak view] in
                view?.activate?(identifier)
                return true
            }
        })
    }

    func sizeThatFits(_ proposal: ProposedViewSize, nsView view: LinkedTextView, context: Context) -> CGSize? {
        view.measureMessage(width: proposal.width)
    }

    static func dismantleNSView(_ view: LinkedTextView, coordinator: Coordinator) {
        view.activate = nil
        coordinator.reset()
    }
}

/// Links here are only marks. System actions that read an address from the text are left out around them.
final class LinkedTextView: NSTextView {
    static func reader() -> LinkedTextView {
        let view = LinkedTextView(usingTextLayoutManager: false)
        view.isEditable = false
        view.isSelectable = true
        view.isAutomaticLinkDetectionEnabled = false
        view.isAutomaticDataDetectionEnabled = false
        view.drawsBackground = false
        // AppKit must not resize the view during a SwiftUI width proposal.
        view.isVerticallyResizable = false
        view.isHorizontallyResizable = false
        view.textContainerInset = .zero
        view.textContainer?.lineFragmentPadding = 0
        view.textContainer?.widthTracksTextView = true
        view.setAccessibilityLabel("Message")
        return view
    }

    var activate: ((String) -> Void)?
    private struct Press {
        let identifier: String
        let start: Int
        let mark: Int
        let origin: NSPoint
        var dragged = false
    }
    private var press: Press?

    // SwiftUI can probe different widths before placing the message. Keep the
    // last two measurements and leave hit testing at the actual view width.
    private var measurements: [CGSize] = []

    func replaceMessage(_ text: NSAttributedString) {
        press = nil
        measurements.removeAll(keepingCapacity: true)
        textStorage?.setAttributedString(text)
        setSelectedRange(NSRange(location: 0, length: 0))
    }

    func measureMessage(width: CGFloat?) -> CGSize? {
        guard let width, width.isFinite, width > 0,
              let container = textContainer, let layout = layoutManager else { return nil }
        if let size = measurements.first(where: { $0.width == width }) { return size }
        let original = container.size
        // Before SwiftUI places a new reader, restoring a zero-width container
        // throws away the layout we just measured. AppKit will track the final
        // frame width. A live reader must keep its current hit-testing geometry.
        let unplaced = bounds.size == .zero && window == nil && container.widthTracksTextView
        let proposed = NSSize(width: width, height: .greatestFiniteMagnitude)
        if proposed != original { container.size = proposed }
        layout.ensureLayout(for: container)
        let size = CGSize(width: width, height: ceil(layout.usedRect(for: container).height))
        if !unplaced, proposed != original { container.size = original }
        if measurements.count == 2 { measurements.removeFirst() }
        measurements.append(size)
        return size
    }

    // Tab goes on to the Review links button, as it does for other messages.
    override var canBecomeKeyView: Bool { false }

    // A first click may show the review. Only a separate action in that sheet can open a URL.
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool {
        if let event, identifier(at: event) != nil { return true }
        return super.acceptsFirstMouse(for: event)
    }

    private func identifier(at event: NSEvent) -> String? { hit(at: event)?.id }

    private func hit(at event: NSEvent) -> (id: String, character: Int)? {
        guard let layoutManager, let textContainer, let textStorage, textStorage.length > 0 else { return nil }
        let origin = textContainerOrigin
        var point = convert(event.locationInWindow, from: nil)
        point.x -= origin.x
        point.y -= origin.y
        let glyph = layoutManager.glyphIndex(for: point, in: textContainer)
        guard glyph < layoutManager.numberOfGlyphs,
              layoutManager.boundingRect(forGlyphRange: NSRange(location: glyph, length: 1), in: textContainer)
              .contains(point) else { return nil }
        let character = layoutManager.characterIndexForGlyph(at: glyph)
        guard character < textStorage.length else { return nil }
        guard let id = textStorage.attribute(.reviewedLink, at: character, effectiveRange: nil) as? String else { return nil }
        return (id, character)
    }

    private var selectsLink: Bool { textStorage?.hasReviewedLink(in: selectedRange()) == true }

    override func mouseDown(with event: NSEvent) {
        press = nil
        // NSTextView can consume mouseUp inside its own tracking loop. A
        // plain press on a link needs the actual release and its location.
        if event.clickCount == 1, event.modifierFlags.intersection([.shift, .control, .option, .command]).isEmpty,
           let link = hit(at: event) {
            let start = characterIndexForInsertion(at: convert(event.locationInWindow, from: nil))
            press = Press(identifier: link.id, start: start, mark: link.character, origin: event.locationInWindow)
            return
        }
        super.mouseDown(with: event)
        returnFocusIfUnselected()
    }

    override func mouseDragged(with event: NSEvent) {
        guard var current = press else { return super.mouseDragged(with: event) }
        // A small amount of movement is normal when clicking a trackpad.
        let point = event.locationInWindow
        if !current.dragged, hypot(point.x - current.origin.x, point.y - current.origin.y) < 4 { return }
        current.dragged = true
        press = current
        // Starting a selection on an address must never open a sheet.
        // Stop following it if a refresh replaced the text.
        guard let textStorage, current.start <= textStorage.length,
              current.mark < textStorage.length,
              textStorage.attribute(.reviewedLink, at: current.mark, effectiveRange: nil) as? String
                == current.identifier else { return }
        let end = characterIndexForInsertion(at: convert(event.locationInWindow, from: nil))
        guard end <= textStorage.length else { return }
        setSelectedRange(NSRange(location: min(current.start, end), length: abs(current.start - end)))
        autoscroll(with: event)
    }

    override func mouseUp(with event: NSEvent) {
        guard let current = press else {
            super.mouseUp(with: event)
            returnFocusIfUnselected()
            return
        }
        press = nil
        if !current.dragged { setSelectedRange(NSRange(location: 0, length: 0)) }
        returnFocusIfUnselected()
        guard !current.dragged, let window, event.windowNumber == window.windowNumber,
              identifier(at: event) == current.identifier else { return }
        activate?(current.identifier)
    }

    private func returnFocusIfUnselected() {
        // Mail shortcuts wait while text has focus. Keep it only for a selection.
        if selectedRange().length == 0, window?.firstResponder === self { window?.makeFirstResponder(nil) }
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        let link = identifier(at: event)
        guard link != nil || selectsLink else { return super.menu(for: event) }
        let menu = NSMenu()
        menu.allowsContextMenuPlugIns = false
        if let link {
            let item = menu.addItem(withTitle: "Review link", action: #selector(reviewLink(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = link
        }
        if selectedRange().length > 0 {
            menu.addItem(withTitle: "Copy", action: #selector(copy(_:)), keyEquivalent: "").target = self
        }
        return menu
    }

    @objc private func reviewLink(_ item: NSMenuItem) {
        if let link = item.representedObject as? String { activate?(link) }
    }

    override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        item.action == #selector(reviewLink(_:)) || super.validateUserInterfaceItem(item)
    }

    // Look Up can load a preview of an address.
    override func quickLook(with event: NSEvent) {
        if identifier(at: event) == nil, !selectsLink { super.quickLook(with: event) }
    }

    // Services can open a selected address.
    override func validRequestor(forSendType sendType: NSPasteboard.PasteboardType?,
                                 returnType: NSPasteboard.PasteboardType?) -> Any? {
        selectsLink ? nil : super.validRequestor(forSendType: sendType, returnType: returnType)
    }
}
#else
extension LinkedText: UIViewRepresentable {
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
        view.delegate = context.coordinator
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        guard let review = context.coordinator.update(self) else { return }
        let traits = view.traitCollection.modifyingTraits { traits in
            traits.preferredContentSizeCategory = UIContentSizeCategory(content.size)
            if let weight = content.weight { traits.legibilityWeight = weight == .bold ? .bold : .regular }
        }
        view.attributedText = Self.render(content, review: review,
                                          regular: .preferredFont(forTextStyle: .body, compatibleWith: traits),
                                          heading: .preferredFont(forTextStyle: .headline, compatibleWith: traits))
        view.accessibilityCustomActions = review.destinations.map { destination in
            let identifier = review.identifier(for: destination)
            return UIAccessibilityCustomAction(name: "Review link, " + review.spokenTarget(destination)) {
                [weak coordinator = context.coordinator] _ in
                coordinator?.activate(identifier)
                return true
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView view: UITextView, context: Context) -> CGSize? {
        guard let width = proposal.width, width.isFinite, width > 0 else { return nil }
        let size = view.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        return CGSize(width: width, height: ceil(size.height))
    }

    static func dismantleUIView(_ view: UITextView, coordinator: Coordinator) {
        view.delegate = nil
        coordinator.reset()
    }
}

extension LinkedText.Coordinator: UITextViewDelegate {
    func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
        guard case .tag(let identifier) = textItem.content else { return nil }
        return UIAction { [weak self] _ in self?.activate(identifier) }
    }

    func textView(_ textView: UITextView, menuConfigurationFor textItem: UITextItem,
                  defaultMenu: UIMenu) -> UITextItem.MenuConfiguration? { nil }

    // Look Up, Share and detected actions can load or open a selected address.
    func textView(_ textView: UITextView, editMenuForTextIn range: NSRange,
                  suggestedActions: [UIMenuElement]) -> UIMenu? {
        guard textView.textStorage.hasReviewedLink(in: range) else { return nil }
        return UIMenu(children: suggestedActions.filter { ($0 as? UIMenu)?.identifier == .standardEdit })
    }
}
#endif
