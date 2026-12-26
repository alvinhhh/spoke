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

/// A web address that matches the message text and that Foundation reads the same way.
struct LinkDestination: Equatable, Identifiable, Sendable, RedactedLink {
    let start: Int
    let host: String
    let address: String
    let url: URL
    var id: Int { start }

    init?(_ link: MessageLink, in body: NSString) {
        let address = link.url
        guard address.utf8.count <= 2048, address.hasPrefix("https://"),
              address.utf8.allSatisfy({ (0x21 ... 0x7E).contains($0) && $0 != UInt8(ascii: "\\") }),
              Self.isPublicName(link.host),
              // Rules out credentials and ports before any URL parser sees the address.
              address.dropFirst(8).prefix(while: { !"/?#".contains($0) }).lowercased() == link.host,
              link.start >= 0, link.length == address.utf16.count, link.start <= body.length - link.length,
              // String equality would accept canonically equivalent characters.
              body.substring(with: NSRange(location: link.start, length: link.length)).utf16.elementsEqual(address.utf16),
              let url = URL(string: address, encodingInvalidCharacters: false), url.absoluteString == address,
              let parts = URLComponents(url: url, resolvingAgainstBaseURL: false),
              parts.scheme == "https", parts.encodedHost?.lowercased() == link.host,
              parts.user == nil, parts.password == nil, parts.port == nil
        else { return nil }
        start = link.start
        host = link.host
        self.address = address
        self.url = url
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

    /// The parser sends at most 32 distinct addresses in text order. Leave out any that don't check out.
    static func all(in message: MailMessage) -> [LinkDestination] {
        guard let links = message.webLinks, (1 ... 32).contains(links.count), message.folder != "drafts",
              !message.labels.contains("spoke:body-unavailable") else { return [] }
        let body = message.body as NSString
        var result = [LinkDestination]()
        var seen = Set<String>()
        var end = 0
        for link in links {
            guard link.start >= end, let destination = LinkDestination(link, in: body),
                  seen.insert(destination.address).inserted else { continue }
            result.append(destination)
            end = link.start + link.length
        }
        return result
    }
}

/// One review belongs to one exact version of a message.
struct LinkReview: Identifiable, RedactedLink {
    struct Source: Equatable, RedactedLink {
        let accountId, threadId, messageId, revision, body: String

        init(_ message: MailMessage) {
            accountId = message.accountId
            threadId = message.threadId
            messageId = message.id
            revision = message.revision
            body = message.body
        }
    }

    let id = UUID()
    let source: Source
    let destinations: [LinkDestination]

    init?(_ message: MailMessage) {
        let destinations = LinkDestination.all(in: message)
        guard !destinations.isEmpty else { return nil }
        source = Source(message)
        self.destinations = destinations
    }

    /// Check again when an action runs, against the conversation that is open now.
    func confirmed(_ destination: LinkDestination, in messages: [MailMessage], selection: MailKey?) -> LinkDestination? {
        guard selection == MailKey(accountId: source.accountId, threadId: source.threadId),
              destinations.contains(destination),
              let message = messages.first(where: { Source($0) == source }) else { return nil }
        return LinkDestination.all(in: message).first { $0 == destination }
    }

    func spokenTarget(_ link: LinkDestination) -> String {
        guard destinations.count > 1, let index = destinations.firstIndex(of: link) else { return link.host }
        return "\(index + 1) of \(destinations.count), \(link.host)"
    }

    static func label(for destinations: [LinkDestination]) -> String {
        destinations.count == 1 ? destinations[0].host : "Review \(destinations.count) links"
    }
}

/// The quiet action below a message body. It only opens the review.
struct MessageLinks: View {
    @Environment(Workspace.self) private var model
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
        .frame(minWidth: 380, idealWidth: 480, minHeight: short ? 220 : 300, idealHeight: short ? 250 : 420)
        #else
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        #endif
    }

    private func row(_ destination: LinkDestination) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: destination.host).font(.title3.weight(.semibold)).mailAddressLayout()
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: destination.address).font(.callout.monospaced()).mailAddressLayout()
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
