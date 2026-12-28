import Foundation
import XCTest
@testable import Spoke

@MainActor
final class DeliveryTrackingTests: XCTestCase {
    private func account(sample: Bool) -> MailAccount {
        .init(id: "work", provider: .gmail, email: "work@example.test", name: "Work",
              aliases: [], signature: "", sample: sample)
    }

    func testSettingAnImageServiceNeverTurnsOnTracking() {
        let initial = DeliveryTracking.Selection(accountId: "work", sample: false, origin: nil,
                                                pixel: false, receipt: true)
        var form = DeliveryTracking.Preferences(initial)
        XCTAssertFalse(form.changed)
        for address in [" ", "h", "https://", "https://images.example.org"] {
            form.address = address
            XCTAssertFalse(form.pixel)
            XCTAssertTrue(form.receipt)
        }
        XCTAssertTrue(form.changed)
        XCTAssertTrue(form.confirmation(for: "work@example.test").contains("off by default"))
        form.pixel = true
        XCTAssertTrue(form.confirmation(for: "work@example.test").contains("network addresses"))
        form.address = ""
        XCTAssertFalse(form.pixel)
        XCTAssertNil(form.site)
        XCTAssertFalse(form.changed)
    }

    func testReplacingAnEnabledServiceRequiresAnotherChoice() {
        let original = DeliveryTracking.Selection(accountId: "work", sample: false,
            origin: "https://old.example.org", pixel: true, receipt: true)
        var form = DeliveryTracking.Preferences(original)
        form.address = "  https://old.example.org\n"
        XCTAssertFalse(form.changed)
        XCTAssertTrue(form.pixel)
        form.address = "https://other.example.org"
        XCTAssertFalse(form.pixel)
        XCTAssertTrue(form.receipt)
        let explanation = form.confirmation(for: "work@example.test")
        XCTAssertTrue(explanation.contains("queued mail"))
        XCTAssertTrue(explanation.contains("https://other.example.org"))
        XCTAssertFalse(explanation.contains("network addresses"))
        form = .init(form.original)
        XCTAssertTrue(form.pixel)
        XCTAssertFalse(form.changed)
    }

    func testReceiptOnlyConfirmationNeverAsksToTrackImages() {
        for pixel in [false, true] {
            for receipt in [false, true] {
                let original = DeliveryTracking.Selection(accountId: "work", sample: false,
                    origin: "https://images.example.org", pixel: pixel, receipt: receipt)
                var form = DeliveryTracking.Preferences(original)
                form.receipt.toggle()
                let message = form.confirmation(for: "work@example.test")
                XCTAssertTrue(message.contains("read receipts"))
                XCTAssertTrue(message.contains("work@example.test"))
                XCTAssertFalse(message.contains("image"))
                XCTAssertEqual(form.pixel, pixel)
                XCTAssertTrue(form.changed)
            }
        }
    }

    private func request(sample: Bool, draft: String? = nil, origin: String? = nil,
                         pixel: Bool, receipt: Bool = false, confirmed: Bool = true) throws -> [String: Any] {
        let request = try DeliveryTracking.selectionRequest(account: account(sample: sample), draft: draft,
            origin: origin, pixel: pixel, receipt: receipt, confirmed: confirmed)
        return try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(request)) as? [String: Any])
    }

    func testSampleEnableUsesConfirmedSyntheticOriginWithoutServerInput() throws {
        let value = try request(sample: true, pixel: true)
        XCTAssertEqual(value["op"] as? String, "tracking")
        XCTAssertEqual(value["action"] as? String, "configure")
        XCTAssertEqual(value["accountId"] as? String, "work")
        XCTAssertEqual(value["origin"] as? String, "https://images.example.org")
        XCTAssertEqual(value["pixel"] as? Bool, true)
        XCTAssertEqual(value["receipt"] as? Bool, false)
        XCTAssertEqual(value["confirmed"] as? Bool, true)
        XCTAssertNil(value["draftId"])
    }

    func testSampleTogglePreservesIndependentReceiptAndIgnoresServerInput() throws {
        for receipt in [false, true] {
            let enabled = try request(sample: true, origin: "https://other.example.org", pixel: true, receipt: receipt)
            XCTAssertEqual(enabled["origin"] as? String, "https://images.example.org")
            XCTAssertEqual(enabled["pixel"] as? Bool, true)
            XCTAssertEqual(enabled["receipt"] as? Bool, receipt)
            let disabled = try request(sample: true, origin: DeliveryTracking.sampleOrigin, pixel: false, receipt: receipt)
            XCTAssertEqual(disabled["origin"] as? String, DeliveryTracking.sampleOrigin)
            XCTAssertEqual(disabled["pixel"] as? Bool, false)
            XCTAssertEqual(disabled["receipt"] as? Bool, receipt)
            XCTAssertEqual(disabled["confirmed"] as? Bool, true)
        }
    }

    func testRealAccountsKeepExplicitOriginAndConfirmationRequirements() throws {
        XCTAssertThrowsError(try request(sample: false, pixel: true))
        XCTAssertThrowsError(try request(sample: false, origin: "https://mail.example.org",
                                        pixel: true, confirmed: false))
        let value = try request(sample: false, origin: "https://mail.example.org", pixel: true, receipt: true)
        XCTAssertEqual(value["origin"] as? String, "https://mail.example.org")
        XCTAssertEqual(value["receipt"] as? Bool, true)
        XCTAssertEqual(value["confirmed"] as? Bool, true)
        let receiptOnly = try request(sample: false, pixel: false, receipt: true)
        XCTAssertTrue(receiptOnly["origin"] is NSNull)
        XCTAssertEqual(receiptOnly["pixel"] as? Bool, false)
        XCTAssertEqual(receiptOnly["receipt"] as? Bool, true)
    }

    func testDraftChoicesRemainSeparateFromAccountDefaults() throws {
        for sample in [false, true] {
            let value = try request(sample: sample, draft: "draft", origin: "https://mail.example.org",
                                    pixel: true, receipt: true, confirmed: false)
            XCTAssertEqual(value["action"] as? String, "choose")
            XCTAssertEqual(value["draftId"] as? String, "draft")
            XCTAssertEqual(value["origin"] as? String,
                           sample ? "https://images.example.org" : "https://mail.example.org")
            XCTAssertEqual(value["receipt"] as? Bool, true)
            XCTAssertNil(value["confirmed"])
        }
        XCTAssertThrowsError(try request(sample: true, pixel: true, confirmed: false))
    }
}
