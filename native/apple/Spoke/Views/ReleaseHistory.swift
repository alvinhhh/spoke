import SwiftUI
import SpokeRust

struct ReleaseHistory: View {
    struct Entry: Decodable, Identifiable {
        let version: String
        let date: String
        let changes: [String]
        var id: String { version }
    }

    static let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? ""
    static let seenKey = "lastViewedReleaseNotes"
    static let all = URL(string: "https://github.com/alvinhhh/spoke/releases")!

    static func bundled() -> [Entry] {
        struct History: Decodable { let releases: [Entry] }
        guard let reply = spoke_updates(#"{"action":"history"}"#) else { return [] }
        defer { spoke_free(reply) }
        return (try? JSONDecoder().decode(History.self, from: Data(String(cString: reply).utf8)))?.releases ?? []
    }

    @Environment(\.dismiss) private var dismiss
    @AppStorage(ReleaseHistory.seenKey) private var lastSeen = ""
    @State private var notes = ReleaseHistory.bundled()

    var body: some View {
        SheetFrame("What’s New", done: { dismiss() }) {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    ForEach(notes) { entry in
                        VStack(alignment: .leading, spacing: 10) {
                            HStack(alignment: .firstTextBaseline) {
                                Text(verbatim: "Spoke \(entry.version)").font(.headline)
                                    .accessibilityAddTraits(.isHeader)
                                Spacer()
                                Text(verbatim: entry.date).font(.caption).foregroundStyle(.secondary)
                            }
                            ForEach(Array(entry.changes.enumerated()), id: \.offset) { _, text in
                                HStack(alignment: .firstTextBaseline, spacing: 9) {
                                    Text("•").foregroundStyle(MailColor.accent).accessibilityHidden(true)
                                    Text(verbatim: text).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                        Divider()
                    }
                    Link("All releases on GitHub", destination: Self.all)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
            }
        }
        .onAppear { if !notes.isEmpty { lastSeen = Self.version } }
    }
}

#if os(macOS)
extension MacUpdates {
    static var supported: Bool {
        #if canImport(Sparkle) && !SPOKE_BENCHMARK && !SPOKE_TEST_HOST && !SPOKE_CALLBACK_PROBE
        !MailRun.testHost && !MailRun.developmentStore && Bundle.main.bundleIdentifier == "org.spoke.mail.mac"
        #else
        false
        #endif
    }
}

struct DesktopUpdates: View {
    @ObservedObject private var updates = MacUpdates.shared
    @State private var history = false

    var body: some View {
        SettingsGroup("Spoke \(ReleaseHistory.version)") {
            if MacUpdates.supported {
                Toggle("Check for updates automatically",
                       isOn: Binding(get: { updates.automatic }, set: updates.setAutomatic))
                if updates.automatic {
                    Toggle("Download and install when Spoke quits",
                           isOn: Binding(get: { updates.installOnQuit }, set: updates.setInstallOnQuit))
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 16) { actions }.fixedSize()
                VStack(alignment: .leading, spacing: 8) { actions }
            }
        }
        .toggleStyle(LayoutSwitch())
        .sheet(isPresented: $history) { ReleaseHistory() }
    }

    @ViewBuilder private var actions: some View {
        if MacUpdates.supported {
            Button(updates.action) { updates.check() }
                .accessibilityIdentifier("updates.check")
        }
        Button("What’s New") { history = true }.accessibilityIdentifier("updates.history")
    }
}
#endif
