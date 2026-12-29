import SwiftUI

/// Recheck on return from the device sheet, on account changes and when
/// Settings becomes active again. Never keep a previous store's result.
struct PairingVisibility: ViewModifier {
    @Environment(Workspace.self) private var model
    @Environment(\.scenePhase) private var phase
    @Binding var visible: Bool
    let presented: Bool

    private struct Request: Equatable {
        let center: ObjectIdentifier?
        let canPair: Bool
        let active: Bool
    }

    func body(content: Content) -> some View {
        let center = model.pairing
        #if os(macOS)
        // The Mac uses only the text approved on the phone.
        let canPair = true
        #else
        let canPair = model.accounts.contains { !Endpoint.localOnly($0) }
        #endif
        let request = Request(center: center.map(ObjectIdentifier.init),
                              canPair: canPair,
                              active: phase == .active && !presented)
        content.task(id: request) {
            guard let center else { visible = false; return }
            guard request.active else { return }
            let show = await center.shouldShowSettings(canPair: request.canPair)
            if !Task.isCancelled && center === model.pairing { visible = show }
        }
    }
}

/// The sheet for everything about pairing. A computer has phones, and a phone has one computer.
struct PairingSettings: View {
    #if os(macOS)
    static let menuTitle = "Paired phones…"
    #else
    static let menuTitle = "Paired computer…"
    #endif

    let center: PairingCenter
    /// Only a phone asks about these. A computer never reads mail for pairing.
    let accounts: [MailAccount]

    var body: some View {
        #if os(macOS)
        DeskPairingView(center: center)
        #else
        PhonePairingView(center: center, accounts: accounts).id(accounts)
        #endif
    }
}

/// Which device it is. The other side chose the name, so the end of its ID always goes with it.
struct DeviceName: View {
    let device: Pairing.Device

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(verbatim: device.name).fontWeight(.medium)
            Text(verbatim: device.tag).font(.callout.monospaced()).foregroundStyle(MailColor.secondary)
        }
        .accessibilityElement()
        .accessibilityLabel(Text(verbatim: device.name + ", ID ") + Text(verbatim: device.tag).speechSpellsOutCharacters())
    }
}

/// Everything in a request, word for word and without a line limit.
struct BriefView: View {
    let brief: Pairing.Brief

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            part("Instructions", brief.instruction.isEmpty ? "None" : brief.instruction)
            ForEach(Array(brief.excerpts.enumerated()), id: \.offset) { _, excerpt in
                part(excerpt.mine ? "Sent message" : "Received message", excerpt.text)
            }
        }
    }

    private func part(_ title: String, _ text: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Text(verbatim: text.visibleText).font(.callout).textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 10)
                .overlay(alignment: .leading) { Rectangle().fill(MailColor.line).frame(width: 2) }
        }
    }
}

/// Something that takes a while, and a way out of it.
struct PairingWait: View {
    let text: String
    var stop = "Cancel"
    /// Nil if it can't be stopped any more.
    let onStop: (() -> Void)?

    var body: some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text(verbatim: text).font(.callout)
            Spacer(minLength: 8)
            if let onStop { Button(stop, action: onStop).buttonStyle(.bordered).touchSized() }
        }
    }
}

extension ComposerNotice where Trailing == EmptyView {
    init(_ notice: Pairing.Notice) {
        self.init(symbol: notice.isProblem ? "exclamationmark.triangle" : "info.circle", text: notice.text, isProblem: notice.isProblem)
    }
}

extension View {
    /// Bordered buttons are smaller than a touch target unless they are large.
    func touchSized() -> some View {
        #if os(iOS)
        controlSize(.large)
        #else
        self
        #endif
    }

    /// For the explanation below something.
    func quiet() -> some View {
        font(.callout).foregroundStyle(MailColor.secondary).fixedSize(horizontal: false, vertical: true)
    }

    /// Has VoiceOver say this when it changes. Only for Spoke's own words, never for mail.
    func announcing(_ text: String?) -> some View {
        onChange(of: text) { if let text { AccessibilityNotification.Announcement(text).post() } }
    }
}
