import SwiftUI
import Observation

/// Display metadata and a short, read-only quote. Never reuse as editable mail or as a recipient.
struct ReplyTarget: Equatable, Sendable, CustomStringConvertible {
    var description: String { "ReplyTarget(<redacted>)" }
    let key: MailKey
    let newer: Int
    private let messageId: String
    private let revision: String

    func matches(_ message: MailMessage) -> Bool {
        key.accountId == message.accountId && key.threadId == message.threadId &&
            message.id == messageId && message.revision == revision
    }

    #if os(iOS)
    let earlier: Int
    let boundary: ReplyBoundary
    let excerpt: String
    let partial: Bool
    let attachmentCount: Int
    let attachmentName: String?
    let preview: ReceivedPreview?
    #endif
    let sender: String
    /// Nil when it is already shown as the sender.
    let address: String?
    let date: Date

    init?(_ message: MailMessage, newer: Int = 0, earlier: Int = 0) {
        self.key = MailKey(accountId: message.accountId, threadId: message.threadId)
        self.newer = newer
        messageId = message.id
        revision = message.revision
        #if os(iOS)
        partial = message.labels.contains("spoke:body-unavailable")
        self.earlier = earlier
        boundary = ReplyBoundary(message)
        attachmentCount = message.attachments.count
        attachmentName = attachmentCount == 1 ? Self.line(message.attachments[0].name) : nil
        if let name = attachmentName, let file = message.file(at: 0), file.canPreviewText == true {
            preview = ReceivedPreview(key: key, message: message.id, version: file.version, name: name)
        } else {
            preview = nil
        }
        // Only a preview. Preserve paragraph boundaries without letting
        // blank lines or a long salutation push all the detail out of view.
        let prefix = String(message.body.unicodeScalars.prefix(512))
        let quote = prefix.visibleText.split(whereSeparator: \.isNewline)
            .map { $0.split(whereSeparator: \.isWhitespace).joined(separator: " ") }
            .filter { !$0.isEmpty }.joined(separator: "\n")
        let short = String(quote.prefix(240))
        excerpt = short + (!short.isEmpty && (short != quote || prefix.utf8.count < message.body.utf8.count) ? "…" : "")
        #endif
        let name = Self.line(message.senderName), from = Self.line(message.from)
        guard let sender = name ?? from, message.at > 0 else { return nil }
        self.sender = sender
        address = from == sender ? nil : from
        date = message.date
    }

    /// One bounded line, without characters that hide or reorder what is beside it.
    private static func line(_ text: String) -> String? {
        let words = text.visibleText.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        let short = String(String.UnicodeScalarView(words.unicodeScalars.prefix(120)))
        let isBlank = short.unicodeScalars.allSatisfy {
            $0.properties.isWhitespace || $0.properties.isDefaultIgnorableCodePoint
        }
        return isBlank ? nil : short
    }

    /// The year is left out only when it is this one.
    func time(_ locale: Locale, now: Date = .now) -> String {
        let style = Date.FormatStyle(locale: locale).month(.abbreviated).day().hour().minute()
        let sameYear = Calendar.autoupdatingCurrent.isDate(date, equalTo: now, toGranularity: .year)
        return date.formatted(sameYear ? style : style.year())
    }

    func details(_ locale: Locale) -> String {
        let people = [sender, address].compactMap { $0 }.map { "\u{2068}\($0)\u{2069}" }
        let full = Date.FormatStyle(date: .long, time: .shortened, locale: locale)
        return (people + [date.formatted(full)]).joined(separator: ", ")
    }
}

extension ComposeDraft {
    // Swift String equality accepts canonically equivalent spellings. A save must
    // confirm the actual bytes, including the reviewed message and attachment names.
    func matchesWrite(_ other: ComposeDraft) -> Bool {
        func same(_ a: String, _ b: String) -> Bool { a.utf8.elementsEqual(b.utf8) }
        return self == other && same(id, other.id) && same(accountId, other.accountId)
            && same(threadId ?? "", other.threadId ?? "") && same(to, other.to)
            && same(cc, other.cc) && same(bcc, other.bcc) && same(subject, other.subject)
            && same(body, other.body) && zip(attachments, other.attachments).allSatisfy { a, b in
                same(a.name, b.name) && same(a.mime, b.mime) && same(a.data, b.data)
            }
    }

    fileprivate func recoveredContent(for copy: ComposeDraft, revision: Int64) -> ComposeDraft {
        ComposeDraft(id: copy.id, accountId: accountId, threadId: copy.threadId,
            to: to, cc: cc, bcc: bcc, subject: subject, body: body,
            attachments: attachments, revision: revision)
    }
}

struct DiscardedDraft {
    let account: MailAccount
    let sender: String
    let draft: ComposeDraft
    let delivery: DeliveryTracking.Selection?
    let recoveryId = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()

    var request: MailRequest {
        MailRequest(op: "recoverDraft", draft: draft, sender: sender, recoveryId: recoveryId,
                    restoreDelivery: delivery, undoDiscard: true)
    }

    // A lost acknowledgement is safe to retry only for this exact revision.
    @MainActor static func remove(_ request: MailRequest, while current: () -> Bool,
                                  using erase: @MainActor (MailRequest) async throws -> Void) async throws {
        for attempt in 0...1 {
            guard current() else { throw MailFailure(code: "wrongAccount") }
            do { try await erase(request); return }
            catch let failure as MailFailure where failure.code == "conflict" { throw failure }
            catch { if attempt == 1 { throw error } }
        }
    }

    func accepts(_ copy: ComposeDraft) -> Bool {
        !copy.id.isEmpty && copy.id != draft.id && (copy.threadId == nil || copy.threadId == draft.threadId)
            && copy.matchesWrite(draft.recoveredContent(for: copy, revision: 1))
    }
}

@MainActor @Observable
final class EditorSession: Identifiable {
    nonisolated let id: String
    var draftOrigin: Workspace.DraftLocation?
    let engine: MailEngine
    let account: MailAccount
    let sender: String
    // The surface stays fixed for the editor's lifetime, including recovery.
    let replyThread: String?
    /// Restored standalone drafts can contain arbitrary quoted mail. Only an explicit Forward opens this way.
    let isForward: Bool
    /// Started as a new message, known from the action or from the engine. False for copies and when unknown.
    let isNew: Bool
    /// This draft was queued with Send separately before, here or in another window. Never cleared.
    private(set) var wasSeparate: Bool
    var reading: ReplyReading?
    private(set) var replyVersion: UInt64 = 0
    /// From the last `original()`. Nil until one succeeds, and again after one fails.
    private var pinnedTarget: ReplyTarget?
    #if os(macOS)
    private(set) var replyCorrespondent: String?
    #endif
    var replyTarget: ReplyTarget? {
        guard let pin = pinnedTarget, draft.id == id, draft.accountId == pin.key.accountId,
              draft.threadId == pin.key.threadId else { return nil }
        return pin
    }
    var expandedHistory: ReplyBoundary?

    func observeReplyChanges(_ changes: MailChange) {
        guard let replyThread, draft.threadId == replyThread,
              changes.affectsMessages(in: MailKey(accountId: account.id, threadId: replyThread)) else { return }
        replyVersion &+= 1
        // Do not describe a previously loaded message as the latest, or
        // offer its attachment, until the parent has been checked again.
        showTarget(nil)
    }

    struct WritingVersion: Equatable {
        let revision: UInt64
        let sources: String

