import SwiftUI
import XCTest
@testable import Spoke

/// What goes to the library and comes back, as `docs/paired-device-api.md` has it.
@MainActor
final class PairingContractTests: XCTestCase {
    private typealias Fields = [String: Any]

    private let draft = ComposeDraft(
        id: "d1", accountId: "work", threadId: "quote", to: "maya@paper.example", subject: "Quote", body: "Hello",
        attachments: [ComposeAttachment(name: "a.txt", mime: "text/plain", data: "QQ==")], revision: 3)

    func testEveryActionSendsExactlyItsOwnFields() throws {
        let draftFields = try fields(draft)
        let expected: [(Pairing.Command, Fields)] = [
            (.status, ["action": "status"]),
            (.enable, ["action": "enable"]),
            (.disable, ["action": "disable"]),
            (.pause, ["action": "pause"]),
            (.poll, ["action": "poll"]),
            (.invite, ["action": "invite"]),
            (.cancelInvite, ["action": "cancelInvite"]),
            (.reachability, ["action": "reachability"]),
            (.remove(deviceId: "x"), ["action": "remove", "deviceId": "x"]),
            (.decline(promptId: "p"), ["action": "decline", "promptId": "p"]),
            (.listen(address: "192.168.1.20:48972", trusted: true),
             ["action": "listen", "address": "192.168.1.20:48972", "trusted": true]),
            (.approvePhone(promptId: "p", code: "012345"), ["action": "approvePhone", "promptId": "p", "code": "012345"]),
            (.beginWriting(promptId: "p"), ["action": "beginWriting", "promptId": "p"]),
            (.finishWriting(promptId: "p", writingId: "w", text: "Hi"),
             ["action": "finishWriting", "promptId": "p", "writingId": "w", "text": "Hi"]),
            (.scan(invitation: "code"), ["action": "scan", "invitation": "code"]),
            (.approveDesktop(promptId: "p"), ["action": "approveDesktop", "promptId": "p"]),
            (.permission(accountId: "work", enabled: nil), ["action": "permission", "accountId": "work"]),
            (.permission(accountId: "work", enabled: true, deviceId: "mac"), ["action": "permission", "accountId": "work", "enabled": true, "deviceId": "mac"]),
            (.permission(accountId: "work", enabled: false), ["action": "permission", "accountId": "work", "enabled": false]),
            (.prepare(draft, instruction: "Yes"),
             ["action": "prepare", "accountId": "work", "draft": draftFields, "instruction": "Yes"]),
            (.approveRequest(draft, requestId: "r"),
             ["action": "approveRequest", "accountId": "work", "draft": draftFields, "requestId": "r"]),
            (.sendRequest(draft, approvalId: "a"),
             ["action": "sendRequest", "accountId": "work", "draft": draftFields, "approvalId": "a"]),
            (.apply(draft, proposalId: "o", message: "All"),
             ["action": "apply", "accountId": "work", "draft": draftFields, "proposalId": "o", "message": "All"]),
            (.dismiss(accountId: "work", handle: "h"), ["action": "dismiss", "accountId": "work", "handle": "h"]),
        ]
        for (command, wanted) in expected {
            let sent = try fields(command)
            XCTAssertEqual(sent as NSDictionary, wanted.merging(["op": "pairing"]) { $1 } as NSDictionary, command.action)
        }
        // The file goes along each time, because the approval covers it.
        XCTAssertEqual((draftFields["attachments"] as? [Fields])?.first?["data"] as? String, "QQ==")
    }

