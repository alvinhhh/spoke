import Foundation

struct ContactVisit: Equatable, Sendable {
    let store: ObjectIdentifier
    let account: MailAccount
    let key: MailKey
    let selection: UInt64
    enum Source: Equatable, Sendable {
        case row(readerVisible: Bool, sender: String, at: Int64, count: Int, version: UInt64)
        case reply(ObjectIdentifier, ReplyTarget, address: String)
    }
    let source: Source

    // Read and star changes can replace a message without changing who it
    // belongs to. Sender, recipient and folder changes require a fresh lookup.
    static func sameCorrespondents(_ old: [MailMessage], _ new: [MailMessage]) -> Bool {
        func isDraft(_ message: MailMessage) -> Bool {
            message.labels.contains { $0.caseInsensitiveCompare("DRAFT") == .orderedSame }
        }
        return old.count == new.count && old.elementsEqual(new) { lhs, rhs in
            lhs.id == rhs.id && lhs.accountId == rhs.accountId && lhs.threadId == rhs.threadId &&
                lhs.internetId == rhs.internetId && lhs.at == rhs.at && lhs.folder == rhs.folder &&
                lhs.from == rhs.from && lhs.senderName == rhs.senderName && lhs.to == rhs.to &&
                lhs.cc == rhs.cc && lhs.bcc == rhs.bcc &&
                (lhs.labels == rhs.labels ||
                    (lhs.labels.contains("SENT") == rhs.labels.contains("SENT") && isDraft(lhs) == isDraft(rhs)))
        }
    }

    #if os(macOS)
    // The original can supply its own sender immediately. History must come
    // from a separate lookup in the draft's account, even for the same address.
    var replySender: MailContact? {
        guard case let .reply(_, target, email) = source, target.key == key, account.id == key.accountId,
              (target.address ?? target.sender).caseInsensitiveCompare(email) == .orderedSame else { return nil }
        return MailContact(name: target.sender, email: email, recent: [], followUps: [])
    }
    #endif
}

/// Only a temporary read failure for the exact same selection may leave
/// the last contact visible. A successful empty response clears it.
struct ContactResult: Equatable {
    let visit: ContactVisit
    let contact: MailContact?
    let failed: Bool

    init(_ visit: ContactVisit, contact: MailContact?) {
        self.visit = visit
        self.contact = contact?.visit == visit ? contact : nil
        failed = false
    }

    init(_ visit: ContactVisit, error: Error, previous: ContactResult?) {
        self.visit = visit
        let code = (error as? MailFailure)?.code
        let transient = code == "storage" || code == "syncBusy" || code == "unavailable"
        contact = transient && previous?.visit == visit ? previous?.contact : nil
        failed = true
    }

    #if os(macOS)
    // Return and Escape can change the layout without changing the selected
    // message. Keep its portrait and history in place while the lookup repeats.
    // The buttons still need the exact visit that supplied the contact.
    func canDisplay(for current: ContactVisit?, messages: @autoclosure () -> [MailMessage]) -> Bool {
        guard let current else { return false }
        if current == visit { return true }
        guard !failed, let contact,
              case let .row(visible, sender, at, count, version) = current.source,
              current.store == visit.store, current.account == visit.account, current.key == visit.key,
              current.selection == visit.selection,
              visit.source == .row(readerVisible: !visible, sender: sender, at: at, count: count, version: version)
        else { return false }
        return contact.matchesReader(messages(), account: current.account, key: current.key)
    }
    #endif
}

struct ContactThread: Decodable, Equatable, Sendable, Identifiable {
    let threadId, subject: String
    let at: Int64
    let unread: Bool
    var id: String { threadId }
    var visit: ContactVisit?
    var correspondent: String?
    private enum CodingKeys: String, CodingKey { case threadId, subject, at, unread }
}

struct MailContact: Decodable, Equatable, Sendable {
    let name, email: String
    var recent: [ContactThread]
    let followUps: [FollowUp]
    var visit: ContactVisit?
    private enum CodingKeys: String, CodingKey { case name, email, recent, followUps }

    // A read from the cache can see a new sender before the window gets
    // its sync update. Only expose actions for a person in the open thread.
    func matchesReader(_ messages: [MailMessage], account: MailAccount, key: MailKey) -> Bool {
        Self.readerAddress(messages, account: account, key: key)?.caseInsensitiveCompare(email) == .orderedSame
    }

