import Foundation
import XCTest
@testable import Spoke

@MainActor
final class DeliveryTrackingTests: XCTestCase {
    private func account(sample: Bool) -> MailAccount {
        .init(id: "work", provider: .gmail, email: "work@example.test", name: "Work",
              aliases: [], signature: "", sample: sample)
    }

    func testRevokingOneOfTwoCopiesNamesOnlyItsOwnAddress() throws {
        let raw = """
        {"eventId":"i1","subject":"Plans","origin":"https://spoke-open.alvinhua.ng",
         "createdAt":12,"expiresAt":321,"firstLoadAt":15,"state":"active","recipient":"maya@example.net"}
        """
        var item = try JSONDecoder().decode(DeliveryTracking.Event.self, from: Data(raw.utf8))
        XCTAssertEqual(item.copyAddress, "maya@example.net")
        XCTAssertEqual(item.stopAction, "Stop tracking")
        XCTAssertEqual(item.actionLabel("Check now"), "Check now for the copy to maya@example.net")
        XCTAssertTrue(item.stopExplanation.hasPrefix("To: maya@example.net\n"))
        XCTAssertTrue(item.stopExplanation.contains("Plans\nAdded "))
        XCTAssertTrue(item.stopExplanation.contains("7 more days"))
        item.recipient = "lee@example.net"
        XCTAssertTrue(item.actionLabel(item.stopAction).contains("lee@example.net"))
        XCTAssertFalse(item.stopExplanation.contains("maya@example.net"))
        for value: String? in [nil, "", "b@example.com, lee@example.com", "Kim <other@example.com>",
                              "To: lee@example.com", "lee@example.com\nKit", "lee@\u{202E}test.org"] {
            item.recipient = value
            XCTAssertNil(item.copyAddress)
            XCTAssertEqual(item.actionLabel(item.stopAction), "Stop tracking")
            XCTAssertFalse(item.stopExplanation.contains("To:"))
        }
    }

    func testSharedImageNamesTheGroupWithoutDisplayingAnAddress() throws {
        let raw = """
        {"eventId":"i1","subject":"Plans","origin":"https://spoke-open.alvinhua.ng",
         "createdAt":12,"expiresAt":321,"state":"active","recipientCount":3}
        """
        let group = try JSONDecoder().decode(DeliveryTracking.Event.self, from: Data(raw.utf8))
        XCTAssertEqual(group.audience, "Shared by 3 recipients")
        XCTAssertEqual(group.stopTitle, "Stop tracking for everyone?")
        XCTAssertEqual(group.actionLabel(group.stopAction), "Stop tracking for all 3 recipients")
        XCTAssertTrue(group.stopExplanation.hasPrefix("Shared by 3 recipients\n"))
        var changed = group
        changed.recipientCount = 2
        XCTAssertFalse(group.sameLink(as: changed))
        changed.recipient = "hidden@example.net"
        XCTAssertNil(changed.copyAddress)
        XCTAssertFalse(changed.stopExplanation.contains("hidden@example.net"))
        changed.recipientCount = 1
        XCTAssertEqual(changed.audience, "To: hidden@example.net")
        changed.recipientCount = -1
        XCTAssertNil(changed.audience)
    }

    private func image(_ id: String, state: DeliveryTracking.Event.State = .active,
                       created: Int64 = 12) -> DeliveryTracking.Event {
        .init(eventId: id, subject: "Plans", origin: DeliveryTracking.spokeOrigin,
              recipient: "\(id)@example.test", recipientCount: 1,
              createdAt: created, expiresAt: 321, firstLoadAt: nil, state: state)
    }

    func testReopenedHistoryPicksUpDeletionWhileLoadingTheSecondPage() async {
        let first = DeliveryTracking.History(), reopened = DeliveryTracking.History()
        let change = first.change(for: "work")
        XCTAssertFalse(first.accepts(change, for: "work"))
        XCTAssertFalse(reopened.accepts(change, for: "personal"))
        XCTAssertTrue(reopened.accepts(change, for: "work"))
        let page = (0..<100).map { image("mail\($0)") }
        let copy = image("may"), stopped = image("may", state: .revoked)
        await reopened.load { _ in page }
        XCTAssertEqual(reopened.nextOffset, 100)
        var offsets = [Int]()
        await reopened.load(100) { offset in
            offsets.append(offset)
            if offsets.count == 1 {
                await reopened.load { _ in XCTFail("Two simultaneous reads"); return [] }
                return [copy]
            }
            return offset == 0 ? page : [stopped]
        }
        XCTAssertEqual(offsets, [100, 0, 100])
        XCTAssertEqual(reopened.items?.count, 101)
        XCTAssertEqual(reopened.items?.last?.state, .revoked)
        XCTAssertNil(reopened.nextOffset)
        XCTAssertNil(reopened.problem)
    }

