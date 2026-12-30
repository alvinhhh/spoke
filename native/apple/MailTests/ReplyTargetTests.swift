import Foundation
#if os(macOS)
import SwiftUI
#endif
import XCTest
@testable import Spoke

@MainActor
final class ReplyTargetTests: XCTestCase {
    private func message(name: String, from: String = "maya@example.test", at: Int64 = 1_764_770_400) throws -> MailMessage {
        let fields: [String: Any] = [
            "id": "q1", "accountId": "work", "threadId": "quote", "internetId": "", "inReplyTo": "",
            "references": [String](), "from": from, "senderName": name, "subject": "Quote", "body": "Text",
            "revision": "1", "to": [String](), "cc": [String](), "at": at, "attachments": [String](),
            "labels": [String](), "unread": false, "starred": false, "folder": "inbox"
        ]
        return try JSONDecoder().decode(MailMessage.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    func testSenderIsOneBoundedVisibleLine() throws {
        let forged = try XCTUnwrap(ReplyTarget(message(name: "Maya\r\n\u{202E}Chen\u{2069}\t\u{200B} Ltd")))
        XCTAssertEqual(forged.sender, "Maya Chen Ltd")
        XCTAssertEqual(forged.address, "maya@example.test")
        let long = try XCTUnwrap(ReplyTarget(message(name: String(repeating: "a", count: 5_000))))
        XCTAssertEqual(long.sender.count, 120)
    }

    func testUnusableFieldsFallBack() throws {
        let unnamed = try XCTUnwrap(ReplyTarget(message(name: "\u{200D} \u{202E}")))
        XCTAssertEqual(unnamed.sender, "maya@example.test")
        XCTAssertNil(unnamed.address)
        XCTAssertNil(ReplyTarget(try message(name: "", from: " \n")))
        XCTAssertNil(ReplyTarget(try message(name: "Maya", at: 0)))
    }

    func testYearIsLeftOutOnlyInTheSameYear() throws {
        let target = try XCTUnwrap(ReplyTarget(message(name: "Maya")))
        let locale = Locale(identifier: "en_US")
        XCTAssertFalse(target.time(locale, now: target.date).contains("2025"))
        XCTAssertTrue(target.time(locale, now: target.date.addingTimeInterval(400 * 86_400)).contains("2025"))
        XCTAssertTrue(target.details(locale).contains("2025"))
    }

    private func openReply() async throws -> Workspace {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let mail = Workspace()
        let key = Data(repeating: 39, count: 32).base64EncodedString()
        let engine = try await MailEngine.open(directory: directory, key: key)
        addTeardownBlock {
            await engine.shutdown()
            try? FileManager.default.removeItem(at: directory)
        }
        mail.engine = engine
        try await mail.installSample()
        mail.loading = false
        try await ready { !mail.fetching && !mail.messages.isEmpty }
        mail.search("800")
        try await ready { !mail.fetching && mail.messages.last?.id == "q2" }
        mail.readSelection()
        mail.compose(.reply)
        try await ready { mail.editor != nil }
        return mail
    }

    func testReplyChangeInvalidatesWritingBeforeTheReaderRefreshes() async throws {
        let mail = try await openReply()
        let editor = try XCTUnwrap(mail.editor)
        let key = MailKey(accountId: editor.account.id, threadId: try XCTUnwrap(editor.replyThread))
        let visible = mail.messages
        let version = editor.writingVersion(for: visible)
        let loading = editor.writingVersion(for: [])
        XCTAssertFalse(version.sources.isEmpty)
        XCTAssertTrue(loading.sources.isEmpty)
        let other = MailKey(accountId: "other", threadId: key.threadId)
        editor.observeReplyChanges(.init(keys: [other], version: 1, reset: false))
        XCTAssertEqual(editor.writingVersion(for: visible), version)
        editor.observeReplyChanges(.init(keys: [key], version: 2, reset: false))
        let pending = editor.writingVersion(for: visible)
        XCTAssertNotEqual(pending.token, version.token)
        XCTAssertEqual(pending.sources, version.sources)
        XCTAssertNotEqual(editor.writingVersion(for: []).token, loading.token)
        XCTAssertTrue(editor.writingVersion(for: []).sources.isEmpty)
        XCTAssertEqual(mail.messages, visible)
    }

    #if os(macOS)
    private func messageEditors(in view: NSView) -> [MessageTextView] {
        if let body = view as? MessageTextView { return [body] }
        return view.subviews.flatMap { messageEditors(in: $0) }
    }

    func testEditingInsideReaderKeepsFocusAndCaretWhileExpanding() async throws {
        let mail = try await openReply()
        let editor = try XCTUnwrap(mail.readerEditor)
        let key = try XCTUnwrap(mail.selection)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 810, height: 780),
                              styleMask: .titled, backing: .buffered, defer: false)
        let host = NSHostingView(rootView: ReadingPane().environment(mail))
        host.sizingOptions = []
        window.contentView = host
        defer { window.contentView = nil }
        try await ready {
            host.layoutSubtreeIfNeeded()
            return editor.replyTarget != nil && window.firstResponder is MessageTextView
        }
        let body = try XCTUnwrap(window.firstResponder as? MessageTextView)
        let before = body.string
        let range = body.selectedRange()
        body.insertText("Hi", replacementRange: range)
        let after = body.string
        XCTAssertNotEqual(before, after)
        let caret = body.selectedRange()
        for expanded in [true, false] {
            editor.expandedReply = expanded
            await Task.yield()
            host.layoutSubtreeIfNeeded()
            XCTAssertEqual(self.messageEditors(in: host), [body])
            XCTAssertTrue(window.firstResponder === body)
            XCTAssertEqual(body.string, after)
            XCTAssertEqual(body.selectedRange(), caret)
            XCTAssertEqual(mail.selection, key)
            XCTAssertTrue(mail.readerEditor === editor)
        }
        try await editor.flush()
        mail.selection = MailKey(accountId: "different", threadId: key.threadId)
        XCTAssertNil(mail.readerEditor)
        XCTAssertTrue(mail.editor === editor)
    }