    static func readerAddress(_ messages: [MailMessage], account: MailAccount, key: MailKey) -> String? {
        guard account.id == key.accountId else { return nil }
        let own = [account.email] + account.aliases
        func external(_ recipient: Recipient) -> Bool {
            recipient.isValid && !own.contains { $0.caseInsensitiveCompare(recipient.address) == .orderedSame }
        }
        var outgoing: String?
        var sentOnly = true
        for message in messages.reversed() {
            guard message.accountId == key.accountId, message.threadId == key.threadId else { return nil }
            let gmail = account.provider == .gmail
            if ["drafts", "spam", "trash"].contains(message.folder) ||
                (gmail && message.labels.contains { $0.caseInsensitiveCompare("DRAFT") == .orderedSame }) { continue }
            if message.folder == "sent" || (gmail && message.labels.contains("SENT")) {
                if sentOnly && outgoing == nil {
                    for field in message.to {
                        if let recipient = RecipientFieldState(field).recipients.first(where: external) {
                            outgoing = recipient.address
                            break
                        }
                    }
                }
            } else {
                sentOnly = false
                let sender = Recipient(message.from)
                if external(sender) { return sender.address }
            }
        }
        return sentOnly ? outgoing : nil
    }
}

extension Workspace {
    func contactContext(_ key: MailKey) async throws -> MailContact? {
        guard let engine, let visit = contactVisit(for: key), !Task.isCancelled else { return nil }
        let request = MailRequest(op: "contactContext", accountId: key.accountId, threadId: key.threadId)
        guard var contact: MailContact = try await engine.extensionOptionalCall(request),
              !Task.isCancelled, visit == contactVisit(for: key) else { return nil }
        switch visit.source {
        case .reply(_, _, let address):
            guard address.caseInsensitiveCompare(contact.email) == .orderedSame else { return nil }
        case .row:
            guard !readerVisible || contact.matchesReader(messages, account: visit.account, key: key) else { return nil }
        }
        // The wire format scopes related IDs to the request. Keep that scope
        // even if a button outlives the selection that supplied its label.
        contact.visit = visit
        for index in contact.recent.indices {
            contact.recent[index].visit = visit
            contact.recent[index].correspondent = contact.email
        }
        return contact
    }

    func openRelated(_ thread: ContactThread, for key: MailKey) {
        guard let visit = thread.visit, visit.key == key, !thread.threadId.isEmpty,
              !working, canActOnContact(visit) else { return }
        relatedThread = thread
        sheet = .related
    }

    // A contact may have last written thousands of messages ago. Fetch only
    // that conversation and leave the active query and scroll position alone.
    func relatedMessages(_ thread: ContactThread) async throws -> [MailMessage] {
        guard let engine, let visit = thread.visit, let address = thread.correspondent,
              canReadRelated(thread) else { return [] }
        let refresh = relatedRefresh
        let rows: [MailMessage] = try await engine.call(.init(op: "contactMessages", accountId: visit.key.accountId,
                                                              threadId: thread.threadId, sourceThreadId: visit.key.threadId,
                                                              email: address))
        try Task.checkCancellation()
        guard canReadRelated(thread), relatedRefresh == refresh,
              rows.allSatisfy({ $0.accountId == visit.key.accountId && $0.threadId == thread.threadId })
        else { return [] }
        return Array(rows.reversed())
    }

    func writeTo(_ contact: MailContact, for key: MailKey) {
        guard let visit = contact.visit, visit.key == key, let engine, !working, canActOnContact(visit) else { return }
        let recipient = Recipient(contact.email)
        guard recipient.isValid, recipient.address == contact.email else { show(MailFailure(code: "invalid")); return }
        let account = visit.account
        working = true
        Task {
            defer { working = false }
            do {
                try await validateContactCompose(visit)
                var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: account.id,
                    mode: .new, sender: account.email), lane: .write)
                try await validateContactCompose(visit)
                guard draft.accountId == account.id, draft.threadId == nil, draft.revision == 0,
                      !draft.id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                      draft.to.isEmpty, draft.cc.isEmpty, draft.bcc.isEmpty else {
                    throw MailFailure(code: "conflict")
                }
                draft.to = recipient.address
                try await present(draft, existing: false, selectionAtStart: visit.selection,
                                  expectedSender: account.email, isNew: true) {
                    try await self.validateContactCompose(visit)
                }
            } catch is CancellationError {
                return
            } catch {
                if canActOnContact(visit) { show(error, fallback: "Couldn’t start a new message.") }
            }
        }
    }
}
