import Foundation

/// One message for each person in To. This is exactly what the user confirmed: who gets a copy
/// and which delivery options every copy uses. A change to either one needs a new confirmation.
struct SeparateSend: Equatable, Sendable {
    static let limit = 2...25

    let recipients: [String]
    let delivery: DeliveryTracking.Selection

    init?(_ draft: ComposeDraft, delivery: DeliveryTracking.Selection) {
        guard delivery.accountId == draft.accountId, let recipients = Self.recipients(in: draft) else { return nil }
        self.recipients = recipients
        self.delivery = delivery
    }

    /// The distinct addresses in To, or nil if this draft cannot be sent separately.
    static func recipients(in draft: ComposeDraft) -> [String]? {
        guard draft.threadId == nil, problem(in: draft) == nil else { return nil }
        let people = RecipientFieldState(draft.to).recipients
        return people.allSatisfy(\.isValid) ? people.map(\.address) : nil
    }

    /// There is nothing to separate until two people are in To.
    static func isOffered(for draft: ComposeDraft) -> Bool {
        draft.threadId == nil && RecipientFieldState(draft.to).recipients.filter(\.isValid).count > 1
    }

    static func problem(in draft: ComposeDraft) -> String? {
        guard draft.cc.allSatisfy(\.isWhitespace), draft.bcc.allSatisfy(\.isWhitespace) else {
            return "Move everyone to To, or remove Cc and Bcc, to send separately."
        }
        let (complete, rest) = RecipientFieldState.split(draft.to)
        let count = RecipientFieldState(draft.to).recipients.count
        if (complete + [rest]).filter({ !$0.trimmingCharacters(in: .whitespaces).isEmpty }).count != count {
            return "Remove repeated addresses from To to send separately."
        }
        guard limit.contains(count) else {
            return "Add \(limit.lowerBound) to \(limit.upperBound) different people in To to send separately."
        }
        return nil
    }

    func title(for draft: ComposeDraft) -> String {
        draft.sendAt == nil ? "Send separately to \(recipients.count) people?"
            : "Schedule \(recipients.count) separate messages?"
    }

    func details(for draft: ComposeDraft, from sender: String) -> String {
        (["From: \(sender)", "To:\n" + recipients.joined(separator: "\n")] + notes(for: draft)).joined(separator: "\n\n")
    }

    /// Everything to check besides the sender and the people.
    func notes(for draft: ComposeDraft) -> [String] {
        var parts = ["Each person gets their own message and sees only their own address in To."]
        if draft.subject.allSatisfy(\.isWhitespace) { parts.append("There is no subject.") }
        if let sendAt = draft.sendAt { parts.append("Scheduled for \(Date(unixSeconds: sendAt).composerText).") }
        if let remindAt = draft.remindAt {
            parts.append("Each message has its own reminder for \(Date(unixSeconds: remindAt).composerText) if that person doesn’t reply.")
        }
        if delivery.pixel {
            let service = delivery.origin.map { " through " + (URL(string: $0)?.host ?? $0) } ?? ""
            parts.append("Image tracking requested\(service) for every message.")
        }
        if delivery.receipt { parts.append("Read receipt requested for every message.") }
        parts.append("“Sent with Spoke” footer: \(delivery.spokeFooter ? "on" : "off").")
        return parts
    }

    /// The approved options, which the engine compares with the current ones before it queues anything.
    struct Delivery: Encodable, Equatable, Sendable {
        let origin: String?
        let pixel, receipt, spokeFooter: Bool

        init(_ choice: DeliveryTracking.Selection) {
            origin = choice.origin
            pixel = choice.pixel
            receipt = choice.receipt
            spokeFooter = choice.spokeFooter
        }

        private enum CodingKeys: String, CodingKey { case origin, pixel, receipt, spokeFooter }

        func encode(to encoder: Encoder) throws {
            var fields = encoder.container(keyedBy: CodingKeys.self)
            // No service is a choice too, so it is an explicit null.
            try fields.encode(origin, forKey: .origin)
            try fields.encode(pixel, forKey: .pixel)
            try fields.encode(receipt, forKey: .receipt)
            try fields.encode(spokeFooter, forKey: .spokeFooter)
        }
    }
}

/// One message to everyone, for a draft that was queued with Send separately before. The user may
/// still expect private copies, so the addresses are confirmed first.
enum GroupSend {
    static func needsApproval(for draft: ComposeDraft) -> Bool {
        func entries(_ field: String) -> Int {
            let (complete, rest) = RecipientFieldState.split(field)
            return (complete + [rest]).filter { !$0.allSatisfy(\.isWhitespace) }.count
        }
        return entries(draft.to) > 1 || entries(draft.cc) > 0 || entries(draft.bcc) > 0
    }

    static func title(for draft: ComposeDraft) -> String {
        (draft.sendAt == nil ? "Send" : "Schedule") + " one message to everyone?"
    }

    static func audience(of draft: ComposeDraft) -> [(title: String, addresses: [String])] {
        [("To", draft.to), ("Cc", draft.cc), ("Bcc (hidden from the others)", draft.bcc)]
            .map { ($0.0, RecipientFieldState($0.1).recipients.map(\.address)) }
            .filter { !$0.1.isEmpty }
    }

    static func notes(for draft: ComposeDraft, canSeparate: Bool) -> [String] {
        let visible = [("To", draft.to), ("Cc", draft.cc)]
            .filter { !$0.1.allSatisfy(\.isWhitespace) }.map(\.0).joined(separator: " and ")
        var parts = ["You chose Send separately for this draft before. This is one message instead."
            + (visible.isEmpty ? "" : " Everyone who gets it can see who is in \(visible).")]
        if canSeparate { parts.append("To keep addresses private, cancel and choose Send separately.") }
        if draft.subject.allSatisfy(\.isWhitespace) { parts.append("There is no subject.") }
        if let sendAt = draft.sendAt { parts.append("Scheduled for \(Date(unixSeconds: sendAt).composerText).") }
        return parts
    }

    static func details(for draft: ComposeDraft, from sender: String, canSeparate: Bool) -> String {
        (["From: \(sender)"] + audience(of: draft).map { "\($0.title):\n" + $0.addresses.joined(separator: "\n") }
            + notes(for: draft, canSeparate: canSeparate)).joined(separator: "\n\n")
    }
}

extension MailFailure {
    var separateSendDescription: String {
        switch code {
        case "deliveryChanged": return "Delivery options changed. Review them and choose Send separately again."
        case "invalid": return "Check the addresses, dates and attachment size."
        case "tooLarge": return "The separate messages are too large together. Use smaller attachments or fewer people."
        default: return errorDescription ?? "Try again."
        }
    }
}
