import Foundation

/// Search explains a thread's inclusion without changing its latest message.
struct SearchMatch: Codable, Hashable, Sendable, CustomStringConvertible {
    enum Field: String, Codable, Sendable {
        case body, subject, sender, recipients, filename
        /// The mail service found this message, but its body isn't available here.
        /// The text is a status to show as is, never an excerpt.
        case provider

        var label: String {
            switch self {
            case .body, .provider: ""
            case .subject: "Subject"
            case .sender: "From"
            case .recipients: "Recipient"
            case .filename: "File"
            }
        }
    }
    struct Hit: Codable, Hashable, Sendable {
        let start, length: Int
    }

    let messageId: String
    let at: Int64
    let folder: String
    let earlier: Bool
    let field: Field
    let text: String
    let highlights: [Hit]
    var bodyRange: Hit? = nil
    var quoted: Bool? = nil
    var description: String { "SearchMatch(<redacted>)" }

    var hasContext: Bool {
        earlier || quoted == true || folder != "inbox" || !highlights.isEmpty || (field == .provider && !text.isEmpty)
    }

    func showsLatest(in row: MailRow) -> Bool {
        guard row.folder != "drafts", earlier || folder == "drafts" || quoted == true else { return false }
        let preview = row.preview.trimmingCharacters(in: .whitespacesAndNewlines)
        return !preview.isEmpty && (field != .provider || preview != text.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private var date: Date { Date(timeIntervalSince1970: Double(at)) }
    private var quotation: String { quoted == true ? "Quoted text" : "" }

    private var place: String {
        switch folder {
        case "drafts": "Draft"
        case "archive": "Archive"
        case "sent": "Sent"
        case "trash": "Trash"
        case "spam": "Spam"
        case "inbox": ""
        default: "Other folder"
        }
    }

    func context(latest: Date, calendar: Calendar = .current) -> String {
        var time = ""
        if earlier && folder != "drafts" {
            var format = Date.FormatStyle(calendar: calendar, timeZone: calendar.timeZone)
            if calendar.isDate(date, inSameDayAs: latest) {
                format = format.hour().minute()
            } else {
                format = format.month(.abbreviated).day()
                if !calendar.isDate(date, equalTo: latest, toGranularity: .year) { format = format.year() }
            }
            time = "Earlier match · " + date.formatted(format)
        }
        return [time, place, quotation, field.label].filter { !$0.isEmpty }.joined(separator: " · ")
    }

    var spoken: String {
        let location = folder == "drafts" ? "Match in a draft" :
            earlier ? "Match in earlier message, " + date.formatted() : "Match in latest message"
        // Pause between the parts of a status instead of reading the separator.
        let passage = field == .provider ? text.replacingOccurrences(of: " · ", with: ", ") : text
        return [location, folder == "drafts" ? "" : place, quotation, field.label, passage]
            .filter { !$0.isEmpty }.joined(separator: ", ")
    }

    /// A corrupted highlight must never split a surrogate pair or hide the text.
    var ranges: [NSRange] {
        guard field != .provider else { return [] }
        let value = text as NSString
        let count = value.length
        func boundary(_ position: Int) -> Bool {
            position == count || !UTF16.isTrailSurrogate(value.character(at: position))
        }
        var result: [NSRange] = []
        var end = 0
        for hit in highlights {
            guard hit.start >= end, hit.start < count, hit.length > 0, hit.length <= count - hit.start else { return [] }
            let range = NSRange(location: hit.start, length: hit.length)
            guard boundary(range.location), boundary(NSMaxRange(range)) else { return [] }
            result.append(range)
            end = hit.start + hit.length
        }
        return result
    }

    /// A refresh can replace a body between reading the results and opening
    /// the thread. Never emphasize unrelated text at an old offset.
    func bodyHit(in message: MailMessage, for key: MailKey) -> NSRange? {
        guard field == .body, folder != "drafts", message.folder != "drafts",
              message.accountId == key.accountId, message.threadId == key.threadId,
              message.id == messageId, message.at == at, let hit = bodyRange,
              hit.start >= 0, hit.start < 65_536, let first = ranges.first,
              hit.length == first.length else { return nil }
        let selected = (text as NSString).substring(with: first)
        let units = message.body.utf16
        guard let start = units.index(units.startIndex, offsetBy: hit.start, limitedBy: units.endIndex),
              let end = units.index(start, offsetBy: hit.length, limitedBy: units.endIndex),
              units[start..<end].elementsEqual(selected.utf16) else { return nil }
        return NSRange(location: hit.start, length: hit.length)
    }

    /// Verify the result against the loaded conversation. The message could
    /// have moved or disappeared since search returned.
    func earlierMessage(in messages: [MailMessage], for key: MailKey) -> String? {
        guard earlier, folder != "drafts", !messageId.isEmpty,
              let index = messages.firstIndex(where: {
                  $0.id == messageId && $0.accountId == key.accountId && $0.threadId == key.threadId
                      && $0.at == at && $0.folder != "drafts"
              }), messages[(index + 1)...].contains(where: {
                  $0.accountId == key.accountId && $0.threadId == key.threadId && $0.folder != "drafts"
              }) else { return nil }
        return messageId
    }
}
