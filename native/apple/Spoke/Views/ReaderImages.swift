import SwiftUI
import ImageIO
import UniformTypeIdentifiers

struct ReaderImageSettings: Decodable, Equatable, Sendable {
    let always: Bool
    let senders: [String]
    var formatted: Bool?
    var formattedSenders: [String]?
}

/// The core resolves sender, image sites and folder against the current message.
struct ReaderImagePolicy: Decodable, Equatable, Sendable {
    let allowed: Bool
    let onceOnly: Bool

    static func onScreen(size: CGSize, viewport: CGRect?) -> Bool {
        guard let viewport else { return false }
        let visible = CGRect(origin: .zero, size: size).intersection(viewport)
        return !visible.isNull && visible.width > 0 && visible.height > 0
    }
}

struct ReaderImageRequest: Encodable, Sendable {
    let op = "readerImages"
    let accountId: String
    let action: String
    var messageId: String?
    var version: String?
    var index: Int?
    var once: Bool?
    var always: Bool?
    var sender: String?
    var formatted: Bool?
    var allowed: Bool?
}

private struct ImageResponse: Decodable, Sendable {
    let data: Data
}

/// A slow host should not hold up every other picture in the letter. Reserve
/// pixels before decoding and return the unused part to the next pictures.
enum ReaderPictureBatch {
    enum Outcome: Sendable {
        case ready(CGImage, PictureBackdrop?), unsupported, failed
    }

    /// Use the first *requested* occurrence. The original can be outside
    /// the current selection and this pass must never fetch it implicitly.
    static func batches(for indices: [Int], in layout: PictureLayout?) -> [[Int]] {
        func source(_ index: Int) -> Int {
            guard let items = layout?.items, items.indices.contains(index), items[index].remote,
                  let first = items[index].sameAs, first >= 0, first < index,
                  items[first].remote, items[first].sameAs == nil else { return index }
            return first
        }
        var groups = Dictionary(grouping: indices, by: source)
        return indices.compactMap { groups.removeValue(forKey: source($0)) }
    }

    @MainActor
    private final class Budget {
        var remaining: Int
        var pending: Int
        var savedForPhoto = 0

        init(pixels: Int, placements: Int) {
            remaining = pixels
            pending = placements
        }

        // Wait for the dimensions before reserving. Many copies of a small
        // logo should take only their actual size, leaving room for a photo.
        func reserve(copies: Int, pixels: Int) -> Int {
            // Taper the allowance as if each copy arrived separately, then
            // share one decode across the group. Keep a place for pictures
            // that can only arrive on approval or a retry.
            var left = remaining
            for copy in 0..<copies {
                let fair = left / pending
                pending -= 1
                let reserved = pending * min(fair, 32_768)
                let photo = max(left / 6, copy == 0 ? savedForPhoto : 0)
                left -= min(left - reserved, max(fair, photo))
            }
            let available = remaining - left
            let share = min(pixels, available / copies)
            // Only carry unused space forward. A full-size repeated photo
            // must not take a second allowance from the rest of the album.
            if copies > 1 { savedForPhoto = min(remaining / 6, available - share * copies) }
            else { savedForPhoto = max(0, savedForPhoto - share) }
            remaining -= share * copies
            return share
        }
    }

    @MainActor
    static func load(_ indices: [Int], layout: PictureLayout? = nil, finished: Int = 0,
                     pixels: Int, isCurrent: () -> Bool,
                     fetch: @escaping @Sendable (Int) async throws -> Data,
                     display: (Int, Outcome) -> Void) async -> Bool {
        let groups = batches(for: indices, in: layout)
        let pending = min(64, layout?.items.count ?? 0) - finished
        let budget = Budget(pixels: pixels, placements: max(indices.count, pending))
        var next = 0
        return await withTaskGroup(of: (Int, Int?, Outcome).self) { group in
            defer { group.cancelAll() }
            var running = 0
            while !Task.isCancelled, isCurrent() {
                while running < 3, next < groups.count, budget.remaining >= 4096 {
                    let batch = next
                    let index = groups[batch][0]
                    let copies = groups[batch].count
                    next += 1
                    running += 1
                    group.addTask(priority: .utility) {
                        do {
                            try Task.checkCancellation()
                            let bytes = try await fetch(index)
                            try Task.checkCancellation()
                            guard let frame = ReaderPicture.Frame(bytes) else { return (batch, nil, .unsupported) }
                            let share = await budget.reserve(copies: copies, pixels: frame.pixels)
                            guard !Task.isCancelled, let image = frame.decode(maxPixels: share) else {
                                return (batch, share * copies, .unsupported)
                            }
                            let unused = (share - image.width * image.height) * copies
                            return (batch, unused, .ready(image, PictureBackdrop(image)))
                        } catch {
                            return (batch, nil, .failed)
                        }
                    }
                }
                guard let (batch, unused, result) = await group.next() else { return next < groups.count }
                running -= 1
                if let unused { budget.remaining += unused }
                else if case .unsupported = result { budget.pending -= groups[batch].count }
                for index in groups[batch] {
                    guard !Task.isCancelled, isCurrent() else { return false }
                    display(index, result)
                }
            }
            return false
        }
    }
}

