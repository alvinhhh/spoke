#if os(macOS)
import AppKit
import ImageIO
import UniformTypeIdentifiers

/// A cut and paste inside one editor keeps its inline photos. Only a ticket
/// goes on the pasteboard for that representation, never the original files.
@MainActor
final class BodyClipboard {
    private static let local = NSPasteboard.PasteboardType("org.spoke.mail.composer-selection")
    static let types: [NSPasteboard.PasteboardType] = [local, .rtf, .string]
    static let pictures: [NSPasteboard.PasteboardType] = [
        .png, .init(UTType.jpeg.identifier), .init(UTType.gif.identifier), .tiff
    ]
    private var last: (ticket: String, text: NSAttributedString)?

    func write(_ text: NSAttributedString, to board: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard text.length > 0 else { return false }
        if type == Self.local {
            let ticket = UUID().uuidString
            last = (ticket, text)
            return board.setString(ticket, forType: type)
        }
        guard type == .string || type == .rtf else { return false }
        let value = NSMutableAttributedString(string: text.string)
        let ranges = BodyTypography.runs(text)
        let pictures = BodyTypography.photos(text, runs: ranges)
        for run in ranges.reversed() {
            if let picture = pictures[run.start] {
                value.replaceCharacters(in: run.range, with: "[\(picture.name)]")
            } else if type == .rtf {
                var style = BodyTypography.attributes(run)
                if run.color == nil { style.removeValue(forKey: .foregroundColor) }
                if let link = run.link { style[.link] = link }
                value.setAttributes(style, range: run.range)
            }
        }
        if type == .string { return board.setString(value.string, forType: .string) }
        guard let data = value.rtf(from: NSRange(location: 0, length: value.length), documentAttributes: [:]) else { return false }
        return board.setData(data, forType: .rtf)
    }

    func read(from board: NSPasteboard, type: NSPasteboard.PasteboardType) -> NSAttributedString? {
        if type == Self.local, let last, board.string(forType: type) == last.ticket { return last.text }
        // Do not import HTML, rich-text bundles, external files or objects.
        guard let data = board.data(forType: .rtf), data.count <= 1_048_576, data.starts(with: #"{\rtf"#.utf8) else { return nil }
        let controls = String(decoding: data, as: UTF8.self).lowercased()
        guard ![#"\object"#, #"\pict"#, #"\filetbl"#, #"\nextgraphic"#, #"\nextattachment"#, #"\bin"#]
                .contains(where: { controls.contains($0) }),
              let source = NSAttributedString(rtf: data, documentAttributes: nil),
              !source.string.contains("\u{fffc}"), !source.string.contains("\0") else { return nil }
        let output = NSMutableAttributedString(string: source.string)
        var count = 0, links = 0
        let whole = NSRange(location: 0, length: source.length)
        source.enumerateAttributes(in: whole) { attributes, range, stop in
            let style = Self.format(attributes)
            count += 1
            links += style.link?.utf8.count ?? 0
            guard count <= 4096, links <= 524_288 else { stop.pointee = true; return }
            output.setAttributes(BodyTypography.attributes(style), range: range)
        }
        return count <= 4096 && links <= 524_288 ? output : nil
    }

    /// Rebuild the text with only the formatting Spoke can also send.
    private static func format(_ source: BodyTypography.Attributes) -> DraftFormat {
        var result = DraftFormat()
        if let font = source[.font] as? NSFont {
            let traits = NSFontManager.shared.traits(of: font)
            result.set(.bold, to: traits.contains(.boldFontMask))
            result.set(.italic, to: traits.contains(.italicFontMask))
            result.font = DraftFormat.Face.allCases.first { $0.name == font.familyName }
            switch font.pointSize {
            case ..<11: result.size = 10
            case 24...: result.size = 26
            case 17...: result.size = 18
            default: break
            }
        }
        result.set(.underline, to: source[.underlineStyle] as? Int ?? 0 != 0)
        result.set(.strike, to: source[.strikethroughStyle] as? Int ?? 0 != 0)
        if let paragraph = source[.paragraphStyle] as? NSParagraphStyle {
            switch paragraph.alignment {
            case .center: result.alignment = .center
            case .right: result.alignment = .right
            default: break
            }
        }
        if let link = (source[.link] as? URL)?.absoluteString ?? source[.link] as? String {
            result.link = DraftFormat.destination(link)
        }
        if let rgb = rgb(source[.foregroundColor]), rgb != 0, rgb != 0xffffff { result.color = rgb }
        result.highlight = rgb(source[.backgroundColor])
        return result
    }

    private static func rgb(_ value: Any?) -> Int? {
        guard let color = (value as? NSColor)?.usingColorSpace(.sRGB), color.alphaComponent > 0 else { return nil }
        func byte(_ v: CGFloat) -> Int { Int((min(1, max(0, v)) * 255).rounded()) }
        return byte(color.redComponent) << 16 | byte(color.greenComponent) << 8 | byte(color.blueComponent)
    }
}

extension AttachmentLoader {
    /// Screenshot utilities can offer both PNG and TIFF. Prefer the PNG
    /// bytes. Convert TIFF-only clipboard images to a mail-friendly PNG.
    @Sendable static func clipboardPicture(_ bytes: Data, remaining: Int, limit: Int) async throws -> ComposeAttachment {
        try await Task.detached {
            let failure = AttachmentError.unreadable(name: "Pasted image")
            guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
                  let type = CGImageSourceGetType(source) as String?,
                  let imageType = UTType(type) else { throw failure }
            let data: Data, output: UTType
            if imageType == .tiff {
                guard let fields = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                      let width = fields[kCGImagePropertyPixelWidth] as? Int,
                      let height = fields[kCGImagePropertyPixelHeight] as? Int,
                      height > 0, width > 0, width <= 32_000_000 / height,
                      let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else { throw failure }
                let converted = NSMutableData()
                guard let target = CGImageDestinationCreateWithData(converted, UTType.png.identifier as CFString, 1, nil)
                    else { throw failure }
                CGImageDestinationAddImage(target, image, nil)
                guard CGImageDestinationFinalize(target) else { throw failure }
                data = converted as Data
                output = .png
            } else {
                guard [UTType.png, .jpeg, .gif].contains(imageType),
                      CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete else { throw failure }
                data = bytes
                output = imageType
            }
            guard let ext = output.preferredFilenameExtension, let mime = output.preferredMIMEType else { throw failure }
            let name = "Image.\(ext)"
            guard data.count <= remaining else { throw AttachmentError.tooLarge(name: name, limit: limit) }
            return ComposeAttachment(name: name, mime: mime, data: data.base64EncodedString())
        }.value
    }
}
#endif
