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
        XCTAssertTrue(form.requiresConfirmation)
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
                         pixel: Bool, receipt: Bool = false, footer: Bool = true,
                         confirmed: Bool = true) throws -> [String: Any] {
        let request = try DeliveryTracking.selectionRequest(account: account(sample: sample), draft: draft,
            origin: origin, pixel: pixel, receipt: receipt, spokeFooter: footer, confirmed: confirmed)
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

    private func options(_ extra: String = "", sample: Bool = false) throws -> DeliveryTracking.MailboxOptions {
        try JSONDecoder().decode(DeliveryTracking.MailboxOptions.self, from: Data("""
        {"accountId":"work","sample":\(sample),"origin":null,"pixel":false,"receipt":false,"spokeFooter":true\(extra)}
        """.utf8))
    }

    func testEarlierDeliverySettingsKeepTheOriginalRequests() throws {
        let old = #"{"accountId":"work","sample":false,"pixel":false,"receipt":true}"#
        let selection = try JSONDecoder().decode(DeliveryTracking.Selection.self, from: Data(old.utf8))
        XCTAssertTrue(selection.spokeFooter)
        XCTAssertTrue(selection.receipt)
        XCTAssertFalse(selection.pixel)
        let broken = #"{"accountId":"work","sample":false,"pixel":false}"#
        XCTAssertThrowsError(try JSONDecoder().decode(DeliveryTracking.Selection.self, from: Data(broken.utf8)))
    }

    func testFooterChangesAloneWithoutAServiceOrTracking() throws {
        for enabled in [false, true] {
            var original = DeliveryTracking.Selection(accountId: "work", sample: false, origin: nil,
                                                      pixel: false, receipt: false)
            original.spokeFooter = !enabled
            var form = DeliveryTracking.Preferences(original)
            XCTAssertFalse(form.changed)
            form.spokeFooter = enabled
            XCTAssertTrue(form.changed)
            XCTAssertFalse(form.requiresConfirmation)
            XCTAssertFalse(form.pixel || form.receipt)
            XCTAssertNil(form.site)
            let message = form.confirmation(for: "work@example.test")
            XCTAssertTrue(message.contains("Sent with Spoke"))
            XCTAssertFalse(message.contains("image") || message.contains("receipt"))
            for draft in [nil, "draft"] as [String?] {
                let value = try request(sample: false, draft: draft, pixel: false, footer: enabled)
                XCTAssertEqual(value["spokeFooter"] as? Bool, enabled)
                XCTAssertEqual(value["pixel"] as? Bool, false)
                XCTAssertEqual(value["receipt"] as? Bool, false)
                XCTAssertTrue(value["origin"] is NSNull)
            }
        }
    }

    func testAReceiptOnlyWriteCanLeaveTheExistingFooterUntouched() throws {
        let change = try DeliveryTracking.selectionRequest(account: account(sample: false),
            draft: "draft", origin: nil, pixel: false, receipt: true, spokeFooter: nil, confirmed: false)
        let data = try JSONEncoder().encode(change)
        let fields = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertNil(fields["spokeFooter"])
        XCTAssertTrue(fields["origin"] is NSNull)
        XCTAssertEqual(fields["receipt"] as? Bool, true)
    }

    func testImageAndReceiptChangesKeepTheFooterChoice() {
        for footer in [false, true] {
            var original = DeliveryTracking.Selection(accountId: "work", sample: false,
                origin: "https://images.example.org", pixel: true, receipt: false)
            original.spokeFooter = footer
            var form = DeliveryTracking.Preferences(original)
            form.receipt = true
            form.pixel = false
            form.address = ""
            XCTAssertEqual(form.spokeFooter, footer)
            XCTAssertFalse(form.confirmation(for: "work@example.test").contains("Sent with Spoke"))
        }
        XCTAssertTrue(DeliveryTracking.Preferences().spokeFooter)
    }

    func testSpokeServiceIsOfferedOnlyForItsExactAddressOutsideSamples() throws {
        let exact = #","hostedOrigin":"https://spoke-open.alvinhua.ng""#
        XCTAssertEqual(try options(exact).offer, DeliveryTracking.spokeOrigin)
        XCTAssertNil(try options(exact, sample: true).offer)
        XCTAssertNil(try options().offer)
        for other in ["https://spoke-open.alvinhua.ng/", "http://spoke-open.alvinhua.ng", "https://images.example.org"] {
            XCTAssertNil(try options(#","hostedOrigin":"\#(other)""#).offer, other)
        }
        XCTAssertNil(DeliveryTracking.Preferences(try options().selection).switchLabel)
    }

    func testServiceOfferNeverEntersARestoreSnapshotOrRequest() throws {
        let selection = try options(#","hostedOrigin":"https://spoke-open.alvinhua.ng""#).selection
        let snapshot = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(selection)) as? [String: Any])
        XCTAssertNil(snapshot["hostedOrigin"])
        XCTAssertEqual(snapshot["spokeFooter"] as? Bool, true)
        XCTAssertEqual(try JSONDecoder().decode(DeliveryTracking.Selection.self,
                                                from: JSONEncoder().encode(selection)), selection)
        let value = try request(sample: false, origin: DeliveryTracking.spokeOrigin, pixel: true)
        XCTAssertEqual(Set(value.keys), ["op", "action", "accountId", "origin", "pixel", "receipt", "spokeFooter", "confirmed"])
    }

    func testSwitchingServicesLeavesTrackingOffAndKeepsTheCustomAddress() {
        let custom = "https://images.example.org"
        let original = DeliveryTracking.Selection(accountId: "work", sample: false, origin: custom,
                                                  pixel: true, receipt: true)
        var form = DeliveryTracking.Preferences(original, offer: DeliveryTracking.spokeOrigin)
        XCTAssertEqual(form.switchLabel, "Use Spoke’s service")
        form.switchService()
        XCTAssertEqual(form.site, DeliveryTracking.spokeOrigin)
        XCTAssertFalse(form.pixel)
        XCTAssertTrue(form.receipt && form.spokeFooter)
        XCTAssertEqual(form.switchLabel, "Use a custom service")
        form.pixel = true
        form.switchService()
        XCTAssertEqual(form.site, custom)
        XCTAssertFalse(form.pixel)
        form = .init(original)
        form.switchService()
        XCTAssertEqual(form.site, custom)
        XCTAssertTrue(form.pixel)
    }

    func testRetentionMatchesTheChosenService() {
        for (site, days) in [(DeliveryTracking.spokeOrigin, "365 days"), ("https://images.example.org", "14 days")] {
            let original = DeliveryTracking.Selection(accountId: "work", sample: false, origin: nil,
                                                      pixel: false, receipt: false)
            var form = DeliveryTracking.Preferences(original)
            form.address = site
            form.pixel = true
            let message = form.confirmation(for: "work@example.test")
            XCTAssertTrue(message.contains("up to " + days))
            XCTAssertEqual(message.contains("up to 7 more"), site == DeliveryTracking.spokeOrigin)
        }
    }
}
