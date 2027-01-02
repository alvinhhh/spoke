#if os(macOS)
import Combine
import Foundation
#if canImport(Sparkle)
import Sparkle
#endif

@MainActor
final class MacUpdates: NSObject, ObservableObject {
    static let shared = MacUpdates()
    @Published private(set) var available: String?
    @Published private(set) var ready = false
    @Published private(set) var automatic = false
    @Published private(set) var installOnQuit = false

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
#endif
