#if os(macOS)
import SwiftUI

/// Set by the host when a reply is written below the message it answers. The host owns the
/// height. Without it the composer is a window of its own.
struct InlineReplyLayout {
    enum Envelope { case folded, subject, copies }
    var resize: ((Envelope) -> Void)?
    /// Whether the reply has the whole window.
    let expanded: Bool
    /// From the left edge of the composer to the reply text.
    let leading: CGFloat
    /// Nil until the original has been read.
    let originalSubject: String?

    /// Its sender and time can be read right above the reply.
    var headerVisible = true
    var hasBackButton = false
    var showsOriginal: Bool { !expanded && headerVisible && originalSubject != nil }

    func canFold(_ draft: ComposeDraft) -> Bool {
        guard !expanded, let originalSubject, !ReplyRecipients(draft).needsFields else { return false }
        // Only the default reply subject is implicit when the original is in view.
        let expected = originalSubject.prefix(3).lowercased() == "re:" ? originalSubject : "Re: \(originalSubject)"
        return draft.subject == expected
    }

    /// Switches between the two heights.
    let toggle: () -> Void
}

extension InlineReplyLayout {
    /// Below this the rows around the text are tighter, so that a whole short reply stays in view.
    static func isShort(_ height: CGFloat) -> Bool { height < 320 }

    /// `newer` counts the messages after the one being answered. It is nil until that message was
    /// read, and again when the conversation changes, so that nothing outdated is called the latest.
    static func title(newer: Int?) -> String {
        guard let newer else { return "Reply" }
        return newer == 0 ? "Reply to latest" : "Reply to earlier message"
    }

    /// Like the time beside the message above, which has no date when it is from today.
    static func time(_ target: ReplyTarget, _ locale: Locale, now: Date = .now) -> String {
        guard Calendar.autoupdatingCurrent.isDate(target.date, inSameDayAs: now) else {
            return target.time(locale, now: now)
        }
        return target.date.formatted(Date.FormatStyle(locale: locale).hour().minute())
    }
}

extension EnvironmentValues {
    @Entry var inlineReply: InlineReplyLayout?
}

extension ComposerColumn {
    init(replyInset: CGFloat) {
        leading = replyInset
        trailing = replyInset
    }

    /// The longest line of a reply, close to the messages above it.
    static let replyMeasure: CGFloat = 700

    /// Starts the text where the host asks. It moves left only when lines would get too short,
    /// such as beside a writing panel.
    init(width: CGFloat, labelWidth: CGFloat, stacksLabels: Bool = false, replyLeading: CGFloat) {
        let plain = ComposerColumn(width: width, labelWidth: labelWidth, stacksLabels: stacksLabels)
        let start = plain.leading == Self.margin
            ? Self.margin
            : min(max(replyLeading, plain.leading), width - Self.margin - Self.minimum)
        leading = start
        trailing = max(Self.margin, width - start - Self.replyMeasure)
    }
}

/// The recipients of a reply, one line for each field that has any, for when the fields are folded.
struct ReplyRecipients: Equatable {
    struct Line: Equatable {
        let title: String
        let addresses: [String]
        var spoken: String { "\(title) \(addresses.joined(separator: ", "))" }
    }

    /// More people than this are only shown in the fields.
    static let limit = 3

    let lines: [Line]
    /// The line would hide something to correct, or be too long to check at a glance.
    let needsFields: Bool

    init(_ draft: ComposeDraft) {
        let fields = [("To", draft.to), ("Cc", draft.cc), ("Bcc", draft.bcc)]
            .map { ($0.0, RecipientFieldState($0.1).recipients) }
        let everyone = fields.flatMap { $0.1 }
        // Always addresses, because a name alone does not say where the reply goes.
        lines = fields.filter { !$0.1.isEmpty }.map { Line(title: $0.0, addresses: $0.1.map(\.address)) }
        needsFields = everyone.isEmpty || everyone.count > Self.limit || !everyone.allSatisfy(\.isValid)
            || everyone.reduce(0, { $0 + $1.address.count }) > 96
            || draft.subject.allSatisfy(\.isWhitespace)
    }

    /// Whether the sender can follow the only recipient on the same line. Anything less usual
    /// keeps a line for each, so that it is noticed.
    func sharesLine(with sender: ComposerIdentity?) -> Bool {
        guard !needsFields, lines.count == 1, lines[0].title == "To", lines[0].addresses.count == 1,
              let sender, sender.mailbox == nil else { return false }
        return Recipient(sender.address).isValid
    }
}
#endif
