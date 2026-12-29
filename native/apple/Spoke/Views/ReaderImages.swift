import SwiftUI
import ImageIO
import UniformTypeIdentifiers

struct ReaderImageSettings: Decodable, Equatable, Sendable {
    let always: Bool
    let senders: [String]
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
}

private struct ImageResponse: Decodable, Sendable {
    let data: Data
}

/// Decoded first frames only. Never hand an email URL or an animated file to the text view.
struct ReaderPicture: Equatable, Sendable {
    let index: Int
    let item: PictureLayout.Item
    let bitmap: CGImage

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.index == rhs.index && lhs.item == rhs.item && lhs.bitmap === rhs.bitmap
    }

    static func decode(_ bytes: Data, maxPixels: Int) -> CGImage? {
        guard !bytes.isEmpty, bytes.count <= 4 * 1024 * 1024, maxPixels > 0,
              let source = CGImageSourceCreateWithData(bytes as CFData,
                  [kCGImageSourceShouldCache: false] as CFDictionary),
              let type = CGImageSourceGetType(source),
              [UTType.jpeg, .png, .gif, .webP].contains(where: { $0.identifier == type as String }),
              let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = properties[kCGImagePropertyPixelWidth] as? Int,
              let height = properties[kCGImagePropertyPixelHeight] as? Int,
              (2...16384).contains(width), (2...16384).contains(height),
              width * height <= 40_000_000 else { return nil }
        let edge = min(1280, Int(Double(maxPixels).squareRoot()))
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
            let ratio = min(1, (width - 3) / CGFloat(image.width), 430 / CGFloat(image.height))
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
    @State private var pictures: [ReaderPicture] = []
    @State private var width: CGFloat = 0
    @State private var onScreen = false
    @State private var policy: ReaderImagePolicy?
    @State private var once: Workspace.ImageScope?
    @State private var loadedScope: Workspace.ImageScope?
    @State private var loading = false
    @State private var saving = false
    @State private var issue: String?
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
            if layout.items.contains(where: \.remote), (!key.opened || policy?.allowed != true), !key.once {
                HStack(spacing: 6) {
                    Button { once = key.scope } label: { Label("Load images once", systemImage: "photo") }
                        .accessibilityIdentifier("reader.images.once")
                    if policy?.onceOnly == false {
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
                    Button("Retry") { attempt += 1 }.buttonStyle(.plain).foregroundStyle(ComposerStyle.accent)
                }.font(.callout)
            } else if loading {
                HStack(spacing: 7) {
                    ProgressView().controlSize(.small)
                    Text("Loading images…")
                }.font(.caption).foregroundStyle(MailColor.secondary)
            }
            LinkedMessageText(record: record, destinations: destinations, searchHit: searchHit,
                              pictures: loadedScope == key.scope ? pictures : [], pictureWidth: width)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { floor($0.size.width) } action: { width = $0 }
        }
        .onGeometryChange(for: Bool.self) { area in
            ReaderImagePolicy.onScreen(size: area.size, viewport: area.bounds(of: .scrollView))
        } action: { onScreen = $0 }
        .task(id: key) { await load(key) }
        .onDisappear {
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
        guard key.selected, let engine = model.engine else {
            pictures = []
            once = nil
            loadedScope = nil
            policy = nil
            loading = false
            return
        }
        if key.scope != loadedScope {
            pictures = []
            policy = nil
            loadedScope = key.scope
        }
        issue = nil
        loading = false
        let hasRemote = layout.items.contains(where: \.remote)
        if hasRemote {
            let request = ReaderImageRequest(accountId: record.accountId, action: "policy",
                                             messageId: record.id, version: layout.version)
            let settings: ReaderImagePolicy? = try? await engine.extensionCall(request)
            guard !Task.isCancelled, key == visit, model.engine === engine else { return }
            policy = settings
        }
        let remote = key.once || (key.opened && policy?.allowed == true)
        if !remote { pictures.removeAll { $0.item.remote } }
        // Scrolling away stops new network requests without dropping an image
        // we already have. Scrolling back must not fetch it a second time.
        let loaded = Set(pictures.map(\.index))
        // Display embedded files before waiting for any network response.
        let items = layout.items.prefix(64).enumerated().filter {
            !loaded.contains($0.offset) && (!$0.element.remote || (remote && key.visible))
        }.sorted { !$0.element.remote && $1.element.remote }
        guard !items.isEmpty else { return }
        loading = true
        var remaining = 6_000_000 - pictures.reduce(0) { $0 + $1.bitmap.width * $1.bitmap.height }
        var failed = false
        for (index, item) in items {
            guard !Task.isCancelled, key == visit, model.engine === engine else { return }
            guard remaining >= 4096 else { break }
            let request = ReaderImageRequest(accountId: record.accountId, action: "load", messageId: record.id,
                                             version: layout.version, index: index, once: key.once)
            do {
                let result: ImageResponse = try await engine.extensionCall(request, lane: .sync)
                try Task.checkCancellation()
                let budget = remaining
                let decoded = await Task.detached(priority: .utility) {
                    ReaderPicture.decode(result.data, maxPixels: budget)
                }.value
                guard !Task.isCancelled, key == visit, model.engine === engine else { return }
                guard let decoded else { failed = true; continue }
                pictures.append(ReaderPicture(index: index, item: item, bitmap: decoded))
                remaining -= decoded.width * decoded.height
            } catch { failed = true }
        }
        guard !Task.isCancelled, key == visit else { return }
        loading = false
        if failed { issue = "Some images couldn’t load." }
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
            Toggle(isOn: Binding(get: { policy?.always == true }, set: { value in
                update(ReaderImageRequest(accountId: account.id, action: "setMailbox", always: value))
            })) {
                Text("Always load remote images").frame(maxWidth: .infinity, alignment: .leading)
            }
            .disabled(busy || policy == nil)
            .accessibilityIdentifier("settings.images.always")
            Text("Remote images can reveal when you open mail. Junk and Trash always ask first.")
                .font(.caption).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
            if let policy, !policy.senders.isEmpty {
                Text("Allowed senders").font(.callout.weight(.medium))
                ForEach(policy.senders, id: \.self) { sender in
                    HStack(spacing: 10) {
                        Text(verbatim: sender).lineLimit(2).truncationMode(.middle)
                        Spacer()
                        Button("Remove") {
                            update(ReaderImageRequest(accountId: account.id, action: "removeSender", sender: sender))
                        }.disabled(busy).accessibilityLabel(Text(verbatim: "Remove " + sender))
                    }
                }
            }
            if failed {
                Button("Reload image settings") { Task { await read() } }
            }
        }
        .task(id: account.id) { policy = nil; await read() }
    }

    private func read() async {
        guard let engine = model.engine else { return }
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
                model.readerImageChanges[account.id, default: 0] &+= 1
            } catch { failed = true }
        }
    }
}
