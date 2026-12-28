import Foundation
import Security

// Run in a separate process so each launch gets the actual static mode and
// command line. Do not perform any operation on a credential-enabled host.
@main
struct LaunchIsolation {
    static func main() {
        if MailRun.sampleRequested(arguments: CommandLine.arguments, identifier: nil) {
            precondition(!MailRun.usesCredentials && !MailRun.needsChoice && !MailRun.openSaved())
            checkRefusals()
            return
        }
        #if SPOKE_TEST_HOST || SPOKE_BENCHMARK
        precondition(!MailRun.needsChoice && !MailRun.openSaved())
        checkRefusals()
        #elseif SPOKE_DEVELOPMENT || SPOKE_LOCAL_MAC
        precondition(MailRun.cacheFolder == "Development" && !KeyVault.useDataProtection)
        precondition(MailRun.needsChoice && !MailRun.usesCredentials)
        checkRefusals()
        precondition(MailRun.openSaved() && !MailRun.openSaved() && MailRun.usesCredentials)
        print("Local Mac waits for an explicit request to open mail")
        #else
        precondition(MailRun.usesCredentials && !MailRun.needsChoice)
        precondition(MailRun.cacheFolder == "Mail" && KeyVault.useDataProtection)
        print("Distribution uses the data protection keychain and release cache")
        #endif
    }

    static func checkRefusals() {
        precondition(!MailRun.usesCredentials)
        let operations: [() throws -> Void] = [
            { _ = try KeyVault.rootKey(createIfMissing: false) },
            { _ = try KeyVault.rootKey(createIfMissing: true) },
            { _ = try KeyVault.load(accountId: "synthetic") },
            { try KeyVault.store(accountId: "synthetic", value: Data([1])) },
            { try KeyVault.remove(accountId: "synthetic") },
            { _ = try KeyVault.system.leftovers(keeping: []) },
            { _ = try KeyVault.system.endpointKeys() }
        ]
        for operation in operations {
            do { try operation(); fatalError("Credential access should be disabled") }
            catch KeyVault.Failure.keychain(errSecInteractionNotAllowed) {}
            catch { fatalError("Unexpected credential response") }
        }
        print("\(operations.count) credential operations refused before opening the installation directory")
    }
}
