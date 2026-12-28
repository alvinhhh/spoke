import Foundation

/// A reason the draft cannot go to the outbox yet.
enum DraftIssue: Equatable, Hashable, Sendable {
    case noAccount
    case accountUnavailable
    case noRecipients
    case incompleteAddress(String)
    case sendTimePassed
    case reminderTooEarly
    case attachmentsTooLarge(limit: Int)

    var message: String {
        switch self {
        case .noAccount: return "This message has no account to send from. Start a new message from an account."
        case .accountUnavailable: return "The account for this message is not signed in on this device."
        case .noRecipients: return "Add at least one recipient."
        case .incompleteAddress(let text): return "“\(text)” is not one complete email address."
        case .sendTimePassed: return "The scheduled time has passed. Choose another time, or remove it to send now."
        case .reminderTooEarly: return "The follow-up reminder must be after the message is sent."
        case .attachmentsTooLarge(let limit):
            return "Attachments are over the \(limit.formatted(.byteCount(style: .file))) limit. Remove one to send."
        }
    }
}

extension ComposeDraft {
    /// A reply needs more than a signature or its delimiter.
    /// Text below the signature may be a postscript or an inline reply.
    func emptyReply(signature: String) -> Bool {
        guard threadId != nil, attachments.isEmpty else { return false }
        let text = body.drop(while: \.isWhitespace)
        guard !text.isEmpty else { return true }
        guard text.hasPrefix("--") else { return false }
        if text.dropFirst(2).allSatisfy(\.isWhitespace) { return true }
        guard !signature.isEmpty,
              let end = text.firstIndex(where: { $0 == "\n" || $0 == "\r" || $0 == "\r\n" }),
              text[..<end].dropFirst(2).allSatisfy(\.isWhitespace) else { return false }
        func normalized(_ value: String) -> String {
            value.trimmingCharacters(in: .whitespacesAndNewlines)
                .replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\r", with: "\n")
        }
        let expected = normalized(signature)
        return normalized(String(text[end...])) == expected
    }

    func issues(identities: [ComposerIdentity], attachmentLimit: Int, undoSendSeconds: Int = 10, now: Date = Date()) -> [DraftIssue] {
        var issues: [DraftIssue] = []
        if !identities.contains(where: { $0.accountId == accountId }) {
            issues.append(accountId.isEmpty ? .noAccount : .accountUnavailable)
        }
        let recipients = [to, cc, bcc].flatMap { RecipientFieldState($0).recipients }
        if recipients.isEmpty { issues.append(.noRecipients) }
        issues += recipients.filter { !$0.isValid }.map { .incompleteAddress($0.raw) }

        let current = now.unixSeconds
        if let sendAt, sendAt <= current { issues.append(.sendTimePassed) }
        let earliest = current + Int64(sendAt == nil ? undoSendSeconds : 10)
        if let remindAt, remindAt <= max(earliest, sendAt ?? current) { issues.append(.reminderTooEarly) }
        if attachments.reduce(0, { $0 + $1.byteCount }) > attachmentLimit {
            issues.append(.attachmentsTooLarge(limit: attachmentLimit))
        }
        return issues
    }
}

struct TimeOption: Equatable, Sendable, Identifiable {
    var title: String
    var date: Date

    var id: String { title }

    static func sending(now: Date, calendar: Calendar = .current) -> [TimeOption] {
        var options: [TimeOption] = []
        if calendar.component(.hour, from: now) < 16,
           let evening = calendar.date(bySettingHour: 18, minute: 0, second: 0, of: now) {
            options.append(TimeOption(title: "This evening", date: evening))
        }
        let morning = DateComponents(hour: 8, minute: 0)
        guard let tomorrow = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)),
              let tomorrowMorning = calendar.date(bySettingHour: 8, minute: 0, second: 0, of: tomorrow)
        else { return options }
        options.append(TimeOption(title: "Tomorrow morning", date: tomorrowMorning))

        var monday = morning
        monday.weekday = 2
        if let next = calendar.nextDate(after: tomorrowMorning, matching: monday, matchingPolicy: .nextTime) {
            options.append(TimeOption(title: "Monday morning", date: next))
        }
        return options
    }

    /// Reminder times counted from when the message goes out.
    static func reminding(after sent: Date, calendar: Calendar = .current) -> [TimeOption] {
        [("1 day", 1), ("3 days", 3), ("1 week", 7)].compactMap { title, days in
            calendar.date(byAdding: .day, value: days, to: sent).map {
                TimeOption(title: "\(title) after sending", date: $0)
            }
        }
    }
}

extension Date {
    var unixSeconds: Int64 { Int64(timeIntervalSince1970.rounded(.down)) }
    init(unixSeconds: Int64) { self.init(timeIntervalSince1970: TimeInterval(unixSeconds)) }

    var composerText: String { formatted(date: .abbreviated, time: .shortened) }

    func deliveryTime(relativeTo now: Date, calendar: Calendar = .current, locale: Locale = .current) -> String {
        let style = Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, calendar: calendar,
                                     timeZone: calendar.timeZone)
        if calendar.isDate(self, inSameDayAs: now) {
            return "Today at \(formatted(style))"
        }
        if let tomorrow = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)),
           calendar.isDate(self, inSameDayAs: tomorrow) {
            return "Tomorrow at \(formatted(style))"
        }
        return formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: locale,
                                          calendar: calendar, timeZone: calendar.timeZone))
    }
}
