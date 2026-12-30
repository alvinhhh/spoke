import Foundation
import XCTest
@testable import Spoke

@MainActor
final class ContactTests: XCTestCase {
    private let quote = MailKey(accountId: "work", threadId: "quote")

    private func sample() async throws -> (Workspace, MailEngine) {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let engine = try await MailEngine.open(directory: folder, key: Data(repeating: 53, count: 32).base64EncodedString())
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: folder)
        }
        let mail = Workspace()
        mail.engine = engine
        mail.accounts = try await engine.call(.init(op: "sample"), lane: .write)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox))
        mail.rows = inbox.rows
        mail.selection = quote
        return (mail, engine)
    }

    private func settle(_ mail: Workspace) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(10))
        while mail.working {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    private func unreadQuote(in view: MailView = .inbox, query: String = "") async throws -> (Workspace, MailEngine) {
        let (mail, engine) = try await sample()
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [quote], action: .read(false)), lane: .write)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: view, query: query))
        mail.loading = false
        mail.folder = view
        mail.query = query
        mail.rows = inbox.rows
        XCTAssertEqual(mail.selectedRow?.unread, true)
        return (mail, engine)
    }

    private func awaitRead(_ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(5))
        while !ready() {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    func testDownloadingTextDoesNotMarkAnOpenHeaderRead() async throws {
        let (mail, engine) = try await unreadQuote()
        let full: [MailMessage] = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                              threadId: quote.threadId))
        let headers = full.map { message in
            MailMessage(id: message.id, accountId: message.accountId, threadId: message.threadId,
                        internetId: message.internetId, inReplyTo: message.inReplyTo, references: message.references,
                        from: message.from, senderName: message.senderName, subject: message.subject,
                        body: "", revision: "header", to: message.to, cc: message.cc, at: message.at,
                        attachments: [], labels: ["spoke:body-unavailable"], unread: true,
                        starred: message.starred, folder: message.folder)
        }
        let opening = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        mail.readSelection()
        mail.finishThreadRead(.success(headers), for: quote, generation: opening)
        XCTAssertEqual(mail.selectedRow?.unread, true)
        XCTAssertNil(MailMessage.textForSharing(in: mail.messages, key: quote))

        let refresh = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        mail.finishThreadRead(.success(full), for: quote, generation: refresh)
        XCTAssertEqual(mail.messages, full)
        XCTAssertEqual(MailMessage.textForSharing(in: mail.messages, key: quote), full.last?.body)
        XCTAssertEqual(mail.selectedRow?.unread, true)
        mail.readerPresented = false
        mail.mobileThread = false
        mail.readSelection()
        try await awaitRead { mail.selectedRow?.unread == false }
    }

    func testOnlyAnExplicitOpenMarksReadAndManualUnreadSurvivesRefresh() async throws {
        let (mail, engine) = try await unreadQuote()
        mail.open(quote)
        try await awaitRead { !mail.messages.isEmpty }
        let prefetched: MailPage = try await engine.call(.init(op: "list", view: .inbox), lane: .write)
        XCTAssertTrue(prefetched.rows.contains { $0.id == quote && $0.unread })
        mail.readSelection()
        try await awaitRead { mail.selectedRow?.unread == false }
        XCTAssertNil(mail.notice)
        XCTAssertFalse(mail.canUndo)
        mail.perform(.read(false), label: "Marked unread")
        try await awaitRead { mail.selectedRow?.unread == true && mail.canUndo }
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        mail.open(quote)
        try await awaitRead { mail.messages.contains(where: { $0.unread }) && !mail.fetching }
        let refreshed: MailPage = try await engine.call(.init(op: "list", view: .inbox), lane: .write)
        XCTAssertTrue(refreshed.rows.contains { $0.id == quote && $0.unread })
        XCTAssertEqual(mail.notice?.receipt, receipt)
    }

    #if os(macOS)
    func testEscapeThenUWinsBeforeTheReadCommit() async throws {
        let (mail, engine) = try await unreadQuote()
        mail.open(quote)
        try await awaitRead { !mail.messages.isEmpty }
        mail.readSelection()
        mail.readerPresented = false
        XCTAssertFalse(MailCommand.marksRead(in: mail))
        MailCommand.read.run(in: mail)
        let success = await mail.waitForEdits()
        XCTAssertTrue(success)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox))
        XCTAssertTrue(inbox.rows.contains { $0.id == quote && $0.unread })
    }
    #endif

    func testReadVisitRespectsOptOutAndDismissalBeforeLoad() async throws {
        let (mail, engine) = try await unreadQuote()
        mail.markReadOnOpen = false
        mail.open(quote)
        mail.readSelection()
        try await awaitRead { !mail.messages.isEmpty }
        mail.markReadOnOpen = true
        mail.messages = []
        mail.open(quote)
        mail.readSelection()
        mail.readerPresented = false
        mail.mobileThread = false
        try await awaitRead { !mail.messages.isEmpty }
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox), lane: .write)
        XCTAssertTrue(inbox.rows.contains { $0.id == quote && $0.unread })
    }

    func testReadConversationStaysOpenAfterLeavingUnreadResults() async throws {
        for (view, query) in [(MailView.unreadInbox, ""), (.inbox, "is:unread")] {
            let (mail, _) = try await unreadQuote(in: view, query: query)
            mail.open(quote)
            mail.readSelection()
            try await awaitRead { !mail.rows.contains { $0.id == quote } && !mail.fetching }
            XCTAssertTrue(mail.readerVisible)
            XCTAssertEqual(mail.selectedRow?.id, quote)
            XCTAssertFalse(mail.messages.isEmpty)
            XCTAssertTrue(mail.canMarkDone([quote]))
            XCTAssertFalse(mail.canUndo)
            mail.readerPresented = false
            mail.mobileThread = false
            XCTAssertNotEqual(mail.selectedRow?.id, quote)
        }
    }

    func testOpeningDoesNotStealUndoFromAStarOnTheSameConversation() async throws {
        let (mail, _) = try await unreadQuote()
        let starred = try XCTUnwrap(mail.selectedRow).starred
        mail.perform(.star(!starred), label: "Star")
        try await awaitRead { mail.selectedRow?.starred == !starred && mail.canUndo }
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        mail.open(quote)
        mail.readSelection()
        try await awaitRead { mail.selectedRow?.unread == false }
        XCTAssertEqual(mail.notice?.receipt, receipt)
        mail.undoLast()
        try await awaitRead { mail.selectedRow?.starred == starred && !mail.fetching }
        XCTAssertEqual(mail.selectedRow?.unread, false)
    }

    func testDoneFromUnreadFilesJustTheConversationStillOnScreen() async throws {
        let (mail, engine) = try await unreadQuote(in: .unreadInbox)
        let rest = mail.rows.filter { $0.id != quote }.map(\.id)
        mail.open(quote)
        mail.readSelection()
        try await awaitRead { !mail.rows.contains { $0.id == quote } && !mail.fetching }
        XCTAssertEqual(mail.activeKeys, [quote])
        mail.perform(.archive, label: "Done")
        let filed = await mail.waitForEdits()
        XCTAssertTrue(filed)
        try await awaitRead { mail.canUndo && !mail.fetching }
        let done: MailPage = try await engine.call(.init(op: "list", view: .archive))
        XCTAssertTrue(done.rows.contains { $0.id == quote && !$0.unread })
        XCTAssertEqual(mail.rows.map(\.id), rest)
        XCTAssertNotEqual(mail.selectedRow?.id, quote)
        mail.undoLast()
        let restored = await mail.waitForEdits()
        XCTAssertTrue(restored)
        try await awaitRead { !mail.canUndo && !mail.working && !mail.fetching }
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox), lane: .write)
        XCTAssertTrue(inbox.rows.contains { $0.id == quote && !$0.unread })
        XCTAssertEqual(mail.folder, .unreadInbox)
        XCTAssertEqual(mail.rows.map(\.id), rest)
        let notice = try XCTUnwrap(mail.notice)
        XCTAssertEqual(notice.message, "Back in Inbox")
        XCTAssertEqual(notice.restored?.id, quote)
        let scope = mail.accountId
        mail.showRestored(notice)
        try await awaitRead { mail.folder == .inbox && !mail.fetching }
        XCTAssertEqual(mail.selectedRow?.id, quote)
        XCTAssertEqual(mail.accountId, scope)
        XCTAssertNil(mail.notice)
        mail.navigate(.unreadInbox, account: scope)
        mail.showRestored(notice)
        XCTAssertEqual(mail.folder, .unreadInbox)
    }

    func testUnreadCountsMatchTheUnifiedListAndRespectAccountScope() async throws {
        let (mail, engine) = try await sample()
        for scope: String? in [nil, "personal", "work"] {
            let result: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: scope))
            let rows = mail.rows.filter { $0.unread && (scope == nil || scope == $0.accountId) }
            XCTAssertEqual(result.unread(in: .inbox), rows.count)
            XCTAssertNil(result.label(in: .sent))
        }
    }

    func testContactResponseIncludesRecentThreadsAndFollowUps() throws {
        let contact = try JSONDecoder().decode(MailContact.self, from: Data("""
        {"name":"Dana","email":"dana@example.test",
         "recent":[{"threadId":"older","subject":"Budget","at":4102444800,"unread":true}],
         "followUps":[{"draftId":"d","revision":"1","due":4102444900,"count":1}]}
        """.utf8))
        XCTAssertEqual(contact.recent.first?.threadId, "older")
        XCTAssertEqual(contact.recent.first?.at, 4_102_444_800)
        XCTAssertEqual(contact.recent.first?.unread, true)
        XCTAssertEqual(contact.followUps.first?.draftId, "d")
    }

    func testContactLookupLeavesBodiesAndReadStateAloneAndWritesFromSourceAccount() async throws {
        let (mail, engine) = try await sample()
        let before = try XCTUnwrap(mail.selectedRow)
        let result = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(result)
        XCTAssertEqual(contact.email, "maya@paper.example")
        XCTAssertTrue(mail.messages.isEmpty)
        let inbox: MailPage = try await engine.call(.init(op: "list", view: .inbox))
        XCTAssertEqual(inbox.rows.first { $0.id == quote }?.unread, before.unread)
        XCTAssertNil(mail.accountId)
        mail.writeTo(contact, for: quote)
        try await settle(mail)
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.account.id, quote.accountId)
        XCTAssertEqual(editor.sender, editor.account.email)
        XCTAssertEqual(editor.draft.to, contact.email)
        XCTAssertNil(editor.draft.threadId)
        XCTAssertTrue(editor.draft.cc.isEmpty && editor.draft.bcc.isEmpty)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertTrue(mail.editor === editor)
    }

    func testTemporaryLookupFailureKeepsOnlyTheCurrentContactUntilRecovery() async throws {
        let (mail, _) = try await sample()
        let result = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(result)
        let visit = try XCTUnwrap(contact.visit)
        let loaded = ContactResult(visit, contact: contact)
        let busy = ContactResult(visit, error: MailFailure(code: "syncBusy"), previous: loaded)
        XCTAssertEqual(busy.contact, contact)
        XCTAssertTrue(busy.failed)
        let retry = ContactResult(visit, error: MailFailure(code: "storage"), previous: busy)
        XCTAssertEqual(retry, busy)
        for error in ["wrongAccount", "invalid", "addressChanged", "denied"] {
            XCTAssertNil(ContactResult(visit, error: MailFailure(code: error), previous: retry).contact)
        }
        let cleared = ContactResult(visit, contact: nil)
        XCTAssertNil(cleared.contact)
        XCTAssertFalse(cleared.failed)
        XCTAssertNil(ContactResult(visit, error: MailFailure(code: "storage"), previous: cleared).contact)
        mail.selection = nil
        mail.selection = quote
        let returned = try XCTUnwrap(mail.contactVisit(for: quote))
        XCTAssertNotEqual(visit, returned)
        XCTAssertNil(ContactResult(returned, error: MailFailure(code: "storage"), previous: loaded).contact)
        XCTAssertNil(ContactResult(returned, contact: contact).contact)
        let next = try await mail.contactContext(quote)
        let recovered = ContactResult(returned, contact: next)
        XCTAssertEqual(recovered.contact?.email, contact.email)
        XCTAssertFalse(recovered.failed)
    }

    func testContactDoesNotOutliveTheSelectionOrAccount() async throws {
        let (mail, _) = try await sample()
        let result = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(result)
        mail.accountId = "personal"
        let foreign = try await mail.contactContext(quote)
        XCTAssertNil(foreign)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        mail.accountId = nil
        mail.writeTo(contact, for: quote)
        XCTAssertTrue(mail.working)
        // Leave and return before the composer task gets its first turn.
        mail.selection = nil
        mail.selection = quote
        try await settle(mail)
        XCTAssertNil(mail.editor)
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.editor)
        mail.rows = []
        let absent = try await mail.contactContext(quote)
        XCTAssertNil(absent)
    }

    #if os(macOS)
    func testContactStaysVisibleAcrossReturnAndEscapeWithoutReusingActions() async throws {
        let (mail, engine) = try await sample()
        mail.messages = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                    threadId: quote.threadId))
        let listed = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(listed)
        let listVisit = try XCTUnwrap(contact.visit)
        let list = ContactResult(listVisit, contact: contact)
        XCTAssertTrue(list.canDisplay(for: listVisit, messages: mail.messages))
        mail.readerPresented = true
        let readerVisit = try XCTUnwrap(mail.contactVisit(for: quote))
        XCTAssertNotEqual(readerVisit, listVisit)
        XCTAssertTrue(list.canDisplay(for: readerVisit, messages: mail.messages))
        XCTAssertFalse(list.canDisplay(for: readerVisit, messages: []))
        XCTAssertFalse(mail.canActOnContact(listVisit))
        mail.writeTo(contact, for: quote)
        mail.openRelated(try XCTUnwrap(contact.recent.first), for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.relatedThread)
        let busy = ContactResult(listVisit, error: MailFailure(code: "syncBusy"), previous: list)
        XCTAssertFalse(busy.canDisplay(for: readerVisit, messages: mail.messages))
        let missing = ContactResult(listVisit, contact: nil)
        XCTAssertFalse(missing.canDisplay(for: readerVisit, messages: mail.messages))

        let loaded = try await mail.contactContext(quote)
        let reader = ContactResult(readerVisit, contact: loaded)
        mail.readerPresented = false
        XCTAssertTrue(reader.canDisplay(for: mail.contactVisit(for: quote), messages: mail.messages))
        XCTAssertFalse(mail.canActOnContact(readerVisit))
        mail.accountId = "personal"
        XCTAssertFalse(reader.canDisplay(for: mail.contactVisit(for: quote), messages: mail.messages))
        mail.accountId = nil
        mail.selection = nil
        mail.selection = quote
        XCTAssertFalse(reader.canDisplay(for: mail.contactVisit(for: quote), messages: mail.messages))
    }

    func testReopeningAWorkReplyOverThePersonalInboxScopesTheSidebarToTheDraft() async throws {
        let (mail, engine) = try await sample()
        let personal = try XCTUnwrap(mail.rows.first { $0.accountId == "personal" && $0.sender.contains("Maya") }?.id)
        mail.messages = try await engine.call(.init(op: "thread", accountId: quote.accountId, threadId: quote.threadId))
        mail.compose(.reply)
        try await settle(mail)
        let reply = try XCTUnwrap(mail.editor)
        XCTAssertEqual(reply.replyThread, quote.threadId)
        mail.editor = nil
        mail.selection = personal
        mail.messages = try await engine.call(.init(op: "thread", accountId: personal.accountId, threadId: personal.threadId))
        mail.readerPresented = true
        let prior = try await mail.contactContext(personal)
        let old = try XCTUnwrap(prior?.visit)
        XCTAssertEqual(old.account.id, "personal")

        // A saved reply opens on top of the previous selection, even when
        // the original thread isn't in the current page of search results.
        mail.rows.removeAll { $0.id == quote }
        mail.editor = reply
        XCTAssertNil(mail.contactVisit(for: personal))
        XCTAssertFalse(mail.canActOnContact(old))
        XCTAssertNil(mail.contactVisit(for: quote))
        _ = try await reply.original()
        let initial = try XCTUnwrap(mail.contactVisit(for: quote)?.replySender)
        XCTAssertEqual(initial.name, "Maya Patel")
        XCTAssertEqual(initial.email, "maya@paper.example")
        XCTAssertTrue(initial.recent.isEmpty && initial.followUps.isEmpty)
        XCTAssertNil(initial.visit)
        XCTAssertNil(old.replySender)
        let sidebar = try await mail.contactContext(quote)
        let visit = try XCTUnwrap(sidebar?.visit)
        XCTAssertEqual(visit.key, quote)
        XCTAssertEqual(sidebar?.email, prior?.email)
        XCTAssertEqual(visit.account.id, "work")
        XCTAssertFalse(mail.canActOnContact(visit))
        XCTAssertFalse(try XCTUnwrap(sidebar).recent.isEmpty)
        XCTAssertTrue(try XCTUnwrap(sidebar).recent.allSatisfy { $0.visit == visit })
        XCTAssertNil(mail.contactVisit(for: personal))
        mail.editor = nil
        XCTAssertNil(mail.contactVisit(for: quote))
        XCTAssertEqual(mail.contactVisit(for: personal)?.account.id, "personal")
        XCTAssertEqual(mail.selection, personal)
    }
    #endif

    func testContactLookupCannotReplaceTheReaderSenderBeforeTheSyncNotice() async throws {
        let (mail, engine) = try await sample()
        let rows: [MailMessage] = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                               threadId: quote.threadId))
        let original = try XCTUnwrap(rows.first)
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(original)) as? [String: Any])
        object["from"] = "same-name@paper.example"
        let held = try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: object))
        mail.messages = [held]
        let listContact = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(listContact)
        XCTAssertTrue(mail.canActOnContact(try XCTUnwrap(contact.visit)))
        mail.readerPresented = true
        XCTAssertFalse(mail.hasNewMessage)
        XCTAssertFalse(mail.canActOnContact(try XCTUnwrap(contact.visit)))
        #if os(macOS)
        let list = ContactResult(try XCTUnwrap(contact.visit), contact: contact)
        XCTAssertFalse(list.canDisplay(for: mail.contactVisit(for: quote), messages: mail.messages))
        #endif
        mail.writeTo(contact, for: quote)
        XCTAssertFalse(mail.working)
        let stale = try await mail.contactContext(quote)
        XCTAssertNil(stale)

        // A replacement can keep both the message ID and the list's display name.
        mail.messages = [original]
        #if os(macOS)
        XCTAssertFalse(list.canDisplay(for: mail.contactVisit(for: quote), messages: mail.messages))
        #endif
        let loaded = try await mail.contactContext(quote)
        let previous = try XCTUnwrap(loaded)
        let thread = try XCTUnwrap(previous.recent.first)
        let visit = try XCTUnwrap(previous.visit)
        XCTAssertTrue(mail.canActOnContact(visit))
        mail.messages = [held]
        XCTAssertEqual(held.id, original.id)
        XCTAssertFalse(mail.canActOnContact(visit))
        mail.openRelated(thread, for: quote)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.relatedThread)
        mail.writeTo(previous, for: quote)
        XCTAssertFalse(mail.working)

        mail.messages = rows
        // Restoring the same name and address must not revive the old actions.
        XCTAssertFalse(mail.canActOnContact(visit))
        let current = try await mail.contactContext(quote)
        XCTAssertEqual(current?.email, "maya@paper.example")
        XCTAssertTrue(mail.canActOnContact(try XCTUnwrap(current?.visit)))
    }

    func testNewMessageClickSurvivesAnUnchangedReadButNotAChangeOfRecipient() async throws {
        let (mail, engine) = try await sample()
        mail.messages = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                    threadId: quote.threadId))
        mail.readerPresented = true
        let loaded = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(loaded)
        mail.writeTo(contact, for: quote)
        XCTAssertTrue(mail.working)
        mail.open(quote)
        XCTAssertNil(mail.contactVisit(for: quote))
        try await settle(mail)
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.draft.to, contact.email)
        XCTAssertEqual(editor.draft.accountId, quote.accountId)
        XCTAssertNil(editor.draft.threadId)
        mail.editor = nil

        mail.writeTo(contact, for: quote)
        XCTAssertTrue(mail.working)
        let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        let replacement = try mail.messages.map { message in
            let data = try JSONEncoder().encode(message)
            var record = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
            record["from"] = "replacement@paper.example"
            return try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: record))
        }
        mail.finishThreadRead(.success(replacement), for: quote, generation: generation)
        try await settle(mail)
        XCTAssertNil(mail.editor)
    }

    func testVisibleContactSurvivesRefreshButCantActUntilTheReadSucceeds() async throws {
        let (mail, engine) = try await sample()
        mail.messages = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                    threadId: quote.threadId))
        mail.readerPresented = true
        let loaded = try await mail.contactContext(quote)
        let contact = try XCTUnwrap(loaded)
        let visit = try XCTUnwrap(contact.visit)
        let first = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        XCTAssertEqual(mail.contactDisplayVisit(for: quote), visit)
        XCTAssertNil(mail.contactDisplayVisit(for: MailKey(accountId: "personal", threadId: quote.threadId)))
        XCTAssertNil(mail.contactVisit(for: quote))
        XCTAssertFalse(mail.canActOnContact(visit))
        mail.writeTo(contact, for: quote)
        mail.openRelated(try XCTUnwrap(contact.recent.first), for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.relatedThread)

        let next = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        mail.finishThreadRead(.success(mail.messages), for: quote, generation: first)
        XCTAssertEqual(mail.contactDisplayVisit(for: quote), visit)
        XCTAssertFalse(mail.canActOnContact(visit))
        var updated = mail.messages
        updated[0].unread.toggle()
        mail.finishThreadRead(.success(updated), for: quote, generation: next)
        XCTAssertEqual(mail.contactVisit(for: quote), visit)
        XCTAssertTrue(mail.canActOnContact(visit))

        let retry = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: quote, generation: retry)
        XCTAssertNil(mail.contactDisplayVisit(for: quote))
        XCTAssertFalse(mail.canActOnContact(visit))
    }

    func testContactIdentityTracksParticipantsAndDeliveryLabelsButIgnoresStars() async throws {
        let (mail, engine) = try await sample()
        let rows: [MailMessage] = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                              threadId: quote.threadId))
        let original = try XCTUnwrap(rows.first)
        let encoded = try JSONEncoder().encode(original)
        func changed(_ field: String, to value: Any) throws -> MailMessage {
            var record = try XCTUnwrap(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
            record[field] = value
            return try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: record))
        }
        let plain = try changed("labels", to: ["INBOX"])
        XCTAssertTrue(ContactVisit.sameCorrespondents([original], [try changed("starred", to: !original.starred)]))
        XCTAssertTrue(ContactVisit.sameCorrespondents([plain], [try changed("labels", to: ["STARRED"])]))
        for value in ["SENT", "Draft", "DRAFT"] {
            XCTAssertFalse(ContactVisit.sameCorrespondents([plain], [try changed("labels", to: [value])]))
        }
        for field in ["to", "cc", "bcc"] {
            XCTAssertFalse(ContactVisit.sameCorrespondents([original], [try changed(field, to: ["other@paper.example"])]))
        }
        XCTAssertFalse(ContactVisit.sameCorrespondents([plain], [try changed("folder", to: "trash")]))
        XCTAssertNil(mail.contactDisplayVisit(for: MailKey(accountId: "personal", threadId: quote.threadId)))
    }

    func testNewMessageMustBeRevealedBeforeContactActionsResume() async throws {
        let (mail, engine) = try await sample()
        let rows: [MailMessage] = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                               threadId: quote.threadId))
        XCTAssertEqual(rows.count, 2)
        mail.readerPresented = true
        mail.messages = Array(rows.prefix(1))
        let result = try await mail.contactContext(quote)
        let old = try XCTUnwrap(result)
        let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
        XCTAssertTrue(mail.isOpeningContact(quote))
        XCTAssertFalse(mail.isOpeningContact(MailKey(accountId: "personal", threadId: quote.threadId)))
        XCTAssertNil(mail.contactVisit(for: quote))
        mail.finishThreadRead(.success(rows), for: quote, generation: generation)
        XCTAssertTrue(mail.hasNewMessage)
        XCTAssertFalse(mail.isOpeningContact(quote))
        XCTAssertEqual(mail.messages.count, 1)
        XCTAssertNil(mail.contactVisit(for: quote))
        XCTAssertNil(mail.contactDisplayVisit(for: quote))
        mail.writeTo(old, for: quote)
        XCTAssertFalse(mail.working)
        mail.revealLatest()
        XCTAssertEqual(mail.messages.count, 2)
        XCTAssertFalse(mail.isOpeningContact(quote))
        XCTAssertNotNil(mail.contactVisit(for: quote))
        mail.writeTo(old, for: quote)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.editor)
    }

    func testReplyWaitsForUnreadCorrectionDuringAddressLookupOrDismissal() async throws {
        for afterPicker in [false, true] {
            let (mail, engine) = try await sample()
            let rows: [MailMessage] = try await engine.call(.init(op: "thread", accountId: quote.accountId,
                                                                   threadId: quote.threadId))
            let draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: quote.accountId,
                                                                  threadId: quote.threadId, mode: .reply), lane: .write)
            mail.readerPresented = true
            mail.messages = Array(rows.prefix(1))
            let generation = try XCTUnwrap(mail.beginThreadRead(quote, showMobile: false))
            if afterPicker { mail.sheet = .chooseFrom }
            try await mail.present(draft, existing: false, selectionAtStart: mail.selectionVersion) {
                if !afterPicker && !mail.hasNewMessage {
                    mail.finishThreadRead(.success(rows), for: self.quote, generation: generation)
                }
            }
            if afterPicker {
                XCTAssertNotNil(mail.pendingEditor)
                mail.finishThreadRead(.success(rows), for: quote, generation: generation)
                mail.sheetDismissed()
            }
            XCTAssertTrue(mail.hasNewMessage)
            XCTAssertNil(mail.pendingEditor)
            XCTAssertNil(mail.editor)
            mail.revealLatest()
            mail.compose(.reply)
            try await settle(mail)
            XCTAssertEqual(mail.editor?.draft.threadId, quote.threadId)
            XCTAssertEqual(mail.editor?.draft.accountId, quote.accountId)
        }
    }

    func testContactHistoryRefreshesWithoutReloadingAnotherThreadsReminders() async throws {
        let (mail, engine) = try await sample()
        let result = try await mail.contactContext(quote)
        let other = try XCTUnwrap(result?.recent.first)
        _ = try await mail.applyChanges()
        try await awaitRead { !mail.fetching }
        let key = MailKey(accountId: quote.accountId, threadId: other.threadId)
        XCTAssertNotEqual(key, quote)
        let contacts = mail.contactRefresh
        let reminders = mail.followUpRefresh
        let change: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .star(true)), lane: .write)
        XCTAssertEqual(change.changed, 1)
        _ = try await mail.applyChanges()
        XCTAssertEqual(mail.selection, quote)
        XCTAssertGreaterThan(mail.contactRefresh, contacts)
        XCTAssertEqual(mail.followUpRefresh, reminders)

        let updated = mail.contactRefresh
        let starred = try XCTUnwrap(mail.selectedRow).starred
        let changed: MailReceipt = try await engine.call(.init(op: "mutate", keys: [quote], action: .star(!starred)), lane: .write)
        XCTAssertEqual(changed.changed, 1)
        _ = try await mail.applyChanges()
        XCTAssertGreaterThan(mail.contactRefresh, updated)
        XCTAssertGreaterThan(mail.followUpRefresh, reminders)
    }

    func testReviewIsScopedToTheSelectionAndRefreshesForTheRelatedThread() async throws {
        let (mail, engine) = try await sample()
        let result = try await mail.contactContext(quote)
        let thread = try XCTUnwrap(result?.recent.first)
        let key = MailKey(accountId: quote.accountId, threadId: thread.threadId)
        mail.openRelated(thread, for: quote)
        var origin = try XCTUnwrap(mail.selectedRow)
        origin.count += 1
        origin.sender = "Another participant"
        mail.rows = [origin]
        XCTAssertTrue(mail.canReadRelated(thread))
        let messages = try await mail.relatedMessages(thread)
        XCTAssertFalse(messages.isEmpty)
        let before = mail.relatedRefresh
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .archive), lane: .write)
        _ = try await mail.applyChanges()
        XCTAssertGreaterThan(mail.relatedRefresh, before)
        mail.selection = nil
        mail.selection = quote
        XCTAssertFalse(mail.canReadRelated(thread))
    }

    func testRelatedOpensAnArchivedThreadByExactKeyFromSearch() async throws {
        let (mail, engine) = try await sample()
        mail.rows = [try XCTUnwrap(mail.selectedRow)]
        mail.query = "800"
        let result = try await mail.contactContext(quote)
        let thread = try XCTUnwrap(result?.recent.first)
        let target = MailKey(accountId: quote.accountId, threadId: thread.id)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [target], action: .archive), lane: .write)
        mail.openRelated(thread, for: quote)
        XCTAssertEqual(mail.sheet, .related)
        let messages = try await mail.relatedMessages(thread)
        XCTAssertFalse(messages.isEmpty)
        XCTAssertTrue(messages.allSatisfy { $0.accountId == quote.accountId && $0.threadId == target.threadId })
        XCTAssertEqual(mail.selection, quote)
        XCTAssertEqual(mail.folder, .inbox)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.query, "800")
        XCTAssertTrue(mail.messages.isEmpty)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [target], action: .trash), lane: .write)
        let afterTrash = try await mail.relatedMessages(thread)
        XCTAssertTrue(afterTrash.isEmpty)
        XCTAssertEqual(mail.selection, quote)
        mail.sheet = nil
        XCTAssertNil(mail.relatedThread)
        mail.accountId = "personal"
        mail.openRelated(thread, for: quote)
        XCTAssertNil(mail.sheet)
        let stale = try await mail.relatedMessages(thread)
        XCTAssertTrue(stale.isEmpty)
    }
}