        // A change notification can arrive before the reader refreshes, even
        // when there are no visible messages to use as an acceptance guard.
        var token: String { "\(revision)|\(sources)" }
    }

    func writingVersion(for messages: [MailMessage]) -> WritingVersion {
        let visible = messages.lazy.filter {
            $0.accountId == self.account.id && $0.threadId == self.draft.threadId
        }.map { $0.id + "/" + $0.revision + "/" + ($0.contentVersion ?? "") }.joined(separator: "|")
        return WritingVersion(revision: replyVersion, sources: visible)
    }

    #if os(macOS)
    var expandedReply = false
    #endif
    let input = ComposerInput()
    let deviceWriter: DeviceWriting
    /// The writing service selected for this mailbox.
    private(set) var endpointWriter: EndpointWriter?
    /// Requires an eligible reply and a separate approval on each device.
    private(set) var pairedWriter: PairedWriter?
    // Ignore late binding callbacks once the send or discard has started.
    @ObservationIgnored private var committing = false
    private var editableDraft: ComposeDraft
    var draft: ComposeDraft {
        get { editableDraft }
        set {
            guard !committing, !inOutbox else { return }
            editableDraft = newValue
        }
    }
    var status = ComposerStatus()
    var senderUnavailable: Bool {
        get { status.senderUnavailable }
        set { status.senderUnavailable = newValue }
    }
    var busy = false
    struct OpenSource: Identifiable {
        let id = UUID()
        let link: SuggestionSource
        /// Device writing cites only the supplied excerpt.
        let record: MailMessage?
        let review: SuggestionSession
        let requestID: UUID
    }
    var source: OpenSource?

    struct ReplySource: Decodable, Sendable {
        let message: MailMessage
        let newer: Int
        let earlier: Int
    }

    func original() async throws -> ReplySource {
        let version = replyVersion
        do {
            let result = try await readOriginal()
            // A read that began before a change must not replace a later one.
            guard version == replyVersion else { throw CancellationError() }
            showTarget(ReplyTarget(result.message, newer: result.newer, earlier: result.earlier), original: result.message)
            return result
        } catch {
            if version == replyVersion, !Task.isCancelled, !(error is CancellationError) { showTarget(nil) }
            throw error
        }
    }

    #if os(iOS)
    // This is a reference to the received file. No bytes enter the editable draft.
    func previewReceived(_ file: ReceivedPreview) async throws -> String {
        let version = replyVersion
        guard replyTarget?.preview == file else { throw MailFailure(code: "conflict") }
        let result: AttachmentPreview = try await engine.call(
            .init(op: "previewAttachment", accountId: file.key.accountId, messageId: file.message,
                  index: 0, fileVersion: file.version), lane: .read)
        try Task.checkCancellation()
        guard replyVersion == version, replyTarget?.preview == file else { throw MailFailure(code: "conflict") }
        return result.text
    }
    #endif

    private func showTarget(_ target: ReplyTarget?, original: MailMessage? = nil) {
        if pinnedTarget != target { pinnedTarget = target }
        #if os(macOS)
        let address = target.flatMap { target in
            original.flatMap { MailContact.readerAddress([$0], account: account, key: target.key) }
        }
        if replyCorrespondent != address { replyCorrespondent = address }
        #endif
    }

    private func readOriginal() async throws -> ReplySource {
        guard let tid = draft.threadId, account.id == draft.accountId, draft.id == id else {
            throw MailFailure(code: "unavailable")
        }
        let result: ReplySource = try await engine.call(.init(op: "replySource",
            accountId: account.id, threadId: tid, draftId: id), lane: .read)
        try Task.checkCancellation()
        guard draft.accountId == account.id, draft.id == id, draft.threadId == tid,
              result.message.accountId == account.id, result.message.threadId == tid,
              result.message.reviewable, result.newer >= 0, result.earlier >= 0 else {
            throw MailFailure(code: "conflict")
        }
        return result
    }
    var failure: String?
    var needsRecovery = false
    // Keep the exact write until it is acknowledged, even if typing continues.
    private struct RecoveryWrite {
        let source: ComposeDraft
        let request: MailRequest
        var rejected = false
    }
    private var recovery: RecoveryWrite?
    // A picker or text composition may start after the copy has been written.
    private var primaryCopy: ComposeDraft?
    fileprivate private(set) var recoveryIssue: String?
    fileprivate var canRetryCopy: Bool { recovery != nil }
    private(set) var submitted = false
    private(set) var deliveryNotice: String?
    private var ticket: String? { queuedItem?.ticket }
    private(set) var queuedItem: MailQueue?
    private(set) var queuedDelay: UndoSendDelay = .ten
    var inOutbox: Bool { !status.outbox.allowsEditing }
    private var pending: ComposeDraft?
    private var lastSaved: ComposeDraft?
    private var unconfirmedSave: ComposeDraft?
    /// The exact draft the engine refused because it is gone on another device. Only this can be approved.
    @ObservationIgnored private var missingDraft: (approval: ComposerSendConfirmation, delay: UndoSendDelay)?
    private var pendingDiscard: (request: MailRequest, delivery: DeliveryTracking.Selection?)?
    private let draftCall: @MainActor (MailRequest) async throws -> ComposeDraft
    var prepared: MailProposal?
    private var proposalId: String?
    private var proposalSources = [MailMessage]()
    private var proposalSplit: DraftSplit?
    /// The division with the message that was last checked. Nil while an edit is unresolved.
    private var reviewedSplit: DraftSplit?
    @ObservationIgnored private var recheckID: UUID?
    @ObservationIgnored private var writer: Task<Void, Never>?
    @ObservationIgnored private var requestID: UUID?

    init(engine: MailEngine, draft: ComposeDraft, account: MailAccount, sender: String, existing: Bool,
         isForward: Bool = false, isNew: Bool = false, wasSeparate: Bool = false,
         endpointKeys: EndpointKeys? = nil, pairing: PairingCenter? = nil,
         draftCall: (@MainActor (MailRequest) async throws -> ComposeDraft)? = nil) {
        id = draft.id
        self.engine = engine
        deviceWriter = DeviceWriting(engine: engine, account: account.id)
        self.account = account
        self.sender = sender
        self.editableDraft = draft
        self.draftCall = draftCall ?? { try await engine.call($0, lane: .write) }
        replyThread = draft.threadId
        self.isForward = isForward && draft.threadId == nil
        self.wasSeparate = wasSeparate || draft.wasSeparate == true
        self.isNew = (isNew || draft.newComposition == true) && !isForward && draft.threadId == nil
        if existing { lastSaved = draft; status.save = .saved }
        if EndpointClient.isOffered(for: account), let endpointKeys {
            let client = EndpointClient(account: account, engine: engine, keys: endpointKeys)
            endpointWriter = EndpointWriter(client: client) { [weak self] in
                guard let self, !self.busy, !self.inOutbox else { return nil }
                return self.draft
            }
        }
        #if os(iOS)
        if !Endpoint.localOnly(account), draft.threadId != nil, let pairing, pairing.allowsSetup {
            pairedWriter = PairedWriter(account: account, center: pairing, save: { [weak self] in
                guard let self else { throw CancellationError() }
                try await self.flush()
            }, draft: { [weak self] in
                guard let self, !self.busy, !self.inOutbox else { return nil }
                return self.draft
            })
        }
        #endif
    }

