import SwiftUI

enum MailColor {
    static let secondary = adaptive(0x535F67, 0xB4BFC1)
    static let personal = adaptive(0x3D569E, 0xA8BFFF)
    static let field = adaptive(0xEDF1F2, 0x2C3034)
    static let fieldHint = adaptive(0x52616A, 0xB9C3C6)
    static let sidebar = adaptive(0xF4F7F7, 0x191D20)
    static let selected = adaptive(0xDDF1EE, 0x19393B)
    static let line = adaptive(0xDFE6E7, 0x363D40)
    static let flag = adaptive(0xA45800, 0xFAC16C)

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
}