/// A transparent logo or ticket may rely on the sender's paper color.
/// Sample once during decoding, leaving photos and mixed artwork alone.
enum PictureBackdrop: String, Sendable {
    case light, dark

    init?(_ image: CGImage) {
        switch image.alphaInfo {
        case .none, .noneSkipFirst, .noneSkipLast: return nil
        default: break
        }
        let width = min(64, image.width), height = min(64, image.height)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let sampled = rgba.withUnsafeMutableBytes { bytes in
            guard let ctx = CGContext(data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: 4 * width, space: space,
                                      bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue | CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            ctx.interpolationQuality = .none
            ctx.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard sampled else { return nil }
        var clear = 0, ink = 0, dark = 0, light = 0
        for i in stride(from: 0, to: rgba.count, by: 4) {
            let alpha = Int(rgba[i + 3])
            if alpha < 16 { clear += 1; continue }
            // RGB is premultiplied. Give faint edges less weight than solid strokes.
            let luma = 54 * Int(rgba[i]) + 183 * Int(rgba[i + 1]) + 19 * Int(rgba[i + 2])
            ink += alpha
            if luma * 255 <= 96 * 256 * alpha { dark += alpha }
            if luma * 255 >= 160 * 256 * alpha { light += alpha }
        }
        // A full circular photo leaves about 21% clear. Allow midtone accents
        // beside lettering without backing a mixed dark and light design.
        guard clear * 4 >= width * height, ink > 0 else { return nil }
        if dark * 2 >= ink && dark >= light * 3 { self = .light }
        else if light * 2 >= ink && light >= dark * 3 { self = .dark }
        else { return nil }
    }

    #if os(macOS)
    var color: NSColor {
        NSColor(name: nil) { appearance in
            let dark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            return dark == (self == .light) ? NSColor(white: dark ? 0.96 : 0.13, alpha: 1) : .clear
        }
    }
    #else
    var color: UIColor {
        UIColor { traits in
            let dark = traits.userInterfaceStyle == .dark
            return dark == (self == .light) ? UIColor(white: dark ? 0.96 : 0.13, alpha: 1) : .clear
        }
    }
    #endif
}

/// Decoded first frames only. Never hand an email URL or an animated file to the text view.
struct ReaderPicture: Equatable, Sendable {
    let index: Int
    let item: PictureLayout.Item
    let bitmap: CGImage
    let backdrop: PictureBackdrop?

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.index == rhs.index && lhs.item == rhs.item && lhs.bitmap === rhs.bitmap && lhs.backdrop == rhs.backdrop
    }

    static func decode(_ bytes: Data, maxPixels: Int) -> CGImage? {
        Frame(bytes)?.decode(maxPixels: maxPixels)
    }

    struct Frame {
        private let source: CGImageSource
        private let width: Int
        private let height: Int
        private let displayScale: Double
        // Don't hold the full source size against a concurrent decode when
        // the reader will only use a smaller thumbnail.
        var pixels: Int {
            Int(ceil(Double(width) * displayScale)) * Int(ceil(Double(height) * displayScale))
        }

        init?(_ bytes: Data) {
            guard !bytes.isEmpty, bytes.count <= 4 * 1024 * 1024,
                  let source = CGImageSourceCreateWithData(bytes as CFData,
                      [kCGImageSourceShouldCache: false] as CFDictionary),
                  let type = CGImageSourceGetType(source),
                  [UTType.jpeg, .png, .gif, .webP].contains(where: { $0.identifier == type as String }),
                  let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                  let width = properties[kCGImagePropertyPixelWidth] as? Int,
                  let height = properties[kCGImagePropertyPixelHeight] as? Int,
                  (2...16384).contains(width), (2...16384).contains(height),
                  width * height <= 40_000_000 else { return nil }
            self.source = source
            self.width = width
            self.height = height
            let rotated = (5...8).contains(properties[kCGImagePropertyOrientation] as? Int ?? 1)
            // Scans and tickets can be many times taller than they are wide.
            displayScale = min(1, 1280 / Double(rotated ? height : width), 4096 / Double(rotated ? width : height))
        }

        func decode(maxPixels: Int) -> CGImage? {
            guard maxPixels > 0 else { return nil }
            let scale = min(displayScale, (Double(maxPixels) / Double(width * height)).squareRoot())
            let long = max(width, height), short = min(width, height)
            var edge = max(1, Int(Double(long) * scale))
            // ImageIO may round the shorter dimension up.
            while edge > 1 && edge * ((edge * short + long - 1) / long) > maxPixels { edge -= 1 }
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: edge
            ]
            guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
                  image.width * image.height <= maxPixels else { return nil }
            return image
        }
    }