    private func requireRecovery() {
        pending = nil
        needsRecovery = true
        status.save = .failed("Draft changed elsewhere. Close to save a copy.")
    }

    private func acknowledge(_ saved: ComposeDraft) {
        let wasRecovering = needsRecovery
        needsRecovery = false
        lastSaved = saved
        if draft.matchesWrite(saved) {
            status.save = .saved
        } else if wasRecovering, draft.revision > saved.revision {
            // Autosave was blocked while the retry was in flight. The store
            // accepted its revision, so the writer can now drain newer edits.
            autosave(draft)
        }
    }

    func autosave(_ snapshot: ComposeDraft) {
        scheduleSave(snapshot, retryConflict: false)
    }

    private func storedDraft() async throws -> ComposeDraft {
        let stored = try await draftCall(.init(op: "openDraft", accountId: account.id, draftId: id))
        noteSeparate(stored)
        return stored
    }

    /// The open draft keeps its own text, so what the engine says about its past is kept here.
    private func noteSeparate(_ response: ComposeDraft) {
        if response.id == id, response.accountId == account.id, response.wasSeparate == true, !wasSeparate { wasSeparate = true }
    }

    // A failed lookup leaves the write unresolved. Neither a later edit nor a
    // discard can use a revision inferred from an unrelated stored draft.
    private func reconcileSave(retrying: Bool) async throws {
        guard let attempted = unconfirmedSave else { return }
        let stored: ComposeDraft
        do {
            stored = try await storedDraft()
        } catch let error as MailFailure where retrying && error.code == "unavailable" && lastSaved == nil {
            // No first save to adopt. Creation still requires expectedRevision -1.
            unconfirmedSave = nil
            return
        } catch let error as MailFailure where error.code == "unavailable" && lastSaved != nil {
            // This was an update. Retrying it as a first save could recreate a
            // draft that another window has already discarded or queued.
            throw MailFailure(code: "conflict")
        }
        if stored.matchesWrite(attempted) {
            unconfirmedSave = nil
            acknowledge(attempted)
        } else if lastSaved?.matchesWrite(stored) == true {
            unconfirmedSave = nil
        } else {
            throw MailFailure(code: "conflict")
        }
    }

    private func scheduleSave(_ snapshot: ComposeDraft, retryConflict: Bool) {
        guard id == snapshot.id, snapshot.accountId == account.id, snapshot.threadId == replyThread,
              snapshot.matchesWrite(draft), !committing, !inOutbox,
              unconfirmedSave != nil || lastSaved?.matchesWrite(snapshot) != true else { return }
        guard recovery == nil, recoveryIssue == nil, !needsRecovery || retryConflict else { return }
        pending = snapshot
        status.save = .saving
        guard writer == nil else { return }
        writer = Task {
            defer { writer = nil }
            while let next = pending {
                pending = nil
                // A failed discard can still have committed. Resume autosave only
                // against a verified copy of the last acknowledged revision.
                if pendingDiscard != nil {
                    do { try await verifyDiscard() }
                    catch {
                        if pending == nil { status.save = .failed("Discard unconfirmed. Retry Discard or close to save a copy.") }
                        continue
                    }
                }
                do {
                    try await reconcileSave(retrying: true)
                    if lastSaved?.matchesWrite(next) == true { continue }
                    guard next.revision > (lastSaved?.revision ?? -1) else { throw MailFailure(code: "conflict") }
                    let request = MailRequest(op: "save", draft: next, expectedRevision: lastSaved?.revision ?? -1)
                    do {
                        let saved = try await draftCall(request)
                        noteSeparate(saved)
                        guard saved.matchesWrite(next) else { throw MailFailure(code: "uncertain") }
                        acknowledge(next)
                    } catch let error as MailFailure where error.code == "conflict" {
                        throw error
                    } catch {
                        unconfirmedSave = next
                        try await reconcileSave(retrying: false)
                        if lastSaved?.matchesWrite(next) != true { throw error }
                    }
                } catch let failure as MailFailure where failure.code == "conflict" {
                    requireRecovery()
                } catch {
                    if pending == nil { status.save = .failed("Keep this draft open.", retryable: true) }
                }
            }
        }
    }

    private func verifyDiscard() async throws {
        guard pendingDiscard != nil else { return }
        if let lastSaved {
            guard try await storedDraft().matchesWrite(lastSaved) else { throw MailFailure(code: "conflict") }
        }
        pendingDiscard = nil
        if lastSaved?.matchesWrite(draft) == true { status.save = .saved }
    }

    func deliverySaved(_ choice: DeliveryTracking.Selection) {
        guard choice.accountId == account.id, choice.sample == account.sample else { return }
        // Retrying a lost discard preserves its guard, but Undo must respect a
        // more recent change to delivery options.
        pendingDiscard?.delivery = choice
    }

    func flush() async throws {
        guard !inOutbox, !committing else { return }
        if pendingDiscard != nil {
            await writer?.value
            guard !inOutbox, !committing else { throw MailFailure(code: "conflict") }
            do { try await verifyDiscard() }
            catch let error as MailFailure where ["conflict", "unavailable"].contains(error.code) {
                requireRecovery()
                throw error
            }
        }
        // Another window may have undone a queued send. Retry against the
        // same acknowledged revision so a newer edit still wins.
        scheduleSave(draft, retryConflict: true)
        await writer?.value
        guard !needsRecovery, pendingDiscard == nil, unconfirmedSave == nil, lastSaved?.matchesWrite(draft) == true else {
            throw MailFailure(code: "conflict")
        }
    }

    func queue(_ snapshot: ComposeDraft, intent: ComposerSendIntent = .send, separate: SeparateSend? = nil,
               acknowledgeGroup: Bool = false, acknowledgeMissing: Bool = false,
               undoDelay: UndoSendDelay = .ten) async throws {
        try await queue(snapshot, intent: intent, separate: separate, acknowledgeGroup: acknowledgeGroup,
                        acknowledgeMissing: acknowledgeMissing, undoDelay: undoDelay) {
            try await self.engine.call($0, lane: .write)
        }
    }

