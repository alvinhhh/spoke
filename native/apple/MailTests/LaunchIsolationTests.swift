import Security
import XCTest
@testable import Spoke

@MainActor
final class LaunchIsolationTests: XCTestCase {
    func testStartingAHostedWindowDoesNotOpenTheMailStore() async {
        guard MailRun.testHost, !MailRun.usesCredentials else {
            XCTFail("An app test must be isolated from installed accounts")
            return
        }
        let mail = Workspace()
        await mail.start()
        await mail.start(background: true)
        XCTAssertNil(mail.engine)
        XCTAssertTrue(mail.accounts.isEmpty)
        XCTAssertNil(mail.failure)
    }

    func testLegacyAndCurrentSampleLaunchesUseTheSameIsolation() async {
        for option in ["--sample", "--fresh-sample"] {
            XCTAssertTrue(MailRun.sampleRequested(arguments: ["Spoke", option], identifier: "org.spoke.mail.mac"))
        }
        XCTAssertTrue(MailRun.sampleRequested(arguments: ["Spoke"], identifier: "org.spoke.mail.sample"))
        XCTAssertFalse(MailRun.sampleRequested(arguments: ["Spoke"], identifier: "org.spoke.mail.mac"))
    }

    func testStoreChoiceCannotEscalateOrSwitchAfterOpening() {
        for chooseSample in [true, false] {
            var choice = MailRun.StoreChoice.ask
            XCTAssertTrue(choice.choose(sample: chooseSample))
            XCTAssertFalse(choice.choose(sample: !chooseSample))
            XCTAssertEqual(choice, chooseSample ? .sample : .saved)
        }
        var test = MailRun.StoreChoice.isolated
        XCTAssertFalse(test.choose(sample: false))
        XCTAssertFalse(MailRun.choose(sample: false))
        XCTAssertFalse(MailRun.usesCredentials)
    }

    func testTestHostCannotReadOrCreateAnInstallationKey() throws {
        guard MailRun.testHost, !MailRun.usesCredentials else {
            XCTFail("Test host could reach the system keychain")
            return
        }
        for create in [true, false] {
            XCTAssertThrowsError(try KeyVault.rootKey(createIfMissing: create)) { error in
                guard case KeyVault.Failure.keychain(errSecInteractionNotAllowed) = error else {
                    XCTFail("Expected refusal before looking for an installation marker")
                    return
                }
            }
        }
    }
}
