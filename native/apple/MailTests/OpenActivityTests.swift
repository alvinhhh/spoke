import Foundation
import XCTest
@testable import Spoke

@MainActor
final class OpenActivityTests: XCTestCase {
    func testImageHistoryWaitsForTheCurrentVisitBeforeRefreshing() {
        let session = OpenActivitySession()
        session.historyOpened()
        session.historyClosed()
        session.historyOpened()
        // Another mailbox, a late response from the last visit and a new change.
        session.activityChanged(for: "work", in: "personal")
        session.activityChanged(for: "personal", in: "personal")
        session.activityChanged(for: "work", in: nil)
        XCTAssertEqual(session.revision, 0)
        session.historyClosed()
        XCTAssertEqual(session.revision, 1)
        session.activityChanged(for: "work", in: "personal")
        XCTAssertEqual(session.revision, 1)
        session.activityChanged(for: "personal", in: "personal")
        XCTAssertEqual(session.revision, 2)
    }

    func testInvalidatingTheMailboxDoesNotWaitForTheHistorySheet() {
        let session = OpenActivitySession()
        session.historyOpened()
        session.invalidate()
        XCTAssertEqual(session.revision, 1)
        session.historyClosed()
        XCTAssertEqual(session.revision, 1)
    }

    func testRefreshingActivityKeepsTheSameMailboxButNotAChangedAccount() {
        let start = scope("work")
        XCTAssertTrue(start.sameMailbox(as: scope("work", revision: 1)))
        XCTAssertFalse(start.sameMailbox(as: scope("personal")))
        XCTAssertFalse(start.sameMailbox(as: scope()))
        XCTAssertFalse(start.sameMailbox(as: scope("work", sample: true)))
    }

    private func account(_ id: String, sample: Bool = false) -> MailAccount {
        .init(id: id, provider: .gmail, email: id + "@example.test", name: id,
              aliases: [], signature: "", sample: sample)
    }

    private func scope(_ id: String? = nil, revision: UInt64 = 0, sample: Bool = false) -> OpenActivity.Scope {
        .init(store: ObjectIdentifier(self), accountId: id, selectedMailbox: id,
              accounts: [account("work", sample: sample), account("personal", sample: sample)], revision: revision)
    }

    private func row(_ event: String = "event", account: String = "work", last: Int64 = 200,
                     recipient: String? = "dana@example.test", count: Int = 1, sample: Bool = false) -> OpenActivity.Row {
        .init(accountId: account, eventId: event, threadId: nil, recipient: recipient, recipientCount: count,
              subject: "Proofs", firstLoadAt: 100, lastLoadAt: last, sample: sample)
    }

    private func response(_ scope: OpenActivity.Scope, enabled: Bool = true,
                          partial: Bool = false, rows: [OpenActivity.Row] = []) -> OpenActivity.Response {
        .init(accountId: scope.accountId, enabled: enabled, partial: partial, rows: rows)
    }

    func testImageHistoryOnlyOffersAccountsInTheCurrentScope() {
        XCTAssertEqual(scope().historyAccounts.map(\.id), ["work", "personal"])
        XCTAssertEqual(scope("personal").historyAccounts, [account("personal")])
        XCTAssertTrue(scope("removed").historyAccounts.isEmpty)
        XCTAssertEqual(row(recipient: "lee@example.test,kim@example.test").recipients, "1 recipient")
        XCTAssertEqual(row(recipient: "lee@example.test", count: 2).recipients, "2 recipients")
    }