    /// `separate` is the user's confirmation, required for `sendSeparately` and nil for anything else.
    /// `acknowledgeGroup` says that the user agreed to send `snapshot` to everyone as one message.
    func queue(_ snapshot: ComposeDraft, intent: ComposerSendIntent = .send, separate: SeparateSend? = nil,
               acknowledgeGroup: Bool = false, acknowledgeMissing: Bool = false, undoDelay: UndoSendDelay = .ten,
               using submit: @MainActor (MailRequest) async throws -> MailQueue) async throws {
        guard !senderUnavailable else { throw MailFailure(code: "senderUnavailable") }
        guard !busy, !inOutbox, snapshot.id == id, snapshot.accountId == account.id,
              snapshot.threadId == replyThread, snapshot.matchesWrite(draft) else { throw MailFailure(code: "conflict") }
        guard intent.isAvailable(for: snapshot, isForward: isForward, isNew: isNew),
              (intent == .sendSeparately) == (separate != nil),
              separate == nil || !acknowledgeGroup else { throw MailFailure(code: "conflict") }
        if let separate {
            // The confirmed people and options must still be the ones in this draft.
            guard separate.delivery.sample == account.sample,
                  separate == SeparateSend(snapshot, delivery: separate.delivery) else { throw MailFailure(code: "conflict") }
        }
        if let hold = input.hold(for: draft.body) { throw hold }
        guard !snapshot.emptyReply(signature: account.signature) else { throw MailFailure(code: "emptyReply") }
        // An approval covers one attempt with the draft the engine refused, never a later edit.
        let refused = missingDraft
        missingDraft = nil
        guard !acknowledgeMissing || refused?.approval.approves(
            snapshot, intent: intent, separate: separate, isGroup: acknowledgeGroup) == true else { throw MailFailure(code: "conflict") }
        let delay = acknowledgeMissing ? (refused?.delay ?? undoDelay) : undoDelay
        busy = true
        defer { busy = false }
        try await flush()
        if let hold = input.hold(for: draft.body) { throw hold }
        guard draft.matchesWrite(snapshot), lastSaved?.matchesWrite(snapshot) == true else {
            throw MailFailure(code: "conflict")
        }
        // Saving can be how this window learns about it. Nothing was queued yet.
        guard separate != nil || acknowledgeGroup || !wasSeparate || !GroupSend.needsApproval(for: snapshot) else {
            throw MailFailure(code: "groupConfirmationRequired")
        }
        committing = true
        defer { committing = false }
        var request = MailRequest(op: intent.operation, draft: snapshot, sender: sender, expectedRevision: snapshot.revision)
        if snapshot.sendAt == nil && delay != .ten { request.undoSeconds = delay.rawValue }
        if acknowledgeMissing { request.acknowledgeMissing = true }
        if acknowledgeGroup { request.acknowledgeGroup = true }
        if let separate {
            request.recipientCount = separate.recipients.count
            request.delivery = SeparateSend.Delivery(separate.delivery)
        }
        let result: MailQueue
        do {
            result = try await submit(request)
            guard result.draftId == id, result.accountId == account.id, !result.ticket.isEmpty,
                  separate == nil || result.separateCount == separate?.recipients.count else {
                throw MailFailure(code: "uncertain")
            }
        } catch let error as MailFailure where error.code == "emptyReply" {
            // Validation failed before the queue transaction began.
            throw error
        } catch let error as MailFailure where error.code == "groupConfirmationRequired" {
            // Refused before anything was queued. The next attempt asks first.
            wasSeparate = true
            throw error
        } catch let error as MailFailure where separate != nil && ["deliveryChanged", "tooLarge"].contains(error.code) {
            // Refused as a whole. A changed choice needs a new confirmation.
            throw error
        } catch let error as MailFailure where error.code == "draftMissing" {
            // Refused inside the queue transaction, so nothing was queued.
            missingDraft = (ComposerSendConfirmation(draft: snapshot, intent: intent, separate: separate,
                                                     isGroup: acknowledgeGroup), delay)
            throw error
        } catch let error as MailFailure where error.code == "senderUnavailable" {
            senderUnavailable = true
            throw error
        } catch let error as MailFailure where error.code == "conflict" {
            requireRecovery()
            failure = "Draft changed elsewhere. Save a copy to review both versions."
            throw error
        } catch {
            // Cancellation can arrive after commit. Check on the write lane
            // independently of the canceled caller, without ever replaying queue.
            let stored = await Task { try? await self.storedDraft() }.value
            if stored?.matchesWrite(snapshot) == true { throw error }
            status.outbox = .unconfirmed
            deliveryNotice = "Delivery unconfirmed. Check Outbox and Sent."
            cancelSuggestion()
            throw MailFailure(code: "uncertain")
        }
        queuedDelay = snapshot.sendAt == nil ? delay : .ten
        queuedItem = result
        if separate != nil { wasSeparate = true }
        if result.state == "submitted" {
            status.outbox = .sending
            submitted = true
        } else if result.state == "uncertain" {
            status.outbox = .unconfirmed
        } else if result.state == "sending" {
            status.outbox = .sending
        } else {
            status.outbox = snapshot.sendAt == nil ? .queued(until: result.date) : .scheduled(for: result.date)
        }
        cancelSuggestion()
    }

    func reconcile(_ outbox: [MailQueue]) async {
        guard inOutbox, !busy, let ticket, !submitted, deliveryNotice == nil else { return }
        let state: String
        if let item = outbox.first(where: { $0.ticket == ticket && $0.draftId == id && $0.accountId == account.id }) {
            state = item.state
        } else {
            // A missing row can also mean another window canceled or replaced
            // this send. Only the matching ticket can prove submission.
            let request = MailRequest(op: "sendState", accountId: account.id, draftId: id, ticket: ticket)
            guard let current: String = try? await engine.call(request),
                  !busy, inOutbox, self.ticket == ticket else { return }
            state = current
        }
        switch state {
        case "submitted": submitted = true
        case "withdrawn": deliveryNotice = "Send changed elsewhere. Check Drafts and Outbox."
        case "uncertain": status.outbox = .unconfirmed
        case "sending": status.outbox = .sending
        case "failed": deliveryNotice = "Couldn’t send. Open Outbox to edit this message."
        default: break
        }
    }

    func cancel() async throws {
        guard !busy, inOutbox, !submitted, let ticket else { throw MailFailure(code: "conflict") }
        busy = true
        defer { busy = false }
        let request = MailRequest(op: "cancelSend", accountId: account.id, draftId: id,
                                  expectedRevision: draft.revision, ticket: ticket)
        let restored: ComposeDraft = try await engine.call(request, lane: .write)
        noteSeparate(restored)
        guard restored.matchesWrite(draft) else { throw MailFailure(code: "conflict") }
        queuedItem = nil
        submitted = false
        deliveryNotice = nil
        status = ComposerStatus(save: .saved)
    }

    func finish(discard: Bool, in workspace: Workspace) {
        finish(discard: discard, in: workspace) { try await self.engine.perform($0) }
    }

    func finish(discard: Bool, in workspace: Workspace,
                using remove: @escaping @MainActor (MailRequest) async throws -> Void) {
        guard !busy else { return }
        if let recoveryIssue {
            failure = recoveryIssue
            return
        }
        guard discard || readyToLeave() else { return }
        if discard && inOutbox {
            failure = deliveryNotice ?? "Cancel the send before discarding the draft."
            return
        }
        let snapshot = draft
        let generation = workspace.discardGeneration
        busy = true
        committing = discard
        cancelSuggestion()
        Task {
            defer { committing = false; busy = false }
            do {
                if discard {
                    await writer?.value
                    try await reconcileSave(retrying: true)
                    guard workspace.editor === self, !needsRecovery, !inOutbox, draft.matchesWrite(snapshot),
                          snapshot.id == id, snapshot.accountId == account.id, snapshot.threadId == replyThread else {
                        throw MailFailure(code: "conflict")
                    }
                    if let lastSaved, lastSaved.revision >= snapshot.revision, !lastSaved.matchesWrite(snapshot) {
                        throw MailFailure(code: "conflict")
                    }
                    if pendingDiscard == nil {
                        let delivery = try? await DeliveryTracking.status(engine, account: account, draft: id)
                        pendingDiscard = (MailRequest(op: "discard", accountId: account.id, draftId: id,
                                                      expectedRevision: lastSaved?.revision ?? -1), delivery)
                    }
                    guard let pendingDiscard else { return }
                    do {
                        try await DiscardedDraft.remove(pendingDiscard.request, while: {
                            workspace.editor === self && workspace.canDiscard(self, generation: generation)
                        }, using: remove)
                    } catch let error as MailFailure where error.code == "conflict" {
                        self.pendingDiscard = nil
                        throw error
                    }
                    self.pendingDiscard = nil
                    let saved = DiscardedDraft(account: account, sender: sender, draft: snapshot,
                                               delivery: pendingDiscard.delivery)
                    workspace.recordDiscard(saved, engine: engine, generation: generation)
                } else if !inOutbox && (draft.revision > 0 || lastSaved != nil || unconfirmedSave != nil) {
                    try await flush()
                }
                guard discard || readyToLeave() else { return }
                leave(workspace)
            } catch {
                if needsRecovery || (discard && (error as? MailFailure)?.code == "conflict") {
                    requireRecovery()
                    failure = "The draft changed elsewhere. A copy keeps your text and attachments without scheduling a send or a reminder."
                } else if pendingDiscard != nil {
                    status.save = .failed("Discard unconfirmed.")
                    failure = "Couldn’t confirm the discard. Retry Discard or keep the draft open."
                } else {
                    failure = "Couldn’t finish saving. Keep the draft open and retry."
                }
            }
        }
    }

