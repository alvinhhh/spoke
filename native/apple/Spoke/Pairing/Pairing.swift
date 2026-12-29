import Foundation

// MARK: Contract

/// The `pairing` op. `docs/paired-device-api.md` explains every field.
///
/// A phone asks the user's computer for the text of one reply. A person at each end reads the whole
/// request and agrees to it. Nothing here saves a draft or sends mail.
enum Pairing {
    /// Each case has exactly the fields of its action, because the engine refuses any others.
    enum Command: Sendable {
        case status, enable, disable, pause, poll
        case remove(deviceId: String)
        case decline(promptId: String)

        // Computer
        case listen(address: String, trusted: Bool)
        case invite, cancelInvite
        case approvePhone(promptId: String, code: String)
        case beginWriting(promptId: String)
        case finishWriting(promptId: String, writingId: String, text: String)

        // Phone
        case scan(invitation: String)
        case approveDesktop(promptId: String)
        case reachability
        /// Changes nothing if `enabled` is nil.
        case permission(accountId: String, enabled: Bool?, deviceId: String? = nil)
        case prepare(ComposeDraft, instruction: String)
        case approveRequest(ComposeDraft, requestId: String)
        case sendRequest(ComposeDraft, approvalId: String)
        case apply(ComposeDraft, proposalId: String, message: String)
        case dismiss(accountId: String, handle: String)
    }

    struct Device: Decodable, Equatable, Identifiable, Sendable {
        /// Made from the device's key. Names can repeat, but this can't.
        let id: String
        let name: String
        let pairedAt: Int64
        let lastSeen: Int64?

        /// Goes with the name everywhere, to tell apart devices that share one.
        var tag: String { String(id.suffix(6)) }
        /// Both in one line, such as for a question about removing it.
        var title: String { "“\(name)” (\(tag))" }
        var pairedDate: Date { Date(timeIntervalSince1970: Double(pairedAt)) }
        var lastSeenDate: Date? { lastSeen.map { Date(timeIntervalSince1970: Double($0)) } }

        /// Whether both are the same pairing. Pairing again makes a new one, and contact only
        /// changes `lastSeen`.
        func isSamePairing(as other: Device) -> Bool { id == other.id && pairedAt == other.pairedAt }
    }

    struct Status: Decodable, Equatable, Sendable {
        let enabled: Bool
        /// The phones of a computer, or the one computer of a phone.
        let devices: [Device]
        /// Where a computer accepts connections, or nil if it doesn't.
        let address: String?
    }

    enum Reachability: String, Decodable, Sendable {
        case online, offline, notPaired, wrongDevice
        /// The computer's user removed this phone.
        case refused
    }

    /// Whether one mailbox may ask the computer at all. Each request still needs its own approval.
    struct Permission: Decodable, Equatable, Sendable { let enabled: Bool }

    /// All that leaves the phone, word for word.
    struct Brief: Decodable, Equatable, Sendable {
        struct Excerpt: Decodable, Equatable, Sendable {
            /// The phone's user wrote it.
            let mine: Bool
            let text: String
        }
        let instruction: String
        /// Oldest first.
        let excerpts: [Excerpt]
    }

    /// A phone that scanned this computer's code. It can call itself anything, so only the digits
    /// on its screen prove which phone it is.
    struct PhonePrompt: Decodable, Equatable, Identifiable, Sendable {
        let promptId, name: String
        /// The entry that this same phone already has here.
        let replaces: Device?
        var id: String { promptId }
    }

    /// The computer whose code this phone scanned.
    struct DesktopPrompt: Decodable, Equatable, Identifiable, Sendable {
        let promptId, name: String
        /// Six digits to type on the computer.
        let code: String
        /// The other computer that this phone would forget.
        let replaces: Device?
        var id: String { promptId }
    }

    struct DraftPrompt: Decodable, Equatable, Identifiable, Sendable {
        let promptId: String
        let device: Device
        let brief: Brief
        /// Writing began. It can't begin again, only finish or be declined.
        let writing: Bool
        var id: String { promptId }
    }

