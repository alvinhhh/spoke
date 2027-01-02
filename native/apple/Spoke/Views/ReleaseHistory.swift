import SwiftUI
import SpokeRust
#if os(macOS) && canImport(Sparkle)
import Sparkle
#endif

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
@MainActor
final class MacUpdates: NSObject, ObservableObject {
    static let shared = MacUpdates()
    @Published private(set) var available: String?
    @Published private(set) var ready = false
    @Published private(set) var automatic = false
    @Published private(set) var installOnQuit = false

    static var supported: Bool {
        #if canImport(Sparkle) && !SPOKE_BENCHMARK && !SPOKE_TEST_HOST && !SPOKE_CALLBACK_PROBE
        !MailRun.testHost && !MailRun.developmentStore && Bundle.main.bundleIdentifier == "org.spoke.mail.mac"
        #else
        false
        #endif
    }

    var action: String {
        guard let available else { return "Check for Updates…" }
        return ready ? "Restart to Update…" : "Update to \(available)…"
    }

    #if canImport(Sparkle)
    private lazy var controller = SPUStandardUpdaterController(startingUpdater: false,
        updaterDelegate: self, userDriverDelegate: self)
    private var started = false
    #endif

    func start() {
        #if canImport(Sparkle)
        guard Self.supported, !started else { return }
        started = true
        controller.startUpdater()
        readSettings()
        #endif
    }

    func check() {
        #if canImport(Sparkle)
        guard Self.supported else { return }
        start()
        controller.checkForUpdates(nil)
        #endif
    }

    func setAutomatic(_ on: Bool) {
        #if canImport(Sparkle)
        controller.updater.automaticallyChecksForUpdates = on
        readSettings()
        #endif
    }

    func setInstallOnQuit(_ on: Bool) {
        #if canImport(Sparkle)
        controller.updater.automaticallyDownloadsUpdates = on
        readSettings()
        #endif
    }

    private func readSettings() {
        #if canImport(Sparkle)
        automatic = controller.updater.automaticallyChecksForUpdates
        installOnQuit = controller.updater.automaticallyDownloadsUpdates
        #endif
    }
}

#if canImport(Sparkle)
extension MacUpdates: SPUUpdaterDelegate, SPUStandardUserDriverDelegate {
    nonisolated var supportsGentleScheduledUpdateReminders: Bool { true }

    nonisolated func standardUserDriverShouldHandleShowingScheduledUpdate(_ update: SUAppcastItem,
                                                             andInImmediateFocus immediateFocus: Bool) -> Bool {
        update.isCriticalUpdate
    }

    nonisolated func standardUserDriverWillHandleShowingUpdate(_ handleShowingUpdate: Bool, forUpdate update: SUAppcastItem,
                                                  state: SPUUserUpdateState) {
        let version = update.displayVersionString
        let downloaded = state.stage != .notDownloaded
        DispatchQueue.main.async {
            self.available = version
            self.ready = downloaded
        }
    }

    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem,
                 immediateInstallationBlock immediateInstallHandler: @escaping () -> Void) -> Bool {
        available = item.displayVersionString
        ready = true
        // Let Sparkle keep its normal scheduler and ask Spoke to quit through the draft and outbox checks.
        return false
    }

    nonisolated func standardUserDriverWillFinishUpdateSession() {
        DispatchQueue.main.async {
            self.available = nil
            self.ready = false
            self.readSettings()
        }
    }
}
#endif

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
