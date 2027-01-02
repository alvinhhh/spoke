#if os(macOS)
import Observation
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

    func testRetryRestoresOnlyAnExplicitOpenUnderTheSameImageSettings() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.showsSplitReader = true
            let key = try XCTUnwrap(mail.selection)
            var receipt = try XCTUnwrap(mail.messages.last)
            receipt.pictures = PictureLayout(version: "invoice", sender: nil,
                                              items: [.init(offset: 0, alt: "Invoice", remote: true)])
            receipt.needsHtmlRefresh = true
            receipt.contentVersion = "receipt"
            mail.accounts = [MailAccount(id: key.accountId, provider: .imap, email: "work@example.test",
                                         name: "Work", aliases: [], signature: "", sample: false)]
            let target = try XCTUnwrap(mail.messageLoad(for: receipt))

            @MainActor func failFirstRead(explicit: Bool) throws {
                mail.messages = []
                let read = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
                if explicit { mail.readSelection() }
                mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: key, generation: read)
                XCTAssertNotNil(mail.threadFailure)
            }
            @MainActor func finishRead(allowed: Bool) throws {
                // A coalesced refresh supplies the body before the original read returns.
                let read = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
                mail.finishThreadRead(.success([receipt]), for: key, generation: read)
                XCTAssertEqual(mail.openedImages(in: receipt), allowed)
                XCTAssertEqual(mail.canRefreshFormatting(target), allowed)
            }

            try failFirstRead(explicit: false)
            mail.retryThread(key)
            try finishRead(allowed: false)
            try failFirstRead(explicit: true)
            try finishRead(allowed: false)
            try failFirstRead(explicit: true)
            mail.remoteImageSettingsChanged(for: key.accountId)
            mail.retryThread(key)
            try finishRead(allowed: false)
            try failFirstRead(explicit: true)
            mail.retryThread(key)
            try finishRead(allowed: true)

            // Return can follow a failed prefetch, with or without a saved copy.
            for cached in [false, true] {
                mail.showsSplitReader = false
                mail.readerPresented = false
                mail.messages = cached ? [receipt] : []
                let read = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
                mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: key, generation: read)
                mail.readSelection()
                XCTAssertFalse(mail.openedImages(in: receipt))
                mail.retryThread(key)
                try finishRead(allowed: true)
            }
            mail.readerPresented = false
            try failFirstRead(explicit: true)
            let retry = try XCTUnwrap(mail.beginThreadRead(key, showMobile: false))
            mail.finishThreadRead(.failure(MailFailure(code: "storage")), for: key, generation: retry)
            mail.retryThread(key)
            try finishRead(allowed: true)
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
            mail.remoteImageSettingsChanged(for: key.accountId)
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

    func testSavedReplyDoesNotDisqualifyTheReceiptOrGainItsImagePermission() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            var row = try XCTUnwrap(mail.selectedRow)
            let index = try XCTUnwrap(mail.messages.indices.last)
            let layout = PictureLayout(version: "receipt", sender: nil,
                                       items: [.init(offset: 0, alt: "Product", remote: true)])
            mail.messages[index].pictures = layout
            let receipt = mail.messages[index]
            let reply = MailMessage(id: "reply-draft", accountId: row.accountId, threadId: row.threadId,
                                    internetId: "", inReplyTo: receipt.id, references: [], from: "me@example.org",
                                    senderName: "Me", subject: "Re: Receipt", body: "Question", revision: "1",
                                    to: [], cc: [], at: row.at + 60, attachments: [], labels: [], unread: false,
                                    starred: false, pictures: layout, folder: "drafts")
            mail.messages.append(reply)
            XCTAssertTrue(mail.matchesReaderSummary(row))
            mail.readSelection()
            XCTAssertTrue(mail.openedImages(in: receipt))
            XCTAssertFalse(mail.openedImages(in: reply))

            row.count += 1
            XCTAssertFalse(mail.matchesReaderSummary(row))
            row.count -= 1
            row.at = reply.at
            XCTAssertFalse(mail.matchesReaderSummary(row))
        }
    }

    func testRapidDoneContinuesOnlyTheFinalSplitReader() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            let first = try XCTUnwrap(mail.selectedRow)
            let second = try XCTUnwrap(mail.rows.dropFirst().first)
            let third = try XCTUnwrap(mail.rows.dropFirst(2).first)
            mail.readSelection()
            mail.markReadOnOpen = true
            ReaderActions(first, in: mail).run(.archive)
            XCTAssertEqual(mail.selection, second.id)
            XCTAssertNil(mail.imageVisit)
            MailCommand.archive.run(in: mail)
            XCTAssertEqual(mail.selection, third.id)
            XCTAssertNil(mail.imageVisit)
            try await settle(mail)
            XCTAssertEqual(mail.undo.count, 2)
            XCTAssertEqual(mail.imageVisit, third.id)
            XCTAssertEqual(mail.selectedRow?.unread, third.unread)
        }
    }

    // Complete the neighbor read on this actor turn, before the queued edit
    // can return. Observing the next reset catches even a transient approval.
    @discardableResult
    private func doneWithCachedNeighbor(_ mail: Workspace, _ engine: MailEngine,
                                        then action: (MailRow) throws -> Void) async throws -> MailRow {
        mail.showsSplitReader = true
        mail.markReadOnOpen = false
        let first = try XCTUnwrap(mail.selection)
        let next = try XCTUnwrap(mail.rows.dropFirst().first)
        var cached: [MailMessage] = try await engine.call(.init(op: "thread", accountId: next.accountId, threadId: next.threadId))
        XCTAssertEqual(cached.count, next.count)
        let last = try XCTUnwrap(cached.indices.last)
        cached[last].pictures = PictureLayout(version: "cached", sender: nil,
                                              items: [.init(offset: 0, alt: "Receipt", remote: true)])
        cached[last].needsHtmlRefresh = true
        cached[last].contentVersion = "cached"
        let generation = try XCTUnwrap(mail.beginThreadRead(first, showMobile: false))
        mail.finishThreadRead(.success(mail.messages), for: first, generation: generation)
        mail.readSelection()
        mail.perform(.archive, label: "Done")
        XCTAssertEqual(mail.selection, next.id)
        mail.finishThreadRead(.success(cached), for: next.id, generation: generation + 1)
        XCTAssertEqual(mail.messages.last?.contentVersion, "cached")
        XCTAssertNil(mail.imageVisit)
        try action(next)
        return next
    }

    private func expectPassiveUntilDeparture(_ mail: Workspace) {
        // Trash resets the visit at receipt time, then changes selection
        // when the page arrives. Check both sides of that interval.
        withObservationTracking {
            _ = mail.readerVisitID
        } onChange: {
            MainActor.assumeIsolated { XCTAssertNil(mail.imageVisit) }
        }
        withObservationTracking {
            _ = mail.selection
        } onChange: {
            MainActor.assumeIsolated { XCTAssertNil(mail.imageVisit) }
        }
    }

    func testImmediateUndoNeverApprovesCachedNeighborAndReturnsToOpenedThread() async throws {
        try await withInbox { mail, engine in
            let first = try XCTUnwrap(mail.selection)
            let original = mail.messages
            try await doneWithCachedNeighbor(mail, engine) { _ in
                expectPassiveUntilDeparture(mail)
                mail.undoLast()
            }
            try await settle(mail)
            XCTAssertEqual(mail.selection, first)
            XCTAssertEqual(mail.imageVisit, first)
            XCTAssertEqual(mail.messages.map(\.body), original.map(\.body))
            XCTAssertTrue(mail.undo.isEmpty)
        }
    }

    func testImmediateTrashNeverApprovesCachedNeighbor() async throws {
        try await withInbox { mail, engine in
            let next = try await doneWithCachedNeighbor(mail, engine) { row in
                expectPassiveUntilDeparture(mail)
                ReaderActions(row, in: mail).run(.trash)
            }
            try await settle(mail)
            XCTAssertEqual(mail.undo.count, 2)
            XCTAssertFalse(mail.rows.contains { $0.id == next.id })
            mail.undoLast()
            try await settle(mail)
            XCTAssertEqual(mail.selection, next.id)
            XCTAssertNil(mail.imageVisit)
            mail.readSelection()
            XCTAssertEqual(mail.imageVisit, next.id)
        }
    }

    func testImmediateSwipeNeverApprovesCachedNeighborOrItsSuccessor() async throws {
        try await withInbox { mail, engine in
            let next = try await doneWithCachedNeighbor(mail, engine) { row in
                expectPassiveUntilDeparture(mail)
                SwipeCommand.archive.run(row, in: mail)
            }
            try await settle(mail)
            XCTAssertEqual(mail.undo.count, 2)
            XCTAssertFalse(mail.rows.contains { $0.id == next.id })
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testUnrelatedSwipeAndExplicitReopenPreserveReaderApproval() async throws {
        try await withInbox { mail, engine in
            let next = try await doneWithCachedNeighbor(mail, engine) { _ in
                SwipeCommand.archive.run(try XCTUnwrap(mail.rows.dropFirst(2).first), in: mail)
            }
            try await settle(mail)
            XCTAssertEqual(mail.imageVisit, next.id)
            try await doneWithCachedNeighbor(mail, engine) { _ in
                mail.undoLast()
                let reopened = try XCTUnwrap(mail.messages.last)
                mail.readSelection()
                XCTAssertTrue(mail.openedImages(in: reopened))
            }
            try await settle(mail)
            XCTAssertEqual(mail.selection, next.id)
            XCTAssertEqual(mail.imageVisit, next.id)
        }
    }

    func testImmediateUndoCompletesOnlyTheMatchingExplicitOpenWhileLoading() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            let first = try XCTUnwrap(mail.selection)
            let original = mail.messages
            for changed in [false, true] {
                mail.messages = []
                if changed { mail.rows[0].count += 1 }
                _ = try XCTUnwrap(mail.beginThreadRead(first, showMobile: false))
                mail.readSelection()
                mail.perform(.archive, label: "Done")
                mail.undoLast()
                try await settle(mail)
                XCTAssertEqual(mail.selection, first)
                XCTAssertEqual(mail.messages.map(\.body), original.map(\.body))
                XCTAssertEqual(mail.imageVisit, changed ? nil : first)
                mail.readSelection()
                XCTAssertEqual(mail.imageVisit, first)
            }
        }
    }

    func testDoneUndoAndRejectionRestoreOnlyOpenedVersions() async throws {
        try await withInbox { mail, engine in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            let key = try XCTUnwrap(mail.selection)
            var original = try XCTUnwrap(mail.messages.last)
            let image = PictureLayout.Item(offset: 0, alt: "Receipt", remote: true)
            original.pictures = PictureLayout(version: "opened", sender: nil, items: [image])
            var changed = original
            changed.pictures = PictureLayout(version: "replacement", sender: nil, items: [image])
            mail.messages = [original]
            mail.readSelection()
            mail.perform(.archive, label: "Done")
            mail.undoLast()
            try await settle(mail)
            XCTAssertEqual(mail.selection, key)
            XCTAssertTrue(mail.openedImages(in: original))
            XCTAssertFalse(mail.openedImages(in: changed))

            // A different window filed the same thread before the next press.
            let _: MailReceipt = try await engine.call(.init(op: "mutate", keys: [key], action: .archive), lane: .write)
            mail.perform(.archive, label: "Done")
            try await settle(mail)
            XCTAssertTrue(mail.undo.isEmpty)
            XCTAssertEqual(mail.selection, key)
            XCTAssertTrue(mail.openedImages(in: original))
            XCTAssertFalse(mail.openedImages(in: changed))
        }
    }

    func testSearchFilingRetainsOnlyOpenedImagesAndFormatting() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            mail.navigate(.all, account: "work", search: "800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            let key = try XCTUnwrap(mail.selection)
            var latest = try XCTUnwrap(mail.messages.last)
            var inserted = try XCTUnwrap(mail.messages.first { $0.id == "q1" })
            latest.pictures = PictureLayout(version: "opened", sender: nil,
                                            items: [.init(offset: 0, alt: "Receipt", remote: true)])
            latest.needsHtmlRefresh = true
            latest.contentVersion = "original"
            mail.messages = [latest]
            mail.readSelection()
            inserted.pictures = latest.pictures
            inserted.needsHtmlRefresh = true
            inserted.contentVersion = latest.contentVersion
            mail.messages = [inserted, latest]
            mail.presentFiling(for: key)
            mail.file(.archive, label: "Done")
            XCTAssertFalse(mail.readerImagesVisible)
            mail.sheet = nil
            try await settle(mail)
            XCTAssertEqual(mail.undo.count, 1)
            XCTAssertEqual(mail.selection, key)
            XCTAssertTrue(mail.openedImages(in: latest))
            XCTAssertFalse(mail.openedImages(in: inserted))

            // Only evaluate eligibility. No provider request is made.
            mail.accounts = [MailAccount(id: key.accountId, provider: .imap, email: "test@example.test",
                                         name: "Test", aliases: [], signature: "", sample: false)]
            XCTAssertTrue(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: latest))))
            XCTAssertFalse(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: inserted))))
            mail.applyCoverage(MailPage(rows: [], more: false, incomplete: true, offline: false, version: 1,
                                        offlineAccounts: ["personal"]))
            XCTAssertTrue(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: latest))))
            mail.applyCoverage(MailPage(rows: [], more: false, incomplete: true, offline: false, version: 2,
                                        offlineAccounts: [key.accountId]))
            XCTAssertFalse(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: latest))))
            mail.applyCoverage(MailPage(rows: [], more: false, incomplete: false, offline: false, version: 3))
            XCTAssertTrue(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: latest))))
            latest.contentVersion = "replaced"
            mail.messages = [latest]
            XCTAssertFalse(mail.canRefreshFormatting(try XCTUnwrap(mail.messageLoad(for: latest))))
        }
    }

    private func legacyMessage(_ sample: MailMessage, revision: String, content: String = "original",
                               labels: [String] = []) -> MailMessage {
        MailMessage(id: sample.id, accountId: sample.accountId, threadId: sample.threadId,
                    internetId: "", inReplyTo: "", references: [], from: sample.from, senderName: sample.senderName,
                    subject: sample.subject, body: sample.body, revision: revision, to: [], cc: [], at: sample.at,
                    attachments: [], labels: labels, unread: false, starred: false, needsHtmlRefresh: true,
                    contentVersion: content, folder: "inbox")
    }

    private func selectLegacyMessage(in mail: Workspace) throws -> MessageLoad {
        mail.showsSplitReader = true
        mail.markReadOnOpen = false
        let message = legacyMessage(try XCTUnwrap(mail.messages.last), revision: "1")
        mail.accounts = [MailAccount(id: message.accountId, provider: .imap, email: "test@example.test",
                                     name: "Test", aliases: [], signature: "", sample: false)]
        mail.messages = [message]
        return try XCTUnwrap(mail.messageLoad(for: message))
    }

    private func openLegacyMessage(in mail: Workspace) throws -> MessageLoad {
        let target = try selectLegacyMessage(in: mail)
        mail.readSelection()
        XCTAssertTrue(mail.canRefreshFormatting(target))
        return target
    }

    func testOfflineFormattingDelayFollowsOnlyTheOpenedBodyAndAccount() async throws {
        try await withInbox { mail, _ in
            let target = try selectLegacyMessage(in: mail)
            mail.offline = true
            XCTAssertNil(mail.formattingDelay(for: target))
            mail.readSelection()
            XCTAssertEqual(mail.formattingDelay(for: target), .offline)
            XCTAssertFalse(mail.canRefreshFormatting(target))

            mail.applyCoverage(MailPage(rows: [], more: false, incomplete: true, offline: false, version: 1,
                                        offlineAccounts: [target.account.id]))
            XCTAssertEqual(mail.formattingDelay(for: target), .offline)
            mail.applyCoverage(MailPage(rows: [], more: false, incomplete: true, offline: false, version: 2,
                                        offlineAccounts: ["another-account"]))
            XCTAssertNil(mail.formattingDelay(for: target))
            XCTAssertTrue(mail.canRefreshFormatting(target))
            XCTAssertNil(mail.loadingMessage)

            mail.offline = true
            let replacement = legacyMessage(try XCTUnwrap(mail.messages.last), revision: "2", content: "new")
            mail.messages = [replacement]
            XCTAssertNil(mail.formattingDelay(for: target))
            XCTAssertNil(mail.formattingDelay(for: try XCTUnwrap(mail.messageLoad(for: replacement))))
        }
    }

    func testProviderFormattingDelayClearsOnRecoveryOrExpiry() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let busy = MailFailure(code: "rateLimited")
            mail.syncFailed(target.account, busy)
            XCTAssertEqual(mail.formattingDelay(for: target), .providerRetry)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            mail.syncSucceeded(target.account, ProviderResult(more: false, changed: 0, incomplete: nil))
            XCTAssertNil(mail.formattingDelay(for: target))
            XCTAssertTrue(mail.canRefreshFormatting(target))

            mail.syncFailed(target.account, busy, now: .now.addingTimeInterval(-SyncRecovery.fallback - 1))
            XCTAssertNil(mail.formattingDelay(for: target))
            XCTAssertTrue(mail.canRefreshFormatting(target))
            XCTAssertNil(mail.loadingMessage)
        }
    }

    func testSavedProviderPauseAppliesEvenWhenOlderMailIsComplete() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let deadline = Int64(Date.now.timeIntervalSince1970) + 600
            mail.noteLastCheck(MailStatus(incomplete: false, offline: false, localAI: false,
                                          deviceModel: nil, pending: 0, failed: 0, conflicts: [],
                                          retryAfter: deadline), for: target.account)
            XCTAssertNil(mail.coverageNote(target.account))
            XCTAssertEqual(mail.formattingDelay(for: target), .providerRetry)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            mail.syncFailed(target.account, MailFailure(code: "rateLimited"))
            let expiry = Date(timeIntervalSince1970: TimeInterval(deadline))
            XCTAssertEqual(mail.formattingResumeDate(for: target), expiry)
            XCTAssertNil(mail.formattingDelay(for: target, at: expiry))
            XCTAssertFalse(mail.canRefreshFormatting(target))
            mail.noteLastCheck(MailStatus(incomplete: false, offline: false, localAI: false,
                                          deviceModel: nil, pending: 0, failed: 0, conflicts: [],
                                          retryAfter: nil), for: target.account)
            mail.syncSucceeded(target.account, ProviderResult(more: false, changed: 0, incomplete: false))
            XCTAssertTrue(mail.canRefreshFormatting(target))
        }
    }

    func testExpiredSignInDoesNotLookLikeAnOfflineReceipt() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            mail.offline = true
            mail.syncFailed(target.account, MailFailure(code: "unauthorized"))
            XCTAssertNil(mail.formattingDelay(for: target))
            XCTAssertFalse(mail.canRefreshFormatting(target))
        }
    }

    func testFailedAutomaticFormattingGetsOnlyOneRetryAfterTheRightMailboxRecovers() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let other = MailAccount(id: "spare", provider: .imap, email: "other@example.test",
                                    name: "", aliases: [], signature: "", sample: false)
            mail.accounts.append(other)
            let good = ProviderResult(more: false, changed: 0, incomplete: false)
            let load = try XCTUnwrap(mail.loadMessage(target, automatic: true) { _ in throw MailFailure(code: "offline") })
            await load.value
            XCTAssertNotNil(mail.messageLoadIssue(for: target))
            mail.syncSucceeded(other, good)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            mail.syncSucceeded(target.account, good, started: .now.addingTimeInterval(-60))
            XCTAssertFalse(mail.canRefreshFormatting(target))
            let deferred = ProviderResult(more: false, changed: 0, incomplete: true,
                                          resumeAt: Int64(Date.now.timeIntervalSince1970) + 10)
            mail.syncSucceeded(target.account, deferred)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            // Outlook can verify the login while folder reads are still failing.
            let partial = try JSONDecoder().decode(ProviderResult.self, from: Data(
                #"{"more":true,"changed":0,"incomplete":true,"partial":true}"#.utf8
            ))
            mail.syncSucceeded(target.account, partial)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            XCTAssertNotNil(mail.messageLoadIssue(for: target))
            mail.sheet = .accounts
            mail.syncSucceeded(target.account, ProviderResult(more: true, changed: 1, incomplete: true))
            XCTAssertFalse(mail.canRefreshFormatting(target))
            XCTAssertNil(mail.loadingMessage)
            mail.sheet = nil
            XCTAssertNil(mail.messageLoadIssue(for: target))
            XCTAssertTrue(mail.canRefreshFormatting(target))
            let retry = try XCTUnwrap(mail.loadMessage(target, automatic: true) { _ in throw MailFailure(code: "offline") })
            await retry.value
            mail.syncSucceeded(target.account, good)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            XCTAssertNotNil(mail.messageLoadIssue(for: target))
        }
    }

    func testFormattingRecoveryNeverRetriesAReplacementBodyOrAnExplicitRequest() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let first = try XCTUnwrap(mail.loadMessage(target, automatic: true) { _ in throw MailFailure(code: "rateLimited") })
            await first.value
            let replacement = legacyMessage(try XCTUnwrap(mail.messages.last), revision: "2", content: "different")
            mail.messages = [replacement]
            let next = try XCTUnwrap(mail.messageLoad(for: replacement))
            let good = ProviderResult(more: false, changed: 0, incomplete: false)
            mail.syncSucceeded(target.account, good)
            XCTAssertFalse(mail.canRefreshFormatting(target))
            XCTAssertFalse(mail.canRefreshFormatting(next))
            mail.readSelection()
            XCTAssertTrue(mail.canRefreshFormatting(next))
            let requested = try XCTUnwrap(mail.loadMessage(next) { _ in throw MailFailure(code: "offline") })
            await requested.value
            mail.syncSucceeded(target.account, good)
            XCTAssertFalse(mail.canRefreshFormatting(next))
            XCTAssertNotNil(mail.messageLoadIssue(for: next))
        }
    }

    func testFormattingDelaySkipsManualChecksSavedLayoutsAndFailures() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let original = try XCTUnwrap(mail.messages.last)
            mail.offline = true
            var plain = original
            plain.needsHtmlRefresh = nil
            XCTAssertNil(mail.messageLoad(for: plain))
            plain.canRequestHtml = true
            var saved = savedLayout(original, revision: "1")
            saved.needsHtmlRefresh = true
            var unavailable = original
            unavailable.htmlRefreshIssue = "notFound"
            for message in [plain, saved, unavailable] {
                mail.messages = [message]
                let request = try XCTUnwrap(mail.messageLoad(for: message))
                XCTAssertNil(mail.formattingDelay(for: request))
            }

            mail.messages = [original]
            mail.offline = false
            try await withPausedLoad(target, in: mail, currentOnResume: true) { _, _ in
                mail.offline = true
                XCTAssertNil(mail.formattingDelay(for: target))
            }
            XCTAssertNotNil(mail.messageLoadIssue(for: target))
            XCTAssertNil(mail.formattingDelay(for: target))
        }
    }

    private func withPausedLoad(
        _ target: MessageLoad, in mail: Workspace, currentOnResume: Bool,
        _ check: @MainActor (Task<Void, Never>, @MainActor () async -> Void) async throws -> Void
    ) async throws {
        var pending: CheckedContinuation<Void, Never>?
        let task = try XCTUnwrap(mail.loadMessage(target, using: { isCurrent in
            XCTAssertTrue(isCurrent())
            try Task.checkCancellation()
            await withCheckedContinuation { pending = $0 }
            XCTAssertEqual(isCurrent(), currentOnResume)
            throw MailFailure(code: "offline")
        }))
        @MainActor func finish() async {
            pending?.resume()
            pending = nil
            await task.value
        }
        do {
            try await ready { pending != nil }
            try await check(task, finish)
        } catch {
            task.cancel()
            await finish()
            throw error
        }
        await finish()
    }

    private func savedLayout(_ sample: MailMessage, revision: String, content: String = "original") -> MailMessage {
        var message = legacyMessage(sample, revision: revision, content: content)
        message.readerHtml = "<h2>Order 41</h2>"
        message.htmlVersion = 1
        message.canRequestHtml = true
        message.needsHtmlRefresh = nil
        return message
    }

    func testSavedLayoutRequiresAnExplicitRefreshAndKeepsItsContentOnFailure() async throws {
        try await withInbox { mail, _ in
            _ = try openLegacyMessage(in: mail)
            let saved = savedLayout(try XCTUnwrap(mail.messages.last), revision: "1")
            mail.messages = [saved]
            let request = try XCTUnwrap(mail.messageLoad(for: saved))
            XCTAssertFalse(mail.canRefreshFormatting(request))
            XCTAssertFalse(request.loadForSender)
            mail.refreshFormattingIfNeeded(request)
            XCTAssertNil(mail.loadingMessage)
            let first = try XCTUnwrap(mail.loadMessage(request, using: { current in
                XCTAssertTrue(current())
                throw MailFailure(code: "offline")
            }))
            await first.value
            XCTAssertNotNil(mail.messageLoadIssue(for: request))
            XCTAssertEqual(mail.messages.last?.readerHtml, saved.readerHtml)
            XCTAssertFalse(mail.canRefreshFormatting(request))
            var replaced = saved
            replaced.contentVersion = "replacement"
            mail.messages = [replaced]
            XCTAssertNil(mail.loadMessage(request, using: { _ in
                XCTFail("A stale action must not fetch the replacement")
                throw MailFailure(code: "offline")
            }))
            let next = try XCTUnwrap(mail.messageLoad(for: replaced))
            XCTAssertNil(mail.messageLoadIssue(for: next))
            XCTAssertFalse(mail.canRefreshFormatting(next))
        }
    }

    func testSavedLayoutRetainsManualRetryAcrossAFlagChangeOnly() async throws {
        try await withInbox { mail, _ in
            _ = try openLegacyMessage(in: mail)
            let original = savedLayout(try XCTUnwrap(mail.messages.last), revision: "1")
            mail.messages = [original]
            let first = try XCTUnwrap(mail.messageLoad(for: original))
            XCTAssertEqual(mail.formattingAction(for: first), "Refresh formatting")
            let flagged = savedLayout(original, revision: "2")
            try await withPausedLoad(first, in: mail, currentOnResume: false) { _, _ in
                XCTAssertEqual(mail.formattingAction(for: first), "Loading original…")
                mail.messages = [flagged]
            }
            let retry = try XCTUnwrap(mail.messageLoad(for: flagged))
            XCTAssertEqual(mail.formattingAction(for: retry), "Retry formatting")
            XCTAssertNil(mail.messageLoadIssue(for: retry))
            XCTAssertFalse(mail.canRefreshFormatting(retry))
            let replacement = savedLayout(original, revision: "2", content: "replacement")
            mail.messages = [replacement]
            let fresh = try XCTUnwrap(mail.messageLoad(for: replacement))
            XCTAssertEqual(mail.formattingAction(for: fresh), "Refresh formatting")
        }
    }

    func testFormattingRetriesChangedRevisionOnlyForOpenedContent() async throws {
        try await withInbox { mail, _ in
            let first = try openLegacyMessage(in: mail)
            let revised = legacyMessage(try XCTUnwrap(mail.messages.last), revision: "2")
            try await withPausedLoad(first, in: mail, currentOnResume: false) { _, _ in
                mail.messages = [revised]
            }
            XCTAssertNil(mail.messageLoadIssue(for: first))
            let next = try XCTUnwrap(mail.messageLoad(for: revised))
            XCTAssertTrue(mail.canRefreshFormatting(next))
            let retry = try XCTUnwrap(mail.loadMessage(next, using: { _ in throw MailFailure(code: "offline") }))
            await retry.value
            XCTAssertNotNil(mail.messageLoadIssue(for: next))
            XCTAssertNil(mail.loadingMessage)
            XCTAssertFalse(mail.canRefreshFormatting(next))

            let flagged = legacyMessage(revised, revision: "3")
            mail.messages = [flagged]
            let flaggedTarget = try XCTUnwrap(mail.messageLoad(for: flagged))
            XCTAssertEqual(mail.messageLoadIssue(for: flaggedTarget), mail.messageLoadIssue(for: next))
            XCTAssertFalse(mail.canRefreshFormatting(flaggedTarget))

            let changed = legacyMessage(revised, revision: "3", content: "replacement")
            mail.messages = [changed]
            let replacement = try XCTUnwrap(mail.messageLoad(for: changed))
            XCTAssertFalse(mail.canRefreshFormatting(replacement))
            mail.readSelection()
            XCTAssertTrue(mail.canRefreshFormatting(replacement))
        }
    }

    private func formattedReceipt(in mail: Workspace) throws -> MailMessage {
        var receipt = try XCTUnwrap(mail.messages.last)
        receipt.needsHtmlRefresh = nil
        receipt.readerHtml = "<p>Invoice</p>"
        receipt.pictures = PictureLayout(version: "invoice", sender: nil,
                                         items: [.init(offset: 0, alt: "Invoice", remote: true)])
        return receipt
    }

    func testFormattingReceiptCanArriveAfterTheUpdatedMessage() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { current in
                let read = try XCTUnwrap(mail.beginThreadRead(target.key, showMobile: false))
                mail.finishThreadRead(.success([receipt]), for: target.key, generation: read)
                XCTAssertFalse(current())
                XCTAssertFalse(mail.openedImages(in: receipt))
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertTrue(mail.openedImages(in: receipt))
            var replacement = receipt
            replacement.pictures = PictureLayout(version: "other", sender: nil, items: [])
            XCTAssertFalse(mail.openedImages(in: replacement))
            mail.readerImageChanges[target.key.accountId, default: 0] &+= 1
            XCTAssertFalse(mail.openedImages(in: receipt))
        }
    }

    func testImageSettingsKeepOnlyOpenedPicturesAfterFormatting() async throws {
        try await withInbox { mail, _ in
            mail.search("800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            var sibling = try XCTUnwrap(mail.messages.last)
            mail.messages = [try XCTUnwrap(mail.messages.first { $0.id == "q1" })]
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            sibling.pictures = receipt.pictures
            let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                mail.messages = [receipt, sibling]
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertTrue(mail.openedImages(in: receipt))
            XCTAssertFalse(mail.openedImages(in: sibling))

            let original = mail.imageScope(for: target.key)
            mail.sheet = .options
            mail.remoteImageSettingsChanged(for: target.account.id)
            mail.remoteImageSettingsChanged(for: target.account.id)
            mail.sheet = nil
            let updated = mail.imageScope(for: target.key)
            XCTAssertEqual(updated.visit, original.visit)
            XCTAssertEqual(updated.settings, original.settings + 2)
            XCTAssertTrue(mail.openedImages(in: receipt))
            mail.allowVisibleImages(in: original, message: sibling)
            XCTAssertFalse(mail.openedImages(in: sibling))

            mail.allowVisibleImages(in: updated, message: sibling)
            mail.remoteImageSettingsChanged(for: target.account.id)
            XCTAssertTrue(mail.openedImages(in: sibling))
            XCTAssertTrue(mail.openedImages(in: receipt))
            var replacement = receipt
            replacement.pictures = PictureLayout(version: "replacement", sender: nil, items: [])
            XCTAssertFalse(mail.openedImages(in: replacement))
        }
    }

    func testImageSettingsOnlyAffectTheOwningAccountAndExplicitVisit() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                mail.messages = [receipt]
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            let original = mail.imageScope(for: target.key)
            mail.remoteImageSettingsChanged(for: "other-account")
            XCTAssertEqual(mail.readerImageChanges["other-account"], 1)
            XCTAssertEqual(mail.imageScope(for: target.key), original)
            XCTAssertTrue(mail.openedImages(in: receipt))

            mail.selection = nil
            mail.selection = target.key
            mail.remoteImageSettingsChanged(for: target.account.id)
            XCTAssertNil(mail.imageVisit)
            XCTAssertFalse(mail.openedImages(in: receipt))
        }
    }

    func testImageSettingsDiscardReceiptsForLateOrUnavailableBodies() async throws {
        for unavailable in [false, true] {
            try await withInbox { mail, _ in
                let target = try openLegacyMessage(in: mail)
                let receipt = try formattedReceipt(in: mail)
                var shown = legacyMessage(receipt, revision: "2", labels: unavailable ? ["spoke:body-unavailable"] : [])
                shown.pictures = unavailable ? receipt.pictures : PictureLayout(version: "other", sender: nil, items: [])
                let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                    mail.messages = [shown]
                    return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
                }))
                await task.value
                XCTAssertTrue(mail.openedImages(in: receipt))
                XCTAssertFalse(mail.openedImages(in: shown))
                mail.remoteImageSettingsChanged(for: target.account.id)
                mail.messages = [receipt]
                XCTAssertFalse(mail.openedImages(in: receipt))
                XCTAssertFalse(mail.openedImages(in: shown))
            }
        }
    }

    func testImageSettingsDiscardAnInFlightFormattingReceipt() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                mail.messages = [receipt]
                mail.remoteImageSettingsChanged(for: target.account.id)
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertFalse(mail.openedImages(in: receipt))
        }
    }

    func testUndoRestoresTheDownloadedPicturesOnlyForTheOriginalReceipt() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                mail.messages = [receipt]
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertTrue(mail.openedImages(in: receipt))
            mail.perform(.archive, label: "Done")
            mail.undoLast()
            try await settle(mail)
            XCTAssertEqual(mail.selection, target.key)
            XCTAssertTrue(mail.openedImages(in: receipt))
            var edited = receipt
            edited.pictures = PictureLayout(version: "edited", sender: nil, items: [])
            XCTAssertFalse(mail.openedImages(in: edited))
        }
    }

    func testFinishingWhileComposingUpdatesTheLocalCopyWithoutClosingTheEditor() async throws {
        try await withInbox { mail, engine in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let editor = EditorSession(engine: engine,
                draft: ComposeDraft(id: "draft", accountId: target.account.id, revision: 1),
                account: target.account, sender: target.account.email, existing: false)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { current in
                mail.editor = editor
                XCTAssertFalse(current())
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertTrue(mail.editor === editor)
            XCTAssertFalse(mail.readerImagesVisible)
            XCTAssertFalse(mail.messages.contains { $0.needsHtmlRefresh == true })
            mail.editor = nil
            XCTAssertTrue(mail.openedImages(in: receipt))
        }
    }

    func testFormattingReceiptSurvivesALocalReadFailureInTheSameVisit() async throws {
        try await withInbox { mail, engine in
            let target = try openLegacyMessage(in: mail)
            let receipt = try formattedReceipt(in: mail)
            let task = try XCTUnwrap(mail.loadMessage(target, using: { _ in
                await engine.shutdown()
                return ProviderResult(more: false, changed: 1, incomplete: nil, readerImageVersion: "invoice")
            }))
            await task.value
            XCTAssertNotNil(mail.threadFailure)
            XCTAssertFalse(mail.readerImagesVisible)
            mail.retryThread(target.key)
            let read = try XCTUnwrap(mail.beginThreadRead(target.key, showMobile: false))
            mail.finishThreadRead(.success([receipt]), for: target.key, generation: read)
            XCTAssertTrue(mail.openedImages(in: receipt))
            mail.selection = nil
            XCTAssertFalse(mail.openedImages(in: receipt))
        }
    }

    func testCancelledFormattingLoadCannotClearTheSameTargetOnReturn() async throws {
        try await withInbox { mail, _ in
            let target = try openLegacyMessage(in: mail)
            try await withPausedLoad(target, in: mail, currentOnResume: false) { old, finishOld in
                mail.selection = nil
                XCTAssertTrue(old.isCancelled)
                XCTAssertNil(mail.loadingMessage)
                mail.selection = target.key
                mail.readSelection()
                XCTAssertTrue(mail.canRefreshFormatting(target))
                try await withPausedLoad(target, in: mail, currentOnResume: true) { _, _ in
                    await finishOld()
                    XCTAssertEqual(mail.loadingMessage, target)
                    XCTAssertNil(mail.messageLoadIssue(for: target))
                }
            }
            XCTAssertNil(mail.loadingMessage)
            XCTAssertNotNil(mail.messageLoadIssue(for: target))
        }
    }

    func testAnotherMessageLoadKeepsTheFirstRetryInTheSameConversation() async throws {
        try await withInbox { mail, _ in
            mail.markReadOnOpen = false
            mail.search("800")
            try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
            let earlier = legacyMessage(try XCTUnwrap(mail.messages.first { $0.id == "q1" }), revision: "1")
            let latest = try openLegacyMessage(in: mail)
            mail.messages.insert(earlier, at: 0)
            mail.readSelection()
            let first = try XCTUnwrap(mail.messageLoad(for: earlier))
            let unavailable = MailFailure(code: "offline")
            let one = try XCTUnwrap(mail.loadMessage(first, using: { _ in throw unavailable }))
            await one.value
            let two = try XCTUnwrap(mail.loadMessage(latest, using: { _ in throw MailFailure(code: "rateLimited") }))
            await two.value
            XCTAssertEqual(mail.messageLoadIssue(for: first), MessageLoad.failure(unavailable))
            XCTAssertEqual(mail.messageLoadIssue(for: latest), MessageLoad.failure(MailFailure(code: "rateLimited")))
            XCTAssertFalse(mail.canRefreshFormatting(first))
            XCTAssertFalse(mail.canRefreshFormatting(latest))
            mail.selection = nil
            XCTAssertNil(mail.messageLoadIssue(for: first))
            XCTAssertNil(mail.messageLoadIssue(for: latest))
        }
    }

    func testReaderSnoozeTrashAndMoveFollowOnlyTheExpectedNeighbor() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            mail.readSelection()
            let next = try XCTUnwrap(mail.rows.dropFirst().first)
            ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail).run(.snooze)
            mail.confirmSnooze(mail.snoozeRequest, until: Date(timeIntervalSinceNow: 3600))
            try await settle(mail)
            XCTAssertEqual(mail.imageVisit, next.id)
            for _ in 0..<2 {
                let neighbor = try XCTUnwrap(mail.rows.dropFirst().first)
                ReaderActions(try XCTUnwrap(mail.selectedRow), in: mail).run(.trash)
                try await settle(mail)
                XCTAssertEqual(mail.imageVisit, neighbor.id)
            }
            mail.navigate(.trash, account: nil)
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
            mail.readSelection()
            let remaining = try XCTUnwrap(mail.rows.dropFirst().first)
            let key = try XCTUnwrap(mail.selection)
            mail.presentFiling(for: key)
            mail.file(.restore, label: "Moved to Inbox")
            mail.sheet = nil
            try await settle(mail)
            XCTAssertEqual(mail.imageVisit, remaining.id)

            // A stale list has a different neighbor than the page returned by the store.
            mail.navigate(.inbox, account: nil)
            try await settle(mail)
            let actual = try XCTUnwrap(mail.rows.dropFirst().first)
            let stale = try XCTUnwrap(mail.rows.dropFirst(2).first)
            mail.rows.swapAt(1, 2)
            XCTAssertNotEqual(stale.id, actual.id)
            mail.readSelection()
            mail.perform(.trash, label: "Moved to Trash")
            try await settle(mail)
            XCTAssertEqual(mail.selection, actual.id)
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testListBatchAndUnrelatedUndoLeavePreviewsPassive() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            mail.readSelection()
            SwipeCommand.archive.run(try XCTUnwrap(mail.selectedRow), in: mail)
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
            mail.undoLast()
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
            mail.readSelection()
            mail.marked = Set(mail.rows.prefix(2).map(\.id))
            mail.perform(.archive, label: "Done")
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
            mail.undoLast()
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)

            mail.readSelection()
            mail.perform(.archive, label: "Done")
            try await settle(mail)
            let anchor = try XCTUnwrap(mail.selectedRow)
            mail.perform(.star(!anchor.starred), label: "Star")
            try await settle(mail)
            mail.open(try XCTUnwrap(mail.rows.first { $0.id != anchor.id }).id)
            mail.undoLast()
            try await settle(mail)
            XCTAssertEqual(mail.selection, anchor.id)
            XCTAssertNil(mail.imageVisit)
        }
    }

    func testPendingDoneCannotFollowSettingsNavigationOrAReplacementRead() async throws {
        try await withInbox { mail, _ in
            mail.showsSplitReader = true
            mail.markReadOnOpen = false
            mail.readSelection()
            mail.perform(.archive, label: "Done")
            let next = try XCTUnwrap(mail.selection)
            mail.remoteImageSettingsChanged(for: next.accountId)
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)

            mail.readSelection()
            mail.perform(.archive, label: "Done")
            mail.open(try XCTUnwrap(mail.selection))
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)

            mail.readSelection()
            mail.perform(.archive, label: "Done")
            mail.sheet = .options
            try await settle(mail)
            mail.sheet = nil
            XCTAssertNil(mail.imageVisit)

            mail.readSelection()
            mail.perform(.archive, label: "Done")
            mail.search("800")
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
            mail.undoLast()
            try await settle(mail)
            XCTAssertNil(mail.imageVisit)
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
