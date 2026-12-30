import SwiftUI

/// Measure the actual controls first. Resizing the window or showing the keyboard
/// moves just the illustration, without replacing the focused fields.
struct SignInPresentation: ViewModifier {
    let viewport: CGSize
    let firstAccount: Bool
    var width: CGFloat = 328
    var verticalPadding: CGFloat = 24
    @Environment(\.dynamicTypeSize) private var typeSize

    func body(content: Content) -> some View {
        let illustrate = firstAccount && !typeSize.isAccessibilitySize
        Layout(viewport: viewport, width: typeSize.isAccessibilitySize ? max(420, width) : width,
               verticalPadding: verticalPadding, illustrate: illustrate) {
            if illustrate {
                MailPreview().accessibilityHidden(true).allowsHitTesting(false)
            }
            content
        }
    }

    struct Arrangement: Equatable {
        let preview: CGRect
        let form: CGRect
        let size: CGSize

        init(viewport: CGSize, controls: CGSize, verticalPadding: CGFloat, illustrate: Bool) {
            let height = max(viewport.height, controls.height + 2 * verticalPadding)
            size = CGSize(width: viewport.width, height: height)
            let inset = min(160, max(40, viewport.width * 0.09))
            let previewX = inset + controls.width + max(44, viewport.width * 0.055)
            let remaining = viewport.width - previewX
            if illustrate && remaining >= 320 && viewport.height >= 420 && height == viewport.height {
                form = CGRect(origin: CGPoint(x: inset, y: (height - controls.height) / 2), size: controls)
                preview = CGRect(x: previewX, y: 0, width: remaining, height: height)
            } else {
                let space = viewport.height - controls.height - 2 * verticalPadding - 28
                let below = illustrate && space >= 152 ? min(space, viewport.width * 0.64, 370) : 0
                let top = (height - controls.height - (below > 0 ? below + 28 : 0)) / 2
                form = CGRect(origin: CGPoint(x: (viewport.width - controls.width) / 2, y: top), size: controls)
                preview = CGRect(x: 0, y: form.maxY + 28, width: viewport.width, height: below)
            }
        }
    }

    private struct Layout: SwiftUI.Layout {
        let viewport: CGSize
        let width: CGFloat
        let verticalPadding: CGFloat
        let illustrate: Bool

        private func arrangement(_ form: LayoutSubview) -> Arrangement {
            let proposed = min(width, max(0, viewport.width - 48))
            let measured = form.sizeThatFits(.init(width: proposed, height: nil))
            return Arrangement(viewport: viewport, controls: measured, verticalPadding: verticalPadding, illustrate: illustrate)
        }

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            guard let form = subviews.last else { return viewport }
            return arrangement(form).size
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
            guard let form = subviews.last else { return }
            let layout = arrangement(form)
            func place(_ view: LayoutSubview, in rect: CGRect) {
                view.place(at: CGPoint(x: bounds.minX + rect.midX, y: bounds.minY + rect.midY),
                           anchor: .center, proposal: .init(rect.size))
            }
            if illustrate { place(subviews[0], in: layout.preview) }
            place(form, in: layout.form)
        }
    }
}

/// These are the app screenshots that ship with the source. A preview never
/// opens a mailbox or needs a second copy of the mail engine.
private struct MailPreview: View {
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        GeometryReader { proxy in
            let w = proxy.size.width
            let h = proxy.size.height
            if w > 0 && h > 0 {
                let wide = h > w * 0.67
                let unit = min(w, h * (wide ? 1.12 : 2.05), 860)
                let desk = unit * (wide ? 1.35 : 1.06)
                let phone = unit * (wide ? 0.318 : 0.266)
                let y = h * (wide ? 0.465 : 0.63)
                let x = max(0, w - unit) * 0.5
                ZStack(alignment: .topLeading) {
                    RadialGradient(colors: [SignInStyle.coral.opacity(scheme == .dark ? 0.2 : 0.16), .clear],
                                   center: .center, startRadius: 0, endRadius: unit * 0.73)
                    Image("WelcomeInbox").resizable()
                        .frame(width: desk, height: desk * 1544 / 2432)
                        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .overlay { RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(.white.opacity(0.22)) }
                        .shadow(color: .black.opacity(0.22), radius: 20, y: 16)
                        .rotationEffect(.degrees(-4.6))
                        .position(x: x + unit * 0.10 + desk / 2, y: y)
                    Image("WelcomeThread").resizable()
                        .frame(width: phone, height: phone * 2338 / 1078)
                        .clipShape(RoundedRectangle(cornerRadius: phone * 0.135, style: .continuous))
                        .padding(phone * 0.022)
                        .background(.black, in: RoundedRectangle(cornerRadius: phone * 0.153, style: .continuous))
                        .overlay { RoundedRectangle(cornerRadius: phone * 0.153, style: .continuous)
                            .strokeBorder(.gray.opacity(0.85), lineWidth: 1.5) }
                        .shadow(color: .black.opacity(0.38), radius: 16, y: 12)
                        .rotationEffect(.degrees(6.6))
                        .position(x: x + unit * 0.25, y: y + unit * (wide ? 0.235 : 0.125))
                }
                .frame(width: w, height: h)
                .compositingGroup()
                .mask(LinearGradient(stops: [
                    .init(color: .clear, location: 0),
                    .init(color: .black, location: 0.09),
                    .init(color: .black, location: wide ? 0.77 : 0.67),
                    .init(color: .clear, location: 1)
                ], startPoint: .top, endPoint: .bottom))
            }
        }
        .clipped()
    }
}