    /// Something that waits for a decision. One that the engine is already acting on isn't listed.
    enum Prompt: Decodable, Equatable, Sendable {
        case phone(PhonePrompt)
        case desktop(DesktopPrompt)
        case draft(DraftPrompt)

        private enum CodingKeys: CodingKey { case kind }

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            switch try fields.decode(String.self, forKey: .kind) {
            case "phone": self = .phone(try PhonePrompt(from: decoder))
            case "desktop": self = .desktop(try DesktopPrompt(from: decoder))
            case "draft": self = .draft(try DraftPrompt(from: decoder))
            default: throw DecodingError.dataCorruptedError(forKey: .kind, in: fields, debugDescription: "Unknown prompt")
            }
        }
    }

    struct Poll: Decodable, Sendable {
        let status: Status
        let prompts: [Prompt]

        private enum CodingKeys: CodingKey { case prompts }

        init(from decoder: Decoder) throws {
            status = try Status(from: decoder)
            prompts = try decoder.container(keyedBy: CodingKeys.self).decode([Prompt].self, forKey: .prompts)
        }

        var phones: [PhonePrompt] { prompts.compactMap { if case .phone(let prompt) = $0 { prompt } else { nil } } }
        var desktops: [DesktopPrompt] { prompts.compactMap { if case .desktop(let prompt) = $0 { prompt } else { nil } } }
        var drafts: [DraftPrompt] { prompts.compactMap { if case .draft(let prompt) = $0 { prompt } else { nil } } }
    }

    /// The QR code that a phone scans. It works like a password, so it is only ever drawn.
    struct Invitation: Decodable, Equatable, Sendable {
        /// Row by row, true where it is black.
        let modules: [[Bool]]
        let expiresAt: Int64
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }

        private enum CodingKeys: CodingKey { case rows, expiresAt }

        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            let rows = try fields.decode([String].self, forKey: .rows)
            let isCode = (21...177).contains(rows.count) && rows.count % 4 == 1 && rows.allSatisfy { row in
                row.utf8.count == rows.count && row.utf8.allSatisfy { $0 == UInt8(ascii: "0") || $0 == UInt8(ascii: "1") }
            }
            guard isCode else {
                throw DecodingError.dataCorruptedError(forKey: .rows, in: fields, debugDescription: "Not a QR code")
            }
            modules = rows.map { row in row.utf8.map { $0 == UInt8(ascii: "1") } }
            expiresAt = try fields.decode(Int64.self, forKey: .expiresAt)
        }
    }

    /// What the model on the computer gets, and nothing else.
    struct Order: Decodable, Sendable { let writingId, instructions, prompt: String }

    /// A request as the user has to approve it. Nothing has left the phone.
    struct Preview: Decodable, Equatable, Sendable {
        let requestId: String
        let device: Device
        let brief: Brief
        let expiresAt: Int64
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }
    }

    struct Approval: Decodable, Sendable { let approvalId: String }

    struct Proposal: Decodable, Equatable, Sendable {
        let proposalId: String
        /// Only what came back, without the draft's signature and quoted mail.
        let message: String
        /// The draft's whole body with that message in place of the user's own.
        let text: String
        let sourceIds: [String]
        let warnings: [WritingWarning]
        let expiresAt: Int64
        var expiry: Date { Date(timeIntervalSince1970: Double(expiresAt)) }

        /// What stays below any message in this draft. Only the engine decides where that begins,
        /// because it also keeps what the user wrote below or between quoted lines.
        var kept: Substring { text.dropFirst(message.count).drop(while: \.isWhitespace) }
    }

    /// The longest instruction, in bytes.
    static let maximumInstruction = 1024
}

extension Pairing.Command: Encodable {
    private enum Key: String, CodingKey {
        case op, action, deviceId, promptId, address, trusted, code, writingId, text, invitation
        case accountId, enabled, draft, instruction, requestId, approvalId, proposalId, message, handle
    }

