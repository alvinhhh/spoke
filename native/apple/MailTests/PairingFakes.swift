import Foundation
import XCTest
@testable import Spoke

/// Answers like the pairing part of the Rust library, and plays the person at the other device.
/// It connects to nothing, and all mail in it is made up.
@MainActor
final class PairingLibrary: AccountEngine {
    typealias Fields = [String: Any]
    struct Call { let action: String; let fields: Fields }

    /// Exactly the fields of each action. The library refuses any others.
    private static let fields: [String: Set<String>] = [
        "status": [], "enable": [], "disable": [], "pause": [], "poll": [], "invite": [], "cancelInvite": [], "reachability": [],
        "remove": ["deviceId"], "decline": ["promptId"], "beginWriting": ["promptId"], "approveDesktop": ["promptId"],
        "listen": ["address", "trusted"], "approvePhone": ["promptId", "code"], "scan": ["invitation"],
        "finishWriting": ["promptId", "writingId", "text"], "permission": ["accountId"],
        "prepare": ["accountId", "draft", "instruction"], "approveRequest": ["accountId", "draft", "requestId"],
        "sendRequest": ["accountId", "draft", "approvalId"], "apply": ["accountId", "draft", "proposalId", "message"],
        "dismiss": ["accountId", "handle"],
    ]
    static let code = "123456"

    private(set) var calls = [Call]()
    var actions: [String] { calls.map(\.action) }

    // What the library keeps.
    var enabled = true
    var devices = [Fields]()
    var permissions = Set<String>()
    var thread = [MailMessage]()
    /// Removed devices that are still in what was saved.
    private var unsaved = Set<String>()

    // What lasts as long as a session.
    private(set) var isOpen = false
    private(set) var address: String?
    var prompts = [Fields]()
    private var session = 0
    private var request: (id: String, draft: ComposeDraft)?
    private var requests = 0
    private var declined = Set<String>()

    /// Refuses the next calls of an action with these codes, before it does anything.
    var refusals = [String: [String]]()
    /// Does its part and fails after that, such as when the result can't be saved.
    var mishaps = [String: String]()
    /// Actions that wait for the person at the other device.
    var holds = Set<String>()
    /// Actions that take until this changes, before they do anything.
    var slow = Set<String>()
    /// Both devices had saved the pairing at the moment it was ended.
    var commitsLate = false
    var reachability = "online"
    var answer = "Could you hold the quote until Friday?"
    /// Makes the text for another body than the draft's.
    var placesIn: String?
    private(set) var returned = [String]()

    // MARK: The other device

    func phoneScans(_ id: String = "phone-prompt", replaces: Fields? = nil) {
        prompts.append(["promptId": id, "kind": "phone", "name": "Spoke phone", "replaces": replaces ?? NSNull()])
    }

    func phoneAsks(_ id: String = "draft-prompt", from device: Fields = PairingLibrary.device()) {
        prompts.append(["promptId": id, "kind": "draft", "device": device, "writing": false, "brief": Self.brief])
    }

    func hangUp(_ id: String) { prompts.removeAll { $0["promptId"] as? String == id } }
    func loseListener() { address = nil }

    nonisolated static func device(_ tag: String = "aB12cD", pairedAt: Int = 1_790_000_000, name: String = "Spoke phone") -> Fields {
        ["id": String(repeating: "x", count: 37) + tag, "name": name, "pairedAt": pairedAt, "lastSeen": NSNull()]
    }

    nonisolated static let brief: Fields = [
        "instruction": "Ask them to hold the quote.",
        "excerpts": [["mine": true, "text": "Can you send a price?"], ["mine": false, "text": "It is USD 650."]],
    ]

    // MARK: Calls

    func extensionCall<Q: Encodable & Sendable, T: Decodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws -> T {
        let reply = try await reply(to: command, lane)
        if reply is NSNull { throw MailFailure(code: "invalid") }
        return try JSONDecoder().decode(T.self, from: JSONSerialization.data(withJSONObject: reply, options: .fragmentsAllowed))
    }

    func extensionPerform<Q: Encodable & Sendable>(_ command: Q, lane: MailEngine.Lane) async throws {
        _ = try await reply(to: command, lane)
    }

    /// `MailEngine` forgets even a good answer if its task was cancelled meanwhile.
    private func reply(to command: some Encodable, _ lane: MailEngine.Lane) async throws -> Any {
        try Task.checkCancellation()
        let fields = try JSONSerialization.jsonObject(with: JSONEncoder().encode(command)) as! Fields
        await Task.yield()
        if fields["op"] as? String == "thread" { return try json(thread) }
        XCTAssertEqual(fields["op"] as? String, "pairing")
        XCTAssertTrue(lane == .sync, "Any other lane lets one call wait for another")
        let action = fields["action"] as! String
        calls.append(Call(action: action, fields: fields))
        let own = Set(fields.keys).subtracting(["op", "action"])
        XCTAssertEqual(action == "permission" ? own.subtracting(["enabled", "deviceId"]) : own, Self.fields[action], action)
        while slow.contains(action), !Task.isCancelled { try? await Task.sleep(for: .milliseconds(1)) }
        if let code = refusals[action]?.first {
            refusals[action]?.removeFirst()
            throw failure(code)
        }
        let reply = try await act(action, fields)
        if let code = mishaps.removeValue(forKey: action) { throw failure(code) }
        try Task.checkCancellation()
        return reply
    }