struct SignInHeading: View {
    var introduction: ConnectionRoutes?
    var compact = false
    #if os(iOS)
    @State private var showingDemo = false
    #endif
    @ScaledMetric(relativeTo: .largeTitle) private var headline: CGFloat = 49
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        VStack(alignment: introduction != nil ? .leading : .center, spacing: compact ? 10 : 22) {
            #if os(iOS)
            if introduction != nil {
                ViewThatFits(in: .horizontal) {
                    HStack { brand.fixedSize(); Spacer(minLength: 12); demoButton.fixedSize() }
                    VStack(alignment: .leading, spacing: 6) { brand; demoButton }
                }
                .fullScreenCover(isPresented: $showingDemo) { DemoInbox() }
            } else {
                brand
            }
            #else
            brand
            #endif
            if let introduction {
                VStack(alignment: .leading, spacing: 14) {
                    if !compact && !typeSize.isAccessibilitySize {
                        let dot = Text(".").foregroundColor(SignInStyle.coral)
                        Text("Set up email\(dot)")
                            .font(.system(size: headline, weight: .bold))
                            .tracking(-headline * 0.045)
                            .minimumScaleFactor(0.65).lineLimit(2)
                            .accessibilityAddTraits(.isHeader)
                    }
                    Text(verbatim: introduction.supportedMail)
                        .font(.body).lineSpacing(3).foregroundStyle(MailColor.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .multilineTextAlignment(.leading)
            }
        }
        .frame(maxWidth: .infinity, alignment: introduction != nil ? .leading : .center)
    }

    private var brand: some View {
        HStack(spacing: 9) {
            Emblem().frame(width: 32, height: 32).accessibilityHidden(true)
            Text("Spoke").font(.title2.bold()).tracking(-0.6)
        }
        .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
    }

    #if os(iOS)
    private var demoButton: some View {
        Button { showingDemo = true } label: {
            Label("Demo", systemImage: "play.circle")
                .font(.subheadline.weight(.medium))
                .frame(minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain).foregroundStyle(MailColor.accent)
        .accessibilityLabel("Open demo inbox")
        .accessibilityHint("Explore two sample accounts without signing in.")
        .accessibilityIdentifier("setup.demo")
    }
    #endif
}

struct SignInStyle: ButtonStyle {
    static let coral = Color(red: 1, green: 0.404, blue: 0.282)
    static let tomato = Color(red: 0.824, green: 0.243, blue: 0.125)
    static let night = Color(red: 0.032, green: 0.032, blue: 0.035)

    var primary = false
    var welcome = false
    var secondary = false
    @Environment(\.isEnabled) private var enabled
    @Environment(\.colorSchemeContrast) private var contrast
    @State private var hovering = false

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        let active = hovering && enabled
        let surface = welcome ? Self.tomato.opacity(enabled ? 1 : 0.88)
            : primary ? (enabled ? MailColor.ink : MailColor.field)
            : configuration.isPressed ? MailColor.inboxPressed : active ? MailColor.inboxHover
            : secondary ? MailColor.sidebar : MailColor.raised
        configuration.label
            .foregroundStyle(welcome ? Color.white : !enabled ? MailColor.secondary : primary ? MailColor.paper : MailColor.ink)
            .background(surface, in: shape)
            .overlay {
                if (!primary && !secondary) || contrast == .increased || (secondary && active) {
                    shape.strokeBorder(MailColor.secondary.opacity(contrast == .increased ? 0.85 : active ? 0.6 : 0.33))
                }
                if welcome || (primary && enabled) {
                    shape.fill(Color.white.opacity(configuration.isPressed ? 0.18 : active ? 0.09 : 0))
                    if welcome { shape.strokeBorder(.white.opacity(enabled ? 0.24 : 0.1)) }
                }
            }
            .onHover { hovering = $0 }
    }
}