    var action: String {
        switch self {
        case .status: return "status"
        case .enable: return "enable"
        case .disable: return "disable"
        case .pause: return "pause"
        case .poll: return "poll"
        case .remove: return "remove"
        case .decline: return "decline"
        case .listen: return "listen"
        case .invite: return "invite"
        case .cancelInvite: return "cancelInvite"
        case .approvePhone: return "approvePhone"
        case .beginWriting: return "beginWriting"
        case .finishWriting: return "finishWriting"
        case .scan: return "scan"
        case .approveDesktop: return "approveDesktop"
        case .reachability: return "reachability"
        case .permission: return "permission"
        case .prepare: return "prepare"
        case .approveRequest: return "approveRequest"
        case .sendRequest: return "sendRequest"
        case .apply: return "apply"
        case .dismiss: return "dismiss"
        }
    }

    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: Key.self)
        try fields.encode("pairing", forKey: .op)
        try fields.encode(action, forKey: .action)

        func put(_ value: String, _ key: Key) throws { try fields.encode(value, forKey: key) }
        /// A draft always goes with its own account.
        func put(_ draft: ComposeDraft) throws {
            try fields.encode(draft.accountId, forKey: .accountId)
            try fields.encode(draft, forKey: .draft)
        }

        switch self {
        case .status, .enable, .disable, .pause, .poll, .invite, .cancelInvite, .reachability:
            break
        case .remove(let deviceId):
            try put(deviceId, .deviceId)
        case .decline(let promptId), .beginWriting(let promptId), .approveDesktop(let promptId):
            try put(promptId, .promptId)
        case .listen(let address, let trusted):
            try put(address, .address)
            try fields.encode(trusted, forKey: .trusted)
        case .approvePhone(let promptId, let code):
            try put(promptId, .promptId)
            try put(code, .code)
        case .finishWriting(let promptId, let writingId, let text):
            try put(promptId, .promptId)
            try put(writingId, .writingId)
            try put(text, .text)
        case .scan(let invitation):
            try put(invitation, .invitation)
        case .permission(let accountId, let enabled, let deviceId):
            try put(accountId, .accountId)
            if let deviceId { try put(deviceId, .deviceId) }
            try fields.encodeIfPresent(enabled, forKey: .enabled)
        case .prepare(let draft, let instruction):
            try put(draft)
            try put(instruction, .instruction)
        case .approveRequest(let draft, let requestId):
            try put(draft)
            try put(requestId, .requestId)
        case .sendRequest(let draft, let approvalId):
            try put(draft)
            try put(approvalId, .approvalId)
        case .apply(let draft, let proposalId, let message):
            try put(draft)
            try put(proposalId, .proposalId)
            try put(message, .message)
        case .dismiss(let accountId, let handle):
            try put(accountId, .accountId)
            try put(handle, .handle)
        }
    }
}

// MARK: Privacy

/// Holds mail, a name, a code or a handle, so printing it shows only its type.
protocol PairingSecret: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {}

extension PairingSecret {
    var description: String { "Pairing.\(Self.self)" }
    var debugDescription: String { description }
    var customMirror: Mirror { Mirror(self, children: []) }
}

extension Pairing.Command: PairingSecret {
    var description: String { "Pairing.Command(\(action))" }
}
extension Pairing.Device: PairingSecret {}
extension Pairing.Status: PairingSecret {}
extension Pairing.Brief: PairingSecret {}
extension Pairing.Brief.Excerpt: PairingSecret {}
extension Pairing.PhonePrompt: PairingSecret {}
extension Pairing.DesktopPrompt: PairingSecret {}
extension Pairing.DraftPrompt: PairingSecret {}
extension Pairing.Prompt: PairingSecret {}
extension Pairing.Poll: PairingSecret {}
extension Pairing.Invitation: PairingSecret {}
extension Pairing.Order: PairingSecret {}
extension Pairing.Preview: PairingSecret {}
extension Pairing.Approval: PairingSecret {}
extension Pairing.Proposal: PairingSecret {}

