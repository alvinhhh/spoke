#if os(macOS)
import AppKit

/// A cut and paste inside one editor keeps its inline photos. Only a ticket
/// goes on the pasteboard for that representation, never the original files.
@MainActor
final class BodyClipboard {
    private static let local = NSPasteboard.PasteboardType("org.spoke.mail.composer-selection")
    static let types: [NSPasteboard.PasteboardType] = [local, .rtf, .string]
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
#endif
