import Foundation

/// An address the user can send from. One per account.
struct ComposerIdentity: Equatable, Sendable, Identifiable {
    var accountId: String
    /// Short account label, such as "Work".
    var label: String
    var name: String
    var address: String

    var id: String { accountId }
    var mailbox: String? {
        label.contains("@") && label.caseInsensitiveCompare(address) != .orderedSame ? label : nil
    }
    var senderWithLabel: String {
        guard mailbox == nil, !label.isEmpty, label.caseInsensitiveCompare(address) != .orderedSame else {
            return senderDescription
        }
        return label + ", " + address
    }
    var senderDescription: String {
        if let mailbox { return address + " through " + mailbox }
        return address
    }

    init(accountId: String, label: String, name: String, address: String) {
        self.accountId = accountId
        self.label = label
        self.name = name
        self.address = address
    }
}

struct ComposerSnippet: Equatable, Sendable, Identifiable {
    var id: String
    var name: String
    var text: String
    /// Nil makes the snippet available to every account.
    var accountId: String?

    init(id: String, name: String, text: String, accountId: String? = nil) {
        self.id = id
        self.name = name
        self.text = text
        self.accountId = accountId
    }
}

/// Signatures always belong to one account, so a work message cannot offer a personal one.
struct ComposerSignature: Equatable, Sendable, Identifiable {
    var id: String
    var accountId: String
    var name: String
    var text: String
    var isDefault: Bool

    init(id: String, accountId: String, name: String, text: String, isDefault: Bool = false) {
        self.id = id
        self.accountId = accountId
        self.name = name
        self.text = text
        self.isDefault = isDefault
    }
}

/// Whether the host has written the latest autosave to disk.
enum ComposerSaveState: Equatable, Sendable {
    case unknown
    case saving
    case saved
    case failed(String, retryable: Bool = false)

    var canRetry: Bool {
        if case .failed(_, retryable: true) = self { return true }
        return false
    }
}

/// Where the message is, as reported by the host. The composer never assumes a send succeeded.
enum ComposerOutboxState: Equatable, Sendable {
    /// Not in the outbox. The draft can be edited.
    case editing
    /// In the outbox and cancelable until the given time.
    case queued(until: Date)
    /// Held on this device for a later time, and cancelable.
    case scheduled(for: Date)
    /// Handed to the mail provider. Too late to cancel.
    case sending
    /// The provider did not confirm. The message may have been delivered.
    case unconfirmed
    /// Definitely not sent. The draft can be edited and queued again.
    case failed(String)

    var deliveryProblem: String? {
        switch self {
        case .failed(let reason): return "Not sent. \(reason) Your draft is still here."
        case .unconfirmed: return "Delivery unconfirmed. Check Sent before trying again. This message may have been sent."
        default: return nil
        }
    }

    var allowsEditing: Bool {
        switch self {
        case .editing, .failed: return true
        case .queued, .scheduled, .sending, .unconfirmed: return false
        }
    }

    func canCancel(at now: Date) -> Bool {
        switch self {
        case .queued(let until): return now < until
        case .scheduled: return true
        case .editing, .sending, .unconfirmed, .failed: return false
        }
    }
}

struct ComposerStatus: Equatable, Sendable {
    var senderUnavailable = false
    var save: ComposerSaveState
    var outbox: ComposerOutboxState

    init(save: ComposerSaveState = .unknown, outbox: ComposerOutboxState = .editing) {
        self.save = save
        self.outbox = outbox
    }
}

enum ComposerSendIntent: Equatable, Sendable {
    case send, sendAndDone, sendSeparately

    var operation: String {
        switch self {
        case .send: return "queue"
        case .sendAndDone: return "queueAndDone"
        case .sendSeparately: return "queueSeparately"
        }
    }

    /// `isNew` is true only when the host started this draft as a new message. A forward has no
    /// thread either, so a missing thread alone proves nothing.
    func isAvailable(for draft: ComposeDraft, isForward: Bool, isNew: Bool = false) -> Bool {
        switch self {
        case .send: return true
        case .sendAndDone: return !isForward && draft.threadId?.isEmpty == false
        case .sendSeparately: return isNew && !isForward && SeparateSend.recipients(in: draft) != nil
        }
    }

    func title(for draft: ComposeDraft) -> String {
        let action = draft.sendAt == nil ? "Send" : "Schedule"
        switch self {
        case .send: return action
        case .sendAndDone: return action + " & Done"
        case .sendSeparately: return action + " separately"
        }
    }
}

/// A confirmation applies to one draft and one explicit send action.
struct ComposerSendConfirmation {
    let draft: ComposeDraft
    let intent: ComposerSendIntent
    /// Set only for `sendSeparately`.
    var separate: SeparateSend? = nil
    /// The user is asked, or agreed, to send one message to everyone. Never with `separate`.
    var isGroup = false

    var action: String { intent.title(for: draft) + (isGroup ? " as group" : "") }

    func approves(_ snapshot: ComposeDraft, intent: ComposerSendIntent, separate: SeparateSend? = nil,
                  isGroup: Bool = false) -> Bool {
        self.intent == intent && self.separate == separate && self.isGroup == isGroup && draft.matchesWrite(snapshot)
    }
}