    func testImagesRequireAnOpenEvenWhenMarkReadIsOff() async throws {
        let mail = try await openReply()
        let key = try XCTUnwrap(mail.selection)
        XCTAssertEqual(mail.imageVisit, key)
        mail.readerPresented = false
        mail.showsSplitReader = true
        XCTAssertNil(mail.imageVisit)
        mail.markReadOnOpen = false
        mail.readSelection()
        XCTAssertEqual(mail.imageVisit, key)
        mail.selection = nil
        XCTAssertNil(mail.imageVisit)
    }

    func testCoveringTheReaderSuspendsImageLoadsAndRejectsLatePermission() async throws {
        let mail = try await openReply()
        let session = try XCTUnwrap(mail.readerEditor)
        let key = try XCTUnwrap(mail.selection)
        XCTAssertTrue(mail.readerImagesVisible)
        session.expandedReply = true
        XCTAssertFalse(mail.readerImagesVisible)
        session.expandedReply = false
        mail.readerPresented = false
        mail.showsSplitReader = true
        mail.sheet = .options
        XCTAssertFalse(mail.readerImagesVisible)
        mail.allowVisibleImages(in: mail.imageScope(for: key))
        XCTAssertNil(mail.imageVisit)
        mail.sheet = nil
        XCTAssertTrue(mail.readerImagesVisible)
    }