    private func readyToLeave() -> Bool {
        guard let hold = input.hold(for: draft.body) else { return true }
        failure = hold.rawValue
        return false
    }

    private func leave(_ workspace: Workspace) {
        input.imports.cancel()
        endpointWriter?.close()
        pairedWriter?.close()
        if workspace.editor === self { workspace.closeEditor(id, returnToList: !inOutbox) }
    }

    func copyFromPrimary(in workspace: Workspace) {
        guard senderUnavailable, workspace.editor === self, !busy, !needsRecovery, !inOutbox, readyToLeave() else { return }
        let snapshot = draft
        failure = nil
        busy = true
        cancelSuggestion()
        Task {
            defer { busy = false }
            do {
                try await flush()
                guard workspace.editor === self, readyToLeave() else { return }
                guard let revision = lastSaved?.revision, draft.matchesWrite(snapshot),
                      snapshot.id == id, snapshot.accountId == account.id, snapshot.threadId == replyThread,
                      senderUnavailable, !needsRecovery, !inOutbox else {
                    failure = "The draft changed. Try copying it again."
                    return
                }
                var copy: ComposeDraft
                if let previous = primaryCopy {
                    copy = try await draftCall(.init(op: "openDraft", accountId: account.id, draftId: previous.id))
                    guard copy.matchesWrite(previous) else { throw MailFailure(code: "conflict") }
                } else {
                    copy = try await draftCall(.init(op: "copyFromPrimary", accountId: account.id, draftId: id,
                                                     sender: sender, expectedRevision: revision))
                    guard !copy.id.isEmpty, copy.id != id, copy.threadId == snapshot.threadId,
                          copy.matchesWrite(snapshot.recoveredContent(for: copy, revision: 1)) else {
                        throw MailFailure(code: "wrongAccount")
                    }
                    primaryCopy = copy
                }
                guard canOpenCopy(of: snapshot, in: workspace) else { return }
                let from: String = try await engine.call(.init(op: "identity", accountId: account.id, draft: copy))
                guard from.caseInsensitiveCompare(account.email) == .orderedSame else { throw MailFailure(code: "wrongAccount") }
                guard canOpenCopy(of: snapshot, in: workspace) else { return }
                if !copy.matchesWrite(snapshot.recoveredContent(for: copy, revision: copy.revision)) {
                    let update = snapshot.recoveredContent(for: copy, revision: copy.revision + 1)
                    copy = try await draftCall(.init(op: "save", draft: update, expectedRevision: copy.revision))
                    guard copy.matchesWrite(update) else { throw MailFailure(code: "conflict") }
                    primaryCopy = copy
                    guard canOpenCopy(of: snapshot, in: workspace) else { return }
                }
                try workspace.replaceEditor(self, copy: copy)
                endpointWriter?.close()
                pairedWriter?.close()
            } catch {
                failure = "Couldn’t open the copy. Check Drafts before trying again."
            }
        }
    }

    private func canOpenCopy(of snapshot: ComposeDraft, in workspace: Workspace) -> Bool {
        guard workspace.editor === self else { return false }
        if let hold = input.hold(for: draft.body) {
            failure = "A copy was saved. \(hold.rawValue) Retry to update the same copy."
            return false
        }
        guard snapshot.matchesWrite(draft), !needsRecovery, !inOutbox, senderUnavailable else {
            failure = "A copy was saved. Your latest edits are still open."
            return false
        }
        return true
    }

    func saveRecoveryCopy(
        using write: @MainActor (MailRequest) async throws -> ComposeDraft
    ) async throws -> ComposeDraft {
        guard needsRecovery, !inOutbox else { throw MailFailure(code: "conflict") }
        var step = recovery ?? RecoveryWrite(source: draft, request: MailRequest(op: "recoverDraft",
            draft: draft, sender: sender, recoveryId: UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()))
        if step.rejected, let copy = step.request.draft, let expected = step.request.expectedRevision {
            // A rejected save made no change. Apply the correction to the
            // acknowledged copy with the same guard, even after later typing.
            let update = draft.recoveredContent(for: copy, revision: expected + 1)
            step = RecoveryWrite(source: draft, request: MailRequest(op: "save", draft: update, expectedRevision: expected))
        }
        do {
            while true {
                guard draft.id == id, draft.accountId == account.id, draft.threadId == replyThread else {
                    throw MailFailure(code: "wrongAccount")
                }
                recovery = step
                let copy = try await write(step.request)
                if step.request.recoveryId != nil {
                    guard !copy.id.isEmpty, copy.id != id, copy.threadId == nil || copy.threadId == replyThread,
                          copy.matchesWrite(step.source.recoveredContent(for: copy, revision: 1)) else {
                        throw MailFailure(code: "wrongAccount")
                    }
                } else {
                    guard step.request.draft?.matchesWrite(copy) == true else { throw MailFailure(code: "conflict") }
                }
                // Keep the idempotent request until the editor can actually close.
                // A retry must verify this copy before applying any later edits.
                if draft.matchesWrite(step.source) || input.hold(for: draft.body) != nil {
                    recoveryIssue = nil
                    return copy
                }
                // A detached reply stays detached. Never transfer delivery settings.
                let update = draft.recoveredContent(for: copy, revision: copy.revision + 1)
                step = RecoveryWrite(source: draft,
                    request: MailRequest(op: "save", draft: update, expectedRevision: copy.revision))
            }
        } catch {
            switch (error as? MailFailure)?.code {
            case "conflict":
                recovery = nil
                recoveryIssue = "The copy changed or is no longer editable. Check Drafts and Outbox before saving a new copy."
            case "wrongAccount", "senderUnavailable":
                recovery = nil
                recoveryIssue = "Couldn’t verify the account or sender. Check the original account and Drafts before saving a new copy."
            case "invalid", "tooLarge":
                if step.request.op == "save" {
                    recovery?.rejected = true
                    recoveryIssue = "Check the recipients and message size. Retry saves your corrections to the same copy."
                } else {
                    recovery = nil
                    recoveryIssue = "Check the recipients and message size before saving a new copy."
                }
            default:
                recoveryIssue = "A copy may already exist. Retry to update it with your latest edits, or check Drafts before saving a new copy."
            }
            throw error
        }
    }