    static func insert(_ pictures: [Self], into text: NSMutableAttributedString, width: CGFloat) {
        guard !pictures.isEmpty, width.isFinite, width > 4 else { return }
        let original = text.string
        // Inserting from the end keeps every earlier UTF-16 offset intact.
        for picture in pictures.sorted(by: { ($0.item.offset, $0.index) > ($1.item.offset, $1.index) }) {
            let at = picture.item.offset
            guard at >= 0, at <= original.utf16.count,
                  String.Index(original.utf16.index(original.utf16.startIndex, offsetBy: at),
                               within: original) != nil else { continue }
            // Don't split one visible link into two independently clickable fragments.
            if at > 0, at < text.length,
               let left = text.attribute(.reviewedLink, at: at - 1, effectiveRange: nil) as? String,
               text.attribute(.reviewedLink, at: at, effectiveRange: nil) as? String == left { continue }
            let image = picture.bitmap
            let ratio = min(1, (width - 3) / CGFloat(image.width))
            let size = CGSize(width: CGFloat(image.width) * ratio, height: CGFloat(image.height) * ratio)
            let attachment = NSTextAttachment()
            #if os(macOS)
            let native = NSImage(cgImage: image, size: size)
            if !picture.item.alt.isEmpty { native.accessibilityDescription = picture.item.alt }
            attachment.attachmentCell = NSTextAttachmentCell(imageCell: native)
            #else
            let native = UIImage(cgImage: image)
            if !picture.item.alt.isEmpty { native.accessibilityLabel = picture.item.alt }
            attachment.image = native
            attachment.bounds = CGRect(origin: .zero, size: size)
            #endif
            let placed = NSMutableAttributedString(attachment: attachment)
            if let backdrop = picture.backdrop {
                placed.addAttribute(.backgroundColor, value: backdrop.color, range: NSRange(location: 0, length: 1))
            }
            if size.height > 34 {
                let body = original as NSString
                if at > 0, body.character(at: at - 1) != 10 {
                    placed.insert(NSAttributedString(string: "\n"), at: 0)
                }
                if at < body.length, body.character(at: at) != 10 {
                    placed.append(NSAttributedString(string: "\n"))
                }
            }
            text.insert(placed, at: at)
        }
    }
}

/// A search hit indexes the canonical message text, even if the sender also
/// supplied a differently worded HTML version.
struct ReaderLetter: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    let destinations: [LinkDestination]
    let searchHit: NSRange?
    var pictures: [ReaderPicture] = []
    var pictureWidth: CGFloat = 0
    var plain = false
    @State private var failedVersion: String?
    @State private var review: LinkReview?

    var body: some View {
        let version = record.contentVersion ?? record.id
        if !plain, failedVersion != version,
           let fragment = record.readerHtml, !fragment.isEmpty {
            FormattedMail(fragment: fragment, fallback: record.body, pictures: pictures, linkSlots: Set(destinations.compactMap(\.formattedSlot)),
                          onLink: { slot in
                guard let destination = destinations.first(where: { $0.formattedSlot == slot }),
                      let shown = LinkReview(record),
                      let current = shown.confirmed(destination, in: model.messages, selection: model.selection) else { return }
                review = shown.only(current)
            }, onFailure: { failedVersion = version })
            .id(version)
            .linkReview($review, for: record)
        } else {
            if !plain, failedVersion == version {
                Button("Retry formatted view") { failedVersion = nil }
                    .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent).font(.callout)
                    .accessibilityIdentifier("reader.format.retry")
            }
            LinkedMessageText(record: record, destinations: destinations, searchHit: searchHit,
                              pictures: pictures, pictureWidth: pictureWidth)
                .onChange(of: plain) { _, _ in failedVersion = nil }
        }
    }
}

