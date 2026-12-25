import Foundation
import Security

// Run in a separate process so each launch gets the actual static mode and
// command line. Do not perform any operation on a credential-enabled host.
@main
struct LaunchIsolation {
    static func main() {
        #if SPOKE_SAMPLE
        precondition(MailRun.sample)
        #elseif SPOKE_TEST_HOST
        precondition(MailRun.testHost && !MailRun.sample && !MailRun.needsChoice)
        #elseif SPOKE_BENCHMARK
        precondition(!MailRun.sample && !MailRun.needsChoice)
        #else
        let hasSampleFlag = CommandLine.arguments.dropFirst().contains { ["--fresh-sample", "--sample"].contains($0) }
        precondition(hasSampleFlag == MailRun.sample && hasSampleFlag != MailRun.needsChoice)
        #endif
        checkRefusals()
        if MailRun.needsChoice {
            precondition(MailRun.choose(sample: true) && MailRun.sample)
            checkRefusals()
        }
        precondition(!MailRun.choose(sample: false) && !MailRun.usesCredentials)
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
