#if os(macOS)
import SwiftUI
import Observation
import XCTest
@testable import Spoke

/// Use the same views, asynchronous worker and encrypted Rust store as a
/// regular window, without loading a keychain or asking for an account.
@MainActor
final class InboxWindowTests: XCTestCase {
    private let secret = Data(repeating: 39, count: 32).base64EncodedString()

    func testDraftCursorResumesTheSameRowUnlessTheUserHasAlreadyMoved() {
        let a = MailDraftRow.Key(accountId: "personal", draftId: "same")
        let b = MailDraftRow.Key(accountId: "work", draftId: "same")
        let c = MailDraftRow.Key(accountId: "work", draftId: "other")
        var cursor = DraftSelection()
        cursor.refresh(from: [a, b], to: [a, b], resuming: b)
        XCTAssertEqual(cursor.key, b)
        cursor = DraftSelection()
        cursor.refresh(from: [a, c], to: [a, c], resuming: b)
        var moved = cursor
        moved.step(1, in: [a, c])
        moved.refresh(from: [a, c], to: [a, c, b], resuming: b)
        XCTAssertEqual(moved.key, c)
        cursor.refresh(from: [a, c], to: [a, c, b], resuming: b)
        XCTAssertEqual(cursor.key, b)
    }

    func testDraftCursorFollowsTheAccountAndDraftThroughRefreshAndRemoval() {
        let a = MailDraftRow.Key(accountId: "personal", draftId: "same")
        let b = MailDraftRow.Key(accountId: "work", draftId: "same")
        let c = MailDraftRow.Key(accountId: "work", draftId: "other")
        var cursor = DraftSelection()
        cursor.refresh(from: [], to: [a, b])
        XCTAssertEqual(cursor.key, a)
        cursor.step(-1, in: [a, b])
        XCTAssertEqual(cursor.key, a)
        cursor.step(1, in: [a, b])
        cursor.step(1, in: [a, b])
        XCTAssertEqual(cursor.key, b)
        cursor.refresh(from: [a, b], to: [b, c, a])
        XCTAssertEqual(cursor.key, b)
        cursor.refresh(from: [b, c, a], to: [c, a])
        XCTAssertEqual(cursor.key, c)
        cursor.step(1, in: [c, a])
        cursor.refresh(from: [c, a], to: [c])
        XCTAssertEqual(cursor.key, c)
        cursor.refresh(from: [c], to: [])
        cursor.step(1, in: [])
        XCTAssertNil(cursor.key)
    }

    private func ready(waitingFor state: @autoclosure () -> String = "mail state", _ predicate: @MainActor () -> Bool,
                       file: StaticString = #filePath, line: UInt = #line) async throws {
        let until = ContinuousClock.now.advanced(by: .seconds(30))
        while !predicate() {
            if ContinuousClock.now >= until {
                XCTFail("Timed out waiting for \(state())", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(25))
        }
    }

    private func sample(_ directory: URL) async throws -> Workspace {
        let mail = Workspace()
        mail.engine = try await MailEngine.open(directory: directory, key: secret)
        try await mail.installSample()
        mail.loading = false
        try await ready { !mail.fetching && !mail.messages.isEmpty }
        return mail
    }

    private struct CountProbe: View {
        @Environment(\.inboxCounts) var counts
        let changed: (InboxCounts?) -> Void
        var body: some View {
            Color.clear.onChange(of: counts, initial: true) { _, new in changed(new) }
        }
    }

    func testClickingUnreadCountTogglesOnlyThisMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.rows.contains { !$0.unread } }
        let initialCount = mail.rows.count
        let counts: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: "work"))
        XCTAssertGreaterThan(counts.inbox, 0)
        var appeared = false
        let sidebar = NSHostingView(rootView: MailboxSidebar().environment(mail).environment(\.inboxCounts, counts)
            .onAppear { appeared = true })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 188, height: 716),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = sidebar
        window.orderForLayout()
        defer { window.close() }
        try await ready(waitingFor: "mailbox sidebar") { appeared && mail.connected }
        try window.clickContent(160, 113)
        try await ready(waitingFor: "unread inbox") { mail.folder == .unreadInbox && mail.query.isEmpty && !mail.fetching && !mail.rows.isEmpty }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" && $0.isInInbox && $0.unread })
        XCTAssertLessThan(mail.rows.count, initialCount)
        try window.clickContent(160, 113)
        try await ready(waitingFor: "all inbox mail") { mail.folder == .inbox && mail.query.isEmpty && !mail.fetching && mail.rows.count == initialCount }
        XCTAssertEqual(mail.accountId, "work")
        await engine.shutdown()
    }

    func testUnreadCountsCatchUpDuringRepeatedRefreshesAndClearOnSwitch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let row = try XCTUnwrap(mail.rows.first { $0.unread && $0.id != mail.selection })
        let first: InboxCounts = try await engine.call(.init(op: "inboxCounts"))
        var seen = [InboxCounts?]()
        var latest: InboxCounts? { seen.last ?? nil }
        let content = NSHostingView(rootView: CountProbe { seen.append($0) }
            .modifier(InboxCountSource()).environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 240, height: 84),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        try await ready { latest == first }
        // Local edits must refresh the sidebar while provider polling is paused.
        let version = mail.countsVersion
        mail.perform(.archive, label: "Done", on: [row.id])
        let filed = await mail.waitForEdits()
        XCTAssertTrue(filed)
        let notice = try XCTUnwrap(mail.notice)
        let receipt = try XCTUnwrap(notice.receipt)
        XCTAssertTrue(notice.message.contains("Moved to Done"))
        XCTAssertTrue(notice.message.contains(row.accountId == "work" ? "Work" : "Personal"))
        XCTAssertFalse(notice.message.contains(row.subject))
        guard mail.countsVersion != version else { return XCTFail("Done left the unread badge stale") }
        try await ready(waitingFor: "Done to update the unread badge") { latest?.inbox == first.inbox - 1 }
        mail.undoLast(receipt)
        let restored = await mail.waitForEdits()
        XCTAssertTrue(restored)
        try await ready(waitingFor: "Undo to restore the unread badge") { latest == first }

        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [row.id], action: .read(true)), lane: .write)
        try await mail.applyChanges()
        let next: InboxCounts = try await engine.call(.init(op: "inboxCounts"))
        XCTAssertEqual(next.inbox, first.inbox - 1)

        // Keep the count invalidated more frequently than the refresh interval.
        // It must become visible before the last change.
        var star = row.starred
        let deadline = ContinuousClock.now.advanced(by: .seconds(30))
        while latest?.inbox != next.inbox && ContinuousClock.now < deadline {
            star.toggle()
            let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [row.id], action: .star(star)), lane: .write)
            try await mail.applyChanges()
            try await Task.sleep(for: .milliseconds(45))
        }
        XCTAssertEqual(latest?.inbox, next.inbox)
        let before = seen.count
        mail.accountId = "personal"
        let personal: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: "personal"))
        try await ready { seen.count > before && latest == personal }
        XCTAssertNil(seen[before])
        await engine.shutdown()
    }

    func testReaderFilingUsesVisibleAccountAndListFilingKeepsItsSelection() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let reading = try XCTUnwrap(mail.selection)
        let other = try XCTUnwrap(mail.rows.first { $0.accountId != reading.accountId }).id
        mail.marked = [other]
        mail.presentFiling(for: reading)
        XCTAssertEqual(mail.filingKeys, [reading])
        mail.file(.star(true), label: "Starred")
        mail.sheet = nil
        try await ready { !mail.working && !mail.fetching }
        XCTAssertTrue(try XCTUnwrap(mail.rows.first { $0.id == reading }).starred)
        XCTAssertTrue(mail.filingKeys.isEmpty)

        mail.marked = [reading, other]
        mail.presentFiling()
        XCTAssertEqual(Set(mail.filingKeys), [reading, other])
        mail.marked = [other]
        XCTAssertTrue(mail.filingKeys.isEmpty)
        mail.file(.archive, label: "Archived")
        XCTAssertFalse(mail.working)
        mail.sheet = nil

        mail.selection = reading
        mail.presentFiling(for: reading)
        mail.selection = other
        XCTAssertTrue(mail.filingKeys.isEmpty)
        mail.sheet = nil
        mail.presentFiling(for: reading)
        XCTAssertNil(mail.sheet)
    }

    func testOverviewRejectsMismatchedDeliveryKeysAndUnexpectedDraftPreviews() throws {
        let work = DeliveryIssues(drafts: [], uncertain: [], earlier: [])
        let foreign = DeliveryIssues(drafts: [], uncertain: [.init(
            accountId: "personal", draftId: "same", internetId: "delayed@example.org",
            subject: "Personal", attemptedAt: 123, replied: false
        )], earlier: [])
        var draft = MailDraftRow(
            id: "same", accountId: "work", subject: "Quote", to: "maya@paper.example",
            revision: 1, updated: 123, hasAttachments: false, hasCc: nil, hasBcc: nil, preview: "For review"
        )
        func read(_ issues: [String: DeliveryIssues], previews: Bool = true) throws {
            let snapshot = MailboxOverview(drafts: .init(rows: [draft], more: false),
                outbox: [], delivery: issues, searches: [:])
            try snapshot.validate(scope: "work", accounts: ["work", "personal"], previews: previews)
        }
        XCTAssertNoThrow(try read(["work":work]))
        XCTAssertThrowsError(try read(["work":work], previews: false))
        draft.preview = nil
        draft.ccPreview = "team@example.test"
        XCTAssertThrowsError(try read(["work":work], previews: false))
        draft.ccPreview = nil
        draft.bccPreview = "review@example.test"
        XCTAssertThrowsError(try read(["work":work], previews: false))
        draft.clearPreviews()
        XCTAssertNoThrow(try read(["work":work], previews: false))
        XCTAssertThrowsError(try read(["work":foreign]))
        XCTAssertThrowsError(try read(["personal":foreign]))
        XCTAssertThrowsError(try read(["work":work, "personal":foreign]))
    }

    func testReplyCommandsRequireDeliveredMailFromTheSelectedConversation() {
        let mail = Workspace()
        let selected = MailKey(accountId: "work", threadId: "quote")
        mail.selection = selected
        func message(_ account: String, _ thread: String, folder: String = "inbox") -> MailMessage {
            MailMessage(id: "m", accountId: account, threadId: thread, internetId: "m@example.org",
                        inReplyTo: "", references: [], from: "sam@example.org", senderName: "Sam",
                        subject: "Quote", body: "Revised", revision: "1", to: [], cc: [], at: 0,
                        attachments: [], labels: [], unread: false, starred: false, folder: folder)
        }
        let actions: [MailCommand] = [.reply, .replyAll, .forward, .summarize]
        func check(_ allowed: Bool, line: UInt = #line) {
            for command in actions {
                XCTAssertEqual(command.available(in: mail), allowed, command.rawValue, line: line)
            }
        }
        check(false)
        mail.messages = [message("work", "quote", folder: "drafts")]
        check(false)
        mail.messages = [message("personal", "quote")]
        check(false)
        mail.messages = [message("work", "earlier")]
        check(false)
        mail.messages = [message("work", "quote"), message("work", "quote", folder: "drafts")]
        check(true)
        mail.marked = [selected, MailKey(accountId: "personal", threadId: "quote")]
        check(false)
        mail.marked = [selected]
        check(true)
        mail.selection = nil
        check(false)
    }

    func testSavingAFileRequiresTheVersionInTheReader() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        var message = try XCTUnwrap(mail.messages.last)
        let info = try XCTUnwrap(message.file(at: 0))
        XCTAssertTrue(message.attachments[0].data.isEmpty)
        XCTAssertGreaterThan(info.bytes, 0)
        XCTAssertFalse(info.displaySize.isEmpty)
        let preview: AttachmentPreview = try await engine.call(message.attachmentRequest(at: 0, preview: true))
        XCTAssertEqual(preview.text, "400 copies — USD 650\n")
        let saved: ComposeAttachment = try await engine.call(message.attachmentRequest(at: 0))
        XCTAssertEqual(info.bytes, Int64(saved.byteCount))
        XCTAssertEqual(saved.name, message.attachments[0].name)
        XCTAssertThrowsError(try message.attachmentRequest(at: -1))
        message.attachmentInfo = [AttachmentInfo(bytes: info.bytes, version: "stale")]
        do {
            let _: ComposeAttachment = try await engine.call(message.attachmentRequest(at: 0))
            XCTFail("A replaced file was returned to the reader")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "conflict")
        }
        message.attachmentInfo = [nil]
        XCTAssertThrowsError(try message.attachmentRequest(at: 0))
        message.attachmentInfo = nil
        XCTAssertThrowsError(try message.attachmentRequest(at: 0))
    }

    func testOpeningAnEarlierSearchResultKeepsTheCorrectReplySource() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let row = try XCTUnwrap(mail.selectedRow)
        let match = try XCTUnwrap(row.searchMatch)
        XCTAssertEqual(MailCommand.reply.label(in: mail), "Reply to latest")
        XCTAssertEqual(MailCommand.replyAll.label(in: mail), "Reply all to latest")
        XCTAssertEqual(MailCommand.forward.label(in: mail), "Forward latest")
        var ordinary = row
        ordinary.searchMatch = nil
        XCTAssertEqual(ordinary.replyLabel, "Reply")
        XCTAssertEqual(ordinary.replyAllLabel, "Reply all")
        XCTAssertEqual(ordinary.forwardLabel, "Forward")
        ordinary.hasDraft = true
        XCTAssertEqual(ordinary.replyLabel, "Reply or resume draft")
        ordinary.searchMatch = match
        XCTAssertEqual(ordinary.replyLabel, "Reply to latest")
        XCTAssertTrue(match.spoken.contains("earlier message"))
        XCTAssertTrue(match.text.contains("USD 800"))
        XCTAssertTrue(match.context(latest: row.date).hasPrefix("Earlier"))
        XCTAssertEqual(match.earlierMessage(in: mail.messages, for: row.id), "q1")
        let earlier = try XCTUnwrap(mail.messages.first)
        let amount = try XCTUnwrap(match.bodyHit(in: earlier, for: row.id))
        XCTAssertEqual((earlier.body as NSString).substring(with: amount), "800")
        XCTAssertNil(match.bodyHit(in: try XCTUnwrap(mail.messages.last), for: row.id))
        var replaced = match
        replaced.bodyRange = .init(start: 0, length: 3)
        XCTAssertNil(replaced.bodyHit(in: earlier, for: row.id))
        XCTAssertNil(match.earlierMessage(in: Array(mail.messages.dropFirst()), for: row.id))
        XCTAssertNil(match.earlierMessage(in: Array(mail.messages.dropLast()), for: row.id))
        XCTAssertNil(match.earlierMessage(in: mail.messages, for: .init(accountId: "personal", threadId: row.threadId)))
        XCTAssertNil(match.earlierMessage(in: mail.messages, for: .init(accountId: row.accountId, threadId: "another")))
        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        let reply = try await editor.original()
        XCTAssertEqual(reply.message.id, "q2")
        XCTAssertTrue(reply.message.body.contains("USD 650"))
        XCTAssertEqual(editor.sender, "alex@northwind.example")
        let pair = [earlier, reply.message]
        XCTAssertEqual(reply.previous(in: mail.messages)?.id, "q1")
        XCTAssertEqual(reply.previous(in: pair), earlier)
        var displayed = reply.message
        displayed.composeVersion = "reader-only"
        displayed.canReplyAll = true
        XCTAssertEqual(reply.previous(in: [earlier, displayed]), earlier)
        displayed.attachmentInfo = nil
        XCTAssertNil(reply.previous(in: [earlier, displayed]))
        XCTAssertNil(reply.previous(in: [earlier]))
        XCTAssertNil(reply.previous(in: [reply.message, earlier]))
        XCTAssertNil(reply.previous(in: [reply.message, reply.message]))
        XCTAssertNil(EditorSession.ReplySource(message: reply.message, newer: 1, earlier: 1).previous(in: pair))
        XCTAssertNil(EditorSession.ReplySource(message: reply.message, newer: 0, earlier: 2).previous(in: pair))
        var copy = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(earlier)) as? [String: Any])
        for (key, value) in [("accountId", "personal"), ("threadId", "another"), ("folder", "drafts")] {
            var changed = copy
            changed[key] = value
            let first = try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: changed))
            XCTAssertNil(reply.previous(in: [first, reply.message]))
        }
        copy["at"] = reply.message.at + 1
        let newer = try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: copy))
        XCTAssertNil(reply.previous(in: [newer, reply.message]))
    }

    func testRefreshingDuringTypingKeepsOnlyTheLastProviderLookup() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        var calls = [String]()
        mail.readProviderPage = { account, _, request in
            XCTAssertEqual(account.id, "extra")
            calls.append(request.query ?? "")
            throw MailFailure(code: "offline")
        }
        mail.accounts.append(searchAccount("extra", .graph))

        // No suspension between keystrokes and refreshes. Each replaces the pending list read.
        mail.search("650")
        mail.reload()
        mail.search("800")
        mail.reload()
        mail.reload()
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        XCTAssertNotEqual(mail.providerSearch, .idle)
        try await ready { mail.providerSearch != .searching }
        XCTAssertEqual(calls, ["800"])
        XCTAssertEqual(mail.providerSearch, .interrupted)
        mail.reload()
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.providerSearch, .interrupted)
        XCTAssertEqual(calls, ["800"])

        mail.search("650")
        mail.reload()
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "personal" }
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertEqual(calls, ["800"])
    }

    func testInterruptedOnlineSearchKeepsLocalResultsUntilThePersonRetriesOrLeaves() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let rows = mail.rows
        let selected = mail.selection
        let accounts = mail.accounts
        XCTAssertEqual(mail.providerSearch, .idle)
        mail.accounts.append(MailAccount(id: "extra", provider: .graph, email: "extra@example.test",
                                         name: "Extra", aliases: [], signature: "", sample: false))
        // Cancel on the same actor before the first suspension. The synthetic
        // email address never reaches credential lookup or a provider.
        mail.remoteSearch()
        XCTAssertEqual(mail.providerSearch, .searching)
        await mail.stopAccountWork()
        XCTAssertEqual(mail.providerSearch, .interrupted)
        XCTAssertTrue(mail.remoteLimited)
        XCTAssertEqual(mail.rows, rows)
        XCTAssertEqual(mail.selection, selected)
        mail.remoteSearch()
        XCTAssertEqual(mail.providerSearch, .searching)
        mail.accounts = accounts
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "personal" }
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertFalse(mail.remoteLimited)
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "personal" })
    }

    private func searchAccount(_ id: String, _ provider: MailProvider) -> MailAccount {
        MailAccount(id: id, provider: provider, email: "\(id)@example.test",
                    name: id, aliases: [], signature: "", sample: false)
    }

    func testAccountShortcutClearsThePreviousQueryAndKeepsTheFolder() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.navigate(.all, account: "work", search: "800")
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        mail.marked = [try XCTUnwrap(mail.selection)]
        mail.chooseAccount("gone")
        mail.chooseAccount("work")
        XCTAssertEqual(mail.query, "800")
        XCTAssertEqual(mail.marked.count, 1)
        mail.sheet = .commands
        mail.chooseAccount("personal")
        XCTAssertEqual(mail.accountId, "work")
        mail.sheet = nil
        mail.chooseAccount("personal")
        XCTAssertEqual(mail.folder, .all)
        XCTAssertEqual(mail.accountId, "personal")
        XCTAssertTrue(mail.query.isEmpty && mail.marked.isEmpty && mail.messages.isEmpty)
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "personal" })
        mail.chooseAccount(nil)
        try await ready { !mail.fetching && Set(mail.rows.map(\.accountId)).count == 2 }
        XCTAssertNil(mail.accountId)
    }

    func testOnlineContinuationAndRetryOnlyReadTheirOwnAccounts() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let original = mail.rows
        let selected = try XCTUnwrap(mail.selection)
        mail.marked = [selected]
        mail.accounts += [searchAccount("done", .gmail), searchAccount("next", .graph),
                          searchAccount("failed", .gmail), searchAccount("local", .imap),
                          searchAccount("pop", .pop3)]
        var calls = [String]()
        mail.remoteSearch { account, _, request in
            calls.append(account.id)
            XCTAssertEqual(request.query, "800")
            XCTAssertEqual(request.accountId, account.id)
            XCTAssertEqual(request.op, "remoteSearch")
            if account.id == "failed" { throw MailFailure(code: "offline") }
            return ProviderResult(more: account.id == "next", changed: 0, incomplete: false)
        }
        try await ready { mail.providerSearch != .searching && !mail.fetching }
        XCTAssertEqual(calls, ["done", "next", "failed"])
        XCTAssertEqual(mail.providerSearch, .interrupted)
        XCTAssertTrue(mail.hasMoreOnline)
        XCTAssertEqual(mail.emptyListTitle, "No matches on this device")
        XCTAssertEqual(mail.onlineControls, [.more, .retry])

        mail.remoteSearch { account, _, _ in
            XCTAssertEqual(mail.onlineControls, [.more, .retry])
            XCTAssertEqual(mail.activeOnlineControl, .retry)
            calls.append(account.id)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { mail.providerSearch != .searching && !mail.fetching }
        XCTAssertEqual(calls, ["done", "next", "failed", "failed"])
        XCTAssertTrue(mail.hasMoreOnline)
        let previousCoverage = mail.incomplete
        mail.incomplete.toggle()
        mail.remoteSearch(more: true) { account, _, request in
            calls.append(account.id)
            XCTAssertEqual(request.query, "800")
            XCTAssertEqual(request.accountId, "next")
            XCTAssertEqual(mail.onlineControls, [.more])
            XCTAssertEqual(mail.activeOnlineControl, .more)
            XCTAssertNil(request.offset)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        mail.remoteSearch(more: true) { _, _, _ in
            XCTFail("Duplicate continuation started")
            throw CancellationError()
        }
        try await ready { mail.providerSearch != .searching && !mail.fetching }
        XCTAssertEqual(calls, ["done", "next", "failed", "failed", "next"])
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertFalse(mail.hasMoreOnline)
        XCTAssertTrue(mail.onlineControls.isEmpty)
        XCTAssertNil(mail.activeOnlineControl)
        XCTAssertEqual(mail.incomplete, previousCoverage)
        XCTAssertEqual(mail.rows, original)
        XCTAssertEqual(mail.selection, selected)
        XCTAssertEqual(mail.marked, [selected])
        XCTAssertEqual(mail.messages.last?.id, "q2")
    }

    func testOnlineLimitsAndPendingHeadersDoNotOfferAnotherPage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.search("missing-284")
        try await ready { !mail.fetching }
        let first = searchAccount("first", .graph)
        let second = searchAccount("second", .gmail)
        mail.accounts += [first, second]
        mail.remoteSearch { account, _, _ in
            let payload = account == first
                ? #"{"more":false,"changed":0,"incomplete":true,"limited":true}"#
                : #"{"more":false,"changed":0,"incomplete":true}"#
            return try JSONDecoder().decode(ProviderResult.self, from: Data(payload.utf8))
        }
        try await ready { mail.providerSearch != .searching && !mail.fetching }
        XCTAssertEqual(mail.providerSearch, .partial)
        XCTAssertTrue(mail.onlineSearchLimited)
        XCTAssertFalse(mail.hasMoreOnline)
        // A pending body keeps the list incomplete until its reader refreshes.
        mail.incomplete = true
        mail.accounts.removeAll { $0 == first }
        XCTAssertFalse(mail.onlineSearchLimited)
        XCTAssertFalse(mail.hasMoreOnline)
        XCTAssertEqual(mail.providerSearch, .partial)
        XCTAssertEqual(mail.emptyListTitle, "No matches on this device")
        mail.reload()
        try await ready { !mail.fetching && !mail.incomplete }
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertEqual(mail.emptyListTitle, "No matches")
    }

    func testOnlinePageFromReplacedAccountCannotFinishTheNewSearch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.search("missing-284")
        try await ready { !mail.fetching }
        let replacement = searchAccount("extra", .graph)
        let index = mail.accounts.count
        mail.accounts.append(searchAccount("extra", .gmail))
        mail.remoteSearch { _, _, _ in
            mail.accounts[index] = replacement
            return ProviderResult(more: true, changed: 1, incomplete: true, limited: true)
        }
        try await ready { mail.providerSearch != .searching }
        XCTAssertEqual(mail.providerSearch, .interrupted)
        XCTAssertFalse(mail.hasMoreOnline)
        XCTAssertFalse(mail.onlineSearchLimited)
        XCTAssertFalse(mail.fetching)
        mail.remoteSearch { account, _, _ in
            XCTAssertEqual(account.provider, .graph)
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { mail.providerSearch != .searching && !mail.fetching }
        mail.incomplete = false
        mail.offline = false
        XCTAssertEqual(mail.emptyListTitle, "No matches")
    }

    func testOrdinaryReaderVisitsDoNotInvalidateFoldedHistory() {
        let history = ReaderHistory()
        let key = MailKey(accountId: "work", threadId: "quote")
        let first = withObservationTracking {
            XCTAssertFalse(history.earlierOpen)
            XCTAssertFalse(history.comparingLatest)
            XCTAssertTrue(history.expanded.isEmpty)
            return history.destination(key, visit: 1, match: nil)
        } onChange: {
            XCTFail("A visit alone should not redraw the folded thread")
        }
        XCTAssertTrue(history.arrive(first))
        let next = history.destination(key, visit: 2, match: nil)
        XCTAssertTrue(history.arrive(next))
        XCTAssertEqual(history.current, next)
        XCTAssertFalse(history.arrive(next))
    }

    func testSummaryLinksOnlyScrollToVisibleSourcesOnTheCurrentVisit() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.showsSplitReader = true
        mail.search("650")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let history = ReaderHistory()
        let key = try XCTUnwrap(mail.selection)
        let page = history.destination(key, visit: mail.selectionVersion, match: nil)
        XCTAssertTrue(history.arrive(page))
        let summary = MailProposal(warnings: nil, text: "Quote", message: nil, sourceIds: ["q1", "q2", "unknown"],
                                   revision: 1, proposalId: nil, expiresAt: nil)
        mail.summary = summary
        var scrolled = [String]()
        func jump(_ id: String) -> Task<Void, Never>? {
            history.showSource(id, of: summary, for: page, in: mail) { scrolled.append(id) }
        }
        XCTAssertNil(jump("unknown"))
        XCTAssertNil(mail.sourceID)
        let earlier = try XCTUnwrap(jump("q1"))
        XCTAssertTrue(history.earlierOpen)
        XCTAssertTrue(history.expanded.contains("q1"))
        await earlier.value
        XCTAssertEqual(scrolled, ["q1"])
        let first = try XCTUnwrap(jump("q1"))
        let last = try XCTUnwrap(jump("q2"))
        await first.value
        await last.value
        XCTAssertEqual(scrolled, ["q1", "q2"])
        XCTAssertEqual(mail.sourceID, "q2")

        let folding = try XCTUnwrap(jump("q1"))
        history.expanded.remove("q1")
        await folding.value
        let dismissing = try XCTUnwrap(jump("q2"))
        mail.summary = nil
        await dismissing.value
        XCTAssertNil(mail.sourceID)
        XCTAssertNil(jump("q2"))
        mail.summary = summary
        let disappearing = try XCTUnwrap(jump("q2"))
        history.cancelScroll(for: page)
        await disappearing.value
        let hidden = try XCTUnwrap(jump("q2"))
        mail.showsSplitReader = false
        await hidden.value
        XCTAssertNil(jump("q1"))
        mail.showsSplitReader = true
        let leaving = try XCTUnwrap(jump("q1"))
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        await leaving.value
        XCTAssertEqual(key, mail.selection)
        XCTAssertNotEqual(mail.selectionVersion, page.visit)
        mail.summary = summary
        XCTAssertNil(jump("q1"))
        XCTAssertEqual(scrolled, ["q1", "q2"])
    }

    func testScrollRequestsCannotTargetAnOldMailboxOrTakeFocusFromAReply() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.showsSplitReader = true
        let history = ReaderHistory()
        let key = try XCTUnwrap(mail.selection)
        let other = MailKey(accountId: key.accountId + "-other", threadId: key.threadId)
        let wrong = history.destination(other, visit: mail.selectionVersion, match: nil)
        _ = history.arrive(wrong)
        XCTAssertNil(history.afterLayout(wrong, in: mail) { XCTFail("Another account") })
        let page = history.destination(key, visit: mail.selectionVersion, match: nil)
        _ = history.arrive(page)
        var count = 0
        mail.showsSplitReader = false
        let next = try XCTUnwrap(history.afterLayout(page, in: mail, initial: true) { count += 1 })
        mail.showsSplitReader = true
        history.cancelScroll(for: wrong)
        await next.value
        XCTAssertEqual(count, 1)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertNil(history.afterLayout(page, in: mail) { XCTFail("Reply open") })
        let initial = try XCTUnwrap(history.afterLayout(page, in: mail, initial: true) { count += 1 })
        await initial.value
        XCTAssertEqual(count, 2)
        XCTAssertTrue(mail.editor === editor)
    }

    func testSplitReaderFollowsHitsBetweenSearchesWithoutReopeningACollapsedMessage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.showsSplitReader = true
        let history = ReaderHistory()
        @MainActor func destination() throws -> ReaderHistory.Arrival {
            let row = try XCTUnwrap(mail.selectedRow)
            let match = row.searchMatch?.earlierMessage(in: mail.messages, for: row.id)
            return history.destination(row.id, visit: mail.selectionVersion, match: match)
        }

        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let first = try destination()
        XCTAssertTrue(history.arrive(first))
        XCTAssertEqual(history.expanded, ["q1"])
        XCTAssertTrue(history.compare(first, latest: true))
        XCTAssertTrue(history.comparingLatest)
        history.expanded.remove("q1")
        XCTAssertFalse(history.arrive(try destination()))
        XCTAssertTrue(history.expanded.isEmpty)

        mail.search("650")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let correction = try destination()
        XCTAssertEqual(correction.key, first.key)
        XCTAssertNotEqual(correction.visit, first.visit)
        XCTAssertTrue(history.arrive(correction))
        XCTAssertFalse(history.comparingLatest)
        XCTAssertFalse(history.compare(first, latest: false))
        XCTAssertFalse(history.compare(correction, latest: true))
        XCTAssertFalse(history.earlierOpen)
        XCTAssertTrue(history.expanded.isEmpty)

        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        let returned = try destination()
        XCTAssertNotEqual(ReaderHistory.Position(arrival: first, message: "q1"),
                          ReaderHistory.Position(arrival: returned, message: "q1"))
        XCTAssertTrue(history.arrive(returned))
        XCTAssertEqual(history.expanded, ["q1"])
        XCTAssertFalse(history.compare(first, latest: true))
        XCTAssertTrue(history.compare(returned, latest: true))
        history.expanded.removeAll()
        history.earlierOpen = false
        XCTAssertTrue(history.compare(returned, latest: false))
        XCTAssertTrue(history.earlierOpen)
        XCTAssertFalse(history.comparingLatest)
        XCTAssertEqual(history.expanded, ["q1"])
        // Another matching message can be indexed during the same visit.
        let moved = history.destination(returned.key, visit: returned.visit, match: "q0")
        XCTAssertTrue(history.arrive(moved))
        XCTAssertEqual(history.expanded, ["q0"])
    }

    func testSearchHighlightsDoNotSplitASurrogateOrTrustInvalidLengths() {
        func ranges(_ hits: [SearchMatch.Hit]) -> [NSRange] {
            SearchMatch(messageId: "q1", at: 1, folder: "inbox", earlier: true, field: .body,
                        text: "🌼 800", highlights: hits).ranges
        }
        XCTAssertEqual(ranges([.init(start: 3, length: 3)]), [NSRange(location: 3, length: 3)])
        XCTAssertTrue(ranges([.init(start: 1, length: 1)]).isEmpty)
        XCTAssertTrue(ranges([.init(start: 0, length: 2), .init(start: 0, length: 3)]).isEmpty)
        XCTAssertTrue(ranges([.init(start: -1, length: 2)]).isEmpty)
        XCTAssertTrue(ranges([.init(start: 3, length: Int.max)]).isEmpty)
        XCTAssertTrue(ranges([.init(start: Int.max, length: 3)]).isEmpty)
    }

    func testSearchSelectionAndRecoverableDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        XCTAssertEqual(mail.rows.prefix(3).map(\.threadId), ["quote", "weekend", "launch"])
        XCTAssertEqual(mail.rows.count, 24)
        let quote = try XCTUnwrap(mail.selectedRow)
        XCTAssertFalse(mail.readerPresented)
        XCTAssertEqual(MailMessage.textForSharing(in: mail.messages, key: quote.id), mail.messages.last?.body)
        XCTAssertNil(MailMessage.textForSharing(in: mail.messages, key: mail.rows[1].id))
        XCTAssertNil(MailMessage.textForSharing(in: mail.messages, key: .init(accountId: "personal", threadId: quote.threadId)))
        mail.readSelection()
        XCTAssertTrue(mail.readerPresented)
        mail.step(1)
        try await ready { mail.messages.last?.threadId == "weekend" }
        XCTAssertEqual(mail.currentAccount?.id, "personal")
        mail.perform(.archive, label: "Archived")
        try await ready { !mail.fetching && mail.rows.count == 23 }
        XCTAssertFalse(mail.readerPresented)
        XCTAssertEqual(mail.selectedRow?.threadId, "launch")
        mail.undoLast()
        try await ready { !mail.fetching && mail.rows.count == 24 }
        XCTAssertEqual(mail.selectedRow?.threadId, "weekend")
        mail.search("not a match")
        mail.search("filing renewal")
        try await ready { !mail.fetching && mail.rows.count == 1 }
        XCTAssertEqual(mail.selectedRow?.threadId, "renewal")
        mail.readSelection()
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertFalse(mail.readerPresented)
        XCTAssertEqual(mail.query, "filing renewal")
        mail.marked.insert(try XCTUnwrap(mail.selection))
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertEqual(mail.query, "filing renewal")
        XCTAssertTrue(mail.escapeInbox())
        XCTAssertTrue(mail.query.isEmpty)
        XCTAssertFalse(mail.escapeInbox())
        try await ready { !mail.fetching && mail.rows.count == 24 }
        XCTAssertEqual(mail.selectedRow?.threadId, "weekend")
        mail.search("ceramics")
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertEqual(mail.selectedRow?.id, quote.id)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertEqual(editor.sender, "alex@northwind.example")
        XCTAssertEqual(editor.draft.to, "maya@paper.example")
        editor.draft.body = "Did you include the delivery cost?"
        editor.draft.revision += 1
        try await editor.flush()
        await mail.engine?.shutdown()
        let reopened = try await MailEngine.open(directory: directory, key: secret)
        let recovered: ComposeDraft = try await reopened.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(recovered, editor.draft)
        await reopened.shutdown()
    }

    func testForwardTitleFollowsTheActionAndNeverInfersIntentFromTheMessage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.forward)
        try await ready { !mail.working }
        let forward = try XCTUnwrap(mail.editor)
        XCTAssertTrue(forward.isForward)
        XCTAssertNil(forward.replyThread)
        XCTAssertEqual(forward.account.id, "work")
        let restored = EditorSession(engine: engine, draft: forward.draft, account: forward.account,
                                     sender: forward.sender, existing: true)
        XCTAssertFalse(restored.isForward)
        await engine.shutdown()
    }

    func testReplyReturnsToASavedDraftAndAsksBeforeResumingChangedRecipients() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        try await ready { !mail.working }
        let original = try XCTUnwrap(mail.editor)
        let originalSource = try await original.original()
        XCTAssertEqual(originalSource.newer, 0)
        XCTAssertEqual(originalSource.earlier, 1)
        XCTAssertEqual(originalSource.message.accountId, "work")
        XCTAssertEqual(originalSource.message.threadId, "quote")
        XCTAssertTrue(originalSource.message.body.contains("650"))
        let info = try XCTUnwrap(originalSource.message.file(at: 0))
        XCTAssertEqual(info, mail.messages.last?.file(at: 0))
        XCTAssertEqual(originalSource.message.attachments.first?.data, "")
        let file: ComposeAttachment = try await engine.call(originalSource.message.attachmentRequest(at: 0))
        let bytes = try XCTUnwrap(Data(base64Encoded: file.data))
        XCTAssertEqual(Int64(bytes.count), info.bytes)
        XCTAssertTrue(String(decoding: bytes, as: UTF8.self).contains("USD 650"))
        XCTAssertTrue(original.draft.attachments.isEmpty)
        original.draft.body = "Does that include delivery?"
        original.draft.revision += 1
        original.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }

        mail.compose(.reply)
        try await ready { !mail.working }
        let resumed = try XCTUnwrap(mail.editor)
        XCTAssertEqual(resumed.draft, original.draft)
        XCTAssertEqual(resumed.sender, "alex@northwind.example")
        XCTAssertNil(resumed.prepared)
        let savedSource = try await resumed.original()
        XCTAssertEqual(originalSource.message.id, savedSource.message.id)
        XCTAssertEqual(resumed.draft, original.draft)
        resumed.draft.bcc = "proof@print.example"
        resumed.draft.revision += 1
        resumed.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }

        mail.compose(.reply)
        try await ready { !mail.working }
        XCTAssertNil(mail.editor)
        let choice = try XCTUnwrap(mail.replyReview)
        mail.resolveReply(choice, continueDraft: true)
        try await ready { !mail.working }
        let accepted = try XCTUnwrap(mail.editor)
        XCTAssertEqual(accepted.draft, resumed.draft)
        accepted.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }

        mail.compose(.reply)
        try await ready { !mail.working }
        mail.resolveReply(try XCTUnwrap(mail.replyReview), continueDraft: false)
        try await ready { !mail.working }
        let fresh = try XCTUnwrap(mail.editor)
        XCTAssertNotEqual(fresh.id, accepted.id)
        XCTAssertEqual(fresh.draft.bcc, "")
        XCTAssertEqual(fresh.draft.revision, 0)
        let kept: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: accepted.id))
        XCTAssertEqual(kept, accepted.draft)
        await engine.shutdown()
    }

    func testOpenThreadDraftNeverStartsAReplyOrChoosesBetweenDrafts() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        XCTAssertFalse(mail.canOpenThreadDraft(key))
        let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
        mail.rows[index].hasDraft = true // Simulate a marker that outlived the draft.
        mail.openThreadDraft(key)
        try await ready { !mail.working }
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.replyReview)
        XCTAssertNil(mail.threadDraftReview)
        XCTAssertNil(mail.failure)
        let stale = try XCTUnwrap(mail.threadDraftIssue)
        XCTAssertFalse(mail.canOpenThreadDraft(key))
        mail.resolveThreadDraft(stale, in: .outbox)
        XCTAssertEqual(mail.sheet, .outbox)
        XCTAssertEqual(mail.replyListAccount, key.accountId)
        XCTAssertNil(mail.accountId)
        mail.sheet = nil

        for text in ["First version", "Second version"] {
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: key.accountId,
                threadId: key.threadId, mode: .reply), lane: .write)
            draft.revision += 1
            draft.body = text
            if text == "Second version" {
                draft.cc = "proof@paper.example"
                draft.bcc = "studio@northwind.example"
            }
            try await engine.perform(.init(op: "save", draft: draft))
        }
        // A draft in another conversation never belongs in this list.
        var other: ComposeDraft = try await engine.call(.init(op: "compose", accountId: key.accountId, mode: .new), lane: .write)
        other.revision += 1
        other.body = "Elsewhere"
        try await engine.perform(.init(op: "save", draft: other))
        mail.openThreadDraft(key)
        try await ready { mail.threadDrafts?.rows.allSatisfy { $0.preview != nil } == true && !mail.working }
        XCTAssertEqual(mail.sheet, .threadDrafts)
        XCTAssertNil(mail.replyListAccount)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.failure)
        let list = try XCTUnwrap(mail.threadDrafts)
        XCTAssertEqual(Set(list.rows.compactMap(\.preview)), ["First version", "Second version"])
        XCTAssertTrue(list.hasChoice)
        XCTAssertFalse(list.more)
        let copied = try XCTUnwrap(list.rows.first { $0.preview == "Second version" })
        XCTAssertEqual(copied.ccPreview, "proof@paper.example")
        XCTAssertEqual(copied.bccPreview, "studio@northwind.example")

        mail.draftListVisibility(active: false)
        XCTAssertTrue(mail.threadDrafts?.rows.allSatisfy {
            $0.preview == nil && $0.ccPreview == nil && $0.bccPreview == nil
        } == true)
        mail.draftListVisibility(active: true)
        try await ready { mail.threadDrafts?.rows.allSatisfy { $0.preview != nil } == true }

        let first = try XCTUnwrap(list.rows.first { $0.preview == "First version" })
        mail.chooseThreadDraft(first)
        try await ready { !mail.working }
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.threadDrafts)
        XCTAssertNil(mail.editor)
        mail.sheetDismissed()
        XCTAssertEqual(mail.editor?.draft.id, first.id)
        XCTAssertEqual(mail.editor?.draft.body, "First version")
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        await engine.shutdown()
    }

    func testThreadDraftListPagesAndOpensOnlyTheVisibleChoice() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
        mail.rows[index].hasDraft = true
        func row(_ id: String, preview: String? = nil, account: String? = nil) -> MailDraftRow {
            MailDraftRow(id: id, accountId: account ?? key.accountId, subject: "Quote", to: "maya@paper.example",
                         revision: 2, updated: 123, hasAttachments: false, hasCc: false, hasBcc: false, preview: preview)
        }
        func start(_ row: MailDraftRow, bcc: String = "", changed: Bool = false) -> MailReplyStart {
            MailReplyStart(draft: ComposeDraft(id: row.id, accountId: row.accountId, threadId: key.threadId, to: row.to,
                                               bcc: bcc, revision: row.revision),
                           resumed: true, recipientsChanged: changed, otherReply: nil)
        }
        func show() async throws {
            mail.openThreadDraft(key, readPage: { _, request in
                XCTAssertEqual(request.op, "threadDraftRows")
                XCTAssertEqual(request.offset ?? 0, 0)
                return request.includePreview == true
                    ? DraftPage(rows: [row("a", preview: "A"), row("b", preview: "B")], more: true)
                    : DraftPage(rows: [row("a"), row("b")], more: true)
            }, readDraft: { _, _ in XCTFail("Chose a draft for the user"); return start(row("a")) })
            try await ready { mail.threadDrafts?.rows.first?.preview == "A" && mail.threadDrafts?.loading == false }
        }

        try await show()
        await mail.loadThreadDrafts(next: true, readPage: { _, request in
            XCTAssertEqual(request.accountId, key.accountId)
            XCTAssertEqual(request.threadId, key.threadId)
            XCTAssertEqual(request.offset, 2)
            XCTAssertEqual(request.includePreview, true)
            return DraftPage(rows: [row("b", preview: "B"), row("c", preview: "C")], more: false)
        })
        XCTAssertEqual(mail.threadDrafts?.rows.map(\.id), ["a", "b", "c"])
        XCTAssertEqual(mail.threadDrafts?.more, false)
        await mail.loadThreadDrafts(readPage: { _, _ in DraftPage(rows: [row("x", account: "personal")], more: false) })
        XCTAssertEqual(mail.threadDrafts?.rows.map(\.id), ["a", "b", "c"])
        XCTAssertNotNil(mail.failure)
        mail.failure = nil

        // Only a listed row opens, and a choice allows the others to exist.
        mail.chooseThreadDraft(row("d"), readDraft: { _, _ in XCTFail("Opened an unlisted draft"); return start(row("d")) })
        XCTAssertFalse(mail.working)
        mail.chooseThreadDraft(row("b"), readDraft: { _, request in
            XCTAssertEqual(request.requireSingle, false)
            XCTAssertEqual(request.draftId, "b")
            return start(row("b"), changed: true)
        })
        try await ready { !mail.working }
        XCTAssertEqual(mail.sheet, .threadDrafts)
        XCTAssertEqual(mail.threadDraftReview?.draft.id, "b")
        mail.returnToThreadDrafts()
        XCTAssertNil(mail.threadDraftReview)
        XCTAssertEqual(mail.threadDrafts?.rows.count, 3)

        // Closing the sheet drops a response that was already on its way.
        mail.chooseThreadDraft(row("c"), readDraft: { _, _ in
            mail.sheet = nil
            return start(row("c"))
        })
        try await ready { !mail.working }
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.threadDrafts)
        XCTAssertNil(mail.failure)

        // A list never outlives its conversation or mailbox.
        for leave: @MainActor () -> Void in [{ mail.selection = nil }, { mail.accountId = "personal" }] {
            try await show()
            leave()
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.threadDrafts)
            mail.accountId = nil
            mail.selection = key
        }

        // Resizing the window keeps the choice on screen.
        try await show()
        mail.showsSplitReader.toggle()
        XCTAssertEqual(mail.sheet, .threadDrafts)
        XCTAssertNotNil(mail.threadDrafts)
        await engine.shutdown()
    }

    func testThreadDraftIgnoresDepartedVisitsAndMismatchedResponses() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
        mail.rows[index].hasDraft = true
        mail.readSelection()
        let row = MailDraftRow(id: "saved", accountId: key.accountId, subject: "Quote", to: "maya@paper.example",
                               revision: 2, updated: 123, hasAttachments: false, hasCc: false, hasBcc: false)
        let page = DraftPage(rows: [row], more: false)
        let draft = ComposeDraft(id: row.id, accountId: row.accountId, threadId: key.threadId, to: row.to, revision: 2)
        func start(_ draft: ComposeDraft, resumed: Bool = true, other: OtherReply? = nil) -> MailReplyStart {
            MailReplyStart(draft: draft, resumed: resumed, recipientsChanged: false, otherReply: other)
        }
        XCTAssertTrue(mail.canOpenThreadDraft(key))
        mail.openThreadDraft(key, readPage: { _, request in
            XCTAssertEqual(request.op, "threadDraftRows")
            XCTAssertEqual(request.accountId, key.accountId)
            XCTAssertEqual(request.threadId, key.threadId)
            XCTAssertEqual(request.includePreview, false)
            mail.selection = nil
            mail.selection = key
            return page
        }, readDraft: { _, _ in XCTFail("Opened after leaving the thread"); return start(draft) })
        try await ready { !mail.working }
        XCTAssertNil(mail.failure)
        let changes: [@MainActor () throws -> Void] = [
            {
                mail.sheet = .commands
                mail.sheet = nil
                throw MailFailure(code: "conflict")
            },
            {
                mail.accountId = "personal"
                mail.accountId = nil
            },
            {
                mail.readerPresented = false
                mail.readSelection()
            },
            {
                mail.editor = EditorSession(engine: engine, draft: draft, account: try XCTUnwrap(mail.currentAccount),
                                            sender: "alex@northwind.example", existing: true)
                mail.editor = nil
            }
        ]
        for change in changes {
            XCTAssertTrue(mail.canOpenThreadDraft(key))
            mail.openThreadDraft(key, readPage: { _, _ in page }, readDraft: { _, request in
                XCTAssertEqual(request.op, "openThreadDraft")
                XCTAssertEqual(request.accountId, key.accountId)
                XCTAssertEqual(request.threadId, key.threadId)
                XCTAssertEqual(request.draftId, row.id)
                XCTAssertEqual(request.expectedRevision, row.revision)
                XCTAssertEqual(request.requireSingle, true)
                try change()
                return start(draft)
            })
            try await ready { !mail.working }
            XCTAssertNil(mail.failure)
            XCTAssertNil(mail.editor)
            XCTAssertNil(mail.threadDraftReview)
        }
        mail.openThreadDraft(key, readPage: { _, _ in
            let other = MailDraftRow(id: row.id, accountId: "personal", subject: row.subject, to: row.to,
                                     revision: 2, updated: 123, hasAttachments: false, hasCc: false, hasBcc: false)
            return DraftPage(rows: [other], more: false)
        }, readDraft: { _, _ in XCTFail("Requested a draft from a different account"); return start(draft) })
        try await ready { !mail.working }
        XCTAssertNotNil(mail.threadDraftIssue)
        XCTAssertNil(mail.editor)
        mail.threadDraftIssue = nil
        for wrong in [
            start(ComposeDraft(id: "other", accountId: row.accountId, threadId: key.threadId, revision: 2)),
            start(ComposeDraft(id: row.id, accountId: "personal", threadId: key.threadId, revision: 2)),
            start(ComposeDraft(id: row.id, accountId: row.accountId, threadId: "other", revision: 2)),
            start(ComposeDraft(id: row.id, accountId: row.accountId, threadId: key.threadId, revision: 3)),
            start(draft, resumed: false),
            start(draft, other: .outbox)
        ] {
            mail.openThreadDraft(key, readPage: { _, _ in page }, readDraft: { _, _ in wrong })
            try await ready { !mail.working }
            XCTAssertNotNil(mail.threadDraftIssue)
            XCTAssertNil(mail.failure)
            XCTAssertNil(mail.editor)
            XCTAssertNil(mail.threadDraftReview)
            mail.threadDraftIssue = nil
        }
        mail.openThreadDraft(key, readPage: { _, _ in page }, readDraft: { _, _ in
            mail.drafts = [MailDraftRow(id: row.id, accountId: row.accountId, subject: row.subject, to: row.to,
                                        revision: 3, updated: 124, hasAttachments: false, hasCc: false, hasBcc: false)]
            return start(draft)
        })
        try await ready { !mail.working }
        XCTAssertNotNil(mail.threadDraftIssue)
        XCTAssertNil(mail.editor)
        await engine.shutdown()
    }

    func testThreadDraftRechecksTheReviewedEnvelopeBeforeOpening() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        mail.compose(.reply)
        try await ready { !mail.working }
        let original = try XCTUnwrap(mail.editor)
        original.draft.bcc = "proof@print.example"
        original.draft.body = "Friday works."
        original.draft.revision += 1
        original.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && mail.selectedRow?.hasDraft == true }

        mail.openThreadDraft(key)
        try await ready { !mail.working }
        XCTAssertNil(mail.editor)
        XCTAssertEqual(mail.sheet, .threadDrafts)
        XCTAssertEqual(mail.threadDrafts?.hasChoice, false)
        let review = try XCTUnwrap(mail.threadDraftReview)
        XCTAssertEqual(review.draft, original.draft)
        XCTAssertEqual(review.context?.preview, "Friday works.")
        XCTAssertEqual(review.context?.sender, original.sender)
        XCTAssertEqual(review.context?.parentVerified, true)
        var updated = original.draft
        updated.revision += 1
        updated.bcc = "another@print.example"
        try await engine.perform(.init(op: "save", draft: updated, expectedRevision: original.draft.revision))
        mail.continueThreadDraft(review)
        // The outdated recipients leave the screen and the saved copy takes their place.
        try await ready { !mail.working && mail.threadDrafts?.rows.first?.revision == updated.revision }
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.threadDraftReview)
        XCTAssertNil(mail.failure)
        XCTAssertNotNil(mail.threadDraftIssue)
        XCTAssertEqual(mail.sheet, .threadDrafts)
        mail.threadDraftIssue = nil

        mail.sheet = nil
        mail.continueThreadDraft(review)
        XCTAssertFalse(mail.working)
        mail.openThreadDraft(key)
        try await ready { !mail.working }
        let latest = try XCTUnwrap(mail.threadDraftReview)
        XCTAssertEqual(latest.draft, updated)
        mail.continueThreadDraft(latest)
        try await ready { !mail.working }
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.editor)
        mail.sheetDismissed()
        XCTAssertEqual(mail.editor?.draft, updated)
        XCTAssertEqual(mail.editor?.sender, original.sender)
        XCTAssertNil(mail.accountId)
        XCTAssertNil(mail.failure)
        await engine.shutdown()
    }

    func testThreadDraftRefusesAnIdentityChangeDuringRecipientReview() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        mail.compose(.reply)
        try await ready { !mail.working }
        let original = try XCTUnwrap(mail.editor)
        original.draft.cc = "proof@paper.example"
        original.draft.body = "Can you hold the quote?"
        original.draft.revision += 1
        original.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && mail.selectedRow?.hasDraft == true }
        mail.openThreadDraft(key)
        try await ready { !mail.working }
        let review = try XCTUnwrap(mail.threadDraftReview)
        let context = try XCTUnwrap(review.context)
        mail.continueThreadDraft(review, readDraft: { _, _ in
            MailReplyStart(draft: review.draft, resumed: true, recipientsChanged: review.recipientsChanged,
                           otherReply: nil, replyContext: SavedReplyContext(sender: "another@northwind.example",
                               parentVerified: context.parentVerified, preview: context.preview))
        })
        try await ready { !mail.working }
        XCTAssertNotNil(mail.threadDraftIssue)
        XCTAssertNil(mail.threadDraftReview)
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.pendingEditor)
        mail.sheet = nil
        await engine.shutdown()
    }

    func testThreadDraftConflictLeavesTheSheetForDraftsInItsMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        for text in ["First version", "Second version"] {
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: key.accountId,
                threadId: key.threadId, mode: .reply), lane: .write)
            draft.revision += 1
            draft.body = text
            try await engine.perform(.init(op: "save", draft: draft))
        }
        let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == key })
        mail.rows[index].hasDraft = true
        mail.openThreadDraft(key)
        try await ready { mail.threadDrafts?.rows.count == 2 && mail.threadDrafts?.loading == false && !mail.working }
        let row = try XCTUnwrap(mail.threadDrafts?.rows.first)
        try await engine.perform(.init(op: "discard", accountId: row.accountId, draftId: row.id, expectedRevision: row.revision))
        mail.chooseThreadDraft(row)
        try await ready { !mail.working && mail.threadDrafts?.rows.count == 1 }
        XCTAssertNil(mail.editor)
        mail.resolveThreadDraft(try XCTUnwrap(mail.threadDraftIssue), in: .drafts)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.threadDrafts)
        mail.sheetDismissed()
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertEqual(mail.replyListAccount, key.accountId)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        await engine.shutdown()
    }

    func testOnlyEditableRepliesAreMarkedDraftInTheInbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        func marked(_ expected: [MailKey]) async throws {
            let page: MailPage = try await engine.call(.init(op: "list", view: .inbox))
            XCTAssertEqual(page.rows.filter { $0.hasDraft == true }.map(\.id), expected)
        }
        let key = try XCTUnwrap(mail.selection)
        mail.compose(.reply)
        try await ready { !mail.working }
        let editor = try XCTUnwrap(mail.editor)
        try await marked([])
        editor.draft.body = "Is there a minimum print run?"
        editor.draft.revision += 1
        try await editor.flush()
        try await marked([key])
        let queued: MailQueue = try await engine.call(.init(op: "queue", draft: editor.draft, sender: editor.sender), lane: .write)
        try await marked([])
        let restored: ComposeDraft = try await engine.call(queued.cancellation, lane: .write)
        try await marked([key])
        try await engine.perform(.init(op: "discard", accountId: restored.accountId, draftId: restored.id,
                                       expectedRevision: restored.revision), lane: .write)
        try await marked([])
        await engine.shutdown()
    }

    func testReaderCancelOnlyTargetsOneCurrentReplyAndLeavesNavigationAlone() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = MailKey(accountId: "work", threadId: "quote")
        mail.open(key)
        try await ready { mail.messages.last?.threadId == key.threadId && !mail.working && !mail.fetching }
        var draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: key.accountId, threadId: key.threadId, mode: .reply), lane: .write)
        draft.body = "Please quote both sizes"
        draft.revision += 1
        let queued: MailQueue = try await engine.call(.init(op: "queue", draft: draft), lane: .write)
        try await mail.loadSideLists()
        XCTAssertEqual(mail.pendingReplies(to: key), [queued])
        let other = MailQueue(draftId: "other", accountId: key.accountId, subject: queued.subject,
                              state: "queued", ticket: "other-ticket", due: queued.due, threadId: key.threadId)
        let otherMailbox = MailKey(accountId: "personal", threadId: key.threadId)

        func mustIgnore(_ thread: MailKey) async throws {
            try await mail.restore(queued, from: thread) { _, _ in
                XCTFail("A stale or ambiguous control must not submit a cancellation")
                throw CancellationError()
            }
        }
        try await mustIgnore(otherMailbox)
        mail.outbox = [queued, other]
        try await mustIgnore(key)
        mail.outbox = [other]
        try await mustIgnore(key)
        mail.outbox = [queued]
        try await mail.restore(queued, from: key) { store, request in
            let restored: ComposeDraft = try await store.call(request, lane: .write)
            mail.navigate(.inbox, account: otherMailbox.accountId)
            return restored
        }
        try await ready { !mail.working && !mail.fetching }
        XCTAssertEqual(mail.accountId, otherMailbox.accountId)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.editor)
        XCTAssertNil(mail.sheet)
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: key.accountId, draftId: draft.id))
        XCTAssertEqual(saved.body, draft.body)
        XCTAssertTrue(mail.pendingReplies(to: key).isEmpty)
        await engine.shutdown()
    }

    func testSlowCancelSendKeepsDraftWithoutReplacingNewComposeInAnotherMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let personal = try XCTUnwrap(mail.accounts.first { $0.id == "personal" })
        var draft: ComposeDraft = try await engine.call(
            .init(op: "compose", accountId: "work", threadId: "quote", mode: .reply), lane: .write)
        draft.body = "Is delivery included?"
        draft.revision += 1
        let queued: MailQueue = try await engine.call(.init(op: "queue", draft: draft), lane: .write)
        mail.sheet = .outbox
        try await mail.loadSideLists()

        try await mail.restore(queued) { store, request in
            let restored: ComposeDraft = try await store.call(request, lane: .write)
            // Hold the cancellation response until the new sender picker is on screen.
            mail.sheet = nil
            mail.sheetDismissed()
            mail.navigate(.inbox, account: personal.id)
            mail.chooseAddress(.new)
            try await ready { !mail.working && !mail.fetching }
            XCTAssertEqual(mail.sheet, .chooseFrom)
            return restored
        }
        XCTAssertEqual(mail.sheet, .chooseFrom)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.editor)
        mail.compose(.new, from: personal, address: personal.email)
        try await ready { !mail.working }
        mail.sheetDismissed()
        XCTAssertEqual(mail.editor?.draft.accountId, personal.id)
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: draft.id))
        XCTAssertEqual(saved.body, draft.body)
        let remaining: [MailQueue] = try await engine.call(.init(op: "outbox", accountId: "work"))
        XCTAssertTrue(remaining.isEmpty)
        await engine.shutdown()
    }

    func testUndoCannotCancelAReplacementAndAMissingRowIsNotProofOfDelivery() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        editor.draft.body = "Is delivery included?"
        editor.draft.revision += 1
        try await editor.queue(editor.draft)
        let queued: [MailQueue] = try await engine.call(.init(op: "outbox"))
        let first = try XCTUnwrap(queued.first)
        XCTAssertFalse(first.ticket.isEmpty)
        await editor.reconcile([])
        XCTAssertFalse(editor.submitted)
        XCTAssertNil(editor.deliveryNotice)
        let back: ComposeDraft = try await engine.call(first.cancellation, lane: .write)
        let replacement: MailQueue = try await engine.call(.init(op: "queue", draft: back, sender: editor.sender), lane: .write)
        XCTAssertNotEqual(first.ticket, replacement.ticket)
        do {
            try await editor.cancel()
            XCTFail("Canceled the replacement")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        await editor.reconcile([replacement])
        XCTAssertFalse(editor.submitted)
        XCTAssertNotNil(editor.deliveryNotice)
        let remaining: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertEqual(remaining.map(\.ticket), [replacement.ticket])
        await engine.shutdown()
    }

    func testQueuedDiscardCannotDisableEditingAfterUndo() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        editor.draft.body = "Do you ship on Fridays?"
        editor.draft.revision += 1
        try await editor.queue(editor.draft)
        editor.finish(discard: true, in: mail)
        XCTAssertFalse(editor.needsRecovery)
        XCTAssertNotNil(editor.failure)
        XCTAssertTrue(editor.inOutbox)
        try await editor.cancel()
        editor.draft.body = "Do you also ship on Saturdays?"
        editor.draft.revision += 1
        try await editor.flush()
        let current: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: editor.id))
        XCTAssertEqual(current, editor.draft)
        XCTAssertEqual(editor.status.save, .saved)
        await engine.shutdown()
    }

    func testCleanDraftChangedElsewhereCannotBeSentOrDiscardedAsSaved() async throws {
        for discard in [true, false] {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: directory) }
            let mail = try await sample(directory)
            let engine = try XCTUnwrap(mail.engine)
            mail.compose(.reply)
            try await ready { mail.editor != nil }
            let editor = try XCTUnwrap(mail.editor)
            editor.draft.body = "Local"
            editor.draft.revision = 1
            try await editor.flush()
            var other = editor.draft
            other.body = "Other window"
            other.revision = 2
            try await engine.perform(.init(op: "save", draft: other, expectedRevision: 1))
            if discard {
                editor.finish(discard: true, in: mail)
                try await ready { !editor.busy }
            } else {
                do {
                    try await editor.queue(editor.draft)
                    XCTFail("Sent an outdated draft")
                } catch let failure as MailFailure {
                    XCTAssertEqual(failure.code, "conflict")
                }
            }
            XCTAssertTrue(editor.needsRecovery)
            XCTAssertNotNil(editor.failure)
            editor.failure = nil
            editor.draft.body = "Local and still typing"
            editor.draft.revision += 1
            editor.autosave(editor.draft)
            if case .failed = editor.status.save {} else { XCTFail("Show that edits still need saving") }
            editor.resolveConflict(keepCopy: true, in: mail)
            try await ready { !editor.busy }
            let copies: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
            XCTAssertEqual(copies.map(\.body).sorted(), ["Local and still typing", "Other window"])
            let queue: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertTrue(queue.isEmpty)
            await engine.shutdown()
        }
    }

    func testEscapeCannotCloseTheReaderWhileTheSenderPickerHandsOffAReply() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let account = try XCTUnwrap(mail.currentAccount)
        let original = try XCTUnwrap(mail.selection)
        mail.readSelection()

        // Hold the picker dismissal callback until the key has reached the window.
        let suite = "reply-handoff-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                                     styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                                     backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: DesktopMail().environment(mail).defaultAppStorage(settings))
        window.orderForLayout()
        defer { window.close() }
        try await ready { mail.drawsReader && !mail.messages.isEmpty }
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let escape = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: "\u{1B}", charactersIgnoringModifiers: "\u{1B}",
            isARepeat: false, keyCode: 53))
        try await Task.sleep(for: .milliseconds(120))
        XCTAssertTrue(window.performKeyEquivalent(with: escape))
        XCTAssertFalse(mail.readerPresented)
        mail.readSelection()
        mail.pendingMode = .reply
        mail.sheet = .chooseFrom
        mail.compose(.reply, from: account, address: account.email)
        try await ready { !mail.working }
        let pending = try XCTUnwrap(mail.pendingEditor)
        XCTAssertNil(mail.sheet)
        try await Task.sleep(for: .milliseconds(120))
        if let event = monitor.handle(escape, firstResponder: window.firstResponder) {
            _ = window.performKeyEquivalent(with: event)
        }
        XCTAssertTrue(mail.readerPresented)
        XCTAssertEqual(mail.selection, original)
        mail.sheetDismissed()
        XCTAssertTrue(mail.editor === pending.session)
        await mail.engine?.shutdown()
    }

    func testPendingReplyCannotSurviveLeavingAndReturningDuringDismissal() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let account = try XCTUnwrap(mail.currentAccount)
        let original = mail.selection
        mail.pendingMode = .reply
        mail.sheet = .chooseFrom
        mail.compose(.reply, from: account, address: account.email)
        try await ready { !mail.working }
        XCTAssertNotNil(mail.pendingEditor)
        XCTAssertNil(mail.sheet)
        mail.selection = mail.rows[1].id
        mail.selection = original
        mail.sheetDismissed()
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.editor)

        // A new message has no dependency on which conversation was selected.
        mail.pendingMode = .new
        mail.sheet = .chooseFrom
        mail.compose(.new, from: account, address: account.email)
        try await ready { !mail.working }
        XCTAssertNotNil(mail.pendingEditor)
        mail.selection = mail.rows[1].id
        mail.sheetDismissed()
        XCTAssertEqual(mail.editor?.draft.accountId, account.id)
        XCTAssertNil(mail.editor?.draft.threadId)
        await engine.shutdown()
    }

    func testOpeningCommandsDuringReplyCannotStrandTheEditor() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        mail.sheet = .commands
        try await ready { !mail.working }
        XCTAssertNil(mail.presentedSheet)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertNil(mail.editor)
        XCTAssertEqual(mail.sheet, .commands)
        mail.sheet = nil
        mail.compose(.reply)
        try await ready { !mail.working }
        XCTAssertEqual(mail.editor?.draft.threadId, "quote")
        await engine.shutdown()
    }

    func testStaleEditorCanSaveACopyButCannotOverwriteOrDeleteTheNewerDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        editor.draft.body = "First edit"
        editor.draft.revision = 1
        try await editor.flush()
        var newer = editor.draft
        newer.body = "Keep the other version"
        newer.revision += 1
        try await engine.perform(.init(op: "save", draft: newer, expectedRevision: 1))
        editor.draft.body = "Keep this version too"
        editor.draft.revision = 25
        editor.autosave(editor.draft)
        try await ready { editor.needsRecovery }
        do {
            try await editor.flush()
            XCTFail("Retry replaced another editor’s changes")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        XCTAssertTrue(editor.needsRecovery)
        editor.finish(discard: true, in: mail)
        try await ready { !editor.busy }
        XCTAssertNotNil(editor.failure)
        XCTAssertTrue(mail.editor === editor)
        let retained: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: newer.id))
        XCTAssertEqual(retained, newer)
        editor.resolveConflict(keepCopy: true, in: mail)
        try await ready { !editor.busy }
        XCTAssertNil(mail.editor)
        let drafts: [ComposeDraft] = try await engine.call(.init(op: "drafts", accountId: "work"))
        XCTAssertEqual(drafts.count, 2)
        let copy = try XCTUnwrap(drafts.first { $0.id != newer.id })
        XCTAssertEqual(copy.body, editor.draft.body)
        XCTAssertEqual(copy.threadId, newer.threadId)
        let from: String = try await engine.call(.init(op: "identity", accountId: "work", draft: copy))
        XCTAssertEqual(from, editor.sender)
        try await ready { mail.drafts.count == 2 }
        XCTAssertTrue(mail.outbox.isEmpty)
        await engine.shutdown()
    }

    private func seedDraftPages(_ engine: MailEngine) async throws -> [String] {
        var ids: [String] = []
        for index in 0...202 {
            let box = index == 202 ? "personal" : "work"
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: box, mode: .new), lane: .write)
            draft.body = "Text \(index)"
            draft.revision = 1
            try await engine.perform(.init(op: "save", draft: draft))
            ids.append(draft.id)
        }
        return ids
    }

    func testDraftRefreshKeepsLoadedPagesInEngineOrderAfterEditsAndRemoval() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let ids = try await seedDraftPages(engine)
        mail.sheet = .drafts
        try await mail.loadSideLists()
        XCTAssertEqual(mail.drafts.count, 100)
        try await mail.nextDrafts()
        XCTAssertEqual(mail.drafts.count, 200)
        let second = try XCTUnwrap(mail.drafts.dropFirst(100).last { $0.accountId == "work" })
        let edited = ComposeDraft(id: second.id, accountId: second.accountId, body: "Revised", revision: 2)
        try await engine.perform(.init(op: "save", draft: edited, expectedRevision: 1))
        try await mail.loadSideLists { _, _ in
            XCTFail("Two pages fit in the overview")
            throw MailFailure(code: "invalid")
        }
        let first: DraftPage = try await engine.call(.init(op: "draftRows", limit: 200, includePreview: true))
        XCTAssertEqual(mail.drafts, first.rows)
        XCTAssertTrue(mail.moreDrafts)
        try await mail.nextDrafts()
        XCTAssertEqual(mail.drafts.count, 203)
        XCTAssertFalse(mail.moreDrafts)
        XCTAssertEqual(Set(mail.drafts.map(\.accountId)), ["work", "personal"])
        XCTAssertEqual(Set(mail.drafts.map(\.id)), Set(ids))
        let current = try XCTUnwrap(mail.drafts.first { $0.key == second.key })
        XCTAssertEqual(current.revision, 2)
        XCTAssertEqual(current.preview, "Revised")

        // Drafts saved in the same second can appear in any creation order.
        // Exercise the guarded edit itself, regardless of where it moved.
        do {
            try await engine.perform(.init(op: "discard", accountId: second.accountId, draftId: second.id))
            XCTFail("An unversioned discard removed a newer edit")
        } catch let failure as MailFailure {
            XCTAssertEqual(failure.code, "conflict")
        }
        try await mail.discardListedDraft(current)
        let head: DraftPage = try await engine.call(.init(op: "draftRows", limit: 200, includePreview: true))
        let tail: DraftPage = try await engine.call(.init(op: "draftRows", offset: 200, includePreview: true))
        XCTAssertEqual(mail.drafts, head.rows + tail.rows)
        XCTAssertEqual(mail.drafts.count, 202)
        XCTAssertFalse(mail.drafts.contains { $0.key == current.key })
        XCTAssertEqual(Set(mail.drafts.map(\.id)), Set(ids).subtracting([current.id]))
        XCTAssertEqual(mail.drafts.filter { $0.accountId == "personal" }.map(\.id), [ids[202]])
        XCTAssertFalse(mail.moreDrafts)
        try await mail.loadSideLists { engine, request in
            let page: DraftPage = try await engine.call(request)
            mail.sheet = nil
            return page
        }
        XCTAssertNil(mail.sheet)
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        try await mail.loadSideLists()
        XCTAssertEqual(mail.drafts.count, 100)
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        await engine.shutdown()
    }

    func testClosingAReopenedDraftRestoresItsPageAndOnlyThatVisit() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        _ = try await seedDraftPages(engine)
        mail.sheet = .drafts
        try await mail.loadSideLists()
        try await mail.nextDrafts()
        let target = try XCTUnwrap(mail.drafts.last)
        try await mail.present(target)
        let draft = try XCTUnwrap(mail.editor)
        try await mail.loadSideLists()
        XCTAssertEqual(mail.drafts.count, 100)
        draft.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching }
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertEqual(mail.draftLocation?.key, target.key)
        try await mail.loadSideLists()
        XCTAssertEqual(mail.drafts.count, 200)
        let again = try XCTUnwrap(mail.drafts.first { $0.key == target.key })
        try await mail.present(again)
        let resumed = try XCTUnwrap(mail.editor)
        mail.navigate(.sent, account: "personal")
        XCTAssertFalse(mail.inDrafts)
        XCTAssertEqual(mail.sidebarAccountId, "personal")
        resumed.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching }
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.draftLocation)
        XCTAssertEqual(mail.accountId, "personal")
        XCTAssertEqual(mail.folder, .sent)
        await engine.shutdown()
    }

    func testShowCcRequiresTheVisibleRevisionAndNeverIncludesBlindCopies() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new), lane: .write)
        draft.to = "maya@paper.example"
        draft.cc = "proof@print.example"
        draft.bcc = "blind@studio.example"
        draft.revision += 1
        try await engine.perform(.init(op: "save", draft: draft))
        mail.sheet = .drafts
        try await mail.loadSideLists()
        let row = try XCTUnwrap(mail.drafts.first { $0.id == draft.id })
        XCTAssertNil(row.ccPreview)
        XCTAssertNil(row.bccPreview)
        let copies = try await mail.draftCc(row)
        XCTAssertEqual(copies, draft.cc)
        XCTAssertNil(mail.editor)
        mail.draftListVisibility(active: false)
        let hidden = try await mail.draftCc(row)
        XCTAssertNil(hidden)
        mail.draftListVisibility(active: true)
        draft.revision += 1
        draft.cc = "updated@print.example"
        try await engine.perform(.init(op: "save", draft: draft, expectedRevision: row.revision))
        try await mail.loadSideLists()
        let stale = try await mail.draftCc(row)
        XCTAssertNil(stale)
        let current = try XCTUnwrap(mail.drafts.first { $0.id == draft.id })
        let changed = try await mail.draftCc(current)
        XCTAssertEqual(changed, draft.cc)
        mail.sheet = nil
        let closed = try await mail.draftCc(current)
        XCTAssertNil(closed)
        await engine.shutdown()
    }


    func testDraftRefreshRejectsFailedForeignAndSupersededPages() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let ids = try await seedDraftPages(engine)
        mail.accountId = "work"
        mail.sheet = .drafts
        try await mail.loadSideLists()
        try await mail.nextDrafts()
        try await mail.nextDrafts()
        let original = mail.drafts
        XCTAssertEqual(original.count, 202)
        try await engine.perform(.init(op: "discard", accountId: "work", draftId: ids[0]))
        do {
            try await mail.loadSideLists { _, request in
                XCTAssertEqual(request.accountId, "work")
                XCTAssertEqual(request.offset, 200)
                XCTAssertEqual(request.limit, 2)
                XCTAssertEqual(request.includePreview, true)
                XCTAssertEqual(mail.drafts, original)
                throw MailFailure(code: "storage")
            }
            XCTFail("Expected a failed page")
        } catch let error as MailFailure { XCTAssertEqual(error.code, "storage") }
        XCTAssertEqual(mail.drafts, original)
        XCTAssertFalse(mail.moreDrafts)
        do {
            try await mail.loadSideLists { engine, _ in
                try await engine.call(.init(op: "draftRows", accountId: "personal", includePreview: true))
            }
            XCTFail("Expected a scope mismatch")
        } catch let error as MailFailure { XCTAssertEqual(error.code, "wrongAccount") }
        XCTAssertEqual(mail.drafts, original)
        try await mail.loadSideLists { engine, request in
            let stale: DraftPage = try await engine.call(request)
            try await engine.perform(.init(op: "discard", accountId: "work", draftId: ids[1]))
            try await mail.loadSideLists()
            return stale
        }
        let latest: DraftPage = try await engine.call(.init(op: "draftRows", accountId: "work", limit: 200, includePreview: true))
        XCTAssertEqual(mail.drafts, latest.rows)
        XCTAssertFalse(mail.moreDrafts)
        await engine.shutdown()
    }

    func testReviewingTwoDraftsKeepsTheUnifiedThreadAndDropsPreviewsWhenHidden() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        for (id, text) in [("work", "Do you have a delivery date?"), ("work", "Could you hold the quote?"), ("personal", "Weekend")] {
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: id,
                threadId: id == "work" ? key.threadId : "weekend", mode: .reply), lane: .write)
            draft.body = text
            if text.hasPrefix("Could") { draft.bcc = "review@print.example" }
            draft.revision = 1
            try await engine.perform(.init(op: "save", draft: draft))
        }
        try await mail.loadSideLists()
        XCTAssertEqual(mail.drafts.count, 3)
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        mail.compose(.reply)
        try await ready { !mail.working }
        let choice = try XCTUnwrap(mail.replyReview)
        XCTAssertEqual(choice.other, .drafts)
        mail.resolveReply(choice, continueDraft: true)
        try await ready { mail.sheet == .drafts && mail.drafts.count == 2 && mail.drafts.allSatisfy { $0.preview != nil } }
        XCTAssertEqual(Set(mail.drafts.map(\.accountId)), ["work"])
        XCTAssertEqual(Set(mail.drafts.map(\.subject)).count, 1)
        let second = try XCTUnwrap(mail.drafts.first(where: { $0.copies == "Bcc" }))
        XCTAssertEqual(second.preview, "Could you hold the quote?")
        XCTAssertNotNil(second.editDate)
        mail.draftListVisibility(active: false)
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        try await mail.loadSideLists()
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        mail.draftListVisibility(active: true)
        try await ready { mail.drafts.contains { $0.preview == second.preview } }
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        XCTAssertNil(mail.presentedSheet)
        XCTAssertEqual(mail.sidebarAccountId, "work")
        mail.showingCommands = true
        XCTAssertFalse(mail.canChooseAccount)
        mail.showingCommands = false
        XCTAssertEqual(mail.drafts.count, 2)
        try await mail.present(second)
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.pendingEditor)
        XCTAssertTrue(mail.inDrafts)
        XCTAssertEqual(mail.sidebarAccountId, "work")
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        XCTAssertEqual(mail.editor?.draft.body, second.preview)
        XCTAssertEqual(mail.editor?.draft.bcc, "review@print.example")
        XCTAssertEqual(mail.editor?.sender, "alex@northwind.example")
        XCTAssertEqual(mail.selection, key)
        XCTAssertNil(mail.replyListAccount)
        try await ready { mail.drafts.count == 3 }
        let resumed = try XCTUnwrap(mail.editor)
        let editor = DraftEditor(identity: DraftIdentity(resumed.draft),
            draft: Binding(get: { resumed.draft }, set: { resumed.draft = $0 }), autosave: resumed.autosave)
        XCTAssertNotNil(editor.apply { $0.body += " Approved." })
        resumed.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }
        XCTAssertEqual(mail.sheet, .drafts)
        XCTAssertNil(mail.presentedSheet)
        XCTAssertEqual(mail.sidebarAccountId, "work")
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        XCTAssertEqual(mail.draftLocation?.key, second.key)
        XCTAssertTrue(mail.drafts.allSatisfy { $0.accountId == "work" })
        try await mail.loadSideLists()
        let saved = try XCTUnwrap(mail.drafts.first { $0.key == second.key })
        XCTAssertEqual(saved.preview, "Could you hold the quote? Approved.")
        mail.chooseAccount(nil)
        XCTAssertNil(mail.sidebarAccountId)
        XCTAssertNil(mail.draftLocation)
        try await ready { mail.drafts.count == 3 && !mail.fetching }
        XCTAssertEqual(mail.sheet, .drafts)
        mail.chooseAccount("personal")
        XCTAssertTrue(mail.drafts.isEmpty)
        try await ready { mail.drafts.count == 1 && !mail.fetching }
        XCTAssertEqual(mail.drafts.first?.accountId, "personal")
        mail.sheet = nil
        XCTAssertTrue(mail.drafts.allSatisfy { $0.preview == nil })
        await engine.shutdown()
    }

    func testPendingDeliveryOffersOutboxOrANewDraftWithoutChangingTheQueue() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: key.accountId,
                                                                threadId: key.threadId, mode: .reply), lane: .write)
        draft.body = "Will the new quote include delivery?"
        draft.revision += 1
        let queued: MailQueue = try await engine.call(.init(op: "queue", draft: draft), lane: .write)
        mail.compose(.reply)
        try await ready { !mail.working }
        let review = try XCTUnwrap(mail.replyReview)
        XCTAssertEqual(review.other, .outbox)
        XCTAssertNil(mail.editor)
        mail.resolveReply(review, continueDraft: true)
        try await ready { mail.sheet == .outbox && mail.outbox.contains { $0.draftId == queued.draftId } && !mail.fetching }
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.replyListAccount, "work")
        mail.sheet = nil
        mail.sheetDismissed()
        XCTAssertNil(mail.replyListAccount)
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, key)
        mail.compose(.reply)
        try await ready { !mail.working }
        mail.resolveReply(try XCTUnwrap(mail.replyReview), continueDraft: false)
        try await ready { !mail.working }
        let fresh = try XCTUnwrap(mail.editor)
        XCTAssertNotEqual(fresh.id, draft.id)
        XCTAssertEqual(fresh.draft.revision, 0)
        XCTAssertEqual(fresh.draft.accountId, key.accountId)
        let remaining: [MailQueue] = try await engine.call(.init(op: "outbox", accountId: key.accountId))
        XCTAssertEqual(remaining.map(\.draftId), [draft.id])
        await engine.shutdown()
    }

    func testSenderPickerClosesWhenTheReplyTargetChanges() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.pendingMode = .reply
        mail.sheet = .chooseFrom
        mail.selection = mail.rows[1].id
        XCTAssertNil(mail.sheet)
        XCTAssertNil(mail.editor)
        mail.pendingMode = .new
        mail.sheet = .chooseFrom
        mail.selection = mail.rows[0].id
        XCTAssertEqual(mail.sheet, .chooseFrom)
        await engine.shutdown()
    }

    func testChangingDraftOrSelectionInvalidatesRecipientConfirmation() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.compose(.reply)
        try await ready { !mail.working }
        let session = try XCTUnwrap(mail.editor)
        session.draft.cc = "press@print.example"
        session.draft.revision += 1
        session.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }

        let preparation = Task<Void, Never> { try? await Task.sleep(for: .seconds(60)) }
        defer { preparation.cancel() }
        mail.preparationTask = preparation
        mail.compose(.reply)
        try await ready { !mail.working }
        let old = try XCTUnwrap(mail.replyReview)
        mail.replyReview = nil
        XCTAssertFalse(preparation.isCancelled)
        mail.replyReview = old
        var changed = session.draft
        changed.cc = "different@print.example"
        changed.revision += 1
        let _: ComposeDraft = try await engine.call(.init(op: "save", draft: changed, expectedRevision: session.draft.revision), lane: .write)
        mail.resolveReply(old, continueDraft: true)
        try await ready { !mail.working }
        XCTAssertNil(mail.editor)
        XCTAssertNotNil(mail.failure)
        mail.failure = nil
        mail.compose(.reply)
        try await ready { !mail.working }
        let choice = try XCTUnwrap(mail.replyReview)
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "personal" }
        XCTAssertNil(mail.replyReview)
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.selection == choice.key }
        mail.resolveReply(choice, continueDraft: true)
        XCTAssertFalse(mail.working)
        XCTAssertNil(mail.editor)
        await engine.shutdown()
    }

    func testRapidSelectionAndSearchKeepTheLastMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let work = try XCTUnwrap(mail.rows.first { $0.accountId == "work" })
        let personal = try XCTUnwrap(mail.rows.first { $0.accountId == "personal" })
        for _ in 0..<12 {
            mail.open(work.id)
            mail.open(personal.id)
        }
        XCTAssertEqual(mail.selection, personal.id)
        try await ready { mail.messages.last?.threadId == personal.threadId }
        XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == "personal" })
        for word in ["filing", "filing renewal", "weekend", "filing renewal"] { mail.search(word) }
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && !mail.rows.isEmpty && !mail.messages.isEmpty }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == "work" })
        XCTAssertNil(mail.failure)
        await mail.engine?.shutdown()
    }

    func testDoneNoticeNamesOnlyUnambiguousProvidersOrAccountNumbers() {
        func account(_ id: String, _ provider: MailProvider) -> MailAccount {
            MailAccount(id: id, provider: provider, email: "\(id)@private.example",
                        name: "Private", aliases: [], signature: "", sample: false)
        }
        let work = account("operations", .gmail), home = account("home", .graph)
        let server = account("billing", .imap), second = account("team", .gmail)
        let both = [work, home]
        XCTAssertEqual(Workspace.moveNotice(to: .inbox, changed: 1, account: work.id, in: [second, work]), "Moved to Inbox · Account 2")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 1, account: work.id, in: both), "Moved to Done · Google")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 1, account: work.id, in: [second, work]), "Moved to Done · Account 2")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 1, account: server.id, in: [server, home]), "Moved to Done · Account 1")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 1, account: work.id, in: [work]), "Moved to Done")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 1, account: work.id, in: [home, server]), "Moved to Done")
        XCTAssertEqual(Workspace.moveNotice(to: .archive, changed: 2, account: nil, in: both), "Moved 2 conversations to Done")
    }

    func testRepeatedArchivesKeepDistinctNoticesAndReofferThePreviousUndo() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let original = Set(mail.rows.map(\.id))
        var privateText = mail.rows.flatMap { [$0.sender, $0.subject, $0.preview] }
            + mail.accounts.map(\.email)
        privateText += mail.messages.flatMap { [$0.from, $0.subject, $0.body] }
        let firstKey = try XCTUnwrap(mail.selection)

        mail.perform(.archive, label: "Archived")
        let firstSucceeded = await mail.waitForEdits()
        XCTAssertTrue(firstSucceeded)
        try await ready { !mail.fetching && mail.rows.count == original.count - 1 }
        let first = try XCTUnwrap(mail.notice)
        let firstReceipt = try XCTUnwrap(first.receipt)
        let secondKey = try XCTUnwrap(mail.selection)
        XCTAssertNotEqual(secondKey, firstKey)
        try await ready { mail.messages.first?.threadId == secondKey.threadId }
        privateText += mail.messages.flatMap { [$0.from, $0.subject, $0.body] }

        mail.perform(.archive, label: "Archived")
        let secondSucceeded = await mail.waitForEdits()
        XCTAssertTrue(secondSucceeded)
        try await ready { !mail.fetching && mail.rows.count == original.count - 2 }
        let second = try XCTUnwrap(mail.notice)
        let secondReceipt = try XCTUnwrap(second.receipt)
        XCTAssertNotEqual(firstReceipt, secondReceipt)
        XCTAssertNotEqual(first.message, second.message)
        XCTAssertEqual(mail.undo, [firstReceipt, secondReceipt])
        XCTAssertFalse(mail.undoShortcutTargets(firstReceipt))
        XCTAssertTrue(mail.undoShortcutTargets(secondReceipt))
        XCTAssertEqual(Set(mail.rows.map(\.id)), original.subtracting([firstKey, secondKey]))
        for text in privateText where !text.isEmpty {
            XCTAssertFalse(first.message.localizedCaseInsensitiveContains(text))
            XCTAssertFalse(second.message.localizedCaseInsensitiveContains(text))
        }

        mail.undoLast(secondReceipt)
        let secondRestored = await mail.waitForEdits()
        XCTAssertTrue(secondRestored)
        try await ready { !mail.fetching && mail.rows.count == original.count - 1 }
        XCTAssertEqual(Set(mail.rows.map(\.id)), original.subtracting([firstKey]))
        let previous = try XCTUnwrap(mail.notice)
        XCTAssertEqual(previous.receipt, firstReceipt)
        XCTAssertEqual(previous.message, first.message)
        XCTAssertEqual(mail.undo, [firstReceipt])

        mail.undoLast(secondReceipt)
        let staleTapSettled = await mail.waitForEdits()
        XCTAssertTrue(staleTapSettled)
        XCTAssertEqual(mail.notice?.id, previous.id)
        XCTAssertEqual(mail.notice?.receipt, firstReceipt)
        XCTAssertEqual(mail.undo, [firstReceipt])
        XCTAssertEqual(Set(mail.rows.map(\.id)), original.subtracting([firstKey]))

        mail.undoLast(previous.receipt)
        let firstRestored = await mail.waitForEdits()
        XCTAssertTrue(firstRestored)
        try await ready { !mail.fetching && mail.rows.count == original.count }
        XCTAssertEqual(Set(mail.rows.map(\.id)), original)
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.notice?.receipt)
        XCTAssertNil(mail.failure)
        await mail.engine?.shutdown()
    }

    func testRapidArchiveAndUndoAcrossTwoAccountsPreservesUnrelatedRows() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        XCTAssertNil(mail.accountId)
        let original = mail.rows.map(\.id)
        let work = try XCTUnwrap(original.first { $0.accountId == "work" })
        let personal = try XCTUnwrap(original.dropFirst(2).first { $0.accountId == "personal" })
        mail.perform(.archive, label: "Archived", on: [work])
        mail.perform(.archive, label: "Archived", on: [personal])
        mail.undoLast()
        mail.undoLast()
        let succeeded = await mail.waitForEdits()
        XCTAssertTrue(succeeded)
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertNil(mail.failure)
        mail.reload()
        try await ready { !mail.fetching && mail.rows.map(\.id) == original }
        XCTAssertNil(mail.notice?.receipt)
        await mail.engine?.shutdown()
    }

    func testUnchangedArchiveDoesNotCreateAnUndoNotice() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        let originalCount = mail.rows.count
        let archived: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .archive), lane: .write)
        XCTAssertEqual(archived.changed, 1)
        try await mail.applyChanges()
        try await ready { !mail.fetching && mail.rows.count == originalCount - 1 }

        mail.perform(.archive, label: "Archived", on: [key])
        let settled = await mail.waitForEdits()
        XCTAssertTrue(settled)
        XCTAssertNil(mail.notice)
        XCTAssertTrue(mail.undo.isEmpty)
        XCTAssertFalse(mail.rows.contains { $0.id == key })
        XCTAssertNil(mail.failure)
        await engine.shutdown()
    }

    func testArchiveFinishingAfterAMailboxSwitchDoesNotAnnounceInTheNewScope() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = try XCTUnwrap(mail.selection)
        XCTAssertEqual(key.accountId, "work")
        mail.perform(.archive, label: "Archived")
        mail.navigate(.inbox, account: "personal")
        let settled = await mail.waitForEdits()
        XCTAssertTrue(settled)
        try await ready { !mail.fetching && mail.messages.first?.accountId == "personal" }
        XCTAssertNil(mail.notice)
        XCTAssertTrue(mail.undo.isEmpty)

        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "work" }
        XCTAssertEqual(mail.undo.count, 1)
        XCTAssertEqual(mail.lastDoneMove?.receipt, try XCTUnwrap(mail.undo.first))
        XCTAssertFalse(mail.rows.contains { $0.id == key })
        XCTAssertNil(mail.notice)
        XCTAssertNil(mail.failure)
        await mail.engine?.shutdown()
    }

    func testStaleDismissDoesNotHideTheReplacementUndo() throws {
        let mail = Workspace()
        mail.announce("Moved to Done", receipt: "first")
        let first = try XCTUnwrap(mail.notice)
        mail.announce("Starred", receipt: "second")
        let second = try XCTUnwrap(mail.notice)
        mail.dismissNotice(first)
        XCTAssertEqual(mail.notice?.id, second.id)
        mail.dismissNotice(second)
        XCTAssertNil(mail.notice)
    }

    func testPartialDoneUsesOnlyTheMailboxThatChanged() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.rows.first { $0.accountId == "work" }).id
        let personal = try XCTUnwrap(mail.rows.first { $0.accountId == "personal" }).id
        // Personal was already filed elsewhere while the unified list still showed both.
        let other: MailReceipt = try await engine.call(
            .init(op: "mutate", keys: [personal], action: .archive), lane: .write)
        XCTAssertEqual(other.changed, 1)
        mail.perform(.archive, label: "Done", on: [work, personal])
        let succeeded = await mail.waitForEdits()
        XCTAssertTrue(succeeded)
        let notice = try XCTUnwrap(mail.notice)
        XCTAssertEqual(notice.message, "Moved to Done · Work")
        let receipt = try XCTUnwrap(notice.receipt)
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching }
        XCTAssertFalse(mail.canUndo)
        mail.undoLast(receipt)
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.lastDoneMove?.receipt, receipt)
        XCTAssertFalse(mail.rows.contains { $0.id == work })
        mail.undoLast()
        let undone = await mail.waitForEdits()
        XCTAssertTrue(undone)
        mail.navigate(.inbox, account: nil)
        try await ready { !mail.fetching && mail.rows.contains { $0.id == work } }
        XCTAssertFalse(mail.rows.contains { $0.id == personal })
        XCTAssertNil(mail.failure)
        await engine.shutdown()
    }

    func testUndoKeepsItsMailboxAndDoesNotChangeAnotherSelection() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = try XCTUnwrap(mail.selection)
        XCTAssertEqual(key.accountId, "work")
        mail.perform(.archive, label: "Archived")
        try await ready { !mail.fetching && mail.rows.count == 23 && mail.notice?.receipt != nil }
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        mail.navigate(.inbox, account: "personal")
        try await ready { !mail.fetching && mail.messages.first?.accountId == "personal" }
        XCTAssertNil(mail.notice)
        XCTAssertTrue(mail.undo.isEmpty)
        mail.undoLast(receipt)
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.selectedRow?.accountId == "work" }
        XCTAssertEqual(mail.undo, [receipt])
        XCTAssertFalse(mail.rows.contains { $0.id == key })
        mail.undoLast()
        try await ready { !mail.fetching && mail.undo.isEmpty && mail.selection == key && !mail.messages.isEmpty }
        XCTAssertEqual(mail.messages.first?.accountId, "work")
        await mail.engine?.shutdown()
    }

    func testRefreshKeepsEveryMarkedRowWhenAReplyMovesTheOldestToTheTop() async throws {
        let before = (0..<130).map { i in
            MailRow(accountId: "work", threadId: "thread-\(i)", sender: "Maya", subject: "Estimate", preview: "",
                    at: Int64(500 - i), unread: true, starred: false, count: 1, hasAttachments: false,
                    category: "", reason: "", folder: "inbox")
        }
        let marked = Array(before.prefix(60))
        var moved = before[59]
        moved.at = 501
        var incoming = before[58]
        incoming.accountId = "personal"
        incoming.at = 502
        let snapshot = [incoming, moved] + before.filter { $0.id != moved.id }
        let window = MailWindow(accountId: nil, view: .inbox, query: "", visible: marked.count, adding: nil,
                                retaining: moved, marked: marked)
        let refreshed = try await window.load { request in
            let offset = try XCTUnwrap(request.offset)
            XCTAssertTrue(offset == 0 || offset == 60)
            XCTAssertEqual(request.limit, 60)
            return MailPage(rows: Array(snapshot.dropFirst(offset).prefix(60)), more: offset + 60 < snapshot.count,
                            incomplete: false, offline: false, version: 1)
        }
        XCTAssertTrue(Set(marked.map(\.id)).isSubset(of: refreshed.rows.map(\.id)))
        XCTAssertEqual(refreshed.rows.count, 120)
        XCTAssertTrue(refreshed.more)
    }

    func testDeepInboxRefreshUsesBoundedPagesAndCombinesCoverageBeforeReplacingRows() async throws {
        let rows = (0..<500).map { i in
            MailRow(accountId: "work", threadId: "thread-\(i)", sender: "Maya", subject: "Estimate", preview: "",
                    at: Int64(500 - i), unread: true, starred: false, count: 1, hasAttachments: false,
                    category: "", reason: "", folder: "inbox")
        }
        let window = MailWindow(accountId: "work", view: .inbox, query: "estimate", visible: 421, adding: nil)
        let refreshed = try await window.load { request in
            XCTAssertEqual(request.accountId, "work")
            XCTAssertEqual(request.query, "estimate")
            XCTAssertEqual(request.view, .inbox)
            let offset = try XCTUnwrap(request.offset)
            let limit = try XCTUnwrap(request.limit)
            XCTAssertTrue([0, 200, 400].contains(offset))
            XCTAssertEqual(limit, min(421 - offset, 200))
            return MailPage(rows: Array(rows[offset..<(offset + limit)]), more: true,
                            incomplete: offset == 200, offline: offset == 400, version: UInt64(1 + offset))
        }
        XCTAssertEqual(refreshed.rows, Array(rows.prefix(421)))
        XCTAssertTrue(refreshed.more && refreshed.incomplete && refreshed.offline)
        XCTAssertEqual(refreshed.version, 1)
        let next = MailWindow(accountId: nil, view: .inbox, query: "", visible: 421, adding: 60)
        let added = try await next.load { request in
            XCTAssertEqual(request.offset, 421)
            XCTAssertEqual(request.limit, 60)
            return MailPage(rows: Array(rows[421..<481]), more: true, incomplete: false, offline: false, version: 2)
        }
        XCTAssertEqual(added.rows.last?.id, rows[480].id)
    }

    func testOpeningMailAndRefiningSearchDoNotInvalidateEmptyCollections() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let other = try XCTUnwrap(mail.rows.first { $0.id != mail.selection })
        withObservationTracking {
            _ = mail.preparedReplies
            _ = mail.marked
            _ = mail.onlineControls
        } onChange: {
            XCTFail("Opening local mail and typing should leave empty caches and marks alone")
        }
        mail.open(other.id)
        try await ready { mail.messages.last?.threadId == other.threadId }
        mail.search("filing")
        mail.search("filing renewal")
        try await ready { !mail.fetching && mail.messages.last?.threadId == "renewal" }
        await mail.engine?.shutdown()
    }

    // Measure the actual row in the clip view, independently of the lazy stack's
    // predicted content offset and the position remembered by the workspace.
    private struct RowMarker: NSViewRepresentable {
        let report: (NSView) -> Void
        func makeNSView(context: Context) -> NSView { NSView() }
        func updateNSView(_ view: NSView, context: Context) { report(view) }
    }

    private func splitInbox(_ mail: Workspace, marker: (key: MailKey, view: AnyView)? = nil,
                            report: @escaping @MainActor ([String: CGRect]) -> Void = { _ in }) -> NSWindow {
        let host = NSHostingView(rootView: MailList(rowMarker: marker).environment(mail)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { report(frames) }
            })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 360, height: 500),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderForLayout()
        return window
    }

    private func splitRows() -> [MailRow] {
        let time = Int64(Date().timeIntervalSince1970)
        return (0..<252).map { index in
            MailRow(accountId: index.isMultiple(of: 2) ? "work" : "personal",
                    threadId: String(index / 2), sender: "Pat \(index)",
                    subject: "Print run \(index)", preview: index.isMultiple(of: 3) ? "" : "Which stock?",
                    at: time - Int64(index) * 3600, unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "people", reason: "", folder: "inbox")
        }
    }

    private func splitScroll(_ parent: NSView) -> NSScrollView? {
        if let scroll = parent as? NSScrollView { return scroll }
        for child in parent.subviews {
            if let match = splitScroll(child) { return match }
        }
        return nil
    }

    func testSplitListRevealsSelectionWhenOpeningWithALongInbox() async throws {
        let mail = Workspace()
        mail.rows = splitRows()
        mail.loading = false
        mail.selection = mail.rows.last?.id
        let window = splitInbox(mail)
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)

        try await ready(waitingFor: "the selected conversation at the bottom of the split list") {
            host.layoutSubtreeIfNeeded()
            guard let scroll = self.splitScroll(host), let document = scroll.documentView else { return false }
            return document.bounds.height > scroll.bounds.height * 2
                && abs(scroll.documentVisibleRect.maxY - document.bounds.maxY) <= 1
        }
        let scroll = try XCTUnwrap(self.splitScroll(host))
        window.setContentSize(NSSize(width: 295, height: 320))
        try await ready(waitingFor: "the selected last conversation to stay visible on resize") {
            host.layoutSubtreeIfNeeded()
            guard let document = scroll.documentView else { return false }
            return scroll.bounds.height <= 320 && abs(scroll.documentVisibleRect.maxY - document.bounds.maxY) <= 1
        }
        mail.selection = mail.rows.first?.id
        try await ready(waitingFor: "the day heading above the first conversation") {
            host.layoutSubtreeIfNeeded()
            return abs(scroll.documentVisibleRect.minY) <= 1
        }
        mail.selection = mail.rows.last?.id
        try await ready(waitingFor: "the last conversation after narrowing the split list") {
            host.layoutSubtreeIfNeeded()
            guard let document = scroll.documentView else { return false }
            return abs(scroll.documentVisibleRect.maxY - document.bounds.maxY) <= 1
        }
    }

    func testSplitListKeepsNewMailInSightOnlyAtTheTop() async throws {
        let mail = Workspace()
        let rows = splitRows()
        mail.rows = Array(rows.dropFirst(2))
        mail.loading = false
        mail.selection = rows[2].id
        var controls: [String: CGRect] = [:]
        let window = splitInbox(mail) { controls = $0 }
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)
        try await ready(waitingFor: "the first page") {
            host.layoutSubtreeIfNeeded()
            return (self.splitScroll(host)?.documentView?.bounds.height ?? 0) > host.bounds.height * 3
        }
        let scroll = try XCTUnwrap(splitScroll(host))
        let document = try XCTUnwrap(scroll.documentView)
        mail.selection = rows[3].id
        // Give the selection its own layout pass before the incoming page.
        try await Task.sleep(for: .milliseconds(75))
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(scroll.documentVisibleRect.minY, 0, accuracy: 1)
        let before = document.bounds.height
        mail.rows = Array(rows.dropFirst())
        try await ready(waitingFor: "new mail above a selected row") {
            host.layoutSubtreeIfNeeded()
            return document.bounds.height != before
        }
        try await Task.sleep(for: .milliseconds(75))
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(scroll.documentVisibleRect.minY, 0, accuracy: 1)
        XCTAssertEqual(mail.selection, rows[3].id)

        XCTAssertNil(controls["inbox.newMail"])
        mail.selection = rows[90].id
        try await ready(waitingFor: "the selection on a later page") {
            host.layoutSubtreeIfNeeded()
            return scroll.documentVisibleRect.minY > scroll.bounds.height * 3
        }
        for page in [Array(rows.dropFirst(2)), Array(rows.dropFirst()), rows] {
            XCTAssertNil(controls["inbox.newMail"])
            let height = document.bounds.height
            let offset = scroll.documentVisibleRect.minY
            mail.rows = page
            try await ready(waitingFor: "a change above the visible page") {
                host.layoutSubtreeIfNeeded()
                return document.bounds.height != height
            }
            try await Task.sleep(for: .milliseconds(75))
            host.layoutSubtreeIfNeeded()
            // Lazy row measurements can change as the page fills in.
            XCTAssertEqual(scroll.documentVisibleRect.minY, offset, accuracy: scroll.bounds.height / 2)
            XCTAssertEqual(mail.selection, rows[90].id)
        }
        try await ready(waitingFor: "New mail in split view") { controls["inbox.newMail"]?.isEmpty == false }
        let button = try XCTUnwrap(controls["inbox.newMail"])
        try window.clickContent(button.midX, button.midY)
        try await ready(waitingFor: "the top of the inbox") {
            host.layoutSubtreeIfNeeded()
            return scroll.documentVisibleRect.minY <= 1 && controls["inbox.newMail"] == nil
        }
        XCTAssertEqual(mail.selection, rows[90].id)
        XCTAssertTrue(mail.rows[0].unread)
    }

    func testGmailConfirmationOnlyRevealsAnUnseenTie() {
        var arrivals = InboxArrivals()
        let rows = splitRows()
        let first = rows[0]
        var hit = rows[2]
        hit.at = first.at
        hit.inboxCandidate = 7
        var confirmed = hit
        confirmed.inboxCandidate = nil
        confirmed.inboxArrival = 7

        arrivals.update(accountId: nil, rows: [first], atTop: true)
        arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        XCTAssertFalse(arrivals.pending)
        arrivals.update(accountId: nil, rows: [first, confirmed], atTop: false)
        XCTAssertEqual(arrivals.keys, [hit.id])

        arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: [first, hit], atTop: true)
        arrivals.update(accountId: nil, rows: [first, confirmed], atTop: false)
        XCTAssertFalse(arrivals.pending, "The search hit was visible at the top")

        arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: [first], atTop: true)
        arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        let stillBelow = arrivals
        arrivals.reached(1)
        arrivals.update(accountId: nil, rows: [first, confirmed], atTop: false)
        XCTAssertFalse(arrivals.pending, "The user scrolled past the match before history caught up")
        arrivals = stillBelow
        arrivals.reached(2)
        arrivals.update(accountId: nil, rows: [first, confirmed], atTop: false)
        XCTAssertEqual(arrivals.keys, [hit.id])

        var other = hit
        other.threadId = "other-hit"
        arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: [first], atTop: true)
        arrivals.update(accountId: nil, rows: [first, other, hit], atTop: false)
        XCTAssertTrue(arrivals.reachedAny(2))
        arrivals.reached(2)
        arrivals.update(accountId: nil, rows: [first, other, hit], atTop: false)
        XCTAssertFalse(arrivals.reachedAny(2))
        arrivals.update(accountId: nil, rows: [first, other, confirmed], atTop: false)
        XCTAssertFalse(arrivals.pending)
        other.inboxArrival = other.inboxCandidate
        other.inboxCandidate = nil
        arrivals.update(accountId: nil, rows: [first, other, confirmed], atTop: false)
        XCTAssertEqual(arrivals.keys, [other.id], "The other hit from the same batch is still above us")

        arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: [first], atTop: true)
        hit.at += 1
        confirmed.at = hit.at
        arrivals.update(accountId: nil, rows: [hit, first], atTop: false)
        XCTAssertEqual(arrivals.keys, [hit.id])
        arrivals.reached(0)
        arrivals.update(accountId: nil, rows: [confirmed, first], atTop: false)
        XCTAssertFalse(arrivals.pending, "Visiting the newer row already acknowledged the delivery")
    }

    func testConfirmingAnUnvisitedTieAfterNewerMailLeaves() {
        var arrivals = InboxArrivals()
        let rows = splitRows()
        let first = rows[0]
        var hit = rows[2]
        hit.at = first.at - 60
        arrivals.update(accountId: nil, rows: [first, hit], atTop: true)
        hit.at = first.at
        hit.inboxCandidate = 7
        let moved = arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        XCTAssertEqual(moved, [hit.id], "Skip the promoted conversation when holding the reading position")
        XCTAssertFalse(arrivals.pending)

        var newer = rows[1]
        newer.at = first.at + 1
        arrivals.update(accountId: nil, rows: [newer, first, hit], atTop: false)
        XCTAssertEqual(arrivals.keys, [newer.id])
        arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        XCTAssertFalse(arrivals.pending)
        hit.inboxArrival = hit.inboxCandidate
        hit.inboxCandidate = nil
        arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        XCTAssertEqual(arrivals.keys, [hit.id])
        arrivals.reached(0)
        arrivals.update(accountId: nil, rows: [first, hit], atTop: false)
        XCTAssertFalse(arrivals.pending)
    }

    func testTiedMailOnALaterPageIsAlreadyKnown() {
        let rows = splitRows()
        var first = rows[0], second = rows[2]
        first.inboxThrough = 8
        second.at = first.at
        second.inboxArrival = 8
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: [first], atTop: false)
        arrivals.update(accountId: nil, rows: [first, second], atTop: false)
        XCTAssertFalse(arrivals.pending)
        second.inboxArrival = 9
        first.inboxThrough = 9
        arrivals.update(accountId: nil, rows: [first, second], atTop: false)
        XCTAssertEqual(arrivals.keys, [second.id])
    }

    func testNewMailAcrossRefreshesInTheSameSecond() {
        let rows = splitRows()
        var first = rows[0], second = rows[2]
        first.inboxArrival = 7
        second.at = first.at
        second.inboxArrival = 8
        for pair in [[second, first], [first, second]] {
            var arrivals = InboxArrivals()
            arrivals.update(accountId: nil, rows: [rows[4]], atTop: false)
            arrivals.update(accountId: nil, rows: [first, rows[4]], atTop: false)
            XCTAssertEqual(arrivals.keys, [first.id])
            arrivals.update(accountId: nil, rows: pair + [rows[4]], atTop: false)
            XCTAssertEqual(arrivals.keys, [first.id, second.id])
            XCTAssertEqual(arrivals.target(visibleRows: 3)?.key, pair[0].id)

            arrivals.reached(0)
            arrivals.update(accountId: nil, rows: [first, rows[4]], atTop: false)
            arrivals.update(accountId: nil, rows: pair + [rows[4]], atTop: false)
            XCTAssertFalse(arrivals.pending, "Filing and undoing do not announce an arrival twice")

            var reply = first
            reply.count += 1
            let changed = [reply, second, rows[4]]
            arrivals.update(accountId: nil, rows: changed, atTop: false)
            XCTAssertFalse(arrivals.pending, "A count alone can mean older history")
            reply.inboxArrival = 9
            arrivals.update(accountId: nil, rows: [reply, second, rows[4]], atTop: false)
            XCTAssertEqual(arrivals.keys, [reply.id])
        }
    }

    func testTiedMailUsesTheRightAccountAndSecond() {
        var arrivals = InboxArrivals()
        let rows = splitRows()
        var work = rows[0], personal = rows[1]
        work.inboxArrival = 15
        personal.at = work.at
        personal.inboxArrival = 11
        arrivals.update(accountId: nil, rows: [work, personal], atTop: true)
        var older = rows[3], unconfirmed = rows[5]
        older.inboxArrival = 42
        unconfirmed.at = personal.at
        arrivals.update(accountId: nil, rows: [work, personal, unconfirmed, older], atTop: false)
        XCTAssertFalse(arrivals.pending)
        personal.inboxArrival = 12
        arrivals.update(accountId: nil, rows: [work, personal, unconfirmed, older], atTop: false)
        XCTAssertEqual(arrivals.keys, [personal.id])
        work.at += 1
        work.inboxArrival = nil
        arrivals.update(accountId: nil, rows: [work, personal], atTop: true)
        work.inboxArrival = 1
        arrivals.update(accountId: nil, rows: [work, personal], atTop: false)
        XCTAssertEqual(arrivals.keys, [work.id])
    }

    func testNewMailTracksArrivalsWithinOneInbox() {
        var arrivals = InboxArrivals()
        let template = splitRows()[0]
        func update(_ times: [Int64], _ expected: Bool, account: String? = nil, atTop: Bool = false,
                    line: UInt = #line) {
            let rows = times.map { value in
                var row = template
                row.at = value
                row.threadId = String(value)
                return row
            }
            arrivals.update(accountId: account, rows: rows, atTop: atTop)
            XCTAssertEqual(arrivals.pending, expected, line: line)
        }
        update([100, 90], false)
        update([90], false)
        update([100, 90], false) // undo
        update([110, 100], true)
        update([120, 110, 100], true)
        update([110, 100], true)
        update([100], false) // both new rows filed
        update([130, 100], true)
        update([200], false, account: "work")
        update([201, 200], true, account: "work")
        update([], false, account: "work") // search
        update([205], false, account: "work")
        update([215, 205], true, account: "work")
        update([215, 205], false, account: "work", atTop: true)
        update([215, 205], false, account: "work")
    }

    // Work has the newest mail overall. Personal first appears on a later screen.
    private func staggeredMail() -> [MailRow] {
        splitRows().enumerated().map { index, original in
            var row = original
            row.accountId = index < 34 ? "work" : "personal"
            row.threadId = "order-\(index)"
            return row
        }
    }

    func testFirstArrivalFromAMailboxWithoutLoadedRows() {
        var arrivals = InboxArrivals()
        let rows = staggeredMail()
        let original = [rows[0], rows[1], rows[2]]
        var incoming = rows[34]
        incoming.at = rows[0].at - 1
        arrivals.update(accountId: nil, rows: original, atTop: false)
        arrivals.update(accountId: nil, rows: [original[0], incoming] + original.dropFirst(), atTop: false)
        XCTAssertEqual(arrivals.target(visibleRows: 5)?.key, incoming.id)

        arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: original, atTop: false)
        arrivals.update(accountId: nil, rows: original + [rows[34]], atTop: false)
        XCTAssertFalse(arrivals.pending, "Paging into an older account is quiet")
    }

    func testIntermediateJumpLeavesSpaceForTheNextNewMailButton() throws {
        let rows = staggeredMail()
        let groups = InboxDateGroup.group(rows)
        let layout = InboxLayout(days: groups, compact: true)
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: Array(rows[1..<34]) + rows.dropFirst(36), atTop: false)
        arrivals.update(accountId: nil, rows: rows, atTop: false)
        let day = try XCTUnwrap(groups.firstIndex { $0.rows.indices.contains(34) })
        let lastDay = try XCTUnwrap(groups.firstIndex { $0.rows.indices.contains(35) })
        let start = layout.origin(of: 34, day: day) - layout.heading
        let end = layout.origin(of: 35, day: lastDay) + layout.height(of: 35)
        XCTAssertEqual(layout.newMailOffset(arrivals, viewportHeight: end - start),
                       layout.origin(of: 35, day: lastDay) - layout.heading)
        XCTAssertEqual(layout.newMailOffset(arrivals, viewportHeight: end - start + 48), start)
        XCTAssertEqual(arrivals.target(visibleRows: 2)?.index, 35)
        XCTAssertEqual(arrivals.target(visibleRows: 3)?.index, 34)
        arrivals.reached(34)
        XCTAssertEqual(arrivals.target(visibleRows: 1)?.index, 0)
    }

    func testNewMailIncludesEachDateHeadingWhenGroupingArrivals() throws {
        let rows = staggeredMail()
        let groups = InboxDateGroup.group(rows)
        let layout = InboxLayout(days: groups, compact: true)
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: rows.filter { $0.id != rows[0].id && $0.id != rows[34].id }, atTop: false)
        arrivals.update(accountId: nil, rows: rows, atTop: false)
        let day = try XCTUnwrap(groups.firstIndex { $0.rows.indices.contains(34) })
        XCTAssertGreaterThan(day, 0)
        let bottom = layout.origin(of: 34, day: day) + layout.height(of: 34)
        XCTAssertEqual(layout.newMailOffset(arrivals, viewportHeight: bottom), 0)
        XCTAssertEqual(layout.newMailOffset(arrivals, viewportHeight: bottom - 1), bottom - layout.heading - layout.height(of: 34))
    }

    func testTableKeepsTheNeighbourWhenASentReplyMovesSelection() async throws {
        try await checkTableArrival(staggeredMail(), at: 34, sentReply: true)
    }

    func testTableRevealsNewMailFromTheSecondAccount() async throws {
        try await checkTableArrival(staggeredMail(), at: 34)
    }

    func testSplitListRevealsNewMailFromTheSecondAccount() async throws {
        try await checkSplitArrival(anotherAtTop: false)
    }

    func testSplitListVisitsBothArrivalsInOrder() async throws {
        try await checkSplitArrival(anotherAtTop: true)
    }

    func testInboxReturnSkipsArchivedThreadsAndRepliesThatMovedToTheTop() throws {
        let mail = Workspace()
        let rows = staggeredMail()
        mail.accounts = [searchAccount("work", .gmail), searchAccount("personal", .graph)]
        mail.rows = rows
        mail.loading = false
        mail.connected = true
        mail.selection = rows[90].id
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: rows, atTop: true)
        mail.inboxPlace = .init(key: rows[37].id, offset: -0.3, arrivals: arrivals)
        mail.search("absent")
        mail.chooseSearchAccount("work")
        mail.closeSearch()
        var reply = rows[37]
        reply.at = rows[0].at + 1
        mail.rows = [reply] + Array(rows.prefix(37)) + Array(rows.dropFirst(42))
        let restored = try XCTUnwrap(mail.takeInboxPlace())
        XCTAssertEqual(restored.key, rows[42].id)
        XCTAssertEqual(restored.offset, 0)
    }

    func testInboxAnchorFollowsTheNextRowWhenMailIsFiledDuringSearch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let original = mail.selection
        let anchor = try XCTUnwrap(mail.rows.dropFirst().first)
        let next = try XCTUnwrap(mail.rows.dropFirst(2).first)
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: mail.rows, atTop: true)
        mail.inboxPlace = .init(key: anchor.id, offset: -0.2, arrivals: arrivals)
        mail.search("spokeabsentmail")
        try await ready { !mail.fetching && mail.rows.isEmpty }
        try await engine.perform(.init(op: "mutate", keys: [anchor.id], action: .archive))
        mail.closeSearch()
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertEqual(mail.selection, original)
        XCTAssertFalse(mail.rows.contains { $0.id == anchor.id })
        let restored = try XCTUnwrap(mail.takeInboxPlace())
        XCTAssertEqual(restored.key, next.id)
        XCTAssertEqual(restored.offset, 0)
        XCTAssertNil(mail.takeInboxPlace())
    }

    func testSplitListReturnsToTheArrivalAfterSearchingOneAccount() async throws {
        try await checkSplitArrival(anotherAtTop: true, search: .empty)
    }

    func testSplitListReturnsToNewMailWithTheOldestMessageSelected() async throws {
        try await checkSplitArrival(anotherAtTop: true, search: .empty, selectOldest: true)
    }

    func testSplitListKeepsTheArrivalInViewWhenMailChangesAboveIt() async throws {
        try await checkSplitArrival(anotherAtTop: true, search: .empty, changeAbove: true)
    }

    func testSplitListRestoresAnArrivalWhenInboxTakesTimeToLoad() async throws {
        try await checkSplitArrival(anotherAtTop: true, search: .delayed)
    }

    func testSplitInboxReturnsToNewMailAfterScrollingThroughSearchResults() async throws {
        try await checkSplitArrival(anotherAtTop: true, search: .matches)
    }

    func testSplitInboxNeedsNoJumpWhenAllRemainingMessagesFitAfterSearch() async throws {
        try await checkShortInboxAfterSearch(pagedSearch: false)
    }

    func testSplitInboxIgnoresLoadMoreWhileRestoringFromPagedSearch() async throws {
        try await checkShortInboxAfterSearch(pagedSearch: true)
    }

    private func checkShortInboxAfterSearch(pagedSearch: Bool) async throws {
        let mail = Workspace()
        let rows = staggeredMail()
        mail.accounts = [searchAccount("work", .gmail), searchAccount("personal", .graph)]
        mail.rows = rows
        mail.loading = false
        mail.connected = true
        mail.selection = rows[90].id
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: Array(rows.dropFirst()), atTop: false)
        arrivals.update(accountId: nil, rows: rows, atTop: false)
        mail.inboxPlace = .init(key: rows[34].id, offset: 0, arrivals: arrivals)

        mail.search("absent")
        mail.chooseSearchAccount("personal")
        var controls: [String: CGRect] = [:]
        let window = splitInbox(mail) { controls = $0 }
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)
        host.layoutSubtreeIfNeeded()
        mail.more = pagedSearch
        mail.closeSearch()
        if pagedSearch {
            // The previous page's Load more can be the only row while fetching.
            mail.fetching = true
            try await ready(waitingFor: "Load more before Inbox returns") {
                host.layoutSubtreeIfNeeded()
                return (self.splitScroll(host)?.documentView?.bounds.height ?? 0) > 0
            }
            mail.fetching = false
            mail.more = false
        }
        // Other conversations were filed while Search was open.
        mail.rows = [rows[0], rows[34], rows[90]]
        mail.selection = rows[90].id
        try await ready(waitingFor: "a fully visible Inbox after filing mail during search") {
            host.layoutSubtreeIfNeeded()
            guard let scroll = self.splitScroll(host), let document = scroll.documentView else { return false }
            return document.bounds.height > 0 && document.bounds.height <= scroll.contentView.bounds.height + 1 &&
                mail.inboxPlace?.atTop == true
        }
        XCTAssertNil(controls["inbox.newMail"])
        XCTAssertFalse(try XCTUnwrap(mail.inboxPlace).arrivals.pending)
        XCTAssertEqual(mail.selection, rows[90].id)
        XCTAssertTrue(mail.rows[0].unread)
    }

    func testReturningToTheEndOfAShortInboxStillAllowsScrollingToNewMail() {
        let rows = staggeredMail()
        var edge = MailList.SplitEdge(restoring: rows[34].id)
        edge.observe(.top)
        XCTAssertFalse(edge.atTop)
        // Only the date heading scrolls out of sight. No row reaches the edge.
        edge.observe(.bottom)
        XCTAssertFalse(edge.atTop)
        edge.observe(.top)
        XCTAssertTrue(edge.atTop)
    }

    func testReturningToNewMailIgnoresProvisionalRows() {
        var rows = staggeredMail()
        rows[29].accountId = "studio"
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: rows.filter { $0.id != rows[29].id }, atTop: false)
        arrivals.update(accountId: nil, rows: rows, atTop: false)
        XCTAssertTrue(arrivals.contains(rows[29].id))

        // The first estimate can land on either side of the saved row.
        var edge = MailList.SplitEdge(restoring: rows[34].id)
        edge.observe(.scrolled)
        for index in [26, 40, 34] {
            if edge.reached(rows[index].id, index: index) {
                XCTAssertEqual(index, 34)
                arrivals.reached(index)
            }
        }
        XCTAssertNil(edge.restoring)
        XCTAssertEqual(arrivals.target(visibleRows: 6)?.key, rows[29].id)
    }

    func testReturningRowCanArriveBeforeTheListReportsScrolling() {
        let rows = staggeredMail()
        var arrivals = InboxArrivals()
        arrivals.update(accountId: nil, rows: Array(rows.dropFirst()), atTop: false)
        arrivals.update(accountId: nil, rows: rows, atTop: false)
        XCTAssertTrue(arrivals.contains(rows[0].id))

        // Closing an empty search creates a scroll view at the start of the list.
        var edge = MailList.SplitEdge(restoring: rows[34].id)
        edge.observe(.top)
        XCTAssertFalse(edge.reached(rows[0].id, index: 0))
        XCTAssertFalse(edge.atTop)
        XCTAssertTrue(edge.reached(rows[34].id, index: 34))
        XCTAssertFalse(edge.atTop)
        arrivals.update(accountId: nil, rows: rows, atTop: edge.atTop)
        edge.observe(.scrolled)
        arrivals.update(accountId: nil, rows: rows, atTop: edge.atTop)
        XCTAssertEqual(arrivals.target(visibleRows: 6)?.key, rows[0].id)

        // Scrolling back to the top deliberately still clears the button.
        edge.observe(.top)
        arrivals.update(accountId: nil, rows: rows, atTop: edge.atTop)
        XCTAssertFalse(arrivals.pending)
    }

    // The search can have no hits, so the old AppKit scroll view goes away.
    private func searchBetweenArrivals(_ mail: Workspace, in host: NSView, removing scroll: NSScrollView,
                                       afterLastJump: Bool = false, waitForInbox: Bool = false) async throws {
        var original = mail.rows
        let selection = mail.selection
        if afterLastJump {
            var newest = original[0]
            newest.at += 1
            newest.threadId = "work-after-search"
            original.insert(newest, at: 0)
        } else {
            XCTAssertEqual(mail.inboxPlace?.key, original[34].id)
            XCTAssertTrue(mail.inboxPlace?.arrivals.contains(original[0].id) == true)
        }
        mail.connected = true
        mail.search("absent")
        mail.chooseSearchAccount("personal")
        XCTAssertEqual(mail.accountId, "personal")
        try await ready(waitingFor: "empty search results") {
            host.layoutSubtreeIfNeeded()
            return scroll.window == nil
        }
        mail.closeSearch()
        XCTAssertNil(mail.accountId)
        if waitForInbox {
            mail.fetching = true
            try await ready(waitingFor: "the empty Inbox during refresh") {
                host.layoutSubtreeIfNeeded()
                return self.splitScroll(host)?.window != nil
            }
        }
        mail.rows = original
        mail.selection = selection
        if waitForInbox { mail.fetching = false }
        if afterLastJump {
            try await ready(waitingFor: "the full list after search") {
                host.layoutSubtreeIfNeeded()
                return (self.splitScroll(host)?.documentView?.bounds.height ?? 0) > 5000
            }
            let list = try XCTUnwrap(splitScroll(host))
            XCTAssertLessThanOrEqual(list.documentVisibleRect.minY, 1)
            XCTAssertEqual(mail.selection, selection)
            XCTAssertTrue(mail.rows[0].unread)
        }
    }

    private enum SplitSearch { case empty, delayed, matches }

    // Wait for two matching layouts before changing the page or scrolling.
    // A lazy stack can initially report an estimated size and origin.
    private func settledList(in host: NSView, waitingFor state: @autoclosure () -> String,
                             line: UInt = #line, _ visible: (NSScrollView) -> Bool) async throws {
        var previous: CGRect?
        try await ready(waitingFor: state(), {
            host.layoutSubtreeIfNeeded()
            guard let scroll = self.splitScroll(host), let document = scroll.documentView, visible(scroll) else {
                previous = nil
                return false
            }
            let layout = CGRect(origin: scroll.documentVisibleRect.origin, size: document.bounds.size)
            defer { previous = layout }
            return previous == layout
        }, line: line)
    }

    private func checkChangesAboveArrival(_ mail: Workspace, rows: [MailRow], in host: NSView,
                                          scroll: NSScrollView, personalY: () -> CGFloat?) async throws {
        func settled(_ state: String, line: UInt = #line, _ visible: () -> Bool) async throws {
            try await settledList(in: host, waitingFor: state, line: line) { $0 === scroll && visible() }
        }

        var newest = rows[0]
        func isAtPersonal(pending: Bool, offset: CGFloat = 0) -> Bool {
            guard let y = personalY(), let place = mail.inboxPlace else { return false }
            return abs(y - offset) <= 1 && place.key == rows[34].id && place.arrivals.contains(newest.id) == pending
        }

        newest.at += 1
        newest.threadId = "another-work-arrival"
        let before = scroll.documentVisibleRect.minY
        mail.rows = [newest] + rows
        try await settled("Personal to stay in view below a new Work message") {
            scroll.documentVisibleRect.minY > before + 1 && isAtPersonal(pending: true)
        }
        let after = scroll.documentVisibleRect.minY
        mail.rows = rows
        try await settled("Personal to stay in view after removing the Work message") {
            scroll.documentVisibleRect.minY < after - 1 && isAtPersonal(pending: false)
        }

        // Keep the same number of conversations above Personal, but one fewer day.
        newest.at += 1
        newest.threadId = "today-instead-of-yesterday"
        let withHeading = scroll.documentVisibleRect.minY
        mail.rows = [newest] + rows.filter { $0.id != rows[1].id }
        try await settled("Personal to follow the missing date heading") {
            scroll.documentVisibleRect.minY < withHeading - 1 && isAtPersonal(pending: true)
        }
        let withoutHeading = scroll.documentVisibleRect.minY
        mail.rows = rows
        try await settled("Personal to stay in view with Yesterday restored") {
            scroll.documentVisibleRect.minY > withoutHeading + 1 && isAtPersonal(pending: false)
        }

        // A lazy row can leave the viewport and return with the same height.
        // The Inbox should remember it even when the first line is clipped.
        let origin = scroll.documentVisibleRect.minY
        scroll.pageDown(nil)
        try await settled("older mail below Personal") {
            (rows.firstIndex { $0.id == mail.inboxPlace?.key } ?? 0) >= 36
        }
        scroll.contentView.scroll(to: NSPoint(x: 0, y: origin + 15))
        scroll.reflectScrolledClipView(scroll.contentView)
        try await settled("Personal partly visible after scrolling back") {
            (personalY() ?? 0) < -1 && mail.inboxPlace?.key == rows[34].id
        }
        let clipped = try XCTUnwrap(personalY())
        newest.at += 1
        newest.threadId = "newer-work-arrival"
        mail.rows = [newest] + rows
        try await settled("the partly visible message to stay in place") {
            isAtPersonal(pending: true, offset: clipped)
        }
        mail.rows = rows
        try await settled("the partly visible message after removing the new arrival") {
            isAtPersonal(pending: false, offset: clipped)
        }
    }

    private func checkSplitArrival(anotherAtTop: Bool, search: SplitSearch? = nil,
                                   selectOldest: Bool = false, changeAbove: Bool = false) async throws {
        let mail = Workspace()
        var rows = staggeredMail()
        if changeAbove {
            // Removing row 1 will also remove Yesterday's heading.
            let start = Int64(Calendar.current.startOfDay(for: Date()).timeIntervalSince1970)
            rows[0].at = start + 1800
            rows[1].at = start - 1800
            for i in rows.indices.dropFirst(2) { rows[i].at = start - Int64(24 + i) * 3600 }
        }
        mail.accounts = [searchAccount("work", .gmail), searchAccount("personal", .graph)]
        mail.rows = rows.filter { $0.id != rows[34].id && (!anotherAtTop || $0.id != rows[0].id) }
        mail.loading = false
        let selected = rows[selectOldest ? rows.count - 1 : 90].id
        mail.selection = selected
        var controls: [String: CGRect] = [:]
        weak var personal: NSView?
        let marker = AnyView(RowMarker { personal = $0 })
        let window = splitInbox(mail, marker: (rows[34].id, marker)) { controls = $0 }
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)
        try await settledList(in: host, waitingFor: "the split list to show an older conversation") { list in
            list.documentVisibleRect.minY > host.bounds.height * 3
        }
        var scroll = try XCTUnwrap(splitScroll(host))
        let previous = scroll.documentVisibleRect.minY
        // With nothing selected, entering search won't trigger a selection change.
        if search == .matches { mail.selection = nil }
        let selection = search == .matches ? nil : selected
        XCTAssertEqual(mail.selection, selection)
        mail.rows = rows
        try await ready(waitingFor: "a personal arrival in split view") {
            host.layoutSubtreeIfNeeded()
            return controls["inbox.newMail"]?.isEmpty == false
        }
        let button = try XCTUnwrap(controls["inbox.newMail"])
        try window.clickContent(button.midX, button.midY)
        func personalY() -> CGFloat? {
            guard let personal, personal.window === window, let clip = personal.enclosingScrollView?.contentView,
                  personal.bounds.height > 0 else { return nil }
            return personal.convert(personal.bounds, to: clip).minY - clip.bounds.minY
        }
        func personalVisible() -> Bool { personalY().map { abs($0) <= 1 } ?? false }
        func jumpState() -> String {
            let work = mail.inboxPlace?.arrivals.contains(rows[0].id) == true
            let mounted = splitScroll(host) === scroll && scroll.window === window
            return "row y \(String(describing: personalY())), list y \(scroll.documentVisibleRect.minY) from \(previous), mounted \(mounted), Work pending \(work), button \(controls["inbox.newMail"] != nil)"
        }
        try await settledList(in: host, waitingFor: "Personal at the top of the list (\(jumpState()))") { list in
            // A lazy stack revises heights above the viewport. Verify a full page
            // of travel and the actual row at the top, independent of those estimates.
            list === scroll && list.window === window && list.documentVisibleRect.maxY < previous &&
                list.documentVisibleRect.minY > list.bounds.height && personalVisible() &&
                mail.inboxPlace?.key == rows[34].id &&
                (mail.inboxPlace?.arrivals.contains(rows[0].id) == true) == anotherAtTop &&
                (controls["inbox.newMail"]?.isEmpty == false) == anotherAtTop
        }
        XCTAssertEqual(mail.selection, selection)
        XCTAssertTrue(mail.rows[34].unread)
        if changeAbove {
            try await checkChangesAboveArrival(mail, rows: rows, in: host, scroll: scroll, personalY: personalY)
            XCTAssertEqual(mail.selection, selection)
            XCTAssertTrue(mail.rows[34].unread)
        }
        if let search {
            if search == .matches {
                // A pasted query can replace the page without removing the scroll view.
                mail.search("Print")
                mail.rows = Array(rows.dropFirst(12))
                var afterPageDown: CGFloat?
                func matchState() -> String {
                    let height = scroll.documentView?.bounds.height ?? 0
                    return "y \(scroll.documentVisibleRect.minY), after page down \(String(describing: afterPageDown)), height \(height), mounted \(scroll.window === window), new mail \(controls["inbox.newMail"] != nil)"
                }
                try await settledList(in: host, waitingFor: "the first search match (\(matchState()))") { list in
                    list === scroll && list.window === window && list.documentVisibleRect.minY <= 1 &&
                        (list.documentView?.bounds.height ?? 0) > 2 * list.bounds.height && controls["inbox.newMail"] == nil
                }
                scroll.pageDown(nil)
                afterPageDown = scroll.documentVisibleRect.minY
                try await settledList(in: host, waitingFor: "a later page of search matches (\(matchState()))") { list in
                    list === scroll && list.documentVisibleRect.minY > list.bounds.height * 0.8
                }
                mail.closeSearch()
                mail.rows = rows
            } else {
                try await searchBetweenArrivals(mail, in: host, removing: scroll, waitForInbox: search == .delayed)
            }
            func inboxState() -> String {
                let y = splitScroll(host)?.documentVisibleRect.minY ?? -1
                let place = mail.inboxPlace
                let index = rows.firstIndex { $0.id == place?.key } ?? -1
                let pending = place?.arrivals.contains(rows[0].id) == true
                let button = controls["inbox.newMail"]?.isEmpty == false
                let measured = String(describing: personalY())
                return "y \(y), previous \(previous), row \(index), Personal y \(measured), top \(place?.atTop == true), pending \(pending), button \(button)"
            }
            try await ready(waitingFor: "the original split inbox and its next arrival (\(inboxState()))") {
                host.layoutSubtreeIfNeeded()
                guard let list = self.splitScroll(host), list.window === window else { return false }
                return list.documentVisibleRect.minY > list.bounds.height && list.documentVisibleRect.maxY < previous &&
                    mail.inboxPlace?.key == rows[34].id && personalVisible() &&
                    mail.inboxPlace?.arrivals.contains(rows[0].id) == true && controls["inbox.newMail"]?.isEmpty == false
            }
            scroll = try XCTUnwrap(splitScroll(host))
            XCTAssertTrue(personalVisible())
            XCTAssertEqual(mail.inboxPlace?.key, rows[34].id)
            XCTAssertTrue(mail.inboxPlace?.arrivals.contains(rows[0].id) == true)
            XCTAssertEqual(mail.selection, selection)
        }
        if anotherAtTop {
            let next = try XCTUnwrap(controls["inbox.newMail"])
            XCTAssertEqual(next.midY, button.midY, accuracy: 1)
            XCTAssertGreaterThan(next.minY, host.bounds.midY)
            try window.clickContent(next.midX, next.midY)
            try await ready(waitingFor: "the Work arrival at the start of the split list") {
                host.layoutSubtreeIfNeeded()
                return scroll.documentVisibleRect.minY < 1 && controls["inbox.newMail"] == nil
            }
            XCTAssertEqual(mail.selection, selection)
            XCTAssertTrue(mail.rows[0].unread)
            if let search {
                try await searchBetweenArrivals(mail, in: host, removing: scroll, afterLastJump: true,
                                                 waitForInbox: search == .delayed)
            }
        }
    }

    func testTableRevealsNewMailWithoutOpeningIt() async throws {
        try await checkTableArrival(splitRows(), at: 0)
    }

    func testNewMailDoesNotJumpPastAnotherMailboxInTheTable() async throws {
        try await checkTableArrival(staggeredMail(), at: 34, anotherAtTop: true)
    }

    func testTableReturnsToTheArrivalAfterSearchingOneAccount() async throws {
        try await checkTableArrival(staggeredMail(), at: 34, anotherAtTop: true, searchBetweenJumps: true)
    }

    private func checkTableArrival(_ rows: [MailRow], at index: Int, sentReply: Bool = false,
                                   anotherAtTop: Bool = false, searchBetweenJumps: Bool = false) async throws {
        let mail = Workspace()
        mail.accounts = [searchAccount("work", .gmail), searchAccount("personal", .graph)]
        mail.rows = rows.filter { $0.id != rows[index].id && (!anotherAtTop || $0.id != rows[0].id) }
        mail.loading = false
        mail.selection = rows[90].id
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 840, height: 440),
                                     styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        try await ready(waitingFor: "the selected row in the table") {
            content.layoutSubtreeIfNeeded()
            return self.line(for: rows[90].id, in: content) != nil
        }
        var scroll = try XCTUnwrap(line(for: rows[90].id, in: content)?.enclosingScrollView)
        var document = try XCTUnwrap(scroll.documentView)
        func arrivalButton() -> NSHostingView<NewMailButton>? {
            document.subviews.compactMap { $0 as? NSHostingView<NewMailButton> }.first
        }
        XCTAssertGreaterThan(scroll.documentVisibleRect.minY, 500)
        XCTAssertNil(arrivalButton())
        if sentReply {
            var sent = rows[90]
            sent.at = rows[0].at + 1
            sent.inInbox = true
            sent.folder = "sent"
            sent.count += 1
            let neighbor = try XCTUnwrap(line(for: rows[89].id, in: content))
            let y = neighbor.convert(NSPoint.zero, to: scroll.contentView).y - scroll.documentVisibleRect.minY
            mail.rows = [sent] + mail.rows.filter { $0.id != sent.id }
            try await ready(waitingFor: "the sent reply to move") {
                content.layoutSubtreeIfNeeded()
                return self.line(for: sent.id, in: content) == nil || self.line(for: rows[0].id, in: content) != nil
            }
            XCTAssertNil(arrivalButton())
            XCTAssertGreaterThan(scroll.documentVisibleRect.minY, 500)
            let after = try XCTUnwrap(line(for: rows[89].id, in: content))
            XCTAssertEqual(after.convert(NSPoint.zero, to: scroll.contentView).y - scroll.documentVisibleRect.minY,
                           y, accuracy: 1)
            XCTAssertEqual(mail.selection, sent.id)
            return
        }
        mail.rows = rows
        try await ready(waitingFor: "New mail in table view") {
            content.layoutSubtreeIfNeeded()
            return arrivalButton()?.bounds.isEmpty == false
        }
        XCTAssertNotNil(line(for: rows[90].id, in: content))
        func reveal() throws {
            let button = try XCTUnwrap(arrivalButton())
            let point = content.convert(NSPoint(x: button.bounds.midX, y: button.bounds.midY), from: button)
            try window.clickContent(point.x, content.isFlipped ? point.y : content.bounds.height - point.y)
        }
        try reveal()
        try await ready(waitingFor: "the new message in table view") {
            content.layoutSubtreeIfNeeded()
            return self.line(for: rows[index].id, in: content) != nil && (arrivalButton() != nil) == anotherAtTop
        }
        if searchBetweenJumps {
            let position = scroll.documentVisibleRect.minY
            try await searchBetweenArrivals(mail, in: content, removing: scroll)
            try await ready(waitingFor: "the original table") {
                content.layoutSubtreeIfNeeded()
                return (self.splitScroll(content)?.documentVisibleRect.minY ?? 0) > 500
            }
            scroll = try XCTUnwrap(splitScroll(content))
            document = try XCTUnwrap(scroll.documentView)
            XCTAssertEqual(scroll.documentVisibleRect.minY, position, accuracy: 1)
            XCTAssertNotNil(line(for: rows[index].id, in: content))
        }
        if anotherAtTop {
            XCTAssertGreaterThan(scroll.documentVisibleRect.minY, 500)
            XCTAssertEqual(mail.selection, rows[90].id)
            XCTAssertTrue(mail.rows[index].unread)
            let next = try XCTUnwrap(arrivalButton())
            let arrival = try XCTUnwrap(line(for: rows[index].id, in: content))
            XCTAssertFalse(next.convert(next.bounds, to: document).intersects(arrival.convert(arrival.bounds, to: document)))
            try reveal()
            try await ready(waitingFor: "the newer message from the other mailbox") {
                content.layoutSubtreeIfNeeded()
                return scroll.documentVisibleRect.minY <= 1 && arrivalButton() == nil
            }
            XCTAssertEqual(mail.selection, rows[90].id)
            XCTAssertTrue(mail.rows[0].unread)
            if searchBetweenJumps {
                try await searchBetweenArrivals(mail, in: content, removing: scroll, afterLastJump: true)
            }
            return
        }
        if index == 0 { XCTAssertLessThanOrEqual(scroll.documentVisibleRect.minY, 1) }
        else { XCTAssertGreaterThan(scroll.documentVisibleRect.minY, 500) }
        XCTAssertEqual(mail.selection, rows[90].id)
        XCTAssertTrue(mail.rows[index].unread)
    }

    func testSplitSearchKeepsLaterMatchesInViewWhenTheFirstOneChanges() async throws {
        let mail = Workspace()
        let rows = splitRows()
        mail.rows = rows
        mail.loading = false
        weak var laterMatch: NSView?
        let marker = AnyView(RowMarker { laterMatch = $0 })
        let window = splitInbox(mail, marker: (rows[23].id, marker))
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)
        try await settledList(in: host, waitingFor: "the top of the Inbox") { list in
            list.documentVisibleRect.minY <= 1 && (list.documentView?.bounds.height ?? 0) > 5000
        }
        let scroll = try XCTUnwrap(splitScroll(host))
        let inboxHeight = try XCTUnwrap(scroll.documentView?.bounds.height)
        func matchVisible() -> Bool {
            guard let row = laterMatch, row.window === window, row.enclosingScrollView === scroll,
                  row.bounds.height > 0 else { return false }
            let clip = scroll.contentView
            return clip.bounds.intersects(row.convert(row.bounds, to: clip))
        }
        mail.search("Print")
        mail.rows = Array(rows.dropFirst(12))
        try await settledList(in: host, waitingFor: "the top of the results") { list in
            guard let height = list.documentView?.bounds.height else { return false }
            return list === scroll && list.documentVisibleRect.minY <= 1 && height > 5000 && height != inboxHeight
        }
        scroll.pageDown(nil)
        try await settledList(in: host, waitingFor: "the next page") { list in
            list === scroll && list.documentVisibleRect.minY > list.bounds.height * 0.8 && matchVisible()
        }
        let resultsHeight = try XCTUnwrap(scroll.documentView?.bounds.height)
        mail.rows.removeFirst()
        try await settledList(in: host, waitingFor: "the list without the first result") { list in
            guard let height = list.documentView?.bounds.height else { return false }
            return list === scroll && height > 5000 && height != resultsHeight
        }
        XCTAssertGreaterThan(scroll.documentVisibleRect.minY, scroll.bounds.height / 2)
        XCTAssertTrue(matchVisible(), "Removing the first match must not displace the one being read")
        XCTAssertNil(mail.selection)
    }

    func testSplitListStartsAtTheFirstSearchResultBeforeSelection() async throws {
        let mail = Workspace()
        let rows = splitRows()
        mail.rows = rows
        mail.loading = false
        mail.selection = rows[90].id
        let window = splitInbox(mail)
        defer { window.close() }
        let host = try XCTUnwrap(window.contentView)
        try await ready(waitingFor: "a conversation far down the inbox") {
            host.layoutSubtreeIfNeeded()
            return (self.splitScroll(host)?.documentVisibleRect.minY ?? 0) > host.bounds.height * 3
        }
        let scroll = try XCTUnwrap(splitScroll(host))
        mail.query = "Print"
        mail.fetching = true
        mail.selection = nil
        mail.rows = []
        try await ready(waitingFor: "the previous page to clear") {
            host.layoutSubtreeIfNeeded()
            return scroll.documentView?.bounds.height == 0
        }
        // The old selection is still present, but it is far from the best match.
        mail.rows = Array(rows.dropFirst(40))
        mail.fetching = false
        try await ready(waitingFor: "a fresh search at the top") {
            host.layoutSubtreeIfNeeded()
            return (scroll.documentView?.bounds.height ?? 0) > host.bounds.height * 3
                && abs(scroll.documentVisibleRect.minY) <= 1
        }
        XCTAssertNil(mail.selection)
    }

    func testSplitListLoadsOlderMailWithoutMovingTheSelection() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let page = mail.rows.map(\.id)
        let first = try XCTUnwrap(page.first)
        XCTAssertGreaterThan(page.count, 1)
        mail.rows = Array(mail.rows.prefix(1))
        mail.selection = first
        mail.more = true
        let window = splitInbox(mail)
        defer { window.close() }
        try await ready(waitingFor: "the older conversations to load") {
            !mail.fetching && !mail.more && mail.rows.count > 1
        }
        XCTAssertEqual(mail.rows.map(\.id), page)
        XCTAssertEqual(mail.selection, first)
        mail.step(1)
        XCTAssertEqual(mail.selection, page.dropFirst().first)
        mail.step(-1)
        XCTAssertEqual(mail.selection, first)
        await mail.engine?.shutdown()
    }

    func testUnseenInboxChangesShareOneDeadlineAndReconcileTheLastPage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        let selected = try XCTUnwrap(mail.selection)
        let hidden = try XCTUnwrap(mail.rows.last { $0.id != selected })
        mail.rows.removeAll { $0.id == hidden.id }
        mail.more = true
        let _: MailReceipt = try await engine.call(
            .init(op: "mutate", keys: [hidden.id], action: .star(!hidden.starred)), lane: .write)
        let requested = try await mail.applyChanges()
        XCTAssertTrue(requested)
        let first = try XCTUnwrap(mail.pendingInboxRefresh)
        for version in 1...20 {
            let key = MailKey(accountId: selected.accountId, threadId: "older-\(version)")
            mail.refreshInbox(after: MailChange(keys: [key], version: UInt64(version), reset: false))
        }
        XCTAssertFalse(mail.fetching)
        XCTAssertEqual(first, mail.pendingInboxRefresh)
        await first.value
        try await ready { !mail.fetching }
        XCTAssertNil(mail.pendingInboxRefresh)
        XCTAssertEqual(mail.rows.first { $0.id == hidden.id }?.starred, !hidden.starred)
        XCTAssertEqual(mail.selection, selected)
        let repeated = try await mail.applyChanges()
        XCTAssertFalse(repeated)
        await engine.shutdown()
    }

    func testVisibleChangesAndSearchSupersedeAnOlderInboxRefresh() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let selected = try XCTUnwrap(mail.selection)
        let neighbor = try XCTUnwrap(mail.rows.first { $0.id != selected })
        let hidden = MailKey(accountId: selected.accountId, threadId: "older")
        let older = MailChange(keys: [hidden], version: 1, reset: false)
        for change in [MailChange(keys: [selected], version: 2, reset: false),
                       MailChange(keys: [hidden, neighbor.id], version: 3, reset: false),
                       MailChange(keys: [], version: 4, reset: true)] {
            mail.more = true
            mail.refreshInbox(after: older)
            let delayed = try XCTUnwrap(mail.pendingInboxRefresh)
            mail.refreshInbox(after: change)
            XCTAssertTrue(mail.fetching)
            XCTAssertTrue(delayed.isCancelled)
            XCTAssertNil(mail.pendingInboxRefresh)
            try await ready { !mail.fetching }
        }
        mail.more = true
        mail.refreshInbox(after: older)
        let delayed = try XCTUnwrap(mail.pendingInboxRefresh)
        mail.search("filing renewal")
        XCTAssertTrue(delayed.isCancelled)
        await delayed.value
        try await ready { !mail.fetching && mail.messages.last?.threadId == "renewal" }
        XCTAssertNil(mail.pendingInboxRefresh)
        XCTAssertEqual(mail.query, "filing renewal")
        await mail.engine?.shutdown()
    }

    func testAListRefreshCannotConsumeTheChangeForAnOpenConversation() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        mail.readSelection()
        let expected = !mail.messages.contains(where: \.starred)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .star(expected)), lane: .write)
        mail.reload()
        try await ready { !mail.fetching && mail.selectedRow?.starred == expected }
        let requested = try await mail.applyChanges()
        XCTAssertTrue(requested)
        try await ready { !mail.fetching && !mail.messages.isEmpty && mail.messages.contains(where: \.starred) == expected }
        XCTAssertTrue(mail.readerPresented)
        XCTAssertEqual(mail.selection, key)
        XCTAssertTrue(mail.messages.allSatisfy { $0.accountId == key.accountId && $0.threadId == key.threadId })
        let repeated = try await mail.applyChanges()
        XCTAssertFalse(repeated)
        XCTAssertFalse(mail.fetching, "A second poll should not reload the same change")
        await engine.shutdown()
    }

    func testLocalSearchCoversOnlyRefreshesBeforeItsFirstListRead() async throws {
        let window = MailWindow(accountId: "work", view: .inbox, query: "renewal", visible: 60, adding: nil)
        let page = MailPage(rows: [], more: false, incomplete: false, offline: false, version: 1)
        let debouncing = LocalSearchRead()
        debouncing.invalidate()
        debouncing.invalidate()
        _ = try await debouncing.load(window) { request in
            XCTAssertEqual(request.op, "list")
            XCTAssertEqual(request.offset, 0)
            return page
        }
        XCTAssertFalse(debouncing.needsReload)

        let reading = LocalSearchRead()
        reading.invalidate()
        _ = try await reading.load(window) { _ in
            reading.invalidate()
            return page
        }
        XCTAssertTrue(reading.needsReload)
    }

    func testFailedLocalSearchKeepsTheRefreshRequestedDuringDebounce() async throws {
        let window = MailWindow(accountId: "work", view: .inbox, query: "renewal", visible: 60, adding: nil)
        let search = LocalSearchRead()
        search.invalidate()
        do {
            _ = try await search.load(window) { _ in throw MailFailure(code: "storage") }
            XCTFail("Expected the list read to fail")
        } catch let error as MailFailure {
            XCTAssertEqual(error.code, "storage")
        }
        XCTAssertTrue(search.needsReload)
    }

    func testForegroundSearchSurvivesAConcurrentChangeAndAccountSwitch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let key = try XCTUnwrap(mail.selection)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .star(true)), lane: .write)
        mail.search("filing renewal")
        try await mail.applyChanges()
        try await ready { !mail.fetching && mail.rows.count == 1 }
        XCTAssertEqual(mail.selectedRow?.threadId, "renewal")
        mail.search("ceramics")
        mail.navigate(.inbox, account: "work")
        try await ready { !mail.fetching && mail.messages.first?.accountId == "work" }
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        XCTAssertEqual(mail.selection, key)
        XCTAssertNil(mail.failure)
        await engine.shutdown()
    }

    func testPreparingOneMailboxAndPausingKeepsTheDraftUntouched() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = MailKey(accountId: "work", threadId: "launch")
        mail.open(key)
        try await ready { mail.messages.last?.threadId == key.threadId }
        XCTAssertTrue(mail.preparingMailboxes.isEmpty)
        try await mail.setLocal(true, for: "work")
        var rules = PredraftSettings(enabled: true, paused: false, dailyLimit: 1, excludedSenders: [])
        try await mail.updatePreparation(rules, for: "work")
        try await ready { mail.preparedReplies[key] != nil }
        XCTAssertEqual(Set(mail.preparedReplies.keys), [key])
        let proposal = try XCTUnwrap(mail.preparedReplies[key]?.proposalId)
        rules.paused = true
        try await mail.updatePreparation(rules, for: "work")
        XCTAssertTrue(mail.preparingMailboxes.isEmpty)
        XCTAssertTrue(mail.preparedReplies.isEmpty)
        let saved = try await mail.preparation(for: "work")
        XCTAssertEqual(saved, rules)
        rules.paused = false
        rules.excludedSenders = ["northwind.example"]
        try await mail.updatePreparation(rules, for: "work")
        await mail.preparationTask?.value
        XCTAssertNil(mail.preparedReplies[key])
        rules.excludedSenders = []
        try await mail.updatePreparation(rules, for: "work")
        try await ready { mail.preparedReplies[key]?.proposalId == proposal }
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        XCTAssertEqual(session.prepared?.proposalId, proposal)
        XCTAssertEqual(session.draft.to, "theo@northwind.example")
        XCTAssertEqual(session.sender, "alex@northwind.example")
        XCTAssertNotEqual(session.draft.body, session.prepared?.text)
        XCTAssertFalse(mail.enabledAI.contains("personal"))
        await mail.engine?.shutdown()
    }

    func testGeneralSettingsEditCurrentSidebarAndUndoDelayWithoutInboxFocus() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let suite = "Spoke.SettingsTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 520),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.isRestorable = false
        defer { window.close() }
        mail.sheet = .options
        var controls: [String: CGRect] = [:]
        func present() async throws {
            controls = [:]
            window.contentView = NSHostingView(rootView: SettingsPane().environment(mail)
                .defaultAppStorage(settings)
                .coordinateSpace(name: "contentWindow")
                .onPreferenceChange(DesktopControlBounds.self) { frames in
                    MainActor.assumeIsolated { controls = frames }
                })
            window.orderForLayout()
            try await ready(waitingFor: "General settings layout") {
                guard let frame = controls["settings.contact"], let content = window.contentView else { return false }
                return frame.width >= 33 && frame.height >= 19 && content.bounds.contains(frame)
            }
        }
        func click(_ identifier: String) throws {
            let frame = try XCTUnwrap(controls[identifier])
            XCTAssertFalse(frame.isEmpty)
            let x = identifier == "settings.contact" ? frame.maxX - 16 : frame.midX
            try window.clickContent(x, frame.midY)
        }
        try await present()
        try click("settings.contact")
        try await ready(waitingFor: "contact sidebar hidden") { settings.object(forKey: "showContactSidebar") as? Bool == false }
        mail.contactLayout = .narrowSplit
        try await present()
        try click("settings.contact")
        try await ready(waitingFor: "contact sidebar in split view") { settings.bool(forKey: "showContactInNarrowSplit") }
        XCTAssertFalse(settings.bool(forKey: "showContactSidebar"))
        try click("settings.undoSend.30")
        try await ready(waitingFor: "30-second undo") { settings.integer(forKey: UndoSendDelay.preference) == 30 }
        try await present()
        try click("settings.undoSend.5")
        try await ready(waitingFor: "5-second undo") { settings.integer(forKey: UndoSendDelay.preference) == 5 }
        await engine.shutdown()
    }

    func testDeliverySettingsCancelAndSaveInPlace() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        let personal = try XCTUnwrap(mail.accounts.first(where: { $0.id == "personal" }))
        let before = try await DeliveryTracking.status(engine, account: work)
        let untouched = try await DeliveryTracking.status(engine, account: personal)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 520),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.isRestorable = false
        mail.sheet = .options
        window.contentView = NSHostingView(rootView: SettingsPane().environment(mail))
        window.orderForLayout()
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(150))
        try window.clickContent(65, 180) // Delivery
        try await Task.sleep(for: .milliseconds(280))
        try window.clickContent(650, 130, tracksMouse: true) // Request read receipts
        try await Task.sleep(for: .milliseconds(100))
        try window.clickContent(65, 73) // The page cannot change mid-edit.
        try window.clickContent(579, 493) // Cancel
        try await Task.sleep(for: .milliseconds(100))
        let cancelled = try await DeliveryTracking.status(engine, account: work)
        XCTAssertEqual(cancelled, before)
        try window.clickContent(650, 130, tracksMouse: true)
        try await Task.sleep(for: .milliseconds(100))
        try window.clickContent(645, 493) // Save
        var after = before
        let deadline = ContinuousClock.now.advanced(by: .seconds(2))
        while !after.receipt && ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(30))
            after = try await DeliveryTracking.status(engine, account: work)
        }
        XCTAssertTrue(after.receipt)
        XCTAssertFalse(after.pixel)
        XCTAssertNil(after.origin)
        let other = try await DeliveryTracking.status(engine, account: personal)
        XCTAssertEqual(other, untouched)
        XCTAssertEqual(mail.sheet, .options)
        XCTAssertNil(window.attachedSheet)
        await engine.shutdown()
    }

    func testDeliveryPreferencesStayOnOneMailboxAndDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        let personal = try XCTUnwrap(mail.accounts.first(where: { $0.id == "personal" }))
        let root = "https://images.example.org"
        let before = try await DeliveryTracking.status(engine, account: work)
        XCTAssertFalse(before.pixel || before.receipt)
        do {
            _ = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: root,
                                                pixel: true, receipt: false, confirmed: false)
            XCTFail("Settings require approval")
        } catch let error as MailFailure { XCTAssertEqual(error.code, "denied") }
        let settings = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: root,
                                                      pixel: true, receipt: false, confirmed: true)
        XCTAssertTrue(settings.pixel && settings.sample)
        let other = try await DeliveryTracking.status(engine, account: personal)
        XCTAssertNil(other.origin)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let editor = try XCTUnwrap(mail.editor)
        let choice = try await DeliveryTracking.save(engine, account: work, draft: editor.id, origin: root,
                                                    pixel: false, receipt: true, confirmed: false)
        XCTAssertTrue(choice.receipt && !choice.pixel)
        try await editor.flush()
        let restored = try await DeliveryTracking.status(engine, account: work, draft: editor.id)
        XCTAssertEqual(restored, choice)
        let baseline = try await DeliveryTracking.status(engine, account: work)
        XCTAssertEqual(baseline, settings)
        let history = try await DeliveryTracking.events(engine, account: work)
        XCTAssertTrue(history.isEmpty)
        let disconnected = try await DeliveryTracking.save(engine, account: work, draft: nil, origin: nil,
                                                           pixel: false, receipt: true, confirmed: true)
        XCTAssertNil(disconnected.origin)
        XCTAssertTrue(disconnected.receipt)
        let receiptOnly = try await DeliveryTracking.save(engine, account: work, draft: editor.id, origin: nil,
                                                          pixel: false, receipt: true, confirmed: false)
        XCTAssertEqual(disconnected, receiptOnly)
        await engine.shutdown()
    }

    func testRuleDescribesWhatMustMatchBeforeSaving() {
        var rule = LocalRule(label: "Receipts", subject: "   ")
        XCTAssertFalse(rule.canSave)
        XCTAssertTrue(rule.summary.isEmpty)
        rule.subject = "receipt"
        XCTAssertTrue(rule.canSave)
        XCTAssertEqual(rule.summary, "Subject contains “receipt”")
        rule.domain = "paper.example"
        rule.recipient = "studio@example.com"
        rule.hasAttachment = false
        XCTAssertEqual(rule.summary, "From @paper.example · To or Cc studio@example.com · Subject contains “receipt” · No files")
        rule.sender = "sales@paper.example"
        XCTAssertFalse(rule.canSave)
        rule.domain = nil
        XCTAssertTrue(rule.canSave)
        XCTAssertTrue(rule.summary.hasPrefix("From sales@paper.example · "))
    }

    func testLocalLabelsAndInboxHistoryAreBoundToWork() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        let rule = LocalRule(label: "Studio", enabled: true, domain: "paper.example")
        try await engine.extensionPerform(Labels.Request(accountId: work.id, action: .save, rule: rule))
        let result: Labels.Index = try await engine.extensionCall(Labels.Request(accountId: work.id, action: .list))
        XCTAssertEqual(result.rules.first?.label, "Studio")
        let preview: Labels.Preview = try await engine.extensionCall(Labels.Request(accountId: work.id, action: .preview, rule: rule))
        XCTAssertTrue(preview.matches.contains(where: { $0.messageId == "q2" }))
        let applied: Labels.Applied = try await engine.extensionCall(
            Labels.Request(accountId: work.id, action: .apply, rule: rule, messageIds: ["q2"]), lane: .write)
        XCTAssertEqual(applied.count, 1)
        let hits: MailPage = try await engine.call(.init(op: "list", view: .all, query: "label:Studio"))
        XCTAssertEqual(hits.rows.map(\.id), [MailKey(accountId: "work", threadId: "quote")])
        try await engine.extensionPerform(Labels.Request(accountId: work.id, action: .undo, receipt: applied.receipt))
        let isEmpty: MailPage = try await engine.call(.init(op: "list", view: .all, query: "label:Studio"))
        XCTAssertTrue(isEmpty.rows.isEmpty)
        let before = try await InboxHistory.fetch(engine, accountId: work.id)
        let workKeys = mail.rows.filter { $0.accountId == work.id }.map(\.id)
        XCTAssertEqual(workKeys.count, before.inboxCount)
        let receipt: MailReceipt = try await engine.call(.init(op: "mutate", keys: workKeys, action: .archive), lane: .write)
        let after = try await InboxHistory.fetch(engine, accountId: work.id)
        let personal = try await InboxHistory.fetch(engine, accountId: "personal")
        XCTAssertTrue(after.complete && after.today && after.milestones.first?.earned == true)
        XCTAssertEqual(personal.days, 0)
        try await engine.perform(.init(op: "undo", receipt: receipt.receipt))
        let restored = try await InboxHistory.fetch(engine, accountId: work.id)
        XCTAssertEqual(restored.days, 0)
        XCTAssertEqual(restored.inboxCount, before.inboxCount)
        await engine.shutdown()
    }

    func testOnDeviceReviewUsesTheCorrectionAndNeverMutatesTheDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        try await mail.allowDevice(true, for: "work")
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        let original = session.draft
        let writer = DeviceWriting(engine: engine, account: "work", model: DeviceModel(check: { nil }) { input, emit in
            XCTAssertTrue(input.prompt.contains("650"))
            XCTAssertFalse(input.prompt.contains("alex@harbor.example"))
            try emit("Does")
            try emit("Does USD 650 include shipping?")
        })
        let request = SuggestionRequest(draft: original, threadVersion: nil, action: .write, instruction: "Ask about shipping")
        let stream = try writer.propose(request) { session.draft }
        var reviewed = ""
        var sources = [SuggestionSource]()
        for try await event in stream {
            if case let .reviewText(text) = event { reviewed = text }
            if case let .source(source) = event { sources.append(source) }
        }
        let correction = try XCTUnwrap(sources.first { $0.messageId == request.id.uuidString + "/q2" })
        let shown = try XCTUnwrap(writer.source(correction, for: original))
        XCTAssertTrue(shown.excerpt.contains("650"))
        XCTAssertFalse(shown.excerpt.contains("alex@harbor.example"))
        XCTAssertTrue(reviewed.contains("650"))
        XCTAssertEqual(original, session.draft)
        try await writer.check(request.id, snapshot: original, reviewed: MessageBody(original.body).replacingMessage(with: reviewed))
        XCTAssertNil(writer.source(correction, for: original))
        XCTAssertEqual(original, session.draft)
        XCTAssertTrue(mail.outbox.isEmpty)
        try await mail.allowDevice(false, for: "work")
        await engine.shutdown()
    }

    func testPaletteFieldAcceptsArrowsAndKeepsEditingLocal() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let original = mail.selection
        mail.sheet = .commands
        let content = NSHostingView(rootView: Palette().environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 510, height: 448),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        func locate(_ view: NSView) -> DesktopSearchInput.Field? {
            if let field = view as? DesktopSearchInput.Field { return field }
            for child in view.subviews {
                if let field = locate(child) { return field }
            }
            return nil
        }
        try await ready { locate(content)?.currentEditor() != nil }
        let field = try XCTUnwrap(locate(content))
        let editor = try XCTUnwrap(field.currentEditor() as? NSTextView)
        let handler = try XCTUnwrap(field.delegate as? DesktopSearchInput.Coordinator)
        XCTAssertFalse(handler.control(field, textView: editor, doCommandBy: #selector(NSResponder.moveLeft(_:))))
        editor.doCommand(by: #selector(NSResponder.moveDown(_:)))
        editor.doCommand(by: #selector(NSResponder.moveUp(_:)))
        XCTAssertEqual(mail.selection, original)
        editor.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        try await ready { mail.editor != nil || mail.sheet != nil }
        XCTAssertNil(mail.sheet)
        let reply = try XCTUnwrap(mail.editor)
        XCTAssertEqual(reply.draft.threadId, original?.threadId)
        XCTAssertEqual(reply.draft.to, "maya@paper.example")
        XCTAssertEqual(reply.draft.accountId, original?.accountId)
    }

    func testInboxPreviewKeepsTheWholeQuantityOrStopsBeforeIt() {
        let font = NSFont.preferredFont(forTextStyle: .subheadline)
        let source = "The new quote is USD 650 for all 400 copies"
        for width in stride(from: CGFloat(56), through: 380, by: 2) {
            let result = InboxPreview.fit(source, font: font, width: width)
            XCTAssertFalse([" 4…", " 40…", " 6…", " 65…"].contains(where: result.hasSuffix), result)
            XCTAssertLessThanOrEqual((result as NSString).size(withAttributes: [.font: font]).width, width + 1, result)
        }
        XCTAssertEqual(InboxPreview.fit(source, font: font, width: 400), source)
        XCTAssertEqual(InboxPreview.fit("1234567890000", font: font, width: 47), "…")
        let width = ("Breakdown. …" as NSString).size(withAttributes: [.font: font]).width
        XCTAssertEqual(InboxPreview.fit("Breakdown. Confirm delivery?", font: font, width: width), "Breakdown…")
        XCTAssertEqual(InboxPreview.fit("Your intercontinental flight", font: font, width: 82, inline: true), "")
        XCTAssertEqual(InboxPreview.fit("Yes.", font: font, width: 82, inline: true), "Yes.")
    }

    func testInboxClockLeavesRoomForTheWholeTime() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        let font = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .regular)
        for locale in ["en_US", "en_GB", "zh_TW", "ko_KR"] {
            let column = ConversationLine.ClockColumn(locale: Locale(identifier: locale), calendar: calendar)
            for hour in 0..<24 {
                let instant = Date(timeIntervalSince1970: Double(hour * 3600 + 59 * 60))
                let text = instant.formatted(column.format)
                let width = (text as NSString).size(withAttributes: [.font: font]).width
                XCTAssertGreaterThanOrEqual(column.width, width, "\(locale) \(text)")
            }
        }
    }

    func testUnifiedInboxLabelsStayVisibleBeforeSelectionAndAcrossPages() {
        let work = MailAccount(id: "work", provider: .imap, email: "alex@northwind.example",
                               name: "Alex", aliases: [], signature: "", sample: true)
        let home = MailAccount(id: "personal", provider: .imap, email: "alex@harbor.example",
                               name: "Alex", aliases: [], signature: "", sample: true)
        let accounts = [work, home]
        XCTAssertEqual(MailAccount.rowLabels(accounts, selectedAccount: nil),
                       ["work": "Work", "personal": "Personal"])
        XCTAssertTrue(MailAccount.rowLabels(accounts, selectedAccount: work.id).isEmpty)
        XCTAssertTrue(MailAccount.rowLabels([home], selectedAccount: nil).isEmpty)
    }

    func testInboxAndReaderColumnsLeaveRoomForSubjectAndMailbox() {
        let account = MailAccount(id: "a", provider: .imap, email: "alex@studio.example",
                                  name: "Alex", aliases: [], signature: "", sample: false)
        let other = MailAccount(id: "b", provider: .imap, email: "alex@personal.example",
                                name: "Alex", aliases: [], signature: "", sample: false)
        let accounts = [account, other]
        let marks = MailAccount.inboxMarks(accounts)
        XCTAssertEqual(marks, ["a": "S", "b": "P"])
        XCTAssertTrue(MailAccount.inboxMarks([account]).isEmpty)
        let sameInitial = MailAccount(id: "c", provider: .imap, email: "alex@school.example",
                                      name: "Alex", aliases: [], signature: "", sample: false)
        XCTAssertEqual(MailAccount.inboxMarks(accounts + [sameInitial]), ["a": "1", "b": "P", "c": "3"])
        for width in [CGFloat(540), 660, 795, 910, 1216, 1560, 1900] {
            for identifier in ["en_US", "en_GB", "zh_TW", "ko_KR"] {
                let locale = Locale(identifier: identifier)
                let textWidth = min(ConversationPage.textWidth, width - 2 * (ConversationPage.inset + ConversationPage.margin))
                let editorWidth = min(ConversationPage.width, width - 2 * ConversationPage.margin)
                XCTAssertEqual(editorWidth - 2 * ConversationPage.inset, textWidth)
                XCTAssertGreaterThan(textWidth, 440)

                let single = InboxListColumns(width: width, locale: locale, accountCount: 1)
                let unified = InboxListColumns(width: width, locale: locale, accountCount: marks.count)
                XCTAssertEqual(single.accountWidth, 0)
                XCTAssertEqual(unified.accountWidth, width >= 720 ? 42 : 24)
                XCTAssertEqual(unified.sender, single.sender, "Sender stays aligned as account labels appear")
                XCTAssertEqual(unified.subject - single.subject, unified.accountWidth)
                XCTAssertGreaterThanOrEqual(single.sender, 26)
                XCTAssertLessThanOrEqual(unified.leading + unified.sender, 62)
                XCTAssertGreaterThanOrEqual(unified.senderWidth, 112)
                XCTAssertGreaterThan(unified.subject, unified.sender + unified.senderWidth)
                let content = width - unified.leading - unified.trailing
                let time = unified.time(in: content)
                XCTAssertEqual(time + unified.clock.width, content)
                XCTAssertEqual(time, single.time(in: content))
                let end = unified.textEnd(in: content, starred: true, attachment: true, tools: false)
                XCTAssertEqual(time - end, 2 * InboxListColumns.iconSlot + 12)
                let withClock = unified.textEnd(in: content, starred: true, attachment: true, tools: false, queuedReply: true)
                XCTAssertEqual(end - withClock, InboxListColumns.iconSlot)
                XCTAssertGreaterThan(withClock, unified.subject)
                XCTAssertGreaterThan(end - unified.subject, width >= 795 ? 425 : 210)
                let actions = unified.hoverActions(in: content)
                XCTAssertEqual(actions.upperBound, content)
                XCTAssertEqual(actions, single.hoverActions(in: content))
                let filing: CGFloat = content >= 720 ? 94 : InboxListColumns.toolWidth
                XCTAssertEqual(actions.upperBound - actions.lowerBound, InboxListColumns.toolWidth * 3 + filing)
                XCTAssertLessThanOrEqual(unified.time(in: content - filing) + unified.clock.width, content - filing)
                let hoveredEnd = unified.textEnd(in: content, starred: true, attachment: true, tools: true)
                XCTAssertLessThan(hoveredEnd, actions.lowerBound)
                XCTAssertGreaterThan(hoveredEnd - unified.subject, 200)
            }
        }
    }

    func testUnifiedLabelsResolveSharedDomainsAndNames() {
        func real(_ key: String, _ email: String) -> MailAccount {
            MailAccount(id: key, provider: .imap, email: email, name: "Alex", aliases: [], signature: "", sample: false)
        }
        let accounts = [real("a", "billing@studio.test"), real("b", "news@STUDIO.test"),
                        real("c", "billing@museum.test"), real("d", "notes@news")]
        XCTAssertEqual(MailAccount.inboxLabels(accounts),
                       ["a": "billing@studio.test", "b": "news@STUDIO.test", "c": "museum.test", "d": "notes@news"])
    }

    func testReusedInboxControlKeepsTheRightAccountAndAccessibilityActions() throws {
        let button = ConversationLine.RowButton(frame: NSRect(x: 0, y: 0, width: 800, height: 32))
        let columns = InboxListColumns(width: 800, locale: Locale(identifier: "en_US"), accountCount: 2)
        var invoked: [String] = []
        func display(_ account: String, marked: Bool) {
            let row = MailRow(accountId: account, threadId: "quote", sender: "Maya", subject: "Estimate",
                              preview: "USD 650", at: 1, unread: !marked, starred: false, count: 1,
                              hasAttachments: false, category: "", reason: "", folder: "inbox")
            button.show(ConversationLine(
                content: .init(row: row, columns: columns, time: "09:41", account: account,
                               showTools: false, showCheckbox: marked),
                title: "Maya, Estimate, " + account, status: marked ? "" : "Unread", help: account,
                selected: false, marked: marked, open: { invoked.append(account + " open") },
                mark: { invoked.append(account + " mark") }, run: { invoked.append(account + " " + $0.rawValue) }))
        }
        display("work", marked: false)
        let previous = try XCTUnwrap(button.accessibilityCustomActions())
        XCTAssertEqual(previous.map(\.name), ["Select", "Done", "Mark read", "Star", "Snooze"])
        XCTAssertEqual(button.accessibilityValueDescription(), "Unread")
        display("work", marked: true)
        XCTAssertEqual(previous[0].handler?(), false)
        XCTAssertEqual(previous[2].handler?(), false)
        let previousMailbox = try XCTUnwrap(button.accessibilityCustomActions())
        display("personal", marked: true)
        XCTAssertEqual(previousMailbox[1].handler?(), false)
        XCTAssertEqual(button.accessibilityIdentifier(), "thread.personal.quote")
        XCTAssertEqual(button.accessibilityLabel(), "Maya, Estimate, personal")
        XCTAssertEqual(button.line.content?.account, "personal")
        XCTAssertEqual(button.toolTip, "personal")
        XCTAssertTrue(button.isAccessibilitySelected())
        XCTAssertEqual(previous.first?.handler?(), false)
        let actions = try XCTUnwrap(button.accessibilityCustomActions())
        XCTAssertEqual(actions.map(\.name), ["Deselect", "Done", "Mark unread", "Star", "Snooze"])
        for action in actions { XCTAssertEqual(action.handler?(), true) }
        button.performClick(nil)
        XCTAssertEqual(invoked, ["personal mark", "personal archive", "personal read", "personal star", "personal snooze", "personal open"])
    }

    func testReusedInboxControlReplacesDoneWithRestoreAndInvalidatesStaleActions() throws {
        let button = ConversationLine.RowButton(frame: NSRect(x: 0, y: 0, width: 800, height: 32))
        let columns = InboxListColumns(width: 800, locale: Locale(identifier: "en_US"), accountCount: 1)
        var row = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                          preview: "", at: 1, unread: true, starred: false, count: 2,
                          hasAttachments: false, category: "", reason: "", folder: "sent", inInbox: true)
        var invoked: [SwipeCommand] = []
        func display(restore: Bool = false, enabled: Bool = true) {
            button.show(ConversationLine(
                content: .init(row: row, columns: columns, time: "09:41", account: "Work",
                               showTools: false, showCheckbox: false),
                title: "Maya, Estimate", status: "Unread", help: "Work",
                selected: true, marked: false, open: {}, mark: {}, run: { invoked.append($0) },
                offersMoveToInbox: restore, filingEnabled: enabled))
        }
        display()
        let inboxActions = try XCTUnwrap(button.accessibilityCustomActions())
        let done = try XCTUnwrap(inboxActions.first { $0.name == "Done" })
        row.inInbox = false
        display(restore: true)
        XCTAssertEqual(done.handler?(), false)
        let doneActions = try XCTUnwrap(button.accessibilityCustomActions())
        XCTAssertFalse(doneActions.contains { $0.name == "Done" })
        let restore = try XCTUnwrap(doneActions.first { $0.name == "Move to Inbox" })
        XCTAssertEqual(restore.handler?(), true)
        XCTAssertEqual(invoked, [.moveToInbox])
        display(restore: true, enabled: false)
        XCTAssertEqual(restore.handler?(), false)
        XCTAssertFalse(try XCTUnwrap(button.accessibilityCustomActions()).contains { $0.name == "Move to Inbox" })
        display()
        XCTAssertFalse(try XCTUnwrap(button.accessibilityCustomActions()).contains { ["Done", "Move to Inbox"].contains($0.name) })
        row.inInbox = true
        display(enabled: false)
        XCTAssertFalse(try XCTUnwrap(button.accessibilityCustomActions()).contains { $0.name == "Done" })
        display()
        XCTAssertTrue(try XCTUnwrap(button.accessibilityCustomActions()).contains { $0.name == "Done" })
    }

    func testReusedConversationLineOnlyDrawsTheCurrentPreview() throws {
        let columns = InboxListColumns(width: 635, locale: Locale(identifier: "en_US"), accountCount: 1)
        let line = ConversationLine.Line(frame: .zero)
        let first = String(repeating: "Earlier quote 800. ", count: 9)
        let second = String(repeating: "Correction 650. ", count: 9)
        func image(_ text: String, width: Int, tools: Bool = false, match: SearchMatch? = nil) throws -> Data {
            var row = MailRow(accountId: "work", threadId: "quote", sender: "Maya", subject: "Estimate",
                              preview: text, at: 1, unread: false, starred: false, count: 1,
                              hasAttachments: false, category: "", reason: "", folder: "inbox")
            row.searchMatch = match
            let height = 32 + (match?.showsLatest(in: row) == true ? Int(InboxLayout.comparisonHeight) : 0)
            line.frame = NSRect(x: 0, y: 0, width: width, height: height)
            line.content = .init(row: row, columns: columns, time: "09:41", account: nil,
                                 showTools: tools, showCheckbox: false)
            let bitmap = try XCTUnwrap(NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height,
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                bytesPerRow: width * 4, bitsPerPixel: 32))
            let graphics = try XCTUnwrap(NSGraphicsContext(bitmapImageRep: bitmap))
            NSGraphicsContext.saveGraphicsState()
            defer { NSGraphicsContext.restoreGraphicsState() }
            NSGraphicsContext.current = graphics
            let canvas = graphics.cgContext
            canvas.clear(line.bounds)
            canvas.translateBy(x: 0, y: line.bounds.height)
            canvas.scaleBy(x: 1, y: -1)
            line.draw(line.bounds)
            return Data(bytes: try XCTUnwrap(bitmap.bitmapData), count: bitmap.bytesPerRow * bitmap.pixelsHigh)
        }
        let original = try image(first, width: 635)
        let corrected = try image(second, width: 635)
        XCTAssertNotEqual(original, corrected)
        let found = SearchMatch(messageId: "q1", at: 0, folder: "sent", earlier: true, field: .body,
                                text: first, highlights: [.init(start: 14, length: 3)])
        let comparison = try image(second, width: 635, match: found)
        XCTAssertNotEqual(try image(first, width: 635, match: found), comparison)
        let revised = SearchMatch(messageId: found.messageId, at: found.at, folder: found.folder, earlier: true,
                                  field: .body, text: "Earlier quote 700.", highlights: found.highlights)
        XCTAssertNotEqual(try image(second, width: 635, match: revised), comparison)
        XCTAssertEqual(try image(second, width: 635, match: found), comparison)
        XCTAssertEqual(try image(second, width: 635), corrected)
        XCTAssertNotEqual(try image("", width: 635), corrected)
        let narrow = try image(second, width: 465, tools: true)
        _ = try image(second, width: 765)
        XCTAssertEqual(try image(second, width: 465, tools: true), narrow)
        XCTAssertEqual(try image(first, width: 635), original)
    }

    func testPinnedDateHeadingsRespectRepeatedLocalHour() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(identifier: "America/Los_Angeles"))
        let dates = ["2026-11-02T08:01:00Z", "2026-11-02T07:59:00Z", "2026-11-01T09:30:00Z",
                     "2026-11-01T08:30:00Z", "2026-11-01T06:59:00Z"]
        let rows = try dates.map { date in
            MailRow(accountId: "work", threadId: date, sender: "Lena", subject: "Review", preview: "",
                    at: Int64(try Date(date, strategy: .iso8601).timeIntervalSince1970), unread: true, starred: false,
                    count: 1, hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        let groups = InboxDateGroup.group(rows, calendar: calendar)
        XCTAssertEqual(groups.map { $0.rows.count }, [1, 3, 1])
        XCTAssertEqual(groups.flatMap(\.rows), rows)
    }

    func testComparisonsScrollWithoutCoveringTheirNeighbors() throws {
        let match = SearchMatch(messageId: "old", at: 50, folder: "inbox", earlier: true,
                                field: .body, text: "800", highlights: [.init(start: 0, length: 3)])
        let rows = (0..<7).map { index in
            MailRow(accountId: "work", threadId: String(index), sender: "Maya", subject: "Estimate",
                    preview: "650", at: index < 4 ? 172_800 : 86_400, unread: false, starred: false, count: 2,
                    hasAttachments: false, category: "", reason: "", folder: "inbox",
                    searchMatch: [1, 3, 4, 6].contains(index) ? match : nil)
        }
        let days = InboxDateGroup.group(rows)
        let normal = InboxLayout(days: days, compact: false)
        let small = InboxLayout(days: days, compact: true)
        for layout in [normal, small] {
            var y: CGFloat = 0
            for (day, group) in days.enumerated() {
                XCTAssertEqual(layout.start(day), y)
                y += layout.heading
                for index in group.rows.indices {
                    XCTAssertEqual(layout.origin(of: index, day: day), y)
                    let height = layout.rowHeight + (rows[index].searchMatch == nil ? 0 : InboxLayout.comparisonHeight)
                    XCTAssertEqual(layout.height(of: index), height)
                    let rect = CGRect(x: 0, y: y - layout.heading, width: 1120,
                                      height: height + layout.heading)
                    XCTAssertEqual(layout.visibleRows(day: day, in: rect), index..<(index + 1))
                    let shown = layout.reveal(index, in: CGRect(x: 0, y: 0, width: 1120, height: 146))
                    XCTAssertGreaterThanOrEqual(y, shown + layout.heading)
                    XCTAssertLessThanOrEqual(y + height, shown + 146)
                    y += height
                }
            }
            XCTAssertEqual(layout.height, y)
        }
        // A row that shrinks on refresh stays partly visible, even if its
        // original match was almost entirely above the window.
        var changed = rows
        changed[1].searchMatch = nil
        let next = InboxLayout(days: InboxDateGroup.group(changed), compact: true)
        let view = CGRect(x: 0, y: normal.origin(of: 1, day: 0) - normal.heading + normal.height(of: 1) - 4,
                          width: 780, height: 110)
        let top = try XCTUnwrap(next.anchoredTop(from: normal, in: view))
        XCTAssertLessThan(top + next.heading, next.origin(of: 2, day: 0))
    }

    func testInboxVisibleRowsAndPinnedHeadingsAcrossDayBoundaries() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        var rows = [MailRow]()
        for index in 0..<120 {
            let day: Int = 50 - index / 3
            let timestamp: Int64 = Int64(day) * 86_400
            let row = MailRow(accountId: "work", threadId: String(index), sender: "Lena", subject: "Review",
                              preview: "", at: timestamp, unread: true, starred: false, count: 1,
                              hasAttachments: false, category: "", reason: "", folder: "inbox")
            rows.append(row)
        }
        let days = InboxDateGroup.group(rows, calendar: calendar)
        let narrow = InboxLayout(days: days, compact: true)
        let wide = InboxLayout(days: days, compact: false)
        let deep = CGRect(x: 0, y: narrow.start(37), width: 680, height: 180)
        let adjusted = try XCTUnwrap(wide.anchoredTop(from: narrow, in: deep))
        XCTAssertEqual(wide.origin(of: 111, day: 37) - adjusted, wide.heading)
        let restored = try XCTUnwrap(narrow.anchoredTop(from: wide, in:
            CGRect(x: 0, y: adjusted, width: 1216, height: 180)))
        XCTAssertEqual(restored, deep.minY)
        let covered = CGRect(x: 0, y: 27, width: 680, height: 54)
        XCTAssertEqual(narrow.visibleRows(day: 0, in: covered), 1..<2)
        XCTAssertEqual(narrow.visibleRows(day: 0, in: covered.offsetBy(dx: 0, dy: -0.5)), 0..<2)
        XCTAssertEqual(wide.visibleRows(day: 0, in: covered), 0..<2)
        for compact in [false, true] {
            let layout = InboxLayout(days: days, compact: compact)
            let heading: CGFloat = 27
            let height: CGFloat = compact ? 27 : 40
            let section = heading + 3 * height
            XCTAssertEqual(layout.height, section * 40)
            XCTAssertEqual(layout.day(at: layout.height), days.count)
            XCTAssertEqual(layout.day(at: section * 37 - 0.5), 36)
            XCTAssertEqual(layout.day(at: section * 37), 37)
            var clip = CGRect(x: 0, y: section * 37, width: 800, height: heading)
            XCTAssertTrue(layout.visibleRows(day: 37, in: clip).isEmpty)
            clip.size.height += height
            XCTAssertEqual(layout.visibleRows(day: 37, in: clip), 111..<112)
            clip.origin.y += 0.5
            XCTAssertEqual(layout.visibleRows(day: 37, in: clip), 111..<113)
            clip.size.height = 180
            XCTAssertEqual(layout.reveal(0, in: clip), 0)
            for index in [119, 77, 3, 4, 2, 0] {
                clip.origin.y = layout.reveal(index, in: clip)
                let y = layout.origin(of: index, day: index / 3)
                XCTAssertGreaterThanOrEqual(y - clip.minY, heading)
                XCTAssertLessThanOrEqual(y + height, clip.maxY)
            }
        }
    }

    private func line(for id: MailKey, in view: NSView) -> ConversationLine.Line? {
        if let line = view as? ConversationLine.Line, line.content?.row.id == id { return line }
        for child in view.subviews {
            if let found = line(for: id, in: child) { return found }
        }
        return nil
    }

    private final class InboxTestWindow: NSWindow {
        // A small host display otherwise caps the offscreen window at the visible desktop height.
        var usesFixtureSize = false
        override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect {
            usesFixtureSize ? frameRect : super.constrainFrameRect(frameRect, to: screen)
        }

        var pointer: NSPoint?

        func movePointer(in scroll: NSScrollView, to point: NSPoint) throws {
            pointer = point
            let moved = try XCTUnwrap(NSEvent.mouseEvent(with: .mouseMoved, location: point,
                modifierFlags: [], timestamp: 0, windowNumber: windowNumber, context: nil,
                eventNumber: 0, clickCount: 0, pressure: 0))
            scroll.mouseMoved(with: moved)
        }

        override var isKeyWindow: Bool { pointer != nil || super.isKeyWindow }
        override var mouseLocationOutsideOfEventStream: NSPoint { pointer ?? NSPoint(x: -1, y: -1) }
    }

    func testDoubleClickOnDoneDoesNotFileTheConversationThatSlidesUp() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 840, height: 440),
                                     styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }

        func click(_ key: MailKey, named label: String, count: Int) async throws {
            try await ready(waitingFor: "conversation row") {
                content.layoutSubtreeIfNeeded()
                return self.line(for: key, in: content) != nil
            }
            let line = try XCTUnwrap(line(for: key, in: content))
            let row = try XCTUnwrap(line.superview?.superview)
            let scroll = try XCTUnwrap(line.enclosingScrollView)
            let target = line.convert(NSPoint(x: line.bounds.maxX - 32, y: line.bounds.midY), to: nil)
            try window.movePointer(in: scroll, to: target)
            let button = try XCTUnwrap(row.subviews.compactMap { $0 as? NSButton }.first { $0.accessibilityLabel() == label })
            XCTAssertEqual(button.title, label == "Mark done" ? "Done" : "Move to Inbox")
            XCTAssertTrue(button.isEnabled)
            XCTAssertTrue(button.bounds.contains(button.convert(target, from: nil)))
            let hit = content.hitTest(content.superview?.convert(target, from: nil) ?? target)
            XCTAssertTrue(hit === button, "Unexpected control under the pointer: \(String(describing: hit))")
            let point = content.convert(target, from: nil)
            try window.clickContent(point.x, content.isFlipped ? point.y : content.bounds.height - point.y,
                                    clickCount: count)
            if count == 1 {
                try await ready(waitingFor: "conversation to leave the current folder") {
                    !mail.fetching && !mail.rows.contains { $0.id == key }
                }
            } else {
                // Check after the button's release animation could have fired the second action.
                try await Task.sleep(for: .milliseconds(180))
            }
            let saved = await mail.waitForEdits()
            XCTAssertTrue(saved)
            try await ready { !mail.fetching }
        }

        let before = mail.rows.map(\.id)
        let filed = try XCTUnwrap(before.first)
        try await click(filed, named: "Mark done", count: 1)
        try await ready(waitingFor: "first archive") { !mail.fetching && mail.rows.first?.id != filed }
        XCTAssertEqual(mail.rows.map(\.id), Array(before.dropFirst()))
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        let next = try XCTUnwrap(mail.rows.first?.id)
        try await click(next, named: "Mark done", count: 2)
        XCTAssertEqual(mail.undo, [receipt])
        XCTAssertEqual(mail.rows.map(\.id), Array(before.dropFirst()))

        mail.navigate(.archive, account: nil)
        try await ready { !mail.fetching && mail.rows.contains { $0.id == filed } }
        try await click(filed, named: "Move to Inbox", count: 1)
        XCTAssertEqual(mail.notice?.message, "Moved to Inbox · Work")
        XCTAssertFalse(mail.rows.contains { $0.id == filed }, "Restore did not remove this row from Done")
        XCTAssertEqual(mail.undo.count, 2)
        mail.navigate(.inbox, account: nil)
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.rows.map(\.id), before)
        await mail.engine?.shutdown()
    }

    func testSwitchingAccountsClearsTheRowBeforeReusingIt() async throws {
        let mail = Workspace()
        func row(_ account: String, sender: String) -> MailRow {
            MailRow(accountId: account, threadId: "shared", sender: sender, subject: sender,
                    preview: sender, at: 1, unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        let work = row("work", sender: "Theo")
        let personal = row("personal", sender: "Maya")
        mail.rows = [work]
        mail.selection = work.id
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 297),
                                     styleMask: [.borderless], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        try await ready { self.line(for: work.id, in: content) != nil }
        let original = try XCTUnwrap(line(for: work.id, in: content))
        let button = try XCTUnwrap(original.superview as? ConversationLine.RowButton)
        let select = try XCTUnwrap(button.accessibilityCustomActions()?.first { $0.name == "Select" })
        let document = try XCTUnwrap(original.enclosingScrollView?.documentView)

        mail.fetching = true
        mail.selection = nil
        mail.rows = []
        try await ready { original.content == nil }
        XCTAssertTrue(button.window === window)
        XCTAssertTrue(button.isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(document.accessibilityChildren()?.isEmpty ?? true)
        XCTAssertNil(original.content)
        XCTAssertNil(button.toolTip)
        XCTAssertFalse(button.isAccessibilitySelected())
        XCTAssertFalse(button.accessibilityLabel()?.contains("Theo") == true)
        XCTAssertFalse(button.accessibilityIdentifier().contains("work"))
        XCTAssertTrue(button.accessibilityCustomActions()?.isEmpty ?? true)
        XCTAssertEqual(select.handler?(), false)

        mail.rows = [personal]
        mail.fetching = false
        try await ready { self.line(for: personal.id, in: content) != nil }
        XCTAssertTrue(line(for: personal.id, in: content) === original)
        XCTAssertFalse(button.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(button.accessibilityIdentifier(), "thread.personal.shared")
        XCTAssertEqual(button.toolTip, "Maya")
        XCTAssertEqual(select.handler?(), false)
        XCTAssertTrue(mail.marked.isEmpty)
        let current = try XCTUnwrap(button.accessibilityCustomActions()?.first { $0.name == "Select" })
        XCTAssertEqual(current.handler?(), true)
        XCTAssertEqual(mail.marked, [personal.id])
    }

    func testStationaryPointerKeepsQuickActionsOnTheRowUnderItAfterScrollAndRefresh() async throws {
        let mail = Workspace()
        let rows = (0..<40).map { index in
            MailRow(accountId: "work", threadId: String(index), sender: "Maya", subject: "Estimate",
                    preview: "650", at: 1, unread: true, starred: false, count: 1,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        mail.query = "estimate"
        mail.rows = rows
        mail.selection = rows[0].id
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 297),
                                     styleMask: [.borderless], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        func rendered(_ predicate: @MainActor () -> Bool) async throws {
            let until = ContinuousClock.now.advanced(by: .seconds(30))
            repeat {
                content.layoutSubtreeIfNeeded()
                if predicate() { return }
                await Task.yield()
            } while ContinuousClock.now < until
            XCTFail("Timed out waiting for inbox rendering")
            throw MailFailure(code: "timeout")
        }
        func actionUnderPointer() throws -> NSButton {
            let point = try XCTUnwrap(window.pointer)
            return try XCTUnwrap(content.hitTest(content.superview?.convert(point, from: nil) ?? point) as? NSButton)
        }
        try await rendered { self.line(for: rows[0].id, in: content) != nil }
        let first = try XCTUnwrap(line(for: rows[0].id, in: content))
        let button = try XCTUnwrap(first.superview as? ConversationLine.RowButton)
        let row = try XCTUnwrap(button.superview)
        let scroll = try XCTUnwrap(first.enclosingScrollView)
        XCTAssertEqual(first.content?.showTools, false)
        XCTAssertEqual(first.content?.showCheckbox, false)
        XCTAssertEqual(first.content?.showFiling, true)
        let donePoint = row.convert(NSPoint(x: button.frame.maxX - 0.5 * InboxListColumns.toolWidth,
                                            y: row.bounds.midY), to: nil)
        let done = try XCTUnwrap(content.hitTest(content.superview?.convert(donePoint, from: nil) ?? donePoint) as? NSButton)
        XCTAssertEqual(done.accessibilityLabel(), "Mark done")
        try window.movePointer(in: scroll, to: donePoint)
        XCTAssertTrue(try actionUnderPointer() === done)
        window.pointer = row.convert(NSPoint(x: button.frame.maxX - 2.5 * InboxListColumns.toolWidth,
                                             y: row.bounds.midY), to: nil)
        try window.movePointer(in: scroll, to: XCTUnwrap(window.pointer))
        XCTAssertEqual(first.content?.showTools, true)
        XCTAssertEqual(try actionUnderPointer().accessibilityLabel(), "Star")

        // No mouse event accompanies scrolling beneath the stationary pointer.
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 27))
        scroll.reflectScrolledClipView(scroll.contentView)
        let next = try XCTUnwrap(line(for: rows[1].id, in: content))
        XCTAssertEqual(first.content?.showTools, false)
        XCTAssertEqual(next.content?.showTools, true)
        XCTAssertTrue(try actionUnderPointer().isDescendant(of: XCTUnwrap(next.superview?.superview)))
        XCTAssertEqual(try actionUnderPointer().accessibilityLabel(), "Star")

        mail.rows[1].starred = true
        try await rendered { next.content?.row.starred == true }
        XCTAssertEqual(try actionUnderPointer().accessibilityLabel(), "Remove star")
        // Move selection without launching a provider read in this isolated table.
        _ = try XCTUnwrap(mail.beginThreadRead(rows[1].id, showMobile: false))
        try await rendered { (next.superview as? NSButton)?.isAccessibilitySelected() == true }
        XCTAssertEqual(mail.selection, rows[1].id)
        XCTAssertEqual(next.content?.showTools, true)
        XCTAssertEqual(try actionUnderPointer().accessibilityLabel(), "Remove star")
        try window.movePointer(in: scroll, to: NSPoint(x: -10, y: -10))
        XCTAssertEqual(next.content?.showTools, false)
        XCTAssertEqual(next.content?.showCheckbox, false)
        XCTAssertEqual(next.content?.showFiling, true)
        XCTAssertEqual(first.content?.showFiling, false)
        XCTAssertEqual(next.content?.row.starred, true)
        XCTAssertEqual(mail.selection, rows[1].id)
    }

    func testVisibleSelectionSurvivesComparisonAndDensityChanges() async throws {
        let mail = Workspace()
        let rows = (0..<40).map { index in
            MailRow(accountId: "work", threadId: String(index), sender: "Maya", subject: "Estimate",
                    preview: "650", at: 1, unread: false, starred: false, count: 2,
                    hasAttachments: false, category: "", reason: "", folder: "inbox")
        }
        mail.query = "estimate"
        mail.rows = rows
        let selected = rows[9].id
        mail.selection = selected
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 297),
                                     styleMask: [.borderless], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        try await ready { self.line(for: selected, in: content) != nil }
        let original = try XCTUnwrap(line(for: selected, in: content))
        let scroll = try XCTUnwrap(original.enclosingScrollView)
        XCTAssertEqual(scroll.contentView.bounds.minY, 0)
        try assertVisible(selected, in: window)

        let match = SearchMatch(messageId: "old", at: 0, folder: "inbox", earlier: true,
                                field: .body, text: "800", highlights: [.init(start: 0, length: 3)])
        mail.rows[4].searchMatch = match
        try await ready { self.line(for: rows[4].id, in: content)?.content?.row.searchMatch != nil }
        XCTAssertEqual(scroll.contentView.bounds.minY, 38)
        try assertVisible(selected, in: window)
        XCTAssertTrue(line(for: selected, in: content) === original)

        content.rootView = ConversationTable(compact: false).environment(mail)
        try await ready { self.line(for: rows[5].id, in: content)?.frame.height == 40 }
        XCTAssertEqual(scroll.contentView.bounds.minY, 38 + 10 * (40 - 27))
        try assertVisible(selected, in: window)
        XCTAssertTrue(line(for: selected, in: content) === original)

        // A temporary Undo strip reduces the viewport without changing the rows.
        let originalHeight = window.frame.height
        let priorTop = scroll.contentView.bounds.minY
        window.setContentSize(NSSize(width: 680, height: originalHeight - 58))
        try await ready { scroll.contentView.bounds.height <= originalHeight - 58 }
        try assertVisible(selected, in: window)
        XCTAssertEqual(scroll.contentView.bounds.minY, priorTop + 58, accuracy: 1)
        window.setContentSize(NSSize(width: 680, height: originalHeight))
        try await ready { scroll.contentView.bounds.height >= originalHeight }
        scroll.contentView.scroll(to: NSPoint(x: 0, y: priorTop))

        // With the last eight points of the selection below the clip, a refresh
        // should leave the first partially visible row exactly where it was.
        let partial = scroll.contentView.bounds.minY - 8
        scroll.contentView.scroll(to: NSPoint(x: 0, y: partial))
        scroll.reflectScrolledClipView(scroll.contentView)
        XCTAssertNotNil(line(for: selected, in: content))
        mail.rows[6].searchMatch = match
        try await ready { self.line(for: rows[6].id, in: content)?.content?.row.searchMatch != nil }
        XCTAssertEqual(scroll.contentView.bounds.minY, partial)
        XCTAssertNil(line(for: selected, in: content))
    }

    func testScrollingRecyclesCoveredButtonsAndSearchUpdatesKeepTheirAnchor() async throws {
        let mail = Workspace()
        let rows = (0..<80).map { index in
            MailRow(accountId: "work", threadId: String(index), sender: "Maya", subject: "Estimate",
                    preview: "", at: 1, unread: true, starred: false, count: 1, hasAttachments: false,
                    category: "", reason: "", folder: "inbox")
        }
        mail.query = "estimate"
        mail.rows = Array(rows.dropFirst())
        mail.selection = rows[10].id
        let content = NSHostingView(rootView: ConversationTable(compact: true).environment(mail))
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 680, height: 297),
                                     styleMask: [.borderless], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        try await ready { self.line(for: rows[1].id, in: content) != nil }
        let first = try XCTUnwrap(line(for: rows[1].id, in: content))
        let scroll = try XCTUnwrap(first.enclosingScrollView)
        // Incoming mail takes precedence over the last visible selection at the top.
        try assertVisible(rows[10].id, in: window)
        mail.rows = rows
        try await ready { self.line(for: rows[0].id, in: content) != nil }
        XCTAssertEqual(scroll.contentView.bounds.minY, 0)
        mail.rows = Array(rows.dropFirst())
        try await ready { self.line(for: rows[0].id, in: content) == nil }

        let row = try XCTUnwrap(first.superview?.superview)
        try window.movePointer(in: scroll, to: row.convert(NSPoint(x: 64, y: row.bounds.midY), to: nil))
        XCTAssertEqual(first.content?.showTools, true)
        func scrollTo(_ top: CGFloat) {
            scroll.contentView.scroll(to: NSPoint(x: 0, y: top))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        scrollTo(27)
        XCTAssertNil(line(for: rows[1].id, in: content))
        XCTAssertTrue(first.isDescendant(of: content))
        XCTAssertNotEqual(first.content?.row.id, rows[1].id)
        XCTAssertEqual(first.content?.showTools, false)
        scrollTo(27 * 30)
        let anchor = try XCTUnwrap(line(for: rows[31].id, in: content))
        mail.rows = rows
        try await ready { scroll.contentView.bounds.minY == 27 * 31 }
        XCTAssertNil(line(for: rows[10].id, in: content))
        XCTAssertTrue(line(for: rows[31].id, in: content) === anchor)
        mail.rows.remove(at: 31)
        try await ready { scroll.contentView.bounds.minY == 27 * 30 }
        XCTAssertNotNil(line(for: rows[32].id, in: content))
        mail.rows = rows
        try await ready { self.line(for: rows[31].id, in: content) != nil }
        XCTAssertEqual(scroll.contentView.bounds.minY, 27 * 30)
        mail.selection = rows[73].id
        try await ready { self.line(for: rows[73].id, in: content) != nil }
        try assertVisible(rows[73].id, in: window)
        mail.query = "estimate updated"
        try await ready { scroll.contentView.bounds.minY == 0 }
        XCTAssertNotNil(line(for: rows[0].id, in: content))
    }

    /// The same scroll view must stay mounted for Back. Hiding its host removes
    /// both the mouse targets and the focus chain while the reader is open.
    func testReaderReturnsToTheCorrectAccountAfterRepeatedOpens() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "reader-test-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        let root = NSHostingView(rootView: DesktopMail().environment(mail).defaultAppStorage(settings))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1024, height: 674),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = root
        window.orderForLayout()
        defer { window.close() }

        func visibleBody(in view: NSView) -> String? {
            if view.isHidden { return nil }
            if let text = view as? LinkedTextView, !text.visibleRect.isEmpty { return text.string }
            for child in view.subviews {
                if let body = visibleBody(in: child) { return body }
            }
            return nil
        }

        let work = MailKey(accountId: "work", threadId: "quote")
        let home = MailKey(accountId: "personal", threadId: "weekend")
        try await ready { self.line(for: work, in: root) != nil }
        for key in [work, home, work, home] {
            mail.open(key)
            mail.readSelection()
            try await ready {
                root.layoutSubtreeIfNeeded()
                guard let message = mail.messages.last, message.threadId == key.threadId,
                      message.accountId == key.accountId else { return false }
                return visibleBody(in: root) == message.body
            }
            XCTAssertTrue(mail.escapeInbox())
            try await ready {
                root.layoutSubtreeIfNeeded()
                return visibleBody(in: root) == nil
            }
        }
        await mail.engine?.shutdown()
    }

    func testVisibleQueueClockFollowsTheOutboxWithoutReselectingTheThread() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let root = NSHostingView(rootView: ConversationTable(compact: false).environment(mail))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 940, height: 600),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = root
        window.orderForLayout()
        defer { window.close() }
        let key = MailKey(accountId: "work", threadId: "quote")
        let peer = MailKey(accountId: "personal", threadId: "weekend")
        try await ready { self.line(for: key, in: root) != nil && self.line(for: peer, in: root) != nil }
        let row = try XCTUnwrap(line(for: key, in: root))
        let button = try XCTUnwrap(row.superview as? ConversationLine.RowButton)
        let selection = mail.selection
        let initial = button.accessibilityValueDescription()
        XCTAssertEqual(row.content?.queuedReply, false)
        func queued(_ account: String, _ ticket: String) -> MailQueue {
            MailQueue(draftId: ticket, accountId: account, subject: "Quote", state: "queued",
                      ticket: ticket, due: 2_000_000_000, threadId: key.threadId)
        }
        let unrelated = queued("personal", "another-mailbox")
        mail.outbox = [unrelated, queued("work", "first"), queued("work", "second")]
        try await ready(waitingFor: "Clock on the original inbox row") { row.content?.queuedReply == true }
        XCTAssertTrue(button.accessibilityValueDescription()?.contains("Reply in Outbox") == true)
        XCTAssertEqual(line(for: peer, in: root)?.content?.queuedReply, false)
        mail.outbox.removeLast()
        window.displayIfNeeded()
        XCTAssertEqual(row.content?.queuedReply, true)
        mail.outbox = [unrelated]
        try await ready(waitingFor: "Clock clears with the last Work reply") { row.content?.queuedReply == false }
        XCTAssertEqual(button.accessibilityValueDescription(), initial)
        XCTAssertEqual(mail.selection, selection)
        XCTAssertTrue(row === line(for: key, in: root))
        await mail.engine?.shutdown()
    }

    func testFullWidthReaderHidesInboxAndKeepsScrollPosition() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "inbox-test-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        let content = NSHostingView(rootView: DesktopMail().environment(mail).defaultAppStorage(settings))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 510),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = content
        window.orderForLayout()
        defer { window.close() }
        let first = try XCTUnwrap(mail.selection)
        try await ready { self.line(for: first, in: content) != nil }
        mail.step(mail.rows.count)
        let last = try XCTUnwrap(mail.rows.last?.id)
        try await ready { self.line(for: last, in: content)?.visibleRect.isEmpty == false }
        let row = try XCTUnwrap(line(for: last, in: content))
        let scroll = try XCTUnwrap(row.enclosingScrollView)
        let position = scroll.contentView.bounds.origin
        XCTAssertFalse(scroll.isHiddenOrHasHiddenAncestor)
        let button = NSButton(title: "Focus probe", target: nil, action: nil)
        row.addSubview(button)
        defer { button.removeFromSuperview() }
        XCTAssertTrue(window.makeFirstResponder(button))
        XCTAssertTrue(window.firstResponder === button)
        mail.readSelection()
        try await ready { scroll.isHiddenOrHasHiddenAncestor }
        XCTAssertTrue(row.isHiddenOrHasHiddenAncestor)
        XCTAssertFalse(window.firstResponder === button)
        if let focus = window.firstResponder as? NSView { XCTAssertFalse(focus.isDescendant(of: scroll)) }
        mail.readerPresented = false
        try await ready { !scroll.isHiddenOrHasHiddenAncestor }
        XCTAssertTrue(line(for: last, in: content)?.enclosingScrollView === scroll)
        XCTAssertEqual(scroll.contentView.bounds.origin, position)
        XCTAssertEqual(mail.selection, last)
        await mail.engine?.shutdown()
    }

    private func assertVisible(_ id: MailKey, in window: NSWindow,
                               file: StaticString = #filePath, line number: UInt = #line) throws {
        let content = try XCTUnwrap(window.contentView, file: file, line: number)
        content.layoutSubtreeIfNeeded()
        let row = try XCTUnwrap(line(for: id, in: content), file: file, line: number)
        let clip = try XCTUnwrap(row.enclosingScrollView?.contentView, file: file, line: number)
        let frame = row.convert(row.bounds, to: clip)
        let top = clip.isFlipped ? frame.minY - clip.bounds.minY : clip.bounds.maxY - frame.maxY
        XCTAssertGreaterThan(frame.height, 0, file: file, line: number)
        XCTAssertGreaterThanOrEqual(top, ConversationTable.headingHeight - 0.5, "Under pinned heading", file: file, line: number)
        XCTAssertLessThanOrEqual(top + frame.height, clip.bounds.height + 0.5, "Clipped below", file: file, line: number)
    }

    private func message(in view: NSView) -> MessageTextView? {
        if let text = view as? MessageTextView { return text }
        for child in view.subviews {
            if let text = message(in: child) { return text }
        }
        return nil
    }

    func testSendAndDoneFromTheReadingPaneReturnsToMailAndUndoRestoresTheReply() async throws {
        try await exerciseReplyShortcut(andDone: true)
    }

    func testCommandReturnSendsWithoutDoneAndOtherReturnCombinationsStayInTheEditor() async throws {
        try await exerciseReplyShortcut(andDone: false)
    }

    func testScheduleAndDoneKeepsTheTimeWhenUndoRestoresTheReply() async throws {
        try await exerciseReplyShortcut(andDone: true, scheduled: true)
    }

    func testScheduleWithoutDoneKeepsTheThreadOpenAndRestoresTheTimeOnCancel() async throws {
        try await exerciseReplyShortcut(andDone: false, scheduled: true, via: .notice)
    }

    func testChangeTimeWithoutDoneKeepsTheOriginalReplyInTheInbox() async throws {
        try await exerciseReplyShortcut(andDone: false, scheduled: true, via: .reader)
    }

    func testScheduledNoticeOpensOutboxAndCancelRestoresTheReply() async throws {
        try await exerciseReplyShortcut(andDone: true, scheduled: true, via: .notice)
    }

    func testScheduledReplyOpensItsTimePickerFromTheReaderWithoutANotice() async throws {
        try await exerciseReplyShortcut(andDone: true, scheduled: true, via: .reader)
    }

    func testCancelSendInTheReaderReopensTheScheduledDraftWithoutASheet() async throws {
        try await exerciseReplyShortcut(andDone: true, scheduled: true, via: .inlineCancel)
    }

    func testClickSendAndDoneAndUndoSendRestoresTheCorrectMailbox() async throws {
        try await exerciseReplyShortcut(andDone: true, via: .buttons)
    }

    private enum ReplyRecovery { case undo, notice, reader, inlineCancel, buttons }

    private func exerciseReplyShortcut(andDone: Bool, scheduled: Bool = false, via path: ReplyRecovery = .undo) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let suite = "Spoke.SendTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(true, forKey: "readerBesideList")
        var controls = [String: CGRect]()
        var sheetControls = [String: CGRect]()
        let observeSheet: @MainActor @Sendable ([String: CGRect]) -> Void = { sheetControls = $0 }
        let observe: @MainActor ([String: CGRect]) -> Void = { controls = $0 }
        let root = NSHostingView(rootView: RootView().environment(mail).defaultAppStorage(settings)
            .environment(\.sheetControlBounds, observeSheet)
            .coordinateSpace(name: "contentWindow")
            .ignoresSafeArea(.container, edges: .top)
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { observe(frames) }
            })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1350, height: 805),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.appearance = NSAppearance(named: .aqua)
        window.contentView = root
        window.orderForLayout()
        defer { window.close() }
        try await ready { mail.showsSplitReader && mail.selection != nil && !mail.messages.isEmpty }
        let origin = try XCTUnwrap(mail.selection)
        let next = try XCTUnwrap(mail.rows.drop(while: { $0.id != origin }).dropFirst().first?.id)
        mail.compose(.reply)
        try await ready { mail.editor != nil && self.message(in: root) != nil }
        let editor = try XCTUnwrap(mail.editor)
        let view = try XCTUnwrap(message(in: root))
        XCTAssertTrue(window.makeFirstResponder(view))
        let reply = "Yes, please go ahead with the revised quote."
        view.insertText(reply, replacementRange: NSRange(location: 0, length: 0))
        try await ready { editor.draft.body.hasPrefix(reply) }
        func pressReturn(_ modifiers: NSEvent.ModifierFlags, repeating: Bool = false) throws -> Bool {
            let event = try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: modifiers,
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                context: nil, characters: "\r", charactersIgnoringModifiers: "\r", isARepeat: repeating, keyCode: 36))
            return window.performKeyEquivalent(with: event)
        }
        if !andDone && !scheduled {
            XCTAssertFalse(try pressReturn(.command, repeating: true))
            XCTAssertFalse(try pressReturn([.command, .option]))
            XCTAssertFalse(try pressReturn([.command, .control]))
            view.setMarkedText("確認", selectedRange: NSRange(location: 2, length: 0),
                               replacementRange: NSRange(location: 0, length: 0))
            XCTAssertTrue(view.hasMarkedText())
            XCTAssertFalse(try pressReturn(.command))
            XCTAssertFalse(try pressReturn([.command, .shift]))
            view.insertText(reply, replacementRange: NSRange(location: 0, length: 2 + reply.utf16.count))
            try await ready { !view.hasMarkedText() && editor.draft.body.hasPrefix(reply) }

            XCTAssertFalse(try pressReturn([.command, .control, .shift]))
            XCTAssertTrue(mail.editor === editor)
            let unchanged: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertTrue(unchanged.isEmpty)
        }
        if scheduled {
            editor.draft.sendAt = Date.now.addingTimeInterval(3600).unixSeconds
            editor.draft.revision += 1
            try await editor.flush()
            if !andDone && path == .notice { try await record(window, "scheduled-reply") }
        }
        let snapshot = editor.draft
        func click(_ id: String) async throws {
            var previous: CGRect?
            try await ready(waitingFor: id) {
                root.layoutSubtreeIfNeeded()
                guard let area = controls[id], !area.isEmpty, root.bounds.contains(area) else { return false }
                defer { previous = area }
                return previous == area
            }
            let rect = try XCTUnwrap(controls[id])
            try window.clickContent(rect.midX, rect.midY)
        }
        if scheduled && path == .notice && !andDone {
            try await click("compose.changeSendTime")
            try await ready(waitingFor: "Change send time") { window.attachedSheet?.isVisible == true }
            let picker = try XCTUnwrap(window.attachedSheet)
            try await record(picker, "reply-time-picker")
            let escape = try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: picker.windowNumber, context: nil, characters: "\u{1B}", charactersIgnoringModifiers: "\u{1B}",
                isARepeat: false, keyCode: 53))
            XCTAssertTrue(picker.performKeyEquivalent(with: escape))
            try await ready(waitingFor: "Return to scheduled reply") { window.attachedSheet == nil }
            XCTAssertEqual(editor.draft.sendAt, snapshot.sendAt)
            let pending: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertTrue(pending.isEmpty)
        }
        if path == .buttons {
            try await record(window, "reply-actions")
            try await click("compose.sendAndDone")
        } else {
            XCTAssertTrue(try pressReturn(andDone ? [.command, .shift] : .command))
        }
        try await ready(waitingFor: "Undo after submitting the reply") { mail.editor == nil && mail.canUndo }
        let notice = try XCTUnwrap(mail.notice)
        XCTAssertGreaterThan(try XCTUnwrap(notice.sendDeadline), ContinuousClock.now)
        XCTAssertTrue(window.sheets.isEmpty)
        if andDone {
            try await ready(waitingFor: "Next conversation and the original subject on Undo") {
                mail.selection == next && !mail.messages.isEmpty && mail.sendDetails(for: notice.receipt ?? "", previews: true) != nil
            }
            XCTAssertNotEqual(origin.accountId, next.accountId)
            let receipt = try XCTUnwrap(notice.receipt)
            let details = try XCTUnwrap(mail.sendDetails(for: receipt, previews: true))
            XCTAssertEqual(details.subject, "Work · \(snapshot.subject)")
            XCTAssertEqual(details.recipient, "To " + snapshot.to)
            XCTAssertNil(mail.sendDetails(for: receipt, previews: false))
            XCTAssertNil(mail.sendDetails(for: "another receipt", previews: true))
        } else {
            XCTAssertEqual(mail.selection, origin)
        }
        if scheduled {
            let scheduledDate = Date(timeIntervalSince1970: Double(try XCTUnwrap(snapshot.sendAt)))
            let title = "Scheduled · \(scheduledDate.deliveryTime(relativeTo: .now))"
            XCTAssertEqual(notice.message, andDone ? "\(title) · Done after sending" : title)
            let outbox: [MailQueue] = try await engine.call(.init(op: "outbox"))
            XCTAssertEqual(outbox.map(\.due), [try XCTUnwrap(snapshot.sendAt)])
            XCTAssertTrue(notice.scheduled)
            let key = origin
            XCTAssertTrue(try XCTUnwrap(outbox.first).belongs(to: key))
            try await ready(waitingFor: "Scheduled reply in the reader") {
                mail.outbox.first?.belongs(to: key) == true
            }
            XCTAssertEqual(mail.outbox.first?.doneAfterSend == true, andDone)
            XCTAssertEqual(outbox.first?.doneAfterSend == true, andDone)
            XCTAssertTrue(mail.queuedReplyKeys.contains(origin))
            if path != .undo && path != .buttons {
                if andDone {
                    mail.open(origin)
                    try await ready { mail.selection == origin && !mail.messages.isEmpty }
                }
                if !andDone && path == .notice {
                    try await record(window, "scheduled-undo")
                } else if path != .notice {
                    mail.notice = nil
                    if !andDone { try await record(window, "pending-reply") }
                }
            }
        } else {
            XCTAssertFalse(notice.scheduled)
            XCTAssertEqual(notice.message, andDone ? "Queued · Done after sending" : "Queued")
            XCTAssertTrue(mail.queuedReplyKeys.contains(origin))
            if andDone {
                try await ready(waitingFor: "Outbox clock on the original row") { controls["reply.queued"]?.isEmpty == false }
                try await record(window, "send-undo")
            }
        }
        if path != .undo && path != .buttons {
            func reader(in view: NSView) -> NSView? {
                if let split = view as? NSSplitView, split.isVertical, split.arrangedSubviews.count == 2 {
                    return split.arrangedSubviews.last
                }
                for child in view.subviews {
                    if let pane = reader(in: child) { return pane }
                }
                return nil
            }
            let pane = try XCTUnwrap(reader(in: root))
            let bounds = pane.convert(pane.bounds, to: root)
            if path == .inlineCancel {
                try window.clickContent(bounds.maxX - 72, 166) // Cancel and edit
                try await ready(waitingFor: "Cancel and edit in the conversation") { mail.editor != nil || mail.sheet != nil }
                XCTAssertNil(mail.sheet)
                XCTAssertTrue(window.sheets.isEmpty)
            } else if path == .notice {
                try await click("send.outbox")
            } else {
                try window.clickContent(bounds.maxX - 65, 136) // Change time
            }
        }
        if path == .reader || path == .notice {
            try await ready(waitingFor: "Outbox from the scheduled reply") {
                mail.sheet == .outbox && window.sheets.first != nil && mail.outbox.count == 1
            }
            let sheet = try XCTUnwrap(window.sheets.first)
            XCTAssertEqual(mail.outboxThread, path == .reader ? origin : nil)
            XCTAssertEqual(mail.outbox.first?.recipientLine, "To " + snapshot.to)
            XCTAssertEqual(mail.outbox.first?.senderLine, "From " + editor.sender)
            if !andDone && path == .notice { try await record(sheet, "scheduled-outbox") }
            let content = try XCTUnwrap(sheet.contentView)
            XCTAssertLessThan(content.bounds.height, 320)
            // Date and time formats can move these controls to another row.
            func clickOutbox(_ name: String) async throws {
                let id = "outbox." + name
                var last: CGRect?
                try await ready(waitingFor: "Visible " + id) {
                    content.layoutSubtreeIfNeeded()
                    guard let button = sheetControls[id], !button.isEmpty, content.bounds.contains(button) else {
                        last = nil
                        return false
                    }
                    defer { last = button }
                    return last == button
                }
                let button = try XCTUnwrap(last)
                try sheet.clickContent(button.midX, button.midY)
            }
            if path == .reader {
                func visiblePicker(_ view: NSView) -> NSDatePicker? {
                    if let picker = view as? NSDatePicker, !picker.visibleRect.isEmpty { return picker }
                    for child in view.subviews {
                        if let picker = visiblePicker(child) { return picker }
                    }
                    return nil
                }
                func advance(by component: Calendar.Component) async throws -> Date {
                    try await ready(waitingFor: "The selected time in Outbox") {
                        content.layoutSubtreeIfNeeded()
                        return visiblePicker(content) != nil
                    }
                    let picker = try XCTUnwrap(visiblePicker(content))
                    let value = TimeSheet.minute(try XCTUnwrap(mail.outbox.first).date)
                    XCTAssertEqual(TimeSheet.minute(picker.dateValue), value)
                    let chosen = try XCTUnwrap(Calendar.current.date(byAdding: component, value: 1, to: value))
                    try await clickOutbox(component == .day ? "day" : "hour")
                    try await ready(waitingFor: "An adjustment changes only the time picker") {
                        visiblePicker(content)?.dateValue == chosen
                    }
                    let beforeSave: [MailQueue] = try await engine.call(.init(op: "outbox"))
                    XCTAssertEqual(beforeSave, mail.outbox)
                    XCTAssertEqual(beforeSave.map(\.due), [try XCTUnwrap(snapshot.sendAt)])
                    return chosen
                }
                try await ready(waitingFor: "Change time opens the picker in one click") { visiblePicker(content) != nil }
                if !andDone { try await record(sheet, "change-time") }
                _ = try await advance(by: .day)
                try await clickOutbox("keepTime")
                try await ready(waitingFor: "Outbox without editing") { visiblePicker(content) == nil }
                if !andDone { try await record(sheet, "reply-outbox") }
                try await clickOutbox("changeTime")
                let original = try XCTUnwrap(mail.outbox.first)
                let chosen = try await advance(by: .hour)
                if !andDone { try await record(sheet, "adjust-send-time") }
                try await clickOutbox("saveTime")
                try await ready(waitingFor: "Save replaces the queued time without opening another editor") {
                    visiblePicker(content) == nil && mail.outbox.first?.due == chosen.unixSeconds
                }
                let afterSave: [MailQueue] = try await engine.call(.init(op: "outbox"))
                XCTAssertEqual(afterSave.count, 1)
                let moved = try XCTUnwrap(afterSave.first)
                XCTAssertNotEqual(moved.ticket, original.ticket)
                XCTAssertEqual(moved.due, chosen.unixSeconds)
                XCTAssertEqual(moved.senderLine, original.senderLine)
                XCTAssertEqual(moved.recipientLine, original.recipientLine)
                XCTAssertEqual(moved.accountId, origin.accountId)
                XCTAssertEqual(moved.draftId, original.draftId)
                XCTAssertEqual(moved.doneAfterSend, original.doneAfterSend)
                XCTAssertEqual(mail.pendingReplies(to: origin), [moved])
                mail.sheet = nil
                try await ready { window.sheets.isEmpty }
                XCTAssertEqual(mail.selection, origin)
                XCTAssertNil(mail.editor)
                await engine.shutdown()
                return
            }
            try await clickOutbox("cancelSend")
        } else if path == .buttons {
            try await click("send.undo")
        } else if path == .undo {
            mail.undoLast(try XCTUnwrap(mail.notice?.receipt))
        }
        try await ready { mail.editor != nil && self.message(in: root) != nil }
        XCTAssertEqual(mail.selection, origin)
        try await ready(waitingFor: "Inbox clock clears after cancellation") { !mail.queuedReplyKeys.contains(origin) }
        try await ready(waitingFor: "No Outbox clock on the canceled reply") { controls["reply.queued"] == nil }
        let restored = try XCTUnwrap(mail.editor)
        XCTAssertTrue(restored.draft.matchesWrite(snapshot))
        XCTAssertEqual(restored.sender, editor.sender)
        XCTAssertEqual(restored.draft.sendAt, snapshot.sendAt)
        if scheduled && !andDone {
            try await record(window, "edit-scheduled-reply")
        }
        let pending: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertTrue(pending.isEmpty)
        restored.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching }
        await engine.shutdown()
    }

    func testReplyAcceptsTypingAsSoonAsItAppearsWithoutTakingOverAnotherField() async throws {
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 640, height: 360),
                                     styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.pointer = .zero
        let content = try XCTUnwrap(window.contentView)
        window.orderForLayout()
        defer { window.close() }

        let text = "Looks good 👍"
        let body = text + "\n\n-- \nAlex"
        let caret = NSRange(location: text.utf16.count, length: 0)
        func mount(_ handle: BodyEditorHandle) throws -> MessageTextView {
            let root = NSHostingView(rootView: BodyEditor(
                text: body, isEditable: true, leading: 12, trailing: 12, handle: handle,
                verticalInset: 8, onEdit: { _ in }
            ))
            root.frame = content.bounds
            content.addSubview(root)
            root.layoutSubtreeIfNeeded()
            return try XCTUnwrap(message(in: root))
        }

        let reply = BodyEditorHandle()
        reply.requestInitialFocus(at: caret.location)
        let view = try mount(reply)
        XCTAssertTrue(window.firstResponder === view)
        XCTAssertEqual(view.selectedRange(), caret)
        if let editor = window.firstResponder as? MessageTextView {
            editor.insertText("!", replacementRange: editor.selectedRange())
        }
        XCTAssertEqual(view.string, text + "!\n\n-- \nAlex")

        let copy = NSTextView(frame: NSRect(x: 0, y: 0, width: 120, height: 24))
        content.addSubview(copy)
        XCTAssertTrue(window.makeFirstResponder(copy))
        let other = BodyEditorHandle()
        other.requestInitialFocus(at: caret.location)
        _ = try mount(other)
        await Task.yield()
        XCTAssertTrue(window.firstResponder === copy)
        XCTAssertTrue(window.makeFirstResponder(nil))
        let cancelled = BodyEditorHandle()
        cancelled.requestInitialFocus(at: caret.location)
        cancelled.cancelInitialFocus()
        _ = try mount(cancelled)
        await Task.yield()
        XCTAssertFalse(window.firstResponder is MessageTextView)
    }

    func testReplyAttachmentExpandsInPlaceWithoutPagingAPreviouslyFittingMessage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "Spoke.FilesTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        var controls = [String: CGRect]()
        let observe: @MainActor ([String: CGRect]) -> Void = { controls = $0 }
        let root = NSHostingView(rootView: RootView().environment(mail).defaultAppStorage(settings)
            .coordinateSpace(name: "contentWindow")
            .ignoresSafeArea(.container, edges: .top)
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { observe(frames) }
            })
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 750),
                                    styleMask: [.titled, .resizable, .fullSizeContentView],
                                    backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.pointer = .zero
        window.contentView = root
        window.usesFixtureSize = true
        window.setContentSize(NSSize(width: 1216, height: 750))
        window.orderForLayout()
        defer { window.close() }
        mail.readSelection()
        mail.compose(.reply)
        try await ready {
            root.layoutSubtreeIfNeeded()
            return controls["reply.showFiles"] != nil && self.message(in: root) != nil
        }
        XCTAssertEqual(root.bounds.size, NSSize(width: 1216, height: 750))
        let editor = try XCTUnwrap(message(in: root))
        let caret = editor.selectedRange()
        XCTAssertNil(controls["reply.files"])
        XCTAssertNil(controls["reply.continue"])
        func toggle() throws {
            let button = try XCTUnwrap(controls["reply.showFiles"])
            XCTAssertTrue(root.bounds.contains(button))
            try window.clickContent(button.midX, button.midY)
        }
        try toggle()
        try await ready { controls["reply.files"] != nil }
        let files = try XCTUnwrap(controls["reply.files"])
        XCTAssertTrue(root.bounds.contains(files))
        XCTAssertGreaterThan(files.height, 0)
        let preview = try XCTUnwrap(controls["previewAttachment.0"])
        let save = try XCTUnwrap(controls["saveAttachment.0"])
        XCTAssertTrue(files.contains(preview) && files.contains(save))
        XCTAssertFalse(preview.intersects(save))
        XCTAssertNil(controls["reply.continue"])
        try await record(window, "reply-files")
        XCTAssertNil(controls["reply.continue"])
        try toggle()
        try await ready { controls["reply.files"] == nil && controls["reply.continue"] == nil }
        window.setContentSize(NSSize(width: 1040, height: 620))
        try await ready { root.bounds.height == 620 && controls["reply.continue"] != nil }
        window.setContentSize(NSSize(width: 1216, height: 750))
        try await ready { root.bounds.height == 750 && controls["reply.continue"] == nil }
        XCTAssertTrue(editor === message(in: root))
        XCTAssertEqual(editor.selectedRange(), caret)
    }

    func testInlineReplyKeepsItsTextViewCaretAndUndoHistory() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.appearance = NSAppearance(named: .aqua)
        let suite = "Spoke.ReplyTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        var controls = [String: CGRect]()
        let observe: @MainActor ([String: CGRect]) -> Void = { controls = $0 }
        let root = NSHostingView(rootView: RootView().environment(mail).defaultAppStorage(settings)
            .coordinateSpace(name: "contentWindow")
            .ignoresSafeArea(.container, edges: .top)
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { observe(frames) }
            })
        func click(_ id: String) throws {
            let rect = try XCTUnwrap(controls[id], id)
            XCTAssertTrue(root.bounds.contains(rect), id)
            try window.clickContent(rect.midX, rect.midY)
        }
        window.pointer = .zero
        window.contentView = root
        window.usesFixtureSize = true
        window.setContentSize(NSSize(width: 1216, height: 772))
        window.orderForLayout()
        defer { window.close() }
        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil && message(in: root) != nil }
        let session = try XCTUnwrap(mail.editor)
        let draft = session.draft
        XCTAssertEqual(session.replyThread, "quote")
        XCTAssertEqual(session.sender, "alex@northwind.example")
        XCTAssertEqual(window.sheets.count, 0)
        let view = try XCTUnwrap(message(in: root))
        XCTAssertNotNil(session.replyTarget, "The first editable frame should already show the message being answered")
        let scroll = try XCTUnwrap(view.enclosingScrollView)
        let top = scroll.convert(scroll.bounds, to: nil).maxY
        XCTAssertTrue(window.makeFirstResponder(view))
        let question = "Hi Maya,\n\nCould you hold the USD 650 quote until Friday afternoon?"
        view.insertText(question, replacementRange: NSRange(location: 0, length: 0))
        try await ready { session.draft.body.hasPrefix(question) }
        try await session.flush()
        let caret = NSRange(location: 12, length: 0)
        view.setSelectedRange(caret)
        try await record(window, "reply")
        root.layoutSubtreeIfNeeded()
        XCTAssertEqual(scroll.convert(scroll.bounds, to: nil).maxY, top, accuracy: 1,
                       "The editor moved while typing the first reply")
        window.setContentSize(NSSize(width: 1350, height: 805))
        settings.set(true, forKey: "readerBesideList")
        try await ready { mail.showsSplitReader && view.convert(view.bounds, to: nil).minX > 480 }
        try await record(window, "reply-split")
        XCTAssertTrue(view === message(in: root))
        XCTAssertTrue(window.firstResponder === view)
        XCTAssertEqual(view.selectedRange(), caret)
        XCTAssertEqual(window.sheets.count, 0)
        settings.set(false, forKey: "readerBesideList")
        window.setContentSize(NSSize(width: 1216, height: 772))
        try await ready { !mail.showsSplitReader && view.convert(view.bounds, to: nil).minX < 480 }
        let target = try await session.original()
        XCTAssertEqual(target.earlier, 1)
        try await ready { controls["history.open.q1"] != nil }
        try click("history.open.q1")
        try await ready { controls["history.fold.q1"] != nil }
        try await record(window, "reply-history-short")
        window.setContentSize(NSSize(width: 1216, height: 876))
        try await record(window, "reply-history")
        window.setContentSize(NSSize(width: 1216, height: 772))
        XCTAssertTrue(view === message(in: root))
        XCTAssertTrue(window.firstResponder === view)
        XCTAssertEqual(view.selectedRange(), caret)
        XCTAssertEqual(session.draft.body, question + draft.body)
        try click("history.fold.q1")
        try await ready { controls["history.open.q1"] != nil }
        let folded = try XCTUnwrap(view.enclosingScrollView?.frame.height)
        session.expandedReply = true
        try await ready { (view.enclosingScrollView?.frame.height ?? 0) > folded + 80 }
        XCTAssertTrue(view === message(in: root))
        XCTAssertEqual(view.selectedRange(), caret)
        try await record(window, "reply-expanded")
        session.expandedReply = false
        window.appearance = NSAppearance(named: .darkAqua)
        window.setContentSize(NSSize(width: 916, height: 570))
        try await ready { (controls["compose.sendLaterTitle"]?.width ?? 0) > 40 }
        try await record(window, "reply-compact-dark")
        // The compact reader ends above the draft. Page the quoted message
        // there without sending input to any other window or moving the caret.
        func originalReader(in parent: NSView) -> NSScrollView? {
            if let scroll = parent as? NSScrollView,
               scroll.bounds.height > 120, scroll.convert(scroll.bounds, to: nil).minY > window.frame.height * 0.45 {
                return scroll
            }
            for child in parent.subviews {
                if let reader = originalReader(in: child) { return reader }
            }
            return nil
        }
        let original = try XCTUnwrap(originalReader(in: root))
        let more = try XCTUnwrap(controls["reply.continue"])
        let originalFrame = original.convert(original.bounds, to: root)
        let bottom = root.isFlipped ? originalFrame.maxY : root.bounds.height - originalFrame.minY
        XCTAssertGreaterThanOrEqual(more.minY, bottom - 1, "Read more covers a line of the message")
        XCTAssertGreaterThan(more.midX, originalFrame.midX)
        let previousTop = original.documentVisibleRect.minY
        XCTAssertGreaterThan(previousTop, 1, "The subject and history crowded out the message being answered")
        try click("reply.continue")
        try await ready { original.documentVisibleRect.minY > previousTop + 1 }

        // Read an earlier message without moving the insertion point out of the draft.
        original.contentView.scroll(to: .zero)
        original.reflectScrolledClipView(original.contentView)
        try await ready {
            guard let history = controls["history.open.q1"] else { return false }
            return original.documentVisibleRect.minY < 1 && history.minY > 0 && history.maxY < more.minY
        }
        try click("history.open.q1")
        try await ready { controls["history.fold.q1"] != nil }
        try await record(window, "reply-compact-history")
        XCTAssertLessThan(original.documentVisibleRect.minY, previousTop,
                          "Expanding history pulled the reader back to the latest sender")
        XCTAssertTrue(window.firstResponder === view)
        XCTAssertEqual(window.sheets.count, 0)
        let visible = try XCTUnwrap(view.enclosingScrollView?.contentSize.height)
        let used = try XCTUnwrap(view.layoutManager?.usedRect(for: XCTUnwrap(view.textContainer)).height)
        XCTAssertGreaterThanOrEqual(visible, used + 2 * view.textContainerOrigin.y)
        XCTAssertTrue(view === message(in: root))
        XCTAssertEqual(view.selectedRange(), caret)
        XCTAssertEqual(session.draft.to, draft.to)
        XCTAssertEqual(session.draft.accountId, draft.accountId)
        XCTAssertEqual(session.draft.threadId, draft.threadId)
        let undo = try XCTUnwrap(view.undoManager)
        XCTAssertTrue(undo.canUndo)
        undo.undo()
        try await ready { session.draft.body == draft.body }
        XCTAssertGreaterThan(session.draft.revision, draft.revision)
        try await session.flush()
        session.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching && message(in: root) == nil }
        XCTAssertEqual(mail.selection?.threadId, session.replyThread)

        // A one-message conversation should keep a short reply next to its source, even at desktop widths.
        let launch = try XCTUnwrap(mail.rows.first { $0.id.threadId == "launch" })
        window.setContentSize(NSSize(width: 1680, height: 950))
        mail.open(launch.id)
        try await ready { mail.messages.last?.threadId == "launch" }
        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor?.replyThread == "launch" && message(in: root) != nil }
        let next = try XCTUnwrap(mail.editor)
        let body = try XCTUnwrap(message(in: root))
        XCTAssertTrue(window.makeFirstResponder(body))
        XCTAssertTrue(body.isEditable)
        let response = "Hi Theo,\n\nThe final page count is 48. I’ll send the updated proof on Wednesday."
        body.insertText(response, replacementRange: NSRange(location: 0, length: 0))
        try await ready { next.draft.body.hasPrefix(response) }
        try await next.flush()
        XCTAssertEqual(next.sender, session.sender)
        XCTAssertEqual(window.sheets.count, 0)
        try await record(window, "reply-wide-dark")
        let shortReader = try XCTUnwrap(originalReader(in: root))
        XCTAssertLessThanOrEqual(try XCTUnwrap(shortReader.documentView).bounds.height,
                                 shortReader.documentVisibleRect.height + 1)
        next.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching }
        await mail.engine?.shutdown()
    }

    func testReplySourceShowsTheProposalBeforeChangingTheDraft() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let key = MailKey(accountId: "work", threadId: "quote")
        try await mail.setLocal(true, for: key.accountId)
        mail.open(key)
        try await ready { mail.selection == key && mail.messages.last?.threadId == key.threadId }
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        let version = session.writingVersion(for: mail.messages).token
        let draft = session.draft
        let review = SuggestionSession()
        let request = SuggestionRequest(draft: draft, threadVersion: version, action: .write,
                                        instruction: "Ask if they can hold the revised quote through Friday.")
        review.start(request) { try await session.propose($0) }
        try await ready(waitingFor: "Local reply suggestion") { review.phase != .streaming }
        XCTAssertEqual(review.phase, .ready)
        let link = try XCTUnwrap(review.sources.first)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 880, height: 620),
                              styleMask: [.borderless, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .aqua)
        window.contentViewController = NSHostingController(rootView: ComposeHost(session: session).environment(mail))
        window.orderForLayout()
        defer { window.close() }
        session.showSource(link, review: review, request: request.id)
        try await ready(waitingFor: "Reply source") { window.attachedSheet?.isVisible == true }
        let source = try XCTUnwrap(session.source)
        XCTAssertEqual(session.sender, "alex@northwind.example")
        XCTAssertEqual(source.record?.accountId, key.accountId)
        XCTAssertEqual(source.record?.threadId, key.threadId)
        XCTAssertEqual(session.sourceSuggestion(source, threadVersion: version), review.reviewText)
        try await record(try XCTUnwrap(window.attachedSheet), "reply-source")
        XCTAssertEqual(session.draft, draft)
        XCTAssertFalse(session.inOutbox)
        session.source = nil
        try await ready { window.attachedSheet == nil }
        await mail.engine?.shutdown()
    }

    func testNewMessageKeepsItsDeliveryTimeAndBodyWhenNarrowed() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 760, height: 540),
                              styleMask: [.borderless, .resizable], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: .aqua)
        window.orderForLayout()
        defer { window.close() }
        mail.compose()
        try await ready { mail.sheet == .chooseFrom && !mail.working }
        XCTAssertNil(mail.editor)
        XCTAssertEqual(mail.senderChoices.count, 2)
        XCTAssertEqual(mail.senderChoices[work], [work.email] + work.aliases)
        try await capture(MailSheet(screen: .chooseFrom).environment(mail), window, "new-message-sender", 392, 252)
        XCTAssertEqual(mail.accounts.first?.id, work.id)
        try window.clickContent(120, 81)
        try await ready(waitingFor: "sender selection") { mail.sheet == nil && !mail.working }
        // The test window hosts the sheet directly. RootView supplies this callback in the app.
        mail.sheetDismissed()
        let session = try XCTUnwrap(mail.editor)
        XCTAssertEqual(session.sender, work.email)
        XCTAssertNil(session.draft.threadId)
        XCTAssertTrue(session.draft.to.isEmpty)
        XCTAssertEqual(session.draft.accountId, work.id)
        let message = "Hi Maya,\n\nCould you send me the cover proof before our call on Friday?"
        session.draft.to = "maya@paper.example"
        session.draft.subject = "Field Notes cover proof"
        session.draft.body = MessageBody(session.draft.body).replacingMessage(with: message)
        session.draft.revision += 1
        try await session.flush()
        try await capture(ComposeHost(session: session).environment(mail), window, "new-message", 760, 540)
        let sendAt = try XCTUnwrap(TimeOption.sending(now: Date()).first { $0.title == "Tomorrow morning" })
            .date.unixSeconds
        session.draft.sendAt = sendAt
        session.draft.revision += 1
        try await session.flush()
        window.appearance = NSAppearance(named: .darkAqua)
        try await capture(ComposeHost(session: session).environment(mail), window, "new-message-timed", 760, 540)
        window.setContentSize(NSSize(width: 460, height: 430))
        try await record(window, "new-message-timed-compact")
        XCTAssertEqual(session.draft.sendAt, sendAt)
        XCTAssertTrue(session.draft.body.hasPrefix(message))
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: work.id, draftId: session.id))
        XCTAssertEqual(saved.body, session.draft.body)
        XCTAssertEqual(saved.sendAt, sendAt)
        let queue: [MailQueue] = try await engine.call(.init(op: "outbox"))
        XCTAssertFalse(queue.contains { $0.draftId == session.id })
        session.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }
        await engine.shutdown()
    }

    func testInlineReplyCopyShortcutsRevealAndFocusTheirOwnFields() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1040, height: 680),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.appearance = NSAppearance(named: .aqua)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        let root = NSHostingView(rootView: RootView().environment(mail))
        window.contentView = root
        window.orderForLayout()
        defer { window.close() }

        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil && message(in: root) != nil }
        let session = try XCTUnwrap(mail.editor)
        let original = session.draft
        let body = try XCTUnwrap(message(in: root))
        XCTAssertTrue(window.makeFirstResponder(body))
        let text = "The revised price works."
        body.insertText(text, replacementRange: NSRange(location: 0, length: 0))
        try await ready { session.draft.body.hasPrefix(text) }
        func press(_ key: String, code: UInt16) throws {
            let event = try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: [.command, .shift],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: code))
            XCTAssertTrue(window.performKeyEquivalent(with: event))
        }
        func typeAddress(_ address: String) throws {
            let field = try XCTUnwrap(window.firstResponder as? NSTextView)
            XCTAssertTrue(field.isFieldEditor)
            XCTAssertGreaterThanOrEqual(field.visibleRect.height, field.bounds.height - 1)
            field.insertText(address, replacementRange: field.selectedRange())
        }
        try press("B", code: 11)
        try await ready(waitingFor: "Bcc entry") { (window.firstResponder as? NSTextView)?.isFieldEditor == true }
        try typeAddress("private@studio.example")
        try await ready(waitingFor: "Bcc value") { session.draft.bcc == "private@studio.example" }
        try press("C", code: 8)
        try await ready(waitingFor: "Cc entry") {
            guard let editor = window.firstResponder as? NSTextView else { return false }
            return editor.isFieldEditor && editor.string.isEmpty
        }
        try typeAddress("review@studio.example")
        try await ready(waitingFor: "Cc value") { session.draft.cc == "review@studio.example" }
        XCTAssertTrue(window.makeFirstResponder(body))
        XCTAssertTrue(body === message(in: root))
        XCTAssertEqual(session.draft.to, original.to)
        XCTAssertEqual(session.draft.bcc, "private@studio.example")
        XCTAssertEqual(session.draft.accountId, original.accountId)
        XCTAssertEqual(session.draft.body, text + original.body)
        XCTAssertFalse(session.expandedReply)
        XCTAssertTrue(window.sheets.isEmpty)
        try await record(window, "reply-recipients")
        try await session.flush()
        session.finish(discard: false, in: mail)
        try await ready { mail.editor == nil }
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: original.id))
        XCTAssertEqual(saved.bcc, "private@studio.example")
        XCTAssertEqual(saved.cc, "review@studio.example")
        await engine.shutdown()
    }

    func testEscapeSavesTheFocusedInlineReplyAfterTyping() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let window = InboxTestWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                                     styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                                     backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: RootView().environment(mail))
        window.orderForLayout()
        defer { window.close() }

        mail.readSelection()
        mail.compose(.reply)
        try await ready(waitingFor: "reply body focus") { window.firstResponder is MessageTextView }
        let session = try XCTUnwrap(mail.editor)
        let body = try XCTUnwrap(window.firstResponder as? MessageTextView)
        let text = "Sounds good."
        let expected = text + session.draft.body
        body.insertText(text, replacementRange: NSRange(location: 0, length: 0))
        try await ready(waitingFor: "typed reply") { session.draft.body == expected }
        let draft = session.draft
        XCTAssertTrue(window.firstResponder === body)
        XCTAssertNil(session.input.hold(for: draft.body))

        // The inbox passes text input through. The window resolves the composer's shortcut.
        let monitor = KeyMonitor.Events()
        monitor.model = mail
        let escape = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: "\u{1B}", charactersIgnoringModifiers: "\u{1B}",
            isARepeat: false, keyCode: 53))
        let forwarded = try XCTUnwrap(monitor.handle(escape, firstResponder: window.firstResponder))
        XCTAssertTrue(window.performKeyEquivalent(with: forwarded), "Escape unhandled, isKeyWindow=\(window.isKeyWindow)")
        try await ready(waitingFor: "Escape to close the edited reply") { mail.editor == nil }
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: draft.accountId, draftId: draft.id))
        XCTAssertEqual(saved, draft)
        await engine.shutdown()
    }

    func testEscapeClosesTheWritingPanelBeforeItSavesAndClosesTheReply() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        mail.enabledAI.insert("work")
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                              styleMask: [.titled, .closable, .resizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: RootView().environment(mail))
        window.orderForLayout()
        defer { window.close() }
        func press(_ key: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = []) throws -> Bool {
            window.performKeyEquivalent(with: try XCTUnwrap(NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, characters: key, charactersIgnoringModifiers: key,
                isARepeat: false, keyCode: code)))
        }

        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        try await Task.sleep(for: .milliseconds(280))
        // A writing panel takes the whole window for a reply, and gives it back when it closes.
        XCTAssertTrue(try press("j", 38, [.command, .option]))
        try await ready { session.expandedReply }
        XCTAssertTrue(try press("\u{1B}", 53))
        try await ready { !session.expandedReply }
        XCTAssertTrue(mail.editor === session, "The first Escape only closes the panel")

        // Not saved yet, so closing has to do it.
        session.draft.body = "Does the new price include delivery?"
        session.draft.revision += 1
        let draft = session.draft
        try await Task.sleep(for: .milliseconds(280))
        XCTAssertTrue(try press("\u{1B}", 53))
        try await ready { mail.editor == nil }
        let saved: ComposeDraft = try await engine.call(.init(op: "openDraft", accountId: "work", draftId: draft.id))
        XCTAssertEqual(saved, draft)
        await engine.shutdown()
    }

    func testDraftReviewFollowsItsConversationWhileAnotherRowIsSelected() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let quote = MailKey(accountId: "work", threadId: "quote")
        let other = MailKey(accountId: "personal", threadId: "weekend")
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let first = try XCTUnwrap(mail.editor)
        first.draft.body = "Does the corrected price include delivery?"
        first.draft.revision += 1
        first.finish(discard: false, in: mail)
        try await ready { mail.editor == nil && !mail.fetching }
        try await mail.applyChanges()
        try await ready { !mail.fetching }
        mail.open(other)
        try await ready { mail.messages.last?.threadId == other.threadId }
        mail.sheet = .drafts
        try await mail.loadSideLists()
        let row = try XCTUnwrap(mail.drafts.first { $0.id == first.id })
        try await mail.present(row)
        XCTAssertNil(mail.pendingEditor)
        let restored = try XCTUnwrap(mail.editor)
        XCTAssertEqual(restored.draft, first.draft)
        XCTAssertEqual(mail.selection, other)
        let version = restored.replyVersion
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [other], action: .star(true)), lane: .write)
        try await mail.applyChanges()
        XCTAssertEqual(restored.replyVersion, version)
        let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [quote], action: .star(false)), lane: .write)
        try await mail.applyChanges()
        XCTAssertEqual(restored.replyVersion, version + 1)
        XCTAssertEqual(mail.selection, other)

        let page = try await restored.conversation()
        XCTAssertFalse(page.more)
        XCTAssertEqual(page.messages.map(\.id), ["q2", "q1"])
        let newest = try XCTUnwrap(page.messages.first)
        let boundary = ReplyBoundary(newest)
        let older = try await restored.conversation(before: boundary)
        XCTAssertEqual(older.messages.map(\.id), ["q1"])
        XCTAssertThrowsError(try page.validate(for: other, before: nil))
        XCTAssertThrowsError(try page.validate(for: quote, before: boundary))
        XCTAssertThrowsError(try ReplyPage(messages: page.messages.reversed(), more: false).validate(for: quote, before: nil))
        XCTAssertThrowsError(try ReplyPage(messages: [newest, newest], more: false).validate(for: quote, before: nil))
        XCTAssertThrowsError(try ReplyPage(messages: [], more: false).validate(for: quote, before: nil))
        var blindCopy = newest
        blindCopy.bcc = ["hidden@example.com"]
        XCTAssertThrowsError(try ReplyPage(messages: [blindCopy], more: false).validate(for: quote, before: nil))
        XCTAssertEqual(restored.draft, first.draft)
        let exact = try await restored.original()
        XCTAssertEqual(exact.message, newest)
        XCTAssertEqual(exact.newer, 0)
        XCTAssertEqual(exact.earlier, 1)
        await engine.shutdown()
    }

    func testFoldedReplyShowsCompleteAddressesAndExposesIncompleteFields() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        var draft = try XCTUnwrap(mail.editor?.draft)
        let original = try await XCTUnwrap(mail.editor).original()
        let folded = InlineReplyLayout(expanded: false, leading: 240,
                                      originalSubject: original.message.subject, toggle: {})
        XCTAssertTrue(folded.canFold(draft))
        var edited = draft
        edited.subject = "Different subject"
        XCTAssertFalse(folded.canFold(edited))
        let missing = InlineReplyLayout(expanded: false, leading: 240,
                                        originalSubject: nil, toggle: {})
        XCTAssertFalse(missing.canFold(draft))
        draft.to = "Maya Patel <maya@paper.example>"
        draft.cc = "cc@paper.example"
        draft.bcc = "copy@studio.example"
        let summary = ReplyRecipients(draft)
        XCTAssertFalse(summary.needsFields)
        XCTAssertEqual(summary.lines.map(\.title), ["To", "Cc", "Bcc"])
        XCTAssertEqual(summary.lines.flatMap(\.addresses), ["maya@paper.example", "cc@paper.example", "copy@studio.example"])
        var long = draft
        long.to = String(repeating: "a", count: 58) + "@the-printers.example"
        XCTAssertTrue(ReplyRecipients(long).needsFields)
        draft.cc += ", one@studio.example"
        XCTAssertTrue(ReplyRecipients(draft).needsFields)
        draft.cc = "unfinished@"
        XCTAssertTrue(ReplyRecipients(draft).needsFields)
        draft.cc = ""
        draft.subject = " \n"
        XCTAssertTrue(ReplyRecipients(draft).needsFields)
        await mail.engine?.shutdown()
    }

    func testReplyKeepsRoomForTheOriginalBeforeShowingAContact() {
        for width: CGFloat in [916, 1024, 1033, 1034, 1216, 1920] {
            let compact = DesktopColumns.narrowReply(width: width, mailboxes: true)
            XCTAssertEqual(compact, width < 1034)
            XCTAssertFalse(DesktopColumns.narrowReply(width: width, mailboxes: false))
            let columns = DesktopColumns(width: width, mailboxes: true, contact: !compact)
            XCTAssertGreaterThanOrEqual(columns.center, 620)
        }
    }

    func testDesktopSidebarsKeepTheSelectedMessageInView() {
        for width: CGFloat in [916, 1024, 1081, 1082, 1120, 1200, 1280, 1440, 1920] {
            let full = DesktopColumns(width: width, mailboxes: true, contact: true)
            let rightOnly = DesktopColumns(width: width, mailboxes: false, contact: true)
            let leftOnly = DesktopColumns(width: width, mailboxes: true, contact: false)
            let focus = DesktopColumns(width: width, mailboxes: false, contact: false)
            XCTAssertGreaterThanOrEqual(full.left, 184)
            XCTAssertGreaterThanOrEqual(full.right, 230)
            XCTAssertGreaterThanOrEqual(full.center, width >= 1280 ? DesktopColumns.sideBySide : 500)
            XCTAssertEqual(full.left + full.center + full.right, width)
            XCTAssertEqual(rightOnly.center, full.center + full.left)
            XCTAssertEqual(leftOnly.center, full.center + full.right)
            XCTAssertEqual(focus.center, width)
            let split = DesktopColumns(width: width, mailboxes: true, contact: true, split: true)
            XCTAssertGreaterThanOrEqual(split.center, full.center)
            XCTAssertFalse(DesktopColumns.narrowSplit(width: width, mailboxes: true, split: false))
            let narrow = DesktopColumns.narrowSplit(width: width, mailboxes: true, split: true)
            XCTAssertEqual(narrow, width < 1082)
            let fit = DesktopColumns(width: width, mailboxes: true, contact: !narrow, split: true)
            XCTAssertGreaterThanOrEqual(fit.center, DesktopColumns.sideBySide)
            if width >= 1280 {
                XCTAssertGreaterThanOrEqual(split.center, 850)
            }
        }
    }

    func testMailboxRailReservesPreviewSpaceOnlyBesideTheReader() {
        let narrow = DesktopColumns(width: 916, mailboxes: true, contact: false, split: true)
        XCTAssertTrue(narrow.rail)
        XCTAssertEqual(narrow.left, 52)
        XCTAssertGreaterThanOrEqual(narrow.listWidths.minimum, 352)
        XCTAssertEqual(narrow.listWidths.ideal, 368)

        for contact in [false, true] {
            for width in stride(from: CGFloat(916), through: 1350, by: 1) {
                let columns = DesktopColumns(width: width, mailboxes: true, contact: contact, split: true)
                let hidden = DesktopColumns(width: width, mailboxes: false, contact: contact, split: true)
                XCTAssertFalse(hidden.rail)
                XCTAssertEqual(hidden.left, 0)
                XCTAssertEqual(hidden.center, columns.center + columns.left)
                XCTAssertGreaterThanOrEqual(columns.left + columns.navigationInset, 78)
                XCTAssertEqual(columns.rail, contact ? (1010..<1214).contains(width) : width < 984)
                if columns.center >= DesktopColumns.sideBySide {
                    let list = columns.listWidths
                    XCTAssertLessThanOrEqual(list.minimum, list.ideal)
                    XCTAssertLessThanOrEqual(list.ideal, list.maximum)
                    XCTAssertGreaterThanOrEqual(columns.center - list.maximum, 448)
                }
            }
        }
    }

    func testSignInKeepsChoicesVisibleWhenTheKeyboardOrLargeTextLeavesLessRoom() {
        let normal = CGSize(width: 328, height: 240)
        let tall = CGSize(width: 300, height: 530)
        for (width, height, form) in [(1180, 730, normal), (580, 580, normal), (390, 780, normal),
                                      (390, 385, normal), (355, 580, tall), (355, 440, tall)] {
            let window = CGSize(width: width, height: height)
            let page = SignInPresentation.Arrangement(viewport: window, controls: form, verticalPadding: 24, illustrate: true)
            XCTAssertTrue(CGRect(origin: .zero, size: page.size).contains(page.form))
            XCTAssertGreaterThanOrEqual(page.form.minY, 24)
            XCTAssertEqual(page.size.height, max(window.height, form.height + 48))
            XCTAssertEqual(page.form.size, form)
            if width > 900 {
                XCTAssertGreaterThan(page.preview.width, 300)
                XCTAssertGreaterThan(page.preview.minX, page.form.maxX)
            } else if height >= 580 && form == normal {
                XCTAssertGreaterThan(page.preview.width, 128)
                XCTAssertGreaterThan(page.preview.minY, page.form.maxY)
            } else {
                XCTAssertTrue(page.preview.isEmpty)
            }
        }
    }

    func testFirstRunWithBothProviders() async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        XCTAssertNotNil(NSImage(named: "WelcomeInbox"))
        XCTAssertNotNil(NSImage(named: "WelcomeThread"))
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let engine = try await MailEngine.open(directory: directory, key: secret)
        mail.engine = engine
        mail.loading = false
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1120, height: 698),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        defer { window.close() }
        window.orderForLayout()
        let routes = ConnectionRoutes { _ in true }
        for (name, width, height, dark) in [("connect-wide", 1120, 698, false), ("connect-wide-dark", 960, 600, true),
                                             ("connect-small", 390, 595, false), ("connect-short", 520, 310, true)] {
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            try await capture(ConnectionPane(testRoutes: routes).environment(mail)
                .tint(ComposerStyle.accent).background(ComposerStyle.surface)
                .environment(\.colorScheme, dark ? .dark : .light), window, name, CGFloat(width), CGFloat(height))
        }
        XCTAssertTrue(mail.accounts.isEmpty)
        await engine.shutdown()
    }

    func testOtherAccountOpensAtTheEmailField() async throws {
        guard MailRun.testHost, !MailRun.usesCredentials else { throw MailFailure(code: "denied") }
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = Workspace()
        let engine = try await MailEngine.open(directory: directory, key: secret)
        mail.engine = engine
        mail.loading = false
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 494, height: 582),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        let routes = ConnectionRoutes { _ in true }
        var controls: [String: CGRect] = [:]
        window.contentViewController = NSHostingController(rootView: ConnectionPane(testRoutes: routes).environment(mail)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { controls = frames }
            })
        func click(_ id: String) async throws {
            let content = try XCTUnwrap(window.contentView)
            var previous: CGRect?
            try await ready(waitingFor: id) {
                content.layoutSubtreeIfNeeded()
                guard let rect = controls[id], !rect.isEmpty, content.bounds.contains(rect) else { return false }
                // A resize or disclosure can leave the old hit area inside the new window.
                defer { previous = rect }
                return previous == rect
            }
            let rect = try XCTUnwrap(controls[id])
            try window.clickContent(rect.midX, rect.midY)
        }
        window.setContentSize(NSSize(width: 580, height: 580))
        window.orderForLayout()
        defer { window.close() }
        @discardableResult
        func typeAndContinue(_ value: String) async throws -> NSTextField {
            let editor = try XCTUnwrap(window.firstResponder as? NSTextView)
            guard !(editor.delegate is NSSecureTextField) else { throw MailFailure(code: "unexpected-password-field") }
            let field = try XCTUnwrap(editor.delegate as? NSTextField)
            editor.insertText(value, replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
            await Task.yield()
            try await ready(waitingFor: "text committed to the active setup field") {
                field.currentEditor() === editor && field.stringValue == value
            }
            editor.doCommand(by: #selector(NSResponder.insertNewline(_:)))
            return field
        }

        window.appearance = NSAppearance(named: .aqua)
        try await ready(waitingFor: "email address focus") { window.firstResponder is NSTextView }
        try await record(window, "server-email")
        XCTAssertNil(controls["server-error"])
        try await typeAndContinue("incomplete")
        try await ready(waitingFor: "refused address to show its error and regain focus") {
            guard let editor = window.firstResponder as? NSTextView,
                  let field = editor.delegate as? NSTextField else { return false }
            guard let error = controls["server-error"], !error.isEmpty,
                  window.contentView?.bounds.contains(error) == true else { return false }
            return field.isEnabled && editor.string == "incomplete"
        }
        try await record(window, "server-incomplete")
        XCTAssertEqual((window.firstResponder as? NSTextView)?.string, "incomplete")
        try await typeAndContinue("ada@GMAIL.com")
        try await ready(waitingFor: "Google sign-in without opening a browser") {
            controls["sign-in-gmail"] != nil && controls["setup-alternatives"] != nil
        }
        XCTAssertFalse(mail.signingIn)
        XCTAssertNil(controls["other-account"])
        XCTAssertNil(controls["sign-in-graph"])
        try await record(window, "sign-in-google")
        try await click("setup-alternatives")
        try await ready { controls["sign-in-graph"] != nil }
        XCTAssertNil(controls["other-account"], "An OAuth address must not reach password setup")
        try await click("setup-back")
        try await ready { (window.firstResponder as? NSTextView)?.string == "ada@GMAIL.com" }
        try await typeAndContinue("ada@outlook.com")
        try await ready { controls["sign-in-graph"] != nil && controls["sign-in-gmail"] == nil }
        XCTAssertFalse(mail.signingIn)
        try await click("setup-back")
        try await ready { (window.firstResponder as? NSTextView)?.string == "ada@outlook.com" }
        try await typeAndContinue("ada@icloud.com")
        try await ready(waitingFor: "iCloud app password focus") {
            (window.firstResponder as? NSTextView)?.delegate is NSSecureTextField
        }
        try await record(window, "server-credentials")
        XCTAssertNil(window.attachedSheet)
        XCTAssertTrue((window.firstResponder as? NSTextView)?.delegate is NSSecureTextField)
        XCTAssertTrue(mail.accounts.isEmpty)
        try await click("setup-back")
        try await ready { controls["other-account"] != nil }
        try await click("setup-back")
        try await ready { (window.firstResponder as? NSTextView)?.string == "ada@icloud.com" }

        window.appearance = NSAppearance(named: .darkAqua)
        window.setContentSize(NSSize(width: 396, height: 608))
        try await typeAndContinue("alex@northwind.example")
        try await ready(waitingFor: "all three choices for a custom domain") {
            ["sign-in-gmail", "sign-in-graph", "other-account"].allSatisfy { controls[$0] != nil }
        }
        try await record(window, "sign-in-custom")
        try await click("other-account")
        try await ready(waitingFor: "incoming server focus") { (window.firstResponder as? NSTextView)?.string == "" }
        try await record(window, "server-fields")
        XCTAssertEqual((window.firstResponder as? NSTextView)?.string, "")
        XCTAssertFalse((window.firstResponder as? NSTextView)?.delegate is NSSecureTextField)
        let incoming = try await typeAndContinue("imap.northwind.example")
        try await ready(waitingFor: "outgoing server focus after Return") {
            guard let editor = window.firstResponder as? NSTextView,
                  let field = editor.delegate as? NSTextField else { return false }
            return field !== incoming && editor.string.isEmpty
        }
        XCTAssertFalse((window.firstResponder as? NSTextView)?.delegate is NSSecureTextField)
        try await typeAndContinue("smtp.northwind.example")
        func hasPasswordField(_ view: NSView) -> Bool {
            if view is NSSecureTextField { return true }
            return view.subviews.contains { hasPasswordField($0) }
        }
        let content = try XCTUnwrap(window.contentView)
        try await ready(waitingFor: "password field to appear after both servers") { hasPasswordField(content) }
        try await ready(waitingFor: "custom server app password focus") {
            (window.firstResponder as? NSTextView)?.delegate is NSSecureTextField
        }
        try await record(window, "server-password")
        window.setContentSize(NSSize(width: 396, height: 790))
        let password = try XCTUnwrap(window.firstResponder as? NSTextView)
        password.insertText("only-for-the-offscreen-test", replacementRange: NSRange(location: 0, length: 0))
        try await ready(waitingFor: "synthetic password entry") { !password.string.isEmpty }
        try await click("server-edit-smtp")
        try await ready(waitingFor: "Edit outgoing leaves the password screen after resizing") {
            !hasPasswordField(content) && controls["server-advanced"] != nil
        }
        try await ready(waitingFor: "Edit outgoing server focuses its hostname") {
            (window.firstResponder as? NSTextView)?.string == "smtp.northwind.example"
        }
        try await click("server-advanced")
        try await click("server-port-smtp")
        try await ready(waitingFor: "outgoing port focus") { (window.firstResponder as? NSTextView)?.string == "465" }
        try await typeAndContinue("65536")
        try await ready(waitingFor: "invalid port regains focus before review") {
            guard let error = controls["server-error"], let user = controls["server-user-smtp"] else { return false }
            return error.maxY <= user.minY && (window.firstResponder as? NSTextView)?.string == "65536"
                && !hasPasswordField(content)
        }
        try await typeAndContinue("2525")
        try await ready(waitingFor: "Return moves to the outgoing username with its email default") {
            controls["server-error"] == nil && (window.firstResponder as? NSTextView)?.string == "alex@northwind.example"
        }
        let login = try XCTUnwrap(window.firstResponder as? NSTextView)
        login.insertText("alex-outgoing", replacementRange: NSRange(location: 0, length: login.string.utf16.count))
        try await ready(waitingFor: "custom SMTP username") { login.string == "alex-outgoing" }
        try await record(window, "server-ports")
        try await click("server-advanced")
        try await click("server-port-incoming")
        try await ready(waitingFor: "incoming port focus") { (window.firstResponder as? NSTextView)?.string == "993" }
        try await click("server-advanced")
        try await click("server-port-smtp")
        try await ready(waitingFor: "custom port survives disclosure changes") {
            (window.firstResponder as? NSTextView)?.string == "2525"
        }
        try await click("server-continue")
        try await ready(waitingFor: "a fresh password after a server edit") {
            guard let field = window.firstResponder as? NSTextView else { return false }
            return field.delegate is NSSecureTextField && field.string.isEmpty
        }
        try await record(window, "server-confirm")
        try await click("server-edit-smtp")
        try await ready(waitingFor: "Review returns to the outgoing server") {
            !hasPasswordField(content) && (window.firstResponder as? NSTextView)?.string == "smtp.northwind.example"
        }
        let host = try XCTUnwrap(window.firstResponder as? NSTextView)
        let correction = "submission.northwind.example"
        host.insertText(correction, replacementRange: NSRange(location: 0, length: host.string.utf16.count))
        try await ready { host.string == correction }
        try await click("server-user-smtp")
        try await ready(waitingFor: "Correcting the server keeps the custom login") {
            (window.firstResponder as? NSTextView)?.string == "alex-outgoing"
        }
        try await click("server-advanced")
        try await click("server-port-smtp")
        try await ready(waitingFor: "Correcting the server keeps the custom port") {
            (window.firstResponder as? NSTextView)?.string == "2525"
        }
        try await click("server-continue")
        try await ready(waitingFor: "The corrected server needs a fresh app password") {
            guard let field = window.firstResponder as? NSTextView else { return false }
            return field.delegate is NSSecureTextField && field.string.isEmpty
        }
        try await click("server-edit-smtp")
        try await ready(waitingFor: "Review preserved the correction") {
            !hasPasswordField(content) && (window.firstResponder as? NSTextView)?.string == correction
        }
        try await click("server-continue")
        try await ready { hasPasswordField(content) }
        try await click("server-edit-incoming")
        try await ready(waitingFor: "Edit incoming server focuses its hostname") {
            !hasPasswordField(content) && (window.firstResponder as? NSTextView)?.string == "imap.northwind.example"
        }
        XCTAssertNil(window.attachedSheet)
        XCTAssertTrue(mail.accounts.isEmpty)
        await engine.shutdown()
    }

    private func inboxWindow(_ mail: Workspace, settings: UserDefaults,
                             observe: @escaping @MainActor ([String: CGRect]) -> Void) -> (NSWindow, NSViewController) {
        let controller = NSHostingController(rootView: RootView().environment(mail)
            .defaultAppStorage(settings)
            .coordinateSpace(name: "contentWindow")
            .ignoresSafeArea(.container, edges: .top)
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { observe(frames) }
            })
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1216, height: 772),
                              styleMask: [.titled, .closable, .resizable, .miniaturizable, .fullSizeContentView],
                              backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.titleVisibility = .hidden
        window.titlebarAppearsTransparent = true
        window.contentViewController = controller
        let inboxSize = NSSize(width: 1216, height: 772)
        window.contentMinSize = inboxSize
        window.setContentSize(inboxSize)
        window.orderForLayout()
        return (window, controller)
    }

    func testContactColumnStaysInPlaceWhenOpeningAndClosingTheSameMessage() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "contact-test-" + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(false, forKey: "readerBesideList")
        settings.set(true, forKey: "showContactSidebar")
        let key = try XCTUnwrap(mail.selection)
        var position: CGRect?
        var frames: [CGRect?] = []
        let (window, controller) = inboxWindow(mail, settings: settings) { controls in
            position = controls["contact.compose"]
            frames.append(position)
        }
        defer { window.close() }
        try await ready(waitingFor: "the selected sender") {
            position?.isEmpty == false && self.line(for: key, in: controller.view) != nil
        }
        let column = try XCTUnwrap(position)
        let row = try XCTUnwrap(line(for: key, in: controller.view))
        let scroll = try XCTUnwrap(row.enclosingScrollView)
        frames.removeAll()
        mail.readSelection()
        try await ready { scroll.isHiddenOrHasHiddenAncestor }
        XCTAssertTrue(mail.readerVisible)
        XCTAssertEqual(position, column)
        try await ready { !mail.messages.isEmpty && mail.contactVisit(for: key) != nil }
        let before = mail.messages
        let generation = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
        XCTAssertNil(mail.contactVisit(for: key))
        try await Task.sleep(for: .milliseconds(120))
        controller.view.layoutSubtreeIfNeeded()
        XCTAssertEqual(position, column)
        mail.finishThreadRead(.success(before), for: key, generation: generation)
        try await ready { position == column && mail.contactVisit(for: key) != nil }
        XCTAssertTrue(mail.escapeInbox())
        try await ready { !scroll.isHiddenOrHasHiddenAncestor }
        XCTAssertEqual(mail.selection, key)
        XCTAssertEqual(position, column)
        XCTAssertFalse(frames.isEmpty)
        XCTAssertTrue(frames.allSatisfy { $0 == column }, "\(frames)")
        await mail.engine?.shutdown()
    }

    func testInboxClearAndSearchRecoveryInTheNativeTable() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let before = mail.rows.map(\.id)
        XCTAssertGreaterThan(Set(before.map(\.accountId)).count, 1)
        // Keep the window preferences for this check separate from the app.
        let storeName = "Spoke.EmptyTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: storeName))
        defer { settings.removePersistentDomain(forName: storeName) }
        settings.set(false, forKey: "readerBesideList")
        var controls: [String: CGRect] = [:]
        let (window, _) = inboxWindow(mail, settings: settings) { controls = $0 }
        defer { window.close() }
        window.appearance = NSAppearance(named: .darkAqua)
        func click(_ id: String) async throws {
            try await ready(waitingFor: id) {
                !mail.fetching && controls[id]?.isEmpty == false
            }
            let rect = try XCTUnwrap(controls[id])
            let bounds = try XCTUnwrap(window.contentView).bounds
            guard bounds.contains(rect) else {
                XCTFail("\(id) frame \(rect) outside \(bounds)")
                throw MailFailure(code: "geometry")
            }
            try window.clickContent(rect.midX, rect.midY)
        }

        mail.perform(.archive, label: "Done", on: before)
        try await ready(waitingFor: "confirmed empty Inbox across accounts") {
            mail.notice?.receipt != nil && controls["inbox.goToDone"] != nil
        }
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        XCTAssertTrue(mail.rows.isEmpty)
        XCTAssertTrue(mail.canVerifyInboxClear)
        XCTAssertNil(controls["inbox.selectAll"])
        let doneFrame = try XCTUnwrap(controls["inbox.goToDone"])
        XCTAssertEqual(doneFrame.midX, (1216 + floor(1216 * 0.155)) / 2, accuracy: 2)
        XCTAssertNil(mail.lastDoneMove)
        try await record(window, "inbox-zero")
        try await click("inbox.goToDone")
        try await ready(waitingFor: "open Done") { mail.folder == .archive && !mail.fetching && !mail.rows.isEmpty }
        XCTAssertTrue(Set(before).isSubset(of: Set(mail.rows.map(\.id))))
        mail.navigate(.inbox, account: nil)
        try await ready { controls["inbox.goToDone"] != nil && mail.canVerifyInboxClear }
        mail.notice = nil
        XCTAssertEqual(mail.lastDoneMove?.receipt, receipt)
        try await click("inbox.undoDone")
        try await ready { !mail.fetching && mail.rows.map(\.id) == before && controls["inbox.goToDone"] == nil }
        XCTAssertNil(mail.lastDoneMove)

        // Snoozing every message hides them from the same list without clearing the inbox.
        mail.snooze(to: Date().addingTimeInterval(3_600), keys: before)
        try await click("inbox.showSnoozed")
        try await ready { mail.folder == .snoozed && !mail.fetching && !mail.rows.isEmpty }
        XCTAssertNil(controls["inbox.goToDone"])
        mail.navigate(.inbox, account: "work", search: #"is:starred has:attachments subject:"orchid telescope""#)
        try await click("mail.search.clearFlags")
        try await ready { mail.query == #"subject:"orchid telescope""# && mail.editingSearch }
        XCTAssertEqual(mail.accountId, "work")
        XCTAssertNil(controls["inbox.goToDone"])
        func queryEditor() -> NSTextView? {
            guard let editor = window.firstResponder as? NSTextView,
                  (editor.delegate as AnyObject? as? DesktopSearchInput.Field)?.isQuery == true else { return nil }
            return editor
        }
        try await ready { queryEditor() != nil }
        let input = try XCTUnwrap(queryEditor())
        input.selectAll(nil)
        input.insertText("photo credit corrections", replacementRange: input.selectedRange())
        try await ready { mail.query == "photo credit corrections" && !mail.fetching }
        try await click("mail.search.tryRelated")
        try await ready { controls["mail.search.shorter"] != nil && !mail.fetching }
        let expanded = mail.query
        XCTAssertEqual(mail.shorterQuery, "photo credit")
        XCTAssertEqual(mail.emptyListTitle, "No matches for “photo credit corrections” on this device")
        XCTAssertNil(controls["mail.search.clearFlags"])
        if let editor = queryEditor() { XCTAssertEqual(editor.string, expanded) }
        try await record(window, "search-shorter")
        try await click("mail.search.shorter")
        try await ready { !mail.fetching && mail.rows.contains { $0.id == MailKey(accountId: "work", threadId: "credits") } }
        XCTAssertEqual(mail.accountId, "work")
        XCTAssertEqual(mail.query, "photo credit")
        if let editor = queryEditor() { XCTAssertEqual(editor.string, "photo credit") }
        XCTAssertNil(mail.shorterQuery)
        mail.escapeSearch()
        XCTAssertEqual(mail.query, expanded)
        try await ready { !mail.fetching && mail.shorterQuery != nil }
        mail.navigate(.inbox, account: "personal", search: expanded)
        XCTAssertNil(mail.shorterQuery)
        try await ready { !mail.fetching && controls["mail.search.clearFlags"] != nil }
        XCTAssertNil(controls["mail.search.shorter"])
        await mail.engine?.shutdown()
    }

    func testUnreadFilterInInboxHeader() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "Spoke.UnreadFilter." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(true, forKey: "showMailboxSidebar")
        settings.set(false, forKey: "readerBesideList")
        var controls: [String: CGRect] = [:]
        let (window, controller) = inboxWindow(mail, settings: settings) { controls = $0 }
        defer { window.close() }
        let inbox = mail.rows.map(\.id)
        let unread = mail.rows.filter(\.unread).map(\.id)
        XCTAssertFalse(unread.isEmpty)
        XCTAssertNotEqual(unread, inbox)
        for (folder, expected) in [(MailView.unreadInbox, unread), (.inbox, inbox)] {
            try await ready {
                controller.view.layoutSubtreeIfNeeded()
                return controls["inbox.unread"]?.isEmpty == false
            }
            let frame = try XCTUnwrap(controls["inbox.unread"])
            XCTAssertTrue(controller.view.bounds.contains(frame))
            try window.clickContent(frame.midX, frame.midY)
            try await ready { mail.folder == folder && !mail.fetching && mail.rows.map(\.id) == expected }
            XCTAssertFalse(mail.readerPresented)
            XCTAssertTrue(mail.marked.isEmpty)
        }
        await mail.engine?.shutdown()
    }

    private func accountWindow(_ mail: Workspace, size: CGSize, forSearch: Bool = false,
                               report: @escaping @MainActor ([String: CGRect]) -> Void) -> NSWindow {
        let controller = NSHostingController(rootView: DesktopAccountChooser(forSearch: forSearch).environment(mail)
            .frame(width: size.width, height: size.height, alignment: .top)
            .background(MailColor.raised)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { report(frames) }
            })
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentViewController = controller
        window.setContentSize(size)
        window.orderForLayout()
        return window
    }

    private func press(_ key: String, code: UInt16, flags: NSEvent.ModifierFlags = [], in window: NSWindow) throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
            characters: key, charactersIgnoringModifiers: key, isARepeat: false, keyCode: code))
        window.sendEvent(event)
    }

    func testOpeningSavedSearchDoesNotSendItsTermsToAnotherMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        try await engine.perform(.init(op: "saveSearch", accountId: "work", query: "800", name: "Invoices"))
        try await engine.perform(.init(op: "saveSearch", accountId: "personal", query: "renewal", name: "Invoices"))
        var calls: [String] = []
        mail.readProviderPage = { account, _, request in
            calls.append(account.id)
            XCTAssertEqual(request.query, "800")
            throw MailFailure(code: "offline")
        }
        mail.accounts = [searchAccount("work", .graph), searchAccount("personal", .gmail)]
        try await mail.loadSideLists()
        let choice = try XCTUnwrap(mail.savedSearches.first { $0.accountId == "work" })
        let before = mail.selection
        try await mail.loadSideLists()
        mail.openSavedSearch(choice)
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertEqual(mail.accountId, "work")
        XCTAssertEqual(mail.query, "800")
        XCTAssertEqual(mail.onlineControls, [.search])
        XCTAssertTrue(calls.isEmpty)
        mail.remoteSearch()
        try await ready { mail.providerSearch == .interrupted }
        XCTAssertEqual(calls, ["work"])
        mail.closeSearch()
        try await ready { !mail.fetching && mail.selection == before }
        XCTAssertEqual(mail.folder, .inbox)
        XCTAssertNil(mail.accountId)
        XCTAssertTrue(mail.query.isEmpty)
        await engine.shutdown()
    }

    func testSavedSearchRejectsAConflictAndATapFromAnOldMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        try await engine.perform(.init(op: "saveSearch", accountId: "work", query: "800", name: "Invoices"))
        try await mail.loadSideLists()
        let stale = try XCTUnwrap(mail.savedSearches.first)
        try await engine.perform(.init(op: "saveSearch", accountId: "work", query: "Maya", name: "Invoices"))
        do {
            _ = try await mail.removeSavedSearch(stale)
            XCTFail("An old button removed a replacement")
        } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
        XCTAssertEqual(mail.savedSearches.map(\.query), ["Maya"])
        do {
            try await mail.saveSearch(name: "Invoices", filter: "800", revision: mail.savedSearchRevision)
            XCTFail("A different query replaced a saved search")
        } catch let failure as MailFailure { XCTAssertEqual(failure.code, "conflict") }
        XCTAssertEqual(mail.savedSearches.map(\.accountIds), [["work"]])
        let choice = try XCTUnwrap(mail.savedSearches.first)
        mail.accounts[0] = searchAccount("work", .graph)
        XCTAssertTrue(mail.savedSearches.isEmpty)
        try await mail.loadSideLists()
        mail.openSavedSearch(choice)
        XCTAssertTrue(mail.query.isEmpty)
        XCTAssertNil(mail.accountId)
        await engine.shutdown()
    }

    func testSearchAccountPickerPreservesTheQueryAndWaitsForAnExplicitOnlineSearch() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        var calls = [String]()
        mail.readProviderPage = { account, _, request in
            calls.append(account.id)
            XCTAssertEqual(request.query, "800")
            throw MailFailure(code: "offline")
        }
        mail.accounts.append(searchAccount("outlook", .graph))
        mail.navigate(.all, account: "work", search: "800")
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        mail.marked = [try XCTUnwrap(mail.selection)]
        var controls = [String: CGRect]()
        let chooser = accountWindow(mail, size: CGSize(width: 320, height: 400), forSearch: true) { controls = $0 }
        defer { chooser.close() }
        try await ready { controls["sidebar.account.0"]?.isEmpty == false }
        let all = try XCTUnwrap(controls["sidebar.account.0"])
        try chooser.clickContent(all.midX, all.midY)
        try await ready { mail.accountId == nil && !mail.fetching }
        XCTAssertEqual(mail.folder, .all)
        XCTAssertEqual(mail.query, "800")
        XCTAssertTrue(mail.marked.isEmpty)
        XCTAssertTrue(mail.rows.contains { $0.accountId == "work" })
        XCTAssertEqual(mail.onlineControls, [.search])
        mail.reload()
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertTrue(calls.isEmpty)
        XCTAssertEqual(mail.onlineControls, [.search])
        mail.search("800 is:unread")
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertEqual(mail.onlineControls, [.search])
        mail.search("800")
        try await ready { !mail.fetching }
        XCTAssertTrue(calls.isEmpty)
        mail.remoteSearch()
        XCTAssertEqual(mail.activeOnlineControl, .search)
        try await ready { mail.providerSearch == .interrupted }
        XCTAssertEqual(calls, ["outlook"])
        XCTAssertEqual(mail.onlineControls, [.retry])
        mail.chooseSearchAccount("work")
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertEqual(mail.query, "800")
        XCTAssertTrue(mail.onlineControls.isEmpty)
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        mail.chooseAccount("personal")
        XCTAssertTrue(mail.query.isEmpty)
        await mail.engine?.shutdown()
    }

    func testFilteredSearchKeepsDraftsAndPendingSendsInTheirFolder() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        func writeDraft() async throws -> ComposeDraft {
            var draft: ComposeDraft = try await engine.call(.init(op: "compose", accountId: "work", mode: .new), lane: .write)
            draft.to = "desk@example.org"
            draft.body = "Revised notes"
            draft.revision += 1
            try await engine.perform(.init(op: "save", draft: draft))
            return draft
        }
        let first = try await writeDraft()
        let _: MailQueue = try await engine.call(.init(op: "queue", draft: first), lane: .write)
        let second = try await writeDraft()
        try await mail.loadSideLists()
        XCTAssertEqual(mail.folderBadges.drafts, 1)
        XCTAssertEqual(mail.folderBadges.outbox, 1)

        mail.search("Maya")
        mail.chooseSearchAccount("personal")
        XCTAssertEqual(mail.folderBadges, FolderBadges(drafts: 1, outbox: 1, blocked: false))
        try await ready { !mail.fetching }
        try await mail.loadSideLists()
        XCTAssertEqual(mail.accountId, "personal")
        XCTAssertTrue(mail.drafts.isEmpty)
        XCTAssertTrue(mail.outbox.isEmpty)
        XCTAssertEqual(mail.folderBadges.drafts, 1)
        XCTAssertEqual(mail.folderBadges.outbox, 1)
        let _: MailQueue = try await engine.call(.init(op: "queue", draft: second), lane: .write)
        try await mail.loadSideLists()
        XCTAssertEqual(mail.folderBadges.drafts, 0)
        XCTAssertEqual(mail.folderBadges.outbox, 2)
        var badgeRequests = 0
        try await mail.loadSideLists(
            atLaunch: false, readOverview: { try await $0.call($1) },
            readBadges: { _, request in
                badgeRequests += 1
                XCTAssertNil(request.accountId)
                throw MailFailure(code: "storage")
            })
        XCTAssertEqual(badgeRequests, 1)
        XCTAssertEqual(mail.folderBadges.outbox, 2, "Keep the previous count if its refresh failed.")
        try await mail.loadSideLists(
            atLaunch: false, readOverview: { try await $0.call($1) },
            readBadges: { _, _ in
                badgeRequests += 1
                mail.accounts.reverse()
                return FolderBadges(drafts: 9, outbox: 99, blocked: true)
            })
        XCTAssertEqual(badgeRequests, 2)
        XCTAssertEqual(mail.folderBadges, .empty, "Ignore the count for the previous accounts.")
        try await mail.loadSideLists()
        XCTAssertEqual(mail.folderBadges.outbox, 2)
        mail.openMailboxSheet(.outbox)
        try await mail.loadSideLists()
        try await ready { mail.outbox.count == 2 }
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.outbox.map(\.accountId), ["work", "work"])
        await engine.shutdown()
    }

    func testTemporarySearchChangesResultsButKeepsTheFolderBadges() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let engine = try XCTUnwrap(mail.engine)
        let all: InboxCounts = try await engine.call(.init(op: "inboxCounts"))
        let work: InboxCounts = try await engine.call(.init(op: "inboxCounts", accountId: "work"))
        XCTAssertNotEqual(all, work)
        mail.search("800")
        mail.chooseSearchAccount("work")
        try await ready { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertEqual(mail.accountId, "work")
        XCTAssertNil(mail.sidebarAccountId)

        var counts: InboxCounts?
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 240, height: 84),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.isRestorable = false
        window.isReleasedWhenClosed = false
        window.contentView = NSHostingView(rootView: CountProbe { counts = $0 }
            .modifier(InboxCountSource()).environment(mail))
        window.orderForLayout()
        defer { window.close() }
        try await ready { counts != nil }
        XCTAssertEqual(counts, all)
        mail.chooseAccount("work")
        try await ready { !mail.fetching && counts == work }
        XCTAssertEqual(mail.sidebarAccountId, "work")
        XCTAssertTrue(mail.query.isEmpty)
        XCTAssertFalse(mail.filteringSearch)
        await engine.shutdown()
    }

    func testSearchMailboxControlInTheSplitHeaderReturnsToTheOriginalThreadOnEscape() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let suite = "Spoke.SearchPicker." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { settings.removePersistentDomain(forName: suite) }
        settings.set(true, forKey: "readerBesideList")
        settings.set(false, forKey: "showMailboxSidebar")
        var controls = [String: CGRect]()
        let (window, _) = inboxWindow(mail, settings: settings) { controls = $0 }
        defer { window.close() }
        let original = try XCTUnwrap(mail.rows.last { $0.accountId == "personal" })
        mail.open(original.id)
        try await ready { mail.selection == original.id && !mail.messages.isEmpty }
        mail.searchFocus = true
        try await ready { mail.editingSearch && controls["mail.search.account"]?.isEmpty == false }
        XCTAssertTrue(mail.query.isEmpty)
        mail.chooseSearchAccount("work")
        mail.search("800")
        try await ready { !mail.fetching && !mail.rows.isEmpty && !mail.messages.isEmpty }
        let scope = try XCTUnwrap(controls["mail.search.account"])
        XCTAssertTrue(try XCTUnwrap(window.contentView).bounds.contains(scope))
        XCTAssertGreaterThanOrEqual(scope.width, 24)
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == "work" })
        mail.escapeSearch()
        try await ready { !mail.fetching && controls["mail.search.account"] == nil }
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, original.id)
        XCTAssertEqual(Set(mail.rows.map(\.accountId)), ["work", "personal"])
        await mail.engine?.shutdown()
    }

    func testClearingAndRetypingDoesNotSearchAnotherMailbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.accounts.append(searchAccount("outlook", .graph))
        mail.accounts.append(searchAccount("gmail", .gmail))
        var calls = [String]()
        mail.readProviderPage = { account, _, _ in
            calls.append(account.id)
            throw MailFailure(code: "offline")
        }
        mail.search("invoice")
        mail.chooseSearchAccount("outlook")
        mail.search("")
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.accountId, "outlook")
        XCTAssertTrue(mail.onlineControls.isEmpty)
        mail.search("receipt")
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.accountId, "outlook")
        XCTAssertEqual(mail.onlineControls, [.search])
        XCTAssertEqual(mail.providerSearch, .idle)
        XCTAssertTrue(calls.isEmpty)
        mail.escapeSearch()
        try await ready { !mail.fetching }
        XCTAssertNil(mail.accountId)
        await mail.engine?.shutdown()
    }

    func testChangingFoldersAfterSearchingOneMailboxReturnsToTheOriginalScope() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let original = try XCTUnwrap(mail.rows.last { $0.accountId == "personal" })
        mail.open(original.id)
        try await ready { !mail.messages.isEmpty }
        mail.search("800")
        mail.chooseSearchAccount("work")
        try await ready { !mail.fetching }
        MailCommand.inbox.run(in: mail)
        try await ready { !mail.fetching }
        XCTAssertNil(mail.accountId)
        XCTAssertEqual(mail.selection, original.id)
        mail.search("Maya")
        mail.chooseSearchAccount("work")
        MailCommand.sent.run(in: mail)
        try await ready { !mail.fetching }
        XCTAssertEqual(mail.folder, .sent)
        XCTAssertNil(mail.accountId)
        XCTAssertTrue(mail.query.isEmpty)
        await mail.engine?.shutdown()
    }

    func testCloseSearchCannotRestoreAReplacedMailbox() {
        let mail = Workspace()
        mail.accounts = [searchAccount("a", .gmail), searchAccount("b", .graph)]
        mail.loading = false
        mail.connected = true
        mail.navigate(.inbox, account: "a", search: "quote")
        mail.chooseSearchAccount("b")
        XCTAssertEqual(mail.accountId, "b")
        mail.accounts[0] = searchAccount("a", .graph)
        mail.escapeSearch()
        XCTAssertEqual(mail.accountId, "b")
        XCTAssertTrue(mail.query.isEmpty)
    }

    func testMailboxHeaderShowsTheAddressAtMinimumSidebarWidth() async throws {
        let mail = Workspace()
        mail.connected = true
        mail.accounts = [searchAccount("alex", .graph)]
        let size = CGSize(width: 184, height: 596)
        var controls: [String: CGRect] = [:]
        let host = NSHostingController(rootView: MailboxSidebar().environment(mail)
            .frame(width: size.width, height: size.height).background(MailColor.sidebar)
            .coordinateSpace(name: "contentWindow")
            .onPreferenceChange(DesktopControlBounds.self) { frames in
                MainActor.assumeIsolated { controls = frames }
            })
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentViewController = host
        window.setContentSize(size)
        window.orderForLayout()
        defer { window.close() }
        try await ready(waitingFor: "the sidebar") { controls["sidebar.inbox"] != nil }
        try await record(window, "mailbox-address")
        let inbox = try XCTUnwrap(controls["sidebar.inbox"])
        func checkAddress() throws {
            let address = try XCTUnwrap(controls["sidebar.address"])
            let button = try XCTUnwrap(controls["sidebar.accounts"])
            XCTAssertGreaterThan(address.width, 60)
            XCTAssertLessThanOrEqual(address.maxX, button.maxX)
            XCTAssertGreaterThanOrEqual(address.minX, button.minX)
            XCTAssertLessThanOrEqual(address.maxY, inbox.minY)
        }
        try checkAddress()
        let second = searchAccount("alexandra.parker+support", .gmail)
        mail.accounts.append(second)
        try await ready { controls["sidebar.address"] == nil }
        mail.accountId = second.id
        try await ready { controls["sidebar.address"] != nil }
        try await record(window, "mailbox-long-address")
        try checkAddress()
        XCTAssertEqual(controls["sidebar.inbox"], inbox)
    }

    func testDesktopAccountPickerKeepsBothAddressesAndChangesScope() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        let second = try XCTUnwrap(mail.accounts.dropFirst().first)
        let size = CGSize(width: 320, height: 224)
        var controls: [String: CGRect] = [:]
        func show() async throws -> NSWindow {
            controls.removeAll()
            let window = accountWindow(mail, size: size) { controls = $0 }
            try await ready { controls["sidebar.account.2"]?.isEmpty == false }
            return window
        }
        let window = try await show()
        defer { window.close() }
        let firstRow = try XCTUnwrap(controls["sidebar.account.1"])
        let secondRow = try XCTUnwrap(controls["sidebar.account.2"])
        XCTAssertGreaterThanOrEqual(secondRow.minY, firstRow.maxY)
        XCTAssertLessThanOrEqual(try XCTUnwrap(controls["sidebar.account.manage"]).maxY, size.height)
        try await record(window, "account-switcher")
        try window.clickContent(secondRow.midX, secondRow.midY)
        try await ready { mail.accountId == second.id && !mail.fetching && !mail.rows.isEmpty }
        XCTAssertTrue(mail.rows.allSatisfy { $0.accountId == second.id })
        window.orderOut(nil)
        // Selecting a mailbox dismisses the popover. Reopen it for the next switch.
        let personal = try await show()
        defer { personal.close() }
        try await record(personal, "account-personal")
        let all = try XCTUnwrap(controls["sidebar.account.0"])
        XCTAssertTrue(mail.canChooseAccount)
        try personal.clickContent(all.midX, all.midY)
        try await ready(waitingFor: "the All accounts selection") { mail.accountId == nil }
        try await ready(waitingFor: "the combined inbox") { !mail.fetching && !mail.rows.isEmpty }
        XCTAssertEqual(Set(mail.rows.map(\.accountId)), Set(mail.accounts.map(\.id)))
        personal.orderOut(nil)

        // The active mailbox is the starting point for keyboard navigation.
        mail.chooseAccount(second.id)
        try await ready { mail.accountId == second.id && !mail.fetching && !mail.rows.isEmpty }
        let keyboard = try await show()
        defer { keyboard.close() }
        try press("\u{F700}", code: 126, flags: [.function, .numericPad], in: keyboard)
        try await record(keyboard, "account-keyboard")
        XCTAssertEqual(mail.accountId, second.id)
        try press("\r", code: 36, in: keyboard)
        try await ready(waitingFor: "the account above Personal") { mail.accountId == mail.accounts.first?.id }
        await mail.engine?.shutdown()
    }

    func testSignInFromTheChooserKeepsTheCurrentInbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        var presentations = 0
        mail.useTestAccountHost(AccountHost(vault: .unavailable, client: { provider in
            guard provider == .graph else { throw MailFailure(code: "registration") }
            return "local-test"
        }, presenter: {
            presentations += 1
            throw MailFailure(code: "signInWindow")
        }))
        mail.accounts = mail.accounts.enumerated().map { index, account in
            MailAccount(id: account.id, provider: index == 0 ? .graph : .gmail,
                        email: account.email, name: index == 0 ? "Work" : "Personal",
                        aliases: [], signature: "", sample: false)
        }
        let outlook = try XCTUnwrap(mail.accounts.first)
        let gmail = try XCTUnwrap(mail.accounts.dropFirst().first)
        mail.chooseAccount(gmail.id)
        try await ready { mail.accountId == gmail.id && !mail.fetching && !mail.rows.isEmpty }
        mail.syncFailed(outlook, MailFailure(code: "unauthorized"))
        var controls: [String: CGRect] = [:]
        let window = accountWindow(mail, size: CGSize(width: 320, height: 300)) { controls = $0 }
        defer { window.close() }
        try await ready { controls["sidebar.renew.1"]?.isEmpty == false }
        try press("\u{F700}", code: 126, flags: [.function, .numericPad], in: window)
        try press("\u{F703}", code: 124, flags: [.function, .numericPad], in: window)
        try await record(window, "account-reconnect-key")
        mail.syncSucceeded(outlook, ProviderResult(more: false, changed: 0, incomplete: false))
        try await ready { controls["sidebar.renew.1"] == nil && controls["sidebar.refresh.1"] != nil }
        try press("\r", code: 36, in: window)
        XCTAssertEqual(mail.accountId, gmail.id, "A recovered sign-in must not turn Return into a mailbox switch")
        XCTAssertEqual(presentations, 0)
        mail.syncFailed(outlook, MailFailure(code: "unauthorized"))
        try await ready { controls["sidebar.renew.1"]?.isEmpty == false }
        let button = try XCTUnwrap(controls["sidebar.renew.1"])
        XCTAssertTrue(try XCTUnwrap(controls["sidebar.account.1"]).contains(button))
        XCTAssertNil(controls["sidebar.refresh.1"])
        XCTAssertNil(controls["sidebar.renew.2"])
        try await record(window, "account-reconnect")
        try window.clickContent(button.minX + 3, button.midY)
        try await ready(waitingFor: "only Outlook attempted sign-in") { presentations == 1 && !mail.signingIn }
        XCTAssertEqual(mail.accountId, gmail.id)
        XCTAssertNotNil(mail.syncIssues[outlook.id])
        await mail.engine?.shutdown()
    }

    func testRefreshingFromTheChooserKeepsTheCurrentInbox() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        mail.accounts = mail.accounts.enumerated().map { index, account in
            MailAccount(id: account.id, provider: index == 0 ? .graph : .gmail,
                        email: account.email, name: index == 0 ? "Work" : "Personal",
                        aliases: [], signature: "", sample: false)
        }
        let outlook = try XCTUnwrap(mail.accounts.first)
        let gmail = try XCTUnwrap(mail.accounts.dropFirst().first)
        let now = Int64(Date.now.timeIntervalSince1970)
        var status = MailStatus(incomplete: true, offline: false, localAI: false, deviceModel: nil,
                                pending: 0, failed: 0, conflicts: [], retryAfter: nil, inboxCheckedAt: now - 600)
        mail.noteLastCheck(status, for: outlook)
        status.inboxCheckedAt = now - 120
        mail.noteLastCheck(status, for: gmail)
        mail.chooseAccount(gmail.id)
        try await ready { mail.accountId == gmail.id && !mail.fetching && !mail.rows.isEmpty }

        var attempts = [String]()
        var release = false
        var releaseRetry = false
        defer { release = true; releaseRetry = true }
        mail.refresh { _, account, _, _ in
            attempts.append(account.id)
            if account == gmail {
                while !release { try await Task.sleep(for: .milliseconds(10)) }
            } else if attempts.filter({ $0 == outlook.id }).count == 1 {
                throw MailFailure(code: "offline")
            } else if attempts.filter({ $0 == outlook.id }).count == 2 {
                while !releaseRetry { try await Task.sleep(for: .milliseconds(10)) }
            }
            return ProviderResult(more: false, changed: 0, incomplete: false)
        }
        try await ready { mail.syncIssues[outlook.id] != nil && attempts.count == 2 && mail.canRefresh(outlook) }

        var controls: [String: CGRect] = [:]
        let size = CGSize(width: 320, height: 280)
        let window = accountWindow(mail, size: size) { controls = $0 }
        defer { window.close() }
        try await ready { controls["sidebar.refresh.1"]?.isEmpty == false }
        try press("\u{F700}", code: 126, flags: [.function, .numericPad], in: window)
        try await record(window, "account-refresh")
        let refresh = try XCTUnwrap(controls["sidebar.refresh.1"])
        XCTAssertTrue(try XCTUnwrap(controls["sidebar.account.1"]).contains(refresh))
        XCTAssertLessThanOrEqual(try XCTUnwrap(controls["sidebar.account.manage"]).maxY, size.height)
        try window.clickContent(refresh.midX, refresh.midY)
        try await ready { attempts.count == 3 && !mail.canRefresh(outlook) }
        XCTAssertTrue(mail.accountChoiceStatus(outlook).checking)
        XCTAssertTrue(mail.accountChoiceStatus(outlook).spoken.contains("Checking inbox"))
        try await record(window, "account-checking")
        releaseRetry = true
        try await ready(waitingFor: "Outlook retry while Gmail is busy") {
            attempts.count == 3 && mail.syncIssues[outlook.id] == nil
        }
        XCTAssertEqual(mail.accountId, gmail.id)
        XCTAssertEqual(attempts.filter { $0 == outlook.id }.count, 2)
        XCTAssertEqual(attempts.filter { $0 == gmail.id }.count, 1)

        XCTAssertFalse(mail.accountChoiceStatus(outlook).checking)
        // Arrow keys choose a row. Tab moves to its Refresh control without
        // switching away from the message being read in the other mailbox.
        try press("\t", code: 48, in: window)
        try await record(window, "account-refresh-key")
        try press("\r", code: 36, in: window)
        try await ready(waitingFor: "keyboard refresh of Work") {
            attempts.count == 4 || mail.accountId != gmail.id || mail.sheet != nil
        }
        XCTAssertEqual(mail.accountId, gmail.id)
        XCTAssertEqual(attempts.filter { $0 == outlook.id }.count, 3)
        XCTAssertNil(mail.sheet)
        release = true
        try await ready { !mail.syncing }
        await mail.engine?.shutdown()
    }

    func testNativeInboxAndReader() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let mail = try await sample(directory)
        // Keep the window preferences for this check separate from the app.
        let storeName = "Spoke.ReaderTests." + UUID().uuidString
        let settings = try XCTUnwrap(UserDefaults(suiteName: storeName))
        defer { settings.removePersistentDomain(forName: storeName) }
        settings.set(false, forKey: "readerBesideList")
        var controls: [String: CGRect] = [:]
        let (window, controller) = inboxWindow(mail, settings: settings) { controls = $0 }
        defer { window.close() }
        func clickSelection() throws {
            let frame = try XCTUnwrap(controls["inbox.selectAll"])
            let bounds = controller.view.bounds
            XCTAssertTrue(bounds.contains(frame) && !frame.isEmpty, "Select all frame \(frame) outside \(bounds)")
            try window.clickContent(frame.midX, frame.midY)
        }
        for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            window.appearance = NSAppearance(named: appearance)
            mail.readerPresented = false
            try await record(window, "inbox-\(name)")
            if name == "light" {
                let key = try XCTUnwrap(mail.selection)
                func monitor(in view: NSView) -> KeyMonitor.Events? {
                    if let events = view as? KeyMonitor.Events { return events }
                    for child in view.subviews {
                        if let found = monitor(in: child) { return found }
                    }
                    return nil
                }
                let keys = try XCTUnwrap(monitor(in: controller.view))
                let focus = window.firstResponder
                let g = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
                    timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
                    context: nil, characters: "g", charactersIgnoringModifiers: "g", isARepeat: false, keyCode: 5))
                XCTAssertNil(keys.handle(g, firstResponder: focus))
                try await ready(waitingFor: "Folder keys") { controls["shortcuts.folders"] != nil }
                try await record(window, "folder-keys")
                XCTAssertTrue(focus === window.firstResponder)
                try await ready(waitingFor: "Folder keys to expire") { controls["shortcuts.folders"] == nil }
                XCTAssertEqual(mail.selection, key)
                try await ready(waitingFor: "Selected conversation and Select all button") {
                    controller.view.layoutSubtreeIfNeeded()
                    return self.line(for: key, in: controller.view)?.content?.showFiling == true &&
                        controls["inbox.selectAll"]?.isEmpty == false
                }
                let line = try XCTUnwrap(self.line(for: key, in: controller.view))
                let labels = MailAccount.inboxLabels(mail.accounts)
                for row in mail.rows.prefix(5) {
                    let visible = try XCTUnwrap(self.line(for: row.id, in: controller.view))
                    XCTAssertEqual(visible.content?.account, labels[row.accountId])
                }
                let button = try XCTUnwrap(line.superview as? ConversationLine.RowButton)
                let row = try XCTUnwrap(button.superview)
                let done = try XCTUnwrap(row.subviews.compactMap { $0 as? NSButton }.first { $0.accessibilityLabel() == "Mark done" })
                XCTAssertTrue(done.isEnabled)
                XCTAssertEqual(done.frame.width, InboxListColumns.filingWidth(in: button.frame.width))
                XCTAssertEqual(done.title, "Done", "Expected a labeled action on the wide layout (row width \(button.frame.width))")
                XCTAssertNotNil(done.image)
                try clickSelection()
                try await ready(waitingFor: "Select all visible conversations") {
                    mail.selecting && mail.marked == Set(mail.rows.map(\.id))
                }
                try await record(window, "selection")
                try clickSelection()
                try await ready { mail.marked.isEmpty && !mail.selecting }
                XCTAssertEqual(mail.selection, key)
            }
            mail.readSelection()
            try await record(window, "thread-\(name)")
        }
        // Capture real native content at its natural size, without opening
        // another app or borrowing the user's selection.
        mail.readerPresented = false
        window.appearance = NSAppearance(named: .aqua)
        mail.sheet = .commands
        try await record(window, "commands")
        mail.sheet = nil
        let beforeDone = mail.rows.map(\.id)
        let doneKey = try XCTUnwrap(mail.selection)
        mail.perform(.archive, label: "Done")
        try await ready { !mail.fetching && mail.notice?.receipt != nil && mail.rows.count == beforeDone.count - 1 }
        XCTAssertFalse(mail.rows.contains { $0.id == doneKey })
        let receipt = try XCTUnwrap(mail.notice?.receipt)
        XCTAssertTrue(mail.undoShortcutTargets(receipt))
        try await ready(waitingFor: "Undo below the list") {
            controller.view.layoutSubtreeIfNeeded()
            guard let key = mail.selection, let row = self.line(for: key, in: controller.view),
                  let scroll = row.enclosingScrollView, let undo = controls["mail.undo"], !undo.isEmpty else { return false }
            let bottom = controller.view.bounds.height - scroll.convert(scroll.bounds, to: nil).minY
            return undo.minY >= bottom
        }
        try await record(window, "done")
        let undo = try XCTUnwrap(controls["mail.undo"])
        try window.clickContent(undo.midX, undo.midY)
        try await ready { !mail.fetching && mail.rows.map(\.id) == beforeDone && !mail.undoShortcutTargets(receipt) }
        mail.notice = nil
        mail.open(doneKey)
        mail.readerPresented = false
        try await ready { mail.messages.last?.threadId == doneKey.threadId }

        MailCommand.search.run(in: mail)
        func toggle(_ flag: MailSearchFlags.Flag) async throws {
            let id = "mail.search." + flag.rawValue
            try await ready(waitingFor: "search filter " + flag.title) {
                mail.editingSearch && controls[id]?.isEmpty == false
            }
            let rect = try XCTUnwrap(controls[id])
            XCTAssertTrue(controller.view.bounds.contains(rect), "Filter outside the inbox: \(rect)")
            try window.clickContent(rect.midX, rect.midY)
        }
        try await toggle(.files)
        try await ready(waitingFor: "mail with attachments") {
            !mail.fetching && mail.query == "has:attachment " && !mail.rows.isEmpty
        }
        try await record(window, "search-filters")
        func clickFilter(_ name: String) async throws {
            let id = "mail.search." + name
            try await ready(waitingFor: id) { controls[id]?.isEmpty == false }
            let rect = try XCTUnwrap(controls[id])
            XCTAssertTrue(controller.view.bounds.contains(rect))
            try window.clickContent(rect.midX, rect.midY)
        }
        func editSender(_ value: String) async throws {
            try await clickFilter("from")
            try await ready(waitingFor: "a focused From field") {
                let input = (window.firstResponder as? NSTextView)?.delegate as? NSTextField
                return controls["mail.search.applySender"]?.isEmpty == false && input?.accessibilityIdentifier() == "mail.search.sender"
            }
            let field = try XCTUnwrap(window.firstResponder as? NSTextView)
            XCTAssertEqual(field.string, MailSearchFlags(mail.query).sender ?? "")
            field.insertText(value, replacementRange: NSRange(location: 0, length: field.string.utf16.count))
            try await ready { field.string == value }
        }
        let attachments = mail.rows.map(\.id)
        try await editSender("Maya Patel")
        try await record(window, "search-from")
        XCTAssertEqual(mail.query, "has:attachment ")
        try await clickFilter("applySender")
        try await ready(waitingFor: "Maya's attachments") {
            !mail.fetching && mail.query == #"from:"Maya Patel" has:attachment "# && mail.rows.map(\.id) == attachments
        }
        for name in ["Another Sender", "Patel", "李明", "again@example.org"] {
            try await editSender(name)
            let sender = try XCTUnwrap(window.firstResponder as? NSTextView)
            sender.doCommand(by: #selector(NSResponder.cancelOperation(_:)))
            try await ready(waitingFor: "Escape returns to the search field without applying the sender") {
                controls["mail.search.from"]?.isEmpty == false && mail.editingSearch &&
                    (window.firstResponder as? NSTextView)?.string == mail.query
            }
            XCTAssertEqual(mail.query, #"from:"Maya Patel" has:attachment "#)
        }
        try await editSender("Provisional")
        let marked = try XCTUnwrap(window.firstResponder as? NSTextView)
        let input = try XCTUnwrap(marked.delegate as? NSTextField)
        let coordinator = try XCTUnwrap(input.delegate as? DesktopSearchInput.Coordinator)
        marked.setMarkedText("まや", selectedRange: NSRange(location: 2, length: 0),
                             replacementRange: NSRange(location: 0, length: marked.string.utf16.count))
        XCTAssertTrue(marked.hasMarkedText())
        for command in [#selector(NSResponder.insertNewline(_:)), #selector(NSResponder.cancelOperation(_:)),
                        #selector(NSResponder.insertTab(_:)), #selector(NSResponder.insertBacktab(_:))] {
            XCTAssertFalse(coordinator.control(input, textView: marked, doCommandBy: command))
        }
        XCTAssertTrue(marked.hasMarkedText())
        XCTAssertEqual(mail.query, #"from:"Maya Patel" has:attachment "#)
        marked.insertText("真矢", replacementRange: marked.markedRange())
        try await ready { !marked.hasMarkedText() && marked.string == "真矢" }
        marked.doCommand(by: #selector(NSResponder.insertTab(_:)))
        try await ready(waitingFor: "Tab dismisses the sender editor") {
            controls["mail.search.from"]?.isEmpty == false && !mail.fetching
        }
        XCTAssertEqual(mail.query, "from:真矢 has:attachment ")
        try await ready(waitingFor: "Tab returns to Search with the committed name") {
            (window.firstResponder as? NSTextView)?.string == mail.query
        }
        try await editSender("Change my mind")
        let cancelling = try XCTUnwrap(window.firstResponder as? NSTextView)
        cancelling.doCommand(by: #selector(NSResponder.insertBacktab(_:)))
        try await ready(waitingFor: "Shift-Tab keeps the previous sender") {
            mail.editingSearch && (window.firstResponder as? NSTextView)?.string == "from:真矢 has:attachment "
        }
        try await editSender("Maya Patel")
        let tab = try XCTUnwrap(window.firstResponder as? NSTextView)
        tab.doCommand(by: #selector(NSResponder.insertTab(_:)))
        try await ready(waitingFor: "Tab preserves quoted names and other filters") {
            !mail.fetching && mail.query == #"from:"Maya Patel" has:attachment "# &&
                (window.firstResponder as? NSTextView)?.string == mail.query
        }
        try await editSender("discarded")
        try await clickFilter("query")
        try await ready(waitingFor: "a click in Search cancels the sender and keeps the query") {
            controls["mail.search.from"] != nil && mail.editingSearch &&
                (window.firstResponder as? NSTextView)?.string == mail.query
        }
        XCTAssertEqual(mail.query, #"from:"Maya Patel" has:attachment "#)
        try await editSender("Maya")
        let senderField = try XCTUnwrap(window.firstResponder as? NSTextView)
        senderField.doCommand(by: #selector(NSResponder.insertNewline(_:)))
        try await ready(waitingFor: "Return applies the sender and retains the attachment filter") {
            mail.query == "from:Maya has:attachment " && !mail.fetching &&
                (window.firstResponder as? NSTextView)?.string == mail.query
        }
        try await clickFilter("from")
        try await ready(waitingFor: "applied sender in the From field") {
            (window.firstResponder as? NSTextView)?.string == "Maya"
        }
        try await clickFilter("applySender")
        try await ready { !mail.fetching && mail.query == "has:attachment " && mail.rows.map(\.id) == attachments }
        try await toggle(.unread)
        try await ready { !mail.fetching && mail.query == "is:unread has:attachment " }
        try await toggle(.files)
        try await ready { !mail.fetching && mail.query == "is:unread" }
        try await toggle(.unread)
        // Applying a filter replaces the AppKit field. Focus is assigned on the next main-loop turn.
        try await ready(waitingFor: "the inbox and a focused, empty Search field after clearing filters") {
            !mail.fetching && mail.editingSearch && mail.query.isEmpty && mail.rows.map(\.id) == beforeDone &&
                (window.firstResponder as? NSTextView)?.string == ""
        }
        let queryField = try XCTUnwrap(window.firstResponder as? NSTextView)
        queryField.insertText("quote", replacementRange: NSRange(location: 0, length: 0))
        try await ready { mail.query == "quote" }
        queryField.doCommand(by: #selector(NSResponder.cancelOperation(_:)))
        try await ready(waitingFor: "Escape in Search clears the query and returns to the inbox") {
            !mail.editingSearch && mail.query.isEmpty && !mail.fetching && mail.rows.map(\.id) == beforeDone
        }
        MailCommand.search.run(in: mail)
        try await ready { mail.editingSearch && window.firstResponder is NSTextView }
        let allMail = try XCTUnwrap(controls["sidebar.all"])
        XCTAssertTrue(controller.view.bounds.contains(allMail))
        try window.clickContent(allMail.midX, allMail.midY)
        try await ready(waitingFor: "All Mail from the sidebar") { mail.folder == .all && !mail.fetching }
        try await ready(waitingFor: "keyboard focus back in All Mail") { mail.query.isEmpty && !mail.editingSearch }
        mail.navigate(.inbox, account: nil)
        try await ready { !mail.fetching && mail.rows.map(\.id) == beforeDone }
        mail.open(doneKey)
        try await ready { mail.messages.last?.threadId == doneKey.threadId }

        window.contentMinSize = .zero
        settings.set(true, forKey: "readerBesideList")
        window.contentViewController = NSHostingController(rootView:
            RootView().environment(mail).defaultAppStorage(settings))
        window.setContentSize(NSSize(width: 916, height: 570))
        try await record(window, "split-narrow")
        window.setContentSize(NSSize(width: 1120, height: 650))
        try await record(window, "split-narrow-contact")
        window.setContentSize(NSSize(width: 1350, height: 805))
        try await record(window, "split")
        window.appearance = NSAppearance(named: .darkAqua)
        try await record(window, "split-dark")
        window.setContentSize(NSSize(width: 1280, height: 805))
        window.appearance = NSAppearance(named: .aqua)
        mail.search("filing renewal")
        try await ready { !mail.fetching && mail.rows.count == 1 && mail.messages.last?.threadId == "renewal" }
        XCTAssertEqual(mail.currentAccount?.id, "personal")
        try await record(window, "search")
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        XCTAssertEqual(mail.selectedRow?.searchMatch?.messageId, "q1")
        try await record(window, "earlier-match")
        mail.search("layouts")
        try await ready { !mail.fetching && mail.messages.last?.id == "w3" }
        let page = try XCTUnwrap(mail.messages.last)
        XCTAssertEqual(LinkDestination.all(in: page).count, 2)
        try await record(window, "message-links")
        mail.navigate(.reminders, account: nil)
        try await ready { !mail.fetching && mail.rows.count == 2 && mail.messages.last?.id == "w4" }
        XCTAssertEqual(mail.rows.map(\.threadId), ["delivery", "cake"])
        XCTAssertEqual(mail.currentAccount?.id, "work")
        try await record(window, "follow-ups")
        mail.step(1)
        try await ready { mail.currentAccount?.id == "personal" && mail.messages.last?.id == "ex3" }
        let cake = try XCTUnwrap(mail.selection)
        let contact = try await mail.contactContext(cake)
        XCTAssertEqual(contact?.email, "maya@paper.example")
        XCTAssertFalse(contact?.recent.contains(where: { $0.threadId == "quote" }) ?? true)
        mail.navigate(.inbox, account: nil)
        try await ready { !mail.fetching && mail.rows.count == 24 && mail.messages.last?.id == "q2" }

        window.contentViewController = nil
        // Standalone captures of sheets should not acquire window controls.
        window.styleMask = [.borderless, .resizable]
        try await capture(ConversationTable(compact: true).environment(mail)
            .environment(\.locale, Locale(identifier: "en_US")).background(MailColor.paper),
            window, "inbox-compact", 680, 395)
        let original = mail.selection
        mail.step(mail.rows.count)
        try await Task.sleep(for: .milliseconds(170))
        XCTAssertEqual(mail.selection, mail.rows.last?.id)
        try assertVisible(XCTUnwrap(mail.selection), in: window)
        mail.step(-14)
        try await record(window, "inbox-compact-up")
        XCTAssertEqual(mail.selection, mail.rows.dropLast(14).last?.id)
        try assertVisible(XCTUnwrap(mail.selection), in: window)
        if let original { mail.open(original) }
        let firstLaunch = Workspace()
        firstLaunch.engine = mail.engine
        let manualOnly = ConnectionRoutes { _ in false }
        try await capture(ConnectionPane(testRoutes: manualOnly).environment(firstLaunch).tint(ComposerStyle.accent)
            .background(ComposerStyle.surface), window, "connect-other", 510, 540)
        let appearance = window.appearance
        for dark in [false, true] {
            window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
            let routes = ConnectionRoutes { _ in true }
            try await capture(ConnectionPane(testRoutes: routes).environment(firstLaunch)
                .tint(ComposerStyle.accent).background(ComposerStyle.surface)
                .environment(\.colorScheme, dark ? .dark : .light), window,
                dark ? "connect-dark" : "connect", 580, 580)
        }
        window.appearance = appearance
        let work = try XCTUnwrap(mail.accounts.first(where: { $0.id == "work" }))
        for screen in [Workspace.Screen.options, .accounts] {
            mail.sheet = screen
            try await capture(MailSheet(screen: screen).environment(mail).tint(ComposerStyle.accent)
                .background(ComposerStyle.surface), window, screen == .options ? "settings" : "accounts", 700, 520)
            if screen == .options {
                try window.clickContent(65, 180)
                try await record(window, "settings-delivery")
                try window.clickContent(65, 250)
                try await record(window, "settings-shortcuts")
                func searchField(in view: NSView) -> NSTextField? {
                    if let field = view as? NSTextField, field.isEditable { return field }
                    for child in view.subviews {
                        if let field = searchField(in: child) { return field }
                    }
                    return nil
                }
                let filter = try XCTUnwrap(searchField(in: try XCTUnwrap(window.contentView)))
                XCTAssertTrue(window.makeFirstResponder(filter))
                let input = try XCTUnwrap(filter.currentEditor() as? NSTextView)
                input.insertText("send", replacementRange: NSRange(location: 0, length: 0))
                try await record(window, "settings-filter")
                XCTAssertEqual(filter.stringValue, "send")
                XCTAssertNil(window.attachedSheet)
            }
        }
        mail.sheet = nil
        try await capture(AutoLabels(account: work).environment(mail), window, "labels", 510, 550)
        try await capture(AchievementSettings(account: work).environment(mail), window, "achievements", 510, 590)
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        let session = try XCTUnwrap(mail.editor)
        session.draft.body = MessageBody(session.draft.body).replacingMessage(with: "Hi Maya,\n\nCould you hold the USD 650 quote until Friday afternoon?")
        session.draft.revision += 1
        try await session.flush()
        try await capture(DeliveryOptionsSheet(engine: session.engine, account: work, draft: session.id)
            .environment(mail), window, "delivery-options", 480, 335)
        try await capture(ComposeHost(session: session).environment(mail), window, "composer", 860, 590)
        window.appearance = NSAppearance(named: .darkAqua)
        try await capture(ComposeHost(session: session).environment(mail), window, "composer-dark", 660, 550)

        // Setting both times edits the draft. Only the explicit Schedule action may queue it.
        let tomorrow = try XCTUnwrap(Calendar.current.date(byAdding: .day, value: 1, to: Date()))
        let sendAt = Int64(Calendar.current.startOfDay(for: tomorrow).addingTimeInterval(9 * 3_600).timeIntervalSince1970)
        session.draft.sendAt = sendAt
        session.draft.remindAt = sendAt + 2 * 86_400
        session.draft.revision += 1
        try await session.flush()
        let saved: [ComposeDraft] = try await session.engine.call(.init(op: "drafts", accountId: work.id))
        let timed = try XCTUnwrap(saved.first { $0.id == session.draft.id })
        XCTAssertEqual(timed.sendAt, sendAt)
        XCTAssertEqual(timed.remindAt, sendAt + 2 * 86_400)
        let queue: [MailQueue] = try await session.engine.call(.init(op: "outbox"))
        XCTAssertFalse(queue.contains { $0.draftId == timed.id })
        window.appearance = NSAppearance(named: .aqua)
        try await capture(ComposeHost(session: session).environment(mail), window, "composer-times", 860, 590)
        session.draft.sendAt = nil
        session.draft.remindAt = nil
        session.draft.revision += 1
        try await session.flush()
        window.contentViewController = nil
        mail.editor = nil
        var another: ComposeDraft = try await session.engine.call(.init(op: "compose", accountId: work.id,
            threadId: session.draft.threadId, mode: .reply), lane: .write)
        another.cc = "proof@print.example"
        another.body = "Does the new price cover delivery to both studios?"
        another.revision = 1
        try await session.engine.perform(.init(op: "save", draft: another))
        mail.sheet = .drafts
        try await mail.loadSideLists()
        for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", .darkAqua)] {
            window.appearance = NSAppearance(named: appearance)
            try await capture(RootView().environment(mail).defaultAppStorage(settings)
                .tint(ComposerStyle.accent), window, "drafts-\(name)", 1120, 650)
        }
        mail.sheet = nil
        await mail.engine?.shutdown()
    }

    private func capture<V: View>(_ content: V, _ window: NSWindow, _ name: String, _ width: CGFloat, _ height: CGFloat) async throws {
        window.contentViewController = NSHostingController(rootView: content)
        window.setContentSize(NSSize(width: width, height: height))
        try await record(window, name)
    }

    private func record(_ window: NSWindow, _ name: String) async throws {
        try await Task.sleep(for: .milliseconds(280))
        let view = try XCTUnwrap(window.contentView?.superview)
        view.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        let image = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: image)
        let png = try XCTUnwrap(image.representation(using: .png, properties: [:]))
        XCTAssertGreaterThan(png.count, 18_000)
        let output = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("target/mail-snapshots", isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        try png.write(to: output.appendingPathComponent("macos-\(name).png"), options: .atomic)
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}

extension NSWindow {
    func clickContent(_ x: CGFloat, _ y: CGFloat, tracksMouse: Bool = false, clickCount: Int = 1) throws {
        let content = try XCTUnwrap(contentView)
        content.layoutSubtreeIfNeeded()
        let point = content.convert(NSPoint(x: x, y: content.isFlipped ? y : content.bounds.height - y), to: nil)
        func mouse(_ type: NSEvent.EventType) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: windowNumber,
                context: nil, eventNumber: 1, clickCount: clickCount, pressure: 1))
        }
        let down = try mouse(.leftMouseDown)
        let up = try mouse(.leftMouseUp)
        // A click on an AppKit field can start a selection loop inside
        // mouseDown, even when SwiftUI was showing the placeholder a frame ago.
        // Queue its release before dispatch. SwiftUI buttons need both events directly.
        let hit = content.superview.flatMap { content.hitTest($0.convert(point, from: nil)) }
        let native = hit.map { target in
            sequence(first: target, next: { $0.superview }).contains { $0 is NSControl || $0 is NSTextView }
        } ?? false
        if !tracksMouse && !native {
            sendEvent(down)
            sendEvent(up)
            return
        }
        NSApp.postEvent(up, atStart: true)
        sendEvent(down)
        if NSApp.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: false) === up,
           let release = NSApp.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: true) {
            sendEvent(release)
        }
    }

    func orderForLayout() {
        alphaValue = 0
        setFrameOrigin(NSPoint(x: -frame.width - 10000, y: -frame.height - 10000))
        orderBack(nil)
    }
}
#endif