    private func failure(_ code: String) -> Error { code == "cancelled" ? CancellationError() : MailFailure(code: code) }

    private func act(_ action: String, _ fields: Fields) async throws -> Any {
        func text(_ key: String) -> String { fields[key] as! String }
        switch action {
        case "status":
            isOpen = enabled
            return status
        case "enable":
            (enabled, isOpen) = (true, true)
            return status
        case "pause":
            endSession()
            return NSNull()
        case "disable":
            endSession()
            (enabled, devices, permissions) = (false, [], [])
            return NSNull()
        case "permission":
            if let isOn = fields["enabled"] as? Bool {
                if isOn {
                    guard enabled else { throw MailFailure(code: "unavailable") }
                    permissions.insert(text("accountId"))
                } else {
                    permissions.remove(text("accountId"))
                    request = nil
                }
            }
            return ["enabled": permissions.contains(text("accountId"))]
        default: break
        }

        guard isOpen else { throw MailFailure(code: "unavailable") }
        switch action {
        case "poll":
            return status.merging(["prompts": prompts.filter { !holdsApproval(of: $0) }]) { $1 }
        case "remove":
            let id = text("deviceId")
            guard unsaved.contains(id) || devices.contains(where: { $0["id"] as? String == id }) else { throw MailFailure(code: "notPaired") }
            devices.removeAll { $0["id"] as? String == id }
            permissions.removeAll()
            if mishaps[action] == nil { unsaved.remove(id) } else { unsaved.insert(id) }
            request = nil
            return status
        case "listen":
            guard fields["trusted"] as? Bool == true else { throw MailFailure(code: "denied") }
            guard address == nil else { throw MailFailure(code: "conflict") }
            address = text("address")
            return status
        case "invite":
            guard address != nil else { throw MailFailure(code: "unavailable") }
            return ["rows": Self.rows, "expiresAt": 1_800_000_120]
        case "cancelInvite":
            return NSNull()
        case "scan":
            guard prompts.isEmpty else { throw MailFailure(code: "conflict") }
            prompts = [["promptId": "desktop-prompt", "kind": "desktop", "name": "Spoke desktop", "code": Self.code,
                        "replaces": devices.first ?? NSNull()]]
            return prompts[0]
        case "approvePhone":
            guard text("code") == Self.code else { throw MailFailure(code: "code") }
            return try await pair(action, text("promptId"), with: Self.device(pairedAt: 1_800_000_000))
        case "approveDesktop":
            permissions.removeAll()
            let device = Self.device("Mac123", pairedAt: 1_800_000_000, name: "Spoke desktop")
            devices = devices.filter { $0["id"] as? String != device["id"] as? String }
            return try await pair(action, text("promptId"), with: device)
        case "decline":
            declined.insert(text("promptId"))
            guard prompts.contains(where: { $0["promptId"] as? String == text("promptId") }) else { throw MailFailure(code: "conflict") }
            hangUp(text("promptId"))
            return NSNull()
        case "beginWriting":
            guard let index = prompts.firstIndex(where: { $0["promptId"] as? String == text("promptId") }),
                  prompts[index]["writing"] as? Bool == false else { throw MailFailure(code: "conflict") }
            prompts[index]["writing"] = true
            return ["writingId": "writing", "instructions": "Fixed instructions", "prompt": "The brief as a prompt"]
        case "finishWriting":
            guard prompts.contains(where: { $0["promptId"] as? String == text("promptId") }), text("writingId") == "writing" else {
                throw MailFailure(code: "conflict")
            }
            hangUp(text("promptId"))
            returned.append(text("text"))
            return NSNull()
        case "reachability":
            return reachability
        case "prepare":
            let draft = try draft(fields)
            guard permissions.contains(draft.accountId) else { throw MailFailure(code: "denied") }
            guard let device = devices.first else { throw MailFailure(code: "notPaired") }
            requests += 1
            request = ("request \(requests)", draft)
            return ["requestId": "request \(requests)", "device": device, "brief": Self.brief, "expiresAt": 1_800_000_900]
        case "approveRequest":
            try advance(fields, from: "requestId", to: "approval")
            return ["approvalId": "approval"]
        case "sendRequest":
            try advance(fields, from: "approvalId", to: "waiting")
            try await waitForPerson(action, "request")
            try advance(fields, matching: "waiting", to: "proposal")
            return ["proposalId": "proposal", "message": answer, "text": Self.place(answer, in: try placesIn ?? draft(fields).body), "sourceIds": ["q1"],
                    "warnings": [["kind": "detail", "text": "Friday"]], "expiresAt": 1_800_000_900]
        case "apply":
            var draft = try draft(fields)
            try advance(fields, from: "proposalId", to: "")
            request = nil
            draft.body = Self.place(text("message"), in: draft.body)
            draft.revision += 1
            return try json(draft)
        case "dismiss":
            request = nil
            return NSNull()
        default:
            throw MailFailure(code: "invalid")
        }
    }