    func resolveConflict(keepCopy: Bool, startNew: Bool = false, in workspace: Workspace) {
        guard workspace.editor === self, needsRecovery, !busy, !inOutbox, readyToLeave() else { return }
        failure = nil
        guard keepCopy else { leave(workspace); return }
        busy = true
        Task {
            defer { busy = false }
            await writer?.value
            guard workspace.editor === self, needsRecovery, !inOutbox, readyToLeave() else { return }
            if startNew, recoveryIssue != nil { recovery = nil }
            do {
                let copy = try await saveRecoveryCopy { request in
                    guard workspace.editor === self else { throw CancellationError() }
                    return try await draftCall(request)
                }
                guard workspace.editor === self, needsRecovery, !inOutbox else { return }
                if let hold = input.hold(for: draft.body) {
                    failure = "A copy was saved. \(hold.rawValue) Retry to update the same copy."
                    return
                }
                guard recovery?.source.matchesWrite(draft) == true else {
                    failure = "A copy was saved. Retry to include your latest edits."
                    return
                }
                recovery = nil
                leave(workspace)
                workspace.announce(copy.threadId == nil && replyThread != nil
                    ? "Saved as a new message in Drafts. Check Sent before sending." : "Saved a copy in Drafts.")
            } catch {
                failure = recoveryIssue
            }
        }
    }

    func cancelSuggestion() {
        source = nil
        deviceWriter.cancel()
        requestID = nil
        if let proposalId {
            Task { try? await engine.perform(.init(op: "cancelSuggestion", accountId: account.id, proposalId: proposalId)) }
        }
        proposalId = nil
        proposalSources = []
        proposalSplit = nil
        reviewedSplit = nil
        recheckID = nil
    }

    func propose(_ request: SuggestionRequest) async throws -> AsyncThrowingStream<SuggestionEvent, Error> {
        guard request.draftId == id, request.threadId == draft.threadId, request.accountId == account.id, !inOutbox,
              request.text == MessageBody(draft.body).message, request.subject == draft.subject else {
            throw MailFailure(code: "conflict")
        }
        let instruction: String
        switch request.action {
        case .shorten, .expand: instruction = request.action.rawValue
        case .changeTone: instruction = "formal"
        case .write: instruction = request.instruction
        case .translate: throw MailFailure(code: "unavailable")
        }
        cancelSuggestion()
        requestID = request.id
        var snapshot = draft
        let hasFiles = !snapshot.attachments.isEmpty
        snapshot.attachments.removeAll()
        let result: MailProposal
        if let prepared, instruction.isEmpty, request.action == .write {
            self.prepared = nil
            result = prepared
        } else {
            result = try await engine.call(.init(op: "suggest", accountId: account.id, threadId: snapshot.threadId,
                                                 draft: snapshot, instruction: instruction, hasAttachments: hasFiles))
        }
        guard !Task.isCancelled, requestID == request.id, result.revision == snapshot.revision else { throw CancellationError() }
        proposalId = result.proposalId
        var records = [MailMessage]()
        if let tid = snapshot.threadId {
            records = try await engine.call(.init(op: "thread", accountId: account.id, threadId: tid))
        }
        try Task.checkCancellation()
        guard requestID == request.id else { throw CancellationError() }
        let sources = records.filter { $0.accountId == account.id && $0.threadId == request.threadId && result.sourceIds.contains($0.id) }
        guard Set(sources.map(\.id)) == Set(result.sourceIds) else { throw MailFailure(code: "conflict") }
        var split: DraftSplit?
        if let message = result.message {
            // A shortened text is the user's own, and can still have hidden characters in it.
            split = DraftSplit(of: snapshot.body, message: message, text: result.text)?
                .showing(SuggestionSession.plainText(message))
            guard split != nil else { throw MailFailure(code: "conflict") }
        }
        proposalSources = sources
        proposalSplit = split
        reviewedSplit = split
        return AsyncThrowingStream { [split] continuation in
            if let split {
                continuation.yield(.reviewText(split.message))
                continuation.yield(.split(split))
            } else {
                continuation.yield(.text(MessageBody(result.text).message))
            }
            for warning in result.warnings ?? [] {
                continuation.yield(.question(warning.description))
            }
            for mail in sources {
                continuation.yield(.source(.init(messageId: mail.id, label: mail.sender + " · " + mail.date.formatted(date: .abbreviated, time: .shortened),
                                                  excerpt: String(mail.body.prefix(500)))))
            }
            continuation.finish()
        }
    }

    func checkSuggestion(_ request: UUID, _ snapshot: ComposeDraft, _ body: String) async throws {
        guard let proposalId, requestID == request, draft == snapshot, !inOutbox, !busy,
              !body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw MailFailure(code: "conflict") }
        // The engine checks the draft, but doesn't see the new body.
        if let proposalSplit {
            guard proposalSplit.fits(snapshot.body), reviewedSplit?.makes(body) == true else {
                throw MailFailure(code: "conflict")
            }
        }
        var textOnly = snapshot
        textOnly.attachments.removeAll()
        try await engine.perform(.init(op: "checkSuggestion", accountId: account.id, draft: textOnly, proposalId: proposalId))
        guard requestID == request, self.proposalId == proposalId, draft == snapshot, !inOutbox, !busy,
              proposalSplit == nil || reviewedSplit?.makes(body) == true else {
            throw MailFailure(code: "conflict")
        }
    }

    /// Compares an edited message with the draft and cited mail on this device. The proposal stays
    /// open, no model is involved, and `input` has no file contents.
    func recheckSuggestion(_ request: UUID, _ input: SuggestionReviewInput, _ edited: String) async throws -> [String] {
        func isCurrent() -> Bool {
            requestID == request && !inOutbox && !busy
                && SuggestionReviewInput(draft: draft, threadVersion: input.threadVersion) == input
        }
        guard let proposalId, let proposalSplit, isCurrent(), proposalSplit.fits(input.draft.body) else {
            throw MailFailure(code: "conflict")
        }
        let id = UUID()
        recheckID = id
        reviewedSplit = nil
        let warnings: [WritingWarning] = try await engine.call(.init(
            op: "suggestionWarnings", accountId: account.id, draft: input.draft, proposalId: proposalId,
            editedBody: edited, hasAttachments: input.hasAttachments))
        try Task.checkCancellation()
        guard recheckID == id, self.proposalId == proposalId, isCurrent() else { throw MailFailure(code: "conflict") }
        reviewedSplit = proposalSplit.showing(edited)
        return warnings.map { $0.description }
    }

    func showSource(_ link: SuggestionSource, review: SuggestionSession, request: UUID) {
        source = nil
        guard let origin = review.request, origin.id == request, review.sources.contains(link),
              origin.accountId == account.id, draft.accountId == account.id,
              origin.draftId == id, draft.id == id, origin.threadId == draft.threadId else { return }
        let record = proposalSources.first {
            $0.id == link.messageId && $0.accountId == account.id && $0.threadId == draft.threadId
        }
        if record != nil {
            guard requestID == request else { return }
        } else {
            guard deviceWriter.source(link, for: draft) != nil else { return }
        }
        source = OpenSource(link: link, record: record, review: review, requestID: request)
    }

    func sourceSuggestion(_ opened: OpenSource, threadVersion: String?) -> String? {
        let review = opened.review
        guard source?.id == opened.id, review.phase == .ready,
              review.request?.id == opened.requestID, review.request?.subject == draft.subject,
              review.fit(with: draft, threadVersion: threadVersion) == .unchanged,
              opened.record != nil || deviceWriter.source(opened.link, for: draft) != nil else { return nil }
        let text = review.reviewText
        return text.allSatisfy(\.isWhitespace) ? nil : text
    }
}

