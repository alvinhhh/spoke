import AppKit
import CryptoKit
import Sparkle

// This test process can only generate a disposable key or request release information.
if CommandLine.arguments.count == 2 && CommandLine.arguments[1] == "--generate" {
    let key = Curve25519.Signing.PrivateKey()
    try Data(key.rawRepresentation.base64EncodedString().utf8).write(to: URL(fileURLWithPath: "seed"))
    print(key.publicKey.rawRepresentation.base64EncodedString())
    exit(0)
}

final class Probe: NSObject, SPUUpdaterDelegate {
    private var valid = false

    func updater(_ updater: SPUUpdater, didFindValidUpdate item: SUAppcastItem) {
        valid = item.versionString == "20" && item.displayVersionString == "1.0.10" &&
            (item.itemDescription?.contains("Keep drafts after an update.") == true) &&
            item.fileURL?.absoluteString == "https://github.com/alvinhhh/spoke/releases/download/v1.0.10/Spoke-mac-arm64.zip"
    }

    func updater(_ updater: SPUUpdater, didFinishUpdateCycleFor updateCheck: SPUUpdateCheck, error: Error?) {
        if let error {
            let issue = error as NSError
            print(issue.domain, issue.code)
            if let underlying = issue.userInfo[NSUnderlyingErrorKey] as? NSError {
                print(underlying.domain, underlying.code)
            }
            exit(8)
        }
        exit(valid ? 0 : 9)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.prohibited)
let observer = Probe()
let controller = SPUStandardUpdaterController(startingUpdater: false, updaterDelegate: observer,
                                              userDriverDelegate: nil)
let updater = controller.updater
do { try updater.start() } catch { print(error); exit(3) }
updater.checkForUpdateInformation()
DispatchQueue.main.asyncAfter(deadline: .now() + 12) { print("Probe timeout"); exit(4) }
RunLoop.main.run()
