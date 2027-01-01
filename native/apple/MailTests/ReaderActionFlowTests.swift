#if os(macOS)
import XCTest
@testable import Spoke

@MainActor
final class ReaderActionFlowTests: XCTestCase {
    private func withInbox(_ test: @MainActor (Workspace, MailEngine) async throws -> Void) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let engine = try await MailEngine.open(directory: directory, key: Data(repeating: 61, count: 32).base64EncodedString())
        let mail = Workspace()
        mail.engine = engine
        do {
            try await mail.installSample()
            mail.loading = false
            try await settle(mail)
            try await test(mail, engine)
        } catch {
            await engine.shutdown()
            throw error
        }
        await engine.shutdown()
    }

    private func ready(_ predicate: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now.advanced(by: .seconds(20))
        while !predicate() {
            guard ContinuousClock.now < deadline else { throw MailFailure(code: "timeout") }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private func settle(_ mail: Workspace) async throws {
        await mail.waitForEdits()
        try await ready { !mail.fetching && (mail.selection == nil || !mail.messages.isEmpty) }
    }

    func testSummarySurvivesAnUnchangedReadDuringTheSameVisit() async throws {
        try await withInbox { mail, _ in
            let key = MailKey(accountId: "work", threadId: "quote")
            mail.markReadOnOpen = false
            mail.open(key)
            try await ready { mail.messages.last?.id == "q2" }
            XCTAssertTrue(mail.messages.allSatisfy { $0.contentVersion?.isEmpty == false })
            try await mail.setLocal(true, for: key.accountId)
            mail.summarize()
            mail.open(key)
            try await ready { !mail.summaryLoading }
            XCTAssertTrue(mail.summary?.text.contains("650") == true)
        }
    }

    func testLeavingCancelsSummaryEvenWhenReturningToTheSameConversation() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            let key = MailKey(accountId: "work", threadId: "quote")
            mail.open(key)
            try await ready { mail.messages.last?.id == "q2" }
            try await mail.setLocal(true, for: key.accountId)
            mail.summarize()
            XCTAssertTrue(mail.summaryLoading)
            XCTAssertTrue(mail.escapeInbox())
            XCTAssertFalse(mail.summaryLoading)
            mail.readSelection()
            XCTAssertEqual(mail.selection, key)
            mail.summarize()
            XCTAssertTrue(mail.summaryLoading)
            try await ready { !mail.summaryLoading }
            let result = try XCTUnwrap(mail.summary)
            XCTAssertTrue(result.text.contains("650"))
            XCTAssertTrue(result.sourceIds.contains("q2"))
            XCTAssertTrue(result.matchesReader(key, messages: mail.messages))
            XCTAssertFalse(result.matchesReader(key, messages: mail.messages.filter { $0.id != "q2" }))
            XCTAssertFalse(result.matchesReader(.init(accountId: "personal", threadId: "quote"), messages: mail.messages))
            let citation = try XCTUnwrap(result.facts?.first?.source)
            var edited = result
            edited.facts?[0] = .init(source: .init(accountId: citation.accountId, threadId: citation.threadId,
                                                   messageId: citation.messageId, revision: citation.revision + "-changed"))
            XCTAssertFalse(edited.matchesReader(key, messages: mail.messages))
            try await mail.setLocal(false, for: key.accountId)
            XCTAssertNil(mail.summary)
        }
    }

    func testRevokingSuggestionsDiscardsTheRequestBeforeItCanComplete() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            let key = try XCTUnwrap(mail.selection)
            try await mail.setLocal(true, for: key.accountId)
            mail.summarize()
            XCTAssertTrue(mail.summaryLoading)
            mail.enabledAI.remove(key.accountId)
            XCTAssertFalse(mail.summaryLoading)
            mail.enabledAI.insert(key.accountId)
            await Task.yield()
            XCTAssertNil(mail.summary)
            XCTAssertFalse(mail.summaryLoading)
        }
    }

    func testReaderMenuExpiresWhenClosingAndReopeningTheSameConversation() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.readSelection()
            let row = try XCTUnwrap(mail.selectedRow)
            let menu = ReaderActions(row, in: mail)
            XCTAssertTrue(menu.enabled)
            XCTAssertTrue(mail.escapeInbox())
            XCTAssertFalse(menu.enabled)
            mail.readSelection()
            XCTAssertEqual(mail.selection, row.id)
            XCTAssertFalse(menu.enabled)
            for command in SwipeCommand.allCases { menu.run(command) }
            for command in [MailCommand.reply, .replyAll, .forward] { menu.compose(command) }
            try await ready { !mail.working }
            try await settle(mail)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertTrue(mail.snoozeKeys.isEmpty)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.editor)
            XCTAssertNil(mail.pendingEditor)
            XCTAssertEqual(mail.selectedRow, row)

            let reopened = ReaderActions(row, in: mail)
            mail.working = true
            reopened.run(.snooze)
            XCTAssertNil(mail.sheet)
            mail.working = false
            reopened.run(.snooze)
            XCTAssertEqual(mail.sheet, .snooze)
            XCTAssertEqual(mail.snoozeKeys, [row.id])
        }
    }

    func testFilingAndSnoozeDoNotHideAReplyThatArrivesDuringThePicker() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.selectedRow)
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == row.id })
            mail.presentFiling()
            XCTAssertEqual(mail.filingKeys, [row.id])
            mail.rows[index].unread.toggle()
            XCTAssertEqual(mail.filingKeys, [row.id])
            mail.rows[index].at += 1
            XCTAssertTrue(mail.filingKeys.isEmpty)
            mail.file(.trash, label: "Moved to Trash")
            mail.sheet = nil
            XCTAssertFalse(mail.hasPendingEdits)
            mail.presentSnooze([row.id])
            let request = try XCTUnwrap(mail.snoozeRequest)
            mail.rows[index].count += 1
            mail.confirmSnooze(request, until: Date(timeIntervalSinceNow: 3600))
            XCTAssertNil(mail.sheet)
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertTrue(mail.undo.isEmpty)
        }
    }

    func testSnoozePickerCannotFollowSelectionOrSubmitAgainAfterDismissal() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.showsSplitReader = true
            let row = try XCTUnwrap(mail.selectedRow)
            let next = try XCTUnwrap(mail.rows.first { $0.id != row.id })
            let until = Date(timeIntervalSinceNow: 3600)
            ReaderActions(row, in: mail).run(.snooze)
            let original = try XCTUnwrap(mail.snoozeRequest)
            mail.open(next.id)
            mail.open(row.id)
            try await settle(mail)
            mail.confirmSnooze(original, until: until)
            XCTAssertNil(mail.sheet)
            XCTAssertTrue(mail.undo.isEmpty)

            // A swipe in the list still owns its row, even beside a different reader.
            SwipeCommand.snooze.run(next, in: mail)
            let current = try XCTUnwrap(mail.snoozeRequest)
            mail.confirmSnooze(original, until: until)
            XCTAssertEqual(mail.snoozeRequest?.id, current.id)
            XCTAssertEqual(mail.sheet, .snooze)
            mail.confirmSnooze(current, until: until)
            mail.confirmSnooze(current, until: until)
            try await settle(mail)
            XCTAssertNil(mail.snoozeRequest)
            XCTAssertEqual(mail.undo.count, 1)
            XCTAssertEqual(mail.selection, row.id)
            XCTAssertFalse(mail.rows.contains { $0.id == next.id })
        }
    }

    func testListMenuStaysWithTheDisplayedMessageAndFlags() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.accountId == "work" && $0.threadId == "quote" })
            let row = mail.rows[index]
            mail.rows[index].starred.toggle()
            mail.rows[index].unread.toggle()
            SwipeCommand.read.run(row, in: mail)
            SwipeCommand.star.run(row, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            let refreshed = mail.rows[index]
            mail.rows[index].at += 1
            mail.rows[index].count += 1
            for action in SwipeCommand.allCases {
                action.run(refreshed, in: mail)
                XCTAssertFalse(mail.hasPendingEdits, action.title)
                XCTAssertNil(mail.snoozeRequest, action.title)
            }
            mail.navigate(.inbox, account: "personal")
            try await settle(mail)
            SwipeCommand.trash.run(row, in: mail)
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertTrue(mail.undo.isEmpty)
            mail.navigate(.inbox, account: "work")
            try await settle(mail)
            let live = try XCTUnwrap(mail.rows.first { $0.id == row.id })
            SwipeCommand.archive.run(live, in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == row.id })
            XCTAssertEqual(mail.undo.count, 1)
        }
    }

    func testReaderMenuDoesNotReverseARefreshedFlagOrActOnAnotherAccount() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.showsSplitReader = true
            let row = try XCTUnwrap(mail.selectedRow)
            let index = try XCTUnwrap(mail.rows.firstIndex { $0.id == row.id })
            let menu = ReaderActions(row, in: mail)
            mail.rows[index].unread.toggle()
            mail.rows[index].starred.toggle()
            menu.run(.read)
            menu.run(.star)
            try await settle(mail)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.selectedRow?.unread, !row.unread)
            XCTAssertEqual(mail.selectedRow?.starred, !row.starred)

            var other = row
            other.accountId = row.accountId == "work" ? "personal" : "work"
            mail.rows = [row, other]
            mail.selection = other.id
            XCTAssertFalse(menu.enabled)
            menu.run(.trash)
            menu.run(.snooze)
            mail.selection = row.id
            XCTAssertFalse(menu.enabled)
            menu.run(.archive)
            try await settle(mail)
            XCTAssertNil(mail.sheet)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.rows, [row, other])
        }
    }

    func testReaderPresentsCachedMailOnceAndEscapeCancelsPendingPresentation() async throws {
        try await withInbox { mail, _ in
            let current = try XCTUnwrap(mail.selection)
            let messages = mail.messages
            mail.readSelection()
            XCTAssertTrue(mail.drawsReader)
            XCTAssertTrue(mail.escapeInbox())

            let next = try XCTUnwrap(mail.rows.first { $0.id != current }?.id)
            let stale = try XCTUnwrap(mail.beginThreadRead(next, showMobile: false))
            mail.readSelection()
            XCTAssertTrue(mail.readerVisible)
            XCTAssertFalse(mail.drawsReader)
            XCTAssertNil(mail.contactVisit(for: next))
            XCTAssertTrue(mail.escapeInbox())
            mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: next, generation: stale)
            XCTAssertFalse(mail.readerPresented)

            let active = try XCTUnwrap(mail.beginThreadRead(current, showMobile: false))
            mail.readSelection()
            mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: next, generation: stale)
            XCTAssertFalse(mail.drawsReader)
            mail.finishThreadRead(.success(messages), for: current, generation: active)
            XCTAssertTrue(mail.drawsReader)
            XCTAssertEqual(mail.messages, messages)
            XCTAssertNil(mail.threadFailure)
        }
    }

    func testReaderDoesNotWaitForASlowReadOrHideAnError() async throws {
        try await withInbox { mail, _ in
            let next = try XCTUnwrap(mail.rows.first { $0.id != mail.selection }?.id)
            let generation = try XCTUnwrap(mail.beginThreadRead(next, showMobile: false))
            mail.readSelection()
            XCTAssertFalse(mail.drawsReader)
            try await ready { mail.drawsReader }
            XCTAssertTrue(mail.messages.isEmpty)
            mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: next, generation: generation)
            XCTAssertTrue(mail.drawsReader)
            XCTAssertNotNil(mail.threadFailure)
            XCTAssertTrue(mail.escapeInbox())

            let retry = try XCTUnwrap(mail.beginThreadRead(next, showMobile: false))
            mail.readSelection()
            mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: next, generation: retry)
            XCTAssertTrue(mail.drawsReader)
            XCTAssertNotNil(mail.threadFailure)
        }
    }

    func testMixedInboxSeparatesNewSendersFromTheReceivingMailbox() async throws {
        try await withInbox { mail, _ in
            let work = try XCTUnwrap(mail.accounts.first { $0.id == "work" })
            let row = try XCTUnwrap(mail.rows.first { $0.accountId == work.id && $0.threadId == "quote" })
            mail.open(row.id)
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            // The test store contains only sample mail. The two address choices
            // exercise the connected-account picker without a sign-in or a send.
            let connected = ["one", "two"].map {
                MailAccount(id: $0, provider: .imap, email: "\($0)@example.test", name: "",
                            aliases: [], signature: "", sample: false)
            }
            mail.accounts += connected
            MailCommand.compose.run(in: mail)
            try await ready { !mail.working }
            XCTAssertEqual(mail.sheet, .chooseFrom)
            XCTAssertEqual(Set(mail.senderChoices.keys), Set(connected))
            mail.compose(.new, from: work, address: work.email)
            XCTAssertFalse(mail.working)
            XCTAssertNil(mail.pendingEditor)
            mail.sheet = nil
            mail.sheetDismissed()
            MailCommand.reply.run(in: mail)
            try await ready { !mail.working }
            let reply = try XCTUnwrap(mail.editor)
            XCTAssertEqual(reply.account, work)
            XCTAssertTrue(reply.account.sample)
            XCTAssertEqual(reply.draft.threadId, row.threadId)
            reply.finish(discard: true, in: mail)
            try await ready { mail.editor == nil }
            XCTAssertNil(mail.failure)
        }
    }

    func testDoneArchivesOnlyTheTappedThreadAndUndoRestoresIt() async throws {
        try await withInbox { mail, _ in
            let keys = mail.rows.map(\.id)
            let row = try XCTUnwrap(mail.rows.dropFirst(2).first)
            mail.marked = [keys[0]]
            SwipeCommand.archive.run(row, in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == row.id })
            XCTAssertTrue(mail.rows.contains { $0.id == keys[0] })
            XCTAssertEqual(mail.selection, keys[0])
            XCTAssertEqual(SwipeCommand.archive.title, "Done")
            XCTAssertEqual(SwipeCommand.archive.icon(row), "checkmark")
            let receipt = try XCTUnwrap(mail.undo.last)
            mail.undoLast(receipt)
            try await settle(mail)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertNil(mail.failure)
        }
    }

    func testDonePreservesSavedReplyIdentityTextAndAttachments() async throws {
        try await withInbox { mail, engine in
            let row = try XCTUnwrap(mail.rows.first { $0.threadId == "quote" && $0.accountId == "work" })
            var saved: ComposeDraft = try await engine.call(
                .init(op: "compose", accountId: row.accountId, threadId: row.threadId, mode: .reply), lane: .write)
            saved.body = "Please review the attached proof."
            saved.attachments = [ComposeAttachment(name: "proof.txt", mime: "text/plain", data: "aGk=")]
            saved.revision += 1
            // Compose doesn't store the draft, so its first save is a creation.
            saved = try await engine.call(.init(op: "save", draft: saved, expectedRevision: -1), lane: .write)
            SwipeCommand.archive.run(row, in: mail)
            try await settle(mail)
            let after: ComposeDraft = try await engine.call(
                .init(op: "openDraft", accountId: row.accountId, draftId: saved.id), lane: .write)
            XCTAssertEqual(after, saved)
            XCTAssertFalse(mail.rows.contains { $0.id == row.id })
            mail.undoLast()
            try await settle(mail)
            XCTAssertTrue(mail.rows.contains { $0.id == row.id })
            XCTAssertNil(mail.failure)
        }
    }

    func testOnlyOpenedMessagesAndImageVersionsCanLoadAutomatically() async throws {
        try await withInbox { mail, _ in
            mail.search("800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            let key = try XCTUnwrap(mail.selection)
            var earlier = try XCTUnwrap(mail.messages.first { $0.id == "q1" })
            var latest = try XCTUnwrap(mail.messages.last)
            let remote = PictureLayout.Item(offset: 0, alt: "Order", remote: true)
            earlier.pictures = PictureLayout(version: "first", sender: nil, items: [remote])
            latest.pictures = PictureLayout(version: "original", sender: nil, items: [remote])
            mail.messages = [latest]
            mail.markReadOnOpen = false
            mail.readSelection()
            XCTAssertTrue(mail.openedImages(in: latest))

            // Backfill inserted a message. A second refresh changed the body in place.
            let backfill = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
            mail.finishThreadRead(.success([earlier, latest]), for: key, generation: backfill)
            XCTAssertFalse(mail.openedImages(in: earlier))
            XCTAssertTrue(mail.openedImages(in: latest))
            var replacement = latest
            replacement.pictures = PictureLayout(version: "updated", sender: nil, items: [remote])
            let update = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
            mail.finishThreadRead(.success([earlier, replacement]), for: key, generation: update)
            XCTAssertFalse(mail.openedImages(in: replacement))
            let scope = mail.imageScope(for: key)
            mail.allowVisibleImages(in: scope, message: latest)
            XCTAssertFalse(mail.openedImages(in: replacement))
            mail.allowVisibleImages(in: scope, message: earlier)
            XCTAssertTrue(mail.openedImages(in: earlier))
            XCTAssertFalse(mail.openedImages(in: replacement))
            mail.readSelection()
            XCTAssertTrue(mail.openedImages(in: replacement))
            mail.readerPresented = false
            XCTAssertFalse(mail.openedImages(in: earlier))
            XCTAssertFalse(mail.openedImages(in: replacement))
        }
    }

    func testCompactImageVisitWaitsForPresentationAndFollowsTheRequestedThreadOnly() async throws {
        try await withInbox { mail, _ in
            let key = try XCTUnwrap(mail.selection)
            var messages = mail.messages
            XCTAssertFalse(messages.isEmpty)
            guard !messages.isEmpty else { return }
            messages[0].pictures = PictureLayout(version: "first", sender: nil,
                                                 items: [.init(offset: 0, alt: "Order", remote: true)])
            mail.messages = []
            let first = try XCTUnwrap(mail.beginThreadRead(key, showMobile: true))
            let refreshed = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
            mail.finishThreadRead(.success(messages), for: key, generation: first)
            XCTAssertNil(mail.imageVisit)
            XCTAssertFalse(mail.openedImages(in: messages[0]))
            XCTAssertFalse(mail.mobileThread)
            mail.finishThreadRead(.success(messages), for: key, generation: refreshed)
            XCTAssertTrue(mail.mobileThread)
            XCTAssertEqual(mail.imageVisit, key)
            XCTAssertTrue(mail.openedImages(in: messages[0]))
            mail.leaveReader()
            XCTAssertFalse(mail.openedImages(in: messages[0]))
            let cancelled = try XCTUnwrap(mail.beginThreadRead(key, showMobile: true))
            mail.leaveReader()
            mail.finishThreadRead(.success(messages), for: key, generation: cancelled)
            XCTAssertNil(mail.imageVisit)
            XCTAssertFalse(mail.mobileThread)
        }
    }

    func testCompactImageVisitDoesNotAdoptChangedSettingsWhileWaitingForMail() async throws {
        try await withInbox { mail, _ in
            let key = try XCTUnwrap(mail.selection)
            let messages = mail.messages
            mail.messages = []
            _ = try XCTUnwrap(mail.beginThreadRead(key, showMobile: true))
            mail.readerImageChanges[key.accountId, default: 0] &+= 1
            let refreshed = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
            mail.finishThreadRead(.success(messages), for: key, generation: refreshed)
            XCTAssertTrue(mail.mobileThread)
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testDoneContinuesAnOpenSplitReaderWithoutOpeningListPreviews() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            let preview = try XCTUnwrap(mail.selection)
            XCTAssertNil(mail.imageVisit)
            mail.perform(.archive, label: "Done")
            try await settle(mail)
            XCTAssertNotEqual(mail.selection, preview)
            XCTAssertNil(mail.imageVisit)

            let current = try XCTUnwrap(mail.selection)
            mail.readSelection()
            XCTAssertEqual(mail.imageVisit, current)
            mail.perform(.archive, label: "Done")
            try await settle(mail)
            let next = try XCTUnwrap(mail.selection)
            XCTAssertNotEqual(next, current)
            XCTAssertEqual(mail.imageVisit, next)
            XCTAssertNil(mail.failure)
        }
    }

    func testReadingNewMailExplicitlyGrantsAnImageVisitInSplitView() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.threadId == "quote" && $0.accountId == "work" })
            mail.open(row.id)
            try await ready { mail.messages.last?.id == "q2" }
            let latest = mail.messages
            mail.showsSplitReader = true
            mail.messages = Array(latest.prefix(1))
            let generation = try XCTUnwrap(mail.beginThreadRead(row.id, showMobile: false))
            mail.finishThreadRead(.success(latest), for: row.id, generation: generation)
            XCTAssertTrue(mail.hasNewMessage)
            XCTAssertNil(mail.imageVisit)
            ReaderHistory().readLatest(in: mail)
            XCTAssertEqual(mail.imageVisit, row.id)
        }
    }

    func testReplyAndForwardRefreshInsteadOfTargetingAnUnseenMessage() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.threadId == "quote" && $0.accountId == "work" })
            mail.markReadOnOpen = false
            mail.open(row.id)
            try await ready { mail.messages.last?.id == "q2" }
            mail.readSelection()
            let full = mail.messages
            XCTAssertNotNil(full.last?.composeVersion)
            XCTAssertGreaterThan(full.count, 1)
            for mode in [ComposeMode.reply, .replyAll, .forward] {
                // The store has received q2, but the read for it hasn't drawn yet.
                mail.messages = Array(full.prefix(1))
                mail.compose(mode)
                try await ready { !mail.working }
                XCTAssertNil(mail.editor)
                XCTAssertNil(mail.pendingEditor)
                XCTAssertNil(mail.replyReview)
                XCTAssertNil(mail.failure)
                XCTAssertEqual(mail.notice?.message, MailFailure(code: "replyTargetChanged").errorDescription)
                mail.notice = nil
                try await ready { mail.hasNewMessage || mail.messages.last?.id == "q2" }
                mail.revealLatest()
                XCTAssertEqual(mail.selection, row.id)
            }
        }
    }

    func testReplacedReplySourceExpiresMenuPaletteAndSenderPicker() async throws {
        try await withInbox { mail, engine in
            let row = try XCTUnwrap(mail.rows.first { $0.threadId == "quote" && $0.accountId == "work" })
            let account = try XCTUnwrap(mail.accounts.first { $0.id == row.accountId })
            mail.markReadOnOpen = false
            // q2 can already be visible from a prefetch. Finish the read before
            // replacing its version so it can't undo the simulated change.
            let full: [MailMessage] = try await engine.call(.init(op: "thread", accountId: row.accountId, threadId: row.threadId))
            let generation = try XCTUnwrap(mail.beginThreadRead(row.id, showMobile: false))
            mail.finishThreadRead(.success(full), for: row.id, generation: generation)
            XCTAssertEqual(mail.messages.last?.id, "q2")
            mail.readSelection()
            mail.messages[full.count - 1].composeVersion = "previous"
            let menu = ReaderActions(row, in: mail)
            XCTAssertTrue(menu.enabled)
            let commands = [MailCommand.reply, .replyAll, .forward, .replyFrom, .replyAllFrom, .forwardFrom]
            let entries = commands.map { PaletteEntry($0, in: mail) }
            let done = PaletteEntry(.archive, in: mail)
            mail.messages = full
            for entry in entries {
                XCTAssertNil(entry.resolve(in: mail))
                menu.compose(entry.command)
                XCTAssertFalse(mail.working)
            }
            XCTAssertEqual(done.resolve(in: mail), .archive)

            // A refresh while addresses are loading must dismiss the request.
            mail.messages[full.count - 1].composeVersion = "previous"
            mail.chooseAddress(.forward)
            XCTAssertTrue(mail.working)
            mail.messages = full
            try await ready { !mail.working }
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.editor)

            // It can also arrive after the picker is on screen.
            mail.messages[full.count - 1].composeVersion = "previous"
            mail.chooseAddress(.forward)
            try await ready { !mail.working }
            XCTAssertEqual(mail.sheet, .chooseFrom)
            mail.announce("Done", receipt: "previous")
            mail.messages = full
            mail.compose(.forward, from: account, address: account.email)
            XCTAssertNil(mail.sheet)
            XCTAssertNil(mail.failure)
            XCTAssertEqual(mail.notice?.receipt, "previous")
            XCTAssertFalse(mail.working)
            XCTAssertNil(mail.editor)
            XCTAssertNil(mail.pendingEditor)
        }
    }

    func testDoneWaitsForNewMessageAcrossCommandSwipeDirectAndFilingActions() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first { $0.threadId == "quote" && $0.accountId == "work" })
            mail.open(row.id)
            try await ready { mail.messages.last?.id == "q2" }
            let latest = mail.messages
            mail.readSelection()
            mail.messages = Array(latest.prefix(1))
            let generation = try XCTUnwrap(mail.beginThreadRead(row.id, showMobile: false))
            mail.finishThreadRead(.success(latest), for: row.id, generation: generation)
            XCTAssertTrue(mail.hasNewMessage)
            XCTAssertFalse(MailCommand.archive.available(in: mail))
            XCTAssertFalse(SwipeCommand.archive.available(row, in: mail))
            let keys = mail.rows.map(\.id)
            MailCommand.archive.run(in: mail)
            SwipeCommand.archive.run(row, in: mail)
            mail.perform(.archive, label: "Done", on: [row.id])
            mail.presentFiling(for: row.id)
            XCTAssertEqual(mail.filingKeys, [row.id])
            mail.file(.archive, label: "Done")
            XCTAssertFalse(mail.hasPendingEdits)
            XCTAssertEqual(mail.selection, row.id)
            XCTAssertEqual(mail.rows.map(\.id), keys)
            XCTAssertTrue(mail.undo.isEmpty)
            mail.sheet = nil
            mail.revealLatest()
            XCTAssertTrue(MailCommand.archive.available(in: mail))
            MailCommand.archive.run(in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == row.id })
            XCTAssertNil(mail.failure)
        }
    }

    func testDoneFolderOffersMoveToInboxAndRestoresTheThread() async throws {
        try await withInbox { mail, _ in
            let row = try XCTUnwrap(mail.rows.first)
            SwipeCommand.archive.run(row, in: mail)
            try await settle(mail)
            mail.navigate(.archive, account: row.accountId)
            try await ready { !mail.fetching && mail.rows.contains { $0.id == row.id } }
            let done = try XCTUnwrap(mail.rows.first { $0.id == row.id })
            XCTAssertFalse(done.isInInbox)
            XCTAssertFalse(SwipeCommand.archive.available(done, in: mail))
            XCTAssertEqual(SwipeCommand.filing(done, in: mail), .moveToInbox)
            SwipeCommand.moveToInbox.run(done, in: mail)
            try await settle(mail)
            XCTAssertFalse(mail.rows.contains { $0.id == row.id })
            mail.navigate(.inbox, account: row.accountId)
            try await ready { !mail.fetching && mail.rows.contains { $0.id == row.id } }
            XCTAssertTrue(try XCTUnwrap(mail.rows.first { $0.id == row.id }).isInInbox)
            XCTAssertNil(mail.failure)
        }
    }

    func testReplyFromEarlierSearchResultStillUsesLatestAndReceivingAccount() async throws {
        try await withInbox { mail, _ in
            mail.search("800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            let row = try XCTUnwrap(mail.selectedRow)
            XCTAssertEqual(row.searchMatch?.earlier, true)
            let context = try XCTUnwrap(ReaderActionContext(key: row.id, messages: mail.messages, account: mail.currentAccount))
            mail.readSelection()
            MailCommand.reply.run(in: mail)
            try await ready { mail.editor != nil }
            let editor = try XCTUnwrap(mail.editor)
            let original = try await editor.original()
            XCTAssertEqual(original.message.id, context.latest.id)
            XCTAssertEqual(editor.account.id, row.accountId)
            XCTAssertEqual(editor.draft.accountId, row.accountId)
            XCTAssertEqual(editor.draft.threadId, row.threadId)
            editor.finish(discard: true, in: mail)
            try await ready { mail.editor == nil }
            XCTAssertNil(mail.failure)
        }
    }

    func testForwardFromEarlierSearchResultKeepsLatestAttachmentAndReceivingAccount() async throws {
        try await withInbox { mail, engine in
            mail.search("800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            let row = try XCTUnwrap(mail.selectedRow)
            let latest = try XCTUnwrap(mail.messages.last { $0.folder != "drafts" })
            XCTAssertEqual(row.forwardLabel, "Forward latest")
            XCTAssertFalse(latest.attachments.isEmpty)
            let request = try latest.attachmentRequest(at: 0)
            let expected: ComposeAttachment = try await engine.call(request)
            mail.readSelection()
            MailCommand.forward.run(in: mail)
            try await ready { mail.editor != nil }
            let editor = try XCTUnwrap(mail.editor)
            XCTAssertEqual(editor.account.id, row.accountId)
            XCTAssertEqual(editor.draft.accountId, row.accountId)
            XCTAssertNil(editor.draft.threadId)
            XCTAssertTrue(editor.draft.body.contains(latest.body))
            XCTAssertEqual(editor.draft.attachments, [expected])
            editor.finish(discard: true, in: mail)
            try await ready { mail.editor == nil }
            XCTAssertNil(mail.failure)
        }
    }
}
#endif
