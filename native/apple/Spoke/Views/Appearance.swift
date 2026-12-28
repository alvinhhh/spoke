import SwiftUI

enum MailColor {
    static let paper = adaptive(0xFFFFFF, 0x16191D)
    static let ink = adaptive(0x202630, 0xF1F4F7)
    static let read = adaptive(0x3D4854, 0xD0D7DD)
    static let secondary = adaptive(0x626D79, 0xA6B1BC)
    static let muted = adaptive(0x576574, 0xB5C0CA)
    static let accent = adaptive(0x12665F, 0x87D8C9)
    static let accentInk = adaptive(0xFFFFFF, 0x102F2E)
    static let wash = adaptive(0xE4F1EF, 0x203F3E)
    static let focus = accent
    static let work = adaptive(0x3C646E, 0x9ACCD2)
    static let personal = adaptive(0x65597C, 0xC9BCE7)
    static let field = adaptive(0xEFF3F6, 0x252B31)
    static let fieldHint = adaptive(0x5B6978, 0xABB6C1)
    static let sidebar = adaptive(0xF6F8FA, 0x1C2025)
    static let inboxSelection = wash
    static let searchHighlight = adaptive(0xF7E6AF, 0x684E1D)
    static let selected = wash
    #if os(macOS)
    static let danger = adaptive(0xA5222B, 0xFFA29D)
    static let inboxHover = adaptive(0xF3F5F7, 0x22282E)
    static let inboxPressed = adaptive(0xE7ECF0, 0x303840)
    static let inboxSelectedHover = adaptive(0xDAEBE8, 0x284946)
    static let inboxSelectedPressed = adaptive(0xCEE3DF, 0x315651)
    #endif
    static let line = adaptive(0xE4E9EE, 0x343B44)
    static let flag = adaptive(0xB47610, 0xEEC069)

    #if os(iOS)
    static let portraitBackgrounds = [
        adaptive(0xDFEDEB, 0x274644), adaptive(0xE6EAF6, 0x333952),
        adaptive(0xEDE9F2, 0x423A50), adaptive(0xE7ECF0, 0x34404B)
    ]
    #endif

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

#if os(macOS)
private struct SplitInboxPressedKey: PreferenceKey {
    static let defaultValue = false

    static func reduce(value: inout Bool, nextValue: () -> Bool) {
        value = nextValue() || value
    }
}

/// Buttons keep their own actions; only their visual press state reaches the row.
struct SplitInboxRowPress: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .preference(key: SplitInboxPressedKey.self, value: configuration.isPressed)
    }
}

struct SplitInboxRowSurface: ViewModifier {
    let selected: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var hovered = false
    @State private var pressed = false

    private enum Phase: Equatable {
        case idle, hover, press, selected, selectedHover, selectedPress

        var color: Color {
            switch self {
            case .idle: return .clear
            case .hover: return MailColor.inboxHover
            case .press: return MailColor.inboxPressed
            case .selected: return MailColor.selected
            case .selectedHover: return MailColor.inboxSelectedHover
            case .selectedPress: return MailColor.inboxSelectedPressed
            }
        }
    }

    private var phase: Phase {
        if selected { return pressed ? .selectedPress : hovered ? .selectedHover : .selected }
        return pressed ? .press : hovered ? .hover : .idle
    }

    func body(content: Content) -> some View {
        content
            .background {
                RoundedRectangle(cornerRadius: 9)
                    .fill(phase.color)
                    .animation(reduceMotion ? nil : .easeOut(duration: pressed ? 0.06 : 0.14), value: phase)
                    .allowsHitTesting(false)
            }
            .onHover { inside in
                if hovered != inside { hovered = inside }
            }
            .onPreferenceChange(SplitInboxPressedKey.self) { value in
                if pressed != value { pressed = value }
            }
            .onDisappear {
                hovered = false
                pressed = false
            }
    }
}
#endif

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