extension String {
    /// Leaves out what a reader can't see, such as characters that reorder text. The engine leaves
    /// that out of what the model gets as well, so both see the same.
    var visibleText: String {
        var shown = UnicodeScalarView()
        for scalar in replacingOccurrences(of: "\r\n", with: "\n").unicodeScalars {
            switch scalar.value {
            case 0x09, 0x0A: shown.append(scalar)
            case 0x0B, 0x0C, 0x0D, 0x85, 0x2028, 0x2029: shown.append("\n")
            // These join emoji and the letters of some scripts.
            case 0x200C, 0x200D, 0xFE0E, 0xFE0F: shown.append(scalar)
            case 0x2800, 0xFFF9...0xFFFC: continue
            default:
                let properties = scalar.properties
                if properties.isDefaultIgnorableCodePoint { continue }
                if [.control, .privateUse].contains(properties.generalCategory) { continue }
                shown.append(scalar)
            }
        }
        return String(shown)
    }
}

// MARK: Commands

/// Typed calls to the engine. Each gets a worker of its own, so one that waits for a person never
/// holds up one that stops or removes something. Cancelling the task ends the wait.
///
/// A cancelled call can still have done its work, so look at the status afterwards.
struct PairingClient: Sendable {
    private let engine: any AccountEngine

    init(engine: any AccountEngine) { self.engine = engine }

    func status() async throws -> Pairing.Status { try await call(.status) }
    func enable() async throws -> Pairing.Status { try await call(.enable) }
    func disable() async throws { try await perform(.disable) }
    func pause() async throws { try await perform(.pause) }
    func poll() async throws -> Pairing.Poll { try await call(.poll) }
    func remove(_ deviceId: String) async throws -> Pairing.Status { try await call(.remove(deviceId: deviceId)) }
    func decline(_ promptId: String) async throws { try await perform(.decline(promptId: promptId)) }

    // MARK: Computer

    /// `trusted` is the user's answer to a question that named this address.
    func listen(on address: String, trusted: Bool) async throws -> Pairing.Status {
        try await call(.listen(address: address, trusted: trusted))
    }

    func invite() async throws -> Pairing.Invitation { try await call(.invite) }
    func cancelInvite() async throws { try await perform(.cancelInvite) }

    /// Waits for the phone's user to agree too, for up to two minutes.
    func approvePhone(_ promptId: String, code: String) async throws -> Pairing.Device {
        try await call(.approvePhone(promptId: promptId, code: code))
    }

    func beginWriting(_ promptId: String) async throws -> Pairing.Order {
        try await call(.beginWriting(promptId: promptId))
    }

    func finishWriting(_ promptId: String, _ order: Pairing.Order, text: String) async throws {
        try await perform(.finishWriting(promptId: promptId, writingId: order.writingId, text: text))
    }

    // MARK: Phone

    /// `invitation` is the text of the code just as the camera read it.
    func scan(_ invitation: String) async throws -> Pairing.DesktopPrompt {
        guard case .desktop(let prompt) = try await call(.scan(invitation: invitation)) as Pairing.Prompt else {
            throw MailFailure(code: "invalid")
        }
        return prompt
    }

    /// Waits for the code to be typed on the computer, for up to two minutes.
    func approveDesktop(_ promptId: String) async throws -> Pairing.Device {
        try await call(.approveDesktop(promptId: promptId))
    }

    func reachability() async throws -> Pairing.Reachability { try await call(.reachability) }

    /// Off until the user turns it on for this mailbox.
    func isAllowed(_ accountId: String) async throws -> Bool {
        let permission: Pairing.Permission = try await call(.permission(accountId: accountId, enabled: nil))
        return permission.enabled
    }