struct MessagePictures: View {
    @Environment(Workspace.self) private var model
    @Environment(\.scenePhase) private var phase
    #if os(macOS)
    @Environment(\.appearsActive) private var windowActive
    #endif
    let record: MailMessage
    let layout: PictureLayout
    let destinations: [LinkDestination]
    let searchHit: NSRange?
    var plain = false
    @State private var pictures: [ReaderPicture] = []
    @State private var width: CGFloat = 0
    @State private var onScreen = false
    @State private var policy: ReaderImagePolicy?
    @State private var once: Workspace.ImageScope?
    @State private var loadedScope: Workspace.ImageScope?
    @State private var loading = false
    @State private var saving = false
    @State private var issue: String?
    @State private var failedImages = Set<Int>()
    @State private var skippedImages = Set<Int>()
    @State private var reachedLimit = false
    @State private var attempt = 0

    private struct Visit: Equatable {
        let selected: Bool
        let opened: Bool
        let visible: Bool
        let version: String
        let scope: Workspace.ImageScope
        let once: Bool
        let attempt: Int
    }

    private var visit: Visit {
        let key = MailKey(accountId: record.accountId, threadId: record.threadId)
        let scope = model.imageScope(for: key)
        #if os(macOS)
        let active = phase == .active && windowActive
        #else
        let active = phase == .active
        #endif
        return Visit(selected: model.readerImagesVisible && model.selection == key, opened: model.openedImages(in: record),
                     visible: active && onScreen, version: layout.version, scope: scope, once: once == scope, attempt: attempt)
    }