    func testTypedRequestHasExplicitAllScopeAndNoExtraFields() throws {
        let all = OpenActivity.Request(accountId: nil, statusOnly: true)
        let data = try JSONEncoder().encode(all)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(object.keys), ["op", "accountId", "refresh", "statusOnly"])
        XCTAssertEqual(object["op"] as? String, "openActivity")
        XCTAssertTrue(object["accountId"] is NSNull)
        XCTAssertEqual(object["refresh"] as? Bool, false)
        XCTAssertEqual(object["statusOnly"] as? Bool, true)
        let one = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(
            OpenActivity.Request(accountId: "work", refresh: true))) as? [String: Any])
        XCTAssertEqual(one["accountId"] as? String, "work")
        XCTAssertEqual(one["refresh"] as? Bool, true)
        XCTAssertEqual(one["statusOnly"] as? Bool, false)
    }

    func testResponseDecodesSecondsNullableRecipientAndCachedThread() throws {
        let value = try JSONDecoder().decode(OpenActivity.Response.self, from: Data("""
        {"accountId":null,"enabled":true,"partial":true,"rows":[
          {"accountId":"work","eventId":"e","threadId":"quote","recipient":null,"recipientCount":3,
           "subject":"Proofs","firstLoadAt":4102444800,"lastLoadAt":4102444900,"sample":true}]}
        """.utf8))
        XCTAssertNil(value.accountId)
        XCTAssertTrue(value.partial)
        let row = try XCTUnwrap(value.rows.first)
        XCTAssertEqual(row.threadId, "quote")
        XCTAssertEqual(row.firstLoadAt, 4_102_444_800)
        XCTAssertEqual(Date(unixSeconds: row.lastLoadAt).timeIntervalSince1970, 4_102_444_900)
        XCTAssertEqual(row.recipients, "3 recipients")
        XCTAssertTrue(row.sample)
        XCTAssertNoThrow(try value.checked(for: scope(sample: true)))
    }

    func testRecipientCopyDoesNotIdentifyOneMemberOfAGroup() {
        XCTAssertEqual(row().recipients, "To dana@example.test")
        XCTAssertEqual(row(count: 3).recipients, "3 recipients")
        XCTAssertEqual(row(recipient: nil).recipients, "1 recipient")
        XCTAssertEqual(row(recipient: "").recipients, "1 recipient")
        XCTAssertEqual(row(count: 0).recipients, "Sent message")
        XCTAssertEqual(OpenActivity.caveat,
                       "Image loads can come from proxies or scanners. They don’t confirm that someone read the message.")
        XCTAssertNotEqual(row(account: "work").id, row(account: "personal").id)
    }

    func testUnknownRecipientCountIsAcceptedWithoutDisplayingAnIdentity() throws {
        let value = try JSONDecoder().decode(OpenActivity.Response.self, from: Data("""
        {"accountId":"work","enabled":true,"partial":false,"rows":[
          {"accountId":"work","eventId":"sent","threadId":null,"recipient":"dana@example.test","recipientCount":0,
           "subject":"","firstLoadAt":100,"lastLoadAt":200,"sample":true}]}
        """.utf8))
        XCTAssertNoThrow(try value.checked(for: scope("work", sample: true)))
        let row = try XCTUnwrap(value.rows.first)
        XCTAssertEqual(row.recipients, "Sent message")
        XCTAssertEqual(row.title, "(No subject)")
        XCTAssertEqual(row.firstLoadAt, 100)
        XCTAssertEqual(row.lastLoadAt, 200)
    }

    func testSampleScopesOnlyReadLocalActivityIncludingManualRefresh() async {
        for id in [nil, "work"] as [String?] {
            let session = OpenActivitySession(), scope = scope(id, sample: true)
            let cached = row(sample: true)
            var requests: [OpenActivity.Request] = []
            for _ in 0..<2 {
                await session.load(scope, opened: true, current: { scope }) { request in
                    requests.append(request)
                    XCTAssertFalse(request.refresh)
                    return self.response(scope, rows: request.statusOnly ? [] : [cached])
                }
            }
            XCTAssertEqual(requests, [.init(accountId: id, statusOnly: true),
                                      .init(accountId: id), .init(accountId: id)])
            XCTAssertEqual(session.rows, [cached])
            XCTAssertTrue(session.visible(in: scope))
            XCTAssertFalse(session.loading)
            XCTAssertNil(session.problem)
        }
    }

    func testSampleRefreshPolicyUsesOnlyAccountsInTheSelectedScope() {
        let accounts = [account("work", sample: true), account("personal")]
        func scope(_ id: String?) -> OpenActivity.Scope {
            .init(store: ObjectIdentifier(self), accountId: id, selectedMailbox: id,
                  accounts: accounts, revision: 0)
        }
        XCTAssertTrue(scope("work").historyAccounts.isEmpty)
        XCTAssertEqual(scope(nil).historyAccounts.map(\.id), ["personal"])
        XCTAssertTrue(scope("work").sampleOnly)
        XCTAssertFalse(scope("personal").sampleOnly)
        XCTAssertFalse(scope(nil).sampleOnly)
        XCTAssertFalse(scope("removed").sampleOnly)
    }

    func testDisablingSampleOpensClearsThePreviousLocalSnapshot() async {
        let session = OpenActivitySession()
        let enabled = scope("work", sample: true)
        await session.load(enabled, opened: true, current: { enabled }) { request in
            XCTAssertFalse(request.refresh)
            return self.response(enabled, rows: request.statusOnly ? [] : [self.row(sample: true)])
        }
        XCTAssertEqual(session.rows.count, 1)
        session.invalidate()
        let disabled = scope("work", revision: session.revision, sample: true)
        var requests: [OpenActivity.Request] = []
        await session.load(disabled, opened: true, current: { disabled }) { request in
            requests.append(request)
            return self.response(disabled, enabled: false)
        }
        XCTAssertEqual(requests, [.init(accountId: "work", statusOnly: true)])
        XCTAssertTrue(session.rows.isEmpty)
        XCTAssertFalse(session.visible(in: disabled))
    }

    func testStatusReadsRemainLocalAndDisabledActivityIsHidden() async {
        for enabled in [false, true] {
            let session = OpenActivitySession(), scope = scope()
            var requests: [OpenActivity.Request] = []
            await session.load(scope, opened: false, current: { scope }) { request in
                requests.append(request)
                return self.response(scope, enabled: enabled)
            }
            XCTAssertEqual(requests, [.init(accountId: nil, statusOnly: true)])
            XCTAssertEqual(session.visible(in: scope), enabled)
            XCTAssertTrue(session.rows.isEmpty)
            XCTAssertFalse(session.loading)
        }
    }

    func testOpeningRendersCacheBeforeRefreshAndOrdersNewestFirst() async {
        let session = OpenActivitySession(), scope = scope()
        let cached = row("cached"), newest = row("new", account: "personal", last: 300)
        var requests: [OpenActivity.Request] = []
        await session.load(scope, opened: true, current: { scope }) { request in
            requests.append(request)
            if request.statusOnly { return self.response(scope) }
            if !request.refresh { return self.response(scope, rows: [cached]) }
            XCTAssertEqual(session.rows, [cached])
            XCTAssertTrue(session.loading)
            return self.response(scope, partial: true, rows: [cached, newest])
        }
        XCTAssertEqual(requests, [.init(accountId: nil, statusOnly: true),
                                  .init(accountId: nil), .init(accountId: nil, refresh: true)])
        XCTAssertEqual(session.rows, [newest, cached])
        XCTAssertTrue(session.partial)
        XCTAssertFalse(session.loading)
    }

    func testDisabledStatusStopsAnOpeningBeforeCacheOrNetwork() async {
        let session = OpenActivitySession(), scope = scope()
        var requests: [OpenActivity.Request] = []
        await session.load(scope, opened: true, current: { scope }) { request in
            requests.append(request)
            return self.response(scope, enabled: false)
        }
        XCTAssertEqual(requests, [.init(accountId: nil, statusOnly: true)])
        XCTAssertFalse(session.visible(in: scope))
        XCTAssertTrue(session.rows.isEmpty)
    }

    func testScopeAndSettingsChangesDoNotRequestNetwork() async {
        let session = OpenActivitySession()
        for scope in [scope("work"), scope("personal"), scope("personal", revision: 1)] {
            var requests: [OpenActivity.Request] = []
            await session.load(scope, opened: true, refresh: false, current: { scope }) { request in
                requests.append(request)
                return self.response(scope)
            }
            XCTAssertEqual(requests, [.init(accountId: scope.accountId, statusOnly: true), .init(accountId: scope.accountId)])
            XCTAssertFalse(requests.contains(where: \.refresh))
        }
    }

    func testManualRefreshReadsCacheAgainWithoutRepeatingStatus() async {
        let session = OpenActivitySession(), scope = scope("work")
        var requests: [OpenActivity.Request] = []
        for _ in 0..<2 {
            await session.load(scope, opened: true, current: { scope }) { request in
                requests.append(request)
                return self.response(scope)
            }
        }
        XCTAssertEqual(requests, [.init(accountId: "work", statusOnly: true),
                                  .init(accountId: "work"), .init(accountId: "work", refresh: true),
                                  .init(accountId: "work"), .init(accountId: "work", refresh: true)])
        await session.load(scope, opened: false, current: { scope }) { request in
            XCTFail("Closing the pane must not fetch activity: \(request)")
            return self.response(scope)
        }
    }

    func testLateRefreshCannotRepopulateAfterAnotherAccountLoads() async {
        let session = OpenActivitySession(), work = scope("work"), personal = scope("personal")
        var current = work
        await session.load(work, opened: true, current: { current }) { request in
            if request.statusOnly { return self.response(work) }
            if !request.refresh { return self.response(work, rows: [self.row()]) }
            current = personal
            XCTAssertFalse(session.visible(in: personal))
            await session.load(personal, opened: false, current: { current }) { _ in self.response(personal) }
            return self.response(work, rows: [self.row("late")])
        }
        XCTAssertTrue(session.visible(in: personal))
        XCTAssertFalse(session.visible(in: work))
        XCTAssertEqual(session.scope, personal)
        XCTAssertTrue(session.rows.isEmpty)
    }

    func testSettingsInvalidationAndDisconnectRejectInFlightResults() async {
        for disconnect in [false, true] {
            let session = OpenActivitySession(), scope = scope()
            var current: OpenActivity.Scope? = scope
            await session.load(scope, opened: true, current: { current }) { request in
                if request.statusOnly { return self.response(scope) }
                if !request.refresh { return self.response(scope, rows: [self.row()]) }
                if disconnect { current = nil }
                session.invalidate()
                return self.response(scope, rows: [self.row("late")])
            }
            XCTAssertFalse(session.visible(in: current))
            XCTAssertTrue(session.rows.isEmpty)
            XCTAssertFalse(session.loading)
        }
    }

    func testRefreshFailureKeepsOnlyThisScopesCachedRows() async {
        let session = OpenActivitySession(), scope = scope("work"), cached = row()
        await session.load(scope, opened: true, current: { scope }) { request in
            if request.statusOnly { return self.response(scope) }
            if !request.refresh { return self.response(scope, rows: [cached]) }
            throw MailFailure(code: "unavailable")
        }
        XCTAssertEqual(session.rows, [cached])
        XCTAssertNotNil(session.problem)
        XCTAssertTrue(session.visible(in: scope))
        XCTAssertFalse(session.visible(in: self.scope("personal")))
    }

    func testWrongMailboxUnknownAccountAndDuplicateRowsAreRejected() throws {
        let work = scope("work"), all = scope()
        XCTAssertThrowsError(try response(all).checked(for: work))
        XCTAssertThrowsError(try response(work, rows: [row(account: "personal")]).checked(for: work))
        XCTAssertThrowsError(try response(all, rows: [row(account: "removed")]).checked(for: all))
        XCTAssertThrowsError(try response(all, rows: [row(), row()]).checked(for: all))
        XCTAssertThrowsError(try response(all, rows: [row(count: -1)]).checked(for: all))
        XCTAssertThrowsError(try response(all, rows: [row(last: 99)]).checked(for: all))
        let wrongSample = OpenActivity.Row(accountId: "work", eventId: "e", threadId: nil,
            recipient: nil, recipientCount: 1, subject: "Proofs", firstLoadAt: 100, lastLoadAt: 200, sample: true)
        XCTAssertThrowsError(try response(all, rows: [wrongSample]).checked(for: all))
    }

    func testLatestLoadSourceIsTentativeAndUnfamiliarValuesAreOmitted() throws {
        let notes = ["phone": "Possibly a phone", "tablet": "Possibly a tablet", "computer": "Possibly a computer",
                     "proxy": "Possibly an image proxy", "scanner": "Possibly a scanner", "agent": "Possibly an AI agent"]
        func decode(_ source: String) throws -> OpenActivity.Row {
            try JSONDecoder().decode(OpenActivity.Row.self, from: Data("""
            {"accountId":"work","eventId":"e","threadId":null,"recipient":null,"recipientCount":1,
             "subject":"Proofs","firstLoadAt":100,"lastLoadAt":200,"sample":false\(source)}
            """.utf8))
        }
        for (source, note) in notes {
            let row = try decode(",\"lastLoadSource\":\"\(source)\"")
            XCTAssertEqual(row.latestLoad(at: "noon"), "Latest image load: noon · " + note)
        }
        for source in ["", ",\"lastLoadSource\":null", ",\"lastLoadSource\":\"unknown\"",
                       ",\"lastLoadSource\":\"Phone\"", ",\"lastLoadSource\":\"device fingerprint\""] {
            XCTAssertEqual(try decode(source).latestLoad(at: "noon"), "Latest image load: noon")
        }
    }
}