    func testDeletingInAnotherWindowOnlyDismissesTheMatchingConfirmation() async {
        let history = DeliveryTracking.History()
        let may = image("may"), lee = image("lee")
        await history.load { _ in [may, lee] }
        history.stopping = may
        await history.load { _ in [may, image("lee", state: .revoked)] }
        XCTAssertEqual(history.stopping?.id, may.id)
        await history.load { _ in [image("may", state: .revoked), image("lee", state: .revoked)] }
        XCTAssertNil(history.stopping)
        await history.update(may, revoke: true, read: { _ in [] }, request: {
            XCTFail("An old confirmation must not act on the stopped copy")
            return may
        }, notify: { XCTFail("No pending operation") })
    }

    func testOpenConfirmationFollowsItsCopyAcrossThePageBoundaryOnly() async {
        let history = DeliveryTracking.History(), lee = image("lee")
        let first = (0..<100).map { image("mail\($0)") }
        var offsets = [Int]()
        await history.load { offset in
            offsets.append(offset)
            return Array(first.dropFirst()) + [lee]
        }
        XCTAssertEqual(offsets, [0])
        history.stopping = lee
        await history.load { offset in
            offsets.append(offset)
            return offset == 0 ? first : [lee]
        }
        XCTAssertEqual(offsets, [0, 0, 100])
        XCTAssertEqual(history.items?.last?.id, lee.id)
        XCTAssertEqual(history.stopping?.id, lee.id)
        XCTAssertNil(history.nextOffset)

        // A repeated page must not send us looking forever.
        offsets = []
        await history.load { offset in
            offsets.append(offset)
            return first
        }
        XCTAssertEqual(offsets, [0, 100])
        XCTAssertNil(history.nextOffset)
        XCTAssertNil(history.stopping)
    }

    func testDismissingThePromptBeforeItsActionStillFindsTheCopy() async {
        let history = DeliveryTracking.History(), may = image("may")
        await history.load { _ in [may] }
        history.stopping = may
        await history.load { offset in
            history.stopping = nil
            return offset == 0 ? (0..<100).map { image("other\($0)") } : [may]
        }
        var stops = 0
        await history.update(may, revoke: true, read: { _ in [] }, request: {
            stops += 1
            return image("may", state: .revoked)
        }, notify: {})
        XCTAssertEqual(stops, 1)
        XCTAssertEqual(history.items?.last?.id, may.id)
        XCTAssertEqual(history.items?.last?.state, .revoked)
    }

    func testMissingSelectionStopsSearchingAtOlderRowsOrAfterTenExtraPages() async {
        let lee = image("lee")
        for (time, expected) in [(Int64(11), 1), (12, 11)] {
            let history = DeliveryTracking.History()
            await history.load { _ in [lee] }
            history.stopping = lee
            var pages = 0
            await history.load { offset in
                pages += 1
                if pages > 11 { XCTFail("Unbounded history read"); return [] }
                return (0..<100).map { image("other\(offset + $0)", created: time) }
            }
            XCTAssertEqual(pages, expected)
            XCTAssertNil(history.stopping)
            XCTAssertNotNil(history.problem)
            XCTAssertEqual(history.nextOffset, expected * 100)
        }
    }

    func testStopAfterFailedReadRecoversTheOtherCopiesToo() async {
        let history = DeliveryTracking.History(), may = image("may"), lee = image("lee")
        await history.load { _ in [may, lee] }
        await history.load { _ in throw MailFailure(code: "offline") }
        XCTAssertNotNil(history.problem)
        await history.update(lee, revoke: true, read: { _ in
            [image("may", state: .revoked), image("lee", state: .revoked)]
        }, request: { image("lee", state: .revoked) }, notify: {})
        XCTAssertNil(history.problem)
        XCTAssertEqual(history.items?.map(\.state), [.revoked, .revoked])
    }

    func testConfirmedStopSurvivesAReadFailureAndRechecksHistoryOnce() async {
        let history = DeliveryTracking.History(), lee = image("lee")
        let stopped = image("lee", state: .revoked)
        await history.load { _ in [lee] }
        var action: Task<Void, Never>?
        var reads = 0, stops = 0
        await history.load { _ in
            await withCheckedContinuation { started in
                action = Task { @MainActor in
                    started.resume()
                    await history.update(lee, revoke: true, read: { _ in
                        reads += 1
                        return [stopped]
                    }, request: {
                        stops += 1
                        return stopped
                    }, notify: {})
                }
            }
            XCTAssertEqual(history.pending, lee.id)
            throw MailFailure(code: "offline")
        }
        await action?.value
        XCTAssertEqual(stops, 1)
        XCTAssertEqual(reads, 1)
        XCTAssertNil(history.pending)
        XCTAssertNil(history.problem)
        XCTAssertEqual(history.items?.first?.state, .revoked)
    }

