import XCTest
@testable import Spoke

final class ProviderAccessTests: XCTestCase {
    private func account(_ provider: MailProvider, sample: Bool = false) -> MailAccount {
        MailAccount(id: "account", provider: provider, email: "a+test@example.org",
                    name: "https://example.org", aliases: [], signature: "", sample: sample)
    }

    func testOnlyTheProvidersOwnAccessPagesAreOffered() {
        let google = ProviderAccess.destinations(for: account(.gmail))
        let microsoft = ProviderAccess.destinations(for: account(.graph))
        XCTAssertEqual(google.map(\.rawValue), ["https://myaccount.google.com/linkedapps"])
        XCTAssertEqual(microsoft.map(\.rawValue), [
            "https://myapplications.microsoft.com/", "https://account.live.com/consent/Manage"
        ])
        for link in google + microsoft {
            XCTAssertNotNil(URL(string: link.rawValue))
        }
        for provider in [MailProvider.imap, .pop3] {
            XCTAssertTrue(ProviderAccess.destinations(for: account(provider)).isEmpty)
            XCTAssertTrue(ProviderAccess.removalMessage(for: account(provider)).contains("app password"))
        }
        for provider in [MailProvider.gmail, .graph, .imap, .pop3] {
            XCTAssertTrue(ProviderAccess.destinations(for: account(provider, sample: true)).isEmpty)
            let explanation = ProviderAccess.removalMessage(for: account(provider))
            XCTAssertTrue(explanation.contains("a+test@example.org"))
            XCTAssertTrue(explanation.contains("Outbox"))
            XCTAssertTrue(explanation.contains("Image history"))
        }
    }
}
