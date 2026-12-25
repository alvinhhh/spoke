import XCTest
@testable import Spoke

@MainActor
final class AddressChangeTests: XCTestCase {
    private let offer = AddressChange(accountId: "work", previousAddress: "a@work.example",
                                      newAddress: "b@work.example", challenge: "one-decision", expiresAt: 100)
    private let time = Date(timeIntervalSince1970: 99)
    private func account(_ id: String = "work", provider: MailProvider = .graph,
                         email: String = "a@work.example", sample: Bool = false) -> MailAccount {
        MailAccount(id: id, provider: provider, email: email, name: "Example", aliases: [], signature: "", sample: sample)
    }

    func testOnlyCurrentVerifiedMailboxCanReview() async {
        XCTAssertTrue(offer.matches(account(), at: time))
        XCTAssertTrue(offer.matches(account(provider: .gmail), at: time))
        XCTAssertFalse(offer.matches(account("other"), at: time))
        XCTAssertFalse(offer.matches(account(email: "b@work.example"), at: time))
        XCTAssertFalse(offer.matches(account(sample: true), at: time))
        XCTAssertFalse(offer.matches(account(provider: .pop3), at: time))
        XCTAssertFalse(offer.matches(account(provider: .imap), at: time))
        XCTAssertFalse(offer.matches(account(), at: Date(timeIntervalSince1970: 100)))
    }

    func testConfirmBindsBothDisplayedAddressesAndTheDecision() async throws {
        let bytes = try JSONEncoder().encode(offer.request)
        let fields = try JSONDecoder().decode([String: String].self, from: bytes)
        XCTAssertEqual(fields, [
            "op": "confirmAddress", "accountId": offer.accountId, "previousAddress": offer.previousAddress,
            "newAddress": offer.newAddress, "challenge": offer.challenge,
        ])
    }
}