    func testConfirmingDuringRefreshStopsOnlyTheSameCopyAfterItSends() async {
        let may = image("may"), lee = image("lee", state: .reserved)
        var replaced = image("lee")
        replaced.recipient = "another@example.test"
        let stopped = image("may", state: .revoked)
        let cases: [([DeliveryTracking.Event], Int)] = [
            ([image("lee"), stopped], 1),
            ([lee, stopped], 1),
            ((0..<100).map { image("other\($0)") } + [image("lee"), stopped], 1),
            ([replaced, stopped], 0),
            ([image("lee", state: .revoked), stopped], 0),
            ([stopped], 0)
        ]
        for (fresh, expected) in cases {
            let history = DeliveryTracking.History()
            await history.load { _ in [may, lee] }
            var requests = 0, notices = 0
            var action: Task<Void, Never>?
            await history.load { offset in
                if offset > 0 { return Array(fresh.dropFirst(offset).prefix(100)) }
                await withCheckedContinuation { started in
                    action = Task { @MainActor in
                        started.resume()
                        await history.update(lee, revoke: true, read: { _ in fresh }, request: {
                            XCTAssertFalse(history.loadingPage)
                            requests += 1
                            return self.image("lee", state: .revoked)
                        }, notify: { notices += 1 })
                    }
                }
                XCTAssertEqual(history.pending, lee.id)
                return Array(fresh.prefix(100))
            }
            await action?.value
            XCTAssertNil(history.pending)
            XCTAssertEqual(requests, expected)
            XCTAssertEqual(notices, expected)
            XCTAssertEqual(history.items?.last?.id, may.id)
            XCTAssertEqual(history.items?.last?.state, .revoked)
            if expected == 1 {
                XCTAssertEqual(history.items?.first { $0.id == lee.id }?.state, .revoked)
                XCTAssertNil(history.problem)
            } else if fresh.first?.id != lee.id || fresh.first?.recipient != lee.recipient {
                XCTAssertNotNil(history.problem)
            } else {
                XCTAssertNil(history.problem, "The intended copy is already stopped")
            }
        }
    }

    func testIncomingChangeDuringFailedRemovalKeepsTheErrorAndRefreshesBothCopies() async {
        let history = DeliveryTracking.History()
        let may = image("may"), lee = image("lee")
        await history.load { _ in [may, lee] }
        var reads = 0, notifications = 0
        await history.update(may, revoke: true, read: { _ in
            reads += 1
            return [image("may", state: .removing), image("lee", state: .revoked)]
        }, request: {
            await history.load { _ in XCTFail("Wait until this request finishes"); return [] }
            throw MailFailure(code: "offline")
        }, notify: { notifications += 1 })
        XCTAssertEqual(reads, 1)
        XCTAssertEqual(notifications, 1)
        XCTAssertNil(history.pending)
        XCTAssertEqual(history.items?.map(\.state), [.removing, .revoked])
        XCTAssertEqual(history.items?.first?.stopAction, "Retry deletion")
        XCTAssertTrue(history.problem?.contains("unconfirmed") == true)
        await history.load { _ in [image("may", state: .revoked), image("lee", state: .revoked)] }
        XCTAssertNil(history.problem, "A different window has now confirmed the same deletion")
    }

    func testAnotherCopyCannotClearAStopWarningEvenWithTheSameSubject() async {
        let history = DeliveryTracking.History(), may = image("may"), lee = image("lee")
        let pair = [may, lee]
        await history.load { _ in pair }
        for item in [may, may, lee] {
            await history.update(item, revoke: true, read: { _ in pair },
                                 request: { throw MailFailure(code: "offline") }, notify: {})
        }
        XCTAssertEqual(history.problemCount, 2)
        XCTAssertEqual(history.problemItem?.audience, "To: lee@example.test")
        history.dismissProblem(for: lee)
        history.dismissProblem(for: lee)
        XCTAssertEqual(history.problemItem?.audience, "To: may@example.test")
        await history.update(lee, revoke: true, read: { _ in pair },
                             request: { image("lee", state: .revoked) }, notify: {})
        XCTAssertEqual(history.problemItem?.id, may.id)
        await history.update(may, revoke: false, read: { _ in pair }, request: { may }, notify: {})
        XCTAssertEqual(history.problemItem?.id, may.id)
        await history.update(may, revoke: true, read: { _ in pair },
                             request: { image("may", state: .revoked) }, notify: {})
        XCTAssertNil(history.problem)
    }

    func testFailedReadDoesNotHideAnUnconfirmedStop() async {
        let history = DeliveryTracking.History(), may = image("may")
        await history.load { _ in [may] }
        await history.update(may, revoke: true, read: { _ in throw MailFailure(code: "offline") },
                             request: { throw MailFailure(code: "offline") }, notify: {})
        XCTAssertTrue(history.problem?.contains("unconfirmed") == true)
        XCTAssertFalse(history.canRetryRead)
        await history.load { _ in [image("may", state: .removing)] }
        XCTAssertTrue(history.problem?.contains("unconfirmed") == true)
        XCTAssertEqual(history.items?.first?.stopAction, "Retry deletion")
        history.dismissProblem(for: may)
        XCTAssertNil(history.problem)
        XCTAssertFalse(history.canRetryRead)

        await history.update(may, revoke: true, read: { _ in throw MailFailure(code: "offline") },
                             request: { throw MailFailure(code: "offline") }, notify: {})
        history.dismissProblem(for: may)
        XCTAssertTrue(history.canRetryRead)
        XCTAssertNotNil(history.problem)
        await history.load { _ in [image("may", state: .revoked)] }
        XCTAssertNil(history.problem)
        XCTAssertFalse(history.canRetryRead)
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