    /// Turning it off also ends whatever this mailbox has open.
    func allow(_ allowed: Bool, _ accountId: String, deviceId: String?) async throws {
        let permission: Pairing.Permission = try await call(.permission(accountId: accountId, enabled: allowed, deviceId: allowed ? deviceId : nil))
        guard permission.enabled == allowed else { throw MailFailure(code: "conflict") }
    }

    /// Shows what a request would contain. Nothing leaves the phone.
    func prepare(_ draft: ComposeDraft, instruction: String) async throws -> Pairing.Preview {
        try await call(.prepare(draft, instruction: instruction))
    }

    /// Records that the user agreed to exactly this preview. Nothing leaves the phone.
    func approve(_ preview: Pairing.Preview, draft: ComposeDraft) async throws -> Pairing.Approval {
        try await call(.approveRequest(draft, requestId: preview.requestId))
    }

    /// Sends the brief and waits for the text, until the approval runs out.
    func send(_ approval: Pairing.Approval, draft: ComposeDraft) async throws -> Pairing.Proposal {
        let proposal: Pairing.Proposal = try await call(.sendRequest(draft, approvalId: approval.approvalId))
        guard proposal.text.hasPrefix(proposal.message), draft.body.hasSuffix(proposal.kept) else { throw MailFailure(code: "conflict") }
        return proposal
    }

    /// Returns the draft with this message above what stays in it, and with no other change. The
    /// engine refuses if anything changed since the preview. It saves nothing.
    func apply(_ proposal: Pairing.Proposal, draft: ComposeDraft, message: String) async throws -> ComposeDraft {
        let revised: ComposeDraft = try await call(.apply(draft, proposalId: proposal.proposalId, message: message))
        var expected = draft
        expected.body = revised.body
        expected.revision += 1
        let gap = revised.body.dropFirst(message.count).dropLast(proposal.kept.count)
        guard revised == expected, revised.body.hasPrefix(message), revised.body.hasSuffix(proposal.kept),
              gap.allSatisfy(\.isWhitespace) else { throw MailFailure(code: "conflict") }
        return revised
    }

    /// Drops a request and whatever came of it. `handle` is any ID that it has had.
    func dismiss(_ handle: String, accountId: String) async throws {
        try await perform(.dismiss(accountId: accountId, handle: handle))
    }

    /// The messages behind a suggestion, in the order of the conversation.
    func sources(of proposal: Pairing.Proposal, draft: ComposeDraft) async throws -> [MailMessage] {
        guard let threadId = draft.threadId else { throw MailFailure(code: "conflict") }
        let request = MailRequest(op: "thread", accountId: draft.accountId, threadId: threadId)
        let thread: [MailMessage] = try await engine.extensionCall(request, lane: .read)
        let sources = thread.filter {
            $0.accountId == draft.accountId && $0.threadId == threadId && proposal.sourceIds.contains($0.id)
        }
        guard Set(sources.map(\.id)) == Set(proposal.sourceIds) else { throw MailFailure(code: "conflict") }
        return sources
    }

    private func call<T: Decodable & Sendable>(_ command: Pairing.Command) async throws -> T {
        try await engine.extensionCall(command, lane: .sync)
    }

    private func perform(_ command: Pairing.Command) async throws {
        try await engine.extensionPerform(command, lane: .sync)
    }
}

// MARK: Problems

extension Pairing {
    struct Notice: Equatable {
        let text: String
        var isProblem = true
    }

    enum Failure: Error { case stillListening, networkChanged }

    enum Operation: Sendable {
        case open, enable
        // Computer
        case listen, invite, approvePhone, write
        // Phone
        case scan, approveDesktop, check, allow, prepare, send, apply
    }

    /// Both devices had saved the pairing when the user ended it.
    static func pairedAnyway(_ device: Device) -> Notice {
        Notice(text: "\(device.title) was paired before this could stop. Remove it if you don’t want that.")
    }