    func testPreviousImageRequestCannotReopenAHiddenThenReselectedThread() async throws {
        let mail = try await openReply()
        let key = try XCTUnwrap(mail.selection)
        let saved = mail.imageScope(for: key)
        mail.readerPresented = false
        mail.showsSplitReader = true
        XCTAssertNotEqual(saved, mail.imageScope(for: key))
        mail.allowVisibleImages(in: saved)
        XCTAssertNil(mail.imageVisit)

        let preview = mail.imageScope(for: key)
        mail.readerImageChanges["another", default: 0] &+= 1
        XCTAssertEqual(preview, mail.imageScope(for: key))
        mail.readerImageChanges[key.accountId, default: 0] &+= 1
        mail.allowVisibleImages(in: preview)
        XCTAssertNil(mail.imageVisit)
        mail.allowVisibleImages(in: mail.imageScope(for: key))
        XCTAssertEqual(mail.imageVisit, key)
    }

    func testFirstKeystrokeAndFocusSurviveRefreshingTheOriginal() async throws {
        let mail = try await openReply()
        let editor = try XCTUnwrap(mail.editor)
        let thread = try XCTUnwrap(editor.replyThread)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 740, height: 760),
                              styleMask: .titled, backing: .buffered, defer: false)
        let host = NSHostingView(rootView: ConversationReply(session: editor, thread: thread).environment(mail))
        host.sizingOptions = []
        window.contentView = host
        defer { window.contentView = nil }

        try await ready {
            host.layoutSubtreeIfNeeded()
            return !self.messageEditors(in: host).isEmpty
        }
        let target = try XCTUnwrap(editor.replyTarget)
        let body = try XCTUnwrap(window.firstResponder as? MessageTextView)
        XCTAssertEqual(messageEditors(in: host), [body])
        let initial = editor.draft.body
        let caret = NSRange(location: MessageBody(initial).message.utf16.count, length: 0)
        XCTAssertEqual(body.selectedRange(), caret)
        // Simulate a change arriving between mounting the editor and typing.
        editor.observeReplyChanges(.init(keys: [target.key], version: 1, reset: false))
        XCTAssertNil(editor.replyTarget)
        body.insertText("H", replacementRange: body.selectedRange())
        let typed = (initial as NSString).replacingCharacters(in: caret, with: "H")
        XCTAssertEqual(editor.draft.body, typed)

        try await ready { editor.replyTarget == target }
        try await editor.flush()
        host.layoutSubtreeIfNeeded()
        XCTAssertEqual(messageEditors(in: host), [body])
        XCTAssertTrue(window.firstResponder === body)
        XCTAssertEqual(body.string, typed)
        XCTAssertEqual(body.selectedRange(), NSRange(location: caret.location + 1, length: 0))
    }
    #endif

    func testTargetFollowsThePinnedMessageAndClearsWhenItCannotBeRead() async throws {
        let mail = try await openReply()
        let editor = try XCTUnwrap(mail.editor)
        XCTAssertNil(editor.replyTarget)

        let source = try await editor.original()
        XCTAssertEqual(source.message.id, "q2")
        let target = try XCTUnwrap(ReplyTarget(source.message))
        XCTAssertEqual(editor.replyTarget, target)

        editor.draft.body = "Thanks"
        editor.draft.revision += 1
        XCTAssertEqual(editor.replyTarget, target)

        let canceled = Task { try await editor.original() }
        canceled.cancel()
        _ = try? await canceled.value
        XCTAssertEqual(editor.replyTarget, target)

        editor.draft.threadId = "weekend"
        XCTAssertNil(editor.replyTarget)
        do {
            _ = try await editor.original()
            XCTFail("Another conversation was accepted as the original")
        } catch {}
        XCTAssertNil(editor.replyTarget)
    }

    private func ready(_ predicate: @MainActor () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let until = ContinuousClock.now.advanced(by: .seconds(30))
        while !predicate() {
            guard ContinuousClock.now < until else {
                XCTFail("Timed out waiting for mail state", file: file, line: line)
                throw MailFailure(code: "timeout")
            }
            try await Task.sleep(for: .milliseconds(25))
        }
    }
}