/// Callbacks to the host. All run on the main actor.
struct ComposerActions {
    /// Called synchronously with the full draft after every user edit, including the last
    /// one before closing. It is the same value, with the same new `revision`, that was just
    /// written to the binding. The host orders and coalesces the writes.
    var autosave: @MainActor (ComposeDraft) -> Void
    /// Puts the draft in the outbox. Return once it is stored durably, and set
    /// `ComposerStatus.outbox` before returning. Throw if it could not be queued.
    var queueSend: @MainActor (ComposeDraft) async throws -> Void
    var queueSendAndDone: (@MainActor (ComposeDraft) async throws -> Void)?
    /// Takes the message back out of the outbox. Throw if it was already handed over.
    var cancelSend: @MainActor () async throws -> Void
    /// Leaves the composer. The draft is kept.
    var close: @MainActor () -> Void
    /// Deletes the draft. The composer has already asked for confirmation.
    var discard: @MainActor (ComposeDraft) -> Void
    /// Shows a message that a suggestion refers to.
    var openSource: @MainActor (SuggestionSource, SuggestionSession, UUID) -> Void
    /// Reads the delivery options to show before sending separately. Nil, like `queueSeparately`,
    /// unless the host knows that this is a new message.
    var reviewSeparately: (@MainActor () async throws -> DeliveryTracking.Selection)?
    /// Queues one message for each person, as confirmed. The flag says that the user also chose
    /// to send a draft that is gone on another device.
    var queueSeparately: (@MainActor (ComposeDraft, SeparateSend, Bool) async throws -> Void)?
    /// Queues one message to everyone, after the user confirmed that for this exact draft. The
    /// flag is the same as for `queueSeparately`.
    var queueGroup: (@MainActor (ComposeDraft, ComposerSendIntent, Bool) async throws -> Void)?

    init(
        autosave: @escaping @MainActor (ComposeDraft) -> Void,
        queueSend: @escaping @MainActor (ComposeDraft) async throws -> Void,
        cancelSend: @escaping @MainActor () async throws -> Void,
        close: @escaping @MainActor () -> Void,
        discard: @escaping @MainActor (ComposeDraft) -> Void,
        openSource: @escaping @MainActor (SuggestionSource, SuggestionSession, UUID) -> Void = { _, _, _ in },
        queueSendAndDone: (@MainActor (ComposeDraft) async throws -> Void)? = nil,
        reviewSeparately: (@MainActor () async throws -> DeliveryTracking.Selection)? = nil,
        queueSeparately: (@MainActor (ComposeDraft, SeparateSend, Bool) async throws -> Void)? = nil,
        queueGroup: (@MainActor (ComposeDraft, ComposerSendIntent, Bool) async throws -> Void)? = nil
    ) {
        self.autosave = autosave
        self.queueSend = queueSend
        self.queueSendAndDone = queueSendAndDone
        self.cancelSend = cancelSend
        self.close = close
        self.discard = discard
        self.openSource = openSource
        self.reviewSeparately = reviewSeparately
        self.queueSeparately = queueSeparately
        self.queueGroup = queueGroup
    }
}

// MARK: - Suggestions

enum ComposerAIAccess: Equatable, Sendable {
    /// No suggestion controls are shown.
    case off
    /// The user turned suggestions on, but they cannot be used right now.
    case unavailable(reason: String)
    /// The user agreed to send draft text to `destination`, such as "Apple Intelligence on
    /// this device". `sharedContext` names anything the host adds, such as "this thread".
    case allowed(destination: String, sharedContext: String?)

    var isAllowed: Bool {
        if case .allowed = self { return true }
        return false
    }

    /// Says what a request for this message would hand over, or nil if suggestions cannot be used.
    func disclosure(for message: String) -> String? {
        guard case .allowed(let destination, let sharedContext) = self else { return nil }
        let context = sharedContext.map { ", \($0)" } ?? ""
        var parts: [String]
        if destination == "local templates" {
            parts = ["Local templates use your draft, its subject\(context) and instructions. Recipients help match the reply. Files stay out."]
        } else {
            parts = [
                "\(destination) uses the subject, draft text\(context) and instructions.",
                "Recipient fields and files stay out. Mark signatures with “--” to exclude them."
            ]
        }
        if MessageBody(message).messageHasQuotedLines {
            parts.append("Inline quotes are included.")
        }
        return parts.joined(separator: " ")
    }
}

enum SuggestionAction: String, CaseIterable, Codable, Equatable, Sendable, Identifiable {
    case write, shorten, expand, changeTone, translate

    var id: String { rawValue }

    var title: String {
        switch self {
        case .write: return "Write a draft"
        case .shorten: return "Shorten"
        case .expand: return "Expand"
        case .changeTone: return "Change tone"
        case .translate: return "Translate"
        }
    }

    var instructionLabel: String {
        switch self {
        case .write: return "What should it say? (optional)"
        case .shorten, .expand: return "Anything to keep or add? (optional)"
        case .changeTone: return "Tone, such as warmer or more direct"
        case .translate: return "Language"
        }
    }