    // MARK: Parts

    /// Puts a message above what the library keeps: everything from the first line that looks like
    /// a signature or earlier mail, even if the user wrote more below that.
    nonisolated static func place(_ message: String, in body: String) -> String {
        let lines = body.components(separatedBy: "\n")
        let first = lines.firstIndex { $0.trimmingCharacters(in: .whitespaces) == "--" || $0.hasPrefix(">") || $0.hasSuffix(" wrote:") }
        guard let first else { return message }
        let own = lines[..<first].joined(separator: "\n").replacingOccurrences(of: "\\s+$", with: "", options: .regularExpression)
        let kept = body.dropFirst(own.count)
        return message + (kept.first?.isNewline == true ? "" : "\n\n") + kept
    }

    private var status: Fields {
        ["enabled": enabled, "devices": enabled ? devices : [], "address": address ?? NSNull()]
    }

    private func endSession() {
        session += 1
        (isOpen, address, prompts, request, declined) = (false, nil, [], nil, [])
    }

    private func holdsApproval(of prompt: Fields) -> Bool { prompt["kind"] as? String == "phone" && waiting.contains(prompt["promptId"] as! String) }
    private var waiting = Set<String>()

    private func pair(_ action: String, _ id: String, with device: Fields) async throws -> Fields {
        guard prompts.contains(where: { $0["promptId"] as? String == id }) else { throw MailFailure(code: "conflict") }
        waiting.insert(id)
        defer {
            waiting.remove(id)
            hangUp(id)
        }
        try await waitForPerson(action, id)
        devices.removeAll { $0["id"] as? String == device["id"] as? String }
        devices.append(device)
        unsaved = []
        return device
    }

    /// Ends with the session, with its task, or if someone declines.
    private func waitForPerson(_ action: String, _ id: String) async throws {
        let session = session
        while holds.contains(action) {
            if Task.isCancelled || session != self.session || declined.contains(id) || action == "sendRequest" && request == nil {
                if commitsLate { return }
                throw CancellationError()
            }
            try? await Task.sleep(for: .milliseconds(1))
        }
    }

    private func advance(_ fields: Fields, from key: String, to next: String) throws {
        try advance(fields, matching: fields[key] as! String, to: next)
    }

    /// Each handle works once, and only for the same draft.
    private func advance(_ fields: Fields, matching id: String, to next: String) throws {
        guard let request, request.id == id else { throw MailFailure(code: "unavailable") }
        guard try draft(fields) == request.draft, permissions.contains(request.draft.accountId) else { throw MailFailure(code: "conflict") }
        self.request?.id = next
    }

    private func draft(_ fields: Fields) throws -> ComposeDraft {
        let draft = try JSONDecoder().decode(ComposeDraft.self, from: JSONSerialization.data(withJSONObject: fields["draft"]!))
        XCTAssertEqual(fields["accountId"] as? String, draft.accountId)
        return draft
    }

    private func json(_ value: some Encodable) throws -> Any { try JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) }

    nonisolated static let rows = (0..<21).map { y in (0..<21).map { x in (x + y) % 2 == 0 ? "1" : "0" }.joined() }
}

/// The time, the app around a view, and what it did with both.
@MainActor
final class PairingWorld {
    var now = Date(timeIntervalSince1970: 1_800_000_000)
    /// How many more pauses between two looks can pass, or nil for any number.
    var looks: Int?
    private(set) var awake = 0
    private var report: (@MainActor (Bool) -> Void)?
    var isWatched: Bool { report != nil }

    func leaveSpoke() { report?(true) }
    func returnToSpoke() { report?(false) }

    var host: PairingHost {
        PairingHost(
            now: { self.now },
            sleep: { duration in
                // The pause between two looks passes by itself. Anything longer takes a change of `now`.
                let end = self.now + TimeInterval(duration.components.seconds)
                try await Task.sleep(for: .milliseconds(1))
                if duration == .seconds(1) {
                    while self.looks == 0 { try await Task.sleep(for: .milliseconds(1)) }
                    self.looks? -= 1
                }
                while duration > .seconds(1), self.now < end { try await Task.sleep(for: .milliseconds(1)) }
            },
            watchApp: { report in
                self.report = report
                return { self.report = nil }
            },
            stayAwake: {
                self.awake += 1
                return { self.awake -= 1 }
            },
            keepRunning: { {} })
    }
}

@MainActor
class PairingTestCase: XCTestCase {
    /// Waits for something that happens on its own.
    func eventually(_ what: String = "", file: StaticString = #filePath, line: UInt = #line,
                    _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(20)
        while !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Never happened: \(what)", file: file, line: line)
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(1))
        }
    }

    /// Long enough for anything that is about to happen.
    func settle() async throws { try await Task.sleep(for: .milliseconds(40)) }
}
