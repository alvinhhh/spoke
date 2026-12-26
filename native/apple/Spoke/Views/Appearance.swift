import SwiftUI

enum MailColor {
    static let paper = adaptive(0xFFFEFC, 0x191A1B)
    static let secondary = adaptive(0x686966, 0xA6A8A7)
    static let focus = adaptive(0xB3402E, 0xFF9077)
    static let work = adaptive(0x355F68, 0x94C8D3)
    static let personal = adaptive(0x7F5433, 0xE5BC94)
    static let field = adaptive(0xF4F3F0, 0x252627)
    static let fieldHint = adaptive(0x686966, 0xA6A8A7)
    static let sidebar = adaptive(0xF7F7F5, 0x1F2021)
    static let inboxSelection = adaptive(0xEAE9E5, 0x343737)
    static let searchHighlight = adaptive(0xF7E6AF, 0x684E1D)
    static let selected = adaptive(0xEEEBE5, 0x303131)
    static let line = adaptive(0xE4E2DD, 0x363838)
    static let read = adaptive(0x484A48, 0xCCCFCD)
    static let ink = adaptive(0x202220, 0xF6F6F2)
    static let muted = adaptive(0x60625F, 0xA0A29F)
    static let flag = adaptive(0xB26E00, 0xEEC069)

    private static func adaptive(_ day: UInt32, _ night: UInt32) -> Color {
        func component(_ n: UInt32, _ shift: Int) -> CGFloat { CGFloat((n >> shift) & 255) / 255 }
        #if os(macOS)
        return Color(nsColor: NSColor(name: nil) { appearance in
            let c = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua ? night : day
            return NSColor(srgbRed: component(c, 16), green: component(c, 8), blue: component(c, 0), alpha: 1)
        })
        #else
        return Color(uiColor: UIColor { traits in
            let c = traits.userInterfaceStyle == .dark ? night : day
            return UIColor(red: component(c, 16), green: component(c, 8), blue: component(c, 0), alpha: 1)
        })
        #endif
    }
}

struct RowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Color.primary.opacity(0.08) : .clear, in: RoundedRectangle(cornerRadius: 6))
    }
}

struct TouchTarget: ViewModifier {
    func body(content: Content) -> some View {
        #if os(iOS)
        content.frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        #else
        content.contentShape(Rectangle())
        #endif
    }
}
extension View {
    func touchTarget() -> some View { modifier(TouchTarget()) }

    /// Language-specific hyphens can look like part of a wrapped address.
    /// ISO 639 zxx keeps the original text intact for selection and VoiceOver.
    func mailAddressLayout() -> some View {
        typesettingLanguage(Locale.Language(identifier: "zxx"))
    }
}
