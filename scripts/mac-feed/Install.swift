import AppKit
import Sparkle

extension MacUpdates {
    static var supported: Bool {
        guard let id = Bundle.main.bundleIdentifier, id.hasPrefix("org.spoke.feed-test."),
              let feed = Bundle.main.object(forInfoDictionaryKey: "SUFeedURL") as? String,
              let url = URL(string: feed) else { return false }
        return url.scheme == "http" && url.host == "127.0.0.1"
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: Error) {
        var next: NSError? = error as NSError
        while let issue = next {
            print(issue.domain, issue.code, issue.localizedDescription)
            next = issue.userInfo[NSUnderlyingErrorKey] as? NSError
        }
        exit(2)
    }
}

@main
@MainActor
final class Install: NSObject, NSApplicationDelegate {
    private let updates = MacUpdates.shared
    private let draft = Bundle.main.bundleURL.deletingLastPathComponent().appendingPathComponent("draft")
    private var canceled = false

    static func main() {
        guard MacUpdates.supported else { exit(3) }
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        let delegate = Install()
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        if Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String == "20" {
            guard (try? String(contentsOf: draft, encoding: .utf8)) == "Example draft" else { exit(4) }
            print("Reopened draft")
            exit(0)
        }
        updates.start()
        guard updates.automatic, updates.installOnQuit else { exit(5) }
        Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { timer in
            MainActor.assumeIsolated {
                guard self.updates.ready else { return }
                timer.invalidate()
                NSApp.terminate(nil)
            }
        }
    }

    // AppKit must be able to finish a pending quit asynchronously, including a refusal.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard updates.ready, updates.available == "1.0.10", updates.action == "Restart to Update…" else { exit(6) }
        Task { @MainActor in
            if !canceled {
                canceled = true
                sender.reply(toApplicationShouldTerminate: false)
                print("Canceled quit")
                Timer.scheduledTimer(withTimeInterval: 0.2, repeats: false) { _ in
                    MainActor.assumeIsolated { sender.terminate(nil) }
                }
            } else {
                do { try "Example draft".write(to: draft, atomically: true, encoding: .utf8) }
                catch { print(error); exit(7) }
                sender.reply(toApplicationShouldTerminate: true)
            }
        }
        return .terminateLater
    }
}