    var body: some View {
        let key = visit
        VStack(alignment: .leading, spacing: 10) {
            if layout.items.contains(where: \.remote), (!key.opened || policy?.allowed == false), !key.once {
                HStack(spacing: 6) {
                    Button { once = key.scope } label: { Label("Load images once", systemImage: "photo") }
                        .accessibilityIdentifier("reader.images.once")
                    if policy?.onceOnly == false && policy?.allowed == false {
                        Menu {
                            if let sender = layout.sender {
                                Button { allow(senderOnly: true) } label: {
                                    Text(verbatim: "Always load from " + sender + " on these sites")
                                }
                            }
                            Button("Always load for this account") { allow(senderOnly: false) }
                        } label: { Label("Image options", systemImage: "chevron.down").labelStyle(.iconOnly) }
                        #if os(macOS)
                        .menuStyle(.borderlessButton)
                        #endif
                        .fixedSize()
                        .accessibilityIdentifier("reader.images.options")
                    }
                }
                .disabled(saving)
                .buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                .font(.callout.weight(.medium))
                Text("Remote images can tell the sender when you open a message.")
                    .font(.caption).foregroundStyle(MailColor.secondary)
            }
            if let issue {
                HStack {
                    Text(verbatim: issue).foregroundStyle(MailColor.secondary)
                    Button("Retry") {
                        failedImages.removeAll()
                        attempt += 1
                    }.buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                }.font(.callout)
            }
            if reachedLimit {
                Text("Some images were left out because of their size.")
                    .font(.caption).foregroundStyle(MailColor.secondary)
            }
            ReaderLetter(record: record, destinations: destinations, searchHit: searchHit,
                         pictures: loadedScope == key.scope ? pictures : [], pictureWidth: width, plain: plain)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { floor($0.size.width) } action: { width = $0 }
            if loading && (key.once || (pictures.isEmpty && record.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)) {
                ProgressView("Loading images…").controlSize(.small)
                    .font(.caption).foregroundStyle(MailColor.secondary)
            } else if !loading, pictures.isEmpty, !skippedImages.isEmpty, issue == nil,
                      record.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Label("Image unavailable", systemImage: "photo")
                    .font(.caption).foregroundStyle(MailColor.secondary)
            }
        }
        // A letter made entirely of pictures must be measurable before
        // the first image can load.
        .frame(minHeight: 24, alignment: .topLeading)
        .onGeometryChange(for: Bool.self) { area in
            ReaderImagePolicy.onScreen(size: area.size, viewport: area.bounds(of: .scrollView))
        } action: { onScreen = $0 }
        .task(id: key) { await load(key) }
        .onDisappear {
            guard !model.readerVisible || model.selection != key.scope.key || loadedScope != key.scope else { return }
            once = nil
            loadedScope = nil
            pictures = []
        }
    }

    private func allow(senderOnly: Bool) {
        guard let engine = model.engine, !saving, visit.selected else { return }
        let scope = visit.scope
        saving = true
        let request = senderOnly
            ? ReaderImageRequest(accountId: record.accountId, action: "allowSender",
                                 messageId: record.id, version: layout.version)
            : ReaderImageRequest(accountId: record.accountId, action: "setMailbox", always: true)
        Task {
            defer { saving = false }
            do {
                let _: ReaderImageSettings = try await engine.extensionCall(request, lane: .write)
                if model.engine === engine {
                    model.allowVisibleImages(in: scope, message: record)
                    model.readerImageChanges[record.accountId, default: 0] &+= 1
                }
            } catch {
                if model.engine === engine, visit.scope == scope { issue = "Couldn’t save image settings." }
            }
        }
    }

    private func load(_ key: Visit) async {
        guard !Task.isCancelled, key == visit else { return }
        loading = false
        if key.scope != loadedScope {
            pictures = []
            if once != key.scope { once = nil }
            policy = nil
            issue = nil
            failedImages.removeAll()
            skippedImages.removeAll()
            reachedLimit = false
            loadedScope = key.scope
        }
        // A sheet or an expanded reply suspends requests. The same open
        // message can still use its decoded images when the sheet closes.
        guard key.selected, let engine = model.engine else { return }
        issue = nil
        let hasRemote = layout.items.contains(where: \.remote)
        if hasRemote {
            let request = ReaderImageRequest(accountId: record.accountId, action: "policy",
                                             messageId: record.id, version: layout.version)
            let settings: ReaderImagePolicy? = try? await engine.extensionCall(request)
            guard !Task.isCancelled, key == visit, model.engine === engine else { return }
            policy = settings
            if settings == nil { issue = "Couldn’t check image settings." }
        }
        let remote = key.once || (key.opened && policy?.allowed == true)
        if !remote { pictures.removeAll { $0.item.remote } }
        // Scrolling away stops new network requests without dropping an image
        // we already have. Scrolling back must not fetch it a second time.
        let loaded = Set(pictures.map(\.index)).union(failedImages).union(skippedImages)
        if !failedImages.isEmpty { issue = "Some images couldn’t load." }
        // Display embedded files before waiting for any network response.
        let items = layout.items.prefix(64).enumerated().filter {
            !loaded.contains($0.offset) && (!$0.element.remote || (remote && key.visible))
        }.sorted { !$0.element.remote && $1.element.remote }
        guard !items.isEmpty else { return }
        loading = true
        let remaining = 6_000_000 - pictures.reduce(0) { $0 + $1.bitmap.width * $1.bitmap.height }
        let base = ReaderImageRequest(accountId: record.accountId, action: "load", messageId: record.id,
                                      version: layout.version, once: key.once)
        let limited = await ReaderPictureBatch.load(items.map(\.offset), layout: layout,
                                                     finished: pictures.count + skippedImages.count,
                                                     pixels: remaining, isCurrent: {
            key == visit && model.engine === engine
        }, fetch: { index in
            var request = base
            request.index = index
            let response: ImageResponse = try await engine.extensionCall(request, lane: .sync)
            return response.data
        }) { index, outcome in
            switch outcome {
            case .ready(let bitmap, let backdrop):
                let picture = ReaderPicture(index: index, item: layout.items[index], bitmap: bitmap, backdrop: backdrop)
                pictures.insert(picture, at: pictures.firstIndex { $0.index > index } ?? pictures.count)
            case .unsupported: skippedImages.insert(index)
            case .failed: failedImages.insert(index)
            }
        }
        guard !Task.isCancelled, key == visit, model.engine === engine else { return }
        loading = false
        reachedLimit = limited
        if !failedImages.isEmpty { issue = "Some images couldn’t load." }
    }
}

struct AllowSenderFormatting: View {
    @Environment(Workspace.self) private var model
    let record: MailMessage
    let sender: String
    @State private var saving = false
    @State private var failed = false