    func testRepliesAreRead() throws {
        let off: Pairing.Status = try read(["enabled": false, "devices": [], "address": NSNull()])
        XCTAssertFalse(off.enabled)
        XCTAssertNil(off.address)

        let device = PairingLibrary.device("aB12cD")
        let poll: Pairing.Poll = try read(["enabled": true, "devices": [device], "address": "[fd00::1]:48972", "prompts": [
            ["promptId": "1", "kind": "phone", "name": "Spoke phone", "replaces": device],
            ["promptId": "2", "kind": "desktop", "name": "Spoke desktop", "code": "012345", "replaces": NSNull()],
            ["promptId": "3", "kind": "draft", "device": device, "brief": PairingLibrary.brief, "writing": true],
        ]])
        XCTAssertEqual(poll.status.address, "[fd00::1]:48972")
        XCTAssertEqual(poll.phones.first?.replaces?.tag, "aB12cD")
        XCTAssertEqual(poll.phones.first?.replaces?.title, "“Spoke phone” (aB12cD)")
        XCTAssertEqual(poll.desktops.first?.code, "012345")
        XCTAssertEqual(poll.drafts.first?.brief.excerpts.map(\.mine), [true, false])
        XCTAssertEqual(poll.drafts.first?.writing, true)
        // Something that this version can't show must not be left out in silence.
        XCTAssertThrowsError(try read(["enabled": true, "devices": [], "prompts": [["promptId": "4", "kind": "other"]]]) as Pairing.Poll)

        for state in ["online", "offline", "notPaired", "wrongDevice", "refused"] {
            XCTAssertEqual((try read(state) as Pairing.Reachability).rawValue, state)
        }
        let proposal: Pairing.Proposal = try read([
            "proposalId": "o", "message": "Hi", "text": "Hi\n\n-- \nAlex", "sourceIds": ["q1"],
            "warnings": [["kind": "amount", "text": "USD 650"]], "expiresAt": 1_800_000_900])
        XCTAssertEqual(proposal.message, "Hi")
        XCTAssertEqual(proposal.warnings.first?.kind, "amount")
    }

    func testAPairingIsKnownByItsKeyAndTime() throws {
        let device: Pairing.Device = try read(PairingLibrary.device("aB12cD", pairedAt: 1))
        var seen = PairingLibrary.device("aB12cD", pairedAt: 1)
        seen["lastSeen"] = 5
        XCTAssertTrue(device.isSamePairing(as: try read(seen)))
        XCTAssertFalse(device.isSamePairing(as: try read(PairingLibrary.device("aB12cD", pairedAt: 2))))
        XCTAssertFalse(device.isSamePairing(as: try read(PairingLibrary.device("zzzzzz", pairedAt: 1))))
    }

    func testOnlyAWholeQRCodeIsDrawn() throws {
        let good = PairingLibrary.rows
        let invitation: Pairing.Invitation = try read(["rows": good, "expiresAt": 5])
        XCTAssertEqual(invitation.modules.count, 21)
        XCTAssertEqual(invitation.modules[0].prefix(3), [true, false, true])

        var short = good, strange = good
        short[4].removeLast()
        strange[4] = String(repeating: "2", count: 21)
        for rows in [[], ["1"], Array(good.dropLast()), short, strange, Array(repeating: String(repeating: "1", count: 22), count: 22)] {
            XCTAssertThrowsError(try read(["rows": rows, "expiresAt": 5]) as Pairing.Invitation)
        }
    }

    /// These can end up in a log through one careless line.
    func testNothingPrintsWhatItHolds() throws {
        let secret = "sesame"
        let device: Pairing.Device = try read(PairingLibrary.device(secret, name: secret))
        let brief: Fields = ["instruction": secret, "excerpts": [["mine": true, "text": secret]]]
        let phone: Fields = ["promptId": secret, "kind": "phone", "name": secret, "replaces": PairingLibrary.device(secret)]
        let desktop: Fields = ["promptId": secret, "kind": "desktop", "name": secret, "code": secret, "replaces": NSNull()]
        let request: Fields = ["promptId": secret, "kind": "draft", "device": PairingLibrary.device(secret), "brief": brief, "writing": false]
        let values: [Any] = [
            device, try read(["enabled": true, "devices": [PairingLibrary.device(secret)], "address": secret]) as Pairing.Status,
            try read(brief) as Pairing.Brief, try read(["mine": true, "text": secret]) as Pairing.Brief.Excerpt,
            try read(phone) as Pairing.PhonePrompt, try read(desktop) as Pairing.DesktopPrompt, try read(request) as Pairing.DraftPrompt,
            try read(phone) as Pairing.Prompt, try read(desktop) as Pairing.Prompt, try read(request) as Pairing.Prompt,
            try read(["enabled": true, "devices": [], "prompts": [phone, desktop, request]]) as Pairing.Poll,
            try read(["rows": PairingLibrary.rows, "expiresAt": 5]) as Pairing.Invitation,
            try read(["writingId": secret, "instructions": secret, "prompt": secret]) as Pairing.Order,
            try read(["requestId": secret, "device": PairingLibrary.device(secret), "brief": brief, "expiresAt": 5]) as Pairing.Preview,
            try read(["approvalId": secret]) as Pairing.Approval,
            try read(["proposalId": secret, "message": secret, "text": secret, "sourceIds": [secret], "warnings": [], "expiresAt": 5]) as Pairing.Proposal,
            Pairing.Command.scan(invitation: secret), Pairing.Command.approvePhone(promptId: secret, code: secret),
            Pairing.Command.prepare(ComposeDraft(id: secret, accountId: secret, body: secret), instruction: secret),
        ]
        for value in values {
            var dumped = ""
            dump(value, to: &dumped)
            for text in ["\(value)", String(reflecting: value), dumped, "\([value])", String(reflecting: Optional(value))] {
                XCTAssertFalse(text.contains(secret) || text.contains("10101"), "\(type(of: value)) prints what it holds")
            }
        }
    }