    /// Says what went wrong without repeating anything from the other device.
    static func explain(_ error: Error, during operation: Operation) -> String {
        if let error = error as? DeviceModelError { return error.localizedDescription }
        switch error as? Failure {
        case .stillListening: return "Spoke couldn’t confirm that it stopped listening. Quit Spoke to be sure."
        case .networkChanged: return "The network changed. Check it and try again."
        case nil: break
        }
        switch (operation, (error as? MailFailure)?.code) {
        case (_, "unsupported"):
            return "The other device has a different version of Spoke. Update both."
        case (.open, "locked"), (.enable, "locked"):
            return "Pairing is locked. Unlock this device and try again."
        case (.open, _): return "Couldn’t open pairing. Try again, or turn it off and pair again."
        case (.enable, _): return "Couldn’t turn on pairing. Try again."

        case (.listen, "offline"): return "This address or port is in use or gone."
        case (.listen, "address"): return "Spoke only listens on a private network."
        case (.listen, _): return "Couldn’t start listening. Try again."
        case (.invite, _): return "Couldn’t make a code. Try again."
        case (.approvePhone, "code"): return "That code doesn’t match. Check the phone and try again."
        case (.approvePhone, "invalid"): return "Enter the six digits on the phone."
        case (.approvePhone, "declined"): return "Not paired. The phone declined, or the code was wrong three times."
        case (.approvePhone, "expired"): return "Not paired. Two minutes passed. Show a new code."
        case (.approvePhone, "busy"): return "Not paired. This computer already has eight phones. Remove one first."
        case (.approvePhone, _): return "Not paired. The phone is gone. Show a new code."
        case (.write, "notPaired"): return "This phone isn’t paired any more."
        case (.write, "expired"): return "The time to answer is over."
        case (.write, "tooLarge"), (.write, "failed"): return "The model wrote nothing that can be returned."
        case (.write, _): return "The phone stopped waiting."

        case (.scan, "invalid"), (.scan, "tooLarge"): return "This isn’t a Spoke pairing code."
        case (.scan, "address"): return "This code leads outside your private network."
        case (.scan, "invitation"): return "This code was used or has expired. Show a new one on your computer."
        case (.scan, "wrongDevice"): return "Another device answered. Show a new code on your computer."
        case (.scan, "offline"):
            return "Couldn’t reach your computer. Use the same network on both, and allow Local Network for Spoke in Settings."
        case (.scan, _): return "Couldn’t connect. Scan the code again."
        case (.approveDesktop, "declined"): return "Not paired. Your computer declined."
        case (.approveDesktop, "expired"): return "Not paired. Two minutes passed. Scan a new code."
        case (.approveDesktop, "stale"): return "Not paired. The paired computer changed. Scan a new code."
        case (.approveDesktop, _): return "Not paired. The connection ended. Scan a new code."
        case (.check, _): return "Couldn’t check the connection. Try again."

        case (.allow, _): return "Couldn’t change this. Try again."
        case (.prepare, "denied"): return "This mailbox can’t ask your computer yet."
        case (.prepare, "tooLarge"): return "Shorten what you ask for."
        case (.prepare, "invalid"):
            return "There is nothing to share here. Shorten long text and check the addresses in To and Cc."
        case (.send, "declined"): return "Your computer declined."
        case (.send, "failed"): return "Your computer couldn’t write a reply."
        case (.send, "offline"): return "The connection to your computer ended."
        case (.send, "busy"), (.send, "replayed"): return "Your computer has too many open requests."
        case (.send, "wrongDevice"): return "Another device answered at your computer’s address."
        case (.send, "invalid"), (.send, "protocol"), (.send, "tooLarge"): return "The answer had no usable text."
        case (_, "notPaired"): return "This phone isn’t paired any more."
        case (_, "expired"): return "The time to use this is over."
        case (_, "conflict"), (_, "stale"), (_, "scope"): return "Your message or this conversation changed."
        case (_, "unavailable"): return "This request is over."
        default: return "Spoke couldn’t finish this. Try again."
        }
    }
}
