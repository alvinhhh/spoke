import SwiftUI

enum MailColor {
    static let paper = adaptive(0xFFFFFF, 0x202124)
    static let ink = adaptive(0x202125, 0xF4F4F5)
    static let read = adaptive(0x45474E, 0xD0D1D5)
    static let secondary = adaptive(0x686B74, 0xA4A6AF)
    static let muted = adaptive(0x5C6069, 0xB6B8C1)
    static let accent = adaptive(0xB53C22, 0xFFA38B)
    static let accentInk = adaptive(0xFFFFFF, 0x36170F)
    static let wash = adaptive(0xFCEDE7, 0x4B3430)
    static let focus = accent
    static let work = adaptive(0x336277, 0x98CDE2)
    static let personal = adaptive(0x765184, 0xD1B5EA)
    static let field = adaptive(0xF2F3F5, 0x303136)
    static let fieldHint = adaptive(0x60636B, 0xAFB1BA)
    static let sidebar = adaptive(0xF7F7F8, 0x18191C)
    static let raised = adaptive(0xFFFFFF, 0x292A2E)
    static let inboxSelection = adaptive(0xEDEEF2, 0x383A41)
    static let unread = adaptive(0xE35333, 0xFF8769)
    static let searchHighlight = adaptive(0xF7E6AF, 0x684E1D)
    static let selected = inboxSelection
    static let inboxHover = adaptive(0xF6F6F7, 0x2A2B30)
    static let inboxPressed = adaptive(0xE9EAED, 0x36373C)
    #if os(macOS)
    static let danger = adaptive(0xA5222B, 0xFFA29D)
    static let inboxSelectedHover = adaptive(0xE7E8EE, 0x41434B)
    static let inboxSelectedPressed = adaptive(0xDCDDDF, 0x494C54)
    #endif
    static let line = adaptive(0xE5E5E8, 0x38393F)
    static let flag = adaptive(0xB47610, 0xEEC069)

    #if os(iOS)
    static let portraitBackgrounds = [
        adaptive(0xDFEDEB, 0x274644), adaptive(0xE6EAF6, 0x333952),
        adaptive(0xEDE9F2, 0x423A50), adaptive(0xE7ECF0, 0x34404B)
    ]
    #endif

    fileprivate static func adaptive(_ day: UInt32, _ night: UInt32) -> Color {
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

/// The same address gets the same color in the thread and the contact pane.
struct ContactPortrait: View {
    let name: String
    let address: String
    let size: CGFloat

    private static let colors: [(Color, Color)] = [
        (MailColor.adaptive(0xF9E2D6, 0x51342C), MailColor.adaptive(0x883F21, 0xFFC5A6)),
        (MailColor.adaptive(0xDFE8FA, 0x293951), MailColor.adaptive(0x345589, 0xB8D2FF)),
        (MailColor.adaptive(0xE8E2F7, 0x423651), MailColor.adaptive(0x63498E, 0xDDC7FF)),
        (MailColor.adaptive(0xDCEFE7, 0x23423D), MailColor.adaptive(0x276452, 0xAAE4CD)),
        (MailColor.adaptive(0xF8DFE6, 0x513040), MailColor.adaptive(0x923953, 0xF9BBD1))
    ]

    static func initials(_ name: String, address: String) -> String {
        let words = name.split(whereSeparator: \.isWhitespace)
        guard let first = words.first, !name.contains("@") else {
            return String(address.prefix(1)).uppercased()
        }
        let last = words.dropFirst().last.map { String($0.prefix(1)) } ?? ""
        return (String(first.prefix(1)) + last).uppercased()
    }

    var body: some View {
        let index = (address.isEmpty ? name : address).lowercased().utf8.reduce(0) {
            ($0 * 31 + Int($1)) % Self.colors.count
        }
        let colors = Self.colors[index]
        Text(verbatim: Self.initials(name, address: address))
            .font(.system(size: size * 0.37, weight: .semibold, design: .rounded))
            .lineLimit(1).minimumScaleFactor(0.6)
            .foregroundStyle(colors.1).padding(.horizontal, size * 0.12)
            .frame(width: size, height: size)
            .background(colors.0, in: Circle())
            .accessibilityHidden(true)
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
