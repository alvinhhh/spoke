#if os(macOS)
import AppKit
import ImageIO

/// A run carries its editor choices independently of the fonts installed on
/// this Mac. Layout colors, spell checking and marked input never become mail.
private final class EditorStyle: NSObject, NSCopying {
    let format: DraftFormat
    init(_ format: DraftFormat) { self.format = format.at() }
    func copy(with zone: NSZone? = nil) -> Any { self }
    override var hash: Int { format.hashValue }
    override func isEqual(_ other: Any?) -> Bool { (other as? EditorStyle)?.format == format }
}

/// Undo owns the picture for as long as it can restore it. The rendered
/// preview is a thumbnail, so it cannot stand in for the original file.
private final class EditorPicture: NSTextAttachment {
    var original: ComposeAttachment?
}

@MainActor
enum BodyTypography {
    typealias Attributes = [NSAttributedString.Key: Any]
    private static let key = NSAttributedString.Key("SpokeDraftStyle")

    static func style(_ attributes: Attributes) -> DraftFormat {
        (attributes[key] as? EditorStyle)?.format ?? DraftFormat()
    }

    static func color(_ rgb: Int) -> NSColor {
        NSColor(srgbRed: CGFloat(rgb >> 16 & 255) / 255,
                green: CGFloat(rgb >> 8 & 255) / 255, blue: CGFloat(rgb & 255) / 255, alpha: 1)
    }

    static func attributes(_ format: DraftFormat) -> Attributes {
        let size: CGFloat = switch format.size {
        case 10: 12
        case 18: 21
        case 26: 30
        default: BodyEditor.fontSize
        }
        var font = format.font.flatMap { NSFont(name: $0.name, size: size) } ?? NSFont.systemFont(ofSize: size)
        if format.contains(.bold) { font = NSFontManager.shared.convert(font, toHaveTrait: .boldFontMask) }
        if format.contains(.italic) { font = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask) }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = 3
        paragraph.alignment = switch format.alignment {
        case .left: .left
        case .center: .center
        case .right: .right
        case nil: .natural
        }
        let quote = format.contains(.quote)
        paragraph.headIndent = CGFloat(format.indent ?? 0) * 24 + (quote ? 16 : 0)
        paragraph.firstLineHeadIndent = paragraph.headIndent
        var attributes: Attributes = [
            .font: font, .paragraphStyle: paragraph,
            .foregroundColor: format.color.map(color) ?? (format.link != nil ? .linkColor : ComposerStyle.native(quote ? MailColor.secondary : MailColor.ink))
        ]
        if format.at() != DraftFormat() { attributes[key] = EditorStyle(format) }
        if format.contains(.underline) || format.link != nil { attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue }
        if format.contains(.strike) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
        if let background = format.highlight { attributes[.backgroundColor] = color(background) }
        if format.contains(.italic) && !NSFontManager.shared.traits(of: font).contains(.italicFontMask) {
            attributes[.obliqueness] = 0.18
        }
        return attributes
    }

    /// Bound the preview size without recompressing the file that will be sent.
    static func preview(_ attachment: ComposeAttachment) -> NSTextAttachment? {
        guard ["image/jpeg", "image/png", "image/gif"].contains(attachment.mime),
              let data = Data(base64Encoded: attachment.data),
              let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                        kCGImageSourceCreateThumbnailWithTransform: true,
                                        kCGImageSourceThumbnailMaxPixelSize: 840]
        guard let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let scale = min(1, 300 / CGFloat(cg.width), 240 / CGFloat(cg.height))
        let image = NSImage(cgImage: cg, size: NSSize(width: CGFloat(cg.width) * scale, height: CGFloat(cg.height) * scale))
        image.accessibilityDescription = attachment.name
        let part = EditorPicture()
        part.original = attachment
        part.attachmentCell = NSTextAttachmentCell(imageCell: image)
        return part
    }

    /// A missing thumbnail must not remove an attachment on the next edit.
    private static func placeholder(_ file: ComposeAttachment) -> NSTextAttachment {
        let part = EditorPicture()
        part.original = file
        part.attachmentCell = NSTextAttachmentCell(textCell: "[\(file.name)]")
        return part
    }

    static func paint(_ storage: NSTextStorage, runs: [DraftFormat], files: [ComposeAttachment]) {
        storage.beginEditing()
        defer { storage.endEditing() }
        storage.setAttributes(attributes(DraftFormat()), range: NSRange(location: 0, length: storage.length))
        var images: [Int: NSTextAttachment] = [:]
        for run in runs {
            guard run.start >= 0, run.start <= storage.length,
                  run.length > 0, run.length <= storage.length - run.start else { continue }
            var attributes = attributes(run)
            if let index = run.image, files.indices.contains(index) {
                if images[index] == nil { images[index] = preview(files[index]) ?? placeholder(files[index]) }
                attributes[.attachment] = images[index]
            }
            storage.setAttributes(attributes, range: run.range)
        }
    }

    static func runs(_ storage: NSAttributedString) -> [DraftFormat] {
        var result: [DraftFormat] = []
        let whole = NSRange(location: 0, length: storage.length)
        storage.enumerateAttribute(key, in: whole) { value, range, _ in
            guard let style = (value as? EditorStyle)?.format else { return }
            if style.image == nil {
                result.append(style.at(range))
            } else {
                // AppKit can merge equal neighboring attachments into one run.
                for position in range.location..<NSMaxRange(range) where
                    (storage.string as NSString).character(at: position) == 0xfffc {
                    result.append(style.at(NSRange(location: position, length: 1)))
                }
            }
        }
        return result
    }

    static func photos(_ storage: NSAttributedString, runs: [DraftFormat]) -> [Int: ComposeAttachment] {
        var images: [Int: ComposeAttachment] = [:]
        for run in runs where run.image != nil {
            let picture = storage.attribute(.attachment, at: run.start, effectiveRange: nil) as? EditorPicture
            images[run.start] = picture?.original
        }
        return images
    }

    static func applying(_ update: (inout DraftFormat) -> Void, to text: NSAttributedString) -> NSAttributedString {
        let result = NSMutableAttributedString(attributedString: text)
        text.enumerateAttributes(in: NSRange(location: 0, length: text.length)) { old, range, _ in
            var format = style(old)
            let image = format.image
            update(&format)
            format.image = image
            var attributes = attributes(format)
            attributes[.attachment] = old[.attachment]
            result.setAttributes(attributes, range: range)
        }
        return result
    }
}
#endif