    static func available(for tool: WritingTool) -> [Self] {
        tool == .templates ? [.write, .shorten, .expand, .changeTone] : allCases
    }

    var needsInstruction: Bool { self == .changeTone || self == .translate }
    var needsText: Bool { self != .write }
}

/// Everything the composer hands over for a suggestion. Recipients and attachments are left
/// out, and so is all text from the first signature separator or a quote at the end. A
/// signature or quote that is not marked as one cannot be told apart from the user's text.
struct SuggestionRequest: Equatable, Sendable, Identifiable {
    var id: UUID
    var draftId: String
    var accountId: String
    var threadId: String?
    var threadVersion: String?
    var action: SuggestionAction
    var instruction: String
    var subject: String
    /// The user's text when they asked. Later edits are compared against it.
    var text: String

    init(
        id: UUID = UUID(),
        draft: ComposeDraft,
        threadVersion: String?,
        action: SuggestionAction,
        instruction: String
    ) {
        self.id = id
        draftId = draft.id
        accountId = draft.accountId
        threadId = draft.threadId
        self.threadVersion = threadVersion
        self.action = action
        self.instruction = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        subject = draft.subject
        text = MessageBody(draft.body).message
    }
}

/// A message that supports the suggestion. Refers to a stored message, never to a web address.
struct SuggestionSource: Equatable, Hashable, Sendable, Identifiable {
    var messageId: String
    /// Such as "Dana Reyes, 3 June".
    var label: String
    var excerpt: String

    var id: String { messageId + "\u{1F}" + excerpt }

    init(messageId: String, label: String, excerpt: String) {
        self.messageId = messageId
        self.label = label
        self.excerpt = excerpt
    }
}

enum SuggestionEvent: Equatable, Sendable {
    /// More text, added to the end of the suggestion.
    case text(String)
    /// Replaces the provisional stream with the body cleared for review.
    case reviewText(String)
    /// The same text with the engine's division of the draft, which decides where it goes.
    case split(DraftSplit)
    case source(SuggestionSource)
    /// A limitation of the source context that remains relevant after editing the reply.
    case notice(String)
    /// Something the suggestion could not know, for the user to answer.
    case question(String)
}

typealias SuggestionHandler =
    @MainActor (SuggestionRequest) async throws -> AsyncThrowingStream<SuggestionEvent, Error>

/// The facts an edited suggestion is checked against. File contents never become part of it.
struct SuggestionReviewInput: Equatable, Sendable {
    let draft: ComposeDraft
    let hasAttachments: Bool
    let threadVersion: String?

    init(draft: ComposeDraft, threadVersion: String?) {
        var textOnly = draft
        textOnly.attachments.removeAll()
        self.draft = textOnly
        hasAttachments = !draft.attachments.isEmpty
        self.threadVersion = threadVersion
    }
}

/// Checks the edited message of one request on this device and returns what the user should verify.
typealias SuggestionRecheck = @MainActor (UUID, SuggestionReviewInput, String) async throws -> [String]

enum WritingTool: String, Identifiable, Sendable {
    case templates = "Local templates"
    case device = "Apple Intelligence"
    var id: String { rawValue }
}

/// Suggestion settings from the host. Off unless the host says otherwise.
struct ComposerAssistance {
    var access: ComposerAIAccess
    var tool: WritingTool
    var tools: [WritingTool]
    var select: (@MainActor (WritingTool) -> Void)?
    /// Changes whenever the thread gets a new message. Older suggestions can then no longer
    /// be accepted.
    var threadVersion: String?
    /// Must check consent again before anything leaves the device. The stream's
    /// `onTermination` runs when the user stops the suggestion.
    var request: SuggestionHandler?
    var prepared: Bool
    var check: (@MainActor (UUID, ComposeDraft, String) async throws -> Void)?
    /// Reads live host state on the main actor, even before SwiftUI redraws.
    var isCurrent: @MainActor () -> Bool
    /// Suggestions can be edited before they are accepted only if this can check the edit.
    var recheck: SuggestionRecheck?
    var dismiss: (@MainActor () -> Void)?

    static var off: ComposerAssistance { ComposerAssistance() }

    init(
        access: ComposerAIAccess = .off,
        tool: WritingTool = .templates,
        tools: [WritingTool] = [],
        select: (@MainActor (WritingTool) -> Void)? = nil,
        threadVersion: String? = nil,
        prepared: Bool = false,
        request: SuggestionHandler? = nil,
        check: (@MainActor (UUID, ComposeDraft, String) async throws -> Void)? = nil,
        isCurrent: @escaping @MainActor () -> Bool = { true },
        recheck: SuggestionRecheck? = nil,
        dismiss: (@MainActor () -> Void)? = nil
    ) {
        self.access = access
        self.tool = tool
        self.tools = tools
        self.select = select
        self.threadVersion = threadVersion
        self.prepared = prepared
        self.request = request
        self.check = check
        self.isCurrent = isCurrent
        self.recheck = recheck
        self.dismiss = dismiss
    }
}