private struct SourceSuggestionPreview: View {
    let text: String
    let sender: String
    @State private var expanded = false
    @State private var displayedHeight: CGFloat = 0
    @State private var measuredHeight: CGFloat = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Suggestion").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
            Text(verbatim: sender)
                .font(.caption).foregroundStyle(MailColor.secondary)
                .textSelection(.enabled)
                .accessibilityIdentifier("suggestion.sourceSender")
            Text(verbatim: text)
                .lineLimit(expanded ? nil : 3)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .accessibilityIdentifier("suggestion.sourcePreview")
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { displayedHeight = $0 }
                .background {
                    // A fourth line tells us whether the preview clips at this width and type size.
                    Text(verbatim: text).lineLimit(4).fixedSize(horizontal: false, vertical: true)
                        .hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { measuredHeight = $0 }
                }
            if expanded || measuredHeight > displayedHeight {
                Button(expanded ? "Show less" : "Show full suggestion") { expanded.toggle() }
                    .buttonStyle(.borderless)
                    .touchTarget()
                    .accessibilityLabel(expanded ? "Collapse suggestion" : "Show full suggestion")
                    .accessibilityIdentifier("suggestion.expandSourcePreview")
            }
        }
    }
}

struct ComposeHost: View {
    @Environment(Workspace.self) private var workspace
    @Bindable var session: EditorSession
    @State private var setup = false
    #if os(macOS)
    @Environment(\.inlineReply) private var inlineReply
    @State private var handoff = false
    #endif
    private var offerHandoff: (() -> Void)? {
        #if os(macOS)
        if !Endpoint.localOnly(session.account), session.draft.threadId != nil, !session.busy, !session.inOutbox {
            return { handoff = true }
        }
        #endif
        return nil
    }
    private var showOriginal: (() -> Void)? {
        guard session.draft.threadId != nil else { return nil }
        return { session.reading = .original }
    }
    private var reviewConversation: (() -> Void)? {
        guard session.draft.threadId != nil else { return nil }
        return { session.reading = .conversation }
    }
    @AppStorage(UndoSendDelay.preference) private var undoDelay: UndoSendDelay = .ten
    @State private var deliveryOptions = false
    @State private var selection: DeliveryTracking.Selection?
    @State private var deliveryUnavailable = false
    @State private var selectedTool: WritingTool?
    @State private var snippets: [ComposerSnippet] = []

    private func currentDelivery() async throws -> DeliveryTracking.Selection {
        do {
            let current = try await DeliveryTracking.status(session.engine, account: session.account, draft: session.id)
            deliveryUnavailable = false
            return current
        } catch {
            selection = nil
            deliveryUnavailable = true
            throw MailFailure(code: "deliveryUnavailable")
        }
    }

    private var reviewSeparately: (@MainActor () async throws -> DeliveryTracking.Selection)? {
        guard session.isNew else { return nil }
        return {
            let current = try await currentDelivery()
            selection = current
            return current
        }
    }

    private var queueSeparately: (@MainActor (ComposeDraft, SeparateSend, Bool) async throws -> Void)? {
        guard session.isNew else { return nil }
        return { draft, separate, sendsMissing in
            try await queue(draft, intent: .sendSeparately, separate: separate, acknowledgeMissing: sendsMissing)
        }
    }

    private func queueGroup(_ draft: ComposeDraft, intent: ComposerSendIntent, sendsMissing: Bool) async throws {
        try await queue(draft, intent: intent, acknowledgeGroup: true, acknowledgeMissing: sendsMissing)
    }

    private func queue(_ draft: ComposeDraft, intent: ComposerSendIntent = .send, separate: SeparateSend? = nil,
                       acknowledgeGroup: Bool = false, acknowledgeMissing: Bool = false) async throws {
        do {
            // A mailbox preference can change without changing the draft's revision.
            let current = try await currentDelivery()
            // Sending separately was confirmed with its own copy of the options.
            guard (separate?.delivery ?? selection) == current else {
                selection = current
                throw MailFailure(code: "deliveryChanged")
            }
            try await session.queue(draft, intent: intent, separate: separate, acknowledgeGroup: acknowledgeGroup,
                                    acknowledgeMissing: acknowledgeMissing, undoDelay: undoDelay)
            workspace.didQueue(session, intent: intent)
            return
        } catch let error as MailFailure where error.code == "deliveryChanged" && separate != nil {
            // The engine can see a change made after the check above.
            selection = try? await currentDelivery()
            throw error
        } catch let error as MailFailure where error.code == "uncertain" && session.inOutbox {
            // deliveryNotice closes the editor. A generic queue error would claim it never queued.
        }
        try? await workspace.loadSideLists()
    }

    private var writingVersion: EditorSession.WritingVersion {
        session.writingVersion(for: workspace.messages)
    }