    var body: some View {
        let key = MailKey(accountId: record.accountId, threadId: record.threadId)
        if model.selection == key {
            Button {
                guard let engine = model.engine, !saving,
                      model.messages.contains(where: { $0.id == record.id && $0.formatSender == sender }) else { return }
                let scope = model.imageScope(for: key)
                saving = true
                failed = false
                Task {
                    defer { saving = false }
                    let request = ReaderImageRequest(accountId: record.accountId, action: "setFormattedSender",
                                                     sender: sender, allowed: true)
                    do {
                        let _: ReaderImageSettings = try await engine.extensionCall(request, lane: .write)
                        if model.engine === engine {
                            await model.showSenderFormatting(record, in: scope)
                        }
                    } catch {
                        if model.engine === engine, model.imageScope(for: key) == scope { failed = true }
                    }
                }
            } label: {
                Text(verbatim: "Always format mail from " + sender)
                    .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
            }
            .disabled(saving).buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
            .accessibilityIdentifier("reader.format.sender")
            if failed { Text("Couldn’t save this sender. Try again.").font(.caption) }
        }
    }
}

struct ReaderImagesSettings: View {
    @Environment(Workspace.self) private var model
    let account: MailAccount
    @State private var policy: ReaderImageSettings?
    @State private var busy = false
    @State private var failed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if failed {
                Text(policy == nil ? "Couldn’t load display settings." : "Couldn’t save display settings.")
                    .font(.callout).fixedSize(horizontal: false, vertical: true)
                Button("Reload display settings") { Task { await read() } }
                    .buttonStyle(.borderless).disabled(busy)
            }
            if let policy {
                controls(policy)
            } else if !failed {
                ProgressView().controlSize(.small).accessibilityLabel("Loading display settings")
            }
        }
        .task(id: account.id) { await read() }
    }

    @ViewBuilder private func controls(_ policy: ReaderImageSettings) -> some View {
        Group {
            Toggle(isOn: Binding(get: { policy.formatted ?? true }, set: { value in
                update(ReaderImageRequest(accountId: account.id, action: "setFormatted", formatted: value))
            })) {
                Text("Show formatted email").frame(maxWidth: .infinity, alignment: .leading)
            }
            .accessibilityIdentifier("settings.images.formatted")
            Toggle(isOn: Binding(get: { policy.always }, set: { value in
                update(ReaderImageRequest(accountId: account.id, action: "setMailbox", always: value))
            })) {
                Text("Always load remote images").frame(maxWidth: .infinity, alignment: .leading)
            }
            .accessibilityIdentifier("settings.images.always")
            Text("Remote images can reveal when you open mail. Junk and Trash always ask first.")
                .font(.caption).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
            if !policy.always || policy.formatted == false {
                Text("To add an exception, open a message from that sender.")
                    .font(.caption).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let senders = policy.formattedSenders, !senders.isEmpty {
                senderList("Formatting exceptions", senders: senders, formatting: true)
            }
            if !policy.senders.isEmpty {
                senderList("Remote image exceptions", senders: policy.senders, formatting: false)
            }
        }
        .disabled(busy)
    }

    @ViewBuilder private func senderList(_ title: String, senders: [String], formatting: Bool) -> some View {
        Divider()
        Text(verbatim: title).font(.callout.weight(.medium)).accessibilityAddTraits(.isHeader)
        if !formatting {
            Text("Each exception covers only the image sites you approved for that sender.")
                .font(.caption).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
        }
        ForEach(senders, id: \.self) { sender in
            HStack(spacing: 10) {
                Text(verbatim: sender).lineLimit(2).truncationMode(.middle)
                Spacer()
                Button("Remove") {
                    update(ReaderImageRequest(accountId: account.id,
                                              action: formatting ? "setFormattedSender" : "removeSender",
                                              sender: sender, allowed: formatting ? false : nil))
                }
                .buttonStyle(.borderless)
                .accessibilityLabel(Text(verbatim: "Remove " + sender + " from " + title))
            }
        }
    }

    private func read() async {
        guard !busy else { return }
        guard let engine = model.engine else { policy = nil; failed = true; return }
        busy = true
        failed = false
        defer { busy = false }
        let request = ReaderImageRequest(accountId: account.id, action: "status")
        let result: ReaderImageSettings? = try? await engine.extensionCall(request)
        guard !Task.isCancelled, model.engine === engine else { return }
        policy = result
        failed = result == nil
    }

    private func update(_ request: ReaderImageRequest) {
        guard let engine = model.engine, !busy else { return }
        busy = true
        Task {
            defer { busy = false }
            do {
                let result: ReaderImageSettings = try await engine.extensionCall(request, lane: .write)
                guard model.engine === engine else { return }
                policy = result
                failed = false
                if request.action == "setFormatted" || request.action == "setFormattedSender" {
                    if let key = model.selection, key.accountId == account.id { model.open(key) }
                } else {
                    model.readerImageChanges[account.id, default: 0] &+= 1
                }
            } catch { failed = true }
        }
    }
}