    func testHiddenCharactersAreNotShown() {
        XCTAssertEqual("a\u{202E}b\u{2066}c\u{200B}d\u{FEFF}e\u{E000}f\u{2800}g\u{7}h\u{E0041}i".visibleText, "abcdefghi")
        XCTAssertEqual("one\r\ntwo\rthree\u{2028}four\tfive".visibleText, "one\ntwo\nthree\nfour\tfive")
        XCTAssertEqual("👩‍👩‍👧 ❤️ नमस्ते".visibleText, "👩‍👩‍👧 ❤️ नमस्ते")
    }

    #if os(macOS)
    func testAddressesKeepTheirForm() {
        for text in ["192.168.1.20:48972", "[fd00::1]:48972"] { XCTAssertEqual(SocketAddress(text)?.text, text) }
        for text in ["", "192.168.1.20", "fd00::1:48972", ":48972", "192.168.1.20:", "192.168.1.20:70000"] {
            XCTAssertNil(SocketAddress(text), text)
        }
    }

    func testOnlyPrivateAddressesAreOffered() {
        func host(_ text: String) -> String? {
            if text.contains(":") {
                var address = sockaddr_in6()
                address.sin6_family = sa_family_t(AF_INET6)
                XCTAssertEqual(inet_pton(AF_INET6, text, &address.sin6_addr), 1)
                return withUnsafePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1, NetworkWatcher.privateHost) }
            }
            var address = sockaddr_in()
            address.sin_family = sa_family_t(AF_INET)
            XCTAssertEqual(inet_pton(AF_INET, text, &address.sin_addr), 1)
            return withUnsafePointer(to: &address) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1, NetworkWatcher.privateHost) }
        }
        for text in ["10.0.0.5", "172.16.0.1", "172.31.255.1", "192.168.1.20", "fd12:3456::1"] { XCTAssertEqual(host(text), text) }
        for text in ["8.8.8.8", "172.15.0.1", "172.32.0.1", "192.169.1.1", "169.254.3.4", "0.0.0.0", "2001:db8::1", "fe80::1", "::1"] {
            XCTAssertNil(host(text), text)
        }
    }

    func testEveryModuleIsWholePixelsWithinAWideMargin() {
        for count in [21, 57, 101, 177] {
            for scale in [1.0, 2.0] as [CGFloat] {
                let size = CGSize(width: 264, height: 264)
                let (origin, side) = QRCode.grid(count: count, size: size, scale: scale)
                XCTAssertEqual((side * scale).rounded(), side * scale)
                XCTAssertEqual((origin.x * scale).rounded(), origin.x * scale)
                XCTAssertGreaterThanOrEqual(origin.x, 4 * side - 1 / scale)
                XCTAssertLessThanOrEqual(origin.x + CGFloat(count + 4) * side, size.width + 1 / scale)
            }
        }
    }
    #endif

    /// Without these, iOS ends Spoke when it asks for the camera, and never finds the computer.
    func testTheAppSaysWhatTheCameraAndTheLocalNetworkAreFor() throws {
        // The background test host never requests hardware access. Both
        // shipping apps use the same Info.plist for these permission strings.
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Info.plist")
        let info = try PropertyListDecoder().decode(PermissionInfo.self, from: Data(contentsOf: url))
        XCTAssertFalse(info.NSCameraUsageDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        XCTAssertFalse(info.NSLocalNetworkUsageDescription.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        for key in ["NSCameraUsageDescription", "NSLocalNetworkUsageDescription"] {
            XCTAssertNil(Bundle.main.object(forInfoDictionaryKey: key), key)
        }
    }

    private struct PermissionInfo: Decodable {
        let NSCameraUsageDescription: String
        let NSLocalNetworkUsageDescription: String
    }

    // MARK: Parts

    private func fields(_ value: some Encodable) throws -> Fields {
        try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? Fields)
    }

    private func read<T: Decodable>(_ value: Any) throws -> T {
        try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: value, options: .fragmentsAllowed))
    }
}