    var body: some View {
        let account = session.account
        let local = workspace.enabledAI.contains(account.id)
        let device = workspace.deviceMailboxes.contains(account.id)
        let tools: [WritingTool] = (local ? [.templates] : []) + (device ? [.device] : [])
        let tool = selectedTool ?? tools.first ?? .templates
        let identity = ComposerIdentity(accountId: account.id, label: account.shortName, name: account.name, address: session.sender)
        let signatures = account.signature.isEmpty ? [] : [
            ComposerSignature(id: account.id, accountId: account.id, name: account.shortName, text: account.signature, isDefault: true)
        ]
        let context = writingVersion
        let version = context.token
        let current: @MainActor () -> Bool = {
            guard workspace.editor === session, !session.busy, !session.inOutbox,
                  context == writingVersion, session.reading == nil else { return false }
            let templates = workspace.enabledAI.contains(account.id)
            let deviceAllowed = workspace.deviceMailboxes.contains(account.id)
            let selected = selectedTool ?? (templates ? .templates : .device)
            return selected == tool && (tool == .device ? deviceAllowed : templates)
        }
        let access: ComposerAIAccess = tools.contains(tool)
            ? .allowed(destination: tool == .device ? "Apple Intelligence on this device" : "local templates",
                       sharedContext: session.draft.threadId == nil ? nil : "this conversation")
            : .unavailable(reason: "This writing tool is off for this account.")
        let recheck: SuggestionRecheck = { id, input, edited in
            switch tool {
            case .templates:
                return try await session.recheckSuggestion(id, input, edited)
            case .device:
                @MainActor func isCurrent() -> Bool {
                    current() && SuggestionReviewInput(draft: session.draft, threadVersion: version) == input
                }
                guard isCurrent() else { throw MailFailure(code: "conflict") }
                let warnings = try await session.deviceWriter.preview(id, input: input, message: edited)
                guard isCurrent() else { throw MailFailure(code: "conflict") }
                return warnings.map { $0.description }
            }
        }
        let assistance = ComposerAssistance(access: access, tool: tool, tools: tools,
            select: { selectedTool = $0 }, threadVersion: version, prepared: tool == .templates && session.prepared != nil,
            request: { request in
                switch tool {
                case .templates: return try await session.propose(request)
                case .device:
                    guard device, !session.inOutbox, !session.busy else { throw MailFailure(code: "denied") }
                    session.cancelSuggestion()
                    return try session.deviceWriter.propose(request) { [weak session] in
                        guard let session, !session.inOutbox else { return nil }
                        return session.draft
                    }
                }
            }, check: { id, snapshot, body in
                guard current(), session.draft.matchesWrite(snapshot) else { throw MailFailure(code: "conflict") }
                switch tool {
                case .templates: try await session.checkSuggestion(id, snapshot, body)
                case .device: try await session.deviceWriter.check(id, snapshot: snapshot, reviewed: body)
                }
                guard current(), session.draft.matchesWrite(snapshot) else { throw MailFailure(code: "conflict") }
            }, isCurrent: current, recheck: recheck, dismiss: session.cancelSuggestion)
        VStack(spacing: 0) {
            #if os(iOS)
            if workspace.isDemo {
                Text("Demo · Send saves to Sent without delivering mail.")
                    .font(.footnote).foregroundStyle(MailColor.muted)
                    .padding(.horizontal).padding(.vertical, 6)
            }
            #endif
            if session.senderUnavailable && !session.needsRecovery {
                VStack(alignment: .leading, spacing: 5) {
                    Text("This account can’t send from \(session.sender) anymore.").foregroundStyle(.secondary)
                    Button("Copy draft to \(account.email)") { session.copyFromPrimary(in: workspace) }
                        .buttonStyle(.borderless)
                        .accessibilityHint("Keeps the original. The copy has no schedule, reminder or tracking.")
                }
                .font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.vertical, 10)
                Divider()
            }
            ComposerView(draft: $session.draft, input: session.input, identities: [identity], snippets: snippets, signatures: signatures,
                         status: session.status, assistance: tools.isEmpty ? .off : assistance,
                         isForward: session.isForward, wasSeparate: session.wasSeparate, configureAssistance: { setup = true }, handoff: offerHandoff,
                         showOriginal: showOriginal, replyTarget: session.replyTarget, reviewConversation: reviewConversation,
                         endpoint: session.endpointWriter, paired: session.pairedWriter,
                         undoSendSeconds: undoDelay.rawValue,
                         sendMissing: { try await queue($0, acknowledgeMissing: true) },
                         sendMissingAndDone: { try await queue($0, intent: .sendAndDone, acknowledgeMissing: true) },
                         actions: ComposerActions(autosave: session.autosave,
                            queueSend: { try await queue($0) },
                            cancelSend: {
                                try await session.cancel()
                                try? await workspace.loadSideLists()
                            },
                            close: { session.finish(discard: false, in: workspace) },
                            discard: { _ in session.finish(discard: true, in: workspace) },
                            openSource: session.showSource,
                            queueSendAndDone: { try await queue($0, intent: .sendAndDone) },
                            reviewSeparately: reviewSeparately, queueSeparately: queueSeparately,
                            queueGroup: { try await queueGroup($0, intent: $1, sendsMissing: $2) }))
                .id(session.id)
                #if os(iOS)
                .environment(session)
                #endif
        }
        .disabled(session.busy)
        .environment(\.composeAccountColor, account.color)
        .environment(\.composeDelivery, ComposeDelivery(
            summary: selection?.description ?? "Delivery options",
            enabled: selection?.pixel == true || selection?.receipt == true,
            compactRequest: deliveryUnavailable ? "Check delivery options" : selection?.compactRequest,
            addsFooter: selection?.spokeFooter == true,
            unavailable: deliveryUnavailable,
            show: { deliveryOptions = true }
        ))
        .sheet(item: $session.reading) { mode in
            ReplyReader(session: session, mode: mode)
        }
        .sheet(isPresented: $deliveryOptions) {
            DeliveryOptionsSheet(engine: session.engine, account: account, draft: session.id) { choice in
                session.deliverySaved(choice)
                deliveryUnavailable = false
                selection = choice
            }
        }
        .task(id: session.id) {
            selection = nil
            deliveryUnavailable = false
            let choice = try? await DeliveryTracking.status(session.engine, account: account, draft: session.id)
            if !Task.isCancelled, selection == nil {
                selection = choice
                deliveryUnavailable = choice == nil
            }
        }
        // Edits don't change this ID, so typing never reads the original again.
        .task(id: "\(session.id)/\(session.replyVersion)") {
            #if os(macOS)
            // The view above an inline reply reads the same original.
            guard inlineReply == nil else { return }
            #endif
            guard session.draft.threadId != nil else { return }
            _ = try? await session.original()
        }
        .interactiveDismissDisabled()
        #if os(macOS)
        .frame(minWidth: inlineReply == nil ? 650 : 0, idealWidth: inlineReply == nil ? 860 : nil,
               minHeight: inlineReply == nil ? 540 : 0,
               idealHeight: inlineReply == nil ? 640 : nil)
        #endif
        .task(id: session.id) {
            snippets = []
            let request = SnippetRequest(accountId: account.id, action: .list)
            if let result = try? await request.run(session.engine), !Task.isCancelled {
                snippets = result.map(\.insertion)
            }
        }
        .onChange(of: session.deliveryNotice) {
            if let notice = session.deliveryNotice, workspace.editor === session {
                workspace.announce(notice)
                workspace.closeEditor(session.id)
            }
        }
        .onChange(of: session.submitted) {
            if session.submitted, workspace.editor === session {
                workspace.announce(account.sample ? "Moved to sample Sent" : "Submitted to provider")
                workspace.closeEditor(session.id)
            }
        }
        // Loading the reader or briefly clearing it during a refresh does
        // not replace a preview. The engine rechecks its sources on use.
        .onChange(of: context.sources) { old, new in
            guard !old.isEmpty, !new.isEmpty else { return }
            session.endpointWriter?.conversationChanged()
            session.pairedWriter?.conversationChanged()
        }
        .sheet(isPresented: $setup, onDismiss: { session.endpointWriter?.reload() }) { AISettings(account: account) }
        #if os(macOS)
        .sheet(isPresented: $handoff) { HandoffSheet(session: session) }
        #endif
        .sheet(item: $session.source) { opened in
            SheetFrame(opened.record == nil ? "Source excerpt" : "Source", done: { session.source = nil }) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        if current(), let text = session.sourceSuggestion(opened, threadVersion: writingVersion.token) {
                            SourceSuggestionPreview(
                                text: text,
                                sender: session.senderUnavailable || session.sender.isEmpty
                                    ? "Mailbox: \(account.email)" : "From: \(identity.senderWithLabel)"
                            )
                            Divider()
                        }
                        if let record = opened.record {
                            MessageCard(record: record)
                        } else {
                            Text(verbatim: opened.link.label).font(.headline)
                            Text(verbatim: opened.link.excerpt).textSelection(.enabled)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }.padding()
            }
        }
        .mailPrompt("Draft", isPresented: Binding(get: { session.failure != nil }, set: { if !$0 { session.failure = nil } })) {
            if session.needsRecovery {
                if session.canRetryCopy {
                    MailPromptAction("Retry saving the copy") { session.resolveConflict(keepCopy: true, in: workspace) }
                }
                if !session.canRetryCopy || session.recoveryIssue != nil {
                    MailPromptAction(session.recoveryIssue == nil ? "Save a copy" : "Save a new copy") {
                        session.resolveConflict(keepCopy: true, startNew: true, in: workspace)
                    }
                }
                MailPromptAction("Discard my changes", role: .destructive) { session.resolveConflict(keepCopy: false, in: workspace) }
                MailPromptAction("Keep editing", role: .cancel) { session.failure = nil }
            } else {
                MailPromptAction("OK", role: .cancel) { session.failure = nil }.keyboardShortcut(.defaultAction)
            }
        } message: { Text(session.recoveryIssue ?? session.failure ?? "") }
    }
}
